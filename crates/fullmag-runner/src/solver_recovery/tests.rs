use super::*;

#[test]
fn repeated_script_resume_records_the_counter_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let writer = StepRecovery::for_test(dir.path()).with_script_outputs();
    writer.save(3, 3e-13, &[1_u64]).unwrap();
    let second = writer.resume_for_test();
    second.restore::<Vec<u64>>().unwrap().unwrap();
    second.save(9, 9e-13, &[2_u64]).unwrap();
    let third = second.resume_for_test();
    third.restore::<Vec<u64>>().unwrap().unwrap();
    third.save(12, 1.2e-12, &[3_u64]).unwrap();
    let last = third.resume_for_test();
    last.restore::<Vec<u64>>().unwrap().unwrap();
    let origin = last.resume_provenance().unwrap().unwrap();
    assert_eq!(origin.step, 12);
    assert_eq!(origin.earlier_restart_steps, [3, 9]);
}

#[test]
fn sparse_script_saves_keep_the_previous_generation_at_equal_step_parity() {
    let dir = tempfile::tempdir().unwrap();
    let writer = StepRecovery::for_test(dir.path()).with_script_outputs();
    writer.save(1, 1e-13, &[1_u64]).unwrap();
    writer.clone().save(701, 7.01e-11, &[2_u64]).unwrap();
    writer.save(905, 9.05e-11, &[3_u64]).unwrap();
    let pinned = writer.resume_for_test();
    assert_eq!(pinned.restore::<Vec<u64>>().unwrap().unwrap().0, 905);
    fs::write(dir.path().join(SLOTS[1]), b"torn").unwrap();
    assert!(pinned.restore::<Vec<u64>>().is_err());
    let previous = writer.resume_for_test();
    assert_eq!(previous.restore::<Vec<u64>>().unwrap().unwrap().0, 701);
    assert!(
        previous
            .resume_provenance()
            .unwrap()
            .unwrap()
            .earlier_samples_included
    );
}

#[test]
fn partial_latest_generation_falls_back_but_pinned_resume_never_switches() {
    let dir = tempfile::tempdir().unwrap();
    let writer = StepRecovery::for_test(dir.path());
    writer.save(1, 1e-13, &[1_u64, 2]).unwrap();
    writer.save(2, 2e-13, &[3_u64, 4]).unwrap();
    let pinned = writer.resume_for_test();
    assert!(pinned.resume_provenance().is_err());
    assert!(writer.resume_provenance().unwrap().is_none());
    assert_eq!(
        pinned.restore::<Vec<u64>>().unwrap(),
        Some((2, 2e-13, vec![3, 4]))
    );
    let origin = pinned.resume_provenance().unwrap().unwrap();
    assert_eq!(origin.step, 2);
    assert!(!origin.earlier_samples_included);
    assert_eq!(origin.previous_attempt_id, writer.owner.attempt_id);
    std::fs::write(dir.path().join(SLOTS[0]), b"interrupted").unwrap();
    assert!(pinned.restore::<Vec<u64>>().is_err());
    assert_eq!(
        writer
            .resume_for_test()
            .restore::<Vec<u64>>()
            .unwrap()
            .unwrap()
            .0,
        1
    );
    let mut changed = writer.resume_for_test();
    changed.execution_sha256 = "1".repeat(64);
    assert!(changed.restore::<Vec<u64>>().is_err());
    let mut foreign = writer.owner.clone();
    foreign.ownership_epoch += 1;
    assert!(latest(dir.path(), &foreign).unwrap().is_none());
}

#[test]
fn resume_requires_an_adjacent_attempt_with_matching_solver_and_mesh() {
    let first = tempfile::tempdir().unwrap();
    let next = tempfile::tempdir().unwrap();
    let original = StepRecovery::for_test(first.path());
    let writer = original
        .for_lane("fem_gpu", Some("gpu-a"), Some("mesh-a"))
        .unwrap();
    writer.save(3, 1e-12, &42u64).unwrap();
    let source = CheckpointSource {
        directory: first.path().into(),
        owner: writer.owner.clone(),
        sha256: latest(first.path(), &writer.owner).unwrap().unwrap().sha256,
    };
    let mut owner = writer.owner.clone();
    owner.attempt_id = "next".into();
    let restart = |owner| {
        StepRecovery::new(
            next.path().into(),
            owner,
            original.execution_sha256.clone(),
            1 << 20,
            Some(source.clone()),
        )
    };
    assert!(restart(owner.clone()).is_err());
    owner.ownership_epoch += 1;
    let selected = restart(owner.clone()).unwrap();
    assert_eq!(
        selected
            .for_lane("fem_gpu", Some("gpu-a"), Some("mesh-a"))
            .unwrap()
            .restore::<u64>()
            .unwrap(),
        Some((3, 1e-12, 42))
    );
    for (lane, gpu, mesh) in [
        ("fem_gpu", "gpu-b", "mesh-a"),
        ("fem_gpu", "gpu-a", "mesh-b"),
        ("fdm_cuda", "gpu-a", "mesh-a"),
    ] {
        assert!(selected
            .for_lane(lane, Some(gpu), Some(mesh))
            .unwrap()
            .restore::<u64>()
            .is_err());
    }
    assert!(latest_with_budget(first.path(), &writer.owner, 32)
        .unwrap()
        .is_none());
    owner.ownership_epoch += 1;
    assert!(restart(owner).is_err());
}

#[test]
fn checkpoint_budget_failure_keeps_the_committed_generation() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = StepRecovery::for_test(dir.path());
    writer.save_binary(2, 1.0, &99_u64, &[0, 255]).unwrap();
    writer.max_bytes = 32;
    assert!(writer.save_binary(4, 2.0, &99_u64, &[1; 64]).is_err());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    let restored = StepRecovery::for_test(dir.path()).resume_for_test();
    assert_eq!(
        restored.restore_binary::<u64>().unwrap(),
        Some((2, 1.0, 99, vec![0, 255]))
    );
    assert!(restored.restore::<u64>().is_err());
}

#[test]
fn crash_after_committed_step_survives_new_process() {
    const KEY: &str = "FULLMAG_TEST_SOLVER_RECOVERY_CHILD";
    if let Some(path) = std::env::var_os(KEY) {
        let recovery = StepRecovery::for_test(Path::new(&path));
        recovery.save(7, 1e-9, &vec![1.0, -0.2_f64]).unwrap();
        // Leave a half-written replacement in the same slot. Neither
        // unwinding nor the temporary file destructor may run.
        struct CrashDuringWrite;
        impl Serialize for CrashDuringWrite {
            fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
                std::process::exit(86);
            }
        }
        recovery.save(9, 2e-9, &CrashDuringWrite).unwrap();
        panic!("the fault injection did not run");
    }
    let dir = tempfile::tempdir().unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "solver_recovery::tests::crash_after_committed_step_survives_new_process",
        ])
        .env(KEY, dir.path())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(86));
    let restored = StepRecovery::for_test(dir.path()).resume_for_test();
    assert_eq!(
        restored.restore::<Vec<f64>>().unwrap(),
        Some((7, 1e-9, vec![1.0, -0.2]))
    );
}

#[cfg(unix)]
#[test]
fn never_follow_aliases_or_publish_invalid_clocks() {
    let dir = tempfile::tempdir().unwrap();
    let writer = StepRecovery::for_test(dir.path());
    assert!(writer.save(0, 0.0, &true).is_err());
    assert!(writer.save(1, f64::NAN, &true).is_err());
    let other = dir.path().join("other");
    std::fs::write(&other, b"unchanged").unwrap();
    std::os::unix::fs::symlink(&other, dir.path().join(SLOTS[1])).unwrap();
    assert!(writer.save(1, 1.0, &true).is_err());
    assert_eq!(std::fs::read(other).unwrap(), b"unchanged");
    assert!(latest(dir.path(), &writer.owner).unwrap().is_none());
}
