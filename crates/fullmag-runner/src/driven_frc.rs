//! Branch-ordered publication for the native driven FEM harmonic-balance stage.

use std::{
    fs::{self, File},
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
    autosave_storage::{
        AutosaveSampleKind, AutosaveTargetWriter, ContinuousIndexEntry, StageManifest,
        StageSampleCoordinate,
    },
    autosave_zarr::{write_bytes_atomic, write_json_atomic, ZarrAutosaveWriter},
    native_fem::NativeFemBackend,
    types::{RunError, RunResult, RunStatus},
};

const TARGET: &str = "nonlinear_frc";
const PLAN_FILE: &str = "resolved_fem_orbit_plan.json";
const INDEX_FILE: &str = "points.jsonl";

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
    previous_frequencies: [f64; 2],
    folds: Vec<FoldBracket>,
    phase_count: usize,
    active_nodes: Vec<usize>,
    node_count: usize,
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
        let active_nodes: Vec<_> = magnetic_node_mask
            .iter()
            .enumerate()
            .filter_map(|(i, &magnetic)| magnetic.then_some(i))
            .collect();
        if active_nodes.is_empty() || cosine.iter().chain(&sine).any(|x| !x.is_finite()) {
            return Err(error(
                "FRC requires magnetic nodes and representable laboratory RF quadratures",
            ));
        }
        let writer = ZarrAutosaveWriter::new(output_dir);
        let store = writer.store_path(TARGET);
        // Only this run may claim this branch. Existing results survive retry.
        fs::create_dir_all(output_dir).map_err(error)?;
        fs::create_dir(&store).map_err(error)?;
        let phase_count = orbit.output_phase_count as usize;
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
            "magnetic_node_count": active_nodes.len(),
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
            previous_frequencies: [0.0; 2],
            folds: Vec::new(),
            phase_count,
            active_nodes,
            node_count: magnetic_node_mask.len(),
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
            .node_count
            .checked_mul(3)
            .ok_or_else(|| error("FRC frame width overflow"))?;
        let expected = width
            .checked_mul(self.phase_count)
            .ok_or_else(|| error("FRC frame size overflow"))?;
        if frames.len() != expected
            || frames.iter().any(|m| !m.is_finite())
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
        for (i, frame) in frames.chunks_exact(width).enumerate() {
            let entry = ContinuousIndexEntry {
                target_sample_index: ordinal * self.phase_count as u64 + i as u64,
                stage_id: stage_id.into(),
                stage_index: ordinal,
                stage_sample_index: i as u64,
                sample_kind: AutosaveSampleKind::Field,
                coordinate: StageSampleCoordinate::OrbitalPhase {
                    phase_rad: std::f64::consts::TAU * i as f64 / self.phase_count as f64,
                },
                payload_ref: format!("{field_array}/{i}"),
            };
            self.writer
                .append_field_sample(&entry, "m", frame)
                .map_err(error)?;
        }
        manifest.complete = true;
        manifest.field_sample_count = self.phase_count as u64;
        self.writer.finish_stage(&manifest).map_err(error)?;
        self.index.write_all(&row_bytes).map_err(error)?;
        self.index.sync_data().map_err(error)?;

        if let Some(fold) = certificate.fold {
            self.folds.push(FoldBracket {
                certificate: fold,
                frequencies_hz: [
                    self.previous_frequencies[0],
                    self.previous_frequencies[1],
                    frequency_hz,
                ],
            });
        }
        self.previous_frequencies = [self.previous_frequencies[1], frequency_hz];
        self.maximum_residual = self.maximum_residual.max(certificate.relative_llg_residual);
        self.accepted += 1;
        self.seal("running", None)
    }

    fn fundamental(&self, frames: &[f64], width: usize) -> (f64, [f64; 3], [f64; 3], Option<f64>) {
        let quadrature: Vec<_> = (0..self.phase_count)
            .map(|i| (std::f64::consts::TAU * i as f64 / self.phase_count as f64).sin_cos())
            .collect();
        let fourier_scale = 2.0 / self.phase_count as f64;
        let mut sum_sq = 0.0;
        let mut mean_cos = [0.0; 3];
        let mut mean_sin = [0.0; 3];
        for &node in &self.active_nodes {
            for axis in 0..3 {
                let (c, s) = frames.chunks_exact(width).zip(&quadrature).fold(
                    (0.0, 0.0),
                    |(c, s), (frame, (sin, cos))| {
                        let m = frame[3 * node + axis] * fourier_scale;
                        (c + m * cos, s + m * sin)
                    },
                );
                sum_sq += c * c + s * s;
                mean_cos[axis] += c;
                mean_sin[axis] += s;
            }
        }
        let count = self.active_nodes.len() as f64;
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
        .map_err(error)
    }
}
