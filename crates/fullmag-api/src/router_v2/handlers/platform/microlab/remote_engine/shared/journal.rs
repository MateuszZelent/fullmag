//! Checkpoint only declarative inputs and verified results. Local Python,
//! session handles and access tokens are deliberately absent. A restarted
//! process needs a fresh authenticated resume to touch any remote work.
use super::*;
use std::io::Read;

const FILE: &str = ".fullmag-runner.json";
const SCHEMA: &str = "fullmag.shared_runner_journal.v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in super::super) struct SavedRunRef {
    id: Uuid,
    owner: i64,
    directory: PathBuf,
    #[serde(default)]
    local_sources: BTreeMap<usize, LocalSource>,
    // Only private coordinator state can attest file-bearing segments.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    mesh_segments: BTreeMap<usize, String>,
}

impl SavedRunRef {
    pub(in super::super) fn new(entry: &HybridRunEntry) -> Option<Self> {
        Some(Self {
            id: entry.shared.as_ref()?.run_id,
            owner: entry.owner_id,
            directory: entry.output_directory.clone(),
            mesh_segments: entry
                .resolved_stages
                .iter()
                .filter(|s| {
                    s.scene
                        .as_ref()
                        .is_some_and(|scene| !scene.meshes.is_empty())
                })
                .map(|s| (s.stage_index, s.script_sha256.clone()))
                .collect(),
            local_sources: entry
                .resolved_stages
                .iter()
                .filter(|s| s.resolved_target == EngineTarget::Local)
                .map(|s| {
                    (
                        s.stage_index,
                        LocalSource {
                            stage_id: s.stage_id.clone(),
                            sha256: s.script_sha256.clone(),
                        },
                    )
                })
                .collect(),
        })
    }
}

// The journal lives alongside user-editable results. Only the private
// coordinator state can attest which local source was admitted for a stage.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct LocalSource {
    stage_id: String,
    sha256: String,
}

fn local_name(index: usize) -> String {
    format!(".fullmag-local-{index}.py")
}

pub(in super::super) fn initialize(
    entry: &HybridRunEntry,
    captured: &[HybridStageRunInput],
) -> Result<(), String> {
    if entry.shared.is_none() {
        return Ok(());
    }
    mesh::persist(&entry.output_directory, captured)?;
    for stage in &entry.resolved_stages {
        if stage.resolved_target == EngineTarget::Local {
            let bytes = stage.script_source.as_bytes();
            if bytes.is_empty()
                || bytes.len() > MAX_SCRIPT_BYTES
                || sha256_hex(bytes) != stage.script_sha256
            {
                return Err("Missing or invalid local study segment.".into());
            }
            write_result_atomic(
                &entry.output_directory,
                &local_name(stage.stage_index),
                bytes,
            )
            .map_err(|error| format!("Cannot preserve a local study segment: {error}"))?;
        }
    }
    save(entry)
}

fn read_local(reference: &SavedRunRef, stage: &HybridStageExecution) -> Option<String> {
    let source = reference.local_sources.get(&stage.stage_index)?;
    if source.stage_id != stage.stage_id {
        return None;
    }
    let file =
        execution::regular_file(&reference.directory.join(local_name(stage.stage_index))).ok()?;
    let mut text = String::new();
    file.take(MAX_SCRIPT_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_SCRIPT_BYTES
        && !text.trim().is_empty()
        && sha256_hex(text.as_bytes()) == source.sha256)
        .then_some(text)
}

#[derive(Serialize, Deserialize)]
struct Journal {
    schema: String,
    owner: i64,
    policy: RemoteEnginePolicy,
    run: Run,
    revision: u64,
    inner: HybridRunInner,
    segments: Vec<Option<Segment>>,
}

pub(in super::super) fn save(entry: &HybridRunEntry) -> Result<(), String> {
    let Some(run) = &entry.shared else {
        return Ok(());
    };
    let inner = entry
        .inner
        .lock()
        .map_err(|_| "Run state unavailable.")?
        .clone();
    let revision = entry
        .study_identity
        .as_ref()
        .ok_or("Missing study identity.")?
        .1;
    let documents = entry
        .resolved_stages
        .iter()
        .map(|stage| stage.scene.as_ref())
        .collect::<Vec<_>>();
    let data = serde_json::to_vec(&json!({
        "schema":SCHEMA,"owner":entry.owner_id,"policy":entry.policy,"run":run,
        "revision":revision,"inner":inner,"segments":documents,
    }))
    .map_err(|_| "Could not serialize the runner journal.")?;
    write_result_atomic(&entry.output_directory, FILE, &data)
        .map_err(|e| format!("Cannot save shared runner checkpoint: {e}"))
}

pub(in super::super) fn record(entry: &HybridRunEntry) {
    if let Err(error) = save(entry) {
        tracing::warn!(%error,"Failed to update shared runner journal");
    }
}

pub(in super::super) fn restore_runs(
    refs: &[SavedRunRef],
    fs_policy: &PoolFsPolicy,
) -> HashMap<String, Arc<HybridRunEntry>> {
    let mut result = HashMap::new();
    for reference in refs.iter().take(MAX_RUNS_IN_MEMORY) {
        if let Some(entry) = restore(reference, fs_policy) {
            result.insert(reference.id.to_string(), Arc::new(entry));
        } else {
            tracing::warn!(run_id=%reference.id,"Shared runner checkpoint missing or invalid");
        }
    }
    result
}

fn restore(reference: &SavedRunRef, fs_policy: &PoolFsPolicy) -> Option<HybridRunEntry> {
    let dirname = format!("hybrid-{}", reference.id);
    let path = &reference.directory;
    if reference.owner <= 0
        || path.file_name()?.to_str()? != dirname
        || !path.is_dir()
        || fs_policy
            .resolve_confined_output_dir(path.to_str(), &dirname)
            .ok()?
            != *path
    {
        return None;
    }
    let file = execution::regular_file(&path.join(FILE)).ok()?;
    let j: Journal = serde_json::from_reader(std::io::BufReader::new(file.take(64 << 20))).ok()?;
    let mut inner = j.inner;
    let binding = &j.run.binding;
    if j.schema != SCHEMA
        || j.owner != reference.owner
        || j.run.run_id != reference.id
        || inner.run_id != reference.id.to_string()
        || inner.runner_id != Some(binding.runner_id)
        || inner.runner_id != j.policy.runner_id
        || inner.workspace_project_id.as_ref() != Some(&binding.session_id)
        || j.policy.stage_override_session_id.as_ref() != Some(&binding.session_id)
        || j.policy.validate().is_err()
        || inner.stages.is_empty()
        || inner.stages.len() != j.segments.len()
        || inner.stages.len() > 128
    {
        return None;
    }
    if j.run.previous.is_some() != j.policy.continue_run_id.is_some()
        || binding.client_instance_id.is_nil()
        || binding.binding_id.is_nil()
        || binding.task_id == 0
        || !frozen::digest(&binding.sif_sha256)
    {
        return None;
    }
    if let Some(previous) = &j.run.previous {
        let parent = previous.path.parent()?;
        let source = format!("hybrid-{}", j.policy.continue_run_id?);
        if !parent.is_dir()
            || !previous
                .path
                .ends_with("results.zarr/artifacts/m_final.json")
            || !parent
                .ancestors()
                .any(|d| d.file_name() == Some(source.as_ref()))
            || previous.execution_id.is_nil()
            || !frozen::digest(&previous.sha256)
            || fs_policy
                .resolve_confined_output_dir(parent.to_str(), &dirname)
                .ok()?
                != parent
        {
            return None;
        }
    }
    let mut resolved = vec![];
    for (index, (stage, segment)) in inner.stages.iter().zip(j.segments).enumerate() {
        if stage.stage_index != index || stage.stage_id.is_empty() || stage.stage_id.len() > 128 {
            return None;
        }
        if let Some(checkpoint) = &stage.checkpoint_path {
            let cp = Path::new(checkpoint);
            let expected = path.join(format!(
                "stage_{:02}_{}",
                index,
                sanitize_worker_label(&stage.stage_id)
            ));
            if !cp.starts_with(&expected)
                || cp.file_name()? != "checkpoint.json"
                || cp
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return None;
            }
        }
        let scene = match stage.resolved_target {
            EngineTarget::PcssRunner => {
                let saved = segment?;
                let mut scene = Segment::new(saved.scene, &stage.stage_id).ok()?;
                scene.meshes = saved.meshes;
                let identity = (!scene.meshes.is_empty()).then(|| scene.digest());
                if identity.as_ref() != reference.mesh_segments.get(&index) {
                    return None;
                }
                scene.validate(binding, j.revision).ok()?;
                Some(scene)
            }
            EngineTarget::Local
                if segment.is_none() && !reference.mesh_segments.contains_key(&index) =>
            {
                None
            }
            _ => return None,
        };
        let (script_source, script_sha256) = if let Some(scene) = &scene {
            if reference.local_sources.contains_key(&index) {
                return None;
            }
            (String::new(), scene.digest())
        } else {
            let text = read_local(reference, stage)?;
            let digest = sha256_hex(text.as_bytes());
            (text, digest)
        };
        resolved.push(ResolvedHybridStage {
            mpi_scene: None,
            stage_index: index,
            stage_id: stage.stage_id.clone(),
            label: stage.label.clone(),
            stage_kind: stage.stage_kind.clone(),
            resolved_target: stage.resolved_target,
            planned_workers: 1,
            script_source,
            script_sha256,
            input_files: vec![],
            shards: vec![],
            scene,
        });
    }
    if !inner.status.is_terminal() {
        if inner
            .stages
            .iter()
            .all(|s| s.status == HybridStageStatus::Completed)
        {
            inner.status = HybridRunStatus::Completed;
            inner.recovery = None;
        } else {
            inner.status = HybridRunStatus::Failed;
            inner.recovery = Some(if inner.cancel_requested {
                RunRecovery::ConfirmStop
            } else {
                RunRecovery::ResumeOrStop
            });
            if let Some(stage) = inner
                .stages
                .iter_mut()
                .find(|s| s.status != HybridStageStatus::Completed)
            {
                stage.status = HybridStageStatus::Failed;
                stage.error_summary=Some("The local application restarted. Resume to check the original runner or stop this step.".into());
            }
        }
        inner.ended_at_ms = Some(unix_time_ms());
    }
    Some(HybridRunEntry {
        client_instance_id: binding.client_instance_id,
        owner_id: reference.owner,
        username: String::new(),
        credentials: Mutex::new((String::new(), String::new())),
        project_id: j.policy.pcss_defaults.project_id,
        reservation_id: None,
        canonical_study: true,
        study_identity: Some((binding.session_id.clone(), j.revision)),
        policy: j.policy,
        shared: Some(j.run),
        attempts: Mutex::new(HashMap::new()),
        submissions: Mutex::new(HashMap::new()),
        completed_shards: Mutex::new(HashMap::new()),
        shared_files: vec![],
        output_directory: path.clone(),
        resolved_stages: resolved,
        inner: Mutex::new(inner),
        notify: Notify::new(),
    })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn restart_preserves_pending_keys_but_requires_fresh_credentials_and_the_same_owner() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let fs = PoolFsPolicy::for_tests(vec![base.clone()]);
        let id = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let reference = SavedRunRef {
            owner: 42,
            id,
            local_sources: BTreeMap::new(),
            mesh_segments: BTreeMap::new(),
            directory: base.join(format!("hybrid-{id}")),
        };
        std::fs::create_dir(&reference.directory).unwrap();
        let mut inner = super::super::tests::cancelling();
        inner.run_id = id.to_string();
        inner.runner_id = Some(runner);
        inner.status = HybridRunStatus::Running;
        inner.cancel_requested = false;
        let policy = RemoteEnginePolicy {
            default_target: EngineTarget::PcssRunner,
            stage_kind_routes: BTreeMap::new(),
            stage_override_session_id: Some("session-a".into()),
            runner_id: Some(runner),
            pcss_defaults: PcssEngineDefaults {
                project_id: Some(11),
                partition: Partition::Standard,
                requested_device: RequestedDevice::Cpu,
                ..Default::default()
            },
            ..Default::default()
        };
        let segment = Segment::new(json!({"version":"scene.v2","revision":4,
          "study":{"requested_backend":"fdm","requested_device":"auto","requested_precision":"double",
            "stages":[{"kind":"relax","stage_id":"a"}]}}), "a").unwrap();
        let run = Run {
            binding: Binding {
                runner_id: runner,
                binding_id: Uuid::new_v4(),
                task_id: 17,
                client_instance_id: Uuid::new_v4(),
                session_id: "session-a".into(),
                session_name: None,
                lanes: vec!["fdm:double".into()],
                device: "cpu".into(),
                sif_sha256: "a".repeat(64),
            context_enabled: false,
            },
            run_id: id,
            previous: None,
            pending: Mutex::new(None),
        };
        let path = reference.directory.join(FILE);
        let document = json!({"schema":SCHEMA,"owner":reference.owner,"policy":policy,"run":run,
            "revision":4,"inner":inner,"segments":[segment]});
        std::fs::write(&path, document.to_string()).unwrap();
        // The user-visible journal cannot authorize a different FEM asset.
        let mut with_mesh = document.clone();
        let data = b"mesh-fixture";
        std::fs::write(base.join("fixture.npz"), data).unwrap();
        let (fem, _) = MeshCapture::default().freeze(&base, json!({
            "version":"scene.v2", "revision":4,
            "objects":[{"object_mesh":{"source":"fixture.npz"}}],
            "study":{"requested_backend":"fem","requested_device":"auto","requested_precision":"double",
                "stages":[{"kind":"relax","stage_id":"a"}]}
        }), "a").unwrap();
        with_mesh["segments"][0] = json!(fem);
        with_mesh["run"]["binding"]["lanes"] = json!(["fem:double"]);
        std::fs::write(&path, with_mesh.to_string()).unwrap();
        assert!(restore(&reference, &fs).is_none());
        let mut trusted_mesh = reference.clone();
        trusted_mesh.mesh_segments.insert(0, fem.digest());
        let recovered = restore(&trusted_mesh, &fs).unwrap();
        let reloaded = SavedRunRef::new(&recovered).unwrap();
        assert_eq!(reloaded.mesh_segments, trusted_mesh.mesh_segments);
        with_mesh["segments"][0]["meshes"][0]["sha256"] = json!("c".repeat(64));
        std::fs::write(&path, with_mesh.to_string()).unwrap();
        assert!(restore(&trusted_mesh, &fs).is_none());

        std::fs::write(&path, document.to_string()).unwrap();
        let entry = restore(&reference, &fs).unwrap();
        *entry.credentials.lock().unwrap() =
            ("ephemeral-session-handle".into(), "ephemeral-key".into());
        *entry.inner.lock().unwrap() = inner;
        let pending = submit::prepare_pending(
            &entry,
            entry.shared.as_ref().unwrap(),
            &entry.resolved_stages[0],
        )
        .await
        .unwrap();
        assert_eq!(pending.input["execution"]["device"], "auto");
        assert_eq!(pending.input["resolved_device"], "cpu");
        assert!(!std::fs::read_to_string(&path)
            .unwrap()
            .contains("ephemeral"));
        let restored = restore(&reference, &fs).unwrap();
        assert_eq!(
            restored.inner.lock().unwrap().recovery,
            Some(RunRecovery::ResumeOrStop)
        );
        assert!(restored.credentials.lock().unwrap().0.is_empty());
        let next = submit::prepare_pending(
            &restored,
            restored.shared.as_ref().unwrap(),
            &restored.resolved_stages[0],
        )
        .await
        .unwrap();
        assert_eq!(next.request_id, pending.request_id);
        assert_eq!(next.ack_id, pending.ack_id);
        assert_eq!(next.input, pending.input);
        assert!(restore(
            &SavedRunRef {
                owner: 43,
                ..reference.clone()
            },
            &fs
        )
        .is_none());
        // A mixed run may still need a canonical local segment after a
        // process restart. A modified output directory cannot supply code.
        let mut mixed = document.clone();
        let mut next_stage = mixed["inner"]["stages"][0].clone();
        next_stage["stage_id"] = json!("local-stage");
        next_stage["stage_index"] = json!(1);
        next_stage["resolved_target"] = json!("local");
        next_stage["status"] = json!("pending");
        mixed["policy"]["stage_overrides"] = json!({"local-stage":"local"});
        mixed["inner"]["stages"]
            .as_array_mut()
            .unwrap()
            .push(next_stage);
        mixed["segments"].as_array_mut().unwrap().push(Value::Null);
        let source = "# canonical local segment";
        let local = reference.directory.join(local_name(1));
        std::fs::write(&path, mixed.to_string()).unwrap();
        std::fs::write(&local, source).unwrap();
        assert!(restore(&reference, &fs).is_none());
        let mut trusted = reference.clone();
        trusted.local_sources.insert(
            1,
            LocalSource {
                stage_id: "local-stage".into(),
                sha256: sha256_hex(source.as_bytes()),
            },
        );
        let recovered = restore(&trusted, &fs).unwrap();
        assert_eq!(recovered.resolved_stages[1].script_source, source);
        std::fs::remove_file(&local).unwrap();
        initialize(&recovered, &[]).unwrap();
        let refreshed = SavedRunRef::new(&recovered).unwrap();
        assert!(restore(&refreshed, &fs).is_some());
        assert!(!std::fs::read_to_string(&path).unwrap().contains(source));
        std::fs::write(&local, "# changed").unwrap();
        assert!(restore(&refreshed, &fs).is_none());
        let mut malformed = document;
        malformed["inner"]["workspace_project_id"] = json!("session-b");
        std::fs::write(path, malformed.to_string()).unwrap();
        assert!(restore(&reference, &fs).is_none());
    }
}
