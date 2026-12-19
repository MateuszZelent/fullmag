//! Structural validation of CAD selection intent in object-owned LocalRule fields.
//! Identity and availability are checked against the actual OCC model by the mesher.
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CadSelection {
    kind: String,
    level: String,
    mode: String,
    include: Vec<String>,
    exclude: Vec<String>,
    scope: String,
    angle_deg: f64,
    hmin: f64,
    thickness: f64,
    growth: f64,
}

/// Shared by SceneDocument authoring and the Python-authored ProblemIR workflow.
pub fn validate_cad_local_rule(params: &Value) -> Result<(), String> {
    if params.as_object().is_none_or(|map| map.keys().any(|key| !matches!(
        key.as_str(), "id" | "name" | "enabled" | "frame" | "hmax" | "transition" | "target"
            | "exclude" | "overrides" | "origin" | "field_origin"
    ))) {
        return Err("unknown CAD local mesh rule parameter".into());
    }
    let target: CadSelection = serde_json::from_value(params["target"].clone())
        .map_err(|error| format!("invalid CAD target: {error}"))?;
    if target.kind != "cad"
        || !matches!(target.level.as_str(), "edge" | "boundary" | "domain" | "vertex")
        || !matches!(target.mode.as_str(), "all" | "object" | "manual" | "sharp" | "intersection" | "material")
        || !matches!(target.scope.as_str(), "material" | "air" | "both")
    {
        return Err("invalid CAD kind, level, mode or scope".into());
    }
    if target.level != "edge" && matches!(target.mode.as_str(), "sharp" | "intersection") {
        return Err("CAD sharp and intersection filters require edges".into());
    }
    if target.level == "domain" && target.scope == "air" {
        return Err("CAD domain selections cannot be restricted to air".into());
    }
    if params.get("exclude").is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
        || params.get("overrides").is_some_and(|v| !v.as_object().is_some_and(|map| map.is_empty()))
    {
        return Err("use target.include and target.exclude for CAD selections".into());
    }
    if target.mode == "manual" && target.include.is_empty() && params["enabled"] != false {
        return Err("CAD manual mode requires a nonempty include selection".into());
    }
    let mut ids = BTreeSet::new();
    for id in target.include.iter().chain(&target.exclude) {
        if id.starts_with("reference:") {
            return Err(format!("Reference CAD entity '{id}' is outside the FEM domain"));
        }
        if id.is_empty() || id.trim() != id.as_str() || !ids.insert(id) {
            return Err(format!("invalid, duplicated or conflicting CAD entity ID '{id}'"));
        }
    }
    if target.hmin <= 0.0 || !params["hmax"].as_f64().is_some_and(|v| v >= target.hmin) {
        return Err("CAD sizing requires 0 < hmin <= hmax".into());
    }
    if target.thickness <= 0.0 || target.growth <= 1.0
        || !params["transition"].as_f64().is_some_and(|v| v >= 0.0)
    {
        return Err("CAD thickness must be positive, transition nonnegative and growth > 1".into());
    }
    if !(0.0..=180.0).contains(&target.angle_deg) {
        return Err("CAD angle_deg must be in [0, 180]".into());
    }
    Ok(())
}

pub(crate) fn validate_workflow(workflow: &Value, errors: &mut Vec<String>) {
    for options in [workflow, &workflow["mesh_options"]] {
        for entry in options["per_geometry"].as_array().into_iter().flatten() {
            let mut ids = BTreeSet::new();
            for field in entry["size_fields"].as_array().into_iter().flatten() {
                if field["kind"] != "LocalRule" {
                    continue;
                }
                let params = &field["params"];
                let id = params["id"].as_str().unwrap_or_default();
                if !ids.insert(id) {
                    errors.push(format!("duplicate LocalRule ID '{id}' on {}", entry["geometry"]));
                }
                if params["target"]["kind"] != "cad" {
                    continue;
                }
                if id.trim().is_empty() || !params["enabled"].is_boolean()
                    || params["name"].as_str().is_none_or(|s| s.trim().is_empty())
                    || !matches!(params["frame"].as_str(), Some("object" | "world"))
                {
                    errors.push(format!("invalid CAD LocalRule envelope '{id}'"));
                }
                if let Err(message) = validate_cad_local_rule(params) {
                    errors.push(format!("LocalRule '{id}' on {}: {message}", entry["geometry"]));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule() -> Value {
        json!({
            "id": "ring", "name": "Junction", "enabled": true, "frame": "object",
            "hmax": 2e-9, "transition": 4e-9,
            "target": {
                "kind": "cad", "level": "edge", "mode": "manual",
                "include": ["E1"], "exclude": ["E2"], "angle_deg": 45.0,
                "hmin": 1e-9, "thickness": 5e-9, "growth": 1.3, "scope": "both"
            }
        })
    }

    #[test]
    fn cad_entities_selection_is_strict_and_survives_problem_ir() {
        let mut ir = crate::ProblemIR::bootstrap_example();
        ir.problem_meta.runtime_metadata.insert("mesh_workflow".into(), json!({
            "per_geometry": [{"geometry":"body","size_fields":[{"kind":"LocalRule","params":rule()}]}]
        }));
        let serialized = serde_json::to_value(&ir).unwrap();
        let mut restored: crate::ProblemIR = serde_json::from_value(serialized).unwrap();
        let workflow = restored.problem_meta.runtime_metadata.get_mut("mesh_workflow").unwrap();
        let params = &mut workflow["per_geometry"][0]["size_fields"][0]["params"];
        assert_eq!(*params, rule());
        validate_cad_local_rule(params).unwrap();
        params["target"]["include"] = json!([]);
        let errors = restored.validate().unwrap_err();
        assert!(errors.iter().any(|message| message.contains("CAD") && message.contains("include")));
    }

    #[test]
    fn cad_entities_empty_manual_selection_is_editable_only_while_disabled() {
        let mut params = rule();
        params["target"]["include"] = json!([]);
        params["enabled"] = json!(false);
        validate_cad_local_rule(&params).unwrap();
        params["enabled"] = json!(true);
        assert!(validate_cad_local_rule(&params).is_err());
    }

    #[test]
    fn cad_entities_reject_unstable_tags_in_the_rule_envelope() {
        let mut params = rule();
        params["gmsh_tag"] = json!(4);
        assert!(validate_cad_local_rule(&params).is_err());
    }

    #[test]
    fn cad_entities_engineering_bounds_and_ids_are_checked_without_occ() {
        for (key, value) in [
            ("hmin", json!(0)), ("hmin", json!(3e-9)), ("angle_deg", json!(-1)),
            ("angle_deg", json!(181)), ("growth", json!(1)), ("thickness", json!(-1)),
            ("include", json!(["E1","E1"])), ("exclude", json!(["E1"])),
            ("exclude", json!([""])), ("scope", json!("world")), ("level", json!("face")),
            ("include", json!(["reference:cad-edge-a"])),
            ("mode", json!("everything")), ("gmsh_tag", json!(42)),
        ] {
            let mut params = rule();
            params["target"][key] = value;
            assert!(validate_cad_local_rule(&params).is_err(), "{params}");
        }
        for (level, mode, scope) in [
            ("vertex", "sharp", "both"), ("domain", "manual", "air"),
            ("boundary", "intersection", "material"),
        ] {
            let mut params = rule();
            params["target"]["level"] = json!(level);
            params["target"]["mode"] = json!(mode);
            params["target"]["scope"] = json!(scope);
            assert!(validate_cad_local_rule(&params).is_err(), "{params}");
        }
    }
}
