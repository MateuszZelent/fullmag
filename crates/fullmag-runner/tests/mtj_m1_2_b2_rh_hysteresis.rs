use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR,
    CouplingKindIR, CouplingParametersIR, CurrentModuleIR, CurrentTransportModelIR,
    DiscretizationHintsIR, EnergyTermIR, ExchangeBiasAfModelIR, ExchangeBiasInterfaceIR,
    ExecutionMode, ExecutionPrecision, ExternalCircuitIR, ExternalCircuitTopologyIR,
    FdmDemagHintsIR, FdmHintsIR, FieldOrientationIR, GeometryEntryIR, GeometryIR,
    HysteresisStorageIR, InitialMagnetizationIR, MagnetIR, MaterialIR, MeasurementAxisIR,
    MultilayerAxisIR, OutputIR, ProblemIR, RegionIR, SamplingIR, SettlePipelineIR, SettleStepIR,
    StudyIR, SurfaceSelectorIR, TextureMappingIR, TextureTransform3DIR, TransportCouplingIR,
    TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR,
};
use fullmag_plan::mtj::ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS;
use fullmag_plan::plan;
use fullmag_runner::hysteresis::{HysteresisMetrics, HysteresisPoint};
use fullmag_runner::{run_problem, RunStatus};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-b2-{tag}-{}-{seq}",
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

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn active_disk_area_m2(diameter_m: f64, dx_m: f64) -> f64 {
    let radius = 0.5 * diameter_m;
    let n = (diameter_m / dx_m).round() as usize;
    let mut active = 0usize;
    for iy in 0..n {
        let y = -radius + (iy as f64 + 0.5) * dx_m;
        for ix in 0..n {
            let x = -radius + (ix as f64 + 0.5) * dx_m;
            if x * x + y * y <= radius * radius + 1.0e-24 {
                active += 1;
            }
        }
    }
    (active as f64) * dx_m * dx_m
}

/// Build an INL VPW34-TJ8562 Benchmark B2 circular 3-layer MTJ nanopillar stack:
/// `pl` (CoFe30, EB-pinned +y) / Ru AFM RKKY / `rl` (CoFeB, -y) / MgO tunnel barrier / `fl` (vortex disk).
///
/// Uses uniform cubic `[dx, dy, dz] = [10 nm, 10 nm, 10 nm]` across all layers with 3D multilayer
/// demagnetization (`multilayer_convolution` + `three_d`), ensuring identical CPU and device-resident
/// CUDA `cuda_native_multilayer_convolution` eligibility with zero `FrozenSpins`.
fn b2_vortex_mtj_problem(
    diameter_nm: f64,
    topology: ExternalCircuitTopologyIR,
    r_series_ohm: f64,
    dc_bias_current_a: f64,
    field_values_mt: Vec<f64>,
    use_direct_minimizer: bool,
    max_steps: u32,
) -> ProblemIR {
    let dx = 10.0e-9;
    let dz = 10.0e-9;
    let radius = 0.5 * diameter_nm * 1.0e-9;
    let ru_gap = 1.0e-9;
    let mgo_gap = 1.0e-9;
    let t_pl = dz;
    let t_rl = dz;
    let t_fl = 2.0 * dz; // 20 nm 3D vortex free layer (nz = 2)

    let z_pl_center = 0.5 * t_pl;
    let z_rl_center = t_pl + ru_gap + 0.5 * t_rl;
    let z_fl_center = t_pl + ru_gap + t_rl + mgo_gap + 0.5 * t_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = format!("inl_vpw34_b2_rh_d{}nm", diameter_nm as u32);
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
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "pl_cyl".to_string(),
                    radius,
                    height: t_pl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, z_pl_center],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "rl_cyl".to_string(),
                    radius,
                    height: t_rl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, z_rl_center],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "fl_cyl".to_string(),
                    radius,
                    height: t_fl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, z_fl_center],
            },
        ],
    };
    // Dipolar-stray-compensated SAF (higher PL moment offsets RL's closer proximity to FL)
    // so zero-field stray bias on the free-layer vortex stays near zero.
    ir.materials = vec![
        MaterialIR {
            name: "SAF_PL".to_string(),
            saturation_magnetisation: 1.25e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.05,
            ..Default::default()
        },
        MaterialIR {
            name: "SAF_RL".to_string(),
            saturation_magnetisation: 0.92e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.05,
            ..Default::default()
        },
        MaterialIR {
            name: "FL_CoFeSiB".to_string(),
            saturation_magnetisation: 550.0e3,
            exchange_stiffness: 13.0e-12,
            damping: 0.05,
            ..Default::default()
        },
    ];
    let vortex_init = InitialMagnetizationIR::PresetTexture {
        preset_kind: "vortex".to_string(),
        preset_version: 2,
        preset_params: BTreeMap::from([
            ("circulation".to_string(), serde_json::json!(1)),
            ("core_polarity".to_string(), serde_json::json!(1)),
            ("core_radius".to_string(), serde_json::json!(12.0e-9)),
            ("plane".to_string(), serde_json::json!("xy")),
        ]),
        mapping: TextureMappingIR::default(),
        texture_transform: TextureTransform3DIR::default(),
    };
    ir.magnets = vec![
        MagnetIR {
            name: "pl".to_string(),
            object_id: Some("pl".to_string()),
            region: "pl_reg".to_string(),
            material: "SAF_PL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "SAF_RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, -1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "FL_CoFeSiB".to_string(),
            initial_magnetization: Some(vortex_init),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: Default::default(),
        },
    ];
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx, dx, dz],
            default_cell: Some([dx, dx, dz]),
            per_magnet: None,
            demag: Some(FdmDemagHintsIR {
                strategy: "multilayer_convolution".to_string(),
                mode: "three_d".to_string(),
                fft_backend: "auto".to_string(),
                common_cells: None,
                common_cells_xy: None,
                common_cell_size: None,
            }),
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

    // Strong AFM RKKY + exchange bias keep SAF pinned along +/-y across the vortex R(H_y) sweep.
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
            j1: -3.2e-3,
            j2: Some(-0.1e-3),
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    }];
    ir.exchange_bias_interfaces = vec![ExchangeBiasInterfaceIR {
        id: "eb_pl".to_string(),
        schema_version: "mtj_exchange_bias.v1".to_string(),
        formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::AxialCap {
            object_id: "pl".to_string(),
            cap: AxialCapSelectorIR::Bottom,
        },
        j_eb: 4.2e-3,
        k_rot: 0.1e-3,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    // INL VPW34 MgO zero-bias RA_P = 8 Ohm*um^2, TMR_0 = 180%, nonzero torkance_dl_a1
    // (must remain valid for zero-bias electrical hysteresis per #91).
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
        tmr_0: Some(1.80),
        g_p: None,
        g_ap: None,
        v_half: None,
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1: 2.95e-5,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        v_breakdown: 1.0,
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
    let circuit_id = "circ_b2".to_string();
    ir.external_circuits = vec![ExternalCircuitIR {
        id: circuit_id.clone(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology,
        tunnel_barrier_id: "mgo_tb".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: r_series_ohm,
        r_shunt: None,
        c_pad: 0.0,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: dc_bias_current_a,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    }];

    let settle_step = if use_direct_minimizer {
        SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 50.0,
            energy_tolerance: 1.0e-22,
            max_steps,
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
            torque_tolerance: 500.0,
            max_steps,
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

    ir.study = StudyIR::Hysteresis {
        field_min_mT: None,
        field_max_mT: None,
        field_step_mT: None,
        field_values_mT: Some(field_values_mt),
        field_unit_provenance: None,
        direction: None,
        orientation: Some(FieldOrientationIR::Global {
            vector: [0.0, 1.0, 0.0],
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
        record_electrical: true,
        per_layer_magnetization: true,
        dc_bias_current: dc_bias_current_a,
        circuit_id: Some(circuit_id),
        bias_field_mT: None,
        dynamics: None,
        supervisor: None,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 1.0e-12,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: 1.0e-12,
                },
            ],
        },
    };
    ir
}

fn read_hysteresis_points(dir: &Path) -> Vec<HysteresisPoint> {
    let raw = fs::read_to_string(dir.join("hysteresis_points.json"))
        .expect("read hysteresis_points.json");
    serde_json::from_str(&raw).expect("parse hysteresis_points.json")
}

fn read_hysteresis_metrics(dir: &Path) -> HysteresisMetrics {
    let raw = fs::read_to_string(dir.join("hysteresis_metrics.json"))
        .expect("read hysteresis_metrics.json");
    serde_json::from_str(&raw).expect("parse hysteresis_metrics.json")
}

#[test]
fn benchmark_b2_rh_hysteresis_electrical_cosine_diameter_scaling_and_bias_policy_cpu() {
    let ra_p = 8.0e-12_f64;
    let tmr_0 = 1.80_f64;
    let g_p0 = 1.0 / ra_p;
    let g_ap0 = g_p0 / (1.0 + tmr_0);

    // 1. Primary circular nanopillar R(H_y) sweep at d = 120 nm (4T Kelvin, r_series = 0)
    let fields_mt = vec![0.0, 15.0, 30.0, 0.0, -15.0, -30.0];
    let p_d120 = with_runtime_device(
        b2_vortex_mtj_problem(
            120.0,
            ExternalCircuitTopologyIR::FourTerminal,
            0.0,
            0.0,
            fields_mt.clone(),
            false,
            1000,
        ),
        "cpu",
    );
    let dir_d120 = TempDirGuard::new("d120-4t");
    let res_d120 = run_problem(&p_d120, 0.0, dir_d120.path()).expect("B2 d=120nm 4T hysteresis");
    assert_eq!(res_d120.status, RunStatus::Completed);

    let pts_120 = read_hysteresis_points(dir_d120.path());
    assert_eq!(pts_120.len(), fields_mt.len());

    // Verify hysteresis_metrics.json electrical_metrics + hysteresis.zarr/observables
    let metrics_120 = read_hysteresis_metrics(dir_d120.path());
    let elec_metrics = metrics_120
        .electrical_metrics
        .as_ref()
        .expect("hysteresis_metrics.json must populate electrical_metrics when record_electrical=true");
    assert_eq!(elec_metrics.recorded_point_count, fields_mt.len());
    assert!(elec_metrics.r_min_ohm > 0.0 && elec_metrics.r_max_ohm > elec_metrics.r_min_ohm);
    assert!(elec_metrics.r_p_ref_ohm > 0.0);
    assert_eq!(elec_metrics.circuit_id.as_deref(), Some("circ_b2"));
    assert!(
        dir_d120
            .path()
            .join("hysteresis.zarr/observables/mtj_resistance_ohm/.zarray")
            .exists(),
        "hysteresis.zarr/observables/mtj_resistance_ohm must be written when record_electrical=true"
    );

    let area_120 = active_disk_area_m2(120.0e-9, 10.0e-9);
    let r_p_120 = ra_p / area_120;
    let r_ap_120 = r_p_120 * (1.0 + tmr_0);

    for pt in &pts_120 {
        let layers = pt
            .per_layer_m_avg
            .as_ref()
            .expect("per_layer_m_avg must be populated");
        assert!(
            layers["pl"][1] > 0.90 && layers["rl"][1] < -0.90,
            "SAF must stay antiparallel-pinned across B2 vortex sweep: H={} mT pl={:?} rl={:?}",
            pt.field_value_mT,
            layers["pl"],
            layers["rl"]
        );

        let r_ohm = pt.mtj_resistance_ohm.expect("mtj_resistance_ohm populated");
        let g_s = pt.mtj_conductance_s.expect("mtj_conductance_s populated");
        let tmr = pt.mtj_tmr.expect("mtj_tmr populated");
        assert!(r_ohm.is_finite() && r_ohm > 0.0);
        assert!(g_s.is_finite() && g_s > 0.0);
        // 4T Kelvin identity: R_4T == 1 / G_mtj
        let rg_err = (r_ohm * g_s - 1.0).abs();
        assert!(rg_err < 1.0e-10, "4T R*G != 1 at H={} mT: err={rg_err:.3e}", pt.field_value_mT);

        // Exact cosine-conductance check against <m_FL . m_RL> (1050 §2.2 / 1020 Eq. 51)
        let cos_avg = dot3(layers["fl"], layers["rl"]);
        let g_cos = area_120 * (g_ap0 + (g_p0 - g_ap0) * 0.5 * (1.0 + cos_avg));
        let r_cos = 1.0 / g_cos;
        let cos_rel_err = (r_ohm - r_cos).abs() / r_cos;
        assert!(
            cos_rel_err < 0.05,
            "B2 R(H={} mT)={r_ohm:.2} Ohm must obey cosine conductance oracle R_cos={r_cos:.2} Ohm (cos_avg={cos_avg:+.4}, rel_err={cos_rel_err:.4})",
            pt.field_value_mT
        );
        // TMR ratio matches (R - R_P_ref) / R_P_ref
        let tmr_expected = (r_ohm - elec_metrics.r_p_ref_ohm) / elec_metrics.r_p_ref_ohm;
        assert!(
            (tmr - tmr_expected).abs() < 1.0e-8,
            "mtj_tmr mismatch at H={} mT: actual={tmr} expected={tmr_expected}",
            pt.field_value_mT
        );
    }

    // Zero-field vortex state check: cosine conductance strictly beats naive linear R(theta)
    let pt0 = &pts_120[0];
    let r0_120 = pt0.mtj_resistance_ohm.unwrap();
    let r_linear_zero = 0.5 * (r_p_120 + r_ap_120);
    assert!(
        r0_120 < 0.85 * r_linear_zero,
        "R(0)={r0_120:.2} Ohm must be >15% below naive linear R(theta) average {r_linear_zero:.2} Ohm"
    );
    assert_eq!(pt0.vortex_core_polarity, Some(1), "d=120nm H=0 vortex polarity must be +1");
    assert_eq!(pt0.vortex_core_chirality, Some(1), "d=120nm H=0 vortex chirality must be +1");
    let x0 = pt0.vortex_core_x_m.expect("vortex_core_x_m populated");
    assert!(x0.abs() < 12.0e-9, "H=0 vortex core must sit near center: x0={x0:.3e} m");

    // Linear vortex susceptibility R(H_y) & transverse core displacement X_eq = -C * chi * H_y
    // Since RL is along -y, +H_y aligns FL along +y (more AP -> higher R), -H_y aligns FL along -y (more P -> lower R).
    let r_pos15 = pts_120[1].mtj_resistance_ohm.unwrap();
    let r_pos30 = pts_120[2].mtj_resistance_ohm.unwrap();
    let r_neg15 = pts_120[4].mtj_resistance_ohm.unwrap();
    let r_neg30 = pts_120[5].mtj_resistance_ohm.unwrap();
    assert!(
        r_pos30 > r_pos15 && r_pos15 > r0_120 && r0_120 > r_neg15 && r_neg15 > r_neg30,
        "R(H_y) must increase monotonically from -30 mT to +30 mT: [{r_neg30:.1}, {r_neg15:.1}, {r0_120:.1}, {r_pos15:.1}, {r_pos30:.1}]"
    );
    let x_pos15 = pts_120[1].vortex_core_x_m.unwrap();
    let x_neg15 = pts_120[4].vortex_core_x_m.unwrap();
    assert!(
        x_pos15 < x0 - 2.0e-9 && x_neg15 > x0 + 2.0e-9,
        "C=+1 vortex core must displace along -x for +H_y and +x for -H_y: x(+15mT)={x_pos15:.3e}, x(0)={x0:.3e}, x(-15mT)={x_neg15:.3e}"
    );

    // 2. Diameter scaling: d = 160 nm vs d = 120 nm (R(0) scales inversely with active area A(d))
    let p_d160 = with_runtime_device(
        b2_vortex_mtj_problem(
            160.0,
            ExternalCircuitTopologyIR::FourTerminal,
            0.0,
            0.0,
            vec![0.0, 15.0, -15.0],
            false,
            700,
        ),
        "cpu",
    );
    let dir_d160 = TempDirGuard::new("d160-4t");
    let res_d160 = run_problem(&p_d160, 0.0, dir_d160.path()).expect("B2 d=160nm 4T hysteresis");
    assert_eq!(res_d160.status, RunStatus::Completed);
    let pts_160 = read_hysteresis_points(dir_d160.path());
    let r0_160 = pts_160[0].mtj_resistance_ohm.unwrap();
    let area_160 = active_disk_area_m2(160.0e-9, 10.0e-9);
    assert!(
        r0_120 > r0_160 * 1.5,
        "smaller pillar d=120nm R(0)={r0_120:.1} must exceed larger d=160nm R(0)={r0_160:.1}"
    );
    let ra0_120 = r0_120 * area_120;
    let ra0_160 = r0_160 * area_160;
    let ra_scale_diff = (ra0_120 - ra0_160).abs() / ra0_120;
    assert!(
        ra_scale_diff < 0.08,
        "zero-field RA(0) must be area-invariant across diameters: d=120nm {ra0_120:.3e} vs d=160nm {ra0_160:.3e} (rel_diff={ra_scale_diff:.4})"
    );
    assert!(
        pts_160[1].mtj_resistance_ohm.unwrap() > r0_160
            && r0_160 > pts_160[2].mtj_resistance_ohm.unwrap(),
        "d=160nm R(H_y) must preserve linear vortex transfer slope"
    );

    // 3. 2T + R_s separation vs 4T Kelvin (1050 Eq. 70 & §10.1)
    let r_series = 25.0_f64;
    let p_2t = with_runtime_device(
        b2_vortex_mtj_problem(
            120.0,
            ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
            r_series,
            0.0,
            vec![0.0],
            false,
            1000,
        ),
        "cpu",
    );
    let dir_2t = TempDirGuard::new("d120-2t");
    let res_2t = run_problem(&p_2t, 0.0, dir_2t.path()).expect("B2 d=120nm 2T+Rs hysteresis");
    assert_eq!(res_2t.status, RunStatus::Completed);
    let pts_2t = read_hysteresis_points(dir_2t.path());
    let r0_2t = pts_2t[0].mtj_resistance_ohm.unwrap();
    let rs_offset_err = ((r0_2t - r0_120) - r_series).abs();
    assert!(
        rs_offset_err < 1.0e-6,
        "2T R(0) - 4T R(0) must equal r_series={r_series} Ohm: R_2T={r0_2t:.6}, R_4T={r0_120:.6}, err={rs_offset_err:.3e}"
    );

    // 4. Non-conservative dc_bias_current != 0 policy:
    //    (a) Conservative minimizer (projected_gradient_bb) MUST fail closed with ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS.
    let p_bias_min = with_runtime_device(
        b2_vortex_mtj_problem(
            120.0,
            ExternalCircuitTopologyIR::FourTerminal,
            0.0,
            0.2e-3,
            vec![0.0, 15.0],
            true,
            100,
        ),
        "cpu",
    );
    let err = plan(&p_bias_min)
        .expect_err("nonzero dc_bias_current with projected_gradient_bb must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS)),
        "expected {ERR_MTJ_HYSTERESIS_NONCONSERVATIVE_BIAS}, got {:?}",
        err.reasons
    );

    //    (b) Damped LLG settle with dc_bias_current = 0.2 mA MUST succeed and record finite V, I, P_J, eta_bd.
    let p_bias_llg = with_runtime_device(
        b2_vortex_mtj_problem(
            120.0,
            ExternalCircuitTopologyIR::FourTerminal,
            0.0,
            0.2e-3,
            vec![0.0, 15.0],
            false,
            120,
        ),
        "cpu",
    );
    let dir_bias = TempDirGuard::new("d120-bias-llg");
    let res_bias = run_problem(&p_bias_llg, 0.0, dir_bias.path())
        .expect("B2 dc_bias_current != 0 with damped_llg must succeed");
    assert_eq!(res_bias.status, RunStatus::Completed);
    let pts_bias = read_hysteresis_points(dir_bias.path());
    assert_eq!(pts_bias.len(), 2);
    for pt in &pts_bias {
        let i_a = pt.mtj_current_a.expect("mtj_current_a populated");
        let v_v = pt.mtj_voltage_v.expect("mtj_voltage_v populated");
        let p_w = pt.mtj_joule_power_w.expect("mtj_joule_power_w populated");
        let bd = pt.mtj_breakdown_ratio.expect("mtj_breakdown_ratio populated");
        assert!(
            (i_a - 0.2e-3).abs() < 1.0e-9,
            "4T current bias must hold I=0.2 mA, got {i_a:.6e}"
        );
        assert!(v_v > 0.1 && v_v < 0.9, "expected physical junction voltage, got {v_v:.4} V");
        assert!(p_w > 0.0, "Joule power must be positive under bias, got {p_w:.4e} W");
        assert!(bd > 0.0 && bd < 1.0, "breakdown ratio must lie in (0, 1), got {bd:.4}");
    }
}

#[cfg(feature = "cuda")]
mod cuda_b2_parity_tests {
    use super::*;

    fn cuda_ready(test_name: &str) -> bool {
        let available = fullmag_runner::is_native_fdm_cuda_available();
        let required = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        if !available {
            assert!(
                !required,
                "{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but native FDM CUDA is unavailable"
            );
            eprintln!("skipping {test_name}: native FDM CUDA unavailable");
            return false;
        }
        true
    }

    fn assert_strict_cuda_residency(dir: &Path, label: &str) {
        let meta: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(dir.join("metadata.json")).expect("read metadata.json"),
        )
        .expect("parse metadata.json");
        let prov = &meta["execution_provenance"];
        assert_eq!(
            prov["execution_engine"], "cuda_native_multilayer_convolution",
            "{label}: unexpected execution_engine: {prov}"
        );
        assert_eq!(prov["precision"], "double", "{label}: precision must be double");
        assert!(
            prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
            "{label}: forced CUDA must not fall back: {}",
            prov["resolved_fallback"]
        );
        let telem = &prov["fdm_multilayer_transfer_telemetry"];
        assert_eq!(
            telem["warm_step_h2d_transfer_count"], 0,
            "{label}: warm_step_h2d_transfer_count must be 0"
        );
        assert_eq!(
            telem["warm_step_d2h_transfer_count"], 0,
            "{label}: warm_step_d2h_transfer_count must be 0"
        );
    }

    #[test]
    fn benchmark_b2_rh_hysteresis_strict_cuda_cpu_parity() {
        if !cuda_ready("benchmark_b2_rh_hysteresis_strict_cuda_cpu_parity") {
            return;
        }
        let fields_mt = vec![0.0, 15.0, -15.0];
        let base = b2_vortex_mtj_problem(
            120.0,
            ExternalCircuitTopologyIR::FourTerminal,
            0.0,
            0.0,
            fields_mt,
            false,
            200,
        );
        let cpu_dir = TempDirGuard::new("b2-cuda-parity-cpu");
        let gpu_dir = TempDirGuard::new("b2-cuda-parity-gpu");

        let cpu_res =
            run_problem(&with_runtime_device(base.clone(), "cpu"), 0.0, cpu_dir.path())
                .expect("B2 CPU reference run");
        let gpu_res =
            run_problem(&with_runtime_device(base, "cuda"), 0.0, gpu_dir.path())
                .expect("B2 strict CUDA run");
        assert_eq!(cpu_res.status, RunStatus::Completed);
        assert_eq!(gpu_res.status, RunStatus::Completed);
        assert_strict_cuda_residency(gpu_dir.path(), "B2 R(H_y)");

        let cpu_pts = read_hysteresis_points(cpu_dir.path());
        let gpu_pts = read_hysteresis_points(gpu_dir.path());
        assert_eq!(cpu_pts.len(), gpu_pts.len());
        for (c, g) in cpu_pts.iter().zip(gpu_pts.iter()) {
            let r_c = c.mtj_resistance_ohm.expect("cpu R");
            let r_g = g.mtj_resistance_ohm.expect("gpu R");
            let r_rel = (r_g - r_c).abs() / r_c.abs().max(1.0e-12);
            assert!(
                r_rel < 1.0e-6,
                "B2 R(H={} mT) CPU/GPU parity failed: cpu={r_c:.12} gpu={r_g:.12} rel={r_rel:.3e}",
                c.field_value_mT
            );
            let tmr_c = c.mtj_tmr.expect("cpu TMR");
            let tmr_g = g.mtj_tmr.expect("gpu TMR");
            assert!(
                (tmr_g - tmr_c).abs() < 1.0e-6,
                "B2 TMR CPU/GPU parity failed: cpu={tmr_c:.12} gpu={tmr_g:.12}"
            );
            assert_eq!(g.vortex_core_polarity, c.vortex_core_polarity);
            assert_eq!(g.vortex_core_chirality, c.vortex_core_chirality);
            let x_diff = (g.vortex_core_x_m.unwrap() - c.vortex_core_x_m.unwrap()).abs();
            let y_diff = (g.vortex_core_y_m.unwrap() - c.vortex_core_y_m.unwrap()).abs();
            assert!(
                x_diff < 1.0e-11 && y_diff < 1.0e-11,
                "B2 vortex core pos CPU/GPU parity failed: dx={x_diff:.3e} dy={y_diff:.3e}"
            );
            let cl = c.per_layer_m_avg.as_ref().unwrap();
            let gl = g.per_layer_m_avg.as_ref().unwrap();
            for layer_name in ["pl", "rl", "fl"] {
                for comp in 0..3 {
                    let diff = (gl[layer_name][comp] - cl[layer_name][comp]).abs();
                    assert!(
                        diff < 1.0e-6,
                        "B2 per_layer_m_avg[{layer_name}][{comp}] diff={diff:.3e}"
                    );
                }
            }
        }
    }
}
