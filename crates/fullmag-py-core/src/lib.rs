use fullmag_application::{DocumentMode, FileProjectRepository, ProjectApplication, ProjectSource};
use fullmag_engine::fem::MeshTopology;
use fullmag_engine::fem_solution_transfer::{normalize_unit_vectors, transfer_fem_field_to_grid};
use fullmag_ir::{
    validate_mesh_for_execution, AutosaveFormatIR, BackendPlanIR, ExistingOutputIR, MeshIR,
    OutputDataFormatIR, OutputStorageIR, ProblemIR, TempCleanupIR, TextureMappingIR,
    TextureProjectionMode,
};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod mixed_certificate;

static OUTPUT_STORAGE_RUN_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[pyfunction]
fn validate_ir_json(ir_json: &str) -> PyResult<bool> {
    let ir: ProblemIR =
        serde_json::from_str(ir_json).map_err(|err| PyValueError::new_err(err.to_string()))?;
    ir.validate()
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;
    Ok(true)
}

#[pyfunction]
fn validate_mesh_ir_json(mesh_ir_json: &str) -> PyResult<bool> {
    let mesh: MeshIR =
        serde_json::from_str(mesh_ir_json).map_err(|err| PyValueError::new_err(err.to_string()))?;
    validate_mesh_for_execution(&mesh)
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;
    Ok(true)
}

/// Open a `.fms` project definition through the shared application boundary.
///
/// This is deliberately an inspect/open operation: it parses the project and
/// migration report without restoring a runtime session or starting a solve.
#[pyfunction]
fn open_project_json(path: String) -> PyResult<String> {
    let mut application = ProjectApplication::new(FileProjectRepository::new());
    let opened = application
        .open(ProjectSource::Path(PathBuf::from(&path)))
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let view = opened.view;
    let mode = match view.mode {
        DocumentMode::ReadWrite => serde_json::json!({"kind": "read_write"}),
        DocumentMode::ReadOnly { reason } => {
            serde_json::json!({"kind": "read_only", "reason": reason})
        }
    };
    let migration = serde_json::json!({
        "source_schema": view.migration.source_schema,
        "target_schema": view.migration.target_schema,
        "migrated": view.migration.migrated,
        "can_write": view.migration.can_write,
        "warnings": view.migration.warnings,
        "preserved_paths": view.migration.preserved_paths,
    });
    serde_json::to_string(&serde_json::json!({
        "operation": "open_project",
        "path": path,
        "project_id": view.project_id,
        "schema_version": view.schema_version,
        "revision": view.revision,
        "dirty": view.dirty,
        "mode": mode,
        "migration": migration,
        "runtime": "untouched",
    }))
    .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Short-lived parameter trials use the same validated plan as archived studies.
#[pyfunction]
#[pyo3(signature = (ir_json, k_min=None, k_max=None))]
fn solve_bdmm_json(
    py: Python<'_>, ir_json: &str, k_min: Option<f64>, k_max: Option<f64>,
) -> PyResult<String> {
    let problem: ProblemIR = serde_json::from_str(ir_json)
        .map_err(|error| PyValueError::new_err(error.to_string()))?;
    let window = match (k_min, k_max) {
        (None, None) => None,
        (Some(lo), Some(hi)) => Some([lo, hi]),
        _ => return Err(PyValueError::new_err("BDMM requires both wavevector bounds")),
    };
    py.detach(move || fullmag_runner::solve_bdmm_spectrum_json(&problem, window))
        .map_err(|error| PyValueError::new_err(error.to_string()))
}

/// Run a ProblemIR JSON through the reference runner with owned project storage.
#[pyfunction]
#[pyo3(signature = (
    ir_json,
    until_seconds,
    output_dir = None,
    temp_dir = None,
    data_format = None,
    temp_cleanup = None,
    existing_output = None
))]
fn run_problem_json(
    ir_json: &str,
    until_seconds: f64,
    output_dir: Option<String>,
    temp_dir: Option<String>,
    data_format: Option<String>,
    temp_cleanup: Option<String>,
    existing_output: Option<String>,
) -> PyResult<String> {
    let mut ir: ProblemIR =
        serde_json::from_str(ir_json).map_err(|err| PyValueError::new_err(err.to_string()))?;
    let has_authored_output_storage =
        ir.problem_meta.runtime_metadata.contains_key("output_storage");
    let explicit_data_format = data_format.is_some();
    let mut settings = match ir.problem_meta.runtime_metadata.get("output_storage") {
        Some(value) => serde_json::from_value::<OutputStorageIR>(value.clone())
            .map_err(|err| PyValueError::new_err(format!("invalid output_storage: {err}")))?,
        None => OutputStorageIR::default(),
    };
    if !has_authored_output_storage && !explicit_data_format {
        if let Some(stage_autosave) = ir.study.sampling().stage_autosave.as_ref() {
            settings.data_format = match stage_autosave.format {
                AutosaveFormatIR::Zarr => OutputDataFormatIR::Zarr,
                AutosaveFormatIR::Hdf5 => OutputDataFormatIR::Hdf5,
                AutosaveFormatIR::Txt => settings.data_format,
            };
        }
    }

    if let Some(path) = resolve_explicit_path(output_dir)? {
        settings.output_dir = Some(path);
    }
    if let Some(path) = resolve_explicit_path(temp_dir)? {
        settings.temp_dir = Some(path);
    }
    if let Some(value) = data_format {
        settings.data_format = parse_data_format(&value)?;
    }
    if let Some(value) = temp_cleanup {
        settings.cleanup = parse_temp_cleanup(&value)?;
    }
    if let Some(value) = existing_output {
        settings.existing_output = parse_existing_output(&value)?;
    }
    settings
        .validate()
        .map_err(|errors| PyValueError::new_err(errors.join("; ")))?;

    let current_dir = std::env::current_dir()
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let source_dir = match ir
        .problem_meta
        .runtime_metadata
        .get("output_storage_source_dir")
    {
        Some(value) => value
            .as_str()
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| {
                PyValueError::new_err("output_storage_source_dir must be a nonempty path string")
            })?,
        None => current_dir,
    };
    let source_stem = ir
        .problem_meta
        .runtime_metadata
        .get("output_storage_source_stem")
        .and_then(serde_json::Value::as_str)
        .filter(|stem| !stem.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| storage_slug(&ir.problem_meta.name));
    let extension = match settings.data_format {
        OutputDataFormatIR::Zarr => "zarr",
        OutputDataFormatIR::Hdf5 => "results",
    };
    let default_output_dir = source_dir.join(format!("{source_stem}.{extension}"));
    let run_id = format!(
        "py-{}-{}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|err| PyValueError::new_err(err.to_string()))?
            .as_millis(),
        OUTPUT_STORAGE_RUN_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );

    fullmag_runner::project_storage::configure_project_autosave(
        &mut ir,
        settings.data_format,
        until_seconds,
    )
    .map_err(PyValueError::new_err)?;

    ir.problem_meta.runtime_metadata.insert(
        "output_storage".to_string(),
        serde_json::to_value(&settings)
            .map_err(|err| PyValueError::new_err(err.to_string()))?,
    );

    let mut lease = fullmag_runner::project_storage::ProjectStorageLease::prepare(
        &settings,
        &default_output_dir,
        &source_dir,
        &run_id,
    )
    .map_err(PyValueError::new_err)?;
    let resolved = serde_json::to_value(lease.resolved())
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let resolved_output_dir = lease.resolved().output_dir.clone();
    ir.problem_meta
        .runtime_metadata
        .insert("resolved_output_storage".to_string(), resolved.clone());

    let run_result = match fullmag_runner::run_problem(&ir, until_seconds, &resolved_output_dir) {
        Ok(result) => result,
        Err(run_error) => {
            let finalization = lease.finish(false);
            let message = match finalization {
                Ok(()) => run_error.to_string(),
                Err(storage_error) => format!(
                    "{run_error}; output storage finalization also failed: {storage_error}"
                ),
            };
            return Err(PyValueError::new_err(message));
        }
    };

    lease.finish(true).map_err(PyValueError::new_err)?;
    let mut payload = serde_json::to_value(run_result)
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    if let Some(object) = payload.as_object_mut() {
        object.insert("output_dir".to_string(), serde_json::json!(resolved_output_dir));
        object.insert("resolved_output_storage".to_string(), resolved);
    }
    serde_json::to_string(&payload).map_err(|err| PyValueError::new_err(err.to_string()))
}

fn resolve_explicit_path(path: Option<String>) -> PyResult<Option<String>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let path = PathBuf::from(path);
    if path.is_absolute() {
        return Ok(Some(path.to_string_lossy().into_owned()));
    }
    let current_dir = std::env::current_dir()
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    Ok(Some(current_dir.join(path).to_string_lossy().into_owned()))
}

fn parse_data_format(value: &str) -> PyResult<OutputDataFormatIR> {
    match value.trim().to_ascii_lowercase().as_str() {
        "zarr" => Ok(OutputDataFormatIR::Zarr),
        "hdf5" | "h5" => Ok(OutputDataFormatIR::Hdf5),
        _ => Err(PyValueError::new_err("data_format must be 'zarr' or 'hdf5'")),
    }
}

fn parse_temp_cleanup(value: &str) -> PyResult<TempCleanupIR> {
    match value.trim().to_ascii_lowercase().as_str() {
        "on_success" => Ok(TempCleanupIR::OnSuccess),
        "always" => Ok(TempCleanupIR::Always),
        "never" => Ok(TempCleanupIR::Never),
        _ => Err(PyValueError::new_err(
            "temp_cleanup must be 'on_success', 'always', or 'never'",
        )),
    }
}

fn parse_existing_output(value: &str) -> PyResult<ExistingOutputIR> {
    match value.trim().to_ascii_lowercase().as_str() {
        "timestamp" => Ok(ExistingOutputIR::Timestamp),
        "error" => Ok(ExistingOutputIR::Error),
        "continue" => Ok(ExistingOutputIR::Continue),
        _ => Err(PyValueError::new_err(
            "existing_output must be 'timestamp', 'error' or 'continue'",
        )),
    }
}

fn storage_slug(value: &str) -> String {
    let slug: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "fullmag".to_string()
    } else {
        slug.to_string()
    }
}

fn rotate_vector_by_quaternion(vector: [f64; 3], quaternion: [f64; 4]) -> [f64; 3] {
    let q = [quaternion[0], quaternion[1], quaternion[2]];
    let t = [
        2.0 * (q[1] * vector[2] - q[2] * vector[1]),
        2.0 * (q[2] * vector[0] - q[0] * vector[2]),
        2.0 * (q[0] * vector[1] - q[1] * vector[0]),
    ];
    [
        vector[0] + quaternion[3] * t[0] + q[1] * t[2] - q[2] * t[1],
        vector[1] + quaternion[3] * t[1] + q[2] * t[0] - q[0] * t[2],
        vector[2] + quaternion[3] * t[2] + q[0] * t[1] - q[1] * t[0],
    ]
}

/// Evaluate a v2 analytic texture through the canonical Rust planner evaluator.
///
/// The Python runtime has already applied the inverse texture transform before
/// calling this function. The optional quaternion therefore rotates only the
/// output vectors, matching the Python v2 evaluator.
#[pyfunction]
#[pyo3(signature = (preset_kind, params_json, points_json, projection = None, rotation_quat = None))]
fn sample_preset_texture_v2_json(
    preset_kind: &str,
    params_json: &str,
    points_json: &str,
    projection: Option<String>,
    rotation_quat: Option<Vec<f64>>,
) -> PyResult<String> {
    let params: BTreeMap<String, serde_json::Value> = serde_json::from_str(params_json)
        .map_err(|err| PyValueError::new_err(format!("invalid preset params JSON: {err}")))?;
    let positions: Vec<[f64; 3]> = serde_json::from_str(points_json)
        .map_err(|err| PyValueError::new_err(format!("invalid texture points JSON: {err}")))?;
    let projection = match projection.as_deref() {
        None | Some("object_local") => TextureProjectionMode::ObjectLocal,
        Some("planar_xy") => TextureProjectionMode::PlanarXy,
        Some("planar_xz") => TextureProjectionMode::PlanarXz,
        Some("planar_yz") => TextureProjectionMode::PlanarYz,
        Some(other) => {
            return Err(PyValueError::new_err(format!(
                "invalid texture projection '{other}'"
            )))
        }
    };
    let output_quaternion = match rotation_quat {
        None => None,
        Some(raw) => {
            if raw.len() != 4 || raw.iter().any(|component| !component.is_finite()) {
                return Err(PyValueError::new_err("invalid texture rotation quaternion"));
            }
            let length = raw
                .iter()
                .map(|component| component * component)
                .sum::<f64>()
                .sqrt();
            if !length.is_finite() || length <= 1.0e-14 {
                return Err(PyValueError::new_err(
                    "texture rotation quaternion must be nonzero",
                ));
            }
            Some([
                raw[0] / length,
                raw[1] / length,
                raw[2] / length,
                raw[3] / length,
            ])
        }
    };
    let points = positions
        .iter()
        .copied()
        .map(|position| fullmag_plan::TextureSamplePoint {
            position_world: position,
            position_object: position,
            position_region: None,
            active: true,
        })
        .collect::<Vec<_>>();
    let mapping = TextureMappingIR {
        space: "object".to_string(),
        projection,
        clamp_mode: "none".to_string(),
        tile_period: None,
        background_vector: None,
        axis_extent_mode: None,
        axis_thickness_m: None,
    };
    let values = fullmag_plan::sample_preset_texture_versioned(
        preset_kind,
        2,
        &params,
        &mapping,
        &fullmag_ir::TextureTransform3DIR::default(),
        &points,
    )
    .map_err(|err| PyValueError::new_err(err.to_string()))?;
    let values = match output_quaternion {
        Some(quaternion) => values
            .into_iter()
            .map(|value| rotate_vector_by_quaternion(value, quaternion))
            .collect::<Vec<_>>(),
        None => values,
    };
    serde_json::to_string(&serde_json::json!({ "values": values }))
        .map_err(|err| PyValueError::new_err(err.to_string()))
}

/// Resample FEM node-based magnetization to FDM grid cell centers.
///
/// Takes:
///   - `fem_mesh_ir_json`: JSON string of the FEM `MeshIR`
///   - `magnetization`: flat list of [mx, my, mz] triples (one per FEM node)
///   - `next_stage_ir_json`: JSON string of the next stage's `ProblemIR`
///
/// Returns:
///   - JSON string with values, transfer counts, and canonical `target_grid` identity
///   - `null` if the next stage is not FDM (no resampling needed)
#[pyfunction]
fn resample_fem_to_fdm_grid_json(
    fem_mesh_ir_json: &str,
    magnetization: Vec<[f64; 3]>,
    next_stage_ir_json: &str,
) -> PyResult<Option<String>> {
    let fem_mesh_ir: MeshIR = serde_json::from_str(fem_mesh_ir_json)
        .map_err(|e| PyValueError::new_err(format!("invalid FEM mesh IR JSON: {}", e)))?;

    let next_ir: ProblemIR = serde_json::from_str(next_stage_ir_json)
        .map_err(|e| PyValueError::new_err(format!("invalid next-stage IR JSON: {}", e)))?;

    // Plan the next stage to discover backend type and grid parameters.
    let next_plan = fullmag_plan::plan(&next_ir)
        .map_err(|e| PyValueError::new_err(format!("next-stage planning failed: {}", e)))?;

    let fdm_plan = match &next_plan.backend_plan {
        BackendPlanIR::Fdm(fdm) => fdm,
        _ => return Ok(None), // Not FDM — no resampling needed.
    };

    let grid_certificate = fdm_plan.grid_certificate.as_ref().ok_or_else(|| {
        PyValueError::new_err(
            "resolved FDM target is missing its canonical grid certificate; refusing state transfer",
        )
    })?;
    grid_certificate
        .validate_against_masks(fdm_plan.active_mask.as_deref(), &fdm_plan.region_mask)
        .map_err(|e| PyValueError::new_err(format!("invalid FDM target grid certificate: {e}")))?;
    if grid_certificate.origin_m != fdm_plan.origin_m
        || grid_certificate.counts != fdm_plan.grid.cells
        || grid_certificate.cell_m != fdm_plan.cell_size
    {
        return Err(PyValueError::new_err(
            "resolved FDM target grid certificate does not match the planned grid",
        ));
    }

    let grid_cells = grid_certificate.counts;
    let cell_size = grid_certificate.cell_m;
    let grid_dims = [
        grid_cells[0] as usize,
        grid_cells[1] as usize,
        grid_cells[2] as usize,
    ];
    let grid_origin = grid_certificate.origin_m;

    let topo = MeshTopology::from_ir(&fem_mesh_ir)
        .map_err(|e| PyValueError::new_err(format!("mesh topology build failed: {}", e)))?;

    let result =
        transfer_fem_field_to_grid(&topo, &magnetization, grid_origin, cell_size, grid_dims);
    let mut values = result.values;
    normalize_unit_vectors(&mut values, 1e-12);

    let output = serde_json::json!({
        "values": values,
        "n_located": result.n_located,
        "n_outside": result.n_outside,
        "n_total": result.n_total,
        "target_grid": {
            "origin_m": grid_certificate.origin_m,
            "counts": grid_certificate.counts,
            "cell_m": grid_certificate.cell_m,
            "grid_fingerprint": grid_certificate.grid_fingerprint,
        },
    });

    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(e.to_string()))
        .map(Some)
}

/// Extract the FEM mesh IR from a problem's execution plan.
///
/// Returns the mesh IR as a JSON string if the backend resolves to FEM,
/// or `None` if the backend is not FEM.
#[pyfunction]
fn extract_fem_mesh_ir_json(ir_json: &str) -> PyResult<Option<String>> {
    let ir: ProblemIR =
        serde_json::from_str(ir_json).map_err(|e| PyValueError::new_err(e.to_string()))?;

    let plan = fullmag_plan::plan(&ir)
        .map_err(|e| PyValueError::new_err(format!("planning failed: {}", e)))?;

    match &plan.backend_plan {
        BackendPlanIR::Fem(fem_plan) => {
            let mesh_json = serde_json::to_string(&fem_plan.mesh)
                .map_err(|e| PyValueError::new_err(e.to_string()))?;
            Ok(Some(mesh_json))
        }
        _ => Ok(None),
    }
}

#[pymodule(name = "_fullmag_core")]
fn fullmag_py_core(_py: Python<'_>, module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(validate_ir_json, module)?)?;
    module.add_function(wrap_pyfunction!(validate_mesh_ir_json, module)?)?;
    module.add_function(wrap_pyfunction!(open_project_json, module)?)?;
    module.add_function(wrap_pyfunction!(solve_bdmm_json, module)?)?;
    module.add_function(wrap_pyfunction!(run_problem_json, module)?)?;
    module.add_function(wrap_pyfunction!(sample_preset_texture_v2_json, module)?)?;
    module.add_function(wrap_pyfunction!(resample_fem_to_fdm_grid_json, module)?)?;
    module.add_function(wrap_pyfunction!(extract_fem_mesh_ir_json, module)?)?;
    module.add_function(wrap_pyfunction!(
        mixed_certificate::certify_mixed_mesh_arrays,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(
        mixed_certificate::certify_mixed_mesh_arrays_v2,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(
        mixed_certificate::certify_mixed_mesh_arrays_v3,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(
        mixed_certificate::preflight_mixed_mesh_arrays,
        module
    )?)?;
    module.add_function(wrap_pyfunction!(
        mixed_certificate::mixed_mesh_topology_codes_json,
        module
    )?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mesh_json(element: [u32; 4], fourth_node: [f64; 3]) -> String {
        serde_json::to_string(&MeshIR {
            quadratic_geometry: None,
            mesh_name: "fixture".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                fourth_node,
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![element]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::empty(),
            boundary_markers: Vec::new(),
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        })
        .expect("mesh fixture should serialize")
    }

    #[test]
    fn sample_preset_texture_v2_json_uses_canonical_rust_evaluator() {
        Python::initialize();
        let result = sample_preset_texture_v2_json(
            "uniform",
            r#"{ "direction": [1.0, 0.0, 0.0] }"#,
            r#"[[0.0, 0.0, 0.0]]"#,
            Some("object_local".to_string()),
            Some(vec![
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ]),
        )
        .expect("v2 PyO3 sampling should succeed");
        let payload: serde_json::Value =
            serde_json::from_str(&result).expect("v2 PyO3 result should be JSON");
        let value = payload["values"][0]
            .as_array()
            .expect("vector should be an array");
        assert!(value[0].as_f64().unwrap().abs() < 1.0e-12);
        assert!((value[1].as_f64().unwrap() - 1.0).abs() < 1.0e-12);
    }

    #[test]
    fn fem_to_fdm_resampling_uses_planned_non_centered_grid_origin() {
        Python::initialize();
        let origin = [28e-9, -12e-9, 3e-9];
        let size = [4e-9, 4e-9, 2e-9];
        let nodes = vec![
            origin,
            [origin[0] + size[0], origin[1], origin[2]],
            [origin[0] + size[0], origin[1] + size[1], origin[2]],
            [origin[0], origin[1] + size[1], origin[2]],
            [origin[0], origin[1], origin[2] + size[2]],
            [origin[0] + size[0], origin[1], origin[2] + size[2]],
            [
                origin[0] + size[0],
                origin[1] + size[1],
                origin[2] + size[2],
            ],
            [origin[0], origin[1] + size[1], origin[2] + size[2]],
        ];
        let mesh = MeshIR::from_legacy_tet4(
            "shifted_box".to_string(),
            nodes,
            vec![
                [0, 1, 3, 4],
                [1, 2, 3, 6],
                [1, 4, 5, 6],
                [3, 4, 6, 7],
                [1, 3, 4, 6],
            ],
            vec![1; 5],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            std::collections::HashMap::new(),
        );
        let mut target = ProblemIR::bootstrap_example();
        target.geometry.entries = vec![fullmag_ir::GeometryEntryIR::Translate {
            name: "shifted_box".to_string(),
            base: Box::new(fullmag_ir::GeometryEntryIR::Box {
                name: "box".to_string(),
                size,
            }),
            by: [30e-9, -10e-9, 4e-9],
        }];
        target.regions[0].geometry = "shifted_box".to_string();
        target.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: vec![fullmag_ir::FdmGridAssetIR {
                geometry_name: "shifted_box".to_string(),
                cells: [2, 2, 1],
                cell_size: [2e-9, 2e-9, 2e-9],
                origin,
                active_mask: vec![true; 4],
            }],
            fem_mesh_assets: Vec::new(),
            fem_domain_mesh_asset: None,
        });

        let result_json = resample_fem_to_fdm_grid_json(
            &serde_json::to_string(&mesh).expect("mesh should serialize"),
            vec![[1.0, 0.0, 0.0]; 8],
            &serde_json::to_string(&target).expect("target should serialize"),
        )
        .expect("resampling should succeed")
        .expect("FDM target should require resampling");
        let result: serde_json::Value =
            serde_json::from_str(&result_json).expect("result should be JSON");

        assert_eq!(result["n_total"], 4);
        assert_eq!(result["n_located"], 4);
        assert_eq!(result["n_outside"], 0);
        assert_eq!(result["target_grid"]["origin_m"], serde_json::json!(origin));
        assert_eq!(
            result["target_grid"]["counts"],
            serde_json::json!([2, 2, 1])
        );
        assert_eq!(
            result["target_grid"]["cell_m"],
            serde_json::json!([2e-9, 2e-9, 2e-9])
        );
        assert!(
            result["target_grid"]["grid_fingerprint"]
                .as_str()
                .is_some_and(|fingerprint| fingerprint.len() == 64),
            "target grid identity must cross the JSON API boundary"
        );
        assert_eq!(
            result["values"],
            serde_json::json!([
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0]
            ])
        );
    }

    #[test]
    fn validate_mesh_json_rejects_corrupt_tetrahedra() {
        Python::initialize();
        let cases = [
            (
                mesh_json([0, 1, 3, 2], [0.0, 0.0, 1.0]),
                "negative tetra orientation",
            ),
            (
                mesh_json([0, 1, 2, 3], [2.0, 2.0, 0.0]),
                "degenerate tetra volume",
            ),
        ];

        for (payload, expected) in cases {
            let error = validate_mesh_ir_json(&payload).expect_err("corrupt mesh must fail");
            assert!(error.to_string().contains(expected), "{error}");
        }
    }
}
