//! Synchronous FEM CPU interface for autonomous, signed-current LLGS orbits.

use std::{
    ffi::{c_int, c_void},
    panic::{catch_unwind, AssertUnwindSafe},
};

use fullmag_ir::NonlinearOrbitParametersIR;

use super::{ffi, NativeFemBackend, RunError};
use crate::autonomous_orbit::AutonomousPoint;

type Request = ffi::fullmag_fem_autonomous_orbit_request_v1;
type Point = ffi::fullmag_fem_autonomous_orbit_point_v1;
type Summary = ffi::fullmag_fem_autonomous_orbit_summary_v1;
type OnPoint<'a> = dyn FnMut(AutonomousPoint, &[f64]) -> Result<(), RunError> + 'a;

fn error(message: impl Into<String>) -> RunError {
    RunError {
        message: message.into(),
    }
}

fn make_request(
    orbit: &NonlinearOrbitParametersIR,
    reference: &[[f64; 3]],
    first: &[[f64; 3]],
    second: Option<&[[f64; 3]]>,
    physics: [u8; 32],
) -> Result<Request, RunError> {
    orbit.validate().map_err(|why| error(why.join("\n")))?;
    let auto = orbit
        .auto_oscillator
        .as_deref()
        .ok_or_else(|| error("Missing autonomous LLGS current parameters"))?;
    let policy = auto.continuation.as_ref();
    let nodes = reference.len();
    let samples = nodes
        .checked_mul(orbit.output_phase_count as usize)
        .filter(|&n| n > 0 && n <= isize::MAX as usize / size_of::<[f64; 3]>())
        .ok_or_else(|| error("Autonomous LLGS orbit dimensions exceed the native ABI"))?;
    if policy.is_some() != second.is_some()
        || first.len() != samples
        || second.is_some_and(|s| s.len() != samples)
        || physics == [0; 32]
    {
        return Err(error(
            "Invalid autonomous LLGS seeds or fixed-physics fingerprint",
        ));
    }
    let (phases, validation) = orbit.resolved_phase_counts();
    Ok(Request {
        abi_version: ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1,
        struct_size: size_of::<Request>() as u32,
        precision: ffi::fullmag_fem_precision::FULLMAG_FEM_PRECISION_DOUBLE as u32,
        harmonics: orbit.harmonics,
        seed_phase_count: orbit.output_phase_count,
        phase_samples: phases as u32,
        validation_samples: validation as u32,
        output_phase_count: orbit.output_phase_count,
        max_iterations: policy.map_or(100, |p| p.max_newton_iterations),
        max_branch_steps: policy.map_or(0, |p| p.max_steps),
        node_count: nodes as u64,
        reference_m_xyz: reference.as_ptr().cast(),
        reference_len: 3 * nodes as u64,
        first_seed_m_xyz: first.as_ptr().cast(),
        first_seed_len: 3 * samples as u64,
        second_seed_m_xyz: second.map_or(std::ptr::null(), |s| s.as_ptr().cast()),
        second_seed_len: second.map_or(0, |s| 3 * s.len() as u64),
        first_current_density_a_per_m2: auto.current_density_a_per_m2,
        first_frequency_seed_rad_s: orbit.frequency_seed_rad_s,
        second_current_density_a_per_m2: auto.second_current_density_a_per_m2.unwrap_or_default(),
        second_frequency_seed_rad_s: auto.second_frequency_seed_rad_s.unwrap_or_default(),
        newton_rtol: policy.map_or(1e-10, |p| p.newton_rtol),
        llgs_residual_rtol: orbit.llg_residual_rtol,
        power_balance_rtol: auto.power_balance_rtol,
        initial_arc_step: policy.map_or(0., |p| p.initial_arc_step),
        min_arc_step: policy.map_or(0., |p| p.min_arc_step),
        max_arc_step: policy.map_or(0., |p| p.max_arc_step),
        physics_fingerprint_sha256: physics,
    })
}

#[derive(Default)]
struct History {
    count: u64,
    retries: u64,
    last: Option<Point>,
}

fn expected_points(request: &Request) -> u64 {
    if request.max_branch_steps == 0 {
        1
    } else {
        u64::from(request.max_branch_steps) + 2
    }
}

impl History {
    fn validate(&self, r: &Request, active: u64, p: &Point) -> Result<&'static str, RunError> {
        if self.count >= expected_points(r)
            || p.point_index != self.count
            || p.abi_version != ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1
            || p.struct_size as usize != size_of::<Point>()
            || p.reserved0 != 0
            || p.node_count != r.node_count
            || p.active_spin_count != active
            || active == 0
            || p.harmonics != r.harmonics
            || p.phase_samples != r.phase_samples
            || p.validation_samples != r.validation_samples
            || p.output_phase_count != r.output_phase_count
            || p.fundamental_period_verified != 1
            || p.accepted_palc_step != self.count.saturating_sub(1)
            || p.retry_count.checked_add(1) != Some(p.attempt_count)
            || self.retries.checked_add(p.retry_count).is_none()
        {
            return Err(error(
                "Inconsistent autonomous orbit identity, phase grid, or retry count",
            ));
        }
        let omega = p.angular_frequency_rad_s;
        let j = p.current_density_a_per_m2;
        let branch = r.max_branch_steps != 0;
        let scale = r
            .first_current_density_a_per_m2
            .abs()
            .max(r.second_current_density_a_per_m2.abs());
        let tangent_tolerance = r.llgs_residual_rtol.clamp(128. * f64::EPSILON, 1e-10);
        if !(omega > 0.
            && omega.is_finite()
            && (std::f64::consts::TAU / omega).is_finite()
            && omega / std::f64::consts::TAU > 0.
            && j != 0.
            && j.is_finite()
            && j.signum() == r.first_current_density_a_per_m2.signum()
            && p.current_scale_a_per_m2 == scale
            && p.frequency_scale_rad_s > 0.
            && p.frequency_scale_rad_s.is_finite())
            || !(0.0..=r.newton_rtol).contains(&p.projected_residual)
            || !(0.0..=r.llgs_residual_rtol).contains(&p.relative_llgs_residual)
            || !(0.0..=tangent_tolerance).contains(&p.maximum_relative_tangency_tau)
        {
            return Err(error(
                "Uncertified full LLGS residual, torque tangency, frequency, or signed current",
            ));
        }
        let loss = -p.gilbert_work_power_w;
        let gain = p.current_work_power_w;
        let imbalance = (gain - loss).abs() / gain.max(loss);
        if !(loss > 0.
            && loss.is_finite()
            && gain > 0.
            && gain.is_finite()
            && (0.0..=r.power_balance_rtol).contains(&p.relative_power_imbalance)
            && imbalance <= r.power_balance_rtol
            && (imbalance - p.relative_power_imbalance).abs() <= 64. * f64::EPSILON)
        {
            return Err(error(
                "Autonomous LLGS orbit has inconsistent current and Gilbert power",
            ));
        }
        let (kind, name) = match self.count {
            0 if !branch => (
                ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT,
                "single_fixed_current",
            ),
            0 => (
                ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR,
                "first_current_anchor",
            ),
            1 => (
                ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR,
                "second_current_anchor",
            ),
            _ => (
                ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR,
                "palc_corrector",
            ),
        };
        let arc = p.accepted_arc_step;
        let length = p.cumulative_arclength;
        let anchor_valid = match self.count {
            0 => {
                j == r.first_current_density_a_per_m2
                    && p.retry_count == 0
                    && arc == 0.
                    && length == 0.
                    && p.current_direction == 0
                    && if branch {
                        p.frequency_scale_rad_s >= omega
                    } else {
                        p.frequency_scale_rad_s == omega
                    }
            }
            1 => {
                j == r.second_current_density_a_per_m2
                    && p.retry_count == 0
                    && self.last.is_some_and(|prev| {
                        p.frequency_scale_rad_s == prev.angular_frequency_rad_s.max(omega)
                    })
            }
            _ => (r.min_arc_step..=r.max_arc_step).contains(&arc),
        };
        if !anchor_valid || kind != p.point_kind || !length.is_finite() || !arc.is_finite() {
            return Err(error(
                "Autonomous LLGS branch changed a fixed-current anchor or PALC control",
            ));
        }
        if let Some(prev) = self.last {
            let direction = if j > prev.current_density_a_per_m2 {
                1
            } else if j < prev.current_density_a_per_m2 {
                -1
            } else {
                0
            };
            if p.frequency_scale_rad_s != prev.frequency_scale_rad_s
                || direction != p.current_direction
                || arc <= 0.
                || length <= prev.cumulative_arclength
                || length != prev.cumulative_arclength + arc
            {
                return Err(error(
                    "Autonomous LLGS branch has an inconsistent signed PALC history",
                ));
            }
        }
        Ok(name)
    }

    fn record(&mut self, point: Point) {
        self.last = Some(point);
        self.retries += point.retry_count;
        self.count += 1;
    }

    fn completed(&self, r: &Request, s: &Summary) -> bool {
        s.abi_version == ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1
            && s.struct_size as usize == size_of::<Summary>()
            && s.reserved == 0
            && s.has_certified_point == 1
            && s.branch_status == ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED
            && s.last_solver_status == ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_SUCCESS
            && s.accepted_point_count == self.count
            && self.count == expected_points(r)
            && s.accepted_palc_step_count == u64::from(r.max_branch_steps)
            && s.retry_count == self.retries
            && s.next_arc_step.is_finite()
            && s.next_arc_step >= 0.
            && self.last.is_some_and(|p| {
                s.last_angular_frequency_rad_s == p.angular_frequency_rad_s
                    && s.last_current_density_a_per_m2 == p.current_density_a_per_m2
                    && s.last_accepted_arc_step == p.accepted_arc_step
                    && s.cumulative_arclength == p.cumulative_arclength
            })
    }
}

struct CallbackState<'a, 'b> {
    request: &'a Request,
    active: u64,
    history: History,
    publish: &'a mut OnPoint<'b>,
    error: Option<RunError>,
}

unsafe extern "C" fn on_point(
    user: *mut c_void,
    raw: *const Point,
    frames: *const f64,
    len: u64,
) -> c_int {
    let ptr = user.cast::<CallbackState<'_, '_>>();
    if ptr.is_null() || !ptr.is_aligned() {
        return ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR;
    }
    // SAFETY: the trace borrows this state exclusively and invokes us
    // synchronously. None of the three buffers escapes the callback.
    let state = unsafe { &mut *ptr };
    if state.error.is_some() {
        return ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR;
    }
    let accept = catch_unwind(AssertUnwindSafe(|| {
        if frames.is_null()
            || !frames.is_aligned()
            || len != state.request.first_seed_len
            || raw.is_null()
            || !raw.is_aligned()
        {
            return Err(error("Invalid native autonomous orbit callback buffer"));
        }
        let p = unsafe { *raw };
        let name = state.history.validate(state.request, state.active, &p)?;
        let samples = unsafe { std::slice::from_raw_parts(frames, len as usize) };
        (state.publish)(
            AutonomousPoint {
                index: p.point_index,
                point_kind: name,
                accepted_palc_step: p.accepted_palc_step,
                angular_frequency_rad_s: p.angular_frequency_rad_s,
                current_density_a_per_m2: p.current_density_a_per_m2,
                current_direction: p.current_direction,
                accepted_arc_step: p.accepted_arc_step,
                cumulative_arclength: p.cumulative_arclength,
                attempt_count: p.attempt_count,
                retry_count: p.retry_count,
                frequency_scale_rad_s: p.frequency_scale_rad_s,
                current_scale_a_per_m2: p.current_scale_a_per_m2,
                relative_llgs_residual: p.relative_llgs_residual,
                projected_residual: p.projected_residual,
                maximum_relative_tangency_tau: p.maximum_relative_tangency_tau,
                gilbert_work_power_w: p.gilbert_work_power_w,
                current_work_power_w: p.current_work_power_w,
                relative_power_imbalance: p.relative_power_imbalance,
                fundamental_period_verified: true,
                phase_samples: p.phase_samples,
                validation_samples: p.validation_samples,
            },
            samples,
        )?;
        state.history.record(p);
        Ok(())
    }));
    match accept {
        Ok(Ok(())) => return ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE,
        Ok(Err(failure)) => state.error = Some(failure),
        Err(_) => state.error = Some(error("Panic while publishing a certified autonomous orbit")),
    }
    ffi::FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_ERROR
}

impl NativeFemBackend {
    pub(crate) fn trace_autonomous_orbit(
        &mut self,
        orbit: &NonlinearOrbitParametersIR,
        reference: &[[f64; 3]],
        first: &[[f64; 3]],
        second: Option<&[[f64; 3]]>,
        physics: [u8; 32],
        publish: &mut OnPoint<'_>,
    ) -> Result<bool, RunError> {
        let active = self.magnetic_node_mask.iter().filter(|&&m| m).count();
        if self.is_gpu_device || active == 0 || self.magnetic_node_mask.len() != reference.len() {
            return Err(error("Autonomous LLGS needs a magnetic FEM CPU carrier"));
        }
        let request = make_request(orbit, reference, first, second, physics)?;
        let mut state = CallbackState {
            request: &request,
            active: active as u64,
            history: History::default(),
            publish,
            error: None,
        };
        let mut summary = Summary::default();
        // SAFETY: reference, both seeds, the request and callback state
        // live through the synchronous C call. No thread retains them.
        let status = unsafe {
            ffi::fullmag_fem_backend_trace_autonomous_orbit_v1(
                self.handle,
                &request,
                Some(on_point),
                (&mut state as *mut CallbackState<'_, '_>).cast(),
                &mut summary,
            )
        };
        if let Some(failure) = state.error {
            return Err(failure);
        }
        if status == ffi::FULLMAG_FEM_ERR_INTERRUPTED {
            return Ok(false);
        }
        if status != ffi::FULLMAG_FEM_OK {
            return Err(self.last_error_or("Native autonomous LLGS solve failed"));
        }
        if !state.history.completed(&request, &summary) {
            return Err(error(
                "Autonomous LLGS summary does not match the certified branch",
            ));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::ffi::*;
    use super::*;
    use fullmag_ir::{
        AutoOscillatorParametersIR, NonlinearOrbitRegimeIR, PalcContinuationPolicyIR,
    };

    fn test_request() -> Request {
        let mut orbit = super::super::nonlinear_orbit::test_orbit_parameters();
        orbit.action_target_j_s = None;
        orbit.regime = NonlinearOrbitRegimeIR::AutoOscillator;
        let params = AutoOscillatorParametersIR {
            current_density_a_per_m2: -1.0e10,
            power_balance_rtol: 1e-8,
            second_current_density_a_per_m2: Some(-1.1e10),
            second_seed_angle_rad: Some(0.28),
            second_frequency_seed_rad_s: Some(4.4e8),
            continuation: Some(PalcContinuationPolicyIR {
                max_steps: 1,
                ..Default::default()
            }),
        };
        orbit.auto_oscillator = Some(Box::new(params));
        let reference = [[0., 0., 1.], [0.; 3]];
        let first = reference.repeat(16);
        let second = first.clone();
        let mut req = make_request(&orbit, &reference, &first, Some(&second), [1; 32]).unwrap();
        // Validation below consumes only scalar metadata.
        req.reference_m_xyz = std::ptr::null();
        req.first_seed_m_xyz = std::ptr::null();
        req.second_seed_m_xyz = std::ptr::null();
        req
    }

    fn anchors(req: &Request) -> [Point; 3] {
        let first = Point {
            abi_version: FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1,
            struct_size: size_of::<Point>() as u32,
            point_kind: FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR,
            harmonics: req.harmonics,
            phase_samples: req.phase_samples,
            validation_samples: req.validation_samples,
            output_phase_count: req.output_phase_count,
            node_count: req.node_count,
            active_spin_count: 1,
            fundamental_period_verified: 1,
            attempt_count: 1,
            angular_frequency_rad_s: 4.0e8,
            frequency_scale_rad_s: 4.4e8,
            current_density_a_per_m2: -1.0e10,
            current_scale_a_per_m2: 1.1e10,
            relative_llgs_residual: 1e-11,
            maximum_relative_tangency_tau: 1e-16,
            gilbert_work_power_w: -1e-14,
            current_work_power_w: 1e-14,
            ..Default::default()
        };
        let second = Point {
            point_kind: FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR,
            point_index: 1,
            current_direction: -1,
            angular_frequency_rad_s: 4.4e8,
            current_density_a_per_m2: -1.1e10,
            accepted_arc_step: 0.14,
            cumulative_arclength: 0.14,
            ..first
        };
        let third = Point {
            point_kind: FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR,
            point_index: 2,
            accepted_palc_step: 1,
            current_direction: 1,
            current_density_a_per_m2: -1.099e10,
            accepted_arc_step: 0.01,
            cumulative_arclength: 0.14 + 0.01,
            ..second
        };
        [first, second, third]
    }

    #[test]
    fn rejects_radial_torque_and_false_power_even_with_small_projected_defect() {
        let req = test_request();
        let [first, ..] = anchors(&req);
        let history = History::default();
        assert!(history.validate(&req, 1, &first).is_ok());
        for corrupt in [
            Point {
                maximum_relative_tangency_tau: 1e-7,
                ..first
            },
            Point {
                maximum_relative_tangency_tau: f64::NAN,
                ..first
            },
            Point {
                relative_llgs_residual: 1e-3,
                ..first
            },
            Point {
                projected_residual: -1e-8,
                ..first
            },
            Point {
                current_work_power_w: 1e-15,
                ..first
            },
            Point {
                current_work_power_w: -1e-14,
                gilbert_work_power_w: 1e-14,
                ..first
            },
            Point {
                relative_power_imbalance: 1e-9,
                ..first
            },
            Point {
                current_density_a_per_m2: 1e10,
                ..first
            },
            Point {
                frequency_scale_rad_s: 1.,
                ..first
            },
            Point {
                fundamental_period_verified: 0,
                ..first
            },
            Point {
                output_phase_count: 8,
                ..first
            },
            Point {
                active_spin_count: 2,
                ..first
            },
            Point {
                phase_samples: 0,
                ..first
            },
            Point {
                current_direction: 1,
                ..first
            },
            Point {
                reserved0: 1,
                ..first
            },
            Point {
                attempt_count: 2,
                ..first
            },
        ] {
            assert!(history.validate(&req, 1, &corrupt).is_err(), "{corrupt:?}");
        }
    }

    #[test]
    fn native_summary_cannot_complete_early_or_change_the_signed_fold() {
        let req = test_request();
        let [first, second, third] = anchors(&req);
        let mut history = History::default();
        let summary = Summary {
            abi_version: FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1,
            struct_size: size_of::<Summary>() as u32,
            accepted_point_count: 3,
            accepted_palc_step_count: 1,
            has_certified_point: 1,
            last_angular_frequency_rad_s: third.angular_frequency_rad_s,
            last_current_density_a_per_m2: third.current_density_a_per_m2,
            last_accepted_arc_step: third.accepted_arc_step,
            cumulative_arclength: third.cumulative_arclength,
            ..Default::default()
        };
        for point in [first, second] {
            history.validate(&req, 1, &point).unwrap();
            history.record(point);
        }
        assert!(!history.completed(&req, &summary));
        for corrupt in [
            Point {
                current_direction: -1,
                ..third
            },
            Point {
                point_index: 3,
                ..third
            },
            Point {
                accepted_palc_step: 0,
                ..third
            },
            Point {
                cumulative_arclength: 0.14,
                ..third
            },
            Point {
                accepted_arc_step: 1e-8,
                ..third
            },
            Point {
                current_density_a_per_m2: 1e10,
                ..third
            },
            Point {
                frequency_scale_rad_s: 4.0e8,
                ..third
            },
            Point {
                retry_count: u64::MAX,
                ..third
            },
            Point {
                attempt_count: 3,
                retry_count: 0,
                ..third
            },
        ] {
            assert!(history.validate(&req, 1, &corrupt).is_err());
        }
        history.validate(&req, 1, &third).unwrap();
        history.record(third);
        assert!(history.completed(&req, &summary));
        assert!(history.validate(&req, 1, &third).is_err());
        for bad in [
            Summary {
                reserved: 1,
                ..summary
            },
            Summary {
                has_certified_point: 0,
                ..summary
            },
            Summary {
                retry_count: 3,
                ..summary
            },
            Summary {
                last_solver_status: 1,
                ..summary
            },
            Summary {
                last_current_density_a_per_m2: 0.,
                ..summary
            },
            Summary {
                accepted_palc_step_count: 2,
                ..summary
            },
        ] {
            assert!(!history.completed(&req, &bad));
        }
    }
}
