use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, BoxFaceSelectorIR,
    ConstraintActivationIR, CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR,
    CouplingKindIR, CouplingParametersIR, DiscretizationHintsIR, DynamicsIR,
    EmptySelectionPolicyIR, EnergyTermIR, ExchangeBiasAfModelIR, ExchangeBiasInterfaceIR,
    ExecutionMode, ExecutionPrecision, ExternalCircuitIR, ExternalCircuitTopologyIR,
    FdmDemagHintsIR, FdmGridHintsIR, FdmHintsIR, FieldOrientationIR, FrozenReferencePolicyIR,
    FrozenSpinsIR, GeometryEntryIR, GeometryIR, HysteresisStorageIR, InactiveSelectionPolicyIR,
    InitialMagnetizationIR, InterfacialAnisotropyIR, MagnetIR, MagnetizationConstraintIR,
    MaterialIR, MeasurementAxisIR, MultilayerAxisIR, OutputIR, ProblemIR, RegionIR,
    RelaxStopIR, RelaxationAlgorithmIR, SamplingIR, SelectionExprIR,
    SelectionMembershipPolicyIR, SettlePipelineIR, SettleStepIR, StudyIR, SurfaceSelectorIR,
    TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR, FROZEN_SPINS_SCHEMA_VERSION,
};
use fullmag_plan::mtj::{
    ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH, ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN,
    ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS, ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED,
    ERR_MTJ_STRICT_GPU_RESIDENCY_VIOLATION, ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE,
};
use fullmag_plan::plan;
use fullmag_runner::hysteresis::HysteresisPoint;
use fullmag_runner::{run_problem, RunResult, RunStatus};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fullmag-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test directory");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn saf_two_layer_base_problem(equal_dz: bool, with_demag: bool) -> ProblemIR {
    let (rl_center_z, rl_thickness) = if equal_dz {
        (3.5e-9, 2.0e-9)
    } else {
        (4.125e-9, 2.6e-9)
    };
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m1_1_saf_b1".to_string();
    ir.regions = vec![
        RegionIR {
            name: "pl_reg".to_string(),
            geometry: "pl".to_string(),
        },
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
    ];
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 2.0e-9],
                }),
                by: [0.0, 0.0, 1.0e-9],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, rl_thickness],
                }),
                by: [0.0, 0.0, rl_center_z],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "CoFe30".to_string(),
            saturation_magnetisation: 1.25e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.01,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.008,
            ..Default::default()
        },
    ];
    ir.magnets = vec![
        MagnetIR {
            name: "pl".to_string(),
            object_id: Some("pl".to_string()),
            region: "pl_reg".to_string(),
            material: "CoFe30".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, -1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = if with_demag {
        vec![EnergyTermIR::Exchange, EnergyTermIR::Demag { realization: Default::default() }]
    } else {
        vec![EnergyTermIR::Exchange]
    };
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, 2.0e-9],
            default_cell: Some([5.0e-9, 5.0e-9, 2.0e-9]),
            per_magnet: if equal_dz {
                None
            } else {
                Some(BTreeMap::from([
                    (
                        "pl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, 2.0e-9],
                        },
                    ),
                    (
                        "rl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, rl_thickness],
                        },
                    ),
                ]))
            },
            demag: if with_demag {
                Some(FdmDemagHintsIR {
                    strategy: "multilayer_convolution".to_string(),
                    mode: "three_d".to_string(),
                    fft_backend: "auto".to_string(),
                    common_cells: None,
                    common_cells_xy: None,
                    common_cell_size: None,
                })
            } else {
                None
            },
            boundary_correction: None,
            boundary_phi_floor: None,
            boundary_delta_min: None,
            projection_policy: None,
        }),
        fem: None,
        hybrid: None,
    });
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.mtj_schema_version = Some("1.0.0".to_string());
    ir.couplings = vec![CouplingIR {
        coupling_id: "saf_rkky".to_string(),
        kind: CouplingKindIR::InterlayerExchange,
        source: CouplingEndpointIR::Surface {
            object: "pl".to_string(),
            selector: "auto_facing".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "rl".to_string(),
            selector: "auto_facing".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::InterlayerExchange {
            binding: None,
            j1: -0.65e-3,
            j2: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    }];
    ir.exchange_bias_interfaces = vec![ExchangeBiasInterfaceIR {
        id: "eb_pl".to_string(),
        schema_version: "mtj_exchange_bias.v1".to_string(),
        formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::BoxFace {
            object_id: "pl".to_string(),
            face: BoxFaceSelectorIR::Bottom,
        },
        j_eb: 0.81e-3,
        k_rot: 0.0,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    ir
}

fn with_runtime_device(mut ir: ProblemIR, device: &str) -> ProblemIR {
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({
            "device": device,
            "device_index": if device == "cuda" { serde_json::json!(0) } else { serde_json::Value::Null },
        }),
    );
    ir
}

fn add_combined_mtj_terms(ir: &mut ProblemIR) {
    ir.couplings[0].parameters = CouplingParametersIR::InterlayerExchange {
        binding: None,
        j1: -0.65e-3,
        j2: Some(-0.08e-3),
    };
    ir.exchange_bias_interfaces[0].k_rot = 0.12e-3;
    ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
        id: "ipma_rl".to_string(),
        schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
        formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::AxialCap {
            object_id: "rl".to_string(),
            cap: AxialCapSelectorIR::Top,
        },
        k_s: 0.45e-3,
        vcma_xi: 0.0,
        barrier_thickness: None,
        normal: [0.0, 0.0, 1.0],
        tunnel_barrier_id: None,
        enabled: true,
    }];
}

fn analytical_b1_saf_equilibrium_my(field_mt: f64) -> (f64, f64) {
    // Exact 2-macrospin SAF equilibrium with 1-degree symmetry-breaking field tilt:
    // E(t1, t2)/A = -mt1*B*cos(t1 - tilt) - mt2*B*cos(t2 - tilt) - Jeb*cos(t1) + |J1|*cos(t1 - t2)
    let mt1: f64 = 1.25e6 * 2.0e-9;
    let mt2: f64 = 1.10e6 * 2.6e-9;
    let j1_abs: f64 = 0.65e-3;
    let j_eb: f64 = 0.81e-3;
    let tilt = 1.0_f64.to_radians();
    let b = field_mt * 1.0e-3;
    let mut t1 = 0.0_f64;
    let mut t2 = std::f64::consts::PI;
    for _ in 0..200_000 {
        let d1 = mt1 * b * (t1 - tilt).sin() + j_eb * t1.sin() - j1_abs * (t1 - t2).sin();
        let d2 = mt2 * b * (t2 - tilt).sin() + j1_abs * (t1 - t2).sin();
        t1 -= 50.0 * d1;
        t2 -= 50.0 * d2;
    }
    (t1.cos(), t2.cos())
}

fn analytical_b1_saf_hessian_roots_mt() -> (f64, f64) {
    // 2-macrospin AP Hessian det((m1t1*B + Jeb + |J1|)*(-m2t2*B + |J1|) - |J1|^2) = 0
    let mt1: f64 = 1.25e6 * 2.0e-9; // 2.50e-3 A
    let mt2: f64 = 1.10e6 * 2.6e-9; // 2.86e-3 A
    let j1_abs: f64 = 0.65e-3; // J/m^2
    let j_eb: f64 = 0.81e-3; // J/m^2
    let a = mt1 * mt2;
    let b = mt2 * (j_eb + j1_abs) - mt1 * j1_abs;
    let c = -j_eb * j1_abs;
    let disc = (b * b - 4.0 * a * c).sqrt();
    let b_plus_t = (-b + disc) / (2.0 * a);
    let b_minus_t = (-b - disc) / (2.0 * a);
    (b_plus_t * 1.0e3, b_minus_t * 1.0e3)
}

fn make_b1_hysteresis_study(field_values_mt: Vec<f64>, use_direct_minimizer: bool) -> StudyIR {
    let tilt = 1.0_f64.to_radians();
    let settle_step = if use_direct_minimizer {
        SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 1.0,
            energy_tolerance: 1.0e-22,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        }
    } else {
        SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 20.0,
            max_steps: 12_000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: Some(2.0e-12),
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        }
    };
    StudyIR::Hysteresis {
        field_min_mT: None,
        field_max_mT: None,
        field_step_mT: None,
        field_values_mT: Some(field_values_mt),
        field_unit_provenance: None,
        direction: None,
        orientation: Some(FieldOrientationIR::Global {
            vector: [tilt.sin(), tilt.cos(), 0.0],
        }),
        measurement_axis: MeasurementAxisIR::field_axis(),
        angular_family: None,
        initial_protocol: "as_authored".to_string(),
        initial_state_ref: None,
        saturation: None,
        branch_mode: "virgin_curve".to_string(),
        settle_pipeline: Some(SettlePipelineIR::Sequence {
            steps: vec![settle_step],
        }),
        storage: Some(HysteresisStorageIR {
            scalar_history: true,
            magnetization: "none".to_string(),
            every_n: 1,
            key_events: false,
            key_event_threshold_dm: 0.02,
        }),
        field_schedule: None,
        schedule_refinements: None,
        adaptive_refinement: None,
        auto_field_schedule: None,
        minor_loops: None,
        record_electrical: false,
        per_layer_magnetization: true,
        dc_bias_current: 0.0,
        circuit_id: None,
        bias_field_mT: None,
        dynamics: None,
        supervisor: None,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1.0e-13,
            }],
        },
    }
}

#[test]
fn benchmark_b1_saf_spin_flop_hysteresis_cpu() {
    let (b_plus_mt, b_minus_mt) = analytical_b1_saf_hessian_roots_mt();
    assert!((b_plus_mt - 146.367).abs() < 0.05, "B+={b_plus_mt}");
    assert!((b_minus_mt + 503.094).abs() < 0.05, "B-={b_minus_mt}");

    // Positive spin-flop excursion from zero-field AP
    let mut pos_problem = with_runtime_device(saf_two_layer_base_problem(false, false), "cpu");
    pos_problem.study = make_b1_hysteresis_study(
        vec![0.0, 60.0, 120.0, 138.0, 145.0, 152.0, 165.0, 220.0],
        false,
    );
    let pos_dir = TempDirGuard::new("b1-pos");
    let pos_res = run_problem(&pos_problem, 0.0, pos_dir.path()).expect("B1 pos hysteresis run");
    assert_eq!(pos_res.status, RunStatus::Completed);
    let pos_points: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(pos_dir.path().join("hysteresis_points.json"))
            .expect("read pos hysteresis_points.json"),
    )
    .expect("parse pos hysteresis_points.json");
    assert_eq!(pos_points.len(), 8);
    for point in &pos_points {
        let layers = point
            .per_layer_m_avg
            .as_ref()
            .expect("per_layer_m_avg must be populated for FdmMultilayer");
        assert!(layers.contains_key("pl"));
        assert!(layers.contains_key("rl"));
    }

    let p0_layers = pos_points[0].per_layer_m_avg.as_ref().unwrap();
    assert!(
        p0_layers["pl"][1] > 0.99 && p0_layers["rl"][1] < -0.99,
        "0 mT ground state must be AP: pl={:?} rl={:?}",
        p0_layers["pl"],
        p0_layers["rl"]
    );
    let p_120 = pos_points[2].per_layer_m_avg.as_ref().unwrap();
    assert!(
        p_120["rl"][1] < -0.90,
        "120 mT must still remain in AP branch prior to B+={b_plus_mt:.1} mT: rl={:?}",
        p_120["rl"]
    );
    let p_220 = pos_points[7].per_layer_m_avg.as_ref().unwrap();
    assert!(
        p_220["rl"][1] > 0.0,
        "220 mT must have completed positive spin-flop (RL flipped toward +y): rl={:?}",
        p_220["rl"]
    );
    for point in &pos_points {
        let layers = point.per_layer_m_avg.as_ref().unwrap();
        let (exp_pl_y, exp_rl_y) = analytical_b1_saf_equilibrium_my(point.field_value_mT);
        assert!(
            (layers["pl"][1] - exp_pl_y).abs() <= 0.025
                && (layers["rl"][1] - exp_rl_y).abs() <= 0.025,
            "positive B={} mT mismatch vs 2-macrospin analytical curve: got pl_y={:.4} rl_y={:.4}, expected pl_y={:.4} rl_y={:.4}",
            point.field_value_mT,
            layers["pl"][1],
            layers["rl"][1],
            exp_pl_y,
            exp_rl_y,
        );
    }
    let pos_flop_point = pos_points
        .iter()
        .find(|p| p.per_layer_m_avg.as_ref().unwrap()["rl"][1] > -0.85)
        .expect("positive spin-flop onset must occur");
    assert!(
        (pos_flop_point.field_value_mT - b_plus_mt).abs() <= 10.0,
        "positive spin-flop onset at {} mT should match analytical B+={b_plus_mt:.1} mT",
        pos_flop_point.field_value_mT
    );

    // Negative spin-flop excursion from zero-field AP
    let mut neg_problem = with_runtime_device(saf_two_layer_base_problem(false, false), "cpu");
    neg_problem.study = make_b1_hysteresis_study(
        vec![0.0, -250.0, -450.0, -485.0, -505.0, -525.0, -560.0, -650.0],
        false,
    );
    let neg_dir = TempDirGuard::new("b1-neg");
    let neg_res = run_problem(&neg_problem, 0.0, neg_dir.path()).expect("B1 neg hysteresis run");
    assert_eq!(neg_res.status, RunStatus::Completed);
    let neg_points: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(neg_dir.path().join("hysteresis_points.json"))
            .expect("read neg hysteresis_points.json"),
    )
    .expect("parse neg hysteresis_points.json");
    let p_neg_450 = neg_points[2].per_layer_m_avg.as_ref().unwrap();
    assert!(
        p_neg_450["pl"][1] > 0.90 && p_neg_450["rl"][1] < -0.95,
        "-450 mT must stay pinned in AP branch before B-={b_minus_mt:.1} mT: pl={:?} rl={:?}",
        p_neg_450["pl"],
        p_neg_450["rl"]
    );
    let p_neg_650 = neg_points[7].per_layer_m_avg.as_ref().unwrap();
    assert!(
        p_neg_650["pl"][1] < 0.0,
        "-650 mT must have completed negative spin-flop (PL overcome): pl={:?}",
        p_neg_650["pl"]
    );
    for point in &neg_points {
        let layers = point.per_layer_m_avg.as_ref().unwrap();
        let (exp_pl_y, exp_rl_y) = analytical_b1_saf_equilibrium_my(point.field_value_mT);
        assert!(
            (layers["pl"][1] - exp_pl_y).abs() <= 0.025
                && (layers["rl"][1] - exp_rl_y).abs() <= 0.025,
            "negative B={} mT mismatch vs 2-macrospin analytical curve: got pl_y={:.4} rl_y={:.4}, expected pl_y={:.4} rl_y={:.4}",
            point.field_value_mT,
            layers["pl"][1],
            layers["rl"][1],
            exp_pl_y,
            exp_rl_y,
        );
    }
    let neg_flop_point = neg_points
        .iter()
        .find(|p| p.per_layer_m_avg.as_ref().unwrap()["pl"][1] < 0.85)
        .expect("negative spin-flop onset must occur");
    assert!(
        (neg_flop_point.field_value_mT - b_minus_mt).abs() <= 10.0,
        "negative spin-flop onset at {} mT should match analytical B-={b_minus_mt:.1} mT",
        neg_flop_point.field_value_mT
    );
}

#[test]
fn mtj_planner_legality_fails_closed_for_deferred_m1_1_contracts() {
    // 1. Tunnel barrier + circuit on unsupported FP32 lane + FourTerminal r_series != 0 + forced GPU
    let mut tb = with_runtime_device(saf_two_layer_base_problem(false, false), "cuda");
    tb.backend_policy.execution_precision = ExecutionPrecision::Single;
    tb.tunnel_barriers.push(TunnelBarrierInterfaceIR {
        id: "mgo".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "pl".to_string(),
            upper_object_id: "rl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: Some(8.0e-12),
        tmr_0: Some(1.8),
        g_p: None,
        g_ap: None,
        v_half: Some(0.5),
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.45,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.45,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        v_breakdown: 1.0,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: None,
        reaction_on_reference: true,
        enabled: true,
    });
    tb.external_circuits.push(ExternalCircuitIR {
        id: "circ".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 10.0,
        r_shunt: None,
        c_pad: 0.0,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 1.0e-3,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    });
    let err = plan(&tb).expect_err("FP32 tunnel barrier + invalid FourTerminal r_series must fail closed");
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)));
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)));
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)));

    // 2. Nonzero VCMA without a matching enabled tunnel barrier
    let mut vcma = saf_two_layer_base_problem(false, false);
    add_combined_mtj_terms(&mut vcma);
    vcma.interfacial_anisotropies[0].vcma_xi = 30.0e-15;
    vcma.interfacial_anisotropies[0].barrier_thickness = Some(1.0e-9);
    vcma.interfacial_anisotropies[0].tunnel_barrier_id = Some("mgo".to_string());
    let err = plan(&vcma).expect_err("nonzero VCMA without matching enabled tunnel barrier must fail closed");
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED)));

    // 3. Non-static AF model
    let mut af = saf_two_layer_base_problem(false, false);
    af.exchange_bias_interfaces[0].af_model = ExchangeBiasAfModelIR::MauriDomainWall;
    let err = plan(&af).expect_err("non-static AF model must fail in M1.1");
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED)));

    // 4. Hysteresis + nonzero circuit bias
    let mut hyst_bias = saf_two_layer_base_problem(false, false);
    let mut study = make_b1_hysteresis_study(vec![0.0], true);
    if let StudyIR::Hysteresis { dc_bias_current, .. } = &mut study {
        *dc_bias_current = 1.0e-3;
    }
    hyst_bias.study = study;
    let err = plan(&hyst_bias).expect_err("hysteresis with dc bias current must fail");
    assert!(err.reasons.iter().any(|r| r.contains(ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS)));

    // 5. FEM requested with MTJ interfaces
    let mut fem = saf_two_layer_base_problem(true, false);
    fem.backend_policy.requested_backend = BackendTarget::Fem;
    assert!(plan(&fem).is_err(), "FEM with MTJ interfaces must fail closed in M1.1");
}

#[cfg(feature = "cuda")]
mod cuda_mtj_tests {
    use super::*;

    fn cuda_ready(test_name: &str) -> bool {
        if fullmag_runner::is_native_fdm_cuda_available() {
            return true;
        }
        if std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() == Ok("1") {
            panic!("{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but CUDA backend is unavailable");
        }
        eprintln!("skipping {test_name}: CUDA backend is not available");
        false
    }

    fn read_metadata_json(dir: &Path) -> serde_json::Value {
        serde_json::from_str(
            &fs::read_to_string(dir.join("metadata.json")).expect("read metadata.json"),
        )
        .expect("parse metadata.json")
    }

    fn assert_scalar_close(label: &str, gpu: f64, cpu: f64, tol: f64) {
        let scale = gpu.abs().max(cpu.abs()).max(1.0e-30);
        let diff = (gpu - cpu).abs();
        assert!(
            diff <= tol * scale || diff <= tol,
            "{label} mismatch: gpu={gpu:.12e} cpu={cpu:.12e} diff={diff:.3e} tol={tol:.1e}"
        );
    }

    fn assert_state_parity(gpu: &RunResult, cpu: &RunResult, tol: f64) {
        assert_eq!(gpu.status, RunStatus::Completed);
        assert_eq!(cpu.status, RunStatus::Completed);
        assert_eq!(gpu.final_magnetization.len(), cpu.final_magnetization.len());
        let max_m_diff = gpu
            .final_magnetization
            .iter()
            .zip(cpu.final_magnetization.iter())
            .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
            .fold(0.0_f64, f64::max);
        assert!(max_m_diff <= tol, "final_magnetization max diff {max_m_diff:.3e} > {tol:.1e}");

        let gs = gpu.steps.last().expect("gpu final step stats");
        let cs = cpu.steps.last().expect("cpu final step stats");
        assert_scalar_close("e_ex", gs.e_ex, cs.e_ex, tol);
        assert_scalar_close("e_ani", gs.e_ani, cs.e_ani, tol);
        assert_scalar_close("e_ext", gs.e_ext, cs.e_ext, tol);
        assert_scalar_close("e_demag", gs.e_demag, cs.e_demag, tol);
        assert_scalar_close("e_total", gs.e_total, cs.e_total, tol);
    }

    #[test]
    fn cuda_heun_heterogeneous_dz_no_demag_matches_cpu_reference_with_combined_mtj_terms() {
        if !cuda_ready("cuda_heun_heterogeneous_dz_no_demag") {
            return;
        }
        let mut base = saf_two_layer_base_problem(false, false);
        base.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman {
                b: [0.020, -0.030, 0.015],
            },
        ];
        base.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.6, 0.8, 0.1]),
        });
        base.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([-0.3, -0.7, 0.6]),
        });
        add_combined_mtj_terms(&mut base);
        base.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 5.0e-13,
                }],
            },
            mechanics: None,
        };

        let cpu_dir = TempDirGuard::new("mtj-heun-cpu");
        let gpu_dir = TempDirGuard::new("mtj-heun-gpu");
        let until_s = 5.0e-12;
        let cpu_res = run_problem(&with_runtime_device(base.clone(), "cpu"), until_s, cpu_dir.path())
            .expect("CPU Heun heterogeneous dz MTJ run");
        let gpu_res =
            run_problem(&with_runtime_device(base.clone(), "cuda"), until_s, gpu_dir.path())
                .expect("CUDA Heun heterogeneous dz MTJ run");

        assert_state_parity(&gpu_res, &cpu_res, 1.0e-8);

        let meta = read_metadata_json(gpu_dir.path());
        let prov = &meta["execution_provenance"];
        assert_eq!(prov["execution_engine"], "cuda_native_multilayer_convolution");
        assert_eq!(prov["precision"], "double");
        assert!(prov["demag_operator_kind"].is_null());
        assert!(prov["fft_backend"].is_null());
        assert!(prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
        let telem = &prov["fdm_multilayer_transfer_telemetry"];
        assert_eq!(telem["warm_step_h2d_transfer_count"], 0);
        assert_eq!(telem["warm_step_d2h_transfer_count"], 0);

        // Also check Single + RK4 with no demag works on CUDA and matches CPU Double reference within FP32 bounds
        let mut fp32_cpu_ref = base;
        if let StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg { integrator, .. },
            ..
        } = &mut fp32_cpu_ref.study
        {
            *integrator = "rk4".to_string();
        }
        let mut fp32 = fp32_cpu_ref.clone();
        fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let fp32_cpu_dir = TempDirGuard::new("mtj-rk4-fp32-cpu");
        let fp32_gpu_dir = TempDirGuard::new("mtj-rk4-fp32-gpu");
        let fp32_cpu = run_problem(&with_runtime_device(fp32_cpu_ref, "cpu"), until_s, fp32_cpu_dir.path())
            .expect("CPU RK4 Double reference MTJ run");
        let fp32_gpu = run_problem(&with_runtime_device(fp32, "cuda"), until_s, fp32_gpu_dir.path())
            .expect("CUDA RK4 FP32 MTJ run");
        assert_state_parity(&fp32_gpu, &fp32_cpu, 1.0e-4);
        let fp32_meta = read_metadata_json(fp32_gpu_dir.path());
        assert_eq!(
            fp32_meta["execution_provenance"]["execution_engine"],
            "cuda_native_multilayer_convolution"
        );
        assert_eq!(fp32_meta["execution_provenance"]["precision"], "single");
    }

    #[test]
    fn cuda_pgbb_equal_dz_with_demag_matches_cpu_reference_with_combined_mtj_terms() {
        if !cuda_ready("cuda_pgbb_equal_dz_with_demag") {
            return;
        }
        let mut base = saf_two_layer_base_problem(true, true);
        base.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.4, 0.9, 0.1]),
        });
        base.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([-0.5, -0.8, 0.3]),
        });
        add_combined_mtj_terms(&mut base);
        base.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: Some(400),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 1.0e-13,
                }],
            },
            mechanics: None,
        };

        let cpu_dir = TempDirGuard::new("mtj-pgbb-cpu");
        let gpu_dir = TempDirGuard::new("mtj-pgbb-gpu");
        let cpu_res = run_problem(&with_runtime_device(base.clone(), "cpu"), 0.0, cpu_dir.path())
            .expect("CPU PG-BB MTJ run");
        let gpu_res = run_problem(&with_runtime_device(base, "cuda"), 0.0, gpu_dir.path())
            .expect("CUDA PG-BB MTJ run");

        assert_state_parity(&gpu_res, &cpu_res, 1.0e-7);

        let meta = read_metadata_json(gpu_dir.path());
        let prov = &meta["execution_provenance"];
        assert_eq!(prov["execution_engine"], "cuda_native_multilayer_convolution");
        assert_eq!(prov["demag_operator_kind"], "native_multilayer_tensor_fft_newell");
        assert!(prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
        let telem = &prov["fdm_multilayer_transfer_telemetry"];
        assert_eq!(telem["warm_step_h2d_transfer_count"], 0);
        assert_eq!(telem["warm_step_d2h_transfer_count"], 0);
    }

    #[test]
    fn cuda_mtj_strict_residency_fails_closed_on_ineligible_plan() {
        let mut base = with_runtime_device(saf_two_layer_base_problem(false, false), "cuda");
        base.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_ex".to_string(),
                    every_seconds: 1.0e-13,
                }],
            },
            mechanics: None,
        };
        base.magnetization_constraints = vec![MagnetizationConstraintIR::FrozenSpins(FrozenSpinsIR {
            schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
            id: "freeze_pl".to_string(),
            name: "Freeze PL".to_string(),
            enabled: true,
            selector: SelectionExprIR::InObject {
                object_id: "pl".to_string(),
            },
            reference: FrozenReferencePolicyIR::InitialState {},
            membership: SelectionMembershipPolicyIR::Static {},
            activation: ConstraintActivationIR::AllStages {},
            empty_selection: EmptySelectionPolicyIR::Error,
            inactive_selection: InactiveSelectionPolicyIR::Error,
        })];

        let dir = TempDirGuard::new("mtj-strict-fail");
        let err = run_problem(&base, 1.0e-13, dir.path())
            .expect_err("forced CUDA MTJ plan with frozen_spins must fail closed");
        assert!(
            err.message.contains(ERR_MTJ_STRICT_GPU_RESIDENCY_VIOLATION)
                || err.message.contains("frozen_spins")
                || err.message.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN),
            "unexpected error for frozen_spins forced-CUDA MTJ: {}",
            err.message
        );
    }
}


#[path = "rkky_ab/qualify.rs"]
mod rkky_qualify;

fn rkky_fixture(gap: f64, t1: f64, t2: f64, explicit: bool) -> ProblemIR {
    let mut p = saf_two_layer_base_problem(false, false);
    p.exchange_bias_interfaces.clear();
    p.interfacial_anisotropies.clear();
    p.materials[0].saturation_magnetisation = 1e6;
    p.materials[1].saturation_magnetisation = 0.8e6;
    p.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "pl".into(),
            base: Box::new(GeometryEntryIR::Box { name: "pl_box".into(), size: [10e-9, 10e-9, t1] }),
            by: [0.0, 0.0, t1 * 0.5],
        },
        GeometryEntryIR::Translate {
            name: "rl".into(),
            base: Box::new(GeometryEntryIR::Box { name: "rl_box".into(), size: [10e-9, 10e-9, t2] }),
            by: [0.0, 0.0, t1 + gap + t2 * 0.5],
        },
    ];
    if explicit {
        p.geometry.entries.push(GeometryEntryIR::Translate {
            name: "ru_spacer".into(),
            base: Box::new(GeometryEntryIR::Box { name: "ru_spacer_box".into(), size: [10e-9, 10e-9, gap] }),
            by: [0.0, 0.0, t1 + gap * 0.5],
        });
        p.physics_objects.push(serde_json::from_value(serde_json::json!({
            "schema_version": "physics_object.v1", "object_id": "ru_spacer",
            "name": "Ru", "type": "conductor", "geometry_id": "ru_spacer",
            "material_assignment_ids": []
        })).unwrap());
        p.couplings[0].parameters = serde_json::from_value(serde_json::json!({
            "kind": "interlayer_exchange", "j1": -0.5e-3, "j2": 0.0,
            "binding": {"version": "constant_iec.v1", "requested_kind": "interlayer_exchange",
                "spacer": {"object_id": "ru_spacer", "material": "Ru", "thickness_m": gap}}
        })).unwrap();
    }
    let hints = p.backend_policy.discretization_hints.as_mut().unwrap().fdm.as_mut().unwrap();
    hints.cell = [10e-9, 10e-9, t1];
    hints.default_cell = Some([10e-9, 10e-9, t1]);
    hints.per_magnet = Some(std::collections::BTreeMap::from([
        ("pl".into(), FdmGridHintsIR { cell: [10e-9, 10e-9, t1] }),
        ("rl".into(), FdmGridHintsIR { cell: [10e-9, 10e-9, t2] }),
    ]));
    p
}

#[path = "rkky_ab/terrace_fdm.rs"]
mod terrace;

#[test]
fn rkky_c04_3d_cpu_qualification() {
    rkky_qualify::finite_suite(false, "cpu");
}

#[cfg(feature = "cuda")]
#[test]
fn rkky_c04_3d_cuda_qualification() {
    rkky_qualify::finite_suite(false, "cuda");
}

#[test]
fn rkky_c04_cpu_material_qualification() {
    rkky_qualify::material_suite(rkky_fixture, false, "cpu");
}

#[cfg(feature = "cuda")]
#[test]
fn rkky_c04_cuda_material_qualification() {
    rkky_qualify::material_suite(rkky_fixture, false, "cuda");
}

#[test]
fn rkky_c03_cpu_map_qualification() {
    rkky_qualify::spatial_suite(rkky_fixture, false, "cpu");
}

#[cfg(feature = "cuda")]
#[test]
fn rkky_c03_cuda_map_qualification() {
    rkky_qualify::spatial_suite(rkky_fixture, false, "cuda");
}

#[test]
fn rkky_c_cpu_table_qualification() {
    rkky_qualify::table_suite(rkky_fixture, false, "cpu");
}

#[cfg(feature = "cuda")]
#[test]
fn rkky_c_cuda_table_qualification() {
    rkky_qualify::table_suite(rkky_fixture, false, "cuda");
}

#[test]
fn rkky_ab_cpu_numerical_qualification() {
    rkky_qualify::suite(rkky_fixture, false, "cpu");
}

#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_cuda_numerical_qualification() {
    rkky_qualify::suite(rkky_fixture, false, "cuda");
}

fn rkky_refresh(_: &mut ProblemIR) {}

fn rkky_refine(p: &mut ProblemIR, t: f64, _gap: f64, nz: u32) {
    let hints = p.backend_policy.discretization_hints.as_mut().unwrap().fdm.as_mut().unwrap();
    hints.cell[2] = t / f64::from(nz);
    hints.default_cell = Some(hints.cell);
    for grid in hints.per_magnet.as_mut().unwrap().values_mut() {
        grid.cell = hints.cell;
    }
}

#[path = "rkky_ab/fdm_physics.rs"]
mod fdm_physics;

#[cfg(feature = "cuda")]
#[path = "rkky_ab/dynamics_parity.rs"]
mod rkky_dynamics_parity;

#[cfg(feature = "cuda")]
#[test]
fn rkky_ab_fdm_cpu_cuda_llg_parity() {
    rkky_dynamics_parity::qualify(rkky_fixture, false);
}
