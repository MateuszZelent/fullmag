//! Freeze the committed authoring scene. The browser never supplies code for
//! local execution. A shared runner accepts only a frozen, declarative segment.
use super::*;
use fullmag_authoring::{SceneDocument, StudyPipelineNode};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CurrentStudy {
    pub session_id: String,
    pub scene_revision: u64,
    pub request_id: Uuid,
}

fn invalid(message: impl Into<String>) -> ApiError {
    bad_request("remote_engine_study_invalid", message.into())
}

#[derive(Clone, Debug)]
struct Step {
    id: String,
    kind: String,
    label: String,
    target: EngineTarget,
}

fn steps(scene: &SceneDocument, policy: &RemoteEnginePolicy) -> Result<Vec<Step>, ApiError> {
    let mut steps = Vec::new();
    let mut ids = HashSet::new();
    let mut append = |id: &str, label: &str, kind: &str| -> Result<(), ApiError> {
        let kind = normalize_stage_kind(kind);
        if find_catalog_stage(&kind).is_none() {
            if canonical_stage_catalog()
                .pipeline_input_nodes
                .iter()
                .any(|e| e.stage_kind == kind)
            {
                return Ok(());
            }
            return Err(invalid(format!("Unsupported study operation '{kind}'.")));
        }
        if id.trim().is_empty() || !ids.insert(id.to_string()) {
            return Err(invalid("Study stages require distinct identifiers."));
        }
        steps.push(Step {
            id: id.into(),
            label: if label.trim().is_empty() {
                kind.clone()
            } else {
                label.into()
            },
            target: policy.resolve_stage_target(id, &kind, None).0,
            kind,
        });
        Ok(())
    };
    if let Some(pipeline) = &scene.study.study_pipeline {
        let mut pending = pipeline.nodes.iter().rev().collect::<Vec<_>>();
        while let Some(node) = pending.pop() {
            match node {
                StudyPipelineNode::Primitive(p) if p.enabled => {
                    let kind = serde_json::to_value(p.stage_kind)
                        .map_err(|_| invalid("Invalid stage kind."))?;
                    append(&p.id, &p.label, kind.as_str().unwrap_or(""))?;
                }
                StudyPipelineNode::Macro(m) if m.enabled => {
                    let kind = serde_json::to_value(m.macro_kind)
                        .map_err(|_| invalid("Invalid macro kind."))?;
                    append(&m.id, &m.label, kind.as_str().unwrap_or(""))?;
                }
                StudyPipelineNode::Group(g) if g.enabled => pending.extend(g.children.iter().rev()),
                StudyPipelineNode::Sweep(sweep) if sweep.enabled => {
                    return Err(ApiError::with_status_and_code(
                        StatusCode::BAD_REQUEST,
                        "remote_engine_study_sweep_requires_dag_orchestrator",
                        format!(
                            "Active parametric sweep loop '{}' requires the MicroLab Study Sweep DAG orchestrator (/v2/platform/microlab/study-sweeps/plan and /v2/platform/microlab/study-sweeps/runs).",
                            sweep.id
                        ),
                    ));
                }
                StudyPipelineNode::Primitive(_)
                | StudyPipelineNode::Macro(_)
                | StudyPipelineNode::Group(_)
                | StudyPipelineNode::Sweep(_) => {}
            }
        }
    } else {
        for (i, stage) in scene.study.stages.iter().enumerate() {
            if stage.extra.get("enabled").is_some_and(|v| v == false) {
                continue;
            }
            let fallback = format!("scene-stage-{i}");
            let id = stage
                .extra
                .get("stage_id")
                .and_then(|v| v.as_str())
                .unwrap_or(&fallback);
            let label = stage
                .extra
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or(&stage.kind);
            append(id, label, &stage.kind)?;
        }
    }
    if steps.is_empty() || steps.len() > 128 {
        return Err(invalid(
            "Choose an enabled study with 1–128 compute stages.",
        ));
    }
    Ok(steps)
}

fn segments(
    scene: &SceneDocument,
    policy: &RemoteEnginePolicy,
) -> Result<Vec<(Step, SceneDocument)>, ApiError> {
    let steps = steps(scene, policy)?;
    if steps.iter().all(|s| s.target == EngineTarget::Local) {
        return Err(invalid(
            "This study uses the local engine. Refresh Compute Engine settings.",
        ));
    }
    let mut frozen = scene.clone();
    policy.check_study_resources(scene)?;
    frozen.study.wait_for_solve = Some(false);
    frozen.study.interactive_session_requested = Some(false);
    // Only the assigned worker may choose scratch/output paths.
    frozen.study.output_storage = None;
    if steps.iter().all(|s| s.target == steps[0].target) {
        let mut first = steps[0].clone();
        if steps.len() > 1 {
            first.label = format!("Full study ({} stages)", steps.len());
        }
        return Ok(vec![(first, frozen)]);
    }

    // Only split a straight line whose entire evolving state can cross a lane
    // boundary as m_final.json. Never replay a previous stage as a substitute.
    let unsupported = || {
        invalid("This pipeline needs shared state. Run the entire study on one engine, or split a linear Relax → Run study.")
    };
    if !steps
        .iter()
        .all(|step| matches!(step.kind.as_str(), "relax" | "run"))
    {
        return Err(unsupported());
    }
    if let Some(pipeline) = &frozen.study.study_pipeline {
        if pipeline
            .nodes
            .iter()
            .any(|n| !matches!(n, StudyPipelineNode::Primitive(p) if p.enabled))
            || pipeline.nodes.len() != steps.len()
        {
            return Err(unsupported());
        }
    }
    if !frozen.study.stages.is_empty()
        && (frozen.study.stages.len() != steps.len()
            || frozen
                .study
                .stages
                .iter()
                .zip(&steps)
                .any(|(s, step)| normalize_stage_kind(&s.kind) != step.kind))
    {
        return Err(unsupported());
    }
    let mut result = Vec::new();
    let mut start = 0;
    while start < steps.len() {
        let mut end = start + 1;
        while end < steps.len() && steps[end].target == steps[start].target {
            end += 1;
        }
        let mut segment = frozen.clone();
        if let Some(pipeline) = &mut segment.study.study_pipeline {
            pipeline.nodes = pipeline.nodes[start..end].to_vec();
        }
        if !segment.study.stages.is_empty() {
            segment.study.stages = segment.study.stages[start..end].to_vec();
            if steps[start].target == EngineTarget::PcssRunner {
                // A sliced flat study keeps the original scene indices even when
                // the segment begins with a stage carrying an explicit ID.
                for (stage, step) in segment.study.stages.iter_mut().zip(&steps[start..end]) {
                    stage
                        .extra
                        .entry("stage_id".to_string())
                        .or_insert_with(|| serde_json::Value::String(step.id.clone()));
                }
            }
        }
        let mut first = steps[start].clone();
        first.label = steps[start..end]
            .iter()
            .map(|s| s.label.as_str())
            .collect::<Vec<_>>()
            .join(" → ");
        result.push((first, segment));
        start = end;
    }
    Ok(result)
}

// Each MPI invocation materializes exactly one Run. Its successor receives the
// verified final magnetization through the runtime handoff, never an authored
// file or a replay of earlier stages.
fn mpi_linear_error() -> ApiError {
    invalid("CPU MPI requires a linear sequence of supported Run stages without groups, sweeps, actions, overrides or manual state inputs.")
}

fn empty_mpi_value(value: &serde_json::Value) -> bool {
    value.is_null()
        || value.as_str().is_some_and(str::is_empty)
        || value.as_array().is_some_and(Vec::is_empty)
        || value.as_object().is_some_and(|o| o.is_empty())
}

fn check_mpi_run_payload(
    payload: &std::collections::BTreeMap<String, serde_json::Value>,
    id: &str,
) -> Result<(), ApiError> {
    for (key, value) in payload {
        let valid = match key.as_str() {
            "kind" => value == "run",
            "stage_id" | "id" => value == id,
            "entrypoint_kind" => value == "flat_run",
            "enabled" => value.is_boolean(),
            "label" | "integrator" => value.is_string(),
            "fixed_timestep" | "adaptive_timestep" | "until_seconds" => true,
            // A disabled or empty sampling policy adds no output requests.
            "sampling" => {
                value.is_null()
                    || value.as_object().is_some_and(|o| {
                        o.len() == 1
                            && o.get("outputs")
                                .is_some_and(|v| v.as_array().is_some_and(Vec::is_empty))
                    })
            }
            "interactive_session_requested" | "wait_for_solve" => value == false,
            // The Python exporter emits these unset fields for a Run.
            "algorithm" | "relax_algorithm" | "torque_tolerance" | "energy_tolerance"
            | "max_steps" | "demag_interval_s" | "spin_wave_response" => {
                empty_mpi_value(value)
            }
            _ => false,
        };
        if !valid {
            return Err(mpi_linear_error());
        }
    }
    Ok(())
}

fn check_mpi_flat_stage(
    stage: &fullmag_authoring::SceneStudyStageState,
    id: &str,
) -> Result<(), ApiError> {
    if normalize_stage_kind(&stage.kind) != "run" || stage.entrypoint_kind != "flat_run" {
        return Err(mpi_linear_error());
    }
    // Reject typed fields belonging to other stage kinds instead of dropping
    // them while constructing the one-stage document.
    let mut remainder = stage.clone();
    remainder.kind.clear();
    remainder.entrypoint_kind.clear();
    remainder.integrator.clear();
    remainder.fixed_timestep = Default::default();
    remainder.adaptive_timestep = None;
    remainder.until_seconds = Default::default();
    remainder.extra.clear();
    if remainder != Default::default() {
        return Err(mpi_linear_error());
    }
    check_mpi_run_payload(&stage.extra, id)
}

fn same_mpi_control(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    fn number(v: &serde_json::Value) -> Option<f64> {
        v.as_f64()
            .or_else(|| v.as_str()?.parse().ok())
            .filter(|n: &f64| n.is_finite())
    }
    match (number(a), number(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

fn mpi_segments(
    scene: &SceneDocument,
    policy: &RemoteEnginePolicy,
) -> Result<Vec<(Step, SceneDocument)>, ApiError> {
    policy.require_study_mpi(EngineTarget::PcssPerCompute)?;
    policy.check_study_resources(scene)?;
    if !matches!(scene.study.requested_backend.as_str(), "fem" | "fdm")
        || scene.study.requested_precision != "double"
        || scene.study.requested_mode != "strict"
        || scene.study.parallel_execution != Default::default()
        || scene.study.table_autosave.is_some()
    {
        return Err(mpi_linear_error());
    }

    let mut result = Vec::new();
    let mut ids = HashSet::new();
    let mut add = |id: &str, label: &str, mut segment: SceneDocument| -> Result<(), ApiError> {
        if !mpi_study::valid_stage_id(id)
            || policy.resolve_stage_target(id, "run", None).0 != EngineTarget::PcssPerCompute
        {
            return Err(mpi_linear_error());
        }
        segment.study.wait_for_solve = Some(false);
        segment.study.interactive_session_requested = Some(false);
        segment.study.output_storage = None;
        result.push((
            Step {
                id: id.into(),
                kind: "run".into(),
                label: if label.trim().is_empty() {
                    "Run".into()
                } else {
                    label.into()
                },
                target: EngineTarget::PcssPerCompute,
            },
            segment,
        ));
        Ok(())
    };

    if let Some(pipeline) = &scene.study.study_pipeline {
        if pipeline.nodes.len() > 128 {
            return Err(mpi_linear_error());
        }
        // A flat shadow must agree with the authoritative pipeline. Otherwise
        // slicing it could change which physics the materializer sees.
        if !scene.study.stages.is_empty() && scene.study.stages.len() != pipeline.nodes.len() {
            return Err(mpi_linear_error());
        }
        for (index, node) in pipeline.nodes.iter().enumerate() {
            let StudyPipelineNode::Primitive(p) = node else {
                return Err(mpi_linear_error());
            };
            if p.stage_kind != fullmag_authoring::StudyPrimitiveStageKind::Run
                || !mpi_study::valid_stage_id(&p.id)
                || !ids.insert(p.id.clone())
            {
                return Err(mpi_linear_error());
            }
            check_mpi_run_payload(&p.payload, &p.id)?;
            if p.payload
                .get("enabled")
                .is_some_and(|v| v.as_bool() != Some(true))
            {
                return Err(mpi_linear_error());
            }
            if let Some(flat) = scene.study.stages.get(index) {
                if flat
                    .extra
                    .get("stage_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(p.id.as_str())
                    || flat
                        .extra
                        .get("enabled")
                        .is_some_and(|v| v.as_bool() != Some(p.enabled))
                {
                    return Err(mpi_linear_error());
                }
                check_mpi_flat_stage(flat, &p.id)?;
                let flat = serde_json::to_value(flat).map_err(|_| mpi_linear_error())?;
                for key in [
                    "integrator",
                    "fixed_timestep",
                    "adaptive_timestep",
                    "until_seconds",
                ] {
                    if let Some(value) = flat.get(key).filter(|v| !empty_mpi_value(v)) {
                        if !p
                            .payload
                            .get(key)
                            .is_some_and(|v| same_mpi_control(value, v))
                        {
                            return Err(mpi_linear_error());
                        }
                    }
                }
            }
            if !p.enabled {
                continue;
            }
            let mut segment = scene.clone();
            let nodes = &mut segment.study.study_pipeline.as_mut().unwrap().nodes;
            nodes.truncate(0);
            let mut primitive = p.clone();
            primitive
                .payload
                .entry("kind".into())
                .or_insert_with(|| "run".into());
            primitive
                .payload
                .entry("entrypoint_kind".into())
                .or_insert_with(|| "flat_run".into());
            primitive
                .payload
                .entry("stage_id".into())
                .or_insert_with(|| p.id.clone().into());
            nodes.push(StudyPipelineNode::Primitive(primitive));
            if !segment.study.stages.is_empty() {
                segment.study.stages = vec![segment.study.stages[index].clone()];
            }
            add(&p.id, &p.label, segment)?;
        }
    } else {
        if scene.study.stages.len() > 128 {
            return Err(mpi_linear_error());
        }
        for (index, stage) in scene.study.stages.iter().enumerate() {
            let fallback = format!("scene-stage-{index}");
            let id = stage
                .extra
                .get("stage_id")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(&fallback);
            if !ids.insert(id.to_string()) {
                return Err(mpi_linear_error());
            }
            check_mpi_flat_stage(stage, id)?;
            if stage.extra.get("enabled").is_some_and(|v| !v.is_boolean()) {
                return Err(mpi_linear_error());
            }
            if stage
                .extra
                .get("enabled")
                .and_then(serde_json::Value::as_bool)
                == Some(false)
            {
                continue;
            }
            let mut segment = scene.clone();
            let mut frozen = stage.clone();
            frozen.extra.insert("stage_id".into(), id.into());
            segment.study.stages = vec![frozen];
            let label = stage
                .extra
                .get("label")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Run");
            add(id, label, segment)?;
        }
    }
    if result.is_empty()
        || result.len() > 128
        || (result.len() > 1 && scene.study.initial_state.is_some())
    {
        return Err(mpi_linear_error());
    }
    Ok(result)
}

pub(super) async fn capture(
    app: &crate::AppState,
    study: &CurrentStudy,
    policy: RemoteEnginePolicy,
) -> Result<Vec<HybridStageRunInput>, ApiError> {
    let stale = || {
        ApiError::conflict_with_code(
            "remote_engine_stale_study",
            "The study changed. Refresh before computing.",
        )
    };
    let session = app.get_live_session(&study.session_id).ok_or_else(stale)?;
    let bound = app.with_live_session(Arc::clone(&session));
    let context = crate::capture_current_live_read_context(&bound).await?;
    if context.session_id != study.session_id {
        return Err(stale());
    }
    let scene =
        crate::get_or_load_current_live_scene_document_for_context(&bound, &context).await?;
    if scene.revision != study.scene_revision {
        return Err(stale());
    }
    let repo = app.repo_root.clone();
    let workspace = app.current_workspace_root.clone();
    let mesh_root = {
        let current = bound.current_live_state.read().await;
        let snapshot = current.as_ref().ok_or_else(stale)?;
        let epoch = bound
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire);
        crate::ensure_current_live_request_context(snapshot, &context, epoch)?;
        let folder = crate::router_v2::handlers::fs::snapshot_session_dir(snapshot);
        crate::imported_geometry_sources::script_asset_root(
            &snapshot.session.script_path,
            folder.as_deref().unwrap_or(&workspace),
        )
    };
    let stages =
        tokio::task::spawn_blocking(move || export(&repo, &workspace, &mesh_root, &scene, &policy))
            .await
            .map_err(|_| ApiError::internal("Study export was interrupted"))??;
    if !app
        .get_live_session(&study.session_id)
        .is_some_and(|live| Arc::ptr_eq(&live, &session))
        || crate::get_or_load_current_live_scene_document_for_context(&bound, &context)
            .await?
            .revision
            != study.scene_revision
    {
        return Err(stale());
    }
    Ok(stages)
}

pub(super) fn export(
    repo: &Path,
    workspace: &Path,
    mesh_root: &Path,
    scene: &SceneDocument,
    policy: &RemoteEnginePolicy,
) -> Result<Vec<HybridStageRunInput>, ApiError> {
    let mut capture = shared::MeshCapture::default();
    let segments = if policy.pcss_defaults.cpu_mpi.is_some() {
        mpi_segments(scene, policy)?
    } else {
        segments(scene, policy)?
    };
    segments
        .into_iter()
        .map(|(step, scene)| {
            let mut mpi_scene = None;
            let (script_source, scene, mesh_bytes) = if policy.pcss_defaults.cpu_mpi.is_some() {
                let value = serde_json::to_value(&scene)
                    .map_err(|_| invalid("Cannot freeze the study for CPU MPI."))?;
                let (value, inputs) = shared::freeze_mpi_scene(mesh_root, value, &step.id)?;
                mpi_scene = Some(mpi_study::Scene { value, inputs });
                (String::new(), None, Vec::new())
            } else if step.target == EngineTarget::PcssRunner {
                let value = serde_json::to_value(&scene)
                    .map_err(|_| invalid("Cannot freeze the study for the shared runner."))?;
                let (segment, bytes) = capture.freeze(mesh_root, value, &step.id)?;
                (String::new(), Some(segment), bytes)
            } else {
                if step.target.is_remote() && (scene.study.mesh_defaults.source.is_some()
                    || scene.study.shared_domain_mesh.source.is_some())
                {
                    return Err(invalid(
                        "This engine cannot transfer a default FEM mesh. Use a compatible shared runner.",
                    ));
                }
                let generated =
                    crate::script::render_accepted_scene_source_bounded(repo, workspace, &scene)?;
                let source = fs::read_to_string(&generated.path)
                    .map_err(|_| invalid("Cannot read the canonical study script."))?;
                if sha256_hex(source.as_bytes()) != generated.source_sha256 {
                    return Err(invalid("The canonical study script changed during export."));
                }
                (source, None, Vec::new())
            };
            Ok(HybridStageRunInput {
                scene,
                mpi_scene,
                mesh_bytes,
                stage_id: step.id,
                label: step.label,
                stage_kind: step.kind,
                target_override: Some(step.target),
                script_source,
                max_workers: None,
                input_assets: vec![],
                shards: vec![],
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_authoring::{
        ModalFieldRetentionPolicy, PrimitiveStageNode, StudyPipelineDocument,
        StudyPrimitiveStageKind, SweepAxisGenerator, SweepAxisSpec, SweepCombinator,
        SweepInitialStateSeed, SweepLoopNode, SweepStatePolicy, STUDY_PIPELINE_VERSION_V3,
    };
    use std::collections::BTreeMap;

    fn mpi_test_policy() -> RemoteEnginePolicy {
        let mut policy = RemoteEnginePolicy::default();
        policy.pcss_defaults.partition = Partition::Standard;
        policy.pcss_defaults.requested_device = RequestedDevice::Cpu;
        policy.pcss_defaults.num_cpus = 24;
        policy.pcss_defaults.memory_gb = 64;
        policy.pcss_defaults.cpu_mpi = Some(CpuMpiDefaults {
            nodes: 2,
            ranks_per_node: 1,
            fabric: super::super::mpi_policy::CpuMpiFabric::InfinibandRequired,
            mode: None,
        });
        policy
            .stage_kind_routes
            .insert("run".into(), EngineTarget::PcssPerCompute);
        policy
    }

    fn mpi_test_scene() -> SceneDocument {
        serde_json::from_value(serde_json::json!({
            "revision": 7,
            "study": {
                "requested_backend": "fem",
                "requested_device": "cpu",
                "requested_precision": "double",
                "requested_mode": "strict",
                "study_pipeline": {
                    "version": "study_pipeline.v3",
                    "nodes": [
                        {"node_kind": "primitive", "id": "pulse", "label": "Pulse",
                         "stage_kind": "run", "payload": {"until_seconds": 1e-12,
                         "wait_for_solve": false, "interactive_session_requested": false,
                         "sampling": {"outputs": []}, "demag_interval_s": ""}},
                        {"node_kind": "primitive", "id": "decay", "label": "Decay",
                         "stage_kind": "run", "payload": {"until_seconds": 2e-12}}
                    ]
                }
            }
        }))
        .unwrap()
    }

    #[test]
    fn mpi_segments_preserve_order_and_stage_configuration() {
        let scene = mpi_test_scene();
        let policy = mpi_test_policy();
        let segments = mpi_segments(&scene, &policy).unwrap();
        assert_eq!(segments.len(), 2);
        for (index, (step, segment)) in segments.iter().enumerate() {
            let (id, duration) = [("pulse", 1e-12), ("decay", 2e-12)][index];
            assert_eq!(step.id, id);
            assert_eq!(step.kind, "run");
            assert_eq!(step.target, EngineTarget::PcssPerCompute);
            assert_eq!(segment.revision, scene.revision);
            let nodes = &segment.study.study_pipeline.as_ref().unwrap().nodes;
            assert_eq!(nodes.len(), 1);
            let StudyPipelineNode::Primitive(node) = &nodes[0] else {
                panic!("expected Run")
            };
            assert_eq!(node.id, id);
            assert_eq!(node.payload["until_seconds"], serde_json::json!(duration));
            assert_eq!(node.payload["stage_id"], id);
            assert_eq!(node.payload["entrypoint_kind"], "flat_run");
            assert!(segment.study.initial_state.is_none());
        }

        let flat: SceneDocument = serde_json::from_value(serde_json::json!({
            "revision": 7,
            "study": {"requested_backend": "fdm", "requested_device": "cpu",
                "stages": [
                    {"kind": "run", "entrypoint_kind": "flat_run", "until_seconds": 1e-12},
                    {"kind": "run", "entrypoint_kind": "flat_run", "until_seconds": 2e-12,
                     "stage_id": "decay"}
                ]}
        }))
        .unwrap();
        let segments = mpi_segments(&flat, &policy).unwrap();
        assert_eq!(segments[0].0.id, "scene-stage-0");
        assert_eq!(segments[1].0.id, "decay");
        assert_eq!(segments[0].1.study.stages.len(), 1);
        assert_eq!(segments[1].1.study.stages.len(), 1);
        assert_eq!(
            segments[0].1.study.stages[0].extra["stage_id"],
            "scene-stage-0"
        );
    }

    #[test]
    fn mpi_segments_reject_unsafe_or_ambiguous_studies() {
        let policy = mpi_test_policy();
        let source = serde_json::to_value(mpi_test_scene()).unwrap();
        let reject = |value: serde_json::Value| {
            let scene: SceneDocument = serde_json::from_value(value).unwrap();
            assert!(mpi_segments(&scene, &policy).is_err());
        };
        for node in [
            serde_json::json!({"node_kind": "group", "id": "group", "label": "Group", "children": []}),
            serde_json::json!({"node_kind": "macro", "id": "macro", "label": "Macro", "macro_kind": "relax_run"}),
            serde_json::json!({"node_kind": "sweep", "id": "sweep", "label": "Sweep", "axes": [],
                "state_policy": {"kind": "independent"}, "children": []}),
            serde_json::json!({"node_kind": "primitive", "id": "relax", "label": "Relax", "stage_kind": "relax"}),
            serde_json::json!({"node_kind": "primitive", "id": "field", "label": "Field", "stage_kind": "set_field"}),
        ] {
            let mut value = source.clone();
            value["study"]["study_pipeline"]["nodes"]
                .as_array_mut()
                .unwrap()
                .push(node);
            reject(value);
        }
        for (key, payload) in [
            ("interactive_session_requested", serde_json::json!(true)),
            ("wait_for_solve", serde_json::json!(true)),
            ("initial_state_ref", serde_json::json!("old")),
            (
                "initial_state",
                serde_json::json!({"kind": "authored_initial_state"}),
            ),
            (
                "initial_state_overlay",
                serde_json::json!({"kind": "override"}),
            ),
            (
                "magnetization_assignments",
                serde_json::json!({"assignments": []}),
            ),
            ("inputs", serde_json::json!([{"port_id": "m"}])),
            ("autosave", serde_json::json!({"enabled": true})),
            (
                "parallel_execution",
                serde_json::json!({"mode": "adaptive"}),
            ),
        ] {
            let mut value = source.clone();
            value["study"]["study_pipeline"]["nodes"][1]["payload"][key] = payload;
            reject(value);
        }
        let mut duplicate = source.clone();
        duplicate["study"]["study_pipeline"]["nodes"][1]["id"] = serde_json::json!("pulse");
        reject(duplicate);
        let mut initial = source.clone();
        initial["study"]["initial_state"] =
            serde_json::json!({"source_path": "old.zarr", "format": "zarr"});
        reject(initial);
        let mut parallel = source.clone();
        parallel["study"]["parallel_execution"] = serde_json::json!({"mode": "adaptive"});
        reject(parallel);
        let mut conflicting = source;
        conflicting["study"]["stages"] = serde_json::json!([
            {"kind": "run", "entrypoint_kind": "flat_run", "stage_id": "pulse", "until_seconds": 9e-12},
            {"kind": "run", "entrypoint_kind": "flat_run", "stage_id": "decay", "until_seconds": 2e-12}
        ]);
        reject(conflicting);
    }

    #[test]
    fn active_sweep_loop_in_scene_fails_closed_to_study_dag_orchestrator() {
        let mut scene: SceneDocument =
            serde_json::from_value(serde_json::json!({"revision": 1})).unwrap();
        let generator = SweepAxisGenerator::Linspace {
            start_si: 0.0,
            stop_si: 1000.0,
            count: 3,
        };
        let values_si = generator.expand_values_si().unwrap();
        let sweep = SweepLoopNode {
            id: "sweep_bias".to_string(),
            label: "Bias Sweep".to_string(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![SweepAxisSpec {
                name: "B_ext_x".to_string(),
                target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
                expression: None,
                generator,
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si,
            }],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::Independent {
                seed: SweepInitialStateSeed::AuthoredInitialState,
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "relax".to_string(),
                label: "Relax".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Relax,
                payload: BTreeMap::new(),
            })],
        };
        scene.study.study_pipeline = Some(StudyPipelineDocument {
            version: STUDY_PIPELINE_VERSION_V3.to_string(),
            nodes: vec![StudyPipelineNode::Sweep(sweep)],
        });

        let policy = RemoteEnginePolicy::default();
        let err = steps(&scene, &policy)
            .expect_err("enabled SweepLoopNode must not be silently ignored by remote_engine");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            err.code.as_deref(),
            Some("remote_engine_study_sweep_requires_dag_orchestrator")
        );
    }

    #[test]
    fn group_containing_active_sweep_loop_fails_closed_while_disabled_sweep_is_skipped() {
        use fullmag_authoring::StageGroupNode;

        let generator = SweepAxisGenerator::Linspace {
            start_si: 0.0,
            stop_si: 1000.0,
            count: 2,
        };
        let values_si = generator.expand_values_si().unwrap();
        let make_sweep = |id: &str, enabled: bool| SweepLoopNode {
            id: id.to_string(),
            label: id.to_string(),
            enabled,
            notes: None,
            source: None,
            axes: vec![SweepAxisSpec {
                name: "B_ext_x".to_string(),
                target_path: "interactions.zeeman.field_a_per_m[0]".to_string(),
                expression: None,
                generator: generator.clone(),
                si_unit: "A/m".to_string(),
                display_unit: Some("T".to_string()),
                values_si: values_si.clone(),
            }],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::Independent {
                seed: SweepInitialStateSeed::AuthoredInitialState,
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "relax".to_string(),
                label: "Relax".to_string(),
                enabled: true,
                notes: None,
                source: None,
                stage_kind: StudyPrimitiveStageKind::Relax,
                payload: BTreeMap::new(),
            })],
        };

        // 1. Enabled Group containing an enabled SweepLoopNode must fail closed.
        let mut scene_grouped: SceneDocument =
            serde_json::from_value(serde_json::json!({"revision": 1})).unwrap();
        scene_grouped.study.study_pipeline = Some(StudyPipelineDocument {
            version: STUDY_PIPELINE_VERSION_V3.to_string(),
            nodes: vec![StudyPipelineNode::Group(StageGroupNode {
                id: "grp_outer".to_string(),
                label: "Outer Group".to_string(),
                enabled: true,
                notes: None,
                source: None,
                collapsed: false,
                children: vec![StudyPipelineNode::Sweep(make_sweep("nested_sweep", true))],
            })],
        });
        let policy = RemoteEnginePolicy::default();
        let err = steps(&scene_grouped, &policy)
            .expect_err("enabled Group wrapping enabled SweepLoopNode must fail closed");
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        assert_eq!(
            err.code.as_deref(),
            Some("remote_engine_study_sweep_requires_dag_orchestrator")
        );

        // 2. Disabled SweepLoopNode inside a Group alongside an enabled Primitive stage is skipped.
        let mut scene_disabled: SceneDocument =
            serde_json::from_value(serde_json::json!({"revision": 1})).unwrap();
        scene_disabled.study.study_pipeline = Some(StudyPipelineDocument {
            version: STUDY_PIPELINE_VERSION_V3.to_string(),
            nodes: vec![StudyPipelineNode::Group(StageGroupNode {
                id: "grp_disabled_sweep".to_string(),
                label: "Group with disabled sweep".to_string(),
                enabled: true,
                notes: None,
                source: None,
                collapsed: false,
                children: vec![
                    StudyPipelineNode::Sweep(make_sweep("disabled_sweep", false)),
                    StudyPipelineNode::Primitive(PrimitiveStageNode {
                        id: "relax_main".to_string(),
                        label: "Relax".to_string(),
                        enabled: true,
                        notes: None,
                        source: None,
                        stage_kind: StudyPrimitiveStageKind::Relax,
                        payload: BTreeMap::new(),
                    }),
                ],
            })],
        });
        let resolved = steps(&scene_disabled, &policy)
            .expect("disabled SweepLoopNode should be skipped cleanly");
        assert_eq!(resolved.len(), 1);
        assert_eq!(resolved[0].id, "relax_main");
    }
}
