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
    if policy.pcss_defaults.cpu_mpi.is_some() {
        policy.require_study_mpi(EngineTarget::PcssPerCompute)?;
        if !matches!(scene.study.requested_backend.as_str(), "fem" | "fdm")
            || scene.study.requested_precision != "double"
            || scene.study.requested_mode != "strict"
        {
            return Err(invalid("Select FEM or FDM with double precision and strict mode for CPU MPI."));
        }
        let steps = steps(scene, policy)?;
        if steps.len() != 1 || steps[0].kind != "run" || steps[0].target != EngineTarget::PcssPerCompute {
            return Err(invalid("CPU MPI currently requires one Run stage routed to PCSS Per Compute."));
        }
        if !mpi_study::valid_stage_id(&steps[0].id) {
            return Err(invalid("The CPU MPI stage ID must contain only letters, digits, dots, underscores or hyphens."));
        }
    }
    segments(scene, policy)?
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
