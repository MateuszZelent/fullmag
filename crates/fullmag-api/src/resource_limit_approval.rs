//! Durable, attempt-bound approvals for resource limit warnings.
use crate::resource_limits::{
    LimitEnforcement, LimitWarning, LimitsPolicy, PolicyError, WorkspaceLimitChange, POLICY_KEY,
};
use anyhow::{bail, Context};
use fullmag_application::{
    AttemptId, ClaimIdentity, LeaseToken, OwnershipEpoch, RunId, TaskClaim, TaskId,
};
use fullmag_session::SessionStore;
use fullmag_workspace::{Workspace, WorkspaceError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use utoipa::ToSchema;

const LEDGER_SCHEMA_VERSION: u8 = 1;
const MAX_WARNINGS: usize = 64;
const MAX_SAFE_JSON_REVISION: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitApprovalPhase {
    Preflight,
    Publication,
}

impl LimitApprovalPhase {
    fn key(self) -> &'static str {
        match self {
            Self::Preflight => "preflight",
            Self::Publication => "publication",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitApprovalStatus {
    AwaitingLimitConfirmation,
    Warning,
    Approved,
    Cancelled,
}

/// The public, lease-free view of one approval gate.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LimitApprovalResource {
    pub id: String,
    pub revision: u64,
    pub phase: LimitApprovalPhase,
    pub status: LimitApprovalStatus,
    pub warnings: Vec<LimitWarning>,
    pub policy_revision: u64,
    #[schema(required = true, nullable = true)]
    pub result_preserved: Option<bool>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitDecisionAction {
    ContinueOnce,
    RaiseAndContinue,
    Cancel,
}

/// Exact private owner binding. This is persisted, but never serialized into the public resource.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LimitApprovalBinding {
    pub session_id: String,
    pub claim: ClaimIdentity,
    pub phase: LimitApprovalPhase,
    pub generation_id: Option<String>,
}

impl fmt::Debug for LimitApprovalBinding {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("LimitApprovalBinding")
            .field("session_id", &self.session_id)
            .field("run_id", &self.claim.run_id)
            .field("task_id", &self.claim.task_id)
            .field("attempt_id", &self.claim.attempt_id)
            .field("ownership_epoch", &self.claim.ownership_epoch)
            .field("lease_token", &"[REDACTED]")
            .field("phase", &self.phase)
            .field("generation_id", &self.generation_id)
            .finish()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LimitApprovalRequest {
    pub session_id: String,
    pub claim: ClaimIdentity,
    pub phase: LimitApprovalPhase,
    pub generation_id: Option<String>,
    pub policy_revision: u64,
    pub warnings: Vec<LimitWarning>,
    pub result_preserved: Option<bool>,
}

/// Verified decision returned to the caller for runtime application.
/// `binding` contains the exact private owner, including its lease token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LimitApprovalDecision {
    pub resource: LimitApprovalResource,
    pub action: LimitDecisionAction,
    pub binding: LimitApprovalBinding,
    pub policy_revision: u64,
    pub policy_changes: Vec<WorkspaceLimitChange>,
}

#[derive(Debug)]
pub(crate) enum LimitApprovalError {
    Invalid(String),
    NotFound,
    ScopeMismatch,
    StaleRevision,
    DecisionConflict,
    InformationalOnly,
    HardBlock,
    RaiseUnavailable,
    PolicyRevisionChanged,
    Database(WorkspaceError),
    Policy(PolicyError),
}

impl fmt::Display for LimitApprovalError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => out.write_str(message),
            Self::NotFound => {
                out.write_str("limit approval was not found for this session and run")
            }
            Self::ScopeMismatch => {
                out.write_str("limit approval does not match the current owner and phase")
            }
            Self::StaleRevision => out.write_str("limit approval revision has changed"),
            Self::DecisionConflict => {
                out.write_str("limit approval already has a different decision")
            }
            Self::InformationalOnly => {
                out.write_str("informational limit warnings do not accept a decision")
            }
            Self::HardBlock => out.write_str("hard-blocked limits cannot continue once"),
            Self::RaiseUnavailable => {
                out.write_str("limit warning has no unambiguous policy recommendation")
            }
            Self::PolicyRevisionChanged => {
                out.write_str("workspace limit policy changed; reevaluate the warning")
            }
            Self::Database(error) => error.fmt(out),
            Self::Policy(error) => error.fmt(out),
        }
    }
}

impl std::error::Error for LimitApprovalError {}

impl From<WorkspaceError> for LimitApprovalError {
    fn from(error: WorkspaceError) -> Self {
        Self::Database(error)
    }
}

impl From<PolicyError> for LimitApprovalError {
    fn from(error: PolicyError) -> Self {
        match error {
            PolicyError::StaleRevision => Self::PolicyRevisionChanged,
            other => Self::Policy(other),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ApprovalLedger {
    schema_version: u8,
    records: BTreeMap<String, StoredApproval>,
}

impl Default for ApprovalLedger {
    fn default() -> Self {
        Self {
            schema_version: LEDGER_SCHEMA_VERSION,
            records: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredApproval {
    binding: LimitApprovalBinding,
    request_identity: ApprovalRequestIdentity,
    resource: LimitApprovalResource,
    action: Option<LimitDecisionAction>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ApprovalRequestIdentity {
    policy_revision: u64,
    result_preserved: Option<bool>,
    warnings: Vec<WarningIdentity>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct WarningIdentity {
    limit_id: crate::resource_limits::LimitId,
    enforcement_mode: LimitEnforcement,
    required_value: u64,
    threshold_value: u64,
    setting_value: Option<u64>,
}

#[derive(Clone, Debug)]
struct DecisionPlan {
    decision: LimitApprovalDecision,
    changed: bool,
}

/// Re-evaluate the current policy while this exact task waits for a decision.
pub(crate) fn wait_for_worker_limit_approval(
    store: &SessionStore,
    claim: &TaskClaim,
    session_id: &str,
    interrupted: Option<&AtomicBool>,
    evaluate: impl Fn(&LimitsPolicy) -> anyhow::Result<Vec<LimitWarning>>,
) -> anyhow::Result<bool> {
    let path = workspace_limit_database(store)?;
    let binding = LimitApprovalBinding {
        session_id: session_id.to_owned(),
        claim: claim.identity(),
        phase: LimitApprovalPhase::Preflight,
        generation_id: None,
    };
    let mut last_warning_id = None;
    loop {
        if interrupted.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Ok(false);
        }

        let policy = LimitsPolicy::load(&path)?;
        let warnings = evaluate(&policy)?;
        if warnings.is_empty() {
            match close_cleared_preflight(&path, &binding, policy.revision)? {
                ClearedPreflight::Proceed => return Ok(true),
                ClearedPreflight::Cancelled => return cancel_worker_preflight(store, claim),
                ClearedPreflight::PolicyChanged => continue,
            }
        }

        let approval = record_or_reuse_limit_approval(
            &path,
            LimitApprovalRequest {
                session_id: session_id.to_owned(),
                claim: claim.identity(),
                phase: LimitApprovalPhase::Preflight,
                generation_id: None,
                policy_revision: policy.revision,
                warnings,
                result_preserved: None,
            },
        )?;
        if last_warning_id.as_deref() != Some(approval.id.as_str()) {
            emit_limit_warnings(&approval.warnings);
            eprintln!(
                "WARN preflight limit approval id={}. Review it in Control Room or adjust the workspace limit policy.",
                approval.id,
            );
            last_warning_id = Some(approval.id);
        }
        match approval.status {
            LimitApprovalStatus::Approved | LimitApprovalStatus::Warning => return Ok(true),
            LimitApprovalStatus::Cancelled => return cancel_worker_preflight(store, claim),
            LimitApprovalStatus::AwaitingLimitConfirmation => {
                // A direct invocation has no control loop to relay a Stop.
                if interrupted.is_none() {
                    bail!("worker preflight is awaiting limit confirmation");
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        }
    }
}

fn cancel_worker_preflight(store: &SessionStore, claim: &TaskClaim) -> anyhow::Result<bool> {
    let current = fullmag_runtime_control::load_current_task_claim(
        store,
        &claim.run_id,
        claim.task_id.as_str(),
    )?;
    if !claim.is_same_or_renewed_by(&current) {
        bail!("limit approval cancellation belongs to another task claim");
    }
    fullmag_runtime_control::request_accepted_task_stop(
        store,
        &claim.run_id,
        claim.task_id.as_str(),
        "resource_budget_declined",
    )?;
    Ok(false)
}

#[derive(Debug, PartialEq, Eq)]
enum ClearedPreflight {
    Proceed,
    Cancelled,
    PolicyChanged,
}

fn close_cleared_preflight(
    path: &Path,
    binding: &LimitApprovalBinding,
    policy_revision: u64,
) -> Result<ClearedPreflight, LimitApprovalError> {
    let run_id = &binding.claim.run_id;
    let key = approval_key(run_id);
    let slot = slot_key(binding);
    let workspace = Workspace::open(path)?.0;
    let ledger = decode_ledger(workspace.get_kv(&key)?, run_id)?;
    let status = |ledger: &ApprovalLedger| {
        ledger
            .records
            .get(&slot)
            .filter(|record| &record.binding == binding)
            .map(|record| record.resource.status)
    };
    match status(&ledger) {
        Some(LimitApprovalStatus::Cancelled) => Ok(ClearedPreflight::Cancelled),
        Some(LimitApprovalStatus::AwaitingLimitConfirmation) => {
            // Close the pending decision and start under the same policy revision,
            // or honor the cancellation persisted before this transaction.
            Ok(
                workspace.update_kv_pair(&key, POLICY_KEY, |stored, policy| {
                    let mut ledger = decode_ledger(stored, run_id)?;
                    let latest = status(&ledger);
                    if latest == Some(LimitApprovalStatus::Cancelled) {
                        return Ok((None, None, ClearedPreflight::Cancelled));
                    }
                    if LimitsPolicy::decode(policy)?.revision != policy_revision {
                        return Ok((None, None, ClearedPreflight::PolicyChanged));
                    }
                    let replacement =
                        if latest == Some(LimitApprovalStatus::AwaitingLimitConfirmation) {
                            ledger.records.remove(&slot);
                            Some(serde_json::to_value(&ledger)?)
                        } else {
                            None
                        };
                    Ok((replacement, None, ClearedPreflight::Proceed))
                })?,
            )
        }
        _ => Ok(ClearedPreflight::Proceed),
    }
}

pub(crate) fn validate_preflight_claim_readonly(
    store: &SessionStore,
    transaction: &fullmag_session::ReadTransaction,
    claim: &ClaimIdentity,
) -> anyhow::Result<()> {
    let active = fullmag_runtime_control::load_current_task_claim_readonly(
        store,
        &claim.run_id,
        claim.task_id.as_str(),
        transaction,
    )?;
    if !claim.matches_claim(&active) {
        bail!("this preflight belongs to an earlier worker attempt");
    }
    Ok(())
}

pub(crate) fn emit_limit_warnings(warnings: &[LimitWarning]) {
    for warning in warnings {
        eprintln!(
            "WARN Fullmag limit {}: required={}, threshold={}, available={:?}, unit={:?}. Settings > Limits & Budgets.",
            warning.label, warning.required_value, warning.threshold_value,
            warning.available_value, warning.unit,
        );
    }
}

pub(crate) fn workspace_limit_database(_store: &SessionStore) -> anyhow::Result<PathBuf> {
    #[cfg(test)]
    {
        let root = _store.root();
        let mut database_name = root
            .file_name()
            .context("test session store must have a directory name")?
            .to_os_string();
        database_name.push(".workspace-limit-test.db");
        return Ok(root.with_file_name(database_name));
    }
    #[cfg(not(test))]
    return fullmag_workspace::default_database_path()
        .context("resolve workspace limit settings for worker");
}

pub(crate) fn record_or_reuse_limit_approval(
    path: &Path,
    request: LimitApprovalRequest,
) -> Result<LimitApprovalResource, LimitApprovalError> {
    validate_request(&request)?;
    let binding = LimitApprovalBinding {
        session_id: request.session_id,
        claim: request.claim,
        phase: request.phase,
        generation_id: request.generation_id,
    };
    validate_binding(&binding)?;

    let run_id = binding.claim.run_id.clone();
    let key = approval_key(&run_id);
    let slot = slot_key(&binding);
    let request_identity = request_identity(
        request.policy_revision,
        request.result_preserved,
        &request.warnings,
    );
    let resource = Workspace::open(path)?.0.update_kv(&key, |stored| {
        let mut ledger = decode_ledger(stored, &run_id)?;
        let resource = match ledger.records.get(&slot) {
            Some(existing)
                if existing.binding == binding
                    && (existing.request_identity == request_identity
                        || binding.phase == LimitApprovalPhase::Publication
                        || existing.resource.status == LimitApprovalStatus::Cancelled) =>
            {
                existing.resource.clone()
            }
            _ => {
                let resource = LimitApprovalResource {
                    id: format!("approval-{}", uuid::Uuid::new_v4().simple()),
                    revision: 1,
                    phase: binding.phase,
                    status: initial_status(&request.warnings),
                    warnings: request.warnings.clone(),
                    policy_revision: request.policy_revision,
                    result_preserved: request.result_preserved,
                };
                ledger.records.insert(
                    slot.clone(),
                    StoredApproval {
                        binding: binding.clone(),
                        request_identity: request_identity.clone(),
                        resource: resource.clone(),
                        action: None,
                    },
                );
                return Ok((Some(serde_json::to_value(&ledger)?), resource));
            }
        };
        Ok((None, resource))
    })?;
    Ok(resource)
}

/// List approvals for one selected live session and run. The records include
/// older attempts in that run, but their private bindings still fence decisions.
pub(crate) fn list_limit_approvals(
    path: &Path,
    session_id: &str,
    run_id: &RunId,
) -> Result<Vec<LimitApprovalResource>, LimitApprovalError> {
    validate_session_id(session_id)?;
    let (workspace, _) = Workspace::open(path)?;
    let ledger = decode_ledger(workspace.get_kv(&approval_key(run_id))?, run_id)?;
    Ok(ledger
        .records
        .values()
        .filter(|record| record.binding.session_id == session_id)
        .map(|record| record.resource.clone())
        .collect())
}

/// Process-local projection of an active preflight resource-limit confirmation
/// gate pinned to one attempt (published by `live_accepted_projection` and
/// cleared immediately on `post_limit_decision` so MCP reads remain inert).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ActiveLimitApprovalState {
    pub approval_id: String,
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub phase: LimitApprovalPhase,
    pub status: LimitApprovalStatus,
    pub revision: u64,
}

/// Read-only lookup of an active preflight limit confirmation pinned to one
/// exact `(session_id, run_id, task_id, attempt_id, ownership_epoch)` for
/// background projection into session memory (R13).
///
/// Strictly returns `Ok(None)` when the workspace SQLite database does not
/// already exist on disk (never auto-creates or repairs SQLite).
#[allow(dead_code)]
pub(crate) fn find_active_preflight_limit_approval_at(
    path: &Path,
    session_id: &str,
    run_id: &RunId,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
) -> Result<Option<ActiveLimitApprovalState>, LimitApprovalError> {
    if !path.is_file() {
        return Ok(None);
    }
    validate_session_id(session_id)?;
    let (workspace, _) = Workspace::open(path)?;
    let policy = LimitsPolicy::load(path)?;
    let ledger = decode_ledger(workspace.get_kv(&approval_key(run_id))?, run_id)?;
    Ok(ledger.records.values().find_map(|record| {
        let matches = record.binding.session_id == session_id
            && record.binding.phase == LimitApprovalPhase::Preflight
            && record.binding.claim.run_id == *run_id
            && record.binding.claim.task_id.as_str() == task_id
            && record.binding.claim.attempt_id.as_str() == attempt_id
            && record.binding.claim.ownership_epoch.value() == ownership_epoch
            && record.resource.policy_revision == policy.revision
            && record.resource.status == LimitApprovalStatus::AwaitingLimitConfirmation;
        matches.then(|| ActiveLimitApprovalState {
            approval_id: record.resource.id.clone(),
            run_id: run_id.as_str().to_owned(),
            task_id: task_id.to_owned(),
            attempt_id: attempt_id.to_owned(),
            ownership_epoch,
            phase: record.resource.phase,
            status: record.resource.status,
            revision: record.resource.revision,
        })
    }))
}

/// Resolve the workspace limit database (honoring an optional test override)
/// and look up any active preflight limit confirmation without creating the DB.
#[allow(dead_code)]
pub(crate) fn find_active_preflight_limit_approval_for_store(
    store: &SessionStore,
    db_override: Option<&Path>,
    session_id: &str,
    run_id: &RunId,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
) -> Result<Option<ActiveLimitApprovalState>, LimitApprovalError> {
    let owned_path;
    let path = match db_override {
        Some(override_path) => override_path,
        None => {
            owned_path = workspace_limit_database(store)
                .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
            owned_path.as_path()
        }
    };
    find_active_preflight_limit_approval_at(
        path,
        session_id,
        run_id,
        task_id,
        attempt_id,
        ownership_epoch,
    )
}

/// Resolve a public ID to its exact private binding after the caller has
/// selected the current session and run. Routes must revalidate this binding
/// against SessionStore before applying a decision.
pub(crate) fn find_limit_approval_binding(
    path: &Path,
    session_id: &str,
    run_id: &RunId,
    id: &str,
) -> Result<LimitApprovalBinding, LimitApprovalError> {
    validate_session_id(session_id)?;
    let (workspace, _) = Workspace::open(path)?;
    let ledger = decode_ledger(workspace.get_kv(&approval_key(run_id))?, run_id)?;
    let mut matching = ledger
        .records
        .values()
        .filter(|record| record.resource.id == id);
    let Some(record) = matching.next() else {
        return Err(LimitApprovalError::NotFound);
    };
    if matching.next().is_some() {
        return Err(LimitApprovalError::Invalid(
            "duplicate limit approval ID in workspace state".into(),
        ));
    }
    if record.binding.session_id != session_id {
        return Err(LimitApprovalError::NotFound);
    }
    Ok(record.binding.clone())
}

pub(crate) fn decide_limit_approval(
    path: &Path,
    binding: &LimitApprovalBinding,
    id: &str,
    expected_revision: u64,
    action: LimitDecisionAction,
) -> Result<LimitApprovalDecision, LimitApprovalError> {
    validate_binding(binding)?;
    let run_id = binding.claim.run_id.clone();
    let approval_key = approval_key(&run_id);
    let (workspace, _) = Workspace::open(path)?;
    let result =
        workspace.update_kv_pair(&approval_key, POLICY_KEY, |approval_value, policy_value| {
            let mut ledger = decode_ledger(approval_value, &run_id)?;
            let plan = match prepare_decision(&mut ledger, binding, id, expected_revision, action) {
                Ok(plan) => plan,
                Err(error) => return Ok((None, None, Err(error))),
            };
            if !plan.changed {
                return Ok((None, None, Ok(plan.decision)));
            }
            let policy_revision = plan.decision.policy_revision;
            let policy_replacement = if action == LimitDecisionAction::RaiseAndContinue {
                match LimitsPolicy::patch_stored(
                    policy_value,
                    policy_revision,
                    &plan.decision.policy_changes,
                ) {
                    Ok((replacement, _)) => replacement,
                    Err(PolicyError::StaleRevision) => {
                        return Ok((None, None, Err(LimitApprovalError::PolicyRevisionChanged)));
                    }
                    Err(error) => return Ok((None, None, Err(LimitApprovalError::Policy(error)))),
                }
            } else {
                if binding.phase == LimitApprovalPhase::Preflight
                    && LimitsPolicy::decode(policy_value)?.revision != policy_revision
                {
                    return Ok((None, None, Err(LimitApprovalError::PolicyRevisionChanged)));
                }
                None
            };
            Ok((
                Some(serde_json::to_value(&ledger)?),
                policy_replacement,
                Ok(plan.decision),
            ))
        })?;
    result
}

fn prepare_decision(
    ledger: &mut ApprovalLedger,
    binding: &LimitApprovalBinding,
    id: &str,
    expected_revision: u64,
    action: LimitDecisionAction,
) -> Result<DecisionPlan, LimitApprovalError> {
    let Some(slot) = ledger
        .records
        .iter()
        .find_map(|(slot, record)| (record.resource.id == id).then(|| slot.clone()))
    else {
        return Err(LimitApprovalError::NotFound);
    };
    let record = ledger
        .records
        .get_mut(&slot)
        .expect("located approval slot");
    if &record.binding != binding {
        return Err(LimitApprovalError::ScopeMismatch);
    }
    if record.resource.status == LimitApprovalStatus::Warning {
        return Err(LimitApprovalError::InformationalOnly);
    }
    if record.resource.status != LimitApprovalStatus::AwaitingLimitConfirmation {
        let terminal_status_matches = match (record.resource.status, action) {
            (
                LimitApprovalStatus::Approved,
                LimitDecisionAction::ContinueOnce | LimitDecisionAction::RaiseAndContinue,
            ) => true,
            (LimitApprovalStatus::Cancelled, LimitDecisionAction::Cancel) => true,
            _ => false,
        };
        let idempotent_resend = terminal_status_matches
            && record.action == Some(action)
            && (expected_revision == record.resource.revision
                || expected_revision.checked_add(1) == Some(record.resource.revision));
        if idempotent_resend {
            return Ok(DecisionPlan {
                decision: decision_from_record(record, action)?,
                changed: false,
            });
        }
        if expected_revision != record.resource.revision
            && expected_revision.checked_add(1) != Some(record.resource.revision)
        {
            return Err(LimitApprovalError::StaleRevision);
        }
        return Err(LimitApprovalError::DecisionConflict);
    }
    if record.resource.revision != expected_revision {
        return Err(LimitApprovalError::StaleRevision);
    }
    if action == LimitDecisionAction::ContinueOnce
        && binding.phase == LimitApprovalPhase::Preflight
        && record
            .resource
            .warnings
            .iter()
            .any(|warning| warning.enforcement_mode == LimitEnforcement::HardBlock)
    {
        return Err(LimitApprovalError::HardBlock);
    }

    let policy_changes = if action == LimitDecisionAction::RaiseAndContinue {
        recommendation_changes(&record.resource.warnings)?
    } else {
        Vec::new()
    };
    let next_revision = record
        .resource
        .revision
        .checked_add(1)
        .filter(|revision| *revision <= MAX_SAFE_JSON_REVISION)
        .ok_or_else(|| LimitApprovalError::Invalid("limit approval revision exhausted".into()))?;
    record.resource.revision = next_revision;
    record.resource.status = match action {
        LimitDecisionAction::Cancel => LimitApprovalStatus::Cancelled,
        LimitDecisionAction::ContinueOnce | LimitDecisionAction::RaiseAndContinue => {
            LimitApprovalStatus::Approved
        }
    };
    record.action = Some(action);
    Ok(DecisionPlan {
        decision: LimitApprovalDecision {
            resource: record.resource.clone(),
            action,
            binding: record.binding.clone(),
            policy_revision: record.resource.policy_revision,
            policy_changes,
        },
        changed: true,
    })
}

fn decision_from_record(
    record: &StoredApproval,
    action: LimitDecisionAction,
) -> Result<LimitApprovalDecision, LimitApprovalError> {
    let policy_changes = if action == LimitDecisionAction::RaiseAndContinue {
        recommendation_changes(&record.resource.warnings)?
    } else {
        Vec::new()
    };
    Ok(LimitApprovalDecision {
        resource: record.resource.clone(),
        action,
        binding: record.binding.clone(),
        policy_revision: record.resource.policy_revision,
        policy_changes,
    })
}

fn recommendation_changes(
    warnings: &[LimitWarning],
) -> Result<Vec<WorkspaceLimitChange>, LimitApprovalError> {
    let mut recommendations = BTreeMap::new();
    for warning in warnings {
        let Some(value) = warning.setting_value else {
            return Err(LimitApprovalError::RaiseUnavailable);
        };
        let recommendation = (value, warning.enforcement_mode);
        if recommendations
            .insert(warning.limit_id, recommendation)
            .is_some_and(|previous| previous != recommendation)
        {
            return Err(LimitApprovalError::RaiseUnavailable);
        }
    }
    Ok(recommendations
        .into_iter()
        .map(
            |(id, (value, enforcement_mode))| WorkspaceLimitChange::Set {
                id,
                value: Some(value),
                enforcement_mode,
            },
        )
        .collect())
}

fn initial_status(warnings: &[LimitWarning]) -> LimitApprovalStatus {
    if warnings.iter().any(|warning| {
        matches!(
            warning.enforcement_mode,
            LimitEnforcement::WarnAndAsk | LimitEnforcement::HardBlock
        )
    }) {
        LimitApprovalStatus::AwaitingLimitConfirmation
    } else {
        LimitApprovalStatus::Warning
    }
}

fn request_identity(
    policy_revision: u64,
    result_preserved: Option<bool>,
    warnings: &[LimitWarning],
) -> ApprovalRequestIdentity {
    let mut warnings = warnings
        .iter()
        .map(|warning| WarningIdentity {
            limit_id: warning.limit_id,
            enforcement_mode: warning.enforcement_mode,
            required_value: warning.required_value,
            threshold_value: warning.threshold_value,
            // Disk reserve recommendations track instantaneous free space.
            // Keep the first proposed value in the resource for user consent,
            // while ignoring later statvfs-driven changes in this identity.
            setting_value: (warning.limit_id
                != crate::resource_limits::LimitId::DiskFreeReserveBytes)
                .then_some(warning.setting_value)
                .flatten(),
        })
        .collect::<Vec<_>>();
    warnings.sort_by_key(|warning| {
        (
            warning.limit_id,
            warning.required_value,
            warning.threshold_value,
            warning.setting_value,
            enforcement_rank(warning.enforcement_mode),
        )
    });
    ApprovalRequestIdentity {
        policy_revision,
        result_preserved,
        warnings,
    }
}

fn enforcement_rank(mode: LimitEnforcement) -> u8 {
    match mode {
        LimitEnforcement::WarnAndAsk => 0,
        LimitEnforcement::HardBlock => 1,
        LimitEnforcement::AllowWithWarning => 2,
    }
}

fn validate_request(request: &LimitApprovalRequest) -> Result<(), LimitApprovalError> {
    if request.warnings.is_empty() || request.warnings.len() > MAX_WARNINGS {
        return Err(LimitApprovalError::Invalid(format!(
            "supply between one and {MAX_WARNINGS} limit warnings"
        )));
    }
    if request.policy_revision > MAX_SAFE_JSON_REVISION {
        return Err(LimitApprovalError::Invalid(
            "workspace limit policy revision is out of range".into(),
        ));
    }
    Ok(())
}

fn validate_binding(binding: &LimitApprovalBinding) -> Result<(), LimitApprovalError> {
    validate_session_id(&binding.session_id)?;
    RunId::parse(binding.claim.run_id.as_str().to_string())
        .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
    TaskId::parse(binding.claim.task_id.as_str().to_string())
        .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
    AttemptId::parse(binding.claim.attempt_id.as_str().to_string())
        .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
    OwnershipEpoch::new(binding.claim.ownership_epoch.value())
        .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
    LeaseToken::parse(binding.claim.lease_token.as_str().to_string())
        .map_err(|error| LimitApprovalError::Invalid(error.to_string()))?;
    match (binding.phase, binding.generation_id.as_deref()) {
        (LimitApprovalPhase::Preflight, None) => {}
        (LimitApprovalPhase::Publication, Some(generation_id))
            if valid_generation_id(generation_id) => {}
        (LimitApprovalPhase::Preflight, Some(_)) => {
            return Err(LimitApprovalError::Invalid(
                "preflight approval cannot bind a generation".into(),
            ));
        }
        (LimitApprovalPhase::Publication, None) => {
            return Err(LimitApprovalError::Invalid(
                "publication approval requires a generation ID".into(),
            ));
        }
        (LimitApprovalPhase::Publication, Some(_)) => {
            return Err(LimitApprovalError::Invalid(
                "publication generation ID is invalid".into(),
            ));
        }
    }
    Ok(())
}

fn validate_session_id(session_id: &str) -> Result<(), LimitApprovalError> {
    fullmag_session::repository_path::validate_store_id(session_id)
        .map_err(|error| LimitApprovalError::Invalid(format!("invalid session ID: {error}")))
}

fn valid_generation_id(generation_id: &str) -> bool {
    !generation_id.is_empty()
        && generation_id.len() <= 512
        && generation_id.trim() == generation_id
        && !generation_id.chars().any(char::is_control)
}

fn slot_key(binding: &LimitApprovalBinding) -> String {
    format!(
        "{}|{}|{}",
        binding.claim.task_id.as_str(),
        binding.claim.attempt_id.as_str(),
        binding.phase.key()
    )
}

fn approval_key(run_id: &RunId) -> String {
    format!("workspace.limit_approvals.v1:{}", run_id.as_str())
}

fn decode_ledger(stored: Option<Value>, run_id: &RunId) -> Result<ApprovalLedger, WorkspaceError> {
    let Some(stored) = stored else {
        return Ok(ApprovalLedger::default());
    };
    let ledger: ApprovalLedger = serde_json::from_value(stored)?;
    if ledger.schema_version != LEDGER_SCHEMA_VERSION {
        return Err(WorkspaceError::Invalid(format!(
            "unsupported limit approval ledger version {}",
            ledger.schema_version
        )));
    }
    for (slot, record) in &ledger.records {
        if &record.binding.claim.run_id != run_id
            || slot != &slot_key(&record.binding)
            || record.resource.phase != record.binding.phase
            || record.resource.id.is_empty()
            || record.resource.revision == 0
            || record.resource.policy_revision != record.request_identity.policy_revision
            || record.resource.policy_revision > MAX_SAFE_JSON_REVISION
            || record.resource.warnings.is_empty()
            || record.resource.warnings.len() > MAX_WARNINGS
            || record.request_identity
                != request_identity(
                    record.resource.policy_revision,
                    record.resource.result_preserved,
                    &record.resource.warnings,
                )
        {
            return Err(WorkspaceError::Invalid(
                "limit approval ledger binding is inconsistent".into(),
            ));
        }
        validate_binding(&record.binding)
            .map_err(|error| WorkspaceError::Invalid(error.to_string()))?;
        match record.resource.status {
            LimitApprovalStatus::Approved
                if !matches!(
                    record.action,
                    Some(LimitDecisionAction::ContinueOnce | LimitDecisionAction::RaiseAndContinue)
                ) =>
            {
                return Err(WorkspaceError::Invalid(
                    "approved limit record has no decision".into(),
                ));
            }
            LimitApprovalStatus::Cancelled
                if record.action != Some(LimitDecisionAction::Cancel) =>
            {
                return Err(WorkspaceError::Invalid(
                    "cancelled limit record has an inconsistent decision".into(),
                ));
            }
            LimitApprovalStatus::AwaitingLimitConfirmation | LimitApprovalStatus::Warning
                if record.action.is_some() =>
            {
                return Err(WorkspaceError::Invalid(
                    "pending limit record already has a decision".into(),
                ));
            }
            LimitApprovalStatus::AwaitingLimitConfirmation
                if !record.resource.warnings.iter().any(|warning| {
                    matches!(
                        warning.enforcement_mode,
                        LimitEnforcement::WarnAndAsk | LimitEnforcement::HardBlock
                    )
                }) =>
            {
                return Err(WorkspaceError::Invalid(
                    "waiting limit record has no confirmation warning".into(),
                ));
            }
            LimitApprovalStatus::Warning
                if record.resource.warnings.iter().any(|warning| {
                    warning.enforcement_mode != LimitEnforcement::AllowWithWarning
                }) =>
            {
                return Err(WorkspaceError::Invalid(
                    "informational limit record has a blocking warning".into(),
                ));
            }
            _ => {}
        }
    }
    Ok(ledger)
}

#[cfg(test)]
#[path = "resource_limit_approval_tests.rs"]
mod tests;
