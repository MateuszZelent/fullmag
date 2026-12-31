use std::collections::BTreeMap;

use fullmag_authoring::{
    ModalFieldRetentionPolicy, PortCarryRule, PrimitiveStageNode, StudyPipelineNode,
    StudyPrimitiveStageKind, SweepAxisGenerator, SweepAxisSpec, SweepCombinator,
    SweepComputeRoutingSpec, SweepInitialStateSeed, SweepInvalidationScope, SweepLoopNode,
    SweepStatePolicy,
};
use fullmag_plan::sweep_invalidation::{
    classify_sweep_invalidation_scope, expand_sweep_execution_dag,
};
use serde_json::json;

fn linspace_axis(
    name: &str,
    target_path: &str,
    start_si: f64,
    stop_si: f64,
    count: usize,
) -> SweepAxisSpec {
    let generator = SweepAxisGenerator::Linspace {
        start_si,
        stop_si,
        count,
    };
    let values_si = generator.expand_values_si().expect("valid linspace");
    SweepAxisSpec {
        name: name.into(),
        target_path: target_path.into(),
        expression: None,
        generator,
        si_unit: "A/m".into(),
        display_unit: None,
        values_si,
    }
}

fn primitive_node(
    id: &str,
    stage_kind: StudyPrimitiveStageKind,
    payload: BTreeMap<String, serde_json::Value>,
) -> StudyPipelineNode {
    StudyPipelineNode::Primitive(PrimitiveStageNode {
        id: id.into(),
        label: id.into(),
        enabled: true,
        notes: None,
        source: None,
        stage_kind,
        payload,
    })
}

#[test]
fn pipelined_continuation_chains_relax_and_fans_out_eigenmodes() {
    let loop_node = SweepLoopNode {
        id: "bias_fmr_scan".into(),
        label: "Bias FMR Scan".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis(
            "B_ext_x",
            "interactions.zeeman.field_a_per_m[0]",
            10e-3,
            300e-3,
            30,
        )],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "eq".into(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            primitive_node(
                "set_field",
                StudyPrimitiveStageKind::SetField,
                BTreeMap::from([(
                    "h_ext_a_per_m_expr".into(),
                    json!(["$sw.B_ext_x", 0.0, 0.0]),
                )]),
            ),
            primitive_node("eq", StudyPrimitiveStageKind::Relax, BTreeMap::new()),
            primitive_node("eigen", StudyPrimitiveStageKind::Eigenmodes, BTreeMap::new()),
        ],
    };

    let dag = expand_sweep_execution_dag(&loop_node)
        .expect("pipelined_continuation DAG should expand");
    assert_eq!(dag.sweep_id, "bias_fmr_scan");
    assert_eq!(dag.invalidation_scope, SweepInvalidationScope::EquilibriumFixedMesh);
    assert_eq!(dag.cases.len(), 30);
    assert_eq!(dag.effective_max_parallelism, 30);
    assert_eq!(dag.clamping_reason, None);

    assert!(dag.predecessors_of("case_0000::eq").is_empty());
    assert_eq!(dag.predecessors_of("case_0000::eigen"), vec!["case_0000::eq"]);
    assert_eq!(dag.predecessors_of("case_0001::eq"), vec!["case_0000::eq"]);
    assert_eq!(dag.predecessors_of("case_0001::eigen"), vec!["case_0001::eq"]);
    assert_eq!(dag.predecessors_of("case_0029::eq"), vec!["case_0028::eq"]);
    assert_eq!(dag.predecessors_of("case_0029::eigen"), vec!["case_0029::eq"]);

    // Verify max_workers caps effective_max_parallelism cleanly
    let mut capped = loop_node;
    capped.compute_routing = Some(SweepComputeRoutingSpec {
        default: "pcss_per_compute".into(),
        stage_kind_routes: BTreeMap::new(),
        max_workers: Some(12),
    });
    let capped_dag = expand_sweep_execution_dag(&capped).expect("capped DAG");
    assert_eq!(capped_dag.effective_max_parallelism, 12);
}

#[test]
fn pure_continuation_clamps_effective_parallelism_to_one_and_preserves_declared_order() {
    let loop_node = SweepLoopNode {
        id: "hysteresis_desc".into(),
        label: "Descending Hysteresis".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis(
            "B_ext_x",
            "interactions.zeeman.field_a_per_m[0]",
            0.30,
            -0.30,
            20,
        )],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: Some(SweepComputeRoutingSpec {
            default: "pcss_per_compute".into(),
            stage_kind_routes: BTreeMap::new(),
            max_workers: Some(16),
        }),
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };

    let dag = expand_sweep_execution_dag(&loop_node)
        .expect("pure continuation DAG should expand");
    assert_eq!(dag.cases.len(), 20);
    assert_eq!(dag.effective_max_parallelism, 1);
    assert_eq!(
        dag.clamping_reason.as_deref(),
        Some("pure_continuation_chain_serial")
    );
    let first = dag.cases[0].axis_values_si["B_ext_x"];
    let last = dag.cases[19].axis_values_si["B_ext_x"];
    assert!(first > last, "descending order must be preserved: {first} > {last}");
    assert!((first - 0.30).abs() < 1e-12);
    assert!((last + 0.30).abs() < 1e-12);
    assert!(dag.predecessors_of("case_0000::eq").is_empty());
    assert_eq!(dag.predecessors_of("case_0001::eq"), vec!["case_0000::eq"]);
    assert_eq!(dag.predecessors_of("case_0019::eq"), vec!["case_0018::eq"]);
}

#[test]
fn independent_policy_rejects_explicit_continuation_carry_port_fail_closed() {
    let loop_node = SweepLoopNode {
        id: "contradictory_independent".into(),
        label: "Contradictory Independent".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("B_ext_x", "zeeman.field_a_per_m[0]", 0.0, 100.0, 5)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::from([(
                "initial_state".into(),
                json!("previous_step_equilibrium"),
            )]),
        )],
    };

    let err = expand_sweep_execution_dag(&loop_node)
        .expect_err("independent loop with explicit previous_step_equilibrium must fail closed");
    let msg = err.to_string().to_lowercase();
    assert!(
        msg.contains("independent") || msg.contains("continuation") || msg.contains("previous_step_equilibrium"),
        "error should explain policy contradiction, got: {msg}"
    );
}

#[test]
fn nested_independent_angle_over_continuation_field_parallelizes_across_outer_angles() {
    let inner_field_sweep = SweepLoopNode {
        id: "field_sweep".into(),
        label: "Field Continuation".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis(
            "B_ext_x",
            "interactions.zeeman.field_a_per_m[0]",
            0.30,
            -0.30,
            10,
        )],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };

    let outer_angle_sweep = SweepLoopNode {
        id: "angle_sweep".into(),
        label: "Angle Independent".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis(
            "theta",
            "interactions.zeeman.angle_rad",
            0.0,
            std::f64::consts::FRAC_PI_2,
            5,
        )],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![StudyPipelineNode::Sweep(inner_field_sweep)],
    };

    let dag = expand_sweep_execution_dag(&outer_angle_sweep)
        .expect("nested independent over continuation should expand");
    assert_eq!(dag.cases.len(), 50);
    assert_eq!(dag.effective_max_parallelism, 5);
    assert_eq!(dag.clamping_reason, None);
    assert_eq!(dag.cases[0].case_id, "case_0000_0000");
    assert_eq!(dag.cases[9].case_id, "case_0000_0009");
    assert_eq!(dag.cases[10].case_id, "case_0001_0000");
    assert_eq!(dag.cases[49].case_id, "case_0004_0009");

    // Each angle starts its own independent serial chain
    for angle_idx in 0..5 {
        let start_node = format!("case_{angle_idx:04}_0000::eq");
        assert!(
            dag.predecessors_of(&start_node).is_empty(),
            "{start_node} must have no predecessor from other angles"
        );
        for field_idx in 1..10 {
            let cur = format!("case_{angle_idx:04}_{field_idx:04}::eq");
            let prev = format!("case_{angle_idx:04}_{:04}::eq", field_idx - 1);
            assert_eq!(dag.predecessors_of(&cur), vec![prev.as_str()]);
        }
    }
}

#[test]
fn invalidation_scope_classifies_spectral_fixed_mesh_and_geometry() {
    let make_loop = |target_path: &str| SweepLoopNode {
        id: "classify_loop".into(),
        label: "Classify".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("p", target_path, 1.0, 2.0, 2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };

    // SpectralOnly paths
    for path in [
        "k_sampling.k_z",
        "eigen.k_vector[2]",
        "frequency_hz",
        "drive.frequency_hz",
        "rf_drive_amplitude",
        "small_signal_excitation",
    ] {
        assert_eq!(
            classify_sweep_invalidation_scope(&make_loop(path)).expect(path),
            SweepInvalidationScope::SpectralOnly,
            "path {path} should be SpectralOnly"
        );
    }

    // EquilibriumFixedMesh paths
    for path in [
        "interactions.zeeman.field_a_per_m[0]",
        "zeeman.b_ext[0]",
        "material.ms",
        "dmi.d_j_per_m2",
        "anisotropy.ku1",
        "current_density[0]",
        "temperature",
        "b_ext[1]",
        "h_ext[2]",
    ] {
        assert_eq!(
            classify_sweep_invalidation_scope(&make_loop(path)).expect(path),
            SweepInvalidationScope::EquilibriumFixedMesh,
            "path {path} should be EquilibriumFixedMesh"
        );
    }

    // GeometryAndMesh paths
    for path in [
        "geometry.width_m",
        "mesh.hmax",
        "objects.waveguide.size[0]",
        "objects.disk.radius_m",
        "objects.film.thickness",
        "objects.wg.transform.translation[0]",
        "regions.core.bounds[0]",
    ] {
        assert_eq!(
            classify_sweep_invalidation_scope(&make_loop(path)).expect(path),
            SweepInvalidationScope::GeometryAndMesh,
            "path {path} should be GeometryAndMesh"
        );
    }

    // Unknown or empty paths MUST fail closed
    for bad in ["", "   ", "unknown.custom_field", "mesh."] {
        assert!(
            classify_sweep_invalidation_scope(&make_loop(bad)).is_err(),
            "bad path '{bad}' must fail closed"
        );
    }

    // Nested depth 4 succeeds and propagates maximum severity (GeometryAndMesh)
    let level4 = make_loop("objects.wg.thickness_m");
    let mut level3 = make_loop("material.ms");
    level3.id = "l3".into();
    level3.axes[0].name = "p3".into();
    level3.children = vec![StudyPipelineNode::Sweep(level4)];
    let mut level2 = make_loop("interactions.zeeman.field_a_per_m[0]");
    level2.id = "l2".into();
    level2.axes[0].name = "p2".into();
    level2.children = vec![StudyPipelineNode::Sweep(level3)];
    let mut level1 = make_loop("frequency_hz");
    level1.id = "l1".into();
    level1.axes[0].name = "p1".into();
    level1.children = vec![StudyPipelineNode::Sweep(level2)];
    assert_eq!(
        classify_sweep_invalidation_scope(&level1).expect("depth 4 is legal"),
        SweepInvalidationScope::GeometryAndMesh
    );

    // Depth 5 MUST fail closed
    let mut level0 = make_loop("frequency_hz");
    level0.id = "l0".into();
    level0.axes[0].name = "p0".into();
    level0.children = vec![StudyPipelineNode::Sweep(level1)];
    assert!(
        classify_sweep_invalidation_scope(&level0).is_err(),
        "depth 5 must fail closed"
    );
}

#[test]
fn zip_combinator_rejects_mismatched_axis_lengths_and_product_orders_row_major() {
    // Zip mismatched lengths -> fail closed
    let bad_zip = SweepLoopNode {
        id: "bad_zip".into(),
        label: "Bad Zip".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            linspace_axis("B_x", "interactions.zeeman.field_a_per_m[0]", 0.0, 10.0, 3),
            linspace_axis("B_y", "interactions.zeeman.field_a_per_m[1]", 0.0, 10.0, 4),
        ],
        combinator: SweepCombinator::Zip,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };
    assert!(expand_sweep_execution_dag(&bad_zip).is_err());

    // Zip equal lengths -> 3 cases
    let mut good_zip = bad_zip.clone();
    good_zip.id = "good_zip".into();
    good_zip.axes[1] = linspace_axis("B_y", "interactions.zeeman.field_a_per_m[1]", 100.0, 200.0, 3);
    let zip_dag = expand_sweep_execution_dag(&good_zip).expect("equal zip should succeed");
    assert_eq!(zip_dag.cases.len(), 3);
    assert_eq!(zip_dag.cases[0].case_id, "case_0000");
    assert_eq!(zip_dag.cases[2].case_id, "case_0002");
    assert!((zip_dag.cases[1].axis_values_si["B_x"] - 5.0).abs() < 1e-12);
    assert!((zip_dag.cases[1].axis_values_si["B_y"] - 150.0).abs() < 1e-12);

    // Product row-major ordering (2 x 3 = 6 cases)
    let product = SweepLoopNode {
        id: "prod_2d".into(),
        label: "2D Product".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            linspace_axis("A", "interactions.zeeman.field_a_per_m[0]", 10.0, 20.0, 2),
            linspace_axis("B", "interactions.zeeman.field_a_per_m[1]", 1.0, 3.0, 3),
        ],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };
    let prod_dag = expand_sweep_execution_dag(&product).expect("product DAG should expand");
    assert_eq!(prod_dag.cases.len(), 6);
    assert_eq!(prod_dag.effective_max_parallelism, 6);
    let expected = [
        ("case_0000_0000", 10.0, 1.0),
        ("case_0000_0001", 10.0, 2.0),
        ("case_0000_0002", 10.0, 3.0),
        ("case_0001_0000", 20.0, 1.0),
        ("case_0001_0001", 20.0, 2.0),
        ("case_0001_0002", 20.0, 3.0),
    ];
    for (idx, (expected_id, exp_a, exp_b)) in expected.iter().enumerate() {
        assert_eq!(prod_dag.cases[idx].case_index, idx as u32);
        assert_eq!(prod_dag.cases[idx].case_id, *expected_id);
        assert!((prod_dag.cases[idx].axis_values_si["A"] - exp_a).abs() < 1e-12);
        assert!((prod_dag.cases[idx].axis_values_si["B"] - exp_b).abs() < 1e-12);
    }
}

#[test]
fn pipelined_continuation_validation_and_limits_fail_closed() {
    // 1. No downstream consumer after sequential_prefix_until_stage_id -> fail closed
    let no_consumer = SweepLoopNode {
        id: "no_consumer".into(),
        label: "No Consumer".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("B_x", "zeeman.field[0]", 0.0, 10.0, 3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "eq".into(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };
    assert!(expand_sweep_execution_dag(&no_consumer).is_err());

    // 2. Non-spectral stateful downstream stage (Run) -> fail closed
    let mut bad_consumer = no_consumer.clone();
    bad_consumer.id = "bad_consumer".into();
    bad_consumer.children.push(primitive_node(
        "dyn",
        StudyPrimitiveStageKind::Run,
        BTreeMap::new(),
    ));
    assert!(expand_sweep_execution_dag(&bad_consumer).is_err());

    // 3. Downstream carry_port feeding back into next case -> fail closed
    let mut bad_carry = no_consumer.clone();
    bad_carry.id = "bad_carry".into();
    bad_carry.children.push(primitive_node(
        "eigen",
        StudyPrimitiveStageKind::Eigenmodes,
        BTreeMap::new(),
    ));
    bad_carry.state_policy = SweepStatePolicy::PipelinedContinuation {
        carry_ports: vec![PortCarryRule {
            from_stage_id: "eigen".into(),
            from_port: "modes".into(),
            to_stage_id: "eq".into(),
            to_port: "initial_state".into(),
        }],
        rollback_supervisor: None,
        sequential_prefix_until_stage_id: "eq".into(),
    };
    assert!(expand_sweep_execution_dag(&bad_carry).is_err());

    // 4. Multiple downstream spectral consumers fan out independently from prefix
    let mut multi_consumer = bad_carry;
    multi_consumer.id = "multi_consumer".into();
    multi_consumer.state_policy = SweepStatePolicy::PipelinedContinuation {
        carry_ports: vec![PortCarryRule {
            from_stage_id: "eq".into(),
            from_port: "final_state".into(),
            to_stage_id: "eq".into(),
            to_port: "initial_state".into(),
        }],
        rollback_supervisor: None,
        sequential_prefix_until_stage_id: "eq".into(),
    };
    multi_consumer.children.push(primitive_node(
        "fresp",
        StudyPrimitiveStageKind::FrequencyResponse,
        BTreeMap::new(),
    ));
    let multi_dag = expand_sweep_execution_dag(&multi_consumer).expect("multi spectral consumer");
    assert_eq!(multi_dag.predecessors_of("case_0001::eq"), vec!["case_0000::eq"]);
    assert_eq!(multi_dag.predecessors_of("case_0001::eigen"), vec!["case_0001::eq"]);
    assert_eq!(multi_dag.predecessors_of("case_0001::fresp"), vec!["case_0001::eq"]);

    // 5. Total case limit > 10_000 fails closed
    let too_many = SweepLoopNode {
        id: "too_many".into(),
        label: "Too Many".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![
            linspace_axis("A", "zeeman.field[0]", 0.0, 1.0, 101),
            linspace_axis("B", "zeeman.field[1]", 0.0, 1.0, 100),
        ],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Independent {
            seed: SweepInitialStateSeed::AuthoredInitialState,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };
    assert!(expand_sweep_execution_dag(&too_many).is_err());

    // 6. Multi-stage Continuation chains case_{i-1}::last_stage -> case_{i}::first_stage
    let two_stage_cont = SweepLoopNode {
        id: "two_stage_cont".into(),
        label: "Two Stage Cont".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("B_x", "zeeman.field[0]", 1.0, 0.0, 3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            primitive_node("relax", StudyPrimitiveStageKind::Relax, BTreeMap::new()),
            primitive_node("run", StudyPrimitiveStageKind::Run, BTreeMap::new()),
        ],
    };
    let cont_dag = expand_sweep_execution_dag(&two_stage_cont).expect("two stage continuation");
    assert_eq!(cont_dag.effective_max_parallelism, 1);
    assert_eq!(
        cont_dag.clamping_reason.as_deref(),
        Some("pure_continuation_chain_serial")
    );
    assert_eq!(cont_dag.predecessors_of("case_0000::run"), vec!["case_0000::relax"]);
    assert_eq!(cont_dag.predecessors_of("case_0001::relax"), vec!["case_0000::run"]);
    assert_eq!(cont_dag.predecessors_of("case_0001::run"), vec!["case_0001::relax"]);
}

#[test]
fn carry_port_guards_and_nested_continuation_and_stage_id_hygiene_fail_closed() {
    // 1. Independent rejects ANY non-null/non-empty carry_from_port or carry_port payload
    for (key, val) in [
        ("carry_from_port", json!("eq::final_state")),
        (
            "carry_from_port",
            json!({ "from_stage_id": "eq", "from_port": "final_state" }),
        ),
        (
            "carry_port",
            json!({ "from_stage_id": "eq", "to_stage_id": "eq" }),
        ),
    ] {
        let loop_node = SweepLoopNode {
            id: "indep_carry".into(),
            label: "Indep Carry".into(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![linspace_axis("B_x", "zeeman.field[0]", 0.0, 10.0, 3)],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::Independent {
                seed: SweepInitialStateSeed::AuthoredInitialState,
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![primitive_node(
                "eq",
                StudyPrimitiveStageKind::Relax,
                BTreeMap::from([(key.into(), val.clone())]),
            )],
        };
        assert!(
            expand_sweep_execution_dag(&loop_node).is_err(),
            "Independent must reject {key}={val}"
        );
    }

    // 2. PipelinedContinuation rejects downstream spectral consumer requesting inter-case carry
    for (key, val) in [
        ("carry_from_port", json!("eigen::modes")),
        (
            "carry_port",
            json!({ "from_stage_id": "eigen", "from_port": "modes" }),
        ),
        ("initial_state", json!("previous_step_equilibrium")),
    ] {
        let loop_node = SweepLoopNode {
            id: "pipe_stateful_consumer".into(),
            label: "Stateful Consumer".into(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![linspace_axis("B_x", "zeeman.field[0]", 0.0, 10.0, 3)],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::PipelinedContinuation {
                carry_ports: vec![PortCarryRule {
                    from_stage_id: "eq".into(),
                    from_port: "final_state".into(),
                    to_stage_id: "eq".into(),
                    to_port: "initial_state".into(),
                }],
                rollback_supervisor: None,
                sequential_prefix_until_stage_id: "eq".into(),
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![
                primitive_node("eq", StudyPrimitiveStageKind::Relax, BTreeMap::new()),
                primitive_node(
                    "eigen",
                    StudyPrimitiveStageKind::Eigenmodes,
                    BTreeMap::from([(key.into(), val.clone())]),
                ),
            ],
        };
        assert!(
            expand_sweep_execution_dag(&loop_node).is_err(),
            "PipelinedContinuation must reject downstream consumer carrying state via {key}={val}"
        );
    }

    // 3. Outer Continuation wrapping a nested sweep with non-empty carry_ports must fail closed
    let inner = SweepLoopNode {
        id: "inner_field".into(),
        label: "Inner Field".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("B_x", "zeeman.field[0]", 0.0, 10.0, 3)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![primitive_node(
            "eq",
            StudyPrimitiveStageKind::Relax,
            BTreeMap::new(),
        )],
    };
    let outer_bad_carry = SweepLoopNode {
        id: "outer_cont".into(),
        label: "Outer Cont".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("theta", "interactions.zeeman.angle_rad", 0.0, 1.0, 2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::Continuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![StudyPipelineNode::Sweep(inner)],
    };
    assert!(
        expand_sweep_execution_dag(&outer_bad_carry).is_err(),
        "outer Continuation wrapping nested sweep with explicit carry_ports must fail closed"
    );

    // 4. Child PrimitiveStageNode with empty, untrimmed, or '::'-containing id fails closed
    for bad_stage_id in ["", "   ", " eq", "eq::nested"] {
        let bad_stage_loop = SweepLoopNode {
            id: "bad_stage_id_loop".into(),
            label: "Bad Stage ID".into(),
            enabled: true,
            notes: None,
            source: None,
            axes: vec![linspace_axis("B_x", "zeeman.field[0]", 0.0, 10.0, 2)],
            combinator: SweepCombinator::Product,
            state_policy: SweepStatePolicy::Independent {
                seed: SweepInitialStateSeed::AuthoredInitialState,
            },
            invalidation_scope: None,
            field_retention: ModalFieldRetentionPolicy::default(),
            adaptive_bisection: None,
            compute_routing: None,
            children: vec![primitive_node(
                bad_stage_id,
                StudyPrimitiveStageKind::Relax,
                BTreeMap::new(),
            )],
        };
        assert!(
            expand_sweep_execution_dag(&bad_stage_loop).is_err(),
            "stage id '{bad_stage_id}' must be rejected fail-closed"
        );
    }
}


fn pipelined_frequency_scan(values: serde_json::Value, method: Option<&str>) -> SweepLoopNode {
    let mut payload = BTreeMap::from([("frequency_values_hz".into(), values)]);
    if let Some(method) = method {
        payload.insert("frequency_solver_method".into(), json!(method));
    }
    SweepLoopNode {
        id: "field_scan".into(),
        label: "Field scan".into(),
        enabled: true,
        notes: None,
        source: None,
        axes: vec![linspace_axis("B", "b_ext[0]", 0.01, 0.02, 2)],
        combinator: SweepCombinator::Product,
        state_policy: SweepStatePolicy::PipelinedContinuation {
            carry_ports: vec![PortCarryRule {
                from_stage_id: "eq".into(),
                from_port: "final_state".into(),
                to_stage_id: "eq".into(),
                to_port: "initial_state".into(),
            }],
            rollback_supervisor: None,
            sequential_prefix_until_stage_id: "eq".into(),
        },
        invalidation_scope: None,
        field_retention: ModalFieldRetentionPolicy::default(),
        adaptive_bisection: None,
        compute_routing: None,
        children: vec![
            primitive_node("eq", StudyPrimitiveStageKind::Relax, BTreeMap::new()),
            primitive_node("rf", StudyPrimitiveStageKind::FrequencyResponse, payload),
        ],
    }
}

#[test]
fn pipelined_frequency_bands_preserve_grid_and_continuation() {
    use fullmag_plan::sweep_invalidation::slice_sweep_frequency_band;

    let frequencies: Vec<f64> = (0..=300).map(|i| 1e9 + f64::from(i) * 1e7).collect();
    let node = pipelined_frequency_scan(json!(frequencies), None);
    let dag = expand_sweep_execution_dag(&node).unwrap();
    assert_eq!(dag.cases.len(), 2);
    assert_eq!(dag.dag_nodes.len(), 6);
    assert_eq!(dag.effective_max_parallelism, 4);
    assert_eq!(dag.predecessors_of("case_0001::eq"), vec!["case_0000::eq"]);
    let mut ids = std::collections::BTreeSet::new();
    for case_index in 0..2 {
        let case_nodes: Vec<_> = dag
            .dag_nodes
            .iter()
            .filter(|n| n.case_index == case_index && n.stage_id == "rf")
            .collect();
        assert_eq!(case_nodes.len(), 2);
        let mut reconstructed = Vec::new();
        for (index, band_node) in case_nodes.iter().enumerate() {
            assert!(ids.insert(band_node.node_id.clone()));
            assert!(band_node.node_id.is_ascii() && band_node.node_id.len() <= 128);
            assert_eq!(
                band_node.predecessors,
                vec![format!("case_{case_index:04}::eq")]
            );
            let band = band_node.frequency_band.as_ref().unwrap();
            assert_eq!(
                (band.start_index, band.end_index_exclusive, band.total_count),
                if index == 0 {
                    (0, 151, 301)
                } else {
                    (151, 301, 301)
                }
            );
            let StudyPipelineNode::Primitive(stage) = &node.children[1] else {
                panic!("expected primitive")
            };
            let sliced = slice_sweep_frequency_band(&stage.payload, band).unwrap();
            reconstructed.extend(
                sliced["frequency_values_hz"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_f64().unwrap()),
            );
        }
        assert_eq!(reconstructed, frequencies);
    }
}

#[test]
fn pooled_frequency_fanout_is_bounded_before_materializing_visits() {
    use fullmag_plan::sweep_invalidation::expand_sweep_execution_dag_for_pool;

    // One relaxation and three bands per visit. A pilot still knows how
    // many field visits were requested, but needs only the first four nodes.
    let mut node = pipelined_frequency_scan(json!([1.0, 2.0, 3.0]), None);
    let expand = |n: &SweepLoopNode, limit, pilot| {
        expand_sweep_execution_dag_for_pool(n, Some(1), limit, pilot)
    };
    assert_eq!(expand(&node, 8, false).unwrap().dag_nodes.len(), 8);
    assert!(expand(&node, 7, false).is_err());
    assert!(expand(&node, 3, true).is_err());
    node.axes = vec![linspace_axis("B", "b_ext[0]", 0.01, 0.02, 10_000)];
    let pilot = expand(&node, 4, true).unwrap();
    assert_eq!(pilot.cases.len(), 10_000);
    assert_eq!(pilot.dag_nodes.len(), 4);
    assert!(pilot.dag_nodes.iter().all(|n| n.case_index == 0));
    assert!(expand(&node, 1_000, false).is_err());
    assert!(expand(&node, 2, true).is_err());
}

#[test]
fn frequency_bands_respect_index_capacity_and_preserve_every_sample() {
    use fullmag_plan::sweep_invalidation::{
        expand_sweep_execution_dag_with_frequency_band_limit, slice_sweep_frequency_band,
    };

    for (count, limit, sizes) in [
        (1, None, vec![1]),
        (150, None, vec![150]),
        (151, None, vec![151]),
        (151, Some(76), vec![76, 75]),
        (252, None, vec![252]),
        (253, None, vec![127, 126]),
        (301, None, vec![151, 150]),
    ] {
        let frequencies: Vec<_> = (0..count).map(|i| 1e9 + f64::from(i) * 1e7).collect();
        let node = pipelined_frequency_scan(json!(frequencies), None);
        let StudyPipelineNode::Primitive(stage) = &node.children[1] else {
            panic!("expected an RF stage")
        };
        let dag = expand_sweep_execution_dag_with_frequency_band_limit(&node, limit).unwrap();
        for case in 0..2 {
            let mut observed = Vec::new();
            let mut lengths = Vec::new();
            for entry in dag.dag_nodes.iter().filter(|n| n.case_index == case && n.stage_id == "rf") {
                let band = entry.frequency_band.as_ref().unwrap();
                assert_eq!(band.start_index, observed.len());
                let payload = slice_sweep_frequency_band(&stage.payload, band).unwrap();
                let values = payload["frequency_values_hz"].as_array().unwrap();
                lengths.push(values.len());
                observed.extend(values.iter().map(|value| value.as_f64().unwrap()));
            }
            assert_eq!(lengths, sizes);
            assert_eq!(observed, frequencies);
        }
    }
}

#[test]
fn frequency_bands_support_csv_scalar_direct_and_resource_limits() {
    use fullmag_plan::sweep_invalidation::{
        expand_sweep_execution_dag_with_frequency_band_limit, slice_sweep_frequency_band,
    };

    for values in [json!("1e9, 2e9, 3e9"), json!([1e9, 2e9, 3e9])] {
        let node = pipelined_frequency_scan(values, Some("lagrange_direct_fp32"));
        let dag = expand_sweep_execution_dag_with_frequency_band_limit(&node, Some(99)).unwrap();
        let bands: Vec<_> = dag
            .dag_nodes
            .iter()
            .filter(|n| n.stage_id == "rf")
            .map(|n| n.frequency_band.as_ref().unwrap())
            .collect();
        assert_eq!(bands.len(), 6);
        assert!(bands
            .iter()
            .all(|b| b.end_index_exclusive - b.start_index == 1));
        let StudyPipelineNode::Primitive(stage) = &node.children[1] else {
            panic!("expected primitive")
        };
        assert_eq!(
            slice_sweep_frequency_band(&stage.payload, bands[1]).unwrap()["frequency_values_hz"],
            json!([2e9])
        );
    }
    let node = pipelined_frequency_scan(json!(2e9), None);
    let dag = expand_sweep_execution_dag_with_frequency_band_limit(&node, Some(2)).unwrap();
    let rf = dag.dag_nodes.iter().find(|n| n.stage_id == "rf").unwrap();
    assert_eq!(rf.node_id, "case_0000::rf");
    assert_eq!(rf.frequency_band.as_ref().unwrap().total_count, 1);
    assert!(expand_sweep_execution_dag_with_frequency_band_limit(&node, Some(0)).is_err());

    let node = pipelined_frequency_scan(json!("1,2,3,4,5"), None);
    let dag = expand_sweep_execution_dag_with_frequency_band_limit(&node, Some(2)).unwrap();
    let sizes: Vec<_> = dag
        .dag_nodes
        .iter()
        .filter(|n| n.case_index == 0 && n.stage_id == "rf")
        .map(|n| {
            let b = n.frequency_band.as_ref().unwrap();
            b.end_index_exclusive - b.start_index
        })
        .collect();
    assert_eq!(sizes, vec![2, 2, 1]);
}

#[test]
fn frequency_bands_do_not_split_non_pipelined_or_axis_mutated_stages() {
    let mut node = pipelined_frequency_scan(json!("1,2,3"), None);
    node.state_policy = SweepStatePolicy::Independent {
        seed: SweepInitialStateSeed::AuthoredInitialState,
    };
    let dag =
        fullmag_plan::sweep_invalidation::expand_sweep_execution_dag_with_frequency_band_limit(
            &node,
            Some(1),
        )
        .unwrap();
    assert_eq!(dag.dag_nodes.len(), 4);
    assert!(dag.dag_nodes.iter().all(|n| n.frequency_band.is_none()));

    let mut node = pipelined_frequency_scan(json!("1,2,3"), None);
    node.axes = vec![linspace_axis("f", "frequency_hz", 1e9, 2e9, 2)];
    let dag =
        fullmag_plan::sweep_invalidation::expand_sweep_execution_dag_with_frequency_band_limit(
            &node,
            Some(1),
        )
        .unwrap();
    assert_eq!(dag.dag_nodes.len(), 4);
    assert!(dag.dag_nodes.iter().all(|n| n.frequency_band.is_none()));
}

#[test]
fn frequency_band_validation_and_shard_ids_are_safe() {
    use fullmag_plan::sweep_invalidation::{
        expand_sweep_execution_dag_with_frequency_band_limit, slice_sweep_frequency_band,
        SweepFrequencyBand,
    };

    for values in [
        json!([]),
        json!([1.0, 0.0]),
        json!("1e9,garbage"),
        json!([true]),
    ] {
        let node = pipelined_frequency_scan(values, None);
        assert!(expand_sweep_execution_dag_with_frequency_band_limit(&node, None).is_err());
    }

    let node = pipelined_frequency_scan(json!([1.0, 2.0]), None);
    let StudyPipelineNode::Primitive(stage) = &node.children[1] else {
        panic!("expected primitive")
    };
    for band in [
        SweepFrequencyBand {
            start_index: 0,
            end_index_exclusive: 1,
            total_count: 3,
        },
        SweepFrequencyBand {
            start_index: 1,
            end_index_exclusive: 1,
            total_count: 2,
        },
        SweepFrequencyBand {
            start_index: 0,
            end_index_exclusive: 3,
            total_count: 2,
        },
    ] {
        assert!(slice_sweep_frequency_band(&stage.payload, &band).is_err());
    }

    let mut node = node;
    let StudyPipelineNode::Primitive(stage) = &mut node.children[1] else {
        panic!("expected primitive")
    };
    stage.id = "częstotliwość".into();
    let dag = expand_sweep_execution_dag_with_frequency_band_limit(&node, None).unwrap();
    let ids: std::collections::BTreeSet<_> = dag
        .dag_nodes
        .iter()
        .filter(|n| n.stage_id == "częstotliwość")
        .map(|n| n.node_id.as_str())
        .collect();
    assert_eq!(ids.len(), 2);
    assert!(ids.iter().all(|id| id.is_ascii() && id.len() <= 128));
}
