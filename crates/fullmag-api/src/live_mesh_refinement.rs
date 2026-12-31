//! Persist a quality suggestion as a world-space sizing rule before rebuilding.
use crate::error::ApiError;
use fullmag_authoring::SceneDocument;
use serde_json::{json, Value};


/// Private, session-scoped identities in the bounded response cache. The NUL
/// separator cannot be supplied in a raw HTTP header by a different command.
pub(crate) struct MeshReplay {
    prefix: String,
    digest: String,
}

impl MeshReplay {
    pub(crate) fn capture(
        context: &crate::types::CurrentLiveRequestContext,
        request: &crate::schemas::commands::StructuredCommandRequest,
        header: Option<&str>,
    ) -> Result<Option<Self>, ApiError> {
        let crate::schemas::commands::StructuredCommandRequest::MeshBuild { intent, .. } = request
            else { return Ok(None) };
        let client = intent.client_intent_id.as_deref().filter(|s| !s.is_empty());
        if let (Some(key), Some(id)) = (header, client) {
            if key != id {
                return Err(ApiError::bad_request("Idempotency-Key must match mesh client_intent_id"));
            }
        }
        let Some(key) = header.or(client) else { return Ok(None) };
        let scope = fullmag_session::canonical_json_sha256(&json!([
            context.session_id, context.session_epoch, context.request_scope_epoch, key
        ]));
        let body = serde_json::to_value(request)
            .map_err(|_| ApiError::bad_request("Cannot encode mesh command"))?;
        Ok(Some(Self {
            prefix: format!("mesh\0{scope}\0"),
            digest: fullmag_session::canonical_json_sha256(&body),
        }))
    }

    pub(crate) fn key(&self) -> String {
        format!("{}{}", self.prefix, self.digest)
    }

    pub(crate) fn lookup(
        &self,
        cache: &std::collections::VecDeque<(String, crate::schemas::commands::CommandResponse)>,
    ) -> Result<Option<crate::schemas::commands::CommandResponse>, ApiError> {
        for (key, response) in cache {
            if let Some(digest) = key.strip_prefix(self.prefix.as_str()) {
                if digest != self.digest {
                    return Err(ApiError::conflict("Mesh intent was already used with different inputs."));
                }
                return Ok(Some(response.clone()));
            }
        }
        Ok(None)
    }
}

fn centroid_matches(nodes: &[[f64; 3]], ids: &[u32], center: [f64; 3], h: f64) -> bool {
    if ids.is_empty() || !h.is_finite() || h <= 0. {
        return false;
    }
    let mut centroid = [0.; 3];
    for &id in ids {
        let Some(node) = nodes.get(id as usize) else {
            return false;
        };
        for axis in 0..3 {
            centroid[axis] += node[axis] / ids.len() as f64;
        }
    }
    (0..3).all(|axis| {
        let tolerance = h * 1e-5 + 32. * f64::EPSILON * centroid[axis].abs();
        (centroid[axis] - center[axis]).abs() <= tolerance
    })
}

pub(crate) fn prepare_quality_rule(
    scene: &mut SceneDocument,
    snapshot: &crate::types::SessionStateResponse,
    options: &Value,
) -> Result<(), ApiError> {
    if crate::live_geometry_mesh_build::explicit_domain_source(scene).is_some() {
        return Err(ApiError::bad_request(
            "Quality refinement requires a generated domain. A supplied mesh file has fixed cells.",
        ));
    }
    let mesh = snapshot.fem_mesh.as_ref()
        .ok_or_else(|| ApiError::conflict("Quality refinement requires a published FEM mesh."))?;
    if !crate::router_v2::handlers::meshing::mesh::shared_domain_mesh_is_current(snapshot, scene) {
        return Err(ApiError::conflict("Mesh inputs changed. Rebuild before refining quality."));
    }
    let generation = mesh.generation_id.as_deref().unwrap_or(&mesh.mesh_id);
    let index = options["quality_refinement"]["element_index"].as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&v| v < mesh.cell_count())
        .ok_or_else(|| ApiError::bad_request("Missing or stale quality element index."))?;
    let params = &options["size_fields"][0]["params"];
    let center = ["X", "Y", "Z"].map(|axis| {
        let a = params[format!("{axis}Min")].as_f64().unwrap_or(f64::NAN);
        let b = params[format!("{axis}Max")].as_f64().unwrap_or(f64::NAN);
        (a + b) * 0.5
    });
    let h = params["VIn"].as_f64().unwrap_or_default();
    if !mesh.cells.item_nodes(index).is_some_and(|ids| centroid_matches(&mesh.nodes, ids, center, h)) {
        return Err(ApiError::conflict("Quality centroid does not match this mesh. Refresh statistics."));
    }
    let owner = mesh.mesh_parts.iter()
        .find(|part| (part.element_start as usize..part.element_start as usize + part.element_count as usize).contains(&index))
        .and_then(|part| part.object_id.as_deref())
        .or_else(|| mesh.object_segments.iter()
            .find(|part| (part.element_start as usize..part.element_start as usize + part.element_count as usize).contains(&index))
            .map(|part| part.object_id.as_str()))
        .filter(|_| mesh.element_markers.get(index).copied() != Some(0));
    // A world-space air hotspot also needs a stable policy owner for editing and export.
    let anchor = fullmag_authoring::scene_solve_objects(scene)
        .filter(|obj| owner.is_none_or(|id| id == obj.id))
        .map(|obj| obj.id.clone()).min()
        .ok_or_else(|| ApiError::conflict("The mesh element's policy owner is unavailable."))?;
    author_quality_box(scene, options, &anchor, generation)
}

fn author_quality_box(
    scene: &mut SceneDocument,
    options: &Value,
    owner: &str,
    generation: &str,
) -> Result<(), ApiError> {
    let invalid = || ApiError::bad_request("Expected one finite, positive worst-element sizing box.");
    let quality = &options["quality_refinement"];
    if quality["generation_id"].as_str() != Some(generation) {
        return Err(ApiError::conflict("Quality ranking belongs to another mesh. Refresh statistics."));
    }
    let fields = options["size_fields"].as_array().filter(|v| v.len() == 1).ok_or_else(invalid)?;
    let field = &fields[0];
    if quality["kind"] != "worst_element_box"
        || !matches!(quality["metric"].as_str(), Some("gamma" | "sicn"))
        || !quality["element_index"].is_u64() || field["kind"] != "Box"
        || field["source"] != "quality_threshold_refinement" {
        return Err(invalid());
    }
    let params = &field["params"];
    let number = |name: &str| params[name].as_f64().filter(|v| v.is_finite()).ok_or_else(invalid);
    let h = number("VIn")?;
    if h <= 0.0 || number("VOut")? != 1e22 {
        return Err(invalid());
    }
    let mut center = [0.0; 3];
    let mut size = [0.0; 3];
    for (i, axis) in ["X","Y","Z"].iter().enumerate() {
        let lo = number(&format!("{axis}Min"))?;
        let hi = number(&format!("{axis}Max"))?;
        size[i] = hi - lo;
        center[i] = lo + size[i] * 0.5;
        if !size[i].is_finite() || size[i] <= 0.0 || (size[i] / h - 8.0).abs() > 1e-5 {
            return Err(invalid());
        }
    }
    let object = scene.objects.iter_mut().find(|obj| obj.id == owner)
        .ok_or_else(|| ApiError::conflict("Missing quality refinement owner."))?;
    let mut policy = object.object_mesh.clone().or_else(|| object.mesh_override.clone()).unwrap_or_default();
    let origin = json!({"generation_id":generation, "element_index":quality["element_index"], "metric":quality["metric"]});
    if policy.size_fields.iter().any(|sf| sf.kind == "LocalRule" && sf.params["origin"] == origin) {
        return Err(ApiError::conflict("This element already has a refinement rule. Edit the existing rule."));
    }
    policy.compute_quality = Some(true);
    policy.per_element_quality = Some(true);
    policy.size_fields.push(fullmag_authoring::ScriptBuilderMeshSizeFieldState {
        kind: "LocalRule".to_owned(),
        params: json!({
            "id":format!("quality-{}", uuid::Uuid::new_v4()),
            "name":format!("Quality · element {}", quality["element_index"]),
            "enabled":true, "frame":"world", "hmax":h, "transition":0.0, "origin":origin,
            "target":{"kind":"box","center":center,"size":size}
        }),
    });
    object.object_mesh = Some(policy.clone());
    object.mesh_override = Some(policy);
    // The global diagnostic switches take precedence over owner-specific values.
    scene.study.shared_domain_mesh.compute_quality = Some(true);
    scene.study.shared_domain_mesh.per_element_quality = Some(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_geometry_mesh_build::geometry_only_mesh_payload;

    #[test]
    fn lost_mesh_ack_is_replayed_only_for_the_same_body_and_session() {
        let mut context = crate::types::CurrentLiveRequestContext {
            session_id: "s".into(), run_id: None, session_epoch: 7, request_scope_epoch: "e".into(),
        };
        let command = |h: f64| serde_json::from_value(json!({
            "kind": "mesh_build", "mesh_options": {"hmax":h}, "client_intent_id": "id"
        })).unwrap();
        let original = MeshReplay::capture(&context, &command(2e-9), Some("id")).unwrap().unwrap();
        let cache = std::collections::VecDeque::from([(original.key(), crate::schemas::commands::CommandResponse {
            command_id: "first".into(), accepted: true, request_id: None, execution_binding: None, error: None,
        })]);
        let replay = MeshReplay::capture(&context, &command(2e-9), None).unwrap().unwrap();
        assert_eq!(replay.lookup(&cache).unwrap().unwrap().command_id, "first");
        assert!(MeshReplay::capture(&context, &command(1e-9), Some("id")).unwrap().unwrap()
            .lookup(&cache).is_err());
        assert!(MeshReplay::capture(&context, &command(2e-9), Some("other")).is_err());
        context.session_epoch += 1;
        assert!(MeshReplay::capture(&context, &command(2e-9), Some("id")).unwrap().unwrap()
            .lookup(&cache).unwrap().is_none());
    }

    #[test]
    fn centroid_must_match_the_actual_current_element() {
        let nodes = [[0.; 3], [4e-9, 0., 0.], [0., 4e-9, 0.], [0., 0., 4e-9]];
        assert!(centroid_matches(&nodes, &[0, 1, 2, 3], [1e-9; 3], 1e-9));
        assert!(!centroid_matches(&nodes, &[0, 1, 2, 3], [2e-9; 3], 1e-9));
        assert!(!centroid_matches(&nodes, &[0, 1, 2, 4], [1e-9; 3], 1e-9));
    }

    #[test]
    fn quality_box_survives_scene_roundtrip_and_reaches_the_mesh_payload() {
        let mut scene: SceneDocument = serde_json::from_value(json!({
            "version":"scene.v2",
            "objects":[{"id":"disk","role":"magnet","name":"Disk","material_ref":"",
                "geometry":{"geometry_kind":"Sphere","geometry_params":{"radius":5e-8}},
                "object_mesh":{"mode":"custom","maximum_element_size":"5e-9",
                    "size_fields":[{"kind":"Ball","params":{"Radius":1e-8}}]}}],
            "universe":{"mode":"manual","size":[3e-7,3e-7,3e-7]}
        })).unwrap();
        let options = json!({
            "quality_refinement":{"generation_id":"generation-A","element_index":7,"kind":"worst_element_box","metric":"gamma"},
            "size_fields":[{"kind":"Box","source":"quality_threshold_refinement","params":{
                "VIn":2e-9,"VOut":1e22,"XMin":2e-9,"XMax":18e-9,"YMin":12e-9,
                "YMax":28e-9,"ZMin":-5e-9,"ZMax":11e-9}}]
        });
        let mut invalid = options.clone();
        invalid["size_fields"][0]["params"]["XMin"] = json!(20e-9);
        assert!(author_quality_box(&mut scene, &invalid, "disk", "generation-A").is_err());
        assert!(author_quality_box(&mut scene, &options, "disk", "generation-B").is_err());
        author_quality_box(&mut scene, &options, "disk", "generation-A").unwrap();
        let restored = serde_json::from_value(serde_json::to_value(scene).unwrap()).unwrap();
        let payload = geometry_only_mesh_payload(&restored).unwrap();
        let fields = payload["mesh_options"]["per_geometry"][0]["size_fields"].as_array().unwrap();
        assert_eq!(payload["mesh_options"]["compute_quality"], true);
        assert_eq!(payload["mesh_options"]["per_element_quality"], true);
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0]["kind"], "Ball");
        assert_eq!(fields[1]["kind"], "LocalRule");
        let p = &fields[1]["params"];
        assert_eq!(p["frame"], "world");
        assert_eq!(p["hmax"], 2e-9);
        assert_eq!(p["origin"]["generation_id"], "generation-A");
        for (axis, coordinate) in [1e-8, 2e-8, 3e-9].iter().enumerate() {
            assert!((p["target"]["center"][axis].as_f64().unwrap() - coordinate).abs() < 1e-21);
        }
    }
}
