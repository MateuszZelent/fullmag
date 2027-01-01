//! Shared-domain FEM mesh build for the Docker live workspace (ADR 0074).
//!
//! For ordinary scenes, the solver mesh is realized from the scene geometry,
//! universe and mesh policies alone (materials, initial state, interactions and
//! study stages are not read). When `study.automatic_mesh` is active, the
//! canonical physics inputs required for field-guided sizing are passed to
//! `realize_automatic_mesh` without creating a RunIntent or requiring study
//! stages. The published mesh records the inputs needed to revalidate its
//! topology after later edits.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use fullmag_authoring::{SceneDocument, ScriptBuilderMeshState, ScriptBuilderSharedDomainMeshSource};
use fullmag_ir::{
    FemDomainMeshAssetIR, FemDomainRegionMarkerIR, FemSharedDomainBuildReportIR, MeshIR, ProblemIR,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::error::ApiError;
use crate::router_v2::handlers::simulation::commands::{
    canonical_mesh_policy_snapshot, scene_object_geometry_entry, scene_per_geometry_mesh_options,
    study_universe_for_problem_patch,
};
use crate::types::{
    ActiveGeometryMeshBuildHandle, AppState, CommandCompletionState, CommandLifecycleState,
    CurrentLiveRequestContext, CurrentLiveSnapshotRequest, EngineLogEntry,
    PythonHelperCancelHandle, SessionStateResponse,
};

const GEOMETRY_MESH_BUILD_SCHEMA: &str = "fullmag.geometry_mesh_build.v1";
const MESH_NAME: &str = "study_domain";
const GEOMETRY_INPUT_BINDING_SCHEMA: &str = "fullmag.geometry_mesh_input.v1";
const GEOMETRY_REUSE_SCHEMA: &str = "fullmag.live_geometry_reuse_asset.v1";
pub(crate) const GEOMETRY_REUSE_KEY: &str = "geometry_reuse_asset";
const MAX_GEOMETRY_REUSE_BYTES: u64 = 256 * 1024 * 1024;
/// Exit code of `fullmag.meshing.geometry_mesh_build` for an authored input
/// that cannot be meshed; its message is shown to the user unchanged.
const USER_FACING_EXIT_CODE: i32 = 2;
/// Canonical 10-phase FEM mesh build pipeline matching Control Room `CANONICAL_MESH_BUILD_PHASES`.
pub(crate) const CANONICAL_MESH_BUILD_PHASES: &[(&str, &str)] = &[
    ("queued", "Queued"),
    ("scene_snapshot", "Scene Snapshot"),
    ("geometry_realization", "Geometry Realization"),
    ("policy_resolution", "Policy Resolution"),
    ("size_field_planning", "Size Field Planning"),
    ("gmsh_meshing", "Gmsh Meshing"),
    ("mesh_extraction", "Mesh Extraction"),
    ("quality_analysis", "Quality Analysis"),
    ("resource_publish", "Resource Publish"),
    ("viewport_delivery", "Viewport Delivery"),
];

pub(crate) fn explicit_domain_source(scene: &SceneDocument) -> Option<&ScriptBuilderSharedDomainMeshSource> {
    scene.study.shared_domain_mesh_source.as_ref().filter(|source| {
        matches!(source, ScriptBuilderSharedDomainMeshSource::Explicit { .. })
    })
}

// Keep the stable phase IDs used by the progress client. An archive has no CAD or Gmsh step.
fn mesh_pipeline_for_source(mut pipeline: Value, explicit: bool) -> Value {
    if explicit {
        for phase in pipeline.as_array_mut().into_iter().flatten() {
            match phase["id"].as_str() {
                Some("geometry_realization") => phase["label"] = json!("Object ownership"),
                Some("policy_resolution") => phase["label"] = json!("Source resolution"),
                Some("size_field_planning") => phase["label"] = json!("Marker validation"),
                Some("gmsh_meshing") => phase["label"] = json!("Archive import"),
                Some("resource_publish") if phase["status"] == "completed" => {
                    phase["detail"] = json!("Supplied domain mesh published");
                }
                _ => {}
            }
        }
    }
    pipeline
}

pub(crate) fn canonical_phase_index(phase_id: &str) -> Option<usize> {
    CANONICAL_MESH_BUILD_PHASES
        .iter()
        .position(|(id, _)| *id == phase_id)
}

pub(crate) fn canonical_mesh_pipeline_running(
    active_phase_id: &str,
    detail: Option<&str>,
    progress_label: Option<&str>,
) -> Value {
    let active_idx = canonical_phase_index(active_phase_id).unwrap_or(2);
    let stages: Vec<Value> = CANONICAL_MESH_BUILD_PHASES
        .iter()
        .enumerate()
        .map(|(index, (id, label))| {
            let status = if index < active_idx {
                "completed"
            } else if index == active_idx {
                "running"
            } else {
                "pending"
            };
            let mut stage = Map::new();
            stage.insert("id".into(), json!(id));
            stage.insert("label".into(), json!(label));
            stage.insert("status".into(), json!(status));
            if index == active_idx {
                if let Some(detail) = detail.filter(|value| !value.trim().is_empty()) {
                    stage.insert("detail".into(), json!(detail));
                }
                if let Some(progress_label) =
                    progress_label.filter(|value| !value.trim().is_empty())
                {
                    stage.insert("progress_label".into(), json!(progress_label));
                }
            }
            Value::Object(stage)
        })
        .collect();
    Value::Array(stages)
}

pub(crate) fn canonical_mesh_pipeline_completed() -> Value {
    let stages: Vec<Value> = CANONICAL_MESH_BUILD_PHASES
        .iter()
        .map(|(id, label)| {
            let mut stage = Map::new();
            stage.insert("id".into(), json!(id));
            stage.insert("label".into(), json!(label));
            stage.insert("status".into(), json!("completed"));
            if *id == "resource_publish" {
                stage.insert(
                    "detail".into(),
                    json!("geometry-only shared-domain mesh published"),
                );
            } else if *id == "viewport_delivery" {
                stage.insert(
                    "detail".into(),
                    json!("mesh resource published for viewport delivery"),
                );
            }
            Value::Object(stage)
        })
        .collect();
    Value::Array(stages)
}

pub(crate) fn canonical_mesh_pipeline_terminal(
    terminal_phase_id: &str,
    terminal_status: &str,
    detail: Option<&str>,
) -> Value {
    let terminal_idx = canonical_phase_index(terminal_phase_id).unwrap_or(5);
    let stages: Vec<Value> = CANONICAL_MESH_BUILD_PHASES
        .iter()
        .enumerate()
        .map(|(index, (id, label))| {
            let status = if index < terminal_idx {
                "completed"
            } else if index == terminal_idx {
                terminal_status
            } else {
                "pending"
            };
            let mut stage = Map::new();
            stage.insert("id".into(), json!(id));
            stage.insert("label".into(), json!(label));
            stage.insert("status".into(), json!(status));
            if index == terminal_idx {
                if let Some(detail) = detail.filter(|value| !value.trim().is_empty()) {
                    stage.insert("detail".into(), json!(detail));
                }
            }
            Value::Object(stage)
        })
        .collect();
    Value::Array(stages)
}

pub(crate) fn active_phase_id_from_mesh_workspace(mesh_workspace: Option<&Value>) -> &'static str {
    let Some(stages) = mesh_workspace
        .and_then(|workspace| workspace.get("mesh_pipeline_status"))
        .and_then(Value::as_array)
    else {
        return "gmsh_meshing";
    };
    for stage in stages {
        let Some(id) = stage.get("id").and_then(Value::as_str) else {
            continue;
        };
        let status = stage
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if matches!(status, "running" | "active" | "in_progress") {
            if let Some(index) = canonical_phase_index(id) {
                return CANONICAL_MESH_BUILD_PHASES[index].0;
            }
        }
    }
    let mut last_completed: Option<usize> = None;
    for stage in stages {
        let Some(id) = stage.get("id").and_then(Value::as_str) else {
            continue;
        };
        if stage.get("status").and_then(Value::as_str) == Some("completed") {
            if let Some(index) = canonical_phase_index(id) {
                last_completed = Some(last_completed.map_or(index, |prev| prev.max(index)));
            }
        }
    }
    if let Some(index) = last_completed {
        let next = (index + 1).min(CANONICAL_MESH_BUILD_PHASES.len() - 1);
        return CANONICAL_MESH_BUILD_PHASES[next].0;
    }
    "gmsh_meshing"
}

// Keep incidental log lines from moving the pipeline backwards. A retry is
// different: extraction and quality refer to the discarded mesh until the
// new attempt completes. The periodic heartbeat also survives dropped events.
fn next_geometry_mesh_phase(
    current: &'static str,
    label: &str,
    message: &str,
) -> &'static str {
    if matches!(current, "mesh_extraction" | "quality_analysis")
        && (message.starts_with("Gmsh: meshing active (")
            || message.starts_with("Gmsh: generating 3D tetrahedral mesh")
            || (message.starts_with("Conformal OCC mesh attempt ")
                && (message.contains("retrying with ") || message.contains("started with "))))
    {
        return "gmsh_meshing";
    }
    let mapped = phase_id_for_gmsh_progress(label, message);
    if canonical_phase_index(mapped) > canonical_phase_index(current) {
        mapped
    } else {
        current
    }
}

pub(crate) fn phase_id_for_gmsh_progress(label: &str, message: &str) -> &'static str {
    let combined = format!("{label} {message}").to_ascii_lowercase();
    if combined.contains("resource_publish") || combined.contains("publishing shared-domain mesh") {
        "resource_publish"
    } else if combined.contains("quality")
        || combined.contains("jacobian")
        || combined.contains("sicn")
        || combined.contains("gamma")
    {
        "quality_analysis"
    } else if combined.contains("extract") || combined.contains("cached shared-domain") {
        "mesh_extraction"
    } else if combined.contains("size field")
        || combined.contains("size_field")
        || combined.contains("automatic_mesh")
        || combined.contains("automatic fem mesh")
    {
        "size_field_planning"
    } else if combined.contains("mesh option") || combined.contains("policy") {
        "policy_resolution"
    } else if combined.contains("importing")
        || combined.contains("classifying")
        || combined.contains("building occ")
        || combined.contains("generating box geometry")
        || combined.contains("generating cylinder geometry")
        || combined.contains("adding airbox")
    {
        "geometry_realization"
    } else {
        "gmsh_meshing"
    }
}
/// ScriptBuilderMeshState stores these sizes as authored text.
const TEXT_NUMERIC_POLICY_KEYS: [&str; 12] = [
    "hmax",
    "hmin",
    "maximum_element_size",
    "minimum_element_size",
    "curvature_factor",
    "growth_rate",
    "maximum_element_growth_rate",
    "narrow_region_resolution",
    "resolved_growth_rate",
    "interface_hmax",
    "interface_thickness",
    "transition_growth",
];

#[derive(Debug, Deserialize)]
struct GeometryMeshBuildOutput {
    schema: String,
    mesh: MeshIR,
    #[serde(default)]
    region_markers: Vec<FemDomainRegionMarkerIR>,
    #[serde(default)]
    object_region_markers: Vec<FemDomainRegionMarkerIR>,
    #[serde(default)]
    quality: Option<Value>,
    #[serde(default)]
    mesh_statistics: Option<Value>,
    #[serde(default)]
    mesh_provenance: Option<Value>,
    #[serde(default)]
    quality_data_artifact: Option<Value>,
    #[serde(default)]
    typed_quality_summary: Option<Value>,
}

/// Mesher options from the shared-domain policy: authored text sizes become
/// numbers and empty text means "not authored".
fn shared_domain_mesh_options(
    policy: &ScriptBuilderMeshState,
) -> Result<Map<String, Value>, ApiError> {
    let Value::Object(mut options) = serde_json::to_value(policy).map_err(|error| {
        ApiError::internal(format!(
            "failed to encode the shared-domain mesh policy: {error}"
        ))
    })?
    else {
        return Err(ApiError::internal(
            "shared-domain mesh policy is not an object",
        ));
    };
    options.retain(|_, value| !matches!(value, Value::String(text) if text.trim().is_empty()));
    // SceneDocument carries editable canonical values beside compatibility
    // aliases. As in direct_problem._first_non_empty, use the authored value
    // before lowering to a mesh workflow (where conflicting keys are illegal).
    for (canonical, alias) in [
        ("maximum_element_size", "hmax"),
        ("minimum_element_size", "hmin"),
        ("maximum_element_growth_rate", "growth_rate"),
    ] {
        if options.contains_key(canonical) {
            options.remove(alias);
        }
    }
    for key in TEXT_NUMERIC_POLICY_KEYS {
        let Some(Value::String(text)) = options.get(key).cloned() else {
            continue;
        };
        // Non-numeric text such as "auto" is interpreted by the mesher.
        if let Ok(number) = text.trim().parse::<f64>() {
            if !number.is_finite() || number <= 0.0 {
                return Err(ApiError::bad_request(format!(
                    "Shared-domain mesh policy '{key}' must be a positive number."
                )));
            }
            options.insert(key.to_string(), json!(number));
        }
    }
    if let Some(order) = policy.order {
        if !(1..=2).contains(&order) {
            return Err(ApiError::bad_request(format!(
                "Shared-domain mesh policy 'order' must be 1 (P1) or 2 (P2); got {order}."
            )));
        }
    }
    options.remove("order");
    Ok(options)
}

fn positive_number(value: Option<&Value>) -> Option<f64> {
    let number = match value? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (number.is_finite() && number > 0.0).then_some(number)
}

/// Body target: the shared-domain h_max, otherwise the coarsest object target
/// when every meshed object authors its own. `None` is reported by the mesher
/// as a user-facing "set h_max" error rather than replaced by a default.
fn body_hmax(
    options: &Map<String, Value>,
    per_geometry: &[Value],
    object_count: usize,
) -> Option<f64> {
    if let Some(hmax) = positive_number(options.get("hmax"))
        .or_else(|| positive_number(options.get("maximum_element_size")))
    {
        return Some(hmax);
    }
    let object_targets = per_geometry
        .iter()
        .filter_map(|entry| {
            positive_number(entry.get("maximum_element_size"))
                .or_else(|| positive_number(entry.get("hmax")))
        })
        .collect::<Vec<_>>();
    (object_count > 0 && object_targets.len() == object_count)
        .then(|| object_targets.into_iter().fold(0.0_f64, f64::max))
}

pub(crate) fn scene_has_automatic_mesh(scene: &SceneDocument) -> bool {
    scene
        .study
        .automatic_mesh
        .as_ref()
        .is_some_and(|automatic| {
            automatic.airbox.is_some() || !automatic.body_object_ids.is_empty()
        })
}

const AUTOMATIC_MESH_STUDY_KEYS: &[&str] = &[
    "fem_geometry_order",
    "automatic_mesh",
    "shared_domain_mesh_source",
    "pbc",
    "exchange_enabled",
    "demag_enabled",
    "demag_realization",
    "rotated_interfacial_dmi",
    "rotated_interfacial_dmi_object_ids",
    "universe_mesh",
    "shared_domain_mesh",
    "fem_domain_mesh",
    "mesh_defaults",
    "mesh_interfaces",
    "initial_state",
];

fn automatic_mesh_scene_input(scene: &SceneDocument) -> Result<Value, ApiError> {
    let requested_backend = scene.study.requested_backend.trim();
    if !requested_backend.is_empty()
        && !requested_backend.eq_ignore_ascii_case("fem")
        && !requested_backend.eq_ignore_ascii_case("auto")
    {
        return Err(ApiError::bad_request(
            "Automatic FEM mesh preparation requires the FEM backend.",
        ));
    }
    let serialized = serde_json::to_value(scene).map_err(|error| {
        ApiError::internal(format!(
            "failed to serialize scene for automatic FEM mesh preparation: {error}"
        ))
    })?;
    let Some(root) = serialized.as_object() else {
        return Err(ApiError::internal(
            "serialized scene document is not a JSON object",
        ));
    };

    let mut out = Map::new();
    out.insert(
        "version".to_string(),
        root.get("version")
            .cloned()
            .unwrap_or_else(|| json!(scene.version)),
    );
    out.insert("revision".to_string(), json!(0));
    if let Some(universe) = root.get("universe") {
        out.insert("universe".to_string(), universe.clone());
    }
    if let Some(Value::Array(objects)) = root.get("objects") {
        let filtered_objects: Vec<Value> = objects
            .iter()
            .map(|entry| {
                let Some(obj) = entry.as_object() else {
                    return entry.clone();
                };
                let mut clean_obj = obj.clone();
                for presentation_key in [
                    "tags",
                    "visible",
                    "locked",
                    "notes",
                    "visualization_hint",
                ] {
                    clean_obj.remove(presentation_key);
                }
                Value::Object(clean_obj)
            })
            .collect();
        out.insert("objects".to_string(), Value::Array(filtered_objects));
    }
    if let Some(materials) = root.get("materials") {
        out.insert("materials".to_string(), materials.clone());
    }
    if let Some(magnetization_assets) = root.get("magnetization_assets") {
        out.insert(
            "magnetization_assets".to_string(),
            magnetization_assets.clone(),
        );
    }

    let mut clean_study = Map::new();
    clean_study.insert("backend".to_string(), json!("fem"));
    clean_study.insert("requested_backend".to_string(), json!("fem"));
    if let Some(Value::Object(study_obj)) = root.get("study") {
        for key in AUTOMATIC_MESH_STUDY_KEYS {
            if let Some(val) = study_obj.get(*key) {
                clean_study.insert((*key).to_string(), val.clone());
            }
        }
    }
    out.insert("study".to_string(), Value::Object(clean_study));
    Ok(Value::Object(out))
}

pub(crate) fn cad_material_ids(scene: &SceneDocument) -> Value {
    Value::Object(fullmag_authoring::scene_solve_objects(scene)
        .map(|object| (object.id.clone(), json!(object.material_ref)))
        .collect())
}

/// Only active CAD policies depend on interfaces between material owners.
pub(crate) fn has_cad_selection(scene: &SceneDocument) -> bool {
    fullmag_authoring::scene_solve_objects(scene).any(|object| {
        object.object_mesh.as_ref().or(object.mesh_override.as_ref()).is_some_and(|policy| {
            policy.size_fields.iter().any(|field| {
                field.kind == "LocalRule" && field.params["enabled"] == true
                    && field.params["target"]["kind"] == "cad"
            })
        })
    })
}

/// The catalogue and Build share geometry, transforms, region ownership and lowering.
struct SceneGeometryInputs {
    geometries: Vec<fullmag_ir::GeometryEntryIR>,
    geometry_object_ids: Map<String, Value>,
    object_regions: Vec<Value>,
}

pub(crate) fn cad_region_material(region: &fullmag_authoring::SceneObjectRegion) -> bool {
    region.enabled
        && region.realization_policy == fullmag_authoring::SceneRegionRealizationPolicy::Conformal
        && !region.material_overrides.is_empty()
}

fn scene_geometry_inputs(
    scene: &SceneDocument,
    include_cad_materials: bool,
) -> Result<SceneGeometryInputs, ApiError> {
    let mut geometries = Vec::new();
    let mut geometry_object_ids = Map::new();
    let mut object_regions = Vec::new();
    for object in fullmag_authoring::scene_solve_objects(scene) {
        geometries.push(scene_object_geometry_entry(object, &object.id)?);
        if geometry_object_ids.insert(object.id.clone(), json!(object.id)).is_some() {
            return Err(ApiError::bad_request(format!("Duplicate CAD owner '{}'", object.id)));
        }
        for region in &object.regions {
            if !region.owner_object.is_empty() && region.owner_object != object.id {
                return Err(ApiError::bad_request(format!(
                    "Mesh region '{}' belongs to '{}', expected '{}'.",
                    region.region_id, region.owner_object, object.id
                )));
            }
            let mut input = json!({
                "region_id": region.region_id,
                "owner_object": object.id,
                "owner_geometry_name": object.id,
                "shape": region.shape,
                "frame": region.frame,
                "enabled": region.enabled,
                "priority": region.priority,
                "mesh_policy": region.mesh_policy,
                "realization_policy": region.realization_policy,
            });
            if include_cad_materials && cad_region_material(region) {
                input["material_overrides"] = json!(region.material_overrides);
            }
            object_regions.push(input);
        }
    }
    Ok(SceneGeometryInputs { geometries, geometry_object_ids, object_regions })
}

/// Inspection can proceed even when an existing mesh rule needs rebinding.
pub(crate) fn cad_catalog_payload(
    scene: &SceneDocument,
    include_references: bool,
) -> Result<Value, ApiError> {
    let SceneGeometryInputs { geometries, geometry_object_ids, mut object_regions } =
        scene_geometry_inputs(scene, true)?;
    // Inspect each non-solver body in its own OCC model. Adding a carrier to the
    // main fragment operation would create fictitious contacts and change IDs.
    let mut references = Vec::new();
    if include_references {
        for object in scene.objects.iter().filter(|object| object.role != "magnet") {
            let geometry = scene_object_geometry_entry(object, &object.id)?;
            references.push(json!({
                "geometries": [geometry],
                "geometry_object_ids": BTreeMap::from([(&object.id, &object.id)]),
                "geometry_material_ids": BTreeMap::from([(&object.id, &object.material_ref)]),
            }));
        }
    }
    if geometries.is_empty() && references.is_empty() {
        return Err(ApiError::bad_request("The active scene contains no CAD bodies"));
    }
    object_regions.retain(|region| region["enabled"] == true && region["realization_policy"] == "conformal");
    Ok(json!({
        "geometries": geometries,
        "geometry_object_ids": geometry_object_ids,
        "geometry_material_ids": cad_material_ids(scene),
        "reference_catalogs": references,
        "object_regions": object_regions,
        "declared_universe": study_universe_for_problem_patch(scene)?,
    }))
}

/// Scene lowering for the mesher; geometry names are the immutable object ids.
pub(crate) fn geometry_only_mesh_payload(scene: &SceneDocument) -> Result<Value, ApiError> {
    fullmag_authoring::validate_local_mesh_rules(scene)
        .map_err(|error| ApiError::bad_request(error.message))?;
    let SceneGeometryInputs { geometries, geometry_object_ids, object_regions } =
        scene_geometry_inputs(scene, has_cad_selection(scene))?;
    if let Some(source) = explicit_domain_source(scene) {
        fullmag_authoring::validate_shared_domain_mesh_source(source, &scene.objects)
            .map_err(|error| ApiError::bad_request(error.message))?;
        if scene_has_automatic_mesh(scene) {
            return Err(ApiError::bad_request(
                "Disable automatic meshing before inspecting an explicit solver mesh.",
            ));
        }
        let regions: Vec<_> = fullmag_authoring::scene_solve_objects(scene)
            .flat_map(|object| object.regions.iter().map(move |region| json!({
                "region_id": region.region_id,
                "name": region.name,
                "owner_object": object.id,
                "enabled": region.enabled,
            }))).collect();
        // Never feed an explicit solve input to the generated-mesh path.
        // In particular, a native archive does not require a body h_max.
        return Ok(json!({
            "shared_domain_mesh_source": source,
            "fem_domain_mesh": scene.study.fem_domain_mesh,
            "object_regions": regions,
            "geometry_object_ids": geometry_object_ids,
            "geometry_order": scene.study.fem_geometry_order,
        }));
    }
    let policy = scene.study.authored_shared_domain_mesh();
    let mut options = shared_domain_mesh_options(&policy)?;
    if policy.periodic_pair_ids.is_empty() {
        if let Some(Some(pbc)) = &scene.study.pbc {
            let pairs = ["x_faces", "y_faces", "z_faces"]
                .into_iter()
                .zip(pbc.axes)
                .filter_map(|(id, axis)| (axis == fullmag_ir::AxisBoundary::Periodic).then_some(id))
                .collect::<Vec<_>>();
            if !pairs.is_empty() {
                options.insert("periodic_pair_ids".into(), json!(pairs));
            }
        }
    }
    let mut name_counts = BTreeMap::<String, usize>::new();
    for object in fullmag_authoring::scene_solve_objects(scene) {
        let name = object.name.trim();
        if !name.is_empty() {
            *name_counts.entry(name.to_owned()).or_default() += 1;
        }
    }
    let mut aliases = Map::new();
    for object in fullmag_authoring::scene_solve_objects(scene) {
        let name = object.name.trim();
        if !name.is_empty() && name != object.id && name_counts.get(name) == Some(&1) {
            aliases.insert(name.to_owned(), json!(object.id));
        }
        let local_order = object.object_mesh.as_ref().or(object.mesh_override.as_ref())
            .and_then(|mesh| mesh.order);
        for order in local_order.into_iter().chain(object.regions.iter()
            .filter(|region| region.enabled)
            .filter_map(|region| region.mesh_policy.as_ref()?.order.map(i64::from))) {
            if !(1..=2).contains(&order) {
                return Err(ApiError::bad_request(format!("Object '{}' mesh order must be 1 or 2.", object.id)));
            }
            let shared_order = scene.study.shared_domain_mesh.order.unwrap_or(1);
            if order != shared_order
                || ((scene.study.fem_magnetization_order.is_some() || scene.study.fem_geometry_order.is_some()) && order != 1)
            {
                return Err(ApiError::bad_request("Local mesh order must match the shared-domain connectivity order; FEM field/geometry order requires Tet4 connectivity."));
            }
        }
    }
    let per_geometry = match scene_per_geometry_mesh_options(scene)? {
        Some(Value::Array(entries)) => entries,
        _ => Vec::new(),
    };
    let hmax = body_hmax(&options, &per_geometry, geometries.len());
    options.insert("per_geometry".to_string(), Value::Array(per_geometry));
    if !aliases.is_empty() {
        options.insert("object_name_aliases".into(), Value::Object(aliases));
    }
    let mut payload = json!({
        "geometries": geometries,
        "geometry_object_ids": geometry_object_ids,
        "declared_universe": study_universe_for_problem_patch(scene)?,
        "hmax": hmax,
        "order": scene.study.shared_domain_mesh.order.unwrap_or(1),
        "mesh_name": MESH_NAME,
        "mesh_options": options,
    });
    if let Some(order) = scene.study.fem_geometry_order {
        payload["geometry_order"] = json!(order);
    }
    if has_cad_selection(scene) {
        payload["geometry_material_ids"] = cad_material_ids(scene);
    }
    if scene_has_automatic_mesh(scene) {
        let automatic_scene = automatic_mesh_scene_input(scene)?;
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("automatic_scene".to_string(), automatic_scene);
        }
    } else {
        if !object_regions.is_empty() {
            payload["object_regions"] = Value::Array(object_regions);
        }
        if !scene.study.mesh_interfaces.is_empty() {
            payload["mesh_interfaces"] = json!(scene.study.mesh_interfaces);
        }
    }
    Ok(payload)
}

/// Execution payload passed to Python `geometry_mesh_build`. Keeps the base
/// `geometry_only_mesh_payload` deterministic for input hashing while adding
/// scene context needed when `study.automatic_mesh` is active.
pub(crate) fn geometry_only_mesh_execution_payload(
    scene: &SceneDocument,
    asset_source_root: Option<&Path>,
) -> Result<Value, ApiError> {
    let mut payload = geometry_only_mesh_payload(scene)?;
    if scene_has_automatic_mesh(scene) {
        if let Some(root) = asset_source_root {
            payload["asset_source_root"] = Value::String(root.display().to_string());
        }
    }
    Ok(payload)
}

fn mesh_input_sha256(scene: &SceneDocument, payload: &Value) -> String {
    let mut input = json!({
        "schema_version": GEOMETRY_INPUT_BINDING_SCHEMA,
        "payload": payload,
        "authored_topology": crate::scene_mesh_signature(scene),
    });
    // Match Python's _air_grading_cache_contract for generated air domains.
    let universe = &payload["declared_universe"];
    let has_padding = universe["padding"].as_array().is_some_and(|padding| {
        padding.iter().any(|value| value.as_f64().is_some_and(|size| size > 0.0))
    });
    if (universe["size"].is_array() || has_padding)
        && universe["airbox_hmin"].is_null()
        && payload.get("automatic_scene").is_none()
    {
        input["air_grading_policy"] = json!("body_target.v1");
    }
    // Match Python's _fem_shared_domain_cache_document for local CAD rules.
    if has_cad_selection(scene) {
        input["cad_selection_policy"] = json!("owner_sizing.v3");
    }
    // Keep this discriminator aligned with Python's _region_geometry_cache_contract.
    if scene.objects.iter().flat_map(|object| &object.regions).any(|region| {
        region.enabled && (region.mesh_policy.is_some()
            || region.realization_policy == fullmag_authoring::SceneRegionRealizationPolicy::Conformal)
    }) {
        input["region_field_geometry"] = json!("rigid_finite.v1");
    }
    fullmag_session::canonical_json_sha256(&input)
}

fn geometry_input_binding(mesh: &fullmag_runner::FemMeshPayload, input_sha256: &str) -> Value {
    json!({
        "schema_version": GEOMETRY_INPUT_BINDING_SCHEMA,
        "input_sha256": input_sha256,
        "mesh_id": mesh.mesh_id,
        "generation_id": mesh.generation_id,
        "topology_fingerprint": fullmag_runner::fem_mesh_topology_fingerprint(mesh),
    })
}

/// Legacy publications have no payload signature and retain their existing
/// scene-revision checks. A present but invalid binding never uses that fallback.
pub(crate) fn bound_geometry_mesh_is_current(
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
) -> Option<bool> {
    let workspace = snapshot.mesh_workspace.as_ref()?;
    if workspace["schema_version"].as_str()
        == Some(crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA)
    {
        return None;
    }
    let binding = workspace.get("geometry_input_binding")?;
    let source = workspace.get("mesh_summary");
    if source
        .and_then(|summary| summary.get("source_kind"))
        .and_then(Value::as_str)
        != Some("geometry_only_shared_domain")
    {
        return None;
    }
    Some(snapshot.fem_mesh.as_ref().is_some_and(|mesh| {
        let generation = mesh.generation_id.as_deref();
        binding["schema_version"].as_str() == Some(GEOMETRY_INPUT_BINDING_SCHEMA)
            && generation.is_some_and(|generation| !generation.is_empty())
            && binding["generation_id"].as_str() == generation
            && binding["mesh_id"].as_str() == Some(mesh.mesh_id.as_str())
            && binding["topology_fingerprint"].as_str() == Some(mesh.topology_fingerprint())
            && geometry_only_mesh_payload(scene).is_ok_and(|payload| {
                binding["input_sha256"].as_str()
                    == Some(mesh_input_sha256(scene, &payload).as_str())
            })
    }))
}

/// The raw mesher output is a solver asset, separate from the packed display
/// projection. Its private reference survives adoption of a solver read model.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GeometryReuseReference {
    schema_version: String,
    session_id: String,
    session_epoch: u64,
    source_scene_revision: u64,
    input_sha256: String,
    asset_sha256: String,
    byte_count: u64,
}

pub(crate) fn geometry_reuse_reference(
    snapshot: &SessionStateResponse,
    context: &CurrentLiveRequestContext,
) -> Option<GeometryReuseReference> {
    let value = snapshot.mesh_workspace.as_ref()?.get(GEOMETRY_REUSE_KEY)?;
    let reference: GeometryReuseReference = serde_json::from_value(value.clone()).ok()?;
    (reference.schema_version == GEOMETRY_REUSE_SCHEMA
        && reference.session_id == context.session_id
        && reference.session_epoch == context.session_epoch
        && (1..=MAX_GEOMETRY_REUSE_BYTES).contains(&reference.byte_count))
    .then_some(reference)
}

pub(crate) fn load_geometry_reuse_asset(
    store: &fullmag_session::SessionStore,
    scene: &SceneDocument,
    reference: &GeometryReuseReference,
) -> Result<Option<FemDomainMeshAssetIR>, ApiError> {
    let payload = geometry_only_mesh_payload(scene)?;
    if mesh_input_sha256(scene, &payload) != reference.input_sha256 {
        return Ok(None);
    }
    let corrupt = |message| ApiError::conflict_with_code("geometry_reuse_asset_invalid", message);
    let bytes = store
        .cas()
        .get_bounded(
            &reference.asset_sha256,
            reference.byte_count.min(MAX_GEOMETRY_REUSE_BYTES),
        )
        .map_err(|error| corrupt(format!("failed to verify the mesh asset: {error}")))?
        .ok_or_else(|| corrupt("the bound mesh asset is missing from CAS".into()))?;
    if bytes.len() as u64 != reference.byte_count {
        return Err(corrupt("the bound mesh asset size changed".into()));
    }
    let asset: FemDomainMeshAssetIR = serde_json::from_slice(&bytes)
        .map_err(|error| corrupt(format!("the bound mesh asset is invalid: {error}")))?;
    if asset.mesh.is_none() || asset.mesh_source.is_some() {
        return Err(corrupt(
            "the bound mesh asset is not an inline geometry mesh".into(),
        ));
    }
    asset
        .validate()
        .map_err(|errors| corrupt(errors.join("; ")))?;
    Ok(Some(asset))
}

fn persist_geometry_reuse_asset(
    store_root: &Path,
    context: &CurrentLiveRequestContext,
    source_scene_revision: u64,
    input_sha256: String,
    asset: &FemDomainMeshAssetIR,
) -> anyhow::Result<GeometryReuseReference> {
    let bytes = serde_json::to_vec(asset)?;
    let byte_count = bytes.len() as u64;
    anyhow::ensure!(
        byte_count <= MAX_GEOMETRY_REUSE_BYTES,
        "mesh asset exceeds the Live reuse bound"
    );
    let store = fullmag_session::SessionStore::open_existing(store_root.to_path_buf())?;
    let asset_sha256 = store.cas().put(&bytes)?;
    Ok(GeometryReuseReference {
        schema_version: GEOMETRY_REUSE_SCHEMA.into(),
        session_id: context.session_id.clone(),
        session_epoch: context.session_epoch,
        source_scene_revision,
        input_sha256,
        asset_sha256,
        byte_count,
    })
}

impl GeometryReuseReference {
    pub(crate) fn provenance(&self) -> Value {
        json!({
            "source": "geometry_only_mesh",
            "source_scene_revision": self.source_scene_revision,
            "input_sha256": self.input_sha256,
            "asset_sha256": self.asset_sha256,
        })
    }
}

pub(crate) fn can_qualify_live_geometry_reuse(
    scene: &SceneDocument,
    asset: &FemDomainMeshAssetIR,
) -> bool {
    if !is_supported_geometry_only_p1_domain(scene, asset) {
        return false;
    }
    if fullmag_authoring::scene_solve_objects(scene).any(|object| {
        object.regions.iter().filter(|region| region.enabled).any(|region| {
            region.owner_object != object.id
                || region.realization_policy != fullmag_authoring::SceneRegionRealizationPolicy::Conformal
        })
    }) {
        return false;
    }
    let conformal_regions: std::collections::BTreeSet<&str> = scene
        .objects
        .iter()
        .flat_map(|object| object.regions.iter())
        .filter(|region| {
            region.enabled
                && matches!(
                    region.realization_policy,
                    fullmag_authoring::SceneRegionRealizationPolicy::Conformal
                )
        })
        .map(|region| region.region_id.as_str())
        .collect();
    if conformal_regions.is_empty() {
        return true;
    }
    let asset_region_ids: std::collections::BTreeSet<&str> = asset
        .object_region_markers
        .iter()
        .map(|marker| marker.geometry_name.as_str())
        .collect();
    conformal_regions == asset_region_ids
}

pub(crate) fn is_supported_geometry_only_p1_domain(
    scene: &SceneDocument,
    asset: &FemDomainMeshAssetIR,
) -> bool {
    scene.study.requested_backend.eq_ignore_ascii_case("fem")
        && scene.study.fem_magnetization_order.is_none_or(|order| order == 1)
        && scene.study.fem_geometry_order.is_none_or(|order| matches!(order, fullmag_ir::FemGeometryOrderIR::Linear))
        && scene
            .study
            .execution_profile
            .as_ref()
            .is_none_or(|profile| {
                matches!(
                    &profile.defaults.backend,
                    fullmag_ir::FieldPatch::Absent
                        | fullmag_ir::FieldPatch::Value(fullmag_ir::BackendTarget::Fem),
                )
            })
        && scene.study.fem_domain_mesh.is_none()
        && explicit_domain_source(scene).is_none()
        && scene.study.mesh_interfaces.is_empty()
        && scene.current_transports.is_empty()
        && scene.spin_transports.is_empty()
        && scene.oersted_fields.is_empty()
        && scene.antenna_field_solve_stages.is_empty()
        && scene.antenna_target_projections.is_empty()
        && scene.solved_antenna_drives.is_empty()
        && asset.mesh.as_ref().is_some_and(|mesh| {
            mesh.quadratic_geometry.is_none()
                && !mesh.cells.types.is_empty()
                && mesh
                    .cells
                    .types
                    .iter()
                    .all(|cell| *cell == fullmag_ir::FemCellTypeIR::Tet4)
        })
}

fn geometry_names_by_owner(
    problem: &ProblemIR,
    asset: &FemDomainMeshAssetIR,
) -> Option<BTreeMap<String, String>> {
    let mut names = BTreeMap::new();
    let mut used = std::collections::BTreeSet::new();
    for magnet in &problem.magnets {
        let owner = magnet.object_id.as_ref()?;
        let region = problem
            .regions
            .iter()
            .find(|region| region.name == magnet.region)?;
        if names.insert(owner.clone(), region.geometry.clone()).is_some()
            || !used.insert(region.geometry.as_str())
        {
            return None;
        }
    }
    if names.len() != asset.region_markers.len() || names.len() != problem.geometry.entries.len() {
        return None;
    }
    let owner_targets: Option<std::collections::BTreeSet<&str>> = asset
        .region_markers
        .iter()
        .map(|marker| names.get(&marker.geometry_name).map(String::as_str))
        .collect();
    if owner_targets.is_some_and(|targets| targets.len() == names.len()) {
        return Some(names);
    }
    let geometry_targets: Option<std::collections::BTreeSet<&str>> = asset
        .region_markers
        .iter()
        .map(|marker| used.get(marker.geometry_name.as_str()).copied())
        .collect();
    if geometry_targets.is_some_and(|targets| targets.len() == names.len()) {
        return Some(names);
    }
    None
}

fn bind_mesh_asset(
    problem: &mut ProblemIR,
    mut asset: FemDomainMeshAssetIR,
    names: &BTreeMap<String, String>,
    provenance: &Value,
) {
    let mut mapped_by_owner = std::collections::BTreeSet::new();
    let remap_all_by_owner = asset.region_markers.iter().all(|marker| {
        names
            .get(&marker.geometry_name)
            .is_some_and(|target| mapped_by_owner.insert(target.as_str()))
    });
    if remap_all_by_owner {
        for marker in &mut asset.region_markers {
            if let Some(mapped) = names.get(&marker.geometry_name) {
                marker.geometry_name = mapped.clone();
            }
        }
    }
    let automatic_mesh_result = asset.build_report.as_ref().and_then(|report| {
        report
            .operation_statuses
            .iter()
            .find(|status| status.kind == "automatic_mesh")
            .and_then(|status| (!status.details.is_empty()).then(|| Value::Object(status.details.clone())))
    });
    problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fem_domain_mesh_asset: Some(asset),
        ..Default::default()
    });
    if let Some(result) = automatic_mesh_result {
        problem
            .problem_meta
            .runtime_metadata
            .insert("automatic_mesh_result".into(), result);
    }
    problem
        .problem_meta
        .runtime_metadata
        .insert("live_geometry_mesh_reuse".into(), provenance.clone());
}

/// Bind the authenticated mesh for an observation on the published carrier.
/// The caller has already qualified the scene and asset against the live mesh.
pub(crate) fn bind_geometry_for_prepared_fields(
    problem: &mut ProblemIR,
    scene: &SceneDocument,
    asset: FemDomainMeshAssetIR,
    provenance: &Value,
) -> Result<(), ApiError> {
    let mismatch =
        || ApiError::conflict("The FEM field input does not match the published mesh objects.");
    if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem
        || problem.geometry_assets.is_some()
    {
        return Err(mismatch());
    }
    let names = geometry_names_by_owner(problem, &asset).ok_or_else(mismatch)?;
    // The Python script's literals can round SI values from the Inspector.
    // The mesher used the exact scene geometry, including object mesh policies.
    // Preserve those dimensions and the authored universe when planning on it.
    let mut entries = fullmag_authoring::scene_solve_objects(scene)
        .map(|object| {
            let name = names.get(&object.id).ok_or_else(mismatch)?;
            Ok((name.as_str(), scene_object_geometry_entry(object, name)?))
        })
        .collect::<Result<BTreeMap<_, _>, ApiError>>()?;
    for entry in &mut problem.geometry.entries {
        *entry = entries.remove(entry.name()).ok_or_else(mismatch)?;
    }
    if !entries.is_empty() {
        return Err(mismatch());
    }
    if let Some(universe) = study_universe_for_problem_patch(scene)? {
        problem
            .problem_meta
            .runtime_metadata
            .insert("study_universe".into(), universe);
    }
    bind_mesh_asset(problem, asset, &names, provenance);
    Ok(())
}

fn automatic_mesh_physics_signature(problem: &ProblemIR) -> Result<Value, ApiError> {
    let demag_terms: Vec<&fullmag_ir::EnergyTermIR> = problem
        .energy_terms
        .iter()
        .filter(|term| matches!(term, fullmag_ir::EnergyTermIR::Demag { .. }))
        .collect();
    serde_json::to_value(json!({
        "magnets": &problem.magnets,
        "materials": &problem.materials,
        "demag_terms": demag_terms,
    }))
    .map_err(|error| ApiError::internal(format!("failed to encode automatic-mesh physics signature: {error}")))
}

fn scene_has_stage_magnetization_override(scene: &SceneDocument) -> bool {
    scene.study.stages.iter().any(|stage| {
        stage
            .extra
            .get("stage_magnetization_assignments")
            .is_some_and(|val| !val.is_null() && val != &json!({}) && val != &json!([]))
    })
}

pub(crate) fn bind_reused_geometry_to_inputs(
    repo_root: &Path,
    scene: &SceneDocument,
    asset: &FemDomainMeshAssetIR,
    provenance: &Value,
    inputs: &mut [fullmag_application::StudyStepExecutionInput],
) -> Result<bool, ApiError> {
    let has_automatic = scene.study.automatic_mesh.is_some();
    if has_automatic && scene_has_stage_magnetization_override(scene) {
        return Ok(false);
    }
    let mut baseline_auto_physics: Option<Value> = None;
    let mut recipes = Vec::with_capacity(inputs.len());
    let mut geometry_names = Vec::with_capacity(inputs.len());
    for input in inputs.iter() {
        let problem = &input.problem;
        if problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fem
            || problem.geometry_assets.is_some()
            || input.layers.iter().any(|layer| {
                !matches!(
                    &layer.request.backend,
                    fullmag_ir::FieldPatch::Absent
                        | fullmag_ir::FieldPatch::Value(fullmag_ir::BackendTarget::Fem),
                )
            })
            || !matches!(
                &problem.study,
                fullmag_ir::StudyIR::TimeEvolution { .. } | fullmag_ir::StudyIR::Relaxation { .. }
            )
        {
            return Ok(false);
        }
        if has_automatic {
            let signature = automatic_mesh_physics_signature(problem)?;
            if let Some(expected) = baseline_auto_physics.as_ref() {
                if expected != &signature {
                    return Ok(false);
                }
            } else {
                baseline_auto_physics = Some(signature);
            }
        }
        let (hint_order, geometry_order, hint_hmax, hint_mesh) = match problem
            .backend_policy
            .discretization_hints
            .as_ref()
            .and_then(|hints| hints.fem.as_ref())
        {
            Some(hints) => (hints.order, hints.geometry_order, Some(hints.hmax), hints.mesh.clone()),
            None if has_automatic => (1, None, None, None),
            None => return Ok(false),
        };
        let Some(owner_to_geometry) = geometry_names_by_owner(problem, asset) else {
            return Ok(false);
        };
        let geometry_to_owner = owner_to_geometry
            .iter()
            .map(|(owner, name)| (name, owner))
            .collect::<BTreeMap<_, _>>();
        let metadata = &problem.problem_meta.runtime_metadata;
        recipes.push(json!({
            "order": hint_order,
            "geometry_order": geometry_order,
            "hmax": hint_hmax,
            "mesh": hint_mesh,
            "geometries": problem.geometry.entries,
            "geometry_object_ids": geometry_to_owner,
            "object_regions": problem.object_regions,
            "study_universe": metadata.get("study_universe"),
            "mesh_workflow": metadata.get("mesh_workflow"),
        }));
        geometry_names.push(owner_to_geometry);
    }
    let request = json!({"payload": geometry_only_mesh_payload(scene)?, "recipes": recipes});
    let encoded =
        serde_json::to_string(&request).map_err(|error| ApiError::internal(error.to_string()))?;
    let literal =
        serde_json::to_string(&encoded).map_err(|error| ApiError::internal(error.to_string()))?;
    if literal.len() > 96 * 1024 {
        return Ok(false);
    }
    let script = format!(
        "import json; from fullmag.meshing.geometry_mesh_build import matches_solver_geometry_reuse; \
         print(json.dumps(matches_solver_geometry_reuse(**json.loads({literal}))))"
    );
    let output = crate::script::run_python_helper(repo_root, &["-c".to_string(), script])?;
    if !output.status.success() {
        return Err(ApiError::internal(format!(
            "mesh reuse qualification failed: {}",
            helper_error_message(&output.stderr)
        )));
    }
    let matched = serde_json::from_slice::<bool>(&output.stdout).map_err(|error| {
        ApiError::internal(format!("invalid mesh reuse qualification: {error}"))
    })?;
    if !matched {
        return Ok(false);
    }

    for (input, names) in inputs.iter_mut().zip(geometry_names) {
        bind_mesh_asset(&mut input.problem, asset.clone(), &names, provenance);
    }
    Ok(true)
}

pub(crate) fn helper_error_message(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    text.lines()
        .rev()
        .find_map(|line| {
            serde_json::from_str::<Value>(line.trim())
                .ok()
                .and_then(|value| {
                    value
                        .get("error")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        })
        .unwrap_or_else(|| {
            let tail = text.trim();
            let skip = tail.chars().count().saturating_sub(2000);
            tail.chars().skip(skip).collect()
        })
}

fn run_geometry_mesh_build_with_progress(
    repo_root: &Path,
    source_root: Option<&Path>,
    payload: &Value,
    progress_sender: &tokio::sync::mpsc::Sender<crate::script::PythonHelperProgress>,
    cancel: &PythonHelperCancelHandle,
) -> Result<GeometryMeshBuildOutput, ApiError> {
    let mut execution_payload = payload.clone();
    if let (Some(root), Some(obj)) = (source_root, execution_payload.as_object_mut()) {
        if obj.contains_key("automatic_scene") || obj.contains_key("shared_domain_mesh_source") {
            obj.insert("source_root".to_string(), json!(root.to_string_lossy()));
        }
    }
    let payload_bytes = serde_json::to_vec(&execution_payload).map_err(|error| {
        ApiError::internal(format!("failed to encode mesh build input: {error}"))
    })?;
    let directory = tempfile::Builder::new()
        .prefix("fullmag-mesh-build-")
        .tempdir()
        .map_err(|error| ApiError::internal(format!("failed to prepare mesh build tempdir: {error}")))?;
    let payload_path = directory.path().join("payload.json");
    std::fs::write(&payload_path, payload_bytes).map_err(|error| {
        ApiError::internal(format!("failed to stage mesh build input: {error}"))
    })?;
    let output = crate::script::run_python_helper_with_progress_cancellable(
        repo_root,
        &[
            "-m".to_string(),
            "fullmag.meshing.geometry_mesh_build".to_string(),
            "--payload-json".to_string(),
            payload_path.display().to_string(),
        ],
        progress_sender,
        cancel,
    )?;
    if !output.status.success() {
        let message = helper_error_message(&output.stderr);
        return Err(if output.status.code() == Some(USER_FACING_EXIT_CODE) {
            ApiError::bad_request(message)
        } else {
            ApiError::unprocessable_with_code("geometry_mesh_build_failed", message)
        });
    }
    let parsed: GeometryMeshBuildOutput =
        serde_json::from_slice(&output.stdout).map_err(|error| {
            ApiError::internal(format!(
                "geometry mesh build returned an invalid result: {error}"
            ))
        })?;
    if parsed.schema != GEOMETRY_MESH_BUILD_SCHEMA {
        return Err(ApiError::internal(format!(
            "geometry mesh build returned schema '{}', expected '{GEOMETRY_MESH_BUILD_SCHEMA}'",
            parsed.schema
        )));
    }
    Ok(parsed)
}

fn quality_summary(quality: Option<&Value>, mesh_statistics: Option<&Value>) -> Value {
    let Some(quality) = quality else {
        return Value::Null;
    };
    let global_stats = mesh_statistics.and_then(|stats| stats.get("global"));
    let skewness_min = global_stats
        .and_then(|g| g.pointer("/skewness/min"))
        .cloned()
        .unwrap_or(Value::Null);
    let skewness_mean = global_stats
        .and_then(|g| g.pointer("/skewness/mean"))
        .cloned()
        .unwrap_or(Value::Null);
    let aspect_ratio_max = global_stats
        .and_then(|g| g.pointer("/aspect_ratio/max"))
        .cloned()
        .unwrap_or(Value::Null);
    let aspect_ratio_mean = global_stats
        .and_then(|g| g.pointer("/aspect_ratio/mean"))
        .cloned()
        .unwrap_or(Value::Null);
    json!({
        "n_elements": quality.get("nElements"),
        "sicn_min": quality.get("sicnMin"),
        "sicn_max": quality.get("sicnMax"),
        "sicn_mean": quality.get("sicnMean"),
        "sicn_p5": quality.get("sicnP5"),
        "gamma_min": quality.get("gammaMin"),
        "gamma_mean": quality.get("gammaMean"),
        "skewness_min": skewness_min,
        "skewness_mean": skewness_mean,
        "aspect_ratio_max": aspect_ratio_max,
        "aspect_ratio_mean": aspect_ratio_mean,
        "avg_quality": quality.get("avgQuality"),
    })
}

fn mesh_bounds(mesh: &MeshIR) -> (Value, Value) {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    // P2 edge points can extend past the corner-node envelope.
    let edge_points = mesh.quadratic_geometry.iter().flat_map(|geometry| &geometry.points_m);
    for node in mesh.nodes.iter().chain(edge_points) {
        for axis in 0..3 {
            min[axis] = min[axis].min(node[axis]);
            max[axis] = max[axis].max(node[axis]);
        }
    }
    if mesh.nodes.is_empty() {
        return (Value::Null, Value::Null);
    }
    (json!(min), json!(max))
}

struct GeometryMeshPublication {
    fem_mesh: fullmag_runner::FemMeshPayload,
    mesh_workspace: Value,
    mesh_asset: FemDomainMeshAssetIR,
}

fn geometry_mesh_publication(
    output: GeometryMeshBuildOutput,
    conformal_owners: &BTreeMap<String, String>,
    command_id: &str,
    source_scene_revision: u64,
    input_sha256: &str,
    previous_history: Vec<Value>,
    canonical_policy_snapshot: Value,
    region_owners: &BTreeMap<String, String>,
) -> Result<GeometryMeshPublication, ApiError> {
    if conformal_owners.iter().any(|(region, owner)| region_owners.get(region) != Some(owner)) {
        return Err(ApiError::unprocessable_with_code(
            "geometry_region_owner_mismatch", "Conformal region ownership is inconsistent.",
        ));
    }
    let (mesh, object_segments, mesh_parts) = fullmag_plan::pack_geometry_only_domain_with_object_regions(
        &output.mesh,
        &output.region_markers,
        &output.object_region_markers,
        conformal_owners,
    )
    .map_err(|reason| ApiError::unprocessable_with_code("geometry_mesh_packing_failed", reason))?;
    let provenance = output.mesh_provenance.unwrap_or(Value::Null);
    let size_fields_realized = provenance.pointer("/shared_domain_build_report/size_fields_realized")
        .or_else(|| provenance.get("size_fields_realized")).cloned().unwrap_or_else(|| json!([]));
    let shared_domain_report = provenance.get("shared_domain_build_report").cloned();
    let mut build_report = shared_domain_report.clone()
        .and_then(|report| match serde_json::from_value::<FemSharedDomainBuildReportIR>(report) {
            Ok(parsed) => Some(parsed),
            Err(error) => {
                tracing::warn!(
                    command_id,
                    %error,
                    "failed to deserialize shared_domain_build_report from mesh build provenance"
                );
                None
            }
        });
    // Manual Build sends the statistics once, alongside the typed build
    // report. Reattach them before packing so the reusable ProblemIR asset
    // carries the same geometry evidence as the current mesh and history.
    if let (Some(report), Some(stats)) = (&mut build_report, &output.mesh_statistics) {
        if stats.get("geometry_diagnostics").is_some() {
            report.mesh_statistics = Some(stats.clone());
        }
    }
    // Keep source-order evidence on the reusable asset. Only the displayed mesh
    // and its workspace/history use packed indices.
    let mut published_report = build_report.clone();
    let mut statistics = output.mesh_statistics;
    for stats in [
        statistics.as_mut(),
        published_report.as_mut().and_then(|report| report.mesh_statistics.as_mut()),
    ].into_iter().flatten() {
        fullmag_plan::rebind_ranked_cells(stats, &output.mesh, &mesh)
            .map_err(|reason| ApiError::unprocessable_with_code("quality_index_mapping_failed", reason))?;
    }
    let fem_mesh = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(
        &mesh,
        &object_segments,
        &mesh_parts,
        published_report,
    );
    if let Some(Value::Object(stats)) = statistics.as_mut() {
        stats.insert("generation_id".into(), json!(fem_mesh.generation_id));
    }
    let quality_summary = quality_summary(output.quality.as_ref(), statistics.as_ref());
    let (bounds_min, bounds_max) = mesh_bounds(&mesh);
    let build_id = format!("mesh:{command_id}");
    let explicit = provenance["shared_domain_build_mode"] == "explicit";
    let mesh_reason = if explicit { "explicit_mesh_import" } else { "geometry_only_build" };
    let hmax = provenance.get("hmax").cloned().unwrap_or(Value::Null);
    let effective_airbox_target = provenance
        .get("effective_airbox_target")
        .cloned()
        .unwrap_or(Value::Null);
    let effective_per_object_targets = provenance
        .get("effective_per_object_targets")
        .cloned()
        .unwrap_or(Value::Null);
    let summary = json!({
        "kind": "mesh_build_summary",
        "command_id": command_id,
        "build_id": build_id,
        "status": "completed",
        "mesh_generation_id": fem_mesh.generation_id,
        "size_field_count": provenance.pointer("/shared_domain_build_report/size_fields_realized")
            .and_then(Value::as_array).map(Vec::len),
        "mesh_target": "study_domain",
        "mesh_reason": mesh_reason,
        "source_scene_revision": source_scene_revision,
        "canonical_policy_snapshot": canonical_policy_snapshot,
        "shared_domain_build_mode": provenance.get("shared_domain_build_mode"),
        "effective_airbox_target": effective_airbox_target,
        "effective_per_object_targets": effective_per_object_targets,
        "size_fields_realized": size_fields_realized,
        "node_count": mesh.nodes.len(),
        "element_count": mesh.cell_count(),
        "boundary_face_count": mesh.facet_count(),
    });
    let mut history = previous_history;
    history.push(json!({
        "command_id": command_id,
        "input_sha256": input_sha256,
        "build_id": build_id,
        "status": "completed",
        "mesh_generation_id": fem_mesh.generation_id,
        "mesh_name": mesh.mesh_name,
        "generation_mode": if explicit { "explicit_shared_domain_mesh" } else { "geometry_only_shared_domain" },
        "node_count": mesh.nodes.len(),
        "element_count": mesh.cell_count(),
        "boundary_face_count": mesh.facet_count(),
        "quality": quality_summary,
        "mesh_target": "study_domain",
        "mesh_reason": mesh_reason,
        "source_scene_revision": source_scene_revision,
        "canonical_policy_snapshot": summary["canonical_policy_snapshot"],
        "mesh_provenance": provenance,
        "size_fields_realized": size_fields_realized,
        "mesh_statistics": statistics,
        "quality_data_artifact": output.quality_data_artifact,
    }));
    let mut mesh_workspace = json!({
        "status": "completed",
        "source_scene_revision": source_scene_revision,
        "geometry_input_binding": geometry_input_binding(&fem_mesh, input_sha256),
        "active_build": null,
        "last_build_error": null,
        "mesh_summary": {
            "mesh_id": fem_mesh.mesh_id,
            "mesh_name": mesh.mesh_name,
            "backend": "fem",
            "source_kind": "geometry_only_shared_domain",
            "order": provenance.get("order"),
            "geometry_order": provenance.get("geometry_order"),
            "resolved_geometry_order": if mesh.quadratic_geometry.is_some() { 2 } else { 1 },
            "hmax": hmax,
            "node_count": mesh.nodes.len(),
            "element_count": mesh.cell_count(),
            "boundary_face_count": mesh.facet_count(),
            "bounds_min": bounds_min,
            "bounds_max": bounds_max,
            "domain_mesh_mode": fem_mesh.domain_mesh_mode,
            "generation_id": fem_mesh.generation_id,
        },
        "mesh_quality_summary": quality_summary,
        "quality_data_artifact": output.quality_data_artifact,
        "size_fields_realized": size_fields_realized,
        "mesh_statistics": statistics,
        "mesh_cost_report": {
            "node_count": mesh.nodes.len(),
            "element_count": mesh.cell_count(),
            "boundary_face_count": mesh.facet_count(),
            "status": "completed",
        },
        "effective_airbox_target": summary["effective_airbox_target"],
        "effective_per_object_targets": summary["effective_per_object_targets"],
        "mesh_pipeline_status": mesh_pipeline_for_source(canonical_mesh_pipeline_completed(), explicit),
        "mesh_history": history,
        "last_build_summary": summary,
    });
    if let Some(typed_quality) = output.typed_quality_summary {
        mesh_workspace["typed_quality_summary"] = typed_quality;
    }
    if let Some(report) = shared_domain_report {
        mesh_workspace["shared_domain_report"] = report;
    }
    Ok(GeometryMeshPublication {
        fem_mesh,
        mesh_workspace,
        mesh_asset: FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(output.mesh),
            region_markers: output.region_markers,
            object_region_markers: output.object_region_markers,
            build_report,
        },
    })
}

struct ActiveGeometryMeshBuildGuard {
    builds: Arc<std::sync::Mutex<std::collections::HashMap<(String, u64), ActiveGeometryMeshBuildHandle>>>,
    key: (String, u64),
    command_id: String,
}

impl ActiveGeometryMeshBuildGuard {
    fn new(
        state: &AppState,
        context: &CurrentLiveRequestContext,
        command_id: &str,
    ) -> Self {
        Self {
            builds: Arc::clone(&state.active_geometry_mesh_builds),
            key: (context.session_id.clone(), context.session_epoch),
            command_id: command_id.to_owned(),
        }
    }
}

impl Drop for ActiveGeometryMeshBuildGuard {
    fn drop(&mut self) {
        let mut map = self
            .builds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map
            .get(&self.key)
            .is_some_and(|handle| handle.command_id == self.command_id)
        {
            map.remove(&self.key);
        }
    }
}

fn remove_active_geometry_mesh_build_handle(
    state: &AppState,
    context: &CurrentLiveRequestContext,
    command_id: &str,
) {
    let key = (context.session_id.clone(), context.session_epoch);
    let mut map = state
        .active_geometry_mesh_builds
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if map
        .get(&key)
        .is_some_and(|handle| handle.command_id == command_id)
    {
        map.remove(&key);
    }
}

/// Publish the initial in-flight `active_build`, 10-phase canonical
/// `mesh_pipeline_status`, queued `EngineLogEntry`, and active cancel handle
/// synchronously under `current_live_session_transition` before returning ACK.
pub(crate) async fn begin_geometry_mesh_build_under_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    scene_revision: u64,
) -> Result<ActiveGeometryMeshBuildHandle, ApiError> {
    let now_ms = crate::session::unix_time_millis_now();
    let handle = ActiveGeometryMeshBuildHandle::new(command_id.to_owned());
    let realtime_snapshot = {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let mut workspace_map = snapshot
            .mesh_workspace
            .as_deref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let explicit = snapshot.scene_document.as_ref().and_then(explicit_domain_source).is_some();
        workspace_map.insert("status".into(), json!("running"));
        workspace_map.insert(
            "active_build".into(),
            json!({
                "command_id": command_id,
                "build_id": command_id,
                "status": "running",
                "source_scene_revision": scene_revision,
                "mesh_target": "study_domain",
                "started_at_unix_ms": now_ms,
            }),
        );
        workspace_map.insert("last_build_error".into(), Value::Null);
        workspace_map.insert(
            "mesh_pipeline_status".into(),
            mesh_pipeline_for_source(canonical_mesh_pipeline_running(
                "geometry_realization",
                Some(if explicit { "Checking the owners of the supplied mesh." }
                     else { "Realizing authored geometry for shared-domain meshing" }),
                Some(if explicit { "Object ownership" } else { "Geometry Realization" }),
            ), explicit),
        );
        snapshot.mesh_workspace = Some(Value::Object(workspace_map).into());
        snapshot.mesh_build_revision = snapshot.mesh_build_revision.wrapping_add(1).max(1);
        snapshot.engine_log.push(EngineLogEntry {
            timestamp_unix_ms: now_ms,
            level: "info".to_string(),
            message: format!("Mesh build queued for scene revision {scene_revision}."),
            source: Some("mesh_build".to_string()),
            phase_id: Some("queued".to_string()),
            command_id: Some(command_id.to_string()),
        });
        snapshot.clone()
    };
    {
        let mut map = state
            .active_geometry_mesh_builds
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        map.insert(
            (context.session_id.clone(), context.session_epoch),
            handle.clone(),
        );
    }
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state = crate::current_live_realtime_state_from_snapshot(
        state,
        &realtime_snapshot,
        display_revision,
    )
    .await;
    if let Err(error) =
        crate::publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await
    {
        tracing::warn!(command_id = %command_id, error = %error,
            "failed to broadcast initial mesh_build realtime state");
    }
    Ok(handle)
}

pub(crate) async fn record_geometry_mesh_progress(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    phase_id: &str,
    progress_label: &str,
    message: &str,
) {
    let now_ms = crate::session::unix_time_millis_now();
    let updated_snapshot = {
        let mut current = state.current_live_state.write().await;
        let Some(snapshot) = current.as_mut() else {
            return;
        };
        if crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )
        .is_err()
        {
            return;
        }
        let active_matches = snapshot
            .mesh_workspace
            .as_deref()
            .and_then(|workspace| workspace.get("active_build"))
            .and_then(|active| active.get("command_id"))
            .and_then(Value::as_str)
            == Some(command_id);
        if !active_matches {
            return;
        }
        let mut workspace_map = snapshot
            .mesh_workspace
            .as_deref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let explicit = snapshot.scene_document.as_ref().and_then(explicit_domain_source).is_some();
        workspace_map.insert(
            "mesh_pipeline_status".into(),
            mesh_pipeline_for_source(
                canonical_mesh_pipeline_running(phase_id, Some(message), Some(progress_label)), explicit,
            ),
        );
        snapshot.mesh_workspace = Some(Value::Object(workspace_map).into());
        snapshot.mesh_build_revision = snapshot.mesh_build_revision.wrapping_add(1).max(1);
        snapshot.engine_log.push(EngineLogEntry {
            timestamp_unix_ms: now_ms,
            level: "info".to_string(),
            message: message.to_string(),
            source: Some(if explicit { "mesh_build" } else { "gmsh" }.to_string()),
            phase_id: Some(phase_id.to_string()),
            command_id: Some(command_id.to_string()),
        });
        snapshot.clone()
    };
    let display_revision = state.current_display_selection.read().await.revision;
    let realtime_state = crate::current_live_realtime_state_from_snapshot(
        state,
        &updated_snapshot,
        display_revision,
    )
    .await;
    let _ =
        crate::publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0).await;
}

/// Only the background build task owns the result after HTTP acceptance.
/// A busy store has committed nothing. Retry that publication, never the build,
/// and release both session locks between attempts. Every attempt rechecks
/// the session epoch and the command, so an earlier terminal result wins.
pub(crate) async fn finish_geometry_mesh_build(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    cancelled: bool,
    error_message: Option<String>,
) -> Result<bool, ApiError> {
    use std::time::Duration;

    let mut delay = Duration::from_millis(100);
    loop {
        let result = {
            let _transition = state.current_live_session_transition.lock().await;
            commit_geometry_mesh_terminal(
                state,
                context,
                command_id,
                cancelled,
                error_message.clone(),
                Duration::ZERO,
            )
            .await
        };
        match result {
            Err(error) if error.code.as_deref() == Some("session_store_writer_busy") => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(5));
            }
            other => return other,
        }
    }
}

/// Atomically transition an active geometry-only mesh build command to its
/// terminal outcome (`Completed`, `Failed`, or `Cancelled`), updating the
/// command journal, `mesh_workspace`, `engine_log`, and realtime subscribers.
///
/// Returns `Ok(true)` if the record transitioned from `Accepted` to terminal,
/// or `Ok(false)` if the record was already terminal.
pub(crate) async fn finalize_geometry_mesh_build_terminal_under_transition(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    cancelled: bool,
    error_message: Option<String>,
) -> Result<bool, ApiError> {
    commit_geometry_mesh_terminal(
        state,
        context,
        command_id,
        cancelled,
        error_message,
        crate::live_command_journal::LIVE_COMMAND_JOURNAL_WRITER_WAIT,
    )
    .await
}

async fn commit_geometry_mesh_terminal(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    cancelled: bool,
    error_message: Option<String>,
    writer_wait: std::time::Duration,
) -> Result<bool, ApiError> {
    remove_active_geometry_mesh_build_handle(state, context, command_id);
    let now_ms = crate::session::unix_time_millis_now();
    let snapshot_before = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .cloned()
        .ok_or_else(|| ApiError::not_found("no current workspace"))?;
    crate::ensure_current_live_request_context(
        &snapshot_before,
        context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let transitioned = crate::live_command_journal::mutate_with_writer_wait(
        state,
        &snapshot_before,
        |ledger| {
            let record = ledger
                .iter_mut()
                .find(|record| record.command.command_id == command_id)
                .ok_or_else(|| ApiError::conflict("mesh build command record missing"))?;
            if record.status != CommandLifecycleState::Accepted {
                return Ok((false, false));
            }
            if cancelled {
                record.status = CommandLifecycleState::Completed;
                record.completion_status = Some(CommandCompletionState::Cancelled);
                record.completed_at_unix_ms = Some(now_ms);
                record.error = Some("Mesh build cancelled.".to_string());
            } else if let Some(err) = error_message.as_ref() {
                record.status = CommandLifecycleState::Failed;
                record.completion_status = Some(CommandCompletionState::Failed);
                record.completed_at_unix_ms = Some(now_ms);
                record.error = Some(err.clone());
            } else {
                record.status = CommandLifecycleState::Completed;
                record.completion_status = Some(CommandCompletionState::Completed);
                record.completed_at_unix_ms = Some(now_ms);
                record.error = None;
            }
            Ok((true, true))
        },
        writer_wait,
    )
    .await?;

    if !transitioned {
        return Ok(false);
    }

    let final_snapshot = if cancelled || error_message.is_some() {
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no current workspace"))?;
        let active_phase = active_phase_id_from_mesh_workspace(snapshot.mesh_workspace.as_deref());
        let explicit = snapshot.scene_document.as_ref().and_then(explicit_domain_source).is_some();
        let mut workspace_map = snapshot
            .mesh_workspace
            .as_deref()
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        workspace_map.insert("active_build".into(), Value::Null);
        if cancelled {
            workspace_map.insert("status".into(), json!("cancelled"));
            workspace_map.insert("last_build_error".into(), Value::Null);
            workspace_map.insert(
                "mesh_pipeline_status".into(),
                mesh_pipeline_for_source(canonical_mesh_pipeline_terminal(
                    active_phase,
                    "cancelled",
                    Some("Mesh build cancelled."),
                ), explicit),
            );
            workspace_map.insert(
                "last_build_attempt".into(),
                json!({
                    "kind": "mesh_build_cancelled",
                    "command_id": command_id,
                    "build_id": command_id,
                    "status": "cancelled",
                    "completed_at_unix_ms": now_ms,
                }),
            );
            snapshot.engine_log.push(EngineLogEntry {
                timestamp_unix_ms: now_ms,
                level: "warn".to_string(),
                message: "Mesh build cancelled.".to_string(),
                source: Some("mesh_build".to_string()),
                phase_id: Some(active_phase.to_string()),
                command_id: Some(command_id.to_string()),
            });
        } else if let Some(err) = error_message.as_ref() {
            workspace_map.insert("status".into(), json!("failed"));
            workspace_map.insert("last_build_error".into(), json!(err));
            workspace_map.insert(
                "mesh_pipeline_status".into(),
                mesh_pipeline_for_source(
                    canonical_mesh_pipeline_terminal(active_phase, "failed", Some(err)), explicit,
                ),
            );
            workspace_map.insert(
                "last_build_attempt".into(),
                json!({
                    "kind": "mesh_build_failed",
                    "command_id": command_id,
                    "build_id": command_id,
                    "status": "failed",
                    "error": err,
                    "completed_at_unix_ms": now_ms,
                }),
            );
            snapshot.engine_log.push(EngineLogEntry {
                timestamp_unix_ms: now_ms,
                level: "error".to_string(),
                message: format!("Mesh build failed: {err}"),
                source: Some("mesh_build".to_string()),
                phase_id: Some(active_phase.to_string()),
                command_id: Some(command_id.to_string()),
            });
        }
        snapshot.mesh_workspace = Some(Value::Object(workspace_map).into());
        snapshot.mesh_build_revision = snapshot.mesh_build_revision.wrapping_add(1).max(1);
        snapshot.clone()
    } else {
        state
            .current_live_state
            .read()
            .await
            .as_ref()
            .cloned()
            .unwrap_or(snapshot_before)
    };

    let display_revision = state.current_display_selection.read().await.revision;
    let realtime =
        crate::current_live_realtime_state_from_snapshot(state, &final_snapshot, display_revision)
            .await;
    let completed = !cancelled && error_message.is_none();
    crate::publish_current_live_realtime_batch_changed(state, &realtime, completed, 0).await?;
    Ok(true)
}

/// Mesh the current scene and publish the result into the live read model.
/// The caller owns the command journal record; this function only produces
/// the mesh and fails without mutating the workspace when meshing fails.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn build_and_publish_geometry_mesh(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    scene: SceneDocument,
) -> Result<(), ApiError> {
    let handle = ActiveGeometryMeshBuildHandle::new(command_id.to_owned());
    build_and_publish_geometry_mesh_with_handle(state, context, command_id, scene, handle).await
}

fn explicit_asset_root(script_path: &str, session_dir: Option<&Path>, workspace_root: &Path) -> std::path::PathBuf {
    // Match Script Apply for scratch buffers and internal .fullmag/scene_document.py scripts.
    let path = Path::new(script_path.trim());
    let root = crate::script::resolve_python_session_context(path, None, session_dir);
    root.current_dir.unwrap_or(workspace_root).to_path_buf()
}

pub(crate) async fn build_and_publish_geometry_mesh_with_handle(
    state: &Arc<AppState>,
    context: &CurrentLiveRequestContext,
    command_id: &str,
    scene: SceneDocument,
    handle: ActiveGeometryMeshBuildHandle,
) -> Result<(), ApiError> {
    let _active_guard = ActiveGeometryMeshBuildGuard::new(state, context, command_id);
    if handle.cancel.is_cancelled() {
        return Err(ApiError::conflict_with_code(
            crate::script::PYTHON_HELPER_CANCELLED_CODE,
            "Mesh build cancelled.",
        ));
    }
    let (previous_history, source_asset_root) = {
        let current = state.current_live_state.read().await;
        let snapshot = current
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let previous_history = snapshot
            .mesh_workspace
            .as_deref()
            .and_then(|workspace| workspace.get("mesh_history"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let source_asset_root = if explicit_domain_source(&scene).is_some() {
            let session_dir = crate::router_v2::handlers::fs::snapshot_session_dir(snapshot);
            explicit_asset_root(
                &snapshot.session.script_path, session_dir.as_deref(), &state.current_workspace_root,
            )
        } else {
            crate::imported_geometry_sources::script_asset_root(
                &snapshot.session.script_path, &state.current_workspace_root,
            )
        };
        (previous_history, source_asset_root)
    };
    let payload = geometry_only_mesh_payload(&scene)?;
    let input_sha256 = mesh_input_sha256(&scene, &payload);
    let canonical_policy_snapshot = canonical_mesh_policy_snapshot(&scene);
    let (progress_tx, mut progress_rx) =
        tokio::sync::mpsc::channel::<crate::script::PythonHelperProgress>(128);
    let progress_state = Arc::clone(state);
    let progress_context = context.clone();
    let progress_command_id = command_id.to_owned();
    let progress_cancel = handle.cancel.clone();
    let progress_task = tokio::spawn(async move {
        let mut active_phase = "geometry_realization";
        while let Some(progress) = progress_rx.recv().await {
            if progress_cancel.is_cancelled() {
                break;
            }
            active_phase = next_geometry_mesh_phase(active_phase, &progress.label, &progress.message);
            record_geometry_mesh_progress(
                &progress_state,
                &progress_context,
                &progress_command_id,
                active_phase,
                &progress.label,
                &progress.message,
            )
            .await;
        }
    });
    let workspace_root = state.current_workspace_root.clone();
    let repo_root = state.repo_root.clone();
    let store_root = state.submit_store_root.clone();
    let owner = context.clone();
    let build_command_id = command_id.to_owned();
    let source_scene_revision = scene.revision;
    let captured_input = input_sha256.clone();
    let blocking_cancel = handle.cancel.clone();
    let blocking_result = tokio::task::spawn_blocking(move || {
        if blocking_cancel.is_cancelled() {
            return Err(ApiError::conflict_with_code(
                crate::script::PYTHON_HELPER_CANCELLED_CODE,
                "Mesh build cancelled.",
            ));
        }
        let explicit = explicit_domain_source(&scene).is_some();
        let frozen_scene = if explicit {
            scene
        } else {
            crate::imported_geometry_sources::snapshot_pinned_stl_sources(
                &repo_root, &workspace_root, Some(&source_asset_root), &scene,
            )?
        };
        let region_owners = fullmag_authoring::scene_solve_objects(&frozen_scene)
            .flat_map(|object| {
                object.regions.iter().map(move |region| {
                    (region.region_id.clone(), object.id.clone())
                })
            })
            .collect::<BTreeMap<_, _>>();
        let frozen_payload =
            geometry_only_mesh_execution_payload(&frozen_scene, Some(&source_asset_root))?;
        let _ = progress_tx.try_send(crate::script::PythonHelperProgress {
            label: if explicit { "Archive import" } else { "Policy Resolution" }.to_string(),
            message: if explicit {
                "Validating the explicit shared-domain solver mesh.".to_string()
            } else {
                "Resolved shared-domain mesh policy; launching Gmsh mesher.".to_string()
            },
        });
        let output = run_geometry_mesh_build_with_progress(
            &repo_root,
            Some(&source_asset_root),
            &frozen_payload,
            &progress_tx,
            &blocking_cancel,
        )?;
        if blocking_cancel.is_cancelled() {
            return Err(ApiError::conflict_with_code(
                crate::script::PYTHON_HELPER_CANCELLED_CODE,
                "Mesh build cancelled.",
            ));
        }
        let _ = progress_tx.try_send(crate::script::PythonHelperProgress {
            label: "Resource Publish".to_string(),
            message: "Publishing shared-domain mesh resource.".to_string(),
        });
        let conformal_owners = fullmag_authoring::scene_solve_objects(&frozen_scene)
            .flat_map(|object| {
                object.regions.iter()
                    .filter(|region| region.enabled && region.realization_policy
                        == fullmag_authoring::SceneRegionRealizationPolicy::Conformal)
                    .map(move |region| (region.region_id.clone(), object.id.clone()))
            })
            .collect();
        let mut publication = geometry_mesh_publication(
            output,
            &conformal_owners,
            &build_command_id,
            source_scene_revision,
            &captured_input,
            previous_history,
            canonical_policy_snapshot,
            &region_owners,
        )?;
        // The script's original source and marker tables remain authoritative for Compute.
        if let Some(root) = store_root.filter(|_| !explicit) {
            match persist_geometry_reuse_asset(
                &root, &owner, source_scene_revision, captured_input, &publication.mesh_asset,
            ) {
                Ok(reference) => publication.mesh_workspace[GEOMETRY_REUSE_KEY] = json!(reference),
                Err(error) => tracing::warn!(error = %error, "geometry mesh published without a reusable asset"),
            }
        }
        Ok::<_, ApiError>((publication.fem_mesh, publication.mesh_workspace))
    })
    .await;
    let _ = progress_task.await;
    let publication = blocking_result
        .map_err(|error| ApiError::internal(format!("geometry mesh build task failed: {error}")))??;

    let damping_snapshot = {
        let _transition = state.current_live_session_transition.lock().await;
        if handle.cancel.is_cancelled() {
            return Err(ApiError::conflict_with_code(
                crate::script::PYTHON_HELPER_CANCELLED_CODE,
                "Mesh build cancelled.",
            ));
        }
        if !state
            .current_command_ledger
            .lock()
            .await
            .iter()
            .any(|record| {
                record.command.command_id == command_id
                    && record.status == CommandLifecycleState::Accepted
            })
        {
            return Err(ApiError::conflict_with_code(
                "geometry_mesh_command_inactive",
                "the mesh build command is no longer active",
            ));
        }
        let mut current = state.current_live_state.write().await;
        let snapshot = current
            .as_mut()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let current_scene = snapshot
            .scene_document
            .as_ref()
            .ok_or_else(|| ApiError::conflict("the authored scene was removed while meshing"))?;
        let same_inputs = geometry_only_mesh_payload(current_scene)
            .is_ok_and(|payload| mesh_input_sha256(current_scene, &payload) == input_sha256);
        if !same_inputs {
            return Err(ApiError::conflict_with_code(
                "geometry_mesh_inputs_changed",
                "the authored geometry or mesh policy changed while meshing",
            ));
        }
        let validated_scene_revision = current_scene.revision;
        let node_count = publication.0.nodes.len();
        let element_count = publication.0.cell_count();
        // This is the selected geometry domain, even if the preceding run
        // used an FDM execution plan. Retain unrelated metadata and history,
        // and keep/restore FEM authoring capabilities so post-mesh study
        // stage authoring stays enabled instead of turning stale.
        let mut metadata = snapshot.metadata.as_deref()
            .and_then(Value::as_object).cloned().unwrap_or_default();
        for key in ["execution_plan", "artifact_layout", "live_preview", "magnetic_state_present"] {
            metadata.remove(key);
        }
        metadata.insert(
            "capabilities".into(),
            post_mesh_build_capabilities_value(snapshot, current_scene),
        );
        let mut published = snapshot.clone();
        crate::live_accepted_execution::clear_accepted_preparation_failure(&mut published);
        crate::session::apply_current_live_snapshot(
            &mut published,
            CurrentLiveSnapshotRequest {
                session_id: context.session_id.clone(),
                session: None,
                session_status: None,
                metadata: Some(Value::Object(metadata)),
                mesh_workspace: Some(publication.1),
                stage_execution: None,
                simulation_preparation: None,
                run: None,
                live_state: None,
                frozen_spins_runtime_status: None,
                coupled_checkpoint: None,
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: true,
                engine_log: None,
                solver_profile: None,
                fem_mesh: Some(publication.0),
            },
        )?;
        crate::live_accepted_execution::clear_accepted_preparation_failure(&mut published);
        published.engine_log.push(EngineLogEntry {
            timestamp_unix_ms: crate::session::unix_time_millis_now(),
            level: "info".to_string(),
            message: format!(
                "Mesh build completed: {node_count} nodes, {element_count} elements."
            ),
            source: Some("mesh_build".to_string()),
            phase_id: Some("resource_publish".to_string()),
            command_id: Some(command_id.to_string()),
        });
        crate::session::clear_mesh_dirty_tags_for_built_scene(
            &mut published,
            validated_scene_revision,
        );
        let refresh = crate::live_authored_damping::geometry::invalidate_for_build(
            &mut published, validated_scene_revision,
        );
        *snapshot = published;
        refresh.then(|| snapshot.clone())
    };
    if let Some(snapshot) = damping_snapshot {
        crate::live_authored_damping::geometry::refresh_after_build(state, context, snapshot).await;
    }
    if let Some(snapshot) = state.current_live_state.read().await.as_ref().cloned() {
        let display_revision = state.current_display_selection.read().await.revision;
        let realtime_state =
            crate::current_live_realtime_state_from_snapshot(state, &snapshot, display_revision)
                .await;
        crate::publish_current_live_realtime_batch_changed(state, &realtime_state, false, 0)
            .await?;
    }
    Ok(())
}

/// Capabilities metadata published alongside a geometry-only shared-domain FEM
/// mesh. Preserves/restores FEM authoring capabilities when the active lane is
/// FEM so study/stage authoring stays enabled after meshing, while still
/// clearing stale non-FEM (e.g. preceding FDM run) capabilities to `null`.
fn post_mesh_build_capabilities_value(
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
) -> Value {
    let backend = {
        let authored = scene.study.requested_backend.trim();
        if !authored.is_empty() {
            authored
        } else {
            snapshot.session.requested_backend.trim()
        }
    };
    let device = {
        let authored = scene.study.requested_device.trim();
        if !authored.is_empty() {
            authored
        } else {
            snapshot.session.requested_device.trim()
        }
    };
    let precision = {
        let authored = scene.study.requested_precision.trim();
        if !authored.is_empty() {
            authored
        } else {
            snapshot.session.requested_precision.trim()
        }
    };
    let resolved_backend = snapshot
        .session
        .resolved_backend
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if !backend.eq_ignore_ascii_case("fem")
        || resolved_backend.is_some_and(|resolved| !resolved.eq_ignore_ascii_case("fem"))
    {
        return Value::Null;
    }
    if let Some(capabilities) = fullmag_runner::scratch_authoring_capabilities(
        &backend.to_ascii_lowercase(),
        &device.to_ascii_lowercase(),
        &precision.to_ascii_lowercase(),
    ) {
        return serde_json::to_value(capabilities).unwrap_or(Value::Null);
    }
    if let (Some(rb), Some(rd), Some(rp)) = (
        resolved_backend,
        snapshot.session.resolved_device.as_deref().map(str::trim),
        snapshot.session.resolved_precision.as_deref().map(str::trim),
    ) {
        if let Some(capabilities) = fullmag_runner::scratch_authoring_capabilities(
            &rb.to_ascii_lowercase(),
            &rd.to_ascii_lowercase(),
            &rp.to_ascii_lowercase(),
        ) {
            return serde_json::to_value(capabilities).unwrap_or(Value::Null);
        }
    }
    // Preserve an already-resolved FEM time-domain capability profile (for
    // example, after an earlier `fem_native_gpu` execution) when its device
    // matches the session's resolved device.
    if let Some(existing) = snapshot.capabilities.as_ref() {
        let resolved_device = snapshot
            .session
            .resolved_device
            .as_deref()
            .map(str::trim);
        let matches_resolved_fem_lane = match existing.engine_id {
            fullmag_runner::RuntimeEngineId::FemCpuNative => {
                resolved_device.is_some_and(|value| value.eq_ignore_ascii_case("cpu"))
            }
            fullmag_runner::RuntimeEngineId::FemNativeGpu => {
                resolved_device.is_some_and(|value| value.eq_ignore_ascii_case("gpu"))
            }
            _ => false,
        };
        if matches_resolved_fem_lane {
            return serde_json::to_value(existing).unwrap_or(Value::Null);
        }
    }
    Value::Null
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_domain_options_parse_authored_text_and_drop_unset_values() {
        let policy = ScriptBuilderMeshState {
            hmax: "1e-8".to_string(),
            hmin: String::new(),
            optimize: "Netgen".to_string(),
            order: Some(2),
            ..ScriptBuilderMeshState::default()
        };

        let options = shared_domain_mesh_options(&policy).unwrap();

        assert_eq!(options.get("hmax"), Some(&json!(1e-8)));
        assert!(!options.contains_key("hmin"));
        assert!(!options.contains_key("order"));
        assert_eq!(options.get("optimize"), Some(&json!("Netgen")));
    }

    #[test]
    fn geometry_mesh_publication_resolves_explicit_script_and_scratch_roots() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path();
        let session = workspace.join("session");
        let meta = session.join(crate::session_files::INTERNAL_SESSION_META_DIR);
        std::fs::create_dir_all(&meta).unwrap();
        let scratch = meta.join("scene_document.py");
        let script = workspace.join("named.py");
        assert_eq!(explicit_asset_root("", Some(&session), workspace), session);
        assert_eq!(explicit_asset_root(scratch.to_str().unwrap(), Some(&session), workspace), session);
        assert_eq!(explicit_asset_root(script.to_str().unwrap(), Some(&session), workspace), workspace);
    }

    #[test]
    fn geometry_mesh_publication_import_preserves_quadratic_edge_points() {
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![[0.; 3], [1e-8, 0., 0.], [0., 1e-8, 0.], [0., 0., 1e-8]];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        let curved = [5e-9, 0., -1e-10];
        mesh.quadratic_geometry = Some(fullmag_ir::QuadraticGeometryIR {
            edges: vec![[0, 1], [0, 2], [0, 3], [1, 2], [1, 3], [2, 3]],
            points_m: vec![curved, [0., 5e-9, 0.], [0., 0., 5e-9],
                           [5e-9, 5e-9, 0.], [5e-9, 0., 5e-9], [0., 5e-9, 5e-9]],
        });
        let digest = "a".repeat(64);
        let output = GeometryMeshBuildOutput {
            schema: GEOMETRY_MESH_BUILD_SCHEMA.into(),
            mesh,
            region_markers: vec![FemDomainRegionMarkerIR { geometry_name: "body".into(), marker: 1 }],
            object_region_markers: vec![],
            quality: None,
            quality_data_artifact: None,
            typed_quality_summary: None,
            mesh_statistics: None,
            mesh_provenance: Some(json!({
                "shared_domain_build_mode": "explicit", "source_sha256": digest,
            })),
        };
        let published = geometry_mesh_publication(
            output, &BTreeMap::new(), "file", 4, "sha-input", Vec::new(), json!({}),
            &BTreeMap::new(),
        ).unwrap();
        let ws = &published.mesh_workspace;
        assert_eq!(ws["mesh_history"][0]["mesh_provenance"]["source_sha256"], digest);
        assert_eq!(ws["mesh_summary"]["resolved_geometry_order"], 2);
        assert_eq!(ws["mesh_summary"]["bounds_min"][2], curved[2]);
        assert_eq!(ws["mesh_pipeline_status"][5]["label"], "Archive import");
        assert!(published.fem_mesh.quadratic_geometry.unwrap().points_m.contains(&curved));
    }

    #[test]
    fn geometry_mesh_publication_keeps_explicit_sources_and_checks_ownership() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "study": {
                "requested_backend": "fem", "fem_geometry_order": "quadratic",
                "shared_domain_mesh_source": {
                    "kind": "explicit", "source": "pair.fullmag-mesh",
                    "region_markers": [{"geometry_name": "Ni", "marker": 1}],
                    "marker_owners": [{
                        "table": "region_markers", "geometry_name": "Ni", "marker": 1,
                        "target": {"object_id": "sample"}
                    }]
                }
            },
            "objects": [{
                "id": "sample", "name": "Ni 30 nm", "role": "magnet", "material_ref": "Ni",
                "geometry": {"geometry_name": "Ni", "geometry_kind": "Box",
                             "geometry_params": {"size": [8e-8,6e-8,4e-8]}}
            }]
        })).unwrap();
        let initial = geometry_only_mesh_payload(&scene).unwrap();
        assert_eq!(initial["shared_domain_mesh_source"]["source"], "pair.fullmag-mesh");
        assert_eq!(initial["geometry_object_ids"]["sample"], "sample");
        assert_eq!(initial["geometry_order"], "quadratic");
        assert!(initial["hmax"].is_null());
        let hash = mesh_input_sha256(&scene, &initial);
        let signature = crate::scene_mesh_signature(&scene);
        let request = serde_json::from_value(json!({"session_id":"explicit-quality"})).unwrap();
        let snapshot = crate::session::default_current_live_state(&request);
        let error = crate::live_mesh_refinement::prepare_quality_rule(
            &mut scene, &snapshot, &json!({}),
        ).unwrap_err();
        assert!(error.message.contains("generated domain"));
        assert_eq!(signature, crate::scene_mesh_signature(&scene));
        let Some(fullmag_authoring::ScriptBuilderSharedDomainMeshSource::Explicit {
            source, ..
        }) = &mut scene.study.shared_domain_mesh_source else { panic!("missing source") };
        *source = "other.fullmag-mesh".into();
        let changed = geometry_only_mesh_payload(&scene).unwrap();
        assert_ne!(signature, crate::scene_mesh_signature(&scene));
        assert_ne!(hash, mesh_input_sha256(&scene, &changed));
        scene.objects[0].id = "elsewhere".into();
        assert!(geometry_only_mesh_payload(&scene).is_err());
    }

    #[test]
    fn geometry_mesh_publication_prefers_canonical_shared_limits_over_legacy_aliases() {
        let policy = ScriptBuilderMeshState {
            hmax: "1e-8".into(),
            hmin: "5e-9".into(),
            growth_rate: "2.0".into(),
            maximum_element_size: Some("2e-9".into()),
            minimum_element_size: Some("1e-9".into()),
            maximum_element_growth_rate: Some("1.2".into()),
            ..Default::default()
        };
        let options = shared_domain_mesh_options(&policy).unwrap();
        assert_eq!(body_hmax(&options, &[], 1), Some(2e-9));
        assert_eq!(options["minimum_element_size"], 1e-9);
        assert_eq!(options["maximum_element_growth_rate"], 1.2);
        for alias in ["hmax", "hmin", "growth_rate"] {
            assert!(!options.contains_key(alias));
        }
    }

    #[test]
    fn cad_entities_payload_and_build_share_regions_transforms_and_material_bindings() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version":"scene.v2", "study":{"requested_backend":"fem"},
            "objects":[{
                "id":"a", "name":"Plate", "role":"magnet", "material_ref":"Ni",
                "geometry":{"geometry_kind":"Box","geometry_params":{"size":[8e-8,6e-8,4e-8]}},
                "regions":[{
                    "owner_object":"a", "region_id":"core", "name":"Core", "frame":"object",
                    "realization_policy":"conformal",
                    "material_overrides":[{"parameter":"alpha", "value":{"kind":"constant", "value":0.04, "unit":"1"}}],
                    "shape":{"kind":"box","size":[3e-8,3e-8,3e-8],"center":[0.,0.,0.]}
                }],
                "object_mesh":{"mode":"inherit","size_fields":[{"kind":"LocalRule","params":{
                    "id":"near", "name":"Near", "frame":"object", "enabled":true,
                    "hmax":2e-9, "transition":3e-9, "target":{
                        "kind":"cad", "level":"boundary", "mode":"material",
                        "include":[], "exclude":[], "angle_deg":30, "hmin":1e-9,
                        "thickness":5e-9, "growth":1.2, "scope":"material"
                    }
                }}]}
            }]
        })).unwrap();
        scene.objects[0].transform.translation = [1e-9, 0.0, 0.0];
        let catalog = cad_catalog_payload(&scene, true).unwrap();
        let build = geometry_only_mesh_payload(&scene).unwrap();
        assert_eq!(catalog["object_regions"][0]["owner_geometry_name"], "a");
        assert_eq!(catalog["geometry_material_ids"]["a"], "Ni");
        assert_eq!(catalog["object_regions"][0]["material_overrides"][0]["parameter"], "alpha");
        for key in ["geometries", "geometry_object_ids", "geometry_material_ids", "object_regions"] {
            assert_eq!(catalog[key], build[key]);
        }
        // Reject older CAD bindings, including ones whose automatic
        // selection omitted joins between distinct tangential faces.
        let mut cad_only = scene.clone();
        cad_only.objects[0].regions.clear();
        for enabled in [true, false] {
            cad_only.objects[0].object_mesh.as_mut().unwrap().size_fields[0].params["enabled"] =
                json!(enabled);
            let input = geometry_only_mesh_payload(&cad_only).unwrap();
            let legacy = json!({
                "schema_version": GEOMETRY_INPUT_BINDING_SCHEMA,
                "payload": &input,
                "authored_topology": crate::scene_mesh_signature(&cad_only),
            });
            let expected = if enabled {
                let mut versioned = legacy.clone();
                versioned["cad_selection_policy"] = json!("owner_sizing.v3");
                versioned
            } else {
                legacy.clone()
            };
            let digest = mesh_input_sha256(&cad_only, &input);
            assert_eq!(digest, fullmag_session::canonical_json_sha256(&expected));
            assert_eq!(digest != fullmag_session::canonical_json_sha256(&legacy), enabled);
            let mut previous = legacy;
            if enabled {
                previous["cad_selection_policy"] = json!("owner_sizing.v2");
            }
            assert_eq!(digest != fullmag_session::canonical_json_sha256(&previous), enabled);
        }
        let bound = crate::scene_mesh_signature(&scene);
        let overrides = std::mem::take(&mut scene.objects[0].regions[0].material_overrides);
        let signature = crate::scene_mesh_signature(&scene);
        assert_ne!(bound, signature);
        scene.objects[0].material_ref = "Py".into();
        assert_ne!(signature, crate::scene_mesh_signature(&scene));
        scene.objects[0].object_mesh = None;
        let unbound = crate::scene_mesh_signature(&scene);
        scene.objects[0].regions[0].material_overrides = overrides;
        scene.objects[0].material_ref = "Ni".into();
        assert!(geometry_only_mesh_payload(&scene).unwrap()["object_regions"][0]
            .get("material_overrides").is_none());
        assert_eq!(unbound, crate::scene_mesh_signature(&scene));
    }

    #[test]
    fn geometry_mesh_publication_keeps_canonical_history_and_only_active_inherited_fields() {
        let scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "a", "name": "First", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}},
                "object_mesh": {
                    "mode": "inherit", "maximum_element_size": "7e-9", "minimum_element_size": "3e-9",
                    "size_fields": [{"kind": "LocalRule", "params": {
                        "id": "tip", "name": "Tip", "frame": "object", "enabled": true,
                        "hmax": 1e-9, "transition": 2e-9, "target": {"kind": "point", "center": [0., 0., 0.]}
                    }}]
                },
                "regions": [{
                    "region_id": "a:core", "name": "Core", "owner_object": "a",
                    "shape": {"kind": "box", "size": [2e-8, 2e-8, 2e-8], "center": [0., 0., 0.]},
                    "realization_policy": "conformal", "frame": "world",
                    "mesh_policy": {"maximum_element_size": 5e-9},
                    "material_transition": {"kind": "sharp"}
                }]
            }, {
                "id": "b", "name": "Second", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 1e-8}}
            }],
            "study": {"mesh_interfaces": [{
                "interface_id": "ab", "owner_a": "a", "owner_b": "b",
                "config": {"interface_hmax": "2e-9", "interface_thickness": "4e-9"}
            }]},
            "universe": {"mode": "manual", "size": [3e-7, 3e-7, 3e-7]}
        })).unwrap();
        let payload = geometry_only_mesh_payload(&scene).unwrap();
        let active = &payload["mesh_options"]["per_geometry"][0];
        assert_eq!(active["object_id"], "a");
        assert_eq!(active["size_fields"][0]["params"]["id"], "tip");
        assert!(active.get("minimum_element_size").is_none());
        assert!(active.get("maximum_element_size").is_none());
        let snapshot = canonical_mesh_policy_snapshot(&scene);
        assert_eq!(snapshot["objects"]["a"]["maximum_element_size"], "7e-9");
        assert_eq!(snapshot["objects"]["a"]["size_fields"], active["size_fields"]);
        assert_eq!(snapshot["regions"][0]["region_id"], "a:core");
        assert_eq!(snapshot["mesh_interfaces"], payload["mesh_interfaces"]);
        assert_eq!(snapshot["mesh_interfaces"][0]["interface_id"], "ab");
    }

    #[test]
    fn implicit_air_grading_invalidates_previous_mesh_bindings() {
        let scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "a", "name": "First", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}}
            }],
            "study": {"requested_backend": "fem"},
            "universe": {"mode": "manual", "size": [3e-7, 3e-7, 3e-7], "airbox_hmax": 6e-8}
        })).unwrap();
        let changed = |payload: &Value| {
            let previous = fullmag_session::canonical_json_sha256(&json!({
                "schema_version": GEOMETRY_INPUT_BINDING_SCHEMA,
                "payload": payload,
                "authored_topology": crate::scene_mesh_signature(&scene),
            }));
            mesh_input_sha256(&scene, payload) != previous
        };
        let mut payload = geometry_only_mesh_payload(&scene).unwrap();
        assert!(changed(&payload));
        payload["declared_universe"]["airbox_hmin"] = json!(1e-8);
        assert!(!changed(&payload));
        payload["declared_universe"] = json!({"padding": [0., 0., 1e-7]});
        assert!(changed(&payload));
        payload["automatic_scene"] = json!({});
        assert!(!changed(&payload));
    }

    #[test]
    fn geometry_order_reaches_both_build_paths_and_invalidates_reuse() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "a", "name": "First", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}}
            }],
            "study": {"requested_backend": "fem"},
            "universe": {"mode": "manual", "size": [3e-7, 3e-7, 3e-7]}
        })).unwrap();
        let initial = geometry_only_mesh_payload(&scene).unwrap();
        assert!(initial.get("geometry_order").is_none());
        let hash = mesh_input_sha256(&scene, &initial);
        scene.study.fem_geometry_order = Some(fullmag_ir::FemGeometryOrderIR::Auto);
        let payload = geometry_only_mesh_payload(&scene).unwrap();
        assert_eq!(payload["geometry_order"], "auto");
        assert_eq!(payload["order"], 1);
        assert_ne!(hash, mesh_input_sha256(&scene, &payload));
        let automatic = automatic_mesh_scene_input(&scene).unwrap();
        assert_eq!(automatic["study"]["fem_geometry_order"], "auto");
        let before = crate::scene_mesh_signature(&scene);
        scene.study.fem_magnetization_order = Some(2);
        assert_eq!(before, crate::scene_mesh_signature(&scene));
    }

    #[test]
    fn geometry_mesh_publication_projects_periodic_pairs_from_defaults_or_axes() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "a", "name": "First", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}}
            }],
            "study": {"pbc": {"axes": ["periodic", "open", "periodic"], "demag": "open"}},
            "universe": {"mode": "manual", "size": [3e-7, 3e-7, 3e-7]}
        })).unwrap();
        let pairs = |scene: &SceneDocument| {
            geometry_only_mesh_payload(scene).unwrap()["mesh_options"]["periodic_pair_ids"].clone()
        };
        assert_eq!(pairs(&scene), json!(["x_faces", "z_faces"]));
        scene.study.pbc = Some(None);
        assert!(pairs(&scene).is_null());
        scene.study.mesh_defaults.periodic_pair_ids = vec!["y_faces".into()];
        assert_eq!(pairs(&scene), json!(["y_faces"]));
        scene.study.shared_domain_mesh.periodic_pair_ids = vec!["x_faces".into()];
        let restored = serde_json::from_value(serde_json::to_value(&scene).unwrap()).unwrap();
        assert_eq!(pairs(&restored), json!(["x_faces"]));
    }

    #[test]
    fn geometry_only_mesh_tracks_region_policy_without_material_or_display_state() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "sphere-1", "name": "Sphere", "role": "magnet", "material_ref": "",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}},
                "regions": [{
                    "region_id": "sphere-1:core", "name": "Core", "owner_object": "sphere-1",
                    "shape": {"kind": "box", "size": [2e-8, 2e-8, 2e-8], "center": [0.0, 0.0, 0.0]},
                    "realization_policy": "conformal", "frame": "world",
                    "mesh_policy": {"maximum_element_size": 5e-9, "transition_distance": 2e-9},
                    "material_transition": {"kind": "sharp"}
                }]
            }],
            "universe": {"mode": "manual", "size": [3e-7, 3e-7, 3e-7],
                "airbox_hmax": 6e-8, "airbox_hmin": 1e-8}
        })).unwrap();
        let payload = geometry_only_mesh_payload(&scene).unwrap();
        let region = &payload["object_regions"][0];
        assert_eq!(region["owner_geometry_name"], "sphere-1");
        assert_eq!(region["owner_object"], "sphere-1");
        assert_eq!(region["region_id"], "sphere-1:core");
        assert_eq!(region["frame"], "world");
        assert_eq!(region["realization_policy"], "conformal");
        assert_eq!(region["mesh_policy"]["transition_distance"], 2e-9);
        assert!(region.get("material_transition").is_none());
        // A pre-fix publication may have used untranslated CAD or an unbounded
        // cylinder. Only inputs that realize region geometry need a new digest.
        let legacy = |scene: &SceneDocument, payload: &Value| {
            fullmag_session::canonical_json_sha256(&json!({
                "schema_version": GEOMETRY_INPUT_BINDING_SCHEMA,
                "payload": payload,
                "authored_topology": crate::scene_mesh_signature(scene),
            }))
        };
        assert_ne!(mesh_input_sha256(&scene, &payload), legacy(&scene, &payload));
        let mut no_policy = scene.clone();
        no_policy.objects[0].regions[0].mesh_policy = None;
        let conformal_only = geometry_only_mesh_payload(&no_policy).unwrap();
        assert_ne!(mesh_input_sha256(&no_policy, &conformal_only), legacy(&no_policy, &conformal_only));
        no_policy.objects[0].regions[0].enabled = false;
        let inactive = geometry_only_mesh_payload(&no_policy).unwrap();
        assert_eq!(mesh_input_sha256(&no_policy, &inactive), legacy(&no_policy, &inactive));
        no_policy.objects[0].regions.clear();
        let plain = geometry_only_mesh_payload(&no_policy).unwrap();
        assert_eq!(mesh_input_sha256(&no_policy, &plain), legacy(&no_policy, &plain));
        scene.objects[0].regions[0].name = "Renamed".into();
        assert_eq!(geometry_only_mesh_payload(&scene).unwrap(), payload);
        scene.objects[0].regions[0].mesh_policy.as_mut().unwrap().maximum_element_size = Some(3e-9);
        let refined = geometry_only_mesh_payload(&scene).unwrap();
        assert_eq!(refined["object_regions"][0]["mesh_policy"]["maximum_element_size"], 3e-9);
        assert_ne!(refined, payload);
        scene.objects[0].regions[0].owner_object = "another-sphere".into();
        assert!(geometry_only_mesh_payload(&scene).is_err());
    }

    #[test]
    fn prepared_fields_bind_the_built_geometry_for_custom_object_mesh_sizes() {
        let disk_radius = 150.0_f64 * 1e-9;
        let airbox_x = 600.0_f64 * 1e-9;
        let scene: SceneDocument = serde_json::from_value(json!({
            "version":"scene.v2",
            "objects":[{
                "id":"disk", "name":"Disk", "role":"magnet", "material_ref":"",
                "geometry":{"geometry_kind":"Cylinder", "geometry_params":{
                    "radius":disk_radius,"height":1e-8,"axis":[0.0,0.0,1.0]
                }},
                "object_mesh":{"mode":"custom", "maximum_element_size":"1.25e-8"}
            }],
            "universe":{"mode":"manual","size":[airbox_x,airbox_x,1e-7]}
        }))
        .unwrap();
        let mut problem = ProblemIR::bootstrap_example();
        problem.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        problem.magnets[0].object_id = Some("disk".into());
        let solver_name = problem.geometry.entries[0].name().to_owned();
        problem.geometry.entries[0] = fullmag_ir::GeometryEntryIR::Cylinder {
            name: solver_name.clone(),
            radius: 1.5e-7,
            height: 1e-8,
            axis: [0.0, 0.0, 1.0],
        };
        problem.problem_meta.runtime_metadata.insert(
            "study_universe".into(), json!({"mode":"manual","size":[6e-7,6e-7,1e-7]}),
        );
        let mesh = MeshIR::default();
        let asset = FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh.clone()),
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name:"disk".into(),
                marker:1,
            }],
            object_region_markers: vec![],
            build_report: None,
        };

        bind_geometry_for_prepared_fields(
            &mut problem, &scene, asset, &json!({"source":"geometry_only_mesh"}),
        )
        .unwrap();

        let fullmag_ir::GeometryEntryIR::Cylinder { radius, .. } = &problem.geometry.entries[0]
        else {
            panic!("expected the exact authored cylinder");
        };
        assert_eq!(*radius, disk_radius);
        assert_eq!(problem.problem_meta.runtime_metadata["study_universe"]["size"][0], airbox_x);
        let retained = problem.geometry_assets.unwrap().fem_domain_mesh_asset.unwrap();
        assert_eq!(retained.region_markers[0].geometry_name, solver_name);
        assert_eq!(retained.mesh, Some(mesh));
    }

    #[test]
    fn geometry_binding_survives_coefficients_and_rejects_changed_mesh_at_equal_node_count() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version":"scene.v2",
            "revision":7,
            "objects":[{
                "id":"film", "name":"Film", "role":"magnet",
                "geometry":{"geometry_kind":"Box", "geometry_params":{"size":[3e-9,3e-9,3e-9]}},
                "material_ref":"first"
            }],
            "materials":[
                {"id":"first","name":"First","properties":{"Ms":800000.0,"Aex":1e-11}},
                {"id":"second","name":"Second","properties":{"Ms":600000.0,"Aex":1e-11,"alpha":0.3}}
            ]
        }))
        .unwrap();
        scene.study.requested_backend = "fem".into();
        let input_sha = mesh_input_sha256(&scene, &geometry_only_mesh_payload(&scene).unwrap());
        let request = serde_json::from_value(json!({"session_id":"geometry-binding"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-9, 0.0, 0.0],
            [0.0, 1e-9, 0.0],
            [0.0, 0.0, 1e-9],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        let payload =
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh, &[], &[], None);
        snapshot.mesh_workspace = Some(
            json!({
                "geometry_input_binding": geometry_input_binding(&payload, &input_sha),
                "mesh_summary": {"source_kind":"geometry_only_shared_domain"},
                "last_build_summary": {"source_scene_revision":7}
            })
            .into(),
        );
        snapshot.fem_mesh = Some(payload.into());
        snapshot.scene_document = Some(scene.clone());

        let mut edited = scene.clone();
        edited.revision = 8;
        edited.materials[0].properties.ms = Some(700000.0);
        edited.objects[0].material_ref = "second".into();
        edited.objects[0].magnetization_ref = Some("new-texture".into());
        snapshot.scene_document = Some(edited.clone());
        assert_eq!(
            bound_geometry_mesh_is_current(&snapshot, &edited),
            Some(true)
        );
        assert!(
            crate::router_v2::handlers::meshing::mesh::shared_domain_mesh_is_current(
                &snapshot, &edited
            )
        );
        assert_eq!(
            crate::router_v2::handlers::meshing::mesh::mesh_source_scene_revision(&snapshot),
            Some(7)
        );

        let mut moved = edited.clone();
        moved.objects[0].transform.translation[0] = 1e-9;
        assert_eq!(
            bound_geometry_mesh_is_current(&snapshot, &moved),
            Some(false)
        );
        assert_eq!(snapshot.fem_mesh.as_ref().unwrap().nodes.len(), 4);
        snapshot.fem_mesh.as_mut().unwrap().nodes[1][0] = 2e-9;
        assert_eq!(
            bound_geometry_mesh_is_current(&snapshot, &edited),
            Some(false)
        );
    }

    #[test]
    fn reuse_reference_fences_scene_inputs_and_cas_digest() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "objects":[{
                "id":"film", "name":"Film",
                "geometry":{"geometry_kind":"Box", "geometry_params":{"size":[1.0,1.0,1.0]}},
                "material_ref":""
            }]
        }))
        .unwrap();
        scene.study.requested_backend = "fem".into();
        let input_sha = mesh_input_sha256(&scene, &geometry_only_mesh_payload(&scene).unwrap());
        let context = CurrentLiveRequestContext {
            session_id: "geometry-reuse".into(),
            run_id: None,
            session_epoch: 2,
            request_scope_epoch: "api:2".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(dir.path().join("store")).unwrap();
        let mut mesh = MeshIR::default();
        mesh.mesh_name = "study_domain".into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        let asset = FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            build_report: None,
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "film".into(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
        };
        let reference =
            persist_geometry_reuse_asset(store.root(), &context, scene.revision, input_sha, &asset)
                .unwrap();

        let mut moved = scene.clone();
        moved.objects[0].transform.translation[0] = 1.0;
        assert!(load_geometry_reuse_asset(&store, &moved, &reference)
            .unwrap()
            .is_none());
        let request = serde_json::from_value(json!({"session_id":"geometry-reuse"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        snapshot.mesh_workspace = Some(json!({(GEOMETRY_REUSE_KEY): reference}).into());
        assert!(geometry_reuse_reference(&snapshot, &context).is_some());
        let mut wrong_epoch = context;
        wrong_epoch.session_epoch += 1;
        assert!(geometry_reuse_reference(&snapshot, &wrong_epoch).is_none());

        let missing = GeometryReuseReference {
            asset_sha256: "0".repeat(64),
            ..reference
        };
        assert!(load_geometry_reuse_asset(&store, &scene, &missing).is_err());
    }

    #[test]
    fn body_hmax_requires_a_shared_or_complete_object_target() {
        let unset = Map::new();
        let objects = vec![
            json!({"hmax": "2e-8"}),
            json!({"maximum_element_size": 3e-8}),
        ];

        assert_eq!(body_hmax(&unset, &objects, 2), Some(3e-8));
        assert_eq!(body_hmax(&unset, &objects[..1], 2), None);
        let mut shared = Map::new();
        shared.insert("hmax".to_string(), json!(1e-8));
        assert_eq!(body_hmax(&shared, &[], 2), Some(1e-8));
    }

    #[test]
    fn automatic_mesh_payload_tracks_physics_inputs_and_ignores_presentation_or_stage_edits() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "revision": 3,
            "universe": {
                "mode": "manual",
                "size": [3e-7, 3e-7, 7.4e-7],
                "center": [0.0, 0.0, 0.0],
                "padding": [2.5e-8, 2.5e-8, 8e-8]
            },
            "objects": [{
                "id": "new-sphere-mxos2ioz",
                "name": "New sphere",
                "role": "magnet",
                "geometry": {"geometry_kind": "Sphere", "geometry_params": {"radius": 5e-8}},
                "material_ref": "mat:permalloy",
                "magnetization_ref": "mag:uniform",
                "tags": ["mesh:dirty"]
            }],
            "materials": [{
                "id": "mat:permalloy",
                "name": "Permalloy",
                "properties": {"Ms": 800000.0, "Aex": 1.3e-11, "alpha": 0.01}
            }],
            "magnetization_assets": [{
                "id": "mag:uniform",
                "name": "Uniform",
                "kind": "preset_texture",
                "preset_version": 2,
                "preset_kind": "uniform",
                "preset_params": {"direction": [1.0, 0.0, 0.0]}
            }],
            "study": {
                "requested_backend": "fem",
                "automatic_mesh": {
                    "airbox": {},
                    "body_object_ids": ["new-sphere-mxos2ioz"]
                },
                "universe_mesh": {
                    "mode": "manual",
                    "size": [3e-7, 3e-7, 7.4e-7],
                    "center": [0.0, 0.0, 0.0],
                    "padding": [2.5e-8, 2.5e-8, 8e-8]
                }
            }
        }))
        .unwrap();

        let payload = geometry_only_mesh_payload(&scene).unwrap();
        assert!(payload["hmax"].is_null());
        let automatic_scene = payload.get("automatic_scene").expect("automatic_scene");
        let auto_study = automatic_scene["study"].as_object().expect("study object");
        assert!(!auto_study.contains_key("shared_domain_mesh_source"));
        assert!(!auto_study.contains_key("fem_domain_mesh"));
        let auto_obj = automatic_scene["objects"][0]
            .as_object()
            .expect("scene object");
        assert!(!auto_obj.contains_key("tags"));
        assert!(!auto_obj.contains_key("object_mesh"));
        let input_sha = mesh_input_sha256(&scene, &payload);

        let request = serde_json::from_value(json!({"session_id": "auto-mesh-binding"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        let fem_payload =
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh, &[], &[], None);
        snapshot.mesh_workspace = Some(
            json!({
                "geometry_input_binding": geometry_input_binding(&fem_payload, &input_sha),
                "mesh_summary": {"source_kind": "geometry_only_shared_domain"},
                "last_build_summary": {"source_scene_revision": 3}
            })
            .into(),
        );
        snapshot.fem_mesh = Some(fem_payload.into());

        // Clearing mesh:dirty tags, toggling visibility, or editing solver dt must keep the built mesh current.
        scene.revision = 4;
        scene.objects[0].tags.clear();
        scene.objects[0].visible = false;
        scene.study.solver.fixed_timestep = "5e-14".into();
        snapshot.scene_document = Some(scene.clone());
        assert_eq!(bound_geometry_mesh_is_current(&snapshot, &scene), Some(true));

        // Changing Ms invalidates field-guided automatic mesh currentness.
        let mut changed_material = scene.clone();
        changed_material.revision = 5;
        changed_material.materials[0].properties.ms = Some(500000.0);
        assert_eq!(
            bound_geometry_mesh_is_current(&snapshot, &changed_material),
            Some(false)
        );

        // Explicit non-FEM backend requests must fail closed rather than silently coercing to FEM.
        let mut fdm_scene = scene.clone();
        fdm_scene.study.requested_backend = "fdm".into();
        let err = geometry_only_mesh_payload(&fdm_scene)
            .expect_err("explicit non-FEM backend must be rejected for automatic FEM mesh");
        assert_eq!(err.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn post_mesh_build_capabilities_retains_fem_authoring_lane_and_clears_stale_fdm() {
        let mut fem_scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "py", "name": "Py_Film", "role": "magnet",
                "geometry": {"geometry_kind": "Box", "geometry_params": {"size": [1e-6, 5e-7, 1e-8]}},
                "material_ref": ""
            }]
        }))
        .unwrap();
        fem_scene.study.requested_backend = "fem".into();
        fem_scene.study.requested_device = "cpu".into();
        fem_scene.study.requested_precision = "double".into();

        let request = serde_json::from_value(json!({"session_id": "fem-post-mesh"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        snapshot.session.requested_backend = "fem".into();
        snapshot.session.requested_device = "cpu".into();
        snapshot.session.requested_precision = "double".into();
        snapshot.session.requested_mode = "strict".into();
        snapshot.session.resolved_backend = Some("fem".into());
        snapshot.session.resolved_device = Some("cpu".into());
        snapshot.session.resolved_precision = Some("double".into());
        snapshot.session.resolved_mode = Some("strict".into());
        snapshot.capabilities =
            fullmag_runner::scratch_authoring_capabilities("fem", "cpu", "double");
        snapshot.scene_document = Some(fem_scene.clone());

        let mut metadata = Map::new();
        metadata.insert(
            "capabilities".into(),
            post_mesh_build_capabilities_value(&snapshot, &fem_scene),
        );
        crate::session::apply_current_live_metadata(&mut snapshot, Value::Object(metadata));

        let restored = snapshot
            .capabilities
            .as_ref()
            .expect("FEM authoring capabilities must survive shared-domain mesh publication");
        assert_eq!(restored.engine_id, fullmag_runner::RuntimeEngineId::FemCpuNative);

        let active_lane = crate::router_v2::handlers::sessions::status::active_lane_capability_snapshot(
            &snapshot, true,
        );
        assert_eq!(active_lane.source.kind, "planner");
        for op_id in [
            "shared_mesh_build",
            "study.relaxation",
            "study.time_integration",
            "study.fft",
        ] {
            assert_eq!(
                active_lane.operations[op_id].state,
                crate::schemas::status::ActiveLaneCapabilityState::Supported,
                "{op_id} must remain supported after shared-domain FEM mesh build"
            );
        }

        // Switching from a preceding FDM resolved lane must still clear stale FDM capabilities.
        let mut fdm_snapshot = snapshot.clone();
        fdm_snapshot.session.resolved_backend = Some("fdm".into());
        fdm_snapshot.capabilities =
            fullmag_runner::scratch_authoring_capabilities("fdm", "cpu", "double");
        assert_eq!(
            post_mesh_build_capabilities_value(&fdm_snapshot, &fem_scene),
            Value::Null
        );
    }

    #[test]
    fn geometry_mesh_publication_preserves_conformal_region_owner_and_marker() {
        let output = || {
            let mut mesh = MeshIR::default();
            mesh.mesh_name = MESH_NAME.into();
            mesh.nodes = vec![
                [0.0, 0.0, 0.0],
                [1e-8, 0.0, 0.0],
                [0.0, 1e-8, 0.0],
                [0.0, 0.0, 1e-8],
                [0.0, 0.0, -1e-8],
            ];
            mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
            mesh.element_markers = vec![1, 2];
            GeometryMeshBuildOutput {
                schema: GEOMETRY_MESH_BUILD_SCHEMA.into(),
                mesh,
                region_markers: vec![FemDomainRegionMarkerIR {
                    geometry_name: "body".into(), marker: 1,
                }],
                object_region_markers: vec![FemDomainRegionMarkerIR {
                    geometry_name: "stable-core".into(), marker: 2,
                }],
                quality: None,
                quality_data_artifact: None,
                typed_quality_summary: None,
                mesh_statistics: None,
                mesh_provenance: None,
            }
        };
        let publish = |owners: &BTreeMap<String, String>| {
            geometry_mesh_publication(output(), owners, "cmd", 4, "sha-input", Vec::new(), json!({}), owners)
        };
        assert!(publish(&BTreeMap::new()).is_err());
        assert!(publish(&BTreeMap::from([("stable-core".into(), "stale".into())])).is_err());
        let published = publish(&BTreeMap::from([("stable-core".into(), "body".into())])).unwrap();
        let segment = published.fem_mesh.object_segments.iter()
            .find(|segment| segment.geometry_id.as_deref() == Some("stable-core")).unwrap();
        assert_eq!(segment.object_id, "body");
        assert_eq!(segment.element_count, 1);
        assert_eq!(published.fem_mesh.element_markers[segment.element_start as usize], 2);
        assert_eq!(published.mesh_asset.object_region_markers[0].marker, 2);
    }

    #[test]
    fn geometry_mesh_publication_rebinds_worst_elements_after_air_moves_last() {
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0., 0., 0.], [1e-8, 0., 0.], [0., 1e-8, 0.],
            [0., 0., 1e-8], [0., 0., -1e-8],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [0, 2, 1, 4]]);
        mesh.cells.global_ordinals = vec![47, 21];
        mesh.element_markers = vec![0, 1];
        let output = GeometryMeshBuildOutput {
            schema: GEOMETRY_MESH_BUILD_SCHEMA.into(),
            mesh,
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "body".into(), marker: 1,
            }],
            object_region_markers: vec![],
            quality: None,
            quality_data_artifact: None,
            typed_quality_summary: None,
            mesh_statistics: Some(json!({
                "worst_elements": [{"element_index": 0, "marker": 0}],
                "geometry_diagnostics": {
                    "schema_version": "mesh_geometry_diagnostics.v1",
                    "resolved_order": 1, "attempt_count": 1, "min_det_j_m3": 1e-24,
                    "min_relative_det_j": 1.,
                },
                "global": {"element_count": 2},
                "scopes": [
                    {"marker": 0, "element_count": 1},
                    {"marker": 1, "element_count": 1},
                ],
                "worst_elements_by_metric": {
                    "gamma": [{"element_index": 0}], "sicn": [{"element_index": 1}]
                }
            })),
            mesh_provenance: Some(json!({
                "shared_domain_build_report": {"build_mode": "manual"},
            })),
        };
        let published = geometry_mesh_publication(
            output, &BTreeMap::new(), "cmd", 4, "sha-input", Vec::new(), json!({}),
            &BTreeMap::new(),
        ).unwrap();
        let workspace = &published.mesh_workspace;
        let stats = &workspace["mesh_statistics"];
        assert_eq!(stats["generation_id"], json!(published.fem_mesh.generation_id));
        assert_eq!(stats["worst_elements"][0]["element_index"], 1);
        assert_eq!(stats["worst_elements_by_metric"]["gamma"][0]["element_index"], 1);
        assert_eq!(stats["worst_elements_by_metric"]["sicn"][0]["element_index"], 0);
        assert_eq!(workspace["mesh_history"][0]["mesh_statistics"], *stats);
        let stored = serde_json::to_value(&published.mesh_asset).unwrap();
        let restored: FemDomainMeshAssetIR = serde_json::from_value(stored).unwrap();
        let source = restored.build_report.unwrap().mesh_statistics.unwrap();
        let displayed = published.fem_mesh.build_report.as_ref().unwrap()
            .mesh_statistics.as_ref().unwrap();
        for report in [&source, displayed] {
            assert_eq!(report["geometry_diagnostics"], stats["geometry_diagnostics"]);
            assert_eq!(report["scopes"], stats["scopes"]);
            assert_eq!(report["geometry_diagnostics"]["attempt_count"], 1);
        }
        assert_eq!(source["worst_elements"][0]["element_index"], 0);
        assert_eq!(displayed["worst_elements"][0]["element_index"], 1);
        assert_eq!(published.fem_mesh.element_markers, vec![1, 0]);
        assert_eq!(published.mesh_asset.mesh.as_ref().unwrap().element_markers, vec![0, 1]);
    }

    fn completed_geometry_mesh_fixture() -> GeometryMeshPublication {
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh.element_markers = vec![1];
        let output = GeometryMeshBuildOutput {
            schema: GEOMETRY_MESH_BUILD_SCHEMA.into(),
            mesh,
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "py".into(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            quality: None,
            quality_data_artifact: None,
            mesh_statistics: None,
            mesh_provenance: Some(json!({
                "shared_domain_build_report": {"build_mode":"manual", "size_fields_realized":[]}
            })),
            typed_quality_summary: None,
        };
        geometry_mesh_publication(
            output,
            &BTreeMap::new(),
            "cmd-canonical-1",
            4,
            "sha-input",
            Vec::new(),
            json!({}),
            &BTreeMap::new(),
        )
        .expect("geometry mesh publication should succeed")
    }

    #[test]
    fn gmsh_retry_reopens_extraction_and_quality_before_publication() {
        let mut phase = "geometry_realization";
        let heartbeat = "Gmsh: meshing active (generating 3D mesh; 25.0s elapsed; no detailed backend update yet)";
        for (message, expected) in [
            ("Gmsh: extracting quality metrics", "quality_analysis"),
            ("Gmsh: deterministic single-threaded meshing enabled", "quality_analysis"),
            ("Conformal OCC mesh attempt 1 failed with Delaunay; retrying with HXT", "gmsh_meshing"),
            ("Gmsh: extracting mesh data", "mesh_extraction"),
            ("Conformal OCC mesh attempt 2 started with HXT", "gmsh_meshing"),
            ("Gmsh: extracting mesh data", "mesh_extraction"),
            ("Gmsh: extracting quality metrics", "quality_analysis"),
            // A full progress channel may drop the attempt boundary.
            (heartbeat, "gmsh_meshing"),
            ("Gmsh: extracting mesh data", "mesh_extraction"),
            ("Gmsh: extracting quality metrics", "quality_analysis"),
            ("Publishing shared-domain mesh resource.", "resource_publish"),
            (heartbeat, "resource_publish"),
        ] {
            phase = next_geometry_mesh_phase(phase, "Gmsh", message);
            assert_eq!(phase, expected, "{message}");
            if phase == "gmsh_meshing" {
                let stages = canonical_mesh_pipeline_running(phase, Some(message), None);
                assert_eq!(stages[5]["status"], "running");
                assert_eq!(stages[5]["detail"], message);
                assert_eq!(stages[6]["status"], "pending");
                assert_eq!(stages[7]["status"], "pending");
            }
        }
    }

    #[test]
    fn geometry_mesh_publication_emits_ten_canonical_completed_phases() {
        let publication = completed_geometry_mesh_fixture();
        assert_eq!(publication.mesh_workspace["last_build_summary"]["size_field_count"], 0);
        let stages = publication.mesh_workspace["mesh_pipeline_status"]
            .as_array()
            .expect("mesh_pipeline_status must be an array");
        let expected_ids = [
            "queued",
            "scene_snapshot",
            "geometry_realization",
            "policy_resolution",
            "size_field_planning",
            "gmsh_meshing",
            "mesh_extraction",
            "quality_analysis",
            "resource_publish",
            "viewport_delivery",
        ];
        let actual_ids: Vec<&str> = stages
            .iter()
            .filter_map(|stage| stage.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(actual_ids, expected_ids);
        assert!(stages
            .iter()
            .all(|stage| stage.get("status").and_then(Value::as_str) == Some("completed")));
        assert!(publication.mesh_workspace["active_build"].is_null());
    }

    #[tokio::test]
    async fn geometry_mesh_publication_retries_terminal_journal_after_writer_contention() {
        use std::time::Duration;
        use tokio::time::timeout;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("store");
        let store = fullmag_session::SessionStore::open(&root).unwrap();
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state)
            .unwrap()
            .current_command_journal_store_root = Some(root.clone());
        let context = crate::capture_current_live_request_context(&state)
            .await
            .unwrap();
        let id = "mesh-terminal-busy";
        let snapshot = {
            let mut current = state.current_live_state.write().await;
            let snapshot = current.as_mut().unwrap();
            let published = completed_geometry_mesh_fixture();
            snapshot.fem_mesh = Some(published.fem_mesh.into());
            snapshot.mesh_workspace = Some(published.mesh_workspace.into());
            snapshot.clone()
        };
        crate::live_command_journal::mutate(&state, &snapshot, |ledger| {
            ledger.push_back(crate::types::TrackedCommandRecord {
                command: serde_json::from_value(json!({
                    "seq": 1, "command_id": id, "kind": "remesh",
                    "created_at_unix_ms": 1_700_000_000_000_u64,
                }))
                .unwrap(),
                request_id: None,
                status: CommandLifecycleState::Accepted,
                dispatched_at_unix_ms: None,
                completed_at_unix_ms: None,
                completion_status: None,
                error: None,
            });
            Ok(((), true))
        })
        .await
        .unwrap();
        let read = || {
            store
                .read_live_command_journal(&context.session_id)
                .unwrap()
                .unwrap()
        };
        let before = read();
        let (ready, held) = std::sync::mpsc::sync_channel(0);
        let (release, wait) = std::sync::mpsc::sync_channel(0);
        let writer = std::thread::spawn(move || {
            let holder = fullmag_session::SessionStore::open_existing(&root).unwrap();
            let _lease = holder.write_transaction().unwrap();
            ready.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(30)).unwrap();
        });
        held.recv().unwrap();
        let finish = finish_geometry_mesh_build(&state, &context, id, false, None);
        tokio::pin!(finish);
        // Keep the store busy beyond the original five-second submission budget.
        let pending = timeout(Duration::from_millis(5250), &mut finish).await;
        let accessible = state.current_live_session_transition.try_lock().is_ok()
            && state.current_command_ledger.try_lock().is_ok();
        release.send(()).unwrap();
        writer.join().unwrap();
        assert!(pending.is_err(), "completion stopped while writer held: {pending:?}");
        assert!(accessible, "a deferred write must release both session locks");
        assert_eq!(read(), before);
        assert!(timeout(Duration::from_secs(10), finish).await.unwrap().unwrap());
        let bytes = read();
        let saved: Value = serde_json::from_slice(&bytes).unwrap();
        let initial: Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(saved["revision"], initial["revision"].as_u64().unwrap() + 1);
        let records: Vec<crate::types::TrackedCommandRecord> =
            serde_json::from_value(saved["records"].clone()).unwrap();
        let record = records.iter().find(|r| r.command.command_id == id).unwrap();
        assert_eq!(record.status, CommandLifecycleState::Completed);
        assert_eq!(record.completion_status, Some(CommandCompletionState::Completed));
        assert!(!finish_geometry_mesh_build(&state, &context, id, true, None).await.unwrap());
        assert_eq!(bytes, read());
        let current = state.current_live_state.read().await;
        let current = current.as_ref().unwrap();
        assert_eq!(current.mesh_revision, snapshot.mesh_revision);
        assert_eq!(current.mesh_build_revision, snapshot.mesh_build_revision);
        assert_eq!(current.mesh_workspace.as_deref(), snapshot.mesh_workspace.as_deref());
    }

    #[tokio::test]
    async fn in_flight_geometry_mesh_build_publishes_active_build_streams_logs_and_cancels_via_http() {
        use axum::body::Body;
        use axum::http::{Method, Request, StatusCode};
        use tower::ServiceExt;

        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let context = crate::capture_current_live_request_context(&state)
            .await
            .expect("live request context");
        state.register_or_rekey_live_session(
            None,
            context.session_id.clone(),
            state.bound_session.clone(),
            true,
        );
        let command_id = "cmd-live-mesh-cancel-1".to_string();
        {
            let mut ledger = state.current_command_ledger.lock().await;
            let command: crate::types::SessionCommand = serde_json::from_value(json!({
                "seq": 1,
                "command_id": command_id,
                "kind": "remesh",
                "created_at_unix_ms": 1_700_000_000_000_u64,
            }))
            .expect("test remesh command should deserialize");
            ledger.push_back(crate::types::TrackedCommandRecord {
                command,
                request_id: None,
                status: CommandLifecycleState::Accepted,
                dispatched_at_unix_ms: None,
                completed_at_unix_ms: None,
                completion_status: None,
                error: None,
            });
        }

        let handle = begin_geometry_mesh_build_under_transition(&state, &context, &command_id, 5)
            .await
            .expect("initial mesh build publication should succeed");

        // Verify initial active_build, canonical phases, and queued engine_log entry.
        let app = crate::router_v2::build_v2_app(Arc::clone(&state));
        let active_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/meshing/builds/current")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(active_resp.status(), StatusCode::OK);
        let active_bytes = axum::body::to_bytes(active_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let active_json: Value = serde_json::from_slice(&active_bytes).unwrap();
        assert_eq!(active_json["active_build"]["command_id"], command_id);
        assert_eq!(active_json["active_build"]["build_id"], command_id);
        assert_eq!(active_json["active_build"]["status"], "running");
        assert_eq!(active_json["active_build"]["source_scene_revision"], 5);
        assert_eq!(active_json["active_build"]["mesh_target"], "study_domain");
        assert_eq!(active_json["mesh_pipeline_status"][0]["id"], "queued");
        assert_eq!(active_json["mesh_pipeline_status"][0]["status"], "completed");
        assert_eq!(active_json["mesh_pipeline_status"][1]["id"], "scene_snapshot");
        assert_eq!(active_json["mesh_pipeline_status"][1]["status"], "completed");
        assert_eq!(
            active_json["mesh_pipeline_status"][2]["id"],
            "geometry_realization"
        );
        assert_eq!(active_json["mesh_pipeline_status"][2]["status"], "running");
        assert_eq!(active_json["mesh_pipeline_status"][3]["status"], "pending");

        // Stream Gmsh progress events and confirm phase progression + engine_log entries.
        record_geometry_mesh_progress(
            &state,
            &context,
            &command_id,
            phase_id_for_gmsh_progress("Gmsh", "Gmsh: generating 3D tetrahedral mesh"),
            "Gmsh",
            "Gmsh: generating 3D tetrahedral mesh",
        )
        .await;
        record_geometry_mesh_progress(
            &state,
            &context,
            &command_id,
            phase_id_for_gmsh_progress("Extraction", "Gmsh: extracting mesh data"),
            "Extraction",
            "Gmsh: extracting mesh data",
        )
        .await;
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            assert!(snapshot.engine_log.iter().any(|entry| {
                entry.source.as_deref() == Some("mesh_build")
                    && entry.phase_id.as_deref() == Some("queued")
                    && entry.command_id.as_deref() == Some(command_id.as_str())
            }));
            assert!(snapshot.engine_log.iter().any(|entry| {
                entry.source.as_deref() == Some("gmsh")
                    && entry.phase_id.as_deref() == Some("gmsh_meshing")
                    && entry.message.contains("tetrahedral")
            }));
            assert!(snapshot.engine_log.iter().any(|entry| {
                entry.source.as_deref() == Some("gmsh")
                    && entry.phase_id.as_deref() == Some("mesh_extraction")
            }));
        }

        // Cancel via explicit session_id endpoint!
        let cancel_uri = format!(
            "/v2/sessions/{}/meshing/builds/current/cancel",
            context.session_id
        );
        let cancel_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&cancel_uri)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cancel_resp.status(), StatusCode::OK);
        let cancel_bytes = axum::body::to_bytes(cancel_resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let cancel_json: Value = serde_json::from_slice(&cancel_bytes).unwrap();
        assert_eq!(cancel_json["cancelled"], true);
        assert_eq!(cancel_json["command_id"], command_id);
        assert_eq!(cancel_json["status"], "cancelled");
        assert!(
            handle.cancel.is_cancelled(),
            "cancel endpoint must trigger the cancel flag"
        );

        // Verify post-cancel workspace, command ledger, and second cancel returning 409.
        {
            let guard = state.current_live_state.read().await;
            let snapshot = guard.as_ref().unwrap();
            let ws = snapshot.mesh_workspace.as_deref().unwrap();
            assert!(ws["active_build"].is_null());
            assert_eq!(ws["status"], "cancelled");
            let stages = ws["mesh_pipeline_status"].as_array().unwrap();
            assert_eq!(stages[6]["id"], "mesh_extraction");
            assert_eq!(stages[6]["status"], "cancelled");
            assert!(snapshot.engine_log.iter().any(|entry| {
                entry.source.as_deref() == Some("mesh_build")
                    && entry.level == "warn"
                    && entry.message.contains("cancelled")
            }));
        }
        {
            let ledger = state.current_command_ledger.lock().await;
            let rec = ledger
                .iter()
                .find(|r| r.command.command_id == command_id)
                .unwrap();
            assert_eq!(rec.status, CommandLifecycleState::Completed);
            assert_eq!(rec.completion_status, Some(CommandCompletionState::Cancelled));
        }

        let second_cancel = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(&cancel_uri)
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second_cancel.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn geometry_mesh_publication_survives_failed_rebuild_and_marks_failed_phase() {
        let state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let context = crate::capture_current_live_request_context(&state)
            .await
            .expect("live request context");
        state.register_or_rekey_live_session(
            None,
            context.session_id.clone(),
            state.bound_session.clone(),
            true,
        );
        let command_id = "cmd-live-mesh-fail-1".to_string();
        {
            let mut ledger = state.current_command_ledger.lock().await;
            let command: crate::types::SessionCommand = serde_json::from_value(json!({
                "seq": 1,
                "command_id": command_id,
                "kind": "remesh",
                "created_at_unix_ms": 1_700_000_000_000_u64,
            }))
            .expect("test remesh command should deserialize");
            ledger.push_back(crate::types::TrackedCommandRecord {
                command,
                request_id: None,
                status: CommandLifecycleState::Accepted,
                dispatched_at_unix_ms: None,
                completed_at_unix_ms: None,
                completion_status: None,
                error: None,
            });
        }
        let completed = completed_geometry_mesh_fixture();
        let previous_mesh: crate::shared_mesh::SharedFemMesh = completed.fem_mesh.into();
        let previous_workspace = completed.mesh_workspace;
        let previous_revision = {
            let mut guard = state.current_live_state.write().await;
            let snapshot = guard.as_mut().unwrap();
            snapshot.fem_mesh = Some(previous_mesh.clone());
            snapshot.mesh_workspace = Some(previous_workspace.clone().into());
            snapshot.mesh_revision
        };
        let _handle = begin_geometry_mesh_build_under_transition(&state, &context, &command_id, 6)
            .await
            .unwrap();
        record_geometry_mesh_progress(
            &state,
            &context,
            &command_id,
            "gmsh_meshing",
            "Gmsh",
            "Gmsh: generating 3D tetrahedral mesh",
        )
        .await;

        let _transition = state.current_live_session_transition.lock().await;
        let transitioned = finalize_geometry_mesh_build_terminal_under_transition(
            &state,
            &context,
            &command_id,
            false,
            Some("Gmsh surface triangulation failed".to_string()),
        )
        .await
        .unwrap();
        assert!(transitioned);

        let guard = state.current_live_state.read().await;
        let snapshot = guard.as_ref().unwrap();
        let ws = snapshot.mesh_workspace.as_deref().unwrap();
        assert_eq!(snapshot.mesh_revision, previous_revision);
        let retained = snapshot.fem_mesh.as_ref().unwrap();
        assert_eq!(retained.generation_id, previous_mesh.generation_id);
        assert!(std::ptr::eq(&**retained, &*previous_mesh));
        for key in ["last_build_summary", "mesh_history", "geometry_input_binding", "mesh_summary"] {
            assert_eq!(ws[key], previous_workspace[key], "failed build replaced {key}");
        }
        assert!(ws["active_build"].is_null());
        assert_eq!(ws["status"], "failed");
        assert_eq!(ws["last_build_error"], "Gmsh surface triangulation failed");
        let stages = ws["mesh_pipeline_status"].as_array().unwrap();
        assert_eq!(stages[5]["id"], "gmsh_meshing");
        assert_eq!(stages[5]["status"], "failed");
        assert_eq!(stages[6]["status"], "pending");
        assert!(state
            .active_geometry_mesh_builds
            .lock()
            .unwrap()
            .is_empty());
        let ledger = state.current_command_ledger.lock().await;
        let rec = ledger
            .iter()
            .find(|r| r.command.command_id == command_id)
            .unwrap();
        assert_eq!(rec.status, CommandLifecycleState::Failed);
        assert_eq!(rec.completion_status, Some(CommandCompletionState::Failed));
    }

    #[test]
    fn geometry_only_mesh_payload_serializes_object_regions_and_effective_order() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "obj-slab",
                "name": "PermalloySlab",
                "role": "magnet",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": { "size": [100e-9, 80e-9, 10e-9] }
                },
                "material_ref": "",
                "regions": [{
                    "region_id": "reg-core",
                    "owner_object": "obj-slab",
                    "name": "RefinedCore",
                    "shape": {
                        "kind": "box",
                        "size": [40e-9, 40e-9, 10e-9],
                        "center": [0.0, 0.0, 0.0]
                    },
                    "frame": "object",
                    "enabled": true,
                    "priority": 10,
                    "realization_policy": "conformal",
                    "mesh_policy": {
                        "maximum_element_size": 4e-9,
                        "order": 2
                    }
                }]
            }]
        }))
        .unwrap();
        scene.study.requested_backend = "fem".into();
        scene.study.shared_domain_mesh.hmax = "12e-9".into();
        scene.study.shared_domain_mesh.order = Some(2);

        let payload = geometry_only_mesh_payload(&scene).expect("payload should build");
        assert_eq!(payload["order"], json!(2));
        scene.study.fem_magnetization_order = Some(2);
        assert!(geometry_only_mesh_payload(&scene).is_err(),
            "P2 magnetization requires linear connectivity");
        let regions = payload["object_regions"]
            .as_array()
            .expect("object_regions must be serialized as array");
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0]["region_id"], "reg-core");
        assert_eq!(regions[0]["owner_object"], "obj-slab");
        assert_eq!(regions[0]["owner_geometry_name"], "obj-slab");
        assert_eq!(
            payload["mesh_options"]["object_name_aliases"]["PermalloySlab"],
            json!("obj-slab")
        );
    }

    #[test]
    fn geometry_mesh_publication_packs_conformal_object_region_markers() {
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
            [1e-8, 1e-8, 1e-8],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]);
        mesh.element_markers = vec![1, 2];
        let output = GeometryMeshBuildOutput {
            schema: GEOMETRY_MESH_BUILD_SCHEMA.into(),
            mesh,
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "obj-slab".into(),
                marker: 1,
            }],
            object_region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "reg-core".into(),
                marker: 2,
            }],
            quality: None,
            quality_data_artifact: None,
            mesh_statistics: Some(json!({
                "global": {
                    "skewness": {"min": 0.45, "mean": 0.72},
                    "aspect_ratio": {"max": 2.1, "mean": 1.4}
                }
            })),
            mesh_provenance: Some(json!({
                "order": 1,
                "size_fields_realized": [{"kind": "Box", "status": "applied", "target": "obj-slab"}]
            })),
            typed_quality_summary: None,
        };
        let mut region_owners = BTreeMap::new();
        region_owners.insert("reg-core".to_string(), "obj-slab".to_string());

        let publication = geometry_mesh_publication(
            output,
            &region_owners,
            "cmd-conformal-1",
            9,
            "sha-conformal",
            Vec::new(),
            json!({}),
            &region_owners,
        )
        .expect("conformal object_region_markers must pack cleanly");

        assert_eq!(publication.fem_mesh.object_segments.len(), 2);
        assert!(publication
            .fem_mesh
            .object_segments
            .iter()
            .any(|seg| seg.object_id == "obj-slab" && seg.geometry_id.as_deref() == Some("reg-core")));
        assert_eq!(publication.mesh_asset.object_region_markers.len(), 1);
        assert_eq!(
            publication.mesh_workspace["size_fields_realized"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
    }

    #[test]
    fn geometry_only_mesh_payload_passes_automatic_mesh_scene_without_manual_hmax() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "objects": [{
                "id": "box-1",
                "name": "AutoBox",
                "role": "magnet",
                "geometry": {
                    "geometry_kind": "Box",
                    "geometry_params": { "size": [60e-9, 40e-9, 10e-9] }
                },
                "material_ref": ""
            }]
        }))
        .unwrap();
        scene.study.requested_backend = "fem".into();
        scene.study.shared_domain_mesh.hmax = String::new();
        scene.study.automatic_mesh = Some(serde_json::from_value(json!({
            "airbox": { "field_atol": 1000.0, "field_rtol": 0.02 },
            "body_object_ids": ["box-1"]
        })).unwrap());

        let base_payload = geometry_only_mesh_payload(&scene).expect("base payload should succeed");
        assert!(base_payload["hmax"].is_null());
        assert!(base_payload["automatic_mesh"].is_object());
        assert!(base_payload.get("scene_document").is_none());

        let exec_payload = geometry_only_mesh_execution_payload(&scene, Some(Path::new("/tmp/assets")))
            .expect("execution payload should succeed");
        assert!(exec_payload["scene_document"].is_object());
        assert_eq!(exec_payload["asset_source_root"], json!("/tmp/assets"));
    }

    #[test]
    fn mesh_rebuild_retires_artifact_backed_magnetization_overlay_for_previous_mesh() {
        let request = serde_json::from_value(json!({"session_id": "b5-5-retire"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);

        let mut mesh_v1 = MeshIR::default();
        mesh_v1.mesh_name = MESH_NAME.into();
        mesh_v1.nodes = vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
        ];
        mesh_v1.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]);
        mesh_v1.element_markers = vec![1];
        let payload_v1 =
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh_v1, &[], &[], None);
        snapshot.fem_mesh = Some(payload_v1.into());
        snapshot.mesh_revision = 1;

        // Simulate artifact-backed active-run magnetization field left over from a completed FEM solve.
        snapshot.latest_fields.insert(
            "m".to_string(),
            json!({
                "quantity": "m",
                "values": [[1.0, 0.0, 0.0]],
                "artifact_field_locator": {
                    "schema_version": "artifact_field_locator.v1"
                }
            }),
        );
        let frame = crate::session::accepted_observation_frame_ref(&snapshot, 10, Some(1e-9));
        let mut bundle = crate::schemas::common::FieldPublicationBundle::for_response(
            frame,
            1,
            1,
            1,
            1,
            "sha256:old-mesh",
            "m",
            "x",
            "domain",
            Option::<&str>::None,
            "carrier:old-m",
            "sha256:old-m",
        );
        bundle.field.artifact_field_locator = Some(
            serde_json::from_value(json!({
                "owner": {
                    "session_id": "b5-5-retire",
                    "session_epoch": "1",
                    "request_scope_epoch": "scope-b5-5",
                    "run_id": "run-1",
                    "runtime_stage_id": "relax",
                    "authored_stage_id": "relax",
                    "module_id": "fem",
                    "object_id": "box-1",
                    "output_id": "m",
                    "source_digest": "sha256:src",
                    "content_digest": "sha256:cnt",
                    "observation_mesh_revision": 1,
                    "observation_topology_revision": 1,
                    "historical_inspection": false,
                    "native_mesh_identity": "sha256:mesh1",
                    "native_topology_identity": "sha256:topo1"
                },
                "carrier_scope_kind": "domain",
                "carrier_id": "carrier:old-m",
                "carrier_digest": "sha256:cnt",
                "carrier_revision": "1",
                "indexing": "point_samples",
                "sample_count": 4,
                "coordinate_frame": "world",
                "coordinate_unit": "m",
                "topology_binary_schema": "FMMT.v2"
            }))
            .unwrap(),
        );
        snapshot
            .field_publication_bundles
            .insert("m".to_string(), bundle);
        let old_catalog_rev = snapshot.field_catalog_revision;

        // Publish a rebuilt mesh with different topology.
        let mut mesh_v2 = mesh_v1.clone();
        mesh_v2.nodes.push([1e-8, 1e-8, 1e-8]);
        mesh_v2.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [1, 2, 3, 4]]);
        mesh_v2.element_markers = vec![1, 1];
        let payload_v2 =
            fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(&mesh_v2, &[], &[], None);

        crate::session::apply_current_live_snapshot(
            &mut snapshot,
            CurrentLiveSnapshotRequest {
                session_id: "b5-5-retire".to_string(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: Some(json!({"status": "completed"})),
                stage_execution: None,
                simulation_preparation: None,
                run: None,
                live_state: None,
                frozen_spins_runtime_status: None,
                coupled_checkpoint: None,
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: true,
                engine_log: None,
                solver_profile: None,
                fem_mesh: Some(payload_v2),
            },
        )
        .expect("rebuilt mesh publication must succeed");

        assert!(
            snapshot.latest_fields.get("m").is_none(),
            "stale artifact-backed magnetization overlay must be retired on mesh rebuild"
        );
        assert!(
            snapshot.field_publication_bundles.get("m").is_none(),
            "stale artifact-backed field publication bundle must be retired on mesh rebuild"
        );
        assert!(
            snapshot.field_catalog_revision > old_catalog_rev,
            "field_catalog_revision must bump when stale fields are retired"
        );
    }

    #[test]
    fn mo11b_automatic_mesh_study_reuses_published_cas_asset_after_adding_relax_stage() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "revision": 25,
            "study": {
                "requested_backend": "fem",
                "requested_device": "cpu",
                "demag_enabled": true,
                "exchange_enabled": true,
                "shared_domain_mesh": {
                    "hmax": "",
                    "maximum_element_size": null,
                    "order": 1
                },
                "mesh_defaults": {
                    "hmax": "",
                    "maximum_element_size": null,
                    "order": 1
                },
                "universe_mesh": {
                    "mode": "auto"
                },
                "automatic_mesh": {
                    "airbox": {
                        "field_atol": 3000.0,
                        "field_rtol": 0.08,
                        "max_dofs": 25000
                    },
                    "body_object_ids": []
                },
                "stages": []
            },
            "universe": {
                "mode": "auto"
            },
            "materials": [{
                "id": "mat-1",
                "name": "Permalloy",
                "properties": { "Ms": 800e3, "Aex": 13e-12, "alpha": 0.5 }
            }],
            "magnetization_assets": [{
                "id": "mag-1",
                "name": "UniformX",
                "kind": "uniform",
                "direction": [1.0, 0.0, 0.0]
            }],
            "objects": [
                {
                    "id": "bot-box",
                    "name": "bottom_box",
                    "role": "magnet",
                    "enabled": true,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [60e-9, 40e-9, 16e-9] }
                    },
                    "transform": { "translation": [0.0, 0.0, -14e-9] },
                    "regions": [{
                        "region_id": "core_graded",
                        "name": "core_graded",
                        "owner_object": "bot-box",
                        "enabled": true,
                        "priority": 0,
                        "frame": "object",
                        "shape": {
                            "kind": "box",
                            "center": [0.0, 0.0, 0.0],
                            "size": [30e-9, 20e-9, 12e-9]
                        },
                        "realization_policy": "inherit",
                        "mesh_policy": null
                    }]
                },
                {
                    "id": "top-box",
                    "name": "top_box",
                    "role": "magnet",
                    "enabled": true,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [60e-9, 40e-9, 16e-9] }
                    },
                    "transform": { "translation": [0.0, 0.0, 14e-9] }
                }
            ]
        }))
        .unwrap();

        let input_sha = mesh_input_sha256(&scene, &geometry_only_mesh_payload(&scene).unwrap());
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, -14e-9],
            [1e-8, 0.0, -14e-9],
            [0.0, 1e-8, -14e-9],
            [0.0, 0.0, -6e-9],
            [0.0, 0.0, 14e-9],
            [1e-8, 0.0, 14e-9],
            [0.0, 1e-8, 14e-9],
            [0.0, 0.0, 22e-9],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
        mesh.element_markers = vec![1, 2];
        let build_report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
            "build_mode": "conformal_occ",
            "degraded": false,
            "fallbacks_triggered": [],
            "operation_statuses": [{
                "kind": "automatic_mesh",
                "scope": "global",
                "requested": true,
                "status": "applied",
                "details": {
                    "selected_attempt": 1,
                    "effective_settings": { "algorithm_3d": 1, "optimize": "Netgen" }
                }
            }]
        }))
        .unwrap();
        let asset = FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh.clone()),
            region_markers: vec![
                FemDomainRegionMarkerIR {
                    geometry_name: "bot-box".into(),
                    marker: 1,
                },
                FemDomainRegionMarkerIR {
                    geometry_name: "top-box".into(),
                    marker: 2,
                },
            ],
            object_region_markers: vec![],
            build_report: Some(build_report.clone()),
        };

        let request = serde_json::from_value(json!({"session_id": "mo11b-auto-reuse"})).unwrap();
        let mut snapshot = crate::session::default_current_live_state(&request);
        let fem_payload = fullmag_runner::FemMeshPayload::from_geometry_only_domain_mesh(
            &mesh,
            &[],
            &[],
            Some(build_report),
        );
        snapshot.mesh_workspace = Some(
            json!({
                "geometry_input_binding": geometry_input_binding(&fem_payload, &input_sha),
                "mesh_summary": { "source_kind": "geometry_only_shared_domain" },
                "last_build_summary": { "source_scene_revision": 25 }
            })
            .into(),
        );
        snapshot.fem_mesh = Some(fem_payload.into());

        // Add Study -> Stages -> Relax 1 and bump scene.revision from 25 -> 28.
        scene.revision = 28;
        scene.study.stages = vec![serde_json::from_value(json!({
            "kind": "relax",
            "entrypoint_kind": "relax",
            "algorithm": "projected_gradient_bb",
            "max_steps": 2000
        }))
        .unwrap()];
        snapshot.scene_document = Some(scene.clone());

        assert!(
            crate::router_v2::handlers::meshing::mesh::shared_domain_mesh_is_current(
                &snapshot, &scene
            ),
            "adding a Relax stage must keep the built automatic mesh current"
        );

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("repo root");
        let tmp_ws = tempfile::tempdir().expect("temp workspace");
        let requested_execution = fullmag_application::RequestedExecution {
            backend: "fem".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:mo11b".into(),
                version: "v1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:default".into(),
                version: "v1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:default".into(),
                version: "v1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: "exec:auto".into(),
                version: "v1".into(),
            },
        };
        let study = fullmag_authoring::scene_document_to_study_plan(
            &scene,
            "mo11b-study",
            scene.revision,
            &defaults,
        )
        .expect("study plan from scene");
        let provenance = json!({
            "source": "geometry_only_shared_domain",
            "input_sha256": input_sha
        });

        let mut reused = crate::script::try_reuse_live_geometry_for_study(
            repo_root,
            tmp_ws.path(),
            None,
            &scene,
            &requested_execution,
            &study,
            &asset,
            &provenance,
        )
        .expect("try_reuse_live_geometry_for_study should not error")
        .expect("automatic_mesh study must reuse the already-built CAS FemDomainMeshAssetIR");

        assert_eq!(reused.len(), 1);
        let bound_problem = &reused[0].problem;
        assert!(
            bound_problem
                .geometry_assets
                .as_ref()
                .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
                .is_some(),
            "reused input must have fem_domain_mesh_asset bound"
        );
        assert_eq!(
            bound_problem
                .problem_meta
                .runtime_metadata
                .get("live_geometry_mesh_reuse"),
            Some(&provenance)
        );
        assert_eq!(
            bound_problem
                .problem_meta
                .runtime_metadata
                .get("automatic_mesh_result")
                .and_then(|val| val.get("effective_settings"))
                .and_then(|val| val.get("algorithm_3d")),
            Some(&json!(1)),
            "reused automatic_mesh input must propagate automatic_mesh_result metadata"
        );

        // Negative guard: per-stage magnetization override must decline reuse.
        let mut overridden_scene = scene.clone();
        overridden_scene.study.stages[0].extra.insert(
            "stage_magnetization_assignments".into(),
            json!({"bot-box": "mag-override"}),
        );
        reused[0].problem.geometry_assets = None;
        let declined = bind_reused_geometry_to_inputs(
            repo_root,
            &overridden_scene,
            &asset,
            &provenance,
            &mut reused,
        )
        .expect("overridden guard should return Ok(false)");
        assert!(
            !declined,
            "per-stage magnetization override must decline automatic-mesh reuse"
        );
    }

    #[test]
    fn mo11b_automatic_mesh_reuse_accepts_canonical_object_ids_and_legacy_lowered_geom_markers() {
        let scene: SceneDocument = serde_json::from_value(json!({
            "version": "scene.v2",
            "revision": 28,
            "study": {
                "requested_backend": "fem",
                "requested_device": "cpu",
                "demag_enabled": true,
                "exchange_enabled": true,
                "shared_domain_mesh": {
                    "hmax": "",
                    "maximum_element_size": null,
                    "order": 1
                },
                "mesh_defaults": {
                    "hmax": "",
                    "maximum_element_size": null,
                    "order": 1
                },
                "universe_mesh": {
                    "mode": "auto"
                },
                "automatic_mesh": {
                    "airbox": {
                        "field_atol": 3000.0,
                        "field_rtol": 0.08,
                        "max_dofs": 25000
                    },
                    "body_object_ids": []
                },
                "stages": [{
                    "kind": "relax",
                    "entrypoint_kind": "relax",
                    "algorithm": "projected_gradient_bb",
                    "max_steps": 2000
                }]
            },
            "universe": {
                "mode": "auto"
            },
            "materials": [{
                "id": "mat-1",
                "name": "Permalloy",
                "properties": { "Ms": 800e3, "Aex": 13e-12, "alpha": 0.5 }
            }],
            "magnetization_assets": [{
                "id": "mag-1",
                "name": "UniformX",
                "kind": "uniform",
                "direction": [1.0, 0.0, 0.0]
            }],
            "objects": [
                {
                    "id": "thin-film-pad-mxmebic5",
                    "name": "thin_film_pad",
                    "role": "magnet",
                    "enabled": true,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [60e-9, 40e-9, 16e-9] }
                    },
                    "transform": { "translation": [0.0, 0.0, -14e-9] }
                },
                {
                    "id": "bulk-pillar-mxmedncv",
                    "name": "bulk_pillar",
                    "role": "magnet",
                    "enabled": true,
                    "material_ref": "mat-1",
                    "magnetization_ref": "mag-1",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": { "size": [40e-9, 40e-9, 16e-9] }
                    },
                    "transform": { "translation": [0.0, 0.0, 14e-9] }
                }
            ]
        }))
        .unwrap();

        let input_sha = mesh_input_sha256(&scene, &geometry_only_mesh_payload(&scene).unwrap());
        let mut mesh = MeshIR::default();
        mesh.mesh_name = MESH_NAME.into();
        mesh.nodes = vec![
            [0.0, 0.0, -14e-9],
            [1e-8, 0.0, -14e-9],
            [0.0, 1e-8, -14e-9],
            [0.0, 0.0, -6e-9],
            [0.0, 0.0, 14e-9],
            [1e-8, 0.0, 14e-9],
            [0.0, 1e-8, 14e-9],
            [0.0, 0.0, 22e-9],
        ];
        mesh.cells = fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]);
        mesh.element_markers = vec![1, 2];
        let build_report: fullmag_ir::FemSharedDomainBuildReportIR = serde_json::from_value(json!({
            "build_mode": "conformal_occ",
            "degraded": false,
            "fallbacks_triggered": [],
            "operation_statuses": [{
                "kind": "automatic_mesh",
                "scope": "global",
                "requested": true,
                "status": "applied",
                "details": {
                    "selected_attempt": 1,
                    "effective_settings": { "algorithm_3d": 1, "optimize": "Netgen" }
                }
            }]
        }))
        .unwrap();

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("repo root");
        let tmp_ws = tempfile::tempdir().expect("temp workspace");
        let requested_execution = fullmag_application::RequestedExecution {
            backend: "fem".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        let defaults = fullmag_authoring::StudyPlanMigrationDefaults {
            model: fullmag_authoring::StudyModelReference {
                model_id: "model:mo11b-9d".into(),
                version: "v1".into(),
            },
            solver_config: fullmag_authoring::StudySolverConfigReference {
                preset_id: "solver:default".into(),
                version: "v1".into(),
            },
            discretization: fullmag_authoring::StudyDiscretizationReference {
                recipe_id: "mesh:default".into(),
                version: "v1".into(),
            },
            execution_profile: fullmag_authoring::StudyExecutionProfileReference {
                profile_id: "exec:auto".into(),
                version: "v1".into(),
            },
        };
        let study = fullmag_authoring::scene_document_to_study_plan(
            &scene,
            "mo11b-9d-study",
            scene.revision,
            &defaults,
        )
        .expect("study plan from scene");
        let provenance = json!({
            "source": "geometry_only_shared_domain",
            "input_sha256": input_sha
        });

        for (label, markers) in [
            (
                "canonical_object_ids",
                vec![
                    FemDomainRegionMarkerIR {
                        geometry_name: "thin-film-pad-mxmebic5".into(),
                        marker: 1,
                    },
                    FemDomainRegionMarkerIR {
                        geometry_name: "bulk-pillar-mxmedncv".into(),
                        marker: 2,
                    },
                ],
            ),
            (
                "legacy_lowered_geom_names",
                vec![
                    FemDomainRegionMarkerIR {
                        geometry_name: "thin_film_pad_geom".into(),
                        marker: 1,
                    },
                    FemDomainRegionMarkerIR {
                        geometry_name: "bulk_pillar_geom".into(),
                        marker: 2,
                    },
                ],
            ),
        ] {
            let asset = FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh.clone()),
                region_markers: markers,
                object_region_markers: vec![],
                build_report: Some(build_report.clone()),
            };
            let reused = crate::script::try_reuse_live_geometry_for_study(
                repo_root,
                tmp_ws.path(),
                None,
                &scene,
                &requested_execution,
                &study,
                &asset,
                &provenance,
            )
            .unwrap_or_else(|err| panic!("{label}: try_reuse_live_geometry_for_study errored: {err}"))
            .unwrap_or_else(|| panic!("{label}: expected automatic_mesh CAS reuse to succeed"));

            assert_eq!(reused.len(), 1);
            let bound_problem = &reused[0].problem;
            let bound_asset = bound_problem
                .geometry_assets
                .as_ref()
                .and_then(|assets| assets.fem_domain_mesh_asset.as_ref())
                .unwrap_or_else(|| panic!("{label}: missing bound fem_domain_mesh_asset"));
            let bound_names: Vec<&str> = bound_asset
                .region_markers
                .iter()
                .map(|m| m.geometry_name.as_str())
                .collect();
            assert_eq!(
                bound_names,
                vec!["thin_film_pad_geom", "bulk_pillar_geom"],
                "{label}: bound region_markers must match lowered problem geometry names"
            );
            assert_eq!(
                bound_problem
                    .problem_meta
                    .runtime_metadata
                    .get("live_geometry_mesh_reuse"),
                Some(&provenance)
            );
            assert!(
                bound_problem
                    .problem_meta
                    .runtime_metadata
                    .contains_key("automatic_mesh_result"),
                "{label}: automatic_mesh_result must be propagated"
            );
        }

        // Negative guards: duplicate or unknown region_markers must be declined.
        for bad_markers in [
            vec![
                FemDomainRegionMarkerIR {
                    geometry_name: "thin_film_pad_geom".into(),
                    marker: 1,
                },
                FemDomainRegionMarkerIR {
                    geometry_name: "thin_film_pad_geom".into(),
                    marker: 2,
                },
            ],
            vec![
                FemDomainRegionMarkerIR {
                    geometry_name: "unknown_geom".into(),
                    marker: 1,
                },
                FemDomainRegionMarkerIR {
                    geometry_name: "bulk_pillar_geom".into(),
                    marker: 2,
                },
            ],
        ] {
            let bad_asset = FemDomainMeshAssetIR {
                mesh_source: None,
                mesh: Some(mesh.clone()),
                region_markers: bad_markers,
                object_region_markers: vec![],
                build_report: Some(build_report.clone()),
            };
            let declined = crate::script::try_reuse_live_geometry_for_study(
                repo_root,
                tmp_ws.path(),
                None,
                &scene,
                &requested_execution,
                &study,
                &bad_asset,
                &provenance,
            )
            .expect("bad markers should cleanly decline without error");
            assert!(
                declined.is_none(),
                "duplicate or unknown region_markers must decline CAS reuse"
            );
        }
    }
}
