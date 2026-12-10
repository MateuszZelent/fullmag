use super::*;
use crate::resource_limits::{LimitEnforcement, LimitId, LimitUnit};
use fullmag_application::{AttemptId, LeaseToken, OwnershipEpoch, RunId, TaskId};
use fullmag_workspace::Workspace;

const GIB: u64 = 1024 * 1024 * 1024;

fn claim(attempt: &str, lease_token: &str) -> ClaimIdentity {
    ClaimIdentity {
        run_id: RunId::parse("run-approval").unwrap(),
        task_id: TaskId::parse("task-modal").unwrap(),
        attempt_id: AttemptId::parse(attempt).unwrap(),
        ownership_epoch: OwnershipEpoch::new(1).unwrap(),
        lease_token: LeaseToken::parse(lease_token).unwrap(),
    }
}

fn warning(
    available_value: Option<u64>,
    setting_value: Option<u64>,
    required_value: u64,
    enforcement_mode: LimitEnforcement,
) -> LimitWarning {
    LimitWarning {
        limit_id: LimitId::ModalArtifactBytes,
        label: "Modal artifact budget".into(),
        unit: LimitUnit::Bytes,
        enforcement_mode,
        required_value,
        threshold_value: 2 * 1024 * 1024 * 1024,
        available_value,
        setting_value,
    }
}

fn request(
    attempt: &str,
    phase: LimitApprovalPhase,
    warnings: Vec<LimitWarning>,
) -> LimitApprovalRequest {
    LimitApprovalRequest {
        session_id: "session-approval".into(),
        claim: claim(attempt, "lease-secret"),
        phase,
        generation_id: (phase == LimitApprovalPhase::Publication)
            .then(|| "sha256:modal-generation".to_string()),
        policy_revision: 0,
        warnings,
        result_preserved: (phase == LimitApprovalPhase::Publication).then_some(true),
    }
}

fn binding(attempt: &str, phase: LimitApprovalPhase) -> LimitApprovalBinding {
    LimitApprovalBinding {
        session_id: "session-approval".into(),
        claim: claim(attempt, "lease-secret"),
        phase,
        generation_id: (phase == LimitApprovalPhase::Publication)
            .then(|| "sha256:modal-generation".to_string()),
    }
}

#[test]
fn approval_survives_reopen_and_reuses_id_when_only_availability_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let first = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                Some(7 * GIB),
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();

    let repeated = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                Some(9 * GIB),
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    let after_reopen = list_limit_approvals(
        &path,
        "session-approval",
        &RunId::parse("run-approval").unwrap(),
    )
    .unwrap();

    assert_eq!(first.id, repeated.id);
    assert_eq!(first.revision, repeated.revision);
    assert_eq!(after_reopen, vec![first.clone()]);
    assert_eq!(after_reopen[0].warnings[0].available_value, Some(7 * GIB));
    assert!(list_limit_approvals(
        &path,
        "session-other",
        &RunId::parse("run-approval").unwrap(),
    )
    .unwrap()
    .is_empty());
    let public_json = serde_json::to_string(&first).unwrap();
    assert!(!public_json.contains("session-approval"));
    assert!(!public_json.contains("task-modal"));
    assert!(!public_json.contains("lease-secret"));

    let stored = Workspace::open(&path)
        .unwrap()
        .0
        .get_kv(&approval_key(&RunId::parse("run-approval").unwrap()))
        .unwrap()
        .unwrap();
    assert!(stored.to_string().contains("lease-secret"));
}

#[test]
fn changed_requirement_or_policy_revision_replaces_the_current_scope_record() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let initial = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                Some(7 * GIB),
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();

    let changed = record_or_reuse_limit_approval(
        &path,
        LimitApprovalRequest {
            policy_revision: 1,
            ..request(
                "attempt-one",
                LimitApprovalPhase::Preflight,
                vec![warning(
                    Some(7 * GIB),
                    Some(5 * GIB),
                    5 * GIB,
                    LimitEnforcement::WarnAndAsk,
                )],
            )
        },
    )
    .unwrap();

    assert_ne!(initial.id, changed.id);
    assert_eq!(changed.policy_revision, 1);
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding("attempt-one", LimitApprovalPhase::Preflight),
            &initial.id,
            initial.revision,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::NotFound)
    ));
}

#[test]
fn disk_reserve_polling_reuses_id_but_preserves_first_recommendation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let disk_warning = |available_value, setting_value| LimitWarning {
        limit_id: LimitId::DiskFreeReserveBytes,
        label: "Free disk reserve".into(),
        unit: LimitUnit::Bytes,
        enforcement_mode: LimitEnforcement::WarnAndAsk,
        required_value: 4 * GIB,
        threshold_value: 512 * 1024 * 1024,
        available_value: Some(available_value),
        setting_value: Some(setting_value),
    };
    let first = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![disk_warning(4 * GIB - 128 * 1024 * 1024, 128 * 1024 * 1024)],
        ),
    )
    .unwrap();
    let repeated = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![disk_warning(4 * GIB - 64 * 1024 * 1024, 64 * 1024 * 1024)],
        ),
    )
    .unwrap();

    assert_eq!(first.id, repeated.id);
    assert_eq!(repeated.warnings[0].setting_value, Some(128 * 1024 * 1024));
}

#[test]
fn preflight_approval_cannot_be_used_for_publication_or_a_new_attempt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let preflight = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    let publication_binding = binding("attempt-one", LimitApprovalPhase::Publication);
    assert!(matches!(
        decide_limit_approval(
            &path,
            &publication_binding,
            &preflight.id,
            preflight.revision,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::ScopeMismatch)
    ));

    let mut stale_lease_binding = binding("attempt-one", LimitApprovalPhase::Preflight);
    stale_lease_binding.claim.lease_token = LeaseToken::parse("lease-reassigned").unwrap();
    assert!(matches!(
        decide_limit_approval(
            &path,
            &stale_lease_binding,
            &preflight.id,
            preflight.revision,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::ScopeMismatch)
    ));

    let new_attempt = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-two",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    assert_ne!(preflight.id, new_attempt.id);
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding("attempt-two", LimitApprovalPhase::Preflight),
            &preflight.id,
            preflight.revision,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::ScopeMismatch)
    ));
}

#[test]
fn decision_is_idempotent_for_resend_and_rejects_mismatched_action_or_revision() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let approval = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    let binding = binding("attempt-one", LimitApprovalPhase::Preflight);

    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding,
            &approval.id,
            approval.revision + 10,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::StaleRevision)
    ));
    let first = decide_limit_approval(
        &path,
        &binding,
        &approval.id,
        approval.revision,
        LimitDecisionAction::ContinueOnce,
    )
    .unwrap();
    let resent = decide_limit_approval(
        &path,
        &binding,
        &approval.id,
        approval.revision,
        LimitDecisionAction::ContinueOnce,
    )
    .unwrap();

    assert_eq!(first, resent);
    assert_eq!(first.resource.status, LimitApprovalStatus::Approved);
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding,
            &approval.id,
            first.resource.revision,
            LimitDecisionAction::Cancel,
        ),
        Err(LimitApprovalError::DecisionConflict)
    ));
}

#[test]
fn hard_limit_rejects_continue_once_and_informational_warning_rejects_all_decisions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let hard = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::HardBlock,
            )],
        ),
    )
    .unwrap();
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding("attempt-one", LimitApprovalPhase::Preflight),
            &hard.id,
            hard.revision,
            LimitDecisionAction::ContinueOnce,
        ),
        Err(LimitApprovalError::HardBlock)
    ));

    let informational = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-two",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                None,
                4 * GIB,
                LimitEnforcement::AllowWithWarning,
            )],
        ),
    )
    .unwrap();
    assert_eq!(informational.status, LimitApprovalStatus::Warning);
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding("attempt-two", LimitApprovalPhase::Preflight),
            &informational.id,
            informational.revision,
            LimitDecisionAction::Cancel,
        ),
        Err(LimitApprovalError::InformationalOnly)
    ));
}

#[test]
fn raise_and_continue_updates_policy_and_approval_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let approval = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();

    let result = decide_limit_approval(
        &path,
        &binding("attempt-one", LimitApprovalPhase::Preflight),
        &approval.id,
        approval.revision,
        LimitDecisionAction::RaiseAndContinue,
    )
    .unwrap();

    let policy = LimitsPolicy::load(&path).unwrap();
    assert_eq!(policy.revision, 1);
    assert_eq!(
        policy.entry(LimitId::ModalArtifactBytes).current_value,
        Some(4 * GIB)
    );
    assert_eq!(result.resource.status, LimitApprovalStatus::Approved);
    assert_eq!(result.policy_changes.len(), 1);
}

#[test]
fn stale_policy_keeps_preflight_decision_pending_for_re_evaluation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let approval = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    LimitsPolicy::update(
        &path,
        0,
        &[WorkspaceLimitChange::Set {
            id: LimitId::ModalArtifactBytes,
            value: Some(5 * GIB),
            enforcement_mode: LimitEnforcement::WarnAndAsk,
        }],
    )
    .unwrap();

    for action in [
        LimitDecisionAction::ContinueOnce,
        LimitDecisionAction::RaiseAndContinue,
        LimitDecisionAction::Cancel,
    ] {
        assert!(matches!(
            decide_limit_approval(
                &path,
                &binding("attempt-one", LimitApprovalPhase::Preflight),
                &approval.id,
                approval.revision,
                action,
            ),
            Err(LimitApprovalError::PolicyRevisionChanged)
        ));
    }
    let listed = list_limit_approvals(
        &path,
        "session-approval",
        &RunId::parse("run-approval").unwrap(),
    )
    .unwrap();
    assert_eq!(
        listed[0].status,
        LimitApprovalStatus::AwaitingLimitConfirmation
    );
}

#[test]
fn cancelled_preflight_remains_authoritative_when_its_budget_or_estimate_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let binding = binding("attempt-one", LimitApprovalPhase::Preflight);
    let request = |required| {
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(required),
                required,
                LimitEnforcement::WarnAndAsk,
            )],
        )
    };
    let initial = record_or_reuse_limit_approval(&path, request(4 * GIB)).unwrap();
    decide_limit_approval(
        &path,
        &binding,
        &initial.id,
        initial.revision,
        LimitDecisionAction::Cancel,
    )
    .unwrap();

    let after_estimate_change = record_or_reuse_limit_approval(&path, request(5 * GIB)).unwrap();
    assert_eq!(after_estimate_change.id, initial.id);
    assert_eq!(after_estimate_change.status, LimitApprovalStatus::Cancelled);
    assert_eq!(
        close_cleared_preflight(&path, &binding, 0).unwrap(),
        ClearedPreflight::Cancelled,
    );
}

#[test]
fn cleared_preflight_closes_the_gate_before_work_can_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let binding = binding("attempt-one", LimitApprovalPhase::Preflight);
    let initial = record_or_reuse_limit_approval(
        &path,
        request(
            "attempt-one",
            LimitApprovalPhase::Preflight,
            vec![warning(
                None,
                Some(4 * GIB),
                4 * GIB,
                LimitEnforcement::WarnAndAsk,
            )],
        ),
    )
    .unwrap();
    assert_eq!(
        close_cleared_preflight(&path, &binding, 0).unwrap(),
        ClearedPreflight::Proceed,
    );
    assert!(matches!(
        decide_limit_approval(
            &path,
            &binding,
            &initial.id,
            initial.revision,
            LimitDecisionAction::Cancel,
        ),
        Err(LimitApprovalError::NotFound)
    ));
}

#[test]
fn publication_replay_keeps_the_decision_for_the_exact_generation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let original = request(
        "attempt-one",
        LimitApprovalPhase::Publication,
        vec![warning(
            None,
            Some(4 * GIB),
            4 * GIB,
            LimitEnforcement::WarnAndAsk,
        )],
    );
    let notice = record_or_reuse_limit_approval(&path, original.clone()).unwrap();
    let saved = decide_limit_approval(
        &path,
        &binding("attempt-one", LimitApprovalPhase::Publication),
        &notice.id,
        notice.revision,
        LimitDecisionAction::ContinueOnce,
    )
    .unwrap();

    let mut replay = original;
    replay.policy_revision = 1;
    let retained = record_or_reuse_limit_approval(&path, replay.clone()).unwrap();
    assert_eq!(retained, saved.resource);
    replay.generation_id = Some("sha256:other-generation".into());
    let new_notice = record_or_reuse_limit_approval(&path, replay).unwrap();
    assert_ne!(new_notice.id, notice.id);
    assert_eq!(
        new_notice.status,
        LimitApprovalStatus::AwaitingLimitConfirmation
    );
}
