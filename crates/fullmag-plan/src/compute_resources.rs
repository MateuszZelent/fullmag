//! Admission capability gate for typed resource authoring.
//!
//! Single-device local GPU selection (`any_compatible`, `allow_list`,
//! `required`, optional `vram_per_device_bytes`, `selection_policy`,
//! `allocation_mode`) is enforced by the runner and host admission layers
//! (ADR 0090). Distributed multi-GPU, remote node/pool placement, RAM/scratch
//! reservations, and CPU affinity policies remain fail-closed until their
//! corresponding runtime enforcers exist.

use fullmag_ir::{
    ComputeParallelismIR, ComputePlacementIR, ComputeResourcesIR, ComputeTargetIR, CpuAffinityIR,
    RequestedThreads,
};

pub(crate) fn validate_current_runtime_support(
    resources: &ComputeResourcesIR,
) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    if resources.target != ComputeTargetIR::Local {
        errors.push(
            "compute_target_requires_resource_admission: node/pool placement is not integrated yet"
                .into(),
        );
    }
    if resources.parallelism != ComputeParallelismIR::SingleProcess {
        errors.push("unsupported_parallelism: distributed solve requires a qualified runtime and gang allocation".into());
    }
    if let Some(gpu) = &resources.gpu {
        if gpu.devices_per_task != 1 {
            errors.push(
                "unsupported_parallelism: single-process execution supports exactly devices_per_task=1"
                    .into(),
            );
        }
    }
    if resources.ram.reservation_bytes.is_some()
        || resources.scratch.reservation_bytes.is_some()
        || resources.placement != ComputePlacementIR::Balanced
    {
        errors.push("compute_resources_requires_allocation: memory reservations and placement require the resource admission adapter".into());
    }
    if resources.cpu.core_policy.is_some()
        || resources.cpu.affinity != CpuAffinityIR::Auto
        || resources.cpu.native_threads != RequestedThreads::default()
        || resources.cpu.blas_threads != RequestedThreads::default()
    {
        errors.push("compute_cpu_policy_requires_enforcement: affinity and native thread policy require the worker allocation adapter".into());
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
