//! Native FEM auto-oscillators at signed DC current. The state history is
//! ordered by continuation, including both sides of any current extremum.

use fullmag_ir::{
    AutoOscillatorParametersIR, FemPlanIR, FemSpinTorquePlanIR, NonlinearOrbitParametersIR,
    PrescribedSotV1DriveIR, StageCompletionIR, StageStopReason,
};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    native_fem::NativeFemBackend,
    nonlinear_orbit::cone_seed,
    orbit_branch::{OrbitBranch, INDEX_FILE, PLAN_FILE},
    types::{RunError, RunResult, RunStatus},
};

const TARGET: &str = "nonlinear_auto_oscillator";
const MANIFEST_FILE: &str = "auto_oscillator_manifest.json";

fn error(message: impl ToString) -> RunError {
    RunError {
        message: message.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub(crate) struct AutonomousPoint {
    pub(crate) index: u64,
    pub(crate) point_kind: &'static str,
    pub(crate) accepted_palc_step: u64,
    pub(crate) angular_frequency_rad_s: f64,
    pub(crate) current_density_a_per_m2: f64,
    pub(crate) current_direction: i32,
    pub(crate) accepted_arc_step: f64,
    pub(crate) cumulative_arclength: f64,
    pub(crate) attempt_count: u64,
    pub(crate) retry_count: u64,
    pub(crate) frequency_scale_rad_s: f64,
    pub(crate) current_scale_a_per_m2: f64,
    pub(crate) relative_llgs_residual: f64,
    pub(crate) projected_residual: f64,
    pub(crate) maximum_relative_tangency_tau: f64,
    pub(crate) gilbert_work_power_w: f64,
    pub(crate) current_work_power_w: f64,
    pub(crate) relative_power_imbalance: f64,
    pub(crate) fundamental_period_verified: bool,
    pub(crate) phase_samples: u32,
    pub(crate) validation_samples: u32,
}

#[derive(Serialize)]
struct Record {
    #[serde(flatten)]
    certificate: AutonomousPoint,
    field_array: String,
    phase_samples_sha256: String,
    frequency_hz: f64,
    period_s: f64,
}

#[derive(Serialize)]
struct CurrentTurn {
    point_indices: [u64; 3],
    current_densities_a_per_m2: [f64; 3],
    current_extremum: &'static str,
}

struct AutonomousPublication {
    files: OrbitBranch,
    recent: [Option<AutonomousPoint>; 2],
    folds: Vec<CurrentTurn>,
    maximum_residual: f64,
    maximum_imbalance: f64,
    maximum_tangency: f64,
}

impl AutonomousPublication {
    fn new(files: OrbitBranch) -> Result<Self, RunError> {
        let branch = Self {
            files,
            recent: [None; 2],
            folds: Vec::new(),
            maximum_residual: 0.,
            maximum_imbalance: 0.,
            maximum_tangency: 0.,
        };
        branch.seal("running", None)?;
        Ok(branch)
    }

    fn publish_point(&mut self, point: AutonomousPoint, frames: &[f64]) -> Result<(), RunError> {
        let checked = self.files.checked_frames(point.index, frames)?;
        let record = Record {
            certificate: point,
            field_array: self.files.field_array(),
            phase_samples_sha256: checked.phase_samples_sha256(),
            frequency_hz: point.angular_frequency_rad_s / std::f64::consts::TAU,
            period_s: std::f64::consts::TAU / point.angular_frequency_rad_s,
        };
        self.files.append(checked, &record)?;
        // A three-point bracket is not a bifurcation classification. The FFI
        // decoder already checked both signed differences against the currents.
        if let [Some(a), Some(b)] = self.recent {
            if b.current_direction * point.current_direction < 0 {
                let samples = [a, b, point];
                self.folds.push(CurrentTurn {
                    point_indices: samples.map(|p| p.index),
                    current_densities_a_per_m2: samples.map(|p| p.current_density_a_per_m2),
                    current_extremum: if b.current_direction < 0 {
                        "minimum"
                    } else {
                        "maximum"
                    },
                });
            }
        }
        self.recent = [self.recent[1], Some(point)];
        self.maximum_residual = self.maximum_residual.max(point.relative_llgs_residual);
        self.maximum_imbalance = self.maximum_imbalance.max(point.relative_power_imbalance);
        self.maximum_tangency = self
            .maximum_tangency
            .max(point.maximum_relative_tangency_tau);
        self.seal("running", None)
    }

    fn seal(&self, state: &str, reason: Option<&str>) -> Result<(), RunError> {
        let valid = self.files.count() > 0;
        self.files.seal(MANIFEST_FILE,&json!({
            "schema_version":"fullmag.autonomous_orbit.v1",
            "state":state,
            "reason":reason,
            "point_count":self.files.count(),
            "points":INDEX_FILE,
            "coordinate":"signed current density in A/m^2 and branch order with a per-point orbital phase grid",
            "fold_brackets":self.folds,
            "max_relative_llgs_residual":valid.then_some(self.maximum_residual),
            "max_relative_power_imbalance":valid.then_some(self.maximum_imbalance),
            "max_relative_tangency_tau":valid.then_some(self.maximum_tangency),
            "provenance":self.files.provenance(),
        }))
    }
}

/// Compute a fingerprint at unit current without changing the saved source
/// plan or the live backend. For SOT the scalar occurs in two plan fields.
fn normalize_current(
    torque: &mut FemSpinTorquePlanIR,
    current: &mut Option<[f64; 3]>,
    j0: f64,
) -> Result<(), RunError> {
    if !j0.is_finite() || j0 == 0. {
        return Err(error("A nonzero signed DC current is required"));
    }
    let same =
        |j: f64| j.is_finite() && (j - j0).abs() <= 64. * f64::EPSILON * j0.abs().max(j.abs());
    match torque.formula_version.as_str() {
        "slonczewski.fullmag.v2" => {
            let n = torque
                .stack_normal
                .ok_or_else(|| error("Missing CPP stack normal"))?;
            let norm = n[0].hypot(n[1]).hypot(n[2]);
            let axis = n.map(|x| x / norm);
            let j = current.ok_or_else(|| error("Missing CPP current vector"))?;
            let projected = j.into_iter().zip(axis).map(|(x, n)| x * n).sum();
            if !same(projected)
                || !norm.is_finite()
                || norm <= 0.
                || j.into_iter()
                    .zip(axis)
                    .any(|(x, n)| (x - j0 * n).abs() > 64. * f64::EPSILON * j0.abs())
            {
                return Err(error("The CPP current vector must equal the first signed current along the stack normal"));
            }
            *current = Some(axis);
        }
        "prescribed_sot.fullmag.v1" => {
            let Some(PrescribedSotV1DriveIR::SignedScalar {
                current_density_apm2,
                envelope: None,
                ..
            }) = torque.sot_drive.as_mut()
            else {
                return Err(error(
                    "Autonomous SOT requires one constant signed scalar drive",
                ));
            };
            if current.is_some()
                || torque.sot_envelope.is_some()
                || !same(*current_density_apm2)
                || !torque.sot_current_density.is_some_and(same)
            {
                return Err(error(
                    "The SOT source and plan must match the first signed DC current",
                ));
            }
            *current_density_apm2 = 1.;
            torque.sot_current_density = Some(1.);
        }
        _ => return Err(error("Unsupported torque for native FEM autonomous LLGS")),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_autonomous_orbit(
    mut fem: FemPlanIR,
    orbit: &NonlinearOrbitParametersIR,
    auto: &AutoOscillatorParametersIR,
    requested_device: &str,
    backend: &mut NativeFemBackend,
    reference: Vec<[f64; 3]>,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    let cancelled = || interrupt.is_some_and(|flag| flag.load(Ordering::Relaxed));
    if cancelled() {
        return Ok(RunResult {
            status: RunStatus::Cancelled,
            steps: Vec::new(),
            final_magnetization: reference,
            completion: None,
        });
    }
    let count = orbit.output_phase_count as usize;
    let first = cone_seed(&reference, orbit.seed_angle_rad, count)?;
    let second = auto
        .second_seed_angle_rad
        .map(|angle| cone_seed(&reference, angle, count))
        .transpose()?;

    let plan_bytes =
        fullmag_ir::canonical_ir_json_bytes(&serde_json::to_value(&fem).map_err(error)?)
            .map_err(error)?;
    let plan_sha = format!("{:x}", Sha256::digest(&plan_bytes));
    // The solver and the plan file retain J0. Only this private copy is normalized.
    let torque = fem
        .spin_torque_contract
        .as_mut()
        .ok_or_else(|| error("Missing autonomous orbit spin torque"))?;
    normalize_current(
        torque,
        &mut fem.current_density,
        auto.current_density_a_per_m2,
    )?;
    let physics = Sha256::digest(
        fullmag_ir::canonical_ir_json_bytes(&serde_json::to_value(&fem).map_err(error)?)
            .map_err(error)?,
    );
    let mask = backend.orbit_magnetic_node_mask();
    let attributes = json!({
        "schema_version":"fullmag.nonlinear_spin_wave_orbit.v1",
        "method":"hbm_s2",
        "regime":"auto_oscillator",
        "parameters":orbit,
        "active_stage_id":fem.time_stage.active_stage_id,
        "requested_device":requested_device,
        "resolved_backend":"fem","resolved_device":"cpu","resolved_precision":"double",
        "resolved_plan_descriptor":PLAN_FILE,
        "resolved_plan_sha256":plan_sha,
        "resolved_physics_sha256":format!("{physics:x}"),
        "physics_current_normalization":"unit signed current density (1 A/m^2) in the resolved CPP or SOT drive",
        "phase_samples_digest":"sha256_concatenated_phase_chunks_le_f64",
        "magnetization_layout":"phase-major, then node-major interleaved xyz",
        "node_count":mask.len(),
        "magnetic_node_count":mask.iter().filter(|&&m|m).count(),
        "nonmagnetic_node_magnetization":"zero",
        "orbital_phase_rad":{"start":0.0,"step":std::f64::consts::TAU/count as f64,"count":count},
    });
    let files = OrbitBranch::new(output_dir, TARGET, mask, count, attributes, &plan_bytes)?;
    drop(plan_bytes);
    drop(fem);
    let mut branch = AutonomousPublication::new(files)?;
    let native = backend.set_interrupt_signal(interrupt).and_then(|()| {
        let result = backend.trace_autonomous_orbit(
            orbit,
            &reference,
            &first,
            second.as_deref(),
            physics.into(),
            &mut |point, samples| branch.publish_point(point, samples),
        );
        backend.set_interrupt_signal(None)?;
        result
    });
    let expected = auto
        .continuation
        .as_ref()
        .map_or(1, |policy| 2 + u64::from(policy.max_steps));
    let (status, state, reason, detail) = match native {
        Ok(true) if branch.files.count() == expected => {
            (RunStatus::Completed, "completed", None, None)
        }
        Ok(false) => (
            RunStatus::Cancelled,
            "cancelled",
            Some(StageStopReason::UserCancelled),
            Some("user_cancelled".to_string()),
        ),
        other => (
            RunStatus::Failed,
            "failed",
            Some(StageStopReason::BackendError),
            Some(other.err().map_or_else(
                || "The solver returned an incomplete autonomous LLGS branch".to_owned(),
                |failure| failure.message,
            )),
        ),
    };
    branch.seal(state, detail.as_deref())?;
    let has_point = branch.files.count() > 0;
    let completion = StageCompletionIR {
        status: state.into(),
        converged: status == RunStatus::Completed,
        reason,
        metric: None,
        metric_name: has_point.then(|| "relative_llgs_residual".into()),
        metric_value: has_point.then_some(branch.maximum_residual),
        threshold: Some(orbit.llg_residual_rtol),
    };
    Ok(RunResult {
        status,
        steps: Vec::new(),
        final_magnetization: reference,
        completion: Some(completion),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn point(index: u64, current: f64, direction: i32) -> AutonomousPoint {
        AutonomousPoint {
            index,
            point_kind: match index {
                0 => "first_current_anchor",
                1 => "second_current_anchor",
                _ => "palc_corrector",
            },
            accepted_palc_step: index.saturating_sub(1),
            angular_frequency_rad_s: 2e10 + 1e8 * index as f64,
            current_density_a_per_m2: current,
            current_direction: direction,
            accepted_arc_step: if index == 0 { 0. } else { 0.1 },
            cumulative_arclength: index as f64 * 0.1,
            attempt_count: 1,
            retry_count: 0,
            frequency_scale_rad_s: 2.01e10,
            current_scale_a_per_m2: 1.1e10,
            relative_llgs_residual: 2e-11,
            projected_residual: 9e-14,
            maximum_relative_tangency_tau: 3e-16,
            gilbert_work_power_w: -2e-14,
            current_work_power_w: 2e-14,
            relative_power_imbalance: 0.,
            fundamental_period_verified: true,
            phase_samples: 13,
            validation_samples: 29,
        }
    }

    #[test]
    fn signed_turn_has_three_pts_and_cancelled_prefix_remains_in_order() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("nonlinear_auto_oscillator.zarr");
        let files = OrbitBranch::new(
            root.path(),
            TARGET,
            &[true, false],
            12,
            json!({"regime":"auto_oscillator"}),
            b"{}",
        )
        .unwrap();
        let mut branch = AutonomousPublication::new(files).unwrap();
        let frames = crate::nonlinear_orbit::cone_seed(&[[0., 0., 1.], [0.; 3]], 0.6, 12).unwrap();
        let data = frames.as_flattened();
        let p = point(0, -1e10, 0);
        let mut bad = data.to_vec();
        bad[3] = 0.1;
        assert!(branch.publish_point(p, &bad).is_err());
        assert!(branch.publish_point(p, &data[..data.len() - 1]).is_err());
        assert!(branch.publish_point(point(1, -1.1e10, -1), data).is_err());
        assert_eq!(fs::metadata(store.join(INDEX_FILE)).unwrap().len(), 0);
        assert!(!store.join("stages").exists());
        branch.publish_point(p, data).unwrap();
        branch.publish_point(point(1, -1.1e10, -1), data).unwrap();
        assert!(branch.folds.is_empty());
        branch.publish_point(point(2, -1.09e10, 1), data).unwrap();
        branch.seal("cancelled", Some("user_cancelled")).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(store.join(MANIFEST_FILE)).unwrap()).unwrap();
        assert_eq!(manifest["point_count"], 3);
        assert_eq!(manifest["state"], "cancelled");
        let fold = &manifest["fold_brackets"][0];
        assert_eq!(fold["point_indices"], json!([0, 1, 2]));
        assert_eq!(
            fold["current_densities_a_per_m2"],
            json!([-1e10, -1.1e10, -1.09e10])
        );
        assert_eq!(fold["current_extremum"], "minimum");
        let points = fs::read_to_string(store.join(INDEX_FILE)).unwrap();
        let rows: Vec<serde_json::Value> = points
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        for (i, p) in rows.iter().enumerate() {
            assert_eq!(p["index"], i);
            let field = store.join(p["field_array"].as_str().unwrap());
            assert!(field.join("11.0").is_file());
            let bytes: Vec<u8> = (0..12)
                .flat_map(|phase| fs::read(field.join(format!("{phase}.0"))).unwrap())
                .collect();
            assert_eq!(
                p["phase_samples_sha256"],
                format!("{:x}", Sha256::digest(&bytes))
            );
            assert_eq!(
                p["current_density_a_per_m2"],
                fold["current_densities_a_per_m2"][i]
            );
            assert_eq!(p["fundamental_period_verified"], true);
            assert!(p["period_s"].as_f64().unwrap() > 0.);
        }
        assert!(
            OrbitBranch::new(root.path(), TARGET, &[true, false], 12, json!({}), b"{}").is_err()
        );
        assert_eq!(fs::read_to_string(store.join(INDEX_FILE)).unwrap(), points);
    }

    #[test]
    fn only_the_dc_coordinate_is_removed_from_the_physics_context() {
        let torque = |current: f64| -> FemSpinTorquePlanIR {
            serde_json::from_value(json!({
                "formula_version":"prescribed_sot.fullmag.v1",
                "sot_current_density":current,"sot_sigma":[0.,0.,1.],"sot_xi_dl":0.18,"sot_xi_fl":0.07,
                "sot_thickness":1.5e-9,
                "sot_drive":{"kind":"signed_scalar","current_density_Apm2":current,"sigma_hat":[0.,0.,1.]}
            })).unwrap()
        };
        let mut a = torque(-1e10);
        let mut b = torque(-1.1e10);
        assert!(normalize_current(&mut a, &mut None, -1e10).is_ok());
        assert!(normalize_current(&mut b, &mut None, -1.1e10).is_ok());
        assert_eq!(a, b);
        b.sot_xi_fl = Some(-0.07);
        assert_ne!(a, b);
        let mut x = torque(-1e10);
        assert!(normalize_current(&mut x, &mut None, 1e10).is_err());
        x.sot_current_density = Some(-2e10);
        assert!(normalize_current(&mut x, &mut None, -2e10).is_err());
        let mut cpp: FemSpinTorquePlanIR = serde_json::from_value(json!({
            "formula_version":"slonczewski.fullmag.v2",
            "stack_normal":[0.,0.,-1.]
        }))
        .unwrap();
        let mut vector = Some([0., 0., 1e10]);
        assert!(normalize_current(&mut cpp, &mut vector, 1e10).is_err());
        assert!(normalize_current(&mut cpp, &mut vector, -1e10).is_ok());
        assert_eq!(vector, Some([0., 0., -1.]));
    }
}
