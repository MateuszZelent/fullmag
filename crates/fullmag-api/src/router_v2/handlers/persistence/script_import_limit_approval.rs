//! Request-specific, one-time consent for workspace import budget warnings.
//!
//! Unlike simulation approvals, these records are bound to an exact operation
//! and content identity, then consumed by the request that performs it.

use crate::error::ApiError;
use crate::resource_limits::{LimitEnforcement, LimitWarning, LimitsPolicy, POLICY_KEY};
use crate::schemas::projects::{
    ProjectFromScriptLimitConsent, ProjectFromScriptLimitConsentAction,
    ProjectFromScriptLimitGateResource,
};
use fullmag_workspace::{Workspace, WorkspaceError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const LEDGER_KEY: &str = "persistence.import_limit_approvals.v1";
const LEDGER_SCHEMA_VERSION: u8 = 1;
const MAX_ACTIVE_APPROVALS: usize = 256;
const APPROVAL_TTL_SECONDS: i64 = 15 * 60;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct ImportApprovalLedger {
    schema_version: u8,
    approvals: BTreeMap<String, StoredImportApproval>,
}

impl Default for ImportApprovalLedger {
    fn default() -> Self {
        Self {
            schema_version: LEDGER_SCHEMA_VERSION,
            approvals: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredImportApproval {
    policy_revision: u64,
    policy_snapshot: LimitsPolicy,
    content_sha256: String,
    warnings: Vec<LimitWarning>,
    created_at_unix_seconds: i64,
    consumed: bool,
}

#[derive(Debug)]
pub(crate) enum ImportApprovalError {
    Invalid(String),
    NotFound,
    AlreadyConsumed,
    Stale,
    Capacity,
    Database(WorkspaceError),
}

impl fmt::Display for ImportApprovalError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => out.write_str(message),
            Self::NotFound => out.write_str("import consent was not found or has expired"),
            Self::AlreadyConsumed => out.write_str("import consent has already been used"),
            Self::Stale => {
                out.write_str("import inputs or workspace limits changed; review the new preflight")
            }
            Self::Capacity => out.write_str("too many pending import confirmations"),
            Self::Database(error) => fmt::Display::fmt(error, out),
        }
    }
}

impl std::error::Error for ImportApprovalError {}

impl From<WorkspaceError> for ImportApprovalError {
    fn from(error: WorkspaceError) -> Self {
        Self::Database(error)
    }
}

/// Shared budget gate for operations that import a script or file payload.
/// The caller binds `content_sha256` to its operation identity before passing it
/// here. A returned gate is sent as the endpoint's typed HTTP 409 response.
pub(crate) fn check_import_limits(
    path: &Path,
    content_sha256: &str,
    warnings: &[LimitWarning],
    policy: &LimitsPolicy,
    consent: Option<ProjectFromScriptLimitConsent>,
) -> Result<Option<ProjectFromScriptLimitGateResource>, ApiError> {
    let hard_blocked = warnings
        .iter()
        .any(|warning| warning.enforcement_mode == LimitEnforcement::HardBlock);
    if warnings.iter().any(|warning| {
        warning.enforcement_mode == LimitEnforcement::HardBlock && warning.setting_value.is_none()
    }) {
        return Ok(Some(ProjectFromScriptLimitGateResource {
            code: "import_limit_hard_block".into(),
            message:
                "A hard import limit blocks this request; no safe threshold increase is available."
                    .into(),
            approval_id: None,
            policy_revision: policy.revision,
            content_sha256: content_sha256.to_string(),
            warnings: warnings.to_vec(),
        }));
    }

    let asks_for_consent = warnings.iter().any(|warning| {
        matches!(
            warning.enforcement_mode,
            LimitEnforcement::WarnAndAsk | LimitEnforcement::HardBlock
        )
    });
    if let Some(consent) = consent {
        if !asks_for_consent
            && matches!(
                consent.action,
                ProjectFromScriptLimitConsentAction::ContinueOnce
            )
        {
            return Err(ApiError::conflict_with_code(
                "import_limit_consent_stale",
                "the request no longer matches the warning that was approved; start it again",
            ));
        }
        consume_import_approval(
            path,
            &consent.approval_id,
            consent.expected_policy_revision,
            consent.action,
            policy,
            content_sha256,
            warnings,
        )
        .map_err(map_import_approval_error)?;
    } else if asks_for_consent {
        let approval_id = create_import_approval(path, policy, content_sha256, warnings)
            .map_err(map_import_approval_error)?;
        return Ok(Some(ProjectFromScriptLimitGateResource {
            code: "import_limit_confirmation_required".into(),
            message: if hard_blocked {
                "A hard workspace threshold blocks this request. Raise the exact import budget or cancel.".into()
            } else {
                "This request exceeds a workspace threshold. Continue once, raise the exact budget, or cancel.".into()
            },
            approval_id: Some(approval_id),
            policy_revision: policy.revision,
            content_sha256: content_sha256.to_string(),
            warnings: warnings.to_vec(),
        }));
    }

    for warning in warnings
        .iter()
        .filter(|warning| warning.enforcement_mode == LimitEnforcement::AllowWithWarning)
    {
        eprintln!(
            "WARN Fullmag import limit {}: required={}, threshold={}, unit={:?}.",
            warning.label, warning.required_value, warning.threshold_value, warning.unit,
        );
    }
    Ok(None)
}

fn map_import_approval_error(error: ImportApprovalError) -> ApiError {
    match &error {
        ImportApprovalError::Stale => {
            ApiError::conflict_with_code("import_limit_consent_stale", error.to_string())
        }
        ImportApprovalError::NotFound | ImportApprovalError::AlreadyConsumed => {
            ApiError::conflict_with_code("import_limit_consent_stale", error.to_string())
        }
        ImportApprovalError::Invalid(message) => ApiError::bad_request(message.clone()),
        ImportApprovalError::Capacity => ApiError::too_many_requests_with_code(
            "import_limit_approval_capacity",
            error.to_string(),
        ),
        ImportApprovalError::Database(_) => ApiError::internal(error.to_string()),
    }
}

/// Store a bounded, expiring challenge only if the workspace policy has not
/// changed since the caller measured the import.
pub(crate) fn create_import_approval(
    path: &Path,
    policy: &LimitsPolicy,
    content_sha256: &str,
    warnings: &[LimitWarning],
) -> Result<String, ImportApprovalError> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mut warnings = warnings.to_vec();
    sort_warnings(&mut warnings);
    let approval = StoredImportApproval {
        policy_revision: policy.revision,
        policy_snapshot: policy.clone(),
        content_sha256: content_sha256.to_string(),
        warnings,
        created_at_unix_seconds: now_unix_seconds(),
        consumed: false,
    };
    let workspace = Workspace::open(path)?.0;
    let result =
        workspace.update_kv_pair(LEDGER_KEY, POLICY_KEY, |ledger_value, policy_value| {
            let current_revision = stored_policy_revision(policy_value)?;
            if current_revision != policy.revision {
                return Ok((None, None, Err(ImportApprovalError::Stale)));
            }
            let mut ledger = decode_ledger(ledger_value)?;
            prune_expired(&mut ledger, approval.created_at_unix_seconds);
            if ledger.approvals.len() >= MAX_ACTIVE_APPROVALS {
                return Ok((None, None, Err(ImportApprovalError::Capacity)));
            }
            ledger.approvals.insert(id.clone(), approval.clone());
            Ok((
                Some(serde_json::to_value(&ledger).map_err(WorkspaceError::from)?),
                None,
                Ok(id.clone()),
            ))
        })?;
    result
}

/// Atomically consume consent after re-capturing the script and dependencies.
/// `RaiseAndContinue` accepts only the exact recommended threshold values;
/// it cannot turn a request-specific acknowledgement into a broader override.
pub(crate) fn consume_import_approval(
    path: &Path,
    id: &str,
    expected_policy_revision: u64,
    action: ProjectFromScriptLimitConsentAction,
    policy: &LimitsPolicy,
    content_sha256: &str,
    current_warnings: &[LimitWarning],
) -> Result<(), ImportApprovalError> {
    let parsed = uuid::Uuid::parse_str(id)
        .map_err(|_| ImportApprovalError::Invalid("approval_id must be a UUID".into()))?;
    if parsed.simple().to_string() != id {
        return Err(ImportApprovalError::Invalid(
            "approval_id must use its canonical UUID form".into(),
        ));
    }
    let mut current_warnings = current_warnings.to_vec();
    sort_warnings(&mut current_warnings);
    let current_revision = policy.revision;
    let workspace = Workspace::open(path)?.0;
    let result =
        workspace.update_kv_pair(LEDGER_KEY, POLICY_KEY, |ledger_value, policy_value| {
            let stored_revision = stored_policy_revision(policy_value)?;
            let mut ledger = decode_ledger(ledger_value)?;
            let Some(approval) = ledger.approvals.get_mut(id) else {
                return Ok((None, None, Err(ImportApprovalError::NotFound)));
            };
            if approval.consumed {
                return Ok((None, None, Err(ImportApprovalError::AlreadyConsumed)));
            }
            let valid = !is_expired(approval.created_at_unix_seconds, now_unix_seconds())
                && stored_revision == current_revision
                && expected_policy_revision == current_revision
                && approval.content_sha256 == content_sha256
                && match action {
                    ProjectFromScriptLimitConsentAction::ContinueOnce => {
                        approval.policy_revision == current_revision
                            && approval.warnings == current_warnings
                            && !current_warnings.iter().any(|warning| {
                                warning.enforcement_mode == LimitEnforcement::HardBlock
                            })
                            && current_warnings.iter().any(|warning| {
                                warning.enforcement_mode == LimitEnforcement::WarnAndAsk
                            })
                    }
                    ProjectFromScriptLimitConsentAction::RaiseAndContinue => {
                        approval.policy_revision < current_revision
                            && approval.policy_revision == approval.policy_snapshot.revision
                            && raised_exactly_to_recommendation(
                                &approval.warnings,
                                &approval.policy_snapshot,
                                policy,
                            )
                            && current_warnings.iter().all(|warning| {
                                warning.enforcement_mode == LimitEnforcement::AllowWithWarning
                            })
                    }
                };
            if !valid {
                return Ok((None, None, Err(ImportApprovalError::Stale)));
            }
            approval.consumed = true;
            let replacement = serde_json::to_value(&ledger).map_err(WorkspaceError::from)?;
            Ok((Some(replacement), None, Ok(())))
        })?;
    result
}

fn raised_exactly_to_recommendation(
    warnings: &[LimitWarning],
    approved_policy: &LimitsPolicy,
    current_policy: &LimitsPolicy,
) -> bool {
    if current_policy.revision <= approved_policy.revision {
        return false;
    }
    let mut recommended =
        BTreeMap::<crate::resource_limits::LimitId, (u64, LimitEnforcement, u64)>::new();
    for warning in warnings {
        if !matches!(
            warning.enforcement_mode,
            LimitEnforcement::WarnAndAsk | LimitEnforcement::HardBlock
        ) {
            continue;
        }
        let Some(value) = warning.setting_value else {
            return false;
        };
        let before = approved_policy.entry(warning.limit_id);
        if before.current_value != Some(warning.threshold_value)
            || before.enforcement_mode != warning.enforcement_mode
        {
            return false;
        }
        if let Some((current, mode, threshold)) = recommended.get_mut(&warning.limit_id) {
            if *mode != warning.enforcement_mode || *threshold != warning.threshold_value {
                return false;
            }
            *current = (*current).max(value);
        } else {
            recommended.insert(
                warning.limit_id,
                (value, warning.enforcement_mode, warning.threshold_value),
            );
        }
    }
    if recommended.is_empty() {
        return false;
    }
    approved_policy.entries().into_iter().all(|before| {
        let after = current_policy.entry(before.id);
        match recommended.get(&before.id) {
            Some((value, mode, _)) => {
                after.current_value == Some(*value) && after.enforcement_mode == *mode
            }
            None => {
                after.current_value == before.current_value
                    && after.enforcement_mode == before.enforcement_mode
            }
        }
    })
}

fn sort_warnings(warnings: &mut [LimitWarning]) {
    warnings.sort_by_key(|warning| {
        (
            warning.limit_id,
            warning.required_value,
            warning.threshold_value,
            warning.available_value,
            warning.setting_value,
            enforcement_rank(warning.enforcement_mode),
        )
    });
}

fn enforcement_rank(mode: LimitEnforcement) -> u8 {
    match mode {
        LimitEnforcement::WarnAndAsk => 0,
        LimitEnforcement::HardBlock => 1,
        LimitEnforcement::AllowWithWarning => 2,
    }
}

fn decode_ledger(value: Option<Value>) -> Result<ImportApprovalLedger, WorkspaceError> {
    let Some(value) = value else {
        return Ok(ImportApprovalLedger::default());
    };
    let ledger: ImportApprovalLedger = serde_json::from_value(value)?;
    if ledger.schema_version != LEDGER_SCHEMA_VERSION {
        return Err(WorkspaceError::Invalid(
            "unsupported script import approval ledger version".into(),
        ));
    }
    Ok(ledger)
}

fn stored_policy_revision(value: Option<Value>) -> Result<u64, WorkspaceError> {
    match value {
        None => Ok(0),
        Some(value) => value
            .get("revision")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                WorkspaceError::Invalid("stored workspace limit revision is invalid".into())
            }),
    }
}

fn prune_expired(ledger: &mut ImportApprovalLedger, now: i64) {
    ledger.approvals.retain(|_, approval| {
        !approval.consumed && !is_expired(approval.created_at_unix_seconds, now)
    });
}

fn is_expired(created_at: i64, now: i64) -> bool {
    created_at > now || now.saturating_sub(created_at) > APPROVAL_TTL_SECONDS
}

fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .try_into()
        .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource_limits::{LimitId, WorkspaceLimitChange};

    fn warning(policy: &LimitsPolicy, required: u64) -> LimitWarning {
        policy
            .maximum_warning(LimitId::ScriptImportBytes, required, None)
            .expect("a configured script budget is exceeded")
    }

    #[test]
    fn consent_is_exact_revision_bound_and_one_time() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspace.db");
        let policy = LimitsPolicy::update(
            &path,
            0,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(4),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();
        let warnings = vec![warning(&policy, 8)];
        let id =
            create_import_approval(&path, &policy, "a".repeat(64).as_str(), &warnings).unwrap();

        assert!(matches!(
            consume_import_approval(
                &path,
                &id,
                policy.revision,
                ProjectFromScriptLimitConsentAction::ContinueOnce,
                &policy,
                "b".repeat(64).as_str(),
                &warnings,
            ),
            Err(ImportApprovalError::Stale)
        ));
        consume_import_approval(
            &path,
            &id,
            policy.revision,
            ProjectFromScriptLimitConsentAction::ContinueOnce,
            &policy,
            "a".repeat(64).as_str(),
            &warnings,
        )
        .unwrap();
        assert!(matches!(
            consume_import_approval(
                &path,
                &id,
                policy.revision,
                ProjectFromScriptLimitConsentAction::ContinueOnce,
                &policy,
                "a".repeat(64).as_str(),
                &warnings,
            ),
            Err(ImportApprovalError::NotFound | ImportApprovalError::AlreadyConsumed)
        ));
    }

    #[test]
    fn changed_policy_revision_invalidates_consent() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspace.db");
        let policy = LimitsPolicy::update(
            &path,
            0,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(4),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();
        let warnings = vec![warning(&policy, 8)];
        let id =
            create_import_approval(&path, &policy, "a".repeat(64).as_str(), &warnings).unwrap();
        let changed = LimitsPolicy::update(
            &path,
            policy.revision,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(5),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();

        assert!(matches!(
            consume_import_approval(
                &path,
                &id,
                changed.revision,
                ProjectFromScriptLimitConsentAction::ContinueOnce,
                &changed,
                "a".repeat(64).as_str(),
                &[],
            ),
            Err(ImportApprovalError::Stale)
        ));
    }

    #[test]
    fn raise_and_continue_accepts_only_the_exact_recommended_value() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspace.db");
        let policy = LimitsPolicy::update(
            &path,
            0,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(4),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();
        let warnings = vec![warning(&policy, 8)];
        let id =
            create_import_approval(&path, &policy, "a".repeat(64).as_str(), &warnings).unwrap();
        let raised = LimitsPolicy::update(
            &path,
            policy.revision,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(8),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();

        consume_import_approval(
            &path,
            &id,
            raised.revision,
            ProjectFromScriptLimitConsentAction::RaiseAndContinue,
            &raised,
            "a".repeat(64).as_str(),
            &[],
        )
        .unwrap();
    }

    #[test]
    fn raise_and_continue_rejects_unrelated_limit_changes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspace.db");
        let policy = LimitsPolicy::update(
            &path,
            0,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(4),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }],
        )
        .unwrap();
        let warnings = vec![warning(&policy, 8)];
        let id =
            create_import_approval(&path, &policy, "a".repeat(64).as_str(), &warnings).unwrap();
        let changed = LimitsPolicy::update(
            &path,
            policy.revision,
            &[
                WorkspaceLimitChange::Set {
                    id: LimitId::ScriptImportBytes,
                    value: Some(8),
                    enforcement_mode: LimitEnforcement::WarnAndAsk,
                },
                WorkspaceLimitChange::Set {
                    id: LimitId::ModalArtifactBytes,
                    value: Some(3 * 1024 * 1024 * 1024),
                    enforcement_mode: LimitEnforcement::WarnAndAsk,
                },
            ],
        )
        .unwrap();

        assert!(matches!(
            consume_import_approval(
                &path,
                &id,
                changed.revision,
                ProjectFromScriptLimitConsentAction::RaiseAndContinue,
                &changed,
                "a".repeat(64).as_str(),
                &[],
            ),
            Err(ImportApprovalError::Stale)
        ));
    }

    #[test]
    fn unset_import_budgets_do_not_warn() {
        let policy = LimitsPolicy::default();
        assert!(policy
            .maximum_warning(LimitId::ScriptImportBytes, 1024 * 1024, None)
            .is_none());
        assert!(policy
            .maximum_warning(LimitId::StlImportBytes, 128 * 1024 * 1024, None)
            .is_none());
    }
}
