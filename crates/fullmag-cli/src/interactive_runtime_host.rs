use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use fullmag_ir::{BackendPlanIR, ExecutionPlanIR, FemDomainMeshModeIR};
use serde_json::{json, Value};

use crate::antenna_workflow::{materialize_antenna_consumer_plan, plan_antenna_observation};
use crate::control_room::*;
use crate::live_workspace::*;

use super::*;

#[derive(Debug, Default)]
struct CurrentLiveControlState {
    display_selection: CurrentDisplaySelection,
    queue: VecDeque<SessionCommand>,
}

#[derive(Clone, Default)]
struct RunningInterruptSignals {
    any: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

impl RunningInterruptSignals {
    fn request(&self, command: &fullmag_runner::LiveControlCommand) {
        if crate::command_bridge::is_interrupt_command(command) {
            if !matches!(command, fullmag_runner::LiveControlCommand::Pause) {
                self.cancel.store(true, Ordering::Release);
            }
            self.any.store(true, Ordering::Release);
        }
    }

    fn clear(&self) {
        self.any.store(false, Ordering::Relaxed);
        self.cancel.store(false, Ordering::Relaxed);
    }
}

pub(super) struct CurrentLiveDisplaySelectionHandle {
    shared: Arc<(Mutex<CurrentLiveControlState>, Condvar)>,
    stop: Arc<AtomicBool>,
    owner_lost: Arc<AtomicBool>,
    command_polling_ready: Arc<AtomicBool>,
    running_interrupt: Arc<Mutex<Option<InteractiveStageInterrupt>>>,
    signals: RunningInterruptSignals,
    owner_session_id: Option<String>,
    grid_refresh_command_id: Option<String>,
    grid_refresh_command_refused: Arc<AtomicBool>,
    publisher_scope: Option<Arc<crate::control_room::live_publisher_scope::LivePublisherScope>>,
    worker_owner: bool,
}

impl Clone for CurrentLiveDisplaySelectionHandle {
    fn clone(&self) -> Self {
        Self {
            shared: Arc::clone(&self.shared),
            stop: Arc::clone(&self.stop),
            owner_lost: Arc::clone(&self.owner_lost),
            command_polling_ready: Arc::clone(&self.command_polling_ready),
            running_interrupt: Arc::clone(&self.running_interrupt),
            signals: self.signals.clone(),
            owner_session_id: self.owner_session_id.clone(),
            grid_refresh_command_id: self.grid_refresh_command_id.clone(),
            grid_refresh_command_refused: Arc::clone(&self.grid_refresh_command_refused),
            publisher_scope: self.publisher_scope.clone(),
            worker_owner: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum InteractiveStageInterrupt {
    Pause,
    Break,
    Close,
    /// Skip the current stage in a sequence and advance to the next.
    Skip,
}

impl CurrentLiveDisplaySelectionHandle {
    #[allow(dead_code)]
    pub(super) fn spawn_for_session(session_id: Option<String>) -> Self {
        Self::spawn_for_session_scoped(session_id, None, None)
    }

    pub(super) fn spawn_for_session_with_scope(
        session_id: Option<String>,
        publisher_scope: Option<Arc<crate::control_room::live_publisher_scope::LivePublisherScope>>,
    ) -> Self {
        Self::spawn_for_session_scoped(session_id, None, publisher_scope)
    }

    #[allow(dead_code)]
    pub(super) fn spawn_for_grid_refresh(session_id: String, command_id: String) -> Self {
        Self::spawn_for_session_scoped(Some(session_id), Some(command_id), None)
    }

    pub(super) fn spawn_for_grid_refresh_with_scope(
        session_id: String,
        command_id: String,
        publisher_scope: Option<Arc<crate::control_room::live_publisher_scope::LivePublisherScope>>,
    ) -> Self {
        Self::spawn_for_session_scoped(Some(session_id), Some(command_id), publisher_scope)
    }

    fn spawn_for_session_scoped(
        session_id: Option<String>,
        grid_refresh_command_id: Option<String>,
        publisher_scope: Option<Arc<crate::control_room::live_publisher_scope::LivePublisherScope>>,
    ) -> Self {
        // A headless run with the live API disabled (port 0) has no command
        // source.  Skip the poller: every request would fail immediately and
        // the loop would spin on connection errors for the whole run.
        let live_api_enabled = api_port() != 0;
        let initial_display_selection = if live_api_enabled {
            current_live_display_selection(session_id.as_deref(), publisher_scope.as_deref())
                .unwrap_or_default()
        } else {
            CurrentDisplaySelection::default()
        };
        let handle = Self {
            shared: Arc::new((
                Mutex::new(CurrentLiveControlState {
                    display_selection: initial_display_selection,
                    queue: VecDeque::new(),
                }),
                Condvar::new(),
            )),
            stop: Arc::new(AtomicBool::new(false)),
            owner_lost: Arc::new(AtomicBool::new(false)),
            command_polling_ready: Arc::new(AtomicBool::new(false)),
            running_interrupt: Arc::new(Mutex::new(None)),
            signals: RunningInterruptSignals::default(),
            owner_session_id: session_id,
            grid_refresh_command_id,
            grid_refresh_command_refused: Arc::new(AtomicBool::new(false)),
            publisher_scope,
            worker_owner: true,
        };
        if !live_api_enabled {
            return handle;
        }
        let worker = handle.clone();
        let worker_owner_lost = Arc::clone(&handle.owner_lost);
        std::thread::spawn(move || {
            let mut after_seq = 0u64;
            while !worker.stop.load(Ordering::Relaxed) {
                if let Some(owner_session_id) = worker.owner_session_id.as_deref() {
                    if current_live_session_matches(
                        owner_session_id,
                        worker.publisher_scope.as_deref(),
                    ) == Some(false)
                    {
                        worker_owner_lost.store(true, Ordering::Release);
                        worker
                            .signals
                            .request(&fullmag_runner::LiveControlCommand::Close);
                        eprintln!(
                            "[fullmag-host] stopping command poller after owned session ended (owner={owner_session_id})"
                        );
                        worker.stop.store(true, Ordering::Release);
                        break;
                    }
                }
                if !worker.command_polling_ready.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                match wait_for_current_live_control(
                    after_seq,
                    1_000,
                    worker.owner_session_id.as_deref(),
                    worker.grid_refresh_command_id.as_deref(),
                    worker.publisher_scope.as_deref(),
                ) {
                    Ok(Some(command)) => {
                        if let Some(expected_command_id) =
                            worker.grid_refresh_command_id.as_deref()
                        {
                            if !is_expected_grid_refresh_command(&command, expected_command_id) {
                                worker
                                    .grid_refresh_command_refused
                                    .store(true, Ordering::Release);
                                worker.stop.store(true, Ordering::Release);
                                break;
                            }
                            worker.stop.store(true, Ordering::Release);
                        }
                        after_seq = after_seq.max(command.seq);
                        eprintln!(
                            "[fullmag-host] RX <- api command {} seq={} id={}",
                            command.kind, command.seq, command.command_id
                        );
                        // Parse into typed command to determine control classification
                        let typed = crate::command_bridge::classify_command(&command);
                        let (lock, cvar) = &*worker.shared;
                        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
                        // A callback clearing the signal must see the command when it locks the queue.
                        if let Some(ref typed_cmd) = typed {
                            worker.signals.request(typed_cmd);
                        }
                        state.queue.push_back(command);
                        cvar.notify_all();
                        if worker.grid_refresh_command_id.is_some() {
                            break;
                        }
                    }
                    Ok(None) => sync_display_selection_from_status(
                        &worker.shared,
                        worker.owner_session_id.as_deref(),
                        worker.publisher_scope.as_deref(),
                    ),
                    Err(error) if error.downcast_ref::<LiveControlWaitConflict>().is_some() => {
                        worker_owner_lost.store(true, Ordering::Release);
                        worker
                            .signals
                            .request(&fullmag_runner::LiveControlCommand::Close);
                        eprintln!("[fullmag-host] stopping command poller after control wait conflict: {error:#}");
                        worker.stop.store(true, Ordering::Release);
                        break;
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
            let (_, cvar) = &*worker.shared;
            cvar.notify_all();
        });
        handle
    }

    pub(super) fn enable_command_polling(&self) {
        self.command_polling_ready.store(true, Ordering::Release);
    }

    pub(super) fn owner_session_lost(&self) -> bool {
        self.owner_lost.load(Ordering::Acquire)
    }

    pub(super) fn grid_refresh_command_refused(&self) -> bool {
        self.grid_refresh_command_refused.load(Ordering::Acquire)
    }

    pub(super) fn display_selection_snapshot(&self) -> CurrentDisplaySelection {
        let (lock, _) = &*self.shared;
        lock.lock()
            .map(|state| state.display_selection.clone())
            .unwrap_or_default()
    }

    pub(super) fn preview_request(&self) -> fullmag_runner::LivePreviewRequest {
        self.display_selection_snapshot().preview_request()
    }

    pub(super) fn apply_display_sync_command(&self, command: &SessionCommand) {
        let (lock, _) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            apply_display_sync_to_state(&mut state, command);
        }
    }

    fn pop_front_matching(
        &self,
        predicate: impl Fn(&SessionCommand) -> bool,
    ) -> Option<SessionCommand> {
        let (lock, _) = &*self.shared;
        let mut state = lock.lock().ok()?;
        let index = state.queue.iter().position(predicate)?;
        state.queue.remove(index)
    }

    pub(super) fn wait_next_command(&self, timeout: Duration) -> Option<SessionCommand> {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        if state.queue.is_empty() {
            let waited = cvar.wait_timeout(state, timeout).ok()?;
            state = waited.0;
        }
        state.queue.pop_front()
    }

    /// Drain all consecutive display-sync commands, apply each to
    /// the internal display selection state, and return only the **last** one.
    /// Non-display commands are returned immediately without draining.
    /// This prevents redundant refresh work when several display revisions are
    /// observed in quick succession.
    pub(super) fn wait_next_command_coalesced(&self, timeout: Duration) -> Option<SessionCommand> {
        let cmd = self.wait_next_command(timeout)?;
        if !is_display_sync_kind(&cmd.kind) {
            return Some(cmd);
        }
        apply_display_sync_to_state_external(&self.shared, &cmd);
        let mut latest = cmd;
        let mut coalesced_count = 0u32;
        // Drain any additional display-sync commands already queued.
        loop {
            let (lock, _) = &*self.shared;
            let mut state = match lock.lock() {
                Ok(s) => s,
                Err(_) => break,
            };
            let sync_idx = state
                .queue
                .iter()
                .position(|c| is_display_sync_kind(&c.kind));
            match sync_idx {
                Some(idx) => {
                    let next = state.queue.remove(idx).unwrap();
                    apply_display_sync_to_state(&mut state, &next);
                    drop(state);
                    latest = next;
                    coalesced_count += 1;
                }
                None => break,
            }
        }
        if coalesced_count > 0 {
            eprintln!(
                "[fullmag-host] coalesced {} redundant display syncs (keeping seq={})",
                coalesced_count, latest.seq
            );
        }
        Some(latest)
    }

    /// Push a synthetic command to the front of the queue (used by sequence runner).
    pub(super) fn push_command_front(&self, command: SessionCommand) {
        let (lock, cvar) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|poison| poison.into_inner());
        state.queue.push_front(command);
        cvar.notify_one();
    }

    /// Apply an initial visualization quantity hint from script `runtime_metadata`.
    ///
    /// Pushes a synthetic display-sync command before the solver loop starts, so
    /// the control room opens with the requested quantity already selected.
    pub(super) fn set_quantity_hint(&self, quantity: &str, every_n: Option<u32>) {
        let mut selection = CurrentDisplaySelection::default();
        selection.selection.quantity = quantity.to_string();
        if let Some(every_n) = every_n {
            selection.selection.every_n = every_n;
        }
        selection.selection.canonicalize();
        let command = synthetic_display_sync_command(selection);
        self.push_command_front(command);
    }

    pub(super) fn take_solver_profile_command(&self) -> Option<SessionCommand> {
        self.pop_front_matching(|command| command.kind == "set_solver_profile")
    }

    fn set_running_interrupt(&self, interrupt: InteractiveStageInterrupt) {
        if let Ok(mut slot) = self.running_interrupt.lock() {
            *slot = Some(interrupt);
        }
    }

    pub(super) fn clear_running_interrupt(&self) {
        if let Ok(mut slot) = self.running_interrupt.lock() {
            *slot = None;
        }
        self.signals.clear();
    }

    pub(super) fn take_running_interrupt(&self) -> Option<InteractiveStageInterrupt> {
        self.running_interrupt
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
    }

    pub(super) fn running_interrupt_signal(&self, pause_at_step_boundary: bool) -> Arc<AtomicBool> {
        // Native FEM treats an interrupted step as cancellation. Its callback can pause.
        if pause_at_step_boundary {
            self.signals.cancel.clone()
        } else {
            self.signals.any.clone()
        }
    }

    pub(super) fn process_running_control(&self) -> Option<fullmag_runner::StepAction> {
        if self.owner_session_lost() {
            self.set_running_interrupt(InteractiveStageInterrupt::Close);
            eprintln!(
                "[fullmag-host] attached runtime owner session was replaced — stopping solver"
            );
            return Some(fullmag_runner::StepAction::Stop);
        }
        self.signals.clear();
        loop {
            // Only commands that are safe to consume inside the current step
            // may leave the queue here. Run/relax/resume are planning commands;
            // they must remain queued for the orchestrator after this stage.
            let Some(command) = self.pop_front_matching(is_running_step_control_command) else {
                return None;
            };

            let typed = crate::command_bridge::classify_command(&command);

            if command.kind == "apply_frozen_spins" {
                self.push_command_front(command);
                self.set_running_interrupt(InteractiveStageInterrupt::Pause);
                eprintln!(
                    "interactive: Frozen Spins replan requested — pausing after accepted step"
                );
                return Some(fullmag_runner::StepAction::Pause);
            }

            match typed {
                Some(fullmag_runner::LiveControlCommand::SetDisplaySelection(_)) => {
                    self.apply_display_sync_command(&command);
                }
                Some(fullmag_runner::LiveControlCommand::Pause) => {
                    self.set_running_interrupt(InteractiveStageInterrupt::Pause);
                    eprintln!(
                        "interactive: received '{}' command — pausing stage",
                        command.kind
                    );
                    return Some(fullmag_runner::StepAction::Pause);
                }
                Some(fullmag_runner::LiveControlCommand::Break) => {
                    self.set_running_interrupt(InteractiveStageInterrupt::Break);
                    eprintln!(
                        "interactive: received '{}' command — cancelling stage",
                        command.kind
                    );
                    return Some(fullmag_runner::StepAction::Stop);
                }
                Some(fullmag_runner::LiveControlCommand::Close) => {
                    self.set_running_interrupt(InteractiveStageInterrupt::Close);
                    eprintln!(
                        "interactive: received '{}' command — cancelling stage",
                        command.kind
                    );
                    return Some(fullmag_runner::StepAction::Stop);
                }
                Some(fullmag_runner::LiveControlCommand::SkipStage) => {
                    self.set_running_interrupt(InteractiveStageInterrupt::Skip);
                    eprintln!("interactive: received 'skip' command — skipping current stage",);
                    return Some(fullmag_runner::StepAction::Stop);
                }
                // Run/Relax/Resume are not handled during running — they go to orchestrator
                _ => {}
            }
        }
    }
}

fn is_running_step_control_command(command: &SessionCommand) -> bool {
    command.kind == "apply_frozen_spins"
        || matches!(
            crate::command_bridge::classify_command(command),
            Some(
                fullmag_runner::LiveControlCommand::SetDisplaySelection(_)
                    | fullmag_runner::LiveControlCommand::Pause
                    | fullmag_runner::LiveControlCommand::Break
                    | fullmag_runner::LiveControlCommand::Close
                    | fullmag_runner::LiveControlCommand::SkipStage
            )
        )
}

fn is_display_sync_kind(kind: &str) -> bool {
    kind == "display_sync"
}

fn apply_display_sync_to_state(state: &mut CurrentLiveControlState, command: &SessionCommand) {
    let typed = crate::command_bridge::classify_command(command);
    match typed {
        Some(fullmag_runner::LiveControlCommand::SetDisplaySelection(display_selection)) => {
            state.display_selection = display_selection;
        }
        _ => {}
    }
}

fn apply_display_sync_to_state_external(
    shared: &Arc<(Mutex<CurrentLiveControlState>, Condvar)>,
    command: &SessionCommand,
) {
    let (lock, _) = &**shared;
    if let Ok(mut state) = lock.lock() {
        apply_display_sync_to_state(&mut state, command);
    }
}

fn synthetic_display_sync_command(selection: CurrentDisplaySelection) -> SessionCommand {
    let created_at_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);

    SessionCommand {
        seq: selection.revision,
        command_id: format!("display-sync-{}", selection.revision),
        kind: "display_sync".to_string(),
        created_at_unix_ms,
        target: None,
        reason: None,
        precondition: None,
        client_intent_id: None,
        requested_at_unix_ms: None,
        until_seconds: None,
        max_steps: None,
        torque_tolerance: None,
        energy_tolerance: None,
        integrator: None,
        fixed_timestep: None,
        max_error: None,
        solver_policy: None,
        relax_algorithm: None,
        relax_alpha: None,
        mesh_options: None,
        mesh_target: None,
        mesh_reason: None,
        state_path: None,
        state_format: None,
        state_dataset: None,
        state_sample_index: None,
        display_selection: Some(selection.clone()),
        preview_config: Some(selection.preview_request()),
        stages: None,
        profile: None,
        frozen_spins_runtime_plan_binding: None,
    }
}

fn sync_display_selection_from_status(
    shared: &Arc<(Mutex<CurrentLiveControlState>, Condvar)>,
    session_id: Option<&str>,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) {
    let Ok(next_selection) = current_live_display_selection(session_id, publisher_scope) else {
        return;
    };

    let (lock, cvar) = &**shared;
    if let Ok(mut state) = lock.lock() {
        if state.display_selection.revision == next_selection.revision {
            return;
        }
        state.display_selection = next_selection.clone();
        state
            .queue
            .retain(|command| !is_display_sync_kind(&command.kind));
        state
            .queue
            .push_back(synthetic_display_sync_command(next_selection));
        cvar.notify_all();
    }
}

impl Drop for CurrentLiveDisplaySelectionHandle {
    fn drop(&mut self) {
        if !self.worker_owner {
            return;
        }
        self.stop.store(true, Ordering::Relaxed);
        let (_, cvar) = &*self.shared;
        cvar.notify_all();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InteractivePreviewStatus {
    Running,
    AwaitingCommand,
    Paused,
    Closed,
}

#[derive(Debug, Clone)]
struct InteractivePreviewSourceState {
    status: InteractivePreviewStatus,
    continuation_magnetization: Option<Vec<[f64; 3]>>,
    generation: u64,
}

pub(super) struct InteractiveRuntimeHost {
    control: CurrentLiveDisplaySelectionHandle,
    preview_source: Arc<Mutex<InteractivePreviewSourceState>>,
    runtime: Option<fullmag_runner::InteractiveRuntime>,
    base_problem: ProblemIR,
    runtime_capable: bool,
    dynamic_idle_preview_supported: bool,
    multilayer_idle_snapshot: bool,
}

pub(super) struct PreparedInteractiveBase {
    base_problem: ProblemIR,
    runtime: Option<fullmag_runner::InteractiveRuntime>,
    runtime_capable: bool,
    dynamic_idle_preview_supported: bool,
    multilayer_idle_snapshot: bool,
}

impl InteractiveRuntimeHost {
    pub(super) fn new(
        control: CurrentLiveDisplaySelectionHandle,
        base_problem: ProblemIR,
        backend_plan: &BackendPlanIR,
    ) -> Self {
        let provider_resolver =
            fullmag_runner::ObservationProviderResolver::from_backend_plan(backend_plan);
        let dynamic_idle_preview_supported =
            supports_dynamic_idle_preview(&base_problem, backend_plan);
        let multilayer_idle_snapshot = provider_resolver.uses_deterministic_reconstruction();
        Self {
            control,
            preview_source: Arc::new(Mutex::new(InteractivePreviewSourceState {
                status: InteractivePreviewStatus::Closed,
                continuation_magnetization: None,
                generation: 0,
            })),
            runtime: None,
            base_problem,
            runtime_capable: provider_resolver.retains_idle_runtime(),
            dynamic_idle_preview_supported,
            multilayer_idle_snapshot,
        }
    }

    pub(super) fn control(&self) -> CurrentLiveDisplaySelectionHandle {
        self.control.clone()
    }

    pub(super) fn wait_next_command_coalesced(&self, timeout: Duration) -> Option<SessionCommand> {
        self.control.wait_next_command_coalesced(timeout)
    }

    /// Push a synthetic command to the front of the internal queue.
    pub(super) fn push_command_front(&self, command: SessionCommand) {
        self.control.push_command_front(command);
    }

    pub(super) fn mark_running(&self) {
        if let Ok(mut preview_state) = self.preview_source.lock() {
            preview_state.status = InteractivePreviewStatus::Running;
            preview_state.generation = preview_state.generation.saturating_add(1);
        }
        self.control.clear_running_interrupt();
    }

    pub(super) fn mark_closed(&mut self, live_workspace: &LocalLiveWorkspace) {
        if let Ok(mut preview_state) = self.preview_source.lock() {
            preview_state.status = InteractivePreviewStatus::Closed;
            preview_state.continuation_magnetization = None;
            preview_state.generation = preview_state.generation.saturating_add(1);
        }
        self.runtime = None;
        live_workspace.discard_retained_observations();
        self.control.clear_running_interrupt();
    }

    pub(super) fn enter_awaiting_command(
        &mut self,
        continuation_magnetization: Option<Vec<[f64; 3]>>,
        live_workspace: &LocalLiveWorkspace,
    ) {
        let awaiting_generation = if let Ok(mut preview_state) = self.preview_source.lock() {
            preview_state.status = InteractivePreviewStatus::AwaitingCommand;
            preview_state.continuation_magnetization = continuation_magnetization.clone();
            preview_state.generation = preview_state.generation.saturating_add(1);
            preview_state.generation
        } else {
            0
        };

        let continuation_slice = continuation_magnetization.as_deref();
        if let Err(error) = self.ensure_base_runtime_ready(continuation_slice, live_workspace) {
            eprintln!("interactive preview runtime warning: {error}");
            live_workspace.push_log("warn", format!("Idle live preview runtime unavailable: {error}"));
        }

        if self.runtime.is_none()
            && self.dynamic_idle_preview_supported
            && !self.multilayer_idle_snapshot
        {
            let preview_request = self.control.preview_request();
            spawn_interactive_preview_cache_refresh(
                self.base_problem.clone(),
                Arc::clone(&self.preview_source),
                live_workspace.clone(),
                preview_request,
                awaiting_generation,
            );
        }

        self.refresh_idle_preview(continuation_slice, live_workspace);
        self.control.enable_command_polling();
    }

    /// Transfer the exact solver from the script loop, without a state upload.
    pub(super) fn adopt_paused_runtime(&mut self, runtime: fullmag_runner::InteractiveRuntime) {
        debug_assert!(self.runtime.is_none());
        self.runtime = Some(runtime);
    }

    pub(super) fn enter_paused(
        &mut self,
        continuation_magnetization: Option<Vec<[f64; 3]>>,
        live_workspace: &LocalLiveWorkspace,
    ) {
        let paused_generation = if let Ok(mut preview_state) = self.preview_source.lock() {
            preview_state.status = InteractivePreviewStatus::Paused;
            preview_state.continuation_magnetization = continuation_magnetization.clone();
            preview_state.generation = preview_state.generation.saturating_add(1);
            preview_state.generation
        } else {
            0
        };

        if self.runtime.is_some() {
            self.refresh_idle_preview(continuation_magnetization.as_deref(), live_workspace);
        } else if self.dynamic_idle_preview_supported {
            if self.multilayer_idle_snapshot {
                if let Err(error) = self.refresh_multilayer_idle_preview(
                    continuation_magnetization.as_deref(),
                    live_workspace,
                ) {
                    live_workspace.push_log(
                        "warn",
                        format!("Idle multilayer preview refresh warning: {error}"),
                    );
                }
            } else {
                let preview_request = self.control.preview_request();
                spawn_interactive_preview_cache_refresh(
                    self.base_problem.clone(),
                    Arc::clone(&self.preview_source),
                    live_workspace.clone(),
                    preview_request,
                    paused_generation,
                );
            }
        }
        self.control.enable_command_polling();
    }

    pub(super) fn replace_base_problem(&mut self, base_problem: ProblemIR) {
        self.base_problem = base_problem;
        self.release_preview_runtime();
    }

    pub(super) fn release_preview_runtime(&mut self) {
        self.runtime = None;
    }

    /// Build the replacement privately. Failure must leave the retained runtime intact.
    pub(super) fn prepare_base_problem(
        base_problem: ProblemIR,
        plan: &ExecutionPlanIR,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<PreparedInteractiveBase> {
        if matches!(&plan.backend_plan, BackendPlanIR::AntennaRetainedCurrentFieldInspection(_) | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)) {
            anyhow::bail!("retained-current H-only inspection requires its typed accepted worker; no interactive magnetic runtime may be prepared");
        }
        let mut plan = plan.clone();
        materialize_antenna_consumer_plan(&base_problem, &mut plan, live_workspace)?;
        let backend_plan = &plan.backend_plan;
        let resolver = fullmag_runner::ObservationProviderResolver::from_backend_plan(backend_plan);
        let runtime_capable = resolver.retains_idle_runtime();
        let runtime = if runtime_capable {
            Some(fullmag_runner::create_planned_interactive_runtime(
                &base_problem,
                &plan,
                None,
            )?)
        } else {
            None
        };
        Ok(PreparedInteractiveBase {
            dynamic_idle_preview_supported: supports_dynamic_idle_preview(
                &base_problem,
                backend_plan,
            ),
            multilayer_idle_snapshot: resolver.uses_deterministic_reconstruction(),
            runtime_capable,
            runtime,
            base_problem,
        })
    }

    pub(super) fn commit_base_problem(&mut self, candidate: PreparedInteractiveBase) {
        self.base_problem = candidate.base_problem;
        self.runtime = candidate.runtime;
        self.runtime_capable = candidate.runtime_capable;
        self.dynamic_idle_preview_supported = candidate.dynamic_idle_preview_supported;
        self.multilayer_idle_snapshot = candidate.multilayer_idle_snapshot;
        let mut preview = self
            .preview_source
            .lock()
            .expect("preview source mutex poisoned");
        preview.continuation_magnetization = None;
        preview.status = InteractivePreviewStatus::AwaitingCommand;
        preview.generation = preview.generation.saturating_add(1);
    }

    pub(super) fn handle_display_sync(
        &mut self,
        command: &SessionCommand,
        live_workspace: &LocalLiveWorkspace,
    ) -> bool {
        if !is_display_sync_kind(command.kind.as_str()) {
            return false;
        }

        self.control.apply_display_sync_command(command);
        let continuation_magnetization = self.continuation_magnetization();
        let current_generation = self
            .preview_source
            .lock()
            .map(|state| state.generation)
            .unwrap_or(0);

        if self.runtime.is_none()
            && self.dynamic_idle_preview_supported
            && !self.multilayer_idle_snapshot
        {
            let preview_request = self.control.preview_request();
            spawn_interactive_preview_cache_refresh(
                self.base_problem.clone(),
                Arc::clone(&self.preview_source),
                live_workspace.clone(),
                preview_request,
                current_generation,
            );
        }

        self.refresh_idle_preview(continuation_magnetization.as_deref(), live_workspace);
        true
    }

    pub(super) fn compute_current_fields(
        &mut self,
        continuation_magnetization: Option<&[[f64; 3]]>,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        let display_selection = self.control.display_selection_snapshot();
        let preview_request = display_selection.preview_request();
        let materialization_request = full_field_materialization_request(preview_request.clone());
        self.ensure_base_runtime_ready(continuation_magnetization, live_workspace)?;

        if let Some(runtime) = self.runtime.as_mut() {
            refresh_interactive_preview_runtime_display(
                runtime,
                &display_selection,
                live_workspace,
            )?;
            let quantities = fullmag_runner::quantities::field_materialization_quantity_ids();
            let cached_fields =
                runtime.snapshot_vector_fields(&quantities, &materialization_request)?;
            live_workspace.update(|state| {
                replace_cached_preview_fields(state, cached_fields.clone());
            });
            return Ok(());
        }

        let (preview_field, cached_fields, auxiliary_artifacts) =
            snapshot_interactive_preview_payload(
                &self.base_problem,
                continuation_magnetization,
                &preview_request,
                live_workspace,
            )?;
        live_workspace.replace_auxiliary_artifacts(&auxiliary_artifacts)?;
        live_workspace.update(|state| {
            state.live_state.updated_at_unix_ms = unix_time_millis().unwrap_or(0);
            state.set_idle_preview(Some(preview_field.clone()));
            replace_cached_preview_fields(state, cached_fields.clone());
        });
        Ok(())
    }

    pub(super) fn compute_current_energies(
        &mut self,
        continuation_magnetization: Option<&[[f64; 3]]>,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        self.ensure_base_runtime_ready(continuation_magnetization, live_workspace)?;

        let runtime = self.runtime.as_mut().ok_or_else(|| {
            anyhow!("Energy snapshots are unavailable for the current interactive backend")
        })?;
        let step_stats = runtime.snapshot_step_stats()?;
        live_workspace.update(|state| {
            apply_step_stats_to_idle_live_state(state, &step_stats);
        });

        Ok(())
    }

    pub(super) fn ensure_runtime_for_problem(
        &mut self,
        problem: &ProblemIR,
        plan: &ExecutionPlanIR,
        stage_fem_mesh_asset: Option<&fullmag_runner::StageFemMeshAsset>,
        field_every_n: u64,
        continuation_magnetization: Option<&[[f64; 3]]>,
        frozen_spins_explicit_reactivation: bool,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        if !self.runtime_capable {
            return Ok(());
        }
        ensure_interactive_preview_runtime(
            &mut self.runtime,
            problem,
            plan,
            stage_fem_mesh_asset,
            field_every_n,
            continuation_magnetization,
            frozen_spins_explicit_reactivation,
        )?;
        if let Some(runtime) = self.runtime.as_mut() {
            runtime.set_solver_profile_config(&live_workspace.solver_profile_config())?;
        }
        let frozen_spins_runtime_status = self
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.frozen_spins_runtime_status());
        live_workspace.update(|state| {
            let Some(metadata) = state
                .metadata
                .as_mut()
                .and_then(serde_json::Value::as_object_mut)
            else {
                return;
            };
            match frozen_spins_runtime_status {
                Some(status) => {
                    if let Ok(value) = serde_json::to_value(status) {
                        metadata.insert("frozen_spins_runtime_status".to_string(), value);
                    }
                }
                None => {
                    metadata.remove("frozen_spins_runtime_status");
                }
            }
        });
        self.publish_runtime_engine_metadata(live_workspace);
        Ok(())
    }

    pub(super) fn runtime_mut(&mut self) -> Option<&mut fullmag_runner::InteractiveRuntime> {
        self.runtime.as_mut()
    }

    pub(super) fn take_running_interrupt(&self) -> Option<InteractiveStageInterrupt> {
        self.control.take_running_interrupt()
    }

    pub(super) fn load_state(
        &mut self,
        magnetization: Vec<[f64; 3]>,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        validate_imported_magnetization(&self.base_problem, &magnetization)?;
        self.ensure_base_runtime_ready(Some(&magnetization), live_workspace)?;

        let generation = if let Ok(mut preview_state) = self.preview_source.lock() {
            preview_state.status = InteractivePreviewStatus::AwaitingCommand;
            preview_state.continuation_magnetization = Some(magnetization.clone());
            preview_state.generation = preview_state.generation.saturating_add(1);
            preview_state.generation
        } else {
            0
        };

        live_workspace.update(|state| {
            state.live_state.updated_at_unix_ms = unix_time_millis().unwrap_or(0);
            state.live_state.latest_step.magnetization =
                Some(flatten_magnetization(&magnetization));
            clear_cached_preview_fields(state);
        });

        if self.runtime.is_none()
            && self.dynamic_idle_preview_supported
            && !self.multilayer_idle_snapshot
        {
            let preview_request = self.control.preview_request();
            spawn_interactive_preview_cache_refresh(
                self.base_problem.clone(),
                Arc::clone(&self.preview_source),
                live_workspace.clone(),
                preview_request,
                generation,
            );
        }

        self.refresh_idle_preview(Some(&magnetization), live_workspace);
        Ok(())
    }

    fn continuation_magnetization(&self) -> Option<Vec<[f64; 3]>> {
        self.preview_source
            .lock()
            .map(|state| state.continuation_magnetization.clone())
            .unwrap_or(None)
    }

    fn ensure_base_runtime_ready(
        &mut self,
        continuation_magnetization: Option<&[[f64; 3]]>,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        if !self.runtime_capable {
            return Ok(());
        }

        if self.runtime.is_none() {
            let runtime = create_interactive_preview_runtime_from_problem(
                &self.base_problem,
                continuation_magnetization,
                live_workspace,
            )
            .context("Idle live preview runtime unavailable")?;
            self.runtime = Some(runtime);
            self.publish_runtime_engine_metadata(live_workspace);
        } else if let (Some(runtime), Some(magnetization)) =
            (self.runtime.as_mut(), continuation_magnetization)
        {
            if let Err(error) = runtime.upload_magnetization(magnetization) {
                self.runtime = None;
                return Err(anyhow!("Idle live preview runtime resync failed: {error}"));
            } else {
                self.publish_runtime_engine_metadata(live_workspace);
            }
        }
        Ok(())
    }

    fn publish_runtime_engine_metadata(&self, live_workspace: &LocalLiveWorkspace) {
        let Some(runtime) = self.runtime.as_ref() else {
            return;
        };
        let runtime_engine =
            runtime_engine_metadata_from_provenance(&runtime.execution_provenance());
        live_workspace.update(|state| {
            upsert_runtime_engine_metadata(&mut state.metadata, runtime_engine.clone());
        });
    }

    fn refresh_idle_preview(
        &mut self,
        continuation_magnetization: Option<&[[f64; 3]]>,
        live_workspace: &LocalLiveWorkspace,
    ) {
        if let Some(runtime) = self.runtime.as_mut() {
            let display_selection = self.control.display_selection_snapshot();
            if let Err(error) = refresh_interactive_preview_runtime_display(
                runtime,
                &display_selection,
                live_workspace,
            ) {
                eprintln!("interactive preview runtime warning: {}", error);
                live_workspace.push_log(
                    "warn",
                    format!("Idle live preview snapshot failed: {}", error),
                );
            }
            // An observation failure does not invalidate the accepted solver
            // state or authorize reconstructing a different runtime.
            return;
        }

        if self.dynamic_idle_preview_supported {
            if self.multilayer_idle_snapshot {
                if let Err(error) =
                    self.refresh_multilayer_idle_preview(continuation_magnetization, live_workspace)
                {
                    eprintln!("multilayer idle preview refresh warning: {error}");
                    live_workspace.push_log(
                        "warn",
                        format!("Idle multilayer preview refresh warning: {error}"),
                    );
                }
                return;
            }
            let preview_request = self.control.preview_request();
            if let Err(error) = refresh_interactive_preview_snapshot(
                &self.base_problem,
                continuation_magnetization,
                &preview_request,
                live_workspace,
            ) {
                eprintln!("interactive preview refresh warning: {}", error);
                live_workspace.push_log(
                    "warn",
                    format!("Idle live preview refresh warning: {}", error),
                );
            }
        }
    }

    fn refresh_multilayer_idle_preview(
        &self,
        continuation_magnetization: Option<&[[f64; 3]]>,
        live_workspace: &LocalLiveWorkspace,
    ) -> Result<()> {
        let request = self.control.preview_request();
        let mut problem = self.base_problem.clone();
        if let Some(previous_final_magnetization) = continuation_magnetization {
            apply_continuation_initial_state(&mut problem, previous_final_magnetization)?;
        }
        let quantities = fullmag_runner::quantities::field_materialization_quantity_ids();
        let materialization_request = full_field_materialization_request(request.clone());
        let plan = plan_antenna_observation(&problem, live_workspace)?;
        let batch = fullmag_runner::snapshot_planned_problem_vector_field_batch(
            &problem,
            &plan,
            &quantities,
            &materialization_request,
        )?;
        live_workspace.replace_auxiliary_artifacts(&batch.auxiliary_artifacts)?;
        let cached_fields = batch.fields;
        let requested_quantity =
            fullmag_runner::quantities::normalize_quantity_id(&request.quantity)
                .map_err(|error| anyhow!(error.to_string()))?
                .as_str();
        let preview_field = cached_fields
            .iter()
            .find(|field| field.quantity == requested_quantity)
            .cloned()
            .ok_or_else(|| {
                anyhow!(
                    "multilayer preview quantity '{}' is unavailable for the current plan",
                    request.quantity
                )
            })?;
        live_workspace.update(|state| {
            state.live_state.updated_at_unix_ms = unix_time_millis().unwrap_or(0);
            state.set_idle_preview(Some(preview_field.clone()));
            replace_cached_preview_fields(state, cached_fields.clone());
        });
        Ok(())
    }
}

fn supports_dynamic_idle_preview(problem: &ProblemIR, backend_plan: &BackendPlanIR) -> bool {
    match backend_plan {
        BackendPlanIR::AntennaRetainedCurrentFieldInspection(_) | BackendPlanIR::AntennaRetainedDirectFieldInspection(_) | BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => false,
        BackendPlanIR::AntennaFieldOnly(_) => false,
        BackendPlanIR::Fem(fem) => {
            fem.domain_mesh_mode != FemDomainMeshModeIR::SharedDomainMeshWithAir
        }
        // Multilayer does not yet have a persistent InteractiveRuntime backend,
        // but its CPU reference snapshot path is safe for idle display-sync and
        // explicit compute_fields. Keep this separate from the running-stage
        // live-preview capability, which must not select an unsupported runtime.
        BackendPlanIR::FdmMultilayer(_) => fullmag_runner::resolve_runtime_engine(problem)
            .map(|runtime| runtime.accelerator == "cpu")
            .unwrap_or(false),
        _ => {
            fullmag_runner::ObservationProviderResolver::from_backend_plan(backend_plan)
                .retains_idle_runtime()
                && supports_dynamic_live_preview(backend_plan)
        }
    }
}

fn refresh_interactive_preview_snapshot(
    base_problem: &ProblemIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
    request: &fullmag_runner::LivePreviewRequest,
    live_workspace: &LocalLiveWorkspace,
) -> Result<()> {
    let mut problem = base_problem.clone();
    if let Some(previous_final_magnetization) = continuation_magnetization {
        apply_continuation_initial_state(&mut problem, previous_final_magnetization)?;
    }
    let plan = plan_antenna_observation(&problem, live_workspace)?;
    let preview_field = fullmag_runner::snapshot_planned_problem_preview(&problem, &plan, request)?;
    live_workspace.update(|state| {
        state.live_state.updated_at_unix_ms = unix_time_millis().unwrap_or(0);
        state.set_idle_preview(Some(preview_field.clone()));
        upsert_cached_preview_field(state, &preview_field);
    });
    Ok(())
}

fn create_interactive_preview_runtime(
    base_problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    stage_fem_mesh_asset: Option<&fullmag_runner::StageFemMeshAsset>,
    field_every_n: u64,
    continuation_magnetization: Option<&[[f64; 3]]>,
    previous_frozen_spins_activation_set: Option<
        fullmag_runner::constraints::FrozenSpinsActivationSet,
    >,
    frozen_spins_explicit_reactivation: bool,
) -> Result<fullmag_runner::InteractiveRuntime> {
    fullmag_runner::create_planned_interactive_runtime_with_stage_fem_mesh_asset_preview_cadence_and_frozen_spins_lifecycle(
        base_problem,
        plan,
        stage_fem_mesh_asset,
        field_every_n,
        continuation_magnetization,
        previous_frozen_spins_activation_set,
        frozen_spins_explicit_reactivation,
    )
    .map_err(|error| anyhow!(error.to_string()))
}

fn create_interactive_preview_runtime_from_problem(
    base_problem: &ProblemIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
    live_workspace: &LocalLiveWorkspace,
) -> Result<fullmag_runner::InteractiveRuntime> {
    let plan = plan_antenna_observation(base_problem, live_workspace)?;
    fullmag_runner::create_planned_interactive_runtime(base_problem, &plan, continuation_magnetization)
        .map_err(|error| anyhow!(error.to_string()))
}

fn ensure_interactive_preview_runtime(
    runtime: &mut Option<fullmag_runner::InteractiveRuntime>,
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    stage_fem_mesh_asset: Option<&fullmag_runner::StageFemMeshAsset>,
    field_every_n: u64,
    continuation_magnetization: Option<&[[f64; 3]]>,
    frozen_spins_explicit_reactivation: bool,
) -> Result<()> {
    let needs_rebuild = runtime.as_ref().map_or(true, |current| {
        !current.can_continue_with_plan(plan).unwrap_or(true)
            || (frozen_spins_explicit_reactivation
                && !current.supports_frozen_spins_reactivation_in_place())
    });
    if needs_rebuild {
        let previous_frozen_spins_activation_set = runtime
            .as_ref()
            .map(|current| current.frozen_spins_activation_set().clone());
        *runtime = Some(create_interactive_preview_runtime(
            problem,
            plan,
            stage_fem_mesh_asset,
            field_every_n,
            continuation_magnetization,
            previous_frozen_spins_activation_set,
            frozen_spins_explicit_reactivation,
        )?);
    } else if let Some(current) = runtime.as_mut() {
        if frozen_spins_explicit_reactivation {
            current
                .apply_frozen_spins_reactivation_plan(plan)
                .map_err(|error| anyhow!(error.to_string()))?;
        } else {
            current
                .apply_stage_plan(plan)
                .map_err(|error| anyhow!(error.to_string()))?;
        }
    }

    Ok(())
}

fn refresh_interactive_preview_runtime_display(
    runtime: &mut fullmag_runner::InteractiveRuntime,
    display_selection: &CurrentDisplaySelection,
    live_workspace: &LocalLiveWorkspace,
) -> Result<()> {
    let payload = runtime.set_display_selection(display_selection.selection.clone())?;
    let step_stats = runtime.snapshot_step_stats()?;
    let preview_field = match payload {
        fullmag_runner::DisplayPayload::VectorField(mut field)
        | fullmag_runner::DisplayPayload::SpatialScalar(mut field) => {
            field.config_revision = display_selection.revision;
            if field.source_step == 0 {
                field.source_revision = display_selection.revision;
            }
            Some(field)
        }
        fullmag_runner::DisplayPayload::GlobalScalar { .. } => None,
    };
    let quantities = idle_observation_quantities(display_selection);
    let quantity_refs: Vec<&str> = quantities.iter().map(String::as_str).collect();
    let fields = if quantity_refs.is_empty() {
        Vec::new()
    } else {
        runtime.snapshot_vector_fields(
            &quantity_refs,
            &full_field_materialization_request(display_selection.preview_request()),
        )?
    };
    live_workspace.update(|state| {
        apply_step_stats_to_idle_live_state(state, &step_stats);
        state.set_idle_preview(preview_field.clone());
        if let Some(preview_field) = preview_field.as_ref() {
            upsert_cached_preview_field(state, preview_field);
        }
        for field in &fields {
            upsert_cached_preview_field(state, field);
        }
    });
    Ok(())
}

fn idle_observation_quantities(display_selection: &CurrentDisplaySelection) -> Vec<String> {
    let mut demand = display_selection.clone();
    // Older control-plane payloads have no demand list. Keep their selected
    // spatial quantity working without eagerly materializing the whole catalog.
    if demand.observation_quantities.is_empty() {
        demand
            .observation_quantities
            .push(display_selection.selection.quantity.clone());
    }
    demand.canonicalize_observation_quantities();
    demand.observation_quantities
}

fn apply_step_stats_to_idle_live_state(
    state: &mut LocalLiveWorkspaceState,
    step_stats: &fullmag_runner::StepStats,
) {
    if step_stats.validate_record_kind().is_err() || step_stats.kind.is_solver_progress() {
        return;
    }
    if step_stats.step < state.live_state.latest_step.step {
        return;
    }
    state.live_state.updated_at_unix_ms = unix_time_millis().unwrap_or(0);
    state.live_state.latest_step.kind = step_stats.kind.clone();
    state.live_state.latest_step.solver_progress = step_stats.solver_progress.clone();
    state.live_state.latest_step.step = step_stats.step;
    state.live_state.latest_step.time = step_stats.time;
    state.live_state.latest_step.dt = step_stats.dt;
    state.live_state.latest_step.pseudo_time_s = step_stats.pseudo_time_s;
    state.live_state.latest_step.e_ex = step_stats.e_ex;
    state.live_state.latest_step.e_demag = step_stats.e_demag;
    state.live_state.latest_step.e_ext = step_stats.e_ext;
    state.live_state.latest_step.e_ani = step_stats.e_ani;
    state.live_state.latest_step.e_dmi = step_stats.e_dmi;
    state.live_state.latest_step.e_rotated_dmi = step_stats.e_rotated_dmi;
    state.live_state.latest_step.e_total = step_stats.e_total;
    state.live_state.latest_step.max_dm_dt = step_stats.max_dm_dt;
    state.live_state.latest_step.max_h_eff = step_stats.max_h_eff;
    state.live_state.latest_step.max_h_demag = step_stats.max_h_demag;
    state.live_state.latest_step.max_torque_Apm = step_stats.max_torque_Apm;
    state.live_state.latest_step.max_torque_T = step_stats.max_torque_T;
    state.live_state.latest_step.per_object_scalars = step_stats.per_object_scalars.clone();
    state.latest_scalar_row = Some(scalar_row_from_stats(step_stats));
}

#[cfg(test)]
mod tests {
    use super::{
        apply_step_stats_to_idle_live_state, current_live_control_wait_query_parameters,
        is_expected_grid_refresh_command, scalar_row_from_stats, CurrentLiveControlState,
        CurrentLiveDisplaySelectionHandle, InteractivePreviewStatus, InteractiveRuntimeHost,
        RunningInterruptSignals,
    };
    use crate::live_workspace::{
        bootstrap_live_state, CurrentLivePublisher, LocalLiveWorkspace, LocalLiveWorkspaceState,
    };
    use crate::types::{
        CurrentLiveLatestFields, CurrentLivePreviewFieldCache, RunManifest, SessionCommand,
        SessionManifest,
    };
    use fullmag_runner::StepStats;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    #[test]
    fn idle_observation_demand_is_canonical_and_not_eager() {
        let mut display = fullmag_runner::DisplaySelectionState::default();
        display.observation_quantities = vec![
            "h_demag".into(),
            "H_demag".into(),
            "eden_total".into(),
            "E_total".into(),
            "unknown".into(),
        ];
        assert_eq!(
            super::idle_observation_quantities(&display),
            vec!["H_demag".to_string(), "eden_total".to_string()]
        );
    }

    #[test]
    fn legacy_idle_display_materializes_only_selected_spatial_quantity() {
        let mut display = fullmag_runner::DisplaySelectionState::default();
        display.selection.quantity = "H_eff".into();
        assert_eq!(super::idle_observation_quantities(&display), vec!["H_eff"]);
        display.selection.quantity = "E_total".into();
        assert!(super::idle_observation_quantities(&display).is_empty());
    }

    fn workspace_state_for_energy_refresh() -> LocalLiveWorkspaceState {
        let mut live_state = bootstrap_live_state("awaiting_command");
        live_state.latest_step.step = 7;
        live_state.latest_step.time = 2.5e-12;
        live_state.latest_step.magnetization = Some(vec![1.0, 0.0, 0.0]);

        LocalLiveWorkspaceState {
            fem_mesh: None,
            session: SessionManifest {
                session_id: "session-test".to_string(),
                run_id: "run-test".to_string(),
                status: "awaiting_command".to_string(),
                interactive_session_requested: true,
                script_path: "examples/test.py".to_string(),
                problem_name: "test".to_string(),
                requested_backend: "fdm".to_string(),
                explicit_selection: true,
                authored_requested_device: "cpu".to_string(),
                requested_device: "cpu".to_string(),
                requested_precision: "double".to_string(),
                requested_mode: "strict".to_string(),
                requested_cpu_threads: None,
                execution_mode: "strict".to_string(),
                precision: "double".to_string(),
                resolved_backend: Some("fdm".to_string()),
                resolved_device: Some("cpu".to_string()),
                resolved_precision: Some("double".to_string()),
                resolved_mode: Some("strict".to_string()),
                resolved_runtime_family: None,
                resolved_engine_id: None,
                resolved_worker: None,
                resolved_cpu_threads: None,
                resolved_fallback: None,
                fem_crossover_decision: None,
                artifact_dir: "/tmp/artifacts".to_string(),
                started_at_unix_ms: 0,
                finished_at_unix_ms: 0,
                plan_summary: serde_json::json!({}),
            },
            run: RunManifest {
                run_id: "run-test".to_string(),
                session_id: "session-test".to_string(),
                status: "awaiting_command".to_string(),
                total_steps: 7,
                final_time: None,
                final_e_ex: None,
                final_e_demag: None,
                final_e_ext: None,
                final_e_ani: None,
                final_e_dmi: None,
                final_e_rotated_dmi: None,
                final_e_total: None,
                artifact_dir: "/tmp/artifacts".to_string(),
            },
            live_state,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            latest_scalar_row: None,
            latest_fields: CurrentLiveLatestFields::default(),
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: CurrentLivePreviewFieldCache::default(),
            pending_preview_fields: CurrentLivePreviewFieldCache::default(),
            superseded_pending_preview_fields: Vec::new(),
            clear_preview_cache: false,
            preview_cache_revision: 0,
            engine_log: Vec::new(),
            solver_profile: fullmag_runner::SolverProfileState::default(),
            published_fem_mesh_generation_id: None,
        }
    }

    fn queued_command(seq: u64, kind: &str) -> SessionCommand {
        SessionCommand {
            seq,
            command_id: format!("cmd-{seq}-{kind}"),
            kind: kind.to_string(),
            created_at_unix_ms: seq as u128,
            target: None,
            reason: None,
            precondition: None,
            client_intent_id: None,
            requested_at_unix_ms: None,
            until_seconds: None,
            max_steps: None,
            torque_tolerance: None,
            energy_tolerance: None,
            integrator: None,
            fixed_timestep: None,
            max_error: None,
            solver_policy: None,
            relax_algorithm: None,
            relax_alpha: None,
            mesh_options: None,
            mesh_target: None,
            mesh_reason: None,
            state_path: None,
            state_format: None,
            state_dataset: None,
            state_sample_index: None,
            display_selection: None,
            preview_config: None,
            stages: None,
            profile: None,
            frozen_spins_runtime_plan_binding: None,
        }
    }

    fn test_control_handle() -> CurrentLiveDisplaySelectionHandle {
        CurrentLiveDisplaySelectionHandle {
            shared: Arc::new((
                Mutex::new(CurrentLiveControlState {
                    display_selection: Default::default(),
                    queue: VecDeque::new(),
                }),
                Condvar::new(),
            )),
            stop: Arc::new(AtomicBool::new(false)),
            owner_lost: Arc::new(AtomicBool::new(false)),
            command_polling_ready: Arc::new(AtomicBool::new(true)),
            running_interrupt: Arc::new(Mutex::new(None)),
            signals: RunningInterruptSignals::default(),
            owner_session_id: None,
            grid_refresh_command_id: None,
            grid_refresh_command_refused: Arc::new(AtomicBool::new(false)),
            publisher_scope: None,
            worker_owner: true,
        }
    }

    #[test]
    fn unrelated_command_cannot_clear_pending_stage_interrupt() {
        use fullmag_runner::LiveControlCommand::{Break, Resume};
        let control = test_control_handle();
        control.signals.request(&Break);
        control.signals.request(&Resume);
        assert!(control
            .running_interrupt_signal(false)
            .load(Ordering::Acquire));
        assert!(control
            .running_interrupt_signal(true)
            .load(Ordering::Acquire));
    }

    #[test]
    fn fixed_fem_defers_only_pause_to_the_step_callback() {
        use fullmag_runner::LiveControlCommand::{Break, Close, Pause, SkipStage};
        let control = test_control_handle();
        let worker = control.clone();
        let fixed = control.running_interrupt_signal(true);
        let other = control.running_interrupt_signal(false);
        for cancel in [Break, Close, SkipStage] {
            worker.signals.request(&Pause);
            assert!(other.load(Ordering::Acquire));
            assert!(!fixed.load(Ordering::Acquire));
            worker.signals.request(&cancel);
            worker.signals.request(&Pause);
            assert!(fixed.load(Ordering::Acquire));
            control.clear_running_interrupt();
            assert!(!fixed.load(Ordering::Acquire));
            assert!(!other.load(Ordering::Acquire));
        }
    }

    #[test]
    fn pinned_control_wait_sends_only_the_requested_grid_refresh_pin() {
        let query = current_live_control_wait_query_parameters(
            7,
            1_000,
            Some("session-a"),
            Some("cmd-grid-a"),
        );

        assert!(query.contains(&("afterSeq", "7".to_string())));
        assert!(query.contains(&("sessionId", "session-a".to_string())));
        assert!(query.contains(&("gridRefreshCommandId", "cmd-grid-a".to_string())));
        assert!(!current_live_control_wait_query_parameters(0, 1_000, None, None)
            .iter()
            .any(|(key, _)| *key == "gridRefreshCommandId"));
    }

    #[test]
    fn pinned_control_worker_accepts_only_exact_grid_refresh_identity() {
        let exact = queued_command(2, "fdm_grid_refresh");
        assert!(is_expected_grid_refresh_command(
            &exact,
            "cmd-2-fdm_grid_refresh"
        ));
        assert!(!is_expected_grid_refresh_command(
            &queued_command(3, "fdm_grid_refresh"),
            "cmd-2-fdm_grid_refresh"
        ));
        assert!(!is_expected_grid_refresh_command(
            &queued_command(2, "solve"),
            "cmd-2-solve"
        ));
    }

    #[test]
    fn control_wait_attaches_bearer_api_instance_and_session_scope_and_stops_on_conflict() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let _env_guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_token = std::env::var_os(crate::control_room::API_AUTH_TOKEN_ENV);
        let prev_sid = std::env::var_os("FULLMAG_ATTACHED_SESSION_ID");
        let prev_scope =
            std::env::var_os(crate::control_room::live_publisher_scope::ATTACHED_SCOPE_ENV);

        let pinned_instance = "88888888-9999-4aaa-8bbb-cccccccccccc";
        let scope_header_value = format!(
            "session=sess-wait-1&epoch=sess-wait-1%40rev1&request_scope_epoch={pinned_instance}%3A7"
        );
        std::env::set_var(
            crate::control_room::API_AUTH_TOKEN_ENV,
            "control-wait-secret",
        );
        std::env::set_var("FULLMAG_ATTACHED_SESSION_ID", "sess-wait-1");
        std::env::set_var(
            crate::control_room::live_publisher_scope::ATTACHED_SCOPE_ENV,
            &scope_header_value,
        );

        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind control/wait mock");
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_srv = Arc::clone(&captured);
        let server = std::thread::spawn(move || {
            for idx in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    loop {
                        let mut buf = [0u8; 4096];
                        let n = match stream.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                        if req.starts_with("GET /healthz ") {
                            let health = r#"{"status":"ok","service":"fullmag-api"}"#;
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {pinned_instance}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                                health.len()
                            );
                            if stream.write_all(reply.as_bytes()).is_err() {
                                break;
                            }
                            continue;
                        }
                        captured_srv.lock().unwrap().push(req);
                        let resp = if idx == 0 {
                            format!(
                                "HTTP/1.1 204 No Content\r\nx-fullmag-api-instance: {pinned_instance}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                            )
                        } else {
                            format!(
                                "HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {pinned_instance}\r\nContent-Length: 31\r\nConnection: close\r\n\r\n{{\"code\":\"API_INSTANCE_MISMATCH\"}}"
                            )
                        };
                        let _ = stream.write_all(resp.as_bytes());
                        break;
                    }
                }
            }
        });

        crate::control_room::pin_verified_api_auth_target_for_test(
            "http",
            "127.0.0.1",
            port,
            pinned_instance,
        );
        let scope =
            crate::control_room::live_publisher_scope::LivePublisherScope::new("sess-wait-1");
        let url = format!("http://127.0.0.1:{port}/v1/internal/live/current/control/wait");

        let ok_res = super::wait_for_current_live_control_at_url(
            &url,
            0,
            1_000,
            Some("sess-wait-1"),
            None,
            Some(&scope),
        )
        .expect("204 control/wait should succeed");
        assert!(ok_res.is_none());

        let conflict_err = super::wait_for_current_live_control_at_url(
            &url,
            0,
            1_000,
            Some("sess-wait-1"),
            None,
            Some(&scope),
        )
        .expect_err("409 control/wait must surface typed conflict error");
        assert!(
            conflict_err
                .downcast_ref::<super::LiveControlWaitConflict>()
                .is_some(),
            "409 conflict must return LiveControlWaitConflict: {conflict_err:#}"
        );

        server.join().unwrap();
        crate::control_room::clear_pinned_api_auth_target_for_test();
        match prev_token {
            Some(v) => std::env::set_var(crate::control_room::API_AUTH_TOKEN_ENV, v),
            None => std::env::remove_var(crate::control_room::API_AUTH_TOKEN_ENV),
        }
        match prev_sid {
            Some(v) => std::env::set_var("FULLMAG_ATTACHED_SESSION_ID", v),
            None => std::env::remove_var("FULLMAG_ATTACHED_SESSION_ID"),
        }
        match prev_scope {
            Some(v) => std::env::set_var(
                crate::control_room::live_publisher_scope::ATTACHED_SCOPE_ENV,
                v,
            ),
            None => std::env::remove_var(
                crate::control_room::live_publisher_scope::ATTACHED_SCOPE_ENV,
            ),
        }

        let requests = captured.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let lower = requests[0].to_ascii_lowercase();
        assert!(
            lower.contains("authorization: bearer control-wait-secret"),
            "control/wait must attach Bearer token: {}",
            requests[0]
        );
        let instance_header_count = requests[0]
            .lines()
            .filter(|line| {
                line.to_ascii_lowercase()
                    .starts_with("x-fullmag-api-instance:")
            })
            .count();
        assert_eq!(
            instance_header_count, 1,
            "control/wait must attach x-fullmag-api-instance exactly once: {}",
            requests[0]
        );
        assert!(
            lower.contains(&format!("x-fullmag-api-instance: {pinned_instance}")),
            "control/wait missing pinned x-fullmag-api-instance: {}",
            requests[0]
        );
        assert!(
            lower.contains(&format!(
                "x-fullmag-session-scope: {}",
                scope_header_value.to_ascii_lowercase()
            )),
            "control/wait must attach x-fullmag-session-scope when bound: {}",
            requests[0]
        );
    }

    fn retained_preview_field(quantity: &str) -> fullmag_runner::LivePreviewField {
        fullmag_runner::LivePreviewField {
            config_revision: 3,
            source_step: 7,
            source_time_seconds: Some(2.5e-12),
            source_revision: 7,
            materialized_at_unix_ms: 1,
            materialization_wall_time_ns: 1,
            quantity: quantity.to_string(),
            unit: "A/m".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "vector".to_string(),
            preview_grid: [1, 1, 1],
            original_grid: [1, 1, 1],
            vector_field_values: vec![1.0, 0.0, 0.0],
            x_chosen_size: 1,
            y_chosen_size: 1,
            applied_x_chosen_size: 1,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        }
    }

    #[test]
    fn mark_closed_drops_provider_and_mutable_caches_but_retains_terminal_observations() {
        let problem = fullmag_ir::ProblemIR::bootstrap_example();
        let plan = fullmag_plan::plan(&problem).expect("bootstrap problem should plan");
        let mut host =
            InteractiveRuntimeHost::new(test_control_handle(), problem.clone(), &plan.backend_plan);
        host.runtime = Some(
            fullmag_runner::create_interactive_runtime(&problem, None)
                .expect("FDM interactive provider should initialize"),
        );
        {
            let mut preview_source = host.preview_source.lock().expect("preview source lock");
            preview_source.status = InteractivePreviewStatus::AwaitingCommand;
            preview_source.continuation_magnetization = Some(vec![[1.0, 0.0, 0.0]]);
            preview_source.generation = 11;
        }

        let mut state = workspace_state_for_energy_refresh();
        state.latest_scalar_row = Some(scalar_row_from_stats(&StepStats {
            step: 7,
            time: 2.5e-12,
            e_total: 3.0,
            ..StepStats::default()
        }));
        state.latest_fields.insert(
            "H_eff".to_string(),
            serde_json::json!({ "values": [[1.0, 0.0, 0.0]] }),
        );
        let retained = retained_preview_field("H_eff");
        state.preview_fields.insert(retained.clone());
        state.pending_preview_fields.insert(retained.clone());
        state.superseded_pending_preview_fields.push(retained);
        state.preview_cache_revision = 5;
        state.field_generation = Some(crate::types::CurrentLiveFieldGeneration {
            run_id: "run-test".to_string(),
            sequence: 2,
        });
        let publisher = CurrentLivePublisher::spawn_with_test_sink("session-test", |_, _| Ok(()));
        let workspace = LocalLiveWorkspace::new(state, publisher);

        host.mark_closed(&workspace);

        assert!(host.runtime.is_none());
        let preview_source = host.preview_source.lock().expect("preview source lock");
        assert_eq!(preview_source.status, InteractivePreviewStatus::Closed);
        assert!(preview_source.continuation_magnetization.is_none());
        assert_eq!(preview_source.generation, 12);
        drop(preview_source);

        let closed = workspace.snapshot();
        assert!(closed.preview_fields.is_empty());
        assert!(closed.pending_preview_fields.is_empty());
        assert!(closed.superseded_pending_preview_fields.is_empty());
        assert!(closed.clear_preview_cache);
        assert_eq!(closed.preview_cache_revision, 6);
        assert!(closed.field_generation.is_none());
        assert!(!closed.latest_fields.is_empty());
        assert_eq!(
            closed.latest_scalar_row.as_ref().map(|row| row.step),
            Some(7)
        );
    }

    #[test]
    fn running_control_consumes_interrupt_behind_non_control_commands() {
        let handle = CurrentLiveDisplaySelectionHandle {
            shared: Arc::new((
                Mutex::new(CurrentLiveControlState {
                    display_selection: Default::default(),
                    queue: VecDeque::from([
                        queued_command(1, "compute_fields"),
                        queued_command(2, "run"),
                        queued_command(3, "compute_energies"),
                        queued_command(4, "pause"),
                    ]),
                }),
                Condvar::new(),
            )),
            stop: Arc::new(AtomicBool::new(false)),
            owner_lost: Arc::new(AtomicBool::new(false)),
            command_polling_ready: Arc::new(AtomicBool::new(true)),
            running_interrupt: Arc::new(Mutex::new(None)),
            signals: RunningInterruptSignals::default(),
            owner_session_id: None,
            grid_refresh_command_id: None,
            grid_refresh_command_refused: Arc::new(AtomicBool::new(false)),
            publisher_scope: None,
            worker_owner: true,
        };

        assert_eq!(
            handle.process_running_control(),
            Some(fullmag_runner::StepAction::Pause)
        );
        assert_eq!(
            handle.take_running_interrupt(),
            Some(super::InteractiveStageInterrupt::Pause)
        );
        let queued_kinds = handle
            .shared
            .0
            .lock()
            .expect("control queue")
            .queue
            .iter()
            .map(|command| command.kind.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            queued_kinds,
            vec![
                "compute_fields".to_string(),
                "run".to_string(),
                "compute_energies".to_string()
            ],
            "planning commands received during a running stage must survive until the orchestrator can materialize the next plan"
        );
    }

    #[test]
    fn frozen_spins_replan_pauses_after_step_and_preserves_application_command() {
        let handle = test_control_handle();
        handle.push_command_front(queued_command(7, "apply_frozen_spins"));

        assert_eq!(
            handle.process_running_control(),
            Some(fullmag_runner::StepAction::Pause)
        );
        assert_eq!(
            handle.take_running_interrupt(),
            Some(super::InteractiveStageInterrupt::Pause)
        );
        let command = handle
            .wait_next_command(Duration::from_millis(0))
            .expect("application command must return to the orchestrator queue");
        assert_eq!(command.kind, "apply_frozen_spins");
        assert_eq!(command.command_id, "cmd-7-apply_frozen_spins");
    }

    #[test]
    fn owner_session_loss_stops_running_solver() {
        let handle = test_control_handle();
        handle.owner_lost.store(true, Ordering::Release);

        assert_eq!(
            handle.process_running_control(),
            Some(fullmag_runner::StepAction::Stop)
        );
        assert_eq!(
            handle.take_running_interrupt(),
            Some(super::InteractiveStageInterrupt::Close)
        );
    }

    #[test]
    fn dropping_running_control_clone_does_not_stop_owner_worker() {
        let handle = CurrentLiveDisplaySelectionHandle {
            shared: Arc::new((
                Mutex::new(CurrentLiveControlState {
                    display_selection: Default::default(),
                    queue: VecDeque::new(),
                }),
                Condvar::new(),
            )),
            stop: Arc::new(AtomicBool::new(false)),
            owner_lost: Arc::new(AtomicBool::new(false)),
            command_polling_ready: Arc::new(AtomicBool::new(true)),
            running_interrupt: Arc::new(Mutex::new(None)),
            signals: RunningInterruptSignals::default(),
            owner_session_id: None,
            grid_refresh_command_id: None,
            grid_refresh_command_refused: Arc::new(AtomicBool::new(false)),
            publisher_scope: None,
            worker_owner: true,
        };

        let clone = handle.clone();
        drop(clone);

        assert!(!handle.stop.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn compute_current_energies_state_refresh_preserves_step_time_and_magnetization() {
        let mut state = workspace_state_for_energy_refresh();
        let magnetization_before = state.live_state.latest_step.magnetization.clone();

        apply_step_stats_to_idle_live_state(
            &mut state,
            &StepStats {
                step: 7,
                time: 2.5e-12,
                e_ex: 1.0,
                e_demag: 2.0,
                e_total: 3.0,
                ..StepStats::default()
            },
        );

        assert_eq!(state.live_state.latest_step.step, 7);
        assert_eq!(state.live_state.latest_step.time, 2.5e-12);
        assert_eq!(
            state.live_state.latest_step.magnetization,
            magnetization_before
        );
        assert_eq!(state.live_state.latest_step.e_total, 3.0);
        assert_eq!(
            state.latest_scalar_row.as_ref().map(|row| row.step),
            Some(7)
        );
    }

    #[test]
    fn idle_preview_step_zero_cannot_regress_terminal_step() {
        let mut state = workspace_state_for_energy_refresh();
        apply_step_stats_to_idle_live_state(
            &mut state,
            &StepStats {
                step: 123,
                time: 4.0e-9,
                e_total: 9.0,
                ..StepStats::default()
            },
        );

        apply_step_stats_to_idle_live_state(
            &mut state,
            &StepStats {
                step: 0,
                time: 0.0,
                e_total: 1.0,
                ..StepStats::default()
            },
        );

        assert_eq!(state.live_state.latest_step.step, 123);
        assert_eq!(state.live_state.latest_step.time, 4.0e-9);
        assert_eq!(state.live_state.latest_step.e_total, 9.0);
        assert_eq!(
            state.latest_scalar_row.as_ref().map(|row| row.step),
            Some(123)
        );
    }

    #[test]
    fn idle_preview_refresh_uses_field_materialization_quantities() {
        let source = include_str!("interactive_runtime_host.rs");
        let function_body = source
            .split("\nfn refresh_interactive_preview_fields(")
            .nth(1)
            .and_then(|rest| {
                rest.split("fn snapshot_interactive_preview_payload(")
                    .next()
            })
            .expect("refresh_interactive_preview_fields should be present");

        assert!(
            function_body.contains("field_materialization_quantity_ids()"),
            "idle preview refresh replaces the cache, so it must preserve spatial scalar fields such as eden_total"
        );
        assert!(
            !function_body.contains("cached_preview_quantity_ids()"),
            "idle preview refresh must not rebuild the cache from the vector-only preview list"
        );
    }

    #[test]
    fn explicit_compute_fields_publishes_auxiliary_carriers_after_batch_materialization() {
        let source = include_str!("interactive_runtime_host.rs");
        let function_body = source
            .split("pub(super) fn compute_current_fields(")
            .nth(1)
            .and_then(|rest| rest.split("pub(super) fn compute_current_energies(").next())
            .expect("compute_current_fields should be present");

        assert!(function_body.contains("snapshot_interactive_preview_payload"));
        assert!(function_body.contains("replace_auxiliary_artifacts"));
        assert!(function_body.contains("full_field_materialization_request"));
        assert!(source.contains("snapshot_planned_problem_vector_field_batch"));
    }

    #[test]
    fn stage_runtime_reuse_uses_continuation_compatibility() {
        let source = include_str!("interactive_runtime_host.rs");
        let ensure = source
            .split("fn ensure_interactive_preview_runtime(")
            .nth(1)
            .expect("interactive runtime ensure function");

        assert!(ensure.contains("can_continue_with_plan(plan)"));
        assert!(ensure.contains("apply_stage_plan(plan)"));
        assert!(ensure.contains("supports_frozen_spins_reactivation_in_place()"));
        assert!(ensure.contains("apply_frozen_spins_reactivation_plan(plan)"));
        assert!(!ensure.contains("current.matches_plan(plan)"));
    }

    #[test]
    fn non_current_session_matches_targets_explicit_session_status_with_scope_and_auth() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        struct AuthReset(Option<std::ffi::OsString>);
        impl Drop for AuthReset {
            fn drop(&mut self) {
                crate::control_room::clear_pinned_api_auth_target_for_test();
                match &self.0 {
                    Some(v) => std::env::set_var("FULLMAG_API_AUTH_TOKEN", v),
                    None => std::env::remove_var("FULLMAG_API_AUTH_TOKEN"),
                }
            }
        }

        let _guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = AuthReset(std::env::var_os("FULLMAG_API_AUTH_TOKEN"));
        let instance_id = "88888888-1111-4222-8333-444444444444";
        use crate::control_room::live_publisher_scope::{ExpectedSessionScope, LivePublisherScope};
        let expected = ExpectedSessionScope {
            session_id: "session-b".to_string(),
            session_epoch: "session-b@epoch-1".to_string(),
            request_scope_epoch: format!("{instance_id}:3"),
        };
        let bound_scope = LivePublisherScope::from_expected_scope_for_test(Some(expected.clone()));
        let unbound_scope = Arc::new(LivePublisherScope::from_expected_scope_for_test(None));
        let in_flight = Arc::clone(&unbound_scope);
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_srv = Arc::clone(&captured);

        let server = std::thread::spawn(move || {
            let responses = [
                (
                    "200 OK",
                    r#"{"session":{"session_id":"session-b","request_scope_epoch":"88888888-1111-4222-8333-444444444444:3"}}"#,
                ),
                ("404 Not Found", r#"{"code":"session_not_found"}"#),
                ("404 Not Found", r#"{"code":"session_not_found"}"#),
            ];
            for (index, (status, body)) in responses.into_iter().enumerate() {
                let (mut stream, _) = listener.accept().expect("accept status probe");
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                loop {
                    let mut buf = [0u8; 4096];
                    let n = match stream.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    if req.starts_with("GET /healthz ") {
                        let health = r#"{"status":"ok","service":"fullmag-api"}"#;
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                            health.len()
                        );
                        stream.write_all(reply.as_bytes()).expect("write healthz");
                        continue;
                    }
                    if index == 2 {
                        // The API already answered the unbound status probe, but
                        // the snapshot acknowledgement reaches the publisher first.
                        in_flight.acknowledge_first_snapshot_for_test(expected.clone());
                    }
                    captured_srv.lock().unwrap().push(req);
                    let reply = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(reply.as_bytes()).expect("write response");
                    break;
                }
            }
        });

        std::env::set_var("FULLMAG_API_AUTH_TOKEN", "session-b-match-secret");
        crate::control_room::pin_verified_api_auth_target_for_test("http", "127.0.0.1", port, instance_id);

        let api_base = format!("http://127.0.0.1:{port}");

        assert_eq!(
            super::current_live_session_matches_at_base(&api_base, "session-b", Some(&bound_scope)),
            Some(true),
            "non-current session-b must match its explicit /v2/sessions/session-b/status slot"
        );
        assert_eq!(
            super::current_live_session_matches_at_base(&api_base, "session-b", Some(&bound_scope)),
            Some(false),
            "404 for a bound non-current session must report owner lost"
        );
        assert_eq!(
            super::current_live_session_matches_at_base(&api_base, "session-b", Some(&unbound_scope)),
            None,
            "a stale 404 from before the first snapshot must preserve bootstrap grace"
        );
        assert!(unbound_scope.is_bound().unwrap());

        server.join().unwrap();
        let reqs = captured.lock().unwrap();
        assert_eq!(reqs.len(), 3);
        for (idx, req) in reqs.iter().enumerate() {
            assert!(
                req.starts_with("GET /v2/sessions/session-b/status "),
                "request {idx} must target explicit /v2/sessions/session-b/status, got: {req}"
            );
            let lower = req.to_ascii_lowercase();
            assert!(
                lower.contains("authorization: bearer session-b-match-secret"),
                "request {idx} must include Bearer auth: {req}"
            );
            assert!(
                lower.contains(&format!("x-fullmag-api-instance: {instance_id}")),
                "request {idx} must include pinned instance header: {req}"
            );
        }
        assert!(
            reqs[0]
                .to_ascii_lowercase()
                .contains("x-fullmag-session-scope: session=session-b&"),
            "bound session-b status probe must include x-fullmag-session-scope: {}",
            reqs[0]
        );
    }

    #[test]
    fn non_current_display_selection_attaches_session_scope_and_auth() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        struct AuthReset(Option<std::ffi::OsString>);
        impl Drop for AuthReset {
            fn drop(&mut self) {
                crate::control_room::clear_pinned_api_auth_target_for_test();
                match &self.0 {
                    Some(v) => std::env::set_var("FULLMAG_API_AUTH_TOKEN", v),
                    None => std::env::remove_var("FULLMAG_API_AUTH_TOKEN"),
                }
            }
        }

        let _guard = crate::control_room::TEST_AUTH_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _reset = AuthReset(std::env::var_os("FULLMAG_API_AUTH_TOKEN"));
        let instance_id = "99999999-1111-4222-8333-555555555555";
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let captured = Arc::new(Mutex::new(String::new()));
        let captured_srv = Arc::clone(&captured);

        let mut expected_selection = super::CurrentDisplaySelection::default();
        expected_selection.revision = 42;
        let body = serde_json::to_string(&expected_selection).unwrap();

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept display-selection");
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            loop {
                let mut buf = [0u8; 4096];
                let n = match stream.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if req.starts_with("GET /healthz ") {
                    let health = r#"{"status":"ok","service":"fullmag-api"}"#;
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-api-contract-version: 1.0.0\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n{health}",
                        health.len()
                    );
                    stream.write_all(reply.as_bytes()).expect("write healthz");
                    continue;
                }
                *captured_srv.lock().unwrap() = req;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nx-fullmag-api-instance: {instance_id}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).expect("write response");
                break;
            }
        });

        std::env::set_var("FULLMAG_API_AUTH_TOKEN", "session-b-display-secret");
        crate::control_room::pin_verified_api_auth_target_for_test("http", "127.0.0.1", port, instance_id);

        let bound_scope = crate::control_room::live_publisher_scope::LivePublisherScope::from_expected_scope_for_test(Some(
            crate::control_room::live_publisher_scope::ExpectedSessionScope {
                session_id: "session-b".to_string(),
                session_epoch: "session-b@epoch-2".to_string(),
                request_scope_epoch: format!("{instance_id}:5"),
            },
        ));
        let url = format!("http://127.0.0.1:{port}/v1/internal/live/current/display-selection");
        let selection = super::current_live_display_selection_at_url(
            &url,
            Some("session-b"),
            Some(&bound_scope),
        )
        .expect("display selection request should succeed");

        server.join().unwrap();
        assert_eq!(selection.revision, 42);
        let req = captured.lock().unwrap().clone();
        let lower = req.to_ascii_lowercase();
        assert!(
            req.starts_with("GET /v1/internal/live/current/display-selection "),
            "unexpected display-selection request: {req}"
        );
        assert!(
            lower.contains("authorization: bearer session-b-display-secret"),
            "display-selection must include Bearer auth: {req}"
        );
        assert!(
            lower.contains(&format!("x-fullmag-api-instance: {instance_id}")),
            "display-selection must include pinned instance header: {req}"
        );
        assert!(
            lower.contains("x-fullmag-session-scope: session=session-b&"),
            "display-selection must include x-fullmag-session-scope for non-current session-b: {req}"
        );
    }
}

fn refresh_interactive_preview_fields(
    base_problem: &ProblemIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
    request: &fullmag_runner::LivePreviewRequest,
    live_workspace: &LocalLiveWorkspace,
) -> Result<Vec<fullmag_runner::LivePreviewField>> {
    let mut problem = base_problem.clone();
    if let Some(previous_final_magnetization) = continuation_magnetization {
        apply_continuation_initial_state(&mut problem, previous_final_magnetization)?;
    }
    let quantities = fullmag_runner::quantities::field_materialization_quantity_ids();

    let plan = plan_antenna_observation(&problem, live_workspace)?;
    Ok(fullmag_runner::snapshot_planned_problem_vector_fields(
        &problem,
        &plan,
        &quantities,
        request,
    )?)
}

fn snapshot_interactive_preview_payload(
    base_problem: &ProblemIR,
    continuation_magnetization: Option<&[[f64; 3]]>,
    request: &fullmag_runner::LivePreviewRequest,
    live_workspace: &LocalLiveWorkspace,
) -> Result<(
    fullmag_runner::LivePreviewField,
    Vec<fullmag_runner::LivePreviewField>,
    Vec<fullmag_runner::AuxiliaryArtifact>,
)> {
    let mut problem = base_problem.clone();
    if let Some(previous_final_magnetization) = continuation_magnetization {
        apply_continuation_initial_state(&mut problem, previous_final_magnetization)?;
    }
    let quantities = fullmag_runner::quantities::field_materialization_quantity_ids();
    let plan = plan_antenna_observation(&problem, live_workspace)?;
    let preview_field = fullmag_runner::snapshot_planned_problem_preview(&problem, &plan, request)?;
    let materialization_request = full_field_materialization_request(request.clone());
    let batch = fullmag_runner::snapshot_planned_problem_vector_field_batch(
        &problem,
        &plan,
        &quantities,
        &materialization_request,
    )?;
    Ok((preview_field, batch.fields, batch.auxiliary_artifacts))
}

fn spawn_interactive_preview_cache_refresh(
    base_problem: ProblemIR,
    source_state: Arc<Mutex<InteractivePreviewSourceState>>,
    live_workspace: LocalLiveWorkspace,
    request: fullmag_runner::LivePreviewRequest,
    generation: u64,
) {
    std::thread::spawn(move || {
        let continuation_magnetization = source_state
            .lock()
            .map(|state| {
                if supports_idle_preview_cache_refresh(state.status)
                    && state.generation == generation
                {
                    state.continuation_magnetization.clone()
                } else {
                    None
                }
            })
            .unwrap_or(None);

        let Ok(preview_fields) = refresh_interactive_preview_fields(
            &base_problem,
            continuation_magnetization.as_deref(),
            &request,
            &live_workspace,
        ) else {
            return;
        };

        let should_publish = source_state
            .lock()
            .map(|state| {
                supports_idle_preview_cache_refresh(state.status) && state.generation == generation
            })
            .unwrap_or(false);
        if !should_publish {
            return;
        }

        live_workspace.update(|state| {
            replace_cached_preview_fields(state, preview_fields.clone());
        });
    });
}

fn supports_idle_preview_cache_refresh(status: InteractivePreviewStatus) -> bool {
    matches!(
        status,
        InteractivePreviewStatus::AwaitingCommand | InteractivePreviewStatus::Paused
    )
}

#[derive(Debug)]
struct LiveControlWaitConflict(String);

impl std::fmt::Display for LiveControlWaitConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LiveControlWaitConflict {}

fn wait_for_current_live_control(
    after_seq: u64,
    timeout_ms: u64,
    session_id: Option<&str>,
    grid_refresh_command_id: Option<&str>,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Result<Option<SessionCommand>> {
    let url = internal_live_api_url("control/wait");
    wait_for_current_live_control_at_url(
        &url,
        after_seq,
        timeout_ms,
        session_id,
        grid_refresh_command_id,
        publisher_scope,
    )
}

fn wait_for_current_live_control_at_url(
    url: &str,
    after_seq: u64,
    timeout_ms: u64,
    session_id: Option<&str>,
    grid_refresh_command_id: Option<&str>,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Result<Option<SessionCommand>> {
    crate::control_room::ensure_url_transport_security_for_auth(url)?;
    let query = current_live_control_wait_query_parameters(
        after_seq,
        timeout_ms,
        session_id,
        grid_refresh_command_id,
    );
    let request_url = reqwest::Url::parse_with_params(url, &query)
        .context("failed to build current live control wait URL")?
        .to_string();
    let pinned_instance = crate::control_room::pinned_api_auth_instance_for_url(&request_url);
    let mut extra_headers = Vec::new();
    let mut fallback_instance = None;
    if let Some(scope) = publisher_scope {
        if let Some(sid) = session_id {
            if let Some(scope_header) = scope.current_scope_header_for_session(sid)? {
                extra_headers.push((
                    crate::control_room::live_publisher_scope::HEADER_NAME.to_string(),
                    scope_header,
                ));
            }
        }
        if pinned_instance.is_none() && crate::control_room::api_auth_token_from_env().is_none() {
            fallback_instance = scope.current_api_instance_id();
        }
    }
    let request_timeout = Duration::from_millis(timeout_ms.saturating_add(5_000))
        .max(Duration::from_secs(20));
    let response = match crate::control_room::send_verified_api_request(
        "GET",
        &request_url,
        &extra_headers,
        None,
        fallback_instance.as_deref(),
        request_timeout,
        crate::control_room::DEFAULT_MAX_API_RESPONSE_BYTES,
    ) {
        Ok(response) => response,
        Err(_) => {
            // A refused or reset connection returns at once; back off so an
            // unavailable API does not turn the long poll into a busy loop.
            std::thread::sleep(Duration::from_millis(250));
            return Ok(None);
        }
    };

    match response.status {
        204 => Ok(None),
        404 => Ok(None),
        409 => Err(anyhow::Error::new(LiveControlWaitConflict(
            "current live control wait rejected with HTTP 409 Conflict (API instance or session scope mismatch)".to_string(),
        ))),
        status if (200..300).contains(&status) => response
            .json::<SessionCommand>()
            .context("failed to decode current live control command")
            .map(Some),
        status => bail!(
            "current live control wait endpoint returned HTTP {}",
            status
        ),
    }
}

fn is_expected_grid_refresh_command(command: &SessionCommand, command_id: &str) -> bool {
    command.command_id == command_id && command.kind == "fdm_grid_refresh"
}

fn current_live_control_wait_query_parameters(
    after_seq: u64,
    timeout_ms: u64,
    session_id: Option<&str>,
    grid_refresh_command_id: Option<&str>,
) -> Vec<(&'static str, String)> {
    let mut query = vec![
        ("afterSeq", after_seq.to_string()),
        ("timeoutMs", timeout_ms.to_string()),
    ];
    if let Some(session_id) = session_id {
        query.push(("sessionId", session_id.to_string()));
    }
    if let Some(command_id) = grid_refresh_command_id {
        query.push(("gridRefreshCommandId", command_id.to_string()));
    }
    query
}

fn current_live_session_matches(
    owner_session_id: &str,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Option<bool> {
    current_live_session_matches_at_base(&api_base_url(), owner_session_id, publisher_scope)
}

fn current_live_session_matches_at_base(
    api_base: &str,
    owner_session_id: &str,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Option<bool> {
    let url = crate::control_room::session_status_api_url_for_base(api_base, owner_session_id);
    if crate::control_room::ensure_url_transport_security_for_auth(&url).is_err() {
        return None;
    }
    let pinned_instance = crate::control_room::pinned_api_auth_instance_for_url(&url);
    let mut extra_headers = Vec::new();
    let mut fallback_instance = None;
    let mut awaiting_first_snapshot = false;
    if let Some(scope) = publisher_scope {
        // The publisher can bind while this GET is in flight. Judge a 404
        // using the scope sent with the request, never a later snapshot.
        match scope
            .current_scope_header_for_session(owner_session_id)
            .ok()?
        {
            Some(scope_header) => extra_headers.push((
                crate::control_room::live_publisher_scope::HEADER_NAME.to_string(),
                scope_header,
            )),
            None => awaiting_first_snapshot = true,
        }
        if pinned_instance.is_none() && crate::control_room::api_auth_token_from_env().is_none() {
            fallback_instance = scope.current_api_instance_id();
        }
    }
    let response = crate::control_room::send_verified_api_request(
        "GET",
        &url,
        &extra_headers,
        None,
        fallback_instance.as_deref(),
        Duration::from_secs(20),
        crate::control_room::DEFAULT_MAX_API_RESPONSE_BYTES,
    )
    .ok()?;
    match response.status {
        404 if awaiting_first_snapshot => None,
        404 | 409 => Some(false),
        status if (200..300).contains(&status) => {
            let body = response.json::<Value>().ok()?;
            let current_session_id = body
                .get("session")
                .and_then(|session| session.get("session_id"))
                .and_then(Value::as_str)?;
            Some(current_session_id == owner_session_id)
        }
        _ => None,
    }
}

fn current_live_display_selection(
    session_id: Option<&str>,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Result<CurrentDisplaySelection> {
    let url = internal_live_api_url("display-selection");
    current_live_display_selection_at_url(&url, session_id, publisher_scope)
}

fn current_live_display_selection_at_url(
    url: &str,
    session_id: Option<&str>,
    publisher_scope: Option<&crate::control_room::live_publisher_scope::LivePublisherScope>,
) -> Result<CurrentDisplaySelection> {
    crate::control_room::ensure_url_transport_security_for_auth(url)?;
    let pinned_instance = crate::control_room::pinned_api_auth_instance_for_url(url);
    let mut extra_headers = Vec::new();
    let mut fallback_instance = None;
    if let Some(scope) = publisher_scope {
        if let Some(sid) = session_id {
            if let Some(scope_header) = scope.current_scope_header_for_session(sid)? {
                extra_headers.push((
                    crate::control_room::live_publisher_scope::HEADER_NAME.to_string(),
                    scope_header,
                ));
            }
        }
        if pinned_instance.is_none() && crate::control_room::api_auth_token_from_env().is_none() {
            fallback_instance = scope.current_api_instance_id();
        }
    }
    let response = crate::control_room::send_verified_api_request(
        "GET",
        url,
        &extra_headers,
        None,
        fallback_instance.as_deref(),
        Duration::from_secs(20),
        crate::control_room::DEFAULT_MAX_API_RESPONSE_BYTES,
    )
    .context("failed to fetch current live status for display selection")?;
    response
        .error_for_status()
        .context("current live status endpoint returned error")?;
    response
        .json::<CurrentDisplaySelection>()
        .context("failed to decode canonical live display selection")
}

fn upsert_runtime_engine_metadata(metadata: &mut Option<Value>, runtime_engine: Value) {
    match metadata {
        Some(Value::Object(map)) => {
            map.insert("runtime_engine".to_string(), runtime_engine);
        }
        _ => {
            *metadata = Some(json!({
                "runtime_engine": runtime_engine,
            }));
        }
    }
}

fn runtime_engine_metadata_from_provenance(
    provenance: &fullmag_runner::ExecutionProvenance,
) -> Value {
    let (backend_family, engine_id, engine_label, accelerator) =
        match provenance.execution_engine.as_str() {
            "native_fem_gpu" => ("fem", "fem_native_gpu", "GPU FEM", "gpu"),
            "native_fem_cpu" => (
                "fem",
                "fem_cpu_native",
                "CPU FEM (MFEM/libCEED/hypre)",
                "cpu",
            ),
            "fem_cpu_baseline_internal" => (
                "fem",
                "fem_cpu_baseline_internal",
                "CPU FEM Baseline",
                "cpu",
            ),
            "cpu_baseline_fem_eigen" => (
                "fem_eigen",
                "fem_eigen_cpu_baseline",
                "CPU FEM Eigen Baseline",
                "cpu",
            ),
            "cuda_fdm" => ("fdm", "fdm_cuda", "CUDA FDM", "cuda"),
            "cpu_reference_multilayer" => (
                "fdm_multilayer",
                "fdm_multilayer_cpu_reference",
                "CPU FDM Multilayer",
                "cpu",
            ),
            "cuda_assisted_multilayer" | "cuda_native_multilayer_single_grid" => (
                "fdm_multilayer",
                "fdm_multilayer_cuda",
                "CUDA FDM Multilayer",
                "cuda",
            ),
            "cpu_reference" => ("fdm", "fdm_cpu_reference", "CPU FDM", "cpu"),
            other if other.contains("fem") && other.contains("gpu") => {
                ("fem", "fem_native_gpu", "GPU FEM", "gpu")
            }
            other if other.contains("fem") && other.contains("eigen") && other.contains("cpu") => (
                "fem_eigen",
                "fem_eigen_cpu_baseline",
                "CPU FEM Eigen Baseline",
                "cpu",
            ),
            other if other.contains("fem") && other.contains("cpu") => (
                "fem",
                "fem_cpu_native",
                "CPU FEM (MFEM/libCEED/hypre)",
                "cpu",
            ),
            other if other.contains("cuda") => ("fdm", "fdm_cuda", "CUDA FDM", "cuda"),
            _ => ("unknown", "unknown", "Runtime", "unknown"),
        };

    json!({
        "backend_family": backend_family,
        "engine_id": engine_id,
        "engine_label": engine_label,
        "accelerator": accelerator,
        "execution_engine": provenance.execution_engine,
        "precision": provenance.precision,
        "device_name": provenance.device_name,
        "compute_capability": provenance.compute_capability,
        "cuda_driver_version": provenance.cuda_driver_version,
        "cuda_runtime_version": provenance.cuda_runtime_version,
    })
}
