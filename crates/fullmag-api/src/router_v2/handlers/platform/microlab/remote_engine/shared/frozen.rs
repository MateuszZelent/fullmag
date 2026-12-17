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
    pub(super) scene: Value,
    pub(super) stage_ids: Vec<String>,
    pub(super) execution: Value,
}

fn linear() -> ApiError {
    invalid("Shared runners support a self-contained, enabled sequence of Relax and Run stages. Remove groups and external resources.")
}

fn inspect(value: &Value, depth: usize) -> Result<(), ApiError> {
    if depth >= 48 {
        return Err(linear());
    }
    match value {
        Value::Object(object) => {
            for (key, value) in object {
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
                inspect(value, depth + 1)?;
            }
        }
        Value::Array(values) => {
            for value in values {
                inspect(value, depth + 1)?;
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

fn scrub_stage(stage: &mut Value, id: &str, kind: &str, intent: &Value) -> Result<(), ApiError> {
    if !matches!(kind, "run" | "relax")
        || !safe_id(id)
        || stage.get("enabled").is_some_and(|v| v != true)
        || stage.get("children").is_some()
        || stage.get("kind").is_some_and(|v| v != kind)
        || stage.get("stage_id").is_some_and(|v| v != id)
        || stage
            .get("entrypoint_kind")
            .is_some_and(|v| v != kind && v != &format!("flat_{kind}"))
        || ["stages", "study_pipeline", "shared_domain_mesh_source"]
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
            || !study["shared_domain_mesh_source"].is_null()
        {
            return Err(invalid(
                "Use strict execution with an explicit method and precision on the shared runner.",
            ));
        }
        let mut pipeline = Vec::new();
        if !study["study_pipeline"].is_null() {
            if study["study_pipeline"]["version"] != "study_pipeline.v1" {
                return Err(linear());
            }
            for node in study["study_pipeline"]["nodes"]
                .as_array_mut()
                .ok_or_else(linear)?
            {
                if !matches!(node["node_kind"].as_str(), Some("primitive" | "stage")) {
                    return Err(linear());
                }
                let id = node["id"].as_str().ok_or_else(linear)?.to_owned();
                let kind = node["stage_kind"].as_str().ok_or_else(linear)?.to_owned();
                scrub_stage(node, &id, &kind, &execution)?;
                if let Some(payload) = node.get_mut("payload") {
                    scrub_stage(payload, &id, &kind, &execution)?;
                }
                pipeline.push((id, kind));
            }
            if pipeline.is_empty() {
                return Err(linear());
            }
        }
        let mut flat = Vec::new();
        if let Some(stages) = study.get_mut("stages") {
            for (i, stage) in stages
                .as_array_mut()
                .ok_or_else(linear)?
                .iter_mut()
                .enumerate()
            {
                let default = first
                    .strip_prefix("scene-stage-")
                    .and_then(|v| v.parse::<usize>().ok())
                    .and_then(|base| base.checked_add(i))
                    .unwrap_or(i);
                let id = stage["stage_id"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| pipeline.get(i).map(|p| p.0.clone()))
                    .unwrap_or_else(|| format!("scene-stage-{default}"));
                let kind = stage["kind"].as_str().ok_or_else(linear)?.to_owned();
                scrub_stage(stage, &id, &kind, &execution)?;
                stage["stage_id"] = json!(id);
                flat.push((id, kind));
            }
        }
        if !pipeline.is_empty() && !flat.is_empty() && pipeline != flat {
            return Err(linear());
        }
        let stage_ids: Vec<_> = if pipeline.is_empty() { flat } else { pipeline }
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        if stage_ids.first().map(String::as_str) != Some(first)
            || stage_ids.len() > 128
            || stage_ids.iter().collect::<HashSet<_>>().len() != stage_ids.len()
        {
            return Err(linear());
        }
        inspect(&scene, 0)?;
        if serde_json::to_vec(&scene).map_err(|_| linear())?.len() > 2 * 1024 * 1024 {
            return Err(invalid(
                "The shared runner accepts inline scenes up to 2 MiB.",
            ));
        }
        Ok(Self {
            scene,
            stage_ids,
            execution,
        })
    }

    pub(in super::super) fn digest(&self) -> String {
        sha256_hex(self.scene.to_string().as_bytes())
    }

    pub(super) fn validate(&self, binding: &Binding, revision: u64) -> Result<(), ApiError> {
        let method = self.execution["method"].as_str().ok_or_else(linear)?;
        let precision = self.execution["precision"].as_str().ok_or_else(linear)?;
        let requested = self.execution["device"].as_str().ok_or_else(linear)?;
        if self.scene["revision"] != revision || self.scene["version"] != "scene.v2" {
            return Err(linear());
        }
        if requested != "auto" && requested != binding.device {
            return Err(invalid(format!("This study requests {requested}. Choose a matching runner or update the study’s device.")));
        }
        if !binding.lanes.contains(&format!("{method}:{precision}")) {
            return Err(invalid(format!(
                "The selected image is not qualified for {method} {precision} on {}.",
                binding.device
            )));
        }
        Ok(())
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
    fn isolates_remote_input_and_checks_the_execution_profile() {
        let segment = Segment::new(scene(), "s").unwrap();
        assert_eq!(segment.execution["device"], "auto");
        assert!(!segment.scene.to_string().contains("private"));
        let binding = Binding {
            runner_id: Uuid::new_v4(),
            client_instance_id: Uuid::new_v4(),
            session_id: "A".into(),
            binding_id: Uuid::new_v4(),
            task_id: 3,
            lanes: vec!["fdm:double".into()],
            device: "cpu".into(),
            sif_sha256: "a".repeat(64),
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
