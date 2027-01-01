//! A runner receives declarative, self-contained SceneDocument data. The
//! user's Python source, UI state, local output paths and credentials stay here.
use super::*;

pub(super) fn safe_id(s: &str) -> bool {
    s.len() <= 128
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

pub(super) fn digest(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in super::super) struct Segment {
    pub(in super::super) scene: Value,
    pub(super) stage_ids: Vec<String>,
    pub(super) execution: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) meshes: Vec<mesh::Mesh>,
}

fn linear() -> ApiError {
    invalid("Use a self-contained study with supported compute stages. Check stage identities, commands and external resources.")
}

fn inspect(value: &Value, depth: usize, woodpile_params: bool) -> Result<(), ApiError> {
    if depth >= 48 {
        return Err(linear());
    }
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                // This CAD dimension is a length in metres, including zero for solid rods.
                // Keep all other shell keys and all non-numeric payloads out of the runner.
                if woodpile_params && key == "shell_thickness" {
                    if !value.as_f64().is_some_and(|x| x.is_finite() && x >= 0.0) {
                        return Err(linear());
                    }
                    continue;
                }
                // G:0,0,0 is a labelled reciprocal-space point, not a drive letter.
                if key == "eigen_k_path" && !value.is_null() {
                    let path = value.as_str().ok_or_else(linear)?;
                    if path.len() > 8192
                        || path.contains(['/', '\\', '~'])
                        || path.contains("..")
                        || path.chars().any(|c| c < ' ')
                    {
                        return Err(linear());
                    }
                    continue;
                }
                if key.is_empty()
                    || key.len() > 128
                    || !key
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
                    || (!value.is_null()
                        && key.split('_').any(|word| {
                            matches!(
                                word.to_ascii_lowercase().as_str(),
                                "python"
                                    | "script"
                                    | "code"
                                    | "command"
                                    | "exec"
                                    | "path"
                                    | "filename"
                                    | "filepath"
                                    | "file"
                                    | "uri"
                                    | "url"
                                    | "directory"
                                    | "folder"
                                    | "mount"
                                    | "shell"
                                    | "callback"
                                    | "macro"
                            )
                        }))
                {
                    return Err(linear());
                }
                let params = key == "geometry_params"
                    && object.get("geometry_kind").and_then(Value::as_str) == Some("Woodpile");
                inspect(value, depth + 1, params)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                inspect(value, depth + 1, false)?;
            }
        }
        Value::String(s)
            if s.len() > 8192
                || s.starts_with(['/', '~'])
                || s.contains(['\\'])
                || s.chars().any(|c| c < ' ')
                || s.contains("://")
                || s.split('/').any(|v| v == "..")
                || (s.as_bytes().get(1) == Some(&b':')
                    && s.as_bytes()[0].is_ascii_alphabetic()) =>
        {
            return Err(linear())
        }
        _ => {}
    }
    Ok(())
}

// Only declarative input operations that leave the grant and output paths intact.
fn input_operation(kind: &str) -> bool {
    matches!(
        kind,
        "set_field"
            | "set_current"
            | "set_transport_current"
            | "set_spin_torque_enabled"
            | "add_field_drive"
            | "add_mask_field_drive"
            | "update_mask_field_drive"
            | "remove_field_drive"
            | "table_autosave"
            | "autosave"
    )
}

fn compatible_entrypoint(stage: &Value, kind: &str, entry: &Value) -> bool {
    entry == kind
        || entry == &format!("flat_{kind}")
        || (input_operation(kind) && entry == &format!("study_pipeline_{kind}"))
        || (kind == "nonlinear_dispersion"
            && matches!(
                (stage["regime"].as_str(), entry.as_str()),
                (
                    Some("driven_frc"),
                    Some("flat_nonlinear_frequency_response")
                ) | (
                    Some("auto_oscillator"),
                    Some("flat_nonlinear_auto_oscillator")
                )
            ))
}

fn scrub_stage(stage: &mut Value, id: &str, kind: &str, intent: &Value) -> Result<(), ApiError> {
    if (!input_operation(kind) && find_catalog_stage(kind).is_none())
        || !safe_id(id)
        || stage.get("enabled").is_some_and(|v| v != true)
        || stage.get("children").is_some()
        || stage.get("kind").is_some_and(|v| v != kind)
        || stage.get("stage_id").is_some_and(|v| v != id)
        || stage
            .get("entrypoint_kind")
            .is_some_and(|v| !compatible_entrypoint(stage, kind, v))
        || [
            "stages",
            "study_pipeline",
            "shared_domain_mesh_source",
            "fem_domain_mesh",
        ]
        .iter()
        .any(|k| stage.get(*k).is_some_and(|v| !v.is_null()))
    {
        return Err(linear());
    }
    let object = stage.as_object_mut().ok_or_else(linear)?;
    for key in [
        "output_storage",
        "wait_for_solve",
        "interactive_session_requested",
    ] {
        object.remove(key);
    }
    for (key, expected) in [
        ("requested_backend", &intent["method"]),
        ("requested_device", &intent["device"]),
        ("requested_precision", &intent["precision"]),
        ("requested_mode", &json!("strict")),
    ] {
        if object.get(key).is_some_and(|v| v != expected) {
            return Err(invalid(
                "A stage overrides the solver or device requested by the study.",
            ));
        }
    }
    Ok(())
}

// Group nodes only organize the editor. Send their enabled children in execution
// order so disabled operations never become active after a renderer round trip.
fn flatten(nodes: Vec<Value>, out: &mut Vec<Value>, depth: usize) -> Result<(), ApiError> {
    if depth >= 48 {
        return Err(linear());
    }
    for mut node in nodes {
        if node.get("enabled") == Some(&Value::Bool(false)) {
            continue;
        }
        match node["node_kind"].as_str() {
            Some("group") => {
                if let Some(children) = node.get_mut("children") {
                    flatten(
                        std::mem::take(children.as_array_mut().ok_or_else(linear)?),
                        out,
                        depth + 1,
                    )?;
                }
            }
            Some("primitive" | "stage") => out.push(node),
            _ => return Err(linear()),
        }
    }
    Ok(())
}

fn compute_nodes(nodes: &[(String, String)]) -> Vec<(String, String)> {
    nodes
        .iter()
        .filter(|(_, kind)| !input_operation(kind))
        .cloned()
        .collect()
}

fn distinct(nodes: &[(String, String)]) -> bool {
    nodes.iter().map(|(id, _)| id).collect::<HashSet<_>>().len() == nodes.len()
}

impl Segment {
    pub(in super::super) fn new(mut scene: Value, first: &str) -> Result<Self, ApiError> {
        let study = &mut scene["study"];
        let execution = json!({
            "device":study["requested_device"], "method":study["requested_backend"],
            "precision":study["requested_precision"]
        });
        if !matches!(execution["device"].as_str(), Some("auto" | "cpu" | "gpu"))
            || !matches!(execution["method"].as_str(), Some("fdm" | "fem"))
            || !matches!(execution["precision"].as_str(), Some("single" | "double"))
            || study.get("requested_mode").is_some_and(|v| v != "strict")
        {
            return Err(invalid(
                "Use strict execution with an explicit method and precision on the shared runner.",
            ));
        }
        let mut pipeline = Vec::new();
        if !study["study_pipeline"].is_null() {
            if !matches!(
                study["study_pipeline"]["version"].as_str(),
                Some("study_pipeline.v1" | "study_pipeline.v2" | "study_pipeline.v3")
            ) {
                return Err(linear());
            }
            let nodes = study["study_pipeline"]["nodes"]
                .as_array_mut()
                .ok_or_else(linear)?;
            flatten(std::mem::take(nodes), nodes, 0)?;
            for node in nodes {
                let id = node["id"].as_str().ok_or_else(linear)?.to_owned();
                let kind = normalize_stage_kind(node["stage_kind"].as_str().ok_or_else(linear)?);
                node["stage_kind"] = json!(kind);
                scrub_stage(node, &id, &kind, &execution)?;
                if node.get("payload").is_none() {
                    node["payload"] = json!({});
                }
                scrub_stage(&mut node["payload"], &id, &kind, &execution)?;
                pipeline.push((id, kind));
            }
            if pipeline.is_empty() || !distinct(&pipeline) {
                return Err(linear());
            }
        }
        let compute = compute_nodes(&pipeline);
        let mut flat = Vec::new();
        if let Some(stages) = study.get_mut("stages") {
            let stages = stages.as_array_mut().ok_or_else(linear)?;
            let mut active = Vec::new();
            for (i, mut stage) in std::mem::take(stages).into_iter().enumerate() {
                if stage.get("enabled") == Some(&Value::Bool(false)) {
                    continue;
                }
                let kind = normalize_stage_kind(stage["kind"].as_str().ok_or_else(linear)?);
                stage["kind"] = json!(kind);
                let id = stage["stage_id"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        pipeline
                            .get(flat.len())
                            .filter(|p| p.1 == kind)
                            .map(|p| p.0.clone())
                    })
                    .or_else(|| {
                        compute
                            .get(flat.len())
                            .filter(|p| p.1 == kind)
                            .map(|p| p.0.clone())
                    })
                    .unwrap_or_else(|| format!("scene-stage-{i}"));
                scrub_stage(&mut stage, &id, &kind, &execution)?;
                stage["stage_id"] = json!(id);
                flat.push((id, kind));
                active.push(stage);
            }
            *stages = active;
        }
        if !distinct(&flat)
            || (!pipeline.is_empty() && !flat.is_empty() && flat != pipeline && flat != compute)
        {
            return Err(linear());
        }
        let ordered = if pipeline.is_empty() {
            compute_nodes(&flat)
        } else {
            compute
        };
        let stage_ids: Vec<_> = ordered.into_iter().map(|(id, _)| id).collect();
        if stage_ids.first().map(String::as_str) != Some(first) || stage_ids.len() > 128 {
            return Err(linear());
        }
        inspect(&scene, 0, false)?;
        if serde_json::to_vec(&scene).map_err(|_| linear())?.len() > 2 * 1024 * 1024 {
            return Err(invalid(
                "The shared runner accepts inline scenes up to 2 MiB.",
            ));
        }
        Ok(Self {
            scene,
            stage_ids,
            execution,
            meshes: Vec::new(),
        })
    }

    pub(in super::super) fn digest(&self) -> String {
        if self.meshes.is_empty() {
            return sha256_hex(self.scene.to_string().as_bytes());
        }
        sha256_hex(json!([self.scene, self.meshes]).to_string().as_bytes())
    }

    pub(super) fn resolved_device(&self, binding: &Binding) -> Result<String, ApiError> {
        let method = self.execution["method"].as_str().ok_or_else(linear)?;
        let precision = self.execution["precision"].as_str().ok_or_else(linear)?;
        let requested = self.execution["device"].as_str().ok_or_else(linear)?;
        if !matches!(binding.device.as_str(), "cpu" | "gpu") {
            return Err(linear());
        }
        let resolved = match requested {
            "auto" => binding.device.as_str(),
            "cpu" => "cpu",
            "gpu" => "gpu",
            _ => return Err(linear()),
        };
        let lane = if resolved == binding.device {
            format!("{method}:{precision}")
        } else if binding.device == "gpu"
            && resolved == "cpu"
            && precision == "double"
            && matches!(method, "fdm" | "fem")
        {
            format!("cpu:{method}:double")
        } else {
            return Err(invalid(format!(
                "The selected image is not qualified for {method} {precision} on {resolved}."
            )));
        };
        if !binding.lanes.iter().any(|qualified| qualified == &lane) {
            return Err(invalid(format!(
                "The selected image is not qualified for {method} {precision} on {resolved}."
            )));
        }
        Ok(resolved.to_owned())
    }

    pub(super) fn validate(&self, binding: &Binding, revision: u64) -> Result<(), ApiError> {
        if self.scene["revision"] != revision || self.scene["version"] != "scene.v2" {
            return Err(linear());
        }
        self.resolved_device(binding).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scene() -> Value {
        json!({"version":"scene.v2","revision":4,
            "study":{"requested_backend":"fdm","requested_device":"auto","requested_precision":"double",
                "stages":[{"kind":"relax","stage_id":"s","wait_for_solve":true,"output_storage":{"path":"/private"}}]}})
    }
    #[test]
    fn woodpile_dimensions_are_not_shell_commands() {
        let mut input = scene();
        input["study"]["requested_backend"] = json!("fem");
        input["study"]["stages"] = json!([
            {"kind":"relax","stage_id":"relax","entrypoint_kind":"flat_relax"},
            {"kind":"frequency_response","stage_id":"rf","entrypoint_kind":"flat_frequency_response"}
        ]);
        input["objects"] = json!([{"geometry":{
            "geometry_kind":"Difference","geometry_params":{"base":{
                "geometry_kind":"Woodpile","geometry_params":{"shell_thickness":0.0}
            }}
        }}]);
        let base = "/objects/0/geometry/geometry_params/base";
        for thickness in [0.0, 3e-9] {
            input.pointer_mut(base).unwrap()["geometry_params"]["shell_thickness"] =
                json!(thickness);
            let frozen = Segment::new(input.clone(), "relax").unwrap();
            assert_eq!(frozen.scene["objects"], input["objects"]);
            assert_eq!(frozen.stage_ids, ["relax", "rf"]);
        }
        for bad in [
            json!(-1),
            json!("text"),
            json!({"command":"text"}),
            json!([0]),
        ] {
            let mut other = input.clone();
            other.pointer_mut(base).unwrap()["geometry_params"]["shell_thickness"] = bad;
            assert!(Segment::new(other, "relax").is_err());
        }
        let mut other = input.clone();
        other.pointer_mut(base).unwrap()["geometry_kind"] = json!("Box");
        assert!(Segment::new(other, "relax").is_err());
        input.pointer_mut(base).unwrap()["geometry_params"]["shell_command"] = json!("text");
        assert!(Segment::new(input, "relax").is_err());
    }

    #[test]
    fn routes_the_compute_catalog_and_keeps_only_enabled_group_operations() {
        let mut flat = scene();
        flat["study"]["stages"] =
            json!([{"kind":"set_field"}, {"kind":"run"}, {"kind":"eigenmodes"}]);
        let ids = Segment::new(flat, "scene-stage-1").unwrap().stage_ids;
        assert_eq!(ids, vec!["scene-stage-1", "scene-stage-2"]);
        for entry in canonical_stage_catalog().compute_stages {
            let mut input = scene();
            input["study"]["stages"][0]["kind"] = json!(entry.stage_kind);
            Segment::new(input, "s").unwrap();
        }
        let mut input = scene();
        input["study"]["stages"] = json!([]);
        input["study"]["study_pipeline"] = json!({"version":"study_pipeline.v3","nodes":[
            {"node_kind":"primitive","id":"skip","stage_kind":"change_device","enabled":false},
            {"node_kind":"group","id":"g","children":[
                {"node_kind":"primitive","id":"field","stage_kind":"set_field"},
                {"node_kind":"primitive","id":"modes","stage_kind":"eigenmodes",
                    "payload":{"entrypoint_kind":"flat_eigenmodes","eigen_k_path":"G:0,0,0 X:1,0,0"}},
                {"node_kind":"primitive","id":"drive","stage_kind":"nonlinear_dispersion",
                    "payload":{"regime":"driven_frc","entrypoint_kind":"flat_nonlinear_frequency_response"}}
            ]}
        ]});
        let segment = Segment::new(input.clone(), "modes").unwrap();
        assert_eq!(segment.stage_ids, vec!["modes", "drive"]);
        let nodes = &segment.scene["study"]["study_pipeline"]["nodes"];
        assert_eq!(nodes.as_array().unwrap().len(), 3);
        assert_eq!(nodes[0]["payload"], json!({}));
        let mut bad = input.clone();
        bad["study"]["study_pipeline"]["nodes"][1]["children"][1]["payload"]["eigen_k_path"] =
            json!("/private");
        assert!(Segment::new(bad, "modes").is_err());
        input["study"]["study_pipeline"]["nodes"][0]["enabled"] = json!(true);
        assert!(Segment::new(input, "modes").is_err());
    }

    #[test]
    fn isolates_remote_input_and_checks_the_execution_profile() {
        let segment = Segment::new(scene(), "s").unwrap();
        assert_eq!(segment.execution["device"], "auto");
        assert!(!segment.scene.to_string().contains("private"));
        let binding = Binding {
            runner_id: Uuid::new_v4(),
            client_instance_id: Uuid::new_v4(),
            session_id: "A".into(),
            session_name: None,
            binding_id: Uuid::new_v4(),
            task_id: 3,
            lanes: vec!["fdm:double".into()],
            device: "cpu".into(),
            sif_sha256: "a".repeat(64),
            context_enabled: false,
        };
        assert!(segment.validate(&binding, 4).is_ok());
        assert!(segment.validate(&binding, 3).is_err());
        let mut input = scene();
        input["study"]["requested_device"] = json!("gpu");
        assert!(Segment::new(input, "s")
            .unwrap()
            .validate(&binding, 4)
            .is_err());
    }
    fn binding(device: &str, lanes: &[&str]) -> Binding {
        Binding {
            runner_id: Uuid::new_v4(),
            client_instance_id: Uuid::new_v4(),
            session_id: "A".into(),
            session_name: None,
            binding_id: Uuid::new_v4(),
            task_id: 3,
            lanes: lanes.iter().map(|lane| (*lane).to_owned()).collect(),
            device: device.into(),
            sif_sha256: "a".repeat(64),
            context_enabled: false,
        }
    }

    #[test]
    fn resolves_each_job_from_intent_and_qualified_primary_or_cpu_extension_lane() {
        let gpu = binding(
            "gpu",
            &["fdm:double", "fem:single", "cpu:fdm:double", "future:lane"],
        );
        let auto_fdm = Segment::new(scene(), "s").unwrap();
        assert_eq!(auto_fdm.resolved_device(&gpu).unwrap(), "gpu");
        assert!(auto_fdm
            .resolved_device(&binding("gpu", &["cpu:fdm:double"]))
            .is_err());

        let mut cpu_scene = scene();
        cpu_scene["study"]["requested_device"] = json!("cpu");
        let cpu_fdm = Segment::new(cpu_scene.clone(), "s").unwrap();
        assert_eq!(cpu_fdm.resolved_device(&gpu).unwrap(), "cpu");
        assert_ne!(auto_fdm.digest(), cpu_fdm.digest());
        let gpu_without_cpu_extension = binding("gpu", &["fdm:double"]);
        assert!(cpu_fdm.resolved_device(&gpu_without_cpu_extension).is_err());

        let mut cpu_single_scene = scene();
        cpu_single_scene["study"]["requested_device"] = json!("cpu");
        cpu_single_scene["study"]["requested_precision"] = json!("single");
        let cpu_single = Segment::new(cpu_single_scene, "s").unwrap();
        assert!(cpu_single
            .resolved_device(&binding("gpu", &["fdm:single", "cpu:fdm:single"]))
            .is_err());

        cpu_scene["study"]["requested_backend"] = json!("fem");
        let cpu_fem = Segment::new(cpu_scene, "s").unwrap();
        let gpu_with_cpu_fem = binding("gpu", &["fem:double", "cpu:fem:double"]);
        assert_eq!(cpu_fem.resolved_device(&gpu_with_cpu_fem).unwrap(), "cpu");

        let mut fem_single_scene = scene();
        fem_single_scene["study"]["requested_backend"] = json!("fem");
        fem_single_scene["study"]["requested_precision"] = json!("single");
        let fem_single = Segment::new(fem_single_scene, "s").unwrap();
        assert_eq!(fem_single.resolved_device(&gpu).unwrap(), "gpu");

        let cpu = binding("cpu", &["fdm:double", "future:lane"]);
        assert_eq!(auto_fdm.resolved_device(&cpu).unwrap(), "cpu");
        let mut forced_gpu_scene = scene();
        forced_gpu_scene["study"]["requested_device"] = json!("gpu");
        let forced_gpu = Segment::new(forced_gpu_scene, "s").unwrap();
        assert!(forced_gpu.resolved_device(&cpu).is_err());
        assert!(Segment::new(scene(), "s")
            .unwrap()
            .resolved_device(&binding("cpu", &["future:fdm:double"]))
            .is_err());
        assert!(Segment::new(scene(), "s")
            .unwrap()
            .resolved_device(&binding("unknown", &["fdm:double"]))
            .is_err());
    }

    #[test]
    fn preserves_safe_fem_mesh_identity_and_rejects_unsafe_paths() {
        let mut fem_scene = scene();
        fem_scene["study"]["requested_backend"] = json!("fem");
        fem_scene["study"]["fem_domain_mesh"] = json!({
            "source": "assets/domain.fullmag-mesh",
            "sha256": "a".repeat(64),
            "build_requested": false
        });
        let segment = Segment::new(fem_scene.clone(), "s").unwrap();
        assert_eq!(segment.execution["method"], "fem");
        assert_eq!(
            segment.scene["study"]["fem_domain_mesh"]["source"],
            "assets/domain.fullmag-mesh"
        );
        assert_eq!(
            segment.scene["study"]["fem_domain_mesh"]["sha256"],
            json!("a".repeat(64))
        );
        let mut changed_mesh = fem_scene.clone();
        changed_mesh["study"]["fem_domain_mesh"]["sha256"] = json!("b".repeat(64));
        assert_ne!(
            segment.digest(),
            Segment::new(changed_mesh, "s").unwrap().digest()
        );

        let mut unsafe_scene = scene();
        unsafe_scene["study"]["requested_backend"] = json!("fem");
        unsafe_scene["study"]["fem_domain_mesh"] = json!({
            "source": "/outside/domain.fullmag-mesh",
            "sha256": "a".repeat(64),
            "build_requested": false
        });
        assert!(Segment::new(unsafe_scene, "s").is_err());
    }

    #[test]
    fn forbids_host_files_and_inconsistent_pipeline_segments() {
        for key in ["source_path", "script", "file", "python", "shell"] {
            let mut input = scene();
            input["object"][key] = json!("secret");
            assert!(Segment::new(input, "s").is_err());
        }
        let mut input = scene();
        input["study"]["study_pipeline"] = json!({"version":"study_pipeline.v1",
            "nodes":[{"node_kind":"primitive","id":"different","stage_kind":"relax"}]});
        assert!(Segment::new(input, "s").is_err());
        assert!(Segment::new(scene(), "other").is_err());
    }
}
