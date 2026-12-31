use super::*;

fn key() -> Request {
    Request {
        input_sha256: "a".repeat(64),
        build_sha256: "b".repeat(64),
        horizons: vec![Some(1e-9f64.to_bits())],
    }
}

fn settings() -> OutputStorageIR {
    OutputStorageIR {
        existing_output: ExistingOutputIR::Continue,
        ..Default::default()
    }
}

#[test]
fn fresh_run_owns_the_lock_and_a_stale_lease_is_not_a_live_writer() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let start = |id| ScriptRecovery::prepare(&settings(), &path, dir.path(), id, key(), None);
    let (mut lease, first) = start("first").unwrap().unwrap();
    assert_eq!(lease.resolved().output_dir, path.canonicalize().unwrap());
    assert!(start("second")
        .err()
        .unwrap()
        .to_string()
        .contains("active"));
    lease.finish(false).unwrap();
    drop(first);
    fs::write(path.join(".fullmag-active.lock"), "old marker").unwrap();
    let (mut lease2, second) = start("second").unwrap().unwrap();
    assert_eq!(
        lease2.resolved().output_dir,
        dir.path().join("drive-second-0.zarr")
    );
    assert!(second.source.is_none());
    assert_eq!(second.state.latest.owner.ownership_epoch, 2);
    lease2.finish(false).unwrap();
    drop(second);
    assert_eq!(
        fs::read_to_string(path.join(".fullmag-active.lock")).unwrap(),
        "old marker"
    );
    let checkpoint = dir
        .path()
        .join("drive-second-0.zarr")
        .join(DIRECTORY)
        .join("solver-step-a.v1.bin");
    fs::write(&checkpoint, b"torn").unwrap();
    let error = start("third").err().unwrap().to_string();
    assert!(error.contains("damaged"), "{error}");
    assert!(!dir.path().join("drive-third-0.zarr").exists());
}

#[test]
fn corrected_inputs_start_a_new_attempt_only_when_no_state_was_saved() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let start = |id, request| {
        ScriptRecovery::prepare(&settings(), &path, dir.path(), id, request, None)
    };
    let (mut lease, first) = start("first", key()).unwrap().unwrap();
    lease.finish(false).unwrap();
    drop(first);

    let corrected = || Request {
        input_sha256: "c".repeat(64),
        ..key()
    };
    let (mut lease, second) = start("second", corrected()).unwrap().unwrap();
    assert_eq!(
        lease.resolved().output_dir,
        dir.path().join("drive-second-0.zarr")
    );
    assert_eq!(second.state.request, corrected());
    assert_eq!(second.state.latest.owner.ownership_epoch, 2);
    assert_eq!(second.state.latest.owner.run_id, "first");
    assert!(second.source.is_none() && second.state.fallback.is_none());
    lease.finish(false).unwrap();
    drop(second);

    let (mut lease, third) = start("third", corrected()).unwrap().unwrap();
    assert_eq!(third.state.latest.owner.ownership_epoch, 3);
    assert!(third.source.is_none() && third.state.fallback.is_none());
    let control = third.directory.clone();
    lease.finish(false).unwrap();
    drop(third);

    let index = path.join(DIRECTORY).join(INDEX);
    let before = fs::read(&index).unwrap();
    fs::write(control.join("solver-step-a.v1.bin"), b"torn").unwrap();
    let error = start("fourth", key()).err().unwrap().to_string();
    assert!(error.contains("damaged"), "{error}");
    assert_eq!(fs::read(index).unwrap(), before);
    assert!(!dir.path().join("drive-fourth-0.zarr").exists());
}

#[test]
fn a_relaxation_in_the_fallback_still_requires_the_original_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let start = |id, request| {
        ScriptRecovery::prepare(&settings(), &path, dir.path(), id, request, None)
    };
    let two_stages = || Request {
        horizons: vec![None, Some(1e-9f64.to_bits())],
        ..key()
    };
    let (mut lease, first) = start("first", two_stages()).unwrap().unwrap();
    fs::write(first.directory.join(relaxation::RECEIPT), b"{}").unwrap();
    lease.finish(false).unwrap();
    drop(first);
    let (mut lease, retry) = start("second", two_stages()).unwrap().unwrap();
    assert!(retry.state.fallback.is_some());
    lease.finish(false).unwrap();
    drop(retry);

    let mut changed = two_stages();
    changed.input_sha256 = "c".repeat(64);
    let index = path.join(DIRECTORY).join(INDEX);
    let before = fs::read(&index).unwrap();
    let error = start("third", changed).err().unwrap().to_string();
    assert!(error.contains("inputs changed"), "{error}");
    assert_eq!(fs::read(index).unwrap(), before);
    assert!(!dir.path().join("drive-third-0.zarr").exists());
}

#[test]
fn a_missing_index_preserves_the_prior_result_and_reports_the_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let start = |id| ScriptRecovery::prepare(&settings(), &path, dir.path(), id, key(), None);
    let (mut lease, state) = start("first").unwrap().unwrap();
    lease.finish(false).unwrap();
    drop(state);
    fs::remove_file(path.join(DIRECTORY).join(INDEX)).unwrap();
    let e = start("second").err().unwrap().to_string();
    assert!(e.contains(INDEX) && e.contains("new output"), "{e}");
    assert!(!dir.path().join("drive-second-0.zarr").exists());
}

#[test]
fn a_completed_output_is_read_only_and_an_extension_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let (mut lease, mut first) = ScriptRecovery::prepare(
        &settings(),
        &path,
        dir.path(),
        "first",
        key(),
        Some("old source".into()),
    )
    .unwrap()
    .unwrap();
    fs::create_dir(path.join("artifacts")).unwrap();
    fs::write(path.join("artifacts/m_final.json"), b"{}").unwrap();
    fs::write(
        path.join("artifacts/metadata.json"),
        br#"{"status":"completed"}"#,
    )
    .unwrap();
    lease.finish(true).unwrap();
    first.complete().unwrap();
    drop(first);
    let mut changed = key();
    changed.horizons = vec![Some(2e-9f64.to_bits())];
    let start = |request| {
        ScriptRecovery::prepare(
            &settings(),
            &path,
            dir.path(),
            "second",
            request,
            Some("new source".into()),
        )
    };
    assert!(start(changed).err().unwrap().to_string().contains("until"));
    assert!(start(key()).unwrap().is_none());
    fs::remove_file(path.join("artifacts/m_final.json")).unwrap();
    assert!(start(key()).is_err());
    assert!(!dir.path().join("drive-second-0.zarr").exists());
}

#[test]
fn refuse_a_foreign_result_without_modifying_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("user.txt"), "keep").unwrap();
    assert!(ScriptRecovery::prepare(&settings(), &path, dir.path(), "first", key(), None).is_err());
    assert_eq!(fs::read_dir(&path).unwrap().count(), 1);
    assert_eq!(fs::read_to_string(path.join("user.txt")).unwrap(), "keep");
}

#[test]
fn input_key_ignores_script_text_but_preserves_the_physical_problem() {
    let mut ir = fullmag_ir::ProblemIR::bootstrap_example();
    let before = problem_hash(&ir).unwrap();
    ir.problem_meta.script_source = Some("# a plot".into());
    ir.problem_meta.source_hash = Some("new source".into());
    let runtime = &mut ir.problem_meta.runtime_metadata;
    runtime.insert("output_storage_source_dir".into(), "plots".into());
    runtime.insert("output_storage_source_stem".into(), "updated_plot".into());
    assert_eq!(problem_hash(&ir).unwrap(), before);
    ir.problem_meta.seeds.push(77);
    assert_ne!(problem_hash(&ir).unwrap(), before);
}

#[test]
fn only_a_direct_sibling_from_the_same_run_can_supply_a_checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drive.zarr");
    let (_, mut first) =
        ScriptRecovery::prepare(&settings(), &path, dir.path(), "first", key(), None)
            .unwrap()
            .unwrap();
    for invalid in ["../other.zarr", "/tmp/file", "drive-second-0.zarr", "other"] {
        first.state.latest.leaf = invalid.into();
        assert!(first.state.latest.output(&path).is_err());
    }
}

#[test]
fn poisson_storage_counts_shared_p2_edges_only_once() {
    let mesh = fullmag_ir::MeshIR::from_legacy_tet4(
        "two tetrahedra".into(),
        vec![
            [0., 0., 0.],
            [1., 0., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [0., 0., -1.],
        ],
        vec![[0, 1, 2, 3], [0, 2, 1, 4]],
        vec![1, 0],
        vec![],
        vec![],
        vec![],
        vec![],
        Default::default(),
    );
    // Five vertices and nine edges. Air also contributes to the potential.
    assert_eq!(poisson_dof_bound(&mesh).unwrap(), 14);
}

#[test]
fn checkpoint_budget_includes_the_poisson_iterate_and_reusable_derivative() {
    use fullmag_ir::IntegratorChoice::{Heun, Rk23, Rk4};

    for (dofs, solver, words) in [
        (0, Rk23, 378),
        (873, Heun, 1251),
        (873, Rk4, 1251),
        (873, Rk23, 1629),
    ] {
        let slot = checkpoint_budget(126, dofs, Some(solver)).unwrap() / 3;
        assert_eq!(slot, words * 8 + 8 * 1024 * 1024);
    }
    assert!(checkpoint_budget(u64::MAX, 1, Some(Rk23)).is_err());
    assert!(checkpoint_budget(1, u64::MAX, Some(Heun)).is_err());
    assert!(checkpoint_budget(u64::MAX / 96, 1, Some(Rk23)).is_err());
}

fn script(shared: Option<fullmag_ir::GeometryAssetsIR>) -> ScriptExecutionConfig {
    ScriptExecutionConfig {
        ir: ProblemIR::bootstrap_example(),
        antenna_inventory: Default::default(),
        shared_geometry_assets: shared,
        default_until_seconds: Some(1e-9),
        study_pipeline: None,
        stages: Vec::new(),
    }
}

fn time_stage() -> ResolvedScriptStage {
    ResolvedScriptStage::solver(ProblemIR::bootstrap_example(), 1e-9, "direct_script")
}

#[test]
fn input_key_covers_the_shared_geometry_and_the_initial_state_file() {
    let stages = [time_stage()];
    let hash = |config: &ScriptExecutionConfig, m: Option<&[[f64; 3]]>| {
        Request::from_script(config, &stages, m).unwrap().input_sha256
    };
    let plain = hash(&script(None), None);
    assert_eq!(plain, hash(&script(None), None));
    assert_ne!(plain, hash(&script(Some(Default::default())), None));

    let up = hash(&script(None), Some(&[[0.0, 0.0, 1.0]]));
    assert_ne!(plain, up);
    assert_ne!(up, hash(&script(None), Some(&[[0.0, 0.0, -1.0]])));
}

#[test]
fn stages_need_separate_targets_after_the_defaults_are_filled_in() {
    let save = |stage: &mut ResolvedScriptStage, target: &str| {
        stage.ir.study.sampling_mut().stage_autosave = Some(
            serde_json::from_value(serde_json::json!({
                "target": target, "layout": "separate", "format": "zarr",
            }))
            .unwrap(),
        );
    };
    let mut relaxation = time_stage();
    relaxation.ir.study = StudyIR::Relaxation {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: None,
        stop: serde_json::from_value(serde_json::json!({"max_steps": 10})).unwrap(),
        sampling: relaxation.ir.study.sampling().clone(),
        mechanics: None,
    };
    let mut time = time_stage();
    save(&mut relaxation, "results");
    save(&mut time, "results");
    let mut stages = [relaxation, time];
    let error = check_stages(&stages).unwrap_err().to_string();
    assert!(error.contains("'results'"), "{error}");
    save(&mut stages[0], "relax");
    check_stages(&stages).unwrap();
    stages.swap(0, 1);
    assert!(check_stages(&stages).is_err());
}

#[test]
fn run_time_is_counted_from_the_end_of_the_relaxation() {
    // The relaxation can take longer than the time run that follows it.
    check_duration(5e-9, 1e-9).unwrap();
    check_duration(0.0, 1e-9).unwrap();
    for duration in [0.0, -1e-9, f64::NAN, f64::INFINITY] {
        assert!(check_duration(5e-9, duration).is_err(), "{duration}");
    }
}

#[test]
fn only_a_launch_with_several_mpi_processes_is_refused() {
    let launch = |name: &'static str, size: &'static str| {
        is_distributed(move |key| (key == name).then(|| size.to_owned()))
    };
    assert!(launch("OMPI_COMM_WORLD_SIZE", "4"));
    assert!(launch("PMI_SIZE", "2"));
    assert!(!launch("PMI_SIZE", "1"));
    assert!(!launch("HOSTNAME", "4"));
}
