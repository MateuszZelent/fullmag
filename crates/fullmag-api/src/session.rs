//! Session state management: publish, refresh, default state.

use crate::artifacts::collect_artifacts;
use crate::error::ApiError;
use crate::quantities::{build_quantities, extract_fem_mesh_from_metadata};
use crate::router_v2::handlers::data::field_resolution::{
    field_values_hash, field_values_match_current_domain, flatten_json_field_values,
    is_fdm_snapshot, json_field_grid, json_field_matches_current_domain,
    json_field_payload_signature, json_field_value_count, live_magnetization_values_ref,
};
use crate::router_v2::handlers::data::fields::{
    load_fdm_multilayer_airbox_carrier_for_quantity,
};
use crate::router_v2::handlers::data::resolved_spatial_field::{
    authored_multilayer_publication_carrier_identity, full_field_publication_carrier_identity,
    multilayer_native_carrier_fingerprint, resolve_current_spatial_field_metadata, ResolvedSpatialField,
};
use crate::router_v2::handlers::sessions::status::domain_generation_id;
use crate::types::*;
use fullmag_runner::{LivePreviewField, RuntimeStatus};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub(crate) struct FrozenSpinsPreviewRecord {
    pub session_id: String,
    pub scene_revision: u64,
    pub source_state_revision: u64,
    pub fem_topology: bool,
    pub topology_fingerprint: String,
    pub requested_selector: fullmag_ir::SelectionExprIR,
    pub response: crate::schemas::FrozenSpinsPreviewResponse,
    pub frozen_mask: Vec<bool>,
}

const MAX_FROZEN_SPINS_PREVIEWS: usize = 32;

// Large-grid live runs do not need these duplicated spatial carriers in the
// control-plane snapshot while the solver is active. The authoritative
// magnetization and material fields remain in the saved run artifacts; field
// metadata and on-demand data-plane routes are unaffected.
const LARGE_LIVE_FIELD_QUANTITIES: [&str; 6] = [
    "m",
    "mat_ms",
    "mat_aex",
    "mat_alpha",
    "mat_dind",
    "mat_dbulk",
];

fn drop_large_current_field_carriers(current: &mut SessionStateResponse) {
    let has_authored_alpha = crate::live_authored_damping::publication_revision(current).is_some();
    drop_large_live_field_carriers(&mut current.latest_fields, has_authored_alpha);
}

fn drop_large_live_field_carriers(latest_fields: &mut LatestFields, preserve_authored_alpha: bool) {
    for quantity in LARGE_LIVE_FIELD_QUANTITIES {
        if quantity == "mat_alpha" && preserve_authored_alpha {
            continue;
        }
        latest_fields.remove(quantity);
    }
}

#[derive(Debug, Default)]
pub(crate) struct FrozenSpinsPreviewStore {
    records: BTreeMap<String, FrozenSpinsPreviewRecord>,
    insertion_order: VecDeque<String>,
    consumed_activation_tokens: BTreeMap<String, String>,
    consumed_activation_order: VecDeque<String>,
    session_id: Option<String>,
}

impl FrozenSpinsPreviewStore {
    pub(crate) fn retain_session(&mut self, session_id: &str) {
        if self.session_id.as_deref() != Some(session_id) {
            self.records.clear();
            self.insertion_order.clear();
            self.consumed_activation_tokens.clear();
            self.consumed_activation_order.clear();
            self.session_id = Some(session_id.to_string());
        }
    }

    pub(crate) fn get(&self, preview_id: &str) -> Option<&FrozenSpinsPreviewRecord> {
        self.records.get(preview_id)
    }

    #[cfg(test)]
    pub(crate) fn get_mut(&mut self, preview_id: &str) -> Option<&mut FrozenSpinsPreviewRecord> {
        self.records.get_mut(preview_id)
    }

    pub(crate) fn insert(
        &mut self,
        preview_id: String,
        record: FrozenSpinsPreviewRecord,
    ) -> Option<FrozenSpinsPreviewRecord> {
        self.retain_session(&record.session_id);
        if self.records.contains_key(&preview_id) {
            self.insertion_order
                .retain(|existing| existing != &preview_id);
        }
        self.insertion_order.push_back(preview_id.clone());
        let replaced = self.records.insert(preview_id, record);
        while self.records.len() > MAX_FROZEN_SPINS_PREVIEWS {
            if let Some(oldest) = self.insertion_order.pop_front() {
                self.records.remove(&oldest);
            }
        }
        replaced
    }

    pub(crate) fn consume(
        &mut self,
        preview_id: &str,
        activation_candidate_token: &str,
    ) -> Option<FrozenSpinsPreviewRecord> {
        let matches = self
            .records
            .get(preview_id)
            .map(|record| record.response.activation_candidate_token == activation_candidate_token)
            .unwrap_or(false);
        if !matches {
            return None;
        }
        self.insertion_order
            .retain(|existing| existing != preview_id);
        let consumed = self.records.remove(preview_id)?;
        self.consumed_activation_order
            .retain(|existing| existing != preview_id);
        self.consumed_activation_order
            .push_back(preview_id.to_string());
        self.consumed_activation_tokens.insert(
            preview_id.to_string(),
            activation_candidate_token.to_string(),
        );
        while self.consumed_activation_tokens.len() > MAX_FROZEN_SPINS_PREVIEWS {
            if let Some(oldest) = self.consumed_activation_order.pop_front() {
                self.consumed_activation_tokens.remove(&oldest);
            }
        }
        Some(consumed)
    }

    pub(crate) fn activation_token_was_consumed(
        &self,
        preview_id: &str,
        activation_candidate_token: &str,
    ) -> bool {
        self.consumed_activation_tokens
            .get(preview_id)
            .map(String::as_str)
            == Some(activation_candidate_token)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.records.len()
    }
}

#[allow(dead_code)]
pub(crate) async fn current_live_session_id(state: &AppState) -> Result<String, ApiError> {
    let current = state.current_live_state.read().await;
    current
        .as_ref()
        .map(|snapshot| snapshot.session.session_id.clone())
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))
}

pub(crate) fn build_runtime_status_view(status_code: &str) -> RuntimeStatusView {
    let kind = RuntimeStatus::from_status_code(status_code);
    RuntimeStatusView {
        kind,
        code: status_code.to_string(),
        is_busy: kind.is_busy(),
        can_accept_commands: kind.can_accept_commands(),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CommandLedgerRevisions {
    pub commands_revision: u64,
    pub command_completion_revision: u64,
    pub command_queue_revision: u64,
}

pub(crate) fn command_queue_revision_from_parts(
    commands_revision: u64,
    command_completion_revision: u64,
) -> u64 {
    command_completion_revision.saturating_add(commands_revision)
}

pub(crate) fn command_ledger_revisions(
    ledger: &VecDeque<TrackedCommandRecord>,
    durable_journal_revision: u64,
) -> CommandLedgerRevisions {
    if durable_journal_revision > 0 {
        return CommandLedgerRevisions {
            commands_revision: durable_journal_revision,
            command_completion_revision: durable_journal_revision,
            command_queue_revision: durable_journal_revision,
        };
    }
    let commands_revision = ledger.len() as u64;
    let command_completion_revision = ledger
        .iter()
        .filter_map(|record| record.completed_at_unix_ms)
        .filter_map(|value| u64::try_from(value).ok())
        .max()
        .unwrap_or_else(|| ledger.back().map(|record| record.command.seq).unwrap_or(0));
    CommandLedgerRevisions {
        commands_revision,
        command_completion_revision,
        command_queue_revision: command_queue_revision_from_parts(
            commands_revision,
            command_completion_revision,
        ),
    }
}

pub(crate) fn effective_runtime_status_code(snapshot: &SessionStateResponse) -> String {
    // Older CLI publishers may retain their bootstrap solver status after a
    // terminal preparation failure. Reconcile that precise stale state from
    // the authoritative preparation resource without masking a running stage.
    if snapshot.stage_execution.is_none()
        && snapshot.simulation_preparation.as_ref().is_some_and(|preparation| preparation.status == "failed")
        && (matches!(snapshot.session.status.as_str(), "bootstrapping" | "materializing_script" | "failed")
            || snapshot.live_state.as_ref().is_some_and(|live|
                matches!(live.status.as_str(), "bootstrapping" | "materializing_script"))) {
        return "failed".to_string();
    }
    if matches!(snapshot.session.status.as_str(), "waiting_for_compute" | "closing" | "closed") {
        return snapshot.session.status.clone();
    }

    if let Some(stage_execution) = snapshot.stage_execution.as_ref() {
        let stage_status = stage_execution.runtime_state.as_str();
        if snapshot.session.status == "awaiting_command"
            && matches!(stage_status, "completed" | "failed" | "cancelled")
            && snapshot.run.as_ref().is_some_and(|run| {
                matches!(run.status.as_str(), "completed" | "failed" | "cancelled")
            })
        {
            // The completed stage remains visible with its original status.
            return snapshot.session.status.clone();
        }
        return stage_status.to_string();
    }

    snapshot
        .live_state
        .as_ref()
        .map(|state| state.status.clone())
        .unwrap_or_else(|| snapshot.session.status.clone())
}

pub(crate) fn refresh_runtime_status(snapshot: &mut SessionStateResponse) {
    snapshot.runtime_status = build_runtime_status_view(&effective_runtime_status_code(snapshot));
}

pub(crate) fn reconcile_command_ledger_from_stage_execution(
    ledger: &mut VecDeque<TrackedCommandRecord>,
    snapshot: &SessionStateResponse,
    completed_at_unix_ms: u128,
) -> bool {
    let Some(stage_execution) = snapshot.stage_execution.as_ref() else {
        return false;
    };

    let mut changed = false;
    for stage in &stage_execution.stages {
        let Some(command_id) = stage.command_id.as_deref() else {
            continue;
        };
        let Some(record) = ledger
            .iter_mut()
            .find(|record| record.command.command_id == command_id)
        else {
            continue;
        };
        changed |= reconcile_command_record_from_stage(record, stage, completed_at_unix_ms);
    }
    changed
}

/// Map an accepted-runtime run/session status to the public runtime lifecycle.
/// `waiting_for_solve` is the durable run-level gate; its public lifecycle is
/// `awaiting_command`, matching the current-live session status projection.
pub(crate) fn accepted_runtime_lifecycle_state(status: &str) -> RuntimeLifecycleState {
    match status {
        "waiting_for_solve" | "awaiting_command" => RuntimeLifecycleState::AwaitingCommand,
        "waiting_for_compute" => RuntimeLifecycleState::WaitingForCompute,
        "running" => RuntimeLifecycleState::Running,
        "stopping" | "breaking" => RuntimeLifecycleState::Breaking,
        "completed" | "succeeded" => RuntimeLifecycleState::Completed,
        "failed" => RuntimeLifecycleState::Failed,
        "cancelled" | "stopped" => RuntimeLifecycleState::Cancelled,
        _ => RuntimeLifecycleState::Unknown,
    }
}

/// One accepted Study stage record with only the identity and lifecycle that
/// the durable accepted catalogs actually establish. Progress, metric and stop
/// reason remain empty unless a producer publishes them.
pub(crate) fn accepted_stage_record(
    stage_id: &str,
    kind: Option<String>,
    status: StageLifecycleState,
) -> StageExecutionRecord {
    StageExecutionRecord {
        stage_id: Some(stage_id.to_string()),
        authored_stage_id: None,
        antenna_solve_stage_id: None,
        antenna_progress: None,
        kind,
        status,
        // Accepted stages are not linked to a journal command: the whole-run
        // command is completed from the durable run status, never from the
        // first finished stage.
        command_id: None,
        mesh_generation_id: None,
        mesh_topology_fingerprint: None,
        mesh_revision: None,
        started_at_unix_ms: None,
        applied_step: None,
        completed_step: None,
        applied_time_seconds: None,
        segment_id: None,
        completed_at_unix_ms: None,
        reason: None,
        converged: false,
        artifact_refs: Vec::new(),
        checkpoint_ref: None,
        loaded_state_ref: None,
        resume_from_checkpoint_ref: None,
        state_transition: None,
        state_transition_kind: None,
        state_transition_reason: None,
        state_transfer_operator_kind: None,
        state_transition_ui_presentation: None,
        metric: None,
        metric_name: None,
        metric_value: None,
        threshold: None,
        progress_percent: None,
        progress_label: None,
        progress_detail: None,
        last_progress_unix_ms: None,
        current_field_m_t: None,
        current_point_index: None,
        current_settle_step_index: None,
        current_settle_step_kind: None,
        current_settle_step_method: None,
        parallel_execution: None,
    }
}

/// Build the stage-execution read model from accepted stage records. A
/// terminal runtime never reports an active stage.
pub(crate) fn accepted_stage_execution_state(
    stages: Vec<StageExecutionRecord>,
    runtime_state: RuntimeLifecycleState,
) -> StageExecutionState {
    let terminal = matches!(
        runtime_state,
        RuntimeLifecycleState::Completed
            | RuntimeLifecycleState::Failed
            | RuntimeLifecycleState::Cancelled
    );
    let active_stage_index = (!terminal)
        .then(|| {
            stages
                .iter()
                .position(|stage| stage.status == StageLifecycleState::Running)
        })
        .flatten();
    StageExecutionState {
        total_stages: stages.len(),
        completed_stage_indexes: stages
            .iter()
            .enumerate()
            .filter(|(_, stage)| {
                matches!(
                    stage.status,
                    StageLifecycleState::Completed | StageLifecycleState::Skipped
                )
            })
            .map(|(index, _)| index)
            .collect(),
        stage_statuses: stages.iter().map(|stage| stage.status).collect(),
        active_stage_kind: active_stage_index.and_then(|index| stages[index].kind.clone()),
        active_stage_index,
        stages,
        runtime_state,
    }
}

/// Initial accepted stage list for a newly bound accepted run: every planned
/// step is pending until the projector reads the durable task catalog.
pub(crate) fn accepted_initial_stage_execution(
    step_ids: &[String],
    status: &str,
) -> StageExecutionState {
    accepted_stage_execution_state(
        step_ids
            .iter()
            .map(|step_id| accepted_stage_record(step_id, None, StageLifecycleState::Pending))
            .collect(),
        accepted_runtime_lifecycle_state(status),
    )
}

/// Replace the current stage-execution read model and bump its resource
/// revision only when the published content changed.
pub(crate) fn replace_current_live_stage_execution(
    current: &mut SessionStateResponse,
    next: StageExecutionState,
) -> bool {
    let changed = stage_execution_changed(current.stage_execution.as_ref(), Some(&next));
    current.stage_execution = Some(next);
    if changed {
        bump_stage_execution_revision(current);
    }
    changed
}

/// Drop a stage-execution read model that belongs to a replaced run.
pub(crate) fn clear_current_live_stage_execution(current: &mut SessionStateResponse) -> bool {
    if current.stage_execution.take().is_none() {
        return false;
    }
    bump_stage_execution_revision(current);
    true
}

/// Move an existing accepted stage-execution read model to a new runtime
/// lifecycle, for example when an accepted Stop or Compute release is
/// journaled before the projector observes the durable catalog change.
pub(crate) fn set_current_live_stage_runtime_state(
    current: &mut SessionStateResponse,
    runtime_state: RuntimeLifecycleState,
) -> bool {
    let Some(existing) = current.stage_execution.as_ref() else {
        return false;
    };
    if existing.runtime_state == runtime_state {
        return false;
    }
    let stages = existing.stages.clone();
    replace_current_live_stage_execution(
        current,
        accepted_stage_execution_state(stages, runtime_state),
    )
}

pub(crate) fn reconcile_dispatched_command_ledger_from_snapshot(
    ledger: &mut VecDeque<TrackedCommandRecord>,
    snapshot: &SessionStateResponse,
    completed_at_unix_ms: u128,
) -> bool {
    let mut changed = false;
    for record in ledger.iter_mut() {
        if record.status != CommandLifecycleState::Dispatched || record.completion_status.is_some()
        {
            continue;
        }

        let Some(completion_status) = infer_dispatched_command_completion(record, snapshot) else {
            continue;
        };

        if matches!(record.command.kind.as_str(), "remesh" | "fdm_grid_refresh") {
            record.error = snapshot.mesh_workspace.as_ref().and_then(|workspace| {
                fullmag_session::mesh_operation::mesh_command_outcome(
                    workspace,
                    &record.command.command_id,
                )
                .and_then(|outcome| outcome.error)
            });
        }

        changed |= set_command_lifecycle(
            record,
            command_lifecycle_for_completion(completion_status),
            Some(completion_status),
            Some(completed_at_unix_ms),
        );
    }
    changed
}

fn infer_dispatched_command_completion(
    record: &TrackedCommandRecord,
    snapshot: &SessionStateResponse,
) -> Option<CommandCompletionState> {
    match record.command.kind.as_str() {
        "compute_fields" if command_has_terminal_log(record, snapshot, "Compute fields failed") => {
            Some(CommandCompletionState::Failed)
        }
        "compute_fields"
            if command_has_terminal_log(record, snapshot, "Field snapshots computed")
                && command_readiness_matches_requirements(record, snapshot)
                    .ok()
                    .is_some_and(|ready| ready) =>
        {
            Some(CommandCompletionState::Completed)
        }
        "compute_energies"
            if command_has_terminal_log(record, snapshot, "Compute energies failed") =>
        {
            Some(CommandCompletionState::Failed)
        }
        "compute_energies"
            if command_has_terminal_log(record, snapshot, "Energies computed") =>
        {
            Some(CommandCompletionState::Completed)
        }
        "set_solver_profile"
            if command_has_terminal_log(record, snapshot, "Solver profiler command rejected") =>
        {
            Some(CommandCompletionState::Failed)
        }
        "set_solver_profile" if solver_profile_command_applied(record, snapshot) => {
            Some(CommandCompletionState::Completed)
        }
        "remesh" | "fdm_grid_refresh" => remesh_command_completion(record, snapshot),
        "load_state"
            if command_has_terminal_log(record, snapshot, "Failed to load workspace state") =>
        {
            Some(CommandCompletionState::Failed)
        }
        "load_state"
            if command_has_terminal_log(record, snapshot, "Loaded workspace state from") =>
        {
            Some(CommandCompletionState::Completed)
        }
        "pause" if snapshot_runtime_is(snapshot, RuntimeLifecycleState::Paused) => {
            Some(CommandCompletionState::Completed)
        }
        "resume" if snapshot_runtime_resumed(snapshot) => Some(CommandCompletionState::Completed),
        "skip" if snapshot_has_skipped_stage(snapshot) || snapshot_runtime_is_idle(snapshot) => {
            Some(CommandCompletionState::Completed)
        }
        "stop" if snapshot_runtime_is_terminal_or_idle(snapshot) => {
            Some(CommandCompletionState::Completed)
        }
        "close" if snapshot_runtime_is(snapshot, RuntimeLifecycleState::Completed) => {
            Some(CommandCompletionState::Completed)
        }
        "run" | "relax" | "solve" if snapshot_runtime_is_terminal_or_idle(snapshot) => {
            if snapshot_runtime_is(snapshot, RuntimeLifecycleState::Failed)
                || command_has_terminal_log(record, snapshot, "failed")
                || command_has_terminal_log(record, snapshot, "Error")
            {
                Some(CommandCompletionState::Failed)
            } else if snapshot_runtime_is(snapshot, RuntimeLifecycleState::Cancelled)
                || command_has_terminal_log(record, snapshot, "cancelled")
            {
                Some(CommandCompletionState::Cancelled)
            } else {
                Some(CommandCompletionState::Completed)
            }
        }
        _ => None,
    }
}

fn command_lifecycle_for_completion(
    completion_status: CommandCompletionState,
) -> CommandLifecycleState {
    match completion_status {
        CommandCompletionState::Failed => CommandLifecycleState::Failed,
        CommandCompletionState::Rejected => CommandLifecycleState::Rejected,
        _ => CommandLifecycleState::Completed,
    }
}

fn command_has_terminal_log(
    record: &TrackedCommandRecord,
    snapshot: &SessionStateResponse,
    marker: &str,
) -> bool {
    let min_timestamp = record
        .dispatched_at_unix_ms
        .unwrap_or(record.command.created_at_unix_ms);
    let requires_command_id = matches!(
        record.command.kind.as_str(),
        "compute_fields" | "compute_energies" | "load_state"
    );
    snapshot
        .engine_log
        .iter()
        .any(|entry| {
            entry.timestamp_unix_ms >= min_timestamp
                && entry.message.contains(marker)
                && entry.command_id.as_deref().map_or(
                    !requires_command_id,
                    |command_id| command_id == record.command.command_id.as_str(),
                )
        })
}

pub(crate) fn command_readiness_matches_requirements(
    record: &TrackedCommandRecord,
    snapshot: &SessionStateResponse,
) -> Result<bool, String> {
    if record.command.kind != "compute_fields" {
        return Ok(true);
    }
    let requirements = &record.command.field_materialization_requirements;
    if requirements.is_empty() {
        return Ok(false);
    }
    let current_generation = domain_generation_id(snapshot);
    for requirement in requirements {
        if requirement.generation_id != current_generation {
            return Ok(false);
        }
        if requirement.quantity_ids.is_empty() {
            return Err(format!(
                "field materialization requirement for scope '{}' has no quantities",
                requirement.scope_kind
            ));
        }
        for quantity_id in &requirement.quantity_ids {
            let quantity = fullmag_quantities::quantity_spec(quantity_id)
                .ok_or_else(|| format!("unknown materialization quantity '{quantity_id}'"))?;
            if let Some(status) = relevant_field_materialization_status(snapshot, quantity_id) {
                if status.state != fullmag_runner::LiveFieldMaterializationState::Complete {
                    return Ok(false);
                }
            }

            match requirement.scope_kind.as_str() {
                "full" => {
                    if requirement.scope_id.is_some() || requirement.carrier_fingerprint.is_some() {
                        return Err(
                            "full-domain materialization requirement has an invalid scope identity"
                                .to_string(),
                        );
                    }
                    let resolved = resolve_current_spatial_field_metadata(
                        snapshot,
                        quantity_id,
                        quantity.n_comp as usize,
                    )
                    .map_err(|error| error.to_string())?;
                    let Some(resolved) = resolved else {
                        return Ok(false);
                    };
                    if !field_generation_matches_snapshot(&resolved, snapshot) {
                        return Ok(false);
                    }
                }
                "airbox" => {
                    if requirement.scope_id.as_deref() != Some("airbox") {
                        return Err(
                            "Airbox materialization requirement has an invalid scope identity"
                                .to_string(),
                        );
                    }
                    let Some(carrier) = load_fdm_multilayer_airbox_carrier_for_quantity(
                        snapshot,
                        quantity_id,
                    )
                        .map_err(|error| format!("Airbox carrier resolution failed: {error}"))?
                    else {
                        return Ok(false);
                    };
                    if carrier.sample_count == 0
                        || !carrier.published_quantities.contains(quantity_id)
                        || carrier.unavailable_quantities.contains_key(quantity_id)
                    {
                        return Ok(false);
                    }
                    if requirement
                        .carrier_fingerprint
                        .as_deref()
                        .is_some_and(|expected| expected != carrier.carrier_fingerprint)
                    {
                        return Ok(false);
                    }
                }
                other => {
                    return Err(format!("unsupported field materialization scope '{other}'"));
                }
            }
        }
    }
    Ok(true)
}

fn field_generation_matches_snapshot(
    field: &ResolvedSpatialField<'_>,
    snapshot: &SessionStateResponse,
) -> bool {
    let Some(actual) = field.field_generation.as_deref() else {
        return true;
    };
    let Some(expected) = snapshot.accepted_terminal_field_generation.as_ref() else {
        return true;
    };
    actual == format!("{}:{}", expected.run_id, expected.sequence)
}

fn solver_profile_command_applied(
    record: &TrackedCommandRecord,
    snapshot: &SessionStateResponse,
) -> bool {
    if !command_has_terminal_log(record, snapshot, "Solver profiler ") {
        return false;
    }

    let Some(profile) = record.command.profile.clone() else {
        return false;
    };
    let Ok(requested) = serde_json::from_value::<fullmag_runner::SolverProfileConfig>(profile)
        .map(fullmag_runner::SolverProfileConfig::normalized)
    else {
        return false;
    };
    let actual = &snapshot.solver_profile.config;
    snapshot.solver_profile.revision > 0
        && actual.enabled == requested.enabled
        && actual.sample_every == requested.sample_every
        && actual.sample_interval_wall_ms == requested.sample_interval_wall_ms
        && actual.max_samples == requested.max_samples
        && actual.emit_engine_log == requested.emit_engine_log
        && actual.persist_artifact == requested.persist_artifact
}

fn remesh_command_completion(
    record: &TrackedCommandRecord,
    snapshot: &SessionStateResponse,
) -> Option<CommandCompletionState> {
    use fullmag_session::mesh_operation::{mesh_command_outcome, MeshCommandStatus};
    let outcome = mesh_command_outcome(
        snapshot.mesh_workspace.as_ref()?,
        &record.command.command_id,
    )?;
    Some(match outcome.status {
        MeshCommandStatus::Completed => CommandCompletionState::Completed,
        MeshCommandStatus::Failed => CommandCompletionState::Failed,
        MeshCommandStatus::Rejected => CommandCompletionState::Rejected,
    })
}

fn snapshot_runtime_is(snapshot: &SessionStateResponse, expected: RuntimeLifecycleState) -> bool {
    snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|stage_execution| stage_execution.runtime_state == expected)
        || effective_runtime_status_code(snapshot) == expected.as_str()
}

fn snapshot_runtime_resumed(snapshot: &SessionStateResponse) -> bool {
    if snapshot_runtime_is(snapshot, RuntimeLifecycleState::Paused) {
        return false;
    }

    snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|stage_execution| {
            matches!(
                stage_execution.runtime_state,
                RuntimeLifecycleState::Running
                    | RuntimeLifecycleState::AwaitingCommand
                    | RuntimeLifecycleState::Completed
            )
        })
        || matches!(
            effective_runtime_status_code(snapshot).as_str(),
            "running" | "awaiting_command" | "completed"
        )
}

fn snapshot_has_skipped_stage(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|stage_execution| {
            stage_execution
                .stages
                .iter()
                .any(|stage| stage.status == StageLifecycleState::Skipped)
        })
}

fn snapshot_runtime_is_idle(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|stage_execution| {
            stage_execution.runtime_state == RuntimeLifecycleState::AwaitingCommand
                && stage_execution.active_stage_index.is_none()
        })
        || effective_runtime_status_code(snapshot)
            == RuntimeLifecycleState::AwaitingCommand.as_str()
}

fn snapshot_runtime_is_terminal_or_idle(snapshot: &SessionStateResponse) -> bool {
    snapshot
        .stage_execution
        .as_ref()
        .is_some_and(|stage_execution| {
            matches!(
                stage_execution.runtime_state,
                RuntimeLifecycleState::AwaitingCommand
                    | RuntimeLifecycleState::Completed
                    | RuntimeLifecycleState::Cancelled
                    | RuntimeLifecycleState::Failed
            ) && stage_execution.active_stage_index.is_none()
        })
        || matches!(
            effective_runtime_status_code(snapshot).as_str(),
            "awaiting_command" | "completed" | "cancelled" | "failed"
        )
}

fn reconcile_command_record_from_stage(
    record: &mut TrackedCommandRecord,
    stage: &StageExecutionRecord,
    completed_at_unix_ms: u128,
) -> bool {
    if matches!(
        record.status,
        CommandLifecycleState::Completed
            | CommandLifecycleState::Rejected
            | CommandLifecycleState::Failed
    ) {
        return false;
    }

    match stage.status {
        StageLifecycleState::Running | StageLifecycleState::Paused => {
            set_command_lifecycle(record, CommandLifecycleState::Running, None, None)
        }
        StageLifecycleState::Completed | StageLifecycleState::Skipped => set_command_lifecycle(
            record,
            CommandLifecycleState::Completed,
            Some(CommandCompletionState::Completed),
            Some(
                stage
                    .completed_at_unix_ms
                    .map(u128::from)
                    .unwrap_or(completed_at_unix_ms),
            ),
        ),
        StageLifecycleState::Cancelled | StageLifecycleState::Stopped => set_command_lifecycle(
            record,
            CommandLifecycleState::Completed,
            Some(CommandCompletionState::Cancelled),
            Some(
                stage
                    .completed_at_unix_ms
                    .map(u128::from)
                    .unwrap_or(completed_at_unix_ms),
            ),
        ),
        StageLifecycleState::Failed => set_command_lifecycle(
            record,
            CommandLifecycleState::Failed,
            Some(CommandCompletionState::Failed),
            Some(
                stage
                    .completed_at_unix_ms
                    .map(u128::from)
                    .unwrap_or(completed_at_unix_ms),
            ),
        ),
        StageLifecycleState::Pending | StageLifecycleState::Unknown => false,
    }
}

fn set_command_lifecycle(
    record: &mut TrackedCommandRecord,
    status: CommandLifecycleState,
    completion_status: Option<CommandCompletionState>,
    completed_at_unix_ms: Option<u128>,
) -> bool {
    let mut changed = false;
    if record.status != status {
        record.status = status;
        changed = true;
    }
    if record.completion_status != completion_status {
        record.completion_status = completion_status;
        changed = true;
    }
    if completed_at_unix_ms.is_some() && record.completed_at_unix_ms != completed_at_unix_ms {
        record.completed_at_unix_ms = completed_at_unix_ms;
        changed = true;
    }
    changed
}

fn merge_stage_execution_linkage(
    existing: Option<&StageExecutionState>,
    incoming: &mut StageExecutionState,
) {
    let Some(existing) = existing else {
        return;
    };

    for (index, incoming_record) in incoming.stages.iter_mut().enumerate() {
        let Some(existing_record) = existing.stages.get(index) else {
            continue;
        };
        let same_command = incoming_record.command_id.is_some()
            && incoming_record.command_id == existing_record.command_id;
        if !same_command {
            continue;
        }
        merge_stage_record_linkage(existing_record, incoming_record);
    }
}

fn merge_stage_record_linkage(
    existing: &StageExecutionRecord,
    incoming: &mut StageExecutionRecord,
) {
    if incoming.mesh_generation_id.is_none() {
        incoming.mesh_generation_id = existing.mesh_generation_id.clone();
    }
    if incoming.mesh_topology_fingerprint.is_none() {
        incoming.mesh_topology_fingerprint = existing.mesh_topology_fingerprint.clone();
    }
    if incoming.mesh_revision.is_none() {
        incoming.mesh_revision = existing.mesh_revision;
    }
    for artifact_ref in &existing.artifact_refs {
        if !incoming
            .artifact_refs
            .iter()
            .any(|incoming_ref| incoming_ref == artifact_ref)
        {
            incoming.artifact_refs.push(artifact_ref.clone());
        }
    }
    if incoming.checkpoint_ref.is_none() {
        incoming.checkpoint_ref = existing.checkpoint_ref.clone();
    }
    if incoming.loaded_state_ref.is_none() {
        incoming.loaded_state_ref = existing.loaded_state_ref.clone();
    }
    if incoming.resume_from_checkpoint_ref.is_none() {
        incoming.resume_from_checkpoint_ref = existing.resume_from_checkpoint_ref.clone();
    }
    if incoming.state_transition.is_none() {
        incoming.state_transition = existing.state_transition.clone();
    }
    if incoming.state_transition_kind.is_none() {
        incoming.state_transition_kind = existing.state_transition_kind.clone();
    }
    if incoming.state_transition_reason.is_none() {
        incoming.state_transition_reason = existing.state_transition_reason.clone();
    }
    if incoming.state_transfer_operator_kind.is_none() {
        incoming.state_transfer_operator_kind = existing.state_transfer_operator_kind.clone();
    }
    if incoming.state_transition_ui_presentation.is_none() {
        incoming.state_transition_ui_presentation =
            existing.state_transition_ui_presentation.clone();
    }
    if incoming.progress_percent.is_none() {
        incoming.progress_percent = existing.progress_percent;
    }
    if incoming.progress_label.is_none() {
        incoming.progress_label = existing.progress_label.clone();
    }
    if incoming.progress_detail.is_none() {
        incoming.progress_detail = existing.progress_detail.clone();
    }
    if incoming.last_progress_unix_ms.is_none() {
        incoming.last_progress_unix_ms = existing.last_progress_unix_ms;
    }
    if incoming.current_settle_step_method.is_none() {
        incoming.current_settle_step_method = existing.current_settle_step_method.clone();
    }
}

fn next_revision(current: u64) -> u64 {
    current.wrapping_add(1).max(1)
}

fn bump_mesh_revision(current: &mut SessionStateResponse) {
    current.mesh_revision = next_revision(current.mesh_revision);
}

fn bump_mesh_build_revision(current: &mut SessionStateResponse) {
    current.mesh_build_revision = next_revision(current.mesh_build_revision);
}

fn bump_field_catalog_revision(current: &mut SessionStateResponse) {
    current.field_catalog_revision = next_revision(current.field_catalog_revision);
}

fn bump_stage_execution_revision(current: &mut SessionStateResponse) {
    current.stage_execution_revision = next_revision(current.stage_execution_revision);
}

fn field_payload_revision(value: &Value) -> Option<u64> {
    value
        .get("field_revision")
        .and_then(Value::as_u64)
        .or_else(|| value.get("revision").and_then(Value::as_u64))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FieldSourcePrecedence {
    pub(crate) source_step: u64,
    pub(crate) source_revision: u64,
    pub(crate) source_time_seconds: Option<f64>,
    pub(crate) materialized_at_unix_ms: u64,
}

impl FieldSourcePrecedence {
    fn scientific_cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.source_step
            .cmp(&other.source_step)
            .then_with(|| self.source_revision.cmp(&other.source_revision))
            .then_with(
                || match (self.source_time_seconds, other.source_time_seconds) {
                    (Some(left), Some(right)) => left.total_cmp(&right),
                    (Some(_), None) => std::cmp::Ordering::Greater,
                    (None, Some(_)) => std::cmp::Ordering::Less,
                    (None, None) => std::cmp::Ordering::Equal,
                },
            )
    }

    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.scientific_cmp(other).then_with(|| {
            self.materialized_at_unix_ms
                .cmp(&other.materialized_at_unix_ms)
        })
    }
}

pub(crate) fn latest_field_source_precedence(
    snapshot: &SessionStateResponse,
    value: &Value,
) -> FieldSourcePrecedence {
    FieldSourcePrecedence {
        source_step: value
            .get("source_step")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        source_revision: value
            .get("source_revision")
            .and_then(Value::as_u64)
            .or_else(|| field_payload_revision(value))
            .unwrap_or(0),
        source_time_seconds: valid_source_time(
            value.get("source_time_seconds").and_then(Value::as_f64),
        ),
        materialized_at_unix_ms: value
            .get("materialized_at_unix_ms")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| {
                snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64)
                    .unwrap_or(0)
            }),
    }
}

pub(crate) fn preview_field_source_precedence(field: &LivePreviewField) -> FieldSourcePrecedence {
    FieldSourcePrecedence {
        source_step: field.source_step,
        source_revision: field.source_revision,
        source_time_seconds: valid_source_time(field.source_time_seconds),
        materialized_at_unix_ms: field.materialized_at_unix_ms,
    }
}

fn valid_source_time(source_time_seconds: Option<f64>) -> Option<f64> {
    source_time_seconds.filter(|time| time.is_finite() && *time >= 0.0)
}

pub(crate) fn preview_cache_precedes_latest(
    snapshot: &SessionStateResponse,
    quantity: &str,
) -> bool {
    let Some(preview) = snapshot.preview_cache.get(quantity) else {
        return false;
    };
    let Some(latest) = snapshot.latest_fields.get(quantity) else {
        return true;
    };
    // A preview that was explicitly downscaled is a visualization carrier,
    // not a replacement for a complete latest field.  Its source provenance
    // may be newer because the preview was materialized after the full field;
    // comparing revisions alone would therefore hide the higher-fidelity
    // payload.  Only apply this guard when the latest payload publishes the
    // original grid cardinality promised by the preview metadata.
    if preview.auto_downscaled {
        let original_point_count = preview
            .original_grid
            .into_iter()
            .try_fold(1usize, |count, axis| {
                usize::try_from(axis).ok()?.checked_mul(count)
            });
        let latest_point_count = latest
            .get("layout")
            .and_then(|layout| layout.get("grid_cells"))
            .and_then(|grid| grid.as_array())
            .and_then(|grid| {
                grid.iter().try_fold(1usize, |count, axis| {
                    axis.as_u64()
                        .and_then(|axis| usize::try_from(axis).ok())
                        .and_then(|axis| count.checked_mul(axis))
                })
            });
        if original_point_count
            .zip(latest_point_count)
            .is_some_and(|(original, latest)| latest >= original)
        {
            return false;
        }
    }
    // The preview cache is the explicit materialized-field channel. A genuinely
    // newer source generation wins first. Within one generation, complete
    // scientific-time provenance precedes wall-clock materialization time.
    // An exact tie keeps preview-cache authority.
    match preview_field_source_precedence(preview)
        .cmp(&latest_field_source_precedence(snapshot, latest))
    {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => true,
    }
}

fn bump_field_sample_revision(
    current: &mut SessionStateResponse,
    quantity: &str,
    baseline_revision: Option<u64>,
) {
    let entry = current
        .field_quantity_revisions
        .entry(quantity.to_string())
        .or_insert(0);
    let baseline_revision = baseline_revision.unwrap_or(0);
    if *entry == 0 {
        *entry = baseline_revision.max(1);
    } else if baseline_revision > *entry {
        *entry = baseline_revision;
    } else {
        *entry = next_revision(*entry);
    }
    if current.field_samples_revision == 0 {
        current.field_samples_revision = (*entry).max(1);
    } else {
        current.field_samples_revision = next_revision(current.field_samples_revision.max(*entry));
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ResolvedCurrentFieldSource<'a> {
    Latest(&'a Value),
    Preview(&'a LivePreviewField),
    LegacyLiveMagnetization { values: &'a [f64], grid: [u32; 3] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffectiveFieldSourceKind {
    Latest,
    Preview,
    LegacyLiveMagnetization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EffectiveFieldSource {
    kind: EffectiveFieldSourceKind,
    source_step: Option<u64>,
    source_time_seconds_bits: Option<u64>,
    source_revision: Option<u64>,
    materialized_at_unix_ms: Option<u64>,
    baseline_revision: Option<u64>,
    config_revision: Option<u64>,
    value_count: usize,
    grid: [u32; 3],
    payload_hash: u64,
    authored_frame_hash: Option<u64>,
}

impl EffectiveFieldSource {
    fn baseline_revision(&self) -> Option<u64> {
        self.baseline_revision
    }
}

fn latest_field_has_explicit_provenance(value: &Value) -> bool {
    [
        "source_step",
        "source_revision",
        "materialized_at_unix_ms",
        "field_revision",
        "revision",
    ]
    .iter()
    .any(|key| value.get(*key).and_then(Value::as_u64).is_some())
}

pub(crate) fn resolved_current_field_source<'a>(
    snapshot: &'a SessionStateResponse,
    quantity: &str,
    n_comp: usize,
) -> Option<ResolvedCurrentFieldSource<'a>> {
    let latest = snapshot
        .latest_fields
        .get(quantity)
        .filter(|value| {
            latest_field_source_is_qualified(snapshot, quantity, value)
                && json_field_matches_current_domain(snapshot, quantity, n_comp, value)
        });
    if crate::live_authored_initial_state::current_publication(snapshot).is_some() {
        // The prepared carrier is the selected view. A legacy solver clock
        // or an older cached field must not replace it.
        return latest.map(ResolvedCurrentFieldSource::Latest);
    }
    let preview = snapshot.preview_cache.get(quantity).filter(|field| {
        preview_field_source_is_qualified(snapshot, field)
            && field_values_match_current_domain(snapshot, quantity, n_comp, &field.vector_field_values)
    });
    let cached_source = match (latest, preview) {
        (Some(_), Some(field)) if preview_cache_precedes_latest(snapshot, quantity) => {
            Some(ResolvedCurrentFieldSource::Preview(field))
        }
        (Some(value), _) => Some(ResolvedCurrentFieldSource::Latest(value)),
        (None, Some(field)) => Some(ResolvedCurrentFieldSource::Preview(field)),
        (None, None) => None,
    };

    if quantity != "m" {
        return cached_source;
    }
    let Some((values, grid, live_step)) = qualified_live_magnetization(snapshot) else {
        return cached_source;
    };
    let cached_source_step = cached_source.and_then(|source| match source {
        ResolvedCurrentFieldSource::Latest(value) => {
            latest_field_source_step(snapshot, quantity, value)
        }
        ResolvedCurrentFieldSource::Preview(field) => Some(field.source_step),
        ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. } => None,
    });
    let cached_source_preserves_precedence = match cached_source {
        Some(ResolvedCurrentFieldSource::Preview(_)) => {
            cached_source_step.is_none_or(|cached_step| cached_step >= live_step)
        }
        Some(ResolvedCurrentFieldSource::Latest(value)) => cached_source_step
            .map(|cached_step| cached_step >= live_step)
            .unwrap_or_else(|| latest_field_has_explicit_provenance(value)),
        Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. }) | None => false,
    };
    if cached_source_preserves_precedence {
        return cached_source;
    }
    Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { values, grid })
}

fn latest_field_source_step(
    snapshot: &SessionStateResponse,
    quantity: &str,
    value: &Value,
) -> Option<u64> {
    value
        .get("source_step")
        .and_then(Value::as_u64)
        .or_else(|| {
            value
                .get("observation_frame")
                .and_then(|frame| frame.get("source_step"))
                .and_then(Value::as_u64)
        })
        .or_else(|| {
            snapshot
                .preview_cache
                .accepted_latest_source_frame(quantity)
                .map(|frame| frame.source_step)
        })
}

pub(crate) fn qualified_live_magnetization(
    snapshot: &SessionStateResponse,
) -> Option<(&[f64], [u32; 3], u64)> {
    if crate::live_authored_initial_state::current_publication(snapshot).is_some() {
        return None;
    }
    let state = snapshot.live_state.as_ref()?;
    let step = &state.latest_step;
    if !step.is_physical_observation() || !step.time.is_finite() || step.time < 0.0 {
        return None;
    }
    if !is_fdm_snapshot(snapshot)
        && snapshot
            .fem_mesh
            .as_ref()
            .and_then(|mesh| mesh.generation_id.as_deref())
            .is_some_and(|mesh_generation_id| {
                step.fem_mesh_generation_id
                    .as_deref()
                    .is_some_and(|source_generation_id| {
                        source_generation_id != mesh_generation_id
                    })
            })
    {
        return None;
    }
    let (values, grid) = live_magnetization_values_ref(snapshot)?;
    let point_count = values.len() / 3;
    let grid_point_count = grid.into_iter().try_fold(1usize, |count, axis| {
        usize::try_from(axis).ok()?.checked_mul(count)
    })?;
    if grid_point_count != point_count {
        return None;
    }
    Some((values, grid, step.step))
}

fn effective_field_source(
    snapshot: &SessionStateResponse,
    quantity: &str,
) -> Option<EffectiveFieldSource> {
    let n_comp = fullmag_quantities::quantity_spec(quantity)
        .map(|spec| spec.n_comp as usize)
        .unwrap_or(3);
    match resolved_current_field_source(snapshot, quantity, n_comp)? {
        ResolvedCurrentFieldSource::Latest(value) => {
            let (value_count, payload_hash) = json_field_payload_signature(value);
            let point_count = value_count / n_comp;
            let authored_frame_hash = crate::live_authored_initial_state::current_publication(snapshot)
                .filter(|publication| {
                    value.pointer("/observation_frame/observation_frame_id").and_then(Value::as_str)
                        == Some(publication.frame.observation_frame_id.as_str())
                })
                .map(|publication| {
                    use std::hash::{Hash, Hasher};
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    publication.frame.observation_frame_id.hash(&mut hasher);
                    hasher.finish()
                });
            Some(EffectiveFieldSource {
                kind: EffectiveFieldSourceKind::Latest,
                source_step: value.get("source_step").and_then(Value::as_u64),
                source_time_seconds_bits: value
                    .get("source_time_seconds")
                    .and_then(Value::as_f64)
                    .filter(|time| time.is_finite() && *time >= 0.0)
                    .map(f64::to_bits),
                source_revision: value.get("source_revision").and_then(Value::as_u64),
                materialized_at_unix_ms: value
                    .get("materialized_at_unix_ms")
                    .and_then(Value::as_u64),
                baseline_revision: field_payload_revision(value),
                config_revision: None,
                value_count,
                grid: json_field_grid(value).unwrap_or([point_count as u32, 1, 1]),
                payload_hash,
                authored_frame_hash,
            })
        }
        ResolvedCurrentFieldSource::Preview(field) => Some(EffectiveFieldSource {
            kind: EffectiveFieldSourceKind::Preview,
            source_step: Some(field.source_step),
            source_time_seconds_bits: field
                .source_time_seconds
                .filter(|time| time.is_finite() && *time >= 0.0)
                .map(f64::to_bits),
            source_revision: Some(field.source_revision),
            materialized_at_unix_ms: Some(field.materialized_at_unix_ms),
            baseline_revision: None,
            config_revision: Some(field.config_revision),
            value_count: field.vector_field_values.len(),
            grid: field.preview_grid,
            payload_hash: field_values_hash(&field.vector_field_values),
            authored_frame_hash: None,
        }),
        ResolvedCurrentFieldSource::LegacyLiveMagnetization { values, grid } => {
            let latest_step = &snapshot.live_state.as_ref()?.latest_step;
            Some(EffectiveFieldSource {
                kind: EffectiveFieldSourceKind::LegacyLiveMagnetization,
                source_step: Some(latest_step.step),
                source_time_seconds_bits: (latest_step.time.is_finite() && latest_step.time >= 0.0)
                    .then(|| latest_step.time.to_bits()),
                source_revision: None,
                materialized_at_unix_ms: snapshot
                    .live_state
                    .as_ref()
                    .map(|state| state.updated_at_unix_ms.min(u64::MAX as u128) as u64),
                baseline_revision: None,
                config_revision: None,
                value_count: values.len(),
                grid,
                payload_hash: field_values_hash(values),
                authored_frame_hash: None,
            })
        }
    }
}

fn capture_effective_field_sources(
    snapshot: &SessionStateResponse,
    quantities: &BTreeSet<String>,
) -> BTreeMap<String, Option<EffectiveFieldSource>> {
    quantities
        .iter()
        .map(|quantity| {
            (
                quantity.clone(),
                effective_field_source(snapshot, quantity.as_str()),
            )
        })
        .collect()
}

fn apply_effective_field_source_delta(
    current: &mut SessionStateResponse,
    previous_sources: BTreeMap<String, Option<EffectiveFieldSource>>,
) {
    let mut catalog_changed = false;
    for (quantity, previous_source) in previous_sources {
        let next_source = effective_field_source(current, quantity.as_str());
        if previous_source == next_source
            || same_live_magnetization_projection(
                quantity.as_str(),
                previous_source,
                next_source,
            )
        {
            continue;
        }
        if previous_source.is_some() != next_source.is_some() {
            catalog_changed = true;
        }
        if previous_source.is_some() || next_source.is_some() {
            let baseline_revision = next_source
                .as_ref()
                .and_then(EffectiveFieldSource::baseline_revision)
                .or_else(|| {
                    previous_source
                        .as_ref()
                        .and_then(EffectiveFieldSource::baseline_revision)
                });
            bump_field_sample_revision(current, quantity.as_str(), baseline_revision);
        }
    }
    if catalog_changed {
        bump_field_catalog_revision(current);
    }
}

fn same_live_magnetization_projection(
    quantity: &str,
    previous: Option<EffectiveFieldSource>,
    next: Option<EffectiveFieldSource>,
) -> bool {
    if quantity != "m" {
        return false;
    }
    match (previous, next) {
        (Some(previous), Some(next)) => {
            // Different live transport projections (LegacyLiveMagnetization,
            // Preview, or promoted Latest) and idle display-selection refreshes
            // can re-export the identical magnetization state with a different
            // display/config revision, optional step-0 timestamp, or wall-clock
            // materialization timestamp. Preserve the authoritative `m`
            // source-state revision whenever the physical step, time, domain
            // shape, explicit baseline revision, authored frame, and sample
            // payload are unchanged.
            let compatible_step = previous.source_step == next.source_step
                || matches!(
                    (previous.source_step, next.source_step),
                    (None, Some(0)) | (Some(0), None)
                );
            let compatible_time = match (
                previous.source_time_seconds_bits,
                next.source_time_seconds_bits,
            ) {
                (Some(prev_time), Some(next_time)) => prev_time == next_time,
                (None, _) | (_, None) => true,
            };
            compatible_step
                && compatible_time
                && previous.baseline_revision == next.baseline_revision
                && previous.value_count == next.value_count
                && previous.grid == next.grid
                && previous.payload_hash == next.payload_hash
                && previous.authored_frame_hash == next.authored_frame_hash
        }
        _ => false,
    }
}

fn stage_execution_changed(
    previous: Option<&StageExecutionState>,
    next: Option<&StageExecutionState>,
) -> bool {
    match (previous, next) {
        (None, None) => false,
        (None, Some(_)) | (Some(_), None) => true,
        (Some(prev), Some(next)) => {
            prev.runtime_state != next.runtime_state
                || prev.active_stage_index != next.active_stage_index
                || prev.active_stage_kind != next.active_stage_kind
                || prev.total_stages != next.total_stages
                || prev.completed_stage_indexes != next.completed_stage_indexes
                || prev.stage_statuses != next.stage_statuses
                || prev.stages != next.stages
        }
    }
}

fn mesh_statistics_signature(mesh_workspace: &Value) -> Value {
    mesh_workspace
        .get("mesh_statistics")
        .cloned()
        .or_else(|| {
            mesh_workspace
                .get("last_build_summary")
                .and_then(|summary| summary.get("mesh_statistics"))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

fn mesh_resource_signature(mesh_workspace: &Value) -> Value {
    json!({
        "mesh_summary": mesh_workspace.get("mesh_summary").cloned().unwrap_or(Value::Null),
        "mesh_quality_summary": mesh_workspace.get("mesh_quality_summary").cloned().unwrap_or(Value::Null),
        "mesh_statistics": mesh_statistics_signature(mesh_workspace),
        "mesh_capabilities": mesh_workspace.get("mesh_capabilities").cloned().unwrap_or(Value::Null),
        "mesh_adaptivity_state": mesh_workspace.get("mesh_adaptivity_state").cloned().unwrap_or(Value::Null),
        "effective_airbox_target": mesh_workspace.get("effective_airbox_target").cloned().unwrap_or(Value::Null),
        "effective_per_object_targets": mesh_workspace
            .get("effective_per_object_targets")
            .cloned()
            .unwrap_or(Value::Null),
    })
}

fn mesh_build_resource_signature(mesh_workspace: &Value) -> Value {
    json!({
        "active_build": mesh_workspace.get("active_build").cloned().unwrap_or(Value::Null),
        "mesh_pipeline_status": mesh_workspace.get("mesh_pipeline_status").cloned().unwrap_or(Value::Null),
        "mesh_history": mesh_workspace.get("mesh_history").cloned().unwrap_or(Value::Null),
        "last_build_summary": mesh_workspace.get("last_build_summary").cloned().unwrap_or(Value::Null),
        "last_build_error": mesh_workspace.get("last_build_error").cloned().unwrap_or(Value::Null),
        "effective_airbox_target": mesh_workspace.get("effective_airbox_target").cloned().unwrap_or(Value::Null),
        "effective_per_object_targets": mesh_workspace
            .get("effective_per_object_targets")
            .cloned()
            .unwrap_or(Value::Null),
    })
}

fn apply_mesh_workspace_update(current: &mut SessionStateResponse, mut mesh_workspace: Value) {
    // Accepted solver preparation owns the active carrier. Preserve the
    // separate manual Build Mesh asset for a later exact-input reuse check.
    if mesh_workspace["schema_version"].as_str()
        == Some(crate::live_scene_preparation::LIVE_SCENE_PREPARATION_READ_MODEL_SCHEMA)
    {
        for key in [
            crate::live_geometry_mesh_build::GEOMETRY_REUSE_KEY,
            "geometry_input_binding",
        ] {
            if mesh_workspace.get(key).is_none() {
                if let Some(reference) =
                    current.mesh_workspace.as_ref().and_then(|workspace| workspace.get(key))
                {
                    mesh_workspace[key] = reference.clone();
                }
            }
        }
        if mesh_workspace.get("authored_mesh_input_sha256").is_none() {
            let source_rev = mesh_workspace
                .get("source_scene_revision")
                .and_then(Value::as_u64);
            let computed_sha = current.scene_document.as_ref().and_then(|scene| {
                (source_rev.is_none() || source_rev == Some(scene.revision)).then(|| {
                    fullmag_session::canonical_json_sha256(&crate::scene_mesh_signature(scene))
                })
            });
            let inherited_sha = current.mesh_workspace.as_ref().and_then(|previous| {
                previous
                    .get("authored_mesh_input_sha256")
                    .and_then(Value::as_str)
                    .or_else(|| {
                        previous
                            .pointer("/last_build_summary/mesh_options/authored_mesh_input_sha256")
                            .and_then(Value::as_str)
                    })
                    .map(str::to_owned)
            });
            if let Some(sha) = computed_sha.or(inherited_sha) {
                mesh_workspace["authored_mesh_input_sha256"] = json!(sha);
            }
        }
        if mesh_workspace.get("last_build_summary").is_none() {
            if let Some(previous) = current.mesh_workspace.as_ref().filter(|previous| {
                ["preparation_id", "accepted_run_id", "source_scene_revision", "plan_fingerprint"]
                    .iter().all(|key| mesh_workspace.get(*key).is_some_and(|value| previous.get(*key) == Some(value)))
            }) {
                if let Some(summary) = previous.get("last_build_summary") {
                    mesh_workspace["last_build_summary"] = summary.clone();
                }
            }
        }
    }
    let previous_mesh_signature = current.mesh_workspace.as_deref().map(mesh_resource_signature);
    let previous_build_signature = current
        .mesh_workspace
        .as_deref()
        .map(mesh_build_resource_signature);
    let next_mesh_signature = mesh_resource_signature(&mesh_workspace);
    let next_build_signature = mesh_build_resource_signature(&mesh_workspace);
    if let Some(source_scene_revision) =
        successful_mesh_build_source_scene_revision(&mesh_workspace)
    {
        clear_mesh_dirty_tags_for_built_scene(current, source_scene_revision);
    }
    current.mesh_workspace = Some(mesh_workspace.into());
    if previous_build_signature.as_ref() != Some(&next_build_signature) {
        bump_mesh_build_revision(current);
    }
    if previous_mesh_signature.as_ref() != Some(&next_mesh_signature) {
        bump_mesh_revision(current);
    }
}

fn successful_mesh_build_source_scene_revision(mesh_workspace: &Value) -> Option<u64> {
    if mesh_workspace
        .get("active_build")
        .map(|value| !value.is_null())
        .unwrap_or(false)
    {
        return None;
    }
    if mesh_workspace
        .get("last_build_error")
        .and_then(Value::as_str)
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
    {
        return None;
    }
    let summary = mesh_workspace.get("last_build_summary")?;
    summary
        .get("source_scene_revision")
        .and_then(Value::as_u64)
        .or_else(|| {
            summary
                .get("geometry_realization")
                .and_then(|realization| realization.get("source_scene_revision"))
                .and_then(Value::as_u64)
        })
}

pub(crate) fn clear_mesh_dirty_tags_for_built_scene(
    current: &mut SessionStateResponse,
    source_scene_revision: u64,
) {
    let Some(scene) = current.scene_document.as_mut() else {
        return;
    };
    if scene.revision != source_scene_revision {
        return;
    }
    for object in &mut scene.objects {
        object.tags.retain(|tag| tag != "mesh:dirty");
    }
}

fn fem_mesh_identity(mesh: &fullmag_runner::FemMeshPayload) -> String {
    fullmag_runner::fem_mesh_topology_fingerprint(mesh)
}

fn is_solver_domain_fem_mesh(mesh: &fullmag_runner::FemMeshPayload) -> bool {
    !mesh.cells.is_empty()
}

fn apply_fem_mesh_update(
    current: &mut SessionStateResponse,
    fem_mesh: fullmag_runner::FemMeshPayload,
) {
    if !is_solver_domain_fem_mesh(&fem_mesh) {
        return;
    }

    let changed =
        current.fem_mesh.as_deref().map(fem_mesh_identity) != Some(fem_mesh_identity(&fem_mesh));
    if changed {
        clear_mesh_dirty_tags_for_solver_mesh(current, &fem_mesh);
    }
    current.fem_mesh = Some(fem_mesh.into());
    if changed {
        bump_mesh_revision(current);
        bump_mesh_build_revision(current);
    }
}

fn clear_mesh_dirty_tags_for_solver_mesh(
    current: &mut SessionStateResponse,
    mesh: &fullmag_runner::FemMeshPayload,
) {
    let Some(scene) = current.scene_document.as_mut() else {
        return;
    };
    let scene_object_ids = scene
        .objects
        .iter()
        .filter(|object| object.visible)
        .map(|object| object.id.clone())
        .collect::<BTreeSet<_>>();
    if scene_object_ids.is_empty() {
        return;
    }

    let mesh_object_ids = mesh
        .object_segments
        .iter()
        .map(|segment| segment.object_id.clone())
        .chain(
            mesh.mesh_parts
                .iter()
                .filter_map(|part| part.object_id.clone()),
        )
        .collect::<BTreeSet<_>>();
    if !scene_object_ids.is_subset(&mesh_object_ids) {
        return;
    }

    for object in &mut scene.objects {
        object.tags.retain(|tag| tag != "mesh:dirty");
    }
}

pub(crate) fn default_current_live_state(req: &CurrentLiveSnapshotRequest) -> SessionStateResponse {
    let now = unix_time_millis_now();
    let run_id = req
        .session
        .as_ref()
        .map(|session| session.run_id.clone())
        .or_else(|| req.run.as_ref().map(|run| run.run_id.clone()))
        .unwrap_or_else(|| format!("run-{}", req.session_id));
    let status = req
        .session
        .as_ref()
        .map(|session| session.status.clone())
        .or_else(|| req.session_status.clone())
        .or_else(|| req.live_state.as_ref().map(|state| state.status.clone()))
        .or_else(|| req.run.as_ref().map(|run| run.status.clone()))
        .unwrap_or_else(|| "bootstrapping".to_string());
    let artifact_dir = req
        .session
        .as_ref()
        .map(|session| session.artifact_dir.clone())
        .or_else(|| req.run.as_ref().map(|run| run.artifact_dir.clone()))
        .unwrap_or_default();

    let simulation_preparation_revision = req
        .simulation_preparation
        .as_ref()
        .map(|preparation| preparation.revision)
        .unwrap_or_default();

    SessionStateResponse {
        preclaim_cancelled_run_id: None,
        session_protocol_version: "2026-04-04".to_string(),
        capability_profile_version: "2026-04-04".to_string(),
        session: req.session.clone().unwrap_or(SessionManifest {
            session_id: req.session_id.clone(),
            run_id,
            status: status.clone(),
            interactive_session_requested: false,
            script_path: String::new(),
            problem_name: "Local Live Workspace".to_string(),
            requested_backend: "auto".to_string(),
            explicit_selection: false,
            authored_requested_device: "auto".to_string(),
            requested_device: "auto".to_string(),
            requested_precision: "double".to_string(),
            requested_mode: "strict".to_string(),
            requested_cpu_threads: None,
            execution_mode: "strict".to_string(),
            precision: "double".to_string(),
            resolved_backend: None,
            resolved_device: None,
            resolved_precision: None,
            resolved_mode: None,
            resolved_runtime_family: None,
            resolved_engine_id: None,
            resolved_worker: None,
            resolved_cpu_threads: None,
            resolved_fallback: None,
            fem_crossover_decision: None,
            session_dir: String::new(),
            artifact_dir,
            started_at_unix_ms: now,
            finished_at_unix_ms: now,
            plan_summary: serde_json::json!({}),
        }),
        run: None,
        live_state: None,
        coupled_checkpoint: req.coupled_checkpoint.clone(),
        imported_antenna_mesh_proof: None,
        runtime_status: build_runtime_status_view(&status),
        capabilities: None,
        metadata: None,
        mesh_workspace: None,
        stage_execution: None,
        simulation_preparation: req.simulation_preparation.clone(),
        scene_document: None,
        scalar_rows: Vec::new(),
        physical_scalar_cache: Some(PhysicalScalarAvailabilityCache {
            observed_len: 0,
            observed_revision: 0,
            physical_count: 0,
        }),
        latest_scalar_source: None,
        accepted_projection_evidence: Default::default(),
        engine_log: Vec::new(),
        solver_profile: req.solver_profile.clone().unwrap_or_default(),
        quantities: Vec::new(),
        fem_mesh: None,
        latest_fields: LatestFields::default(),
        field_publication_bundles: BTreeMap::new(),
        authored_initial_state: None,
        magnetization_applies: Default::default(),
        preview_cache: CachedPreviewFields::default(),
        artifacts: Vec::new(),
        display_selection: CurrentDisplaySelection::default(),
        preview_config: CurrentPreviewConfig::default(),
        preview: None,
        builder_adapter: None,
        state_version: 0,
        scalar_revision: 0,
        mesh_revision: 0,
        mesh_build_revision: 0,
        field_catalog_revision: 0,
        field_samples_revision: 0,
        field_quantity_revisions: BTreeMap::new(),
        accepted_terminal_field_generation: None,
        terminal_field_generations: BTreeMap::new(),
        accepted_mesh_reinitializations: Default::default(),
        stage_execution_revision: 0,
        simulation_preparation_revision,
        region_realization_revisions: fullmag_authoring::RegionRealizationRevisions::default(),
        applied_script: None,
        scene_history: std::collections::VecDeque::new(),
        script_restore_history: std::collections::VecDeque::new(),
        script_revision: 0,
        session_files_revision: 0,
        script_binding_id: String::new(),
        binding_revision: 0,
    }
}

fn merge_simulation_preparation(
    current: &mut SessionStateResponse,
    mut incoming: Option<SimulationPreparationSnapshot>,
    incoming_run_id: Option<&str>,
) {
    // An accepted preparation failure belongs to one run. A new Compute
    // normally carries no preparation snapshot of its own.
    if incoming_run_id.is_some_and(|id| current.run.as_ref().is_some_and(|run| run.run_id != id))
        && current.simulation_preparation.as_ref().is_some_and(|previous| {
            previous.status == "failed" && previous.failure.as_ref().is_some_and(|failure| {
                failure.error_code == "accepted_preparation_process_failed"
            })
        })
    {
        let previous = current.simulation_preparation.take().expect("checked above");
        let revision = next_revision(current.simulation_preparation_revision.max(previous.revision));
        current.simulation_preparation_revision = revision;
        if let Some(new) = incoming.as_mut() {
            new.revision = new.revision.max(revision);
        }
    }
    let Some(incoming) = incoming else {
        return;
    };
    let should_replace = current
        .simulation_preparation
        .as_ref()
        .map(|existing| incoming.revision >= existing.revision)
        .unwrap_or(true);
    if should_replace {
        current.simulation_preparation_revision = incoming.revision;
        current.simulation_preparation = Some(incoming);
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CurrentLiveApplyFlags {
    has_metadata: bool,
    has_latest_fields: bool,
    has_preview_fields: bool,
    has_run: bool,
    has_scalar_row: bool,
    clear_preview_cache: bool,
}

pub(crate) fn apply_current_live_metadata(current: &mut SessionStateResponse, mut metadata: Value) {
    // The authored coefficient belongs to the scene. Ordinary solver metadata
    // may replay the earlier plan and cannot supersede this publication.
    let key = crate::live_authored_damping::PUBLICATION;
    let binding = current.metadata.as_ref().and_then(|old| old.get(key)).cloned();
    let has_authored_damping = binding.is_some();
    if let Some(object) = metadata.as_object_mut() {
        object.remove(key);
        if let Some(binding) = binding {
            object.insert(key.to_owned(), binding);
        }
    } else if has_authored_damping {
        return;
    }
    current.metadata = Some(metadata.into());
    if let Some(metadata) = current.metadata.as_ref() {
        // A session can be reused while switching execution lanes.  The FEM
        // mesh is solver-domain state, not scene authoring geometry; retain it
        // only for a FEM execution plan so a stale FEM topology cannot make a
        // new FDM domain look like FEM to domain/field endpoints.
        if is_fdm_snapshot(current) {
            current.fem_mesh = None;
        }

        current.solver_profile.timestep_qualification = metadata
            .get("timestep_qualification")
            .map(|value| serde_json::from_value(value.clone()).unwrap_or_default());
        if let Some(value) = metadata.get("capabilities") {
            current.capabilities = serde_json::from_value(value.clone()).ok();
        }
        if let Some(value) = metadata
            .get("capability_profile_version")
            .and_then(serde_json::Value::as_str)
        {
            current.capability_profile_version = value.to_string();
        }
        if let Some(value) = metadata
            .get("session_protocol_version")
            .and_then(serde_json::Value::as_str)
        {
            current.session_protocol_version = value.to_string();
        }

        // REDO ETAP 4: Extract realized parameter fields from execution plan and populate latest_fields
        if let Some(plan_val) = metadata.get("execution_plan") {
            let mut ms_field = None;
            let mut a_field = None;
            let mut alpha_field = None;
            let mut dind_field = None;
            let mut dbulk_field = None;
            let mut fdm_grid = None;
            let mut sample_count = None;

            if let Some(backend_plan) = plan_val.get("backend_plan") {
                let kind = backend_plan
                    .get("kind")
                    .and_then(|k| k.as_str())
                    .unwrap_or("");
                if kind == "fdm" {
                    if let Some(material) = backend_plan.get("material") {
                        if let Some(val) = material
                            .get("ms_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            ms_field = Some(val);
                        } else if let Some(value) =
                            finite_material_scalar(material, "saturation_magnetisation")
                        {
                            ms_field = Some(vec![value; 1]);
                        }
                        if let Some(val) = material
                            .get("a_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            a_field = Some(val);
                        } else if let Some(value) =
                            finite_material_scalar(material, "exchange_stiffness")
                        {
                            a_field = Some(vec![value; 1]);
                        }
                        if let Some(val) = material
                            .get("alpha_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            alpha_field = Some(val);
                        } else if let Some(value) = finite_material_scalar(material, "damping") {
                            alpha_field = Some(vec![value; 1]);
                        }
                    }
                    if let Some(val) = backend_plan
                        .get("dind_field")
                        .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                    {
                        dind_field = Some(val);
                    } else if let Some(value) =
                        finite_material_scalar(backend_plan, "interfacial_dmi")
                    {
                        dind_field = Some(vec![value; 1]);
                    }
                    if let Some(val) = backend_plan
                        .get("dbulk_field")
                        .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                    {
                        dbulk_field = Some(val);
                    } else if let Some(value) = finite_material_scalar(backend_plan, "bulk_dmi") {
                        dbulk_field = Some(vec![value; 1]);
                    }
                    if let Some(grid) = backend_plan
                        .get("grid")
                        .and_then(|g| g.get("cells"))
                        .and_then(|c| serde_json::from_value::<[u32; 3]>(c.clone()).ok())
                    {
                        fdm_grid = Some(grid);
                        sample_count = material_field_grid_sample_count(grid);
                    }
                } else if kind == "fem" {
                    if let Some(material) = backend_plan.get("material") {
                        if let Some(val) = material
                            .get("ms_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            ms_field = Some(val);
                        } else if let Some(value) =
                            finite_material_scalar(material, "saturation_magnetisation")
                        {
                            ms_field = Some(vec![value; 1]);
                        }
                        if let Some(val) = material
                            .get("a_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            a_field = Some(val);
                        } else if let Some(value) =
                            finite_material_scalar(material, "exchange_stiffness")
                        {
                            a_field = Some(vec![value; 1]);
                        }
                        if let Some(val) = material
                            .get("alpha_field")
                            .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                        {
                            alpha_field = Some(val);
                        } else if let Some(value) = finite_material_scalar(material, "damping") {
                            alpha_field = Some(vec![value; 1]);
                        }
                    }
                    if let Some(val) = backend_plan
                        .get("dind_field")
                        .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                    {
                        dind_field = Some(val);
                    } else if let Some(value) =
                        finite_material_scalar(backend_plan, "interfacial_dmi")
                    {
                        dind_field = Some(vec![value; 1]);
                    }
                    if let Some(val) = backend_plan
                        .get("dbulk_field")
                        .and_then(|v| serde_json::from_value::<Vec<f64>>(v.clone()).ok())
                    {
                        dbulk_field = Some(val);
                    } else if let Some(value) = finite_material_scalar(backend_plan, "bulk_dmi") {
                        dbulk_field = Some(vec![value; 1]);
                    }
                    sample_count = current.fem_mesh.as_ref().map(|mesh| mesh.nodes.len());
                }
            }

            expand_uniform_material_field(&mut ms_field, sample_count);
            expand_uniform_material_field(&mut a_field, sample_count);
            expand_uniform_material_field(&mut alpha_field, sample_count);
            expand_uniform_material_field(&mut dind_field, sample_count);
            expand_uniform_material_field(&mut dbulk_field, sample_count);

            if let Some(vals) = ms_field {
                let val = if let Some(grid) = fdm_grid {
                    json!({
                        "layout": { "grid_cells": grid },
                        "values": vals
                    })
                } else {
                    json!({
                        "values": vals
                    })
                };
                current.latest_fields.insert("mat_ms".to_string(), val);
            }
            if let Some(vals) = a_field {
                let val = if let Some(grid) = fdm_grid {
                    json!({
                        "layout": { "grid_cells": grid },
                        "values": vals
                    })
                } else {
                    json!({
                        "values": vals
                    })
                };
                current.latest_fields.insert("mat_aex".to_string(), val);
            }
            if let Some(vals) = alpha_field.filter(|_| !has_authored_damping) {
                let mut val = if let Some(grid) = fdm_grid {
                    json!({
                        "layout": { "grid_cells": grid },
                        "values": vals
                    })
                } else {
                    json!({
                        "values": vals
                    })
                };
                if plan_val["backend_plan"]["kind"] == "fem" {
                    val["sample_location"] = "node".into();
                }
                current.latest_fields.insert("mat_alpha".to_string(), val);
            }
            if let Some(vals) = dind_field {
                let val = if let Some(grid) = fdm_grid {
                    json!({
                        "layout": { "grid_cells": grid },
                        "values": vals
                    })
                } else {
                    json!({
                        "values": vals
                    })
                };
                current.latest_fields.insert("mat_dind".to_string(), val);
            }
            if let Some(vals) = dbulk_field {
                let val = if let Some(grid) = fdm_grid {
                    json!({
                        "layout": { "grid_cells": grid },
                        "values": vals
                    })
                } else {
                    json!({
                        "values": vals
                    })
                };
                current.latest_fields.insert("mat_dbulk".to_string(), val);
            }
        }
    }
}

fn apply_frozen_spins_runtime_status(
    current: &mut SessionStateResponse,
    status: Option<fullmag_runner::constraints::FrozenSpinsRuntimeStatus>,
) {
    let Some(metadata) = current
        .metadata
        .get_or_insert_with(|| serde_json::json!({}).into())
        .as_object_mut()
    else {
        return;
    };
    match status {
        Some(status) => {
            if let Ok(value) = serde_json::to_value(status) {
                metadata.insert("frozen_spins_runtime_status".to_string(), value);
            }
        }
        None => {
            metadata.remove("frozen_spins_runtime_status");
        }
    }
}

fn finite_material_scalar(value: &Value, key: &str) -> Option<f64> {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
}

fn material_field_grid_sample_count(grid: [u32; 3]) -> Option<usize> {
    grid.into_iter().try_fold(1usize, |count, axis| {
        let axis = usize::try_from(axis).ok()?;
        count.checked_mul(axis)
    })
}

fn expand_uniform_material_field(field: &mut Option<Vec<f64>>, sample_count: Option<usize>) {
    let Some(sample_count) = sample_count.filter(|count| *count > 1) else {
        return;
    };
    let Some(values) = field.as_mut() else {
        return;
    };
    if values.len() != 1 {
        return;
    }
    values.resize(sample_count, values[0]);
}

fn expand_uniform_material_latest_fields(latest_fields: &mut LatestFields, sample_count: usize) {
    if sample_count <= 1 {
        return;
    }
    for quantity in ["mat_ms", "mat_aex", "mat_alpha", "mat_dind", "mat_dbulk"] {
        let Some(value) = latest_fields.get_shared(quantity) else {
            continue;
        };
        // A binary accepted field is immutable and its descriptor must remain
        // paired with its registered reader. Uniform expansion is reserved
        // for the legacy inline scalar representation.
        if value.get("accepted_binary_field").is_some() {
            continue;
        }
        // Scalar ticks and field frames revisit the same FEM material arrays.
        // Count on the shared payload before allocating a flattened buffer.
        if value.memoized_count(json_field_value_count) != 1 {
            continue;
        }
        let values = flatten_json_field_values(value);
        if values.len() != 1 {
            continue;
        }
        let mut expanded = json!({"values": vec![values[0]; sample_count]});
        if quantity == "mat_alpha" && value["sample_location"] == "node" {
            expanded["sample_location"] = "node".into();
        }
        latest_fields.insert(quantity.to_string(), expanded);
    }
}

fn is_standalone_antenna_lead_inspection(current: &SessionStateResponse) -> bool {
    current
        .metadata
        .as_ref()
        .and_then(|value| value.get("execution_plan"))
        .and_then(|value| value.get("backend_plan"))
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        == Some("antenna_external_lead_inspection")
}

fn is_antenna_field_only(current: &SessionStateResponse) -> bool {
    current
        .metadata
        .as_ref()
        .and_then(|value| value.get("execution_plan"))
        .and_then(|value| value.get("backend_plan"))
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        .is_some_and(|kind| matches!(kind, "antenna_field_only" | "antenna_retained_current_field_inspection"))
}

/// Remove inherited magnetic/unqualified carriers at preparation publication.
/// Inspection artifacts keep their existing independent, typed owner.
fn clear_magnetic_carriers_for_field_only(current: &mut SessionStateResponse) {
    let magnetic = |quantity: &str| {
        fullmag_quantities::quantity_spec(quantity).is_some_and(|spec| match spec.domain {
            fullmag_quantities::QuantityDomain::MagneticOnly => true,
            fullmag_quantities::QuantityDomain::MechanicalDomain => true,
            fullmag_quantities::QuantityDomain::FullDomain => false,
        })
    };
    let removed_latest: Vec<_> = current.latest_fields.entries()
        .filter(|(quantity, value)| {
            magnetic(quantity) || !latest_field_source_is_qualified(current, quantity, value)
        })
        .map(|(quantity, _)| quantity.clone())
        .collect();
    let removed_previews: Vec<_> = current.preview_cache.iter()
        .filter(|(quantity, field)| {
            magnetic(quantity) || !preview_field_source_is_qualified(current, field)
        })
        .map(|(quantity, _)| quantity.clone())
        .collect();
    let retained_previews: Vec<_> = current.preview_cache.iter()
        .filter(|(quantity, _)| !removed_previews.contains(quantity))
        .map(|(_, field)| field.clone())
        .collect();
    let mut removed: BTreeSet<String> = removed_latest.iter()
        .chain(&removed_previews).cloned().collect();
    if current.live_state.as_ref().is_some_and(|state| state.latest_step.magnetization.is_some()) {
        removed.insert(fullmag_quantities::QuantityId::M.as_str().to_owned());
    }
    for quantity in removed_latest {
        current.latest_fields.remove(&quantity);
    }
    current.preview_cache.clear_fields();
    for field in retained_previews {
        current.preview_cache.insert(field);
    }
    // Artifact inspection bundles are validated by their artifact locator
    // owner; clearing inherited live state must not erase those results.
    let removed_bundles: Vec<_> = current.field_publication_bundles.iter()
        .filter(|(quantity, bundle)| {
            magnetic(quantity)
                || (bundle.field.artifact_field_locator.is_none() && removed.contains(*quantity))
        })
        .map(|(quantity, _)| quantity.clone())
        .collect();
    for quantity in removed_bundles {
        current.field_publication_bundles.remove(&quantity);
        removed.insert(quantity);
    }
    for quantity in &removed {
        bump_field_sample_revision(current, quantity, None);
    }
    if !removed.is_empty() {
        bump_field_catalog_revision(current);
    }
    let clear_preview = match current.preview.as_ref() {
        Some(PreviewState::Spatial(preview)) => magnetic(&preview.quantity) || removed.contains(&preview.quantity),
        Some(PreviewState::GlobalScalar(preview)) => magnetic(&preview.quantity) || removed.contains(&preview.quantity),
        None => false,
    };
    if clear_preview {
        current.preview = None;
    }
    current.live_state = None;
    current.coupled_checkpoint = None;
    current.authored_initial_state = None;
}

fn finalize_current_live_apply(
    current: &mut SessionStateResponse,
    flags: CurrentLiveApplyFlags,
) -> Result<(), ApiError> {
    // A standalone inspection has its own owner-bound conductor/sampling
    // payloads. Neither a previous magnetic frame nor a late runtime frame
    // may provide magnetic state for this read model.
    if is_standalone_antenna_lead_inspection(current) {
        let mut removed_quantities: BTreeSet<String> = current
            .latest_fields
            .entries()
            .map(|(quantity, _)| quantity.clone())
            .chain(
                current
                    .preview_cache
                    .iter()
                    .map(|(quantity, _)| quantity.clone()),
            )
            .chain(current.field_publication_bundles.keys().cloned())
            .collect();
        if let Some(state) = current.live_state.as_ref() {
            if state.latest_step.magnetization.is_some() {
                removed_quantities.insert("m".to_string());
            }
            if let Some(field) = state.latest_step.preview_field.as_ref() {
                removed_quantities.insert(field.quantity.clone());
            }
        }
        if current.fem_mesh.take().is_some() {
            bump_mesh_revision(current);
        }
        if !removed_quantities.is_empty() || !current.quantities.is_empty() {
            bump_field_catalog_revision(current);
        }
        for quantity in removed_quantities {
            bump_field_sample_revision(current, &quantity, None);
        }
        current.latest_fields = LatestFields::default();
        current.preview_cache = CachedPreviewFields::default();
        current.field_publication_bundles.clear();
        current.authored_initial_state = None;
        current.live_state = None;
        current.coupled_checkpoint = None;
        current.preview = None;
        current.quantities.clear();
        // Keep terminal generation history: clearing a display carrier must
        // not reopen admission for a stale terminal publication.
    } else if flags.has_metadata && is_antenna_field_only(current) {
        clear_magnetic_carriers_for_field_only(current);
    }
    if let Some(run) = current.run.as_ref() {
        current.session.run_id = run.run_id.clone();
        if current.session.artifact_dir.is_empty() {
            current.session.artifact_dir = run.artifact_dir.clone();
        }
    }

    if current.fem_mesh.is_none() {
        current.fem_mesh = current
            .metadata
            .as_ref()
            .and_then(extract_fem_mesh_from_metadata)
            .map(Into::into);
    }
    let damping_published = crate::live_authored_damping::desktop::publish_completed_build(current);
    if let Some(node_count) = current.fem_mesh.as_ref().map(|mesh| mesh.nodes.len()) {
        expand_uniform_material_latest_fields(&mut current.latest_fields, node_count);
    }

    if matches!(
        current.session.status.as_str(),
        "completed" | "failed" | "cancelled"
    ) {
        current.session.finished_at_unix_ms = unix_time_millis_now();
    }

    refresh_runtime_status(current);
    let quantities_inputs_changed = damping_published || flags.has_metadata
        || flags.has_latest_fields
        || flags.has_preview_fields
        || flags.clear_preview_cache
        || flags.has_run
        || current.quantities.is_empty()
        || (flags.has_scalar_row && current.scalar_rows.len() == 1);
    if quantities_inputs_changed {
        let field_location = if current.fem_mesh.is_some() {
            "node"
        } else {
            "cell"
        };
        current.quantities = build_quantities(
            &current.latest_fields,
            &current.preview_cache,
            current.live_state.as_ref(),
            current.run.as_ref(),
            current.metadata.as_ref(),
            &current.scalar_rows,
            field_location,
        );
    }

    let finished = current
        .live_state
        .as_ref()
        .map(|state| state.latest_step.finished)
        .unwrap_or(false);
    let artifact_dir = current_artifact_dir(current);
    let membership_was_published =
        artifact_entries_include_complete_fdm_membership(&current.artifacts);
    let membership_appeared_on_disk = !membership_was_published
        && artifact_dir
            .as_deref()
            .is_some_and(artifact_dir_has_complete_fdm_membership);
    if finished || (current.artifacts.is_empty() && flags.has_run) || membership_appeared_on_disk {
        let mut artifacts = read_artifacts_from_dir(artifact_dir.as_deref())?;
        let membership_is_published = artifact_entries_include_complete_fdm_membership(&artifacts);
        if !membership_was_published && membership_is_published {
            current.region_realization_revisions = current.region_realization_revisions.advance(
                fullmag_authoring::RegionRealizationImpact {
                    membership: true,
                    ..fullmag_authoring::RegionRealizationImpact::default()
                },
            );
        }
        if let Some(provenance) = region_owned_artifact_provenance(current) {
            for artifact in &mut artifacts {
                if artifact.region_owned_provenance.is_none() {
                    artifact.region_owned_provenance = Some(provenance.clone());
                }
            }
        }
        current.artifacts = artifacts;
    }

    Ok(())
}

fn artifact_entries_include_complete_fdm_membership(artifacts: &[ArtifactEntry]) -> bool {
    let has = |path: &str| artifacts.iter().any(|artifact| artifact.path == path);
    (has("mesh/fdm_region_membership.v2.json") && has("mesh/fdm_region_membership.v2.bin"))
        || (has("mesh/fdm_region_membership.v1.json") && has("mesh/fdm_region_membership.v1.bin"))
}

fn artifact_dir_has_complete_fdm_membership(artifact_dir: &Path) -> bool {
    let has = |path: &str| artifact_dir.join(path).is_file();
    (has("mesh/fdm_region_membership.v2.json") && has("mesh/fdm_region_membership.v2.bin"))
        || (has("mesh/fdm_region_membership.v1.json") && has("mesh/fdm_region_membership.v1.bin"))
}

fn annotate_solver_profile_api_visibility(
    profile: &mut crate::schemas::diagnostics::SolverProfileResource,
    duration_ns: u64,
) {
    let revision = profile.revision;
    let Some(trace) = profile
        .latest_samples
        .iter_mut()
        .rev()
        .find_map(|sample| sample.trace.as_mut())
    else {
        return;
    };
    if trace.api_revision.is_some() {
        return;
    }
    trace.segments.insert(
        "api_revision_visibility_ns".to_string(),
        crate::schemas::diagnostics::SolverTraceSegmentResource {
            kind:
                crate::schemas::diagnostics::SolverTraceSegmentKindResource::ApiRevisionVisibility,
            duration_ns,
            clock_domain:
                crate::schemas::diagnostics::SolverTraceClockDomainResource::ServerMonotonic,
        },
    );
    trace.api_revision = Some(revision);
    if matches!(
        trace.completeness,
        crate::schemas::diagnostics::SolverTraceCompletenessResource::ServerOnly
    ) {
        trace.completeness = crate::schemas::diagnostics::SolverTraceCompletenessResource::Partial;
    }
}

fn annotate_solver_profile_publisher_apply(
    profile: &mut crate::schemas::diagnostics::SolverProfileResource,
    duration_ns: u64,
) {
    let Some(trace) = profile
        .latest_samples
        .iter_mut()
        .rev()
        .find_map(|sample| sample.trace.as_mut())
    else {
        return;
    };
    if trace.segments.contains_key("publisher_apply_ns") {
        return;
    }
    trace.segments.insert(
        "publisher_apply_ns".to_string(),
        crate::schemas::diagnostics::SolverTraceSegmentResource {
            kind: crate::schemas::diagnostics::SolverTraceSegmentKindResource::PublisherApply,
            duration_ns,
            clock_domain:
                crate::schemas::diagnostics::SolverTraceClockDomainResource::ServerMonotonic,
        },
    );
    if matches!(
        trace.completeness,
        crate::schemas::diagnostics::SolverTraceCompletenessResource::ServerOnly
    ) {
        trace.completeness = crate::schemas::diagnostics::SolverTraceCompletenessResource::Partial;
    }
}

enum TerminalFieldReplacementAdmission {
    Apply,
    Duplicate,
}

fn validate_terminal_field_replacement(
    current: &SessionStateResponse,
    replace_latest_fields: bool,
    latest_fields: Option<&LatestFields>,
    field_generation: Option<&CurrentLiveFieldGeneration>,
    clear_preview_cache: bool,
) -> Result<TerminalFieldReplacementAdmission, ApiError> {
    if !replace_latest_fields {
        return Ok(TerminalFieldReplacementAdmission::Apply);
    }
    if latest_fields.is_none() {
        return Err(ApiError::bad_request(
            "terminal_field_replace_requires_latest_fields",
        ));
    }
    if !clear_preview_cache {
        return Err(ApiError::bad_request(
            "terminal_field_replace_requires_preview_cache_clear",
        ));
    }
    let Some(incoming) = field_generation else {
        return Err(ApiError::bad_request(
            "terminal_field_replace_requires_generation",
        ));
    };
    if crate::live_authored_initial_state::supersedes_run(current, &incoming.run_id) {
        return Err(ApiError::conflict("stale_terminal_field_generation"));
    }
    if let Some(accepted) = current.accepted_terminal_field_generation.as_ref() {
        if accepted.run_id == incoming.run_id {
            if incoming.sequence < accepted.sequence {
                return Err(ApiError::conflict("stale_terminal_field_generation"));
            }
            if incoming.sequence == accepted.sequence {
                return Ok(TerminalFieldReplacementAdmission::Duplicate);
            }
        } else if current
            .terminal_field_generations
            .contains_key(&incoming.run_id)
        {
            return Err(ApiError::conflict("stale_terminal_field_generation"));
        }
    }
    Ok(TerminalFieldReplacementAdmission::Apply)
}

pub(crate) fn apply_current_live_snapshot(
    current: &mut SessionStateResponse,
    req: CurrentLiveSnapshotRequest,
) -> Result<(), ApiError> {
    apply_current_live_snapshot_with_options(current, req, false).map(|_| ())
}

pub(crate) fn apply_current_live_snapshot_with_options(
    current: &mut SessionStateResponse,
    mut req: CurrentLiveSnapshotRequest,
    drop_live_magnetization: bool,
) -> Result<bool, ApiError> {
    let mut reinitialization = None;
    if let Some(workspace) = req.mesh_workspace.as_mut() {
        let event_key = fullmag_session::mesh_operation::MESH_REINITIALIZATION_EVENT;
        if workspace.get(event_key).is_some() {
            let event = fullmag_session::mesh_operation::completed_mesh_reinitialization(workspace)
                .filter(|_| req.clear_preview_cache && !req.replace_latest_fields)
                .ok_or_else(|| ApiError::bad_request("invalid_mesh_reinitialization_receipt"))?;
            if current.accepted_mesh_reinitializations.contains(&event.command_id) {
                return Ok(false);
            }
            workspace.as_object_mut().unwrap().remove(event_key);
            reinitialization = Some(event);
        }
    }
    let mut candidate = current.clone();
    apply_current_live_snapshot_in_place(&mut candidate, req, drop_live_magnetization, reinitialization.as_ref())?;
    if let Some(event) = reinitialization {
        candidate.accepted_mesh_reinitializations.insert(event.command_id);
    }
    *current = candidate;
    Ok(true)
}

/// The current spatial sources own the previously published domain. A mesh
/// or plan replacement must retire those sources before binding any incoming
/// samples, even when old and new carriers have the same cardinality.
struct LiveDomainPublicationFence {
    identity: LiveFieldDomainIdentity,
    latest_fields: LatestFields,
}

impl LiveDomainPublicationFence {
    fn capture(current: &SessionStateResponse) -> Self {
        Self {
            identity: current_live_field_domain_identity(current),
            latest_fields: current.latest_fields.clone(),
        }
    }

    fn retire_if_replaced(self, current: &mut SessionStateResponse) -> bool {
        if self.identity == current_live_field_domain_identity(current) {
            return false;
        }

        self.retire_previous_fields(current);
        true
    }

    fn retire_previous_fields(self, current: &mut SessionStateResponse) {
        let mut removed_quantities = Vec::new();
        for (quantity, previous) in self.latest_fields.entries() {
            let keep_explicit_historical = previous
                .get("materialization_reason_code")
                .and_then(Value::as_str)
                == Some("historical_inspection_read_only")
                && previous.get("state").and_then(Value::as_str) == Some("stale_complete");
            if !keep_explicit_historical
                && current
                    .latest_fields
                    .get(quantity)
                    .is_some_and(|field| std::ptr::eq(previous, field))
            {
                current.latest_fields.remove(quantity);
                removed_quantities.push(quantity.to_string());
            }
        }
        let bundles_before = current.field_publication_bundles.len();
        current.field_publication_bundles.retain(|quantity, bundle| {
            current.latest_fields.get(quantity).is_some()
                && bundle.field.artifact_field_locator.is_some()
        });
        for quantity in &removed_quantities {
            bump_field_sample_revision(current, quantity, None);
        }
        if !removed_quantities.is_empty() || current.field_publication_bundles.len() != bundles_before {
            bump_field_catalog_revision(current);
        }
        current.preview_cache.retire_domain_payloads();
        current.authored_initial_state = None;
        current.preview = None;
        current.live_state = None;
        current.coupled_checkpoint = None;
        if !current.scalar_rows.is_empty() || current.latest_scalar_source.is_some() {
            current.latest_scalar_source = None;
            current.scalar_revision = next_revision(current.scalar_revision);
            current.clear_scalar_rows_with_cache();
        }
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct LiveFieldDomainIdentity {
    generation_id: String,
    mesh_revision: u64,
    fem_topology_fingerprint: Option<String>,
    fdm_grid: Option<[u32; 3]>,
    multilayer_native_fingerprint: Option<String>,
}

pub(crate) fn current_live_field_domain_identity(
    current: &SessionStateResponse,
) -> LiveFieldDomainIdentity {
    let is_fdm = is_fdm_snapshot(current);
    let fdm_grid = is_fdm.then(|| {
        let declared = crate::router_v2::handlers::sessions::status::fdm_grid_shape(current, None);
        if declared != [0; 3] {
            declared
        } else {
            current.live_state.as_ref().map_or([0; 3], |live| live.latest_step.grid)
        }
    });
    let multilayer_native_fingerprint = current.metadata.as_ref()
        .and_then(|metadata| metadata.get("artifact_layout"))
        .filter(|_| is_fdm)
        .and_then(multilayer_native_carrier_fingerprint)
        .map(|(fingerprint, _)| fingerprint);
    LiveFieldDomainIdentity {
        generation_id: domain_generation_id(current),
        mesh_revision: current.mesh_revision,
        fem_topology_fingerprint: current.fem_mesh.as_ref().filter(|_| !is_fdm)
            .map(|mesh| mesh.topology_fingerprint().to_owned()),
        fdm_grid,
        multilayer_native_fingerprint,
    }
}

fn current_domain_quantities(current: &SessionStateResponse) -> impl Iterator<Item = String> + '_ {
    current.latest_fields.entries().map(|(quantity, _)| quantity)
        .chain(current.preview_cache.iter().map(|(quantity, _)| quantity))
        .chain(current.field_publication_bundles.keys())
        .cloned()
        .chain(std::iter::once("m".to_owned()))
}

fn apply_current_live_snapshot_in_place(
    current: &mut SessionStateResponse,
    mut req: CurrentLiveSnapshotRequest,
    drop_live_magnetization: bool,
    reinitialization: Option<&fullmag_session::mesh_operation::MeshCommandOutcome>,
) -> Result<(), ApiError> {
    let apply_start = std::time::Instant::now();
    if crate::live_authored_damping::publication_revision(current).is_some() {
        discard_solver_damping_previews(req.live_state.as_mut(), req.preview_fields.as_mut());
    }
    if req.latest_scalar_row.is_some() {
        reject_unbound_accepted_scalar_row(current)?;
    }
    if let Some(live_state) = req.live_state.as_ref() {
        live_state
            .latest_step
            .validate_record_kind()
            .map_err(|error| ApiError::bad_request(format!("invalid live step record: {error}")))?;
    }
    if let Some(row) = req.latest_scalar_row.as_ref() {
        row.validate_record_kind()
            .map_err(|error| ApiError::bad_request(format!("invalid scalar row: {error}")))?;
    }
    if matches!(
        validate_terminal_field_replacement(
            current,
            req.replace_latest_fields,
            req.latest_fields.as_ref(),
            req.field_generation.as_ref(),
            req.clear_preview_cache,
        )?,
        TerminalFieldReplacementAdmission::Duplicate
    ) {
        return Ok(());
    }
    let publishes_domain = reinitialization.is_some() || req.metadata.is_some()
        || req.fem_mesh.is_some()
        || req.live_state.as_ref().is_some_and(|live| live.latest_step.fem_mesh.is_some());
    let domain_fence = publishes_domain.then(|| LiveDomainPublicationFence::capture(current));
    let mut affected_field_quantities = BTreeSet::new();
    if publishes_domain {
        affected_field_quantities.extend(current_domain_quantities(current));
    }
    if let Some(latest_fields) = req.latest_fields.as_ref() {
        affected_field_quantities.extend(
            latest_fields
                .entries()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if req.replace_latest_fields {
        affected_field_quantities.extend(
            current
                .latest_fields
                .entries()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if req.clear_preview_cache {
        affected_field_quantities.extend(
            current
                .preview_cache
                .iter()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if let Some(preview_fields) = req.preview_fields.as_ref() {
        affected_field_quantities.extend(preview_fields.iter().map(|field| field.quantity.clone()));
    }
    if let Some(preview_field) = current
        .live_state
        .as_ref()
        .and_then(|live_state| live_state.latest_step.preview_field.as_ref())
    {
        affected_field_quantities.insert(preview_field.quantity.clone());
    }
    if req.live_state.is_some() || req.fem_mesh.is_some() {
        affected_field_quantities.insert("m".to_string());
    }
    if let Some(live_state) = req.live_state.as_ref() {
        if let Some(preview_field) = live_state.latest_step.preview_field.as_ref() {
            affected_field_quantities.insert(preview_field.quantity.clone());
        }
    }
    let previous_field_sources =
        capture_effective_field_sources(current, &affected_field_quantities);
    let previous_stage_execution = current.stage_execution.clone();
    let mut flags = CurrentLiveApplyFlags {
        has_metadata: req.metadata.is_some(),
        has_latest_fields: req.latest_fields.is_some(),
        has_preview_fields: req.preview_fields.is_some(),
        has_run: req.run.is_some(),
        has_scalar_row: req.latest_scalar_row.is_some(),
        clear_preview_cache: req.clear_preview_cache,
    };

    if let Some(session) = req.session {
        current.session = session;
    }
    current.session.session_id = req.session_id.clone();

    if let Some(status) = req.session_status {
        current.session.status = status;
    }
    let embedded_mesh = req.live_state.as_mut().and_then(|live| live.latest_step.fem_mesh.take());
    if let Some(fem_mesh) = embedded_mesh {
        apply_fem_mesh_update(current, fem_mesh);
    }
    if let Some(fem_mesh) = req.fem_mesh {
        apply_fem_mesh_update(current, fem_mesh);
    }
    let mut validated_grid_generation = None;
    if let Some(mut metadata) = req.metadata {
        if let Some(revision) = metadata.as_object_mut()
            .and_then(|object| object.remove("prepared_grid_scene_revision"))
        {
            let receipt = req.mesh_workspace.as_ref()
                .and_then(|workspace| workspace.get("last_build_summary"));
            let revision = revision.as_u64()
                .ok_or_else(|| ApiError::bad_request("invalid prepared grid scene revision"))?;
            let plan = &metadata["execution_plan"]["backend_plan"];
            let certificate = &plan["grid_certificate"];
            let receipt_matches = receipt.is_some_and(|summary| {
                summary["status"] == "completed"
                    && summary["source_scene_revision"].as_u64() == Some(revision)
                    && certificate.is_object()
                    && &summary["grid_certificate"] == certificate
                    && serde_json::from_value::<fullmag_ir::FdmGridCertificateIR>(certificate.clone())
                        .is_ok_and(|certificate| certificate.validate().is_ok())
            });
            if current.scene_document.as_ref().map(|scene| scene.revision) != Some(revision)
                || !receipt_matches
                || !matches!(plan["kind"].as_str(), Some("fdm" | "fdm_multilayer"))
            {
                return Err(ApiError::conflict(
                    "prepared grid no longer matches the current scene and build receipt",
                ));
            }
            validated_grid_generation = receipt.and_then(|summary| {
                summary["mesh_summary"]["generation_id"].as_str().map(str::to_owned)
            });
            crate::live_authored_damping::retire_for_prepared_domain(current);
            // A grid-only receipt updates the prepared domain. Keep the session and
            // run metadata owned by the API, as for canonical scene preparation.
            let patch = metadata.as_object_mut().expect("grid revision came from an object");
            if let Some(previous) = current.metadata.as_ref().and_then(|meta| meta.as_object()) {
                for (key, value) in previous {
                    if !patch.contains_key(key)
                        && !matches!(key.as_str(), "magnetic_state_present" | "antenna_domain_publication")
                    {
                        patch.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        apply_current_live_metadata(current, metadata);
    }
    flags.clear_preview_cache |= domain_fence.is_some_and(|fence| {
        if reinitialization.is_some_and(|reset| {
            let generation = validated_grid_generation.as_ref().or_else(|| {
                current.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.as_ref())
            });
            generation == reset.mesh_generation_id.as_ref()
        }) {
            fence.retire_previous_fields(current);
            true
        } else {
            fence.retire_if_replaced(current)
        }
    });
    if drop_live_magnetization {
        drop_large_current_field_carriers(current);
    }
    apply_frozen_spins_runtime_status(current, req.frozen_spins_runtime_status.take());
    if let Some(mesh_workspace) = req.mesh_workspace {
        apply_mesh_workspace_update(current, mesh_workspace);
    }
    merge_simulation_preparation(
        current, req.simulation_preparation, req.run.as_ref().map(|run| run.run_id.as_str()),
    );
    if let Some(mut stage_execution) = req.stage_execution {
        merge_stage_execution_linkage(current.stage_execution.as_ref(), &mut stage_execution);
        current.stage_execution = Some(stage_execution);
        if stage_execution_changed(
            previous_stage_execution.as_ref(),
            current.stage_execution.as_ref(),
        ) {
            bump_stage_execution_revision(current);
        }
    }
    if let Some(run) = req.run {
        current.session.run_id = run.run_id.clone();
        current.session.artifact_dir = run.artifact_dir.clone();
        current.run = Some(run);
    }
    if let Some(mut live_state) = req.live_state {
        if current.run.is_none() && current.session.status == "bootstrapping" {
            current.session.status = live_state.status.clone();
        }
        if drop_live_magnetization {
            live_state.latest_step.magnetization = None;
            drop_large_current_field_carriers(current);
        }
        current.live_state = Some(live_state);
    }
    if let Some(coupled_checkpoint) = req.coupled_checkpoint {
        current.coupled_checkpoint = Some(coupled_checkpoint);
    }
    if let Some(row) = req.latest_scalar_row.as_mut() {
        bind_scalar_observation_frame(current, row);
    }
    if let Some(latest_fields) = req.latest_fields.as_mut() {
        if drop_live_magnetization {
            drop_large_live_field_carriers(latest_fields, false);
        }
        bind_latest_field_observation_frames_with_candidate(
            current,
            latest_fields,
            req.latest_scalar_row.as_ref(),
            None,
        )?;
    }
    if let Some(preview_fields) = req.preview_fields.as_ref() {
        validate_preview_field_sources(current, preview_fields, req.latest_scalar_row.as_ref())?;
    }
    if let Some(row) = req.latest_scalar_row {
        current.upsert_scalar_row_with_cache(row);
    }
    if let Some(mut latest_fields) = req.latest_fields {
        if req.replace_latest_fields {
            if crate::live_authored_damping::publication_revision(current).is_some() {
                latest_fields.retain_quantity_from(&current.latest_fields, "mat_alpha");
            }
            current.latest_fields = latest_fields;
        } else {
            merge_latest_fields(&mut current.latest_fields, latest_fields);
        }
    }
    if drop_live_magnetization {
        drop_large_current_field_carriers(current);
    }
    if req.replace_latest_fields {
        if let Some(generation) = req.field_generation.as_ref() {
            current
                .terminal_field_generations
                .insert(generation.run_id.clone(), generation.sequence);
        }
        current.accepted_terminal_field_generation = req.field_generation;
    }
    if req.clear_preview_cache {
        current.preview_cache.clear_fields();
    }
    // Promote the active preview field into preview_cache so that API
    // query handlers (get_field_meta, get_field_vector, etc.) can find
    // it.  Without this, the field is only reachable via
    // live_state.latest_step.preview_field, which those handlers do not
    // consult, causing a 404 when the user switches to a non-"m" quantity.
    // This runs after a cache clear but before the explicit preview-field
    // batch. The latter is the terminal/cache-authoritative channel and must
    // win an equal-generation conflict with a carried active field.
    if !req.replace_latest_fields {
        if let Some(preview_field) = current.live_state.as_ref().and_then(|ls| {
            ls.latest_step
                .is_physical_observation()
                .then(|| ls.latest_step.preview_field.clone())
                .flatten()
        }) {
            validate_preview_field_sources(
                current,
                std::slice::from_ref(&preview_field),
                None,
            )?;
            merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field]);
        }
    }
    if let Some(preview_fields) = req.preview_fields {
        merge_authoritative_cached_preview_fields(&mut current.preview_cache, preview_fields);
    }
    if let Some(engine_log) = req.engine_log {
        current.engine_log = engine_log;
    }
    let profile_visibility_start = std::time::Instant::now();
    if let Some(mut solver_profile) = req.solver_profile {
        if solver_profile.timestep_qualification.is_none() {
            solver_profile.timestep_qualification =
                current.solver_profile.timestep_qualification.clone();
        }
        current.solver_profile = solver_profile;
        annotate_solver_profile_api_visibility(
            &mut current.solver_profile,
            profile_visibility_start
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX)) as u64,
        );
    }
    apply_effective_field_source_delta(current, previous_field_sources);

    let result = finalize_current_live_apply(current, flags);
    if result.is_ok() {
        affected_field_quantities.retain(|quantity| {
            !current.field_publication_bundles.get(quantity)
                .is_some_and(|bundle| bundle.field.artifact_field_locator.is_some())
        });
        refresh_accepted_field_publication_bundles(current, &affected_field_quantities)?;
        annotate_solver_profile_publisher_apply(
            &mut current.solver_profile,
            apply_start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
        );
    }
    result
}

pub(crate) fn apply_current_live_session_frame(
    current: &mut SessionStateResponse,
    frame: CurrentLiveSessionFrameRequest,
) -> Result<(), ApiError> {
    let previous_stage_execution = current.stage_execution.clone();
    let domain_fence = frame.metadata.is_some().then(|| LiveDomainPublicationFence::capture(current));
    let previous_field_sources = domain_fence.as_ref().map(|_| {
        capture_effective_field_sources(current, &current_domain_quantities(current).collect())
    });
    let mut flags = CurrentLiveApplyFlags {
        has_metadata: frame.metadata.is_some(),
        has_run: frame.run.is_some(),
        ..CurrentLiveApplyFlags::default()
    };

    if let Some(session) = frame.session {
        current.session = session;
    }
    current.session.session_id = frame.session_id;

    if let Some(status) = frame.session_status {
        current.session.status = status;
    }
    if let Some(metadata) = frame.metadata {
        apply_current_live_metadata(current, metadata);
    }
    if let Some(mesh_workspace) = frame.mesh_workspace {
        apply_mesh_workspace_update(current, mesh_workspace);
    }
    merge_simulation_preparation(
        current, frame.simulation_preparation, frame.run.as_ref().map(|run| run.run_id.as_str()),
    );
    if let Some(mut stage_execution) = frame.stage_execution {
        merge_stage_execution_linkage(current.stage_execution.as_ref(), &mut stage_execution);
        current.stage_execution = Some(stage_execution);
        if stage_execution_changed(
            previous_stage_execution.as_ref(),
            current.stage_execution.as_ref(),
        ) {
            bump_stage_execution_revision(current);
        }
    }
    if let Some(run) = frame.run {
        current.session.run_id = run.run_id.clone();
        current.session.artifact_dir = run.artifact_dir.clone();
        current.run = Some(run);
    }

    flags.clear_preview_cache = domain_fence.is_some_and(|fence| fence.retire_if_replaced(current));
    if let Some(previous_field_sources) = previous_field_sources {
        apply_effective_field_source_delta(current, previous_field_sources);
    }
    finalize_current_live_apply(current, flags)
}

#[cfg(test)]
pub(crate) fn apply_current_live_runtime_frame(
    current: &mut SessionStateResponse,
    frame: CurrentLiveRuntimeFrameRequest,
) -> Result<(), ApiError> {
    apply_current_live_runtime_frame_with_options(current, frame, false)
}

pub(crate) fn apply_current_live_runtime_frame_with_options(
    current: &mut SessionStateResponse,
    frame: CurrentLiveRuntimeFrameRequest,
    drop_live_magnetization: bool,
) -> Result<(), ApiError> {
    let mut candidate = current.clone();
    apply_current_live_runtime_frame_in_place(&mut candidate, frame, drop_live_magnetization)?;
    *current = candidate;
    Ok(())
}

fn runtime_frame_has_qualified_live_magnetization(
    current: &SessionStateResponse,
    live_state: Option<&LiveState>,
    fem_mesh: Option<&fullmag_runner::FemMeshPayload>,
) -> bool {
    let Some(mut live_state) = live_state.cloned() else {
        return false;
    };
    let mut candidate = current.clone();
    if let Some(mesh) = live_state.latest_step.fem_mesh.take() {
        apply_fem_mesh_update(&mut candidate, mesh);
    }
    if let Some(mesh) = fem_mesh {
        apply_fem_mesh_update(&mut candidate, mesh.clone());
    }
    candidate.live_state = Some(live_state);
    qualified_live_magnetization(&candidate).is_some()
}

fn runtime_frame_preserves_current_m_domain(
    current: &SessionStateResponse,
    live_state: Option<&LiveState>,
    fem_mesh: Option<&fullmag_runner::FemMeshPayload>,
) -> bool {
    let mut candidate = current.clone();
    if let Some(mesh) = live_state.and_then(|state| state.latest_step.fem_mesh.as_ref()) {
        apply_fem_mesh_update(&mut candidate, mesh.clone());
    }
    if let Some(mesh) = fem_mesh {
        apply_fem_mesh_update(&mut candidate, mesh.clone());
    }
    candidate.mesh_revision == current.mesh_revision
        && domain_generation_id(&candidate) == domain_generation_id(current)
}

fn runtime_frame_has_older_selected_live_magnetization(
    current: &SessionStateResponse,
    frame: &CurrentLiveRuntimeFrameRequest,
    has_qualified_incoming_m: bool,
) -> bool {
    if !has_qualified_incoming_m || frame.session_id != current.session.session_id {
        return false;
    }
    if current.run.as_ref().is_some_and(|run| {
        run.session_id != current.session.session_id || run.run_id != current.session.run_id
    }) {
        return false;
    }
    let Some(incoming_live_state) = frame.live_state.as_ref() else {
        return false;
    };
    if !incoming_live_state.latest_step.is_physical_observation() {
        return false;
    }
    if !matches!(
        resolved_current_field_source(current, "m", 3),
        Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. })
    ) {
        return false;
    }
    let Some((_, _, selected_step)) = qualified_live_magnetization(current) else {
        return false;
    };
    if incoming_live_state.latest_step.step >= selected_step {
        return false;
    }
    let Some(selected_frame) = resolved_current_field_observation_frame(current, "m", 3) else {
        return false;
    };
    accepted_m_frame_matches_current_domain(current, &selected_frame)
        && runtime_frame_preserves_current_m_domain(
            current,
            Some(incoming_live_state),
            frame.fem_mesh.as_ref(),
        )
}

fn preserve_selected_live_magnetization_before_runtime_update(
    current: &mut SessionStateResponse,
) -> Result<bool, ApiError> {
    if !matches!(
        resolved_current_field_source(current, "m", 3),
        Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. })
    ) {
        return Ok(false);
    }
    let Some((values, grid, source_step)) = qualified_live_magnetization(current) else {
        return Ok(false);
    };
    let Some(source_frame) = resolved_current_field_observation_frame(current, "m", 3) else {
        return Ok(false);
    };
    let state = current
        .live_state
        .as_ref()
        .expect("qualified live magnetization requires live state");
    let source_time_seconds = state.latest_step.time;
    if source_frame.source_step != source_step
        || source_frame.source_time_seconds != Some(source_time_seconds)
    {
        return Ok(false);
    }
    let values_by_point = values
        .chunks_exact(3)
        .map(|point| [point[0], point[1], point[2]])
        .collect::<Vec<_>>();
    let mut latest_fields = LatestFields::default();
    latest_fields.insert(
        "m".to_string(),
        json!({
            "values": values_by_point,
            "source_step": source_step,
            "source_time_seconds": source_time_seconds,
            "materialized_at_unix_ms": state.updated_at_unix_ms.min(u64::MAX as u128) as u64,
            "layout": { "grid_cells": grid }
        }),
    );
    bind_latest_field_observation_frames(current, &mut latest_fields)?;
    merge_latest_fields(&mut current.latest_fields, latest_fields);
    Ok(true)
}

fn apply_current_live_runtime_frame_in_place(
    current: &mut SessionStateResponse,
    mut frame: CurrentLiveRuntimeFrameRequest,
    drop_live_magnetization: bool,
) -> Result<(), ApiError> {
    if crate::live_authored_damping::publication_revision(current).is_some() {
        discard_solver_damping_previews(frame.live_state.as_mut(), None);
    }
    if let Some(live_state) = frame.live_state.as_ref() {
        live_state
            .latest_step
            .validate_record_kind()
            .map_err(|error| ApiError::bad_request(format!("invalid live step record: {error}")))?;
    }
    let apply_start = std::time::Instant::now();
    let standalone_antenna_lead_inspection = is_standalone_antenna_lead_inspection(current);
    let publishes_domain = frame.fem_mesh.is_some()
        || frame.live_state.as_ref().is_some_and(|live| live.latest_step.fem_mesh.is_some());
    let domain_fence = publishes_domain.then(|| LiveDomainPublicationFence::capture(current));
    let mut affected_field_quantities = BTreeSet::new();
    if publishes_domain {
        affected_field_quantities.extend(current_domain_quantities(current));
    }
    if let Some(preview_field) = current
        .live_state
        .as_ref()
        .and_then(|live_state| live_state.latest_step.preview_field.as_ref())
    {
        affected_field_quantities.insert(preview_field.quantity.clone());
    }
    if frame.live_state.is_some() || frame.fem_mesh.is_some() {
        affected_field_quantities.insert("m".to_string());
    }
    if let Some(live_state) = frame.live_state.as_ref() {
        if let Some(preview_field) = live_state.latest_step.preview_field.as_ref() {
            affected_field_quantities.insert(preview_field.quantity.clone());
        }
    }
    let previous_field_sources =
        capture_effective_field_sources(current, &affected_field_quantities);
    let previous_domain_generation_id = domain_generation_id(current);
    let previous_mesh_revision = current.mesh_revision;
    let frame_fem_mesh_changes_identity = frame
        .fem_mesh
        .as_ref()
        .filter(|mesh| is_solver_domain_fem_mesh(mesh))
        .is_some_and(|mesh| {
            current.fem_mesh.as_ref().is_none_or(|current_mesh| {
                fem_mesh_identity(current_mesh) != fem_mesh_identity(mesh)
                    || current_mesh.generation_id.as_deref() != mesh.generation_id.as_deref()
            })
        });
    let has_qualified_incoming_m = runtime_frame_has_qualified_live_magnetization(
        current,
        frame.live_state.as_ref(),
        frame.fem_mesh.as_ref(),
    );
    let older_live_m_replay =
        runtime_frame_has_older_selected_live_magnetization(current, &frame, has_qualified_incoming_m);
    if !drop_live_magnetization
        && frame.session_id == current.session.session_id
        && (!has_qualified_incoming_m || older_live_m_replay)
        && (frame.live_state.is_some() || frame.fem_mesh.is_some())
    {
        preserve_selected_live_magnetization_before_runtime_update(current)?;
    }
    if let Some(previous_preview) = current.live_state.as_ref().and_then(|live_state| {
        live_state
            .latest_step
            .is_physical_observation()
            .then(|| live_state.latest_step.preview_field.clone())
            .flatten()
    }) {
        if let Some(frame) = accepted_preview_observation_frame(current, &previous_preview, None) {
            current
                .preview_cache
                .remember_accepted_source(&previous_preview, frame);
        }
    }
    let embedded_mesh = frame.live_state.as_mut().and_then(|live| live.latest_step.fem_mesh.take());
    if let Some(fem_mesh) = embedded_mesh {
        apply_fem_mesh_update(current, fem_mesh);
    }
    if let Some(fem_mesh) = frame.fem_mesh {
        apply_fem_mesh_update(current, fem_mesh);
    }
    let domain_replaced = domain_fence.is_some_and(|fence| fence.retire_if_replaced(current));
    apply_frozen_spins_runtime_status(current, frame.frozen_spins_runtime_status);
    if let Some(mut live_state) = frame.live_state {
        if current.run.is_none() && current.session.status == "bootstrapping" {
            current.session.status = live_state.status.clone();
        }
        if !has_qualified_incoming_m {
            live_state.latest_step.magnetization = None;
        }
        // Carry the prior mesh-generation hint only while mesh identity remains
        // stable. The accepted preview source is still preserved independently.
        // Magnetization is preserved in latest_fields with its original frame.
        if let Some(prev) = current.live_state.as_ref() {
            if live_state.latest_step.fem_mesh_generation_id.is_none()
                && previous_mesh_revision == current.mesh_revision
                && previous_domain_generation_id == domain_generation_id(current)
                && !frame_fem_mesh_changes_identity
            {
                live_state.latest_step.fem_mesh_generation_id =
                    prev.latest_step.fem_mesh_generation_id.clone();
            }
            let m_domain_changed = previous_mesh_revision != current.mesh_revision
                || previous_domain_generation_id != domain_generation_id(current)
                || frame_fem_mesh_changes_identity;
            if live_state.latest_step.is_physical_observation()
                && live_state.latest_step.preview_field.is_none()
            {
                let previous_preview = prev
                    .latest_step
                    .is_physical_observation()
                    .then(|| prev.latest_step.preview_field.clone())
                    .flatten();
                if previous_preview
                    .as_ref()
                    .is_none_or(|preview| preview.quantity != "m" || !m_domain_changed)
                {
                    live_state.latest_step.preview_field = previous_preview;
                }
            }
        }
        if drop_live_magnetization {
            live_state.latest_step.magnetization = None;
            drop_large_current_field_carriers(current);
        }
        // Promote the active preview field into preview_cache so that API
        // query handlers (get_field_meta, get_field_vector, etc.) can find
        // it — same rationale as in apply_current_live_snapshot.
        let active_preview = live_state
            .latest_step
            .is_physical_observation()
            .then(|| live_state.latest_step.preview_field.clone())
            .flatten();
        current.live_state = Some(live_state);
        if let Some(preview_field) = active_preview {
            // Standalone inspection is finalized as a nonmagnetic read model
            // below. Its transient preview is not an accepted public source,
            // so do not validate or promote it before finalization removes it.
            if !standalone_antenna_lead_inspection {
                validate_preview_field_sources(
                    current,
                    std::slice::from_ref(&preview_field),
                    None,
                )?;
                merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field]);
            }
        }
    }
    if let Some(engine_log) = frame.engine_log {
        current.engine_log = engine_log;
    }
    let profile_visibility_start = std::time::Instant::now();
    if let Some(mut solver_profile) = frame.solver_profile {
        if solver_profile.timestep_qualification.is_none() {
            solver_profile.timestep_qualification =
                current.solver_profile.timestep_qualification.clone();
        }
        current.solver_profile = solver_profile;
        annotate_solver_profile_api_visibility(
            &mut current.solver_profile,
            profile_visibility_start
                .elapsed()
                .as_nanos()
                .min(u128::from(u64::MAX)) as u64,
        );
    }
    apply_effective_field_source_delta(current, previous_field_sources);

    finalize_current_live_apply(
        current,
        CurrentLiveApplyFlags {
            clear_preview_cache: domain_replaced,
            ..CurrentLiveApplyFlags::default()
        },
    )?;
    annotate_solver_profile_publisher_apply(
        &mut current.solver_profile,
        apply_start.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64,
    );
    if affected_field_quantities.contains("m") {
        let mut affected_magnetization = BTreeSet::new();
        affected_magnetization.insert("m".to_string());
        refresh_accepted_field_publication_bundles(current, &affected_magnetization)
    } else {
        Ok(())
    }
}

/// Change the Live buffer owner on an authenticated stage/attempt change.
pub(crate) fn select_current_accepted_scalar_series(
    current: &mut SessionStateResponse,
    run_id: &str,
    identity: Option<&crate::types::AcceptedLiveScalarIdentity>,
) -> bool {
    let previous = current.latest_scalar_source.as_ref()
        .and_then(|source| source.series.as_ref())
        .map(|series| &series.identity);
    if previous == identity || (identity.is_none() && previous.is_some_and(|old| old.run_id == run_id)) {
        return false;
    }
    let source = current.latest_scalar_source.get_or_insert_with(Default::default);
    source.series = identity.map(|identity| crate::types::CurrentScalarSeries {
        identity: identity.clone(),
        row_revisions: Vec::new(),
    });
    source.public_source = None;
    source.accepted_live_identity = None;
    source.active_live_identity = None;
    current.scalar_revision = next_revision(current.scalar_revision);
    current.clear_scalar_rows_with_cache();
    true
}

fn reject_unbound_accepted_scalar_row(current: &SessionStateResponse) -> Result<(), ApiError> {
    if crate::live_authored_initial_state::current_publication(current).is_some() {
        return Err(ApiError::conflict("stale_authored_initial_state_replacement"));
    }
    if current.latest_scalar_source.as_ref().is_some_and(|source| source.series.is_some()) {
        return Err(ApiError::conflict_with_code(
            "scalar_series_source_mismatch",
            "accepted scalar observations require the verified Study series",
        ));
    }
    Ok(())
}

pub(crate) fn apply_current_live_scalar_frame(
    current: &mut SessionStateResponse,
    frame: CurrentLiveScalarFrameRequest,
) -> Result<(), ApiError> {
    if frame.latest_scalar_row.is_some() {
        reject_unbound_accepted_scalar_row(current)?;
    }
    apply_current_live_scalar_row(current, frame.latest_scalar_row)
}

pub(crate) fn apply_current_live_accepted_scalar_row(
    current: &mut SessionStateResponse,
    identity: &crate::types::AcceptedLiveScalarIdentity,
    row: ScalarRow,
) -> Result<(), ApiError> {
    let series = current.latest_scalar_source.as_ref().and_then(|source| source.series.as_ref());
    if !series.is_some_and(|series| {
        series.identity == *identity && series.row_revisions.len() == current.scalar_rows.len()
    }) {
        return Err(ApiError::conflict_with_code(
            "scalar_series_source_mismatch",
            "accepted scalar sample differs from the current series",
        ));
    }
    let previous_revision = current.scalar_revision;
    apply_current_live_scalar_row(current, Some(row))?;
    if current.scalar_revision != previous_revision {
        let series = current.latest_scalar_source.as_mut().and_then(|source| source.series.as_mut())
            .expect("the verified series is retained while applying its scalar sample");
        series.row_revisions.resize(current.scalar_rows.len(), current.scalar_revision);
        if let Some(revision) = series.row_revisions.last_mut() {
            *revision = current.scalar_revision;
        }
    }
    Ok(())
}

fn apply_current_live_scalar_row(
    current: &mut SessionStateResponse,
    mut row: Option<ScalarRow>,
) -> Result<(), ApiError> {
    if let Some(row) = row.as_mut() {
        row.validate_record_kind()
            .map_err(|error| ApiError::bad_request(format!("invalid scalar row: {error}")))?;
        bind_scalar_observation_frame(current, row);
    }
    if let Some(row) = row {
        current.upsert_scalar_row_with_cache(row);
    }

    finalize_current_live_apply(
        current,
        CurrentLiveApplyFlags {
            has_scalar_row: true,
            ..CurrentLiveApplyFlags::default()
        },
    )?;
    let mut affected_quantities = BTreeSet::new();
    affected_quantities.insert("m".to_string());
    refresh_accepted_field_publication_bundles(current, &affected_quantities)
}

pub(crate) fn apply_current_live_field_frame(
    current: &mut SessionStateResponse,
    frame: CurrentLiveFieldFrameRequest,
) -> Result<(), ApiError> {
    let mut candidate = current.clone();
    apply_current_live_field_frame_in_place(&mut candidate, frame, None, None)?;
    *current = candidate;
    Ok(())
}

/// Apply a field carrier whose observation identity was verified from an
/// immutable accepted Study output.  Accepted Study workers may publish a
/// magnetization carrier before the legacy scalar-row stream exists, so the
/// normal live-frame applicator cannot infer an observation frame from the
/// current solver callback.  The caller still supplies the complete frame
/// identity; this helper applies all ordinary field-source/revision guards.
pub(crate) fn apply_current_live_accepted_field_frame(
    current: &mut SessionStateResponse,
    frame: CurrentLiveFieldFrameRequest,
    accepted_source_frame: crate::schemas::common::AcceptedObservationFrameRef,
) -> Result<(), ApiError> {
    let mut candidate = current.clone();
    apply_current_live_field_frame_in_place(&mut candidate, frame, Some(&accepted_source_frame), None)?;
    *current = candidate;
    Ok(())
}

fn discard_solver_damping_previews(
    live: Option<&mut LiveState>,
    previews: Option<&mut Vec<LivePreviewField>>,
) {
    if let Some(live) = live {
        if live.latest_step.preview_field.as_ref().is_some_and(|field| field.quantity == "mat_alpha") {
            live.latest_step.preview_field = None;
        }
    }
    if let Some(previews) = previews {
        previews.retain(|field| field.quantity != "mat_alpha");
    }
}

/// Publish the authored coefficient against the same revision used by binary
/// samples and catalog subscribers. A missing carrier retires the old samples.
pub(crate) fn replace_authored_damping(current: &mut SessionStateResponse, field: Option<Value>) {
    current.latest_fields.remove("mat_alpha");
    discard_solver_damping_previews(current.live_state.as_mut(), None);
    current.preview_cache.forget_quantity("mat_alpha");
    current.field_publication_bundles.remove("mat_alpha");
    bump_field_sample_revision(current, "mat_alpha", None);
    bump_field_catalog_revision(current);
    if let Some(mut field) = field {
        field["field_revision"] = current.field_quantity_revisions["mat_alpha"].into();
        current.latest_fields.insert("mat_alpha".into(), field);
    }
    if matches!(current.preview.as_ref(), Some(PreviewState::Spatial(view)) if view.quantity == "mat_alpha") {
        current.preview = None;
    }
}

/// A reset awaiting a qualified carrier must not expose the previous
/// solver's vectors or derived quantities as the new initial state.
pub(crate) fn invalidate_live_magnetization_preview(current: &mut SessionStateResponse) {
    let authored_alpha = crate::live_authored_damping::publication_revision(current).is_some();
    let removed: Vec<_> = current.latest_fields.entries()
        .filter(|(quantity, value)| !(authored_alpha && *quantity == "mat_alpha") && value.get("artifact_field_locator").is_none())
        .map(|(quantity, _)| quantity.clone())
        .collect();
    let mut quantities: BTreeSet<_> = removed.iter().cloned().collect();
    quantities.extend(current.preview_cache.iter().map(|(quantity, _)| quantity.clone()));
    if current.live_state.as_ref().is_some_and(|state| state.latest_step.magnetization.is_some()) {
        quantities.insert(fullmag_quantities::QuantityId::M.as_str().to_owned());
    }
    for quantity in removed {
        current.latest_fields.remove(&quantity);
    }
    current.preview_cache.clear_fields();
    current.field_publication_bundles.retain(|quantity, bundle| {
        if bundle.field.artifact_field_locator.is_some() {
            true
        } else {
            quantities.insert(quantity.clone());
            false
        }
    });
    for quantity in &quantities {
        bump_field_sample_revision(current, quantity, None);
    }
    if !quantities.is_empty() {
        bump_field_catalog_revision(current);
    }
    if !current.scalar_rows.is_empty() || current.latest_scalar_source.is_some() {
        current.latest_scalar_source = None;
        current.scalar_revision = next_revision(current.scalar_revision);
        current.clear_scalar_rows_with_cache();
    }
    current.live_state = None;
    current.preview = None;
    current.authored_initial_state = None;
    current.coupled_checkpoint = None;
    current.simulation_preparation = None;
}

/// Retire prior solver H publications when a new accepted stage M0 is bound.
/// Immutable artifact fields normally survive domain replacement, but they
/// are still the previous stage's observation when the grid is unchanged.
pub(crate) fn retire_previous_solver_h_fields(current: &mut SessionStateResponse) {
    let mut retired = BTreeSet::new();
    retired.extend(
        current
            .latest_fields
            .entries()
            .filter(|(quantity, _)| quantity.starts_with("H_"))
            .map(|(quantity, _)| quantity.clone()),
    );
    retired.extend(
        current
            .field_publication_bundles
            .keys()
            .filter(|quantity| quantity.starts_with("H_"))
            .cloned(),
    );
    if retired.is_empty() {
        return;
    }

    for quantity in retired {
        current.latest_fields.remove(&quantity);
        current.field_publication_bundles.remove(&quantity);
        current.preview_cache.forget_quantity(&quantity);
        bump_field_sample_revision(current, &quantity, None);
    }
    bump_field_catalog_revision(current);
}

pub(crate) fn apply_current_live_authored_initial_state(
    current: &mut SessionStateResponse,
    publication: crate::live_authored_initial_state::AuthoredInitialStatePublication,
    fields: LatestFields,
) -> Result<(), ApiError> {
    if crate::live_authored_initial_state::qualifies_frame(current, &publication.frame)
        && current.latest_fields.get("m").is_some_and(|field| latest_field_source_is_qualified(current, "m", field))
    {
        return Ok(());
    }
    let mut candidate = current.clone();
    let accepted_frame = publication.frame.clone();
    let request = CurrentLiveFieldFrameRequest {
        session_id: current.session.session_id.clone(),
        latest_fields: Some(fields),
        replace_latest_fields: false,
        field_generation: None,
        preview_fields: None,
        clear_preview_cache: true,
    };
    apply_current_live_field_frame_in_place(
        &mut candidate, request, Some(&accepted_frame), Some(publication),
    )?;
    *current = candidate;
    Ok(())
}

/// Apply a field frame directly to a disposable candidate snapshot that the
/// caller built outside the live-state lock and will publish only after its
/// own fence check. On error the candidate may be partially updated and must
/// be discarded; this avoids a second full-snapshot clone on large domains.
pub(crate) fn apply_current_live_field_frame_to_candidate(
    candidate: &mut SessionStateResponse,
    frame: CurrentLiveFieldFrameRequest,
    accepted_source_frame: Option<&crate::schemas::common::AcceptedObservationFrameRef>,
) -> Result<(), ApiError> {
    apply_current_live_field_frame_in_place(candidate, frame, accepted_source_frame, None)
}

fn apply_current_live_field_frame_in_place(
    current: &mut SessionStateResponse,
    mut frame: CurrentLiveFieldFrameRequest,
    accepted_source_frame: Option<&crate::schemas::common::AcceptedObservationFrameRef>,
    authored_publication: Option<crate::live_authored_initial_state::AuthoredInitialStatePublication>,
) -> Result<(), ApiError> {
    if crate::live_authored_damping::publication_revision(current).is_some() {
        discard_solver_damping_previews(None, frame.preview_fields.as_mut());
    }
    if accepted_source_frame.is_some_and(|frame| frame.authored_initial_state.is_none())
        && crate::live_authored_initial_state::supersedes_run(current, &current.session.run_id)
    {
        return Err(ApiError::conflict("stale_authored_initial_state_replacement"));
    }
    if matches!(
        validate_terminal_field_replacement(
            current,
            frame.replace_latest_fields,
            frame.latest_fields.as_ref(),
            frame.field_generation.as_ref(),
            frame.clear_preview_cache,
        )?,
        TerminalFieldReplacementAdmission::Duplicate
    ) {
        return Ok(());
    }
    let solver_replaces_prepared_m = current.authored_initial_state.is_some()
        && accepted_source_frame.is_some_and(|frame| frame.authored_initial_state.is_none())
        && frame.latest_fields.as_ref().is_some_and(|fields| fields.get("m").is_some());
    let mut affected_field_quantities = BTreeSet::new();
    if let Some(latest_fields) = frame.latest_fields.as_ref() {
        affected_field_quantities.extend(
            latest_fields
                .entries()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if frame.replace_latest_fields || authored_publication.is_some() || solver_replaces_prepared_m {
        affected_field_quantities.extend(
            current
                .latest_fields
                .entries()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if frame.clear_preview_cache {
        affected_field_quantities.extend(
            current
                .preview_cache
                .iter()
                .map(|(quantity, _)| quantity.clone()),
        );
    }
    if let Some(preview_fields) = frame.preview_fields.as_ref() {
        affected_field_quantities.extend(preview_fields.iter().map(|field| field.quantity.clone()));
    }
    let previous_field_sources =
        capture_effective_field_sources(current, &affected_field_quantities);
    if let Some(publication) = authored_publication {
        let stale_quantities = current.latest_fields.entries()
            .filter(|(quantity, value)| {
                value.get("artifact_field_locator").is_none()
                    && !(*quantity == "mat_alpha" && crate::live_authored_damping::publication_revision(current).is_some())
                    && !authored_material_field_matches(current, quantity, value)
            })
            .map(|(quantity, _)| quantity.clone())
            .collect::<Vec<_>>();
        for quantity in stale_quantities {
            current.latest_fields.remove(&quantity);
        }
        current.field_publication_bundles.retain(|_, bundle| bundle.field.artifact_field_locator.is_some());
        affected_field_quantities.retain(|quantity| {
            !current.field_publication_bundles.contains_key(quantity)
                || frame.latest_fields.as_ref().is_some_and(|fields| fields.get(quantity).is_some())
        });
        let keep_chart_rows = publication.retain_accepted_scalar_series
            && current.latest_scalar_source.as_ref().and_then(|source| source.series.as_ref())
                .is_some_and(|series| series.identity.run_id == current.session.run_id);
        current.authored_initial_state = Some(publication);
        current.magnetization_applies.pending = None;
        if keep_chart_rows {
            // Rows keep their old observation frames. Do not present the raw
            // scalar pin from the previous stage as an observation of the new one.
            if let Some(source) = &mut current.latest_scalar_source {
                source.public_source = None;
                source.accepted_live_identity = None;
                source.active_live_identity = None;
            }
        } else if !current.scalar_rows.is_empty() || current.latest_scalar_source.is_some() {
            current.latest_scalar_source = None;
            current.scalar_revision = next_revision(current.scalar_revision);
            current.clear_scalar_rows_with_cache();
        }
        current.preview = None;
    } else if solver_replaces_prepared_m {
        current.authored_initial_state = None;
        current.live_state = None;
    }
    if accepted_source_frame.is_some_and(|frame| {
        frame.authored_initial_state.is_some()
            && !crate::live_authored_initial_state::qualifies_frame(current, frame)
    }) {
        return Err(ApiError::conflict("stale_authored_initial_state_replacement"));
    }
    if let Some(latest_fields) = frame.latest_fields.as_mut() {
        bind_latest_field_observation_frames_with_candidate(
            current,
            latest_fields,
            None,
            accepted_source_frame,
        )?;
    }
    if let Some(preview_fields) = frame.preview_fields.as_ref() {
        validate_preview_field_sources(current, preview_fields, None)?;
    }
    let has_latest_fields = frame.latest_fields.is_some();
    let has_preview_fields = frame.preview_fields.is_some();
    if let Some(mut latest_fields) = frame.latest_fields {
        if frame.replace_latest_fields {
            if crate::live_authored_damping::publication_revision(current).is_some() {
                latest_fields.retain_quantity_from(&current.latest_fields, "mat_alpha");
            }
            current.latest_fields = latest_fields;
        } else {
            merge_latest_fields(&mut current.latest_fields, latest_fields);
        }
    }
    if frame.replace_latest_fields {
        if let Some(generation) = frame.field_generation.as_ref() {
            current
                .terminal_field_generations
                .insert(generation.run_id.clone(), generation.sequence);
        }
        current.accepted_terminal_field_generation = frame.field_generation;
    }
    if frame.clear_preview_cache {
        current.preview_cache.clear_fields();
    }
    if let Some(preview_fields) = frame.preview_fields {
        // An explicit field frame is the cache-authoritative channel, just
        // like the explicit preview-field batch in a full snapshot. It must
        // replace a runtime-carried active preview at the same generation.
        merge_authoritative_cached_preview_fields(&mut current.preview_cache, preview_fields);
    }
    apply_effective_field_source_delta(current, previous_field_sources);

    finalize_current_live_apply(
        current,
        CurrentLiveApplyFlags {
            has_latest_fields,
            has_preview_fields,
            clear_preview_cache: frame.clear_preview_cache,
            ..CurrentLiveApplyFlags::default()
        },
    )?;
    refresh_accepted_field_publication_bundles(current, &affected_field_quantities)
}

pub(crate) fn current_artifact_dir(current: &SessionStateResponse) -> Option<PathBuf> {
    let from_run = current
        .run
        .as_ref()
        .map(|run| run.artifact_dir.as_str())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let from_session = (!current.session.artifact_dir.is_empty())
        .then(|| PathBuf::from(&current.session.artifact_dir));
    from_run.or(from_session)
}

pub(crate) fn read_artifacts_from_dir(
    artifact_dir: Option<&Path>,
) -> Result<Vec<ArtifactEntry>, ApiError> {
    let Some(artifact_dir) = artifact_dir else {
        return Ok(Vec::new());
    };
    if !artifact_dir.exists() {
        return Ok(Vec::new());
    }
    let mut artifacts = Vec::new();
    collect_artifacts(artifact_dir, artifact_dir, &mut artifacts)?;
    Ok(artifacts)
}

/// A modal callback is diagnostic state, not a current physical observation.
pub(crate) fn has_nonphysical_latest_step(snapshot: &SessionStateResponse) -> bool {
    snapshot.live_state.as_ref().map_or_else(
        || {
            snapshot
                .scalar_rows
                .last()
                .is_some_and(|row| !row.is_physical_observation())
        },
        |live| !live.latest_step.is_physical_observation(),
    )
}

pub(crate) fn upsert_scalar_row(rows: &mut Vec<ScalarRow>, row: ScalarRow) -> bool {
    if row.validate_record_kind().is_err() {
        return false;
    }
    match rows.last_mut() {
        Some(last) if row.step < last.step => false,
        Some(last) if row.step == last.step => {
            *last = row;
            true
        }
        _ => {
            rows.push(row);
            true
        }
    }
}

pub(crate) fn merge_latest_fields(current: &mut LatestFields, incoming: LatestFields) {
    current.merge_from(incoming);
}

pub(crate) fn accepted_observation_frame_ref(
    current: &SessionStateResponse,
    source_step: u64,
    source_time_seconds: Option<f64>,
) -> crate::schemas::common::AcceptedObservationFrameRef {
    crate::schemas::common::AcceptedObservationFrameRef::for_snapshot(
        &current.session.session_id,
        current.session.started_at_unix_ms,
        domain_generation_id(current),
        current.mesh_revision,
        source_step,
        source_time_seconds,
    )
}

fn accepted_frame_belongs_to_current_session(
    current: &SessionStateResponse,
    frame: &crate::schemas::common::AcceptedObservationFrameRef,
) -> bool {
    frame.session_epoch
        == format!(
            "{}@{}",
            current.session.session_id, current.session.started_at_unix_ms
        )
}

fn observation_source_time_matches(source_time_seconds: Option<f64>, row_time: f64) -> bool {
    source_time_seconds.is_none_or(|source_time| {
        source_time.is_finite() && row_time.is_finite() && source_time == row_time
    })
}

fn accepted_source_frame_matches(
    frame: &crate::schemas::common::AcceptedObservationFrameRef,
    source_step: Option<u64>,
    source_time_seconds: Option<f64>,
) -> bool {
    Some(frame.source_step) == source_step
        && source_time_seconds.is_none_or(|source_time| {
            frame.source_time_seconds == Some(source_time)
        })
}

fn accepted_observation_frame_for_source(
    current: &SessionStateResponse,
    source_step: u64,
    source_time_seconds: Option<f64>,
    candidate_row: Option<&ScalarRow>,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    if let Some(row) = candidate_row.filter(|row| {
        row.is_physical_observation()
            && row.step == source_step
            && observation_source_time_matches(source_time_seconds, row.time)
    }) {
        return accepted_scalar_observation_frame(current, row);
    }
    if let Some(row) = current.scalar_rows.iter().rev().find(|row| {
        row.is_physical_observation()
            && row.step == source_step
            && observation_source_time_matches(source_time_seconds, row.time)
    }) {
        return accepted_scalar_observation_frame(current, row);
    }
    current
        .live_state
        .as_ref()
        .filter(|state| {
            state.latest_step.is_physical_observation()
                && state.latest_step.step == source_step
                && observation_source_time_matches(
                    source_time_seconds,
                    state.latest_step.time,
                )
        })
        .map(|state| {
            accepted_observation_frame_ref(
                current,
                state.latest_step.step,
                Some(state.latest_step.time),
            )
        })
}

fn accepted_scalar_observation_frame(
    current: &SessionStateResponse,
    row: &ScalarRow,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    let frame = row.observation_frame.as_ref()?;
    let topology_revision = frame.topology_revision.parse::<u64>().ok()?;
    let expected = crate::schemas::common::AcceptedObservationFrameRef::for_snapshot(
        &current.session.session_id,
        current.session.started_at_unix_ms,
        frame.domain_generation_id.clone(),
        topology_revision,
        row.step,
        Some(row.time),
    );
    (frame == &expected && row.time.is_finite()).then(|| frame.clone())
}

fn authored_material_field_values(
    current: &SessionStateResponse,
    quantity_id: &str,
) -> Option<Vec<f64>> {
    let plan = current.metadata.as_ref()?.get("execution_plan")?;
    let backend_plan = plan.get("backend_plan")?;
    let (field_values, scalar_value) = match quantity_id {
        "mat_ms" => {
            let material = backend_plan.get("material")?;
            (
                material.get("ms_field"),
                finite_material_scalar(material, "saturation_magnetisation"),
            )
        }
        "mat_aex" => {
            let material = backend_plan.get("material")?;
            (
                material.get("a_field"),
                finite_material_scalar(material, "exchange_stiffness"),
            )
        }
        "mat_alpha" => {
            let material = backend_plan.get("material")?;
            (
                material.get("alpha_field"),
                finite_material_scalar(material, "damping"),
            )
        }
        "mat_dind" => (
            backend_plan.get("dind_field"),
            finite_material_scalar(backend_plan, "interfacial_dmi"),
        ),
        "mat_dbulk" => (
            backend_plan.get("dbulk_field"),
            finite_material_scalar(backend_plan, "bulk_dmi"),
        ),
        _ => return None,
    };
    let mut values = field_values
        .and_then(|value| serde_json::from_value::<Vec<f64>>(value.clone()).ok())
        .or_else(|| scalar_value.map(|value| vec![value]))?;
    if values.is_empty() || values.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let sample_count = backend_plan
        .get("grid")
        .and_then(|grid| grid.get("cells"))
        .and_then(|cells| serde_json::from_value::<[u32; 3]>(cells.clone()).ok())
        .and_then(material_field_grid_sample_count)
        .or_else(|| current.fem_mesh.as_ref().map(|mesh| mesh.nodes.len()));
    if values.len() == 1 {
        if let Some(sample_count) = sample_count.filter(|count| *count > 1) {
            values.resize(sample_count, values[0]);
        }
    }
    Some(values)
}

/// Material coefficient fields are fixed by the prepared domain, so their
/// publication with the domain's initial state stays valid for every later
/// step of that domain generation. They are not physical observations, and
/// the Docker accepted runtime keeps only a thin plan read model, so the
/// authored-value comparison cannot qualify them there.
fn static_material_field_is_current(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> bool {
    if !matches!(quantity_id, "mat_ms" | "mat_aex" | "mat_alpha" | "mat_dind" | "mat_dbulk") {
        return false;
    }
    let Some(frame) = raw.get("observation_frame").and_then(|value| {
        serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(value.clone())
            .ok()
    }) else {
        return false;
    };
    accepted_frame_belongs_to_current_session(current, &frame)
        && frame.domain_generation_id == domain_generation_id(current)
}

/// The frame of the stored material field when it still belongs to the
/// current session and domain generation.
fn current_static_material_frame(current: &SessionStateResponse, quantity_id: &str) -> Option<Value> {
    let stored = current.latest_fields.get(quantity_id)?;
    static_material_field_is_current(current, quantity_id, stored)
        .then(|| stored.get("observation_frame").cloned())
        .flatten()
}

/// Frame provenance of a material field that could not be qualified, for the
/// deferral diagnostic; `None` for non-material quantities.
fn static_material_frame_detail(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> Option<String> {
    if !matches!(quantity_id, "mat_ms" | "mat_aex" | "mat_alpha" | "mat_dind" | "mat_dbulk") {
        return None;
    }
    let frame_of = |value: &Value| {
        value
            .get("observation_frame")
            .map(|frame| {
                format!(
                    "session={} domain={} step={}",
                    frame.get("session_epoch").and_then(Value::as_str).unwrap_or("?"),
                    frame.get("domain_generation_id").and_then(Value::as_str).unwrap_or("?"),
                    frame.get("source_step").map(Value::to_string).unwrap_or_default(),
                )
            })
            .unwrap_or_else(|| "none".to_string())
    };
    Some(format!(
        "material frame: incoming {}; stored {}; current session={}@{} domain={}",
        frame_of(raw),
        current.latest_fields.get(quantity_id).map(frame_of).unwrap_or_else(|| "absent".into()),
        current.session.session_id,
        current.session.started_at_unix_ms,
        domain_generation_id(current),
    ))
}

/// Why an authored material field did not match its plan values, for the
/// deferral diagnostic; `None` for non-material quantities.
fn authored_material_mismatch_detail(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> Option<String> {
    let expected = authored_material_field_values(current, quantity_id)?;
    let actual = flatten_json_field_values(raw);
    let first_mismatch = actual
        .iter()
        .zip(expected.iter())
        .position(|(left, right)| left != right);
    Some(format!(
        "authored material mismatch: {} published values, {} plan values, first difference {}",
        actual.len(),
        expected.len(),
        first_mismatch
            .map(|index| format!("at {index}: {} vs {}", actual[index], expected[index]))
            .unwrap_or_else(|| "none in the common prefix".to_string()),
    ))
}

fn authored_material_field_matches(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> bool {
    if raw.get("accepted_binary_field").is_some() {
        return false;
    }
    let Some(expected) = authored_material_field_values(current, quantity_id) else {
        return false;
    };
    let actual = flatten_json_field_values(raw);
    if actual.is_empty() || actual.iter().any(|value| !value.is_finite()) {
        return false;
    }
    (actual.len() == expected.len() && actual == expected)
        || (expected.len() == 1 && actual.iter().all(|value| *value == expected[0]))
}

/// The material comparison flattens and compares every cell of both arrays
/// (millions on a large FDM grid) and runs for every field read, so it is
/// memoized on the latest field per version of the plan-bearing metadata.
pub(crate) fn authored_material_field_matches_memoized(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> bool {
    match (current.latest_fields.get_shared(quantity_id), current.metadata.as_ref()) {
        (Some(shared), Some(metadata)) if std::ptr::eq(&**shared, raw) => shared
            .dependent_flag(metadata.version(), || {
                authored_material_field_matches(current, quantity_id, raw)
            }),
        _ => authored_material_field_matches(current, quantity_id, raw),
    }
}

pub(crate) fn latest_field_source_is_qualified(
    current: &SessionStateResponse,
    quantity_id: &str,
    raw: &Value,
) -> bool {
    if !current
        .latest_fields
        .binary_source_is_registered(quantity_id, raw)
    {
        return false;
    }
    if quantity_id == "mat_alpha" {
        if crate::live_authored_damping::publication_revision(current).is_some() {
            return crate::live_authored_damping::matches_publication(current, raw);
        }
    }
    if quantity_id != "m"
        && (authored_material_field_matches_memoized(current, quantity_id, raw)
            || static_material_field_is_current(current, quantity_id, raw))
    {
        return true;
    }
    let frame = raw
        .get("observation_frame")
        .and_then(|value| {
            serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(
                value.clone(),
            )
            .ok()
        });
    if let Some(frame) = frame.as_ref().filter(|frame| frame.authored_initial_state.is_some()) {
        return crate::live_authored_initial_state::qualifies_frame(current, frame);
    }
    let replay_frame = if quantity_id == "m" {
        registered_latest_field_replay_frame(current, quantity_id, raw)
    } else {
        accepted_latest_field_replay_frame(current, quantity_id, raw)
    };
    let source_step = raw
        .get("source_step")
        .and_then(Value::as_u64)
        .or_else(|| frame.as_ref().map(|frame| frame.source_step))
        .or_else(|| {
            if quantity_id == "m" {
                replay_frame.as_ref().map(|frame| frame.source_step)
            } else {
                None
            }
        });
    let source_time_seconds = raw
        .get("source_time_seconds")
        .and_then(Value::as_f64)
        .or_else(|| frame.as_ref().and_then(|frame| frame.source_time_seconds))
        .or_else(|| {
            if quantity_id == "m" {
                replay_frame
                    .as_ref()
                    .and_then(|frame| frame.source_time_seconds)
            } else {
                None
            }
        });
    let Some(source_step) = source_step else {
        return false;
    };
    let accepted = if quantity_id == "m" {
        replay_frame.or_else(|| {
            accepted_observation_frame_for_source(
                current,
                source_step,
                source_time_seconds,
                None,
            )
        })
    } else {
        accepted_observation_frame_for_source(
            current,
            source_step,
            source_time_seconds,
            None,
        )
        .or(replay_frame)
    };
    accepted.is_some_and(|accepted| {
        frame.as_ref().is_none_or(|frame| frame == &accepted)
            && (quantity_id != "m" || accepted_m_frame_matches_current_domain(current, &accepted))
    })
}

pub(crate) fn accepted_m_frame_matches_current_domain(
    current: &SessionStateResponse,
    frame: &crate::schemas::common::AcceptedObservationFrameRef,
) -> bool {
    if frame.authored_initial_state.is_some() {
        return crate::live_authored_initial_state::qualifies_frame(current, frame);
    }
    accepted_frame_belongs_to_current_session(current, frame)
        && frame
            == &accepted_observation_frame_ref(
                current,
                frame.source_step,
                frame.source_time_seconds,
            )
}

pub(crate) fn resolved_current_field_observation_frame(
    snapshot: &SessionStateResponse,
    quantity: &str,
    n_comp: usize,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    let source = resolved_current_field_source(snapshot, quantity, n_comp)?;
    let frame = match source {
        ResolvedCurrentFieldSource::Latest(value) => {
            value
                .get("observation_frame")
                .and_then(|value| {
                    serde_json::from_value::<
                        crate::schemas::common::AcceptedObservationFrameRef,
                    >(value.clone())
                    .ok()
                })
                .or_else(|| {
                    snapshot
                        .preview_cache
                        .accepted_latest_source_frame(quantity)
                        .cloned()
                })
                .or_else(|| {
                    let source_step = latest_field_source_step(snapshot, quantity, value)?;
                    let source_time = value
                        .get("source_time_seconds")
                        .and_then(Value::as_f64)
                        .filter(|time| time.is_finite() && *time >= 0.0);
                    accepted_observation_frame_for_source(
                        snapshot,
                        source_step,
                        source_time,
                        None,
                    )
                })
        }
        ResolvedCurrentFieldSource::Preview(field) => {
            accepted_preview_observation_frame(snapshot, field, None)
        }
        ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. } => {
            let state = snapshot.live_state.as_ref()?;
            let step = &state.latest_step;
            if !step.time.is_finite() || step.time < 0.0 {
                return None;
            }
            accepted_observation_frame_for_source(
                snapshot,
                step.step,
                Some(step.time),
                None,
            )
        }
    }?;
    if quantity == "m" && !accepted_m_frame_matches_current_domain(snapshot, &frame) {
        return None;
    }
    Some(frame)
}

pub(crate) fn relevant_field_materialization_status<'a>(
    snapshot: &'a SessionStateResponse,
    quantity: &str,
) -> Option<&'a fullmag_runner::LiveFieldMaterializationStatus> {
    if crate::live_authored_initial_state::current_publication(snapshot).is_some() {
        return None;
    }
    let selected_m_source_step = if quantity == "m" {
        resolved_current_field_observation_frame(snapshot, "m", 3)
            .map(|frame| frame.source_step)
    } else {
        None
    };
    snapshot
        .live_state
        .as_ref()?
        .latest_step
        .field_materialization_states
        .iter()
        .rev()
        .find(|status| {
            status.quantity == quantity
                && !selected_m_source_step
                    .is_some_and(|step| status.source_step < step)
        })
}

fn accepted_latest_field_replay_frame(
    current: &SessionStateResponse,
    quantity_id: &str,
    incoming: &Value,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    let accepted = registered_latest_field_replay_frame(current, quantity_id, incoming)?;
    accepted_frame_belongs_to_current_session(current, &accepted).then_some(accepted)
}

fn registered_latest_field_replay_frame(
    current: &SessionStateResponse,
    quantity_id: &str,
    incoming: &Value,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    let stored = current.latest_fields.get(quantity_id)?;
    let stored_frame = stored
        .get("observation_frame")
        .and_then(|value| {
            serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(
                value.clone(),
            )
            .ok()
        })?;
    let accepted = current
        .preview_cache
        .accepted_latest_source_frame(quantity_id)?;
    if accepted != &stored_frame {
        return None;
    }
    let stored_payload = stored.as_object()?;
    // Every read path qualifies the stored value itself; it trivially equals
    // its own payload and frame, and comparing millions of values is wasted.
    if std::ptr::eq(stored, incoming) {
        return Some(accepted.clone());
    }
    let incoming_payload = incoming.as_object()?;
    if let Some(supplied) = incoming_payload.get("observation_frame") {
        let supplied = serde_json::from_value::<
            crate::schemas::common::AcceptedObservationFrameRef,
        >(supplied.clone())
        .ok()?;
        if supplied != stored_frame {
            return None;
        }
    }
    payloads_equal_except_observation_frame(stored_payload, incoming_payload)
        .then(|| accepted.clone())
}

/// Compare two field payloads in place, ignoring their observation frames,
/// without cloning their (possibly multi-million element) value arrays.
fn payloads_equal_except_observation_frame(
    left: &serde_json::Map<String, Value>,
    right: &serde_json::Map<String, Value>,
) -> bool {
    let members = |payload: &serde_json::Map<String, Value>| {
        payload.len() - usize::from(payload.contains_key("observation_frame"))
    };
    members(left) == members(right)
        && left
            .iter()
            .filter(|(key, _)| key.as_str() != "observation_frame")
            .all(|(key, value)| right.get(key) == Some(value))
}

pub(crate) fn preview_field_source_is_qualified(
    current: &SessionStateResponse,
    field: &LivePreviewField,
) -> bool {
    if field.quantity == "mat_alpha" && crate::live_authored_damping::publication_revision(current).is_some() {
        return false;
    }
    let actual = &field.vector_field_values;
    if field.quantity != "m"
        && authored_material_field_values(current, &field.quantity).is_some_and(|expected| {
            !actual.is_empty()
                && actual.iter().all(|value| value.is_finite())
                && ((actual.len() == expected.len() && actual == &expected)
                    || (expected.len() == 1 && actual.iter().all(|value| *value == expected[0])))
        })
    {
        return true;
    }
    if crate::live_authored_initial_state::current_publication(current).is_some() {
        return false;
    }
    let frame = if field.quantity == "m" {
        current
            .preview_cache
            .accepted_source_frame(field)
            .cloned()
            .or_else(|| accepted_preview_observation_frame(current, field, None))
    } else {
        accepted_preview_observation_frame(current, field, None)
    };
    frame.is_some_and(|frame| {
        field.quantity != "m" || accepted_m_frame_matches_current_domain(current, &frame)
    })
}

fn accepted_preview_observation_frame(
    current: &SessionStateResponse,
    field: &LivePreviewField,
    candidate_row: Option<&ScalarRow>,
) -> Option<crate::schemas::common::AcceptedObservationFrameRef> {
    if field.quantity == "m" {
        if let Some(frame) = current.preview_cache.accepted_source_frame(field) {
            return Some(frame.clone());
        }
    }
    accepted_observation_frame_for_source(
        current,
        field.source_step,
        field.source_time_seconds,
        candidate_row,
    )
    .or_else(|| {
        current
            .preview_cache
            .accepted_source_frame(field)
            .filter(|frame| accepted_frame_belongs_to_current_session(current, frame))
            .cloned()
    })
}

fn bind_scalar_observation_frame(current: &SessionStateResponse, row: &mut ScalarRow) {
    if !row.is_physical_observation() {
        return;
    }
    row.observation_frame = Some(accepted_observation_frame_ref(
        current,
        row.step,
        Some(row.time),
    ));
}

fn bind_latest_field_observation_frames(
    current: &mut SessionStateResponse,
    latest_fields: &mut LatestFields,
) -> Result<(), ApiError> {
    bind_latest_field_observation_frames_with_candidate(current, latest_fields, None, None)
}

fn bind_latest_field_observation_frames_with_candidate(
    current: &mut SessionStateResponse,
    latest_fields: &mut LatestFields,
    candidate_row: Option<&ScalarRow>,
    accepted_source_frame: Option<&crate::schemas::common::AcceptedObservationFrameRef>,
) -> Result<(), ApiError> {
    if crate::live_authored_damping::publication_revision(current).is_some() {
        latest_fields.remove("mat_alpha");
    }
    let current_step = current.live_state.as_ref().map(|state| &state.latest_step);
    let current_physical_step = current_step.filter(|step| step.is_physical_observation());
    for (quantity_id, value) in latest_fields.entries_mut() {
        let replay_frame = if quantity_id == "m" {
            registered_latest_field_replay_frame(current, quantity_id, value)
        } else {
            accepted_latest_field_replay_frame(current, quantity_id, value)
        };
        if authored_material_field_matches(current, quantity_id, value)
            || static_material_field_is_current(current, quantity_id, value)
        {
            continue;
        }
        // Streamed material fields arrive without a frame; they keep the
        // frame of the domain's initial publication while that domain lasts.
        if let Some(stored_frame) = current_static_material_frame(current, quantity_id) {
            if value.get("observation_frame").is_none() {
                if let Some(object) = value.as_object_mut() {
                    object.insert("observation_frame".to_string(), stored_frame);
                    continue;
                }
            }
        }
        let Some(object) = value.as_object_mut() else {
            return Err(ApiError::bad_request(format!(
                "latest field '{quantity_id}' must carry an object payload"
            )));
        };
        let supplied_frame = match object.get("observation_frame") {
            Some(value) => Some(
                serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(
                    value.clone(),
                )
                .map_err(|error| {
                    ApiError::bad_request(format!(
                        "latest field '{quantity_id}' has an invalid observation frame: {error}"
                    ))
                })?,
            ),
            None => None,
        };
        let source_step = object
            .get("source_step")
            .and_then(Value::as_u64)
            .or_else(|| supplied_frame.as_ref().map(|frame| frame.source_step))
            .or_else(|| {
                if quantity_id == "m" {
                    replay_frame.as_ref().map(|frame| frame.source_step)
                } else {
                    None
                }
            })
            .or_else(|| {
                current_physical_step.map(|step| step.step)
            })
            .or_else(|| {
                candidate_row
                    .filter(|row| row.is_physical_observation())
                    .map(|row| row.step)
            });
        let source_time_seconds = object
            .get("source_time_seconds")
            .and_then(Value::as_f64)
            .or_else(|| supplied_frame.as_ref().and_then(|frame| frame.source_time_seconds))
            .or_else(|| {
                if quantity_id == "m" {
                    replay_frame
                        .as_ref()
                        .and_then(|frame| frame.source_time_seconds)
                } else {
                    None
                }
            })
            .or_else(|| {
                current_physical_step
                    .filter(|step| Some(step.step) == source_step)
                    .map(|step| step.time)
            })
            .or_else(|| {
                candidate_row
                    .filter(|row| row.is_physical_observation())
                    .filter(|row| Some(row.step) == source_step)
                    .map(|row| row.time)
            });
        let prepared_source = accepted_source_frame.filter(|frame| {
            crate::live_authored_initial_state::qualifies_frame(current, frame)
                && accepted_source_frame_matches(frame, source_step, source_time_seconds)
        });
        if accepted_source_frame.is_none()
            && crate::live_authored_initial_state::current_publication(current).is_some()
        {
            return Err(ApiError::conflict("stale_authored_initial_state_replacement"));
        }
        let accepted_frame = if let Some(prepared) = prepared_source {
            Some(prepared.clone())
        } else if quantity_id == "m" {
            replay_frame.clone().or_else(|| {
                accepted_source_frame
                    .filter(|frame| {
                        accepted_source_frame_matches(frame, source_step, source_time_seconds)
                    })
                    .cloned()
            }).or_else(|| {
                source_step.and_then(|step| {
                    accepted_observation_frame_for_source(
                        current,
                        step,
                        source_time_seconds,
                        candidate_row,
                    )
                })
            })
        } else {
            source_step
                .and_then(|step| {
                    accepted_observation_frame_for_source(
                        current,
                        step,
                        source_time_seconds,
                        candidate_row,
                    )
                })
                .or_else(|| {
                    accepted_source_frame
                        .filter(|frame| {
                            accepted_source_frame_matches(frame, source_step, source_time_seconds)
                        })
                        .cloned()
                })
                .or(replay_frame)
        };
        let Some(accepted_frame) = accepted_frame else {
            return Err(ApiError::bad_request(format!(
                "latest field '{quantity_id}' has no accepted physical observation source{}",
                authored_material_mismatch_detail(current, quantity_id, value)
                    .or_else(|| static_material_frame_detail(current, quantity_id, value))
                    .map(|detail| format!(" ({detail})"))
                    .unwrap_or_default()
            )));
        };
        if supplied_frame
            .as_ref()
            .is_some_and(|supplied| supplied != &accepted_frame)
        {
            return Err(ApiError::bad_request(format!(
                "latest field '{quantity_id}' observation frame does not match an accepted physical source"
            )));
        }
        if quantity_id == "m" && !accepted_m_frame_matches_current_domain(current, &accepted_frame) {
            return Err(ApiError::bad_request(format!(
                "latest field '{quantity_id}' observation frame does not match the current magnetization domain"
            )));
        }
        if supplied_frame.is_none() {
            let frame_value = serde_json::to_value(&accepted_frame).map_err(|error| {
                ApiError::internal(format!(
                    "accepted observation frame serialization failed: {error}"
                ))
            })?;
            object.insert("observation_frame".to_string(), frame_value);
        }
        current
            .preview_cache
            .remember_accepted_latest_source(quantity_id, accepted_frame);
    }
    Ok(())
}

fn validate_preview_field_sources(
    current: &mut SessionStateResponse,
    preview_fields: &[LivePreviewField],
    candidate_row: Option<&ScalarRow>,
) -> Result<(), ApiError> {
    for field in preview_fields {
        let authored_material = authored_material_field_values(current, &field.quantity)
            .is_some_and(|expected| {
                let actual = &field.vector_field_values;
                !actual.is_empty()
                    && actual.iter().all(|value| value.is_finite())
                    && ((actual.len() == expected.len() && actual == &expected)
                        || (expected.len() == 1
                            && actual.iter().all(|value| *value == expected[0])))
            });
        let accepted_physical = accepted_preview_observation_frame(current, field, candidate_row);
        let accepted_physical_matches_domain = accepted_physical.as_ref().is_none_or(|frame| {
            field.quantity != "m" || accepted_m_frame_matches_current_domain(current, frame)
        });
        if !authored_material && accepted_physical.is_none() {
            return Err(ApiError::bad_request(format!(
                "preview field '{}' has no accepted physical observation source",
                field.quantity
            )));
        }
        if field.quantity == "m" && !accepted_physical_matches_domain {
            return Err(ApiError::bad_request(format!(
                "preview field '{}' does not match the accepted physical source",
                field.quantity
            )));
        }
        if let Some(frame) = accepted_physical {
            current
                .preview_cache
                .remember_accepted_source(field, frame);
        }
    }
    Ok(())
}

fn refresh_accepted_field_publication_bundles(
    current: &mut SessionStateResponse,
    affected_quantities: &BTreeSet<String>,
) -> Result<(), ApiError> {
    for quantity_id in affected_quantities {
        current.field_publication_bundles.remove(quantity_id);
        let Some(spec) = fullmag_quantities::quantity_spec(quantity_id) else {
            continue;
        };
        // Global observations have no spatial topology publication bundle.
        // In particular a total energy in J must never be resolved as a
        // one-cell FEM/FDM field merely because it lives in latest_fields.
        if spec.location == fullmag_quantities::QuantityLocation::Global {
            continue;
        }
        let observation_frame = if quantity_id == "m" {
            let Some(frame) = resolved_current_field_observation_frame(
                current,
                quantity_id,
                usize::from(spec.n_comp),
            ) else {
                continue;
            };
            frame
        } else {
            let Some(field_value) = current.latest_fields.get(quantity_id) else {
                continue;
            };
            let Some(observation_frame_value) = field_value.get("observation_frame") else {
                continue;
            };
            serde_json::from_value::<crate::schemas::common::AcceptedObservationFrameRef>(
                observation_frame_value.clone(),
            )
            .map_err(|error| {
                ApiError::conflict(format!(
                    "accepted field '{quantity_id}' has an invalid observation frame: {error}"
                ))
            })?
        };
        let scalar_matches_frame = current
            .scalar_rows
            .iter()
            .rev()
            .any(|row| {
                row.is_physical_observation()
                    && row.observation_frame.as_ref() == Some(&observation_frame)
            });
        let authored_frame =
            crate::live_authored_initial_state::qualifies_frame(current, &observation_frame);
        if !scalar_matches_frame && !authored_frame {
            continue;
        }
        let Some(field) =
            resolve_current_spatial_field_metadata(current, quantity_id, usize::from(spec.n_comp))?
        else {
            continue;
        };
        let carrier = if authored_frame {
            authored_multilayer_publication_carrier_identity(&field)
                .or_else(|| full_field_publication_carrier_identity(&field))
        } else {
            full_field_publication_carrier_identity(&field)
        };
        let Some(carrier) = carrier else {
            continue;
        };
        let topology_revision = observation_frame
            .topology_revision
            .parse::<u64>()
            .map_err(|_| ApiError::conflict("accepted observation topology revision is invalid"))?;
        let bundle = crate::schemas::common::FieldPublicationBundle::for_response(
            observation_frame,
            current.field_samples_revision,
            current.scalar_revision,
            current.field_catalog_revision,
            topology_revision,
            carrier.topology_hash,
            quantity_id,
            "full",
            carrier.scope_kind,
            carrier.scope_id,
            carrier.carrier_id,
            carrier.carrier_fingerprint,
        );
        current
            .field_publication_bundles
            .insert(quantity_id.clone(), bundle);
    }
    Ok(())
}

pub(crate) fn merge_cached_preview_fields(
    current: &mut CachedPreviewFields,
    incoming: Vec<LivePreviewField>,
) {
    merge_cached_preview_fields_with_precedence(
        current,
        incoming,
        CachedPreviewMergePrecedence::StrictlyNewer,
    );
}

fn merge_authoritative_cached_preview_fields(
    current: &mut CachedPreviewFields,
    incoming: Vec<LivePreviewField>,
) {
    merge_cached_preview_fields_with_precedence(
        current,
        incoming,
        CachedPreviewMergePrecedence::AuthoritativeEqualGeneration,
    );
}

#[derive(Clone, Copy)]
enum CachedPreviewMergePrecedence {
    StrictlyNewer,
    AuthoritativeEqualGeneration,
}

fn merge_cached_preview_fields_with_precedence(
    current: &mut CachedPreviewFields,
    incoming: Vec<LivePreviewField>,
    precedence: CachedPreviewMergePrecedence,
) {
    for field in incoming {
        let incoming_precedence = preview_field_source_precedence(&field);
        let should_insert = current.get(&field.quantity).is_none_or(|cached| {
            match incoming_precedence.scientific_cmp(&preview_field_source_precedence(cached)) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => matches!(
                    precedence,
                    CachedPreviewMergePrecedence::AuthoritativeEqualGeneration
                ),
            }
        });
        if should_insert {
            current.insert(field);
        }
    }
}

pub(crate) fn unix_time_millis_now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn api_visibility_annotation_binds_trace_to_profile_revision() {
        let mut runner_sample =
            fullmag_runner::SolverProfileStepSample::from_step_stats(&fullmag_runner::StepStats {
                step: 4,
                ..fullmag_runner::StepStats::default()
            });
        runner_sample.trace = Some(fullmag_runner::SolverTrace::server_only(
            fullmag_runner::SolverTraceId::new("run-1", 0, 4, 0).unwrap(),
        ));
        let mut profile = crate::schemas::diagnostics::SolverProfileResource::default();
        profile.revision = 17;
        profile.latest_samples =
            vec![serde_json::from_value(serde_json::to_value(runner_sample).unwrap()).unwrap()];

        annotate_solver_profile_api_visibility(&mut profile, 23);

        let trace = profile.latest_samples[0]
            .trace
            .as_ref()
            .expect("trace should be present");
        assert_eq!(trace.api_revision, Some(17));
        assert_eq!(
            trace.completeness,
            crate::schemas::diagnostics::SolverTraceCompletenessResource::Partial
        );
        assert_eq!(
            trace
                .segments
                .get("api_revision_visibility_ns")
                .expect("API visibility segment")
                .duration_ns,
            23
        );

        annotate_solver_profile_publisher_apply(&mut profile, 41);
        assert_eq!(
            profile.latest_samples[0]
                .trace
                .as_ref()
                .expect("trace should remain present")
                .segments
                .get("publisher_apply_ns")
                .expect("publisher apply segment")
                .duration_ns,
            41
        );
    }

    #[test]
    fn api_trace_annotations_do_not_relabel_profile_history() {
        let mut profile = crate::schemas::diagnostics::SolverProfileResource::default();
        profile.revision = 9;
        profile.latest_samples = (0..2)
            .map(|step| {
                let mut sample = fullmag_runner::SolverProfileStepSample::from_step_stats(
                    &fullmag_runner::StepStats {
                        step,
                        ..fullmag_runner::StepStats::default()
                    },
                );
                sample.trace = Some(fullmag_runner::SolverTrace::server_only(
                    fullmag_runner::SolverTraceId::new("run-1", 0, step, step).unwrap(),
                ));
                serde_json::from_value(serde_json::to_value(sample).unwrap()).unwrap()
            })
            .collect();

        annotate_solver_profile_api_visibility(&mut profile, 5);
        annotate_solver_profile_publisher_apply(&mut profile, 7);

        assert!(profile.latest_samples[0]
            .trace
            .as_ref()
            .expect("historical trace")
            .api_revision
            .is_none());
        assert!(profile.latest_samples[0]
            .trace
            .as_ref()
            .expect("historical trace")
            .segments
            .get("publisher_apply_ns")
            .is_none());
        let newest = profile.latest_samples[1]
            .trace
            .as_ref()
            .expect("newest trace");
        assert_eq!(newest.api_revision, Some(9));
        assert_eq!(newest.segments["publisher_apply_ns"].duration_ns, 7);
    }

    fn simulation_preparation(revision: u64) -> SimulationPreparationSnapshot {
        serde_json::from_value(json!({
            "preparation_id": "prep-test",
            "revision": revision,
            "status": "running",
            "active_stage_id": "validation",
            "started_at_unix_ms": 1_700_000_000_000_u64,
            "completed_at_unix_ms": null,
            "stages": [],
            "log_tail": [],
            "failure": null
        }))
        .expect("preparation fixture should deserialize")
    }

    #[test]
    fn current_session_keeps_newest_preparation_revision() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: Some(simulation_preparation(7)),
            run: None,
            live_state: None,
            coupled_checkpoint: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });

        apply_current_live_session_frame(
            &mut current,
            CurrentLiveSessionFrameRequest {
                session_id: "test-session".to_string(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: Some(simulation_preparation(6)),
                run: None,
            },
        )
        .expect("older session frame should be accepted");

        assert_eq!(
            current
                .simulation_preparation
                .as_ref()
                .expect("preparation snapshot")
                .revision,
            7
        );
        assert_eq!(current.simulation_preparation_revision, 7);

        let mut equal_revision = simulation_preparation(7);
        equal_revision.status = "ready".to_string();
        apply_current_live_session_frame(
            &mut current,
            CurrentLiveSessionFrameRequest {
                session_id: "test-session".to_string(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: Some(equal_revision),
                run: None,
            },
        )
        .expect("equal-revision session frame should be accepted");
        assert_eq!(
            current
                .simulation_preparation
                .as_ref()
                .expect("equal-revision preparation snapshot")
                .status,
            "ready"
        );

        apply_current_live_session_frame(
            &mut current,
            CurrentLiveSessionFrameRequest {
                session_id: "test-session".to_string(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: Some(simulation_preparation(8)),
                run: None,
            },
        )
        .expect("newer session frame should be accepted");
        assert_eq!(
            current
                .simulation_preparation
                .as_ref()
                .expect("newer preparation snapshot")
                .revision,
            8
        );
        assert_eq!(current.simulation_preparation_revision, 8);
    }

    fn scalar_row(step: u64, e_total: f64) -> ScalarRow {
        ScalarRow {
            kind: fullmag_quantities::StepDataKind::PhysicalObservation,
            solver_progress: None,
            observation_frame: None,
            step,
            time: step as f64 * 1e-12,
            solver_dt: 1e-12,
            error_estimate: None,
            max_error: None,
            dt_suggested: None,
            rejected_attempts: 0,
            pseudo_time_s: None,
            active_runtime_s: None,
            mx: 0.0,
            my: 0.0,
            mz: 1.0,
            e_ex: 0.0,
            e_demag: 0.0,
            e_ext: 0.0,
            e_ani: 0.0,
            e_dmi: 0.0,
            e_rotated_dmi: Some(0.0),
            e_total,
            max_dm_dt: 0.0,
            max_h_eff: 0.0,
            max_h_demag: 0.0,
            max_torque_Apm: 0.0,
            max_torque_T: 0.0,
            per_object_scalars: HashMap::new(),
            direct_spin_torque: None,
            table_expressions: Vec::new(),
            unmeasured_scalars: Default::default(),
        }
    }

    fn add_physical_observation(
        current: &mut SessionStateResponse,
        step: u64,
        time: Option<f64>,
    ) {
        let mut row = scalar_row(step, 0.0);
        if let Some(time) = time {
            row.time = time;
        }
        bind_scalar_observation_frame(current, &mut row);
        current.scalar_rows.push(row);
    }

    fn live_state_with_magnetization(step: u64, magnetization: Vec<f64>) -> LiveState {
        LiveState {
            status: "running".to_string(),
            updated_at_unix_ms: 1_700_000_000_000 + step as u128,
            latest_step: StepUpdateView {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step,
                time: step as f64 * 1e-12,
                dt: 1e-12,
                pseudo_time_s: None,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                max_torque_all_Apm: 0.0,
                frozen_reference_max_drift: 0.0,
                active_dof_count: 0,
                frozen_dof_count: 0,
                free_dof_count: 0,
                wall_time_ns: 0,
                grid: [2, 1, 1],
                fem_mesh_generation_id: None,
                fem_mesh: None,
                magnetization: Some(magnetization),
                per_object_scalars: Default::default(),
                field_materialization_states: Vec::new(),
                preview_field: None,
                finished: false,
            },
        }
    }

    #[test]
    fn upsert_scalar_row_replaces_latest_sample() {
        let mut rows = vec![scalar_row(1, 1.0), scalar_row(2, 2.0)];

        assert!(upsert_scalar_row(&mut rows, scalar_row(2, 3.0)));

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].step, 2);
        assert_eq!(rows[1].e_total, 3.0);
    }

    #[test]
    fn upsert_scalar_row_rejects_modal_diagnostics_without_replacing_physical_sample() {
        let mut rows = vec![scalar_row(1, 1.25)];
        let mut modal = scalar_row(2, 0.0);
        modal.kind = fullmag_quantities::StepDataKind::SolverProgress;
        modal.solver_progress = Some(fullmag_quantities::SolverProgress::FemEigen {
            metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
        });
        assert!(!upsert_scalar_row(&mut rows, modal));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].e_total, 1.25);
    }

    #[test]
    fn unclassified_current_state_is_unavailable_but_physical_history_is_preserved() {
        let mut current = test_current_snapshot();
        current.scalar_rows.push(scalar_row(1, 1.25));
        assert!(!has_nonphysical_latest_step(&current));
        let mut modal = scalar_row(2, 0.0);
        modal.kind = fullmag_quantities::StepDataKind::LegacyUnclassified;
        modal
            .per_object_scalars
            .insert("fem_eigen_progress".into(), Default::default());
        current.scalar_rows.push(modal);
        assert!(has_nonphysical_latest_step(&current));
        assert_eq!(current.scalar_rows[0].e_total, 1.25);
        current.scalar_rows.push(scalar_row(3, 0.0));
        assert!(!has_nonphysical_latest_step(&current));
    }

    #[test]
    fn legal_progress_object_id_is_still_a_physical_scalar_row() {
        let mut row = scalar_row(3, 4.0);
        row.per_object_scalars.insert(
            "fem_eigen_progress".into(),
            HashMap::from([("measured_value".into(), 4.0)]),
        );
        assert!(row.is_physical_observation());
        assert!(upsert_scalar_row(&mut Vec::new(), row));
    }

    #[test]
    fn api_runtime_boundary_accepts_typed_progress_without_a_scalar_row() {
        let mut current = test_current_snapshot();
        let mut live_state = live_state_with_magnetization(8, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.magnetization = None;
        live_state.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        live_state.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
            },
        );
        let frame = CurrentLiveRuntimeFrameRequest {
            session_id: current.session.session_id.clone(),
            live_state: Some(live_state),
            frozen_spins_runtime_status: None,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };

        apply_current_live_runtime_frame(&mut current, frame).expect("coherent progress record");

        let latest = &current.live_state.as_ref().unwrap().latest_step;
        assert!(latest.is_solver_progress());
        assert!(current.scalar_rows.is_empty());
        assert!(has_nonphysical_latest_step(&current));
    }

    #[test]
    fn api_runtime_boundary_rejects_contradictory_progress_frames() {
        let mut current = test_current_snapshot();
        let mut live_state = live_state_with_magnetization(8, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        live_state.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
            },
        );
        let frame = CurrentLiveRuntimeFrameRequest {
            session_id: current.session.session_id.clone(),
            live_state: Some(live_state),
            frozen_spins_runtime_status: None,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };

        assert!(apply_current_live_runtime_frame(&mut current, frame).is_err());
        assert!(current.live_state.is_none());
    }

    #[test]
    fn cached_physical_field_sources_survive_a_later_solver_progress_callback() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-1").into());
        add_physical_observation(&mut current, 4, Some(4.0e-12));
        let node_values = vec![[1.0, 0.0, 0.0]; 4];
        let mut latest_fields: LatestFields = serde_json::from_value(json!({
            "H_eff": {
                "source_step": 4,
                "source_time_seconds": 4.0e-12,
                "values": node_values.clone()
            }
        }))
        .expect("physical field fixture");
        bind_latest_field_observation_frames(&mut current, &mut latest_fields)
            .expect("field should bind to the accepted physical row");
        current.latest_fields = latest_fields;

        let mut preview = preview_field("H_eff");
        preview.source_step = 4;
        preview.source_time_seconds = Some(4.0e-12);
        preview.original_grid = [4, 1, 1];
        preview.preview_grid = [4, 1, 1];
        preview.vector_field_values = node_values.into_iter().flatten().collect();
        preview.x_chosen_size = 4;
        preview.applied_x_chosen_size = 4;
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![preview]),
                clear_preview_cache: false,
            },
        )
        .expect("preview should bind to the same accepted physical row");

        let mut progress = live_state_with_magnetization(5, vec![1.0, 0.0, 0.0]);
        progress.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        progress.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
            },
        );
        progress.latest_step.magnetization = None;
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(progress),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("coherent solver progress callback");

        assert!(current.live_state.as_ref().unwrap().latest_step.is_solver_progress());
        assert!(latest_field_source_is_qualified(
            &current,
            "H_eff",
            current.latest_fields.get("H_eff").unwrap()
        ));
        assert!(preview_field_source_is_qualified(
            &current,
            current.preview_cache.get("H_eff").unwrap()
        ));
        assert!(resolved_current_field_source(&current, "H_eff", 3).is_some());
    }

    #[test]
    fn progress_or_legacy_step_cannot_create_physical_field_provenance() {
        for kind in [
            fullmag_quantities::StepDataKind::SolverProgress,
            fullmag_quantities::StepDataKind::LegacyUnclassified,
        ] {
            let mut current = test_current_snapshot();
            let mut latest_step = live_state_with_magnetization(4, vec![1.0, 0.0, 0.0]).latest_step;
            latest_step.kind = kind;
            latest_step.magnetization = None;
            latest_step.solver_progress = kind.is_solver_progress().then(|| {
                fullmag_quantities::SolverProgress::FemEigen {
                    metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
                }
            });
            current.live_state = Some(LiveState {
                status: "running".to_string(),
                updated_at_unix_ms: 1,
                latest_step,
            });
            let latest_fields = serde_json::from_value(json!({
                "H_eff": {
                    "source_step": 4,
                    "values": [[1.0, 0.0, 0.0]],
                    "layout": { "grid_cells": [1, 1, 1] }
                }
            }))
            .expect("unqualified field fixture");

            let result = apply_current_live_field_frame(
                &mut current,
                CurrentLiveFieldFrameRequest {
                    session_id: "test-session".to_string(),
                    latest_fields: Some(latest_fields),
                    replace_latest_fields: false,
                    field_generation: None,
                    preview_fields: None,
                    clear_preview_cache: false,
                },
            );

            assert!(result.is_err(), "{kind:?} must not qualify a raw field");
            assert!(current.latest_fields.get("H_eff").is_none());
        }
    }

    #[test]
    fn cached_active_preview_keeps_its_accepted_frame_after_progress_without_scalar_row() {
        let mut current = test_current_snapshot();
        let mut initial = live_state_with_magnetization(10, vec![1.0, 0.0, 0.0]);
        let mut preview = preview_field("H_eff");
        preview.source_step = 10;
        preview.source_time_seconds = Some(1e-11);
        initial.latest_step.preview_field = Some(preview);
        current.live_state = Some(initial);

        let mut next_physical = live_state_with_magnetization(11, vec![0.0, 1.0, 0.0]);
        next_physical.latest_step.preview_field = None;
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(next_physical),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("physical frame should carry the accepted preview");
        assert!(current.scalar_rows.is_empty());
        assert!(current.preview_cache.get("H_eff").is_some());

        let mut progress = live_state_with_magnetization(12, vec![0.0, 0.0, 1.0]);
        progress.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        progress.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.75)]),
            },
        );
        progress.latest_step.magnetization = None;
        progress.latest_step.preview_field = None;
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(progress),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("progress frame should not evict an independent accepted preview");

        let cached = current.preview_cache.get("H_eff").expect("cached preview");
        assert!(current.live_state.as_ref().unwrap().latest_step.is_solver_progress());
        assert!(preview_field_source_is_qualified(&current, cached));
        assert!(resolved_current_field_source(&current, "H_eff", 3).is_some());
    }

    #[test]
    fn accepted_latest_field_keeps_its_frame_after_progress_without_scalar_row() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(4, vec![1.0, 0.0, 0.0]));
        let latest_fields: LatestFields = serde_json::from_value(json!({
            "H_eff": {
                "source_step": 4,
                "source_time_seconds": 4.0e-12,
                "source_revision": 7,
                "carrier_fingerprint": "accepted-carrier",
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("physical latest-field fixture");
        let replay = latest_fields.clone();
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("field should bind to the current physical step");

        let mut progress = live_state_with_magnetization(5, vec![0.0, 1.0, 0.0]);
        progress.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        progress.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
            },
        );
        progress.latest_step.magnetization = None;
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(progress),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("solver progress should retain the independent latest field");

        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(replay),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("exact accepted field replay should keep its original frame");

        let cached = current.latest_fields.get("H_eff").expect("latest field");
        assert!(current.live_state.as_ref().unwrap().latest_step.is_solver_progress());
        assert!(latest_field_source_is_qualified(&current, "H_eff", cached));
        assert!(resolved_current_field_source(&current, "H_eff", 3).is_some());
    }

    #[test]
    fn changed_latest_field_cannot_reuse_accepted_frame_after_progress_without_scalar_row() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(4, vec![1.0, 0.0, 0.0]));
        let latest_fields: LatestFields = serde_json::from_value(json!({
            "H_eff": {
                "source_step": 4,
                "source_time_seconds": 4.0e-12,
                "source_revision": 7,
                "carrier_fingerprint": "accepted-carrier",
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("physical latest-field fixture");
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("field should bind to the current physical step");

        let mut progress = live_state_with_magnetization(5, vec![0.0, 1.0, 0.0]);
        progress.latest_step.kind = fullmag_quantities::StepDataKind::SolverProgress;
        progress.latest_step.solver_progress = Some(
            fullmag_quantities::SolverProgress::FemEigen {
                metrics: HashMap::from([("progress_fraction".into(), 0.5)]),
            },
        );
        progress.latest_step.magnetization = None;
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(progress),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("solver progress should retain the independent latest field");
        assert!(current.scalar_rows.is_empty());

        let accepted = current
            .latest_fields
            .get("H_eff")
            .expect("accepted latest field")
            .clone();
        let mut changed_payload = accepted.clone();
        changed_payload["values"][0][0] = json!(2.0);
        let mut changed_layout = accepted.clone();
        changed_layout["layout"]["grid_cells"][0] = json!(2);
        let mut changed_revision = accepted.clone();
        changed_revision["source_revision"] = json!(8);
        let mut changed_carrier = accepted.clone();
        changed_carrier["carrier_fingerprint"] = json!("replacement-carrier");

        for (change, value) in [
            ("payload", changed_payload),
            ("layout", changed_layout),
            ("source revision", changed_revision),
            ("carrier", changed_carrier),
        ] {
            assert!(
                !latest_field_source_is_qualified(&current, "H_eff", &value),
                "changed {change} must not inherit the accepted frame"
            );
            let mut latest_fields = LatestFields::default();
            latest_fields.insert("H_eff".to_string(), value);
            assert!(
                apply_current_live_field_frame(
                    &mut current,
                    CurrentLiveFieldFrameRequest {
                        session_id: "test-session".to_string(),
                        latest_fields: Some(latest_fields),
                        replace_latest_fields: false,
                        field_generation: None,
                        preview_fields: None,
                        clear_preview_cache: false,
                    },
                )
                .is_err(),
                "changed {change} must be rejected after progress"
            );
        }

        assert!(latest_field_source_is_qualified(
            &current,
            "H_eff",
            current.latest_fields.get("H_eff").expect("accepted field remains")
        ));
        assert!(resolved_current_field_source(&current, "H_eff", 3).is_some());
    }

    #[test]
    fn latest_field_without_time_uses_its_older_explicit_physical_step() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(5, vec![1.0, 0.0, 0.0]));
        apply_current_live_scalar_frame(
            &mut current,
            CurrentLiveScalarFrameRequest {
                session_id: "test-session".to_string(),
                latest_scalar_row: Some(scalar_row(4, 1.0)),
            },
        )
        .expect("older physical scalar source should be accepted");

        let mut fields: LatestFields = serde_json::from_value(json!({
            "H_eff": {
                "source_step": 4,
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("field with explicit step and absent time");
        bind_latest_field_observation_frames(&mut current, &mut fields)
            .expect("field should bind to the matching older physical row");

        let frame: crate::schemas::common::AcceptedObservationFrameRef = serde_json::from_value(
            fields.get("H_eff").unwrap()["observation_frame"].clone(),
        )
        .expect("accepted source frame");
        assert_eq!(frame.source_step, 4);
        assert_eq!(frame.source_time_seconds, Some(4.0e-12));
        assert_ne!(
            frame,
            accepted_observation_frame_ref(&current, 5, Some(5.0e-12)),
            "an older source must never inherit the current step's frame"
        );

        let mut moved_time: LatestFields = serde_json::from_value(json!({
            "H_ex": {
                "source_step": 4,
                "source_time_seconds": 5.0e-12,
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("field with contradictory explicit source time");
        assert!(bind_latest_field_observation_frames(&mut current, &mut moved_time).is_err());
        assert!(moved_time.get("H_ex").unwrap().get("observation_frame").is_none());
    }

    #[test]
    fn absorbing_boundary_publication_rejects_superseded_samples_and_retires_pending_fields() {
        let mut snapshot = test_current_snapshot();
        let values = json!({"values": [0.5, 0.2, 0.01], "layout": {"backend": "fdm_multilayer",
            "layers": [{"layer_id": "left", "value_offset": 0, "value_count": 1},
                {"layer_id": "right", "value_offset": 1, "value_count": 2}]},
            "authored_damping_revision": 8});
        snapshot.metadata = Some(json!({"authored_damping":
            crate::live_authored_damping::binding(8, Some(&values))}).into());
        replace_authored_damping(&mut snapshot, Some(values.clone()));
        assert_eq!(crate::live_authored_damping::native_layer_values(&snapshot, "right", 2).unwrap(), [0.2, 0.01]);
        let old_revision = snapshot.field_quantity_revisions["mat_alpha"];
        let original_metadata = json!({"execution_plan": {"backend_plan": {
            "kind": "fdm", "grid": {"cells": [3, 1, 1]},
            "material": {"damping": 0.01, "ms_field": [2.0, 2.0, 2.0]}
        }}});
        apply_current_live_metadata(&mut snapshot, original_metadata.clone());
        let terminal = |sequence| serde_json::from_value(json!({
            "session_id": "test-session", "replace_latest_fields": true,
            "field_generation": {"run_id": "test-run", "sequence": sequence},
            "clear_preview_cache": true, "latest_fields": {
                "mat_alpha": {"values": [0.01, 0.01, 0.01]},
                "mat_ms": {"values": [2.0, 2.0, 2.0]}
            }
        })).unwrap();
        apply_current_live_field_frame(&mut snapshot, terminal(1)).unwrap();
        assert_eq!(snapshot.latest_fields.get("mat_ms").unwrap()["values"], json!([2.0, 2.0, 2.0]));
        assert_eq!(snapshot.latest_fields.get("mat_alpha").unwrap()["values"], values["values"]);
        assert_eq!(snapshot.field_quantity_revisions["mat_alpha"], old_revision);
        let field = snapshot.latest_fields.get("mat_alpha").unwrap();
        assert!(latest_field_source_is_qualified(&snapshot, "mat_alpha", field));
        let mut wrong_layout = values.clone();
        wrong_layout["layout"]["layers"][0]["value_offset"] = json!(2);
        assert!(!latest_field_source_is_qualified(&snapshot, "mat_alpha", &wrong_layout));
        snapshot.metadata.as_mut().unwrap()["authored_damping"] = crate::live_authored_damping::binding(9, None);
        replace_authored_damping(&mut snapshot, None);
        assert!(snapshot.latest_fields.get("mat_alpha").is_none());
        assert!(snapshot.field_quantity_revisions["mat_alpha"] > old_revision);
        assert!(!latest_field_source_is_qualified(&snapshot, "mat_alpha", &values));
        apply_current_live_metadata(&mut snapshot, original_metadata.clone());
        apply_current_live_field_frame(&mut snapshot, terminal(2)).unwrap();
        assert!(snapshot.latest_fields.get("mat_alpha").is_none());
        crate::live_authored_damping::retire_for_prepared_domain(&mut snapshot);
        apply_current_live_metadata(&mut snapshot, original_metadata);
        assert_eq!(snapshot.latest_fields.get("mat_alpha").unwrap()["values"], json!([0.01, 0.01, 0.01]));
    }

    #[test]
    fn authored_material_fields_keep_only_exact_execution_plan_values() {
        let mut current = test_current_snapshot();
        apply_current_live_metadata(
            &mut current,
            json!({
                "execution_plan": {
                    "backend_plan": {
                        "kind": "fdm",
                        "grid": { "cells": [2, 1, 1] },
                        "material": {
                            "ms_field": [800000.0, 800000.0],
                            "saturation_magnetisation": 800000.0
                        }
                    }
                }
            }),
        );
        let authored = current.latest_fields.get("mat_ms").expect("material field");
        assert!(latest_field_source_is_qualified(&current, "mat_ms", authored));

        let unrelated = json!({ "values": [0.0, 0.0] });
        assert!(!latest_field_source_is_qualified(&current, "mat_ms", &unrelated));
    }

    #[test]
    fn upsert_scalar_row_rejects_older_samples() {
        let mut rows = vec![scalar_row(1, 1.0), scalar_row(3, 3.0)];

        assert!(!upsert_scalar_row(&mut rows, scalar_row(2, 2.0)));

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].step, 1);
        assert_eq!(rows[1].step, 3);
    }

    #[test]
    fn desktop_grid_receipt_restores_plan_owned_damping_only_for_the_current_scene() {
        let mut snapshot = test_current_snapshot();
        snapshot.scene_document = Some(region_owned_scene_document(7));
        snapshot.metadata = Some(json!({
            "authored_damping": crate::live_authored_damping::binding(7, None),
            "docker_startup": {"request_id": "earlier-run"},
            "meshing_capabilities": {"available": false},
            "magnetic_state_present": false,
        }).into());
        let certificate = |origin| fullmag_ir::FdmGridCertificateIR::new(
            [origin, 0.0, 0.0], [2, 1, 1], [1.0e-9; 3], 2, 1024,
        ).unwrap();
        let receipt = |revision, plan_certificate, build_certificate| serde_json::from_value(json!({
            "session_id": "test-session",
            "mesh_workspace": {"last_build_summary": {
                "status": "completed", "source_scene_revision": revision,
                "grid_certificate": build_certificate,
            }},
            "metadata": {
                "prepared_grid_scene_revision": revision,
                "execution_plan": {"backend_plan": {
                    "kind": "fdm", "grid": {"cells": [2, 1, 1]},
                    "grid_certificate": plan_certificate,
                    "material": {"alpha_field": [0.01, 0.3]},
                }},
                "artifact_layout": {"backend": "fdm", "grid_cells": [2, 1, 1]},
                "meshing_capabilities": {"available": true},
            },
        })).unwrap();
        let current = Some(certificate(0.0));
        for invalid in [
            receipt(6, current.clone(), current.clone()),
            receipt(7, None, None),
            receipt(7, current.clone(), Some(certificate(1.0e-9))),
        ] {
            assert!(apply_current_live_snapshot(&mut snapshot, invalid).is_err());
            assert_eq!(crate::live_authored_damping::publication_revision(&snapshot), Some(7));
        }
        apply_current_live_snapshot(&mut snapshot, receipt(7, current.clone(), current)).unwrap();
        let alpha = snapshot.latest_fields.get("mat_alpha").expect("prepared damping");
        assert_eq!(alpha["values"], json!([0.01, 0.3]));
        assert!(latest_field_source_is_qualified(&snapshot, "mat_alpha", alpha));
        assert!(alpha.get("observation_frame").is_none());
        let metadata = snapshot.metadata.as_ref().unwrap();
        assert_eq!(metadata["docker_startup"]["request_id"], "earlier-run");
        assert_eq!(metadata["meshing_capabilities"]["available"], true);
        assert!(metadata.get("magnetic_state_present").is_none());
    }

    #[test]
    fn metadata_material_fields_use_canonical_preview_quantity_ids() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });

        current.fem_mesh = Some(domain_fem_mesh("stale-fem-domain").into());
        apply_current_live_metadata(
            &mut current,
            json!({
                "execution_plan": {
                    "backend_plan": {
                        "kind": "fdm",
                        "grid": { "cells": [2, 1, 1] },
                        "material": {
                            "ms_field": [800000.0, 400000.0],
                            "a_field": [1.3e-11, 1.1e-11],
                            "alpha_field": [0.01, 0.02]
                        },
                        "dind_field": [0.0, 0.001],
                        "dbulk_field": [0.0, 1000.0]
                    }
                }
            }),
        );

        assert!(current.fem_mesh.is_none());
        assert!(current.latest_fields.get("mat_ms").is_some());
        assert!(current.latest_fields.get("mat_aex").is_some());
        assert!(current.latest_fields.get("mat_alpha").is_some());
        assert!(current.latest_fields.get("mat_dind").is_some());
        assert!(current.latest_fields.get("mat_dbulk").is_some());
        assert!(current.latest_fields.get("Ms").is_none());
        assert!(current.latest_fields.get("Aex").is_none());
    }

    #[test]
    fn fem_material_expansion_reuses_dense_counts_and_only_expands_inline_singletons() {
        let mut fields = LatestFields::default();
        fields.insert("mat_ms".into(), json!({"values": [[1.0, 2.0], 3.0]}));
        fields.insert("mat_alpha".into(), json!({"values": [[0.02]], "sample_location": "node"}));
        fields.insert("mat_aex".into(), json!({"accepted_binary_field": {}, "values": [4.0]}));
        fields.insert("mat_dind".into(), json!({"values": [null, []]}));
        let original = fields.clone();

        expand_uniform_material_latest_fields(&mut fields, 3);

        // A subsequent snapshot must reuse this count, even for nested values.
        let dense = original.get_shared("mat_ms").unwrap();
        assert_eq!(dense.memoized_count(|_| panic!("dense field count was not cached")), 3);
        for id in ["mat_ms", "mat_aex", "mat_dind"] {
            assert!(std::ptr::eq(original.get(id).unwrap(), fields.get(id).unwrap()));
        }
        assert_eq!(fields.get("mat_alpha").unwrap(), &json!({
            "values": [0.02, 0.02, 0.02], "sample_location": "node"
        }));

        fields.insert("mat_ms".into(), json!({"values": [7.0]}));
        expand_uniform_material_latest_fields(&mut fields, 3);
        assert_eq!(fields.get("mat_ms").unwrap()["values"], json!([7.0, 7.0, 7.0]));
    }

    #[test]
    fn metadata_uniform_material_constants_publish_material_quantities() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });

        apply_current_live_metadata(
            &mut current,
            json!({
                "execution_plan": {
                    "backend_plan": {
                        "kind": "fdm",
                        "grid": { "cells": [2, 2, 1] },
                        "material": {
                            "saturation_magnetisation": 800000.0,
                            "exchange_stiffness": 1.3e-11,
                            "damping": 0.02
                        }
                    }
                }
            }),
        );

        let ms_values = current
            .latest_fields
            .get("mat_ms")
            .map(flatten_json_field_values)
            .expect("uniform Ms should be published as material quantity");
        assert_eq!(ms_values, vec![800000.0; 4]);
        let aex_values = current
            .latest_fields
            .get("mat_aex")
            .map(flatten_json_field_values)
            .expect("uniform Aex should be published as material quantity");
        assert_eq!(aex_values, vec![1.3e-11; 4]);
        let alpha_values = current
            .latest_fields
            .get("mat_alpha")
            .map(flatten_json_field_values)
            .expect("uniform alpha should be published as material quantity");
        assert_eq!(alpha_values, vec![0.02; 4]);
    }

    #[test]
    fn surface_preview_mesh_update_does_not_replace_domain_mesh() {
        let mut current = test_current_snapshot();
        let domain_mesh = domain_fem_mesh("domain-gen-1");

        apply_fem_mesh_update(&mut current, domain_mesh);
        let mesh_revision = current.mesh_revision;

        apply_fem_mesh_update(&mut current, surface_preview_mesh());

        let mesh = current.fem_mesh.as_ref().expect("domain mesh is preserved");
        assert_eq!(mesh.mesh_id, "domain-mesh-id");
        assert_eq!(mesh.generation_id.as_deref(), Some("domain-gen-1"));
        assert_eq!(current.mesh_revision, mesh_revision);
    }

    #[test]
    fn runtime_frame_accepts_stage_mesh_once_and_preserves_it_across_steps() {
        let mut current = test_current_snapshot();
        let session_id = current.session.session_id.clone();
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: session_id.clone(),
                live_state: None,
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: Some(domain_fem_mesh("domain-gen-1")),
            },
        )
        .expect("initial stage mesh frame should apply");
        let mesh_revision = current.mesh_revision;

        for _ in 0..12 {
            apply_current_live_runtime_frame(
                &mut current,
                CurrentLiveRuntimeFrameRequest {
                    session_id: session_id.clone(),
                    live_state: None,
                    frozen_spins_runtime_status: None,
                    engine_log: None,
                    solver_profile: None,
                    fem_mesh: None,
                },
            )
            .expect("generation-only step frame should preserve stage mesh");
        }

        assert_eq!(current.mesh_revision, mesh_revision);
        assert_eq!(
            current
                .fem_mesh
                .as_ref()
                .and_then(|mesh| mesh.generation_id.as_deref()),
            Some("domain-gen-1")
        );
    }

    #[test]
    fn fem_mesh_identity_changes_for_same_count_connectivity_change() {
        let mut current = test_current_snapshot();
        let first_mesh = domain_fem_mesh("domain-gen-1");
        let mut remeshed = domain_fem_mesh("domain-gen-1");
        remeshed.set_tet4_cells(vec![[0, 1, 3, 2]]);

        apply_fem_mesh_update(&mut current, first_mesh);
        let mesh_revision = current.mesh_revision;
        let mesh_build_revision = current.mesh_build_revision;

        apply_fem_mesh_update(&mut current, remeshed);

        assert!(current.mesh_revision > mesh_revision);
        assert!(current.mesh_build_revision > mesh_build_revision);
    }

    #[test]
    fn runtime_frame_publishes_and_clears_solver_owned_frozen_spins_status() {
        let mut current = test_current_snapshot();
        let session_id = current.session.session_id.clone();
        let status = fullmag_runner::constraints::FrozenSpinsRuntimeStatus {
            schema: fullmag_runner::constraints::FROZEN_SPINS_RUNTIME_STATUS_SCHEMA.to_string(),
            constraint_activation_epochs: [("pin".to_string(), 2)].into_iter().collect(),
            active_constraint_ids: ["pin".to_string()].into_iter().collect(),
            resolved_constraint_set_revision: 3,
            topology_fingerprint: "grid-sha".to_string(),
            source_state_revision: Some(17),
            mask_sha256: "a".repeat(64),
            reference_sha256: "b".repeat(64),
            active_site_count: 8,
            frozen_site_count: 1,
            free_site_count: 7,
            vector_dimension: 3,
            scalar_component_dof_count: 24,
        };
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: session_id.clone(),
                live_state: None,
                frozen_spins_runtime_status: Some(status.clone()),
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("solver activation status frame should apply");
        let published: fullmag_runner::constraints::FrozenSpinsRuntimeStatus =
            serde_json::from_value(
                current.metadata.as_ref().unwrap()["frozen_spins_runtime_status"].clone(),
            )
            .unwrap();
        assert_eq!(published, status);

        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id,
                live_state: None,
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("constraint-free runtime status frame should apply");
        assert!(current
            .metadata
            .as_ref()
            .and_then(|value| value.get("frozen_spins_runtime_status"))
            .is_none());
    }

    #[test]
    fn fem_mesh_identity_ignores_non_topological_part_order_change() {
        let mut current = test_current_snapshot();
        let mut first_mesh = domain_fem_mesh("domain-gen-1");
        first_mesh.mesh_parts = vec![
            test_mesh_part("part:a", vec![0, 1, 2]),
            test_mesh_part("part:b", vec![1, 2, 3]),
        ];
        let mut remeshed = first_mesh.clone();
        remeshed.mesh_parts.swap(0, 1);

        apply_fem_mesh_update(&mut current, first_mesh);
        let mesh_revision = current.mesh_revision;
        let mesh_build_revision = current.mesh_build_revision;

        apply_fem_mesh_update(&mut current, remeshed);

        assert_eq!(current.mesh_revision, mesh_revision);
        assert_eq!(current.mesh_build_revision, mesh_build_revision);
    }

    #[test]
    fn mesh_statistics_update_bumps_mesh_revision() {
        let mut current = test_current_snapshot();

        apply_mesh_workspace_update(
            &mut current,
            json!({
                "mesh_summary": { "nodes": 4, "elements": 2 },
                "last_build_summary": {
                    "kind": "mesh_build_summary",
                    "mesh_statistics": {
                        "scopes": [
                            { "kind": "airbox", "marker": 0, "element_count": 10 }
                        ]
                    }
                }
            }),
        );
        let mesh_revision = current.mesh_revision;

        apply_mesh_workspace_update(
            &mut current,
            json!({
                "mesh_summary": { "nodes": 4, "elements": 2 },
                "last_build_summary": {
                    "kind": "mesh_build_summary",
                    "mesh_statistics": {
                        "scopes": [
                            { "kind": "airbox", "marker": 0, "element_count": 59_244 }
                        ]
                    }
                }
            }),
        );

        assert!(current.mesh_revision > mesh_revision);
    }

    #[test]
    fn indeterminate_mesh_heartbeat_bumps_only_build_revision() {
        let mut current = test_current_snapshot();
        apply_mesh_workspace_update(
            &mut current,
            json!({
                "mesh_summary": { "nodes": 4, "elements": 2 },
                "mesh_pipeline_status": [{
                    "id": "meshing",
                    "status": "active",
                    "duration_ms": 10_000,
                    "attempt_index": 2,
                    "algorithm_3d": "HXT",
                    "attempt_status": "active",
                    "progress_label": "Attempt 2 — HXT — progress indeterminate"
                }]
            }),
        );
        let mesh_revision = current.mesh_revision;
        let mesh_build_revision = current.mesh_build_revision;

        apply_mesh_workspace_update(
            &mut current,
            json!({
                "mesh_summary": { "nodes": 4, "elements": 2 },
                "mesh_pipeline_status": [{
                    "id": "meshing",
                    "status": "active",
                    "duration_ms": 25_000,
                    "attempt_index": 2,
                    "algorithm_3d": "HXT",
                    "attempt_status": "active",
                    "progress_label": "Attempt 2 — HXT — progress indeterminate"
                }]
            }),
        );

        assert_eq!(current.mesh_revision, mesh_revision);
        assert!(current.mesh_build_revision > mesh_build_revision);
    }

    #[test]
    fn accepted_scalar_series_rotates_independently_of_step_clock() {
        let mut current = test_current_snapshot();
        let identity = |step: &str, attempt: &str| crate::types::AcceptedLiveScalarIdentity {
            run_id: "run".into(),
            task_id: format!("task-{step}"),
            step_id: step.into(),
            case_id: "default".into(),
            attempt_id: attempt.into(),
            ownership_epoch: 1,
        };
        let a = identity("a", "attempt-a");
        let b = identity("b", "attempt-b");
        let c = identity("c", "attempt-c");

        assert!(select_current_accepted_scalar_series(&mut current, "run", Some(&a)));
        apply_current_live_accepted_scalar_row(&mut current, &a, scalar_row(0, 1.0)).unwrap();
        let revision_a = current.scalar_revision;
        assert!(select_current_accepted_scalar_series(&mut current, "run", Some(&b)));
        assert!(current.scalar_rows.is_empty());
        assert!(apply_current_live_accepted_scalar_row(&mut current, &a, scalar_row(0, 1.0)).is_err());
        apply_current_live_accepted_scalar_row(&mut current, &b, scalar_row(0, 2.0)).unwrap();
        assert_eq!(current.scalar_rows.len(), 1);
        assert_eq!(current.scalar_rows[0].e_total, 2.0);
        assert!(current.scalar_revision > revision_a);

        apply_current_live_accepted_scalar_row(&mut current, &b, scalar_row(20, 3.0)).unwrap();
        assert!(!select_current_accepted_scalar_series(&mut current, "run", Some(&b)));
        assert!(select_current_accepted_scalar_series(&mut current, "run", Some(&c)));
        apply_current_live_accepted_scalar_row(&mut current, &c, scalar_row(0, 4.0)).unwrap();
        assert_eq!(current.scalar_rows.len(), 1);
        assert_eq!(current.scalar_rows[0].e_total, 4.0);
        let series = current.latest_scalar_source.as_ref().unwrap().series.as_ref().unwrap();
        assert_eq!(series.identity, c);
        assert_eq!(series.row_revisions, vec![current.scalar_revision]);
        let revision_c = current.scalar_revision;
        apply_current_live_accepted_scalar_row(&mut current, &c, scalar_row(0, 5.0)).unwrap();
        assert!(current.scalar_revision > revision_c);
        assert_eq!(current.scalar_rows.len(), 1);
        assert_eq!(current.scalar_rows[0].e_total, 5.0);
        assert_eq!(
            current.latest_scalar_source.as_ref().unwrap().series.as_ref().unwrap().row_revisions,
            vec![current.scalar_revision],
        );
        assert!(select_current_accepted_scalar_series(&mut current, "new-run", None));
        assert!(current.scalar_rows.is_empty());
    }

    #[test]
    fn scalar_frame_revisions_track_latest_replacements_not_stale_rows() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });

        apply_current_live_scalar_frame(
            &mut current,
            CurrentLiveScalarFrameRequest {
                session_id: "test-session".to_string(),
                latest_scalar_row: Some(scalar_row(2, 2.0)),
            },
        )
        .expect("first scalar frame should apply");
        assert_eq!(current.scalar_revision, 1);
        assert_eq!(current.scalar_rows.len(), 1);

        apply_current_live_scalar_frame(
            &mut current,
            CurrentLiveScalarFrameRequest {
                session_id: "test-session".to_string(),
                latest_scalar_row: Some(scalar_row(2, 3.0)),
            },
        )
        .expect("latest scalar replacement should apply");
        assert_eq!(current.scalar_revision, 2);
        assert_eq!(current.scalar_rows.len(), 1);
        assert_eq!(current.scalar_rows[0].e_total, 3.0);

        apply_current_live_scalar_frame(
            &mut current,
            CurrentLiveScalarFrameRequest {
                session_id: "test-session".to_string(),
                latest_scalar_row: Some(scalar_row(1, 1.0)),
            },
        )
        .expect("stale scalar frame should be ignored without failing");
        assert_eq!(current.scalar_revision, 2);
        assert_eq!(current.scalar_rows.len(), 1);
        assert_eq!(current.scalar_rows[0].step, 2);
    }

    #[test]
    fn accepted_observation_frames_remain_bound_after_topology_revision_changes() {
        let mut current = test_current_snapshot();
        current.mesh_revision = 7;
        apply_current_live_scalar_frame(
            &mut current,
            CurrentLiveScalarFrameRequest {
                session_id: "test-session".to_string(),
                latest_scalar_row: Some(scalar_row(4, 1.0)),
            },
        )
        .expect("scalar frame should apply");
        let mut fields: LatestFields = serde_json::from_value(json!({
            "H_eff": {
                "source_step": 4,
                "source_time_seconds": 4e-12,
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("field fixture");
        bind_latest_field_observation_frames(&mut current, &mut fields)
            .expect("field should bind to the accepted scalar source");

        let scalar_frame = current.scalar_rows[0]
            .observation_frame
            .clone()
            .expect("scalar observation frame");
        let field_frame: crate::schemas::common::AcceptedObservationFrameRef =
            serde_json::from_value(fields.get("H_eff").unwrap()["observation_frame"].clone())
                .expect("field observation frame");
        assert_eq!(scalar_frame, field_frame);

        current.mesh_revision = 8;
        assert_eq!(
            current.scalar_rows[0]
                .observation_frame
                .as_ref()
                .unwrap()
                .topology_revision,
            "7"
        );
        assert_eq!(field_frame.topology_revision, "7");
    }

    #[test]
    fn live_magnetization_revision_tracks_runtime_values_when_latest_field_exists() {
        let mut current = test_current_snapshot();
        let stale_latest_fields: LatestFields = serde_json::from_value(json!({
            "m": {
                "values": [
                    [9.0, 9.0, 9.0],
                    [8.0, 8.0, 8.0]
                ],
                "layout": {
                    "grid_cells": [2, 1, 1]
                }
            }
        }))
        .expect("mock latest_fields should deserialize");

        apply_current_live_snapshot(
            &mut current,
            CurrentLiveSnapshotRequest {
                frozen_spins_runtime_status: None,
                session_id: "test-session".to_string(),
                coupled_checkpoint: None,
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: None,
                run: None,
                live_state: Some(live_state_with_magnetization(
                    1,
                    vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                )),
                latest_scalar_row: None,
                latest_fields: Some(stale_latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("initial live frame should apply");
        let first_quantity_revision = current
            .field_quantity_revisions
            .get("m")
            .copied()
            .expect("live magnetization should publish a quantity revision");
        let first_sample_revision = current.field_samples_revision;

        apply_current_live_snapshot(
            &mut current,
            CurrentLiveSnapshotRequest {
                frozen_spins_runtime_status: None,
                session_id: "test-session".to_string(),
                coupled_checkpoint: None,
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: None,
                run: None,
                live_state: Some(live_state_with_magnetization(
                    10,
                    vec![0.0, 1.0, 0.0, -1.0, 0.0, 0.0],
                )),
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("updated live frame should apply");

        assert!(
            current.field_quantity_revisions["m"] > first_quantity_revision,
            "live magnetization must bump the m field revision even when stale latest_fields.m remains"
        );
        assert!(
            current.field_samples_revision > first_sample_revision,
            "field samples revision must advance so realtime emits fields:samples and field-vector ETags change"
        );
    }

    #[test]
    fn idle_display_refresh_preserves_magnetization_source_state_revision() {
        let mut current = test_current_snapshot();
        current.metadata = Some(
            json!({
                "artifact_layout": {
                    "backend": "fdm",
                    "grid_cells": [1, 1, 1]
                }
            })
            .into(),
        );
        add_physical_observation(&mut current, 0, Some(0.0));

        let mut initial = preview_field("m");
        initial.source_step = 0;
        initial.source_time_seconds = Some(0.0);
        initial.source_revision = 1;
        initial.config_revision = 1;
        initial.materialized_at_unix_ms = 1_700_000_000_100;
        initial.vector_field_values = vec![0.0, 1.0, 0.0];

        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![initial.clone()]),
                clear_preview_cache: false,
            },
        )
        .expect("initial m preview frame should apply");
        let first_revision = current.field_quantity_revisions["m"];
        assert!(first_revision > 0);

        let mut reexported = initial.clone();
        reexported.source_revision = 2;
        reexported.config_revision = 2;
        reexported.materialized_at_unix_ms = 1_700_000_000_900;
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![reexported]),
                clear_preview_cache: false,
            },
        )
        .expect("display-selection re-export of unchanged m should apply");
        assert_eq!(
            current.field_quantity_revisions["m"], first_revision,
            "display-selection refresh of identical m must not churn source_state_revision"
        );

        let mut modified = initial;
        modified.source_revision = 3;
        modified.config_revision = 3;
        modified.materialized_at_unix_ms = 1_700_000_001_500;
        modified.vector_field_values = vec![1.0, 0.0, 0.0];
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![modified]),
                clear_preview_cache: false,
            },
        )
        .expect("changed m payload should apply");
        assert!(
            current.field_quantity_revisions["m"] > first_revision,
            "changed m payload must advance source_state_revision"
        );
    }

    #[test]
    fn stage_execution_reconciliation_marks_matching_command_terminal() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });
        current.stage_execution = Some(StageExecutionState {
            total_stages: 1,
            completed_stage_indexes: vec![0],
            stages: vec![StageExecutionRecord {
                stage_id: None,
                authored_stage_id: None,
                antenna_solve_stage_id: None,
                antenna_progress: None,
                kind: None,
                status: StageLifecycleState::Completed,
                command_id: Some("cmd-stage-0".into()),
                mesh_generation_id: None,
                mesh_topology_fingerprint: None,
                mesh_revision: None,
                started_at_unix_ms: Some(1_700_000_000_000),
                applied_step: None,
                completed_step: None,
                applied_time_seconds: None,
                segment_id: None,
                completed_at_unix_ms: Some(1_700_000_001_000),
                reason: None,
                converged: false,
                metric: None,
                artifact_refs: Vec::new(),
                checkpoint_ref: None,
                loaded_state_ref: None,
                resume_from_checkpoint_ref: None,
                state_transition: None,
                state_transition_kind: None,
                state_transition_reason: None,
                state_transfer_operator_kind: None,
                state_transition_ui_presentation: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
                progress_percent: None,
                progress_label: None,
                progress_detail: None,
                last_progress_unix_ms: None,
                current_field_m_t: None,
                current_point_index: None,
                current_settle_step_index: None,
                current_settle_step_kind: None,
                current_settle_step_method: None,
                parallel_execution: None,
            }],
            stage_statuses: vec![StageLifecycleState::Completed],
            active_stage_index: None,
            active_stage_kind: None,
            runtime_state: RuntimeLifecycleState::Completed,
        });

        let mut ledger = VecDeque::from([TrackedCommandRecord {
            command: session_command("cmd-stage-0", "run"),
            request_id: None,
            status: CommandLifecycleState::Dispatched,
            dispatched_at_unix_ms: Some(1_700_000_000_500),
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        }]);

        assert!(reconcile_command_ledger_from_stage_execution(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        let record = ledger.front().expect("ledger record should remain");
        assert_eq!(record.status, CommandLifecycleState::Completed);
        assert_eq!(
            record.completion_status,
            Some(CommandCompletionState::Completed)
        );
        assert_eq!(record.completed_at_unix_ms, Some(1_700_000_001_000));
    }

    #[test]
    fn snapshot_reconciliation_marks_compute_commands_terminal() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
        current.latest_fields =
            serde_json::from_value(json!({"m": {"generation": 1}})).expect("valid fields fixture");
        add_physical_observation(&mut current, 1, None);

        let mut fields_command = tracked_command("cmd-fields", "compute_fields");
        fields_command.command.field_materialization_requirements =
            vec![crate::schemas::runtime::FieldMaterializationRequirement {
                quantity_ids: vec!["m".to_string()],
                scope_kind: "full".to_string(),
                scope_id: None,
                generation_id: domain_generation_id(&current),
                carrier_fingerprint: None,
            }];
        let mut preview = preview_field("m");
        preview.source_step = 1;
        preview.source_time_seconds = Some(1e-12);
        merge_cached_preview_fields(&mut current.preview_cache, vec![preview]);
        current.engine_log.push(command_engine_log(
            "cmd-fields",
            1_700_000_001_000,
            "success",
            "Field snapshots computed for the current magnetization",
        ));
        current.engine_log.push(command_engine_log(
            "cmd-energies",
            1_700_000_001_000,
            "success",
            "Energies computed for the current magnetization",
        ));
        let mut ledger = VecDeque::from([
            fields_command,
            tracked_command("cmd-energies", "compute_energies"),
        ]);

        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        for record in ledger {
            assert_eq!(record.status, CommandLifecycleState::Completed);
            assert_eq!(
                record.completion_status,
                Some(CommandCompletionState::Completed)
            );
            assert_eq!(record.completed_at_unix_ms, Some(1_700_000_002_000));
        }
    }

    #[test]
    fn snapshot_reconciliation_keeps_energy_command_pending_until_its_result() {
        let mut current = test_current_snapshot();
        current.session.status = "waiting_for_compute".to_string();
        current.runtime_status = build_runtime_status_view("waiting_for_compute");
        current.scalar_rows.push(scalar_row(1, 2.0));
        current.engine_log.push(command_engine_log(
            "cmd-energies",
            1_700_000_000_499,
            "success",
            "Energies computed for the current magnetization",
        ));

        let mut ledger = VecDeque::from([tracked_command("cmd-energies", "compute_energies")]);

        assert!(!reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));
        assert_eq!(ledger.front().unwrap().status, CommandLifecycleState::Dispatched);
        assert_eq!(ledger.front().unwrap().completion_status, None);

        current.engine_log.push(command_engine_log(
            "cmd-energies",
            1_700_000_002_001,
            "error",
            "Compute energies failed: missing antenna basis",
        ));
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_002
        ));

        let record = ledger.front().expect("ledger record should remain");
        assert_eq!(record.status, CommandLifecycleState::Failed);
        assert_eq!(
            record.completion_status,
            Some(CommandCompletionState::Failed)
        );
        assert_eq!(record.completed_at_unix_ms, Some(1_700_000_002_002));
    }

    #[test]
    fn snapshot_reconciliation_does_not_apply_foreign_identified_logs_to_solver_commands() {
        for kind in ["run", "relax", "solve"] {
            let mut current = test_current_snapshot();
            current.session.status = "awaiting_command".to_string();
            current.runtime_status = build_runtime_status_view("awaiting_command");
            let record = tracked_command("cmd-target", kind);
            let dispatched_at = record.dispatched_at_unix_ms.unwrap();
            for (log_id, timestamp, marker, expected) in [
                (Some("cmd-other"), dispatched_at, "failed antenna stage-output resolution", CommandCompletionState::Completed),
                (Some("cmd-other"), dispatched_at, "cancelled", CommandCompletionState::Completed),
                (Some("cmd-target"), dispatched_at - 1, "failed", CommandCompletionState::Completed),
                (Some("cmd-target"), dispatched_at, "failed antenna stage-output resolution", CommandCompletionState::Failed),
                (Some("cmd-target"), dispatched_at, "Error", CommandCompletionState::Failed),
                (Some("cmd-target"), dispatched_at, "cancelled", CommandCompletionState::Cancelled),
                (None, dispatched_at, "failed", CommandCompletionState::Failed),
                (None, dispatched_at, "cancelled", CommandCompletionState::Cancelled),
            ] {
                let entry = match log_id {
                    Some(command_id) => command_engine_log(command_id, timestamp, "system", marker),
                    None => engine_log(timestamp, "system", marker),
                };
                current.engine_log = vec![entry];
                assert_eq!(
                    infer_dispatched_command_completion(&record, &current),
                    Some(expected),
                    "{kind} must isolate named logs while preserving legacy anonymous outcomes"
                );
            }
        }
    }

    #[test]
    fn snapshot_reconciliation_requires_fresh_exact_identity_for_compute_and_import_results() {
        let cases = [
            ("compute_fields", "Field snapshots computed", CommandCompletionState::Completed),
            ("compute_fields", "Compute fields failed", CommandCompletionState::Failed),
            ("compute_energies", "Energies computed", CommandCompletionState::Completed),
            ("compute_energies", "Compute energies failed", CommandCompletionState::Failed),
            ("load_state", "Loaded workspace state from state.h5", CommandCompletionState::Completed),
            ("load_state", "Failed to load workspace state", CommandCompletionState::Failed),
        ];
        for (kind, marker, expected) in cases {
            let mut current = test_current_snapshot();
            current.metadata = Some(json!({
                "artifact_layout": { "backend": "fdm", "grid_cells": [1, 1, 1] }
            }).into());
            if kind == "compute_fields" {
                add_physical_observation(&mut current, 0, None);
            }
            merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field("m")]);
            let mut record = tracked_command("cmd-target", kind);
            if kind == "compute_fields" {
                record.command.field_materialization_requirements =
                    vec![crate::schemas::runtime::FieldMaterializationRequirement {
                        quantity_ids: vec!["m".to_string()],
                        scope_kind: "full".to_string(),
                        scope_id: None,
                        generation_id: domain_generation_id(&current),
                        carrier_fingerprint: None,
                    }];
                assert_eq!(command_readiness_matches_requirements(&record, &current), Ok(true));
            }
            let dispatched_at = record.dispatched_at_unix_ms.unwrap();
            assert_eq!(infer_dispatched_command_completion(&record, &current), None);
            for entry in [
                engine_log(dispatched_at, "system", marker),
                command_engine_log("cmd-other", dispatched_at, "system", marker),
                command_engine_log("cmd-target", dispatched_at - 1, "system", marker),
            ] {
                current.engine_log = vec![entry];
                assert_eq!(
                    infer_dispatched_command_completion(&record, &current),
                    None,
                    "{kind} must not accept an uncorrelated, foreign or stale result"
                );
            }
            current.engine_log = vec![command_engine_log(
                "cmd-target", dispatched_at, "system", marker,
            )];
            assert_eq!(infer_dispatched_command_completion(&record, &current), Some(expected));
        }
    }

    #[test]
    fn runtime_status_prefers_waiting_for_compute_gate_over_stale_live_state() {
        let mut current = test_current_snapshot();
        current.session.status = "waiting_for_compute".to_string();
        current.live_state = Some(LiveState {
            status: "running".to_string(),
            updated_at_unix_ms: 1_700_000_000_000,
            latest_step: StepUpdateView {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step: 0,
                time: 0.0,
                dt: 0.0,
                pseudo_time_s: None,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                max_torque_all_Apm: 0.0,
                frozen_reference_max_drift: 0.0,
                active_dof_count: 0,
                frozen_dof_count: 0,
                free_dof_count: 0,
                wall_time_ns: 0,
                grid: [1, 1, 1],
                fem_mesh_generation_id: None,
                fem_mesh: None,
                magnetization: None,
                per_object_scalars: Default::default(),
                field_materialization_states: Vec::new(),
                preview_field: None,
                finished: false,
            },
        });

        refresh_runtime_status(&mut current);

        assert_eq!(
            effective_runtime_status_code(&current),
            "waiting_for_compute"
        );
        assert_eq!(
            current.runtime_status.kind,
            RuntimeStatus::WaitingForCompute
        );
        assert!(!current.runtime_status.is_busy);
        assert!(current.runtime_status.can_accept_commands);
    }

    #[test]
    fn terminal_run_history_does_not_close_a_ready_workspace() {
        let mut current = test_current_snapshot();
        current.session.status = "awaiting_command".into();
        current.run = Some(serde_json::from_value(serde_json::json!({
            "run_id": "test-run", "session_id": "test-session", "status": "completed",
            "total_steps": 1, "artifact_dir": "",
        })).unwrap());
        current.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::Completed, None, StageLifecycleState::Completed,
        ));

        refresh_runtime_status(&mut current);
        assert_eq!(current.runtime_status.code, "awaiting_command");
        assert_eq!(current.run.as_ref().unwrap().status, "completed");
        assert_eq!(current.stage_execution.as_ref().unwrap().runtime_state,
            RuntimeLifecycleState::Completed);

        current.stage_execution.as_mut().unwrap().runtime_state = RuntimeLifecycleState::Running;
        refresh_runtime_status(&mut current);
        assert_eq!(current.runtime_status.code, "running");

        current.session.status = "closed".into();
        assert_eq!(effective_runtime_status_code(&current), "closed");
    }

    #[test]
    fn runtime_status_prefers_stage_execution_over_stale_live_state() {
        let mut current = test_current_snapshot();
        current.session.status = "awaiting_command".to_string();
        current.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::AwaitingCommand,
            None,
            StageLifecycleState::Skipped,
        ));
        current.live_state = Some(LiveState {
            status: "paused".to_string(),
            updated_at_unix_ms: 1_700_000_000_000,
            latest_step: StepUpdateView {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step: 0,
                time: 0.0,
                dt: 0.0,
                pseudo_time_s: None,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                max_torque_all_Apm: 0.0,
                frozen_reference_max_drift: 0.0,
                active_dof_count: 0,
                frozen_dof_count: 0,
                free_dof_count: 0,
                wall_time_ns: 0,
                grid: [1, 1, 1],
                fem_mesh_generation_id: None,
                fem_mesh: None,
                magnetization: None,
                per_object_scalars: Default::default(),
                field_materialization_states: Vec::new(),
                preview_field: None,
                finished: false,
            },
        });

        refresh_runtime_status(&mut current);

        assert_eq!(effective_runtime_status_code(&current), "awaiting_command");
        assert_eq!(current.runtime_status.kind, RuntimeStatus::AwaitingCommand);
        assert!(!current.runtime_status.is_busy);
        assert!(current.runtime_status.can_accept_commands);
    }

    #[test]
    fn snapshot_reconciliation_does_not_complete_compute_fields_from_unrelated_preview_cache() {
        let mut current = test_current_snapshot();
        merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field("m")]);

        let mut ledger = VecDeque::from([tracked_command("cmd-fields", "compute_fields")]);

        assert!(!reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        let record = ledger.front().expect("ledger record should remain");
        assert_eq!(record.status, CommandLifecycleState::Dispatched);
        assert_eq!(record.completion_status, None);
        assert_eq!(record.completed_at_unix_ms, None);
    }

    #[test]
    fn snapshot_reconciliation_requires_each_requested_quantity_for_current_generation() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
        add_physical_observation(&mut current, 1, Some(1.0e-12));
        let generation_id = domain_generation_id(&current);
        let mut command = session_command("cmd-fields", "compute_fields");
        command.field_materialization_requirements =
            vec![crate::schemas::runtime::FieldMaterializationRequirement {
                quantity_ids: vec!["H_demag".to_string()],
                scope_kind: "full".to_string(),
                scope_id: None,
                generation_id,
                carrier_fingerprint: None,
            }];
        merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field("m")]);
        current.engine_log.push(command_engine_log(
            "cmd-fields",
            1_700_000_001_000,
            "success",
            "Field snapshots computed for the current magnetization",
        ));
        let mut ledger = VecDeque::from([TrackedCommandRecord {
            command,
            request_id: None,
            status: CommandLifecycleState::Dispatched,
            dispatched_at_unix_ms: Some(1_700_000_000_500),
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        }]);

        assert!(!reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        let mut latest_fields: LatestFields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[1.0, 0.0, 0.0]],
                "source_step": 1,
                "source_time_seconds": 1.0e-12,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("current-generation H_demag field");
        bind_latest_field_observation_frames(&mut current, &mut latest_fields)
            .expect("H_demag should bind to the current physical row");
        current.latest_fields = latest_fields;
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_003_000
        ));
        assert_eq!(
            ledger.front().and_then(|record| record.completion_status),
            Some(CommandCompletionState::Completed)
        );
    }

    #[test]
    fn snapshot_reconciliation_rejects_a_field_from_an_older_generation() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
        current.accepted_terminal_field_generation =
            Some(crate::types::CurrentLiveFieldGeneration {
                run_id: "run-1".to_string(),
                sequence: 2,
            });
        current.latest_fields = serde_json::from_value(json!({
            "m": {
                "field_generation": "run-1:1",
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("stale field fixture should deserialize");

        let mut command = session_command("cmd-fields", "compute_fields");
        command.field_materialization_requirements =
            vec![crate::schemas::runtime::FieldMaterializationRequirement {
                quantity_ids: vec!["m".to_string()],
                scope_kind: "full".to_string(),
                scope_id: None,
                generation_id: domain_generation_id(&current),
                carrier_fingerprint: None,
            }];
        let record = TrackedCommandRecord {
            command,
            request_id: None,
            status: CommandLifecycleState::Dispatched,
            dispatched_at_unix_ms: Some(1_700_000_000_500),
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        };

        assert_eq!(
            command_readiness_matches_requirements(&record, &current),
            Ok(false),
            "a stale field payload must not satisfy a current-generation requirement"
        );
    }

    #[test]
    fn snapshot_reconciliation_does_not_accept_pending_materialization_status() {
        let mut current = test_current_snapshot();
        let generation_id = domain_generation_id(&current);
        let mut command = session_command("cmd-fields", "compute_fields");
        command.field_materialization_requirements =
            vec![crate::schemas::runtime::FieldMaterializationRequirement {
                quantity_ids: vec!["H_demag".to_string()],
                scope_kind: "full".to_string(),
                scope_id: None,
                generation_id,
                carrier_fingerprint: None,
            }];
        merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field("H_demag")]);
        let mut live_state = live_state_with_magnetization(0, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.field_materialization_states =
            vec![fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "H_demag".to_string(),
                source_step: 0,
                request_revision: 1,
                state: fullmag_runner::LiveFieldMaterializationState::Pending,
                error: None,
            }];
        current.live_state = Some(live_state);
        current.engine_log.push(command_engine_log(
            "cmd-fields",
            1_700_000_001_000,
            "success",
            "Field snapshots computed for the current magnetization",
        ));
        let mut ledger = VecDeque::from([TrackedCommandRecord {
            command,
            request_id: None,
            status: CommandLifecycleState::Dispatched,
            dispatched_at_unix_ms: Some(1_700_000_000_500),
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        }]);

        assert!(!reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));
        assert_eq!(
            ledger.front().map(|record| record.status),
            Some(CommandLifecycleState::Dispatched)
        );
    }

    #[test]
    fn snapshot_reconciliation_marks_local_commands_terminal() {
        let mut current = test_current_snapshot();
        current.session.status = "completed".to_string();
        current.solver_profile.revision = 1;
        current.solver_profile.config = crate::schemas::diagnostics::SolverProfileCommandConfig {
            enabled: true,
            sample_every: 2,
            sample_interval_wall_ms: 0,
            max_samples: 7,
            emit_engine_log: true,
            persist_artifact: false,
        };
        current.mesh_workspace = Some(json!({
            "active_build": null,
            "command_outcomes": [{
                "command_id": "cmd-remesh", "build_id": "mesh:cmd-remesh",
                "status": "completed", "state_policy": "reinitialize_from_model",
                "completed_at_unix_ms": 1_700_000_000_700u64,
                "mesh_generation_id": "generation-remeshed"
            }],
            "last_build_summary": {
                "mesh_target": "study_domain",
                "mesh_reason": "user_requested",
                "n_nodes": 16,
                "n_elements": 8
            }
        }).into());
        current.engine_log = vec![
            engine_log(
                1_700_000_000_600,
                "system",
                "Solver profiler enabled (sample_every=2, max_samples=7)",
            ),
            engine_log(
                1_700_000_000_700,
                "success",
                "Remesh complete - 16 nodes, 8 elements",
            ),
            command_engine_log(
                "cmd-load",
                1_700_000_000_800,
                "success",
                "Loaded workspace state from state.h5 (16 vectors)",
            ),
        ];

        let mut profile_command = session_command("cmd-profile", "set_solver_profile");
        profile_command.profile = Some(json!({
            "enabled": true,
            "sample_every": 2,
            "max_samples": 7,
            "emit_engine_log": true,
            "persist_artifact": false
        }));
        let mut ledger = VecDeque::from([
            TrackedCommandRecord {
                command: profile_command,
                request_id: None,
                status: CommandLifecycleState::Dispatched,
                dispatched_at_unix_ms: Some(1_700_000_000_500),
                completed_at_unix_ms: None,
                completion_status: None,
                error: None,
            },
            tracked_command("cmd-remesh", "remesh"),
            tracked_command("cmd-load", "load_state"),
            tracked_command("cmd-close", "close"),
        ]);

        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        for record in ledger {
            assert_eq!(record.status, CommandLifecycleState::Completed);
            assert_eq!(
                record.completion_status,
                Some(CommandCompletionState::Completed)
            );
            assert_eq!(record.completed_at_unix_ms, Some(1_700_000_002_000));
        }
    }

    #[test]
    fn snapshot_reconciliation_marks_local_command_failures_terminal() {
        let mut current = test_current_snapshot();
        current.mesh_workspace = Some(json!({
            "active_build": null,
            "command_outcomes": [{
                "command_id": "cmd-remesh", "build_id": "mesh:cmd-remesh",
                "status": "failed", "state_policy": "reinitialize_from_model",
                "completed_at_unix_ms": 1_700_000_000_700u64,
                "error": "gmsh exited non-zero"
            }],
            "last_build_error": "gmsh exited non-zero"
        }).into());
        current.engine_log = vec![engine_log(
            1_700_000_000_700,
            "error",
            "Remesh failed: gmsh exited non-zero",
        )];

        let mut ledger = VecDeque::from([tracked_command("cmd-remesh", "remesh")]);

        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000
        ));

        let record = ledger.front().expect("ledger record should remain");
        assert_eq!(record.status, CommandLifecycleState::Failed);
        assert_eq!(
            record.completion_status,
            Some(CommandCompletionState::Failed)
        );
        assert_eq!(record.completed_at_unix_ms, Some(1_700_000_002_000));
        assert_eq!(record.error.as_deref(), Some("gmsh exited non-zero"));
    }

    #[test]
    fn snapshot_reconciliation_marks_fdm_grid_refresh_terminal_and_propagates_error() {
        let mut current = test_current_snapshot();
        current.mesh_workspace = Some(json!({
            "command_outcomes": [
                {
                    "command_id": "cmd-fdm-complete",
                    "build_id": "mesh:cmd-fdm-complete",
                    "status": "completed",
                    "state_policy": "reinitialize_from_model",
                    "completed_at_unix_ms": 1_700_000_000_700u64,
                    "mesh_generation_id": "fdm-generation-b"
                },
                {
                    "command_id": "cmd-fdm-failed",
                    "build_id": "mesh:cmd-fdm-failed",
                    "status": "failed",
                    "state_policy": "reinitialize_from_model",
                    "completed_at_unix_ms": 1_700_000_000_800u64,
                    "error": "FDM planner rejected the grid"
                }
            ]
        }).into());
        let mut ledger = VecDeque::from([
            tracked_command("cmd-fdm-complete", "fdm_grid_refresh"),
            tracked_command("cmd-fdm-failed", "fdm_grid_refresh"),
        ]);

        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000,
        ));
        assert_eq!(ledger[0].status, CommandLifecycleState::Completed);
        assert_eq!(
            ledger[0].completion_status,
            Some(CommandCompletionState::Completed)
        );
        assert_eq!(ledger[1].status, CommandLifecycleState::Failed);
        assert_eq!(
            ledger[1].completion_status,
            Some(CommandCompletionState::Failed)
        );
        assert_eq!(
            ledger[1].error.as_deref(),
            Some("FDM planner rejected the grid")
        );
    }

    #[test]
    fn remesh_receipts_isolate_commands_and_ignore_unrelated_terminal_logs() {
        let mut current = test_current_snapshot();
        current.mesh_workspace = Some(json!({
            "command_outcomes": [{
                "command_id": "cmd-a", "build_id": "mesh:cmd-a",
                "status": "completed", "state_policy": "reinitialize_from_model",
                "completed_at_unix_ms": 1_700_000_000_700u64,
                "mesh_generation_id": "generation-a"
            }]
        }).into());
        current.engine_log = vec![engine_log(
            1_700_000_000_800,
            "error",
            "Remesh failed: unrelated operation",
        )];
        let mut ledger = VecDeque::from([
            tracked_command("cmd-a", "remesh"),
            tracked_command("cmd-b", "remesh"),
        ]);
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_002_000,
        ));
        assert_eq!(
            ledger[0].completion_status,
            Some(CommandCompletionState::Completed)
        );
        assert_eq!(ledger[1].completion_status, None);
        current.mesh_workspace.as_mut().unwrap()["command_outcomes"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "command_id": "cmd-b", "build_id": "mesh:cmd-b",
                "status": "rejected", "state_policy": "reinitialize_from_model",
                "completed_at_unix_ms": 1_700_000_000_900u64, "error": "runtime is paused"
            }));
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut ledger,
            &current,
            1_700_000_003_000,
        ));
        assert_eq!(
            ledger[0].completion_status,
            Some(CommandCompletionState::Completed)
        );
        assert_eq!(
            ledger[1].completion_status,
            Some(CommandCompletionState::Rejected)
        );
        assert_eq!(ledger[1].error.as_deref(), Some("runtime is paused"));
    }

    #[test]
    fn snapshot_reconciliation_marks_runtime_control_commands_terminal() {
        let mut paused = test_current_snapshot();
        paused.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::Paused,
            Some(0),
            StageLifecycleState::Paused,
        ));
        let mut pause_ledger = VecDeque::from([tracked_command("cmd-pause", "pause")]);
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut pause_ledger,
            &paused,
            1_700_000_002_000
        ));
        assert_eq!(
            pause_ledger
                .front()
                .and_then(|record| record.completion_status),
            Some(CommandCompletionState::Completed)
        );

        let mut resumed = test_current_snapshot();
        resumed.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::Running,
            Some(0),
            StageLifecycleState::Running,
        ));
        let mut resume_ledger = VecDeque::from([tracked_command("cmd-resume", "resume")]);
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut resume_ledger,
            &resumed,
            1_700_000_003_000
        ));
        assert_eq!(
            resume_ledger
                .front()
                .and_then(|record| record.completion_status),
            Some(CommandCompletionState::Completed)
        );
    }

    #[test]
    fn snapshot_reconciliation_marks_skip_and_stop_terminal() {
        let mut skipped = test_current_snapshot();
        skipped.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::AwaitingCommand,
            None,
            StageLifecycleState::Skipped,
        ));
        let mut skip_ledger = VecDeque::from([tracked_command("cmd-skip", "skip")]);
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut skip_ledger,
            &skipped,
            1_700_000_002_000
        ));
        assert_eq!(
            skip_ledger
                .front()
                .and_then(|record| record.completion_status),
            Some(CommandCompletionState::Completed)
        );

        let mut stopped = test_current_snapshot();
        stopped.stage_execution = Some(test_stage_execution(
            RuntimeLifecycleState::AwaitingCommand,
            None,
            StageLifecycleState::Stopped,
        ));
        let mut stop_ledger = VecDeque::from([tracked_command("cmd-stop", "stop")]);
        assert!(reconcile_dispatched_command_ledger_from_snapshot(
            &mut stop_ledger,
            &stopped,
            1_700_000_003_000
        ));
        assert_eq!(
            stop_ledger
                .front()
                .and_then(|record| record.completion_status),
            Some(CommandCompletionState::Completed)
        );
    }

    #[test]
    fn session_frame_preserves_stage_checkpoint_linkage_for_same_command() {
        let mut current = default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        });
        current.stage_execution = Some(StageExecutionState {
            total_stages: 1,
            completed_stage_indexes: Vec::new(),
            stages: vec![StageExecutionRecord {
                stage_id: None,
                authored_stage_id: None,
                antenna_solve_stage_id: None,
                antenna_progress: None,
                kind: None,
                status: StageLifecycleState::Paused,
                command_id: Some("cmd-stage-0".into()),
                mesh_generation_id: Some("mesh-generation-preserved".into()),
                mesh_topology_fingerprint: Some("sha256:stage-topology-preserved".into()),
                mesh_revision: Some(23),
                started_at_unix_ms: Some(1_700_000_000_000),
                applied_step: None,
                completed_step: None,
                applied_time_seconds: None,
                segment_id: None,
                completed_at_unix_ms: None,
                reason: None,
                converged: false,
                metric: None,
                artifact_refs: vec!["artifacts/stage-000".into(), "cp-common-state".into()],
                checkpoint_ref: Some("cp-000042".into()),
                loaded_state_ref: Some("cp-common-state".into()),
                resume_from_checkpoint_ref: Some("cp-000041".into()),
                state_transition: Some("restored".into()),
                state_transition_kind: Some("load_state".into()),
                state_transition_reason: Some("checkpoint_load".into()),
                state_transfer_operator_kind: Some("checkpoint_load".into()),
                state_transition_ui_presentation: Some("boundary_bar".into()),
                metric_name: None,
                metric_value: None,
                threshold: None,
                progress_percent: None,
                progress_label: None,
                progress_detail: None,
                last_progress_unix_ms: None,
                current_field_m_t: None,
                current_point_index: None,
                current_settle_step_index: None,
                current_settle_step_kind: None,
                current_settle_step_method: None,
                parallel_execution: None,
            }],
            stage_statuses: vec![StageLifecycleState::Paused],
            active_stage_index: Some(0),
            active_stage_kind: Some("relax".into()),
            runtime_state: RuntimeLifecycleState::Paused,
        });

        apply_current_live_session_frame(
            &mut current,
            CurrentLiveSessionFrameRequest {
                session_id: "test-session".to_string(),
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: Some(StageExecutionState {
                    total_stages: 1,
                    completed_stage_indexes: vec![0],
                    stages: vec![StageExecutionRecord {
                        stage_id: None,
                        authored_stage_id: None,
                        antenna_solve_stage_id: None,
                        antenna_progress: None,
                        kind: None,
                        status: StageLifecycleState::Completed,
                        command_id: Some("cmd-stage-0".into()),
                        mesh_generation_id: None,
                        mesh_topology_fingerprint: None,
                        mesh_revision: None,
                        started_at_unix_ms: Some(1_700_000_000_000),
                        applied_step: None,
                        completed_step: None,
                        applied_time_seconds: None,
                        segment_id: None,
                        completed_at_unix_ms: Some(1_700_000_001_000),
                        reason: None,
                        converged: false,
                        metric: None,
                        artifact_refs: vec!["artifacts/stage-000".into()],
                        checkpoint_ref: None,
                        loaded_state_ref: None,
                        resume_from_checkpoint_ref: None,
                        state_transition: None,
                        state_transition_kind: None,
                        state_transition_reason: None,
                        state_transfer_operator_kind: None,
                        state_transition_ui_presentation: None,
                        metric_name: None,
                        metric_value: None,
                        threshold: None,
                        progress_percent: None,
                        progress_label: None,
                        progress_detail: None,
                        last_progress_unix_ms: None,
                        current_field_m_t: None,
                        current_point_index: None,
                        current_settle_step_index: None,
                        current_settle_step_kind: None,
                        current_settle_step_method: None,
                        parallel_execution: None,
                    }],
                    stage_statuses: vec![StageLifecycleState::Completed],
                    active_stage_index: None,
                    active_stage_kind: None,
                    runtime_state: RuntimeLifecycleState::Completed,
                }),
                simulation_preparation: None,
                run: None,
            },
        )
        .expect("session frame should apply");

        let record = current
            .stage_execution
            .as_ref()
            .and_then(|state| state.stages.first())
            .expect("stage execution record should be present");
        assert_eq!(
            record.mesh_generation_id.as_deref(),
            Some("mesh-generation-preserved")
        );
        assert_eq!(
            record.mesh_topology_fingerprint.as_deref(),
            Some("sha256:stage-topology-preserved")
        );
        assert_eq!(record.mesh_revision, Some(23));
        assert_eq!(record.checkpoint_ref.as_deref(), Some("cp-000042"));
        assert_eq!(record.loaded_state_ref.as_deref(), Some("cp-common-state"));
        assert_eq!(
            record.resume_from_checkpoint_ref.as_deref(),
            Some("cp-000041")
        );
        assert_eq!(record.state_transition.as_deref(), Some("restored"));
        assert!(record
            .artifact_refs
            .iter()
            .any(|artifact_ref| artifact_ref == "cp-common-state"));
    }

    fn session_command(command_id: &str, kind: &str) -> SessionCommand {
        SessionCommand {
            seq: 1,
            command_id: command_id.to_string(),
            kind: kind.to_string(),
            created_at_unix_ms: 1_700_000_000_000,
            target: None,
            execution_binding: None,
            reason: None,
            precondition: None,
            client_intent_id: None,
            requested_at_unix_ms: None,
            initial_state: None,
            until_seconds: None,
            max_steps: None,
            torque_tolerance: None,
            energy_tolerance: None,
            integrator: None,
            fixed_timestep: None,
            max_error: None,
            solver_policy: None,
            gpu_override: None,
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
            field_materialization_requirements: Vec::new(),
            allow_canonical_scene_fallback: false,
        }
    }

    fn tracked_command(command_id: &str, kind: &str) -> TrackedCommandRecord {
        TrackedCommandRecord {
            command: session_command(command_id, kind),
            request_id: None,
            status: CommandLifecycleState::Dispatched,
            dispatched_at_unix_ms: Some(1_700_000_000_500),
            completed_at_unix_ms: None,
            completion_status: None,
            error: None,
        }
    }

    fn preview_field(quantity: &str) -> LivePreviewField {
        LivePreviewField {
            active_mask: None,
            applied_layer_stride: 1,
            applied_x_chosen_size: 1,
            applied_y_chosen_size: 1,
            auto_downscale_message: None,
            auto_downscaled: false,
            config_revision: 1,
            source_step: 0,
            source_time_seconds: None,
            source_revision: 1,
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            original_grid: [1, 1, 1],
            preview_grid: [1, 1, 1],
            quantity: quantity.to_string(),
            quantity_domain: "cell".to_string(),
            spatial_kind: "vector".to_string(),
            unit: "A/m".to_string(),
            vector_field_values: vec![1.0, 0.0, 0.0],
            x_chosen_size: 1,
            y_chosen_size: 1,
        }
    }

    #[test]
    fn terminal_preview_json_transport_preserves_f64_bits() {
        let artifact_values = vec![
            5762.548134664166,
            -6246.828452439119,
            5154.102054176682,
            -1718.9201656167345,
            -7885.426098082194,
            1836.8474621392222,
            10338.286900101315,
            15173.812325455918,
            7491.904612481956,
            3390.0267837822926,
            21990.013757105164,
            -17004.747455698853,
            8123.414559350708,
            -3214.715903969464,
            -12671.236050772604,
            12097.26745275608,
            987.6351830018867,
            -1455.731818429477,
            -11407.751914450959,
            6112.129305304056,
            9797.166009175871,
            -20989.00984124621,
            -6803.9894437105695,
            -1176.6040005960192,
            -5120.223204986794,
            -19370.337149302362,
            17141.856040955292,
            -5302.631973672777,
            -11772.335655363348,
            -13193.865270991333,
        ];
        let mut field = preview_field("H_demag");
        field.vector_field_values = artifact_values.clone();

        let json = serde_json::to_vec(&vec![field]).expect("field frame should serialize");
        let decoded: Vec<LivePreviewField> =
            serde_json::from_slice(&json).expect("field frame should deserialize");
        let decoded_values = &decoded[0].vector_field_values;

        assert_eq!(
            decoded_values
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            artifact_values
                .iter()
                .map(|value| value.to_bits())
                .collect::<Vec<_>>(),
            "internal field-frame JSON transport must preserve exact f64 payload bits",
        );
    }

    fn engine_log(timestamp_unix_ms: u128, level: &str, message: &str) -> EngineLogEntry {
        EngineLogEntry {
            timestamp_unix_ms,
            level: level.to_string(),
            message: message.to_string(),
            source: None,
            phase_id: None,
            command_id: None,
        }
    }

    fn command_engine_log(
        command_id: &str,
        timestamp_unix_ms: u128,
        level: &str,
        message: &str,
    ) -> EngineLogEntry {
        EngineLogEntry {
            command_id: Some(command_id.to_string()),
            ..engine_log(timestamp_unix_ms, level, message)
        }
    }

    fn test_current_snapshot() -> SessionStateResponse {
        default_current_live_state(&CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        })
    }

    fn current_with_run(
        run_id: &str,
        status: &str,
        terminal_generation_run_id: Option<&str>,
    ) -> SessionStateResponse {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": { "backend": "fdm", "grid_cells": [1, 1, 1] }
        }).into());
        current.session.run_id = run_id.to_string();
        current.session.status = status.to_string();
        current.run = Some(RunManifest {
            run_id: run_id.to_string(),
            session_id: current.session.session_id.clone(),
            status: status.to_string(),
            total_steps: 1,
            final_time: (status != "running").then_some(1.0e-12),
            final_e_ex: None,
            final_e_demag: None,
            final_e_ext: None,
            final_e_ani: None,
            final_e_dmi: None,
            final_e_rotated_dmi: None,
            final_e_total: None,
            artifact_dir: "unused-test-artifact".to_string(),
        });
        if let Some(generation_run_id) = terminal_generation_run_id {
            current.accepted_terminal_field_generation = Some(CurrentLiveFieldGeneration {
                run_id: generation_run_id.to_string(),
                sequence: 1,
            });
            current
                .terminal_field_generations
                .insert(generation_run_id.to_string(), 1);
        }
        current
    }

    fn authored_initial_state_origin() -> crate::schemas::common::AuthoredInitialStateOrigin {
        crate::schemas::common::AuthoredInitialStateOrigin {
            preparation_id: "prepare-stage-c".to_string(),
            plan_fingerprint: "plan-stage-c".to_string(),
            scene_revision: 7,
            initial_state_revision: 3,
            values_sha256: "stage-c-values".to_string(),
        }
    }

    fn authored_initial_state_fields() -> LatestFields {
        serde_json::from_value(json!({
            "m": {
                "values": [[0.0, 0.0, 1.0]],
                "source_step": 0,
                "source_time_seconds": 0.0,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("prepared stage magnetization")
    }

    fn install_authored_initial_state(current: &mut SessionStateResponse) {
        let publication = crate::live_authored_initial_state::AuthoredInitialStatePublication::new(
            current,
            authored_initial_state_origin(),
            0.0,
        );
        apply_current_live_authored_initial_state(
            current,
            publication,
            authored_initial_state_fields(),
        )
        .expect("stage preparation should publish authored initial magnetization");
    }

    #[test]
    fn live_view_continuity_keeps_the_last_chart_series_during_same_run_preparation() {
        let mut current = current_with_run("run-a", "running", Some("run-a"));
        let identity = crate::types::AcceptedLiveScalarIdentity {
            run_id: "run-a".into(), task_id: "task-a".into(), step_id: "step-a".into(),
            case_id: "default".into(), attempt_id: "attempt-a".into(), ownership_epoch: 1,
        };
        assert!(select_current_accepted_scalar_series(&mut current, "run-a", Some(&identity)));
        apply_current_live_accepted_scalar_row(&mut current, &identity, scalar_row(8, 2.0)).unwrap();
        let source = current.latest_scalar_source.as_mut().unwrap();
        source.accepted_live_identity = Some(identity.clone());
        source.active_live_identity = Some(identity.clone());
        let revision = current.scalar_revision;
        let mut publication = crate::live_authored_initial_state::AuthoredInitialStatePublication::new(
            &current, authored_initial_state_origin(), 0.0,
        );
        publication.retain_accepted_scalar_series = true;

        apply_current_live_authored_initial_state(&mut current, publication, authored_initial_state_fields()).unwrap();

        assert!(current.latest_fields.get("m").is_some());
        assert_eq!(current.scalar_revision, revision);
        assert_eq!(current.scalar_rows[0].step, 8);
        let source = current.latest_scalar_source.as_ref().unwrap();
        assert_eq!(source.series.as_ref().unwrap().identity, identity);
        assert!(source.public_source.is_none());
        assert!(source.accepted_live_identity.is_none());
        assert!(source.active_live_identity.is_none());
    }

    #[test]
    fn active_run_accepts_next_solver_m_after_same_run_stage_preparation() {
        let mut current = current_with_run("run-a", "running", Some("run-a"));
        install_authored_initial_state(&mut current);

        assert!(current.authored_initial_state.is_some());
        assert!(
            !crate::live_authored_initial_state::supersedes_run(&current, "run-a"),
            "a terminal field generation from a still-running study must not retire that run"
        );

        add_physical_observation(&mut current, 1, Some(1.0e-12));
        let accepted_source_frame = accepted_observation_frame_ref(&current, 1, Some(1.0e-12));
        let latest_fields: LatestFields = serde_json::from_value(json!({
            "m": {
                "values": [[0.0, 1.0, 0.0]],
                "source_step": 1,
                "source_time_seconds": 1.0e-12,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("next physical solver magnetization");
        apply_current_live_accepted_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: true,
                field_generation: Some(CurrentLiveFieldGeneration {
                    run_id: "run-a".to_string(),
                    sequence: 2,
                }),
                preview_fields: None,
                clear_preview_cache: true,
            },
            accepted_source_frame,
        )
        .expect("the current run's accepted solver field should replace the prepared stage input");

        assert!(current.authored_initial_state.is_none());
        assert!(current.live_state.is_none());
        assert_eq!(
            current.latest_fields.get("m").expect("accepted solver m")["values"],
            json!([[0.0, 1.0, 0.0]])
        );
        assert_eq!(
            current
                .accepted_terminal_field_generation
                .as_ref()
                .expect("new terminal generation")
                .sequence,
            2
        );
    }

    #[test]
    fn authored_initial_state_retires_finished_run_but_not_another_run() {
        for status in ["completed", "succeeded", "failed", "cancelled", "stopped"] {
            let mut current = current_with_run("run-a", status, Some("run-a"));
            install_authored_initial_state(&mut current);
            assert!(
                crate::live_authored_initial_state::supersedes_run(&current, "run-a"),
                "a prepared state should retire a genuinely {status} run"
            );
        }

        let mut current = current_with_run("run-b", "running", Some("run-a"));
        install_authored_initial_state(&mut current);
        assert!(
            !crate::live_authored_initial_state::supersedes_run(&current, "run-b"),
            "a previous run's terminal field generation must not retire the current run"
        );
        assert!(
            crate::live_authored_initial_state::supersedes_run(&current, "run-a"),
            "the prior terminal generation remains retired under its own run identity"
        );
    }

    #[test]
    fn pending_user_magnetization_apply_still_supersedes_its_run() {
        let mut current = current_with_run("run-a", "running", None);
        let operation_id = "0123456789abcdef0123456789abcdef";
        let apply = crate::live_authored_initial_state::MagnetizationApply::validate_request(
            crate::schemas::authoring::MagnetizationApplyRequest {
                operation_id: operation_id.to_string(),
                scopes: vec![crate::schemas::authoring::MagnetizationApplyScope {
                    object_id: "object-a".to_string(),
                    region_id: None,
                }],
            },
            7,
            &json!({ "scene": "authored" }),
            Some(operation_id),
        )
        .expect("valid pending reset intent");
        let context = CurrentLiveRequestContext {
            session_id: "test-session".to_string(),
            run_id: Some("run-a".to_string()),
            session_epoch: 1,
            request_scope_epoch: "test-session@1".to_string(),
        };
        current.magnetization_applies.record(
            &apply,
            &context,
            crate::schemas::authoring::MagnetizationApplyReceiptResource {
                operation_id: operation_id.to_string(),
                scene_revision: 8,
                scopes: apply.request.scopes.clone(),
                status: crate::schemas::authoring::MagnetizationApplyStatus::InitialStatePending,
                reason: None,
                prepared_initial_state: None,
            },
            "run-a".to_string(),
            "run-a".to_string(),
        );

        assert!(crate::live_authored_initial_state::supersedes_run(
            &current, "run-a"
        ));
    }

    fn current_with_accepted_fem_m_preview() -> (SessionStateResponse, LivePreviewField) {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-1").into());
        let mut preview = preview_field("m");
        preview.source_step = 7;
        preview.source_time_seconds = Some(7.0e-12);
        preview.original_grid = [4, 1, 1];
        preview.preview_grid = [4, 1, 1];
        preview.vector_field_values = vec![0.5; 12];
        preview.x_chosen_size = 4;
        preview.y_chosen_size = 1;
        preview.applied_x_chosen_size = 4;
        preview.applied_y_chosen_size = 1;
        let mut live_state = live_state_with_magnetization(7, vec![0.25; 12]);
        live_state.latest_step.grid = [4, 1, 1];
        live_state.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-1".to_string());
        live_state.latest_step.preview_field = Some(preview.clone());
        let session_id = current.session.session_id.clone();

        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id,
                live_state: Some(live_state),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("initial physical m preview should publish through the runtime path");
        assert!(
            preview_field_source_is_qualified(
                &current,
                current.preview_cache.get("m").expect("accepted m preview")
            )
        );
        (current, preview)
    }

    #[test]
    fn qualified_live_magnetization_rejects_grid_cardinality_overflow() {
        let mut current = test_current_snapshot();
        let mut live_state = live_state_with_magnetization(8, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.grid = [u32::MAX; 3];
        current.live_state = Some(live_state);

        assert!(qualified_live_magnetization(&current).is_none());
        assert!(resolved_current_field_source(&current, "m", 3).is_none());
    }

    #[test]
    fn new_mesh_frame_does_not_inherit_the_previous_fem_generation_hint() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-1").into());
        let mut previous_live_state =
            live_state_with_magnetization(7, vec![0.25; 12]);
        previous_live_state.latest_step.grid = [4, 1, 1];
        previous_live_state.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-1".to_string());
        current.live_state = Some(previous_live_state);

        let mut incoming_live_state =
            live_state_with_magnetization(8, vec![0.5; 12]);
        incoming_live_state.latest_step.grid = [4, 1, 1];
        let incoming_mesh = domain_fem_mesh("mesh-generation-2");
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(incoming_live_state),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: Some(incoming_mesh),
            },
        )
        .expect("new mesh and live frame should apply atomically");

        let selected_live_state = current.live_state.as_ref().expect("live state");
        assert_eq!(
            selected_live_state.latest_step.fem_mesh_generation_id,
            None,
            "a missing producer hint must not be relabeled with the previous generation"
        );
        assert!(matches!(
            resolved_current_field_source(&current, "m", 3),
            Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. })
        ));
    }

    #[test]
    fn completed_remesh_reinitializes_same_topology_fields_only_once() {
        let mesh = domain_fem_mesh("same-mesh");
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(mesh.clone().into());
        let observation = |generation: &str, step: u64, value: f64| {
            let mut live = live_state_with_magnetization(step, [1.0, 0.0, 0.0].repeat(4));
            live.latest_step.grid = [4, 1, 1];
            live.latest_step.fem_mesh_generation_id = Some(generation.to_owned());
            json!({
                "session_id": "test-session",
                "latest_fields": {"H_demag": {
                    "values": vec![[value, 0.0, 0.0]; 4],
                    "source_step": step,
                    "source_time_seconds": live.latest_step.time
                }},
                "live_state": live
            })
        };
        let workspace = json!({
            "mesh_reinitialization_command_id": "build-1",
            "last_build_summary": {"status": "completed", "command_id": "build-1",
                "state_policy": "reinitialize_from_model", "mesh_generation_id": "same-mesh"},
            "command_outcomes": [{"status": "completed", "command_id": "build-1", "build_id":"mesh:build-1",
                "state_policy":"reinitialize_from_model", "mesh_generation_id":"same-mesh",
                "completed_at_unix_ms": 1}]
        });
        let snapshot = json!({"session_id": "test-session", "clear_preview_cache": true,
            "fem_mesh": mesh, "mesh_workspace": workspace});
        let apply = |current: &mut SessionStateResponse, frame: &Value| {
            let request = serde_json::from_value(frame.clone()).unwrap();
            apply_current_live_snapshot_with_options(current, request, false).unwrap()
        };
        assert!(apply(&mut current, &observation("same-mesh", 2, 99.0)));
        assert_eq!(current.latest_fields.get("H_demag").unwrap()["observation_frame"]["source_step"], 2);
        assert!(apply(&mut current, &snapshot));
        assert!(current.latest_fields.get("H_demag").is_none());

        let mut second = snapshot.clone();
        second["fem_mesh"] = json!(domain_fem_mesh("next-mesh"));
        let workspace = &mut second["mesh_workspace"];
        workspace["mesh_reinitialization_command_id"] = json!("build-2");
        workspace["last_build_summary"]["command_id"] = json!("build-2");
        workspace["last_build_summary"]["mesh_generation_id"] = json!("next-mesh");
        workspace["command_outcomes"][0]["command_id"] = json!("build-2");
        workspace["command_outcomes"][0]["build_id"] = json!("mesh:build-2");
        workspace["command_outcomes"][0]["mesh_generation_id"] = json!("next-mesh");
        assert!(apply(&mut current, &second));

        let mut ordinary = observation("next-mesh", 4, 0.25);
        ordinary["mesh_workspace"] = second["mesh_workspace"].clone();
        ordinary["mesh_workspace"].as_object_mut().unwrap().remove("mesh_reinitialization_command_id");
        ordinary["clear_preview_cache"] = json!(true);
        assert!(apply(&mut current, &ordinary));
        assert!(!apply(&mut current, &snapshot));
        assert_eq!(current.fem_mesh.as_ref().unwrap().generation_id.as_deref(), Some("next-mesh"));
        let field = current.latest_fields.get("H_demag").unwrap();
        assert_eq!(field["values"], json!(vec![[0.25, 0.0, 0.0]; 4]));
        assert_eq!(field["observation_frame"]["source_step"], 4);
        assert_eq!(current.mesh_workspace.as_ref().unwrap()["last_build_summary"]["command_id"], "build-2");
        assert!(current.accepted_terminal_field_generation.is_none());
    }

    #[test]
    fn runtime_mesh_change_does_not_carry_an_accepted_m_preview() {
        let (mut current, old_preview) = current_with_accepted_fem_m_preview();
        let mut incoming = live_state_with_magnetization(7, vec![0.75; 12]);
        incoming.latest_step.grid = [4, 1, 1];
        incoming.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-2".to_string());
        incoming.latest_step.fem_mesh = Some(domain_fem_mesh("mesh-generation-2"));

        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(incoming),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("same-cardinality mesh generation should apply");

        assert!(current
            .live_state
            .as_ref()
            .expect("live state")
            .latest_step
            .preview_field
            .is_none());
        assert!(current.preview_cache.get("m").is_none());
        let retired_source = current
            .preview_cache
            .accepted_source_frame(&old_preview)
            .expect("old domain provenance is retained without the payload");
        assert!(!accepted_m_frame_matches_current_domain(&current, retired_source));
        assert!(!preview_field_source_is_qualified(&current, &old_preview));
    }

    #[test]
    fn runtime_mesh_change_rejects_replayed_m_preview_binding() {
        let (mut current, old_preview) = current_with_accepted_fem_m_preview();
        let mut incoming = live_state_with_magnetization(7, vec![0.75; 12]);
        incoming.latest_step.grid = [4, 1, 1];
        incoming.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-2".to_string());
        incoming.latest_step.fem_mesh = Some(domain_fem_mesh("mesh-generation-2"));
        incoming.latest_step.preview_field = Some(old_preview.clone());

        let result = apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(incoming.clone()),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        );

        assert!(result.is_err(), "old-domain preview cannot be rebound");
        assert_eq!(
            current.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.as_deref()),
            Some("mesh-generation-1")
        );
        assert!(
            preview_field_source_is_qualified(
                &current,
                current.preview_cache.get("m").expect("original accepted preview")
            )
        );

        let mut fresh_preview = old_preview;
        fresh_preview.source_revision += 1;
        incoming.latest_step.preview_field = Some(fresh_preview);
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(incoming),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("the new domain can publish a fresh preview");
        assert_eq!(
            current.fem_mesh.as_ref().and_then(|mesh| mesh.generation_id.as_deref()),
            Some("mesh-generation-2")
        );
        assert!(
            preview_field_source_is_qualified(
                &current,
                current.preview_cache.get("m").expect("fresh accepted preview")
            )
        );
    }

    #[test]
    fn explicit_stale_fem_generation_does_not_qualify_live_m() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-current").into());
        let mut live_state = live_state_with_magnetization(
            8,
            vec![
                1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, -1.0, 0.0, 0.0,
            ],
        );
        live_state.latest_step.grid = [4, 1, 1];
        current.live_state = Some(live_state.clone());

        assert!(
            qualified_live_magnetization(&current).is_some(),
            "legacy frames without a generation hint remain compatible"
        );

        live_state.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-old".to_string());
        current.live_state = Some(live_state);
        assert!(qualified_live_magnetization(&current).is_none());
        assert!(resolved_current_field_source(&current, "m", 3).is_none());
    }

    #[test]
    fn older_m_materialization_status_does_not_hide_other_quantities() {
        let mut current = test_current_snapshot();
        let mut live_state = live_state_with_magnetization(8, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.grid = [1, 1, 1];
        live_state.latest_step.field_materialization_states =
            vec![fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "H_eff".to_string(),
                source_step: 7,
                request_revision: 1,
                state: fullmag_runner::LiveFieldMaterializationState::Error,
                error: Some("step 7 field failed".to_string()),
            }];
        current.live_state = Some(live_state);

        assert!(matches!(
            resolved_current_field_source(&current, "m", 3),
            Some(ResolvedCurrentFieldSource::LegacyLiveMagnetization { .. })
        ));
        let status = relevant_field_materialization_status(&current, "H_eff")
            .expect("older H_eff status remains relevant to H_eff");
        assert_eq!(status.source_step, 7);
        assert_eq!(
            status.state,
            fullmag_runner::LiveFieldMaterializationState::Error
        );
    }

    #[test]
    fn older_m_status_is_ignored_for_selected_cached_source_but_same_and_newer_block() {
        let mut current = test_current_snapshot();
        let mut live_state = live_state_with_magnetization(8, vec![1.0, 0.0, 0.0]);
        live_state.latest_step.grid = [1, 1, 1];
        current.live_state = Some(live_state);
        assert!(preserve_selected_live_magnetization_before_runtime_update(&mut current)
            .expect("the accepted Live m source should be preserved"));
        assert!(matches!(
            resolved_current_field_source(&current, "m", 3),
            Some(ResolvedCurrentFieldSource::Latest(_))
        ));

        current
            .live_state
            .as_mut()
            .expect("live state")
            .latest_step
            .field_materialization_states = vec![
            fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "m".to_string(),
                source_step: 7,
                request_revision: 1,
                state: fullmag_runner::LiveFieldMaterializationState::Error,
                error: Some("older step 7 field failed".to_string()),
            },
        ];
        assert!(
            relevant_field_materialization_status(&current, "m").is_none(),
            "older status must not degrade the preserved step 8 source"
        );

        current
            .live_state
            .as_mut()
            .expect("live state")
            .latest_step
            .field_materialization_states = vec![
            fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "m".to_string(),
                source_step: 8,
                request_revision: 2,
                state: fullmag_runner::LiveFieldMaterializationState::Pending,
                error: None,
            },
        ];
        let same_step = relevant_field_materialization_status(&current, "m")
            .expect("same-step pending status remains relevant");
        assert_eq!(same_step.source_step, 8);
        assert_eq!(
            same_step.state,
            fullmag_runner::LiveFieldMaterializationState::Pending
        );

        current
            .live_state
            .as_mut()
            .expect("live state")
            .latest_step
            .field_materialization_states = vec![
            fullmag_runner::LiveFieldMaterializationStatus {
                quantity: "m".to_string(),
                source_step: 9,
                request_revision: 3,
                state: fullmag_runner::LiveFieldMaterializationState::Error,
                error: Some("newer step 9 field failed".to_string()),
            },
        ];
        let newer_step = relevant_field_materialization_status(&current, "m")
            .expect("newer error status remains relevant");
        assert_eq!(newer_step.source_step, 9);
        assert_eq!(
            newer_step.state,
            fullmag_runner::LiveFieldMaterializationState::Error
        );
    }

    fn publish_texture_terminal(current: &mut SessionStateResponse, field: Value) {
        let frame = accepted_observation_frame_ref(current, 1, Some(1.0e-12));
        let generation = CurrentLiveFieldGeneration {
            run_id: current.session.run_id.clone(),
            sequence: 1,
        };
        let request = CurrentLiveFieldFrameRequest {
            session_id: current.session.session_id.clone(),
            latest_fields: Some(serde_json::from_value(json!({"m": field})).unwrap()),
            replace_latest_fields: true,
            field_generation: Some(generation),
            preview_fields: None,
            clear_preview_cache: true,
        };
        apply_current_live_accepted_field_frame(current, request, frame).unwrap();
        assert!(!current.runtime_status.is_busy);
        assert!(current.live_state.is_none());
        assert!(matches!(resolved_current_field_source(current, "m", 3),
            Some(ResolvedCurrentFieldSource::Latest(_))));
    }

    #[test]
    fn texture_active_session_preserves_the_certified_terminal_field_without_live_state() {
        let mut current = current_with_run("terminal-texture", "completed", None);
        current.session.status = "awaiting_command".into();
        let certificate = fullmag_ir::FdmGridCertificateIR::new_with_masks(
            [0.0; 3], [1; 3], [2e-9; 3], 1, 128, None, &[0],
        )
        .unwrap()
        .with_object_ids(vec!["film".to_string()])
        .with_magnetic_object_id("film".to_string());
        current.metadata = Some(json!({
            "artifact_layout": {"backend": "fdm", "grid_cells": [1, 1, 1]},
            "execution_plan": {"backend_plan": {
                "kind": "fdm", "grid_certificate": certificate, "region_mask": [0]
            }}
        }).into());
        publish_texture_terminal(&mut current, json!({
            "source_step": 1, "source_time_seconds": 1.0e-12,
            "source_revision": 5, "values": [[0.0, 0.0, -1.0]],
            "accepted_state_ref": {"id": {"run_id": "terminal-texture", "accepted_step": 1}},
            "layout": {"grid_cells": [1, 1, 1]}
        }));
        let resolve = |snapshot: &SessionStateResponse| {
            crate::analysis::live_texture_input::resolve_live_texture_input(
                snapshot, "film", &Default::default(),
            )
        };
        let input = resolve(&current).expect("completed solver publishes its final field separately");
        assert_eq!(input["latest_magnetization"], json!([0.0, 0.0, -1.0]));
        assert_eq!(input["step"], 1);
        assert_eq!(input["time_s"], 1e-12);
        assert!(crate::analysis::live_texture_input::resolve_live_texture_metadata(
            &current, "film", &Default::default(),
        ).is_err(), "a terminal field cannot masquerade as an incoming live sample");
        let mut stale = current.clone();
        stale.run.as_mut().unwrap().final_time = Some(2.0e-12);
        assert!(resolve(&stale).is_err());
        let mut stale = current.clone();
        stale.accepted_terminal_field_generation.as_mut().unwrap().run_id = "previous".into();
        assert!(resolve(&stale).is_err());
        let mut stale = current.clone();
        stale.session.started_at_unix_ms += 1;
        assert!(resolve(&stale).is_err());
        let mut stale = current.clone();
        stale.mesh_revision += 1;
        assert!(resolve(&stale).is_err());
        let mut retained = current.clone();
        let mut older = live_state_with_magnetization(0, vec![1.0, 0.0, 0.0]);
        older.latest_step.grid = [1, 1, 1];
        retained.live_state = Some(older);
        // A newly subscribed worker replays earlier accepted samples from the
        // run journal while a batch request still targets the final field.
        let sample = crate::analysis::live_texture_input::resolve_live_texture_metadata(
            &retained, "film", &Default::default(),
        ).unwrap();
        assert_eq!(sample["step"], 0);
        assert_eq!(sample["time_s"], 0.0);
        assert!(sample.get("latest_magnetization").is_none());
        let resolved = resolve(&retained).unwrap();
        assert_eq!(resolved["step"], 1);
        assert_eq!(resolved["latest_magnetization"], input["latest_magnetization"]);
        for id in [
            json!({"run_id": "other", "accepted_step": 1}),
            json!({"run_id": "terminal-texture", "accepted_step": 0}),
            Value::Null,
        ] {
            let mut field = current.latest_fields.get("m").unwrap().clone();
            field["accepted_state_ref"]["id"] = id;
            retained.latest_fields.insert("m".into(), field);
            assert!(resolve(&retained).is_err());
        }
        current.latest_fields = Default::default();
        assert!(resolve(&current).is_err());
    }

    #[test]
    fn texture_active_session_accepts_terminal_tet4_p1_but_not_a_p2_display_trace() {
        let mut current = current_with_run("terminal-fem", "completed", None);
        current.session.status = "awaiting_command".into();
        current.metadata = Some(json!({"artifact_layout": {"backend": "fem"}}).into());
        let mut mesh = domain_fem_mesh("texture-mesh");
        mesh.object_segments.push(fullmag_runner::FemMeshObjectSegment {
            object_id: "film".into(), geometry_id: None, node_start: 0, node_count: 4,
            element_start: 0, element_count: 1, boundary_face_start: 0, boundary_face_count: 1,
        });
        current.fem_mesh = Some(mesh.into());
        let values = vec![[0.0, 0.0, 1.0]; 4];
        publish_texture_terminal(&mut current, json!({
            "source_step": 1, "source_time_seconds": 1.0e-12,
            "source_revision": 5, "values": values,
            "accepted_state_ref": {"id": {"run_id": "terminal-fem", "accepted_step": 1}},
            "layout": {"backend": "fem", "n_nodes": 4, "fe_order": 1}
        }));
        let resolve = |snapshot: &SessionStateResponse| {
            crate::analysis::live_texture_input::resolve_live_texture_input(
                snapshot, "film", &Default::default(),
            )
        };
        let input = resolve(&current).unwrap();
        assert_eq!(input["kind"], "active_fem_snapshot");
        assert_eq!(input["magnetization"], json!(values));
        let mut trace = current.latest_fields.get("m").unwrap().clone();
        trace["layout"] = json!({
            "backend": "fem", "n_nodes": 4, "source_fe_order": 2, "sampling": "tet4_vertex_trace"
        });
        current.latest_fields.insert("m".into(), trace);
        assert!(resolve(&current).is_err());
    }

    #[test]
    fn registered_latest_m_frame_cannot_be_rederived_after_topology_change() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(
            7,
            vec![1.0, 0.0, 0.0],
        ));
        current
            .live_state
            .as_mut()
            .expect("physical live state")
            .latest_step
            .grid = [1, 1, 1];
        let latest_fields = serde_json::from_value(json!({
            "m": {
                "source_step": 7,
                "source_time_seconds": 7.0e-12,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_107_u64,
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest magnetization fixture should deserialize");
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("step 7 field should bind to its accepted physical frame");

        let mut replay = current
            .latest_fields
            .get("m")
            .expect("accepted latest m")
            .clone();
        replay
            .as_object_mut()
            .expect("latest m is an object")
            .remove("observation_frame");
        current.mesh_revision = current.mesh_revision.saturating_add(1);

        assert!(
            !latest_field_source_is_qualified(&current, "m", &replay),
            "an exact replay must retain its old accepted topology frame"
        );
    }

    #[test]
    fn latest_m_writer_rejects_registered_replay_after_topology_change() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-1").into());
        let mut live_state = live_state_with_magnetization(7, vec![0.25; 12]);
        live_state.latest_step.grid = [4, 1, 1];
        live_state.latest_step.fem_mesh_generation_id =
            Some("mesh-generation-1".to_string());
        current.live_state = Some(live_state);

        let latest_fields = serde_json::from_value(json!({
            "m": {
                "source_step": 7,
                "source_time_seconds": 7.0e-12,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_107_u64,
                "values": [[0.25, 0.0, 0.0], [0.25, 0.0, 0.0],
                           [0.25, 0.0, 0.0], [0.25, 0.0, 0.0]],
                "layout": { "grid_cells": [4, 1, 1] }
            }
        }))
        .expect("accepted Latest m fixture should deserialize");
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("initial Latest m should bind to generation 1");

        let stored = current.latest_fields.get("m").expect("stored Latest m");
        let stored_frame = stored.get("observation_frame").cloned().expect("accepted frame");
        let mut replay = stored.clone();
        replay
            .as_object_mut()
            .expect("Latest m is an object")
            .remove("observation_frame");
        current.fem_mesh = Some(domain_fem_mesh("mesh-generation-2").into());
        let replay_fields = serde_json::from_value(json!({ "m": replay }))
            .expect("exact Latest m replay should deserialize");

        let result = apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(replay_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        );

        assert!(result.is_err(), "old frame must not be rebound to generation 2");
        assert_eq!(
            current.latest_fields.get("m").unwrap()["observation_frame"],
            stored_frame
        );
    }

    #[test]
    fn registered_latest_m_frame_cannot_be_rebound_across_session_epoch() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(
            7,
            vec![1.0, 0.0, 0.0],
        ));
        current
            .live_state
            .as_mut()
            .expect("physical live state")
            .latest_step
            .grid = [1, 1, 1];
        let latest_fields = serde_json::from_value(json!({
            "m": {
                "source_step": 7,
                "source_time_seconds": 7.0e-12,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_107_u64,
                "values": [[1.0, 0.0, 0.0]],
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest magnetization fixture should deserialize");
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(latest_fields),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("step 7 field should bind to its accepted physical frame");

        let mut replay = current
            .latest_fields
            .get("m")
            .expect("accepted latest m")
            .clone();
        replay
            .as_object_mut()
            .expect("latest m is an object")
            .remove("observation_frame");
        current.session.session_id = "next-session".to_string();

        assert!(
            !latest_field_source_is_qualified(&current, "m", &replay),
            "an exact replay must not cross its accepted session epoch"
        );
    }

    #[test]
    fn registered_preview_m_frame_cannot_be_rederived_after_topology_change() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(
            7,
            vec![1.0, 0.0, 0.0],
        ));
        current
            .live_state
            .as_mut()
            .expect("physical live state")
            .latest_step
            .grid = [1, 1, 1];
        let mut preview = preview_field("m");
        preview.source_step = 7;
        preview.source_time_seconds = Some(7.0e-12);
        let accepted_frame = accepted_observation_frame_ref(&current, 7, Some(7.0e-12));
        current
            .preview_cache
            .remember_accepted_source(&preview, accepted_frame);
        current.preview_cache.insert(preview.clone());
        current.mesh_revision = current.mesh_revision.saturating_add(1);

        assert!(
            !preview_field_source_is_qualified(&current, &preview),
            "a cached m preview must retain its accepted topology frame"
        );
    }

    #[test]
    fn mesh_only_change_invalidates_live_m_when_either_identity_changes() {
        for change_generation_id in [false, true] {
            let mut current = test_current_snapshot();
            let original_mesh = domain_fem_mesh("mesh-generation-1");
            current.fem_mesh = Some(original_mesh.clone().into());
            current.live_state = Some(live_state_with_magnetization(
                7,
                vec![
                    1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, -1.0, 0.0, 0.0,
                ],
            ));
            current
                .live_state
                .as_mut()
                .expect("physical live state")
                .latest_step
                .grid = [4, 1, 1];

            assert!(
                qualified_live_magnetization(&current).is_some(),
                "fixture must start with a qualified live m"
            );
            let previous_generation_id = domain_generation_id(&current);
            let previous_mesh_revision = current.mesh_revision;
            let mut replacement_mesh = original_mesh;
            if change_generation_id {
                replacement_mesh.generation_id = Some("mesh-generation-2".to_string());
            } else {
                replacement_mesh.cells.nodes = vec![1, 2, 0, 3];
            }

            apply_current_live_runtime_frame(
                &mut current,
                CurrentLiveRuntimeFrameRequest {
                    session_id: "test-session".to_string(),
                    live_state: None,
                    frozen_spins_runtime_status: None,
                    engine_log: None,
                    solver_profile: None,
                    fem_mesh: Some(replacement_mesh),
                },
            )
            .expect("mesh-only runtime frame should apply");

            if change_generation_id {
                assert_ne!(domain_generation_id(&current), previous_generation_id);
                assert_eq!(current.mesh_revision, previous_mesh_revision);
            } else {
                assert_eq!(domain_generation_id(&current), previous_generation_id);
                assert_ne!(current.mesh_revision, previous_mesh_revision);
            }
            assert!(
                current
                    .live_state
                    .as_ref()
                    .and_then(|state| state.latest_step.magnetization.as_ref())
                    .is_none(),
                "a mesh-only identity change must invalidate bare live m"
            );
        }
    }

    #[test]
    fn field_only_snapshot_retains_source_mesh_and_rejects_stale_magnetic_carriers() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("inspection-source").into());
        current.latest_fields = serde_json::from_value(json!({
            "m": {"values": [[1.0, 0.0, 0.0]]},
            "mat_ms": {"values": [800_000.0]},
            "mat_aex": {"values": [1e-11]},
            "V_electric": {"values": [1.0]},
            "J_charge": {"values": [[2.0, 0.0, 0.0]]},
            "H_oe": {"values": [[0.0, 3.0, 0.0]]},
        })).unwrap();
        let frame = accepted_observation_frame_ref(&current, 0, Some(0.0));
        for quantity in ["V_electric", "J_charge", "H_oe"] {
            let mut value = current.latest_fields.get(quantity).unwrap().clone();
            value.as_object_mut().unwrap().insert(
                "observation_frame".into(), serde_json::to_value(&frame).unwrap(),
            );
            current.latest_fields.insert(quantity.into(), value);
            current.preview_cache.remember_accepted_latest_source(quantity, frame.clone());
        }
        current.latest_fields.insert("H_eff".into(), json!({"values": [[9.0, 0.0, 0.0]]}));
        current.preview_cache.insert(preview_field("m"));
        current.live_state = Some(live_state_with_magnetization(4, vec![1.0, 0.0, 0.0]));
        current.terminal_field_generations.insert("previous-run".into(), 4);
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "test-session",
            "metadata": {"execution_plan": {"backend_plan": {"kind": "antenna_field_only"}}},
        })).unwrap();
        apply_current_live_snapshot(&mut current, request).unwrap();
        assert_eq!(current.fem_mesh.as_ref().unwrap().generation_id.as_deref(), Some("inspection-source"));
        assert!(current.live_state.is_none());
        assert!(current.latest_fields.get("H_eff").is_none(), "unqualified FullDomain legacy data must be removed");
        assert_eq!(current.latest_fields.len(), 3);
        assert_eq!(current.latest_fields.get("V_electric").unwrap()["values"], json!([1.0]));
        assert_eq!(current.latest_fields.get("J_charge").unwrap()["values"], json!([[2.0, 0.0, 0.0]]));
        assert_eq!(current.latest_fields.get("H_oe").unwrap()["values"], json!([[0.0, 3.0, 0.0]]));
        assert!(current.preview_cache.is_empty());
        assert!(current.field_publication_bundles.is_empty());
        assert!(current.quantities.is_empty());
        assert_eq!(current.terminal_field_generations["previous-run"], 4);
        let revisions = (current.mesh_revision, current.field_catalog_revision, current.field_samples_revision);
        finalize_current_live_apply(&mut current, CurrentLiveApplyFlags::default()).unwrap();
        assert_eq!(revisions, (current.mesh_revision, current.field_catalog_revision, current.field_samples_revision));
    }

    #[test]
    fn retained_current_snapshot_keeps_sampling_mesh_and_clears_magnetic_state() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("h-only-target").into());
        current.latest_fields = serde_json::from_value(json!({
            "m":{"values":[[1.0,0.0,0.0]]},
            "frozen_spins":{"values":[1.0]},
            "mat_ms":{"values":[800_000.0]},
            "H_eff":{"values":[[0.0,1.0,0.0]]},
        })).unwrap();
        current.preview_cache.insert(preview_field("m"));
        current.live_state = Some(live_state_with_magnetization(4, vec![1.0,0.0,0.0]));
        let profile = serde_json::to_value(&current.solver_profile).unwrap();
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id":"test-session", "metadata":{"execution_plan":{"backend_plan":{
                "kind":"antenna_retained_current_field_inspection"}}},
        })).unwrap();
        apply_current_live_snapshot(&mut current, request).unwrap();
        assert_eq!(current.fem_mesh.as_ref().unwrap().generation_id.as_deref(), Some("h-only-target"));
        assert!(current.live_state.is_none());
        assert_eq!(current.latest_fields.len(), 0);
        assert!(current.preview_cache.is_empty());
        assert!(current.quantities.is_empty());
        assert_eq!(serde_json::to_value(&current.solver_profile).unwrap(), profile);
    }

    #[test]
    fn field_only_preparation_rejects_foreign_full_domain_carrier_without_touching_solver_profile() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("inspection-source").into());
        let mut foreign = accepted_observation_frame_ref(&current, 0, Some(0.0));
        foreign.session_epoch = "foreign-session@1".into();
        current.latest_fields = serde_json::from_value(json!({
            "V_electric": {
                "values": [1.0],
                "observation_frame": foreign,
            },
        })).unwrap();
        current.preview_cache.remember_accepted_latest_source("V_electric", foreign);
        let solver_profile = serde_json::to_value(&current.solver_profile).unwrap();
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "test-session",
            "metadata": {"execution_plan": {"backend_plan": {"kind": "antenna_field_only"}}},
        })).unwrap();
        apply_current_live_snapshot(&mut current, request).unwrap();
        assert!(current.latest_fields.get("V_electric").is_none());
        assert_eq!(serde_json::to_value(&current.solver_profile).unwrap(), solver_profile);
        assert!(current.fem_mesh.is_some());
    }

    #[test]
    fn standalone_snapshot_clears_magnetic_carriers_without_clearing_terminal_fence() {
        let mut current = test_current_snapshot();
        current.fem_mesh = Some(domain_fem_mesh("old-magnetic-mesh").into());
        current.latest_fields = serde_json::from_value(json!({
            "m": { "values": [[1.0, 0.0, 0.0]] },
            "mat_ms": { "values": [800_000.0] }
        }))
        .expect("stale magnetic fields");
        current.preview_cache.insert(preview_field("H_eff"));
        current.live_state = Some(live_state_with_magnetization(4, vec![1.0, 0.0, 0.0]));
        current.accepted_terminal_field_generation = Some(CurrentLiveFieldGeneration {
            run_id: "run-before-inspection".into(),
            sequence: 4,
        });
        current
            .terminal_field_generations
            .insert("run-before-inspection".into(), 4);
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "test-session",
            "metadata": {
                "execution_plan": { "backend_plan": { "kind": "antenna_external_lead_inspection" } }
            }
        }))
        .expect("thin inspection snapshot");
        apply_current_live_snapshot(&mut current, request)
            .expect("inspection snapshot should apply");
        assert!(current.fem_mesh.is_none());
        assert!(current.live_state.is_none());
        assert_eq!(current.latest_fields.len(), 0);
        assert!(current.preview_cache.is_empty());
        assert!(current.preview.is_none());
        assert!(current.quantities.is_empty());
        assert!(current.field_publication_bundles.is_empty());
        assert!(current.mesh_revision > 0);
        assert!(current.field_catalog_revision > 0);
        assert!(current.field_quantity_revisions["m"] > 0);
        assert_eq!(
            current.terminal_field_generations["run-before-inspection"],
            4
        );
        assert_eq!(
            current
                .accepted_terminal_field_generation
                .as_ref()
                .unwrap()
                .sequence,
            4
        );

        let revisions = (
            current.mesh_revision,
            current.field_catalog_revision,
            current.field_samples_revision,
        );
        finalize_current_live_apply(&mut current, CurrentLiveApplyFlags::default())
            .expect("unchanged inspection should remain stable");
        assert_eq!(
            revisions,
            (
                current.mesh_revision,
                current.field_catalog_revision,
                current.field_samples_revision
            )
        );

        let stale: CurrentLiveFieldFrameRequest = serde_json::from_value(json!({
            "session_id": "test-session", "replace_latest_fields": true,
            "clear_preview_cache": true,
            "field_generation": { "run_id": "run-before-inspection", "sequence": 3 },
            "latest_fields": {}
        }))
        .expect("stale terminal frame");
        let error = apply_current_live_field_frame(&mut current, stale)
            .expect_err("inspection transition must not reopen old terminal generations");
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
    }

    #[test]
    fn standalone_read_model_does_not_retain_late_magnetic_runtime_frame() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "execution_plan": { "backend_plan": { "kind": "antenna_external_lead_inspection" } }
        }).into());
        let mut late = live_state_with_magnetization(5, vec![1.0, 0.0, 0.0]);
        late.latest_step.preview_field = Some(preview_field("H_eff"));
        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".into(),
                live_state: Some(late),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: Some(domain_fem_mesh("late-magnetic-mesh")),
            },
        )
        .expect("runtime frame should leave a nonmagnetic inspection read model");
        assert!(current.fem_mesh.is_none());
        assert!(current.live_state.is_none());
        assert_eq!(current.latest_fields.len(), 0);
        assert!(current.preview_cache.is_empty());
        assert!(current.quantities.is_empty());
    }

    #[test]
    fn publishing_fdm_membership_artifact_bumps_membership_revision_once() {
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-membership-publication-{}-{}",
            std::process::id(),
            unix_time_millis_now(),
        ));
        std::fs::create_dir_all(&artifact_dir).expect("artifact fixture directory should exist");
        std::fs::write(artifact_dir.join("run.json"), b"{}")
            .expect("pre-membership artifact should be written");

        let mut current = test_current_snapshot();
        current.session.artifact_dir = artifact_dir.display().to_string();
        finalize_current_live_apply(
            &mut current,
            CurrentLiveApplyFlags {
                has_run: true,
                ..CurrentLiveApplyFlags::default()
            },
        )
        .expect("initial artifact catalog should load");
        let initial_revision = current.region_realization_revisions.membership;

        let mesh_dir = artifact_dir.join("mesh");
        std::fs::create_dir_all(&mesh_dir).expect("mesh artifact directory should exist");
        std::fs::write(mesh_dir.join("fdm_region_membership.v2.json"), b"{}")
            .expect("FMRM descriptor should be published");
        std::fs::write(mesh_dir.join("fdm_region_membership.v2.bin"), b"FMRM")
            .expect("FMRM binary should be published");

        finalize_current_live_apply(&mut current, CurrentLiveApplyFlags::default())
            .expect("new FMRM artifact should refresh the catalog");
        assert_eq!(
            current.region_realization_revisions.membership,
            initial_revision + 1
        );
        assert!(current
            .artifacts
            .iter()
            .any(|artifact| artifact.path == "mesh/fdm_region_membership.v2.json"));

        finalize_current_live_apply(&mut current, CurrentLiveApplyFlags::default())
            .expect("unchanged FMRM artifact should remain stable");
        assert_eq!(
            current.region_realization_revisions.membership,
            initial_revision + 1
        );

        std::fs::remove_dir_all(&artifact_dir).expect("artifact fixture should be removed");
    }

    #[test]
    fn live_metadata_publishes_fail_closed_timestep_qualification() {
        let mut current = test_current_snapshot();
        apply_current_live_metadata(
            &mut current,
            json!({
                "timestep_qualification": {
                    "capability_id": "llg_td_policy_v1",
                    "qualification_id": "explicit_adaptive_fem_gpu_double",
                    "backend": "fem",
                    "device": "gpu",
                    "precision": "double",
                    "integrator": "rk45",
                    "timestep_policy": "adaptive",
                    "validation_state": "unvalidated",
                    "qualification_registry_version": "fullmag.llg_timestep_qualification_registry.v1"
                }
            }),
        );

        let qualification = current
            .solver_profile
            .timestep_qualification
            .expect("metadata should populate timestep qualification diagnostics");
        assert_eq!(qualification.validation_state.as_str(), "unvalidated");
        assert_eq!(qualification.integrator, "rk45");
        assert_eq!(qualification.timestep_policy, "adaptive");
        assert_eq!(
            qualification.qualification_registry_version,
            "fullmag.llg_timestep_qualification_registry.v1"
        );
        assert!(qualification.qualification_artifact_sha256.is_none());
        assert!(qualification.validated_scope.is_none());
    }

    fn region_owned_scene_document(revision: u64) -> fullmag_authoring::SceneDocument {
        let mut scene: fullmag_authoring::SceneDocument = serde_json::from_value(json!({
            "version": "1",
            "revision": revision,
            "scene": {
                "id": "scene-region-owned",
                "name": "Region-owned artifact test"
            },
            "objects": [{
                "id": "body",
                "name": "Body",
                "geometry": {
                    "geometry_kind": "box",
                    "geometry_params": { "size": [1.0e-7, 1.0e-7, 1.0e-8] }
                },
                "material_ref": "mat:body",
                "magnetization_ref": "mag:body",
                "transform": {
                    "translation": [0.0, 0.0, 0.0],
                    "rotation_quat": [0.0, 0.0, 0.0, 1.0],
                    "scale": [1.0, 1.0, 1.0]
                },
                "tags": []
            }],
            "materials": [],
            "magnetization_assets": [],
            "couplings": [],
            "current_modules": {},
            "study": {},
            "outputs": {},
            "editor": {}
        }))
        .expect("region-owned scene should deserialize");
        let region: fullmag_authoring::SceneObjectRegion = serde_json::from_value(json!({
            "region_id": "body:core",
            "owner_object": "body",
            "name": "Core",
            "enabled": true,
            "shape": {
                "kind": "box",
                "size": [5.0e-8, 5.0e-8, 1.0e-8],
                "center": [0.0, 0.0, 0.0]
            },
            "frame": "object",
            "priority": 4,
            "mesh_policy": null,
            "material_overrides": [],
            "texture_override": null,
            "realization_policy": "inherit"
        }))
        .expect("region should deserialize");
        scene.objects[0].regions.push(region);
        scene
    }

    #[test]
    fn disk_reloaded_finished_artifacts_keep_region_owned_provenance() {
        let artifact_dir = std::env::temp_dir().join(format!(
            "fullmag-region-owned-artifacts-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&artifact_dir);
        std::fs::create_dir_all(artifact_dir.join("results"))
            .expect("artifact result directory should be created");
        std::fs::write(artifact_dir.join("results/final.json"), "{}")
            .expect("artifact file should be written");

        let mut current = test_current_snapshot();
        current.scene_document = Some(region_owned_scene_document(57));

        apply_current_live_snapshot(
            &mut current,
            CurrentLiveSnapshotRequest {
                frozen_spins_runtime_status: None,
                session_id: "test-session".to_string(),
                coupled_checkpoint: None,
                session: None,
                session_status: None,
                metadata: None,
                mesh_workspace: None,
                stage_execution: None,
                simulation_preparation: None,
                run: Some(RunManifest {
                    run_id: "run-region-owned".to_string(),
                    session_id: "test-session".to_string(),
                    status: "completed".to_string(),
                    total_steps: 1,
                    final_time: Some(1.0e-12),
                    final_e_ex: None,
                    final_e_demag: None,
                    final_e_ext: None,
                    final_e_ani: None,
                    final_e_dmi: None,
                    final_e_rotated_dmi: None,
                    final_e_total: None,
                    artifact_dir: artifact_dir.display().to_string(),
                }),
                live_state: Some(LiveState {
                    status: "completed".to_string(),
                    updated_at_unix_ms: 1_700_000_000_001,
                    latest_step: StepUpdateView {
                        kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                        solver_progress: None,
                        step: 1,
                        time: 1.0e-12,
                        dt: 1.0e-12,
                        pseudo_time_s: None,
                        e_ex: 0.0,
                        e_demag: 0.0,
                        e_ext: 0.0,
                        e_ani: 0.0,
                        e_dmi: 0.0,
                        e_rotated_dmi: 0.0,
                        e_total: 0.0,
                        max_dm_dt: 0.0,
                        max_h_eff: 0.0,
                        max_h_demag: 0.0,
                        max_torque_Apm: 0.0,
                        max_torque_T: 0.0,
                        max_torque_all_Apm: 0.0,
                        frozen_reference_max_drift: 0.0,
                        active_dof_count: 0,
                        frozen_dof_count: 0,
                        free_dof_count: 0,
                        wall_time_ns: 0,
                        grid: [1, 1, 1],
                        fem_mesh_generation_id: None,
                        fem_mesh: None,
                        magnetization: Some(vec![0.0, 0.0, 1.0]),
                        per_object_scalars: Default::default(),
                        field_materialization_states: Vec::new(),
                        preview_field: None,
                        finished: true,
                    },
                }),
                latest_scalar_row: None,
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("finished snapshot should reload artifacts");

        let artifact = current
            .artifacts
            .iter()
            .find(|entry| entry.path == "results/final.json")
            .expect("finished run artifact should be listed");
        let provenance = artifact
            .region_owned_provenance
            .as_ref()
            .expect("disk artifact should carry region-owned provenance");
        assert_eq!(provenance.scene_revision, 57);
        assert_eq!(provenance.authored_region_count, 1);
        assert_eq!(provenance.material_parameter_field_count, 0);
        assert_eq!(provenance.coupling_count, 0);

        std::fs::remove_dir_all(artifact_dir).expect("temp artifact directory should be removed");
    }

    fn domain_fem_mesh(generation_id: &str) -> fullmag_runner::FemMeshPayload {
        fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "domain-mesh".to_string(),
            mesh_id: "domain-mesh-id".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
            element_markers: vec![1],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: Some("shared_domain".to_string()),
            domain_frame: None,
            generation_id: Some(generation_id.to_string()),
            per_domain_quality: Default::default(),
            build_report: None,
        }
    }

    fn test_mesh_part(id: &str, node_indices: Vec<u32>) -> fullmag_runner::FemMeshPartPayload {
        fullmag_runner::FemMeshPartPayload {
            id: id.to_string(),
            label: id.to_string(),
            role: "magnetic_object".to_string(),
            object_id: Some(id.to_string()),
            geometry_id: None,
            material_id: None,
            element_start: 0,
            element_count: 1,
            boundary_face_start: 0,
            boundary_face_count: 1,
            boundary_face_indices: vec![0],
            node_start: 0,
            node_count: node_indices.len() as u32,
            node_indices,
            facet_global_ordinals: vec![0],
            bounds_min: None,
            bounds_max: None,
        }
    }

    fn surface_preview_mesh() -> fullmag_runner::FemMeshPayload {
        fullmag_runner::FemMeshPayload {
            quadratic_geometry: None,
            mesh_name: "surface-preview".to_string(),
            mesh_id: "surface-preview-id".to_string(),
            nodes: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            cells: fullmag_ir::FemConnectivityIR::empty(),
            element_markers: Vec::new(),
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![[0, 1, 2]]),
            boundary_markers: vec![1],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            object_segments: Vec::new(),
            mesh_parts: Vec::new(),
            domain_mesh_mode: None,
            domain_frame: None,
            generation_id: None,
            per_domain_quality: Default::default(),
            build_report: None,
        }
    }

    fn test_stage_execution(
        runtime_state: RuntimeLifecycleState,
        active_stage_index: Option<usize>,
        stage_status: StageLifecycleState,
    ) -> StageExecutionState {
        StageExecutionState {
            total_stages: 1,
            completed_stage_indexes: Vec::new(),
            stages: vec![StageExecutionRecord {
                stage_id: None,
                authored_stage_id: None,
                antenna_solve_stage_id: None,
                antenna_progress: None,
                kind: None,
                status: stage_status,
                command_id: None,
                mesh_generation_id: None,
                mesh_topology_fingerprint: None,
                mesh_revision: None,
                started_at_unix_ms: Some(1_700_000_000_000),
                applied_step: None,
                completed_step: None,
                applied_time_seconds: None,
                segment_id: None,
                completed_at_unix_ms: None,
                reason: None,
                converged: false,
                metric: None,
                artifact_refs: Vec::new(),
                checkpoint_ref: None,
                loaded_state_ref: None,
                resume_from_checkpoint_ref: None,
                state_transition: None,
                state_transition_kind: None,
                state_transition_reason: None,
                state_transfer_operator_kind: None,
                state_transition_ui_presentation: None,
                metric_name: None,
                metric_value: None,
                threshold: None,
                progress_percent: None,
                progress_label: None,
                progress_detail: None,
                last_progress_unix_ms: None,
                current_field_m_t: None,
                current_point_index: None,
                current_settle_step_index: None,
                current_settle_step_kind: None,
                current_settle_step_method: None,
                parallel_execution: None,
            }],
            stage_statuses: vec![stage_status],
            active_stage_index,
            active_stage_kind: Some("relax".into()),
            runtime_state,
        }
    }

    #[test]
    fn snapshot_promotes_active_preview_field_into_preview_cache() {
        let mut current = test_current_snapshot();
        assert!(current.preview_cache.get("H_eff").is_none());
        let legacy_mesh = domain_fem_mesh("legacy-domain-gen");

        let req = CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: Some(LiveState {
                status: "running".into(),
                updated_at_unix_ms: 1_700_000_000_000,
                latest_step: StepUpdateView {
                    kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                    solver_progress: None,
                    step: 10,
                    time: 1e-9,
                    dt: 1e-13,
                    pseudo_time_s: None,
                    e_ex: 0.0,
                    e_demag: 0.0,
                    e_ext: 0.0,
                    e_ani: 0.0,
                    e_dmi: 0.0,
                    e_rotated_dmi: 0.0,
                    e_total: 0.0,
                    max_dm_dt: 0.0,
                    max_h_eff: 0.0,
                    max_h_demag: 0.0,
                    max_torque_Apm: 0.0,
                    max_torque_T: 0.0,
                    max_torque_all_Apm: 0.0,
                    frozen_reference_max_drift: 0.0,
                    active_dof_count: 0,
                    frozen_dof_count: 0,
                    free_dof_count: 0,
                    wall_time_ns: 100,
                    grid: [1, 1, 1],
                    fem_mesh_generation_id: None,
                    fem_mesh: Some(legacy_mesh),
                    magnetization: None,
                    per_object_scalars: Default::default(),
                    field_materialization_states: Vec::new(),
                    preview_field: Some({
                        let mut field = preview_field("H_eff");
                        field.source_step = 10;
                        field.source_time_seconds = Some(1e-9);
                        field
                    }),
                    finished: false,
                },
            }),
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };
        apply_current_live_snapshot(&mut current, req).unwrap();

        assert_eq!(
            current
                .fem_mesh
                .as_ref()
                .and_then(|mesh| mesh.generation_id.as_deref()),
            Some("legacy-domain-gen")
        );
        assert!(current
            .live_state
            .as_ref()
            .unwrap()
            .latest_step
            .fem_mesh
            .is_none());

        let cached = current
            .preview_cache
            .get("H_eff")
            .expect("active preview field should be promoted into preview_cache");
        assert_eq!(cached.quantity, "H_eff");
    }

    #[test]
    fn cached_preview_merge_never_regresses_source_provenance() {
        let mut current = CachedPreviewFields::default();
        let mut terminal = preview_field("H_demag");
        terminal.source_step = 52;
        terminal.source_revision = 4;
        terminal.materialized_at_unix_ms = 1_700_000_000_456;
        terminal.vector_field_values = vec![0.0, 1.0, 0.0];
        merge_cached_preview_fields(&mut current, vec![terminal]);

        let mut carried_active = preview_field("H_demag");
        carried_active.source_step = 0;
        carried_active.source_revision = 4;
        carried_active.materialized_at_unix_ms = 1_700_000_000_100;
        carried_active.vector_field_values = vec![1.0, 0.0, 0.0];
        merge_cached_preview_fields(&mut current, vec![carried_active]);

        let cached = current.get("H_demag").expect("terminal cached field");
        assert_eq!(cached.source_step, 52);
        assert_eq!(cached.vector_field_values, vec![0.0, 1.0, 0.0]);
    }

    #[test]
    fn cached_preview_merge_is_idempotent_and_accepts_only_newer_generation() {
        let mut current = CachedPreviewFields::default();
        let mut established = preview_field("H_demag");
        established.source_step = 52;
        established.source_revision = 4;
        established.materialized_at_unix_ms = 1_700_000_000_200;
        established.vector_field_values = vec![0.0, 0.0, 52.0];
        merge_cached_preview_fields(&mut current, vec![established.clone()]);
        merge_cached_preview_fields(&mut current, vec![established.clone()]);

        let mut equal_generation_conflict = established.clone();
        equal_generation_conflict.materialized_at_unix_ms += 1;
        equal_generation_conflict.vector_field_values = vec![0.0, 0.0, 0.0];
        merge_cached_preview_fields(&mut current, vec![equal_generation_conflict]);
        assert_eq!(current.get("H_demag"), Some(&established));

        let mut newer = established.clone();
        newer.source_step = 53;
        newer.vector_field_values = vec![0.0, 0.0, 53.0];
        merge_cached_preview_fields(&mut current, vec![newer.clone()]);
        assert_eq!(current.get("H_demag"), Some(&newer));
    }

    #[test]
    fn snapshot_terminal_cache_wins_equal_provenance_conflict_with_active_preview() {
        let mut current = test_current_snapshot();
        let mut carried_active = preview_field("H_demag");
        carried_active.source_step = 52;
        carried_active.source_revision = 7;
        carried_active.materialized_at_unix_ms = 1_700_000_000_200;
        carried_active.vector_field_values = vec![0.0, 0.0, 0.0];
        let mut terminal = carried_active.clone();
        terminal.vector_field_values = vec![0.0, 0.0, 52.0];

        let req = CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: Some(LiveState {
                status: "completed".into(),
                updated_at_unix_ms: 1_700_000_000_300,
                latest_step: StepUpdateView {
                    kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                    solver_progress: None,
                    step: 52,
                    time: 52e-13,
                    dt: 1e-13,
                    pseudo_time_s: None,
                    e_ex: 0.0,
                    e_demag: 0.0,
                    e_ext: 0.0,
                    e_ani: 0.0,
                    e_dmi: 0.0,
                    e_rotated_dmi: 0.0,
                    e_total: 0.0,
                    max_dm_dt: 0.0,
                    max_h_eff: 0.0,
                    max_h_demag: 0.0,
                    max_torque_Apm: 0.0,
                    max_torque_T: 0.0,
                    max_torque_all_Apm: 0.0,
                    frozen_reference_max_drift: 0.0,
                    active_dof_count: 0,
                    frozen_dof_count: 0,
                    free_dof_count: 0,
                    wall_time_ns: 100,
                    grid: [1, 1, 1],
                    fem_mesh_generation_id: None,
                    fem_mesh: None,
                    magnetization: None,
                    per_object_scalars: Default::default(),
                    field_materialization_states: Vec::new(),
                    preview_field: Some(carried_active),
                    finished: true,
                },
            }),
            coupled_checkpoint: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: Some(vec![terminal.clone()]),
            clear_preview_cache: false,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };

        apply_current_live_snapshot(&mut current, req).unwrap();

        let cached = current
            .preview_cache
            .get("H_demag")
            .expect("terminal H_demag cache entry");
        assert_eq!(cached.vector_field_values, terminal.vector_field_values);
        assert_eq!(cached.source_step, terminal.source_step);
        assert_eq!(cached.source_revision, terminal.source_revision);
        assert_eq!(
            cached.materialized_at_unix_ms,
            terminal.materialized_at_unix_ms
        );
    }

    #[test]
    fn field_frame_terminal_cache_wins_equal_provenance_conflict_with_runtime_preview() {
        let mut current = test_current_snapshot();
        add_physical_observation(&mut current, 52, None);
        add_physical_observation(&mut current, 51, None);
        let mut runtime_preview = preview_field("H_demag");
        runtime_preview.source_step = 52;
        runtime_preview.source_revision = 7;
        runtime_preview.materialized_at_unix_ms = 1_700_000_000_200;
        runtime_preview.vector_field_values = vec![0.0, 0.0, 0.0];
        merge_cached_preview_fields(&mut current.preview_cache, vec![runtime_preview]);

        let mut terminal = preview_field("H_demag");
        terminal.source_step = 52;
        terminal.source_revision = 7;
        terminal.materialized_at_unix_ms = 1_700_000_000_200;
        terminal.vector_field_values = vec![0.0, 0.0, 52.0];

        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![terminal.clone()]),
                clear_preview_cache: false,
            },
        )
        .expect("terminal field frame should apply");

        let cached = current
            .preview_cache
            .get("H_demag")
            .expect("terminal H_demag cache entry");
        assert_eq!(cached.vector_field_values, terminal.vector_field_values);
        assert_eq!(cached.source_step, terminal.source_step);
        assert_eq!(cached.source_revision, terminal.source_revision);

        let mut older = terminal.clone();
        older.source_step = 51;
        older.vector_field_values = vec![0.0, 0.0, 51.0];
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![older]),
                clear_preview_cache: false,
            },
        )
        .expect("older authoritative field frame should be ignored");

        let cached = current
            .preview_cache
            .get("H_demag")
            .expect("newer terminal H_demag cache entry");
        assert_eq!(cached.vector_field_values, terminal.vector_field_values);
        assert_eq!(cached.source_step, terminal.source_step);
        assert_eq!(cached.source_revision, terminal.source_revision);
    }

    #[test]
    fn effective_field_source_tracks_shared_latest_preview_precedence_without_revision_churn() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
        add_physical_observation(&mut current, 52, None);
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[9.0, 9.0, 9.0]],
                "field_revision": 7,
                "source_step": 52,
                "source_revision": 7,
                "materialized_at_unix_ms": 1_700_000_000_100_u64
            }
        }))
        .expect("latest H_demag field");
        current
            .field_quantity_revisions
            .insert("H_demag".to_string(), 7);
        current.field_samples_revision = 7;

        let mut terminal = preview_field("H_demag");
        terminal.source_step = 52;
        terminal.source_revision = 7;
        terminal.materialized_at_unix_ms = 1_700_000_000_200;
        terminal.vector_field_values = vec![0.0, 0.0, 52.0];

        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![terminal.clone()]),
                clear_preview_cache: false,
            },
        )
        .expect("terminal field frame should apply");

        assert_eq!(
            effective_field_source(&current, "H_demag").map(|source| source.kind),
            Some(EffectiveFieldSourceKind::Preview),
            "newer terminal preview must supersede stale latest_fields at the same source generation"
        );
        let terminal_revision = current.field_quantity_revisions["H_demag"];
        assert!(terminal_revision > 7);

        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: None,
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: Some(vec![terminal]),
                clear_preview_cache: false,
            },
        )
        .expect("duplicate terminal field frame should apply idempotently");
        assert_eq!(
            current.field_quantity_revisions["H_demag"], terminal_revision,
            "an exact duplicate must not create artificial revision churn"
        );

        let genuinely_newer_latest: LatestFields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[53.0, 53.0, 53.0]],
                "field_revision": terminal_revision + 1,
                "source_step": 53,
                "source_revision": 8,
                "materialized_at_unix_ms": 1_700_000_000_300_u64
            }
        }))
        .expect("newer latest H_demag field");
        add_physical_observation(&mut current, 53, None);
        apply_current_live_field_frame(
            &mut current,
            CurrentLiveFieldFrameRequest {
                session_id: "test-session".to_string(),
                latest_fields: Some(genuinely_newer_latest),
                replace_latest_fields: false,
                field_generation: None,
                preview_fields: None,
                clear_preview_cache: false,
            },
        )
        .expect("newer latest field frame should apply");

        assert_eq!(
            effective_field_source(&current, "H_demag").map(|source| source.kind),
            Some(EffectiveFieldSourceKind::Latest)
        );
        assert!(current.field_quantity_revisions["H_demag"] > terminal_revision);
    }

    #[test]
    fn equal_generation_complete_latest_precedes_later_incomplete_preview() {
        let mut current = test_current_snapshot();
        add_physical_observation(&mut current, 4, Some(4.0e-13));
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[4.0, 0.0, 0.0]],
                "source_step": 4,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_400_u64,
                "source_time_seconds": 4.0e-13,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest H_demag field");
        let mut preview = preview_field("H_demag");
        preview.source_step = 4;
        preview.source_revision = 4;
        preview.materialized_at_unix_ms = 1_700_000_000_500;
        preview.source_time_seconds = None;
        current.preview_cache.insert(preview);

        assert!(
            !preview_cache_precedes_latest(&current, "H_demag"),
            "an equal-generation preview without source time must not hide a complete latest field"
        );
        assert!(matches!(
            resolved_current_field_source(&current, "H_demag", 3),
            Some(ResolvedCurrentFieldSource::Latest(value))
                if value.get("source_time_seconds").and_then(Value::as_f64) == Some(4.0e-13)
        ));
    }

    #[test]
    fn equal_generation_complete_preview_precedes_later_incomplete_latest() {
        let mut current = test_current_snapshot();
        add_physical_observation(&mut current, 4, Some(4.0e-13));
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[4.0, 0.0, 0.0]],
                "source_step": 4,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_500_u64,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest H_demag field");
        let mut preview = preview_field("H_demag");
        preview.source_step = 4;
        preview.source_revision = 4;
        preview.materialized_at_unix_ms = 1_700_000_000_400;
        preview.source_time_seconds = Some(4.0e-13);
        current.preview_cache.insert(preview);

        assert!(preview_cache_precedes_latest(&current, "H_demag"));
        assert!(matches!(
            resolved_current_field_source(&current, "H_demag", 3),
            Some(ResolvedCurrentFieldSource::Preview(field))
                if field.source_time_seconds == Some(4.0e-13)
        ));
    }

    #[test]
    fn equal_generation_with_equally_complete_provenance_keeps_preview_authority() {
        let mut current = test_current_snapshot();
        add_physical_observation(&mut current, 4, Some(4.0e-13));
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[4.0, 0.0, 0.0]],
                "source_step": 4,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_400_u64,
                "source_time_seconds": 4.0e-13,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest H_demag field");
        let mut preview = preview_field("H_demag");
        preview.source_step = 4;
        preview.source_revision = 4;
        preview.materialized_at_unix_ms = 1_700_000_000_400;
        preview.source_time_seconds = Some(4.0e-13);
        current.preview_cache.insert(preview);

        assert!(preview_cache_precedes_latest(&current, "H_demag"));
        assert!(matches!(
            resolved_current_field_source(&current, "H_demag", 3),
            Some(ResolvedCurrentFieldSource::Preview(_))
        ));
    }

    #[test]
    fn equal_generation_later_scientific_time_precedes_wall_clock_in_both_directions() {
        let mut current = test_current_snapshot();
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[4.0, 0.0, 0.0]],
                "source_step": 4,
                "source_revision": 4,
                "source_time_seconds": 5.0e-13,
                "materialized_at_unix_ms": 1_700_000_000_100_u64,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("latest H_demag field");
        let mut preview = preview_field("H_demag");
        preview.source_step = 4;
        preview.source_revision = 4;
        preview.source_time_seconds = Some(4.0e-13);
        preview.materialized_at_unix_ms = 1_700_000_000_900;
        current.preview_cache.insert(preview);

        assert!(
            !preview_cache_precedes_latest(&current, "H_demag"),
            "later latest scientific time must beat a later preview wall clock"
        );

        let mut latest = current
            .latest_fields
            .get("H_demag")
            .cloned()
            .expect("latest H_demag field");
        latest["source_time_seconds"] = json!(4.0e-13);
        latest["materialized_at_unix_ms"] = json!(1_700_000_000_900_u64);
        current.latest_fields.insert("H_demag".to_string(), latest);
        let mut preview = current
            .preview_cache
            .get("H_demag")
            .cloned()
            .expect("preview H_demag field");
        preview.source_time_seconds = Some(5.0e-13);
        preview.materialized_at_unix_ms = 1_700_000_000_100;
        current.preview_cache.insert(preview);

        assert!(
            preview_cache_precedes_latest(&current, "H_demag"),
            "later preview scientific time must beat a later latest wall clock"
        );
    }

    #[test]
    fn cached_preview_merge_uses_scientific_time_within_one_generation() {
        let mut current = CachedPreviewFields::default();
        let mut established = preview_field("H_demag");
        established.source_step = 4;
        established.source_revision = 4;
        established.source_time_seconds = Some(5.0e-13);
        established.materialized_at_unix_ms = 100;
        established.vector_field_values = vec![5.0, 0.0, 0.0];
        merge_cached_preview_fields(&mut current, vec![established.clone()]);

        let mut older_time = established.clone();
        older_time.source_time_seconds = Some(4.0e-13);
        older_time.materialized_at_unix_ms = 900;
        older_time.vector_field_values = vec![4.0, 0.0, 0.0];
        merge_authoritative_cached_preview_fields(&mut current, vec![older_time]);
        assert_eq!(current.get("H_demag"), Some(&established));

        let mut newer_time = established.clone();
        newer_time.source_time_seconds = Some(6.0e-13);
        newer_time.materialized_at_unix_ms = 50;
        newer_time.vector_field_values = vec![6.0, 0.0, 0.0];
        merge_cached_preview_fields(&mut current, vec![newer_time.clone()]);
        assert_eq!(current.get("H_demag"), Some(&newer_time));
    }

    #[test]
    fn genuinely_newer_field_wins_before_source_time_completeness() {
        let mut current = test_current_snapshot();
        add_physical_observation(&mut current, 4, Some(4.0e-13));
        add_physical_observation(&mut current, 5, None);
        current.latest_fields = serde_json::from_value(json!({
            "H_demag": {
                "values": [[5.0, 0.0, 0.0]],
                "source_step": 5,
                "source_revision": 4,
                "materialized_at_unix_ms": 1_700_000_000_400_u64,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("newer latest H_demag field");
        let mut preview = preview_field("H_demag");
        preview.source_step = 4;
        preview.source_revision = 4;
        preview.materialized_at_unix_ms = 1_700_000_000_400;
        preview.source_time_seconds = Some(4.0e-13);
        current.preview_cache.insert(preview);

        assert!(!preview_cache_precedes_latest(&current, "H_demag"));
        assert!(matches!(
            resolved_current_field_source(&current, "H_demag", 3),
            Some(ResolvedCurrentFieldSource::Latest(value))
                if value.get("source_step").and_then(Value::as_u64) == Some(5)
        ));
    }

    #[test]
    fn latest_field_same_provenance_changed_payload_bumps_once_without_duplicate_churn() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [2, 1, 1]
            }
        }).into());
        add_physical_observation(&mut current, 52, None);
        let field = |values: Vec<Vec<f64>>| -> LatestFields {
            serde_json::from_value(json!({
                "H_demag": {
                    "values": values,
                    "field_revision": 7,
                    "source_step": 52,
                    "source_revision": 7,
                    "materialized_at_unix_ms": 1_700_000_000_100_u64,
                    "layout": { "grid_cells": [2, 1, 1] }
                }
            }))
            .expect("latest H_demag field")
        };
        let apply = |current: &mut SessionStateResponse, latest_fields: LatestFields| {
            apply_current_live_field_frame(
                current,
                CurrentLiveFieldFrameRequest {
                    session_id: "test-session".to_string(),
                    latest_fields: Some(latest_fields),
                    replace_latest_fields: false,
                    field_generation: None,
                    preview_fields: None,
                    clear_preview_cache: false,
                },
            )
            .expect("latest field frame should apply");
        };

        apply(
            &mut current,
            field(vec![vec![1.0, 0.0, 0.0], vec![1.0, 0.0, 0.0]]),
        );
        let first_revision = current.field_quantity_revisions["H_demag"];

        let changed = vec![vec![0.0, 1.0, 0.0], vec![0.0, -1.0, 0.0]];
        apply(&mut current, field(changed.clone()));
        let changed_revision = current.field_quantity_revisions["H_demag"];
        assert!(
            changed_revision > first_revision,
            "changed values must advance the field revision even when provenance is duplicated"
        );

        apply(&mut current, field(changed));
        assert_eq!(
            current.field_quantity_revisions["H_demag"], changed_revision,
            "an exact duplicate payload and provenance must not create revision churn"
        );
    }

    #[test]
    fn terminal_authoritative_field_frame_replaces_stale_fields_without_replay_churn() {
        let mut current = test_current_snapshot();
        current.metadata = Some(json!({
            "artifact_layout": {
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }
        }).into());
        add_physical_observation(&mut current, 10, None);
        add_physical_observation(&mut current, 11, None);
        current.latest_fields = serde_json::from_value(json!({
            "H_dmi": {
                "values": [[1.0, 0.0, 0.0]],
                "source_step": 10,
                "source_revision": 10,
                "materialized_at_unix_ms": 100_u64,
                "layout": { "grid_cells": [1, 1, 1] }
            }
        }))
        .expect("previous-run H_dmi field");

        let terminal_frame = || {
            serde_json::from_value(json!({
                "session_id": "test-session",
                "replace_latest_fields": true,
                "field_generation": { "run_id": "test-run", "sequence": 11 },
                "clear_preview_cache": true,
                "latest_fields": {
                    "H_eff": {
                        "values": [[0.0, 1.0, 0.0]],
                        "source_step": 11,
                        "source_revision": 11,
                        "materialized_at_unix_ms": 110_u64,
                        "layout": { "grid_cells": [1, 1, 1] }
                    }
                }
            }))
            .expect("terminal field frame")
        };

        apply_current_live_field_frame(&mut current, terminal_frame())
            .expect("terminal field frame should apply");
        assert!(
            current.latest_fields.get("H_dmi").is_none(),
            "a terminal authoritative frame must remove a quantity absent from the next run"
        );
        assert!(current.latest_fields.get("H_eff").is_some());
        let catalog_revision = current.field_catalog_revision;
        let sample_revision = current.field_samples_revision;
        let h_dmi_revision = current.field_quantity_revisions["H_dmi"];
        assert!(catalog_revision > 0);
        assert!(sample_revision > 0);
        assert!(h_dmi_revision > 0);

        apply_current_live_field_frame(&mut current, terminal_frame())
            .expect("identical terminal replay should apply");
        assert_eq!(current.field_catalog_revision, catalog_revision);
        assert_eq!(current.field_samples_revision, sample_revision);
        assert_eq!(current.field_quantity_revisions["H_dmi"], h_dmi_revision);
    }

    #[test]
    fn empty_authoritative_field_frame_clears_the_latest_set() {
        let mut current = test_current_snapshot();
        current.latest_fields = serde_json::from_value(json!({
            "H_dmi": { "values": [[1.0, 0.0, 0.0]], "layout": { "grid_cells": [1, 1, 1] } }
        }))
        .expect("previous field");
        let frame = serde_json::from_value(json!({
            "session_id": "test-session",
            "replace_latest_fields": true,
            "field_generation": { "run_id": "test-run", "sequence": 11 },
            "clear_preview_cache": true,
            "latest_fields": {}
        }))
        .expect("empty terminal field frame");

        apply_current_live_field_frame(&mut current, frame).expect("empty frame should apply");
        assert_eq!(current.latest_fields.len(), 0);
    }

    #[test]
    fn replacement_without_a_complete_field_snapshot_is_rejected() {
        let mut current = test_current_snapshot();
        let frame = CurrentLiveFieldFrameRequest {
            session_id: "test-session".to_string(),
            latest_fields: None,
            replace_latest_fields: true,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
        };

        let error = apply_current_live_field_frame(&mut current, frame)
            .expect_err("replace without fields and cache clear must be invalid");
        assert_eq!(error.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn replacement_requires_preview_cache_clear() {
        let mut current = test_current_snapshot();
        let frame = CurrentLiveFieldFrameRequest {
            session_id: "test-session".to_string(),
            latest_fields: Some(LatestFields::default()),
            replace_latest_fields: true,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: false,
        };

        let error = apply_current_live_field_frame(&mut current, frame)
            .expect_err("replace without cache clear must be invalid");
        assert_eq!(error.status, axum::http::StatusCode::BAD_REQUEST);
    }

    #[test]
    fn stale_terminal_field_generation_is_rejected_without_revision_churn() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(0, vec![1.0, 0.0, 0.0]));
        let terminal_frame = |sequence: u64, value: f64| {
            serde_json::from_value(json!({
                "session_id": "test-session",
                "replace_latest_fields": true,
                "clear_preview_cache": true,
                "field_generation": { "run_id": "run-1", "sequence": sequence },
                "latest_fields": {
                    "H_eff": {
                        "values": [[value, 0.0, 0.0]],
                        "layout": { "grid_cells": [1, 1, 1] }
                    }
                }
            }))
            .expect("terminal field frame")
        };

        apply_current_live_field_frame(&mut current, terminal_frame(2, 2.0))
            .expect("newer generation should apply");
        let catalog_revision = current.field_catalog_revision;
        let sample_revision = current.field_samples_revision;
        let error = apply_current_live_field_frame(&mut current, terminal_frame(1, 1.0))
            .expect_err("older generation must be rejected");

        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        assert_eq!(current.field_catalog_revision, catalog_revision);
        assert_eq!(current.field_samples_revision, sample_revision);
        assert_eq!(
            current.latest_fields.get("H_eff").expect("newer H_eff")["values"][0][0],
            serde_json::json!(2.0)
        );
    }

    #[test]
    fn terminal_snapshot_exposes_completed_runtime_and_final_fields_together() {
        let mut current = test_current_snapshot();
        let mut completed = live_state_with_magnetization(9, vec![0.0, 0.0, 1.0]);
        completed.status = "completed".to_string();
        completed.latest_step.finished = true;
        let request: CurrentLiveSnapshotRequest = serde_json::from_value(json!({
            "session_id": "test-session",
            "live_state": completed,
            "replace_latest_fields": true,
            "field_generation": { "run_id": "run-atomic", "sequence": 3 },
            "clear_preview_cache": true,
            "latest_fields": {
                "m": {
                    "values": [[0.0, 0.0, 1.0]],
                    "layout": { "grid_cells": [1, 1, 1], "spatial_kind": "grid" }
                },
                "H_eff": {
                    "values": [[0.0, 1.0, 0.0]],
                    "layout": { "grid_cells": [1, 1, 1], "spatial_kind": "grid" }
                }
            }
        }))
        .expect("terminal snapshot");

        apply_current_live_snapshot(&mut current, request)
            .expect("terminal snapshot should apply atomically");

        assert_eq!(
            current
                .live_state
                .as_ref()
                .map(|state| state.status.as_str()),
            Some("completed")
        );
        assert!(current
            .live_state
            .as_ref()
            .is_some_and(|state| state.latest_step.finished));
        assert!(current.latest_fields.get("m").is_some());
        assert!(current.latest_fields.get("H_eff").is_some());
        assert_eq!(current.preview_cache.iter().count(), 0);
    }

    #[test]
    fn ordinary_live_field_frame_keeps_incremental_merge_semantics() {
        let mut current = test_current_snapshot();
        current.live_state = Some(live_state_with_magnetization(0, vec![1.0, 0.0, 0.0]));
        let first = serde_json::from_value(json!({
            "session_id": "test-session",
            "latest_fields": { "H_dmi": { "values": [[1.0, 0.0, 0.0]], "layout": { "grid_cells": [1, 1, 1] } } }
        }))
        .expect("first incremental frame");
        let second = serde_json::from_value(json!({
            "session_id": "test-session",
            "latest_fields": { "H_eff": { "values": [[0.0, 1.0, 0.0]], "layout": { "grid_cells": [1, 1, 1] } } }
        }))
        .expect("second incremental frame");

        apply_current_live_field_frame(&mut current, first).expect("first frame should apply");
        apply_current_live_field_frame(&mut current, second).expect("second frame should apply");
        assert!(current.latest_fields.get("H_dmi").is_some());
        assert!(current.latest_fields.get("H_eff").is_some());
    }

    #[test]
    fn snapshot_promotes_active_preview_field_after_clear_preview_cache() {
        let mut current = test_current_snapshot();
        // Seed with an old cached field that should be wiped.
        merge_cached_preview_fields(&mut current.preview_cache, vec![preview_field("H_demag")]);
        assert!(current.preview_cache.get("H_demag").is_some());

        // Set up live_state with active preview field = H_eff.
        current.live_state = Some(LiveState {
            status: "running".into(),
            updated_at_unix_ms: 1_700_000_000_000,
            latest_step: StepUpdateView {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step: 10,
                time: 1e-9,
                dt: 1e-13,
                pseudo_time_s: None,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                max_torque_all_Apm: 0.0,
                frozen_reference_max_drift: 0.0,
                active_dof_count: 0,
                frozen_dof_count: 0,
                free_dof_count: 0,
                wall_time_ns: 100,
                grid: [1, 1, 1],
                fem_mesh_generation_id: None,
                fem_mesh: None,
                magnetization: None,
                per_object_scalars: Default::default(),
                field_materialization_states: Vec::new(),
                preview_field: Some({
                    let mut field = preview_field("H_eff");
                    field.source_step = 10;
                    field.source_time_seconds = Some(1e-9);
                    field
                }),
                finished: false,
            },
        });

        // Apply a snapshot with clear_preview_cache = true but no new
        // preview_fields or live_state.  This simulates a mesh change where the
        // runner clears old cached fields.
        let req = CurrentLiveSnapshotRequest {
            frozen_spins_runtime_status: None,
            session_id: "test-session".to_string(),
            coupled_checkpoint: None,
            session: None,
            session_status: None,
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            run: None,
            live_state: None,
            latest_scalar_row: None,
            latest_fields: None,
            replace_latest_fields: false,
            field_generation: None,
            preview_fields: None,
            clear_preview_cache: true,
            engine_log: None,
            solver_profile: None,
            fem_mesh: None,
        };
        apply_current_live_snapshot(&mut current, req).unwrap();

        // H_demag should have been wiped by clear_preview_cache.
        assert!(
            current.preview_cache.get("H_demag").is_none(),
            "old cached H_demag should be cleared"
        );
        // H_eff from live_state.latest_step.preview_field should be
        // re-promoted after the cache clear.
        let cached = current
            .preview_cache
            .get("H_eff")
            .expect("active preview field should survive clear_preview_cache");
        assert_eq!(cached.quantity, "H_eff");
        assert!(
            current.field_quantity_revisions.contains_key("H_eff"),
            "promoted active preview field should publish a field revision"
        );
        assert!(
            current.field_catalog_revision > 0,
            "promoted active preview field should update the field catalog revision"
        );
    }

    #[test]
    fn runtime_frame_promotes_carried_preview_field_with_field_revision() {
        let mut current = test_current_snapshot();
        current.live_state = Some(LiveState {
            status: "running".into(),
            updated_at_unix_ms: 1_700_000_000_000,
            latest_step: StepUpdateView {
                kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                solver_progress: None,
                step: 10,
                time: 1e-9,
                dt: 1e-13,
                pseudo_time_s: None,
                e_ex: 0.0,
                e_demag: 0.0,
                e_ext: 0.0,
                e_ani: 0.0,
                e_dmi: 0.0,
                e_rotated_dmi: 0.0,
                e_total: 0.0,
                max_dm_dt: 0.0,
                max_h_eff: 0.0,
                max_h_demag: 0.0,
                max_torque_Apm: 0.0,
                max_torque_T: 0.0,
                max_torque_all_Apm: 0.0,
                frozen_reference_max_drift: 0.0,
                active_dof_count: 0,
                frozen_dof_count: 0,
                free_dof_count: 0,
                wall_time_ns: 100,
                grid: [1, 1, 1],
                fem_mesh_generation_id: None,
                fem_mesh: None,
                magnetization: None,
                per_object_scalars: Default::default(),
                field_materialization_states: Vec::new(),
                preview_field: Some({
                    let mut field = preview_field("H_eff");
                    field.source_step = 10;
                    field.source_time_seconds = Some(1e-9);
                    field
                }),
                finished: false,
            },
        });

        apply_current_live_runtime_frame(
            &mut current,
            CurrentLiveRuntimeFrameRequest {
                session_id: "test-session".to_string(),
                live_state: Some(LiveState {
                    status: "running".into(),
                    updated_at_unix_ms: 1_700_000_001_000,
                    latest_step: StepUpdateView {
                        kind: fullmag_quantities::StepDataKind::PhysicalObservation,
                        solver_progress: None,
                        step: 11,
                        time: 1.1e-9,
                        dt: 1e-13,
                        pseudo_time_s: None,
                        e_ex: 0.0,
                        e_demag: 0.0,
                        e_ext: 0.0,
                        e_ani: 0.0,
                        e_dmi: 0.0,
                        e_rotated_dmi: 0.0,
                        e_total: 0.0,
                        max_dm_dt: 0.0,
                        max_h_eff: 0.0,
                        max_h_demag: 0.0,
                        max_torque_Apm: 0.0,
                        max_torque_T: 0.0,
                        max_torque_all_Apm: 0.0,
                        frozen_reference_max_drift: 0.0,
                        active_dof_count: 0,
                        frozen_dof_count: 0,
                        free_dof_count: 0,
                        wall_time_ns: 100,
                        grid: [1, 1, 1],
                        fem_mesh_generation_id: None,
                        fem_mesh: None,
                        magnetization: None,
                        per_object_scalars: Default::default(),
                        field_materialization_states: Vec::new(),
                        preview_field: None,
                        finished: false,
                    },
                }),
                frozen_spins_runtime_status: None,
                engine_log: None,
                solver_profile: None,
                fem_mesh: None,
            },
        )
        .expect("runtime frame should apply");

        assert!(
            current.preview_cache.get("H_eff").is_some(),
            "carried active preview field should be promoted into preview_cache"
        );
        assert!(
            current.field_quantity_revisions.contains_key("H_eff"),
            "carried active preview field should publish a field revision"
        );
    }

    #[test]
    fn replay_payload_comparison_ignores_only_the_observation_frame() {
        let object = |value: Value| value.as_object().cloned().expect("object payload");
        let stored = object(json!({
            "values": [[1.0, 0.0, 0.0]], "source_step": 4, "observation_frame": {"source_step": 4}
        }));
        let unframed = object(json!({"values": [[1.0, 0.0, 0.0]], "source_step": 4}));
        assert!(payloads_equal_except_observation_frame(&stored, &unframed));
        assert!(payloads_equal_except_observation_frame(&unframed, &stored));
        let other_values = object(json!({"values": [[0.0, 1.0, 0.0]], "source_step": 4}));
        assert!(!payloads_equal_except_observation_frame(&stored, &other_values));
        let extra_member = object(json!({
            "values": [[1.0, 0.0, 0.0]], "source_step": 4, "source_time_seconds": 0.0
        }));
        assert!(!payloads_equal_except_observation_frame(&stored, &extra_member));
        assert!(!payloads_equal_except_observation_frame(&extra_member, &stored));
    }
}
