use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, BoxFaceSelectorIR, ConstraintActivationIR,
    CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR, CouplingKindIR,
    CouplingParametersIR, CurrentModuleIR, CurrentTransportModelIR, DiscretizationHintsIR,
    DynamicsIR, EmptySelectionPolicyIR, EnergyTermIR, ExchangeBiasAfModelIR,
    ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, ExternalCircuitIR,
    ExternalCircuitTopologyIR, FdmDemagHintsIR, FdmGridHintsIR, FdmHintsIR,
    FrozenReferencePolicyIR, FrozenSpinsIR, GeometryEntryIR, GeometryIR,
    InactiveSelectionPolicyIR, InitialMagnetizationIR, InterfacialAnisotropyIR, IvSweepModeIR,
    MagnetIR, MagnetizationConstraintIR, MaterialFieldLocationIR, MaterialIR,
    MaterialParameterAssignmentIR, MaterialParameterFieldIR, MaterialParameterNameIR,
    MultilayerAxisIR, OerstedFieldModelIR, OutputIR, ProblemIR, RegionConflictPolicyIR, RegionIR,
    RelaxStopIR, RelaxationAlgorithmIR, SamplingIR, SelectionExprIR, SelectionMembershipPolicyIR,
    SpinTorqueModuleIR, StudyIR, SurfaceSelectorIR, TimeEnvelopeIR, TransportCouplingIR,
    TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR, FROZEN_SPINS_SCHEMA_VERSION,
};
use fullmag_plan::mtj::{
    ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED, ERR_MTJ_BROKEN_H1_UNIMPLEMENTED,
    ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH, ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN,
    ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN, ERR_MTJ_STRICT_GPU_RESIDENCY_VIOLATION,
    ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE, ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED,
};
use fullmag_plan::plan;
use fullmag_runner::{run_problem, RunResult, RunStatus};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-m12-{tag}-{}-{seq}",
            std::process::id()
        ));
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

fn with_runtime_device(mut ir: ProblemIR, device: &str) -> ProblemIR {
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": device, "device_index": 0}),
    );
    ir
}

fn read_electrical_final(dir: &Path) -> serde_json::Value {
    let path = dir.join("mtj/electrical_final.v1.json");
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing MTJ final electrical artifact at {}: {e}",
            path.display()
        )
    });
    serde_json::from_str(&raw).expect("parse mtj/electrical_final.v1.json")
}

/// Build a 3-layer MTJ nanopillar (`pl` -> Ru RKKY -> `rl` -> MgO tunnel barrier -> `fl`)
/// with live VCMA, `InterfaceCpp` STT (`reaction_on_reference = true`), dynamic pillar Oersted,
/// and configurable `ExternalCircuitIR` topology.
///
/// When `equal_dz == false`, uses heterogeneous thicknesses (`2.0 nm / 2.6 nm / 1.8 nm`)
/// with `enable_demag = false` (matches CUDA multilayer heterogeneous-dz containment).
/// When `equal_dz == true`, uses uniform `2.0 nm` thicknesses with optional `enable_demag = true`.
fn mtj_m12_three_layer_problem(
    equal_dz: bool,
    with_demag: bool,
    with_oersted: bool,
    integrator: &str,
    dt_s: f64,
    circuit: ExternalCircuitIR,
) -> ProblemIR {
    let (dz_pl, dz_rl, dz_fl) = if equal_dz {
        (2.0e-9, 2.0e-9, 2.0e-9)
    } else {
        (2.0e-9, 2.6e-9, 1.8e-9)
    };
    let ru_gap = 0.8e-9;
    let mgo_gap = 1.1e-9;
    let z_pl_center = 0.5 * dz_pl;
    let z_rl_center = dz_pl + ru_gap + 0.5 * dz_rl;
    let z_fl_center = dz_pl + ru_gap + dz_rl + mgo_gap + 0.5 * dz_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m12_three_layer_stack".to_string();
    ir.regions = vec![
        RegionIR {
            name: "pl_reg".to_string(),
            geometry: "pl".to_string(),
        },
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, dz_pl],
                }),
                by: [0.0, 0.0, z_pl_center],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, dz_rl],
                }),
                by: [0.0, 0.0, z_rl_center],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, dz_fl],
                }),
                by: [0.0, 0.0, z_fl_center],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "CoFe30".to_string(),
            saturation_magnetisation: 1.25e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.012,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB_RL".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.010,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB_FL".to_string(),
            saturation_magnetisation: 1.15e6,
            exchange_stiffness: 15.0e-12,
            damping: 0.015,
            ..Default::default()
        },
    ];
    // Tilted initial states across all 3 layers exercise non-trivial R(theta),
    // DL/FL STT torques, live VCMA, IEC, EB, and dynamic Oersted torques.
    ir.magnets = vec![
        MagnetIR {
            name: "pl".to_string(),
            object_id: Some("pl".to_string()),
            region: "pl_reg".to_string(),
            material: "CoFe30".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([0.15, 0.96, 0.22]),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB_RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([-0.20, -0.94, 0.28]),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([0.65, 0.45, 0.61]),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.012, -0.018, 0.008],
        },
    ];
    if with_demag {
        ir.energy_terms.push(EnergyTermIR::Demag {
            realization: Default::default(),
        });
    }
    if with_oersted {
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
    }

    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, dz_pl],
            default_cell: Some([5.0e-9, 5.0e-9, dz_pl]),
            per_magnet: if equal_dz {
                None
            } else {
                Some(BTreeMap::from([
                    (
                        "pl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, dz_pl],
                        },
                    ),
                    (
                        "rl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, dz_rl],
                        },
                    ),
                    (
                        "fl".to_string(),
                        FdmGridHintsIR {
                            cell: [5.0e-9, 5.0e-9, dz_fl],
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
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: integrator.to_string(),
            fixed_timestep: Some(dt_s),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 2.0 * dt_s,
            }],
        },
        mechanics: None,
    };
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
            j2: Some(-0.04e-3),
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
        k_rot: 0.05e-3,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    ir.interfacial_anisotropies = vec![
        InterfacialAnisotropyIR {
            id: "ipma_rl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "rl".to_string(),
                cap: AxialCapSelectorIR::Top,
            },
            k_s: 0.25e-3,
            vcma_xi: 0.0,
            barrier_thickness: None,
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: None,
            enabled: true,
        },
        InterfacialAnisotropyIR {
            id: "ipma_fl_vcma".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "fl".to_string(),
                cap: AxialCapSelectorIR::Bottom,
            },
            k_s: 0.45e-3,
            vcma_xi: -35.0e-15,
            barrier_thickness: Some(mgo_gap),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: Some("mgo_tb".to_string()),
            enabled: true,
        },
    ];
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo_tb".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "rl".to_string(),
            upper_object_id: "fl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: Some(8.0e-12),
        tmr_0: Some(1.5),
        g_p: None,
        g_ap: None,
        v_half: Some(0.55),
        bdr_c1_p: 0.08,
        bdr_c2_p: 0.40,
        bdr_c1_ap: -0.04,
        bdr_c2_ap: 0.30,
        torkance_dl_a1: 1.2e-4,
        torkance_dl_a2: 1.5e-5,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 2.5e-5,
        torkance_fl_b2: 4.0e-5,
        v_breakdown: 1.5,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(mgo_gap),
        reaction_on_reference: true,
        enabled: true,
    }];
    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "mtj_charge".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([0.0, 0.0, 0.0]),
        solve_region: None,
        conductivity_s_per_m: Some(2.0e6),
        coupling: TransportCouplingIR::default(),
        time_envelope: None,
        definition: None,
    }];
    ir.spin_torque_modules = vec![SpinTorqueModuleIR::InterfaceCpp {
        current_density: None,
        current_source: Some("mtj_charge".to_string()),
        degree: 0.5,
        spin_polarization: [0.0, -1.0, 0.0],
        interface_normal: [0.0, 0.0, 1.0],
        lambda_asymmetry: 1.0,
        epsilon_prime: 0.0,
    }];
    ir.external_circuits = vec![circuit];
    ir
}

fn circuit_four_terminal() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_4t".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo_tb".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 0.0,
        r_shunt: Some(2000.0),
        c_pad: 15.0e-15,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 4.0e-4,
        dc_bias_voltage: None,
        dc_envelope: Some(
            serde_json::to_value(TimeEnvelopeIR::Constant { value: 1.0 })
                .expect("serialize constant TimeEnvelopeIR"),
        ),
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    }
}

fn circuit_two_terminal_with_fl() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_2t_fl".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
        tunnel_barrier_id: "mgo_tb".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 12.0,
        r_shunt: Some(1500.0),
        c_pad: 10.0e-15,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 0.0,
        dc_bias_voltage: Some(0.25),
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 60.0e-9,
            "height_m": 12.0e-9,
            "direction": [1.0, 0.0, 0.0],
            "peak_current_a": 8.0e-3
        })),
        enabled: true,
    }
}

fn circuit_series_rectenna() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_rect".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::SeriesRectenna,
        tunnel_barrier_id: "mgo_tb".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 8.0,
        r_shunt: Some(2500.0),
        c_pad: 18.0e-15,
        l_field_line: 0.25e-9,
        bias_tee_c: Some(10.0e-12),
        bias_tee_l: Some(2.0e-9),
        r_load: Some(500.0),
        dc_bias_current: 1.5e-3,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: Some(-10.0),
        rf_frequency_hz: Some(6.0e9),
        rf_phase_rad: 0.35,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 60.0e-9,
            "height_m": 12.0e-9,
            "direction": [1.0, 0.0, 0.0]
        })),
        enabled: true,
    }
}

#[test]
fn mtj_m12_planner_legality_and_fail_closed_gates() {
    // 1. All 3 topologies plan cleanly on FP64 multilayer FDM.
    for circ in [
        circuit_four_terminal(),
        circuit_two_terminal_with_fl(),
        circuit_series_rectenna(),
    ] {
        let ir = mtj_m12_three_layer_problem(false, false, true, "rk4", 2.0e-14, circ);
        let planned = plan(&ir).expect("valid M1.2 multilayer MTJ stack must plan");
        assert!(matches!(
            planned.backend_plan,
            fullmag_ir::BackendPlanIR::FdmMultilayer(_)
        ));
    }

    // 2. FEM + tunnel barrier stays fail-closed (Milestone 2 broken-H1).
    let mut fem = mtj_m12_three_layer_problem(
        false,
        false,
        false,
        "heun",
        2.0e-14,
        circuit_four_terminal(),
    );
    // Remove interlayer exchange coupling so this test isolates the FEM broken-H1 tunnel-barrier gate.
    fem.couplings.clear();
    fem.backend_policy.requested_backend = BackendTarget::Fem;
    let err = plan(&fem).expect_err("FEM tunnel barrier must stay fail-closed in M1.2");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
        "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}, got {:?}",
        err.reasons
    );

    // 3. Voronoi stays fail-closed (Milestone 3).
    let mut vor = mtj_m12_three_layer_problem(
        false,
        false,
        false,
        "heun",
        2.0e-14,
        circuit_four_terminal(),
    );
    vor.material_parameter_fields.push(MaterialParameterAssignmentIR {
        assignment_id: "voronoi_fl_ms".to_string(),
        owner_object: "fl".to_string(),
        region_id: None,
        parameter: MaterialParameterNameIR::Ms,
        value: MaterialParameterFieldIR::Sampled {
            asset_id: "voronoi:fl_grains_v1".to_string(),
            component_count: 1,
            location: MaterialFieldLocationIR::Cell,
            unit: "A/m".to_string(),
        },
        priority: 0,
        conflict_policy: RegionConflictPolicyIR::Error,
    });
    let err = plan(&vor).expect_err("Voronoi MTJ must remain fail-closed in M1.2");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED)),
        "expected {ERR_MTJ_VORONOI_SAMPLED_FIELD_UNSUPPORTED}, got {:?}",
        err.reasons
    );

    // 4. Relaxation + InterfaceCpp STT stays fail-closed.
    let mut relax = mtj_m12_three_layer_problem(
        false,
        false,
        false,
        "heun",
        2.0e-14,
        circuit_four_terminal(),
    );
    relax.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: Some(DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(2.0e-14),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        }),
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(1.0),
            energy_tolerance_j: None,
            max_steps: Some(50),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![],
        },
        mechanics: None,
    };
    let err = plan(&relax).expect_err("Relaxation + STT must remain fail-closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN)),
        "expected {ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN}, got {:?}",
        err.reasons
    );

    // 5. SeriesRectenna with independent field_line_drive current rejected (fixed latent check).
    let mut bad_rect = circuit_series_rectenna();
    bad_rect.field_line_drive = Some(serde_json::json!({
        "kind": "analytic_strip",
        "width_m": 60.0e-9,
        "height_m": 12.0e-9,
        "direction": [1.0, 0.0, 0.0],
        "current_a": 1.0e-3
    }));
    let ir_bad_rect =
        mtj_m12_three_layer_problem(false, false, true, "rk4", 2.0e-14, bad_rect);
    let err = plan(&ir_bad_rect)
        .expect_err("series_rectenna with independent field_line_drive current must fail");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)),
        "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}, got {:?}",
        err.reasons
    );

    // 6. Forced GPU + FP32 rejected fail-closed with no silent CPU fallback.
    let mut gpu_fp32 = with_runtime_device(
        mtj_m12_three_layer_problem(false, false, false, "heun", 2.0e-14, circuit_four_terminal()),
        "cuda",
    );
    gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err = plan(&gpu_fp32).expect_err("M1.2 FP32 forced CUDA must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE))
            && err
                .reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "unexpected reasons: {:?}",
        err.reasons
    );

    // 7. Wave 2 unlocks FP64 multilayer FDM IvSweep, while FP32 and FEM stay fail-closed.
    let mut iv = mtj_m12_three_layer_problem(
        false,
        false,
        false,
        "heun",
        2.0e-14,
        circuit_four_terminal(),
    );
    iv.study = StudyIR::IvSweep {
        schema_version: "mtj_iv_sweep_stage.v1".to_string(),
        mode: IvSweepModeIR::Current,
        schedule: vec![0.0, 1.0e-3],
        circuit_id: Some("circ_4t".to_string()),
        settle_policy: "damped_llg_steady_state".to_string(),
        stop_on_breakdown_ratio: 1.0,
        record_per_layer_magnetization: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![],
        },
    };
    let planned_iv = plan(&iv).expect("FP64 multilayer FDM IvSweep must plan in Wave 2");
    assert!(matches!(
        planned_iv.backend_plan,
        fullmag_ir::BackendPlanIR::FdmMultilayer(_)
    ));

    let mut iv_fp32 = iv.clone();
    iv_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err = plan(&iv_fp32).expect_err("FP32 IvSweep must remain fail-closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)),
        "expected {ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE} for FP32 IvSweep, got {:?}",
        err.reasons
    );

    let mut iv_fem = iv;
    iv_fem.couplings.clear();
    iv_fem.backend_policy.requested_backend = BackendTarget::Fem;
    let err = plan(&iv_fem).expect_err("FEM IvSweep must remain fail-closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
        "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED} for FEM IvSweep, got {:?}",
        err.reasons
    );
}

#[test]
fn mtj_m12_cpu_variable_dz_all_topologies_vcma_stt_oersted_and_nonvariational_energy() {
    let dt_s = 2.0e-14;
    let until_s = 2.0e-13;

    // Run all 3 circuit topologies on CPU FP64 with heterogeneous dz.
    for (tag, integrator, circ) in [
        ("4t-heun", "heun", circuit_four_terminal()),
        ("2tfl-rk4", "rk4", circuit_two_terminal_with_fl()),
        ("rect-rk4", "rk4", circuit_series_rectenna()),
    ] {
        let ir = with_runtime_device(
            mtj_m12_three_layer_problem(false, false, true, integrator, dt_s, circ.clone()),
            "cpu",
        );
        let dir = TempDirGuard::new(tag);
        let res = run_problem(&ir, until_s, dir.path())
            .unwrap_or_else(|e| panic!("CPU M1.2 run {tag} failed: {}", e.message));
        assert_eq!(res.status, RunStatus::Completed);
        assert_eq!(res.final_magnetization.len(), 3 * 16);

        let elec = read_electrical_final(dir.path());
        assert_eq!(elec["schema_version"], "mtj_electrical_final.v1");
        let r_mtj = elec["r_mtj_ohm"].as_f64().expect("r_mtj_ohm");
        let v_mtj = elec["v_mtj_v"].as_f64().expect("v_mtj_v");
        let i_mtj = elec["i_mtj_a"].as_f64().expect("i_mtj_a");
        let i_fl = elec["i_field_line_a"].as_f64().expect("i_field_line_a");
        assert!(r_mtj.is_finite() && r_mtj > 0.0, "{tag}: invalid R_MTJ={r_mtj}");
        assert!(v_mtj.is_finite() && v_mtj.abs() > 1.0e-6, "{tag}: zero V_MTJ={v_mtj}");
        assert!(i_mtj.is_finite() && i_mtj.abs() > 1.0e-9, "{tag}: zero I_MTJ={i_mtj}");
        assert_eq!(elec["breakdown_triggered"], false);
        match circ.topology {
            ExternalCircuitTopologyIR::FourTerminal => {
                assert!(i_fl.abs() < 1.0e-15, "4T must have I_FL == 0, got {i_fl}");
            }
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine => {
                assert!(
                    (i_fl - 8.0e-3).abs() < 1.0e-12,
                    "2T+FL must carry external strip current 8 mA, got {i_fl}"
                );
            }
            ExternalCircuitTopologyIR::SeriesRectenna => {
                assert!(
                    i_fl.abs() > 1.0e-6,
                    "series_rectenna must carry nonzero series field-line current, got {i_fl}"
                );
                assert!(
                    elec["lockin_weight_s"].as_f64().unwrap() > 0.0,
                    "RF rectenna must accumulate positive lockin_weight_s"
                );
            }
        }
    }

    // Non-variational Oersted gate: E_total and E_ext at step 0 MUST be identical with and
    // without OerstedField, while H_eff at step 0 and m(t > 0) MUST reflect pillar H_oe.
    let ir_with_oe = with_runtime_device(
        mtj_m12_three_layer_problem(
            false,
            false,
            true,
            "rk4",
            dt_s,
            circuit_four_terminal(),
        ),
        "cpu",
    );
    let ir_no_oe = with_runtime_device(
        mtj_m12_three_layer_problem(
            false,
            false,
            false,
            "rk4",
            dt_s,
            circuit_four_terminal(),
        ),
        "cpu",
    );
    let dir_oe = TempDirGuard::new("nonvar-oe");
    let dir_no = TempDirGuard::new("nonvar-no-oe");
    let res_oe = run_problem(&ir_with_oe, until_s, dir_oe.path()).expect("CPU with Oersted");
    let res_no = run_problem(&ir_no_oe, until_s, dir_no.path()).expect("CPU without Oersted");

    let s0_oe = res_oe.steps.first().expect("step 0 with Oersted");
    let s0_no = res_no.steps.first().expect("step 0 without Oersted");
    assert!(
        (s0_oe.e_total - s0_no.e_total).abs() <= 1.0e-30,
        "Oersted H_oe must NOT enter conservative E_total: with={} without={}",
        s0_oe.e_total,
        s0_no.e_total
    );
    assert!(
        (s0_oe.e_ext - s0_no.e_ext).abs() <= 1.0e-30,
        "Oersted H_oe must NOT enter conservative E_ext: with={} without={}",
        s0_oe.e_ext,
        s0_no.e_ext
    );
    assert!(
        (s0_oe.max_h_eff - s0_no.max_h_eff).abs() > 1.0,
        "Oersted H_oe MUST enter H_eff at t=0: with={} without={}",
        s0_oe.max_h_eff,
        s0_no.max_h_eff
    );
    let max_dm = res_oe
        .final_magnetization
        .iter()
        .zip(res_no.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        max_dm > 1.0e-6,
        "Oersted H_oe must measurably drive magnetization dynamics, got max_dm={max_dm:.3e}"
    );
}

#[test]
fn mtj_m12_cpu_refresh_mode_parity_and_breakdown_policies() {
    let dt_s = 2.0e-14;
    let until_s = 2.0e-13;

    // Linear barrier (no v_half, no BDR c1/c2): UnitBiasLinearScaling MUST match PerRkStage.
    let mut ir_per_stage = with_runtime_device(
        mtj_m12_three_layer_problem(false, false, false, "heun", dt_s, circuit_four_terminal()),
        "cpu",
    );
    {
        let tb = &mut ir_per_stage.tunnel_barriers[0];
        tb.v_half = None;
        tb.bdr_c1_p = 0.0;
        tb.bdr_c2_p = 0.0;
        tb.bdr_c1_ap = 0.0;
        tb.bdr_c2_ap = 0.0;
        tb.refresh_mode = TunnelRefreshModeIR::PerRkStage;
    }
    let mut ir_unit_bias = ir_per_stage.clone();
    ir_unit_bias.tunnel_barriers[0].refresh_mode = TunnelRefreshModeIR::UnitBiasLinearScaling;

    let mut ir_mag_thresh = ir_per_stage.clone();
    ir_mag_thresh.tunnel_barriers[0].refresh_mode = TunnelRefreshModeIR::MagnetizationThreshold;
    ir_mag_thresh.tunnel_barriers[0].refresh_epsilon_m = Some(1.0e-4);

    let d_per = TempDirGuard::new("refresh-per-stage");
    let d_lin = TempDirGuard::new("refresh-unit-bias");
    let d_thr = TempDirGuard::new("refresh-mag-thresh");

    let r_per = run_problem(&ir_per_stage, until_s, d_per.path()).expect("per_rk_stage");
    let r_lin = run_problem(&ir_unit_bias, until_s, d_lin.path()).expect("unit_bias_linear");
    let r_thr = run_problem(&ir_mag_thresh, until_s, d_thr.path()).expect("mag_threshold");

    let lin_diff = r_per
        .final_magnetization
        .iter()
        .zip(r_lin.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        lin_diff < 1.0e-10,
        "unit_bias_linear_scaling must match per_rk_stage on linear barrier, diff={lin_diff:.3e}"
    );
    let thr_diff = r_per
        .final_magnetization
        .iter()
        .zip(r_thr.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        thr_diff < 1.0e-5,
        "magnetization_threshold(1e-4) must track per_rk_stage closely, diff={thr_diff:.3e}"
    );

    // Dielectric breakdown tests: lower v_breakdown below applied bias.
    let mut circ_high_v = circuit_four_terminal();
    circ_high_v.dc_bias_current = 0.0;
    circ_high_v.dc_bias_voltage = Some(0.5);
    let mut ir_abort = with_runtime_device(
        mtj_m12_three_layer_problem(false, false, false, "heun", dt_s, circ_high_v),
        "cpu",
    );
    ir_abort.tunnel_barriers[0].v_breakdown = 0.1;
    ir_abort.tunnel_barriers[0].breakdown_policy = TunnelBreakdownPolicyIR::AbortStage;

    let d_abort = TempDirGuard::new("bd-abort-cpu");
    let err = run_problem(&ir_abort, until_s, d_abort.path())
        .expect_err("abort_stage must abort when |dPhi| > v_breakdown");
    assert!(
        err.message.contains(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED),
        "expected {ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED}, got: {}",
        err.message
    );

    let mut ir_warn = ir_abort;
    ir_warn.tunnel_barriers[0].breakdown_policy = TunnelBreakdownPolicyIR::WarnAndRecord;
    let d_warn = TempDirGuard::new("bd-warn-cpu");
    let r_warn = run_problem(&ir_warn, until_s, d_warn.path())
        .expect("warn_and_record must complete and flag breakdown");
    assert_eq!(r_warn.status, RunStatus::Completed);
    let elec_warn = read_electrical_final(d_warn.path());
    assert_eq!(elec_warn["breakdown_triggered"], true);
    assert!(
        elec_warn["breakdown_ratio"].as_f64().unwrap() > 1.0,
        "breakdown_ratio must exceed 1.0 when breakdown triggered: {elec_warn}"
    );
}

#[cfg(feature = "cuda")]
mod cuda_mtj_m12_parity_tests {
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

    fn assert_scalar_close(label: &str, gpu: f64, cpu: f64, rel_tol: f64, abs_tol: f64) {
        let scale = gpu.abs().max(cpu.abs());
        let diff = (gpu - cpu).abs();
        assert!(
            diff <= rel_tol * scale + abs_tol,
            "{label} mismatch: gpu={gpu:.12e} cpu={cpu:.12e} diff={diff:.3e} (rel_tol={rel_tol:.1e}, abs_tol={abs_tol:.1e})"
        );
    }

    fn assert_state_and_electrical_parity(
        label: &str,
        gpu_res: &RunResult,
        cpu_res: &RunResult,
        gpu_dir: &Path,
        cpu_dir: &Path,
        m_tol: f64,
        scalar_rel_tol: f64,
    ) {
        assert_eq!(gpu_res.status, RunStatus::Completed);
        assert_eq!(cpu_res.status, RunStatus::Completed);
        assert_eq!(
            gpu_res.final_magnetization.len(),
            cpu_res.final_magnetization.len()
        );
        let max_m_diff = gpu_res
            .final_magnetization
            .iter()
            .zip(cpu_res.final_magnetization.iter())
            .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
            .fold(0.0_f64, f64::max);
        assert!(
            max_m_diff <= m_tol,
            "{label}: final_magnetization max diff {max_m_diff:.3e} > {m_tol:.1e}"
        );

        let gs = gpu_res.steps.last().expect("gpu final step stats");
        let cs = cpu_res.steps.last().expect("cpu final step stats");
        assert_scalar_close(&format!("{label}:e_ex"), gs.e_ex, cs.e_ex, scalar_rel_tol, 1.0e-26);
        assert_scalar_close(&format!("{label}:e_ani"), gs.e_ani, cs.e_ani, scalar_rel_tol, 1.0e-26);
        assert_scalar_close(&format!("{label}:e_ext"), gs.e_ext, cs.e_ext, scalar_rel_tol, 1.0e-26);
        assert_scalar_close(&format!("{label}:e_demag"), gs.e_demag, cs.e_demag, scalar_rel_tol, 1.0e-26);
        assert_scalar_close(&format!("{label}:e_total"), gs.e_total, cs.e_total, scalar_rel_tol, 1.0e-26);

        let ge = read_electrical_final(gpu_dir);
        let ce = read_electrical_final(cpu_dir);
        for key in [
            "v_mtj_v",
            "i_mtj_a",
            "i_field_line_a",
            "r_mtj_ohm",
            "g_mtj_s",
            "joule_power_w",
            "max_barrier_voltage_v",
            "v_c_pad_v",
            "v_c_bias_tee_v",
            "i_l_bias_tee_a",
            "i_l_field_line_a",
            "lockin_v_dc_acc",
            "lockin_in_phase_acc",
            "lockin_quad_acc",
            "lockin_weight_s",
        ] {
            let gv = ge[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{label}: GPU electrical missing {key}"));
            let cv = ce[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{label}: CPU electrical missing {key}"));
            assert_scalar_close(&format!("{label}:{key}"), gv, cv, scalar_rel_tol, 1.0e-14);
        }
        assert_eq!(ge["breakdown_triggered"], ce["breakdown_triggered"]);
    }

    fn assert_strict_cuda_residency(label: &str, gpu_dir: &Path, expect_demag: bool) {
        let meta = read_metadata_json(gpu_dir);
        let prov = &meta["execution_provenance"];
        assert_eq!(
            prov["execution_engine"],
            "cuda_native_multilayer_convolution",
            "{label}: wrong CUDA execution engine"
        );
        assert_eq!(prov["precision"], "double", "{label}: expected FP64");
        assert!(
            prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
            "{label}: unexpected CPU fallback in provenance: {prov}"
        );
        if expect_demag {
            assert_eq!(
                prov["demag_operator_kind"],
                "native_multilayer_tensor_fft_newell"
            );
            assert_eq!(prov["fft_backend"], "cuFFT");
        }
        let telem = &prov["fdm_multilayer_transfer_telemetry"];
        assert_eq!(
            telem["warm_step_h2d_transfer_count"], 0,
            "{label}: warm_step_h2d_transfer_count must be zero"
        );
        assert_eq!(
            telem["warm_step_d2h_transfer_count"], 0,
            "{label}: warm_step_d2h_transfer_count must be zero"
        );
    }

    #[test]
    fn cuda_mtj_m12_variable_dz_all_topologies_parity_and_residency() {
        if !cuda_ready("cuda_mtj_m12_variable_dz_all_topologies_parity_and_residency") {
            return;
        }
        let dt_s = 2.0e-14;
        let until_s = 2.0e-13;

        for (tag, integrator, circ) in [
            ("4t-heun", "heun", circuit_four_terminal()),
            ("2tfl-rk4", "rk4", circuit_two_terminal_with_fl()),
            ("rect-rk4", "rk4", circuit_series_rectenna()),
        ] {
            let base = mtj_m12_three_layer_problem(false, false, true, integrator, dt_s, circ);
            let cpu_dir = TempDirGuard::new(&format!("parity-{tag}-cpu"));
            let gpu_dir = TempDirGuard::new(&format!("parity-{tag}-gpu"));

            let cpu_res = run_problem(&with_runtime_device(base.clone(), "cpu"), until_s, cpu_dir.path())
                .unwrap_or_else(|e| panic!("CPU parity run {tag} failed: {}", e.message));
            let gpu_res = run_problem(&with_runtime_device(base, "cuda"), until_s, gpu_dir.path())
                .unwrap_or_else(|e| panic!("CUDA parity run {tag} failed: {}", e.message));

            assert_state_and_electrical_parity(
                tag,
                &gpu_res,
                &cpu_res,
                gpu_dir.path(),
                cpu_dir.path(),
                1.0e-7,
                1.0e-6,
            );
            assert_strict_cuda_residency(tag, gpu_dir.path(), false);
        }
    }

    #[test]
    fn cuda_mtj_m12_uniform_dz_with_demag_and_field_snapshot_parity() {
        if !cuda_ready("cuda_mtj_m12_uniform_dz_with_demag_and_field_snapshot_parity") {
            return;
        }
        let dt_s = 2.0e-14;
        let until_s = 2.0e-13;
        let mut base = mtj_m12_three_layer_problem(
            true,
            true,
            true,
            "rk4",
            dt_s,
            circuit_series_rectenna(),
        );
        // Request H_eff field snapshot to exercise snapshot_native_multilayer_observables
        // with live VCMA + dynamic Oersted + multilayer FFT demag simultaneously.
        if let StudyIR::TimeEvolution {
            ref mut sampling, ..
        } = base.study
        {
            sampling.outputs.push(OutputIR::Field {
                name: "H_eff".to_string(),
                every_seconds: until_s,
            });
        }

        let cpu_dir = TempDirGuard::new("parity-demag-cpu");
        let gpu_dir = TempDirGuard::new("parity-demag-gpu");
        let cpu_res = run_problem(&with_runtime_device(base.clone(), "cpu"), until_s, cpu_dir.path())
            .expect("CPU uniform-dz demag+transport+circuit+oersted run");
        let gpu_res = run_problem(&with_runtime_device(base, "cuda"), until_s, gpu_dir.path())
            .expect("CUDA uniform-dz demag+transport+circuit+oersted run");

        assert_state_and_electrical_parity(
            "uniform-dz-demag-rectenna",
            &gpu_res,
            &cpu_res,
            gpu_dir.path(),
            cpu_dir.path(),
            1.0e-7,
            1.0e-6,
        );
        assert_strict_cuda_residency("uniform-dz-demag-rectenna", gpu_dir.path(), true);
    }

    #[test]
    fn cuda_mtj_m12_breakdown_abort_warn_and_fail_closed_residency() {
        if !cuda_ready("cuda_mtj_m12_breakdown_abort_warn_and_fail_closed_residency") {
            return;
        }
        let dt_s = 2.0e-14;
        let until_s = 1.0e-13;

        // 1. Breakdown AbortStage vs WarnAndRecord CPU<->GPU parity
        let mut circ_high_v = circuit_four_terminal();
        circ_high_v.dc_bias_current = 0.0;
        circ_high_v.dc_bias_voltage = Some(0.5);
        let mut base_bd = mtj_m12_three_layer_problem(false, false, false, "heun", dt_s, circ_high_v);
        base_bd.tunnel_barriers[0].v_breakdown = 0.1;
        base_bd.tunnel_barriers[0].breakdown_policy = TunnelBreakdownPolicyIR::AbortStage;

        let d_abort = TempDirGuard::new("bd-abort-gpu");
        let err = run_problem(&with_runtime_device(base_bd.clone(), "cuda"), until_s, d_abort.path())
            .expect_err("CUDA abort_stage must abort when |dPhi| > v_breakdown");
        assert!(
            err.message.contains(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED),
            "CUDA breakdown abort must contain {ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED}, got: {}",
            err.message
        );

        let mut base_warn = base_bd;
        base_warn.tunnel_barriers[0].breakdown_policy = TunnelBreakdownPolicyIR::WarnAndRecord;
        let d_warn_cpu = TempDirGuard::new("bd-warn-parity-cpu");
        let d_warn_gpu = TempDirGuard::new("bd-warn-parity-gpu");
        let r_warn_cpu = run_problem(&with_runtime_device(base_warn.clone(), "cpu"), until_s, d_warn_cpu.path())
            .expect("CPU warn_and_record");
        let r_warn_gpu = run_problem(&with_runtime_device(base_warn, "cuda"), until_s, d_warn_gpu.path())
            .expect("CUDA warn_and_record");
        assert_state_and_electrical_parity(
            "breakdown-warn-and-record",
            &r_warn_gpu,
            &r_warn_cpu,
            d_warn_gpu.path(),
            d_warn_cpu.path(),
            1.0e-7,
            1.0e-6,
        );
        assert_eq!(read_electrical_final(d_warn_gpu.path())["breakdown_triggered"], true);
        assert_strict_cuda_residency("breakdown-warn-and-record", d_warn_gpu.path(), false);

        // 2. Forced CUDA with frozen_spins must fail closed (no silent CPU fallback)
        let mut frozen = with_runtime_device(
            mtj_m12_three_layer_problem(false, false, false, "heun", dt_s, circuit_four_terminal()),
            "cuda",
        );
        frozen.magnetization_constraints = vec![MagnetizationConstraintIR::FrozenSpins(
            FrozenSpinsIR {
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
            },
        )];
        let d_frozen = TempDirGuard::new("frozen-fail-gpu");
        let err = run_problem(&frozen, until_s, d_frozen.path())
            .expect_err("CUDA M1.2 MTJ with frozen_spins must fail closed");
        assert!(
            err.message.contains(ERR_MTJ_STRICT_GPU_RESIDENCY_VIOLATION)
                || err.message.contains("frozen_spins")
                || err.message.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN),
            "unexpected error for frozen_spins CUDA M1.2 MTJ: {}",
            err.message
        );
    }
}
