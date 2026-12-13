//! Synchronous native ABI for the driven FEM orbit branch.

use std::{
    ffi::{c_int, c_void},
    panic::{catch_unwind, AssertUnwindSafe},
};

use fullmag_ir::{DrivenResponseParametersIR, NonlinearOrbitParametersIR};

use super::{ffi, NativeFemBackend, RunError};
use crate::driven_frc::{FrcFoldCertificate, FrcPointCertificate};

type OnPoint<'a> = dyn FnMut(FrcPointCertificate, &[f64]) -> Result<(), RunError> + 'a;

struct CallbackState<'call, 'closure> {
    on_point: &'call mut OnPoint<'closure>,
    error: Option<RunError>,
    frames_len: usize,
    harmonics: u32,
    output_phase_count: u32,
    phase_counts: (u64, u64),
    newton_rtol: f64,
    node_count: u64,
    anchors_rad_s: [f64; 2],
    arc_limits: std::ops::RangeInclusive<f64>,
    stop_frequency_rad_s: f64,
    increasing: bool,
    completed: bool,
    count: u64,
}

fn error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

unsafe extern "C" fn on_certified_frc_point(
    user: *mut c_void,
    point: *const ffi::fullmag_fem_driven_orbit_point_v1,
    frames: *const f64,
    count: u64,
) -> c_int {
    // All pointers belong to the synchronous call below. No slice or reference
    // created here may outlive this callback.
    let state = unsafe { &mut *user.cast::<CallbackState<'_, '_>>() };
    let accept = catch_unwind(AssertUnwindSafe(|| {
        let point =
            unsafe { point.as_ref() }.ok_or_else(|| error("Missing native FRC certificate"))?;
        if frames.is_null()
            || !frames.is_aligned()
            || count != state.frames_len as u64
            || point.abi_version != ffi::FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1
            || point.struct_size as usize != size_of::<ffi::fullmag_fem_driven_orbit_point_v1>()
            || point.node_count != state.node_count
            || point.output_phase_count != state.output_phase_count
            || state.completed
            || point.point_index != state.count
            || point.has_frequency_fold_bracket > 1
            || point.caller_may_complete != u32::from(state.count > 0)
            || (state.count < 2
                && point.angular_frequency_rad_s != state.anchors_rad_s[state.count as usize])
            || (state.count >= 2 && !state.arc_limits.contains(&point.accepted_arc_step))
            || point.harmonics != state.harmonics
            || (
                u64::from(point.phase_samples),
                u64::from(point.validation_samples),
            ) != state.phase_counts
            || !(0.0..=state.newton_rtol).contains(&point.projected_residual)
            || point.drive_scale != 1.0
            || !(point.cumulative_arclength >= 0.0 && point.cumulative_arclength.is_finite())
            || !(-1..=1).contains(&point.frequency_direction)
        {
            return Err(error(
                "Native FRC callback certificate or frame layout mismatch",
            ));
        }
        let frames = unsafe { std::slice::from_raw_parts(frames, state.frames_len) };
        let angular_frequency_rad_s = point.angular_frequency_rad_s;
        let point_kind = match point.point_kind {
            ffi::FULLMAG_FEM_DRIVEN_ORBIT_POINT_FIRST_FIXED_FREQUENCY => "first_fixed_frequency",
            ffi::FULLMAG_FEM_DRIVEN_ORBIT_POINT_SECOND_FIXED_FREQUENCY => "second_fixed_frequency",
            ffi::FULLMAG_FEM_DRIVEN_ORBIT_POINT_PALC_CORRECTOR => "palc_corrector",
            _ => return Err(error("Unknown native FRC point kind")),
        };
        let fold = if point.has_frequency_fold_bracket != 0 {
            Some(fold_certificate(point)?)
        } else {
            None
        };
        (state.on_point)(
            FrcPointCertificate {
                index: point.point_index,
                angular_frequency_rad_s,
                accepted_arc_step: point.accepted_arc_step,
                cumulative_arclength: point.cumulative_arclength,
                frequency_direction: point.frequency_direction,
                point_kind,
                fold,
                projected_residual: point.projected_residual,
                relative_llg_residual: point.relative_gilbert_residual,
                phase_samples: point.phase_samples,
                validation_samples: point.validation_samples,
            },
            frames,
        )?;
        state.count += 1;
        let crossed = if state.increasing {
            angular_frequency_rad_s >= state.stop_frequency_rad_s
        } else {
            angular_frequency_rad_s <= state.stop_frequency_rad_s
        };
        state.completed = point.caller_may_complete != 0 && crossed;
        Ok(c_int::from(state.completed))
    }));
    match accept {
        Ok(Ok(decision)) => decision,
        Ok(Err(failure)) => {
            state.error = Some(failure);
            ffi::FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_ERROR
        }
        Err(_) => {
            state.error = Some(error("Panic while publishing a certified FRC point"));
            ffi::FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_ERROR
        }
    }
}

fn fold_certificate(
    point: &ffi::fullmag_fem_driven_orbit_point_v1,
) -> Result<FrcFoldCertificate, RunError> {
    let kind = match point.fold_kind {
        ffi::FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MAXIMUM => "maximum_frequency",
        ffi::FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MINIMUM => "minimum_frequency",
        _ => return Err(error("Unknown native FRC fold kind")),
    };
    if point.fold_right_point_index != point.point_index
        || point.point_index.checked_sub(1) != Some(point.fold_turning_point_index)
        || point.point_index.checked_sub(2) != Some(point.fold_left_point_index)
        || !(point.fold_arclength_lower >= 0.0
            && point.fold_arclength_lower < point.fold_arclength_upper
            && point.fold_arclength_upper.is_finite())
        || !(point.fold_frequency_lower_rad_s > 0.0
            && point.fold_frequency_lower_rad_s <= point.fold_frequency_upper_rad_s
            && point.fold_frequency_upper_rad_s.is_finite())
    {
        return Err(error("Invalid native FRC fold bracket"));
    }
    Ok(FrcFoldCertificate {
        kind,
        point_indices: [
            point.fold_left_point_index,
            point.fold_turning_point_index,
            point.fold_right_point_index,
        ],
        arclength_bounds: [point.fold_arclength_lower, point.fold_arclength_upper],
        frequency_envelope_hz: [
            point.fold_frequency_lower_rad_s / std::f64::consts::TAU,
            point.fold_frequency_upper_rad_s / std::f64::consts::TAU,
        ],
    })
}

pub(crate) struct DrivenFrcTraceResult {
    pub completed: bool,
    pub gpu_receipt: Option<ffi::fullmag_fem_nonlinear_gpu_receipt_v1>,
    pub gpu_poisson_receipt: Option<ffi::fullmag_fem_nonlinear_gpu_poisson_v1>,
}

impl NativeFemBackend {
    pub(crate) fn orbit_magnetic_node_mask(&self) -> &[bool] {
        &self.magnetic_node_mask
    }

    /// Returns true on a certified stop-frequency crossing and false on cancellation.
    pub(crate) fn trace_driven_frc(
        &mut self,
        orbit: &NonlinearOrbitParametersIR,
        drive: &DrivenResponseParametersIR,
        node_count: usize,
        drive_quadratures_a_per_m: [[f64; 3]; 2],
        physics_fingerprint: [u8; 32],
        callback: &mut OnPoint<'_>,
    ) -> Result<DrivenFrcTraceResult, RunError> {
        if node_count == 0 || node_count != self.magnetic_node_mask.len() {
            return Err(error(
                "Driven LLG FRC requires a matching native FEM field carrier",
            ));
        }
        let frames_len = node_count
            .checked_mul(3)
            .and_then(|width| width.checked_mul(orbit.output_phase_count as usize))
            .filter(|&n| n <= isize::MAX as usize / size_of::<f64>())
            .ok_or_else(|| error("Driven orbit phase dimensions exceed the native ABI"))?;
        let start = std::f64::consts::TAU * drive.frequency_start_hz;
        let stop = std::f64::consts::TAU * drive.frequency_stop_hz;
        let policy = &drive.continuation;
        let offset = (0.1 * (stop - start).abs()).min(0.1 * (start * policy.initial_arc_step));
        let second = start + offset.copysign(stop - start);
        if !(start.is_finite() && stop.is_finite() && second.is_finite()) || start == stop {
            return Err(error(
                "Driven FRC requires representably distinct angular frequencies",
            ));
        }
        let request = ffi::fullmag_fem_driven_orbit_request_v1 {
            abi_version: ffi::FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1,
            struct_size: size_of::<ffi::fullmag_fem_driven_orbit_request_v1>() as u32,
            harmonics: orbit.harmonics,
            phase_samples: orbit.phase_samples.unwrap_or_default(),
            validation_samples: orbit.validation_samples.unwrap_or_default(),
            output_phase_count: orbit.output_phase_count,
            max_newton_iterations: policy.max_newton_iterations,
            drive_ramp_steps: 16,
            max_branch_steps: policy.max_steps,
            node_count: node_count as u64,
            newton_rtol: policy.newton_rtol,
            llg_residual_rtol: orbit.llg_residual_rtol,
            drive_cos_a_per_m_xyz: drive_quadratures_a_per_m[0],
            drive_sin_a_per_m_xyz: drive_quadratures_a_per_m[1],
            first_frequency_rad_s: start,
            second_frequency_rad_s: if second == start { stop } else { second },
            initial_arc_step: policy.initial_arc_step,
            min_arc_step: policy.min_arc_step,
            max_arc_step: policy.max_arc_step,
            physics_fingerprint,
        };
        let mut state = CallbackState {
            on_point: callback,
            error: None,
            frames_len,
            harmonics: orbit.harmonics,
            output_phase_count: orbit.output_phase_count,
            phase_counts: orbit.resolved_phase_counts(),
            newton_rtol: policy.newton_rtol,
            node_count: node_count as u64,
            anchors_rad_s: [
                request.first_frequency_rad_s,
                request.second_frequency_rad_s,
            ],
            arc_limits: policy.min_arc_step..=policy.max_arc_step,
            stop_frequency_rad_s: stop,
            increasing: stop > start,
            completed: false,
            count: 0,
        };
        let mut summary = ffi::fullmag_fem_driven_orbit_summary_v1::default();
        let mut gpu_receipt = ffi::fullmag_fem_nonlinear_gpu_receipt_v1::default();
        let mut gpu_poisson_receipt = ffi::fullmag_fem_nonlinear_gpu_poisson_v1::default();
        // Native invokes the callback serially and never retains these pointers.
        let status = unsafe {
            if self.is_gpu_device {
                ffi::fullmag_fem_backend_trace_driven_orbit_gpu_v2(
                    self.handle,
                    &request,
                    Some(on_certified_frc_point),
                    (&mut state as *mut CallbackState<'_, '_>).cast(),
                    &mut summary,
                    &mut gpu_receipt,
                    &mut gpu_poisson_receipt,
                )
            } else {
                ffi::fullmag_fem_backend_trace_driven_orbit_v1(
                    self.handle,
                    &request,
                    Some(on_certified_frc_point),
                    (&mut state as *mut CallbackState<'_, '_>).cast(),
                    &mut summary,
                )
            }
        };
        if let Some(failure) = state.error {
            return Err(failure);
        }
        if status == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Ok(DrivenFrcTraceResult {
                completed: false,
                gpu_receipt: None,
                gpu_poisson_receipt: None,
            });
        }
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native driven FRC continuation failed"));
        }
        if !state.completed
            || summary.abi_version != ffi::FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1
            || summary.struct_size as usize != size_of::<ffi::fullmag_fem_driven_orbit_summary_v1>()
            || summary.branch_status != ffi::FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_COMPLETED
            || summary.accepted_point_count != state.count
        {
            return Err(error(
                "Native FRC ended without a certified stop-frequency crossing",
            ));
        }
        Ok(DrivenFrcTraceResult {
            completed: true,
            gpu_receipt: self.is_gpu_device.then_some(gpu_receipt),
            gpu_poisson_receipt: self.is_gpu_device.then_some(gpu_poisson_receipt),
        })
    }
}
