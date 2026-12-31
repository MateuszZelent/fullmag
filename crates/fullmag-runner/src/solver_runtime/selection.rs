//! Runtime selection helpers for user/env policy, registry lookup, and device hints.

use fullmag_ir::{ExecutionDevice, FdmPlanIR, FemPlanIR, MechanicsIR, ProblemIR};
use serde_json::Value;

use crate::fdm::gpu::cuda::native as native_fdm;
use crate::runtime_registry::RuntimeRegistry;
use crate::solver_runtime::diagnostics::{runtime_fallback, runtime_warn_once};
use crate::solver_runtime::engine::{fdm_engine_id, EngineResolution, FdmEngine};
use crate::types::{ExecutionRequestProvenance, ResolvedFallback, RunError};

pub(crate) fn runtime_selection(problem: &ProblemIR) -> Option<&serde_json::Map<String, Value>> {
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(Value::as_object)
}

pub(crate) fn runtime_device(problem: &ProblemIR) -> Option<&str> {
    runtime_selection(problem)
        .and_then(|selection| selection.get("device"))
        .and_then(Value::as_str)
}

pub(crate) fn runtime_device_override(problem: &ProblemIR) -> Option<&str> {
    problem
        .problem_meta
        .runtime_metadata
        .get("runtime_device_override")
        .and_then(Value::as_object)
        .filter(|value| value.get("source").and_then(Value::as_str) == Some("managed_launcher"))
        .and_then(|value| value.get("device"))
        .and_then(Value::as_str)
}

fn effective_fdm_runtime_device(problem: &ProblemIR) -> Option<&str> {
    let authored_device = runtime_device(problem);
    if matches!(authored_device, Some("gpu") | Some("cuda")) {
        return authored_device;
    }
    runtime_device_override(problem).or(authored_device)
}

pub(crate) fn runtime_precision(problem: &ProblemIR) -> &str {
    runtime_selection(problem)
        .and_then(|selection| {
            selection
                .get("execution_precision")
                .or_else(|| selection.get("precision"))
        })
        .and_then(Value::as_str)
        .unwrap_or(match problem.backend_policy.execution_precision {
            fullmag_ir::ExecutionPrecision::Single => "single",
            fullmag_ir::ExecutionPrecision::Double => "double",
        })
}

pub(crate) fn runtime_execution_mode(problem: &ProblemIR) -> &str {
    runtime_selection(problem)
        .and_then(|selection| selection.get("execution_mode"))
        .and_then(Value::as_str)
        .unwrap_or(match problem.validation_profile.execution_mode {
            fullmag_ir::ExecutionMode::Strict => "strict",
            fullmag_ir::ExecutionMode::Extended => "extended",
            fullmag_ir::ExecutionMode::Hybrid => "hybrid",
        })
}

pub(crate) fn explicit_fdm_cpu_native_hpc_requested(problem: &ProblemIR) -> bool {
    if let Ok(env_val) = std::env::var("FULLMAG_FDM_EXECUTION") {
        let trimmed = env_val.trim();
        if matches!(
            trimmed,
            "fdm_cpu_native_hpc" | "cpu_native_hpc" | "native_hpc"
        ) {
            return true;
        }
        if matches!(trimmed, "cpu" | "cuda" | "gpu") {
            return false;
        }
    }
    let metadata_requests_hpc = problem
        .problem_meta
        .runtime_metadata
        .get("fdm_cpu_realization")
        .and_then(Value::as_str)
        .is_some_and(|v| matches!(v, "fdm_cpu_native_hpc" | "cpu_native_hpc" | "native_hpc"))
        || runtime_selection(problem)
            .and_then(|sel| {
                sel.get("realization")
                    .or_else(|| sel.get("fdm_cpu_realization"))
            })
            .and_then(Value::as_str)
            .is_some_and(|v| matches!(v, "fdm_cpu_native_hpc" | "cpu_native_hpc" | "native_hpc"));
    if metadata_requests_hpc {
        return true;
    }
    let mpi_batch = env_flag_enabled(std::env::var("FULLMAG_MPI_BATCH").ok().as_deref());
    let has_bidirectional_mechanics = matches!(
        problem.study.mechanics(),
        Some(MechanicsIR::QuasistaticElasticity { .. } | MechanicsIR::Elastodynamics { .. })
    );
    mpi_batch && has_bidirectional_mechanics && runtime_fdm_policy(problem) != "cuda"
}

pub(crate) fn requested_registry_device_for_fdm(problem: &ProblemIR) -> String {
    match std::env::var("FULLMAG_FDM_EXECUTION").ok().as_deref() {
        Some("cpu")
        | Some("fdm_cpu_native_hpc")
        | Some("cpu_native_hpc")
        | Some("native_hpc") => "cpu".to_string(),
        Some("cuda") => "gpu".to_string(),
        Some("auto") => {
            if explicit_fdm_cpu_native_hpc_requested(problem) {
                "cpu".to_string()
            } else {
                runtime_device(problem)
                    .unwrap_or("auto")
                    .replace("cuda", "gpu")
            }
        }
        None => {
            if explicit_fdm_cpu_native_hpc_requested(problem) {
                "cpu".to_string()
            } else {
                effective_fdm_runtime_device(problem)
                    .unwrap_or("auto")
                    .replace("cuda", "gpu")
            }
        }
        Some(other) => other.replace("cuda", "gpu"),
    }
}

pub(crate) fn fdm_execution_request_provenance(problem: &ProblemIR) -> ExecutionRequestProvenance {
    ExecutionRequestProvenance {
        backend: problem
            .backend_policy
            .requested_backend
            .as_str()
            .to_string(),
        device: requested_registry_device_for_fdm(problem),
        precision: runtime_precision(problem).to_string(),
        mode: match problem.validation_profile.execution_mode {
            fullmag_ir::ExecutionMode::Strict => "strict",
            fullmag_ir::ExecutionMode::Extended => "extended",
            fullmag_ir::ExecutionMode::Hybrid => "hybrid",
        }
        .to_string(),
    }
}

pub(super) fn public_fdm_gpu_charge_device_request_from_sources(
    script_device: Option<&str>,
    execution_env: Option<&str>,
) -> String {
    match execution_env {
        Some("gpu") | Some("cuda") => "gpu".to_string(),
        Some("fdm_cpu_native_hpc") | Some("cpu_native_hpc") | Some("native_hpc") => {
            "cpu".to_string()
        }
        Some(other) => other.to_string(),
        None => script_device.unwrap_or("auto").replace("cuda", "gpu"),
    }
}

pub(crate) fn public_fdm_gpu_charge_device_request(problem: &ProblemIR) -> String {
    let execution_env = std::env::var("FULLMAG_FDM_EXECUTION").ok();
    public_fdm_gpu_charge_device_request_from_sources(
        runtime_device(problem),
        execution_env.as_deref(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FemSelectionEnvSnapshot {
    execution: Option<String>,
    all_in_gpu: Option<String>,
}

impl FemSelectionEnvSnapshot {
    fn capture() -> Self {
        Self::from_sources(
            std::env::var("FULLMAG_FEM_EXECUTION").ok().as_deref(),
            std::env::var("FULLMAG_FEM_ALL_IN_GPU").ok().as_deref(),
        )
    }

    fn from_sources(execution: Option<&str>, all_in_gpu: Option<&str>) -> Self {
        Self {
            // Wrappers can pass an empty value for an unset variable.
            execution: execution
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty()),
            all_in_gpu: all_in_gpu.map(str::to_string),
        }
    }

    fn all_in_gpu_requested(&self) -> bool {
        matches!(self.execution.as_deref(), Some("all_in_gpu"))
            || env_flag_enabled(self.all_in_gpu.as_deref())
    }
}

/// Refuse a `FULLMAG_FEM_EXECUTION` value that names no FEM device.
pub(crate) fn require_known_fem_environment() -> Result<(), RunError> {
    match FemSelectionEnvSnapshot::capture().execution.as_deref() {
        None | Some("auto" | "cpu" | "gpu" | "cuda" | "all_in_gpu") => Ok(()),
        Some(other) => Err(RunError {
            message: format!(
                "unsupported FULLMAG_FEM_EXECUTION={other}; expected auto, cpu, gpu, cuda, or all_in_gpu"
            ),
        }),
    }
}

/// Device of a FEM frequency response, if its plan is bound to one.
pub(crate) fn frequency_response_bound_device(
    response: &fullmag_ir::FemFrequencyResponsePlanIR,
) -> Option<&'static str> {
    match response.requested_device {
        ExecutionDevice::Cpu => Some("cpu"),
        ExecutionDevice::Gpu => Some("gpu"),
        ExecutionDevice::Auto => None,
    }
}

pub(crate) fn effective_fem_device_request(problem: &ProblemIR) -> String {
    let snapshot = FemSelectionEnvSnapshot::capture();
    effective_fem_device_request_from_snapshot(
        runtime_device(problem),
        runtime_device_override(problem),
        &snapshot,
    )
}

// Nonlinear CUDA is opt-in. A launcher or process override must not turn
// strict GPU into CPU, or promote an authored CPU/auto study to the GPU.
pub(crate) fn nonlinear_fem_device_request(problem: &ProblemIR) -> Result<String, RunError> {
    nonlinear_request_from_sources(runtime_device(problem), &effective_fem_device_request(problem))
}

fn nonlinear_request_from_sources(authored: Option<&str>, effective: &str) -> Result<String, RunError> {
    match (authored.unwrap_or("auto"), effective) {
        ("gpu" | "cuda", "gpu" | "cuda") => Ok("gpu".into()),
        (request @ ("auto" | "cpu"), "auto" | "cpu") => Ok(request.into()),
        (request, selected) => Err(RunError {
            message: format!(
                "nonlinear FEM device request '{request}' conflicts with '{selected}'; fallback=none"
            ),
        }),
    }
}

pub(crate) fn effective_fem_device_request_from_metadata(problem: &ProblemIR) -> String {
    effective_fem_device_request_from_sources(
        runtime_device(problem),
        runtime_device_override(problem),
        None,
        false,
    )
}

/// Device that a certified mixed topology binds to its plan, if any.
pub(crate) fn fem_plan_bound_device(plan: &FemPlanIR) -> Option<&'static str> {
    plan.mesh_build_report
        .as_ref()
        .and_then(|report| report.mixed_topology_provenance.as_ref())
        .map(|provenance| match provenance.requested_device {
            ExecutionDevice::Cpu => "cpu",
            ExecutionDevice::Gpu => "gpu",
            ExecutionDevice::Auto => "auto",
        })
}

pub(crate) fn effective_fem_device_request_for_plan(
    problem: &ProblemIR,
    plan: &FemPlanIR,
) -> String {
    if plan.time_stage.study_kind == fullmag_ir::StudyKindIR::NonlinearDispersion {
        let requested = effective_fem_device_request(problem);
        return if requested == "auto" { "cpu".into() } else { requested };
    }
    fem_plan_bound_device(plan)
        .map(str::to_string)
        .unwrap_or_else(|| effective_fem_device_request(problem))
}

fn effective_fem_device_request_from_snapshot(
    script_device: Option<&str>,
    managed_override: Option<&str>,
    snapshot: &FemSelectionEnvSnapshot,
) -> String {
    effective_fem_device_request_from_sources(
        script_device,
        managed_override,
        snapshot.execution.as_deref(),
        snapshot.all_in_gpu_requested(),
    )
}

pub(super) fn effective_fem_device_request_from_sources(
    script_device: Option<&str>,
    managed_override: Option<&str>,
    execution_env: Option<&str>,
    all_in_gpu_requested: bool,
) -> String {
    if all_in_gpu_requested {
        return "gpu".to_string();
    }
    match execution_env {
        Some("cpu") => "cpu".to_string(),
        Some("gpu") | Some("cuda") | Some("all_in_gpu") => "gpu".to_string(),
        Some("auto") => "auto".to_string(),
        None => managed_override
            .or(script_device)
            .unwrap_or("auto")
            .replace("cuda", "gpu"),
        Some(other) => other.replace("cuda", "gpu"),
    }
}

pub(crate) struct RegistryRuntimeMatch {
    pub runtime_family: String,
    pub worker: String,
    pub device: String,
    pub fallback: Option<ResolvedFallback>,
}

pub(crate) fn resolve_registry_runtime_for_backend(
    registry: &RuntimeRegistry,
    backend: &str,
    requested_device: &str,
    precision: &str,
) -> Option<RegistryRuntimeMatch> {
    if requested_device != "auto" {
        let resolved = registry.resolve(backend, requested_device, precision)?;
        return Some(RegistryRuntimeMatch {
            runtime_family: resolved.runtime_family,
            worker: resolved.worker,
            device: requested_device.to_string(),
            fallback: None,
        });
    }

    if let Some(resolved) = registry.resolve(backend, "gpu", precision) {
        return Some(RegistryRuntimeMatch {
            runtime_family: resolved.runtime_family,
            worker: resolved.worker,
            device: "gpu".to_string(),
            fallback: None,
        });
    }

    registry
        .resolve(backend, "cpu", precision)
        .map(|resolved| RegistryRuntimeMatch {
            runtime_family: resolved.runtime_family,
            worker: resolved.worker,
            device: "cpu".to_string(),
            fallback: Some(runtime_fallback(
                &format!("{backend}_gpu"),
                &format!("{backend}_cpu"),
                match backend {
                    "fdm" => "fdm_cuda_unavailable",
                    "fem" => "native_fem_gpu_unavailable",
                    _ => "runtime_unavailable",
                },
                format!(
                    "preferred {backend} GPU runtime is unavailable in the runtime registry; using CPU runtime"
                ),
            )),
        })
}

fn runtime_device_index(problem: &ProblemIR) -> Option<u32> {
    runtime_selection(problem)
        .and_then(|selection| selection.get("device_index"))
        .and_then(Value::as_u64)
        .map(|index| index as u32)
}

pub(crate) fn runtime_fdm_policy(problem: &ProblemIR) -> &'static str {
    match effective_fdm_runtime_device(problem) {
        Some("cpu") => "cpu",
        Some("cuda") | Some("gpu") => "cuda",
        _ => "auto",
    }
}

fn normalize_fdm_execution_policy(value: &str) -> Result<&'static str, RunError> {
    match value {
        "cpu" => Ok("cpu"),
        "fdm_cpu_native_hpc" | "cpu_native_hpc" | "native_hpc" => Ok("fdm_cpu_native_hpc"),
        "gpu" | "cuda" => Ok("cuda"),
        "auto" => Ok("auto"),
        other => Err(RunError {
            message: format!(
                "unsupported FULLMAG_FDM_EXECUTION={other}; expected cpu, fdm_cpu_native_hpc, gpu, cuda, or auto"
            ),
        }),
    }
}

pub(crate) fn require_public_fdm_gpu_charge_runtime_selection(
    charge_plan_active: bool,
    requested_device: &str,
    resolution: &EngineResolution<FdmEngine>,
) -> Result<(), RunError> {
    if !charge_plan_active {
        return Ok(());
    }
    if requested_device == "gpu"
        && resolution.engine == FdmEngine::CudaFdm
        && resolution.fallback.is_none()
    {
        return Ok(());
    }
    Err(RunError {
        message: format!(
            "fdm_gpu_charge_runtime_scope_rejected: requested_device={requested_device}; resolved_engine={}; required=explicit_gpu+cuda_available+no_cpu_fallback; fallback=none",
            fdm_engine_id(resolution.engine)
        ),
    })
}

pub(crate) fn runtime_execution_mode_is_strict(problem: &ProblemIR) -> bool {
    problem.validation_profile.execution_mode == fullmag_ir::ExecutionMode::Strict
        && runtime_selection(problem)
            .and_then(|selection| selection.get("execution_mode"))
            .is_none_or(|value| value.as_str() == Some("strict"))
}

fn has_prescribed_zeeman_mask_antenna(problem: &ProblemIR) -> bool {
    problem.current_modules.iter().any(|module| {
        matches!(
            module,
            fullmag_ir::CurrentModuleIR::AntennaFieldSource {
                model: fullmag_ir::AntennaFieldSourceModelIR::PrescribedZeemanMask,
                ..
            }
        )
    })
}

fn problem_has_enabled_frozen_spins(problem: &ProblemIR) -> bool {
    problem
        .magnetization_constraints
        .iter()
        .any(|constraint| constraint.frozen_spins().enabled)
}

pub(crate) fn reject_frozen_spins_cuda_execution(problem: &ProblemIR) -> Result<(), RunError> {
    // The native single-grid CUDA lane now validates and consumes the
    // append-only mask/reference ABI. Unsupported multilayer plans are
    // rejected by the canonical FDM planner before reaching this hook.
    let _ = problem;
    Ok(())
}

pub(crate) fn reject_frozen_spins_cuda_plan_execution(plan: &FdmPlanIR) -> Result<(), RunError> {
    // Capability negotiation is performed by NativeFdmBackend::create(),
    // after the compiled native library reports its feature bits. Keeping the
    // generic planner hook permissive avoids a stale source-level rejection.
    let _ = plan;
    Ok(())
}

pub(crate) fn reject_frozen_spins_fem_execution(problem: &ProblemIR) -> Result<(), RunError> {
    if problem_has_enabled_frozen_spins(problem) {
        if runtime_fem_order(problem) > 1 {
            return Err(RunError {
                message: "frozen_spins_fem_fe_order_unsupported: fe_order > 1 is not supported with frozen spins without explicit high-order true-DOF map".to_string(),
            });
        }
    }
    Ok(())
}

pub(crate) fn reject_frozen_spins_fem_plan_execution(plan: &FemPlanIR) -> Result<(), RunError> {
    if plan.frozen_spins.is_some() {
        if plan.fe_order > 1 {
            return Err(RunError {
                message: "frozen_spins_fem_fe_order_unsupported: fe_order > 1 is not supported with frozen spins without explicit high-order true-DOF map".to_string(),
            });
        }
    }
    Ok(())
}

pub(crate) fn runtime_fem_policy(problem: &ProblemIR) -> &'static str {
    match runtime_device(problem) {
        Some("cpu") => "cpu",
        Some("cuda") | Some("gpu") => "gpu",
        _ => "auto",
    }
}

fn resolve_requested_fdm_policy(
    problem: &ProblemIR,
    env_val: Option<&str>,
) -> Result<(&'static str, Option<String>), RunError> {
    let ir_policy = runtime_fdm_policy(problem);
    let authored_policy = match runtime_device(problem) {
        Some("cpu") => "cpu",
        Some("cuda") | Some("gpu") => "cuda",
        _ => "auto",
    };
    match env_val {
        Some(env_raw) => {
            let normalized_env = normalize_fdm_execution_policy(env_raw)?;
            let warning = (authored_policy != "auto" && normalized_env != authored_policy)
                .then(|| {
                    format!(
                        "FULLMAG_FDM_EXECUTION={} overrides script runtime_selection.device={}",
                        env_raw, authored_policy
                    )
                });
            Ok((normalized_env, warning))
        }
        None => Ok((ir_policy, None)),
    }
}

/// Resolve which FDM engine to use based on environment and availability.
pub(crate) fn resolve_fdm_engine_with_trail(
    problem: &ProblemIR,
) -> Result<EngineResolution<FdmEngine>, RunError> {
    apply_runtime_gpu_index(problem, "fdm");
    let env_val = std::env::var("FULLMAG_FDM_EXECUTION").ok();
    let (policy, override_warning) = resolve_requested_fdm_policy(problem, env_val.as_deref())?;
    if let Some(message) = override_warning {
        runtime_warn_once(&message);
    }

    // Explicit ADR-0032 realization selection: never silently switches default
    // `device="cpu"` runs away from `fdm_cpu_reference`.
    if policy == "fdm_cpu_native_hpc"
        || (policy != "cuda" && explicit_fdm_cpu_native_hpc_requested(problem))
    {
        return Ok(EngineResolution {
            engine: FdmEngine::CpuNativeHpc,
            fallback: None,
        });
    }

    let availability_route = crate::fdm::gpu::cuda::route::resolve_fdm_gpu_availability_route(
        policy,
        native_fdm::is_cuda_available(),
    )?;
    let resolution = match availability_route {
        crate::fdm::gpu::cuda::route::FdmGpuAvailabilityRoute::CpuRequested => EngineResolution {
            engine: FdmEngine::CpuReference,
            fallback: None,
        },
        crate::fdm::gpu::cuda::route::FdmGpuAvailabilityRoute::Cuda => EngineResolution {
            engine: FdmEngine::CudaFdm,
            fallback: None,
        },
        crate::fdm::gpu::cuda::route::FdmGpuAvailabilityRoute::CpuAutoFallback { reason } => {
            EngineResolution {
                engine: FdmEngine::CpuReference,
                fallback: Some(runtime_fallback(
                    fdm_engine_id(FdmEngine::CudaFdm),
                    fdm_engine_id(FdmEngine::CpuReference),
                    reason,
                    "preferred CUDA FDM runtime is unavailable; using CPU reference engine"
                        .to_string(),
                )),
            }
        }
    };

    if resolution.engine == FdmEngine::CudaFdm {
        reject_frozen_spins_cuda_execution(problem)?;
    }

    if resolution.engine == FdmEngine::CudaFdm && has_prescribed_zeeman_mask_antenna(problem) {
        if policy == "cuda" {
            return Err(RunError {
                message: "FDM CUDA execution was requested, but CUDA FDM currently does not support prescribed_zeeman_mask antenna sources (fallback_reason=antenna_zeeman_mask_force_cpu)".to_string(),
            });
        }
        let message = "FDM engine falling back to CPU reference — CUDA FDM currently does not support prescribed_zeeman_mask antenna sources (fallback_reason=antenna_zeeman_mask_force_cpu)".to_string();
        runtime_warn_once(&message);
        return Ok(EngineResolution {
            engine: FdmEngine::CpuReference,
            fallback: Some(runtime_fallback(
                fdm_engine_id(FdmEngine::CudaFdm),
                fdm_engine_id(FdmEngine::CpuReference),
                "antenna_zeeman_mask_force_cpu",
                message,
            )),
        });
    }

    Ok(resolution)
}

pub(crate) fn resolve_fdm_engine(problem: &ProblemIR) -> Result<FdmEngine, RunError> {
    resolve_fdm_engine_with_trail(problem).map(|resolution| resolution.engine)
}

pub(crate) fn resolve_fdm_engine_for_plan_with_trail(
    problem: &ProblemIR,
    plan: &FdmPlanIR,
) -> Result<EngineResolution<FdmEngine>, RunError> {
    let requested_device = public_fdm_gpu_charge_device_request(problem);
    let resolution = resolve_fdm_engine_with_trail(problem)?;
    if resolution.engine == FdmEngine::CudaFdm {
        reject_frozen_spins_cuda_plan_execution(plan)?;
    }
    require_public_fdm_gpu_charge_runtime_selection(
        !plan.fdm_gpu_charge_transports.is_empty(),
        &requested_device,
        &resolution,
    )?;
    Ok(resolution)
}

pub(crate) fn runtime_fem_order(problem: &ProblemIR) -> u32 {
    problem
        .backend_policy
        .discretization_hints
        .as_ref()
        .and_then(|hints| hints.fem.as_ref())
        .map(|hints| hints.order)
        .unwrap_or(1)
}

pub(crate) fn fem_gpu_execution_forced() -> bool {
    let snapshot = FemSelectionEnvSnapshot::capture();
    snapshot.all_in_gpu_requested()
        || matches!(snapshot.execution.as_deref(), Some("gpu" | "cuda"))
}

/// Whether the environment carries a FEM device request.
pub(crate) fn fem_device_requested_by_environment() -> bool {
    let snapshot = FemSelectionEnvSnapshot::capture();
    snapshot.execution.is_some() || snapshot.all_in_gpu_requested()
}

fn env_flag_enabled(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "on" | "yes")
    )
}

pub(crate) fn all_in_gpu_fem_env_requested() -> bool {
    FemSelectionEnvSnapshot::capture().all_in_gpu_requested()
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn all_in_gpu_fem_required() -> bool {
    all_in_gpu_fem_env_requested()
}

/// Match the FEM planner: only the Demag term enables a Poisson solve.
/// Device execution of local terms or exchange needs CUDA, but no GPU hypre.
pub(crate) fn fem_problem_uses_demag(problem: &ProblemIR) -> bool {
    problem
        .energy_terms
        .iter()
        .any(|term| matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }))
}

pub(crate) fn fem_policy_requires_gpu(policy: &str) -> bool {
    matches!(policy, "gpu" | "all_in_gpu")
}

thread_local! {
    static THREAD_FDM_GPU_INDEX: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
    static THREAD_FEM_GPU_INDEX: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

/// Record the problem's `runtime_selection.device_index` in a thread-local
/// slot instead of mutating process-global environment variables.
pub(crate) fn apply_runtime_gpu_index(problem: &ProblemIR, backend: &str) {
    let index = runtime_device_index(problem);
    match backend {
        "fdm" => {
            THREAD_FDM_GPU_INDEX.with(|slot| slot.set(index));
            sync_native_fdm_thread_cuda_device(index);
        }
        "fem" => THREAD_FEM_GPU_INDEX.with(|slot| slot.set(index)),
        _ => {}
    }
}

/// Synchronize the native CUDA FDM backend's thread-local device override with
/// Rust's thread-local `runtime_selection.device_index` (`< 0` clears it).
#[cfg(feature = "cuda")]
pub(crate) fn sync_native_fdm_thread_cuda_device(index: Option<u32>) {
    let ordinal = index
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(-1);
    unsafe {
        fullmag_fdm_sys::fullmag_fdm_set_thread_cuda_device(ordinal);
    }
}

#[cfg(not(feature = "cuda"))]
pub(crate) fn sync_native_fdm_thread_cuda_device(_index: Option<u32>) {}

/// Return the thread-local GPU device index requested via
/// `ProblemIR.runtime_selection.device_index` when neither the backend-specific
/// nor generic CUDA device environment variable is set.
pub(crate) fn fallback_runtime_gpu_index(backend: &str) -> Option<u32> {
    let specific_env = match backend {
        "fdm" => "FULLMAG_FDM_GPU_INDEX",
        "fem" => "FULLMAG_FEM_GPU_INDEX",
        _ => return None,
    };
    if std::env::var_os(specific_env).is_some()
        || std::env::var_os("FULLMAG_CUDA_DEVICE_INDEX").is_some()
    {
        return None;
    }
    match backend {
        "fdm" => THREAD_FDM_GPU_INDEX.with(|slot| slot.get()),
        "fem" => THREAD_FEM_GPU_INDEX.with(|slot| slot.get()),
        _ => None,
    }
}

fn set_thread_gpu_index(backend: &str, index: Option<u32>) -> Option<u32> {
    match backend {
        "fdm" => {
            let prev = THREAD_FDM_GPU_INDEX.with(|slot| slot.replace(index));
            sync_native_fdm_thread_cuda_device(index);
            prev
        }
        "fem" => THREAD_FEM_GPU_INDEX.with(|slot| slot.replace(index)),
        _ => None,
    }
}

/// Active GPU device binding and optional transient compute lease held for the
/// lifetime of a single GPU solver invocation (ADR 0090).
pub(crate) struct BoundProblemGpu {
    pub(crate) provenance: fullmag_ir::GpuSelectionProvenanceIR,
    backend: &'static str,
    prev_thread_index: Option<u32>,
    changed_thread_index: bool,
    _reservation: Option<crate::gpu_reservations::ScopedGpuReservation>,
}

impl Drop for BoundProblemGpu {
    fn drop(&mut self) {
        if self.changed_thread_index {
            set_thread_gpu_index(self.backend, self.prev_thread_index);
        }
    }
}

fn env_pinned_gpu_ordinal(backend: &str) -> Option<u32> {
    let specific = match backend {
        "fdm" => "FULLMAG_FDM_GPU_INDEX",
        "fem" => "FULLMAG_FEM_GPU_INDEX",
        _ => return None,
    };
    std::env::var(specific)
        .ok()
        .or_else(|| std::env::var("FULLMAG_CUDA_DEVICE_INDEX").ok())
        .and_then(|raw| raw.trim().parse::<u32>().ok())
}

fn env_single_pinned_gpu_uuid() -> Option<String> {
    let raw = std::env::var("CUDA_VISIBLE_DEVICES").ok()?;
    let parts: Vec<&str> = raw
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() == 1 {
        crate::gpu_reservations::normalize_gpu_uuid(parts[0])
    } else {
        None
    }
}

/// Resolve and bind the physical GPU for a GPU solver invocation, enforcing
/// `ComputeResourcesIR.gpu`, architecture compatibility, and cross-process
/// reservations while recording full provenance (ADR 0090).
pub(crate) fn resolve_and_bind_problem_gpu(
    problem: &ProblemIR,
    backend: &'static str,
    explicit_owner_id: Option<&str>,
) -> Result<Option<BoundProblemGpu>, RunError> {
    use crate::gpu_inventory::{discover_host_gpus, GpuInventoryOptions};
    use crate::gpu_reservations::{
        normalize_gpu_uuid, now_unix_ms, GpuReservationError, GpuReservationOwnerKind,
        GpuReservationRegistry, GpuReservationRequest, ScopedGpuReservation,
        DEFAULT_COMPUTE_RESERVATION_TTL_MS,
    };
    use crate::gpu_selector::{select_gpu, GpuSelectionRequest};
    use fullmag_ir::{
        ComputeResourcesIR, GpuAllocationModeIR, GpuSelectionPolicyIR, GpuSelectionProvenanceIR,
        GpuSelectorIR,
    };

    let gpu_resources = ComputeResourcesIR::from_problem(problem)
        .map_err(|reason| RunError { message: reason })?
        .and_then(|res| res.gpu);
    let requested_index = runtime_device_index(problem);
    let owner_id = explicit_owner_id
        .map(str::to_string)
        .or_else(|| {
            problem
                .problem_meta
                .runtime_metadata
                .get("gpu_reservation_owner_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            std::env::var("FULLMAG_GPU_RESERVATION_OWNER_ID")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let registry = GpuReservationRegistry::open_default();
    let pinned_ordinal = env_pinned_gpu_ordinal(backend);
    let pinned_uuid = env_single_pinned_gpu_uuid();

    // If supervisor or explicit process env already pinned this process to a
    // single GPU, validate requested constraints against that pinned GPU and
    // record provenance without clobbering env precedence.
    if pinned_ordinal.is_some() || pinned_uuid.is_some() {
        let snapshot = discover_host_gpus(&registry, &GpuInventoryOptions::default());
        let matched = snapshot.devices.iter().find(|dev| {
            if let Some(ref target_uuid) = pinned_uuid {
                dev.uuid == *target_uuid
            } else if let Some(ord) = pinned_ordinal {
                dev.cuda_ordinal == Some(ord) || dev.host_index == ord
            } else {
                false
            }
        });
        if let Some(dev) = matched {
            if let Some(ref req) = gpu_resources {
                if matches!(req.selector, GpuSelectorIR::AllowList | GpuSelectorIR::Required)
                    && !req.device_uuids.is_empty()
                {
                    let allowed: Vec<String> = req
                        .device_uuids
                        .iter()
                        .filter_map(|u| normalize_gpu_uuid(u))
                        .collect();
                    if !allowed.iter().any(|u| u == &dev.uuid) {
                        return Err(RunError {
                            message: format!(
                                "gpu_selection_mismatch: process is pinned to {} ({}), which is outside requested {:?} ({})",
                                dev.uuid,
                                dev.name,
                                req.selector,
                                allowed.join(", ")
                            ),
                        });
                    }
                }
                if let Some(min_vram) = req.vram_per_device_bytes {
                    if dev.memory_total_bytes < min_vram {
                        return Err(RunError {
                            message: format!(
                                "gpu_insufficient_vram: pinned GPU {} ({}) has {} bytes total VRAM, below requested {} bytes",
                                dev.uuid, dev.name, dev.memory_total_bytes, min_vram
                            ),
                        });
                    }
                }
                if !dev.arch_compatible {
                    return Err(RunError {
                        message: format!(
                            "gpu_arch_incompatible: pinned GPU {} ({}, sm_{}{}) is incompatible with compiled CUDA targets ({})",
                            dev.uuid,
                            dev.name,
                            dev.compute_capability_major,
                            dev.compute_capability_minor,
                            dev.arch_compatibility_reason
                                .as_deref()
                                .unwrap_or("compiled architecture mismatch")
                        ),
                    });
                }
            }
            let provenance = GpuSelectionProvenanceIR {
                requested_selector: gpu_resources
                    .as_ref()
                    .map(|g| g.selector)
                    .unwrap_or(GpuSelectorIR::AnyCompatible),
                requested_device_uuids: gpu_resources
                    .as_ref()
                    .map(|g| g.device_uuids.clone())
                    .unwrap_or_default(),
                requested_device_index: requested_index.map(|i| i as i32),
                selection_policy: gpu_resources
                    .as_ref()
                    .map(|g| g.selection_policy)
                    .unwrap_or(GpuSelectionPolicyIR::Auto),
                allocation_mode: gpu_resources
                    .as_ref()
                    .map(|g| g.allocation_mode)
                    .unwrap_or(GpuAllocationModeIR::OnCompute),
                min_vram_bytes: gpu_resources
                    .as_ref()
                    .and_then(|g| g.vram_per_device_bytes),
                resolved_gpu_uuid: Some(dev.uuid.clone()),
                resolved_gpu_ordinal: dev.cuda_ordinal.or(pinned_ordinal).map(|o| o as i32),
                resolved_gpu_name: Some(dev.name.clone()),
                resolved_compute_capability: Some(dev.compute_capability.clone()),
                selection_reason: Some(if dev.reservation.as_ref().is_some_and(|r| {
                    owner_id.as_deref() == Some(r.owner_id.as_str())
                }) {
                    "Pinned to session-reserved GPU".to_string()
                } else {
                    "Pinned by worker environment".to_string()
                }),
                reservation_id: dev.reservation.as_ref().map(|r| r.reservation_id.clone()),
            };
            return Ok(Some(BoundProblemGpu {
                provenance,
                backend,
                prev_thread_index: None,
                changed_thread_index: false,
                _reservation: None,
            }));
        }
        return Ok(None);
    }

    let request = GpuSelectionRequest {
        selector: gpu_resources
            .as_ref()
            .map(|g| g.selector)
            .unwrap_or(GpuSelectorIR::AnyCompatible),
        device_uuids: gpu_resources
            .as_ref()
            .map(|g| g.device_uuids.clone())
            .unwrap_or_default(),
        requested_device_index: requested_index,
        selection_policy: gpu_resources
            .as_ref()
            .map(|g| g.selection_policy)
            .unwrap_or(GpuSelectionPolicyIR::Auto),
        allocation_mode: gpu_resources
            .as_ref()
            .map(|g| g.allocation_mode)
            .unwrap_or(GpuAllocationModeIR::OnCompute),
        min_vram_bytes: gpu_resources
            .as_ref()
            .and_then(|g| g.vram_per_device_bytes),
        current_owner_id: owner_id.clone(),
        current_owner_generation: None,
        expected_prior_reservation: None,
        transferable_owner_id: None,
        transferable_owner_generation: None,
        transferable_owner_target: None,
        require_process_cuda_visibility: true,
    };

    let explicit_gpu_constraints = gpu_resources.is_some() || requested_index.is_some();

    for attempt in 0..3 {
        let snapshot = discover_host_gpus(&registry, &GpuInventoryOptions::default());
        if snapshot.devices.is_empty() && !explicit_gpu_constraints {
            return Ok(None);
        }
        let decision = select_gpu(&snapshot, &request).map_err(|err| RunError {
            message: err.to_string(),
        })?;
        let resolved_ordinal = decision.selected.cuda_ordinal.unwrap_or(0);
        let reservation = if decision.promoted_existing_reservation {
            None
        } else {
            let run_owner = owner_id.clone().unwrap_or_else(|| {
                format!("compute-{}-{}-{}", backend, std::process::id(), now_unix_ms())
            });
            match ScopedGpuReservation::acquire(
                registry.clone(),
                GpuReservationRequest {
                    gpu_uuid: decision.selected.uuid.clone(),
                    gpu_name: decision.selected.name.clone(),
                    gpu_ordinal_hint: decision.selected.cuda_ordinal,
                    owner_kind: GpuReservationOwnerKind::ComputeRun,
                    owner_id: run_owner,
                    owner_label: format!("{} compute ({})", backend.to_uppercase(), problem.problem_meta.name),
                    api_instance_id: None,
                    owner_generation: None,
                    ttl_ms: Some(DEFAULT_COMPUTE_RESERVATION_TTL_MS),
                    replace_owner_reservations: false,
                },
            ) {
                Ok(scoped) => Some(scoped),
                Err(GpuReservationError::Conflict { .. })
                    if attempt < 2
                        && matches!(
                            request.selector,
                            GpuSelectorIR::AnyCompatible | GpuSelectorIR::AllowList
                        ) =>
                {
                    continue;
                }
                Err(GpuReservationError::Storage(_)) => {
                    // If the reservation ledger path is read-only in a sandboxed
                    // run, proceed with the selected GPU without failing storage.
                    None
                }
                Err(err) => {
                    return Err(RunError {
                        message: format!("gpu_reservation_conflict: {err}"),
                    });
                }
            }
        };

        let reservation_id = reservation
            .as_ref()
            .map(|r| r.record().reservation_id.clone())
            .or_else(|| {
                decision
                    .selected
                    .reservation
                    .as_ref()
                    .map(|r| r.reservation_id.clone())
            });
        let prev_thread_index = set_thread_gpu_index(backend, Some(resolved_ordinal));
        let provenance = GpuSelectionProvenanceIR {
            requested_selector: gpu_resources
                .as_ref()
                .map(|g| g.selector)
                .unwrap_or(GpuSelectorIR::AnyCompatible),
            requested_device_uuids: gpu_resources
                .as_ref()
                .map(|g| g.device_uuids.clone())
                .unwrap_or_default(),
            requested_device_index: requested_index.map(|i| i as i32),
            selection_policy: gpu_resources
                .as_ref()
                .map(|g| g.selection_policy)
                .unwrap_or(GpuSelectionPolicyIR::Auto),
            allocation_mode: gpu_resources
                .as_ref()
                .map(|g| g.allocation_mode)
                .unwrap_or(GpuAllocationModeIR::OnCompute),
            min_vram_bytes: gpu_resources
                .as_ref()
                .and_then(|g| g.vram_per_device_bytes),
            resolved_gpu_uuid: Some(decision.selected.uuid.clone()),
            resolved_gpu_ordinal: Some(resolved_ordinal as i32),
            resolved_gpu_name: Some(decision.selected.name.clone()),
            resolved_compute_capability: Some(decision.selected.compute_capability.clone()),
            selection_reason: Some(decision.selection_reason),
            reservation_id,
        };
        return Ok(Some(BoundProblemGpu {
            provenance,
            backend,
            prev_thread_index,
            changed_thread_index: true,
            _reservation: reservation,
        }));
    }

    Err(RunError {
        message: "gpu_reservation_conflict: unable to acquire a free compatible GPU after contention retries".to_string(),
    })
}

/// One lock for every test that changes a FEM selection variable. All tests of
/// this crate share one process environment, so a lock per module is not enough.
#[cfg(test)]
pub(crate) static FEM_SELECTION_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Pins the FEM selection environment for one test and restores the previous
/// values when the test ends, also after a failed assertion.
#[cfg(test)]
pub(crate) struct FemSelectionEnvGuard {
    previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _lock: std::sync::MutexGuard<'static, ()>,
}

#[cfg(test)]
impl FemSelectionEnvGuard {
    /// Sets the listed variables and removes every other one.
    pub(crate) fn pin(values: &[(&str, &str)]) -> Self {
        let lock = FEM_SELECTION_ENV_LOCK.lock().expect("env mutex");
        let previous: Vec<_> = [
            "FULLMAG_FEM_EXECUTION",
            "FULLMAG_FEM_ALL_IN_GPU",
            "FULLMAG_FEM_GPU_MIN_NODES",
        ]
        .into_iter()
        .map(|key| (key, std::env::var_os(key)))
        .collect();
        for (key, _) in &previous {
            unsafe {
                match values.iter().find(|(name, _)| name == key) {
                    Some((_, value)) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self {
            previous,
            _lock: lock,
        }
    }
}

#[cfg(test)]
impl Drop for FemSelectionEnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.previous {
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        effective_fem_device_request_from_snapshot, effective_fem_device_request_from_sources,
        normalize_fdm_execution_policy, public_fdm_gpu_charge_device_request_from_sources,
        requested_registry_device_for_fdm, require_public_fdm_gpu_charge_runtime_selection,
        resolve_fdm_engine_with_trail, runtime_device, runtime_fdm_policy, FemSelectionEnvSnapshot,
    };
    use crate::solver_runtime::engine::{EngineResolution, FdmEngine};
    use fullmag_ir::{
        ConstraintActivationIR, EmptySelectionPolicyIR, FrozenReferencePolicyIR, FrozenSpinsIR,
        InactiveSelectionPolicyIR, MagnetizationConstraintIR, ProblemIR, SelectionExprIR,
        SelectionMembershipPolicyIR, FROZEN_SPINS_SCHEMA_VERSION,
    };
    use serde_json::Value;
    use std::sync::{LazyLock, Mutex};

    static ENV_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

    #[test]
    fn fdm_execution_policy_normalizes_gpu_alias_and_rejects_unknown_values() {
        assert_eq!(normalize_fdm_execution_policy("gpu").unwrap(), "cuda");
        assert_eq!(normalize_fdm_execution_policy("cuda").unwrap(), "cuda");
        assert_eq!(normalize_fdm_execution_policy("cpu").unwrap(), "cpu");
        assert_eq!(normalize_fdm_execution_policy("auto").unwrap(), "auto");
        assert!(normalize_fdm_execution_policy("unexpected").is_err());
    }

    #[test]
    fn public_gpu_charge_preserves_explicit_auto_and_unknown_environment_requests() {
        assert_eq!(
            public_fdm_gpu_charge_device_request_from_sources(Some("gpu"), None),
            "gpu"
        );
        assert_eq!(
            public_fdm_gpu_charge_device_request_from_sources(Some("cuda"), None),
            "gpu"
        );
        assert_eq!(
            public_fdm_gpu_charge_device_request_from_sources(Some("gpu"), Some("auto")),
            "auto"
        );
        assert_eq!(
            public_fdm_gpu_charge_device_request_from_sources(Some("gpu"), Some("unexpected")),
            "unexpected"
        );
        assert_eq!(
            public_fdm_gpu_charge_device_request_from_sources(Some("auto"), Some("cuda")),
            "gpu"
        );
    }

    #[test]
    fn public_gpu_charge_rejects_every_non_gpu_runtime_request() {
        let resolved_cuda = EngineResolution {
            engine: FdmEngine::CudaFdm,
            fallback: None,
        };
        for requested in ["cpu", "auto", "unexpected"] {
            let error =
                require_public_fdm_gpu_charge_runtime_selection(true, requested, &resolved_cuda)
                    .expect_err("public GPU charge must require an explicit GPU request");
            assert!(
                error
                    .message
                    .contains("fdm_gpu_charge_runtime_scope_rejected")
                    && error
                        .message
                        .contains(&format!("requested_device={requested}"))
                    && error.message.contains("fallback=none"),
                "{}",
                error.message
            );
        }
    }

    #[test]
    fn public_gpu_charge_rejects_unavailable_cuda_without_cpu_fallback() {
        let resolved_cpu = EngineResolution {
            engine: FdmEngine::CpuReference,
            fallback: None,
        };
        let error = require_public_fdm_gpu_charge_runtime_selection(true, "gpu", &resolved_cpu)
            .expect_err("public GPU charge must fail when CUDA is unavailable");
        assert!(
            error
                .message
                .contains("fdm_gpu_charge_runtime_scope_rejected")
                && error.message.contains("resolved_engine=fdm_cpu_reference")
                && error.message.contains("fallback=none"),
            "{}",
            error.message
        );
    }

    #[test]
    fn public_gpu_charge_accepts_only_explicit_cuda_without_fallback() {
        let resolved_cuda = EngineResolution {
            engine: FdmEngine::CudaFdm,
            fallback: None,
        };
        require_public_fdm_gpu_charge_runtime_selection(true, "gpu", &resolved_cuda)
            .expect("explicit GPU plus CUDA must pass");
        require_public_fdm_gpu_charge_runtime_selection(false, "auto", &resolved_cuda)
            .expect("legacy FDM plans retain their current selection policy");

        let cuda_with_fallback = EngineResolution {
            engine: FdmEngine::CudaFdm,
            fallback: Some(crate::solver_runtime::diagnostics::runtime_fallback(
                "fdm_cuda",
                "fdm_cpu_reference",
                "test_fallback",
                "test fallback".into(),
            )),
        };
        let error =
            require_public_fdm_gpu_charge_runtime_selection(true, "gpu", &cuda_with_fallback)
                .expect_err("public GPU charge must reject every fallback trail");
        assert!(error.message.contains("fallback=none"));
    }

    #[test]
    fn fem_effective_request_collision_matrix_is_deterministic() {
        for script in ["cpu", "auto", "gpu"] {
            assert_eq!(
                effective_fem_device_request_from_sources(Some(script), None, None, false),
                script
            );
            for execution_env in ["cpu", "auto", "gpu"] {
                assert_eq!(
                    effective_fem_device_request_from_sources(
                        Some(script),
                        None,
                        Some(execution_env),
                        false,
                    ),
                    execution_env,
                    "FULLMAG_FEM_EXECUTION must override script device"
                );
                assert_eq!(
                    effective_fem_device_request_from_sources(
                        Some(script),
                        None,
                        Some(execution_env),
                        true,
                    ),
                    "gpu",
                    "FULLMAG_FEM_ALL_IN_GPU must override both script and execution env"
                );
            }
        }
    }

    #[test]
    fn fem_effective_request_is_derived_from_one_immutable_environment_snapshot() {
        let snapshot = FemSelectionEnvSnapshot::from_sources(Some("cpu"), Some("true"));
        assert_eq!(
            effective_fem_device_request_from_snapshot(Some("auto"), Some("cpu"), &snapshot),
            "gpu"
        );
        assert_eq!(snapshot.execution.as_deref(), Some("cpu"));
        assert_eq!(snapshot.all_in_gpu.as_deref(), Some("true"));
    }

    #[test]
    fn fem_environment_value_is_trimmed_and_an_empty_one_is_not_a_request() {
        for (value, expected) in [
            ("GPU", Some("gpu")),
            (" cuda ", Some("cuda")),
            ("", None),
            ("  ", None),
        ] {
            let snapshot = FemSelectionEnvSnapshot::from_sources(Some(value), None);
            assert_eq!(snapshot.execution.as_deref(), expected, "{value:?}");
            assert_eq!(
                effective_fem_device_request_from_snapshot(Some("gpu"), None, &snapshot),
                "gpu",
                "{value:?}"
            );
        }
    }

    #[test]
    fn managed_override_is_separate_from_script_and_below_live_environment_priority() {
        assert_eq!(
            effective_fem_device_request_from_sources(Some("auto"), Some("cpu"), None, false,),
            "cpu",
        );
        assert_eq!(
            effective_fem_device_request_from_sources(
                Some("auto"),
                Some("cpu"),
                Some("gpu"),
                false,
            ),
            "gpu",
        );
    }

    #[test]
    fn script_forced_gpu_fails_closed_when_cuda_is_unavailable() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            Value::Object(
                [("device".to_string(), Value::String("gpu".to_string()))]
                    .into_iter()
                    .collect(),
            ),
        );
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }

        let error = resolve_fdm_engine_with_trail(&problem)
            .expect_err("a script-forced GPU request must not fall back to CPU");

        assert!(error.message.contains("CUDA backend is not available"));
    }

    #[test]
    fn auto_fdm_gpu_miss_keeps_a_cpu_fallback_trail() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            Value::Object(
                [("device".to_string(), Value::String("auto".to_string()))]
                    .into_iter()
                    .collect(),
            ),
        );
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }

        let resolution = resolve_fdm_engine_with_trail(&problem)
            .expect("auto FDM request should select an available engine");

        assert_eq!(resolution.engine, super::FdmEngine::CpuReference);
        let fallback = resolution
            .fallback
            .expect("unavailable CUDA must remain visible for auto FDM");
        assert_eq!(fallback.reason, "fdm_cuda_unavailable");
    }

    #[test]
    fn managed_cpu_override_resolves_cpu_without_fallback_while_script_stays_auto() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "auto"}),
        );
        problem.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            serde_json::json!({"device": "cpu", "source": "managed_launcher"}),
        );
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }

        let resolution = resolve_fdm_engine_with_trail(&problem)
            .expect("managed CPU override should select the CPU engine");

        assert_eq!(resolution.engine, FdmEngine::CpuReference);
        assert!(resolution.fallback.is_none());
        assert_eq!(runtime_device(&problem), Some("auto"));
        assert_eq!(requested_registry_device_for_fdm(&problem), "cpu");
        assert_eq!(runtime_fdm_policy(&problem), "cpu");
    }

    #[test]
    fn managed_cpu_override_cannot_weaken_authored_gpu_request() {
        let _guard = ENV_LOCK.lock().expect("lock FDM execution environment");
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu"}),
        );
        problem.problem_meta.runtime_metadata.insert(
            "runtime_device_override".to_string(),
            serde_json::json!({"device": "cpu", "source": "managed_launcher"}),
        );
        unsafe {
            std::env::remove_var("FULLMAG_FDM_EXECUTION");
        }

        let resolution = resolve_fdm_engine_with_trail(&problem);
        if super::native_fdm::is_cuda_available() {
            let resolution = resolution
                .expect("an authored GPU request must remain on CUDA when CUDA is available");
            assert_eq!(resolution.engine, FdmEngine::CudaFdm);
            assert!(resolution.fallback.is_none());
        } else {
            let error =
                resolution.expect_err("an authored GPU request must not fall back to managed CPU");
            assert!(error.message.contains("CUDA backend is not available"));
        }
        assert_eq!(runtime_device(&problem), Some("gpu"));
        assert_eq!(requested_registry_device_for_fdm(&problem), "gpu");
        assert_eq!(runtime_fdm_policy(&problem), "cuda");
    }

    #[test]
    fn frozen_spins_cuda_guard_allows_authored_problem_constraints_until_native_capability_check() {
        let mut problem = ProblemIR::bootstrap_example();
        problem
            .magnetization_constraints
            .push(MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
                schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
                id: "pin-strip".to_string(),
                name: "Pinned strip".to_string(),
                enabled: true,
                selector: SelectionExprIR::AllMagnetic {},
                reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
                membership: SelectionMembershipPolicyIR::Static {},
                activation: ConstraintActivationIR::AllStages {},
                empty_selection: EmptySelectionPolicyIR::Error,
                inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
            }));

        super::reject_frozen_spins_cuda_execution(&problem)
            .expect("native CUDA capability negotiation owns the final gate");
    }

    #[test]
    fn frozen_spins_fem_guard_rejects_unsupported_fe_order() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fem: Some(fullmag_ir::FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 2,
                hmax: 1.0,
                mesh: None,
                demag_solver_policy: None,
            }),
            fdm: None,
            hybrid: None,
        });
        problem
            .magnetization_constraints
            .push(MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
                schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
                id: "pin-strip".to_string(),
                name: "Pinned strip".to_string(),
                enabled: true,
                selector: SelectionExprIR::AllMagnetic {},
                reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
                membership: SelectionMembershipPolicyIR::Static {},
                activation: ConstraintActivationIR::AllStages {},
                empty_selection: EmptySelectionPolicyIR::Error,
                inactive_selection: InactiveSelectionPolicyIR::WarnAndIntersect,
            }));

        let error = super::reject_frozen_spins_fem_execution(&problem)
            .expect_err("high-order FEM must reject frozen spins without explicit true-DOF map");
        assert!(error
            .message
            .starts_with("frozen_spins_fem_fe_order_unsupported:"));

        problem
            .backend_policy
            .discretization_hints
            .as_mut()
            .unwrap()
            .fem
            .as_mut()
            .unwrap()
            .order = 1;
        assert!(
            super::reject_frozen_spins_fem_execution(&problem).is_ok(),
            "P1 FEM must accept frozen spins on qualified lanes"
        );
    }

    #[test]
    fn apply_runtime_gpu_index_uses_thread_local_without_mutating_process_env() {
        let _guard = ENV_LOCK.lock().expect("lock runtime GPU index environment");
        let prev_fdm = std::env::var_os("FULLMAG_FDM_GPU_INDEX");
        let prev_fem = std::env::var_os("FULLMAG_FEM_GPU_INDEX");
        let prev_cuda = std::env::var_os("FULLMAG_CUDA_DEVICE_INDEX");
        unsafe {
            std::env::remove_var("FULLMAG_FDM_GPU_INDEX");
            std::env::remove_var("FULLMAG_FEM_GPU_INDEX");
            std::env::remove_var("FULLMAG_CUDA_DEVICE_INDEX");
        }

        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "gpu", "device_index": 3}),
        );
        super::apply_runtime_gpu_index(&problem, "fdm");
        super::apply_runtime_gpu_index(&problem, "fem");

        assert!(std::env::var_os("FULLMAG_FDM_GPU_INDEX").is_none());
        assert!(std::env::var_os("FULLMAG_FEM_GPU_INDEX").is_none());
        assert!(std::env::var_os("FULLMAG_CUDA_DEVICE_INDEX").is_none());
        assert_eq!(super::fallback_runtime_gpu_index("fdm"), Some(3));
        assert_eq!(super::fallback_runtime_gpu_index("fem"), Some(3));

        // Explicit environment variables retain higher precedence than ProblemIR metadata.
        unsafe {
            std::env::set_var("FULLMAG_FDM_GPU_INDEX", "1");
        }
        assert_eq!(super::fallback_runtime_gpu_index("fdm"), None);
        assert_eq!(super::fallback_runtime_gpu_index("fem"), Some(3));
        unsafe {
            std::env::remove_var("FULLMAG_FDM_GPU_INDEX");
        }

        // Subsequent problems without device_index clear the thread-local slot.
        let clean_problem = ProblemIR::bootstrap_example();
        super::apply_runtime_gpu_index(&clean_problem, "fdm");
        super::apply_runtime_gpu_index(&clean_problem, "fem");
        assert_eq!(super::fallback_runtime_gpu_index("fdm"), None);
        assert_eq!(super::fallback_runtime_gpu_index("fem"), None);

        unsafe {
            if let Some(value) = prev_fdm {
                std::env::set_var("FULLMAG_FDM_GPU_INDEX", value);
            }
            if let Some(value) = prev_fem {
                std::env::set_var("FULLMAG_FEM_GPU_INDEX", value);
            }
            if let Some(value) = prev_cuda {
                std::env::set_var("FULLMAG_CUDA_DEVICE_INDEX", value);
            }
        }
    }

    #[test]
    fn fdm_env_override_suppresses_warning_for_auto_and_alias_match_but_warns_on_authored_conflict(
    ) {
        let mut auto_with_gpu_override = ProblemIR::bootstrap_example();
        auto_with_gpu_override.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "auto"}),
        );
        auto_with_gpu_override
            .problem_meta
            .runtime_metadata
            .insert(
                "runtime_device_override".to_string(),
                serde_json::json!({"device": "gpu", "source": "managed_launcher"}),
            );
        assert_eq!(
            super::resolve_requested_fdm_policy(&auto_with_gpu_override, Some("gpu"))
                .expect("auto + gpu resolves cleanly"),
            ("cuda", None),
        );

        let mut authored_cuda = ProblemIR::bootstrap_example();
        authored_cuda.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cuda"}),
        );
        assert_eq!(
            super::resolve_requested_fdm_policy(&authored_cuda, Some("gpu"))
                .expect("gpu alias matches authored cuda"),
            ("cuda", None),
        );

        let mut authored_cpu = ProblemIR::bootstrap_example();
        authored_cpu.problem_meta.runtime_metadata.insert(
            "runtime_selection".to_string(),
            serde_json::json!({"device": "cpu"}),
        );
        let (policy, warning) =
            super::resolve_requested_fdm_policy(&authored_cpu, Some("gpu"))
                .expect("explicit gpu overrides authored cpu");
        assert_eq!(policy, "cuda");
        assert_eq!(
            warning.as_deref(),
            Some("FULLMAG_FDM_EXECUTION=gpu overrides script runtime_selection.device=cpu"),
        );
    }

    #[test]
    fn nonlinear_gpu_never_falls_back_or_promotes_auto_on_a_conflicting_override() {
        for device in ["auto", "cpu"] {
            assert!(super::nonlinear_request_from_sources(Some("gpu"), device).is_err());
            assert!(super::nonlinear_request_from_sources(Some(device), "gpu").is_err());
        }
        assert!(super::nonlinear_request_from_sources(None, "gpu").is_err());
        assert_eq!(super::nonlinear_request_from_sources(Some("cuda"), "gpu").unwrap(), "gpu");
        assert_eq!(super::nonlinear_request_from_sources(Some("auto"), "cpu").unwrap(), "auto");
        assert_eq!(super::nonlinear_request_from_sources(Some("cpu"), "auto").unwrap(), "cpu");
    }

    #[test]
    fn nonlinear_gpu_precision_and_mode_read_the_canonical_selection_fields() {
        let mut problem = ProblemIR::bootstrap_example();
        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({
                "device": "gpu",
                "execution_precision": "double",
                "execution_mode": "strict"
            }),
        );
        assert_eq!(super::runtime_precision(&problem), "double");
        assert_eq!(super::runtime_execution_mode(&problem), "strict");

        problem.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            serde_json::json!({"device": "gpu", "precision": "single", "execution_mode": "extended"}),
        );
        assert_eq!(super::runtime_precision(&problem), "single");
        assert_eq!(super::runtime_execution_mode(&problem), "extended");
    }
}
