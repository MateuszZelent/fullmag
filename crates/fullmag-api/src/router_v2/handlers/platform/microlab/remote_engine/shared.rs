//! A runner belongs to one MicroLab account and may have a PCSS project. Local live
//! sessions have independent bindings, snapshots and verified output roots.
use super::super::runners::{invalid_reply, Client};
use super::*;
use serde_json::{json, Value};

mod binding;
mod delivery;
mod frozen;
mod journal;
mod mesh;
pub(super) use mesh::MeshCapture;
#[cfg(unix)]
pub(super) use delivery::{publish_mpi_store, read_beneath};

/// Freeze model-relative FEM inputs using the same bounded, no-follow reader
/// as a shared runner. The caller stages these bytes into a private directory.
pub(super) fn freeze_mpi_scene(
    root: &Path,
    scene: Value,
    first: &str,
) -> Result<(Value, Vec<(String, Arc<Vec<u8>>)>), ApiError> {
    let (segment, bytes) = MeshCapture::default().freeze(root, scene, first)?;
    if segment.meshes.len() != bytes.len() {
        return Err(invalid("Invalid captured MPI mesh."));
    }
    let inputs = segment.meshes.iter().zip(bytes).map(|(mesh, data)| {
        if data.len() as u64 != mesh.size || sha256_hex(&data) != mesh.sha256 {
            return Err(invalid("Captured MPI mesh changed."));
        }
        Ok((mesh.name.clone(), data))
    }).collect::<Result<Vec<_>, ApiError>>()?;
    Ok((segment.scene, inputs))
}
mod submit;

pub(super) use binding::{validate_policy, State};
pub(super) use frozen::Segment;
pub(super) use journal::{initialize, record, restore_runs, save, SavedRunRef};

fn invalid(message: impl Into<String>) -> ApiError {
    bad_request("remote_engine_shared_runner", message.into())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Binding {
    runner_id: Uuid,
    binding_id: Uuid,
    client_instance_id: Uuid,
    session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_name: Option<String>,
    task_id: u64,
    lanes: Vec<String>,
    device: String,
    sif_sha256: String,
    #[serde(default)]
    context_enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Previous {
    execution_id: Uuid,
    path: PathBuf,
    sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pending {
    index: usize,
    request_id: Uuid,
    ack_id: Uuid,
    input: Value,
    receipt: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Run {
    binding: Binding,
    run_id: Uuid,
    previous: Option<Previous>,
    pending: Mutex<Option<Pending>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum StopOutcome {
    Stopped,
    DeliveryPending,
}

pub(super) fn unconfirmed(entry: &HybridRunEntry) -> bool {
    entry
        .shared
        .as_ref()
        .is_some_and(|run| run.pending.lock().map(|p| p.is_some()).unwrap_or(true))
}

impl Run {
    pub(super) fn prepare(
        guard: &CoordinatorInner,
        policy: &RemoteEnginePolicy,
        req: &CreateHybridRunRequest,
        owner: i64,
        stages: &[ResolvedHybridStage],
        session_name: Option<String>,
    ) -> Result<Self, ApiError> {
        let study = req
            .current_study
            .as_ref()
            .ok_or_else(|| invalid("Select a committed study."))?;
        let mut binding = guard.shared.binding(owner, &study.session_id, policy)?;
        if session_name.is_some() {
            binding.session_name = session_name;
        }
        if req.reservation_id.is_some()
            || req
                .project_id
                .is_some_and(|p| Some(p) != policy.pcss_defaults.project_id)
            || !stages
                .iter()
                .any(|st| st.resolved_target == EngineTarget::PcssRunner)
        {
            return Err(invalid(
                "Apply the runner for this session and its original PCSS project.",
            ));
        }
        for stage in stages {
            if let Some(segment) = &stage.scene {
                segment.validate(&binding, study.scene_revision)?;
            }
        }
        let previous = if let Some(id) = policy.continue_run_id {
            if stages
                .first()
                .is_none_or(|s| s.resolved_target != EngineTarget::PcssRunner)
            {
                return Err(invalid(
                    "Route the first segment to this runner to continue a previous result.",
                ));
            }
            Some(continuation(guard, owner, &binding, id)?)
        } else {
            None
        };
        Ok(Self {
            binding,
            run_id: study.request_id,
            previous,
            pending: Mutex::new(None),
        })
    }
}

// Fullmag never resumes from “whatever ran last” on the worker. Pin the exact
// local result, its owner and its final state before admitting the next run.
fn continuation(
    guard: &CoordinatorInner,
    owner: i64,
    binding: &Binding,
    id: Uuid,
) -> Result<Previous, ApiError> {
    let unavailable = || invalid("Choose a completed result from this session and runner.");
    let prior = guard
        .runs
        .get(&id.to_string())
        .filter(|prior| {
            prior.owner_id == owner
                && prior.policy.runner_id == Some(binding.runner_id)
                && prior
                    .study_identity
                    .as_ref()
                    .is_some_and(|(sid, _)| sid == &binding.session_id)
        })
        .ok_or_else(unavailable)?;
    let inner = prior.inner.lock().map_err(|_| coordinator_unavailable())?;
    if inner.status != HybridRunStatus::Completed || inner.recovery.is_some() {
        return Err(unavailable());
    }
    let stage = inner
        .stages
        .last()
        .filter(|s| s.status == HybridStageStatus::Completed)
        .ok_or_else(unavailable)?;
    let file = execution::final_magnetization(&stage.output_files).map_err(invalid)?;
    let directory = Path::new(stage.checkpoint_path.as_ref().ok_or_else(unavailable)?)
        .parent()
        .ok_or_else(unavailable)?;
    if !directory.starts_with(&prior.output_directory) {
        return Err(unavailable());
    }
    let execution_id = if stage.resolved_target == EngineTarget::PcssRunner {
        stage
            .resolved_execution
            .as_ref()
            .and_then(|v| v["execution_id"].as_str())
            .and_then(|s| s.parse().ok())
            .ok_or_else(unavailable)?
    } else {
        id
    };
    Ok(Previous {
        execution_id,
        path: directory.join(&file.path),
        sha256: file.sha256.clone().ok_or_else(unavailable)?,
    })
}

// A continuation is one-shot. Its saved policy remains the authority for
// replays even after the active policy has consumed continue_run_id.
fn replay_policy_matches(
    existing: &RemoteEnginePolicy,
    requested: &RemoteEnginePolicy,
    binding: &Binding,
) -> bool {
    if existing.runner_id != Some(binding.runner_id)
        || requested.runner_id != Some(binding.runner_id)
    {
        return false;
    }
    let mut existing = existing.clone();
    let mut requested = requested.clone();
    for policy in [&mut existing, &mut requested] {
        if policy.pcss_defaults.requested_device.as_str() == binding.device.as_str() {
            policy.pcss_defaults.requested_device = RequestedDevice::Auto;
        }
    }
    existing == requested
}

pub(super) fn replay(
    guard: &CoordinatorInner,
    request: &CreateHybridRunRequest,
    owner: i64,
) -> Result<Option<HybridRunDetail>, ApiError> {
    let Some(study) = &request.current_study else {
        return Ok(None);
    };
    let Some(existing) = guard
        .runs
        .get(&study.request_id.to_string())
        .filter(|e| e.shared.is_some())
    else {
        return Ok(None);
    };
    let policy_matches = request.expected_policy.as_ref().is_some_and(|requested| {
        existing
            .shared
            .as_ref()
            .is_some_and(|run| replay_policy_matches(&existing.policy, requested, &run.binding))
    });
    let matches = existing.owner_id == owner
        && request.workspace_project_id.as_ref() == Some(&study.session_id)
        && existing
            .study_identity
            .as_ref()
            .is_some_and(|(id, rev)| id == &study.session_id && *rev == study.scene_revision)
        && policy_matches
        && request
            .project_id
            .or(existing.policy.pcss_defaults.project_id)
            == existing.project_id
        && request.reservation_id.is_none()
        && request.shared_assets.is_empty()
        && request.stages.is_empty()
        && request
            .output_directory
            .as_deref()
            .is_none_or(|dir| existing.output_directory.parent() == Some(Path::new(dir.trim())))
        && existing
            .inner
            .lock()
            .map_err(|_| coordinator_unavailable())
            .map(|g| {
                g.name == request.name.trim()
                    && g.transfer_mode
                        == request
                            .transfer_mode
                            .unwrap_or(existing.policy.transfer_mode)
            })?;
    if !matches {
        return Err(ApiError::conflict_with_code(
            "remote_engine_request_conflict",
            "This run identifier is already in use.",
        ));
    }
    build_run_detail(existing).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_accepts_legacy_primary_policy_after_normalization() {
        let runner_id = Uuid::new_v4();
        let binding = Binding {
            runner_id,
            binding_id: Uuid::new_v4(),
            client_instance_id: Uuid::new_v4(),
            session_id: "session".into(),
            session_name: None,
            task_id: 17,
            lanes: vec!["fdm:double".into()],
            device: "gpu".into(),
            sif_sha256: "a".repeat(64),
            context_enabled: false,
        };
        let base = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            stage_override_session_id: Some("session".into()),
            runner_id: Some(runner_id),
            pcss_defaults: PcssEngineDefaults {
                project_id: Some(11),
                partition: Partition::Proxima,
                requested_device: RequestedDevice::Gpu,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut normalized = base.clone();
        normalized.pcss_defaults.requested_device = RequestedDevice::Auto;
        assert!(replay_policy_matches(&base, &normalized, &binding));
        let mut different_intent = normalized.clone();
        different_intent.pcss_defaults.requested_device = RequestedDevice::Cpu;
        assert!(!replay_policy_matches(&base, &different_intent, &binding));
    }

    pub(super) fn cancelling() -> HybridRunInner {
        HybridRunInner {
            runner_id: Some(Uuid::new_v4()),
            run_id: Uuid::new_v4().to_string(),
            name: "study".into(),
            workspace_project_id: Some("session-a".into()),
            status: HybridRunStatus::Cancelling,
            transfer_mode: TransferMode::SmartSync,
            stages: vec![serde_json::from_value(json!({
                "stage_index":0, "stage_id":"a", "label":"a","stage_kind":"relax",
                "resolved_target":"pcss_runner","status":"running","planned_workers":1,
                "cache_hits":0, "uploaded_bytes":0, "downloaded_bytes":0,"output_files":[]
            }))
            .unwrap()],
            handoffs: vec![],
            created_at_ms: 0,
            updated_at_ms: 0,
            ended_at_ms: None,
            cancel_requested: true,
            recovery: None,
        }
    }

    #[test]
    fn stop_racing_a_completed_step_preserves_download_and_never_asks_to_stop_again() {
        let mut run = cancelling();
        assert!(run.finish_stop(Ok(StopOutcome::DeliveryPending)).is_some());
        assert_eq!(run.status, HybridRunStatus::Failed);
        assert_eq!(run.recovery, Some(RunRecovery::ResumeOrStop));
        assert!(!run.cancel_requested);
        assert!(run.blocks_new_compute());
        let mut received = cancelling();
        received.stages[0].status = HybridStageStatus::Completed;
        assert!(received.finish_stop(Ok(StopOutcome::Stopped)).is_none());
        assert_eq!(received.status, HybridRunStatus::Completed);
        assert!(!received.blocks_new_compute());
    }

    #[test]
    fn unknown_stop_blocks_new_compute_until_confirmed() {
        let mut run = cancelling();
        assert!(run.finish_stop(Err("timeout".into())).is_some());
        assert_eq!(run.recovery, Some(RunRecovery::ConfirmStop));
        assert!(run.cancel_requested);
        assert!(run.blocks_new_compute());
        assert!(run.finish_stop(Ok(StopOutcome::Stopped)).is_none());
        assert_eq!(run.status, HybridRunStatus::Cancelled);
        assert!(!run.blocks_new_compute());
    }
}
