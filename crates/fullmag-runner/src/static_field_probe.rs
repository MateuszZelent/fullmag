//! One observation at the prescribed state, independent of integration schedules.
use crate::artifact_pipeline::ArtifactRecorder;
use crate::types::{AuxiliaryArtifact, ExecutedRun, RunError, RunResult, RunStatus, StepStats};
use fullmag_ir::{FdmPlanIR, StaticFieldQuantityIR, TimeStageContextIR};
use serde::{Deserialize, Serialize};

const PATH: &str = "observations/static_field_probe.v1.json";

#[derive(Serialize, Deserialize)]
pub(crate) struct FieldSample {
    pub quantity: StaticFieldQuantityIR,
    unit: String,
    average: [f64; 3],
    magnetic_volume_m3: f64,
    time_s: f64,
    step: u64,
}

fn invalid(message: &str) -> RunError {
    RunError { message: format!("static_field_probe: {message}") }
}

pub(crate) fn check_horizon(stage: &TimeStageContextIR, duration: f64) -> Result<bool, RunError> {
    let probe = stage.static_field_probe.is_some();
    if probe && (duration != 0.0 || !stage.start_time_s.is_finite()) {
        return Err(invalid("requires a finite stage origin and zero duration"));
    }
    Ok(probe)
}

// Discard air by its integration weight, never by the magnitude of the field.
// A zero field in a magnetic cell still contributes its full volume.
fn volume_average(
    field: &[[f64; 3]],
    weights: impl ExactSizeIterator<Item = f64>,
) -> Result<([f64; 3], f64), RunError> {
    if field.len() != weights.len() {
        return Err(invalid("field and volume arrays differ in length"));
    }
    let mut moment = [0.0; 3];
    let mut volume = 0.0;
    for (vector, weight) in field.iter().zip(weights) {
        if !weight.is_finite() || weight < 0.0 {
            return Err(invalid("invalid magnetic volume weight"));
        }
        if weight == 0.0 {
            continue;
        }
        volume += weight;
        for (sum, component) in moment.iter_mut().zip(vector) {
            *sum += weight * component;
        }
    }
    if !volume.is_finite() || volume <= 0.0 {
        return Err(invalid("no finite positive magnetic volume"));
    }
    let mean = moment.map(|sum| sum / volume);
    if mean.iter().any(|v| !v.is_finite()) {
        return Err(invalid("non-finite field average"));
    }
    Ok((mean, volume))
}

fn sample(
    stage: &TimeStageContextIR,
    field: &[[f64; 3]],
    weights: impl ExactSizeIterator<Item = f64>,
) -> Result<FieldSample, RunError> {
    let request = stage.static_field_probe.ok_or_else(|| invalid("missing request"))?;
    let (average, magnetic_volume_m3) = volume_average(field, weights)?;
    Ok(FieldSample {
        quantity: request.quantity,
        unit: "A/m".into(),
        average,
        magnetic_volume_m3,
        time_s: stage.start_time_s,
        step: 0,
    })
}

pub(crate) fn fdm(
    plan: &FdmPlanIR,
    field: &[[f64; 3]],
) -> Result<FieldSample, RunError> {
    let count = plan.grid.cells.into_iter().try_fold(1usize, |n, side| n.checked_mul(side as usize))
        .ok_or_else(|| invalid("grid size overflow"))?;
    let mask = plan.active_mask.as_deref();
    if mask.is_some_and(|active| active.len() != count) {
        return Err(invalid("active mask size differs from grid"));
    }
    let volume: f64 = plan.cell_size.iter().product();
    let weights = (0..count).map(|i| if mask.is_some_and(|active| !active[i]) { 0.0 } else { volume });
    sample(&plan.time_stage, field, weights)
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
pub(crate) fn fem(
    plan: &fullmag_ir::FemPlanIR,
    backend: &crate::native_fem::NativeFemBackend,
) -> Result<FieldSample, RunError> {
    use fullmag_fem_sys::fullmag_fem_observable as Observable;
    let request = plan.time_stage.static_field_probe.ok_or_else(|| invalid("missing request"))?;
    let observable = match request.quantity {
        StaticFieldQuantityIR::Demag => Observable::FULLMAG_FEM_OBSERVABLE_H_DEMAG,
        StaticFieldQuantityIR::Exchange => Observable::FULLMAG_FEM_OBSERVABLE_H_EX,
        StaticFieldQuantityIR::External => Observable::FULLMAG_FEM_OBSERVABLE_H_EXT,
        StaticFieldQuantityIR::Effective => Observable::FULLMAG_FEM_OBSERVABLE_H_EFF,
    };
    // This is the variational field used by the solver. The regular demag
    // display field may include a recovered gradient in the airbox.
    let field = backend.copy_linearization_field(observable, plan.mesh.nodes.len())?;
    let weights = fullmag_engine::fem::MeshTopology::magnetic_lumped_node_volumes(&plan.mesh, |_| true)
        .map_err(|error| invalid(&format!("magnetic integration weights: {error}")))?;
    sample(&plan.time_stage, &field, weights.into_iter())
}

/// Publish the exact resolved FEM topology even when a zero-duration probe
/// does not create a stage autosave store.
#[cfg(any(feature = "fem-native", test))]
pub(crate) fn mesh_artifact(
    plan: &fullmag_ir::FemPlanIR,
    generation_id: String,
) -> Result<AuxiliaryArtifact, RunError> {
    let mesh = crate::types::FemMeshPayload::from_fem_plan_with_generation(plan, generation_id);
    let bytes = serde_json::to_vec(&mesh).map_err(|error| invalid(&error.to_string()))?;
    Ok(AuxiliaryArtifact {
        relative_path: "mesh/fem_mesh.json".into(),
        bytes,
    })
}

impl FieldSample {
    pub(crate) fn initial_row(&self, mut stats: StepStats) -> Result<StepStats, RunError> {
        if stats.step != 0 || stats.time != self.time_s || !stats.is_physical_observation() {
            return Err(invalid("native state does not match the initial observation"));
        }
        // The native ABI may initialize an integrator. It has not been stepped.
        stats.dt = 0.0;
        Ok(stats)
    }

    pub(crate) fn into_artifact(self) -> Result<AuxiliaryArtifact, RunError> {
        let bytes = serde_json::to_vec(&self).map_err(|err| invalid(&err.to_string()))?;
        Ok(AuxiliaryArtifact { relative_path: PATH.into(), bytes })
    }
}

pub(crate) fn finish(
    measurement: FieldSample,
    stats: StepStats,
    magnetization: Vec<[f64; 3]>,
    mut artifacts: ArtifactRecorder,
) -> Result<ExecutedRun, RunError> {
    let stats = measurement.initial_row(stats)?;
    artifacts.record_scalar(&stats)?;
    let (field_snapshots, field_snapshot_count, provenance) = artifacts.finish();
    Ok(ExecutedRun {
        initial_magnetization: magnetization.clone(),
        result: RunResult {
            status: RunStatus::Completed,
            steps: vec![stats],
            final_magnetization: magnetization,
            completion: None,
        },
        field_snapshots,
        field_snapshot_count,
        auxiliary_artifacts: vec![measurement.into_artifact()?],
        provenance,
    })
}

pub(crate) fn measurement(run: &ExecutedRun) -> Result<Option<FieldSample>, serde_json::Error> {
    run.auxiliary_artifacts.iter().find(|artifact| artifact.relative_path == PATH)
        .map(|artifact| serde_json::from_slice(&artifact.bytes)).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_average_excludes_air_and_keeps_magnetic_zeros() {
        let field = [[1000.; 3], [0.; 3], [-2., 4., -6.]];
        let (mean, volume) = volume_average(&field, [0., 1., 3.].into_iter()).unwrap();
        assert_eq!(mean, [-1.5, 3., -4.5]);
        assert_eq!(volume, 4.);
    }

    #[test]
    fn volume_average_rejects_bad_support_and_nonfinite_components() {
        let field = [[1.; 3]];
        for weight in [0., -1., f64::NAN, f64::INFINITY] {
            assert!(volume_average(&field, [weight].into_iter()).is_err());
        }
        assert!(volume_average(&field, [1., 1.].into_iter()).is_err());
        assert!(volume_average(&[[f64::NAN; 3]], [1.].into_iter()).is_err());
    }
}
