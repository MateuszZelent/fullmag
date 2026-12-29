//! Operator-only recovery of a previously reaped worker. No scheduler, process
//! control or lost-supervisor fallback belongs on this path.
use super::*;
use anyhow::ensure;
use fullmag_application::TaskClaim;
use fullmag_runtime_control::host_runtime::HostRuntimeAdmission;
use fullmag_session::{
    host_resource_ledger::{
        HostReservationIdentity, HostReservationOwner, HostResourceLedger, HostResourceReservation,
        HostResourceReservationState as HostState, HostWorkerLaunchGate,
    },
    repository_path::{checked_path, read_bounded_regular_file, validate_store_id},
    runtime_service::{
        validate_descriptor, RuntimeServiceConfig, RuntimeServiceLaunchGuard,
        RuntimeServiceOwnerDescriptor, RuntimeServiceOwnerLockGuard, RuntimeServiceState,
        RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
    },
    runtime_service_startup::RuntimeServiceStartupGuard,
    FmsHostLaunchBinding, FmsResourceLeaseState as LeaseState, FmsTaskLifecycle,
};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;

struct Args {
    store: PathBuf,
    config: PathBuf,
    pool: String,
    concurrency: usize,
    run: String,
    task: String,
    resource: String,
    attempt: String,
    epoch: u64,
    lease: String,
    request_sha: String,
    launch_token: String,
    config_sha: String,
    owner_sha: String,
    process_sha: String,
    slot_hashes: [String; 4],
    verify_only: bool,
}

fn parse(fields: impl IntoIterator<Item = String>) -> Result<Args> {
    let mut fields = fields.into_iter();
    let mut options = BTreeMap::new();
    let mut verify_only = false;
    while let Some(flag) = fields.next() {
        if flag == "--verify-only" {
            ensure!(!verify_only, "duplicate --verify-only");
            verify_only = true;
            continue;
        }
        let value = fields.next().context("missing settlement argument")?;
        ensure!(flag.starts_with("--") && !value.is_empty() && !value.starts_with("--"),
            "invalid settlement option or value");
        ensure!(options.insert(flag, value).is_none(), "duplicate settlement option");
    }
    let mut get = |flag: &str| options.remove(flag).with_context(|| format!("missing {flag}"));
    let store = PathBuf::from(get("--store-root")?);
    let config = PathBuf::from(get("--host-service-config")?);
    ensure!(store.is_absolute() && config.is_absolute(), "expected absolute operational paths");
    let epoch = get("--ownership-epoch")?.parse::<u64>()?;
    let concurrency = get("--max-concurrency")?.parse::<usize>()?;
    ensure!(epoch > 0 && concurrency == 1, "expected a positive epoch and a single supervisor slot");
    let launch_token = get("--consumed-launch-token")?;
    let uuid = uuid::Uuid::parse_str(&launch_token)?;
    ensure!(!uuid.is_nil() && uuid.to_string() == launch_token, "invalid consumed gate token");
    let mut identifier = |flag: &str| -> Result<String> {
        let value = get(flag)?;
        validate_store_id(&value)?;
        Ok(value)
    };
    let pool = identifier("--pool-id")?;
    let run = identifier("--run-id")?;
    let task = identifier("--task-id")?;
    let resource = identifier("--resource-id")?;
    let attempt = identifier("--attempt-id")?;
    let lease = identifier("--lease-token")?;
    let mut sha = |flag: &str| -> Result<String> {
        let value = get(flag)?;
        ensure!(value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "invalid SHA-256 for {flag}");
        Ok(value)
    };
    let args = Args {
        store, config, pool, concurrency, run, task, resource, attempt, epoch, lease, launch_token,
        request_sha: sha("--reservation-request-sha256")?,
        config_sha: sha("--host-config-sha256")?,
        owner_sha: sha("--owner-sha256")?,
        process_sha: sha("--process-receipt-sha256")?,
        slot_hashes: [sha("--slot-owner-sha256")?, sha("--worker-identity-sha256")?,
            sha("--observation-sha256")?, sha("--cleanup-sha256")?],
        verify_only,
    };
    ensure!(options.is_empty(), "unexpected option in observed exit settlement");
    Ok(args)
}

fn pinned(root: &Path, name: &str, digest: &str) -> Result<Vec<u8>> {
    let bytes = read_bounded_regular_file(root, name, 8 * 1024 * 1024)?;
    ensure!(fullmag_session::hex_sha256(&bytes) == digest, "changed settlement pin for {name}");
    Ok(bytes)
}

fn control_root(args: &Args) -> Result<PathBuf> {
    let control = PathBuf::from(std::env::var_os("FULLMAG_RUNTIME_CONTROL_ROOT")
        .context("missing runtime control root")?);
    let services = PathBuf::from(std::env::var_os("FULLMAG_RUNTIME_SERVICES_ROOT")
        .context("missing runtime services root")?);
    ensure!(control.is_absolute() && fs::canonicalize(&control)? == control
        && services == control.join("runtime-services")
        && args.config == control.join("runtime-service/docker-all.json")
        && fs::canonicalize(&args.config)? == args.config, "unexpected runtime configuration path");
    // Docker exposes the same private directory through the operational root
    // and through a nested mount below the accepted store. Lock only one inode.
    let native = fs::symlink_metadata(checked_path(&args.store, "runtime-services")?)?;
    let operational = fs::symlink_metadata(services)?;
    ensure!(native.is_dir() && operational.is_dir()
        && (native.dev(), native.ino()) == (operational.dev(), operational.ino()),
        "native runtime guards and launcher records are not the same mount");
    Ok(control)
}

fn validate_runtime(args: &Args, control: &Path) -> Result<(RuntimeServiceConfig, u32)> {
    let config: RuntimeServiceConfig = serde_json::from_slice(
        &pinned(control, "runtime-service/docker-all.json", &args.config_sha)?)?;
    config.validate()?;
    let owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(
        &pinned(&args.store, RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH, &args.owner_sha)?)?;
    validate_descriptor(&owner)?;
    let process: serde_json::Value = serde_json::from_slice(
        &pinned(control, "runtime-service/process-tree.json", &args.process_sha)?)?;
    let launch: serde_json::Value = serde_json::from_slice(&read_bounded_regular_file(
        &args.store, "runtime-services/LAUNCH.json", 64 * 1024)?)?;
    ensure!(owner.state == RuntimeServiceState::Failed && owner.target_id == config.target_id
        && owner.compute_pool_id.as_deref() == Some(args.pool.as_str())
        && owner.preparation_pool_id.as_deref() == Some(config.preparation_pool_id.as_str())
        && launch["schema_version"] == "runtime_service_launch.v1"
        && launch["state"] == "ready" && launch["pid"] == owner.pid
        && process_start_token(owner.pid)?.is_none(), "missing original failed owner or launch");
    ensure!(process["schema"] == "fullmag.docker-process-tree.v1"
        && process["state"] == "failed_outcome_retained" && process["api_diagnostic_only"] == true
        && process["accepted_store"].as_str() == args.store.to_str()
        && process["runtime_pid"].is_null() && process.get("api_exit_code").is_none()
        && process.get("terminal_service_owner").is_none(),
        "expected the retained diagnostic API");
    let mut ready: RuntimeServiceOwnerDescriptor = serde_json::from_value(process["service_owner"].clone())?;
    validate_descriptor(&ready)?;
    ensure!(ready.state == RuntimeServiceState::Ready && ready.children.len() == 2
        && owner.children.len() == 2, "missing original Ready service identity");
    for role in ["compute", "preparation"] {
        let child = owner.children.iter().find(|child| child.role == role).context("missing scheduler")?;
        ensure!(matches!(child.status.as_str(), "exited_success" | "exited_failure")
            && ready.children.iter().any(|old| old.role == role && old.pid == child.pid)
            && process_start_token(child.pid)?.is_none(), "scheduler is not the terminated Ready child");
    }
    ready.state = owner.state;
    ready.heartbeat_at = owner.heartbeat_at;
    ready.children = owner.children.clone();
    ensure!(ready == owner, "diagnostic API and failed owner differ");
    let api = u32::try_from(process["api_pid"].as_u64().context("missing diagnostic API PID")?)?;
    let fence = Path::new(process["api_failure_fence"].as_str().context("missing diagnostic API fence")?);
    let name = fence.file_name().and_then(|s| s.to_str()).context("invalid diagnostic fence")?;
    ensure!(api > 0 && fence == control.join("runtime-service").join(name)
        && name.starts_with("api-failure-") && name.ends_with(".json"), "invalid diagnostic fence path");
    let document: serde_json::Value = serde_json::from_slice(&read_bounded_regular_file(
        control, &format!("runtime-service/{name}"), 64 * 1024)?)?;
    let environment = fs::read(format!("/proc/{api}/environ"))?;
    let expected = format!("FULLMAG_API_RUNTIME_FAILURE_FENCE={}", fence.display());
    ensure!(document["schema"] == "fullmag.api-runtime-failure-fence.v1"
        && document["stage"] == "runtime_supervision" && document["api_pid"] == api
        && process.get("api_instance_id").is_none_or(|id| id == &document["api_instance_id"])
        && uuid::Uuid::parse_str(document["api_instance_id"].as_str().context("missing API identity")?).is_ok()
        && environment.split(|b| *b == 0).any(|s| s == expected.as_bytes()),
        "diagnostic API is not fenced");
    let compute = owner.children.iter().find(|child| child.role == "compute")
        .context("missing compute scheduler")?;
    ensure!(compute.status == "exited_failure", "compute scheduler did not fail");
    Ok((config, compute.pid))
}

pub(super) fn active_snapshot(raw: &FmsResourceLease, current: &FmsResourceLease) -> Result<FmsResourceLease> {
    raw.validate()?;
    current.validate()?;
    let mut active = current.clone();
    active.state = LeaseState::Active;
    active.released_at = None;
    let mut expected = raw.clone();
    expected.heartbeat_at = active.heartbeat_at;
    expected.heartbeat_sequence = active.heartbeat_sequence;
    ensure!(raw.state == LeaseState::Active && expected == active
        && raw.heartbeat_sequence <= active.heartbeat_sequence && raw.heartbeat_at <= active.heartbeat_at,
        "observed lease was replaced or its heartbeat regressed");
    Ok(active)
}

/// Validate the complete prefix before promoting anything. The only permitted
/// tail is our own Failed event, including a crash before catalog projection.
fn check_history(
    store: &SessionStore,
    claim: &TaskClaim,
    receipt: &FmsWorkerProcessExitReceipt,
    read: Option<&fullmag_session::ReadTransaction>,
    archived: bool,
    released: bool,
) -> Result<bool> {
    let (recovered, inbox) = match read {
        Some(transaction) => fullmag_runtime_control::recover_coordinator_with_inbox_readonly(
            store, claim, transaction)?,
        None => (
            fullmag_runtime_control::recover_coordinator(store, claim)?,
            fullmag_runtime_control::recover_worker_inbox(store, claim)?,
        ),
    };
    let inbox = inbox.checkpoint();
    let commands = &recovered.commands;
    let events = &recovered.events;
    ensure!(inbox.pending.is_none() && inbox.applied == *commands
        && commands.len() >= 2 && events.len() >= commands.len()
        && matches!(commands[0].command, WorkerCommand::Prepare { .. })
        && matches!(commands[1].command, WorkerCommand::Start)
        && matches!(events[0].event, WorkerEvent::Prepared)
        && matches!(events[1].event, WorkerEvent::Started),
        "expected the drained Prepare and Start for the exact task");
    let heartbeats = claim.lease.heartbeat_sequence;
    ensure!(heartbeats == (commands.len() - 2) as u64,
        "durable heartbeat count differs from the current lease");
    for index in 2..commands.len() {
        let expected = (index - 1) as u64;
        ensure!(matches!(commands[index].command, WorkerCommand::Heartbeat {
            lease_heartbeat_sequence } if lease_heartbeat_sequence == expected)
            && matches!(events[index].event, WorkerEvent::HeartbeatAck {
                lease_heartbeat_sequence } if lease_heartbeat_sequence == expected),
            "unconfirmed heartbeat or unexpected worker command");
    }
    let catalog = store.read_run_catalog(&receipt.run_id)?.context("missing accepted run")?;
    let task = catalog.tasks.iter().find(|t| t.task_id == receipt.task_id)
        .context("missing accepted task")?;
    receipt.validate_for_task(task)?;
    let checkpoint = recovered.coordinator.checkpoint();
    let phase = recovered.coordinator.phase();
    ensure!(checkpoint.task.input_fingerprint == task.input_fingerprint,
        "catalog and coordinator input differ");
    let watermark = task.coordinator_watermark.context("missing accepted watermark")?;
    ensure!(watermark.command_sequence == commands.len() as u64,
        "a coordinator command is not accounted for");
    let failed = events.len() == commands.len() + 1
        && matches!(&events.last().context("missing terminal worker event")?.event,
            WorkerEvent::Failed { retryable: true, reason }
            if Some(reason.as_str()) == receipt.failure_reason.as_deref())
        && phase == CoordinatorPhase::Terminal && checkpoint.task.lifecycle == TaskLifecycle::Failed;
    let running = events.len() == commands.len() && phase == CoordinatorPhase::Running
        && checkpoint.task.lifecycle == TaskLifecycle::Running;
    let projected = task.lifecycle == FmsTaskLifecycle::Failed
        && watermark.event_sequence == events.len() as u64;
    let original = task.lifecycle == FmsTaskLifecycle::Running
        && watermark.event_sequence == commands.len() as u64;
    ensure!((original && running && !released)
        || (failed && archived && (projected || (original && !released))),
        "catalog, terminal proof, or lease does not match the observed worker");
    let attempt = checked_path(store.root(), &format!("runs/{}/worker-attempts/{}/{}/epoch-{}",
        receipt.run_id, receipt.task_id, receipt.attempt_id, receipt.ownership_epoch))?;
    ensure!(accepted_worker_execution_may_have_started(store, claim)?,
        "missing worker execution Started receipt");
    accepted_worker_execution_receipt::validate_reported_native_failure_started(
        store, &attempt, claim, &commands[1])?;
    match fs::symlink_metadata(attempt.join("worker_execution_completed.v1.json")) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
        Ok(_) => bail!("completed execution conflicts with worker failure"),
    }
    ensure!(!store.read_artifact_catalog(&receipt.run_id)?.is_some_and(|catalog|
        catalog.entries.iter().any(|entry| entry.task_id == receipt.task_id
            && entry.attempt_id == receipt.attempt_id && entry.ownership_epoch == receipt.ownership_epoch)),
        "accepted artifacts conflict with observed worker failure");
    ensure!(!store.list_retry_decisions(&receipt.run_id)?.iter().any(|decision|
        decision.task_id == receipt.task_id && decision.attempt_id == receipt.attempt_id
            && decision.ownership_epoch == receipt.ownership_epoch),
        "observed exit already has a retry decision");
    Ok(failed && !projected)
}

fn check_receipt(
    raw: &accepted_worker_exit_observation::RawObservation,
    expected: &FmsWorkerProcessExitReceipt,
    saved: &FmsWorkerProcessExitReceipt,
) -> Result<()> {
    raw.validate_receipt(saved)?;
    let mut exact = expected.clone();
    exact.observed_at = saved.observed_at;
    ensure!(&exact == saved, "existing canonical receipt is not the pinned worker exit");
    Ok(())
}

fn settle_locked(
    args: &Args,
    store: &SessionStore,
    binding: &FmsHostLaunchBinding,
    row: &HostResourceReservation,
    supervisor_pid: u32,
    read: Option<&fullmag_session::ReadTransaction>,
) -> Result<FmsWorkerProcessExitReceipt> {
    let current = store.read_resource_lease(&args.run, &args.resource, &args.lease)?
        .context("missing observed task lease")?;
    let released = current.state == LeaseState::Released;
    ensure!(current.run_id == args.run && current.task_id == args.task
        && current.resource_id == args.resource && current.lease_token == args.lease
        && current.attempt_id == args.attempt && current.ownership_epoch == args.epoch
        && current.host_launch_binding.as_ref() == Some(binding)
        && current.budget.cpu_millis == row.budget.cpu_millis
        && current.budget.storage_bytes == row.budget.storage_bytes
        && current.budget.memory_bytes == row.budget.memory_bytes
        && row.budget.gpu_memory_bytes == 0
        && match current.kind {
            fullmag_session::FmsResourceKind::Cpu => current.budget.gpu_memory_bytes == 0
                && row.exclusive_gpu_uuids.is_empty() && row.gpu_vram_bytes_by_uuid.is_empty(),
            fullmag_session::FmsResourceKind::Gpu => row.exclusive_gpu_uuids.len() == 1
                && row.gpu_vram_bytes_by_uuid.len() == 1
                && row.exclusive_gpu_uuids.iter().all(|id|
                    row.gpu_vram_bytes_by_uuid.get(id) == Some(&current.budget.gpu_memory_bytes)),
            _ => false,
        }
        && (!matches!(row.state, HostState::Released) || released),
        "observed claim differs from the current bound lease");
    let existing = worker_process_exit_receipt_for_current_task(store, &args.run, &args.task)?;
    let slot = raw_slot_path(store, &args.resource)?;
    let pending = slot.try_exists()?;
    let path = if pending {
        let target = archive_existing_parent(&store.root().join("worker-exit-observations"))?;
        require_same_archive_mount(&archive_existing_parent(&slot)?, &target)?;
        require_same_archive_mount(&archive_existing_parent(
            slot.parent().context("missing supervisor root")?)?, &target)?;
        ensure!(!released, "an unarchived wait cannot release a lease");
        slot.clone()
    } else {
        let receipt = existing.as_ref().context("neither a pinned slot nor a canonical exit exists")?;
        checked_path(store.root(), &format!("worker-exit-observations/{}", receipt.receipt_id))?
    };
    for entry in fs::read_dir(slot.parent().context("missing slot parent")?)? {
        ensure!(entry?.path() == slot && pending, "another supervisor slot exists");
    }
    let wait = accepted_worker_exit_observation::pin_wait(&path,
        args.slot_hashes.each_ref().map(String::as_str))?;
    let raw = &wait.raw;
    let outcome = raw.outcome();
    ensure!(wait.owner.max_concurrency == Some(args.concurrency)
        && wait.owner.process_id == supervisor_pid && raw.lease.heartbeat_sequence == 0
        && wait.owner.process_id > 0 && wait.owner.process_id != outcome.process_id
        && !wait.owner.process_start_token.is_empty()
        && process_start_token(wait.owner.process_id)?.is_none()
        && process_start_token(outcome.process_id)?.is_none(),
        "observed worker or supervisor is still present or has an invalid identity");
    let active = active_snapshot(&raw.lease, &current)?;
    let expected = worker_process_exit_receipt(&raw.claim, &active, &outcome)?;
    let claim = claim_from_worker_process_exit(&expected, &active)?;
    ensure!(raw.claim.is_same_or_renewed_by(&claim), "worker claim changed after wait");
    let archive = checked_path(store.root(), &format!("worker-exit-observations/{}", expected.receipt_id))?;
    ensure!(pending != archive.try_exists()?, "ambiguous or missing archived evidence");
    if let Some(saved) = &existing {
        check_receipt(raw, &expected, saved)?;
    }
    let repair_projection = check_history(store, &claim, &expected, read, !pending, released)?;
    if args.verify_only {
        return Ok(existing.unwrap_or(expected));
    }
    if pending {
        promote_owned_wait_observation(store, &args.run, &args.task, &args.resource)?;
    }
    let saved = worker_process_exit_receipt_for_current_task(store, &args.run, &args.task)?
        .context("owned observation was not promoted")?;
    check_receipt(raw, &expected, &saved)?;
    ensure!(!slot.try_exists()? && archive.try_exists()?, "canonical archive is incomplete");
    accepted_worker_exit_observation::confirm_archived(store, &saved)?;
    if repair_projection {
        fullmag_runtime_control::reconcile_coordinator_catalog(store, &claim)?;
    }
    if !released {
        let result = reconcile_worker_exit(store, &claim, &active, &saved, None, 0)?;
        ensure!(!result.retry_scheduled && result.worker_summary["status"] == "failed",
            "unexpected outcome while settling observed exit");
    }
    let final_lease = store.read_resource_lease(&args.run, &args.resource, &args.lease)?
        .context("settled task lost its lease")?;
    ensure!(final_lease.state == LeaseState::Released
        && active_snapshot(&raw.lease, &final_lease)? == active,
        "exact local lease has not been released");
    check_history(store, &claim, &saved, None, true, true)?;
    Ok(saved)
}

fn execute(args: &Args) -> Result<FmsWorkerProcessExitReceipt> {
    let store = SessionStore::open_existing(&args.store)?;
    ensure!(store.root() == args.store, "store root is not the original canonical mount");
    let control = control_root(args)?;
    let _startup = RuntimeServiceStartupGuard::try_acquire_existing(store.root())?
        .context("runtime startup gate is occupied")?;
    let _launch = RuntimeServiceLaunchGuard::try_acquire_existing(store.root())?
        .context("runtime launch is occupied")?;
    let _owner = RuntimeServiceOwnerLockGuard::try_acquire_existing(store.root())?
        .context("runtime still has an owner")?;
    let (config, supervisor_pid) = validate_runtime(args, &control)?;
    let typed_digest = fullmag_session::canonical_json_sha256(&serde_json::to_value(&config)?);
    let host = HostRuntimeAdmission::for_scheduler(&args.config, &typed_digest, store.root(),
        &args.pool, "compute", args.concurrency)?;
    let ledger = host.ledger();
    let binding = ledger.worker_launch_binding()?;
    let generation = host.expected_runtime_generation_sha256()
        .context("observed settlement requires a configured runtime generation")?;
    let placement = host.solver_placement(&args.resource)?;
    let identity = HostReservationIdentity {
        store_id: HostResourceLedger::store_id(store.root())?,
        run_id: args.run.clone(),
        task_id: args.task.clone(),
        resource_id: args.resource.clone(),
        owner: HostReservationOwner::Solver {
            attempt_id: args.attempt.clone(),
            ownership_epoch: args.epoch,
        },
        lease_token: args.lease.clone(),
    };
    let inspect = |row: &HostResourceReservation| -> Result<FmsWorkerProcessExitReceipt> {
        ensure!(row.identity == identity && row.host_id == binding.policy.host_id
            && row.policy_revision == binding.policy.revision
            && row.host_owner_epoch == binding.policy.owner_epoch
            && row.topology_sha256 == binding.policy.topology_sha256
            && row.request_sha256 == args.request_sha
            && row.cpu_ids == placement.cpu_ids
            && row.exclusive_gpu_uuids == placement.gpu_uuid.iter().cloned().collect::<BTreeSet<_>>()
            && matches!(row.state, HostState::Committed | HostState::Released)
            && matches!(&row.worker_launch_gate, Some(HostWorkerLaunchGate::Consumed { token })
                if token == &args.launch_token)
            && row.runtime_generation_sha256.as_deref() == Some(generation)
            && binding.runtime_generation_sha256.as_deref() == Some(generation),
            "host reservation, placement, generation or consumed gate differs");
        validate_runtime(args, &control)?;
        if args.verify_only {
            let read = store.read_transaction()?;
            read.validate_writer_admission()?;
            settle_locked(args, &store, &binding, row, supervisor_pid, Some(&read))
        } else {
            let _writer = store.write_transaction()?;
            settle_locked(args, &store, &binding, row, supervisor_pid, None)
        }
    };
    if args.verify_only {
        // EX would publish a writer owner even for a preview. Compare immutable
        // host snapshots on both sides of the shared store transaction instead.
        let snapshot = ledger.read_admission_snapshot()?;
        ensure!(snapshot.reservations.iter().all(|row|
            row.identity == identity || row.state == HostState::Released),
            "other reservations are still occupied");
        let row = snapshot.reservations.iter().find(|row| row.identity == identity)
            .context("missing exact host reservation")?;
        let verified = inspect(row)?;
        ensure!(snapshot.stable_sha256()? == ledger.read_admission_snapshot()?.stable_sha256()?,
            "host ledger changed during settlement verification");
        validate_runtime(args, &control)?;
        return Ok(verified);
    }
    // The local commit is fence-protected HOST -> STORE. Drop both transactions
    // before the ledger reacquires them in the same order to verify its proof.
    let saved = ledger.with_worker_release_recovery_fence(&identity, inspect)?;
    validate_runtime(args, &control)?;
    let released = ledger.release_worker_after_exit(&store, &args.run, &saved.receipt_id)?;
    ensure!(released.identity == identity && released.state == HostState::Released
        && released.release_proof_sha256.is_some() && released.request_sha256 == args.request_sha,
        "worker release proof is incomplete");
    Ok(saved)
}

pub(crate) fn run(fields: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let fields = fields.map(|value| value.into_string()
        .map_err(|_| anyhow::anyhow!("settlement options must be UTF-8")))
        .collect::<Result<Vec<_>>>()?;
    let args = parse(fields)?;
    let receipt = execute(&args)?;
    println!("{}", serde_json::json!({
        "status": if args.verify_only { "verified" } else { "settled" },
        "run_id": receipt.run_id,
        "task_id": receipt.task_id,
        "attempt_id": receipt.attempt_id,
        "receipt_id": receipt.receipt_id,
        "exit_code": receipt.exit_code,
        "retry_scheduled": false,
    }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments() -> Vec<String> {
        let mut fields = "--store-root /store --run-id run-1 --task-id task-1 --resource-id cpu-1 \
            --host-service-config /runtime-service/docker-all.json --pool-id compute \
            --max-concurrency 1 --consumed-launch-token 12345678-1234-1234-1234-123456789abc --attempt-id attempt-1 --ownership-epoch 1 --lease-token lease-1"
            .split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        for flag in ["--reservation-request-sha256", "--host-config-sha256", "--owner-sha256", "--process-receipt-sha256",
            "--slot-owner-sha256", "--worker-identity-sha256", "--observation-sha256", "--cleanup-sha256"] {
            fields.extend([flag.to_owned(), "c".repeat(64)]);
        }
        fields
    }

    #[test]
    fn settlement_has_no_unpinned_or_launch_capable_cli_mode() {
        let fields = arguments();
        assert!(!parse(fields.clone()).unwrap().verify_only);
        for i in (0..fields.len()).step_by(2) {
            let mut missing = fields.clone();
            missing.drain(i..i + 2);
            assert!(parse(missing).is_err(), "missing {}", fields[i]);
        }
        for extra in ["--max-automatic-retries 0", "--worker-executable /bin/false",
            "--run-id run-1", "--verify-only --verify-only", "--unknown"] {
            assert!(parse(fields.iter().cloned().chain(extra.split_whitespace().map(str::to_owned))).is_err());
        }
        let mut verify = fields;
        verify.push("--verify-only".into());
        assert!(parse(verify).unwrap().verify_only);
    }
}
