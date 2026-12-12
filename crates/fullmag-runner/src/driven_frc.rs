//! Branch-ordered publication for the native driven FEM harmonic-balance stage.

use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use fullmag_ir::{
    AutosaveFormatIR, AutosaveLayoutIR, DrivenResponseParametersIR, FemPlanIR,
    NonlinearOrbitParametersIR, StageCompletionIR, StageStopReason,
};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{
    autosave_storage::{AutosaveTargetWriter, StageManifest},
    autosave_zarr::{sync_directory, write_bytes_atomic, write_json_atomic, ZarrAutosaveWriter},
    native_fem::NativeFemBackend,
    types::{RunError, RunResult, RunStatus},
};

const TARGET: &str = "nonlinear_frc";
const PLAN_FILE: &str = "resolved_fem_orbit_plan.json";
const INDEX_FILE: &str = "points.jsonl";

fn phase_quadrature(phase_count: usize) -> Vec<(f64, f64)> {
    (0..phase_count)
        .map(|phase| {
            let angle = std::f64::consts::TAU * phase as f64 / phase_count as f64;
            angle.sin_cos()
        })
        .collect()
}

/// Project one scalar sequence on the first harmonic, including tiny
/// oscillations on a DC offset. A constant has identically zero response.
fn first_harmonic(
    frames: &[f64],
    width: usize,
    component: usize,
    quadrature: &[(f64, f64)],
) -> (f64, f64) {
    let scale = 2.0 / quadrature.len() as f64;
    let anchor = frames[component];
    frames
        .chunks_exact(width)
        .zip(quadrature)
        .fold((0.0, 0.0), |(c, s), (frame, (sin, cos))| {
            let m = (frame[component] - anchor) * scale;
            (c + m * cos, s + m * sin)
        })
}

/// A single accepted point, independent of the lifetime of the native sample buffer.
#[derive(Clone, Copy, Serialize)]
pub(crate) struct FrcPointCertificate {
    pub index: u64,
    pub angular_frequency_rad_s: f64,
    pub accepted_arc_step: f64,
    pub cumulative_arclength: f64,
    pub frequency_direction: i32,
    pub point_kind: &'static str,
    #[serde(skip)]
    pub fold: Option<FrcFoldCertificate>,
    pub projected_residual: f64,
    pub relative_llg_residual: f64,
    pub phase_samples: u32,
    pub validation_samples: u32,
}

#[derive(Clone, Copy, Serialize)]
pub(crate) struct FrcFoldCertificate {
    pub kind: &'static str,
    pub point_indices: [u64; 3],
    pub arclength_bounds: [f64; 2],
    pub frequency_envelope_hz: [f64; 2],
}

#[derive(Serialize)]
struct FoldBracket {
    #[serde(flatten)]
    certificate: FrcFoldCertificate,
    frequencies_hz: [f64; 3],
}

impl FrcPointCertificate {
    /// Validate the order and the three-point turning bracket before any
    /// part of this point is written. Endpoints are accumulated PALC steps.
    fn verify_continuation(
        &self,
        history: &[Option<Self>; 2],
    ) -> Result<Option<FoldBracket>, RunError> {
        let invalid = || error("FRC point conflicts with the accepted branch history");
        let Some(previous) = history[1] else {
            if self.index != 0
                || self.point_kind != "first_fixed_frequency"
                || self.frequency_direction != 0
                || self.accepted_arc_step != 0.0
                || self.cumulative_arclength != 0.0
                || self.fold.is_some()
            {
                return Err(invalid());
            }
            return Ok(None);
        };
        let delta = self.angular_frequency_rad_s - previous.angular_frequency_rad_s;
        let direction = i32::from(delta > 0.0) - i32::from(delta < 0.0);
        if self.frequency_direction != direction
            || self.index != previous.index + 1
            || !self.cumulative_arclength.is_finite()
            || self.cumulative_arclength <= previous.cumulative_arclength
        {
            return Err(invalid());
        }
        let Some(older) = history[0] else {
            if self.point_kind != "second_fixed_frequency"
                || direction == 0
                || self.accepted_arc_step != 0.0
                || self.fold.is_some()
            {
                return Err(invalid());
            }
            return Ok(None);
        };
        if self.point_kind != "palc_corrector"
            || self.cumulative_arclength != previous.cumulative_arclength + self.accepted_arc_step
        {
            return Err(invalid());
        }
        let turns = previous.frequency_direction * direction < 0;
        if self.fold.is_some() != turns {
            return Err(invalid());
        }
        let Some(fold) = self.fold else {
            return Ok(None);
        };
        let kind = if direction > 0 {
            "minimum_frequency"
        } else {
            "maximum_frequency"
        };
        let frequencies_hz =
            [older, previous, *self].map(|p| p.angular_frequency_rad_s / std::f64::consts::TAU);
        let [a, b, c] = frequencies_hz;
        if fold.kind != kind
            || fold.point_indices != [older.index, previous.index, self.index]
            || fold.arclength_bounds != [older.cumulative_arclength, self.cumulative_arclength]
            || fold.frequency_envelope_hz != [a.min(b).min(c), a.max(b).max(c)]
        {
            return Err(invalid());
        }
        Ok(Some(FoldBracket {
            certificate: fold,
            frequencies_hz,
        }))
    }
}

#[derive(Serialize)]
struct BranchPoint<'a> {
    #[serde(flatten)]
    certificate: FrcPointCertificate,
    frequency_hz: f64,
    fundamental_rms: f64,
    mean_fundamental_cos: [f64; 3],
    mean_fundamental_sin: [f64; 3],
    phase_lag_rad: Option<f64>,
    field_array: &'a str,
}

fn error(message: impl ToString) -> RunError {
    RunError {
        message: message.to_string(),
    }
}

pub(crate) fn run_driven_frc(
    fem: &FemPlanIR,
    orbit: &NonlinearOrbitParametersIR,
    drive: &DrivenResponseParametersIR,
    requested_device: &str,
    backend: &mut NativeFemBackend,
    reference: Vec<[f64; 3]>,
    output_dir: &Path,
    interrupt: Option<&AtomicBool>,
) -> Result<RunResult, RunError> {
    let (sin_phase, cos_phase) = drive.excitation_phase_rad.sin_cos();
    let cosine = std::array::from_fn(|i| {
        drive.excitation_field_a_per_m[i] * cos_phase
            + drive.excitation_quadrature_field_a_per_m[i] * sin_phase
    });
    let sine = std::array::from_fn(|i| {
        drive.excitation_quadrature_field_a_per_m[i] * cos_phase
            - drive.excitation_field_a_per_m[i] * sin_phase
    });
    let resolved_plan = serde_json::to_value(fem).map_err(error)?;
    let plan_bytes = fullmag_ir::canonical_ir_json_bytes(&resolved_plan).map_err(error)?;
    let plan_sha = format!("{:x}", Sha256::digest(&plan_bytes));
    let physical_context = fullmag_ir::canonical_ir_json_bytes(&json!({
        "fem_plan_sha256": plan_sha,
        "laboratory_rf_cos_a_per_m": cosine,
        "laboratory_rf_sin_a_per_m": sine,
    }))
    .map_err(error)?;
    let physics_digest = Sha256::digest(physical_context);
    let mut branch = FrcPublication::new(
        output_dir,
        orbit,
        backend.driven_frc_magnetic_node_mask(),
        cosine,
        sine,
        &plan_bytes,
        &plan_sha,
        &format!("{physics_digest:x}"),
        requested_device,
        fem.time_stage.active_stage_id.as_deref(),
    )?;

    backend.set_interrupt_signal(interrupt)?;
    let native = backend.trace_driven_frc(
        orbit,
        drive,
        reference.len(),
        [cosine, sine],
        physics_digest.into(),
        &mut |point, frames| branch.publish_point(point, frames),
    );
    backend.set_interrupt_signal(None)?;

    let (status, detail) = match native {
        Ok(true) if branch.accepted >= 2 => (RunStatus::Completed, None),
        Ok(true) => (
            RunStatus::Failed,
            Some("FRC solver returned an incomplete branch".to_string()),
        ),
        Ok(false) => (RunStatus::Cancelled, Some("user_cancelled".to_string())),
        Err(failure) => (RunStatus::Failed, Some(failure.message)),
    };
    let (status_name, reason) = match status {
        RunStatus::Completed => ("completed", None),
        RunStatus::Cancelled => ("cancelled", Some(StageStopReason::UserCancelled)),
        _ => ("failed", Some(StageStopReason::BackendError)),
    };
    branch.seal(status_name, detail.as_deref())?;
    let completion = StageCompletionIR {
        status: status_name.into(),
        converged: status == RunStatus::Completed,
        reason,
        metric: None,
        metric_name: (branch.accepted > 0).then(|| "relative_llg_residual".into()),
        metric_value: (branch.accepted > 0).then_some(branch.maximum_residual),
        threshold: Some(orbit.llg_residual_rtol),
    };
    Ok(RunResult {
        status,
        steps: Vec::new(),
        final_magnetization: reference,
        completion: Some(completion),
    })
}

struct FrcPublication {
    writer: ZarrAutosaveWriter,
    store: PathBuf,
    index: File,
    attributes: Value,
    accepted: u64,
    maximum_residual: f64,
    recent: [Option<FrcPointCertificate>; 2],
    folds: Vec<FoldBracket>,
    phase_count: usize,
    phase_quadrature: Vec<(f64, f64)>,
    magnetic_node_mask: Vec<bool>,
    active_node_count: usize,
    tolerance: f64,
    cosine: [f64; 3],
    sine: [f64; 3],
}

impl FrcPublication {
    #[allow(clippy::too_many_arguments)]
    fn new(
        output_dir: &Path,
        orbit: &NonlinearOrbitParametersIR,
        magnetic_node_mask: &[bool],
        cosine: [f64; 3],
        sine: [f64; 3],
        resolved_plan_bytes: &[u8],
        plan_sha: &str,
        physics_sha: &str,
        requested_device: &str,
        stage_id: Option<&str>,
    ) -> Result<Self, RunError> {
        let active_node_count = magnetic_node_mask.iter().filter(|&&active| active).count();
        if active_node_count == 0 || cosine.iter().chain(&sine).any(|x| !x.is_finite()) {
            return Err(error(
                "FRC requires magnetic nodes and representable laboratory RF quadratures",
            ));
        }
        let phase_count = orbit.output_phase_count as usize;
        if phase_count == 0 {
            return Err(error("FRC requires a nonempty orbital phase grid"));
        }
        let mut writer = ZarrAutosaveWriter::new(output_dir);
        let store = writer.claim_new_store(TARGET).map_err(error)?;
        let attributes = json!({
            "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
            "method": "hbm_s2",
            "regime": "driven_frc",
            "parameters": orbit,
            "active_stage_id": stage_id,
            "requested_device": requested_device,
            "resolved_backend": "fem",
            "resolved_device": "cpu",
            "resolved_precision": "double",
            "resolved_plan_descriptor": PLAN_FILE,
            "resolved_plan_sha256": plan_sha,
            "resolved_physics_sha256": physics_sha,
            "laboratory_rf_cos_a_per_m": cosine,
            "laboratory_rf_sin_a_per_m": sine,
            "magnetization_layout": "phase-major, then node-major interleaved xyz",
            "node_count": magnetic_node_mask.len(),
            "magnetic_node_count": active_node_count,
            "nonmagnetic_node_magnetization": "zero",
            "orbital_phase_rad": {"start": 0.0, "step": std::f64::consts::TAU / phase_count as f64, "count": phase_count},
        });
        write_json_atomic(&store.join(".zgroup"), &json!({"zarr_format": 2})).map_err(error)?;
        write_json_atomic(&store.join(".zattrs"), &json!({"provenance": attributes}))
            .map_err(error)?;
        write_bytes_atomic(&store.join(PLAN_FILE), resolved_plan_bytes).map_err(error)?;
        let index = File::options()
            .write(true)
            .create_new(true)
            .open(store.join(INDEX_FILE))
            .map_err(error)?;
        let branch = Self {
            writer,
            store,
            index,
            attributes,
            accepted: 0,
            maximum_residual: 0.0,
            recent: [None, None],
            folds: Vec::new(),
            phase_count,
            phase_quadrature: Vec::new(),
            magnetic_node_mask: magnetic_node_mask.to_vec(),
            active_node_count,
            tolerance: orbit.llg_residual_rtol,
            cosine,
            sine,
        };
        branch.seal("running", None)?;
        Ok(branch)
    }

    fn publish_point(
        &mut self,
        certificate: FrcPointCertificate,
        frames: &[f64],
    ) -> Result<(), RunError> {
        let width = self
            .magnetic_node_mask
            .len()
            .checked_mul(3)
            .ok_or_else(|| error("FRC frame width overflow"))?;
        let expected = width
            .checked_mul(self.phase_count)
            .ok_or_else(|| error("FRC frame size overflow"))?;
        if frames.len() != expected
            || !frames
                .chunks_exact(3)
                .zip(self.magnetic_node_mask.iter().cycle())
                .all(|(m, &active)| {
                    if active {
                        crate::nonlinear_orbit::unit_spin(m)
                    } else {
                        m == [0.0; 3]
                    }
                })
            || certificate.index != self.accepted
            || !(certificate.angular_frequency_rad_s > 0.0
                && certificate.angular_frequency_rad_s.is_finite())
            || !(certificate.relative_llg_residual >= 0.0
                && certificate.relative_llg_residual <= self.tolerance)
            || !(certificate.projected_residual >= 0.0
                && certificate.projected_residual.is_finite())
            || !(certificate.accepted_arc_step >= 0.0 && certificate.accepted_arc_step.is_finite())
        {
            return Err(error("FEM returned an invalid FRC point or phase buffer"));
        }

        let fold = certificate.verify_continuation(&self.recent)?;

        // Allocate once, only after receiving a complete certified phase buffer.
        if self.phase_quadrature.is_empty() {
            self.phase_quadrature = phase_quadrature(self.phase_count);
        }
        let (rms, cos, sin, lag) = self.fundamental(frames, width);
        let frequency_hz = certificate.angular_frequency_rad_s / std::f64::consts::TAU;
        let stage_id = "orbit";
        let ordinal = self.accepted;
        let field_array = format!("stages/stage_{ordinal:04}_{stage_id}/fields/m");
        let row = BranchPoint {
            certificate,
            frequency_hz,
            fundamental_rms: rms,
            mean_fundamental_cos: cos,
            mean_fundamental_sin: sin,
            phase_lag_rad: lag,
            field_array: &field_array,
        };
        let mut row_bytes = serde_json::to_vec(&row).map_err(error)?;
        row_bytes.push(b'\n');
        let mut manifest = StageManifest {
            schema_version: "fullmag.stage_autosave.v1".into(),
            target: TARGET.into(),
            stage_id: stage_id.into(),
            stage_index: ordinal,
            layout: AutosaveLayoutIR::Separate,
            format: AutosaveFormatIR::Zarr,
            table_quantities: Vec::new(),
            field_quantities: vec!["m".into()],
            complete: false,
            table_sample_count: 0,
            field_sample_count: 0,
            provenance: Some(self.attributes.clone()),
            completion: None,
        };
        self.writer.begin_stage(&manifest).map_err(error)?;
        self.writer
            .write_separate_field_frames("m", width, frames)
            .map_err(error)?;
        manifest.complete = true;
        manifest.field_sample_count = self.phase_count as u64;
        self.writer.finish_stage(&manifest).map_err(error)?;
        self.index.write_all(&row_bytes).map_err(error)?;
        self.index.sync_data().map_err(error)?;

        if let Some(fold) = fold {
            self.folds.push(fold);
        }
        self.recent = [self.recent[1], Some(certificate)];
        self.maximum_residual = self.maximum_residual.max(certificate.relative_llg_residual);
        self.accepted += 1;
        self.seal("running", None)
    }

    fn fundamental(&self, frames: &[f64], width: usize) -> (f64, [f64; 3], [f64; 3], Option<f64>) {
        let mut sum_sq = 0.0;
        let mut mean_cos = [0.0; 3];
        let mut mean_sin = [0.0; 3];
        for (node, &active) in self.magnetic_node_mask.iter().enumerate() {
            if !active {
                continue;
            }
            for axis in 0..3 {
                let (c, s) = first_harmonic(frames, width, 3 * node + axis, &self.phase_quadrature);
                sum_sq += c * c + s * s;
                mean_cos[axis] += c;
                mean_sin[axis] += s;
            }
        }
        let count = self.active_node_count as f64;
        mean_cos
            .iter_mut()
            .chain(&mut mean_sin)
            .for_each(|x| *x /= count);
        let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let in_phase = dot(self.cosine, mean_cos) + dot(self.sine, mean_sin);
        let quadrature = dot(self.cosine, mean_sin) - dot(self.sine, mean_cos);
        let lag = (in_phase != 0.0 || quadrature != 0.0).then(|| quadrature.atan2(in_phase));
        ((0.5 * sum_sq / count).sqrt(), mean_cos, mean_sin, lag)
    }

    fn seal(&self, status: &str, reason: Option<&str>) -> Result<(), RunError> {
        write_json_atomic(
            &self.store.join("frc_manifest.json"),
            &json!({
                "schema_version": "fullmag.driven_frc.v1",
                "state": status,
                "reason": reason,
                "point_count": self.accepted,
                "points": INDEX_FILE,
                "coordinate": "frequency and branch order with a per-point orbital phase grid",
                "fold_brackets": self.folds,
                "max_relative_llg_residual": (self.accepted > 0).then_some(self.maximum_residual),
                "provenance": self.attributes,
            }),
        )
        .and_then(|()| sync_directory(&self.store))
        .map_err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::{first_harmonic, phase_quadrature};

    fn publication(
        output: &std::path::Path,
    ) -> Result<super::FrcPublication, crate::types::RunError> {
        let orbit = serde_json::from_value(serde_json::json!({
            "method": "hbm_s2",
            "regime": "driven_frc",
            "driven_response": {
                "frequency_start_hz": 1.0e9,
                "frequency_stop_hz": 1.1e9,
                "excitation_field_a_per_m": [1.0, 0.0, 0.0],
            },
            "harmonics": 1,
            "output_phase_count": 9,
            "llg_residual_rtol": 1.0e-8,
        }))
        .unwrap();
        super::FrcPublication::new(
            output,
            &orbit,
            &[true, false],
            [1.0, 0.0, 0.0],
            [0.0; 3],
            b"{}",
            &"a".repeat(64),
            &"b".repeat(64),
            "cpu",
            None,
        )
    }

    fn first_point() -> super::FrcPointCertificate {
        super::FrcPointCertificate {
            index: 0,
            angular_frequency_rad_s: std::f64::consts::TAU * 1.0e9,
            accepted_arc_step: 0.0,
            cumulative_arclength: 0.0,
            frequency_direction: 0,
            point_kind: "first_fixed_frequency",
            fold: None,
            projected_residual: 1.0e-12,
            relative_llg_residual: 1.0e-10,
            phase_samples: 64,
            validation_samples: 129,
        }
    }

    #[test]
    fn fold_must_enclose_the_actual_three_accepted_points() {
        let a = first_point();
        let b = super::FrcPointCertificate {
            index: 1,
            angular_frequency_rad_s: a.angular_frequency_rad_s * 0.9,
            cumulative_arclength: 0.125,
            point_kind: "second_fixed_frequency",
            frequency_direction: -1,
            ..a
        };
        let history = [Some(a), Some(b)];
        let f = |point: super::FrcPointCertificate| {
            point.angular_frequency_rad_s / std::f64::consts::TAU
        };
        let fold = super::FrcFoldCertificate {
            kind: "minimum_frequency",
            point_indices: [0, 1, 2],
            arclength_bounds: [0.0, 0.25],
            frequency_envelope_hz: [f(b), f(a)],
        };
        let mut c = super::FrcPointCertificate {
            index: 2,
            angular_frequency_rad_s: a.angular_frequency_rad_s * 0.95,
            cumulative_arclength: 0.25,
            accepted_arc_step: 0.125,
            point_kind: "palc_corrector",
            frequency_direction: 1,
            fold: Some(fold),
            ..a
        };
        assert!(b.verify_continuation(&[None, Some(a)]).is_ok());
        let bracket = c.verify_continuation(&history).unwrap().unwrap();
        assert_eq!(bracket.frequencies_hz, [f(a), f(b), f(c)]);
        c.fold = None;
        assert!(c.verify_continuation(&history).is_err());
        c.fold = Some(super::FrcFoldCertificate {
            frequency_envelope_hz: [f(b), f(c)],
            ..fold
        });
        assert!(c.verify_continuation(&history).is_err());
        c.fold = Some(fold);
        c.frequency_direction = -1;
        assert!(c.verify_continuation(&history).is_err());
        c.frequency_direction = 1;
        c.accepted_arc_step = 0.0625;
        assert!(c.verify_continuation(&history).is_err());
    }

    #[test]
    fn refuses_existing_branch_metadata_even_without_the_store() {
        for name in [
            "nonlinear_frc.autosave.json",
            ".nonlinear_frc.autosave.json.tmp",
            ".autosave-staging/nonlinear_frc/stage_0001_orbit/partial",
        ] {
            let root = tempfile::tempdir().unwrap();
            let path = root.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"previous run").unwrap();
            assert!(publication(root.path()).is_err(), "{name}");
            assert_eq!(std::fs::read(path).unwrap(), b"previous run");
            assert!(!root.path().join("nonlinear_frc.zarr").exists());
        }
    }

    #[test]
    fn rejects_off_sphere_and_nonzero_air_before_publishing_a_point() {
        let root = tempfile::tempdir().unwrap();
        let mut branch = publication(root.path()).unwrap();
        let frames = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0].repeat(9);
        for (index, bad) in [(50, 0.7), (53, 1.0e-20), (49, f64::INFINITY)] {
            let mut corrupted = frames.clone();
            corrupted[index] = bad;
            assert!(branch.publish_point(first_point(), &corrupted).is_err());
            assert_eq!(branch.accepted, 0);
            assert!(!branch.store.join("stages").exists());
            assert_eq!(branch.index.metadata().unwrap().len(), 0);
        }
        branch.publish_point(first_point(), &frames).unwrap();
        assert_eq!(branch.accepted, 1);
        let point: serde_json::Value =
            serde_json::from_slice(&std::fs::read(branch.store.join("points.jsonl")).unwrap())
                .unwrap();
        assert_eq!(point["fundamental_rms"], 0.0);
        assert!(point["phase_lag_rad"].is_null());
        let field = branch.store.join(point["field_array"].as_str().unwrap());
        let array: serde_json::Value =
            serde_json::from_slice(&std::fs::read(field.join(".zarray")).unwrap()).unwrap();
        assert_eq!(array["shape"], serde_json::json!([9, 6]));
        assert!(field.join("8.0").is_file());
    }

    #[test]
    fn driven_frc_first_harmonic_preserves_an_exact_dc_null() {
        for count in [9usize, 64, 129] {
            let phases = phase_quadrature(count);
            let mut frames = vec![0.8; 3 * count];
            assert_eq!(first_harmonic(&frames, 3, 1, &phases), (0.0, 0.0));
            for (frame, (sin, cos)) in frames.chunks_exact_mut(3).zip(&phases) {
                frame[1] += 1.0e-9 * cos - 2.0e-9 * sin;
            }
            let (c, s) = first_harmonic(&frames, 3, 1, &phases);
            assert!((c - 1.0e-9).abs() < 1.0e-16);
            assert!((s + 2.0e-9).abs() < 1.0e-16);
        }
    }

    #[test]
    fn phase_quadrature_uses_positive_time_fourier_ordering() {
        let quadrature = phase_quadrature(4);
        let expected = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)];
        assert_eq!(quadrature.len(), expected.len());
        for ((sin, cos), (expected_sin, expected_cos)) in quadrature.iter().zip(expected) {
            assert!((*sin - expected_sin).abs() < 1.0e-15);
            assert!((*cos - expected_cos).abs() < 1.0e-15);
        }
    }
}
