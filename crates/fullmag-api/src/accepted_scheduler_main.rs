use crate::{
    accepted_study_supervisor, run_intent_persistence, scheduler_idle_backoff,
    scheduler_owner_control, worker_startup_gate,
};

use anyhow::{bail, Context, Result};
use fullmag_application::{ResourceBudget, ResourceKind, ResourceLease, RunId, RunSpecification};
use fullmag_session::{
    FmsResourceBudget, FmsResourceKind, FmsSchedulerPoolCheckpoint, FmsSchedulerResourceOffer,
    FmsSchedulerResourcePool, FmsSchedulerRunSource, SessionStore,
    FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA,
};
use serde::Deserialize;
use std::path::{Component, Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const ACTIVE_WORKER_EXIT_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_ACTIVE_ADMISSION_POLL_INTERVAL: Duration = Duration::from_millis(100);
const SATURATED_ADMISSION_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SchedulerResourceOffer {
    resource_id: String,
    kind: ResourceKind,
    budget: ResourceBudget,
}

fn scheduler_startup_event(phase: &str, started_at: Instant) {
    eprintln!(
        "{}",
        serde_json::json!({
            "schema_version": "scheduler_startup_phase.v1",
            "event": "startup_phase",
            "component": "accepted_compute_scheduler",
            "phase": phase,
            "elapsed_ms": Instant::now()
                .saturating_duration_since(started_at)
                .as_millis(),
        })
    );
}

fn active_admission_interval(idle_poll_interval: Duration, saturated: bool) -> Duration {
    if saturated {
        SATURATED_ADMISSION_POLL_INTERVAL
    } else {
        idle_poll_interval.min(MAX_ACTIVE_ADMISSION_POLL_INTERVAL)
    }
}

fn admission_pass_due(
    now: Instant,
    next_pass: Instant,
    has_active_workers: bool,
    worker_finished: bool,
    drain_pending: bool,
) -> bool {
    !has_active_workers || worker_finished || drain_pending || now >= next_pass
}

struct SchedulerArgs {
    store_root: PathBuf,
    run_ids: Vec<String>,
    discover_runs: bool,
    resident: bool,
    owner_control: bool,
    startup_gate: bool,
    host_service_config: Option<PathBuf>,
    host_config_sha256: Option<String>,
    pool_id: Option<String>,
    discover_resources: bool,
    resources: Vec<SchedulerResourceOffer>,
    worker_executable: Option<PathBuf>,
    max_concurrency: usize,
    max_queued_runs: usize,
    max_tasks: Option<usize>,
    max_idle_polls: usize,
    idle_poll_interval: Duration,
    /// Cap of the adaptive idle interval; equals `idle_poll_interval` when
    /// the scheduler is not resident.
    idle_poll_maximum: Duration,
    worker_timeout: Duration,
    heartbeat_interval: Duration,
    max_automatic_retries: usize,
}

struct CompletedWorker {
    resource_id: String,
    run_id: RunId,
    scheduled: fullmag_runtime_control::ScheduledAcceptedTask,
    result: accepted_study_supervisor::SupervisedWorkerResult,
    available_run_ids: Vec<RunId>,
}

struct PendingWorker {
    resource: SchedulerResourceOffer,
    run_id: RunId,
    scheduled: fullmag_runtime_control::ScheduledAcceptedTask,
}

struct ActiveWorker {
    resource: SchedulerResourceOffer,
    run_id: RunId,
    task_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    handle: JoinHandle<Result<CompletedWorker>>,
}

#[derive(Clone, Copy)]
enum PendingTaskOutcomeOrigin {
    ScheduledWorker,
    ExitedWorkerRecovery,
}

/// A worker or recovery supervisor already returned an error; retain its exact
/// claim identity while later scheduler passes perform read-only settlement checks.
struct PendingTaskOutcome {
    run_id: RunId,
    task_id: String,
    resource_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    original_error: anyhow::Error,
    origin: PendingTaskOutcomeOrigin,
    busy_deferred_reported: bool,
}

impl PendingTaskOutcome {
    fn blocks_run(&self, run_id: &RunId) -> bool {
        self.run_id == *run_id
    }

    fn fail_stop_error(self) -> anyhow::Error {
        match self.origin {
            PendingTaskOutcomeOrigin::ScheduledWorker => self
                .original_error
                .context("supervise scheduled accepted worker"),
            PendingTaskOutcomeOrigin::ExitedWorkerRecovery => self.original_error.context(
                format!(
                    "recover exited worker of task `{}` in run `{}`",
                    self.task_id,
                    self.run_id.as_str()
                ),
            ),
        }
    }
}

#[derive(Clone, Debug)]
struct PrioritizedRun {
    run_id: RunId,
    priority: i32,
}

struct RunQueueSnapshot {
    ordered: Vec<PrioritizedRun>,
    all_ordered: Vec<PrioritizedRun>,
    queued_run_count: usize,
    backpressured_run_count: usize,
}

impl RunQueueSnapshot {
    fn next_equal_priority_run(&self, selected_index: usize) -> Option<RunId> {
        let selected = self.ordered.get(selected_index)?;
        let selected_index = self
            .all_ordered
            .iter()
            .position(|candidate| candidate.run_id == selected.run_id)?;
        self.all_ordered
            .iter()
            .skip(selected_index + 1)
            .chain(self.all_ordered.iter().take(selected_index + 1))
            .find(|candidate| candidate.priority == selected.priority)
            .map(|candidate| candidate.run_id.clone())
    }
}

#[derive(Default)]
struct ActiveWorkers(std::collections::BTreeMap<String, ActiveWorker>);

impl std::ops::Deref for ActiveWorkers {
    type Target = std::collections::BTreeMap<String, ActiveWorker>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for ActiveWorkers {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Drop for ActiveWorkers {
    fn drop(&mut self) {
        for handle in std::mem::take(&mut self.0).into_values() {
            let _ = handle.handle.join();
        }
    }
}

#[derive(Debug)]
enum SchedulerOperation<T> {
    Completed(T),
    Deferred,
}

impl TryFrom<FmsSchedulerResourceOffer> for SchedulerResourceOffer {
    type Error = anyhow::Error;

    fn try_from(value: FmsSchedulerResourceOffer) -> Result<Self> {
        let kind = match value.kind {
            FmsResourceKind::Cpu => ResourceKind::Cpu,
            FmsResourceKind::Gpu => ResourceKind::Gpu,
            FmsResourceKind::Storage | FmsResourceKind::Meshing => {
                bail!("scheduler solver resource pool supports only CPU and GPU offers")
            }
        };
        Ok(Self {
            resource_id: value.resource_id,
            kind,
            budget: ResourceBudget {
                cpu_millis: value.budget.cpu_millis,
                memory_bytes: value.budget.memory_bytes,
                gpu_memory_bytes: value.budget.gpu_memory_bytes,
                storage_bytes: value.budget.storage_bytes,
            },
        })
    }
}

impl From<&SchedulerResourceOffer> for FmsSchedulerResourceOffer {
    fn from(value: &SchedulerResourceOffer) -> Self {
        Self {
            resource_id: value.resource_id.clone(),
            kind: match value.kind {
                ResourceKind::Cpu => FmsResourceKind::Cpu,
                ResourceKind::Gpu => FmsResourceKind::Gpu,
                ResourceKind::Storage => FmsResourceKind::Storage,
                ResourceKind::Meshing => FmsResourceKind::Meshing,
            },
            budget: FmsResourceBudget {
                cpu_millis: value.budget.cpu_millis,
                memory_bytes: value.budget.memory_bytes,
                gpu_memory_bytes: value.budget.gpu_memory_bytes,
                storage_bytes: value.budget.storage_bytes,
            },
        }
    }
}

pub(super) fn main() {
    if let Err(error) = run() {
        eprintln!("accepted task scheduler failed: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = parse_args()?;
    worker_startup_gate::verify_runtime_owner_build()?;
    let host_admission = load_host_admission(&args)?;
    if args.startup_gate {
        scheduler_owner_control::announce("boot", "compute", None, None)?;
        worker_startup_gate::wait_for_release(std::io::stdin().lock())
            .context("wait for runtime service admission release")?;
    }
    let shutdown_requested = Arc::new(AtomicBool::new(false));
    if !args.resident {
        return run_scheduler(args, shutdown_requested, host_admission);
    }
    let owner_control = args.owner_control;
    let owner_observed = Arc::new(AtomicBool::new(false));
    let mut owner_receiver = if owner_control {
        Some(
            scheduler_owner_control::monitor(
                std::io::stdin(),
                Arc::clone(&shutdown_requested),
                Arc::clone(&owner_observed),
            )
            .context("start scheduler owner-control monitor")?,
        )
    } else {
        None
    };
    let listen_signals = !owner_control || !cfg!(windows);
    let scheduler_shutdown = Arc::clone(&shutdown_requested);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .context("build resident scheduler signal runtime")?;
    let result = runtime.block_on(async move {
        let mut scheduler = tokio::task::spawn_blocking(move || {
            run_scheduler(args, scheduler_shutdown, host_admission)
        });
        tokio::select! {
            result = &mut scheduler => {
                // The monitor closes admission before sending its result. Preserve
                // protocol errors even if the scheduler drains before notification.
                if owner_observed.load(Ordering::Acquire) {
                    scheduler_owner_control::wait(&mut owner_receiver).await?;
                }
                result.context("join resident scheduler loop")?
            }
            signal = wait_for_shutdown_signal(), if listen_signals => {
                shutdown_requested.store(true, Ordering::Release);
                let drained = scheduler.await.context("join draining resident scheduler loop")?;
                if owner_observed.load(Ordering::Acquire) {
                    scheduler_owner_control::wait(&mut owner_receiver).await?;
                }
                signal?;
                drained
            }
            owner = scheduler_owner_control::wait(&mut owner_receiver) => {
                shutdown_requested.store(true, Ordering::Release);
                let drained = scheduler.await.context("join owner-draining resident scheduler loop")?;
                owner?;
                drained
            }
        }
    });
    if owner_control && result.is_ok() {
        scheduler_owner_control::announce("drained", "compute", None, None)?;
    }
    result
}

async fn wait_for_shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .context("install resident scheduler SIGTERM handler")?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                result.context("listen for resident scheduler SIGINT")?;
            }
            received = terminate.recv() => {
                if received.is_none() {
                    bail!("resident scheduler SIGTERM stream closed");
                }
            }
        }
    }
    #[cfg(windows)]
    {
        let mut ctrl_break = tokio::signal::windows::ctrl_break()
            .context("install resident scheduler CTRL_BREAK handler")?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                result.context("listen for resident scheduler CTRL_C")?;
            }
            received = ctrl_break.recv() => {
                if received.is_none() {
                    bail!("resident scheduler CTRL_BREAK stream closed");
                }
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        tokio::signal::ctrl_c()
            .await
            .context("listen for resident scheduler shutdown")?;
    }
    Ok(())
}

fn load_host_admission(
    args: &SchedulerArgs,
) -> Result<Option<fullmag_runtime_control::host_runtime::HostRuntimeAdmission>> {
    match (
        args.host_service_config.as_deref(),
        args.host_config_sha256.as_deref(),
    ) {
        (Some(configuration_path), Some(configuration_sha256)) => {
            let pool_id = args
                .pool_id
                .as_deref()
                .context("host-bound scheduler requires its pinned compute pool id")?;
            Ok(Some(
                fullmag_runtime_control::host_runtime::HostRuntimeAdmission::for_scheduler(
                    configuration_path,
                    configuration_sha256,
                    &args.store_root,
                    pool_id,
                    "compute",
                    args.max_concurrency,
                )?,
            ))
        }
        (None, None) => Ok(None),
        _ => bail!("host service configuration and digest must be supplied together"),
    }
}

fn run_scheduler(
    args: SchedulerArgs,
    shutdown_requested: Arc<AtomicBool>,
    host_admission: Option<fullmag_runtime_control::host_runtime::HostRuntimeAdmission>,
) -> Result<()> {
    let startup_started = Instant::now();
    scheduler_startup_event("beforeopen", startup_started);
    let store =
        retry_store_writer_busy(|| fullmag_session::SessionStore::open_existing(&args.store_root))
            .with_context(|| format!("open session store `{}`", args.store_root.display()))?;
    scheduler_startup_event("afteropen", startup_started);
    let mut run_ids = Vec::with_capacity(args.run_ids.len());
    let mut unique_run_ids = std::collections::BTreeSet::new();
    for value in args.run_ids {
        let run_id = RunId::parse(value).map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if !unique_run_ids.insert(run_id.clone()) {
            bail!("duplicate scheduler run id `{}`", run_id.as_str());
        }
        run_ids.push(run_id);
    }
    let run_source = if args.discover_runs {
        FmsSchedulerRunSource::Store
    } else {
        FmsSchedulerRunSource::Explicit
    };
    let checkpoint = args
        .pool_id
        .as_deref()
        .map(|pool_id| store.read_scheduler_pool_checkpoint(pool_id))
        .transpose()?
        .flatten();
    if let Some(checkpoint) = &checkpoint {
        if checkpoint.run_source != run_source
            || (matches!(run_source, FmsSchedulerRunSource::Explicit)
                && checkpoint.run_ids
                    != run_ids
                        .iter()
                        .map(|run_id| run_id.as_str().to_owned())
                        .collect::<Vec<_>>())
        {
            bail!("scheduler pool checkpoint does not match the configured run source");
        }
    }
    scheduler_startup_event("checkpoint", startup_started);
    let worker_executable = match args.worker_executable {
        Some(path) => path,
        None => sibling_worker_executable()?,
    };
    let mut executed = Vec::new();
    let mut current_resources = args.resources.clone();
    let mut observed_resource_ids = args
        .resources
        .iter()
        .map(|resource| resource.resource_id.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut resource_pool = None::<FmsSchedulerResourcePool>;
    let mut next_run_id = checkpoint
        .as_ref()
        .and_then(|checkpoint| checkpoint.next_run_id.as_deref())
        .map(RunId::parse)
        .transpose()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let mut checkpoint_sequence = checkpoint
        .map(|checkpoint| checkpoint.sequence)
        .unwrap_or(0);
    let mut observed_run_ids = run_ids
        .iter()
        .map(|run_id| run_id.as_str().to_owned())
        .collect::<Vec<_>>();
    let mut idle_poll_count = 0;
    let mut consecutive_idle_polls = 0;
    let mut peak_queued_run_count = 0usize;
    let mut peak_backpressured_run_count = 0usize;
    let mut active_workers = ActiveWorkers::default();
    let mut pending_task_outcomes = Vec::<PendingTaskOutcome>::new();
    let mut first_loop_reported = false;
    let mut reconciliation_deferred_detail = None::<String>;
    let mut reconciliation_stages_reported = false;
    let mut next_admission_pass_at = Instant::now();
    let mut drain_reconciliation_pending = false;
    let mut drain_observed = false;
    let mut idle_backoff = scheduler_idle_backoff::IdleBackoff::new(
        args.idle_poll_interval,
        args.idle_poll_maximum,
    );
    while args
        .max_tasks
        .map_or(true, |max_tasks| executed.len() < max_tasks)
        || !active_workers.is_empty()
        || !pending_task_outcomes.is_empty()
    {
        if !first_loop_reported {
            scheduler_startup_event("firstloop", startup_started);
            first_loop_reported = true;
        }
        let draining = shutdown_requested.load(Ordering::Acquire);
        if draining && !drain_observed {
            drain_reconciliation_pending = true;
            drain_observed = true;
        }
        let finished_resource_id = active_workers.iter().find_map(|(resource_id, worker)| {
            worker.handle.is_finished().then(|| resource_id.clone())
        });
        if draining && active_workers.is_empty() && pending_task_outcomes.is_empty() {
            break;
        }
        let mut reconciliation_deferred = false;
        if !admission_pass_due(
            Instant::now(),
            next_admission_pass_at,
            !active_workers.is_empty(),
            finished_resource_id.is_some(),
            drain_reconciliation_pending,
        ) {
            std::thread::sleep(ACTIVE_WORKER_EXIT_POLL_INTERVAL);
            continue;
        }
        resolve_pending_task_outcomes(&store, &mut pending_task_outcomes)?;
        if let Some(host_admission) = host_admission.as_ref() {
            let log_reconciliation_stages = !reconciliation_stages_reported;
            let reconciliation = (|| -> Result<()> {
                if log_reconciliation_stages {
                    scheduler_startup_event("reconcile_tentative_start", startup_started);
                }
                retry_store_writer_busy(|| {
                    host_admission.reconcile_tentative_store_admissions(&store)
                })
                .context("compute scheduler: reconcile tentative store admissions")?;
                if log_reconciliation_stages {
                    scheduler_startup_event("reconcile_tentative_complete", startup_started);
                    scheduler_startup_event("reconcile_released_start", startup_started);
                }
                retry_store_writer_busy(|| {
                    host_admission.reconcile_released_store_reservations(&store)
                })
                .context("compute scheduler: reconcile released host reservations")?;
                if log_reconciliation_stages {
                    scheduler_startup_event("reconcile_released_complete", startup_started);
                    scheduler_startup_event("reconcile_cancellation_start", startup_started);
                }
                retry_store_writer_busy(|| host_admission.reconcile_task_cancellations(&store))
                    .context("compute scheduler: reconcile task cancellations")?;
                if log_reconciliation_stages {
                    scheduler_startup_event("reconcile_cancellation_complete", startup_started);
                }
                Ok(())
            })();
            reconciliation_stages_reported = true;
            match reconciliation {
                Ok(()) => {
                    reconciliation_deferred_detail = None;
                }
                Err(error) if is_store_writer_busy(&error) => {
                    tracing::warn!(
                        error = ?error,
                        "compute scheduler deferred host reconciliation while the session store writer is busy"
                    );
                    let detail = format!("{error:#}");
                    if reconciliation_deferred_detail.as_deref() != Some(detail.as_str()) {
                        scheduler_startup_event("reconciliation_deferred", startup_started);
                        // These binaries also run without a tracing subscriber.
                        // Preserve the actual busy root and phase in stderr.
                        eprintln!("{}", serde_json::json!({
                            "schema_version": "scheduler_reconciliation_deferred.v1",
                            "component": "accepted_compute_scheduler",
                            "detail": &detail,
                        }));
                        reconciliation_deferred_detail = Some(detail);
                    }
                    reconciliation_deferred = true;
                }
                Err(error) => return Err(error),
            }
        } else {
            match retry_store_writer_busy(|| reconcile_store_only_unclaimed_cancellations(&store)) {
                Ok(_) => {
                    reconciliation_deferred_detail = None;
                }
                Err(error) if is_store_writer_busy(&error) => {
                    reconciliation_deferred = true;
                }
                Err(error) => return Err(error),
            }
        }
        let mut scheduling_deferred = false;
        let mut scheduled_any = false;
        // Host reconciliation is the admission fence. Do not discover runs,
        // resume leases, or create new admissions until the complete fence
        // succeeds in a later iteration.
        if !reconciliation_deferred {
            'scheduling_pass: {
                if args.discover_resources {
                    let pool_id = args
                        .pool_id
                        .as_deref()
                        .context("dynamic resource discovery requires a scheduler pool id")?;
                    let discovered = match defer_scheduler_writer_busy(
                        || store.read_scheduler_resource_pool(pool_id),
                        || "compute scheduler: read resource pool".to_owned(),
                    )? {
                        SchedulerOperation::Completed(discovered) => discovered,
                        SchedulerOperation::Deferred => {
                            scheduling_deferred = true;
                            break 'scheduling_pass;
                        }
                    };
                    if let Some(discovered) = discovered {
                        if let Some(host_admission) = host_admission.as_ref() {
                            host_admission.validate_compute_pool(&discovered)?;
                        }
                        if let Some(previous) = &resource_pool {
                            if discovered.generation < previous.generation {
                                bail!("scheduler resource pool generation regressed");
                            }
                            if discovered.generation == previous.generation
                                && discovered != *previous
                            {
                                bail!("scheduler resource pool changed without a new generation");
                            }
                        }
                        if resource_pool.as_ref() != Some(&discovered) {
                            let resources = discovered
                                .resources
                                .clone()
                                .into_iter()
                                .map(SchedulerResourceOffer::try_from)
                                .collect::<Result<Vec<_>>>()?;
                            for resource in &resources {
                                if let Some(active) = active_workers.get(&resource.resource_id) {
                                    if active.resource != *resource {
                                        bail!(
                                            "active scheduler resource `{}` changed kind or budget",
                                            resource.resource_id
                                        );
                                    }
                                }
                                observed_resource_ids.insert(resource.resource_id.clone());
                            }
                            if args.owner_control && resource_pool.is_none() {
                                scheduler_owner_control::announce(
                                    "ready",
                                    "compute",
                                    Some(pool_id),
                                    Some(discovered.generation),
                                )?;
                            }
                            current_resources = resources;
                            resource_pool = Some(discovered);
                        }
                    } else if resource_pool.is_some() {
                        bail!("scheduler resource pool disappeared after publication");
                    }
                }

                let checkpoint_run_ids = if args.discover_runs {
                    let backlog_limit = run_intent_persistence::configured_submit_backlog_limit()?;
                    match defer_scheduler_writer_busy(
                        || {
                            run_intent_persistence::expand_pending_batch_children(
                                &store,
                                32,
                                backlog_limit,
                            )
                        },
                        || "compute scheduler: expand pending batch children".to_owned(),
                    )? {
                        SchedulerOperation::Completed(_) => {}
                        SchedulerOperation::Deferred => {
                            scheduling_deferred = true;
                            break 'scheduling_pass;
                        }
                    }
                    let intents = match defer_scheduler_writer_busy(
                        || store.list_run_intent_ids(),
                        || "compute scheduler: list run intent ids".to_owned(),
                    )? {
                        SchedulerOperation::Completed(intents) => intents,
                        SchedulerOperation::Deferred => {
                            scheduling_deferred = true;
                            break 'scheduling_pass;
                        }
                    };
                    let mut discovered = intents
                        .into_iter()
                        .map(|run_id| {
                            RunId::parse(run_id).map_err(|error| anyhow::anyhow!(error.to_string()))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    discovered.sort();
                    for run_id in &discovered {
                        if !observed_run_ids
                            .iter()
                            .any(|value| value == run_id.as_str())
                        {
                            observed_run_ids.push(run_id.as_str().to_owned());
                        }
                    }
                    discovered
                } else {
                    run_ids.clone()
                };
                // Readiness validation may hold the store writer while it
                // checks an exact completion checkpoint. A competing native
                // writer defers this whole admission pass; it must not be
                // converted into a false "not ready" result.
                let queue = match defer_scheduler_queue_operation(|| {
                    build_run_queue_snapshot(
                        &store,
                        &checkpoint_run_ids,
                        next_run_id.as_ref(),
                        args.max_queued_runs,
                    )
                })? {
                    SchedulerOperation::Completed(queue) => queue,
                    SchedulerOperation::Deferred => {
                        scheduling_deferred = true;
                        break 'scheduling_pass;
                    }
                };
                match defer_scheduler_writer_busy(
                    || {
                        recover_exited_worker_tasks(
                            &store,
                            &checkpoint_run_ids,
                            &active_workers,
                            &mut pending_task_outcomes,
                            &worker_executable,
                            WorkerSupervisionLimits {
                                max_concurrency: args.max_concurrency,
                                worker_timeout: args.worker_timeout,
                                heartbeat_interval: args.heartbeat_interval,
                                max_automatic_retries: args.max_automatic_retries,
                            },
                            host_admission.as_ref(),
                        )
                    },
                    || "compute scheduler: recover exited workers".to_owned(),
                )? {
                    SchedulerOperation::Completed(true) => {
                        scheduled_any = true;
                    }
                    SchedulerOperation::Completed(false) => {}
                    SchedulerOperation::Deferred => {
                        scheduling_deferred = true;
                        break 'scheduling_pass;
                    }
                }
                peak_queued_run_count = peak_queued_run_count.max(queue.queued_run_count);
                peak_backpressured_run_count =
                    peak_backpressured_run_count.max(queue.backpressured_run_count);
                let mut pending_workers = Vec::<PendingWorker>::new();
                let ordered_resources = if let Some(host) = host_admission.as_ref() {
                    prioritize_multi_gpu_offers(&current_resources, host)
                } else {
                    current_resources.clone()
                };
                for resource in &ordered_resources {
                    if draining || shutdown_requested.load(Ordering::Acquire) {
                        break;
                    }
                    if active_workers.len() + pending_workers.len() >= args.max_concurrency
                        || args.max_tasks.is_some_and(|max_tasks| {
                            executed.len() + active_workers.len() + pending_workers.len()
                                >= max_tasks
                        })
                    {
                        break;
                    }
                    if active_workers.contains_key(&resource.resource_id)
                        || pending_task_outcomes
                            .iter()
                            .any(|pending| pending.resource_id == resource.resource_id)
                        || pending_workers
                            .iter()
                            .any(|pending| pending.resource.resource_id == resource.resource_id)
                    {
                        continue;
                    }
                    if let Some(host) = host_admission.as_ref() {
                        let mut resumed = None;
                        for run_id in &checkpoint_run_ids {
                            if pending_task_outcomes
                                .iter()
                                .any(|pending| pending.blocks_run(run_id))
                            {
                                continue;
                            }
                            match defer_scheduler_writer_busy(
                                || {
                                    fullmag_runtime_control::resume_next_admitted_accepted_task_with_host(
                                        &store,
                                        run_id,
                                        &resource.resource_id,
                                        host,
                                    )
                                },
                                || {
                                    format!(
                                        "compute scheduler: resume admitted task on resource `{}`",
                                        resource.resource_id
                                    )
                                },
                            )? {
                                SchedulerOperation::Completed(Some(scheduled)) => {
                                    resumed = Some((run_id.clone(), scheduled));
                                    break;
                                }
                                SchedulerOperation::Completed(None) => {}
                                SchedulerOperation::Deferred => {
                                    scheduling_deferred = true;
                                    break;
                                }
                            }
                        }
                        if scheduling_deferred {
                            break;
                        }
                        if let Some((run_id, scheduled)) = resumed {
                            scheduled_any = true;
                            consecutive_idle_polls = 0;
                            pending_workers.push(PendingWorker {
                                resource: resource.clone(),
                                run_id,
                                scheduled,
                            });
                            continue;
                        }
                    }
                    let mut selected = None;
                    for (run_index, candidate) in queue.ordered.iter().enumerate() {
                        if pending_task_outcomes
                            .iter()
                            .any(|pending| pending.blocks_run(&candidate.run_id))
                        {
                            continue;
                        }
                        let offer = ResourceLease::new(
                            resource.resource_id.clone(),
                            resource.kind.clone(),
                            resource.budget.clone(),
                        )
                        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                        let scheduled = if let Some(host_admission) = host_admission.as_ref() {
                            defer_scheduler_writer_busy(
                                || {
                                    fullmag_runtime_control::schedule_next_ready_accepted_task_with_host(
                                        &store,
                                        &candidate.run_id,
                                        offer.clone(),
                                        host_admission,
                                    )
                                },
                                || {
                                    format!(
                                        "compute scheduler: admit run `{}` on resource `{}`",
                                        candidate.run_id.as_str(),
                                        resource.resource_id
                                    )
                                },
                            )?
                        } else {
                            defer_scheduler_writer_busy(
                                || {
                                    fullmag_runtime_control::schedule_next_ready_accepted_task(
                                        &store,
                                        &candidate.run_id,
                                        offer.clone(),
                                    )
                                },
                                || {
                                    format!(
                                        "compute scheduler: admit run `{}` on resource `{}`",
                                        candidate.run_id.as_str(), resource.resource_id
                                    )
                                },
                            )?
                        };
                        match scheduled {
                            SchedulerOperation::Completed(Some(scheduled)) => {
                                selected = Some((run_index, scheduled));
                                break;
                            }
                            SchedulerOperation::Completed(None) => {}
                            SchedulerOperation::Deferred => {
                                scheduling_deferred = true;
                                break;
                            }
                        }
                    }
                    if scheduling_deferred {
                        break;
                    }
                    let Some((run_index, scheduled)) = selected else {
                        continue;
                    };
                    scheduled_any = true;
                    consecutive_idle_polls = 0;
                    let run_id = queue.ordered[run_index].run_id.clone();
                    next_run_id = queue.next_equal_priority_run(run_index);
                    pending_workers.push(PendingWorker {
                        resource: resource.clone(),
                        run_id,
                        scheduled,
                    });
                }
                for pending in pending_workers {
                    let resource_id = pending.resource.resource_id.clone();
                    let worker_run_id = pending.run_id.clone();
                    let worker_task_id = pending.scheduled.claim.task_id.as_str().to_owned();
                    let worker_attempt_id = pending.scheduled.claim.attempt_id.as_str().to_owned();
                    let worker_ownership_epoch = pending.scheduled.claim.ownership_epoch.value();
                    let handle = spawn_supervised_worker(
                        args.store_root.clone(),
                        resource_id.clone(),
                        pending.run_id,
                        pending.scheduled,
                        checkpoint_run_ids.clone(),
                        worker_executable.clone(),
                        args.max_concurrency,
                        args.worker_timeout,
                        args.heartbeat_interval,
                        args.max_automatic_retries,
                        host_admission.clone(),
                    );
                    active_workers.insert(
                        resource_id,
                        ActiveWorker {
                            resource: pending.resource,
                            run_id: worker_run_id,
                            task_id: worker_task_id,
                            attempt_id: worker_attempt_id,
                            ownership_epoch: worker_ownership_epoch,
                            handle,
                        },
                    );
                }
            }
        }
        if draining {
            drain_reconciliation_pending = false;
        }
        if !active_workers.is_empty() {
            // A full pool cannot admit any more workers. Keep bounded periodic
            // reconciliation, with immediate passes for worker exits and drain.
            let saturated = active_workers.len() >= args.max_concurrency
                && pending_task_outcomes.is_empty()
                && !reconciliation_deferred
                && !scheduling_deferred;
            next_admission_pass_at =
                Instant::now() + active_admission_interval(args.idle_poll_interval, saturated);
        }
        if active_workers.is_empty() {
            if reconciliation_deferred || scheduling_deferred {
                idle_backoff.reset();
                if shutdown_requested.load(Ordering::Acquire)
                    && pending_task_outcomes.is_empty()
                {
                    break;
                }
                std::thread::sleep(args.idle_poll_interval);
                continue;
            }
            if scheduled_any {
                idle_backoff.reset();
                continue;
            }
            if !pending_task_outcomes.is_empty() {
                idle_backoff.reset();
                std::thread::sleep(args.idle_poll_interval);
                continue;
            }
            if shutdown_requested.load(Ordering::Acquire) {
                break;
            }
            if !args.resident && consecutive_idle_polls >= args.max_idle_polls {
                break;
            }
            idle_poll_count += 1;
            consecutive_idle_polls += 1;
            idle_backoff.sleep_idle(&shutdown_requested);
            continue;
        }
        idle_backoff.reset();
        let Some(resource_id) = finished_resource_id else {
            std::thread::sleep(ACTIVE_WORKER_EXIT_POLL_INTERVAL);
            continue;
        };
        let worker = active_workers
            .remove(&resource_id)
            .context("finished scheduler worker handle disappeared")?;
        next_admission_pass_at = Instant::now();
        let worker_run_id = worker.run_id.clone();
        let worker_task_id = worker.task_id.clone();
        let completed = match worker.handle.join() {
            Ok(Ok(completed)) => completed,
            Ok(Err(error))
                if error
                    .downcast_ref::<accepted_study_supervisor::WorkerLaunchDeferred>()
                    .is_some() =>
            {
                // This typed outcome is produced only before launch permission
                // and spawn. Keep the admitted claim and its original Start;
                // the next pass checks shutdown/cancellation and resumes it.
                // Never classify arbitrary post-spawn errors as safe to retry.
                tracing::warn!(
                    resource_id = %resource_id,
                    error = ?error,
                    "compute scheduler deferred worker launch; runtime remains available"
                );
                eprintln!(
                    "{}",
                    serde_json::json!({
                        "schema_version": "scheduler_worker_launch_deferred.v1",
                        "component": "accepted_compute_scheduler",
                        "run_id": worker_run_id.as_str(),
                        "task_id": &worker_task_id,
                        "resource_id": &resource_id,
                        "detail": format!("{error:#}"),
                    })
                );
                if active_workers.is_empty() {
                    std::thread::sleep(args.idle_poll_interval);
                } else {
                    next_admission_pass_at =
                        Instant::now() + active_admission_interval(args.idle_poll_interval, false);
                    std::thread::sleep(ACTIVE_WORKER_EXIT_POLL_INTERVAL);
                }
                continue;
            }
            Ok(Err(error)) => {
                // A failed simulation is a task outcome once it is durably
                // settled; only an unsettled task keeps the fail-stop.
                match check_task_outcome_settled(&store, &worker_run_id, &worker_task_id)? {
                    TaskOutcomeCheck::Settled(true) => {
                        report_settled_worker_error(&worker_run_id, &worker_task_id, &error);
                    }
                    TaskOutcomeCheck::Settled(false) => {
                        return Err(error).context("supervise scheduled accepted worker");
                    }
                    TaskOutcomeCheck::WriterBusy(busy_error) => {
                        let mut pending = PendingTaskOutcome {
                            run_id: worker_run_id,
                            task_id: worker_task_id,
                            resource_id: worker.resource.resource_id,
                            attempt_id: worker.attempt_id,
                            ownership_epoch: worker.ownership_epoch,
                            original_error: error,
                            origin: PendingTaskOutcomeOrigin::ScheduledWorker,
                            busy_deferred_reported: false,
                        };
                        report_pending_task_outcome_deferred(&mut pending, &busy_error);
                        pending_task_outcomes.push(pending);
                    }
                }
                continue;
            }
            Err(_) => {
                bail!("scheduled accepted worker supervision thread panicked");
            }
        };
        if let Some(pool_id) = args.pool_id.as_deref() {
            let checkpoint = FmsSchedulerPoolCheckpoint {
                schema_version: FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA.into(),
                pool_id: pool_id.to_owned(),
                sequence: checkpoint_sequence
                    .checked_add(1)
                    .context("scheduler pool checkpoint sequence overflow")?,
                run_source,
                run_ids: completed
                    .available_run_ids
                    .iter()
                    .map(|run_id| run_id.as_str().to_owned())
                    .collect(),
                next_run_id: next_run_id
                    .as_ref()
                    .map(|run_id| run_id.as_str().to_owned()),
            };
            // The worker has already completed. Retain that outcome while a
            // competing writer finishes; never replay admission or execution
            // just because publishing this scheduler cursor was deferred.
            let mut checkpoint_deferred = false;
            loop {
                match retry_store_writer_busy(|| {
                    store.commit_scheduler_pool_checkpoint(checkpoint_sequence, &checkpoint)
                }) {
                    Ok(_) => break,
                    Err(error) if is_store_writer_busy(&error) => {
                        if !checkpoint_deferred {
                            eprintln!("{}", serde_json::json!({
                                "schema_version": "scheduler_checkpoint_deferred.v1",
                                "component": "accepted_compute_scheduler",
                                "run_id": completed.run_id.as_str(),
                                "task_id": completed.scheduled.claim.task_id.as_str(),
                                "detail": format!("{error:#}"),
                            }));
                            checkpoint_deferred = true;
                        }
                        std::thread::sleep(args.idle_poll_interval);
                    }
                    Err(error) => return Err(error).context("commit scheduler pool checkpoint"),
                }
            }
            checkpoint_sequence = checkpoint.sequence;
        }
        executed.push(serde_json::json!({
            "resource_id": completed.resource_id,
            "run_id": completed.run_id.as_str(),
            "task_id": completed.scheduled.claim.task_id.as_str(),
            "step_id": completed.scheduled.step_id,
            "attempt_id": completed.scheduled.claim.attempt_id.as_str(),
            "ownership_epoch": completed.scheduled.claim.ownership_epoch.value(),
            "admission": match completed.scheduled.admission {
                fullmag_session::TaskAdmissionCommitDisposition::Admitted => "admitted",
                fullmag_session::TaskAdmissionCommitDisposition::Replayed => "replayed",
                fullmag_session::TaskAdmissionCommitDisposition::Superseded => "superseded",
            },
            "prepare_message_id": completed.scheduled.prepare.message_id,
            "start_message_id": completed.scheduled.start.message_id,
            "worker_timed_out": completed.result.worker_timed_out,
            "worker_cancelled": completed.result.worker_cancelled,
            "retry_scheduled": completed.result.retry_scheduled,
            "worker": completed.result.worker_summary,
        }));
    }
    let shutdown_requested = shutdown_requested.load(Ordering::Acquire);
    println!(
        "{}",
        serde_json::to_string(&serde_json::json!({
            "status": if shutdown_requested {
                "drained"
            } else if executed.is_empty() {
                "idle"
            } else {
                "completed"
            },
            "run_id": if observed_run_ids.len() == 1 { observed_run_ids.first() } else { None },
            "run_ids": observed_run_ids,
            "run_source": if args.discover_runs { "store" } else { "explicit" },
            "resident": args.resident,
            "shutdown_requested": shutdown_requested,
            "max_tasks": args.max_tasks,
            "max_queued_runs": args.max_queued_runs,
            "peak_queued_run_count": peak_queued_run_count,
            "peak_backpressured_run_count": peak_backpressured_run_count,
            "pool_id": args.pool_id,
            "pool_checkpoint_sequence": checkpoint_sequence,
            "resource_source": if args.discover_resources { "store" } else { "explicit" },
            "resource_pool_generation": resource_pool.as_ref().map(|pool| pool.generation).unwrap_or(0),
            "resource_count": observed_resource_ids.len(),
            "resource_ids": observed_resource_ids,
            "scheduled_count": executed.len(),
            "idle_poll_count": idle_poll_count,
            "executed": executed,
        }))?
    );
    Ok(())
}

fn build_run_queue_snapshot(
    store: &SessionStore,
    run_ids: &[RunId],
    next_run_id: Option<&RunId>,
    max_queued_runs: usize,
) -> Result<RunQueueSnapshot> {
    store.retry_windows_folder_observation("build accepted scheduler run queue snapshot", || {
        build_run_queue_snapshot_once(store, run_ids, next_run_id, max_queued_runs)
    })
}

fn build_run_queue_snapshot_once(
    store: &SessionStore,
    run_ids: &[RunId],
    next_run_id: Option<&RunId>,
    max_queued_runs: usize,
) -> Result<RunQueueSnapshot> {
    let mut queued = Vec::new();
    for run_id in run_ids {
        let Some(catalog) = store.read_run_catalog(run_id.as_str())? else {
            continue;
        };
        // This fresh observation only excludes runs with no possible queue
        // candidate. Readiness and admission still reread their exact state.
        if !catalog.tasks.iter().any(|task| {
            matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Accepted
                    | fullmag_session::FmsTaskLifecycle::Queued
            )
        }) {
            continue;
        }
        let intent = store.read_run_intent(run_id.as_str())?.with_context(|| {
            format!(
                "scheduler run `{}` has no immutable intent",
                run_id.as_str()
            )
        })?;
        let specification: RunSpecification = serde_json::from_value(intent.specification)
            .with_context(|| {
                format!("scheduler run `{}` has an invalid RunSpec", run_id.as_str())
            })?;
        specification
            .validate()
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        if specification.run_id != *run_id {
            bail!("scheduler run id differs from the immutable RunSpec");
        }
        // Held models remain available to preparation/readiness callers, but
        // the compute queue need not reload their full study before Compute.
        if !store.accepted_run_start_permitted(run_id.as_str())? {
            continue;
        }
        if fullmag_runtime_control::accepted_run_has_scheduler_ready_task(store, run_id)? {
            queued.push(PrioritizedRun {
                run_id: run_id.clone(),
                priority: specification.scheduling_priority,
            });
        }
    }

    queued.sort_by(|left, right| {
        right
            .priority
            .cmp(&left.priority)
            .then_with(|| left.run_id.cmp(&right.run_id))
    });
    let mut ordered = Vec::with_capacity(queued.len());
    let mut group_start = 0usize;
    while group_start < queued.len() {
        let priority = queued[group_start].priority;
        let group_end = queued[group_start..]
            .iter()
            .position(|candidate| candidate.priority != priority)
            .map(|offset| group_start + offset)
            .unwrap_or(queued.len());
        let group = &queued[group_start..group_end];
        let rotation = next_run_id
            .and_then(|next| group.iter().position(|candidate| candidate.run_id == *next))
            .unwrap_or(0);
        ordered.extend(group[rotation..].iter().cloned());
        ordered.extend(group[..rotation].iter().cloned());
        group_start = group_end;
    }
    let queued_run_count = ordered.len();
    let all_ordered = ordered.clone();
    ordered.truncate(max_queued_runs);
    Ok(RunQueueSnapshot {
        ordered,
        all_ordered,
        queued_run_count,
        backpressured_run_count: queued_run_count.saturating_sub(max_queued_runs),
    })
}

#[allow(clippy::too_many_arguments)]
fn spawn_supervised_worker(
    store_root: PathBuf,
    resource_id: String,
    run_id: RunId,
    scheduled: fullmag_runtime_control::ScheduledAcceptedTask,
    available_run_ids: Vec<RunId>,
    worker_executable: PathBuf,
    max_concurrency: usize,
    worker_timeout: Duration,
    heartbeat_interval: Duration,
    max_automatic_retries: usize,
    host_admission: Option<fullmag_runtime_control::host_runtime::HostRuntimeAdmission>,
) -> JoinHandle<Result<CompletedWorker>> {
    std::thread::spawn(move || {
        let store =
            retry_store_writer_busy(|| fullmag_session::SessionStore::open_existing(&store_root))
                .with_context(|| format!("open session store `{}`", store_root.display()))?;
        let result = accepted_study_supervisor::run_supervised_accepted_worker_with_host(
            &store,
            run_id.as_str(),
            scheduled.claim.task_id.as_str(),
            &worker_executable,
            max_concurrency,
            worker_timeout,
            heartbeat_interval,
            max_automatic_retries,
            host_admission.as_ref(),
        )?;
        Ok(CompletedWorker {
            resource_id,
            run_id,
            scheduled,
            result,
            available_run_ids,
        })
    })
}

fn retry_store_writer_busy<T>(mut operation: impl FnMut() -> Result<T>) -> Result<T> {
    fullmag_runtime_control::retry_store_writer_busy(&mut operation)
}

fn defer_scheduler_writer_busy<T>(
    operation: impl FnOnce() -> Result<T>,
    context: impl FnOnce() -> String,
) -> Result<SchedulerOperation<T>> {
    // The runtime-control operation owns retries for each idempotent durable
    // sub-operation. Do not replay the whole scheduling pass here: admission
    // may already have published a Preparing claim before a later Prepare or
    // Start publication reports its final typed collision. Defer that pass so
    // the next iteration enters the durable recovery path first.
    classify_scheduler_operation(operation().with_context(context))
}

fn defer_scheduler_queue_operation<T>(
    operation: impl FnOnce() -> Result<T>,
) -> Result<SchedulerOperation<T>> {
    defer_scheduler_writer_busy(operation, || {
        "compute scheduler: build accepted run queue".to_owned()
    })
}

fn classify_scheduler_operation<T>(result: Result<T>) -> Result<SchedulerOperation<T>> {
    match result {
        Ok(value) => Ok(SchedulerOperation::Completed(value)),
        Err(error) if is_store_writer_busy(&error) => {
            tracing::warn!(
                error = ?error,
                "compute scheduler deferred an operation while the session store writer is busy"
            );
            Ok(SchedulerOperation::Deferred)
        }
        Err(error) if is_stale_admission_candidate(&error) => {
            tracing::warn!(
                error = ?error,
                "compute scheduler deferred a stale admission candidate"
            );
            Ok(SchedulerOperation::Deferred)
        }
        Err(error)
            if error.chain().any(|cause| {
                cause.is::<fullmag_session::host_resource_ledger::TransientGpuInventoryUnavailable>()
            }) =>
        {
            // A failed telemetry sample is not a failed scheduler. Admission
            // has not proven a current GPU allocation; keep the accepted task
            // pending and let the next pass reconcile durable state and read
            // a fresh inventory. Never admit from last-known GPU telemetry.
            eprintln!("{}", serde_json::json!({
                "schema_version": "scheduler_admission_deferred.v1",
                "component": "accepted_compute_scheduler",
                "reason": "gpu_inventory_temporarily_unavailable",
                "detail": format!("{error:#}"),
            }));
            Ok(SchedulerOperation::Deferred)
        }
        Err(error) => Err(error),
    }
}

/// Busy writer or a transient store I/O failure: either way the pass changed
/// nothing it cannot resume, so it is deferred to the next iteration.
fn is_store_writer_busy(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<fullmag_session::StoreWriterBusy>()
            // The sampler refreshes the compute-node sample; admission waits.
            || cause.is::<fullmag_session::host_resource_ledger::ComputeNodeSampleNotCurrent>()
    }) || fullmag_runtime_control::is_transient_store_io(error)
}

fn is_stale_admission_candidate(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.is::<fullmag_runtime_control::StaleTaskAdmissionCandidate>())
}

fn is_typed_store_writer_busy(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.is::<fullmag_session::StoreWriterBusy>())
}

enum TaskOutcomeCheck {
    Settled(bool),
    WriterBusy(anyhow::Error),
}

fn check_task_outcome_settled(
    store: &SessionStore,
    run_id: &RunId,
    task_id: &str,
) -> Result<TaskOutcomeCheck> {
    match task_outcome_settled(store, run_id, task_id) {
        Ok(settled) => Ok(TaskOutcomeCheck::Settled(settled)),
        Err(error) if is_typed_store_writer_busy(&error) => {
            Ok(TaskOutcomeCheck::WriterBusy(error))
        }
        Err(error) => Err(error),
    }
}

fn resolve_pending_task_outcomes(
    store: &SessionStore,
    pending_task_outcomes: &mut Vec<PendingTaskOutcome>,
) -> Result<()> {
    let mut unresolved = Vec::with_capacity(pending_task_outcomes.len());
    for mut pending in pending_task_outcomes.drain(..) {
        match check_task_outcome_settled(store, &pending.run_id, &pending.task_id)? {
            TaskOutcomeCheck::Settled(true) => {
                report_settled_worker_error(
                    &pending.run_id,
                    &pending.task_id,
                    &pending.original_error,
                );
            }
            TaskOutcomeCheck::Settled(false) => {
                return Err(pending.fail_stop_error());
            }
            TaskOutcomeCheck::WriterBusy(error) => {
                report_pending_task_outcome_deferred(&mut pending, &error);
                unresolved.push(pending);
            }
        }
    }
    *pending_task_outcomes = unresolved;
    Ok(())
}

/// Whether a task reached a durable outcome and holds no resource lease: a
/// terminal lifecycle, or queued again by a durable retry decision. Each read
/// is one-shot so a final writer-busy result can be retained for a later pass.
fn task_outcome_settled(store: &SessionStore, run_id: &RunId, task_id: &str) -> Result<bool> {
    let Some(catalog) = store.read_run_catalog(run_id.as_str())? else {
        return Ok(false);
    };
    let Some(task) = catalog.tasks.iter().find(|task| task.task_id == task_id) else {
        return Ok(false);
    };
    if !matches!(
        task.lifecycle,
        fullmag_session::FmsTaskLifecycle::Succeeded
            | fullmag_session::FmsTaskLifecycle::Failed
            | fullmag_session::FmsTaskLifecycle::Cancelled
            | fullmag_session::FmsTaskLifecycle::Queued
    ) {
        return Ok(false);
    }
    let lease = store.read_active_resource_lease_for_task(run_id.as_str(), task_id)?;
    Ok(lease.is_none())
}

fn report_settled_worker_error(run_id: &RunId, task_id: &str, error: &anyhow::Error) {
    tracing::warn!(
        run_id = run_id.as_str(),
        task_id,
        error = ?error,
        "accepted worker supervision reported an error after durable task settlement; scheduling continues"
    );
    eprintln!(
        "{}",
        serde_json::json!({
            "schema_version": "scheduler_task_outcome.v1",
            "event": "worker_error_after_task_settlement",
            "component": "accepted_compute_scheduler",
            "run_id": run_id.as_str(),
            "task_id": task_id,
            "reason": format!("{error:#}"),
        })
    );
}

fn report_pending_task_outcome_deferred(
    pending: &mut PendingTaskOutcome,
    error: &anyhow::Error,
) {
    if pending.busy_deferred_reported {
        return;
    }
    tracing::warn!(
        run_id = %pending.run_id.as_str(),
        task_id = %pending.task_id,
        resource_id = %pending.resource_id,
        attempt_id = %pending.attempt_id,
        ownership_epoch = pending.ownership_epoch,
        error = ?error,
        "compute scheduler deferred read-only task outcome settlement while the session store writer is busy"
    );
    eprintln!(
        "{}",
        serde_json::json!({
            "schema_version": "scheduler_task_outcome_deferred.v1",
            "component": "accepted_compute_scheduler",
            "run_id": pending.run_id.as_str(),
            "task_id": &pending.task_id,
            "resource_id": &pending.resource_id,
            "attempt_id": &pending.attempt_id,
            "ownership_epoch": pending.ownership_epoch,
            "detail": format!("{error:#}"),
        })
    );
    pending.busy_deferred_reported = true;
}

#[derive(Clone, Copy)]
struct WorkerSupervisionLimits {
    max_concurrency: usize,
    worker_timeout: Duration,
    heartbeat_interval: Duration,
    max_automatic_retries: usize,
}

/// Settle tasks whose worker process exited while it owned a resource.
///
/// Host recovery resumes only pre-launch Preparing claims; a Running or
/// Stopping task whose worker died (it has a durable process-exit receipt)
/// otherwise kept its resource lease forever. Its supervisor recovery path
/// records the failure, a retry decision or the cancellation and releases the
/// lease. Resources with an active worker in this process are skipped.
fn recover_exited_worker_tasks(
    store: &SessionStore,
    run_ids: &[RunId],
    active_workers: &ActiveWorkers,
    pending_task_outcomes: &mut Vec<PendingTaskOutcome>,
    worker_executable: &Path,
    limits: WorkerSupervisionLimits,
    host: Option<&fullmag_runtime_control::host_runtime::HostRuntimeAdmission>,
) -> Result<bool> {
    let mut recovered = false;
    for run_id in run_ids {
        if pending_task_outcomes
            .iter()
            .any(|pending| pending.blocks_run(run_id))
        {
            continue;
        }
        let Some(catalog) = store.read_run_catalog(run_id.as_str())? else {
            continue;
        };
        for task in &catalog.tasks {
            if pending_task_outcomes
                .iter()
                .any(|pending| pending.blocks_run(run_id))
            {
                break;
            }
            if !matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Running
                    | fullmag_session::FmsTaskLifecycle::Stopping
            ) {
                continue;
            }
            let Some(resource_id) = task.resource_id.as_deref() else {
                continue;
            };
            if active_workers.contains_key(resource_id)
                || pending_task_outcomes
                    .iter()
                    .any(|pending| pending.resource_id == resource_id)
            {
                continue;
            }
            let process_exit_receipt = match
                accepted_study_supervisor::worker_process_exit_receipt_for_current_task(
                    store, run_id.as_str(), &task.task_id,
                )?
            {
                Some(receipt) => receipt,
                None => match accepted_study_supervisor::recover_lost_supervisor_worker_exit(
                    store, run_id.as_str(), &task.task_id, resource_id,
                )? {
                    Some(receipt) => receipt,
                    None => continue,
                },
            };
            recovered = true;
            match accepted_study_supervisor::run_supervised_accepted_worker_with_host(
                store,
                run_id.as_str(),
                &task.task_id,
                worker_executable,
                limits.max_concurrency,
                limits.worker_timeout,
                limits.heartbeat_interval,
                limits.max_automatic_retries,
                host,
            ) {
                Ok(result) => eprintln!(
                    "{}",
                    serde_json::json!({
                        "schema_version": "scheduler_task_outcome.v1",
                        "event": "exited_worker_recovered",
                        "component": "accepted_compute_scheduler",
                        "run_id": run_id.as_str(),
                        "task_id": task.task_id,
                        "retry_scheduled": result.retry_scheduled,
                        "worker_cancelled": result.worker_cancelled,
                        "worker": result.worker_summary,
                    })
                ),
                Err(error) => {
                    match check_task_outcome_settled(store, run_id, &task.task_id)? {
                        TaskOutcomeCheck::Settled(true) => {
                            report_settled_worker_error(run_id, &task.task_id, &error);
                        }
                        TaskOutcomeCheck::Settled(false) => {
                            return Err(error).with_context(|| {
                                format!(
                                    "recover exited worker of task `{}` in run `{}`",
                                    task.task_id,
                                    run_id.as_str()
                                )
                            });
                        }
                        TaskOutcomeCheck::WriterBusy(busy_error) => {
                            let mut pending = PendingTaskOutcome {
                                run_id: run_id.clone(),
                                task_id: task.task_id.clone(),
                                resource_id: process_exit_receipt.resource_id.clone(),
                                attempt_id: process_exit_receipt.attempt_id.clone(),
                                ownership_epoch: process_exit_receipt.ownership_epoch,
                                original_error: error,
                                origin: PendingTaskOutcomeOrigin::ExitedWorkerRecovery,
                                busy_deferred_reported: false,
                            };
                            report_pending_task_outcome_deferred(&mut pending, &busy_error);
                            pending_task_outcomes.push(pending);
                        }
                    }
                }
            }
        }
    }
    Ok(recovered)
}

/// Reconcile durable unclaimed task cancellation intents in store-only (`v1`)
/// mode where no `HostResourceLedger` is attached. Mirrors the exact unclaimed
/// lifecycle invariants enforced by `HostResourceLedger::project_unclaimed_task_cancellation`.
fn reconcile_store_only_unclaimed_cancellations(store: &SessionStore) -> Result<usize> {
    let mut applied = 0usize;
    for run_id in store.list_run_intent_ids()? {
        let intents = store.list_task_cancellation_intents(&run_id)?;
        if intents.is_empty() {
            continue;
        }
        if store.read_run_intent(&run_id)?.is_none() {
            continue;
        }
        for intent in intents {
            let _tx = store.write_transaction()?;
            let Some(mut catalog) = store.read_run_catalog(&intent.run_id)? else {
                continue;
            };
            let Some(index) = catalog
                .tasks
                .iter()
                .position(|task| task.task_id == intent.task.task_id)
            else {
                continue;
            };
            let task = &catalog.tasks[index];
            if !matches!(
                task.lifecycle,
                fullmag_session::FmsTaskLifecycle::Accepted
                    | fullmag_session::FmsTaskLifecycle::Queued
            ) {
                continue;
            }
            if task.input_fingerprint != intent.task.input_fingerprint
                || task.attempt_id.is_some()
                || task.resource_id.is_some()
                || task.ownership_epoch != intent.task.ownership_epoch
                || task.coordinator_genesis.is_some()
                || task.coordinator_watermark.is_some()
            {
                continue;
            }
            let has_active_prep = store
                .list_active_preparation_resource_leases()?
                .iter()
                .any(|lease| lease.run_id == intent.run_id && lease.task_id == intent.task.task_id);
            if has_active_prep {
                continue;
            }
            catalog.tasks[index].lifecycle = fullmag_session::FmsTaskLifecycle::Cancelled;
            catalog.revision = catalog
                .revision
                .checked_add(1)
                .context("cancellation catalog revision exhausted")?;
            catalog.updated_at = chrono::Utc::now();
            store.commit_run_catalog(&catalog)?;
            applied += 1;
        }
    }
    Ok(applied)
}

/// On multi-GPU hosts, order GPU offers dynamically by live telemetry score
/// (most free VRAM / lowest utilization first, skipping incompatible or
/// reserved GPUs) while keeping CPU offers in their configured order (ADR 0090).
fn prioritize_multi_gpu_offers(
    resources: &[SchedulerResourceOffer],
    host: &fullmag_runtime_control::host_runtime::HostRuntimeAdmission,
) -> Vec<SchedulerResourceOffer> {
    let mut gpu_indices = Vec::new();
    let mut gpu_offers = Vec::new();
    for (idx, offer) in resources.iter().enumerate() {
        if offer.kind == ResourceKind::Gpu {
            gpu_indices.push(idx);
            gpu_offers.push(offer.clone());
        }
    }
    if gpu_offers.len() < 2 {
        return resources.to_vec();
    }
    let registry = fullmag_runner::gpu_reservations::GpuReservationRegistry::open_default();
    let snapshot = fullmag_runner::gpu_inventory::discover_host_gpus(
        &registry,
        &fullmag_runner::gpu_inventory::GpuInventoryOptions::default(),
    );
    let evaluations = fullmag_runner::gpu_selector::evaluate_gpu_candidates(
        &snapshot,
        &fullmag_runner::gpu_selector::GpuSelectionRequest::default(),
    );
    let score_by_uuid: std::collections::BTreeMap<String, (bool, f64)> = evaluations
        .into_iter()
        .map(|eval| (eval.uuid, (eval.eligible, eval.score)))
        .collect();

    let score_for = |offer: &SchedulerResourceOffer| -> (bool, f64) {
        let Some(placement) = host.solver_placement(&offer.resource_id).ok() else {
            return (false, f64::NEG_INFINITY);
        };
        let Some(uuid) = placement.gpu_uuid.as_deref() else {
            return (false, f64::NEG_INFINITY);
        };
        let normalized = fullmag_runner::gpu_reservations::normalize_gpu_uuid(uuid)
            .unwrap_or_else(|| uuid.to_string());
        score_by_uuid
            .get(&normalized)
            .copied()
            .unwrap_or((false, f64::NEG_INFINITY))
    };

    gpu_offers.sort_by(|a, b| {
        let (a_elig, a_score) = score_for(a);
        let (b_elig, b_score) = score_for(b);
        b_elig
            .cmp(&a_elig)
            .then_with(|| b_score.total_cmp(&a_score))
            .then_with(|| a.resource_id.cmp(&b.resource_id))
    });

    let mut ordered = resources.to_vec();
    for (slot, offer) in gpu_indices.into_iter().zip(gpu_offers) {
        ordered[slot] = offer;
    }
    ordered
}

fn sibling_worker_executable() -> Result<PathBuf> {
    let current = std::env::current_exe().context("resolve scheduler executable")?;
    let extension = current.extension().and_then(|value| value.to_str());
    let file_name = match extension {
        Some(value) => format!("fullmag-api-accepted-worker.{value}"),
        None => "fullmag-api-accepted-worker".into(),
    };
    Ok(current.with_file_name(file_name))
}

fn parse_args() -> Result<SchedulerArgs> {
    let mut values = std::collections::BTreeMap::new();
    let mut run_ids = Vec::new();
    let mut resource_offers = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(argument) = args.next() {
        let flag = argument
            .into_string()
            .map_err(|_| anyhow::anyhow!("scheduler option name must be valid UTF-8"))?;
        if !flag.starts_with("--")
            || (flag != "--run-id" && flag != "--resource-offer" && values.contains_key(&flag))
        {
            bail!("invalid or duplicate scheduler option `{flag}`");
        }
        let value = args
            .next()
            .with_context(|| format!("scheduler option `{flag}` requires a value"))?;
        match flag.as_str() {
            "--run-id" => {
                run_ids.push(value.into_string().map_err(|_| {
                    anyhow::anyhow!("scheduler option `--run-id` must be valid UTF-8")
                })?)
            }
            "--resource-offer" => resource_offers.push(value.into_string().map_err(|_| {
                anyhow::anyhow!("scheduler option `--resource-offer` must be valid UTF-8")
            })?),
            _ => {
                values.insert(flag, value);
            }
        }
    }
    let host_service_config = values.remove("--host-service-config").map(PathBuf::from);
    let host_config_sha256 = values
        .remove("--host-config-sha256")
        .map(|value| {
            value.into_string().map_err(|_| {
                anyhow::anyhow!("scheduler option `--host-config-sha256` must be valid UTF-8")
            })
        })
        .transpose()?;
    validate_host_service_binding_pair(
        host_service_config.as_deref(),
        host_config_sha256.as_deref(),
    )?;
    let discover_runs = values
        .remove("--discover-runs")
        .map(|value| parse_bool("--discover-runs", value))
        .transpose()?
        .unwrap_or(false);
    if discover_runs == !run_ids.is_empty() {
        bail!("scheduler requires either explicit --run-id values or --discover-runs true");
    }
    let resident = values
        .remove("--resident")
        .map(|value| parse_bool("--resident", value))
        .transpose()?
        .unwrap_or(false);
    let owner_control = scheduler_owner_control::parse(values.remove("--owner-control"), resident)?;
    let startup_gate = scheduler_owner_control::parse(values.remove("--startup-gate"), resident)?;
    if startup_gate && !owner_control {
        bail!("scheduler startup gate requires --owner-control stdin-v1");
    }
    let pool_id = values
        .remove("--pool-id")
        .map(|value| {
            value
                .into_string()
                .map_err(|_| anyhow::anyhow!("scheduler option `--pool-id` must be valid UTF-8"))
        })
        .transpose()?;
    if resident && pool_id.is_none() {
        bail!("resident scheduler requires --pool-id");
    }
    let discover_resources = values
        .remove("--discover-resources")
        .map(|value| parse_bool("--discover-resources", value))
        .transpose()?
        .unwrap_or(false);
    if discover_resources && !resident {
        bail!("dynamic resource discovery requires --resident true");
    }
    if discover_resources && pool_id.is_none() {
        bail!("dynamic resource discovery requires --pool-id");
    }
    if host_service_config.is_some() && !discover_resources {
        bail!("host-bound scheduler requires --discover-resources true");
    }
    let store_root = PathBuf::from(take_required_string(&mut values, "--store-root")?);
    let legacy_resource_flags = [
        "--resource-id",
        "--resource-kind",
        "--cpu-millis",
        "--memory-bytes",
        "--gpu-memory-bytes",
        "--storage-bytes",
    ];
    let resources = if discover_resources {
        if !resource_offers.is_empty() {
            bail!("scheduler option `--discover-resources` cannot be combined with `--resource-offer`");
        }
        if let Some(flag) = legacy_resource_flags
            .iter()
            .find(|flag| values.contains_key(**flag))
        {
            bail!("scheduler option `--discover-resources` cannot be combined with `{flag}`");
        }
        Vec::new()
    } else if resource_offers.is_empty() {
        let resource_id = take_required_string(&mut values, "--resource-id")?;
        let resource_kind = match take_required_string(&mut values, "--resource-kind")?.as_str() {
            "cpu" => ResourceKind::Cpu,
            "gpu" => ResourceKind::Gpu,
            other => bail!("unsupported scheduler resource kind `{other}`"),
        };
        vec![SchedulerResourceOffer {
            resource_id,
            kind: resource_kind,
            budget: ResourceBudget {
                cpu_millis: take_required_u64(&mut values, "--cpu-millis")?,
                memory_bytes: take_required_u64(&mut values, "--memory-bytes")?,
                gpu_memory_bytes: take_required_u64(&mut values, "--gpu-memory-bytes")?,
                storage_bytes: take_required_u64(&mut values, "--storage-bytes")?,
            },
        }]
    } else {
        if let Some(flag) = legacy_resource_flags
            .iter()
            .find(|flag| values.contains_key(**flag))
        {
            bail!("scheduler option `--resource-offer` cannot be combined with `{flag}`");
        }
        let mut unique_resource_ids = std::collections::BTreeSet::new();
        resource_offers
            .into_iter()
            .map(|value| {
                let offer = serde_json::from_str::<SchedulerResourceOffer>(&value)
                    .context("scheduler option `--resource-offer` must be valid resource JSON")?;
                ResourceLease::new(
                    offer.resource_id.clone(),
                    offer.kind.clone(),
                    offer.budget.clone(),
                )
                .map_err(|error| anyhow::anyhow!(error.to_string()))?;
                if !unique_resource_ids.insert(offer.resource_id.clone()) {
                    bail!("duplicate scheduler resource id `{}`", offer.resource_id);
                }
                Ok(offer)
            })
            .collect::<Result<Vec<_>>>()?
    };
    let worker_timeout_seconds = take_required_u64(&mut values, "--worker-timeout-seconds")?;
    let heartbeat_interval_milliseconds =
        take_required_u64(&mut values, "--heartbeat-interval-milliseconds")?;
    if worker_timeout_seconds == 0 || heartbeat_interval_milliseconds == 0 {
        bail!("scheduler timeout and heartbeat interval must be positive");
    }
    let max_concurrency = values
        .remove("--max-concurrency")
        .map(|value| parse_usize("--max-concurrency", value))
        .transpose()?
        .unwrap_or(1);
    let max_queued_runs = values
        .remove("--max-queued-runs")
        .map(|value| parse_usize("--max-queued-runs", value))
        .transpose()?
        .unwrap_or(256);
    let max_tasks_value = values
        .remove("--max-tasks")
        .map(|value| parse_usize("--max-tasks", value))
        .transpose()?
        .unwrap_or(1);
    let max_tasks = if max_tasks_value == 0 {
        if resident {
            None
        } else {
            bail!("unbounded scheduler tasks require --resident true");
        }
    } else {
        Some(max_tasks_value)
    };
    let max_idle_polls = values
        .remove("--max-idle-polls")
        .map(|value| parse_usize("--max-idle-polls", value))
        .transpose()?
        .unwrap_or(0);
    let idle_poll_milliseconds = values
        .remove("--idle-poll-milliseconds")
        .map(|value| parse_u64("--idle-poll-milliseconds", value))
        .transpose()?
        .unwrap_or(100);
    let idle_poll_max_milliseconds = values
        .remove("--idle-poll-max-milliseconds")
        .map(|value| parse_u64("--idle-poll-max-milliseconds", value))
        .transpose()?;
    let idle_poll_maximum = scheduler_idle_backoff::idle_poll_maximum(
        idle_poll_max_milliseconds,
        resident,
        Duration::from_millis(idle_poll_milliseconds),
    )?;
    let max_automatic_retries = values
        .remove("--max-automatic-retries")
        .map(|value| parse_usize("--max-automatic-retries", value))
        .transpose()?
        .unwrap_or(0);
    if max_concurrency == 0 {
        bail!("scheduler max concurrency must be positive");
    }
    if max_queued_runs == 0 {
        bail!("scheduler max queued runs must be positive");
    }
    if max_queued_runs < max_concurrency {
        bail!("scheduler max queued runs must be at least max concurrency");
    }
    if max_idle_polls > 0 && idle_poll_milliseconds == 0 {
        bail!("scheduler idle poll interval must be positive when idle polling is enabled");
    }
    if resident && max_idle_polls != 0 {
        bail!("resident scheduler requires --max-idle-polls 0");
    }
    if resident && idle_poll_milliseconds == 0 {
        bail!("resident scheduler idle poll interval must be positive");
    }
    let worker_executable = values.remove("--worker-executable").map(PathBuf::from);
    if let Some(flag) = values.keys().next() {
        bail!("unknown scheduler option `{flag}`");
    }
    Ok(SchedulerArgs {
        store_root,
        run_ids,
        discover_runs,
        resident,
        owner_control,
        startup_gate,
        host_service_config,
        host_config_sha256,
        pool_id,
        discover_resources,
        resources,
        worker_executable,
        max_concurrency,
        max_queued_runs,
        max_tasks,
        max_idle_polls,
        idle_poll_interval: Duration::from_millis(idle_poll_milliseconds),
        idle_poll_maximum,
        worker_timeout: Duration::from_secs(worker_timeout_seconds),
        heartbeat_interval: Duration::from_millis(heartbeat_interval_milliseconds),
        max_automatic_retries,
    })
}

fn validate_host_service_binding_pair(
    configuration_path: Option<&Path>,
    configuration_sha256: Option<&str>,
) -> Result<()> {
    match (configuration_path, configuration_sha256) {
        (None, None) => Ok(()),
        (Some(path), Some(digest)) => {
            if !path.is_absolute()
                || path
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
            {
                bail!("host service configuration path must be absolute without parent traversal");
            }
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                bail!("host configuration digest must be 64 lowercase hexadecimal characters");
            }
            Ok(())
        }
        (None, Some(_)) => bail!("--host-config-sha256 requires --host-service-config"),
        (Some(_), None) => bail!("--host-service-config requires --host-config-sha256"),
    }
}

fn take_required_string(
    values: &mut std::collections::BTreeMap<String, std::ffi::OsString>,
    flag: &str,
) -> Result<String> {
    values
        .remove(flag)
        .with_context(|| format!("missing required {flag}"))?
        .into_string()
        .map_err(|_| anyhow::anyhow!("scheduler option `{flag}` must be valid UTF-8"))
}

fn take_required_u64(
    values: &mut std::collections::BTreeMap<String, std::ffi::OsString>,
    flag: &str,
) -> Result<u64> {
    take_required_string(values, flag)?
        .parse::<u64>()
        .with_context(|| format!("scheduler option `{flag}` must be a non-negative integer"))
}

fn parse_bool(flag: &str, value: std::ffi::OsString) -> Result<bool> {
    match value
        .into_string()
        .map_err(|_| anyhow::anyhow!("scheduler option `{flag}` must be valid UTF-8"))?
        .as_str()
    {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => bail!("scheduler option `{flag}` must be true or false"),
    }
}

fn parse_u64(flag: &str, value: std::ffi::OsString) -> Result<u64> {
    value
        .into_string()
        .map_err(|_| anyhow::anyhow!("scheduler option `{flag}` must be valid UTF-8"))?
        .parse::<u64>()
        .with_context(|| format!("scheduler option `{flag}` must be a non-negative integer"))
}

fn parse_usize(flag: &str, value: std::ffi::OsString) -> Result<usize> {
    value
        .into_string()
        .map_err(|_| anyhow::anyhow!("scheduler option `{flag}` must be valid UTF-8"))?
        .parse::<usize>()
        .with_context(|| format!("scheduler option `{flag}` must be a non-negative integer"))
}

#[cfg(test)]
mod host_service_binding_tests {
    use super::*;

    #[test]
    fn host_service_flags_are_optional_only_as_a_pair_with_an_absolute_digest_bound_path() {
        let digest = "a".repeat(64);
        let absolute = std::env::current_dir().unwrap().join("service.json");
        assert!(validate_host_service_binding_pair(None, None).is_ok());
        assert!(validate_host_service_binding_pair(Some(&absolute), Some(&digest)).is_ok());
        assert!(validate_host_service_binding_pair(None, Some(&digest)).is_err());
        assert!(validate_host_service_binding_pair(Some(&absolute), None).is_err());
        assert!(validate_host_service_binding_pair(
            Some(Path::new("relative/service.json")),
            Some(&digest),
        )
        .is_err());
        let parent_traversal = std::env::current_dir()
            .unwrap()
            .join("..")
            .join("service.json");
        assert!(
            validate_host_service_binding_pair(Some(&parent_traversal), Some(&digest),).is_err()
        );
        assert!(
            validate_host_service_binding_pair(Some(&absolute), Some(&digest.to_uppercase()))
                .is_err()
        );
    }
}

#[cfg(test)]
mod scheduler_writer_busy_tests {
    use super::{
        SchedulerOperation, classify_scheduler_operation, defer_scheduler_queue_operation,
        defer_scheduler_writer_busy,
    };
    use anyhow::Context;
    use std::time::{Duration, Instant};

    #[test]
    fn saturated_worker_slots_reduce_store_scans_but_exit_and_drain_bypass_the_delay() {
        let start = Instant::now();
        let normal = super::active_admission_interval(Duration::from_millis(100), false);
        let saturated = super::active_admission_interval(Duration::from_millis(100), true);
        let scans_per_30_seconds =
            |interval: Duration| Duration::from_secs(30).as_millis() / interval.as_millis();
        assert_eq!(scans_per_30_seconds(normal), 300);
        assert_eq!(scans_per_30_seconds(saturated), 30);
        assert_eq!(
            super::active_admission_interval(Duration::from_millis(20), false),
            Duration::from_millis(20)
        );

        let next = start + saturated;
        let early = start + normal;
        assert!(!super::admission_pass_due(early, next, true, false, false));
        assert!(super::admission_pass_due(early, next, true, true, false));
        assert!(super::admission_pass_due(early, next, true, false, true));
        assert!(super::admission_pass_due(early, next, false, false, false));
        assert!(super::admission_pass_due(next, next, true, false, false));
    }

    #[test]
    fn scheduler_defers_final_typed_busy_without_replaying_the_scheduler_pass() {
        let mut attempts = 0;
        let deferred = defer_scheduler_writer_busy(
            || {
                attempts += 1;
                Err::<u8, _>(
                    anyhow::Error::new(fullmag_session::StoreWriterBusy).context("wrapped"),
                )
            },
            || "compute scheduler admission".to_owned(),
        )
        .unwrap();
        assert!(matches!(deferred, SchedulerOperation::Deferred));
        assert_eq!(attempts, 1);

        let typed_busy = classify_scheduler_operation::<u8>(Err(anyhow::Error::new(
            fullmag_session::StoreWriterBusy,
        )
        .context("wrapped")))
        .unwrap();
        assert!(matches!(typed_busy, SchedulerOperation::Deferred));

        let ordinary = classify_scheduler_operation::<u8>(Err(anyhow::anyhow!(
            "host launch binding identity mismatch"
        )))
        .unwrap_err();
        assert_eq!(
            ordinary.to_string(),
            "host launch binding identity mismatch"
        );

        let text_only = classify_scheduler_operation::<u8>(Err(anyhow::anyhow!(
            "session store writer is busy"
        )))
        .unwrap_err();
        assert_eq!(text_only.to_string(), "session store writer is busy");
    }

    #[test]
    fn queue_snapshot_defers_real_store_contention_but_keeps_other_errors_fatal() {
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("store")).unwrap();
        let rival = fullmag_session::SessionStore::open_existing(store.root()).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let lease = rival.write_transaction().unwrap();
            ready_tx.send(()).unwrap();
            release_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            drop(lease);
        });

        ready_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let busy =
            defer_scheduler_queue_operation(|| store.write_transaction().map(|_| ())).unwrap();
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        assert!(matches!(busy, SchedulerOperation::Deferred));

        let ordinary = defer_scheduler_queue_operation(|| {
            Err::<(), _>(anyhow::anyhow!("queue snapshot is corrupt"))
        })
        .unwrap_err();
        let ordinary = format!("{ordinary:#}");
        assert!(ordinary.contains("compute scheduler: build accepted run queue"));
        assert!(ordinary.contains("queue snapshot is corrupt"));
    }
}
