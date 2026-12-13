//! Native FEM auto-oscillators at signed DC current. The state history is
//! ordered by continuation, including both sides of any current extremum.

use fullmag_ir::{
    AutoOscillatorParametersIR, FemPlanIR, FemSpinTorquePlanIR, NonlinearOrbitParametersIR,
    PrescribedSotV1DriveIR, StageCompletionIR, StageStopReason,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use crate::{
    native_fem::NativeFemBackend,
    nonlinear_orbit::cone_seed,
    orbit_branch::{OrbitBranch, OrbitPublicationTime, INDEX_FILE, PLAN_FILE},
    types::{RunError, RunResult, RunStatus},
};

pub(crate) const TARGET: &str = "nonlinear_auto_oscillator";
pub(crate) const MANIFEST_FILE: &str = "auto_oscillator_manifest.json";

fn error(message: impl ToString) -> RunError {
    RunError {
        message: message.to_string(),
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PointKind {
    SingleFixedCurrent,
    FirstCurrentAnchor,
    SecondCurrentAnchor,
    PalcCorrector,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(crate) struct AutonomousPoint {
    pub(crate) index: u64,
    pub(crate) point_kind: PointKind,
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

impl AutonomousPoint {
    /// Apply identical physical and history checks on callback and on replay.
    pub(crate) fn validate(
        &self,
        orbit: &NonlinearOrbitParametersIR,
        previous: Option<Self>,
    ) -> Result<(), RunError> {
        let auto = orbit
            .auto_oscillator
            .as_deref()
            .ok_or_else(|| error("Expected autonomous LLGS parameters"))?;
        let policy = auto.continuation.as_ref();
        let index = previous.map_or(0, |p| p.index.saturating_add(1));
        let current = self.current_density_a_per_m2;
        let omega = self.angular_frequency_rad_s;
        let scale = auto.current_density_a_per_m2.abs().max(
            auto.second_current_density_a_per_m2
                .unwrap_or_default()
                .abs(),
        );
        let tangent_tolerance = orbit.llg_residual_rtol.clamp(128. * f64::EPSILON, 1e-10);
        let projected_tolerance = policy
            .map_or(1e-10, |p| p.newton_rtol)
            .min(0.01 * orbit.llg_residual_rtol)
            .min(0.01 * auto.power_balance_rtol);
        let (phases, validation) = orbit.resolved_phase_counts();
        if self.index != index
            || index >= expected_points(auto)
            || self.accepted_palc_step != index.saturating_sub(1)
            || !self.fundamental_period_verified
            || self.phase_samples != phases as u32
            || self.validation_samples != validation as u32
            || self.retry_count.checked_add(1) != Some(self.attempt_count)
            || !omega.is_finite()
            || omega / std::f64::consts::TAU <= 0.
            || !(std::f64::consts::TAU / omega).is_finite()
            || !current.is_finite()
            || current == 0.
            || current.signum() != auto.current_density_a_per_m2.signum()
            || self.current_scale_a_per_m2 != scale
            || !self.frequency_scale_rad_s.is_finite()
            || self.frequency_scale_rad_s <= 0.
            || !(0.0..=projected_tolerance).contains(&self.projected_residual)
            || !(0.0..=orbit.llg_residual_rtol).contains(&self.relative_llgs_residual)
            || !(0.0..=tangent_tolerance).contains(&self.maximum_relative_tangency_tau)
        {
            return Err(error("Uncertified full LLGS residual, torque tangency, frequency, grid, or signed current"));
        }
        let loss = -self.gilbert_work_power_w;
        let gain = self.current_work_power_w;
        let imbalance = (gain - loss).abs() / gain.max(loss);
        if !(loss > 0.
            && loss.is_finite()
            && gain > 0.
            && gain.is_finite()
            && (0.0..=auto.power_balance_rtol).contains(&self.relative_power_imbalance)
            && imbalance <= auto.power_balance_rtol
            && (imbalance - self.relative_power_imbalance).abs() <= 64. * f64::EPSILON)
        {
            return Err(error(
                "Autonomous LLGS orbit has inconsistent current and Gilbert power",
            ));
        }
        let arc = self.accepted_arc_step;
        let length = self.cumulative_arclength;
        let valid = match (previous, policy) {
            (None, _) => {
                current == auto.current_density_a_per_m2
                    && self.retry_count == 0
                    && arc == 0.
                    && length == 0.
                    && self.current_direction == 0
                    && if policy.is_some() {
                        self.point_kind == PointKind::FirstCurrentAnchor
                            && self.frequency_scale_rad_s >= omega
                    } else {
                        self.point_kind == PointKind::SingleFixedCurrent
                            && self.frequency_scale_rad_s == omega
                    }
            }
            (Some(prev), Some(steps)) => {
                let diff = current - prev.current_density_a_per_m2;
                let direction = if diff > 0. {
                    1
                } else if diff < 0. {
                    -1
                } else {
                    0
                };
                let step_valid = if index == 1 {
                    self.point_kind == PointKind::SecondCurrentAnchor
                        && Some(current) == auto.second_current_density_a_per_m2
                        && self.retry_count == 0
                        && self.frequency_scale_rad_s == prev.angular_frequency_rad_s.max(omega)
                } else {
                    self.point_kind == PointKind::PalcCorrector
                        && (steps.min_arc_step..=steps.max_arc_step).contains(&arc)
                };
                step_valid
                    && self.frequency_scale_rad_s == prev.frequency_scale_rad_s
                    && self.current_direction == direction
                    && arc > 0.
                    && length > prev.cumulative_arclength
                    && length == prev.cumulative_arclength + arc
            }
            _ => false,
        };
        if !valid || !arc.is_finite() || !length.is_finite() {
            return Err(error(
                "Autonomous LLGS branch has an inconsistent fixed current or signed PALC history",
            ));
        }
        Ok(())
    }
}

pub(crate) fn expected_points(auto: &AutoOscillatorParametersIR) -> u64 {
    auto.continuation
        .as_ref()
        .map_or(1, |policy| 2 + u64::from(policy.max_steps))
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Record {
    #[serde(flatten)]
    pub(crate) certificate: AutonomousPoint,
    pub(crate) field_array: String,
    pub(crate) phase_samples_sha256: String,
    pub(crate) frequency_hz: f64,
    pub(crate) period_s: f64,
}

#[derive(Serialize)]
struct CurrentTurn {
    point_indices: [u64; 3],
    current_densities_a_per_m2: [f64; 3],
    current_extremum: &'static str,
}

#[derive(Default)]
pub(crate) struct BranchStatistics {
    recent: [Option<AutonomousPoint>; 2],
    folds: Vec<CurrentTurn>,
    maximum_residual: f64,
    maximum_imbalance: f64,
    maximum_tangency: f64,
}

impl BranchStatistics {
    pub(crate) fn last(&self) -> Option<AutonomousPoint> {
        self.recent[1]
    }

    pub(crate) fn record(&mut self, point: AutonomousPoint) {
        // A three-point bracket is not a bifurcation classification. The point
        // validator checked both signed differences against the currents.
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
    }

    pub(crate) fn check_manifest(&self, manifest: &serde_json::Value) -> Result<(), RunError> {
        if manifest["fold_brackets"] != json!(self.folds)
            || manifest["max_relative_llgs_residual"] != json!(self.maximum_residual)
            || manifest["max_relative_power_imbalance"] != json!(self.maximum_imbalance)
            || manifest["max_relative_tangency_tau"] != json!(self.maximum_tangency)
        {
            return Err(error(
                "Accepted 2C points disagree with the current branch diagnostics",
            ));
        }
        Ok(())
    }
}

struct AutonomousPublication {
    files: OrbitBranch,
    statistics: BranchStatistics,
}

impl AutonomousPublication {
    fn new(files: OrbitBranch) -> Result<Self, RunError> {
        let branch = Self {
            files,
            statistics: BranchStatistics::default(),
        };
        branch.seal("running", None, None)?;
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
        self.statistics.record(point);
        self.seal("running", None, None)
    }

    fn seal(
        &self,
        state: &str,
        reason: Option<&str>,
        execution: Option<&serde_json::Value>,
    ) -> Result<(), RunError> {
        let valid = self.files.count() > 0;
        let mut provenance = self.files.provenance().clone();
        if let Some(execution) = execution {
            provenance
                .as_object_mut()
                .ok_or_else(|| error("Autonomous orbit provenance must be a JSON object"))?
                .insert("execution".into(), execution.clone());
        }
        self.files.seal(MANIFEST_FILE,&json!({
            "schema_version":"fullmag.autonomous_orbit.v1",
            "state":state,
            "reason":reason,
            "point_count":self.files.count(),
            "points":INDEX_FILE,
            "coordinate":"signed current density in A/m^2 and branch order with a per-point orbital phase grid",
            "fold_brackets":self.statistics.folds,
            "max_relative_llgs_residual":valid.then_some(self.statistics.maximum_residual),
            "max_relative_power_imbalance":valid.then_some(self.statistics.maximum_imbalance),
            "max_relative_tangency_tau":valid.then_some(self.statistics.maximum_tangency),
            "provenance":provenance,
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

/// Recompute the pin on a private copy without changing the execution current.
pub(crate) fn normalized_physics_sha256(
    fem: &mut FemPlanIR,
    j0: f64,
) -> Result<sha2::digest::Output<Sha256>, RunError> {
    let torque = fem
        .spin_torque_contract
        .as_ref()
        .ok_or_else(|| error("Missing autonomous orbit spin torque"))?;
    let mut normalized = torque.clone();
    let mut current = fem.current_density;
    normalize_current(&mut normalized, &mut current, j0)?;
    let raw = fem.spin_torque_contract.replace(normalized);
    std::mem::swap(&mut fem.current_density, &mut current);
    let canonical = serde_json::to_value(&*fem);
    fem.spin_torque_contract = raw;
    fem.current_density = current;
    let bytes = fullmag_ir::canonical_ir_json_bytes(&canonical.map_err(error)?).map_err(error)?;
    Ok(Sha256::digest(bytes))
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
    let physics = normalized_physics_sha256(&mut fem, auto.current_density_a_per_m2)?;
    let demag_policy = fem
        .enable_demag
        .then(|| fem.demag_solver_policy.clone().unwrap_or_default());
    let mask = backend.orbit_magnetic_node_mask();
    let uses_cuda = crate::native_fem::native_fem_plan_requests_gpu_mfem_device(&fem);
    if uses_cuda != (requested_device == "gpu") {
        return Err(error("autonomous orbit request and prepared FEM device disagree"));
    }
    let resolved_device = if uses_cuda { "gpu" } else { "cpu" };
    let attributes = json!({
        "schema_version":"fullmag.nonlinear_spin_wave_orbit.v1",
        "method":"hbm_s2",
        "regime":"auto_oscillator",
        "parameters":orbit,
        "active_stage_id":fem.time_stage.active_stage_id,
        "requested_device":requested_device,
        "resolved_backend":"fem","resolved_device":resolved_device,"resolved_precision":"double",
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
    let mut publication = OrbitPublicationTime::default();
    let native = backend.set_interrupt_signal(interrupt).and_then(|()| {
        let result = backend.trace_autonomous_orbit(
            orbit,
            &reference,
            &first,
            second.as_deref(),
            physics.into(),
            &mut |point, samples| publication.measure(|| branch.publish_point(point, samples)),
        );
        backend.set_interrupt_signal(None)?;
        result
    });
    let expected = expected_points(auto);
    let (status, state, reason, detail, mut execution) = match native {
        Ok(trace) if trace.completed && branch.files.count() == expected => {
            match crate::native_fem::nonlinear_gpu_execution::execution_with_poisson(
                requested_device,
                "mfem_cuda_autonomous_orbit_hbm_v1",
                trace.gpu_receipt.as_ref(),
                trace.gpu_poisson_receipt.as_ref(),
                demag_policy.as_ref(),
                false,
            ) {
                Ok(execution) => (RunStatus::Completed, "completed", None, None, execution),
                Err(failure) => (
                    RunStatus::Failed,
                    "failed",
                    Some(StageStopReason::BackendError),
                    Some(failure.message),
                    None,
                ),
            }
        }
        Ok(trace) if !trace.completed => (
            RunStatus::Cancelled,
            "cancelled",
            Some(StageStopReason::UserCancelled),
            Some("user_cancelled".to_string()),
            None,
        ),
        other => (
            RunStatus::Failed,
            "failed",
            Some(StageStopReason::BackendError),
            Some(other.err().map_or_else(
                || "The solver returned an incomplete autonomous LLGS branch".to_owned(),
                |failure| failure.message,
            )),
            None,
        ),
    };
    publication.attach(&mut execution);
    branch.seal(state, detail.as_deref(), execution.as_ref())?;
    let has_point = branch.files.count() > 0;
    let completion = StageCompletionIR {
        status: state.into(),
        converged: status == RunStatus::Completed,
        reason,
        metric: None,
        metric_name: has_point.then(|| "relative_llgs_residual".into()),
        metric_value: has_point.then_some(branch.statistics.maximum_residual),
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
                0 => PointKind::FirstCurrentAnchor,
                1 => PointKind::SecondCurrentAnchor,
                _ => PointKind::PalcCorrector,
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
        assert!(branch.statistics.folds.is_empty());
        branch.publish_point(point(2, -1.09e10, 1), data).unwrap();
        branch
            .seal("cancelled", Some("user_cancelled"), None)
            .unwrap();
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
    fn final_gpu_execution_receipt_is_sealed_only_in_source_manifest() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("nonlinear_auto_oscillator.zarr");
        let files = OrbitBranch::new(
            root.path(),
            TARGET,
            &[true, false],
            12,
            json!({"regime":"auto_oscillator","requested_device":"gpu","resolved_device":"gpu"}),
            b"{}",
        )
        .unwrap();
        let mut branch = AutonomousPublication::new(files).unwrap();
        let frames = crate::nonlinear_orbit::cone_seed(&[[0., 0., 1.], [0.; 3]], 0.6, 12).unwrap();
        branch
            .publish_point(point(0, -1e10, 0), frames.as_flattened())
            .unwrap();
        let stage_path = store.join("stages/stage_0000_orbit/manifest.json");
        let stage: serde_json::Value =
            serde_json::from_slice(&fs::read(&stage_path).unwrap()).unwrap();
        assert!(stage["provenance"]["execution"].is_null());
        let execution = json!({"requested_execution":{"device":"gpu"},"resolved_execution":{"executor":"mfem_cuda_autonomous_orbit_hbm_v1"},"receipt":{"kernel_count":1}});
        branch.seal("completed", None, Some(&execution)).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(store.join(MANIFEST_FILE)).unwrap()).unwrap();
        assert_eq!(manifest["provenance"]["execution"], execution);
        let stage_after: serde_json::Value =
            serde_json::from_slice(&fs::read(stage_path).unwrap()).unwrap();
        assert!(stage_after["provenance"]["execution"].is_null());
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
