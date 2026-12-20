use std::collections::BTreeMap;

use fullmag_authoring::{
    validate_scene_document_for_authoring, AdaptiveBisectionPolicyIR, ModalFieldRetentionKind,
    ModalFieldRetentionPolicy, PortCarryRule, PrimitiveStageNode, SceneDocument, StageGroupNode,
    StudyDiscretizationReference, StudyExecutionProfileReference, StudyModelReference,
    StudyPipelineDocument, StudyPipelineNode, StudyPipelineNodeSource, StudyPlan,
    StudyPlanMigrationDefaults, StudyPrimitiveStageKind, StudySolverConfigReference, StudyStepKind,
    SweepAxisGenerator, SweepAxisSpec, SweepCombinator, SweepComputeRoutingSpec,
    SweepInitialStateSeed, SweepInvalidationScope, SweepLoopNode, SweepStatePolicy,
    CANONICAL_SWEEP_SI_UNITS, MAX_SWEEP_AXIS_SAMPLES, STUDY_PIPELINE_VERSION_V3,
};
use fullmag_ir::{
    ModeTrackingIR, ModeTrackingMethodIR, ParametricModeTrackingIR, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR, TrackedParametricPointIR, TrackedParametricSheets2DIR,
    TrackedParametricSummary1DIR,
};
use serde_json::json;

fn migration_defaults() -> StudyPlanMigrationDefaults {
    StudyPlanMigrationDefaults {
        model: StudyModelReference {
            model_id: "yig-waveguide".into(),
            version: "1".into(),
        },
        solver_config: StudySolverConfigReference {
            preset_id: "fem-default".into(),
            version: "1".into(),
        },
        discretization: StudyDiscretizationReference {
            recipe_id: "mesh-p1".into(),
            version: "1".into(),
        },
        execution_profile: StudyExecutionProfileReference {
            profile_id: "gpu-double".into(),
            version: "1".into(),
        },
    }
}

#[test]
fn study_pipeline_v3_round_trips_spec_example_losslessly() {
    let raw = json!({
        "version": STUDY_PIPELINE_VERSION_V3,
        "nodes": [
            {
                "node_kind": "sweep",
                "id": "sweep_bias_field_scan",
                "label": "Bias Field B_x [10 -> 300 mT]",
                "enabled": true,
                "source": "script_imported",
                "axes": [
                    {
                        "name": "B_ext_x",
                        "target_path": "interactions.zeeman.field_a_per_m[0]",
                        "expression": null,
                        "generator": {
                            "kind": "linspace",
                            "start_si": 7957.747154594767,
                            "stop_si": 238732.41463784303,
                            "count": 3
                        },
                        "si_unit": "A/m",
                        "display_unit": "T",
                        "values_si": [7957.747154594767, 123345.0808962189, 238732.41463784303]
                    }
                ],
                "combinator": "product",
                "state_policy": {
                    "kind": "pipelined_continuation",
                    "carry_ports": [
                        {
                            "from_stage_id": "eq",
                            "from_port": "final_state",
                            "to_stage_id": "eq",
                            "to_port": "initial_state"
                        }
                    ],
                    "rollback_supervisor": null,
                    "sequential_prefix_until_stage_id": "eq"
                },
                "invalidation_scope": "equilibrium_fixed_mesh",
                "field_retention": {
                    "policy": "top_modes",
                    "top_k": 6,
                    "stride": null,
                    "store_equilibrium_m": true
                },
                "adaptive_bisection": {
                    "enabled": false,
                    "max_depth": 3,
                    "max_additional_cases": 16,
                    "min_step_si": 79.57747154594767,
                    "overlap_trigger_threshold": 0.75,
                    "equilibrium_jump_trigger": 0.15,
                    "soft_mode_frequency_hz": null,
                    "holonomy_trigger": true
                },
                "compute_routing": {
                    "default": "pcss_per_compute",
                    "stage_kind_routes": { "mesh": "local" },
                    "max_workers": 20
                },
                "children": [
                    {
                        "node_kind": "primitive",
                        "id": "set_field",
                        "label": "Set External Field",
                        "enabled": true,
                        "stage_kind": "set_field",
                        "payload": {
                            "h_ext_a_per_m_expr": ["$sw.B_ext_x", 1591.5494309189535, 0.0]
                        }
                    },
                    {
                        "node_kind": "primitive",
                        "id": "eq",
                        "label": "Relax Equilibrium",
                        "enabled": true,
                        "stage_kind": "relax",
                        "payload": { "torque_tolerance_a_per_m": 1e-4 }
                    },
                    {
                        "node_kind": "primitive",
                        "id": "eigen",
                        "label": "Eigenmodes (G -> Z)",
                        "enabled": true,
                        "stage_kind": "eigenmodes",
                        "payload": {
                            "count": 12,
                            "mode_tracking": {
                                "method": "overlap_hungarian",
                                "track_axes": ["B_ext_x", "k"],
                                "overlap_floor": 0.55,
                                "switching_threshold": 0.35,
                                "antiparallel_eps": 1e-6,
                                "frequency_window_hz": null,
                                "max_branch_gap": 1,
                                "plaquette_holonomy_check": true
                            }
                        }
                    }
                ]
            }
        ]
    });

    let doc: StudyPipelineDocument =
        serde_json::from_value(raw).expect("study_pipeline.v3 example should deserialize");
    assert_eq!(doc.version, "study_pipeline.v3");
    assert_eq!(doc.nodes.len(), 1);

    let StudyPipelineNode::Sweep(sweep) = &doc.nodes[0] else {
        panic!("expected StudyPipelineNode::Sweep");
    };
    assert_eq!(sweep.id, "sweep_bias_field_scan");
    assert_eq!(sweep.source, Some(StudyPipelineNodeSource::ScriptImported));
    assert_eq!(sweep.combinator, SweepCombinator::Product);
    assert_eq!(
        sweep.invalidation_scope,
        Some(SweepInvalidationScope::EquilibriumFixedMesh)
    );
    assert_eq!(sweep.field_retention.policy, ModalFieldRetentionKind::TopModes);
    assert_eq!(sweep.field_retention.top_k, Some(6));
    assert!(sweep.field_retention.store_equilibrium_m);
    assert_eq!(
        sweep.compute_routing.as_ref().and_then(|c| c.max_workers),
        Some(20)
    );
    assert!(sweep.validate().is_ok(), "spec example should validate cleanly");

    let StudyPipelineNode::Primitive(eigen) = &sweep.children[2] else {
        panic!("expected eigen primitive child");
    };
    let tracking: ParametricModeTrackingIR = serde_json::from_value(
        eigen
            .payload
            .get("mode_tracking")
            .cloned()
            .expect("mode_tracking payload"),
    )
    .expect("ParametricModeTrackingIR should deserialize");
    assert_eq!(tracking.method, ModeTrackingMethodIR::OverlapHungarian);
    assert_eq!(tracking.track_axes, vec!["B_ext_x", "k"]);
    assert!((tracking.overlap_floor - 0.55).abs() < 1e-12);
    assert!(tracking.validate().is_ok());

    let encoded = serde_json::to_string(&doc).expect("serialize v3 document");
    let decoded: StudyPipelineDocument =
        serde_json::from_str(&encoded).expect("round-trip deserialize v3 document");
    assert_eq!(decoded, doc);

    let plan = StudyPlan::from_pipeline("study-v3", 1, &doc, &migration_defaults())
        .expect("StudyPlan::from_pipeline should convert SweepLoopNode");
    assert_eq!(plan.source_pipeline_version.as_deref(), Some("study_pipeline.v3"));
    assert_eq!(plan.steps.len(), 1);
    assert_eq!(
        plan.steps[0].kind,
        StudyStepKind::SweepLoop {
            sweep_id: "sweep_bias_field_scan".into(),
            case_count: 3,
        }
    );
    assert!(plan.validate_for_execution().is_ok());
}

#[test]
fn study_pipeline_v1_and_v2_remain_losslessly_readable_and_default_stays_v1() {
    let default_doc = StudyPipelineDocument::default();
    assert_eq!(default_doc.version, "study_pipeline.v1");

    for version in ["study_pipeline.v1", "study_pipeline.v2"] {
        let raw = json!({
            "version": version,
            "nodes": [
                {
                    "node_kind": "primitive",
                    "id": "relax_1",
                    "label": "Relax",
                    "enabled": true,
                    "stage_kind": "relax",
                    "payload": { "torque_tolerance_a_per_m": 1e-4 }
                },
                {
                    "node_kind": "group",
                    "id": "grp_1",
                    "label": "Post",
                    "enabled": true,
                    "collapsed": false,
                    "children": [
                        {
                            "node_kind": "primitive",
                            "id": "run_1",
                            "label": "Run",
                            "enabled": true,
                            "stage_kind": "run",
                            "payload": { "until_seconds": 1e-9 }
                        }
                    ]
                }
            ]
        });
        let doc: StudyPipelineDocument =
            serde_json::from_value(raw).expect("legacy study_pipeline should deserialize");
        assert_eq!(doc.version, version);
        let plan = StudyPlan::from_pipeline("legacy-study", 1, &doc, &migration_defaults())
            .expect("legacy study_pipeline should convert to StudyPlan");
        assert_eq!(plan.source_pipeline_version.as_deref(), Some(version));
        assert_eq!(plan.steps.len(), 3);
    }

    // Legacy ModeTrackingIR keeps overlap_floor = 0.50 unchanged.
    assert!((ModeTrackingIR::default().overlap_floor - 0.50).abs() < 1e-12);
    assert!((ParametricModeTrackingIR::default().overlap_floor - 0.55).abs() < 1e-12);
}

#[test]
fn sweep_axis_generators_expand_deterministically_and_reject_invalid_values() {
    // Descending Linspace 0.30 -> -0.30
    let desc = SweepAxisGenerator::Linspace {
        start_si: 0.30,
        stop_si: -0.30,
        count: 5,
    };
    let vals = desc.expand_values_si().expect("descending linspace");
    assert_eq!(vals.len(), 5);
    assert!((vals[0] - 0.30).abs() < 1e-12);
    assert!((vals[2] - 0.0).abs() < 1e-12);
    assert!((vals[4] + 0.30).abs() < 1e-12);

    // 1-point Linspace
    let single = SweepAxisGenerator::Linspace {
        start_si: 0.125,
        stop_si: 0.500,
        count: 1,
    };
    assert_eq!(single.expand_values_si().expect("count==1"), vec![0.125]);

    // Logspace
    let log_gen = SweepAxisGenerator::Logspace {
        start_si: 1.0,
        stop_si: 1000.0,
        count: 4,
    };
    let log_vals = log_gen.expand_values_si().expect("logspace");
    assert_eq!(log_vals.len(), 4);
    assert!((log_vals[0] - 1.0).abs() < 1e-12);
    assert!((log_vals[1] - 10.0).abs() < 1e-11);
    assert!((log_vals[2] - 100.0).abs() < 1e-10);
    assert!((log_vals[3] - 1000.0).abs() < 1e-9);

    // ExplicitList preserves order
    let explicit = SweepAxisGenerator::ExplicitList {
        values_si: vec![0.3, -0.1, 0.2],
    };
    assert_eq!(
        explicit.expand_values_si().expect("explicit list"),
        vec![0.3, -0.1, 0.2]
    );

    // SymmetricLoop: +peak -> -peak -> +peak without duplicate turnaround
    let sym = SweepAxisGenerator::SymmetricLoop {
        peak_si: 0.2,
        points_per_branch: 3,
    };
    let sym_vals = sym.expand_values_si().expect("symmetric loop");
    assert_eq!(sym_vals.len(), 5);
    assert!((sym_vals[0] - 0.2).abs() < 1e-12);
    assert!((sym_vals[1] - 0.0).abs() < 1e-12);
    assert!((sym_vals[2] + 0.2).abs() < 1e-12);
    assert!((sym_vals[3] - 0.0).abs() < 1e-12);
    assert!((sym_vals[4] - 0.2).abs() < 1e-12);

    // Reject non-finite values_si
    let nan_axis = SweepAxisSpec {
        name: "B_x".into(),
        target_path: "interactions.zeeman.field_a_per_m[0]".into(),
        expression: None,
        generator: SweepAxisGenerator::ExplicitList {
            values_si: vec![1.0, f64::NAN],
        },
        si_unit: "A/m".into(),
        display_unit: Some("T".into()),
        values_si: vec![1.0, f64::NAN],
    };
    assert!(nan_axis.validate().is_err());

    // Reject values_si mismatched with generator
    let mismatched_axis = SweepAxisSpec {
        name: "B_x".into(),
        target_path: "interactions.zeeman.field_a_per_m[0]".into(),
        expression: None,
        generator: SweepAxisGenerator::Linspace {
            start_si: 0.0,
            stop_si: 10.0,
            count: 3,
        },
        si_unit: "A/m".into(),
        display_unit: None,
        values_si: vec![0.0, 4.9, 10.0],
    };
    assert!(mismatched_axis.validate().is_err());
}

#[test]
fn compute_routing_rejects_unknown_secret_fields_and_invalid_max_workers() {
    let secret_payload = json!({
        "default": "pcss_per_compute",
        "stage_kind_routes": { "mesh": "local" },
        "max_workers": 8,
        "api_token": "super-secret-value"
    });
    let err = serde_json::from_value::<SweepComputeRoutingSpec>(secret_payload)
        .expect_err("unknown/secret fields must be rejected by deny_unknown_fields");
    assert!(err.to_string().contains("unknown field"));

    for bad_workers in [Some(0), Some(33)] {
        let routing = SweepComputeRoutingSpec {
            default: "pcss_per_compute".into(),
            stage_kind_routes: BTreeMap::new(),
            max_workers: bad_workers,
        };
        assert!(
            routing.validate().is_err(),
            "max_workers={bad_workers:?} must fail validation"
        );
    }

    for good_workers in [None, Some(1), Some(32)] {
        let routing = SweepComputeRoutingSpec {
            default: "pcss_per_compute".into(),
            stage_kind_routes: BTreeMap::from([("mesh".into(), "local".into())]),
            max_workers: good_workers,
        };
        assert!(
            routing.validate().is_ok(),
            "max_workers={good_workers:?} should validate"
        );
    }
}

#[test]
fn shared_parametric_tracking_ir_types_round_trip_and_validate() {
    let summary = TrackedParametricSummary1DIR {
        axis_len: 3,
        mode_count: 2,
        matched_min_overlap_per_interval: vec![Some(0.96), None],
        unmatched_count_per_interval: vec![0, 2],
        max_delta_m_per_interval: vec![0.08, 1.98],
        switching_boundaries: vec![SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (1, 2),
            max_delta_m: 1.98,
            antiparallel_triggered: true,
        }],
        points: vec![TrackedParametricPointIR {
            case_index: 0,
            k_index: 0,
            raw_mode_index: 0,
            branch_id: 0,
            overlap_prev_axis0: None,
            overlap_prev_k: None,
        }],
    };
    let s_json = serde_json::to_string(&summary).expect("serialize 1d summary");
    let s_back: TrackedParametricSummary1DIR =
        serde_json::from_str(&s_json).expect("deserialize 1d summary");
    assert_eq!(s_back, summary);

    let sheets = TrackedParametricSheets2DIR {
        axis0_len: 2,
        k_len: 2,
        mode_count: 2,
        switching_boundaries: vec![],
        holonomy_warnings: vec![PlaquetteHolonomyWarningIR {
            axis0_index: 0,
            k_index: 0,
            kind: "non_trivial_holonomy".into(),
            detail: "modes 0 and 1 swapped around plaquette (0, 0)".into(),
        }],
        points: vec![],
    };
    let h_json = serde_json::to_string(&sheets).expect("serialize 2d sheets");
    let h_back: TrackedParametricSheets2DIR =
        serde_json::from_str(&h_json).expect("deserialize 2d sheets");
    assert_eq!(h_back, sheets);

    let mut bad_tracking = ParametricModeTrackingIR::default();
    bad_tracking.overlap_floor = 1.2;
    assert!(bad_tracking.validate().is_err());

    let mut bad_bisection = AdaptiveBisectionPolicyIR::default();
    bad_bisection.enabled = true;
    bad_bisection.min_step_si = None;
    assert!(bad_bisection.validate().is_err());

    let sweep = SweepLoopNode {
        id: "ok_loop".into(),
        label: "Loop".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![SweepAxisSpec {
            name: "B_x".into(),
            target_path: "interactions.zeeman.field_a_per_m[0]".into(),
            expression: None,
            generator: SweepAxisGenerator::Linspace {
                start_si: 0.0,
                stop_si: 100.0,
                count: 2,
            },
            si_unit: "A/m".into(),
            display_unit: None,
            values_si: vec![0.0, 100.0],
        }],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
            id: "eq".into(),
            label: "Relax".into(),
            enabled: true,
            notes: None,
            source: None,
            stage_kind: StudyPrimitiveStageKind::Relax,
            payload: BTreeMap::new(),
        })],
    };
    assert!(sweep.validate().is_ok());
    let _carry = PortCarryRule {
        from_stage_id: "eq".into(),
        from_port: "final_state".into(),
        to_stage_id: "eq".into(),
        to_port: "initial_state".into(),
    };
}

#[test]
fn axis_generators_reject_huge_counts_without_oom_and_handle_extreme_symmetric_peak() {
    let huge_generators = [
        SweepAxisGenerator::Linspace {
            start_si: 0.0,
            stop_si: 1.0,
            count: u32::MAX as usize,
        },
        SweepAxisGenerator::Linspace {
            start_si: 0.0,
            stop_si: 1.0,
            count: MAX_SWEEP_AXIS_SAMPLES + 1,
        },
        SweepAxisGenerator::Logspace {
            start_si: 1.0,
            stop_si: 10.0,
            count: u32::MAX as usize,
        },
        SweepAxisGenerator::SymmetricLoop {
            peak_si: 1.0,
            points_per_branch: u32::MAX as usize,
        },
        SweepAxisGenerator::SymmetricLoop {
            peak_si: 1.0,
            points_per_branch: usize::MAX,
        },
        SweepAxisGenerator::SymmetricLoop {
            peak_si: 1.0,
            points_per_branch: (MAX_SWEEP_AXIS_SAMPLES / 2) + 2,
        },
    ];

    for gen in huge_generators {
        assert!(
            gen.expected_len().is_err(),
            "generator {gen:?} must reject huge sample count before allocation"
        );
        assert!(
            gen.expand_values_si().is_err(),
            "expand_values_si must fail cleanly without panicking for {gen:?}"
        );
        let axis = SweepAxisSpec {
            name: "B_x".into(),
            target_path: "interactions.zeeman.field_a_per_m[0]".into(),
            expression: None,
            generator: gen,
            si_unit: "A/m".into(),
            display_unit: None,
            values_si: vec![0.0],
        };
        assert!(
            axis.validate().is_err(),
            "SweepAxisSpec::validate must fail cleanly before expansion"
        );
    }

    // Overflow-safe SymmetricLoop near f64::MAX
    let extreme_sym = SweepAxisGenerator::SymmetricLoop {
        peak_si: f64::MAX,
        points_per_branch: 3,
    };
    let vals = extreme_sym
        .expand_values_si()
        .expect("factored SymmetricLoop near f64::MAX must stay finite");
    assert_eq!(vals.len(), 5);
    assert!(vals.iter().all(|v| v.is_finite()));
    assert_eq!(vals[0], f64::MAX);
    assert_eq!(vals[1], 0.0);
    assert_eq!(vals[2], -f64::MAX);
    assert_eq!(vals[3], 0.0);
    assert_eq!(vals[4], f64::MAX);
}

#[test]
fn sweep_node_requires_v3_version_and_validates_during_from_pipeline_and_scene_validation() {
    let valid_sweep = SweepLoopNode {
        id: "loop_a".into(),
        label: "Loop A".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![SweepAxisSpec {
            name: "B_x".into(),
            target_path: "interactions.zeeman.field_a_per_m[0]".into(),
            expression: None,
            generator: SweepAxisGenerator::Linspace {
                start_si: 0.0,
                stop_si: 100.0,
                count: 2,
            },
            si_unit: "A/m".into(),
            display_unit: Some("T".into()),
            values_si: vec![0.0, 100.0],
        }],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![StudyPipelineNode::Primitive(PrimitiveStageNode {
            id: "eq".into(),
            label: "Relax".into(),
            enabled: true,
            notes: None,
            source: None,
            stage_kind: StudyPrimitiveStageKind::Relax,
            payload: BTreeMap::new(),
        })],
    };

    // Sweep directly in v1 or v2, or nested in Group in v2 -> must fail closed
    for legacy_version in ["study_pipeline.v1", "study_pipeline.v2"] {
        let direct_doc = StudyPipelineDocument {
            version: legacy_version.into(),
            nodes: vec![StudyPipelineNode::Sweep(valid_sweep.clone())],
        };
        assert!(
            StudyPlan::from_pipeline("bad-ver", 1, &direct_doc, &migration_defaults()).is_err(),
            "Sweep in {legacy_version} must fail StudyPlan::from_pipeline"
        );
        let mut scene = SceneDocument::default();
        scene.study.study_pipeline = Some(direct_doc);
        assert!(
            validate_scene_document_for_authoring(&scene).is_err(),
            "Sweep in {legacy_version} must fail validate_scene_document_for_authoring"
        );

        let grouped_doc = StudyPipelineDocument {
            version: legacy_version.into(),
            nodes: vec![StudyPipelineNode::Group(StageGroupNode {
                id: "grp".into(),
                label: "Group".into(),
                enabled: true,
                notes: None,
                source: None,
                collapsed: false,
                children: vec![StudyPipelineNode::Sweep(valid_sweep.clone())],
            })],
        };
        assert!(
            StudyPlan::from_pipeline("bad-ver-grp", 1, &grouped_doc, &migration_defaults())
                .is_err(),
            "Grouped Sweep in {legacy_version} must fail StudyPlan::from_pipeline"
        );
        let mut grouped_scene = SceneDocument::default();
        grouped_scene.study.study_pipeline = Some(grouped_doc);
        assert!(
            validate_scene_document_for_authoring(&grouped_scene).is_err(),
            "Grouped Sweep in {legacy_version} must fail validate_scene_document_for_authoring"
        );
    }

    // Invalid SweepLoopNode inside study_pipeline.v3 must fail StudyPlan::from_pipeline
    let mut bad_sweep = valid_sweep.clone();
    bad_sweep.compute_routing = Some(SweepComputeRoutingSpec {
        default: "local".into(),
        stage_kind_routes: BTreeMap::new(),
        max_workers: Some(0),
    });
    let invalid_v3 = StudyPipelineDocument {
        version: STUDY_PIPELINE_VERSION_V3.into(),
        nodes: vec![StudyPipelineNode::Sweep(bad_sweep)],
    };
    assert!(
        StudyPlan::from_pipeline("invalid-v3", 1, &invalid_v3, &migration_defaults()).is_err(),
        "invalid SweepLoopNode must fail StudyPlan::from_pipeline"
    );

    // Reject display-only units in si_unit and accept every canonical SI unit
    for display_unit in ["T", "mT", "GHz", "deg", "nm", " A/m", ""] {
        let mut bad_unit_axis = valid_sweep.axes[0].clone();
        bad_unit_axis.si_unit = display_unit.into();
        assert!(
            bad_unit_axis.validate().is_err(),
            "display-only or invalid si_unit '{display_unit}' must be rejected"
        );
    }
    for &canonical in CANONICAL_SWEEP_SI_UNITS {
        let mut ok_axis = valid_sweep.axes[0].clone();
        ok_axis.si_unit = canonical.into();
        assert!(
            ok_axis.validate().is_ok(),
            "canonical SI unit '{canonical}' must be accepted"
        );
    }

    // Multiple sibling enabled nested sweeps rejected consistently by validate() and total_case_count()
    let mut inner_b = valid_sweep.clone();
    inner_b.id = "inner_b".into();
    inner_b.axes[0].name = "B_y".into();
    let mut inner_c = valid_sweep.clone();
    inner_c.id = "inner_c".into();
    inner_c.axes[0].name = "B_z".into();
    let mut multi_nested = valid_sweep;
    multi_nested.id = "outer_multi".into();
    multi_nested.children = vec![
        StudyPipelineNode::Sweep(inner_b),
        StudyPipelineNode::Sweep(inner_c),
    ];
    assert!(multi_nested.total_case_count().is_err());
    assert!(multi_nested.validate().is_err());
}
