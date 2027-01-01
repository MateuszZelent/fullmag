//! Safe Rust wrapper around the native MFEM/libCEED FEM backend scaffold.
//!
//! Current stage:
//! - stable C ABI and Rust wrapper
//! - availability probing
//! - native MFEM/libCEED/hypre time-domain FEM execution
//! - mesh-native Poisson demag on shared-domain meshes with air

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use fullmag_fem_sys as ffi;

mod availability;
// A modeled-domain contribution, not a complete closed-circuit field.
#[allow(dead_code)]
pub(crate) mod accepted_external_lead;
// The owned charge ABI is a prerequisite, not yet a closed Oersted producer.
#[allow(dead_code)]
pub(crate) mod accepted_terminal_charge;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod charge_transport;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod autonomous_orbit;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod driven_frc;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod floquet_hill;
mod eigen;
mod frequency_domain;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod nonlinear_orbit;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod nonlinear_gpu_execution;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod waveguide_orbit;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod mtj_interfaces;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod mtj_transport;
mod plan;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod lagrange_p2;
mod p2_magnetization;
pub use p2_magnetization::{p2_magnetization_space, P2MagnetizationSpace};
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
mod object_average;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod indexed_geometry;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod runtime_info;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod stage_coupled;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod stage_oersted;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod stage_transport;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod steady_transport;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) mod tier2_spin_transport;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub use mtj_transport::{solve_fem_mtj_tunnel_transport_cpu, FemTunnelOracleResult};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub use tier2_spin_transport::{
    attempt_fem_tier2_pgbb_relax_step, run_fem_tier2_spin_transport_session,
    FemTier2FieldsSnapshot, FemTier2InterfaceObsSummary, FemTier2SessionResult,
    FemTier2SpinStateSummary,
};

/// Returns the `SolvedAntennaDrive` ID consumed by an MTJ circuit field line, if any.
pub(crate) fn mtj_circuit_consumed_antenna_drive_id(plan: &fullmag_ir::FemPlanIR) -> Option<&str> {
    match plan
        .mtj_interfaces
        .as_ref()
        .and_then(|mtj| mtj.tunnel_transport.as_ref())
        .and_then(|tr| tr.oersted.field_line_basis.as_ref())
    {
        Some(fullmag_ir::mtj::ResolvedFdmMtjFieldLineBasisIR::SolvedAntennaDrive {
            drive_id,
            ..
        }) => Some(drive_id.as_str()),
        _ => None,
    }
}
#[allow(unused_imports)]
pub(crate) use availability::{
    is_cpu_available, is_gpu_available, native_availability, native_frequency_domain_availability,
    FrequencyDomainAvailability, FrequencyDomainAvailabilityRequest,
    FrequencyDomainPhaseConvention, FrequencyDomainStudyKind, FrequencyDomainSweepProgress,
    GpuAvailability,
};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use charge_transport::{
    execute_native_fem_antenna_field_solve_plan_interruptible,
    execute_native_fem_charge_transport_plans,
};
#[allow(unused_imports)]
pub(crate) use eigen::{gpu_eigen_dense_solve, GpuEigenResult};
#[cfg(test)]
pub(crate) use frequency_domain::measured_modal_gpu_attestation_fixture;
#[allow(unused_imports)]
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use frequency_domain::solve_native_modal_eigen_with_mtj_extension;
#[allow(unused_imports)]
pub(crate) use frequency_domain::{
    bernstein_gmres_floor, bernstein_reservation, solve_native_driven_frequency_response,
    solve_native_driven_response_contract,
    solve_native_modal_eigen, validate_planned_modal_execution_attestation,
    NativeDrivenFrequencyResponseDmiElement, NativeDrivenFrequencyResponseDmiKind,
    NativeDrivenFrequencyResponseExchangeEdge, NativeDrivenFrequencyResponseFloquetPeriodicPair,
    NativeDrivenFrequencyResponseMfemOperatorProblem,
    NativeDrivenFrequencyResponsePeriodicAirboxCoupledBlockProblem,
    NativeDrivenFrequencyResponsePeriodicNodePair, NativeDrivenFrequencyResponseRequest,
    NativeDrivenFrequencyResponseResult, NativeDrivenFrequencyResponseTinyValidationProblem,
    NativeDrivenResponseContractRequest, NativeFrequencyDomainCancelCallback,
    NativeFrequencyDomainContractResult, NativeFrequencyDomainExecutionLane,
    NativeFrequencyDomainProgress, NativeFrequencyDomainProgressCallback,
    NativeFrequencyDomainStatus, NativeModalComplex64, NativeModalEigenCsrMatrixView,
    NativeModalEigenFloquetPeriodicPair, NativeModalEigenMfemOperatorProblem,
    NativeModalEigenPoissonAirboxBlockProblem, NativeModalEigenRequest,
    NativeModalEigenSharedDomainProblem, NativeModalEigenSparseOperatorProblem, NativeModalEigenTypedResult,
    NativeModalExecutionTarget, NativeModalGpuAttestation, NativeModalGpuOperatorKind,
    NativeModalIecPair, NativeModalInteractionsExtension,
};
#[allow(unused_imports)]
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use plan::resolved_native_fem_demag_solver_policy;
#[allow(unused_imports)]
pub(crate) use plan::{
    native_fem_mfem_device_string_requests_gpu, native_fem_plan_requests_gpu_mfem_device,
};

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NativeFemGpuBbPreconditionerStatus {
    pub(crate) requested_policy: &'static str,
    pub(crate) resolved_enabled: bool,
    #[allow(dead_code)]
    pub(crate) last_iterations: u64,
    #[allow(dead_code)]
    pub(crate) last_relative_residual: f64,
    pub(crate) solver_kind: String,
    pub(crate) preconditioner_kind: String,
    pub(crate) fallback_reason: Option<String>,
}
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use runtime_info::{
    stage_completion_from_ffi, stage_completion_is_representability_stationary,
    strict_gpu_runtime_build_info, DeviceInfo, NativeFemDataResidency,
    NativeFemGpuDemagLinearSolverProvenance, NativeFemGpuRkPlanInfo, NativeFemGpuStateInfo,
};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use stage_coupled::StageM2CoupledProvider;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use stage_oersted::{plan_requests_stage_oersted_callback, StageOerstedProvider};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use stage_transport::{plan_requests_stage_transport_callback, StageTransportProvider};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use tier2_spin_transport::plan_has_tier2_spin_transport;
#[cfg(all(test, any(feature = "fem-gpu", feature = "fem-native")))]
pub(crate) use steady_transport::test_resolved_plan as test_resolved_steady_transport_plan;
#[allow(unused_imports)]
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) use steady_transport::{
    execute_native_fem_steady_transport_plans, solve_native_fem_steady_transport,
    solve_native_fem_steady_transport_rt0, solve_native_fem_prepared_closed_loop_classified,
    NativeFemPreparedClosedLoopChargeRequest, PreparedClosedLoopRuntimeBinding, NativeFemSurfaceRt0Profile,
    evaluate_retained_rt0_surface, evaluate_retained_rt0_direct, verify_retained_dtq_binding,
    NativeFemSteadyTransportBundle,
    NativeFemSteadyTransportExecution, NativeFemSteadyTransportGauge,
    NativeFemSteadyTransportInterface, NativeFemSteadyTransportRequest,
    NativeFemSteadyTransportResult, NativeFemSteadyTransportRt0Result,
};

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use crate::preview::mesh_quantity_active_mask;
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
use crate::preview::{
    build_mesh_preview_field_with_active_mask, build_mesh_scalar_preview_field_with_active_mask,
};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use crate::quantities::normalize_quantity_id;
use crate::quantities::QuantityId;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use crate::scalar_metrics::{single_object_scalars, weighted_object_scalars};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use crate::types::{
    FemMaterialFieldLocation, FemRepresentationReceipt, FemStateRepresentation,
    SolverAttemptRecord, StepStats,
};
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
use crate::types::{LivePreviewField, LivePreviewRequest, RunError};
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
use fullmag_engine::{dot, MU0};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use fullmag_ir::StageCompletionIR;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use plan::{
    has_slonczewski_stt, has_zhang_li_stt, native_fem_gpu_demag_mode,
    native_fem_precession_enabled, preserve_mixed_body_markers_for_runtime, refuse_gpu_demag_interval,
    single_precision_rejection,
};

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use sha2::{Digest, Sha256};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::collections::{BTreeSet, HashMap};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::ffi::c_void;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::ffi::CStr;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::io::Write;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::path::{Path, PathBuf};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::ptr;
#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
use std::sync::Arc;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
mod mesh_preparation;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub use mesh_preparation::prepare_fem_mesh_space;

/// The native cache owns only this thread's synchronous, fixed-equilibrium path.
#[cfg(feature = "fem-native")]
pub(crate) struct BdmmContinuation(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(feature = "fem-native")]
impl BdmmContinuation {
    pub(crate) fn begin() -> Result<Option<Self>, RunError> {
        // SAFETY: this guard is !Send and !Sync. A failed nested begin does
        // not create a second guard or destroy the original owner's cache.
        match unsafe { ffi::fullmag_fem_bdmm_path_begin_v1() } {
            ffi::FULLMAG_FEM_OK => Ok(Some(Self(std::marker::PhantomData))),
            ffi::FULLMAG_FEM_ERR_UNAVAILABLE => Ok(None),
            status => Err(RunError {
                message: format!("cannot start native BDMM continuation ({status})"),
            }),
        }
    }
}

#[cfg(feature = "fem-native")]
impl Drop for BdmmContinuation {
    fn drop(&mut self) {
        // SAFETY: begin succeeded on this thread and the scope ends exactly once.
        unsafe { ffi::fullmag_fem_bdmm_path_end_v1() }
    }
}

/// Own the native cuDSS cache for the synchronous k-point loop on this thread.
#[cfg(feature = "fem-gpu")]
pub(crate) struct ModalGpuPathCache(std::marker::PhantomData<std::rc::Rc<()>>);

#[cfg(feature = "fem-gpu")]
impl ModalGpuPathCache {
    pub(crate) fn begin() -> Result<Option<Self>, RunError> {
        // SAFETY: the guard cannot move to another thread. Only the owner
        // that successfully began the cache can call its matching end.
        match unsafe { ffi::fullmag_fem_modal_gpu_path_cache_begin_v1() } {
            ffi::FULLMAG_FEM_OK => Ok(Some(Self(std::marker::PhantomData))),
            ffi::FULLMAG_FEM_ERR_UNAVAILABLE => Ok(None),
            status => Err(RunError {
                message: format!("cannot begin native GPU k-path cache (status {status})"),
            }),
        }
    }
}

#[cfg(feature = "fem-gpu")]
impl Drop for ModalGpuPathCache {
    fn drop(&mut self) {
        // SAFETY: Drop runs on the same thread that entered the cache.
        unsafe { ffi::fullmag_fem_modal_gpu_path_cache_end_v1() }
    }
}

/// Release device resources before Windows starts detaching the solver DLLs.
///
/// # Safety
/// The caller must own the process, have drained all native FEM jobs and
/// handles, and never start another native job in this process.
#[cfg(all(windows, feature = "fem-gpu"))]
pub unsafe fn finalize_native_fem_process_runtime() -> Result<(), i32> {
    // SAFETY: the caller guarantees exclusive shutdown on the owner thread.
    let status = unsafe { ffi::fullmag_fem_process_runtime_finalize_v1() };
    match status {
        ffi::FULLMAG_FEM_OK => Ok(()),
        error => Err(error),
    }
}

/// Release the process-owned GPU modal runtime after the last native job.
#[cfg(feature = "fem-gpu")]
pub fn finalize_native_fem_gpu_modal_runtime() -> Result<(), i32> {
    // SAFETY: the caller invokes this at its process boundary, after its
    // native jobs complete. The native API serializes teardown with solves.
    let status = unsafe { ffi::fullmag_fem_modal_eigen_gpu_runtime_finalize() };
    match status {
        ffi::FULLMAG_FEM_OK | ffi::FULLMAG_FEM_ERR_UNAVAILABLE => Ok(()),
        error => Err(error),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn checked_native_finite(label: &str, value: f64) -> Result<f64, RunError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(RunError {
            message: format!("native FEM returned non-finite {label}"),
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn checked_native_nonnegative(label: &str, value: f64) -> Result<f64, RunError> {
    let value = checked_native_finite(label, value)?;
    if value >= 0.0 {
        Ok(value)
    } else {
        Err(RunError {
            message: format!("native FEM returned negative {label}"),
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn copy_demag_diagnostics(step_stats: &mut StepStats, ffi_stats: &ffi::fullmag_fem_step_stats) {
    step_stats.demag_potential_order = ffi_stats.demag_potential_order;
    step_stats.demag_potential_true_dof_count = ffi_stats.demag_potential_true_dof_count;
    step_stats.demag_variational_energy_joules = ffi_stats.demag_variational_energy_joules;
    step_stats.demag_recovered_field_energy_joules = ffi_stats.demag_recovered_field_energy_joules;
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn solver_attempt_decision(value: u32) -> Result<&'static str, RunError> {
    match value {
        1 => Ok("accepted"),
        2 => Ok("retry"),
        3 => Ok("failed"),
        _ => Err(RunError {
            message: format!("native FEM returned unknown solver attempt decision {value}"),
        }),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn solver_attempt_reason(value: u32) -> Result<&'static str, RunError> {
    const REASONS: [&str; 9] = [
        "within_tolerance",
        "error_above_tolerance",
        "dt_min_exhausted",
        "invalid_order",
        "invalid_bounds",
        "invalid_controller_limits",
        "invalid_timestep",
        "invalid_current_error",
        "invalid_previous_error",
    ];
    value
        .checked_sub(1)
        .and_then(|index| REASONS.get(index as usize).copied())
        .ok_or_else(|| RunError {
            message: format!("native FEM returned unknown solver attempt reason {value}"),
        })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn solver_attempt_error_norm_type(value: u32) -> Result<Option<&'static str>, RunError> {
    match value {
        ffi::FULLMAG_FEM_SOLVER_ERROR_NORM_NONE => Ok(None),
        ffi::FULLMAG_FEM_SOLVER_ERROR_NORM_MAX => Ok(Some("max")),
        ffi::FULLMAG_FEM_SOLVER_ERROR_NORM_MASS_WEIGHTED_RMS => Ok(Some("mass_weighted_rms")),
        _ => Err(RunError {
            message: format!("native FEM returned unknown solver error norm type {value}"),
        }),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn endpoint_cache_refresh_reason(value: u32) -> Result<&'static str, RunError> {
    match value {
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT => Ok("cache_hit"),
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_NON_FSAL_TABLEAU => Ok("non_fsal_tableau"),
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_CANDIDATE_STATE_MISMATCH => {
            Ok("candidate_state_mismatch")
        }
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_ENDPOINT_TIME_MISMATCH => Ok("endpoint_time_mismatch"),
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_DYNAMIC_SOURCE_CHANGED => Ok("dynamic_source_changed"),
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_TRANSPORT_SOURCE_CHANGED => {
            Ok("transport_source_changed")
        }
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_PROJECTION_MISMATCH => Ok("projection_mismatch"),
        ffi::FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_UNAVAILABLE => Ok("cache_unavailable"),
        _ => Err(RunError {
            message: format!("native FEM returned unknown endpoint cache refresh reason {value}"),
        }),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn endpoint_cache_flag(label: &str, value: u32) -> Result<bool, RunError> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(RunError {
            message: format!("native FEM returned invalid endpoint cache flag {label}={value}"),
        }),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn cpu_fixed_coupling_from_ffi(
    raw: &ffi::fullmag_fem_cpu_fixed_coupling_v1,
) -> Result<Option<crate::types::CpuFixedCouplingTelemetry>, RunError> {
    if raw.abi_version != ffi::FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION
        || raw.struct_size as usize != std::mem::size_of::<ffi::fullmag_fem_cpu_fixed_coupling_v1>()
    {
        return Err(RunError {
            message: "native FEM returned an incompatible CPU fixed coupling ABI v1 record".into(),
        });
    }
    if !endpoint_cache_flag("CPU fixed coupling available", raw.available)? {
        if raw.rhs != ffi::fullmag_fem_cpu_transfer_diagnostics_v1::default()
            || raw.recovery != ffi::fullmag_fem_cpu_transfer_diagnostics_v1::default()
        {
            return Err(RunError {
                message: "unavailable CPU fixed coupling snapshot contains workspace counters".into(),
            });
        }
        return Ok(None);
    }
    fn convert(
        raw: &ffi::fullmag_fem_cpu_transfer_diagnostics_v1,
    ) -> Result<crate::types::CpuFixedTransferDiagnostics, RunError> {
        let state = match raw.state {
            0 => "not-built",
            1 => "ready",
            2 => "quadrature",
            value => return Err(RunError {
                message: format!("native FEM returned unknown CPU transfer state {value}"),
            }),
        };
        let bytes = raw.reason.iter().map(|value| *value as u8).collect::<Vec<_>>();
        let reason = std::ffi::CStr::from_bytes_until_nul(&bytes)
            .map_err(|_| RunError { message: "unterminated native CPU transfer reason".into() })?
            .to_str()
            .map_err(|_| RunError { message: "non-UTF8 native CPU transfer reason".into() })?
            .to_owned();
        Ok(crate::types::CpuFixedTransferDiagnostics {
            state: state.into(),
            reason,
            build_count: raw.build_count,
            reuse_count: raw.reuse_count,
            nnz: raw.nnz,
            persistent_bytes: raw.persistent_bytes,
            setup_wall_time_ns: raw.setup_wall_time_ns,
            setup_rss_baseline_bytes: raw.setup_rss_baseline_bytes,
            setup_observed_peak_rss_bytes: raw.setup_observed_peak_rss_bytes,
            setup_observed_peak_delta_bytes: raw.setup_observed_peak_delta_bytes,
            setup_estimated_peak_delta_bytes: raw.setup_estimated_peak_delta_bytes,
        })
    }
    Ok(Some(crate::types::CpuFixedCouplingTelemetry {
        rhs: convert(&raw.rhs)?,
        recovery: convert(&raw.recovery)?,
    }))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn endpoint_cache_telemetry_from_ffi(
    raw: &ffi::fullmag_fem_endpoint_cache_telemetry_v1,
) -> Result<Option<fullmag_quantities::EndpointCacheTelemetry>, RunError> {
    if raw.abi_version != ffi::FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION
        || raw.struct_size as usize
            != std::mem::size_of::<ffi::fullmag_fem_endpoint_cache_telemetry_v1>()
    {
        return Err(RunError {
            message: "native FEM returned an incompatible endpoint cache telemetry ABI v1 record"
                .to_string(),
        });
    }
    let available = endpoint_cache_flag("available", raw.available)?;
    if !available {
        if raw.final_refresh_reason != ffi::FULLMAG_FEM_ENDPOINT_REFRESH_NOT_EVALUATED {
            return Err(RunError {
                message:
                    "native FEM marked endpoint cache telemetry unavailable with a refresh reason"
                        .to_string(),
            });
        }
        return Ok(None);
    }
    let final_refresh_reason = endpoint_cache_refresh_reason(raw.final_refresh_reason)?;
    Ok(Some(fullmag_quantities::EndpointCacheTelemetry {
        final_refresh_reason: final_refresh_reason.to_string(),
        cache_state_valid: endpoint_cache_flag("cache_state_valid", raw.cache_state_valid)?,
        cache_time_valid: endpoint_cache_flag("cache_time_valid", raw.cache_time_valid)?,
        cache_dynamic_sources_valid: endpoint_cache_flag(
            "cache_dynamic_sources_valid",
            raw.cache_dynamic_sources_valid,
        )?,
        cache_transport_valid: endpoint_cache_flag(
            "cache_transport_valid",
            raw.cache_transport_valid,
        )?,
        cache_projection_valid: endpoint_cache_flag(
            "cache_projection_valid",
            raw.cache_projection_valid,
        )?,
        final_rhs_evaluations: raw.final_rhs_evaluations,
        extra_poisson_solves: raw.extra_poisson_solves,
        endpoint_cache_hits: raw.endpoint_cache_hits,
        endpoint_refreshes: raw.endpoint_refreshes,
        accepted_step_wall_time_ns: raw.accepted_step_wall_time_ns,
    }))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn representation_material_location_from_ffi(
    label: &str,
    value: u32,
) -> Result<FemMaterialFieldLocation, RunError> {
    match value {
        ffi::FULLMAG_FEM_MATERIAL_LOCATION_SCALAR => Ok(FemMaterialFieldLocation::Scalar),
        ffi::FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1 => Ok(FemMaterialFieldLocation::NodalP1),
        ffi::FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0 => Ok(FemMaterialFieldLocation::ElementDg0),
        _ => Err(RunError {
            message: format!("native FEM returned unknown {label} material location {value}"),
        }),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn representation_receipt_from_ffi(
    raw: &ffi::fullmag_fem_representation_receipt_v1,
) -> Result<FemRepresentationReceipt, RunError> {
    if raw.abi_version != ffi::FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION
        || raw.struct_size as usize
            != std::mem::size_of::<ffi::fullmag_fem_representation_receipt_v1>()
    {
        return Err(RunError {
            message: "native FEM returned an incompatible representation receipt ABI v1 record"
                .to_string(),
        });
    }
    let state_space = match raw.state_space {
        ffi::FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS => {
            FemStateRepresentation::LocalNodeAos
        }
        value => {
            return Err(RunError {
                message: format!("native FEM returned unknown state representation {value}"),
            })
        }
    };
    if raw.local_node_count == 0
        || raw.true_node_count == 0
        || raw.true_node_count > raw.local_node_count
        || (raw.true_node_count < raw.local_node_count && raw.periodic_map_revision == 0)
        || raw.reserved0 != 0
        || raw.hot_loop_representation_copy_count > raw.representation_copy_count
        || raw.hot_loop_gather_scatter_bytes > raw.gather_scatter_bytes
    {
        return Err(RunError {
            message: "native FEM returned an internally inconsistent representation receipt"
                .to_string(),
        });
    }
    Ok(FemRepresentationReceipt {
        schema_version: raw.abi_version,
        state_space,
        ms_location: representation_material_location_from_ffi(
            "saturation magnetisation",
            raw.ms_location,
        )?,
        a_location: representation_material_location_from_ffi(
            "exchange stiffness",
            raw.a_location,
        )?,
        local_node_count: raw.local_node_count,
        true_node_count: raw.true_node_count,
        periodic_map_revision: raw.periodic_map_revision,
        representation_copy_count: raw.representation_copy_count,
        gather_scatter_bytes: raw.gather_scatter_bytes,
        invalid_space_assertion_count: raw.invalid_space_assertion_count,
        hot_loop_representation_copy_count: raw.hot_loop_representation_copy_count,
        hot_loop_gather_scatter_bytes: raw.hot_loop_gather_scatter_bytes,
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn validate_native_step_stats(stats: &ffi::fullmag_fem_step_stats) -> Result<f64, RunError> {
    for (label, value) in [
        ("exchange_energy_joules", stats.exchange_energy_joules),
        ("demag_energy_joules", stats.demag_energy_joules),
        ("external_energy_joules", stats.external_energy_joules),
        ("drive_energy_joules", stats.drive_energy_joules),
        ("anisotropy_energy_joules", stats.anisotropy_energy_joules),
        ("dmi_energy_joules", stats.dmi_energy_joules),
        ("total_energy_joules", stats.total_energy_joules),
    ] {
        checked_native_finite(label, value)?;
    }
    for (label, value) in [
        ("max_rhs_amplitude", stats.max_rhs_amplitude),
        (
            "max_effective_field_amplitude",
            stats.max_effective_field_amplitude,
        ),
        ("max_demag_field_amplitude", stats.max_demag_field_amplitude),
        ("error_estimate", stats.error_estimate),
        ("demag_linear_residual", stats.demag_linear_residual),
        (
            "demag_amg_strength_threshold",
            stats.demag_amg_strength_threshold,
        ),
    ] {
        checked_native_nonnegative(label, value)?;
    }
    for (label, value) in [
        ("demag_amg_relax_type", stats.demag_amg_relax_type),
        ("demag_amg_coarsening", stats.demag_amg_coarsening),
        ("demag_amg_interpolation", stats.demag_amg_interpolation),
        (
            "demag_amg_aggressive_coarsening",
            stats.demag_amg_aggressive_coarsening,
        ),
        ("demag_amg_max_levels", stats.demag_amg_max_levels),
    ] {
        if value < 0 {
            return Err(RunError {
                message: format!("native FEM returned negative {label}: {value}"),
            });
        }
    }
    for (label, value) in [
        (
            "demag_amg_strength_threshold_is_set",
            stats.demag_amg_strength_threshold_is_set,
        ),
        (
            "demag_amg_max_levels_is_set",
            stats.demag_amg_max_levels_is_set,
        ),
    ] {
        if !matches!(value, 0 | 1) {
            return Err(RunError {
                message: format!("native FEM returned invalid {label}: {value}"),
            });
        }
    }
    checked_native_nonnegative("max_torque_Apm", stats.max_torque_Apm)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use std::sync::atomic::{AtomicBool, Ordering};

// ── Fallback defaults when air_box_config is absent (FEM-040) ────────────
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
const FALLBACK_POISSON_BOUNDARY_MARKER: i32 = 99;
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
const FALLBACK_ROBIN_BETA_FACTOR: f64 = 2.0;

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn optional_slice_ptr<T>(slice: &[T]) -> *const T {
    if slice.is_empty() {
        std::ptr::null()
    } else {
        slice.as_ptr()
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct PackedNativeMesh {
    nodes_xyz: Vec<f64>,
    cell_types: Vec<u32>,
    cell_markers: Vec<u32>,
    facet_types: Vec<u32>,
    facet_roles: Vec<u32>,
    periodic_node_pairs: Vec<u32>,
    periodic_boundary_pair_markers: Vec<u32>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl PackedNativeMesh {
    pub(crate) fn new(mesh: &fullmag_ir::MeshIR) -> Self {
        Self {
            nodes_xyz: mesh.nodes.iter().flatten().copied().collect(),
            cell_types: mesh
                .cells
                .types
                .iter()
                .map(|kind| match kind {
                    fullmag_ir::FemCellTypeIR::Tet4 => ffi::FULLMAG_FEM_CELL_TET4,
                    fullmag_ir::FemCellTypeIR::Prism6 => ffi::FULLMAG_FEM_CELL_PRISM6,
                    fullmag_ir::FemCellTypeIR::Pyramid5 => ffi::FULLMAG_FEM_CELL_PYRAMID5,
                    fullmag_ir::FemCellTypeIR::Hex8 => ffi::FULLMAG_FEM_CELL_HEX8,
                })
                .collect(),
            cell_markers: mesh.element_markers.clone(),
            facet_types: mesh
                .facets
                .types
                .iter()
                .map(|kind| match kind {
                    fullmag_ir::FemFacetTypeIR::Tri3 => ffi::FULLMAG_FEM_FACET_TRI3,
                    fullmag_ir::FemFacetTypeIR::Quad4 => ffi::FULLMAG_FEM_FACET_QUAD4,
                })
                .collect(),
            facet_roles: mesh
                .facets
                .roles
                .iter()
                .map(|role| match role {
                    fullmag_ir::FemFacetRoleIR::Exterior => ffi::FULLMAG_FEM_FACET_ROLE_EXTERIOR,
                    fullmag_ir::FemFacetRoleIR::MaterialInterface => {
                        ffi::FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE
                    }
                    fullmag_ir::FemFacetRoleIR::PeriodicSeam => {
                        ffi::FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM
                    }
                })
                .collect(),
            periodic_node_pairs: mesh
                .periodic_node_pairs
                .iter()
                .flat_map(|pair| [pair.node_a, pair.node_b])
                .collect(),
            periodic_boundary_pair_markers: mesh
                .periodic_boundary_pairs
                .iter()
                .flat_map(|pair| [pair.marker_a, pair.marker_b])
                .collect(),
        }
    }

    pub(crate) fn normalize_v3_one_owner_material_interfaces(
        &mut self,
        mesh: &fullmag_ir::MeshIR,
    ) {
        use std::collections::HashMap;
        fn tri_key(a: u32, b: u32, c: u32) -> [u32; 4] {
            let mut k = [a, b, c, u32::MAX];
            k[..3].sort_unstable();
            k
        }
        fn quad_key(a: u32, b: u32, c: u32, d: u32) -> [u32; 4] {
            let mut k = [a, b, c, d];
            k.sort_unstable();
            k
        }

        let mut face_owners: HashMap<[u32; 4], u32> = HashMap::new();
        for (cell_idx, cell_type) in mesh.cells.types.iter().enumerate() {
            let Some(nodes) = mesh.cells.item_nodes(cell_idx) else {
                continue;
            };
            match cell_type {
                fullmag_ir::FemCellTypeIR::Tet4 if nodes.len() == 4 => {
                    for f in [
                        tri_key(nodes[0], nodes[1], nodes[2]),
                        tri_key(nodes[0], nodes[1], nodes[3]),
                        tri_key(nodes[1], nodes[2], nodes[3]),
                        tri_key(nodes[2], nodes[0], nodes[3]),
                    ] {
                        *face_owners.entry(f).or_insert(0) += 1;
                    }
                }
                fullmag_ir::FemCellTypeIR::Prism6 if nodes.len() == 6 => {
                    for f in [
                        tri_key(nodes[0], nodes[1], nodes[2]),
                        tri_key(nodes[3], nodes[4], nodes[5]),
                        quad_key(nodes[0], nodes[1], nodes[4], nodes[3]),
                        quad_key(nodes[1], nodes[2], nodes[5], nodes[4]),
                        quad_key(nodes[2], nodes[0], nodes[3], nodes[5]),
                    ] {
                        *face_owners.entry(f).or_insert(0) += 1;
                    }
                }
                fullmag_ir::FemCellTypeIR::Pyramid5 if nodes.len() == 5 => {
                    for f in [
                        quad_key(nodes[0], nodes[1], nodes[2], nodes[3]),
                        tri_key(nodes[0], nodes[1], nodes[4]),
                        tri_key(nodes[1], nodes[2], nodes[4]),
                        tri_key(nodes[2], nodes[3], nodes[4]),
                        tri_key(nodes[3], nodes[0], nodes[4]),
                    ] {
                        *face_owners.entry(f).or_insert(0) += 1;
                    }
                }
                fullmag_ir::FemCellTypeIR::Hex8 if nodes.len() == 8 => {
                    for f in [
                        quad_key(nodes[0], nodes[1], nodes[2], nodes[3]),
                        quad_key(nodes[4], nodes[5], nodes[6], nodes[7]),
                        quad_key(nodes[0], nodes[1], nodes[5], nodes[4]),
                        quad_key(nodes[1], nodes[2], nodes[6], nodes[5]),
                        quad_key(nodes[2], nodes[3], nodes[7], nodes[6]),
                        quad_key(nodes[3], nodes[0], nodes[4], nodes[7]),
                    ] {
                        *face_owners.entry(f).or_insert(0) += 1;
                    }
                }
                _ => {}
            }
        }

        for (facet_idx, role) in self.facet_roles.iter_mut().enumerate() {
            if *role != ffi::FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE {
                continue;
            }
            let Some(nodes) = mesh.facets.item_nodes(facet_idx) else {
                continue;
            };
            let key = match nodes.len() {
                3 => tri_key(nodes[0], nodes[1], nodes[2]),
                4 => quad_key(nodes[0], nodes[1], nodes[2], nodes[3]),
                _ => continue,
            };
            if face_owners.get(&key).copied().unwrap_or(0) == 1 {
                *role = ffi::FULLMAG_FEM_FACET_ROLE_EXTERIOR;
            }
        }
    }

    /// The caller must keep both the packed buffers and the source mesh alive.
    pub(crate) fn descriptor(&self, mesh: &fullmag_ir::MeshIR) -> ffi::fullmag_fem_mesh_desc {
        let (edges, points) = mesh.quadratic_geometry.as_ref().map_or_else(
            || (&[][..], &[][..]),
            |geo| (geo.edges.as_flattened(), geo.points_m.as_flattened()),
        );
        ffi::fullmag_fem_mesh_desc {
            abi_version: ffi::FULLMAG_FEM_MESH_DESC_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mesh_desc>() as u32,
            nodes_xyz: optional_slice_ptr(&self.nodes_xyz),
            nodes_xyz_len: self.nodes_xyz.len() as u64,
            cell_types: optional_slice_ptr(&self.cell_types),
            cell_types_len: self.cell_types.len() as u64,
            cell_offsets: optional_slice_ptr(&mesh.cells.offsets),
            cell_offsets_len: mesh.cells.offsets.len() as u64,
            cell_nodes: optional_slice_ptr(&mesh.cells.nodes),
            cell_nodes_len: mesh.cells.nodes.len() as u64,
            cell_global_ordinals: optional_slice_ptr(&mesh.cells.global_ordinals),
            cell_global_ordinals_len: mesh.cells.global_ordinals.len() as u64,
            cell_markers: optional_slice_ptr(&self.cell_markers),
            cell_markers_len: self.cell_markers.len() as u64,
            facet_types: optional_slice_ptr(&self.facet_types),
            facet_types_len: self.facet_types.len() as u64,
            facet_roles: optional_slice_ptr(&self.facet_roles),
            facet_roles_len: self.facet_roles.len() as u64,
            facet_offsets: optional_slice_ptr(&mesh.facets.offsets),
            facet_offsets_len: mesh.facets.offsets.len() as u64,
            facet_nodes: optional_slice_ptr(&mesh.facets.nodes),
            facet_nodes_len: mesh.facets.nodes.len() as u64,
            facet_global_ordinals: optional_slice_ptr(&mesh.facets.global_ordinals),
            facet_global_ordinals_len: mesh.facets.global_ordinals.len() as u64,
            facet_markers: optional_slice_ptr(&mesh.boundary_markers),
            facet_markers_len: mesh.boundary_markers.len() as u64,
            periodic_node_pairs: optional_slice_ptr(&self.periodic_node_pairs),
            periodic_node_pairs_len: self.periodic_node_pairs.len() as u64,
            periodic_boundary_pair_markers: optional_slice_ptr(
                &self.periodic_boundary_pair_markers,
            ),
            periodic_boundary_pair_markers_len: self.periodic_boundary_pair_markers.len() as u64,
            geometry_edges: optional_slice_ptr(edges),
            geometry_edges_len: edges.len() as u64,
            geometry_points_m: optional_slice_ptr(points),
            geometry_points_m_len: points.len() as u64,
        }
    }

    pub(crate) fn replace_cell_markers(&mut self, cell_markers: &[u32]) {
        self.cell_markers.clear();
        self.cell_markers.extend_from_slice(cell_markers);
    }
}

/// Audit H2: Resolve exact MFEM H1(P2) edge midpoint DOF indices for every tet4
/// element in canonical local-edge order [(0,1),(0,2),(0,3),(1,2),(1,3),(2,3)].
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[allow(dead_code)]
pub(crate) fn compute_p2_tet4_edge_dofs(
    mesh: &fullmag_ir::MeshIR,
) -> Result<(Vec<[u32; 6]>, usize), crate::types::RunError> {
    let mut packed = PackedNativeMesh::new(mesh);
    packed.normalize_v3_one_owner_material_interfaces(mesh);
    let desc = packed.descriptor(mesh);
    let n_elements = mesh.cells.types.len();
    let mut raw_dofs = vec![0_u32; n_elements * 6];
    let mut phi_dof_count: u64 = 0;
    let mut err_buf = [0 as std::ffi::c_char; 512];
    let rc = unsafe {
        ffi::fullmag_fem_compute_p2_tet4_edge_dofs(
            &desc,
            raw_dofs.as_mut_ptr(),
            raw_dofs.len() as u64,
            &mut phi_dof_count,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };
    if rc != 0 {
        let msg = unsafe { std::ffi::CStr::from_ptr(err_buf.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        return Err(crate::types::RunError {
            message: format!("failed to resolve MFEM P2 tet4 edge DOFs: {msg}"),
        });
    }
    let edges = raw_dofs
        .chunks_exact(6)
        .map(|chunk| [chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5]])
        .collect::<Vec<_>>();
    Ok((edges, phi_dof_count as usize))
}

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
#[allow(dead_code)]
pub(crate) fn compute_p2_tet4_edge_dofs(
    _mesh: &fullmag_ir::MeshIR,
) -> Result<(Vec<[u32; 6]>, usize), crate::types::RunError> {
    Err(crate::types::RunError {
        message: "P2 tet4 edge DOF map requires native MFEM backend support".to_string(),
    })
}

/// Reuse native MFEM's full H1(P2) basis to recover volume-averaged element
/// fields without assuming Tet4-only edge connectivity.
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct P2VolumeAverageGradientWorkspace {
    handle: *mut std::ffi::c_void,
    phi_dof_count: usize,
    element_count: usize,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl P2VolumeAverageGradientWorkspace {
    pub(crate) fn new(mesh: &fullmag_ir::MeshIR) -> Result<Self, crate::types::RunError> {
        let mut packed = PackedNativeMesh::new(mesh);
        packed.normalize_v3_one_owner_material_interfaces(mesh);
        let desc = packed.descriptor(mesh);
        let mut handle = std::ptr::null_mut();
        let mut phi_dof_count = 0u64;
        let mut element_count = 0u64;
        let mut err_buf = [0 as std::ffi::c_char; 512];
        let rc = unsafe {
            ffi::fullmag_fem_p2_volume_average_gradient_workspace_create_v1(
                &desc,
                &mut handle,
                &mut phi_dof_count,
                &mut element_count,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if rc != 0 || handle.is_null() || phi_dof_count == 0 || element_count == 0 {
            if !handle.is_null() {
                unsafe {
                    ffi::fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(handle);
                }
            }
            let msg = unsafe { std::ffi::CStr::from_ptr(err_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(crate::types::RunError {
                message: format!("failed to create MFEM P2 field-recovery workspace: {msg}"),
            });
        }
        let phi_dof_count = match usize::try_from(phi_dof_count) {
            Ok(value) => value,
            Err(_) => {
                unsafe {
                    ffi::fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(handle);
                }
                return Err(crate::types::RunError {
                    message: "MFEM P2 true-DOF count exceeds the runner address space".to_string(),
                });
            }
        };
        let element_count = match usize::try_from(element_count) {
            Ok(value) => value,
            Err(_) => {
                unsafe {
                    ffi::fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(handle);
                }
                return Err(crate::types::RunError {
                    message: "MFEM source element count exceeds the runner address space".to_string(),
                });
            }
        };
        Ok(Self {
            handle,
            phi_dof_count,
            element_count,
        })
    }

    pub(crate) fn phi_dof_count(&self) -> usize {
        self.phi_dof_count
    }

    pub(crate) fn element_count(&self) -> usize {
        self.element_count
    }

    pub(crate) fn evaluate(
        &mut self,
        phi_re: &[f64],
        phi_im: &[f64],
    ) -> Result<Vec<[f64; 6]>, crate::types::RunError> {
        if phi_re.len() != self.phi_dof_count || phi_im.len() != self.phi_dof_count {
            return Err(crate::types::RunError {
                message: format!(
                    "P2 field-recovery coefficient lengths {} and {} do not match {} true DOFs",
                    phi_re.len(),
                    phi_im.len(),
                    self.phi_dof_count,
                ),
            });
        }
        let output_count = self.element_count.checked_mul(6).ok_or_else(|| {
            crate::types::RunError {
                message: "P2 element-field output size overflows the runner address space".to_string(),
            }
        })?;
        let mut output = vec![0.0; output_count];
        let mut err_buf = [0 as std::ffi::c_char; 512];
        let rc = unsafe {
            ffi::fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1(
                self.handle,
                phi_re.as_ptr(),
                phi_im.as_ptr(),
                self.phi_dof_count as u64,
                output.as_mut_ptr(),
                output.len() as u64,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if rc != 0 {
            let msg = unsafe { std::ffi::CStr::from_ptr(err_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(crate::types::RunError {
                message: format!("MFEM P2 element-field recovery failed: {msg}"),
            });
        }
        Ok(output
            .chunks_exact(6)
            .map(|values| [values[0], values[1], values[2], values[3], values[4], values[5]])
            .collect())
    }

    pub(crate) fn periodic_dof_map(
        &self,
        mesh: &fullmag_ir::MeshIR,
        vertex_reduced_class: &[u32],
        vertex_class_count: usize,
    ) -> Result<P2PeriodicDofMap, crate::types::RunError> {
        if vertex_reduced_class.len() != mesh.nodes.len() || vertex_class_count == 0 {
            return Err(crate::types::RunError {
                message: "periodic P2 DOF map requires vertex classes matching source mesh nodes"
                    .to_string(),
            });
        }
        let mut flat_pairs = Vec::with_capacity(mesh.periodic_node_pairs.len() * 2);
        for pair in &mesh.periodic_node_pairs {
            flat_pairs.push(pair.node_a);
            flat_pairs.push(pair.node_b);
        }
        let mut dof_reduced_class = vec![0u32; self.phi_dof_count];
        let mut raw_phase_pairs = vec![0u32; self.phi_dof_count * 2];
        let mut reduced_phi_dof_count = 0u64;
        let mut err_buf = [0 as std::ffi::c_char; 512];
        let rc = unsafe {
            ffi::fullmag_fem_p2_volume_average_gradient_workspace_periodic_dof_map_v1(
                self.handle,
                vertex_reduced_class.as_ptr(),
                vertex_class_count as u64,
                if flat_pairs.is_empty() {
                    std::ptr::null()
                } else {
                    flat_pairs.as_ptr()
                },
                flat_pairs.len() as u64,
                dof_reduced_class.as_mut_ptr(),
                raw_phase_pairs.as_mut_ptr(),
                self.phi_dof_count as u64,
                &mut reduced_phi_dof_count,
                err_buf.as_mut_ptr(),
                err_buf.len(),
            )
        };
        if rc != 0 {
            let msg = unsafe { std::ffi::CStr::from_ptr(err_buf.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            return Err(crate::types::RunError {
                message: format!("MFEM P2 periodic DOF map failed: {msg}"),
            });
        }
        let dof_phase_vertex_pair = raw_phase_pairs
            .chunks_exact(2)
            .map(|chunk| [chunk[0], chunk[1]])
            .collect::<Vec<_>>();
        Ok(P2PeriodicDofMap {
            dof_reduced_class,
            dof_phase_vertex_pair,
            full_phi_dof_count: self.phi_dof_count,
            reduced_phi_dof_count: reduced_phi_dof_count as usize,
        })
    }
}

pub(crate) struct P2PeriodicDofMap {
    pub dof_reduced_class: Vec<u32>,
    pub dof_phase_vertex_pair: Vec<[u32; 2]>,
    pub full_phi_dof_count: usize,
    pub reduced_phi_dof_count: usize,
}

impl P2PeriodicDofMap {
    pub(crate) fn lift_reduced(
        &self,
        phi_reduced: &[num_complex::Complex64],
        phases: &[num_complex::Complex64],
    ) -> Result<Vec<num_complex::Complex64>, crate::types::RunError> {
        if phi_reduced.len() != self.reduced_phi_dof_count {
            return Err(crate::types::RunError {
                message: format!(
                    "native periodic P2 phi payload length {} does not match periodic H1(P2) reduced DOF count {}",
                    phi_reduced.len(),
                    self.reduced_phi_dof_count
                ),
            });
        }
        let mut lifted = Vec::with_capacity(self.full_phi_dof_count);
        for (&cls, &[v, rep_v]) in self
            .dof_reduced_class
            .iter()
            .zip(&self.dof_phase_vertex_pair)
        {
            let val = *phi_reduced.get(cls as usize).ok_or_else(|| crate::types::RunError {
                message: "periodic P2 potential references an out-of-range reduced DOF class"
                    .to_string(),
            })?;
            let phase_v = *phases.get(v as usize).ok_or_else(|| crate::types::RunError {
                message: "periodic P2 potential phase vertex index is out of range".to_string(),
            })?;
            let phase = if rep_v == u32::MAX {
                phase_v
            } else {
                let phase_rep = *phases.get(rep_v as usize).ok_or_else(|| crate::types::RunError {
                    message: "periodic P2 potential phase representative vertex index is out of range"
                        .to_string(),
                })?;
                phase_v * phase_rep.conj()
            };
            lifted.push(phase * val);
        }
        Ok(lifted)
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl Drop for P2VolumeAverageGradientWorkspace {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                ffi::fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
pub(crate) struct P2VolumeAverageGradientWorkspace;

#[cfg(not(any(feature = "fem-gpu", feature = "fem-native")))]
impl P2VolumeAverageGradientWorkspace {
    pub(crate) fn new(_mesh: &fullmag_ir::MeshIR) -> Result<Self, crate::types::RunError> {
        Err(crate::types::RunError {
            message: "P2 element-field recovery requires native MFEM backend support".to_string(),
        })
    }

    pub(crate) fn phi_dof_count(&self) -> usize {
        0
    }

    pub(crate) fn element_count(&self) -> usize {
        0
    }

    pub(crate) fn evaluate(
        &mut self,
        _phi_re: &[f64],
        _phi_im: &[f64],
    ) -> Result<Vec<[f64; 6]>, crate::types::RunError> {
        Err(crate::types::RunError {
            message: "P2 element-field recovery requires native MFEM backend support".to_string(),
        })
    }

    pub(crate) fn periodic_dof_map(
        &self,
        _mesh: &fullmag_ir::MeshIR,
        _vertex_reduced_class: &[u32],
        _vertex_class_count: usize,
    ) -> Result<P2PeriodicDofMap, crate::types::RunError> {
        Err(crate::types::RunError {
            message: "P2 periodic DOF map requires native MFEM backend support".to_string(),
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
struct PackedNativeMixedBodyCertificate {
    body_markers: Vec<u32>,
    body_node_offsets: Vec<u64>,
    body_node_indices: Vec<u32>,
    pair_body_a: Vec<u32>,
    pair_body_b: Vec<u32>,
    pair_min_gap_m: Vec<f64>,
    pair_contact_state: Vec<u32>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl PackedNativeMixedBodyCertificate {
    fn descriptor(&self) -> ffi::fullmag_fem_mixed_body_certificate_v2 {
        ffi::fullmag_fem_mixed_body_certificate_v2 {
            abi_version: ffi::FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mixed_body_certificate_v2>() as u32,
            body_count: self.body_markers.len() as u64,
            body_markers: optional_slice_ptr(&self.body_markers),
            body_node_offsets: optional_slice_ptr(&self.body_node_offsets),
            body_node_offsets_len: self.body_node_offsets.len() as u64,
            body_node_indices: optional_slice_ptr(&self.body_node_indices),
            body_node_index_count: self.body_node_indices.len() as u64,
            pair_count: self.pair_body_a.len() as u64,
            pair_body_a: optional_slice_ptr(&self.pair_body_a),
            pair_body_b: optional_slice_ptr(&self.pair_body_b),
            pair_min_gap_m: optional_slice_ptr(&self.pair_min_gap_m),
            pair_contact_state: optional_slice_ptr(&self.pair_contact_state),
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_native_mixed_body_certificate(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Option<PackedNativeMixedBodyCertificate>, RunError> {
    let Some(report) = plan.mesh_build_report.as_ref() else {
        return Ok(None);
    };
    let (regions, pairs): (Vec<(&str, u32)>, Vec<(&str, &str, &str, f64)>) =
        if let Some(certificate) = report.mixed_layer_topology_certificate_v2.as_ref() {
            (
                certificate
                    .magnetic_regions
                    .iter()
                    .map(|r| (r.object_id.as_str(), r.body_marker))
                    .collect(),
                certificate
                    .body_separation_pairs
                    .iter()
                    .map(|p| {
                        (
                            p.body_a.as_str(),
                            p.body_b.as_str(),
                            p.contact_state.as_str(),
                            p.min_gap_m,
                        )
                    })
                    .collect(),
            )
        } else if let Some(v3) = report.mixed_layer_topology_certificate_v3.as_ref() {
            let (nm_solid_markers_vec, _) = non_magnetic_solid_markers_and_objects(plan);
            let nm_solid_markers: BTreeSet<u32> = nm_solid_markers_vec.into_iter().collect();
            let mag_regions: Vec<(&str, u32)> = v3
                .magnetic_regions
                .iter()
                .filter(|r| !nm_solid_markers.contains(&r.body_marker))
                .map(|r| (r.object_id.as_str(), r.body_marker))
                .collect();
            if mag_regions.is_empty() {
                return Ok(None);
            }
            let mag_object_ids: BTreeSet<&str> =
                mag_regions.iter().map(|&(oid, _)| oid).collect();
            let mag_pairs: Vec<_> = v3
                .body_separation_pairs
                .iter()
                .filter(|p| {
                    mag_object_ids.contains(p.body_a.as_str())
                        && mag_object_ids.contains(p.body_b.as_str())
                })
                .collect();

            let split_demag_admitted = !plan.enable_demag
                || (!v3.scalar_potential_tie_pairs.is_empty()
                    && matches!(
                        plan.demag_realization,
                        Some(
                            fullmag_ir::ResolvedFemDemagIR::PoissonRobin
                                | fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet
                        )
                    ));
            if !mag_pairs.iter().all(|pair| {
                (matches!(
                    pair.contact_state.as_str(),
                    "separated" | "spacer_coupled"
                ) && pair.shared_node_count == 0
                    && pair.min_gap_m > 0.0)
                    || (split_demag_admitted
                        && pair.contact_state == "touching_split_interface"
                        && pair.shared_node_count == 0
                        && pair.min_gap_m == 0.0)
            }) {
                return Ok(None);
            }
            (
                mag_regions,
                mag_pairs
                    .into_iter()
                    .map(|p| {
                        let mapped_state = if p.contact_state == "touching_split_interface" {
                            "touching_split_interface"
                        } else {
                            "separated"
                        };
                        (
                            p.body_a.as_str(),
                            p.body_b.as_str(),
                            mapped_state,
                            p.min_gap_m,
                        )
                    })
                    .collect(),
            )
        } else {
            return Ok(None);
        };
    if plan.mesh.element_markers.len() != plan.mesh.cells.types.len() {
        return Err(RunError {
            message: "mixed-body certificate requires one element marker per realized cell"
                .to_string(),
        });
    }

    let mut body_markers = Vec::with_capacity(regions.len());
    let mut body_node_offsets = vec![0u64];
    let mut body_node_indices = Vec::new();
    let mut body_index_by_object = HashMap::new();
    for (body_index, &(object_id, body_marker)) in regions.iter().enumerate() {
        if body_index_by_object
            .insert(object_id, body_index as u32)
            .is_some()
        {
            return Err(RunError {
                message: format!(
                    "mixed-body certificate repeats magnetic object '{object_id}'"
                ),
            });
        }
        body_markers.push(body_marker);
        let mut nodes = BTreeSet::new();
        for cell in 0..plan.mesh.cells.types.len() {
            if plan.mesh.element_markers[cell] != body_marker {
                continue;
            }
            let cell_nodes = plan.mesh.cells.item_nodes(cell).ok_or_else(|| RunError {
                message: format!(
                    "mixed-body certificate cannot read CSR nodes for cell {cell}"
                ),
            })?;
            nodes.extend(cell_nodes.iter().copied());
        }
        if nodes.is_empty() {
            return Err(RunError {
                message: format!(
                    "mixed-body certificate body marker {body_marker} has no realized cells"
                ),
            });
        }
        body_node_indices.extend(nodes);
        body_node_offsets.push(body_node_indices.len() as u64);
    }

    let mut pair_body_a = Vec::with_capacity(pairs.len());
    let mut pair_body_b = Vec::with_capacity(pairs.len());
    let mut pair_min_gap_m = Vec::with_capacity(pairs.len());
    let mut pair_contact_state = Vec::with_capacity(pairs.len());
    for (raw_a, raw_b, contact_state, min_gap_m) in pairs {
        let body_a = *body_index_by_object.get(raw_a).ok_or_else(|| RunError {
            message: format!(
                "mixed-body separation pair references unknown body '{raw_a}'"
            ),
        })?;
        let body_b = *body_index_by_object.get(raw_b).ok_or_else(|| RunError {
            message: format!(
                "mixed-body separation pair references unknown body '{raw_b}'"
            ),
        })?;
        if body_a == body_b {
            return Err(RunError {
                message: "mixed-body separation pair cannot name the same body twice".to_string(),
            });
        }
        let (body_a, body_b) = if body_a < body_b {
            (body_a, body_b)
        } else {
            (body_b, body_a)
        };
        pair_body_a.push(body_a);
        pair_body_b.push(body_b);
        pair_min_gap_m.push(min_gap_m);
        pair_contact_state.push(if contact_state == "separated" {
            ffi::FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED
        } else if contact_state == "touching_split_interface" {
            ffi::FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE
        } else {
            0
        });
    }

    Ok(Some(PackedNativeMixedBodyCertificate {
        body_markers,
        body_node_offsets,
        body_node_indices,
        pair_body_a,
        pair_body_b,
        pair_min_gap_m,
        pair_contact_state,
    }))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolve_native_fem_plan_dt_seconds(plan: &fullmag_ir::FemPlanIR) -> Result<f64, RunError> {
    if plan.time_stage.static_field_probe.is_some()
        || plan.time_stage.study_kind == fullmag_ir::StudyKindIR::NonlinearDispersion
    {
        // The shared field carrier requires a positive ABI value for dt.
        // Orbital solves and observations never advance it with a timestep.
        return Ok(crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER);
    }
    if plan.is_elastic_only() {
        return Ok(plan
            .fixed_timestep
            .or_else(|| plan.mechanics.as_ref().and_then(|m| m.mechanical_dt))
            .unwrap_or(1.0e-13));
    }
    if crate::fem::relax::algorithm::native_step_control(plan.relaxation.as_ref()).is_some() {
        return Ok(crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER);
    }
    crate::resolve_timestep_policy(
        plan.integrator,
        plan.fixed_timestep,
        plan.adaptive_timestep.as_ref(),
        if native_fem_plan_requests_gpu_mfem_device(plan) {
            crate::types::TimestepExecutionLane::fem_gpu(plan.precision)
        } else {
            crate::types::TimestepExecutionLane::fem_cpu(plan.precision)
        },
    )
    .map(|policy| policy.initial_dt())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_relax_stop_from_plan(plan: &fullmag_ir::FemPlanIR) -> ffi::fullmag_fem_relax_stop {
    let relaxation = plan.relaxation.as_ref();
    let stop = relaxation.map(|control| &control.stop);
    let llg_relaxation_time_s = relaxation.and_then(|control| {
        (control.algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped)
            .then_some(control.stop.max_relaxation_time_s)
            .flatten()
    });
    ffi::fullmag_fem_relax_stop {
        has_torque_tolerance_apm: if stop.and_then(|cfg| cfg.torque_tolerance_apm).is_some() {
            1
        } else {
            0
        },
        torque_tolerance_apm: stop
            .and_then(|cfg| cfg.torque_tolerance_apm)
            .unwrap_or(0.0),
        has_energy_tolerance_j: if stop.and_then(|cfg| cfg.energy_tolerance_j).is_some() {
            1
        } else {
            0
        },
        energy_tolerance_j: stop.and_then(|cfg| cfg.energy_tolerance_j).unwrap_or(0.0),
        has_max_steps: if stop.and_then(|cfg| cfg.max_steps).is_some() {
            1
        } else {
            0
        },
        max_steps: stop.and_then(|cfg| cfg.max_steps).unwrap_or(0),
        has_max_pseudotime_s: 0,
        max_pseudotime_s: 0.0,
        has_max_physical_time_s: if llg_relaxation_time_s.is_some() {
            1
        } else {
            0
        },
        max_physical_time_s: llg_relaxation_time_s.unwrap_or(0.0),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_adaptive_config_from_plan(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Option<ffi::fullmag_fem_adaptive_config_v2>, RunError> {
    if plan.time_stage.static_field_probe.is_some()
        || plan.time_stage.study_kind == fullmag_ir::StudyKindIR::NonlinearDispersion
    {
        return Ok(None);
    }
    plan.adaptive_timestep
        .as_ref()
        .map(
            |a| -> Result<ffi::fullmag_fem_adaptive_config_v2, RunError> {
                let policy = crate::resolve_timestep_policy(
                    plan.integrator,
                    plan.fixed_timestep,
                    Some(a),
                    if native_fem_plan_requests_gpu_mfem_device(plan) {
                        crate::types::TimestepExecutionLane::fem_gpu(plan.precision)
                    } else {
                        crate::types::TimestepExecutionLane::fem_cpu(plan.precision)
                    },
                )?;
                Ok(ffi::fullmag_fem_adaptive_config_v2 {
                    abi_version: ffi::FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION,
                    struct_size: std::mem::size_of::<ffi::fullmag_fem_adaptive_config_v2>() as u32,
                    base: ffi::fullmag_fem_adaptive_config {
                        atol: a.atol,
                        rtol: a.rtol,
                        dt_initial: policy.initial_dt(),
                        dt_min: a.dt_min,
                        dt_max: a.dt_max.ok_or_else(|| RunError {
                            message: "adaptive timestep requires explicit dt_max".to_string(),
                        })?,
                        safety: a.safety,
                        growth_limit: a.growth_limit,
                        shrink_limit: a.shrink_limit,
                        max_reject: 50,
                    },
                    has_max_spin_rotation: i32::from(a.max_spin_rotation.is_some()),
                    max_spin_rotation: a.max_spin_rotation.unwrap_or(0.0),
                    has_norm_tolerance: i32::from(a.norm_tolerance.is_some()),
                    norm_tolerance: a.norm_tolerance.unwrap_or(0.0),
                })
            },
        )
        .transpose()
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn assign_runtime_marker_range(
    markers: &mut [Option<u32>],
    start: usize,
    count: usize,
    marker: u32,
    source: &str,
) -> Result<usize, RunError> {
    let end = start.checked_add(count).ok_or_else(|| RunError {
        message: format!("invalid native FEM marker range from {source}: range overflows"),
    })?;
    if end > markers.len() {
        return Err(RunError {
            message: format!(
                "invalid native FEM marker range from {source}: element range {}..{} exceeds mesh element count {}",
                start,
                end,
                markers.len()
            ),
        });
    }

    let mut newly_assigned = 0usize;
    for (offset, slot) in markers[start..end].iter_mut().enumerate() {
        match *slot {
            Some(existing) if existing != marker => {
                return Err(RunError {
                    message: format!(
                        "conflicting native FEM marker inference at element {}: {} vs {} from {}",
                        start + offset,
                        existing,
                        marker,
                        source
                    ),
                });
            }
            Some(_) => {}
            None => {
                *slot = Some(marker);
                newly_assigned += 1;
            }
        }
    }
    Ok(newly_assigned)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn infer_native_runtime_element_markers(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Option<Vec<u32>>, RunError> {
    if !plan.mesh.element_markers.is_empty() {
        return Ok(None);
    }

    let element_count = plan.mesh.cell_count();
    if element_count == 0 {
        return Ok(Some(Vec::new()));
    }

    let mut inferred = vec![None; element_count];
    let mut assigned = 0usize;

    for segment in &plan.object_segments {
        if segment.element_count == 0 {
            continue;
        }
        let marker = if segment.object_id == "__air__" { 0 } else { 1 };
        assigned += assign_runtime_marker_range(
            &mut inferred,
            segment.element_start as usize,
            segment.element_count as usize,
            marker,
            &format!("object_segment '{}'", segment.object_id),
        )?;
    }

    for part in &plan.mesh_parts {
        let marker = match part.role {
            fullmag_ir::FemMeshPartRole::MagneticObject => 1,
            fullmag_ir::FemMeshPartRole::Air => 0,
            _ => continue,
        };
        match &part.element_selector {
            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                assigned += assign_runtime_marker_range(
                    &mut inferred,
                    *start as usize,
                    *count as usize,
                    marker,
                    &format!("mesh_part '{}'", part.id),
                )?;
            }
            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { .. } => {
                return Err(RunError {
                    message: format!(
                        "cannot infer native FEM runtime markers for mesh_part '{}' from ElementMarkerSet because mesh.element_markers is empty",
                        part.id
                    ),
                });
            }
            _ => {}
        }
    }

    if assigned == 0 {
        if plan.domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Err(RunError {
                message:
                    "native FEM shared-domain airbox plan has empty element_markers and no element-range mesh_parts/object_segments"
                        .to_string(),
            });
        }
        return Ok(None);
    }

    if let Some(unassigned) = inferred.iter().position(|marker| marker.is_none()) {
        if plan.domain_mesh_mode == fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir {
            return Err(RunError {
                message: format!(
                    "cannot infer complete native FEM runtime markers: mesh_parts/object_segments leave element {} unclassified in shared-domain airbox mesh",
                    unassigned
                ),
            });
        }
    }

    Ok(Some(
        inferred
            .into_iter()
            .map(|marker| marker.unwrap_or(1))
            .collect(),
    ))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_markers_from_element_selector(
    selector: &fullmag_ir::FemMeshPartSelector,
    mesh_element_markers: &[u32],
) -> BTreeSet<u32> {
    match selector {
        fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => markers
            .iter()
            .copied()
            .filter(|marker| *marker != 0)
            .collect(),
        fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
            let start = *start as usize;
            let end = start
                .saturating_add(*count as usize)
                .min(mesh_element_markers.len());
            if start >= end {
                return BTreeSet::new();
            }
            mesh_element_markers[start..end]
                .iter()
                .copied()
                .filter(|marker| *marker != 0)
                .collect()
        }
        _ => BTreeSet::new(),
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_magnetic_markers_from_object_segments(plan: &fullmag_ir::FemPlanIR) -> BTreeSet<u32> {
    if plan.mesh.element_markers.is_empty() {
        return BTreeSet::new();
    }
    let mut markers = BTreeSet::new();
    for segment in &plan.object_segments {
        if segment.element_count == 0 {
            continue;
        }
        let start = segment.element_start as usize;
        let end = start
            .saturating_add(segment.element_count as usize)
            .min(plan.mesh.element_markers.len());
        if start >= end {
            continue;
        }
        markers.extend(
            plan.mesh.element_markers[start..end]
                .iter()
                .copied()
                .filter(|marker| *marker != 0),
        );
    }
    markers
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_magnetic_markers_from_mesh_parts(plan: &fullmag_ir::FemPlanIR) -> BTreeSet<u32> {
    if plan.mesh.element_markers.is_empty() {
        return BTreeSet::new();
    }
    let mut markers = BTreeSet::new();
    for part in &plan.mesh_parts {
        if part.role != fullmag_ir::FemMeshPartRole::MagneticObject {
            continue;
        }
        markers.extend(native_markers_from_element_selector(
            &part.element_selector,
            &plan.mesh.element_markers,
        ));
    }
    markers
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolve_fem_object_element_marker(
    plan: &fullmag_ir::FemPlanIR,
    object_id: &str,
    geometry_name: &str,
    fallback: u32,
) -> u32 {
    let distinct_nonzero_markers: Vec<u32> = plan
        .mesh
        .element_markers
        .iter()
        .copied()
        .filter(|m| *m != 0)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    for part in &plan.mesh_parts {
        let matches = part.object_id.as_deref() == Some(object_id)
            || part.id == object_id
            || part.geometry_id.as_deref() == Some(geometry_name);
        if !matches {
            continue;
        }
        match &part.element_selector {
            fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                if let Some(&m) = markers.iter().find(|&&m| m != 0) {
                    return m;
                }
            }
            fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                let s = *start as usize;
                let e = s
                    .saturating_add(*count as usize)
                    .min(plan.mesh.element_markers.len());
                if let Some(&m) = plan.mesh.element_markers[s..e].iter().find(|&&m| m != 0) {
                    return m;
                }
            }
            fullmag_ir::FemMeshPartSelector::BoundaryFaceRange { .. }
            | fullmag_ir::FemMeshPartSelector::NodeRange { .. } => {}
        }
    }
    if distinct_nonzero_markers.len() == 1 {
        return distinct_nonzero_markers[0];
    }
    if fallback != 0 {
        fallback
    } else {
        distinct_nonzero_markers.first().copied().unwrap_or(1)
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(super) fn non_magnetic_solid_markers_and_objects(
    plan: &fullmag_ir::FemPlanIR,
) -> (Vec<u32>, BTreeSet<String>) {
    let mut fm_markers = BTreeSet::new();
    let mut nm_markers = BTreeSet::new();
    let mut nm_objects = BTreeSet::new();
    if let Some(mech) = plan.mechanics.as_ref() {
        if !plan.is_elastic_only() && !mech.materials_voigt_lab.is_empty() {
            for mat in &mech.materials_voigt_lab {
                let marker = resolve_fem_object_element_marker(
                    plan,
                    &mat.object_id,
                    &mat.geometry_name,
                    u32::from(mat.material_id),
                );
                if mat.is_ferromagnet {
                    fm_markers.insert(marker);
                } else {
                    nm_markers.insert(marker);
                    nm_objects.insert(mat.object_id.clone());
                    nm_objects.insert(mat.geometry_name.clone());
                }
            }
        }
    }
    if let Ok(Some((_, tier2))) = tier2_spin_transport::tier2_plan_entry(plan) {
        if tier2.element_materials.len() == plan.mesh.element_markers.len() {
            for (elem_idx, mat) in tier2.element_materials.iter().enumerate() {
                let marker = plan.mesh.element_markers[elem_idx];
                if marker == 0 {
                    continue;
                }
                if mat.is_magnetic {
                    fm_markers.insert(marker);
                } else {
                    nm_markers.insert(marker);
                }
            }
            for seg in &plan.object_segments {
                let start = seg.element_start as usize;
                let end = start.saturating_add(seg.element_count as usize);
                if start < end
                    && end <= tier2.element_materials.len()
                    && tier2.element_materials[start..end]
                        .iter()
                        .all(|mat| !mat.is_magnetic)
                {
                    nm_objects.insert(seg.object_id.clone());
                    if let Some(gid) = seg.geometry_id.as_ref() {
                        nm_objects.insert(gid.clone());
                    }
                }
            }
        }
    }
    let pure_nm_markers: Vec<u32> = nm_markers
        .into_iter()
        .filter(|m| *m != 0 && !fm_markers.contains(m))
        .collect();
    (pure_nm_markers, nm_objects)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn normalized_native_runtime_element_markers(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Option<Vec<u32>>, RunError> {
    if plan.mesh.element_markers.is_empty() {
        return infer_native_runtime_element_markers(plan);
    }

    let (nm_solid_markers_vec, _) = non_magnetic_solid_markers_and_objects(plan);
    let nm_solid_markers: BTreeSet<u32> = nm_solid_markers_vec.into_iter().collect();

    let preserve_body_markers = preserve_mixed_body_markers_for_runtime(plan)
        || (plan.mesh.quadratic_geometry.is_some()
            && plan.ms_element_field.is_some() && plan.a_element_field.is_some())
        || tier2_spin_transport::plan_has_tier2_spin_transport(plan)
        || plan.mechanics.as_ref().is_some_and(|m| {
            m.mode != fullmag_ir::FemMechanicalModeIR::PrescribedStrain
                && m.materials_voigt_lab.len() > 1
        });

    let distinct_nonzero = plan
        .mesh
        .element_markers
        .iter()
        .copied()
        .filter(|marker| *marker != 0 && !nm_solid_markers.contains(marker))
        .collect::<BTreeSet<_>>();
    if distinct_nonzero.is_empty() {
        return if preserve_body_markers {
            // A V2 certificate must never be paired with a synthesized binary
            // mask.  Keep the original marker vector so the native validator
            // can reject an incomplete certificate/mesh pair explicitly.
            Ok(None)
        } else {
            Ok(Some(vec![0; plan.mesh.element_markers.len()]))
        };
    }

    let magnetic_markers = if !plan.region_materials.is_empty() {
        let markers = plan
            .region_materials
            .iter()
            .map(|region| region.element_marker)
            .collect::<BTreeSet<_>>();
        let unknown = distinct_nonzero
            .difference(&markers)
            .copied()
            .collect::<Vec<_>>();
        if !unknown.is_empty() {
            return Err(RunError {
                message: format!(
                    "ambiguous native FEM magnetic region contract: mesh contains non-zero element markers {:?} that are not declared in region_materials",
                    unknown
                ),
            });
        }
        markers
    } else if distinct_nonzero.len() > 1 {
        let mut inferred = native_magnetic_markers_from_object_segments(plan);
        inferred.extend(native_magnetic_markers_from_mesh_parts(plan));
        if inferred.is_empty() {
            return Err(RunError {
                message: format!(
                    "ambiguous native FEM magnetic region contract: mesh uses multiple non-zero element markers {:?} without region_materials. Refusing to guess which regions are magnetic.",
                    distinct_nonzero
                ),
            });
        } else {
            let unknown = distinct_nonzero
                .difference(&inferred)
                .copied()
                .collect::<Vec<_>>();
            if !unknown.is_empty() {
                return Err(RunError {
                    message: format!(
                        "ambiguous native FEM magnetic region contract: mesh contains non-zero element markers {:?} that are not covered by object_segments/mesh_parts-inferred magnetic markers {:?}",
                        unknown, inferred
                    ),
                });
            }
            inferred
        }
    } else {
        distinct_nonzero
    };

    if magnetic_markers.contains(&0) {
        return Err(RunError {
            message:
                "invalid native FEM plan: magnetic runtime markers must not include element_marker=0"
                    .to_string(),
        });
    }

    if preserve_body_markers {
        // Native C++ derives its separate magnetic_element_mask from
        // cell_markers != 0.  Preserve the V2 body identities (for example
        // 1,2,0) for certificate ownership and MFEM material attributes.
        return Ok(None);
    }

    Ok(Some(
        plan.mesh
            .element_markers
            .iter()
            .map(|marker| u32::from(magnetic_markers.contains(marker)))
            .collect(),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeFemPreviewObservable {
    M,
    HEx,
    HDemag,
    DemagPhi,
    HExt,
    HDrive,
    HEff,
    Torque,
    TorqueStt,
    TorqueSot,
    HAni,
    HDmi,
    HMel,
    HAniCubic,
    HDmiBulk,
    HOe,
    HTherm,
}

impl NativeFemPreviewObservable {
    fn from_quantity(id: QuantityId) -> Option<Self> {
        Some(match id {
            QuantityId::M => Self::M,
            QuantityId::HEx => Self::HEx,
            QuantityId::HDemag => Self::HDemag,
            QuantityId::DemagPhi => Self::DemagPhi,
            QuantityId::HExt => Self::HExt,
            QuantityId::HDrive => Self::HDrive,
            QuantityId::HEff => Self::HEff,
            QuantityId::Torque => Self::Torque,
            QuantityId::TorqueStt => Self::TorqueStt,
            QuantityId::TorqueSot => Self::TorqueSot,
            QuantityId::HAni => Self::HAni,
            QuantityId::HDmi => Self::HDmi,
            QuantityId::HMel => Self::HMel,
            QuantityId::HAniCubic => Self::HAniCubic,
            QuantityId::HDmiBulk => Self::HDmiBulk,
            QuantityId::HOe => Self::HOe,
            QuantityId::HTherm => Self::HTherm,
            _ => return None,
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn fem_preview_observable(quantity: &str) -> Result<ffi::fullmag_fem_observable, RunError> {
    let id = normalize_quantity_id(quantity)?;
    let observable = NativeFemPreviewObservable::from_quantity(id).ok_or_else(|| RunError {
        message: format!(
            "native FEM preview quantity '{}' is not supported",
            id.as_str()
        ),
    })?;
    Ok(match observable {
        NativeFemPreviewObservable::M => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
        NativeFemPreviewObservable::HEx => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
        NativeFemPreviewObservable::HDemag => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG
        }
        NativeFemPreviewObservable::DemagPhi => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_DEMAG_PHI
        }
        NativeFemPreviewObservable::HExt => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EXT
        }
        NativeFemPreviewObservable::HDrive => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DRIVE
        }
        NativeFemPreviewObservable::HEff => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF
        }
        NativeFemPreviewObservable::Torque => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_TORQUE
        }
        NativeFemPreviewObservable::TorqueStt => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_TORQUE_STT
        }
        NativeFemPreviewObservable::TorqueSot => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_TORQUE_SOT
        }
        NativeFemPreviewObservable::HAni => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI
        }
        NativeFemPreviewObservable::HDmi => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI
        }
        NativeFemPreviewObservable::HMel => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_MEL
        }
        NativeFemPreviewObservable::HAniCubic => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC
        }
        NativeFemPreviewObservable::HDmiBulk => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI_BULK
        }
        NativeFemPreviewObservable::HOe => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_OE,
        NativeFemPreviewObservable::HTherm => {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_THERM
        }
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct NativeFemBackend {
    handle: *mut ffi::fullmag_fem_backend,
    stage_oersted_provider: Option<Box<StageOerstedProvider>>,
    stage_transport_provider: Option<Box<StageTransportProvider>>,
    magnetic_node_mask: Arc<[bool]>,
    frozen_mask: Option<Arc<[bool]>>,
    saturation_magnetisation_by_node: Arc<[f64]>,
    dg0_energy_projection: Option<Arc<Dg0EnergyProjection>>,
    iec_density_projection: Option<Arc<crate::fem::iec_density::IecDensityProjection>>,
    energy_density_terms: NativeFemEnergyDensityTerms,
    cubic_energy_density: Option<Arc<NativeFemCubicEnergyDensity>>,
    object_weights: Vec<(String, f64)>,
    object_node_indices: Vec<(String, Vec<u32>)>,
    object_element_indices: Option<HashMap<String, Vec<u32>>>,
    demag_solver: Option<String>,
    demag_preconditioner: Option<String>,
    adaptive_max_error: Option<f64>,
    backend_create_wall_time_ns: Option<u64>,
    rotated_dmi_only: bool,
    has_mtj_interfaces: bool,
    mtj_transport_info: Option<mtj_transport::MtjTransportRuntimeInfo>,
    is_gpu_device: bool,
    has_cpu_mechanics: bool,
    has_piezo_mechanics: bool,
    resolved_thermal_seed: Option<u64>,
    /// (core periodic map revision, local node count, map SHA-256); the map is
    /// copied and hashed again only when its native revision changes.
    local_node_map_identity: std::sync::Mutex<Option<(u64, u64, String)>>,
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug)]
struct Dg0EnergyProjection {
    // Row-major upper triangles (00,01,02,03,11,12,13,22,23,33).
    // Only stored for consistent P1 projections on curved elements.
    curved_mass: Option<Vec<[f64; 10]>>,
    nodes: Arc<[[f64; 3]]>,
    elements: Arc<[[u32; 4]]>,
    magnetic_elements: Arc<[bool]>,
    saturation_magnetisation_by_element: Arc<[f64]>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
struct PackedFemPiezoExt {
    region_piezo: Vec<ffi::fullmag_fem_region_piezo_v1>,
    electric_bcs: Vec<ffi::fullmag_fem_electric_bc_desc_v1>,
    env_times_s: Vec<f64>,
    env_values: Vec<f64>,
    potential_order: u32,
    floating_electrode_count: u32,
    gauss_solver_policy: u32,
    gauss_rel_tol: f64,
    gauss_abs_tol: f64,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl PackedFemPiezoExt {
    fn as_ffi(&self) -> ffi::fullmag_fem_mechanics_piezo_ext_v1 {
        ffi::fullmag_fem_mechanics_piezo_ext_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_piezo_ext_v1>() as u32,
            potential_order: self.potential_order,
            floating_electrode_count: self.floating_electrode_count,
            gauss_solver_policy: self.gauss_solver_policy,
            reserved0: 0,
            gauss_rel_tol: self.gauss_rel_tol,
            gauss_abs_tol: self.gauss_abs_tol,
            region_piezo: if self.region_piezo.is_empty() {
                std::ptr::null()
            } else {
                self.region_piezo.as_ptr()
            },
            region_piezo_count: self.region_piezo.len() as u64,
            electric_bcs: if self.electric_bcs.is_empty() {
                std::ptr::null()
            } else {
                self.electric_bcs.as_ptr()
            },
            electric_bc_count: self.electric_bcs.len() as u64,
            env_times_s: if self.env_times_s.is_empty() {
                std::ptr::null()
            } else {
                self.env_times_s.as_ptr()
            },
            env_values: if self.env_values.is_empty() {
                std::ptr::null()
            } else {
                self.env_values.as_ptr()
            },
            env_table_len: self.env_times_s.len() as u64,
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_piezo_time_envelope(
    env_ir: Option<&fullmag_ir::TimeEnvelopeIR>,
    env_times_s: &mut Vec<f64>,
    env_values: &mut Vec<f64>,
) -> Result<(u32, u32, u32, u32, [f64; 4]), RunError> {
    let Some(env) = env_ir else {
        return Ok((0, 0, 0, 0, [0.0; 4]));
    };
    use fullmag_engine::fdm::cpu::elastodynamics::absorbers_and_drives::{
        compile_time_envelope, CompiledTimeEnvelope,
    };
    let compiled = compile_time_envelope(env).map_err(|err| RunError {
        message: format!("FEM piezoelectric electric BC time envelope compile failed: {err}"),
    })?;
    match compiled {
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Constant { value }) => {
            Ok((1, 0, 0, 0, [value, 0.0, 0.0, 0.0]))
        }
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        }) => Ok((2, 0, 0, 0, [amplitude, frequency_hz, phase_rad, offset])),
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        }) => Ok((3, 0, 0, 0, [amplitude, t_on_s, t_off_s, 0.0])),
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points }) => {
            let offset = u32::try_from(env_times_s.len()).map_err(|_| RunError {
                message: "FEM piezoelectric envelope table offset exceeds u32".to_string(),
            })?;
            let count = u32::try_from(points.len()).map_err(|_| RunError {
                message: "FEM piezoelectric envelope table length exceeds u32".to_string(),
            })?;
            for pt in &points {
                env_times_s.push(pt.time_s);
                env_values.push(pt.value);
            }
            // interp_mode = Linear (0), extrap_mode = Hold (1) in upper 16 bits
            Ok((4, offset, count, 1u32 << 16, [0.0; 4]))
        }
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        }) => Ok((5, 0, 0, 0, [amplitude, center_s, bandwidth_hz, offset])),
        CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Tabulated { .. }) => Err(RunError {
            message: "piezoelectric tabulated time envelope was not materialized by compile_time_envelope"
                .to_string(),
        }),
        CompiledTimeEnvelope::Tabulated {
            points,
            interpolation,
            extrapolation,
        } => {
            let offset = u32::try_from(env_times_s.len()).map_err(|_| RunError {
                message: "FEM piezoelectric tabulated envelope offset exceeds u32".to_string(),
            })?;
            let count = u32::try_from(points.len()).map_err(|_| RunError {
                message: "FEM piezoelectric tabulated envelope length exceeds u32".to_string(),
            })?;
            for (t, v) in &points {
                env_times_s.push(*t);
                env_values.push(*v);
            }
            let interp_mode = match interpolation {
                fullmag_ir::TimeEnvelopeInterpolationIR::Linear => 0u32,
                fullmag_ir::TimeEnvelopeInterpolationIR::Previous => 1u32,
            };
            let extrap_mode = match extrapolation {
                fullmag_ir::TimeEnvelopeExtrapolationIR::Zero => 0u32,
                fullmag_ir::TimeEnvelopeExtrapolationIR::Hold => 1u32,
                fullmag_ir::TimeEnvelopeExtrapolationIR::Error => 2u32,
            };
            Ok((6, offset, count, interp_mode | (extrap_mode << 16), [0.0; 4]))
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_fem_piezo_ext(
    mech: &fullmag_ir::FemMechanicalPlanIR,
    region_piezo: Vec<ffi::fullmag_fem_region_piezo_v1>,
    object_to_marker: &HashMap<String, u32>,
    material_id_to_marker: &HashMap<u16, u32>,
) -> Result<PackedFemPiezoExt, RunError> {
    let mut electric_bcs = Vec::with_capacity(mech.electric_bcs.len());
    let mut env_times_s = Vec::new();
    let mut env_values = Vec::new();

    for resolved in &mech.electric_bcs {
        let (owner_opt, sel) = fullmag_ir::parse_mechanical_surface_spec(&resolved.surface)
            .map_err(|msg| RunError {
                message: format!("FEM piezoelectric electric BC surface parse failed: {msg}"),
            })?;
        let mut face_mask: u32 = 0;
        for (i, &enabled) in sel.faces.iter().enumerate() {
            if enabled {
                face_mask |= 1u32 << i;
            }
        }
        if sel.all_exterior {
            face_mask |= 1u32 << 6;
        }
        let default_owner = match &resolved.bc {
            fullmag_ir::ElectricBoundaryConditionIR::IdtVoltageDrive { object_id, .. } => {
                resolved.object_id.as_deref().or(Some(object_id.as_str()))
            }
            _ => resolved.object_id.as_deref(),
        };
        let region_marker = if let Some(owner) = owner_opt.or(default_owner) {
            object_to_marker
                .get(owner)
                .copied()
                .filter(|&marker| marker > 0)
                .ok_or_else(|| RunError {
                    message: format!(
                        "FEM piezoelectric electric BC owner '{owner}' has no encodable material marker"
                    ),
                })?
        } else if let Some(mid) = resolved.material_id {
            material_id_to_marker
                .get(&mid)
                .copied()
                .unwrap_or_else(|| u32::from(mid))
        } else {
            0
        };

        let mut desc = ffi::fullmag_fem_electric_bc_desc_v1 {
            facet_marker: 0,
            kind: ffi::FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT,
            face_mask,
            region_marker,
            electrode_index: resolved.electrode_index.unwrap_or(0),
            finger_pairs: 0,
            bipolar: 0,
            env_kind: 0,
            env_table_offset: 0,
            env_table_count: 0,
            env_interp_extrap: 0,
            reserved0: 0,
            voltage_v: 0.0,
            voltage_phasor_re_im: [0.0; 2],
            total_charge_c: 0.0,
            center_m: [0.0; 3],
            direction_unit: [0.0; 3],
            pitch_m: 0.0,
            metallization_ratio: 0.0,
            aperture_m: 0.0,
            frequency_hz: 0.0,
            phase_rad: 0.0,
            env_params: [0.0; 4],
        };

        match &resolved.bc {
            fullmag_ir::ElectricBoundaryConditionIR::OpenCircuit { .. } => {
                desc.kind = ffi::FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT;
            }
            fullmag_ir::ElectricBoundaryConditionIR::Grounded { .. } => {
                desc.kind = ffi::FULLMAG_FEM_ELECTRIC_BC_GROUNDED;
            }
            fullmag_ir::ElectricBoundaryConditionIR::DirichletPotential {
                voltage_v,
                voltage_phasor_v,
                envelope,
                ..
            } => {
                desc.kind = ffi::FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL;
                desc.voltage_v = *voltage_v;
                desc.voltage_phasor_re_im = voltage_phasor_v.unwrap_or([*voltage_v, 0.0]);
                let (ek, eoff, ecnt, eie, eparams) =
                    pack_piezo_time_envelope(envelope.as_ref(), &mut env_times_s, &mut env_values)?;
                desc.env_kind = ek;
                desc.env_table_offset = eoff;
                desc.env_table_count = ecnt;
                desc.env_interp_extrap = eie;
                desc.env_params = eparams;
            }
            fullmag_ir::ElectricBoundaryConditionIR::FloatingElectrode {
                total_charge_c, ..
            } => {
                desc.kind = ffi::FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE;
                desc.total_charge_c = *total_charge_c;
            }
            fullmag_ir::ElectricBoundaryConditionIR::IdtVoltageDrive {
                center_m,
                direction,
                pitch_m,
                finger_pairs,
                metallization_ratio,
                aperture_m,
                voltage_amplitude_v,
                voltage_phasor_v,
                frequency_hz,
                phase_rad,
                bipolar,
                envelope,
                ..
            } => {
                let d_norm = (direction[0] * direction[0]
                    + direction[1] * direction[1]
                    + direction[2] * direction[2])
                .sqrt();
                if !d_norm.is_finite() || !(d_norm > 1.0e-12) {
                    return Err(RunError {
                        message: "FEM IdtVoltageDrive requires finite non-zero propagation direction"
                            .to_string(),
                    });
                }
                desc.kind = ffi::FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE;
                desc.finger_pairs = *finger_pairs;
                desc.bipolar = u32::from(*bipolar);
                desc.voltage_v = *voltage_amplitude_v;
                desc.voltage_phasor_re_im = voltage_phasor_v.unwrap_or([
                    *voltage_amplitude_v * phase_rad.cos(),
                    *voltage_amplitude_v * phase_rad.sin(),
                ]);
                desc.center_m = *center_m;
                desc.direction_unit = [
                    direction[0] / d_norm,
                    direction[1] / d_norm,
                    direction[2] / d_norm,
                ];
                desc.pitch_m = *pitch_m;
                desc.metallization_ratio = *metallization_ratio;
                desc.aperture_m = *aperture_m;
                desc.frequency_hz = *frequency_hz;
                desc.phase_rad = *phase_rad;
                let (ek, eoff, ecnt, eie, eparams) =
                    pack_piezo_time_envelope(envelope.as_ref(), &mut env_times_s, &mut env_values)?;
                desc.env_kind = ek;
                desc.env_table_offset = eoff;
                desc.env_table_count = ecnt;
                desc.env_interp_extrap = eie;
                desc.env_params = eparams;
            }
        }
        electric_bcs.push(desc);
    }

    let gauss_solver_policy = match mech.requested_linear_solver {
        fullmag_ir::FemMechanicalSolverKindIR::Auto
        | fullmag_ir::FemMechanicalSolverKindIR::ExplicitLumpedMass => {
            ffi::FULLMAG_FEM_PIEZO_GAUSS_SOLVER_AUTO
        }
        fullmag_ir::FemMechanicalSolverKindIR::DirectCudssMkl
        | fullmag_ir::FemMechanicalSolverKindIR::MpiSuperluDistMumps => {
            ffi::FULLMAG_FEM_PIEZO_GAUSS_SOLVER_DIRECT
        }
        fullmag_ir::FemMechanicalSolverKindIR::PcgBoomeramgRbm => {
            ffi::FULLMAG_FEM_PIEZO_GAUSS_SOLVER_PCG
        }
    };

    Ok(PackedFemPiezoExt {
        region_piezo,
        electric_bcs,
        env_times_s,
        env_values,
        potential_order: mech.potential_order,
        floating_electrode_count: mech.floating_electrode_count,
        gauss_solver_policy,
        gauss_rel_tol: mech.picard_tolerance.unwrap_or(1.0e-12).min(1.0e-12),
        gauss_abs_tol: 1.0e-15,
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_fem_pml_faces(
    faces: &[String], width_m: f64, reflection: f64, f0_hz: f64,
    mut encode: impl FnMut(&str) -> Result<u32, RunError>,
) -> Result<Vec<ffi::fullmag_fem_mech_bc_desc_v1>, RunError> {
    faces.iter().map(|face| {
        Ok(ffi::fullmag_fem_mech_bc_desc_v1 {
            facet_marker: encode(face)?, bc_kind: 5, value_xyz: [0.0; 3],
            pml_width_m: width_m, pml_target_reflection: reflection, pml_f0_hz: f0_hz,
            waveform_drive_index: 0, reserved_pad: 0,
        })
    }).collect()
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Default)]
struct PackedFemSpongeAbl {
    descriptors: Vec<ffi::fullmag_fem_sponge_abl_desc_v1>,
    ramp_widths_m: Vec<f64>,
    profile_kinds: Vec<u32>,
    use_global_bbox: Vec<u32>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_fem_sponge_abls(
    absorbing_boundaries: &[fullmag_ir::ResolvedAbsorbingLayerPlanIR],
    object_to_marker: &HashMap<String, u32>,
) -> Result<PackedFemSpongeAbl, RunError> {
    let mut packed = PackedFemSpongeAbl::default();
    for resolved in absorbing_boundaries {
        let layer = &resolved.layer;
        if !layer.enabled {
            continue;
        }
        if !resolved.resolved_max_damping_per_s.is_finite()
            || resolved.resolved_max_damping_per_s < 0.0
        {
            return Err(RunError {
                message: format!(
                    "FEM SpongeAbl '{}' has non-finite or negative resolved damping",
                    layer.layer_id
                ),
            });
        }
        if resolved.resolved_max_damping_per_s == 0.0 {
            continue;
        }
        if layer.region_id.is_some() {
            return Err(RunError {
                message: format!(
                    "FEM SpongeAbl '{}' region_id masks are unsupported by the native backend",
                    layer.layer_id
                ),
            });
        }
        if layer.profile == fullmag_ir::AbsorbingBoundaryProfileIR::Custom
            || layer.expression.is_some()
        {
            return Err(RunError {
                message: format!(
                    "FEM SpongeAbl '{}' custom profiles are unsupported by the native backend",
                    layer.layer_id
                ),
            });
        }
        if !layer.total_width_m.is_finite()
            || !(layer.total_width_m > 0.0)
            || !layer.ramp_width_m.is_finite()
            || !(layer.ramp_width_m > 0.0)
            || layer.ramp_width_m > layer.total_width_m
        {
            return Err(RunError {
                message: format!(
                    "FEM SpongeAbl '{}' has invalid total_width_m or ramp_width_m",
                    layer.layer_id
                ),
            });
        }

        let mut face_mask = 0u32;
        match &layer.geometry {
            fullmag_ir::SpatialAbsorbingGeometryIR::Faces { faces } => {
                for face in faces {
                    let bit = match face {
                        fullmag_ir::AbsorbingBoundaryFaceIR::XMinus => 0u32,
                        fullmag_ir::AbsorbingBoundaryFaceIR::XPlus => 1u32,
                        fullmag_ir::AbsorbingBoundaryFaceIR::YMinus => 2u32,
                        fullmag_ir::AbsorbingBoundaryFaceIR::YPlus => 3u32,
                        fullmag_ir::AbsorbingBoundaryFaceIR::ZMinus => 4u32,
                        fullmag_ir::AbsorbingBoundaryFaceIR::ZPlus => 5u32,
                    };
                    face_mask |= 1u32 << bit;
                }
            }
            other => {
                return Err(RunError {
                    message: format!(
                        "FEM SpongeAbl '{}' geometry '{other:?}' is unsupported; use cardinal Faces",
                        layer.layer_id
                    ),
                });
            }
        }
        if face_mask == 0 {
            return Err(RunError {
                message: format!("FEM SpongeAbl '{}' has an empty face list", layer.layer_id),
            });
        }
        let region_marker = match resolved.object_id.as_deref() {
            Some(owner) => object_to_marker
                .get(owner)
                .copied()
                .filter(|&marker| marker > 0)
                .ok_or_else(|| RunError {
                    message: format!(
                        "FEM SpongeAbl '{}' targets unknown mechanical object '{owner}'",
                        layer.layer_id
                    ),
                })?,
            None if layer.frame == fullmag_ir::AbsorbingBoundaryFrameIR::Universe => 0u32,
            None => {
                return Err(RunError {
                    message: format!(
                        "FEM SpongeAbl '{}' object frame requires an owner",
                        layer.layer_id
                    ),
                });
            }
        };
        let profile_kind = match layer.profile {
            fullmag_ir::AbsorbingBoundaryProfileIR::Linear => {
                ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LINEAR
            }
            fullmag_ir::AbsorbingBoundaryProfileIR::Quadratic => {
                ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_QUADRATIC
            }
            fullmag_ir::AbsorbingBoundaryProfileIR::Smootherstep => {
                ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_SMOOTHERSTEP
            }
            fullmag_ir::AbsorbingBoundaryProfileIR::Logarithmic => {
                ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LOGARITHMIC
            }
            fullmag_ir::AbsorbingBoundaryProfileIR::Tanh => {
                ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH
            }
            fullmag_ir::AbsorbingBoundaryProfileIR::Custom => unreachable!("rejected above"),
        };
        packed.descriptors.push(ffi::fullmag_fem_sponge_abl_desc_v1 {
            region_marker,
            face_mask,
            thickness_m: layer.total_width_m,
            max_damping_per_s: resolved.resolved_max_damping_per_s,
            exponent: 2.0,
        });
        packed.ramp_widths_m.push(layer.ramp_width_m);
        packed.profile_kinds.push(profile_kind);
        packed.use_global_bbox.push(u32::from(
            layer.frame == fullmag_ir::AbsorbingBoundaryFrameIR::Universe,
        ));
    }
    Ok(packed)
}

#[cfg(all(test, any(feature = "fem-gpu", feature = "fem-native")))]
mod magnetoelastic_abl_contract_tests {
    use super::*;

    fn layer(profile: fullmag_ir::AbsorbingBoundaryProfileIR) -> fullmag_ir::ResolvedAbsorbingLayerPlanIR {
        fullmag_ir::ResolvedAbsorbingLayerPlanIR {
            object_id: Some("owner".to_string()),
            layer: fullmag_ir::SpatialAbsorbingLayerIR {
                layer_id: "abl-test".to_string(),
                name: "ABL test".to_string(),
                enabled: true,
                region_id: None,
                frame: fullmag_ir::AbsorbingBoundaryFrameIR::Universe,
                total_width_m: 2.0,
                ramp_width_m: 0.5,
                max_damping: 1.0,
                target_reflection: None,
                profile,
                expression: None,
                geometry: fullmag_ir::SpatialAbsorbingGeometryIR::Faces {
                    faces: vec![fullmag_ir::AbsorbingBoundaryFaceIR::XPlus],
                },
            },
            resolved_max_damping_per_s: 4.0,
        }
    }

    #[test]
    fn magnetoelastic_abl_preserves_profile_ramp_frame_owner_and_rejects_unsupported_masks() {
        use fullmag_ir::AbsorbingBoundaryProfileIR as Profile;
        let owner_markers = HashMap::from([("owner".to_string(), 17u32)]);
        let cases = [
            (Profile::Linear, ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LINEAR),
            (Profile::Quadratic, ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_QUADRATIC),
            (Profile::Smootherstep, ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_SMOOTHERSTEP),
            (Profile::Logarithmic, ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LOGARITHMIC),
            (Profile::Tanh, ffi::FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH),
        ];
        for (profile, expected_kind) in cases {
            let packed = pack_fem_sponge_abls(&[layer(profile)], &owner_markers).unwrap();
            assert_eq!(packed.descriptors[0].region_marker, 17);
            assert_eq!(packed.ramp_widths_m, [0.5]);
            assert_eq!(packed.profile_kinds, [expected_kind]);
            assert_eq!(packed.use_global_bbox, [1]);
        }

        let mut object_frame = layer(Profile::Smootherstep);
        object_frame.layer.frame = fullmag_ir::AbsorbingBoundaryFrameIR::Object;
        let packed = pack_fem_sponge_abls(&[object_frame], &owner_markers).unwrap();
        assert_eq!(packed.descriptors[0].region_marker, 17);
        assert_eq!(packed.use_global_bbox, [0]);

        let mut unsupported_region = layer(Profile::Linear);
        unsupported_region.layer.region_id = Some("subregion".to_string());
        assert!(pack_fem_sponge_abls(&[unsupported_region], &owner_markers).is_err());

        let mut unsupported_custom = layer(Profile::Custom);
        unsupported_custom.layer.expression = Some("u ** 2".to_string());
        assert!(pack_fem_sponge_abls(&[unsupported_custom], &owner_markers).is_err());
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolved_drive_target_markers(
    plan: &fullmag_ir::FemPlanIR,
    target: &fullmag_ir::FieldTargetIR,
) -> Result<Vec<u32>, RunError> {
    use fullmag_ir::{FemMeshPartSelector, FieldTargetIR};
    let (object_id, region_id) = match target {
        FieldTargetIR::Global {} => return Ok(Vec::new()),
        FieldTargetIR::Object { object_id } => (object_id.as_str(), None),
        FieldTargetIR::Region {
            object_id,
            region_id,
        } => (object_id.as_str(), Some(region_id.as_str())),
    };
    let mut markers = BTreeSet::new();
    for part in &plan.mesh_parts {
        if part.object_id.as_deref() != Some(object_id)
            || region_id.is_some_and(|region| {
                part.id != region && part.geometry_id.as_deref() != Some(region)
            })
        {
            continue;
        }
        match &part.element_selector {
            FemMeshPartSelector::ElementMarkerSet { markers: values } => {
                markers.extend(values.iter().copied());
            }
            FemMeshPartSelector::ElementRange { start, count } => {
                let end = start.checked_add(*count).ok_or_else(|| RunError {
                    message: "FEM regional field drive element range overflows".to_string(),
                })? as usize;
                let start = *start as usize;
                if end > plan.mesh.element_markers.len() {
                    return Err(RunError {
                        message: "FEM regional field drive element range exceeds marker table"
                            .to_string(),
                    });
                }
                markers.extend(plan.mesh.element_markers[start..end].iter().copied());
            }
            _ => {}
        }
    }
    if markers.is_empty() && region_id.is_none() {
        for segment in &plan.object_segments {
            if segment.object_id != object_id {
                continue;
            }
            let start = segment.element_start as usize;
            let end = start + segment.element_count as usize;
            if end <= plan.mesh.element_markers.len() {
                markers.extend(plan.mesh.element_markers[start..end].iter().copied());
            }
        }
    }
    if markers.is_empty() {
        return Err(RunError {
            message: format!(
                "FEM regional field drive target could not be resolved to canonical element markers: object='{}'{}",
                object_id,
                region_id.map(|region| format!(", region='{region}'")).unwrap_or_default(),
            ),
        });
    }
    Ok(markers.into_iter().collect())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn flatten_native_geometry_mask(
    geometry: &fullmag_ir::GeometryEntryIR,
    nodes: &mut Vec<ffi::fullmag_fem_geometry_mask_node>,
) -> Result<u32, RunError> {
    use fullmag_ir::GeometryEntryIR;
    let blank = |kind, child_a, child_b| ffi::fullmag_fem_geometry_mask_node {
        kind,
        child_a,
        child_b,
        center_m: [0.0; 3],
        size_m: [0.0; 3],
        axis: [0.0; 3],
        radius_m: 0.0,
        height_m: 0.0,
        translation_m: [0.0; 3],
    };
    let node = match geometry {
        GeometryEntryIR::Box { size, .. } => {
            let mut node = blank(1, 0, 0); node.size_m = *size; node
        }
        GeometryEntryIR::Cylinder { radius, height, axis, .. } => {
            if !axis.iter().all(|component| component.is_finite()) {
                return Err(RunError {
                    message: format!(
                        "FEM regional field drive geometry mask '{}' cylinder axis must contain finite values",
                        geometry.name()
                    ),
                });
            }
            let norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
            if !norm.is_finite() || norm <= 1e-12 {
                return Err(RunError {
                    message: format!(
                        "FEM regional field drive geometry mask '{}' cylinder axis must have non-zero norm (> 1e-12)",
                        geometry.name()
                    ),
                });
            }
            let mut node = blank(2, 0, 0);
            node.radius_m = *radius;
            node.height_m = *height;
            node.axis = [axis[0] / norm, axis[1] / norm, axis[2] / norm];
            node
        }
        GeometryEntryIR::Translate { base, by, .. } => {
            let child = flatten_native_geometry_mask(base, nodes)?;
            let mut node = blank(3, child, 0); node.translation_m = *by; node
        }
        GeometryEntryIR::Difference { base, tool, .. } => blank(
            4,
            flatten_native_geometry_mask(base, nodes)?,
            flatten_native_geometry_mask(tool, nodes)?,
        ),
        GeometryEntryIR::Union { a, b, .. } => blank(
            5,
            flatten_native_geometry_mask(a, nodes)?,
            flatten_native_geometry_mask(b, nodes)?,
        ),
        GeometryEntryIR::Intersection { a, b, .. } => blank(
            6,
            flatten_native_geometry_mask(a, nodes)?,
            flatten_native_geometry_mask(b, nodes)?,
        ),
        other => return Err(RunError { message: format!(
            "FEM regional field drive geometry mask '{}' uses unsupported primitive; supported: Box, Cylinder, Translate, Difference, Union, Intersection",
            other.name()) }),
    };
    let index = nodes.len() as u32;
    nodes.push(node);
    Ok(index)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_native_sot_envelope(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<
    (
        ffi::fullmag_fem_sot_envelope_desc,
        Vec<ffi::fullmag_fem_time_point>,
    ),
    RunError,
> {
    let mut descriptor = ffi::fullmag_fem_sot_envelope_desc {
        abi_version: ffi::FULLMAG_FEM_SOT_ENVELOPE_ABI_VERSION,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_sot_envelope_desc>() as u32,
        kind: ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_CONSTANT as u32,
        time_origin: ffi::fullmag_fem_time_origin::FULLMAG_FEM_TIME_ABSOLUTE as u32,
        amplitude: 1.0,
        frequency_hz: 0.0,
        phase_rad: 0.0,
        offset: 0.0,
        t_on_s: 0.0,
        t_off_s: 0.0,
        center_s: 0.0,
        bandwidth_hz: 0.0,
        points: std::ptr::null(),
        point_count: 0,
    };
    let mut points = Vec::new();
    let Some(envelope) = plan
        .spin_torque_contract
        .as_ref()
        .filter(|contract| contract.formula_version == "prescribed_sot.fullmag.v1")
        .and_then(|contract| contract.sot_envelope.as_ref())
    else {
        return Ok((descriptor, points));
    };
    match envelope {
        fullmag_ir::TimeEnvelopeIR::Constant { value } => {
            descriptor.amplitude = *value;
        }
        fullmag_ir::TimeEnvelopeIR::Sinusoidal {
            amplitude,
            frequency_hz,
            phase_rad,
            offset,
        } => {
            descriptor.kind =
                ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINUSOIDAL as u32;
            descriptor.amplitude = *amplitude;
            descriptor.frequency_hz = *frequency_hz;
            descriptor.phase_rad = *phase_rad;
            descriptor.offset = *offset;
        }
        fullmag_ir::TimeEnvelopeIR::Pulse {
            amplitude,
            t_on_s,
            t_off_s,
        } => {
            descriptor.kind = ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PULSE as u32;
            descriptor.amplitude = *amplitude;
            descriptor.t_on_s = *t_on_s;
            descriptor.t_off_s = *t_off_s;
        }
        fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points: source } => {
            descriptor.kind =
                ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PIECEWISE_LINEAR as u32;
            points = source
                .iter()
                .map(|point| ffi::fullmag_fem_time_point {
                    time_s: point.time_s,
                    value: point.value,
                })
                .collect();
            descriptor.points = optional_slice_ptr(&points);
            descriptor.point_count = points.len() as u64;
        }
        fullmag_ir::TimeEnvelopeIR::Sinc {
            amplitude,
            center_s,
            bandwidth_hz,
            offset,
        } => {
            descriptor.kind =
                ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINC_PULSE as u32;
            descriptor.amplitude = *amplitude;
            descriptor.center_s = *center_s;
            descriptor.bandwidth_hz = *bandwidth_hz;
            descriptor.offset = *offset;
        }
        fullmag_ir::TimeEnvelopeIR::Tabulated { artifact_ref, .. } => {
            return Err(RunError {
                message: format!(
                    "native FEM prescribed SOT tabulated envelope requires materialized artifact '{}'; planner keeps this lane fail-closed",
                    artifact_ref
                ),
            });
        }
    }
    Ok((descriptor, points))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn append_native_preprojected_drive_descriptor(
    descriptors: &mut Vec<ffi::fullmag_fem_regional_field_drive_desc>,
    point_storage: &mut Vec<Vec<ffi::fullmag_fem_time_point>>,
    basis_storage: &mut Vec<Vec<f64>>,
    id: &str,
    waveform: &fullmag_ir::TimeDependenceIR,
    time_origin: fullmag_ir::FieldTimeOriginIR,
    values: Vec<f64>,
    expected_value_count: usize,
) -> Result<(), RunError> {
    if values.len() != expected_value_count {
        return Err(RunError {
            message: format!(
                "preprojected antenna drive '{}' has {} values; expected {}",
                id,
                values.len(),
                expected_value_count
            ),
        });
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: format!(
                "preprojected antenna drive '{}' contains a non-finite value",
                id
            ),
        });
    }

    let mut parameters = ffi::fullmag_fem_time_dependence_parameters {
        sinusoidal: ffi::fullmag_fem_sinusoidal_time_desc {
            frequency_hz: 0.0,
            phase_rad: 0.0,
            offset: 0.0,
        },
    };
    let points = match waveform {
        fullmag_ir::TimeDependenceIR::Constant => Vec::new(),
        fullmag_ir::TimeDependenceIR::Sinusoidal {
            frequency_hz,
            phase_rad,
            offset,
        } => {
            parameters.sinusoidal = ffi::fullmag_fem_sinusoidal_time_desc {
                frequency_hz: *frequency_hz,
                phase_rad: *phase_rad,
                offset: *offset,
            };
            Vec::new()
        }
        fullmag_ir::TimeDependenceIR::Pulse { t_on, t_off } => {
            parameters.pulse = ffi::fullmag_fem_pulse_time_desc {
                t_on_s: *t_on,
                t_off_s: *t_off,
            };
            Vec::new()
        }
        fullmag_ir::TimeDependenceIR::PiecewiseLinear { points } => points
            .iter()
            .map(|point| ffi::fullmag_fem_time_point {
                time_s: point[0],
                value: point[1],
            })
            .collect(),
        fullmag_ir::TimeDependenceIR::SincPulse {
            cutoff_hz,
            t0,
            amplitude,
        } => {
            parameters.sinc_pulse = ffi::fullmag_fem_sinc_pulse_time_desc {
                cutoff_hz: *cutoff_hz,
                t0_s: *t0,
                amplitude: *amplitude,
            };
            Vec::new()
        }
    };
    let waveform_kind = match waveform {
        fullmag_ir::TimeDependenceIR::Constant => {
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_CONSTANT as u32
        }
        fullmag_ir::TimeDependenceIR::Sinusoidal { .. } => {
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINUSOIDAL as u32
        }
        fullmag_ir::TimeDependenceIR::Pulse { .. } => {
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PULSE as u32
        }
        fullmag_ir::TimeDependenceIR::PiecewiseLinear { .. } => {
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PIECEWISE_LINEAR as u32
        }
        fullmag_ir::TimeDependenceIR::SincPulse { .. } => {
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINC_PULSE as u32
        }
    };
    let digest = Sha256::digest(id.as_bytes());
    let stable_id_hash = u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
    basis_storage.push(values);
    point_storage.push(points);
    let basis = basis_storage.last().expect("pushed preprojected basis");
    let points = point_storage.last().expect("pushed waveform points");
    descriptors.push(ffi::fullmag_fem_regional_field_drive_desc {
        abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
        struct_size: std::mem::size_of::<ffi::fullmag_fem_regional_field_drive_desc>() as u32,
        stable_id_hash,
        target: ffi::fullmag_fem_field_target_desc {
            abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_field_target_desc>() as u32,
            kind: 0,
            element_markers: std::ptr::null(),
            element_marker_count: 0,
        },
        spatial_profile: ffi::fullmag_fem_spatial_profile_desc {
            abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>() as u32,
            kind: 4,
            sinc_axis: [0.0; 3],
            sinc_period_m: 0.0,
            sinc_center_m: 0.0,
            sinc_width_m: 0.0,
            sinc_window: 0,
            geometry_mask: std::ptr::null(),
            gaussian_center_x_m: 0.0,
            gaussian_center_y_m: 0.0,
            gaussian_carrier_origin_x_m: 0.0,
            gaussian_sigma_x_m: 0.0,
            gaussian_sigma_y_m: 0.0,
            gaussian_wavelength_m: 0.0,
            gaussian_carrier_phase_rad: 0.0,
            preprojected_h_xyz_a_per_m: basis.as_ptr(),
            preprojected_h_value_count: basis.len() as u64,
        },
        amplitude_b_t: 0.0,
        direction: [0.0; 3],
        waveform: ffi::fullmag_fem_time_dependence_desc {
            abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_time_dependence_desc>() as u32,
            kind: waveform_kind,
            parameters,
            points: optional_slice_ptr(points),
            point_count: points.len() as u64,
            time_program: std::ptr::null(),
            time_program_len: 0,
        },
        time_origin: match time_origin {
            fullmag_ir::FieldTimeOriginIR::StageLocal => {
                ffi::fullmag_fem_time_origin::FULLMAG_FEM_TIME_STAGE_LOCAL as u32
            }
            fullmag_ir::FieldTimeOriginIR::Absolute => {
                ffi::fullmag_fem_time_origin::FULLMAG_FEM_TIME_ABSOLUTE as u32
            }
        },
    });
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn pack_native_regional_field_drives(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<
    (
        Vec<ffi::fullmag_fem_regional_field_drive_desc>,
        Vec<Vec<u32>>,
        Vec<Vec<ffi::fullmag_fem_time_point>>,
        Vec<Vec<ffi::fullmag_fem_geometry_mask_node>>,
        Vec<Option<ffi::fullmag_fem_geometry_mask_desc>>,
        Vec<Vec<f64>>,
        Vec<Vec<f64>>,
    ),
    RunError,
> {
    use fullmag_ir::{FieldSpatialProfileIR, FieldTargetIR, FieldTimeOriginIR, TimeDependenceIR};
    let mut marker_storage = Vec::with_capacity(plan.field_drives.len());
    let mut point_storage = Vec::with_capacity(plan.field_drives.len());
    let mut geometry_node_storage = Vec::with_capacity(plan.field_drives.len());
    let consumed_mtj_antenna = mtj_circuit_consumed_antenna_drive_id(plan);
    if let Some(inactive) = plan.solved_antenna_drive_bases.iter().find(|basis| {
        Some(basis.drive.id.as_str()) != consumed_mtj_antenna
            && !basis.drive.activation.is_active_for(
                plan.time_stage.study_kind,
                plan.time_stage.active_stage_id.as_deref(),
            )
    }) {
        return Err(RunError {
            message: format!(
                "resolved FEM antenna basis '{}' is inactive in the current stage",
                inactive.drive.id
            ),
        });
    }
    let resolved_solved_bases: Vec<&fullmag_ir::ResolvedSolvedAntennaDriveBasisIR> = plan
        .solved_antenna_drive_bases
        .iter()
        .filter(|basis| Some(basis.drive.id.as_str()) != consumed_mtj_antenna)
        .collect();
    let mut basis_storage = resolved_solved_bases
        .iter()
        .map(|basis| {
            basis
                .field_xyz_apm_per_a
                .iter()
                .flat_map(|value| {
                    value
                        .iter()
                        .map(|component| component * basis.drive.peak_current_a)
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    for drive in plan.field_drives.iter().filter(|drive| drive.enabled) {
        marker_storage.push(resolved_drive_target_markers(plan, &drive.target)?);
        point_storage.push(match &drive.waveform {
            TimeDependenceIR::PiecewiseLinear { points } => points
                .iter()
                .map(|point| ffi::fullmag_fem_time_point {
                    time_s: point[0],
                    value: point[1],
                })
                .collect(),
            _ => Vec::new(),
        });
        let mut nodes = Vec::new();
        if let FieldSpatialProfileIR::GeometryMask { object_id, .. } = &drive.spatial_profile {
            let geometry = plan.field_drive_geometry_masks.iter()
                .find(|entry| entry.name() == object_id)
                .ok_or_else(|| RunError { message: format!(
                    "FEM regional field drive '{}' geometry mask '{}' is absent from the resolved plan",
                    drive.id, object_id) })?;
            flatten_native_geometry_mask(geometry, &mut nodes)?;
        }
        geometry_node_storage.push(nodes);
    }
    let procedural_point_count = point_storage.len();
    point_storage.extend(resolved_solved_bases.iter().map(|basis| {
        match &basis.drive.waveform {
            TimeDependenceIR::PiecewiseLinear { points } => points
                .iter()
                .map(|point| ffi::fullmag_fem_time_point {
                    time_s: point[0],
                    value: point[1],
                })
                .collect(),
            _ => Vec::new(),
        }
    }));
    let geometry_desc_storage: Vec<Option<ffi::fullmag_fem_geometry_mask_desc>> =
        geometry_node_storage
            .iter()
            .map(|nodes| {
                (!nodes.is_empty()).then(|| ffi::fullmag_fem_geometry_mask_desc {
                    abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                    struct_size: std::mem::size_of::<ffi::fullmag_fem_geometry_mask_desc>() as u32,
                    nodes: nodes.as_ptr(),
                    node_count: nodes.len() as u64,
                    root_index: (nodes.len() - 1) as u32,
                })
            })
            .collect();
    let mut descriptors = Vec::with_capacity(marker_storage.len());
    for (index, ((drive, markers), points)) in plan
        .field_drives
        .iter()
        .filter(|drive| drive.enabled)
        .zip(&marker_storage)
        .zip(&point_storage)
        .enumerate()
    {
        let target_kind = match drive.target {
            FieldTargetIR::Global {} => 0,
            FieldTargetIR::Object { .. } | FieldTargetIR::Region { .. } => 1,
        };
        let spatial_profile = match &drive.spatial_profile {
            FieldSpatialProfileIR::Uniform {} => ffi::fullmag_fem_spatial_profile_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>() as u32,
                kind: 0,
                sinc_axis: [0.0; 3],
                sinc_period_m: 0.0,
                sinc_center_m: 0.0,
                sinc_width_m: 0.0,
                sinc_window: 0,
                geometry_mask: std::ptr::null(),
                gaussian_center_x_m: 0.0,
                gaussian_center_y_m: 0.0,
                gaussian_carrier_origin_x_m: 0.0,
                gaussian_sigma_x_m: 0.0,
                gaussian_sigma_y_m: 0.0,
                gaussian_wavelength_m: 0.0,
                gaussian_carrier_phase_rad: 0.0,
                preprojected_h_xyz_a_per_m: std::ptr::null(),
                preprojected_h_value_count: 0,
            },
            FieldSpatialProfileIR::Sinc {
                axis,
                period_m,
                center_m,
                width_m,
                window,
            } => ffi::fullmag_fem_spatial_profile_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>() as u32,
                kind: 1,
                sinc_axis: *axis,
                sinc_period_m: *period_m,
                sinc_center_m: *center_m,
                sinc_width_m: width_m.unwrap_or(0.0),
                sinc_window: if window == "hann" { 1 } else { 0 },
                geometry_mask: std::ptr::null(),
                gaussian_center_x_m: 0.0,
                gaussian_center_y_m: 0.0,
                gaussian_carrier_origin_x_m: 0.0,
                gaussian_sigma_x_m: 0.0,
                gaussian_sigma_y_m: 0.0,
                gaussian_wavelength_m: 0.0,
                gaussian_carrier_phase_rad: 0.0,
                preprojected_h_xyz_a_per_m: std::ptr::null(),
                preprojected_h_value_count: 0,
            },
            FieldSpatialProfileIR::GeometryMask { envelope, .. } => {
                let (axis, period, center, width, window) = match envelope {
                    fullmag_ir::FieldEnvelopeIR::Uniform {} => ([0.0; 3], 0.0, 0.0, 0.0, 0),
                    fullmag_ir::FieldEnvelopeIR::Sinc {
                        axis,
                        period_m,
                        center_m,
                        width_m,
                        window,
                    } => (
                        *axis,
                        *period_m,
                        *center_m,
                        width_m.unwrap_or(0.0),
                        if window == "hann" { 1 } else { 0 },
                    ),
                };
                ffi::fullmag_fem_spatial_profile_desc {
                    abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                    struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>()
                        as u32,
                    kind: 2,
                    sinc_axis: axis,
                    sinc_period_m: period,
                    sinc_center_m: center,
                    sinc_width_m: width,
                    sinc_window: window,
                    geometry_mask: geometry_desc_storage[index]
                        .as_ref()
                        .map_or(std::ptr::null(), |descriptor| descriptor as *const _),
                    gaussian_center_x_m: 0.0,
                    gaussian_center_y_m: 0.0,
                    gaussian_carrier_origin_x_m: 0.0,
                    gaussian_sigma_x_m: 0.0,
                    gaussian_sigma_y_m: 0.0,
                    gaussian_wavelength_m: 0.0,
                    gaussian_carrier_phase_rad: 0.0,
                    preprojected_h_xyz_a_per_m: std::ptr::null(),
                    preprojected_h_value_count: 0,
                }
            }
            FieldSpatialProfileIR::GaussianPlaneWave {
                center_x_m,
                center_y_m,
                carrier_origin_x_m,
                sigma_x_m,
                sigma_y_m,
                wavelength_m,
                carrier_phase_rad,
            } => ffi::fullmag_fem_spatial_profile_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>() as u32,
                kind: 3,
                sinc_axis: [0.0; 3],
                sinc_period_m: 0.0,
                sinc_center_m: 0.0,
                sinc_width_m: 0.0,
                sinc_window: 0,
                geometry_mask: std::ptr::null(),
                gaussian_center_x_m: *center_x_m,
                gaussian_center_y_m: *center_y_m,
                gaussian_carrier_origin_x_m: *carrier_origin_x_m,
                gaussian_sigma_x_m: *sigma_x_m,
                gaussian_sigma_y_m: *sigma_y_m,
                gaussian_wavelength_m: *wavelength_m,
                gaussian_carrier_phase_rad: *carrier_phase_rad,
                preprojected_h_xyz_a_per_m: std::ptr::null(),
                preprojected_h_value_count: 0,
            },
        };
        let mut parameters = ffi::fullmag_fem_time_dependence_parameters {
            sinusoidal: ffi::fullmag_fem_sinusoidal_time_desc {
                frequency_hz: 0.0,
                phase_rad: 0.0,
                offset: 0.0,
            },
        };
        let waveform_kind = match &drive.waveform {
            TimeDependenceIR::Constant => 0,
            TimeDependenceIR::Sinusoidal {
                frequency_hz,
                phase_rad,
                offset,
            } => {
                parameters.sinusoidal = ffi::fullmag_fem_sinusoidal_time_desc {
                    frequency_hz: *frequency_hz,
                    phase_rad: *phase_rad,
                    offset: *offset,
                };
                1
            }
            TimeDependenceIR::Pulse { t_on, t_off } => {
                parameters.pulse = ffi::fullmag_fem_pulse_time_desc {
                    t_on_s: *t_on,
                    t_off_s: *t_off,
                };
                2
            }
            TimeDependenceIR::PiecewiseLinear { .. } => 3,
            TimeDependenceIR::SincPulse {
                cutoff_hz,
                t0,
                amplitude,
            } => {
                parameters.sinc_pulse = ffi::fullmag_fem_sinc_pulse_time_desc {
                    cutoff_hz: *cutoff_hz,
                    t0_s: *t0,
                    amplitude: *amplitude,
                };
                4
            }
        };
        let digest = Sha256::digest(drive.id.as_bytes());
        let stable_id_hash = u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
        descriptors.push(ffi::fullmag_fem_regional_field_drive_desc {
            abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_regional_field_drive_desc>() as u32,
            stable_id_hash,
            target: ffi::fullmag_fem_field_target_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_field_target_desc>() as u32,
                kind: target_kind,
                element_markers: optional_slice_ptr(markers),
                element_marker_count: markers.len() as u64,
            },
            spatial_profile,
            amplitude_b_t: drive.amplitude_b_t,
            direction: drive.direction,
            waveform: ffi::fullmag_fem_time_dependence_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_time_dependence_desc>() as u32,
                kind: waveform_kind,
                parameters,
                points: optional_slice_ptr(points),
                point_count: points.len() as u64,
                time_program: std::ptr::null(),
                time_program_len: 0,
            },
            time_origin: match drive.time_origin {
                FieldTimeOriginIR::StageLocal => 0,
                FieldTimeOriginIR::Absolute => 1,
            },
        });
    }
    for (index, (basis, values)) in resolved_solved_bases.iter().copied().zip(&basis_storage).enumerate() {
        if basis.field_xyz_apm_per_a.len() != plan.mesh.nodes.len() {
            return Err(RunError {
                message: format!(
                    "solved antenna drive '{}' has {} projected nodes; expected {}",
                    basis.drive.id,
                    basis.field_xyz_apm_per_a.len(),
                    plan.mesh.nodes.len()
                ),
            });
        }
        if !basis.drive.peak_current_a.is_finite() {
            return Err(RunError {
                message: format!(
                    "solved antenna drive '{}' peak current must be finite",
                    basis.drive.id
                ),
            });
        }
        let points = &point_storage[procedural_point_count + index];
        let mut parameters = ffi::fullmag_fem_time_dependence_parameters {
            sinusoidal: ffi::fullmag_fem_sinusoidal_time_desc {
                frequency_hz: 0.0,
                phase_rad: 0.0,
                offset: 0.0,
            },
        };
        let waveform_kind = match &basis.drive.waveform {
            TimeDependenceIR::Constant => 0,
            TimeDependenceIR::Sinusoidal {
                frequency_hz,
                phase_rad,
                offset,
            } => {
                parameters.sinusoidal = ffi::fullmag_fem_sinusoidal_time_desc {
                    frequency_hz: *frequency_hz,
                    phase_rad: *phase_rad,
                    offset: *offset,
                };
                1
            }
            TimeDependenceIR::Pulse { t_on, t_off } => {
                parameters.pulse = ffi::fullmag_fem_pulse_time_desc {
                    t_on_s: *t_on,
                    t_off_s: *t_off,
                };
                2
            }
            TimeDependenceIR::PiecewiseLinear { .. } => 3,
            TimeDependenceIR::SincPulse {
                cutoff_hz,
                t0,
                amplitude,
            } => {
                parameters.sinc_pulse = ffi::fullmag_fem_sinc_pulse_time_desc {
                    cutoff_hz: *cutoff_hz,
                    t0_s: *t0,
                    amplitude: *amplitude,
                };
                4
            }
        };
        let digest = Sha256::digest(basis.drive.id.as_bytes());
        descriptors.push(ffi::fullmag_fem_regional_field_drive_desc {
            abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_regional_field_drive_desc>() as u32,
            stable_id_hash: u64::from_le_bytes(digest[..8].try_into().expect("SHA-256 prefix")),
            target: ffi::fullmag_fem_field_target_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_field_target_desc>() as u32,
                kind: 0,
                element_markers: std::ptr::null(),
                element_marker_count: 0,
            },
            spatial_profile: ffi::fullmag_fem_spatial_profile_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_spatial_profile_desc>() as u32,
                kind: 4,
                sinc_axis: [0.0; 3],
                sinc_period_m: 0.0,
                sinc_center_m: 0.0,
                sinc_width_m: 0.0,
                sinc_window: 0,
                geometry_mask: std::ptr::null(),
                gaussian_center_x_m: 0.0,
                gaussian_center_y_m: 0.0,
                gaussian_carrier_origin_x_m: 0.0,
                gaussian_sigma_x_m: 0.0,
                gaussian_sigma_y_m: 0.0,
                gaussian_wavelength_m: 0.0,
                gaussian_carrier_phase_rad: 0.0,
                preprojected_h_xyz_a_per_m: values.as_ptr(),
                preprojected_h_value_count: values.len() as u64,
            },
            amplitude_b_t: 0.0,
            direction: [0.0; 3],
            waveform: ffi::fullmag_fem_time_dependence_desc {
                abi_version: ffi::FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_time_dependence_desc>() as u32,
                kind: waveform_kind,
                parameters,
                points: optional_slice_ptr(points),
                point_count: points.len() as u64,
                time_program: std::ptr::null(),
                time_program_len: 0,
            },
            time_origin: match basis.drive.time_origin {
                FieldTimeOriginIR::StageLocal => 0,
                FieldTimeOriginIR::Absolute => 1,
            },
        });
    }

    // Legacy antenna sources already have the same immutable nodal field
    // semantics as a resolved basis: the geometry is evaluated on the host
    // once, while only the authored scalar waveform is evaluated by native
    // FEM at each RK stage.  Keep this compatibility lane CPU-only through
    // runtime selection; native GPU still rejects current_modules.
    let legacy_per_unit_fields = crate::antenna_fields::compute_per_unit_antenna_fields(plan)?;
    for (module, per_unit_field) in plan.current_modules.iter().zip(legacy_per_unit_fields) {
        let fullmag_ir::CurrentModuleIR::AntennaFieldSource {
            name,
            model: fullmag_ir::AntennaFieldSourceModelIR::Mqs2p5dAz,
            drive: Some(drive),
            ..
        } = module
        else {
            continue;
        };
        let values = per_unit_field
            .into_iter()
            .flat_map(|value| {
                [
                    value[0] * drive.current_a,
                    value[1] * drive.current_a,
                    value[2] * drive.current_a,
                ]
            })
            .collect();
        let waveform = drive
            .waveform
            .clone()
            .unwrap_or(fullmag_ir::TimeDependenceIR::Constant);
        append_native_preprojected_drive_descriptor(
            &mut descriptors,
            &mut point_storage,
            &mut basis_storage,
            &format!("legacy_mqs2p5d:{name}"),
            &waveform,
            fullmag_ir::FieldTimeOriginIR::Absolute,
            values,
            plan.mesh.nodes.len() * 3,
        )?;
    }
    for mask in &plan.antenna_zeeman_masks {
        let waveform = mask
            .waveform
            .clone()
            .unwrap_or(fullmag_ir::TimeDependenceIR::Constant);
        let values = mask
            .field_xyz
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect();
        append_native_preprojected_drive_descriptor(
            &mut descriptors,
            &mut point_storage,
            &mut basis_storage,
            &format!("prescribed_zeeman_mask:{}", mask.source),
            &waveform,
            fullmag_ir::FieldTimeOriginIR::Absolute,
            values,
            plan.mesh.nodes.len() * 3,
        )?;
    }
    // Hand-written mask terms (ADR 0081): the planner's nodal basis as a
    // pre-projected drive whose time factor the library evaluates on the host
    // from the term's time program.
    let mut time_program_storage: Vec<Vec<f64>> =
        Vec::with_capacity(plan.mask_field_term_bases.len());
    for basis in &plan.mask_field_term_bases {
        let values = basis
            .field_xyz
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect();
        append_native_preprojected_drive_descriptor(
            &mut descriptors,
            &mut point_storage,
            &mut basis_storage,
            &format!("mask_field_term:{}:{}", basis.drive_id, basis.term_index),
            &fullmag_ir::TimeDependenceIR::Constant,
            basis.time_origin,
            values,
            plan.mesh.nodes.len() * 3,
        )?;
        time_program_storage.push(basis.time_program.clone());
        let program = time_program_storage.last().expect("pushed time program");
        let waveform = &mut descriptors
            .last_mut()
            .expect("pushed mask term descriptor")
            .waveform;
        waveform.kind =
            ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_HOST_EXPRESSION as u32;
        waveform.time_program = program.as_ptr();
        waveform.time_program_len = program.len() as u64;
    }
    Ok((
        descriptors,
        marker_storage,
        point_storage,
        geometry_node_storage,
        geometry_desc_storage,
        basis_storage,
        time_program_storage,
    ))
}

/// The library's interpreter of mask-term time programs must agree with the
/// Rust interpreter that planned and checked them (4 ulp, as on FDM CUDA).
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn check_native_fem_time_programs(plan: &fullmag_ir::FemPlanIR) -> Result<(), RunError> {
    const SAMPLE_TIMES_S: [f64; 5] = [0.0, 1.0e-12, 3.7e-11, 1.0e-9, 2.5e-8];
    for basis in &plan.mask_field_term_bases {
        let program = &basis.time_program;
        for time_s in SAMPLE_TIMES_S {
            let native = unsafe {
                ffi::fullmag_fem_time_expression_eval_v1(
                    program.as_ptr(),
                    program.len() as u64,
                    time_s,
                )
            };
            let rust = fullmag_expr::eval_time_program(program, time_s);
            let scale = native.abs().max(rust.abs());
            let agree = native == rust
                || (native.is_nan() && rust.is_nan())
                || (native - rust).abs() <= 4.0 * f64::EPSILON * scale;
            if !agree {
                return Err(RunError {
                    message: format!(
                        "native FEM and Rust time interpreters disagree for mask drive '{}' term {} at t = {time_s:e} s: {native:e} vs {rust:e}",
                        basis.drive_id, basis.term_index
                    ),
                });
            }
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, PartialEq)]
enum NativeFemPreviewVector {
    Cached(Arc<[[f64; 3]]>),
    Owned(Vec<[f64; 3]>),
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemPreviewVector {
    fn as_slice(&self) -> &[[f64; 3]] {
        match self {
            Self::Cached(values) => values.as_ref(),
            Self::Owned(values) => values.as_slice(),
        }
    }

    fn into_vec(self) -> Vec<[f64; 3]> {
        match self {
            Self::Cached(values) => values.to_vec(),
            Self::Owned(values) => values,
        }
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
trait NativeFemPreviewFieldSource {
    fn vector_field(&mut self, name: &str) -> Result<NativeFemPreviewVector, RunError>;
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
struct NativeFemCaptureFieldCache<F> {
    read_field: F,
    exchange: Option<Arc<[[f64; 3]]>>,
    external: Option<Arc<[[f64; 3]]>>,
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
impl<F> NativeFemCaptureFieldCache<F>
where
    F: FnMut(&str) -> Result<Vec<[f64; 3]>, RunError>,
{
    fn new(read_field: F) -> Self {
        Self {
            read_field,
            exchange: None,
            external: None,
        }
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
impl<F> NativeFemPreviewFieldSource for NativeFemCaptureFieldCache<F>
where
    F: FnMut(&str) -> Result<Vec<[f64; 3]>, RunError>,
{
    fn vector_field(&mut self, name: &str) -> Result<NativeFemPreviewVector, RunError> {
        let cached = match name {
            "H_ex" => Some(&mut self.exchange),
            "H_ext" => Some(&mut self.external),
            _ => None,
        };
        if let Some(slot) = cached {
            if let Some(values) = slot.as_ref() {
                return Ok(NativeFemPreviewVector::Cached(Arc::clone(values)));
            }
            let values: Arc<[[f64; 3]]> = (self.read_field)(name)?.into();
            *slot = Some(Arc::clone(&values));
            return Ok(NativeFemPreviewVector::Cached(values));
        }
        Ok(NativeFemPreviewVector::Owned((self.read_field)(name)?))
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn capture_requests_with_source<Request, Output, Source, Capture>(
    requests: &[Request],
    source: &mut Source,
    mut capture: Capture,
) -> Result<Vec<Output>, RunError>
where
    Source: NativeFemPreviewFieldSource,
    Capture: FnMut(&Request, &mut Source) -> Result<Output, RunError>,
{
    let mut outputs = Vec::with_capacity(requests.len());
    for request in requests {
        outputs.push(capture(request, source)?);
    }
    Ok(outputs)
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, PartialEq)]
enum NativeFemCaptureQuantityValue {
    Vector(NativeFemPreviewVector),
    Energy {
        values: Vec<f64>,
        conservative_dg0: bool,
    },
}

#[derive(Debug, Clone, Copy)]
#[cfg_attr(not(any(feature = "fem-gpu", feature = "fem-native")), allow(dead_code))]
struct NativeFemEnergyDensityTerms {
    exchange: bool,
    demag: bool,
    external: bool,
    uniaxial_anisotropy: bool,
    cubic_anisotropy: bool,
    interfacial_dmi: bool,
    bulk_dmi: bool,
}

impl NativeFemEnergyDensityTerms {
    fn from_plan(plan: &fullmag_ir::FemPlanIR) -> Self {
        Self {
            exchange: plan.enable_exchange,
            demag: plan.enable_demag,
            external: plan.external_field.is_some(),
            uniaxial_anisotropy: native_fem_plan_has_uniaxial_anisotropy(plan),
            cubic_anisotropy: native_fem_plan_has_cubic_anisotropy(plan),
            interfacial_dmi: plan.interfacial_dmi.is_some()
                || plan.rotated_interfacial_dmi.is_some()
                || plan
                    .dind_field
                    .as_ref()
                    .is_some_and(|values| !values.is_empty()),
            bulk_dmi: plan.bulk_dmi.is_some()
                || plan
                    .dbulk_field
                    .as_ref()
                    .is_some_and(|values| !values.is_empty()),
        }
    }

    fn observables_for(&self, quantity: &str) -> Option<Vec<(&'static str, f64)>> {
        let mut terms = Vec::new();
        match quantity {
            "eden_ex" => terms.push(("H_ex", -0.5)),
            "eden_demag" => terms.push(("H_demag", -0.5)),
            "eden_ext" => terms.push(("H_ext", -1.0)),
            "eden_ani" => {
                if self.uniaxial_anisotropy {
                    terms.push(("H_ani", -0.5));
                }
            }
            "eden_dmi" => {
                if self.interfacial_dmi {
                    terms.push(("H_dmi", -0.5));
                }
                if self.bulk_dmi {
                    terms.push(("H_dmi_bulk", -0.5));
                }
            }
            "eden_total" => {
                if self.exchange {
                    terms.push(("H_ex", -0.5));
                }
                if self.demag {
                    terms.push(("H_demag", -0.5));
                }
                if self.external {
                    terms.push(("H_ext", -1.0));
                }
                if self.uniaxial_anisotropy {
                    terms.push(("H_ani", -0.5));
                }
                if self.interfacial_dmi {
                    terms.push(("H_dmi", -0.5));
                }
                if self.bulk_dmi {
                    terms.push(("H_dmi_bulk", -0.5));
                }
            }
            _ => return None,
        }
        Some(terms)
    }

    #[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
    fn includes_cubic(&self, quantity: &str) -> bool {
        self.cubic_anisotropy && matches!(quantity, "eden_ani" | "eden_total")
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn copy_energy_density_values_from_source<Source: NativeFemPreviewFieldSource>(
    quantity: &str,
    node_count: usize,
    terms: NativeFemEnergyDensityTerms,
    source: &mut Source,
    saturation_magnetisation_by_node: &[f64],
    magnetic_node_mask: &[bool],
    dg0_energy_projection: Option<&Dg0EnergyProjection>,
    cubic_energy_density: Option<&NativeFemCubicEnergyDensity>,
    iec_projection: Option<&crate::fem::iec_density::IecDensityProjection>,
) -> Result<Option<Vec<f64>>, RunError> {
    let quantity = crate::quantities::normalized_quantity_name(quantity)?;
    let Some(energy_terms) = terms.observables_for(quantity) else {
        return Ok(None);
    };
    let magnetization = source.vector_field("m")?;
    let mut values = vec![0.0; node_count];
    for (field_name, prefactor) in energy_terms {
        let field = source.vector_field(field_name)?;
        if let Some(projection) = dg0_energy_projection {
            accumulate_dg0_field_dot_energy_density(
                &mut values,
                magnetization.as_slice(),
                field.as_slice(),
                projection,
                prefactor,
            )?;
            continue;
        }
        accumulate_energy_density_term(
            &mut values,
            magnetization.as_slice(),
            field.as_slice(),
            saturation_magnetisation_by_node,
            magnetic_node_mask,
            prefactor,
        )?;
    }
    if terms.includes_cubic(quantity) {
        let cubic = cubic_energy_density.ok_or_else(|| RunError {
            message: "native FEM cubic energy-density configuration is missing".to_string(),
        })?;
        accumulate_cubic_energy_density(
            &mut values,
            magnetization.as_slice(),
            cubic,
            magnetic_node_mask,
        )?;
    }
    if matches!(quantity, "eden_ex" | "eden_total") {
        if let Some(projection) = iec_projection {
            projection.accumulate(&mut values, magnetization.as_slice())?;
        }
    }
    Ok(Some(values))
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn copy_capture_quantity_value<Source: NativeFemPreviewFieldSource>(
    quantity: &str,
    node_count: usize,
    terms: NativeFemEnergyDensityTerms,
    source: &mut Source,
    saturation_magnetisation_by_node: &[f64],
    magnetic_node_mask: &[bool],
    dg0_energy_projection: Option<&Dg0EnergyProjection>,
    cubic_energy_density: Option<&NativeFemCubicEnergyDensity>,
    iec_projection: Option<&crate::fem::iec_density::IecDensityProjection>,
) -> Result<Option<NativeFemCaptureQuantityValue>, RunError> {
    if let Some(values) = copy_energy_density_values_from_source(
        quantity,
        node_count,
        terms,
        source,
        saturation_magnetisation_by_node,
        magnetic_node_mask,
        dg0_energy_projection,
        cubic_energy_density,
        iec_projection,
    )? {
        let quantity = crate::quantities::normalized_quantity_name(quantity)?;
        let conservative_dg0 = dg0_energy_projection.is_some()
            && matches!(
                quantity,
                "eden_ex" | "eden_demag" | "eden_ext" | "eden_total"
            );
        return Ok(Some(NativeFemCaptureQuantityValue::Energy {
            values,
            conservative_dg0,
        }));
    }
    let quantity = crate::quantities::normalized_quantity_name(quantity)?;
    if matches!(quantity, "H_ex" | "H_ext") {
        return Ok(Some(NativeFemCaptureQuantityValue::Vector(
            source.vector_field(quantity)?,
        )));
    }
    Ok(None)
}

pub(crate) fn can_materialize_preview_quantity(
    plan: &fullmag_ir::FemPlanIR,
    id: QuantityId,
) -> bool {
    (id == QuantityId::FrozenSpins && plan.frozen_spins.is_some())
        || NativeFemPreviewObservable::from_quantity(id).is_some()
        || NativeFemEnergyDensityTerms::from_plan(plan)
            .observables_for(id.as_str())
            .is_some()
}

#[cfg(all(test, feature = "fem-gpu"))]
pub(crate) fn make_llg_test_plan() -> fullmag_ir::FemPlanIR {
    // Match the closed, outward-oriented tetrahedron of the native LLG fixture.
    let mut plan = make_test_plan();
    plan.mesh.facets = fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
        [0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3],
    ]);
    plan.mesh.boundary_markers = vec![1; 4];
    plan.mesh_source = None;
    plan
}

#[cfg(test)]
pub(crate) fn make_test_plan() -> fullmag_ir::FemPlanIR {
    use fullmag_ir::{
        ExchangeBoundaryCondition, ExecutionPrecision, FemPlanIR, IntegratorChoice, MaterialIR,
        MeshIR,
    };

    FemPlanIR {
        gpu_bb_preconditioner: None,
        frozen_spins: None,
        mesh_name: "unit_tet".to_string(),
        mesh_source: Some("meshes/unit_tet.msh".to_string()),
        mesh: MeshIR {
            mesh_name: "unit_tet".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            quadratic_geometry: None,
            per_domain_quality: std::collections::HashMap::new(),
        },
        object_segments: Vec::new(),
        mesh_parts: Vec::new(),
        mesh_build_report: None,
        domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
        domain_frame: None,
        fe_order: 1,
        hmax: 0.4,
        initial_magnetization: vec![[1.0, 0.0, 0.0]; 4],
        material: MaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.5,
            uniaxial_anisotropy: None,
            anisotropy_axis: None,
            uniaxial_anisotropy_k2: None,
            cubic_anisotropy_kc1: None,
            cubic_anisotropy_kc2: None,
            cubic_anisotropy_kc3: None,
            cubic_anisotropy_axis1: None,
            cubic_anisotropy_axis2: None,
            ms_field: None,
            a_field: None,
            alpha_field: None,
            ku_field: None,
            ku2_field: None,
            kc1_field: None,
            kc2_field: None,
            kc3_field: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            exchange_stiffness_perp: None,
            a_perp_field: None,
            curie_temperature: None,
            curie_temperature_field: None,
        },
        anisotropy_axis_field: None,
        ms_element_field: None,
        a_element_field: None,
        region_materials: Vec::new(),
        enable_exchange: true,
        enable_demag: false,
        external_field: Some([1.0, 2.0, 3.0]),
        antenna_zeeman_masks: Vec::new(),
        solved_antenna_drive_bases: Vec::new(),
        field_drives: Vec::new(),
        field_drive_geometry_masks: Vec::new(),
        mask_field_term_bases: Vec::new(),
        time_stage: Default::default(),
        current_modules: vec![],
        spin_transport_plans: vec![],
        charge_transport_plans: vec![],
        gyromagnetic_ratio: 2.211e5,
        precision: ExecutionPrecision::Double,
        exchange_bc: ExchangeBoundaryCondition::Neumann,
        integrator: Some(IntegratorChoice::Heun),
        fixed_timestep: Some(1e-13),
        adaptive_timestep: None,
        field_refresh: None,
        relaxation: None,
        demag_realization: None,
        air_box_config: None,
        interfacial_dmi: None,
        rotated_interfacial_dmi: None,
        dmi_interface_normal: None,
        dmi_normal_field: None,
        bulk_dmi: None,
        dind_field: None,
        dbulk_field: None,
        temperature: None,
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        spin_torque_contract: None,
        has_oersted_cylinder: false,
        oersted_current: None,
        oersted_radius: None,
        oersted_center: None,
        oersted_axis: None,
        oersted_field_xyz: None,
        oersted_time_dep_kind: 0,
        oersted_time_dep_freq: 0.0,
        oersted_time_dep_phase: 0.0,
        oersted_time_dep_offset: 0.0,
        oersted_time_dep_t_on: 0.0,
        oersted_time_dep_t_off: 0.0,
        magnetoelastic: None,
        mechanics: None,
        demag_solver_policy: None,
        thermal_seed_config: None,
        oersted_realization: None,
        gpu_device_index: None,
        mfem_device_string: None,
        use_consistent_mass: None,
        mtj_interfaces: None,
        voronoi_realizations: Vec::new(),
        exchange_normal_field: None,
        allow_zero_ms: false,
        llb: None,
    }
}

#[cfg(test)]
mod energy_density_terms_tests {
    use super::*;

    #[test]
    fn rotated_dmi_is_an_aggregate_operand_for_eden_dmi_and_eden_total() {
        let mut plan = make_test_plan();
        plan.interfacial_dmi = None;
        plan.bulk_dmi = None;
        plan.rotated_interfacial_dmi = Some(3.0e-3);

        let terms = NativeFemEnergyDensityTerms::from_plan(&plan);

        assert!(
            terms.interfacial_dmi,
            "rotated interfacial DMI must activate the aggregate DMI operand"
        );
        assert_eq!(
            terms.observables_for("eden_dmi"),
            Some(vec![("H_dmi", -0.5)])
        );
        assert_eq!(
            terms.observables_for("eden_total"),
            Some(vec![("H_ex", -0.5), ("H_ext", -1.0), ("H_dmi", -0.5)])
        );
    }
}

#[cfg(test)]
mod live_observation_copy_cache_tests {
    use super::*;
    use crate::types::{LivePreviewField, LivePreviewRequest};
    use std::{cell::RefCell, collections::HashMap, rc::Rc};

    #[derive(Default)]
    struct Store {
        values: HashMap<String, Vec<[f64; 3]>>,
        reads: HashMap<String, usize>,
        fail_on: Option<String>,
    }

    #[derive(Clone, Default)]
    struct Reader(Rc<RefCell<Store>>);

    impl Reader {
        fn vector_values(base: f64) -> Vec<[f64; 3]> {
            (0..5)
                .map(|node| {
                    let x = base + node as f64;
                    [x, 0.25 * x - 0.5, 0.75 - 0.125 * x]
                })
                .collect()
        }

        fn fixture() -> Self {
            Self(Rc::new(RefCell::new(Store {
                values: HashMap::from([
                    ("m".into(), Self::vector_values(0.5)),
                    ("H_ex".into(), Self::vector_values(2.0)),
                    ("H_ext".into(), Self::vector_values(-1.5)),
                    ("H_demag".into(), Self::vector_values(4.0)),
                ]),
                ..Store::default()
            })))
        }

        fn read(&self, name: &str) -> Result<Vec<[f64; 3]>, RunError> {
            let mut store = self.0.borrow_mut();
            *store.reads.entry(name.to_string()).or_default() += 1;
            if store.fail_on.as_deref() == Some(name) {
                return Err(RunError {
                    message: format!("test source failed for {name}"),
                });
            }
            store.values.get(name).cloned().ok_or_else(|| RunError {
                message: format!("test source is missing {name}"),
            })
        }

        fn count(&self, name: &str) -> usize {
            self.0.borrow().reads.get(name).copied().unwrap_or(0)
        }

        fn clear_counts(&self) {
            self.0.borrow_mut().reads.clear();
        }

        fn replace(&self, name: &str, values: Vec<[f64; 3]>) {
            self.0.borrow_mut().values.insert(name.to_string(), values);
        }

        fn fail_on(&self, name: &str) {
            self.0.borrow_mut().fail_on = Some(name.to_string());
        }
    }

    fn terms() -> NativeFemEnergyDensityTerms {
        NativeFemEnergyDensityTerms {
            exchange: true,
            demag: true,
            external: true,
            uniaxial_anisotropy: false,
            cubic_anisotropy: false,
            interfacial_dmi: false,
            bulk_dmi: false,
        }
    }

    type TestSource =
        NativeFemCaptureFieldCache<Box<dyn FnMut(&str) -> Result<Vec<[f64; 3]>, RunError>>>;

    fn make_source(reader: Reader) -> TestSource {
        NativeFemCaptureFieldCache::new(Box::new(move |name| reader.read(name)))
    }

    fn capture(
        quantities: &[&str],
        source: &mut impl NativeFemPreviewFieldSource,
        projection: Option<&Dg0EnergyProjection>,
        mask: &[bool],
    ) -> Result<Vec<NativeFemCaptureQuantityValue>, RunError> {
        capture_requests_with_source(quantities, source, |quantity, source| {
            copy_capture_quantity_value(
                quantity,
                mask.len(),
                terms(),
                source,
                &[2.0, 3.0, 4.0, 5.0, 6.0],
                mask,
                projection,
                None,
                None,
            )?
            .ok_or_else(|| RunError {
                message: format!("unsupported capture quantity {quantity}"),
            })
        })
    }

    fn as_preview_fields(
        quantities: &[&str],
        values: &[NativeFemCaptureQuantityValue],
        mask: &[bool],
    ) -> Vec<LivePreviewField> {
        quantities
            .iter()
            .zip(values)
            .map(|(quantity, value)| {
                let request = LivePreviewRequest {
                    quantity: (*quantity).into(),
                    all_layers: true,
                    every_n: 1,
                    auto_scale_enabled: false,
                    max_points: u32::MAX,
                    ..LivePreviewRequest::default()
                };
                match value {
                    NativeFemCaptureQuantityValue::Vector(field) => {
                        build_mesh_preview_field_with_active_mask(
                            &request,
                            field.as_slice(),
                            Some(mask.to_vec()),
                        )
                    }
                    NativeFemCaptureQuantityValue::Energy {
                        values,
                        conservative_dg0,
                    } => build_native_fem_energy_density_preview_field(
                        &request,
                        values,
                        mask.to_vec(),
                        *conservative_dg0,
                    ),
                }
            })
            .collect()
    }

    fn assert_bitwise_equal_fields(left: &[LivePreviewField], right: &[LivePreviewField]) {
        assert_eq!(left, right);
        for (left, right) in left.iter().zip(right) {
            assert_eq!(left.active_mask, right.active_mask);
            assert_eq!(
                left.vector_field_values.iter().map(|value| value.to_bits()).collect::<Vec<_>>(),
                right.vector_field_values.iter().map(|value| value.to_bits()).collect::<Vec<_>>(),
            );
        }
    }

    fn individual_capture(
        quantities: &[&str],
        reader: &Reader,
        projection: Option<&Dg0EnergyProjection>,
        mask: &[bool],
    ) -> Vec<NativeFemCaptureQuantityValue> {
        quantities
            .iter()
            .map(|quantity| {
                let mut source = make_source(reader.clone());
                capture(&[*quantity], &mut source, projection, mask)
                    .expect("individual source read")
                    .remove(0)
            })
            .collect()
    }

    #[test]
    fn batch_matches_individual_nodal_and_dg0_outputs_and_reads_exchange_external_once() {
        let quantities = ["H_ex", "H_ext", "eden_ex", "eden_ext", "eden_total"];
        let nodal_mask = [true, false, true, true, false];
        let reader = Reader::fixture();
        let baseline = individual_capture(&quantities, &reader, None, &nodal_mask);
        reader.clear_counts();
        let mut source = make_source(reader.clone());
        let batch = capture(&quantities, &mut source, None, &nodal_mask).expect("batch capture");
        assert_eq!(reader.count("H_ex"), 1);
        assert_eq!(reader.count("H_ext"), 1);
        assert_eq!(reader.count("m"), 3);
        assert_eq!(reader.count("H_demag"), 1);
        let batch_fields = as_preview_fields(&quantities, &batch, &nodal_mask);
        let baseline_fields = as_preview_fields(&quantities, &baseline, &nodal_mask);
        assert_bitwise_equal_fields(&batch_fields, &baseline_fields);
        for quantity in ["eden_ex", "eden_ext", "eden_total"] {
            let field = batch_fields
                .iter()
                .find(|field| field.quantity == quantity)
                .unwrap();
            assert_eq!(field.vector_field_values[1], 0.0);
            assert_eq!(field.active_mask, Some(nodal_mask.to_vec()));
        }

        let projection = Dg0EnergyProjection {
            curved_mass: None,
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, -1.0],
            ]
            .into(),
            elements: vec![[0, 1, 2, 3], [0, 1, 2, 4]].into(),
            magnetic_elements: vec![true, false].into(),
            saturation_magnetisation_by_element: vec![2.0, 0.0].into(),
        };
        let dg0_mask = [true, true, true, true, false];
        let dg0_baseline = individual_capture(&quantities, &reader, Some(&projection), &dg0_mask);
        reader.clear_counts();
        let mut source = make_source(reader.clone());
        let dg0_batch = capture(&quantities, &mut source, Some(&projection), &dg0_mask)
            .expect("DG0 batch capture");
        assert_eq!(reader.count("H_ex"), 1);
        assert_eq!(reader.count("H_ext"), 1);
        let dg0_batch_fields = as_preview_fields(&quantities, &dg0_batch, &dg0_mask);
        let dg0_baseline_fields = as_preview_fields(&quantities, &dg0_baseline, &dg0_mask);
        assert_bitwise_equal_fields(&dg0_batch_fields, &dg0_baseline_fields);
        for quantity in ["eden_ex", "eden_ext", "eden_total"] {
            let field = dg0_batch_fields
                .iter()
                .find(|field| field.quantity == quantity)
                .unwrap();
            assert_eq!(
                field.spatial_kind,
                "fem_nodal_conservative_tetra_projection"
            );
            assert_eq!(field.vector_field_values[4], 0.0);
            assert_eq!(field.active_mask, Some(dg0_mask.to_vec()));
        }
    }

    #[test]
    fn each_capture_re_reads_at_the_same_step_and_provider_failure_aborts_the_batch() {
        let quantities = ["H_ex", "H_ext", "eden_total"];
        let mask = [true, false, true, true, false];
        let reader = Reader::fixture();
        // No accepted step advances between these capture-local provider instances.
        let mut first_source = make_source(reader.clone());
        let first = capture(&quantities, &mut first_source, None, &mask).expect("first capture");
        let old_value = match &first[0] {
            NativeFemCaptureQuantityValue::Vector(field) => field.as_slice()[0][0],
            _ => unreachable!(),
        };
        reader.replace("H_ex", vec![[91.0, 2.0, 3.0]; mask.len()]);
        reader.clear_counts();
        let mut next_source = make_source(reader.clone());
        let next =
            capture(&quantities, &mut next_source, None, &mask).expect("next same-step capture");
        let new_value = match &next[0] {
            NativeFemCaptureQuantityValue::Vector(field) => field.as_slice()[0][0],
            _ => unreachable!(),
        };
        assert_ne!(old_value, new_value);
        assert_eq!(reader.count("H_ex"), 1);
        assert_eq!(reader.count("H_ext"), 1);

        reader.clear_counts();
        reader.fail_on("H_ext");
        let mut failing_source = make_source(reader.clone());
        assert!(capture(&quantities, &mut failing_source, None, &mask).is_err());
        assert_eq!(reader.count("H_ex"), 1);
        assert_eq!(reader.count("H_ext"), 1);
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug)]
struct NativeFemCubicEnergyDensity {
    kc1_by_node: Arc<[f64]>,
    kc2_by_node: Arc<[f64]>,
    kc3_by_node: Arc<[f64]>,
    axis1: [f64; 3],
    axis2: [f64; 3],
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolved_nodal_material_coefficient(
    name: &str,
    uniform: f64,
    field: Option<&[f64]>,
    node_count: usize,
) -> Result<Arc<[f64]>, RunError> {
    let values = match field {
        Some(values) if values.len() != node_count => {
            return Err(RunError {
                message: format!(
                    "native FEM nodal {name} field has {} values for {node_count} mesh nodes",
                    values.len()
                ),
            });
        }
        Some(values) => values.to_vec(),
        None => vec![uniform; node_count],
    };
    if values.iter().any(|value| !value.is_finite()) {
        return Err(RunError {
            message: format!("native FEM resolved nodal {name} values must be finite"),
        });
    }
    Ok(values.into())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolved_cubic_energy_density(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Option<Arc<NativeFemCubicEnergyDensity>>, RunError> {
    if !native_fem_plan_has_cubic_anisotropy(plan) {
        return Ok(None);
    }
    let node_count = plan.mesh.nodes.len();
    Ok(Some(Arc::new(NativeFemCubicEnergyDensity {
        kc1_by_node: resolved_nodal_material_coefficient(
            "Kc1",
            plan.material.cubic_anisotropy_kc1.unwrap_or(0.0),
            plan.material.kc1_field.as_deref(),
            node_count,
        )?,
        kc2_by_node: resolved_nodal_material_coefficient(
            "Kc2",
            plan.material.cubic_anisotropy_kc2.unwrap_or(0.0),
            plan.material.kc2_field.as_deref(),
            node_count,
        )?,
        kc3_by_node: resolved_nodal_material_coefficient(
            "Kc3",
            plan.material.cubic_anisotropy_kc3.unwrap_or(0.0),
            plan.material.kc3_field.as_deref(),
            node_count,
        )?,
        axis1: plan
            .material
            .cubic_anisotropy_axis1
            .unwrap_or([1.0, 0.0, 0.0]),
        axis2: plan
            .material
            .cubic_anisotropy_axis2
            .unwrap_or([0.0, 1.0, 0.0]),
    })))
}

fn native_fem_plan_has_uniaxial_anisotropy(plan: &fullmag_ir::FemPlanIR) -> bool {
    plan.material.uniaxial_anisotropy.is_some()
        || plan.material.uniaxial_anisotropy_k2.is_some()
        || plan
            .material
            .ku_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        || plan
            .material
            .ku2_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        || plan.region_materials.iter().any(|rm| {
            rm.material.uniaxial_anisotropy.is_some()
                || rm.material.uniaxial_anisotropy_k2.is_some()
                || rm
                    .material
                    .ku_field
                    .as_ref()
                    .is_some_and(|values| !values.is_empty())
                || rm
                    .material
                    .ku2_field
                    .as_ref()
                    .is_some_and(|values| !values.is_empty())
        })
}

fn native_fem_plan_has_cubic_anisotropy(plan: &fullmag_ir::FemPlanIR) -> bool {
    plan.material.cubic_anisotropy_kc1.is_some()
        || plan.material.cubic_anisotropy_kc2.is_some()
        || plan.material.cubic_anisotropy_kc3.is_some()
        || plan
            .material
            .kc1_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        || plan
            .material
            .kc2_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
        || plan
            .material
            .kc3_field
            .as_ref()
            .is_some_and(|values| !values.is_empty())
}

/// Per-cell P1 moments in canonical vertex order, including air. Request
/// four row sums for DG0 averaging, or ten independent entries for a weak product.
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn curved_p1_cell_weights<const N: usize>(
    mesh: &fullmag_ir::MeshIR,
) -> Result<Option<Vec<[f64; N]>>, RunError> {
    if mesh.quadratic_geometry.is_none() {
        return Ok(None);
    }
    mesh.validate_quadratic_geometry().map_err(|message| RunError { message })?;
    if !matches!(N, 4 | 10) || mesh.element_markers.len() != mesh.cell_count() {
        return Err(RunError {
            message: "Invalid curved P1 moment request or cell markers".into(),
        });
    }
    let mut packed = PackedNativeMesh::new(mesh);
    packed.normalize_v3_one_owner_material_interfaces(mesh);
    let desc = packed.descriptor(mesh);
    let mut weights = vec![[0.0; N]; mesh.cell_count()];
    let flat = weights.as_flattened_mut();
    let mut error = [0 as std::ffi::c_char; 512];
    // SAFETY: packed and mesh own all inputs through the synchronous call.
    // The unique output slice and error buffer both carry their scalar lengths.
    let rc = unsafe {
        ffi::fullmag_fem_curved_p1_cell_weights_v1(
            &desc, N as u32, flat.as_mut_ptr(), flat.len() as u64,
            error.as_mut_ptr(), error.len(),
        )
    };
    if rc != 0 {
        // SAFETY: the initialized error buffer is written with bounded snprintf.
        let reason = unsafe { std::ffi::CStr::from_ptr(error.as_ptr()) };
        return Err(RunError {
            message: format!("Curved P1 integration failed: {}", reason.to_string_lossy()),
        });
    }
    if flat.iter().any(|w| !w.is_finite() || *w <= 0.) {
        return Err(RunError {
            message: "Curved P1 integration returned a nonpositive or nonfinite moment".into(),
        });
    }
    Ok(Some(weights))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn project_element_scalars_to_nodes(
    mesh: &fullmag_ir::MeshIR,
    element_values: &[f64],
) -> Result<Vec<f64>, RunError> {
    let curved = curved_p1_cell_weights::<4>(mesh)?;
    if mesh
        .cells
        .types
        .iter()
        .any(|cell_type| *cell_type != fullmag_ir::FemCellTypeIR::Tet4)
    {
        return mtj_interfaces::project_mixed_element_scalars_to_nodes(mesh, element_values);
    }
    let elements = mesh.require_tet4_elements().map_err(|error| RunError {
        message: format!(
            "native FEM DG0 projection requires tet4 cells; mixed-cell execution is unavailable: {error}"
        ),
    })?;
    if element_values.len() != elements.len() {
        return Err(RunError {
            message: format!(
                "native FEM DG0 projection received {} coefficients for {} elements",
                element_values.len(),
                elements.len()
            ),
        });
    }
    let mixed_air_domain = mesh.element_markers.iter().any(|marker| *marker == 0)
        && mesh.element_markers.iter().any(|marker| *marker != 0);
    let mut weighted_values = vec![0.0; mesh.nodes.len()];
    let mut lumped_volumes = vec![0.0; mesh.nodes.len()];
    for (element_index, (element, value)) in elements.iter().zip(element_values).enumerate() {
        if (mixed_air_domain || curved.is_some())
            && mesh
                .element_markers
                .get(element_index)
                .is_some_and(|marker| *marker == 0)
        {
            continue;
        }
        if !value.is_finite() || *value < 0.0 {
            return Err(RunError {
                message: format!(
                    "native FEM DG0 projection coefficient at element {element_index} must be finite and non-negative"
                ),
            });
        }
        if let Some(weights) = &curved {
            for (&node, &weight) in element.iter().zip(&weights[element_index]) {
                weighted_values[node as usize] += weight * *value;
                lumped_volumes[node as usize] += weight;
            }
            continue;
        }
        let [a, b, c, d] = element.map(|index| {
            mesh.nodes
                .get(index as usize)
                .copied()
                .ok_or_else(|| RunError {
                    message: format!(
                        "native FEM DG0 projection element {element_index} references missing node {index}"
                    ),
                })
        });
        let (a, b, c, d) = (a?, b?, c?, d?);
        let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
        let cross = [
            ac[1] * ad[2] - ac[2] * ad[1],
            ac[2] * ad[0] - ac[0] * ad[2],
            ac[0] * ad[1] - ac[1] * ad[0],
        ];
        let volume = (ab[0] * cross[0] + ab[1] * cross[1] + ab[2] * cross[2]).abs() / 6.0;
        if !volume.is_finite() || volume <= 0.0 {
            return Err(RunError {
                message: format!(
                    "native FEM DG0 projection element {element_index} has non-positive volume"
                ),
            });
        }
        let lumped_volume = volume * 0.25;
        for node_index in element {
            let node_index = *node_index as usize;
            weighted_values[node_index] += lumped_volume * *value;
            lumped_volumes[node_index] += lumped_volume;
        }
    }
    Ok(weighted_values
        .into_iter()
        .zip(lumped_volumes)
        .map(|(weighted_value, lumped_volume)| {
            if lumped_volume > 0.0 {
                weighted_value / lumped_volume
            } else {
                0.0
            }
        })
        .collect())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn resolved_saturation_magnetisation_by_node(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<Vec<f64>, RunError> {
    let values = if let Some(element_values) = mtj_interfaces::effective_ms_element_field(plan) {
        project_element_scalars_to_nodes(&plan.mesh, element_values)?
    } else if let Some(node_values) = plan.material.ms_field.as_ref() {
        if node_values.len() != plan.mesh.nodes.len() {
            return Err(RunError {
                message: format!(
                    "native FEM nodal Ms field has {} values for {} mesh nodes",
                    node_values.len(),
                    plan.mesh.nodes.len()
                ),
            });
        }
        node_values.clone()
    } else {
        vec![plan.material.saturation_magnetisation; plan.mesh.nodes.len()]
    };
    if values
        .iter()
        .any(|value| !value.is_finite() || *value < 0.0)
    {
        return Err(RunError {
            message: "native FEM resolved nodal Ms values must be finite and non-negative"
                .to_string(),
        });
    }
    Ok(values)
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn build_native_fem_energy_density_preview_field(
    request: &LivePreviewRequest,
    values: &[f64],
    active_mask: Vec<bool>,
    conservative_dg0_energy: bool,
) -> LivePreviewField {
    let mut field =
        build_mesh_scalar_preview_field_with_active_mask(request, values, Some(active_mask));
    field.spatial_kind = if conservative_dg0_energy {
        "fem_nodal_conservative_tetra_projection".to_string()
    } else {
        "fem_nodal_visualization_projection".to_string()
    };
    field
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn build_native_fem_frozen_spins_preview_field(
    request: &LivePreviewRequest,
    frozen_mask: &[bool],
    active_mask: &[bool],
) -> Result<LivePreviewField, RunError> {
    if frozen_mask.len() != active_mask.len() {
        return Err(RunError {
            message: format!(
                "native FEM Frozen Spins mask length {} differs from magnetic node mask length {}",
                frozen_mask.len(),
                active_mask.len()
            ),
        });
    }
    let values = frozen_mask
        .iter()
        .map(|frozen| f64::from(*frozen))
        .collect::<Vec<_>>();
    Ok(build_mesh_scalar_preview_field_with_active_mask(
        request,
        &values,
        Some(active_mask.to_vec()),
    ))
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug)]
pub(crate) struct NativeFemPreviewSnapshot {
    handle: *mut ffi::fullmag_fem_preview_snapshot,
    request: LivePreviewRequest,
    active_mask: Option<Arc<[bool]>>,
    host_frozen_mask: Option<Arc<[bool]>>,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
unsafe impl Send for NativeFemPreviewSnapshot {}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug)]
pub(crate) struct NativeFemFieldSnapshot {
    handle: *mut ffi::fullmag_fem_field_snapshot,
    pub(crate) name: String,
    pub(crate) step: u64,
    pub(crate) time: f64,
    pub(crate) solver_dt: f64,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
unsafe impl Send for NativeFemFieldSnapshot {}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug)]
pub(crate) struct NativeFemEnergyDensitySnapshot {
    request: LivePreviewRequest,
    magnetization: NativeFemFieldSnapshot,
    terms: Vec<(bool, f64, NativeFemFieldSnapshot)>,
    cubic_energy_density: Option<Arc<NativeFemCubicEnergyDensity>>,
    saturation_magnetisation_by_node: Arc<[f64]>,
    dg0_energy_projection: Option<Arc<Dg0EnergyProjection>>,
    iec_density_projection: Option<Arc<crate::fem::iec_density::IecDensityProjection>>,
    active_mask: Arc<[bool]>,
    node_count: usize,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
unsafe impl Send for NativeFemEnergyDensitySnapshot {}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeFemFieldSnapshotInfo {
    pub node_count: usize,
    pub component_count: usize,
    pub scalar_bytes: usize,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_segment_weight(
    plan: &fullmag_ir::FemPlanIR,
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> f64 {
    let explicit_count = plan
        .mesh_parts
        .iter()
        .find(|part| {
            part.role == fullmag_ir::FemMeshPartRole::MagneticObject
                && (part
                    .object_id
                    .as_deref()
                    .is_some_and(|id| native_fem_object_ids_match(id, &segment.object_id))
                    || part
                        .geometry_id
                        .as_deref()
                        .zip(segment.geometry_id.as_deref())
                        .is_some_and(|(part_geometry, segment_geometry)| {
                            native_fem_object_ids_match(part_geometry, segment_geometry)
                        })
                    || native_fem_object_ids_match(&part.id, &segment.object_id))
        })
        .map(|part| {
            part.node_indices
                .iter()
                .filter(|index| (**index as usize) < plan.mesh.nodes.len())
                .collect::<BTreeSet<_>>()
                .len()
        })
        .unwrap_or(0);
    if explicit_count > 0 {
        explicit_count as f64
    } else {
        f64::from(segment.node_count.max(1))
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_matching_object_part<'a>(
    plan: &'a fullmag_ir::FemPlanIR,
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> Option<&'a fullmag_ir::FemMeshPartIR> {
    plan.mesh_parts.iter().find(|part| {
        part.role == fullmag_ir::FemMeshPartRole::MagneticObject
            && (part
                .object_id
                .as_deref()
                .is_some_and(|id| native_fem_object_ids_match(id, &segment.object_id))
                || part
                    .geometry_id
                    .as_deref()
                    .zip(segment.geometry_id.as_deref())
                    .is_some_and(|(part_geometry, segment_geometry)| {
                        native_fem_object_ids_match(part_geometry, segment_geometry)
                    })
                || native_fem_object_ids_match(&part.id, &segment.object_id))
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_segment_node_indices(
    plan: &fullmag_ir::FemPlanIR,
    segment: &fullmag_ir::FemObjectSegmentIR,
) -> Vec<u32> {
    if let Some(part) = native_fem_matching_object_part(plan, segment) {
        if !part.node_indices.is_empty() {
            return part
                .node_indices
                .iter()
                .copied()
                .filter(|index| (*index as usize) < plan.mesh.nodes.len())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        if let fullmag_ir::FemMeshPartSelector::NodeRange { start, count } = &part.node_selector {
            let end = start
                .saturating_add(*count)
                .min(plan.mesh.nodes.len() as u32);
            return (*start..end).collect();
        }
    }

    let start = segment.node_start.min(plan.mesh.nodes.len() as u32);
    let end = segment
        .node_start
        .saturating_add(segment.node_count)
        .min(plan.mesh.nodes.len() as u32);
    if end <= start {
        Vec::new()
    } else {
        (start..end).collect()
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_object_node_indices(plan: &fullmag_ir::FemPlanIR) -> Vec<(String, Vec<u32>)> {
    if plan.object_segments.is_empty() {
        return vec![(
            "free".to_string(),
            (0..plan.mesh.nodes.len() as u32).collect(),
        )];
    }

    let mut by_object: HashMap<String, BTreeSet<u32>> = HashMap::new();
    for segment in &plan.object_segments {
        if segment.object_id == "__air__" {
            continue;
        }
        let nodes = native_fem_segment_node_indices(plan, segment);
        if nodes.is_empty() {
            continue;
        }
        by_object
            .entry(segment.object_id.clone())
            .or_default()
            .extend(nodes);
    }

    let mut collected = by_object
        .into_iter()
        .map(|(object_id, nodes)| (object_id, nodes.into_iter().collect::<Vec<_>>()))
        .filter(|(_, nodes)| !nodes.is_empty())
        .collect::<Vec<_>>();
    collected.sort_by(|a, b| a.0.cmp(&b.0));
    if collected.is_empty() {
        vec![(
            "free".to_string(),
            (0..plan.mesh.nodes.len() as u32).collect(),
        )]
    } else {
        collected
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn native_fem_object_ids_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let clean_a = a.strip_suffix("_geom").unwrap_or(a);
    let clean_b = b.strip_suffix("_geom").unwrap_or(b);
    clean_a == clean_b
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn managed_fem_runtime_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("FULLMAG_FEM_RUNTIME_ROOT").map(PathBuf::from) {
        if root.join("openmpi/share/openmpi").is_dir() {
            return Some(root);
        }
    }
    if let Some(root) = std::env::var_os("FULLMAG_REPO_ROOT")
        .map(PathBuf::from)
        .map(|root| root.join(".fullmag/runtimes/fem-gpu-host"))
    {
        if root.join("openmpi/share/openmpi").is_dir() {
            return Some(root);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(root) = exe.parent().and_then(Path::parent) {
            let root = root.to_path_buf();
            if root.join("openmpi/share/openmpi").is_dir() {
                return Some(root);
            }
        }
    }
    let dev_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(".fullmag/runtimes/fem-gpu-host");
    if dev_root.join("openmpi/share/openmpi").is_dir() {
        return Some(dev_root);
    }
    None
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native", test))]
fn managed_openmpi_defaults_for_root(
    runtime_root: &std::path::Path,
    has_env: impl Fn(&str) -> bool,
) -> Vec<(&'static str, String)> {
    let mut defaults = Vec::new();
    let mut push_if_missing = |key: &'static str, value: String| {
        if !has_env(key) {
            defaults.push((key, value));
        }
    };

    let openmpi_root = runtime_root.join("openmpi");
    if openmpi_root
        .join("share/openmpi/help-mpi-runtime.txt")
        .is_file()
    {
        push_if_missing("OPAL_PREFIX", openmpi_root.to_string_lossy().into_owned());
        push_if_missing(
            "OMPI_MCA_mca_base_component_path",
            openmpi_root
                .join("lib/openmpi3")
                .to_string_lossy()
                .into_owned(),
        );
        push_if_missing(
            "OMPI_MCA_orte_launch_agent",
            openmpi_root
                .join("bin/orted")
                .to_string_lossy()
                .into_owned(),
        );
        push_if_missing("OMPI_MCA_ess", "singleton".to_string());
        push_if_missing("OMPI_MCA_plm", "isolated".to_string());
        push_if_missing("OMPI_MCA_pmix", "isolated".to_string());
        push_if_missing("OMPI_MCA_ras", "simulator".to_string());
        push_if_missing("OMPI_MCA_rmaps", "seq".to_string());
        push_if_missing("OMPI_MCA_routed", "direct".to_string());
        push_if_missing("OMPI_MCA_reachable", "weighted".to_string());
        push_if_missing(
            "OMPI_MCA_mca_base_component_show_load_errors",
            "0".to_string(),
        );
        push_if_missing("OMPI_MCA_btl", "self".to_string());
        push_if_missing("OMPI_MCA_oob", "tcp".to_string());
        if !has_env("OMPI_MCA_oob_tcp_if_include") && !has_env("OMPI_MCA_oob_tcp_if_exclude") {
            push_if_missing("OMPI_MCA_oob_tcp_if_include", "lo".to_string());
        }
    }

    let pmix_root = runtime_root.join("lib/pmix2");
    if pmix_root.join("share/pmix/help-pmix-runtime.txt").is_file() {
        push_if_missing("PMIX_PREFIX", pmix_root.to_string_lossy().into_owned());
        push_if_missing("PMIX_EXEC_PREFIX", pmix_root.to_string_lossy().into_owned());
        push_if_missing(
            "PMIX_DATADIR",
            pmix_root.join("share").to_string_lossy().into_owned(),
        );
        push_if_missing(
            "PMIX_PKGDATADIR",
            pmix_root.join("share/pmix").to_string_lossy().into_owned(),
        );
        push_if_missing(
            "PMIX_LIBDIR",
            pmix_root.join("lib").to_string_lossy().into_owned(),
        );
        push_if_missing(
            "PMIX_MCA_mca_base_component_path",
            pmix_root.join("lib/pmix").to_string_lossy().into_owned(),
        );
        push_if_missing(
            "PMIX_MCA_pcompress_base_silence_warning",
            "1".to_string(),
        );
        if !has_env("PMIX_MCA_ptl_tcp_if_include") && !has_env("PMIX_MCA_ptl_tcp_if_exclude") {
            push_if_missing("PMIX_MCA_ptl_tcp_if_include", "lo".to_string());
        }
    }

    defaults
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn configure_managed_openmpi_environment() {
    static CONFIGURED: std::sync::Once = std::sync::Once::new();
    CONFIGURED.call_once(|| {
        let Some(runtime_root) = managed_fem_runtime_root() else {
            return;
        };
        let defaults = managed_openmpi_defaults_for_root(&runtime_root, |key| {
            std::env::var_os(key).is_some()
        });
        if defaults.is_empty() {
            return;
        }
        let mut c_pairs = Vec::with_capacity(defaults.len());
        for (key, value) in defaults {
            if let (Ok(c_key), Ok(c_value)) =
                (std::ffi::CString::new(key), std::ffi::CString::new(value))
            {
                c_pairs.push((c_key, c_value));
            }
        }
        if c_pairs.is_empty() {
            return;
        }
        let ffi_defaults: Vec<ffi::fullmag_fem_env_default_kv_v1> = c_pairs
            .iter()
            .map(|(k, v)| ffi::fullmag_fem_env_default_kv_v1 {
                key: k.as_ptr(),
                value: v.as_ptr(),
            })
            .collect();
        let config = ffi::fullmag_fem_managed_openmpi_config_v1 {
            abi_version: ffi::FULLMAG_FEM_MANAGED_OPENMPI_CONFIG_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_managed_openmpi_config_v1>() as u32,
            defaults: ffi_defaults.as_ptr(),
            default_count: ffi_defaults.len() as u64,
        };
        let _ = unsafe { ffi::fullmag_fem_configure_managed_openmpi_v1(&config) };
    });
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct NativeCoupledMagnonPolaronRequest<'a> {
    pub mesh: &'a fullmag_ir::MeshIR,
    pub mesh_parts: &'a [fullmag_ir::FemMeshPartIR],
    pub fe_order: u32,
    pub mech: &'a fullmag_ir::FemMechanicalPlanIR,
    pub m0_nodal_soa: &'a [f64],
    pub u0_nodal: &'a [f64],
    pub k_vectors_rad_per_m: &'a [[f64; 3]],
    pub frequencies_hz: &'a [f64],
    pub target_omega_rad_s: f64,
    pub omega_min_rad_s: f64,
    pub omega_max_rad_s: f64,
    pub modal_residual_tol: f64,
    pub requested_mode_count: u32,
    pub waveguide_2p5d_axis_z: bool,
    pub include_damping: bool,
    pub use_gpu: bool,
    pub use_sylvester_inertia: bool,
    pub periodic_axis_mask: u32,
    pub susceptibility: bool,
    pub h_rf_re_a_m: [f64; 3],
    pub h_rf_im_a_m: [f64; 3],
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct NativeDispersiveNepCertificate {
    pub modes: Vec<ffi::fullmag_fem_dispersive_nep_mode_certificate_v1>,
    pub candidates_found: u32,
    pub candidates_rejected: u32,
    pub equilibrium_max_torque_apm: f64,
    pub equilibrium_rms_torque_apm: f64,
    pub equilibrium_rms_relative_torque: f64,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn nep_certificate_header_matches(
    certificate: &ffi::fullmag_fem_dispersive_nep_certificate_v1,
    expected_modes: *mut ffi::fullmag_fem_dispersive_nep_mode_certificate_v1,
    expected_capacity: u64,
) -> bool {
    certificate.abi_version == ffi::FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION
        && certificate.struct_size as usize
            == std::mem::size_of::<ffi::fullmag_fem_dispersive_nep_certificate_v1>()
        && certificate.mode_capacity == expected_capacity
        && certificate.modes == expected_modes
        && certificate.reserved == 0
}

#[cfg(all(test, any(feature = "fem-gpu", feature = "fem-native")))]
mod dispersive_nep_certificate_tests {
    use super::*;

    #[test]
    fn nep_certificate_must_preserve_abi_header_and_output_buffer() {
        let mut modes = [ffi::fullmag_fem_dispersive_nep_mode_certificate_v1::default(); 2];
        let expected_modes = modes.as_mut_ptr();
        let mut certificate = ffi::fullmag_fem_dispersive_nep_certificate_v1 {
            abi_version: ffi::FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_dispersive_nep_certificate_v1>()
                as u32,
            mode_capacity: modes.len() as u64,
            modes: expected_modes,
            modes_written: 0,
            candidates_found: 0,
            candidates_rejected: 0,
            reserved: 0,
            equilibrium_max_torque_apm: 0.0,
            equilibrium_rms_torque_apm: 0.0,
            equilibrium_rms_relative_torque: 0.0,
        };
        assert!(nep_certificate_header_matches(
            &certificate,
            expected_modes,
            modes.len() as u64,
        ));

        certificate.abi_version += 1;
        assert!(!nep_certificate_header_matches(
            &certificate,
            expected_modes,
            modes.len() as u64,
        ));
        certificate.abi_version = ffi::FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION;

        certificate.mode_capacity -= 1;
        assert!(!nep_certificate_header_matches(
            &certificate,
            expected_modes,
            modes.len() as u64,
        ));
        certificate.mode_capacity = modes.len() as u64;

        certificate.reserved = 1;
        assert!(!nep_certificate_header_matches(
            &certificate,
            expected_modes,
            modes.len() as u64,
        ));
        certificate.reserved = 0;

        let mut other_modes = [ffi::fullmag_fem_dispersive_nep_mode_certificate_v1::default(); 2];
        certificate.modes = other_modes.as_mut_ptr();
        assert!(!nep_certificate_header_matches(
            &certificate,
            expected_modes,
            modes.len() as u64,
        ));
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct NativeCoupledMagnonPolaronResponse {
    pub omega_re_rad_s: Vec<f64>,
    pub omega_im_rad_s: Vec<f64>,
    pub hybridization_chi_ph: Vec<f64>,
    pub max_block_residual: Vec<f64>,
    pub susceptibility: Vec<[f64; 22]>,
    pub absorbed_power_w: Vec<f64>,
    pub disp_amplitude_m: Vec<f64>,
    pub mean_delta_u_re_im: Vec<f64>,
    pub modes_q_u_re_im: Vec<f64>,
    pub phi_e_complex: Option<Vec<f64>>,
    pub strain_complex: Option<Vec<f64>>,
    pub stress_complex: Option<Vec<f64>>,
    pub branch_ids: Vec<u32>,
    pub tracking_omega_ref_rad_s: f64,
    pub stride_doubles: usize,
    pub mode_count_found: u32,
    pub measured_cudss_pivots: Option<u32>,
    pub cudss_pivot_status: &'static str,
    pub dispersive_nep: Option<NativeDispersiveNepCertificate>,
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn resolve_fem_thermal_seed_with<F>(
    temperature: Option<f64>,
    seed_config: Option<&fullmag_ir::ThermalSeedConfig>,
    mut entropy: F,
) -> Option<u64>
where
    F: FnMut() -> u64,
{
    if temperature.unwrap_or(0.0) <= 0.0 {
        return None;
    }
    if let Some(seed) = seed_config.and_then(|c| c.resolved_seed()).filter(|&s| s != 0) {
        return Some(seed);
    }
    let mut x = entropy().wrapping_add(0x9e37_79b9_7f4a_7c15_u64);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9_u64);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb_u64);
    x ^= x >> 31;
    Some(if x == 0 {
        0x9e37_79b9_7f4a_7c15_u64
    } else {
        x
    })
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn resolve_fem_thermal_seed(
    temperature: Option<f64>,
    seed_config: Option<&fullmag_ir::ThermalSeedConfig>,
) -> Option<u64> {
    resolve_fem_thermal_seed_with(temperature, seed_config, || {
        let u = uuid::Uuid::new_v4().as_u128();
        (u as u64) ^ ((u >> 64) as u64)
    })
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemBackend {
    pub(crate) fn install_stage_oersted_provider(
        &mut self,
        mut provider: Box<StageOerstedProvider>,
    ) -> Result<(), RunError> {
        let callback = provider.callback();
        let status = unsafe {
            ffi::fullmag_fem_backend_set_stage_oersted_callback_v1(self.handle, &callback)
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("installing native FEM stage Oersted callback failed"));
        }
        self.stage_oersted_provider = Some(provider);
        Ok(())
    }

    pub(crate) fn set_oersted_scaled_field(
        &mut self,
        basis_h_xyz: &[f64],
        envelope: Option<&fullmag_ir::TimeEnvelopeIR>,
    ) -> Result<(), RunError> {
        let mut points: Vec<ffi::fullmag_fem_time_point> = Vec::new();
        let mut desc = ffi::fullmag_fem_sot_envelope_desc {
            abi_version: ffi::FULLMAG_FEM_SOT_ENVELOPE_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_sot_envelope_desc>() as u32,
            kind: ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_CONSTANT as u32,
            time_origin: ffi::fullmag_fem_time_origin::FULLMAG_FEM_TIME_ABSOLUTE as u32,
            amplitude: 1.0,
            frequency_hz: 0.0,
            phase_rad: 0.0,
            offset: 0.0,
            t_on_s: 0.0,
            t_off_s: 0.0,
            center_s: 0.0,
            bandwidth_hz: 0.0,
            points: std::ptr::null(),
            point_count: 0,
        };
        if let Some(env) = envelope {
            match env {
                fullmag_ir::TimeEnvelopeIR::Constant { value } => {
                    desc.amplitude = *value;
                }
                fullmag_ir::TimeEnvelopeIR::Sinusoidal {
                    amplitude,
                    frequency_hz,
                    phase_rad,
                    offset,
                } => {
                    desc.kind =
                        ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINUSOIDAL as u32;
                    desc.amplitude = *amplitude;
                    desc.frequency_hz = *frequency_hz;
                    desc.phase_rad = *phase_rad;
                    desc.offset = *offset;
                }
                fullmag_ir::TimeEnvelopeIR::Pulse {
                    amplitude,
                    t_on_s,
                    t_off_s,
                } => {
                    desc.kind =
                        ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PULSE as u32;
                    desc.amplitude = *amplitude;
                    desc.t_on_s = *t_on_s;
                    desc.t_off_s = *t_off_s;
                }
                fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points: source } => {
                    desc.kind =
                        ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_PIECEWISE_LINEAR
                            as u32;
                    points = source
                        .iter()
                        .map(|pt| ffi::fullmag_fem_time_point {
                            time_s: pt.time_s,
                            value: pt.value,
                        })
                        .collect();
                    desc.points = optional_slice_ptr(&points);
                    desc.point_count = points.len() as u64;
                }
                fullmag_ir::TimeEnvelopeIR::Sinc {
                    amplitude,
                    center_s,
                    bandwidth_hz,
                    offset,
                } => {
                    desc.kind =
                        ffi::fullmag_fem_time_dependence_kind::FULLMAG_FEM_TIME_SINC_PULSE as u32;
                    desc.amplitude = *amplitude;
                    desc.center_s = *center_s;
                    desc.bandwidth_hz = *bandwidth_hz;
                    desc.offset = *offset;
                }
                fullmag_ir::TimeEnvelopeIR::Tabulated { artifact_ref, .. } => {
                    return Err(RunError {
                        message: format!(
                            "GPU scaled Oersted tabulated envelope '{artifact_ref}' is not yet supported"
                        ),
                    });
                }
            }
        }
        let status = unsafe {
            ffi::fullmag_fem_backend_set_oersted_scaled_field_v1(
                self.handle,
                basis_h_xyz.as_ptr(),
                basis_h_xyz.len() as u64,
                &desc,
            )
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("configuring native FEM GPU scaled Oersted field failed"));
        }
        Ok(())
    }

    pub(crate) fn install_stage_transport_provider(
        &mut self,
        mut provider: Box<StageTransportProvider>,
    ) -> Result<(), RunError> {
        let callback = provider.callback();
        let status = unsafe {
            ffi::fullmag_fem_backend_set_stage_transport_callback_v1(self.handle, &callback)
        };
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("installing native FEM stage transport callback failed"));
        }
        self.stage_transport_provider = Some(provider);
        Ok(())
    }

    pub(crate) fn stage_oersted_telemetry(&self) -> Option<serde_json::Value> {
        self.stage_oersted_provider
            .as_ref()
            .map(|provider| provider.telemetry())
    }

    pub(crate) fn stage_transport_telemetry(&self) -> Option<serde_json::Value> {
        self.stage_transport_provider
            .as_ref()
            .map(|provider| provider.telemetry())
    }

    pub(crate) fn resolved_thermal_seed(&self) -> Option<u64> {
        self.resolved_thermal_seed
    }

    pub fn current_time(&self) -> Result<f64, RunError> {
        let mut time_seconds = 0.0_f64;
        let rc = unsafe {
            ffi::fullmag_fem_backend_current_time(
                self.handle as *const ffi::fullmag_fem_backend,
                &mut time_seconds,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("reading native FEM current_time failed"));
        }
        Ok(time_seconds)
    }

    pub(crate) fn begin_stage(&mut self, stage_start_time_s: f64) -> Result<(), RunError> {
        self.begin_stage_with_waveform_origin(stage_start_time_s, stage_start_time_s)
    }

    pub(crate) fn begin_stage_with_waveform_origin(
        &mut self,
        segment_start_time_s: f64,
        waveform_origin_time_s: f64,
    ) -> Result<(), RunError> {
        if !segment_start_time_s.is_finite()
            || segment_start_time_s < 0.0
            || !waveform_origin_time_s.is_finite()
            || waveform_origin_time_s < 0.0
            || waveform_origin_time_s > segment_start_time_s
        {
            return Err(RunError {
                message: "native FEM waveform origin must be finite, non-negative, and no later than the segment start".to_string(),
            });
        }
        let rc = unsafe {
            ffi::fullmag_fem_backend_begin_stage_v2(
                self.handle,
                segment_start_time_s,
                waveform_origin_time_s,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("beginning native FEM stage failed"));
        }
        Ok(())
    }

    unsafe extern "C" fn poll_atomic_interrupt_flag(user_data: *mut c_void) -> i32 {
        let flag = user_data.cast::<AtomicBool>();
        if flag.is_null() {
            return 0;
        }
        if unsafe { (*flag).load(Ordering::Relaxed) } {
            1
        } else {
            0
        }
    }

    pub fn create(plan: &fullmag_ir::FemPlanIR) -> Result<Self, RunError> {
        Self::create_with_initial_effective_field(plan, true)
    }

    pub(crate) fn create_for_coupled_spectral(
        plan: &fullmag_ir::FemPlanIR,
    ) -> Result<Self, RunError> {
        #[cfg(feature = "fem-gpu")]
        {
            Self::create_backend_with_options(plan, false, false, false, None)
        }
        #[cfg(not(feature = "fem-gpu"))]
        {
            if native_fem_plan_requests_gpu_mfem_device(plan) {
                return Err(RunError {
                    message: "native FEM CPU execution cannot satisfy an explicit GPU device request; select the fem-gpu feature and GPU engine"
                        .to_string(),
                });
            }
            let mut cpu_plan = plan.clone();
            cpu_plan.mfem_device_string = Some("cpu".to_string());
            Self::create_backend_with_options(&cpu_plan, false, false, false, None)
        }
    }

    pub(crate) fn create_with_initial_effective_field(
        plan: &fullmag_ir::FemPlanIR,
        eager_initial_effective_field: bool,
    ) -> Result<Self, RunError> {
        #[cfg(feature = "fem-gpu")]
        {
            Self::create_backend_with_initial_effective_field(plan, eager_initial_effective_field)
        }
        #[cfg(not(feature = "fem-gpu"))]
        {
            Self::create_cpu_with_initial_effective_field(plan, eager_initial_effective_field)
        }
    }

    pub(crate) fn create_persistent_hysteresis_with_initial_effective_field(
        plan: &fullmag_ir::FemPlanIR,
        eager_initial_effective_field: bool,
    ) -> Result<Self, RunError> {
        #[cfg(feature = "fem-gpu")]
        {
            Self::create_backend_with_options(plan, eager_initial_effective_field, true, true, None)
        }
        #[cfg(not(feature = "fem-gpu"))]
        {
            Self::create_cpu_with_initial_effective_field(plan, eager_initial_effective_field)
        }
    }

    pub(crate) fn create_cpu_with_initial_effective_field(
        plan: &fullmag_ir::FemPlanIR,
        eager_initial_effective_field: bool,
    ) -> Result<Self, RunError> {
        if native_fem_plan_requests_gpu_mfem_device(plan) {
            return Err(RunError {
                message: "native FEM CPU execution cannot satisfy an explicit GPU device request; select the fem-gpu feature and GPU engine"
                    .to_string(),
            });
        }

        let mut cpu_plan = plan.clone();
        cpu_plan.mfem_device_string = Some("cpu".to_string());
        Self::create_backend_with_initial_effective_field(&cpu_plan, eager_initial_effective_field)
    }

    fn create_backend_with_initial_effective_field(
        plan: &fullmag_ir::FemPlanIR,
        eager_initial_effective_field: bool,
    ) -> Result<Self, RunError> {
        Self::create_backend_with_options(plan, eager_initial_effective_field, true, false, None)
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn create_for_dg0_response(
        plan: &fullmag_ir::FemPlanIR,
        active: &[usize],
        observable_ms: &[f64],
    ) -> Result<Self, RunError> {
        Self::create_backend_with_options(plan, false, true, false, Some((active, observable_ms)))
    }

    fn create_backend_with_options(
        plan: &fullmag_ir::FemPlanIR,
        eager_initial_effective_field: bool,
        configure_time_domain_mechanics: bool,
        allow_dormant_gpu_bb_preconditioner: bool,
        dg0_rf_observables: Option<(&[usize], &[f64])>,
    ) -> Result<Self, RunError> {
        let mapped_dg0 = plan.mesh.quadratic_geometry.is_some()
            && (plan.ms_element_field.is_some() || plan.a_element_field.is_some());
        if (mapped_dg0 && plan.relaxation.is_none()) != dg0_rf_observables.is_some() {
            return Err(RunError {
                message: "Mapped DG0 requires either PG-BB relaxation or direct RF observation weights. fallback=none".into(),
            });
        }
        if mapped_dg0 {
            fullmag_ir::FemFrequencyResponseDg0IR::from_mapped_fem_plan(plan)
                .map_err(|message| RunError { message })?;
        }
        // The RF tangent provider has no time-domain relaxation controls.
        // Validate common constraints before deriving markers or a native device.
        if plan.mesh.quadratic_geometry.is_some()
            && (!configure_time_domain_mechanics || allow_dormant_gpu_bb_preconditioner
                || plan.mfem_device_string.as_deref() != Some("cpu")
                || plan.gpu_device_index.is_some() || plan.gpu_bb_preconditioner.is_some()
                || plan.use_consistent_mass == Some(true)
                || plan.domain_mesh_mode != fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir
                || !plan.enable_exchange || !plan.enable_demag || plan.external_field.is_none()
                || !plan.demag_realization.is_some_and(|d| d.is_poisson())
                || plan.exchange_bc != fullmag_ir::ExchangeBoundaryCondition::Neumann
                || plan.mechanics.is_some() || plan.magnetoelastic.is_some()
                || plan.mtj_interfaces.is_some() || !plan.current_modules.is_empty()
                || !plan.spin_transport_plans.is_empty() || !plan.charge_transport_plans.is_empty()
                || !plan.mask_field_term_bases.is_empty() || !plan.solved_antenna_drive_bases.is_empty()
                || !plan.field_drives.is_empty() || !plan.antenna_zeeman_masks.is_empty()
                || !plan.mesh.element_markers.contains(&0)
                || plan.relaxation.as_ref().is_some_and(|control|
                    control.algorithm != fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb))
        {
            return Err(RunError {
                message: "Mapped magnetic FEM requires CPU PG-BB or driven response with uniform field, exchange and shared-domain Poisson. fallback=none".into(),
            });
        }
        if plan.temperature.is_some_and(|t| t > 0.0)
            && plan.thermal_seed_config.as_ref().is_some_and(|config| config.has_invalid_fixed_seed())
        {
            return Err(RunError { message: "fixed thermal seed must be positive".into() });
        }
        let allow_native_mechanics = (native_fem_plan_requests_gpu_mfem_device(plan)
            || plan.mfem_device_string.as_deref() == Some("cpu"))
            && plan.precision == fullmag_ir::ExecutionPrecision::Double;
        if !allow_native_mechanics {
            crate::validate_fem_plan_mechanics_execution_support(plan)?;
        }
        if plan.gpu_bb_preconditioner.is_some()
            && (!native_fem_plan_requests_gpu_mfem_device(plan)
                || !plan.relaxation.as_ref().is_some_and(|control| {
                    control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                        || (allow_dormant_gpu_bb_preconditioner
                            && control.algorithm
                                == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped)
                }))
        {
            return Err(RunError {
                message: "gpu_bb_preconditioner requires GPU projected_gradient_bb execution"
                    .to_string(),
            });
        }
        // The planner refuses an explicit GPU. This covers `auto` that resolves to the GPU.
        refuse_gpu_demag_interval(native_fem_plan_requests_gpu_mfem_device(plan), plan)?;
        let gpu_demag_mode = native_fem_gpu_demag_mode(plan);
        if plan.demag_solver_policy.as_ref().is_some_and(|policy| {
            policy.gpu_strategy.trim().eq_ignore_ascii_case("cudss_fp32")
        }) && (!configure_time_domain_mechanics
            || !plan.demag_realization.is_some_and(|model| model.is_poisson())
            || gpu_demag_mode
                != ffi::fullmag_fem_gpu_demag_mode::FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON as i32)
        {
            return Err(RunError {
                message: "gpu_strategy='cudss_fp32' requires device-resident GPU Poisson demag for time evolution or relaxation. No fallback is allowed.".to_string(),
            });
        }
        let backend_create_started = std::time::Instant::now();
        let has_mtj_interfaces = mtj_interfaces::plan_has_mtj_interfaces(plan);
        let is_gpu_device = native_fem_plan_requests_gpu_mfem_device(plan);
        // Resolve ownership before runtime marker normalization can merge
        // authored domain markers into magnetic/nonmagnetic attributes.
        let object_element_indices = mtj_interfaces::effective_ms_element_field(plan)
            .map(|_| object_average::object_element_indices(plan))
            .transpose()?;
        configure_managed_openmpi_environment();
        let inferred_element_markers = normalized_native_runtime_element_markers(plan)?;
        let runtime_plan;
        let plan = if let Some(element_markers) = inferred_element_markers {
            runtime_plan = {
                let mut runtime_plan = plan.clone();
                runtime_plan.mesh.element_markers = element_markers;
                runtime_plan
            };
            &runtime_plan
        } else {
            plan
        };
        fullmag_ir::validate_mesh_for_execution(&plan.mesh).map_err(|errors| RunError {
            message: format!(
                "native FEM mesh validation failed before ABI packaging: {}",
                errors.join("; ")
            ),
        })?;
        if matches!(
            plan.domain_mesh_mode,
            fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh
        ) && plan.demag_realization.is_some_and(|r| r.is_poisson())
        {
            return Err(RunError {
                message:
                    "native FEM air-box demag requires domain_mesh_mode='shared_domain_mesh_with_air'"
                        .to_string(),
            });
        }
        if plan.precision == fullmag_ir::ExecutionPrecision::Single {
            return Err(RunError {
                message: single_precision_rejection(plan).to_string(),
            });
        }
        let p2_space = if plan.is_p2_magnetization() {
            if is_gpu_device || plan.gpu_device_index.is_some_and(|index| index >= 0)
                || plan.use_consistent_mass == Some(true) || plan.material.ms_field.is_some()
                || plan.material.a_field.is_some() || plan.material.alpha_field.is_some()
                || (!mapped_dg0 && (plan.ms_element_field.is_some() || plan.a_element_field.is_some()))
                || plan.frozen_spins.is_some() || plan.mtj_interfaces.is_some()
                || !non_magnetic_solid_markers_and_objects(plan).0.is_empty()
            {
                return Err(RunError {
                    message: "P2 magnetization requires CPU, scalar or mapped DG0 coefficients, lumped mass and no constraints".into(),
                });
            }
            Some(p2_magnetization_space(&plan.mesh)?)
        } else {
            None
        };
        let saturation_magnetisation_by_node = if let Some((indices, effective_ms)) = dg0_rf_observables {
            // RF preview reductions may use W/V. The native source and
            // recovery take Ms_K directly via the existing descriptor below.
            let mut active = vec![false; plan.mesh.nodes.len()];
            let support = if let Some(space) = &p2_space {
                &space.active
            } else {
                for (tet, marker) in plan.mesh.require_tet4_elements()
                    .map_err(|message| RunError { message })?.iter().zip(&plan.mesh.element_markers)
                {
                    if *marker != 0 {
                        for &v in tet { active[v as usize] = true; }
                    }
                }
                &active
            };
            if indices.len() != effective_ms.len()
                || !support.iter().enumerate().filter_map(|(i, &enabled)| enabled.then_some(i))
                    .eq(indices.iter().copied())
                || effective_ms.iter().any(|&v| !v.is_finite() || v <= 0.)
            {
                return Err(RunError { message: "DG0 RF observation support mismatch".into() });
            }
            let mut values = vec![0.; support.len()];
            for (&i, &value) in indices.iter().zip(effective_ms) { values[i] = value; }
            values
        } else if mapped_dg0 {
            // Fill W/V only from the actual mapped magnetic controls after creation.
            Vec::new()
        } else {
            let mut values = resolved_saturation_magnetisation_by_node(plan)?;
            if let Some(space) = &p2_space {
                values.resize(space.active.len(), plan.material.saturation_magnetisation);
            }
            values
        };
        let dg0_energy_projection = if plan.enable_exchange
            && plan.use_consistent_mass == Some(true)
            && plan
                .mesh
                .cells
                .types
                .iter()
                .all(|cell_type| *cell_type == fullmag_ir::FemCellTypeIR::Tet4)
        {
            mtj_interfaces::effective_ms_element_field(plan)
                .map(|values| -> Result<_, RunError> {
                    let elements =
                        plan.mesh
                            .require_tet4_elements()
                            .map_err(|error| RunError {
                                message: format!(
                                    "DG0 consistent-mass projection is tet4-only: {error}"
                                ),
                            })?;
                    Ok(Arc::new(Dg0EnergyProjection {
                        curved_mass: curved_p1_cell_weights::<10>(&plan.mesh)?,
                        nodes: plan.mesh.nodes.clone().into(),
                        elements: elements.into(),
                        magnetic_elements: plan
                            .mesh
                            .element_markers
                            .iter()
                            .map(|marker| *marker != 0)
                            .collect::<Vec<_>>()
                            .into(),
                        saturation_magnetisation_by_element: values.to_vec().into(),
                    }))
                })
                .transpose()?
        } else {
            None
        };
        let cubic_energy_density = resolved_cubic_energy_density(plan)?;
        let iec_density_projection = crate::fem::iec_density::IecDensityProjection::from_plan(
            plan, &non_magnetic_solid_markers_and_objects(plan).0,
        )?.map(Arc::new);
        let mut packed_mesh = PackedNativeMesh::new(&plan.mesh);
        if plan
            .mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
            .is_some()
        {
            packed_mesh.normalize_v3_one_owner_material_interfaces(&plan.mesh);
        }
        let expanded;
        let initial = if let Some(space) = &p2_space {
            if plan.initial_magnetization.len() == space.vertex_count && plan.relaxation.is_some() {
                expanded = space.expand_initial(&plan.initial_magnetization)?;
                &expanded
            } else {
                space.validate_state(&plan.initial_magnetization)?;
                &plan.initial_magnetization
            }
        } else {
            &plan.initial_magnetization
        };
        let m_flat: Vec<f64> = initial
            .iter()
            .flat_map(|v| v.iter().copied())
            .collect();
        check_native_fem_time_programs(plan)?;
        let (
            regional_field_drive_descs,
            _regional_marker_storage,
            _regional_point_storage,
            _regional_geometry_node_storage,
            _regional_geometry_desc_storage,
            _regional_preprojected_basis_storage,
            _regional_time_program_storage,
        ) = pack_native_regional_field_drives(plan)?;
        let (sot_envelope, _sot_envelope_points) = pack_native_sot_envelope(plan)?;

        let mesh = packed_mesh.descriptor(&plan.mesh);
        let mixed_body_certificate = pack_native_mixed_body_certificate(plan)?;

        let material = ffi::fullmag_fem_material_desc {
            saturation_magnetisation: plan.material.saturation_magnetisation,
            exchange_stiffness: plan.material.exchange_stiffness,
            damping: plan.material.damping,
            gyromagnetic_ratio: plan.gyromagnetic_ratio,
        };
        let anisotropy_axis_x_field: Vec<f64> = plan
            .anisotropy_axis_field
            .as_ref()
            .map(|axes| axes.iter().map(|axis| axis[0]).collect())
            .unwrap_or_default();
        let anisotropy_axis_y_field: Vec<f64> = plan
            .anisotropy_axis_field
            .as_ref()
            .map(|axes| axes.iter().map(|axis| axis[1]).collect())
            .unwrap_or_default();
        let anisotropy_axis_z_field: Vec<f64> = plan
            .anisotropy_axis_field
            .as_ref()
            .map(|axes| axes.iter().map(|axis| axis[2]).collect())
            .unwrap_or_default();
        let resolved_demag_realization = if plan.enable_demag {
            plan.demag_realization.ok_or_else(|| RunError {
                message: "native FEM backend requires a resolved Poisson demag realization when demag is enabled".to_string(),
            })?
        } else {
            fullmag_ir::ResolvedFemDemagIR::PoissonRobin
        };

        let precision = match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => {
                ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_SINGLE
            }
            fullmag_ir::ExecutionPrecision::Double => {
                ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE
            }
        };
        let stt_contract = plan.spin_torque_contract.as_ref().filter(|contract| {
            contract.formula_version.starts_with("slonczewski.")
                || contract.formula_version.starts_with("zhang_li.")
        });
        let sot_contract = plan
            .spin_torque_contract
            .as_ref()
            .filter(|contract| contract.formula_version == "prescribed_sot.fullmag.v1");
        let stt_active_node_mask = stt_contract
            .and_then(|contract| contract.active_node_mask.as_ref())
            .map(|mask| {
                mask.iter()
                    .map(|selected| u8::from(*selected))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let stt_active_element_mask = stt_contract
            .and_then(|contract| contract.active_element_mask.as_ref())
            .map(|mask| {
                mask.iter()
                    .map(|selected| u8::from(*selected))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let stt_formula_version = match stt_contract
            .map(|contract| contract.formula_version.as_str())
        {
            None | Some("slonczewski.legacy_fullmag.v0") | Some("zhang_li.legacy_fullmag.v0") => 0,
            Some("slonczewski.fullmag.v2") => 3,
            Some("zhang_li.fullmag.v1") => 2,
            Some("zhang_li.fullmag.v2") => 4,
            Some(_) => u32::MAX,
        };
        let stt_realization_version =
            match stt_contract.and_then(|contract| contract.realization_version.as_deref()) {
                None => 0,
                Some("slonczewski_thin_layer_homogenized.v1") => 1,
                Some("slonczewski_interface_flux.v1") => 2,
                Some(_) => u32::MAX,
            };
        let stt_operator_version =
            match stt_contract.and_then(|contract| contract.operator_version.as_deref()) {
                None => 0,
                Some("zl_central_reference_v1") => 1,
                Some(_) => u32::MAX,
            };
        let sot_active_node_mask = sot_contract
            .and_then(|contract| contract.active_node_mask.as_ref())
            .map(|mask| {
                mask.iter()
                    .map(|selected| u8::from(*selected))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let sot_envelope_value = sot_contract
            .and_then(|contract| contract.sot_envelope.as_ref())
            .and_then(|envelope| match envelope {
                fullmag_ir::TimeEnvelopeIR::Constant { value } => Some(*value),
                _ => None,
            })
            .unwrap_or(1.0);
        let frozen_mask = plan.frozen_spins.as_ref().map(|frozen| {
            frozen
                .frozen_mask
                .iter()
                .map(|selected| u8::from(*selected))
                .collect::<Vec<_>>()
        });

        let resolved_thermal_seed =
            resolve_fem_thermal_seed(plan.temperature, plan.thermal_seed_config.as_ref());

        let mut plan_desc = ffi::fullmag_fem_plan_desc {
            mesh,
            material,
            fe_order: plan.fe_order,
            hmax: plan.hmax,
            precision,
            // The native descriptor remains layout-compatible across algorithm
            // families; direct minimizers ignore this ABI-only slot.
            integrator: match plan
                .integrator
                .unwrap_or(fullmag_ir::IntegratorChoice::Heun)
            {
                fullmag_ir::IntegratorChoice::Heun => {
                    ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_HEUN
                }
                fullmag_ir::IntegratorChoice::Rk4 => {
                    ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK4
                }
                fullmag_ir::IntegratorChoice::Rk23 => {
                    ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK23_BS
                }
                fullmag_ir::IntegratorChoice::Rk45 => {
                    ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK45_DP54
                }
                other => {
                    return Err(RunError {
                        message: format!(
                            "native FEM backend does not support integrator {:?}; \
                             supported integrators: Heun, Rk4, Rk23, Rk45",
                            other
                        ),
                    });
                }
            },
            enable_exchange: if plan.enable_exchange { 1 } else { 0 },
            enable_demag: if plan.enable_demag { 1 } else { 0 },
            has_external_field: if plan.external_field.is_some() { 1 } else { 0 },
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),
            demag_solver: {
                let policy = resolved_native_fem_demag_solver_policy(plan);
                let solver = match policy.solver.as_str() {
                    "CG" => ffi::fullmag_fem_linear_solver::FULLMAG_FEM_LINEAR_SOLVER_CG,
                    "GMRES" => ffi::fullmag_fem_linear_solver::FULLMAG_FEM_LINEAR_SOLVER_GMRES,
                    other => {
                        return Err(RunError {
                            message: format!(
                                "native FEM: unsupported demag linear solver '{}'; \
                                 supported: CG, GMRES",
                                other
                            ),
                        });
                    }
                };
                let preconditioner = match policy.preconditioner.as_str() {
                    "AMG" => ffi::fullmag_fem_preconditioner::FULLMAG_FEM_PRECONDITIONER_AMG,
                    "JACOBI" => ffi::fullmag_fem_preconditioner::FULLMAG_FEM_PRECONDITIONER_JACOBI,
                    "NONE" => ffi::fullmag_fem_preconditioner::FULLMAG_FEM_PRECONDITIONER_NONE,
                    other => {
                        return Err(RunError {
                            message: format!(
                                "native FEM: unsupported demag preconditioner '{}'; \
                                 supported: AMG, JACOBI, NONE",
                                other
                            ),
                        });
                    }
                };
                ffi::fullmag_fem_solver_config {
                    solver,
                    preconditioner,
                    relative_tolerance: policy.rtol,
                    has_absolute_tolerance: if policy.atol.is_some() { 1 } else { 0 },
                    absolute_tolerance: policy.atol.unwrap_or(0.0),
                    max_iterations: policy.max_iterations,
                    print_level: policy.print_level,
                }
            },
            air_box_factor: plan.air_box_config.as_ref().map_or(0.0, |c| c.factor),
            demag_realization: match resolved_demag_realization {
                fullmag_ir::ResolvedFemDemagIR::PoissonDirichlet => {
                    ffi::fullmag_fem_demag_realization::FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET
                }
                fullmag_ir::ResolvedFemDemagIR::PoissonRobin => {
                    ffi::fullmag_fem_demag_realization::FULLMAG_FEM_DEMAG_AIRBOX_ROBIN
                }
                fullmag_ir::ResolvedFemDemagIR::FredkinKoehler => {
                    ffi::fullmag_fem_demag_realization::FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER
                }
                fullmag_ir::ResolvedFemDemagIR::Bem | fullmag_ir::ResolvedFemDemagIR::Fmm => {
                    return Err(RunError {
                        message: format!(
                            "native FEM runner: demag model '{}' is not yet implemented in the backend",
                            resolved_demag_realization.model_name(),
                        ),
                    });
                }
            },
            poisson_boundary_marker: plan
                .air_box_config
                .as_ref()
                // Compatibility prefix only: create_v5 uses the full u32 selector below.
                .and_then(|c| i32::try_from(c.boundary_marker).ok())
                .unwrap_or(FALLBACK_POISSON_BOUNDARY_MARKER),
            robin_beta_mode: plan.air_box_config.as_ref().map_or(0, |c| {
                match c.bc_kind.as_deref() {
                    Some("robin") => match c.robin_beta_mode.as_deref() {
                        Some("legacy") => 1,
                        Some("dipole") | None => 2,
                        Some("user") => 3,
                        Some("local_dipole") => 4,
                        _ => 2,
                    },
                    _ => 0,
                }
            }),
            robin_beta_factor: plan
                .air_box_config
                .as_ref()
                .and_then(|c| c.robin_beta_factor)
                .unwrap_or(FALLBACK_ROBIN_BETA_FACTOR),
            initial_magnetization_xyz: if m_flat.is_empty() {
                std::ptr::null()
            } else {
                m_flat.as_ptr()
            },
            initial_magnetization_len: m_flat.len() as u64,
            dt_seconds: resolve_native_fem_plan_dt_seconds(plan)?,
            adaptive_config: std::ptr::null(),
            field_refresh: ffi::fullmag_fem_field_refresh_policy {
                has_demag_interval_s: if plan
                    .field_refresh
                    .as_ref()
                    .and_then(|policy| policy.demag_interval_s)
                    .is_some()
                {
                    1
                } else {
                    0
                },
                demag_interval_s: plan
                    .field_refresh
                    .as_ref()
                    .and_then(|policy| policy.demag_interval_s)
                    .unwrap_or(0.0),
            },
            relax_stop: native_fem_relax_stop_from_plan(plan),
            // F-05 fix: enable uniaxial anisotropy when ANY of the relevant
            // parameters are set (Ku, Ku2, Ku_field, Ku2_field).
            has_uniaxial_anisotropy: if plan.material.uniaxial_anisotropy.is_some()
                || plan.material.uniaxial_anisotropy_k2.is_some()
                || plan.material.ku_field.is_some()
                || plan.material.ku2_field.is_some()
            {
                1
            } else {
                0
            },
            uniaxial_anisotropy_constant: plan.material.uniaxial_anisotropy.unwrap_or(0.0),
            uniaxial_anisotropy_k2: plan.material.uniaxial_anisotropy_k2.unwrap_or(0.0),
            anisotropy_axis: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
            // F-05 fix: enable interfacial DMI when D or dind_field is present.
            has_interfacial_dmi: if plan.interfacial_dmi.is_some() || plan.dind_field.is_some() {
                1
            } else {
                0
            },
            dmi_constant: plan.interfacial_dmi.unwrap_or(0.0),
            dmi_interface_normal: plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]),
            // F-05 fix: enable bulk DMI when D or dbulk_field is present.
            has_bulk_dmi: if plan.bulk_dmi.is_some() || plan.dbulk_field.is_some() {
                1
            } else {
                0
            },
            bulk_dmi_constant: plan.bulk_dmi.unwrap_or(0.0),
            // F-05 fix: enable cubic anisotropy when ANY of Kc1/Kc2/Kc3
            // or their per-node fields are present.
            has_cubic_anisotropy: if plan.material.cubic_anisotropy_kc1.is_some()
                || plan.material.cubic_anisotropy_kc2.is_some()
                || plan.material.cubic_anisotropy_kc3.is_some()
                || plan.material.kc1_field.is_some()
                || plan.material.kc2_field.is_some()
                || plan.material.kc3_field.is_some()
            {
                1
            } else {
                0
            },
            cubic_kc1: plan.material.cubic_anisotropy_kc1.unwrap_or(0.0),
            cubic_kc2: plan.material.cubic_anisotropy_kc2.unwrap_or(0.0),
            cubic_kc3: plan.material.cubic_anisotropy_kc3.unwrap_or(0.0),
            cubic_axis1: plan
                .material
                .cubic_anisotropy_axis1
                .unwrap_or([1.0, 0.0, 0.0]),
            cubic_axis2: plan
                .material
                .cubic_anisotropy_axis2
                .unwrap_or([0.0, 1.0, 0.0]),
            // Per-node spatially varying fields
            ms_field: plan
                .material
                .ms_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            ms_field_len: plan
                .material
                .ms_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            a_field: plan
                .material
                .a_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            a_field_len: plan.material.a_field.as_ref().map_or(0, |v| v.len() as u64),
            alpha_field: plan
                .material
                .alpha_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            alpha_field_len: plan
                .material
                .alpha_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            ku_field: plan
                .material
                .ku_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            ku_field_len: plan
                .material
                .ku_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            ku2_field: plan
                .material
                .ku2_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            ku2_field_len: plan
                .material
                .ku2_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            anisotropy_axis_x_field: optional_slice_ptr(&anisotropy_axis_x_field),
            anisotropy_axis_x_field_len: anisotropy_axis_x_field.len() as u64,
            anisotropy_axis_y_field: optional_slice_ptr(&anisotropy_axis_y_field),
            anisotropy_axis_y_field_len: anisotropy_axis_y_field.len() as u64,
            anisotropy_axis_z_field: optional_slice_ptr(&anisotropy_axis_z_field),
            anisotropy_axis_z_field_len: anisotropy_axis_z_field.len() as u64,
            dind_field: plan
                .dind_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            dind_field_len: plan.dind_field.as_ref().map_or(0, |v| v.len() as u64),
            dbulk_field: plan
                .dbulk_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            dbulk_field_len: plan.dbulk_field.as_ref().map_or(0, |v| v.len() as u64),
            kc1_field: plan
                .material
                .kc1_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            kc1_field_len: plan
                .material
                .kc1_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            kc2_field: plan
                .material
                .kc2_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            kc2_field_len: plan
                .material
                .kc2_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            kc3_field: plan
                .material
                .kc3_field
                .as_deref()
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            kc3_field_len: plan
                .material
                .kc3_field
                .as_ref()
                .map_or(0, |v| v.len() as u64),
            ms_element_field: mtj_interfaces::effective_ms_element_field(plan)
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            ms_element_field_len: mtj_interfaces::effective_ms_element_field(plan)
                .map_or(0, |v| v.len() as u64),
            a_element_field: mtj_interfaces::effective_a_element_field(plan)
                .map_or(std::ptr::null(), |s| s.as_ptr()),
            a_element_field_len: mtj_interfaces::effective_a_element_field(plan)
                .map_or(0, |v| v.len() as u64),
            has_zhang_li_stt: if has_zhang_li_stt(plan) { 1 } else { 0 },
            has_slonczewski_stt: if has_slonczewski_stt(plan) { 1 } else { 0 },
            stt_current_density_am2: plan.current_density.unwrap_or([0.0, 0.0, 0.0]),
            stt_degree: plan.stt_degree.unwrap_or(0.0),
            stt_beta: plan.stt_beta.unwrap_or(0.0),
            stt_spin_polarization: plan.stt_spin_polarization.unwrap_or([0.0, 0.0, 1.0]),
            stt_lambda: plan.stt_lambda.unwrap_or(1.0),
            stt_epsilon_prime: plan.stt_epsilon_prime.unwrap_or(0.0),
            stt_free_layer_thickness: plan.stt_thickness.unwrap_or(0.0),
            stt_current_sign: match plan.stt_fixed_layer_position.as_deref() {
                Some("bottom") if has_slonczewski_stt(plan) => -1.0,
                _ => 1.0,
            },
            stt_formula_version,
            stt_realization_version,
            stt_operator_version,
            stt_stack_normal: stt_contract
                .and_then(|contract| contract.stack_normal)
                .unwrap_or([0.0, 0.0, 1.0]),
            stt_lande_g: stt_contract
                .and_then(|contract| contract.lande_g)
                .unwrap_or(0.0),
            stt_active_node_mask: optional_slice_ptr(&stt_active_node_mask),
            stt_active_node_mask_len: stt_active_node_mask.len() as u64,
            stt_active_element_mask: optional_slice_ptr(&stt_active_element_mask),
            stt_active_element_mask_len: stt_active_element_mask.len() as u64,
            has_prescribed_sot: i32::from(sot_contract.is_some()),
            sot_formula_version: if sot_contract.is_some() {
                ffi::FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1
            } else {
                ffi::FULLMAG_FEM_SOT_FORMULA_NONE
            },
            sot_current_density_am2: sot_contract
                .and_then(|contract| contract.sot_current_density)
                .unwrap_or(0.0),
            sot_xi_dl: sot_contract
                .and_then(|contract| contract.sot_xi_dl)
                .unwrap_or(0.0),
            sot_xi_fl: sot_contract
                .and_then(|contract| contract.sot_xi_fl)
                .unwrap_or(0.0),
            sot_thickness: sot_contract
                .and_then(|contract| contract.sot_thickness)
                .unwrap_or(0.0),
            sot_envelope_value,
            sot_sigma: sot_contract
                .and_then(|contract| contract.sot_sigma)
                .unwrap_or([0.0, 0.0, 1.0]),
            sot_active_node_mask: optional_slice_ptr(&sot_active_node_mask),
            sot_active_node_mask_len: sot_active_node_mask.len() as u64,
            sot_envelope,
            frozen_mask: frozen_mask
                .as_deref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            frozen_mask_len: frozen_mask.as_ref().map_or(0, |mask| mask.len() as u64),
            frozen_reference_xyz: if frozen_mask.is_some() {
                m_flat.as_ptr()
            } else {
                std::ptr::null()
            },
            frozen_reference_len: if frozen_mask.is_some() {
                m_flat.len() as u64
            } else {
                0
            },
            // Oersted field
            has_oersted_cylinder: if plan.has_oersted_cylinder { 1 } else { 0 },
            oersted_current: plan.oersted_current.unwrap_or(0.0),
            oersted_radius: plan.oersted_radius.unwrap_or(0.0),
            oersted_center: plan.oersted_center.unwrap_or([0.0, 0.0, 0.0]),
            oersted_axis: plan.oersted_axis.unwrap_or([0.0, 0.0, 1.0]),
            oersted_field_xyz: plan
                .oersted_field_xyz
                .as_deref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            oersted_field_len: plan
                .oersted_field_xyz
                .as_ref()
                .map_or(0, |values| values.len() as u64),
            oersted_time_dep_kind: plan.oersted_time_dep_kind,
            oersted_time_dep_freq: plan.oersted_time_dep_freq,
            oersted_time_dep_phase: plan.oersted_time_dep_phase,
            oersted_time_dep_offset: plan.oersted_time_dep_offset,
            oersted_time_dep_t_on: plan.oersted_time_dep_t_on,
            oersted_time_dep_t_off: plan.oersted_time_dep_t_off,
            temperature: plan.temperature.unwrap_or(0.0),
            // Magnetoelastic coupling
            has_magnetoelastic: if plan.magnetoelastic.is_some() { 1 } else { 0 },
            mel_b1: plan.magnetoelastic.as_ref().map_or(0.0, |m| m.b1),
            mel_b2: plan.magnetoelastic.as_ref().map_or(0.0, |m| m.b2),
            mel_uniform_strain: if plan
                .magnetoelastic
                .as_ref()
                .and_then(|m| m.prescribed_strain)
                .is_some()
            {
                1
            } else {
                0
            },
            mel_strain_voigt: std::ptr::null(), // will be set below
            mel_strain_len: 0,
            // FEM-029 fix: pass explicit GPU device index from plan.
            gpu_device_index: plan.gpu_device_index.unwrap_or(-1),
            // FEM-021 fix: pass resolved thermal seed from backend construction.
            thermal_seed: resolved_thermal_seed.unwrap_or(0),
            // FEM-030 fix: pass explicit MFEM device string from plan.
            mfem_device_string: std::ptr::null(), // set below if present
            gpu_demag_mode,
            // FND-013: default to lumped-moment mass even for DG0 Ms so GPU,
            // relaxation, and MTJ interfaces remain variationally consistent.
            use_consistent_mass: if plan.use_consistent_mass.unwrap_or(false) {
                1
            } else {
                0
            },
            eager_initial_effective_field: if eager_initial_effective_field { 1 } else { 0 },
            has_precession_enabled: 1,
            precession_enabled: if native_fem_precession_enabled(plan) {
                1
            } else {
                0
            },
            regional_field_drives: optional_slice_ptr(&regional_field_drive_descs),
            regional_field_drive_count: regional_field_drive_descs.len() as u64,
            stage_start_time_s: plan.time_stage.start_time_s,
        };

        // Build adaptive config if present.
        let adaptive_cfg = native_fem_adaptive_config_from_plan(plan)?;
        if let Some(ref cfg) = adaptive_cfg {
            plan_desc.adaptive_config = &cfg.base as *const ffi::fullmag_fem_adaptive_config;
        }

        // Set up prescribed strain if present
        let mel_strain_data: Option<[f64; 6]> = plan
            .magnetoelastic
            .as_ref()
            .and_then(|m| m.prescribed_strain);
        if let Some(ref strain) = mel_strain_data {
            plan_desc.mel_strain_voigt = strain.as_ptr();
            plan_desc.mel_strain_len = 6;
        }

        // FEM-030 fix: pass explicit MFEM device string (must be kept alive until backend_create).
        let mfem_device_cstring = plan
            .mfem_device_string
            .as_deref()
            .map(|s| std::ffi::CString::new(s).expect("mfem_device_string must not contain NUL"));
        if let Some(ref cs) = mfem_device_cstring {
            plan_desc.mfem_device_string = cs.as_ptr();
        }

        let plan_desc_v2 = ffi::fullmag_fem_plan_desc_v2 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v2>() as u32,
            base: plan_desc,
            has_rotated_interfacial_dmi: i32::from(plan.rotated_interfacial_dmi.is_some()),
            rotated_interfacial_dmi_constant: plan.rotated_interfacial_dmi.unwrap_or(0.0),
        };
        let mixed_body_certificate_descriptor = mixed_body_certificate
            .as_ref()
            .map(PackedNativeMixedBodyCertificate::descriptor);
        let plan_desc_v3 = ffi::fullmag_fem_plan_desc_v3 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v3>() as u32,
            base: plan_desc_v2,
            mixed_body_certificate_v2: mixed_body_certificate_descriptor
                .as_ref()
                .map_or(std::ptr::null(), |descriptor| descriptor as *const _),
        };
        let plan_desc_v4 = ffi::fullmag_fem_plan_desc_v4 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v4>() as u32,
            base: plan_desc_v3,
            poisson_boundary_marker: plan.air_box_config.as_ref()
                .map_or(FALLBACK_POISSON_BOUNDARY_MARKER as u32, |c| c.boundary_marker),
            reserved: 0,
        };
        let gpu_demag_solver_strategy = if plan.enable_demag {
            let policy = resolved_native_fem_demag_solver_policy(plan);
            plan::native_fem_gpu_demag_solver_strategy(&policy)?
        } else {
            ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO
        };
        let plan_desc_v5 = ffi::fullmag_fem_plan_desc_v5 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v5>() as u32,
            gpu_demag_solver_strategy,
            reserved: 0,
            base: plan_desc_v4,
        };
        let (exchange_normal_x_vec, exchange_normal_y_vec, exchange_normal_z_vec): (
            Vec<f64>,
            Vec<f64>,
            Vec<f64>,
        ) = if let Some(ref field) = plan.exchange_normal_field {
            let mut nx = Vec::with_capacity(field.len());
            let mut ny = Vec::with_capacity(field.len());
            let mut nz = Vec::with_capacity(field.len());
            for v in field {
                nx.push(v[0]);
                ny.push(v[1]);
                nz.push(v[2]);
            }
            (nx, ny, nz)
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };
        let a_perp_field_ref = plan.material.a_perp_field.as_deref();
        let tc_field_ref = plan
            .llb
            .as_ref()
            .and_then(|llb| llb.curie_temperature_field.as_deref())
            .or(plan.material.curie_temperature_field.as_deref());
        let needs_vdw_thermo_llb_ext = plan.material.exchange_stiffness_perp.is_some()
            || a_perp_field_ref.is_some()
            || !exchange_normal_x_vec.is_empty()
            || plan.allow_zero_ms
            || plan.llb.is_some();
        let vdw_thermo_llb_ext = needs_vdw_thermo_llb_ext.then(|| {
            let llb = plan.llb.as_ref();
            let resolved_llb_seed = llb
                .and_then(|cfg| cfg.thermal_seed)
                .unwrap_or(0);
            ffi::fullmag_fem_vdw_thermo_llb_ext_v1 {
                abi_version: ffi::FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_vdw_thermo_llb_ext_v1>() as u32,
                has_exchange_stiffness_perp: i32::from(
                    plan.material.exchange_stiffness_perp.is_some() || a_perp_field_ref.is_some(),
                ),
                has_exchange_normal: i32::from(plan.material.anisotropy_axis.is_some()),
                exchange_stiffness_perp: plan
                    .material
                    .exchange_stiffness_perp
                    .unwrap_or(plan.material.exchange_stiffness),
                exchange_normal: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                a_perp_field: a_perp_field_ref.map_or(std::ptr::null(), |v| v.as_ptr()),
                a_perp_field_len: a_perp_field_ref.map_or(0, |v| v.len() as u64),
                exchange_normal_x_field: if exchange_normal_x_vec.is_empty() {
                    std::ptr::null()
                } else {
                    exchange_normal_x_vec.as_ptr()
                },
                exchange_normal_x_field_len: exchange_normal_x_vec.len() as u64,
                exchange_normal_y_field: if exchange_normal_y_vec.is_empty() {
                    std::ptr::null()
                } else {
                    exchange_normal_y_vec.as_ptr()
                },
                exchange_normal_y_field_len: exchange_normal_y_vec.len() as u64,
                exchange_normal_z_field: if exchange_normal_z_vec.is_empty() {
                    std::ptr::null()
                } else {
                    exchange_normal_z_vec.as_ptr()
                },
                exchange_normal_z_field_len: exchange_normal_z_vec.len() as u64,
                allow_zero_ms: i32::from(plan.allow_zero_ms),
                enable_llb: i32::from(llb.is_some()),
                llb_temperature_k: llb.map_or(0.0, |cfg| cfg.temperature_k),
                llb_spin_s: llb.map_or(1.5, |cfg| cfg.spin_s),
                llb_lambda_damp: llb.map_or(0.02, |cfg| cfg.lambda_damp),
                llb_mu_at_j_per_t: llb.map_or(0.0, |cfg| cfg.mu_at),
                llb_curie_temperature_k: llb
                    .map(|cfg| cfg.curie_temperature_k)
                    .or(plan.material.curie_temperature)
                    .unwrap_or(0.0),
                llb_m_reg: llb.map_or(1.0e-12, |cfg| cfg.m_reg),
                llb_enable_thermal_noise: i32::from(llb.is_some_and(|cfg| cfg.stochastic)),
                reserved0: 0,
                llb_thermal_seed: resolved_llb_seed,
                tc_field: tc_field_ref.map_or(std::ptr::null(), |v| v.as_ptr()),
                tc_field_len: tc_field_ref.map_or(0, |v| v.len() as u64),
            }
        });
        let plan_desc_v6 = ffi::fullmag_fem_plan_desc_v6 {
            abi_version: ffi::FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_plan_desc_v6>() as u32,
            vdw_thermo_llb_ext: vdw_thermo_llb_ext
                .as_ref()
                .map_or(std::ptr::null(), |ext| ext as *const _),
            base: plan_desc_v5,
        };
        let adaptive_ptr = adaptive_cfg
            .as_ref()
            .map_or(std::ptr::null(), |cfg| cfg as *const _);
        let (nm_solid_markers, nm_solid_objects) = non_magnetic_solid_markers_and_objects(plan);
        let tie_pairs_flat: Vec<u32> = plan
            .mesh_build_report
            .as_ref()
            .and_then(|report| report.mixed_layer_topology_certificate_v3.as_ref())
            .map(|cert| {
                cert.scalar_potential_tie_pairs
                    .iter()
                    .flat_map(|&[u, v]| [u, v])
                    .collect()
            })
            .unwrap_or_default();
        // mfem::Device::Setup in C++ backend creation is not mutex-guarded; serialize creation so parallel test threads cannot race.
        static NATIVE_FEM_CREATE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let handle = {
            let _create_guard = NATIVE_FEM_CREATE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if vdw_thermo_llb_ext.is_some() {
                if !tie_pairs_flat.is_empty() {
                    let nm_ptr = if nm_solid_markers.is_empty() {
                        std::ptr::null()
                    } else {
                        nm_solid_markers.as_ptr()
                    };
                    unsafe {
                        ffi::fullmag_fem_backend_create_v7_with_mtj_ties_v1(
                            &plan_desc_v6,
                            adaptive_ptr,
                            nm_ptr,
                            nm_solid_markers.len() as u64,
                            tie_pairs_flat.as_ptr(),
                            (tie_pairs_flat.len() / 2) as u64,
                        )
                    }
                } else if nm_solid_markers.is_empty() {
                    unsafe { ffi::fullmag_fem_backend_create_v7(&plan_desc_v6, adaptive_ptr) }
                } else {
                    unsafe {
                        ffi::fullmag_fem_backend_create_v7_with_nm_markers_v1(
                            &plan_desc_v6,
                            adaptive_ptr,
                            nm_solid_markers.as_ptr(),
                            nm_solid_markers.len() as u64,
                        )
                    }
                }
            } else if !tie_pairs_flat.is_empty() {
                let nm_ptr = if nm_solid_markers.is_empty() {
                    std::ptr::null()
                } else {
                    nm_solid_markers.as_ptr()
                };
                unsafe {
                    ffi::fullmag_fem_backend_create_v6_with_mtj_ties_v1(
                        &plan_desc_v5,
                        adaptive_ptr,
                        nm_ptr,
                        nm_solid_markers.len() as u64,
                        tie_pairs_flat.as_ptr(),
                        (tie_pairs_flat.len() / 2) as u64,
                    )
                }
            } else if nm_solid_markers.is_empty() {
                unsafe { ffi::fullmag_fem_backend_create_v6(&plan_desc_v5, adaptive_ptr) }
            } else {
                unsafe {
                    ffi::fullmag_fem_backend_create_v6_with_nm_markers_v1(
                        &plan_desc_v5,
                        adaptive_ptr,
                        nm_solid_markers.as_ptr(),
                        nm_solid_markers.len() as u64,
                    )
                }
            }
        };
        if handle.is_null() {
            let availability = native_availability();
            return Err(RunError {
                message: last_global_error_or(&format!(
                    "FEM GPU backend_create returned null without an error message ({})",
                    availability.reason
                )),
            });
        }

        let err = unsafe { ffi::fullmag_fem_backend_last_error(handle) };
        if !err.is_null() {
            let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string();
            unsafe { ffi::fullmag_fem_backend_destroy(handle) };
            return Err(RunError { message: msg });
        }

        if let Some(offset) = plan.thermal_seed_config.as_ref().map(|config| config.interval_offset()).filter(|offset| *offset != 0) {
            let rc = unsafe { ffi::fullmag_fem_backend_set_thermal_interval_offset_v1(handle, offset) };
            if rc != ffi::FULLMAG_FEM_OK {
                unsafe { ffi::fullmag_fem_backend_destroy(handle) };
                return Err(RunError { message: "FEM thermal interval binding failed".into() });
            }
        }

        let demag_policy = plan
            .enable_demag
            .then(|| resolved_native_fem_demag_solver_policy(plan));

        let magnetic_node_mask_vec = if let Some(space) = p2_space {
            space.active
        } else if !nm_solid_markers.is_empty() {
            let nm_set: BTreeSet<u32> = nm_solid_markers.iter().copied().collect();
            let mut mask = vec![false; plan.mesh.nodes.len()];
            for (elem_idx, &marker) in plan.mesh.element_markers.iter().enumerate() {
                if marker == 0 || nm_set.contains(&marker) {
                    continue;
                }
                let start = plan.mesh.cells.offsets.get(elem_idx).copied().unwrap_or(0) as usize;
                let end = plan.mesh.cells.offsets.get(elem_idx + 1).copied().unwrap_or(start as u32) as usize;
                for &nid in &plan.mesh.cells.nodes[start..end.min(plan.mesh.cells.nodes.len())] {
                    if let Some(slot) = mask.get_mut(nid as usize) {
                        *slot = true;
                    }
                }
            }
            mask
        } else {
            mesh_quantity_active_mask("m", &plan.mesh)
                .unwrap_or_else(|| vec![true; plan.mesh.nodes.len()])
        };

        let mut object_node_indices = native_fem_object_node_indices(plan)
            .into_iter()
            .filter(|(oid, _)| !nm_solid_objects.contains(oid))
            .collect::<Vec<_>>();
        if plan.is_p2_magnetization() && !mapped_dg0 {
            // Single-body P2. Include every active edge
            // coefficient in the same weighted reduction as the global mean.
            for (_, indices) in &mut object_node_indices {
                *indices = magnetic_node_mask_vec.iter().enumerate()
                    .filter_map(|(i, &active)| active.then_some(i as u32))
                    .collect();
            }
        }
        let mut backend = Self {
            handle,
            stage_oersted_provider: None,
            stage_transport_provider: None,
            magnetic_node_mask: magnetic_node_mask_vec.into(),
            frozen_mask: plan
                .frozen_spins
                .as_ref()
                .map(|frozen_spins| Arc::<[bool]>::from(frozen_spins.frozen_mask.clone())),
            saturation_magnetisation_by_node: saturation_magnetisation_by_node.into(),
            dg0_energy_projection,
            iec_density_projection,
            energy_density_terms: NativeFemEnergyDensityTerms::from_plan(plan),
            cubic_energy_density,
            object_weights: if plan.object_segments.is_empty() {
                vec![("free".to_string(), 1.0)]
            } else {
                let mut weights: HashMap<String, f64> = HashMap::new();
                for segment in &plan.object_segments {
                    if segment.object_id == "__air__" || nm_solid_objects.contains(&segment.object_id) {
                        continue;
                    }
                    let weight = native_fem_segment_weight(plan, segment);
                    *weights.entry(segment.object_id.clone()).or_insert(0.0) += weight;
                }
                let collected = weights.into_iter().collect::<Vec<_>>();
                if collected.is_empty() {
                    vec![("free".to_string(), 1.0)]
                } else {
                    collected
                }
            },
            object_node_indices,
            object_element_indices,
            demag_solver: demag_policy.as_ref().map(|policy| policy.solver.clone()),
            demag_preconditioner: demag_policy.map(|policy| policy.preconditioner),
            adaptive_max_error: plan
                .adaptive_timestep
                .as_ref()
                .filter(|adaptive| adaptive.rtol == 0.0)
                .map(|adaptive| adaptive.atol),
            backend_create_wall_time_ns: None,
            rotated_dmi_only: plan.rotated_interfacial_dmi.is_some()
                && plan.interfacial_dmi.is_none()
                && plan.bulk_dmi.is_none()
                && plan.dind_field.is_none()
                && plan.dbulk_field.is_none(),
            has_mtj_interfaces,
            mtj_transport_info: None,
            is_gpu_device,
            has_cpu_mechanics: false,
            has_piezo_mechanics: false,
            resolved_thermal_seed,
            local_node_map_identity: std::sync::Mutex::new(None),
        };
        if gpu_demag_solver_strategy == ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32 {
            let actual = backend.gpu_demag_linear_solver_provenance()?;
            if actual.requested_strategy != "cudss_fp32"
                || actual.resolved_linear_solver != Some("cudss_fp32_refined")
                || actual.fallback_reason.is_some()
            {
                return Err(RunError {
                    message: format!(
                        "GPU Poisson expected cudss_fp32_refined without fallback, got {actual:?}"
                    ),
                });
            }
        }
        mtj_interfaces::configure_from_plan(backend.handle, plan)?;
        if let Some(dmi_normal_field) = plan.dmi_normal_field.as_ref().filter(|v| !v.is_empty()) {
            let mut nx = Vec::with_capacity(dmi_normal_field.len());
            let mut ny = Vec::with_capacity(dmi_normal_field.len());
            let mut nz = Vec::with_capacity(dmi_normal_field.len());
            for n in dmi_normal_field {
                nx.push(n[0]);
                ny.push(n[1]);
                nz.push(n[2]);
            }
            let rc = unsafe {
                ffi::fullmag_fem_backend_set_dmi_normal_field_v1(
                    backend.handle,
                    nx.as_ptr(),
                    ny.as_ptr(),
                    nz.as_ptr(),
                    dmi_normal_field.len() as u64,
                )
            };
            if rc != ffi::FULLMAG_FEM_OK {
                return Err(backend.last_error_or(
                    "setting curvilinear FEM interfacial DMI normal field failed",
                ));
            }
        }
        if tier2_spin_transport::plan_has_tier2_spin_transport(plan) {
            if let Some(tunnel) = plan
                .mtj_interfaces
                .as_ref()
                .and_then(|mtj| mtj.tunnel_transport.as_ref())
            {
                if tunnel.external_circuit.is_some()
                    || tunnel.oersted.enabled
                    || tunnel.bind_vcma_voltage_view
                {
                    return Err(RunError {
                        message: "FEM Tier-2 spin transport does not yet support simultaneous Tier-1 MTJ external_circuit, solved oersted, or VCMA coupling".to_string(),
                    });
                }
            }
            backend.mtj_transport_info = None;
        } else {
            backend.mtj_transport_info = mtj_transport::configure_from_plan(backend.handle, plan)?;
        }
        tier2_spin_transport::configure_from_plan(backend.handle, plan, backend.is_gpu_device)?;
        if configure_time_domain_mechanics {
            backend.configure_cpu_mechanics_if_needed(plan)?;
        }
        if let Some(policy) = plan.gpu_bb_preconditioner {
            let rc = unsafe {
                ffi::fullmag_fem_backend_set_gpu_bb_preconditioner(backend.handle, policy.native_id())
            };
            if rc != ffi::FULLMAG_FEM_OK {
                return Err(backend.last_error_or("setting GPU BB preconditioner policy failed"));
            }
        }
        if native_fem_plan_requests_gpu_mfem_device(plan) {
            // Prepare object ownership before the first accepted step. This
            // reads the resident initial magnetization without changing it;
            // subsequent observations reuse the uploaded ownership records.
            backend.attach_native_object_average_m(&mut StepStats::default())?;
        }
        if mapped_dg0 {
            let (volumes, moments) = backend.mapped_dg0_measures()?;
            let effective_ms: Vec<_> = volumes.iter().zip(&moments)
                .map(|(&v, &w)| if v > 0. { w/v } else { 0. }).collect();
            if dg0_rf_observables.is_some() && !effective_ms.iter()
                .zip(backend.saturation_magnetisation_by_node.iter())
                .all(|(&ms, &expected)| (ms-expected).abs() <= 1e-10*ms)
            {
                return Err(RunError {
                    message: "DG0 RF and Poisson have different W/V on a magnetic control".into(),
                });
            }
            backend.saturation_magnetisation_by_node = effective_ms.into();
        }
        backend.backend_create_wall_time_ns = Some(
            backend_create_started
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX)) as u64,
        );
        Ok(backend)
    }

    fn mapped_dg0_measures(&self) -> Result<(Vec<f64>, Vec<f64>), RunError> {
        let n = self.magnetic_node_mask.len();
        let mut volumes = vec![0.; n];
        let mut moments = vec![0.; n];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_mapped_dg0_measures_v1(
                self.handle, volumes.as_mut_ptr(), moments.as_mut_ptr(), n as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Mapped V/W export failed"));
        }
        for (i, &active) in self.magnetic_node_mask.iter().enumerate() {
            let (v, w) = (volumes[i], moments[i]);
            if !v.is_finite() || !w.is_finite()
                || (active && (v <= 0. || w <= 0. || !(w/v).is_finite()))
                || (!active && (v != 0. || w != 0.))
            {
                return Err(RunError {
                    message: format!("Mapped support mismatch at control {i}: V={v} m³, W={w} A m²"),
                });
            }
        }
        Ok((volumes, moments))
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn verify_mapped_stationarity(
        &mut self,
        active: &[usize],
        expected_v: &[f64],
        expected_w: &[f64],
    ) -> Result<(f64, f64), RunError> {
        let (volumes, moments) = self.mapped_dg0_measures()?;
        if active.is_empty() || active.len() != expected_v.len() || active.len() != expected_w.len()
            || !self.magnetic_node_mask.iter().enumerate()
                .filter_map(|(i, &enabled)| enabled.then_some(i)).eq(active.iter().copied())
        {
            return Err(RunError { message: "Mapped RF control order differs from Poisson".into() });
        }
        for (k, &i) in active.iter().enumerate() {
            for (quantity, native, expected) in [
                ("V", volumes[i], expected_v[k]), ("W", moments[i], expected_w[k]),
            ] {
                if !expected.is_finite() || expected <= 0. || (native-expected).abs() > 1e-12*native {
                    return Err(RunError { message: format!(
                        "Mapped {quantity} mismatch at control {i}: Poisson={native}, RF={expected}"
                    ) });
                }
            }
        }
        let (mut measured, mut upper) = (f64::NAN, f64::NAN);
        let rc = unsafe {
            ffi::fullmag_fem_backend_mapped_dg0_stationarity_v1(
                self.handle, &mut measured, &mut upper,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Mapped fresh stationarity measurement failed"));
        }
        Self::require_mapped_stationarity(measured, upper)?;
        Ok((measured, upper))
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn require_mapped_stationarity(measured: f64, upper: f64) -> Result<(), RunError> {
        // Independent of the PG-BB stopping tolerance, iteration budget or
        // convergence reason. Never consume a field with unknown residual.
        const HANDOFF_MAX_TORQUE_APM: f64 = 0.003;
        if !measured.is_finite() || !upper.is_finite() || measured < 0.
            || upper < measured || upper > HANDOFF_MAX_TORQUE_APM
        {
            return Err(RunError { message: format!(
                "Mapped equilibrium has max |m x H|={measured:.8e} A/m, upper bound={upper:.8e} A/m, required <= {HANDOFF_MAX_TORQUE_APM} A/m. fallback=none"
            ) });
        }
        Ok(())
    }

    fn attach_backend_create_timing(&mut self, stats: &mut StepStats) {
        stats.backend_create_wall_time_ns =
            self.backend_create_wall_time_ns.take().unwrap_or_default();
    }

    fn split_dmi_energy(&self, aggregate: f64) -> (f64, f64) {
        crate::types::split_rotated_only_dmi_energy(self.rotated_dmi_only, aggregate)
    }

    fn apply_demag_solver_policy_to_step_stats(&self, stats: &mut StepStats) {
        stats.demag_solver = self.demag_solver.clone();
        stats.demag_preconditioner = self.demag_preconditioner.clone();
    }

    pub(crate) fn has_cpu_mechanics(&self) -> bool {
        self.has_cpu_mechanics
    }

    fn configure_cpu_mechanics_if_needed(
        &mut self,
        plan: &fullmag_ir::FemPlanIR,
    ) -> Result<(), RunError> {
        let Some(mech) = plan.mechanics.as_ref() else {
            return Ok(());
        };
        if mech.mode == fullmag_ir::FemMechanicalModeIR::PrescribedStrain {
            return Ok(());
        }
        if plan.precision != fullmag_ir::ExecutionPrecision::Double {
            return Err(crate::fem_bidirectional_mechanics_pending_error());
        }
        let is_gpu_plan = native_fem_plan_requests_gpu_mfem_device(plan);

        let mode_code: u32 = match mech.mode {
            fullmag_ir::FemMechanicalModeIR::PrescribedStrain => 1,
            fullmag_ir::FemMechanicalModeIR::QuasistaticElasticity => 2,
            fullmag_ir::FemMechanicalModeIR::Elastodynamics => 3,
        };
        let time_scheme_code: u32 = match mech.time_scheme {
            fullmag_ir::FemMechanicalTimeSchemeIR::Quasistatic => 0,
            fullmag_ir::FemMechanicalTimeSchemeIR::GeneralizedAlpha => 1,
            fullmag_ir::FemMechanicalTimeSchemeIR::CentralDifference => 2,
            fullmag_ir::FemMechanicalTimeSchemeIR::PrescribedStrain => {
                return Err(RunError {
                    message: "PrescribedStrain time_scheme cannot be used for bidirectional FEM CPU mechanics".to_string(),
                });
            }
        };
        if let Some(mdt) = mech.mechanical_dt {
            if !mdt.is_finite() || mdt <= 0.0 {
                return Err(RunError {
                    message: format!("invalid mechanical_dt={mdt} for FEM CPU mechanics"),
                });
            }
            match plan.fixed_timestep {
                Some(dt_mag) => {
                    if (mdt - dt_mag).abs() > 1e-12 * dt_mag.abs().max(mdt.abs()).max(1e-30) {
                        return Err(RunError {
                            message: format!(
                                "fem_mechanical_subcycling_unsupported: mechanical_dt={mdt:.6e} differs from magnetic fixed_timestep={dt_mag:.6e}; explicit FEM mechanical subcycling is not implemented in Task 10"
                            ),
                        });
                    }
                }
                None => {
                    return Err(RunError {
                        message: format!(
                            "fem_mechanical_subcycling_unsupported: explicit mechanical_dt={mdt:.6e} with adaptive magnetic RK is not implemented in Task 10"
                        ),
                    });
                }
            }
        }
        let solver_policy_code: u32 = match mech.requested_linear_solver {
            fullmag_ir::FemMechanicalSolverKindIR::Auto => 0,
            fullmag_ir::FemMechanicalSolverKindIR::ExplicitLumpedMass => {
                if mech.time_scheme != fullmag_ir::FemMechanicalTimeSchemeIR::CentralDifference {
                    return Err(RunError {
                        message: "ExplicitLumpedMass mechanical solver requires time_scheme=CentralDifference".to_string(),
                    });
                }
                0
            }
            // Map DirectCudssMkl -> kFemMechSolverCudssDirect (1) on FEM GPU,
            // or kFemMechSolverMklPardiso (2) on FEM CPU (Task 12 HPC).
            fullmag_ir::FemMechanicalSolverKindIR::DirectCudssMkl => {
                if is_gpu_plan { 1 } else { 2 }
            }
            fullmag_ir::FemMechanicalSolverKindIR::MpiSuperluDistMumps => 3,
            fullmag_ir::FemMechanicalSolverKindIR::PcgBoomeramgRbm => 4,
        };

        // Helper: resolve cell marker for an elastic object by object_id / geometry_name.
        let distinct_nonzero_markers: Vec<u32> = plan
            .mesh
            .element_markers
            .iter()
            .copied()
            .filter(|m| *m != 0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let resolve_object_marker = |object_id: &str, geometry_name: &str, fallback: u32| -> u32 {
            for part in &plan.mesh_parts {
                let matches = part.object_id.as_deref() == Some(object_id)
                    || part.id == object_id
                    || part.geometry_id.as_deref() == Some(geometry_name);
                if !matches {
                    continue;
                }
                match &part.element_selector {
                    fullmag_ir::FemMeshPartSelector::ElementMarkerSet { markers } => {
                        if let Some(&m) = markers.iter().find(|&&m| m != 0) {
                            return m;
                        }
                    }
                    fullmag_ir::FemMeshPartSelector::ElementRange { start, count } => {
                        let s = *start as usize;
                        let e = s.saturating_add(*count as usize).min(plan.mesh.element_markers.len());
                        if let Some(&m) = plan.mesh.element_markers[s..e].iter().find(|&&m| m != 0) {
                            return m;
                        }
                    }
                    fullmag_ir::FemMeshPartSelector::BoundaryFaceRange { .. }
                    | fullmag_ir::FemMeshPartSelector::NodeRange { .. } => {}
                }
            }
            if distinct_nonzero_markers.len() == 1 {
                return distinct_nonzero_markers[0];
            }
            if fallback != 0 {
                fallback
            } else {
                distinct_nonzero_markers.first().copied().unwrap_or(1)
            }
        };

        let mut object_to_marker: HashMap<String, u32> = HashMap::new();
        let mut material_id_to_marker: HashMap<u16, u32> = HashMap::new();
        let mut region_descs: Vec<ffi::fullmag_fem_elastic_region_desc_v1> = Vec::new();
        let mut region_v21_descs: Vec<ffi::fullmag_fem_region_v21_physics_v1> = Vec::new();
        let mut region_v22_descs: Vec<ffi::fullmag_fem_region_v22_kinematics_v1> = Vec::new();
        let mut region_piezo_descs: Vec<ffi::fullmag_fem_region_piezo_v1> = Vec::new();
        if !mech.materials_voigt_lab.is_empty() {
            for mat in &mech.materials_voigt_lab {
                let cell_marker = resolve_object_marker(
                    &mat.object_id,
                    &mat.geometry_name,
                    u32::from(mat.material_id),
                );
                object_to_marker.insert(mat.object_id.clone(), cell_marker);
                object_to_marker.insert(mat.geometry_name.clone(), cell_marker);
                material_id_to_marker.insert(mat.material_id, cell_marker);

                let c = mat.stiffness_voigt_lab_upper_pa;
                // Effective Voigt shear modulus for isotropic magnetostriction: B = -3 * mu_eff * lambda_s.
                let mu_eff = (c[0] + c[6] + c[11] - c[1] - c[2] - c[7]
                    + 3.0 * (c[15] + c[18] + c[20]))
                    / 15.0;
                let (symmetry_class, b_mel) = match mat.magnetostriction_law.as_ref() {
                    Some(fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. }) => {
                        (1u32, [*b1, *b2, 0.0, 0.0])
                    }
                    Some(fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => {
                        let b = -3.0 * mu_eff * *lambda_s;
                        (0u32, [b, b, 0.0, 0.0])
                    }
                    Some(fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                        b1_pa,
                        b2_pa,
                        b3_pa,
                        b4_pa,
                        ..
                    }) => (2u32, [*b1_pa, *b2_pa, *b3_pa, *b4_pa]),
                    None => (1u32, [0.0; 4]),
                };
                let (eta_mass_per_s, eta_kv_voigt_upper_pa_s) = match &mat.damping {
                    fullmag_ir::MechanicalDampingIR::None => (0.0, [0.0; 21]),
                    fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s } => {
                        (*eta_m_per_s, [0.0; 21])
                    }
                    fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                        viscosity_voigt_pa_s,
                    } => (0.0, *viscosity_voigt_pa_s),
                    fullmag_ir::MechanicalDampingIR::Rayleigh {
                        alpha_r_per_s,
                        beta_r_s,
                    } => {
                        let mut kv = [0.0; 21];
                        for k in 0..21 {
                            kv[k] = *beta_r_s * c[k];
                        }
                        (*alpha_r_per_s, kv)
                    }
                    fullmag_ir::MechanicalDampingIR::Combined {
                        eta_m_per_s,
                        viscosity_voigt_pa_s,
                    } => (*eta_m_per_s, *viscosity_voigt_pa_s),
                };
                let mut rot9 = [0.0; 9];
                for r in 0..3 {
                    for col in 0..3 {
                        rot9[r * 3 + col] = mat.crystal_rotation_so3[r][col];
                    }
                }
                region_descs.push(ffi::fullmag_fem_elastic_region_desc_v1 {
                    cell_marker,
                    symmetry_class,
                    density_kg_per_m3: mat.density_kg_m3,
                    c_voigt_upper_pa: c,
                    crystal_rotation_row_major: rot9,
                    eta_mass_per_s,
                    eta_kv_voigt_upper_pa_s,
                    b_mel_constants_pa: b_mel,
                    include_lattice_rotation: u32::from(mat.include_lattice_rotation),
                    reserved_pad: 0,
                });
                region_v21_descs.push(ffi::fullmag_fem_region_v21_physics_v1 {
                    cell_marker,
                    include_barnett_gyromagnetic: u32::from(mat.include_barnett_gyromagnetic),
                    include_shape_rotation: u32::from(mat.include_shape_rotation),
                    reserved0: 0,
                    shape_normal_lab: mat.shape_normal,
                });
                region_v22_descs.push(ffi::fullmag_fem_region_v22_kinematics_v1 {
                    cell_marker,
                    kinematics: match mat.kinematics {
                        fullmag_ir::ElasticKinematicsIR::SmallStrain => {
                            ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN
                        }
                        fullmag_ir::ElasticKinematicsIR::GreenLagrange => {
                            ffi::FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE
                        }
                    },
                    constitutive_model: match mat.constitutive_model {
                        fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff => {
                            ffi::FULLMAG_FEM_CONSTITUTIVE_SVK
                        }
                        fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean => {
                            ffi::FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN
                        }
                    },
                    reserved0: 0,
                });
                if let Some(piezo) = mat.piezoelectric.as_ref() {
                    let mut e18 = [0.0; 18];
                    for r in 0..3 {
                        for col in 0..6 {
                            e18[r * 6 + col] = piezo.e_voigt_lab_c_per_m2[r][col];
                        }
                    }
                    region_piezo_descs.push(ffi::fullmag_fem_region_piezo_v1 {
                        cell_marker,
                        piezo_active: 1,
                        e_voigt_lab_c_m2: e18,
                        epsilon_s_lab_upper: piezo.epsilon_s_lab_upper_f_per_m,
                        free_charge_density_c_m3: piezo.free_charge_density_c_per_m3,
                    });
                } else {
                    region_piezo_descs.push(ffi::fullmag_fem_region_piezo_v1 {
                        cell_marker,
                        piezo_active: 0,
                        e_voigt_lab_c_m2: [0.0; 18],
                        epsilon_s_lab_upper: [0.0; 6],
                        free_charge_density_c_m3: 0.0,
                    });
                }
            }
        } else {
            let cell_marker = distinct_nonzero_markers.first().copied().unwrap_or(1);
            let em = &mech.elastic_material;
            let mut c = [0.0; 21];
            c[0] = em.c11;
            c[1] = em.c12;
            c[2] = em.c12;
            c[6] = em.c11;
            c[7] = em.c12;
            c[11] = em.c11;
            c[15] = em.c44;
            c[18] = em.c44;
            c[20] = em.c44;
            let mu_eff = (3.0 * (em.c11 - em.c12) + 9.0 * em.c44) / 15.0;
            let (symmetry_class, b_mel) = match &mech.magnetostriction_law {
                fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                    (1u32, [*b1, *b2, 0.0, 0.0])
                }
                fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
                    let b = -3.0 * mu_eff * *lambda_s;
                    (0u32, [b, b, 0.0, 0.0])
                }
                fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                    b1_pa,
                    b2_pa,
                    b3_pa,
                    b4_pa,
                    ..
                } => (2u32, [*b1_pa, *b2_pa, *b3_pa, *b4_pa]),
            };
            region_descs.push(ffi::fullmag_fem_elastic_region_desc_v1 {
                cell_marker,
                symmetry_class,
                density_kg_per_m3: em.density,
                c_voigt_upper_pa: c,
                crystal_rotation_row_major: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                eta_mass_per_s: em.mechanical_damping.unwrap_or(0.0),
                eta_kv_voigt_upper_pa_s: [0.0; 21],
                b_mel_constants_pa: b_mel,
                include_lattice_rotation: 0,
                reserved_pad: 0,
            });
            region_v21_descs.push(ffi::fullmag_fem_region_v21_physics_v1 {
                cell_marker,
                include_barnett_gyromagnetic: 0,
                include_shape_rotation: 0,
                reserved0: 0,
                shape_normal_lab: [0.0, 0.0, 1.0],
            });
            region_v22_descs.push(ffi::fullmag_fem_region_v22_kinematics_v1 {
                cell_marker,
                kinematics: ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN,
                constitutive_model: ffi::FULLMAG_FEM_CONSTITUTIVE_SVK,
                reserved0: 0,
            });
        }

        let encode_surface_marker =
            |raw_surface: &str, default_owner: Option<&str>| -> Result<u32, RunError> {
                let (owner_opt, sel) =
                    fullmag_ir::parse_mechanical_surface_spec(raw_surface).map_err(|msg| {
                        RunError {
                            message: format!("FEM mechanics BC surface parse failed: {msg}"),
                        }
                    })?;
                let mut mask: u32 = 0;
                for (i, &enabled) in sel.faces.iter().enumerate() {
                    if enabled {
                        mask |= 1u32 << i;
                    }
                }
                if sel.all_exterior {
                    mask |= 1u32 << 6;
                }
                let owner_marker = match owner_opt.or(default_owner) {
                    Some(owner) => object_to_marker.get(owner).copied()
                        .filter(|&marker| marker > 0 && marker <= u16::MAX as u32)
                        .ok_or_else(|| RunError {
                            message: format!("FEM surface owner '{owner}' has no encodable material marker"),
                        })?,
                    None => 0,
                };
                Ok(mask | (owner_marker << 16))
            };

        let mut bc_descs: Vec<ffi::fullmag_fem_mech_bc_desc_v1> = Vec::new();
        for bc in &mech.boundary_conditions {
            match bc {
                fullmag_ir::MechanicalBoundaryConditionIR::TractionFree { .. } => {}
                fullmag_ir::MechanicalBoundaryConditionIR::Clamped { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 1,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 1,
                        value_xyz: *u,
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::RollerSymmetry { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 2,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 3,
                        value_xyz: *t,
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 4,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::AdeCfsPml {
                    faces,
                    width_m,
                    target_reflection,
                    f0_hz,
                } => {
                    bc_descs.extend(pack_fem_pml_faces(
                        faces, *width_m, *target_reflection, *f0_hz,
                        |face| encode_surface_marker(face, None),
                    )?);
                }
                fullmag_ir::MechanicalBoundaryConditionIR::Periodic { pair_id } => {
                    return Err(RunError {
                        message: format!(
                            "FEM CPU mechanics periodic BC '{pair_id}' is not supported on single-process Task 10 SubMesh"
                        ),
                    });
                }
            }
        }

        // Pack SpongeAbl descriptors and append-only profile/ramp/frame metadata.
        let packed_sponge_abls = pack_fem_sponge_abls(
            &mech.absorbing_boundaries,
            &object_to_marker,
        )?;

        // Pack static mechanical loads (BodyForce & PrescribedStress; fail closed on PrescribedStrain).
        let mut load_descs: Vec<ffi::fullmag_fem_mech_load_desc_v1> = Vec::new();
        for load in &mech.loads {
            match load {
                fullmag_ir::MechanicalLoadIR::BodyForce { f } => {
                    load_descs.push(ffi::fullmag_fem_mech_load_desc_v1 {
                        load_kind: 1,
                        region_marker: 0,
                        values: [f[0], f[1], f[2], 0.0, 0.0, 0.0],
                    });
                }
                fullmag_ir::MechanicalLoadIR::PrescribedStress { stress } => {
                    load_descs.push(ffi::fullmag_fem_mech_load_desc_v1 {
                        load_kind: 2,
                        region_marker: 0,
                        values: *stress,
                    });
                }
                fullmag_ir::MechanicalLoadIR::PrescribedStrain { .. } => {
                    return Err(RunError {
                        message: "MechanicalLoadIR::PrescribedStrain is incompatible with bidirectional FEM CPU mechanics (quasistatic/elastodynamics)".to_string(),
                    });
                }
            }
        }

        // Pack acoustic drives + compiled temporal envelopes (including Tabulated + Extrapolation::Error!).
        let mut drive_descs: Vec<ffi::fullmag_fem_acoustic_drive_desc_v1> = Vec::new();
        let mut drive_env_descs: Vec<ffi::fullmag_fem_drive_envelope_desc_v1> = Vec::new();
        // Owned backing buffers for tabulated/piecewise-linear envelope arrays kept alive across FFI call.
        let mut env_times_storage: Vec<Vec<f64>> = Vec::new();
        let mut env_values_storage: Vec<Vec<f64>> = Vec::new();
        struct PendingEnvPatch {
            env_idx: usize,
            storage_idx: usize,
        }
        let mut env_patches: Vec<PendingEnvPatch> = Vec::new();

        for resolved_drive in &mech.acoustic_drives {
            let drive_idx = drive_descs.len() as u32;
            match &resolved_drive.drive {
                fullmag_ir::AcousticDriveIR::IdtSurfaceTraction {
                    object_id,
                    surface,
                    center_m,
                    direction,
                    pitch_m,
                    finger_pairs,
                    metallization_ratio,
                    aperture_m,
                    traction_amplitude_pa,
                    frequency_hz,
                    phase_rad,
                    envelope,
                    ..
                } => {
                    let dir_norm = (direction[0] * direction[0]
                        + direction[1] * direction[1]
                        + direction[2] * direction[2])
                        .sqrt();
                    let k_mag = if *pitch_m > 0.0 {
                        2.0 * std::f64::consts::PI / *pitch_m
                    } else {
                        0.0
                    };
                    let inv_d = if dir_norm > 0.0 { 1.0 / dir_norm } else { 0.0 };
                    drive_descs.push(ffi::fullmag_fem_acoustic_drive_desc_v1 {
                        drive_kind: 1,
                        target_marker: encode_surface_marker(surface, Some(object_id.as_str()))?,
                        geometry_params: [
                            traction_amplitude_pa[0],
                            traction_amplitude_pa[1],
                            traction_amplitude_pa[2],
                            k_mag * direction[0] * inv_d,
                            k_mag * direction[1] * inv_d,
                            k_mag * direction[2] * inv_d,
                            *aperture_m,
                            *metallization_ratio,
                        ],
                        waveform_params: [
                            *frequency_hz,
                            *phase_rad,
                            f64::from(*finger_pairs),
                            0.0,
                            0.0,
                            center_m[0],
                            center_m[1],
                            center_m[2],
                        ],
                    });
                    if let Some(env_ir) = envelope.as_ref() {
                        use fullmag_engine::fdm::cpu::elastodynamics::absorbers_and_drives::{
                            compile_time_envelope, CompiledTimeEnvelope,
                        };
                        let compiled = compile_time_envelope(env_ir).map_err(|err| RunError {
                            message: format!(
                                "FEM CPU acoustic drive envelope compilation failed: {err}"
                            ),
                        })?;
                        match compiled {
                            CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Constant {
                                value,
                            }) => {
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 1,
                                    interp_mode: 0,
                                    extrap_mode: 0,
                                    params: [value, 0.0, 0.0, 0.0],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: 0,
                                });
                            }
                            CompiledTimeEnvelope::Inline(
                                fullmag_ir::TimeEnvelopeIR::Sinusoidal {
                                    amplitude,
                                    frequency_hz,
                                    phase_rad,
                                    offset,
                                },
                            ) => {
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 2,
                                    interp_mode: 0,
                                    extrap_mode: 0,
                                    params: [amplitude, frequency_hz, phase_rad, offset],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: 0,
                                });
                            }
                            CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Pulse {
                                amplitude,
                                t_on_s,
                                t_off_s,
                            }) => {
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 3,
                                    interp_mode: 0,
                                    extrap_mode: 0,
                                    params: [amplitude, t_on_s, t_off_s, 0.0],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: 0,
                                });
                            }
                            CompiledTimeEnvelope::Inline(
                                fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points },
                            ) => {
                                let ts: Vec<f64> = points.iter().map(|p| p.time_s).collect();
                                let vs: Vec<f64> = points.iter().map(|p| p.value).collect();
                                let storage_idx = env_times_storage.len();
                                let count = ts.len() as u64;
                                env_times_storage.push(ts);
                                env_values_storage.push(vs);
                                let env_idx = drive_env_descs.len();
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 4,
                                    interp_mode: 0,
                                    extrap_mode: 1,
                                    params: [0.0; 4],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: count,
                                });
                                env_patches.push(PendingEnvPatch {
                                    env_idx,
                                    storage_idx,
                                });
                            }
                            CompiledTimeEnvelope::Inline(fullmag_ir::TimeEnvelopeIR::Sinc {
                                amplitude,
                                center_s,
                                bandwidth_hz,
                                offset,
                            }) => {
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 5,
                                    interp_mode: 0,
                                    extrap_mode: 0,
                                    params: [amplitude, center_s, bandwidth_hz, offset],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: 0,
                                });
                            }
                            CompiledTimeEnvelope::Inline(
                                fullmag_ir::TimeEnvelopeIR::Tabulated { .. },
                            ) => {
                                return Err(RunError {
                                    message: "tabulated time envelope was not materialized by compile_time_envelope".to_string(),
                                });
                            }
                            CompiledTimeEnvelope::Tabulated {
                                points,
                                interpolation,
                                extrapolation,
                            } => {
                                let ts: Vec<f64> = points.iter().map(|(t, _)| *t).collect();
                                let vs: Vec<f64> = points.iter().map(|(_, v)| *v).collect();
                                let storage_idx = env_times_storage.len();
                                let count = ts.len() as u64;
                                env_times_storage.push(ts);
                                env_values_storage.push(vs);
                                let interp_mode = match interpolation {
                                    fullmag_ir::TimeEnvelopeInterpolationIR::Linear => 0u32,
                                    fullmag_ir::TimeEnvelopeInterpolationIR::Previous => 1u32,
                                };
                                let extrap_mode = match extrapolation {
                                    fullmag_ir::TimeEnvelopeExtrapolationIR::Zero => 0u32,
                                    fullmag_ir::TimeEnvelopeExtrapolationIR::Hold => 1u32,
                                    fullmag_ir::TimeEnvelopeExtrapolationIR::Error => 2u32,
                                };
                                let env_idx = drive_env_descs.len();
                                drive_env_descs.push(ffi::fullmag_fem_drive_envelope_desc_v1 {
                                    drive_index: drive_idx,
                                    env_kind: 6,
                                    interp_mode,
                                    extrap_mode,
                                    params: [0.0; 4],
                                    times_s: std::ptr::null(),
                                    values: std::ptr::null(),
                                    point_count: count,
                                });
                                env_patches.push(PendingEnvPatch {
                                    env_idx,
                                    storage_idx,
                                });
                            }
                        }
                    }
                }
                fullmag_ir::AcousticDriveIR::PicosecondLaserStrain {
                    object_id,
                    surface,
                    sigma_peak_pa,
                    absorption_depth_m,
                    spot_radius_m,
                    t0_s,
                    tau_rise_s,
                    tau_cool_s,
                    ..
                } => {
                    drive_descs.push(ffi::fullmag_fem_acoustic_drive_desc_v1 {
                        drive_kind: 2,
                        target_marker: encode_surface_marker(surface, Some(object_id.as_str()))?,
                        geometry_params: [
                            *sigma_peak_pa,
                            *sigma_peak_pa,
                            *sigma_peak_pa,
                            0.0,
                            0.0,
                            0.0,
                            *absorption_depth_m,
                            spot_radius_m.unwrap_or(0.0),
                        ],
                        waveform_params: [
                            *tau_cool_s,
                            0.0,
                            0.0,
                            *tau_rise_s,
                            *t0_s,
                            0.0,
                            0.0,
                            0.0,
                        ],
                    });
                }
                fullmag_ir::AcousticDriveIR::HarmonicSurfaceTraction {
                    object_id,
                    surface,
                    traction_phasor_pa,
                    ..
                } => {
                    if traction_phasor_pa.iter().any(|c| c[1].abs() > 0.0) {
                        return Err(RunError {
                            message: "fem_harmonic_traction_complex_phasor_unsupported_in_time_domain: HarmonicSurfaceTraction with non-zero imaginary phasor requires frequency-domain solver".to_string(),
                        });
                    }
                    drive_descs.push(ffi::fullmag_fem_acoustic_drive_desc_v1 {
                        drive_kind: 3,
                        target_marker: encode_surface_marker(surface, Some(object_id.as_str()))?,
                        geometry_params: [
                            traction_phasor_pa[0][0],
                            traction_phasor_pa[1][0],
                            traction_phasor_pa[2][0],
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                            0.0,
                        ],
                        waveform_params: [0.0; 8],
                    });
                }
            }
        }
        // Patch pointers AFTER all storage Vecs have finished growing!
        for patch in &env_patches {
            drive_env_descs[patch.env_idx].times_s = env_times_storage[patch.storage_idx].as_ptr();
            drive_env_descs[patch.env_idx].values = env_values_storage[patch.storage_idx].as_ptr();
        }

        let desc = ffi::fullmag_fem_mechanics_desc_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_desc_v1>() as u32,
            mode: mode_code,
            displacement_order: mech.displacement_order.clamp(1, 2),
            time_scheme: time_scheme_code,
            linear_solver_policy: solver_policy_code,
            rho_inf: mech.rho_inf.unwrap_or(0.8),
            mech_rel_tol: mech.picard_tolerance.unwrap_or(1e-10),
            dt_refactor_min_ratio: 0.80,
            dt_refactor_max_ratio: 1.25,
            max_frozen_pcg_iters: 12,
            strong_coupling_corrector: 1,
            thermal_temperature_k: mech.thermal_temperature_k,
            thermal_rng_seed: mech.thermal_rng_seed,
            regions: region_descs.as_ptr(),
            region_count: region_descs.len() as u64,
            boundary_conditions: if bc_descs.is_empty() {
                std::ptr::null()
            } else {
                bc_descs.as_ptr()
            },
            boundary_condition_count: bc_descs.len() as u64,
            acoustic_drives: if drive_descs.is_empty() {
                std::ptr::null()
            } else {
                drive_descs.as_ptr()
            },
            acoustic_drive_count: drive_descs.len() as u64,
        };
        let ext = ffi::fullmag_fem_mechanics_ext_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_ext_v1>() as u32,
            use_mitc6_ans_eas: u32::from(mech.use_mitc6_ans_eas),
            use_b_bar_sri: u32::from(mech.use_b_bar_sri),
            has_explicit_rho_inf: u32::from(mech.rho_inf.is_some()),
            reserved_pad: 0,
            sponge_abls: if packed_sponge_abls.descriptors.is_empty() {
                std::ptr::null()
            } else {
                packed_sponge_abls.descriptors.as_ptr()
            },
            sponge_abl_count: packed_sponge_abls.descriptors.len() as u64,
            drive_envelopes: if drive_env_descs.is_empty() {
                std::ptr::null()
            } else {
                drive_env_descs.as_ptr()
            },
            drive_envelope_count: drive_env_descs.len() as u64,
            loads: if load_descs.is_empty() {
                std::ptr::null()
            } else {
                load_descs.as_ptr()
            },
            load_count: load_descs.len() as u64,
            mech_abs_tol: 1.0e-30,
            sponge_abl_ramp_widths_m: if packed_sponge_abls.ramp_widths_m.is_empty() {
                std::ptr::null()
            } else {
                packed_sponge_abls.ramp_widths_m.as_ptr()
            },
            sponge_abl_profile_kinds: if packed_sponge_abls.profile_kinds.is_empty() {
                std::ptr::null()
            } else {
                packed_sponge_abls.profile_kinds.as_ptr()
            },
            sponge_abl_use_global_bbox: if packed_sponge_abls.use_global_bbox.is_empty() {
                std::ptr::null()
            } else {
                packed_sponge_abls.use_global_bbox.as_ptr()
            },
        };

        let mut iface_v22_descs: Vec<ffi::fullmag_fem_schoenberg_interface_v1> =
            Vec::with_capacity(mech.mechanical_interfaces.len());
        for iface in &mech.mechanical_interfaces {
            let cell_marker_a = *object_to_marker.get(&iface.object_a).ok_or_else(|| RunError {
                message: format!(
                    "FEM Schoenberg interface '{}' references unknown mechanical object '{}'",
                    iface.id, iface.object_a
                ),
            })?;
            let cell_marker_b = *object_to_marker.get(&iface.object_b).ok_or_else(|| RunError {
                message: format!(
                    "FEM Schoenberg interface '{}' references unknown mechanical object '{}'",
                    iface.id, iface.object_b
                ),
            })?;
            iface_v22_descs.push(ffi::fullmag_fem_schoenberg_interface_v1 {
                cell_marker_a,
                cell_marker_b,
                interface_facet_marker: 0,
                reserved0: 0,
                normal_lab: iface.normal_lab,
                tangent1_lab: iface.tangent1_lab,
                tangent2_lab: iface.tangent2_lab,
                k_principal_pa_per_m: iface.k_principal_pa_per_m,
                d_principal_pa_s_per_m: iface.d_principal_pa_s_per_m,
                k_lab_upper6_pa_per_m: iface.k_lab_upper6_pa_per_m,
                d_lab_upper6_pa_s_per_m: iface.d_lab_upper6_pa_s_per_m,
            });
        }

        let any_v21 = mech.use_taylor_hood_p2_p1
            || region_v21_descs.iter().any(|r| {
                r.include_barnett_gyromagnetic != 0 || r.include_shape_rotation != 0
            });
        let any_v22 = mech.kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange
            || !iface_v22_descs.is_empty();
        let any_piezo = mech.has_piezoelectricity;
        if any_piezo && any_v21 {
            return Err(RunError {
                message: "fem_piezo_with_v21_unsupported: simultaneous piezoelectricity and v2.1 Taylor-Hood/Barnett/shape-rotation mechanics cannot be configured in a single ABI call".to_string(),
            });
        }
        if any_piezo && any_v22 {
            return Err(RunError {
                message: "fem_piezo_with_v22_unsupported: simultaneous piezoelectricity and v2.2 Schoenberg/Green-Lagrange mechanics cannot be configured in a single ABI call".to_string(),
            });
        }
        let rc = if any_piezo {
            let packed_piezo = pack_fem_piezo_ext(
                mech,
                region_piezo_descs,
                &object_to_marker,
                &material_id_to_marker,
            )?;
            let piezo_ffi = packed_piezo.as_ffi();
            unsafe {
                ffi::fullmag_fem_backend_configure_mechanics_piezo_v1(
                    self.handle,
                    &desc,
                    &ext,
                    &piezo_ffi,
                )
            }
        } else if any_v22 {
            let v21 = ffi::fullmag_fem_mechanics_v21_ext_v1 {
                abi_version: ffi::FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v21_ext_v1>() as u32,
                use_taylor_hood_p2_p1: u32::from(mech.use_taylor_hood_p2_p1),
                reserved0: 0,
                region_physics: if region_v21_descs.is_empty() {
                    std::ptr::null()
                } else {
                    region_v21_descs.as_ptr()
                },
                region_physics_count: region_v21_descs.len() as u64,
            };
            let nl = mech.nonlinear_solver.clone().unwrap_or_default();
            let v22 = ffi::fullmag_fem_mechanics_v22_ext_v1 {
                abi_version: ffi::FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v22_ext_v1>() as u32,
                kinematics: match mech.kinematics {
                    fullmag_ir::ElasticKinematicsIR::SmallStrain => {
                        ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN
                    }
                    fullmag_ir::ElasticKinematicsIR::GreenLagrange => {
                        ffi::FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE
                    }
                },
                newton_max_iterations: nl.newton_max_iterations,
                load_steps: nl.load_steps,
                enable_taylor_hood_spectral: 0,
                newton_rtol: nl.newton_rtol,
                newton_atol: nl.newton_atol,
                region_kinematics: if region_v22_descs.is_empty() {
                    std::ptr::null()
                } else {
                    region_v22_descs.as_ptr()
                },
                region_kinematics_count: region_v22_descs.len() as u64,
                interfaces: if iface_v22_descs.is_empty() {
                    std::ptr::null()
                } else {
                    iface_v22_descs.as_ptr()
                },
                interface_count: iface_v22_descs.len() as u64,
            };
            unsafe {
                ffi::fullmag_fem_backend_configure_mechanics_v22_v1(
                    self.handle,
                    &desc,
                    &ext,
                    if any_v21 { &v21 } else { std::ptr::null() },
                    &v22,
                )
            }
        } else if any_v21 {
            let v21 = ffi::fullmag_fem_mechanics_v21_ext_v1 {
                abi_version: ffi::FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION,
                struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v21_ext_v1>() as u32,
                use_taylor_hood_p2_p1: u32::from(mech.use_taylor_hood_p2_p1),
                reserved0: 0,
                region_physics: if region_v21_descs.is_empty() {
                    std::ptr::null()
                } else {
                    region_v21_descs.as_ptr()
                },
                region_physics_count: region_v21_descs.len() as u64,
            };
            unsafe {
                ffi::fullmag_fem_backend_configure_mechanics_v21_v1(self.handle, &desc, &ext, &v21)
            }
        } else {
            unsafe {
                ffi::fullmag_fem_backend_configure_mechanics_ext_v1(self.handle, &desc, &ext)
            }
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM CPU mechanics configuration failed"));
        }
        self.has_cpu_mechanics = true;
        self.has_piezo_mechanics = any_piezo;
        Ok(())
    }

    pub(crate) fn get_mechanics_piezo_telemetry(
        &self,
    ) -> Result<ffi::fullmag_fem_mechanics_piezo_telemetry_v1, RunError> {
        if !self.has_cpu_mechanics {
            return Err(RunError {
                message: "FEM mechanics piezoelectric telemetry requested without active mechanics runtime"
                    .to_string(),
            });
        }
        let mut out = ffi::fullmag_fem_mechanics_piezo_telemetry_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_piezo_telemetry_v1(self.handle, &mut out)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM mechanics piezoelectric telemetry query failed"));
        }
        Ok(out)
    }

    pub(crate) fn mechanics_piezo_telemetry_provenance(
        &self,
    ) -> Result<Option<crate::types::PiezoelectricExecutionTelemetry>, RunError> {
        if !self.has_cpu_mechanics || !self.has_piezo_mechanics {
            return Ok(None);
        }
        let raw = self.get_mechanics_piezo_telemetry()?;
        if raw.piezo_active == 0 {
            return Ok(None);
        }
        Ok(Some(crate::types::PiezoelectricExecutionTelemetry {
            piezo_active: true,
            potential_order: raw.potential_order,
            potential_dofs: raw.potential_dofs,
            floating_electrode_dofs: raw.floating_electrode_dofs,
            e_elec_j: raw.e_elec_j,
            h_piezo_j: raw.h_piezo_j,
            gauss_residual_norm: raw.gauss_residual_norm,
            max_abs_phi_e_v: raw.max_abs_phi_e_v,
        }))
    }

    pub(crate) fn get_mechanics_v21_telemetry(
        &self,
    ) -> Result<ffi::fullmag_fem_mechanics_v21_telemetry_v1, RunError> {
        if !self.has_cpu_mechanics {
            return Err(RunError {
                message: "FEM mechanics v2.1 telemetry requested without active mechanics runtime"
                    .to_string(),
            });
        }
        let mut out = ffi::fullmag_fem_mechanics_v21_telemetry_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v21_telemetry_v1>() as u32,
            ..Default::default()
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_v21_telemetry_v1(self.handle, &mut out)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM mechanics v2.1 telemetry query failed"));
        }
        Ok(out)
    }

    pub(crate) fn get_mechanics_v22_telemetry(
        &self,
    ) -> Result<ffi::fullmag_fem_mechanics_v22_telemetry_v1, RunError> {
        if !self.has_cpu_mechanics {
            return Err(RunError {
                message: "FEM mechanics v2.2 telemetry requested without active mechanics runtime"
                    .to_string(),
            });
        }
        let mut out = ffi::fullmag_fem_mechanics_v22_telemetry_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v22_telemetry_v1>() as u32,
            ..Default::default()
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_v22_telemetry_v1(self.handle, &mut out)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM mechanics v2.2 telemetry query failed"));
        }
        Ok(out)
    }

    pub(crate) fn mechanics_v21_telemetry_provenance(
        &self,
    ) -> Result<Option<crate::types::FemMechanicsV21Telemetry>, RunError> {
        if !self.has_cpu_mechanics {
            return Ok(None);
        }
        let raw = self.get_mechanics_v21_telemetry()?;
        let taylor_hood_active = raw.taylor_hood_active != 0;
        let barnett_active = raw.barnett_active != 0;
        let shape_rotation_active = raw.shape_rotation_active != 0;
        if !taylor_hood_active && !barnett_active && !shape_rotation_active {
            return Ok(None);
        }
        Ok(Some(crate::types::FemMechanicsV21Telemetry {
            taylor_hood_active,
            barnett_active,
            shape_rotation_active,
            displacement_dofs: raw.displacement_dofs,
            pressure_dofs: raw.pressure_dofs,
            max_pressure_residual_rel: raw.max_pressure_residual_rel,
        }))
    }

    pub(crate) fn copy_mech_vertex_to_parent(&self) -> Result<Vec<u32>, RunError> {
        if !self.has_cpu_mechanics {
            return Err(RunError {
                message: "FEM CPU mech_vertex_to_parent requested without active mechanics runtime"
                    .to_string(),
            });
        }
        let mut count: u64 = 0;
        let rc_query = unsafe {
            ffi::fullmag_fem_backend_copy_mech_vertex_to_parent_v1(
                self.handle,
                std::ptr::null_mut(),
                0,
                &mut count,
            )
        };
        if rc_query != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM CPU mech_vertex_to_parent count query failed"));
        }
        let mut indices = vec![0u32; count as usize];
        let mut copied: u64 = 0;
        let rc_copy = unsafe {
            ffi::fullmag_fem_backend_copy_mech_vertex_to_parent_v1(
                self.handle,
                indices.as_mut_ptr(),
                indices.len() as u64,
                &mut copied,
            )
        };
        if rc_copy != ffi::FULLMAG_FEM_OK || copied != count {
            return Err(self.last_error_or("FEM CPU mech_vertex_to_parent copy failed"));
        }
        Ok(indices)
    }

    pub(crate) fn solve_coupled_magnon_polaron_ext(
        &self,
        req: &NativeCoupledMagnonPolaronRequest<'_>,
    ) -> Result<NativeCoupledMagnonPolaronResponse, RunError> {
        self.solve_coupled_magnon_polaron_with_element_fields(req, false, false)
    }

    pub(crate) fn solve_coupled_magnon_polaron_with_element_fields(
        &self,
        req: &NativeCoupledMagnonPolaronRequest<'_>,
        write_strain: bool, write_stress: bool,
    ) -> Result<NativeCoupledMagnonPolaronResponse, RunError> {
        self.solve_coupled_spectrum(req, write_strain, write_stress, None)
    }

    pub(crate) fn solve_dispersive_nep(
        &self, req: &NativeCoupledMagnonPolaronRequest<'_>,
        nep: &fullmag_ir::DispersiveNepParametersIR,
    ) -> Result<NativeCoupledMagnonPolaronResponse, RunError> {
        self.solve_coupled_spectrum(req, false, false, Some(nep))
    }

    fn solve_coupled_spectrum(
        &self, req: &NativeCoupledMagnonPolaronRequest<'_>,
        write_strain: bool, write_stress: bool,
        nep: Option<&fullmag_ir::DispersiveNepParametersIR>,
    ) -> Result<NativeCoupledMagnonPolaronResponse, RunError> {
        let distinct_nonzero_markers: Vec<u32> = req
            .mesh
            .element_markers
            .iter()
            .copied()
            .filter(|m| *m != 0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let resolve_object_marker = |object_id: &str, geometry_name: &str, fallback: u32| {
            crate::fem::magnon_polaron::spectral_object_marker(req.mesh_parts, &req.mesh.element_markers,
                &distinct_nonzero_markers, object_id, geometry_name, fallback)
        };

        let mech = req.mech;
        let mut object_to_marker: HashMap<String, u32> = HashMap::new();
        let mut material_id_to_marker: HashMap<u16, u32> = HashMap::new();
        let mut region_descs: Vec<ffi::fullmag_fem_elastic_region_desc_v1> = Vec::new();
        let mut region_v21_descs: Vec<ffi::fullmag_fem_region_v21_physics_v1> = Vec::new();
        let mut region_v22_descs: Vec<ffi::fullmag_fem_region_v22_kinematics_v1> = Vec::new();
        let mut region_piezo_descs: Vec<ffi::fullmag_fem_region_piezo_v1> = Vec::new();
        if !mech.materials_voigt_lab.is_empty() {
            for mat in &mech.materials_voigt_lab {
                let cell_marker = resolve_object_marker(
                    &mat.object_id,
                    &mat.geometry_name,
                    u32::from(mat.material_id),
                );
                object_to_marker.insert(mat.object_id.clone(), cell_marker);
                object_to_marker.insert(mat.geometry_name.clone(), cell_marker);
                material_id_to_marker.insert(mat.material_id, cell_marker);

                let c = mat.stiffness_voigt_lab_upper_pa;
                let mu_eff = (c[0] + c[6] + c[11] - c[1] - c[2] - c[7]
                    + 3.0 * (c[15] + c[18] + c[20]))
                    / 15.0;
                let (symmetry_class, b_mel) = match mat.magnetostriction_law.as_ref() {
                    Some(fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. }) => {
                        (1u32, [*b1, *b2, 0.0, 0.0])
                    }
                    Some(fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s, .. }) => {
                        let b = -3.0 * mu_eff * *lambda_s;
                        (0u32, [b, b, 0.0, 0.0])
                    }
                    Some(fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                        b1_pa,
                        b2_pa,
                        b3_pa,
                        b4_pa,
                        ..
                    }) => (2u32, [*b1_pa, *b2_pa, *b3_pa, *b4_pa]),
                    None => (1u32, [0.0; 4]),
                };
                let (eta_mass_per_s, eta_kv_voigt_upper_pa_s) = match &mat.damping {
                    fullmag_ir::MechanicalDampingIR::None => (0.0, [0.0; 21]),
                    fullmag_ir::MechanicalDampingIR::MassProportional { eta_m_per_s } => {
                        (*eta_m_per_s, [0.0; 21])
                    }
                    fullmag_ir::MechanicalDampingIR::KelvinVoigt {
                        viscosity_voigt_pa_s,
                    } => (0.0, *viscosity_voigt_pa_s),
                    fullmag_ir::MechanicalDampingIR::Rayleigh {
                        alpha_r_per_s,
                        beta_r_s,
                    } => {
                        let mut kv = [0.0; 21];
                        for k in 0..21 {
                            kv[k] = *beta_r_s * c[k];
                        }
                        (*alpha_r_per_s, kv)
                    }
                    fullmag_ir::MechanicalDampingIR::Combined {
                        eta_m_per_s,
                        viscosity_voigt_pa_s,
                    } => (*eta_m_per_s, *viscosity_voigt_pa_s),
                };
                let mut rot9 = [0.0; 9];
                for r in 0..3 {
                    for col in 0..3 {
                        rot9[r * 3 + col] = mat.crystal_rotation_so3[r][col];
                    }
                }
                region_descs.push(ffi::fullmag_fem_elastic_region_desc_v1 {
                    cell_marker,
                    symmetry_class,
                    density_kg_per_m3: mat.density_kg_m3,
                    c_voigt_upper_pa: c,
                    crystal_rotation_row_major: rot9,
                    eta_mass_per_s,
                    eta_kv_voigt_upper_pa_s,
                    b_mel_constants_pa: b_mel,
                    include_lattice_rotation: u32::from(mat.include_lattice_rotation),
                    reserved_pad: 0,
                });
                region_v21_descs.push(ffi::fullmag_fem_region_v21_physics_v1 {
                    cell_marker,
                    include_barnett_gyromagnetic: u32::from(mat.include_barnett_gyromagnetic),
                    include_shape_rotation: u32::from(mat.include_shape_rotation),
                    reserved0: 0,
                    shape_normal_lab: mat.shape_normal,
                });
                region_v22_descs.push(ffi::fullmag_fem_region_v22_kinematics_v1 {
                    cell_marker,
                    kinematics: match mat.kinematics {
                        fullmag_ir::ElasticKinematicsIR::SmallStrain => {
                            ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN
                        }
                        fullmag_ir::ElasticKinematicsIR::GreenLagrange => {
                            ffi::FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE
                        }
                    },
                    constitutive_model: match mat.constitutive_model {
                        fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff => {
                            ffi::FULLMAG_FEM_CONSTITUTIVE_SVK
                        }
                        fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean => {
                            ffi::FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN
                        }
                    },
                    reserved0: 0,
                });
                if let Some(piezo) = mat.piezoelectric.as_ref() {
                    let mut e18 = [0.0; 18];
                    for r in 0..3 {
                        for col in 0..6 {
                            e18[r * 6 + col] = piezo.e_voigt_lab_c_per_m2[r][col];
                        }
                    }
                    region_piezo_descs.push(ffi::fullmag_fem_region_piezo_v1 {
                        cell_marker,
                        piezo_active: 1,
                        e_voigt_lab_c_m2: e18,
                        epsilon_s_lab_upper: piezo.epsilon_s_lab_upper_f_per_m,
                        free_charge_density_c_m3: piezo.free_charge_density_c_per_m3,
                    });
                } else {
                    region_piezo_descs.push(ffi::fullmag_fem_region_piezo_v1 {
                        cell_marker,
                        piezo_active: 0,
                        e_voigt_lab_c_m2: [0.0; 18],
                        epsilon_s_lab_upper: [0.0; 6],
                        free_charge_density_c_m3: 0.0,
                    });
                }
            }
        } else {
            let cell_marker = distinct_nonzero_markers.first().copied().unwrap_or(1);
            let em = &mech.elastic_material;
            let mut c = [0.0; 21];
            c[0] = em.c11;
            c[1] = em.c12;
            c[2] = em.c12;
            c[6] = em.c11;
            c[7] = em.c12;
            c[11] = em.c11;
            c[15] = em.c44;
            c[18] = em.c44;
            c[20] = em.c44;
            let mu_eff = (3.0 * (em.c11 - em.c12) + 9.0 * em.c44) / 15.0;
            let (symmetry_class, b_mel) = match &mech.magnetostriction_law {
                fullmag_ir::MagnetostrictionLawIR::Cubic { b1, b2, .. } => {
                    (1u32, [*b1, *b2, 0.0, 0.0])
                }
                fullmag_ir::MagnetostrictionLawIR::Isotropic { lambda_s, .. } => {
                    let b = -3.0 * mu_eff * *lambda_s;
                    (0u32, [b, b, 0.0, 0.0])
                }
                fullmag_ir::MagnetostrictionLawIR::Hexagonal {
                    b1_pa,
                    b2_pa,
                    b3_pa,
                    b4_pa,
                    ..
                } => (2u32, [*b1_pa, *b2_pa, *b3_pa, *b4_pa]),
            };
            region_descs.push(ffi::fullmag_fem_elastic_region_desc_v1 {
                cell_marker,
                symmetry_class,
                density_kg_per_m3: em.density,
                c_voigt_upper_pa: c,
                crystal_rotation_row_major: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                eta_mass_per_s: em.mechanical_damping.unwrap_or(0.0),
                eta_kv_voigt_upper_pa_s: [0.0; 21],
                b_mel_constants_pa: b_mel,
                include_lattice_rotation: 0,
                reserved_pad: 0,
            });
            region_v21_descs.push(ffi::fullmag_fem_region_v21_physics_v1 {
                cell_marker,
                include_barnett_gyromagnetic: 0,
                include_shape_rotation: 0,
                reserved0: 0,
                shape_normal_lab: [0.0, 0.0, 1.0],
            });
            region_v22_descs.push(ffi::fullmag_fem_region_v22_kinematics_v1 {
                cell_marker,
                kinematics: ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN,
                constitutive_model: ffi::FULLMAG_FEM_CONSTITUTIVE_SVK,
                reserved0: 0,
            });
        }

        let encode_surface_marker =
            |raw_surface: &str, default_owner: Option<&str>| -> Result<u32, RunError> {
                let (owner_opt, sel) =
                    fullmag_ir::parse_mechanical_surface_spec(raw_surface).map_err(|msg| {
                        RunError {
                            message: format!("FEM spectral mechanics surface parse failed: {msg}"),
                        }
                    })?;
                let mut mask: u32 = 0;
                for (i, &enabled) in sel.faces.iter().enumerate() {
                    if enabled {
                        mask |= 1u32 << i;
                    }
                }
                if sel.all_exterior {
                    mask |= 1u32 << 6;
                }
                let owner_marker = match owner_opt.or(default_owner) {
                    Some(owner) => object_to_marker.get(owner).copied()
                        .filter(|&marker| marker > 0 && marker <= u16::MAX as u32)
                        .ok_or_else(|| RunError {
                            message: format!("FEM surface owner '{owner}' has no encodable material marker"),
                        })?,
                    None => 0,
                };
                Ok(mask | (owner_marker << 16))
            };

        let mut bc_descs: Vec<ffi::fullmag_fem_mech_bc_desc_v1> = Vec::new();
        for bc in &mech.boundary_conditions {
            match bc {
                fullmag_ir::MechanicalBoundaryConditionIR::TractionFree { .. } => {}
                fullmag_ir::MechanicalBoundaryConditionIR::Clamped { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 1,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::PrescribedDisplacement { surface, u } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 1,
                        value_xyz: *u,
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::RollerSymmetry { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 2,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::PrescribedTraction { surface, t } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 3,
                        value_xyz: *t,
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface } => {
                    bc_descs.push(ffi::fullmag_fem_mech_bc_desc_v1 {
                        facet_marker: encode_surface_marker(surface, None)?,
                        bc_kind: 4,
                        value_xyz: [0.0; 3],
                        pml_width_m: 0.0,
                        pml_target_reflection: 0.0,
                        pml_f0_hz: 0.0,
                        waveform_drive_index: 0,
                        reserved_pad: 0,
                    });
                }
                fullmag_ir::MechanicalBoundaryConditionIR::AdeCfsPml {
                    faces,
                    width_m,
                    target_reflection,
                    f0_hz,
                } => {
                    bc_descs.extend(pack_fem_pml_faces(
                        faces, *width_m, *target_reflection, *f0_hz,
                        |face| encode_surface_marker(face, None),
                    )?);
                }
                fullmag_ir::MechanicalBoundaryConditionIR::Periodic { .. } => {}
            }
        }

        if !mech.absorbing_boundaries.is_empty() {
            return Err(RunError {
                message: "Coupled FEM magnon-polaron spectral solver does not yet support SpongeAbl / \
                          absorbing_boundaries layers in the frequency-domain pencil"
                    .to_string(),
            });
        }

        // Pack frequency-domain acoustic drives:
        //   - HarmonicSurfaceTraction (drive_kind = 3): complex phasor Re/Im
        //   - IdtSurfaceTraction      (drive_kind = 1): spatial k_idt, phase_rad, aperture_m, center_m, finger_pairs, pitch_m
        //   - PicosecondLaserStrain: time-domain pulsed drive -> fail closed in frequency-domain spectral solver!
        let mut drive_descs: Vec<ffi::fullmag_fem_acoustic_drive_desc_v1> = Vec::new();
        for resolved_drive in &mech.acoustic_drives {
            match &resolved_drive.drive {
                fullmag_ir::AcousticDriveIR::HarmonicSurfaceTraction {
                    object_id,
                    surface,
                    traction_phasor_pa,
                    ..
                } => {
                    drive_descs.push(ffi::fullmag_fem_acoustic_drive_desc_v1 {
                        drive_kind: 3,
                        target_marker: encode_surface_marker(surface, Some(object_id.as_str()))?,
                        geometry_params: [
                            traction_phasor_pa[0][0],
                            traction_phasor_pa[1][0],
                            traction_phasor_pa[2][0],
                            traction_phasor_pa[0][1],
                            traction_phasor_pa[1][1],
                            traction_phasor_pa[2][1],
                            0.0,
                            0.0,
                        ],
                        waveform_params: [0.0; 8],
                    });
                }
                fullmag_ir::AcousticDriveIR::IdtSurfaceTraction {
                    object_id,
                    surface,
                    center_m,
                    direction,
                    pitch_m,
                    finger_pairs,
                    aperture_m,
                    traction_amplitude_pa,
                    phase_rad,
                    ..
                } => {
                    let d_norm = (direction[0] * direction[0]
                        + direction[1] * direction[1]
                        + direction[2] * direction[2])
                    .sqrt();
                    if !(*pitch_m > 0.0) || !(d_norm > 0.0) {
                        return Err(RunError {
                            message: "IdtSurfaceTraction requires finite positive pitch_m and non-zero direction"
                                .to_string(),
                        });
                    }
                    let k_mag = 2.0 * std::f64::consts::PI / *pitch_m;
                    let k_idt = [
                        k_mag * direction[0] / d_norm,
                        k_mag * direction[1] / d_norm,
                        k_mag * direction[2] / d_norm,
                    ];
                    drive_descs.push(ffi::fullmag_fem_acoustic_drive_desc_v1 {
                        drive_kind: 1,
                        target_marker: encode_surface_marker(surface, Some(object_id.as_str()))?,
                        geometry_params: [
                            traction_amplitude_pa[0],
                            traction_amplitude_pa[1],
                            traction_amplitude_pa[2],
                            k_idt[0],
                            k_idt[1],
                            k_idt[2],
                            *phase_rad,
                            *aperture_m,
                        ],
                        waveform_params: [
                            center_m[0],
                            center_m[1],
                            center_m[2],
                            *finger_pairs as f64,
                            *pitch_m,
                            0.0,
                            0.0,
                            0.0,
                        ],
                    });
                }
                fullmag_ir::AcousticDriveIR::PicosecondLaserStrain { drive_id, .. } => {
                    return Err(RunError {
                        message: format!(
                            "Coupled FEM frequency-domain spectral solver does not support time-domain \
                             PicosecondLaserStrain acoustic drive '{drive_id}'; use HarmonicSurfaceTraction \
                             or IdtSurfaceTraction"
                        ),
                    });
                }
            }
        }

        let mech_desc = ffi::fullmag_fem_mechanics_desc_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_desc_v1>() as u32,
            mode: 3, // Elastodynamic coupled spectral
            displacement_order: mech.displacement_order.clamp(1, 2),
            time_scheme: 1,
            linear_solver_policy: if req.use_gpu { 1 } else { 2 },
            rho_inf: mech.rho_inf.unwrap_or(0.8),
            mech_rel_tol: mech.picard_tolerance.unwrap_or(1e-10),
            dt_refactor_min_ratio: 0.80,
            dt_refactor_max_ratio: 1.25,
            max_frozen_pcg_iters: 12,
            strong_coupling_corrector: 1,
            thermal_temperature_k: 0.0,
            thermal_rng_seed: 0,
            regions: region_descs.as_ptr(),
            region_count: region_descs.len() as u64,
            boundary_conditions: if bc_descs.is_empty() {
                std::ptr::null()
            } else {
                bc_descs.as_ptr()
            },
            boundary_condition_count: bc_descs.len() as u64,
            acoustic_drives: if drive_descs.is_empty() {
                std::ptr::null()
            } else {
                drive_descs.as_ptr()
            },
            acoustic_drive_count: drive_descs.len() as u64,
        };

        let k_flat: Vec<f64> = req
            .k_vectors_rad_per_m
            .iter()
            .flat_map(|k| k.iter().copied())
            .collect();
        let is_driven = !req.frequencies_hz.is_empty();
        let n_items = if is_driven {
            req.frequencies_hz.len()
        } else {
            req.k_vectors_rad_per_m.len().max(1) * (req.requested_mode_count.max(1) as usize)
        };
        let n_parent = req.mesh.nodes.len();
        let stride_doubles = 10 * n_parent;

        let tensor_len = if write_strain || write_stress {
            if !is_driven { return Err(RunError { message: "Element tensor fields require a driven FEM sweep".into() }); }
            n_items.checked_mul(req.mesh.cells.len()).and_then(|n| n.checked_mul(12))
                .filter(|&n| n <= isize::MAX as usize / std::mem::size_of::<f64>())
                .ok_or_else(|| RunError { message: "FEM harmonic element tensor buffer exceeds the address space".into() })?
        } else { 0 };
        let mut strain_complex = write_strain.then(|| vec![0.0; tensor_len]);
        let mut stress_complex = write_stress.then(|| vec![0.0; tensor_len]);

        if nep.is_some() && n_items.checked_mul(stride_doubles)
            .is_none_or(|values| values > (128 * 1024 * 1024) / size_of::<f64>())
        {
            return Err(RunError { message: "FEM dispersive NEP mode buffers exceed 128 MiB".into() });
        }
        // A missing ABI write must not become a perfect residual or zero decay.
        let unset = if nep.is_some() { f64::NAN } else { 0.0 };
        let mut out_omega_re = vec![unset; n_items];
        let mut out_omega_im = vec![unset; n_items];
        let mut out_chi_ph = vec![0.0_f64; n_items];
        let mut out_max_res = vec![unset; n_items];
        let mut out_modes_q_u = vec![0.0_f64; n_items * stride_doubles];
        let mut out_absorbed = vec![0.0_f64; n_items];
        let mut out_disp_amp = vec![0.0_f64; n_items];
        let mut out_mean_u = vec![0.0_f64; 6 * n_items];
        let mut out_mode_count_found: u32 = 0;

        let mp_desc = ffi::fullmag_fem_magnon_polaron_desc_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_magnon_polaron_desc_v1>() as u32,
            backend_handle: self.handle,
            mechanics: &mech_desc,
            m0_nodal_soa: req.m0_nodal_soa.as_ptr(),
            u0_mech_nodal: req.u0_nodal.as_ptr(),
            k_vectors_rad_per_m: if k_flat.is_empty() {
                std::ptr::null()
            } else {
                k_flat.as_ptr()
            },
            frequencies_hz: if req.frequencies_hz.is_empty() {
                std::ptr::null()
            } else {
                req.frequencies_hz.as_ptr()
            },
            target_omega_rad_s: req.target_omega_rad_s,
            modal_residual_tol: req.modal_residual_tol,
            k_point_count: req.k_vectors_rad_per_m.len() as u32,
            freq_count: req.frequencies_hz.len() as u32,
            requested_mode_count: req.requested_mode_count,
            waveguide_2p5d_axis_z: u32::from(req.waveguide_2p5d_axis_z),
        };
        let mut susceptibility = if req.susceptibility {
            vec![[f64::NAN; 22]; req.frequencies_hz.len()]
        } else { Vec::new() };
        let mp_base = ffi::fullmag_fem_magnon_polaron_ext_v1 {
            abi_version: ffi::FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_magnon_polaron_ext_v1>() as u32,
            include_damping: u32::from(req.include_damping),
            use_gpu: u32::from(req.use_gpu),
            use_sylvester_inertia: u32::from(req.use_sylvester_inertia),
            periodic_axis_mask: req.periodic_axis_mask,
            u0_value_count: req.u0_nodal.len() as u64,
            omega_min_rad_s: req.omega_min_rad_s,
            omega_max_rad_s: req.omega_max_rad_s,
            h_rf_re_a_m: req.h_rf_re_a_m,
            h_rf_im_a_m: req.h_rf_im_a_m,
            out_absorbed_power_w: out_absorbed.as_mut_ptr(),
            out_disp_amplitude_m: out_disp_amp.as_mut_ptr(),
            out_mean_delta_u_re_im: out_mean_u.as_mut_ptr(),
            out_mode_count_found: &mut out_mode_count_found,
        };
        let mp_ext = ffi::fullmag_fem_magnon_polaron_ext_susceptibility_v1::with_output(mp_base, &mut susceptibility);
        let mut mp_out = ffi::fullmag_fem_magnon_polaron_result_v1 {
            out_omega_re_rad_s: out_omega_re.as_mut_ptr(),
            out_omega_im_rad_s: out_omega_im.as_mut_ptr(),
            out_hybridization_chi_ph: out_chi_ph.as_mut_ptr(),
            out_max_block_residual: out_max_res.as_mut_ptr(),
            out_modes_q_u_re_im: out_modes_q_u.as_mut_ptr(),
        };

        let mut max_pivots = -2;
        let mut branch_ids = if is_driven { Vec::new() } else { vec![u32::MAX; n_items] };
        let mut tracking_omega_ref_rad_s = 0.0;
        let mut iface_v22_descs: Vec<ffi::fullmag_fem_schoenberg_interface_v1> =
            Vec::with_capacity(mech.mechanical_interfaces.len());
        for iface in &mech.mechanical_interfaces {
            let cell_marker_a = *object_to_marker.get(&iface.object_a).ok_or_else(|| RunError {
                message: format!(
                    "FEM spectral Schoenberg interface '{}' references unknown mechanical object '{}'",
                    iface.id, iface.object_a
                ),
            })?;
            let cell_marker_b = *object_to_marker.get(&iface.object_b).ok_or_else(|| RunError {
                message: format!(
                    "FEM spectral Schoenberg interface '{}' references unknown mechanical object '{}'",
                    iface.id, iface.object_b
                ),
            })?;
            iface_v22_descs.push(ffi::fullmag_fem_schoenberg_interface_v1 {
                cell_marker_a,
                cell_marker_b,
                interface_facet_marker: 0,
                reserved0: 0,
                normal_lab: iface.normal_lab,
                tangent1_lab: iface.tangent1_lab,
                tangent2_lab: iface.tangent2_lab,
                k_principal_pa_per_m: iface.k_principal_pa_per_m,
                d_principal_pa_s_per_m: iface.d_principal_pa_s_per_m,
                k_lab_upper6_pa_per_m: iface.k_lab_upper6_pa_per_m,
                d_lab_upper6_pa_s_per_m: iface.d_lab_upper6_pa_s_per_m,
            });
        }

        let any_v21 = mech.use_taylor_hood_p2_p1
            || region_v21_descs.iter().any(|r| {
                r.include_barnett_gyromagnetic != 0 || r.include_shape_rotation != 0
            });
        let any_v22 = mech.use_taylor_hood_p2_p1 || !iface_v22_descs.is_empty();
        let any_piezo = mech.has_piezoelectricity;
        if any_piezo && any_v21 {
            return Err(RunError {
                message: "fem_coupled_spectral_piezo_with_v21_unsupported: simultaneous piezoelectricity and v2.1 Taylor-Hood/Barnett/shape-rotation spectral solve is unsupported".to_string(),
            });
        }
        if any_piezo && any_v22 {
            return Err(RunError {
                message: "fem_coupled_spectral_piezo_with_v22_unsupported: simultaneous piezoelectricity and v2.2 Taylor-Hood/Schoenberg spectral solve is unsupported".to_string(),
            });
        }
        let mut phi_e_complex = if any_piezo {
            let phi_len = n_items
                .checked_mul(n_parent)
                .and_then(|n| n.checked_mul(2))
                .filter(|&n| n <= isize::MAX as usize / std::mem::size_of::<f64>())
                .ok_or_else(|| RunError {
                    message: "FEM spectral piezoelectric potential buffer exceeds address space"
                        .to_string(),
                })?;
            Some(vec![0.0_f64; phi_len])
        } else {
            None
        };
        let v21 = ffi::fullmag_fem_mechanics_v21_ext_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v21_ext_v1>() as u32,
            use_taylor_hood_p2_p1: u32::from(mech.use_taylor_hood_p2_p1),
            reserved0: 0,
            region_physics: if region_v21_descs.is_empty() {
                std::ptr::null()
            } else {
                region_v21_descs.as_ptr()
            },
            region_physics_count: region_v21_descs.len() as u64,
        };
        let nl = mech.nonlinear_solver.clone().unwrap_or_default();
        let v22 = ffi::fullmag_fem_mechanics_v22_ext_v1 {
            abi_version: ffi::FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_mechanics_v22_ext_v1>() as u32,
            kinematics: ffi::FULLMAG_FEM_KINEMATICS_SMALL_STRAIN,
            newton_max_iterations: nl.newton_max_iterations,
            load_steps: nl.load_steps,
            enable_taylor_hood_spectral: u32::from(mech.use_taylor_hood_p2_p1),
            newton_rtol: nl.newton_rtol,
            newton_atol: nl.newton_atol,
            region_kinematics: if region_v22_descs.is_empty() {
                std::ptr::null()
            } else {
                region_v22_descs.as_ptr()
            },
            region_kinematics_count: region_v22_descs.len() as u64,
            interfaces: if iface_v22_descs.is_empty() {
                std::ptr::null()
            } else {
                iface_v22_descs.as_ptr()
            },
            interface_count: iface_v22_descs.len() as u64,
        };
        let mut nep_modes = if nep.is_some() {
            vec![ffi::fullmag_fem_dispersive_nep_mode_certificate_v1 {
                backward_error: f64::NAN,
                acoustic_backward_error: f64::NAN,
                ..Default::default()
            }; n_items]
        } else {
            Vec::new()
        };
        let nep_mode_capacity = nep_modes.len() as u64;
        let nep_modes_ptr = nep_modes.as_mut_ptr();
        let mut nep_cert = ffi::fullmag_fem_dispersive_nep_certificate_v1 {
            abi_version: ffi::FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION,
            struct_size: size_of::<ffi::fullmag_fem_dispersive_nep_certificate_v1>() as u32,
            mode_capacity: nep_mode_capacity,
            modes: nep_modes_ptr,
            modes_written: 0,
            candidates_found: 0,
            candidates_rejected: 0,
            reserved: 0,
            equilibrium_max_torque_apm: f64::NAN,
            equilibrium_rms_torque_apm: f64::NAN,
            equilibrium_rms_relative_torque: f64::NAN,
        };
        let rc = if let Some(nep) = nep {
            if any_piezo || is_driven || req.use_gpu {
                return Err(RunError { message: "FEM dispersive NEP requires a passive nonpiezoelectric CPU pencil".into() });
            }
            let options = ffi::fullmag_fem_dispersive_nep_options_v1 {
                abi_version: ffi::FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION,
                struct_size: size_of::<ffi::fullmag_fem_dispersive_nep_options_v1>() as u32,
                frequency_min_hz: nep.frequency_min_hz,
                frequency_max_hz: nep.frequency_max_hz,
                backward_error_tol: nep.backward_error_tol,
                min_magnetic_participation: nep.min_magnetic_participation,
                max_candidates: nep.max_candidates,
                reserved: 0,
            };
            unsafe {
                ffi::fullmag_fem_solve_dispersive_nep_v1(
                    &mp_desc, &mp_ext.base,
                    if any_v21 { &v21 } else { std::ptr::null() },
                    if any_v22 { &v22 } else { std::ptr::null() },
                    &options, &mut mp_out, &mut nep_cert,
                )
            }
        } else if any_piezo {
            let packed_piezo = pack_fem_piezo_ext(
                mech,
                region_piezo_descs,
                &object_to_marker,
                &material_id_to_marker,
            )?;
            let piezo_ffi = packed_piezo.as_ffi();
            let phi_len = phi_e_complex.as_ref().map_or(0u64, |v| v.len() as u64);
            unsafe {
                ffi::fullmag_fem_solve_coupled_magnon_polaron_piezo_v1(
                    &mp_desc,
                    &mp_ext.base,
                    &piezo_ffi,
                    &mut mp_out,
                    &mut max_pivots,
                    if is_driven { std::ptr::null_mut() } else { branch_ids.as_mut_ptr() },
                    branch_ids.len() as u64,
                    if is_driven { std::ptr::null_mut() } else { &mut tracking_omega_ref_rad_s },
                    phi_e_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    phi_len,
                    strain_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    stress_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    tensor_len as u64,
                )
            }
        } else if any_v22 {
            unsafe {
                ffi::fullmag_fem_solve_coupled_magnon_polaron_v22_v1(
                    &mp_desc,
                    &mp_ext.base,
                    if any_v21 { &v21 } else { std::ptr::null() },
                    &v22,
                    &mut mp_out,
                    &mut max_pivots,
                    if is_driven { std::ptr::null_mut() } else { branch_ids.as_mut_ptr() },
                    branch_ids.len() as u64,
                    if is_driven { std::ptr::null_mut() } else { &mut tracking_omega_ref_rad_s },
                    strain_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    stress_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    tensor_len as u64,
                )
            }
        } else if any_v21 {
            unsafe {
                ffi::fullmag_fem_solve_coupled_magnon_polaron_v21_v1(
                    &mp_desc,
                    &mp_ext.base,
                    &v21,
                    &mut mp_out,
                    &mut max_pivots,
                    if is_driven { std::ptr::null_mut() } else { branch_ids.as_mut_ptr() },
                    branch_ids.len() as u64,
                    if is_driven { std::ptr::null_mut() } else { &mut tracking_omega_ref_rad_s },
                    strain_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    stress_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    tensor_len as u64,
                )
            }
        } else {
            unsafe {
                ffi::fullmag_fem_solve_coupled_magnon_polaron_tensors_v1(
                    &mp_desc,
                    &mp_ext.base,
                    &mut mp_out,
                    &mut max_pivots,
                    if is_driven { std::ptr::null_mut() } else { branch_ids.as_mut_ptr() },
                    branch_ids.len() as u64,
                    if is_driven { std::ptr::null_mut() } else { &mut tracking_omega_ref_rad_s },
                    strain_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    stress_complex.as_mut().map_or(std::ptr::null_mut(), |v| v.as_mut_ptr()),
                    tensor_len as u64,
                )
            }
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Coupled FEM magnon-polaron solve failed"));
        }
        let dispersive_nep = if nep.is_some() {
            let count = nep_cert.modes_written as usize;
            if !nep_certificate_header_matches(&nep_cert, nep_modes_ptr, nep_mode_capacity)
                || count > nep_modes.len()
                || out_mode_count_found != nep_cert.modes_written
                || nep_cert.candidates_found.checked_sub(nep_cert.candidates_rejected)
                    != Some(nep_cert.modes_written)
            {
                return Err(RunError { message: "FEM returned inconsistent dispersive NEP candidate counts".into() });
            }
            nep_modes.truncate(count);
            Some(NativeDispersiveNepCertificate {
                modes: nep_modes,
                candidates_found: nep_cert.candidates_found,
                candidates_rejected: nep_cert.candidates_rejected,
                equilibrium_max_torque_apm: nep_cert.equilibrium_max_torque_apm,
                equilibrium_rms_torque_apm: nep_cert.equilibrium_rms_torque_apm,
                equilibrium_rms_relative_torque: nep_cert.equilibrium_rms_relative_torque,
            })
        } else {
            None
        };
        Ok(NativeCoupledMagnonPolaronResponse {
            dispersive_nep,
            omega_re_rad_s: out_omega_re,
            omega_im_rad_s: out_omega_im,
            hybridization_chi_ph: out_chi_ph,
            max_block_residual: out_max_res,
            susceptibility,
            absorbed_power_w: out_absorbed,
            disp_amplitude_m: out_disp_amp,
            mean_delta_u_re_im: out_mean_u,
            modes_q_u_re_im: out_modes_q_u,
            phi_e_complex,
            strain_complex,
            stress_complex,
            branch_ids,
            tracking_omega_ref_rad_s,
            stride_doubles,
            mode_count_found: out_mode_count_found,
            measured_cudss_pivots: u32::try_from(max_pivots).ok(),
            cudss_pivot_status: match max_pivots {
                -2 => "not_applicable",
                -1 => "unsupported",
                _ => "measured",
            },
        })
    }

    fn apply_mechanics_energies_to_step_stats(
        &self,
        raw_e_mel: f64,
        step_stats: &mut StepStats,
    ) -> Result<(), RunError> {
        step_stats.e_mel = raw_e_mel;
        if !self.has_cpu_mechanics {
            return Ok(());
        }
        let mut energies = ffi::fullmag_fem_mechanics_energies_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_energies_v1(self.handle, &mut energies)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM CPU mechanics energy query failed"));
        }
        if energies.active != 0 {
            step_stats.e_el = energies.e_el_j;
            step_stats.e_kin_el = energies.e_kin_el_j;
            step_stats.e_mel = energies.e_mel_j;
            step_stats.elastic_residual_norm = energies.elastic_residual_norm;
            let mut relax_type: i32 = 0;
            let rc_amg = unsafe {
                ffi::fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1(
                    self.handle,
                    &mut relax_type,
                )
            };
            if rc_amg == ffi::FULLMAG_FEM_OK {
                step_stats.mech_amg_coarse_relax_type = relax_type;
            }
            let mut max_pcg: u32 = 0;
            let mut dt_refactors: u32 = 0;
            let mut max_rel_res: f64 = 0.0;
            let rc_stats = unsafe {
                ffi::fullmag_fem_backend_get_mechanics_solver_stats_v1(
                    self.handle,
                    &mut max_pcg,
                    &mut dt_refactors,
                    &mut max_rel_res,
                )
            };
            if rc_stats == ffi::FULLMAG_FEM_OK {
                step_stats.mech_max_pcg_iters = max_pcg;
                step_stats.mech_dt_refactor_count = dt_refactors;
            }
            if self.has_piezo_mechanics {
                let piezo_tel = self.get_mechanics_piezo_telemetry()?;
                if piezo_tel.piezo_active != 0 {
                    step_stats.e_elec = piezo_tel.e_elec_j;
                    step_stats.h_piezo = piezo_tel.h_piezo_j;
                    step_stats.gauss_residual_norm = piezo_tel.gauss_residual_norm;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn populate_mechanics_step_stats(
        &self,
        step_stats: &mut StepStats,
    ) -> Result<(), RunError> {
        self.apply_mechanics_energies_to_step_stats(0.0, step_stats)
    }

    pub(crate) fn solve_mech_quasistatic(&mut self, time_s: f64) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_solve_mech_quasistatic_v1(self.handle, time_s) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM pure-elastic quasistatic solve failed"));
        }
        Ok(())
    }

    pub(crate) fn step_mech_only(
        &mut self,
        start_time_s: f64,
        dt_s: f64,
    ) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fem_backend_step_mech_only_v1(self.handle, start_time_s, dt_s)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM pure-elastic elastodynamics step failed"));
        }
        Ok(())
    }

    pub(crate) fn mechanics_resolved_linear_solver(&self) -> Result<Option<String>, RunError> {
        if !self.has_cpu_mechanics {
            return Ok(None);
        }
        let mut buf = [0u8; 128];
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_resolved_solver_v1(
                self.handle,
                buf.as_mut_ptr() as *mut std::ffi::c_char,
                buf.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM mechanics resolved linear solver query failed"));
        }
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let text = String::from_utf8_lossy(&buf[..end]).trim().to_string();
        if text.is_empty() {
            Ok(None)
        } else {
            Ok(Some(text))
        }
    }

    pub(crate) fn copy_mechanics_field_snapshot(
        &self,
        name: &str,
        step: u64,
        time: f64,
        solver_dt: f64,
    ) -> Result<crate::types::FieldSnapshot, RunError> {
        if !self.has_cpu_mechanics {
            return Err(RunError {
                message: format!(
                    "FEM CPU mechanics field snapshot '{name}' requested without active mechanics runtime"
                ),
            });
        }
        let mut energies = ffi::fullmag_fem_mechanics_energies_v1::default();
        let rc_e = unsafe {
            ffi::fullmag_fem_backend_get_mechanics_energies_v1(self.handle, &mut energies)
        };
        if rc_e != ffi::FULLMAG_FEM_OK || energies.active == 0 {
            return Err(self.last_error_or("FEM CPU mechanics energy/count query failed"));
        }
        let n_mech = energies.mech_vertex_count as usize;
        let v2p = self.copy_mech_vertex_to_parent()?;
        if v2p.len() != n_mech {
            return Err(RunError {
                message: format!(
                    "FEM CPU mechanics submesh vertex count mismatch: energies reports {n_mech}, mech_vertex_to_parent reports {}",
                    v2p.len()
                ),
            });
        }
        let (field_kind, comps, order) = match name {
            "u" => (0u32, 3usize, "xyz"),
            "u_dot" => (1u32, 3usize, "xyz"),
            "eps" => (2u32, 6usize, "xx,yy,zz,yz,xz,xy"),
            "sigma" => (3u32, 6usize, "xx,yy,zz,yz,xz,xy"),
            "eden_el" => (4u32, 1usize, "scalar"),
            "eden_mel" => (5u32, 1usize, "scalar"),
            "eden_kin_el" => (6u32, 1usize, "scalar"),
            "omega_rot" => (7u32, 3usize, "yz,xz,xy"),
            "sigma_rot" => (8u32, 3usize, "yz,xz,xy"),
            "pressure" => (9u32, 1usize, "scalar"),
            "omega_lat_dot" => (10u32, 3usize, "xyz"),
            "sigma_edh" => (11u32, 3usize, "yz,xz,xy"),
            "gl_strain" => (12u32, 6usize, "xx,yy,zz,yz,xz,xy"),
            "pk2_stress" => (13u32, 6usize, "xx,yy,zz,yz,xz,xy"),
            "pk1_stress" => (14u32, 9usize, "xx,xy,xz,yx,yy,yz,zx,zy,zz"),
            "phi_e" => (ffi::FULLMAG_FEM_MECH_FIELD_PHI_E, 1usize, "scalar"),
            "e_field" => (ffi::FULLMAG_FEM_MECH_FIELD_E_FIELD, 3usize, "xyz"),
            "d_field" => (ffi::FULLMAG_FEM_MECH_FIELD_D_FIELD, 3usize, "xyz"),
            other => {
                return Err(RunError {
                    message: format!("unsupported FEM CPU mechanics field snapshot '{other}'"),
                });
            }
        };
        let mut values = vec![0.0_f64; n_mech * comps];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_mechanics_field_f64_v1(
                self.handle,
                field_kind,
                values.as_mut_ptr(),
                values.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or(&format!(
                "FEM CPU copy_mechanics_field '{name}' failed"
            )));
        }
        Ok(crate::types::FieldSnapshot {
            name: name.to_string(),
            step,
            time,
            solver_dt,
            component_count: comps as u8,
            component_order: order.to_string(),
            location: "node".to_string(),
            scope: "mech_submesh".to_string(),
            revision: step.saturating_add(1),
            values,
        })
    }

    pub fn set_interrupt_signal(&mut self, signal: Option<&AtomicBool>) -> Result<(), RunError> {
        let (poll_fn, user_data) = signal.map_or((None, std::ptr::null_mut()), |flag| {
            (
                Some(Self::poll_atomic_interrupt_flag as unsafe extern "C" fn(*mut c_void) -> i32),
                flag as *const AtomicBool as *mut c_void,
            )
        });
        let rc =
            unsafe { ffi::fullmag_fem_backend_set_interrupt_poll(self.handle, poll_fn, user_data) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU set_interrupt_signal failed"));
        }
        Ok(())
    }

    pub fn set_step_profile(&mut self, enabled: bool) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fem_backend_set_step_profile(self.handle, if enabled { 1 } else { 0 })
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU set_step_profile failed"));
        }
        Ok(())
    }

    fn transfer_audit(&self) -> Result<ffi::fullmag_fem_transfer_audit, RunError> {
        let mut audit = ffi::fullmag_fem_transfer_audit {
            h2d_bytes: 0,
            d2h_bytes: 0,
            host_read_count: 0,
            host_write_count: 0,
            host_read_write_count: 0,
            hot_loop_h2d_bytes: 0,
            hot_loop_d2h_bytes: 0,
            hot_loop_host_read_count: 0,
            hot_loop_host_write_count: 0,
            hot_loop_host_read_write_count: 0,
            hot_loop_host_sync_count: 0,
            hot_loop_exchange_h2d_bytes: 0,
            hot_loop_exchange_d2h_bytes: 0,
            hot_loop_exchange_host_sync_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
            hot_loop_control_scalar_d2h_bytes: 0,
            hot_loop_control_scalar_host_sync_count: 0,
        };
        let rc = unsafe { ffi::fullmag_fem_backend_get_transfer_audit(self.handle, &mut audit) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU transfer audit read failed"));
        }
        Ok(audit)
    }

    fn gpu_demag_amg_coarse_relax_type(&self) -> Result<Option<i32>, RunError> {
        let mut coarse_relax_type = -1;
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1(
                self.handle,
                &mut coarse_relax_type,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU AMG coarse-cycle policy query failed"));
        }
        match coarse_relax_type {
            -1 => Ok(None),
            value if value >= 0 => Ok(Some(value)),
            value => Err(RunError {
                message: format!("FEM GPU AMG coarse-cycle policy returned invalid type {value}"),
            }),
        }
    }

    /// Linear-solver realization of the initialized device GPU demag workspace:
    /// `hypre_krylov`, `cudss_direct`, `cudss_fp32_refined`, or `None` when unavailable.
    pub(crate) fn gpu_demag_linear_solver(&self) -> Result<Option<&'static str>, RunError> {
        let mut linear_solver = ffi::FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE;
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_gpu_demag_linear_solver_v1(
                self.handle,
                &mut linear_solver,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU demag linear-solver query failed"));
        }
        runtime_info::gpu_demag_linear_solver_name(linear_solver)
    }

    /// Full linear-solver strategy, resolution, fallback reason, and VRAM
    /// budget provenance of the initialized device GPU demag workspace.
    pub(crate) fn gpu_demag_linear_solver_provenance(
        &self,
    ) -> Result<NativeFemGpuDemagLinearSolverProvenance, RunError> {
        let mut raw = ffi::fullmag_fem_gpu_demag_linear_solver_provenance_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1(
                self.handle as *const _,
                &mut raw,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU demag linear-solver provenance query failed"));
        }
        NativeFemGpuDemagLinearSolverProvenance::from_ffi(raw)
    }

    /// Runtime resolution and certification status of the native GPU
    /// projected-gradient BB exchange-mass preconditioner.
    pub(crate) fn gpu_bb_preconditioner_status(
        &self,
    ) -> Result<NativeFemGpuBbPreconditionerStatus, RunError> {
        let mut raw = ffi::fullmag_fem_gpu_bb_preconditioner_status {
            abi_version: ffi::FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_gpu_bb_preconditioner_status>()
                as u32,
            requested_policy: 0,
            resolved_enabled: 0,
            last_iterations: 0,
            last_relative_residual: 0.0,
            solver_kind: std::ptr::null(),
            preconditioner_kind: std::ptr::null(),
            fallback_reason: std::ptr::null(),
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_gpu_bb_preconditioner_status(
                self.handle as *const _,
                &mut raw,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU BB preconditioner status query failed"));
        }
        if raw.abi_version != ffi::FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION
            || raw.struct_size
                != std::mem::size_of::<ffi::fullmag_fem_gpu_bb_preconditioner_status>() as u32
        {
            return Err(RunError {
                message: format!(
                    "FEM GPU BB preconditioner status ABI mismatch (version={}, size={})",
                    raw.abi_version, raw.struct_size
                ),
            });
        }
        let requested_policy = match raw.requested_policy {
            0 => "auto",
            1 => "none",
            2 => "exchange_mass",
            other => {
                return Err(RunError {
                    message: format!(
                        "FEM GPU BB preconditioner status returned unknown policy {other}"
                    ),
                });
            }
        };
        let read_c_str = |ptr: *const std::os::raw::c_char, fallback: &str| -> String {
            if ptr.is_null() {
                fallback.to_string()
            } else {
                unsafe { std::ffi::CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned()
            }
        };
        let solver_kind = read_c_str(raw.solver_kind, "not_used");
        let preconditioner_kind = read_c_str(raw.preconditioner_kind, "not_used");
        let fallback_reason_raw = read_c_str(raw.fallback_reason, "");
        let fallback_reason = (!fallback_reason_raw.is_empty()).then_some(fallback_reason_raw);
        Ok(NativeFemGpuBbPreconditionerStatus {
            requested_policy,
            resolved_enabled: raw.resolved_enabled != 0,
            last_iterations: raw.last_iterations,
            last_relative_residual: raw.last_relative_residual,
            solver_kind,
            preconditioner_kind,
            fallback_reason,
        })
    }

    pub(crate) fn gpu_state_info(&self) -> Result<NativeFemGpuStateInfo, RunError> {
        let mut info = ffi::fullmag_fem_gpu_state_info {
            allocated: 0,
            node_count: 0,
            dof_len: 0,
            stage_count: 0,
            device_bytes: 0,
            reduction_workspace_bytes: 0,
            source_of_truth:
                ffi::fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_HOST_SOURCE_OF_TRUTH,
        };
        let rc = unsafe { ffi::fullmag_fem_backend_get_gpu_state_info(self.handle, &mut info) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU state info read failed"));
        }
        Ok(NativeFemGpuStateInfo::from_ffi(info))
    }

    pub(crate) fn gpu_rk_plan_info(&self) -> Result<NativeFemGpuRkPlanInfo, RunError> {
        let mut info = ffi::fullmag_fem_gpu_rk_plan_info {
            exchange_only_enabled: 0,
            stage_count: 0,
            uses_cuda_kernels: 0,
            allows_exchange_host_sync: 0,
            stage_exchange_device_resident: 0,
            uses_gpu_poisson: 0,
            exchange_operator_mode: [0; 64],
            demag_operator_mode: [0; 64],
            hypre_execution_policy: [0; 32],
            demag_residency: [0; 32],
            reason: [0; 256],
        };
        let rc = unsafe { ffi::fullmag_fem_backend_get_gpu_rk_plan_info(self.handle, &mut info) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU RK plan info read failed"));
        }
        Ok(NativeFemGpuRkPlanInfo::from_ffi(info))
    }

    pub(crate) fn validate_strict_gpu_rk_plan(&self) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_validate_strict_gpu_rk_plan(self.handle) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU strict RK plan validation failed"));
        }
        Ok(())
    }

    pub(crate) fn set_gpu_execution_request(
        &mut self,
        strict_device: bool,
    ) -> Result<(), RunError> {
        let request = if strict_device {
            ffi::fullmag_fem_gpu_execution_request_v1::FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE
        } else {
            ffi::fullmag_fem_gpu_execution_request_v1::FULLMAG_FEM_GPU_EXECUTION_REQUEST_COMPATIBILITY
        };
        let rc =
            unsafe { ffi::fullmag_fem_backend_set_gpu_execution_request_v1(self.handle, request) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("setting FEM GPU execution request failed"));
        }
        Ok(())
    }

    pub(crate) fn gpu_execution_receipt(
        &self,
    ) -> Result<runtime_info::NativeFemGpuExecutionReceipt, RunError> {
        let mut receipt = ffi::fullmag_fem_gpu_execution_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_gpu_execution_receipt_v1>() as u32,
            execution_class: 0,
            precision: 0,
            integrator: 0,
            device_ordinal: -1,
            required_operator_mask: 0,
            resolved_device_operator_mask: 0,
            resolved_host_operator_mask: 0,
            resolved_unknown_operator_mask: 0,
            executed_device_operator_mask: 0,
            executed_host_operator_mask: 0,
            executed_unknown_operator_mask: 0,
            fallback_count: 0,
            accepted_step_count: 0,
            rejected_attempt_count: 0,
            failed_attempt_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
        };
        let rc =
            unsafe { ffi::fullmag_fem_backend_gpu_execution_receipt_v1(self.handle, &mut receipt) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU execution receipt read failed"));
        }
        runtime_info::NativeFemGpuExecutionReceipt::from_ffi(receipt)
    }

    pub(crate) fn cuda_wait_mode_provenance(
        &self,
    ) -> Result<crate::types::CudaWaitModeProvenance, RunError> {
        let mut native = ffi::fullmag_cuda_wait_mode_provenance_v1 {
            abi_version: ffi::FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_cuda_wait_mode_provenance_v1>() as u32,
            requested_mode: 0,
            resolution: 0,
            effective_mode: 0,
            effective_schedule_flags: 0,
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_get_cuda_wait_mode_provenance_v1(self.handle, &mut native)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM CUDA wait-mode provenance query failed"));
        }
        if native.abi_version != ffi::FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1
            || native.struct_size
                != std::mem::size_of::<ffi::fullmag_cuda_wait_mode_provenance_v1>() as u32
        {
            return Err(RunError {
                message: "native FEM CUDA wait-mode provenance ABI mismatch".to_string(),
            });
        }
        crate::types::CudaWaitModeProvenance::from_native_codes(
            native.requested_mode,
            native.resolution,
            native.effective_mode,
            native.effective_schedule_flags,
        )
        .map_err(|error| RunError {
            message: format!("invalid native FEM CUDA wait-mode provenance: {error}"),
        })
    }

    pub(crate) fn demag_fem_bem_provenance(
        &self,
    ) -> Result<Option<runtime_info::NativeFemDemagFemBemProvenance>, RunError> {
        let mut provenance = ffi::fullmag_fem_demag_fem_bem_provenance_v1 {
            abi_version: ffi::FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_demag_fem_bem_provenance_v1>() as u32,
            ..Default::default()
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_demag_fem_bem_provenance_v1(self.handle, &mut provenance)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM Fredkin-Koehler provenance read failed"));
        }
        runtime_info::NativeFemDemagFemBemProvenance::from_ffi(provenance)
    }

    fn attach_transfer_audit(&self, stats: &mut StepStats) -> Result<(), RunError> {
        let audit = self.transfer_audit()?;
        stats.hot_loop_h2d_bytes = audit.hot_loop_h2d_bytes;
        stats.hot_loop_d2h_bytes = audit.hot_loop_d2h_bytes;
        stats.hot_loop_host_read_count = audit.hot_loop_host_read_count;
        stats.hot_loop_host_write_count = audit.hot_loop_host_write_count;
        stats.hot_loop_host_sync_count = audit.hot_loop_host_sync_count;
        stats.hot_loop_exchange_h2d_bytes = audit.hot_loop_exchange_h2d_bytes;
        stats.hot_loop_exchange_d2h_bytes = audit.hot_loop_exchange_d2h_bytes;
        stats.hot_loop_exchange_host_sync_count = audit.hot_loop_exchange_host_sync_count;
        stats.hot_loop_compute_h2d_bytes = audit.hot_loop_compute_h2d_bytes;
        stats.hot_loop_compute_d2h_bytes = audit.hot_loop_compute_d2h_bytes;
        stats.hot_loop_compute_host_sync_count = audit.hot_loop_compute_host_sync_count;
        stats.hot_loop_control_scalar_d2h_bytes = audit.hot_loop_control_scalar_d2h_bytes;
        stats.hot_loop_control_scalar_host_sync_count =
            audit.hot_loop_control_scalar_host_sync_count;
        Ok(())
    }

    fn attach_representation_receipt(&self, stats: &mut StepStats) -> Result<(), RunError> {
        stats.fem_representation_receipt = Some(self.representation_receipt()?);
        Ok(())
    }

    /// Read from this executing backend handle, never from the accepted plan
    /// or a previously retained step diagnostic.
    pub(crate) fn representation_receipt(&self) -> Result<FemRepresentationReceipt, RunError> {
        let mut raw = ffi::fullmag_fem_representation_receipt_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_snapshot_representation_receipt_v1(self.handle, &mut raw)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM representation receipt read failed"));
        }
        representation_receipt_from_ffi(&raw)
    }

    /// Local node count and content SHA-256 of the native local-node map.
    ///
    /// Live observations bind every generation to this identity. Reading the
    /// header is cheap; the full map is copied and hashed only when the native
    /// periodic-map revision differs from the cached one.
    pub(crate) fn local_node_index_map_identity(&self) -> Result<(u64, String), RunError> {
        let header = self.local_node_index_map_header()?;
        let revision = header.core_periodic_map_revision;
        if let Ok(cache) = self.local_node_map_identity.lock() {
            if let Some((cached_revision, count, sha)) = cache.as_ref() {
                if *cached_revision == revision && *count == header.local_node_count {
                    return Ok((*count, sha.clone()));
                }
            }
        }
        let map = self.local_node_index_map()?;
        let sha = map.content_sha256().map_err(|error| RunError {
            message: format!("FEM local-node map digest failed: {error}"),
        })?;
        if let Ok(mut cache) = self.local_node_map_identity.lock() {
            *cache = Some((map.core_periodic_map_revision, map.local_node_count, sha.clone()));
        }
        Ok((map.local_node_count, sha))
    }

    fn local_node_index_map_header(
        &self,
    ) -> Result<ffi::node_map::fullmag_fem_local_node_map_v1, RunError> {
        use ffi::node_map::*;
        let mut raw = fullmag_fem_local_node_map_v1::default();
        raw.abi_version = FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION;
        raw.struct_size = std::mem::size_of::<fullmag_fem_local_node_map_v1>() as u32;
        let rc = unsafe { fullmag_fem_backend_snapshot_local_node_map_v1(self.handle, &mut raw) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM local-node map read failed"));
        }
        Ok(raw)
    }

    pub(crate) fn local_node_index_map(
        &self,
    ) -> Result<fullmag_quantities::fem_local_node_map::FemLocalNodeIndexMap, RunError> {
        use ffi::node_map::*;
        use fullmag_quantities::fem_local_node_map::{
            FemLocalNodeIndexMap, FEM_LOCAL_NODE_MAP_SCHEMA, MAX_FEM_LOCAL_NODE_MAP_NODES,
        };
        let mut raw = fullmag_fem_local_node_map_v1::default();
        raw.abi_version = FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION;
        raw.struct_size = std::mem::size_of::<fullmag_fem_local_node_map_v1>() as u32;
        let rc = unsafe { fullmag_fem_backend_snapshot_local_node_map_v1(self.handle, &mut raw) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM local-node map read failed"));
        }
        if raw.abi_version != FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION
            || raw.struct_size as usize != std::mem::size_of::<fullmag_fem_local_node_map_v1>()
            || raw.state_space != ffi::FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS
            || raw.reserved0 != 0
            || raw.local_node_count == 0
            || raw.local_node_count > MAX_FEM_LOCAL_NODE_MAP_NODES as u64
            || raw.mfem_local_dof_count != raw.local_node_count
            || raw.mfem_true_dof_count == 0
            || raw.mfem_true_dof_count > raw.local_node_count
            || raw.core_periodic_class_count == 0
            || raw.core_periodic_class_count > raw.local_node_count
        {
            return Err(RunError {
                message: "invalid native FEM local-node map ABI or extents".into(),
            });
        }
        let n = raw.local_node_count as usize;
        let classes = raw.core_periodic_class_count as usize;
        let mut map = FemLocalNodeIndexMap {
            schema_version: FEM_LOCAL_NODE_MAP_SCHEMA.into(),
            local_node_count: raw.local_node_count,
            mfem_local_dof_count: raw.mfem_local_dof_count,
            mfem_true_dof_count: raw.mfem_true_dof_count,
            core_periodic_class_count: raw.core_periodic_class_count,
            core_periodic_map_revision: raw.core_periodic_map_revision,
            canonical_node_to_mfem_local_dof: vec![0; n],
            local_node_to_core_class: vec![0; n],
            core_class_representatives: vec![0; classes],
        };
        let rc = unsafe {
            fullmag_fem_backend_copy_local_node_map_v1(
                self.handle,
                raw.core_periodic_map_revision,
                map.canonical_node_to_mfem_local_dof.as_mut_ptr(),
                raw.local_node_count,
                map.local_node_to_core_class.as_mut_ptr(),
                raw.local_node_count,
                map.core_class_representatives.as_mut_ptr(),
                raw.core_periodic_class_count,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM local-node map copy failed"));
        }
        map.validate().map_err(|message| RunError { message })?;
        Ok(map)
    }

    fn average_m_for_nodes(&self, node_indices: &[u32]) -> Result<Option<[f64; 3]>, RunError> {
        if node_indices.is_empty() {
            return Ok(None);
        }
        let mut average = [0.0f64; 3];
        let rc = unsafe {
            ffi::fullmag_fem_backend_average_m_for_nodes_f64(
                self.handle,
                node_indices.as_ptr(),
                node_indices.len() as u64,
                average.as_mut_ptr(),
                average.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM native per-object average_m reduction failed"));
        }
        Ok(Some(average))
    }

    fn attach_native_object_average_m(&self, stats: &mut StepStats) -> Result<(), RunError> {
        if self.object_node_indices.len() == 1 && self.object_node_indices[0].0 == "free" {
            return Ok(());
        }
        for (object_id, node_indices) in &self.object_node_indices {
            let average = if let Some(elements_by_object) = &self.object_element_indices {
                let elements = elements_by_object.get(object_id).ok_or_else(|| RunError {
                    message: format!("FEM DG0 average has no element ownership for '{object_id}'"),
                })?;
                self.average_m_for_elements(elements)?
            } else {
                self.average_m_for_nodes(node_indices)?
            };
            let Some([mx, my, mz]) = average else {
                continue;
            };
            let values = stats
                .per_object_scalars
                .entry(object_id.clone())
                .or_default();
            values.insert("mx".to_string(), mx);
            values.insert("my".to_string(), my);
            values.insert("mz".to_string(), mz);
        }
        Ok(())
    }

    pub fn step_interruptible(
        &mut self,
        dt: f64,
        interrupt_signal: Option<&AtomicBool>,
    ) -> Result<Option<StepStats>, RunError> {
        self.step_interruptible_with_terminal_bound(dt, interrupt_signal, false)
    }

    pub(crate) fn step_interruptible_with_terminal_bound(
        &mut self,
        dt: f64,
        interrupt_signal: Option<&AtomicBool>,
        bounded_rk45_stage_end: bool,
    ) -> Result<Option<StepStats>, RunError> {
        self.set_interrupt_signal(interrupt_signal)?;
        let mut stats = ffi::fullmag_fem_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            mx: 0.0,
            my: 0.0,
            mz: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            drive_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            magnetoelastic_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            demag_solve_count: 0,
            demag_linear_iterations: 0,
            demag_linear_residual: 0.0,
            wall_time_ns: 0,
            exchange_wall_time_ns: 0,
            demag_wall_time_ns: 0,
            demag_assemble_wall_time_ns: 0,
            demag_solve_wall_time_ns: 0,
            demag_solver_setup_wall_time_ns: 0,
            demag_solver_apply_wall_time_ns: 0,
            rk_transaction_capture_host_wall_time_ns: 0,
            rk_transaction_capture_device_elapsed_time_ns: 0,
            rk_transaction_capture_bytes: 0,
            rk_transaction_restore_host_wall_time_ns: 0,
            rk_transaction_restore_device_elapsed_time_ns: 0,
            rk_transaction_restore_bytes: 0,
            rk_transaction_rollback_count: 0,
            rk_transaction_commit_count: 0,
            rk_transaction_cpu_snapshot_allocation_count: 0,
            rk_transaction_peak_rss_bytes: 0,
            demag_hypre_wait_in_enqueue_wall_time_ns: 0,
            demag_hypre_host_api_wall_time_ns: 0,
            demag_hypre_device_elapsed_time_ns: 0,
            demag_hypre_wait_out_enqueue_wall_time_ns: 0,
            demag_hypre_event_wait_count: 0,
            demag_hypre_timed_solve_count: 0,
            demag_solver_setup_reused: 0,
            demag_recover_wall_time_ns: 0,
            demag_energy_wall_time_ns: 0,
            rhs_wall_time_ns: 0,
            extra_energy_wall_time_ns: 0,
            snapshot_wall_time_ns: 0,
            relaxation_preconditioner_wall_time_ns: 0,
            relaxation_state_copy_wall_time_ns: 0,
            relaxation_state_upload_wall_time_ns: 0,
            relaxation_retraction_wall_time_ns: 0,
            relaxation_gradient_wall_time_ns: 0,
            relaxation_metric_wall_time_ns: 0,
            relaxation_line_search_wall_time_ns: 0,
            relaxation_update_wall_time_ns: 0,
            relaxation_preconditioner_cache_hits: 0,
            relaxation_preconditioner_cache_misses: 0,
            error_estimate: 0.0,
            rejected_attempts: 0,
            dt_suggested: 0.0,
            rhs_evaluations: 0,
            fsal_reused: 0,
            requested_omp_threads: 0,
            effective_omp_threads: 0,
            cpu_thread_cap_reason:
                ffi::fullmag_fem_host_thread_policy_reason::FULLMAG_FEM_HOST_THREAD_POLICY_NONE
                    as i32,
            demag_amg_relax_type: 0,
            demag_amg_coarsening: 0,
            demag_amg_interpolation: 0,
            demag_amg_aggressive_coarsening: 0,
            demag_amg_strength_threshold: 0.0,
            demag_amg_strength_threshold_is_set: 0,
            demag_amg_max_levels: 0,
            demag_amg_max_levels_is_set: 0,
            demag_potential_order: 0,
            demag_potential_true_dof_count: 0,
            demag_variational_energy_joules: 0.0,
            demag_recovered_field_energy_joules: 0.0,
        };

        let ffi_wall_start = std::time::Instant::now();
        let rc = unsafe {
            if bounded_rk45_stage_end {
                ffi::fullmag_fem_backend_step_bounded_rk45_stage_end(self.handle, dt, &mut stats)
            } else {
                ffi::fullmag_fem_backend_step(self.handle, dt, &mut stats)
            }
        };
        let ffi_wall_time_ns = ffi_wall_start
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        if rc == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Ok(None);
        }
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU step failed"));
        }

        let endpoint_cache_telemetry = self.endpoint_cache_telemetry()?;
        let solver_attempts = self.solver_attempts()?;
        let controller_diagnostics = self.stage_completion_snapshot_ffi()?;
        let accepted_energy_proof: Option<(f64, f64, f64, f64)> = None;

        let relaxation_subphase_wall_time_ns = relaxation_driver_subphase_wall_time_ns(&stats);
        let torque_apm = validate_native_step_stats(&stats)?;
        let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules);
        let mut step_stats = StepStats {
            step: stats.step,
            time: stats.time_seconds,
            dt: stats.dt_seconds,
            mx: stats.mx,
            my: stats.my,
            mz: stats.mz,
            e_ex: stats.exchange_energy_joules,
            e_demag: stats.demag_energy_joules,
            e_ext: stats.external_energy_joules,
            e_drive: stats.drive_energy_joules,
            e_ani: stats.anisotropy_energy_joules,
            e_dmi,
            e_rotated_dmi,
            e_total: stats.total_energy_joules,
            max_dm_dt: stats.max_rhs_amplitude,
            max_h_eff: stats.max_effective_field_amplitude,
            max_h_demag: stats.max_demag_field_amplitude,
            max_torque_Apm: torque_apm,
            max_torque_T: torque_apm * crate::MU0,
            accepted_energy_proof_available: accepted_energy_proof.is_some(),
            accepted_energy_delta_j: accepted_energy_proof.map(|proof| proof.0),
            accepted_energy_roundoff_bound_j: accepted_energy_proof.map(|proof| proof.1),
            accepted_energy_delta_upper_j: accepted_energy_proof.map(|proof| proof.2),
            armijo_increment_rhs_j: accepted_energy_proof.map(|proof| proof.3),
            wall_time_ns: stats.wall_time_ns.max(ffi_wall_time_ns),
            exchange_wall_time_ns: stats.exchange_wall_time_ns,
            demag_wall_time_ns: stats.demag_wall_time_ns,
            demag_assemble_wall_time_ns: stats.demag_assemble_wall_time_ns,
            demag_solve_wall_time_ns: stats.demag_solve_wall_time_ns,
            demag_solver_setup_wall_time_ns: stats.demag_solver_setup_wall_time_ns,
            demag_solver_apply_wall_time_ns: stats.demag_solver_apply_wall_time_ns,
            rk_transaction_capture_host_wall_time_ns: stats
                .rk_transaction_capture_host_wall_time_ns,
            rk_transaction_capture_device_elapsed_time_ns: stats
                .rk_transaction_capture_device_elapsed_time_ns,
            rk_transaction_capture_bytes: stats.rk_transaction_capture_bytes,
            rk_transaction_restore_host_wall_time_ns: stats
                .rk_transaction_restore_host_wall_time_ns,
            rk_transaction_restore_device_elapsed_time_ns: stats
                .rk_transaction_restore_device_elapsed_time_ns,
            rk_transaction_restore_bytes: stats.rk_transaction_restore_bytes,
            rk_transaction_rollback_count: stats.rk_transaction_rollback_count,
            rk_transaction_commit_count: stats.rk_transaction_commit_count,
            rk_transaction_cpu_snapshot_allocation_count: stats
                .rk_transaction_cpu_snapshot_allocation_count,
            rk_transaction_peak_rss_bytes: stats.rk_transaction_peak_rss_bytes,
            demag_hypre_wait_in_enqueue_wall_time_ns: stats
                .demag_hypre_wait_in_enqueue_wall_time_ns,
            demag_hypre_host_api_wall_time_ns: stats.demag_hypre_host_api_wall_time_ns,
            demag_hypre_device_elapsed_time_ns: stats.demag_hypre_device_elapsed_time_ns,
            demag_hypre_wait_out_enqueue_wall_time_ns: stats
                .demag_hypre_wait_out_enqueue_wall_time_ns,
            demag_hypre_event_wait_count: stats.demag_hypre_event_wait_count,
            demag_hypre_timed_solve_count: stats.demag_hypre_timed_solve_count,
            demag_solver_setup_reused: stats.demag_solver_setup_reused != 0,
            demag_amg_relax_type: stats.demag_amg_relax_type,
            demag_amg_coarse_relax_type: self.gpu_demag_amg_coarse_relax_type()?,
            demag_amg_coarsening: stats.demag_amg_coarsening,
            demag_amg_interpolation: stats.demag_amg_interpolation,
            demag_amg_aggressive_coarsening: stats.demag_amg_aggressive_coarsening,
            demag_amg_strength_threshold: stats.demag_amg_strength_threshold,
            demag_amg_strength_threshold_is_set: stats.demag_amg_strength_threshold_is_set != 0,
            demag_amg_max_levels: stats.demag_amg_max_levels,
            demag_amg_max_levels_is_set: stats.demag_amg_max_levels_is_set != 0,
            demag_recover_wall_time_ns: stats.demag_recover_wall_time_ns,
            demag_energy_wall_time_ns: stats.demag_energy_wall_time_ns,
            rhs_wall_time_ns: stats.rhs_wall_time_ns,
            extra_energy_wall_time_ns: stats.extra_energy_wall_time_ns,
            snapshot_wall_time_ns: stats.snapshot_wall_time_ns,
            relaxation_preconditioner_wall_time_ns: stats.relaxation_preconditioner_wall_time_ns,
            relaxation_state_copy_wall_time_ns: stats.relaxation_state_copy_wall_time_ns,
            relaxation_state_upload_wall_time_ns: stats.relaxation_state_upload_wall_time_ns,
            relaxation_retraction_wall_time_ns: stats.relaxation_retraction_wall_time_ns,
            relaxation_gradient_wall_time_ns: stats.relaxation_gradient_wall_time_ns,
            relaxation_metric_wall_time_ns: stats.relaxation_metric_wall_time_ns,
            relaxation_line_search_wall_time_ns: stats.relaxation_line_search_wall_time_ns,
            relaxation_update_wall_time_ns: stats.relaxation_update_wall_time_ns,
            relaxation_preconditioner_cache_hits: stats.relaxation_preconditioner_cache_hits,
            relaxation_preconditioner_cache_misses: stats.relaxation_preconditioner_cache_misses,
            native_ffi_overhead_wall_time_ns: ffi_wall_time_ns
                .saturating_sub(stats.wall_time_ns)
                .saturating_sub(relaxation_subphase_wall_time_ns),
            error_estimate: self
                .adaptive_max_error
                .map(|max_error| stats.error_estimate * max_error),
            max_error: self.adaptive_max_error,
            rejected_attempts: stats.rejected_attempts,
            relaxation_energy_rejected_attempts: controller_diagnostics.energy_rejected_attempts,
            relaxation_controller_tightenings: controller_diagnostics.controller_tightening_count,
            relaxation_controller_at_floor: controller_diagnostics.controller_at_floor != 0,
            relaxation_torque_confirmation_count: controller_diagnostics
                .torque_confirmation_samples_current,
            dt_suggested: if stats.dt_suggested > 0.0 {
                Some(stats.dt_suggested)
            } else {
                None
            },
            rhs_evals: stats.rhs_evaluations,
            fsal_reused: stats.fsal_reused != 0,
            endpoint_cache_telemetry,
            solver_attempts,
            demag_solves: stats.demag_solve_count,
            poisson_iterations: stats.demag_linear_iterations,
            poisson_final_residual: stats.demag_linear_residual,
            demag_refreshed: stats.demag_solve_count > 0,
            requested_fem_omp_threads: stats.requested_omp_threads,
            effective_fem_omp_threads: stats.effective_omp_threads,
            fem_cpu_thread_cap_reason: stats.cpu_thread_cap_reason,
            ..StepStats::default()
        };
        copy_demag_diagnostics(&mut step_stats, &stats);
        self.apply_mechanics_energies_to_step_stats(
            stats.magnetoelastic_energy_joules,
            &mut step_stats,
        )?;
        step_stats.cpu_fixed_coupling = self.cpu_fixed_coupling_telemetry()?;
        self.apply_demag_solver_policy_to_step_stats(&mut step_stats);
        self.attach_backend_create_timing(&mut step_stats);
        self.attach_representation_receipt(&mut step_stats)?;
        step_stats.per_object_scalars =
            if self.object_weights.len() == 1 && self.object_weights[0].0 == "free" {
                single_object_scalars("free", &step_stats)
            } else {
                weighted_object_scalars(&step_stats, &self.object_weights)
            };
        self.attach_native_object_average_m(&mut step_stats)?;
        self.attach_mtj_electrical_observables(&mut step_stats)?;
        self.attach_transfer_audit(&mut step_stats)?;
        Ok(Some(step_stats))
    }

    fn take_accepted_energy_proof(&self) -> Result<Option<(f64, f64, f64, f64)>, RunError> {
        let mut proof = ffi::fullmag_fem_accepted_energy_proof_v1 {
            abi_version: ffi::FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_accepted_energy_proof_v1>() as u32,
            ..Default::default()
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_take_accepted_energy_proof_v1(self.handle, &mut proof)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM accepted-energy proof query failed"));
        }
        if proof.abi_version != ffi::FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION
            || proof.struct_size as usize
                != std::mem::size_of::<ffi::fullmag_fem_accepted_energy_proof_v1>()
        {
            return Err(RunError {
                message: "native FEM returned an incompatible accepted-energy proof ABI record"
                    .to_string(),
            });
        }
        if proof.accepted_energy_proof_available == 0 {
            return Ok(None);
        }
        let delta =
            checked_native_finite("accepted_energy_delta_j", proof.accepted_energy_delta_j)?;
        let bound = checked_native_nonnegative(
            "accepted_energy_roundoff_bound_j",
            proof.accepted_energy_roundoff_bound_j,
        )?;
        let upper = checked_native_finite(
            "accepted_energy_delta_upper_j",
            proof.accepted_energy_delta_upper_j,
        )?;
        let rhs = checked_native_finite("armijo_increment_rhs_j", proof.armijo_increment_rhs_j)?;
        if upper != delta + bound || upper > rhs || rhs > 0.0 {
            return Err(RunError {
                message: "native FEM accepted-energy proof violates upper <= Armijo RHS <= 0"
                    .to_string(),
            });
        }
        Ok(Some((delta, bound, upper, rhs)))
    }

    fn solver_attempts(&self) -> Result<Vec<SolverAttemptRecord>, RunError> {
        let mut count = 0u64;
        let rc =
            unsafe { ffi::fullmag_fem_backend_solver_attempt_count_v1(self.handle, &mut count) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM native solver-attempt count failed"));
        }
        if count > 64 {
            return Err(RunError {
                message: format!(
                    "native FEM solver attempt trace exceeded its 64-record contract: {count}"
                ),
            });
        }
        let mut raw = vec![ffi::fullmag_fem_solver_attempt_record_v2::default(); count as usize];
        let mut copied = 0u64;
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_solver_attempts_v2(
                self.handle,
                raw.as_mut_ptr(),
                count,
                &mut copied,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK || copied != count {
            return Err(self.last_error_or("FEM native solver-attempt copy failed"));
        }
        raw.into_iter()
            .map(|record| {
                if record.abi_version != ffi::FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V2_ABI_VERSION
                    || record.struct_size as usize
                        != std::mem::size_of::<ffi::fullmag_fem_solver_attempt_record_v2>()
                {
                    return Err(RunError {
                        message: "native FEM returned an incompatible solver-attempt ABI v2 record"
                            .to_string(),
                    });
                }
                let error_norm_type = solver_attempt_error_norm_type(record.error_norm_type)?;
                let (
                    active_node_count,
                    active_measure,
                    normalization_denominator,
                    max_scaled_error,
                    weighted_rms_error,
                ) = if error_norm_type.is_some() {
                    (
                        Some(record.active_node_count),
                        Some(checked_native_nonnegative(
                            "solver attempt active measure",
                            record.active_measure,
                        )?),
                        Some(checked_native_nonnegative(
                            "solver attempt normalization denominator",
                            record.normalization_denominator,
                        )?),
                        Some(checked_native_nonnegative(
                            "solver attempt max scaled error",
                            record.max_scaled_error,
                        )?),
                        Some(checked_native_nonnegative(
                            "solver attempt weighted RMS error",
                            record.weighted_rms_error,
                        )?),
                    )
                } else {
                    (None, None, None, None, None)
                };
                Ok(SolverAttemptRecord {
                    attempt: record.attempt,
                    adaptive_controller_policy_version: None,
                    error_norm_type: error_norm_type.map(str::to_string),
                    active_node_count,
                    active_measure,
                    normalization_denominator,
                    max_scaled_error,
                    weighted_rms_error,
                    target_step: record.target_step,
                    time: checked_native_nonnegative("solver attempt time", record.time_seconds)?,
                    dt_attempt: checked_native_nonnegative(
                        "solver attempt dt",
                        record.dt_attempt_seconds,
                    )?,
                    eta: checked_native_nonnegative("solver attempt eta", record.eta)?,
                    max_norm_defect: (record.max_norm_defect >= 0.0)
                        .then(|| {
                            checked_native_nonnegative(
                                "solver attempt norm defect",
                                record.max_norm_defect,
                            )
                        })
                        .transpose()?,
                    max_spin_rotation: (record.max_spin_rotation >= 0.0)
                        .then(|| {
                            checked_native_nonnegative(
                                "solver attempt spin rotation",
                                record.max_spin_rotation,
                            )
                        })
                        .transpose()?,
                    decision: solver_attempt_decision(record.decision)?.to_string(),
                    reason: solver_attempt_reason(record.reason)?.to_string(),
                    dt_next: checked_native_nonnegative(
                        "solver attempt next dt",
                        record.dt_next_seconds,
                    )?,
                    demag_solves: record.demag_solve_count,
                    demag_iterations: record.demag_linear_iterations,
                    demag_residual: checked_native_nonnegative(
                        "solver attempt demag residual",
                        record.demag_linear_residual,
                    )?,
                    rhs_evals: record.rhs_evaluations,
                    estimator_order: record.estimator_order,
                })
            })
            .collect()
    }

    fn endpoint_cache_telemetry(
        &self,
    ) -> Result<Option<fullmag_quantities::EndpointCacheTelemetry>, RunError> {
        let mut raw = ffi::fullmag_fem_endpoint_cache_telemetry_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(self.handle, &mut raw)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM native endpoint cache telemetry snapshot failed"));
        }
        endpoint_cache_telemetry_from_ffi(&raw)
    }

    /// Read counters only. This query never refreshes fields or advances the solver.
    pub(crate) fn cpu_fixed_coupling_telemetry(
        &self,
    ) -> Result<Option<crate::types::CpuFixedCouplingTelemetry>, RunError> {
        let mut raw = ffi::fullmag_fem_cpu_fixed_coupling_v1::default();
        let rc = unsafe {
            ffi::fullmag_fem_backend_snapshot_cpu_fixed_coupling_v1(self.handle, &mut raw)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM CPU fixed coupling telemetry snapshot failed"));
        }
        cpu_fixed_coupling_from_ffi(&raw)
    }

    pub fn invalidate_fsal(&mut self) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_invalidate_fsal(self.handle) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM native FSAL invalidation failed"));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn step(&mut self, dt: f64) -> Result<StepStats, RunError> {
        self.step_interruptible(dt, None)?
            .ok_or_else(|| self.last_error_or("FEM GPU step interrupted without a signal"))
    }

    pub fn relax_step(
        &mut self,
        algorithm: fullmag_ir::RelaxationAlgorithmIR,
        _node_count: usize,
    ) -> Result<Option<StepStats>, RunError> {
        let ffi_algorithm = match algorithm {
            fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb => {
                ffi::fullmag_fem_relax_algorithm::FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB
            }
            fullmag_ir::RelaxationAlgorithmIR::NonlinearCg => {
                ffi::fullmag_fem_relax_algorithm::FULLMAG_FEM_RELAX_NONLINEAR_CG
            }
            fullmag_ir::RelaxationAlgorithmIR::TangentNewton => {
                return Err(RunError { message: "Tangent Newton requires the dedicated Lagrange P2 ABI".into() });
            }
            fullmag_ir::RelaxationAlgorithmIR::TangentPlaneImplicit => {
                ffi::fullmag_fem_relax_algorithm::FULLMAG_FEM_RELAX_TANGENT_PLANE_IMPLICIT
            }
            fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped => {
                return Err(RunError {
                    message: "FEM native relaxation step ABI is not used for llg_overdamped"
                        .to_string(),
                });
            }
        };
        let mut stats = ffi::fullmag_fem_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            mx: 0.0,
            my: 0.0,
            mz: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            drive_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            magnetoelastic_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            demag_solve_count: 0,
            demag_linear_iterations: 0,
            demag_linear_residual: 0.0,
            wall_time_ns: 0,
            exchange_wall_time_ns: 0,
            demag_wall_time_ns: 0,
            demag_assemble_wall_time_ns: 0,
            demag_solve_wall_time_ns: 0,
            demag_solver_setup_wall_time_ns: 0,
            demag_solver_apply_wall_time_ns: 0,
            rk_transaction_capture_host_wall_time_ns: 0,
            rk_transaction_capture_device_elapsed_time_ns: 0,
            rk_transaction_capture_bytes: 0,
            rk_transaction_restore_host_wall_time_ns: 0,
            rk_transaction_restore_device_elapsed_time_ns: 0,
            rk_transaction_restore_bytes: 0,
            rk_transaction_rollback_count: 0,
            rk_transaction_commit_count: 0,
            rk_transaction_cpu_snapshot_allocation_count: 0,
            rk_transaction_peak_rss_bytes: 0,
            demag_hypre_wait_in_enqueue_wall_time_ns: 0,
            demag_hypre_host_api_wall_time_ns: 0,
            demag_hypre_device_elapsed_time_ns: 0,
            demag_hypre_wait_out_enqueue_wall_time_ns: 0,
            demag_hypre_event_wait_count: 0,
            demag_hypre_timed_solve_count: 0,
            demag_solver_setup_reused: 0,
            demag_recover_wall_time_ns: 0,
            demag_energy_wall_time_ns: 0,
            rhs_wall_time_ns: 0,
            extra_energy_wall_time_ns: 0,
            snapshot_wall_time_ns: 0,
            relaxation_preconditioner_wall_time_ns: 0,
            relaxation_state_copy_wall_time_ns: 0,
            relaxation_state_upload_wall_time_ns: 0,
            relaxation_retraction_wall_time_ns: 0,
            relaxation_gradient_wall_time_ns: 0,
            relaxation_metric_wall_time_ns: 0,
            relaxation_line_search_wall_time_ns: 0,
            relaxation_update_wall_time_ns: 0,
            relaxation_preconditioner_cache_hits: 0,
            relaxation_preconditioner_cache_misses: 0,
            error_estimate: 0.0,
            rejected_attempts: 0,
            dt_suggested: 0.0,
            rhs_evaluations: 0,
            fsal_reused: 0,
            requested_omp_threads: 0,
            effective_omp_threads: 0,
            cpu_thread_cap_reason:
                ffi::fullmag_fem_host_thread_policy_reason::FULLMAG_FEM_HOST_THREAD_POLICY_NONE
                    as i32,
            demag_amg_relax_type: 0,
            demag_amg_coarsening: 0,
            demag_amg_interpolation: 0,
            demag_amg_aggressive_coarsening: 0,
            demag_amg_strength_threshold: 0.0,
            demag_amg_strength_threshold_is_set: 0,
            demag_amg_max_levels: 0,
            demag_amg_max_levels_is_set: 0,
            demag_potential_order: 0,
            demag_potential_true_dof_count: 0,
            demag_variational_energy_joules: 0.0,
            demag_recovered_field_energy_joules: 0.0,
        };

        let ffi_wall_start = std::time::Instant::now();
        let rc =
            unsafe { ffi::fullmag_fem_backend_relax_step(self.handle, ffi_algorithm, &mut stats) };
        let ffi_wall_time_ns = ffi_wall_start
            .elapsed()
            .as_nanos()
            .min(u128::from(u64::MAX)) as u64;
        if rc == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Ok(None);
        }
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM native relaxation step failed"));
        }

        let controller_diagnostics = self.stage_completion_snapshot_ffi()?;
        let accepted_energy_proof = self.take_accepted_energy_proof()?;
        if stage_completion_is_representability_stationary(&controller_diagnostics) {
            if accepted_energy_proof.is_some() {
                return Err(RunError {
                    message: "native FEM representability-stationary completion published an accepted-energy proof"
                        .to_string(),
                });
            }
            return Ok(None);
        }
        let relaxation_subphase_wall_time_ns = relaxation_driver_subphase_wall_time_ns(&stats);
        let torque_apm = validate_native_step_stats(&stats)?;
        let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules);
        let mut step_stats = StepStats {
            step: stats.step,
            time: stats.time_seconds,
            dt: stats.dt_seconds,
            mx: stats.mx,
            my: stats.my,
            mz: stats.mz,
            e_ex: stats.exchange_energy_joules,
            e_demag: stats.demag_energy_joules,
            e_ext: stats.external_energy_joules,
            e_drive: stats.drive_energy_joules,
            e_ani: stats.anisotropy_energy_joules,
            e_dmi,
            e_rotated_dmi,
            e_total: stats.total_energy_joules,
            max_dm_dt: stats.max_rhs_amplitude,
            max_h_eff: stats.max_effective_field_amplitude,
            max_h_demag: stats.max_demag_field_amplitude,
            max_torque_Apm: torque_apm,
            max_torque_T: torque_apm * crate::MU0,
            accepted_energy_proof_available: accepted_energy_proof.is_some(),
            accepted_energy_delta_j: accepted_energy_proof.map(|proof| proof.0),
            accepted_energy_roundoff_bound_j: accepted_energy_proof.map(|proof| proof.1),
            accepted_energy_delta_upper_j: accepted_energy_proof.map(|proof| proof.2),
            armijo_increment_rhs_j: accepted_energy_proof.map(|proof| proof.3),
            wall_time_ns: stats.wall_time_ns.max(ffi_wall_time_ns),
            exchange_wall_time_ns: stats.exchange_wall_time_ns,
            demag_wall_time_ns: stats.demag_wall_time_ns,
            demag_assemble_wall_time_ns: stats.demag_assemble_wall_time_ns,
            demag_solve_wall_time_ns: stats.demag_solve_wall_time_ns,
            demag_solver_setup_wall_time_ns: stats.demag_solver_setup_wall_time_ns,
            demag_solver_apply_wall_time_ns: stats.demag_solver_apply_wall_time_ns,
            rk_transaction_capture_host_wall_time_ns: stats
                .rk_transaction_capture_host_wall_time_ns,
            rk_transaction_capture_device_elapsed_time_ns: stats
                .rk_transaction_capture_device_elapsed_time_ns,
            rk_transaction_capture_bytes: stats.rk_transaction_capture_bytes,
            rk_transaction_restore_host_wall_time_ns: stats
                .rk_transaction_restore_host_wall_time_ns,
            rk_transaction_restore_device_elapsed_time_ns: stats
                .rk_transaction_restore_device_elapsed_time_ns,
            rk_transaction_restore_bytes: stats.rk_transaction_restore_bytes,
            rk_transaction_rollback_count: stats.rk_transaction_rollback_count,
            rk_transaction_commit_count: stats.rk_transaction_commit_count,
            rk_transaction_cpu_snapshot_allocation_count: stats
                .rk_transaction_cpu_snapshot_allocation_count,
            rk_transaction_peak_rss_bytes: stats.rk_transaction_peak_rss_bytes,
            demag_hypre_wait_in_enqueue_wall_time_ns: stats
                .demag_hypre_wait_in_enqueue_wall_time_ns,
            demag_hypre_host_api_wall_time_ns: stats.demag_hypre_host_api_wall_time_ns,
            demag_hypre_device_elapsed_time_ns: stats.demag_hypre_device_elapsed_time_ns,
            demag_hypre_wait_out_enqueue_wall_time_ns: stats
                .demag_hypre_wait_out_enqueue_wall_time_ns,
            demag_hypre_event_wait_count: stats.demag_hypre_event_wait_count,
            demag_hypre_timed_solve_count: stats.demag_hypre_timed_solve_count,
            demag_solver_setup_reused: stats.demag_solver_setup_reused != 0,
            demag_amg_relax_type: stats.demag_amg_relax_type,
            demag_amg_coarse_relax_type: self.gpu_demag_amg_coarse_relax_type()?,
            demag_amg_coarsening: stats.demag_amg_coarsening,
            demag_amg_interpolation: stats.demag_amg_interpolation,
            demag_amg_aggressive_coarsening: stats.demag_amg_aggressive_coarsening,
            demag_amg_strength_threshold: stats.demag_amg_strength_threshold,
            demag_amg_strength_threshold_is_set: stats.demag_amg_strength_threshold_is_set != 0,
            demag_amg_max_levels: stats.demag_amg_max_levels,
            demag_amg_max_levels_is_set: stats.demag_amg_max_levels_is_set != 0,
            demag_recover_wall_time_ns: stats.demag_recover_wall_time_ns,
            demag_energy_wall_time_ns: stats.demag_energy_wall_time_ns,
            rhs_wall_time_ns: stats.rhs_wall_time_ns,
            extra_energy_wall_time_ns: stats.extra_energy_wall_time_ns,
            snapshot_wall_time_ns: stats.snapshot_wall_time_ns,
            relaxation_preconditioner_wall_time_ns: stats.relaxation_preconditioner_wall_time_ns,
            relaxation_state_copy_wall_time_ns: stats.relaxation_state_copy_wall_time_ns,
            relaxation_state_upload_wall_time_ns: stats.relaxation_state_upload_wall_time_ns,
            relaxation_retraction_wall_time_ns: stats.relaxation_retraction_wall_time_ns,
            relaxation_gradient_wall_time_ns: stats.relaxation_gradient_wall_time_ns,
            relaxation_metric_wall_time_ns: stats.relaxation_metric_wall_time_ns,
            relaxation_line_search_wall_time_ns: stats.relaxation_line_search_wall_time_ns,
            relaxation_update_wall_time_ns: stats.relaxation_update_wall_time_ns,
            relaxation_preconditioner_cache_hits: stats.relaxation_preconditioner_cache_hits,
            relaxation_preconditioner_cache_misses: stats.relaxation_preconditioner_cache_misses,
            native_ffi_overhead_wall_time_ns: ffi_wall_time_ns
                .saturating_sub(stats.wall_time_ns)
                .saturating_sub(relaxation_subphase_wall_time_ns),
            error_estimate: if stats.error_estimate > 0.0 {
                Some(stats.error_estimate)
            } else {
                None
            },
            rejected_attempts: stats.rejected_attempts,
            dt_suggested: if stats.dt_suggested > 0.0 {
                Some(stats.dt_suggested)
            } else {
                None
            },
            rhs_evals: stats.rhs_evaluations,
            fsal_reused: stats.fsal_reused != 0,
            demag_solves: stats.demag_solve_count,
            poisson_iterations: stats.demag_linear_iterations,
            poisson_final_residual: stats.demag_linear_residual,
            demag_refreshed: stats.demag_solve_count > 0,
            requested_fem_omp_threads: stats.requested_omp_threads,
            effective_fem_omp_threads: stats.effective_omp_threads,
            fem_cpu_thread_cap_reason: stats.cpu_thread_cap_reason,
            ..StepStats::default()
        };
        copy_demag_diagnostics(&mut step_stats, &stats);
        self.apply_mechanics_energies_to_step_stats(
            stats.magnetoelastic_energy_joules,
            &mut step_stats,
        )?;
        step_stats.cpu_fixed_coupling = self.cpu_fixed_coupling_telemetry()?;
        self.apply_demag_solver_policy_to_step_stats(&mut step_stats);
        self.attach_backend_create_timing(&mut step_stats);
        self.attach_representation_receipt(&mut step_stats)?;
        step_stats.per_object_scalars =
            if self.object_weights.len() == 1 && self.object_weights[0].0 == "free" {
                single_object_scalars("free", &step_stats)
            } else {
                weighted_object_scalars(&step_stats, &self.object_weights)
            };
        self.attach_native_object_average_m(&mut step_stats)?;
        self.attach_mtj_electrical_observables(&mut step_stats)?;
        self.attach_transfer_audit(&mut step_stats)?;
        Ok(Some(step_stats))
    }

    pub fn copy_field(
        &self,
        observable: ffi::fullmag_fem_observable,
        node_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let len = node_count * 3;
        let mut flat = vec![0.0f64; len];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_field_f64(
                self.handle,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU copy_field failed"));
        }
        Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }

    pub fn copy_linearization_field(
        &self,
        observable: ffi::fullmag_fem_observable,
        node_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let len = node_count * 3;
        let mut flat = vec![0.0f64; len];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_linearization_field_f64(
                self.handle,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM copy_linearization_field failed"));
        }
        Ok(flat.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }

    #[allow(dead_code)]
    pub fn copy_scalar_field(
        &self,
        observable: ffi::fullmag_fem_observable,
        node_count: usize,
    ) -> Result<Vec<f64>, RunError> {
        let mut values = vec![0.0f64; node_count];
        let rc = unsafe {
            ffi::fullmag_fem_backend_copy_field_f64(
                self.handle,
                observable,
                values.as_mut_ptr(),
                values.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU copy scalar field failed"));
        }
        Ok(values)
    }

    pub(crate) fn magnetic_dof_count(&self) -> usize {
        self.magnetic_node_mask.len()
    }

    pub fn copy_m(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_demag_phi(&self, node_count: usize) -> Result<Vec<f64>, RunError> {
        self.copy_scalar_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_DEMAG_PHI,
            node_count,
        )
    }

    pub fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        let flat = magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let rc = unsafe {
            ffi::fullmag_fem_backend_upload_magnetization_f64(
                self.handle,
                flat.as_ptr(),
                flat.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU upload magnetization failed"));
        }
        Ok(())
    }

    pub(crate) fn export_accepted_control(
        &self,
        accepted_step: u64,
        accepted_time_s: f64,
    ) -> Result<Vec<u8>, RunError> {
        let mut bytes = vec![0; ffi::FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1];
        let mut written = 0;
        let rc = unsafe {
            ffi::fullmag_fem_backend_export_accepted_control_v1(
                self.handle,
                accepted_step,
                accepted_time_s,
                bytes.as_mut_ptr(),
                bytes.len() as u64,
                &mut written,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("exporting accepted native FEM controller state failed"));
        }
        if written == 0 || written > bytes.len() as u64 {
            return Err(RunError {
                message: "native FEM returned an invalid accepted controller state length".into(),
            });
        }
        bytes.truncate(written as usize);
        Ok(bytes)
    }

    pub(crate) fn append_cpu_poisson_checkpoint(
        &self,
        payload: &mut Vec<u8>,
    ) -> Result<usize, RunError> {
        let mut size = 0;
        let rc = unsafe {
            ffi::fullmag_fem_backend_export_cpu_poisson_v1(
                self.handle,
                std::ptr::null_mut(),
                0,
                &mut size,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK || size == 0 {
            return Err(self.last_error_or("querying the CPU Poisson checkpoint size failed"));
        }
        let offset = payload.len();
        let count = usize::try_from(size).map_err(|_| RunError {
            message: "CPU Poisson checkpoint size overflow".into(),
        })?;
        payload.try_reserve_exact(count).map_err(|e| RunError {
            message: format!("allocating the CPU Poisson checkpoint failed: {e}"),
        })?;
        payload.resize(offset + count, 0);
        let mut written = 0;
        let rc = unsafe {
            ffi::fullmag_fem_backend_export_cpu_poisson_v1(
                self.handle,
                payload[offset..].as_mut_ptr(),
                size,
                &mut written,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK || written != size {
            return Err(self.last_error_or("exporting the CPU Poisson checkpoint failed"));
        }
        Ok(count)
    }

    pub(crate) fn restore_cpu_poisson_checkpoint(&mut self, data: &[u8]) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fem_backend_restore_cpu_poisson_v1(
                self.handle,
                data.as_ptr(),
                data.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("restoring the CPU Poisson checkpoint failed"));
        }
        Ok(())
    }

    pub(crate) fn restore_accepted_state(
        &mut self,
        magnetization: &[[f64; 3]],
        accepted_step: u64,
        accepted_time_s: f64,
        waveform_origin_time_s: f64,
        control: &[u8],
    ) -> Result<(), RunError> {
        if control.is_empty() || control.len() > ffi::FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1 {
            return Err(RunError {
                message: "invalid accepted native FEM controller state length".into(),
            });
        }
        let flat = magnetization
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let rc = unsafe {
            ffi::fullmag_fem_backend_restore_accepted_state_v2(
                self.handle,
                flat.as_ptr(),
                flat.len() as u64,
                accepted_step,
                accepted_time_s,
                waveform_origin_time_s,
                control.as_ptr(),
                control.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("restoring accepted native FEM state failed"));
        }
        Ok(())
    }

    pub(crate) fn reconfigure_hysteresis_stage(
        &mut self,
        plan: &fullmag_ir::FemPlanIR,
    ) -> Result<(), RunError> {
        let dt_seconds = resolve_native_fem_plan_dt_seconds(plan)?;
        let relax_stop = native_fem_relax_stop_from_plan(plan);
        let adaptive_cfg = native_fem_adaptive_config_from_plan(plan)?;
        let config = ffi::fullmag_fem_hysteresis_stage_config_v1 {
            abi_version: ffi::FULLMAG_FEM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_hysteresis_stage_config_v1>() as u32,
            has_external_field: i32::from(plan.external_field.is_some()),
            precession_enabled: i32::from(native_fem_precession_enabled(plan)),
            adaptive_enabled: i32::from(adaptive_cfg.is_some()),
            reserved0: 0,
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),
            stage_start_time_s: plan.time_stage.start_time_s,
            waveform_origin_time_s: plan.time_stage.waveform_origin_time_s(),
            dt_seconds,
            relax_stop,
            adaptive_config: adaptive_cfg
                .as_ref()
                .map_or(std::ptr::null(), |cfg| &cfg.base as *const _),
            adaptive_config_v2: adaptive_cfg
                .as_ref()
                .map_or(std::ptr::null(), |cfg| cfg as *const _),
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_reconfigure_hysteresis_stage_v1(self.handle, &config)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM hysteresis stage reconfigure failed"));
        }
        self.energy_density_terms.external = plan.external_field.is_some();
        self.adaptive_max_error = plan
            .adaptive_timestep
            .as_ref()
            .filter(|adaptive| adaptive.rtol == 0.0)
            .map(|adaptive| adaptive.atol);
        self.backend_create_wall_time_ns = None;
        Ok(())
    }

    pub(crate) fn set_uniform_damping(&mut self, alpha: f64) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_set_uniform_damping_v1(self.handle, alpha) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM set_uniform_damping failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_alloc_ring(&mut self, slot_count: u32) -> Result<(), RunError> {
        let rc =
            unsafe { ffi::fullmag_fem_backend_supervisor_alloc_ring_v1(self.handle, slot_count) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM supervisor_alloc_ring failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_save_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_supervisor_save_slot_v1(self.handle, slot) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM supervisor_save_slot failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_restore_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_supervisor_restore_slot_v1(self.handle, slot) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM supervisor_restore_slot failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_perturb(
        &mut self,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fem_backend_supervisor_perturb_v1(self.handle, angle_rad, mode_flags, seed)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM supervisor_perturb failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_prepare_thermal(&mut self) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fem_backend_supervisor_prepare_thermal_v1(self.handle) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM supervisor_prepare_thermal failed"));
        }
        Ok(())
    }

    fn set_thermal_interval_offset(&mut self, offset: u64) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fem_backend_set_thermal_interval_offset_v1(self.handle, offset)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM thermal interval binding failed"));
        }
        Ok(())
    }

    pub(crate) fn set_thermal(
        &mut self,
        temperature_k: f64,
        thermal_seed: u64,
    ) -> Result<(), RunError> {
        // Resolve entropy here so the native field and recorded provenance use
        // the same seed. A zero seed asks the native setter to draw independently.
        let resolved_seed = if temperature_k > 0.0 {
            (thermal_seed != 0).then_some(thermal_seed)
                .or_else(|| resolve_fem_thermal_seed(Some(temperature_k), None))
        } else {
            None
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_set_thermal_v1(
                self.handle, temperature_k, resolved_seed.unwrap_or(0),
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM set_thermal failed"));
        }
        self.resolved_thermal_seed = resolved_seed;
        Ok(())
    }

    pub(crate) fn set_integrator(
        &mut self,
        integrator: fullmag_ir::IntegratorChoice,
    ) -> Result<(), RunError> {
        let native_integrator = match integrator {
            fullmag_ir::IntegratorChoice::Heun => {
                ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_HEUN
            }
            fullmag_ir::IntegratorChoice::Rk4 => {
                ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK4
            }
            fullmag_ir::IntegratorChoice::Rk23 => {
                ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK23_BS
            }
            fullmag_ir::IntegratorChoice::Rk45 => {
                ffi::fullmag_fem_integrator::FULLMAG_FEM_INTEGRATOR_RK45_DP54
            }
            other => {
                return Err(RunError {
                    message: format!(
                        "native FEM backend does not support integrator {other:?}; supported: Heun, Rk4, Rk23, Rk45"
                    ),
                });
            }
        };
        let rc = unsafe {
            ffi::fullmag_fem_backend_set_integrator_v1(self.handle, native_integrator)
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM set_integrator failed"));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub fn apply_demag_tangent(&mut self, delta_m: &[[f64; 3]]) -> Result<Vec<[f64; 3]>, RunError> {
        let delta_m_flat = delta_m
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let mut out_delta_h_demag = vec![0.0f64; delta_m_flat.len()];
        let rc = unsafe {
            ffi::fullmag_fem_backend_apply_demag_tangent_f64(
                self.handle,
                delta_m_flat.as_ptr(),
                delta_m_flat.len() as u64,
                out_delta_h_demag.as_mut_ptr(),
                out_delta_h_demag.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU apply demag tangent failed"));
        }
        Ok(out_delta_h_demag
            .chunks_exact(3)
            .map(|chunk| [chunk[0], chunk[1], chunk[2]])
            .collect())
    }

    #[allow(dead_code)]
    pub fn apply_demag_tangent_with_potential(
        &mut self,
        delta_m: &[[f64; 3]],
    ) -> Result<(Vec<[f64; 3]>, Vec<f64>), RunError> {
        let delta_m_flat = delta_m
            .iter()
            .flat_map(|value| value.iter().copied())
            .collect::<Vec<_>>();
        let mut out_delta_h_demag = vec![0.0f64; delta_m_flat.len()];
        let mut out_delta_phi = vec![0.0f64; delta_m.len()];
        let rc = unsafe {
            ffi::fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
                self.handle,
                delta_m_flat.as_ptr(),
                delta_m_flat.len() as u64,
                out_delta_h_demag.as_mut_ptr(),
                out_delta_h_demag.len() as u64,
                out_delta_phi.as_mut_ptr(),
                out_delta_phi.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU apply demag tangent with potential failed"));
        }
        Ok((
            out_delta_h_demag
                .chunks_exact(3)
                .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                .collect(),
            out_delta_phi,
        ))
    }

    pub fn snapshot_step_stats(&mut self, _node_count: usize) -> Result<StepStats, RunError> {
        self.capture_magnetic_stats(false)
    }

    pub(crate) fn static_field_probe_stats(&mut self) -> Result<StepStats, RunError> {
        self.capture_magnetic_stats(true)
    }

    fn capture_magnetic_stats(&mut self, static_probe: bool) -> Result<StepStats, RunError> {
        let mut stats = ffi::fullmag_fem_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            mx: 0.0,
            my: 0.0,
            mz: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            drive_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            magnetoelastic_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            demag_solve_count: 0,
            demag_linear_iterations: 0,
            demag_linear_residual: 0.0,
            wall_time_ns: 0,
            exchange_wall_time_ns: 0,
            demag_wall_time_ns: 0,
            demag_assemble_wall_time_ns: 0,
            demag_solve_wall_time_ns: 0,
            demag_solver_setup_wall_time_ns: 0,
            demag_solver_apply_wall_time_ns: 0,
            rk_transaction_capture_host_wall_time_ns: 0,
            rk_transaction_capture_device_elapsed_time_ns: 0,
            rk_transaction_capture_bytes: 0,
            rk_transaction_restore_host_wall_time_ns: 0,
            rk_transaction_restore_device_elapsed_time_ns: 0,
            rk_transaction_restore_bytes: 0,
            rk_transaction_rollback_count: 0,
            rk_transaction_commit_count: 0,
            rk_transaction_cpu_snapshot_allocation_count: 0,
            rk_transaction_peak_rss_bytes: 0,
            demag_hypre_wait_in_enqueue_wall_time_ns: 0,
            demag_hypre_host_api_wall_time_ns: 0,
            demag_hypre_device_elapsed_time_ns: 0,
            demag_hypre_wait_out_enqueue_wall_time_ns: 0,
            demag_hypre_event_wait_count: 0,
            demag_hypre_timed_solve_count: 0,
            demag_solver_setup_reused: 0,
            demag_recover_wall_time_ns: 0,
            demag_energy_wall_time_ns: 0,
            rhs_wall_time_ns: 0,
            extra_energy_wall_time_ns: 0,
            snapshot_wall_time_ns: 0,
            relaxation_preconditioner_wall_time_ns: 0,
            relaxation_state_copy_wall_time_ns: 0,
            relaxation_state_upload_wall_time_ns: 0,
            relaxation_retraction_wall_time_ns: 0,
            relaxation_gradient_wall_time_ns: 0,
            relaxation_metric_wall_time_ns: 0,
            relaxation_line_search_wall_time_ns: 0,
            relaxation_update_wall_time_ns: 0,
            relaxation_preconditioner_cache_hits: 0,
            relaxation_preconditioner_cache_misses: 0,
            error_estimate: 0.0,
            rejected_attempts: 0,
            dt_suggested: 0.0,
            rhs_evaluations: 0,
            fsal_reused: 0,
            requested_omp_threads: 0,
            effective_omp_threads: 0,
            cpu_thread_cap_reason:
                ffi::fullmag_fem_host_thread_policy_reason::FULLMAG_FEM_HOST_THREAD_POLICY_NONE
                    as i32,
            demag_amg_relax_type: 0,
            demag_amg_coarsening: 0,
            demag_amg_interpolation: 0,
            demag_amg_aggressive_coarsening: 0,
            demag_amg_strength_threshold: 0.0,
            demag_amg_strength_threshold_is_set: 0,
            demag_amg_max_levels: 0,
            demag_amg_max_levels_is_set: 0,
            demag_potential_order: 0,
            demag_potential_true_dof_count: 0,
            demag_variational_energy_joules: 0.0,
            demag_recovered_field_energy_joules: 0.0,
        };

        let rc = if static_probe {
            unsafe { ffi::fullmag_fem_backend_static_field_probe_v1(self.handle, &mut stats) }
        } else if self.stage_transport_provider.is_some() || self.stage_oersted_provider.is_some() {
            // The synchronous ABI borrows independent evaluators. A snapshot must
            // leave RK observations, warm starts and the common M2 cache untouched.
            let mut transport = self.stage_transport_provider.as_deref()
                .map(StageTransportProvider::for_observation);
            let mut oersted = self.stage_oersted_provider.as_deref().map(|source| {
                source.for_observation(transport.as_ref().and_then(StageTransportProvider::shared_source))
            });
            let torque_callback = transport.as_mut().map(StageTransportProvider::callback);
            let field_callback = oersted.as_mut().map(StageOerstedProvider::callback);
            unsafe {
                ffi::fullmag_fem_backend_snapshot_stats_with_sources_v1(
                    self.handle,
                    &mut stats,
                    torque_callback.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
                    field_callback.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
                )
            }
        } else {
            unsafe { ffi::fullmag_fem_backend_snapshot_stats(self.handle, &mut stats) }
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU snapshot_step_stats failed"));
        }

        let accepted_energy_proof: Option<(f64, f64, f64, f64)> = None;
        let torque_apm = validate_native_step_stats(&stats)?;
        let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules);
        let mut step_stats = StepStats {
            step: stats.step,
            time: stats.time_seconds,
            dt: stats.dt_seconds,
            mx: stats.mx,
            my: stats.my,
            mz: stats.mz,
            e_ex: stats.exchange_energy_joules,
            e_demag: stats.demag_energy_joules,
            e_ext: stats.external_energy_joules,
            e_drive: stats.drive_energy_joules,
            e_ani: stats.anisotropy_energy_joules,
            e_dmi,
            e_rotated_dmi,
            e_total: stats.total_energy_joules,
            max_dm_dt: stats.max_rhs_amplitude,
            max_h_eff: stats.max_effective_field_amplitude,
            max_h_demag: stats.max_demag_field_amplitude,
            max_torque_Apm: torque_apm,
            max_torque_T: torque_apm * crate::MU0,
            accepted_energy_proof_available: accepted_energy_proof.is_some(),
            accepted_energy_delta_j: accepted_energy_proof.map(|proof| proof.0),
            accepted_energy_roundoff_bound_j: accepted_energy_proof.map(|proof| proof.1),
            accepted_energy_delta_upper_j: accepted_energy_proof.map(|proof| proof.2),
            armijo_increment_rhs_j: accepted_energy_proof.map(|proof| proof.3),
            wall_time_ns: stats.wall_time_ns,
            exchange_wall_time_ns: stats.exchange_wall_time_ns,
            demag_wall_time_ns: stats.demag_wall_time_ns,
            demag_assemble_wall_time_ns: stats.demag_assemble_wall_time_ns,
            demag_solve_wall_time_ns: stats.demag_solve_wall_time_ns,
            demag_solver_setup_wall_time_ns: stats.demag_solver_setup_wall_time_ns,
            demag_solver_apply_wall_time_ns: stats.demag_solver_apply_wall_time_ns,
            rk_transaction_capture_host_wall_time_ns: stats
                .rk_transaction_capture_host_wall_time_ns,
            rk_transaction_capture_device_elapsed_time_ns: stats
                .rk_transaction_capture_device_elapsed_time_ns,
            rk_transaction_capture_bytes: stats.rk_transaction_capture_bytes,
            rk_transaction_restore_host_wall_time_ns: stats
                .rk_transaction_restore_host_wall_time_ns,
            rk_transaction_restore_device_elapsed_time_ns: stats
                .rk_transaction_restore_device_elapsed_time_ns,
            rk_transaction_restore_bytes: stats.rk_transaction_restore_bytes,
            rk_transaction_rollback_count: stats.rk_transaction_rollback_count,
            rk_transaction_commit_count: stats.rk_transaction_commit_count,
            rk_transaction_cpu_snapshot_allocation_count: stats
                .rk_transaction_cpu_snapshot_allocation_count,
            rk_transaction_peak_rss_bytes: stats.rk_transaction_peak_rss_bytes,
            demag_hypre_wait_in_enqueue_wall_time_ns: stats
                .demag_hypre_wait_in_enqueue_wall_time_ns,
            demag_hypre_host_api_wall_time_ns: stats.demag_hypre_host_api_wall_time_ns,
            demag_hypre_device_elapsed_time_ns: stats.demag_hypre_device_elapsed_time_ns,
            demag_hypre_wait_out_enqueue_wall_time_ns: stats
                .demag_hypre_wait_out_enqueue_wall_time_ns,
            demag_hypre_event_wait_count: stats.demag_hypre_event_wait_count,
            demag_hypre_timed_solve_count: stats.demag_hypre_timed_solve_count,
            demag_solver_setup_reused: stats.demag_solver_setup_reused != 0,
            demag_amg_relax_type: stats.demag_amg_relax_type,
            demag_amg_coarse_relax_type: self.gpu_demag_amg_coarse_relax_type()?,
            demag_amg_coarsening: stats.demag_amg_coarsening,
            demag_amg_interpolation: stats.demag_amg_interpolation,
            demag_amg_aggressive_coarsening: stats.demag_amg_aggressive_coarsening,
            demag_amg_strength_threshold: stats.demag_amg_strength_threshold,
            demag_amg_strength_threshold_is_set: stats.demag_amg_strength_threshold_is_set != 0,
            demag_amg_max_levels: stats.demag_amg_max_levels,
            demag_amg_max_levels_is_set: stats.demag_amg_max_levels_is_set != 0,
            demag_recover_wall_time_ns: stats.demag_recover_wall_time_ns,
            demag_energy_wall_time_ns: stats.demag_energy_wall_time_ns,
            rhs_wall_time_ns: stats.rhs_wall_time_ns,
            extra_energy_wall_time_ns: stats.extra_energy_wall_time_ns,
            snapshot_wall_time_ns: stats.snapshot_wall_time_ns,
            relaxation_preconditioner_wall_time_ns: stats.relaxation_preconditioner_wall_time_ns,
            relaxation_state_copy_wall_time_ns: stats.relaxation_state_copy_wall_time_ns,
            relaxation_state_upload_wall_time_ns: stats.relaxation_state_upload_wall_time_ns,
            relaxation_retraction_wall_time_ns: stats.relaxation_retraction_wall_time_ns,
            relaxation_gradient_wall_time_ns: stats.relaxation_gradient_wall_time_ns,
            relaxation_metric_wall_time_ns: stats.relaxation_metric_wall_time_ns,
            relaxation_line_search_wall_time_ns: stats.relaxation_line_search_wall_time_ns,
            relaxation_update_wall_time_ns: stats.relaxation_update_wall_time_ns,
            relaxation_preconditioner_cache_hits: stats.relaxation_preconditioner_cache_hits,
            relaxation_preconditioner_cache_misses: stats.relaxation_preconditioner_cache_misses,
            demag_solves: stats.demag_solve_count,
            poisson_iterations: stats.demag_linear_iterations,
            poisson_final_residual: stats.demag_linear_residual,
            demag_refreshed: stats.demag_solve_count > 0,
            requested_fem_omp_threads: stats.requested_omp_threads,
            effective_fem_omp_threads: stats.effective_omp_threads,
            fem_cpu_thread_cap_reason: stats.cpu_thread_cap_reason,
            ..StepStats::default()
        };
        copy_demag_diagnostics(&mut step_stats, &stats);
        self.apply_mechanics_energies_to_step_stats(
            stats.magnetoelastic_energy_joules,
            &mut step_stats,
        )?;
        step_stats.cpu_fixed_coupling = self.cpu_fixed_coupling_telemetry()?;
        self.apply_demag_solver_policy_to_step_stats(&mut step_stats);
        self.attach_representation_receipt(&mut step_stats)?;
        step_stats.per_object_scalars =
            if self.object_weights.len() == 1 && self.object_weights[0].0 == "free" {
                single_object_scalars("free", &step_stats)
            } else {
                weighted_object_scalars(&step_stats, &self.object_weights)
            };
        self.attach_native_object_average_m(&mut step_stats)?;
        self.attach_mtj_electrical_observables(&mut step_stats)?;
        self.attach_transfer_audit(&mut step_stats)?;
        Ok(step_stats)
    }

    fn attach_mtj_electrical_observables(&self, stats: &mut StepStats) -> Result<(), RunError> {
        if self.mtj_transport_info.is_some() {
            stats.mtj_electrical =
                Some(mtj_transport::query_electrical_observables_row(self.handle)?);
        }
        Ok(())
    }

    pub(crate) fn mtj_electrical_final_artifact(
        &self,
    ) -> Result<Option<crate::fdm::cpu::multilayer_mtj_driver::MtjElectricalFinalArtifactV1>, RunError>
    {
        let Some(info) = self.mtj_transport_info else {
            return Ok(None);
        };
        mtj_transport::build_final_electrical_artifact(self.handle, info).map(Some)
    }

    pub fn copy_h_ex(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
            node_count,
        )
    }

    pub fn copy_h_demag(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
            node_count,
        )
    }

    pub fn copy_h_ext(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EXT,
            node_count,
        )
    }

    pub fn copy_h_eff(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
            node_count,
        )
    }

    pub fn copy_torque(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_TORQUE,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_ani(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_dmi(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_mel(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_MEL,
            node_count,
        )
    }

    // FND-010 fix: add accessors for F-12 observables (cubic anisotropy, bulk DMI, Oersted, thermal)
    #[allow(dead_code)]
    pub fn copy_h_ani_cubic(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_dmi_bulk(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI_BULK,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_oe(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_OE,
            node_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_therm(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_THERM,
            node_count,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconfigure_mtj_circuit_for_sweep(
        &mut self,
        circ: &fullmag_ir::mtj::ResolvedFdmExternalCircuitIR,
        oersted_enabled: bool,
        oersted_lead_closure: fullmag_ir::mtj::MtjOerstedLeadClosureIR,
        field_line_h_basis_xyz: Option<&[f64]>,
        lockin_window_start_s: f64,
        lockin_window_end_s: Option<f64>,
        v_dc_baseline_v: f64,
    ) -> Result<(), RunError> {
        mtj_transport::reconfigure_circuit_for_sweep(
            self.handle,
            circ,
            oersted_enabled,
            oersted_lead_closure,
            field_line_h_basis_xyz,
            lockin_window_start_s,
            lockin_window_end_s,
            v_dc_baseline_v,
        )
    }

    pub(crate) fn mtj_electrical_summary_detail(&self) -> Result<(f64, f64, f64), RunError> {
        mtj_transport::query_electrical_summary_detail(self.handle)
    }

    pub(crate) fn compute_total_energy_density_for_vortex(
        &self,
        plan: &fullmag_ir::FemPlanIR,
        magnetization: &[[f64; 3]],
    ) -> Result<Vec<f64>, RunError> {
        let node_count = plan.mesh.nodes.len();
        if magnetization.len() != node_count
            || self.saturation_magnetisation_by_node.len() != node_count
            || self.magnetic_node_mask.len() != node_count
        {
            return Err(RunError {
                message: "native FEM vortex energy-density snapshot node count mismatch"
                    .to_string(),
            });
        }
        let mut values = vec![0.0_f64; node_count];
        for (name, prefactor) in self
            .energy_density_terms
            .observables_for("eden_total")
            .unwrap_or_default()
        {
            let obs = match name {
                "H_ex" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EX,
                "H_demag" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
                "H_ext" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_EXT,
                "H_ani" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_ANI,
                "H_dmi" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI,
                "H_dmi_bulk" => ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_H_DMI_BULK,
                other => {
                    return Err(RunError {
                        message: format!(
                            "native FEM vortex energy density encountered unsupported field '{other}'"
                        ),
                    });
                }
            };
            let field = self.copy_field(obs, node_count)?;
            if let Some(projection) = self.dg0_energy_projection.as_deref() {
                accumulate_dg0_field_dot_energy_density(
                    &mut values,
                    magnetization,
                    &field,
                    projection,
                    prefactor,
                )?;
            } else {
                accumulate_energy_density_term(
                    &mut values,
                    magnetization,
                    &field,
                    &self.saturation_magnetisation_by_node,
                    &self.magnetic_node_mask,
                    prefactor,
                )?;
            }
        }
        if let Some(cubic) = self.cubic_energy_density.as_deref() {
            accumulate_cubic_energy_density(
                &mut values,
                magnetization,
                cubic,
                &self.magnetic_node_mask,
            )?;
        }

        // Uniaxial -0.5 * mu0 * Ms * (m . H_ani) evaluates to -Ku1 * a^2 - 2 * Ku2 * a^4;
        // add +Ku2 * a^4 on active magnetic nodes to match exact -Ku1 * a^2 - Ku2 * a^4.
        let has_global_ku2 = plan
            .material
            .uniaxial_anisotropy_k2
            .is_some_and(|v| v != 0.0)
            || plan
                .material
                .ku2_field
                .as_ref()
                .is_some_and(|vals| vals.iter().any(|&v| v != 0.0));
        let has_region_ku2 = plan.region_materials.iter().any(|rm| {
            rm.material.uniaxial_anisotropy_k2.is_some_and(|v| v != 0.0)
                || rm
                    .material
                    .ku2_field
                    .as_ref()
                    .is_some_and(|vals| vals.iter().any(|&v| v != 0.0))
        });
        if has_global_ku2 || has_region_ku2 {
            let normalize_or_default = |v: [f64; 3], fallback: [f64; 3]| -> [f64; 3] {
                let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if n.is_finite() && n > 1.0e-18 {
                    [v[0] / n, v[1] / n, v[2] / n]
                } else {
                    fallback
                }
            };
            let default_axis = normalize_or_default(
                plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                [0.0, 0.0, 1.0],
            );
            let mut ku2_by_node = plan
                .material
                .ku2_field
                .as_ref()
                .filter(|vals| vals.len() == node_count)
                .cloned()
                .unwrap_or_else(|| {
                    vec![
                        plan.material.uniaxial_anisotropy_k2.unwrap_or(0.0);
                        node_count
                    ]
                });
            let mut axis_by_node: Vec<[f64; 3]> = plan
                .anisotropy_axis_field
                .as_ref()
                .filter(|vals| vals.len() == node_count)
                .map(|vals| {
                    vals.iter()
                        .map(|&v| normalize_or_default(v, default_axis))
                        .collect()
                })
                .unwrap_or_else(|| vec![default_axis; node_count]);

            if !plan.region_materials.is_empty()
                && (plan.material.ku2_field.is_none() || plan.anisotropy_axis_field.is_none())
            {
                let mut marker_map = std::collections::BTreeMap::new();
                for rm in &plan.region_materials {
                    marker_map.insert(rm.element_marker, &rm.material);
                }
                let mut ku2_w_sum = vec![0.0_f64; node_count];
                let mut vol_sum = vec![0.0_f64; node_count];
                let mut axis_w_sum = vec![[0.0_f64; 3]; node_count];
                let curved = curved_p1_cell_weights::<4>(&plan.mesh)?;
                for elem_idx in 0..plan.mesh.cells.types.len() {
                    let marker = plan.mesh.element_markers.get(elem_idx).copied().unwrap_or(0);
                    if marker == 0 && curved.is_some() {
                        continue;
                    }
                    let Some(mat) = marker_map.get(&marker).copied() else {
                        continue;
                    };
                    let Some(nodes) = plan.mesh.cells.item_nodes(elem_idx) else {
                        continue;
                    };
                    if nodes.is_empty() {
                        continue;
                    }
                    let elem_ku2 = mat.uniaxial_anisotropy_k2.unwrap_or(0.0);
                    let elem_ax = normalize_or_default(
                        mat.anisotropy_axis.unwrap_or(default_axis),
                        default_axis,
                    );
                    let equal_share = if curved.is_none() {
                        let pts: Vec<[f64; 3]> = nodes
                            .iter()
                            .filter_map(|&nid| plan.mesh.nodes.get(nid as usize).copied())
                            .collect();
                        let vol = if pts.len() == nodes.len() {
                            fullmag_ir::cell_volume(plan.mesh.cells.types[elem_idx], &pts)
                                .ok()
                                .filter(|v| v.is_finite() && *v > 0.0)
                                .unwrap_or(1.0)
                        } else {
                            1.0
                        };
                        vol / nodes.len() as f64
                    } else {
                        0.
                    };
                    for (local, &nid) in nodes.iter().enumerate() {
                        let w = curved.as_ref().map_or(equal_share, |m| m[elem_idx][local]);
                        let idx = nid as usize;
                        if idx < node_count {
                            ku2_w_sum[idx] += w * elem_ku2;
                            vol_sum[idx] += w;
                            axis_w_sum[idx][0] += w * elem_ax[0];
                            axis_w_sum[idx][1] += w * elem_ax[1];
                            axis_w_sum[idx][2] += w * elem_ax[2];
                        }
                    }
                }
                for idx in 0..node_count {
                    if vol_sum[idx] > 0.0 {
                        if plan.material.ku2_field.is_none() {
                            ku2_by_node[idx] = ku2_w_sum[idx] / vol_sum[idx];
                        }
                        if plan.anisotropy_axis_field.is_none() {
                            axis_by_node[idx] = normalize_or_default(axis_w_sum[idx], default_axis);
                        }
                    }
                }
            }

            for idx in 0..node_count {
                if !self.magnetic_node_mask[idx] {
                    continue;
                }
                let ku2_i = ku2_by_node[idx];
                if ku2_i.is_finite() && ku2_i != 0.0 {
                    let a = dot(magnetization[idx], axis_by_node[idx]);
                    let a2 = a * a;
                    values[idx] += ku2_i * a2 * a2;
                }
            }
        }
        Ok(values)
    }

    pub(crate) fn evaluate_vortex_core(
        &self,
        plan: &fullmag_ir::FemPlanIR,
        tracker: &mtj_transport::NativeFemVortexTrackerContext,
    ) -> Result<Option<fullmag_quantities::step_data::VortexCoreObservablesRow>, RunError> {
        let m = self.copy_m(plan.mesh.nodes.len())?;
        let e_total = self.compute_total_energy_density_for_vortex(plan, &m)?;
        Ok(mtj_transport::compute_fem_vortex_core(
            &plan.mesh,
            &tracker.fl_nodes,
            &tracker.fl_weights,
            &m,
            Some(&e_total),
            &tracker.config,
        ))
    }

    #[allow(dead_code)]
    pub(crate) fn mtj_tunnel_transport_resolved_solver(&self) -> Result<Option<String>, RunError> {
        if self.mtj_transport_info.is_none() {
            return Ok(None);
        }
        let state = mtj_transport::query_state(self.handle)?;
        let raw = state.resolved_solver;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let bytes: Vec<u8> = raw[..end].iter().map(|&b| b as u8).collect();
        let solver = String::from_utf8_lossy(&bytes).trim().to_string();
        Ok((!solver.is_empty()).then_some(solver))
    }

    pub fn begin_live_preview_snapshot(
        &self,
        request: &LivePreviewRequest,
    ) -> Result<NativeFemPreviewSnapshot, RunError> {
        let quantity = crate::quantities::normalize_quantity_id(&request.quantity)?;
        if quantity == QuantityId::FrozenSpins {
            let frozen_mask = self.frozen_mask.clone().ok_or_else(|| RunError {
                message: "native FEM preview 'frozen_spins': constraint is not active".to_string(),
            })?;
            return Ok(NativeFemPreviewSnapshot {
                handle: ptr::null_mut(),
                request: request.clone(),
                active_mask: Some(self.magnetic_node_mask.clone()),
                host_frozen_mask: Some(frozen_mask),
            });
        }
        let observable = fem_preview_observable(&request.quantity)?;
        let handle =
            unsafe { ffi::fullmag_fem_backend_begin_preview_snapshot(self.handle, observable) };
        if handle.is_null() {
            return Err(self.last_error_or("FEM GPU begin_preview_snapshot failed"));
        }
        let active_mask = (crate::quantities::quantity_spatial_domain(&request.quantity)
            == "magnetic_only")
            .then(|| self.magnetic_node_mask.clone());
        Ok(NativeFemPreviewSnapshot {
            handle,
            request: request.clone(),
            active_mask,
            host_frozen_mask: None,
        })
    }

    pub fn begin_energy_density_snapshot(
        &self,
        request: &LivePreviewRequest,
        node_count: usize,
        step: u64,
        time: f64,
        solver_dt: f64,
    ) -> Result<Option<NativeFemEnergyDensitySnapshot>, RunError> {
        let quantity = crate::quantities::normalized_quantity_name(&request.quantity)?;
        let Some(terms) = self.energy_density_terms.observables_for(quantity) else {
            return Ok(None);
        };
        let magnetization = self.begin_field_snapshot("m", step, time, solver_dt)?;
        let mut snapshots = Vec::with_capacity(terms.len());
        for (field, prefactor) in terms {
            snapshots.push((
                self.dg0_energy_projection.is_some(),
                prefactor,
                self.begin_field_snapshot(field, step, time, solver_dt)?,
            ));
        }
        Ok(Some(NativeFemEnergyDensitySnapshot {
            request: request.clone(),
            magnetization,
            terms: snapshots,
            cubic_energy_density: self
                .energy_density_terms
                .includes_cubic(quantity)
                .then(|| self.cubic_energy_density.clone())
                .flatten(),
            saturation_magnetisation_by_node: self.saturation_magnetisation_by_node.clone(),
            dg0_energy_projection: self.dg0_energy_projection.clone(),
            iec_density_projection: matches!(quantity, "eden_ex" | "eden_total")
                .then(|| self.iec_density_projection.clone()).flatten(),
            active_mask: self.magnetic_node_mask.clone(),
            node_count,
        }))
    }

    pub fn begin_field_snapshot(
        &self,
        name: &str,
        step: u64,
        time: f64,
        solver_dt: f64,
    ) -> Result<NativeFemFieldSnapshot, RunError> {
        let observable = fem_preview_observable(name)?;
        let handle =
            unsafe { ffi::fullmag_fem_backend_begin_field_snapshot(self.handle, observable) };
        if handle.is_null() {
            return Err(self.last_error_or("FEM GPU begin_field_snapshot failed"));
        }
        Ok(NativeFemFieldSnapshot {
            handle,
            name: name.to_string(),
            step,
            time,
            solver_dt,
        })
    }

    pub fn copy_live_preview_field(
        &self,
        request: &LivePreviewRequest,
        node_count: usize,
    ) -> Result<LivePreviewField, RunError> {
        let mut source = NativeFemCaptureFieldCache::new(|name| {
            self.copy_named_preview_vector_field(name, node_count)
        });
        self.copy_live_preview_field_with_source(request, node_count, &mut source)
    }

    // The H_ex/H_ext cache is owned by this synchronous batch and expires on return.
    pub(crate) fn copy_live_preview_fields_for_capture(
        &self,
        requests: &[LivePreviewRequest],
        node_count: usize,
    ) -> Result<Vec<(LivePreviewField, u64)>, RunError> {
        let mut source = NativeFemCaptureFieldCache::new(|name| {
            self.copy_named_preview_vector_field(name, node_count)
        });
        capture_requests_with_source(requests, &mut source, |request, source| {
            let started = std::time::Instant::now();
            let field = self.copy_live_preview_field_with_source(request, node_count, source)?;
            let wall_time_ns = started.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            Ok((field, wall_time_ns))
        })
    }

    pub(crate) fn sample_direct_spin_torque(
        &self,
        plan: &fullmag_ir::FemPlanIR,
        stats: &mut StepStats,
    ) -> Result<(), RunError> {
        let sot = plan.spin_torque_contract.as_ref().filter(|contract| {
            contract.formula_version == "prescribed_sot.fullmag.v1"
        });
        let stt = has_zhang_li_stt(plan) || has_slonczewski_stt(plan);
        if !stt && sot.is_none() {
            return Ok(());
        }
        let max_norm = |quantity| -> Result<f64, RunError> {
            let observable = fem_preview_observable(quantity)?;
            let field = self.copy_field(observable, plan.mesh.nodes.len())?;
            if field.iter().flatten().any(|value| !value.is_finite()) {
                return Err(RunError {
                    message: format!("native FEM {quantity} observation is non-finite"),
                });
            }
            Ok(field.iter().map(|[x, y, z]| x.hypot(*y).hypot(*z)).fold(0.0, f64::max))
        };
        let prescribed_sot_current_density_am2 = if let Some(contract) = sot {
            // The FEM SOT descriptor uses an absolute clock, including after resume.
            let multiplier = contract.sot_envelope.as_ref().map_or(Ok(1.0), |envelope| {
                crate::time_envelope::evaluate_time_envelope(envelope, stats.time)
            }).map_err(|message| RunError { message })?;
            let current = contract.sot_current_density.map(|density| density * multiplier);
            if current.is_some_and(|value| !value.is_finite()) {
                return Err(RunError {
                    message: "prescribed SOT current density observation is non-finite".to_owned(),
                });
            }
            current
        } else {
            None
        };
        stats.direct_spin_torque = Some(crate::DirectSpinTorqueSample {
            max_stt_per_s: stt.then(|| max_norm("torque_stt")).transpose()?,
            max_sot_per_s: sot.map(|_| max_norm("torque_sot")).transpose()?,
            prescribed_sot_current_density_am2,
        });
        Ok(())
    }

    fn copy_named_preview_vector_field(
        &self,
        name: &str,
        node_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let observable = if name == "m" {
            ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_M
        } else {
            fem_preview_observable(name)?
        };
        self.copy_field(observable, node_count)
    }

    fn copy_live_preview_field_with_source<Source: NativeFemPreviewFieldSource>(
        &self,
        request: &LivePreviewRequest,
        node_count: usize,
        source: &mut Source,
    ) -> Result<LivePreviewField, RunError> {
        if crate::quantities::normalize_quantity_id(&request.quantity)? == QuantityId::FrozenSpins {
            if node_count != self.magnetic_node_mask.len() {
                return Err(RunError {
                    message: format!(
                        "native FEM Frozen Spins preview requested {node_count} nodes for a {}-node carrier",
                        self.magnetic_node_mask.len()
                    ),
                });
            }
            let frozen_mask = self.frozen_mask.as_deref().ok_or_else(|| RunError {
                message: "native FEM preview 'frozen_spins': constraint is not active".to_string(),
            })?;
            return build_native_fem_frozen_spins_preview_field(
                request,
                frozen_mask,
                &self.magnetic_node_mask,
            );
        }
        if let Some(value) = copy_capture_quantity_value(
            &request.quantity,
            node_count,
            self.energy_density_terms,
            source,
            &self.saturation_magnetisation_by_node,
            &self.magnetic_node_mask,
            self.dg0_energy_projection.as_deref(),
            self.cubic_energy_density.as_deref(),
            self.iec_density_projection.as_deref(),
        )? {
            return Ok(match value {
                NativeFemCaptureQuantityValue::Vector(values) => {
                    let active_mask =
                        (crate::quantities::quantity_spatial_domain(&request.quantity)
                            == "magnetic_only")
                            .then(|| self.magnetic_node_mask.as_ref().to_vec());
                    build_mesh_preview_field_with_active_mask(
                        request,
                        values.as_slice(),
                        active_mask,
                    )
                }
                NativeFemCaptureQuantityValue::Energy {
                    values,
                    conservative_dg0,
                } => build_native_fem_energy_density_preview_field(
                    request,
                    &values,
                    self.magnetic_node_mask.as_ref().to_vec(),
                    conservative_dg0,
                ),
            });
        }
        let quantity = crate::quantities::normalized_quantity_name(&request.quantity)?;
        let values = if matches!(quantity, "H_demag" | "H_eff") {
            // The direct device cache is magnetic-domain data. The snapshot
            // path recovers full-domain demag and composes H_eff for Airbox.
            let values = self
                .begin_field_snapshot(quantity, 0, 0.0, 0.0)?
                .into_vector_field()?;
            if values.len() != node_count {
                return Err(RunError {
                    message: format!(
                        "native FEM preview '{}' returned {} nodes, expected {}",
                        quantity,
                        values.len(),
                        node_count
                    ),
                });
            }
            values
        } else {
            source.vector_field(quantity)?.into_vec()
        };
        let active_mask = (crate::quantities::quantity_spatial_domain(&request.quantity)
            == "magnetic_only")
            .then(|| self.magnetic_node_mask.as_ref().to_vec());
        Ok(build_mesh_preview_field_with_active_mask(
            request,
            &values,
            active_mask,
        ))
    }

    pub fn device_info(&self) -> Result<DeviceInfo, RunError> {
        let mut info = ffi::fullmag_fem_device_info {
            name: [0; 128],
            is_gpu_enabled: 0,
            compute_capability_major: 0,
            compute_capability_minor: 0,
            driver_version: 0,
            runtime_version: 0,
            gpu_memory_free_bytes: 0,
            gpu_memory_total_bytes: 0,
        };

        let rc = unsafe { ffi::fullmag_fem_backend_get_device_info(self.handle, &mut info) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU get_device_info failed"));
        }

        Ok(DeviceInfo::from_ffi(info))
    }

    fn stage_completion_snapshot_ffi(&self) -> Result<ffi::fullmag_fem_stage_completion, RunError> {
        let mut completion = ffi::fullmag_fem_stage_completion {
            has_reason: 0,
            reason: ffi::fullmag_fem_stage_stop_reason::FULLMAG_FEM_STAGE_STOP_REASON_TORQUE as i32,
            has_metric_name: 0,
            metric_name: [0; 64],
            metric_value: 0.0,
            threshold: 0.0,
            relaxation_controller_policy_version: 0,
            torque_confirmation_samples_required: 0,
            torque_confirmation_samples_current: 0,
            energy_rejected_attempts: 0,
            controller_tightening_count: 0,
            controller_at_floor: 0,
            energy_increase_relative_tolerance: 0.0,
            energy_increase_absolute_tolerance_j: 0.0,
            controller_tightening_factor: 0.0,
            max_error_floor: 0.0,
        };
        let rc = unsafe { ffi::fullmag_fem_backend_stage_completion(self.handle, &mut completion) };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("FEM GPU stage_completion failed"));
        }
        Ok(completion)
    }

    pub fn stage_completion(&self) -> Result<Option<StageCompletionIR>, RunError> {
        Ok(stage_completion_from_ffi(
            self.stage_completion_snapshot_ffi()?,
        ))
    }

    fn last_error_or(&self, fallback: &str) -> RunError {
        let err = unsafe { ffi::fullmag_fem_backend_last_error(self.handle) };
        let msg = if err.is_null() {
            fallback.to_string()
        } else {
            let message = unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string();
            if message.trim().is_empty() {
                fallback.to_string()
            } else {
                message
            }
        };
        RunError { message: msg }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemPreviewSnapshot {
    pub fn into_live_preview_field(mut self) -> Result<LivePreviewField, RunError> {
        if let Some(frozen_mask) = self.host_frozen_mask.take() {
            let active_mask = self.active_mask.take().ok_or_else(|| RunError {
                message: "native FEM Frozen Spins preview is missing its magnetic carrier mask"
                    .to_string(),
            })?;
            return build_native_fem_frozen_spins_preview_field(
                &self.request,
                &frozen_mask,
                &active_mask,
            );
        }
        let mut data: *const std::ffi::c_void = ptr::null();
        let mut len_bytes = 0u64;
        let mut desc = ffi::fullmag_fem_snapshot_desc {
            node_count: 0,
            component_count: 0,
            scalar_bytes: 0,
            scalar_type: ffi::fullmag_fem_snapshot_scalar_type::FULLMAG_FEM_SNAPSHOT_SCALAR_F64,
        };
        let rc = unsafe {
            ffi::fullmag_fem_preview_snapshot_wait(
                self.handle,
                &mut data,
                &mut len_bytes,
                &mut desc,
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(RunError {
                message: "waiting for native FEM preview snapshot failed".to_string(),
            });
        }
        if desc.component_count != 3 || desc.scalar_bytes as usize != std::mem::size_of::<f64>() {
            return Err(RunError {
                message: "native FEM preview snapshot returned unsupported layout".to_string(),
            });
        }
        let expected_len = (desc.node_count as usize).saturating_mul(desc.component_count as usize);
        if len_bytes as usize != expected_len.saturating_mul(std::mem::size_of::<f64>()) {
            return Err(RunError {
                message: "native FEM preview snapshot returned mismatched payload length"
                    .to_string(),
            });
        }
        let values = unsafe { std::slice::from_raw_parts(data.cast::<f64>(), expected_len) }
            .chunks_exact(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect::<Vec<_>>();
        Ok(build_mesh_preview_field_with_active_mask(
            &self.request,
            &values,
            self.active_mask
                .take()
                .map(|active_mask| active_mask.as_ref().to_vec()),
        ))
    }
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn accumulate_energy_density_term(
    values: &mut [f64],
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
    saturation_magnetisation_by_node: &[f64],
    active_mask: &[bool],
    prefactor: f64,
) -> Result<(), RunError> {
    let node_count = values.len();
    if magnetization.len() != node_count
        || field.len() != node_count
        || saturation_magnetisation_by_node.len() != node_count
        || active_mask.len() != node_count
    {
        return Err(RunError {
            message: "native FEM energy-density snapshot returned mismatched node count"
                .to_string(),
        });
    }
    for index in 0..node_count {
        if active_mask[index] {
            values[index] += prefactor
                * MU0
                * saturation_magnetisation_by_node[index]
                * dot(magnetization[index], field[index]);
        }
    }
    Ok(())
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn tetrahedron_volume(nodes: &[[f64; 3]], element: [u32; 4]) -> Result<f64, RunError> {
    let [a, b, c, d] = element.map(|index| {
        nodes.get(index as usize).copied().ok_or_else(|| RunError {
            message: format!("DG0 energy projection tetrahedron references missing node {index}"),
        })
    });
    let [a, b, c, d] = [a?, b?, c?, d?];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let ad = [d[0] - a[0], d[1] - a[1], d[2] - a[2]];
    let cross = [
        ac[1] * ad[2] - ac[2] * ad[1],
        ac[2] * ad[0] - ac[0] * ad[2],
        ac[0] * ad[1] - ac[1] * ad[0],
    ];
    let volume = dot(ab, cross).abs() / 6.0;
    if !volume.is_finite() || volume <= 0.0 {
        return Err(RunError {
            message: "DG0 energy projection requires positive finite tetrahedron volumes"
                .to_string(),
        });
    }
    Ok(volume)
}

#[cfg(all(test, feature = "fem-gpu"))]
fn tetra_dg0_p1_dot_integral(
    nodes: &[[f64; 3]],
    elements: &[[u32; 4]],
    magnetic_elements: &[bool],
    saturation_magnetisation_by_element: &[f64],
    left: &[[f64; 3]],
    right: &[[f64; 3]],
) -> Result<f64, RunError> {
    if elements.len() != magnetic_elements.len()
        || elements.len() != saturation_magnetisation_by_element.len()
        || left.len() != nodes.len()
        || right.len() != nodes.len()
    {
        return Err(RunError {
            message: "DG0 energy projection topology/material/field lengths differ".to_string(),
        });
    }
    let mut integral = 0.0;
    for (element_index, element) in elements.iter().copied().enumerate() {
        if !magnetic_elements[element_index] {
            continue;
        }
        let ms = saturation_magnetisation_by_element[element_index];
        if !ms.is_finite() || ms < 0.0 {
            return Err(RunError {
                message: format!(
                    "DG0 energy projection requires non-negative finite Ms on magnetic element {element_index}"
                ),
            });
        }
        if ms == 0.0 {
            continue;
        }
        let volume = tetrahedron_volume(nodes, element)?;
        let mut left_sum = [0.0; 3];
        let mut right_sum = [0.0; 3];
        let mut diagonal = 0.0;
        for node in element {
            let node = node as usize;
            let left_value = left.get(node).ok_or_else(|| RunError {
                message: format!("DG0 energy projection left field omits node {node}"),
            })?;
            let right_value = right.get(node).ok_or_else(|| RunError {
                message: format!("DG0 energy projection right field omits node {node}"),
            })?;
            diagonal += dot(*left_value, *right_value);
            for component in 0..3 {
                left_sum[component] += left_value[component];
                right_sum[component] += right_value[component];
            }
        }
        // Exact P1 tetra identity: integral (u . v) dV =
        // V/20 * (sum_i u_i . v_i + (sum_i u_i) . (sum_i v_i)).
        integral += ms * volume / 20.0 * (diagonal + dot(left_sum, right_sum));
    }
    Ok(integral)
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn conservative_dg0_p1_dot_projection(
    nodes: &[[f64; 3]],
    elements: &[[u32; 4]],
    magnetic_elements: &[bool],
    saturation_magnetisation_by_element: &[f64],
    curved_mass: Option<&[[f64; 10]]>,
    left: &[[f64; 3]],
    right: &[[f64; 3]],
) -> Result<Vec<f64>, RunError> {
    if curved_mass.is_some_and(|mass| mass.len() != elements.len())
        || elements.len() != magnetic_elements.len()
        || elements.len() != saturation_magnetisation_by_element.len()
        || left.len() != nodes.len()
        || right.len() != nodes.len()
    {
        return Err(RunError {
            message: "DG0 energy projection topology/material/field lengths differ".to_string(),
        });
    }
    let mut nodal_energy = vec![0.0; nodes.len()];
    let mut nodal_lumped_volume = vec![0.0; nodes.len()];
    for (element_index, element) in elements.iter().copied().enumerate() {
        if !magnetic_elements[element_index] {
            continue;
        }
        let ms = saturation_magnetisation_by_element[element_index];
        if !ms.is_finite() || ms < 0.0 {
            return Err(RunError {
                message: format!(
                    "DG0 energy projection requires non-negative finite Ms on magnetic element {element_index}"
                ),
            });
        }
        if ms == 0.0 {
            continue;
        }
        if let Some(mass) = curved_mass {
            let ids = element.map(|id| id as usize);
            if ids.iter().any(|&i| i >= nodes.len()) {
                return Err(RunError {
                    message: format!("Curved DG0 cell {element_index} references an absent node"),
                });
            }
            // Integrate the scalar product with all ten moments, then assign
            // the cell mean with the actual P1 row sums. This preserves the
            // weak integral after re-integration of the nodal projection.
            let mut energy = 0.;
            let mut weights = [0.; 4];
            let mut next = 0;
            for i in 0..4 {
                for j in i..4 {
                    let entry = mass[element_index][next];
                    next += 1;
                    energy += entry * dot(left[ids[i]], right[ids[j]]);
                    weights[i] += entry;
                    if i != j {
                        energy += entry * dot(left[ids[j]], right[ids[i]]);
                        weights[j] += entry;
                    }
                }
            }
            let volume = weights.iter().sum::<f64>();
            let mean = ms * energy / volume;
            if !volume.is_finite() || volume <= 0. || !mean.is_finite() {
                return Err(RunError {
                    message: format!("Invalid curved DG0 energy or volume at cell {element_index}"),
                });
            }
            for (node, weight) in ids.into_iter().zip(weights) {
                nodal_energy[node] += mean * weight;
                nodal_lumped_volume[node] += weight;
            }
            continue;
        }
        let volume = tetrahedron_volume(nodes, element)?;
        let mut left_sum = [0.0; 3];
        let mut right_sum = [0.0; 3];
        let mut diagonal = 0.0;
        for node in element {
            let node = node as usize;
            let left_value = left.get(node).ok_or_else(|| RunError {
                message: format!("DG0 energy projection left field omits node {node}"),
            })?;
            let right_value = right.get(node).ok_or_else(|| RunError {
                message: format!("DG0 energy projection right field omits node {node}"),
            })?;
            diagonal += dot(*left_value, *right_value);
            for component in 0..3 {
                left_sum[component] += left_value[component];
                right_sum[component] += right_value[component];
            }
        }
        let element_integral = ms * volume / 20.0 * (diagonal + dot(left_sum, right_sum));
        for node in element {
            let node = node as usize;
            nodal_energy[node] += element_integral / 4.0;
            nodal_lumped_volume[node] += volume / 4.0;
        }
    }
    Ok(nodal_energy
        .into_iter()
        .zip(nodal_lumped_volume)
        .map(|(energy, volume)| if volume > 0.0 { energy / volume } else { 0.0 })
        .collect())
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn accumulate_dg0_field_dot_energy_density(
    values: &mut [f64],
    magnetization: &[[f64; 3]],
    field: &[[f64; 3]],
    projection: &Dg0EnergyProjection,
    prefactor: f64,
) -> Result<(), RunError> {
    if values.len() != projection.nodes.len() {
        return Err(RunError {
            message: "DG0 energy projection output/node lengths differ".to_string(),
        });
    }
    let projected = conservative_dg0_p1_dot_projection(
        &projection.nodes,
        &projection.elements,
        &projection.magnetic_elements,
        &projection.saturation_magnetisation_by_element,
        projection.curved_mass.as_deref(),
        magnetization,
        field,
    )?;
    for (value, contribution) in values.iter_mut().zip(projected) {
        *value += prefactor * MU0 * contribution;
    }
    Ok(())
}

#[cfg(all(test, feature = "fem-gpu"))]
fn tetra_p1_scalar_integral(
    nodes: &[[f64; 3]],
    elements: &[[u32; 4]],
    magnetic_elements: &[bool],
    values: &[f64],
) -> Result<f64, RunError> {
    if elements.len() != magnetic_elements.len() || values.len() != nodes.len() {
        return Err(RunError {
            message: "P1 scalar integration topology/field lengths differ".to_string(),
        });
    }
    let mut integral = 0.0;
    for (element_index, element) in elements.iter().copied().enumerate() {
        if !magnetic_elements[element_index] {
            continue;
        }
        let volume = tetrahedron_volume(nodes, element)?;
        let mut sum = 0.0;
        for node in element {
            sum += values[node as usize];
        }
        integral += volume * sum / 4.0;
    }
    Ok(integral)
}

#[cfg(any(test, feature = "fem-gpu", feature = "fem-native"))]
fn accumulate_cubic_energy_density(
    values: &mut [f64],
    magnetization: &[[f64; 3]],
    cubic: &NativeFemCubicEnergyDensity,
    active_mask: &[bool],
) -> Result<(), RunError> {
    let node_count = values.len();
    if magnetization.len() != node_count
        || cubic.kc1_by_node.len() != node_count
        || cubic.kc2_by_node.len() != node_count
        || cubic.kc3_by_node.len() != node_count
        || active_mask.len() != node_count
    {
        return Err(RunError {
            message: "native FEM cubic energy-density snapshot returned mismatched node count"
                .to_string(),
        });
    }
    let axis3 = [
        cubic.axis1[1] * cubic.axis2[2] - cubic.axis1[2] * cubic.axis2[1],
        cubic.axis1[2] * cubic.axis2[0] - cubic.axis1[0] * cubic.axis2[2],
        cubic.axis1[0] * cubic.axis2[1] - cubic.axis1[1] * cubic.axis2[0],
    ];
    for index in 0..node_count {
        if !active_mask[index] {
            continue;
        }
        let m1 = dot(magnetization[index], cubic.axis1);
        let m2 = dot(magnetization[index], cubic.axis2);
        let m3 = dot(magnetization[index], axis3);
        let m1_sq = m1 * m1;
        let m2_sq = m2 * m2;
        let m3_sq = m3 * m3;
        let sigma = m1_sq * m2_sq + m2_sq * m3_sq + m1_sq * m3_sq;
        values[index] += cubic.kc1_by_node[index] * sigma
            + cubic.kc2_by_node[index] * m1_sq * m2_sq * m3_sq
            + cubic.kc3_by_node[index] * sigma * sigma;
    }
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemEnergyDensitySnapshot {
    pub fn into_live_preview_field(self) -> Result<LivePreviewField, RunError> {
        let request = self.request.clone();
        let mask = self.active_mask.clone();
        let conservative = self.terms.iter().any(|(dg0, _, _)| *dg0);
        let values = self.into_density_values()?;
        Ok(build_native_fem_energy_density_preview_field(
            &request, &values, mask.as_ref().to_vec(), conservative,
        ))
    }

    pub(crate) fn into_density_values(self) -> Result<Vec<f64>, RunError> {
        let magnetization = self.magnetization.into_vector_field()?;
        if magnetization.len() != self.node_count
            || self.saturation_magnetisation_by_node.len() != self.node_count
        {
            return Err(RunError {
                message: "native FEM energy-density snapshot returned mismatched node count"
                    .to_string(),
            });
        }
        let mut values = vec![0.0; self.node_count];
        for (conservative, prefactor, snapshot) in self.terms {
            let field = snapshot.into_vector_field()?;
            if conservative {
                let projection = self
                    .dg0_energy_projection
                    .as_deref()
                    .ok_or_else(|| RunError {
                        message: "DG0 energy projection metadata is missing".to_string(),
                    })?;
                accumulate_dg0_field_dot_energy_density(
                    &mut values,
                    &magnetization,
                    &field,
                    projection,
                    prefactor,
                )?;
                continue;
            }
            accumulate_energy_density_term(
                &mut values,
                &magnetization,
                &field,
                &self.saturation_magnetisation_by_node,
                &self.active_mask,
                prefactor,
            )?;
        }
        if let Some(cubic) = self.cubic_energy_density.as_deref() {
            accumulate_cubic_energy_density(&mut values, &magnetization, cubic, &self.active_mask)?;
        }
        if let Some(projection) = self.iec_density_projection.as_deref() {
            projection.accumulate(&mut values, &magnetization)?;
        }
        Ok(values)
    }
}

#[cfg(all(test, feature = "fem-gpu"))]
mod task5_energy_density_tests {
    use super::*;

    #[test]
    fn task5_energy_density_terms_keep_distinct_native_operators() {
        let terms = NativeFemEnergyDensityTerms {
            exchange: true,
            demag: true,
            external: true,
            uniaxial_anisotropy: true,
            cubic_anisotropy: true,
            interfacial_dmi: true,
            bulk_dmi: true,
        };

        assert_eq!(
            terms.observables_for("eden_ani"),
            Some(vec![("H_ani", -0.5)])
        );
        assert!(terms.includes_cubic("eden_ani"));
        assert_eq!(
            terms.observables_for("eden_dmi"),
            Some(vec![("H_dmi", -0.5), ("H_dmi_bulk", -0.5)])
        );
        assert_eq!(
            terms.observables_for("eden_total"),
            Some(vec![
                ("H_ex", -0.5),
                ("H_demag", -0.5),
                ("H_ext", -1.0),
                ("H_ani", -0.5),
                ("H_dmi", -0.5),
                ("H_dmi_bulk", -0.5),
            ])
        );
        assert!(terms.includes_cubic("eden_total"));
    }

    #[test]
    fn task5_cubic_energy_density_uses_native_kc1_kc2_kc3_polynomial() {
        let cubic = NativeFemCubicEnergyDensity {
            kc1_by_node: vec![2.0, 11.0].into(),
            kc2_by_node: vec![3.0, 13.0].into(),
            kc3_by_node: vec![5.0, 17.0].into(),
            axis1: [1.0, 0.0, 0.0],
            axis2: [0.0, 1.0, 0.0],
        };
        let mut values = vec![0.0, 23.0];
        accumulate_cubic_energy_density(
            &mut values,
            &[[0.5, 0.5, std::f64::consts::FRAC_1_SQRT_2], [1.0, 0.0, 0.0]],
            &cubic,
            &[true, false],
        )
        .expect("cubic energy density");

        assert!((values[0] - 1.20703125).abs() < 1.0e-14, "{values:?}");
        assert_eq!(values[1], 23.0, "nonmagnetic node must remain masked");
    }

    #[test]
    fn curved_dg0_projection_uses_cell_moments() {
        let elements = [[0, 1, 2, 3], [0, 2, 1, 4]];
        let mut mesh = fullmag_ir::MeshIR::from_legacy_tet4(
            "curved-dg0".into(),
            vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0., 0., -1.]],
            elements.to_vec(), vec![1, 2], vec![], vec![], vec![], vec![], Default::default(),
        );
        let edges = vec![
            [0, 1], [0, 2], [0, 3], [0, 4], [1, 2], [1, 3], [1, 4], [2, 3], [2, 4],
        ];
        let mut points_m: Vec<_> = edges.iter().map(|&[a, b]| {
            std::array::from_fn(|j| 0.5 * (mesh.nodes[a as usize][j] + mesh.nodes[b as usize][j]))
        }).collect();
        // det J_0 = 1 + .8(lambda_0 - lambda_3), det J_1 = 1.
        // Cell volumes agree, but the local masses do not.
        points_m[2][2] = 0.7;
        mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR { edges, points_m });
        let ms = [2., 8.];
        let projected = project_element_scalars_to_nodes(&mesh, &ms).unwrap();
        let expected = [(1.16 * 2. + 8.) / 2.16, 5., 5., 2., 8.];
        for (actual, target) in projected.iter().zip(expected) {
            assert!((actual - target).abs() < 1e-12);
        }
        let mut field = [[0.; 3]; 5];
        field[0] = [1., 0., 0.];
        let local = curved_p1_cell_weights::<10>(&mesh).unwrap().unwrap();
        let density = conservative_dg0_p1_dot_projection(
            &mesh.nodes, &elements, &[true, true], &ms, Some(&local), &field, &field,
        ).unwrap();
        // Integrate the projected scalar with independently derived row sums.
        let weights = [2.16, 2., 2., 0.84, 1.];
        let integral = density.iter().zip(weights).map(|(d, w)| d * w / 24.).sum::<f64>();
        let exact = (2. * (1. + 0.8 / 3.) + 8.) / 60.;
        assert!((integral - exact).abs() < 1e-13);
        assert!(conservative_dg0_p1_dot_projection(
            &mesh.nodes, &elements, &[true, true], &ms, Some(&local[..1]), &field, &field,
        ).is_err());
        mesh.element_markers[1] = 0;
        assert_eq!(project_element_scalars_to_nodes(&mesh, &ms).unwrap(), vec![2., 2., 2., 2., 0.]);
        mesh.quadratic_geometry.as_mut().unwrap().points_m[2][2] = 0.751;
        assert!(project_element_scalars_to_nodes(&mesh, &ms).is_err());
    }

    #[test]
    fn task5_dg0_ms_projection_is_volume_lumped_at_shared_nodes() {
        let mesh = fullmag_ir::MeshIR {
            mesh_name: "two-tetrahedra".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, 0.0, 2.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 1, 2, 4]]),
            element_markers: vec![1, 2],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(Vec::new()),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            quadratic_geometry: None,
            per_domain_quality: Default::default(),
        };

        let projected =
            project_element_scalars_to_nodes(&mesh, &[2.0, 8.0]).expect("valid DG0 projection");
        assert_eq!(projected, vec![6.0, 6.0, 6.0, 2.0, 8.0]);
    }

    #[test]
    fn task5_dg0_field_dot_energy_terms_preserve_weak_form_energy() {
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -2.0],
        ];
        let elements = vec![[0, 1, 2, 3], [0, 1, 2, 4]];
        let ms_element = vec![1.0, 3.0];
        let a = -3.0 + 2.0 * 2.0_f64.sqrt();
        let magnetization = vec![
            [1.0, 0.0, 0.0],
            [a, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        let field = magnetization.clone();

        let projected_ms = vec![7.0 / 3.0, 7.0 / 3.0, 7.0 / 3.0, 1.0, 3.0];
        let old_nodal_density = magnetization
            .iter()
            .zip(&field)
            .zip(&projected_ms)
            .map(|((m, h), ms)| ms * dot(*m, *h))
            .collect::<Vec<_>>();
        let old_integral =
            tetra_p1_scalar_integral(&nodes, &elements, &[true, true], &old_nodal_density)
                .expect("old nodal projection integral");
        let weak_form_integral = tetra_dg0_p1_dot_integral(
            &nodes,
            &elements,
            &[true, true],
            &ms_element,
            &magnetization,
            &field,
        )
        .expect("weak-form integral");
        assert!((old_integral / weak_form_integral - 3.0).abs() < 1.0e-12);

        let projected = conservative_dg0_p1_dot_projection(
            &nodes,
            &elements,
            &[true, true],
            &ms_element,
            None,
            &magnetization,
            &field,
        )
        .expect("conservative DG0 projection");
        let projected_integral =
            tetra_p1_scalar_integral(&nodes, &elements, &[true, true], &projected)
                .expect("conservative projection integral");
        assert!((projected_integral - weak_form_integral).abs() < 1.0e-14);

        let demag_field = field
            .iter()
            .map(|value| [0.25 * value[0], value[1], value[2]])
            .collect::<Vec<_>>();
        let external_field = vec![[0.4, -0.2, 0.1]; nodes.len()];
        let projection = Dg0EnergyProjection {
            curved_mass: None,
            nodes: nodes.clone().into(),
            elements: elements.clone().into(),
            magnetic_elements: vec![true, true].into(),
            saturation_magnetisation_by_element: ms_element.clone().into(),
        };
        let terms = [
            ("exchange", field.as_slice(), -0.5),
            ("demag", demag_field.as_slice(), -0.5),
            ("external", external_field.as_slice(), -1.0),
        ];
        let mut total_values = vec![0.0; nodes.len()];
        let mut expected_total = 0.0;
        for (name, term_field, prefactor) in terms {
            let expected = prefactor
                * MU0
                * tetra_dg0_p1_dot_integral(
                    &nodes,
                    &elements,
                    &[true, true],
                    &ms_element,
                    &magnetization,
                    term_field,
                )
                .expect("term weak-form integral");
            let mut term_values = vec![0.0; nodes.len()];
            accumulate_dg0_field_dot_energy_density(
                &mut term_values,
                &magnetization,
                term_field,
                &projection,
                prefactor,
            )
            .expect("term conservative projection");
            let actual = tetra_p1_scalar_integral(&nodes, &elements, &[true, true], &term_values)
                .expect("term projected integral");
            assert!(
                (actual - expected).abs() < 1.0e-20,
                "{name}: {actual} != {expected}"
            );
            for (total, term) in total_values.iter_mut().zip(term_values) {
                *total += term;
            }
            expected_total += expected;
        }
        let actual_total =
            tetra_p1_scalar_integral(&nodes, &elements, &[true, true], &total_values)
                .expect("total projected integral");
        assert!((actual_total - expected_total).abs() < 1.0e-20);
    }

    #[test]
    fn async_energy_density_uses_per_node_ms_and_preserves_mask() {
        let magnetization = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let field = [[2.0, 0.0, 0.0], [0.0, 3.0, 0.0]];
        let mut values = vec![0.0; 2];

        accumulate_energy_density_term(
            &mut values,
            &magnetization,
            &field,
            &[4.0, 5.0],
            &[true, false],
            -0.5,
        )
        .expect("matching energy-density inputs");

        assert_eq!(values, vec![-4.0 * MU0, 0.0]);
    }
}

#[cfg(any(test, feature = "fem-native"))]
fn checked_fem_snapshot_value_count(
    data: *const std::ffi::c_void,
    nodes: u64,
    components: u32,
    scalar_bytes: u32,
    len_bytes: u64,
) -> Result<usize, &'static str> {
    if !matches!(components, 1 | 3) || scalar_bytes != std::mem::size_of::<f64>() as u32 {
        return Err("unsupported FP64 layout");
    }
    let expected = nodes
        .checked_mul(u64::from(components))
        .and_then(|count| count.checked_mul(u64::from(scalar_bytes)));
    if expected != Some(len_bytes) || isize::try_from(len_bytes).is_err() {
        return Err("invalid FP64 byte count");
    }
    let bytes = len_bytes as usize; // bounded by isize::MAX above
    if bytes != 0
        && (data.is_null()
            || !data.cast::<f64>().is_aligned()
            || data.addr().checked_add(bytes).is_none())
    {
        return Err("invalid FP64 buffer address");
    }
    Ok(bytes / std::mem::size_of::<f64>())
}

#[cfg(test)]
mod fem_snapshot_buffer_tests {
    use super::checked_fem_snapshot_value_count as check;
    use std::{ffi::c_void, mem::align_of, ptr};

    #[test]
    fn fp64_snapshot_slices_require_matching_lengths_and_an_addressable_buffer() {
        let values = [0.0_f64; 6];
        let p = values.as_ptr().cast::<c_void>();
        assert_eq!(check(p, 2, 3, 8, 48), Ok(6));
        assert_eq!(check(p, 6, 1, 8, 48), Ok(6));
        assert_eq!(check(ptr::null(), 0, 3, 8, 0), Ok(0));
        assert!(check(ptr::null(), 1, 1, 8, 8).is_err());
        assert!(check(p.cast::<u8>().wrapping_add(1).cast(), 1, 1, 8, 8).is_err());
        let high = ptr::without_provenance(usize::MAX & !(align_of::<f64>() - 1));
        assert!(check(high, 1, 1, 8, 8).is_err());
        assert!(check(p, 2, 3, 8, 40).is_err());
        assert!(check(p, 2, 2, 8, 32).is_err());
        assert!(check(p, 2, 1, 4, 8).is_err());
        assert!(check(p, u64::MAX, 3, 8, u64::MAX).is_err());
        assert!(check(p, u64::MAX / 8 + 1, 1, 8, 0).is_err());
        let largest = isize::MAX as u64 / 8;
        let aligned = ptr::without_provenance(align_of::<f64>());
        assert_eq!(
            check(aligned, largest, 1, 8, largest * 8),
            Ok(largest as usize)
        );
        let too_many = largest + 1;
        assert!(check(p, too_many, 1, 8, too_many * 8).is_err());
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemFieldSnapshot {
    fn wait_payload(
        &mut self,
    ) -> Result<(*const f64, usize, NativeFemFieldSnapshotInfo), RunError> {
        let mut data: *const std::ffi::c_void = ptr::null();
        let mut len_bytes = 0u64;
        let mut desc = std::mem::MaybeUninit::<ffi::fullmag_fem_snapshot_desc>::zeroed();
        let rc = unsafe {
            ffi::fullmag_fem_field_snapshot_wait(
                self.handle,
                &mut data,
                &mut len_bytes,
                desc.as_mut_ptr(),
            )
        };
        if rc != ffi::FULLMAG_FEM_OK {
            return Err(RunError {
                message: format!(
                    "waiting for native FEM field snapshot '{}' failed",
                    self.name
                ),
            });
        }
        // Check the raw C enum tag before creating a Rust enum value from foreign output.
        const _: () = assert!(
            std::mem::size_of::<ffi::fullmag_fem_snapshot_scalar_type>()
                == std::mem::size_of::<u32>()
        );
        let tag = unsafe {
            std::ptr::addr_of!((*desc.as_ptr()).scalar_type)
                .cast::<u32>()
                .read_unaligned()
        };
        if tag != ffi::fullmag_fem_snapshot_scalar_type::FULLMAG_FEM_SNAPSHOT_SCALAR_F64 as u32 {
            return Err(RunError {
                message: format!(
                    "native FEM field snapshot '{}' has scalar type {tag}, expected FP64",
                    self.name
                ),
            });
        }
        // All integer fields were initialized and the scalar tag has its sole valid discriminant.
        let desc = unsafe { desc.assume_init() };
        let count = checked_fem_snapshot_value_count(
            data,
            desc.node_count,
            desc.component_count,
            desc.scalar_bytes,
            len_bytes,
        )
        .map_err(|why| RunError {
            message: format!("native FEM field snapshot '{}': {why}", self.name),
        })?;
        let components = desc.component_count as usize;
        let info = NativeFemFieldSnapshotInfo {
            node_count: count / components,
            component_count: components,
            scalar_bytes: std::mem::size_of::<f64>(),
        };
        Ok((data.cast(), count, info))
    }

    /// Borrow the completed host payload while the snapshot handle owns it.
    pub(crate) fn flat_values(&mut self) -> Result<(&[f64], NativeFemFieldSnapshotInfo), RunError> {
        let (data, count, info) = self.wait_payload()?;
        if count == 0 {
            return Ok((&[], info));
        }
        // The ABI owns one initialized buffer until handle destruction. wait_payload checked
        // its address, alignment, byte extent and component count; the borrow retains the handle.
        Ok((unsafe { std::slice::from_raw_parts(data, count) }, info))
    }

    pub(crate) fn info(&mut self) -> Result<NativeFemFieldSnapshotInfo, RunError> {
        let (_, _, info) = self.wait_payload()?;
        Ok(info)
    }

    pub(crate) fn write_payload(
        &mut self,
        writer: &mut impl Write,
    ) -> Result<NativeFemFieldSnapshotInfo, RunError> {
        let (values, info) = self.flat_values()?;
        let written = if info.component_count == 3 {
            write_fem_aos_f64_as_component_major(values, info.node_count, writer)
        } else {
            values.iter().try_for_each(|value| writer.write_all(&value.to_le_bytes()))
        };
        written.map_err(|error| RunError {
            message: format!("failed to write native FEM field snapshot payload for '{}': {}", self.name, error),
        })?;
        Ok(info)
    }

    pub fn into_vector_field(mut self) -> Result<Vec<[f64; 3]>, RunError> {
        let (values, info) = self.flat_values()?;
        match info.component_count {
            3 => Ok(values.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect()),
            1 => Ok(values.iter().map(|value| [*value, 0.0, 0.0]).collect()),
            _ => Err(RunError {
                message: format!(
                    "native FEM field snapshot '{}' returned unsupported component count {}",
                    self.name, info.component_count
                ),
            }),
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn write_fem_aos_f64_as_component_major(
    values: &[f64],
    node_count: usize,
    writer: &mut impl Write,
) -> std::io::Result<()> {
    for value in crate::types::FieldSnapshot::component_major_values(&values[..node_count * 3], 3) {
        writer.write_all(&value.to_le_bytes())?;
    }
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl Drop for NativeFemPreviewSnapshot {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::fullmag_fem_preview_snapshot_destroy(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl Drop for NativeFemFieldSnapshot {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::fullmag_fem_field_snapshot_destroy(self.handle) };
            self.handle = ptr::null_mut();
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn relaxation_driver_subphase_wall_time_ns(stats: &ffi::fullmag_fem_step_stats) -> u64 {
    stats
        .relaxation_state_copy_wall_time_ns
        .saturating_add(stats.relaxation_state_upload_wall_time_ns)
        .saturating_add(stats.relaxation_retraction_wall_time_ns)
        .saturating_add(stats.relaxation_gradient_wall_time_ns)
        .saturating_add(stats.relaxation_metric_wall_time_ns)
        .saturating_add(stats.relaxation_line_search_wall_time_ns)
        .saturating_add(stats.relaxation_update_wall_time_ns)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PersistentNativeFemSessionStats {
    pub(crate) create_count: usize,
    pub(crate) reuse_count: usize,
    pub(crate) magnetization_upload_count: usize,
    pub(crate) magnetization_upload_skipped_count: usize,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[derive(Debug, Clone, PartialEq)]
struct NativeFemSessionKey {
    engine: crate::dispatch::FemEngine,
    execution_mode: fullmag_ir::ExecutionMode,
    mfem_device_string: Option<String>,
    gpu_device_index: Option<i32>,
    gpu_bb_preconditioner: Option<fullmag_ir::FemGpuBbPreconditionerIR>,
    integrator: fullmag_ir::IntegratorChoice,
    fe_order: u32,
    node_count: usize,
    cell_count: usize,
    enable_exchange: bool,
    enable_demag: bool,
    demag_realization: Option<fullmag_ir::ResolvedFemDemagIR>,
    demag_solver_policy: Option<fullmag_ir::FemLinearSolverPolicy>,
    demag_interval_bits: Option<u64>,
    use_consistent_mass: Option<bool>,
    ms_bits: u64,
    a_bits: u64,
    alpha_bits: u64,
    alpha_field_hash: u64,
    gamma_bits: u64,
    ku1_bits: Option<u64>,
    ku2_bits: Option<u64>,
    kc1_bits: Option<u64>,
    d_interfacial_bits: Option<u64>,
    d_rotated_bits: Option<u64>,
    d_bulk_bits: Option<u64>,
    dmi_interface_normal_bits: Option<[u64; 3]>,
    dmi_normal_field_hash: u64,
    anisotropy_axis_field_hash: u64,
    mechanical_context_digest: Option<[u8; 32]>,
    has_oersted: bool,
    has_spin_torque: bool,
    mtj_interfaces_signature: u64,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl NativeFemSessionKey {
    fn mechanical_context_digest(plan: &fullmag_ir::FemPlanIR) -> Result<Option<[u8; 32]>, RunError> {
        if plan.mechanics.is_none() && plan.magnetoelastic.is_none() {
            return Ok(None);
        }
        let mut digest = Sha256::new();
        {
            let mut writer = std::io::BufWriter::new(&mut digest);
            serde_json::to_writer(&mut writer, &(
                &plan.mesh, &plan.mesh_parts, &plan.object_segments, &plan.material,
                &plan.region_materials, &plan.anisotropy_axis_field, &plan.ms_element_field,
                &plan.frozen_spins, &plan.magnetoelastic, &plan.mechanics,
            )).map_err(|error| RunError {
                message: format!("Cannot identify native FEM mechanical configuration: {error}"),
            })?;
            writer.flush().map_err(|error| RunError {
                message: format!("Cannot finish native FEM mechanical configuration digest: {error}"),
            })?;
        }
        Ok(Some(digest.finalize().into()))
    }

    fn from_plan(
        engine: crate::dispatch::FemEngine,
        execution_mode: fullmag_ir::ExecutionMode,
        plan: &fullmag_ir::FemPlanIR,
        normalize_integrator: bool,
    ) -> Result<Self, RunError> {
        Ok(Self {
            engine,
            execution_mode,
            mfem_device_string: plan.mfem_device_string.clone(),
            gpu_device_index: plan.gpu_device_index,
            gpu_bb_preconditioner: plan.gpu_bb_preconditioner,
            integrator: if normalize_integrator {
                fullmag_ir::IntegratorChoice::Heun
            } else {
                plan.integrator
                    .unwrap_or(fullmag_ir::IntegratorChoice::Heun)
            },
            fe_order: plan.fe_order,
            node_count: plan.mesh.nodes.len(),
            cell_count: plan.mesh.cell_count(),
            enable_exchange: plan.enable_exchange,
            enable_demag: plan.enable_demag,
            demag_realization: plan.demag_realization,
            demag_solver_policy: plan.demag_solver_policy.clone(),
            demag_interval_bits: plan
                .field_refresh
                .as_ref()
                .and_then(|policy| policy.demag_interval_s)
                .map(f64::to_bits),
            use_consistent_mass: plan.use_consistent_mass,
            ms_bits: plan.material.saturation_magnetisation.to_bits(),
            a_bits: plan.material.exchange_stiffness.to_bits(),
            alpha_bits: if plan.material.alpha_field.is_some() {
                plan.material.damping.to_bits()
            } else {
                0
            },
            alpha_field_hash: {
                let mut h: u64 = 0xcbf29ce484222325;
                if let Some(alpha_field) = plan.material.alpha_field.as_ref() {
                    h ^= alpha_field.len() as u64;
                    h = h.wrapping_mul(0x100000001b3);
                    for v in alpha_field {
                        h ^= v.to_bits();
                        h = h.wrapping_mul(0x100000001b3);
                    }
                }
                h
            },
            gamma_bits: plan.gyromagnetic_ratio.to_bits(),
            ku1_bits: plan.material.uniaxial_anisotropy.map(f64::to_bits),
            ku2_bits: plan.material.uniaxial_anisotropy_k2.map(f64::to_bits),
            kc1_bits: plan.material.cubic_anisotropy_kc1.map(f64::to_bits),
            d_interfacial_bits: plan.interfacial_dmi.map(f64::to_bits),
            d_rotated_bits: plan.rotated_interfacial_dmi.map(f64::to_bits),
            d_bulk_bits: plan.bulk_dmi.map(f64::to_bits),
            dmi_interface_normal_bits: plan
                .dmi_interface_normal
                .map(|n| [n[0].to_bits(), n[1].to_bits(), n[2].to_bits()]),
            dmi_normal_field_hash: {
                let mut h: u64 = 0xcbf29ce484222325;
                if let Some(field) = plan.dmi_normal_field.as_ref() {
                    h ^= field.len() as u64;
                    h = h.wrapping_mul(0x100000001b3);
                    for n in field {
                        for c in n {
                            h ^= c.to_bits();
                            h = h.wrapping_mul(0x100000001b3);
                        }
                    }
                }
                h
            },
            anisotropy_axis_field_hash: {
                let mut h: u64 = 0xcbf29ce484222325;
                if let Some(field) = plan.anisotropy_axis_field.as_ref() {
                    h ^= field.len() as u64;
                    h = h.wrapping_mul(0x100000001b3);
                    for a in field {
                        for c in a {
                            h ^= c.to_bits();
                            h = h.wrapping_mul(0x100000001b3);
                        }
                    }
                }
                h
            },
            mechanical_context_digest: Self::mechanical_context_digest(plan)?,
            has_oersted: plan.has_oersted_cylinder
                || plan
                    .oersted_field_xyz
                    .as_ref()
                    .is_some_and(|values| !values.is_empty()),
            has_spin_torque: plan.spin_torque_contract.is_some()
                || has_zhang_li_stt(plan)
                || has_slonczewski_stt(plan),
            mtj_interfaces_signature: mtj_interfaces::session_key_signature(plan),
        })
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) struct PersistentNativeFemSession {
    backend: Option<NativeFemBackend>,
    key: Option<NativeFemSessionKey>,
    resident_magnetization: Option<Vec<[f64; 3]>>,
    stats: PersistentNativeFemSessionStats,
    supervisor_ring_slot_count: u32,
    supervisor_needs_thermal_prealloc: bool,
    supervisor_ring_allocated: bool,
    supervisor_thermal_prepared: bool,
    current_integrator: fullmag_ir::IntegratorChoice,
    current_thermal_k: f64,
    current_thermal_seed: u64,
    current_thermal_interval_offset: u64,
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn fem_plan_for_engine_session(
    engine: crate::dispatch::FemEngine,
    plan: &fullmag_ir::FemPlanIR,
) -> Result<fullmag_ir::FemPlanIR, RunError> {
    persistent_fem_plan_for_engine(engine, plan)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn fem_execution_mode_label(plan: &fullmag_ir::FemPlanIR) -> &'static str {
    persistent_fem_execution_mode(plan)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn persistent_fem_plan_for_engine(
    engine: crate::dispatch::FemEngine,
    plan: &fullmag_ir::FemPlanIR,
) -> Result<fullmag_ir::FemPlanIR, RunError> {
    let mut runtime_plan = plan.clone();
    if let Some(element_markers) = normalized_native_runtime_element_markers(&runtime_plan)? {
        if runtime_plan.ms_element_field.is_none() {
            runtime_plan.mesh.element_markers = element_markers;
        }
    }
    if runtime_plan.mesh.quadratic_geometry.is_some() && engine != crate::dispatch::FemEngine::CpuNative {
        return Err(RunError {
            message: "Mapped magnetic FEM requires CPU execution. fallback=none".into(),
        });
    }
    if runtime_plan.gpu_device_index.is_none() && runtime_plan.mesh.quadratic_geometry.is_none() {
        runtime_plan.gpu_device_index =
            crate::solver_runtime::selection::fallback_runtime_gpu_index("fem")
                .and_then(|index| i32::try_from(index).ok());
    }
    match engine {
        crate::dispatch::FemEngine::CpuNative => {
            if runtime_plan.mfem_device_string.is_none() {
                runtime_plan.mfem_device_string = Some("cpu".to_string());
            }
        }
        crate::dispatch::FemEngine::NativeGpu => {
            if runtime_plan.mfem_device_string.is_none() {
                let mfem_device = std::env::var("FULLMAG_FEM_MFEM_DEVICE")
                    .ok()
                    .map(|value| value.trim().to_string())
                    .filter(|value| native_fem_mfem_device_string_requests_gpu(value))
                    .unwrap_or_else(|| "cuda".to_string());
                runtime_plan.mfem_device_string = Some(mfem_device);
            }
        }
    }
    validate_persistent_fem_initial_magnetization(&runtime_plan)?;
    Ok(runtime_plan)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn validate_persistent_fem_initial_magnetization(
    plan: &fullmag_ir::FemPlanIR,
) -> Result<(), RunError> {
    let node_count = plan.mesh.nodes.len();
    if !plan.mesh.element_markers.is_empty()
        && plan.mesh.element_markers.len() != plan.mesh.cell_count()
    {
        return Err(RunError {
            message: format!(
                "invalid FEM plan: element marker count {} does not match element count {}",
                plan.mesh.element_markers.len(),
                plan.mesh.cell_count()
            ),
        });
    }
    if plan.initial_magnetization.len() != node_count {
        return Err(RunError {
            message: format!(
                "invalid FEM plan: initial_magnetization has {} vectors but mesh has {} nodes",
                plan.initial_magnetization.len(),
                node_count
            ),
        });
    }
    let (nm_solid_markers_vec, _) = non_magnetic_solid_markers_and_objects(plan);
    let nm_solid_markers: BTreeSet<u32> = nm_solid_markers_vec.into_iter().collect();
    let mut active_nodes = vec![plan.mesh.element_markers.is_empty(); node_count];
    for cell in plan.mesh.cells.iter() {
        if !plan.mesh.element_markers.is_empty() {
            let marker = plan.mesh.element_markers[cell.ordinal];
            if marker == 0 || nm_solid_markers.contains(&marker) {
                continue;
            }
        }
        for node in cell.nodes {
            let node = *node as usize;
            if node >= node_count {
                return Err(RunError {
                    message: format!(
                        "invalid FEM plan: element {} references node {} outside mesh node count {}",
                        cell.global_ordinal, node, node_count
                    ),
                });
            }
            active_nodes[node] = true;
        }
    }
    for (node, (active, value)) in active_nodes
        .iter()
        .zip(plan.initial_magnetization.iter())
        .enumerate()
    {
        if !*active {
            continue;
        }
        let norm2 = value[0] * value[0] + value[1] * value[1] + value[2] * value[2];
        if !(norm2 > 0.0) || !norm2.is_finite() {
            return Err(RunError {
                message: format!(
                    "invalid FEM plan: active magnetic node {} has zero or invalid initial magnetization {:?}",
                    node, value
                ),
            });
        }
    }
    Ok(())
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn persistent_fem_execution_mode(plan: &fullmag_ir::FemPlanIR) -> &'static str {
    if !native_fem_plan_requests_gpu_mfem_device(plan) {
        "cpu_native"
    } else if std::env::var("FULLMAG_FEM_GPU_DEMAG_MODE")
        .ok()
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "hybrid_cpu_poisson" | "hybrid" | "compat"
            )
        })
    {
        "hybrid_legacy_sparse"
    } else {
        "all_in_gpu_legacy_sparse"
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn plan_requests_gpu_mfem_device(plan: &fullmag_ir::FemPlanIR) -> bool {
    native_fem_plan_requests_gpu_mfem_device(plan)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn cpu_execution_engine_name(plan: &fullmag_ir::FemPlanIR) -> &'static str {
    persistent_fem_execution_engine(plan)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn persistent_fem_execution_engine(plan: &fullmag_ir::FemPlanIR) -> &'static str {
    if native_fem_plan_requests_gpu_mfem_device(plan) {
        fullmag_engine::fem::FemBackendId::GpuNative.provenance_name()
    } else {
        fullmag_engine::fem::FemBackendId::CpuNative.provenance_name()
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn persistent_fem_gpu_rk_plan_is_strict_device_resident(
    gpu_rk_plan: &NativeFemGpuRkPlanInfo,
) -> bool {
    gpu_rk_plan.exchange_only_enabled
        && gpu_rk_plan.stage_exchange_device_resident
        && gpu_rk_plan.uses_gpu_poisson
        && matches!(
            gpu_rk_plan.demag_operator_mode.as_str(),
            "device_hypre_poisson" | "device_hypre_fem_bem"
        )
        && gpu_rk_plan.hypre_execution_policy == "device"
        && gpu_rk_plan.demag_residency == "device"
        && matches!(
            gpu_rk_plan.exchange_operator_mode.as_str(),
            "legacy_sparse_gpu" | "partial_assembly_gpu"
        )
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl PersistentNativeFemSession {
    pub(crate) fn new() -> Self {
        Self {
            backend: None,
            key: None,
            resident_magnetization: None,
            stats: PersistentNativeFemSessionStats::default(),
            supervisor_ring_slot_count: 0,
            supervisor_needs_thermal_prealloc: false,
            supervisor_ring_allocated: false,
            supervisor_thermal_prepared: false,
            current_integrator: fullmag_ir::IntegratorChoice::Heun,
            current_thermal_k: 0.0,
            current_thermal_seed: 0,
            current_thermal_interval_offset: 0,
        }
    }

    pub(crate) fn configure_supervisor(
        &mut self,
        ring_slot_count: u32,
        needs_thermal_prealloc: bool,
    ) {
        self.supervisor_ring_slot_count = ring_slot_count;
        self.supervisor_needs_thermal_prealloc = needs_thermal_prealloc;
    }

    pub(crate) fn has_active_backend(&self) -> bool {
        self.backend.is_some()
    }

    pub(crate) fn supervisor_save_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "FEM supervisor_save_slot called without active persistent backend"
                .to_string(),
        })?;
        backend.supervisor_save_slot(slot)
    }

    pub(crate) fn supervisor_restore_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "FEM supervisor_restore_slot called without active persistent backend"
                .to_string(),
        })?;
        backend.supervisor_restore_slot(slot)?;
        self.resident_magnetization = None;
        Ok(())
    }

    pub(crate) fn supervisor_perturb(
        &mut self,
        angle_rad: f64,
        mode_flags: u32,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "FEM supervisor_perturb called without active persistent backend".to_string(),
        })?;
        backend.supervisor_perturb(angle_rad, mode_flags, seed)?;
        self.resident_magnetization = None;
        Ok(())
    }

    pub(crate) fn supervisor_set_thermal(
        &mut self,
        temperature_k: f64,
        seed: u64,
    ) -> Result<(), RunError> {
        let backend = self.backend.as_mut().ok_or_else(|| RunError {
            message: "FEM supervisor_set_thermal called without active persistent backend"
                .to_string(),
        })?;
        backend.set_thermal(temperature_k, seed)?;
        self.current_thermal_k = temperature_k;
        self.current_thermal_seed = backend.resolved_thermal_seed().unwrap_or(0);
        Ok(())
    }

    pub(crate) fn copy_resident_m(&self, node_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        let backend = self.backend.as_ref().ok_or_else(|| RunError {
            message: "FEM copy_resident_m called without active persistent backend".to_string(),
        })?;
        backend.copy_m(node_count)
    }

    pub(crate) fn clear(&mut self) {
        self.backend = None;
        self.key = None;
        self.resident_magnetization = None;
        self.supervisor_ring_allocated = false;
        self.supervisor_thermal_prepared = false;
        self.current_thermal_k = 0.0;
        self.current_thermal_seed = 0;
        self.current_thermal_interval_offset = 0;
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> PersistentNativeFemSessionStats {
        self.stats
    }

    pub(crate) fn is_eligible(plan: &fullmag_ir::FemPlanIR) -> bool {
        Self::is_eligible_with_supervisor(plan, false)
    }

    pub(crate) fn is_eligible_with_supervisor(
        plan: &fullmag_ir::FemPlanIR,
        allow_thermal: bool,
    ) -> bool {
        plan.precision == fullmag_ir::ExecutionPrecision::Double
            && plan.spin_transport_plans.is_empty()
            && plan.charge_transport_plans.is_empty()
            && plan.frozen_spins.is_none()
            && !plan_requests_stage_oersted_callback(plan)
            && !plan_requests_stage_transport_callback(plan)
            && !mtj_transport::plan_has_tunnel_transport(plan)
            && plan.mesh.periodic_node_pairs.is_empty()
            && plan.mesh.periodic_boundary_pairs.is_empty()
            && plan.field_drives.is_empty()
            && plan.solved_antenna_drive_bases.is_empty()
            && plan.antenna_zeeman_masks.is_empty()
            && plan.mask_field_term_bases.is_empty()
            && plan.current_modules.is_empty()
            && (allow_thermal
                || (plan.temperature.unwrap_or(0.0) <= 0.0 && plan.thermal_seed_config.is_none()))
            && plan.time_stage.waveform_origin_time_s() == plan.time_stage.start_time_s
    }

    pub(crate) fn execute_relax_with_context<'a>(
        &mut self,
        engine_kind: crate::fem::engine::FemEngineKind,
        plan: &fullmag_ir::FemPlanIR,
        stage_context: &crate::types::FemStageExecutionContext,
        until_seconds: f64,
        live: Option<crate::types::LiveStepConsumer<'a>>,
        execution_mode: fullmag_ir::ExecutionMode,
    ) -> Result<crate::types::ExecutedRun, RunError> {
        self.execute_relax_with_context_and_vortex(
            engine_kind,
            plan,
            stage_context,
            until_seconds,
            live,
            execution_mode,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_relax_with_context_and_vortex<'a>(
        &mut self,
        engine_kind: crate::fem::engine::FemEngineKind,
        plan: &fullmag_ir::FemPlanIR,
        stage_context: &crate::types::FemStageExecutionContext,
        until_seconds: f64,
        live: Option<crate::types::LiveStepConsumer<'a>>,
        execution_mode: fullmag_ir::ExecutionMode,
        vortex_terminal: Option<&mtj_transport::NativeFemVortexTrackerContext>,
    ) -> Result<crate::types::ExecutedRun, RunError> {
        self.execute_relax_with_context_impl(
            engine_kind,
            plan,
            stage_context,
            until_seconds,
            live,
            execution_mode,
            vortex_terminal,
            false,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_relax_with_context_device_resident(
        &mut self,
        engine_kind: crate::fem::engine::FemEngineKind,
        plan: &fullmag_ir::FemPlanIR,
        stage_context: &crate::types::FemStageExecutionContext,
        until_seconds: f64,
        execution_mode: fullmag_ir::ExecutionMode,
        vortex_terminal: Option<&mtj_transport::NativeFemVortexTrackerContext>,
        use_device_state: bool,
    ) -> Result<crate::types::ExecutedRun, RunError> {
        self.execute_relax_with_context_impl(
            engine_kind,
            plan,
            stage_context,
            until_seconds,
            None,
            execution_mode,
            vortex_terminal,
            true,
            use_device_state,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_relax_with_context_impl<'a>(
        &mut self,
        engine_kind: crate::fem::engine::FemEngineKind,
        plan: &fullmag_ir::FemPlanIR,
        stage_context: &crate::types::FemStageExecutionContext,
        until_seconds: f64,
        mut live: Option<crate::types::LiveStepConsumer<'a>>,
        execution_mode: fullmag_ir::ExecutionMode,
        vortex_terminal: Option<&mtj_transport::NativeFemVortexTrackerContext>,
        skip_m_download: bool,
        use_device_state: bool,
    ) -> Result<crate::types::ExecutedRun, RunError> {
        crate::fem::relax::algorithm::check_algorithm_support(plan.relaxation.as_ref(), engine_kind)?;
        let engine = match engine_kind {
            crate::fem::engine::FemEngineKind::CpuNative => crate::dispatch::FemEngine::CpuNative,
            crate::fem::engine::FemEngineKind::NativeGpu => crate::dispatch::FemEngine::NativeGpu,
        };
        #[cfg(not(feature = "fem-gpu"))]
        if engine == crate::dispatch::FemEngine::NativeGpu {
            return Err(RunError {
                message:
                    "native FEM GPU execution requires a runner built with the 'fem-gpu' feature"
                        .to_string(),
            });
        }
        if until_seconds <= 0.0 {
            return Err(RunError {
                message: "until_seconds must be positive".to_string(),
            });
        }

        let runtime_plan = persistent_fem_plan_for_engine(engine, plan)?;
        // Refuse before a changed key drops the live backend and its state.
        refuse_gpu_demag_interval(engine == crate::dispatch::FemEngine::NativeGpu, &runtime_plan)?;
        if runtime_plan.gpu_bb_preconditioner.is_some()
            && (!native_fem_plan_requests_gpu_mfem_device(&runtime_plan)
                || !(runtime_plan.relaxation.as_ref().is_some_and(|control| {
                    matches!(
                        control.algorithm,
                        fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
                            | fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped
                    )
                }) || (self.supervisor_needs_thermal_prealloc
                    && runtime_plan.relaxation.is_none())))
        {
            return Err(RunError {
                message: "gpu_bb_preconditioner requires GPU projected_gradient_bb execution"
                    .to_string(),
            });
        }

        let fem_mesh_generation_id = stage_context.generation_id();
        let native_relaxation_step =
            crate::fem::relax::algorithm::native_step_control(runtime_plan.relaxation.as_ref());
        let consumed_mtj_antenna = mtj_circuit_consumed_antenna_drive_id(&runtime_plan);
        let standalone_solved_bases: Vec<_> = runtime_plan
            .solved_antenna_drive_bases
            .iter()
            .filter(|basis| Some(basis.drive.id.as_str()) != consumed_mtj_antenna)
            .cloned()
            .collect();
        let time_events = crate::time_events::build_native_fem_stage_event_schedule(
            &runtime_plan.field_drives,
            &standalone_solved_bases,
            &runtime_plan.time_stage,
            until_seconds,
            &[],
            native_relaxation_step.is_none(),
        );
        let mut field_schedules = Vec::new();
        let needs_initial_snapshot = live
            .as_ref()
            .is_some_and(|consumer| consumer.initial_snapshot)
            || native_relaxation_step.is_some();
        let eager_initial_effective_field = needs_initial_snapshot
            && runtime_plan.time_stage.waveform_origin_time_s()
                == runtime_plan.time_stage.start_time_s;
        let native_execution_mode = persistent_fem_execution_mode(&runtime_plan);
        if execution_mode == fullmag_ir::ExecutionMode::Strict
            && engine == crate::dispatch::FemEngine::NativeGpu
            && native_execution_mode != "all_in_gpu_legacy_sparse"
        {
            return Err(RunError {
                message: format!(
                    "strict native FEM GPU preflight rejected a non-device-resident plan \
                     (native_execution_mode={}, \
                     preflight_reason=fem_gpu_strict_preflight_device_residency_unmet)",
                    native_execution_mode,
                ),
            });
        }

        let supervisor_active =
            self.supervisor_ring_slot_count > 0 || self.supervisor_needs_thermal_prealloc;
        let desired_integrator = runtime_plan
            .integrator
            .unwrap_or(fullmag_ir::IntegratorChoice::Heun);
        let desired_temp_k = runtime_plan.temperature.unwrap_or(0.0);
        if desired_temp_k > 0.0
            && runtime_plan.thermal_seed_config.as_ref().is_some_and(|cfg| cfg.has_invalid_fixed_seed())
        {
            return Err(RunError { message: "fixed thermal seed must be positive".into() });
        }
        let desired_thermal_interval_offset = runtime_plan
            .thermal_seed_config
            .as_ref()
            .map_or(0, |cfg| cfg.interval_offset());
        let key = NativeFemSessionKey::from_plan(
            engine,
            execution_mode,
            &runtime_plan,
            supervisor_active,
        )?;
        let existing_backend = if self.key.as_ref() == Some(&key) {
            self.backend.take()
        } else {
            self.clear();
            None
        };
        // An unbound entropy policy starts a new stream on every independent
        // stage, including when the native backend is reused. Creation resolves
        // its own seed; reuse must resolve it before comparing with the live one.
        let desired_thermal_seed = if existing_backend.is_some() {
            resolve_fem_thermal_seed(runtime_plan.temperature, runtime_plan.thermal_seed_config.as_ref())
                .unwrap_or(0)
        } else {
            0
        };
        let mut reused_backend = false;
        let mut reused_without_upload = false;
        let mut backend = if let Some(mut backend) = existing_backend {
            let resident = self.resident_magnetization.take();
            self.key = None;
            if self.current_integrator != desired_integrator {
                backend.set_integrator(desired_integrator)?;
                self.current_integrator = desired_integrator;
            }
            backend.reconfigure_hysteresis_stage(&runtime_plan)?;
            // Reconfiguration resets the local accepted-step count. Bind its
            // absolute origin only when it changes, preserving thermal caches
            // and the resident supervisor allocation otherwise.
            if desired_thermal_interval_offset != self.current_thermal_interval_offset {
                backend.set_thermal_interval_offset(desired_thermal_interval_offset)?;
                self.current_thermal_interval_offset = desired_thermal_interval_offset;
            }
            if runtime_plan.material.alpha_field.is_none() {
                backend.set_uniform_damping(runtime_plan.material.damping)?;
            }
            if self.supervisor_thermal_prepared
                && (desired_temp_k.to_bits() != self.current_thermal_k.to_bits()
                    || (desired_temp_k > 0.0 && desired_thermal_seed != self.current_thermal_seed))
            {
                backend.set_thermal(desired_temp_k, desired_thermal_seed)?;
                self.current_thermal_k = desired_temp_k;
                self.current_thermal_seed = desired_thermal_seed;
            }
            let needs_upload = !use_device_state
                && resident.as_deref() != Some(runtime_plan.initial_magnetization.as_slice());
            if needs_upload {
                backend.upload_magnetization(&runtime_plan.initial_magnetization)?;
                self.stats.magnetization_upload_count += 1;
            } else {
                self.stats.magnetization_upload_skipped_count += 1;
                reused_without_upload = true;
            }
            self.stats.reuse_count += 1;
            reused_backend = true;
            backend
        } else {
            self.clear();
            let mut backend = match engine {
                crate::dispatch::FemEngine::CpuNative => {
                    NativeFemBackend::create_cpu_with_initial_effective_field(
                        &runtime_plan,
                        eager_initial_effective_field,
                    )?
                }
                crate::dispatch::FemEngine::NativeGpu => {
                    NativeFemBackend::create_persistent_hysteresis_with_initial_effective_field(
                        &runtime_plan,
                        eager_initial_effective_field,
                    )?
                }
            };
            if engine == crate::dispatch::FemEngine::NativeGpu {
                backend.set_gpu_execution_request(
                    execution_mode == fullmag_ir::ExecutionMode::Strict,
                )?;
            }
            if self.supervisor_ring_slot_count > 0 {
                backend.supervisor_alloc_ring(self.supervisor_ring_slot_count)?;
                self.supervisor_ring_allocated = true;
            }
            if self.supervisor_needs_thermal_prealloc {
                backend.supervisor_prepare_thermal()?;
                self.supervisor_thermal_prepared = true;
                if desired_temp_k > 0.0 {
                    // Creation already resolved entropy for the native plan.
                    backend.set_thermal(
                        desired_temp_k,
                        backend.resolved_thermal_seed().unwrap_or(desired_thermal_seed),
                    )?;
                }
            }
            self.current_integrator = desired_integrator;
            self.current_thermal_k = desired_temp_k;
            self.current_thermal_seed = backend.resolved_thermal_seed().unwrap_or(0);
            // Backend creation binds the plan's offset before the first step.
            self.current_thermal_interval_offset = desired_thermal_interval_offset;
            self.stats.create_count += 1;
            self.stats.magnetization_upload_count += 1;
            backend
        };

        let gpu_rk_plan_info = backend.gpu_rk_plan_info()?;
        if execution_mode == fullmag_ir::ExecutionMode::Strict
            && engine == crate::dispatch::FemEngine::NativeGpu
        {
            if !crate::dispatch::native_fem_gpu_rk_plan_is_device_resident_for_plan(
                &runtime_plan,
                &gpu_rk_plan_info,
            ) {
                return Err(RunError {
                    message: format!(
                        "strict native FEM GPU preflight rejected a non-device-resident plan \
                         (native_execution_mode={}, gpu_rk_exchange_only_enabled={}, \
                         stage_exchange_device_resident={}, fem_exchange_operator_mode={}, \
                         uses_gpu_poisson={}, fem_demag_operator_mode={}, hypre_execution_policy={}, \
                         demag_residency={}, gpu_rk_block_reason={}, \
                         preflight_reason=fem_gpu_strict_preflight_device_residency_unmet)",
                        native_execution_mode,
                        gpu_rk_plan_info.exchange_only_enabled,
                        gpu_rk_plan_info.stage_exchange_device_resident,
                        gpu_rk_plan_info.exchange_operator_mode,
                        gpu_rk_plan_info.uses_gpu_poisson,
                        gpu_rk_plan_info.demag_operator_mode,
                        gpu_rk_plan_info.hypre_execution_policy,
                        gpu_rk_plan_info.demag_residency,
                        if gpu_rk_plan_info.reason.is_empty() {
                            "none"
                        } else {
                            gpu_rk_plan_info.reason.as_str()
                        }
                    ),
                });
            }
            backend.validate_strict_gpu_rk_plan()?;
        }
        if !reused_backend {
            backend.begin_stage_with_waveform_origin(
                runtime_plan.time_stage.start_time_s,
                runtime_plan.time_stage.waveform_origin_time_s(),
            )?;
        }
        let device_info = backend.device_info()?;
        let gpu_state_info = backend.gpu_state_info()?;
        if engine == crate::dispatch::FemEngine::NativeGpu && !gpu_rk_plan_info.exchange_only_enabled
        {
            return Err(RunError {
                message: format!(
                    "native FEM GPU execution was selected, but the native GPU RK plan is disabled: {} (fallback_reason=gpu_rk_plan_disabled)",
                    if gpu_rk_plan_info.reason.is_empty() {
                        "unspecified prerequisite failure"
                    } else {
                        gpu_rk_plan_info.reason.as_str()
                    }
                ),
            });
        }
        if crate::solver_runtime::selection::all_in_gpu_fem_required()
            && (native_execution_mode != "all_in_gpu_legacy_sparse"
                || !persistent_fem_gpu_rk_plan_is_strict_device_resident(&gpu_rk_plan_info))
        {
            return Err(RunError {
                message: format!(
                    "ALL_IN_GPU FEM was requested, but native FEM runtime is not all-in GPU \
                     (execution_mode={}, gpu_rk_exchange_only_enabled={}, \
                     stage_exchange_device_resident={}, fem_exchange_operator_mode={}, \
                     uses_gpu_poisson={}, fem_demag_operator_mode={}, hypre_execution_policy={}, \
                     demag_residency={}, gpu_rk_block_reason={}, fallback_reason=all_in_gpu_contract_unmet)",
                    native_execution_mode,
                    gpu_rk_plan_info.exchange_only_enabled,
                    gpu_rk_plan_info.stage_exchange_device_resident,
                    gpu_rk_plan_info.exchange_operator_mode,
                    gpu_rk_plan_info.uses_gpu_poisson,
                    gpu_rk_plan_info.demag_operator_mode,
                    gpu_rk_plan_info.hypre_execution_policy,
                    gpu_rk_plan_info.demag_residency,
                    if gpu_rk_plan_info.reason.is_empty() {
                        "none"
                    } else {
                        gpu_rk_plan_info.reason.as_str()
                    }
                ),
            });
        }

        let execution_engine = persistent_fem_execution_engine(&runtime_plan);
        let node_count = runtime_plan.mesh.nodes.len();
        let initial_magnetization = if skip_m_download {
            Vec::new()
        } else if reused_without_upload {
            runtime_plan.initial_magnetization.clone()
        } else {
            backend.copy_m(node_count)?
        };
        let timestep_policy = if native_relaxation_step.is_some() {
            None
        } else {
            Some(crate::resolve_timestep_policy(
                runtime_plan.integrator,
                runtime_plan.fixed_timestep,
                runtime_plan.adaptive_timestep.as_ref(),
                if native_fem_plan_requests_gpu_mfem_device(&runtime_plan) {
                    crate::types::TimestepExecutionLane::fem_gpu(runtime_plan.precision)
                } else {
                    crate::types::TimestepExecutionLane::fem_cpu(runtime_plan.precision)
                },
            )?)
        };
        let dt_is_fixed = runtime_plan.fixed_timestep.is_some();
        let mut steps = Vec::new();
        let current_stats = if needs_initial_snapshot {
            let mut stats = backend.snapshot_step_stats(node_count)?;
            crate::fem::relax::scalars::ensure_fem_object_scalars(&mut stats, &runtime_plan);
            stats
        } else {
            StepStats::default()
        };
        let initial_stats = needs_initial_snapshot.then_some(&current_stats);
        let resolved_demag = runtime_plan
            .demag_realization
            .unwrap_or(fullmag_ir::ResolvedFemDemagIR::PoissonRobin);
        let mut provenance = crate::types::ExecutionProvenance {
            execution_engine: execution_engine.to_string(),
            precision: match runtime_plan.precision {
                fullmag_ir::ExecutionPrecision::Single => "single".to_string(),
                fullmag_ir::ExecutionPrecision::Double => "double".to_string(),
            },
            demag_operator_kind: if runtime_plan.enable_demag {
                Some(resolved_demag.provenance_name().to_string())
            } else {
                None
            },
            fft_backend: None,
            device_name: Some(device_info.name.clone()),
            compute_capability: Some(device_info.compute_capability.clone()),
            cuda_driver_version: Some(device_info.driver_version),
            cuda_runtime_version: Some(device_info.runtime_version),
            requested_integrator: runtime_plan
                .integrator
                .map(|integrator| format!("{integrator:?}")),
            resolved_integrator: runtime_plan
                .integrator
                .map(|integrator| format!("{integrator:?}")),
            requested_demag_realization: runtime_plan
                .demag_realization
                .map(|r| r.provenance_name().to_string()),
            resolved_demag_realization: if runtime_plan.enable_demag {
                Some(resolved_demag.provenance_name().to_string())
            } else {
                None
            },
            timestep_policy,
            executed_physics_kinds: if native_relaxation_step.is_none()
                && runtime_plan.spin_torque_contract.is_some()
            {
                vec!["spin_torque".to_string()]
            } else {
                Vec::new()
            },
            dt_policy: None,
            mfem_device: runtime_plan.mfem_device_string.clone(),
            demag_refresh_interval_s: runtime_plan
                .field_refresh
                .as_ref()
                .and_then(|policy| policy.demag_interval_s),
            fem_assembly_mode: Some("legacy_sparse".to_string()),
            requested_cpu_threads: None,
            resolved_cpu_threads: None,
            requested_fem_omp_threads: initial_stats.and_then(|stats| {
                (stats.requested_fem_omp_threads > 0)
                    .then_some(stats.requested_fem_omp_threads as u32)
            }),
            effective_fem_omp_threads: initial_stats.and_then(|stats| {
                (stats.effective_fem_omp_threads > 0)
                    .then_some(stats.effective_fem_omp_threads as u32)
            }),
            fem_poisson_demag: crate::dispatch::fem_poisson_demag_provenance(
                &runtime_plan,
                initial_stats,
            ),
            fem_bem_demag: if runtime_plan.demag_realization
                == Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler)
            {
                backend
                    .demag_fem_bem_provenance()?
                    .map(|value| value.into_provenance())
            } else {
                None
            },
            random_seed: backend.resolved_thermal_seed(),
            ..Default::default()
        };
        crate::relaxation::apply_energy_minimizer_provenance(
            &mut provenance,
            runtime_plan.relaxation.as_ref(),
        );
        crate::relaxation::apply_fem_direct_minimizer_policy_provenance(
            &mut provenance,
            runtime_plan.relaxation.as_ref(),
            execution_engine == "fem_native_gpu",
            runtime_plan.gpu_bb_preconditioner,
        );
        crate::fem::relax::llg_overdamped::fill_provenance(&mut provenance, &runtime_plan);
        if native_relaxation_step.is_some() {
            provenance.energy_minimizer_realization =
                runtime_plan.relaxation.as_ref().and_then(|control| {
                    crate::relaxation::native_direct_minimizer_realization(
                        control.algorithm,
                        provenance.execution_engine == "fem_native_gpu",
                    )
                    .map(str::to_string)
                });
        } else if crate::fem::relax::llg_overdamped::uses_pure_damping(&runtime_plan) {
            provenance.energy_minimizer_realization =
                Some(crate::relaxation::NATIVE_LLG_TIME_INTEGRATOR_REALIZATION.into());
        }
        crate::dispatch::apply_native_fem_runtime_contract(
            &mut provenance,
            &runtime_plan,
            initial_stats,
            Some(&gpu_state_info),
            Some(&gpu_rk_plan_info),
        );
        let gpu_demag_provenance = backend.gpu_demag_linear_solver_provenance()?;
        crate::dispatch::apply_native_fem_gpu_demag_linear_solver_provenance(
            &mut provenance,
            Some(gpu_demag_provenance.requested_strategy),
            gpu_demag_provenance.resolved_linear_solver,
            gpu_demag_provenance.fallback_reason,
        );
        if execution_engine == "fem_native_gpu"
            && runtime_plan.relaxation.as_ref().is_some_and(|control| {
                control.algorithm == fullmag_ir::RelaxationAlgorithmIR::ProjectedGradientBb
            })
        {
            let bb_status = backend.gpu_bb_preconditioner_status()?;
            crate::relaxation::apply_native_fem_gpu_bb_preconditioner_runtime_provenance(
                &mut provenance,
                Some(bb_status.requested_policy),
                bb_status.resolved_enabled,
                &bb_status.solver_kind,
                &bb_status.preconditioner_kind,
                bb_status.fallback_reason.as_deref(),
            );
        }
        if execution_mode == fullmag_ir::ExecutionMode::Strict
            && execution_engine == "fem_native_gpu"
        {
            let build_info = strict_gpu_runtime_build_info()?;
            provenance.mfem_version = Some(build_info.mfem_version);
            provenance.hypre_version = Some(build_info.hypre_version);
        }

        let llg_initial_dt = provenance
            .timestep_policy
            .as_ref()
            .map(|policy| policy.initial_dt());
        let mut artifacts = crate::artifact_pipeline::ArtifactRecorder::in_memory(provenance);
        if native_relaxation_step.is_some() && current_stats.step == 0 {
            artifacts.record_scalar(&current_stats)?;
        }

        let latest_stats: Option<StepStats>;
        let terminal_stats: Option<StepStats>;
        let mut energy_plateau = crate::relaxation::RelaxationEnergyPlateauWindow::default();
        let backend_completion: Option<fullmag_ir::StageCompletionIR>;
        let last_preview_revision: Option<u64> = None;
        let cancelled: bool;
        let paused: bool;
        let preview_handoff: crate::fem::relax::preview::FemPreviewHandoff;

        let requires_gpu_execution_receipt = native_relaxation_step.is_none()
            || native_relaxation_step.is_some_and(|control| {
                crate::fem::relax::algorithm::is_direct_minimizer(control.algorithm)
            });
        if let Some(native_step_control) = native_relaxation_step {
            let outcome = crate::fem::relax::direct_minimizer::execute_direct_minimizer(
                &mut backend,
                engine,
                &runtime_plan,
                &fem_mesh_generation_id,
                node_count,
                native_step_control,
                current_stats,
                live.as_mut(),
                &mut artifacts,
                &mut steps,
                last_preview_revision,
            )?;
            latest_stats = outcome.latest_stats;
            terminal_stats = outcome.terminal_stats;
            backend_completion = outcome.backend_completion;
            cancelled = outcome.cancelled;
            paused = outcome.paused;
            preview_handoff = outcome.preview_handoff;
        } else {
            let dt = llg_initial_dt.expect("LLG execution requires a resolved timestep policy");
            let outcome = crate::fem::relax::llg_overdamped::execute_llg_overdamped(
                &mut backend,
                engine,
                &runtime_plan,
                &fem_mesh_generation_id,
                runtime_plan.time_stage.start_time_s + until_seconds,
                &time_events
                    .as_ref()
                    .expect("physical-time FEM relaxation requires an event schedule")
                    .times_s,
                node_count,
                dt,
                dt_is_fixed,
                current_stats,
                live.as_mut(),
                &mut artifacts,
                &mut steps,
                &mut energy_plateau,
                &mut field_schedules,
                last_preview_revision,
            )?;
            latest_stats = outcome.latest_stats;
            terminal_stats = None;
            backend_completion = outcome.backend_completion;
            cancelled = outcome.cancelled;
            paused = outcome.paused;
            preview_handoff = outcome.preview_handoff;
        }

        let executed =
            crate::fem::relax::finalize::finalize_native_fem_relaxation_with_vortex_and_options(
                &mut backend,
                engine,
                plan,
                &runtime_plan,
                &fem_mesh_generation_id,
                node_count,
                initial_magnetization,
                field_schedules,
                live.as_mut(),
                artifacts,
                steps,
                crate::fem::relax::finalize::NativeFemRelaxationFinalization {
                    latest_stats,
                    terminal_stats,
                    backend_completion,
                    cancelled,
                    paused,
                    preview_handoff,
                    fem_gpu_receipt_request: requires_gpu_execution_receipt.then(|| {
                        if execution_mode == fullmag_ir::ExecutionMode::Strict {
                            "strict_device".to_string()
                        } else if native_execution_mode == "hybrid_legacy_sparse" {
                            "hybrid".to_string()
                        } else {
                            "gpu".to_string()
                        }
                    }),
                },
                vortex_terminal,
                false,
                skip_m_download,
            )?;
        self.resident_magnetization = if skip_m_download {
            None
        } else {
            Some(executed.result.final_magnetization.clone())
        };
        self.key = Some(key);
        self.backend = Some(backend);
        Ok(executed)
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
impl Drop for NativeFemBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            if self.stage_oersted_provider.is_some() {
                unsafe {
                    let _ = ffi::fullmag_fem_backend_set_stage_oersted_callback_v1(
                        self.handle,
                        std::ptr::null(),
                    );
                }
            }
            if self.stage_transport_provider.is_some() {
                unsafe {
                    let _ = ffi::fullmag_fem_backend_set_stage_transport_callback_v1(
                        self.handle,
                        std::ptr::null(),
                    );
                }
            }
            unsafe { ffi::fullmag_fem_backend_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
fn last_global_error_or(fallback: &str) -> String {
    let err = unsafe { ffi::fullmag_fem_backend_last_error(std::ptr::null_mut()) };
    if !err.is_null() {
        let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string();
        if !msg.is_empty() {
            return msg;
        }
    }
    fallback.to_string()
}

#[cfg(all(test, any(feature = "fem-gpu", feature = "fem-native")))]
mod cpu_fixed_coupling_tests {
    use super::*;

    #[test]
    fn versioned_cpu_transfer_snapshot_preserves_counts_and_refusal_reason() {
        let mut raw = ffi::fullmag_fem_cpu_fixed_coupling_v1::default();
        raw.abi_version = ffi::FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION;
        raw.struct_size = std::mem::size_of_val(&raw) as u32;
        assert!(cpu_fixed_coupling_from_ffi(&raw).unwrap().is_none());
        raw.available = 1;
        raw.rhs.state = 1;
        raw.rhs.build_count = 1;
        raw.rhs.reuse_count = 77;
        raw.rhs.nnz = 99;
        raw.rhs.persistent_bytes = 4096;
        raw.rhs.setup_wall_time_ns = 12345;
        raw.rhs.setup_rss_baseline_bytes = 1000;
        raw.rhs.setup_observed_peak_rss_bytes = 1900;
        raw.rhs.setup_observed_peak_delta_bytes = 900;
        raw.rhs.setup_estimated_peak_delta_bytes = 1500;
        raw.recovery.state = 2;
        for (target, byte) in raw.recovery.reason.iter_mut().zip(b"budget refused") {
            *target = *byte as std::ffi::c_char;
        }
        let telemetry = cpu_fixed_coupling_from_ffi(&raw).unwrap().unwrap();
        assert_eq!(telemetry.rhs.state, "ready");
        assert_eq!(telemetry.rhs.build_count, 1);
        assert_eq!(telemetry.rhs.reuse_count, 77);
        assert_eq!(telemetry.rhs.nnz, 99);
        assert_eq!(telemetry.rhs.persistent_bytes, 4096);
        assert_eq!(telemetry.rhs.setup_wall_time_ns, 12345);
        assert_eq!(telemetry.rhs.setup_rss_baseline_bytes, 1000);
        assert_eq!(telemetry.rhs.setup_observed_peak_rss_bytes, 1900);
        assert_eq!(telemetry.rhs.setup_observed_peak_delta_bytes, 900);
        assert_eq!(telemetry.rhs.setup_estimated_peak_delta_bytes, 1500);
        assert_eq!(telemetry.recovery.state, "quadrature");
        assert_eq!(telemetry.recovery.reason, "budget refused");
        raw.available = 0;
        assert!(cpu_fixed_coupling_from_ffi(&raw).is_err());
        raw.available = 1;
        raw.rhs.state = 99;
        assert!(cpu_fixed_coupling_from_ffi(&raw).is_err());
        raw.rhs.state = 1;
        raw.recovery.reason.fill(1);
        assert!(cpu_fixed_coupling_from_ffi(&raw).is_err());
        raw.abi_version = 99;
        assert!(cpu_fixed_coupling_from_ffi(&raw).is_err());
    }
}

#[cfg(all(test, feature = "fem-gpu"))]
mod tests {
    use super::*;

    #[test]
    fn mapped_dg0_handoff_requires_independent_finite_upper_bound() {
        let verify = NativeFemBackend::require_mapped_stationarity;
        assert!(verify(0.002, 0.003).is_ok());
        for (torque, upper) in [
            (0., 0.0030001), (0.004, 0.004), (0.002, 0.001), (-1., 0.),
            (f64::NAN, 0.), (0., f64::NAN), (0., f64::INFINITY),
        ] {
            assert!(verify(torque, upper).is_err());
        }
    }

    #[test]
    fn llg_persistent_fem_rebinds_thermal_cursor_without_rebuilding() {
        use crate::fem::engine::FemEngineKind;
        use fullmag_ir::{SeedPolicy, ThermalSeedConfig, ThermalStreamState};

        for (engine, device, available) in [
            (FemEngineKind::CpuNative, "cpu", is_cpu_available()),
            (FemEngineKind::NativeGpu, "cuda", is_gpu_available()),
        ] {
            if !available {
                assert!(device != "cuda" || std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref() != Ok("1"),
                    "CUDA FEM is required for LLG qualification");
                continue;
            }
            let mut plan = make_llg_test_plan();
            for node in &mut plan.mesh.nodes {
                for coordinate in node {
                    *coordinate *= 1.0e-8;
                }
            }
            plan.hmax *= 1.0e-8;
            plan.mfem_device_string = Some(device.into());
            plan.temperature = Some(300.0);
            plan.external_field = Some([0.0, 0.0, 1.0e5]);
            plan.fixed_timestep = Some(1.0e-15);
            plan.integrator = Some(fullmag_ir::IntegratorChoice::Heun);
            plan.adaptive_timestep = None;
            plan.thermal_seed_config = Some(ThermalSeedConfig {
                policy: SeedPolicy::Fixed,
                seed: Some(42),
                runtime_stream: None,
            });
            let execute_run = |session: &mut PersistentNativeFemSession, plan: &FemPlanIR| {
                let context = crate::types::FemStageExecutionContext::from_fem_plan(plan);
                session.execute_relax_with_context(
                    engine, plan, &context, 1.0e-15, None, fullmag_ir::ExecutionMode::Strict,
                ).expect("thermal FEM stage")
            };
            let execute = |session: &mut PersistentNativeFemSession, plan: &FemPlanIR| {
                execute_run(session, plan).result.final_magnetization
            };
            let mut session = PersistentNativeFemSession::new();
            session.configure_supervisor(0, true);
            let initial = execute(&mut session, &plan);
            plan.thermal_seed_config.as_mut().unwrap().runtime_stream =
                Some(ThermalStreamState { resolved_seed: 42, next_interval: 100 });
            let continued_run = execute_run(&mut session, &plan);
            let mut fresh = PersistentNativeFemSession::new();
            fresh.configure_supervisor(0, true);
            let expected_run = execute_run(&mut fresh, &plan);
            let distance = |a: &[[f64; 3]], b: &[[f64; 3]]| {
                if a.len() != b.len() || a.iter().flatten().chain(b.iter().flatten()).any(|x| !x.is_finite()) {
                    return f64::INFINITY;
                }
                a.iter().flatten().zip(b.iter().flatten())
                    .map(|(x, y)| (x - y).abs()).fold(0.0_f64, f64::max)
            };
            let continued = continued_run.result.final_magnetization;
            let expected = expected_run.result.final_magnetization;
            let final_distance = distance(&continued, &expected);
            if final_distance >= 1.0e-10 {
                let nodes = plan.mesh.nodes.len();
                let reused_field = session.backend.as_ref().unwrap().copy_h_therm(nodes)
                    .expect("copy reused thermal field");
                let fresh_field = fresh.backend.as_ref().unwrap().copy_h_therm(nodes)
                    .expect("copy fresh thermal field");
                panic!(concat!("{}: continued stream differs from fresh: final_m={:e}, ",
                    "initial_m={:e}, thermal_field={:e}, terminal_times={:?}/{:?}, seeds={:?}/{:?}"),
                    device, final_distance,
                    distance(&continued_run.initial_magnetization, &expected_run.initial_magnetization),
                    distance(&reused_field, &fresh_field),
                    continued_run.result.steps.last().map(|step| step.time),
                    expected_run.result.steps.last().map(|step| step.time),
                    session.backend.as_ref().unwrap().resolved_thermal_seed(),
                    fresh.backend.as_ref().unwrap().resolved_thermal_seed());
            }
            assert!(distance(&initial, &continued) > 1.0e-9, "{device}: cursor did not change noise");
            plan.thermal_seed_config.as_mut().unwrap().runtime_stream = None;
            let reset = execute(&mut session, &plan);
            assert!(distance(&initial, &reset) < 1.0e-10, "{device}: reset did not restore initial stream");
            // A changed seed must reach both the native draw and provenance.
            plan.thermal_seed_config.as_mut().unwrap().seed = Some(43);
            let changed = execute(&mut session, &plan);
            assert_eq!(session.backend.as_ref().unwrap().resolved_thermal_seed(), Some(43));
            let mut fresh_changed = PersistentNativeFemSession::new();
            fresh_changed.configure_supervisor(0, true);
            let expected_changed = execute(&mut fresh_changed, &plan);
            assert!(distance(&changed, &expected_changed) < 1.0e-10, "{device}: changed seed differs from fresh");

            // Entropy on creation must be the same seed recorded in provenance.
            plan.thermal_seed_config.as_mut().unwrap().policy = SeedPolicy::SystemEntropy;
            plan.thermal_seed_config.as_mut().unwrap().seed = None;
            let mut entropy = PersistentNativeFemSession::new();
            entropy.configure_supervisor(0, true);
            let entropy_result = execute(&mut entropy, &plan);
            let seed = entropy.backend.as_ref().unwrap().resolved_thermal_seed().unwrap();
            // Switching an existing session to entropy also records its actual draw.
            let entropy_reused = execute(&mut session, &plan);
            let reused_seed = session.backend.as_ref().unwrap().resolved_thermal_seed().unwrap();
            let _next_entropy = execute(&mut session, &plan);
            let next_seed = session.backend.as_ref().unwrap().resolved_thermal_seed().unwrap();
            assert_ne!(reused_seed, next_seed, "{device}: independent entropy runs reused a seed");
            assert_eq!(session.current_thermal_seed, next_seed);
            plan.thermal_seed_config.as_mut().unwrap().policy = SeedPolicy::Fixed;
            plan.thermal_seed_config.as_mut().unwrap().seed = Some(reused_seed);
            let mut fresh_reused = PersistentNativeFemSession::new();
            fresh_reused.configure_supervisor(0, true);
            let replay_reused = execute(&mut fresh_reused, &plan);
            assert!(distance(&entropy_reused, &replay_reused) < 1.0e-10, "{device}: reused entropy seed cannot replay");
            plan.thermal_seed_config.as_mut().unwrap().seed = Some(seed);
            let mut fresh_replay = PersistentNativeFemSession::new();
            fresh_replay.configure_supervisor(0, true);
            let replay = execute(&mut fresh_replay, &plan);
            assert!(distance(&entropy_result, &replay) < 1.0e-10, "{device}: entropy seed cannot replay");
            assert_eq!(session.stats().create_count, 1);
            assert_eq!(session.stats().reuse_count, 5);

            // A disabled thermal field must not resolve or validate a dormant seed.
            plan.thermal_seed_config.as_mut().unwrap().seed = Some(0);
            plan.temperature = None;
            let _nonthermal = execute(&mut session, &plan);
            assert_eq!(session.current_thermal_seed, 0);
            assert_eq!(session.backend.as_ref().unwrap().resolved_thermal_seed(), None);
            // Enabling thermal noise with a fixed zero seed is invalid on reuse too.
            plan.temperature = Some(300.0);
            let context = crate::types::FemStageExecutionContext::from_fem_plan(&plan);
            let error = session.execute_relax_with_context(
                engine, &plan, &context, 1.0e-15, None, fullmag_ir::ExecutionMode::Strict,
            ).err().expect("fixed zero thermal seed must be rejected");
            assert!(error.message.contains("fixed thermal seed must be positive"));
        }
    }

    #[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
    #[test]
    fn persistent_mechanical_context_changes_with_strain_and_equal_size_mesh() {
        let mut plan = make_test_plan();
        let key = |p: &fullmag_ir::FemPlanIR| NativeFemSessionKey::from_plan(
            crate::dispatch::FemEngine::CpuNative, fullmag_ir::ExecutionMode::Strict, p, false,
        ).unwrap();
        plan.magnetoelastic = Some(fullmag_ir::FemMagnetoelasticPlanIR {
            b1: 1e6, b2: -4e6, prescribed_strain: Some([0.0; 6]),
        });
        let original = key(&plan);
        plan.external_field = Some([10.0, 0.0, 0.0]);
        assert_eq!(key(&plan), original);
        plan.magnetoelastic.as_mut().unwrap().prescribed_strain = Some([0.01; 6]);
        let strained = key(&plan);
        assert_ne!(strained, original);
        plan.mesh.nodes[0][0] += 1e-9;
        assert_ne!(key(&plan), strained);
    }

    #[test]
    fn pml_descriptors_preserve_each_qualified_face() {
        let faces = vec!["a:x-".to_string(), "b:y+".to_string()];
        let descriptors = pack_fem_pml_faces(&faces, 0.25, 1e-6, 8e9, |face| {
            Ok(if face == "a:x-" { (9 << 16) | 1 } else { (17 << 16) | 8 })
        }).unwrap();
        assert_eq!(descriptors.len(), 2);
        assert_eq!(descriptors[0].facet_marker, (9 << 16) | 1);
        assert_eq!(descriptors[1].facet_marker, (17 << 16) | 8);
        assert_eq!(descriptors[1].pml_width_m, 0.25);
    }

    #[test]
    fn frozen_spins_preview_is_a_binary_scalar_on_the_magnetic_fem_carrier() {
        let request = LivePreviewRequest {
            quantity: "frozen_spins".to_string(),
            auto_scale_enabled: false,
            ..Default::default()
        };
        let active_mask = Arc::<[bool]>::from(vec![true, true, false, true]);
        let frozen_mask = Arc::<[bool]>::from(vec![true, false, false, true]);

        let direct =
            build_native_fem_frozen_spins_preview_field(&request, &frozen_mask, &active_mask)
                .expect("direct FEM Frozen Spins preview");
        let asynchronous = NativeFemPreviewSnapshot {
            handle: ptr::null_mut(),
            request,
            active_mask: Some(active_mask),
            host_frozen_mask: Some(frozen_mask),
        }
        .into_live_preview_field()
        .expect("host-backed FEM Frozen Spins preview snapshot");

        assert_eq!(direct.quantity, "frozen_spins");
        assert_eq!(direct.unit, "1");
        assert_eq!(direct.vector_field_values, vec![1.0, 0.0, 0.0, 1.0]);
        assert_eq!(direct.active_mask, Some(vec![true, true, false, true]));
        assert_eq!(asynchronous, direct);
    }

    #[test]
    fn demag_diagnostics_mapping_preserves_each_ffi_field() {
        let mut ffi_stats =
            unsafe { std::mem::MaybeUninit::<ffi::fullmag_fem_step_stats>::zeroed().assume_init() };
        ffi_stats.demag_potential_order = 3;
        ffi_stats.demag_potential_true_dof_count = 123_456;
        ffi_stats.demag_variational_energy_joules = -7.25;
        ffi_stats.demag_recovered_field_energy_joules = 9.5;
        let mut step_stats = StepStats::default();

        copy_demag_diagnostics(&mut step_stats, &ffi_stats);

        assert_eq!(step_stats.demag_potential_order, 3);
        assert_eq!(step_stats.demag_potential_true_dof_count, 123_456);
        assert_eq!(step_stats.demag_variational_energy_joules, -7.25);
        assert_eq!(step_stats.demag_recovered_field_energy_joules, 9.5);
    }

    #[test]
    fn endpoint_cache_telemetry_mapping_preserves_public_receipt() {
        let mut raw = ffi::fullmag_fem_endpoint_cache_telemetry_v1::default();
        raw.abi_version = ffi::FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION;
        raw.struct_size = std::mem::size_of_val(&raw) as u32;
        raw.available = 1;
        raw.final_refresh_reason = ffi::FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT;
        raw.cache_state_valid = 1;
        raw.cache_time_valid = 1;
        raw.cache_dynamic_sources_valid = 1;
        raw.cache_transport_valid = 1;
        raw.cache_projection_valid = 1;
        raw.final_rhs_evaluations = 2;
        raw.extra_poisson_solves = 3;
        raw.endpoint_cache_hits = 4;
        raw.endpoint_refreshes = 5;
        raw.accepted_step_wall_time_ns = 6;

        let telemetry = endpoint_cache_telemetry_from_ffi(&raw)
            .unwrap()
            .expect("available endpoint receipt");
        assert_eq!(telemetry.final_refresh_reason, "cache_hit");
        assert!(telemetry.cache_state_valid);
        assert!(telemetry.cache_time_valid);
        assert!(telemetry.cache_dynamic_sources_valid);
        assert!(telemetry.cache_transport_valid);
        assert!(telemetry.cache_projection_valid);
        assert_eq!(telemetry.final_rhs_evaluations, 2);
        assert_eq!(telemetry.extra_poisson_solves, 3);
        assert_eq!(telemetry.endpoint_cache_hits, 4);
        assert_eq!(telemetry.endpoint_refreshes, 5);
        assert_eq!(telemetry.accepted_step_wall_time_ns, 6);
    }

    #[test]
    fn endpoint_cache_telemetry_mapping_rejects_corrupt_receipts() {
        let mut raw = ffi::fullmag_fem_endpoint_cache_telemetry_v1::default();
        raw.abi_version = ffi::FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION;
        raw.struct_size = std::mem::size_of_val(&raw) as u32;
        raw.available = 1;
        raw.final_refresh_reason = 99;
        assert!(endpoint_cache_telemetry_from_ffi(&raw).is_err());

        raw.final_refresh_reason = ffi::FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT;
        raw.cache_state_valid = 2;
        assert!(endpoint_cache_telemetry_from_ffi(&raw).is_err());
    }

    #[test]
    fn representation_receipt_mapping_preserves_public_provenance() {
        let raw = ffi::fullmag_fem_representation_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_representation_receipt_v1>() as u32,
            state_space: ffi::FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS,
            ms_location: ffi::FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0,
            a_location: ffi::FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1,
            reserved0: 0,
            local_node_count: 8,
            true_node_count: 6,
            periodic_map_revision: 17,
            representation_copy_count: 11,
            gather_scatter_bytes: 1_056,
            invalid_space_assertion_count: 0,
            hot_loop_representation_copy_count: 7,
            hot_loop_gather_scatter_bytes: 672,
        };

        let receipt = representation_receipt_from_ffi(&raw).unwrap();
        assert_eq!(receipt.schema_version, 1);
        assert_eq!(receipt.state_space, FemStateRepresentation::LocalNodeAos);
        assert_eq!(receipt.ms_location, FemMaterialFieldLocation::ElementDg0);
        assert_eq!(receipt.a_location, FemMaterialFieldLocation::NodalP1);
        assert_eq!(receipt.local_node_count, 8);
        assert_eq!(receipt.true_node_count, 6);
        assert_eq!(receipt.periodic_map_revision, 17);
        assert_eq!(receipt.representation_copy_count, 11);
        assert_eq!(receipt.gather_scatter_bytes, 1_056);
        assert_eq!(receipt.hot_loop_representation_copy_count, 7);
        assert_eq!(receipt.hot_loop_gather_scatter_bytes, 672);
    }

    #[test]
    fn representation_receipt_mapping_rejects_corrupt_provenance() {
        let mut raw = ffi::fullmag_fem_representation_receipt_v1 {
            abi_version: ffi::FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fem_representation_receipt_v1>() as u32,
            state_space: ffi::FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS,
            ms_location: ffi::FULLMAG_FEM_MATERIAL_LOCATION_SCALAR,
            a_location: ffi::FULLMAG_FEM_MATERIAL_LOCATION_SCALAR,
            local_node_count: 4,
            true_node_count: 2,
            periodic_map_revision: 0,
            ..Default::default()
        };
        assert!(representation_receipt_from_ffi(&raw).is_err());

        raw.periodic_map_revision = 1;
        raw.reserved0 = 1;
        assert!(representation_receipt_from_ffi(&raw).is_err());

        raw.reserved0 = 0;
        raw.hot_loop_representation_copy_count = 2;
        raw.representation_copy_count = 1;
        assert!(representation_receipt_from_ffi(&raw).is_err());
    }

    #[test]
    fn representation_receipt_reaches_public_step_stats() {
        if !is_gpu_available() {
            eprintln!("skipping representation receipt E2E: native MFEM stack unavailable");
            return;
        }
        let plan = make_exchange_only_plan();
        let mut backend = NativeFemBackend::create(&plan).expect("native FEM receipt create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed timestep"))
            .expect("native FEM receipt step");
        let receipt = stats
            .fem_representation_receipt
            .expect("public StepStats representation receipt");
        assert_eq!(receipt.schema_version, 1);
        assert_eq!(receipt.state_space, FemStateRepresentation::LocalNodeAos);
        assert_eq!(receipt.ms_location, FemMaterialFieldLocation::Scalar);
        assert_eq!(receipt.a_location, FemMaterialFieldLocation::Scalar);
        assert_eq!(receipt.local_node_count, plan.mesh.nodes.len() as u64);
        assert_eq!(receipt.true_node_count, plan.mesh.nodes.len() as u64);
        assert_eq!(receipt.periodic_map_revision, 0);
        assert_eq!(receipt.invalid_space_assertion_count, 0);
    }

    #[test]
    fn native_fem_nonfinite_torque_is_error() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
            assert!(checked_native_nonnegative("max_torque_Apm", value).is_err());
        }
        assert_eq!(
            checked_native_nonnegative("max_torque_Apm", 0.0).unwrap(),
            0.0
        );
    }

    #[test]
    fn native_fem_rejects_corrupt_mesh_before_ffi_packaging() {
        let mut plan = make_test_plan();
        plan.mesh.set_tet4_cells(vec![[0, 1, 3, 2]]);

        let error = match NativeFemBackend::create_with_initial_effective_field(&plan, false) {
            Ok(_) => panic!("inverted mesh must fail before native ABI packaging"),
            Err(error) => error,
        };
        assert!(error.message.contains("negative tetra orientation"));
        assert!(error.message.contains("before ABI packaging"));
    }

    #[test]
    fn runner_mesh_pack_borrows_complete_lagrange_geometry_in_si() {
        let mut plan = make_test_plan();
        plan.mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![
                [0.625, 0.0, 0.0],
                [0.0, 0.5, 0.0],
                [0.0, 0.0, 0.5],
                [0.5, 0.5, 0.0],
                [0.5, 0.0, 0.5],
                [0.0, 0.5, 0.5],
            ],
        });
        let packed = PackedNativeMesh::new(&plan.mesh);
        let desc = packed.descriptor(&plan.mesh);
        let geo = plan.mesh.quadratic_geometry.as_ref().unwrap();
        assert_eq!(desc.nodes_xyz_len, 12);
        assert_eq!(desc.geometry_edges_len, 12);
        assert_eq!(desc.geometry_points_m_len, 18);
        assert_eq!(desc.geometry_edges, geo.edges.as_flattened().as_ptr());
        assert_eq!(desc.geometry_points_m, geo.points_m.as_flattened().as_ptr());
    }

    #[test]
    fn runner_mesh_pack_preserves_all_typed_csr_buffers_and_lifetimes() {
        let mut plan = make_test_plan();
        plan.mesh.nodes.extend([
            [2.0, 0.0, 0.0],
            [3.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 1.0],
            [3.0, 0.0, 1.0],
            [2.0, 1.0, 1.0],
        ]);
        plan.mesh.cells = fullmag_ir::FemConnectivityIR {
            types: vec![
                fullmag_ir::FemCellTypeIR::Tet4,
                fullmag_ir::FemCellTypeIR::Prism6,
            ],
            offsets: vec![0, 4, 10],
            nodes: vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
            global_ordinals: vec![41, 99],
            mesh_parts: Vec::new(),
        };
        plan.mesh.element_markers = vec![7, 8];
        plan.mesh.facets = fullmag_ir::FemFacetConnectivityIR {
            types: vec![
                fullmag_ir::FemFacetTypeIR::Tri3,
                fullmag_ir::FemFacetTypeIR::Quad4,
            ],
            roles: vec![
                fullmag_ir::FemFacetRoleIR::Exterior,
                fullmag_ir::FemFacetRoleIR::PeriodicSeam,
            ],
            offsets: vec![0, 3, 7],
            nodes: vec![0, 2, 1, 4, 5, 8, 7],
            global_ordinals: vec![501, 502],
        };
        plan.mesh.boundary_markers = vec![11, 12];
        plan.mesh.periodic_node_pairs = vec![MeshPeriodicNodePairIR {
            pair_id: "p".into(),
            node_a: 4,
            node_b: 5,
        }];
        plan.mesh.periodic_boundary_pairs = vec![MeshPeriodicBoundaryPairIR {
            pair_id: "p".into(),
            source_marker: None,
            destination_marker: None,
            marker_a: 11,
            marker_b: 12,
            translation: None,
            tolerance: None,
            axis_hint: None,
            orientation: None,
            pairing_policy: None,
        }];
        let packed = PackedNativeMesh::new(&plan.mesh);
        let descriptor = packed.descriptor(&plan.mesh);
        assert_eq!(
            descriptor.abi_version,
            ffi::FULLMAG_FEM_MESH_DESC_ABI_VERSION
        );
        assert_eq!(
            descriptor.struct_size,
            std::mem::size_of::<ffi::fullmag_fem_mesh_desc>() as u32
        );
        assert_eq!(descriptor.nodes_xyz_len, 30);
        assert!(descriptor.geometry_edges.is_null());
        assert_eq!(descriptor.geometry_edges_len, 0);
        assert!(descriptor.geometry_points_m.is_null());
        assert_eq!(descriptor.geometry_points_m_len, 0);
        assert_eq!(descriptor.cell_types_len, 2);
        assert_eq!(descriptor.cell_offsets_len, 3);
        assert_eq!(descriptor.cell_nodes_len, 10);
        assert_eq!(descriptor.cell_global_ordinals_len, 2);
        assert_eq!(descriptor.cell_markers_len, 2);
        assert_eq!(descriptor.facet_types_len, 2);
        assert_eq!(descriptor.facet_roles_len, 2);
        assert_eq!(descriptor.facet_offsets_len, 3);
        assert_eq!(descriptor.facet_nodes_len, 7);
        assert_eq!(descriptor.facet_global_ordinals_len, 2);
        assert_eq!(descriptor.facet_markers_len, 2);
        assert_eq!(descriptor.periodic_node_pairs_len, 2);
        assert_eq!(descriptor.periodic_boundary_pair_markers_len, 2);
        unsafe {
            assert_eq!(
                std::slice::from_raw_parts(descriptor.nodes_xyz, 30),
                packed.nodes_xyz
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.cell_types, 2),
                &[1, 2]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.cell_offsets, 3),
                &[0, 4, 10]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.cell_nodes, 10),
                &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.cell_global_ordinals, 2),
                &[41, 99]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.cell_markers, 2),
                &[7, 8]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_types, 2),
                &[1, 2]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_roles, 2),
                &[1, 3]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_offsets, 3),
                &[0, 3, 7]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_nodes, 7),
                &[0, 2, 1, 4, 5, 8, 7]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_global_ordinals, 2),
                &[501, 502]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.facet_markers, 2),
                &[11, 12]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.periodic_node_pairs, 2),
                &[4, 5]
            );
            assert_eq!(
                std::slice::from_raw_parts(descriptor.periodic_boundary_pair_markers, 2),
                &[11, 12]
            );
        }
        assert_eq!(packed.nodes_xyz.len(), plan.mesh.nodes.len() * 3);

        let mut empty_mesh = plan.mesh.clone();
        empty_mesh.nodes.clear();
        empty_mesh.cells.types.clear();
        empty_mesh.cells.offsets.clear();
        empty_mesh.cells.nodes.clear();
        empty_mesh.cells.global_ordinals.clear();
        empty_mesh.element_markers.clear();
        empty_mesh.facets.types.clear();
        empty_mesh.facets.roles.clear();
        empty_mesh.facets.offsets.clear();
        empty_mesh.facets.nodes.clear();
        empty_mesh.facets.global_ordinals.clear();
        empty_mesh.boundary_markers.clear();
        empty_mesh.periodic_node_pairs.clear();
        empty_mesh.periodic_boundary_pairs.clear();
        let empty_packed = PackedNativeMesh::new(&empty_mesh);
        let empty = empty_packed.descriptor(&empty_mesh);
        assert!(empty.nodes_xyz.is_null());
        assert!(empty.cell_types.is_null());
        assert!(empty.cell_offsets.is_null());
        assert!(empty.cell_nodes.is_null());
        assert!(empty.cell_global_ordinals.is_null());
        assert!(empty.cell_markers.is_null());
        assert!(empty.facet_types.is_null());
        assert!(empty.facet_roles.is_null());
        assert!(empty.facet_offsets.is_null());
        assert!(empty.facet_nodes.is_null());
        assert!(empty.facet_global_ordinals.is_null());
        assert!(empty.facet_markers.is_null());
        assert!(empty.periodic_node_pairs.is_null());
        assert!(empty.periodic_boundary_pair_markers.is_null());
        assert_eq!(empty.nodes_xyz_len, 0);
        assert_eq!(empty.cell_types_len, 0);
        assert_eq!(empty.cell_offsets_len, 0);
        assert_eq!(empty.cell_nodes_len, 0);
        assert_eq!(empty.cell_global_ordinals_len, 0);
        assert_eq!(empty.cell_markers_len, 0);
        assert_eq!(empty.facet_types_len, 0);
        assert_eq!(empty.facet_roles_len, 0);
        assert_eq!(empty.facet_offsets_len, 0);
        assert_eq!(empty.facet_nodes_len, 0);
        assert_eq!(empty.facet_global_ordinals_len, 0);
        assert_eq!(empty.facet_markers_len, 0);
        assert_eq!(empty.periodic_node_pairs_len, 0);
        assert_eq!(empty.periodic_boundary_pair_markers_len, 0);
    }

    #[test]
    fn native_fem_completion_uses_canonical_metric_ids() {
        let source = include_str!("../../../backends/fem/cpu/mfem/runtime/stage_completion.cpp");
        assert!(!source.contains("\"max_torque_Apm\""));
        assert!(source.contains("\"max_torque_apm\""));
    }
    use fullmag_engine::fem::{FemLlgProblem, FemLlgState, MeshTopology};
    use fullmag_engine::{EffectiveFieldTerms, LlgConfig, MaterialParameters, TimeIntegrator};
    use fullmag_ir::{
        AdaptiveTimeStepIR, AirBoxConfigIR, ExchangeBoundaryCondition, ExecutionPrecision,
        FemLinearSolverPolicy, FemMeshPartIR, FemMeshPartRole, FemMeshPartSelector,
        FemObjectSegmentIR, FemPlanIR, IntegratorChoice, MaterialIR, MeshIR,
        MeshPeriodicBoundaryPairIR, MeshPeriodicNodePairIR, RelaxStopIR, RelaxationAlgorithmIR,
        RelaxationControlIR, ResolvedFemDemagIR,
    };

    #[test]
    fn fem_snapshot_writer_transposes_aos_payload_to_component_major() {
        let values = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let mut bytes = Vec::new();

        write_fem_aos_f64_as_component_major(&values, 2, &mut bytes).expect("transpose payload");

        let decoded = bytes
            .chunks_exact(std::mem::size_of::<f64>())
            .map(|chunk| f64::from_le_bytes(chunk.try_into().expect("f64 chunk")))
            .collect::<Vec<_>>();
        assert_eq!(decoded, vec![1.0, 4.0, 2.0, 5.0, 3.0, 6.0]);
    }

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            if let Some(previous) = self.previous.take() {
                std::env::set_var(self.key, previous);
            } else {
                std::env::remove_var(self.key);
            }
        }
    }

    fn source_block<'a>(source: &'a str, start_marker: &str, end_marker: &str) -> &'a str {
        let start = source.find(start_marker).expect(start_marker);
        let rest = &source[start..];
        let end = rest.find(end_marker).expect(end_marker);
        &rest[..end]
    }

    #[test]
    fn native_pack_materializes_solved_antenna_as_preprojected_per_ampere_basis() {
        let mut plan = make_test_plan();
        plan.object_segments = vec![fullmag_ir::FemObjectSegmentIR {
            object_id: "magnet".into(),
            geometry_id: Some("magnet_geometry".into()),
            node_start: 1,
            node_count: 2,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 1,
        }];
        plan.time_stage.active_stage_id = Some("run".into());
        plan.time_stage.start_time_s = 2.0;
        plan.solved_antenna_drive_bases = vec![fullmag_ir::ResolvedSolvedAntennaDriveBasisIR {
            drive: fullmag_ir::SolvedAntennaDriveIR {
                id: "drive".into(),
                name: "Drive".into(),
                projection_ref: "projection".into(),
                port_mode_id: "common".into(),
                peak_current_a: 0.25,
                waveform: fullmag_ir::TimeDependenceIR::Sinusoidal {
                    frequency_hz: 5.0e9,
                    phase_rad: 0.3,
                    offset: 0.1,
                },
                bandwidth_declaration: None,
                time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
                activation: fullmag_ir::DriveActivationIR::StageIds {
                    stage_ids: vec!["run".into()],
                },
            },
            solution_id: "solution".into(),
            source_object_id: "antenna".into(),
            field_xyz_apm_per_a: vec![[4.0, 8.0, 12.0]; 4],
            projection_signature: "verified".into(),
        }];

        let (descriptors, _, points, _, _, bases, _) =
            pack_native_regional_field_drives(&plan).expect("packed solved antenna drive");
        assert_eq!(descriptors.len(), 1);
        assert_eq!(points.len(), 1);
        assert_eq!(
            bases,
            vec![vec![
                1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0, 2.0, 3.0, 1.0, 2.0, 3.0
            ]]
        );
        let descriptor = descriptors[0];
        assert_eq!(descriptor.spatial_profile.kind, 4);
        assert_eq!(descriptor.spatial_profile.preprojected_h_value_count, 12);
        assert_eq!(
            descriptor.spatial_profile.preprojected_h_xyz_a_per_m,
            bases[0].as_ptr()
        );
        assert_eq!(descriptor.waveform.kind, 1);
        assert_eq!(descriptor.time_origin, 0);
        assert_eq!(
            fullmag_plan::resolve_fem_antenna_projection_mask(
                &plan,
                &fullmag_ir::FieldTargetIR::Object {
                    object_id: "magnet".into()
                }
            )
            .unwrap(),
            Some(vec![false, true, true, false])
        );
        plan.time_stage.active_stage_id = Some("other".into());
        let error = pack_native_regional_field_drives(&plan)
            .err()
            .expect("inactive resolved basis must be rejected");
        assert!(error.message.contains("inactive in the current stage"));
    }

    #[test]
    fn task5_energy_density_terms_follow_resolved_spatial_operator_contracts() {
        let mut plan = make_test_plan();
        plan.enable_exchange = false;
        plan.external_field = None;
        plan.material.ku_field = Some(vec![1.0; plan.mesh.nodes.len()]);
        plan.material.kc2_field = Some(vec![2.0; plan.mesh.nodes.len()]);
        plan.dind_field = Some(vec![3.0; plan.mesh.nodes.len()]);
        plan.dbulk_field = Some(vec![4.0; plan.mesh.nodes.len()]);

        let terms = NativeFemEnergyDensityTerms::from_plan(&plan);
        assert_eq!(
            terms.observables_for("eden_total"),
            Some(vec![("H_ani", -0.5), ("H_dmi", -0.5), ("H_dmi_bulk", -0.5),])
        );
        assert!(terms.includes_cubic("eden_total"));
    }

    #[test]
    fn task5_dg0_ms_contract_takes_precedence_over_nodal_and_uniform_ms() {
        let mut plan = make_test_plan();
        plan.material.saturation_magnetisation = 1.0;
        plan.material.ms_field = Some(vec![3.0; plan.mesh.nodes.len()]);
        plan.ms_element_field = Some(vec![7.0]);

        let values = resolved_saturation_magnetisation_by_node(&plan).expect("resolved DG0 Ms");
        assert!(
            values.iter().all(|value| (*value - 7.0).abs() < 1.0e-12),
            "DG0 Ms must take precedence over nodal and uniform Ms: {values:?}"
        );
    }

    #[test]
    fn native_fem_direct_minimizer_without_solver_timestep_uses_internal_seed() {
        let mut plan = make_test_plan();
        plan.fixed_timestep = None;
        plan.adaptive_timestep = None;
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1e-6),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
        });

        assert_eq!(
            resolve_native_fem_plan_dt_seconds(&plan).expect("direct minimizer seed dt"),
            crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER
        );
    }

    #[test]
    fn native_fem_tangent_plane_without_solver_timestep_uses_internal_abi_seed() {
        let mut plan = make_test_plan();
        plan.fixed_timestep = None;
        plan.adaptive_timestep = None;
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1e-6),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
        });

        assert_eq!(
            resolve_native_fem_plan_dt_seconds(&plan).expect("TPI internal ABI seed"),
            crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER
        );
        assert_eq!(plan.fixed_timestep, None);
        assert_eq!(plan.adaptive_timestep, None);
    }

    #[test]
    fn static_field_probe_does_not_require_a_fem_timestep_policy() {
        let mut plan = make_test_plan();
        plan.fixed_timestep = None;
        plan.adaptive_timestep = None;
        plan.relaxation = None;
        plan.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR {
            quantity: fullmag_ir::StaticFieldQuantityIR::Demag,
        });
        assert_eq!(
            resolve_native_fem_plan_dt_seconds(&plan).unwrap(),
            crate::NON_LLG_RELAXATION_ABI_DT_PLACEHOLDER
        );
        assert!(native_fem_adaptive_config_from_plan(&plan).unwrap().is_none());
    }

    #[test]
    fn native_fem_non_relaxation_without_solver_timestep_still_errors() {
        let mut plan = make_test_plan();
        plan.fixed_timestep = None;
        plan.adaptive_timestep = None;
        plan.relaxation = None;

        let err = resolve_native_fem_plan_dt_seconds(&plan)
            .expect_err("non-relaxation plan must still require timestep policy");
        assert!(
            err.message
                .contains("no fixed_timestep or adaptive_timestep"),
            "{}",
            err.message
        );
    }

    #[test]
    fn native_runtime_markers_infer_airbox_ranges_when_element_markers_are_empty() {
        let mut plan = make_test_plan();
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes.push([2.0, 0.0, 0.0]);
        plan.mesh.set_tet4_cells(vec![[0, 1, 2, 3], [1, 2, 3, 4]]);
        plan.mesh.element_markers.clear();
        plan.object_segments.clear();
        plan.mesh_parts = vec![
            FemMeshPartIR {
                id: "part:magnet".to_string(),
                label: "magnet".to_string(),
                role: FemMeshPartRole::MagneticObject,
                object_id: Some("magnet".to_string()),
                geometry_id: Some("magnet_geom".to_string()),
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange { start: 0, count: 1 },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange {
                    start: 0,
                    count: 0,
                },
                node_selector: FemMeshPartSelector::NodeRange { start: 0, count: 4 },
                boundary_face_indices: Vec::new(),
                node_indices: Vec::new(),
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
                parent_id: None,
            },
            FemMeshPartIR {
                id: "part:air".to_string(),
                label: "Airbox".to_string(),
                role: FemMeshPartRole::Air,
                object_id: None,
                geometry_id: None,
                material_id: None,
                element_selector: FemMeshPartSelector::ElementRange { start: 1, count: 1 },
                boundary_face_selector: FemMeshPartSelector::BoundaryFaceRange {
                    start: 0,
                    count: 0,
                },
                node_selector: FemMeshPartSelector::NodeRange { start: 1, count: 4 },
                boundary_face_indices: Vec::new(),
                node_indices: Vec::new(),
                facet_global_ordinals: Vec::new(),
                bounds_min: None,
                bounds_max: None,
                parent_id: None,
            },
        ];

        let markers = infer_native_runtime_element_markers(&plan)
            .expect("native marker inference should succeed")
            .expect("shared-domain marker inference should return explicit markers");

        assert_eq!(markers, vec![1, 0]);
    }

    #[test]
    fn native_runtime_markers_normalize_mesh_only_object_region_markers() {
        let mut plan = make_test_plan();
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.mesh.nodes.push([2.0, 0.0, 0.0]);
        plan.mesh
            .set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 2, 4], [1, 2, 3, 4]]);
        plan.mesh.element_markers = vec![1, 2, 0];
        plan.object_segments = vec![
            FemObjectSegmentIR {
                object_id: "film".to_string(),
                geometry_id: Some("film".to_string()),
                node_start: 0,
                node_count: 4,
                element_start: 0,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
            FemObjectSegmentIR {
                object_id: "film".to_string(),
                geometry_id: Some("film:refinement".to_string()),
                node_start: 0,
                node_count: 5,
                element_start: 1,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
            FemObjectSegmentIR {
                object_id: "__air__".to_string(),
                geometry_id: None,
                node_start: 0,
                node_count: 0,
                element_start: 2,
                element_count: 1,
                boundary_face_start: 0,
                boundary_face_count: 0,
            },
        ];

        let markers = normalized_native_runtime_element_markers(&plan)
            .expect("mesh-only region markers should normalize")
            .expect("non-empty element markers should produce runtime markers");

        assert_eq!(markers, vec![1, 1, 0]);
    }

    #[test]
    fn native_runtime_markers_reject_unexplained_multiple_nonzero_markers() {
        let mut plan = make_test_plan();
        plan.mesh
            .set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 2, 3], [0, 1, 2, 3]]);
        plan.mesh.element_markers = vec![1, 2, 0];
        plan.object_segments.clear();
        plan.mesh_parts.clear();
        plan.region_materials.clear();

        let error = normalized_native_runtime_element_markers(&plan)
            .expect_err("unexplained multiple nonzero markers must be rejected");

        assert!(error.message.contains("without region_materials"));
    }

    #[test]
    fn native_runtime_markers_reject_region_materials_missing_mesh_marker() {
        let mut plan = make_test_plan();
        plan.mesh
            .set_tet4_cells(vec![[0, 1, 2, 3], [0, 1, 2, 3], [0, 1, 2, 3]]);
        plan.mesh.element_markers = vec![1, 2, 0];
        plan.region_materials = vec![fullmag_ir::FemRegionMaterialIR {
            object_id: "film".to_string(),
            element_marker: 1,
            material: plan.material.clone(),
        }];

        let error = normalized_native_runtime_element_markers(&plan)
            .expect_err("region_materials must declare every nonzero mesh marker");

        assert!(error.message.contains("not declared in region_materials"));
    }

    #[test]
    fn native_fem_disables_precession_for_llg_overdamped_relaxation() {
        let mut plan = make_test_plan();
        assert!(native_fem_precession_enabled(&plan));

        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: None,
                max_relaxation_time_s: None,
            },
        });
        assert!(!native_fem_precession_enabled(&plan));

        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: None,
                max_relaxation_time_s: None,
            },
        });
        assert!(native_fem_precession_enabled(&plan));
    }

    #[test]
    fn native_fem_ffi_plan_carries_precession_mode() {
        let source = include_str!("native_fem.rs");
        let plan_desc_start = source
            .find("let mut plan_desc = ffi::fullmag_fem_plan_desc")
            .expect("native FEM FFI plan desc literal");
        let plan_desc_body = &source[plan_desc_start..];
        let plan_desc_end = plan_desc_body
            .find("        // Build adaptive config if present")
            .expect("native FEM FFI plan desc end");
        let plan_desc_body = &plan_desc_body[..plan_desc_end];
        assert!(
            plan_desc_body.contains("has_precession_enabled: 1"),
            "native FEM FFI plan must explicitly set the precession mode field"
        );
        assert!(
            plan_desc_body.contains("precession_enabled: if native_fem_precession_enabled(plan)"),
            "native FEM FFI plan must lower llg_overdamped into the native precession flag"
        );
        assert!(
            plan_desc_body.contains(".ms_element_field")
                && plan_desc_body.contains(".a_element_field"),
            "native FEM FFI plan must pass FEM per-element material coefficient arrays through to the native ABI"
        );
    }

    #[test]
    fn native_fem_cpu_relax_step_algorithms_advance_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM relaxation ABI runtime test: CPU MFEM stack unavailable"
            );
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
            RelaxationAlgorithmIR::TangentPlaneImplicit,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(1),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM relaxation create");
            let initial_stats = backend
                .snapshot_step_stats(plan.mesh.nodes.len())
                .expect("initial native FEM relaxation stats");
            let stats = backend
                .relax_step(algorithm, plan.mesh.nodes.len())
                .expect("native FEM relaxation step")
                .expect("native FEM relaxation step should not be interrupted");
            let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

            assert_eq!(
                stats.step, 1,
                "{algorithm:?} must publish one accepted step"
            );
            assert!(stats.dt.is_finite(), "{algorithm:?} dt must be finite");
            assert!(stats.dt >= 0.0, "{algorithm:?} dt must be non-negative");
            assert!(
                stats.e_total.is_finite(),
                "{algorithm:?} total energy must be finite"
            );
            assert!(
                stats.max_torque_Apm.is_finite(),
                "{algorithm:?} torque must be finite"
            );
            assert!(
                stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
                "{algorithm:?} must not increase energy beyond tolerance: initial={} final={}",
                initial_stats.e_total,
                stats.e_total
            );
            for (node, m) in magnetization.iter().enumerate() {
                let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                assert_scalar_close(
                    &format!("{algorithm:?}.m_norm[{node}]"),
                    norm,
                    1.0,
                    5e-12,
                    1e-12,
                );
            }
        }
    }

    #[test]
    fn native_fem_direct_minimizers_advance_with_local_energy_terms_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM direct-minimizer local-energy test: CPU MFEM stack unavailable"
            );
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
            plan.external_field = Some([0.0, 0.0, 2.0e5]);
            plan.material.uniaxial_anisotropy = Some(5.0e4);
            plan.material.uniaxial_anisotropy_k2 = Some(1.0e4);
            plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(1),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM direct-minimizer local-energy create");
            let initial_stats = backend
                .snapshot_step_stats(plan.mesh.nodes.len())
                .expect("initial native FEM direct-minimizer local-energy stats");
            let stats = backend
                .relax_step(algorithm, plan.mesh.nodes.len())
                .expect("native FEM direct-minimizer local-energy step")
                .expect("native FEM direct-minimizer local-energy step should not be interrupted");
            let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

            assert_eq!(
                stats.step, 1,
                "{algorithm:?} local-energy test must publish one accepted step"
            );
            assert!(stats.dt.is_finite(), "{algorithm:?} dt must be finite");
            assert!(stats.dt > 0.0, "{algorithm:?} dt must be positive");
            assert!(
                stats.e_ext.is_finite(),
                "{algorithm:?} Zeeman energy must be finite"
            );
            assert!(
                stats.e_ani.is_finite(),
                "{algorithm:?} anisotropy energy must be finite"
            );
            assert!(
                stats.e_ani.abs() > 0.0,
                "{algorithm:?} active anisotropy must contribute non-zero energy"
            );
            assert!(
                stats.e_ext < initial_stats.e_ext,
                "{algorithm:?} must reduce external-field energy: initial={} final={}",
                initial_stats.e_ext,
                stats.e_ext
            );
            assert!(
                stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
                "{algorithm:?} local-energy step must not increase total energy beyond tolerance: initial={} final={}",
                initial_stats.e_total,
                stats.e_total
            );
            for (node, m) in magnetization.iter().enumerate() {
                let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                assert_scalar_close(
                    &format!("{algorithm:?}.local_energy.m_norm[{node}]"),
                    norm,
                    1.0,
                    5e-12,
                    1e-12,
                );
            }
        }
    }

    #[test]
    fn native_fem_forced_hypre_relax_step_returns_controlled_result_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM forced-Hypre relaxation test: CPU MFEM stack unavailable"
            );
            return;
        }

        let _direct_solver_guard = EnvVarGuard::set(
            "FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER_SOLVER",
            "hypre",
        );
        let _tpi_solver_guard = EnvVarGuard::set("FULLMAG_FEM_TPI_LINEAR_SOLVER", "hypre");

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
            RelaxationAlgorithmIR::TangentPlaneImplicit,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(1),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM forced-Hypre relaxation create");
            match backend.relax_step(algorithm, plan.mesh.nodes.len()) {
                Ok(Some(stats)) => {
                    assert_eq!(
                        stats.step, 1,
                        "{algorithm:?} forced-Hypre must publish one accepted step when Hypre is available"
                    );
                    assert!(
                        stats.e_total.is_finite(),
                        "{algorithm:?} forced-Hypre total energy must be finite"
                    );
                }
                Ok(None) => panic!("{algorithm:?} forced-Hypre relaxation was interrupted"),
                Err(error) => {
                    assert!(
                        error.message.contains("OpenMPI singleton socket support"),
                        "{algorithm:?} forced-Hypre must return a controlled OpenMPI preflight error, got: {}",
                        error.message
                    );
                }
            }
        }
    }

    #[test]
    fn native_fem_cpu_relax_step_publishes_max_steps_completion_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM direct-minimizer completion test: CPU MFEM stack unavailable"
            );
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
            RelaxationAlgorithmIR::TangentPlaneImplicit,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(1),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM direct-minimizer completion create");
            let stats = backend
                .relax_step(algorithm, plan.mesh.nodes.len())
                .expect("native FEM direct-minimizer completion step")
                .expect("native FEM direct-minimizer completion step should not be interrupted");
            let completion = backend
                .stage_completion()
                .expect("native FEM direct-minimizer stage completion")
                .expect("native FEM direct minimizer must publish completion after max_steps");

            assert_eq!(
                stats.step, 1,
                "{algorithm:?} must publish one accepted step"
            );
            assert_eq!(
                completion.reason,
                Some(fullmag_ir::StageStopReason::MaxSteps),
                "{algorithm:?} completion reason"
            );
            assert_eq!(
                completion.metric_name.as_deref(),
                Some("steps"),
                "{algorithm:?} completion metric"
            );
            assert_eq!(
                completion.metric_value,
                Some(1.0),
                "{algorithm:?} completion metric value"
            );
            assert_eq!(
                completion.threshold,
                Some(1.0),
                "{algorithm:?} completion threshold"
            );
        }
    }

    #[test]
    fn native_fem_cpu_relax_step_reports_initial_torque_completion_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM direct-minimizer initial torque completion test: CPU MFEM stack unavailable"
            );
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
            RelaxationAlgorithmIR::TangentPlaneImplicit,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.external_field = Some([0.0, 0.0, 2.0e5]);
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: Some(1.0e30),
                    energy_tolerance_j: None,
                    max_steps: Some(5),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM direct-minimizer initial torque completion create");
            let stats = backend
                .relax_step(algorithm, plan.mesh.nodes.len())
                .expect("native FEM direct-minimizer initial torque completion step")
                .expect("native FEM direct-minimizer initial torque completion step should not be interrupted");
            let completion = backend
                .stage_completion()
                .expect("native FEM direct-minimizer initial torque stage completion")
                .expect("native FEM direct minimizer must publish initial torque completion");

            assert_eq!(
                stats.step, 0,
                "{algorithm:?} initial torque completion must not publish a fake accepted step"
            );
            assert_eq!(
                completion.reason,
                Some(fullmag_ir::StageStopReason::Torque),
                "{algorithm:?} completion reason"
            );
            assert_eq!(
                completion.metric_name.as_deref(),
                Some("max_torque_apm"),
                "{algorithm:?} torque metric"
            );
            assert!(
                completion.metric_value.unwrap_or(f64::INFINITY)
                    <= completion.threshold.unwrap_or(f64::NEG_INFINITY),
                "{algorithm:?} torque metric must satisfy threshold: {:?}",
                completion
            );
        }
    }

    #[test]
    fn native_fem_cpu_relax_step_reports_gradient_completion_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!(
                "skipping native FEM direct-minimizer gradient completion test: CPU MFEM stack unavailable"
            );
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
            RelaxationAlgorithmIR::TangentPlaneImplicit,
        ] {
            let mut plan = make_test_plan();
            plan.mfem_device_string = Some("cpu".to_string());
            plan.external_field = None;
            plan.relaxation = Some(RelaxationControlIR {
                algorithm,
                stop: RelaxStopIR {
                    torque_tolerance_apm: None,
                    energy_tolerance_j: None,
                    max_steps: Some(5),
                    max_relaxation_time_s: None,
                },
            });

            let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
                .expect("native FEM direct-minimizer gradient completion create");
            let stats = backend
                .relax_step(algorithm, plan.mesh.nodes.len())
                .expect("native FEM direct-minimizer gradient completion step")
                .expect("native FEM direct-minimizer gradient completion step should not be interrupted");
            let completion = backend
                .stage_completion()
                .expect("native FEM direct-minimizer gradient stage completion")
                .expect("native FEM direct minimizer must publish gradient completion");

            assert_eq!(
                stats.step, 0,
                "{algorithm:?} gradient completion must not publish a fake accepted step"
            );
            assert_eq!(
                completion.reason,
                Some(fullmag_ir::StageStopReason::Gradient),
                "{algorithm:?} completion reason"
            );
            assert_eq!(
                completion.metric_name.as_deref(),
                Some("tangent_gradient_norm_sq"),
                "{algorithm:?} gradient metric"
            );
            assert!(
                completion.metric_value.unwrap_or(f64::INFINITY)
                    <= completion.threshold.unwrap_or(f64::NEG_INFINITY),
                "{algorithm:?} gradient metric must satisfy threshold: {:?}",
                completion
            );
        }
    }

    #[test]
    fn native_fem_tpi_advances_with_local_anisotropy_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM TPI anisotropy test: CPU MFEM stack unavailable");
            return;
        }

        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cpu".to_string());
        plan.initial_magnetization = vec![[0.6, 0.0, 0.8]; plan.mesh.nodes.len()];
        plan.external_field = Some([0.0, 0.0, 0.0]);
        plan.material.uniaxial_anisotropy = Some(5.0e4);
        plan.material.uniaxial_anisotropy_k2 = Some(1.0e4);
        plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        plan.material.cubic_anisotropy_kc1 = Some(100.0);
        plan.material.cubic_anisotropy_kc2 = Some(10.0);
        plan.material.cubic_anisotropy_axis1 = Some([1.0, 0.0, 0.0]);
        plan.material.cubic_anisotropy_axis2 = Some([0.0, 1.0, 0.0]);
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });

        let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
            .expect("native FEM TPI anisotropy create");
        let initial_stats = backend
            .snapshot_step_stats(plan.mesh.nodes.len())
            .expect("initial native FEM TPI anisotropy stats");
        let stats = backend
            .relax_step(
                RelaxationAlgorithmIR::TangentPlaneImplicit,
                plan.mesh.nodes.len(),
            )
            .expect("native FEM TPI anisotropy step")
            .expect("native FEM TPI anisotropy step should not be interrupted");
        let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

        assert_eq!(
            stats.step, 1,
            "TPI anisotropy must publish one accepted step"
        );
        assert!(stats.dt.is_finite(), "TPI anisotropy dt must be finite");
        assert!(
            stats.e_ani.is_finite(),
            "TPI anisotropy energy must be finite"
        );
        assert!(
            stats.e_ani.abs() > 0.0,
            "active local anisotropy must contribute a non-zero energy"
        );
        assert!(
            stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
            "TPI anisotropy must not increase energy beyond tolerance: initial={} final={}",
            initial_stats.e_total,
            stats.e_total
        );
        for (node, m) in magnetization.iter().enumerate() {
            let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
            assert_scalar_close(
                &format!("TPI anisotropy.m_norm[{node}]"),
                norm,
                1.0,
                5e-12,
                1e-12,
            );
        }
    }

    #[test]
    fn native_fem_tpi_advances_with_zeeman_curvature_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM TPI Zeeman test: CPU MFEM stack unavailable");
            return;
        }

        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cpu".to_string());
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.external_field = Some([0.0, 0.0, 2.0e5]);
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });

        let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
            .expect("native FEM TPI Zeeman create");
        let initial_stats = backend
            .snapshot_step_stats(plan.mesh.nodes.len())
            .expect("initial native FEM TPI Zeeman stats");
        let stats = backend
            .relax_step(
                RelaxationAlgorithmIR::TangentPlaneImplicit,
                plan.mesh.nodes.len(),
            )
            .expect("native FEM TPI Zeeman step")
            .expect("native FEM TPI Zeeman step should not be interrupted");
        let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

        assert_eq!(stats.step, 1, "TPI Zeeman must publish one accepted step");
        assert!(stats.dt.is_finite(), "TPI Zeeman dt must be finite");
        assert!(stats.e_ext.is_finite(), "TPI Zeeman energy must be finite");
        assert!(
            stats.e_ext < initial_stats.e_ext,
            "TPI Zeeman must reduce external-field energy: initial={} final={}",
            initial_stats.e_ext,
            stats.e_ext
        );
        assert!(
            stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
            "TPI Zeeman must not increase total energy beyond tolerance: initial={} final={}",
            initial_stats.e_total,
            stats.e_total
        );
        for (node, m) in magnetization.iter().enumerate() {
            let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
            assert_scalar_close(
                &format!("TPI Zeeman.m_norm[{node}]"),
                norm,
                1.0,
                5e-12,
                1e-12,
            );
        }
    }

    #[test]
    fn native_fem_tpi_advances_with_dmi_operator_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM TPI DMI test: CPU MFEM stack unavailable");
            return;
        }

        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cpu".to_string());
        plan.external_field = Some([0.0, 0.0, 0.0]);
        plan.initial_magnetization = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5773502691896258, 0.5773502691896258, 0.5773502691896258],
        ];
        plan.interfacial_dmi = Some(1.0e-3);
        plan.dmi_interface_normal = Some([0.0, 0.0, 1.0]);
        plan.bulk_dmi = Some(2.0e-3);
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });

        let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
            .expect("native FEM TPI DMI create");
        let initial_stats = backend
            .snapshot_step_stats(plan.mesh.nodes.len())
            .expect("initial native FEM TPI DMI stats");
        let stats = backend
            .relax_step(
                RelaxationAlgorithmIR::TangentPlaneImplicit,
                plan.mesh.nodes.len(),
            )
            .expect("native FEM TPI DMI step")
            .expect("native FEM TPI DMI step should not be interrupted");
        let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

        assert_eq!(stats.step, 1, "TPI DMI must publish one accepted step");
        assert!(stats.dt.is_finite(), "TPI DMI dt must be finite");
        assert!(stats.e_dmi.is_finite(), "TPI DMI energy must be finite");
        assert!(
            stats.e_dmi.abs() > 0.0,
            "active DMI must contribute a non-zero energy"
        );
        assert!(
            stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
            "TPI DMI must not increase total energy beyond tolerance: initial={} final={}",
            initial_stats.e_total,
            stats.e_total
        );
        for (node, m) in magnetization.iter().enumerate() {
            let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
            assert_scalar_close(&format!("TPI DMI.m_norm[{node}]"), norm, 1.0, 5e-12, 1e-12);
        }
    }

    #[test]
    fn native_fem_tpi_advances_with_demag_operator_when_mfem_stack_is_available() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM TPI demag test: CPU MFEM stack unavailable");
            return;
        }

        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cpu".to_string());
        plan.external_field = Some([0.0, 0.0, 0.0]);
        plan.initial_magnetization = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5773502691896258, 0.5773502691896258, 0.5773502691896258],
        ];
        plan.enable_demag = true;
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler);
        plan.air_box_config = None;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh;
        plan.mesh
            .set_tri3_facets(vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]);
        plan.mesh.boundary_markers = vec![1, 1, 1, 1];
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::TangentPlaneImplicit,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });

        let mut backend = NativeFemBackend::create_with_initial_effective_field(&plan, true)
            .expect("native FEM TPI demag create");
        let initial_stats = backend
            .snapshot_step_stats(plan.mesh.nodes.len())
            .expect("initial native FEM TPI demag stats");
        let stats = backend
            .relax_step(
                RelaxationAlgorithmIR::TangentPlaneImplicit,
                plan.mesh.nodes.len(),
            )
            .expect("native FEM TPI demag step")
            .expect("native FEM TPI demag step should not be interrupted");
        let magnetization = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");

        assert_eq!(stats.step, 1, "TPI demag must publish one accepted step");
        assert!(stats.dt.is_finite(), "TPI demag dt must be finite");
        assert!(stats.e_demag.is_finite(), "TPI demag energy must be finite");
        assert!(
            stats.e_demag.abs() > 0.0,
            "active demag must contribute a non-zero energy"
        );
        assert!(
            stats.demag_solves > 0,
            "accepted TPI demag step must perform native demag solves"
        );
        assert!(
            stats.e_total <= initial_stats.e_total + initial_stats.e_total.abs() * 1e-8 + 1e-24,
            "TPI demag must not increase total energy beyond tolerance: initial={} final={}",
            initial_stats.e_total,
            stats.e_total
        );
        for (node, m) in magnetization.iter().enumerate() {
            let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
            assert_scalar_close(
                &format!("TPI demag.m_norm[{node}]"),
                norm,
                1.0,
                5e-12,
                1e-12,
            );
        }
    }

    #[test]
    fn native_fem_accepts_periodic_dmi_pairs_in_native_context() {
        let mut plan = make_test_plan();
        plan.interfacial_dmi = Some(1.0e-3);
        plan.mesh.periodic_boundary_pairs = vec![MeshPeriodicBoundaryPairIR {
            pair_id: "x_periodic".to_string(),
            source_marker: Some("x_min".to_string()),
            destination_marker: Some("x_max".to_string()),
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        plan.mesh.periodic_node_pairs = vec![MeshPeriodicNodePairIR {
            pair_id: "x_periodic".to_string(),
            node_a: 0,
            node_b: 1,
        }];

        if let Err(err) = NativeFemBackend::create(&plan) {
            if !is_gpu_available()
                && (err.message.contains("MFEM") || err.message.contains("scaffold"))
            {
                return;
            }
            panic!(
                "native FEM time-domain should accept periodic DMI pairs with class projection: {}",
                err.message
            );
        }
    }

    #[test]
    fn native_fem_cpu_dmi_step_exposes_fields_and_energy_when_mfem_stack_is_available() {
        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cpu".to_string());
        plan.initial_magnetization = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5773502691896258, 0.5773502691896258, 0.5773502691896258],
        ];
        plan.interfacial_dmi = Some(1.0e-3);
        plan.dmi_interface_normal = Some([0.0, 0.0, 1.0]);
        plan.bulk_dmi = Some(2.0e-3);

        let mut backend = match NativeFemBackend::create(&plan) {
            Ok(backend) => backend,
            Err(err) => {
                if err.message.contains("MFEM") || err.message.contains("scaffold") {
                    eprintln!("skipping native FEM CPU DMI runtime test: {}", err.message);
                    return;
                }
                panic!("native FEM CPU DMI create: {}", err.message);
            }
        };

        let stats = backend.step(1e-13).expect("native FEM CPU DMI step");
        assert!(stats.e_dmi.is_finite(), "DMI energy must be finite");
        assert!(
            stats.e_dmi.abs() > 0.0,
            "non-uniform magnetization with active DMI should report non-zero DMI energy"
        );

        let h_dmi = backend
            .copy_h_dmi(plan.mesh.nodes.len())
            .expect("copy interfacial DMI field");
        let h_bulk_dmi = backend
            .copy_h_dmi_bulk(plan.mesh.nodes.len())
            .expect("copy bulk DMI field");
        assert!(
            h_dmi
                .iter()
                .flatten()
                .any(|component| component.abs() > 0.0),
            "active interfacial DMI should expose a non-zero H_dmi field"
        );
        assert!(
            h_bulk_dmi
                .iter()
                .flatten()
                .any(|component| component.abs() > 0.0),
            "active bulk DMI should expose a non-zero H_dmi_bulk field"
        );
    }

    #[test]
    fn native_fem_gpu_dmi_step_exposes_fields_and_energy_when_cuda_is_available() {
        if !is_gpu_available() {
            eprintln!(
                "skipping native FEM GPU DMI runtime test: CUDA/MFEM GPU runtime unavailable"
            );
            return;
        }

        let mut plan = make_test_plan();
        plan.mfem_device_string = Some("cuda".to_string());
        plan.initial_magnetization = vec![
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.5773502691896258, 0.5773502691896258, 0.5773502691896258],
        ];
        plan.interfacial_dmi = Some(1.0e-3);
        plan.dmi_interface_normal = Some([0.0, 0.0, 1.0]);
        plan.bulk_dmi = Some(2.0e-3);

        let mut backend = NativeFemBackend::create(&plan).expect("native FEM GPU DMI create");
        let stats = backend.step(1e-13).expect("native FEM GPU DMI step");
        assert!(stats.e_dmi.is_finite(), "GPU DMI energy must be finite");
        assert!(
            stats.e_dmi.abs() > 0.0,
            "non-uniform magnetization with active GPU DMI should report non-zero DMI energy"
        );

        let h_dmi = backend
            .copy_h_dmi(plan.mesh.nodes.len())
            .expect("copy GPU interfacial DMI field");
        let h_bulk_dmi = backend
            .copy_h_dmi_bulk(plan.mesh.nodes.len())
            .expect("copy GPU bulk DMI field");
        assert!(
            h_dmi
                .iter()
                .flatten()
                .any(|component| component.abs() > 0.0),
            "active GPU interfacial DMI should expose a non-zero H_dmi field"
        );
        assert!(
            h_bulk_dmi
                .iter()
                .flatten()
                .any(|component| component.abs() > 0.0),
            "active GPU bulk DMI should expose a non-zero H_dmi_bulk field"
        );
    }

    #[test]
    fn native_fem_rejects_periodic_incompatible_per_node_material_class() {
        let mut plan = make_test_plan();
        plan.mesh.periodic_boundary_pairs = vec![MeshPeriodicBoundaryPairIR {
            pair_id: "x_periodic".to_string(),
            source_marker: Some("x_min".to_string()),
            destination_marker: Some("x_max".to_string()),
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        plan.mesh.periodic_node_pairs = vec![MeshPeriodicNodePairIR {
            pair_id: "x_periodic".to_string(),
            node_a: 0,
            node_b: 1,
        }];
        plan.material.ms_field = Some(vec![800e3, 700e3, 800e3, 800e3]);

        let err = match NativeFemBackend::create(&plan) {
            Ok(_) => panic!("native FEM must reject incompatible periodic material classes"),
            Err(err) => err,
        };
        assert!(
            err.message.contains("Ms_field") && err.message.contains("periodic node class"),
            "unexpected material-class rejection message: {}",
            err.message
        );
    }

    #[test]
    fn native_fem_accepts_fredkin_koehler_demag_at_runner_boundary() {
        let mut plan = make_test_plan();
        plan.enable_exchange = false;
        plan.enable_demag = true;
        plan.mfem_device_string = Some("cpu".to_string());
        plan.demag_realization = Some(fullmag_ir::ResolvedFemDemagIR::FredkinKoehler);
        plan.air_box_config = None;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh;
        plan.mesh
            .set_tri3_facets(vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]);
        plan.mesh.boundary_markers = vec![1, 1, 1, 1];

        if let Err(err) = NativeFemBackend::create_with_initial_effective_field(&plan, false) {
            assert!(
                !err.message.contains("not yet implemented")
                    && !err.message.contains("air-box demag requires"),
                "runner must route Fredkin-Koehler demag to the native FEM/BEM backend, got: {}",
                err.message
            );
            if !is_gpu_available()
                && (err.message.contains("MFEM") || err.message.contains("scaffold"))
            {
                return;
            }
            panic!(
                "unexpected native FEM Fredkin-Koehler create error: {}",
                err.message
            );
        }
    }

    #[test]
    fn gpu_state_info_maps_residency_and_allocation_from_ffi() {
        let info = NativeFemGpuStateInfo::from_ffi(ffi::fullmag_fem_gpu_state_info {
            allocated: 1,
            node_count: 4,
            dof_len: 12,
            stage_count: 2,
            device_bytes: 8192,
            reduction_workspace_bytes: 64,
            source_of_truth:
                ffi::fullmag_fem_data_residency::FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH,
        });

        assert!(info.allocated);
        assert_eq!(info.node_count, 4);
        assert_eq!(info.dof_len, 12);
        assert_eq!(info.stage_count, 2);
        assert_eq!(info.device_bytes, 8192);
        assert_eq!(info.reduction_workspace_bytes, 64);
        assert_eq!(info.source_of_truth.as_str(), "device_source_of_truth");
    }

    #[test]
    fn gpu_rk_plan_info_maps_exchange_only_gate_from_ffi() {
        let mut reason = [0; 256];
        let raw = b"requires CUDA\0";
        for (dst, src) in reason.iter_mut().zip(raw.iter().copied()) {
            *dst = src as std::os::raw::c_char;
        }
        let mut exchange_operator_mode = [0; 64];
        let raw_mode = b"unsupported\0";
        for (dst, src) in exchange_operator_mode
            .iter_mut()
            .zip(raw_mode.iter().copied())
        {
            *dst = src as std::os::raw::c_char;
        }
        let mut demag_operator_mode = [0; 64];
        let raw_demag = b"device_hypre_poisson\0";
        for (dst, src) in demag_operator_mode
            .iter_mut()
            .zip(raw_demag.iter().copied())
        {
            *dst = src as std::os::raw::c_char;
        }
        let mut hypre_execution_policy = [0; 32];
        let raw_policy = b"device\0";
        for (dst, src) in hypre_execution_policy
            .iter_mut()
            .zip(raw_policy.iter().copied())
        {
            *dst = src as std::os::raw::c_char;
        }
        let mut demag_residency = [0; 32];
        let raw_residency = b"device\0";
        for (dst, src) in demag_residency
            .iter_mut()
            .zip(raw_residency.iter().copied())
        {
            *dst = src as std::os::raw::c_char;
        }

        let info = NativeFemGpuRkPlanInfo::from_ffi(ffi::fullmag_fem_gpu_rk_plan_info {
            exchange_only_enabled: 1,
            stage_count: 4,
            uses_cuda_kernels: 1,
            allows_exchange_host_sync: 1,
            stage_exchange_device_resident: 0,
            uses_gpu_poisson: 1,
            exchange_operator_mode,
            demag_operator_mode,
            hypre_execution_policy,
            demag_residency,
            reason,
        });

        assert!(info.exchange_only_enabled);
        assert_eq!(info.stage_count, 4);
        assert!(info.uses_cuda_kernels);
        assert!(info.allows_exchange_host_sync);
        assert!(!info.stage_exchange_device_resident);
        assert!(info.uses_gpu_poisson);
        assert_eq!(info.exchange_operator_mode, "unsupported");
        assert_eq!(info.demag_operator_mode, "device_hypre_poisson");
        assert_eq!(info.hypre_execution_policy, "device");
        assert_eq!(info.demag_residency, "device");
        assert_eq!(info.reason, "requires CUDA");
    }

    fn make_exchange_only_plan() -> FemPlanIR {
        FemPlanIR {
            gpu_bb_preconditioner: None,
            frozen_spins: None,
            mesh_name: "two_tets".to_string(),
            mesh_source: Some("meshes/two_tets.msh".to_string()),
            mesh: MeshIR {
                mesh_name: "two_tets".to_string(),
                nodes: vec![
                    [0.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0],
                    [0.0, 0.0, 1.0],
                    [1.0, 1.0, 0.0],
                ],
                cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 4, 2, 3]]),
                element_markers: vec![1, 1],
                facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
                    [0, 1, 2],
                    [0, 1, 3],
                    [0, 2, 3],
                    [1, 4, 2],
                    [1, 4, 3],
                    [4, 2, 3],
                ]),
                boundary_markers: vec![1; 6],
                periodic_boundary_pairs: Vec::new(),
                periodic_node_pairs: Vec::new(),
                quadratic_geometry: None,
                per_domain_quality: std::collections::HashMap::new(),
            },
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            mesh_build_report: None,
            domain_mesh_mode: fullmag_ir::FemDomainMeshModeIR::MergedMagneticMesh,
            domain_frame: None,
            fe_order: 1,
            hmax: 1.0,
            initial_magnetization: vec![
                [1.0, 0.0, 0.0],
                [0.9992009587217894, 0.03996803834887158, 0.0],
                [0.996815278536125, 0.07974522228289, 0.0],
                [0.992876838486922, 0.11914522061843064, 0.0],
                [0.9874406319167053, 0.15799050110667284, 0.0],
            ],
            material: MaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.1,
                uniaxial_anisotropy: None,
                anisotropy_axis: None,
                uniaxial_anisotropy_k2: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            anisotropy_axis_field: None,
            ms_element_field: None,
            a_element_field: None,
            region_materials: Vec::new(),
            enable_exchange: true,
            enable_demag: false,
            external_field: Some([1.5e3, -2.0e3, 7.5e2]),
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            field_drives: Vec::new(),
            field_drive_geometry_masks: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            current_modules: vec![],
            charge_transport_plans: vec![],
            spin_transport_plans: vec![],
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(2.5e-13),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            demag_realization: None,
            air_box_config: None,
            interfacial_dmi: None,
            rotated_interfacial_dmi: None,
            dmi_interface_normal: None,
            dmi_normal_field: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            temperature: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            spin_torque_contract: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            magnetoelastic: None,
            mechanics: None,
            demag_solver_policy: None,
            thermal_seed_config: None,
            oersted_realization: None,
            gpu_device_index: None,
            mfem_device_string: None,
            use_consistent_mass: None,
            mtj_interfaces: None,
            voronoi_realizations: Vec::new(),
            exchange_normal_field: None,
            allow_zero_ms: false,
            llb: None,
        }
    }

    fn assert_scalar_close(label: &str, actual: f64, expected: f64, rel_tol: f64, abs_tol: f64) {
        let diff = (actual - expected).abs();
        let scale = expected.abs().max(actual.abs()).max(1.0);
        assert!(
            diff <= abs_tol.max(rel_tol * scale),
            "{} mismatch: actual={} expected={} diff={}",
            label,
            actual,
            expected,
            diff
        );
    }

    fn assert_vector_field_close(
        label: &str,
        actual: &[[f64; 3]],
        expected: &[[f64; 3]],
        rel_tol: f64,
        abs_tol: f64,
    ) {
        assert_eq!(actual.len(), expected.len(), "{} length mismatch", label);
        for (index, (a, e)) in actual.iter().zip(expected.iter()).enumerate() {
            for component in 0..3 {
                assert_scalar_close(
                    &format!("{}[{}][{}]", label, index, component),
                    a[component],
                    e[component],
                    rel_tol,
                    abs_tol,
                );
            }
        }
    }

    fn vector_field_error_norms(actual: &[[f64; 3]], expected: &[[f64; 3]]) -> (f64, f64) {
        assert_eq!(actual.len(), expected.len(), "field length mismatch");
        let mut sum_sq = 0.0;
        let mut linf = 0.0;
        for (a, e) in actual.iter().zip(expected.iter()) {
            for component in 0..3 {
                let diff = (a[component] - e[component]).abs();
                sum_sq += diff * diff;
                if diff > linf {
                    linf = diff;
                }
            }
        }
        (sum_sq.sqrt(), linf)
    }

    fn assert_vector_field_parity(
        label: &str,
        cpu: &[[f64; 3]],
        gpu: &[[f64; 3]],
        rel_tol: f64,
        abs_tol: f64,
    ) {
        let (l2, linf) = vector_field_error_norms(gpu, cpu);
        assert_vector_field_close(label, gpu, cpu, rel_tol, abs_tol);
        eprintln!("{label} CPU/GPU parity: L2={l2:.6e} Linf={linf:.6e}");
    }

    fn native_cpu_gpu_parity_available(require_full_demag: bool) -> bool {
        let availability = native_availability();
        let available = availability.native_fem_cpu_available
            && availability.native_fem_gpu_available
            && (!require_full_demag || availability.native_fem_gpu_full_demag_available);
        if !available {
            eprintln!(
                "skipping native FEM CPU/GPU parity test: cpu={} gpu={} full_demag={} mfem_stack={} cuda_runtime={}",
                availability.native_fem_cpu_available,
                availability.native_fem_gpu_available,
                availability.native_fem_gpu_full_demag_available,
                availability.built_with_mfem_stack,
                availability.built_with_cuda_runtime
            );
        }
        available
    }

    fn native_plan_for_device(plan: &FemPlanIR, device: &str) -> FemPlanIR {
        let mut copy = plan.clone();
        copy.mfem_device_string = Some(device.to_string());
        copy
    }

    struct NativeParityStep {
        m: Vec<[f64; 3]>,
        h_ex: Vec<[f64; 3]>,
        h_demag: Vec<[f64; 3]>,
        h_eff: Vec<[f64; 3]>,
        stats: StepStats,
        device_name: String,
    }

    fn run_native_parity_step(plan: &FemPlanIR) -> NativeParityStep {
        let mut backend = NativeFemBackend::create(plan).expect("native fem parity create");
        let stats = backend
            .step(
                crate::resolve_timestep_policy(
                    plan.integrator,
                    plan.fixed_timestep,
                    plan.adaptive_timestep.as_ref(),
                    if native_fem_plan_requests_gpu_mfem_device(plan) {
                        crate::types::TimestepExecutionLane::fem_gpu(plan.precision)
                    } else {
                        crate::types::TimestepExecutionLane::fem_cpu(plan.precision)
                    },
                )
                .expect("parity plan timestep")
                .initial_dt(),
            )
            .expect("native fem parity step");
        let node_count = plan.mesh.nodes.len();
        let device_name = backend.device_info().expect("device info").name;
        NativeParityStep {
            m: backend.copy_m(node_count).expect("copy m"),
            h_ex: backend.copy_h_ex(node_count).expect("copy H_ex"),
            h_demag: backend.copy_h_demag(node_count).expect("copy H_demag"),
            h_eff: backend.copy_h_eff(node_count).expect("copy H_eff"),
            stats,
            device_name,
        }
    }

    struct NativeParityRelaxStep {
        initial_stats: StepStats,
        m: Vec<[f64; 3]>,
        h_eff: Vec<[f64; 3]>,
        stats: StepStats,
        completion: fullmag_ir::StageCompletionIR,
        device_name: String,
    }

    fn run_native_parity_relax_step(
        plan: &FemPlanIR,
        algorithm: RelaxationAlgorithmIR,
    ) -> NativeParityRelaxStep {
        let mut backend = NativeFemBackend::create_with_initial_effective_field(plan, true)
            .expect("native fem relaxation parity create");
        let node_count = plan.mesh.nodes.len();
        let initial_stats = backend
            .snapshot_step_stats(node_count)
            .expect("native fem relaxation parity initial stats");
        let stats = backend
            .relax_step(algorithm, node_count)
            .expect("native fem relaxation parity step")
            .expect("native fem relaxation parity step should not be interrupted");
        let completion = backend
            .stage_completion()
            .expect("native fem relaxation parity stage completion")
            .expect("native fem relaxation parity must publish stage completion");
        let device_name = backend.device_info().expect("device info").name;
        NativeParityRelaxStep {
            initial_stats,
            m: backend.copy_m(node_count).expect("copy m"),
            h_eff: backend.copy_h_eff(node_count).expect("copy H_eff"),
            stats,
            completion,
            device_name,
        }
    }

    fn assert_same_parity_mesh(cpu_plan: &FemPlanIR, gpu_plan: &FemPlanIR) {
        assert_eq!(cpu_plan.mesh.mesh_name, gpu_plan.mesh.mesh_name);
        assert_eq!(cpu_plan.mesh.nodes, gpu_plan.mesh.nodes);
        assert_eq!(cpu_plan.mesh.cells, gpu_plan.mesh.cells);
        assert_eq!(cpu_plan.precision, ExecutionPrecision::Double);
        assert_eq!(gpu_plan.precision, ExecutionPrecision::Double);
    }

    fn with_poisson_demag(mut plan: FemPlanIR) -> FemPlanIR {
        plan.enable_demag = true;
        plan.domain_mesh_mode = fullmag_ir::FemDomainMeshModeIR::SharedDomainMeshWithAir;
        plan.demag_realization = Some(ResolvedFemDemagIR::PoissonRobin);
        plan.air_box_config = Some(AirBoxConfigIR {
            factor: 1.5,
            grading: 1.0,
            boundary_marker: 1,
            bc_kind: Some("robin".to_string()),
            robin_beta_mode: Some("legacy".to_string()),
            robin_beta_factor: None,
            shape: Some("bbox".to_string()),
            factor_source: Some("parity_fixture".to_string()),
            boundary_marker_source: Some("parity_fixture".to_string()),
        });
        plan
    }

    #[test]
    fn persistent_session_distinguishes_demag_factor_precision_and_tolerance() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        let key = |p: &FemPlanIR| NativeFemSessionKey::from_plan(
            crate::dispatch::FemEngine::NativeGpu, fullmag_ir::ExecutionMode::Strict, p, false,
        ).unwrap();
        plan.demag_solver_policy = Some(FemLinearSolverPolicy {
            gpu_strategy: "cudss".to_string(),
            ..Default::default()
        });
        let double = key(&plan);
        let policy = plan.demag_solver_policy.as_mut().unwrap();
        policy.gpu_strategy = "cudss_fp32".to_string();
        assert_eq!(
            plan::native_fem_gpu_demag_solver_strategy(policy).unwrap(),
            ffi::FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32
        );
        let mixed = key(&plan);
        assert_ne!(mixed, double);
        plan.demag_solver_policy.as_mut().unwrap().rtol = 1e-12;
        assert_ne!(key(&plan), mixed);
    }

    #[test]
    fn gpu_backend_refuses_demag_interval_and_sessions_never_reuse_another_one() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cuda".to_string());
        let key = |p: &FemPlanIR| NativeFemSessionKey::from_plan(
            crate::dispatch::FemEngine::NativeGpu, fullmag_ir::ExecutionMode::Strict, p, false,
        ).unwrap();
        let without_interval = key(&plan);
        plan.field_refresh = Some(fullmag_ir::FieldRefreshPolicyIR {
            demag_interval_s: Some(5.0e-12),
        });
        assert_ne!(key(&plan), without_interval);
        let error = NativeFemBackend::create(&plan).err().expect("the GPU must refuse the interval");
        assert_eq!(error.message, fullmag_ir::FieldRefreshPolicyIR::FEM_GPU_INTERVAL_ERROR);

        // `auto` on the GPU has no device string. The session refuses before it creates a backend.
        plan.mfem_device_string = None;
        let mut session = PersistentNativeFemSession::new();
        let context = crate::types::FemStageExecutionContext::from_fem_plan(&plan);
        let error = session
            .execute_relax_with_context(
                crate::fem::engine::FemEngineKind::NativeGpu, &plan, &context, 1.0e-15, None,
                fullmag_ir::ExecutionMode::Strict,
            )
            .err()
            .expect("the GPU session must refuse the interval");
        assert_eq!(error.message, fullmag_ir::FieldRefreshPolicyIR::FEM_GPU_INTERVAL_ERROR);
        assert!(session.backend.is_none());

        // Without a demagnetizing field the interval has no effect.
        plan.enable_demag = false;
        assert!(refuse_gpu_demag_interval(true, &plan).is_ok());
    }

    #[test]
    fn second_stage_with_demag_interval_stops_on_gpu_and_applies_on_cpu() {
        use crate::fem::engine::FemEngineKind;

        for (engine, device, available) in [
            (FemEngineKind::CpuNative, "cpu", is_cpu_available()),
            (FemEngineKind::NativeGpu, "cuda", is_gpu_available()),
        ] {
            if !available {
                continue;
            }
            let mut plan = with_poisson_demag(make_exchange_only_plan());
            plan.relaxation = None;
            plan.mfem_device_string = Some(device.into());
            plan.external_field = Some([0.0, 0.0, 1.0e5]);
            plan.fixed_timestep = Some(1.0e-15);
            plan.integrator = Some(IntegratorChoice::Heun);
            plan.adaptive_timestep = None;
            let mut session = PersistentNativeFemSession::new();
            // Four steps. Returns the number of demagnetization solves.
            let run_stage = |session: &mut PersistentNativeFemSession, plan: &FemPlanIR| {
                let context = crate::types::FemStageExecutionContext::from_fem_plan(plan);
                session.execute_relax_with_context(
                    engine, plan, &context, 4.0e-15, None, fullmag_ir::ExecutionMode::Strict,
                )
                .map(|run| run.result.steps.iter().map(|step| step.demag_solves).sum::<u32>())
                .map_err(|error| error.message)
            };
            let every_stage = run_stage(&mut session, &plan)
                .unwrap_or_else(|error| panic!("{device}: stage without an interval: {error}"));
            assert!(every_stage >= 4, "{device}: {every_stage} solves without an interval");
            plan.field_refresh = Some(fullmag_ir::FieldRefreshPolicyIR {
                demag_interval_s: Some(5.0e-12),
            });
            let second_stage = run_stage(&mut session, &plan);
            if device == "cuda" {
                assert_eq!(
                    second_stage,
                    Err(fullmag_ir::FieldRefreshPolicyIR::FEM_GPU_INTERVAL_ERROR.to_string())
                );
                // The refusal keeps the first backend, so the next valid stage reuses it.
                assert!(session.backend.is_some());
                plan.field_refresh = None;
                assert!(run_stage(&mut session, &plan).is_ok());
                assert_eq!((session.stats().create_count, session.stats().reuse_count), (1, 1));
            } else {
                let gated = second_stage.expect("the CPU supports the interval");
                assert!(gated < every_stage, "{gated} solves with, {every_stage} without the interval");
                assert_eq!(session.stats().create_count, 2, "the CPU must apply the new interval");
            }
        }
    }

    #[test]
    fn mixed_poisson_rejects_cpu_before_native_setup() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cpu".to_string());
        plan.demag_solver_policy = Some(FemLinearSolverPolicy {
            gpu_strategy: "cudss_fp32".to_string(),
            ..Default::default()
        });
        match NativeFemBackend::create(&plan) {
            Ok(_) => panic!("CPU must reject cudss_fp32"),
            Err(err) => assert!(err.message.contains("cudss_fp32"), "{err:?}"),
        }
    }

    #[test]
    fn unresolved_gpu_demag_policy_uses_public_amg_default_for_non_pgbb() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cuda".to_string());

        let policy = resolved_native_fem_demag_solver_policy(&plan);

        assert_eq!(policy.solver, "CG");
        assert_eq!(policy.preconditioner, "AMG");
        assert_eq!(policy.rtol, 1e-8);
        assert_eq!(policy.max_iterations, 500);
    }

    #[test]
    fn unresolved_gpu_demag_policy_prefers_amg_preconditioner_for_pgbb() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cuda".to_string());
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(2),
                max_relaxation_time_s: None,
            },
        });

        let policy = resolved_native_fem_demag_solver_policy(&plan);

        assert_eq!(policy.solver, "CG");
        assert_eq!(policy.preconditioner, "AMG");
        assert_eq!(policy.rtol, 1e-8);
        assert_eq!(policy.max_iterations, 500);
    }

    #[test]
    fn unresolved_cpu_demag_policy_keeps_public_default_preconditioner() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cpu".to_string());

        let policy = resolved_native_fem_demag_solver_policy(&plan);

        assert_eq!(policy.preconditioner, "AMG");
    }

    #[test]
    fn explicit_gpu_demag_policy_is_not_rewritten() {
        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.mfem_device_string = Some("cuda".to_string());
        plan.demag_solver_policy = Some(FemLinearSolverPolicy {
            solver: "GMRES".to_string(),
            preconditioner: "AMG".to_string(),
            rtol: 1e-6,
            max_iterations: 77,
            ..Default::default()
        });

        let policy = resolved_native_fem_demag_solver_policy(&plan);

        assert_eq!(policy.solver, "GMRES");
        assert_eq!(policy.preconditioner, "AMG");
        assert_eq!(policy.rtol, 1e-6);
        assert_eq!(policy.max_iterations, 77);
    }

    fn with_adaptive_dt(mut plan: FemPlanIR) -> FemPlanIR {
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1e-8,
            rtol: 1e-5,
            dt_initial: Some(2.5e-13),
            dt_min: 1e-16,
            dt_max: Some(1e-12),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.5,
            max_spin_rotation: None,
            norm_tolerance: None,
        });
        plan
    }

    fn cpu_reference_single_step(
        plan: &FemPlanIR,
    ) -> (
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        fullmag_engine::StepReport,
    ) {
        let topology = MeshTopology::from_ir(&plan.mesh).expect("topology");
        let stt_contract = plan.spin_torque_contract.as_ref();
        let material = MaterialParameters::new(
            plan.material.saturation_magnetisation,
            plan.material.exchange_stiffness,
            plan.material.damping,
        )
        .expect("material");
        let dynamics =
            LlgConfig::new(plan.gyromagnetic_ratio, TimeIntegrator::Heun).expect("dynamics");
        let problem = FemLlgProblem::with_terms(
            topology,
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                demag: plan.enable_demag,
                external_field: plan.external_field,
                per_node_field: plan.oersted_field_xyz.as_ref().map(|field_xyz| {
                    field_xyz
                        .chunks_exact(3)
                        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                        .collect()
                }),
                magnetoelastic: None,
                uniaxial_anisotropy: None,
                cubic_anisotropy: None,
                interfacial_dmi: None,
                rotated_interfacial_dmi: None,
                bulk_dmi: None,
                zhang_li_stt: if has_zhang_li_stt(plan) {
                    Some(fullmag_engine::ZhangLiSttConfig {
                        formula: match stt_contract
                            .map(|contract| contract.formula_version.as_str())
                        {
                            Some("zhang_li.fullmag.v1") => {
                                fullmag_engine::ZhangLiFormula::FullmagV1
                            }
                            Some("zhang_li.fullmag.v2") => {
                                fullmag_engine::ZhangLiFormula::FullmagV2
                            }
                            _ => fullmag_engine::ZhangLiFormula::LegacyFullmagV0,
                        },
                        current_density: plan.current_density.expect("current density"),
                        spin_polarization: plan.stt_degree.expect("stt degree"),
                        non_adiabaticity: plan.stt_beta.unwrap_or(0.0),
                    })
                } else {
                    None
                },
                slonczewski_stt: if has_slonczewski_stt(plan) {
                    let (current_density_magnitude, current_sign) =
                        if stt_contract.is_some_and(|contract| {
                            contract.formula_version == "slonczewski.fullmag.v2"
                        }) {
                            let contract = stt_contract.expect("canonical Slonczewski contract");
                            let normal = contract
                                .stack_normal
                                .expect("canonical Slonczewski stack normal");
                            let normal_norm = (normal[0] * normal[0]
                                + normal[1] * normal[1]
                                + normal[2] * normal[2])
                                .sqrt();
                            let current = plan.current_density.expect("current density");
                            let signed_normal_current = (current[0] * normal[0]
                                + current[1] * normal[1]
                                + current[2] * normal[2])
                                / normal_norm;
                            (
                                signed_normal_current.abs(),
                                if signed_normal_current.is_sign_negative() {
                                    -1.0
                                } else {
                                    1.0
                                },
                            )
                        } else {
                            let current = plan.current_density.expect("current density");
                            (
                                (current[0] * current[0]
                                    + current[1] * current[1]
                                    + current[2] * current[2])
                                    .sqrt(),
                                match plan.stt_fixed_layer_position.as_deref().unwrap_or("top") {
                                    "bottom" => -1.0,
                                    _ => 1.0,
                                },
                            )
                        };
                    Some(fullmag_engine::SlonczewskiSttConfig {
                        active_mask: stt_contract
                            .and_then(|contract| contract.active_node_mask.clone()),
                        formula: match stt_contract
                            .map(|contract| contract.formula_version.as_str())
                        {
                            Some("slonczewski.fullmag.v2") => {
                                fullmag_engine::SlonczewskiFormula::FullmagV2
                            }
                            _ => fullmag_engine::SlonczewskiFormula::LegacyFullmagV0,
                        },
                        current_density_magnitude,
                        spin_polarization_axis: plan
                            .stt_spin_polarization
                            .expect("stt spin polarization"),
                        lambda: plan.stt_lambda.expect("stt lambda"),
                        epsilon_prime: plan.stt_epsilon_prime.unwrap_or(0.0),
                        degree: plan.stt_degree.expect("stt degree"),
                        thickness: plan
                            .stt_thickness
                            .unwrap_or_else(|| effective_magnetic_thickness(&plan.mesh)),
                        current_sign,
                    })
                } else {
                    None
                },
                sot: plan
                    .spin_torque_contract
                    .as_ref()
                    .filter(|contract| contract.formula_version == "prescribed_sot.fullmag.v1")
                    .map(|contract| fullmag_engine::SotConfig {
                        formula: fullmag_engine::SotFormula::FullmagV1,
                        current_density: contract
                            .sot_current_density
                            .expect("prescribed SOT current density"),
                        xi_dl: contract.sot_xi_dl.expect("prescribed SOT xi_dl"),
                        xi_fl: contract.sot_xi_fl.expect("prescribed SOT xi_fl"),
                        sigma: contract.sot_sigma.expect("prescribed SOT sigma"),
                        thickness: contract.sot_thickness.expect("prescribed SOT thickness"),
                        active_mask: contract.active_node_mask.clone(),
                        envelope: contract.sot_envelope.clone(),
                    }),
                oersted_cylinder: None,
            },
        );
        let mut state =
            FemLlgState::new(&problem.topology, plan.initial_magnetization.clone()).expect("state");
        let report = problem
            .step(&mut state, plan.fixed_timestep.expect("fixed dt"))
            .expect("cpu fem step");
        let observables = problem.observe(&state).expect("observe");
        (
            state.magnetization().to_vec(),
            observables.exchange_field,
            observables.effective_field,
            report,
        )
    }

    fn canonical_slonczewski_rhs_reference(plan: &FemPlanIR, m: [f64; 3]) -> [f64; 3] {
        let contract = plan
            .spin_torque_contract
            .as_ref()
            .expect("canonical Slonczewski contract");
        assert_eq!(
            contract.formula_version, "slonczewski.fullmag.v2",
            "SI oracle requires the canonical Slonczewski v2 formula"
        );
        let normal = contract.stack_normal.expect("canonical stack normal");
        let normal_norm =
            (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
        let current = plan.current_density.expect("current density");
        let signed_current =
            (current[0] * normal[0] + current[1] * normal[1] + current[2] * normal[2])
                / normal_norm;
        let p = plan.stt_spin_polarization.expect("spin polarization");
        let p_norm = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        let p = [p[0] / p_norm, p[1] / p_norm, p[2] / p_norm];
        let alpha = plan.material.damping;
        let lambda = plan.stt_lambda.expect("Slonczewski lambda");
        let lambda_sq = lambda * lambda;
        let degree = plan.stt_degree.expect("Slonczewski degree");
        let epsilon_prime = plan.stt_epsilon_prime.unwrap_or(0.0);
        let thickness = plan.stt_thickness.expect("free-layer thickness");
        let prefactor = signed_current * 1.054571817e-34 * plan.gyromagnetic_ratio
            / (1.602176634e-19
                * 1.2566370614359173e-6
                * plan.material.saturation_magnetisation
                * thickness);
        let dot_mp = m[0] * p[0] + m[1] * p[1] + m[2] * p[2];
        let g = (degree * lambda_sq) / ((lambda_sq + 1.0) + (lambda_sq - 1.0) * dot_mp);
        let inv_gilbert = 1.0 / (1.0 + alpha * alpha);
        let damping_like = prefactor * (g + alpha * epsilon_prime) * inv_gilbert;
        let field_like = prefactor * (epsilon_prime - alpha * g) * inv_gilbert;
        let m_cross_p = [
            m[1] * p[2] - m[2] * p[1],
            m[2] * p[0] - m[0] * p[2],
            m[0] * p[1] - m[1] * p[0],
        ];
        let m_cross_m_cross_p = [
            m[1] * m_cross_p[2] - m[2] * m_cross_p[1],
            m[2] * m_cross_p[0] - m[0] * m_cross_p[2],
            m[0] * m_cross_p[1] - m[1] * m_cross_p[0],
        ];
        [
            damping_like * m_cross_m_cross_p[0] + field_like * m_cross_p[0],
            damping_like * m_cross_m_cross_p[1] + field_like * m_cross_p[1],
            damping_like * m_cross_m_cross_p[2] + field_like * m_cross_p[2],
        ]
    }

    fn canonical_prescribed_sot_rhs_reference_at_time(
        plan: &FemPlanIR,
        m: [f64; 3],
        time_s: f64,
    ) -> [f64; 3] {
        let contract = plan
            .spin_torque_contract
            .as_ref()
            .expect("prescribed SOT contract");
        assert_eq!(
            contract.formula_version, "prescribed_sot.fullmag.v1",
            "SI oracle requires prescribed_sot.fullmag.v1"
        );
        let current_density = contract
            .sot_current_density
            .expect("prescribed SOT current density");
        let xi_dl = contract.sot_xi_dl.expect("prescribed SOT xi_dl");
        let xi_fl = contract.sot_xi_fl.expect("prescribed SOT xi_fl");
        let sigma_raw = contract.sot_sigma.expect("prescribed SOT sigma");
        let sigma_norm = (sigma_raw[0] * sigma_raw[0]
            + sigma_raw[1] * sigma_raw[1]
            + sigma_raw[2] * sigma_raw[2])
            .sqrt();
        let sigma = [
            sigma_raw[0] / sigma_norm,
            sigma_raw[1] / sigma_norm,
            sigma_raw[2] / sigma_norm,
        ];
        let envelope = contract
            .sot_envelope
            .as_ref()
            .map(|envelope| match envelope {
                fullmag_ir::TimeEnvelopeIR::Constant { value } => *value,
                fullmag_ir::TimeEnvelopeIR::Sinusoidal {
                    amplitude,
                    frequency_hz,
                    phase_rad,
                    offset,
                } => {
                    offset
                        + amplitude
                            * (2.0 * std::f64::consts::PI * frequency_hz * time_s + phase_rad).sin()
                }
                fullmag_ir::TimeEnvelopeIR::Pulse {
                    amplitude,
                    t_on_s,
                    t_off_s,
                } => {
                    if time_s >= *t_on_s && time_s < *t_off_s {
                        *amplitude
                    } else {
                        0.0
                    }
                }
                fullmag_ir::TimeEnvelopeIR::PiecewiseLinear { points } => {
                    if points.is_empty() {
                        0.0
                    } else if time_s <= points[0].time_s {
                        points[0].value
                    } else if time_s >= points[points.len() - 1].time_s {
                        points[points.len() - 1].value
                    } else {
                        let upper = points
                            .iter()
                            .position(|point| point.time_s > time_s)
                            .expect("piecewise envelope upper point");
                        let lower = upper - 1;
                        let u = (time_s - points[lower].time_s)
                            / (points[upper].time_s - points[lower].time_s);
                        points[lower].value + u * (points[upper].value - points[lower].value)
                    }
                }
                fullmag_ir::TimeEnvelopeIR::Sinc {
                    amplitude,
                    center_s,
                    bandwidth_hz,
                    offset,
                } => {
                    let x = bandwidth_hz * (time_s - center_s);
                    let sinc = if x.abs() <= 1.0e-12 {
                        1.0
                    } else {
                        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
                    };
                    offset + amplitude * sinc
                }
                fullmag_ir::TimeEnvelopeIR::Tabulated { .. } => {
                    panic!("tabulated prescribed SOT envelope is outside the SI oracle")
                }
            })
            .unwrap_or(1.0);
        let thickness = contract.sot_thickness.expect("prescribed SOT thickness");
        let gamma_e = plan.gyromagnetic_ratio / 1.2566370614359173e-6;
        let omega_base = gamma_e * 1.054571817e-34 * current_density * envelope
            / (2.0 * 1.602176634e-19 * plan.material.saturation_magnetisation * thickness);
        let omega_dl = omega_base * xi_dl;
        let omega_fl = omega_base * xi_fl;
        let alpha = plan.material.damping;
        let inv_gilbert = 1.0 / (1.0 + alpha * alpha);
        let damping_like = (omega_dl - alpha * omega_fl) * inv_gilbert;
        let field_like = (omega_fl + alpha * omega_dl) * inv_gilbert;
        let m_cross_sigma = [
            m[1] * sigma[2] - m[2] * sigma[1],
            m[2] * sigma[0] - m[0] * sigma[2],
            m[0] * sigma[1] - m[1] * sigma[0],
        ];
        let m_cross_m_cross_sigma = [
            m[1] * m_cross_sigma[2] - m[2] * m_cross_sigma[1],
            m[2] * m_cross_sigma[0] - m[0] * m_cross_sigma[2],
            m[0] * m_cross_sigma[1] - m[1] * m_cross_sigma[0],
        ];
        [
            -damping_like * m_cross_m_cross_sigma[0] + field_like * m_cross_sigma[0],
            -damping_like * m_cross_m_cross_sigma[1] + field_like * m_cross_sigma[1],
            -damping_like * m_cross_m_cross_sigma[2] + field_like * m_cross_sigma[2],
        ]
    }

    fn canonical_prescribed_sot_heun_reference(plan: &FemPlanIR) -> (Vec<[f64; 3]>, f64) {
        let dt = plan.fixed_timestep.expect("fixed timestep");
        let k1: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .copied()
            .map(|m| canonical_prescribed_sot_rhs_reference_at_time(plan, m, 0.0))
            .collect();
        let stage: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .zip(k1.iter())
            .map(|(m, k)| {
                normalize_reference_m([m[0] + dt * k[0], m[1] + dt * k[1], m[2] + dt * k[2]])
            })
            .collect();
        let k2: Vec<[f64; 3]> = stage
            .iter()
            .copied()
            .map(|m| canonical_prescribed_sot_rhs_reference_at_time(plan, m, dt))
            .collect();
        let final_m: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .zip(k1.iter().zip(k2.iter()))
            .map(|(m, (k1, k2))| {
                normalize_reference_m([
                    m[0] + 0.5 * dt * (k1[0] + k2[0]),
                    m[1] + 0.5 * dt * (k1[1] + k2[1]),
                    m[2] + 0.5 * dt * (k1[2] + k2[2]),
                ])
            })
            .collect();
        let max_rhs = final_m
            .iter()
            .copied()
            .map(|m| {
                let rhs = canonical_prescribed_sot_rhs_reference_at_time(plan, m, dt);
                (rhs[0] * rhs[0] + rhs[1] * rhs[1] + rhs[2] * rhs[2]).sqrt()
            })
            .fold(0.0, f64::max);
        (final_m, max_rhs)
    }

    fn normalize_reference_m(v: [f64; 3]) -> [f64; 3] {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        [v[0] / length, v[1] / length, v[2] / length]
    }

    fn canonical_slonczewski_heun_reference(plan: &FemPlanIR) -> (Vec<[f64; 3]>, f64) {
        let dt = plan.fixed_timestep.expect("fixed timestep");
        let k1: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .copied()
            .map(|m| canonical_slonczewski_rhs_reference(plan, m))
            .collect();
        let stage: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .zip(k1.iter())
            .map(|(m, k)| {
                normalize_reference_m([m[0] + dt * k[0], m[1] + dt * k[1], m[2] + dt * k[2]])
            })
            .collect();
        let k2: Vec<[f64; 3]> = stage
            .iter()
            .copied()
            .map(|m| canonical_slonczewski_rhs_reference(plan, m))
            .collect();
        let final_m: Vec<[f64; 3]> = plan
            .initial_magnetization
            .iter()
            .zip(k1.iter().zip(k2.iter()))
            .map(|(m, (k1, k2))| {
                normalize_reference_m([
                    m[0] + 0.5 * dt * (k1[0] + k2[0]),
                    m[1] + 0.5 * dt * (k1[1] + k2[1]),
                    m[2] + 0.5 * dt * (k1[2] + k2[2]),
                ])
            })
            .collect();
        let max_rhs = final_m
            .iter()
            .copied()
            .map(|m| {
                let rhs = canonical_slonczewski_rhs_reference(plan, m);
                (rhs[0] * rhs[0] + rhs[1] * rhs[1] + rhs[2] * rhs[2]).sqrt()
            })
            .fold(0.0, f64::max);
        (final_m, max_rhs)
    }

    fn effective_magnetic_thickness(mesh: &MeshIR) -> f64 {
        let (min_z, max_z) = mesh.nodes.iter().fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(min_z, max_z), node| (min_z.min(node[2]), max_z.max(node[2])),
        );
        (max_z - min_z).abs().max(1e-12)
    }

    #[test]
    fn native_fem_scaffold_exposes_initial_state_fields() {
        let plan = make_test_plan();
        let backend = match NativeFemBackend::create(&plan) {
            Ok(backend) => backend,
            Err(err) => {
                if !is_gpu_available() {
                    assert!(
                        err.message.contains("MFEM") || err.message.contains("scaffold"),
                        "unexpected unavailable create message: {}",
                        err.message
                    );
                    return;
                }
                if is_gpu_available() && err.message.contains("FDM backend") {
                    eprintln!("skipping native FEM demag bootstrap test: {}", err.message);
                    return;
                }
                panic!("native fem scaffold create: {}", err.message);
            }
        };

        let m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let h_ex = backend.copy_h_ex(plan.mesh.nodes.len()).expect("copy H_ex");
        let h_demag = backend
            .copy_h_demag(plan.mesh.nodes.len())
            .expect("copy H_demag");
        let h_ext = backend
            .copy_h_ext(plan.mesh.nodes.len())
            .expect("copy H_ext");
        let h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy H_eff");
        let info = backend.device_info().expect("device info");

        assert_eq!(m, plan.initial_magnetization);
        assert!(h_ext.iter().all(|v| *v == [1.0, 2.0, 3.0]));
        if !is_gpu_available() {
            assert!(h_ex.iter().all(|v| *v == [0.0, 0.0, 0.0]));
            assert!(h_demag.iter().all(|v| *v == [0.0, 0.0, 0.0]));
            assert_eq!(h_eff, h_ext);
            assert!(
                info.name == "native_fem_scaffold" || info.name.starts_with("mfem_"),
                "unexpected device info name: {}",
                info.name
            );
        } else {
            for index in 0..h_eff.len() {
                for component in 0..3 {
                    assert_scalar_close(
                        &format!("H_eff init relation [{}][{}]", index, component),
                        h_eff[index][component],
                        h_ex[index][component]
                            + h_demag[index][component]
                            + h_ext[index][component],
                        5e-8,
                        1e-9,
                    );
                }
            }
            assert!(
                info.name.starts_with("mfem_")
                    || info.name.contains("NVIDIA")
                    || info.name.contains("GeForce")
                    || info.name.contains("RTX"),
                "unexpected native FEM device info name: {}",
                info.name
            );
        }
    }

    #[test]
    fn native_fem_scaffold_step_uses_available_native_backend_or_reports_unavailable() {
        let plan = make_test_plan();
        let mut backend = match NativeFemBackend::create(&plan) {
            Ok(backend) => backend,
            Err(err) => {
                if !is_gpu_available() {
                    assert!(
                        err.message.contains("MFEM") || err.message.contains("scaffold"),
                        "unexpected unavailable create message: {}",
                        err.message
                    );
                    return;
                }
                if is_gpu_available() && err.message.contains("FDM backend") {
                    eprintln!(
                        "skipping native FEM demag bootstrap step test: {}",
                        err.message
                    );
                    return;
                }
                panic!("native fem scaffold create: {}", err.message);
            }
        };
        if is_cpu_available() || is_gpu_available() {
            backend.step(1e-13).expect("native FEM step");
        } else {
            let err = backend.step(1e-13).expect_err("step should be unavailable");
            assert!(
                err.message.contains("MFEM")
                    || err.message.contains("scaffold")
                    || err.message.contains("demag"),
                "unexpected unavailable message: {}",
                err.message
            );
        }
    }

    #[test]
    fn native_fem_single_precision_rejection_is_cpu_specific() {
        let mut plan = make_exchange_only_plan();
        plan.precision = ExecutionPrecision::Single;
        plan.mfem_device_string = Some("cpu".to_string());

        let err = match NativeFemBackend::create(&plan) {
            Ok(_) => panic!("CPU single precision should fail"),
            Err(err) => err,
        };
        assert!(err.message.contains("CPU FEM backend"));
        assert!(err.message.contains("double precision"));
    }

    #[test]
    fn native_fem_single_precision_rejection_treats_cpu_mfem_variants_as_cpu() {
        let mut plan = make_exchange_only_plan();
        plan.precision = ExecutionPrecision::Single;
        plan.mfem_device_string = Some("ceed-cpu".to_string());

        let err = match NativeFemBackend::create(&plan) {
            Ok(_) => panic!("CPU libCEED single precision should fail"),
            Err(err) => err,
        };
        assert!(err.message.contains("CPU FEM backend"));
        assert!(err.message.contains("double precision"));
    }

    #[test]
    fn native_fem_single_precision_rejection_is_gpu_specific() {
        let mut plan = make_exchange_only_plan();
        plan.precision = ExecutionPrecision::Single;
        plan.mfem_device_string = Some("cuda".to_string());

        let err = match NativeFemBackend::create(&plan) {
            Ok(_) => panic!("GPU single precision should fail"),
            Err(err) => err,
        };
        assert!(err.message.contains("GPU backend"));
        assert!(err.message.contains("single-precision CUDA kernels"));
    }

    #[test]
    fn native_fem_mfem_cpu_device_strings_do_not_request_gpu_demag() {
        let mut plan = make_test_plan();
        plan.enable_demag = true;

        for device in [
            "cpu", "omp", "ceed-cpu", "ceed/cpu", "ceed-omp", "ceed/omp", "raja-omp",
        ] {
            plan.mfem_device_string = Some(device.to_string());
            assert_eq!(
                native_fem_gpu_demag_mode(&plan),
                ffi::fullmag_fem_gpu_demag_mode::FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED as i32,
                "MFEM device string {device:?} must not request strict GPU demag"
            );
        }
    }

    #[test]
    fn native_fem_exchange_only_matches_cpu_reference_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!(
                "skipping native FEM parity test: backend was built without MFEM; rebuild with FULLMAG_USE_MFEM_STACK=ON on an MFEM host"
            );
            return;
        }

        let plan = make_exchange_only_plan();
        let (expected_m, expected_h_ex, expected_h_eff, expected_report) =
            cpu_reference_single_step(&plan);

        let mut backend = NativeFemBackend::create(&plan).expect("native fem create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native exchange-only fem step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(plan.mesh.nodes.len()).expect("copy H_ex");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy H_eff");

        assert_vector_field_close("m", &actual_m, &expected_m, 5e-8, 1e-10);
        assert_vector_field_close("H_ex", &actual_h_ex, &expected_h_ex, 5e-8, 1e-6);
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_h_eff, 5e-8, 1e-6);

        assert_scalar_close(
            "time_seconds",
            stats.time,
            expected_report.time_seconds,
            1e-12,
            1e-18,
        );
        assert_scalar_close(
            "exchange_energy_joules",
            stats.e_ex,
            expected_report.exchange_energy_joules,
            5e-8,
            1e-18,
        );
        assert_scalar_close(
            "external_energy_joules",
            stats.e_ext,
            expected_report.external_energy_joules,
            5e-8,
            1e-18,
        );
        assert_scalar_close(
            "total_energy_joules",
            stats.e_total,
            expected_report.total_energy_joules,
            5e-8,
            1e-18,
        );
        assert_scalar_close(
            "max_effective_field_amplitude",
            stats.max_h_eff,
            expected_report.max_effective_field_amplitude,
            5e-8,
            1e-9,
        );
        assert_scalar_close(
            "max_rhs_amplitude",
            stats.max_dm_dt,
            expected_report.max_rhs_amplitude,
            5e-8,
            1e-9,
        );
        assert_eq!(stats.rhs_evals, 3);
        assert_eq!(stats.demag_solves, 0);
        assert!(!stats.demag_refreshed);
    }

    #[test]
    fn native_fem_cpu_gpu_exchange_h_eff_and_rhs_parity_when_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        for pure_damping in [false, true] {
            let mut plan = make_exchange_only_plan();
            if pure_damping {
                plan.relaxation = Some(RelaxationControlIR {
                    algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                    stop: RelaxStopIR {
                        torque_tolerance_apm: None,
                        energy_tolerance_j: None,
                        max_steps: None,
                        max_relaxation_time_s: None,
                    },
                });
            }
            let cpu_plan = native_plan_for_device(&plan, "cpu");
            let gpu_plan = native_plan_for_device(&plan, "cuda");
            assert_same_parity_mesh(&cpu_plan, &gpu_plan);

            let cpu = run_native_parity_step(&cpu_plan);
            let gpu = run_native_parity_step(&gpu_plan);
            assert!(
                cpu.device_name.contains("cpu") || cpu.device_name.contains("mfem"),
                "CPU parity provenance device was {}",
                cpu.device_name
            );
            assert!(
                gpu.device_name.contains("cuda")
                    || gpu.device_name.contains("NVIDIA")
                    || gpu.device_name.contains("GeForce")
                    || gpu.device_name.contains("RTX"),
                "GPU parity provenance device was {}",
                gpu.device_name
            );

            let mode = if pure_damping {
                "pure_damping"
            } else {
                "precessional"
            };
            assert_vector_field_parity(&format!("{mode}.H_ex"), &cpu.h_ex, &gpu.h_ex, 5e-8, 1e-6);
            assert_vector_field_parity(
                &format!("{mode}.H_eff"),
                &cpu.h_eff,
                &gpu.h_eff,
                5e-8,
                1e-6,
            );
            assert_vector_field_parity(&format!("{mode}.m"), &cpu.m, &gpu.m, 5e-8, 1e-10);
            assert_scalar_close(
                &format!("{mode}.max_rhs_amplitude"),
                gpu.stats.max_dm_dt,
                cpu.stats.max_dm_dt,
                5e-8,
                1e-9,
            );
        }
    }

    #[test]
    fn static_field_probe_native_fem_agrees_on_both_devices_without_certifying_equilibrium() {
        use crate::dispatch::{execute_fem, FemEngine};
        if !native_cpu_gpu_parity_available(true) {
            assert_ne!(
                std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref(), Ok("1"),
                "static FEM regression requires native MFEM with device Poisson",
            );
            return;
        }

        let mut plan = with_poisson_demag(make_exchange_only_plan());
        plan.enable_exchange = false;
        plan.fixed_timestep = None;
        plan.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR {
            quantity: fullmag_ir::StaticFieldQuantityIR::Demag,
        });
        let read = |engine, device| {
            let plan = native_plan_for_device(&plan, device);
            let run = execute_fem(engine, &plan, 0.0, &[], None, None).unwrap();
            assert_eq!(run.result.steps.len(), 1);
            let row = &run.result.steps[0];
            assert_eq!((row.step, row.time, row.dt), (0, 0.0, 0.0));
            assert_eq!(run.initial_magnetization, run.result.final_magnetization);
            assert!(run.provenance.timestep_policy.is_none());
            assert!(run.auxiliary_artifacts.iter().any(|artifact|
                artifact.relative_path == "equilibrium/certification_unavailable.v1.json"));
            if engine == FemEngine::NativeGpu {
                let receipt = run.provenance.fem_gpu_execution_receipt.as_ref().unwrap();
                assert_eq!(receipt.accepted_step_count, 0);
                assert_eq!(receipt.executed, "cuda_fem_static_probe");
            }
            let sample = crate::static_field_probe::measurement(&run).unwrap().unwrap();
            let result = serde_json::to_value(sample).unwrap();
            assert_eq!(result["quantity"], "H_demag");
            assert!((result["magnetic_volume_m3"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-14);
            serde_json::from_value::<[f64; 3]>(result["average"].clone()).unwrap()
        };
        let cpu = read(FemEngine::CpuNative, "cpu");
        let gpu = read(FemEngine::NativeGpu, "cuda");
        assert!(cpu.iter().any(|value| value.abs() > 1e-8));
        assert_vector_field_parity("probe.H_demag", &[cpu], &[gpu], 5e-6, 1e-6);
    }

    #[test]
    fn native_fem_cpu_gpu_demag_parity_when_full_gpu_demag_is_available() {
        if !native_cpu_gpu_parity_available(true) {
            return;
        }

        let plan = with_poisson_demag(make_exchange_only_plan());
        let cpu_plan = native_plan_for_device(&plan, "cpu");
        let gpu_plan = native_plan_for_device(&plan, "cuda");
        assert_same_parity_mesh(&cpu_plan, &gpu_plan);

        let cpu = run_native_parity_step(&cpu_plan);
        let gpu = run_native_parity_step(&gpu_plan);
        assert_vector_field_parity("demag.H_demag", &cpu.h_demag, &gpu.h_demag, 5e-6, 1e-6);
        assert_vector_field_parity("demag.H_eff", &cpu.h_eff, &gpu.h_eff, 5e-6, 1e-6);
        assert_scalar_close(
            "demag_energy_joules",
            gpu.stats.e_demag,
            cpu.stats.e_demag,
            5e-6,
            1e-18,
        );
        assert!(
            gpu.stats.demag_solves > 0,
            "GPU demag parity fixture must exercise the Poisson solve"
        );
    }

    #[test]
    fn native_fem_cpu_gpu_integrator_parity_when_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        for integrator in [
            IntegratorChoice::Heun,
            IntegratorChoice::Rk4,
            IntegratorChoice::Rk23,
            IntegratorChoice::Rk45,
        ] {
            let mut plan = make_exchange_only_plan();
            plan.integrator = Some(integrator);
            if matches!(integrator, IntegratorChoice::Rk23 | IntegratorChoice::Rk45) {
                plan = with_adaptive_dt(plan);
            }
            let cpu_plan = native_plan_for_device(&plan, "cpu");
            let gpu_plan = native_plan_for_device(&plan, "cuda");
            assert_same_parity_mesh(&cpu_plan, &gpu_plan);

            let cpu = run_native_parity_step(&cpu_plan);
            let gpu = run_native_parity_step(&gpu_plan);
            assert_vector_field_parity(&format!("{integrator:?}.m"), &cpu.m, &gpu.m, 5e-8, 1e-10);
            assert_vector_field_parity(
                &format!("{integrator:?}.H_eff"),
                &cpu.h_eff,
                &gpu.h_eff,
                5e-8,
                1e-6,
            );
            if matches!(integrator, IntegratorChoice::Rk23 | IntegratorChoice::Rk45) {
                assert!(
                    (gpu.stats.rhs_evals as i64 - cpu.stats.rhs_evals as i64).abs() <= 1,
                    "RHS evaluation count mismatch for adaptive {integrator:?}: gpu={}, cpu={}",
                    gpu.stats.rhs_evals,
                    cpu.stats.rhs_evals
                );
            } else {
                assert_eq!(
                    gpu.stats.rhs_evals, cpu.stats.rhs_evals,
                    "RHS evaluation count mismatch for fixed {integrator:?}"
                );
            }
        }
    }

    #[test]
    fn native_fem_gpu_projected_gradient_bb_relax_step_when_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });
        let cpu_plan = native_plan_for_device(&plan, "cpu");
        let gpu_plan = native_plan_for_device(&plan, "cuda");
        assert_same_parity_mesh(&cpu_plan, &gpu_plan);

        let cpu =
            run_native_parity_relax_step(&cpu_plan, RelaxationAlgorithmIR::ProjectedGradientBb);
        let gpu =
            run_native_parity_relax_step(&gpu_plan, RelaxationAlgorithmIR::ProjectedGradientBb);

        assert!(
            cpu.device_name.contains("cpu") || cpu.device_name.contains("mfem"),
            "CPU relaxation provenance device was {}",
            cpu.device_name
        );
        assert!(
            gpu.device_name.contains("cuda")
                || gpu.device_name.contains("NVIDIA")
                || gpu.device_name.contains("GeForce")
                || gpu.device_name.contains("RTX"),
            "GPU relaxation provenance device was {}",
            gpu.device_name
        );

        for (label, run) in [("cpu", &cpu), ("gpu", &gpu)] {
            assert_eq!(
                run.stats.step, 1,
                "{label} PG-BB must publish one accepted step"
            );
            assert!(run.stats.dt.is_finite(), "{label} PG-BB dt must be finite");
            assert!(run.stats.dt > 0.0, "{label} PG-BB dt must be positive");
            assert!(
                run.stats.e_total.is_finite(),
                "{label} PG-BB total energy must be finite"
            );
            assert!(
                run.stats.e_total
                    <= run.initial_stats.e_total + run.initial_stats.e_total.abs() * 1e-8 + 1e-24,
                "{label} PG-BB must not increase energy beyond tolerance: initial={} final={}",
                run.initial_stats.e_total,
                run.stats.e_total
            );
            assert_eq!(
                run.completion.reason,
                Some(fullmag_ir::StageStopReason::MaxSteps),
                "{label} PG-BB completion reason"
            );
            assert_eq!(
                run.completion.metric_name.as_deref(),
                Some("steps"),
                "{label} PG-BB completion metric"
            );
            assert_eq!(
                run.completion.metric_value,
                Some(1.0),
                "{label} PG-BB completion metric value"
            );
            assert_eq!(
                run.completion.threshold,
                Some(1.0),
                "{label} PG-BB completion threshold"
            );
            for (node, m) in run.m.iter().enumerate() {
                let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                assert_scalar_close(
                    &format!("{label}.PG-BB.m_norm[{node}]"),
                    norm,
                    1.0,
                    5e-12,
                    1e-12,
                );
            }
            for (node, h_eff) in run.h_eff.iter().enumerate() {
                for (component, value) in h_eff.iter().enumerate() {
                    assert!(
                        value.is_finite(),
                        "{label}.PG-BB.H_eff[{node}][{component}] must be finite"
                    );
                }
            }
        }

        assert!(
            gpu.stats.hot_loop_host_sync_count > 0,
            "GPU PG-BB must expose audited host sync while Armijo/BB decisions remain host-driven"
        );
        assert_eq!(
            gpu.stats.hot_loop_exchange_host_sync_count, 0,
            "GPU PG-BB must not perform exchange host sync inside the native relaxation hot loop"
        );
        assert_eq!(
            gpu.stats.hot_loop_compute_host_sync_count, 0,
            "GPU PG-BB control-scalar sync must not be classified as compute-side readback"
        );
        assert!(
            gpu.stats.hot_loop_control_scalar_host_sync_count > 0,
            "GPU PG-BB must expose host-driven Armijo/BB decisions as control-scalar readback"
        );
    }

    #[test]
    fn native_fem_gpu_nonlinear_cg_relax_step_when_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.relaxation = Some(RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::NonlinearCg,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });
        let cpu_plan = native_plan_for_device(&plan, "cpu");
        let gpu_plan = native_plan_for_device(&plan, "cuda");
        assert_same_parity_mesh(&cpu_plan, &gpu_plan);

        let cpu = run_native_parity_relax_step(&cpu_plan, RelaxationAlgorithmIR::NonlinearCg);
        let gpu = run_native_parity_relax_step(&gpu_plan, RelaxationAlgorithmIR::NonlinearCg);

        assert!(
            cpu.device_name.contains("cpu") || cpu.device_name.contains("mfem"),
            "CPU relaxation provenance device was {}",
            cpu.device_name
        );
        assert!(
            gpu.device_name.contains("cuda")
                || gpu.device_name.contains("NVIDIA")
                || gpu.device_name.contains("GeForce")
                || gpu.device_name.contains("RTX"),
            "GPU relaxation provenance device was {}",
            gpu.device_name
        );

        for (label, run) in [("cpu", &cpu), ("gpu", &gpu)] {
            assert_eq!(
                run.stats.step, 1,
                "{label} NCG must publish one accepted step"
            );
            assert!(run.stats.dt.is_finite(), "{label} NCG dt must be finite");
            assert!(run.stats.dt > 0.0, "{label} NCG dt must be positive");
            assert!(
                run.stats.e_total.is_finite(),
                "{label} NCG total energy must be finite"
            );
            assert!(
                run.stats.e_total
                    <= run.initial_stats.e_total + run.initial_stats.e_total.abs() * 1e-8 + 1e-24,
                "{label} NCG must not increase energy beyond tolerance: initial={} final={}",
                run.initial_stats.e_total,
                run.stats.e_total
            );
            assert_eq!(
                run.completion.reason,
                Some(fullmag_ir::StageStopReason::MaxSteps),
                "{label} NCG completion reason"
            );
            assert_eq!(
                run.completion.metric_name.as_deref(),
                Some("steps"),
                "{label} NCG completion metric"
            );
            assert_eq!(
                run.completion.metric_value,
                Some(1.0),
                "{label} NCG completion metric value"
            );
            assert_eq!(
                run.completion.threshold,
                Some(1.0),
                "{label} NCG completion threshold"
            );
            for (node, m) in run.m.iter().enumerate() {
                let norm = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
                assert_scalar_close(
                    &format!("{label}.NCG.m_norm[{node}]"),
                    norm,
                    1.0,
                    5e-12,
                    1e-12,
                );
            }
            for (node, h_eff) in run.h_eff.iter().enumerate() {
                for (component, value) in h_eff.iter().enumerate() {
                    assert!(
                        value.is_finite(),
                        "{label}.NCG.H_eff[{node}][{component}] must be finite"
                    );
                }
            }
        }

        assert!(
            gpu.stats.hot_loop_host_sync_count > 0,
            "GPU NCG must expose audited host sync while Armijo/PR+ decisions remain host-driven"
        );
        assert_eq!(
            gpu.stats.hot_loop_exchange_host_sync_count, 0,
            "GPU NCG must not perform exchange host sync inside the native relaxation hot loop"
        );
        assert_eq!(
            gpu.stats.hot_loop_compute_host_sync_count, 0,
            "GPU NCG control-scalar sync must not be classified as compute-side readback"
        );
        assert!(
            gpu.stats.hot_loop_control_scalar_host_sync_count > 0,
            "GPU NCG must expose host-driven Armijo/PR+ decisions as control-scalar readback"
        );
    }

    #[test]
    fn native_fem_explicit_rk_reports_real_rhs_cost_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!(
                "skipping native FEM RK cost test: backend was built without MFEM; rebuild with FULLMAG_USE_MFEM_STACK=ON on an MFEM host"
            );
            return;
        }

        let cases = [
            (IntegratorChoice::Heun, 3u32, 3u32, 2u32, false, true),
            (IntegratorChoice::Rk4, 5u32, 5u32, 4u32, false, true),
            (IntegratorChoice::Rk23, 4u32, 3u32, 3u32, true, true),
            (IntegratorChoice::Rk45, 7u32, 6u32, 6u32, true, true),
        ];

        for (
            integrator,
            expected_first_rhs,
            expected_second_rhs_cpu,
            expected_second_rhs_gpu,
            expected_second_fsal_cpu,
            expected_second_fsal_gpu,
        ) in cases
        {
            let mut plan = make_exchange_only_plan();
            plan.integrator = Some(integrator);
            let mut backend = NativeFemBackend::create(&plan).expect("native fem create");
            let gpu_lane = backend.device_info().expect("device info").is_gpu_enabled;
            let expected_second_rhs = if gpu_lane {
                expected_second_rhs_gpu
            } else {
                expected_second_rhs_cpu
            };
            let expected_second_fsal = if gpu_lane {
                expected_second_fsal_gpu
            } else {
                expected_second_fsal_cpu
            };

            let first = backend
                .step(plan.fixed_timestep.expect("fixed dt"))
                .expect("first native FEM RK step");
            assert_eq!(
                first.rhs_evals, expected_first_rhs,
                "unexpected first-step RHS count for {:?}",
                integrator
            );
            assert_eq!(
                first.demag_solves, 0,
                "exchange-only should not solve demag"
            );
            assert!(
                !first.demag_refreshed,
                "exchange-only should not refresh demag"
            );

            let second = backend
                .step(plan.fixed_timestep.expect("fixed dt"))
                .expect("second native FEM RK step");
            assert_eq!(
                second.rhs_evals, expected_second_rhs,
                "unexpected second-step RHS count for {:?}",
                integrator
            );
            assert_eq!(
                second.fsal_reused, expected_second_fsal,
                "unexpected FSAL reuse for {:?}",
                integrator
            );
            assert_eq!(
                second.demag_solves, 0,
                "exchange-only should not solve demag"
            );
            assert!(
                !second.demag_refreshed,
                "exchange-only should not refresh demag"
            );
        }
    }

    #[test]
    fn native_fem_poisson_rhs_hot_path_reuses_workspace() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_rhs.cpp");
        let coeff_body = source_block(
            source,
            "class MagnetizationCoefficient",
            "\nstruct PoissonRhsWorkspace",
        );
        let body = source_block(source, "bool assemble_demag_poisson_rhs(", "\n#endif");

        assert!(
            !body.contains("mfem::LinearForm b(fes)"),
            "assemble_demag_poisson_rhs must reuse the context-owned LinearForm workspace"
        );
        assert!(
            !body.contains("AddDomainIntegrator("),
            "assemble_demag_poisson_rhs must not allocate/add RHS integrators in the hot path"
        );
        let eval_start = coeff_body
            .find("void Eval(")
            .expect("MagnetizationCoefficient::Eval definition");
        let eval_rest = &coeff_body[eval_start..];
        let eval_end = eval_rest
            .find("\nprivate:")
            .expect("MagnetizationCoefficient::Eval end marker");
        let eval_body = &eval_rest[..eval_end];

        assert!(
            eval_body.contains("thread_local EvalScratch scratch"),
            "MagnetizationCoefficient::Eval must reuse thread-local element scratch"
        );
        assert!(
            !eval_body.contains("mfem::Array<int> dofs;"),
            "MagnetizationCoefficient::Eval must not allocate DOF scratch per coefficient evaluation"
        );
        assert!(
            !eval_body.contains("mfem::Vector shape(ndof)"),
            "MagnetizationCoefficient::Eval must not allocate shape scratch per coefficient evaluation"
        );
    }

    #[test]
    fn native_fem_poisson_essential_zeroing_uses_context_tdof_list_directly() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let body = source_block(
            source,
            "void zero_poisson_essential_values(",
            "\n\n\n} // namespace",
        );

        assert!(
            body.contains("for (const int tdof : ctx.poisson_demag.ess_tdof_list)"),
            "essential value zeroing must iterate the context-owned tdof list directly"
        );
        assert!(
            !source.contains("poisson_essential_tdofs("),
            "hot path must not construct a temporary mfem::Array wrapper for essential tdofs"
        );
    }

    #[test]
    fn native_fem_demag_recovery_reuses_context_workspace() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_recovery.cpp");
        let body = source_block(
            source,
            "bool recover_demag_poisson_field(",
            "\n} // namespace fullmag::fem",
        );

        assert!(
            body.contains("demag_recovery_workspace"),
            "recover_demag_poisson_field must use context-owned demag recovery workspace"
        );
        assert!(
            !body.contains("std::vector<std::vector<double>> field_partials("),
            "recover_demag_poisson_field must not allocate per-call full-size field partials"
        );
        assert!(
            !body.contains("std::vector<std::vector<double>> weight_partials("),
            "recover_demag_poisson_field must not allocate per-call full-size weight partials"
        );
        assert!(
            body.contains("serial_scratch"),
            "recover_demag_poisson_field must reuse context-owned serial element scratch"
        );
        assert!(
            body.contains("thread_scratch"),
            "recover_demag_poisson_field must reuse context-owned per-thread element scratch"
        );
        assert!(
            !body.contains("mfem::DenseMatrix dshape;"),
            "recover_demag_poisson_field must not allocate element DenseMatrix scratch per call/thread"
        );
        assert!(
            body.contains("robin_boundary_tmp"),
            "recover_demag_poisson_field must reuse context-owned Robin boundary scratch"
        );
        assert!(
            !body.contains("mfem::Vector Bu("),
            "recover_demag_poisson_field must not allocate Robin boundary scratch per recovery"
        );
    }

    #[test]
    fn native_fem_hypre_solve_reuses_transfer_vectors() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let body = source_block(source, "bool solve_demag_poisson_hypre(", "\n#else");

        assert!(
            body.contains("poisson_hypre_workspace"),
            "solve_demag_poisson_hypre must use context-owned Hypre transfer workspace"
        );
        assert!(
            !body.contains("mfem::HypreParVector b_par("),
            "solve_demag_poisson_hypre must not allocate a fresh RHS HypreParVector per solve"
        );
        assert!(
            !body.contains("mfem::HypreParVector x_par("),
            "solve_demag_poisson_hypre must not allocate a fresh solution HypreParVector per solve"
        );
    }

    #[test]
    fn native_fem_hypre_solve_reuses_persistent_warm_start_vector() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let body = source_block(source, "bool solve_demag_poisson_hypre(", "\n#else");

        let guard = body
            .find("if (!poisson_hypre_workspace->x_par_contains_solution)")
            .expect("Hypre warm-start copy must be guarded by workspace validity");
        let solution_read = body
            .find("const double *sol_host = audited_host_read(warm_start_solution)")
            .expect("first Hypre solve still needs to seed x_par from solution");
        let solved_publish = body
            .find("solved_solution = &x_par")
            .expect("solved Hypre vector must be published without a full-vector copy");

        assert!(
            guard < solution_read && solution_read < solved_publish,
            "solution-to-Hypre warm-start copy must happen only inside the guarded seed block"
        );
        assert!(
            body.contains("poisson_hypre_workspace->x_par_contains_solution = true"),
            "solve_demag_poisson_hypre must mark the persistent Hypre solution vector valid after solve"
        );
    }

    #[test]
    fn native_fem_non_pbc_demag_reuses_solution_workspace() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_solve.cpp");
        let lifecycle_source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_lifecycle.cpp");
        let body = source_block(source, "bool context_compute_demag_poisson(", "\n#endif");

        assert!(
            lifecycle_source.contains("ctx.poisson_demag.solution_vec ="),
            "Poisson initialization must allocate a context-owned solution workspace"
        );
        assert!(
            lifecycle_source
                .contains("delete static_cast<mfem::Vector *>(ctx.poisson_demag.solution_vec)"),
            "Poisson destruction must release the context-owned solution workspace"
        );
        assert!(
            body.contains("ctx.poisson_demag.solution_vec"),
            "non-PBC demag solve must use the context-owned solution workspace"
        );
        assert!(
            !body.contains("mfem::Vector solution(fes->GetTrueVSize())"),
            "non-PBC demag solve must not allocate a fresh true-DOF solution vector per solve"
        );
        assert!(
            body.contains("if (!demag_poisson_hypre_has_warm_start(ctx))"),
            "non-PBC demag solve should skip GridFunction warm-start extraction when Hypre already has a persistent solution"
        );
    }

    #[test]
    fn native_fem_hypre_solve_enables_iterative_mode_for_warm_start() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let body = source_block(source, "bool solve_demag_poisson_hypre(", "\n#else");

        assert!(
            body.contains("pcg->iterative_mode = true"),
            "HyprePCG must use the persistent x_par vector as a nonzero initial guess"
        );
        assert!(
            body.contains("gmres->iterative_mode = true"),
            "HypreGMRES must use the persistent x_par vector as a nonzero initial guess"
        );
    }

    #[test]
    fn native_fem_hypre_solve_honors_configured_print_level() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let body = source_block(source, "bool solve_demag_poisson_hypre(", "\n#else");

        assert!(
            body.contains("ctx.demag.solver.print_level"),
            "native Hypre solver setup must use the configured demag print level"
        );
        assert!(
            body.contains("SetAbsTol(ctx.demag.solver.absolute_tolerance)"),
            "native Hypre solver setup must apply configured absolute tolerance"
        );
        assert!(
            !body.contains("SetPrintLevel(0)"),
            "native Hypre solver setup must not force print level to zero"
        );
    }

    #[test]
    fn native_fem_demag_amg_policy_has_one_owner_and_effective_abi_provenance() {
        let policy_header = include_str!("../../../backends/fem/core/demag_solver_policy.hpp");
        let policy_source = include_str!("../../../backends/fem/core/demag_solver_policy.cpp");
        let cpu_source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_hypre.cpp");
        let gpu_source =
            include_str!("../../../backends/fem/gpu/cuda/demag_poisson/hypre_device_solver.cpp");
        let abi_header = include_str!("../../../native/include/fullmag_fem.h");
        let abi_source = include_str!("../../../backends/fem/src/api.cpp");
        let sys_bindings = include_str!("../../fullmag-fem-sys/src/lib.rs");
        let runner_types = include_str!("types.rs");
        let artifacts_source = include_str!("artifacts.rs");

        assert!(
            policy_header.contains("struct ResolvedDemagAmgPolicy")
                && policy_header.contains("resolve_demag_amg_policy_from_environment()"),
            "the backend-neutral FEM core must own the resolved AMG policy contract"
        );
        for field in ["strength_threshold_is_set", "max_levels_is_set"] {
            assert!(
                policy_header.contains(field),
                "resolved AMG policy must preserve optional override presence for {field}"
            );
            assert!(
                abi_source.contains(&format!("policy.{field}")),
                "native stats publication must copy resolved optional presence for {field}"
            );
        }
        for (env_name, default_literal) in [
            ("FULLMAG_FEM_DEMAG_AMG_RELAX_TYPE", "18"),
            ("FULLMAG_FEM_DEMAG_AMG_COARSENING", "8"),
            ("FULLMAG_FEM_DEMAG_AMG_INTERPOLATION", "6"),
            ("FULLMAG_FEM_DEMAG_AMG_AGGRESSIVE_COARSENING", "1"),
            ("FULLMAG_FEM_DEMAG_AMG_STRENGTH_THRESHOLD", "0.0"),
            ("FULLMAG_FEM_DEMAG_AMG_MAX_LEVELS", "0"),
        ] {
            assert!(
                policy_source.contains(env_name) && policy_source.contains(default_literal),
                "central demag AMG policy owner must resolve {env_name} with its canonical default"
            );
            for (consumer, source) in [("CPU", cpu_source), ("GPU", gpu_source)] {
                assert!(
                    !source.contains(env_name),
                    "{consumer} solver must not independently resolve {env_name}"
                );
            }
            assert!(
                !artifacts_source.contains(env_name),
                "Rust artifacts must copy effective AMG values from the native ABI instead of reading {env_name}"
            );
        }

        for source in [cpu_source, gpu_source] {
            assert!(
                source.contains("ctx.demag.amg_policy"),
                "CPU and GPU solvers must consume the single policy resolved into demag runtime state"
            );
            assert!(
                source.contains("policy.strength_threshold_is_set")
                    && source.contains("policy.max_levels_is_set"),
                "CPU and GPU AMG consumers must distinguish explicit zero overrides from unset values"
            );
        }

        for field in [
            "demag_amg_relax_type",
            "demag_amg_coarsening",
            "demag_amg_interpolation",
            "demag_amg_aggressive_coarsening",
            "demag_amg_strength_threshold",
            "demag_amg_strength_threshold_is_set",
            "demag_amg_max_levels",
            "demag_amg_max_levels_is_set",
        ] {
            assert!(
                abi_header.contains(field),
                "native step stats ABI must expose {field}"
            );
            assert!(
                sys_bindings.contains(field),
                "Rust sys bindings must expose {field}"
            );
            assert!(
                runner_types.contains(field),
                "Rust StepStats must preserve {field}"
            );
        }
        assert!(
            artifacts_source.contains("demag_amg_strength_threshold_is_set")
                && artifacts_source.contains("demag_amg_max_levels_is_set"),
            "artifact provenance must preserve explicit zero optional AMG overrides"
        );
        assert_eq!(
            abi_source
                .matches("apply_demag_solver_policy_to_step_stats(handle->context, *out_stats)")
                .count(),
            3,
            "step, relax_step, and snapshot ABI entrypoints must all publish the effective policy"
        );
    }

    #[test]
    fn native_fem_periodic_demag_reduced_solve_reuses_workspace_and_warm_start() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_periodic.cpp");
        let body = source_block(
            source,
            "bool solve_demag_periodic_poisson_reduced(",
            "\n#endif",
        );

        assert!(
            body.contains("periodic_workspace"),
            "periodic reduced demag solve must use a context-owned solver workspace"
        );
        assert!(
            !body.contains("*x_p = 0.0;"),
            "periodic reduced demag solve must retain x_p as the warm-start vector"
        );
        assert!(
            !body.contains("mfem::CGSolver solver;"),
            "periodic reduced demag solve must not allocate a fresh CGSolver per solve"
        );
        assert!(
            !body.contains("mfem::GSSmoother prec("),
            "periodic reduced demag solve must not allocate a fresh GSSmoother per solve"
        );
    }

    #[test]
    fn native_fem_dmi_element_loops_reuse_context_workspace() {
        let sources = [
            (
                "compute_interfacial_dmi_field(",
                include_str!("../../../backends/fem/cpu/mfem/interactions/dmi_interfacial.cpp"),
            ),
            (
                "compute_bulk_dmi_field(",
                include_str!("../../../backends/fem/cpu/mfem/interactions/dmi_bulk.cpp"),
            ),
        ];

        for (function_name, source) in sources {
            let start = source.find(function_name).expect("DMI function definition");
            let rest = &source[start..];
            let end = rest
                .find("\n} // namespace fullmag::fem")
                .expect("DMI function end marker");
            let body = &rest[..end];

            assert!(
                body.contains("dmi_element_workspace(ctx)"),
                "{function_name} must use context-owned DMI element workspace"
            );
            assert!(
                !body.contains("mfem::Vector mx_elem("),
                "{function_name} must not allocate mx_elem in the element loop"
            );
            assert!(
                !body.contains("mfem::Vector my_elem("),
                "{function_name} must not allocate my_elem in the element loop"
            );
            assert!(
                !body.contains("mfem::Vector mz_elem("),
                "{function_name} must not allocate mz_elem in the element loop"
            );
            assert!(
                !body.contains("mfem::DenseMatrix dshape("),
                "{function_name} must not allocate dshape in the quadrature loop"
            );
            assert!(
                !body.contains("mfem::Vector shape("),
                "{function_name} must not allocate shape in the quadrature loop"
            );
        }
    }

    #[test]
    fn native_fem_fsal_cached_fields_move_without_copying() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/integrators/rk_explicit_step.cpp");
        let start = source
            .find("if (final_stage_cache_valid) {")
            .expect("FSAL final-stage cache block");
        let rest = &source[start..];
        let end = rest
            .find("\n    } else {")
            .expect("FSAL final-stage cache block end");
        let body = &rest[..end];

        assert!(
            body.contains("std::swap(ctx.exchange.h_xyz, ws.h_ex_tmp)"),
            "FSAL accepted step should publish cached exchange field by swapping buffers"
        );
        assert!(
            body.contains("std::swap(ctx.demag.h_xyz, ws.h_demag_tmp)"),
            "FSAL accepted step should publish cached demag field by swapping buffers"
        );
        assert!(
            body.contains("std::swap(ctx.effective_field.h_xyz, ws.h_eff_tmp)"),
            "FSAL accepted step should publish cached effective field by swapping buffers"
        );
        assert!(
            !body.contains("ctx.exchange.h_xyz = ws.h_ex_tmp")
                && !body.contains("ctx.demag.h_xyz = ws.h_demag_tmp")
                && !body.contains("ctx.effective_field.h_xyz = ws.h_eff_tmp"),
            "FSAL accepted step must not copy full field buffers out of the stepper workspace"
        );
    }

    #[test]
    fn native_fem_non_fsal_final_refresh_reuses_stepper_workspace() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/integrators/rk_explicit_step.cpp");
        let start = source
            .find("if (final_stage_cache_valid) {")
            .expect("final field publish block");
        let rest = &source[start..];
        let end = rest
            .find("\n    ctx.state.current_time += dt;")
            .expect("final field publish block end");
        let body = &rest[..end];

        assert!(
            body.contains("ws.h_ex_tmp")
                && body.contains("ws.h_demag_tmp")
                && body.contains("ws.h_eff_tmp"),
            "non-FSAL final refresh should reuse stepper field workspace"
        );
        assert!(
            !body.contains("std::vector<double> h_ex_final")
                && !body.contains("std::vector<double> h_demag_final")
                && !body.contains("std::vector<double> h_eff_final"),
            "non-FSAL final refresh must not allocate local full-size field buffers"
        );

        let rhs_start = source
            .find("double max_rhs_final = 0.0;")
            .expect("post-step RHS block");
        let rhs_rest = &source[rhs_start..];
        let rhs_end = rhs_rest
            .find("\n    stats.step = ctx.state.step_count;")
            .expect("post-step RHS block end");
        let rhs_body = &rhs_rest[..rhs_end];
        assert!(
            rhs_body.contains("ws.k[0], max_rhs_final"),
            "non-FSAL post-step RHS should reuse an existing stepper derivative buffer"
        );
        assert!(
            rhs_body.contains(
                "const auto &final_rhs = ws.fsal_valid ? ws.k[0] : ws.k[tab.stages - 1];"
            ),
            "post-step RHS should select the cached first stage only when FSAL is valid"
        );
        assert!(
            !rhs_body.contains("std::vector<double> rhs_final"),
            "non-FSAL post-step RHS must not allocate a local full-size RHS buffer"
        );
    }

    #[test]
    fn native_fem_disabled_local_terms_are_not_zeroed_each_effective_field_eval() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/effective_field.cpp");
        let body = source_block(
            source,
            "bool compute_effective_fields_for_magnetization(",
            "\n#endif",
        );

        assert!(
            !body.contains("ctx.dmi.h_interfacial_xyz.assign(m_xyz.size(), 0.0)")
                && !body.contains("ctx.anisotropy.h_cubic_xyz.assign(m_xyz.size(), 0.0)")
                && !body.contains("ctx.dmi.h_bulk_xyz.assign(m_xyz.size(), 0.0)"),
            "disabled DMI/cubic/bulk-DMI buffers should not be cleared on every effective-field evaluation"
        );
        assert!(
            body.contains("if (ctx.exchange.enabled) {\n        h_ex_xyz.resize(m_xyz.size());")
                && body.contains(
                    "if (ctx.demag.enabled) {\n        h_demag_xyz.resize(m_xyz.size());"
                )
                && body.contains("h_eff_xyz.resize(m_xyz.size());"),
            "active exchange/demag/H_eff buffers should avoid pre-zeroing before being overwritten"
        );
        assert!(
            !body.contains("h_eff_xyz.assign(m_xyz.size(), 0.0)"),
            "H_eff is fully overwritten later and must not be pre-zeroed every evaluation"
        );

        let context_source = include_str!("../../../backends/fem/core/fem_field_buffers.cpp");
        assert!(
            context_source
                .contains("fill_zero_vector_field(ctx.dmi.h_interfacial_xyz, ctx.mesh.n_nodes)")
                && context_source.contains(
                    "fill_zero_vector_field(ctx.anisotropy.h_cubic_xyz, ctx.mesh.n_nodes)"
                )
                && context_source
                    .contains("fill_zero_vector_field(ctx.dmi.h_bulk_xyz, ctx.mesh.n_nodes)"),
            "disabled local-term observable buffers must be initialized once in context_from_plan"
        );
    }

    #[test]
    fn native_fem_demag_cache_copy_is_guarded_by_field_refresh_policy() {
        let source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_cache.cpp");
        let body = source_block(
            source,
            "void demag_poisson_store_refreshed_field_cache(",
            "\nbool demag_poisson_try_load_cached_field(",
        );
        let cache_copy = body
            .find("ctx.demag.cached_xyz = h_demag_xyz")
            .expect("demag cache copy");
        let policy_guard = body
            .find("if (ctx.demag.field_refresh.has_demag_interval_s == 0) {")
            .expect("field-refresh cache guard");

        assert!(
            policy_guard < cache_copy,
            "fresh Poisson demag should copy full fields into frozen-field cache only when field_refresh is active"
        );
    }

    #[test]
    fn native_fem_dmi_formula_smoke_has_directional_derivative_oracle() {
        let source = include_str!("../../../backends/fem/tests/dmi_weak_residual.cpp");

        assert!(
            source.contains("interfacial_energy_directional_derivative"),
            "native DMI formula smoke must compare interfacial dE/deps against field action"
        );
        assert!(
            source.contains("bulk_energy_directional_derivative"),
            "native DMI formula smoke must compare bulk dE/deps against field action"
        );
        assert!(
            source.contains("run_interfacial_directional_derivative_fixture"),
            "native DMI formula smoke must execute the interfacial directional-derivative fixture"
        );
        assert!(
            source.contains("run_bulk_directional_derivative_fixture"),
            "native DMI formula smoke must execute the bulk directional-derivative fixture"
        );
    }

    #[test]
    fn native_fem_step_metrics_reuse_effective_field_local_energies() {
        let source = include_str!("../../../backends/fem/cpu/mfem/runtime/step_metrics.cpp");
        let start = source
            .find("void fill_common_step_metrics(")
            .expect("fill_common_step_metrics definition");
        let rest = &source[start..];
        let end = rest
            .find("\n} // namespace fullmag::fem")
            .expect("fill_common_step_metrics end marker");
        let body = &rest[..end];

        assert!(
            body.contains("ctx.anisotropy.energy_joules"),
            "step metrics must reuse the anisotropy energy from the final effective-field evaluation"
        );
        assert!(
            body.contains("ctx.dmi.energy_joules"),
            "step metrics must reuse the DMI energy from the final effective-field evaluation"
        );
        assert!(
            body.contains("ctx.magnetoelastic.energy_joules"),
            "step metrics must reuse the magnetoelastic energy from the final effective-field evaluation"
        );
        assert!(
            !body.contains("compute_uniaxial_anisotropy_field("),
            "step metrics must not recompute uniaxial anisotropy fields"
        );
        assert!(
            !body.contains("compute_cubic_anisotropy_field("),
            "step metrics must not recompute cubic anisotropy fields"
        );
        assert!(
            !body.contains("compute_interfacial_dmi_field("),
            "step metrics must not recompute interfacial DMI fields"
        );
        assert!(
            !body.contains("compute_bulk_dmi_field("),
            "step metrics must not recompute bulk DMI fields"
        );
        assert!(
            !body.contains("compute_magnetoelastic_field("),
            "step metrics must not recompute magnetoelastic fields"
        );
    }

    #[test]
    fn native_fem_runner_stats_paths_do_not_copy_full_fields_for_scalar_metrics() {
        let source = include_str!("native_fem.rs");

        for (function_name, end_marker) in [
            ("pub fn relax_step(", "\n    pub fn copy_field("),
            ("pub fn snapshot_step_stats(", "\n    pub fn copy_h_ex("),
        ] {
            let start = source
                .find(function_name)
                .expect("native FEM stats function");
            let rest = &source[start..];
            let end = rest
                .find(end_marker)
                .expect("native FEM stats function end marker");
            let body = &rest[..end];

            assert!(
                !body.contains("self.copy_m("),
                "{function_name} must use native scalar stats instead of copying full m"
            );
            assert!(
                !body.contains("self.copy_h_eff("),
                "{function_name} must use native max_torque_Apm instead of copying full H_eff"
            );
            assert!(
                !body.contains("max_torque_residual_apm_from_field("),
                "{function_name} must not recompute torque from full fields in Rust"
            );
            assert!(
                !body.contains("apply_average_m_to_step_stats("),
                "{function_name} must not recompute mx/my/mz from a full field copy"
            );
            assert!(
                !body.contains("set_object_average_m("),
                "{function_name} must not recompute per-object mx/my/mz from a full field copy"
            );
        }
    }

    #[test]
    fn native_fem_per_object_average_m_uses_native_node_reduction() {
        let source = include_str!("native_fem.rs");
        let header = include_str!("../../../native/include/fullmag_fem.h");
        let api = include_str!("../../../backends/fem/src/api.cpp");

        assert!(
            header.contains("fullmag_fem_backend_average_m_for_nodes_f64"),
            "native FEM C ABI must expose per-node-list average magnetization reduction"
        );
        assert!(
            api.contains("int fullmag_fem_backend_average_m_for_nodes_f64(")
                && api.contains("context_sync_gpu_magnetization_to_host(")
                && api.contains("handle->context.state.m_xyz"),
            "native FEM C ABI implementation must reduce object averages from native state"
        );

        let body = source_block(
            source,
            "fn attach_native_object_average_m(",
            "\n    pub fn step_interruptible(",
        );
        assert!(
            body.contains("self.average_m_for_nodes(node_indices)?")
                && body.contains("self.average_m_for_elements(elements)?"),
            "per-object mx/my/mz must use element ownership for DG0 and node lists otherwise"
        );
        assert!(
            body.contains("values.insert(\"mx\".to_string(), mx)")
                && body.contains("values.insert(\"my\".to_string(), my)")
                && body.contains("values.insert(\"mz\".to_string(), mz)"),
            "native per-object averages must overwrite weighted global mx/my/mz"
        );
        assert!(
            source.contains("ffi::fullmag_fem_backend_average_m_for_nodes_f64("),
            "Rust wrapper must call the native per-object average_m ABI"
        );
    }

    #[test]
    fn native_fem_backend_exposes_demag_tangent_provider_bridge() {
        let source = include_str!("native_fem.rs");
        let header = include_str!("../../../native/include/fullmag_fem.h");
        let api = include_str!("../../../backends/fem/src/api.cpp");

        assert!(
            header.contains("fullmag_fem_backend_apply_demag_tangent_f64"),
            "native FEM C ABI must expose backend demag tangent application"
        );
        assert!(
            api.contains("int fullmag_fem_backend_apply_demag_tangent_f64(")
                && api.contains("compute_fresh_demag_field_for_magnetization(")
                && api.contains("delta_m,")
                && !api.contains("perturbed_demag[index] - baseline_demag[index]"),
            "native FEM C ABI implementation must apply direct H_demag(delta_m), not finite-difference demag tangent"
        );
        let backend_state_io = source_block(
            source,
            "pub fn copy_field(",
            "\n    pub fn snapshot_step_stats(",
        );
        assert!(
            backend_state_io.contains("pub fn apply_demag_tangent(")
                && backend_state_io.contains("ffi::fullmag_fem_backend_apply_demag_tangent_f64("),
            "Rust native FEM backend wrapper must expose the demag tangent provider bridge"
        );
    }

    #[test]
    fn native_fem_backend_exposes_demag_tangent_potential_bridge() {
        let source = include_str!("native_fem.rs");
        let state_io = include_str!("../../../backends/fem/cpu/mfem/runtime/state_io.cpp");
        let solve_source =
            include_str!("../../../backends/fem/cpu/mfem/interactions/demag_poisson_solve.cpp");

        assert!(
            state_io.contains("copy_demag_phi_observable_f64")
                && state_io.contains("FULLMAG_FEM_OBSERVABLE_DEMAG_PHI")
                && state_io.contains("gf_potential"),
            "native state I/O must expose the MFEM scalar demag potential observable"
        );
        assert!(
            solve_source.contains("gf_potential_pbc->SetFromTrueDofs(*full_solution)")
                && solve_source.contains("gf_potential->SetFromTrueDofs(*solved_solution)"),
            "fresh Poisson demag solves must leave gf_potential containing the solved scalar potential"
        );
        assert!(
            source.contains("pub fn copy_demag_phi(")
                && source.contains("ffi::fullmag_fem_observable::FULLMAG_FEM_OBSERVABLE_DEMAG_PHI"),
            "Rust native FEM backend wrapper must expose scalar demag potential copying"
        );
        assert!(
            source.contains("pub fn apply_demag_tangent_with_potential(")
                && source.contains("ffi::fullmag_fem_backend_apply_demag_tangent_with_potential_f64(")
                && !source.contains("let delta_h_demag = self.apply_demag_tangent(delta_m)?"),
            "Rust native FEM backend wrapper must request H_demag(delta_m) and scalar potential through one coherent native ABI"
        );
    }

    #[test]
    fn native_fem_torque_preview_uses_native_observable() {
        let source = include_str!("native_fem.rs");
        let start = source.find("pub fn copy_torque(").expect("copy_torque");
        let rest = &source[start..];
        let end = rest
            .find("\n    pub fn copy_h_ani(")
            .expect("copy_torque end");
        let body = &rest[..end];

        assert!(
            body.contains("FULLMAG_FEM_OBSERVABLE_TORQUE"),
            "copy_torque must request the native torque observable"
        );
        assert!(
            !body.contains("self.copy_m("),
            "copy_torque must not copy full m into Rust"
        );
        assert!(
            !body.contains("self.copy_h_eff("),
            "copy_torque must not copy full H_eff into Rust"
        );
        assert!(
            !body.contains("compute_torque_field("),
            "copy_torque must not rebuild torque from full Rust-side fields"
        );
    }

    #[test]
    fn native_fem_runner_step_total_covers_full_ffi_call_wall_time() {
        let source = include_str!("native_fem.rs");

        for (function_name, end_marker) in [
            ("pub fn step_interruptible(", "\n    #[allow(dead_code)]"),
            ("pub fn relax_step(", "\n    pub fn copy_field("),
        ] {
            let start = source
                .find(function_name)
                .expect("native FEM step function");
            let rest = &source[start..];
            let end = rest.find(end_marker).expect("native FEM step function end");
            let body = &rest[..end];

            assert!(
                body.contains("let ffi_wall_start = std::time::Instant::now();"),
                "{function_name} must measure the whole native FFI step call"
            );
            assert!(
                body.contains("wall_time_ns: stats.wall_time_ns.max(ffi_wall_time_ns),"),
                "{function_name} total wall time must include unprofiled native FFI work"
            );
        }
    }

    #[test]
    fn native_fem_periodic_exchange_only_matches_cpu_reference_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!(
                "skipping native FEM periodic parity test: backend was built without MFEM; rebuild with FULLMAG_USE_MFEM_STACK=ON on an MFEM host"
            );
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.mesh.periodic_boundary_pairs = vec![MeshPeriodicBoundaryPairIR {
            pair_id: "x_periodic".to_string(),
            source_marker: Some("x_min".to_string()),
            destination_marker: Some("x_max".to_string()),
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        plan.mesh.periodic_node_pairs = vec![MeshPeriodicNodePairIR {
            pair_id: "x_periodic".to_string(),
            node_a: 2,
            node_b: 4,
        }];

        let (mut expected_m, mut expected_h_ex, mut expected_h_eff, expected_report) =
            cpu_reference_single_step(&plan);

        // Apply periodic boundary projection to expected reference:
        // Node 4 <- Node 2
        expected_m[4] = expected_m[2];
        expected_h_ex[4] = expected_h_ex[2];
        expected_h_eff[4] = expected_h_eff[2];

        let mut backend = NativeFemBackend::create(&plan).expect("native periodic fem create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native periodic exchange-only fem step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(plan.mesh.nodes.len()).expect("copy H_ex");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy H_eff");

        assert_vector_field_close("periodic m", &actual_m, &expected_m, 5e-8, 1e-6);
        assert_vector_field_close("periodic H_ex", &actual_h_ex, &expected_h_ex, 5e-8, 1e-6);
        assert_vector_field_close("periodic H_eff", &actual_h_eff, &expected_h_eff, 5e-8, 1e-6);
        assert_vector_field_close(
            "periodic pair m",
            &actual_m[2..3],
            &actual_m[4..5],
            1e-12,
            1e-12,
        );
        assert_vector_field_close(
            "periodic pair H_ex",
            &actual_h_ex[2..3],
            &actual_h_ex[4..5],
            1e-12,
            1e-6,
        );

        assert_scalar_close(
            "periodic time_seconds",
            stats.time,
            expected_report.time_seconds,
            1e-12,
            1e-18,
        );
        assert_scalar_close(
            "periodic exchange_energy_joules",
            stats.e_ex,
            expected_report.exchange_energy_joules,
            5e-8,
            1e-18,
        );
    }

    #[test]
    fn native_fem_periodic_consistent_mass_exchange_steps_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!(
                "skipping native FEM periodic consistent-mass test: backend was built without MFEM; rebuild with FULLMAG_USE_MFEM_STACK=ON on an MFEM host"
            );
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.use_consistent_mass = Some(true);
        plan.mesh.periodic_boundary_pairs = vec![MeshPeriodicBoundaryPairIR {
            pair_id: "x_periodic".to_string(),
            source_marker: Some("x_min".to_string()),
            destination_marker: Some("x_max".to_string()),
            marker_a: 1,
            marker_b: 2,
            translation: Some([1.0, 0.0, 0.0]),
            tolerance: Some(1e-12),
            axis_hint: Some("x".to_string()),
            orientation: None,
            pairing_policy: None,
        }];
        plan.mesh.periodic_node_pairs = vec![MeshPeriodicNodePairIR {
            pair_id: "x_periodic".to_string(),
            node_a: 2,
            node_b: 4,
        }];

        let mut backend =
            NativeFemBackend::create(&plan).expect("native periodic consistent fem create");
        let _stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native periodic consistent-mass exchange step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(plan.mesh.nodes.len()).expect("copy H_ex");

        assert_vector_field_close(
            "periodic consistent pair m",
            &actual_m[2..3],
            &actual_m[4..5],
            1e-12,
            1e-12,
        );
        assert_vector_field_close(
            "periodic consistent pair H_ex",
            &actual_h_ex[2..3],
            &actual_h_ex[4..5],
            1e-12,
            1e-6,
        );
    }

    #[test]
    fn native_fem_zhang_li_step_matches_cpu_reference_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!("skipping native FEM Zhang-Li parity test: MFEM stack unavailable");
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.current_density = Some([8.0e10, 0.0, 0.0]);
        plan.stt_degree = Some(0.55);
        plan.stt_beta = Some(0.08);

        let (expected_m, _, expected_h_eff, expected_report) = cpu_reference_single_step(&plan);
        let mut backend = NativeFemBackend::create(&plan).expect("native fem create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native zhang-li fem step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy H_eff");

        assert_vector_field_close("m", &actual_m, &expected_m, 5e-8, 1e-10);
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_h_eff, 5e-8, 1e-6);
        assert_scalar_close(
            "max_rhs_amplitude",
            stats.max_dm_dt,
            expected_report.max_rhs_amplitude,
            5e-8,
            1e-9,
        );
    }

    #[test]
    fn native_fem_prescribed_sot_step_matches_independent_si_reference_when_mfem_stack_is_available(
    ) {
        if !is_cpu_available() {
            eprintln!("skipping native FEM prescribed-SOT parity test: MFEM stack unavailable");
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.external_field = None;
        plan.mfem_device_string = Some("cpu".to_string());
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: Some(1.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.02),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 }),
            sot_drive: None,
        });

        let (expected_m, expected_max_rhs) = canonical_prescribed_sot_heun_reference(&plan);
        let (reference_m, _, reference_h_eff, reference_report) = cpu_reference_single_step(&plan);
        assert_vector_field_close(
            "independent oracle versus FEM Rust reference m",
            &reference_m,
            &expected_m,
            1e-12,
            1e-14,
        );
        assert_scalar_close(
            "independent oracle versus FEM Rust reference max_rhs",
            reference_report.max_rhs_amplitude,
            expected_max_rhs,
            1e-12,
            1e-9,
        );

        let mut backend =
            NativeFemBackend::create(&plan).expect("native FEM prescribed-SOT create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native prescribed-SOT FEM step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy SOT m");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy SOT H_eff");

        assert_vector_field_close("prescribed SOT m", &actual_m, &expected_m, 5e-8, 1e-10);
        assert_vector_field_close(
            "prescribed SOT H_eff",
            &actual_h_eff,
            &reference_h_eff,
            5e-8,
            1e-6,
        );
        assert_scalar_close(
            "prescribed SOT max_rhs_amplitude",
            stats.max_dm_dt,
            expected_max_rhs,
            5e-8,
            1e-9,
        );
    }

    #[test]
    fn native_fem_prescribed_sot_gpu_step_matches_independent_si_reference_when_mfem_stack_is_available(
    ) {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.external_field = None;
        plan.mfem_device_string = Some("cuda".to_string());
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: Some(1.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.02),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 1.0 }),
            sot_drive: None,
        });

        let (expected_m, expected_max_rhs) = canonical_prescribed_sot_heun_reference(&plan);
        let (_, _, reference_h_eff, _) = cpu_reference_single_step(&plan);
        let mut backend =
            NativeFemBackend::create(&plan).expect("native FEM GPU prescribed-SOT create");
        let device_name = backend.device_info().expect("GPU SOT device info").name;
        assert!(
            device_name.contains("cuda")
                || device_name.contains("NVIDIA")
                || device_name.contains("GeForce")
                || device_name.contains("RTX"),
            "prescribed-SOT GPU test resolved unexpected device: {device_name}"
        );
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native prescribed-SOT GPU step");
        let actual_m = backend
            .copy_m(plan.mesh.nodes.len())
            .expect("copy GPU SOT m");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy GPU SOT H_eff");

        assert_vector_field_close("prescribed SOT GPU m", &actual_m, &expected_m, 5e-7, 1e-10);
        assert_vector_field_close(
            "prescribed SOT GPU H_eff",
            &actual_h_eff,
            &reference_h_eff,
            5e-7,
            1e-6,
        );
        assert_scalar_close(
            "prescribed SOT GPU max_rhs_amplitude",
            stats.max_dm_dt,
            expected_max_rhs,
            5e-7,
            1e-9,
        );
    }

    fn make_stage_time_prescribed_sot_plan(device: &str) -> FemPlanIR {
        let mut plan = make_exchange_only_plan();
        plan.external_field = None;
        plan.mfem_device_string = Some(device.to_string());
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: Some(1.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.02),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Sinusoidal {
                amplitude: 0.5,
                frequency_hz: 1.0e12,
                phase_rad: 0.0,
                offset: 1.0,
            }),
            sot_drive: None,
        });
        plan
    }

    fn assert_native_stage_time_prescribed_sot_step(plan: &FemPlanIR, label: &str) {
        let (expected_m, expected_max_rhs) = canonical_prescribed_sot_heun_reference(plan);
        let expected_h_eff = vec![[0.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        let mut backend = NativeFemBackend::create(plan)
            .unwrap_or_else(|error| panic!("{label} native FEM stage-time SOT create: {error}"));
        let mut stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .unwrap_or_else(|error| panic!("{label} native FEM stage-time SOT step: {error}"));
        let actual_m = backend
            .copy_m(plan.mesh.nodes.len())
            .expect("copy stage-time SOT m");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy stage-time SOT H_eff");
        let observed = backend.copy_field(
            fem_preview_observable("torque_sot").expect("SOT observable"),
            plan.mesh.nodes.len(),
        ).expect("accepted SOT field");
        let expected = actual_m.iter().map(|&m| {
            canonical_prescribed_sot_rhs_reference_at_time(plan, m, stats.time)
        }).collect::<Vec<_>>();
        assert_vector_field_close("accepted SOT field", &observed, &expected, 5e-7, 1e-8);
        backend.sample_direct_spin_torque(plan, &mut stats).expect("SOT scalar observation");
        let sample = stats.direct_spin_torque.expect("SOT scalar sample");
        let peak = expected.iter().map(|[x, y, z]| x.hypot(*y).hypot(*z)).fold(0.0, f64::max);
        assert_scalar_close("accepted peak SOT", sample.max_sot_per_s.unwrap(), peak, 5e-7, 1e-8);
        assert_eq!(sample.max_stt_per_s, None);
        let expected_current = 1.0e11 * (1.0 + 0.5 * (2.0 * std::f64::consts::PI * 1.0e12 * stats.time).sin());
        assert_scalar_close(
            "accepted prescribed current density",
            sample.prescribed_sot_current_density_am2.unwrap(),
            expected_current,
            1e-12,
            1e-8,
        );
        assert_vector_field_close(
            &format!("{label} stage-time SOT m"),
            &actual_m,
            &expected_m,
            5e-7,
            1e-10,
        );
        assert_vector_field_close(
            &format!("{label} stage-time SOT H_eff"),
            &actual_h_eff,
            &expected_h_eff,
            5e-7,
            1e-6,
        );
        assert_scalar_close(
            &format!("{label} stage-time SOT max_rhs_amplitude"),
            stats.max_dm_dt,
            expected_max_rhs,
            5e-7,
            1e-9,
        );
    }

    #[test]
    fn native_fem_prescribed_sot_stage_time_envelope_matches_si_reference_on_cpu() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM stage-time SOT CPU test: MFEM stack unavailable");
            return;
        }
        let plan = make_stage_time_prescribed_sot_plan("cpu");
        assert_native_stage_time_prescribed_sot_step(&plan, "CPU");
    }

    #[test]
    fn native_fem_prescribed_sot_stage_time_envelope_matches_si_reference_on_gpu() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }
        let plan = make_stage_time_prescribed_sot_plan("cuda");
        assert_native_stage_time_prescribed_sot_step(&plan, "GPU");
    }

    fn make_pulse_prescribed_sot_plan(device: &str) -> FemPlanIR {
        let mut plan = make_exchange_only_plan();
        plan.external_field = None;
        plan.mfem_device_string = Some(device.to_string());
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: Some(1.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.02),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Pulse {
                amplitude: 1.0,
                t_on_s: 1.0e-13,
                t_off_s: 2.0e-13,
            }),
            sot_drive: None,
        });
        plan
    }

    fn assert_native_pulse_event_alignment(plan: &FemPlanIR, label: &str) {
        let mut backend = NativeFemBackend::create(plan)
            .unwrap_or_else(|error| panic!("{label} native FEM pulse SOT create: {error}"));
        let first = backend
            .step(2.5e-13)
            .unwrap_or_else(|error| panic!("{label} first event-aligned FEM SOT step: {error}"));
        assert!(
            (first.dt - 1.0e-13).abs() < 1.0e-25,
            "{label} pulse t_on clipped dt: {}",
            first.dt
        );
        assert!(
            (first.time - 1.0e-13).abs() < 1.0e-25,
            "{label} pulse t_on clipped time: {}",
            first.time
        );

        let second = backend
            .step(2.5e-13)
            .unwrap_or_else(|error| panic!("{label} second event-aligned FEM SOT step: {error}"));
        assert!(
            (second.dt - 1.0e-13).abs() < 1.0e-25,
            "{label} pulse t_off clipped dt: {}",
            second.dt
        );
        assert!(
            (second.time - 2.0e-13).abs() < 1.0e-25,
            "{label} pulse t_off clipped time: {}",
            second.time
        );

        let third = backend
            .step(2.5e-13)
            .unwrap_or_else(|error| panic!("{label} post-pulse FEM SOT step: {error}"));
        assert!(
            (third.dt - 2.5e-13).abs() < 1.0e-25,
            "{label} post-pulse dt remains requested: {}",
            third.dt
        );
        assert!(
            (third.time - 4.5e-13).abs() < 1.0e-25,
            "{label} post-pulse time advances: {}",
            third.time
        );
    }

    #[test]
    fn native_fem_prescribed_sot_pulse_clips_steps_at_envelope_knots() {
        if !is_cpu_available() {
            eprintln!("skipping native FEM SOT event-alignment test: MFEM stack unavailable");
            return;
        }
        let plan = make_pulse_prescribed_sot_plan("cpu");
        assert_native_pulse_event_alignment(&plan, "CPU");
    }

    #[test]
    fn native_fem_prescribed_sot_pulse_clips_steps_at_envelope_knots_on_gpu() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }
        let plan = make_pulse_prescribed_sot_plan("cuda");
        assert_native_pulse_event_alignment(&plan, "GPU");
    }

    #[test]
    fn managed_openmpi_defaults_use_isolated_single_rank_launch() {
        let source = include_str!("native_fem.rs");
        let prod_source = source
            .split("\nmod tests {")
            .next()
            .expect("production native_fem source before mod tests");

        assert!(
            !prod_source.contains("std::env::set_var")
                && !prod_source.contains("std::env::remove_var"),
            "production native_fem.rs must not mutate process-global env via std::env::set_var/remove_var"
        );
        assert!(
            prod_source.contains("ffi::fullmag_fem_configure_managed_openmpi_v1("),
            "managed OpenMPI configuration must pass explicit defaults across the native C ABI"
        );

        let unique = format!(
            "fullmag_openmpi_defaults_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let ompi_help = root.join("openmpi/share/openmpi/help-mpi-runtime.txt");
        let pmix_help = root.join("lib/pmix2/share/pmix/help-pmix-runtime.txt");
        std::fs::create_dir_all(ompi_help.parent().expect("ompi parent"))
            .expect("create fake openmpi dir");
        std::fs::create_dir_all(pmix_help.parent().expect("pmix parent"))
            .expect("create fake pmix dir");
        std::fs::write(&ompi_help, "ok").expect("write ompi sentinel");
        std::fs::write(&pmix_help, "ok").expect("write pmix sentinel");

        let defaults: std::collections::BTreeMap<&'static str, String> =
            super::managed_openmpi_defaults_for_root(&root, |_| false)
                .into_iter()
                .collect();
        assert_eq!(defaults.get("OMPI_MCA_ess").map(String::as_str), Some("singleton"));
        assert_eq!(defaults.get("OMPI_MCA_plm").map(String::as_str), Some("isolated"));
        assert_eq!(defaults.get("OMPI_MCA_pmix").map(String::as_str), Some("isolated"));
        assert_eq!(defaults.get("OMPI_MCA_ras").map(String::as_str), Some("simulator"));
        assert_eq!(defaults.get("OMPI_MCA_rmaps").map(String::as_str), Some("seq"));
        assert_eq!(defaults.get("OMPI_MCA_routed").map(String::as_str), Some("direct"));
        assert_eq!(defaults.get("OMPI_MCA_oob").map(String::as_str), Some("tcp"));
        assert_eq!(
            defaults.get("OMPI_MCA_oob_tcp_if_include").map(String::as_str),
            Some("lo")
        );
        assert_eq!(
            defaults.get("PMIX_MCA_ptl_tcp_if_include").map(String::as_str),
            Some("lo")
        );

        let overridden: std::collections::BTreeMap<&'static str, String> =
            super::managed_openmpi_defaults_for_root(&root, |key| {
                matches!(
                    key,
                    "OMPI_MCA_ess" | "OMPI_MCA_oob_tcp_if_exclude" | "PMIX_MCA_ptl_tcp_if_exclude"
                )
            })
            .into_iter()
            .collect();
        assert!(!overridden.contains_key("OMPI_MCA_ess"));
        assert!(!overridden.contains_key("OMPI_MCA_oob_tcp_if_include"));
        assert!(!overridden.contains_key("PMIX_MCA_ptl_tcp_if_include"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn native_fem_gpu_h_ant_preview_uses_cheap_current_time_abi() {
        let gpu_preview = include_str!("interactive_runtime/fem/gpu.rs");
        let header = include_str!("../../../native/include/fullmag_fem.h");
        let api = include_str!("../../../backends/fem/src/api.cpp");

        assert!(
            header.contains("fullmag_fem_backend_current_time(")
                && api.contains("int fullmag_fem_backend_current_time(")
                && api.contains("*out_time_seconds = handle->context.state.current_time;"),
            "native FEM C ABI must expose a zero-sync host current_time getter"
        );
        let preview_block = source_block(
            gpu_preview,
            "pub(crate) fn snapshot_preview(",
            "\n    pub(crate) fn snapshot_step_stats(",
        );
        assert!(
            preview_block.contains("self.backend.current_time()?")
                && !preview_block.contains("snapshot_step_stats"),
            "FEM GPU live H_ant preview must read scalar current_time instead of snapshot_step_stats"
        );
    }

    #[test]
    fn native_fem_slonczewski_step_matches_independent_si_reference_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!("skipping native FEM Slonczewski parity test: MFEM stack unavailable");
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.enable_exchange = true;
        plan.external_field = None;
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.stt_thickness = Some(1.0e-9);
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "slonczewski.fullmag.v2".to_string(),
            operator_version: None,
            realization_version: Some("slonczewski_thin_layer_homogenized.v1".to_string()),
            target: None,
            stack_normal: Some([0.0, 0.0, 1.0]),
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_envelope: None,
            sot_drive: None,
        });
        assert_eq!(
            plan.spin_torque_contract
                .as_ref()
                .map(|contract| contract.formula_version.as_str()),
            Some("slonczewski.fullmag.v2"),
            "this parity fixture must exercise the canonical Slonczewski v2 contract"
        );
        plan.current_density = Some([0.0, 0.0, 1.4e11]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);

        let (expected_m, expected_max_rhs) = canonical_slonczewski_heun_reference(&plan);
        let (reference_m, _, _, reference_report) = cpu_reference_single_step(&plan);
        assert_vector_field_close(
            "independent oracle versus FEM Rust reference m",
            &reference_m,
            &expected_m,
            1e-12,
            1e-14,
        );
        assert_scalar_close(
            "independent oracle versus FEM Rust reference max_rhs",
            reference_report.max_rhs_amplitude,
            expected_max_rhs,
            1e-12,
            1e-9,
        );
        let expected_h_eff = vec![[0.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        let mut backend = NativeFemBackend::create(&plan).expect("native fem create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native slonczewski fem step");
        let actual_m = backend.copy_m(plan.mesh.nodes.len()).expect("copy m");
        let actual_h_eff = backend
            .copy_h_eff(plan.mesh.nodes.len())
            .expect("copy H_eff");

        assert_vector_field_close("m", &actual_m, &expected_m, 5e-8, 1e-10);
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_h_eff, 5e-8, 1e-6);
        assert_scalar_close(
            "max_rhs_amplitude",
            stats.max_dm_dt,
            expected_max_rhs,
            5e-8,
            1e-9,
        );
    }

    #[test]
    fn native_fem_slonczewski_matches_fdm_reference_in_common_limit_when_mfem_stack_is_available() {
        if !is_gpu_available() {
            eprintln!("skipping FEM↔FDM common-limit test: MFEM stack unavailable");
            return;
        }

        let mut fem_plan = make_exchange_only_plan();
        fem_plan.external_field = None;
        fem_plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; fem_plan.mesh.nodes.len()];
        fem_plan.stt_thickness = Some(1.0e-9);
        fem_plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "slonczewski.fullmag.v2".to_string(),
            operator_version: None,
            realization_version: Some("slonczewski_thin_layer_homogenized.v1".to_string()),
            target: None,
            stack_normal: Some([0.0, 0.0, 1.0]),
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_envelope: None,
            sot_drive: None,
        });
        fem_plan.current_density = Some([0.0, 0.0, 1.4e11]);
        fem_plan.stt_degree = Some(0.62);
        fem_plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        fem_plan.stt_lambda = Some(1.8);
        fem_plan.stt_epsilon_prime = Some(0.03);
        let dt = fem_plan
            .fixed_timestep
            .expect("common-limit fixed timestep");

        let mut fdm_plan = fullmag_ir::FdmPlanIR::default();
        fdm_plan.grid = fullmag_ir::GridDimensions { cells: [1, 1, 1] };
        fdm_plan.cell_size = [1.0e-9, 1.0e-9, 1.0e-9];
        fdm_plan.region_mask = vec![1];
        fdm_plan.active_mask = Some(vec![true]);
        fdm_plan.grid_certificate = Some(
            fullmag_ir::FdmGridCertificateIR::new_with_masks(
                fdm_plan.origin_m,
                fdm_plan.grid.cells,
                fdm_plan.cell_size,
                1,
                fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
                fdm_plan.active_mask.as_deref(),
                &fdm_plan.region_mask,
            )
            .expect("FDM common-limit grid certificate")
            .with_region_legend(vec![fullmag_ir::FdmRegionLegendEntryIR {
                numeric_id: 1,
                object_id: "common-limit".to_string(),
                region_id: "common-limit:core".to_string(),
                priority: 0,
            }]),
        );
        fdm_plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
        fdm_plan.material = fullmag_ir::FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.1,
            ..Default::default()
        };
        fdm_plan.enable_exchange = false;
        fdm_plan.enable_demag = false;
        fdm_plan.gyromagnetic_ratio = 2.211e5;
        fdm_plan.precision = fullmag_ir::ExecutionPrecision::Double;
        fdm_plan.exchange_bc = fullmag_ir::ExchangeBoundaryCondition::Neumann;
        fdm_plan.integrator = Some(fullmag_ir::IntegratorChoice::Heun);
        fdm_plan.fixed_timestep = Some(dt);
        fdm_plan.current_density = fem_plan.current_density;
        fdm_plan.stt_degree = fem_plan.stt_degree;
        fdm_plan.stt_spin_polarization = fem_plan.stt_spin_polarization;
        fdm_plan.stt_lambda = fem_plan.stt_lambda;
        fdm_plan.stt_epsilon_prime = fem_plan.stt_epsilon_prime;
        fdm_plan.stt_thickness = fem_plan.stt_thickness;
        fdm_plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        fdm_plan.slonczewski_stack_normal = Some([0.0, 0.0, 1.0]);
        fdm_plan.slonczewski_active_mask = Some(vec![true]);

        let fdm_run =
            crate::fdm::cpu::reference::execute_reference_fdm(&fdm_plan, dt, &[], None, None)
                .expect("FDM common-limit reference run");
        assert_eq!(
            fdm_run.result.final_magnetization.len(),
            1,
            "one-cell FDM common-limit reference must produce one magnetization"
        );
        let expected = fdm_run.result.final_magnetization[0];

        let mut fem_backend =
            NativeFemBackend::create(&fem_plan).expect("FEM common-limit native create");
        fem_backend.step(dt).expect("FEM common-limit native step");
        let actual = fem_backend
            .copy_m(fem_plan.mesh.nodes.len())
            .expect("FEM common-limit magnetization");
        for (node, value) in actual.iter().enumerate() {
            assert_scalar_close(
                &format!("FEM↔FDM common-limit m[{node}][0]"),
                value[0],
                expected[0],
                5e-8,
                1e-10,
            );
            assert_scalar_close(
                &format!("FEM↔FDM common-limit m[{node}][1]"),
                value[1],
                expected[1],
                5e-8,
                1e-10,
            );
            assert_scalar_close(
                &format!("FEM↔FDM common-limit m[{node}][2]"),
                value[2],
                expected[2],
                5e-8,
                1e-10,
            );
        }
    }

    #[test]
    fn native_fem_prescribed_sot_matches_fdm_reference_in_common_limit_when_mfem_stack_is_available(
    ) {
        if !is_cpu_available() {
            eprintln!("skipping FEM SOT↔FDM common-limit test: MFEM stack unavailable");
            return;
        }

        let mut fem_plan = make_exchange_only_plan();
        fem_plan.enable_exchange = false;
        fem_plan.external_field = None;
        fem_plan.mfem_device_string = Some("cpu".to_string());
        fem_plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; fem_plan.mesh.nodes.len()];
        fem_plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: None,
            active_element_mask: None,
            sot_current_density: Some(-4.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.03),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 }),
            sot_drive: None,
        });
        let dt = fem_plan
            .fixed_timestep
            .expect("SOT common-limit fixed timestep");

        let mut fdm_plan = fullmag_ir::FdmPlanIR::default();
        fdm_plan.grid = fullmag_ir::GridDimensions { cells: [1, 1, 1] };
        fdm_plan.cell_size = [1.0e-9, 1.0e-9, 1.0e-9];
        fdm_plan.region_mask = vec![1];
        fdm_plan.active_mask = Some(vec![true]);
        fdm_plan.grid_certificate = Some(
            fullmag_ir::FdmGridCertificateIR::new_with_masks(
                fdm_plan.origin_m,
                fdm_plan.grid.cells,
                fdm_plan.cell_size,
                1,
                fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
                fdm_plan.active_mask.as_deref(),
                &fdm_plan.region_mask,
            )
            .expect("FDM SOT common-limit grid certificate")
            .with_region_legend(vec![fullmag_ir::FdmRegionLegendEntryIR {
                numeric_id: 1,
                object_id: "common-limit".to_string(),
                region_id: "common-limit:core".to_string(),
                priority: 0,
            }]),
        );
        fdm_plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
        fdm_plan.material = fullmag_ir::FdmMaterialIR {
            name: "Py".to_string(),
            saturation_magnetisation: 800e3,
            exchange_stiffness: 13e-12,
            damping: 0.1,
            ..Default::default()
        };
        fdm_plan.enable_exchange = false;
        fdm_plan.enable_demag = false;
        fdm_plan.gyromagnetic_ratio = 2.211e5;
        fdm_plan.precision = fullmag_ir::ExecutionPrecision::Double;
        fdm_plan.exchange_bc = ExchangeBoundaryCondition::Neumann;
        fdm_plan.integrator = Some(IntegratorChoice::Heun);
        fdm_plan.fixed_timestep = Some(dt);
        fdm_plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".to_string());
        fdm_plan.sot_current_density = Some(-4.0e11);
        fdm_plan.sot_xi_dl = Some(0.12);
        fdm_plan.sot_xi_fl = Some(-0.03);
        fdm_plan.sot_sigma = Some([0.0, 1.0, 0.0]);
        fdm_plan.sot_thickness = Some(1.5e-9);
        fdm_plan.sot_envelope = Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 });
        fdm_plan.sot_target = Some(fullmag_ir::RegionRefIR {
            object_id: "common-limit".to_string(),
            region_id: None,
        });
        fdm_plan.sot_active_mask = Some(vec![true]);
        fdm_plan.sot_drive = Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
            current_density_apm2: -4.0e11,
            sigma_hat: [0.0, 1.0, 0.0],
            envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 0.25 }),
        });

        let fdm_run =
            crate::fdm::cpu::reference::execute_reference_fdm(&fdm_plan, dt, &[], None, None)
                .expect("FDM SOT common-limit reference run");
        assert_eq!(
            fdm_run.result.final_magnetization.len(),
            1,
            "one-cell FDM SOT common-limit reference must produce one magnetization"
        );
        let expected = fdm_run.result.final_magnetization[0];

        let mut fem_backend =
            NativeFemBackend::create(&fem_plan).expect("FEM SOT common-limit native create");
        fem_backend
            .step(dt)
            .expect("FEM SOT common-limit native step");
        let actual = fem_backend
            .copy_m(fem_plan.mesh.nodes.len())
            .expect("FEM SOT common-limit magnetization");
        for (node, value) in actual.iter().enumerate() {
            assert_scalar_close(
                &format!("FEM SOT↔FDM common-limit m[{node}][0]"),
                value[0],
                expected[0],
                5e-8,
                1e-10,
            );
            assert_scalar_close(
                &format!("FEM SOT↔FDM common-limit m[{node}][1]"),
                value[1],
                expected[1],
                5e-8,
                1e-10,
            );
            assert_scalar_close(
                &format!("FEM SOT↔FDM common-limit m[{node}][2]"),
                value[2],
                expected[2],
                5e-8,
                1e-10,
            );
        }
    }

    #[test]
    fn native_fem_prescribed_sot_fixed_trajectory_cpu_gpu_parity_when_mfem_stack_is_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.external_field = None;
        plan.fixed_timestep = Some(1.0e-15);
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; plan.mesh.nodes.len()];
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "prescribed_sot.fullmag.v1".to_string(),
            operator_version: None,
            realization_version: None,
            target: None,
            stack_normal: None,
            lande_g: None,
            active_node_mask: Some(vec![true, true, false, true, true]),
            active_element_mask: None,
            sot_current_density: Some(1.0e11),
            sot_xi_dl: Some(0.12),
            sot_xi_fl: Some(-0.02),
            sot_sigma: Some([0.0, 1.0, 0.0]),
            sot_thickness: Some(1.5e-9),
            sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 1.0 }),
            sot_drive: None,
        });

        let cpu_plan = native_plan_for_device(&plan, "cpu");
        let gpu_plan = native_plan_for_device(&plan, "cuda");
        assert_same_parity_mesh(&cpu_plan, &gpu_plan);
        let dt = plan.fixed_timestep.expect("fixed SOT trajectory timestep");
        let mut cpu = NativeFemBackend::create(&cpu_plan).expect("native FEM SOT CPU create");
        let mut gpu = NativeFemBackend::create(&gpu_plan).expect("native FEM SOT GPU create");

        for step in 1..=8 {
            let cpu_stats = cpu.step(dt).expect("native FEM SOT CPU trajectory step");
            let gpu_stats = gpu.step(dt).expect("native FEM SOT GPU trajectory step");
            let cpu_m = cpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy FEM SOT CPU trajectory m");
            let gpu_m = gpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy FEM SOT GPU trajectory m");
            assert_vector_field_parity(
                &format!("prescribed SOT FEM CPU/GPU trajectory step {step}"),
                &cpu_m,
                &gpu_m,
                5e-7,
                1e-10,
            );
            assert_scalar_close(
                &format!("prescribed SOT CPU/GPU time step {step}"),
                cpu_stats.time,
                gpu_stats.time,
                5e-7,
                1e-24,
            );
            assert_scalar_close(
                &format!("prescribed SOT CPU/GPU max_rhs step {step}"),
                cpu_stats.max_dm_dt,
                gpu_stats.max_dm_dt,
                5e-7,
                1e-9,
            );
        }
    }

    #[test]
    fn native_fem_prescribed_sot_cpu_gpu_integrator_parity_when_mfem_stack_is_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        for integrator in [
            IntegratorChoice::Heun,
            IntegratorChoice::Rk4,
            IntegratorChoice::Rk23,
            IntegratorChoice::Rk45,
        ] {
            let mut plan = make_exchange_only_plan();
            plan.external_field = None;
            plan.fixed_timestep = Some(1.0e-15);
            plan.integrator = Some(integrator);
            plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
                formula_version: "prescribed_sot.fullmag.v1".to_string(),
                operator_version: None,
                realization_version: None,
                target: None,
                stack_normal: None,
                lande_g: None,
                active_node_mask: Some(vec![true, true, false, true, true]),
                active_element_mask: None,
                sot_current_density: Some(1.0e11),
                sot_xi_dl: Some(0.12),
                sot_xi_fl: Some(-0.02),
                sot_sigma: Some([0.0, 1.0, 0.0]),
                sot_thickness: Some(1.5e-9),
                sot_envelope: Some(fullmag_ir::TimeEnvelopeIR::Constant { value: 1.0 }),
                sot_drive: None,
            });

            let cpu_plan = native_plan_for_device(&plan, "cpu");
            let gpu_plan = native_plan_for_device(&plan, "cuda");
            assert_same_parity_mesh(&cpu_plan, &gpu_plan);
            let dt = plan.fixed_timestep.expect("fixed SOT integrator timestep");
            let mut cpu = NativeFemBackend::create(&cpu_plan).unwrap_or_else(|error| {
                panic!("native FEM SOT CPU {integrator:?} create: {error}")
            });
            let mut gpu = NativeFemBackend::create(&gpu_plan).unwrap_or_else(|error| {
                panic!("native FEM SOT GPU {integrator:?} create: {error}")
            });
            let cpu_stats = cpu
                .step(dt)
                .unwrap_or_else(|error| panic!("native FEM SOT CPU {integrator:?} step: {error}"));
            let gpu_stats = gpu
                .step(dt)
                .unwrap_or_else(|error| panic!("native FEM SOT GPU {integrator:?} step: {error}"));
            let cpu_m = cpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy FEM SOT integrator CPU m");
            let gpu_m = gpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy FEM SOT integrator GPU m");
            assert_vector_field_parity(
                &format!("prescribed SOT {integrator:?} CPU/GPU m"),
                &cpu_m,
                &gpu_m,
                5e-7,
                1e-10,
            );
            assert_scalar_close(
                &format!("prescribed SOT {integrator:?} CPU/GPU max_rhs"),
                cpu_stats.max_dm_dt,
                gpu_stats.max_dm_dt,
                5e-7,
                1e-9,
            );
            if matches!(integrator, IntegratorChoice::Rk23 | IntegratorChoice::Rk45) {
                assert!(
                    (cpu_stats.rhs_evals as i64 - gpu_stats.rhs_evals as i64).abs() <= 1,
                    "prescribed SOT {integrator:?} CPU/GPU embedded RHS count mismatch: cpu={}, gpu={}",
                    cpu_stats.rhs_evals,
                    gpu_stats.rhs_evals
                );
            } else {
                assert_eq!(
                    cpu_stats.rhs_evals, gpu_stats.rhs_evals,
                    "prescribed SOT {integrator:?} CPU/GPU RHS count mismatch"
                );
            }
        }
    }

    #[test]
    fn native_fem_canonical_slonczewski_fixed_trajectory_parity_when_mfem_stack_is_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.enable_exchange = true;
        plan.external_field = None;
        plan.fixed_timestep = Some(1.0e-15);
        plan.current_density = Some([1.4e11, 0.0, 0.0]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);
        plan.stt_thickness = Some(1.0e-9);
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "slonczewski.fullmag.v2".to_string(),
            operator_version: None,
            realization_version: Some("slonczewski_thin_layer_homogenized.v1".to_string()),
            target: None,
            stack_normal: Some([2.0, 0.0, 0.0]),
            lande_g: None,
            active_node_mask: Some(vec![true, true, false, true, true]),
            active_element_mask: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_envelope: None,
            sot_drive: None,
        });

        let cpu_plan = native_plan_for_device(&plan, "cpu");
        let gpu_plan = native_plan_for_device(&plan, "cuda");
        assert_same_parity_mesh(&cpu_plan, &gpu_plan);
        let dt = plan.fixed_timestep.expect("fixed timestep");
        let mut cpu = NativeFemBackend::create(&cpu_plan).expect("native FEM canonical CPU create");
        let mut gpu = NativeFemBackend::create(&gpu_plan).expect("native FEM canonical GPU create");

        for step in 1..=8 {
            cpu.step(dt)
                .expect("native FEM canonical CPU trajectory step");
            gpu.step(dt)
                .expect("native FEM canonical GPU trajectory step");
            let cpu_m = cpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy canonical CPU m");
            let gpu_m = gpu
                .copy_m(plan.mesh.nodes.len())
                .expect("copy canonical GPU m");
            assert_vector_field_close(
                &format!("canonical FEM Slonczewski trajectory step {step}"),
                &gpu_m,
                &cpu_m,
                5e-7,
                1e-10,
            );
        }
    }

    #[test]
    fn native_fem_canonical_slonczewski_has_bounded_current_scaling_when_mfem_stack_is_available() {
        if !native_cpu_gpu_parity_available(false) {
            return;
        }

        let mut plan = make_exchange_only_plan();
        plan.enable_exchange = true;
        plan.external_field = None;
        plan.fixed_timestep = Some(1.0e-15);
        plan.current_density = Some([0.0, 0.0, 0.0]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);
        plan.stt_thickness = Some(1.0e-9);
        plan.spin_torque_contract = Some(fullmag_ir::FemSpinTorquePlanIR {
            formula_version: "slonczewski.fullmag.v2".to_string(),
            operator_version: None,
            realization_version: Some("slonczewski_thin_layer_homogenized.v1".to_string()),
            target: None,
            stack_normal: Some([2.0, 0.0, 0.0]),
            lande_g: None,
            active_node_mask: Some(vec![true, true, false, true, true]),
            active_element_mask: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            sot_envelope: None,
            sot_drive: None,
        });

        let dt = plan.fixed_timestep.expect("fixed timestep");
        let initial = plan.initial_magnetization.clone();
        let run = |device: &str, current_scale: f64| -> Vec<[f64; 3]> {
            let mut scaled_plan = native_plan_for_device(&plan, device);
            scaled_plan.current_density = Some([2.4e13 * current_scale, 0.0, 0.0]);
            let mut backend = NativeFemBackend::create(&scaled_plan)
                .expect("native FEM Slonczewski current-scaling create");
            backend
                .step(dt)
                .expect("native FEM Slonczewski current-scaling step");
            backend
                .copy_m(scaled_plan.mesh.nodes.len())
                .expect("copy current-scaling magnetization")
        };

        for device in ["cpu", "cuda"] {
            let zero = run(device, 0.0);
            let half = run(device, 0.5);
            let one = run(device, 1.0);
            let double = run(device, 2.0);

            for (node, (m0, (((zero, half), one), double))) in initial
                .iter()
                .zip(
                    zero.iter()
                        .zip(half.iter())
                        .zip(one.iter())
                        .zip(double.iter()),
                )
                .enumerate()
            {
                let project_tangent = |state: &[f64; 3], reference: &[f64; 3]| {
                    let delta = [
                        state[0] - reference[0],
                        state[1] - reference[1],
                        state[2] - reference[2],
                    ];
                    let radial = delta[0] * m0[0] + delta[1] * m0[1] + delta[2] * m0[2];
                    [
                        delta[0] - radial * m0[0],
                        delta[1] - radial * m0[1],
                        delta[2] - radial * m0[2],
                    ]
                };
                let t_half = project_tangent(half, zero);
                let t_one = project_tangent(one, zero);
                let t_double = project_tangent(double, zero);
                let mut one_error_sq = 0.0;
                let mut double_error_sq = 0.0;
                let mut scale_sq: f64 = 1e-28;
                for component in 0..3 {
                    let one_error = t_one[component] - 2.0 * t_half[component];
                    let double_error = t_double[component] - 4.0 * t_half[component];
                    one_error_sq += one_error * one_error;
                    double_error_sq += double_error * double_error;
                    scale_sq = scale_sq
                        .max(t_half[component] * t_half[component])
                        .max(t_one[component] * t_one[component])
                        .max(t_double[component] * t_double[component]);
                }
                let scale = scale_sq.sqrt();
                assert!(
                    one_error_sq.sqrt() <= 5e-3 * scale,
                    "{device} Slonczewski tangential 1x response is not 2x 0.5x at node {node}: half={t_half:?} one={t_one:?}"
                );
                assert!(
                    double_error_sq.sqrt() <= 1e-2 * scale,
                    "{device} Slonczewski tangential 2x response is not 4x 0.5x at node {node}: half={t_half:?} double={t_double:?}"
                );
            }
        }
    }

    #[test]
    fn native_fem_external_lead_oersted_callback_advances_one_cpu_llg_step() {
        let plan = steady_transport::test_external_lead_stage_plan();
        let provider = StageOerstedProvider::from_plan(&plan)
            .expect("external-lead stage provider preflight")
            .expect("external-lead plan must request a stage provider");
        let mut backend = NativeFemBackend::create(&plan)
            .expect("native FEM external-lead callback backend create");
        backend
            .install_stage_oersted_provider(Box::new(provider))
            .expect("install external-lead Oersted callback");
        backend.begin_stage(0.0).expect("begin native FEM stage");

        let stats = backend
            .step(plan.fixed_timestep.expect("fixed timestep"))
            .expect("external-lead Oersted callback must advance one LLG step");
        assert!(stats.time.is_finite() && stats.time > 0.0);
        assert!(stats.max_torque_T.is_finite());
        let magnetization = backend
            .copy_m(plan.mesh.nodes.len())
            .expect("copy post-step magnetization");
        assert!(magnetization
            .iter()
            .flatten()
            .all(|component| component.is_finite()));

        let telemetry = backend
            .stage_oersted_telemetry()
            .expect("installed callback telemetry");
        assert_eq!(telemetry["policy"], "fem_stage_oersted_callback.v1");
        assert!(telemetry["begin_count"]
            .as_u64()
            .is_some_and(|count| count >= 1));
        assert!(telemetry["commit_count"]
            .as_u64()
            .is_some_and(|count| count >= 1));
        assert!(telemetry["evaluate_count"]
            .as_u64()
            .is_some_and(|count| count >= 1));
        assert!(telemetry["accepted_observation"]["field_sha256"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
    }

    #[test]
    fn llg_fem_snapshot_keeps_reciprocal_m2_observations_and_history_unchanged() {
        let plan = steady_transport::test_reciprocal_m2_oersted_stage_plan();
        let coupled = StageM2CoupledProvider::from_plan(&plan).unwrap().unwrap();
        let oersted = StageOerstedProvider::from_plan_with_coupled(&plan, Some(coupled.clone()))
            .unwrap().unwrap();
        let transport = StageTransportProvider::from_plan_with_coupled(&plan, Some(coupled))
            .unwrap().unwrap();
        let mut backend = NativeFemBackend::create(&plan).unwrap();
        backend.install_stage_oersted_provider(Box::new(oersted)).unwrap();
        backend.install_stage_transport_provider(Box::new(transport)).unwrap();
        backend.begin_stage(0.0).unwrap();
        for step in 0..=1 {
            let torque = backend.stage_transport_telemetry().unwrap();
            let field = backend.stage_oersted_telemetry().unwrap();
            let first = backend.snapshot_step_stats(plan.mesh.nodes.len()).unwrap();
            let second = backend.snapshot_step_stats(plan.mesh.nodes.len()).unwrap();
            assert_eq!(first.step, step);
            assert!(first.max_dm_dt.is_finite());
            assert!((second.max_dm_dt - first.max_dm_dt).abs() <= 1e-12 * first.max_dm_dt.max(1.0));
            assert_eq!(second.time, first.time);
            assert_eq!(backend.stage_transport_telemetry().unwrap(), torque);
            assert_eq!(backend.stage_oersted_telemetry().unwrap(), field);
            if step == 0 {
                backend.step(plan.fixed_timestep.unwrap()).unwrap();
            }
        }
    }

    #[test]
    fn native_fem_reciprocal_m2_shares_one_stage_solve_for_torque_and_oersted() {
        let plan = steady_transport::test_reciprocal_m2_oersted_stage_plan();
        let coupled = StageM2CoupledProvider::from_plan(&plan)
            .expect("combined FEM M2 provider preflight")
            .expect("combined FEM M2 plan must request the shared provider");
        let oersted = StageOerstedProvider::from_plan_with_coupled(&plan, Some(coupled.clone()))
            .expect("combined Oersted provider preflight")
            .expect("combined plan must request Oersted callback");
        let transport = StageTransportProvider::from_plan_with_coupled(&plan, Some(coupled))
            .expect("combined transport provider preflight")
            .expect("combined plan must request transport callback");
        let mut backend =
            NativeFemBackend::create(&plan).expect("combined FEM M2 callback backend create");
        backend
            .install_stage_oersted_provider(Box::new(oersted))
            .expect("install combined Oersted callback");
        backend
            .install_stage_transport_provider(Box::new(transport))
            .expect("install combined transport callback");
        backend
            .begin_stage(0.0)
            .expect("begin combined FEM M2 stage");

        let stats = backend
            .step(plan.fixed_timestep.expect("fixed timestep"))
            .expect("combined torque/Oersted callback must advance one LLG step");
        assert!(stats.time.is_finite() && stats.time > 0.0);
        assert!(stats.max_torque_T.is_finite());

        let oersted = backend
            .stage_oersted_telemetry()
            .expect("combined Oersted telemetry");
        let transport = backend
            .stage_transport_telemetry()
            .expect("combined transport telemetry");
        assert_eq!(oersted["policy"], "fem_stage_transport_oersted_callback.v1");
        assert_eq!(transport["policy"], oersted["policy"]);
        assert_eq!(
            transport["accepted_observation"]["source_state_revision"],
            oersted["accepted_observation"]["source_state_revision"]
        );
        assert_eq!(
            transport["accepted_observation"]["source_state_digest"],
            oersted["accepted_observation"]["source_view_identity_digest"]
        );
        let solve_count = oersted["shared_evaluator"]["solve_count"]
            .as_u64()
            .expect("shared solve count");
        let cache_hits = oersted["shared_evaluator"]["cache_hit_count"]
            .as_u64()
            .expect("shared cache-hit count");
        let stage_evaluations = oersted["evaluate_count"]
            .as_u64()
            .expect("Oersted evaluate count");
        assert!(solve_count >= 1);
        assert_eq!(solve_count, stage_evaluations);
        assert!(cache_hits >= stage_evaluations);
        assert_eq!(transport["shared_evaluator"], oersted["shared_evaluator"]);
        assert!(transport["accepted_observation"]["torque_l2_per_s"]
            .as_f64()
            .is_some_and(|value| value.is_finite() && value > 0.0));
        assert!(oersted["accepted_observation"]["field_sha256"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
    }

    #[test]
    fn native_fem_reciprocal_m2_rolls_back_both_callbacks_before_shared_retry() {
        let mut plan = steady_transport::test_reciprocal_m2_oersted_stage_plan();
        plan.integrator = Some(IntegratorChoice::Rk23);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-10,
            rtol: 1.0e-8,
            dt_initial: Some(1.0e-8),
            dt_min: 1.0e-16,
            dt_max: Some(1.0e-8),
            safety: 0.8,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: Some(1.0e-12),
            norm_tolerance: Some(1.0e-8),
        });
        let coupled = StageM2CoupledProvider::from_plan(&plan)
            .expect("adaptive combined FEM M2 provider preflight")
            .expect("adaptive combined plan must request the shared provider");
        let oersted = StageOerstedProvider::from_plan_with_coupled(&plan, Some(coupled.clone()))
            .expect("adaptive combined Oersted provider preflight")
            .expect("adaptive combined plan must request Oersted callback");
        let transport = StageTransportProvider::from_plan_with_coupled(&plan, Some(coupled))
            .expect("adaptive combined transport provider preflight")
            .expect("adaptive combined plan must request transport callback");
        let mut backend = NativeFemBackend::create(&plan)
            .expect("adaptive combined FEM M2 callback backend create");
        backend
            .install_stage_oersted_provider(Box::new(oersted))
            .expect("install adaptive combined Oersted callback");
        backend
            .install_stage_transport_provider(Box::new(transport))
            .expect("install adaptive combined transport callback");
        backend
            .begin_stage(0.0)
            .expect("begin adaptive combined FEM M2 stage");

        let stats = backend
            .step(1.0e-8)
            .expect("adaptive combined step must reject and then accept");
        assert!(stats.rejected_attempts >= 1, "{stats:?}");
        let oersted = backend
            .stage_oersted_telemetry()
            .expect("adaptive combined Oersted telemetry");
        let transport = backend
            .stage_transport_telemetry()
            .expect("adaptive combined transport telemetry");
        let rejected = u64::from(stats.rejected_attempts);
        assert_eq!(oersted["rollback_count"], rejected);
        assert_eq!(transport["rollback_count"], rejected);
        assert_eq!(oersted["commit_count"], 1);
        assert_eq!(transport["commit_count"], 1);
        assert_eq!(oersted["begin_count"], rejected + 1);
        assert_eq!(transport["begin_count"], rejected + 1);
        assert_eq!(
            transport["accepted_observation"]["source_state_revision"],
            oersted["accepted_observation"]["source_state_revision"]
        );
        assert_eq!(
            transport["accepted_observation"]["source_state_digest"],
            oersted["accepted_observation"]["source_view_identity_digest"]
        );
        let solve_count = oersted["shared_evaluator"]["solve_count"]
            .as_u64()
            .expect("adaptive shared solve count");
        let cache_hits = oersted["shared_evaluator"]["cache_hit_count"]
            .as_u64()
            .expect("adaptive shared cache-hit count");
        let oersted_evaluations = oersted["evaluate_count"]
            .as_u64()
            .expect("adaptive Oersted evaluate count");
        assert!(
            solve_count >= 1 && solve_count <= oersted_evaluations,
            "shared M2 evaluator should solve at least once and reuse cached evaluations across identical (m, t) stages (solve_count={solve_count}, oersted_evaluations={oersted_evaluations})"
        );
        assert!(cache_hits >= oersted_evaluations);
        assert_eq!(transport["shared_evaluator"], oersted["shared_evaluator"]);
    }

    #[test]
    fn native_fem_reciprocal_m2_shares_source_across_all_explicit_rk_integrators() {
        for (integrator, adaptive) in [
            (IntegratorChoice::Heun, false),
            (IntegratorChoice::Rk4, false),
            (IntegratorChoice::Rk23, true),
            (IntegratorChoice::Rk45, true),
        ] {
            let mut plan = steady_transport::test_reciprocal_m2_oersted_stage_plan();
            plan.integrator = Some(integrator);
            if adaptive {
                plan.fixed_timestep = None;
                plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
                    tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
                    atol: 1.0e-8,
                    rtol: 1.0e-5,
                    dt_initial: Some(1.0e-13),
                    dt_min: 1.0e-16,
                    dt_max: Some(1.0e-12),
                    safety: 0.9,
                    growth_limit: 2.0,
                    shrink_limit: 0.5,
                    max_spin_rotation: None,
                    norm_tolerance: None,
                });
            }
            let coupled = StageM2CoupledProvider::from_plan(&plan)
                .unwrap_or_else(|error| panic!("{integrator:?} shared preflight: {error:?}"))
                .unwrap_or_else(|| panic!("{integrator:?} did not request shared provider"));
            let oersted =
                StageOerstedProvider::from_plan_with_coupled(&plan, Some(coupled.clone()))
                    .unwrap_or_else(|error| panic!("{integrator:?} Oersted preflight: {error:?}"))
                    .unwrap_or_else(|| panic!("{integrator:?} did not request Oersted callback"));
            let transport = StageTransportProvider::from_plan_with_coupled(&plan, Some(coupled))
                .unwrap_or_else(|error| panic!("{integrator:?} transport preflight: {error:?}"))
                .unwrap_or_else(|| panic!("{integrator:?} did not request transport callback"));
            let mut backend = NativeFemBackend::create(&plan)
                .unwrap_or_else(|error| panic!("{integrator:?} backend create: {error:?}"));
            backend
                .install_stage_oersted_provider(Box::new(oersted))
                .unwrap_or_else(|error| panic!("{integrator:?} install Oersted: {error:?}"));
            backend
                .install_stage_transport_provider(Box::new(transport))
                .unwrap_or_else(|error| panic!("{integrator:?} install transport: {error:?}"));
            backend
                .begin_stage(0.0)
                .unwrap_or_else(|error| panic!("{integrator:?} begin stage: {error:?}"));

            let mut previous_time = 0.0;
            for step_index in 0..3 {
                let stats = backend.step(1.0e-13).unwrap_or_else(|error| {
                    panic!("{integrator:?} shared trajectory step {step_index}: {error:?}")
                });
                assert!(
                    stats.time.is_finite() && stats.time > previous_time,
                    "{integrator:?} step {step_index}: {stats:?}"
                );
                previous_time = stats.time;
            }
            let oersted = backend
                .stage_oersted_telemetry()
                .unwrap_or_else(|| panic!("{integrator:?} Oersted telemetry"));
            let transport = backend
                .stage_transport_telemetry()
                .unwrap_or_else(|| panic!("{integrator:?} transport telemetry"));
            assert_eq!(oersted["begin_count"], 3, "{integrator:?}");
            assert_eq!(oersted["commit_count"], 3, "{integrator:?}");
            assert_eq!(transport["begin_count"], 3, "{integrator:?}");
            assert_eq!(transport["commit_count"], 3, "{integrator:?}");
            assert_eq!(
                transport["accepted_observation"]["source_state_revision"],
                oersted["accepted_observation"]["source_state_revision"],
                "{integrator:?}"
            );
            assert_eq!(
                transport["accepted_observation"]["source_state_digest"],
                oersted["accepted_observation"]["source_view_identity_digest"],
                "{integrator:?}"
            );
            let solve_count = oersted["shared_evaluator"]["solve_count"]
                .as_u64()
                .unwrap_or_else(|| panic!("{integrator:?} solve count"));
            let cache_hits = oersted["shared_evaluator"]["cache_hit_count"]
                .as_u64()
                .unwrap_or_else(|| panic!("{integrator:?} cache-hit count"));
            let evaluations = oersted["evaluate_count"]
                .as_u64()
                .unwrap_or_else(|| panic!("{integrator:?} Oersted evaluate count"));
            assert!(
                solve_count >= 1 && solve_count <= evaluations,
                "{integrator:?}: shared M2 evaluator should solve at least once and reuse cached evaluations (solve_count={solve_count}, evaluations={evaluations})"
            );
            assert!(cache_hits >= evaluations, "{integrator:?}");
            assert_eq!(
                transport["shared_evaluator"], oersted["shared_evaluator"],
                "{integrator:?}"
            );
        }
    }

    #[test]
    fn native_fem_external_lead_oersted_callback_rolls_back_rejected_adaptive_attempt() {
        let mut plan = steady_transport::test_external_lead_stage_plan();
        plan.integrator = Some(IntegratorChoice::Rk23);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            atol: 1.0e-10,
            rtol: 1.0e-8,
            dt_initial: Some(1.0e-8),
            dt_min: 1.0e-16,
            dt_max: Some(1.0e-8),
            safety: 0.8,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: Some(1.0e-12),
            norm_tolerance: Some(1.0e-8),
        });
        let provider = StageOerstedProvider::from_plan(&plan)
            .expect("adaptive external-lead stage provider preflight")
            .expect("adaptive external-lead plan must request a stage provider");
        let mut backend = NativeFemBackend::create(&plan)
            .expect("adaptive native FEM external-lead callback backend create");
        backend
            .install_stage_oersted_provider(Box::new(provider))
            .expect("install adaptive external-lead Oersted callback");
        backend.begin_stage(0.0).expect("begin adaptive FEM stage");

        let stats = backend
            .step(1.0e-8)
            .expect("adaptive external-lead step must reject and then accept");
        assert!(stats.rejected_attempts >= 1, "{stats:?}");
        let telemetry = backend
            .stage_oersted_telemetry()
            .expect("adaptive callback telemetry");
        let rollbacks = telemetry["rollback_count"]
            .as_u64()
            .expect("rollback counter");
        assert_eq!(rollbacks, u64::from(stats.rejected_attempts));
        assert_eq!(telemetry["commit_count"], 1);
        assert!(telemetry["evaluate_count"]
            .as_u64()
            .is_some_and(|count| count > rollbacks));
        assert!(telemetry["accepted_observation"]["field_sha256"]
            .as_str()
            .is_some_and(|digest| digest.starts_with("sha256:")));
    }

    #[test]
    fn native_fem_external_lead_oersted_callback_covers_all_explicit_rk_integrators() {
        for (integrator, adaptive) in [
            (IntegratorChoice::Heun, false),
            (IntegratorChoice::Rk4, false),
            (IntegratorChoice::Rk23, true),
            (IntegratorChoice::Rk45, true),
        ] {
            let mut plan = steady_transport::test_external_lead_stage_plan();
            plan.integrator = Some(integrator);
            if adaptive {
                plan.fixed_timestep = None;
                plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
                    tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
                    atol: 1.0e-8,
                    rtol: 1.0e-5,
                    dt_initial: Some(1.0e-13),
                    dt_min: 1.0e-16,
                    dt_max: Some(1.0e-12),
                    safety: 0.9,
                    growth_limit: 2.0,
                    shrink_limit: 0.5,
                    max_spin_rotation: None,
                    norm_tolerance: None,
                });
            }
            let provider = StageOerstedProvider::from_plan(&plan)
                .unwrap_or_else(|error| panic!("{integrator:?} provider preflight: {error:?}"))
                .unwrap_or_else(|| panic!("{integrator:?} plan did not request a provider"));
            let mut backend = NativeFemBackend::create(&plan)
                .unwrap_or_else(|error| panic!("{integrator:?} backend create: {error:?}"));
            backend
                .install_stage_oersted_provider(Box::new(provider))
                .unwrap_or_else(|error| panic!("{integrator:?} callback install: {error:?}"));
            backend
                .begin_stage(0.0)
                .unwrap_or_else(|error| panic!("{integrator:?} begin stage: {error:?}"));

            let mut previous_time = 0.0;
            for step_index in 0..3 {
                let stats = backend.step(1.0e-13).unwrap_or_else(|error| {
                    panic!("{integrator:?} trajectory step {step_index}: {error:?}")
                });
                assert!(
                    stats.time.is_finite() && stats.time > previous_time,
                    "{integrator:?} step {step_index}: {stats:?}"
                );
                previous_time = stats.time;
            }
            let telemetry = backend
                .stage_oersted_telemetry()
                .unwrap_or_else(|| panic!("{integrator:?} callback telemetry"));
            assert_eq!(telemetry["begin_count"], 3, "{integrator:?}");
            assert_eq!(telemetry["commit_count"], 3, "{integrator:?}");
            assert!(
                telemetry["evaluate_count"]
                    .as_u64()
                    .is_some_and(|count| count >= 6),
                "{integrator:?}: {telemetry}"
            );
            assert!(
                telemetry["accepted_observation"]["field_sha256"]
                    .as_str()
                    .is_some_and(|digest| digest.starts_with("sha256:")),
                "{integrator:?}: {telemetry}"
            );
        }
    }

    #[test]
    fn resolve_fem_thermal_seed_with_handles_disabled_fixed_and_system_entropy() {
        assert_eq!(resolve_fem_thermal_seed_with(None, None, || 123), None);
        assert_eq!(resolve_fem_thermal_seed_with(Some(0.0), None, || 123), None);
        let fixed = fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(42),
        };
        assert_eq!(
            resolve_fem_thermal_seed_with(Some(300.0), Some(&fixed), || 123),
            Some(42)
        );
        let entropy_cfg = fullmag_ir::ThermalSeedConfig {
            runtime_stream: None,
            policy: fullmag_ir::SeedPolicy::SystemEntropy,
            seed: None,
        };
        let drawn_zero = resolve_fem_thermal_seed_with(Some(300.0), Some(&entropy_cfg), || 0)
            .expect("SystemEntropy must resolve a seed at T > 0");
        let drawn_nonzero = resolve_fem_thermal_seed_with(Some(300.0), Some(&entropy_cfg), || 99)
            .expect("SystemEntropy must resolve a seed at T > 0");
        assert_ne!(drawn_zero, 0);
        assert_ne!(drawn_nonzero, 0);
        assert_ne!(drawn_zero, drawn_nonzero);
    }
}
