use super::*;

#[test]
fn operator_policy_survives_reopen_and_rejects_stale_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let policy = LimitsPolicy::load(&path).unwrap();
    assert_eq!(policy.revision, 0);
    assert_eq!(
        policy.entry(LimitId::ModalArtifactBytes).current_value,
        Some(2 * GIB)
    );

    let update = WorkspaceLimitChange::Set {
        id: LimitId::ModalArtifactBytes,
        value: Some(8 * GIB),
        enforcement_mode: LimitEnforcement::AllowWithWarning,
    };
    let saved = LimitsPolicy::update(&path, 0, &[update.clone()]).unwrap();
    assert_eq!(saved.revision, 1);
    let read = LimitsPolicy::load(&path).unwrap();
    assert_eq!(
        read.entry(LimitId::ModalArtifactBytes),
        saved.entry(LimitId::ModalArtifactBytes)
    );
    assert!(matches!(
        LimitsPolicy::update(&path, 0, &[update]),
        Err(PolicyError::StaleRevision)
    ));
    let reset = LimitsPolicy::update(&path, 1, &[WorkspaceLimitChange::ResetAll]).unwrap();
    assert_eq!(
        reset.entry(LimitId::ModalArtifactBytes).current_value,
        Some(2 * GIB)
    );
    assert_eq!(reset.revision, 2);
}

#[test]
fn validation_rejects_read_only_limits_and_commits_a_batch_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    let changes = [
        WorkspaceLimitChange::Set {
            id: LimitId::ModalArtifactBytes,
            value: None,
            enforcement_mode: LimitEnforcement::AllowWithWarning,
        },
        WorkspaceLimitChange::Set {
            id: LimitId::ModalBundleV1Bytes,
            value: Some(8 * GIB),
            enforcement_mode: LimitEnforcement::WarnAndAsk,
        },
    ];
    assert!(matches!(
        LimitsPolicy::update(&path, 0, &changes),
        Err(PolicyError::Invalid(_))
    ));
    assert_eq!(LimitsPolicy::load(&path).unwrap().revision, 0);
    assert_eq!(
        LimitsPolicy::load(&path)
            .unwrap()
            .entry(LimitId::ModalArtifactBytes)
            .current_value,
        Some(2 * GIB)
    );

    assert!(matches!(
        LimitsPolicy::update(
            &path,
            0,
            &[WorkspaceLimitChange::Set {
                id: LimitId::ScriptImportBytes,
                value: Some(128 * GIB),
                enforcement_mode: LimitEnforcement::WarnAndAsk,
            }]
        ),
        Err(PolicyError::Invalid(_))
    ));
}

#[test]
fn post_solve_size_is_measured_independently_of_the_legacy_codec() {
    let policy = LimitsPolicy::default();
    let bytes = 2 * GIB + 535 * MIB;
    assert!(policy
        .maximum_warning(LimitId::ModalArtifactBytes, 2 * GIB, None)
        .is_none());
    let warning = policy
        .maximum_warning(LimitId::ModalArtifactBytes, bytes, Some(12 * GIB))
        .unwrap();
    assert_eq!(warning.required_value, bytes);
    assert_eq!(warning.threshold_value, 2 * GIB);
    assert_eq!(warning.setting_value, Some(bytes));
    assert_eq!(warning.enforcement_mode, LimitEnforcement::WarnAndAsk);
    assert_eq!(
        policy.entry(LimitId::ModalBundleV1Bytes).max_value,
        Some(2 * GIB)
    );
}

#[test]
fn disk_reserve_warning_is_based_on_space_left_after_writes() {
    let policy = LimitsPolicy::default();
    let warning = policy
        .disk_reserve_warning(3 * GIB, 3 * GIB + 128 * MIB, GIB)
        .unwrap();
    assert_eq!(warning.required_value, 3 * GIB + 512 * MIB);
    assert_eq!(warning.available_value, Some(3 * GIB + 128 * MIB));
    assert_eq!(warning.setting_value, Some(128 * MIB));
    assert!(policy
        .disk_reserve_warning(3 * GIB, 3 * GIB + 512 * MIB, GIB)
        .is_none());
    assert!(policy
        .disk_reserve_warning(3 * GIB, 2 * GIB, GIB)
        .unwrap()
        .setting_value
        .is_none());
}

#[test]
fn nullable_values_must_be_explicit_to_disable_a_limit() {
    let raw = serde_json::json!({
        "kind": "set",
        "id": "modal_artifact_bytes",
        "enforcement_mode": "warn_and_ask",
    });
    assert!(serde_json::from_value::<WorkspaceLimitChange>(raw).is_err());
}

#[test]
fn post_publication_review_cannot_be_configured_to_block_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.db");
    for id in [
        LimitId::OperationElapsedSeconds,
        LimitId::CudssPeakVramBytes,
    ] {
        assert!(matches!(
            LimitsPolicy::update(
                &path,
                0,
                &[WorkspaceLimitChange::Set {
                    id,
                    value: Some(1),
                    enforcement_mode: LimitEnforcement::HardBlock,
                }]
            ),
            Err(PolicyError::Invalid(_)),
        ));
        assert_eq!(LimitsPolicy::load(&path).unwrap().revision, 0);
    }
}
