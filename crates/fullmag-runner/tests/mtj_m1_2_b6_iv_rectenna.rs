use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR,
    CouplingKindIR, CouplingParametersIR, CurrentModuleIR, CurrentTransportModelIR,
    DiscretizationHintsIR, EnergyTermIR, ExchangeBiasAfModelIR, ExchangeBiasInterfaceIR,
    ExecutionMode, ExecutionPrecision, ExternalCircuitIR, ExternalCircuitTopologyIR,
    FdmDemagHintsIR, FdmHintsIR, GeometryEntryIR, GeometryIR, InitialMagnetizationIR,
    IvSweepModeIR, MagnetIR, MaterialIR, MultilayerAxisIR, OerstedFieldModelIR, ProblemIR,
    RegionIR, RfPowerSpecIR, SamplingIR, SpinTorqueModuleIR, StudyIR, SurfaceSelectorIR,
    TextureMappingIR, TextureTransform3DIR, TransportCouplingIR, TunnelBarrierFormulationIR,
    TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR, TunnelRefreshModeIR,
};
use fullmag_runner::mtj_sweeps::{
    BiasCurrentSweepPoint, IvSweepPoint, MtjSweepManifestV1, SpinDiodeSweepPoint,
};
use fullmag_runner::{run_problem, RunStatus};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-b6-{tag}-{}-{seq}",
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

fn read_manifest(dir: &Path) -> MtjSweepManifestV1 {
    let manifest: MtjSweepManifestV1 = serde_json::from_str(
        &fs::read_to_string(dir.join("mtj_sweep_manifest.v1.json"))
            .expect("read mtj_sweep_manifest.v1.json"),
    )
    .expect("parse mtj_sweep_manifest.v1.json");
    assert_eq!(manifest.schema_version, "mtj_sweep_manifest.v1");
    manifest
}

struct B6StackParams {
    fl_alpha: f64,
    fl_init: InitialMagnetizationIR,
    ra_p: f64,
    tmr_0: f64,
    v_half: Option<f64>,
    bdr_c1_p: f64,
    bdr_c2_p: f64,
    bdr_c1_ap: f64,
    bdr_c2_ap: f64,
    torkance_dl_a1: f64,
    torkance_fl_b1: f64,
    v_breakdown: f64,
    enable_oersted: bool,
}

/// Build an INL VPW34-TJ8562 Benchmark B6 circular 3-layer compensated-SAF MTJ stack (`d = 120 nm`,
/// uniform `dx = dy = dz = 10 nm`, `nz_pl = 1, nz_rl = 1, nz_fl = 2`, 3D multilayer demag,
/// zero `FrozenSpins` for strict CPU + device-resident CUDA parity).
fn b6_mtj_stack_base(params: B6StackParams, circuit: ExternalCircuitIR) -> ProblemIR {
    let dx = 10.0e-9;
    let dz = 10.0e-9;
    let radius = 60.0e-9; // d = 120 nm (112 active disk cells per plane)
    let ru_gap = 1.0e-9;
    let mgo_gap = 1.0e-9;
    let t_pl = dz;
    let t_rl = dz;
    let t_fl = 2.0 * dz;

    let z_pl = 0.5 * t_pl;
    let z_rl = t_pl + ru_gap + 0.5 * t_rl;
    let z_fl = t_pl + ru_gap + t_rl + mgo_gap + 0.5 * t_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "inl_vpw34_b6_iv_rectenna".to_string();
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
                by: [0.0, 0.0, z_pl],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "rl_cyl".to_string(),
                    radius,
                    height: t_rl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, z_rl],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "fl_cyl".to_string(),
                    radius,
                    height: t_fl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, z_fl],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "SAF_PL".to_string(),
            saturation_magnetisation: 1.15e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.05,
            ..Default::default()
        },
        MaterialIR {
            name: "SAF_RL".to_string(),
            saturation_magnetisation: 1.00e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.05,
            ..Default::default()
        },
        MaterialIR {
            name: "FL_MTJ".to_string(),
            saturation_magnetisation: 550.0e3,
            exchange_stiffness: 13.0e-12,
            damping: params.fl_alpha,
            ..Default::default()
        },
    ];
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
            material: "FL_MTJ".to_string(),
            initial_magnetization: Some(params.fl_init),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: Default::default(),
        },
    ];
    if params.enable_oersted {
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
    }
    ir.mtj_schema_version = Some("1.0.0".to_string());
    ir.couplings = vec![CouplingIR {
        coupling_id: "saf_ru_rkky".to_string(),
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
            j1: -1.0e-3,
            j2: None,
        },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    }];
    ir.exchange_bias_interfaces = vec![ExchangeBiasInterfaceIR {
        id: "eb_pl_bottom".to_string(),
        schema_version: "mtj_exchange_bias.v1".to_string(),
        formula_version: "exchange_bias_unidirectional.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::AxialCap {
            object_id: "pl".to_string(),
            cap: AxialCapSelectorIR::Bottom,
        },
        j_eb: 1.5e-3,
        k_rot: 0.0,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo_barrier".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "rl".to_string(),
            upper_object_id: "fl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: Some(params.ra_p),
        tmr_0: Some(params.tmr_0),
        g_p: None,
        g_ap: None,
        v_half: params.v_half,
        bdr_c1_p: params.bdr_c1_p,
        bdr_c2_p: params.bdr_c2_p,
        bdr_c1_ap: params.bdr_c1_ap,
        bdr_c2_ap: params.bdr_c2_ap,
        torkance_dl_a1: params.torkance_dl_a1,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: params.torkance_fl_b1,
        torkance_fl_b2: 0.0,
        v_breakdown: params.v_breakdown,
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
        conductivity_s_per_m: Some(1.6e6),
        coupling: TransportCouplingIR::default(),
        time_envelope: None,
        definition: None,
    }];
    if params.torkance_dl_a1 != 0.0 || params.torkance_fl_b1 != 0.0 {
        ir.spin_torque_modules = vec![SpinTorqueModuleIR::InterfaceCpp {
            current_density: None,
            current_source: Some("mtj_charge".to_string()),
            degree: 0.6,
            spin_polarization: [0.0, -1.0, 0.0],
            interface_normal: [0.0, 0.0, 1.0],
            lambda_asymmetry: 1.0,
            epsilon_prime: 0.0,
        }];
    }
    ir.external_circuits = vec![circuit];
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
    ir
}

fn vortex_init_c1_p1() -> InitialMagnetizationIR {
    InitialMagnetizationIR::PresetTexture {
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
    }
}

fn b6_iv_sweep_problem(schedule: Vec<f64>) -> ProblemIR {
    let circuit = ExternalCircuitIR {
        id: "circ_4t_iv".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo_barrier".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 0.0,
        r_shunt: None,
        c_pad: 0.0,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 0.0,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    };
    let mut ir = b6_mtj_stack_base(
        B6StackParams {
            fl_alpha: 0.50,
            // Antiparallel to RL (-y) so BDR AP roll-off and asymmetry are probed cleanly.
            fl_init: InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            },
            ra_p: 8.0e-12,
            tmr_0: 1.80,
            v_half: Some(0.50),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.45,
            bdr_c1_ap: 0.05,
            bdr_c2_ap: 1.10,
            torkance_dl_a1: 0.0,
            torkance_fl_b1: 0.0,
            v_breakdown: 1.0,
            enable_oersted: false,
        },
        circuit,
    );
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(2.0e-13),
    );
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_max_steps".to_string(),
        serde_json::json!(20u64),
    );
    ir.study = StudyIR::IvSweep {
        schema_version: "mtj_iv_sweep_stage.v1".to_string(),
        mode: IvSweepModeIR::Current,
        schedule,
        circuit_id: Some("circ_4t_iv".to_string()),
        settle_policy: "damped_llg_steady_state".to_string(),
        stop_on_breakdown_ratio: 0.95,
        record_per_layer_magnetization: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    ir
}

fn b6_bias_current_sweep_problem(currents_a: Vec<f64>) -> ProblemIR {
    let circuit = ExternalCircuitIR {
        id: "circ_4t_bias".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo_barrier".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 0.0,
        r_shunt: None,
        c_pad: 0.0,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 0.0,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    };
    let mut ir = b6_mtj_stack_base(
        B6StackParams {
            fl_alpha: 0.02,
            fl_init: vortex_init_c1_p1(),
            ra_p: 1.2e-12,
            tmr_0: 1.60,
            v_half: Some(0.55),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.25,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.35,
            torkance_dl_a1: 2.95e-5,
            torkance_fl_b1: 2.5e-6,
            v_breakdown: 1.5,
            enable_oersted: true,
        },
        circuit,
    );
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(5.0e-13),
    );
    ir.study = StudyIR::BiasCurrentSweep {
        schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
        currents_a,
        transient_discard_s: 0.15e-9,
        window_duration_s: 0.60e-9,
        circuit_id: Some("circ_4t_bias".to_string()),
        record_psd: true,
        record_vortex_core: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    ir
}

fn b6_rectenna_sweep_problem(frequencies_hz: Vec<f64>, series_rectenna: bool) -> ProblemIR {
    let circuit = if series_rectenna {
        ExternalCircuitIR {
            id: "circ_series_rectenna".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: ExternalCircuitTopologyIR::SeriesRectenna,
            tunnel_barrier_id: "mgo_barrier".to_string(),
            top_terminal_id: "top".to_string(),
            bottom_terminal_id: "bottom".to_string(),
            z0: 50.0,
            r_series: 22.0,
            r_shunt: Some(1200.0),
            c_pad: 35.0e-15,
            l_field_line: 0.45e-9,
            bias_tee_c: None,
            bias_tee_l: None,
            r_load: None,
            dc_bias_current: 0.0,
            dc_bias_voltage: None,
            dc_envelope: None,
            rf_power_dbm: Some(-20.0),
            rf_frequency_hz: Some(frequencies_hz[0]),
            rf_phase_rad: std::f64::consts::FRAC_PI_2,
            field_line_drive: Some(serde_json::json!({
                "kind": "analytic_strip",
                "width_m": 200.0e-9,
                "height_m": 60.0e-9,
                "direction": [1.0, 0.0, 0.0]
            })),
            enabled: true,
        }
    } else {
        ExternalCircuitIR {
            id: "circ_4t_ref".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: ExternalCircuitTopologyIR::FourTerminal,
            tunnel_barrier_id: "mgo_barrier".to_string(),
            top_terminal_id: "top".to_string(),
            bottom_terminal_id: "bottom".to_string(),
            z0: 50.0,
            r_series: 0.0,
            r_shunt: None,
            c_pad: 0.0,
            l_field_line: 0.0,
            bias_tee_c: None,
            bias_tee_l: None,
            r_load: None,
            dc_bias_current: 0.0,
            dc_bias_voltage: None,
            dc_envelope: None,
            rf_power_dbm: Some(-20.0),
            rf_frequency_hz: Some(frequencies_hz[0]),
            rf_phase_rad: std::f64::consts::FRAC_PI_2,
            field_line_drive: None,
            enabled: true,
        }
    };
    let circuit_id = circuit.id.clone();
    let mut ir = b6_mtj_stack_base(
        B6StackParams {
            fl_alpha: 0.05,
            fl_init: vortex_init_c1_p1(),
            ra_p: 1.5e-12,
            tmr_0: 1.80,
            v_half: Some(0.55),
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.30,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.45,
            torkance_dl_a1: 2.95e-5,
            torkance_fl_b1: 2.5e-6,
            v_breakdown: 1.5,
            enable_oersted: true,
        },
        circuit,
    );
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(1.0e-12),
    );
    ir.study = StudyIR::RfFrequencySweep {
        schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
        frequencies_hz,
        rf_power_dbm: RfPowerSpecIR::Scalar(-20.0),
        circuit_id: Some(circuit_id),
        field_vector_t: Some([0.0, 0.008, 0.0]),
        field_schedule_t: None,
        dc_bias_current: 0.0,
        transient_cycles: 2,
        average_cycles: 1,
        lockin_demodulation: true,
        record_spatial_fft_snapshots: false,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    ir
}

#[test]
fn benchmark_b6_iv_sweep_bdr_chord_rolloff_and_breakdown_abort() {
    // Schedule probes zero bias, +0.50 mA (BDR c1 asymmetry), negative BDR roll-off
    // (-0.25, -0.50, -0.75 mA), breakdown trip at -1.25 mA (index 5), and unreachable -1.60 mA (index 6).
    let schedule = vec![
        0.0, 0.50e-3, -0.25e-3, -0.50e-3, -0.75e-3, -1.25e-3, -1.60e-3,
    ];
    let ir = with_runtime_device(b6_iv_sweep_problem(schedule), "cpu");
    let dir = TempDirGuard::new("iv-bdr-abort-cpu");
    let res = run_problem(&ir, 0.0, dir.path()).expect("B6 IvSweep CPU run");

    // Breakdown guardrail halts cleanly rather than panicking or silently continuing.
    assert_eq!(res.status, RunStatus::Completed);
    let comp = res.completion.as_ref().expect("StageCompletionIR present");
    assert_eq!(comp.status, "stopped_breakdown_guardrail");

    let manifest = read_manifest(dir.path());
    assert_eq!(manifest.status, "stopped_breakdown_guardrail");
    assert_eq!(
        manifest.diagnostic_code.as_deref(),
        Some("mtj_barrier_breakdown_exceeded")
    );
    assert!(manifest.max_breakdown_ratio >= 0.95);

    let pts: Vec<IvSweepPoint> = serde_json::from_str(
        &fs::read_to_string(dir.path().join("iv_sweep_points.json"))
            .expect("read iv_sweep_points.json"),
    )
    .expect("parse iv_sweep_points.json");
    // Points 0..=4 complete cleanly, point 5 (-1.25 mA) trips breakdown, point 6 (-1.60 mA) never runs.
    assert_eq!(
        pts.len(),
        6,
        "IvSweep must halt right after tripping breakdown at index 5 (skipping index 6), got {} points",
        pts.len()
    );
    assert_eq!(pts[5].point_index, 5);
    assert_eq!(
        pts[5].diagnostic_code.as_deref(),
        Some("mtj_barrier_breakdown_exceeded")
    );
    assert!(pts[5].mtj_breakdown_ratio >= 0.95);

    // Analytical AP BDR chord resistance oracle vs differential resistance (1020 Eq. 79-86, 1050 §10.5).
    let area = active_disk_area_m2(120.0e-9, 10.0e-9);
    let g_ap0 = (1.0 / 8.0e-12) / (1.0 + 1.80);
    let c1_ap = 0.05;
    let c2_ap = 1.10;
    for pt in &pts[..5] {
        assert_eq!(pt.diagnostic_code, None, "point {} must not trip breakdown", pt.point_index);
        assert!(pt.mtj_breakdown_ratio < 0.95);
        let v = pt.mtj_voltage_v;
        let g_chord_ap = g_ap0 * (1.0 + c1_ap * v + c2_ap * v * v);
        let r_chord_oracle = 1.0 / (area * g_chord_ap);
        let rel_err = (pt.mtj_resistance_ohm - r_chord_oracle).abs() / r_chord_oracle;
        assert!(
            rel_err < 0.02,
            "point {} (I={:.3e} A, V={v:.4} V): R_actual={:.2} must match BDR chord oracle R_chord={r_chord_oracle:.2} (<2%, rel={rel_err:.4})",
            pt.point_index,
            pt.source_value,
            pt.mtj_resistance_ohm
        );
    }

    // Distinguish chord R(I) from differential R_diff at -0.75 mA (point 4).
    let v4 = pts[4].mtj_voltage_v;
    let g_diff_ap = g_ap0 * (1.0 + 2.0 * c1_ap * v4 + 3.0 * c2_ap * v4 * v4);
    let r_diff_oracle = 1.0 / (area * g_diff_ap);
    assert!(
        pts[4].mtj_resistance_ohm > 1.35 * r_diff_oracle,
        "IvSweep must report BDR chord resistance ({:.1} Ohm), not differential ({r_diff_oracle:.1} Ohm)",
        pts[4].mtj_resistance_ohm
    );

    // Monotonic negative-bias BDR roll-off: R(0) > R(-0.25 mA) > R(-0.50 mA) > R(-0.75 mA).
    let r0 = pts[0].mtj_resistance_ohm;
    let r_p50 = pts[1].mtj_resistance_ohm;
    let r_n25 = pts[2].mtj_resistance_ohm;
    let r_n50 = pts[3].mtj_resistance_ohm;
    let r_n75 = pts[4].mtj_resistance_ohm;
    assert!(
        r0 > r_n25 && r_n25 > r_n50 && r_n50 > r_n75,
        "AP chord resistance must roll off monotonically with |I|: R(0)={r0:.1}, R(-0.25mA)={r_n25:.1}, R(-0.50mA)={r_n50:.1}, R(-0.75mA)={r_n75:.1}"
    );
    // Signed bdr_c1_ap = +0.05 makes R(-0.50 mA) > R(+0.50 mA).
    assert!(
        r_n50 > r_p50 + 5.0,
        "signed bdr_c1_ap must produce polarity-asymmetric BDR: R(-0.50mA)={r_n50:.2} vs R(+0.50mA)={r_p50:.2}"
    );

    // Verify Zarr observables store exists.
    for qty in [
        "mtj_resistance_ohm",
        "mtj_voltage_v",
        "mtj_current_a",
        "mtj_breakdown_ratio",
    ] {
        assert!(
            dir.path()
                .join("iv_sweep.zarr/observables")
                .join(qty)
                .join(".zarray")
                .is_file(),
            "missing iv_sweep.zarr/observables/{qty}/.zarray"
        );
    }
}

#[test]
fn benchmark_b6_bias_current_sweep_vortex_and_psd() {
    let currents = vec![0.0, 0.5e-3, 1.0e-3];
    let ir = with_runtime_device(b6_bias_current_sweep_problem(currents), "cpu");
    let dir = TempDirGuard::new("bias-sweep-cpu");
    let res = run_problem(&ir, 0.0, dir.path()).expect("B6 BiasCurrentSweep CPU run");
    assert_eq!(res.status, RunStatus::Completed);

    let manifest = read_manifest(dir.path());
    assert_eq!(manifest.point_count, 3);
    assert_eq!(manifest.completed_points, 3);

    let pts: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(dir.path().join("bias_current_sweep_points.json"))
            .expect("read bias_current_sweep_points.json"),
    )
    .expect("parse bias_current_sweep_points.json");
    assert_eq!(pts.len(), 3);

    for pt in &pts {
        assert!(pt.v_mtj_mean_v.is_finite());
        assert!(pt.v_rms_v.is_finite() && pt.v_rms_v >= 0.0);
        assert!(pt.mtj_resistance_ohm.is_finite() && pt.mtj_resistance_ohm > 50.0);
        assert!(pt.mtj_joule_power_w.is_finite() && pt.mtj_joule_power_w >= 0.0);
        assert!(pt.mtj_breakdown_ratio.is_finite() && pt.mtj_breakdown_ratio < 0.5);
        assert!(pt.f_peak_hz.is_finite() && pt.f_peak_hz >= 0.0);
        assert!(pt.p_rf_w.is_finite() && pt.p_rf_w >= 0.0);
        assert!(pt.mean_orbit_radius_m.is_finite() && pt.mean_orbit_radius_m >= 0.0);
        assert_eq!(pt.vortex_core_polarity, Some(1));
        assert_eq!(pt.vortex_core_chirality, Some(1));
    }
    assert!(
        pts[0].v_mtj_mean_v.abs() < 1.0e-9
            && pts[1].v_mtj_mean_v > 0.02
            && pts[2].v_mtj_mean_v > pts[1].v_mtj_mean_v,
        "BiasCurrentSweep mean voltage must increase with DC current: {:?}",
        pts.iter().map(|p| p.v_mtj_mean_v).collect::<Vec<_>>()
    );
    assert!(
        pts[2].mtj_joule_power_w > pts[1].mtj_joule_power_w
            && pts[1].mtj_joule_power_w > pts[0].mtj_joule_power_w,
        "BiasCurrentSweep Joule power must increase with DC current"
    );

    // Verify Zarr observables, PSD, and voltage trace arrays exist.
    for rel in [
        "bias_current_sweep.zarr/observables/v_mtj_mean_v/.zarray",
        "bias_current_sweep.zarr/psd/pt_1/frequencies_hz/.zarray",
        "bias_current_sweep.zarr/psd/pt_1/psd_v2_per_hz/.zarray",
        "bias_current_sweep.zarr/traces/pt_1/time_s/.zarray",
        "bias_current_sweep.zarr/traces/pt_1/mtj_voltage_v/.zarray",
    ] {
        assert!(dir.path().join(rel).is_file(), "missing Zarr artifact {rel}");
    }
}

#[test]
fn benchmark_b6_series_rectenna_rf_frequency_sweep() {
    let freqs = vec![0.75e9, 1.20e9, 2.50e9, 15.0e9];
    let ir_sr = with_runtime_device(b6_rectenna_sweep_problem(freqs.clone(), true), "cpu");
    let dir_sr = TempDirGuard::new("rectenna-rf-cpu");
    let res_sr = run_problem(&ir_sr, 0.0, dir_sr.path()).expect("B6 SeriesRectenna RfFrequencySweep");
    assert_eq!(res_sr.status, RunStatus::Completed);

    let manifest = read_manifest(dir_sr.path());
    assert_eq!(manifest.point_count, freqs.len());
    assert_eq!(manifest.completed_points, freqs.len());

    let pts: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(dir_sr.path().join("spin_diode_sweep_points.json"))
            .expect("read spin_diode_sweep_points.json"),
    )
    .expect("parse spin_diode_sweep_points.json");
    assert_eq!(pts.len(), freqs.len());

    let expected_p_w = 10.0_f64.powf((-20.0 - 30.0) / 10.0); // 10 uW
    for (i, pt) in pts.iter().enumerate() {
        assert!((pt.frequency_hz - freqs[i]).abs() < 1.0);
        assert!((pt.rf_power_w - expected_p_w).abs() / expected_p_w < 1.0e-12);
        assert!(pt.lockin_weight_s > 0.0);
        assert!(pt.spin_diode_rectified_voltage_v.is_finite());
        assert!(pt.spin_diode_in_phase_v.is_finite());
        assert!(pt.spin_diode_quadrature_v.is_finite());
        assert!(pt.rf_to_dc_efficiency.is_finite() && pt.rf_to_dc_efficiency >= 0.0);
        let s_expected = pt.spin_diode_rectified_voltage_v / pt.rf_power_w;
        assert!(
            (pt.spin_diode_sensitivity_v_per_w - s_expected).abs()
                <= 1.0e-10 * s_expected.abs().max(1.0),
            "signed sensitivity mismatch at f={} Hz",
            pt.frequency_hz
        );
    }

    // Frequency dispersion: near-gyrotropic band (0.75..1.20 GHz) must exhibit stronger rectified
    // voltage than far off-resonant 15.0 GHz drive (well above both gyrotropic and 5-8 GHz spin-wave modes).
    let v_low = pts[0]
        .spin_diode_rectified_voltage_v
        .abs()
        .max(pts[1].spin_diode_rectified_voltage_v.abs());
    let v_high = pts[3].spin_diode_rectified_voltage_v.abs();
    assert!(
        v_low > 1.0e-8,
        "SeriesRectenna must produce resolvable rectified voltage near gyrotropic resonance: v_low={v_low:.3e} V"
    );
    assert!(
        v_low > 1.25 * v_high,
        "SeriesRectenna V_rec(f) must show resonant roll-off toward 15 GHz: v_low={v_low:.3e} V vs v_15GHz={v_high:.3e} V"
    );

    // Compare SeriesRectenna vs FourTerminal apples-to-apples from the same initial state at f = 2.50 GHz.
    let ir_sr_cmp = with_runtime_device(b6_rectenna_sweep_problem(vec![2.50e9], true), "cpu");
    let dir_sr_cmp = TempDirGuard::new("rectenna-sr-cmp-cpu");
    let res_sr_cmp =
        run_problem(&ir_sr_cmp, 0.0, dir_sr_cmp.path()).expect("B6 SR 2.5 GHz comparison");
    assert_eq!(res_sr_cmp.status, RunStatus::Completed);
    let pts_sr_cmp: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(dir_sr_cmp.path().join("spin_diode_sweep_points.json"))
            .expect("read SR cmp spin_diode_sweep_points.json"),
    )
    .expect("parse SR cmp spin_diode_sweep_points.json");

    let ir_4t = with_runtime_device(b6_rectenna_sweep_problem(vec![2.50e9], false), "cpu");
    let dir_4t = TempDirGuard::new("rectenna-4t-ref-cpu");
    let res_4t = run_problem(&ir_4t, 0.0, dir_4t.path()).expect("B6 4T reference RfFrequencySweep");
    assert_eq!(res_4t.status, RunStatus::Completed);
    let pts_4t: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(dir_4t.path().join("spin_diode_sweep_points.json"))
            .expect("read 4T spin_diode_sweep_points.json"),
    )
    .expect("parse 4T spin_diode_sweep_points.json");
    assert!(
        (pts_sr_cmp[0].mtj_resistance_ohm - pts_4t[0].mtj_resistance_ohm) > 15.0,
        "SeriesRectenna resistance ({:.2} Ohm) must include r_series=22 Ohm vs 4T ({:.2} Ohm)",
        pts_sr_cmp[0].mtj_resistance_ohm,
        pts_4t[0].mtj_resistance_ohm
    );
    assert!(
        (pts_sr_cmp[0].spin_diode_rectified_voltage_v - pts_4t[0].spin_diode_rectified_voltage_v)
            .abs()
            > 1.0e-9,
        "SeriesRectenna coupled I_FL(t)==I_tot(t) + RLC parasitics must change V_rec vs bare 4T"
    );

    assert!(
        dir_sr
            .path()
            .join("spin_diode_sweep.zarr/observables/spin_diode_rectified_voltage_v/.zarray")
            .is_file(),
        "missing spin_diode_sweep.zarr/observables/spin_diode_rectified_voltage_v/.zarray"
    );
}

#[cfg(feature = "cuda")]
mod cuda_b6_parity_tests {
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
    fn benchmark_b6_iv_bias_rectenna_strict_cuda_cpu_parity() {
        if !cuda_ready("benchmark_b6_iv_bias_rectenna_strict_cuda_cpu_parity") {
            return;
        }

        // 1. IvSweep + breakdown trip index parity
        let iv_base = b6_iv_sweep_problem(vec![0.0, -0.50e-3, -0.75e-3, -1.25e-3, -1.60e-3]);
        let iv_c_dir = TempDirGuard::new("b6-iv-cpu");
        let iv_g_dir = TempDirGuard::new("b6-iv-gpu");
        run_problem(&with_runtime_device(iv_base.clone(), "cpu"), 0.0, iv_c_dir.path())
            .expect("B6 IvSweep CPU");
        run_problem(&with_runtime_device(iv_base, "cuda"), 0.0, iv_g_dir.path())
            .expect("B6 IvSweep strict CUDA");
        assert_strict_cuda_residency(iv_g_dir.path(), "B6 IvSweep");
        let iv_mc = read_manifest(iv_c_dir.path());
        let iv_mg = read_manifest(iv_g_dir.path());
        assert_eq!(iv_mg.status, "stopped_breakdown_guardrail");
        assert_eq!(iv_mg.status, iv_mc.status);
        assert_eq!(iv_mg.diagnostic_code, iv_mc.diagnostic_code);
        let iv_pc: Vec<IvSweepPoint> = serde_json::from_str(
            &fs::read_to_string(iv_c_dir.path().join("iv_sweep_points.json")).unwrap(),
        )
        .unwrap();
        let iv_pg: Vec<IvSweepPoint> = serde_json::from_str(
            &fs::read_to_string(iv_g_dir.path().join("iv_sweep_points.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(iv_pg.len(), iv_pc.len());
        for (c, g) in iv_pc.iter().zip(iv_pg.iter()) {
            assert_eq!(g.diagnostic_code, c.diagnostic_code);
            let r_rel =
                (g.mtj_resistance_ohm - c.mtj_resistance_ohm).abs() / c.mtj_resistance_ohm.max(1e-12);
            let v_rel =
                (g.mtj_voltage_v - c.mtj_voltage_v).abs() / c.mtj_voltage_v.abs().max(1e-12);
            assert!(
                r_rel < 1.0e-6 && v_rel < 1.0e-6,
                "B6 IvSweep pt {} CPU/GPU parity failed: r_rel={r_rel:.3e} v_rel={v_rel:.3e}",
                c.point_index
            );
        }

        // 2. BiasCurrentSweep CPU/GPU parity
        let bias_base = b6_bias_current_sweep_problem(vec![0.0, 0.5e-3]);
        let bias_c_dir = TempDirGuard::new("b6-bias-cpu");
        let bias_g_dir = TempDirGuard::new("b6-bias-gpu");
        run_problem(&with_runtime_device(bias_base.clone(), "cpu"), 0.0, bias_c_dir.path())
            .expect("B6 BiasCurrentSweep CPU");
        run_problem(&with_runtime_device(bias_base, "cuda"), 0.0, bias_g_dir.path())
            .expect("B6 BiasCurrentSweep strict CUDA");
        assert_strict_cuda_residency(bias_g_dir.path(), "B6 BiasCurrentSweep");
        let bc: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
            &fs::read_to_string(bias_c_dir.path().join("bias_current_sweep_points.json")).unwrap(),
        )
        .unwrap();
        let bg: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
            &fs::read_to_string(bias_g_dir.path().join("bias_current_sweep_points.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(bg.len(), bc.len());
        for (c, g) in bc.iter().zip(bg.iter()) {
            assert_eq!(g.vortex_core_polarity, c.vortex_core_polarity);
            assert_eq!(g.vortex_core_chirality, c.vortex_core_chirality);
            let r_rel =
                (g.mtj_resistance_ohm - c.mtj_resistance_ohm).abs() / c.mtj_resistance_ohm.max(1e-12);
            let v_rel =
                (g.v_mtj_mean_v - c.v_mtj_mean_v).abs() / c.v_mtj_mean_v.abs().max(1e-12);
            assert!(
                r_rel < 1.0e-6 && v_rel < 1.0e-6,
                "B6 BiasCurrentSweep pt {} CPU/GPU parity failed: r_rel={r_rel:.3e} v_rel={v_rel:.3e}",
                c.point_index
            );
        }

        // 3. SeriesRectenna RfFrequencySweep CPU/GPU parity
        let rf_base = b6_rectenna_sweep_problem(vec![1.20e9, 3.00e9], true);
        let rf_c_dir = TempDirGuard::new("b6-rf-cpu");
        let rf_g_dir = TempDirGuard::new("b6-rf-gpu");
        run_problem(&with_runtime_device(rf_base.clone(), "cpu"), 0.0, rf_c_dir.path())
            .expect("B6 SeriesRectenna CPU");
        run_problem(&with_runtime_device(rf_base, "cuda"), 0.0, rf_g_dir.path())
            .expect("B6 SeriesRectenna strict CUDA");
        assert_strict_cuda_residency(rf_g_dir.path(), "B6 SeriesRectenna RfFrequencySweep");
        let rc: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
            &fs::read_to_string(rf_c_dir.path().join("spin_diode_sweep_points.json")).unwrap(),
        )
        .unwrap();
        let rg: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
            &fs::read_to_string(rf_g_dir.path().join("spin_diode_sweep_points.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(rg.len(), rc.len());
        for (c, g) in rc.iter().zip(rg.iter()) {
            for (name, cv, gv) in [
                ("V_rec", c.spin_diode_rectified_voltage_v, g.spin_diode_rectified_voltage_v),
                ("V_I", c.spin_diode_in_phase_v, g.spin_diode_in_phase_v),
                ("V_Q", c.spin_diode_quadrature_v, g.spin_diode_quadrature_v),
                ("S", c.spin_diode_sensitivity_v_per_w, g.spin_diode_sensitivity_v_per_w),
                ("R_mtj", c.mtj_resistance_ohm, g.mtj_resistance_ohm),
            ] {
                let rel = (gv - cv).abs() / cv.abs().max(1.0e-12);
                assert!(
                    rel < 1.0e-5,
                    "B6 SeriesRectenna f={} Hz {name} CPU/GPU parity failed: cpu={cv:.12e} gpu={gv:.12e} rel={rel:.3e}",
                    c.frequency_hz
                );
            }
        }
    }
}
