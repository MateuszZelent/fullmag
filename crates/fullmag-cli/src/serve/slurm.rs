//! Opt-in single-GPU service for a Slurm allocation. Use CUDA-visible identity,
//! never a host ordinal, and cap the host observation at the requested allocation.

use std::path::Path;

use anyhow::{ensure, Context, Result};
use fullmag_runtime_control::{
    cuda_device_identity::discover_cuda_device_uuids,
    local_resources::{application_service_config, LocalCpuCapacity},
};
use fullmag_session::{runtime_service::RuntimeServiceConfig, FmsResourceKind};

pub(super) fn configured_service(
    store: &Path,
    measured: LocalCpuCapacity,
) -> Result<RuntimeServiceConfig> {
    let allocation = |name: &str| -> Result<u64> {
        std::env::var(name)
            .with_context(|| format!("missing {name} for Slurm service"))?
            .parse::<u64>()
            .with_context(|| format!("invalid {name} for Slurm service"))
    };
    let ids = discover_cuda_device_uuids().context("observe allocated CUDA devices")?;
    let status = fullmag_runner::native_fem_gpu_status();
    ensure!(
        status.visible_cuda_device_count == 1
            && status.resolved_gpu_index == 0
            && status.memory_free_bytes <= status.memory_total_bytes,
        "expected the sole allocated CUDA device at visible ordinal zero"
    );
    service_config(
        store,
        measured,
        allocation("SLURM_CPUS_PER_TASK")?,
        allocation("SLURM_MEM_PER_NODE")?,
        &ids,
        status.memory_free_bytes,
    )
}

fn service_config(
    store: &Path,
    mut measured: LocalCpuCapacity,
    cpus: u64,
    memory_mib: u64,
    devices: &[String],
    free_vram: u64,
) -> Result<RuntimeServiceConfig> {
    let [uuid] = devices else {
        anyhow::bail!("Slurm service requires exactly one CUDA-visible GPU");
    };
    ensure!(free_vram > 0, "could not measure GPU memory");
    measured.cpu_millis = measured
        .cpu_millis
        .min(cpus.checked_mul(1000).context("invalid Slurm CPU count")?);
    measured.memory_available_bytes = measured.memory_available_bytes.min(
        memory_mib
            .checked_mul(1024 * 1024)
            .context("invalid Slurm memory limit")?,
    );
    let mut config = application_service_config(store, measured)?;
    // Three disjoint offers (preparation, CPU, GPU) and a quarter in reserve.
    let mut slot = config.compute_resources[0].budget.clone();
    slot.cpu_millis = measured.cpu_millis / 4;
    slot.memory_bytes = measured.memory_available_bytes / 4;
    slot.storage_bytes = measured.storage_available_bytes / 4;
    ensure!(
        slot.cpu_millis >= 1000 && slot.memory_bytes > 0 && slot.storage_bytes > 0,
        "the Slurm service needs four available CPUs, memory and local storage"
    );
    config.preparation_resources[0].budget = slot.clone();
    config.compute_resources[0].budget = slot;
    let mut gpu = config.compute_resources[0].clone();
    gpu.resource_id = format!("{}.gpu.{uuid}", config.compute_pool_id);
    gpu.kind = FmsResourceKind::Gpu;
    gpu.budget.gpu_memory_bytes = free_vram - free_vram / 4;
    config.compute_resources.push(gpu);
    config.validate()?;
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resources(cpus: u64, devices: &[String], vram: u64) -> Result<RuntimeServiceConfig> {
        service_config(
            &std::env::temp_dir().join("session-store"),
            LocalCpuCapacity {
                cpu_millis: 16_000,
                memory_available_bytes: 64 << 30,
                storage_available_bytes: 128 << 30,
            },
            cpus,
            8192,
            devices,
            vram,
        )
    }

    #[test]
    fn one_allocated_gpu_and_three_bounded_slots() {
        let uuid = "GPU-00000000-0000-4000-8000-000000000001".to_string();
        let devices = std::slice::from_ref(&uuid);
        let config = resources(4, devices, 8192).unwrap();
        assert_eq!(config.compute_resources.len(), 2);
        let cpu = &config.compute_resources[0];
        let gpu = &config.compute_resources[1];
        assert_eq!(cpu.kind, FmsResourceKind::Cpu);
        assert_eq!(cpu.budget, config.preparation_resources[0].budget);
        assert_eq!(cpu.budget.gpu_memory_bytes, 0);
        assert_eq!(gpu.kind, FmsResourceKind::Gpu);
        assert_eq!(gpu.resource_id, format!("native-local.compute.gpu.{uuid}"));
        assert_eq!(gpu.budget.gpu_memory_bytes, 6144);
        assert_eq!(gpu.budget.memory_bytes, 2 << 30);
        assert_eq!(gpu.budget.cpu_millis, 1000);
        let larger = resources(96, devices, 8192).unwrap();
        assert_eq!(larger.compute_resources[0].budget.cpu_millis, 4000);
        assert!(resources(4, &[], 8192).is_err());
        assert!(resources(4, &[uuid.clone(), uuid.clone()], 8192).is_err());
        assert!(resources(4, devices, 0).is_err());
        assert!(resources(3, devices, 8192).is_err());
    }
}
