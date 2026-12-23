//! Reads the existing certified nonlinear-orbit artifact contract.

use crate::autosave_storage::{AutosaveArtifactManifest, StageManifest};
use crate::types::RunError;
use fullmag_ir::{
    AutosaveFormatIR, AutosaveLayoutIR, FemPlanIR, FemWaveguideOrbitPlanIR, FloquetArcSelectionIR,
    FloquetArcStepSelectorIR, NonlinearOrbitMethodIR, NonlinearOrbitRegimeIR,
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
    requested_device: Option<String>,
    resolved_device: Option<String>,
    resolved_backend: Option<String>,
    resolved_precision: Option<String>,
    execution: Option<Value>,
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
struct BranchManifest {
    schema_version: String,
    state: String,
    points: String,
    point_count: usize,
    provenance: Value,
    #[serde(flatten)]
    additional: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
struct FrcRow {
    index: u64,
    angular_frequency_rad_s: f64,
    relative_llg_residual: f64,
    field_array: String,
    phase_samples_sha256: Option<String>,
}

pub(super) struct StoredOrbitPoint {
    pub index: u64,
    pub omega: f64,
    pub residual: f64,
    pub digest: String,
    phase_samples_sha256: Option<String>,
    pub current_density_a_per_m2: Option<f64>,
    stage_dir: PathBuf,
    stage: StageManifest,
}

pub(super) struct StoredOrbitSource {
    pub fem: FemPlanIR,
    pub parameters: fullmag_ir::NonlinearOrbitParametersIR,
    pub phase_count: usize,
    pub harmonics: u32,
    pub tolerance: f64,
    pub physics_digest: String,
    pub manifest_sha256: String,
    pub execution: Option<Value>,
    pub rf_cos: [f64; 3],
    pub rf_sin: [f64; 3],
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

fn validate_gpu_execution(value: &Value, expected_executor: &str) -> Result<(), RunError> {
    let bad = || invalid("GPU orbit source has a malformed or incomplete execution receipt");
    let (expected_solver, expected_solver_execution, minimum_linear_solve_count) =
        match expected_executor {
            "mfem_cuda_conservative_orbit_hbm_v1"
            | "mfem_cuda_driven_orbit_hbm_v1"
            | "mfem_cuda_autonomous_orbit_hbm_v1" => ("cusolverDnDgetrf_getrs", "cuda", 0),
            "mfem_cuda_fourier_hill_v1" => ("cusolverDnXgeev", "cuda_with_host_workspace", 2),
            _ => return Err(bad()),
        };
    let requested = value.get("requested_execution").ok_or_else(bad)?;
    let resolved = value.get("resolved_execution").ok_or_else(bad)?;
    let receipt = value.get("receipt").ok_or_else(bad)?;
    let branch = matches!(
        expected_executor,
        "mfem_cuda_driven_orbit_hbm_v1" | "mfem_cuda_autonomous_orbit_hbm_v1"
    );
    if (!branch && value.get("host_point_publication").is_some())
        || requested.get("device").and_then(Value::as_str) != Some("gpu")
        || requested.get("precision").and_then(Value::as_str) != Some("double")
        || requested.get("mode").and_then(Value::as_str) != Some("strict")
        || resolved.get("backend").and_then(Value::as_str) != Some("fem")
        || resolved.get("device").and_then(Value::as_str) != Some("gpu")
        || resolved.get("precision").and_then(Value::as_str) != Some("double")
        || resolved.get("executor").and_then(Value::as_str) != Some(expected_executor)
        || resolved.get("linear_solver").and_then(Value::as_str) != Some(expected_solver)
        || resolved.get("linear_solver_execution").and_then(Value::as_str)
            != Some(expected_solver_execution)
        || resolved.get("host_solver_fallback").and_then(Value::as_bool) != Some(false)
        || resolved.get("fallback") != Some(&Value::Null)
    {
        return Err(bad());
    }
    let ordinal = resolved.get("device_ordinal").and_then(Value::as_i64).ok_or_else(bad)?;
    let capability = resolved.get("compute_capability").and_then(Value::as_array).ok_or_else(bad)?;
    let uuid = resolved.get("device_uuid").and_then(Value::as_str).ok_or_else(bad)?;
    if !(0..=i64::from(i32::MAX)).contains(&ordinal)
        || capability.len() != 2
        || capability[0].as_u64() == Some(0)
        || capability.iter().any(|value| {
            value.as_u64().is_none_or(|n| n > u64::from(u32::MAX))
        })
        || uuid.len() != 32
        || uuid.bytes().all(|byte| byte == b'0')
        || !uuid.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        || receipt.get("abi_version").and_then(Value::as_u64) != Some(1)
        || receipt.get("struct_size").and_then(Value::as_u64) != Some(128)
        || receipt.get("precision").and_then(Value::as_str) != Some("double")
        || receipt.get("device_ordinal").and_then(Value::as_i64) != Some(ordinal)
        || receipt.get("device_uuid").and_then(Value::as_str) != Some(uuid)
        || receipt.get("compute_major").and_then(Value::as_u64)
            != capability.first().and_then(Value::as_u64)
        || receipt.get("compute_minor").and_then(Value::as_u64)
            != capability.get(1).and_then(Value::as_u64)
        || receipt.get("fallback_count").and_then(Value::as_u64) != Some(0)
        || receipt.get("kernel_count").and_then(Value::as_u64).unwrap_or_default() == 0
        || receipt
            .get("linear_solve_count")
            .and_then(Value::as_u64)
            .is_none_or(|count| count < minimum_linear_solve_count)
        || ["h2d_bytes", "d2h_bytes", "peak_workspace_bytes"]
            .iter()
            .any(|key| receipt.get(key).and_then(Value::as_u64).is_none())
        || [
            "preparation_seconds",
            "assembly_seconds",
            "iteration_seconds",
            "linear_solve_seconds",
            "total_seconds",
        ]
        .iter()
        .any(|key| {
            receipt
                .get(key)
                .and_then(Value::as_f64)
                .is_none_or(|value| !value.is_finite() || value < 0.0)
        })
        || receipt
            .get("total_seconds")
            .and_then(Value::as_f64)
            .is_none_or(|value| value <= 0.0)
    {
        return Err(bad());
    }
    Ok(())
}

// The synchronous callbacks finish before the native call can issue its
// execution receipt. Only the completed branch can carry this record.
fn validate_gpu_publication(
    execution: &Value,
    autonomous: bool,
    point_count: usize,
) -> Result<(), RunError> {
    let bad = || invalid("GPU point publication count or duration disagrees with the branch");
    let Some(publication) = execution.get("host_point_publication") else {
        // Driven GPU branches predate the optional publication timer.
        return if autonomous { Err(bad()) } else { Ok(()) };
    };
    let total = execution["receipt"]["total_seconds"].as_f64().ok_or_else(bad)?;
    let elapsed = publication["wall_seconds"].as_f64().ok_or_else(bad)?;
    if point_count == 0
        || publication["point_count"].as_u64() != Some(point_count as u64)
        || !total.is_finite()
        || total <= 0.0
        || !elapsed.is_finite()
        || !(0.0..=total).contains(&elapsed)
    {
        return Err(bad());
    }
    Ok(())
}

fn validate_branch_attributes(
    attrs: &Value,
    target: &str,
    point_provenance: &Value,
) -> Result<(), RunError> {
    if attrs["schema_version"] != "fullmag.stage_autosave.v1"
        || attrs["target"] != target
        || attrs.get("execution").is_some()
        || attrs.get("provenance") != Some(point_provenance)
    {
        return Err(invalid("orbit store attributes disagree with the published points"));
    }
    Ok(())
}

// Keep the ordinary typed decoder (including its duplicate-key checks).
// A null execution is also an illegal override of a branch-level receipt.
#[derive(Deserialize)]
struct PublishedPoint<T> {
    #[serde(default, rename = "execution", deserialize_with = "reject_point_execution")]
    _execution: (),
    #[serde(flatten)]
    point: T,
}

fn reject_point_execution<'de, D: serde::Deserializer<'de>>(_: D) -> Result<(), D::Error> {
    Err(serde::de::Error::custom("execution belongs to the completed orbit branch"))
}

fn validate_gpu_poisson_execution(value: &Value, plan: &FemPlanIR) -> Result<(), RunError> {
    let bad = || invalid("GPU FRC Poisson execution provenance is malformed or incomplete");
    let requested = value.get("requested_execution").ok_or_else(bad)?;
    let resolved = value.get("resolved_execution").ok_or_else(bad)?;
    let rhs = resolved
        .get("poisson_rhs_count")
        .and_then(Value::as_u64)
        .ok_or_else(bad)?;
    let residual = resolved
        .get("poisson_max_relative_residual")
        .and_then(Value::as_f64)
        .ok_or_else(bad)?;
    let tolerance = resolved
        .get("poisson_residual_tolerance")
        .and_then(Value::as_f64)
        .ok_or_else(bad)?;
    let aggregate_solves = value
        .pointer("/receipt/linear_solve_count")
        .and_then(Value::as_u64)
        .ok_or_else(bad)?;
    if !plan.enable_demag {
        if resolved.get("poisson_solver") != Some(&Value::Null)
            || resolved
                .get("poisson_solver_execution")
                .and_then(Value::as_str)
                != Some("none")
            || resolved.get("poisson_solver_kind").and_then(Value::as_str) != Some("none")
            || resolved
                .get("poisson_requested_policy_honored")
                .and_then(Value::as_bool)
                != Some(true)
            || rhs != 0
            || residual != 0.0
            || tolerance != 0.0
            || requested.get("demag_solver").is_some()
        {
            return Err(bad());
        }
        return Ok(());
    }
    let policy = plan.demag_solver_policy.clone().unwrap_or_default();
    if requested.get("demag_solver").and_then(Value::as_str) != Some(policy.solver.as_str())
        || requested
            .get("demag_preconditioner")
            .and_then(Value::as_str)
            != Some(policy.preconditioner.as_str())
        || requested
            .get("demag_relative_tolerance")
            .and_then(Value::as_f64)
            != Some(policy.rtol)
        || requested
            .get("demag_has_absolute_tolerance")
            .and_then(Value::as_bool)
            != Some(policy.atol.is_some())
        || requested.get("demag_absolute_tolerance") != Some(&json!(policy.atol))
        || requested
            .get("demag_max_iterations")
            .and_then(Value::as_u64)
            != Some(u64::from(policy.max_iterations))
        || resolved.get("poisson_solver").and_then(Value::as_str) != Some("cusolverDnDgetrf_getrs")
        || resolved
            .get("poisson_solver_execution")
            .and_then(Value::as_str)
            != Some("cuda")
        || resolved.get("poisson_solver_kind").and_then(Value::as_str) != Some("dense_direct")
        || resolved
            .get("poisson_requested_policy_honored")
            .and_then(Value::as_bool)
            != Some(false)
        || rhs == 0
        || aggregate_solves < rhs
        || tolerance != 1.0e-8
        || !residual.is_finite()
        || !(0.0..=tolerance).contains(&residual)
    {
        return Err(bad());
    }
    Ok(())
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

fn target_for(regime: NonlinearOrbitRegimeIR) -> (&'static str, AutosaveLayoutIR) {
    match regime {
        NonlinearOrbitRegimeIR::DrivenFrc => ("nonlinear_frc", AutosaveLayoutIR::Separate),
        NonlinearOrbitRegimeIR::AutoOscillator => {
            (crate::autonomous_orbit::TARGET, AutosaveLayoutIR::Separate)
        }
        NonlinearOrbitRegimeIR::ConservativeNnm => {
            ("nonlinear_orbit", AutosaveLayoutIR::Continuous)
        }
    }
}

// Completion is committed in the artifact index, then in the individual
// stage. Both must identify the same orbit before using a Floquet source.
fn orbit_stages(
    source: &Path,
    regime: NonlinearOrbitRegimeIR,
    count: usize,
    phase_count: usize,
) -> Result<Vec<StageManifest>, RunError> {
    let (target, layout) = target_for(regime);
    let index: AutosaveArtifactManifest = read_json(
        &source.join(format!("{target}.autosave.json")),
        MAX_JSON_BYTES,
    )?;
    if index.schema_version != "fullmag.stage_autosave.artifact.v1"
        || index.target != target
        || index.format != AutosaveFormatIR::Zarr
        || index.layout != layout
        || index.stages.len() != count
        || !index.stages.iter().enumerate().all(|(ordinal, m)| {
            m.schema_version == "fullmag.stage_autosave.v1"
                && m.complete
                && m.target == target
                && m.stage_id == "orbit"
                && m.stage_index == ordinal as u64
                && m.format == index.format
                && m.layout == layout
                && m.table_quantities.is_empty()
                && m.table_sample_count == 0
                && m.field_quantities == ["m"]
                && m.field_sample_count == phase_count as u64
                && m.provenance.is_some()
                && m.completion.is_none() == (layout == AutosaveLayoutIR::Separate)
        })
    {
        return Err(invalid(
            "orbit artifact and phase-array stage identities disagree",
        ));
    }
    Ok(index.stages)
}

fn check_single_orbit(
    source: &Path,
    stage: &StageManifest,
    phases: usize,
    residual: f64,
    tolerance: f64,
) -> Result<(), RunError> {
    let rows = orbit_stages(source, NonlinearOrbitRegimeIR::ConservativeNnm, 1, phases)?;
    if stage != &rows[0]
        || !stage.completion.as_ref().is_some_and(|c| {
            c.status == "completed"
                && c.converged
                && c.reason.is_none()
                && c.metric_name.as_deref() == Some("relative_llg_residual")
                && c.metric_value == Some(residual)
                && c.threshold == Some(tolerance)
        })
    {
        return Err(invalid("orbit completion and LLG certificate disagree"));
    }
    Ok(())
}

fn open_branch(
    source_dir: &Path,
    store: &Path,
    selector: &FloquetArcStepSelectorIR,
    regime: NonlinearOrbitRegimeIR,
) -> Result<(OrbitProvenance, Vec<StoredOrbitPoint>), RunError> {
    use crate::autonomous_orbit::{self, BranchStatistics, Record};
    let dc = regime == NonlinearOrbitRegimeIR::AutoOscillator;
    let (manifest, schema, minimum) = if dc {
        (
            autonomous_orbit::MANIFEST_FILE,
            "fullmag.autonomous_orbit.v1",
            1,
        )
    } else {
        ("frc_manifest.json", "fullmag.driven_frc.v1", 2)
    };
    let branch: BranchManifest = read_json(&store.join(manifest), MAX_JSON_BYTES)?;
    if branch.schema_version != schema
        || branch.state != "completed"
        || branch.points != crate::orbit_branch::INDEX_FILE
        || !(minimum..=10002).contains(&branch.point_count)
    {
        return Err(invalid(
            "the orbit branch lacks a complete accepted-point manifest",
        ));
    }
    check_indices(selector, branch.point_count)?;
    let source: OrbitProvenance =
        serde_json::from_value(branch.provenance.clone()).map_err(invalid)?;
    if source.parameters.regime != regime {
        return Err(invalid("orbit branch uses the wrong physical regime"));
    }
    source
        .parameters
        .validate()
        .map_err(|why| invalid(why.join("; ")))?;
    if dc {
        let auto = source
            .parameters
            .auto_oscillator
            .as_deref()
            .ok_or_else(|| invalid("2C current controls are missing"))?;
        if branch.point_count as u64 != autonomous_orbit::expected_points(auto)
            || branch.additional.get("reason") != Some(&Value::Null)
            || branch.provenance["regime"] != "auto_oscillator"
            || branch.provenance["phase_samples_digest"]
                != "sha256_concatenated_phase_chunks_le_f64"
        {
            return Err(invalid(
                "unexpected 2C branch length, state, or sample encoding",
            ));
        }
    }
    let stages = orbit_stages(
        source_dir,
        regime,
        branch.point_count,
        source.parameters.output_phase_count as usize,
    )?;
    let mut point_provenance = branch.provenance.clone();
    point_provenance
        .as_object_mut()
        .ok_or_else(|| invalid("orbit branch provenance must be an object"))?
        .remove("execution");
    if let Some(execution) = source.execution.as_ref() {
        validate_gpu_publication(execution, dc, branch.point_count)?;
        let attrs: Value = read_json(&store.join(".zattrs"), MAX_JSON_BYTES)?;
        validate_branch_attributes(&attrs, target_for(regime).0, &point_provenance)?;
    }
    let file = File::open(store.join(crate::orbit_branch::INDEX_FILE)).map_err(invalid)?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut points = Vec::new();
    let mut statistics = BranchStatistics::default();
    for stage in stages {
        let index = stage.stage_index;
        if stage.provenance.as_ref() != Some(&point_provenance) {
            return Err(invalid(
                "orbit point provenance disagrees with the certified branch",
            ));
        }
        line.clear();
        reader
            .by_ref()
            .take(16385)
            .read_until(b'\n', &mut line)
            .map_err(invalid)?;
        if line.len() > 16384 || !line.ends_with(b"\n") {
            return Err(invalid("invalid or unsealed orbit point index row"));
        }
        let stage_dir = format!("stages/stage_{index:04}_orbit");
        let expected_path = format!("{stage_dir}/fields/m");
        let (omega, residual, pin, current) = if dc {
            let row = serde_json::from_slice::<PublishedPoint<Record>>(&line)
                .map_err(invalid)?
                .point;
            let p = row.certificate;
            p.validate(&source.parameters, statistics.last())?;
            if p.index != index
                || row.field_array != expected_path
                || row.frequency_hz != p.angular_frequency_rad_s / std::f64::consts::TAU
                || row.period_s != std::f64::consts::TAU / p.angular_frequency_rad_s
                || row.phase_samples_sha256.len() != 64
                || !row
                    .phase_samples_sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit())
            {
                return Err(invalid("the 2C index does not match the saved orbit point"));
            }
            statistics.record(p);
            (
                p.angular_frequency_rad_s,
                p.relative_llgs_residual,
                Some(row.phase_samples_sha256),
                Some(p.current_density_a_per_m2),
            )
        } else {
            let row = serde_json::from_slice::<PublishedPoint<FrcRow>>(&line)
                .map_err(invalid)?
                .point;
            if row.index != index
                || row.field_array != expected_path
                || (source.execution.is_some()
                    && row.phase_samples_sha256.as_deref().is_none_or(|pin| {
                        pin.len() != 64 || !pin.bytes().all(|byte| byte.is_ascii_hexdigit())
                    }))
            {
                return Err(invalid(
                    "the FRC index does not match the saved orbit point",
                ));
            }
            (
                row.angular_frequency_rad_s,
                row.relative_llg_residual,
                row.phase_samples_sha256,
                None,
            )
        };
        require_point(omega, residual, source.parameters.llg_residual_rtol, index)?;
        if selected(selector, branch.point_count, index) {
            points.push(StoredOrbitPoint {
                index,
                omega,
                residual,
                digest: format!("{:x}", Sha256::digest(&line)),
                phase_samples_sha256: pin,
                current_density_a_per_m2: current,
                stage_dir: store.join(stage_dir),
                stage,
            });
        }
    }
    if !reader.fill_buf().map_err(invalid)?.is_empty() {
        return Err(invalid("the orbit index contains unsealed points"));
    }
    if dc {
        statistics.check_manifest(&Value::Object(branch.additional))?;
    }
    Ok((source, points))
}

impl StoredOrbitSource {
    pub fn open(
        source_dir: &Path,
        expected_stage_id: &str,
        selector: &FloquetArcStepSelectorIR,
    ) -> Result<Self, RunError> {
        use fullmag_ir::NonlinearOrbitRegimeIR::{AutoOscillator, ConservativeNnm, DrivenFrc};
        let frc = source_dir.join("nonlinear_frc.zarr");
        let conservative = source_dir.join("nonlinear_orbit.zarr");
        let auto = source_dir.join(format!("{}.zarr", crate::autonomous_orbit::TARGET));
        let (store, provenance, regime, points) =
            match (frc.exists(), conservative.exists(), auto.exists()) {
                (true, false, false) | (false, false, true) => {
                    let (store, regime) = if auto.exists() {
                        (auto, AutoOscillator)
                    } else {
                        (frc, DrivenFrc)
                    };
                    let (provenance, points) = open_branch(source_dir, &store, selector, regime)?;
                    (store, provenance, regime, points)
                }
                (false, true, false) => {
                    check_indices(selector, 1)?;
                    let stage_dir = conservative.join("stages/stage_0000_orbit");
                    let manifest_bytes =
                        read_bytes(&stage_dir.join("manifest.json"), MAX_JSON_BYTES)?;
                    let manifest: StageManifest =
                        serde_json::from_slice(&manifest_bytes).map_err(invalid)?;
                    let provenance: OrbitProvenance = serde_json::from_value(
                        manifest
                            .provenance
                            .clone()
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
                    check_single_orbit(
                        source_dir,
                        &manifest,
                        provenance.output_phase_count.unwrap_or_default(),
                        residual,
                        provenance.parameters.llg_residual_rtol,
                    )?;
                    let points = vec![StoredOrbitPoint {
                        index: 0,
                        omega,
                        residual,
                        digest: format!("{:x}", Sha256::digest(manifest_bytes)),
                        current_density_a_per_m2: None,
                        phase_samples_sha256: None,
                        stage_dir,
                        stage: manifest,
                    }];
                    (conservative, provenance, ConservativeNnm, points)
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
            || provenance.parameters.method != NonlinearOrbitMethodIR::HbmS2
            || regime != provenance.parameters.regime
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
        let mut fem: FemPlanIR = serde_json::from_value(plan_json).map_err(invalid)?;
        let (phase_count, physics_hash) = if regime == DrivenFrc {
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
            if regime == AutoOscillator {
                let raw_hash = format!("{:x}", Sha256::digest(&plan_bytes));
                let grid = provenance
                    .orbital_phase_rad
                    .ok_or_else(|| invalid("missing 2C phase grid"))?;
                if !is_uniform_phase_grid(&grid)
                    || provenance.resolved_plan_sha256.as_deref() != Some(raw_hash.as_str())
                    || raw_hash != plan_hash
                    || fem.use_consistent_mass != Some(false)
                    || !fem.mesh.periodic_boundary_pairs.is_empty()
                    || !fem.mesh.periodic_node_pairs.is_empty()
                {
                    return Err(invalid(
                        "the 2C plan, finite FEM domain, or phase grid disagrees with the source",
                    ));
                }
                let auto = provenance
                    .parameters
                    .auto_oscillator
                    .as_deref()
                    .ok_or_else(|| invalid("missing signed current"))?;
                let physics = crate::autonomous_orbit::normalized_physics_sha256(
                    &mut fem,
                    auto.current_density_a_per_m2,
                )?;
                (grid.count, format!("{physics:x}"))
            } else {
                (provenance.output_phase_count.unwrap_or_default(), plan_hash)
            }
        };
        if physics_hash != provenance.resolved_physics_sha256
            || phase_count != provenance.parameters.output_phase_count as usize
            || !(3..=128).contains(&phase_count)
        {
            return Err(invalid(
                "resolved physics digest or phase sample count disagrees with the orbit",
            ));
        }
        if fem.time_stage.study_kind != fullmag_ir::StudyKindIR::NonlinearDispersion
            || fem.time_stage.active_stage_id.as_deref() != Some(expected_stage_id)
            || fem.mesh.nodes.len() != provenance.node_count
            || fem.fe_order != 1
            || fem.precision != fullmag_ir::ExecutionPrecision::Double
        {
            return Err(invalid(
                "the resolved descriptor is not the expected native FEM P1 FP64 orbit",
            ));
        }
        let execution = provenance.execution.clone();
        if let Some(execution) = execution.as_ref() {
            if !matches!(regime, ConservativeNnm | DrivenFrc | AutoOscillator)
                || provenance.requested_device.as_deref() != Some("gpu")
                || provenance.resolved_device.as_deref() != Some("gpu")
                || provenance.resolved_backend.as_deref() != Some("fem")
                || provenance.resolved_precision.as_deref() != Some("double")
                || !fem
                    .mfem_device_string
                    .as_deref()
                    .is_some_and(|value| value.starts_with("cuda"))
            {
                return Err(invalid(
                    "GPU orbit provenance and resolved FEM device disagree",
                ));
            }
            let expected_executor = match regime {
                DrivenFrc => "mfem_cuda_driven_orbit_hbm_v1",
                AutoOscillator => "mfem_cuda_autonomous_orbit_hbm_v1",
                _ => "mfem_cuda_conservative_orbit_hbm_v1",
            };
            validate_gpu_execution(execution, expected_executor)?;
            if matches!(regime, DrivenFrc | AutoOscillator) {
                validate_gpu_poisson_execution(execution, &fem)?;
            }
            if fem.gpu_device_index.is_some_and(|index| {
                execution
                    .get("resolved_execution")
                    .and_then(|resolved| resolved.get("device_ordinal"))
                    .and_then(Value::as_i64)
                    != Some(i64::from(index))
            }) {
                return Err(invalid("GPU orbit receipt ordinal disagrees with its FEM plan"));
            }
        } else if fem.mfem_device_string.as_deref() != Some("cpu")
            || fem.gpu_device_index.is_some()
            || provenance.resolved_device.as_deref().is_some_and(|device| device != "cpu")
        {
            return Err(invalid("the resolved descriptor is not the expected native FEM CPU P1 FP64 orbit"));
        }
        let manifest_path = if regime == ConservativeNnm {
            points
                .first()
                .map(|point| point.stage_dir.join("manifest.json"))
                .ok_or_else(|| invalid("orbit source has no selected point"))?
        } else if regime == AutoOscillator {
            store.join(crate::autonomous_orbit::MANIFEST_FILE)
        } else {
            store.join("frc_manifest.json")
        };
        let manifest_sha256 = format!("{:x}", Sha256::digest(read_bytes(&manifest_path, MAX_JSON_BYTES)?));
        let parameters = provenance.parameters;
        Ok(Self {
            fem,
            harmonics: parameters.harmonics,
            tolerance: parameters.llg_residual_rtol,
            parameters,
            phase_count,
            physics_digest: physics_hash,
            manifest_sha256,
            execution,
            rf_cos,
            rf_sin,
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
        if !store.is_dir()
            || source_dir.join("nonlinear_frc.zarr").exists()
            || source_dir.join("nonlinear_auto_oscillator.zarr").exists()
        {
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
        let provenance: WaveguideOrbitProvenance = serde_json::from_value(
            manifest
                .provenance
                .clone()
                .ok_or_else(|| invalid("missing TW Bloch orbit provenance"))?,
        )
        .map_err(invalid)?;
        check_single_orbit(
            source_dir,
            &manifest,
            provenance.output_phase_count,
            provenance.relative_llg_residual,
            provenance.parameters.llg_residual_rtol,
        )?;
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
            return Err(invalid(
                "TW orbit frequency, residual or phase count is invalid",
            ));
        }

        let plan_bytes = read_bytes(&store.join(WAVEGUIDE_PLAN_NAME), MAX_JSON_BYTES)?;
        let raw_plan_hash = format!("{:x}", Sha256::digest(&plan_bytes));
        if raw_plan_hash != provenance.resolved_plan_sha256 {
            return Err(invalid(
                "TW resolved waveguide plan digest disagrees with provenance",
            ));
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
            return Err(invalid(
                "TW plan wave number disagrees with its authored global k vector",
            ));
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
            return Err(invalid(
                "TW cross-section mesh digest disagrees with its pinned plan",
            ));
        }
        let geometry_bytes = read_bytes(&store.join("waveguide_section.json"), MAX_JSON_BYTES)?;
        let saved_geometry: Value = serde_json::from_slice(&geometry_bytes).map_err(invalid)?;
        if fullmag_ir::canonical_ir_json_sha256(&saved_geometry).map_err(invalid)? != geometry_hash
        {
            return Err(invalid(
                "saved TW cross-section descriptor disagrees with its resolved plan",
            ));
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
        let array_metadata: Value = read_json(&stage_dir.join("fields/m/.zarray"), 16 * 1024)?;
        let chunk_phases = phase_chunk_rows(&array_metadata, provenance.output_phase_count, width);
        if manifest.field_sample_count != provenance.output_phase_count as u64
            || chunk_phases.is_none()
        {
            return Err(invalid(
                "TW orbit lacks the exact complete phase-array layout",
            ));
        }
        let point = StoredOrbitPoint {
            index: 0,
            omega: provenance.angular_frequency_rad_s,
            residual: provenance.relative_llg_residual,
            digest: format!("{:x}", Sha256::digest(manifest_bytes)),
            current_density_a_per_m2: None,
            phase_samples_sha256: None,
            stage_dir,
            stage: manifest,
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

/// Phases stored in one chunk of a complete, uncompressed orbit array. Older
/// stores keep one phase per chunk; newer ones group them to save files.
fn phase_chunk_rows(metadata: &Value, phase_count: usize, width: usize) -> Option<usize> {
    let rows = usize::try_from(metadata["chunks"][0].as_u64()?).ok()?;
    let valid = metadata["zarr_format"] == 2
        && metadata["dtype"] == "<f8"
        && metadata["order"] == "C"
        && metadata["shape"] == json!([phase_count, width])
        && metadata["chunks"] == json!([rows, width])
        && (1..=phase_count).contains(&rows)
        && metadata["compressor"].is_null()
        && metadata["filters"].is_null()
        && metadata["dimension_separator"] == ".";
    valid.then_some(rows)
}

fn read_dense_orbit_samples(
    point: &StoredOrbitPoint,
    phase_count: usize,
    nodes: usize,
) -> Result<(Vec<[f64; 3]>, String), RunError> {
    let manifest = read_json::<PublishedPoint<StageManifest>>(
        &point.stage_dir.join("manifest.json"),
        MAX_JSON_BYTES,
    )?
    .point;
    if manifest != point.stage
        || manifest.stage_id != "orbit"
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
    let chunk_rows = phase_chunk_rows(&metadata, phase_count, width)
        .ok_or_else(|| invalid("unexpected orbit array encoding"))?;
    let chunk_bytes = chunk_rows * width * 8;
    let mut frames = Vec::new();
    frames.try_reserve_exact(count / 3).map_err(invalid)?;
    let mut digest = Sha256::new();
    for (chunk, first_phase) in (0..phase_count).step_by(chunk_rows).enumerate() {
        let mut bytes = read_bytes(&array.join(format!("{chunk}.0")), chunk_bytes)?;
        if bytes.len() != chunk_bytes {
            return Err(invalid(format_args!(
                "point {} phase chunk {chunk} has the wrong size",
                point.index
            )));
        }
        // The last chunk may be padded; the digest covers real phases only.
        bytes.truncate((phase_count - first_phase).min(chunk_rows) * width * 8);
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
    let digest = format!("{:x}", digest.finalize());
    if point
        .phase_samples_sha256
        .as_ref()
        .is_some_and(|pin| pin != &digest)
    {
        return Err(invalid(format_args!(
            "point {} phase samples disagree with the published SHA-256",
            point.index
        )));
    }
    Ok((frames, digest))
}

fn check_indices(selector: &FloquetArcStepSelectorIR, point_count: usize) -> Result<(), RunError> {
    selector
        .validate_for_point_count(point_count as u64)
        .map_err(invalid)
}

#[cfg(test)]
mod tests {
    use super::{is_uniform_phase_grid, validate_gpu_execution, PhaseGrid};
    use serde_json::{json, Value};

    fn hill_execution() -> Value {
        json!({
            "requested_execution": {"device": "gpu", "precision": "double", "mode": "strict"},
            "resolved_execution": {
                "backend": "fem", "device": "gpu", "precision": "double",
                "executor": "mfem_cuda_fourier_hill_v1",
                "linear_solver": "cusolverDnXgeev",
                "linear_solver_execution": "cuda_with_host_workspace",
                "host_solver_fallback": false, "device_ordinal": 0,
                "compute_capability": [8, 6],
                "device_uuid": "01010101010101010101010101010101", "fallback": null
            },
            "receipt": {
                "abi_version": 1, "struct_size": 128, "precision": "double",
                "compute_major": 8, "compute_minor": 6, "device_ordinal": 0,
                "device_uuid": "01010101010101010101010101010101",
                "kernel_count": 1, "linear_solve_count": 2,
                "h2d_bytes": 0, "d2h_bytes": 0, "peak_workspace_bytes": 0,
                "fallback_count": 0, "preparation_seconds": 0.0,
                "assembly_seconds": 0.0, "iteration_seconds": 0.001,
                "linear_solve_seconds": 0.001, "total_seconds": 0.001
            }
        })
    }

    #[test]
    fn gpu_hill_source_requires_abi_valid_cuda_execution_without_cpu_fallback() {
        let valid = hill_execution();
        assert!(validate_gpu_execution(&valid, "mfem_cuda_fourier_hill_v1").is_ok());

        let mut too_few_solves = valid.clone();
        too_few_solves["receipt"]["linear_solve_count"] = json!(1);
        assert!(validate_gpu_execution(&too_few_solves, "mfem_cuda_fourier_hill_v1").is_err());

        let mut host_fallback = valid.clone();
        host_fallback["resolved_execution"]["host_solver_fallback"] = json!(true);
        assert!(validate_gpu_execution(&host_fallback, "mfem_cuda_fourier_hill_v1").is_err());

        let mut injected = valid.clone();
        injected["host_point_publication"] = json!({"point_count": 1, "wall_seconds": 0.0});
        assert!(validate_gpu_execution(&injected, "mfem_cuda_fourier_hill_v1").is_err());

        let mut wrong_abi = valid;
        wrong_abi["receipt"]["abi_version"] = json!(2);
        assert!(validate_gpu_execution(&wrong_abi, "mfem_cuda_fourier_hill_v1").is_err());
    }

    #[test]
    fn gpu_point_publication_is_timed_within_the_call_and_covers_the_entire_branch() {
        let mut execution = json!({"receipt": {"total_seconds": 0.5}});
        assert!(super::validate_gpu_publication(&execution, false, 5).is_ok());
        assert!(super::validate_gpu_publication(&execution, true, 1).is_err());
        for autonomous in [false, true] {
            for elapsed in [0.0, 0.1, 0.5] {
                execution["host_point_publication"] =
                    json!({"point_count": 1, "wall_seconds": elapsed});
                assert!(super::validate_gpu_publication(&execution, autonomous, 1).is_ok());
                assert!(super::validate_gpu_publication(&execution, autonomous, 2).is_err());
            }
            for bad in [
                json!(null),
                json!({}),
                json!({"point_count": true, "wall_seconds": 0}),
                json!({"point_count": 1.0, "wall_seconds": 0}),
                json!({"point_count": 1, "wall_seconds": false}),
                json!({"point_count": 1, "wall_seconds": -0.01}),
                json!({"point_count": 1, "wall_seconds": 0.51}),
            ] {
                execution["host_point_publication"] = bad;
                assert!(super::validate_gpu_publication(&execution, autonomous, 1).is_err());
            }
        }
    }

    #[test]
    fn branch_points_cannot_replace_the_final_execution_or_switch_plans() {
        let target = "nonlinear_frc";
        let provenance = json!({"parameters":{"harmonics": 3}, "resolved_device": "gpu"});
        let attrs = json!({
            "schema_version": "fullmag.stage_autosave.v1",
            "target": target,
            "provenance": provenance,
        });
        assert!(super::validate_branch_attributes(&attrs, target, &provenance).is_ok());
        let mut overridden = attrs.clone();
        overridden["execution"] = Value::Null;
        let mut injected = attrs.clone();
        injected["provenance"]["execution"] = hill_execution();
        let mut changed_plan = attrs.clone();
        changed_plan["provenance"]["parameters"]["harmonics"] = json!(4);
        for changed in [overridden, injected, changed_plan] {
            assert!(super::validate_branch_attributes(&changed, target, &provenance).is_err());
        }
        let mut row = json!({
            "index": 0, "angular_frequency_rad_s": 1.0, "relative_llg_residual": 0.0,
            "field_array": "stages/stage_0000_orbit/fields/m",
        });
        type Point = super::PublishedPoint<super::FrcRow>;
        assert_eq!(serde_json::from_value::<Point>(row.clone()).unwrap().point.index, 0);
        for bad in [Value::Null, hill_execution()] {
            row["execution"] = bad;
            assert!(serde_json::from_value::<Point>(row.clone()).is_err());
        }
    }

    #[test]
    fn gpu_receipt_requires_an_explicit_fallback_status_and_physical_device_identity() {
        let mut receipt = hill_execution();
        receipt["resolved_execution"].as_object_mut().unwrap().remove("fallback");
        assert!(validate_gpu_execution(&receipt, "mfem_cuda_fourier_hill_v1").is_err());
        for (field, value) in [
            ("device_uuid", json!("00000000000000000000000000000000")),
            ("compute_major", json!(0)),
            ("compute_minor", json!(1_u64 << 32)),
            ("device_ordinal", json!(1_u64 << 31)),
        ] {
            let mut bad = hill_execution();
            bad["receipt"][field] = value.clone();
            let resolved = &mut bad["resolved_execution"];
            match field {
                "compute_major" => resolved["compute_capability"][0] = value,
                "compute_minor" => resolved["compute_capability"][1] = value,
                _ => resolved[field] = value,
            }
            assert!(validate_gpu_execution(&bad, "mfem_cuda_fourier_hill_v1").is_err());
        }
    }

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

    #[test]
    fn orbit_source_requires_matching_complete_stage_and_artifact_manifests() {
        use crate::autosave_storage::{AutosaveArtifactManifest, StageManifest};
        use fullmag_ir::{AutosaveFormatIR, AutosaveLayoutIR, StageCompletionIR};
        let root = tempfile::tempdir().unwrap();
        let stage = StageManifest {
            schema_version: "fullmag.stage_autosave.v1".into(),
            target: "nonlinear_orbit".into(),
            stage_id: "orbit".into(),
            stage_index: 0,
            layout: AutosaveLayoutIR::Continuous,
            format: AutosaveFormatIR::Zarr,
            table_quantities: vec![],
            field_quantities: vec!["m".into()],
            table_sample_count: 0,
            field_sample_count: 16,
            complete: true,
            provenance: Some(serde_json::json!({"parameters":{"output_phase_count":16}})),
            completion: Some(StageCompletionIR {
                status: "completed".into(),
                converged: true,
                reason: None,
                metric: None,
                metric_name: Some("relative_llg_residual".into()),
                metric_value: Some(1e-10),
                threshold: Some(1e-8),
            }),
        };
        let save = |m: &StageManifest| {
            let index = AutosaveArtifactManifest {
                schema_version: "fullmag.stage_autosave.artifact.v1".into(),
                target: "nonlinear_orbit".into(),
                format: AutosaveFormatIR::Zarr,
                layout: AutosaveLayoutIR::Continuous,
                stages: vec![m.clone()],
            };
            std::fs::write(
                root.path().join("nonlinear_orbit.autosave.json"),
                serde_json::to_vec(&index).unwrap(),
            )
            .unwrap();
        };
        let check = |m: &StageManifest| super::check_single_orbit(root.path(), m, 16, 1e-10, 1e-8);
        assert!(check(&stage).is_err());
        save(&stage);
        check(&stage).unwrap();
        for change in 0..10 {
            let mut bad = stage.clone();
            let c = bad.completion.as_mut().unwrap();
            match change {
                0 => c.status = "cancelled".into(),
                1 => c.metric_value = Some(0.0),
                2 => c.threshold = Some(1e-2),
                3 => c.metric_name = Some("projected_residual".into()),
                4 => c.converged = false,
                5 => bad.complete = false,
                6 => bad.layout = AutosaveLayoutIR::Separate,
                7 => bad.field_quantities = vec!["h".into()],
                8 => bad.field_sample_count = 15,
                _ => bad.stage_id = "other".into(),
            }
            save(&bad);
            assert!(check(&stage).is_err(), "{change}");
            assert!(check(&bad).is_err(), "{change}");
        }
    }

    #[test]
    fn rejects_changed_phase_bytes_even_when_all_spins_are_still_unit_length() {
        use crate::orbit_branch::OrbitBranch;
        use std::fs;

        let dir = tempfile::tempdir().unwrap();
        let mut branch = OrbitBranch::new(
            dir.path(),
            "nonlinear_frc",
            &[true],
            8,
            serde_json::json!({}),
            b"{}",
        )
        .unwrap();
        let frames = crate::nonlinear_orbit::cone_seed(&[[0., 0., 1.]], 0.6, 8).unwrap();
        let checked = branch.checked_frames(0, frames.as_flattened()).unwrap();
        let pin = checked.phase_samples_sha256();
        branch
            .append(
                checked,
                &serde_json::json!({"index":0, "phase_samples_sha256":pin}),
            )
            .unwrap();
        let stage_dir = dir
            .path()
            .join("nonlinear_frc.zarr/stages/stage_0000_orbit");
        let point = super::StoredOrbitPoint {
            index: 0,
            omega: 1.,
            residual: 0.,
            digest: String::new(),
            current_density_a_per_m2: None,
            phase_samples_sha256: Some(pin),
            stage: super::read_json(&stage_dir.join("manifest.json"), super::MAX_JSON_BYTES)
                .unwrap(),
            stage_dir,
        };
        let (stored, _) = super::read_dense_orbit_samples(&point, 8, 1).unwrap();
        assert_eq!(stored, frames);
        let field = point.stage_dir.join("fields/m");
        let mut bytes = fs::read(field.join("0.0")).unwrap();
        bytes.copy_within(4 * 24..5 * 24, 0);
        fs::write(field.join("0.0"), bytes).unwrap();
        assert!(super::read_dense_orbit_samples(&point, 8, 1)
            .unwrap_err()
            .message
            .contains("SHA-256"));
    }

    #[test]
    fn hbm_selection_never_classifies_an_auto_oscillator_as_a_conservative_orbit() {
        use fullmag_ir::NonlinearOrbitRegimeIR::*;
        assert_eq!(
            super::target_for(AutoOscillator).0,
            "nonlinear_auto_oscillator"
        );
        assert_eq!(super::target_for(DrivenFrc).0, "nonlinear_frc");
        assert_eq!(super::target_for(ConservativeNnm).0, "nonlinear_orbit");
        assert_ne!(
            super::target_for(AutoOscillator).1,
            super::target_for(ConservativeNnm).1
        );
    }
}
