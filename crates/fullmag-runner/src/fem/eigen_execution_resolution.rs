use super::eigen_capability::{
    native_cpu_modal_window_has_floquet_dynamic_demag_path,
    native_gpu_modal_window_has_floquet_dynamic_demag_path,
};
use crate::native_fem::NativeModalExecutionTarget;
use crate::types::{
    ExecutionProvenance, FemEigenNativeExecutionAttestation, ResolvedFallback, RunError,
};
use fullmag_ir::{
    ExecutionDevice, ExecutionPrecision, FemEigenEngineIR, FemEigenExecutionResolutionIR,
    FemEigenPlanIR,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FemEigenExecutionLane {
    Cpu,
    Gpu,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PlannedFemEigenExecution<'a> {
    resolution: Option<&'a FemEigenExecutionResolutionIR>,
    lane: FemEigenExecutionLane,
    native_target: Option<NativeModalExecutionTarget>,
}

impl PlannedFemEigenExecution<'_> {
    pub(crate) fn resolution(&self) -> Option<&FemEigenExecutionResolutionIR> {
        self.resolution
    }

    pub(crate) fn lane(&self) -> FemEigenExecutionLane {
        self.lane
    }

    pub(crate) fn native_target(self) -> Option<NativeModalExecutionTarget> {
        self.native_target
    }

    pub(crate) fn engine_id(&self) -> &'static str {
        match self.resolution.map(|value| value.resolved_engine) {
            Some(FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc) => {
                "k0_poisson_airbox_cpu_schur_slepc"
            }
            Some(FemEigenEngineIR::FloquetAirboxCpuSchurSlepc) => "floquet_airbox_cpu_schur_slepc",
            Some(FemEigenEngineIR::FloquetCpuSlepc) => "floquet_cpu_slepc",
            Some(FemEigenEngineIR::GpuModalDeviceKrylov) => "gpu_modal_device_krylov",
            Some(FemEigenEngineIR::Auto) => "auto",
            None => match self.lane {
                FemEigenExecutionLane::Cpu => "fem_eigen_cpu_baseline",
                FemEigenExecutionLane::Gpu => "fem_eigen_native_gpu",
            },
        }
    }

    pub(crate) fn runtime_engine_id(&self) -> &'static str {
        match self.lane {
            FemEigenExecutionLane::Cpu => "fem_eigen_cpu_baseline",
            FemEigenExecutionLane::Gpu => "fem_eigen_native_gpu",
        }
    }

    pub(crate) fn bind_execution_provenance(&self, provenance: &mut ExecutionProvenance) {
        provenance.execution_engine = self.runtime_engine_id().to_string();
        let Some(resolution) = self.resolution else {
            return;
        };
        provenance.precision = execution_precision_id(resolution.resolved_precision).to_string();
        provenance.fem_eigen_execution_resolution = Some(resolution.clone());
        provenance.resolved_fallback = resolution.fallback_used.then(|| ResolvedFallback {
            occurred: true,
            original_engine: fem_eigen_engine_id(resolution.requested_engine).to_string(),
            fallback_engine: fem_eigen_engine_id(resolution.resolved_engine).to_string(),
            reason: resolution
                .fallback_reason
                .clone()
                .unwrap_or_else(|| "planner_fallback_reason_missing".to_string()),
            message: resolution.selection_reason.clone(),
        });
    }

    pub(crate) fn native_attestation(
        &self,
        resolved_target: Option<u32>,
        resolved_engine_id: &str,
        resolved_fallback_state: u32,
        resolved_fallback_reason: &str,
    ) -> FemEigenNativeExecutionAttestation {
        FemEigenNativeExecutionAttestation {
            requested_target: native_execution_target_id(self.native_target).to_string(),
            resolved_target: resolved_target
                .map(native_resolved_target_id)
                .unwrap_or("missing")
                .to_string(),
            resolved_engine_id: resolved_engine_id.to_string(),
            fallback_used: resolved_fallback_state != 0,
            fallback_reason: (!resolved_fallback_reason.is_empty()
                && resolved_fallback_reason != "none")
                .then(|| resolved_fallback_reason.to_string()),
        }
    }

    pub(crate) fn legacy(lane: FemEigenExecutionLane) -> Self {
        Self {
            resolution: None,
            lane,
            native_target: None,
        }
    }
}

fn execution_precision_id(precision: ExecutionPrecision) -> &'static str {
    match precision {
        ExecutionPrecision::Single => "single",
        ExecutionPrecision::Double => "double",
    }
}

fn fem_eigen_engine_id(engine: FemEigenEngineIR) -> &'static str {
    match engine {
        FemEigenEngineIR::Auto => "auto",
        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc => "k0_poisson_airbox_cpu_schur_slepc",
        FemEigenEngineIR::FloquetAirboxCpuSchurSlepc => "floquet_airbox_cpu_schur_slepc",
        FemEigenEngineIR::FloquetCpuSlepc => "floquet_cpu_slepc",
        FemEigenEngineIR::GpuModalDeviceKrylov => "gpu_modal_device_krylov",
    }
}

fn native_execution_target_id(target: Option<NativeModalExecutionTarget>) -> &'static str {
    match target {
        Some(NativeModalExecutionTarget::ProductionCpu) => "production_cpu",
        Some(NativeModalExecutionTarget::ProductionGpu) => "production_gpu",
        Some(NativeModalExecutionTarget::Auto) => "auto",
        None => "not_attested",
    }
}

fn native_resolved_target_id(target: u32) -> &'static str {
    match target {
        1 => "production_cpu",
        2 => "production_gpu",
        _ => "unknown",
    }
}

pub(crate) fn resolve_fem_eigen_execution_resolution<'a>(
    plan: &FemEigenPlanIR,
    resolution: Option<&'a FemEigenExecutionResolutionIR>,
) -> Result<Option<PlannedFemEigenExecution<'a>>, RunError> {
    let bounded_k0 = super::eigen_policy::shared_domain_k0_modal_requested(plan);
    let bounded_floquet = native_cpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let bounded_floquet_gpu = native_gpu_modal_window_has_floquet_dynamic_demag_path(plan);
    let reference_oracle = fem_eigen_reference_oracle_requested(plan);
    let magnetic_only = super::eigen_capability::bdmm_magnetic_only(plan);
    let Some(resolution) = resolution else {
        if bounded_k0 || bounded_floquet || bounded_floquet_gpu || magnetic_only {
            return Err(RunError {
                message: "planned_fem_eigen_resolution_missing: bounded modal plans must be replanned with FemEigenExecutionResolutionIR"
                    .to_string(),
            });
        }
        return Ok(None);
    };

    if reference_oracle {
        return Err(RunError {
            message: "planned_fem_eigen_reference_resolution_forbidden: production execution resolution cannot select an analytic or synthetic reference/oracle path"
                .to_string(),
        });
    }
    if !bounded_k0 && !bounded_floquet && !bounded_floquet_gpu && !magnetic_only {
        return Err(RunError {
            message: "planned_fem_eigen_resolution_scope_mismatch: exact execution resolution is valid only for bounded periodic-airbox K0 or Floquet dynamic-demag plans"
                .to_string(),
        });
    }
    if matches!(resolution.resolved_engine, FemEigenEngineIR::Auto) {
        return Err(RunError {
            message: "planned_fem_eigen_resolved_engine_auto: materialized execution must name one exact CPU or GPU engine"
            .to_string(),
        });
    }
    let dynamic_resolution_scope = resolution
        .selection_reason
        .starts_with("fem_eigen.floquet_airbox_dynamic_demag.");
    let gpu_floquet_resolution =
        ((resolution.selection_reason == "fem_eigen.floquet_airbox_dynamic_demag.explicit_gpu"
            && resolution.requested_device == ExecutionDevice::Gpu)
            || (resolution.selection_reason
                == "fem_eigen.floquet_airbox_dynamic_demag.auto_runtime_gpu"
                && resolution.requested_device == ExecutionDevice::Auto))
            && resolution.resolved_device == ExecutionDevice::Gpu
            && bounded_floquet_gpu;
    let resolution_scope_valid = match resolution.resolved_engine {
        FemEigenEngineIR::FloquetCpuSlepc => magnetic_only
            && resolution.requested_device == ExecutionDevice::Cpu
            && !resolution.fallback_used,
        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc => bounded_k0,
        // A path's Gamma sample is normalized to the K0 physical lane while
        // retaining the top-level Floquet resolution.  Allow that point-level
        // view; the top-level nonzero-k plan still requires bounded_floquet.
        FemEigenEngineIR::FloquetAirboxCpuSchurSlepc => {
            bounded_floquet || (bounded_k0 && dynamic_resolution_scope)
        }
        FemEigenEngineIR::GpuModalDeviceKrylov => bounded_k0 || gpu_floquet_resolution,
        FemEigenEngineIR::Auto => unreachable!("auto engine was rejected above"),
    };
    if !resolution_scope_valid {
        return Err(RunError {
            message: "planned_fem_eigen_resolution_scope_mismatch: resolved engine does not match the bounded modal plan scope"
                .to_string(),
        });
    }
    if resolution.fallback_used != resolution.fallback_reason.is_some() {
        return Err(RunError {
            message: "planned_fem_eigen_fallback_inconsistent: fallback_used must equal fallback_reason presence"
                .to_string(),
        });
    }
    if resolution.fallback_used
        && matches!(
            resolution.requested_device,
            ExecutionDevice::Cpu | ExecutionDevice::Gpu
        )
    {
        return Err(RunError {
            message: "planned_fem_eigen_explicit_fallback_forbidden: explicit CPU/GPU modal requests cannot fall back"
                .to_string(),
        });
    }
    if resolution.fallback_used
        && !(resolution.requested_device == ExecutionDevice::Auto
            && resolution.requested_engine == FemEigenEngineIR::Auto
            && resolution.resolved_device == ExecutionDevice::Cpu
            && matches!(
                resolution.resolved_engine,
                FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc
                    | FemEigenEngineIR::FloquetAirboxCpuSchurSlepc
            )
            && resolution.fallback_reason.as_deref() == Some("gpu_modal_device_krylov_unavailable"))
    {
        return Err(RunError {
            message: "planned_fem_eigen_fallback_forbidden: only planner-recorded auto GPU-unavailable to identical-physics CPU resolution is legal"
                .to_string(),
        });
    }
    if resolution.requested_precision != ExecutionPrecision::Double
        || resolution.resolved_precision != ExecutionPrecision::Double
        || plan.precision != resolution.resolved_precision
    {
        return Err(RunError {
            message: "planned_fem_eigen_resolution_mismatch: bounded modal execution requires matching double precision in plan and execution resolution"
                .to_string(),
        });
    }

    let (lane, native_target) = match resolution.resolved_engine {
        FemEigenEngineIR::Auto => unreachable!("auto engine was rejected above"),
        FemEigenEngineIR::K0PoissonAirboxCpuSchurSlepc
            if resolution.resolved_device == ExecutionDevice::Cpu =>
        {
            (
                FemEigenExecutionLane::Cpu,
                NativeModalExecutionTarget::ProductionCpu,
            )
        }
        FemEigenEngineIR::FloquetAirboxCpuSchurSlepc | FemEigenEngineIR::FloquetCpuSlepc
            if resolution.resolved_device == ExecutionDevice::Cpu =>
        {
            (
                FemEigenExecutionLane::Cpu,
                NativeModalExecutionTarget::ProductionCpu,
            )
        }
        FemEigenEngineIR::GpuModalDeviceKrylov
            if resolution.resolved_device == ExecutionDevice::Gpu =>
        {
            (
                FemEigenExecutionLane::Gpu,
                NativeModalExecutionTarget::ProductionGpu,
            )
        }
        _ => {
            return Err(RunError {
                message: "planned_fem_eigen_resolution_mismatch: resolved device and exact engine disagree"
                    .to_string(),
            });
        }
    };
    validate_bias_field_sample_execution_resolutions(plan, resolution)?;
    Ok(Some(PlannedFemEigenExecution {
        resolution: Some(resolution),
        lane,
        native_target: Some(native_target),
    }))
}

pub(crate) fn resolve_planned_fem_eigen_execution<'a>(
    plan: &'a fullmag_ir::ExecutionPlanIR,
    fem: &FemEigenPlanIR,
) -> Result<Option<PlannedFemEigenExecution<'a>>, RunError> {
    let resolved = resolve_fem_eigen_execution_resolution(
        fem,
        plan.provenance.fem_eigen_execution_resolution.as_ref(),
    )?;
    if resolved.is_some_and(|execution| {
        native_gpu_modal_window_has_floquet_dynamic_demag_path(fem)
            && execution.lane() == FemEigenExecutionLane::Gpu
            && plan.common.execution_mode != fullmag_ir::ExecutionMode::Strict
    }) {
        return Err(RunError {
            message: "planned_fem_eigen_floquet_gpu_requires_strict_execution_mode".to_string(),
        });
    }
    Ok(resolved)
}

pub(crate) fn validate_bias_field_sample_execution_resolutions(
    plan: &FemEigenPlanIR,
    resolution: &FemEigenExecutionResolutionIR,
) -> Result<(), RunError> {
    for sample in &plan.bias_field_samples {
        if sample.execution != *resolution {
            return Err(RunError {
                message: format!(
                    "planned_fem_eigen_sweep_resolution_mismatch: sample_index={} does not equal top-level execution resolution",
                    sample.sample_index
                ),
            });
        }
    }
    Ok(())
}

fn fem_eigen_reference_oracle_requested(plan: &FemEigenPlanIR) -> bool {
    let synthetic = plan
        .k0_kittel_validation
        .as_ref()
        .is_some_and(|validation| {
            validation.kind == "k0_kittel_field_sweep"
                && validation.case_id.as_deref() == Some("K0-3")
                && validation.demag_kind.as_deref() == Some("synthetic_demag_factor")
                && validation.model == "thin_film_in_plane"
        });
    // A DE/BV analytic model is a postsolve comparison oracle. It must not
    // alter execution resolution or be treated as a replacement solver. The
    // K0 synthetic factor remains a separate explicitly scoped oracle until
    // its numeric airbox lane is available.
    synthetic
}
