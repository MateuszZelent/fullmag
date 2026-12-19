//! Validation of the same object-owned LocalRule envelope used by the Python DSL.
//! Authoring keeps broken references editable. Build and Compute require a live binding.
use crate::{SceneDocument, SceneDocumentValidationError, SceneGeometry, SceneObject};
use fullmag_ir::WoodpileSpecIR;
use serde_json::Value;
use std::collections::BTreeSet;

type Check<T = ()> = Result<T, String>;

fn text<'a>(value: &'a Value, key: &str) -> Check<&'a str> {
    value[key].as_str().filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("missing or empty {key}"))
}

fn positive(value: &Value, key: &str) -> Check {
    if !value[key].as_f64().is_some_and(|x| x.is_finite() && x > 0.0) {
        return Err(format!("{key} must be finite and positive"));
    }
    Ok(())
}

fn vector(value: &Value, key: &str) -> Check<[f64; 3]> {
    serde_json::from_value::<[f64; 3]>(value[key].clone())
        .map_err(|_| format!("{key} must be a finite 3-vector"))
}

fn validate_origin(rule: &Value) -> Check {
    if let Some(origin) = rule.get("field_origin") {
        for key in ["generation_id", "field_revision", "part_id"] {
            text(origin, key)?;
        }
        if rule.get("origin").is_some() || origin["metric"] != "max_neighbor_angle"
            || !origin["angle_rad"].as_f64().is_some_and(|x| (0.0..=std::f64::consts::PI).contains(&x))
        {
            return Err("invalid or conflicting field_origin".into());
        }
        positive(origin, "edge_length_m")?;
    }
    if let Some(origin) = rule.get("origin") {
        text(origin, "generation_id")?;
        if !matches!(origin["metric"].as_str(), Some("gamma" | "sicn"))
            || !origin["element_index"].is_u64()
        {
            return Err("invalid quality origin".into());
        }
    }
    Ok(())
}

fn validate_target(target: &Value) -> Check {
    let kind = text(target, "kind")?;
    let anchored_pair = kind == "pair" && (target.get("center").is_some() || target.get("radius").is_some());
    if target.get("first_id").is_some() || target.get("shared_only").is_some() {
        if kind != "pair" || anchored_pair || target["shared_only"] != true
            || text(target, "first_id")? == text(target, "other_id")?
        {
            return Err("material pair needs two distinct objects and an unanchored shared interface".into());
        }
    }
    if matches!(kind, "box" | "ball" | "point" | "edge" | "cylinder" | "surface") || anchored_pair {
        vector(target, "center")?;
    }
    if matches!(kind, "ball" | "surface" | "cylinder" | "edge") || anchored_pair || target.get("radius").is_some() {
        positive(target, "radius")?;
    }
    if target.get("thickness").is_some() {
        positive(target, "thickness")?;
    }
    if target.get("through_thickness_elements").is_some_and(|v| v.as_u64().unwrap_or(0) == 0)
        || target.get("layer").is_some_and(|v| !v.is_u64())
        || target.get("inner_state").is_some_and(|v| {
            !matches!(kind, "crossing" | "layers")
                || !matches!(v.as_str(), Some("gap" | "tangent" | "overlap"))
        })
        || target.get("zone").is_some_and(|v| !matches!(v.as_str(), Some("core" | "rim" | "air")))
        || target.get("state").is_some_and(|v| !matches!(v.as_str(), Some("gap" | "tangent" | "overlap")))
    {
        return Err("invalid layer, through-thickness count, zone or contact state".into());
    }
    match kind {
        "box" => {
            if vector(target, "size")?.iter().any(|x| *x <= 0.0) {
                return Err("box dimensions must be positive".into());
            }
        }
        "edge" => {
            if vector(target, "end")? == vector(target, "center")? {
                return Err("edge endpoints coincide".into());
            }
        }
        "surface" | "cylinder" => {
            if vector(target, "axis")? == [0.0; 3] {
                return Err("zero mesh axis".into());
            }
            if kind == "cylinder" {
                positive(target, "height")?;
            }
        }
        "pair" => { text(target, "other_id")?; }
        "region" => { text(target, "region_id")?; }
        "crossing" => { text(target, "hit_id")?; }
        "object" | "ball" | "point" | "layers" | "wall" | "caps" => {}
        _ => return Err(format!("unknown target '{kind}'")),
    }
    Ok(())
}

fn stack(geometry: &SceneGeometry, depth: usize) -> Check<WoodpileSpecIR> {
    if depth > 64 {
        return Err("nested geometry exceeds the depth limit".into());
    }
    let params = &geometry.geometry_params;
    match geometry.geometry_kind.as_str() {
        "Woodpile" | "woodpile" => WoodpileSpecIR::from_parameters(params),
        "Transform" | "Translate" => {
            let raw = params.get("child").or_else(|| params.get("base"));
            let child = raw.and_then(|v| serde_json::from_value(v.clone()).ok())
                .ok_or_else(|| "missing woodpile child".to_string())?;
            stack(&child, depth + 1)
        }
        _ => Err("this selection requires a parametric Woodpile".into()),
    }
}

fn rod_id(id: &str, spec: &WoodpileSpecIR) -> Option<u32> {
    let (a, b) = id.strip_prefix('L')?.split_once(":R")?;
    let layer = a.parse::<u32>().ok()?;
    let rod = b.parse::<u32>().ok()?;
    (layer < spec.layers && rod < spec.rods_per_layer && id == format!("L{layer}:R{rod}"))
        .then_some(layer)
}

fn check_stack_hit(id: &str, target: &Value, spec: &WoodpileSpecIR) -> bool {
    if target["kind"] == "wall" {
        return id == "wall";
    }
    let Some((first, second)) = id.split_once('/') else { return false };
    let Some(layer) = rod_id(first, spec) else { return false };
    if target["layer"].as_u64().is_some_and(|v| v != u64::from(layer)) {
        return false;
    }
    if target["kind"] == "caps" {
        matches!(second, "-1" | "1")
    } else {
        rod_id(second, spec) == Some(layer + 1)
            && (target["kind"] != "crossing" || target["hit_id"] == id)
    }
}

fn resolve(
    scene: &SceneDocument,
    owner: &SceneObject,
    target: &Value,
    mut exceptions: BTreeSet<&str>,
) -> Check {
    let kind = text(target, "kind")?;
    let hit = match kind {
        "pair" => {
            let other = text(target, "other_id")?;
            let first = target["first_id"].as_str().unwrap_or(&owner.id);
            if crate::scene_solve_objects(scene).filter(|o| o.id == first).count() != 1 {
                return Err(format!("missing or ambiguous first object '{first}', rebind pair"));
            }
            if other == first || crate::scene_solve_objects(scene).filter(|o| o.id == other).count() != 1 {
                return Err(format!("missing or ambiguous second object '{other}', rebind pair"));
            }
            other
        }
        "region" => {
            let id = text(target, "region_id")?;
            if owner.regions.iter().filter(|r| r.enabled && r.region_id == id).count() != 1 {
                return Err(format!("missing or ambiguous region '{id}', rebind rule"));
            }
            id
        }
        "layers" | "crossing" | "caps" | "wall" => {
            let spec = stack(&owner.geometry, 0)?;
            spec.validate_topology()?;
            if kind == "wall" && spec.shell_thickness == 0.0 && target.get("thickness").is_none() {
                return Err("wall target needs a shell or explicit thickness".into());
            }
            let layer = target["layer"].as_u64().unwrap_or(0);
            if kind == "caps" && layer >= u64::from(spec.layers) {
                return Err("end-cap layer no longer exists".into());
            }
            if matches!(kind, "layers" | "crossing") {
                if layer >= u64::from(spec.layers - 1) {
                    return Err("selected layers must exist and be adjacent".into());
                }
                let state = if spec.axis_spacing < 2.0 * spec.half_height { "overlap" } else { "gap" };
                let inner_state = (spec.shell_thickness > 0.0).then(|| {
                    if spec.axis_spacing < 2.0 * (spec.half_height - spec.shell_thickness) {
                        "overlap"
                    } else {
                        "gap"
                    }
                });
                if target["state"] != state || target["inner_state"].as_str() != inner_state {
                    return Err("crossing topology changed, rebind rule".into());
                }
            }
            if kind == "crossing" && !check_stack_hit(text(target, "hit_id")?, target, &spec) {
                return Err("selected crossing no longer exists".into());
            }
            if let Some(id) = exceptions.iter().find(|id| !check_stack_hit(id, target, &spec)) {
                return Err(format!("lost selection '{id}', rebind rule"));
            }
            return Ok(());
        }
        _ => owner.id.as_str(),
    };
    exceptions.remove(hit);
    if !exceptions.is_empty() {
        return Err("unresolved exclusion or override, rebind rule".into());
    }
    Ok(())
}

fn validate_rule(scene: &SceneDocument, object: &SceneObject, rule: &Value, realize: bool) -> Check {
    text(rule, "name")?;
    if rule.as_object().is_none_or(|map| map.keys().any(|key| !matches!(
        key.as_str(), "id" | "name" | "enabled" | "frame" | "hmax" | "transition" | "target"
            | "exclude" | "overrides" | "origin" | "field_origin"
    ))) {
        return Err("unknown local mesh rule parameter".into());
    }
    if !rule["enabled"].is_boolean() || !matches!(rule["frame"].as_str(), Some("object" | "world")) {
        return Err("invalid enabled flag or frame".into());
    }
    positive(rule, "hmax")?;
    if !rule["transition"].as_f64().is_some_and(|v| v.is_finite() && v >= 0.0) {
        return Err("transition must be finite and nonnegative".into());
    }
    validate_origin(rule)?;
    if rule["target"]["kind"] == "cad" {
        // OCC tags are intentionally absent here. Apply and meshing bind stable IDs
        // using the active geometry and reject lost or ambiguous selections.
        return fullmag_ir::validate_cad_local_rule(rule);
    }
    validate_target(&rule["target"])?;
    let mut exceptions = BTreeSet::new();
    if let Some(excluded) = rule.get("exclude") {
        for id in excluded.as_array().ok_or("exclude must be an array")? {
            let id = id.as_str().filter(|id| !id.trim().is_empty()).ok_or("invalid excluded hit")?;
            if !exceptions.insert(id) {
                return Err("duplicate exclusion".into());
            }
        }
    }
    if let Some(overrides) = rule.get("overrides") {
        for id in overrides.as_object().ok_or("overrides must be a mapping")?.keys() {
            if id.trim().is_empty() || !exceptions.insert(id.as_str()) {
                return Err("invalid or excluded override".into());
            }
            positive(overrides, id)?;
        }
    }
    if realize && rule["enabled"] == true {
        resolve(scene, object, &rule["target"], exceptions)?;
    }
    Ok(())
}

pub(crate) fn validate_object_rules(
    scene: &SceneDocument,
    object: &SceneObject,
    realize: bool,
    fdm: bool,
) -> Check {
    let Some(mesh) = object.object_mesh.as_ref().or(object.mesh_override.as_ref()) else {
        return Ok(());
    };
    let mut ids = BTreeSet::new();
    for field in mesh.size_fields.iter().filter(|field| field.kind == "LocalRule") {
        if fdm || ["fdm", "hybrid"].iter().any(|mode| scene.study.requested_backend.eq_ignore_ascii_case(mode)) {
            return Err("local sizing requires FEM execution".into());
        }
        if object.role != "magnet" {
            return Err("local sizing requires a meshable magnetic owner".into());
        }
        let id = text(&field.params, "id")?;
        if !ids.insert(id) {
            return Err(format!("duplicate local mesh rule ID '{id}'"));
        }
        validate_rule(scene, object, &field.params, realize)
            .map_err(|error| format!("rule '{id}': {error}"))?;
    }
    Ok(())
}

/// Resolve all enabled local references without requiring material or initial-state assets.
pub fn validate_local_mesh_rules(scene: &SceneDocument) -> Result<(), SceneDocumentValidationError> {
    let fdm = crate::GeometryBackendTarget::from_scene(scene) == crate::GeometryBackendTarget::Fdm;
    for object in &scene.objects {
        validate_object_rules(scene, object, true, fdm).map_err(|message| {
            SceneDocumentValidationError::new(format!("object '{}': {message}", object.id))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{
        validate_local_mesh_rules, validate_scene_document_for_authoring, SceneDocument,
    };
    use serde_json::{json, Value};

    fn scene_with(rule: Value) -> SceneDocument {
        serde_json::from_value(json!({
            "version": "scene.v2",
            "study": {"requested_backend":"fem"},
            "objects": [{
                "id": "stack-1", "name": "Stack", "role": "magnet", "material_ref":"",
                "geometry": {"geometry_kind": "Woodpile", "geometry_params": {}},
                "object_mesh": {"mode": "inherit", "size_fields": [
                    {"kind":"LocalRule", "params":rule}
                ]}
            }]
        })).unwrap()
    }

    fn rule() -> Value {
        json!({
            "id":"join", "name":"Contact", "enabled":true, "frame":"object",
            "hmax":2e-9, "transition":4e-9,
            "target":{"kind":"layers","state":"overlap","layer":0},
            "overrides":{"L0:R1/L1:R2":1e-9}, "exclude":["L0:R0/L1:R1"]
        })
    }

    #[test]
    fn local_rule_cad_entities_preserves_intent_but_rejects_mixed_selection_syntax() {
        let mut params = rule();
        params["target"] = json!({
            "kind":"cad","level":"edge","mode":"intersection","scope":"material",
            "include":[],"exclude":[],"angle_deg":30,"hmin":1e-9,"growth":1.2,"thickness":2e-9
        });
        assert!(validate_scene_document_for_authoring(&scene_with(params.clone())).is_err());
        params["exclude"] = json!([]);
        params["overrides"] = json!({});
        let scene = scene_with(params);
        validate_scene_document_for_authoring(&scene).unwrap();
        validate_local_mesh_rules(&scene).unwrap();
    }

    #[test]
    fn local_rule_material_pair_resolves_both_objects_even_when_policy_owner_is_different() {
        let pair = json!({"kind":"pair","first_id":"g1","other_id":"g2","shared_only":true});
        let mut params = rule();
        params["target"] = pair;
        params["exclude"] = json!([]);
        params["overrides"] = json!({});
        let mut scene = scene_with(params);
        for id in ["g1", "g2"] {
            let mut grain = scene.objects[0].clone();
            grain.id = id.to_string();
            grain.name = id.to_string();
            grain.object_mesh = None;
            scene.objects.push(grain);
        }
        validate_local_mesh_rules(&scene).unwrap();
        scene.objects[1].name = "renamed".to_owned();
        validate_local_mesh_rules(&scene).unwrap();
        scene.objects.remove(1);
        assert!(validate_local_mesh_rules(&scene).is_err());
        for target in [
            json!({"kind":"pair","first_id":"g2","other_id":"g2","shared_only":true}),
            json!({"kind":"pair","other_id":"g2","shared_only":true}),
            json!({"kind":"pair","other_id":"g2","center":[0,0,0]}),
            json!({"kind":"pair","other_id":"g2","radius":1e-8}),
            json!({"kind":"pair","other_id":"g2","center":[0,0,0],"radius":0.0}),
        ] {
            scene.objects[0].object_mesh.as_mut().unwrap().size_fields[0].params["target"] = target;
            assert!(validate_local_mesh_rules(&scene).is_err());
        }
    }

    #[test]
    fn local_rule_resolution_rejects_stale_regions_layers_and_overrides() {
        validate_local_mesh_rules(&scene_with(rule())).unwrap();
        for target in [
            json!({"kind":"layers","layer":0}),
            json!({"kind":"layers","state":"overlap","layer":1}),
            json!({"kind":"layers","state":"gap"}),
            json!({"kind":"layers","state":"overlap","inner_state":"gap"}),
            json!({"kind":"wall"}),
            json!({"kind":"crossing","hit_id":"L0:R0/L1:R7"}),
            json!({"kind":"region","region_id":"removed"}),
            json!({"kind":"pair","other_id":"stack-1"}),
        ] {
            let mut params = rule();
            params["target"] = target;
            params["exclude"] = json!([]);
            params["overrides"] = json!({});
            let scene = scene_with(params);
            assert!(validate_local_mesh_rules(&scene).is_err());
        }
        let mut params = rule();
        params["overrides"] = json!({"L0:R0/L1:R9":1e-9});
        assert!(validate_local_mesh_rules(&scene_with(params)).is_err());
    }

    #[test]
    fn local_rule_authoring_checks_shape_duplicate_and_provenance_without_fixing_the_target() {
        let mut params = rule();
        params["field_origin"] = json!({
            "generation_id":"g1", "field_revision":"revision", "part_id":"part",
            "metric":"max_neighbor_angle", "angle_rad":1.5, "edge_length_m":4e-9
        });
        let mut scene = scene_with(params.clone());
        validate_scene_document_for_authoring(&scene).unwrap();
        let fields = &mut scene.objects[0].object_mesh.as_mut().unwrap().size_fields;
        fields.push(fields[0].clone());
        assert!(validate_scene_document_for_authoring(&scene).unwrap_err().message.contains("duplicate"));
        for (key, value) in [
            ("id", json!("")), ("transition", json!(-1)), ("hmax", json!(false)),
            ("origin", json!({"generation_id":"g1","element_index":12,"metric":"gamma"})),
            ("field_origin", json!({"generation_id":"g2"})),
            ("exclude", json!(["L0:R1/L1:R2"])),
            ("target", json!({"kind":"box","center":[0,0,0],"size":[1,2,-3]})),
            ("target", json!({"kind":"edge","center":[0,0,0],"end":[0,0,0],"radius":1e-9})),
            ("target", json!({"kind":"cylinder","axis":[0,0,0],"center":[0,0,0],"radius":1,"height":3})),
        ] {
            let mut invalid = params.clone();
            invalid[key] = value;
            assert!(validate_scene_document_for_authoring(&scene_with(invalid)).is_err(), "{key}");
        }
    }
}
