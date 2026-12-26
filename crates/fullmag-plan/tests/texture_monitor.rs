use fullmag_ir::{
    OutputIR, PhysicsObjectIR, PhysicsObjectTypeIR, ProblemIR, RelaxStopIR, RelaxationAlgorithmIR,
    SelectionDefinitionIR, SelectionExprIR, StudyIR, TextureAnalysisDeviceIR, TextureFamilyIR,
    TextureMonitorIR, TextureMonitorPlaneIR, TextureMonitorSupportIR, TextureRoiBoundsIR,
    TextureSliceModeIR, TextureStoragePolicyIR,
};
use fullmag_plan::{plan, resolve_texture_monitors};

fn sample_texture_monitor(magnet_name: &str) -> TextureMonitorIR {
    TextureMonitorIR {
        monitor_id: "tex-1".to_string(),
        name: "Primary Texture Monitor".to_string(),
        stage_id: None,
        object_id: Some(magnet_name.to_string()),
        support: TextureMonitorSupportIR {
            plane: TextureMonitorPlaneIR::Xy,
            slice_mode: TextureSliceModeIR::Midplane,
            slice_coordinate_m: None,
            layer_index: None,
            slab_thickness_m: None,
            region_id: None,
            mask_id: None,
            roi_bounds_m: None,
        },
        every_s: 1.0e-11,
        storage_policy: TextureStoragePolicyIR::Replayable,
        texture_family: TextureFamilyIR::Skyrmion,
        analysis_device: TextureAnalysisDeviceIR::Cpu,
        config: None,
    }
}

#[test]
fn legacy_study_without_texture_monitor_deserializes_and_plans_identically() {
    let baseline = ProblemIR::bootstrap_example();
    let raw_json = serde_json::to_string(&baseline).expect("baseline ProblemIR must serialize");
    assert!(
        !raw_json.contains("texture_monitor"),
        "studies without TextureMonitor must not emit texture_monitor wire artifacts"
    );
    let reparsed: ProblemIR =
        serde_json::from_str(&raw_json).expect("legacy ProblemIR must deserialize");
    assert_eq!(reparsed, baseline);

    let baseline_plan = plan(&baseline).expect("baseline ProblemIR must plan");
    let reparsed_plan = plan(&reparsed).expect("reparsed ProblemIR must plan");
    assert_eq!(baseline_plan, reparsed_plan);
    assert!(
        resolve_texture_monitors(&reparsed)
            .expect("empty texture monitor list must resolve")
            .is_empty()
    );
}

#[test]
fn valid_texture_monitor_preserves_requested_auto_vs_cpu_provenance_without_hidden_volume_saves() {
    let mut problem = ProblemIR::bootstrap_example();
    let magnet_name = problem.magnets[0].name.clone();
    problem.study.sampling_mut().outputs.clear();

    let mut monitor = sample_texture_monitor(&magnet_name);
    monitor.analysis_device = TextureAnalysisDeviceIR::Auto;
    problem
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(monitor));

    let resolved = resolve_texture_monitors(&problem).expect("auto analysis_device must resolve");
    assert_eq!(resolved.len(), 1);
    assert_eq!(
        resolved[0].requested_analysis_device,
        TextureAnalysisDeviceIR::Auto
    );
    assert_eq!(
        resolved[0].resolved_analysis_device,
        TextureAnalysisDeviceIR::Cpu
    );
    assert!(!resolved[0].reused_magnetization_output);

    let execution_plan = plan(&problem).expect("TextureMonitor with auto analysis_device must plan");
    assert!(
        execution_plan.provenance.notes.iter().any(|note| {
            note.contains("TextureMonitor 'tex-1'")
                && note.contains("requested_analysis_device=auto")
                && note.contains("resolved_analysis_device=cpu")
                && note.contains("reused_field_m=false")
        }),
        "provenance must preserve requested_analysis_device=auto alongside resolved_analysis_device=cpu: {:?}",
        execution_plan.provenance.notes
    );
    assert!(
        !execution_plan
            .output_plan
            .outputs
            .iter()
            .any(|out| matches!(out, OutputIR::Field { name, .. } if name == "m")),
        "TextureMonitor must not secretly inject dense full-volume m saves"
    );

    // When an explicit m field output with matching period exists, planner detects reuse.
    problem.study.sampling_mut().outputs.push(OutputIR::Field {
        name: "m".to_string(),
        every_seconds: 1.0e-11,
    });
    let resolved_with_m =
        resolve_texture_monitors(&problem).expect("reuse detection must succeed");
    assert!(resolved_with_m[0].reused_magnetization_output);
}

#[test]
fn planner_rejects_missing_or_nonmagnetic_target_object_and_accepts_magnetic_physics_object_id() {
    let mut problem = ProblemIR::bootstrap_example();
    let magnet_name = problem.magnets[0].name.clone();
    let geom_name = problem.regions[0].geometry.clone();

    // 1. Missing object_id must fail closed
    let mut missing = problem.clone();
    missing
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(sample_texture_monitor(
            "nonexistent_disk",
        )));
    let err = plan(&missing).expect_err("missing target object_id must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains("nonexistent_disk") && r.contains("object_id")),
        "unexpected error reasons: {:?}",
        err.reasons
    );

    // 2. Non-magnetic Solid PhysicsObjectIR must fail closed
    let mut with_solid = problem.clone();
    with_solid.physics_objects.push(PhysicsObjectIR::new(
        "obj-substrate",
        "substrate",
        PhysicsObjectTypeIR::Solid,
        "unlinked_substrate_geom",
    ));
    with_solid
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(sample_texture_monitor(
            "obj-substrate",
        )));
    let solid_err = plan(&with_solid).expect_err("non-magnetic Solid target must fail closed");
    assert!(
        solid_err
            .reasons
            .iter()
            .any(|r| r.contains("obj-substrate")),
        "unexpected error reasons: {:?}",
        solid_err.reasons
    );

    // 3. Magnetic PhysicsObjectIR referenced by immutable object_id != name must succeed
    problem.physics_objects.push(PhysicsObjectIR::new(
        "obj-ferromagnet-uuid",
        magnet_name,
        PhysicsObjectTypeIR::Ferromagnet,
        geom_name,
    ));
    problem
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(sample_texture_monitor(
            "obj-ferromagnet-uuid",
        )));
    plan(&problem).expect("magnetic PhysicsObjectIR object_id must be accepted");
}

#[test]
fn planner_rejects_non_positive_or_non_finite_every_s() {
    let base = ProblemIR::bootstrap_example();
    let magnet_name = base.magnets[0].name.clone();

    for bad_period in [0.0, -1.0e-12, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut problem = base.clone();
        let mut monitor = sample_texture_monitor(&magnet_name);
        monitor.every_s = bad_period;
        problem
            .study
            .sampling_mut()
            .outputs
            .push(OutputIR::TextureMonitor(monitor));
        let err = plan(&problem).expect_err("non-positive/non-finite every_s must fail closed");
        assert!(
            err.reasons.iter().any(|r| r.contains("every_s")),
            "expected every_s diagnostic for {bad_period}, got {:?}",
            err.reasons
        );
    }
}

#[test]
fn planner_rejects_forced_gpu_analysis_device_fail_closed() {
    let mut problem = ProblemIR::bootstrap_example();
    let magnet_name = problem.magnets[0].name.clone();
    let mut monitor = sample_texture_monitor(&magnet_name);
    monitor.analysis_device = TextureAnalysisDeviceIR::Gpu;
    problem
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(monitor));

    // Serde round-trip preserves requested GPU intent so planner can report an exact capability error.
    let encoded = serde_json::to_value(&problem).expect("ProblemIR with GPU analysis_device must serialize");
    let decoded: ProblemIR =
        serde_json::from_value(encoded).expect("ProblemIR with GPU analysis_device must deserialize");

    let err = plan(&decoded).expect_err("forced analysis_device='gpu' must fail closed in v1");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains("analysis_device='gpu'") && r.contains("unsupported")),
        "expected explicit forced-GPU rejection without silent CPU fallback, got {:?}",
        err.reasons
    );
}

#[test]
fn planner_rejects_invalid_mask_roi_and_slice_parameters() {
    let base = ProblemIR::bootstrap_example();
    let magnet_name = base.magnets[0].name.clone();

    // Missing mask_id
    let mut bad_mask = base.clone();
    let mut monitor = sample_texture_monitor(&magnet_name);
    monitor.support.mask_id = Some("missing-mask-selection".to_string());
    bad_mask
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(monitor));
    let err = plan(&bad_mask).expect_err("unknown mask_id must fail closed");
    assert!(
        err.reasons.iter().any(|r| r.contains("missing-mask-selection")),
        "unexpected reasons: {:?}",
        err.reasons
    );

    // Valid selection mask_id passes
    let mut valid_mask = base.clone();
    valid_mask.selections.push(SelectionDefinitionIR::new(
        "center-roi",
        SelectionExprIR::AllMagnetic {},
    ));
    let mut valid_mon = sample_texture_monitor(&magnet_name);
    valid_mon.support.mask_id = Some("center-roi".to_string());
    valid_mon.support.roi_bounds_m = Some(TextureRoiBoundsIR::Flat([0.0, 50.0e-9, 0.0, 50.0e-9]));
    valid_mask
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(valid_mon));
    plan(&valid_mask).expect("existing selection mask_id and valid ROI bounds must pass");

    // Inverted ROI bounds fail closed
    let mut bad_roi = base.clone();
    let mut roi_mon = sample_texture_monitor(&magnet_name);
    roi_mon.support.roi_bounds_m = Some(TextureRoiBoundsIR::Named {
        u_min_m: 20.0e-9,
        u_max_m: 10.0e-9,
        v_min_m: 0.0,
        v_max_m: 50.0e-9,
    });
    bad_roi
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(roi_mon));
    let roi_err = plan(&bad_roi).expect_err("inverted roi_bounds_m must fail closed");
    assert!(
        roi_err.reasons.iter().any(|r| r.contains("roi_bounds_m")),
        "unexpected reasons: {:?}",
        roi_err.reasons
    );
}

#[test]
fn planner_rejects_incompatible_relaxation_or_mismatched_stage_id() {
    let base = ProblemIR::bootstrap_example();
    let magnet_name = base.magnets[0].name.clone();

    // 1. Relaxation stage has no physical transport time -> reject TextureMonitor
    let mut relax_problem = base.clone();
    let mut sampling = relax_problem.study.sampling().clone();
    sampling
        .outputs
        .push(OutputIR::TextureMonitor(sample_texture_monitor(
            &magnet_name,
        )));
    relax_problem.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(1.0),
            energy_tolerance_j: None,
            max_steps: Some(100),
            max_relaxation_time_s: None,
        },
        sampling,
        mechanics: None,
    };
    let relax_err =
        plan(&relax_problem).expect_err("TextureMonitor on Relaxation stage must fail closed");
    assert!(
        relax_err
            .reasons
            .iter()
            .any(|r| r.contains("TimeEvolution") && r.contains("incompatible")),
        "unexpected reasons: {:?}",
        relax_err.reasons
    );

    // 2. Mismatched active_stage_id vs monitor.stage_id -> reject fail-closed
    let mut mismatched_stage = base;
    mismatched_stage
        .problem_meta
        .runtime_metadata
        .insert("active_stage_id".to_string(), serde_json::json!("run_stage_1"));
    let mut stage_mon = sample_texture_monitor(&magnet_name);
    stage_mon.stage_id = Some("run_stage_2".to_string());
    mismatched_stage
        .study
        .sampling_mut()
        .outputs
        .push(OutputIR::TextureMonitor(stage_mon));
    let stage_err =
        plan(&mismatched_stage).expect_err("mismatched stage_id must fail closed");
    assert!(
        stage_err
            .reasons
            .iter()
            .any(|r| r.contains("run_stage_2") && r.contains("run_stage_1")),
        "unexpected reasons: {:?}",
        stage_err.reasons
    );
}
