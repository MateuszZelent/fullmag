//! Reads the existing certified nonlinear-orbit artifact contract.

use crate::autosave_storage::StageManifest;
use crate::types::RunError;
use fullmag_ir::{
    FemPlanIR, FemWaveguideOrbitPlanIR, FloquetArcSelectionIR, FloquetArcStepSelectorIR,
    NonlinearOrbitMethodIR, NonlinearOrbitRegimeIR,
};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

const MAX_JSON_BYTES: usize = 128 * 1024 * 1024;
const MAX_FRAME_VALUES: usize = 4 * 1024 * 1024;
const PLAN_NAME: &str = "resolved_fem_orbit_plan.json";
const WAVEGUIDE_PLAN_NAME: &str = "resolved_fem_waveguide_orbit_plan.json";

#[derive(Deserialize)]
struct OrbitProvenance {
    schema_version: String,
    method: String,
    active_stage_id: String,
    resolved_plan_descriptor: String,
    resolved_physics_sha256: String,
    resolved_plan_sha256: Option<String>,
    node_count: usize,
    output_phase_count: Option<usize>,
    orbital_phase_rad: Option<PhaseGrid>,
    angular_frequency_rad_s: Option<f64>,
    relative_llg_residual: Option<f64>,
    laboratory_rf_cos_a_per_m: Option<[f64; 3]>,
    laboratory_rf_sin_a_per_m: Option<[f64; 3]>,
    parameters: fullmag_ir::NonlinearOrbitParametersIR,
}

#[derive(Deserialize)]
struct WaveguideOrbitProvenance {
    schema_version: String,
    method: String,
    active_stage_id: Option<String>,
    resolved_plan_descriptor: String,
    resolved_plan_sha256: String,
    resolved_physics_sha256: String,
    resolved_mesh_sha256: String,
    mesh_descriptor: String,
    node_count: usize,
    output_phase_count: usize,
    angular_frequency_rad_s: f64,
    relative_llg_residual: f64,
    wavevector_rad_per_m: [f64; 3],
    signed_wave_number_rad_per_m: f64,
    parameters: fullmag_ir::NonlinearOrbitParametersIR,
}

#[derive(Clone, Copy, Deserialize)]
struct PhaseGrid {
    start: f64,
    step: f64,
    count: usize,
}

#[derive(Deserialize)]
struct FrcManifest {
    schema_version: String,
    state: String,
    points: String,
    point_count: usize,
    provenance: OrbitProvenance,
}

#[derive(Deserialize)]
struct FrcRow {
    index: u64,
    angular_frequency_rad_s: f64,
    relative_llg_residual: f64,
    field_array: String,
}

pub(super) struct StoredOrbitPoint {
    pub index: u64,
    pub omega: f64,
    pub residual: f64,
    pub digest: String,
    stage_dir: PathBuf,
}

pub(super) struct StoredOrbitSource {
    pub fem: FemPlanIR,
    pub parameters: fullmag_ir::NonlinearOrbitParametersIR,
    pub phase_count: usize,
    pub harmonics: u32,
    pub tolerance: f64,
    pub physics_digest: String,
    pub rf_cos: [f64; 3],
    pub rf_sin: [f64; 3],
    pub driven: bool,
    pub points: Vec<StoredOrbitPoint>,
}

pub(super) struct StoredWaveguideOrbitSource {
    pub plan: FemWaveguideOrbitPlanIR,
    pub parameters: fullmag_ir::NonlinearOrbitParametersIR,
    pub phase_count: usize,
    pub harmonics: u32,
    pub tolerance: f64,
    pub physics_digest: String,
    pub point: StoredOrbitPoint,
}

fn invalid(message: impl std::fmt::Display) -> RunError {
    RunError {
        message: format!("floquet_stability source: {message}"),
    }
}

fn read_bytes(path: &Path, max_bytes: usize) -> Result<Vec<u8>, RunError> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(max_bytes as u64 + 1).read_to_end(&mut bytes))
        .map_err(|error| invalid(format_args!("{}: {error}", path.display())))?;
    if bytes.len() > max_bytes {
        return Err(invalid(format_args!(
            "{} exceeds the orbit input size limit",
            path.display()
        )));
    }
    Ok(bytes)
}

fn read_json<T: DeserializeOwned>(path: &Path, max_bytes: usize) -> Result<T, RunError> {
    serde_json::from_slice(&read_bytes(path, max_bytes)?)
        .map_err(|error| invalid(format_args!("{}: {error}", path.display())))
}

fn selected(selector: &FloquetArcStepSelectorIR, count: usize, index: u64) -> bool {
    match selector {
        FloquetArcStepSelectorIR::Selection(FloquetArcSelectionIR::All) => true,
        FloquetArcStepSelectorIR::Selection(FloquetArcSelectionIR::Last) => {
            index + 1 == count as u64
        }
        FloquetArcStepSelectorIR::Indices(indices) => indices.binary_search(&index).is_ok(),
    }
}

fn is_uniform_phase_grid(grid: &PhaseGrid) -> bool {
    if grid.count == 0 || !grid.start.is_finite() || !grid.step.is_finite() {
        return false;
    }
    let expected_step = std::f64::consts::TAU / grid.count as f64;
    grid.start == 0.0 && expected_step.is_finite() && (grid.step - expected_step).abs() <= 1.0e-14
}

fn require_point(omega: f64, residual: f64, tolerance: f64, index: u64) -> Result<(), RunError> {
    if omega.is_finite() && omega > 0.0 && (0.0..=tolerance).contains(&residual) {
        Ok(())
    } else {
        Err(invalid(format_args!(
            "point {index} has an invalid frequency or LLG certificate"
        )))
    }
}

impl StoredOrbitSource {
    pub fn open(
        source_dir: &Path,
        expected_stage_id: &str,
        selector: &FloquetArcStepSelectorIR,
    ) -> Result<Self, RunError> {
        let frc = source_dir.join("nonlinear_frc.zarr");
        let conservative = source_dir.join("nonlinear_orbit.zarr");
        let (store, provenance, driven, points) = match (frc.is_dir(), conservative.is_dir()) {
            (true, false) => {
                let branch: FrcManifest =
                    read_json(&frc.join("frc_manifest.json"), MAX_JSON_BYTES)?;
                if branch.schema_version != "fullmag.driven_frc.v1"
                    || branch.state != "completed"
                    || branch.points != "points.jsonl"
                    || !(1..=10002).contains(&branch.point_count)
                {
                    return Err(invalid(
                        "the FRC branch lacks a complete accepted-point manifest",
                    ));
                }
                check_indices(selector, branch.point_count)?;
                let file = File::open(frc.join("points.jsonl")).map_err(invalid)?;
                let mut reader = BufReader::new(file);
                let mut points = Vec::new();
                let mut line = Vec::new();
                for index in 0..branch.point_count as u64 {
                    line.clear();
                    reader
                        .by_ref()
                        .take(16385)
                        .read_until(b'\n', &mut line)
                        .map_err(invalid)?;
                    if line.len() > 16384 || !line.ends_with(b"\n") {
                        return Err(invalid("invalid or unsealed FRC point index row"));
                    }
                    let row: FrcRow = serde_json::from_slice(&line).map_err(invalid)?;
                    let stage_dir = format!("stages/stage_{index:04}_orbit");
                    if row.index != index || row.field_array != format!("{stage_dir}/fields/m") {
                        return Err(invalid(
                            "the FRC index does not match the saved orbit point",
                        ));
                    }
                    require_point(
                        row.angular_frequency_rad_s,
                        row.relative_llg_residual,
                        branch.provenance.parameters.llg_residual_rtol,
                        index,
                    )?;
                    if selected(selector, branch.point_count, index) {
                        points.push(StoredOrbitPoint {
                            index,
                            omega: row.angular_frequency_rad_s,
                            residual: row.relative_llg_residual,
                            digest: format!("{:x}", Sha256::digest(&line)),
                            stage_dir: frc.join(stage_dir),
                        });
                    }
                }
                if !reader.fill_buf().map_err(invalid)?.is_empty() {
                    return Err(invalid("the FRC index contains unsealed points"));
                }
                (frc, branch.provenance, true, points)
            }
            (false, true) => {
                check_indices(selector, 1)?;
                let stage_dir = conservative.join("stages/stage_0000_orbit");
                let manifest_bytes = read_bytes(&stage_dir.join("manifest.json"), MAX_JSON_BYTES)?;
                let manifest: StageManifest =
                    serde_json::from_slice(&manifest_bytes).map_err(invalid)?;
                if !manifest.complete
                    || !manifest
                        .completion
                        .is_some_and(|completion| completion.converged)
                {
                    return Err(invalid("the conservative orbit was not certified"));
                }
                let provenance: OrbitProvenance = serde_json::from_value(
                    manifest
                        .provenance
                        .ok_or_else(|| invalid("missing conservative orbit provenance"))?,
                )
                .map_err(invalid)?;
                if provenance.method != "hbm_s2" {
                    return Err(invalid(
                        "TW-Bloch sidebands require the waveguide variational field provider",
                    ));
                }
                let omega = provenance.angular_frequency_rad_s.unwrap_or_default();
                let residual = provenance.relative_llg_residual.unwrap_or(f64::INFINITY);
                require_point(omega, residual, provenance.parameters.llg_residual_rtol, 0)?;
                let points = vec![StoredOrbitPoint {
                    index: 0,
                    omega,
                    residual,
                    digest: format!("{:x}", Sha256::digest(manifest_bytes)),
                    stage_dir,
                }];
                (conservative, provenance, false, points)
            }
            _ => {
                return Err(invalid(
                    "expected exactly one nonlinear orbit store in the source stage",
                ))
            }
        };

        if provenance.schema_version != "fullmag.nonlinear_spin_wave_orbit.v1"
            || provenance.active_stage_id != expected_stage_id
            || provenance.method != "hbm_s2"
            || provenance.resolved_plan_descriptor != PLAN_NAME
            || driven
                != (provenance.parameters.regime == fullmag_ir::NonlinearOrbitRegimeIR::DrivenFrc)
        {
            return Err(invalid(
                "orbit identity, method or regime disagrees with the source stage",
            ));
        }
        provenance
            .parameters
            .validate()
            .map_err(|errors| invalid(errors.join("; ")))?;
        let rf_cos = provenance.laboratory_rf_cos_a_per_m.unwrap_or([0.0; 3]);
        let rf_sin = provenance.laboratory_rf_sin_a_per_m.unwrap_or([0.0; 3]);
        let plan_bytes = read_bytes(&store.join(PLAN_NAME), MAX_JSON_BYTES)?;
        let plan_json: Value = serde_json::from_slice(&plan_bytes).map_err(invalid)?;
        let plan_hash = fullmag_ir::canonical_ir_json_sha256(&plan_json).map_err(invalid)?;
        let (phase_count, physics_hash) = if driven {
            let raw_hash = format!("{:x}", Sha256::digest(&plan_bytes));
            if provenance.resolved_plan_sha256.as_deref() != Some(raw_hash.as_str())
                || raw_hash != plan_hash
                || (rf_cos == [0.0; 3] && rf_sin == [0.0; 3])
            {
                return Err(invalid(
                    "FRC descriptor or laboratory RF quadratures disagree with their pins",
                ));
            }
            let grid = provenance
                .orbital_phase_rad
                .ok_or_else(|| invalid("FRC phase grid is absent"))?;
            if !is_uniform_phase_grid(&grid) {
                return Err(invalid(
                    "FRC requires a uniform phase grid starting at zero",
                ));
            }
            let hash = fullmag_ir::canonical_ir_json_sha256(&json!({
                "fem_plan_sha256": raw_hash,
                "laboratory_rf_cos_a_per_m": rf_cos,
                "laboratory_rf_sin_a_per_m": rf_sin,
            }))
            .map_err(invalid)?;
            (grid.count, hash)
        } else {
            if rf_cos != [0.0; 3] || rf_sin != [0.0; 3] {
                return Err(invalid(
                    "autonomous orbit unexpectedly carries laboratory RF",
                ));
            }
            (provenance.output_phase_count.unwrap_or_default(), plan_hash)
        };
        if physics_hash != provenance.resolved_physics_sha256
            || phase_count != provenance.parameters.output_phase_count as usize
            || !(3..=128).contains(&phase_count)
        {
            return Err(invalid(
                "resolved physics digest or phase sample count disagrees with the orbit",
            ));
        }
        let fem: FemPlanIR = serde_json::from_value(plan_json).map_err(invalid)?;
        if fem.time_stage.study_kind != fullmag_ir::StudyKindIR::NonlinearDispersion
            || fem.time_stage.active_stage_id.as_deref() != Some(expected_stage_id)
            || fem.mesh.nodes.len() != provenance.node_count
            || fem.fe_order != 1
            || fem.precision != fullmag_ir::ExecutionPrecision::Double
            || fem.mfem_device_string.as_deref() != Some("cpu")
            || fem.gpu_device_index.is_some()
        {
            return Err(invalid(
                "the resolved descriptor is not the expected native FEM CPU P1 FP64 orbit",
            ));
        }
        let parameters = provenance.parameters;
        Ok(Self {
            fem,
            harmonics: parameters.harmonics,
            tolerance: parameters.llg_residual_rtol,
            parameters,
            phase_count,
            physics_digest: physics_hash,
            rf_cos,
            rf_sin,
            driven,
            points,
        })
    }

    pub fn read_samples(
        &self,
        point: &StoredOrbitPoint,
    ) -> Result<(Vec<[f64; 3]>, String), RunError> {
        read_dense_orbit_samples(point, self.phase_count, self.fem.mesh.nodes.len())
    }
}

impl StoredWaveguideOrbitSource {
    pub fn open(
        source_dir: &Path,
        expected_stage_id: &str,
        selector: &FloquetArcStepSelectorIR,
        expected_plan: &FemWaveguideOrbitPlanIR,
    ) -> Result<Self, RunError> {
        let store = source_dir.join("nonlinear_orbit.zarr");
        if !store.is_dir() || source_dir.join("nonlinear_frc.zarr").exists() {
            return Err(invalid(
                "TW Bloch Floquet requires exactly one completed conservative orbit store",
            ));
        }
        check_indices(selector, 1)?;
        if !selected(selector, 1, 0) {
            return Err(invalid(
                "arc_step_selector does not select the single TW Bloch orbit",
            ));
        }
        let stage_dir = store.join("stages/stage_0000_orbit");
        let manifest_bytes = read_bytes(&stage_dir.join("manifest.json"), MAX_JSON_BYTES)?;
        let manifest: StageManifest = serde_json::from_slice(&manifest_bytes).map_err(invalid)?;
        if manifest.stage_id != "orbit"
            || manifest.stage_index != 0
            || !manifest.complete
            || !manifest
                .completion
                .is_some_and(|completion| completion.status == "completed" && completion.converged)
        {
            return Err(invalid("the TW Bloch orbit was not fully certified"));
        }
        let provenance: WaveguideOrbitProvenance = serde_json::from_value(
            manifest
                .provenance
                .ok_or_else(|| invalid("missing TW Bloch orbit provenance"))?,
        )
        .map_err(invalid)?;
        if provenance.schema_version != "fullmag.nonlinear_spin_wave_orbit.v1"
            || provenance.method != "tw_bloch_s2"
            || provenance.active_stage_id.as_deref() != Some(expected_stage_id)
            || provenance.resolved_plan_descriptor != WAVEGUIDE_PLAN_NAME
            || provenance.mesh_descriptor != "waveguide_section.json"
            || provenance.parameters.method != NonlinearOrbitMethodIR::TwBlochS2
            || provenance.parameters.regime != NonlinearOrbitRegimeIR::ConservativeNnm
        {
            return Err(invalid(
                "TW orbit source stage, method, regime or plan descriptor disagrees with the compiled stage",
            ));
        }
        provenance
            .parameters
            .validate()
            .map_err(|errors| invalid(errors.join("; ")))?;
        let orbit_request = provenance
            .parameters
            .waveguide
            .as_deref()
            .ok_or_else(|| invalid("TW orbit parameters have no waveguide request"))?;
        if !provenance.angular_frequency_rad_s.is_finite()
            || provenance.angular_frequency_rad_s <= 0.0
            || !(0.0..=provenance.parameters.llg_residual_rtol)
                .contains(&provenance.relative_llg_residual)
            || provenance.output_phase_count != provenance.parameters.output_phase_count as usize
            || !(3..=128).contains(&provenance.output_phase_count)
        {
            return Err(invalid("TW orbit frequency, residual or phase count is invalid"));
        }

        let plan_bytes = read_bytes(&store.join(WAVEGUIDE_PLAN_NAME), MAX_JSON_BYTES)?;
        let raw_plan_hash = format!("{:x}", Sha256::digest(&plan_bytes));
        if raw_plan_hash != provenance.resolved_plan_sha256 {
            return Err(invalid("TW resolved waveguide plan digest disagrees with provenance"));
        }
        let plan_json: Value = serde_json::from_slice(&plan_bytes).map_err(invalid)?;
        let plan_hash = fullmag_ir::canonical_ir_json_sha256(&plan_json).map_err(invalid)?;
        let plan: FemWaveguideOrbitPlanIR = serde_json::from_value(plan_json).map_err(invalid)?;
        if plan_hash != provenance.resolved_physics_sha256
            || plan != *expected_plan
            || plan.wave_number_rad_per_m == 0.0
            || plan.reference_m_xyz.len() != provenance.node_count
            || plan.reference_m_xyz.len() != plan.nodes_uv_m.len()
            || plan.wave_number_rad_per_m != provenance.signed_wave_number_rad_per_m
            || orbit_request.k_vector_rad_per_m != provenance.wavevector_rad_per_m
            || orbit_request.frame != plan.frame
        {
            return Err(invalid(
                "TW resolved physics plan or source k vector disagrees with its pinned provenance",
            ));
        }
        let frame = fullmag_ir::validate_waveguide_frame(plan.frame).map_err(invalid)?;
        let signed_k = frame
            .project_global_k(orbit_request.k_vector_rad_per_m)
            .map_err(invalid)?
            .signed_k_rad_per_m();
        if signed_k != plan.wave_number_rad_per_m {
            return Err(invalid("TW plan wave number disagrees with its authored global k vector"));
        }
        let geometry: Value = json!({
            "schema_version": "fullmag.waveguide_orbit_section.v1",
            "frame": &plan.frame,
            "nodes_uv_m": &plan.nodes_uv_m,
            "triangles": &plan.triangles,
            "magnetic_element_mask": &plan.magnetic_element_mask,
            "outer_dirichlet_edges": &plan.outer_dirichlet_edges
        });
        let geometry_hash = fullmag_ir::canonical_ir_json_sha256(&geometry).map_err(invalid)?;
        if geometry_hash != provenance.resolved_mesh_sha256 {
            return Err(invalid("TW cross-section mesh digest disagrees with its pinned plan"));
        }
        let geometry_bytes = read_bytes(&store.join("waveguide_section.json"), MAX_JSON_BYTES)?;
        let saved_geometry: Value = serde_json::from_slice(&geometry_bytes).map_err(invalid)?;
        if fullmag_ir::canonical_ir_json_sha256(&saved_geometry).map_err(invalid)? != geometry_hash {
            return Err(invalid("saved TW cross-section descriptor disagrees with its resolved plan"));
        }
        let width = plan
            .nodes_uv_m
            .len()
            .checked_mul(3)
            .ok_or_else(|| invalid("TW orbit width overflow"))?;
        let value_count = width
            .checked_mul(provenance.output_phase_count)
            .filter(|&count| count > 0 && count <= MAX_FRAME_VALUES)
            .ok_or_else(|| invalid("TW orbit phase array exceeds the Floquet input budget"))?;
        let array_metadata: Value = read_json(
            &stage_dir.join("fields/m/.zarray"),
            16 * 1024,
        )?;
        if manifest.field_sample_count != provenance.output_phase_count as u64
            || array_metadata["zarr_format"] != 2
            || array_metadata["dtype"] != "<f8"
            || array_metadata["order"] != "C"
            || array_metadata["shape"] != json!([provenance.output_phase_count, width])
            || array_metadata["chunks"] != json!([1, width])
            || !array_metadata["compressor"].is_null()
            || !array_metadata["filters"].is_null()
            || array_metadata["dimension_separator"] != "."
        {
            return Err(invalid("TW orbit lacks the exact complete phase-array layout"));
        }
        let point = StoredOrbitPoint {
            index: 0,
            omega: provenance.angular_frequency_rad_s,
            residual: provenance.relative_llg_residual,
            digest: format!("{:x}", Sha256::digest(manifest_bytes)),
            stage_dir,
        };
        let _ = value_count;
        let parameters = provenance.parameters;
        let phase_count = provenance.output_phase_count;
        let harmonics = parameters.harmonics;
        let tolerance = parameters.llg_residual_rtol;
        Ok(Self {
            plan,
            parameters,
            phase_count,
            harmonics,
            tolerance,
            physics_digest: plan_hash,
            point,
        })
    }

    pub fn read_samples(&self) -> Result<(Vec<[f64; 3]>, String), RunError> {
        read_dense_orbit_samples(&self.point, self.phase_count, self.plan.nodes_uv_m.len())
    }
}

fn read_dense_orbit_samples(
    point: &StoredOrbitPoint,
    phase_count: usize,
    nodes: usize,
) -> Result<(Vec<[f64; 3]>, String), RunError> {
    let manifest: StageManifest = read_json(&point.stage_dir.join("manifest.json"), MAX_JSON_BYTES)?;
    if manifest.stage_id != "orbit"
        || !manifest.complete
        || manifest.stage_index != point.index
        || manifest.field_sample_count != phase_count as u64
    {
        return Err(invalid(format_args!(
            "point {} has no complete phase array",
            point.index
        )));
    }
    let width = nodes
        .checked_mul(3)
        .ok_or_else(|| invalid("invalid orbit width"))?;
    let count = width
        .checked_mul(phase_count)
        .filter(|&count| count > 0 && count <= MAX_FRAME_VALUES)
        .ok_or_else(|| invalid("the source phase array exceeds the Floquet input budget"))?;
    let array = point.stage_dir.join("fields/m");
    let metadata: Value = read_json(&array.join(".zarray"), 16 * 1024)?;
    if metadata["zarr_format"] != 2
        || metadata["dtype"] != "<f8"
        || metadata["order"] != "C"
        || metadata["shape"] != json!([phase_count, width])
        || metadata["chunks"] != json!([1, width])
        || !metadata["compressor"].is_null()
        || !metadata["filters"].is_null()
        || metadata["dimension_separator"] != "."
    {
        return Err(invalid("unexpected orbit array encoding"));
    }
    let mut frames = Vec::new();
    frames.try_reserve_exact(count / 3).map_err(invalid)?;
    let mut digest = Sha256::new();
    for phase in 0..phase_count {
        let bytes = read_bytes(&array.join(format!("{phase}.0")), width * 8)?;
        if bytes.len() != width * 8 {
            return Err(invalid(format_args!(
                "point {} phase {phase} has the wrong width",
                point.index
            )));
        }
        digest.update(&bytes);
        for spin in bytes.chunks_exact(24) {
            let m = std::array::from_fn(|axis| {
                let start = 8 * axis;
                f64::from_le_bytes(
                    spin[start..start + 8]
                        .try_into()
                        .expect("fixed chunk width"),
                )
            });
            if m.iter().any(|value| !value.is_finite()) {
                return Err(invalid("non-finite orbit sample"));
            }
            frames.push(m);
        }
    }
    Ok((frames, format!("{:x}", digest.finalize())))
}

fn check_indices(selector: &FloquetArcStepSelectorIR, point_count: usize) -> Result<(), RunError> {
    if let FloquetArcStepSelectorIR::Indices(indices) = selector {
        if indices
            .last()
            .is_none_or(|&index| index >= point_count as u64)
        {
            return Err(invalid(
                "arc_step_selector refers to a point missing from the completed branch",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{is_uniform_phase_grid, PhaseGrid};

    #[test]
    fn phase_grid_rejects_nonfinite_and_zero_count_metadata() {
        let valid = PhaseGrid {
            start: 0.0,
            step: std::f64::consts::TAU / 4.0,
            count: 4,
        };
        assert!(is_uniform_phase_grid(&valid));
        assert!(!is_uniform_phase_grid(&PhaseGrid {
            step: f64::NAN,
            ..valid
        }));
        assert!(!is_uniform_phase_grid(&PhaseGrid {
            step: f64::INFINITY,
            ..valid
        }));
        assert!(!is_uniform_phase_grid(&PhaseGrid { count: 0, ..valid }));
    }
}
