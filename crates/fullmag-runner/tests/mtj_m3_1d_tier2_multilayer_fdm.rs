use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::{
    cell_jacobian_determinants, cell_scaled_jacobians, mixed_v3_body_material_field_digest,
    mixed_v3_certificate_digest, mixed_v3_deterministic_inputs, mixed_v3_element_order_digest,
    mixed_v3_interface_marker_digest, mixed_v3_node_order_digest,
    mixed_v3_scalar_tie_pairs_digest, validate_mixed_layer_topology_certificate_v3_against_mesh,
    BackendPlanIR, BackendPolicyIR, BackendTarget, BodyMaterialFieldV3IR, BodyPairContactV3IR,
    ChargeBoundaryIR, ChargeSolverPolicyIR, ChargeTransportDefinitionIR,
    ChargeTransportMaterialAssignmentIR, ChargeTransportMaterialIR, ConstraintActivationIR,
    CurrentModuleIR, CurrentTransportModelIR, DisabledReactionIR, DiscretizationHintsIR,
    DynamicsIR, EmptySelectionPolicyIR, EnergyTermIR, ExactSweepEvidenceV3IR, ExecutionDevice,
    ExecutionMode, ExecutionPrecision, FdmGridHintsIR, FdmHintsIR, FemCellMeshPartIR,
    FemCellTypeIR, FemConnectivityIR, FemDomainMeshAssetIR, FemDomainRegionMarkerIR,
    FemFacetConnectivityIR, FemFacetRoleIR, FemFacetTypeIR, FemHintsIR,
    FemSharedDomainBuildReportIR, FrozenReferencePolicyIR, FrozenSpinsIR, GeometryAssetsIR,
    GeometryEntryIR, GeometryIR, InactiveSelectionPolicyIR, InitialMagnetizationIR,
    InterfaceFacetPairV3IR, InterfaceMarkerV3IR, LinearTransportSolverPolicyIR, MagnetIR,
    MagnetizationConstraintIR, MagneticRegionV3IR, MaterialIR, MeshIR, MixedLayerTopologyCertificateV3IR, MultilayerAxisIR,
    OutputIR, PhysicsObjectIR, PhysicsObjectTypeIR, ProblemIR, ProblemMeta, ReactionLengthIR,
    RegionIR, RegionRefIR, RelaxStopIR, RelaxationAlgorithmIR, RequestedTransportExecutionIR,
    SamplingIR, SelectionExprIR, SelectionMembershipPolicyIR, SpinBoundaryIR, SpinInterfaceIR,
    SpinMemoryLossReservoirIR, SpinSolverPolicyIR, SpinTorqueModuleIR,
    SpinTransportMaterialAssignmentIR, SpinTransportMaterialIR, SpinTransportModeIR,
    SpinTransportModuleIR, StudyIR, SurfaceRefIR, SurfaceSelectorIR, TimeEnvelopeIR,
    TransportCouplingIR, TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR,
    TunnelBreakdownPolicyIR, TunnelRefreshModeIR, FROZEN_SPINS_SCHEMA_VERSION,
    MIXED_CERTIFICATE_V3_SCHEMA_VERSION, MIXED_V3_GMSH_VERSION, MIXED_V3_QUALITY_METRIC,
    MIXED_V3_STRATEGY_BODY_ONLY,
};
use fullmag_plan::mtj::{
    ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN, ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN,
};
use fullmag_plan::plan;
use fullmag_runner::{run_problem, RunResult, RunStatus};
#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
use fullmag_runner::run_fem_tier2_spin_transport_session;

const GAMMA0_DEFAULT: f64 = 2.211e5;
const FDM_TIER2_OP_V1: &str = "fdm_charge_spin_multilayer_fv.v1";
const FEM_TIER2_OP_V1: &str = "fem_charge_spin_broken_h1_mortar.v1";
const TIER2_RESIDUAL_V1: &str = "transport_balance_integrated_l2.v1";
const TIER2_CONSTITUTIVE_V1: &str = "transport_constitutive.reciprocal.fullmag.v1";

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-m3-1d-{tag}-{}-{seq}",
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

fn read_tier2_final(dir: &Path) -> serde_json::Value {
    let path = dir.join("mtj/tier2_spin_transport_final.v1.json");
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("missing Tier-2 final artifact at {}: {e}", path.display())
    });
    serde_json::from_str(&raw).expect("parse mtj/tier2_spin_transport_final.v1.json")
}

fn read_metadata_json(dir: &Path) -> serde_json::Value {
    let path = dir.join("metadata.json");
    let raw = fs::read_to_string(&path).expect("read metadata.json");
    serde_json::from_str(&raw).expect("parse metadata.json")
}

fn assert_scalar_close(label: &str, actual: f64, expected: f64, rel_tol: f64, abs_tol: f64) {
    let scale = actual.abs().max(expected.abs());
    let diff = (actual - expected).abs();
    let tol = rel_tol * scale + abs_tol;
    assert!(
        diff <= tol,
        "{label}: actual={actual:.12e} expected={expected:.12e} diff={diff:.3e} tol={tol:.3e}"
    );
}

fn assert_vec3_field_close(
    label: &str,
    actual: &serde_json::Value,
    expected: &serde_json::Value,
    rel_tol: f64,
    abs_tol: f64,
) {
    let a = actual.as_array().expect("actual vec3 array");
    let e = expected.as_array().expect("expected vec3 array");
    assert_eq!(a.len(), 3, "{label} len");
    assert_eq!(e.len(), 3, "{label} expected len");
    for c in 0..3 {
        assert_scalar_close(
            &format!("{label}[{c}]"),
            a[c].as_f64().unwrap(),
            e[c].as_f64().unwrap(),
            rel_tol,
            abs_tol,
        );
    }
}

fn linear_policy() -> LinearTransportSolverPolicyIR {
    LinearTransportSolverPolicyIR {
        relative_tolerance: 1.0e-14,
        absolute_tolerance: 0.0,
        max_iterations: 4000,
    }
}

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

fn assert_strict_cuda_residency(label: &str, gpu_dir: &Path) {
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
    let telem = &prov["fdm_multilayer_transfer_telemetry"];
    assert_eq!(
        telem["warm_step_h2d_transfer_count"], 0,
        "{label}: warm_step_h2d_transfer_count must be zero"
    );
    assert_eq!(
        telem["warm_step_d2h_transfer_count"], 0,
        "{label}: warm_step_d2h_transfer_count must be zero"
    );

    let t2 = read_tier2_final(gpu_dir);
    assert_eq!(
        t2["warm_step_h2d_bytes"], 0,
        "{label}: Tier-2 warm_step_h2d_bytes must be 0"
    );
    assert_eq!(
        t2["warm_step_d2h_bytes"], 0,
        "{label}: Tier-2 warm_step_d2h_bytes must be 0"
    );
}

#[allow(clippy::too_many_arguments)]
fn build_fdm_nm_fm_bilayer_problem(
    lx: f64,
    ly: f64,
    dx: f64,
    dy: f64,
    dz_pt: f64,
    nz_pt: usize,
    dz_fm: f64,
    nz_fm: usize,
    m_fm_init: [f64; 3],
    theta_sh_pt: f64,
    v_bias: f64,
    spin_bottom: [f64; 3],
    use_spin_sink_bottom: bool,
    enable_ahe_amr: bool,
    integrator: &str,
    dt_s: f64,
) -> ProblemIR {
    let l_pt = (nz_pt as f64) * dz_pt;
    let l_fm = (nz_fm as f64) * dz_fm;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_1d_nm_fm_bilayer".to_string();
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pt".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pt_box".to_string(),
                    size: [lx, ly, l_pt],
                }),
                by: [0.0, 0.0, 0.5 * l_pt],
            },
            GeometryEntryIR::Translate {
                name: "fm".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fm_box".to_string(),
                    size: [lx, ly, l_fm],
                }),
                by: [0.0, 0.0, l_pt + 0.5 * l_fm],
            },
        ],
    };
    ir.regions = vec![RegionIR {
        name: "fm_reg".to_string(),
        geometry: "fm".to_string(),
    }];
    ir.materials = vec![MaterialIR {
        name: "CoFeB".to_string(),
        saturation_magnetisation: 1.0e6,
        exchange_stiffness: 1.3e-11,
        damping: 0.02,
        ..Default::default()
    }];
    ir.magnets = vec![MagnetIR {
        object_id: Some("fm".to_string()),
        name: "fm".to_string(),
        region: "fm_reg".to_string(),
        material: "CoFeB".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: normalize3(m_fm_init),
        }),
        absorbing_boundary: None,
    }];
    ir.physics_objects = vec![
        PhysicsObjectIR::new("pt", "pt", PhysicsObjectTypeIR::Conductor, "pt"),
        PhysicsObjectIR::new("fm", "fm", PhysicsObjectTypeIR::Ferromagnet, "fm"),
    ];
    ir.energy_terms = vec![EnergyTermIR::Exchange];
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx, dy, dz_fm],
            default_cell: Some([dx, dy, dz_fm]),
            per_magnet: Some(BTreeMap::from([
                ("pt".to_string(), FdmGridHintsIR { cell: [dx, dy, dz_pt] }),
                ("fm".to_string(), FdmGridHintsIR { cell: [dx, dy, dz_fm] }),
            ])),
            demag: None,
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
            gyromagnetic_ratio: GAMMA0_DEFAULT,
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
                every_seconds: dt_s,
            }],
        },
        mechanics: None,
    };

    let pt_ref = RegionRefIR {
        object_id: "pt".to_string(),
        region_id: None,
    };
    let fm_ref = RegionRefIR {
        object_id: "fm".to_string(),
        region_id: None,
    };

    let (sigma_par, sigma_perp, sigma_ahe) = if enable_ahe_amr {
        (2.2e6, 1.9e6, 0.05e6)
    } else {
        (2.0e6, 2.0e6, 0.0)
    };

    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "charge".to_string(),
        model: CurrentTransportModelIR::MagnetoresistivePoisson,
        current_density: None,
        solve_region: None,
        conductivity_s_per_m: None,
        coupling: TransportCouplingIR::Bidirectional,
        time_envelope: Some(TimeEnvelopeIR::Constant { value: 1.0 }),
        definition: Some(ChargeTransportDefinitionIR {
            domain: vec![pt_ref.clone(), fm_ref.clone()],
            materials: vec![
                ChargeTransportMaterialAssignmentIR {
                    region: pt_ref.clone(),
                    material: ChargeTransportMaterialIR {
                        sigma_spm: 5.0e6,
                        sigma_parallel_spm: Some(5.0e6),
                        sigma_perpendicular_spm: Some(5.0e6),
                        sigma_ahe_spm: Some(0.0),
                    },
                },
                ChargeTransportMaterialAssignmentIR {
                    region: fm_ref.clone(),
                    material: ChargeTransportMaterialIR {
                        sigma_spm: 2.0e6,
                        sigma_parallel_spm: Some(sigma_par),
                        sigma_perpendicular_spm: Some(sigma_perp),
                        sigma_ahe_spm: Some(sigma_ahe),
                    },
                },
            ],
            boundaries: vec![
                ChargeBoundaryIR::VoltageElectrode {
                    id: "pt_bot".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "pt".to_string(),
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    }],
                    potential_v: v_bias,
                },
                ChargeBoundaryIR::VoltageElectrode {
                    id: "fm_top".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "fm".to_string(),
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    }],
                    potential_v: 0.0,
                },
            ],
            gauge: fullmag_ir::ChargePotentialGaugeIR::DirichletReference,
            solver: ChargeSolverPolicyIR {
                engine: "auto".to_string(),
                linear: linear_policy(),
                physical_residual_version: TIER2_RESIDUAL_V1.to_string(),
                operator_version: FDM_TIER2_OP_V1.to_string(),
            },
            conservative_current_view: None,
            conservative_current_source: None,
            external_lead_preparation: None,
            structured_current_closure: None,
        }),
    }];

    let bottom_spin_bc = if use_spin_sink_bottom {
        SpinBoundaryIR::SpinSink {
            id: "pt_bot_sink".to_string(),
            surfaces: vec![SurfaceRefIR {
                object_id: "pt".to_string(),
                surface_id: "bottom".to_string(),
                orientation: [0.0, 0.0, -1.0],
            }],
        }
    } else {
        SpinBoundaryIR::SpecifiedSpinPotential {
            id: "pt_bot_spin".to_string(),
            surfaces: vec![SurfaceRefIR {
                object_id: "pt".to_string(),
                surface_id: "bottom".to_string(),
                orientation: [0.0, 0.0, -1.0],
            }],
            spin_potential_v: spin_bottom,
        }
    };

    ir.spin_transport_modules = vec![SpinTransportModuleIR {
        schema_version: "spin_transport.v1".to_string(),
        id: "spin".to_string(),
        current_source_id: "charge".to_string(),
        mode: SpinTransportModeIR::Steady,
        domain: vec![pt_ref.clone(), fm_ref.clone()],
        materials: vec![
            SpinTransportMaterialAssignmentIR {
                region: pt_ref.clone(),
                material: SpinTransportMaterialIR {
                    sigma_s_spm: 4.5e6,
                    polarization_p: 0.0,
                    theta_sh: theta_sh_pt,
                    lambda_sf_m: 3.0e-9,
                    lambda_j_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                    lambda_phi_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                    spin_capacitance_as_per_v_m3: None,
                    capacitance_formula_version: None,
                    density_of_states_per_spin_j_inv_m3: None,
                },
            },
            SpinTransportMaterialAssignmentIR {
                region: fm_ref.clone(),
                material: SpinTransportMaterialIR {
                    sigma_s_spm: 1.8e6,
                    polarization_p: 0.4,
                    theta_sh: 0.0,
                    lambda_sf_m: 10.0e-9,
                    lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
                    lambda_phi_m: ReactionLengthIR::Enabled(2.0e-9),
                    spin_capacitance_as_per_v_m3: None,
                    capacitance_formula_version: None,
                    density_of_states_per_spin_j_inv_m3: None,
                },
            },
        ],
        interfaces: vec![SpinInterfaceIR::MixingConductance {
            id: "pt_fm_mix".to_string(),
            normal_to_ferromagnet: [0.0, 0.0, 1.0],
            normal_side: pt_ref,
            ferromagnet_side: fm_ref.clone(),
            normal_surface: None,
            ferromagnet_surface: None,
            g_up_spm2: 1.8e14,
            g_down_spm2: 0.6e14,
            g_r_spm2: 4.2e14,
            g_i_spm2: 0.5e14,
            g_sml_spm2: 0.0,
            spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                g_n_spm2: 1.0e14,
                g_f_spm2: 0.9e14,
                g_lattice_spm2: 0.8e14,
                formula_version: "sml_reservoir.fullmag.v2".to_string(),
            }),
            absorption: "full".to_string(),
            formula_version: "magnetoelectronic.fullmag.v2".to_string(),
        }],
        boundaries: vec![
            bottom_spin_bc,
            SpinBoundaryIR::SpinSink {
                id: "fm_top_sink".to_string(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "fm".to_string(),
                    surface_id: "top".to_string(),
                    orientation: [0.0, 0.0, 1.0],
                }],
            },
        ],
        solver: SpinSolverPolicyIR {
            engine: "auto".to_string(),
            linear: linear_policy(),
            physical_residual_version: TIER2_RESIDUAL_V1.to_string(),
            operator_version: FDM_TIER2_OP_V1.to_string(),
            default_external_boundary: "spin_insulating".to_string(),
            reciprocal_nonlinear: None,
        },
        requested_execution: RequestedTransportExecutionIR {
            discretization: BackendTarget::Fdm,
            device: ExecutionDevice::Auto,
            precision: ExecutionPrecision::Double,
            execution_mode: ExecutionMode::Strict,
        },
        constitutive_version: TIER2_CONSTITUTIVE_V1.to_string(),
    }];

    ir.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
        schema_version: "drift_diffusion_spin_torque.v1".to_string(),
        id: "fm_torque".to_string(),
        solve_id: "spin".to_string(),
        target: fm_ref,
        formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
    }];
    ir.external_circuits.clear();
    ir.tunnel_barriers.clear();
    ir.couplings.clear();
    ir.exchange_bias_interfaces.clear();
    ir.interfacial_anisotropies.clear();
    ir
}

fn build_fdm_unequal_dz_pmtj_problem(
    m_rl: [f64; 3],
    m_fl: [f64; 3],
    integrator: &str,
    dt_s: f64,
) -> ProblemIR {
    let lx = 8.0e-9;
    let ly = 8.0e-9;
    let dx = 4.0e-9;
    let dy = 4.0e-9;
    let dz_rl = 2.0e-9;
    let nz_rl = 2usize;
    let l_rl = (nz_rl as f64) * dz_rl;
    let mgo_gap = 1.0e-9;
    let dz_fl = 1.5e-9;
    let nz_fl = 2usize;
    let l_fl = (nz_fl as f64) * dz_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_1d_unequal_dz_pmtj".to_string();
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [lx, ly, l_rl],
                }),
                by: [0.0, 0.0, 0.5 * l_rl],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [lx, ly, l_fl],
                }),
                by: [0.0, 0.0, l_rl + mgo_gap + 0.5 * l_fl],
            },
        ],
    };
    ir.regions = vec![
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    ir.materials = vec![MaterialIR {
        name: "CoFeB".to_string(),
        saturation_magnetisation: 1.0e6,
        exchange_stiffness: 1.3e-11,
        damping: 0.02,
        ..Default::default()
    }];
    ir.magnets = vec![
        MagnetIR {
            object_id: Some("rl".to_string()),
            name: "rl".to_string(),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3(m_rl),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            object_id: Some("fl".to_string()),
            name: "fl".to_string(),
            region: "fl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3(m_fl),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.physics_objects = vec![
        PhysicsObjectIR::new("rl", "rl", PhysicsObjectTypeIR::Ferromagnet, "rl"),
        PhysicsObjectIR::new("fl", "fl", PhysicsObjectTypeIR::Ferromagnet, "fl"),
    ];
    ir.energy_terms = vec![EnergyTermIR::Exchange];
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx, dy, dz_rl],
            default_cell: Some([dx, dy, dz_rl]),
            per_magnet: Some(BTreeMap::from([
                ("rl".to_string(), FdmGridHintsIR { cell: [dx, dy, dz_rl] }),
                ("fl".to_string(), FdmGridHintsIR { cell: [dx, dy, dz_fl] }),
            ])),
            demag: None,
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
            gyromagnetic_ratio: GAMMA0_DEFAULT,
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
                every_seconds: dt_s,
            }],
        },
        mechanics: None,
    };

    let rl_ref = RegionRefIR {
        object_id: "rl".to_string(),
        region_id: None,
    };
    let fl_ref = RegionRefIR {
        object_id: "fl".to_string(),
        region_id: None,
    };

    let charge_mat = |reg: RegionRefIR| ChargeTransportMaterialAssignmentIR {
        region: reg,
        material: ChargeTransportMaterialIR {
            sigma_spm: 2.0e6,
            sigma_parallel_spm: Some(2.2e6),
            sigma_perpendicular_spm: Some(1.9e6),
            sigma_ahe_spm: Some(0.05e6),
        },
    };
    let spin_mat = |reg: RegionRefIR| SpinTransportMaterialAssignmentIR {
        region: reg,
        material: SpinTransportMaterialIR {
            sigma_s_spm: 1.8e6,
            polarization_p: 0.4,
            theta_sh: 0.0,
            lambda_sf_m: 10.0e-9,
            lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
            lambda_phi_m: ReactionLengthIR::Enabled(2.0e-9),
            spin_capacitance_as_per_v_m3: None,
            capacitance_formula_version: None,
            density_of_states_per_spin_j_inv_m3: None,
        },
    };

    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "charge".to_string(),
        model: CurrentTransportModelIR::MagnetoresistivePoisson,
        current_density: None,
        solve_region: None,
        conductivity_s_per_m: None,
        coupling: TransportCouplingIR::Bidirectional,
        time_envelope: Some(TimeEnvelopeIR::Constant { value: 1.0 }),
        definition: Some(ChargeTransportDefinitionIR {
            domain: vec![rl_ref.clone(), fl_ref.clone()],
            materials: vec![charge_mat(rl_ref.clone()), charge_mat(fl_ref.clone())],
            boundaries: vec![
                ChargeBoundaryIR::VoltageElectrode {
                    id: "rl_bot".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "rl".to_string(),
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    }],
                    potential_v: 0.05,
                },
                ChargeBoundaryIR::VoltageElectrode {
                    id: "fl_top".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "fl".to_string(),
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    }],
                    potential_v: 0.0,
                },
            ],
            gauge: fullmag_ir::ChargePotentialGaugeIR::DirichletReference,
            solver: ChargeSolverPolicyIR {
                engine: "auto".to_string(),
                linear: linear_policy(),
                physical_residual_version: TIER2_RESIDUAL_V1.to_string(),
                operator_version: FDM_TIER2_OP_V1.to_string(),
            },
            conservative_current_view: None,
            conservative_current_source: None,
            external_lead_preparation: None,
            structured_current_closure: None,
        }),
    }];
    ir.spin_transport_modules = vec![SpinTransportModuleIR {
        schema_version: "spin_transport.v1".to_string(),
        id: "spin".to_string(),
        current_source_id: "charge".to_string(),
        mode: SpinTransportModeIR::Steady,
        domain: vec![rl_ref.clone(), fl_ref.clone()],
        materials: vec![spin_mat(rl_ref.clone()), spin_mat(fl_ref.clone())],
        interfaces: Vec::new(),
        boundaries: vec![
            SpinBoundaryIR::SpinSink {
                id: "rl_bot_sink".to_string(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "rl".to_string(),
                    surface_id: "bottom".to_string(),
                    orientation: [0.0, 0.0, -1.0],
                }],
            },
            SpinBoundaryIR::SpinSink {
                id: "fl_top_sink".to_string(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "fl".to_string(),
                    surface_id: "top".to_string(),
                    orientation: [0.0, 0.0, 1.0],
                }],
            },
        ],
        solver: SpinSolverPolicyIR {
            engine: "auto".to_string(),
            linear: linear_policy(),
            physical_residual_version: TIER2_RESIDUAL_V1.to_string(),
            operator_version: FDM_TIER2_OP_V1.to_string(),
            default_external_boundary: "spin_insulating".to_string(),
            reciprocal_nonlinear: None,
        },
        requested_execution: RequestedTransportExecutionIR {
            discretization: BackendTarget::Fdm,
            device: ExecutionDevice::Auto,
            precision: ExecutionPrecision::Double,
            execution_mode: ExecutionMode::Strict,
        },
        constitutive_version: TIER2_CONSTITUTIVE_V1.to_string(),
    }];
    ir.spin_torque_modules = vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
        schema_version: "drift_diffusion_spin_torque.v1".to_string(),
        id: "fl_torque".to_string(),
        solve_id: "spin".to_string(),
        target: fl_ref,
        formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
    }];
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "rl".to_string(),
            upper_object_id: "fl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: None,
        tmr_0: None,
        g_p: Some(1.0e11),
        g_ap: Some(1.0e11 / 2.5),
        v_half: None,
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        v_breakdown: 1.5,
        breakdown_policy: TunnelBreakdownPolicyIR::WarnAndRecord,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(mgo_gap),
        reaction_on_reference: true,
        enabled: true,
    }];
    ir.external_circuits.clear();
    ir.couplings.clear();
    ir.exchange_bias_interfaces.clear();
    ir.interfacial_anisotropies.clear();
    ir
}

fn assert_fdm_cpu_gpu_tier2_parity(
    label: &str,
    gpu_res: &RunResult,
    cpu_res: &RunResult,
    gpu_dir: &Path,
    cpu_dir: &Path,
) {
    assert_eq!(gpu_res.status, RunStatus::Completed, "{label}: GPU completed");
    assert_eq!(cpu_res.status, RunStatus::Completed, "{label}: CPU completed");
    assert_eq!(
        gpu_res.final_magnetization.len(),
        cpu_res.final_magnetization.len()
    );
    let max_dm = gpu_res
        .final_magnetization
        .iter()
        .zip(cpu_res.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        max_dm <= 1.0e-10,
        "{label}: final_magnetization max diff {max_dm:.3e} > 1e-10"
    );

    let gt = read_tier2_final(gpu_dir);
    let ct = read_tier2_final(cpu_dir);
    assert_eq!(gt["schema_version"], "mtj_tier2_spin_transport_final.v1");
    assert_eq!(ct["schema_version"], "mtj_tier2_spin_transport_final.v1");

    for (tag, val) in [("GPU", &gt), ("CPU", &ct)] {
        assert!(
            val["max_onsager_asymmetry"].as_f64().unwrap() < 1.0e-14,
            "{label}/{tag}: Onsager asymmetry too large: {}",
            val["max_onsager_asymmetry"]
        );
        assert!(
            val["max_sml_flux_balance_err_a"].as_f64().unwrap() < 1.0e-13,
            "{label}/{tag}: SML flux balance error too large: {}",
            val["max_sml_flux_balance_err_a"]
        );
        assert!(
            val["torque_balance_rel_error"].as_f64().unwrap() < 1.0e-10,
            "{label}/{tag}: torque_balance_rel_error too large: {}",
            val["torque_balance_rel_error"]
        );
    }

    assert_scalar_close(
        &format!("{label}.total_charge_current_a"),
        gt["total_charge_current_a"].as_f64().unwrap(),
        ct["total_charge_current_a"].as_f64().unwrap(),
        1.0e-10,
        1.0e-18,
    );
    assert_scalar_close(
        &format!("{label}.max_torque_per_s"),
        gt["max_torque_per_s"].as_f64().unwrap(),
        ct["max_torque_per_s"].as_f64().unwrap(),
        1.0e-10,
        1.0e-6,
    );
    assert_scalar_close(
        &format!("{label}.total_sml_power_w"),
        gt["total_sml_power_w"].as_f64().unwrap(),
        ct["total_sml_power_w"].as_f64().unwrap(),
        1.0e-10,
        1.0e-22,
    );

    let g_ifaces = gt["interfaces"].as_array().unwrap();
    let c_ifaces = ct["interfaces"].as_array().unwrap();
    assert_eq!(g_ifaces.len(), c_ifaces.len());
    for (idx, (gi, ci)) in g_ifaces.iter().zip(c_ifaces.iter()).enumerate() {
        assert_scalar_close(
            &format!("{label}.iface[{idx}].charge_current_a"),
            gi["charge_current_a"].as_f64().unwrap(),
            ci["charge_current_a"].as_f64().unwrap(),
            1.0e-10,
            1.0e-18,
        );
        for vec_key in [
            "incoming_longitudinal_a",
            "backflow_longitudinal_a",
            "absorbed_transverse_a",
            "normal_to_reservoir_a",
            "ferromagnet_to_reservoir_a",
            "reservoir_to_lattice_a",
            "from_side_outgoing_a",
            "to_side_transmitted_a",
        ] {
            assert_vec3_field_close(
                &format!("{label}.iface[{idx}].{vec_key}"),
                &gi[vec_key],
                &ci[vec_key],
                1.0e-10,
                1.0e-18,
            );
        }
        assert_scalar_close(
            &format!("{label}.iface[{idx}].sml_surface_power_w"),
            gi["sml_surface_power_w"].as_f64().unwrap(),
            ci["sml_surface_power_w"].as_f64().unwrap(),
            1.0e-10,
            1.0e-22,
        );
    }

    assert_strict_cuda_residency(label, gpu_dir);
}

#[test]
fn tier2_unequal_dz_nm_fm_mixing_sml_cpu_gpu_parity_and_zero_warm_transfers() {
    let dt_s = 1.0e-13;
    let until_s = 3.0e-13;
    let ir_base = build_fdm_nm_fm_bilayer_problem(
        8.0e-9,
        8.0e-9,
        4.0e-9,
        4.0e-9,
        1.0e-9,
        4,
        2.0e-9,
        2,
        [0.6, 0.15, 0.785],
        0.12,
        0.04,
        [1.0e-3, 0.0, 0.0],
        false,
        true,
        "heun",
        dt_s,
    );

    let cpu_dir = TempDirGuard::new("nmfm-cpu");
    let cpu_res = run_problem(&with_runtime_device(ir_base.clone(), "cpu"), until_s, cpu_dir.path())
        .expect("CPU unequal-dz NM|FM Tier-2 run");
    assert_eq!(cpu_res.status, RunStatus::Completed);

    let cpu_t2 = read_tier2_final(cpu_dir.path());
    assert!(cpu_t2["total_charge_current_a"].as_f64().unwrap() > 0.0);
    assert!(cpu_t2["max_torque_per_s"].as_f64().unwrap() > 0.0);
    assert!(cpu_t2["total_sml_power_w"].as_f64().unwrap() > 0.0);
    assert!(cpu_t2["max_onsager_asymmetry"].as_f64().unwrap() < 1.0e-14);
    assert!(cpu_t2["max_sml_flux_balance_err_a"].as_f64().unwrap() < 1.0e-13);
    assert!(cpu_t2["torque_balance_rel_error"].as_f64().unwrap() < 1.0e-10);

    // Ensure FM magnetization evolved dynamically under Tier-2 torque.
    let m0 = normalize3([0.6, 0.15, 0.785]);
    let dm0 = (cpu_res.final_magnetization[0][0] - m0[0]).abs()
        + (cpu_res.final_magnetization[0][1] - m0[1]).abs()
        + (cpu_res.final_magnetization[0][2] - m0[2]).abs();
    assert!(dm0 > 1.0e-8, "FM magnetization must evolve under Tier-2 torque: dm={dm0}");

    if !cuda_ready("tier2_unequal_dz_nm_fm_mixing_sml_cpu_gpu_parity_and_zero_warm_transfers") {
        return;
    }
    let gpu_dir = TempDirGuard::new("nmfm-gpu");
    let gpu_res = run_problem(&with_runtime_device(ir_base, "cuda"), until_s, gpu_dir.path())
        .expect("CUDA unequal-dz NM|FM Tier-2 run");
    assert_fdm_cpu_gpu_tier2_parity(
        "unequal_dz_nm_fm_heun",
        &gpu_res,
        &cpu_res,
        gpu_dir.path(),
        cpu_dir.path(),
    );
}

#[test]
fn tier2_unequal_dz_pmtj_tunnel_tmr_and_dynamic_rk4_cpu_gpu_parity() {
    let dt_s = 1.0e-13;
    let until_s = 2.0e-13;

    let ir_p = build_fdm_unequal_dz_pmtj_problem([0.0, 0.0, 1.0], [0.0, 0.0, 1.0], "rk4", dt_s);
    let ir_ap = build_fdm_unequal_dz_pmtj_problem([0.0, 0.0, 1.0], [0.0, 0.0, -1.0], "rk4", dt_s);
    let ir_90 = build_fdm_unequal_dz_pmtj_problem([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], "rk4", dt_s);

    let d_p_cpu = TempDirGuard::new("pmtj-p-cpu");
    let d_ap_cpu = TempDirGuard::new("pmtj-ap-cpu");
    let d_90_cpu = TempDirGuard::new("pmtj-90-cpu");
    let r_p_cpu = run_problem(&with_runtime_device(ir_p.clone(), "cpu"), until_s, d_p_cpu.path())
        .expect("CPU p-MTJ P state");
    let r_ap_cpu = run_problem(&with_runtime_device(ir_ap.clone(), "cpu"), until_s, d_ap_cpu.path())
        .expect("CPU p-MTJ AP state");
    let r_90_cpu = run_problem(&with_runtime_device(ir_90.clone(), "cpu"), until_s, d_90_cpu.path())
        .expect("CPU p-MTJ 90 deg state");

    let i_p = read_tier2_final(d_p_cpu.path())["total_charge_current_a"].as_f64().unwrap();
    let i_ap = read_tier2_final(d_ap_cpu.path())["total_charge_current_a"].as_f64().unwrap();
    let t_90 = read_tier2_final(d_90_cpu.path())["max_torque_per_s"].as_f64().unwrap();
    assert!(i_p > i_ap * 1.5, "TMR contrast required: I_P={i_p}, I_AP={i_ap}");
    assert!(t_90 > 0.0, "90-degree p-MTJ must produce nonzero torque");
    assert_eq!(r_p_cpu.status, RunStatus::Completed);
    assert_eq!(r_ap_cpu.status, RunStatus::Completed);

    if !cuda_ready("tier2_unequal_dz_pmtj_tunnel_tmr_and_dynamic_rk4_cpu_gpu_parity") {
        return;
    }
    let d_p_gpu = TempDirGuard::new("pmtj-p-gpu");
    let d_ap_gpu = TempDirGuard::new("pmtj-ap-gpu");
    let d_90_gpu = TempDirGuard::new("pmtj-90-gpu");
    let r_p_gpu = run_problem(&with_runtime_device(ir_p, "cuda"), until_s, d_p_gpu.path())
        .expect("CUDA p-MTJ P state");
    let r_ap_gpu = run_problem(&with_runtime_device(ir_ap, "cuda"), until_s, d_ap_gpu.path())
        .expect("CUDA p-MTJ AP state");
    let r_90_gpu = run_problem(&with_runtime_device(ir_90, "cuda"), until_s, d_90_gpu.path())
        .expect("CUDA p-MTJ 90 deg state");

    assert_fdm_cpu_gpu_tier2_parity("pmtj_p", &r_p_gpu, &r_p_cpu, d_p_gpu.path(), d_p_cpu.path());
    assert_fdm_cpu_gpu_tier2_parity("pmtj_ap", &r_ap_gpu, &r_ap_cpu, d_ap_gpu.path(), d_ap_cpu.path());
    assert_fdm_cpu_gpu_tier2_parity("pmtj_90", &r_90_gpu, &r_90_cpu, d_90_gpu.path(), d_90_cpu.path());
}

#[cfg(any(feature = "fem-gpu", feature = "fem-native"))]
#[test]
fn tier2_fdm_vs_fem_cross_backend_parity_within_one_percent() {
    let lx = 4.0e-9;
    let ly = 4.0e-9;
    let l1 = 4.0e-9;
    let l2 = 4.0e-9;
    let nx = 2usize;
    let ny = 2usize;
    let nz_pt = 80usize;
    let nz_fm = 80usize;
    let dx = lx / (nx as f64);
    let dy = ly / (ny as f64);
    let dz_pt = l1 / (nz_pt as f64);
    let dz_fm = l2 / (nz_fm as f64);
    let theta = 40.0_f64.to_radians();
    let m_fm = [0.0, theta.sin(), theta.cos()];
    let dt_s = 1.0e-17;

    // 1. Run Multilayer FDM (CPU & CUDA) on 2x2x(80+80) stack
    let mut fdm_ir = build_fdm_nm_fm_bilayer_problem(
        lx,
        ly,
        dx,
        dy,
        dz_pt,
        nz_pt,
        dz_fm,
        nz_fm,
        m_fm,
        0.12,
        0.04,
        [0.02, 0.0, 0.0],
        false,
        false,
        "heun",
        dt_s,
    );
    if let CurrentModuleIR::CurrentTransport {
        definition: Some(ref mut chg),
        ..
    } = fdm_ir.current_modules[0]
    {
        chg.solver.linear.relative_tolerance = 1.0e-12;
    }
    fdm_ir.spin_transport_modules[0].solver.linear.relative_tolerance = 1.0e-12;
    let cpu_dir = TempDirGuard::new("fdm-fem-cpu");
    let _cpu_res = run_problem(&with_runtime_device(fdm_ir.clone(), "cpu"), dt_s, cpu_dir.path())
        .expect("FDM CPU cross-backend reference");
    let cpu_t2 = read_tier2_final(cpu_dir.path());

    // 2. Build matching conformal swept-prism 4x4x(4+4) FEM Tier-2 problem
    let nx_nodes = nx + 1;
    let ny_nodes = ny + 1;
    let slice_nodes = nx_nodes * ny_nodes;
    let mut nodes = Vec::new();
    let mut push_slice = |z: f64| -> u32 {
        let base = nodes.len() as u32;
        for iy in 0..ny_nodes {
            let y = -0.5 * ly + (iy as f64) * dy;
            for ix in 0..nx_nodes {
                let x = -0.5 * lx + (ix as f64) * dx;
                nodes.push([x, y, z]);
            }
        }
        base
    };
    let mut pt_slices = Vec::with_capacity(nz_pt + 1);
    for k in 0..=nz_pt {
        pt_slices.push(push_slice((k as f64) * dz_pt));
    }
    let mut fm_slices = Vec::with_capacity(nz_fm + 1);
    for k in 0..=nz_fm {
        fm_slices.push(push_slice(l1 + (k as f64) * dz_fm));
    }

    let mut disk_tris = Vec::with_capacity(2 * nx * ny);
    let mut outer_edges = Vec::new();
    let n2d = |ix: usize, iy: usize| -> u32 { (ix + nx_nodes * iy) as u32 };
    for iy in 0..ny {
        for ix in 0..nx {
            let n00 = n2d(ix, iy);
            let n10 = n2d(ix + 1, iy);
            let n11 = n2d(ix + 1, iy + 1);
            let n01 = n2d(ix, iy + 1);
            disk_tris.push([n00, n10, n11]);
            disk_tris.push([n00, n11, n01]);
            if iy == 0 {
                outer_edges.push([n00, n10]);
            }
            if ix + 1 == nx {
                outer_edges.push([n10, n11]);
            }
            if iy + 1 == ny {
                outer_edges.push([n11, n01]);
            }
            if ix == 0 {
                outer_edges.push([n01, n00]);
            }
        }
    }
    let tri_area = 0.5 * dx * dy;

    let mut cell_nodes = Vec::new();
    let mut cell_offsets = Vec::new();
    let mut cell_types = Vec::new();
    let mut mesh_parts = Vec::new();
    let mut element_markers = Vec::new();
    for (slices, nz_l, marker) in [(&pt_slices, nz_pt, 1u32), (&fm_slices, nz_fm, 2u32)] {
        for k in 0..nz_l {
            let b = slices[k];
            let t = slices[k + 1];
            for tri in &disk_tris {
                cell_types.push(FemCellTypeIR::Prism6);
                cell_offsets.push(cell_nodes.len() as u32);
                cell_nodes.extend_from_slice(&[
                    b + tri[0],
                    b + tri[1],
                    b + tri[2],
                    t + tri[0],
                    t + tri[1],
                    t + tri[2],
                ]);
                mesh_parts.push(FemCellMeshPartIR::Magnetic);
                element_markers.push(marker);
            }
        }
    }
    let pt_elem_end = nz_pt * disk_tris.len();
    let fm_elem_start = pt_elem_end;
    let fm_elem_end = fm_elem_start + nz_fm * disk_tris.len();
    cell_offsets.push(cell_nodes.len() as u32);
    let elem_count = cell_types.len();

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = Vec::new();
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut push_facet = |ftype: FemFacetTypeIR, role: FemFacetRoleIR, marker: u32, ns: &[u32]| -> u64 {
        let ord = facet_types.len() as u64;
        facet_types.push(ftype);
        facet_roles.push(role);
        facet_offsets.push(facet_nodes.len() as u32);
        facet_nodes.extend_from_slice(ns);
        boundary_markers.push(marker);
        ord
    };
    for tri in &disk_tris {
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            3,
            &[pt_slices[0] + tri[0], pt_slices[0] + tri[2], pt_slices[0] + tri[1]],
        );
    }
    let mut minus_ords = Vec::with_capacity(disk_tris.len());
    let mut plus_ords = Vec::with_capacity(disk_tris.len());
    let mut minus_tri_nodes = Vec::with_capacity(disk_tris.len());
    let mut plus_tri_nodes = Vec::with_capacity(disk_tris.len());
    let pt_top = *pt_slices.last().unwrap();
    let fm_bot = fm_slices[0];
    for tri in &disk_tris {
        let mn = [pt_top + tri[0], pt_top + tri[1], pt_top + tri[2]];
        let pn = [fm_bot + tri[0], fm_bot + tri[1], fm_bot + tri[2]];
        minus_ords.push(push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            102,
            &mn,
        ));
        plus_ords.push(push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            103,
            &pn,
        ));
        minus_tri_nodes.push(mn);
        plus_tri_nodes.push(pn);
    }
    let fm_top = *fm_slices.last().unwrap();
    for tri in &disk_tris {
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            3,
            &[fm_top + tri[0], fm_top + tri[1], fm_top + tri[2]],
        );
    }
    for (slices, nz_l) in [(&pt_slices, nz_pt), (&fm_slices, nz_fm)] {
        for k in 0..nz_l {
            let b = slices[k];
            let t = slices[k + 1];
            for edge in &outer_edges {
                push_facet(
                    FemFacetTypeIR::Quad4,
                    FemFacetRoleIR::Exterior,
                    3,
                    &[b + edge[0], b + edge[1], t + edge[1], t + edge[0]],
                );
            }
        }
    }
    facet_offsets.push(facet_nodes.len() as u32);
    let facet_count = facet_types.len();

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fdm-fem-parity-bilayer".to_string(),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..elem_count as u64).collect(),
            mesh_parts,
        },
        element_markers,
        facets: FemFacetConnectivityIR {
            global_ordinals: (0..facet_count as u64).collect(),
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: Default::default(),
    };

    let pt_node_set: std::collections::BTreeSet<u32> = (0..fm_bot).collect();
    let fm_node_set: std::collections::BTreeSet<u32> = (fm_bot..(mesh.nodes.len() as u32)).collect();
    let pt_elems: Vec<u64> = (0..pt_elem_end as u64).collect();
    let fm_elems: Vec<u64> = (fm_elem_start as u64..fm_elem_end as u64).collect();
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_pt = mixed_v3_node_order_digest(&pt_node_set);
    let nod_fm = mixed_v3_node_order_digest(&fm_node_set);
    let eod_pt = mixed_v3_element_order_digest(&pt_elems);
    let eod_fm = mixed_v3_element_order_digest(&fm_elems);
    let area_tot = lx * ly;
    let facet_pairs: Vec<InterfaceFacetPairV3IR> = (0..disk_tris.len())
        .map(|i| InterfaceFacetPairV3IR {
            minus_facet_global_ordinal: minus_ords[i],
            plus_facet_global_ordinal: plus_ords[i],
            minus_nodes: minus_tri_nodes[i],
            plus_nodes: plus_tri_nodes[i],
            area_m2: tri_area,
        })
        .collect();
    let mut gamma_if = InterfaceMarkerV3IR {
        marker_name: "Gamma_Pt_FM".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "pt".to_string(),
        plus_object_id: Some("fm".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "split_coincident_pair".to_string(),
        facet_count: facet_pairs.len() as u64,
        area_m2: area_tot,
        max_in_plane_offset_m: 0.0,
        facet_pairs,
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_if.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_if).unwrap();

    let mut pt_field = BodyMaterialFieldV3IR {
        object_id: "pt".to_string(),
        field_basis: "element_dg0".to_string(),
        coefficient_domains: vec![
            "Ms".into(),
            "Aex".into(),
            "alpha".into(),
            "Ku1".into(),
            "anisotropy_axis".into(),
        ],
        air_interpolation_policy: "forbidden".to_string(),
        cross_body_interpolation_policy: "forbidden".to_string(),
        node_order_digest: nod_pt.clone(),
        element_order_digest: eod_pt.clone(),
        field_digest: String::new(),
        values: BTreeMap::from([
            ("Ms".into(), serde_json::json!(0.0)),
            ("Aex".into(), serde_json::json!(0.0)),
            ("alpha".into(), serde_json::json!(0.0)),
            ("Ku1".into(), serde_json::json!(0.0)),
            ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
        ]),
    };
    pt_field.field_digest =
        mixed_v3_body_material_field_digest(&pt_field, "v3", &topo, 1, 1).unwrap();

    let mut fm_field = BodyMaterialFieldV3IR {
        object_id: "fm".to_string(),
        field_basis: "element_dg0".to_string(),
        coefficient_domains: vec![
            "Ms".into(),
            "Aex".into(),
            "alpha".into(),
            "Ku1".into(),
            "anisotropy_axis".into(),
        ],
        air_interpolation_policy: "forbidden".to_string(),
        cross_body_interpolation_policy: "forbidden".to_string(),
        node_order_digest: nod_fm.clone(),
        element_order_digest: eod_fm.clone(),
        field_digest: String::new(),
        values: BTreeMap::from([
            ("Ms".into(), serde_json::json!(1.0e6)),
            ("Aex".into(), serde_json::json!(1.3e-11)),
            ("alpha".into(), serde_json::json!(0.02)),
            ("Ku1".into(), serde_json::json!(0.0)),
            ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
        ]),
    };
    fm_field.field_digest = mixed_v3_body_material_field_digest(&fm_field, "v3", &topo, 2, 2).unwrap();

    let ties: Vec<[u32; 2]> = (0..slice_nodes as u32)
        .map(|k| [pt_top + k, fm_bot + k])
        .collect();
    let ties_digest = Some(mixed_v3_scalar_tie_pairs_digest(&ties));
    let v_pt = lx * ly * l1;
    let v_fm = lx * ly * l2;
    let pt_planes: Vec<f64> = (0..=nz_pt).map(|k| (k as f64) * dz_pt).collect();
    let fm_planes: Vec<f64> = (0..=nz_fm).map(|k| l1 + (k as f64) * dz_fm).collect();

    let mut by_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut by_part: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut jacobians: Vec<f64> = Vec::with_capacity(elem_count * 6);
    let mut scaled_jacobians: Vec<f64> = Vec::with_capacity(elem_count * 6);
    for (ord, &cell_type) in mesh.cells.types.iter().enumerate() {
        *by_marker
            .entry(mesh.element_markers[ord].to_string())
            .or_default()
            .entry("prism6".to_string())
            .or_default() += 1;
        *by_part
            .entry("magnetic".to_string())
            .or_default()
            .entry("prism6".to_string())
            .or_default() += 1;
        let pts: Vec<[f64; 3]> = mesh
            .cells
            .item_nodes(ord)
            .unwrap()
            .iter()
            .map(|&n| mesh.nodes[n as usize])
            .collect();
        jacobians.extend(cell_jacobian_determinants(cell_type, &pts));
        scaled_jacobians.extend(cell_scaled_jacobians(cell_type, &pts));
    }
    jacobians.sort_by(f64::total_cmp);
    scaled_jacobians.sort_by(f64::total_cmp);
    let jmin_prism = jacobians[0];
    let sj_min = scaled_jacobians[0];
    let sj_pos = (scaled_jacobians.len() - 1) as f64 * 0.05;
    let sj_lo = sj_pos.floor() as usize;
    let sj_hi = sj_pos.ceil() as usize;
    let sj_w = sj_pos - sj_lo as f64;
    let sj_p05 = scaled_jacobians[sj_lo] * (1.0 - sj_w) + scaled_jacobians[sj_hi] * sj_w;

    let mut facets_summary: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for (ord, &role) in mesh.facets.roles.iter().enumerate() {
        let role_str = match role {
            FemFacetRoleIR::Exterior => "exterior",
            FemFacetRoleIR::MaterialInterface => "material_interface",
            FemFacetRoleIR::PeriodicSeam => "periodic_seam",
        };
        let ft_str = match mesh.facets.types[ord] {
            FemFacetTypeIR::Tri3 => "tri3",
            FemFacetTypeIR::Quad4 => "quad4",
        };
        let key = format!("{role_str}:{}", mesh.boundary_markers[ord]);
        *facets_summary
            .entry(key)
            .or_default()
            .entry(ft_str.to_string())
            .or_default() += 1;
    }

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "pt".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".into(), pt_elems.len() as u64)]),
                node_count: pt_node_set.len() as u64,
                element_count: pt_elems.len() as u64,
                volume_m3: v_pt,
                node_order_digest: nod_pt.clone(),
                element_order_digest: eod_pt,
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_pt as u32,
                    realized_layer_count: nz_pt as u32,
                    magnetic_plane_coordinates_m: pt_planes,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_pt,
                }),
            },
            MagneticRegionV3IR {
                object_id: "fm".to_string(),
                body_marker: 2,
                material_marker: 2,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".into(), fm_elems.len() as u64)]),
                node_count: fm_node_set.len() as u64,
                element_count: fm_elems.len() as u64,
                volume_m3: v_fm,
                node_order_digest: nod_fm.clone(),
                element_order_digest: eod_fm,
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_fm as u32,
                    realized_layer_count: nz_fm as u32,
                    magnetic_plane_coordinates_m: fm_planes,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fm,
                }),
            },
        ],
        spacer_regions: Vec::new(),
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fm".to_string(),
            body_b: "pt".to_string(),
            contact_state: "touching_split_interface".to_string(),
            min_gap_m: 0.0,
            shared_node_count: 0,
            spacer_id: None,
            interface_marker_name: Some("Gamma_Pt_FM".to_string()),
        }],
        interface_markers: vec![gamma_if],
        body_material_fields: vec![pt_field, fm_field],
        scalar_potential_tie_pairs: ties,
        scalar_potential_tie_pairs_digest: ties_digest,
        requested_algorithm_3d: 1,
        transition_algorithm_3d: 1,
        tetrahedral_algorithm_3d: 1,
        optimizer: None,
        optimizer_iterations: 0,
        requested_sweep_direction: "z".to_string(),
        resolved_sweep_direction: "z".to_string(),
        transition_shell_thickness_m: 0.0,
        transition_shell_interface_tri3_count: 0,
        interface_marker: 102,
        outer_boundary_marker: 3,
        magnetic_bounds_min_m: [-0.5 * lx, -0.5 * ly, 0.0],
        magnetic_bounds_max_m: [0.5 * lx, 0.5 * ly, l1 + l2],
        airbox_bounds_min_m: [-0.5 * lx, -0.5 * ly, 0.0],
        airbox_bounds_max_m: [0.5 * lx, 0.5 * ly, l1 + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: BTreeMap::from([("prism6".into(), jmin_prism)]),
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".into(), sj_min)]),
        scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".into(), sj_p05)]),
        magnetic_volume_m3: v_pt + v_fm,
        expected_magnetic_volume_m3: v_pt + v_fm,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: v_pt + v_fm,
        expected_shared_domain_volume_m3: v_pt + v_fm,
        shared_domain_relative_volume_error: 0.0,
        marker_coverage_complete: true,
        nonconforming_face_count: 0,
        orphan_face_count: 0,
        nonmanifold_face_count: 0,
        coincident_interface_face_count: 0,
        deterministic_inputs: mixed_v3_deterministic_inputs(
            MIXED_V3_STRATEGY_BODY_ONLY,
            1,
            1,
            1,
            None,
            0,
        ),
        fallbacks_triggered: Vec::new(),
        topology_fingerprint_version: "v3".to_string(),
        topology_fingerprint: topo,
        certificate_digest: String::new(),
        gmsh_version: MIXED_V3_GMSH_VERSION.to_string(),
        strategy: MIXED_V3_STRATEGY_BODY_ONLY.to_string(),
        effective_gmsh_thread_count: 1,
        cell_family_counts_by_marker: by_marker,
        cell_family_counts_by_part: by_part,
        facet_family_counts_by_role_marker: facets_summary,
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("matching FEM bilayer cert_v3 validates");

    let region_markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "pt".to_string(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "fm".to_string(),
            marker: 2,
        },
    ];
    let mut fem_ir = fdm_ir.clone();
    fem_ir.regions = vec![
        RegionIR {
            name: "pt".to_string(),
            geometry: "pt".to_string(),
        },
        RegionIR {
            name: "fm".to_string(),
            geometry: "fm".to_string(),
        },
    ];
    fem_ir.magnets[0].region = "fm".to_string();
    fem_ir.problem_meta = ProblemMeta {
        name: "mtj_m3_1d_fem_parity".to_string(),
        ..fdm_ir.problem_meta.clone()
    };
    fem_ir.geometry_assets = Some(GeometryAssetsIR {
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: region_markers.clone(),
            object_region_markers: Vec::new(),
            build_report: Some(FemSharedDomainBuildReportIR {
                build_mode: "shared_domain".to_string(),
                fallbacks_triggered: Some(Vec::new()),
                effective_airbox_target: None,
                effective_airbox_hmax: None,
                effective_per_object_targets: Default::default(),
                region_markers,
                object_region_markers: Vec::new(),
                used_size_field_kinds: Vec::new(),
                size_fields_realized: Vec::new(),
                operation_statuses: Vec::new(),
                thin_film_diagnostics: Vec::new(),
                magnetic_submesh_signatures: Vec::new(),
                selector_resolution: Vec::new(),
                orphan_entities: Vec::new(),
                rejected_element_types: Vec::new(),
                degraded: false,
                authored_regions_count: Some(2),
                realized_regions_count: Some(2),
                mixed_layer_topology_certificate: None,
                mixed_layer_topology_certificate_v2: None,
                mixed_layer_topology_certificate_v3: Some(cert),
                pure_prism_topology_certificate: None,
                mixed_topology_provenance: None,
                mesh_statistics: None,
            }),
        }),
        fdm_grid_assets: Vec::new(),
    });
    fem_ir.backend_policy = BackendPolicyIR {
        requested_backend: BackendTarget::Fem,
        execution_precision: ExecutionPrecision::Double,
        fdm_precision_policy: None,
        discretization_hints: Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(FemHintsIR {
                p2_formulation: None,
                geometry_order: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: dx.max(dz_pt),
                mesh: None,
                demag_solver_policy: None,
            }),
            hybrid: None,
        }),
    };
    if let CurrentModuleIR::CurrentTransport {
        definition: Some(ref mut chg),
        ..
    } = fem_ir.current_modules[0]
    {
        chg.solver.operator_version = FEM_TIER2_OP_V1.to_string();
        chg.solver.physical_residual_version = TIER2_RESIDUAL_V1.to_string();
    }
    fem_ir.spin_transport_modules[0].solver.operator_version = FEM_TIER2_OP_V1.to_string();
    fem_ir.spin_transport_modules[0].solver.physical_residual_version = TIER2_RESIDUAL_V1.to_string();
    fem_ir.spin_transport_modules[0].constitutive_version = TIER2_CONSTITUTIVE_V1.to_string();
    fem_ir.spin_transport_modules[0].requested_execution.discretization = BackendTarget::Fem;
    fem_ir.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Cpu;
    let pt_reg = RegionRefIR {
        object_id: "pt".to_string(),
        region_id: None,
    };
    let fm_reg = RegionRefIR {
        object_id: "fm".to_string(),
        region_id: None,
    };
    if let SpinInterfaceIR::MixingConductance {
        normal_surface,
        ferromagnet_surface,
        ..
    } = &mut fem_ir.spin_transport_modules[0].interfaces[0]
    {
        *normal_surface = Some(SurfaceRefIR {
            object_id: "pt".to_string(),
            surface_id: "z+".to_string(),
            orientation: [0.0, 0.0, 1.0],
        });
        *ferromagnet_surface = Some(SurfaceRefIR {
            object_id: "fm".to_string(),
            surface_id: "z-".to_string(),
            orientation: [0.0, 0.0, -1.0],
        });
    }
    let _ = (pt_reg, fm_reg);
    let fem_ir = with_runtime_device(fem_ir, "cpu");

    let fem_exec = plan(&fem_ir).expect("FEM Tier-2 cross-backend plan");
    let fem_plan = match fem_exec.backend_plan {
        BackendPlanIR::Fem(p) => p,
        other => panic!("expected FemPlanIR, got {other:?}"),
    };
    let fem_res = run_fem_tier2_spin_transport_session(&fem_plan, None, 0)
        .expect("FEM Tier-2 baseline eval");
    assert!(fem_res.state.last_converged);
    assert_eq!(fem_res.interfaces.len(), 1);

    // 3. Evaluate FDM total volume-integrated Gilbert torque directly from the planned Tier-2 solver
    let fdm_cpu_exec =
        plan(&with_runtime_device(fdm_ir.clone(), "cpu")).expect("FDM CPU cross-backend plan");
    let fdm_plan = match fdm_cpu_exec.backend_plan {
        BackendPlanIR::FdmMultilayer(p) => p,
        other => panic!("expected FdmMultilayerPlanIR, got {other:?}"),
    };
    let tier2_desc = fdm_plan
        .tier2_spin_transport
        .as_ref()
        .expect("FDM plan must carry tier2_spin_transport")
        .fdm_multilayer_tier2
        .clone()
        .expect("FDM plan must carry fdm_multilayer_tier2");
    let mag_counts: Vec<usize> = fdm_plan
        .layers
        .iter()
        .map(|l| (l.native_grid[0] * l.native_grid[1] * l.native_grid[2]) as usize)
        .collect();
    let mut fdm_solver =
        fullmag_engine::multilayer_tier2_spin_transport::MultilayerTier2SpinTransportSolver::new(
            tier2_desc,
            mag_counts.clone(),
        )
        .expect("init FDM Tier-2 solver for torque parity check");
    let fdm_static_sol = fdm_solver
        .evaluate(&[vec![normalize3(m_fm); mag_counts[0]]], 1.0)
        .expect("FDM Tier-2 static evaluation");
    let fdm_cell_vol = dx * dy * dz_fm;
    let mut fdm_int_t = [0.0_f64; 3];
    for tg in &fdm_static_sol.magnetic_layer_torque_g_per_s[0] {
        fdm_int_t[0] += fdm_cell_vol * tg[0];
        fdm_int_t[1] += fdm_cell_vol * tg[1];
        fdm_int_t[2] += fdm_cell_vol * tg[2];
    }

    let fdm_cpu_i = cpu_t2["total_charge_current_a"].as_f64().unwrap();
    let fdm_cpu_abs = cpu_t2["interfaces"][0]["absorbed_transverse_a"]
        .as_array()
        .unwrap();
    let fdm_cpu_sml = cpu_t2["total_sml_power_w"].as_f64().unwrap();

    // FEM volume-integrated Gilbert torque sum(W_i * T_G,i) from nodal torque_xyz
    let mut fm_nodal_weights = vec![0.0_f64; fem_plan.mesh.nodes.len()];
    for elem_idx in 0..fem_plan.mesh.cell_count() {
        if fem_plan.mesh.element_markers[elem_idx] != 2 {
            continue;
        }
        let tri_vol = tri_area * dz_fm;
        for &nid in fem_plan.mesh.cells.item_nodes(elem_idx).unwrap() {
            fm_nodal_weights[nid as usize] += tri_vol / 6.0;
        }
    }
    let mut fem_int_t = [0.0_f64; 3];
    for (nid, &w) in fm_nodal_weights.iter().enumerate() {
        if w > 0.0 {
            fem_int_t[0] += w * fem_res.fields.torque_xyz[nid * 3];
            fem_int_t[1] += w * fem_res.fields.torque_xyz[nid * 3 + 1];
            fem_int_t[2] += w * fem_res.fields.torque_xyz[nid * 3 + 2];
        }
    }
    let fdm_torque_mag =
        (fdm_int_t[0].powi(2) + fdm_int_t[1].powi(2) + fdm_int_t[2].powi(2)).sqrt();
    let fem_torque_mag =
        (fem_int_t[0].powi(2) + fem_int_t[1].powi(2) + fem_int_t[2].powi(2)).sqrt();
    assert!(fdm_torque_mag > 0.0 && fem_torque_mag > 0.0);
    let torque_diff_mag = ((fdm_int_t[0] - fem_int_t[0]).powi(2)
        + (fdm_int_t[1] - fem_int_t[1]).powi(2)
        + (fdm_int_t[2] - fem_int_t[2]).powi(2))
    .sqrt();
    assert!(
        torque_diff_mag <= 1.0e-2 * fem_torque_mag,
        "fdm_vs_fem_integrated_torque vector diff {torque_diff_mag:.6e} > 1% of {fem_torque_mag:.6e} (fdm={fdm_int_t:?}, fem={fem_int_t:?})"
    );
    let fem_sml = fem_res.interfaces[0].sml_surface_power_w;
    let fem_abs = fem_res.interfaces[0].absorbed_transverse_a;
    let fem_abs_mag = (fem_abs[0].powi(2) + fem_abs[1].powi(2) + fem_abs[2].powi(2)).sqrt();
    assert!(fem_abs_mag > 0.0, "FEM absorbed_transverse_a must be nonzero");

    assert_scalar_close(
        "fdm_vs_fem_total_charge_current_a",
        fdm_cpu_i,
        fem_res.state.total_charge_current_a,
        1.0e-2,
        1.0e-18,
    );
    assert_scalar_close(
        "fdm_vs_fem_integrated_torque_mag",
        fdm_torque_mag,
        fem_torque_mag,
        1.0e-2,
        1.0e-20,
    );
    for c in 0..3 {
        assert_scalar_close(
            &format!("fdm_vs_fem_integrated_torque[{c}]"),
            fdm_int_t[c],
            fem_int_t[c],
            1.0e-2,
            1.0e-4 * fem_torque_mag,
        );
        assert_scalar_close(
            &format!("fdm_cpu_vs_fem_absorbed_transverse_a[{c}]"),
            fdm_cpu_abs[c].as_f64().unwrap(),
            fem_abs[c],
            1.0e-2,
            1.0e-4 * fem_abs_mag,
        );
    }
    assert_scalar_close(
        "fdm_vs_fem_sml_power_w",
        fdm_cpu_sml,
        fem_sml,
        1.0e-2,
        1.0e-22,
    );

    if cuda_ready("tier2_fdm_vs_fem_cross_backend_parity_within_one_percent") {
        let gpu_dir = TempDirGuard::new("fdm-fem-gpu");
        let gpu_res = run_problem(&with_runtime_device(fdm_ir, "cuda"), dt_s, gpu_dir.path())
            .expect("FDM CUDA cross-backend reference");
        assert_eq!(gpu_res.status, RunStatus::Completed);
        let gpu_t2 = read_tier2_final(gpu_dir.path());
        assert_scalar_close(
            "fdm_gpu_vs_fem_total_charge_current_a",
            gpu_t2["total_charge_current_a"].as_f64().unwrap(),
            fem_res.state.total_charge_current_a,
            1.0e-2,
            1.0e-18,
        );
        let gpu_abs = gpu_t2["interfaces"][0]["absorbed_transverse_a"]
            .as_array()
            .unwrap();
        for c in 0..3 {
            assert_scalar_close(
                &format!("fdm_gpu_vs_fem_absorbed_transverse_a[{c}]"),
                gpu_abs[c].as_f64().unwrap(),
                fem_abs[c],
                1.0e-2,
                1.0e-4 * fem_abs_mag,
            );
        }
        assert_scalar_close(
            "fdm_gpu_vs_fem_sml_power_w",
            gpu_t2["total_sml_power_w"].as_f64().unwrap(),
            fem_sml,
            1.0e-2,
            1.0e-22,
        );
        assert_strict_cuda_residency("fdm_gpu_vs_fem", gpu_dir.path());
    }
}

#[test]
fn tier2_multilayer_fdm_fail_closed_gates() {
    let base = build_fdm_nm_fm_bilayer_problem(
        8.0e-9,
        8.0e-9,
        4.0e-9,
        4.0e-9,
        1.0e-9,
        2,
        2.0e-9,
        2,
        [0.6, 0.0, 0.8],
        0.12,
        0.04,
        [0.0, 0.0, 0.0],
        true,
        false,
        "heun",
        1.0e-13,
    );

    // 1. StudyIR::Relaxation (ProjectedGradientBb and LlgOverdamped) with DriftDiffusionSpinTorque fails closed
    for algo in [
        RelaxationAlgorithmIR::ProjectedGradientBb,
        RelaxationAlgorithmIR::LlgOverdamped,
    ] {
        let mut relax = base.clone();
        relax.study = StudyIR::Relaxation {
            algorithm: algo,
            dynamics: if algo == RelaxationAlgorithmIR::ProjectedGradientBb {
                None
            } else {
                Some(DynamicsIR::Llg {
                    gyromagnetic_ratio: GAMMA0_DEFAULT,
                    integrator: "heun".to_string(),
                    fixed_timestep: Some(1.0e-13),
                    adaptive_timestep: None,
                    field_refresh: None,
                    mechanics: None,
                })
            },
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0),
                energy_tolerance_j: None,
                max_steps: Some(4),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
            mechanics: None,
        };
        let err = plan(&relax).expect_err("Relaxation + Tier-2 STT must fail closed");
        assert!(
            err.reasons.iter().any(|r| {
                r.contains("drift_diffusion_spin_torque")
                    || r.contains(ERR_MTJ_RELAXATION_NONCONSERVATIVE_STT_FORBIDDEN)
            }),
            "expected nonconservative STT rejection in Relaxation, got {:?}",
            err.reasons
        );
    }

    // 2. Forced GPU with FP32 precision fails closed without CPU fallback
    let mut fp32 = with_runtime_device(base.clone(), "cuda");
    fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    fp32.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
    fp32.spin_transport_modules[0].requested_execution.precision = ExecutionPrecision::Single;
    assert!(
        plan(&fp32).is_err(),
        "Tier-2 multilayer FP32 on GPU must fail closed"
    );

    // 3. Forced GPU with CPU runtime selection fails closed without CPU fallback
    let mut gpu_on_cpu = with_runtime_device(base.clone(), "cpu");
    gpu_on_cpu.spin_transport_modules[0].requested_execution.device = ExecutionDevice::Gpu;
    let err_gpu_cpu = plan(&gpu_on_cpu).expect_err("forced GPU on CPU runtime must fail");
    assert!(
        err_gpu_cpu
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err_gpu_cpu.reasons
    );

    // 4. FrozenSpins on CUDA fails closed cleanly if runtime is CUDA
    if fullmag_runner::is_native_fdm_cuda_available() {
        let mut frozen = with_runtime_device(base.clone(), "cuda");
        frozen.magnetization_constraints = vec![MagnetizationConstraintIR::FrozenSpins(
            FrozenSpinsIR {
                schema_version: FROZEN_SPINS_SCHEMA_VERSION.to_string(),
                id: "freeze_fm".to_string(),
                name: "Freeze FM".to_string(),
                enabled: true,
                selector: SelectionExprIR::InObject {
                    object_id: "fm".to_string(),
                },
                reference: FrozenReferencePolicyIR::InitialState {},
                membership: SelectionMembershipPolicyIR::Static {},
                activation: ConstraintActivationIR::AllStages {},
                empty_selection: EmptySelectionPolicyIR::Error,
                inactive_selection: InactiveSelectionPolicyIR::Error,
            },
        )];
        let d_frozen = TempDirGuard::new("tier2-frozen-gpu");
        let err_frozen = run_problem(&frozen, 1.0e-13, d_frozen.path())
            .expect_err("CUDA multilayer Tier-2 with frozen_spins must fail closed");
        assert!(
            err_frozen.message.contains("frozen_spins")
                || err_frozen.message.contains("unqualified"),
            "unexpected frozen_spins error: {}",
            err_frozen.message
        );
    }

    // 5. Non-Tier-2 (M1 single-grid) spin transport operator on multilayer stack fails closed
    let mut m1_op = base;
    m1_op.spin_transport_modules[0].solver.operator_version =
        "fdm_spin_drift_diffusion.v1".to_string();
    let err_m1 = plan(&m1_op).expect_err("M1 SpinDriftDiffusion on multilayer must fail");
    assert!(
        !err_m1.reasons.is_empty(),
        "expected rejection for non-Tier-2 operator on multilayer FDM"
    );
}
