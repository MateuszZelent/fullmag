use super::*;

struct KillOnDropChild(Option<std::process::Child>);

impl KillOnDropChild {
    fn new(child: std::process::Child) -> Self {
        Self(Some(child))
    }

    fn wait_with_output(mut self) -> std::io::Result<std::process::Output> {
        self.0
            .take()
            .expect("guarded child must exist")
            .wait_with_output()
    }
}

impl std::ops::Deref for KillOnDropChild {
    type Target = std::process::Child;

    fn deref(&self) -> &Self::Target {
        self.0.as_ref().expect("guarded child must exist")
    }
}

impl std::ops::DerefMut for KillOnDropChild {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.0.as_mut().expect("guarded child must exist")
    }
}

impl Drop for KillOnDropChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(windows)]
fn request_graceful_shutdown(child: &std::process::Child) -> std::io::Result<()> {
    let sent = unsafe {
        windows_sys::Win32::System::Console::GenerateConsoleCtrlEvent(
            windows_sys::Win32::System::Console::CTRL_BREAK_EVENT,
            child.id(),
        )
    };
    if sent == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn request_graceful_shutdown(child: &std::process::Child) -> std::io::Result<()> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    const SIGTERM: i32 = 15;
    if unsafe { kill(child.id() as i32, SIGTERM) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[test]
#[ignore = "subprocess fixture for worker inbox recovery"]
fn worker_inbox_process_interruption_child() {
    use fullmag_application::*;
    use std::io::Write;
    let root = std::path::PathBuf::from(
        std::env::var_os("FULLMAG_COORDINATOR_CRASH_FIXTURE")
            .expect("parent fixture root required"),
    );
    let claim: TaskClaim =
        serde_json::from_slice(&std::fs::read(root.join("claim.json")).unwrap()).unwrap();
    let command: WorkerCommandEnvelope =
        serde_json::from_slice(&std::fs::read(root.join("worker-command.json")).unwrap()).unwrap();
    let store = fullmag_session::SessionStore::open(root.join("coordinator-store")).unwrap();
    let mut inbox = fullmag_runtime_control::DurableWorkerInbox::new(store, claim);
    inbox
        .receive(&command, |envelope| {
            let mut effect = std::fs::File::create_new(root.join("worker-effect.json")).unwrap();
            effect
                .write_all(&serde_json::to_vec(envelope).unwrap())
                .unwrap();
            effect.sync_all().unwrap();
            // A real side effect exists, but the applied inbox receipt is not written.
            std::process::exit(24);
        })
        .unwrap();
    panic!("worker interruption fixture returned unexpectedly");
}

/// Invoked only by the parent recovery test, in a separate process.
#[test]
#[ignore = "subprocess fixture for coordinator recovery"]
fn coordinator_process_interruption_child() {
    use fullmag_application::*;
    let root = std::path::PathBuf::from(
        std::env::var_os("FULLMAG_COORDINATOR_CRASH_FIXTURE")
            .expect("parent fixture root required"),
    );
    let claim: TaskClaim =
        serde_json::from_slice(&std::fs::read(root.join("claim.json")).unwrap()).unwrap();
    let store = fullmag_session::SessionStore::open(root.join("coordinator-store")).unwrap();
    let recovered = crate::coordinator_persistence::recover_coordinator(&store, &claim).unwrap();
    let mut coordinator = DurableWorkerCoordinator::new(recovered.coordinator);
    coordinator
        .commit_command(
            WorkerCommand::Stop {
                reason: "process interruption fixture".into(),
            },
            None,
            |transition| {
                crate::coordinator_persistence::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|error| CoordinatorError::Invalid(error.to_string()))
            },
        )
        .unwrap();
    // Deliberately bypass Rust destructors after durable journal and catalog
    // publication. This models process interruption, not machine power loss
    // or solver execution.
    std::process::exit(23);
}

#[tokio::test]
async fn coordinator_transition_survives_store_reopen_and_writer_conflict() {
    use fullmag_application::*;
    use fullmag_session::*;
    let (_app, _state, directory) = test_router_with_session_store_state().await;
    let open_coordinator_store = |stage: &str| {
        let root = directory.join("coordinator-store");
        SessionStore::open(&root).unwrap_or_else(|error| {
            panic!("coordinator store {stage}; root={}; error={error:#}", root.display())
        })
    };
    let store = open_coordinator_store("initial open");
    let mut task =
        TaskRecord::new(RunId::parse("run-coordinator").unwrap(), "a".repeat(64)).unwrap();
    task.queue().unwrap();
    let claim = task
        .claim(
            ResourceLease::new(
                "cpu-0",
                ResourceKind::Cpu,
                ResourceBudget {
                    cpu_millis: 100,
                    memory_bytes: 1,
                    gpu_memory_bytes: 0,
                    storage_bytes: 1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    store
        .commit_run_catalog(&FmsRunCatalog {
            schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
            run_id: task.run_id.as_str().into(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            tasks: vec![FmsTaskCatalogEntry {
                task_id: task.task_id.as_str().into(),
                input_fingerprint: "a".repeat(64),
                lifecycle: FmsTaskLifecycle::Preparing,
                readiness: FmsTaskReadiness::Ready,
                observation: None,
                attempt_id: Some(claim.attempt_id.as_str().into()),
                ownership_epoch: Some(claim.ownership_epoch.value()),
                resolved_input_fingerprint: None,
                artifact_ids: vec![],
                resource_id: Some("cpu-0".into()),
                coordinator_watermark: Some(FmsCoordinatorWatermark::default()),
                coordinator_genesis: None,
            }],
        })
        .unwrap();
    let now = chrono::Utc::now();
    store
        .commit_resource_lease(&FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: "cpu-0".into(),
            kind: FmsResourceKind::Cpu,
            budget: FmsResourceBudget {
                cpu_millis: 100,
                memory_bytes: 1,
                gpu_memory_bytes: 0,
                storage_bytes: 1,
            },
            run_id: claim.run_id.as_str().into(),
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            lease_token: claim.lease.lease_token.as_str().into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: claim.lease.heartbeat_sequence,
            released_at: None,
            host_launch_binding: None,
        })
        .unwrap();
    let mut coordinator =
        DurableWorkerCoordinator::new(WorkerCoordinator::new(task, claim).unwrap());
    assert!(
        crate::coordinator_persistence::recover_coordinator(&store, coordinator.claim()).is_err()
    );
    let mut forged_checkpoint = serde_json::to_value(coordinator.checkpoint()).unwrap();
    forged_checkpoint["claim"]["lease"]["lease_token"] = serde_json::json!("lease-forged");
    let forged_genesis = FmsCoordinatorGenesis::new(
        coordinator.claim().run_id.as_str(),
        coordinator.claim().task_id.as_str(),
        coordinator.claim().attempt_id.as_str(),
        coordinator.claim().ownership_epoch.value(),
        "lease-forged",
        coordinator.claim().lease.heartbeat_sequence,
        forged_checkpoint,
    )
    .unwrap();
    assert!(store
        .commit_coordinator_genesis(
            coordinator.claim().run_id.as_str(),
            coordinator.claim().task_id.as_str(),
            &forged_genesis
        )
        .is_err());
    let genesis = FmsCoordinatorGenesis::new(
        coordinator.claim().run_id.as_str(),
        coordinator.claim().task_id.as_str(),
        coordinator.claim().attempt_id.as_str(),
        coordinator.claim().ownership_epoch.value(),
        coordinator.claim().lease.lease_token.as_str(),
        coordinator.claim().lease.heartbeat_sequence,
        serde_json::to_value(coordinator.checkpoint()).unwrap(),
    )
    .unwrap();
    let unchanged_catalog = store
        .read_run_catalog(coordinator.claim().run_id.as_str())
        .unwrap()
        .unwrap();
    let mut bypass_existing = unchanged_catalog.clone();
    bypass_existing.revision += 1;
    bypass_existing.tasks[0].coordinator_genesis = Some(genesis.clone());
    assert!(store.commit_run_catalog(&bypass_existing).is_err());
    assert_eq!(
        store
            .read_run_catalog(coordinator.claim().run_id.as_str())
            .unwrap(),
        Some(unchanged_catalog.clone())
    );

    let bypass_store = SessionStore::open(directory.join("coordinator-genesis-bypass")).unwrap();
    let mut bypass_initial = unchanged_catalog;
    bypass_initial.tasks[0].coordinator_genesis = Some(genesis);
    assert!(bypass_store.commit_run_catalog(&bypass_initial).is_err());
    assert!(bypass_store
        .read_run_catalog(coordinator.claim().run_id.as_str())
        .unwrap()
        .is_none());
    assert_eq!(
        crate::coordinator_persistence::commit_coordinator_genesis(
            &store,
            &coordinator.checkpoint()
        )
        .unwrap(),
        CoordinatorGenesisCommitDisposition::Accepted
    );
    let recovered_genesis =
        crate::coordinator_persistence::recover_coordinator(&store, coordinator.claim()).unwrap();
    assert!(recovered_genesis.commands.is_empty());
    assert_eq!(
        recovered_genesis.coordinator.phase(),
        CoordinatorPhase::Preparing
    );
    assert_eq!(
        crate::coordinator_persistence::commit_coordinator_genesis(
            &store,
            &coordinator.checkpoint()
        )
        .unwrap(),
        CoordinatorGenesisCommitDisposition::Replayed
    );
    let initial = coordinator.checkpoint();
    let competing_store = open_coordinator_store("competing handle before deliberate conflict");
    let lock = store.write_transaction().unwrap();
    let failed = coordinator.commit_command(WorkerCommand::Start, None, |transition| {
        crate::coordinator_persistence::commit_transition(&competing_store, transition)
            .map(|_| ())
            .map_err(|error| CoordinatorError::Invalid(error.to_string()))
    });
    assert!(failed.is_err());
    assert_eq!(coordinator.checkpoint(), initial);
    drop(lock);
    assert!(store
        .read_coordinator_journal("run-coordinator")
        .unwrap()
        .is_empty());
    let start = coordinator
        .retry_publication(|transition| {
            crate::coordinator_persistence::commit_transition(&store, transition)
                .map(|_| ())
                .map_err(|error| CoordinatorError::Invalid(error.to_string()))
        })
        .unwrap();
    let CoordinatorMessage::Command(start) = start else {
        panic!("expected retained command")
    };
    let projected_after_start = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    assert_eq!(
        projected_after_start.tasks[0].coordinator_watermark,
        Some(FmsCoordinatorWatermark {
            command_sequence: 1,
            event_sequence: 0,
        })
    );
    assert!(
        crate::coordinator_persistence::recover_worker_inbox(&store, coordinator.claim()).is_err()
    );
    std::fs::write(
        directory.join("claim.json"),
        serde_json::to_vec(coordinator.claim()).unwrap(),
    )
    .unwrap();
    std::fs::write(
        directory.join("worker-command.json"),
        serde_json::to_vec(&start).unwrap(),
    )
    .unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "router_v2::tests::project_documents::worker_inbox_process_interruption_child",
            "--ignored",
            "--nocapture",
        ])
        .env("FULLMAG_COORDINATOR_CRASH_FIXTURE", &directory)
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(24),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let effect_bytes = std::fs::read(directory.join("worker-effect.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<WorkerCommandEnvelope>(&effect_bytes).unwrap(),
        start
    );
    let reopened_receiver_store = open_coordinator_store("receiver recovery");
    let mut restored_receiver = fullmag_runtime_control::DurableWorkerInbox::recover(
        reopened_receiver_store,
        coordinator.claim().clone(),
    )
    .unwrap();
    assert!(restored_receiver
        .receive(&start, |_| panic!("pending after reopen must not execute"))
        .is_err());
    restored_receiver.confirm_applied(&start).unwrap();
    let applied_receiver_store = open_coordinator_store("applied receiver recovery");
    let mut applied_receiver = fullmag_runtime_control::DurableWorkerInbox::recover(
        applied_receiver_store,
        coordinator.claim().clone(),
    )
    .unwrap();
    assert_eq!(
        applied_receiver
            .receive(&start, |_| panic!("applied after reopen must not execute"))
            .unwrap(),
        ProtocolDisposition::Replayed
    );
    assert_eq!(
        std::fs::read(directory.join("worker-effect.json")).unwrap(),
        effect_bytes
    );
    let started = WorkerEventEnvelope {
        schema_version: WORKER_PROTOCOL_SCHEMA.into(),
        message_id: "event-started".into(),
        sequence: 1,
        claim: coordinator.claim().identity(),
        event: WorkerEvent::Started,
    };
    assert!(coordinator
        .commit_event(started.clone(), |transition| {
            crate::coordinator_persistence::commit_transition(&store, transition)
                .map_err(|error| CoordinatorError::Invalid(error.to_string()))?;
            Err(CoordinatorError::Invalid(
                "simulated lost publication ACK".into(),
            ))
        })
        .is_err());
    assert_eq!(coordinator.phase(), CoordinatorPhase::Preparing);
    let pending = coordinator.pending_transition().unwrap().clone();
    coordinator
        .retry_publication(|transition| {
            assert_eq!(transition, &pending);
            assert_eq!(
                crate::coordinator_persistence::commit_transition(&store, transition)
                    .map_err(|error| CoordinatorError::Invalid(error.to_string()))?,
                CoordinatorJournalCommitDisposition::Replayed
            );
            Ok(())
        })
        .unwrap();
    let reopened = open_coordinator_store("coordinator recovery");
    let journal = reopened
        .read_coordinator_journal("run-coordinator")
        .unwrap();
    assert_eq!(journal.len(), 2);
    let transition: CoordinatorTransition = serde_json::from_value(
        journal
            .iter()
            .find(|entry| entry.direction == FmsCoordinatorJournalDirection::Event)
            .unwrap()
            .payload
            .clone(),
    )
    .unwrap();
    assert_eq!(transition.checkpoint, coordinator.checkpoint());
    assert_eq!(
        crate::coordinator_persistence::commit_transition(&reopened, &transition).unwrap(),
        CoordinatorJournalCommitDisposition::Replayed
    );
    let saved_command: CoordinatorTransition = serde_json::from_value(
        journal
            .iter()
            .find(|entry| entry.direction == FmsCoordinatorJournalDirection::Command)
            .unwrap()
            .payload
            .clone(),
    )
    .unwrap();
    let CoordinatorMessage::Command(saved_start) = saved_command.message else {
        panic!("expected command")
    };
    let CoordinatorMessage::Event(saved_started) = transition.message else {
        panic!("expected event")
    };
    assert_eq!(saved_start, start);
    assert_eq!(saved_started, started);
    let mut restored =
        WorkerCoordinator::restore(transition.checkpoint, &[saved_start], &[saved_started])
            .unwrap();
    assert_eq!(restored.phase(), CoordinatorPhase::Running);
    assert_eq!(
        restored.accept_event(started.clone()).unwrap(),
        CoordinatorDisposition::Replayed
    );
    let recovered =
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .unwrap();
    assert_eq!(recovered.coordinator.phase(), CoordinatorPhase::Running);
    assert_eq!(recovered.commands.len(), 1);
    assert_eq!(recovered.commands[0].sequence, 1);
    let projected_after_started = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    assert_eq!(
        projected_after_started.tasks[0].lifecycle,
        FmsTaskLifecycle::Running
    );
    assert_eq!(
        projected_after_started.tasks[0].coordinator_watermark,
        Some(FmsCoordinatorWatermark {
            command_sequence: 1,
            event_sequence: 1,
        })
    );
    let repaired = crate::coordinator_persistence::reconcile_coordinator_catalog(
        &reopened,
        coordinator.claim(),
    )
    .unwrap();
    assert_eq!(repaired.tasks[0].lifecycle, FmsTaskLifecycle::Running);
    assert_eq!(
        repaired.tasks[0].coordinator_watermark,
        Some(FmsCoordinatorWatermark {
            command_sequence: 1,
            event_sequence: 1,
        })
    );
    assert_eq!(
        repaired.tasks[0].observation,
        Some(FmsObservationState::Reconciling)
    );
    assert_eq!(repaired.revision, 4);
    assert_eq!(
        crate::coordinator_persistence::reconcile_coordinator_catalog(
            &reopened,
            coordinator.claim()
        )
        .unwrap(),
        repaired
    );
    std::fs::write(
        directory.join("claim.json"),
        serde_json::to_vec(coordinator.claim()).unwrap(),
    )
    .unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "router_v2::tests::project_documents::coordinator_process_interruption_child",
            "--ignored",
            "--nocapture",
        ])
        .env("FULLMAG_COORDINATOR_CRASH_FIXTURE", &directory)
        .output()
        .unwrap();
    assert_eq!(
        child.status.code(),
        Some(23),
        "{}",
        String::from_utf8_lossy(&child.stderr)
    );
    let after_exit =
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .unwrap();
    assert_eq!(after_exit.commands.len(), 2);
    assert_eq!(after_exit.commands[1].sequence, 2);
    assert_eq!(after_exit.coordinator.phase(), CoordinatorPhase::Stopping);
    let projected_after_stop = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    assert_eq!(
        projected_after_stop.tasks[0].lifecycle,
        FmsTaskLifecycle::Stopping
    );
    assert_eq!(
        projected_after_stop.tasks[0].coordinator_watermark,
        Some(FmsCoordinatorWatermark {
            command_sequence: 2,
            event_sequence: 1,
        })
    );
    let repaired_after_exit = crate::coordinator_persistence::reconcile_coordinator_catalog(
        &reopened,
        after_exit.coordinator.claim(),
    )
    .unwrap();
    assert_eq!(
        repaired_after_exit.tasks[0].lifecycle,
        FmsTaskLifecycle::Stopping
    );
    assert_eq!(repaired_after_exit.revision, repaired.revision + 1);
    assert_eq!(
        crate::coordinator_persistence::reconcile_coordinator_catalog(
            &reopened,
            after_exit.coordinator.claim()
        )
        .unwrap(),
        repaired_after_exit
    );
    let mut foreign = coordinator.claim().clone();
    foreign.lease.lease_token = LeaseToken::new();
    assert!(crate::coordinator_persistence::recover_coordinator(&reopened, &foreign).is_err());

    let durable_lease = reopened
        .read_resource_lease(
            "run-coordinator",
            "cpu-0",
            coordinator.claim().lease.lease_token.as_str(),
        )
        .unwrap()
        .unwrap();
    store.release_resource_lease(&durable_lease).unwrap();
    let stop_command = after_exit.commands[1].clone();
    let mut stale_inbox = fullmag_runtime_control::DurableWorkerInbox::recover(
        open_coordinator_store("receiver restart"),
        after_exit.coordinator.claim().clone(),
    )
    .unwrap();
    let mut worker_effect_called = false;
    assert!(stale_inbox
        .receive(&stop_command, |_| {
            worker_effect_called = true;
            Ok(())
        })
        .is_err());
    assert!(
        !worker_effect_called,
        "worker effect must not run after its lease is released"
    );

    let mut stale_coordinator = after_exit.coordinator;
    let stopped = WorkerEventEnvelope {
        schema_version: WORKER_PROTOCOL_SCHEMA.into(),
        message_id: "event-after-lease-release".into(),
        sequence: 2,
        claim: coordinator.claim().identity(),
        event: WorkerEvent::Stopped,
    };
    assert!(stale_coordinator
        .commit_event(stopped, |transition| {
            crate::coordinator_persistence::commit_transition(&reopened, transition)
                .map(|_| ())
                .map_err(|error| CoordinatorError::Invalid(error.to_string()))
        })
        .is_err());
    assert_eq!(stale_coordinator.phase(), CoordinatorPhase::Stopping);

    // Preserve valid storage checksums while introducing a causal fork. The
    // stream sequences remain valid; recovery must reject the crossed watermark.
    let event_entry = journal
        .iter()
        .find(|entry| entry.direction == FmsCoordinatorJournalDirection::Event)
        .unwrap();
    let mut corrupt = event_entry.clone();
    corrupt.payload["checkpoint"]["command_sequence"] = serde_json::json!(0);
    corrupt.payload_sha256 = canonical_json_sha256(&corrupt.payload);
    let path = directory.join(
        "coordinator-store/runs/run-coordinator/coordinator_journal/event/event-started.json",
    );
    std::fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
    assert!(
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .is_err()
    );
    std::fs::write(&path, serde_json::to_vec(event_entry).unwrap()).unwrap();
    let watermarked = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    let mut lower_watermark = watermarked.clone();
    lower_watermark.revision += 1;
    lower_watermark.tasks[0].coordinator_watermark = Some(FmsCoordinatorWatermark {
        command_sequence: 1,
        event_sequence: 1,
    });
    assert!(store.commit_run_catalog(&lower_watermark).is_err());
    let mut removed_task = watermarked.clone();
    removed_task.revision += 1;
    removed_task.tasks[0].task_id = "task-replaced".into();
    assert!(store.commit_run_catalog(&removed_task).is_err());
    let mut changed_attempt = watermarked.clone();
    changed_attempt.revision += 1;
    changed_attempt.tasks[0].attempt_id = Some("attempt-replaced".into());
    assert!(store.commit_run_catalog(&changed_attempt).is_err());
    let mut removed_genesis = watermarked.clone();
    removed_genesis.revision += 1;
    removed_genesis.tasks[0].coordinator_genesis = None;
    assert!(store.commit_run_catalog(&removed_genesis).is_err());

    let journal_root = directory.join("coordinator-store/runs/run-coordinator/coordinator_journal");
    let stop_entry = reopened
        .read_coordinator_journal("run-coordinator")
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.direction == FmsCoordinatorJournalDirection::Command && entry.sequence == 2
        })
        .unwrap();
    let stop_path = journal_root
        .join("command")
        .join(format!("{}.json", stop_entry.entry_id));
    std::fs::remove_file(&stop_path).unwrap();
    assert!(
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .is_err()
    );
    std::fs::write(&stop_path, serde_json::to_vec(&stop_entry).unwrap()).unwrap();
    for (direction, message_id) in [
        ("command", start.message_id.as_str()),
        ("command", after_exit.commands[1].message_id.as_str()),
        ("event", started.message_id.as_str()),
    ] {
        std::fs::remove_file(
            journal_root
                .join(direction)
                .join(format!("{message_id}.json")),
        )
        .unwrap();
    }
    assert!(reopened
        .read_coordinator_journal("run-coordinator")
        .unwrap()
        .is_empty());
    assert!(
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .is_err()
    );
    let mut catalog = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    catalog.revision += 1;
    catalog.tasks[0].ownership_epoch = Some(2);
    catalog.tasks[0].coordinator_watermark = Some(FmsCoordinatorWatermark::default());
    catalog.tasks[0].coordinator_genesis = None;
    store.commit_run_catalog(&catalog).unwrap();
    assert!(
        crate::coordinator_persistence::recover_coordinator(&reopened, coordinator.claim())
            .is_err()
    );
    let mut catalog = store.read_run_catalog("run-coordinator").unwrap().unwrap();
    catalog.revision += 1;
    catalog.tasks[0].attempt_id = None;
    store.commit_run_catalog(&catalog).unwrap();
    let mut same_epoch_attempt = catalog.clone();
    same_epoch_attempt.revision += 1;
    same_epoch_attempt.tasks[0].attempt_id = Some("attempt-same-epoch".into());
    assert!(store.commit_run_catalog(&same_epoch_attempt).is_err());
}

#[tokio::test]
async fn explicit_project_run_submit_is_durable_and_replays_without_live_session() {
    use fullmag_application::{
        FileProjectRepository, ProjectEnvelope, ProjectId, ProjectSnapshot, RequestedExecution,
        RunId, RunIntent, RunSpecification, StudyId, StudyReference,
    };
    use fullmag_authoring::{
        PrimitiveStageNode, StudyDiscretizationReference, StudyExecutionProfileReference,
        StudyModelReference, StudyOutputPort, StudyPipelineDocument, StudyPipelineNode,
        StudyPipelineNodeSource, StudyPlan, StudyPlanMigrationDefaults, StudyPortDataKind,
        StudyPrimitiveStageKind, StudySolverConfigReference, STUDY_PLAN_SCHEMA_VERSION_V2,
    };
    use fullmag_ir::ProblemIR;
    use fullmag_plan::{
        lower_study_plan_with_catalog, StudyProblemCatalog, StudyProblemCatalogEntry,
    };

    let (app, state, repo_root) = test_router_with_session_store_state().await;
    *state.current_live_state.write().await = None;
    let definition =
        ProjectEnvelope::blank(ProjectId::parse("project-submit").unwrap(), "Submit").unwrap();
    let archive = FileProjectRepository::new()
        .encode_archive(&definition)
        .unwrap();
    let mut study = StudyPlan::from_pipeline(
        "study-submit",
        1,
        &StudyPipelineDocument {
            version: "study_pipeline.v2".into(),
            nodes: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "step:run".into(),
                label: "Run".into(),
                enabled: true,
                notes: None,
                source: Some(StudyPipelineNodeSource::UiAuthored),
                stage_kind: StudyPrimitiveStageKind::Run,
                payload: [("until_seconds".into(), serde_json::json!("8e-12"))]
                    .into_iter()
                    .collect(),
            })],
        },
        &StudyPlanMigrationDefaults {
            model: StudyModelReference {
                model_id: "model:one".into(),
                version: "v1".into(),
            },
            solver_config: StudySolverConfigReference {
                preset_id: "solver:default".into(),
                version: "v1".into(),
            },
            discretization: StudyDiscretizationReference {
                recipe_id: "mesh:default".into(),
                version: "v1".into(),
            },
            execution_profile: StudyExecutionProfileReference {
                profile_id: "exec:auto".into(),
                version: "v1".into(),
            },
        },
    )
    .unwrap();
    study.steps[0].outputs.push(StudyOutputPort {
        port_id: "final_state".into(),
        data_kind: StudyPortDataKind::State,
    });
    study.steps[0].outputs.push(StudyOutputPort {
        port_id: "total_energy".into(),
        data_kind: StudyPortDataKind::Scalar,
    });
    let mut problem = fullmag_ir::ProblemIR::bootstrap_example();
    problem.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:core".into(),
        owner_object: "strip".into(),
        name: "core".into(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [200e-9, 20e-9, 6e-9],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 1,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    });
    let authored_reference =
        fullmag_plan::authored_initial_state_reference(&study.steps[0].step_id, &problem).unwrap();
    study.steps[0].inputs.push(fullmag_authoring::StudyInputPort {
        port_id: "initial_state".into(),
        data_kind: StudyPortDataKind::State,
        required: true,
        source: fullmag_authoring::StudyInputSource::AuthoredInitialState {
            reference: authored_reference,
        },
    });
    let mut foreign_study = study.clone();
    foreign_study.steps[0].inputs[0].source = fullmag_authoring::StudyInputSource::AuthoredInitialState {
        reference: fullmag_plan::authored_initial_state_reference("another-step", &problem).unwrap(),
    };
    assert!(StudyProblemCatalog::from_entries(
        &foreign_study,
        vec![StudyProblemCatalogEntry::from_step(&foreign_study.steps[0], problem.clone())],
    ).is_err());
    let catalog = StudyProblemCatalog::from_entries(
        &study,
        vec![StudyProblemCatalogEntry::from_step(
            &study.steps[0],
            problem.clone(),
        )],
    )
    .unwrap();
    let lowered = lower_study_plan_with_catalog(&study, &catalog).unwrap();
    assert_eq!(lowered.steps[0].until_seconds, Some(8e-12));
    let mut incomplete_study = study.clone();
    incomplete_study.steps[0].until_seconds = None;
    let incomplete_catalog = StudyProblemCatalog::from_entries(
        &incomplete_study,
        vec![StudyProblemCatalogEntry::from_step(
            &incomplete_study.steps[0],
            problem.clone(),
        )],
    )
    .unwrap();
    let incomplete_error = lower_study_plan_with_catalog(&incomplete_study, &incomplete_catalog)
        .expect_err("accepted TimeEvolution must pin its runner horizon");
    assert!(incomplete_error
        .to_string()
        .contains("requires an accepted positive until_seconds"));
    let catalog_value = serde_json::to_value(&catalog).unwrap();
    let mut specification = RunSpecification::new(
        ProjectSnapshot::from_envelope(&definition).unwrap(),
        StudyReference {
            study_id: StudyId::parse("study-submit").unwrap(),
            plan_version: STUDY_PLAN_SCHEMA_VERSION_V2.into(),
            plan_sha256: study.canonical_sha256().unwrap(),
        },
        fullmag_session::canonical_json_sha256(&catalog_value),
        serde_json::json!({}),
        RequestedExecution {
            backend: "fdm".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: Some(fullmag_application::RequestedResourceBudget {
                cpu_millis: 100,
                memory_bytes: 1,
                gpu_memory_bytes: 0,
                storage_bytes: 1,
            }),
        },
    );
    specification.run_id = RunId::parse("run-http-first").unwrap();
    let intent = RunIntent::new("submit-http-test", specification);
    let body = serde_json::json!({
        "archive_base64": base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            archive,
        ),
        "run_intent": intent,
        "study_plan": study,
        "study_problem_catalog": catalog,
        "asset_paths": {},
    })
    .to_string();
    let route = "/v2/persistence/projects/project-submit/runs";
    let submit = |body: String| {
        Request::builder()
            .method(Method::POST)
            .uri(route)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let busy_store =
        fullmag_session::SessionStore::open(state.submit_store_root.as_ref().unwrap()).unwrap();
    let lease = busy_store.write_transaction().unwrap();
    let busy_response = app.clone().oneshot(submit(body.clone())).await.unwrap();
    assert_eq!(busy_response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(busy_response).await["code"], "run_store_busy");
    assert!(busy_store.list_run_intents().unwrap().is_empty());
    drop(lease);
    drop(busy_store);
    let (first, concurrent) = tokio::join!(
        app.clone().oneshot(submit(body.clone())),
        app.clone().oneshot(submit(body.clone())),
    );
    let (first, concurrent) = (first.unwrap(), concurrent.unwrap());
    let (first, concurrent) = if first.status() == StatusCode::CREATED {
        (first, concurrent)
    } else {
        (concurrent, first)
    };
    assert_eq!(first.status(), StatusCode::CREATED);
    let accepted = body_json(first).await;
    match concurrent.status() {
        StatusCode::OK => {
            let replay = body_json(concurrent).await;
            assert_eq!(replay["disposition"], "replayed");
            assert_eq!(replay["run_id"], accepted["run_id"]);
        }
        StatusCode::CONFLICT => {
            assert_eq!(body_json(concurrent).await["code"], "run_store_busy");
        }
        status => panic!("unexpected concurrent submit status: {status}"),
    }
    assert_eq!(accepted["disposition"], "accepted");
    assert_eq!(accepted["execution_state"], "pending_materialization");
    let second = app.clone().oneshot(submit(body.clone())).await.unwrap();
    assert_eq!(second.status(), StatusCode::OK);
    let replayed = body_json(second).await;
    assert_eq!(replayed["disposition"], "replayed");
    assert_eq!(replayed["run_id"], accepted["run_id"]);
    let run_route = format!(
        "/v2/persistence/projects/project-submit/runs/{}",
        accepted["run_id"].as_str().unwrap()
    );
    let get_run = || {
        Request::builder()
            .method(Method::GET)
            .uri(run_route.as_str())
            .body(Body::empty())
            .unwrap()
    };
    let before_materialization = app.clone().oneshot(get_run()).await.unwrap();
    assert_eq!(before_materialization.status(), StatusCode::OK);
    let before_materialization = body_json(before_materialization).await;
    assert_eq!(
        before_materialization["catalog_state"],
        "pending_materialization"
    );
    assert!(before_materialization["tasks"]
        .as_array()
        .unwrap()
        .is_empty());
    let materialization_route = format!(
        "/v2/persistence/projects/project-submit/runs/{}/materialization",
        accepted["run_id"].as_str().unwrap()
    );
    let materialize = || {
        Request::builder()
            .method(Method::POST)
            .uri(materialization_route.as_str())
            .body(Body::empty())
            .unwrap()
    };
    let busy_store =
        fullmag_session::SessionStore::open_existing(state.submit_store_root.as_ref().unwrap())
            .unwrap();
    let lease = busy_store.write_transaction().unwrap();
    let busy_response = app.clone().oneshot(materialize()).await.unwrap();
    assert_eq!(busy_response.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(busy_response).await["code"], "run_store_busy");
    assert!(busy_store
        .read_run_catalog(accepted["run_id"].as_str().unwrap())
        .unwrap()
        .is_none());
    drop(lease);
    drop(busy_store);
    let (first_catalog, concurrent_catalog) = tokio::join!(
        app.clone().oneshot(materialize()),
        app.clone().oneshot(materialize()),
    );
    let (first_catalog, concurrent_catalog) = (first_catalog.unwrap(), concurrent_catalog.unwrap());
    let (first_catalog, concurrent_catalog) = if first_catalog.status() == StatusCode::OK {
        (first_catalog, concurrent_catalog)
    } else {
        (concurrent_catalog, first_catalog)
    };
    assert_eq!(first_catalog.status(), StatusCode::OK);
    let first_catalog = body_json(first_catalog).await;
    match concurrent_catalog.status() {
        StatusCode::OK => assert_eq!(body_json(concurrent_catalog).await, first_catalog),
        StatusCode::CONFLICT => {
            assert_eq!(
                body_json(concurrent_catalog).await["code"],
                "run_store_busy"
            );
        }
        status => panic!("unexpected concurrent materialization status: {status}"),
    }
    assert_eq!(first_catalog["execution_state"], "pending_preparation");
    assert_eq!(first_catalog["catalog_revision"], 1);
    assert_eq!(first_catalog["task_ids"].as_array().unwrap().len(), 1);
    let read_back = app.clone().oneshot(get_run()).await.unwrap();
    assert_eq!(read_back.status(), StatusCode::OK);
    let read_back = body_json(read_back).await;
    assert_eq!(read_back["catalog_state"], "materialized");
    assert_eq!(
        read_back["requested_execution"]["minimum_resources"],
        serde_json::json!({
            "cpu_millis": 100,
            "memory_bytes": 1,
            "gpu_memory_bytes": 0,
            "storage_bytes": 1,
        })
    );
    assert_eq!(read_back["catalog_revision"], 1);
    assert_eq!(read_back["tasks"][0]["lifecycle"], "accepted");
    assert_eq!(read_back["tasks"][0]["readiness"]["state"], "blocked");
    assert_eq!(
        read_back["tasks"][0]["task_id"],
        first_catalog["task_ids"][0]
    );
    let task_id = first_catalog["task_ids"][0].as_str().unwrap();
    let persisted_receipt =
        fullmag_session::SessionStore::open_existing(state.submit_store_root.as_ref().unwrap())
            .unwrap()
            .read_task_preparation_receipt(accepted["run_id"].as_str().unwrap(), task_id)
            .unwrap()
            .expect("accepted FDM task preparation receipt is durable");
    assert_eq!(
        persisted_receipt.payload["plan"]["schema_version"],
        "preparation_plan.v2"
    );
    assert_eq!(
        persisted_receipt.payload["accepted_run_source"]["step_id"],
        persisted_receipt.step_id
    );
    assert_eq!(
        read_back["tasks"][0]["execution"]["step_id"],
        persisted_receipt.step_id
    );
    assert!(read_back["tasks"][0]["execution"]
        .get("materialization")
        .is_none());
    let repeated_catalog = app.clone().oneshot(materialize()).await.unwrap();
    assert_eq!(body_json(repeated_catalog).await, first_catalog);
    let submitted_again = app.clone().oneshot(submit(body.clone())).await.unwrap();
    assert_eq!(submitted_again.status(), StatusCode::OK);
    assert_eq!(
        body_json(submitted_again).await["execution_state"],
        "pending_preparation"
    );
    let mut second_payload: serde_json::Value = serde_json::from_str(&body).unwrap();
    second_payload["run_intent"]["idempotency_key"] = serde_json::json!("submit-http-second");
    second_payload["run_intent"]["specification"]["run_id"] = serde_json::json!("run-http-second");
    let second_run = app
        .clone()
        .oneshot(submit(second_payload.to_string()))
        .await
        .unwrap();
    assert_eq!(second_run.status(), StatusCode::CREATED);
    let second_run = body_json(second_run).await;
    let second_run_id = second_run["run_id"].as_str().unwrap().to_string();
    let second_materialization_route =
        format!("/v2/persistence/projects/project-submit/runs/{second_run_id}/materialization");
    let second_materialization = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(second_materialization_route)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second_materialization.status(), StatusCode::OK);
    let list = |path: String| {
        Request::builder()
            .method(Method::GET)
            .uri(path)
            .body(Body::empty())
            .unwrap()
    };
    let first_page = app
        .clone()
        .oneshot(list(
            "/v2/persistence/projects/project-submit/runs?limit=1".into(),
        ))
        .await
        .unwrap();
    assert_eq!(first_page.status(), StatusCode::OK);
    let first_page = body_json(first_page).await;
    assert_eq!(first_page["runs"].as_array().unwrap().len(), 1);
    let cursor = first_page["next_cursor"].as_str().unwrap();
    let second_page = app
        .clone()
        .oneshot(list(format!(
            "/v2/persistence/projects/project-submit/runs?limit=1&cursor={cursor}"
        )))
        .await
        .unwrap();
    assert_eq!(second_page.status(), StatusCode::OK);
    let second_page = body_json(second_page).await;
    assert_eq!(second_page["runs"].as_array().unwrap().len(), 1);
    assert!(second_page["next_cursor"].is_null());
    assert_ne!(
        first_page["runs"][0]["run_id"],
        second_page["runs"][0]["run_id"]
    );
    let other_project_list = app
        .clone()
        .oneshot(list("/v2/persistence/projects/other-project/runs".into()))
        .await
        .unwrap();
    assert_eq!(
        body_json(other_project_list).await["runs"],
        serde_json::json!([])
    );
    let wrong_project = format!(
        "/v2/persistence/projects/other-project/runs/{}/materialization",
        accepted["run_id"].as_str().unwrap()
    );
    let mismatch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(wrong_project)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::CONFLICT);
    let wrong_read = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(run_route.replace("project-submit", "other-project"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_read.status(), StatusCode::CONFLICT);
    let mut conflicting: serde_json::Value = serde_json::from_str(&body).unwrap();
    conflicting["run_intent"]["specification"]["parameters"] = serde_json::json!({"alpha": 0.5});
    let conflict = app
        .clone()
        .oneshot(submit(conflicting.to_string()))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert!(state.current_live_state.read().await.is_none());
    let store =
        fullmag_session::SessionStore::open_existing(state.submit_store_root.as_ref().unwrap())
            .unwrap();
    assert!(store
        .read_run_intent(accepted["run_id"].as_str().unwrap())
        .unwrap()
        .is_some());
    assert_eq!(
        store
            .read_run_catalog(accepted["run_id"].as_str().unwrap())
            .unwrap()
            .unwrap()
            .tasks
            .len(),
        1
    );
    let accepted_run_id = RunId::parse(accepted["run_id"].as_str().unwrap()).unwrap();
    let accepted_project_id = ProjectId::parse("project-submit").unwrap();
    let snapshot = fullmag_runtime_control::load_accepted_run_snapshot(
        &store,
        &accepted_run_id,
        &accepted_project_id,
    )
    .unwrap();
    assert_eq!(
        fullmag_session::hex_sha256(&snapshot.definition_bytes),
        snapshot.specification.snapshot.definition_sha256
    );
    assert_eq!(snapshot.specification.run_id, accepted_run_id);
    let accepted_study = fullmag_runtime_control::load_accepted_study_snapshot(
        &store,
        &accepted_run_id,
        &accepted_project_id,
    )
    .unwrap();
    assert_eq!(accepted_study.study, study);
    assert_eq!(
        serde_json::to_value(&accepted_study.catalog).unwrap(),
        catalog_value
    );
    let lowered = &accepted_study.lowered;
    let step = &lowered.steps[0];
    let persisted_task = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap()
        .tasks
        .remove(0);
    let expected_legacy = fullmag_session::canonical_json_sha256(&serde_json::json!({
        "schema": "task_input.v1",
        "run_specification_sha256": snapshot.specification.fingerprint().unwrap(),
        "study_catalog_sha256": snapshot.specification.study_catalog_sha256,
        "step": step,
    }));
    assert_eq!(persisted_task.input_fingerprint, expected_legacy);
    assert_eq!(
        persisted_task.lifecycle,
        fullmag_session::FmsTaskLifecycle::Accepted
    );
    assert!(matches!(
        persisted_task.readiness,
        fullmag_session::FmsTaskReadiness::Blocked { .. }
    ));
    let scheduler_e2e = std::env::var("FULLMAG_ACCEPTED_SCHEDULER_E2E").as_deref() == Ok("1");
    let scheduler_pool_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_POOL_E2E").as_deref() == Ok("1");
    let scheduler_discovery_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_DISCOVERY_E2E").as_deref() == Ok("1");
    let scheduler_persistent_cursor_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_PERSISTENT_CURSOR_E2E").as_deref() == Ok("1");
    let scheduler_parallel_resources_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_PARALLEL_RESOURCES_E2E").as_deref() == Ok("1");
    let scheduler_resource_pool_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_RESOURCE_POOL_E2E").as_deref() == Ok("1");
    let scheduler_dynamic_resource_pool_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_DYNAMIC_RESOURCE_POOL_E2E").as_deref() == Ok("1");
    let scheduler_resident_discovery_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_RESIDENT_DISCOVERY_E2E").as_deref() == Ok("1");
    let scheduler_resident_drain_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_RESIDENT_DRAIN_E2E").as_deref() == Ok("1");
    let scheduler_multi_run_e2e = scheduler_pool_e2e || scheduler_discovery_e2e;
    if scheduler_parallel_resources_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("parallel resource E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("parallel resource E2E requires the built accepted worker binary"),
        );
        let scheduler_command = |run_id: &str, resource_id: &str| {
            let mut command = std::process::Command::new(&scheduler_executable);
            command
                .arg("--store-root")
                .arg(store.root())
                .arg("--run-id")
                .arg(run_id)
                .arg("--resource-id")
                .arg(resource_id)
                .arg("--resource-kind")
                .arg("cpu")
                .arg("--cpu-millis")
                .arg("100")
                .arg("--memory-bytes")
                .arg("1048576")
                .arg("--gpu-memory-bytes")
                .arg("0")
                .arg("--storage-bytes")
                .arg("8388608")
                .arg("--worker-executable")
                .arg(&worker_executable)
                .arg("--max-concurrency")
                .arg("2")
                .arg("--max-tasks")
                .arg("1")
                .arg("--max-idle-polls")
                .arg("0")
                .arg("--idle-poll-milliseconds")
                .arg("10")
                .arg("--worker-timeout-seconds")
                .arg("30")
                .arg("--heartbeat-interval-milliseconds")
                .arg("250")
                .arg("--max-automatic-retries")
                .arg("0")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            command
        };
        let mut first = scheduler_command(accepted_run_id.as_str(), "cpu-parallel-a")
            .spawn()
            .expect("spawn first parallel accepted scheduler");
        let first_running_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let lifecycle = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if lifecycle == fullmag_session::FmsTaskLifecycle::Running {
                break;
            }
            if std::time::Instant::now() >= first_running_deadline {
                let _ = first.kill();
                let output = first.wait_with_output().unwrap();
                panic!(
                    "first scheduler did not reach Running: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        let conflict = scheduler_command(&second_run_id, "cpu-parallel-a")
            .output()
            .expect("run conflicting scheduler against occupied resource");
        assert!(!conflict.status.success());
        assert!(
            String::from_utf8_lossy(&conflict.stderr)
                .contains("resource already has an active lease"),
            "same-resource rejection must come from durable lease fencing: {}",
            String::from_utf8_lossy(&conflict.stderr)
        );

        let contention_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let writer_contention = loop {
            match store.write_transaction() {
                Ok(transaction) => break transaction,
                Err(error)
                    if error
                        .chain()
                        .any(|cause| cause.is::<fullmag_session::StoreWriterBusy>())
                        && std::time::Instant::now() < contention_deadline =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("acquire deterministic writer contention: {error:#}"),
            }
        };
        let mut second = scheduler_command(&second_run_id, "cpu-parallel-b")
            .spawn()
            .expect("spawn second parallel accepted scheduler");
        std::thread::sleep(std::time::Duration::from_millis(250));
        drop(writer_contention);
        let overlap_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let first_lifecycle = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            let second_lifecycle = store
                .read_run_catalog(&second_run_id)
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if first_lifecycle == fullmag_session::FmsTaskLifecycle::Running
                && second_lifecycle == fullmag_session::FmsTaskLifecycle::Running
            {
                break;
            }
            if std::time::Instant::now() >= overlap_deadline {
                let _ = first.kill();
                let _ = second.kill();
                let first_output = first.wait_with_output().unwrap();
                let second_output = second.wait_with_output().unwrap();
                panic!(
                    "parallel schedulers did not overlap; first={}, second={}",
                    String::from_utf8_lossy(&first_output.stderr),
                    String::from_utf8_lossy(&second_output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let first_output = first.wait_with_output().unwrap();
        let second_output = second.wait_with_output().unwrap();
        assert!(
            first_output.status.success(),
            "first parallel scheduler failed: {}",
            String::from_utf8_lossy(&first_output.stderr)
        );
        assert!(
            second_output.status.success(),
            "second parallel scheduler failed: {}",
            String::from_utf8_lossy(&second_output.stderr)
        );
        for output in [&first_output, &second_output] {
            let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(summary["status"], "completed");
            assert_eq!(summary["scheduled_count"], 1);
            assert_eq!(summary["executed"][0]["worker"]["status"], "completed");
        }
        for run_id in [accepted_run_id.as_str(), second_run_id.as_str()] {
            let catalog = store.read_run_catalog(run_id).unwrap().unwrap();
            let task = catalog.tasks.first().unwrap();
            assert_eq!(task.lifecycle, fullmag_session::FmsTaskLifecycle::Succeeded);
            assert!(store
                .read_active_resource_lease_for_task(run_id, task.task_id.as_str())
                .unwrap()
                .is_none());
        }
        assert_eq!(
            std::fs::read_dir(store.root().join("supervisor-slots"))
                .unwrap()
                .count(),
            0,
            "clean process exits must release every supervisor slot"
        );
        return;
    }
    if scheduler_dynamic_resource_pool_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("dynamic resource pool E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("dynamic resource pool E2E requires the built accepted worker binary"),
        );
        let publisher_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_RESOURCE_POOL_E2E_BIN")
                .expect("dynamic resource pool E2E requires the built resource pool binary"),
        );
        let pool_id = "dynamic-resource-pool-e2e";
        let resource_offer = |resource_id: &str| {
            serde_json::json!({
                "resource_id": resource_id,
                "kind": "cpu",
                "budget": {
                    "cpu_millis": 100,
                    "memory_bytes": 1048576,
                    "gpu_memory_bytes": 0,
                    "storage_bytes": 8388608,
                },
            })
            .to_string()
        };
        let publish = |expected_generation: u64, resource: Option<&str>| {
            let mut command = std::process::Command::new(&publisher_executable);
            command
                .arg("--store-root")
                .arg(store.root())
                .arg("--pool-id")
                .arg(pool_id)
                .arg("--expected-generation")
                .arg(expected_generation.to_string());
            if let Some(resource) = resource {
                command
                    .arg("--resource-offer")
                    .arg(resource_offer(resource));
            }
            let output = command.output().expect("publish scheduler resource pool");
            assert!(
                output.status.success(),
                "resource pool publication failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
        };
        let empty = publish(0, None);
        assert_eq!(empty["generation"], 1);
        assert_eq!(empty["resource_count"], 0);

        let scheduler = std::process::Command::new(&scheduler_executable)
            .arg("--store-root")
            .arg(store.root())
            .arg("--discover-runs")
            .arg("true")
            .arg("--pool-id")
            .arg(pool_id)
            .arg("--resident")
            .arg("true")
            .arg("--discover-resources")
            .arg("true")
            .arg("--worker-executable")
            .arg(&worker_executable)
            .arg("--max-concurrency")
            .arg("2")
            .arg("--max-tasks")
            .arg("2")
            .arg("--max-idle-polls")
            .arg("0")
            .arg("--idle-poll-milliseconds")
            .arg("20")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("250")
            .arg("--max-automatic-retries")
            .arg("0")
            .env(
                "FULLMAG_TEST_ACCEPTED_WORKER_AFTER_STARTED_DELAY_MS",
                "1000",
            )
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn dynamic resource pool scheduler");
        let mut scheduler = KillOnDropChild::new(scheduler);
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(
            scheduler.try_wait().unwrap().is_none(),
            "scheduler exited while the durable resource pool was empty"
        );
        let first = publish(1, Some("cpu-dynamic-a"));
        assert_eq!(first["generation"], 2);

        let running_deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let first_lifecycle = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            let second_lifecycle = store
                .read_run_catalog(&second_run_id)
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if first_lifecycle == fullmag_session::FmsTaskLifecycle::Running
                || second_lifecycle == fullmag_session::FmsTaskLifecycle::Running
            {
                break;
            }
            if std::time::Instant::now() >= running_deadline {
                let _ = scheduler.kill();
                let output = scheduler.wait_with_output().unwrap();
                panic!(
                    "dynamic resource scheduler did not start resource A: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let second = publish(2, Some("cpu-dynamic-b"));
        assert_eq!(second["generation"], 3);

        let output = scheduler.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "dynamic resource pool scheduler failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["status"], "completed");
        assert_eq!(summary["scheduled_count"], 2);
        assert_eq!(summary["resource_source"], "store");
        assert_eq!(summary["resource_pool_generation"], 3);
        assert_eq!(
            summary["resource_ids"],
            serde_json::json!(["cpu-dynamic-a", "cpu-dynamic-b"])
        );
        let executed_resources = summary["executed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["resource_id"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(
            executed_resources,
            ["cpu-dynamic-a", "cpu-dynamic-b"]
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
        );
        for run_id in [accepted_run_id.as_str(), second_run_id.as_str()] {
            let catalog = store.read_run_catalog(run_id).unwrap().unwrap();
            assert_eq!(
                catalog.tasks[0].lifecycle,
                fullmag_session::FmsTaskLifecycle::Succeeded
            );
            assert!(store
                .read_active_resource_lease_for_task(run_id, catalog.tasks[0].task_id.as_str(),)
                .unwrap()
                .is_none());
        }
        return;
    }
    if scheduler_resource_pool_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("resource pool E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("resource pool E2E requires the built accepted worker binary"),
        );
        let resource_offer = |resource_id: &str| {
            serde_json::json!({
                "resource_id": resource_id,
                "kind": "cpu",
                "budget": {
                    "cpu_millis": 100,
                    "memory_bytes": 1048576,
                    "gpu_memory_bytes": 0,
                    "storage_bytes": 8388608,
                },
            })
            .to_string()
        };
        let mut scheduler = std::process::Command::new(&scheduler_executable)
            .arg("--store-root")
            .arg(store.root())
            .arg("--run-id")
            .arg(accepted_run_id.as_str())
            .arg("--run-id")
            .arg(&second_run_id)
            .arg("--resource-offer")
            .arg(resource_offer("cpu-pool-a"))
            .arg("--resource-offer")
            .arg(resource_offer("cpu-pool-b"))
            .arg("--worker-executable")
            .arg(&worker_executable)
            .arg("--max-concurrency")
            .arg("2")
            .arg("--max-tasks")
            .arg("2")
            .arg("--max-idle-polls")
            .arg("0")
            .arg("--idle-poll-milliseconds")
            .arg("10")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("250")
            .arg("--max-automatic-retries")
            .arg("0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn bounded resource pool scheduler");
        let overlap_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let first_lifecycle = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            let second_lifecycle = store
                .read_run_catalog(&second_run_id)
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if first_lifecycle == fullmag_session::FmsTaskLifecycle::Running
                && second_lifecycle == fullmag_session::FmsTaskLifecycle::Running
            {
                break;
            }
            if std::time::Instant::now() >= overlap_deadline {
                let _ = scheduler.kill();
                let output = scheduler.wait_with_output().unwrap();
                let first_receipts = store
                    .list_worker_process_exit_receipts(accepted_run_id.as_str())
                    .unwrap();
                let second_receipts = store
                    .list_worker_process_exit_receipts(&second_run_id)
                    .unwrap();
                panic!(
                    "resource pool tasks did not overlap (first={first_lifecycle:?}, second={second_lifecycle:?}, first_receipts={first_receipts:?}, second_receipts={second_receipts:?}, status={}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let output = scheduler.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "resource pool scheduler failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["status"], "completed");
        assert_eq!(summary["scheduled_count"], 2);
        assert_eq!(summary["resource_count"], 2);
        assert_eq!(
            summary["resource_ids"],
            serde_json::json!(["cpu-pool-a", "cpu-pool-b"])
        );
        let executed_resources = summary["executed"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["resource_id"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>();
        let expected_resources = ["cpu-pool-a", "cpu-pool-b"]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(executed_resources, expected_resources);
        for run_id in [accepted_run_id.as_str(), second_run_id.as_str()] {
            let catalog = store.read_run_catalog(run_id).unwrap().unwrap();
            let task = catalog.tasks.first().unwrap();
            assert_eq!(task.lifecycle, fullmag_session::FmsTaskLifecycle::Succeeded);
            assert!(store
                .read_active_resource_lease_for_task(run_id, task.task_id.as_str())
                .unwrap()
                .is_none());
        }
        return;
    }
    if scheduler_resident_discovery_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("resident discovery E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("resident discovery E2E requires the built accepted worker binary"),
        );
        let scheduler = std::process::Command::new(&scheduler_executable)
            .arg("--store-root")
            .arg(store.root())
            .arg("--discover-runs")
            .arg("true")
            .arg("--pool-id")
            .arg("resident-discovery-e2e")
            .arg("--resident")
            .arg("true")
            .arg("--resource-id")
            .arg("cpu-resident-e2e")
            .arg("--resource-kind")
            .arg("cpu")
            .arg("--cpu-millis")
            .arg("100")
            .arg("--memory-bytes")
            .arg("1048576")
            .arg("--gpu-memory-bytes")
            .arg("0")
            .arg("--storage-bytes")
            .arg("8388608")
            .arg("--worker-executable")
            .arg(&worker_executable)
            .arg("--max-concurrency")
            .arg("1")
            .arg("--max-tasks")
            .arg("3")
            .arg("--max-idle-polls")
            .arg("0")
            .arg("--idle-poll-milliseconds")
            .arg("20")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("250")
            .arg("--max-automatic-retries")
            .arg("0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn resident accepted scheduler");
        let mut scheduler = KillOnDropChild::new(scheduler);
        let initial_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let first = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            let second = store
                .read_run_catalog(&second_run_id)
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if first == fullmag_session::FmsTaskLifecycle::Succeeded
                && second == fullmag_session::FmsTaskLifecycle::Succeeded
            {
                break;
            }
            if std::time::Instant::now() >= initial_deadline {
                let _ = scheduler.kill();
                let output = scheduler.wait_with_output().unwrap();
                panic!(
                    "resident scheduler did not finish initial runs: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
        assert!(
            scheduler.try_wait().unwrap().is_none(),
            "resident scheduler exited during an idle gap"
        );

        let mut third_payload: serde_json::Value = serde_json::from_str(&body).unwrap();
        third_payload["run_intent"]["idempotency_key"] =
            serde_json::json!("submit-http-resident-third");
        third_payload["run_intent"]["specification"]["run_id"] =
            serde_json::json!("run-http-resident-third");
        let third_body = third_payload.to_string();
        let third_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let third_run = loop {
            let response = app
                .clone()
                .oneshot(submit(third_body.clone()))
                .await
                .unwrap();
            let status = response.status();
            let response = body_json(response).await;
            if status == StatusCode::CREATED {
                break response;
            }
            if status == StatusCode::CONFLICT
                && response["code"] == "run_store_busy"
                && std::time::Instant::now() < third_deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            }
            panic!("late resident run submission failed with {status}: {response}");
        };
        let third_run_id = third_run["run_id"].as_str().unwrap().to_string();
        let third_materialization = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!(
                        "/v2/persistence/projects/project-submit/runs/{third_run_id}/materialization"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(third_materialization.status(), StatusCode::OK);

        let completion_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            if scheduler.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= completion_deadline {
                let _ = scheduler.kill();
                let output = scheduler.wait_with_output().unwrap();
                panic!(
                    "resident scheduler did not consume the late run: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let output = scheduler.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "resident scheduler failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["status"], "completed");
        assert_eq!(summary["resident"], true);
        assert_eq!(summary["scheduled_count"], 3);
        assert!(summary["idle_poll_count"].as_u64().unwrap() > 0);
        assert!(summary["run_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == &serde_json::json!(third_run_id)));
        let third_catalog = store.read_run_catalog(&third_run_id).unwrap().unwrap();
        assert_eq!(
            third_catalog.tasks[0].lifecycle,
            fullmag_session::FmsTaskLifecycle::Succeeded
        );
        assert_eq!(summary["pool_checkpoint_sequence"], 3);
        return;
    }
    if scheduler_resident_drain_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("resident drain E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("resident drain E2E requires the built accepted worker binary"),
        );
        let mut command = std::process::Command::new(&scheduler_executable);
        command
            .arg("--store-root")
            .arg(store.root())
            .arg("--discover-runs")
            .arg("true")
            .arg("--pool-id")
            .arg("resident-drain-e2e")
            .arg("--resident")
            .arg("true")
            .arg("--resource-id")
            .arg("cpu-resident-drain-e2e")
            .arg("--resource-kind")
            .arg("cpu")
            .arg("--cpu-millis")
            .arg("100")
            .arg("--memory-bytes")
            .arg("1048576")
            .arg("--gpu-memory-bytes")
            .arg("0")
            .arg("--storage-bytes")
            .arg("8388608")
            .arg("--worker-executable")
            .arg(&worker_executable)
            .arg("--max-concurrency")
            .arg("1")
            .arg("--max-tasks")
            .arg("0")
            .arg("--max-idle-polls")
            .arg("0")
            .arg("--idle-poll-milliseconds")
            .arg("20")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("250")
            .arg("--max-automatic-retries")
            .arg("0")
            .env(
                "FULLMAG_TEST_ACCEPTED_WORKER_AFTER_STARTED_DELAY_MS",
                "1500",
            )
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NEW_PROCESS_GROUP);
        }
        let scheduler = command
            .spawn()
            .expect("spawn resident drain accepted scheduler");
        let mut scheduler = KillOnDropChild::new(scheduler);
        let running_deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let first = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap()
                .tasks[0]
                .lifecycle;
            if first == fullmag_session::FmsTaskLifecycle::Running {
                break;
            }
            if let Some(status) = scheduler.try_wait().unwrap() {
                let output = scheduler.wait_with_output().unwrap();
                panic!(
                    "resident drain scheduler exited before Running ({status}): {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
            if std::time::Instant::now() >= running_deadline {
                panic!("resident drain scheduler did not reach Running");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        request_graceful_shutdown(&scheduler).expect("request scheduler drain");
        let output = scheduler.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "resident drain scheduler failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["status"], "drained");
        assert_eq!(summary["resident"], true);
        assert_eq!(summary["shutdown_requested"], true);
        assert_eq!(summary["max_tasks"], serde_json::Value::Null);
        assert_eq!(summary["scheduled_count"], 1);
        let first = store
            .read_run_catalog(accepted_run_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(
            first.tasks[0].lifecycle,
            fullmag_session::FmsTaskLifecycle::Succeeded
        );
        let second = store.read_run_catalog(&second_run_id).unwrap().unwrap();
        assert_eq!(
            second.tasks[0].lifecycle,
            fullmag_session::FmsTaskLifecycle::Accepted
        );
        assert!(store
            .read_active_resource_lease_for_task(
                accepted_run_id.as_str(),
                first.tasks[0].task_id.as_str(),
            )
            .unwrap()
            .is_none());
        return;
    }
    if scheduler_e2e || scheduler_multi_run_e2e || scheduler_persistent_cursor_e2e {
        let scheduler_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                .expect("scheduler E2E requires the built accepted scheduler binary"),
        );
        let worker_executable = std::path::PathBuf::from(
            std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN")
                .expect("scheduler E2E requires the built accepted worker binary"),
        );
        let mut scheduler = std::process::Command::new(&scheduler_executable);
        scheduler.arg("--store-root").arg(store.root());
        if scheduler_discovery_e2e {
            scheduler.arg("--discover-runs").arg("true");
        } else {
            scheduler.arg("--run-id").arg(accepted_run_id.as_str());
        }
        if scheduler_pool_e2e || scheduler_persistent_cursor_e2e {
            scheduler.arg("--run-id").arg(&second_run_id);
        }
        if scheduler_persistent_cursor_e2e {
            scheduler.arg("--pool-id").arg("scheduler-persistent-e2e");
        }
        let output = scheduler
            .arg("--resource-id")
            .arg("cpu-scheduler-e2e")
            .arg("--resource-kind")
            .arg("cpu")
            .arg("--cpu-millis")
            .arg("100")
            .arg("--memory-bytes")
            .arg("1048576")
            .arg("--gpu-memory-bytes")
            .arg("0")
            .arg("--storage-bytes")
            .arg("8388608")
            .arg("--worker-executable")
            .arg(&worker_executable)
            .arg("--max-concurrency")
            .arg("1")
            .arg("--max-tasks")
            .arg(if scheduler_multi_run_e2e { "3" } else { "1" })
            .arg("--max-idle-polls")
            .arg(if scheduler_multi_run_e2e { "1" } else { "0" })
            .arg("--idle-poll-milliseconds")
            .arg("10")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("500")
            .arg("--max-automatic-retries")
            .arg("0")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .expect("run the built accepted scheduler");
        assert!(
            output.status.success(),
            "accepted scheduler E2E failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(summary["status"], "completed");
        assert_eq!(
            summary["scheduled_count"],
            if scheduler_multi_run_e2e { 2 } else { 1 }
        );
        assert_eq!(
            summary["run_source"],
            if scheduler_discovery_e2e {
                "store"
            } else {
                "explicit"
            }
        );
        assert_eq!(summary["executed"][0]["run_id"], accepted_run_id.as_str());
        assert_eq!(
            summary["executed"][0]["task_id"],
            persisted_task.task_id.as_str()
        );
        assert_eq!(summary["executed"][0]["step_id"], step.step_id.as_str());
        assert_eq!(summary["executed"][0]["admission"], "admitted");
        assert_eq!(summary["executed"][0]["worker"]["status"], "completed");
        if scheduler_persistent_cursor_e2e {
            assert_eq!(summary["pool_id"], "scheduler-persistent-e2e");
            assert_eq!(summary["pool_checkpoint_sequence"], 1);
        }
        let catalog = store
            .read_run_catalog(accepted_run_id.as_str())
            .unwrap()
            .unwrap();
        let task = catalog
            .tasks
            .iter()
            .find(|task| task.task_id == persisted_task.task_id)
            .unwrap();
        assert_eq!(task.lifecycle, fullmag_session::FmsTaskLifecycle::Succeeded);
        assert_eq!(task.ownership_epoch, Some(1));
        assert!(!task.artifact_ids.is_empty());
        assert!(store
            .read_active_resource_lease_for_task(
                accepted_run_id.as_str(),
                persisted_task.task_id.as_str()
            )
            .unwrap()
            .is_none());
        if scheduler_persistent_cursor_e2e {
            let second_output = std::process::Command::new(&scheduler_executable)
                .arg("--store-root")
                .arg(store.root())
                .arg("--run-id")
                .arg(accepted_run_id.as_str())
                .arg("--run-id")
                .arg(&second_run_id)
                .arg("--pool-id")
                .arg("scheduler-persistent-e2e")
                .arg("--resource-id")
                .arg("cpu-scheduler-e2e")
                .arg("--resource-kind")
                .arg("cpu")
                .arg("--cpu-millis")
                .arg("100")
                .arg("--memory-bytes")
                .arg("1048576")
                .arg("--gpu-memory-bytes")
                .arg("0")
                .arg("--storage-bytes")
                .arg("8388608")
                .arg("--worker-executable")
                .arg(&worker_executable)
                .arg("--max-concurrency")
                .arg("1")
                .arg("--max-tasks")
                .arg("1")
                .arg("--max-idle-polls")
                .arg("0")
                .arg("--idle-poll-milliseconds")
                .arg("10")
                .arg("--worker-timeout-seconds")
                .arg("30")
                .arg("--heartbeat-interval-milliseconds")
                .arg("500")
                .arg("--max-automatic-retries")
                .arg("0")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .output()
                .expect("restart the accepted scheduler with its durable cursor");
            assert!(
                second_output.status.success(),
                "accepted scheduler cursor restart E2E failed: {}",
                String::from_utf8_lossy(&second_output.stderr)
            );
            let second_summary: serde_json::Value =
                serde_json::from_slice(&second_output.stdout).unwrap();
            assert_eq!(second_summary["scheduled_count"], 1);
            assert_eq!(second_summary["pool_checkpoint_sequence"], 2);
            assert_eq!(
                second_summary["executed"][0]["run_id"],
                second_run_id.as_str()
            );
            assert_eq!(
                second_summary["executed"][0]["worker"]["status"],
                "completed"
            );
            let checkpoint = store
                .read_scheduler_pool_checkpoint("scheduler-persistent-e2e")
                .unwrap()
                .unwrap();
            assert_eq!(checkpoint.sequence, 2);
            assert_eq!(
                checkpoint.next_run_id.as_deref(),
                Some(accepted_run_id.as_str())
            );
            let second_catalog = store.read_run_catalog(&second_run_id).unwrap().unwrap();
            let second_task = second_catalog.tasks.first().unwrap();
            assert_eq!(
                second_task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Succeeded
            );
            assert!(store
                .read_active_resource_lease_for_task(&second_run_id, second_task.task_id.as_str())
                .unwrap()
                .is_none());
        }
        if scheduler_multi_run_e2e {
            let second_catalog = store.read_run_catalog(&second_run_id).unwrap().unwrap();
            let second_task = second_catalog.tasks.first().unwrap();
            assert_eq!(summary["run_id"], serde_json::Value::Null);
            assert_eq!(
                summary["run_ids"],
                serde_json::json!([accepted_run_id.as_str(), second_run_id.as_str()])
            );
            assert_eq!(summary["idle_poll_count"], 1);
            assert_eq!(summary["executed"][1]["run_id"], second_run_id.as_str());
            assert_eq!(
                summary["executed"][1]["task_id"],
                second_task.task_id.as_str()
            );
            assert_eq!(summary["executed"][1]["admission"], "admitted");
            assert_eq!(summary["executed"][1]["worker"]["status"], "completed");
            assert_eq!(
                second_task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Succeeded
            );
            assert!(store
                .read_active_resource_lease_for_task(&second_run_id, second_task.task_id.as_str())
                .unwrap()
                .is_none());
        }
        return;
    }
    let revision_before_invalid_queue = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap()
        .revision;
    let unexpected_input = fullmag_application::ResolvedInput {
        source: "unexpected-artifact".into(),
        content_sha256: "a".repeat(64),
        study_artifact: None,
    };
    assert!(fullmag_runtime_control::queue_accepted_study_task(
        &store,
        &accepted_project_id,
        &accepted_run_id,
        &step.step_id,
        [("undeclared_port".into(), unexpected_input)]
            .into_iter()
            .collect(),
    )
    .is_err());
    let unchanged_catalog = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap();
    assert_eq!(unchanged_catalog.revision, revision_before_invalid_queue);
    let unchanged_task = unchanged_catalog
        .tasks
        .iter()
        .find(|entry| entry.task_id == persisted_task.task_id)
        .unwrap();
    assert_eq!(
        unchanged_task.lifecycle,
        fullmag_session::FmsTaskLifecycle::Accepted
    );
    assert!(matches!(
        unchanged_task.readiness,
        fullmag_session::FmsTaskReadiness::Blocked { .. }
    ));
    let queued = fullmag_runtime_control::queue_accepted_study_task(
        &store,
        &accepted_project_id,
        &accepted_run_id,
        &step.step_id,
        Default::default(),
    )
    .unwrap();
    let queued_replay = fullmag_runtime_control::queue_accepted_study_task(
        &store,
        &accepted_project_id,
        &accepted_run_id,
        &step.step_id,
        Default::default(),
    )
    .unwrap();
    assert_eq!(queued.task, queued_replay.task);
    assert_eq!(queued.resolved_inputs, queued_replay.resolved_inputs);
    assert!(queued.resolved_inputs.is_empty(), "authored state has no CAS input");
    assert_eq!(queued.step_id, step.step_id);
    let queued_inputs = queued.resolved_inputs;
    let mut task = queued.task;
    assert_eq!(task.lifecycle, fullmag_application::TaskLifecycle::Queued);
    let queued_catalog_task = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap()
        .tasks
        .into_iter()
        .find(|entry| entry.task_id == task.task_id.as_str())
        .unwrap();
    assert_eq!(
        queued_catalog_task.lifecycle,
        fullmag_session::FmsTaskLifecycle::Queued
    );
    assert_eq!(
        queued_catalog_task.readiness,
        fullmag_session::FmsTaskReadiness::Ready
    );
    let revision_before_wrong_device = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap()
        .revision;
    let mut gpu_task = task.clone();
    let gpu_claim = gpu_task
        .claim(
            fullmag_application::ResourceLease::new(
                "gpu-study",
                fullmag_application::ResourceKind::Gpu,
                fullmag_application::ResourceBudget {
                    cpu_millis: 100,
                    memory_bytes: 1,
                    gpu_memory_bytes: 1024,
                    storage_bytes: 64 * 1024,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert!(
        fullmag_runtime_control::commit_claimed_task_admission(&store, &gpu_task, &gpu_claim,)
            .is_err()
    );
    let after_wrong_device = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap();
    assert_eq!(after_wrong_device.revision, revision_before_wrong_device);
    let still_queued = after_wrong_device
        .tasks
        .iter()
        .find(|entry| entry.task_id == task.task_id.as_str())
        .unwrap();
    assert_eq!(
        still_queued.lifecycle,
        fullmag_session::FmsTaskLifecycle::Queued
    );
    assert!(still_queued.attempt_id.is_none());
    let claim = task
        .claim(
            fullmag_application::ResourceLease::new(
                "cpu-study",
                fullmag_application::ResourceKind::Cpu,
                fullmag_application::ResourceBudget {
                    cpu_millis: 100,
                    memory_bytes: 1,
                    gpu_memory_bytes: 0,
                    storage_bytes: 4 * 1024 * 1024,
                },
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(
        fullmag_runtime_control::commit_claimed_task_admission(&store, &task, &claim).unwrap(),
        fullmag_session::TaskAdmissionCommitDisposition::Admitted
    );
    assert_eq!(
        fullmag_runtime_control::commit_claimed_task_admission(&store, &task, &claim).unwrap(),
        fullmag_session::TaskAdmissionCommitDisposition::Replayed
    );
    let live_receipt = fullmag_application::materialize_fdm_preparation_from_problem(
        "prep-study",
        1,
        &problem,
        &serde_json::json!({}),
    )
    .unwrap();
    assert!(
        live_receipt
            .clone()
            .bind_to_accepted_run(&snapshot.specification, &step.step_id)
            .is_err(),
        "a Live receipt cannot be rebound into an accepted run"
    );
    assert!(
        accepted_study
            .resolve_task_input(
                &task,
                &claim,
                &step.step_id,
                live_receipt.clone(),
                Default::default(),
            )
            .is_err(),
        "an unbound live preparation receipt must not enter an accepted run"
    );
    let mut legacy_bound_receipt = live_receipt.clone();
    legacy_bound_receipt.accepted_run_source = Some(
        fullmag_application::AcceptedRunPreparationSource::for_study_step(
            &snapshot.specification,
            &step.step_id,
            live_receipt.plan.problem_fingerprint.clone(),
        )
        .unwrap(),
    );
    legacy_bound_receipt.validate().unwrap();
    assert!(
        accepted_study
            .bind_preparation_receipt(&step.step_id, legacy_bound_receipt)
            .is_ok(),
        "a previously bound v1 receipt remains readable when its RunSpec identity matches"
    );
    let materialized_receipt = accepted_study
        .materialize_fdm_preparation_receipt(
            format!("prep-{}", task.task_id.as_str()),
            &step.step_id,
        )
        .unwrap();
    let receipt = accepted_study
        .read_task_preparation_receipt(&store, task.task_id.as_str())
        .unwrap();
    assert_eq!(receipt, materialized_receipt);
    assert_eq!(receipt.plan.scene_revision, None);
    assert!(receipt.accepted_run_source.is_some());
    let recovered_claim = fullmag_runtime_control::load_current_task_claim(
        &store,
        &task.run_id,
        task.task_id.as_str(),
    )
    .unwrap();
    assert_eq!(recovered_claim, claim);
    let mut wrong_source_receipt = receipt.clone();
    wrong_source_receipt.plan.problem_fingerprint = format!("sha256:{}", "a".repeat(64));
    assert!(
        accepted_study
            .bind_preparation_receipt(&step.step_id, wrong_source_receipt)
            .is_err(),
        "accepted snapshot must reject a receipt for another ProblemIR"
    );
    let receipt = accepted_study
        .bind_preparation_receipt(&step.step_id, receipt)
        .unwrap();
    let resolved = accepted_study
        .resolve_task_input_from_store(&store, &task, &claim, &step.step_id, queued_inputs.clone())
        .unwrap();
    let mut coordinator = fullmag_application::DurableWorkerCoordinator::new(
        fullmag_application::WorkerCoordinator::new(task.clone(), claim.clone()).unwrap(),
    );
    let prepare_envelope = fullmag_runtime_control::publish_accepted_task_prepare(
        &store,
        &accepted_study,
        &mut coordinator,
        &step.step_id,
        queued_inputs,
    )
    .unwrap();
    assert_eq!(prepare_envelope.sequence, 1);
    let prepared_input = match &prepare_envelope.command {
        fullmag_application::WorkerCommand::Prepare { resolved_input } => resolved_input,
        command => panic!("expected durable Prepare command, got {command:?}"),
    };
    assert_eq!(prepared_input, &resolved);
    let worker_step = fullmag_runtime_control::load_accepted_worker_step(
        &store,
        &accepted_project_id,
        &prepare_envelope,
    )
    .expect("worker can rehydrate its accepted study step from durable identities");
    assert_eq!(worker_step.step_id, step.step_id);
    assert_eq!(worker_step.claim, claim);
    assert_eq!(
        worker_step.problem,
        *accepted_study.catalog.entries()[0].problem()
    );
    assert_eq!(
        worker_step.execution_plan,
        step.execution_plan.clone().expect("planned step")
    );
    assert_eq!(worker_step.until_seconds, step.until_seconds);

    let accepted_execution_plan = worker_step.execution_plan.clone();
    let state_layout =
        fullmag_runner::study_magnetization_layout_for_plan(&accepted_execution_plan).unwrap();
    let state_values = match &accepted_execution_plan.backend_plan {
        fullmag_ir::BackendPlanIR::Fdm(fdm) => {
            vec![[0.6, 0.8, 0.0]; fdm.initial_magnetization.len()]
        }
        _ => panic!("accepted worker fixture must use the supported FDM lane"),
    };
    assert!(!state_values.is_empty());
    let execution_plan_with_input = fullmag_runner::materialize_study_magnetization_input(
        &accepted_execution_plan,
        &state_layout,
        &state_values,
    )
    .unwrap();
    let mut expected_execution_plan = accepted_execution_plan.clone();
    if let fullmag_ir::BackendPlanIR::Fdm(fdm) = &mut expected_execution_plan.backend_plan {
        fdm.initial_magnetization = state_values.clone();
    }
    assert_eq!(execution_plan_with_input, expected_execution_plan);

    let mut mismatched_layout = state_layout.clone();
    mismatched_layout["attempt"] = serde_json::json!("another-space");
    assert!(fullmag_runner::materialize_study_magnetization_input(
        &accepted_execution_plan,
        &mismatched_layout,
        &state_values,
    )
    .is_err());
    assert!(fullmag_runner::materialize_study_magnetization_input(
        &accepted_execution_plan,
        &state_layout,
        &state_values[..state_values.len() - 1],
    )
    .is_err());
    let mut non_finite_state = state_values.clone();
    non_finite_state[0][0] = f64::NAN;
    assert!(fullmag_runner::materialize_study_magnetization_input(
        &accepted_execution_plan,
        &state_layout,
        &non_finite_state,
    )
    .is_err());

    let state_identity = fullmag_application::study_state_layout_sha256(&state_layout).unwrap();
    let input_state_bytes = serde_json::to_vec(&serde_json::json!({
        "observable": "m",
        "unit": "1",
        "step": 8,
        "time": 8.0e-12,
        "solver_dt": 1.0e-12,
        "layout": state_layout,
        "provenance": { "source": "accepted-step-output" },
        "state_identity": {
            "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
            "backend": "fdm",
            "layout_sha256": state_identity,
            "sample_count": state_values.len(),
        },
        "values": state_values,
    }))
    .unwrap();
    let input_object_ref = store.cas().put(&input_state_bytes).unwrap();
    let input_artifact = fullmag_application::ResolvedStudyArtifact {
        artifact_id: "artifact-upstream-state".into(),
        object_ref: input_object_ref.clone(),
        data_kind: "state".into(),
        codec_id: fullmag_application::STUDY_MAGNETIZATION_CODEC_ID.into(),
        codec_version: fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION.into(),
    };
    let resolved_inputs = std::collections::BTreeMap::from([(
        "initial_state".into(),
        fullmag_application::ResolvedInput {
            source: input_artifact.artifact_id.clone(),
            content_sha256: input_object_ref,
            study_artifact: Some(input_artifact),
        },
    )]);
    let declared_inputs = [fullmag_authoring::StudyInputPort {
        port_id: "initial_state".into(),
        data_kind: fullmag_authoring::StudyPortDataKind::State,
        required: true,
        source: fullmag_authoring::StudyInputSource::StepOutput {
            step_id: "upstream".into(),
            port: "final_state".into(),
            case_id: "default".into(),
        },
    }];
    assert_eq!(
        crate::accepted_study_worker::materialize_resolved_study_inputs(&store, &worker_step).unwrap(),
        accepted_execution_plan,
    );
    let mut authored_with_unexpected_artifact = worker_step.clone();
    authored_with_unexpected_artifact.resolved_input.inputs = resolved_inputs.clone();
    assert!(crate::accepted_study_worker::materialize_resolved_study_inputs(
        &store, &authored_with_unexpected_artifact,
    ).is_err());

    let mut worker_step_with_input = worker_step.clone();
    worker_step_with_input.study_inputs = declared_inputs.to_vec();
    worker_step_with_input.resolved_input.inputs = resolved_inputs;
    let plan_with_resolved_input = crate::accepted_study_worker::materialize_resolved_study_inputs(
        &store,
        &worker_step_with_input,
    )
    .expect("worker must load and materialize the exact state bytes from the CAS");
    assert_eq!(
        plan_with_resolved_input, execution_plan_with_input,
        "worker plan must contain the accepted state values, not regenerated initial conditions"
    );
    assert_eq!(
        accepted_execution_plan,
        step.execution_plan.clone().expect("planned step"),
        "materializing an input must not mutate the immutable accepted plan"
    );
    let mut missing_required_input = worker_step_with_input.clone();
    missing_required_input.resolved_input.inputs.clear();
    assert!(
        crate::accepted_study_worker::materialize_resolved_study_inputs(
            &store,
            &missing_required_input,
        )
        .is_err(),
        "a missing required StepOutput must not fall back to the plan's authored initial state"
    );

    let scalar_bytes =
        fullmag_application::encode_study_scalar_artifact("drive_current", "A/m", 1.0, 8, 8.0e-12)
            .unwrap();
    let scalar_object_ref = store.cas().put(&scalar_bytes).unwrap();
    let scalar_artifact = fullmag_application::ResolvedStudyArtifact {
        artifact_id: "artifact-upstream-scalar".into(),
        object_ref: scalar_object_ref.clone(),
        data_kind: "scalar".into(),
        codec_id: fullmag_application::STUDY_SCALAR_CODEC_ID.into(),
        codec_version: fullmag_application::STUDY_SCALAR_CODEC_VERSION.into(),
    };
    let mut scalar_input_step = worker_step.clone();
    scalar_input_step.study_inputs = vec![fullmag_authoring::StudyInputPort {
        port_id: "drive_scalar".into(),
        data_kind: fullmag_authoring::StudyPortDataKind::Scalar,
        required: true,
        source: fullmag_authoring::StudyInputSource::StepOutput {
            step_id: "upstream".into(),
            port: "total_energy".into(),
            case_id: "default".into(),
        },
    }];
    scalar_input_step.resolved_input.inputs = std::collections::BTreeMap::from([(
        "drive_scalar".into(),
        fullmag_application::ResolvedInput {
            source: scalar_artifact.artifact_id.clone(),
            content_sha256: scalar_object_ref,
            study_artifact: Some(scalar_artifact),
        },
    )]);
    assert!(
        crate::accepted_study_worker::materialize_resolved_study_inputs(
            &store,
            &scalar_input_step,
        )
        .is_err(),
        "typed scalar data must be rejected until it has an explicit solver binding"
    );

    let mut worker_inbox = fullmag_runtime_control::DurableWorkerInbox::new(
        fullmag_session::SessionStore::open(store.root().to_path_buf()).unwrap(),
        claim.clone(),
    );
    assert_eq!(
        worker_inbox
            .receive(&prepare_envelope, |envelope| {
                fullmag_runtime_control::load_accepted_worker_step(
                    &store,
                    &accepted_project_id,
                    envelope,
                )
                .map(|_| ())
                .map_err(|error| fullmag_application::ExecutionError::Invalid(error.to_string()))
            })
            .unwrap(),
        fullmag_application::ProtocolDisposition::Accepted
    );
    let prepared_event = fullmag_application::WorkerEventEnvelope {
        schema_version: fullmag_application::WORKER_PROTOCOL_SCHEMA.into(),
        message_id: "event-prepared-accepted-run".into(),
        sequence: 1,
        claim: claim.identity(),
        event: fullmag_application::WorkerEvent::Prepared,
    };
    coordinator
        .commit_event(prepared_event, |transition| {
            fullmag_runtime_control::commit_transition(&store, transition)
                .map(|_| ())
                .map_err(|error| fullmag_application::CoordinatorError::Invalid(error.to_string()))
        })
        .unwrap();

    let start_envelope = coordinator
        .commit_command(
            fullmag_application::WorkerCommand::Start,
            None,
            |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|error| {
                        fullmag_application::CoordinatorError::Invalid(error.to_string())
                    })
            },
        )
        .unwrap();
    assert_eq!(start_envelope.sequence, 2);
    let started_worker_step = fullmag_runtime_control::load_accepted_worker_step_for_start(
        &store,
        &accepted_project_id,
        &start_envelope,
    )
    .expect("worker can rehydrate the exact Prepare context from its durable Start command");
    assert_eq!(started_worker_step, worker_step);
    let mut unpersisted_start = start_envelope.clone();
    unpersisted_start.message_id = "cmd-missing-start-from-outbox".into();
    assert!(
        fullmag_runtime_control::load_accepted_worker_step_for_start(
            &store,
            &accepted_project_id,
            &unpersisted_start,
        )
        .is_err()
    );

    let mut forged_prepare = prepare_envelope.clone();
    if let fullmag_application::WorkerCommand::Prepare { resolved_input } =
        &mut forged_prepare.command
    {
        resolved_input.plan_fingerprint = "f".repeat(64);
    }
    assert!(fullmag_runtime_control::load_accepted_worker_step(
        &store,
        &accepted_project_id,
        &forged_prepare,
    )
    .is_err());
    let mut unpersisted_prepare = prepare_envelope.clone();
    unpersisted_prepare.message_id = "cmd-missing-from-outbox".into();
    assert!(fullmag_runtime_control::load_accepted_worker_step(
        &store,
        &accepted_project_id,
        &unpersisted_prepare,
    )
    .is_err());
    let persisted_prepare = store
        .read_coordinator_journal(accepted_run_id.as_str())
        .unwrap()
        .into_iter()
        .find(|entry| {
            entry.direction == fullmag_session::FmsCoordinatorJournalDirection::Command
                && entry.entry_id == prepare_envelope.message_id
        })
        .unwrap();
    let persisted_transition: fullmag_application::CoordinatorTransition =
        serde_json::from_value(persisted_prepare.payload).unwrap();
    assert_eq!(
        persisted_transition.message,
        fullmag_application::CoordinatorMessage::Command(prepare_envelope.clone())
    );
    let state_layout = serde_json::json!({
        "backend": "fdm",
        "origin_m": [0.0, 0.0, 0.0],
        "grid_cells": [1, 1, 1],
        "cell_size": [1.0e-9, 1.0e-9, 1.0e-9],
        "total_cell_count": 1,
        "grid_fingerprint": "a".repeat(64),
    });
    let state_layout_sha256 =
        fullmag_application::study_state_layout_sha256(&state_layout).unwrap();
    let output_bytes = serde_json::to_vec(&serde_json::json!({
        "observable": "m",
        "unit": "1",
        "step": 8,
        "time": 8.0e-12,
        "solver_dt": 1.0e-12,
        "layout": state_layout,
        "provenance": {"execution_resolution": {"resolved_backend": "fdm"}},
        "state_identity": {
            "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
            "backend": "fdm",
            "layout_sha256": state_layout_sha256,
            "sample_count": 1,
        },
        "values": [[1.0, 0.0, 0.0]],
    }))
    .unwrap();
    let scalar_bytes =
        fullmag_application::encode_study_scalar_artifact("E_total", "J", -1.0e-18, 8, 8.0e-12)
            .unwrap();
    assert!(fullmag_runtime_control::publish_study_outputs(
        &store,
        &accepted_study,
        &claim,
        &step.step_id,
        &[fullmag_runtime_control::StudyOutputPayload {
            port_id: "final_state".into(),
            case_id: "default".into(),
            codec_id: "fullmag-test-opaque".into(),
            codec_version: "v1".into(),
            bytes: output_bytes.clone(),
        }],
        None,
        None,
    )
    .is_err());
    assert!(store
        .read_artifact_catalog(accepted_run_id.as_str())
        .unwrap()
        .is_none());
    let state_object_ref = fullmag_application::study_artifact_content_sha256(&output_bytes);
    assert!(fullmag_runtime_control::publish_study_outputs(
        &store,
        &accepted_study,
        &claim,
        &step.step_id,
        &[
            fullmag_runtime_control::StudyOutputPayload {
                port_id: "final_state".into(),
                case_id: "default".into(),
                codec_id: fullmag_application::STUDY_MAGNETIZATION_CODEC_ID.into(),
                codec_version: fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION.into(),
                bytes: output_bytes.clone(),
            },
            fullmag_runtime_control::StudyOutputPayload {
                port_id: "total_energy".into(),
                case_id: "default".into(),
                codec_id: fullmag_application::STUDY_SCALAR_CODEC_ID.into(),
                codec_version: fullmag_application::STUDY_SCALAR_CODEC_VERSION.into(),
                bytes: b"malformed scalar".to_vec(),
            },
        ],
        None,
        None,
    )
    .is_err());
    assert!(
        store.cas().get(&state_object_ref).unwrap().is_none(),
        "preflight failure must not pin an earlier output in CAS"
    );
    assert!(store
        .read_artifact_catalog(accepted_run_id.as_str())
        .unwrap()
        .is_none());
    let mut stale_claim = claim.clone();
    stale_claim.lease.heartbeat_sequence += 1;
    let worker_attempts_root = store
        .root()
        .join("runs")
        .join(accepted_run_id.as_str())
        .join("worker-attempts");
    assert!(!worker_attempts_root.exists());
    assert!(
        crate::accepted_study_worker::create_private_attempt_output_dir(&store, &stale_claim,)
            .is_err()
    );
    assert!(!worker_attempts_root.exists());
    let interrupted_start = worker_inbox
        .receive(&start_envelope, |_| {
            Err(fullmag_application::ExecutionError::Invalid(
                "simulated process exit after durable pending publication".into(),
            ))
        })
        .unwrap_err();
    assert!(interrupted_start
        .to_string()
        .contains("simulated process exit"));
    assert_eq!(
        worker_inbox.checkpoint().pending.as_ref(),
        Some(&start_envelope),
        "the crash fixture must leave Start pending before any solver side effect"
    );
    drop(worker_inbox);
    drop(coordinator);
    let supervisor_executable = std::env::var_os("FULLMAG_ACCEPTED_SUPERVISOR_E2E_BIN");
    let worker_executable = std::env::var_os("FULLMAG_ACCEPTED_WORKER_E2E_BIN");
    let cancel_e2e = std::env::var("FULLMAG_ACCEPTED_SUPERVISOR_CANCEL_E2E").as_deref() == Ok("1");
    let prestart_cancel_e2e =
        std::env::var("FULLMAG_ACCEPTED_SUPERVISOR_PRESTART_CANCEL_E2E").as_deref() == Ok("1");
    let automatic_retry_e2e =
        std::env::var("FULLMAG_ACCEPTED_SUPERVISOR_AUTOMATIC_RETRY_E2E").as_deref() == Ok("1");
    let scheduler_retry_e2e =
        std::env::var("FULLMAG_ACCEPTED_SCHEDULER_RETRY_E2E").as_deref() == Ok("1");
    let retry_recovery_e2e =
        std::env::var("FULLMAG_ACCEPTED_SUPERVISOR_RETRY_RECOVERY_E2E").as_deref() == Ok("1");
    let process_exit_recovery_e2e =
        std::env::var("FULLMAG_ACCEPTED_SUPERVISOR_PROCESS_EXIT_RECOVERY_E2E").as_deref()
            == Ok("1");
    if cancel_e2e
        || prestart_cancel_e2e
        || automatic_retry_e2e
        || scheduler_retry_e2e
        || retry_recovery_e2e
        || process_exit_recovery_e2e
    {
        let supervisor_executable = supervisor_executable
            .as_ref()
            .expect("cancel E2E requires the built supervisor binary");
        let worker_executable = worker_executable
            .as_ref()
            .expect("cancel E2E requires the built worker binary");
        let cancellation_before_spawn = prestart_cancel_e2e.then(|| {
            fullmag_runtime_control::request_accepted_task_stop(
                &store,
                &accepted_run_id,
                claim.task_id.as_str(),
                "operator pre-start cancellation E2E",
            )
            .expect("durably cancel accepted task before supervisor spawn")
        });
        let mut supervisor_command = std::process::Command::new(supervisor_executable);
        supervisor_command
            .arg("--store-root")
            .arg(store.root())
            .arg("--run-id")
            .arg(accepted_run_id.as_str())
            .arg("--task-id")
            .arg(claim.task_id.as_str())
            .arg("--worker-executable")
            .arg(worker_executable)
            .arg("--max-concurrency")
            .arg("1")
            .arg("--worker-timeout-seconds")
            .arg("30")
            .arg("--heartbeat-interval-milliseconds")
            .arg("500");
        if automatic_retry_e2e
            || scheduler_retry_e2e
            || retry_recovery_e2e
            || process_exit_recovery_e2e
        {
            supervisor_command.arg("--max-automatic-retries").arg("1");
        }
        let mut child = supervisor_command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn the built accepted supervisor for cancellation E2E");

        if automatic_retry_e2e
            || scheduler_retry_e2e
            || retry_recovery_e2e
            || process_exit_recovery_e2e
        {
            let output = child
                .wait_with_output()
                .expect("collect automatic retry E2E supervisor exit");
            let summary: serde_json::Value = if retry_recovery_e2e {
                assert!(!output.status.success());
                assert!(String::from_utf8_lossy(&output.stderr)
                    .contains("controlled supervisor crash after durable retry decision"));
                let catalog = store
                    .read_run_catalog(accepted_run_id.as_str())
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    catalog.tasks[0].lifecycle,
                    fullmag_session::FmsTaskLifecycle::Failed
                );
                let decisions = store
                    .list_retry_decisions(accepted_run_id.as_str())
                    .unwrap();
                assert_eq!(decisions.len(), 1);
                assert!(store
                    .read_active_resource_lease_for_retry_decision(&decisions[0])
                    .unwrap()
                    .is_some());
                let recovery = std::process::Command::new(supervisor_executable)
                    .arg("--store-root")
                    .arg(store.root())
                    .arg("--run-id")
                    .arg(accepted_run_id.as_str())
                    .arg("--task-id")
                    .arg(claim.task_id.as_str())
                    .arg("--worker-executable")
                    .arg(repo_root.join("worker-must-not-be-spawned.exe"))
                    .arg("--max-concurrency")
                    .arg("1")
                    .arg("--worker-timeout-seconds")
                    .arg("30")
                    .arg("--heartbeat-interval-milliseconds")
                    .arg("500")
                    .env_remove("FULLMAG_TEST_ACCEPTED_SUPERVISOR_FAIL_AFTER_RETRY_DECISION")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .output()
                    .expect("restart supervisor to recover the durable retry decision");
                assert!(
                    recovery.status.success(),
                    "retry recovery supervisor failed: {}",
                    String::from_utf8_lossy(&recovery.stderr)
                );
                serde_json::from_slice(&recovery.stdout).unwrap()
            } else if process_exit_recovery_e2e {
                assert!(!output.status.success());
                assert!(String::from_utf8_lossy(&output.stderr)
                    .contains("controlled supervisor crash after durable process exit receipt"));
                let receipts = store
                    .list_worker_process_exit_receipts(accepted_run_id.as_str())
                    .unwrap();
                assert_eq!(receipts.len(), 1);
                assert!(!receipts[0].status_success);
                assert!(store
                    .read_active_resource_lease_for_worker_process_exit(&receipts[0])
                    .unwrap()
                    .is_some());
                assert!(store
                    .list_retry_decisions(accepted_run_id.as_str())
                    .unwrap()
                    .is_empty());
                let recovery = std::process::Command::new(supervisor_executable)
                    .arg("--store-root")
                    .arg(store.root())
                    .arg("--run-id")
                    .arg(accepted_run_id.as_str())
                    .arg("--task-id")
                    .arg(claim.task_id.as_str())
                    .arg("--worker-executable")
                    .arg(repo_root.join("worker-must-not-be-spawned.exe"))
                    .arg("--max-concurrency")
                    .arg("1")
                    .arg("--worker-timeout-seconds")
                    .arg("30")
                    .arg("--heartbeat-interval-milliseconds")
                    .arg("500")
                    .arg("--max-automatic-retries")
                    .arg("1")
                    .env_remove("FULLMAG_TEST_ACCEPTED_SUPERVISOR_FAIL_AFTER_PROCESS_EXIT_RECEIPT")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .output()
                    .expect("restart supervisor to recover the durable process exit receipt");
                assert!(
                    recovery.status.success(),
                    "process exit recovery supervisor failed: {}",
                    String::from_utf8_lossy(&recovery.stderr)
                );
                serde_json::from_slice(&recovery.stdout).unwrap()
            } else {
                assert!(
                    output.status.success(),
                    "automatic retry supervisor failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                serde_json::from_slice(&output.stdout).unwrap()
            };
            assert_eq!(summary["retry_scheduled"], true);
            assert_eq!(
                summary["worker"]["status"],
                if retry_recovery_e2e {
                    "retry_recovered"
                } else if process_exit_recovery_e2e {
                    "process_exit_retry_recovered"
                } else {
                    "retry_scheduled"
                }
            );
            let catalog = store
                .read_run_catalog(accepted_run_id.as_str())
                .unwrap()
                .unwrap();
            assert_eq!(
                catalog.tasks[0].lifecycle,
                fullmag_session::FmsTaskLifecycle::Queued
            );
            assert_eq!(catalog.tasks[0].attempt_id, None);
            assert!(store
                .read_active_resource_lease_for_task(
                    accepted_run_id.as_str(),
                    claim.task_id.as_str(),
                )
                .unwrap()
                .is_none());
            let decisions = store
                .list_retry_decisions(accepted_run_id.as_str())
                .unwrap();
            assert_eq!(decisions.len(), 1);
            assert_eq!(decisions[0].action, fullmag_session::FmsRetryAction::Retry);
            assert_eq!(decisions[0].attempt_id, claim.attempt_id.as_str());
            assert!(store
                .read_artifact_catalog(accepted_run_id.as_str())
                .unwrap()
                .is_none());
            if scheduler_retry_e2e {
                let scheduler_executable = std::env::var_os("FULLMAG_ACCEPTED_SCHEDULER_E2E_BIN")
                    .expect("scheduler retry E2E requires the built scheduler binary");
                let retry = std::process::Command::new(scheduler_executable)
                    .arg("--store-root")
                    .arg(store.root())
                    .arg("--run-id")
                    .arg(accepted_run_id.as_str())
                    .arg("--resource-id")
                    .arg("cpu-scheduler-retry-e2e")
                    .arg("--resource-kind")
                    .arg("cpu")
                    .arg("--cpu-millis")
                    .arg("100")
                    .arg("--memory-bytes")
                    .arg("1048576")
                    .arg("--gpu-memory-bytes")
                    .arg("0")
                    .arg("--storage-bytes")
                    .arg("8388608")
                    .arg("--worker-executable")
                    .arg(worker_executable)
                    .arg("--max-concurrency")
                    .arg("1")
                    .arg("--max-tasks")
                    .arg("1")
                    .arg("--worker-timeout-seconds")
                    .arg("30")
                    .arg("--heartbeat-interval-milliseconds")
                    .arg("5000")
                    .arg("--max-automatic-retries")
                    .arg("0")
                    .env_remove("FULLMAG_TEST_ACCEPTED_WORKER_FAIL_BEFORE_EFFECT")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .output()
                    .expect("run scheduler for the durable retry");
                assert!(
                    retry.status.success(),
                    "accepted scheduler retry E2E failed: {}",
                    String::from_utf8_lossy(&retry.stderr)
                );
                let retry_summary: serde_json::Value =
                    serde_json::from_slice(&retry.stdout).unwrap();
                assert_eq!(retry_summary["status"], "completed");
                assert_eq!(retry_summary["scheduled_count"], 1);
                assert_eq!(retry_summary["executed"][0]["ownership_epoch"], 2);
                assert_eq!(
                    retry_summary["executed"][0]["worker"]["status"],
                    "completed"
                );
                let catalog = store
                    .read_run_catalog(accepted_run_id.as_str())
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    catalog.tasks[0].lifecycle,
                    fullmag_session::FmsTaskLifecycle::Succeeded
                );
                assert_eq!(catalog.tasks[0].ownership_epoch, Some(2));
                assert!(!catalog.tasks[0].artifact_ids.is_empty());
            }
            fs::remove_dir_all(repo_root).unwrap();
            return;
        }

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let cancellation = if let Some(cancellation) = cancellation_before_spawn {
            cancellation
        } else {
            loop {
                if child
                    .try_wait()
                    .expect("observe cancellation E2E supervisor")
                    .is_some()
                {
                    let output = child
                        .wait_with_output()
                        .expect("collect early cancellation E2E supervisor exit");
                    panic!(
                        "accepted supervisor exited before Started: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                let lifecycle = store
                    .read_run_catalog(accepted_run_id.as_str())
                    .unwrap()
                    .unwrap()
                    .tasks[0]
                    .lifecycle;
                if lifecycle == fullmag_session::FmsTaskLifecycle::Running {
                    match fullmag_runtime_control::request_accepted_task_stop(
                        &store,
                        &accepted_run_id,
                        claim.task_id.as_str(),
                        "operator cancellation E2E",
                    ) {
                        Ok(cancellation) => break cancellation,
                        Err(error)
                            if format!("{error:#}").contains("session store writer is busy") => {}
                        Err(error) => panic!("durable operator Stop failed: {error:#}"),
                    }
                } else if matches!(
                    lifecycle,
                    fullmag_session::FmsTaskLifecycle::Succeeded
                        | fullmag_session::FmsTaskLifecycle::Failed
                        | fullmag_session::FmsTaskLifecycle::Cancelled
                        | fullmag_session::FmsTaskLifecycle::Interrupted
                ) {
                    panic!("worker became terminal before the cancellation request: {lifecycle:?}");
                }
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let output = child
                        .wait_with_output()
                        .expect("collect timed out cancellation E2E supervisor");
                    panic!(
                        "worker did not publish Started before the cancellation deadline: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        assert_eq!(
            cancellation.disposition,
            fullmag_runtime_control::AcceptedTaskStopDisposition::Accepted
        );

        let output = child
            .wait_with_output()
            .expect("wait for cancellation E2E supervisor exit");
        assert!(
            output.status.success(),
            "accepted supervisor cancellation E2E failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let summary: serde_json::Value = serde_json::from_slice(&output.stdout)
            .expect("cancelled supervisor emits its JSON completion summary");
        assert_eq!(summary["status"], "completed");
        assert_eq!(summary["worker_cancelled"], true);
        assert_eq!(summary["worker_timed_out"], false);
        assert_eq!(summary["recovered_terminal_completion"], false);
        assert_eq!(
            summary["worker"]["status"],
            if prestart_cancel_e2e {
                "cancelled_before_start"
            } else {
                "cancelled"
            }
        );

        let catalog = store
            .read_run_catalog(accepted_run_id.as_str())
            .unwrap()
            .unwrap();
        assert_eq!(
            catalog.tasks[0].lifecycle,
            fullmag_session::FmsTaskLifecycle::Cancelled
        );
        assert!(store
            .read_artifact_catalog(accepted_run_id.as_str())
            .unwrap()
            .is_none());
        let durable_lease = store
            .read_resource_lease(
                accepted_run_id.as_str(),
                &claim.lease.resource_id,
                claim.lease.lease_token.as_str(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            durable_lease.state,
            fullmag_session::FmsResourceLeaseState::Released
        );
        let recovered_inbox = fullmag_runtime_control::recover_worker_inbox(&store, &claim)
            .expect("cancelled worker keeps its durable inbox evidence");
        assert_eq!(
            recovered_inbox.checkpoint().pending.as_ref(),
            Some(&start_envelope)
        );
        assert!(!recovered_inbox
            .checkpoint()
            .applied
            .iter()
            .any(|command| command == &start_envelope));
        assert!(fullmag_runtime_control::request_accepted_task_stop(
            &store,
            &accepted_run_id,
            claim.task_id.as_str(),
            if prestart_cancel_e2e {
                "operator pre-start cancellation E2E"
            } else {
                "operator cancellation E2E"
            },
        )
        .is_err());
        fs::remove_dir_all(repo_root).unwrap();
        return;
    }
    let process_summary = match (supervisor_executable, worker_executable) {
        (Some(supervisor_executable), Some(worker_executable)) => {
            let output = std::process::Command::new(supervisor_executable)
                .arg("--store-root")
                .arg(store.root())
                .arg("--run-id")
                .arg(accepted_run_id.as_str())
                .arg("--task-id")
                .arg(claim.task_id.as_str())
                .arg("--worker-executable")
                .arg(worker_executable)
                .arg("--max-concurrency")
                .arg("1")
                .arg("--worker-timeout-seconds")
                .arg("30")
                .arg("--heartbeat-interval-milliseconds")
                .arg("250")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .output()
                .expect("spawn the built accepted supervisor binary");
            assert!(
                output.status.success(),
                "accepted supervisor E2E failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let summary: serde_json::Value = serde_json::from_slice(&output.stdout)
                .expect("accepted supervisor emits its JSON completion summary");
            assert_eq!(summary["status"], "completed");
            assert_eq!(summary["recovered_terminal_completion"], false);
            assert_eq!(summary["worker_timed_out"], false);
            let durable_lease = store
                .read_resource_lease(
                    accepted_run_id.as_str(),
                    &claim.lease.resource_id,
                    claim.lease.lease_token.as_str(),
                )
                .unwrap()
                .expect("supervisor E2E keeps the fenced lease record");
            assert_eq!(
                durable_lease.state,
                fullmag_session::FmsResourceLeaseState::Released,
                "supervisor releases the exact lease only after the worker exits and completion is durable"
            );
            assert!(
                durable_lease.heartbeat_sequence > claim.lease.heartbeat_sequence,
                "supervisor renews the resource lease while the worker process is alive"
            );
            summary
        }
        (None, None) => {
            let execution_entries_before =
                crate::accepted_study_worker::accepted_start_execution_entries_for_test();
            let process_outcome = crate::accepted_study_worker::run_pending_accepted_start(
                &store,
                accepted_run_id.as_str(),
                claim.task_id.as_str(),
            )
            .expect("one-shot worker process executes the exact durable accepted Start");
            assert_eq!(
                crate::accepted_study_worker::accepted_start_execution_entries_for_test()
                    - execution_entries_before,
                1,
                "publication must read Completed without entering the accepted launcher again"
            );
            let crate::accepted_study_worker::AcceptedWorkerProcessOutcome::Completed(
                process_result,
            ) = process_outcome
            else {
                panic!("one-shot worker completed without a Stop command")
            };
            assert_eq!(
                process_result.execution.status,
                fullmag_runner::RunStatus::Completed
            );
            assert!(process_result.execution.completed_step_count > 0);
            assert!(!process_result.execution.recovered_from_receipt);
            assert!(process_result.receipt_recovered_before_publication);
            let accepted_state_ref = process_result
                .execution
                .accepted_state_ref
                .as_ref()
                .expect("simple accepted FDM CPU worker publishes AcceptedStateRef");
            assert_eq!(accepted_state_ref.id.run_id, accepted_run_id.as_str());
            assert_eq!(
                accepted_state_ref.id.stage_id.as_deref(),
                Some(step.step_id.as_str())
            );
            assert_eq!(
                accepted_state_ref.generation.runtime_epoch,
                claim.ownership_epoch.value()
            );
            assert_eq!(
                accepted_state_ref.generation.accepted_revision,
                accepted_state_ref.id.accepted_step
            );
            assert!(accepted_state_ref.id.plan_digest.starts_with("sha256:"));
            assert!(accepted_state_ref.id.domain_digest.starts_with("sha256:"));
            let observation_source = process_result
                .execution
                .observation_source
                .as_ref()
                .expect("simple accepted FDM CPU worker retains its observation source");
            assert_eq!(observation_source.accepted_state_ref, *accepted_state_ref);
            // ProblemIR::bootstrap_example(): 200 x 20 x 6 nm strip on a 2 nm FDM grid.
            assert_eq!(observation_source.grid_cells, [100, 10, 3]);
            observation_source.validate().unwrap();

            let mut recovered_inbox = fullmag_runtime_control::DurableWorkerInbox::recover(
                fullmag_session::SessionStore::open(store.root().to_path_buf()).unwrap(),
                claim.clone(),
            )
            .unwrap();
            assert_eq!(
                recovered_inbox
                    .receive(&start_envelope, |_| {
                        panic!("replayed Start must not run the solver")
                    })
                    .unwrap(),
                fullmag_application::ProtocolDisposition::Replayed
            );
            serde_json::json!({
                "status": "completed",
                "recovered_terminal_completion": false,
                "worker_timed_out": false,
                "worker": {
                    "status": "completed",
                    "completed_step_count": process_result.execution.completed_step_count,
                    "recovered_from_receipt": process_result.execution.recovered_from_receipt,
                    "receipt_recovered_before_publication": process_result.receipt_recovered_before_publication,
                    "output_catalog_revision": process_result.output_catalog.revision,
                    "attempt_output_dir": process_result.execution.attempt_output_dir,
                }
            })
        }
        _ => panic!("accepted supervisor E2E requires both built binary paths"),
    };
    let worker_summary = &process_summary["worker"];
    assert_eq!(worker_summary["status"], "completed");
    assert!(worker_summary["completed_step_count"].as_u64().unwrap() > 0);
    assert!(worker_summary["recovered_from_receipt"].is_boolean());
    assert_eq!(worker_summary["receipt_recovered_before_publication"], true);

    let output_catalog = store
        .read_artifact_catalog(accepted_run_id.as_str())
        .unwrap()
        .expect("accepted worker publishes its output catalog");
    assert_eq!(
        worker_summary["output_catalog_revision"].as_u64(),
        Some(output_catalog.revision)
    );
    let output_entry = output_catalog
        .entries
        .iter()
        .find(|entry| {
            entry.study_output.as_ref().is_some_and(|output| {
                output.step_id == step.step_id
                    && output.port_id == "final_state"
                    && output.case_id == "default"
            })
        })
        .expect("accepted study output is durably published");
    assert_eq!(output_entry.artifact_type, "state");
    let output_bytes = store
        .cas()
        .get(output_entry.object_ref.as_deref().unwrap())
        .unwrap()
        .expect("accepted final state bytes are stored in CAS");
    let state_artifact: serde_json::Value = serde_json::from_slice(&output_bytes).unwrap();
    let execution_resolution = &state_artifact["provenance"]["execution_resolution"];
    assert_eq!(execution_resolution["authored_request"]["device"], "auto");
    assert_eq!(execution_resolution["effective_request"]["device"], "cpu");
    assert_eq!(execution_resolution["resolved_execution"]["device"], "cpu");
    assert_eq!(execution_resolution["resolved_execution"]["backend"], "fdm");
    assert_eq!(
        execution_resolution["resolved_execution"]["precision"],
        "double"
    );
    assert_eq!(execution_resolution["fallback_occurred"], false);
    let scalar_entry = output_catalog
        .entries
        .iter()
        .find(|entry| {
            entry
                .study_output
                .as_ref()
                .is_some_and(|output| output.port_id == "total_energy")
        })
        .expect("declared scalar output is durably published");
    assert_eq!(scalar_entry.artifact_type, "scalar");
    let scalar_bytes = store
        .cas()
        .get(scalar_entry.object_ref.as_deref().unwrap())
        .unwrap()
        .expect("accepted scalar bytes are stored in CAS");
    let attempt_output_dir = std::path::PathBuf::from(
        worker_summary["attempt_output_dir"]
            .as_str()
            .expect("worker summary includes its private attempt output directory"),
    );
    assert!(attempt_output_dir.starts_with(store.root()));
    let expected_epoch_dir = format!("epoch-{}", claim.ownership_epoch.value());
    assert_eq!(
        attempt_output_dir
            .file_name()
            .and_then(|name| name.to_str()),
        Some(expected_epoch_dir.as_str())
    );
    assert!(
        crate::accepted_study_worker::create_private_attempt_output_dir(&store, &claim).is_err()
    );
    let published_task = store
        .read_run_catalog(accepted_run_id.as_str())
        .unwrap()
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.task_id == claim.task_id.as_str())
        .expect("published study task remains in the run catalog");
    assert_eq!(
        published_task.artifact_ids,
        output_catalog
            .entries
            .iter()
            .map(|entry| entry.artifact_id.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        store
            .cas()
            .get(output_entry.object_ref.as_deref().unwrap())
            .unwrap(),
        Some(output_bytes.clone())
    );
    assert_eq!(
        store
            .cas()
            .get(scalar_entry.object_ref.as_deref().unwrap())
            .unwrap(),
        Some(scalar_bytes)
    );
    let manifest_entry = output_catalog
        .entries
        .iter()
        .find(|entry| entry.artifact_type == "study_output_manifest")
        .expect("study output manifest is published as a catalog artifact");
    let manifest_bytes = store
        .cas()
        .get(manifest_entry.object_ref.as_deref().unwrap())
        .unwrap()
        .expect("manifest bytes are stored in CAS");
    let manifest: fullmag_session::FmsStudyOutputManifest =
        serde_json::from_slice(&manifest_bytes).unwrap();
    manifest.validate().unwrap();
    assert_eq!(
        manifest.schema_version,
        fullmag_session::FMS_STUDY_OUTPUT_MANIFEST_SCHEMA
    );
    assert_eq!(manifest.run_id, accepted_run_id.as_str());
    assert_eq!(manifest.task_id, claim.task_id.as_str());
    assert_eq!(manifest.outputs.len(), 2);
    let accepted_state_ref = manifest
        .accepted_state_ref
        .as_ref()
        .expect("simple FDM CPU output manifest pins its accepted state");
    assert_eq!(accepted_state_ref.id.run_id, accepted_run_id.as_str());
    assert_eq!(
        accepted_state_ref.id.stage_id.as_deref(),
        Some(step.step_id.as_str())
    );
    assert_eq!(
        accepted_state_ref.generation.runtime_epoch,
        claim.ownership_epoch.value()
    );
    let observation_source = manifest
        .observation_source
        .as_ref()
        .expect("simple FDM CPU manifest pins its observation source");
    assert_eq!(observation_source.accepted_state_ref, *accepted_state_ref);
    assert_eq!(observation_source.grid_cells, [100, 10, 3]);
    assert_eq!(observation_source.quantity_ids, vec!["m".to_string()]);
    for (artifact_id, artifact_type, object_ref) in [
        (
            &observation_source.snapshot_artifact_id,
            fullmag_session::FMS_OBSERVATION_SNAPSHOT_ARTIFACT_TYPE,
            &observation_source.snapshot_object_ref,
        ),
        (
            &observation_source.state_artifact_id,
            fullmag_session::FMS_OBSERVATION_STATE_ARTIFACT_TYPE,
            &observation_source.state_object_ref,
        ),
    ] {
        let artifact = output_catalog
            .entries
            .iter()
            .find(|entry| entry.artifact_id == artifact_id.as_str())
            .expect("observation source artifact is present in the catalog");
        assert_eq!(artifact.artifact_type, artifact_type);
        assert_eq!(artifact.object_ref.as_deref(), Some(object_ref.as_str()));
        assert_eq!(artifact.content_sha256, object_ref.as_str());
        assert!(artifact.study_output.is_none());
    }
    assert_eq!(
        store
            .cas()
            .get(&observation_source.state_object_ref)
            .unwrap(),
        Some(output_bytes.clone()),
        "system observation state is independent of, but content-equal to, the declared State output"
    );
    let snapshot_bytes = store
        .cas()
        .get(&observation_source.snapshot_object_ref)
        .unwrap()
        .expect("observation accepted-state snapshot is stored in CAS");
    let state_snapshot: fullmag_runner::FdmCpuAcceptedStateSnapshotV1 =
        serde_json::from_slice(&snapshot_bytes).unwrap();
    state_snapshot.validate().unwrap();
    fullmag_runtime_control::validate_study_task_completion(&store, &claim).unwrap();
    assert!(manifest.outputs.iter().any(|output| {
        output.port_id == "final_state"
            && output.data_kind == "state"
            && output.codec_id == fullmag_application::STUDY_MAGNETIZATION_CODEC_ID
            && output.codec_version == fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION
            && output.artifact_id == output_entry.artifact_id
            && output.object_ref == output_entry.content_sha256
    }));
    let mut mismatched_manifest_digest = manifest.clone();
    mismatched_manifest_digest.outputs[0].content_sha256 = "f".repeat(64);
    assert!(mismatched_manifest_digest.validate().is_err());
    let mut duplicated_manifest_output = manifest.clone();
    duplicated_manifest_output
        .outputs
        .push(duplicated_manifest_output.outputs[0].clone());
    assert!(duplicated_manifest_output.validate().is_err());
    let public_run = app.clone().oneshot(get_run()).await.unwrap();
    assert_eq!(public_run.status(), StatusCode::OK);
    let public_run = body_json(public_run).await;
    let public_accepted_state = &public_run["tasks"][0]["accepted_state_ref"];
    assert_eq!(
        public_accepted_state["id"]["run_id"],
        accepted_run_id.as_str()
    );
    assert_eq!(public_accepted_state["id"]["stage_id"], step.step_id);
    assert_eq!(
        public_accepted_state["id"]["state_digest"],
        accepted_state_ref.id.state_digest
    );
    assert_eq!(
        public_accepted_state["generation"]["runtime_epoch"],
        claim.ownership_epoch.value()
    );
    assert_eq!(
        store
            .read_run_catalog(accepted_run_id.as_str())
            .unwrap()
            .unwrap()
            .tasks[0]
            .lifecycle,
        fullmag_session::FmsTaskLifecycle::Succeeded,
        "the task completes only after its accepted output manifest is published"
    );
    let solutions = store.solution_sets().list().unwrap();
    assert_eq!(solutions.len(), 1);
    let solution = &solutions[0];
    assert_eq!(solution.run_id, accepted_run_id.as_str());
    assert_eq!(solution.revision, 2);
    assert_eq!(
        solution.manifest_state,
        fullmag_quantities::SolutionSetManifestState::Closed
    );
    assert_eq!(
        solution.execution_status,
        fullmag_quantities::SolutionExecutionStatus::Succeeded
    );
    assert_eq!(
        solution.scientific_assessment.status,
        fullmag_quantities::ScientificAssessmentStatus::Unassessed
    );
    assert_eq!(solution.coverage.len(), manifest.outputs.len());
    assert!(solution.coverage.iter().all(|coverage| {
        coverage.state == fullmag_quantities::SolutionCoverageState::Unknown
            && coverage.expected_samples.is_none()
            && coverage.committed_samples == 0
    }));
    let solution_artifact_ids = solution
        .members
        .iter()
        .flat_map(|member| member.artifacts.iter())
        .map(|artifact| artifact.artifact_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let reserved_entries = output_catalog
        .entries
        .iter()
        .filter(|entry| entry.artifact_type == "accepted_quantity_bundle")
        .collect::<Vec<_>>();
    assert_eq!(reserved_entries.len(), 1);
    let accepted_quantity_bundle = reserved_entries[0];
    let terminal_scalar_entries = output_catalog
        .entries
        .iter()
        .filter(|entry| {
            entry.artifact_type
                == crate::accepted_field_materialization_worker::TERMINAL_SCALAR_ARTIFACT_TYPE
        })
        .collect::<Vec<_>>();
    assert_eq!(terminal_scalar_entries.len(), 1);
    let terminal_scalar = terminal_scalar_entries[0];
    assert_eq!(terminal_scalar.task_id, claim.task_id.as_str());
    assert_eq!(terminal_scalar.attempt_id, claim.attempt_id.as_str());
    assert_eq!(
        terminal_scalar.ownership_epoch,
        claim.ownership_epoch.value()
    );
    assert_eq!(
        terminal_scalar.status,
        fullmag_session::FmsArtifactStatus::Published
    );
    assert!(terminal_scalar.study_output.is_none());
    assert!(!solution_artifact_ids.contains(terminal_scalar.artifact_id.as_str()));
    let terminal_completion_entries = output_catalog
        .entries
        .iter()
        .filter(|entry| {
            entry.artifact_type
                == crate::accepted_field_materialization_worker::TERMINAL_COMPLETION_ARTIFACT_TYPE
        })
        .collect::<Vec<_>>();
    assert_eq!(terminal_completion_entries.len(), 1);
    let terminal_completion = terminal_completion_entries[0];
    assert_eq!(terminal_completion.task_id, claim.task_id.as_str());
    assert_eq!(terminal_completion.attempt_id, claim.attempt_id.as_str());
    assert_eq!(
        terminal_completion.ownership_epoch,
        claim.ownership_epoch.value()
    );
    assert_eq!(
        terminal_completion.status,
        fullmag_session::FmsArtifactStatus::Published
    );
    assert!(!terminal_completion.required);
    assert!(terminal_completion.study_output.is_none());
    // Completion is separately pinned system evidence, not an authored output
    // or a SolutionSet member. Validate its CAS digest and exact terminal state
    // before excluding this specific artifact from the membership comparison.
    let completion_record = crate::accepted_field_materialization_worker::read_terminal_completion(
        &store,
        terminal_completion,
    )
    .expect("terminal completion evidence is durably stored with a valid CAS digest");
    assert_eq!(completion_record.run_id, accepted_run_id.as_str());
    assert_eq!(completion_record.step_id, step.step_id);
    assert_eq!(completion_record.source, *accepted_state_ref);
    assert_eq!(
        completion_record.state_object_ref,
        output_entry.content_sha256
    );
    assert_eq!(
        completion_record.input_fingerprint,
        published_task.input_fingerprint
    );
    assert_eq!(
        completion_record.resolved_input_fingerprint,
        published_task.resolved_input_fingerprint
    );
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(final_state) =
        fullmag_application::decode_study_artifact_bytes(
            "state",
            &observation_source.state_codec_id,
            &observation_source.state_codec_version,
            &output_bytes,
        )
        .unwrap()
    else {
        panic!("final state must decode as accepted magnetization");
    };
    assert_eq!(completion_record.clock.accepted_step, final_state.step);
    assert_eq!(
        completion_record.clock.time_seconds.to_bits(),
        final_state.time_s.to_bits()
    );
    assert_eq!(
        completion_record.solver_dt_s.to_bits(),
        final_state.solver_dt_s.to_bits()
    );
    assert_eq!(
        completion_record.clock.dt_seconds,
        (final_state.solver_dt_s > 0.0).then_some(final_state.solver_dt_s)
    );
    assert_eq!(completion_record.completion.status, "completed");
    assert!(!solution_artifact_ids.contains(terminal_completion.artifact_id.as_str()));
    let expected_solution_artifact_ids = output_catalog
        .entries
        .iter()
        .filter(|entry| {
            entry.artifact_id != accepted_quantity_bundle.artifact_id
                && entry.artifact_id != terminal_completion.artifact_id
                && entry.artifact_type
                    != crate::accepted_field_materialization_worker::TERMINAL_SCALAR_ARTIFACT_TYPE
        })
        .map(|entry| entry.artifact_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(solution_artifact_ids, expected_solution_artifact_ids);
    assert_eq!(accepted_quantity_bundle.artifact_type, "accepted_quantity_bundle");
    assert_eq!(accepted_quantity_bundle.task_id, claim.task_id.as_str());
    assert_eq!(accepted_quantity_bundle.attempt_id, claim.attempt_id.as_str());
    assert_eq!(
        accepted_quantity_bundle.ownership_epoch,
        claim.ownership_epoch.value()
    );
    assert_eq!(
        accepted_quantity_bundle.status,
        fullmag_session::FmsArtifactStatus::Published
    );
    assert!(accepted_quantity_bundle.study_output.is_none());
    let accepted_quantity_bundle_ref = accepted_quantity_bundle
        .object_ref
        .as_deref()
        .expect("accepted quantity bundle keeps its CAS identity");
    assert_eq!(
        accepted_quantity_bundle_ref,
        accepted_quantity_bundle.content_sha256.as_str()
    );
    let accepted_quantity_bundle_bytes = store
        .cas()
        .get(accepted_quantity_bundle_ref)
        .unwrap()
        .expect("accepted quantity bundle bytes are durable in CAS");
    assert_eq!(
        fullmag_application::study_artifact_content_sha256(&accepted_quantity_bundle_bytes),
        accepted_quantity_bundle.content_sha256
    );
    let accepted_quantity_bundle_record: serde_json::Value =
        serde_json::from_slice(&accepted_quantity_bundle_bytes).unwrap();
    assert_eq!(
        accepted_quantity_bundle_record["schema_version"].as_str(),
        Some("accepted_quantity_bundle.v1")
    );
    assert_eq!(
        accepted_quantity_bundle_record["state_object_ref"].as_str(),
        Some(output_entry.content_sha256.as_str())
    );
    let accepted_quantity_source: fullmag_quantities::AcceptedStateRef = serde_json::from_value(
        accepted_quantity_bundle_record
            .get("source")
            .cloned()
            .expect("accepted quantity bundle pins its source state"),
    )
    .unwrap();
    assert_eq!(&accepted_quantity_source, accepted_state_ref);
    assert!(solution.provenance.run_spec_digest.starts_with("sha256:"));
    assert!(solution.provenance.model_digest.starts_with("sha256:"));
    assert!(solution.provenance.physics_digest.starts_with("sha256:"));
    assert!(solution
        .provenance
        .discretization_digest
        .starts_with("sha256:"));
    assert!(solution
        .provenance
        .resolved_plan_digest
        .starts_with("sha256:"));
    assert!(solution
        .provenance
        .acquisition_digest
        .starts_with("sha256:"));
    fullmag_runtime_control::reconcile_coordinator_catalog(&store, &claim).unwrap();
    assert_eq!(
        store
            .solution_sets()
            .read(&solution.solution_set_id)
            .unwrap()
            .unwrap()
            .revision,
        2,
        "terminal catalog reconciliation must not duplicate solution revisions"
    );
    let mut loaded_observation =
        fullmag_runtime_control::load_study_observation_runtime(&store, accepted_state_ref)
            .expect("reconstruct historical observation runtime from the exact manifest and CAS");
    assert_eq!(
        loaded_observation.descriptor.accepted_state_ref,
        *accepted_state_ref
    );
    let observation_batch = loaded_observation
        .runtime
        .compute_quantities(&accepted_state_ref.id, &[fullmag_quantities::QuantityId::M])
        .expect("compute one atomic historical magnetization batch");
    assert_eq!(observation_batch.source, accepted_state_ref.id);
    assert_eq!(
        observation_batch.quantity_ids,
        [fullmag_quantities::QuantityId::M]
    );
    let fullmag_quantities::QuantityValue::VectorField(values) = &observation_batch.values[0].1
    else {
        panic!("historical m must remain a vector field");
    };
    let observed_cells = observation_source
        .grid_cells
        .iter()
        .map(|cells| usize::try_from(*cells).unwrap())
        .product::<usize>();
    assert_eq!(observed_cells, 100 * 10 * 3);
    assert_eq!(
        values.len(),
        3 * observed_cells,
        "historical m must carry one vector per accepted FDM cell"
    );
    assert!(
        values.chunks_exact(3).all(|vector| {
            let norm = vector
                .iter()
                .map(|component| component * component)
                .sum::<f64>()
                .sqrt();
            (norm - 1.0).abs() < 1.0e-6
        }),
        "historical m must remain unit-normalized in every cell"
    );
    let mut stale_observation_source = accepted_state_ref.clone();
    stale_observation_source.generation.runtime_epoch += 1;
    assert!(fullmag_runtime_control::load_study_observation_runtime(
        &store,
        &stale_observation_source
    )
    .is_err());
    assert!(accepted_study
        .resolve_task_input_from_store(&store, &task, &claim, "another-step", Default::default(),)
        .is_err());
    let mut stale_claim = claim.clone();
    stale_claim.lease = claim.lease.heartbeat().unwrap();
    assert!(accepted_study
        .resolve_task_input_from_store(
            &store,
            &task,
            &stale_claim,
            &step.step_id,
            Default::default()
        )
        .is_err());
    let mut mismatched_budget_claim = claim.clone();
    mismatched_budget_claim.lease.budget.memory_bytes += 1;
    assert!(accepted_study
        .resolve_task_input_from_store(
            &store,
            &task,
            &mismatched_budget_claim,
            &step.step_id,
            Default::default(),
        )
        .is_err());
    let resolve = |step: &fullmag_plan::StudyStepExecutionPlan, spec: &RunSpecification| {
        task.resolved_study_input(&claim, spec, step, &problem, &receipt, Default::default())
    };
    assert_eq!(
        resolved.specification_fingerprint,
        snapshot.specification.fingerprint().unwrap()
    );
    assert_eq!(
        resolved.plan_fingerprint,
        fullmag_session::canonical_json_sha256(
            &serde_json::to_value(step.execution_plan.as_ref().unwrap()).unwrap()
        )
    );

    let mut wrong_receipt = receipt.clone();
    wrong_receipt.plan.problem_fingerprint = format!("sha256:{}", "a".repeat(64));
    wrong_receipt.plan_fingerprint = wrong_receipt.plan.canonical_sha256().unwrap();
    assert!(
        wrong_receipt.validate().is_err(),
        "accepted source identity cannot outlive a changed ProblemIR fingerprint"
    );
    assert!(task
        .resolved_study_input(
            &claim,
            &snapshot.specification,
            step,
            &problem,
            &wrong_receipt,
            Default::default()
        )
        .unwrap_err()
        .to_string()
        .contains("another ProblemIR"));
    let mut other_step = step.clone();
    other_step.step_id.push_str("-other");
    assert!(resolve(&other_step, &snapshot.specification).is_err());
    let mut changed_spec = snapshot.specification.clone();
    changed_spec.parameters = serde_json::json!({"changed": true});
    assert!(resolve(step, &changed_spec).is_err());
    other_step = step.clone();
    other_step.enabled = false;
    assert!(resolve(&other_step, &snapshot.specification).is_err());
    let mut missing_plan = step.clone();
    missing_plan.execution_plan = None;
    let mut unplanned_task = task.clone();
    unplanned_task.input_fingerprint =
        fullmag_application::study_task_input_fingerprint(&snapshot.specification, &missing_plan)
            .unwrap();
    assert!(unplanned_task
        .resolved_study_input(
            &claim,
            &snapshot.specification,
            &missing_plan,
            &problem,
            &receipt,
            Default::default()
        )
        .unwrap_err()
        .to_string()
        .contains("no execution plan"));

    assert!(fullmag_runtime_control::load_accepted_run_snapshot(
        &store,
        &accepted_run_id,
        &ProjectId::parse("other-project").unwrap(),
    )
    .is_err());
    assert!(fullmag_runtime_control::load_accepted_run_snapshot(
        &store,
        &RunId::parse("run-missing").unwrap(),
        &accepted_project_id,
    )
    .is_err());
    if let Some(path) = std::env::var_os("FULLMAG_PROJECT_RUN_FIXTURE_PATH") {
        std::fs::write(path, body.as_bytes()).expect("write validated project run fixture");
    }
    drop(store);
    drop(state);
    fs::remove_dir_all(repo_root).unwrap();
}

#[tokio::test]
async fn project_batch_submit_replays_and_lists_durable_parent() {
    use fullmag_application::{
        BatchAxis, BatchAxisJoin, BatchAxisTarget, BatchAxisValueKind, BatchAxisValues,
        BatchExecutionStrategy, BatchExpansionRequest, FileProjectRepository, ProjectEnvelope,
        ProjectId, ProjectSnapshot, RequestedExecution, RequestedResourceBudget, StudyId,
        StudyReference, RunSpecification,
    };
    use fullmag_authoring::{
        PrimitiveStageNode, StudyDiscretizationReference, StudyExecutionProfileReference,
        StudyModelReference, StudyPipelineDocument, StudyPipelineNode, StudyPipelineNodeSource,
        StudyPlan, StudyPlanMigrationDefaults, StudyPrimitiveStageKind, StudySolverConfigReference,
    };
    use fullmag_ir::ProblemIR;
    use fullmag_plan::{StudyProblemCatalog, StudyProblemCatalogEntry};
    use serde_json::json;

    let (app, state, _repo_root) = test_router_with_session_store_state().await;
    *state.current_live_state.write().await = None;
    let definition = ProjectEnvelope::blank(
        ProjectId::parse("project-batch-http").unwrap(),
        "Batch",
    )
    .unwrap();
    let archive = FileProjectRepository::new()
        .encode_archive(&definition)
        .unwrap();
    let study = StudyPlan::from_pipeline(
        "study-batch-http",
        1,
        &StudyPipelineDocument {
            version: "study_pipeline.v2".into(),
            nodes: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
                id: "step:run".into(),
                label: "Run".into(),
                enabled: true,
                notes: None,
                source: Some(StudyPipelineNodeSource::UiAuthored),
                stage_kind: StudyPrimitiveStageKind::Run,
                payload: [("until_seconds".into(), json!("1e-9"))]
                    .into_iter()
                    .collect(),
            })],
        },
        &StudyPlanMigrationDefaults {
            model: StudyModelReference {
                model_id: "model:batch".into(),
                version: "v1".into(),
            },
            solver_config: StudySolverConfigReference {
                preset_id: "solver:default".into(),
                version: "v1".into(),
            },
            discretization: StudyDiscretizationReference {
                recipe_id: "mesh:default".into(),
                version: "v1".into(),
            },
            execution_profile: StudyExecutionProfileReference {
                profile_id: "exec:auto".into(),
                version: "v1".into(),
            },
        },
    )
    .unwrap();
    let mut problem = ProblemIR::bootstrap_example();
    problem.object_regions.push(fullmag_ir::ObjectRegionIR {
        region_id: "strip:core".into(),
        owner_object: "strip".into(),
        name: "core".into(),
        shape: fullmag_ir::RegionShapeIR::Box {
            size: [200e-9, 20e-9, 6e-9],
            center: [0.0, 0.0, 0.0],
        },
        frame: fullmag_ir::RegionFrameIR::Object,
        enabled: true,
        priority: 1,
        mesh_policy: None,
        material_overrides: Vec::new(),
        texture_override: None,
        material_transition: None,
        realization_policy: fullmag_ir::RegionRealizationPolicyIR::Inherit,
    });
    let catalog = StudyProblemCatalog::from_entries(
        &study,
        vec![StudyProblemCatalogEntry::from_step(
            &study.steps[0],
            problem,
        )],
    )
    .unwrap();
    let catalog_value = serde_json::to_value(&catalog).unwrap();
    let template = RunSpecification::new(
        ProjectSnapshot::from_envelope(&definition).unwrap(),
        StudyReference {
            study_id: StudyId::parse(study.study_id.clone()).unwrap(),
            plan_version: study.schema_version.clone(),
            plan_sha256: study.canonical_sha256().unwrap(),
        },
        fullmag_session::canonical_json_sha256(&catalog_value),
        json!({}),
        RequestedExecution {
            backend: "fdm".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: Some(RequestedResourceBudget {
                cpu_millis: 100,
                memory_bytes: 1,
                gpu_memory_bytes: 0,
                storage_bytes: 1,
            }),
        },
    );
    let batch_request = BatchExpansionRequest {
        batch_id: "batch-http".into(),
        strategy: BatchExecutionStrategy::Independent,
        failure_policy: fullmag_application::BatchFailurePolicy::ContinueIndependent,
        template,
        axes: vec![BatchAxis {
            name: "field_z".into(),
            target: BatchAxisTarget::ExternalFieldB {
                step_id: "step:run".into(),
                direction: [0.0, 0.0, 1.0],
            },
            value_kind: BatchAxisValueKind::Number,
            canonical_unit: "T".into(),
            values: BatchAxisValues::List {
                values: vec![json!(-0.01), json!(0.02)],
            },
            join: BatchAxisJoin::Cartesian,
        }],
        master_seed: 42,
        seed_name: "batch_seed".into(),
        max_cases: 16,
        max_parallel_cases: Some(2),
    };
    let body = json!({
        "archive_base64": base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            &archive,
        ),
        "idempotency_key": "submit-batch-http",
        "batch_request": batch_request,
        "study_plan": study,
        "study_problem_catalog": catalog,
        "asset_paths": {},
    });
    let submit = |body: String| {
        Request::builder()
            .method(Method::POST)
            .uri("/v2/persistence/projects/project-batch-http/batches")
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    };
    let first = app
        .clone()
        .oneshot(submit(body.to_string()))
        .await
        .unwrap();
    let first_status = first.status();
    let accepted = body_json(first).await;
    assert_eq!(first_status, StatusCode::CREATED, "batch submit: {accepted}");
    assert_eq!(accepted["disposition"], "accepted");
    assert_eq!(accepted["batch_id"], "batch-http");
    assert_eq!(accepted["case_count"], 2);

    let replay = app
        .clone()
        .oneshot(submit(body.to_string()))
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::OK);
    assert_eq!(body_json(replay).await["disposition"], "replayed");

    let listed = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v2/persistence/projects/project-batch-http/batches?limit=10")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let listed = body_json(listed).await;
    assert_eq!(listed["batches"].as_array().unwrap().len(), 1);
    assert_eq!(listed["batches"][0]["manifest_sha256"], accepted["manifest_sha256"]);
    assert_eq!(listed["batches"][0]["published_case_count"], 0);
    assert_eq!(listed["batches"][0]["expansion_state"], "pending");

    let cases_route = concat!(
        "/v2/persistence/projects/project-batch-http/batches/batch-http/cases",
        "?limit=10",
    );
    let cases = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(cases_route)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cases.status(), StatusCode::OK);
    let cases = body_json(cases).await;
    assert_eq!(cases["axes"][0]["name"], "field_z");
    assert_eq!(cases["axes"][0]["canonical_unit"], "T");
    assert_eq!(cases["cases"].as_array().unwrap().len(), 2);
    assert_eq!(cases["cases"][0]["state"], "pending_expansion");
    assert!(cases["cases"][0]["planned_run_id"].as_str().is_some());
    assert!(cases["cases"][0]["published_run"].is_null());

    let store = fullmag_session::SessionStore::open_existing(
        state.submit_store_root.as_ref().unwrap(),
    )
    .unwrap();
    let batch_intent = store
        .read_batch_intent("batch-http")
        .unwrap()
        .expect("accepted batch intent is durable");
    let manifest_bytes = store
        .cas()
        .get(&batch_intent.manifest_object_ref)
        .unwrap()
        .expect("accepted batch manifest is durable");
    let mut manifest: fullmag_application::BatchExpansionManifest =
        serde_json::from_slice(&manifest_bytes).unwrap();
    let initial_progress = store
        .read_batch_expansion_progress(&batch_intent.batch_id)
        .unwrap()
        .expect("accepted batch submission seeds durable expansion progress");
    assert_eq!(
        initial_progress.total_cases,
        u64::try_from(manifest.cases.len()).unwrap()
    );
    assert_eq!(initial_progress.sequence, 1);
    assert_eq!(initial_progress.next_case_index, 0);
    assert_eq!(
        initial_progress.state,
        fullmag_session::FmsBatchExpansionState::Pending
    );

    // Recreate the publisher crash window: the child intent commits before
    // next_case_index advances, so the first child is at the cursor boundary.
    let source_study: StudyPlan = serde_json::from_value(body["study_plan"].clone()).unwrap();
    let source_catalog: StudyProblemCatalog =
        serde_json::from_value(body["study_problem_catalog"].clone()).unwrap();
    let first_case_id = manifest.cases[0].case_id.clone();
    let materialized_case = fullmag_application::materialize_independent_batch_case(
        &mut manifest,
        &first_case_id,
        &source_study,
        &source_catalog,
    )
    .unwrap();
    let output_storage: fullmag_ir::OutputStorageIR = serde_json::from_value(
        batch_intent.specification["output_storage"]["settings"].clone(),
    )
    .unwrap();
    let materialized_case = fullmag_application::bind_batch_case_output_storage(
        &materialized_case,
        &output_storage,
    )
    .unwrap();
    let child_identity = format!("{}\0{}", batch_intent.batch_id, first_case_id);
    let child_intent = fullmag_application::RunIntent::new(
        format!(
            "batch-case-{}",
            fullmag_session::hex_sha256(child_identity.as_bytes())
        ),
        materialized_case.specification,
    );
    let pre_cursor_receipt =
        crate::run_intent_persistence::commit_validated_run_intent_with_backlog_limit(
            &store,
            &child_intent,
            &definition,
            &materialized_case.study,
            &materialized_case.catalog,
            &std::collections::BTreeMap::new(),
            std::num::NonZeroUsize::new(8).unwrap(),
        )
        .unwrap();
    assert_eq!(
        pre_cursor_receipt.disposition,
        fullmag_application::SubmitDisposition::Accepted
    );
    assert_eq!(
        pre_cursor_receipt.run_id.as_str(),
        child_intent.specification.run_id.as_str()
    );

    let pending_materialization = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(cases_route)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pending_materialization.status(), StatusCode::OK);
    let pending_materialization = body_json(pending_materialization).await;
    let pending_run = &pending_materialization["cases"][0]["published_run"];
    assert_eq!(
        pending_materialization["cases"][0]["state"],
        "pending_materialization"
    );
    assert_eq!(pending_run["run_id"], cases["cases"][0]["planned_run_id"]);
    assert_eq!(pending_run["catalog_state"], "pending_materialization");
    assert!(pending_run["catalog_revision"].is_null());
    assert_eq!(pending_run["tasks"].as_array().unwrap().len(), 0);

    let batches_with_unadvanced_child = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v2/persistence/projects/project-batch-http/batches?limit=10")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batches_with_unadvanced_child.status(), StatusCode::OK);
    let batches_with_unadvanced_child = body_json(batches_with_unadvanced_child).await;
    assert_eq!(
        batches_with_unadvanced_child["batches"][0]["published_case_count"],
        0
    );
    assert_eq!(
        batches_with_unadvanced_child["batches"][0]["expansion_state"],
        "pending"
    );

    // Recovery replays the same child intent idempotently, then advances the
    // durable cursor; the case row was already visible before that advance.
    assert_eq!(
        crate::run_intent_persistence::expand_pending_batch_children(
            &store,
            1,
            std::num::NonZeroUsize::new(8).unwrap(),
        )
        .unwrap(),
        1
    );

    let first_run_id = cases["cases"][0]["planned_run_id"].as_str().unwrap();
    crate::run_intent_persistence::materialize_accepted_run_catalog(
        &store,
        first_run_id,
        &ProjectId::parse("project-batch-http").unwrap(),
    )
    .unwrap();
    drop(store);

    let materialized = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(concat!(
                    "/v2/persistence/projects/project-batch-http/batches/batch-http/cases",
                    "?limit=1",
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(materialized.status(), StatusCode::OK);
    let materialized = body_json(materialized).await;
    assert_eq!(materialized["cases"].as_array().unwrap().len(), 1);
    assert_eq!(materialized["cases"][0]["state"], "materialized");
    assert_eq!(
        materialized["next_cursor"],
        materialized["cases"][0]["case_id"]
    );
    let published_run = &materialized["cases"][0]["published_run"];
    assert_eq!(published_run["run_id"], first_run_id);
    assert_eq!(published_run["catalog_state"], "materialized");
    assert_eq!(published_run["catalog_revision"], 1);
    assert_eq!(published_run["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(published_run["tasks"][0]["lifecycle"], "accepted");
    assert_eq!(published_run["tasks"][0]["cancellation_requested"], false);

    let task_id = published_run["tasks"][0]["task_id"].as_str().unwrap();
    let case_id = materialized["cases"][0]["case_id"].as_str().unwrap();
    let retry_not_terminal = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/v2/persistence/projects/project-batch-http/runs/{first_run_id}/tasks/{task_id}/retry",
                ))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "retry_id": "retry-batch-case",
                        "expected_catalog_revision": 1,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retry_not_terminal.status(), StatusCode::CONFLICT);

    let batch_retry_not_terminal = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/persistence/projects/project-batch-http/batches/batch-http/commands")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "command_id": "batch-retry-not-terminal",
                        "expected_revision": 0,
                        "action": "retry",
                        "reason": "operator retry reconciliation test",
                        "retry": {
                            "case_id": case_id,
                            "task_id": task_id,
                            "retry_id": "retry-batch-command",
                            "expected_catalog_revision": 1,
                        },
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batch_retry_not_terminal.status(), StatusCode::CONFLICT);

    let batches_after_retry_rejection = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v2/persistence/projects/project-batch-http/batches?limit=10")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batches_after_retry_rejection.status(), StatusCode::OK);
    let batches_after_retry_rejection = body_json(batches_after_retry_rejection).await;
    assert_eq!(
        batches_after_retry_rejection["batches"][0]["command_revision"],
        0
    );

    let cancellation = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/v2/persistence/projects/project-batch-http/runs/{first_run_id}/tasks/{task_id}/cancellation",
                ))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "reason": "batch cancellation reconciliation test",
                        "cancellation_id": "cancel-batch-case",
                        "expected_catalog_revision": 1,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancellation.status(), StatusCode::ACCEPTED);

    let cancellation_reflected = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(concat!(
                    "/v2/persistence/projects/project-batch-http/batches/batch-http/cases",
                    "?limit=1",
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancellation_reflected.status(), StatusCode::OK);
    let cancellation_reflected = body_json(cancellation_reflected).await;
    assert_eq!(
        cancellation_reflected["cases"][0]["published_run"]["tasks"][0]
            ["cancellation_requested"],
        true
    );

    let second_page = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(format!(
                    "/v2/persistence/projects/project-batch-http/batches/batch-http/cases?limit=1&cursor={}",
                    materialized["next_cursor"].as_str().unwrap(),
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second_page.status(), StatusCode::OK);
    let second_page = body_json(second_page).await;
    assert_eq!(second_page["cases"].as_array().unwrap().len(), 1);
    assert_eq!(second_page["cases"][0]["state"], "pending_expansion");
    assert!(second_page["cases"][0]["published_run"].is_null());

    let mut changed = body;
    changed["batch_request"]["axes"][0]["values"]["values"][0] = json!(-0.02);
    let conflict = app
        .oneshot(submit(changed.to_string()))
        .await
        .unwrap();
    assert_eq!(conflict.status(), StatusCode::CONFLICT);
    assert!(state.current_live_state.read().await.is_none());
}

#[tokio::test]
async fn project_document_transport_creates_and_reopens_without_runtime_mutation() {
    let state = test_app_state();
    let app = build_v2_router().with_state(state.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/persistence/projects")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"name": "API project"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::CREATED);
    let created = body_json(response).await;
    assert_eq!(created["name"], "API project");
    assert_eq!(created["mode"]["kind"], "read_write");
    assert_eq!(created["durability"], "memory_only");
    let project_id = created["project_id"].as_str().unwrap().to_string();
    let archive_base64 = created["archive_base64"].as_str().unwrap().to_string();
    assert!(!archive_base64.is_empty());

    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/persistence/projects/open")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "display_name": "api-project.fms",
                        "archive_base64": archive_base64,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let opened = body_json(response).await;
    assert_eq!(opened["project_id"], project_id);
    assert_eq!(opened["mode"]["kind"], "read_write");
    assert_eq!(opened["durability"], "memory_only");
    assert!(state.current_live_state.read().await.is_none());
}

#[tokio::test]
async fn woodpile_project_fms_reopens_edited_geometry_and_distinct_local_rules() {
    use base64::Engine as _;
    use serde_json::{json, Value};
    use std::io::Read as _;

    // Each cold open has a fresh runtime, policy and workspace database. Only
    // the archive in this test's private directory crosses the boundary.
    fn app(root: &Path) -> axum::Router {
        let mut state = test_app_state();
        let config = Arc::get_mut(&mut state).unwrap();
        config.repo_root = crate::script::repo_root();
        config.current_workspace_root = root.to_path_buf();
        config.workspace_db_path_override = Some(root.join(format!("{}.db", uuid_v4_hex())));
        config.data_root_policy =
            Arc::new(crate::data_root::DataRootPolicy::local_for_workspace(root));
        build_v2_router().with_state(state)
    }

    async fn post(router: &axum::Router, suffix: &str, body: Value, expected: StatusCode) -> Value {
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/v2/persistence/projects{suffix}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let resource = body_json(response).await;
        assert_eq!(status, expected, "POST projects{suffix}: {resource}");
        resource
    }

    fn export_scene(root: &Path, source: &[u8]) -> Value {
        let logical = root.join("woodpile.py");
        fs::write(&logical, source).unwrap();
        let exported = crate::script::export_scene_document_from_source_snapshot(
            &crate::script::repo_root(),
            root,
            &logical,
            source,
        )
        .expect("lightweight scene export of the trusted coupon");
        serde_json::to_value(exported.scene_document).unwrap()
    }

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("woodpile.fms");
    let mut scene = export_scene(
        root,
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/fem_woodpile_mesh_qa.py"
        )),
    );
    assert_eq!(scene["objects"][0]["id"], "woodpile-coupon");
    assert_eq!(scene["objects"][0]["geometry"]["geometry_kind"], "Woodpile");
    scene["study"]["fem_magnetization_order"] = json!(2);
    let rule = |id: &str, hmax: f64| json!({
        "kind": "LocalRule", "params": {
            "id": id, "name": id, "frame": "object", "enabled": true,
            "target": {"kind": "layers", "layer": 0, "state": "overlap", "radius": 20e-9},
            "hmax": hmax, "transition": 10e-9,
            "exclude": ["L0:R0/L1:R0"], "overrides": {"L0:R2/L1:R2": 1e-9}
        }
    });
    let fields = json!([
        rule("contact-a", 2e-9), rule("contact-b", 1.5e-9),
        {"kind":"LocalRule", "params":{
            "id":"curves", "name":"All curves", "frame":"object", "enabled":true,
            "hmax":2e-9, "transition":4e-9, "target":{
                "kind":"cad", "level":"edge", "mode":"all", "include":[], "exclude":[],
                "scope":"material", "hmin":1e-9, "thickness":3e-9, "angle_deg":35.0, "growth":1.25
            }
        }}
    ]);
    let object = &mut scene["objects"][0];
    object["object_mesh"]["size_fields"] = fields.clone();
    object["mesh_override"] = object["object_mesh"].clone();

    let mut project = post(
        &app(root),
        "",
        json!({"name": "Woodpile QA"}),
        StatusCode::CREATED,
    )
    .await;
    let project_id = project["project_id"].clone();
    let mut previous_hash = None;
    for (index, pitch) in [90e-9, 94e-9].into_iter().enumerate() {
        if index != 0 {
            // Edit only the geometry loaded from disk. No rule is reattached.
            scene = project["authoring_scene_document"].clone();
            scene["objects"][0]["geometry"]["geometry_params"]["pitch"] = json!(pitch);
            scene["revision"] = json!(scene["revision"].as_u64().unwrap() + 1);
        }
        let authored = post(
            &app(root),
            "/authoring",
            json!({
                "display_name": "woodpile.fms", "archive_base64": project["archive_base64"],
                "expected_project_id": project_id, "expected_revision": project["revision"],
                "scene_document": scene
            }),
            StatusCode::OK,
        )
        .await;
        let archive = &authored["archive_base64"];
        let detached = post(
            &app(root),
            "/open",
            json!({"display_name": "woodpile.fms", "archive_base64": archive}),
            StatusCode::OK,
        )
        .await;
        let submitted = base64::engine::general_purpose::STANDARD
            .decode(archive.as_str().unwrap())
            .unwrap();
        assert_eq!(detached["source_hash"], format!("{:x}", Sha256::digest(submitted)));
        assert_eq!(detached["project_id"], project_id);
        assert_eq!(detached["revision"], authored["revision"]);
        assert_eq!(detached["authoring_scene_document"], scene);
        let receipt = post(
            &app(root),
            "/save",
            json!({
                "target_path": path, "archive_base64": archive,
                "expected_project_id": project_id, "expected_revision": project["revision"]
            }),
            if index == 0 {
                StatusCode::CREATED
            } else {
                StatusCode::OK
            },
        )
        .await;
        assert!(receipt["revision"].as_u64().unwrap() > project["revision"].as_u64().unwrap());
        assert_eq!(receipt["project_id"], project_id);
        assert_eq!(receipt["durability"]["kind"], "filesystem_synced");
        assert_eq!(receipt["durability"]["data_file_synced"], true);
        let bytes = fs::read(&path).unwrap();
        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(receipt["source_hash"], digest);
        assert_ne!(previous_hash.as_ref(), Some(&digest));
        previous_hash = Some(digest);

        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert!(zip.by_name("manifest/session.json").is_err());
        assert!(zip.by_name("manifest/workspace.json").is_err());
        let manifest: Value =
            serde_json::from_reader(zip.by_name("manifest/project.json").unwrap()).unwrap();
        assert_eq!(manifest["format"], "fullmag.project.archive.v1");
        assert_eq!(
            manifest["project_schema"],
            fullmag_application::CURRENT_PROJECT_SCHEMA
        );
        assert_eq!(manifest["scene_schema"], "scene.v2");
        assert_eq!(manifest["source"], "project/source.py");
        let mut source = String::new();
        zip.by_name("project/source.py")
            .unwrap()
            .read_to_string(&mut source)
            .unwrap();
        assert!(source.contains("fm.Woodpile("));
        assert!(source.contains("study.fem_magnetization_order(2)"));
        assert_eq!(source.matches(".mesh.local_rule(").count(), 3);

        project = post(
            &app(root),
            "/open-path",
            json!({"path": path, "include_archive_base64": true}),
            StatusCode::OK,
        )
        .await;
        assert_eq!(project["revision"], receipt["revision"]);
        assert_eq!(project["project_id"], project_id);
        assert_eq!(project["persisted_revision"], receipt["revision"]);
        assert_eq!(project["source_hash"], receipt["source_hash"]);
        assert_eq!(project["authoring_scene_document"], scene);
        let recovered = export_scene(root, source.as_bytes());
        for actual in [&project["authoring_scene_document"], &recovered] {
            assert_eq!(actual["study"]["fem_magnetization_order"], 2);
            let body = &actual["objects"][0];
            assert_eq!(body["object_mesh"]["order"], 1);
            assert_eq!(body["id"], "woodpile-coupon");
            assert_eq!(body["geometry"]["geometry_kind"], "Woodpile");
            assert_eq!(body["geometry"]["geometry_params"]["pitch"], json!(pitch));
            assert_eq!(body["object_mesh"]["size_fields"], fields);
            assert_eq!(body["mesh_override"]["size_fields"], fields);
        }
    }
}

#[tokio::test]
async fn project_document_transport_rejects_invalid_archive_before_application_open() {
    let app = test_router();
    let response = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/persistence/projects/open")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "display_name": "broken.fms",
                        "archive_base64": "not-base64",
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await["code"],
        "invalid_project_archive_encoding"
    );
}

#[test]
fn accepted_worker_runner_outputs_use_explicit_typed_allowlist() {
    use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
    use fullmag_runner::{RunResult, RunStatus, StepStats};

    let output_dir = std::env::temp_dir().join(format!(
        "fullmag-worker-output-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&output_dir).unwrap();
    std::fs::write(
        output_dir.join("m_initial.json"),
        worker_test_magnetization_artifact(0, 0.0, 0.0, [1.0, 0.0, 0.0]),
    )
    .unwrap();
    std::fs::write(
        output_dir.join("m_final.json"),
        worker_test_magnetization_artifact(3, 2.5e-12, 0.5e-12, [0.0, 1.0, 0.0]),
    )
    .unwrap();

    let result = RunResult {
        status: RunStatus::Completed,
        steps: vec![StepStats {
            step: 3,
            time: 2.5e-12,
            dt: 0.5e-12,
            e_total: -4.25e-18,
            ..StepStats::default()
        }],
        final_magnetization: vec![[0.0, 1.0, 0.0]],
        completion: None,
    };
    let declared = vec![
        StudyOutputPort {
            port_id: "initial_state".into(),
            data_kind: StudyPortDataKind::InitialState,
        },
        StudyOutputPort {
            port_id: "final_state".into(),
            data_kind: StudyPortDataKind::State,
        },
        StudyOutputPort {
            port_id: "total_energy".into(),
            data_kind: StudyPortDataKind::Scalar,
        },
    ];

    let outputs = crate::accepted_study_worker::collect_runner_study_outputs(
        &declared,
        "case-main",
        &result,
        &output_dir,
        16 * 1024,
    )
    .unwrap();

    assert_eq!(outputs.len(), 3);
    assert_eq!(outputs[0].port_id, "initial_state");
    assert_eq!(outputs[1].port_id, "final_state");
    assert_eq!(outputs[2].port_id, "total_energy");
    assert!(outputs.iter().all(|output| output.case_id == "case-main"));
    let initial = fullmag_application::decode_study_artifact_bytes(
        "initial_state",
        &outputs[0].codec_id,
        &outputs[0].codec_version,
        &outputs[0].bytes,
    )
    .unwrap();
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(initial) = initial else {
        panic!("initial_state must use the magnetization codec");
    };
    assert_eq!(initial.step, 0);
    assert_eq!(initial.values, vec![[1.0, 0.0, 0.0]]);

    let final_state = fullmag_application::decode_study_artifact_bytes(
        "state",
        &outputs[1].codec_id,
        &outputs[1].codec_version,
        &outputs[1].bytes,
    )
    .unwrap();
    let fullmag_application::DecodedStudyArtifact::MagnetizationState(final_state) = final_state
    else {
        panic!("state must use the magnetization codec");
    };
    assert_eq!(final_state.step, 3);
    assert_eq!(final_state.time_s, 2.5e-12);
    assert_eq!(final_state.values, vec![[0.0, 1.0, 0.0]]);
    let scalar = fullmag_application::decode_study_artifact_bytes(
        "scalar",
        &outputs[2].codec_id,
        &outputs[2].codec_version,
        &outputs[2].bytes,
    )
    .unwrap();
    let fullmag_application::DecodedStudyArtifact::Scalar(scalar) = scalar else {
        panic!("total_energy must use the scalar codec");
    };
    assert_eq!(scalar.quantity_id, "E_total");
    assert_eq!(scalar.unit, "J");
    assert_eq!(scalar.value_si, -4.25e-18);
    assert_eq!(scalar.step, 3);
    assert_eq!(scalar.time_s, 2.5e-12);

    std::fs::remove_dir_all(output_dir).unwrap();
}

#[test]
fn accepted_worker_runner_outputs_fail_closed_for_unbound_or_incomplete_results() {
    use fullmag_authoring::{StudyOutputPort, StudyPortDataKind};
    use fullmag_runner::{RunResult, RunStatus, StepStats};

    let output_dir = std::env::temp_dir().join(format!(
        "fullmag-worker-output-reject-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&output_dir).unwrap();
    let completed = RunResult {
        status: RunStatus::Completed,
        steps: vec![StepStats::default()],
        final_magnetization: vec![[1.0, 0.0, 0.0]],
        completion: None,
    };

    let unsupported = [StudyOutputPort {
        port_id: "max_torque".into(),
        data_kind: StudyPortDataKind::Scalar,
    }];
    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &unsupported,
        "default",
        &completed,
        &output_dir,
        1024,
    )
    .is_err());

    let declared = [StudyOutputPort {
        port_id: "final_state".into(),
        data_kind: StudyPortDataKind::State,
    }];
    let failed = RunResult {
        status: RunStatus::Failed,
        ..completed.clone()
    };
    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &declared,
        "default",
        &failed,
        &output_dir,
        1024,
    )
    .is_err());

    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &declared,
        "default",
        &completed,
        &output_dir,
        1024,
    )
    .is_err());

    std::fs::write(
        output_dir.join("m_final.json"),
        worker_test_magnetization_artifact(1, 1.0e-12, 1.0e-12, [1.0, 0.0, 0.0]),
    )
    .unwrap();
    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &declared,
        "default",
        &completed,
        &output_dir,
        1,
    )
    .is_err());
    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &declared,
        "../escape",
        &completed,
        &output_dir,
        1024,
    )
    .is_err());

    let scalar_port = [StudyOutputPort {
        port_id: "total_energy".into(),
        data_kind: StudyPortDataKind::Scalar,
    }];
    let no_steps = RunResult {
        steps: Vec::new(),
        ..completed.clone()
    };
    assert!(crate::accepted_study_worker::collect_runner_study_outputs(
        &scalar_port,
        "default",
        &no_steps,
        &output_dir,
        1024,
    )
    .is_err());
    std::fs::remove_dir_all(output_dir).unwrap();
}

fn worker_test_magnetization_artifact(
    step: u64,
    time: f64,
    solver_dt: f64,
    value: [f64; 3],
) -> Vec<u8> {
    let layout = serde_json::json!({
        "backend": "fdm",
        "origin_m": [0.0, 0.0, 0.0],
        "grid_cells": [1, 1, 1],
        "cell_size": [1.0e-9, 1.0e-9, 1.0e-9],
        "total_cell_count": 1,
        "grid_fingerprint": "a".repeat(64),
    });
    let layout_sha256 = fullmag_application::study_state_layout_sha256(&layout).unwrap();
    serde_json::to_vec(&serde_json::json!({
        "observable": "m",
        "unit": "1",
        "step": step,
        "time": time,
        "solver_dt": solver_dt,
        "layout": layout,
        "provenance": {"execution_resolution": {"resolved_backend": "fdm"}},
        "state_identity": {
            "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
            "backend": "fdm",
            "layout_sha256": layout_sha256,
            "sample_count": 1,
        },
        "values": [value],
    }))
    .unwrap()
}

// ─── script to project (`POST /v2/persistence/projects/from-script`) ────────

fn from_script_test_app() -> (axum::Router, PathBuf) {
    // The clock is too coarse on Windows to keep parallel tests apart.
    let unique = format!("{}-{}", std::process::id(), crate::uuid_v4_hex());
    let root = std::env::temp_dir().join(format!("fullmag-api-from-script-{unique}"));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).expect("workspace dir");
    let mut state = test_app_state();
    {
        let state_mut = Arc::get_mut(&mut state).expect("test state should be uniquely owned");
        state_mut.repo_root = crate::script::repo_root();
        state_mut.current_workspace_root = workspace;
    }
    (build_v2_router().with_state(state), root)
}

async fn post_from_script(
    app: &axum::Router,
    body: serde_json::Value,
) -> (StatusCode, serde_json::Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v2/persistence/projects/from-script")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

fn open_archive_documents(
    archive_base64: &str,
) -> (
    fullmag_application::ProjectEnvelope,
    std::collections::BTreeMap<String, Vec<u8>>,
) {
    use base64::Engine as _;
    use fullmag_application::*;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(archive_base64)
        .expect("archive is base64");
    let opened = FileProjectRepository::new()
        .open(ProjectSource::Bytes {
            display_name: "from-script.fms".into(),
            bytes,
        })
        .expect("archive reopens");
    let documents = opened
        .envelope
        .opaque_documents
        .iter()
        .map(|document| (document.path().to_string(), document.bytes().to_vec()))
        .collect();
    (opened.envelope, documents)
}

const FROM_SCRIPT_VALID: &str = r#"
import fullmag as fm

print("script output that must not break the helper answer")
study = fm.study("from_script_demo")
study.engine("fem")

body = study.geometry(fm.Box(100e-9, 40e-9, 5e-9), name="body")
body.Ms = 800e3
body.Aex = 13e-12
body.alpha = 0.1
body.m = fm.texture.uniform(1, 0, 0)

study.run(1e-12)
"#;

#[tokio::test]
async fn from_script_embeds_script_provenance_and_survives_open_and_authoring() {
    let (app, root) = from_script_test_app();
    let (status, json) = post_from_script(
        &app,
        serde_json::json!({
            "source": {"name": "dir/from script demo.py", "text": FROM_SCRIPT_VALID},
            "origin": "template:demo",
            "consent": {"executed_by_user": true},
        }),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "from-script response: {json:?}"
    );

    let sha = format!("{:x}", Sha256::digest(FROM_SCRIPT_VALID.as_bytes()));
    assert_eq!(json["name"], "from script demo");
    assert_eq!(json["script_import"]["name"], "from script demo.py");
    assert_eq!(json["script_import"]["sha256"], sha);
    assert_eq!(json["script_import"]["origin"], "template:demo");
    assert_eq!(
        json["script_import"]["script_path"],
        "project/source/script.py"
    );
    assert_eq!(json["script_import"]["fidelity"]["scene_exported"], true);
    let round_trip = json["script_import"]["fidelity"]["round_trip"]
        .as_str()
        .unwrap();
    assert!(
        matches!(round_trip, "verified" | "failed" | "not_checked"),
        "round_trip: {round_trip}"
    );
    assert!(
        !json["script_import"]["fidelity"]["notes"]
            .as_array()
            .unwrap()
            .is_empty(),
        "fidelity must always explain itself: {json:?}"
    );

    let archive = json["archive_base64"].as_str().unwrap().to_string();
    let (envelope, documents) = open_archive_documents(&archive);
    assert_eq!(
        documents["project/source/script.py"],
        FROM_SCRIPT_VALID.as_bytes(),
        "the original script is embedded byte for byte"
    );
    let meta: serde_json::Value =
        serde_json::from_slice(&documents["project/source/script.json"]).unwrap();
    assert_eq!(meta["sha256"], sha);
    assert_eq!(meta["name"], "from script demo.py");
    assert_eq!(meta["origin"], "template:demo");
    assert_eq!(meta["fidelity"], json["script_import"]["fidelity"]);
    let provenance = fullmag_workspace_inspect::provenance::parse_provenance(
        &documents["project/provenance.json"],
    )
    .expect("provenance parses");
    let history = provenance["history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["kind"], "import");
    assert_eq!(
        history[0]["summary"],
        format!("Created from script from script demo.py ({})", &sha[..12])
    );
    // The scene is the exported SceneDocument, not a blank project.
    assert!(envelope
        .definition
        .scene
        .value()
        .get("objects")
        .and_then(serde_json::Value::as_array)
        .is_some_and(|objects| !objects.is_empty()));

    // Open (definition only, nothing runs) returns the same documents.
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v2/persistence/projects/open")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "display_name": "from-script.fms",
                        "archive_base64": archive,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let reopened = body_json(response).await;
    let (_, reopened_documents) =
        open_archive_documents(reopened["archive_base64"].as_str().unwrap());
    for path in [
        "project/source/script.py",
        "project/source/script.json",
        "project/provenance.json",
    ] {
        assert_eq!(
            reopened_documents[path], documents[path],
            "{path} survives open"
        );
    }

    // An authoring update replaces project/source.py, never the embedded script.
    let scene = envelope.definition.scene.value().clone();
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v2/persistence/projects/authoring")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({
                        "display_name": "from-script.fms",
                        "archive_base64": reopened["archive_base64"],
                        "expected_project_id": reopened["project_id"],
                        "expected_revision": reopened["revision"],
                        "scene_document": scene,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let authoring_status = response.status();
    let authored = body_json(response).await;
    assert_eq!(authoring_status, StatusCode::OK, "authoring: {authored:?}");
    let (_, authored_documents) =
        open_archive_documents(authored["archive_base64"].as_str().unwrap());
    assert_eq!(
        authored_documents["project/source/script.py"],
        FROM_SCRIPT_VALID.as_bytes(),
        "authoring never rewrites the embedded script"
    );
    assert_eq!(
        authored_documents["project/provenance.json"],
        documents["project/provenance.json"]
    );

    // Nothing is left behind in managed storage.
    let leftovers = fs::read_dir(root.join("workspace"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".fullmag-script-import-")
        })
        .count();
    assert_eq!(leftovers, 0);
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn consistent_p2_project_retains_the_basis_in_saved_scene_and_editable_python() {
    let source = r#"import fullmag as fm
study = fm.study("consistent-p2")
study.engine("fem")
study.device("cpu", precision="double")
study.fem_magnetization_order(2)
study.fem_p2_formulation("lagrange_consistent")
study.universe(mode="manual", size=(90e-9, 90e-9, 50e-9))
study.universe.mesh(maximum_element_size=30e-9)
body = study.geometry(fm.Box(30e-9, 30e-9, 10e-9), name="Ni")
body.Ms = 490e3
body.Aex = 9e-12
body.alpha = 0.02
body.m = fm.texture.uniform(1, 0, 0)
body.mesh(maximum_element_size=5e-9, order=1)
study.exchange()
study.b_ext(0.1, 0, 0)
study.demag(realization="poisson_dirichlet")
study.stages.add_relax(stage_id="relax", algorithm="tangent_newton", tolA=0.001, max_steps=10)
study.stages.add_frequency_response(
    frequencies_hz=[14.263e9], include_demag=True, excitation_field_au_per_m=(0., 0., 1.),
    damping_policy="include", equilibrium_source="relax", bc="free",
    solver_method="lagrange_direct_fp32", solver_preconditioner_workspace_bytes=30064771072,
)
"#;
    let (app, root) = from_script_test_app();
    let (status, project) = post_from_script(&app, serde_json::json!({
        "source": {"name": "consistent-p2.py", "text": source},
        "consent": {"executed_by_user": true}
    })).await;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    let (envelope, _) = open_archive_documents(project["archive_base64"].as_str().unwrap());
    let scene = envelope.definition.scene.value();
    assert_eq!(scene["study"]["fem_p2_formulation"], "lagrange_consistent");
    let response = app.oneshot(Request::builder()
        .method("POST").uri("/v2/persistence/projects/authoring")
        .header("content-type", "application/json")
        .body(Body::from(serde_json::json!({
            "display_name": "consistent-p2.fms",
            "archive_base64": project["archive_base64"],
            "expected_project_id": project["project_id"],
            "expected_revision": project["revision"],
            "scene_document": scene,
        }).to_string())).unwrap()).await.unwrap();
    let status = response.status();
    let authored = body_json(response).await;
    assert_eq!(status, StatusCode::OK, "{authored}");
    let (reopened, _) = open_archive_documents(authored["archive_base64"].as_str().unwrap());
    let saved = reopened.definition.scene.value();
    assert_eq!(saved["study"]["fem_p2_formulation"], "lagrange_consistent");
    let script = std::str::from_utf8(reopened.source.as_ref().unwrap().bytes()).unwrap();
    assert_eq!(script.matches("study.fem_p2_formulation(").count(), 1);
    assert!(script.contains("lagrange_consistent") && script.contains("tangent_newton"));
    assert!(script.contains("lagrange_direct_fp32") && script.contains("30064771072"));
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn canonical_nonmagnetic_antenna_script_archive_has_lossless_cold_open_projection() {
    use base64::Engine as _;
    use fullmag_application::{FileProjectRepository, RawJsonEnvelope};
    let source = include_str!(concat!(env!("CARGO_MANIFEST_DIR"),
        "/../../examples/fem_antenna_closed_loop_nonmagnetic.py"));
    let (app, root) = from_script_test_app();
    let (status, imported) = post_from_script(&app, serde_json::json!({
        "source":{"name":"fem_antenna_closed_loop_nonmagnetic.py","text":source},
        "consent":{"executed_by_user":true}
    })).await;
    assert_eq!(status, StatusCode::CREATED, "{imported:?}");
    assert_eq!(imported["script_import"]["fidelity"]["round_trip"], "verified");
    let (envelope, documents) = open_archive_documents(imported["archive_base64"].as_str().unwrap());
    assert_eq!(documents["project/source/script.py"], source.as_bytes());
    assert!(!documents.contains_key("project/scene_document.json"), "the core scene is never opaque");

    // Exercise the real public Python producer and canonical archive encoder,
    // not a hand-written minimal scene fixture or a running solver/session.
    for mutation in 0..8 {
        let mut draft = envelope.clone();
        let mut raw = draft.definition.scene.value().clone();
        match mutation {
            0 => {}
            1 => { raw["objects"][0]["future"] = serde_json::Value::Null; }
            2 => { raw["objects"][0]["geometry"]["future"] = serde_json::json!({}); }
            3 => { raw["objects"][0]["transform"]["future"] = serde_json::json!([]); }
            4 => { raw["objects"][0]["future"] = serde_json::json!(""); }
            5 => { raw["study"]["solver"]["max_relaxation_time_s"] = serde_json::json!("1e-9"); }
            6 => { raw["study"]["mesh_defaults"]["boundary_layer_thickness"] = serde_json::json!("1e-9"); }
            _ => { raw["objects"][0]["mesh_override"]["boundary_layer_count"] = serde_json::json!(2); }
        }
        draft.replace_scene(RawJsonEnvelope::from_value(raw.clone()).unwrap()).unwrap();
        let archive = FileProjectRepository::new().encode_archive(&draft).unwrap();
        let response = app.clone().oneshot(Request::builder().method("POST")
            .uri("/v2/persistence/projects/open").header("content-type","application/json")
            .body(Body::from(serde_json::json!({"display_name":"antenna.fms",
                "archive_base64":base64::engine::general_purpose::STANDARD.encode(archive)}).to_string()))
            .unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let opened = body_json(response).await;
        if mutation == 0 {
            assert_eq!(opened["authoring_scene_document"], raw);
            let scene = &opened["authoring_scene_document"];
            assert_eq!(scene["objects"][0]["role"], "antenna");
            assert_eq!(scene["objects"][0]["visualization_hint"],
                serde_json::json!({"display":"shaded_frame","role":"antenna"}));
            assert!(scene["magnetization_assets"].as_array().unwrap().is_empty());
            assert!(scene["objects"].as_array().unwrap().iter().all(|object|
                object["magnetization_ref"].is_null() && object["physics_stack"].as_array().unwrap().is_empty()));
        } else {
            assert!(opened.get("authoring_scene_document").is_none(), "mutation {mutation}");
        }
        let (reopened, reopened_documents) = open_archive_documents(opened["archive_base64"].as_str().unwrap());
        assert_eq!(reopened.definition.scene.value(), &raw, "raw scene survives mutation {mutation}");
        assert_eq!(reopened_documents, documents, "opaque bytes survive mutation {mutation}");
    }
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn from_script_reports_export_failure_as_422_and_keeps_nothing() {
    let (app, root) = from_script_test_app();
    let (status, json) = post_from_script(
        &app,
        serde_json::json!({
            "source": {
                "name": "broken.py",
                "text": "import fullmag as fm\nraise RuntimeError('boom-marker-4711')\n",
            },
            "consent": {"executed_by_user": true},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{json:?}");
    assert_eq!(json["code"], "script_export_failed");
    assert!(
        json["message"]
            .as_str()
            .unwrap()
            .contains("boom-marker-4711"),
        "the helper's error is returned: {json:?}"
    );
    let leftovers = fs::read_dir(root.join("workspace")).unwrap().count();
    assert_eq!(leftovers, 0, "a failed export keeps nothing");
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn from_script_without_consent_is_refused_and_runs_nothing() {
    let (app, root) = from_script_test_app();
    let marker = root.join("executed.marker");
    let text = format!(
        "open({:?}, 'w').write('ran')\n",
        marker.display().to_string()
    );
    for consent in [
        serde_json::Value::Null,
        serde_json::json!({"executed_by_user": false}),
    ] {
        let mut body = serde_json::json!({"source": {"name": "x.py", "text": text}});
        if !consent.is_null() {
            body["consent"] = consent;
        }
        let (status, json) = post_from_script(&app, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{json:?}");
        assert_eq!(json["code"], "consent_required");
    }
    assert!(!marker.exists(), "the script must not run without consent");
    let _ = fs::remove_dir_all(root);
}

#[tokio::test]
async fn from_script_rejects_oversized_text_and_unsupported_item_ids() {
    let (app, root) = from_script_test_app();
    let (status, json) = post_from_script(
        &app,
        serde_json::json!({
            "source": {"name": "big.py", "text": "#".repeat(1024 * 1024 + 1)},
            "consent": {"executed_by_user": true},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{json:?}");
    assert_eq!(json["code"], "script_too_large");

    let (status, json) = post_from_script(
        &app,
        serde_json::json!({
            "script_item_id": "item-1",
            "consent": {"executed_by_user": true},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["code"], "invalid_workspace_item_id");

    let (status, json) = post_from_script(
        &app,
        serde_json::json!({"consent": {"executed_by_user": true}}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json["code"], "source_required");
    let _ = fs::remove_dir_all(root);
}

/// Survey fixture, not a gate: `FULLMAG_FROM_SCRIPT_SURVEY` lists script files
/// separated by `;`. Each goes through the real endpoint and the verdict is
/// printed (`--ignored --nocapture`).
#[tokio::test]
#[ignore = "survey over real example scripts; set FULLMAG_FROM_SCRIPT_SURVEY"]
async fn from_script_survey_over_example_files() {
    let list = std::env::var("FULLMAG_FROM_SCRIPT_SURVEY").expect("FULLMAG_FROM_SCRIPT_SURVEY");
    let (app, root) = from_script_test_app();
    for path in list.split(';').filter(|path| !path.trim().is_empty()) {
        let text = fs::read_to_string(path).expect("script is readable UTF-8");
        let name = Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        let started = std::time::Instant::now();
        let (status, json) = post_from_script(
            &app,
            serde_json::json!({
                "source": {"name": name, "text": text},
                "consent": {"executed_by_user": true},
            }),
        )
        .await;
        let seconds = started.elapsed().as_secs_f32();
        if status == StatusCode::CREATED {
            let fidelity = &json["script_import"]["fidelity"];
            println!(
                "SURVEY {name} | 201 | round_trip={} | {seconds:.1}s | notes={}",
                fidelity["round_trip"], fidelity["notes"]
            );
        } else {
            println!(
                "SURVEY {name} | {} | {} | {seconds:.1}s | {}",
                status.as_u16(),
                json["code"],
                json["message"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\n', " ")
            );
        }
    }
    let _ = fs::remove_dir_all(root);
}
