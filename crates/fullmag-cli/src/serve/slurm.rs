//! Bind the service to the allocated CPUs and optional GPU using the inventory,
//! generation, ledger and worker-launch checks used by managed deployments.

use std::{env, path::Path, process::Command};

use anyhow::{ensure, Context, Result};
use fullmag_runtime_control::{
    cuda_device_identity::discover_cuda_device_uuids, local_resources::LocalCpuCapacity,
};
use fullmag_session::{
    runtime_service::RuntimeServiceConfig,
    slurm_allocation::{self, Device},
    FmsResourceKind,
};

fn limits(measured: LocalCpuCapacity, cpus: u64, memory_mib: u64) -> Result<(u64, u64)> {
    let cpu_millis = cpus.checked_mul(1000).context("invalid Slurm CPU count")?;
    let memory = memory_mib
        .checked_mul(1 << 20)
        .context("invalid Slurm memory limit")?
        .min(measured.memory_available_bytes);
    ensure!(
        cpus >= 4
            && cpu_millis <= measured.cpu_millis
            && memory > (1 << 30)
            && measured.storage_available_bytes > 0,
        "insufficient measured resources for the Slurm service"
    );
    Ok((cpu_millis, memory))
}

fn allocated_gpu() -> Result<(String, u64)> {
    let ids = discover_cuda_device_uuids().context("observe allocated CUDA devices")?;
    let [uuid] = ids.as_slice() else {
        anyhow::bail!("Slurm service requires exactly one CUDA-visible GPU");
    };
    let status = fullmag_runner::native_fem_gpu_status();
    ensure!(
        status.visible_cuda_device_count == 1
            && status.resolved_gpu_index == 0
            && status.memory_free_bytes > 0
            && status.memory_free_bytes <= status.memory_total_bytes,
        "expected the sole allocated CUDA device at visible ordinal zero"
    );
    Ok((uuid.clone(), status.memory_free_bytes))
}

pub(super) fn configured_service(
    store: &Path,
    measured: LocalCpuCapacity,
    device: Device,
) -> Result<RuntimeServiceConfig> {
    let host_id = slurm_allocation::host_id().context("verify current Slurm allocation")?;
    let (cpu_millis, memory_bytes) = limits(
        measured,
        env::var("SLURM_CPUS_PER_TASK")?.parse()?,
        env::var("SLURM_MEM_PER_NODE")?.parse()?,
    )?;
    let gpu = match device {
        Device::Cpu => None,
        Device::Gpu => Some(allocated_gpu()?),
    };
    let (access, schema) = match device {
        Device::Cpu => ("cpu", "fullmag.docker-host-profile.v2"),
        Device::Gpu => ("gpu", "fullmag.docker-host-profile.v1"),
    };
    let directory = store.parent().context("missing service directory")?;
    let state = std::fs::canonicalize(
        env::var_os("FULLMAG_STATE_ROOT").context("missing FULLMAG_STATE_ROOT")?,
    )?;
    ensure!(
        state.join("serve-runtime/session-store") == store,
        "Slurm service state mismatch"
    );
    let ledger = directory.join("slurm-ledger");
    // This existing native initializer probes the actual runtime and publishes
    // the immutable readiness record. An offer alone cannot authorize a worker.
    let result = Command::new(env::current_exe()?.with_file_name("fullmag-runtime-service"))
        .args(["--initialize-docker-host", "--ledger-root"])
        .arg(&ledger)
        .arg("--store-root")
        .arg(store)
        .arg("--host-id")
        .arg(&host_id)
        .args(["--device-access", access])
        .env_remove("FULLMAG_DOCKER_HOST_READINESS_FIXTURE")
        .env_remove("FULLMAG_NATIVE_FEM_READINESS")
        .env_remove("FULLMAG_NATIVE_FEM_GPU_READINESS")
        .env("FULLMAG_DOCKER_CPU_MILLIS", cpu_millis.to_string())
        .env("FULLMAG_DOCKER_MEMORY_BYTES", memory_bytes.to_string())
        .output()
        .context("launch the packaged Fullmag host initializer")?;
    ensure!(
        result.status.success(),
        "Slurm inventory initialization failed: {}",
        String::from_utf8_lossy(&result.stderr)
            .chars()
            .take(1024)
            .collect::<String>()
    );
    #[derive(serde::Deserialize)]
    struct Initialized {
        schema_version: String,
        configuration: RuntimeServiceConfig,
    }
    let initialized: Initialized =
        serde_json::from_slice(&result.stdout).context("read native host profile")?;
    let mut config = initialized.configuration;
    ensure!(
        initialized.schema_version == schema && config.store_root == store,
        "unexpected host profile or store"
    );
    config.validate()?;
    let host = config
        .host_execution
        .as_mut()
        .context("unbound Slurm runtime")?;
    ensure!(
        host.ledger_root == ledger
            && host.policy.host_id == host_id
            && host.policy.is_cpu_only_runtime_profile() == gpu.is_none()
            && host.runtime_generation_sha256.is_some()
            && slurm_allocation::matches_host(&host.policy, None)?,
        "Slurm ledger or runtime generation mismatch"
    );
    // NVML may enumerate host devices hidden by CUDA_VISIBLE_DEVICES. A GPU
    // outside this allocation must not become an offer, even for auto mode.
    host.compute_placements.retain(|_, slot| {
        slot.gpu_uuid
            .as_ref()
            .is_none_or(|id| gpu.as_ref().is_some_and(|(uuid, _)| id == uuid))
    });
    config
        .compute_resources
        .retain(|offer| host.compute_placements.contains_key(&offer.resource_id));
    let mut allocated = 0;
    for offer in &mut config.compute_resources {
        let slot = &host.compute_placements[&offer.resource_id];
        slurm_allocation::job_placement(&host.policy, &slot.cpu_ids, offer.budget.cpu_millis)?;
        if offer.kind == FmsResourceKind::Gpu {
            let (uuid, free) = gpu.as_ref().context("unexpected GPU in CPU allocation")?;
            ensure!(slot.gpu_uuid.as_ref() == Some(uuid), "GPU UUID mismatch");
            allocated += 1;
            offer.budget.gpu_memory_bytes = offer.budget.gpu_memory_bytes.min(free - free / 4);
        }
    }
    ensure!(
        allocated == usize::from(gpu.is_some())
            && config
                .compute_resources
                .iter()
                .any(|offer| offer.kind == FmsResourceKind::Cpu),
        "native inventory does not match the selected CPU/GPU allocation"
    );
    for offer in &config.preparation_resources {
        slurm_allocation::job_placement(
            &host.policy,
            &host.preparation_cpu_ids[&offer.resource_id],
            offer.budget.cpu_millis,
        )?;
    }
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allocation_and_host_capacity_both_bound_the_host_profile() {
        let measured = || LocalCpuCapacity {
            cpu_millis: 16_000,
            memory_available_bytes: 64 << 30,
            storage_available_bytes: 128 << 30,
        };
        assert_eq!(limits(measured(), 4, 8192).unwrap(), (4000, 8 << 30));
        assert_eq!(limits(measured(), 8, 131072).unwrap(), (8000, 64 << 30));
        for (cpu, mem) in [
            (3, 8192),
            (17, 8192),
            (4, 1024),
            (4, u64::MAX),
            (u64::MAX, 8192),
        ] {
            assert!(limits(measured(), cpu, mem).is_err());
        }
    }
}
