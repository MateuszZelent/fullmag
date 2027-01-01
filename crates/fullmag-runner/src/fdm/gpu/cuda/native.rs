//! Safe Rust wrapper around the native FDM CUDA backend.
//!
//! This module wraps the raw FFI from `fullmag-fdm-sys` with:
//! - RAII handle management (Drop)
//! - Result-based error handling
//! - AoS ↔ SoA boundary abstraction
//!
//! Phase 2: this is the Rust side of the CUDA execution path.
//! The actual native library must be built and available for linking.

#[cfg(feature = "cuda")]
use fullmag_fdm_sys as ffi;

#[cfg(feature = "cuda")]
use crate::derived_fields::compute_torque_field;
#[cfg(feature = "cuda")]
use crate::fdm::{validate_multilayer_grid_budget, validate_single_grid_budget};
#[cfg(feature = "cuda")]
use crate::preview::{
    build_grid_preview_field_from_flat_plan, build_grid_scalar_preview_field, plan_grid_preview,
    resample_grid_mask, resample_grid_scalars, GridPreviewPlan,
};
#[cfg(feature = "cuda")]
use crate::quantities::normalized_quantity_name;
use crate::quantities::QuantityId;
#[cfg(feature = "cuda")]
use crate::relaxation::llg_overdamped_uses_pure_damping;
#[cfg(feature = "cuda")]
use crate::scalar_metrics::single_object_scalars;
#[cfg(feature = "cuda")]
use crate::types::StepStats;
#[cfg(any(feature = "cuda", test))]
use crate::types::{FdmMultilayerStageTelemetry, RunError};
#[cfg(feature = "cuda")]
use crate::types::{LivePreviewField, LivePreviewRequest};
#[cfg(feature = "cuda")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "cuda")]
use sha2::{Digest, Sha256};

#[cfg(feature = "cuda")]
use std::ffi::c_void;
#[cfg(feature = "cuda")]
use std::ffi::CStr;
#[cfg(feature = "cuda")]
use std::io::Write;
#[cfg(feature = "cuda")]
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CudaSnapshotObservable {
    M,
    HEx,
    HDemag,
    HExt,
    HOe,
    HAni,
    HRotatedDmi,
    HEff,
    EdenEx,
    EdenDemag,
    EdenExt,
    EdenDrive,
    EdenAni,
    EdenDmi,
    EdenRotatedDmi,
    EdenTotal,
}

impl CudaSnapshotObservable {
    fn from_quantity(id: QuantityId) -> Option<Self> {
        Some(match id {
            QuantityId::M => Self::M,
            QuantityId::HEx => Self::HEx,
            QuantityId::HDemag => Self::HDemag,
            QuantityId::HExt => Self::HExt,
            QuantityId::HOe => Self::HOe,
            QuantityId::HAni => Self::HAni,
            QuantityId::HDmiRotated => Self::HRotatedDmi,
            QuantityId::HEff => Self::HEff,
            QuantityId::EdenEx => Self::EdenEx,
            QuantityId::EdenDemag => Self::EdenDemag,
            QuantityId::EdenExt => Self::EdenExt,
            QuantityId::EdenDrive => Self::EdenDrive,
            QuantityId::EdenAni => Self::EdenAni,
            QuantityId::EdenDmi => Self::EdenDmi,
            QuantityId::EdenRotatedDmi => Self::EdenRotatedDmi,
            QuantityId::EdenTotal => Self::EdenTotal,
            _ => return None,
        })
    }

    #[cfg(feature = "cuda")]
    fn is_scalar(self) -> bool {
        matches!(
            self,
            Self::EdenEx
                | Self::EdenDemag
                | Self::EdenExt
                | Self::EdenDrive
                | Self::EdenAni
                | Self::EdenDmi
                | Self::EdenRotatedDmi
                | Self::EdenTotal
        )
    }
}

pub(crate) fn can_materialize_preview_quantity(id: QuantityId) -> bool {
    // H_ant and H_drive are materialized by the runner from the immutable
    // per-cell bases; the native ABI intentionally has no observable IDs for them.
    matches!(
        id,
        QuantityId::HAnt | QuantityId::HDrive | QuantityId::Torque | QuantityId::FrozenSpins
    ) || CudaSnapshotObservable::from_quantity(id).is_some()
}

/// Check whether the native CUDA FDM backend is compiled and available.
pub(crate) fn is_cuda_available() -> bool {
    #[cfg(feature = "cuda")]
    {
        unsafe { ffi::fullmag_fdm_is_available() == 1 }
    }
    #[cfg(not(feature = "cuda"))]
    {
        false
    }
}

#[cfg(any(feature = "cuda", test))]
pub(crate) fn reject_cuda_multilayer_containment(
    enable_demag: bool,
    mode: &str,
    layers: &[fullmag_ir::FdmLayerPlanIR],
) -> Result<(), RunError> {
    let reason_codes =
        fullmag_plan::fdm_multilayer_cuda_containment_reason_codes(enable_demag, mode, layers);
    if reason_codes.is_empty() {
        return Ok(());
    }
    Err(RunError {
        message: format!(
            "{}: CUDA multilayer execution rejected before device probe or allocation",
            reason_codes.join(",")
        ),
    })
}

#[cfg(any(feature = "cuda", test))]
fn validate_native_adaptive_policy(
    integrator: fullmag_ir::IntegratorChoice,
    adaptive: Option<&fullmag_ir::AdaptiveTimeStepIR>,
    thermal_active: bool,
    dynamic_oersted_active: bool,
    spin_transport_active: bool,
) -> Result<(), RunError> {
    let Some(policy) = adaptive else {
        return Ok(());
    };
    if !matches!(
        integrator,
        fullmag_ir::IntegratorChoice::Rk23 | fullmag_ir::IntegratorChoice::Rk45
    ) {
        return Err(RunError {
            message: "adaptive CUDA FDM requires RK23 or RK45".to_string(),
        });
    }
    match policy.tolerance_mode {
        fullmag_ir::AdaptiveToleranceModeIR::MaxError if policy.rtol != 0.0 => {
            return Err(RunError {
                message: "maximum-error CUDA FDM requires rtol=0".to_string(),
            });
        }
        fullmag_ir::AdaptiveToleranceModeIR::Advanced
            if policy.atol <= 0.0 && policy.rtol <= 0.0 =>
        {
            return Err(RunError {
                message: "advanced CUDA FDM requires positive atol or rtol".to_string(),
            });
        }
        _ => {}
    }
    for (name, value) in [
        ("max_spin_rotation", policy.max_spin_rotation),
        ("norm_tolerance", policy.norm_tolerance),
    ] {
        if value.is_some_and(|value| !value.is_finite() || value <= 0.0) {
            return Err(RunError {
                message: format!(
                    "adaptive CUDA FDM {name} must be finite and positive when enabled"
                ),
            });
        }
    }
    if thermal_active {
        return Err(RunError {
            message: "adaptive_cuda_fdm_thermal_unsupported: Brown thermal noise requires a qualified accepted-step SDE replay contract".to_string(),
        });
    }
    if dynamic_oersted_active {
        return Err(RunError {
            message: "adaptive_cuda_fdm_dynamic_oersted_unsupported: every adaptive RK stage requires a device-resident source-time contract".to_string(),
        });
    }
    if spin_transport_active {
        return Err(RunError {
            message: "adaptive_cuda_fdm_spin_transport_unsupported: device-side retry cannot bind the current host-owned transport transaction".to_string(),
        });
    }
    Ok(())
}

#[cfg(feature = "cuda")]
pub(super) fn adaptive_max_error(
    policy: Option<&fullmag_ir::AdaptiveTimeStepIR>,
) -> Option<f64> {
    policy
        .filter(|policy| matches!(policy.tolerance_mode, fullmag_ir::AdaptiveToleranceModeIR::MaxError))
        .map(|policy| policy.atol)
}

#[cfg(feature = "cuda")]
pub(super) fn reported_adaptive_error(normalized: f64, max_error: Option<f64>) -> f64 {
    max_error.map_or(normalized, |limit| normalized * limit)
}

#[cfg(feature = "cuda")]
fn native_time_policy(
    adaptive: Option<&fullmag_ir::AdaptiveTimeStepIR>,
) -> Result<ffi::fullmag_fdm_time_policy_desc_v2, RunError> {
    let Some(policy) = adaptive else {
        return Ok(ffi::fullmag_fdm_time_policy_desc_v2 {
            adaptive_enabled: 0,
            adaptive_tolerance_mode:
                ffi::fullmag_fdm_adaptive_tolerance_mode::FULLMAG_FDM_ADAPTIVE_MAX_ERROR,
            adaptive_atol: 0.0,
            adaptive_rtol: 0.0,
            adaptive_dt_min: 0.0,
            adaptive_dt_max: 0.0,
            adaptive_safety: 0.0,
            adaptive_growth_limit: 0.0,
            adaptive_shrink_limit: 0.0,
            has_adaptive_max_spin_rotation: 0,
            adaptive_max_spin_rotation: 0.0,
            has_adaptive_norm_tolerance: 0,
            adaptive_norm_tolerance: 0.0,
        });
    };
    let mode = match policy.tolerance_mode {
        fullmag_ir::AdaptiveToleranceModeIR::MaxError => {
            ffi::fullmag_fdm_adaptive_tolerance_mode::FULLMAG_FDM_ADAPTIVE_MAX_ERROR
        }
        fullmag_ir::AdaptiveToleranceModeIR::Advanced => {
            ffi::fullmag_fdm_adaptive_tolerance_mode::FULLMAG_FDM_ADAPTIVE_ADVANCED
        }
    };
    Ok(ffi::fullmag_fdm_time_policy_desc_v2 {
        adaptive_enabled: 1,
        adaptive_tolerance_mode: mode,
        adaptive_atol: policy.atol,
        adaptive_rtol: policy.rtol,
        adaptive_dt_min: policy.dt_min,
        adaptive_dt_max: policy.dt_max.ok_or_else(|| RunError {
            message: "adaptive CUDA FDM requires explicit dt_max".to_string(),
        })?,
        adaptive_safety: policy.safety,
        adaptive_growth_limit: policy.growth_limit,
        adaptive_shrink_limit: policy.shrink_limit,
        has_adaptive_max_spin_rotation: i32::from(policy.max_spin_rotation.is_some()),
        adaptive_max_spin_rotation: policy.max_spin_rotation.unwrap_or(0.0),
        has_adaptive_norm_tolerance: i32::from(policy.norm_tolerance.is_some()),
        adaptive_norm_tolerance: policy.norm_tolerance.unwrap_or(0.0),
    })
}

#[cfg(test)]
mod adaptive_policy_validation_tests {
    use super::*;
    fn policy(mode: fullmag_ir::AdaptiveToleranceModeIR) -> fullmag_ir::AdaptiveTimeStepIR {
        fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: mode,
            atol: 1e-6,
            rtol: 0.0,
            dt_initial: Some(1e-15),
            dt_min: 1e-16,
            dt_max: Some(1e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        }
    }
    #[test]
    fn incompatible_adaptive_cuda_policies_fail_before_ffi() {
        assert!(validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Heun,
            Some(&policy(fullmag_ir::AdaptiveToleranceModeIR::MaxError)),
            false,
            false,
            false,
        )
        .is_err());
        let absolute = policy(fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Rk45,
            Some(&absolute),
            false,
            false,
            false,
        )
        .unwrap();
        let mut relative = absolute.clone();
        relative.atol = 0.0;
        relative.rtol = 1e-4;
        validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Rk45,
            Some(&relative),
            false,
            false,
            false,
        )
        .unwrap();
        relative.rtol = 0.0;
        assert!(validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Rk45,
            Some(&relative),
            false,
            false,
            false,
        )
        .is_err());
        let mut guarded = absolute.clone();
        guarded.max_spin_rotation = Some(0.2);
        guarded.norm_tolerance = Some(1.0e-6);
        validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Rk45,
            Some(&guarded),
            false,
            false,
            false,
        )
        .expect("native CUDA enforces transported norm and rotation guards");
        guarded.norm_tolerance = Some(f64::NAN);
        assert!(validate_native_adaptive_policy(
            fullmag_ir::IntegratorChoice::Rk45,
            Some(&guarded),
            false,
            false,
            false,
        )
        .is_err());
        for unsupported in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            assert!(validate_native_adaptive_policy(
                fullmag_ir::IntegratorChoice::Rk45,
                Some(&absolute),
                unsupported.0,
                unsupported.1,
                unsupported.2,
            )
            .is_err());
        }
    }
}

#[cfg(any(feature = "cuda", test))]
#[derive(Debug, Clone, Copy, PartialEq)]
struct NativeStepMetrics {
    max_torque_apm: f64,
    max_rhs_norm_per_s: f64,
}

#[cfg(any(feature = "cuda", test))]
fn validate_native_step_metrics(
    max_torque_apm: f64,
    max_rhs_norm_per_s: f64,
) -> Result<NativeStepMetrics, RunError> {
    for (name, value) in [
        ("max_torque_Apm", max_torque_apm),
        ("max_rhs_amplitude", max_rhs_norm_per_s),
    ] {
        if !value.is_finite() || value < 0.0 {
            return Err(RunError {
                message: format!("native FDM {name} must be finite and non-negative, got {value}"),
            });
        }
    }
    Ok(NativeStepMetrics {
        max_torque_apm,
        max_rhs_norm_per_s,
    })
}

#[cfg(feature = "cuda")]
fn validate_adaptive_attempt_batch(
    records: &[ffi::fullmag_fdm_adaptive_attempt_v1],
) -> Result<(u32, f64), RunError> {
    if records.is_empty() || records.len() > ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1 {
        return Err(RunError {
            message: format!(
                "native FDM adaptive attempt count is invalid: {}",
                records.len()
            ),
        });
    }
    for (index, record) in records.iter().enumerate() {
        if record.abi_version != ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1
            || record.struct_size as usize
                != std::mem::size_of::<ffi::fullmag_fdm_adaptive_attempt_v1>()
            || record.attempt_index as usize != index
            || !record.dt_attempt_seconds.is_finite()
            || record.dt_attempt_seconds <= 0.0
            || !record.normalized_error.is_finite()
            || record.normalized_error < 0.0
            || !record.ratio.is_finite()
            || record.ratio <= 0.0
            || !record.dt_next_seconds.is_finite()
            || record.dt_next_seconds <= 0.0
        {
            return Err(RunError {
                message: format!("native FDM adaptive attempt record {index} is invalid"),
            });
        }
    }
    let last = records.last().expect("non-empty adaptive trace");
    if last.decision != ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED
        || last.reason != ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE
    {
        return Err(RunError {
            message: "successful native FDM step did not end with an accepted adaptive attempt"
                .to_string(),
        });
    }
    Ok((records.len() as u32 - 1, last.normalized_error))
}

#[cfg(test)]
fn validate_multilayer_stage_telemetry(
    layer_count: u64,
    refresh_count: u64,
    forward_fft_count: u64,
    inverse_fft_count: u64,
    pair_accumulation_count: u64,
) -> Result<FdmMultilayerStageTelemetry, RunError> {
    validate_multilayer_stage_telemetry_impl(layer_count, refresh_count, forward_fft_count,
        inverse_fft_count, pair_accumulation_count, false)
}

#[cfg(any(feature = "cuda", test))]
fn validate_multilayer_stage_telemetry_impl(
    layer_count: u64, refresh_count: u64, forward_fft_count: u64,
    inverse_fft_count: u64, pair_accumulation_count: u64, centered_pairwise: bool,
) -> Result<FdmMultilayerStageTelemetry, RunError> {
    if refresh_count == 0
        && forward_fft_count == 0
        && inverse_fft_count == 0
        && pair_accumulation_count == 0
    {
        return Err(RunError {
            message:
                "d07_stage_telemetry_not_recorded: native multilayer demag counters are absent"
                    .to_string(),
        });
    }
    let expected_pairs = layer_count
        .checked_mul(layer_count)
        .ok_or_else(|| RunError {
            message: "d07_stage_telemetry_counter_overflow: L^2 does not fit u64".to_string(),
        })?;
    let expected_ffts = layer_count;
    if refresh_count != 1
        || forward_fft_count != expected_ffts
        || inverse_fft_count != expected_ffts
        || pair_accumulation_count != expected_pairs
    {
        return Err(RunError {
            message: format!(
                "d07_stage_telemetry_counter_mismatch: expected refresh=1 forward={expected_ffts} inverse={expected_ffts} pairs={expected_pairs}, got refresh={refresh_count} forward={forward_fft_count} inverse={inverse_fft_count} pairs={pair_accumulation_count}"
            ),
        });
    }
    Ok(FdmMultilayerStageTelemetry {
        status: "recorded".to_string(),
        execution_engine: if centered_pairwise {
            "cuda_native_multilayer_demag_v2_centered_pairwise"
        } else { "cuda_native_multilayer_demag_v2" }.to_string(),
        data_residency: "device_resident_per_refresh".to_string(),
        fft_backend: "cuFFT".to_string(),
        layer_count,
        refresh_count,
        forward_fft_count,
        inverse_fft_count,
        pair_accumulation_count,
    })
}

/// Use the existing centered XY operator when the six expanded real tensors
/// alone exceed the host budget. Observation requests always use it.
#[cfg(feature = "cuda")]
fn centered_periodic_xy_images(
    plan: &fullmag_ir::FdmPlanIR,
    observation: bool,
) -> Result<Option<[u32; 2]>, RunError> {
    use fullmag_ir::{AxisBoundary, ExecutionPrecision, FdmDemagPeriodicityIR};

    let Some(periodicity) = plan.periodicity.as_ref().filter(|policy| {
        policy.axes == [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open]
            && policy.demag == FdmDemagPeriodicityIR::TruncatedImages
    }) else {
        return Ok(None);
    };
    if !plan.enable_demag || plan.precision != ExecutionPrecision::Double {
        return Ok(None);
    }

    let resolved = periodicity
        .resolve_periodic_images(plan.grid.cells, plan.precision)
        .map_err(|message| RunError { message })?
        .ok_or_else(|| RunError {
            message: "centered XY kernel requires resolved periodic image counts".into(),
        })?;
    let [ix, iy, _] = resolved.resolved_image_counts;
    let image_span = [2 * u64::from(ix) + 1, 2 * u64::from(iy) + 1, 1];
    let bytes_per_cell = std::mem::size_of::<f64>() as u64;
    let expanded_bytes = plan.grid.cells.into_iter().zip(image_span).try_fold(
        6 * bytes_per_cell,
        |bytes, (cells, span)| bytes.checked_mul(2 * u64::from(cells))?.checked_mul(span),
    );
    if !observation && expanded_bytes.is_some_and(|bytes| bytes <= fullmag_plan::FDM_GRID_MAX_BYTES) {
        return Ok(None);
    }

    // Six full complex spectra plus at most one temporary component when
    // converting to the native ABI.
    let fft_cells = resolved.padded_counts.into_iter().try_fold(1_u64, u64::checked_mul);
    if fft_cells.is_none_or(|cells| {
        cells > i32::MAX as u64
            || cells > fullmag_plan::FDM_GRID_MAX_BYTES / (7 * 2 * bytes_per_cell)
    }) {
        return Err(RunError {
            message: "centered periodic XY full-complex FFT exceeds its host budget".into(),
        });
    }
    Ok(Some([ix, iy]))
}

#[cfg(feature = "cuda")]
pub(crate) fn single_grid_demag_operator_kind(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<Option<String>, RunError> {
    Ok(if centered_periodic_xy_images(plan, false)?.is_some() {
        Some("tensor_fft_newell_periodic_xy_centered".to_string())
    } else {
        plan.enable_demag.then(|| "tensor_fft_newell".to_string())
    })
}

#[cfg(feature = "cuda")]
fn has_slonczewski_stt(plan: &fullmag_ir::FdmPlanIR) -> bool {
    plan.current_density.is_some()
        && plan.stt_degree.is_some()
        && plan.stt_spin_polarization.is_some()
        && plan.stt_lambda.is_some()
}

#[cfg(any(feature = "cuda", test))]
fn ensure_cuda_slonczewski_supported(plan: &fullmag_ir::FdmPlanIR) -> Result<(), RunError> {
    match plan.slonczewski_formula_version.as_deref() {
        None | Some("slonczewski.legacy_fullmag.v0") => Ok(()),
        Some("slonczewski.fullmag.v2") => {
            let normal = plan.slonczewski_stack_normal.ok_or_else(|| RunError {
                message: "slonczewski.fullmag.v2 on FDM CUDA requires a stack normal".to_string(),
            })?;
            let normal_norm =
                (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            if !normal_norm.is_finite() || normal_norm <= 0.0 {
                return Err(RunError {
                    message:
                        "slonczewski.fullmag.v2 on FDM CUDA requires a finite nonzero stack normal"
                            .to_string(),
                });
            }
            let target_mask = plan
                .slonczewski_active_mask
                .as_ref()
                .ok_or_else(|| RunError {
                    message: "slonczewski.fullmag.v2 on FDM CUDA requires a separate target mask"
                        .to_string(),
                })?;
            if target_mask.len() != plan.initial_magnetization.len() {
                return Err(RunError {
                    message: "slonczewski.fullmag.v2 on FDM CUDA target mask length must equal cell count".to_string(),
                });
            }
            Ok(())
        }
        Some(other) => Err(RunError {
            message: format!("unsupported FDM CUDA Slonczewski formula_version '{other}'"),
        }),
    }
}

#[cfg(feature = "cuda")]
fn ensure_cuda_frozen_spins_supported(
    requested: bool,
    capability_bits: u64,
) -> Result<(), RunError> {
    if requested && capability_bits & ffi::FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1 == 0 {
        return Err(RunError {
            message: "frozen_spins_cuda_unqualified: native CUDA frozen-spin kernels are not capability-qualified".to_string(),
        });
    }
    Ok(())
}

#[cfg(any(feature = "cuda", test))]
fn validate_native_frozen_spins_plan(plan: &fullmag_ir::FdmPlanIR) -> Result<(), RunError> {
    let Some(frozen_spins) = plan.frozen_spins.as_ref() else {
        return Ok(());
    };
    frozen_spins.validate_intrinsic().map_err(|message| RunError {
        message: format!(
            "frozen_spins_native_plan_invalid: rejected before CUDA device probe or allocation: {message}"
        ),
    })?;

    let cell_count = plan.initial_magnetization.len();
    let all_active;
    let active_mask = if let Some(active_mask) = plan.active_mask.as_deref() {
        if active_mask.len() != cell_count {
            return Err(RunError {
                message: format!(
                    "frozen_spins_native_plan_invalid: active mask length {} differs from initial magnetization cell count {cell_count}",
                    active_mask.len()
                ),
            });
        }
        active_mask
    } else {
        all_active = vec![true; cell_count];
        &all_active
    };
    frozen_spins
        .validate_against_active_mask(active_mask)
        .map_err(|message| RunError {
            message: format!(
                "frozen_spins_native_plan_invalid: rejected before CUDA device probe or allocation: {message}"
            ),
        })?;

    let Some(grid_certificate) = plan.grid_certificate.as_ref() else {
        return Err(RunError {
            message: "frozen_spins_native_plan_invalid: Frozen Spins requires an authoritative FDM grid certificate before CUDA device probe or allocation"
                .to_string(),
        });
    };
    grid_certificate
        .validate_against_masks(plan.active_mask.as_deref(), &plan.region_mask)
        .map_err(|message| RunError {
            message: format!(
                "frozen_spins_native_plan_invalid: grid certificate rejected before CUDA device probe or allocation: {message}"
            ),
        })?;
    if frozen_spins.grid_or_mesh_fingerprint != grid_certificate.grid_fingerprint {
        return Err(RunError {
            message: "frozen_spins_native_plan_invalid: resolved Frozen Spins topology fingerprint differs from the FDM grid certificate"
                .to_string(),
        });
    }
    Ok(())
}

#[cfg(feature = "cuda")]
fn ffi_prescribed_sot_formula(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<ffi::fullmag_fdm_prescribed_sot_formula, RunError> {
    match plan.sot_formula_version.as_deref() {
        None | Some("prescribed_sot.legacy_fullmag.v0") => {
            Ok(ffi::fullmag_fdm_prescribed_sot_formula::FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0)
        }
        Some("prescribed_sot.fullmag.v1") => {
            Ok(ffi::fullmag_fdm_prescribed_sot_formula::FULLMAG_FDM_PRESCRIBED_SOT_V1)
        }
        Some(other) => Err(RunError {
            message: format!("unsupported prescribed SOT formula_version '{other}'"),
        }),
    }
}

#[cfg(feature = "cuda")]
fn ffi_zhang_li_formula(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<ffi::fullmag_fdm_zhang_li_formula, RunError> {
    match plan.zhang_li_formula_version.as_deref() {
        None | Some("zhang_li.legacy_fullmag.v0") => Ok(
            ffi::fullmag_fdm_zhang_li_formula::FULLMAG_FDM_ZHANG_LI_LEGACY_FULLMAG_V0,
        ),
        Some("zhang_li.mumax3.v1") => Ok(
            ffi::fullmag_fdm_zhang_li_formula::FULLMAG_FDM_ZHANG_LI_MUMAX3_CENTRAL_V1,
        ),
        Some(v @ ("zhang_li.fullmag.v1" | "zhang_li.fullmag.v2")) => Err(RunError {
            message: format!(
                "{v} is the canonical FEM realization and is not executable on FDM CUDA; select zhang_li.mumax3.v1 or use the FDM CPU reference"
            ),
        }),
        Some(other) => Err(RunError {
            message: format!("unsupported FDM CUDA Zhang-Li formula_version '{other}'"),
        }),
    }
}

#[cfg(feature = "cuda")]
fn ffi_transfer_kind(kind: &str) -> Result<ffi::fullmag_fdm_transfer_kind, RunError> {
    match kind {
        "identity" => Ok(ffi::fullmag_fdm_transfer_kind::FULLMAG_FDM_TRANSFER_IDENTITY),
        "push_pull" => Ok(ffi::fullmag_fdm_transfer_kind::FULLMAG_FDM_TRANSFER_PUSH_PULL),
        other => Err(RunError {
            message: format!("unsupported native FDM multilayer transfer_kind '{other}'"),
        }),
    }
}

// The host interpreter of the native library and fullmag-expr must read the
// same bytecode version.
#[cfg(feature = "cuda")]
const _: () = assert!(fullmag_expr::TIME_PROGRAM_VERSION == ffi::FULLMAG_TIME_EXPRESSION_VERSION);

#[cfg(feature = "cuda")]
struct NativeRegionalFieldDrivePayload {
    _fields: Vec<Vec<f64>>,
    _piecewise_points: Vec<Vec<f64>>,
    /// Time programs of HOST_MULTIPLIER (mask term) drives, aligned with
    /// `descriptors`; empty for built-in waveforms.
    time_programs: Vec<Vec<f64>>,
    descriptors: Vec<ffi::fullmag_fdm_regional_field_drive_desc_v2>,
}

#[cfg(feature = "cuda")]
impl NativeRegionalFieldDrivePayload {
    fn has_host_multipliers(&self) -> bool {
        self.time_programs.iter().any(|program| !program.is_empty())
    }

    /// The same drives as v3 descriptors; the programs stay owned by `self`.
    fn v3_descriptors(&self) -> Vec<ffi::fullmag_fdm_regional_field_drive_desc_v3> {
        self.descriptors
            .iter()
            .zip(&self.time_programs)
            .map(|(descriptor, program)| {
                let mut drive = *descriptor;
                drive.drive.abi_version = ffi::FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
                drive.drive.struct_size =
                    std::mem::size_of::<ffi::fullmag_fdm_regional_field_drive_desc_v3>() as u32;
                ffi::fullmag_fdm_regional_field_drive_desc_v3 {
                    drive,
                    time_program: if program.is_empty() {
                        std::ptr::null()
                    } else {
                        program.as_ptr()
                    },
                    time_program_len: program.len() as u64,
                }
            })
            .collect()
    }
}

/// Mask terms need the native HOST_MULTIPLIER capability, and the library's
/// interpreter must agree with fullmag-expr on every program (4 ulp).
#[cfg(feature = "cuda")]
fn check_native_host_multipliers(payload: &NativeRegionalFieldDrivePayload) -> Result<(), RunError> {
    let capabilities = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
    if capabilities & ffi::FULLMAG_FDM_CAPABILITY_HOST_MULTIPLIER_DRIVES_V1 == 0 {
        return Err(RunError {
            message: "mask_field_drive_unsupported_lane:fdm_cuda: the native CUDA FDM library does not advertise host-multiplier drives".to_string(),
        });
    }
    const SAMPLE_TIMES_S: [f64; 5] = [0.0, 1.0e-12, 3.7e-11, 1.0e-9, 2.5e-8];
    for (index, program) in payload.time_programs.iter().enumerate() {
        if program.is_empty() {
            continue;
        }
        for time_s in SAMPLE_TIMES_S {
            let native = unsafe {
                ffi::fullmag_fdm_time_expression_eval_v1(program.as_ptr(), program.len() as u64, time_s)
            };
            let rust = fullmag_expr::eval_time_program(program, time_s);
            let scale = native.abs().max(rust.abs());
            let agree = native == rust
                || (native.is_nan() && rust.is_nan())
                || (native - rust).abs() <= 4.0 * f64::EPSILON * scale;
            if !agree {
                return Err(RunError {
                    message: format!(
                        "native and Rust time interpreters disagree for drive {index} at t = {time_s:e} s: {native:e} vs {rust:e}"
                    ),
                });
            }
        }
    }
    Ok(())
}

#[cfg(feature = "cuda")]
enum NativeDriveSpec<'a> {
    Regional(&'a fullmag_ir::ResolvedRegionalFieldDriveBasisIR),
    Solved(&'a fullmag_ir::ResolvedSolvedAntennaDriveBasisIR),
}

#[cfg(feature = "cuda")]
fn native_regional_field_drive_payload(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<Option<NativeRegionalFieldDrivePayload>, RunError> {
    if let Some(inactive) = plan.solved_antenna_drive_bases.iter().find(|basis| {
        !basis.drive.activation.is_active_for(
            plan.time_stage.study_kind,
            plan.time_stage.active_stage_id.as_deref(),
        )
    }) {
        return Err(RunError {
            message: format!(
                "resolved CUDA antenna basis '{}' is inactive in the current stage",
                inactive.drive.id
            ),
        });
    }
    let mut specs = Vec::with_capacity(
        plan.regional_field_drive_bases.len() + plan.solved_antenna_drive_bases.len(),
    );
    specs.extend(
        plan.regional_field_drive_bases
            .iter()
            .map(NativeDriveSpec::Regional),
    );
    specs.extend(
        plan.solved_antenna_drive_bases
            .iter()
            .map(NativeDriveSpec::Solved),
    );
    if specs.is_empty() && plan.mask_field_term_bases.is_empty() {
        return Ok(None);
    }
    if plan.mask_field_term_bases.len() > ffi::FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES as usize {
        return Err(RunError {
            message: format!(
                "mask_too_many_terms: {} mask terms are active; the CUDA FDM lane evaluates at most {} per stage",
                plan.mask_field_term_bases.len(),
                ffi::FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES
            ),
        });
    }
    let cell_count = plan.initial_magnetization.len();
    let flat_len = cell_count.checked_mul(3).ok_or_else(|| RunError {
        message: "regional field drive basis length overflows usize".to_string(),
    })?;
    let drive_count = u32::try_from(specs.len() + plan.mask_field_term_bases.len()).map_err(|_| RunError {
        message: "regional field drive count exceeds the native CUDA ABI limit".to_string(),
    })?;
    let mut fields = Vec::with_capacity(specs.len());
    let mut piecewise_points = Vec::with_capacity(specs.len());
    let mut descriptors = Vec::with_capacity(specs.len());

    for spec in specs {
        let (drive_id, field_xyz, field_scale, waveform, mut time_origin) = match spec {
            NativeDriveSpec::Regional(resolved) => (
                resolved.drive.id.as_str(),
                resolved.field_xyz.as_slice(),
                1.0,
                &resolved.drive.waveform,
                resolved.drive.time_origin,
            ),
            NativeDriveSpec::Solved(resolved) => (
                resolved.drive.id.as_str(),
                resolved.field_xyz_apm_per_a.as_slice(),
                resolved.drive.peak_current_a,
                &resolved.drive.waveform,
                resolved.drive.time_origin,
            ),
        };
        if field_xyz.len() != cell_count {
            return Err(RunError {
                message: format!(
                    "regional field drive '{}' basis length {} differs from FDM cell count {}",
                    drive_id,
                    field_xyz.len(),
                    cell_count
                ),
            });
        }
        let mut field = Vec::with_capacity(flat_len);
        for value in field_xyz {
            field.extend(value.iter().map(|component| component * field_scale));
        }
        let mut frequency_hz = 0.0;
        let mut phase_rad = 0.0;
        let mut offset = 0.0;
        let mut waveform_origin_time_s = plan.time_stage.waveform_origin_time_s();
        let mut t_on_s = 0.0;
        let mut t_off_s = 0.0;
        let mut cutoff_hz = 0.0;
        let mut t0_s = 0.0;
        let mut amplitude = 1.0;
        let (waveform, points) = match waveform {
            fullmag_ir::TimeDependenceIR::Constant => (
                ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT,
                Vec::new(),
            ),
            fullmag_ir::TimeDependenceIR::Sinusoidal {
                frequency_hz: frequency,
                phase_rad: phase,
                offset: waveform_offset,
            } => {
                frequency_hz = *frequency;
                phase_rad = *phase;
                offset = *waveform_offset;
                (
                    ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL,
                    Vec::new(),
                )
            }
            fullmag_ir::TimeDependenceIR::Pulse { t_on, t_off } => {
                t_on_s = *t_on;
                t_off_s = *t_off;
                // Form each edge on the scheduler's absolute clock, then
                // project it once. Both CUDA evaluators see solver time.
                if crate::schedules::FieldScheduleClock::for_fdm(plan).is_mechanical() {
                    let origin = match time_origin {
                        fullmag_ir::FieldTimeOriginIR::StageLocal => waveform_origin_time_s,
                        fullmag_ir::FieldTimeOriginIR::Absolute => 0.0,
                    };
                    let start = plan.time_stage.start_time_s;
                    t_on_s = (origin + t_on_s) - start;
                    t_off_s = (origin + t_off_s) - start;
                    time_origin = fullmag_ir::FieldTimeOriginIR::StageLocal;
                    waveform_origin_time_s = start;
                }
                (
                    ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE,
                    Vec::new(),
                )
            }
            fullmag_ir::TimeDependenceIR::PiecewiseLinear { points } => {
                let mut flat = Vec::with_capacity(points.len().checked_mul(2).ok_or_else(|| {
                    RunError {
                        message: "piecewise regional field drive length overflows usize"
                            .to_string(),
                    }
                })?);
                for [time_s, value] in points {
                    flat.push(*time_s);
                    flat.push(*value);
                }
                (
                    ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR,
                    flat,
                )
            }
            fullmag_ir::TimeDependenceIR::SincPulse {
                cutoff_hz: cutoff,
                t0,
                amplitude: waveform_amplitude,
            } => {
                cutoff_hz = *cutoff;
                t0_s = *t0;
                amplitude = *waveform_amplitude;
                (
                    ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINC_PULSE,
                    Vec::new(),
                )
            }
        };
        fields.push(field);
        piecewise_points.push(points);
        let field_storage = fields.last().expect("field storage was just appended");
        let points_storage = piecewise_points
            .last()
            .expect("piecewise storage was just appended");
        descriptors.push(ffi::fullmag_fdm_regional_field_drive_desc_v2 {
            drive: ffi::fullmag_fdm_regional_field_drive_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_regional_field_drive_desc_v2>()
                    as u32,
                field_xyz: field_storage.as_ptr(),
                field_len: field_storage.len() as u64,
                waveform,
                time_origin: match time_origin {
                    fullmag_ir::FieldTimeOriginIR::StageLocal => {
                        ffi::fullmag_fdm_regional_field_drive_time_origin::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL
                    }
                    fullmag_ir::FieldTimeOriginIR::Absolute => {
                        ffi::fullmag_fdm_regional_field_drive_time_origin::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_ABSOLUTE
                    }
                },
                stage_start_time_s: plan.time_stage.start_time_s,
                frequency_hz,
                phase_rad,
                offset,
                t_on_s,
                t_off_s,
                cutoff_hz,
                t0_s,
                amplitude,
                piecewise_points: if points_storage.is_empty() {
                    std::ptr::null()
                } else {
                    points_storage.as_ptr()
                },
                piecewise_point_count: (points_storage.len() / 2) as u64,
            },
            waveform_origin_time_s,
        });
    }
    let mut time_programs = vec![Vec::new(); descriptors.len()];

    // Mask terms (ADR 0081): the host evaluates each time program once per
    // field build; the kernels only scale the basis by that value.
    for basis in &plan.mask_field_term_bases {
        if basis.field_xyz.len() != cell_count {
            return Err(RunError {
                message: format!(
                    "mask drive '{}' term {} basis length {} differs from FDM cell count {}",
                    basis.drive_id,
                    basis.term_index,
                    basis.field_xyz.len(),
                    cell_count
                ),
            });
        }
        let mut field = Vec::with_capacity(flat_len);
        for value in &basis.field_xyz {
            field.extend_from_slice(value);
        }
        fields.push(field);
        piecewise_points.push(Vec::new());
        time_programs.push(basis.time_program.clone());
        let field_storage = fields.last().expect("field storage was just appended");
        descriptors.push(ffi::fullmag_fdm_regional_field_drive_desc_v2 {
            drive: ffi::fullmag_fdm_regional_field_drive_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V2,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_regional_field_drive_desc_v2>()
                    as u32,
                field_xyz: field_storage.as_ptr(),
                field_len: field_storage.len() as u64,
                waveform: ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_HOST_MULTIPLIER,
                time_origin: match basis.time_origin {
                    fullmag_ir::FieldTimeOriginIR::StageLocal => {
                        ffi::fullmag_fdm_regional_field_drive_time_origin::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL
                    }
                    fullmag_ir::FieldTimeOriginIR::Absolute => {
                        ffi::fullmag_fdm_regional_field_drive_time_origin::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_ABSOLUTE
                    }
                },
                stage_start_time_s: plan.time_stage.start_time_s,
                frequency_hz: 0.0,
                phase_rad: 0.0,
                offset: 0.0,
                t_on_s: 0.0,
                t_off_s: 0.0,
                cutoff_hz: 0.0,
                t0_s: 0.0,
                amplitude: 1.0,
                piecewise_points: std::ptr::null(),
                piecewise_point_count: 0,
            },
            waveform_origin_time_s: plan.time_stage.waveform_origin_time_s(),
        });
    }

    debug_assert_eq!(descriptors.len(), drive_count as usize);
    Ok(Some(NativeRegionalFieldDrivePayload {
        _fields: fields,
        _piecewise_points: piecewise_points,
        time_programs,
        descriptors,
    }))
}

#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_EVALUATE: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_EVALUATE;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_CAPTURE: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_CAPTURE;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_TRIAL: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_TRIAL;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_RESTORE: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_RESTORE;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_NCG_RESET: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_RESET;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_NCG_TRIAL: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_TRIAL;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_OP_NCG_UPDATE: u32 = ffi::FULLMAG_FDM_SINGLE_LAYER_BB_OP_NCG_UPDATE;
#[cfg(feature = "cuda")]
pub(crate) const SINGLE_LAYER_BB_SCALAR_COUNT: usize =
    ffi::FULLMAG_FDM_SINGLE_LAYER_BB_SCALAR_COUNT_V1 as usize;

#[cfg(feature = "cuda")]
pub(crate) struct NativeLayerScalarSnapshot {
    pub rows: Vec<ffi::fullmag_fdm_multilayer_layer_scalars_v1>,
    pub e_mel: Vec<f64>,
}

/// Safe wrapper around the native FDM backend handle.
#[cfg(feature = "cuda")]
pub(crate) struct NativeFdmBackend {
    handle: *mut ffi::fullmag_fdm_backend,
    cell_count: usize,
    active_mask: Option<Vec<bool>>,
    /// Cellwise Ms for moment-weighted average m; `None` when uniform.
    ms_field: Option<Vec<f64>>,
    frozen_mask: Option<Vec<bool>>,
    precision: fullmag_ir::ExecutionPrecision,
    precision_policy: fullmag_ir::FdmPrecisionPolicyIR,
    damping: f64,
    precession_enabled: bool,
    gpu_transport_bound: bool,
    adaptive_timestep_enabled: bool,
    adaptive_max_error: Option<f64>,
    stats_policy: NativeStatsPolicy,
    rotated_dmi_only: bool,
    centered_aligned_multilayer: bool,
    has_elastodynamics: bool,
    resolved_thermal_seed: Option<u64>,
}

#[cfg(feature = "cuda")]
enum AdaptiveBatchBoundary {
    Ordinary { target_time: f64, max_steps: u32 },
    Rk45StageEnd(f64),
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AdaptiveBatchStep {
    pub step: u64,
    pub time: f64,
    pub dt: f64,
    pub suggested_next_dt: f64,
    pub normalized_error: f64,
    pub rejected_attempts: u32,
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EndpointCacheTelemetry {
    pub cache_identity_valid: bool,
    pub stats_valid: bool,
    pub accepted_state_revision: u64,
    pub valid_field_mask: u64,
    pub refresh_request_count: u64,
    pub refresh_execution_count: u64,
    pub refresh_cache_hit_count: u64,
    pub invalidation_count: u64,
    pub stats_snapshot_request_count: u64,
    pub stats_snapshot_cache_hit_count: u64,
    pub field_snapshot_request_count: u64,
    pub field_snapshot_latency_total_ns: u64,
    pub field_snapshot_latency_max_ns: u64,
    pub exchange_evaluation_count: u64,
    pub demag_evaluation_count: u64,
    pub demag_forward_fft_count: u64,
    pub demag_inverse_fft_count: u64,
    pub effective_field_evaluation_count: u64,
    pub energy_reduction_count: u64,
    pub last_step_exchange_evaluation_count: u64,
    pub last_step_demag_evaluation_count: u64,
    pub last_step_demag_forward_fft_count: u64,
    pub last_step_demag_inverse_fft_count: u64,
    pub last_step_effective_field_evaluation_count: u64,
    pub last_step_energy_reduction_count: u64,
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeStatsMode {
    Full,
    None,
    #[allow(dead_code)]
    Control,
    Requested,
}

#[cfg(feature = "cuda")]
impl NativeStatsMode {
    fn as_ffi(self) -> ffi::fullmag_fdm_stats_mode {
        match self {
            Self::Full => ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_FULL,
            Self::None => ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_NONE,
            Self::Control => ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_CONTROL,
            Self::Requested => ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_REQUESTED,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::None => "none",
            Self::Control => "control",
            Self::Requested => "requested",
        }
    }
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeStatsPolicy {
    pub mode: NativeStatsMode,
    pub stride: u32,
    pub quantity_mask: u64,
}

#[cfg(feature = "cuda")]
impl NativeStatsPolicy {
    pub(crate) const fn full(stride: u32) -> Self {
        Self {
            mode: NativeStatsMode::Full,
            stride,
            quantity_mask: ffi::FULLMAG_FDM_STATS_QUANTITY_ALL,
        }
    }

    pub(crate) const fn control(stride: u32) -> Self {
        Self {
            mode: NativeStatsMode::Control,
            stride,
            quantity_mask: ffi::FULLMAG_FDM_STATS_QUANTITY_CONTROL,
        }
    }

    pub(crate) const fn none(stride: u32) -> Self {
        Self {
            mode: NativeStatsMode::None,
            stride,
            quantity_mask: 0,
        }
    }

    pub(crate) const fn requested(stride: u32, quantity_mask: u64) -> Self {
        Self {
            mode: NativeStatsMode::Requested,
            stride,
            quantity_mask,
        }
    }
}

#[cfg(feature = "cuda")]
mod demag_fft;
#[cfg(feature = "cuda")]
mod device;
#[cfg(any(feature = "cuda", test))]
pub(crate) mod residency;
#[cfg(feature = "cuda")]
pub(crate) use device::DeviceInfo;

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NativeLlgCheckpointRecoveryV1 {
    schema_version: u32,
    info: NativeLlgCheckpointInfoV4Wire,
    payload_sha256: [u8; 32],
    next_dt_bits: u64,
    horizon_bits: u64,
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct NativeCheckpointExecutionIdentityV3Wire {
    words: [u32; 22],
}

#[cfg(feature = "cuda")]
impl NativeCheckpointExecutionIdentityV3Wire {
    fn from_native(value: &ffi::fullmag_fdm_checkpoint_execution_identity_v3) -> Self {
        Self {
            words: [
                value.abi_version,
                value.struct_size,
                value.requested_backend,
                value.resolved_backend,
                value.executed_backend,
                value.requested_policy,
                value.resolved_policy,
                value.executed_policy,
                value.requested_realization,
                value.resolved_realization,
                value.executed_realization,
                value.requested_device,
                value.resolved_device,
                value.executed_device,
                value.requested_precision,
                value.resolved_precision,
                value.executed_precision,
                value.requested_integrator,
                value.resolved_integrator,
                value.executed_integrator,
                value.device_ordinal as u32,
                value.reserved0,
            ],
        }
    }

    fn into_native(self) -> ffi::fullmag_fdm_checkpoint_execution_identity_v3 {
        let [
            abi_version,
            struct_size,
            requested_backend,
            resolved_backend,
            executed_backend,
            requested_policy,
            resolved_policy,
            executed_policy,
            requested_realization,
            resolved_realization,
            executed_realization,
            requested_device,
            resolved_device,
            executed_device,
            requested_precision,
            resolved_precision,
            executed_precision,
            requested_integrator,
            resolved_integrator,
            executed_integrator,
            device_ordinal,
            reserved0,
        ] = self.words;
        ffi::fullmag_fdm_checkpoint_execution_identity_v3 {
            abi_version,
            struct_size,
            requested_backend,
            resolved_backend,
            executed_backend,
            requested_policy,
            resolved_policy,
            executed_policy,
            requested_realization,
            resolved_realization,
            executed_realization,
            requested_device,
            resolved_device,
            executed_device,
            requested_precision,
            resolved_precision,
            executed_precision,
            requested_integrator,
            resolved_integrator,
            executed_integrator,
            device_ordinal: device_ordinal as i32,
            reserved0,
        }
    }
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct NativeWorkspaceDependencyIdentityV1Wire {
    words: [u32; 12],
    grid_spacing_bits: [u64; 3],
    hashes: [[u8; 32]; 4],
}

#[cfg(feature = "cuda")]
impl NativeWorkspaceDependencyIdentityV1Wire {
    fn from_native(value: &ffi::fullmag_fdm_workspace_dependency_identity_v1) -> Self {
        Self {
            words: [
                value.abi_version,
                value.struct_size,
                value.grid_nx,
                value.grid_ny,
                value.grid_nz,
                value.fft_nx,
                value.fft_ny,
                value.fft_nz,
                value.precision,
                value.integrator,
                value.periodic_axis_mask,
                value.reserved0,
            ],
            grid_spacing_bits: [
                value.grid_dx.to_bits(),
                value.grid_dy.to_bits(),
                value.grid_dz.to_bits(),
            ],
            hashes: [
                value.mask_topology_sha256,
                value.material_layout_sha256,
                value.spectra_sha256,
                value.dependency_sha256,
            ],
        }
    }

    fn into_native(self) -> ffi::fullmag_fdm_workspace_dependency_identity_v1 {
        let [
            abi_version,
            struct_size,
            grid_nx,
            grid_ny,
            grid_nz,
            fft_nx,
            fft_ny,
            fft_nz,
            precision,
            integrator,
            periodic_axis_mask,
            reserved0,
        ] = self.words;
        let [grid_dx, grid_dy, grid_dz] = self.grid_spacing_bits.map(f64::from_bits);
        let [
            mask_topology_sha256,
            material_layout_sha256,
            spectra_sha256,
            dependency_sha256,
        ] = self.hashes;
        ffi::fullmag_fdm_workspace_dependency_identity_v1 {
            abi_version,
            struct_size,
            grid_nx,
            grid_ny,
            grid_nz,
            fft_nx,
            fft_ny,
            fft_nz,
            precision,
            integrator,
            periodic_axis_mask,
            reserved0,
            grid_dx,
            grid_dy,
            grid_dz,
            mask_topology_sha256,
            material_layout_sha256,
            spectra_sha256,
            dependency_sha256,
        }
    }
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct NativeLlgCheckpointInfoV4Wire {
    words: [u32; 12],
    counters_and_float_bits: [u64; 23],
    execution_identity: NativeCheckpointExecutionIdentityV3Wire,
    workspace_dependency_identity: NativeWorkspaceDependencyIdentityV1Wire,
}

#[cfg(feature = "cuda")]
impl NativeLlgCheckpointInfoV4Wire {
    fn from_native(value: &ffi::fullmag_fdm_llg_checkpoint_info_v4) -> Self {
        Self {
            words: [
                value.schema_version,
                value.struct_size,
                value.array_mask,
                value.reserved0,
                value.rng_algorithm,
                value.rng_realization,
                value.fsal_valid,
                value.abm_startup,
                value.adaptive_enabled,
                value.adaptive_has_previous_error,
                value.fsal_integrator_identity,
                value.fsal_precision_identity,
            ],
            counters_and_float_bits: [
                value.cell_count,
                value.payload_bytes,
                value.step_count,
                value.accepted_step_index,
                value.accepted_state_revision,
                value.current_time.to_bits(),
                value.current_dt.to_bits(),
                value.thermal_seed,
                value.transport_attempt_generation,
                value.rhs_source_revision,
                value.rhs_field_revision,
                value.rhs_transport_revision,
                value.projection_policy_identity,
                value.abm_last_dt.to_bits(),
                value.adaptive_previous_error.to_bits(),
                value.fsal_accepted_state_revision,
                value.fsal_accepted_time_bits,
                value.fsal_accepted_dt_bits,
                value.fsal_source_revision,
                value.fsal_field_revision,
                value.fsal_transport_revision,
                value.fsal_transport_state_identity,
                value.fsal_projection_policy_identity,
            ],
            execution_identity: NativeCheckpointExecutionIdentityV3Wire::from_native(
                &value.execution_identity,
            ),
            workspace_dependency_identity:
                NativeWorkspaceDependencyIdentityV1Wire::from_native(
                    &value.workspace_dependency_identity,
                ),
        }
    }

    fn into_native(self) -> ffi::fullmag_fdm_llg_checkpoint_info_v4 {
        let [
            schema_version,
            struct_size,
            array_mask,
            reserved0,
            rng_algorithm,
            rng_realization,
            fsal_valid,
            abm_startup,
            adaptive_enabled,
            adaptive_has_previous_error,
            fsal_integrator_identity,
            fsal_precision_identity,
        ] = self.words;
        let [
            cell_count,
            payload_bytes,
            step_count,
            accepted_step_index,
            accepted_state_revision,
            current_time_bits,
            current_dt_bits,
            thermal_seed,
            transport_attempt_generation,
            rhs_source_revision,
            rhs_field_revision,
            rhs_transport_revision,
            projection_policy_identity,
            abm_last_dt_bits,
            adaptive_previous_error_bits,
            fsal_accepted_state_revision,
            fsal_accepted_time_bits,
            fsal_accepted_dt_bits,
            fsal_source_revision,
            fsal_field_revision,
            fsal_transport_revision,
            fsal_transport_state_identity,
            fsal_projection_policy_identity,
        ] = self.counters_and_float_bits;
        ffi::fullmag_fdm_llg_checkpoint_info_v4 {
            schema_version,
            struct_size,
            execution_identity: self.execution_identity.into_native(),
            workspace_dependency_identity: self.workspace_dependency_identity.into_native(),
            array_mask,
            reserved0,
            cell_count,
            payload_bytes,
            step_count,
            accepted_step_index,
            accepted_state_revision,
            current_time: f64::from_bits(current_time_bits),
            current_dt: f64::from_bits(current_dt_bits),
            thermal_seed,
            rng_algorithm,
            rng_realization,
            transport_attempt_generation,
            rhs_source_revision,
            rhs_field_revision,
            rhs_transport_revision,
            projection_policy_identity,
            fsal_valid,
            abm_startup,
            abm_last_dt: f64::from_bits(abm_last_dt_bits),
            adaptive_enabled,
            adaptive_has_previous_error,
            adaptive_previous_error: f64::from_bits(adaptive_previous_error_bits),
            fsal_accepted_state_revision,
            fsal_accepted_time_bits,
            fsal_accepted_dt_bits,
            fsal_source_revision,
            fsal_field_revision,
            fsal_transport_revision,
            fsal_transport_state_identity,
            fsal_projection_policy_identity,
            fsal_integrator_identity,
            fsal_precision_identity,
        }
    }
}

#[cfg(feature = "cuda")]
impl NativeLlgCheckpointRecoveryV1 {
    pub(crate) fn from_checkpoint(
        checkpoint: &NativeLlgCheckpointV4,
        next_dt: f64,
        horizon_seconds: f64,
    ) -> Self {
        Self {
            schema_version: 1,
            info: NativeLlgCheckpointInfoV4Wire::from_native(&checkpoint.info),
            payload_sha256: checkpoint.payload_sha256,
            next_dt_bits: next_dt.to_bits(),
            horizon_bits: horizon_seconds.to_bits(),
        }
    }

    pub(crate) fn into_checkpoint(
        self,
        payload: Vec<u8>,
    ) -> Result<(NativeLlgCheckpointV4, f64, f64), RunError> {
        if self.schema_version != 1 {
            return Err(RunError {
                message: "unsupported portable native LLG checkpoint metadata version".to_string(),
            });
        }
        let next_dt = f64::from_bits(self.next_dt_bits);
        let horizon_seconds = f64::from_bits(self.horizon_bits);
        if !next_dt.is_finite() || next_dt <= 0.0 || !horizon_seconds.is_finite() || horizon_seconds <= 0.0 {
            return Err(RunError {
                message: "portable native LLG checkpoint has an invalid next dt or horizon".to_string(),
            });
        }
        let payload_bytes = u64::try_from(payload.len()).map_err(|_| RunError {
            message: "LLG checkpoint payload exceeds u64".to_string(),
        })?;
        let payload_sha256: [u8; 32] = Sha256::digest(&payload).into();
        if payload_sha256 != self.payload_sha256 {
            return Err(RunError {
                message: "portable native LLG checkpoint payload SHA-256 mismatch".to_string(),
            });
        }
        let info = self.info.into_native();
        if info.schema_version != ffi::FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4
            || info.payload_bytes != payload_bytes
        {
            return Err(RunError {
                message: "portable native LLG checkpoint schema or payload length mismatch".to_string(),
            });
        }
        Ok((
            NativeLlgCheckpointV4 {
                info,
                payload_sha256,
                payload,
            },
            next_dt,
            horizon_seconds,
        ))
    }
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(crate) struct NativeLlgCheckpointV4 {
    pub info: ffi::fullmag_fdm_llg_checkpoint_info_v4,
    pub payload_sha256: [u8; 32],
    pub payload: Vec<u8>,
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeFieldSnapshotScalarType {
    F32,
    F64,
}

#[cfg(feature = "cuda")]
#[derive(Debug, Clone, Copy)]
pub(crate) struct NativeFieldSnapshotInfo {
    pub cell_count: usize,
    pub component_count: usize,
    pub scalar_bytes: usize,
    pub scalar_type: NativeFieldSnapshotScalarType,
}

#[cfg(feature = "cuda")]
#[derive(Debug)]
struct NativeFieldSnapshotReady {
    /// Owned copy of the snapshot bytes, copied from the native buffer at the
    /// FFI boundary.  No raw pointer escapes after `ensure_ready` returns.
    data: Vec<u8>,
    info: NativeFieldSnapshotInfo,
}

#[cfg(feature = "cuda")]
struct NativeMultilayerTensorKernelHost {
    k_xx: Vec<ffi::fullmag_fdm_complex64>,
    k_yy: Vec<ffi::fullmag_fdm_complex64>,
    k_zz: Vec<ffi::fullmag_fdm_complex64>,
    k_xy: Vec<ffi::fullmag_fdm_complex64>,
    k_xz: Vec<ffi::fullmag_fdm_complex64>,
    k_yz: Vec<ffi::fullmag_fdm_complex64>,
}

#[cfg(feature = "cuda")]
#[derive(Debug)]
pub(crate) struct NativeFdmFieldSnapshot {
    handle: *mut ffi::fullmag_fdm_field_snapshot,
    pub name: String,
    pub step: u64,
    pub time: f64,
    pub solver_dt: f64,
    ready: Option<NativeFieldSnapshotReady>,
}

#[cfg(feature = "cuda")]
// SAFETY: `NativeFdmFieldSnapshot` is sent between threads only between its
// construction (on the runner thread) and its consumption (on the writer
// thread).  The native handle is valid for the object's lifetime and is only
// freed via `Drop`.  Snapshot data is copied into `ready.data: Vec<u8>` at the
// FFI boundary, so no aliased raw pointer to CUDA-managed memory is
// reachable from other threads.
unsafe impl Send for NativeFdmFieldSnapshot {}

#[cfg(feature = "cuda")]
#[derive(Debug)]
pub(crate) struct NativeFdmPreviewSnapshot {
    handle: *mut ffi::fullmag_fdm_preview_snapshot,
    request: LivePreviewRequest,
    plan: GridPreviewPlan,
    quantity: String,
    ready: Option<NativeFieldSnapshotReady>,
    torque_inputs: Option<Box<(NativeFdmFieldSnapshot, NativeFdmFieldSnapshot, f64, bool)>>,
}

#[cfg(feature = "cuda")]
// SAFETY: same invariants as `NativeFdmFieldSnapshot` above.
unsafe impl Send for NativeFdmPreviewSnapshot {}

#[cfg(feature = "cuda")]
fn splitmix64_cuda_thermal(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
    z ^ (z >> 31)
}

#[cfg(feature = "cuda")]
fn resolve_cuda_multilayer_thermal_seed(
    temperature: Option<f64>,
    seed_config: Option<&fullmag_ir::ThermalSeedConfig>,
) -> Result<Option<u64>, RunError> {
    let Some(temp) = temperature else {
        return Ok(None);
    };
    if !temp.is_finite() || temp < 0.0 {
        return Err(RunError {
            message: format!("invalid multilayer CUDA thermal temperature {temp}"),
        });
    }
    if temp <= 0.0 {
        return Ok(None);
    }
    if let Some(stream) = seed_config.and_then(|config| {
        config.runtime_stream.filter(|stream| config.resolved_seed() == Some(stream.resolved_seed))
    }) {
        if stream.resolved_seed == 0 {
            return Err(RunError { message: "thermal continuation requires a nonzero resolved seed".into() });
        }
        return Ok(Some(stream.resolved_seed));
    }
    let seed = match seed_config.map(|cfg| (cfg.policy, cfg.seed)) {
        Some((fullmag_ir::SeedPolicy::Fixed, Some(seed))) if seed > 0 => seed,
        Some((fullmag_ir::SeedPolicy::Fixed, _)) => {
            return Err(RunError {
                message: "multilayer CUDA thermal Fixed seed policy requires positive seed > 0"
                    .to_string(),
            });
        }
        Some((fullmag_ir::SeedPolicy::SystemEntropy, _)) | None => {
            let raw = uuid::Uuid::new_v4().as_u128();
            let mixed = splitmix64_cuda_thermal((raw as u64) ^ ((raw >> 64) as u64));
            if mixed == 0 {
                0x9E3779B97F4A7C15
            } else {
                mixed
            }
        }
    };
    Ok(Some(seed))
}

#[cfg(feature = "cuda")]
impl NativeFdmBackend {
    pub(crate) fn resolved_thermal_seed(&self) -> Option<u64> {
        self.resolved_thermal_seed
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

    pub fn create_multilayer_v2(plan: &fullmag_ir::FdmMultilayerPlanIR) -> Result<Self, RunError> {
        reject_cuda_multilayer_containment(plan.enable_demag, &plan.mode, &plan.layers)?;
        if let Some(message) = fullmag_plan::fdm_multilayer_cuda_aligned_embedding_error(plan) {
            return Err(RunError { message });
        }
        let thermal_active = match plan.temperature {
            Some(temp) => {
                if !temp.is_finite() || temp < 0.0 {
                    return Err(RunError {
                        message: format!("invalid multilayer CUDA thermal temperature {temp}"),
                    });
                }
                temp > 0.0
            }
            None => false,
        };
        if thermal_active {
            if plan.precision != fullmag_ir::ExecutionPrecision::Double {
                return Err(RunError {
                    message: "fdm_cuda_multilayer_thermal_fp32_unqualified: multilayer CUDA thermal noise requires FP64 (Double) precision".to_string(),
                });
            }
            if plan.integrator != fullmag_ir::IntegratorChoice::Heun
                || plan.relaxation.is_some()
            {
                return Err(RunError {
                    message: format!(
                        "fdm_cuda_multilayer_thermal_integrator_unqualified: multilayer CUDA thermal noise requires dynamic fixed-step Heun, got {:?}",
                        plan.integrator
                    ),
                });
            }
        }
        let resolved_thermal_seed = resolve_cuda_multilayer_thermal_seed(
            plan.temperature,
            plan.thermal_seed_config.as_ref(),
        )?;
        let centered_aligned_multilayer = plan.enable_demag
            && plan.mode == "three_d"
            && plan.layers.iter().any(|l| l.transfer_kind == "push_pull")
            && plan.layers.first().is_some_and(|first| {
                plan.layers.iter().all(|layer| {
                    if layer.convolution_grid != first.convolution_grid
                        || layer.convolution_cell_size != first.convolution_cell_size
                    {
                        return false;
                    }
                    if layer.transfer_kind == "identity" {
                        return layer.native_grid == layer.convolution_grid
                            && layer.native_cell_size == layer.convolution_cell_size;
                    }
                    if layer.transfer_kind != "push_pull" {
                        return false;
                    }
                    let same_cell = (0..3).all(|axis| {
                        let c = layer.convolution_cell_size[axis];
                        (layer.native_cell_size[axis] - c).abs() <= 1e-12 * c.abs().max(1e-30)
                    });
                    if !same_cell
                        || layer.native_grid[0] > layer.convolution_grid[0]
                        || layer.native_grid[1] > layer.convolution_grid[1]
                        || layer.native_grid[2] > layer.convolution_grid[2]
                        || (layer.convolution_grid[0] - layer.native_grid[0]) % 2 != 0
                        || (layer.convolution_grid[1] - layer.native_grid[1]) % 2 != 0
                    {
                        return false;
                    }
                    let pad_x = (layer.convolution_grid[0] - layer.native_grid[0]) as f64 * 0.5
                        * layer.convolution_cell_size[0];
                    let pad_y = (layer.convolution_grid[1] - layer.native_grid[1]) as f64 * 0.5
                        * layer.convolution_cell_size[1];
                    let z_off = ((layer.native_origin[2] - layer.convolution_origin[2])
                        / layer.convolution_cell_size[2])
                        .round() as i32;
                    z_off == 0
                        && (layer.native_origin[0] - (layer.convolution_origin[0] + pad_x)).abs()
                            <= 1e-12 * layer.convolution_cell_size[0]
                        && (layer.native_origin[1] - (layer.convolution_origin[1] + pad_y)).abs()
                            <= 1e-12 * layer.convolution_cell_size[1]
                        && (layer.native_origin[2] - layer.convolution_origin[2]).abs()
                            <= 1e-12 * layer.convolution_cell_size[2]
                })
            });
        validate_multilayer_grid_budget(
            plan,
            fullmag_fdm_demag::KernelAdmissionModel::CudaAbiV2PairPayload,
        )?;
        if plan
            .layers
            .iter()
            .any(fullmag_plan::fdm_layer_has_spatial_material_fields)
            && plan.precision != fullmag_ir::ExecutionPrecision::Double
        {
            return Err(RunError {
                message: "fdm_cuda_multilayer_material_field_unqualified: spatial material fields on native CUDA require Double (FP64) precision".to_string(),
            });
        }

        let precision = match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_SINGLE
            }
            fullmag_ir::ExecutionPrecision::Double => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_DOUBLE
            }
        };

        let integrator = match plan.integrator {
            fullmag_ir::IntegratorChoice::Heun => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_HEUN
            }
            fullmag_ir::IntegratorChoice::Rk4 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK4
            }
            fullmag_ir::IntegratorChoice::Rk23 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK23
            }
            fullmag_ir::IntegratorChoice::Rk45 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_DP45
            }
            fullmag_ir::IntegratorChoice::Abm3 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_ABM3
            }
        };

        let magnetization_storage = plan
            .layers
            .iter()
            .map(|layer| flatten_vectors_f64(&layer.initial_magnetization))
            .collect::<Vec<_>>();
        let active_mask_storage = plan
            .layers
            .iter()
            .map(|layer| {
                layer.native_active_mask.as_ref().map(|mask| {
                    mask.iter()
                        .map(|is_active| if *is_active { 1u8 } else { 0u8 })
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();

        let layer_descs = plan
            .layers
            .iter()
            .enumerate()
            .map(|(index, layer)| {
                let z_offset_cells = ((layer.native_origin[2] - layer.convolution_origin[2])
                    / layer.convolution_cell_size[2])
                    .round() as i32;
                let (convolution_grid, transfer_kind) = if !plan.enable_demag {
                    (
                        ffi_grid(layer.native_grid, layer.native_cell_size),
                        ffi::fullmag_fdm_transfer_kind::FULLMAG_FDM_TRANSFER_IDENTITY,
                    )
                } else {
                    (
                        ffi_grid(layer.convolution_grid, layer.convolution_cell_size),
                        if centered_aligned_multilayer && layer.transfer_kind == "push_pull" {
                            ffi::fullmag_fdm_transfer_kind::FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED
                        } else {
                            ffi_transfer_kind(&layer.transfer_kind)?
                        },
                    )
                };
                Ok(ffi::fullmag_fdm_layer_desc_v2 {
                    native_grid: ffi_grid(layer.native_grid, layer.native_cell_size),
                    convolution_grid,
                    transfer_kind,
                    layer_index: index as u32,
                    z_offset_cells,
                    material: ffi::fullmag_fdm_material_desc {
                        saturation_magnetisation: layer.material.saturation_magnetisation,
                        exchange_stiffness: layer.material.exchange_stiffness,
                        damping: layer.material.damping,
                        gyromagnetic_ratio: plan.gyromagnetic_ratio,
                    },
                    has_uniaxial_anisotropy: if layer.material.uniaxial_anisotropy_ku1.is_some()
                        || layer.material.uniaxial_anisotropy_ku2.is_some()
                        || layer.material.ku1_field.is_some()
                        || layer.material.ku2_field.is_some()
                        || layer.material.anisotropy_axis_field.is_some()
                    {
                        1
                    } else {
                        0
                    },
                    uniaxial_anisotropy_constant: layer
                        .material
                        .uniaxial_anisotropy_ku1
                        .unwrap_or(0.0),
                    uniaxial_anisotropy_k2: layer.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                    anisotropy_axis: layer.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                    has_cubic_anisotropy: if layer.material.cubic_anisotropy_kc1.is_some()
                        || layer.material.cubic_anisotropy_kc2.is_some()
                        || layer.material.cubic_anisotropy_kc3.is_some()
                    {
                        1
                    } else {
                        0
                    },
                    cubic_kc1: layer.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                    cubic_kc2: layer.material.cubic_anisotropy_kc2.unwrap_or(0.0),
                    cubic_kc3: layer.material.cubic_anisotropy_kc3.unwrap_or(0.0),
                    cubic_axis1: layer
                        .material
                        .cubic_anisotropy_axis1
                        .unwrap_or([1.0, 0.0, 0.0]),
                    cubic_axis2: layer
                        .material
                        .cubic_anisotropy_axis2
                        .unwrap_or([0.0, 1.0, 0.0]),
                    initial_magnetization_xyz: magnetization_storage[index].as_ptr(),
                    initial_magnetization_len: magnetization_storage[index].len() as u64,
                    active_mask: active_mask_storage[index]
                        .as_ref()
                        .map_or(std::ptr::null(), |mask| mask.as_ptr()),
                    active_mask_len: active_mask_storage[index]
                        .as_ref()
                        .map_or(0, |mask| mask.len() as u64),
                })
            })
            .collect::<Result<Vec<_>, RunError>>()?;

        let conv_grid = [
            plan.common_cells[0] as usize,
            plan.common_cells[1] as usize,
            plan.common_cells[2] as usize,
        ];
        let conv_cell_size = plan
            .layers
            .first()
            .map(|layer| layer.convolution_cell_size)
            .unwrap_or([1.0, 1.0, 1.0]);

        let is_two_d_stack = plan.mode == "two_d_stack";
        let periodic_images = plan.resolved_periodic_images.as_ref().map(|policy| {
            let [ix, iy, _] = policy.resolved_image_counts;
            [ix, iy]
        });
        let mut kernel_payloads = Vec::new();
        let mut kernel_descs = Vec::new();
        let mut common_fft_shape: Option<[usize; 3]> = None;
        if plan.enable_demag {
            kernel_payloads.reserve(plan.layers.len() * plan.layers.len());
            for (src_index, src_layer) in plan.layers.iter().enumerate() {
                let src_kernel_cell = if is_two_d_stack {
                    [
                        conv_cell_size[0],
                        conv_cell_size[1],
                        src_layer.native_cell_size[2],
                    ]
                } else {
                    conv_cell_size
                };
                let src_scratch_volume =
                    conv_cell_size[0] * conv_cell_size[1] * conv_cell_size[2];
                let src_kernel_volume =
                    src_kernel_cell[0] * src_kernel_cell[1] * src_kernel_cell[2];
                let kernel_density_scale = src_scratch_volume / src_kernel_volume;
                for (dst_index, dst_layer) in plan.layers.iter().enumerate() {
                    let dst_kernel_cell = if is_two_d_stack {
                        [
                            conv_cell_size[0],
                            conv_cell_size[1],
                            dst_layer.native_cell_size[2],
                        ]
                    } else {
                        conv_cell_size
                    };
                    let offset = [
                        dst_layer.convolution_origin[0] - src_layer.convolution_origin[0]
                            + 0.5 * (dst_kernel_cell[0] - src_kernel_cell[0]),
                        dst_layer.convolution_origin[1] - src_layer.convolution_origin[1]
                            + 0.5 * (dst_kernel_cell[1] - src_kernel_cell[1]),
                        dst_layer.convolution_origin[2] - src_layer.convolution_origin[2]
                            + 0.5 * (dst_kernel_cell[2] - src_kernel_cell[2]),
                    ];
                    let z_shift = offset[2];
                    let has_general_shift = is_two_d_stack
                        || src_kernel_cell != dst_kernel_cell
                        || offset[0] != 0.0
                        || offset[1] != 0.0;
                    let mut kernel = if let Some(images) = periodic_images {
                        fullmag_fdm_demag::try_compute_periodic_xy_kernel_smooth(
                            conv_grid,
                            conv_cell_size,
                            dst_layer.native_origin[2] - src_layer.native_origin[2],
                            images,
                        )
                        .map_err(|error| RunError {
                            message: format!(
                                "CUDA FDM periodic kernel for layer {src_index} → {dst_index}: {error}"
                            ),
                        })?
                    } else if has_general_shift {
                        fullmag_fdm_demag::try_compute_shifted_kernel_pair_smooth(
                            conv_grid,
                            src_kernel_cell,
                            dst_kernel_cell,
                            offset,
                        )
                        .map_err(|error| RunError {
                            message: format!(
                                "CUDA FDM shifted kernel pair for layer {src_index} → {dst_index}: {error}"
                            ),
                        })?
                    } else if src_index == dst_index {
                        fullmag_fdm_demag::compute_exact_self_kernel_smooth(
                            conv_grid[0],
                            conv_grid[1],
                            conv_grid[2],
                            conv_cell_size[0],
                            conv_cell_size[1],
                            conv_cell_size[2],
                        )
                    } else {
                        fullmag_fdm_demag::compute_shifted_kernel_smooth(
                            conv_grid,
                            conv_cell_size,
                            z_shift,
                        )
                    };
                    if (kernel_density_scale - 1.0).abs() > 0.0 {
                        for comp in [
                            &mut kernel.k_xx,
                            &mut kernel.k_yy,
                            &mut kernel.k_zz,
                            &mut kernel.k_xy,
                            &mut kernel.k_xz,
                            &mut kernel.k_yz,
                        ] {
                            for v in comp.iter_mut() {
                                *v *= kernel_density_scale;
                            }
                        }
                    }
                    if common_fft_shape.is_none() {
                        common_fft_shape = Some(kernel.fft_shape);
                    }
                    kernel_payloads.push(NativeMultilayerTensorKernelHost {
                        k_xx: ffi_complex64_vec(&kernel.k_xx),
                        k_yy: ffi_complex64_vec(&kernel.k_yy),
                        k_zz: ffi_complex64_vec(&kernel.k_zz),
                        k_xy: ffi_complex64_vec(&kernel.k_xy),
                        k_xz: ffi_complex64_vec(&kernel.k_xz),
                        k_yz: ffi_complex64_vec(&kernel.k_yz),
                    });
                    let payload = kernel_payloads.last().expect("just pushed kernel payload");
                    kernel_descs.push(ffi::fullmag_fdm_tensor_kernel_desc_v2 {
                        fft_grid: ffi_grid(
                            [
                                kernel.fft_shape[0] as u32,
                                kernel.fft_shape[1] as u32,
                                kernel.fft_shape[2] as u32,
                            ],
                            conv_cell_size,
                        ),
                        dst_layer: dst_index as u32,
                        src_layer: src_index as u32,
                        z_shift_meters: z_shift,
                        kernel_xx: payload.k_xx.as_ptr(),
                        kernel_yy: payload.k_yy.as_ptr(),
                        kernel_zz: payload.k_zz.as_ptr(),
                        kernel_xy: payload.k_xy.as_ptr(),
                        kernel_xz: payload.k_xz.as_ptr(),
                        kernel_yz: payload.k_yz.as_ptr(),
                        kernel_len: payload.k_xx.len() as u64,
                    });
                }
            }
        }

        let plan_desc = ffi::fullmag_fdm_multilayer_plan_desc_v2 {
            kind: ffi::fullmag_fdm_plan_kind::FULLMAG_FDM_PLAN_MULTILAYER_CONV,
            precision,
            integrator,
            disable_precession: if llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()) {
                1
            } else {
                0
            },
            enable_exchange: if plan.enable_exchange { 1 } else { 0 },
            enable_demag: if plan.enable_demag { 1 } else { 0 },
            has_external_field: if plan.external_field.is_some() { 1 } else { 0 },
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),
            has_interfacial_dmi: if plan.interfacial_dmi.is_some()
                || plan
                    .layers
                    .iter()
                    .any(|layer| layer.material.dmi_vector_field.is_some())
            {
                1
            } else {
                0
            },
            dmi_d_interfacial: plan.interfacial_dmi.unwrap_or(0.0),
            has_bulk_dmi: if plan.bulk_dmi.is_some() { 1 } else { 0 },
            dmi_d_bulk: plan.bulk_dmi.unwrap_or(0.0),
            layers: layer_descs.as_ptr(),
            layer_count: layer_descs.len() as u32,
            kernels: if kernel_descs.is_empty() {
                std::ptr::null()
            } else {
                kernel_descs.as_ptr()
            },
            kernel_count: kernel_descs.len() as u32,
            adaptive_max_error: 0.0,
            adaptive_dt_min: 0.0,
            adaptive_dt_max: 0.0,
            adaptive_headroom: 0.0,
            stats_mode: ffi::fullmag_fdm_stats_mode::FULLMAG_FDM_STATS_FULL,
            stats_stride: 1,
        };

        let handle = unsafe { ffi::fullmag_fdm_backend_create_v2(&plan_desc) };
        if handle.is_null() {
            return Err(RunError {
                message: "CUDA FDM backend_create_v2 returned null".to_string(),
            });
        }

        let err = unsafe { ffi::fullmag_fdm_backend_last_error(handle) };
        if !err.is_null() {
            let msg = unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string();
            if !msg.contains(
                "native Heun/RK4/fixed-step RK23 timestep with optional demag and layer-local exchange is available",
            ) && !msg
                .contains("native Heun timestep with demag and layer-local exchange is available")
                && !msg.contains("native demag-only Heun timestep is available")
            {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message: msg });
            }
        }

        if periodic_images.is_some() {
            let status = unsafe { ffi::fullmag_fdm_backend_set_multilayer_xy_periodic_v1(handle) };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let error = ffi::fullmag_fdm_backend_last_error(handle);
                    if error.is_null() {
                        "CUDA FDM multilayer failed to configure XY periodicity".to_string()
                    } else {
                        CStr::from_ptr(error).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if plan.enable_demag && !centered_aligned_multilayer {
            if let Some(fft_shape) = common_fft_shape {
                let real_pitch_x = 2 * (fft_shape[0] / 2 + 1);
                let fft_py = fft_shape[1];
                for (index, layer) in plan.layers.iter().enumerate() {
                    if layer.transfer_kind != "push_pull" {
                        continue;
                    }
                    let transfer = fullmag_fdm_demag::VolumeWeightedTransfer::new(
                        [
                            layer.native_grid[0] as usize,
                            layer.native_grid[1] as usize,
                            layer.native_grid[2] as usize,
                        ],
                        layer.native_cell_size,
                        layer.native_origin,
                        [
                            layer.convolution_grid[0] as usize,
                            layer.convolution_grid[1] as usize,
                            layer.convolution_grid[2] as usize,
                        ],
                        layer.convolution_cell_size,
                        layer.convolution_origin,
                        fullmag_fdm_demag::TransferBoundaryPolicy::OPEN,
                    )
                    .map_err(|error| {
                        unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                        RunError {
                            message: format!(
                                "CUDA FDM volume-weighted transfer for layer '{}': {error}",
                                layer.layer_id
                            ),
                        }
                    })?;
                    let (push_off, push_idx, push_w, pull_off, pull_idx, pull_w) =
                        transfer.export_push_and_pull_csr(real_pitch_x, fft_py);
                    let status = unsafe {
                        ffi::fullmag_fdm_backend_set_multilayer_layer_volume_transfer_v1(
                            handle,
                            index as u32,
                            push_off.as_ptr(),
                            if push_idx.is_empty() {
                                std::ptr::null()
                            } else {
                                push_idx.as_ptr()
                            },
                            if push_w.is_empty() {
                                std::ptr::null()
                            } else {
                                push_w.as_ptr()
                            },
                            (push_off.len() - 1) as u64,
                            push_idx.len() as u64,
                            pull_off.as_ptr(),
                            if pull_idx.is_empty() {
                                std::ptr::null()
                            } else {
                                pull_idx.as_ptr()
                            },
                            if pull_w.is_empty() {
                                std::ptr::null()
                            } else {
                                pull_w.as_ptr()
                            },
                            (pull_off.len() - 1) as u64,
                            pull_idx.len() as u64,
                        )
                    };
                    if status != ffi::FULLMAG_FDM_OK {
                        let message = unsafe {
                            let error = ffi::fullmag_fdm_backend_last_error(handle);
                            if error.is_null() {
                                format!(
                                    "CUDA FDM multilayer failed to upload volume transfer for layer '{}'",
                                    layer.layer_id
                                )
                            } else {
                                CStr::from_ptr(error).to_string_lossy().into_owned()
                            }
                        };
                        unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                        return Err(RunError { message });
                    }
                }
            }
        }

        let spatial_layers = plan
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| fullmag_plan::fdm_layer_has_spatial_material_fields(layer))
            .collect::<Vec<_>>();
        if !spatial_layers.is_empty() {
            if plan.precision != fullmag_ir::ExecutionPrecision::Double {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError {
                    message: "fdm_cuda_multilayer_material_field_unqualified: spatial material fields on native CUDA require Double (FP64) precision".to_string(),
                });
            }
            let capabilities = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
            if (capabilities & ffi::FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1) == 0 {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cuda_spatial_material_fields_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1".to_string(),
                });
            }
            let mut axis_storage: Vec<Option<Vec<f64>>> = Vec::with_capacity(spatial_layers.len());
            for &(_, layer) in &spatial_layers {
                let expected = (layer.native_grid[0] as usize)
                    .saturating_mul(layer.native_grid[1] as usize)
                    .saturating_mul(layer.native_grid[2] as usize);
                let len_bad = layer.material.ms_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.a_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.alpha_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.ku1_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.ku2_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.anisotropy_axis_field.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.exchange_face_x_plus.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.exchange_face_y_plus.as_ref().is_some_and(|v| v.len() != expected)
                    || layer.material.exchange_face_z_plus.as_ref().is_some_and(|v| v.len() != expected);
                let has_xp = layer.material.exchange_face_x_plus.is_some();
                let has_yp = layer.material.exchange_face_y_plus.is_some();
                let has_zp = layer.material.exchange_face_z_plus.is_some();
                if len_bad || ((has_xp || has_yp || has_zp) && !(has_xp && has_yp && has_zp)) {
                    unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                    return Err(RunError {
                        message: format!(
                            "multilayer layer '{}' spatial material fields have mismatched length or partial exchange faces",
                            layer.layer_id
                        ),
                    });
                }
                axis_storage.push(layer.material.anisotropy_axis_field.as_ref().map(|axes| {
                    axes.iter().flat_map(|axis| axis.iter().copied()).collect()
                }));
            }
            let entries = spatial_layers
                .iter()
                .zip(&axis_storage)
                .map(|(&(layer_index, layer), axis_flat)| {
                    let expected = (layer.native_grid[0] as u64)
                        * (layer.native_grid[1] as u64)
                        * (layer.native_grid[2] as u64);
                    ffi::fullmag_fdm_layer_spatial_material_v1 {
                        layer_index: layer_index as u32,
                        reserved0: 0,
                        cell_count: expected,
                        ms_field: layer
                            .material
                            .ms_field
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        a_field: layer
                            .material
                            .a_field
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        alpha_field: layer
                            .material
                            .alpha_field
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        ku1_field: layer
                            .material
                            .ku1_field
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        ku2_field: layer
                            .material
                            .ku2_field
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        anisotropy_axis_xyz: axis_flat
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        exchange_face_x_plus: layer
                            .material
                            .exchange_face_x_plus
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        exchange_face_y_plus: layer
                            .material
                            .exchange_face_y_plus
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        exchange_face_z_plus: layer
                            .material
                            .exchange_face_z_plus
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                    }
                })
                .collect::<Vec<_>>();
            let descriptor = ffi::fullmag_fdm_multilayer_spatial_material_fields_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1,
                struct_size: std::mem::size_of::<
                    ffi::fullmag_fdm_multilayer_spatial_material_fields_desc_v1,
                >() as u32,
                layers: entries.as_ptr(),
                entry_count: entries.len() as u32,
                reserved0: 0,
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(
                    handle,
                    &descriptor,
                )
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to upload multilayer spatial material fields to CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        let has_plan_non_z_dmi_normal = plan.dmi_interface_normal.is_some_and(|n| {
            n[0].abs() > 1e-12 || n[1].abs() > 1e-12 || (n[2] - 1.0).abs() > 1e-12
        });
        let curvilinear_dmi_layers: Vec<(usize, &fullmag_ir::FdmLayerPlanIR)> = plan
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| {
                layer.material.dmi_vector_field.is_some()
                    || (has_plan_non_z_dmi_normal && plan.interfacial_dmi.is_some())
            })
            .collect();
        if !curvilinear_dmi_layers.is_empty() {
            if plan.precision != fullmag_ir::ExecutionPrecision::Double {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError {
                    message: "spatial_material_requires_fp64: curvilinear interfacial DMI on native CUDA multilayer requires Double (FP64) precision".to_string(),
                });
            }
            let capabilities = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
            if (capabilities & ffi::FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1) == 0 {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cuda_curvilinear_dmi_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1".to_string(),
                });
            }
            let mut dmi_storage: Vec<Option<Vec<f64>>> =
                Vec::with_capacity(curvilinear_dmi_layers.len());
            for &(_, layer) in &curvilinear_dmi_layers {
                let expected = (layer.native_grid[0] as usize)
                    .saturating_mul(layer.native_grid[1] as usize)
                    .saturating_mul(layer.native_grid[2] as usize);
                if layer
                    .material
                    .dmi_vector_field
                    .as_ref()
                    .is_some_and(|v| v.len() != expected)
                {
                    unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                    return Err(RunError {
                        message: format!(
                            "multilayer layer '{}' dmi_vector_field length mismatch",
                            layer.layer_id
                        ),
                    });
                }
                dmi_storage.push(layer.material.dmi_vector_field.as_ref().map(|vecs| {
                    vecs.iter().flat_map(|v| v.iter().copied()).collect()
                }));
            }
            let entries = curvilinear_dmi_layers
                .iter()
                .zip(&dmi_storage)
                .map(|(&(layer_index, layer), dmi_flat)| {
                    let expected = (layer.native_grid[0] as u64)
                        * (layer.native_grid[1] as u64)
                        * (layer.native_grid[2] as u64);
                    ffi::fullmag_fdm_layer_curvilinear_dmi_v1 {
                        layer_index: layer_index as u32,
                        has_uniform_normal: u32::from(plan.dmi_interface_normal.is_some()),
                        cell_count: expected,
                        uniform_normal_xyz: plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]),
                        dmi_vector_xyz: dmi_flat
                            .as_ref()
                            .map_or(std::ptr::null(), |v| v.as_ptr()),
                        dmi_vector_len: dmi_flat.as_ref().map_or(0, |v| v.len() as u64),
                    }
                })
                .collect::<Vec<_>>();
            let descriptor = ffi::fullmag_fdm_multilayer_curvilinear_dmi_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_MULTILAYER_CURVILINEAR_DMI_ABI_V1,
                struct_size: std::mem::size_of::<
                    ffi::fullmag_fdm_multilayer_curvilinear_dmi_desc_v1,
                >() as u32,
                layers: entries.as_ptr(),
                entry_count: entries.len() as u32,
                reserved0: 0,
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_multilayer_curvilinear_dmi_v1(handle, &descriptor)
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to upload multilayer curvilinear DMI to CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        let has_explicit_layer_dmi = plan
            .layers
            .iter()
            .any(|layer| layer.rotated_interfacial_dmi.is_some());
        if !has_explicit_layer_dmi {
            if let Some(dmi_d) = plan.rotated_interfacial_dmi {
            let descriptor = ffi::fullmag_fdm_rotated_interfacial_dmi_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_rotated_interfacial_dmi_desc_v1>()
                    as u32,
                has_rotated_interfacial_dmi: 1,
                reserved0: 0,
                dmi_d_rotated_interfacial: dmi_d,
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(handle, &descriptor)
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to configure rotated interfacial DMI on CUDA FDM multilayer backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().to_string()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
            }
        }

        let layer_dmi_overrides = plan
            .layers
            .iter()
            .enumerate()
            .filter_map(|(layer_index, layer)| {
                let dmi_d = if has_explicit_layer_dmi {
                    layer.rotated_interfacial_dmi.or(plan.rotated_interfacial_dmi)
                } else {
                    layer.rotated_interfacial_dmi
                }?;
                Some({
                    let active = dmi_d != 0.0;
                    ffi::fullmag_fdm_rotated_interfacial_dmi_layer_v1 {
                        layer_index: layer_index as u32,
                        has_rotated_interfacial_dmi: i32::from(active),
                        reserved0: 0,
                        dmi_d_rotated_interfacial: if active { dmi_d } else { 0.0 },
                    }
                })
            })
            .collect::<Vec<_>>();
        if !layer_dmi_overrides.is_empty() {
            let descriptor = ffi::fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_LAYERS_ABI_V1,
                struct_size: std::mem::size_of::<
                    ffi::fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1,
                >() as u32,
                layers: layer_dmi_overrides.as_ptr(),
                entry_count: layer_dmi_overrides.len() as u32,
                reserved0: 0,
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
                    handle,
                    &descriptor,
                )
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to configure per-layer rotated interfacial DMI on CUDA FDM multilayer backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().to_string()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if !plan.interlayer_couplings.is_empty()
            || !plan.exchange_bias_interfaces.is_empty()
            || !plan.interfacial_anisotropies.is_empty()
        {
            let slice_len_mismatch = plan.interlayer_couplings.iter().any(|iec| {
                iec.lower_cell_ids.len() != iec.face_areas_m2.len()
                    || iec.upper_cell_ids.len() != iec.face_areas_m2.len()
            }) || plan
                .exchange_bias_interfaces
                .iter()
                .any(|eb| eb.target_cell_ids.len() != eb.face_areas_m2.len())
                || plan
                    .interfacial_anisotropies
                    .iter()
                    .any(|ipma| ipma.target_cell_ids.len() != ipma.face_areas_m2.len());
            if slice_len_mismatch {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError {
                    message: "MTJ interface resolved cell/area array lengths do not match"
                        .to_string(),
                });
            }

            let iec_descs: Vec<ffi::fullmag_fdm_mtj_iec_desc_v1> = plan
                .interlayer_couplings
                .iter()
                .map(|iec| {
                    let pair_count = u32::try_from(iec.face_areas_m2.len()).map_err(|_| RunError {
                        message: format!(
                            "MTJ IEC interface '{}' pair_count exceeds u32",
                            iec.coupling_id
                        ),
                    })?;
                    Ok(ffi::fullmag_fdm_mtj_iec_desc_v1 {
                        base: ffi::fullmag_mtj_interlayer_exchange_desc_v1 {
                            prefix: ffi::fullmag_abi_prefix_v1 {
                                abi_version: ffi::FULLMAG_MTJ_ABI_V1,
                                struct_version: ffi::FULLMAG_MTJ_STRUCT_VERSION_V1,
                                struct_size: std::mem::size_of::<
                                    ffi::fullmag_mtj_interlayer_exchange_desc_v1,
                                >() as u32,
                                reserved_flags: 0,
                                required_features: ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY
                                    | ffi::FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE,
                                reserved0: 0,
                            },
                            pair_count,
                            pointer_space: ffi::FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY,
                            reserved1: 0,
                            lower_cell_or_node_ids: if iec.lower_cell_ids.is_empty() {
                                std::ptr::null()
                            } else {
                                iec.lower_cell_ids.as_ptr()
                            },
                            upper_cell_or_node_ids: if iec.upper_cell_ids.is_empty() {
                                std::ptr::null()
                            } else {
                                iec.upper_cell_ids.as_ptr()
                            },
                            face_area_m2: if iec.face_areas_m2.is_empty() {
                                std::ptr::null()
                            } else {
                                iec.face_areas_m2.as_ptr()
                            },
                            j1_j_per_m2: iec.j1_j_per_m2,
                            j2_j_per_m2: iec.j2_j_per_m2,
                        },
                        lower_layer_index: iec.lower_layer_index,
                        upper_layer_index: iec.upper_layer_index,
                    })
                })
                .collect::<Result<Vec<_>, RunError>>()
                .inspect_err(|_| unsafe { ffi::fullmag_fdm_backend_destroy(handle) })?;

            let eb_descs: Vec<ffi::fullmag_fdm_mtj_eb_desc_v1> = plan
                .exchange_bias_interfaces
                .iter()
                .map(|eb| {
                    let face_count = u32::try_from(eb.face_areas_m2.len()).map_err(|_| RunError {
                        message: format!(
                            "MTJ exchange bias interface '{}' face_count exceeds u32",
                            eb.id
                        ),
                    })?;
                    Ok(ffi::fullmag_fdm_mtj_eb_desc_v1 {
                        base: ffi::fullmag_mtj_exchange_bias_desc_v1 {
                            prefix: ffi::fullmag_abi_prefix_v1 {
                                abi_version: ffi::FULLMAG_MTJ_ABI_V1,
                                struct_version: ffi::FULLMAG_MTJ_STRUCT_VERSION_V1,
                                struct_size: std::mem::size_of::<
                                    ffi::fullmag_mtj_exchange_bias_desc_v1,
                                >() as u32,
                                reserved_flags: 0,
                                required_features: ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY
                                    | ffi::FULLMAG_MTJ_FEAT_EXCHANGE_BIAS,
                                reserved0: 0,
                            },
                            af_model: ffi::FULLMAG_MTJ_AF_MODEL_STATIC_UNIDIRECTIONAL,
                            face_count,
                            pointer_space: ffi::FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY,
                            reserved1: 0,
                            j_eb_j_per_m2: eb.j_eb_j_per_m2,
                            k_rot_j_per_m2: eb.k_rot_j_per_m2,
                            direction_unit: eb.direction_unit,
                            af_thickness_m: 0.0,
                            af_anisotropy_j_per_m3: 0.0,
                            target_cell_or_node_ids: if eb.target_cell_ids.is_empty() {
                                std::ptr::null()
                            } else {
                                eb.target_cell_ids.as_ptr()
                            },
                            face_area_m2: if eb.face_areas_m2.is_empty() {
                                std::ptr::null()
                            } else {
                                eb.face_areas_m2.as_ptr()
                            },
                        },
                        target_layer_index: eb.target_layer_index,
                        reserved0: 0,
                    })
                })
                .collect::<Result<Vec<_>, RunError>>()
                .inspect_err(|_| unsafe { ffi::fullmag_fdm_backend_destroy(handle) })?;

            let ipma_descs: Vec<ffi::fullmag_fdm_mtj_ipma_desc_v1> = plan
                .interfacial_anisotropies
                .iter()
                .enumerate()
                .map(|(ipma_index, ipma)| {
                    let face_count =
                        u32::try_from(ipma.face_areas_m2.len()).map_err(|_| RunError {
                            message: format!(
                                "MTJ iPMA interface '{}' face_count exceeds u32",
                                ipma.id
                            ),
                        })?;
                    let vcma_binding = plan.mtj_transport.as_ref().and_then(|tr| {
                        tr.vcma_bindings
                            .iter()
                            .find(|binding| binding.ipma_index as usize == ipma_index)
                    });
                    let (vcma_enabled, vcma_xi_j_per_v_m, barrier_thickness_m) = match vcma_binding
                    {
                        Some(binding) => (
                            1u32,
                            binding.vcma_xi_j_per_v_m,
                            binding.barrier_thickness_m,
                        ),
                        None => (0u32, 0.0, 0.0),
                    };
                    Ok(ffi::fullmag_fdm_mtj_ipma_desc_v1 {
                        base: ffi::fullmag_mtj_interfacial_anisotropy_desc_v1 {
                            prefix: ffi::fullmag_abi_prefix_v1 {
                                abi_version: ffi::FULLMAG_MTJ_ABI_V1,
                                struct_version: ffi::FULLMAG_MTJ_STRUCT_VERSION_V1,
                                struct_size: std::mem::size_of::<
                                    ffi::fullmag_mtj_interfacial_anisotropy_desc_v1,
                                >() as u32,
                                reserved_flags: 0,
                                required_features: ffi::FULLMAG_MTJ_FEAT_STRICT_RESIDENCY
                                    | ffi::FULLMAG_MTJ_FEAT_IPMA_VCMA,
                                reserved0: 0,
                            },
                            face_count,
                            vcma_enabled,
                            pointer_space: ffi::FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY,
                            reserved1: 0,
                            k_s_j_per_m2: ipma.k_s_j_per_m2,
                            vcma_xi_j_per_v_m,
                            barrier_thickness_m,
                            normal_unit: ipma.normal_unit,
                            target_cell_or_node_ids: if ipma.target_cell_ids.is_empty() {
                                std::ptr::null()
                            } else {
                                ipma.target_cell_ids.as_ptr()
                            },
                            face_area_m2: if ipma.face_areas_m2.is_empty() {
                                std::ptr::null()
                            } else {
                                ipma.face_areas_m2.as_ptr()
                            },
                        },
                        target_layer_index: ipma.target_layer_index,
                        reserved0: 0,
                    })
                })
                .collect::<Result<Vec<_>, RunError>>()
                .inspect_err(|_| unsafe { ffi::fullmag_fdm_backend_destroy(handle) })?;

            let iec_ptr = if iec_descs.is_empty() {
                std::ptr::null()
            } else {
                iec_descs.as_ptr()
            };
            let eb_ptr = if eb_descs.is_empty() {
                std::ptr::null()
            } else {
                eb_descs.as_ptr()
            };
            let ipma_ptr = if ipma_descs.is_empty() {
                std::ptr::null()
            } else {
                ipma_descs.as_ptr()
            };
            let samples = crate::iec_samples::pack(1, plan.interlayer_couplings.iter().map(|c| (
                c.face_areas_m2.len(), c.j1_j_per_m2, c.j2_j_per_m2,
                c.local_samples.as_slice(), c.spacer.as_ref(),
            ))).inspect_err(|_| unsafe { ffi::fullmag_fdm_backend_destroy(handle) })?;
            let status = unsafe {
                if let Some(local) = &samples {
                    ffi::fullmag_fdm_backend_set_multilayer_mtj_v2(
                        handle, iec_ptr, iec_descs.len() as u32, eb_ptr, eb_descs.len() as u32,
                        ipma_ptr, ipma_descs.len() as u32, local.j1.len() as u64,
                        local.j1.as_ptr(), local.j2.as_ptr(),
                    )
                } else {
                    ffi::fullmag_fdm_backend_set_multilayer_mtj_v1(
                        handle, iec_ptr, iec_descs.len() as u32, eb_ptr, eb_descs.len() as u32,
                        ipma_ptr, ipma_descs.len() as u32,
                    )
                }
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to configure multilayer MTJ interfaces on CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().to_string()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if plan.mtj_transport.is_some() || plan.mtj_circuit.is_some() {
            if let Err(error) =
                super::mtj_transport::attach_multilayer_mtj_transport_and_circuit(handle, plan)
            {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(error);
            }
        }
        if plan.tier2_spin_transport.is_some() {
            if let Err(error) =
                super::tier2_spin_transport::attach_multilayer_tier2_spin_transport(handle, plan)
            {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(error);
            }
        }

        let first_material = plan.layers.first().map(|layer| &layer.material);
        let cell_count = plan
            .layers
            .iter()
            .map(|layer| layer.initial_magnetization.len())
            .sum();
        let active_mask = if plan
            .layers
            .iter()
            .any(|layer| layer.native_active_mask.is_some())
        {
            Some(
                plan.layers
                    .iter()
                    .flat_map(|layer| {
                        layer.native_active_mask.as_deref().map_or_else(
                            || vec![true; layer.initial_magnetization.len()],
                            ToOwned::to_owned,
                        )
                    })
                    .collect(),
            )
        } else {
            None
        };
        if let (Some(temp), Some(seed)) =
            (plan.temperature.filter(|t| *t > 0.0), resolved_thermal_seed)
        {
            let descriptor = ffi::fullmag_fdm_multilayer_thermal_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_multilayer_thermal_desc_v1>()
                    as u32,
                temperature: temp,
                thermal_seed: seed,
                flags: 0,
                reserved0: 0,
            };
            let mut status = unsafe {
                ffi::fullmag_fdm_backend_set_multilayer_thermal_v1(handle, &descriptor)
            };
            let offset = plan.thermal_seed_config.as_ref().map_or(0, |cfg| cfg.interval_offset());
            if status == ffi::FULLMAG_FDM_OK && offset != 0 {
                status = unsafe {
                    ffi::fullmag_fdm_backend_set_thermal_interval_offset_v1(handle, offset)
                };
            }
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to configure multilayer thermal noise on CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }
        let mut has_elastodynamics = false;
        if let Some(elasto) = plan.elastodynamics.as_ref() {
            if let Err(err) = super::elastodynamics_binding::bind_elastodynamics_to_handle(
                handle,
                elasto,
                None,
                Some(plan),
            ) {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(err);
            }
            has_elastodynamics = true;
        }
        Ok(Self {
            handle,
            cell_count,
            active_mask,
            // Multilayer handles reject cellwise Ms (see the layer check above).
            ms_field: None,
            frozen_mask: None,
            precision: plan.precision,
            precision_policy: plan.precision_policy.clone(),
            damping: first_material.map_or(0.0, |material| material.damping),
            precession_enabled: !llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()),
            gpu_transport_bound: false,
            adaptive_timestep_enabled: false,
            adaptive_max_error: None,
            stats_policy: NativeStatsPolicy::full(1),
            rotated_dmi_only: (plan.rotated_interfacial_dmi.is_some()
                || plan.layers.iter().any(|layer| layer.rotated_interfacial_dmi.is_some()))
                && plan.interfacial_dmi.is_none()
                && plan.bulk_dmi.is_none(),
            centered_aligned_multilayer,
            has_elastodynamics,
            resolved_thermal_seed,
        })
    }

    pub fn create(plan: &fullmag_ir::FdmPlanIR) -> Result<Self, RunError> {
        Self::create_with_stats_policy(plan, NativeStatsPolicy::full(1), true)
    }

    #[allow(dead_code)]
    pub(crate) fn create_for_adaptive_batch(
        plan: &fullmag_ir::FdmPlanIR,
    ) -> Result<Self, RunError> {
        Self::create_for_adaptive_batch_with_policy(plan, NativeStatsPolicy::none(1), true)
    }

    pub(crate) fn create_for_adaptive_batch_with_policy(
        plan: &fullmag_ir::FdmPlanIR,
        stats_policy: NativeStatsPolicy,
        enable_async_preview_pool: bool,
    ) -> Result<Self, RunError> {
        if plan.adaptive_timestep.is_none() {
            return Err(RunError {
                message: "batched CUDA FDM construction requires an adaptive timestep policy"
                    .to_string(),
            });
        }
        if plan.slonczewski_time_expression.is_some() {
            return Err(RunError {
                message: "batched CUDA FDM does not support time-dependent Slonczewski current; use the regular RK step path".to_string(),
            });
        }
        Self::create_with_stats_policy(plan, stats_policy, enable_async_preview_pool)
    }

    pub(crate) fn create_with_stats_policy(
        plan: &fullmag_ir::FdmPlanIR,
        stats_policy: NativeStatsPolicy,
        enable_async_preview_pool: bool,
    ) -> Result<Self, RunError> {
        let images = centered_periodic_xy_images(plan, false)?;
        Self::create_single_grid(plan, stats_policy, images, true, enable_async_preview_pool)
    }

    /// Keep the convolution layout expected by multilayer realizations that
    /// lower their combined, individual-layer or observation grids to this ABI.
    pub(super) fn create_for_multilayer_grid(plan: &fullmag_ir::FdmPlanIR) -> Result<Self, RunError> {
        let images = centered_periodic_xy_images(plan, false)?;
        Self::create_single_grid(plan, NativeStatsPolicy::full(1), images, false, true)
    }

    /// Use the centred multilayer XY kernel for a target-only observation.
    pub(super) fn create_periodic_xy_observation(
        plan: &fullmag_ir::FdmPlanIR,
    ) -> Result<Self, RunError> {
        let images = centered_periodic_xy_images(plan, true)?;
        if plan.enable_exchange || images.is_none() {
            return Err(RunError {
                message: "periodic Airbox requires a demag-only CUDA FP64 XY target".into(),
            });
        }
        Self::create_single_grid(plan, NativeStatsPolicy::full(1), images, false, true)
    }

    fn create_single_grid(
        plan: &fullmag_ir::FdmPlanIR,
        stats_policy: NativeStatsPolicy,
        centered_periodic_xy_images: Option<[u32; 2]>,
        allow_smooth_fft_padding: bool,
        enable_async_preview_pool: bool,
    ) -> Result<Self, RunError> {
        // This is the last typed boundary before the dense carrier is flattened
        // into nullable ABI pointers. Never let malformed or stale selection
        // evidence reach a device probe, allocation, or native repair path.
        super::elastodynamics_binding::ensure_cuda_elastodynamics_supported(
            plan.elastodynamics.as_ref(),
        )?;
        validate_native_frozen_spins_plan(plan)?;
        crate::antenna_fields::validate_fdm_antenna_sample_counts(
            plan,
            plan.initial_magnetization.len(),
        )?;
        let resolved_thermal_seed = resolve_cuda_multilayer_thermal_seed(
            plan.temperature, plan.thermal_seed_config.as_ref(),
        )?;
        let integrator_choice = plan
            .integrator
            .unwrap_or(fullmag_ir::IntegratorChoice::Heun);
        validate_native_adaptive_policy(
            integrator_choice,
            plan.adaptive_timestep.as_ref(),
            plan.temperature.unwrap_or(0.0) > 0.0,
            plan.oersted_time_dep_kind != 0,
            !plan.spin_transport_plans.is_empty(),
        )?;
        let frozen_capabilities = if plan.frozen_spins.is_some() {
            unsafe { ffi::fullmag_fdm_capability_bits_v1() }
        } else {
            0
        };
        ensure_cuda_frozen_spins_supported(plan.frozen_spins.is_some(), frozen_capabilities)?;
        ensure_cuda_slonczewski_supported(plan)?;
        let time_program = plan.slonczewski_time_expression.as_ref().map(|expression| {
            if plan.precision != fullmag_ir::ExecutionPrecision::Double
                || plan.integrator != Some(fullmag_ir::IntegratorChoice::Rk45)
                || plan.relaxation.is_some()
                || !plan.spin_transport_plans.is_empty()
            {
                return Err(RunError { message: "Slonczewski time_expression requires single-grid CUDA FP64 RK45 dynamics without solved spin transport".into() });
            }
            expression.compile().map(|program| (expression, program)).map_err(|message| RunError { message })
        }).transpose()?;
        validate_single_grid_budget(plan)?;
        let sot_formula = ffi_prescribed_sot_formula(plan)?;
        let zhang_li_formula = ffi_zhang_li_formula(plan)?;
        let resolved_demag_boundary = crate::fdm::resolve_fdm_demag_boundary(plan)?;
        let exchange_operator = crate::fdm::exchange_operator::build_plan_exchange_operator(plan)?;
        ensure_cuda_heterogeneous_material_supported(plan)?;
        ensure_cuda_boundary_correction_supported(plan)?;
        let exchange_faces = match &exchange_operator {
            fullmag_engine::ExchangeOperator::Faces(faces) => Some(faces),
            fullmag_engine::ExchangeOperator::Uniform => None,
        };
        let grid = ffi::fullmag_fdm_grid_desc {
            nx: plan.grid.cells[0],
            ny: plan.grid.cells[1],
            nz: plan.grid.cells[2],
            dx: plan.cell_size[0],
            dy: plan.cell_size[1],
            dz: plan.cell_size[2],
        };

        let material = ffi::fullmag_fdm_material_desc {
            saturation_magnetisation: plan.material.saturation_magnetisation,
            exchange_stiffness: plan.material.exchange_stiffness,
            damping: plan.material.damping,
            gyromagnetic_ratio: plan.gyromagnetic_ratio,
        };

        let cell_count = plan.initial_magnetization.len();
        if (plan.material.ku1_field.is_some()
            || plan.material.ku2_field.is_some()
            || plan.material.anisotropy_axis_field.is_some())
            && plan.precision != fullmag_ir::ExecutionPrecision::Double
        {
            return Err(RunError {
                message: "fdm_cuda_heterogeneous_material_unsupported:spatial_material_requires_fp64: single-grid CUDA spatial anisotropy requires Double (FP64) precision".to_string(),
            });
        }
        if plan
            .material
            .ku1_field
            .as_ref()
            .is_some_and(|v| v.len() != cell_count)
            || plan
                .material
                .ku2_field
                .as_ref()
                .is_some_and(|v| v.len() != cell_count)
            || plan
                .material
                .anisotropy_axis_field
                .as_ref()
                .is_some_and(|v| v.len() != cell_count)
        {
            return Err(RunError {
                message: "single-grid spatial anisotropy field length disagrees with cell count"
                    .to_string(),
            });
        }
        let anisotropy_axis_flat: Option<Vec<f64>> =
            plan.material.anisotropy_axis_field.as_ref().map(|axes| {
                axes.iter()
                    .flat_map(|axis| axis.iter().copied())
                    .collect()
            });
        if anisotropy_axis_flat.is_some() {
            let capabilities = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
            if (capabilities & ffi::FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1) == 0 {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cuda_spatial_material_fields_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_SPATIAL_MATERIAL_FIELDS_V1".to_string(),
                });
            }
        }

        let dmi_vector_flat: Option<Vec<f64>> =
            plan.material.dmi_vector_field.as_ref().map(|vecs| {
                vecs.iter().flat_map(|v| v.iter().copied()).collect()
            });
        let has_non_z_dmi_normal = plan.dmi_interface_normal.is_some_and(|n| {
            n[0].abs() > 1e-12 || n[1].abs() > 1e-12 || (n[2] - 1.0).abs() > 1e-12
        });
        let needs_curvilinear_dmi_upload = dmi_vector_flat.is_some()
            || (has_non_z_dmi_normal && plan.interfacial_dmi.is_some());
        if needs_curvilinear_dmi_upload {
            let capabilities = unsafe { ffi::fullmag_fdm_capability_bits_v1() };
            if (capabilities & ffi::FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1) == 0 {
                return Err(RunError {
                    message: "UnsupportedCapability(\"fdm_cuda_curvilinear_dmi_unavailable\"): native CUDA FDM library does not advertise FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1".to_string(),
                });
            }
        }

        let precision = match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_SINGLE
            }
            fullmag_ir::ExecutionPrecision::Double => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_DOUBLE
            }
        };

        // The native descriptor retains an ABI-only slot that direct
        // minimizers do not consume.
        let integrator = match integrator_choice {
            fullmag_ir::IntegratorChoice::Heun => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_HEUN
            }
            fullmag_ir::IntegratorChoice::Rk4 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK4
            }
            fullmag_ir::IntegratorChoice::Rk23 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK23
            }
            fullmag_ir::IntegratorChoice::Rk45 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_DP45
            }
            fullmag_ir::IntegratorChoice::Abm3 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_ABM3
            }
        };

        // Flatten [f64; 3] AoS → contiguous f64 buffer
        let m_flat: Vec<f64> = plan
            .initial_magnetization
            .iter()
            .flat_map(|v| v.iter().copied())
            .collect();
        let active_mask_flat: Option<Vec<u8>> = plan.active_mask.as_ref().map(|mask| {
            mask.iter()
                .map(|is_active| if *is_active { 1u8 } else { 0u8 })
                .collect()
        });
        let frozen_mask_flat: Option<Vec<u8>> = plan.frozen_spins.as_ref().map(|frozen| {
            frozen
                .frozen_mask
                .iter()
                .map(|is_frozen| if *is_frozen { 1u8 } else { 0u8 })
                .collect()
        });
        let sot_active_mask_flat: Option<Vec<u8>> = plan.sot_active_mask.as_ref().map(|mask| {
            mask.iter()
                .map(|is_target| if *is_target { 1u8 } else { 0u8 })
                .collect()
        });
        let slonczewski_active_mask_flat: Option<Vec<u8>> =
            plan.slonczewski_active_mask.as_ref().map(|mask| {
                mask.iter()
                    .map(|is_target| if *is_target { 1u8 } else { 0u8 })
                    .collect()
            });
        let region_mask_flat = if plan.region_mask.is_empty() {
            None
        } else {
            Some(plan.region_mask.clone())
        };
        let active_z_slab = if plan.enable_demag {
            detect_active_demag_z_slab(
                plan.grid.cells,
                plan.active_mask.as_deref(),
                plan.material.ms_field.as_deref(),
                plan.material.saturation_magnetisation,
                plan.periodicity.as_ref().is_some_and(|p| p.is_periodic(0)),
                plan.periodicity.as_ref().is_some_and(|p| p.is_periodic(1)),
                plan.periodicity.as_ref().is_some_and(|p| p.is_periodic(2)),
                plan.boundary_correction.as_deref(),
                plan.boundary_geometry
                    .as_ref()
                    .is_some_and(|bg| !bg.demag_corr_target_idx.is_empty()),
            )
        } else {
            None
        };

        let adaptive = plan.adaptive_timestep.as_ref();
        let oersted_field_flat: Option<Vec<f64>> = plan.oersted_field_xyz.as_ref().map(|field| {
            field
                .iter()
                .flat_map(|value| value.iter().copied())
                .collect()
        });
        let cylinder_edges = crate::time_events::mechanical_cylinder_pulse(plan)
            .map(|edges| edges.map(|t| t - plan.time_stage.start_time_s))
            .unwrap_or([plan.oersted_time_dep_t_on, plan.oersted_time_dep_t_off]);
        let static_external_field_flat: Option<Vec<f64>> =
            plan.static_external_field_xyz.as_ref().map(|field| {
                field
                    .iter()
                    .flat_map(|value| value.iter().copied())
                    .collect()
            });
        // The legacy descriptor has one append-only Oersted pointer.  A
        // static H_ext profile is uploaded through its separate role setter
        // after creation, so it must never be advertised as H_OE here.
        let uploaded_profile_flat = oersted_field_flat.as_ref();

        let current_sign: f64 = if has_slonczewski_stt(plan) {
            match plan.stt_fixed_layer_position.as_deref() {
                Some("bottom") => -1.0,
                _ => 1.0,
            }
        } else {
            1.0
        };

        let plan_desc = ffi::fullmag_fdm_plan_desc {
            grid,
            material,
            precision,
            integrator,
            disable_precession: if llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()) {
                1
            } else {
                0
            },
            enable_exchange: if plan.enable_exchange { 1 } else { 0 },
            enable_demag: if plan.enable_demag { 1 } else { 0 },
            has_external_field: if plan.external_field.is_some() { 1 } else { 0 },
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),

            ms_field: plan
                .material
                .ms_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            ms_field_len: plan
                .material
                .ms_field
                .as_ref()
                .map_or(0, |values| values.len() as u64),
            a_field: plan
                .material
                .a_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            a_field_len: plan
                .material
                .a_field
                .as_ref()
                .map_or(0, |values| values.len() as u64),
            alpha_field: plan
                .material
                .alpha_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            alpha_field_len: plan
                .material
                .alpha_field
                .as_ref()
                .map_or(0, |values| values.len() as u64),

            current_density_x: plan.current_density.map_or(0.0, |j| j[0]),
            current_density_y: plan.current_density.map_or(0.0, |j| j[1]),
            current_density_z: plan.current_density.map_or(0.0, |j| j[2]),
            stt_degree: plan.stt_degree.unwrap_or(0.0),
            stt_beta: plan.stt_beta.unwrap_or(0.0),
            zhang_li_formula,

            stt_p_x: plan.stt_spin_polarization.map_or(0.0, |p| p[0]),
            stt_p_y: plan.stt_spin_polarization.map_or(0.0, |p| p[1]),
            stt_p_z: plan.stt_spin_polarization.map_or(0.0, |p| p[2]),
            stt_lambda: plan.stt_lambda.unwrap_or(0.0),
            stt_epsilon_prime: plan.stt_epsilon_prime.unwrap_or(0.0),
            stt_free_layer_thickness: plan.stt_thickness.unwrap_or(0.0),
            stt_current_sign: current_sign,
            slonczewski_formula: match plan.slonczewski_formula_version.as_deref() {
                Some("slonczewski.fullmag.v2") => {
                    ffi::fullmag_fdm_slonczewski_formula::FULLMAG_FDM_SLONCZEWSKI_FULLMAG_V2
                }
                _ => {
                    ffi::fullmag_fdm_slonczewski_formula::FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0
                }
            },
            stt_stack_normal: plan.slonczewski_stack_normal.unwrap_or([0.0, 0.0, 1.0]),
            slonczewski_active_mask: slonczewski_active_mask_flat
                .as_ref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            slonczewski_active_mask_len: slonczewski_active_mask_flat
                .as_ref()
                .map_or(0, |mask| mask.len() as u64),

            has_sot: if plan.sot_current_density.is_some()
                && plan.sot_sigma.is_some()
                && plan.sot_thickness.is_some()
            {
                1
            } else {
                0
            },
            sot_formula,
            sot_je: plan.sot_current_density.unwrap_or(0.0),
            sot_xi_dl: plan.sot_xi_dl.unwrap_or(0.0),
            sot_xi_fl: plan.sot_xi_fl.unwrap_or(0.0),
            sot_sigma: plan.sot_sigma.unwrap_or([0.0, 0.0, 1.0]),
            sot_thickness: plan.sot_thickness.unwrap_or(1.0e-9),
            sot_active_mask: sot_active_mask_flat
                .as_ref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            sot_active_mask_len: sot_active_mask_flat
                .as_ref()
                .map_or(0, |mask| mask.len() as u64),

            has_oersted_cylinder: if plan.has_oersted_cylinder { 1 } else { 0 },
            oersted_current: plan.oersted_current.unwrap_or(0.0),
            oersted_radius: plan.oersted_radius.unwrap_or(0.0),
            oersted_center: plan.oersted_center.unwrap_or([0.0, 0.0, 0.0]),
            oersted_axis: plan.oersted_axis.unwrap_or([0.0, 0.0, 1.0]),
            oersted_time_dep_kind: plan.oersted_time_dep_kind,
            oersted_time_dep_freq: plan.oersted_time_dep_freq,
            oersted_time_dep_phase: plan.oersted_time_dep_phase,
            oersted_time_dep_offset: plan.oersted_time_dep_offset,
            oersted_time_dep_t_on: cylinder_edges[0],
            oersted_time_dep_t_off: cylinder_edges[1],
            oersted_field_xyz: uploaded_profile_flat
                .as_ref()
                .map_or(std::ptr::null(), |field| field.as_ptr()),
            oersted_field_len: uploaded_profile_flat
                .as_ref()
                .map_or(0, |field| field.len() as u64),

            has_uniaxial_anisotropy: if plan.material.uniaxial_anisotropy_ku1.is_some()
                || plan.material.uniaxial_anisotropy_ku2.is_some()
                || plan.material.ku1_field.is_some()
                || plan.material.ku2_field.is_some()
                || plan.material.anisotropy_axis_field.is_some()
            {
                1
            } else {
                0
            },
            uniaxial_anisotropy_constant: plan.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
            uniaxial_anisotropy_k2: plan.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
            anisotropy_axis: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),

            ku1_field: plan
                .material
                .ku1_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            ku2_field: plan
                .material
                .ku2_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),

            has_cubic_anisotropy: if plan.material.cubic_anisotropy_kc1.is_some()
                || plan.material.cubic_anisotropy_kc2.is_some()
                || plan.material.cubic_anisotropy_kc3.is_some()
            {
                1
            } else {
                0
            },
            cubic_Kc1: plan.material.cubic_anisotropy_kc1.unwrap_or(0.0),
            cubic_Kc2: plan.material.cubic_anisotropy_kc2.unwrap_or(0.0),
            cubic_Kc3: plan.material.cubic_anisotropy_kc3.unwrap_or(0.0),
            cubic_axis1: plan
                .material
                .cubic_anisotropy_axis1
                .unwrap_or([1.0, 0.0, 0.0]),
            cubic_axis2: plan
                .material
                .cubic_anisotropy_axis2
                .unwrap_or([0.0, 1.0, 0.0]),
            kc1_field: std::ptr::null(),
            kc2_field: std::ptr::null(),
            kc3_field: std::ptr::null(),

            has_interfacial_dmi: if plan.interfacial_dmi.is_some()
                || plan.material.dmi_vector_field.is_some()
            {
                1
            } else {
                0
            },
            dmi_D_interfacial: plan.interfacial_dmi.unwrap_or(0.0),
            has_bulk_dmi: if plan.bulk_dmi.is_some() { 1 } else { 0 },
            dmi_D_bulk: plan.bulk_dmi.unwrap_or(0.0),
            dind_field: if plan.material.dmi_vector_field.is_some() {
                std::ptr::null()
            } else {
                plan.dind_field
                    .as_ref()
                    .map_or(std::ptr::null(), |values| values.as_ptr())
            },
            dind_field_len: if plan.material.dmi_vector_field.is_some() {
                0
            } else {
                plan.dind_field
                    .as_ref()
                    .map_or(0, |values| values.len() as u64)
            },
            dbulk_field: plan
                .dbulk_field
                .as_ref()
                .map_or(std::ptr::null(), |values| values.as_ptr()),
            dbulk_field_len: plan
                .dbulk_field
                .as_ref()
                .map_or(0, |values| values.len() as u64),

            has_magnetoelastic: if plan.mel_b1.is_some() && plan.mel_uniform_strain.is_some() {
                1
            } else {
                0
            },
            mel_b1: plan.mel_b1.unwrap_or(0.0),
            mel_b2: plan.mel_b2.unwrap_or(0.0),
            mel_strain: plan.mel_uniform_strain.unwrap_or([0.0; 6]),

            temperature: plan.temperature.unwrap_or(0.0),
            thermal_seed: resolved_thermal_seed.unwrap_or(0),

            demag_kernel_xx_spectrum: std::ptr::null(),
            demag_kernel_yy_spectrum: std::ptr::null(),
            demag_kernel_zz_spectrum: std::ptr::null(),
            demag_kernel_xy_spectrum: std::ptr::null(),
            demag_kernel_xz_spectrum: std::ptr::null(),
            demag_kernel_yz_spectrum: std::ptr::null(),
            demag_kernel_spectrum_len: 0,
            demag_fft_nx: 0,
            demag_fft_ny: 0,
            demag_fft_nz: 0,
            active_mask: active_mask_flat
                .as_ref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            active_mask_len: active_mask_flat
                .as_ref()
                .map_or(0, |mask| mask.len() as u64),
            region_mask: region_mask_flat
                .as_ref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            region_mask_len: region_mask_flat
                .as_ref()
                .map_or(0, |mask| mask.len() as u64),
            exchange_lut: std::ptr::null(),
            exchange_lut_len: 0,
            exchange_pair_default:
                ffi::fullmag_fdm_exchange_pair_mode::FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN,
            // Region exchange arrives as per-connection face coefficients in
            // the v2 tail; the retired pair table stays empty.
            exchange_pairs: std::ptr::null(),
            exchange_pair_count: 0,
            // Boundary correction — wire geometry data from planner when available.
            boundary_correction: match plan.boundary_correction.as_deref() {
                Some("volume") => ffi::fullmag_fdm_boundary_correction::FULLMAG_FDM_BOUNDARY_VOLUME,
                Some("full") => ffi::fullmag_fdm_boundary_correction::FULLMAG_FDM_BOUNDARY_FULL,
                _ => ffi::fullmag_fdm_boundary_correction::FULLMAG_FDM_BOUNDARY_NONE,
            },
            boundary_phi_floor: plan.boundary_phi_floor.unwrap_or(0.0),
            boundary_delta_min: plan.boundary_delta_min.unwrap_or(0.0),
            volume_fraction: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.volume_fraction.as_ptr()),
            volume_fraction_len: plan
                .boundary_geometry
                .as_ref()
                .map_or(0, |bg| bg.volume_fraction.len() as u64),
            face_link_xp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_xp.as_ptr()),
            face_link_xm: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_xm.as_ptr()),
            face_link_yp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_yp.as_ptr()),
            face_link_ym: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_ym.as_ptr()),
            face_link_zp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_zp.as_ptr()),
            face_link_zm: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.face_link_zm.as_ptr()),
            delta_xp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_xp.as_ptr()),
            delta_xm: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_xm.as_ptr()),
            delta_yp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_yp.as_ptr()),
            delta_ym: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_ym.as_ptr()),
            delta_zp: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_zp.as_ptr()),
            delta_zm: plan
                .boundary_geometry
                .as_ref()
                .map_or(std::ptr::null(), |bg| bg.delta_zm.as_ptr()),
            // Reserved ABI slots. No qualified tier accepts sparse tensors.
            has_demag_boundary_corr: 0,
            demag_corr_target_idx: std::ptr::null(),
            demag_corr_source_idx: std::ptr::null(),
            demag_corr_tensor: std::ptr::null(),
            demag_corr_target_count: 0,
            demag_corr_stencil_size: 0,
            initial_magnetization_xyz: m_flat.as_ptr(),
            initial_magnetization_len: m_flat.len() as u64,
            periodic_x: plan
                .periodicity
                .as_ref()
                .map_or(0, |p| if p.is_periodic(0) { 1 } else { 0 }),
            periodic_y: plan
                .periodicity
                .as_ref()
                .map_or(0, |p| if p.is_periodic(1) { 1 } else { 0 }),
            periodic_z: plan
                .periodicity
                .as_ref()
                .map_or(0, |p| if p.is_periodic(2) { 1 } else { 0 }),
            adaptive_max_error: 0.0,
            adaptive_dt_min: 0.0,
            adaptive_dt_max: 0.0,
            adaptive_headroom: 0.0,
            stats_mode: if stats_policy.mode == NativeStatsMode::Requested {
                NativeStatsMode::None.as_ffi()
            } else {
                stats_policy.mode.as_ffi()
            },
            stats_stride: stats_policy.stride,
            frozen_mask: frozen_mask_flat
                .as_ref()
                .map_or(std::ptr::null(), |mask| mask.as_ptr()),
            frozen_mask_len: frozen_mask_flat
                .as_ref()
                .map_or(0, |mask| mask.len() as u64),
            frozen_reference_xyz: if frozen_mask_flat.is_some() {
                m_flat.as_ptr()
            } else {
                std::ptr::null()
            },
            frozen_reference_len: if frozen_mask_flat.is_some() {
                m_flat.len() as u64
            } else {
                0
            },
        };

        let time_policy = native_time_policy(adaptive)?;
        let plan_desc_v2 = ffi::fullmag_fdm_plan_desc_v2 {
            abi_version: ffi::FULLMAG_FDM_PLAN_DESC_ABI_V2,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_plan_desc_v2>() as u32,
            base: plan_desc,
            time_policy,
            has_rotated_interfacial_dmi: if plan.rotated_interfacial_dmi.is_some() {
                1
            } else {
                0
            },
            dmi_D_rotated_interfacial: plan.rotated_interfacial_dmi.unwrap_or(0.0),
            exchange_operator_mode: if exchange_faces.is_some() {
                ffi::FULLMAG_FDM_EXCHANGE_OPERATOR_FACES
            } else {
                ffi::FULLMAG_FDM_EXCHANGE_OPERATOR_UNIFORM
            },
            reserved_exchange_operator: 0,
            exchange_face_x_plus: exchange_faces
                .map_or(std::ptr::null(), |faces| faces.x_plus.as_ptr()),
            exchange_face_y_plus: exchange_faces
                .map_or(std::ptr::null(), |faces| faces.y_plus.as_ptr()),
            exchange_face_z_plus: exchange_faces
                .map_or(std::ptr::null(), |faces| faces.z_plus.as_ptr()),
            exchange_face_len: exchange_faces.map_or(0, |faces| faces.x_plus.len() as u64),
        };

        let exchange_normal_flat: Option<Vec<f64>> =
            plan.material.exchange_normal_field.as_ref().map(|field| {
                field
                    .iter()
                    .flat_map(|v| v.iter().copied())
                    .collect()
            });
        let a_perp_field_ref = plan.material.a_perp_field.as_deref();
        let tc_field_ref = plan
            .llb
            .as_ref()
            .and_then(|llb| llb.curie_temperature_field.as_deref())
            .or(plan.material.curie_temperature_field.as_deref());
        let needs_vdw_ext = plan.material.exchange_stiffness_perp.is_some()
            || a_perp_field_ref.is_some()
            || exchange_normal_flat.is_some()
            || plan.allow_zero_ms
            || plan.llb.is_some();
        let vdw_ext = needs_vdw_ext.then(|| {
            let llb = plan.llb.as_ref();
            ffi::fullmag_fdm_vdw_thermo_llb_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_VDW_THERMO_LLB_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_vdw_thermo_llb_desc_v1>() as u32,
                has_exchange_stiffness_perp: i32::from(
                    plan.material.exchange_stiffness_perp.is_some() || a_perp_field_ref.is_some(),
                ),
                has_exchange_normal: i32::from(plan.material.anisotropy_axis.is_some()),
                exchange_stiffness_perp: plan
                    .material
                    .exchange_stiffness_perp
                    .unwrap_or(plan.material.exchange_stiffness),
                exchange_normal_xyz: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                a_perp_field: a_perp_field_ref.map_or(std::ptr::null(), |v| v.as_ptr()),
                a_perp_field_len: a_perp_field_ref.map_or(0, |v| v.len() as u64),
                exchange_normal_xyz_field: exchange_normal_flat
                    .as_ref()
                    .map_or(std::ptr::null(), |v| v.as_ptr()),
                exchange_normal_xyz_field_len: exchange_normal_flat
                    .as_ref()
                    .map_or(0, |v| v.len() as u64),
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
                llb_thermal_seed: llb.and_then(|cfg| cfg.thermal_seed).unwrap_or(0),
                tc_field: tc_field_ref.map_or(std::ptr::null(), |v| v.as_ptr()),
                tc_field_len: tc_field_ref.map_or(0, |v| v.len() as u64),
                ms_field_override: std::ptr::null(),
                ms_field_override_len: 0,
            }
        });

        let handle = demag_fft::create_single_grid(
            plan_desc_v2,
            vdw_ext.as_ref(),
            plan,
            resolved_demag_boundary,
            centered_periodic_xy_images,
            active_z_slab.map(|(_, span)| span),
            allow_smooth_fft_padding,
            enable_async_preview_pool,
        )?;

        if let Some(offset) = plan.thermal_seed_config.as_ref().map(|config| config.interval_offset()).filter(|offset| *offset != 0) {
            let rc = unsafe { ffi::fullmag_fdm_backend_set_thermal_interval_offset_v1(handle, offset) };
            if rc != ffi::FULLMAG_FDM_OK {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message: "FDM CUDA thermal interval binding failed".into() });
            }
        }

        let native_stats_policy = ffi::fullmag_fdm_stats_policy_v1 {
            abi_version: ffi::FULLMAG_FDM_STATS_POLICY_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_stats_policy_v1>() as u32,
            mode: stats_policy.mode.as_ffi(),
            stride: stats_policy.stride,
            quantity_mask: stats_policy.quantity_mask,
        };
        let policy_status =
            unsafe { ffi::fullmag_fdm_backend_set_stats_policy_v1(handle, &native_stats_policy) };
        if policy_status != ffi::FULLMAG_FDM_OK {
            let message = unsafe {
                let err = ffi::fullmag_fdm_backend_last_error(handle);
                if err.is_null() {
                    "failed to apply resolved CUDA FDM stats policy".to_string()
                } else {
                    CStr::from_ptr(err).to_string_lossy().to_string()
                }
            };
            unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
            return Err(RunError { message });
        }

        if let Some(axis_flat) = anisotropy_axis_flat.as_ref() {
            let descriptor = ffi::fullmag_fdm_spatial_material_fields_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_spatial_material_fields_desc_v1>(
                ) as u32,
                anisotropy_axis_xyz: axis_flat.as_ptr(),
                anisotropy_axis_len: axis_flat.len() as u64,
                reserved0: 0,
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_spatial_material_fields_v1(handle, &descriptor)
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to upload single-grid spatial anisotropy axes to CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if needs_curvilinear_dmi_upload {
            let descriptor = ffi::fullmag_fdm_curvilinear_dmi_desc_v1 {
                abi_version: ffi::FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1,
                struct_size: std::mem::size_of::<ffi::fullmag_fdm_curvilinear_dmi_desc_v1>()
                    as u32,
                has_uniform_normal: u32::from(plan.dmi_interface_normal.is_some()),
                reserved0: 0,
                uniform_normal_xyz: plan.dmi_interface_normal.unwrap_or([0.0, 0.0, 1.0]),
                dmi_vector_xyz: dmi_vector_flat
                    .as_ref()
                    .map_or(std::ptr::null(), |v| v.as_ptr()),
                dmi_vector_len: dmi_vector_flat.as_ref().map_or(0, |v| v.len() as u64),
            };
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_curvilinear_dmi_v1(handle, &descriptor)
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to upload single-grid curvilinear DMI to CUDA FDM backend"
                            .to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if let Some(field) = static_external_field_flat.as_ref() {
            let marked = unsafe {
                ffi::fullmag_fdm_backend_set_static_external_field_f64(
                    handle,
                    field.as_ptr(),
                    field.len() as u64,
                )
            };
            if marked != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to mark static external field profile".to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().to_string()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if let Some(regional_drives) = native_regional_field_drive_payload(plan)? {
            let host_multipliers = regional_drives.has_host_multipliers();
            if host_multipliers {
                if let Err(error) = check_native_host_multipliers(&regional_drives) {
                    unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                    return Err(error);
                }
            }
            let extended = regional_drives.v3_descriptors();
            let drive_status = unsafe {
                if host_multipliers {
                    ffi::fullmag_fdm_backend_set_regional_field_drives_v3(
                        handle,
                        extended.as_ptr(),
                        extended.len() as u32,
                    )
                } else {
                    ffi::fullmag_fdm_backend_set_regional_field_drives_v2(
                        handle,
                        regional_drives.descriptors.as_ptr(),
                        regional_drives.descriptors.len() as u32,
                    )
                }
            };
            if drive_status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let err = ffi::fullmag_fdm_backend_last_error(handle);
                    if err.is_null() {
                        "failed to upload regional field drives to CUDA FDM".to_string()
                    } else {
                        CStr::from_ptr(err).to_string_lossy().to_string()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }

        if let Some((expression, program)) = time_program {
            let status = unsafe {
                ffi::fullmag_fdm_backend_set_slonczewski_time_expression_v1(
                    handle, program.code.as_ptr(), program.code.len() as u64,
                    plan.time_stage.start_time_s, expression.event_times_s.as_ptr(),
                    expression.event_times_s.len() as u64,
                )
            };
            if status != ffi::FULLMAG_FDM_OK {
                let message = unsafe {
                    let error = ffi::fullmag_fdm_backend_last_error(handle);
                    if error.is_null() {
                        "native FDM refused Slonczewski time_expression".into()
                    } else {
                        CStr::from_ptr(error).to_string_lossy().into_owned()
                    }
                };
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(RunError { message });
            }
        }
        let mut has_elastodynamics = false;
        if let Some(elasto) = plan.elastodynamics.as_ref() {
            if let Err(err) = super::elastodynamics_binding::bind_elastodynamics_to_handle(
                handle,
                elasto,
                Some(plan),
                None,
            ) {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
                return Err(err);
            }
            has_elastodynamics = true;
        }
        Ok(Self {
            handle,
            cell_count: m_flat.len() / 3,
            active_mask: plan.active_mask.clone(),
            ms_field: plan.material.ms_field.clone(),
            frozen_mask: plan
                .frozen_spins
                .as_ref()
                .map(|frozen_spins| frozen_spins.frozen_mask.clone()),
            precision: plan.precision,
            precision_policy: plan.precision_policy.clone(),
            damping: plan.material.damping,
            precession_enabled: !llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()),
            gpu_transport_bound: false,
            adaptive_timestep_enabled: adaptive.is_some(),
            adaptive_max_error: adaptive_max_error(adaptive),
            stats_policy,
            rotated_dmi_only: plan.rotated_interfacial_dmi.is_some()
                && plan.interfacial_dmi.is_none()
                && plan.bulk_dmi.is_none(),
            centered_aligned_multilayer: false,
            has_elastodynamics,
            resolved_thermal_seed,
        })
    }

    pub(super) fn set_coupled_energy_stats(&self, stats: &mut StepStats) -> Result<(), RunError> {
        let (e_el, e_kin_el, e_mel, residual, _, _) = self.get_mech_scalars()?;
        let piezo = self.get_piezo_scalars()?;
        stats.e_el = e_el;
        stats.e_kin_el = e_kin_el;
        stats.e_mel = e_mel;
        stats.elastic_residual_norm = residual;
        let mech_pot = if piezo.piezo_active != 0 {
            stats.e_elec = piezo.e_elec_j;
            stats.h_piezo = piezo.h_piezo_j;
            stats.gauss_residual_norm = piezo.gauss_residual_norm;
            piezo.h_piezo_j
        } else {
            e_el
        };
        stats.e_total = stats.e_ex + stats.e_demag + stats.e_ext + stats.e_ani
            + stats.e_dmi + e_mel + mech_pot + e_kin_el;
        Ok(())
    }

    pub(crate) fn has_elastodynamics(&self) -> bool {
        self.has_elastodynamics
    }

    pub(crate) fn get_piezo_scalars(&self) -> Result<ffi::fullmag_fdm_piezo_scalars_v1, RunError> {
        let mut scalars = ffi::fullmag_fdm_piezo_scalars_v1::default();
        if !self.has_elastodynamics {
            return Ok(scalars);
        }
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_piezo_scalars_v1(self.handle, &mut scalars)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("fullmag_fdm_backend_get_piezo_scalars_v1 failed"));
        }
        Ok(scalars)
    }

    /// Use the scalar sample for this trial, without another mechanical solve or transfer.
    pub(crate) fn quasistatic_objective(&self, internal_j: f64) -> Result<f64, RunError> {
        let mut potential_j = 0.0;
        if self.has_elastodynamics {
            let rc = unsafe {
                ffi::fullmag_fdm_backend_last_quasistatic_load_potential_v1(
                    self.handle,
                    &mut potential_j,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(self.last_error_or("missing quasistatic load potential for CUDA trial"));
            }
        }
        let objective_j = internal_j + potential_j;
        if !objective_j.is_finite() {
            return Err(RunError {
                message: "nonfinite CUDA relaxation potential".to_string(),
            });
        }
        Ok(objective_j)
    }

    pub(crate) fn get_mech_scalars(&self) -> Result<(f64, f64, f64, f64, f64, f64), RunError> {
        if !self.has_elastodynamics {
            return Ok((0.0, 0.0, 0.0, 0.0, 0.0, 0.0));
        }
        let mut e_el = 0.0;
        let mut e_kin_el = 0.0;
        let mut e_mel = 0.0;
        let mut res = 0.0;
        let mut max_u = 0.0;
        let mut max_eps = 0.0;
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_mech_scalars_v1(
                self.handle,
                &mut e_el,
                &mut e_kin_el,
                &mut e_mel,
                &mut res,
                &mut max_u,
                &mut max_eps,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("fullmag_fdm_backend_get_mech_scalars_v1 failed"));
        }
        Ok((e_el, e_kin_el, e_mel, res, max_u, max_eps))
    }

    pub(crate) fn copy_mech_field_f64(
        &self,
        field_id: u32,
        len: usize,
    ) -> Result<Vec<f64>, RunError> {
        let mut out = vec![0.0_f64; len];
        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_mech_field_f64_v1(
                self.handle,
                field_id,
                out.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("fullmag_fdm_backend_copy_mech_field_f64_v1 failed"));
        }
        Ok(out)
    }

    pub(crate) fn solve_mech_quasistatic(&mut self, time_s: f64) -> Result<(), RunError> {
        if !self.has_elastodynamics {
            return Ok(());
        }
        let rc = unsafe { ffi::fullmag_fdm_backend_solve_mech_quasistatic_v1(self.handle, time_s) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("fullmag_fdm_backend_solve_mech_quasistatic_v1 failed"));
        }
        Ok(())
    }

    pub(crate) fn create_elastic_only(plan: &fullmag_ir::FdmPlanIR) -> Result<Self, RunError> {
        let Some(elasto) = plan.elastodynamics.as_ref() else {
            return Err(RunError {
                message: "CUDA elastic_only plan missing FdmElastodynamicsPlanIR".to_string(),
            });
        };
        let precision_u32 = match plan.precision {
            fullmag_ir::ExecutionPrecision::Single => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_SINGLE as u32
            }
            fullmag_ir::ExecutionPrecision::Double => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_DOUBLE as u32
            }
        };
        let mut handle: *mut ffi::fullmag_fdm_backend = std::ptr::null_mut();
        let rc = unsafe {
            ffi::fullmag_fdm_context_create_elastic_only_v1(precision_u32, &mut handle)
        };
        if rc != ffi::FULLMAG_FDM_OK || handle.is_null() {
            let err_ptr = if handle.is_null() {
                unsafe { ffi::fullmag_fdm_backend_last_error(std::ptr::null_mut()) }
            } else {
                unsafe { ffi::fullmag_fdm_backend_last_error(handle) }
            };
            let detail = if err_ptr.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(err_ptr) }
                    .to_string_lossy()
                    .into_owned()
            };
            if !handle.is_null() {
                unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
            }
            let message = if detail.is_empty() || detail == "null handle" {
                format!("fullmag_fdm_context_create_elastic_only_v1 failed (rc={rc})")
            } else {
                format!("fullmag_fdm_context_create_elastic_only_v1 failed (rc={rc}): {detail}")
            };
            return Err(RunError { message });
        }
        if let Err(err) = super::elastodynamics_binding::bind_elastodynamics_to_handle(
            handle,
            elasto,
            Some(plan),
            None,
        ) {
            unsafe { ffi::fullmag_fdm_backend_destroy(handle) };
            return Err(err);
        }
        Ok(Self {
            handle,
            cell_count: 0,
            active_mask: None,
            ms_field: None,
            frozen_mask: None,
            precision: plan.precision,
            precision_policy: plan.precision_policy.clone(),
            damping: 0.0,
            precession_enabled: false,
            gpu_transport_bound: false,
            adaptive_timestep_enabled: false,
            adaptive_max_error: None,
            stats_policy: NativeStatsPolicy::none(1),
            rotated_dmi_only: false,
            centered_aligned_multilayer: false,
            has_elastodynamics: true,
            resolved_thermal_seed: None,
        })
    }

    pub(crate) fn step_mech_only(
        &mut self,
        start_time_s: f64,
        dt_s: f64,
    ) -> Result<(), RunError> {
        if !self.has_elastodynamics {
            return Ok(());
        }
        let rc = unsafe {
            ffi::fullmag_fdm_backend_step_mech_only_v1(self.handle, start_time_s, dt_s)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("fullmag_fdm_backend_step_mech_only_v1 failed"));
        }
        Ok(())
    }

    pub(crate) fn fsal_rhs_evaluations_saved(&self) -> u64 {
        let mut telemetry = ffi::fullmag_fdm_fsal_telemetry_v2 {
            abi_version: ffi::FULLMAG_FDM_FSAL_TELEMETRY_ABI_V2,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_fsal_telemetry_v2>() as u32,
            fsal_reused: 0,
            fsal_invalidation_reason: ffi::FULLMAG_FDM_FSAL_INVALIDATION_NONE,
            fsal_invalidation_count: 0,
            rhs_evaluations_saved: 0,
            thermal_rng_draws: 0,
            accepted_step_index: 0,
            stale_publication_count: 0,
            transaction_commit_count: 0,
            invalidation_reason_counts: [0; ffi::FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT],
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_fsal_telemetry_v2(self.handle, &mut telemetry)
        };
        if rc == ffi::FULLMAG_FDM_OK {
            telemetry.rhs_evaluations_saved
        } else {
            0
        }
    }

    fn split_dmi_energy(&self, aggregate_dmi_energy: f64) -> (f64, f64) {
        crate::types::split_rotated_only_dmi_energy(self.rotated_dmi_only, aggregate_dmi_energy)
    }

    pub(crate) fn split_dmi_energy_components(&self, aggregate_dmi_energy: f64) -> (f64, f64) {
        self.split_dmi_energy(aggregate_dmi_energy)
    }

    pub(crate) fn stats_policy(&self) -> NativeStatsPolicy {
        self.stats_policy
    }

    #[allow(dead_code)]
    pub(crate) fn set_stats_policy(
        &mut self,
        stats_policy: NativeStatsPolicy,
    ) -> Result<(), RunError> {
        let policy = ffi::fullmag_fdm_stats_policy_v1 {
            abi_version: ffi::FULLMAG_FDM_STATS_POLICY_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_stats_policy_v1>() as u32,
            mode: stats_policy.mode.as_ffi(),
            stride: stats_policy.stride,
            quantity_mask: stats_policy.quantity_mask,
        };
        let status = unsafe { ffi::fullmag_fdm_backend_set_stats_policy_v1(self.handle, &policy) };
        if status != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("setting CUDA FDM stats policy failed"));
        }
        self.stats_policy = stats_policy;
        Ok(())
    }

    pub(crate) fn bind_gpu_transport(
        &mut self,
        binding: &fullmag_fdm_sys::gpu_transport_abi_v1::fullmag_fdm_gpu_transport_llg_binding_v1,
    ) -> Result<(), RunError> {
        if self.gpu_transport_bound {
            return Err(RunError {
                message: "GPU transport is already bound to this FDM context".to_string(),
            });
        }
        let status = unsafe {
            fullmag_fdm_sys::gpu_transport_abi_v1::fullmag_fdm_context_bind_gpu_transport_v1(
                self.handle,
                binding,
            )
        };
        if status != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("binding GPU transport to the FDM LLG context failed"));
        }
        self.gpu_transport_bound = true;
        Ok(())
    }

    pub(crate) fn unbind_gpu_transport(&mut self) -> Result<(), RunError> {
        if !self.gpu_transport_bound {
            return Ok(());
        }
        let status = unsafe {
            fullmag_fdm_sys::gpu_transport_abi_v1::fullmag_fdm_context_unbind_gpu_transport_v1(
                self.handle,
            )
        };
        if status != ffi::FULLMAG_FDM_OK {
            return Err(
                self.last_error_or("unbinding GPU transport from the FDM LLG context failed")
            );
        }
        self.gpu_transport_bound = false;
        Ok(())
    }

    pub fn set_interrupt_signal(&mut self, signal: Option<&AtomicBool>) -> Result<(), RunError> {
        let (poll_fn, user_data) = signal.map_or((None, std::ptr::null_mut()), |flag| {
            (
                Some(Self::poll_atomic_interrupt_flag as unsafe extern "C" fn(*mut c_void) -> i32),
                flag as *const AtomicBool as *mut c_void,
            )
        });
        let rc =
            unsafe { ffi::fullmag_fdm_backend_set_interrupt_poll(self.handle, poll_fn, user_data) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("set_interrupt_signal failed"));
        }
        Ok(())
    }

    pub fn step_interruptible(
        &mut self,
        dt: f64,
        interrupt_signal: Option<&AtomicBool>,
    ) -> Result<Option<StepStats>, RunError> {
        self.step_single(dt, None, interrupt_signal)
    }

    pub(crate) fn step_single(
        &mut self,
        dt: f64,
        stage_end: Option<f64>,
        interrupt_signal: Option<&AtomicBool>,
    ) -> Result<Option<StepStats>, RunError> {
        self.set_interrupt_signal(interrupt_signal)?;
        let mut stats = ffi::fullmag_fdm_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            cubic_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            suggested_next_dt: 0.0,
            wall_time_ns: 0,
            hot_loop_d2h_bytes: 0,
            hot_loop_host_sync_count: 0,
            hot_loop_control_scalar_d2h_bytes: 0,
            hot_loop_control_scalar_host_sync_count: 0,
            multilayer_refresh_count: 0,
            multilayer_forward_fft_count: 0,
            multilayer_inverse_fft_count: 0,
            multilayer_pair_accumulation_count: 0,
        };

        let rc = unsafe {
            match stage_end {
                Some(end) => ffi::fullmag_fdm_backend_step_rk45_single_stage_end_v1(
                    self.handle, dt, end, &mut stats,
                ),
                None => ffi::fullmag_fdm_backend_step(self.handle, dt, &mut stats),
            }
        };
        if rc == ffi::FULLMAG_FDM_ERR_INTERRUPTED {
            return Ok(None);
        }
        if rc == ffi::FULLMAG_FDM_ERR_MTJ_BREAKDOWN {
            let err = self.last_error_or(
                "mtj_barrier_breakdown_exceeded: MTJ tunnel barrier voltage exceeded v_breakdown",
            );
            let message = if err.message.contains("mtj_barrier_breakdown_exceeded") {
                err.message
            } else {
                format!("mtj_barrier_breakdown_exceeded: {}", err.message)
            };
            return Err(RunError { message });
        }
        if rc != ffi::FULLMAG_FDM_OK {
            let mut error = self.last_error_or("step failed");
            if stage_end.is_some() && rc == ffi::FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED {
                self.append_failed_stage_end(&mut error);
            }
            return Err(error);
        }

        let adaptive_summary = self.copy_adaptive_attempt_summary()?;

        let native_metrics =
            validate_native_step_metrics(stats.max_torque_Apm, stats.max_rhs_amplitude)?;
        let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules);
        let mut step_stats = StepStats {
            step: stats.step,
            time: stats.time_seconds,
            dt: stats.dt_seconds,
            e_ex: stats.exchange_energy_joules,
            e_demag: stats.demag_energy_joules,
            e_ext: stats.external_energy_joules,
            e_ani: stats.anisotropy_energy_joules + stats.cubic_energy_joules,
            e_dmi,
            e_rotated_dmi,
            e_total: stats.total_energy_joules,
            max_h_eff: stats.max_effective_field_amplitude,
            max_h_demag: stats.max_demag_field_amplitude,
            max_dm_dt: stats.max_rhs_amplitude,
            max_rhs_norm_per_s: native_metrics.max_rhs_norm_per_s,
            max_torque_Apm: native_metrics.max_torque_apm,
            max_torque_T: native_metrics.max_torque_apm * crate::MU0,
            wall_time_ns: stats.wall_time_ns,
            hot_loop_d2h_bytes: stats.hot_loop_d2h_bytes,
            hot_loop_host_sync_count: stats.hot_loop_host_sync_count,
            hot_loop_control_scalar_d2h_bytes: stats.hot_loop_control_scalar_d2h_bytes,
            hot_loop_control_scalar_host_sync_count: stats.hot_loop_control_scalar_host_sync_count,
            error_estimate: if adaptive_summary.is_some() {
                Some(self.reported_terminal_adaptive_error()?)
            } else {
                None
            },
            max_error: self.adaptive_max_error,
            rejected_attempts: adaptive_summary.map_or(0, |(rejected, _)| rejected),
            dt_suggested: if stats.suggested_next_dt > 0.0 {
                Some(stats.suggested_next_dt)
            } else {
                None
            },
            ..StepStats::default()
        };
        if self.has_elastodynamics && self.stats_policy.mode == NativeStatsMode::Full {
            self.set_coupled_energy_stats(&mut step_stats)?;
        }
        step_stats.per_object_scalars = single_object_scalars("free", &step_stats);
        Ok(Some(step_stats))
    }

    pub(crate) fn step_adaptive_batch_interruptible(
        &mut self,
        initial_dt: f64,
        target_time: f64,
        max_steps: u32,
        interrupt_signal: Option<&AtomicBool>,
    ) -> Result<Option<Vec<AdaptiveBatchStep>>, RunError> {
        self.run_adaptive_batch(
            initial_dt,
            AdaptiveBatchBoundary::Ordinary { target_time, max_steps },
            interrupt_signal,
        )
    }

    pub(crate) fn step_rk45_stage_end(
        &mut self,
        proposed_dt: f64,
        stage_end: f64,
    ) -> Result<Option<Vec<AdaptiveBatchStep>>, RunError> {
        self.run_adaptive_batch(proposed_dt, AdaptiveBatchBoundary::Rk45StageEnd(stage_end), None)
    }

    fn append_failed_stage_end(&self, error: &mut RunError) {
        let mut failed = std::mem::MaybeUninit::uninit();
        let mut count = 0;
        let copied = unsafe {
            ffi::fullmag_fdm_backend_copy_adaptive_attempts_v1(
                self.handle, failed.as_mut_ptr(), 1, &mut count,
            )
        };
        if copied == ffi::FULLMAG_FDM_OK && count == 1 {
            let rejected = unsafe { failed.assume_init() };
            if rejected.decision == ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED
                && rejected.reason == ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED
            {
                error.message.push_str(&format!(
                    " (terminal_rk45 dt_attempt_s={:.17e} normalized_error={:.17e} dt_next_s={:.17e})",
                    rejected.dt_attempt_seconds,
                    rejected.normalized_error,
                    rejected.dt_next_seconds,
                ));
            }
        }
    }

    fn run_adaptive_batch(
        &mut self,
        initial_dt: f64,
        boundary: AdaptiveBatchBoundary,
        interrupt_signal: Option<&AtomicBool>,
    ) -> Result<Option<Vec<AdaptiveBatchStep>>, RunError> {
        let (target_time, max_steps) = match boundary {
            AdaptiveBatchBoundary::Ordinary { target_time, max_steps } => (target_time, max_steps),
            AdaptiveBatchBoundary::Rk45StageEnd(end) => (end, 1),
        };
        self.set_interrupt_signal(interrupt_signal)?;
        if !self.adaptive_timestep_enabled {
            return Err(RunError {
                message: "adaptive CUDA batch requested for a fixed-step backend".to_string(),
            });
        }
        if max_steps == 0 || max_steps as usize > ffi::FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1 {
            return Err(RunError {
                message: format!(
                    "adaptive CUDA batch max_steps must be in 1..={}, got {max_steps}",
                    ffi::FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1
                ),
            });
        }

        let mut records =
            [std::mem::MaybeUninit::<ffi::fullmag_fdm_adaptive_batch_step_v1>::uninit();
                ffi::FULLMAG_FDM_ADAPTIVE_BATCH_STEP_CAPACITY_V1];
        let mut count = 0u32;
        let rc = match boundary {
            AdaptiveBatchBoundary::Ordinary { .. } => unsafe {
                ffi::fullmag_fdm_backend_step_adaptive_batch_v1(
                    self.handle,
                    initial_dt,
                    target_time,
                    max_steps,
                    records.as_mut_ptr().cast(),
                    records.len() as u32,
                    &mut count,
                )
            },
            AdaptiveBatchBoundary::Rk45StageEnd(stage_end) => {
                let rc = unsafe {
                    ffi::fullmag_fdm_backend_step_rk45_stage_end_v1(
                        self.handle,
                        initial_dt,
                        stage_end,
                        records[0].as_mut_ptr(),
                    )
                };
                count = u32::from(rc == ffi::FULLMAG_FDM_OK);
                rc
            }
        };
        if rc == ffi::FULLMAG_FDM_ERR_INTERRUPTED {
            return Ok(None);
        }
        if rc != ffi::FULLMAG_FDM_OK {
            let mut error = self.last_error_or("adaptive CUDA batch step failed");
            if rc == ffi::FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED
                && matches!(boundary, AdaptiveBatchBoundary::Rk45StageEnd(_))
            {
                self.append_failed_stage_end(&mut error);
            }
            return Err(error);
        }
        if count == 0 || count > max_steps {
            return Err(RunError {
                message: format!(
                    "native adaptive CUDA batch returned invalid record count {count} for max_steps={max_steps}"
                ),
            });
        }
        let records = unsafe {
            std::slice::from_raw_parts(
                records
                    .as_ptr()
                    .cast::<ffi::fullmag_fdm_adaptive_batch_step_v1>(),
                count as usize,
            )
        };
        let mut batch = Vec::with_capacity(records.len());
        let mut previous_step = None;
        let mut previous_time = None;
        for record in records {
            if record.abi_version != ffi::FULLMAG_FDM_ADAPTIVE_BATCH_STEP_ABI_V1
                || record.struct_size
                    != std::mem::size_of::<ffi::fullmag_fdm_adaptive_batch_step_v1>() as u32
                || record.decision != ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED
                || record.reason != ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE
                || !record.time_seconds.is_finite()
                || !record.dt_seconds.is_finite()
                || record.dt_seconds <= 0.0
                || !record.suggested_next_dt_seconds.is_finite()
                || record.suggested_next_dt_seconds <= 0.0
                || !record.normalized_error.is_finite()
                || record.normalized_error < 0.0
                || previous_step.is_some_and(|step| record.step != step + 1)
                || previous_time.is_some_and(|time| record.time_seconds <= time)
            {
                return Err(RunError {
                    message: "native adaptive CUDA batch returned an invalid accepted-step trace"
                        .to_string(),
                });
            }
            previous_step = Some(record.step);
            previous_time = Some(record.time_seconds);
            batch.push(AdaptiveBatchStep {
                step: record.step,
                time: record.time_seconds,
                dt: record.dt_seconds,
                suggested_next_dt: record.suggested_next_dt_seconds,
                normalized_error: record.normalized_error,
                rejected_attempts: record.rejected_attempts,
            });
        }
        if batch.last().is_some_and(|record| match boundary {
            AdaptiveBatchBoundary::Ordinary { .. } => {
                record.time > target_time + crate::schedules::OUTPUT_TIME_TOLERANCE
            }
            AdaptiveBatchBoundary::Rk45StageEnd(_) => record.time != target_time,
        }) {
            return Err(RunError {
                message: "native adaptive CUDA batch violated its target time".to_string(),
            });
        }
        Ok(Some(batch))
    }

    /// Read the terminal embedded error independently of the controller's
    /// combined error. The native telemetry is host-owned after step commit.
    pub(crate) fn reported_terminal_adaptive_error(&self) -> Result<f64, RunError> {
        let mut telemetry = ffi::fullmag_fdm_adaptive_numerics_telemetry_v1 {
            abi_version: ffi::FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_adaptive_numerics_telemetry_v1>() as u32,
            ..unsafe { std::mem::zeroed() }
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1(self.handle, &mut telemetry)
        };
        if rc != ffi::FULLMAG_FDM_OK
            || telemetry.accounting_valid == 0
            || telemetry.terminal_observation_count == 0
            || telemetry.embedded_error_semantics != ffi::FULLMAG_FDM_EMBEDDED_ERROR_PRE_PROJECTION_DIFFERENCE
            || !telemetry.last_terminal_normalized_error.is_finite()
            || telemetry.last_terminal_normalized_error < 0.0
        {
            return Err(self.last_error_or("native FDM embedded error telemetry is invalid"));
        }
        Ok(reported_adaptive_error(
            telemetry.last_terminal_normalized_error, self.adaptive_max_error,
        ))
    }

    fn copy_adaptive_attempt_summary(&self) -> Result<Option<(u32, f64)>, RunError> {
        if !self.adaptive_timestep_enabled {
            return Ok(None);
        }
        let mut count = 0u32;
        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_adaptive_attempts_v1(
                self.handle,
                std::ptr::null_mut(),
                0,
                &mut count,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("adaptive attempt count query failed"));
        }
        if count == 0 || count as usize > ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1 {
            return Err(RunError {
                message: format!("native FDM adaptive attempt count is invalid: {count}"),
            });
        }

        let mut records = [std::mem::MaybeUninit::<ffi::fullmag_fdm_adaptive_attempt_v1>::uninit();
            ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_CAPACITY_V1];
        let mut copied = 0u32;
        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_adaptive_attempts_v1(
                self.handle,
                records.as_mut_ptr().cast(),
                records.len() as u32,
                &mut copied,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK || copied != count {
            return Err(self.last_error_or("adaptive attempt batch copy failed"));
        }
        let records = unsafe {
            std::slice::from_raw_parts(
                records
                    .as_ptr()
                    .cast::<ffi::fullmag_fdm_adaptive_attempt_v1>(),
                copied as usize,
            )
        };
        validate_adaptive_attempt_batch(records).map(Some)
    }

    pub fn apply_average_m_to_step_stats(&self, stats: &mut StepStats) -> Result<(), RunError> {
        let magnetization = self.copy_m(self.cell_count)?;
        self.apply_average_m_to_step_stats_from_values(stats, &magnetization);
        Ok(())
    }

    pub(crate) fn apply_average_m_to_step_stats_from_values(
        &self,
        stats: &mut StepStats,
        magnetization: &[[f64; 3]],
    ) {
        crate::scalar_metrics::apply_average_m_to_step_stats_with_active_mask(
            stats,
            &magnetization,
            self.active_mask.as_deref(),
            self.ms_field.as_deref(),
        );
        // Keep the object-scoped telemetry synchronized with the sampled
        // magnetization. This path is also used when a scalar output is due,
        // without going through `apply_average_m_to_step_stats`.
        stats.per_object_scalars = single_object_scalars("free", stats);
    }

    /// Execute one time step.
    pub fn step(&mut self, dt: f64) -> Result<StepStats, RunError> {
        self.step_interruptible(dt, None)?
            .ok_or_else(|| self.last_error_or("step interrupted without an interrupt signal"))
    }

    pub(crate) fn set_checkpoint_execution_identity(
        &mut self,
        requested_backend: fullmag_ir::BackendTarget,
        requested_device: &str,
        execution_mode: fullmag_ir::ExecutionMode,
        integrator: fullmag_ir::IntegratorChoice,
    ) -> Result<(), RunError> {
        let requested_backend = match requested_backend {
            fullmag_ir::BackendTarget::Auto => ffi::FULLMAG_FDM_CHECKPOINT_BACKEND_AUTO,
            fullmag_ir::BackendTarget::Fdm => ffi::FULLMAG_FDM_CHECKPOINT_BACKEND_FDM,
            other => {
                return Err(RunError {
                    message: format!(
                        "FDM CUDA checkpoint identity cannot request backend '{other:?}'"
                    ),
                });
            }
        };
        let requested_device = match requested_device {
            "auto" => ffi::FULLMAG_FDM_CHECKPOINT_DEVICE_AUTO,
            "gpu" | "cuda" => ffi::FULLMAG_FDM_CHECKPOINT_DEVICE_GPU,
            other => {
                return Err(RunError {
                    message: format!(
                        "FDM CUDA checkpoint identity cannot request device '{other}'"
                    ),
                });
            }
        };
        let policy = match execution_mode {
            fullmag_ir::ExecutionMode::Strict => ffi::FULLMAG_FDM_CHECKPOINT_POLICY_STRICT,
            fullmag_ir::ExecutionMode::Extended => ffi::FULLMAG_FDM_CHECKPOINT_POLICY_EXTENDED,
            fullmag_ir::ExecutionMode::Hybrid => {
                return Err(RunError {
                    message: "FDM CUDA checkpoint identity does not support hybrid execution"
                        .to_string(),
                });
            }
        };
        let precision = match self.precision {
            fullmag_ir::ExecutionPrecision::Single => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_SINGLE as u32
            }
            fullmag_ir::ExecutionPrecision::Double => {
                ffi::fullmag_fdm_precision::FULLMAG_FDM_PRECISION_DOUBLE as u32
            }
        };
        let integrator = match integrator {
            fullmag_ir::IntegratorChoice::Heun => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_HEUN as u32
            }
            fullmag_ir::IntegratorChoice::Rk4 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK4 as u32
            }
            fullmag_ir::IntegratorChoice::Rk23 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK23 as u32
            }
            fullmag_ir::IntegratorChoice::Rk45 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_DP45 as u32
            }
            fullmag_ir::IntegratorChoice::Abm3 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_ABM3 as u32
            }
        };
        let requested_realization = if requested_device == ffi::FULLMAG_FDM_CHECKPOINT_DEVICE_AUTO {
            0
        } else {
            ffi::FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM
        };
        let device_ordinal = residency::query_execution_device_ordinal(self)?;
        let identity = ffi::fullmag_fdm_checkpoint_execution_identity_v3 {
            abi_version: ffi::FULLMAG_FDM_CHECKPOINT_EXECUTION_IDENTITY_ABI_V3,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_checkpoint_execution_identity_v3>()
                as u32,
            requested_backend,
            resolved_backend: ffi::FULLMAG_FDM_CHECKPOINT_BACKEND_FDM,
            executed_backend: ffi::FULLMAG_FDM_CHECKPOINT_BACKEND_FDM,
            requested_policy: policy,
            resolved_policy: policy,
            executed_policy: policy,
            requested_realization,
            resolved_realization: ffi::FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM,
            executed_realization: ffi::FULLMAG_FDM_CHECKPOINT_REALIZATION_CUDA_FDM,
            requested_device,
            resolved_device: ffi::FULLMAG_FDM_CHECKPOINT_DEVICE_GPU,
            executed_device: ffi::FULLMAG_FDM_CHECKPOINT_DEVICE_GPU,
            requested_precision: precision,
            resolved_precision: precision,
            executed_precision: precision,
            requested_integrator: integrator,
            resolved_integrator: integrator,
            executed_integrator: integrator,
            device_ordinal,
            reserved0: 0,
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_checkpoint_execution_identity_v3(self.handle, &identity)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("committing LLG checkpoint execution identity failed"));
        }
        Ok(())
    }

    #[allow(dead_code)]
    pub(crate) fn export_llg_checkpoint(&self) -> Result<NativeLlgCheckpointV4, RunError> {
        let mut required_bytes = 0u64;
        let rc = unsafe {
            ffi::fullmag_fdm_backend_llg_checkpoint_query_size_v4(self.handle, &mut required_bytes)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("LLG checkpoint size query failed"));
        }
        let payload_len = usize::try_from(required_bytes).map_err(|_| RunError {
            message: "LLG checkpoint size exceeds host address space".to_string(),
        })?;
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(payload_len)
            .map_err(|_| RunError {
                message: format!("failed to allocate {required_bytes} bytes for LLG checkpoint"),
            })?;
        payload.resize(payload_len, 0);
        let mut info = ffi::fullmag_fdm_llg_checkpoint_info_v4::default();
        let rc = unsafe {
            ffi::fullmag_fdm_backend_llg_checkpoint_export_v4(
                self.handle,
                payload.as_mut_ptr().cast(),
                required_bytes,
                &mut info,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("LLG checkpoint export failed"));
        }
        if info.schema_version != ffi::FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4
            || info.payload_bytes != required_bytes
            || info.cell_count != self.cell_count as u64
        {
            return Err(RunError {
                message: "native LLG checkpoint metadata does not match the backend".to_string(),
            });
        }
        Ok(NativeLlgCheckpointV4 {
            info,
            payload_sha256: Sha256::digest(&payload).into(),
            payload,
        })
    }

    #[allow(dead_code)]
    pub(crate) fn restore_llg_checkpoint(
        &mut self,
        checkpoint: &NativeLlgCheckpointV4,
    ) -> Result<(), RunError> {
        let payload_bytes = u64::try_from(checkpoint.payload.len()).map_err(|_| RunError {
            message: "LLG checkpoint payload exceeds u64".to_string(),
        })?;
        let payload_sha256: [u8; 32] = Sha256::digest(&checkpoint.payload).into();
        if checkpoint.info.schema_version != ffi::FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4
            || checkpoint.info.payload_bytes != payload_bytes
            || checkpoint.info.cell_count != self.cell_count as u64
            || checkpoint.payload_sha256 != payload_sha256
        {
            return Err(RunError {
                message: "LLG checkpoint identity or SHA-256 mismatch".to_string(),
            });
        }
        let rc = unsafe {
            ffi::fullmag_fdm_backend_llg_checkpoint_import_v4(
                self.handle,
                checkpoint.payload.as_ptr().cast(),
                payload_bytes,
                &checkpoint.info,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("LLG checkpoint restore failed"));
        }
        Ok(())
    }

    pub fn stage_completion(&self) -> Result<Option<fullmag_ir::StageCompletionIR>, RunError> {
        Ok(None)
    }

    fn demag_fft_shape(&self) -> Result<[u32; 3], RunError> {
        let mut identity = ffi::fullmag_fdm_workspace_dependency_identity_v1 {
            abi_version: ffi::FULLMAG_FDM_WORKSPACE_DEPENDENCY_IDENTITY_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_workspace_dependency_identity_v1>()
                as u32,
            ..Default::default()
        };
        let status = unsafe {
            ffi::fullmag_fdm_backend_get_workspace_dependency_identity_v1(self.handle, &mut identity)
        };
        if status != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("reading the CUDA demag FFT shape failed"));
        }
        Ok([identity.fft_nx, identity.fft_ny, identity.fft_nz])
    }

    pub(crate) fn fft_execution_provenance(
        &self,
        plan: &fullmag_ir::FdmPlanIR,
    ) -> Result<Option<crate::types::FdmFftExecutionProvenance>, RunError> {
        let mut execution =
            crate::fdm::resolve_cuda_fft_execution_for_demag(plan.enable_demag, plan.fft.as_ref())?;
        if let Some(execution) = execution.as_mut() {
            execution.padded_counts = Some(self.demag_fft_shape()?);
        }
        Ok(execution)
    }

    /// Copy a field observable from device to host as [f64; 3] AoS.
    pub fn copy_field(
        &self,
        observable: ffi::fullmag_fdm_observable,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let len = cell_count * 3;
        let mut flat = vec![0.0f64; len];

        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_field_f64(
                self.handle as *mut _,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("copy_field failed"));
        }

        Ok(unpack_flat_f64(&flat))
    }

    /// Copy a field observable from device to host as [f32; 3] AoS.
    pub fn copy_field_f32(
        &self,
        observable: ffi::fullmag_fdm_observable,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        let len = cell_count * 3;
        let mut flat = vec![0.0f32; len];

        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_field_f32(
                self.handle as *mut _,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("copy_field_f32 failed"));
        }

        Ok(unpack_flat_f32(&flat))
    }

    /// Copy a per-cell scalar observable from device to host as f64.
    pub fn copy_scalar_field(
        &self,
        observable: ffi::fullmag_fdm_observable,
        cell_count: usize,
    ) -> Result<Vec<f64>, RunError> {
        if self.precision == fullmag_ir::ExecutionPrecision::Single {
            let mut values = vec![0.0f32; cell_count];
            let rc = unsafe {
                ffi::fullmag_fdm_backend_copy_scalar_field_f32(
                    self.handle as *mut _,
                    observable,
                    values.as_mut_ptr(),
                    cell_count as u64,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(self.last_error_or("copy_scalar_field_f32 failed"));
            }
            Ok(values.into_iter().map(f64::from).collect())
        } else {
            let mut values = vec![0.0f64; cell_count];
            let rc = unsafe {
                ffi::fullmag_fdm_backend_copy_scalar_field_f64(
                    self.handle as *mut _,
                    observable,
                    values.as_mut_ptr(),
                    cell_count as u64,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(self.last_error_or("copy_scalar_field failed"));
            }
            Ok(values)
        }
    }

    /// Copy a canonical scalar quantity from device to host as f64.
    #[allow(dead_code)]
    pub fn copy_scalar_quantity(
        &self,
        quantity: &str,
        cell_count: usize,
    ) -> Result<Vec<f64>, RunError> {
        let observable =
            snapshot_observable(quantity).filter(|_| is_scalar_quantity_name(quantity));
        let observable = observable.ok_or_else(|| RunError {
            message: format!("unsupported CUDA scalar field snapshot '{quantity}'"),
        })?;
        self.copy_scalar_field(observable, cell_count)
    }

    pub fn copy_layer_field(
        &self,
        layer_index: u32,
        observable: ffi::fullmag_fdm_observable,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        let len = cell_count * 3;
        let mut flat = vec![0.0f64; len];

        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_layer_field_f64(
                self.handle as *mut _,
                layer_index,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("copy_layer_field failed"));
        }

        Ok(unpack_flat_f64(&flat))
    }

    pub fn copy_layer_field_f32(
        &self,
        layer_index: u32,
        observable: ffi::fullmag_fdm_observable,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        let len = cell_count * 3;
        let mut flat = vec![0.0f32; len];

        let rc = unsafe {
            ffi::fullmag_fdm_backend_copy_layer_field_f32(
                self.handle as *mut _,
                layer_index,
                observable,
                flat.as_mut_ptr(),
                len as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("copy_layer_field_f32 failed"));
        }

        Ok(unpack_flat_f32(&flat))
    }

    pub fn copy_m(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_M,
            cell_count,
        )
    }

    pub fn copy_h_ex(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EX,
            cell_count,
        )
    }

    pub fn copy_h_demag(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DEMAG,
            cell_count,
        )
    }

    pub fn copy_h_ext(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EXT,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_oe(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_OE,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_ani(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ANI,
            cell_count,
        )
    }

    pub fn copy_h_rotated_dmi(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI,
            cell_count,
        )
    }

    pub fn copy_h_eff(&self, cell_count: usize) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_field(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EFF,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_m_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_M,
            cell_count,
        )
    }

    pub fn copy_h_ex_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EX,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_demag_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DEMAG,
            cell_count,
        )
    }

    pub fn copy_layer_h_demag(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DEMAG,
            cell_count,
        )
    }

    pub fn copy_layer_m(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_M,
            cell_count,
        )
    }

    pub fn copy_layer_h_ex(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EX,
            cell_count,
        )
    }

    pub fn copy_layer_h_demag_f32(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_layer_field_f32(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DEMAG,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_dmi(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DMI,
            cell_count,
        )
    }

    pub fn copy_layer_h_rotated_dmi(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_dmi_f32(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_layer_field_f32(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DMI,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_ext(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EXT,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_ext_f32(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_layer_field_f32(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EXT,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_ani(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ANI,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_ani_f32(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_layer_field_f32(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ANI,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_eff(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f64; 3]>, RunError> {
        self.copy_layer_field(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EFF,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_layer_h_eff_f32(
        &self,
        layer_index: u32,
        cell_count: usize,
    ) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_layer_field_f32(
            layer_index,
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EFF,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_ext_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EXT,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_ani_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ANI,
            cell_count,
        )
    }

    #[allow(dead_code)]
    pub fn copy_h_eff_f32(&self, cell_count: usize) -> Result<Vec<[f32; 3]>, RunError> {
        self.copy_field_f32(
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EFF,
            cell_count,
        )
    }

    pub fn begin_field_snapshot(
        &self,
        name: &str,
        step: u64,
        time: f64,
        solver_dt: f64,
    ) -> Result<NativeFdmFieldSnapshot, RunError> {
        let observable = snapshot_observable(name).ok_or_else(|| RunError {
            message: format!("unsupported CUDA field snapshot '{}'", name),
        })?;
        let handle =
            unsafe { ffi::fullmag_fdm_backend_begin_field_snapshot(self.handle, observable) };
        if handle.is_null() {
            return Err(self.last_error_or("begin_field_snapshot failed"));
        }
        Ok(NativeFdmFieldSnapshot {
            handle,
            name: name.to_string(),
            step,
            time,
            solver_dt,
            ready: None,
        })
    }

    pub fn begin_live_preview_snapshot(
        &self,
        request: &LivePreviewRequest,
        original_grid: [u32; 3],
    ) -> Result<NativeFdmPreviewSnapshot, RunError> {
        let plan = plan_grid_preview(request, original_grid);
        let quantity = normalized_quantity_name(&request.quantity)?.to_string();
        if quantity == "torque" {
            // Capture both inputs before returning to the solver. Waiting and
            // deriving torque happen on the observation worker, never against
            // a later live state. Sample only after evaluating the nonlinear field.
            let magnetization = self.begin_field_snapshot("m", 0, 0.0, 0.0)?;
            let effective_field = self.begin_field_snapshot("H_eff", 0, 0.0, 0.0)?;
            return Ok(NativeFdmPreviewSnapshot {
                handle: std::ptr::null_mut(),
                request: request.clone(),
                plan,
                quantity,
                ready: None,
                torque_inputs: Some(Box::new((
                    magnetization,
                    effective_field,
                    self.damping,
                    self.precession_enabled,
                ))),
            });
        }
        if quantity == QuantityId::FrozenSpins.as_str() {
            let values = self.frozen_mask_values()?;
            let sampled = resample_grid_scalars(&values, &plan);
            let mut data = Vec::with_capacity(sampled.len() * std::mem::size_of::<f64>());
            for value in &sampled {
                data.extend_from_slice(&value.to_ne_bytes());
            }
            return Ok(NativeFdmPreviewSnapshot {
                handle: std::ptr::null_mut(),
                request: request.clone(),
                plan,
                quantity,
                torque_inputs: None,
                ready: Some(NativeFieldSnapshotReady {
                    data,
                    info: NativeFieldSnapshotInfo {
                        cell_count: sampled.len(),
                        component_count: 1,
                        scalar_bytes: std::mem::size_of::<f64>(),
                        scalar_type: NativeFieldSnapshotScalarType::F64,
                    },
                }),
            });
        }
        let observable = snapshot_observable(&quantity).ok_or_else(|| RunError {
            message: format!("unsupported CUDA preview snapshot '{}'", request.quantity),
        })?;
        let handle = unsafe {
            ffi::fullmag_fdm_backend_begin_preview_snapshot(
                self.handle,
                observable,
                plan.preview_grid[0],
                plan.preview_grid[1],
                plan.preview_grid[2],
                plan.z_origin,
                plan.applied_layer_stride,
            )
        };
        if handle.is_null() {
            return Err(self.last_error_or("begin_live_preview_snapshot failed"));
        }
        Ok(NativeFdmPreviewSnapshot {
            handle,
            request: request.clone(),
            plan,
            quantity,
            ready: None,
            torque_inputs: None,
        })
    }

    pub fn copy_live_preview_field(
        &self,
        request: &LivePreviewRequest,
        original_grid: [u32; 3],
        active_mask: Option<&[bool]>,
    ) -> Result<LivePreviewField, RunError> {
        let plan = plan_grid_preview(request, original_grid);
        let quantity = normalized_quantity_name(&request.quantity)?;
        let preview_count = (plan.preview_grid[0] as usize)
            * (plan.preview_grid[1] as usize)
            * (plan.preview_grid[2] as usize);
        if preview_count == 0 {
            return Err(RunError {
                message: "copy_field_preview planned an empty preview grid".to_string(),
            });
        }

        if quantity == QuantityId::FrozenSpins.as_str() {
            return Ok(build_grid_scalar_preview_field(
                request,
                &self.frozen_mask_values()?,
                original_grid,
                active_mask,
            ));
        }

        if is_scalar_quantity_name(quantity) {
            let observable = snapshot_observable(quantity).ok_or_else(|| RunError {
                message: format!("unsupported CUDA scalar preview snapshot '{quantity}'"),
            })?;
            let values = self.copy_scalar_field(
                observable,
                (original_grid[0] as usize)
                    * (original_grid[1] as usize)
                    * (original_grid[2] as usize),
            )?;
            return Ok(build_grid_scalar_preview_field(
                request,
                &values,
                original_grid,
                active_mask,
            ));
        }

        let flat = if quantity == "torque" {
            let cell_count = (original_grid[0] as usize)
                * (original_grid[1] as usize)
                * (original_grid[2] as usize);
            let magnetization = self.copy_m(cell_count)?;
            let effective_field = self.copy_h_eff(cell_count)?;
            let torque = compute_torque_field(
                &magnetization,
                &effective_field,
                self.damping,
                self.precession_enabled,
            );
            let sampled = crate::preview::resample_grid_vectors(&torque, &plan);
            crate::preview::flatten_vectors(&sampled)
        } else {
            let observable = snapshot_observable(quantity).ok_or_else(|| RunError {
                message: format!("unsupported CUDA vector preview snapshot '{quantity}'"),
            })?;
            let len = preview_count * 3;
            if self.precision == fullmag_ir::ExecutionPrecision::Single {
                let mut flat = vec![0.0f32; len];
                let rc = unsafe {
                    ffi::fullmag_fdm_backend_copy_field_preview_f32(
                        self.handle as *mut _,
                        observable,
                        plan.preview_grid[0],
                        plan.preview_grid[1],
                        plan.preview_grid[2],
                        plan.z_origin,
                        plan.applied_layer_stride,
                        flat.as_mut_ptr(),
                        len as u64,
                    )
                };
                if rc != ffi::FULLMAG_FDM_OK {
                    return Err(self.last_error_or("copy_field_preview_f32 failed"));
                }
                flat.into_iter().map(f64::from).collect()
            } else {
                let mut flat = vec![0.0f64; len];
                let rc = unsafe {
                    ffi::fullmag_fdm_backend_copy_field_preview_f64(
                        self.handle as *mut _,
                        observable,
                        plan.preview_grid[0],
                        plan.preview_grid[1],
                        plan.preview_grid[2],
                        plan.z_origin,
                        plan.applied_layer_stride,
                        flat.as_mut_ptr(),
                        len as u64,
                    )
                };
                if rc != ffi::FULLMAG_FDM_OK {
                    return Err(self.last_error_or("copy_field_preview failed"));
                }
                flat
            }
        };
        Ok(build_grid_preview_field_from_flat_plan(
            request,
            &plan,
            flat,
            quantity,
            active_mask.map(|mask| resample_grid_mask(mask, &plan)),
        ))
    }

    fn frozen_mask_values(&self) -> Result<Vec<f64>, RunError> {
        self.frozen_mask
            .as_deref()
            .map(|mask| mask.iter().map(|frozen| f64::from(*frozen)).collect())
            .ok_or_else(|| RunError {
                message: "CUDA FDM snapshot 'frozen_spins': constraint is not active".to_string(),
            })
    }

    pub fn upload_magnetization(&mut self, magnetization: &[[f64; 3]]) -> Result<(), RunError> {
        let flat = flatten_vectors_f64(magnetization);
        let rc = unsafe {
            ffi::fullmag_fdm_backend_upload_magnetization_f64(
                self.handle as *mut _,
                flat.as_ptr(),
                flat.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("upload_magnetization failed"));
        }
        Ok(())
    }

    pub(crate) fn reconfigure_hysteresis_stage(
        &mut self,
        plan: &fullmag_ir::FdmPlanIR,
        stats_policy: NativeStatsPolicy,
    ) -> Result<(), RunError> {
        ensure_cuda_boundary_correction_supported(plan)?;
        let integrator_choice = plan
            .integrator
            .unwrap_or(fullmag_ir::IntegratorChoice::Heun);
        validate_native_adaptive_policy(
            integrator_choice,
            plan.adaptive_timestep.as_ref(),
            plan.temperature.unwrap_or(0.0) > 0.0,
            plan.oersted_time_dep_kind != 0,
            !plan.spin_transport_plans.is_empty(),
        )?;
        let time_policy = native_time_policy(plan.adaptive_timestep.as_ref())?;
        let disable_precession = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let dt_seconds = plan
            .fixed_timestep
            .or_else(|| {
                plan.adaptive_timestep
                    .as_ref()
                    .and_then(|adaptive| adaptive.dt_initial)
            })
            .unwrap_or(0.0);
        let config = ffi::fullmag_fdm_hysteresis_stage_config_v1 {
            abi_version: ffi::FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_hysteresis_stage_config_v1>() as u32,
            has_external_field: i32::from(plan.external_field.is_some()),
            disable_precession: i32::from(disable_precession),
            has_time_policy: 1,
            reserved0: 0,
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),
            dt_seconds,
            time_policy,
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_reconfigure_hysteresis_stage_v1(
                self.handle as *mut _,
                &config,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("reconfigure_hysteresis_stage failed"));
        }
        self.precession_enabled = !disable_precession;
        self.adaptive_timestep_enabled = plan.adaptive_timestep.is_some();
        self.adaptive_max_error = adaptive_max_error(plan.adaptive_timestep.as_ref());
        self.set_stats_policy(stats_policy)?;
        Ok(())
    }

    pub(crate) fn set_uniform_damping(&mut self, alpha: f64) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_uniform_damping_v1(self.handle as *mut _, alpha)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("set_uniform_damping failed"));
        }
        Ok(())
    }

    pub(crate) fn set_multilayer_layer_damping(&mut self, alphas: &[f64]) -> Result<(), RunError> {
        let layer_count = u32::try_from(alphas.len()).map_err(|_| RunError {
            message: "multilayer layer damping count overflow".to_string(),
        })?;
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_multilayer_layer_damping_v1(
                self.handle as *mut _,
                alphas.as_ptr(),
                layer_count,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("set_multilayer_layer_damping failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_alloc_ring(&mut self, slot_count: u32) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_supervisor_alloc_ring_v1(self.handle as *mut _, slot_count)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("supervisor_alloc_ring failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_save_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_supervisor_save_slot_v1(self.handle as *mut _, slot)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("supervisor_save_slot failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_restore_slot(&mut self, slot: u32) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_supervisor_restore_slot_v1(self.handle as *mut _, slot)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("supervisor_restore_slot failed"));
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
            ffi::fullmag_fdm_backend_supervisor_perturb_v1(
                self.handle as *mut _,
                angle_rad,
                mode_flags,
                seed,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("supervisor_perturb failed"));
        }
        Ok(())
    }

    pub(crate) fn supervisor_prepare_thermal(&mut self) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_supervisor_prepare_thermal_v1(self.handle as *mut _)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("supervisor_prepare_thermal failed"));
        }
        Ok(())
    }

    pub(crate) fn set_thermal(
        &mut self,
        temperature_k: f64,
        thermal_seed: u64,
    ) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_thermal_v1(
                self.handle as *mut _,
                temperature_k,
                thermal_seed,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("set_thermal failed"));
        }
        Ok(())
    }

    pub(crate) fn set_integrator(
        &mut self,
        integrator: fullmag_ir::IntegratorChoice,
    ) -> Result<(), RunError> {
        let native_integrator = match integrator {
            fullmag_ir::IntegratorChoice::Heun => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_HEUN
            }
            fullmag_ir::IntegratorChoice::Rk4 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK4
            }
            fullmag_ir::IntegratorChoice::Rk23 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_RK23
            }
            fullmag_ir::IntegratorChoice::Rk45 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_DP45
            }
            fullmag_ir::IntegratorChoice::Abm3 => {
                ffi::fullmag_fdm_integrator::FULLMAG_FDM_INTEGRATOR_ABM3
            }
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_set_integrator_v1(self.handle as *mut _, native_integrator)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("set_integrator failed"));
        }
        Ok(())
    }

    pub(crate) fn reconfigure_multilayer_hysteresis_stage(
        &mut self,
        plan: &fullmag_ir::FdmMultilayerPlanIR,
    ) -> Result<(), RunError> {
        let disable_precession = llg_overdamped_uses_pure_damping(plan.relaxation.as_ref());
        let dt_seconds = plan.fixed_timestep.unwrap_or(0.0);
        let time_policy = native_time_policy(None)?;
        let config = ffi::fullmag_fdm_hysteresis_stage_config_v1 {
            abi_version: ffi::FULLMAG_FDM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_hysteresis_stage_config_v1>() as u32,
            has_external_field: i32::from(plan.external_field.is_some()),
            disable_precession: i32::from(disable_precession),
            has_time_policy: 1,
            reserved0: 0,
            external_field_am: plan.external_field.unwrap_or([0.0, 0.0, 0.0]),
            dt_seconds,
            time_policy,
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_reconfigure_hysteresis_stage_v1(
                self.handle as *mut _,
                &config,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("reconfigure_multilayer_hysteresis_stage failed"));
        }
        if plan
            .layers
            .iter()
            .all(|layer| layer.material.alpha_field.is_none())
        {
            let alphas: Vec<f64> = plan
                .layers
                .iter()
                .map(|layer| layer.material.damping)
                .collect();
            self.set_multilayer_layer_damping(&alphas)?;
        }
        self.precession_enabled = !disable_precession;
        self.adaptive_timestep_enabled = false;
        self.adaptive_max_error = None;
        Ok(())
    }

    pub fn upload_magnetization_f32(&mut self, magnetization: &[[f32; 3]]) -> Result<(), RunError> {
        let flat = flatten_vectors_f32(magnetization);
        let rc = unsafe {
            ffi::fullmag_fdm_backend_upload_magnetization_f32(
                self.handle as *mut _,
                flat.as_ptr(),
                flat.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("upload_magnetization_f32 failed"));
        }
        Ok(())
    }

    pub fn upload_layer_magnetization(
        &mut self,
        layer_index: u32,
        magnetization: &[[f64; 3]],
    ) -> Result<(), RunError> {
        let flat = flatten_vectors_f64(magnetization);
        let rc = unsafe {
            ffi::fullmag_fdm_backend_upload_layer_magnetization_f64(
                self.handle as *mut _,
                layer_index,
                flat.as_ptr(),
                flat.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("upload_layer_magnetization failed"));
        }
        Ok(())
    }

    pub fn upload_layer_magnetization_f32(
        &mut self,
        layer_index: u32,
        magnetization: &[[f32; 3]],
    ) -> Result<(), RunError> {
        let flat = flatten_vectors_f32(magnetization);
        let rc = unsafe {
            ffi::fullmag_fdm_backend_upload_layer_magnetization_f32(
                self.handle as *mut _,
                layer_index,
                flat.as_ptr(),
                flat.len() as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("upload_layer_magnetization_f32 failed"));
        }
        Ok(())
    }

    /// Resident FP64 BB operation; only the packed layer scalars cross D2H.
    pub(crate) fn multilayer_bb_op(&mut self, op: u32, lambda: f64, scalars: &mut [[f64; 20]]) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fdm_backend_multilayer_bb(
            self.handle, op, lambda, scalars.as_mut_ptr().cast(), (scalars.len() * 20) as u64,
        ) };
        if rc != ffi::FULLMAG_FDM_OK { return Err(self.last_error_or("resident multilayer BB failed")); }
        Ok(())
    }

    /// Resident single-layer PG-BB operation (FP64 & FP32); only packed control scalars cross D2H.
    pub(crate) fn single_layer_bb_op(
        &mut self,
        op: u32,
        lambda: f64,
        scalars: &mut [f64; SINGLE_LAYER_BB_SCALAR_COUNT],
    ) -> Result<(), RunError> {
        let rc = unsafe {
            ffi::fullmag_fdm_backend_single_layer_bb_v1(
                self.handle,
                op,
                lambda,
                scalars.as_mut_ptr(),
                SINGLE_LAYER_BB_SCALAR_COUNT as u64,
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("resident single-layer BB failed"));
        }
        Ok(())
    }

    pub fn refresh_multilayer_demag(&mut self) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fdm_backend_refresh_multilayer_demag(self.handle) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("refresh_multilayer_demag failed"));
        }
        Ok(())
    }

    pub fn snapshot_multilayer_demag_stage_telemetry(
        &mut self,
        layer_count: u64,
    ) -> Result<FdmMultilayerStageTelemetry, RunError> {
        let mut stats = ffi::fullmag_fdm_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            cubic_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            suggested_next_dt: 0.0,
            wall_time_ns: 0,
            hot_loop_d2h_bytes: 0,
            hot_loop_host_sync_count: 0,
            hot_loop_control_scalar_d2h_bytes: 0,
            hot_loop_control_scalar_host_sync_count: 0,
            multilayer_refresh_count: 0,
            multilayer_forward_fft_count: 0,
            multilayer_inverse_fft_count: 0,
            multilayer_pair_accumulation_count: 0,
        };
        let rc =
            unsafe { ffi::fullmag_fdm_backend_snapshot_stats(self.handle as *mut _, &mut stats) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("snapshot multilayer demag telemetry failed"));
        }
        validate_multilayer_stage_telemetry_impl(
            layer_count,
            stats.multilayer_refresh_count,
            stats.multilayer_forward_fft_count,
            stats.multilayer_inverse_fft_count,
            stats.multilayer_pair_accumulation_count,
            self.centered_aligned_multilayer,
        )
    }

    pub(crate) fn snapshot_multilayer_scalars(
        &self,
        layer_count: usize,
    ) -> Result<NativeLayerScalarSnapshot, RunError> {
        let layer_count_u32 = u32::try_from(layer_count).map_err(|_| RunError {
            message: "CUDA multilayer scalar snapshot layer count exceeds u32".to_string(),
        })?;
        if layer_count == 0 {
            return Err(RunError {
                message: "CUDA multilayer scalar snapshot requires at least one layer".to_string(),
            });
        }
        let mut rows = vec![ffi::fullmag_fdm_multilayer_layer_scalars_v1::default(); layer_count];
        let mut e_mel = vec![0.0; layer_count];
        let rc = unsafe {
            ffi::fullmag_fdm_multilayer_snapshot_scalars_v2(
                self.handle, rows.as_mut_ptr(), layer_count_u32, e_mel.as_mut_ptr(),
            )
        };
        if rc == ffi::FULLMAG_FDM_ERR_MTJ_BREAKDOWN {
            let err = self.last_error_or(
                "mtj_barrier_breakdown_exceeded: MTJ tunnel barrier voltage exceeded v_breakdown",
            );
            let message = if err.message.contains("mtj_barrier_breakdown_exceeded") {
                err.message
            } else {
                format!("mtj_barrier_breakdown_exceeded: {}", err.message)
            };
            return Err(RunError { message });
        }
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("snapshot_multilayer_scalars failed"));
        }
        Ok(NativeLayerScalarSnapshot { rows, e_mel })
    }

    pub fn refresh_observables(&mut self) -> Result<(), RunError> {
        let rc = unsafe { ffi::fullmag_fdm_backend_refresh_observables(self.handle as *mut _) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("refresh_observables failed"));
        }
        Ok(())
    }

    pub(crate) fn endpoint_cache_telemetry(&self) -> Result<EndpointCacheTelemetry, RunError> {
        let mut telemetry = ffi::fullmag_fdm_endpoint_cache_telemetry_v1 {
            abi_version: ffi::FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_endpoint_cache_telemetry_v1>() as u32,
            cache_identity_valid: 0,
            stats_valid: 0,
            accepted_state_revision: 0,
            accepted_time_bits: 0,
            source_revision: 0,
            field_revision: 0,
            transport_revision: 0,
            projection_policy_identity: 0,
            valid_field_mask: 0,
            refresh_request_count: 0,
            refresh_execution_count: 0,
            refresh_cache_hit_count: 0,
            invalidation_count: 0,
            stats_snapshot_request_count: 0,
            stats_snapshot_cache_hit_count: 0,
            field_snapshot_request_count: 0,
            field_snapshot_latency_total_ns: 0,
            field_snapshot_latency_max_ns: 0,
            exchange_evaluation_count: 0,
            demag_evaluation_count: 0,
            demag_forward_fft_count: 0,
            demag_inverse_fft_count: 0,
            effective_field_evaluation_count: 0,
            energy_reduction_count: 0,
            last_step_exchange_evaluation_count: 0,
            last_step_demag_evaluation_count: 0,
            last_step_demag_forward_fft_count: 0,
            last_step_demag_inverse_fft_count: 0,
            last_step_effective_field_evaluation_count: 0,
            last_step_energy_reduction_count: 0,
        };
        let rc = unsafe {
            ffi::fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(self.handle, &mut telemetry)
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("endpoint cache telemetry query failed"));
        }
        Ok(EndpointCacheTelemetry {
            cache_identity_valid: telemetry.cache_identity_valid != 0,
            stats_valid: telemetry.stats_valid != 0,
            accepted_state_revision: telemetry.accepted_state_revision,
            valid_field_mask: telemetry.valid_field_mask,
            refresh_request_count: telemetry.refresh_request_count,
            refresh_execution_count: telemetry.refresh_execution_count,
            refresh_cache_hit_count: telemetry.refresh_cache_hit_count,
            invalidation_count: telemetry.invalidation_count,
            stats_snapshot_request_count: telemetry.stats_snapshot_request_count,
            stats_snapshot_cache_hit_count: telemetry.stats_snapshot_cache_hit_count,
            field_snapshot_request_count: telemetry.field_snapshot_request_count,
            field_snapshot_latency_total_ns: telemetry.field_snapshot_latency_total_ns,
            field_snapshot_latency_max_ns: telemetry.field_snapshot_latency_max_ns,
            exchange_evaluation_count: telemetry.exchange_evaluation_count,
            demag_evaluation_count: telemetry.demag_evaluation_count,
            demag_forward_fft_count: telemetry.demag_forward_fft_count,
            demag_inverse_fft_count: telemetry.demag_inverse_fft_count,
            effective_field_evaluation_count: telemetry.effective_field_evaluation_count,
            energy_reduction_count: telemetry.energy_reduction_count,
            last_step_exchange_evaluation_count: telemetry.last_step_exchange_evaluation_count,
            last_step_demag_evaluation_count: telemetry.last_step_demag_evaluation_count,
            last_step_demag_forward_fft_count: telemetry.last_step_demag_forward_fft_count,
            last_step_demag_inverse_fft_count: telemetry.last_step_demag_inverse_fft_count,
            last_step_effective_field_evaluation_count: telemetry
                .last_step_effective_field_evaluation_count,
            last_step_energy_reduction_count: telemetry.last_step_energy_reduction_count,
        })
    }

    pub fn average_magnetization(&self) -> Result<[f64; 3], RunError> {
        let mut avg = [0.0f64; 3];
        let rc = unsafe {
            ffi::fullmag_fdm_backend_average_magnetization_f64(
                self.handle as *mut _,
                avg.as_mut_ptr(),
            )
        };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("average_magnetization failed"));
        }
        Ok(avg)
    }

    /// Snapshot native scalar step statistics without downloading magnetization (`copy_m` D2H)
    /// or building `per_object_scalars`. Used by host-driven line-search trials (e.g. NCG)
    /// where the caller already holds `m` on host and only needs scalar energies/metrics.
    pub(crate) fn snapshot_step_stats_scalars_only(&mut self) -> Result<StepStats, RunError> {
        let mut stats = ffi::fullmag_fdm_step_stats {
            step: 0,
            time_seconds: 0.0,
            dt_seconds: 0.0,
            exchange_energy_joules: 0.0,
            demag_energy_joules: 0.0,
            external_energy_joules: 0.0,
            anisotropy_energy_joules: 0.0,
            cubic_energy_joules: 0.0,
            dmi_energy_joules: 0.0,
            total_energy_joules: 0.0,
            max_effective_field_amplitude: 0.0,
            max_demag_field_amplitude: 0.0,
            max_rhs_amplitude: 0.0,
            max_torque_Apm: 0.0,
            suggested_next_dt: 0.0,
            wall_time_ns: 0,
            hot_loop_d2h_bytes: 0,
            hot_loop_host_sync_count: 0,
            hot_loop_control_scalar_d2h_bytes: 0,
            hot_loop_control_scalar_host_sync_count: 0,
            multilayer_refresh_count: 0,
            multilayer_forward_fft_count: 0,
            multilayer_inverse_fft_count: 0,
            multilayer_pair_accumulation_count: 0,
        };

        let rc =
            unsafe { ffi::fullmag_fdm_backend_snapshot_stats(self.handle as *mut _, &mut stats) };
        if rc != ffi::FULLMAG_FDM_OK {
            return Err(self.last_error_or("snapshot_step_stats failed"));
        }

        let native_metrics =
            validate_native_step_metrics(stats.max_torque_Apm, stats.max_rhs_amplitude)?;
        let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules);
        let mut step_stats = StepStats {
            step: stats.step,
            time: stats.time_seconds,
            dt: stats.dt_seconds,
            e_ex: stats.exchange_energy_joules,
            e_demag: stats.demag_energy_joules,
            e_ext: stats.external_energy_joules,
            e_ani: stats.anisotropy_energy_joules + stats.cubic_energy_joules,
            e_dmi,
            e_rotated_dmi,
            e_total: stats.total_energy_joules,
            max_dm_dt: native_metrics.max_rhs_norm_per_s,
            max_rhs_norm_per_s: native_metrics.max_rhs_norm_per_s,
            max_h_eff: stats.max_effective_field_amplitude,
            max_h_demag: stats.max_demag_field_amplitude,
            max_torque_Apm: native_metrics.max_torque_apm,
            max_torque_T: native_metrics.max_torque_apm * crate::MU0,
            wall_time_ns: stats.wall_time_ns,
            hot_loop_d2h_bytes: stats.hot_loop_d2h_bytes,
            hot_loop_host_sync_count: stats.hot_loop_host_sync_count,
            hot_loop_control_scalar_d2h_bytes: stats.hot_loop_control_scalar_d2h_bytes,
            hot_loop_control_scalar_host_sync_count: stats.hot_loop_control_scalar_host_sync_count,
            ..StepStats::default()
        };
        if self.has_elastodynamics {
            self.set_coupled_energy_stats(&mut step_stats)?;
        }
        Ok(step_stats)
    }

    pub fn snapshot_step_stats(&mut self, grid: [u32; 3]) -> Result<StepStats, RunError> {
        let _ = grid;
        let mut step_stats = self.snapshot_step_stats_scalars_only()?;
        let [mx, my, mz] = self.average_magnetization()?;
        step_stats.mx = mx;
        step_stats.my = my;
        step_stats.mz = mz;
        step_stats.per_object_scalars = single_object_scalars("free", &step_stats);
        Ok(step_stats)
    }

    pub(crate) fn snapshot_step_stats_with_policy(
        &mut self,
        grid: [u32; 3],
        policy: NativeStatsPolicy,
    ) -> Result<StepStats, RunError> {
        let previous = self.stats_policy();
        let changed = previous != policy;
        if changed {
            self.set_stats_policy(policy)?;
        }
        let snapshot = self.snapshot_step_stats(grid);
        let restored = if changed {
            self.set_stats_policy(previous)
        } else {
            Ok(())
        };
        match (snapshot, restored) {
            (Ok(stats), Ok(())) => Ok(stats),
            (Err(error), Ok(())) => Err(error),
            (Ok(_), Err(error)) => Err(error),
            (Err(error), Err(_restore_error)) => Err(error),
        }
    }

    pub(super) fn handle_ptr(&self) -> *mut ffi::fullmag_fdm_backend {
        self.handle
    }

    pub(super) fn last_error_message(&self, fallback: &str) -> RunError {
        self.last_error_or(fallback)
    }

    fn last_error_or(&self, fallback: &str) -> RunError {
        let err = unsafe { ffi::fullmag_fdm_backend_last_error(self.handle as *mut _) };
        let msg = if err.is_null() {
            fallback.to_string()
        } else {
            unsafe { CStr::from_ptr(err) }.to_string_lossy().to_string()
        };
        RunError { message: msg }
    }
}

#[cfg(feature = "cuda")]
impl Drop for NativeFdmBackend {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            if self.gpu_transport_bound {
                let _ = unsafe {
                    fullmag_fdm_sys::gpu_transport_abi_v1::fullmag_fdm_context_unbind_gpu_transport_v1(
                        self.handle,
                    )
                };
                self.gpu_transport_bound = false;
            }
            unsafe { ffi::fullmag_fdm_backend_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(feature = "cuda")]
impl NativeFdmFieldSnapshot {
    fn ensure_ready(&mut self) -> Result<&NativeFieldSnapshotReady, RunError> {
        if self.ready.is_none() {
            let mut data = std::ptr::null();
            let mut len_bytes = 0u64;
            let mut desc = ffi::fullmag_fdm_snapshot_desc {
                cell_count: 0,
                component_count: 0,
                scalar_bytes: 0,
                scalar_type: ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F64,
            };
            let rc = unsafe {
                ffi::fullmag_fdm_field_snapshot_wait(
                    self.handle,
                    &mut data,
                    &mut len_bytes,
                    &mut desc,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!("waiting for CUDA field snapshot '{}' failed", self.name),
                });
            }
            let scalar_type = match desc.scalar_type {
                ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F32 => {
                    NativeFieldSnapshotScalarType::F32
                }
                ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F64 => {
                    NativeFieldSnapshotScalarType::F64
                }
            };
            let len = len_bytes as usize;
            if data.is_null() {
                return Err(RunError {
                    message: format!(
                        "CUDA field snapshot '{}' returned a null payload",
                        self.name
                    ),
                });
            }
            let info = NativeFieldSnapshotInfo {
                cell_count: desc.cell_count as usize,
                component_count: desc.component_count as usize,
                scalar_bytes: desc.scalar_bytes as usize,
                scalar_type,
            };
            validate_native_snapshot_payload(&self.name, info, len)?;
            // SAFETY: `data` points to a CUDA-managed buffer valid until the
            // handle is destroyed.  We copy immediately into an owned Vec so
            // the raw pointer does not escape this block.
            let owned = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len) }.to_vec();
            self.ready = Some(NativeFieldSnapshotReady { data: owned, info });
        }
        Ok(self.ready.as_ref().expect("snapshot ready cached"))
    }

    pub(crate) fn info(&mut self) -> Result<NativeFieldSnapshotInfo, RunError> {
        Ok(self.ensure_ready()?.info)
    }

    pub(crate) fn write_payload(
        &mut self,
        writer: &mut impl Write,
    ) -> Result<NativeFieldSnapshotInfo, RunError> {
        let snapshot_name = self.name.clone();
        let ready = self.ensure_ready()?;
        writer.write_all(&ready.data).map_err(|error| RunError {
            message: format!(
                "failed to write CUDA field snapshot payload for '{}': {}",
                snapshot_name, error
            ),
        })?;
        Ok(ready.info)
    }
}

#[cfg(feature = "cuda")]
impl NativeFdmPreviewSnapshot {
    fn ensure_ready(&mut self) -> Result<&NativeFieldSnapshotReady, RunError> {
        if let Some(inputs) = self.torque_inputs.take() {
            let (mut magnetization, mut effective_field, damping, precession) = *inputs;
            let m = decode_snapshot_vectors(magnetization.ensure_ready()?)?;
            let h = decode_snapshot_vectors(effective_field.ensure_ready()?)?;
            let expected_cells = self
                .plan
                .original_grid
                .iter()
                .map(|n| *n as usize)
                .product::<usize>();
            if m.len() != h.len() || m.len() != expected_cells {
                return Err(RunError {
                    message: "torque snapshot input sizes differ".into(),
                });
            }
            let torque = compute_torque_field(&m, &h, damping, precession);
            let sampled = crate::preview::resample_grid_vectors(&torque, &self.plan);
            let data = sampled
                .iter()
                .flatten()
                .flat_map(|v| v.to_ne_bytes())
                .collect();
            self.ready = Some(NativeFieldSnapshotReady {
                data,
                info: NativeFieldSnapshotInfo {
                    cell_count: sampled.len(),
                    component_count: 3,
                    scalar_bytes: std::mem::size_of::<f64>(),
                    scalar_type: NativeFieldSnapshotScalarType::F64,
                },
            });
        }
        if self.ready.is_none() {
            let mut data = std::ptr::null();
            let mut len_bytes = 0u64;
            let mut desc = ffi::fullmag_fdm_snapshot_desc {
                cell_count: 0,
                component_count: 0,
                scalar_bytes: 0,
                scalar_type: ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F64,
            };
            let rc = unsafe {
                ffi::fullmag_fdm_preview_snapshot_wait(
                    self.handle,
                    &mut data,
                    &mut len_bytes,
                    &mut desc,
                )
            };
            if rc != ffi::FULLMAG_FDM_OK {
                return Err(RunError {
                    message: format!(
                        "waiting for CUDA preview snapshot '{}' failed",
                        self.quantity
                    ),
                });
            }
            let scalar_type = match desc.scalar_type {
                ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F32 => {
                    NativeFieldSnapshotScalarType::F32
                }
                ffi::fullmag_fdm_snapshot_scalar_type::FULLMAG_FDM_SNAPSHOT_SCALAR_F64 => {
                    NativeFieldSnapshotScalarType::F64
                }
            };
            if data.is_null() {
                return Err(RunError {
                    message: format!(
                        "CUDA preview snapshot '{}' returned a null payload",
                        self.quantity
                    ),
                });
            }
            let info = NativeFieldSnapshotInfo {
                cell_count: desc.cell_count as usize,
                component_count: desc.component_count as usize,
                scalar_bytes: desc.scalar_bytes as usize,
                scalar_type,
            };
            validate_native_snapshot_payload(&self.quantity, info, len_bytes as usize)?;
            self.ready = Some(NativeFieldSnapshotReady {
                // SAFETY: `data` is valid until the handle is destroyed.
                // We copy immediately so the raw pointer does not escape.
                data: unsafe { std::slice::from_raw_parts(data.cast::<u8>(), len_bytes as usize) }
                    .to_vec(),
                info,
            });
        }
        Ok(self.ready.as_ref().expect("preview snapshot ready cached"))
    }

    pub fn into_live_preview_field(
        mut self,
        active_mask: Option<&[bool]>,
    ) -> Result<LivePreviewField, RunError> {
        let ready = self.ensure_ready()?;
        let expected_len = ready.info.cell_count * ready.info.component_count;
        let vector_field_values: Vec<f64> = match ready.info.scalar_type {
            NativeFieldSnapshotScalarType::F32 => ready
                .data
                .chunks_exact(std::mem::size_of::<f32>())
                .map(|b| f64::from(f32::from_ne_bytes(b.try_into().unwrap())))
                .collect(),
            NativeFieldSnapshotScalarType::F64 => ready
                .data
                .chunks_exact(std::mem::size_of::<f64>())
                .map(|b| f64::from_ne_bytes(b.try_into().unwrap()))
                .collect(),
        };
        debug_assert_eq!(vector_field_values.len(), expected_len);
        Ok(build_grid_preview_field_from_flat_plan(
            &self.request,
            &self.plan,
            vector_field_values,
            &self.quantity,
            active_mask.map(|mask| resample_grid_mask(mask, &self.plan)),
        ))
    }
}

#[cfg(feature = "cuda")]
impl Drop for NativeFdmFieldSnapshot {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::fullmag_fdm_field_snapshot_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(feature = "cuda")]
impl Drop for NativeFdmPreviewSnapshot {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe { ffi::fullmag_fdm_preview_snapshot_destroy(self.handle) };
            self.handle = std::ptr::null_mut();
        }
    }
}

#[cfg(feature = "cuda")]
fn ffi_grid(cells: [u32; 3], cell_size: [f64; 3]) -> ffi::fullmag_fdm_grid_desc {
    ffi::fullmag_fdm_grid_desc {
        nx: cells[0],
        ny: cells[1],
        nz: cells[2],
        dx: cell_size[0],
        dy: cell_size[1],
        dz: cell_size[2],
    }
}

#[cfg(feature = "cuda")]
fn ffi_complex64_vec(values: &[num_complex::Complex<f64>]) -> Vec<ffi::fullmag_fdm_complex64> {
    values
        .iter()
        .map(|value| ffi::fullmag_fdm_complex64 {
            re: value.re,
            im: value.im,
        })
        .collect()
}

#[cfg(feature = "cuda")]
fn unpack_flat_f64(flat: &[f64]) -> Vec<[f64; 3]> {
    flat.chunks_exact(3)
        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
        .collect()
}

#[cfg(feature = "cuda")]
fn unpack_flat_f32(flat: &[f32]) -> Vec<[f32; 3]> {
    flat.chunks_exact(3)
        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
        .collect()
}

#[cfg(feature = "cuda")]
fn flatten_vectors_f64(vectors: &[[f64; 3]]) -> Vec<f64> {
    vectors
        .iter()
        .flat_map(|vector| vector.iter().copied())
        .collect()
}

#[cfg(feature = "cuda")]
fn flatten_vectors_f32(vectors: &[[f32; 3]]) -> Vec<f32> {
    vectors
        .iter()
        .flat_map(|vector| vector.iter().copied())
        .collect()
}

#[cfg(feature = "cuda")]
fn snapshot_observable(name: &str) -> Option<ffi::fullmag_fdm_observable> {
    let id = crate::quantities::normalize_quantity_id(name).ok()?;
    Some(match CudaSnapshotObservable::from_quantity(id)? {
        CudaSnapshotObservable::M => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_M,
        CudaSnapshotObservable::HEx => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EX,
        CudaSnapshotObservable::HDemag => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_DEMAG
        }
        CudaSnapshotObservable::HExt => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EXT,
        CudaSnapshotObservable::HOe => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_OE,
        CudaSnapshotObservable::HAni => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ANI,
        CudaSnapshotObservable::HRotatedDmi => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI
        }
        CudaSnapshotObservable::HEff => ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_H_EFF,
        CudaSnapshotObservable::EdenEx => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_EX
        }
        CudaSnapshotObservable::EdenDemag => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG
        }
        CudaSnapshotObservable::EdenExt => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_EXT
        }
        CudaSnapshotObservable::EdenDrive => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE
        }
        CudaSnapshotObservable::EdenAni => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_ANI
        }
        CudaSnapshotObservable::EdenDmi => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DMI
        }
        CudaSnapshotObservable::EdenRotatedDmi => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_ROTATED_DMI
        }
        CudaSnapshotObservable::EdenTotal => {
            ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL
        }
    })
}

#[cfg(feature = "cuda")]
fn is_scalar_quantity_name(name: &str) -> bool {
    crate::quantities::normalize_quantity_id(name)
        .ok()
        .is_some_and(|id| {
            id == QuantityId::FrozenSpins
                || CudaSnapshotObservable::from_quantity(id)
                    .is_some_and(CudaSnapshotObservable::is_scalar)
        })
}

#[cfg(all(test, feature = "cuda"))]
mod torque_preview_snapshot_tests {
    use super::*;

    fn captured(name: &str, values: [f64; 3]) -> NativeFdmFieldSnapshot {
        NativeFdmFieldSnapshot {
            handle: std::ptr::null_mut(),
            name: name.into(),
            step: 7,
            time: 1e-12,
            solver_dt: 1e-13,
            ready: Some(NativeFieldSnapshotReady {
                data: values.iter().flat_map(|v| v.to_ne_bytes()).collect(),
                info: NativeFieldSnapshotInfo {
                    cell_count: 1,
                    component_count: 3,
                    scalar_bytes: 8,
                    scalar_type: NativeFieldSnapshotScalarType::F64,
                },
            }),
        }
    }

    #[test]
    fn torque_preview_derives_captured_inputs_in_tesla() {
        let request = LivePreviewRequest {
            quantity: "torque".into(),
            ..Default::default()
        };
        let snapshot = NativeFdmPreviewSnapshot {
            handle: std::ptr::null_mut(),
            plan: plan_grid_preview(&request, [1, 1, 1]),
            request,
            quantity: "torque".into(),
            ready: None,
            torque_inputs: Some(Box::new((
                captured("m", [1.0, 0.0, 0.0]),
                captured("H_eff", [0.0, 1.0 / crate::MU0, 0.0]),
                0.5,
                true,
            ))),
        };
        let field = snapshot.into_live_preview_field(None).unwrap();
        for (actual, expected) in field.vector_field_values.iter().zip([0.0, 0.4, -0.8]) {
            assert!((actual - expected).abs() < 1e-12);
        }
        assert_eq!(field.vector_field_values.len(), 3);
    }
}

#[cfg(feature = "cuda")]
fn decode_snapshot_vectors(ready: &NativeFieldSnapshotReady) -> Result<Vec<[f64; 3]>, RunError> {
    validate_native_snapshot_payload("torque input", ready.info, ready.data.len())?;
    if ready.info.component_count != 3 {
        return Err(RunError {
            message: "torque snapshot requires vector inputs".into(),
        });
    }
    Ok(ready
        .data
        .chunks_exact(3 * ready.info.scalar_bytes)
        .map(|cell| {
            std::array::from_fn(|component| {
                let offset = component * ready.info.scalar_bytes;
                match ready.info.scalar_type {
                    NativeFieldSnapshotScalarType::F32 => {
                        f32::from_ne_bytes(cell[offset..offset + 4].try_into().unwrap()) as f64
                    }
                    NativeFieldSnapshotScalarType::F64 => {
                        f64::from_ne_bytes(cell[offset..offset + 8].try_into().unwrap())
                    }
                }
            })
        })
        .collect())
}

#[cfg(feature = "cuda")]
fn validate_native_snapshot_payload(
    quantity: &str,
    info: NativeFieldSnapshotInfo,
    len_bytes: usize,
) -> Result<(), RunError> {
    let expected_components = if is_scalar_quantity_name(quantity) {
        1
    } else {
        3
    };
    if info.component_count != expected_components {
        return Err(RunError {
            message: format!(
                "CUDA snapshot '{quantity}' component_count={} does not match expected {expected_components}",
                info.component_count
            ),
        });
    }
    let expected_scalar_bytes = match info.scalar_type {
        NativeFieldSnapshotScalarType::F32 => std::mem::size_of::<f32>(),
        NativeFieldSnapshotScalarType::F64 => std::mem::size_of::<f64>(),
    };
    if info.scalar_bytes != expected_scalar_bytes {
        return Err(RunError {
            message: format!(
                "CUDA snapshot '{quantity}' scalar_bytes={} does not match scalar type ({expected_scalar_bytes})",
                info.scalar_bytes
            ),
        });
    }
    let expected_len = info
        .cell_count
        .checked_mul(info.component_count)
        .and_then(|count| count.checked_mul(info.scalar_bytes))
        .ok_or_else(|| RunError {
            message: format!("CUDA snapshot '{quantity}' payload length overflows usize"),
        })?;
    if len_bytes != expected_len {
        return Err(RunError {
            message: format!(
                "CUDA snapshot '{quantity}' payload length {len_bytes} does not match expected {expected_len} bytes"
            ),
        });
    }
    Ok(())
}

#[cfg(feature = "cuda")]
/// Combinations that the CUDA lane does not yet realize with a heterogeneous
/// material (note 0104, `material-regions-fdm-lane-realization`). Forced GPU
/// fails here instead of falling back to the CPU reference.
fn ensure_cuda_heterogeneous_material_supported(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<(), RunError> {
    match plan.cuda_heterogeneous_material_error() {
        Some(message) => Err(RunError { message }),
        None => Ok(()),
    }
}

#[cfg(any(feature = "cuda", test))]
/// T1 (`boundary_correction="full"`) is not qualified (note 0400, T1 consistency):
/// its stencil over-couples grid-aligned free faces by 4/3. Fail before any
/// allocation; the C ABI repeats the check.
fn ensure_cuda_boundary_correction_supported(
    plan: &fullmag_ir::FdmPlanIR,
) -> Result<(), RunError> {
    if plan.boundary_correction.as_deref() == Some("full") {
        return Err(RunError {
            message: "fdm_boundary_correction_t1_unqualified: T1 boundary-corrected exchange is \
                      not consistent with the planner's boundary distances (note 0400, T1 consistency); use \
                      boundary_correction=\"volume\" or \"none\""
                .to_string(),
        });
    }
    if plan.boundary_geometry.as_ref().is_some_and(|bg| {
        !bg.demag_corr_target_idx.is_empty()
            || !bg.demag_corr_source_idx.is_empty()
            || !bg.demag_corr_tensor.is_empty()
            || bg.demag_corr_stencil_size != 0
    }) {
        return Err(RunError {
            message: "fdm_sparse_demag_unqualified: rebuild the plan; T0 uses only volume-weighted FFT sources"
                .to_string(),
        });
    }
    if plan.boundary_correction.as_deref() == Some("volume") {
        // The ABI has only one length for all seven buffers. Validate every
        // Rust slice before exposing a pointer to native code.
        let invalid = || RunError {
            message: "fdm_boundary_geometry_invalid: T0 requires one volume fraction and six face links per cell"
                .to_string(),
        };
        let bg = plan.boundary_geometry.as_ref().ok_or_else(invalid)?;
        let count = plan
            .grid
            .cells
            .iter()
            .try_fold(1usize, |n, &d| n.checked_mul(d as usize))
            .filter(|&n| n > 0)
            .ok_or_else(invalid)?;
        for values in [
            &bg.volume_fraction,
            &bg.face_link_xp,
            &bg.face_link_xm,
            &bg.face_link_yp,
            &bg.face_link_ym,
            &bg.face_link_zp,
            &bg.face_link_zm,
        ] {
            if values.len() != count {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

#[test]
fn cuda_t0_rejects_stale_sparse_demag_and_incomplete_geometry_before_ffi() {
    let mut plan = fullmag_ir::FdmPlanIR::default();
    plan.grid.cells = [1; 3];
    plan.boundary_correction = Some("volume".to_string());
    let check_error = |plan: &fullmag_ir::FdmPlanIR, code: &str| {
        let err = ensure_cuda_boundary_correction_supported(plan).unwrap_err();
        assert!(err.message.contains(code), "{}", err.message);
    };
    check_error(&plan, "fdm_boundary_geometry_invalid");
    let clean = fullmag_plan::boundary_geometry::compute_boundary_geometry(
        &|x, _, _| x - 0.5,
        1,
        1,
        1,
        1.0,
        1.0,
        1.0,
        false,
    );
    plan.boundary_geometry = Some(clean.clone());
    ensure_cuda_boundary_correction_supported(&plan).unwrap();
    let mut malformed = clean.clone();
    malformed.face_link_ym.clear();
    plan.boundary_geometry = Some(malformed);
    check_error(&plan, "fdm_boundary_geometry_invalid");
    for field in 0..4 {
        let mut stale = clean.clone();
        match field {
            0 => stale.demag_corr_target_idx.push(0),
            1 => stale.demag_corr_source_idx.push(0),
            2 => stale.demag_corr_tensor.push(0.5),
            _ => stale.demag_corr_stencil_size = 1,
        }
        plan.boundary_geometry = Some(stale);
        check_error(&plan, "fdm_sparse_demag_unqualified");
    }
    plan.boundary_correction = Some("full".to_string());
    check_error(&plan, "fdm_boundary_correction_t1_unqualified");
}

#[cfg(test)]
fn canonical_frozen_spins_cpu_gpu_parity_plan() -> fullmag_ir::FdmPlanIR {
    use std::collections::BTreeMap;

    use fullmag_ir::{
        ConstraintActivationIR, EmptySelectionPolicyIR, ExchangeBoundaryCondition,
        ExecutionPrecision, FdmGridCertificateIR, FdmMaterialIR, FrozenReferencePolicyIR,
        FrozenSpinsIR, GridDimensions, InactiveSelectionPolicyIR, IntegratorChoice,
        SelectionExprIR, SelectionMembershipPolicyIR, SelectionValidationContext,
        FROZEN_SPINS_SCHEMA_VERSION,
    };
    use fullmag_plan::{
        compile_fdm_frozen_spins, FdmFrozenSpinsDomain, FrozenSpinsCompileRequest,
        ResolvedFrozenSpinsReference, SelectionDofMembership,
    };

    let origin_m = [0.0, 0.0, 0.0];
    let grid_cells = [3, 3, 1];
    let cell_size = [5e-9, 5e-9, 10e-9];
    let active_mask = vec![true, true, true, true, false, true, true, true, false];
    let frozen_mask = vec![true, false, false, true, false, false, true, false, false];
    let region_mask = vec![0; 9];
    let initial_magnetization = vec![
        [1.0, 0.0, 0.0],
        [0.9950041652780258, 0.09983341664682815, 0.0],
        [0.9800665778412416, 0.19866933079506122, 0.0],
        // Every canonical parity vector is exactly unit-length in binary64.
        // The CPU reference normalizes at state construction; keeping the
        // fixture on the unit sphere makes the native frozen reference and
        // the captured CPU activation reference the same contract.
        [0.8, 0.0, 0.6],
        [0.6, 0.8, 0.0],
        [0.48, 0.64, 0.6],
        [0.8, -0.6, 0.0],
        [0.28, 0.96, 0.0],
        [0.36, 0.48, 0.8],
    ];
    let active_count = active_mask.iter().filter(|active| **active).count() as u64;
    let grid_certificate = FdmGridCertificateIR::new_with_masks(
        origin_m,
        grid_cells,
        cell_size,
        active_count,
        9 * fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL,
        Some(&active_mask),
        &region_mask,
    )
    .expect("canonical parity FDM grid certificate");

    let memberships = (0..initial_magnetization.len())
        .map(|index| SelectionDofMembership {
            object_ids: vec!["parity-magnet".to_string()],
            region_ids: frozen_mask[index]
                .then(|| ("parity-magnet".to_string(), "frozen-column".to_string()))
                .into_iter()
                .collect(),
        })
        .collect::<Vec<_>>();
    let constraints = [FrozenSpinsIR {
        schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
        id: "cpu-gpu-parity".to_string(),
        name: "CPU/GPU parity frozen column".to_string(),
        enabled: true,
        selector: SelectionExprIR::InRegion {
            object_id: "parity-magnet".to_string(),
            region_id: "frozen-column".to_string(),
        },
        reference: FrozenReferencePolicyIR::CaptureCurrentAtActivation {},
        membership: SelectionMembershipPolicyIR::Static {},
        activation: ConstraintActivationIR::AllStages {},
        empty_selection: EmptySelectionPolicyIR::Error,
        inactive_selection: InactiveSelectionPolicyIR::Error,
    }];
    let references = [ResolvedFrozenSpinsReference {
        constraint_id: "cpu-gpu-parity",
        values: &initial_magnetization,
        source_state_revision: Some(1),
        topology_fingerprint: &grid_certificate.grid_fingerprint,
    }];
    let object_transforms = BTreeMap::new();
    let known_entities =
        SelectionValidationContext::new(["parity-magnet"], [("parity-magnet", "frozen-column")]);
    let resolved = compile_fdm_frozen_spins(
        &FdmFrozenSpinsDomain {
            origin_m,
            counts: grid_cells,
            cell_m: cell_size,
            active_mask: &active_mask,
            memberships: &memberships,
            grid_fingerprint: &grid_certificate.grid_fingerprint,
        },
        &FrozenSpinsCompileRequest {
            constraints: &constraints,
            selections: &[],
            activation_stage_id: None,
            object_transforms: &object_transforms,
            known_entities: &known_entities,
            state_snapshot: None,
            resolved_references: &references,
            expected_source_state_revision: Some(1),
            expected_grid_or_mesh_fingerprint: &grid_certificate.grid_fingerprint,
        },
    )
    .expect("compile canonical Frozen Spins parity carrier through fullmag-plan");
    assert_eq!(resolved.frozen_mask, frozen_mask);
    resolved
        .validate_intrinsic()
        .expect("canonical Frozen Spins carrier intrinsic validation");
    resolved
        .validate_against_active_mask(&active_mask)
        .expect("canonical Frozen Spins carrier active-domain validation");

    let mut plan = fullmag_ir::FdmPlanIR::default();
    plan.origin_m = origin_m;
    plan.grid = GridDimensions { cells: grid_cells };
    plan.cell_size = cell_size;
    plan.grid_certificate = Some(grid_certificate);
    plan.region_mask = region_mask;
    plan.active_mask = Some(active_mask);
    plan.initial_magnetization = initial_magnetization;
    plan.material = FdmMaterialIR {
        name: "Py".to_string(),
        saturation_magnetisation: 800e3,
        exchange_stiffness: 13e-12,
        damping: 0.1,
        ..Default::default()
    };
    plan.gyromagnetic_ratio = 2.211e5;
    plan.precision = ExecutionPrecision::Double;
    plan.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(plan.precision);
    plan.exchange_bc = ExchangeBoundaryCondition::Neumann;
    plan.integrator = Some(IntegratorChoice::Heun);
    plan.fixed_timestep = Some(2.5e-13);
    plan.enable_exchange = true;
    plan.enable_demag = false;
    plan.external_field = Some([1.5e3, -2.0e3, 7.5e2]);
    plan.frozen_spins = Some(resolved);
    plan
}

#[cfg(test)]
mod frozen_spins_native_boundary_tests {
    use super::*;

    #[test]
    fn malformed_frozen_spins_plan_is_rejected_before_cuda_ffi_boundary() {
        let mut plan = canonical_frozen_spins_cpu_gpu_parity_plan();
        plan.frozen_spins
            .as_mut()
            .expect("canonical carrier")
            .mask_sha256 = "0".repeat(64);

        let error = validate_native_frozen_spins_plan(&plan)
            .expect_err("tampered dense mask must fail before CUDA FFI");
        assert!(error.message.contains("rejected before CUDA device probe"));
        assert!(error.message.contains("mask hash"));
    }

    #[test]
    fn intrinsically_consistent_frozen_spin_outside_active_domain_is_rejected_before_cuda_ffi() {
        use sha2::{Digest, Sha256};

        let mut plan = canonical_frozen_spins_cpu_gpu_parity_plan();
        let resolved = plan.frozen_spins.as_mut().expect("canonical carrier");
        resolved.frozen_mask[4] = true;
        let mut hash = Sha256::new();
        hash.update((resolved.frozen_mask.len() as u64).to_le_bytes());
        hash.update(
            resolved
                .frozen_mask
                .iter()
                .map(|value| u8::from(*value))
                .collect::<Vec<_>>(),
        );
        let mask_sha256 = format!("{:x}", hash.finalize());
        resolved.frozen_dof_count = 4;
        resolved.free_dof_count = 3;
        resolved.mask_sha256 = mask_sha256.clone();
        resolved.certificate.raw_candidate_dof_count = 4;
        resolved.certificate.frozen_dof_count = 4;
        resolved.certificate.free_dof_count = 3;
        resolved.certificate.mask_sha256 = mask_sha256;
        resolved
            .validate_intrinsic()
            .expect("fixture must pass intrinsic validation before active-domain validation");

        let error = validate_native_frozen_spins_plan(&plan)
            .expect_err("frozen inactive DOF must fail before CUDA FFI");
        assert!(error.message.contains("rejected before CUDA device probe"));
        assert!(error.message.contains("outside_active_domain"));
    }

    #[test]
    fn frozen_spins_plan_without_grid_certificate_is_rejected_before_cuda_ffi() {
        let mut plan = canonical_frozen_spins_cpu_gpu_parity_plan();
        plan.grid_certificate = None;

        let error = validate_native_frozen_spins_plan(&plan)
            .expect_err("native boundary must require a topology certificate in every build");
        assert!(error.message.contains("authoritative FDM grid certificate"));
        assert!(error.message.contains("before CUDA device probe"));
    }
}

#[cfg(all(test, feature = "cuda"))]
mod tests {
    use super::*;
    use crate::preview::build_grid_preview_field;
    use crate::types::LivePreviewRequest;
    use fullmag_engine::{
        CellSize, CubicAnisotropyConfig, EffectiveFieldTerms, ExchangeLlgProblem, LlgConfig,
        MaterialParameters, TimeIntegrator, UniaxialAnisotropyConfig,
    };

    #[test]
    fn copy_adaptive_attempt_summary_validates_one_accepted_batch() {
        let record = ffi::fullmag_fdm_adaptive_attempt_v1 {
            abi_version: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_adaptive_attempt_v1>() as u32,
            attempt_index: 0,
            decision: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ACCEPTED,
            reason: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_WITHIN_TOLERANCE,
            reserved0: 0,
            dt_attempt_seconds: 1e-15,
            normalized_error: 0.25,
            ratio: 1.5,
            dt_next_seconds: 1.5e-15,
        };
        assert_eq!(
            validate_adaptive_attempt_batch(&[record]).unwrap(),
            (0, 0.25)
        );
    }

    #[test]
    fn copy_adaptive_attempt_summary_rejects_nonterminal_batch() {
        let record = ffi::fullmag_fdm_adaptive_attempt_v1 {
            abi_version: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ABI_V1,
            struct_size: std::mem::size_of::<ffi::fullmag_fdm_adaptive_attempt_v1>() as u32,
            attempt_index: 0,
            decision: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_RETRY,
            reason: ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_ERROR_ABOVE_TOLERANCE,
            reserved0: 0,
            dt_attempt_seconds: 1e-15,
            normalized_error: 2.0,
            ratio: 0.5,
            dt_next_seconds: 5e-16,
        };
        assert!(validate_adaptive_attempt_batch(&[record]).is_err());
    }

    #[test]
    fn native_fdm_frozen_spins_capability_gate_accepts_advertised_single_grid_lane() {
        ensure_cuda_frozen_spins_supported(false, 0)
            .expect("the legacy null-mask path must remain available");
        let error = ensure_cuda_frozen_spins_supported(true, 0)
            .expect_err("an unadvertised frozen-spin request must fail closed");
        assert!(error.message.contains("frozen_spins_cuda_unqualified"));
        ensure_cuda_frozen_spins_supported(true, ffi::FULLMAG_FDM_CAPABILITY_FROZEN_SPINS_V1)
            .expect("the versioned capability bit admits the single-grid ABI payload");
    }

    #[test]
    fn frozen_spins_preview_uses_retained_plan_mask_without_cuda_snapshot() {
        let backend = NativeFdmBackend {
            handle: std::ptr::null_mut(),
            cell_count: 4,
            active_mask: None,
            ms_field: None,
            frozen_mask: Some(vec![true, false, false, true]),
            precision: ExecutionPrecision::Double,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::default(),
            damping: 0.01,
            precession_enabled: true,
            gpu_transport_bound: false,
            adaptive_timestep_enabled: false,
            adaptive_max_error: None,
            stats_policy: NativeStatsPolicy::full(1),
            rotated_dmi_only: false,
            centered_aligned_multilayer: false,
            has_elastodynamics: false,
            resolved_thermal_seed: None,
        };
        let request = LivePreviewRequest {
            quantity: "frozen_spins".to_string(),
            auto_scale_enabled: false,
            ..Default::default()
        };

        let sync = backend
            .copy_live_preview_field(&request, [2, 2, 1], None)
            .expect("synchronous Frozen Spins preview");
        let asynchronous = backend
            .begin_live_preview_snapshot(&request, [2, 2, 1])
            .expect("begin host-backed Frozen Spins preview")
            .into_live_preview_field(None)
            .expect("collect host-backed Frozen Spins preview");

        assert_eq!(sync.quantity, "frozen_spins");
        assert_eq!(sync.unit, "1");
        assert_eq!(sync.vector_field_values, vec![1.0, 0.0, 0.0, 1.0]);
        assert_eq!(asynchronous, sync);
        assert!(can_materialize_preview_quantity(QuantityId::FrozenSpins));
    }

    #[test]
    fn solved_antenna_basis_payload_scales_field_by_peak_current_and_preserves_waveform() {
        let mut plan = make_relaxation_precession_test_plan();
        plan.grid = GridDimensions { cells: [2, 1, 1] };
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; 2];
        plan.time_stage = fullmag_ir::TimeStageContextIR {
            static_field_probe: None,
            active_stage_id: None,
            start_time_s: 0.25,
            waveform_origin_time_s: None,
            output_origin_time_s: None,
            study_kind: fullmag_ir::StudyKindIR::TimeEvolution,
        };
        plan.solved_antenna_drive_bases = vec![fullmag_ir::ResolvedSolvedAntennaDriveBasisIR {
            drive: fullmag_ir::SolvedAntennaDriveIR {
                id: "antenna-1-port-1".into(),
                name: "antenna-1 port 1".into(),
                projection_ref: "projection-1".into(),
                port_mode_id: "port-1".into(),
                peak_current_a: 2.5,
                waveform: fullmag_ir::TimeDependenceIR::Sinusoidal {
                    frequency_hz: 1.0e9,
                    phase_rad: 0.125,
                    offset: 0.25,
                },
                bandwidth_declaration: None,
                time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
                activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            },
            solution_id: "solution-1".into(),
            source_object_id: "antenna-1".into(),
            field_xyz_apm_per_a: vec![[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]],
            projection_signature: "projection-signature".into(),
        }];

        let payload = native_regional_field_drive_payload(&plan)
            .expect("solved antenna basis should be accepted")
            .expect("one solved antenna basis should produce one native descriptor");

        assert_eq!(payload.descriptors.len(), 1);
        assert_eq!(payload._fields[0], vec![2.5, 5.0, 7.5, 10.0, 12.5, 15.0]);
        let descriptor = &payload.descriptors[0];
        assert_eq!(
            descriptor.drive.waveform,
            ffi::fullmag_fdm_regional_field_drive_waveform::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_SINUSOIDAL
        );
        assert_eq!(descriptor.drive.stage_start_time_s, 0.25);
        assert_eq!(descriptor.waveform_origin_time_s, 0.25);
        assert_eq!(descriptor.drive.frequency_hz, 1.0e9);
        assert_eq!(descriptor.drive.phase_rad, 0.125);
        assert_eq!(descriptor.drive.offset, 0.25);
        assert_eq!(
            descriptor.drive.time_origin,
            ffi::fullmag_fdm_regional_field_drive_time_origin::FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL
        );
        plan.time_stage.waveform_origin_time_s = Some(0.125);
        let resumed = native_regional_field_drive_payload(&plan)
            .unwrap()
            .expect("resumed segment retains its solved basis");
        assert_eq!(resumed.descriptors[0].drive.stage_start_time_s, 0.25);
        assert_eq!(resumed.descriptors[0].waveform_origin_time_s, 0.125);
        plan.time_stage.study_kind = fullmag_ir::StudyKindIR::Relaxation;
        let error = native_regional_field_drive_payload(&plan)
            .err()
            .expect("inactive resolved basis must be rejected");
        assert!(error.message.contains("inactive in the current stage"));
    }

    #[test]
    fn prescribed_sot_formula_mapping_preserves_legacy_and_selects_v1_explicitly() {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        assert_eq!(
            ffi_prescribed_sot_formula(&plan).unwrap(),
            ffi::fullmag_fdm_prescribed_sot_formula::FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0
        );

        plan.sot_formula_version = Some("prescribed_sot.legacy_fullmag.v0".to_string());
        assert_eq!(
            ffi_prescribed_sot_formula(&plan).unwrap(),
            ffi::fullmag_fdm_prescribed_sot_formula::FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0
        );

        plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".to_string());
        assert_eq!(
            ffi_prescribed_sot_formula(&plan).unwrap(),
            ffi::fullmag_fdm_prescribed_sot_formula::FULLMAG_FDM_PRESCRIBED_SOT_V1
        );

        plan.sot_formula_version = Some("prescribed_sot.unknown".to_string());
        assert!(ffi_prescribed_sot_formula(&plan).is_err());
    }
    use fullmag_ir::{
        AxisBoundary, ExchangeBoundaryCondition, ExecutionPrecision, FdmDemagPeriodicityIR,
        FdmMaterialIR, FdmPeriodicityIR, FdmPlanIR, GridDimensions, IntegratorChoice,
        RelaxationAlgorithmIR, RelaxationControlIR,
    };

    #[test]
    fn native_fdm_snapshot_observable_accepts_anisotropy_field() {
        assert!(
            snapshot_observable("H_ani").is_some(),
            "native CUDA FDM must expose H_ani as a first-class observable"
        );
        assert!(
            snapshot_observable("H_ANI").is_some(),
            "native CUDA FDM must accept ABI-style H_ANI snapshot names"
        );
    }

    #[test]
    fn native_fdm_snapshot_observable_accepts_all_scalar_energy_densities() {
        let scalar_observables = [
            (
                "eden_ex",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_EX,
            ),
            (
                "eden_demag",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DEMAG,
            ),
            (
                "eden_ext",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_EXT,
            ),
            (
                "eden_drive",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DRIVE,
            ),
            (
                "eden_ani",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_ANI,
            ),
            (
                "eden_dmi",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_DMI,
            ),
            (
                "eden_total",
                ffi::fullmag_fdm_observable::FULLMAG_FDM_OBSERVABLE_EDEN_TOTAL,
            ),
        ];

        for (name, expected) in scalar_observables {
            assert_eq!(snapshot_observable(name), Some(expected), "{name}");
            assert!(is_scalar_quantity_name(name), "{name} must be scalar");
        }
        assert!(snapshot_observable("not_a_quantity").is_none());
        assert!(!is_scalar_quantity_name("not_a_quantity"));
    }

    #[test]
    fn native_fdm_snapshot_descriptor_requires_quantity_shape_and_exact_payload() {
        let info = NativeFieldSnapshotInfo {
            cell_count: 4,
            component_count: 1,
            scalar_bytes: 8,
            scalar_type: NativeFieldSnapshotScalarType::F64,
        };
        validate_native_snapshot_payload("eden_total", info, 32)
            .expect("scalar snapshot descriptor should be accepted");

        let error = validate_native_snapshot_payload("eden_total", info, 96)
            .expect_err("scalar payload with vector byte length must fail closed");
        assert!(error.message.contains("payload length"));

        let error = validate_native_snapshot_payload(
            "H_demag",
            NativeFieldSnapshotInfo {
                component_count: 1,
                ..info
            },
            32,
        )
        .expect_err("vector quantity must not accept scalar descriptor");
        assert!(error.message.contains("component_count"));
    }

    #[test]
    fn cuda_accepts_heterogeneous_ms_alpha_core() {
        let mut plan = make_relaxation_precession_test_plan();
        plan.material.ms_field = Some(vec![7.5e5; plan.initial_magnetization.len()]);
        plan.material.alpha_field = Some(vec![0.05; plan.initial_magnetization.len()]);
        ensure_cuda_heterogeneous_material_supported(&plan)
        .expect("exchange/demag/Zeeman/LLG core accepts cellwise Ms and alpha");
    }

    #[test]
    fn cuda_accepts_heterogeneous_material_with_thermal_noise() {
        let mut plan = make_relaxation_precession_test_plan();
        plan.material.ms_field = Some(vec![7.5e5; plan.initial_magnetization.len()]);
        plan.material.alpha_field = Some(vec![0.05; plan.initial_magnetization.len()]);
        plan.temperature = Some(300.0);
        ensure_cuda_heterogeneous_material_supported(&plan)
            .expect("single-grid CUDA supports heterogeneous Ms/alpha with thermal noise");
    }

    #[test]
    fn cuda_rejects_heterogeneous_exchange_with_dmi() {
        let mut plan = make_relaxation_precession_test_plan();
        plan.material.a_field = Some(vec![13e-12; plan.initial_magnetization.len()]);
        plan.interfacial_dmi = Some(1e-3);
        let error = ensure_cuda_heterogeneous_material_supported(&plan)
        .expect_err("DMI boundary conditions need a local A");
        assert!(error.message.contains("dmi_variable_exchange"));
    }

    #[test]
    fn cuda_fp64_rotated_dmi_uses_local_ms_without_changing_energy() {
        if !is_cuda_available() {
            eprintln!("skipping rotated DMI cellwise Ms parity: CUDA unavailable");
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.rotated_interfacial_dmi = Some(0.004);
        let cells = plan.initial_magnetization.len();
        let scalar_ms = plan.material.saturation_magnetisation;
        let mut uniform = NativeFdmBackend::create(&plan).expect("scalar Ms rDMI plan");
        uniform.refresh_observables().expect("refresh scalar Ms fields");
        let scalar_field = uniform.copy_h_rotated_dmi(cells).expect("scalar Ms rDMI field");
        let scalar_energy = uniform.snapshot_step_stats(plan.grid.cells)
            .expect("scalar Ms energy").e_rotated_dmi;
        assert!(scalar_field.iter().flatten().any(|h| h.abs() > 1.0));

        let ms: Vec<_> = (0..cells).map(|i| scalar_ms * (1.0 + i as f64 / 8.0)).collect();
        let expected: Vec<_> = scalar_field.iter().zip(&ms)
            .map(|(field, local_ms)| field.map(|value| value * scalar_ms / local_ms))
            .collect();
        plan.material.ms_field = Some(ms);
        let mut heterogeneous = NativeFdmBackend::create(&plan).expect("cellwise Ms rDMI plan");
        heterogeneous.refresh_observables().expect("refresh cellwise Ms fields");
        let actual = heterogeneous.copy_h_rotated_dmi(cells).expect("cellwise Ms rDMI field");
        let energy = heterogeneous.snapshot_step_stats(plan.grid.cells)
            .expect("cellwise Ms energy").e_rotated_dmi;

        assert_vector_field_close("cellwise Ms H_rDMI", &actual, &expected, 1e-12, 1e-7);
        assert_scalar_close("fixed-state rDMI energy", energy, scalar_energy, 1e-12, 1e-28);
    }

    #[test]
    fn native_fdm_cuda_preserves_complete_adaptive_policy_before_ffi() {
        let adaptive = fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            atol: 1e-6,
            rtol: 0.0,
            dt_initial: Some(1e-15),
            dt_min: 1e-16,
            dt_max: Some(1e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        };
        let policy = native_time_policy(Some(&adaptive)).expect("complete policy is representable");
        assert_eq!(policy.adaptive_enabled, 1);
        assert_eq!(policy.adaptive_atol, 1e-6);
        assert_eq!(policy.adaptive_rtol, 0.0);
        assert_eq!(policy.adaptive_dt_min, 1e-16);
        assert_eq!(policy.adaptive_dt_max, 1e-14);
        assert_eq!(policy.adaptive_safety, 0.9);
        assert_eq!(policy.adaptive_growth_limit, 2.0);
        assert_eq!(policy.adaptive_shrink_limit, 0.2);
    }

    fn prescribed_adaptive_plan(precision: ExecutionPrecision, dt_min: f64) -> FdmPlanIR {
        let mut plan = make_masked_test_plan(false, precision);
        plan.enable_exchange = false;
        plan.active_mask = None;
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; 9];
        plan.external_field = None;
        plan.static_external_field_xyz = Some(vec![[0.0, 0.0, 1.0e5]; 9]);
        plan.mel_b1 = Some(3.0e6);
        plan.mel_b2 = Some(2.0e6);
        plan.mel_uniform_strain = Some([1.0e-5, 0.0, -1.0e-5, 0.0, 0.0, 0.0]);
        plan.integrator = Some(IntegratorChoice::Rk45);
        plan.fixed_timestep = None;
        plan.adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-6,
            rtol: 0.0,
            dt_initial: Some(1.0e-14),
            dt_min,
            dt_max: Some(1.0e-14),
            safety: 0.9,
            growth_limit: 2.0,
            shrink_limit: 0.2,
            max_spin_rotation: Some(0.1),
            norm_tolerance: None,
        });
        plan
    }

    #[test]
    fn llg_macrospin_cpu_cuda_five_repetitions() {
        use fullmag_engine::{constant_z_field_llg_from_positive_x, EvaluationRequest};
        use std::time::Instant;

        if !is_cuda_available() {
            assert_ne!(
                std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(),
                Ok("1"),
                "LLG macrospin qualification requires native CUDA"
            );
            eprintln!("skipping LLG CPU/CUDA comparison: CUDA unavailable");
            return;
        }

        // Independent, identical copies of one macrospin keep exchange and demag out
        // of the analytical trajectory while exercising the same grid on both lanes.
        const DT: f64 = 1.0e-12;
        const STEPS: usize = 100;
        const HZ: f64 = 1.0e5;
        let mut plan = prescribed_adaptive_plan(ExecutionPrecision::Double, 1.0e-14);
        plan.external_field = Some([0.0, 0.0, HZ]);
        plan.static_external_field_xyz = None;
        plan.mel_b1 = None;
        plan.mel_b2 = None;
        plan.mel_uniform_strain = None;
        let adaptive = plan.adaptive_timestep.as_mut().unwrap();
        adaptive.dt_initial = Some(DT);
        adaptive.dt_max = Some(DT);
        adaptive.max_spin_rotation = None;

        let mut cpu_times = Vec::new();
        let mut gpu_times = Vec::new();
        // One warm-up followed by five independent sessions. Setup, final field
        // copies and receipt validation are outside the timed step loops.
        for repetition in 0..=5 {
            let (problem, initial) =
                crate::fdm::cpu::reference::build_snapshot_problem_and_state(&plan).unwrap();
            assert!(problem.soa_fast_path_supported());
            let mut state = initial.to_soa();
            let mut workspace = problem.create_workspace();
            let mut buffers = problem.create_integrator_buffers();
            let mut cpu_rhs = 0u64;
            let mut cpu_retries = 0u64;
            let start = Instant::now();
            for step in 1..=STEPS {
                let report = problem
                    .step_soa_with_buffers_evaluation(
                        &mut state, DT, &mut workspace, &mut buffers, EvaluationRequest::Full,
                    )
                    .unwrap();
                assert!((report.time_seconds - step as f64 * DT).abs() < 1.0e-23);
                assert!((report.dt_used - DT).abs() < 1.0e-25);
                for attempt in buffers.adaptive_attempts() {
                    cpu_rhs += u64::from(attempt.rhs_evals);
                }
                cpu_retries += buffers.adaptive_attempts().len().saturating_sub(1) as u64;
            }
            let cpu_elapsed = start.elapsed().as_secs_f64();
            let cpu = state.to_aos();

            let mut gpu = NativeFdmBackend::create(&plan).unwrap();
            let mut gpu_retries = 0u64;
            let start = Instant::now();
            for step in 1..=STEPS {
                let report = gpu.step(DT).unwrap();
                assert_eq!(report.step, step as u64);
                assert!((report.time - step as f64 * DT).abs() < 1.0e-23);
                assert!((report.dt - DT).abs() < 1.0e-25);
                gpu_retries += u64::from(report.rejected_attempts);
            }
            let gpu_elapsed = start.elapsed().as_secs_f64();
            let gpu_m = gpu.copy_m(plan.initial_magnetization.len()).unwrap();
            let receipt = gpu.execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict).unwrap();
            assert_eq!(receipt.executed, "cuda_fdm");
            assert_eq!(receipt.fallback_count, 0);
            assert!(receipt.accounting_valid);
            assert_eq!(receipt.executed_device_operator_mask, receipt.required_operator_mask);
            assert_eq!(receipt.executed_unknown_operator_mask | receipt.executed_host_operator_mask, 0);
            let numerics = receipt.adaptive_numerics.as_ref().unwrap();
            assert!(numerics.accounting_valid);
            assert_eq!(numerics.decision_divergence_count, 0);

            let exact = constant_z_field_llg_from_positive_x(
                plan.gyromagnetic_ratio, plan.material.damping, HZ, state.time_seconds,
            );
            let error = |field: &[[f64; 3]]| {
                field.iter().map(|m| {
                    (0..3).map(|axis| (m[axis] - exact[axis]).powi(2)).sum::<f64>().sqrt()
                }).fold(0.0_f64, f64::max)
            };
            let cpu_error = error(cpu.magnetization());
            let gpu_error = error(&gpu_m);
            assert!(cpu_error < 1.0e-8, "CPU analytical error {cpu_error:e}");
            assert!(gpu_error < 1.0e-8, "CUDA analytical error {gpu_error:e}");
            let parity = cpu.magnetization().iter().zip(&gpu_m).map(|(a, b)| {
                (0..3).map(|axis| (a[axis] - b[axis]).powi(2)).sum::<f64>().sqrt()
            }).fold(0.0_f64, f64::max);
            assert!(parity < 1.0e-8, "CPU/CUDA difference {parity:e}");
            if repetition > 0 {
                eprintln!(
                    "LLG repetition={repetition} time_s={:e} steps={STEPS} \
                     cpu_s={cpu_elapsed:e} cuda_s={gpu_elapsed:e} \
                     cpu_rhs={cpu_rhs} cpu_retries={cpu_retries} \
                     cuda_retries={gpu_retries} cuda_fsal_saved={} \
                     cpu_error={cpu_error:e} cuda_error={gpu_error:e} parity={parity:e}",
                    state.time_seconds, gpu.fsal_rhs_evaluations_saved(),
                );
                cpu_times.push(cpu_elapsed);
                gpu_times.push(gpu_elapsed);
            }
        }
        cpu_times.sort_by(f64::total_cmp);
        gpu_times.sort_by(f64::total_cmp);
        eprintln!(
            "LLG five-run step-loop seconds CPU min/median/max={:?} CUDA min/median/max={:?} speedup={:.3}",
            (cpu_times[0], cpu_times[2], cpu_times[4]),
            (gpu_times[0], gpu_times[2], gpu_times[4]),
            cpu_times[2] / gpu_times[2],
        );
    }

    #[test]
    fn prescribed_cuda_does_not_apply_current_one_ulp_early() {
        if !single_layer_cuda_available() {
            eprintln!("skipping prescribed current edge test: CUDA is unavailable");
            return;
        }
        let on = 1.0e-9_f64;
        let start = on.next_down();
        let h = on - start;
        let mut plan = prescribed_adaptive_plan(ExecutionPrecision::Double, h);
        plan.fixed_timestep = Some(h);
        plan.adaptive_timestep = None;
        plan.time_stage.start_time_s = start;
        plan.material.damping = 0.0;
        plan.static_external_field_xyz = None;
        plan.mel_uniform_strain = Some([0.0; 6]);
        plan.current_density = Some([0.0, 0.0, 1.0e11]);
        plan.stt_spin_polarization = Some([0.0, 1.0, 0.0]);
        plan.stt_degree = Some(0.4);
        plan.stt_lambda = Some(1.0);
        plan.stt_thickness = Some(plan.cell_size[2]);
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".into());
        plan.slonczewski_stack_normal = Some([0.0, 0.0, 1.0]);
        plan.slonczewski_active_mask = Some(vec![true; 9]);
        plan.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - t_on)".into(),
            constants: [("t_on".into(), on)].into_iter().collect(),
            event_times_s: vec![on],
        });
        let mut backend = NativeFdmBackend::create(&plan).unwrap();
        assert_eq!(backend.step(h).unwrap().time, h);
        assert_eq!(backend.copy_m(9).unwrap(), plan.initial_magnetization);
        assert_eq!(backend.step(h).unwrap().time, 2.0 * h);
        assert!(backend.copy_m(9).unwrap().iter().all(|v| v[1] < 0.0));

        // Now let the *local* clock itself reach the predecessor. k4 and k5
        // round to the event even before adding the physical offset.
        plan.time_stage.start_time_s = 0.0;
        plan.fixed_timestep = Some(start);
        let mut local = NativeFdmBackend::create(&plan).unwrap();
        assert_eq!(local.step(start).unwrap().time, start);
        assert_eq!(local.step(h).unwrap().time, on);
        assert_eq!(local.copy_m(9).unwrap(), plan.initial_magnetization);
        assert_eq!(local.step(h).unwrap().time, on.next_up());
        assert!(local.copy_m(9).unwrap().iter().all(|v| v[1] < 0.0));

        // A one-ULP pulse has no representable interior timestamp. Its
        // open interval must still apply the full prescribed current.
        let off = on.next_up();
        plan.time_stage.start_time_s = on;
        plan.fixed_timestep = Some(off - on);
        plan.slonczewski_time_expression = None;
        let mut constant = NativeFdmBackend::create(&plan).unwrap();
        constant.step(off - on).unwrap();
        let driven = constant.copy_m(9).unwrap();
        assert!(driven.iter().all(|v| v[1] < 0.0));
        plan.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
            source: "heaviside(t - a) - heaviside(t - b)".into(),
            constants: [("a".into(), on), ("b".into(), off)].into_iter().collect(),
            event_times_s: vec![on, off],
        });
        let mut pulse = NativeFdmBackend::create(&plan).unwrap();
        pulse.step(off - on).unwrap();
        assert_eq!(pulse.copy_m(9).unwrap(), driven);
    }

    #[test]
    fn prescribed_cuda_replaces_an_already_observed_initial_field() {
        if !single_layer_cuda_available() {
            eprintln!("skipping prescribed field cache test: CUDA is unavailable");
            return;
        }
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            let mut plan = prescribed_adaptive_plan(precision, 1e-16);
            plan.mel_uniform_strain = None;
            plan.mel_b1 = None;
            plan.mel_b2 = None;
            plan.static_external_field_xyz = None;
            let mut backend = NativeFdmBackend::create(&plan).unwrap();
            assert_eq!(backend.copy_h_eff(9).unwrap(), vec![[0.0; 3]; 9]);
            // E = a m_x m_y, m = x. Change a without taking a single step.
            for a in [100.0, -50.0] {
                let form = [0.0, 0.0, 0.0, 0.0, 0.0, a, 0.0];
                let rc = unsafe {
                    ffi::fullmag_fdm_context_set_prescribed_mel_v2(
                        backend.handle, u32::MAX, form.as_ptr(), 1,
                    )
                };
                assert_eq!(rc, ffi::FULLMAG_FDM_OK);
                let expected = -a / (crate::MU0 * plan.material.saturation_magnetisation);
                for field in backend.copy_h_eff(9).unwrap() {
                    let tol = if precision == ExecutionPrecision::Single { 1e-5 } else { 1e-12 };
                    assert!((field[1] - expected).abs() < tol, "{precision:?} {field:?} {expected}");
                }
                let stats = backend.snapshot_step_stats(plan.grid.cells).unwrap();
                assert_eq!((stats.step, stats.time), (0, 0.0));
            }
        }
    }

    fn quasistatic_cuda_cube(side: u32) -> FdmPlanIR {
        use fullmag_ir::{
            FdmMechanicalLayoutIR, FdmMechanicalModeIR, FdmMechanicalSolverKindIR,
            MagnetostrictionLawIR,
        };
        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = true;
        plan.external_field = None;
        plan.active_mask = None;
        plan.grid.cells = [side; 3];
        let cells = (side as usize).pow(3);
        plan.cell_size = [10e-9; 3];
        plan.region_mask = vec![0; cells];
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; cells];
        let mut mechanics =
            crate::fdm::cpu::reference::coupled_clock_tests::coupled_test_elastodynamics();
        mechanics.mode = FdmMechanicalModeIR::Quasistatic;
        mechanics.layout = FdmMechanicalLayoutIR::Virieux3d;
        mechanics.requested_linear_solver = FdmMechanicalSolverKindIR::DirectCudssMkl;
        mechanics.resolved_linear_solver = FdmMechanicalSolverKindIR::DirectCudssMkl;
        mechanics.mech_grid = plan.grid.clone();
        mechanics.mech_cell_m = plan.cell_size;
        mechanics.material_id_mask = vec![1; cells];
        mechanics.materials_voigt_lab[0].magnetostriction_law = Some(MagnetostrictionLawIR::Cubic {
            name: "test".into(),
            b1: 0.0,
            b2: 0.0,
        });
        plan.elastodynamics = Some(mechanics);
        plan
    }

    #[test]
    fn quasistatic_cuda_load_work_matches_twice_the_equilibrium_strain_energy() {
        use fullmag_ir::{
            AcousticDriveIR, MechanicalBoundaryConditionIR, MechanicalLoadIR,
            ResolvedAcousticDrivePlanIR, ResolvedFdmMechanicalBcPlanIR,
        };
        if !single_layer_cuda_available() {
            return;
        }

        // At Ku = f, f.u = 2 U_el. The traction on the four side walls
        // exercises both shear closures, each sign and the shared corners.
        for load in ["stress", "traction", "harmonic", "body"] {
            // The body force case also exercises a multi-block work reduction.
            let mut plan = quasistatic_cuda_cube(if load == "body" { 11 } else { 4 });
            let mechanics = plan.elastodynamics.as_mut().unwrap();
            let tau = 1.3e6;
            let sigma = 0.5 * tau;
            if load == "stress" {
                mechanics.loads.push(MechanicalLoadIR::PrescribedStress {
                    stress: [sigma, -sigma, 0.0, 0.0, 0.0, tau],
                });
            } else if load == "body" {
                mechanics.loads.push(MechanicalLoadIR::BodyForce {
                    f: [0.0, 0.0, 1e13],
                });
                mechanics
                    .boundary_conditions
                    .push(ResolvedFdmMechanicalBcPlanIR {
                        object_id: Some("magnet".into()),
                        surface: "z-".into(),
                        bc: MechanicalBoundaryConditionIR::Clamped {
                            surface: "z-".into(),
                        },
                    });
                mechanics.free_component_count = 0;
                mechanics.expected_rbm_nullspace_dim = 0;
            } else {
                for (wall, t) in [
                    ("x-", [-sigma, -tau, 0.0]),
                    ("x+", [sigma, tau, 0.0]),
                    ("y-", [-tau, sigma, 0.0]),
                    ("y+", [tau, -sigma, 0.0]),
                ] {
                    if load == "traction" {
                        mechanics
                            .boundary_conditions
                            .push(ResolvedFdmMechanicalBcPlanIR {
                                object_id: Some("magnet".into()),
                                surface: wall.into(),
                                bc: MechanicalBoundaryConditionIR::PrescribedTraction {
                                    surface: wall.into(),
                                    t,
                                },
                            });
                    } else {
                        mechanics.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
                            drive_id: wall.into(),
                            object_id: "magnet".into(),
                            geometry_name: "magnet".into(),
                            drive: AcousticDriveIR::HarmonicSurfaceTraction {
                                drive_id: wall.into(),
                                object_id: "magnet".into(),
                                surface: wall.into(),
                                traction_phasor_pa: t.map(|value| [value, 0.0]),
                            },
                        });
                    }
                }
            }

            let mut backend = NativeFdmBackend::create(&plan).unwrap();
            backend.solve_mech_quasistatic(0.0).unwrap();
            let (stored, _, coupling, _, _, _) = backend.get_mech_scalars().unwrap();
            let potential = backend.quasistatic_objective(stored).unwrap();
            assert!(
                stored > 0.0 && coupling.abs() < 1e-10 * stored,
                "{load} {stored} {coupling}"
            );
            assert!(
                (potential / stored + 1.0).abs() < 1e-7,
                "{load} {potential} {stored}"
            );
            if load != "body" {
                let exact = (40e-9_f64).powi(3) * (tau.powi(2) + sigma.powi(2)) / (2.0 * 0.65e9);
                assert!(
                    (stored / exact - 1.0).abs() < 1e-7,
                    "{load} {stored} {exact}"
                );
            }
        }
    }

    #[test]
    fn quasistatic_cuda_trial_uses_electric_enthalpy_and_separate_charge_work() {
        use fullmag_ir::{
            ElectricBoundaryConditionIR, ResolvedElectricBoundaryPlanIR,
            ResolvedPiezoelectricMaterialPlanIR,
        };
        if !single_layer_cuda_available() {
            return;
        }
        let mut plan = quasistatic_cuda_cube(4);
        let mechanics = plan.elastodynamics.as_mut().unwrap();
        mechanics.has_piezoelectricity = true;
        let mut e = [[0.0; 6]; 3];
        e[2][2] = 0.02;
        mechanics.materials_voigt_lab[0].piezoelectric = Some(ResolvedPiezoelectricMaterialPlanIR {
            e_voigt_lab_c_per_m2: e,
            epsilon_s_lab_upper_f_per_m: [2e-10, 0.0, 0.0, 2e-10, 0.0, 2e-10],
            epsilon_s_min_eigenvalue_f_per_m: 2e-10,
            free_charge_density_c_per_m3: 0.0,
        });
        let electrode = |side: &str, bc| ResolvedElectricBoundaryPlanIR {
            object_id: Some("magnet".into()),
            material_id: Some(1),
            electrode_index: None,
            surface: side.into(),
            bc,
        };
        mechanics.electric_bcs = vec![
            electrode(
                "z-",
                ElectricBoundaryConditionIR::Grounded {
                    surface: "z-".into(),
                },
            ),
            electrode(
                "z+",
                ElectricBoundaryConditionIR::DirichletPotential {
                    surface: "z+".into(),
                    voltage_v: 0.04,
                    voltage_phasor_v: None,
                    envelope: None,
                },
            ),
        ];
        for rho in [0.0, 500.0, -500.0] {
            plan.elastodynamics.as_mut().unwrap().materials_voigt_lab[0]
                .piezoelectric
                .as_mut()
                .unwrap()
                .free_charge_density_c_per_m3 = rho;
            let mut backend = NativeFdmBackend::create(&plan).unwrap();
            let mut packed = [0.0; SINGLE_LAYER_BB_SCALAR_COUNT];
            backend
                .single_layer_bb_op(SINGLE_LAYER_BB_OP_EVALUATE, 0.0, &mut packed)
                .unwrap();
            let objective = backend.quasistatic_objective(packed[6]).unwrap();
            let (elastic, _, mel, _, _, _) = backend.get_mech_scalars().unwrap();
            let piezo = backend.get_piezo_scalars().unwrap();
            let phi = backend
                .copy_mech_field_f64(ffi::FULLMAG_FDM_MECH_FIELD_PHI_E, 64)
                .unwrap();
            let scale = piezo.e_elec_j;
            assert_eq!(piezo.piezo_active, 1);
            assert!(scale > 0.0 && elastic > 0.0);
            let coupling = piezo.h_piezo_j + scale - elastic;
            assert!(
                coupling.abs() > 1e-6 * scale,
                "{coupling} {elastic} {scale}"
            );
            assert!((packed[6] - piezo.h_piezo_j - mel).abs() < 1e-8 * scale);
            let source = rho * (10e-9_f64).powi(3) * phi.iter().sum::<f64>();
            assert!((objective - packed[6] - source).abs() < 1e-8 * scale);
            if rho != 0.0 {
                assert!(source * rho > 0.0);
            }
        }
        let mechanics = plan.elastodynamics.as_mut().unwrap();
        mechanics.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        mechanics.materials_voigt_lab[0].kinematics = mechanics.kinematics;
        let err = NativeFdmBackend::create(&plan)
            .err()
            .expect("unsupported joint solve");
        assert!(
            err.message.contains("quasistatic_piezo_v22_unsupported"),
            "{}",
            err.message
        );
    }

    #[test]
    fn coupled_cuda_rolls_back_motion_when_final_statistics_fail() {
        if !single_layer_cuda_available() {
            eprintln!("skipping mechanical rollback test: CUDA is unavailable");
            return;
        }
        unsafe extern "C" {
            fn fullmag_fdm_test_inject_step_transaction_failure_once(
                handle: *mut ffi::fullmag_fdm_backend, phase: u32,
            ) -> i32;
        }
        const FINAL_STATS: u32 = 3;
        let h = 1.0e-14;
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            let mut plan = prescribed_adaptive_plan(precision, h);
            plan.mel_b1 = None;
            plan.mel_b2 = None;
            plan.mel_uniform_strain = None;
            plan.fixed_timestep = Some(h);
            plan.adaptive_timestep = None;
            let mut mechanics =
                crate::fdm::cpu::reference::coupled_clock_tests::coupled_test_elastodynamics();
            mechanics.mech_grid = plan.grid.clone();
            mechanics.mech_cell_m = plan.cell_size;
            mechanics.material_id_mask = vec![1; 9];
            plan.elastodynamics = Some(mechanics);
            let state = |backend: &mut NativeFdmBackend| {
                let stats = backend.snapshot_step_stats(plan.grid.cells).unwrap();
                let m = backend.copy_m(9).unwrap();
                let u = backend.copy_mech_field_f64(ffi::FULLMAG_FDM_MECH_FIELD_U, 27).unwrap();
                let v = backend.copy_mech_field_f64(ffi::FULLMAG_FDM_MECH_FIELD_U_DOT, 27).unwrap();
                (stats.step, stats.time, m, u, v)
            };
            let mut solver = NativeFdmBackend::create(&plan).unwrap();
            let before = state(&mut solver);
            let rc = unsafe {
                fullmag_fdm_test_inject_step_transaction_failure_once(solver.handle, FINAL_STATS)
            };
            assert_eq!(rc, ffi::FULLMAG_FDM_OK);
            let err = solver.step(h).unwrap_err();
            assert!(err.message.contains("injected step transaction failure"), "{err:?}");
            assert_eq!(state(&mut solver), before, "failed {precision:?} transaction");
            solver.step(h).unwrap();
            let retry = state(&mut solver);
            assert_eq!((retry.0, retry.1), (1, h));
            assert_ne!(retry.2, before.2);
            assert_ne!(retry.3, before.3);
            assert_ne!(retry.4, before.4);
            let mut clean = NativeFdmBackend::create(&plan).unwrap();
            let _ = state(&mut clean);
            clean.step(h).unwrap();
            assert_eq!(state(&mut clean), retry, "retry must match a clean {precision:?} step");
        }
    }

    #[test]
    fn prescribed_pulse_commits_the_full_rotation_on_cuda() {
        if !single_layer_cuda_available() {
            eprintln!("skipping prescribed pulse test: CUDA is unavailable");
            return;
        }
        let h = 1.0e-13;
        let h_y = 1.0e-3 / crate::MU0;
        let drive = fullmag_ir::RegionalFieldDriveIR {
            id: "pulse".into(),
            name: "Pulse".into(),
            kind: fullmag_ir::FieldDriveKindIR::Regional,
            enabled: true,
            target: fullmag_ir::FieldTargetIR::Global {},
            amplitude_b_t: 1.0e-3,
            direction: [0.0, 1.0, 0.0],
            spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
            waveform: fullmag_ir::TimeDependenceIR::Pulse { t_on: 0.25 * h, t_off: 0.75 * h },
            time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
            activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
            migration: None,
        };
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            for (method, adaptive) in [
                (IntegratorChoice::Heun, false),
                (IntegratorChoice::Rk4, false),
                (IntegratorChoice::Rk23, false),
                (IntegratorChoice::Rk45, false),
                (IntegratorChoice::Rk23, true),
                (IntegratorChoice::Rk45, true),
            ] {
                // A drive beyond slot 31 uses the on-device waveform evaluator.
                let small = 7.0e-12 / 1024.0;
                let edge = (1.0e-12 + 2.1e-11) / 1024.0;
                for (start, padding, absolute) in [
                    (0.0, 0, None),
                    (2.3e-10, 32, None),
                    (small, 0, Some((edge, 3.4e-11 / 1024.0))),
                    (0.0, 32, Some((small, edge))),
                ] {
                    let mut plan = prescribed_adaptive_plan(precision, h);
                    plan.material.damping = 0.0;
                    plan.static_external_field_xyz = None;
                    plan.mel_uniform_strain = Some([0.0; 6]);
                    plan.integrator = Some(method);
                    if adaptive {
                        let policy = plan.adaptive_timestep.as_mut().unwrap();
                        policy.dt_initial = Some(h);
                        policy.dt_min = h / 256.0;
                        policy.dt_max = Some(h);
                        // Mixing a right-limit FSAL derivative into the
                        // embedded estimate must not trigger extra trials.
                        policy.atol = 1.0e-8;
                    } else {
                        plan.fixed_timestep = Some(h);
                        plan.adaptive_timestep = None;
                    }
                    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
                    plan.time_stage.start_time_s = start;
                    for i in 0..=padding {
                        let mut term = drive.clone();
                        term.id = format!("pulse-{i}");
                        if let Some((t_on, t_off)) = absolute {
                            term.time_origin = fullmag_ir::FieldTimeOriginIR::Absolute;
                            term.waveform = fullmag_ir::TimeDependenceIR::Pulse { t_on, t_off };
                        }
                        let amplitude = if i == padding { h_y } else { 0.0 };
                        plan.regional_field_drive_bases.push(
                            fullmag_ir::ResolvedRegionalFieldDriveBasisIR {
                                drive: term.clone(),
                                field_xyz: vec![[0.0, amplitude, 0.0]; 9],
                                projection_signature: term.id.clone(),
                            },
                        );
                        plan.field_drives.push(term);
                    }
                    let mut solver = NativeFdmBackend::create(&plan).unwrap();
                    let (on, off) = absolute.unwrap_or((start + 0.25 * h, start + 0.75 * h));
                    let theta = plan.gyromagnetic_ratio * h_y * (off - on);
                    let mut current = 0.0;
                    for (target, field, angle) in [
                        (on, h_y, 0.0),
                        (off, 0.0, theta),
                        (start + h, 0.0, theta),
                    ] {
                        let local = target - start;
                        let stats = solver.step(local - current).unwrap();
                        assert_eq!(stats.time, local);
                        assert_eq!(crate::fdm::gpu::cuda::canonical_fdm_time(&plan, stats.time), target);
                        current = local;
                        solver.snapshot_step_stats(plan.grid.cells).unwrap();
                        for v in solver.copy_m(9).unwrap() {
                            let tol = if precision == ExecutionPrecision::Single { 1e-10 } else { 1e-13 };
                            assert!((v[2] + angle.sin()).abs() < tol,
                                "{precision:?} {method:?} adaptive={adaptive} padding={padding} mz={} angle={angle}", v[2]);
                        }
                        for v in solver.copy_h_eff(9).unwrap() {
                            assert!((v[1] - field).abs() < 1e-4,
                                "{precision:?} {method:?} adaptive={adaptive} padding={padding} Hy={} expected={field}", v[1]);
                        }
                    }
                    if adaptive && method == IntegratorChoice::Rk45 {
                        let end = current + h / 512.0;
                        let before = solver.copy_m(9).unwrap();
                        assert!(solver.step_single(h, Some(current + h), None).is_err());
                        assert!(solver.step_single(h / 512.0, Some(end), None).is_err());
                        assert_eq!(solver.copy_m(9).unwrap(), before);
                        let last = solver.step_single(h, Some(end), None).unwrap().unwrap();
                        assert_eq!((last.step, last.time, last.dt), (4, end, end - current));
                        assert!(last.dt_suggested.unwrap() >= h / 256.0);
                        assert_eq!(last.rejected_attempts, 0);
                        for v in solver.copy_m(9).unwrap() {
                            let tol = if precision == ExecutionPrecision::Single { 1e-10 } else { 1e-13 };
                            assert!((v[2] + theta.sin()).abs() < tol);
                        }
                    }
                    if adaptive {
                        let receipt = solver
                            .execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict)
                            .unwrap();
                        let telemetry = receipt.adaptive_execution.as_ref().unwrap();
                        assert!(telemetry.accounting_valid);
                        assert_eq!(telemetry.graph_launch_count, 0);
                        assert_eq!(telemetry.realization, "legacy_host_readback");
                        let measurements = receipt.adaptive_numerics.as_ref().unwrap();
                        assert!(measurements.accounting_valid && receipt.accounting_valid);
                        assert_eq!(measurements.decision_divergence_count, 0);
                    }
                }
            }
        }
    }

    #[test]
    fn abm3_cuda_rejects_thermal_at_create_and_reconfiguration() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "ABM3 thermal CUDA regression requires CUDA");
            eprintln!("skipping ABM3 thermal CUDA regression: CUDA is unavailable");
            return;
        }
        let h = 1.0e-14;
        let mut plan = prescribed_adaptive_plan(ExecutionPrecision::Double, h);
        plan.integrator = Some(IntegratorChoice::Abm3);
        plan.fixed_timestep = Some(h);
        plan.adaptive_timestep = None;
        plan.mel_b1 = None;
        plan.mel_b2 = None;
        plan.mel_uniform_strain = None;
        plan.temperature = None;
        let mut solver = NativeFdmBackend::create(&plan).unwrap();
        solver.step(h).unwrap();
        let before = solver.copy_m(9).unwrap();
        let rc = unsafe { ffi::fullmag_fdm_backend_set_thermal_v1(solver.handle, 300.0, 7) };
        assert_eq!(rc, ffi::FULLMAG_FDM_ERR_UNSUPPORTED);
        assert_eq!(solver.copy_m(9).unwrap(), before);
        solver.set_thermal(0.0, 0).unwrap();
        solver.step(h).unwrap();
        plan.temperature = Some(300.0);
        match NativeFdmBackend::create(&plan) {
            Err(error) => assert!(error.message.contains("abm3_thermal"), "{error:?}"),
            Ok(_) => panic!("ABM3 must reject a thermal bath at creation"),
        }
    }

    #[test]
    fn abm3_cuda_late_failure_preserves_history() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "ABM3 rollback regression requires CUDA");
            eprintln!("skipping ABM3 rollback regression: CUDA is unavailable");
            return;
        }
        unsafe extern "C" {
            fn fullmag_fdm_test_inject_step_transaction_failure_once(
                handle: *mut ffi::fullmag_fdm_backend, phase: u32,
            ) -> i32;
        }
        let h = 1.0e-14;
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            for accepted in [1, 3, 4] {
                let mut plan = prescribed_adaptive_plan(precision, h);
                plan.integrator = Some(IntegratorChoice::Abm3);
                plan.fixed_timestep = Some(h);
                plan.adaptive_timestep = None;
                plan.mel_b1 = None;
                plan.mel_b2 = None;
                plan.mel_uniform_strain = None;
                let mut solver = NativeFdmBackend::create(&plan).unwrap();
                let mut clean = NativeFdmBackend::create(&plan).unwrap();
                for _ in 0..accepted {
                    solver.step(h).unwrap();
                    clean.step(h).unwrap();
                }
                let before = solver.copy_m(9).unwrap();
                let rc = unsafe {
                    fullmag_fdm_test_inject_step_transaction_failure_once(solver.handle, 3)
                };
                assert_eq!(rc, ffi::FULLMAG_FDM_OK);
                assert!(solver.step(h).is_err());
                assert_eq!(solver.copy_m(9).unwrap(), before);
                solver.step(h).unwrap();
                clean.step(h).unwrap();
                assert_eq!(solver.copy_m(9).unwrap(), clean.copy_m(9).unwrap());
            }
        }
    }

    #[test]
    fn abm3_cuda_restarts_on_short_step_and_field_change() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "ABM3 history CUDA regression requires CUDA");
            eprintln!("skipping ABM3 history CUDA regression: CUDA is unavailable");
            return;
        }
        let h = 1.0e-14;
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            for change_field in [false, true] {
                let mut plan = prescribed_adaptive_plan(precision, h);
                plan.integrator = Some(IntegratorChoice::Abm3);
                plan.fixed_timestep = Some(h);
                plan.adaptive_timestep = None;
                plan.mel_b1 = None;
                plan.mel_b2 = None;
                plan.mel_uniform_strain = None;
                let mut solver = NativeFdmBackend::create(&plan).unwrap();
                for _ in 0..3 {
                    solver.step(h).unwrap();
                }
                let m = solver.copy_m(9).unwrap();
                let mut reference_plan = plan.clone();
                reference_plan.initial_magnetization = m;
                if change_field {
                    let field = [0.0, 0.0, 2.0e5].repeat(9);
                    let rc = unsafe {
                        ffi::fullmag_fdm_backend_set_static_external_field_f64(
                            solver.handle, field.as_ptr(), field.len() as u64,
                        )
                    };
                    assert_eq!(rc, ffi::FULLMAG_FDM_OK);
                    reference_plan.static_external_field_xyz = Some(vec![[0.0, 0.0, 2.0e5]; 9]);
                }
                let mut fresh = NativeFdmBackend::create(&reference_plan).unwrap();
                let dt = if change_field { h } else { 0.95 * h };
                solver.step(dt).unwrap();
                fresh.step(dt).unwrap();
                let actual = solver.copy_m(9).unwrap();
                let expected = fresh.copy_m(9).unwrap();
                let tolerance = if precision == ExecutionPrecision::Single { 2e-7 } else { 2e-14 };
                for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
                    assert!((a - b).abs() <= tolerance, "{precision:?} field_change={change_field}");
                }
            }
        }
    }

    #[test]
    fn adaptive_error_reporting_preserves_absolute_and_advanced_units() {
        assert_eq!(reported_adaptive_error(0.25, Some(1.0e-6)), 2.5e-7);
        assert_eq!(reported_adaptive_error(0.25, None), 0.25);
        assert_eq!(reported_adaptive_error(0.0, Some(1.0e-6)), 0.0);
    }

    #[test]
    fn adaptive_cuda_reports_embedded_error_when_rotation_controls() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "adaptive error reporting CUDA regression requires CUDA");
            return;
        }
        let h = 1.0e-14;
        for mode in [
            fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            fullmag_ir::AdaptiveToleranceModeIR::Advanced,
        ] {
            for guarded in [false, true] {
                for batched in [false, true] {
                    let mut plan = prescribed_adaptive_plan(ExecutionPrecision::Double, h);
                    plan.integrator = Some(IntegratorChoice::Rk45);
                    plan.material.damping = 0.1;
                    plan.gyromagnetic_ratio = 221100.0;
                    plan.mel_b1 = None;
                    plan.mel_b2 = None;
                    plan.mel_uniform_strain = None;
                    plan.static_external_field_xyz = Some(vec![[0.0, 0.0, 2.0e5]; 9]);
                    let policy = plan.adaptive_timestep.as_mut().unwrap();
                    policy.tolerance_mode = mode.clone();
                    policy.dt_initial = Some(h);
                    policy.dt_min = h;
                    policy.dt_max = Some(h);
                    policy.atol = 1.0e-4;
                    policy.rtol = if matches!(mode, fullmag_ir::AdaptiveToleranceModeIR::Advanced) {
                        1.0e-4
                    } else { 0.0 };
                    policy.max_spin_rotation = guarded.then_some(1.0e-3);
                    policy.norm_tolerance = None;
                    let mut solver = if batched {
                        NativeFdmBackend::create_for_adaptive_batch(&plan).unwrap()
                    } else {
                        NativeFdmBackend::create(&plan).unwrap()
                    };
                    let mut ordinary_error = None;
                    let control_error = if batched {
                        solver.step_adaptive_batch_interruptible(h, h, 1, None)
                            .unwrap().unwrap()[0].normalized_error
                    } else {
                        ordinary_error = solver.step(h).unwrap().error_estimate;
                        let mut record = std::mem::MaybeUninit::uninit();
                        let mut count = 0;
                        let rc = unsafe {
                            ffi::fullmag_fdm_backend_copy_adaptive_attempts_v1(
                                solver.handle, record.as_mut_ptr(), 1, &mut count)
                        };
                        assert_eq!((rc, count), (ffi::FULLMAG_FDM_OK, 1));
                        unsafe { record.assume_init() }.normalized_error
                    };
                    let mut telemetry = std::mem::MaybeUninit::new(
                        ffi::fullmag_fdm_adaptive_numerics_telemetry_v1 {
                            abi_version: ffi::FULLMAG_FDM_ADAPTIVE_NUMERICS_TELEMETRY_ABI_V1,
                            struct_size: std::mem::size_of::<ffi::fullmag_fdm_adaptive_numerics_telemetry_v1>() as u32,
                            ..unsafe { std::mem::zeroed() }
                        });
                    assert_eq!(unsafe {
                        ffi::fullmag_fdm_backend_get_adaptive_numerics_telemetry_v1(
                            solver.handle, telemetry.as_mut_ptr())
                    }, ffi::FULLMAG_FDM_OK);
                    let embedded = unsafe { telemetry.assume_init() }.last_terminal_normalized_error;
                    let expected = reported_adaptive_error(embedded, solver.adaptive_max_error);
                    assert_eq!(solver.reported_terminal_adaptive_error().unwrap(), expected);
                    if !batched {
                        assert_eq!(ordinary_error, Some(expected));
                    }
                    if guarded {
                        assert!(control_error > embedded, "guard must dominate: {control_error} {embedded}");
                    } else {
                        assert_eq!(control_error, embedded);
                    }
                }
            }
        }
    }

    #[test]
    fn adaptive_cuda_rejects_raw_norm_defect_before_projection() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "raw norm CUDA regression requires CUDA");
            eprintln!("skipping raw norm CUDA regression: CUDA is unavailable");
            return;
        }
        let h = 3.0e-12;
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            for method in [IntegratorChoice::Rk23, IntegratorChoice::Rk45] {
                for batched in [false, true] {
                    let mut plan = prescribed_adaptive_plan(precision, h);
                    plan.integrator = Some(method);
                    plan.material.damping = 0.1;
                    plan.gyromagnetic_ratio = 221100.0;
                    plan.mel_b1 = None;
                    plan.mel_b2 = None;
                    plan.mel_uniform_strain = None;
                    plan.static_external_field_xyz = Some(vec![[0.0, 0.0, 2.0e5]; 9]);
                    let policy = plan.adaptive_timestep.as_mut().unwrap();
                    policy.dt_initial = Some(h);
                    policy.dt_min = h;
                    policy.dt_max = Some(h);
                    policy.atol = 1.0e-4;
                    policy.rtol = 0.0;
                    policy.max_spin_rotation = None;
                    policy.norm_tolerance = Some(if method == IntegratorChoice::Rk23 {
                        1.0e-6
                    } else {
                        1.0e-14
                    });
                    let mut solver = if batched {
                        NativeFdmBackend::create_for_adaptive_batch(&plan).unwrap()
                    } else {
                        NativeFdmBackend::create(&plan).unwrap()
                    };
                    let before = solver.copy_m(9).unwrap();
                    let result = if batched {
                        solver.step_adaptive_batch_interruptible(h, h, 1, None).map(|_| ())
                    } else {
                        solver.step(h).map(|_| ())
                    };
                    assert!(result.is_err(), "{precision:?} {method:?} batch={batched}");
                    assert_eq!(solver.copy_m(9).unwrap(), before);
                    let stats = solver.snapshot_step_stats(plan.grid.cells).unwrap();
                    assert_eq!((stats.step, stats.time), (0, 0.0));
                }
            }
        }
    }

    #[test]
    fn prescribed_rk45_stage_end_keeps_policy_and_committed_prefix_on_cuda() {
        if !single_layer_cuda_available() {
            eprintln!("skipping prescribed RK45 endpoint test: CUDA is unavailable");
            return;
        }
        let h = 1.0e-14;
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            let plan = prescribed_adaptive_plan(precision, h);
            let backend = || NativeFdmBackend::create_for_adaptive_batch(&plan).unwrap();
            let short = 0.005 * h;
            let mut solver = backend();
            let accepted = solver.step_rk45_stage_end(h, short).unwrap().unwrap();
            assert_eq!(accepted.len(), 1);
            let step = accepted[0];
            assert_eq!((step.step, step.time, step.dt), (1, short, short));
            assert_eq!((step.rejected_attempts, step.suggested_next_dt), (0, h));
            assert!(step.normalized_error <= 1.0);
            let receipt = solver
                .execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict)
                .unwrap();
            let numerics = receipt.adaptive_numerics.as_ref().unwrap();
            assert_eq!(numerics.terminal_observation_count, 1);
            assert_eq!(numerics.decision_comparison_count, 1);
            assert_eq!(numerics.decision_divergence_count, 0);
            assert!(numerics.accounting_valid && receipt.accounting_valid);
            let mut ordinary = NativeFdmBackend::create_for_adaptive_batch(
                &prescribed_adaptive_plan(precision, short),
            ).unwrap();
            ordinary.step_adaptive_batch_interruptible(short, short, 1, None).unwrap().unwrap();
            let state = solver.copy_m(9).unwrap();
            assert_ne!(state, plan.initial_magnetization);
            assert_eq!(state, ordinary.copy_m(9).unwrap());

            let mut prefix = backend();
            assert!(prefix.step_rk45_stage_end(h, h).is_err());
            assert!(prefix.step_rk45_stage_end(short, short).is_err());
            assert!(prefix.step_adaptive_batch_interruptible(h, short, 1, None).is_err());
            let first = prefix.step_adaptive_batch_interruptible(h, h, 1, None).unwrap().unwrap();
            assert_eq!((first[0].step, first[0].time), (1, h));
            let original = prefix.copy_m(9).unwrap();
            let replace_field = |backend: &mut NativeFdmBackend, hz: f64| {
                let field = [0.0, 0.0, hz].repeat(9);
                let rc = unsafe {
                    ffi::fullmag_fdm_backend_set_static_external_field_f64(
                        backend.handle, field.as_ptr(), field.len() as u64,
                    )
                };
                assert_eq!(rc, ffi::FULLMAG_FDM_OK);
            };
            replace_field(&mut prefix, 1.0e9);
            let end = h + h * 0.5;
            let mut single = NativeFdmBackend::create(&plan).unwrap();
            single.step(h).unwrap();
            let saved = single.copy_m(9).unwrap();
            replace_field(&mut single, 1.0e9);
            let failure = single.step_single(h, Some(end), None).unwrap_err();
            assert!(failure.message.contains("dt_min_exhausted"), "{failure:?}");
            assert!(failure.message.contains("terminal_rk45 dt_attempt_s="), "{failure:?}");
            assert_eq!(single.copy_m(9).unwrap(), saved);
            let stats = single.snapshot_step_stats(plan.grid.cells).unwrap();
            assert_eq!((stats.step, stats.time), (1, h));
            replace_field(&mut single, 1.0e5);
            let retry = single.step_single(h, Some(end), None).unwrap().unwrap();
            assert_eq!((retry.step, retry.time, retry.dt), (2, end, end - h));
            // An unbounded call must not inherit the short-step privilege.
            assert!(single.step(end - h).is_err());
            let stats = single.snapshot_step_stats(plan.grid.cells).unwrap();
            assert_eq!((stats.step, stats.time), (2, end));

            let err = prefix.step_rk45_stage_end(h, end).unwrap_err();
            assert!(err.message.contains("dt_min_exhausted"), "{err:?}");
            assert!(err.message.contains("terminal_rk45 dt_attempt_s="), "{err:?}");
            assert!(err.message.contains("normalized_error="), "{err:?}");
            assert!(err.message.contains("dt_next_s="), "{err:?}");
            let mut failed = std::mem::MaybeUninit::uninit();
            let mut count = 0;
            let rc = unsafe {
                ffi::fullmag_fdm_backend_copy_adaptive_attempts_v1(
                    prefix.handle, failed.as_mut_ptr(), 1, &mut count,
                )
            };
            assert_eq!((rc, count), (ffi::FULLMAG_FDM_OK, 1));
            let failed = unsafe { failed.assume_init() };
            assert_eq!(failed.attempt_index, 0);
            assert_eq!(failed.decision, ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_FAILED);
            assert_eq!(failed.reason, ffi::FULLMAG_FDM_ADAPTIVE_ATTEMPT_DT_MIN_EXHAUSTED);
            assert!(failed.normalized_error.is_finite() && failed.normalized_error > 1.0);
            assert_eq!((failed.dt_attempt_seconds, failed.dt_next_seconds), (end - h, h));
            assert_eq!(prefix.copy_m(9).unwrap(), original);
            let stats = prefix.snapshot_step_stats(plan.grid.cells).unwrap();
            assert_eq!((stats.step, stats.time), (1, h));
            replace_field(&mut prefix, 1.0e5);
            let last = prefix.step_rk45_stage_end(h, end).unwrap().unwrap();
            assert_eq!((last[0].step, last[0].time, last[0].dt), (2, end, end - h));
        }
    }

    #[test]
    fn native_adaptive_batch_constructor_fails_closed_for_time_dependent_current() {
        let mut plan = fullmag_ir::FdmPlanIR {
            adaptive_timestep: Some(fullmag_ir::AdaptiveTimeStepIR {
                tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
                atol: 1e-6,
                rtol: 0.0,
                dt_initial: Some(1e-15),
                dt_min: 1e-16,
                dt_max: Some(1e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            }),
            ..Default::default()
        };
        plan.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
            source: "sin(t)".into(),
            constants: Default::default(),
            event_times_s: Vec::new(),
        });

        let error = match NativeFdmBackend::create_for_adaptive_batch(&plan) {
            Err(error) => error,
            Ok(_) => panic!("native batch constructor must reject J(t) before CUDA creation"),
        };
        assert!(error.message.contains("does not support time-dependent"));
    }

    #[test]
    fn native_fdm_padded_fp64_demag_matches_cpu_in_2d_and_3d_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!("skipping padded FP64 demag parity: CUDA is unavailable");
            return;
        }

        for nz in [1, 3] {
            let cells = [31, 30, nz];
            let count = cells.iter().product::<u32>() as usize;
            let mut plan = make_masked_test_plan(true, ExecutionPrecision::Double);
            plan.grid.cells = cells;
            plan.region_mask.clear();
            plan.active_mask = Some((0..count).map(|i| i % 7 != 0).collect());
            plan.initial_magnetization = (0..count)
                .map(|i| {
                    let (sin, cos) = (0.017 * i as f64).sin_cos();
                    [0.8 * cos, 0.8 * sin, 0.6]
                })
                .collect();
            plan.enable_exchange = false;
            plan.external_field = None;

            let problem = cpu_reference_problem(&plan);
            let state = problem.new_state(plan.initial_magnetization.clone()).unwrap();
            let expected = problem.observable_demag_field(&state).unwrap();
            let mut backend = NativeFdmBackend::create(&plan).unwrap();
            let shape = backend.demag_fft_shape().unwrap();
            assert_eq!(shape, [64, 60, if nz == 1 { 1 } else { 6 }]);
            let actual = backend.copy_h_demag(count).unwrap();
            assert_vector_field_close("padded H_demag [A/m]", &actual, &expected, 1e-10, 1e-7);

            let energy = |field: &[[f64; 3]]| {
                let dot: f64 = field
                    .iter()
                    .zip(&plan.initial_magnetization)
                    .zip(plan.active_mask.as_ref().unwrap())
                    .filter(|(_, active)| **active)
                    .map(|((h, m), _)| h.iter().zip(m).map(|(h, m)| h * m).sum::<f64>())
                    .sum();
                -0.5 * fullmag_engine::MU0 * plan.material.saturation_magnetisation
                    * plan.cell_size.iter().product::<f64>() * dot
            };
            let actual_energy = backend.snapshot_step_stats(cells).unwrap().e_demag;
            let expected_energy = energy(&expected);
            assert!((actual_energy - expected_energy).abs() <= 1e-10 * expected_energy.abs());
            println!("CUDA FP64 grid={cells:?} FFT={shape:?} E_demag={actual_energy:.16e} J");

            drop(backend);
            let multilayer_grid = NativeFdmBackend::create_for_multilayer_grid(&plan).unwrap();
            assert_eq!(multilayer_grid.demag_fft_shape().unwrap(), [62, 60, shape[2]]);
            drop(multilayer_grid);

            plan.precision = ExecutionPrecision::Single;
            plan.precision_policy = fullmag_ir::FdmPrecisionPolicyIR::resolve(plan.precision);
            let fp32 = NativeFdmBackend::create(&plan).unwrap();
            assert_eq!(fp32.demag_fft_shape().unwrap(), [62, 60, shape[2]]);
        }
    }

    #[test]
    fn llg_checkpoint_recovery_metadata_round_trips_native_info_bits() {
        let mut info = ffi::fullmag_fdm_llg_checkpoint_info_v4::default();
        info.schema_version = ffi::FULLMAG_FDM_LLG_CHECKPOINT_SCHEMA_V4;
        info.payload_bytes = 4;
        info.current_time = 0.125;
        info.current_dt = 0.0025;
        info.adaptive_previous_error = f64::from_bits(0x7ff8_0000_0000_0017);
        info.execution_identity.device_ordinal = -7;
        info.workspace_dependency_identity.grid_dx = f64::from_bits(0x8000_0000_0000_0000);
        info.workspace_dependency_identity.mask_topology_sha256 = [0x5a; 32];
        let payload = vec![1, 2, 3, 4];
        let checkpoint = NativeLlgCheckpointV4 {
            info,
            payload_sha256: Sha256::digest(&payload).into(),
            payload: payload.clone(),
        };
        let metadata = NativeLlgCheckpointRecoveryV1::from_checkpoint(
            &checkpoint,
            f64::from_bits(0x3f70_0000_0000_0001),
            2.0,
        );
        let json = serde_json::to_vec(&metadata).expect("serialize recovery metadata");
        let decoded: NativeLlgCheckpointRecoveryV1 =
            serde_json::from_slice(&json).expect("deserialize recovery metadata");
        let (restored, next_dt, horizon) = decoded
            .into_checkpoint(payload)
            .expect("restore portable checkpoint metadata");

        assert_eq!(
            NativeLlgCheckpointInfoV4Wire::from_native(&restored.info),
            NativeLlgCheckpointInfoV4Wire::from_native(&checkpoint.info)
        );
        assert_eq!(next_dt.to_bits(), 0x3f70_0000_0000_0001);
        assert_eq!(horizon.to_bits(), 2.0_f64.to_bits());
        assert_eq!(restored.payload_sha256, checkpoint.payload_sha256);
    }

    #[test]
    fn thermal_cuda_interval_exhaustion_preserves_state_and_allows_retry() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "thermal interval exhaustion regression requires CUDA");
            eprintln!("skipping thermal interval exhaustion regression: CUDA is unavailable");
            return;
        }
        let h = 1.0e-15;
        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.fixed_timestep = Some(h);
        plan.adaptive_timestep = None;
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed, seed: Some(42),
            runtime_stream: Some(fullmag_ir::ThermalStreamState {
                resolved_seed: 42, next_interval: u64::MAX - 1,
            }),
        });
        let mut solver = NativeFdmBackend::create(&plan).unwrap();
        let mut clean = NativeFdmBackend::create(&plan).unwrap();
        solver.step(h).unwrap();
        clean.step(h).unwrap();
        let before = solver.copy_m(plan.initial_magnetization.len()).unwrap();
        let error = solver.step(h).unwrap_err();
        assert!(error.message.contains("thermal_interval_exhausted"), "{error:?}");
        assert_eq!(solver.copy_m(plan.initial_magnetization.len()).unwrap(), before);
        solver.set_thermal(0.0, 0).unwrap();
        clean.set_thermal(0.0, 0).unwrap();
        solver.step(h).unwrap();
        clean.step(h).unwrap();
        assert_eq!(solver.copy_m(plan.initial_magnetization.len()).unwrap(),
                   clean.copy_m(plan.initial_magnetization.len()).unwrap());

        // The raw batch ABI must reject the entire request before any device
        // work if its maximum accepted count would exhaust the interval.
        let mut adaptive = prescribed_adaptive_plan(ExecutionPrecision::Double, h / 4.0);
        adaptive.mel_b1 = None;
        adaptive.mel_b2 = None;
        adaptive.mel_uniform_strain = None;
        let mut batch = NativeFdmBackend::create_for_adaptive_batch(&adaptive).unwrap();
        batch.supervisor_prepare_thermal().unwrap();
        batch.set_thermal(300.0, 42).unwrap();
        assert_eq!(unsafe { ffi::fullmag_fdm_backend_set_thermal_interval_offset_v1(batch.handle, u64::MAX - 1) }, ffi::FULLMAG_FDM_OK);
        let before = batch.copy_m(adaptive.initial_magnetization.len()).unwrap();
        let error = batch.step_adaptive_batch_interruptible(h, 2.0 * h, 2, None).unwrap_err();
        assert!(error.message.contains("thermal_interval_exhausted"), "{error:?}");
        assert_eq!(batch.copy_m(adaptive.initial_magnetization.len()).unwrap(), before);
        batch.set_thermal(0.0, 0).unwrap();
        assert!(!batch.step_adaptive_batch_interruptible(h, 2.0 * h, 2, None).unwrap().unwrap().is_empty());
    }

    #[test]
    fn llg_checkpoint_cuda_binds_thermal_interval_offset() {
        if !single_layer_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_LLG_REQUIRE_CUDA").as_deref(), Ok("1"),
                "thermal checkpoint CUDA regression requires CUDA");
            eprintln!("skipping thermal checkpoint CUDA regression: CUDA is unavailable");
            return;
        }
        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.integrator = Some(IntegratorChoice::Heun);
        plan.fixed_timestep = Some(1.0e-15);
        plan.adaptive_timestep = None;
        plan.temperature = Some(300.0);
        plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
            policy: fullmag_ir::SeedPolicy::Fixed,
            seed: Some(0x5a17),
            runtime_stream: Some(fullmag_ir::ThermalStreamState {
                resolved_seed: 0x5a17, next_interval: 100,
            }),
        });
        let create = |plan: &fullmag_ir::FdmPlanIR| {
            let mut backend = NativeFdmBackend::create(plan).expect("thermal backend");
            backend.set_checkpoint_execution_identity(
                fullmag_ir::BackendTarget::Fdm, "gpu", fullmag_ir::ExecutionMode::Strict,
                IntegratorChoice::Heun,
            ).expect("checkpoint execution identity");
            backend
        };
        let mut continuous = create(&plan);
        for _ in 0..4 { continuous.step(1.0e-15).unwrap(); }
        let checkpoint = continuous.export_llg_checkpoint().unwrap();
        let mut wrong_plan = plan.clone();
        wrong_plan.thermal_seed_config.as_mut().unwrap().runtime_stream = None;
        let mut wrong_offset = create(&wrong_plan);
        assert!(wrong_offset.restore_llg_checkpoint(&checkpoint).is_err());
        let mut restored = create(&plan);
        restored.restore_llg_checkpoint(&checkpoint).unwrap();
        for _ in 0..3 {
            continuous.step(1.0e-15).unwrap();
            restored.step(1.0e-15).unwrap();
        }
        assert_eq!(continuous.copy_m(plan.initial_magnetization.len()).unwrap(),
                   restored.copy_m(plan.initial_magnetization.len()).unwrap());
    }

    #[test]
    fn llg_checkpoint_wrapper_restores_bitwise_for_supported_integrators_and_seeded_thermal() {
        use fullmag_ir::IntegratorChoice::{Abm3, Heun, Rk23, Rk4, Rk45};

        for integrator in [Heun, Rk4, Rk23, Rk45, Abm3] {
            assert_llg_checkpoint_round_trip(integrator, false, false, integrator == Heun);
        }
        assert_llg_checkpoint_round_trip(Heun, false, true, false);
        for integrator in [Rk23, Rk45] {
            assert_llg_checkpoint_round_trip(integrator, true, false, false);
        }
    }

    fn assert_llg_checkpoint_round_trip(
        integrator: fullmag_ir::IntegratorChoice,
        adaptive: bool,
        thermal: bool,
        check_corruption: bool,
    ) {
        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.integrator = Some(integrator);
        if adaptive {
            plan.fixed_timestep = None;
            plan.adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
                tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
                atol: 1.0e-8,
                rtol: 0.0,
                dt_initial: Some(1.0e-15),
                dt_min: 1.0e-17,
                dt_max: Some(1.0e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.25,
                max_spin_rotation: None,
                norm_tolerance: None,
            });
        } else {
            plan.fixed_timestep = Some(1.0e-15);
            plan.adaptive_timestep = None;
        }
        if thermal {
            plan.temperature = Some(300.0);
            plan.thermal_seed_config = Some(fullmag_ir::ThermalSeedConfig {
                runtime_stream: None,
                policy: fullmag_ir::SeedPolicy::Fixed,
                seed: Some(0x5a17),
            });
        }
        let mut continuous_dt = plan
            .adaptive_timestep
            .as_ref()
            .and_then(|policy| policy.dt_initial)
            .or(plan.fixed_timestep)
            .expect("checkpoint timestep");
        let configure_identity = |backend: &mut NativeFdmBackend| {
            backend
                .set_checkpoint_execution_identity(
                    fullmag_ir::BackendTarget::Fdm,
                    "gpu",
                    fullmag_ir::ExecutionMode::Strict,
                    integrator,
                )
                .expect("checkpoint execution identity");
        };
        let advance = |backend: &mut NativeFdmBackend, dt: &mut f64| {
            let stats = backend.step(*dt).expect("LLG checkpoint step");
            if let Some(next_dt) = stats.dt_suggested {
                *dt = next_dt;
            }
            stats
        };

        let mut continuous = NativeFdmBackend::create(&plan).expect("continuous backend");
        configure_identity(&mut continuous);
        for _ in 0..4 {
            advance(&mut continuous, &mut continuous_dt);
        }
        let exported_checkpoint = continuous
            .export_llg_checkpoint()
            .expect("export LLG checkpoint");
        assert_eq!(exported_checkpoint.info.accepted_step_index, 4);
        assert!(exported_checkpoint.info.current_time.is_finite());
        assert!(exported_checkpoint.info.current_dt.is_finite() && exported_checkpoint.info.current_dt > 0.0);
        let checkpoint_next_dt = continuous_dt;
        let metadata = NativeLlgCheckpointRecoveryV1::from_checkpoint(
            &exported_checkpoint,
            checkpoint_next_dt,
            1.0e-12,
        );
        let metadata_json = serde_json::to_vec(&metadata).expect("serialize checkpoint metadata");
        let metadata: NativeLlgCheckpointRecoveryV1 =
            serde_json::from_slice(&metadata_json).expect("restore checkpoint metadata");
        let (checkpoint, restored_next_dt, restored_horizon) = metadata
            .into_checkpoint(exported_checkpoint.payload.clone())
            .expect("reconstruct portable native checkpoint");
        assert_eq!(restored_horizon.to_bits(), 1.0e-12_f64.to_bits());
        let mut expected_stats = None;
        for _ in 0..3 {
            expected_stats = Some(advance(&mut continuous, &mut continuous_dt));
        }
        let expected_stats = expected_stats.expect("continuous suffix stats");
        let expected = continuous
            .copy_m(plan.initial_magnetization.len())
            .expect("continuous magnetization");

        let mut restored = NativeFdmBackend::create(&plan).expect("restored backend");
        configure_identity(&mut restored);
        restored
            .restore_llg_checkpoint(&checkpoint)
            .expect("restore LLG checkpoint");
        // The metadata path persists the runner's next-dt value, which is not
        // interchangeable with native current_dt for an adaptive integrator.
        let mut restored_dt = restored_next_dt;
        let mut actual_stats = None;
        for _ in 0..3 {
            actual_stats = Some(advance(&mut restored, &mut restored_dt));
        }
        let actual_stats = actual_stats.expect("restored suffix stats");
        assert_eq!(
            restored
                .copy_m(plan.initial_magnetization.len())
                .expect("restored magnetization"),
            expected
        );
        assert_eq!(actual_stats.step, expected_stats.step);
        assert_eq!(actual_stats.time.to_bits(), expected_stats.time.to_bits());
        assert_eq!(actual_stats.dt.to_bits(), expected_stats.dt.to_bits());
        assert_eq!(
            actual_stats.dt_suggested.map(f64::to_bits),
            expected_stats.dt_suggested.map(f64::to_bits)
        );

        if check_corruption {
            let mut corrupt = checkpoint.clone();
            corrupt.payload[0] ^= 1;
            let mut corrupt_target = NativeFdmBackend::create(&plan).expect("corrupt target");
            configure_identity(&mut corrupt_target);
            let error = corrupt_target
                .restore_llg_checkpoint(&corrupt)
                .expect_err("corrupt checkpoint must fail closed");
            assert!(error.message.contains("SHA-256 mismatch"));
        }
    }

    struct StageFaultPoll {
        polls: u32,
        fail_at: u32,
    }

    unsafe extern "C" fn fail_at_stage_poll(user_data: *mut c_void) -> i32 {
        let state = unsafe { &mut *user_data.cast::<StageFaultPoll>() };
        state.polls += 1;
        i32::from(state.polls == state.fail_at)
    }

    fn step_stats_bytes(stats: &ffi::fullmag_fdm_step_stats) -> Vec<u8> {
        unsafe {
            std::slice::from_raw_parts(
                std::ptr::from_ref(stats).cast::<u8>(),
                std::mem::size_of_val(stats),
            )
            .to_vec()
        }
    }

    #[test]
    fn public_cuda_step_rolls_back_after_every_integrator_and_final_stats_poll() {
        for precision in [ExecutionPrecision::Single, ExecutionPrecision::Double] {
            for (integrator, warmup_steps) in [
                (IntegratorChoice::Heun, 0),
                (IntegratorChoice::Rk4, 0),
                (IntegratorChoice::Abm3, 0),
                // Exercise both the predictor and corrector with a full history.
                (IntegratorChoice::Abm3, 3),
                (IntegratorChoice::Rk23, 0),
                (IntegratorChoice::Rk45, 0),
            ] {
                let mut plan = make_masked_test_plan(false, precision);
                plan.enable_exchange = false;
                plan.external_field = Some([1.5e3, -2.0e3, 7.5e2]);
                plan.integrator = Some(integrator);
                plan.fixed_timestep = Some(if warmup_steps == 0 { 1.0e-15 } else { 1.0e-12 });
                let dt = plan.fixed_timestep.expect("fault-matrix timestep");

                let mut baseline = NativeFdmBackend::create(&plan).expect("baseline backend");
                for _ in 0..warmup_steps {
                    baseline.step(dt).expect("baseline ABM3 startup");
                }
                baseline.step(dt).expect("baseline accepted step");
                let expected = baseline
                    .copy_m(plan.initial_magnetization.len())
                    .expect("baseline magnetization");

                let mut interrupted_polls = 0u32;
                let mut completed_without_injection = false;
                for fail_at in 1..=32u32 {
                    let mut backend =
                        NativeFdmBackend::create(&plan).expect("fault-injected backend");
                    for _ in 0..warmup_steps {
                        backend.step(dt).expect("fault matrix ABM3 startup");
                    }
                    let initial = backend
                        .copy_m(plan.initial_magnetization.len())
                        .expect("initial magnetization");
                    let mut poll = StageFaultPoll { polls: 0, fail_at };
                    let rc = unsafe {
                        ffi::fullmag_fdm_backend_set_interrupt_poll(
                            backend.handle,
                            Some(fail_at_stage_poll),
                            std::ptr::from_mut(&mut poll).cast::<c_void>(),
                        )
                    };
                    assert_eq!(rc, ffi::FULLMAG_FDM_OK);

                    let mut stats: ffi::fullmag_fdm_step_stats = unsafe {
                        let mut value = std::mem::MaybeUninit::uninit();
                        std::ptr::write_bytes(value.as_mut_ptr(), 0x5a, 1);
                        value.assume_init()
                    };
                    let stats_before = step_stats_bytes(&stats);
                    let rc =
                        unsafe { ffi::fullmag_fdm_backend_step(backend.handle, dt, &mut stats) };
                    if rc == ffi::FULLMAG_FDM_OK {
                        assert_eq!(fail_at, interrupted_polls + 1);
                        completed_without_injection = true;
                        break;
                    }
                    assert_eq!(rc, ffi::FULLMAG_FDM_ERR_INTERRUPTED);
                    interrupted_polls += 1;
                    assert_eq!(step_stats_bytes(&stats), stats_before);
                    assert_eq!(
                        backend
                            .copy_m(plan.initial_magnetization.len())
                            .expect("rolled-back magnetization"),
                        initial
                    );

                    let rc = unsafe {
                        ffi::fullmag_fdm_backend_set_interrupt_poll(
                            backend.handle,
                            None,
                            std::ptr::null_mut(),
                        )
                    };
                    assert_eq!(rc, ffi::FULLMAG_FDM_OK);
                    backend.step(dt).expect("retry after injected fault");
                    assert_eq!(
                        backend
                            .copy_m(plan.initial_magnetization.len())
                            .expect("retried magnetization"),
                        expected
                    );
                }
                assert!(
                    interrupted_polls >= 2,
                    "{integrator:?}/{precision:?} must expose integrator and final-stats polls"
                );
                if warmup_steps > 0 {
                    assert!(interrupted_polls >= 4, "ABM3 must poll after both updates and RHS stages");
                }
                assert!(
                    completed_without_injection,
                    "fault poll matrix must terminate"
                );
            }
        }
    }

    fn make_masked_test_plan(enable_demag: bool, precision: ExecutionPrecision) -> FdmPlanIR {
        FdmPlanIR {
            origin_m: [0.0, 0.0, 0.0],
            grid: GridDimensions { cells: [3, 3, 1] },
            cell_size: [5e-9, 5e-9, 10e-9],
            grid_certificate: None,
            region_mask: vec![0; 9],
            active_mask: Some(vec![true, true, true, true, false, true, true, true, false]),
            initial_magnetization: vec![
                [1.0, 0.0, 0.0],
                [0.9950041652780258, 0.09983341664682815, 0.0],
                [0.9800665778412416, 0.19866933079506122, 0.0],
                [0.8, 0.0, 0.6],
                [0.6, 0.8, 0.0],
                [0.48, 0.64, 0.6],
                [0.8, -0.6, 0.0],
                [0.28, 0.96, 0.0],
                [0.36, 0.48, 0.8],
            ],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision,
            precision_policy: fullmag_ir::FdmPrecisionPolicyIR::resolve(precision),
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(2.5e-13),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            enable_exchange: true,
            enable_demag,
            external_field: Some([1.5e3, -2.0e3, 7.5e2]),
            field_drives: Vec::new(),
            regional_field_drive_bases: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            periodicity: None,
            resolved_periodic_images: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            boundary_geometry: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            thermal_seed_config: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            mel_b1: None,
            mel_b2: None,
            mel_uniform_strain: None,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            ..Default::default()
        }
    }

    fn make_thin_film_demag_plan() -> FdmPlanIR {
        let nx = 8usize;
        let ny = 6usize;
        let nz = 1usize;
        let mut initial_magnetization = Vec::with_capacity(nx * ny * nz);
        for y in 0..ny {
            for x in 0..nx {
                let theta = 0.11 * x as f64;
                let phi = 0.07 * y as f64;
                let mx = theta.cos() * phi.cos();
                let my = theta.sin() * phi.cos();
                let mz = 0.2 * phi.sin();
                let norm = (mx * mx + my * my + mz * mz).sqrt();
                initial_magnetization.push([mx / norm, my / norm, mz / norm]);
            }
        }

        FdmPlanIR {
            origin_m: [0.0, 0.0, 0.0],
            grid: GridDimensions {
                cells: [nx as u32, ny as u32, nz as u32],
            },
            cell_size: [4e-9, 4e-9, 10e-9],
            grid_certificate: None,
            region_mask: vec![0; nx * ny * nz],
            active_mask: None,
            initial_magnetization,
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Heun),
            fixed_timestep: Some(2.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: None,
            enable_exchange: true,
            enable_demag: true,
            external_field: Some([2.0e3, -1.0e3, 5.0e2]),
            field_drives: Vec::new(),
            regional_field_drive_bases: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            periodicity: None,
            resolved_periodic_images: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            boundary_geometry: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            thermal_seed_config: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            mel_b1: None,
            mel_b2: None,
            mel_uniform_strain: None,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            ..Default::default()
        }
    }

    fn make_relaxation_precession_test_plan() -> FdmPlanIR {
        FdmPlanIR {
            origin_m: [0.0, 0.0, 0.0],
            grid: GridDimensions { cells: [1, 1, 1] },
            cell_size: [5e-9, 5e-9, 5e-9],
            grid_certificate: None,
            region_mask: vec![0],
            active_mask: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]],
            material: FdmMaterialIR {
                name: "Py".to_string(),
                saturation_magnetisation: 800e3,
                exchange_stiffness: 13e-12,
                damping: 0.1,
                ..Default::default()
            },
            gyromagnetic_ratio: 2.211e5,
            precision: ExecutionPrecision::Double,
            exchange_bc: ExchangeBoundaryCondition::Neumann,
            integrator: Some(IntegratorChoice::Rk23),
            fixed_timestep: Some(1e-15),
            adaptive_timestep: None,
            field_refresh: None,
            relaxation: Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::LlgOverdamped,
                stop: fullmag_ir::RelaxStopIR {
                    torque_tolerance_apm: Some(1e-6),
                    energy_tolerance_j: None,
                    max_steps: Some(10),
                    max_relaxation_time_s: None,
                },
            }),
            enable_exchange: false,
            enable_demag: false,
            external_field: Some([0.0, 0.0, 8.0e5]),
            field_drives: Vec::new(),
            regional_field_drive_bases: Vec::new(),
            mask_field_term_bases: Vec::new(),
            time_stage: Default::default(),
            inter_region_exchange: vec![],
            region_owner: Vec::new(),
            periodicity: None,
            resolved_periodic_images: None,
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            boundary_geometry: None,
            current_density: None,
            stt_degree: None,
            stt_beta: None,
            stt_spin_polarization: None,
            stt_lambda: None,
            stt_epsilon_prime: None,
            stt_thickness: None,
            stt_fixed_layer_position: None,
            sot_current_density: None,
            sot_xi_dl: None,
            sot_xi_fl: None,
            sot_sigma: None,
            sot_thickness: None,
            has_oersted_cylinder: false,
            oersted_current: None,
            oersted_radius: None,
            oersted_center: None,
            oersted_axis: None,
            static_external_field_xyz: None,
            oersted_field_xyz: None,
            oersted_time_dep_kind: 0,
            oersted_time_dep_freq: 0.0,
            oersted_time_dep_phase: 0.0,
            oersted_time_dep_offset: 0.0,
            oersted_time_dep_t_on: 0.0,
            oersted_time_dep_t_off: 0.0,
            oersted_realization: None,
            temperature: None,
            thermal_seed_config: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            mel_b1: None,
            mel_b2: None,
            mel_uniform_strain: None,
            antenna_zeeman_masks: Vec::new(),
            solved_antenna_drive_bases: Vec::new(),
            ..Default::default()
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

    fn assert_flat_field_close(
        label: &str,
        actual: &[f64],
        expected: &[f64],
        rel_tol: f64,
        abs_tol: f64,
    ) {
        assert_eq!(actual.len(), expected.len(), "{} length mismatch", label);
        for (index, (actual, expected)) in actual.iter().zip(expected.iter()).enumerate() {
            assert_scalar_close(
                &format!("{}[{}]", label, index),
                *actual,
                *expected,
                rel_tol,
                abs_tol,
            );
        }
    }

    fn max_vector_component_diff(actual: &[[f64; 3]], expected: &[[f64; 3]]) -> f64 {
        actual
            .iter()
            .zip(expected.iter())
            .flat_map(|(a, e)| (0..3).map(move |component| (a[component] - e[component]).abs()))
            .fold(0.0, f64::max)
    }

    fn max_vector_component_diff_f32(actual: &[[f32; 3]], expected: &[[f64; 3]]) -> f64 {
        actual
            .iter()
            .zip(expected.iter())
            .flat_map(|(a, e)| {
                (0..3).map(move |component| (f64::from(a[component]) - e[component]).abs())
            })
            .fold(0.0, f64::max)
    }

    fn vector_field_sha256(values: &[[f64; 3]]) -> String {
        let mut hasher = Sha256::new();
        for value in values {
            for component in value {
                hasher.update(component.to_bits().to_le_bytes());
            }
        }
        format!("{:x}", hasher.finalize())
    }

    fn frozen_spins_parity_plan_binding_sha256(plan: &FdmPlanIR, active_mask: &[bool]) -> String {
        const DOMAIN: &[u8] = b"fullmag:frozen-spins:fdm-cpu-gpu-plan-binding:v1\0";
        let resolved = plan.frozen_spins.as_ref().expect("resolved Frozen Spins");
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN);
        hasher.update((resolved.constraint_ids.len() as u64).to_le_bytes());
        for constraint_id in &resolved.constraint_ids {
            hasher.update((constraint_id.len() as u64).to_le_bytes());
            hasher.update(constraint_id.as_bytes());
        }
        hasher.update((resolved.grid_or_mesh_fingerprint.len() as u64).to_le_bytes());
        hasher.update(resolved.grid_or_mesh_fingerprint.as_bytes());
        hasher.update((resolved.mask_sha256.len() as u64).to_le_bytes());
        hasher.update(resolved.mask_sha256.as_bytes());
        let reference_sha256 = &resolved.certificate.resolved_reference_sha256;
        hasher.update((reference_sha256.len() as u64).to_le_bytes());
        hasher.update(reference_sha256.as_bytes());
        hasher.update(
            resolved
                .source_state_revision
                .expect("canonical parity source state revision")
                .to_le_bytes(),
        );
        hasher.update((active_mask.len() as u64).to_le_bytes());
        hasher.update(
            active_mask
                .iter()
                .map(|value| u8::from(*value))
                .collect::<Vec<_>>(),
        );
        hasher.update((resolved.frozen_mask.len() as u64).to_le_bytes());
        hasher.update(
            resolved
                .frozen_mask
                .iter()
                .map(|value| u8::from(*value))
                .collect::<Vec<_>>(),
        );
        format!("{:x}", hasher.finalize())
    }

    fn required_frozen_spins_evidence_env(name: &str) -> String {
        std::env::var(name).unwrap_or_else(|_| panic!("{name} must bind the parity evidence run"))
    }

    fn write_json_atomic(path: &std::path::Path, payload: &serde_json::Value) {
        use std::io::Write as _;

        let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
        let file_name = path
            .file_name()
            .and_then(|value| value.to_str())
            .expect("parity evidence path must have a UTF-8 file name");
        let temporary = parent.join(format!(".{file_name}.{}.write.tmp", std::process::id()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .expect("create unique parity evidence temporary file");
        let mut bytes = serde_json::to_vec_pretty(payload).expect("serialize parity evidence");
        bytes.push(b'\n');
        file.write_all(&bytes).expect("write parity evidence bytes");
        file.sync_all().expect("fsync parity evidence bytes");
        drop(file);
        std::fs::rename(&temporary, path).expect("atomically publish CPU/GPU parity evidence");
        std::fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .expect("fsync parity evidence directory");
    }

    fn masked_oersted_field(plan: &FdmPlanIR) -> Vec<[f64; 3]> {
        let raw = plan
            .oersted_field_xyz
            .clone()
            .expect("test plan should carry oersted field");
        let active_mask = plan
            .active_mask
            .as_ref()
            .expect("test plan should carry active mask");
        raw.into_iter()
            .zip(active_mask.iter())
            .map(|(value, is_active)| if *is_active { value } else { [0.0, 0.0, 0.0] })
            .collect()
    }

    fn generalized_oersted_preview_request() -> LivePreviewRequest {
        LivePreviewRequest {
            revision: 7,
            quantity: "H_OE".to_string(),
            component: "3D".to_string(),
            layer: 0,
            all_layers: false,
            every_n: 1,
            x_chosen_size: 3,
            y_chosen_size: 3,
            auto_scale_enabled: false,
            max_points: 9,
        }
    }

    fn anisotropy_preview_request() -> LivePreviewRequest {
        LivePreviewRequest {
            quantity: "H_ani".to_string(),
            ..generalized_oersted_preview_request()
        }
    }

    fn decode_snapshot_payload(info: NativeFieldSnapshotInfo, payload: &[u8]) -> Vec<[f64; 3]> {
        assert_eq!(info.component_count, 3, "expected vector snapshot payload");
        let scalars = match info.scalar_type {
            NativeFieldSnapshotScalarType::F32 => payload
                .chunks_exact(std::mem::size_of::<f32>())
                .map(|chunk| f64::from(f32::from_ne_bytes(chunk.try_into().unwrap())))
                .collect::<Vec<_>>(),
            NativeFieldSnapshotScalarType::F64 => payload
                .chunks_exact(std::mem::size_of::<f64>())
                .map(|chunk| f64::from_ne_bytes(chunk.try_into().unwrap()))
                .collect::<Vec<_>>(),
        };
        assert_eq!(
            scalars.len(),
            info.cell_count * info.component_count,
            "decoded snapshot scalar count should match descriptor"
        );
        let mut vectors = vec![[0.0, 0.0, 0.0]; info.cell_count];
        for cell in 0..info.cell_count {
            vectors[cell][0] = scalars[cell];
            vectors[cell][1] = scalars[info.cell_count + cell];
            vectors[cell][2] = scalars[(2 * info.cell_count) + cell];
        }
        vectors
    }

    fn cpu_reference_problem(plan: &FdmPlanIR) -> ExchangeLlgProblem {
        let grid = fullmag_engine::GridShape::new(
            plan.grid.cells[0] as usize,
            plan.grid.cells[1] as usize,
            plan.grid.cells[2] as usize,
        )
        .expect("grid");
        let cell_size =
            CellSize::new(plan.cell_size[0], plan.cell_size[1], plan.cell_size[2]).expect("cell");
        let material = MaterialParameters::new(
            plan.material.saturation_magnetisation,
            plan.material.exchange_stiffness,
            plan.material.damping,
        )
        .expect("material");
        let integrator = match plan.integrator.unwrap_or(IntegratorChoice::Heun) {
            fullmag_ir::IntegratorChoice::Heun => TimeIntegrator::Heun,
            fullmag_ir::IntegratorChoice::Rk4 => TimeIntegrator::RK4,
            fullmag_ir::IntegratorChoice::Rk23 => TimeIntegrator::RK23,
            fullmag_ir::IntegratorChoice::Rk45 => TimeIntegrator::RK45,
            fullmag_ir::IntegratorChoice::Abm3 => TimeIntegrator::ABM3,
        };
        let dynamics = LlgConfig::new(plan.gyromagnetic_ratio, integrator)
            .expect("dynamics")
            .with_precession_enabled(!llg_overdamped_uses_pure_damping(plan.relaxation.as_ref()));
        let mut problem = ExchangeLlgProblem::with_terms_and_mask(
            grid,
            cell_size,
            material,
            dynamics,
            EffectiveFieldTerms {
                exchange: plan.enable_exchange,
                demag: plan.enable_demag,
                external_field: plan.external_field,
                per_node_field: plan.oersted_field_xyz.clone(),
                magnetoelastic: None,
                uniaxial_anisotropy: (plan.material.uniaxial_anisotropy_ku1.is_some()
                    || plan.material.uniaxial_anisotropy_ku2.is_some())
                .then(|| {
                    UniaxialAnisotropyConfig {
                        ku1: plan.material.uniaxial_anisotropy_ku1.unwrap_or(0.0),
                        ku2: plan.material.uniaxial_anisotropy_ku2.unwrap_or(0.0),
                        axis: plan.material.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0]),
                    }
                }),
                cubic_anisotropy: plan
                    .material
                    .cubic_anisotropy_kc1
                    .or(plan.material.cubic_anisotropy_kc2)
                    .or(plan.material.cubic_anisotropy_kc3)
                    .map(|_| CubicAnisotropyConfig {
                        kc1: plan.material.cubic_anisotropy_kc1.unwrap_or(0.0),
                        kc2: plan.material.cubic_anisotropy_kc2.unwrap_or(0.0),
                        kc3: plan.material.cubic_anisotropy_kc3.unwrap_or(0.0),
                        axis1: plan
                            .material
                            .cubic_anisotropy_axis1
                            .unwrap_or([1.0, 0.0, 0.0]),
                        axis2: plan
                            .material
                            .cubic_anisotropy_axis2
                            .unwrap_or([0.0, 1.0, 0.0]),
                    }),
                interfacial_dmi: plan.interfacial_dmi,
                rotated_interfacial_dmi: plan.rotated_interfacial_dmi,
                bulk_dmi: plan.bulk_dmi,
                zhang_li_stt: None,
                slonczewski_stt: None,
                sot: None,
                oersted_cylinder: None,
            },
            plan.active_mask.clone(),
        )
        .expect("problem");
        if let Some(periodicity) = plan.periodicity.as_ref() {
            let map_axis = |axis: &fullmag_ir::AxisBoundary| match axis {
                fullmag_ir::AxisBoundary::Periodic => fullmag_engine::AxisBoundary::Periodic,
                fullmag_ir::AxisBoundary::Open => fullmag_engine::AxisBoundary::Open,
            };
            problem.boundary_policy = fullmag_engine::FdmBoundaryPolicy {
                x: map_axis(&periodicity.axes[0]),
                y: map_axis(&periodicity.axes[1]),
                z: map_axis(&periodicity.axes[2]),
            };
            if let Some(image_counts) = periodicity.image_counts {
                problem.demag_image_counts = image_counts;
            }
        }
        problem.set_demag_boundary(
            crate::fdm::resolve_fdm_demag_boundary(plan).expect("resolved demag boundary"),
        );
        problem.set_resolved_periodic_workspace(plan.resolved_periodic_images.as_ref().map(
            |resolved| fullmag_engine::ResolvedFdmPeriodicWorkspace {
                image_counts: resolved.resolved_image_counts,
                padded_counts: resolved.padded_counts,
                image_terms: resolved.image_terms,
                estimated_bytes: resolved.estimated_bytes,
            },
        ));
        problem
    }

    fn cpu_reference_single_step(
        plan: &FdmPlanIR,
    ) -> (
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        Vec<[f64; 3]>,
        fullmag_engine::StepReport,
    ) {
        let problem = cpu_reference_problem(plan);

        let mut state = problem
            .new_state(plan.initial_magnetization.clone())
            .expect("state");
        let mut workspace = problem.create_workspace();
        let report = problem
            .step_with_workspace(
                &mut state,
                plan.fixed_timestep.expect("fixed dt"),
                &mut workspace,
            )
            .expect("cpu step");
        let observables = problem.observe(&state).expect("observe");
        let anisotropy_field = problem.anisotropy_field(state.magnetization());
        (
            state.magnetization().to_vec(),
            observables.exchange_field,
            observables.demag_field,
            observables.external_field,
            anisotropy_field,
            observables.effective_field,
            report,
        )
    }

    fn cpu_reference_energy_densities_after_single_step(plan: &FdmPlanIR) -> [Vec<f64>; 6] {
        let problem = cpu_reference_problem(plan);
        let mut state = problem
            .new_state(plan.initial_magnetization.clone())
            .expect("state");
        let mut workspace = problem.create_workspace();
        problem
            .step_with_workspace(
                &mut state,
                plan.fixed_timestep.expect("fixed dt"),
                &mut workspace,
            )
            .expect("cpu step");
        [
            problem
                .exchange_energy_density(&state)
                .expect("CPU exchange density"),
            problem
                .demag_energy_density(&state)
                .expect("CPU demag density"),
            problem
                .external_energy_density(&state)
                .expect("CPU external density"),
            problem
                .anisotropy_energy_density(&state)
                .expect("CPU anisotropy density"),
            problem.dmi_energy_density(&state).expect("CPU DMI density"),
            problem
                .total_energy_density(&state)
                .expect("CPU total density"),
        ]
    }

    #[test]
    fn native_fdm_masked_exchange_only_matches_cpu_reference_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM masked parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        let active_mask = plan.active_mask.clone().expect("active mask");
        let cell_count = plan.initial_magnetization.len();
        let (
            expected_m,
            expected_h_ex,
            _expected_h_demag,
            expected_h_ext,
            _expected_h_ani,
            expected_h_eff,
            expected_report,
        ) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(cell_count).expect("copy H_ex");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        assert_vector_field_close("m", &actual_m, &expected_m, 5e-6, 1e-8);
        assert_vector_field_close("H_ex", &actual_h_ex, &expected_h_ex, 5e-5, 1e-2);
        assert_vector_field_close("H_ext", &actual_h_ext, &expected_h_ext, 1e-12, 1e-12);
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_h_eff, 5e-5, 1e-2);

        for (index, is_active) in active_mask.iter().enumerate() {
            if !is_active {
                assert_eq!(
                    actual_m[index],
                    [0.0, 0.0, 0.0],
                    "inactive m leak at {index}"
                );
                assert_eq!(
                    actual_h_ex[index],
                    [0.0, 0.0, 0.0],
                    "inactive H_ex leak at {index}"
                );
                assert_eq!(
                    actual_h_ext[index],
                    [0.0, 0.0, 0.0],
                    "inactive H_ext leak at {index}"
                );
                assert_eq!(
                    actual_h_eff[index],
                    [0.0, 0.0, 0.0],
                    "inactive H_eff leak at {index}"
                );
            }
        }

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
            5e-6,
            1e-18,
        );
        assert_scalar_close(
            "external_energy_joules",
            stats.e_ext,
            expected_report.external_energy_joules,
            1e-6,
            1e-18,
        );
        assert_scalar_close(
            "total_energy_joules",
            stats.e_total,
            expected_report.total_energy_joules,
            5e-6,
            1e-18,
        );
        assert_scalar_close(
            "max_effective_field_amplitude",
            stats.max_h_eff,
            expected_report.max_effective_field_amplitude,
            5e-5,
            1e-4,
        );
        assert_scalar_close(
            "max_rhs_amplitude",
            stats.max_dm_dt,
            expected_report.max_rhs_amplitude,
            5e-5,
            1e-4,
        );
    }

    #[test]
    fn native_fdm_frozen_spins_cpu_gpu_parity_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM Frozen Spins CPU/GPU parity: CUDA backend is not available"
            );
            return;
        }

        const REL_TOL: f64 = 5.0e-6;
        const ABS_TOL: f64 = 1.0e-8;
        const STEP_COUNT: u64 = 4;
        let plan = canonical_frozen_spins_cpu_gpu_parity_plan();
        validate_native_frozen_spins_plan(&plan)
            .expect("canonical Frozen Spins carrier must pass the native boundary");
        let resolved = plan.frozen_spins.as_ref().expect("resolved Frozen Spins");
        let frozen_mask = &resolved.frozen_mask;
        let active_mask = plan.active_mask.as_deref().expect("active mask");
        let plan_binding_sha256 = frozen_spins_parity_plan_binding_sha256(&plan, active_mask);
        let dt = plan.fixed_timestep.expect("fixed timestep");
        let until_seconds = dt * STEP_COUNT as f64;
        let cpu = crate::fdm::cpu::reference::execute_reference_fdm(
            &plan,
            until_seconds,
            &[],
            None,
            None,
        )
        .expect("CPU Frozen Spins parity execution");
        let cpu_accepted_steps = cpu
            .provenance
            .fdm_cpu_step_transaction_telemetry
            .as_ref()
            .expect("CPU accepted-step telemetry")
            .accepted_step_count;
        let cpu_step_stats = cpu
            .result
            .steps
            .last()
            .cloned()
            .expect("CPU final observed step stats");
        assert_eq!(cpu_accepted_steps, STEP_COUNT);
        assert_eq!(cpu_step_stats.step, STEP_COUNT);
        // The CPU transaction computes the accepted step through the adaptive
        // time-policy path, so the decimal product can differ from the
        // literal fixture by one binary64 rounding ulp.  Keep this tolerance
        // limited to the time scalar; state and Frozen Spins parity below
        // retain the strict component tolerances.
        assert_scalar_close("cpu final dt", cpu_step_stats.dt, dt, 1.0e-12, 1.0e-30);
        assert_scalar_close(
            "cpu final time",
            cpu_step_stats.time,
            until_seconds,
            1.0e-12,
            1.0e-30,
        );
        let cpu_m = cpu.result.final_magnetization;

        let mut gpu = NativeFdmBackend::create(&plan).expect("native CUDA Frozen Spins create");
        let mut gpu_step_stats = None;
        for expected_step in 1..=STEP_COUNT {
            let observed = gpu.step(dt).expect("native CUDA Frozen Spins parity step");
            assert_eq!(observed.step, expected_step);
            assert_scalar_close("gpu observed dt", observed.dt, dt, 1.0e-12, 1.0e-30);
            assert_scalar_close(
                "gpu observed time",
                observed.time,
                dt * expected_step as f64,
                1.0e-12,
                1.0e-30,
            );
            gpu_step_stats = Some(observed);
        }
        let gpu_step_stats = gpu_step_stats.expect("GPU final observed step stats");
        assert_eq!(gpu_step_stats.step, cpu_accepted_steps);
        assert_scalar_close(
            "CPU/GPU final time",
            gpu_step_stats.time,
            cpu_step_stats.time,
            1.0e-12,
            1.0e-30,
        );
        let gpu_device = gpu.device_info().expect("native CUDA device identity");
        let gpu_device_ordinal = residency::query_execution_device_ordinal(&gpu)
            .expect("native CUDA execution device ordinal");
        let gpu_m = gpu
            .copy_m(plan.initial_magnetization.len())
            .expect("copy CUDA parity magnetization");

        assert_vector_field_close("frozen_spins.cpu_gpu.m", &gpu_m, &cpu_m, REL_TOL, ABS_TOL);

        let mut max_abs_component_diff = 0.0_f64;
        let mut max_normalized_error = 0.0_f64;
        for (gpu_value, cpu_value) in gpu_m.iter().zip(cpu_m.iter()) {
            for component in 0..3 {
                let difference = (gpu_value[component] - cpu_value[component]).abs();
                let scale = gpu_value[component]
                    .abs()
                    .max(cpu_value[component].abs())
                    .max(1.0);
                let allowed = ABS_TOL.max(REL_TOL * scale);
                max_abs_component_diff = max_abs_component_diff.max(difference);
                max_normalized_error = max_normalized_error.max(difference / allowed);
            }
        }
        assert!(max_normalized_error <= 1.0);

        let mut cpu_frozen_bitwise = true;
        let mut gpu_frozen_bitwise = true;
        let mut max_cpu_free_displacement = 0.0_f64;
        let mut max_gpu_free_displacement = 0.0_f64;
        for index in 0..plan.initial_magnetization.len() {
            if frozen_mask[index] {
                cpu_frozen_bitwise &= cpu_m[index].map(f64::to_bits)
                    == plan.initial_magnetization[index].map(f64::to_bits);
                gpu_frozen_bitwise &= gpu_m[index].map(f64::to_bits)
                    == plan.initial_magnetization[index].map(f64::to_bits);
            } else if active_mask[index] {
                let displacement = |value: [f64; 3]| {
                    ((value[0] - plan.initial_magnetization[index][0]).powi(2)
                        + (value[1] - plan.initial_magnetization[index][1]).powi(2)
                        + (value[2] - plan.initial_magnetization[index][2]).powi(2))
                    .sqrt()
                };
                max_cpu_free_displacement =
                    max_cpu_free_displacement.max(displacement(cpu_m[index]));
                max_gpu_free_displacement =
                    max_gpu_free_displacement.max(displacement(gpu_m[index]));
            }
        }
        assert!(
            cpu_frozen_bitwise,
            "CPU frozen references must be bitwise exact"
        );
        assert!(
            gpu_frozen_bitwise,
            "GPU frozen references must be bitwise exact"
        );
        assert!(max_cpu_free_displacement > 0.0, "CPU free spins must move");
        assert!(max_gpu_free_displacement > 0.0, "GPU free spins must move");

        if let Some(path) = std::env::var_os("FULLMAG_FDM_FROZEN_SPINS_CPU_GPU_PARITY_PATH") {
            let run_id = required_frozen_spins_evidence_env("FULLMAG_FROZEN_SPINS_RUN_ID");
            let source_snapshot_sha256 =
                required_frozen_spins_evidence_env("FULLMAG_FROZEN_SPINS_SOURCE_SNAPSHOT_SHA256");
            let native_build_sha256 =
                required_frozen_spins_evidence_env("FULLMAG_FROZEN_SPINS_NATIVE_BUILD_SHA256");
            let requested_gpu_ordinal = required_frozen_spins_evidence_env("FULLMAG_FDM_GPU_INDEX")
                .parse::<i32>()
                .expect("FULLMAG_FDM_GPU_INDEX must be an i32");
            assert_eq!(
                gpu_device_ordinal, requested_gpu_ordinal,
                "parity evidence must bind the actually executing CUDA ordinal"
            );
            // `SelectionCertificateIR::warnings` is intentionally omitted by
            // serde when empty for the general IR/API contract.  The managed
            // qualification receipt is stricter: it must state explicitly
            // that canonical selection produced no warnings, so materialize
            // the empty array in this evidence-only projection.
            let mut resolved_evidence =
                serde_json::to_value(resolved).expect("serialize resolved Frozen Spins plan");
            resolved_evidence["certificate"]["warnings"] =
                serde_json::json!(resolved.certificate.warnings);
            let evidence = serde_json::json!({
                "schema_version": "fullmag.frozen_spins.fdm_cpu_gpu_parity.evidence.v1",
                "status": "PASS",
                "run_binding": {
                    "run_id": run_id,
                    "source_snapshot_sha256": source_snapshot_sha256,
                    "native_build_sha256": native_build_sha256,
                    "requested_gpu_ordinal": requested_gpu_ordinal,
                    "plan_binding_sha256": plan_binding_sha256,
                },
                "backend_pair": ["fdm_cpu_reference", "fdm_cuda"],
                "precision": "fp64",
                "integrator": "heun",
                "scientific_scope": "fdm_single_grid_fp64_heun_exchange_external_field_four_fixed_steps_no_demag",
                "known_limitations": ["no_demag", "single_integrator", "single_precision"],
                "steps": gpu_step_stats.step,
                "cell_count": plan.initial_magnetization.len(),
                "active_cell_count": resolved.active_dof_count,
                "frozen_cell_count": resolved.frozen_dof_count,
                "free_cell_count": resolved.free_dof_count,
                "mask_sha256": resolved.mask_sha256,
                "plan_binding_sha256": plan_binding_sha256,
                "active_mask": active_mask,
                "resolved_plan": resolved_evidence,
                "initial_magnetization_sha256": vector_field_sha256(&plan.initial_magnetization),
                "workload": {
                    "grid_cells": plan.grid.cells,
                    "cell_size_m": plan.cell_size,
                    "fixed_timestep_seconds": dt,
                    "physics_terms": ["exchange", "external_field"],
                    "demag_enabled": plan.enable_demag,
                },
                "gpu_device": {
                    "ordinal": gpu_device_ordinal,
                    "name": gpu_device.name,
                    "driver_version": gpu_device.driver_version.to_string(),
                    "runtime_version": gpu_device.runtime_version.to_string(),
                    "compute_capability": gpu_device.compute_capability,
                },
                "observed_step_stats": {
                    "cpu": {
                        "accepted_step_count": cpu_accepted_steps,
                        "step": cpu_step_stats.step,
                        "time_seconds": cpu_step_stats.time,
                        "dt_seconds": cpu_step_stats.dt,
                    },
                    "gpu": {
                        "step": gpu_step_stats.step,
                        "time_seconds": gpu_step_stats.time,
                        "dt_seconds": gpu_step_stats.dt,
                    },
                },
                "relative_tolerance": REL_TOL,
                "absolute_tolerance": ABS_TOL,
                "max_abs_component_diff": max_abs_component_diff,
                "max_normalized_error": max_normalized_error,
                "cpu_frozen_reference_bitwise": cpu_frozen_bitwise,
                "gpu_frozen_reference_bitwise": gpu_frozen_bitwise,
                "max_cpu_free_displacement": max_cpu_free_displacement,
                "max_gpu_free_displacement": max_gpu_free_displacement,
                "cpu_final_state_sha256": vector_field_sha256(&cpu_m),
                "gpu_final_state_sha256": vector_field_sha256(&gpu_m),
                "initial_magnetization": &plan.initial_magnetization,
                "cpu_final_magnetization": &cpu_m,
                "gpu_final_magnetization": &gpu_m,
            });
            write_json_atomic(std::path::Path::new(&path), &evidence);
            println!(
                "FROZEN_SPINS_CPU_GPU_PARITY_EVIDENCE={}",
                std::path::Path::new(&path).display()
            );
        }
    }

    #[test]
    fn native_fdm_anisotropy_copy_preview_and_snapshot_match_cpu_reference_when_cuda_is_available()
    {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM anisotropy observable test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.material.uniaxial_anisotropy_ku1 = Some(8.0e4);
        plan.material.uniaxial_anisotropy_ku2 = Some(1.0e4);
        plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        let cell_count = plan.initial_magnetization.len();
        let (_, _, _, _, expected_h_ani, _, _) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");

        let actual_h_ani = backend.copy_h_ani(cell_count).expect("copy H_ani");
        assert_vector_field_close("H_ani", &actual_h_ani, &expected_h_ani, 5e-5, 1e-2);

        let request = anisotropy_preview_request();
        let expected_preview = build_grid_preview_field(
            &request,
            &expected_h_ani,
            plan.grid.cells,
            plan.active_mask.as_deref(),
        );
        let actual_sync = backend
            .copy_live_preview_field(&request, plan.grid.cells, plan.active_mask.as_deref())
            .expect("copy H_ani preview");
        let actual_async = backend
            .begin_live_preview_snapshot(&request, plan.grid.cells)
            .expect("begin H_ani preview snapshot")
            .into_live_preview_field(plan.active_mask.as_deref())
            .expect("collect H_ani preview snapshot");

        assert_eq!(actual_sync.quantity, "H_ani");
        assert_eq!(actual_sync.unit, expected_preview.unit);
        assert_eq!(actual_sync.preview_grid, expected_preview.preview_grid);
        assert_flat_field_close(
            "H_ani.preview",
            &actual_sync.vector_field_values,
            &expected_preview.vector_field_values,
            5e-5,
            1e-2,
        );
        assert_flat_field_close(
            "H_ani.preview_async",
            &actual_async.vector_field_values,
            &expected_preview.vector_field_values,
            5e-5,
            1e-2,
        );

        let mut snapshot = backend
            .begin_field_snapshot("H_ani", 3, 0.0, plan.fixed_timestep.unwrap_or(0.0))
            .expect("begin H_ani field snapshot");
        let mut payload = Vec::new();
        let written_info = snapshot
            .write_payload(&mut payload)
            .expect("H_ani snapshot payload");
        let decoded = decode_snapshot_payload(written_info, &payload);
        assert_vector_field_close("H_ani.snapshot", &decoded, &expected_h_ani, 5e-5, 1e-2);
    }

    #[test]
    fn native_fdm_slonczewski_matches_cpu_reference_without_zhang_li_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM Slonczewski parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.current_density = Some([1.4e11, 0.0, 0.0]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);

        let expected =
            crate::fdm::cpu::reference::execute_reference_fdm(&plan, 2.5e-13, &[], None, None)
                .expect("cpu reference slonczewski run");
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm slonczewski step");
        let actual_m = backend
            .copy_m(plan.initial_magnetization.len())
            .expect("copy m");

        assert_vector_field_close(
            "m",
            &actual_m,
            &expected.result.final_magnetization,
            1e-6,
            1e-10,
        );
    }

    #[test]
    fn native_fdm_canonical_slonczewski_matches_cpu_reference_with_target_mask_when_cuda_is_available(
    ) {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM canonical Slonczewski parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.current_density = Some([1.4e11, 0.0, 0.0]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        plan.slonczewski_stack_normal = Some([2.0, 0.0, 0.0]);
        plan.slonczewski_active_mask = Some(vec![
            true, false, true, false, true, false, true, false, true,
        ]);

        let expected =
            crate::fdm::cpu::reference::execute_reference_fdm(&plan, 2.5e-13, &[], None, None)
                .expect("cpu reference canonical Slonczewski run");
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm canonical Slonczewski step");
        let actual_m = backend
            .copy_m(plan.initial_magnetization.len())
            .expect("copy m");

        assert_vector_field_close(
            "canonical Slonczewski m",
            &actual_m,
            &expected.result.final_magnetization,
            1e-6,
            1e-10,
        );
    }

    #[test]
    fn native_fdm_canonical_slonczewski_matches_cpu_reference_for_fixed_trajectory_when_cuda_is_available(
    ) {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM canonical Slonczewski trajectory parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.current_density = Some([1.4e11, 0.0, 0.0]);
        plan.stt_degree = Some(0.62);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.8);
        plan.stt_epsilon_prime = Some(0.03);
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        plan.slonczewski_stack_normal = Some([2.0, 0.0, 0.0]);
        plan.slonczewski_active_mask = Some(vec![
            true, false, true, false, true, false, true, false, true,
        ]);

        let dt = plan.fixed_timestep.expect("fixed timestep");
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        for step in 1..=8 {
            backend
                .step(dt)
                .expect("native fdm canonical Slonczewski trajectory step");
            let expected = crate::fdm::cpu::reference::execute_reference_fdm(
                &plan,
                dt * step as f64,
                &[],
                None,
                None,
            )
            .expect("cpu reference canonical Slonczewski trajectory");
            let actual_m = backend
                .copy_m(plan.initial_magnetization.len())
                .expect("copy canonical Slonczewski trajectory m");

            assert_vector_field_close(
                &format!("canonical Slonczewski trajectory step {step}"),
                &actual_m,
                &expected.result.final_magnetization,
                1e-6,
                1e-10,
            );
        }
    }

    #[test]
    fn native_fdm_canonical_slonczewski_has_bounded_current_scaling_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM canonical Slonczewski current-scaling test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut base_plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        base_plan.enable_exchange = false;
        base_plan.external_field = None;
        base_plan.fixed_timestep = Some(1.0e-15);

        let mut baseline_backend =
            NativeFdmBackend::create(&base_plan).expect("native fdm baseline create");
        baseline_backend
            .step(base_plan.fixed_timestep.expect("fixed timestep"))
            .expect("native fdm baseline step");
        let baseline = baseline_backend
            .copy_m(base_plan.initial_magnetization.len())
            .expect("copy baseline m");

        let run_at_scale = |scale: f64| {
            let mut plan = base_plan.clone();
            plan.current_density = Some([1.4e11 * scale, 0.0, 0.0]);
            plan.stt_degree = Some(0.62);
            plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
            plan.stt_lambda = Some(1.8);
            plan.stt_epsilon_prime = Some(0.03);
            plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
            plan.slonczewski_stack_normal = Some([2.0, 0.0, 0.0]);
            plan.slonczewski_active_mask = plan.active_mask.clone();

            let mut backend = NativeFdmBackend::create(&plan).expect("native fdm scaled create");
            backend
                .step(plan.fixed_timestep.expect("fixed timestep"))
                .expect("native fdm scaled step");
            backend
                .copy_m(plan.initial_magnetization.len())
                .expect("copy scaled m")
        };

        let half = run_at_scale(0.5);
        let unit = run_at_scale(1.0);
        let double = run_at_scale(2.0);
        let active_mask = base_plan.active_mask.as_ref().expect("active mask");

        for index in 0..baseline.len() {
            if !active_mask[index] {
                assert_eq!(
                    half[index], baseline[index],
                    "inactive half-current leak at {index}"
                );
                assert_eq!(
                    unit[index], baseline[index],
                    "inactive unit-current leak at {index}"
                );
                assert_eq!(
                    double[index], baseline[index],
                    "inactive double-current leak at {index}"
                );
                continue;
            }

            let increment_norm = |state: &[f64; 3]| {
                state
                    .iter()
                    .zip(baseline[index].iter())
                    .map(|(value, reference)| (value - reference).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            let half_norm = increment_norm(&half[index]);
            let unit_norm = increment_norm(&unit[index]);
            let double_norm = increment_norm(&double[index]);
            assert!(
                unit_norm > 1.0e-10,
                "current-scaling response is numerically zero at active cell {index}: {unit_norm:.6e}"
            );

            let half_error = (unit_norm - 2.0 * half_norm).abs();
            let double_error = (double_norm - 4.0 * half_norm).abs();
            let scale = unit_norm.max(double_norm).max(1.0e-30);
            assert!(
                half_error <= 2.0e-4 * scale,
                "0.5x/1x current scaling mismatch at active cell {index}: half={half_norm:.9e} unit={unit_norm:.9e} error={half_error:.3e}"
            );
            assert!(
                double_error <= 4.0e-4 * scale,
                "1x/2x current scaling mismatch at active cell {index}: half={half_norm:.9e} double={double_norm:.9e} error={double_error:.3e}"
            );
        }
    }

    #[test]
    fn native_fdm_prescribed_sot_matches_cpu_reference_for_fixed_trajectory_when_cuda_is_available()
    {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM prescribed SOT trajectory parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.external_field = None;
        plan.fixed_timestep = Some(1.0e-15);
        plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".to_string());
        plan.sot_current_density = Some(-4.0e11);
        plan.sot_xi_dl = Some(0.12);
        plan.sot_xi_fl = Some(-0.03);
        plan.sot_sigma = Some([0.0, 1.0, 0.0]);
        plan.sot_thickness = Some(1.5e-9);
        plan.sot_target = Some(fullmag_ir::RegionRefIR {
            object_id: "strip".to_string(),
            region_id: None,
        });
        plan.sot_drive = Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
            current_density_apm2: -4.0e11,
            sigma_hat: [0.0, 1.0, 0.0],
            envelope: None,
        });
        plan.sot_active_mask = Some(vec![
            true, false, true, false, false, false, true, false, false,
        ]);

        let dt = plan.fixed_timestep.expect("fixed timestep");
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        for step in 1..=8 {
            backend
                .step(dt)
                .expect("native fdm prescribed SOT trajectory step");
            let expected = crate::fdm::cpu::reference::execute_reference_fdm(
                &plan,
                dt * step as f64,
                &[],
                None,
                None,
            )
            .expect("cpu reference prescribed SOT trajectory");
            let actual_m = backend
                .copy_m(plan.initial_magnetization.len())
                .expect("copy prescribed SOT trajectory m");

            assert_vector_field_close(
                &format!("prescribed SOT trajectory step {step}"),
                &actual_m,
                &expected.result.final_magnetization,
                1e-6,
                1e-10,
            );
        }
    }

    #[test]
    fn native_fdm_prescribed_sot_has_bounded_current_scaling_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM prescribed SOT current-scaling test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut base_plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        base_plan.enable_exchange = false;
        base_plan.external_field = None;
        base_plan.fixed_timestep = Some(1.0e-15);

        let mut baseline_backend =
            NativeFdmBackend::create(&base_plan).expect("native fdm SOT baseline create");
        baseline_backend
            .step(base_plan.fixed_timestep.expect("fixed timestep"))
            .expect("native fdm SOT baseline step");
        let baseline = baseline_backend
            .copy_m(base_plan.initial_magnetization.len())
            .expect("copy SOT baseline m");

        let run_at_scale = |scale: f64| {
            let mut plan = base_plan.clone();
            plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".to_string());
            plan.sot_current_density = Some(-4.0e11 * scale);
            plan.sot_xi_dl = Some(0.12);
            plan.sot_xi_fl = Some(-0.03);
            plan.sot_sigma = Some([0.0, 1.0, 0.0]);
            plan.sot_thickness = Some(1.5e-9);
            plan.sot_target = Some(fullmag_ir::RegionRefIR {
                object_id: "strip".to_string(),
                region_id: None,
            });
            plan.sot_drive = Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2: -4.0e11 * scale,
                sigma_hat: [0.0, 1.0, 0.0],
                envelope: None,
            });
            plan.sot_active_mask = Some(vec![
                true, false, true, false, false, false, true, false, false,
            ]);

            let mut backend =
                NativeFdmBackend::create(&plan).expect("native fdm scaled SOT create");
            backend
                .step(plan.fixed_timestep.expect("fixed timestep"))
                .expect("native fdm scaled SOT step");
            backend
                .copy_m(plan.initial_magnetization.len())
                .expect("copy scaled SOT m")
        };

        let half = run_at_scale(0.5);
        let unit = run_at_scale(1.0);
        let double = run_at_scale(2.0);
        let active_mask = base_plan.active_mask.as_ref().expect("active mask");
        let target_mask = [true, false, true, false, false, false, true, false, false];

        for index in 0..baseline.len() {
            if !active_mask[index] || !target_mask[index] {
                assert_eq!(
                    half[index], baseline[index],
                    "inactive/untargeted half-current SOT leak at {index}"
                );
                assert_eq!(
                    unit[index], baseline[index],
                    "inactive/untargeted unit-current SOT leak at {index}"
                );
                assert_eq!(
                    double[index], baseline[index],
                    "inactive/untargeted double-current SOT leak at {index}"
                );
                continue;
            }

            let increment_norm = |state: &[f64; 3]| {
                state
                    .iter()
                    .zip(baseline[index].iter())
                    .map(|(value, reference)| (value - reference).powi(2))
                    .sum::<f64>()
                    .sqrt()
            };
            let half_norm = increment_norm(&half[index]);
            let unit_norm = increment_norm(&unit[index]);
            let double_norm = increment_norm(&double[index]);
            assert!(
                unit_norm > 1.0e-10,
                "SOT current-scaling response is numerically zero at active target cell {index}: {unit_norm:.6e}"
            );

            let half_error = (unit_norm - 2.0 * half_norm).abs();
            let double_error = (double_norm - 4.0 * half_norm).abs();
            let scale = unit_norm.max(double_norm).max(1.0e-30);
            assert!(
                half_error <= 2.0e-4 * scale,
                "0.5x/1x SOT current scaling mismatch at cell {index}: half={half_norm:.9e} unit={unit_norm:.9e} error={half_error:.3e}"
            );
            assert!(
                double_error <= 4.0e-4 * scale,
                "1x/2x SOT current scaling mismatch at cell {index}: half={half_norm:.9e} double={double_norm:.9e} error={double_error:.3e}"
            );
        }
    }

    #[test]
    fn native_fdm_mumax3_zhang_li_matches_cpu_reference_for_one_masked_step_when_cuda_is_available()
    {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM MuMax3 Zhang-Li parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.external_field = None;
        plan.current_density = Some([1.4e11, -2.0e10, 3.0e10]);
        plan.stt_degree = Some(0.62);
        plan.stt_beta = Some(0.07);
        plan.zhang_li_formula_version = Some("zhang_li.mumax3.v1".to_string());
        plan.zhang_li_operator_version = Some("zl_mumax3_central_v1".to_string());
        plan.zhang_li_lande_g = Some(2.0);

        let expected =
            crate::fdm::cpu::reference::execute_reference_fdm(&plan, 2.5e-13, &[], None, None)
                .expect("cpu reference MuMax3 Zhang-Li run");
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm MuMax3 Zhang-Li step");
        let actual_m = backend
            .copy_m(plan.initial_magnetization.len())
            .expect("copy m");

        assert_vector_field_close(
            "m",
            &actual_m,
            &expected.result.final_magnetization,
            5e-8,
            1e-10,
        );
    }

    #[test]
    fn native_fdm_observable_fields_keep_full_domain_stray_field_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM masked demag test: CUDA backend is not available on this host"
            );
            return;
        }

        let plan = make_masked_test_plan(true, ExecutionPrecision::Double);
        let active_mask = plan.active_mask.clone().expect("active mask");
        let cell_count = plan.initial_magnetization.len();

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");

        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_demag = backend.copy_h_demag(cell_count).expect("copy H_demag");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        for (index, is_active) in active_mask.iter().enumerate() {
            if !is_active {
                assert_eq!(
                    actual_m[index],
                    [0.0, 0.0, 0.0],
                    "inactive m leak at {index}"
                );
                assert_eq!(
                    actual_h_ext[index],
                    plan.external_field.expect("external field"),
                    "inactive H_ext should remain full-domain at {index}"
                );
                assert_eq!(
                    actual_h_eff[index],
                    [
                        actual_h_demag[index][0] + actual_h_ext[index][0],
                        actual_h_demag[index][1] + actual_h_ext[index][1],
                        actual_h_demag[index][2] + actual_h_ext[index][2],
                    ],
                    "inactive H_eff should combine full-domain demag and external field at {index}"
                );
            } else {
                assert_eq!(
                    actual_h_ext[index],
                    plan.external_field.expect("external field"),
                    "active H_ext mismatch at {index}"
                );
            }
        }

        assert!(
            actual_h_demag
                .iter()
                .zip(active_mask.iter())
                .any(|(value, is_active)| !*is_active && *value != [0.0, 0.0, 0.0]),
            "expected at least one inactive Airbox cell to carry non-zero H_demag"
        );
    }

    #[test]
    fn native_fdm_generalized_oersted_matches_cpu_reference_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM generalized Oersted parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.oersted_field_xyz = Some(vec![
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
            [0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [-0.5, -0.5, -0.5],
            [0.25, 0.0, 0.0],
        ]);
        plan.oersted_realization = Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);
        let cell_count = plan.initial_magnetization.len();

        let (
            expected_m,
            expected_h_ex,
            _expected_h_demag,
            expected_h_ext,
            _expected_h_ani,
            expected_h_eff,
            expected_report,
        ) = cpu_reference_single_step(&plan);
        let mut expected_h_oe = plan.oersted_field_xyz.clone().expect("oersted field");
        for (i, val) in expected_h_oe.iter_mut().enumerate() {
            if !plan.active_mask.as_ref().map_or(true, |mask| mask[i]) {
                val[0] = 0.0;
                val[1] = 0.0;
                val[2] = 0.0;
            }
        }

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(cell_count).expect("copy H_ex");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_oe = backend.copy_h_oe(cell_count).expect("copy H_OE");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        let mut expected_h_ext_without_oe = expected_h_ext.clone();
        for (i, val) in expected_h_ext_without_oe.iter_mut().enumerate() {
            if plan.active_mask.as_ref().map_or(true, |mask| mask[i]) {
                val[0] -= expected_h_oe[i][0];
                val[1] -= expected_h_oe[i][1];
                val[2] -= expected_h_oe[i][2];
            }
        }

        assert_vector_field_close("m", &actual_m, &expected_m, 5e-6, 1e-8);
        assert_vector_field_close("H_ex", &actual_h_ex, &expected_h_ex, 5e-5, 1e-2);
        assert_vector_field_close(
            "H_ext",
            &actual_h_ext,
            &expected_h_ext_without_oe,
            1e-12,
            1e-12,
        );
        assert_vector_field_close("H_OE", &actual_h_oe, &expected_h_oe, 1e-12, 1e-12);
        let mut expected_h_eff_masked = expected_h_eff.clone();
        for (i, val) in expected_h_eff_masked.iter_mut().enumerate() {
            if !plan.active_mask.as_ref().map_or(true, |mask| mask[i]) {
                val[0] = actual_h_eff[i][0];
                val[1] = actual_h_eff[i][1];
                val[2] = actual_h_eff[i][2];
            }
        }
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_h_eff_masked, 5e-5, 1e-2);

        assert_scalar_close(
            "time_seconds",
            stats.time,
            expected_report.time_seconds,
            1e-12,
            1e-18,
        );
    }

    #[test]
    fn native_fdm_static_external_profile_reaches_single_grid_effective_field_when_cuda_is_available(
    ) {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM static external profile test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.enable_exchange = false;
        plan.external_field = None;
        plan.static_external_field_xyz = Some(vec![
            [120.0, -30.0, 5.0],
            [80.0, 40.0, -10.0],
            [-25.0, 15.0, 70.0],
            [11.0, 22.0, 33.0],
            [90.0, 100.0, 110.0],
            [-4.0, -5.0, -6.0],
            [7.0, 8.0, 9.0],
            [-12.0, -13.0, -14.0],
            [1.0, 2.0, 3.0],
        ]);
        let expected = plan
            .static_external_field_xyz
            .clone()
            .expect("static profile");
        let active_mask = plan.active_mask.clone().expect("active mask");
        let cell_count = plan.initial_magnetization.len();

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let receipt = backend
            .execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict)
            .expect("static profile construction receipt");
        let workspace = receipt
            .gpu_workspace
            .expect("static profile GPU workspace receipt");
        assert!(workspace.accounting_valid);
        assert!(workspace.setup_complete);
        assert_eq!(
            workspace.total_device_allocation_count,
            workspace.setup_device_allocation_count
        );
        assert_eq!(
            workspace.total_device_allocation_bytes,
            workspace.setup_device_allocation_bytes
        );
        assert_eq!(workspace.observed_step_count, 0);
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm static profile step");

        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_oe = backend.copy_h_oe(cell_count).expect("copy H_OE");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");
        let expected_active = expected
            .iter()
            .zip(active_mask.iter())
            .map(|(value, active)| if *active { *value } else { [0.0, 0.0, 0.0] })
            .collect::<Vec<_>>();

        assert_vector_field_close("H_ext", &actual_h_ext, &expected_active, 1e-12, 1e-12);
        assert_vector_field_close(
            "H_OE",
            &actual_h_oe,
            &vec![[0.0, 0.0, 0.0]; cell_count],
            1e-12,
            1e-12,
        );
        assert_vector_field_close("H_eff", &actual_h_eff, &expected_active, 1e-12, 1e-12);
    }

    #[test]
    fn native_fdm_generalized_oersted_preview_matches_expected_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM generalized Oersted preview test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.oersted_field_xyz = Some(vec![
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
            [0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [-0.5, -0.5, -0.5],
            [0.25, 0.0, 0.0],
        ]);
        plan.oersted_realization = Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);

        let request = generalized_oersted_preview_request();
        let expected_preview = build_grid_preview_field(
            &request,
            &masked_oersted_field(&plan),
            plan.grid.cells,
            plan.active_mask.as_deref(),
        );

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");

        let actual_sync = backend
            .copy_live_preview_field(&request, plan.grid.cells, plan.active_mask.as_deref())
            .expect("copy preview");
        let actual_async = backend
            .begin_live_preview_snapshot(&request, plan.grid.cells)
            .expect("begin preview snapshot")
            .into_live_preview_field(plan.active_mask.as_deref())
            .expect("collect preview snapshot");

        assert_eq!(actual_sync.quantity, "H_oe");
        assert_eq!(actual_sync.unit, expected_preview.unit);
        assert_eq!(
            actual_sync.quantity_domain,
            expected_preview.quantity_domain
        );
        assert_eq!(actual_sync.preview_grid, expected_preview.preview_grid);
        assert_eq!(actual_sync.active_mask, expected_preview.active_mask);
        assert_eq!(actual_async.active_mask, expected_preview.active_mask);
        assert_eq!(
            actual_sync.vector_field_values, expected_preview.vector_field_values,
            "synchronous preview should preserve H_OE values"
        );
        assert_eq!(
            actual_async.vector_field_values, expected_preview.vector_field_values,
            "async preview snapshot should preserve H_OE values"
        );
    }

    #[test]
    fn native_fdm_generalized_oersted_field_snapshot_matches_expected_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM generalized Oersted field snapshot test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(false, ExecutionPrecision::Double);
        plan.oersted_field_xyz = Some(vec![
            [0.0, 0.0, 1.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.5, 0.5, 0.5],
            [0.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [-0.5, -0.5, -0.5],
            [0.25, 0.0, 0.0],
        ]);
        plan.oersted_realization = Some(fullmag_ir::OerstedRealization::BiotSavartMidpoint);

        let expected_h_oe = masked_oersted_field(&plan);
        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");

        let mut snapshot = backend
            .begin_field_snapshot("H_OE", 3, 0.0, plan.fixed_timestep.unwrap_or(0.0))
            .expect("begin H_OE field snapshot");
        let _info = snapshot.info().expect("snapshot info");
        let mut payload = Vec::new();
        let written_info = snapshot
            .write_payload(&mut payload)
            .expect("snapshot payload");
        assert_eq!(written_info.cell_count, expected_h_oe.len());
        assert_eq!(written_info.component_count, 3);
        let decoded = decode_snapshot_payload(written_info, &payload);
        assert_vector_field_close("H_OE.snapshot", &decoded, &expected_h_oe, 1e-12, 1e-12);
    }

    #[test]
    fn native_fdm_single_precision_stays_close_to_double_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM single-precision parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let double_plan = make_masked_test_plan(true, ExecutionPrecision::Double);
        let mut single_plan = double_plan.clone();
        single_plan.precision = ExecutionPrecision::Single;
        let cell_count = double_plan.initial_magnetization.len();

        let mut backend_double =
            NativeFdmBackend::create(&double_plan).expect("native fdm create double");
        let stats_double = backend_double
            .step(double_plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm double step");
        let m_double = backend_double.copy_m(cell_count).expect("copy m double");
        let h_eff_double = backend_double
            .copy_h_eff(cell_count)
            .expect("copy H_eff double");

        let mut backend_single =
            NativeFdmBackend::create(&single_plan).expect("native fdm create single");
        let stats_single = backend_single
            .step(single_plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm single step");
        let m_single = backend_single.copy_m(cell_count).expect("copy m single");
        let h_eff_single = backend_single
            .copy_h_eff(cell_count)
            .expect("copy H_eff single");

        let max_m_diff = max_vector_component_diff(&m_single, &m_double);
        assert!(
            max_m_diff <= 1e-5,
            "single precision magnetization drift too large: {max_m_diff:.6e}"
        );

        let max_h_eff_diff = max_vector_component_diff(&h_eff_single, &h_eff_double);
        assert!(
            max_h_eff_diff <= 5e-1,
            "single precision H_eff drift too large: {max_h_eff_diff:.6e}"
        );

        assert_scalar_close(
            "single_vs_double.exchange_energy",
            stats_single.e_ex,
            stats_double.e_ex,
            1e-4,
            1e-18,
        );
        assert_scalar_close(
            "single_vs_double.demag_energy",
            stats_single.e_demag,
            stats_double.e_demag,
            1e-4,
            1e-18,
        );
        assert_scalar_close(
            "single_vs_double.total_energy",
            stats_single.e_total,
            stats_double.e_total,
            1e-4,
            1e-18,
        );
        assert_scalar_close(
            "single_vs_double.max_rhs",
            stats_single.max_dm_dt,
            stats_double.max_dm_dt,
            1e-4,
            1e-8,
        );
    }

    #[test]
    fn native_fdm_single_precision_f32_transfers_match_f64_exports_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM single-precision transfer test: CUDA backend is not available on this host"
            );
            return;
        }

        let plan = make_masked_test_plan(true, ExecutionPrecision::Single);
        let active_mask = plan.active_mask.clone().expect("active mask");
        let cell_count = plan.initial_magnetization.len();

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create single");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm single step");

        let m_f64 = backend.copy_m(cell_count).expect("copy m f64");
        let h_eff_f64 = backend.copy_h_eff(cell_count).expect("copy H_eff f64");
        let m_f32 = backend.copy_m_f32(cell_count).expect("copy m f32");
        let h_eff_f32 = backend.copy_h_eff_f32(cell_count).expect("copy H_eff f32");

        assert!(
            max_vector_component_diff_f32(&m_f32, &m_f64) <= 1e-6,
            "f32 m export diverged from f64 export"
        );
        assert!(
            max_vector_component_diff_f32(&h_eff_f32, &h_eff_f64) <= 1e-3,
            "f32 H_eff export diverged from f64 export"
        );

        let upload = plan
            .initial_magnetization
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let sign = if index % 2 == 0 { -1.0f32 } else { 1.0f32 };
                [
                    sign * value[0] as f32,
                    sign * value[1] as f32,
                    sign * value[2] as f32,
                ]
            })
            .collect::<Vec<_>>();

        backend
            .upload_magnetization_f32(&upload)
            .expect("upload f32 magnetization");
        backend
            .refresh_observables()
            .expect("refresh observables after f32 upload");
        let roundtrip = backend
            .copy_m_f32(cell_count)
            .expect("roundtrip copy m f32");

        for (index, is_active) in active_mask.iter().enumerate() {
            let expected = if *is_active {
                upload[index]
            } else {
                [0.0, 0.0, 0.0]
            };
            for component in 0..3 {
                let diff = (roundtrip[index][component] - expected[component]).abs();
                assert!(
                    diff <= 1e-6,
                    "roundtrip mismatch at cell {index} component {component}: actual={} expected={}",
                    roundtrip[index][component],
                    expected[component]
                );
            }
        }
    }

    #[test]
    fn native_fdm_single_precision_energy_density_snapshots_match_double_and_global_energy_when_cuda_is_available(
    ) {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM single-precision energy-density qualification: CUDA backend is not available on this host"
            );
            return;
        }

        let mut double_plan = make_masked_test_plan(true, ExecutionPrecision::Double);
        double_plan.material.uniaxial_anisotropy_ku1 = Some(8.0e4);
        double_plan.material.uniaxial_anisotropy_ku2 = Some(1.0e4);
        double_plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        double_plan.interfacial_dmi = Some(1.2e-3);
        let mut single_plan = double_plan.clone();
        single_plan.precision = ExecutionPrecision::Single;

        let cell_count = double_plan.initial_magnetization.len();
        let active_mask = double_plan.active_mask.as_ref().expect("active mask");
        let cell_volume = double_plan.cell_size.iter().product::<f64>();

        let mut backend_double = NativeFdmBackend::create(&double_plan)
            .expect("native fdm create double energy-density qualification");
        let stats_double = backend_double
            .step(double_plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm double step");
        let mut backend_single = NativeFdmBackend::create(&single_plan)
            .expect("native fdm create single energy-density qualification");
        let stats_single = backend_single
            .step(single_plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm single step");

        let quantities = [
            ("eden_ex", stats_double.e_ex, stats_single.e_ex),
            ("eden_demag", stats_double.e_demag, stats_single.e_demag),
            ("eden_ext", stats_double.e_ext, stats_single.e_ext),
            ("eden_ani", stats_double.e_ani, stats_single.e_ani),
            ("eden_dmi", stats_double.e_dmi, stats_single.e_dmi),
            ("eden_total", stats_double.e_total, stats_single.e_total),
        ];

        for (quantity, expected_double, expected_single) in quantities {
            let values_double = backend_double
                .copy_scalar_quantity(quantity, cell_count)
                .expect("double scalar energy-density copy");
            let values_single = backend_single
                .copy_scalar_quantity(quantity, cell_count)
                .expect("single scalar energy-density copy");
            assert_eq!(values_double.len(), cell_count);
            assert_eq!(values_single.len(), cell_count);

            let max_double = values_double
                .iter()
                .copied()
                .map(f64::abs)
                .fold(0.0, f64::max);
            let max_diff = values_double
                .iter()
                .zip(values_single.iter())
                .map(|(double, single)| (double - single).abs())
                .fold(0.0, f64::max);
            assert!(
                max_diff <= max_double * 5.0e-3 + 1.0e-6,
                "{quantity} FP32/FP64 pointwise drift too large: max_diff={max_diff:.6e}, max_double={max_double:.6e}"
            );

            for (index, is_active) in active_mask.iter().copied().enumerate() {
                if !is_active {
                    assert_eq!(values_double[index], 0.0, "inactive {quantity} double leak");
                    assert_eq!(values_single[index], 0.0, "inactive {quantity} single leak");
                }
            }

            let integral_double = values_double.iter().sum::<f64>() * cell_volume;
            let integral_single = values_single.iter().sum::<f64>() * cell_volume;
            assert_scalar_close(
                &format!("{quantity}.double_integral"),
                integral_double,
                expected_double,
                5.0e-4,
                1.0e-21,
            );
            assert_scalar_close(
                &format!("{quantity}.single_integral"),
                integral_single,
                expected_single,
                5.0e-3,
                1.0e-21,
            );
        }
    }

    #[test]
    fn native_fdm_fp64_observable_fields_and_densities_match_cpu_reference_when_cuda_is_available()
    {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM CPU/FP64 observable parity: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_masked_test_plan(true, ExecutionPrecision::Double);
        plan.material.uniaxial_anisotropy_ku1 = Some(8.0e4);
        plan.material.uniaxial_anisotropy_ku2 = Some(1.0e4);
        plan.material.anisotropy_axis = Some([0.0, 0.0, 1.0]);
        let active_mask = plan.active_mask.as_ref().expect("active mask");
        let cell_count = plan.initial_magnetization.len();

        let (
            expected_m,
            expected_h_ex,
            expected_h_demag,
            expected_h_ext,
            expected_h_ani,
            expected_h_eff,
            _expected_report,
        ) = cpu_reference_single_step(&plan);
        let expected_densities = cpu_reference_energy_densities_after_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        assert_vector_field_close("m", &actual_m, &expected_m, 5.0e-3, 1.0e-6);

        backend
            .upload_magnetization(&expected_m)
            .expect("upload CPU reference endpoint magnetization");
        let actual_h_ex = backend.copy_h_ex(cell_count).expect("copy H_ex");
        let actual_h_demag = backend.copy_h_demag(cell_count).expect("copy H_demag");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_ani = backend.copy_h_ani(cell_count).expect("copy H_ani");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        for index in 0..cell_count {
            if active_mask[index] {
                for (label, actual, expected) in [
                    ("H_ex", actual_h_ex[index], expected_h_ex[index]),
                    ("H_demag", actual_h_demag[index], expected_h_demag[index]),
                    ("H_ext", actual_h_ext[index], expected_h_ext[index]),
                    ("H_ani", actual_h_ani[index], expected_h_ani[index]),
                    ("H_eff", actual_h_eff[index], expected_h_eff[index]),
                ] {
                    for component in 0..3 {
                        assert_scalar_close(
                            &format!("CPU/FP64 {label}[{index}][{component}]"),
                            actual[component],
                            expected[component],
                            5.0e-3,
                            1.0e-6,
                        );
                    }
                }
            } else {
                assert_eq!(actual_m[index], [0.0, 0.0, 0.0]);
                assert_eq!(actual_h_ex[index], [0.0, 0.0, 0.0]);
                assert_eq!(actual_h_ani[index], [0.0, 0.0, 0.0]);
            }
        }

        let quantities = [
            "eden_ex",
            "eden_demag",
            "eden_ext",
            "eden_ani",
            "eden_dmi",
            "eden_total",
        ];
        let mut max_density_drift: f64 = 0.0;
        for (quantity_index, quantity) in quantities.iter().enumerate() {
            let actual = backend
                .copy_scalar_quantity(quantity, cell_count)
                .expect("CUDA scalar density copy");
            let expected = &expected_densities[quantity_index];
            for (index, (&actual_value, &expected_value)) in
                actual.iter().zip(expected.iter()).enumerate()
            {
                if active_mask[index] {
                    assert_scalar_close(
                        &format!("CPU/FP64 {quantity}[{index}]"),
                        actual_value,
                        expected_value,
                        5.0e-3,
                        1.0e-3,
                    );
                    max_density_drift =
                        max_density_drift.max((actual_value - expected_value).abs());
                } else {
                    assert_eq!(actual_value, 0.0, "inactive {quantity} must be zero");
                }
            }
        }
        println!(
            "FDM observable CPU/FP64 parity: max_density_abs_drift={max_density_drift:.6e}, active_cells={}",
            active_mask.iter().filter(|active| **active).count()
        );
    }

    #[test]
    fn native_fdm_thin_film_demag_matches_cpu_reference_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM thin-film demag parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let plan = make_thin_film_demag_plan();
        let cell_count = plan.initial_magnetization.len();
        let (
            expected_m,
            expected_h_ex,
            expected_h_demag,
            expected_h_ext,
            _expected_h_ani,
            expected_h_eff,
            expected_report,
        ) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(cell_count).expect("copy H_ex");
        let actual_h_demag = backend.copy_h_demag(cell_count).expect("copy H_demag");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        assert_vector_field_close("thin.m", &actual_m, &expected_m, 5e-6, 1e-8);
        assert_vector_field_close("thin.H_ex", &actual_h_ex, &expected_h_ex, 5e-5, 5e-2);
        assert_vector_field_close(
            "thin.H_demag",
            &actual_h_demag,
            &expected_h_demag,
            5e-4,
            1e-1,
        );
        assert_vector_field_close("thin.H_ext", &actual_h_ext, &expected_h_ext, 1e-12, 1e-12);
        assert_vector_field_close("thin.H_eff", &actual_h_eff, &expected_h_eff, 5e-4, 1e-1);

        assert_scalar_close(
            "thin.exchange_energy",
            stats.e_ex,
            expected_report.exchange_energy_joules,
            5e-5,
            1e-21,
        );
        assert_scalar_close(
            "thin.demag_energy",
            stats.e_demag,
            expected_report.demag_energy_joules,
            5e-4,
            1e-21,
        );
        assert_scalar_close(
            "thin.external_energy",
            stats.e_ext,
            expected_report.external_energy_joules,
            5e-6,
            1e-21,
        );
        assert_scalar_close(
            "thin.total_energy",
            stats.e_total,
            expected_report.total_energy_joules,
            5e-4,
            1e-21,
        );
    }

    fn single_layer_cuda_available() -> bool {
        let available = is_cuda_available();
        assert!(
            available || std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() != Ok("1"),
            "single-layer FDM device qualification requires the native CUDA backend"
        );
        available
    }

    #[test]
    fn static_demag_cube_proves_device_fields_at_stage_origin_without_stepping() {
        if !single_layer_cuda_available() {
            eprintln!("skipping static FDM field test: CUDA is unavailable");
            return;
        }
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            let mut plan = make_masked_test_plan(true, precision);
            plan.grid.cells = [2; 3];
            plan.cell_size = [1e-9; 3];
            plan.material.saturation_magnetisation = 1.0 / crate::MU0;
            plan.enable_exchange = false;
            plan.external_field = None;
            plan.region_mask = vec![0; 8];
            plan.active_mask = None;
            plan.time_stage.start_time_s = 3.5e-9;
            plan.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR {
                quantity: fullmag_ir::StaticFieldQuantityIR::Demag,
            });
            for axis in 0..3 {
                let mut m = [0.0; 3];
                m[axis] = 1.0;
                plan.initial_magnetization = vec![m; 8];
                let run = crate::fdm::gpu::cuda::execute::execute_cuda_fdm(
                    fullmag_ir::BackendTarget::Fdm,
                    "gpu",
                    fullmag_ir::ExecutionMode::Strict,
                    &plan,
                    0.0,
                    &[],
                    None,
                    None,
                    None,
                )
                .expect("static strict CUDA observation");
                assert_eq!(run.result.steps.len(), 1);
                let row = &run.result.steps[0];
                assert_eq!((row.step, row.time, row.dt), (0, plan.time_stage.start_time_s, 0.0));
                assert_eq!(run.result.final_magnetization, plan.initial_magnetization);
                let accepted = run.auxiliary_artifacts.iter().find(|artifact| {
                    artifact.relative_path == crate::FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE
                }).expect("accepted-state observation");
                let snapshot: crate::FdmGpuAcceptedStateSnapshotV1 =
                    serde_json::from_slice(&accepted.bytes).unwrap();
                snapshot.validate().unwrap();
                let clock = crate::ObservationClock {
                    accepted_step: 0,
                    time_seconds: plan.time_stage.start_time_s,
                    dt_seconds: None,
                };
                assert_eq!(
                    snapshot,
                    crate::FdmGpuAcceptedStateSnapshotV1::from_final_magnetization(
                        clock, &plan.initial_magnetization,
                    ).unwrap()
                );
                let sample = crate::static_field_probe::measurement(&run).unwrap().unwrap();
                let sample = serde_json::to_value(sample).unwrap();
                assert_eq!(sample["unit"], "A/m");
                assert_eq!(sample["time_s"], row.time);
                for component in 0..3 {
                    let flux = crate::MU0 * sample["average"][component].as_f64().unwrap();
                    let expected = if axis == component { -1.0 / 3.0 } else { 0.0 };
                    assert!((flux - expected).abs() <= 5e-4, "{precision:?} [{axis},{component}] = {flux} T");
                }
                let receipt = run.provenance.fdm_gpu_execution_receipt.unwrap();
                assert_eq!(receipt.validation_state, "validated");
                assert_eq!(receipt.executed, "cuda_fdm");
                assert_eq!(receipt.fallback_count, 0);
                assert_eq!(receipt.executed_device_operator_mask, receipt.required_operator_mask);
                assert_eq!(receipt.executed_unknown_operator_mask | receipt.executed_host_operator_mask, 0);
                assert_eq!(receipt.required_operator_mask & ffi::FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR, 0);
                assert_ne!(receipt.required_operator_mask & ffi::FULLMAG_FDM_OPERATOR_DEMAG, 0);
                assert_ne!(receipt.required_operator_mask & ffi::FULLMAG_FDM_OPERATOR_REDUCTION, 0);
                assert_eq!(receipt.gpu_workspace.unwrap().observed_step_count, 0);
            }
            let mut backend = NativeFdmBackend::create(&plan).unwrap();
            let setup = backend.execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict).unwrap();
            assert_eq!(setup.executed_device_operator_mask, 0);
            assert!(backend.step(1e-15).is_err(), "probe handles cannot integrate");
        }
    }

    #[test]
    fn static_cuda_fields_use_solver_values_and_active_cell_volumes() {
        if !single_layer_cuda_available() {
            eprintln!("skipping masked static field test: CUDA is unavailable");
            return;
        }
        use fullmag_ir::StaticFieldQuantityIR::{Effective, Exchange, External};
        for precision in [ExecutionPrecision::Double, ExecutionPrecision::Single] {
            let mut plan = make_masked_test_plan(false, precision);
            plan.initial_magnetization = vec![[1.0, 0.0, 0.0]; 9];
            plan.external_field = Some([3.0, -4.0, 5.0]);
            let mut profile = vec![[-3.0, 4.0, -5.0]; 9];
            profile[0] = [4.0, -10.0, 16.0];
            profile[4] = [100.0; 3]; // excluded air
            plan.static_external_field_xyz = Some(profile);
            for quantity in [External, Exchange, Effective] {
                plan.time_stage.static_field_probe = Some(fullmag_ir::StaticFieldProbeIR { quantity });
                let run = crate::fdm::gpu::cuda::execute::execute_cuda_fdm(
                    fullmag_ir::BackendTarget::Fdm,
                    "gpu",
                    fullmag_ir::ExecutionMode::Strict,
                    &plan,
                    0.0,
                    &[],
                    None,
                    None,
                    None,
                )
                .expect("static masked field on CUDA");
                let sample = crate::static_field_probe::measurement(&run).unwrap().unwrap();
                let sample = serde_json::to_value(sample).unwrap();
                let expected = if quantity == Exchange { [0.0; 3] } else { [1.0, -2.0, 3.0] };
                for (i, value) in expected.into_iter().enumerate() {
                    assert!((sample["average"][i].as_f64().unwrap() - value).abs() < 1e-5);
                }
                let receipt = run.provenance.fdm_gpu_execution_receipt.unwrap();
                assert_eq!(receipt.validation_state, "validated");
                assert_ne!(receipt.required_operator_mask & ffi::FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD, 0);
                assert_ne!(receipt.required_operator_mask & ffi::FULLMAG_FDM_OPERATOR_MASKS, 0);
            }
        }
    }

    #[test]
    fn native_fdm_without_async_preview_pool_preserves_field_snapshots_when_cuda_is_available() {
        if !single_layer_cuda_available() {
            eprintln!("skipping native CUDA preview-pool residency test: CUDA is unavailable");
            return;
        }
        let plan = make_thin_film_demag_plan();
        let cells = plan.initial_magnetization.len();
        let dt = plan.fixed_timestep.unwrap();
        let mut with_preview = NativeFdmBackend::create(&plan).expect("default CUDA setup");
        let mut without_preview = NativeFdmBackend::create_with_stats_policy(
            &plan, NativeStatsPolicy::full(1), false,
        )
        .expect("CUDA setup without the async preview pool");
        let setup_bytes = |backend: &NativeFdmBackend| {
            let receipt = backend
                .execution_receipt("gpu", fullmag_ir::ExecutionMode::Strict)
                .unwrap();
            let workspace = receipt.gpu_workspace.unwrap();
            assert!(workspace.accounting_valid && workspace.setup_complete);
            eprintln!(
                "{} setup_device_allocation_bytes={}",
                receipt.device, workspace.setup_device_allocation_bytes
            );
            workspace.setup_device_allocation_bytes
        };
        assert_eq!(
            setup_bytes(&with_preview) - setup_bytes(&without_preview),
            (4 * cells * 3 * std::mem::size_of::<f64>()) as u64,
        );
        with_preview.step(dt).unwrap();
        without_preview.step(dt).unwrap();
        let expected = with_preview.copy_m(cells).unwrap();
        let mut snapshot = without_preview.begin_field_snapshot("m", 1, dt, dt).unwrap();
        let mut bytes = Vec::new();
        let info = snapshot.write_payload(&mut bytes).unwrap();
        assert_eq!(decode_snapshot_payload(info, &bytes), expected);
        let request = LivePreviewRequest {
            quantity: "m".to_string(),
            ..generalized_oersted_preview_request()
        };
        let sync_with = with_preview
            .copy_live_preview_field(&request, plan.grid.cells, None)
            .expect("synchronous preview with the async pool");
        let sync_without = without_preview
            .copy_live_preview_field(&request, plan.grid.cells, None)
            .expect("synchronous preview without the async pool");
        assert_eq!(sync_without.vector_field_values, sync_with.vector_field_values);
        with_preview
            .begin_live_preview_snapshot(&request, plan.grid.cells)
            .expect("the default still supports async previews");
        let error = without_preview
            .begin_live_preview_snapshot(&request, plan.grid.cells)
            .err()
            .expect("the absent async preview pool must not allocate on demand");
        assert!(error.message.contains("asynchronous preview pool disabled"));
    }

    #[test]
    fn native_fdm_periodic_truncated_demag_matches_cpu_reference_when_cuda_is_available() {
        if !single_layer_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM periodic demag parity test: CUDA backend is not available on this host"
            );
            return;
        }

        use AxisBoundary::{Open, Periodic};
        for (axes, images, fft_shape) in [
            ([Periodic, Periodic, Open], [2, 2, 0], [8, 6, 2]),
            ([Periodic, Open, Open], [32, 0, 0], [8, 12, 1]),
            ([Open, Periodic, Open], [0, 32, 0], [16, 6, 1]),
        ] {
            assert_native_truncated_periodic_demag_matches_cpu(axes, images, fft_shape);
        }
    }

    fn assert_native_truncated_periodic_demag_matches_cpu(
        axes: [AxisBoundary; 3],
        images: [u32; 3],
        fft_shape: [u32; 3],
    ) {
        let mut plan = make_thin_film_demag_plan();
        plan.periodicity = Some(FdmPeriodicityIR {
            axes,
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some(images),
        });
        plan.resolved_periodic_images = plan
            .periodicity
            .as_ref()
            .expect("periodic request")
            .resolve_periodic_images(plan.grid.cells, plan.precision)
            .expect("valid periodic image request");
        let cell_count = plan.initial_magnetization.len();
        let (
            expected_m,
            _expected_h_ex,
            expected_h_demag,
            _expected_h_ext,
            _expected_h_ani,
            _expected_h_eff,
            expected_report,
        ) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        assert_eq!(
            backend.demag_fft_shape().expect("executed CUDA FFT shape"),
            fft_shape
        );
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_demag = backend.copy_h_demag(cell_count).expect("copy H_demag");

        assert_vector_field_close("periodic_demag.m", &actual_m, &expected_m, 5e-6, 1e-8);
        assert_vector_field_close(
            "periodic_demag.H_demag",
            &actual_h_demag,
            &expected_h_demag,
            1e-3,
            1e-1,
        );
        assert_scalar_close(
            "periodic_demag.demag_energy",
            stats.e_demag,
            expected_report.demag_energy_joules,
            1e-3,
            1e-21,
        );
    }

    #[test]
    fn oversized_cuda_fp64_xy_uses_compact_centered_images() {
        use fullmag_ir::{AxisBoundary, FdmDemagPeriodicityIR, FdmPeriodicityIR};

        let mut plan = make_thin_film_demag_plan();
        let periodicity = FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([10, 10, 0]),
        };
        plan.periodicity = Some(periodicity.clone());
        assert_eq!(centered_periodic_xy_images(&plan, false).unwrap(), None);

        plan.grid.cells = [240, 240, 18];
        assert_eq!(
            centered_periodic_xy_images(&plan, false).unwrap(),
            Some([10, 10]),
        );

        plan.grid.cells = [4_096, 4_096, 18];
        assert!(centered_periodic_xy_images(&plan, false).is_err());

        plan.grid.cells = [240, 240, 18];
        plan.precision = ExecutionPrecision::Single;
        assert_eq!(centered_periodic_xy_images(&plan, false).unwrap(), None);

        plan.precision = ExecutionPrecision::Double;
        plan.periodicity = Some(FdmPeriodicityIR {
            demag: FdmDemagPeriodicityIR::Open,
            ..periodicity
        });
        assert_eq!(centered_periodic_xy_images(&plan, false).unwrap(), None);
    }

    #[test]
    fn native_periodic_airbox_observation_matches_centered_image_sum_when_cuda_is_available() {
        use fullmag_ir::{AxisBoundary, FdmDemagPeriodicityIR, FdmPeriodicityIR};

        if !is_cuda_available() {
            eprintln!("skipping native periodic Airbox parity test: CUDA backend unavailable");
            return;
        }
        let mut plan = make_thin_film_demag_plan();
        plan.grid.cells = [4, 3, 2];
        plan.cell_size = [1e-9; 3];
        plan.region_mask = vec![0; 24];
        plan.initial_magnetization = vec![[0.0; 3]; 24];
        let source = [2e5, -4e5, 3e5];
        plan.initial_magnetization[0] = source;
        plan.material.saturation_magnetisation = 1.0;
        plan.enable_exchange = false;
        plan.external_field = None;
        let periodicity = FdmPeriodicityIR {
            axes: [AxisBoundary::Periodic, AxisBoundary::Periodic, AxisBoundary::Open],
            demag: FdmDemagPeriodicityIR::TruncatedImages,
            image_counts: Some([1, 2, 0]),
        };
        plan.resolved_periodic_images = periodicity
            .resolve_periodic_images(plan.grid.cells, plan.precision)
            .unwrap();
        plan.periodicity = Some(periodicity);

        let mut backend = NativeFdmBackend::create_periodic_xy_observation(&plan)
            .expect("native periodic observation backend");
        backend.refresh_observables().expect("refresh observation");
        let actual = backend.copy_h_demag(24).expect("copy observation H_demag");
        let mut expected = [0.0; 3];
        // Target x=3 is the centred lag -1 on the four-cell period.
        for iy in -2..=2 {
            for ix in -1..=1 {
                let displacement = [
                    (-1 + 4 * ix) as f64 * 1e-9,
                    (1 + 3 * iy) as f64 * 1e-9,
                    1e-9,
                ];
                let n = fullmag_fdm_demag::cell_pair_tensor(
                    plan.cell_size, plan.cell_size, displacement,
                ).expect("exact Newell pair");
                for (sum, row) in expected.iter_mut().zip([
                    [n.xx, n.xy, n.xz], [n.xy, n.yy, n.yz], [n.xz, n.yz, n.zz],
                ]) {
                    *sum -= row.into_iter().zip(source).map(|(a, b)| a * b).sum::<f64>();
                }
            }
        }
        assert_vector_field_close("periodic Airbox H_demag", &[actual[19]], &[expected], 1e-9, 1e-6);
    }

    #[test]
    fn native_fdm_periodic_exchange_matches_cpu_reference_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM periodic exchange parity test: CUDA backend is not available on this host"
            );
            return;
        }

        let mut plan = make_thin_film_demag_plan();
        plan.enable_demag = false;
        plan.periodicity = Some(FdmPeriodicityIR {
            axes: [
                AxisBoundary::Periodic,
                AxisBoundary::Periodic,
                AxisBoundary::Open,
            ],
            demag: FdmDemagPeriodicityIR::Open,
            image_counts: None,
        });
        let cell_count = plan.initial_magnetization.len();
        let (
            expected_m,
            expected_h_ex,
            _expected_h_demag,
            expected_h_ext,
            _expected_h_ani,
            expected_h_eff,
            expected_report,
        ) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");
        let actual_h_ex = backend.copy_h_ex(cell_count).expect("copy H_ex");
        let actual_h_ext = backend.copy_h_ext(cell_count).expect("copy H_ext");
        let actual_h_eff = backend.copy_h_eff(cell_count).expect("copy H_eff");

        assert_vector_field_close("periodic_exchange.m", &actual_m, &expected_m, 5e-6, 1e-8);
        assert_vector_field_close(
            "periodic_exchange.H_ex",
            &actual_h_ex,
            &expected_h_ex,
            5e-5,
            5e-2,
        );
        assert_vector_field_close(
            "periodic_exchange.H_ext",
            &actual_h_ext,
            &expected_h_ext,
            1e-12,
            1e-12,
        );
        assert_vector_field_close(
            "periodic_exchange.H_eff",
            &actual_h_eff,
            &expected_h_eff,
            5e-5,
            5e-2,
        );
        assert_scalar_close(
            "periodic_exchange.exchange_energy",
            stats.e_ex,
            expected_report.exchange_energy_joules,
            5e-5,
            1e-21,
        );
    }

    #[test]
    fn native_fdm_relaxation_disables_precession_when_cuda_is_available() {
        if !is_cuda_available() {
            eprintln!(
                "skipping native CUDA FDM relaxation test: CUDA backend is not available on this host"
            );
            return;
        }

        let plan = make_relaxation_precession_test_plan();
        let cell_count = plan.initial_magnetization.len();
        let (expected_m, _, _, _, _, _, expected_report) = cpu_reference_single_step(&plan);

        let mut backend = NativeFdmBackend::create(&plan).expect("native fdm create");
        let stats = backend
            .step(plan.fixed_timestep.expect("fixed dt"))
            .expect("native fdm step");
        let actual_m = backend.copy_m(cell_count).expect("copy m");

        assert_vector_field_close("relax.m", &actual_m, &expected_m, 5e-6, 1e-10);
        assert!(
            actual_m[0][1].abs() <= 1e-10,
            "relaxation should not precess into y, got {:?}",
            actual_m[0]
        );
        assert!(
            actual_m[0][2] > 0.0,
            "relaxation should move toward +z field, got {:?}",
            actual_m[0]
        );
        assert_scalar_close(
            "relax.max_rhs",
            stats.max_dm_dt,
            expected_report.max_rhs_amplitude,
            5e-6,
            1e-10,
        );
    }
}

#[cfg(test)]
mod exact_metric_contract_tests {
    use super::{
        ensure_cuda_slonczewski_supported, reject_cuda_multilayer_containment,
        validate_multilayer_stage_telemetry, validate_native_step_metrics,
    };

    fn containment_layer(name: &str, z: f64) -> fullmag_ir::FdmLayerPlanIR {
        fullmag_ir::FdmLayerPlanIR {
            rotated_interfacial_dmi: None,
            magnet_name: name.to_string(),
            layer_id: format!("layer:{name}"),
            object_id: name.to_string(),
            native_grid: [2, 2, 1],
            native_cell_size: [2e-9, 2e-9, 1e-9],
            native_origin: [-2e-9, -2e-9, z],
            native_active_mask: None,
            native_region_mask: None,
            native_region_legend: None,
            initial_magnetization: vec![[1.0, 0.0, 0.0]; 4],
            material: fullmag_ir::FdmMaterialIR::default(),
            convolution_grid: [2, 2, 1],
            convolution_cell_size: [2e-9, 2e-9, 1e-9],
            convolution_origin: [-2e-9, -2e-9, z],
            transfer_kind: "identity".to_string(),
        }
    }

    #[test]
    fn cuda_multilayer_containment_guard_runs_without_cuda_or_allocation() {
        let legal = vec![
            containment_layer("free", 0.0),
            containment_layer("ref", 3e-9),
        ];
        reject_cuda_multilayer_containment(false, "two_d_stack", &legal)
            .expect("inactive demag does not activate containment");
        reject_cuda_multilayer_containment(true, "three_d", &legal)
            .expect("three_d identity stack remains legal");
        reject_cuda_multilayer_containment(true, "two_d_stack", &legal)
            .expect("two_d_stack with nz=1 is now admitted");

        let mut push_pull = legal.clone();
        push_pull[1].transfer_kind = "push_pull".to_string();
        push_pull[1].native_origin[0] += 0.5e-9;
        reject_cuda_multilayer_containment(true, "three_d", &push_pull)
            .expect("open-boundary volume-weighted push_pull is now admitted");

        let mut heterogeneous_hz = legal.clone();
        heterogeneous_hz[1].native_cell_size[2] = 2e-9;
        reject_cuda_multilayer_containment(true, "two_d_stack", &heterogeneous_hz)
            .expect("two_d_stack unequal native h_z is now admitted");

        let mut xy_offset = legal.clone();
        xy_offset[1].native_origin[0] += 2e-9;
        reject_cuda_multilayer_containment(true, "three_d", &xy_offset)
            .expect("XY offset is now admitted");

        let mut invalid_two_d = legal.clone();
        invalid_two_d[0].native_grid[2] = 2;
        let two_d = reject_cuda_multilayer_containment(true, "two_d_stack", &invalid_two_d)
            .expect_err("two_d_stack with nz>1 must fail before CUDA interaction");
        assert!(two_d
            .message
            .contains("fdm_cuda_multilayer_two_d_stack_unqualified"));

        let mut bad_transfer = legal;
        bad_transfer[1].transfer_kind = "unsupported_transfer".to_string();
        let bad_transfer = reject_cuda_multilayer_containment(true, "three_d", &bad_transfer)
            .expect_err("unknown transfer_kind must fail before CUDA interaction");
        assert!(bad_transfer
            .message
            .contains("fdm_cuda_multilayer_push_pull_unqualified"));
    }

    #[test]
    fn canonical_slonczewski_requires_stack_normal_and_target_mask_before_native_cuda_construction()
    {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        plan.current_density = Some([0.0, 0.0, 7.0e11]);
        plan.stt_degree = Some(0.6);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.7);
        plan.slonczewski_stack_normal = Some([0.0, 0.0, 1.0]);

        let error = ensure_cuda_slonczewski_supported(&plan)
            .expect_err("canonical Slonczewski must fail closed without its target contract");
        assert!(error.message.contains("slonczewski.fullmag.v2"));
        assert!(error.message.contains("CUDA"));
        assert!(error.message.contains("target mask"));
    }

    #[test]
    fn canonical_slonczewski_with_complete_target_contract_reaches_native_descriptor() {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        plan.initial_magnetization = vec![[1.0, 0.0, 0.0]];
        plan.slonczewski_formula_version = Some("slonczewski.fullmag.v2".to_string());
        plan.current_density = Some([0.0, 0.0, 7.0e11]);
        plan.stt_degree = Some(0.6);
        plan.stt_spin_polarization = Some([0.0, 0.0, 1.0]);
        plan.stt_lambda = Some(1.7);
        plan.slonczewski_stack_normal = Some([0.0, 0.0, 1.0]);
        plan.slonczewski_active_mask = Some(vec![true]);

        ensure_cuda_slonczewski_supported(&plan)
            .expect("complete canonical Slonczewski target contract should be accepted");
    }

    #[test]
    fn fdm_native_exact_torque_value_is_independent_of_rhs_norm() {
        let metrics = validate_native_step_metrics(7.0, 13.0).expect("valid native metrics");

        assert_eq!(metrics.max_torque_apm, 7.0);
        assert_eq!(metrics.max_rhs_norm_per_s, 13.0);
    }

    #[test]
    fn fdm_native_exact_zero_torque_is_not_replaced_by_nonzero_rhs() {
        let metrics = validate_native_step_metrics(0.0, 13.0).expect("valid native metrics");

        assert_eq!(metrics.max_torque_apm, 0.0);
        assert_eq!(metrics.max_rhs_norm_per_s, 13.0);
    }

    #[test]
    fn fdm_native_rejects_nonfinite_or_negative_metrics() {
        for (torque, rhs) in [
            (f64::NAN, 1.0),
            (f64::INFINITY, 1.0),
            (-1.0, 1.0),
            (1.0, f64::NAN),
            (1.0, f64::INFINITY),
            (1.0, -1.0),
        ] {
            assert!(validate_native_step_metrics(torque, rhs).is_err());
        }
    }

    #[test]
    fn d07_l3_stage_telemetry_requires_exact_counts() {
        let telemetry =
            validate_multilayer_stage_telemetry(3, 1, 3, 3, 9).expect("exact L=3 D-07 telemetry");

        assert_eq!(telemetry.layer_count, 3);
        assert_eq!(telemetry.refresh_count, 1);
        assert_eq!(telemetry.forward_fft_count, 3);
        assert_eq!(telemetry.inverse_fft_count, 3);
        assert_eq!(telemetry.pair_accumulation_count, 9);
    }

    #[test]
    fn d07_stage_telemetry_fails_closed_when_counters_are_absent() {
        let error = validate_multilayer_stage_telemetry(3, 0, 0, 0, 0)
            .expect_err("absent D-07 counters must not become recorded provenance");

        assert!(error.message.contains("not_recorded"));
    }

    #[test]
    fn d07_stage_telemetry_rejects_inexact_stage_counts() {
        let error = validate_multilayer_stage_telemetry(3, 1, 3, 2, 9)
            .expect_err("inexact D-07 counters must fail closed");

        assert!(error.message.contains("counter_mismatch"));
    }

    #[test]
    fn fdm_native_preserves_exact_torque_instead_of_reconstructing_from_rhs() {
        let source = include_str!("native.rs");
        let production_source = source
            .split("#[cfg(test)]\nmod exact_metric_contract_tests")
            .next()
            .expect("production source prefix");

        assert!(
            production_source.contains("max_torque_Apm: native_metrics.max_torque_apm"),
            "native CUDA stats must map the exact native torque directly"
        );
        assert!(
            production_source.contains("max_rhs_norm_per_s: native_metrics.max_rhs_norm_per_s"),
            "native CUDA stats must publish the RHS norm as a separate observable"
        );
        assert!(
            !production_source.contains("approximate_max_torque("),
            "native CUDA stats must never reconstruct equilibrium torque from RHS"
        );
    }

    #[test]
    fn dynamic_native_stats_map_the_same_energy_components_as_snapshot_stats() {
        let source = include_str!("native.rs");
        let production_source = source
            .split("#[cfg(test)]\nmod exact_metric_contract_tests")
            .next()
            .expect("production source prefix");
        let dynamic_stats = source
            .split("pub fn step_interruptible")
            .nth(1)
            .and_then(|source| source.split("pub fn refresh_multilayer_demag").next())
            .expect("dynamic native stats implementation");

        assert!(
            dynamic_stats
                .contains("e_ani: stats.anisotropy_energy_joules + stats.cubic_energy_joules"),
            "dynamic native stats must include cubic anisotropy in e_ani"
        );
        assert!(
            dynamic_stats.contains("e_dmi,") && dynamic_stats.contains("e_rotated_dmi,"),
            "dynamic native stats must map the native DMI energy"
        );
        assert!(
            production_source.contains("rotated_dmi_only: bool"),
            "the native wrapper must remember when aggregate DMI is exactly rotated DMI"
        );
        assert!(
            dynamic_stats.contains(
                "let (e_dmi, e_rotated_dmi) = self.split_dmi_energy(stats.dmi_energy_joules)"
            ),
            "dynamic native stats must expose exact rotated-only energy"
        );
        let average_stats = source
            .split("pub fn apply_average_m_to_step_stats(")
            .nth(1)
            .and_then(|source| source.split("    /// Execute one time step.").next())
            .expect("native average-m helper");
        assert!(
            average_stats.contains("apply_average_m_to_step_stats_with_active_mask"),
            "native average-m helper must publish averaged magnetization components"
        );
        assert!(
            average_stats
                .contains("stats.per_object_scalars = single_object_scalars(\"free\", stats)"),
            "native average-m helper must refresh object-scoped telemetry"
        );
    }
}


#[cfg(test)]
mod centered_pairwise_stage_telemetry_tests {
    use super::*;
    #[test]
    fn centered_pairwise_reports_batched_layer_fft_counts() {
        let telemetry = validate_multilayer_stage_telemetry_impl(2, 1, 2, 2, 4, true).unwrap();
        assert_eq!(telemetry.execution_engine, "cuda_native_multilayer_demag_v2_centered_pairwise");
        assert!(validate_multilayer_stage_telemetry_impl(2, 1, 4, 4, 4, true).is_err());
        assert!(validate_multilayer_stage_telemetry_impl(2, 1, 2, 1, 4, true).is_err());
        assert!(validate_multilayer_stage_telemetry(2, 1, 4, 4, 4).is_err());
    }

    #[test]
    fn detects_contiguous_active_magnetic_z_slab() {
        let cells = [4u32, 4, 7];
        let plane = 16usize;
        let mut active = vec![false; plane * 7];
        for idx in (5 * plane)..(7 * plane) {
            active[idx] = true;
        }
        assert_eq!(
            detect_active_demag_z_slab(
                cells,
                Some(&active),
                None,
                8.0e5,
                false,
                false,
                false,
                None,
                false,
            ),
            Some((5, 2))
        );
        // Periodic or boundary-corrected plans fall back to full-grid demag.
        assert_eq!(
            detect_active_demag_z_slab(
                cells,
                Some(&active),
                None,
                8.0e5,
                false,
                false,
                true,
                None,
                false,
            ),
            None
        );
        assert_eq!(
            detect_active_demag_z_slab(
                cells,
                Some(&active),
                None,
                8.0e5,
                false,
                false,
                false,
                Some("volume"),
                false,
            ),
            None
        );
        // Single active magnetic layer resolves nz_span = 1 (2D thin-film path).
        let mut one_plane = vec![false; plane * 7];
        for idx in (3 * plane)..(4 * plane) {
            one_plane[idx] = true;
        }
        assert_eq!(
            detect_active_demag_z_slab(
                cells,
                Some(&one_plane),
                None,
                8.0e5,
                false,
                false,
                false,
                None,
                false,
            ),
            Some((3, 1))
        );
        // Ms=0 planes are also excluded even when active_mask is all true.
        let mut ms_field = vec![0.0f64; plane * 7];
        for idx in (5 * plane)..(7 * plane) {
            ms_field[idx] = 1.0e6;
        }
        assert_eq!(
            detect_active_demag_z_slab(
                cells,
                None,
                Some(&ms_field),
                8.0e5,
                false,
                false,
                false,
                None,
                false,
            ),
            Some((5, 2))
        );
    }
}

#[cfg(any(feature = "cuda", test))]
fn detect_active_demag_z_slab(
    cells: [u32; 3],
    active_mask: Option<&[bool]>,
    ms_field: Option<&[f64]>,
    ms_scalar: f64,
    periodic_x: bool,
    periodic_y: bool,
    periodic_z: bool,
    boundary_correction: Option<&str>,
    has_demag_boundary_corr: bool,
) -> Option<(u32, u32)> {
    let [nx, ny, nz] = cells;
    if nz <= 1
        || periodic_x
        || periodic_y
        || periodic_z
        || matches!(boundary_correction, Some("volume" | "full"))
        || has_demag_boundary_corr
        || (active_mask.is_none() && ms_field.is_none())
    {
        return None;
    }
    let plane_cells = (nx as usize).checked_mul(ny as usize)?;
    let total_cells = plane_cells.checked_mul(nz as usize)?;
    if active_mask.is_some_and(|mask| mask.len() != total_cells)
        || ms_field.is_some_and(|field| field.len() != total_cells)
    {
        return None;
    }
    let mut z_min = nz;
    let mut z_max = 0u32;
    let mut found = false;
    for z in 0..nz {
        let base = (z as usize) * plane_cells;
        let mut plane_active = false;
        for offset in 0..plane_cells {
            let idx = base + offset;
            if active_mask.is_some_and(|mask| !mask[idx]) {
                continue;
            }
            let ms = ms_field.map_or(ms_scalar, |field| field[idx]);
            if ms.is_finite() && ms > 0.0 {
                plane_active = true;
                break;
            }
        }
        if plane_active {
            if !found {
                z_min = z;
            }
            z_max = z;
            found = true;
        }
    }
    if !found {
        return None;
    }
    let nz_span = z_max - z_min + 1;
    (nz_span < nz).then_some((z_min, nz_span))
}
