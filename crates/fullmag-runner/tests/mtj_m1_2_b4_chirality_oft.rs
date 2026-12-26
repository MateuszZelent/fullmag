use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::{
    AxialCapSelectorIR, BackendTarget, CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR,
    CouplingKindIR, CouplingParametersIR, CurrentModuleIR, CurrentTransportModelIR,
    DiscretizationHintsIR, DynamicsIR, EnergyTermIR, ExchangeBiasAfModelIR,
    ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, ExternalCircuitIR,
    ExternalCircuitTopologyIR, FdmDemagHintsIR, FdmHintsIR, GeometryEntryIR, GeometryIR,
    InitialMagnetizationIR, MagnetIR, MaterialIR, MultilayerAxisIR, OerstedFieldModelIR, OutputIR,
    ProblemIR, RegionIR, RfPowerSpecIR, SamplingIR, SpinTorqueModuleIR, StudyIR, SurfaceSelectorIR,
    TextureMappingIR, TextureTransform3DIR, TransportCouplingIR, TunnelBarrierFormulationIR,
    TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR, TunnelRefreshModeIR,
};
use fullmag_runner::mtj_sweeps::{MtjSweepManifestV1, SpinDiodeSweepPoint};
use fullmag_runner::{run_problem, RunStatus};

const GAMMA_LLG: f64 = 2.211e5;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-b4-{tag}-{}-{seq}",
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

struct CsvTable {
    columns: HashMap<String, usize>,
    rows: Vec<Vec<f64>>,
}

impl CsvTable {
    fn read(path: &Path) -> Self {
        let content = fs::read_to_string(path).expect("read scalars.csv");
        let mut lines = content.lines().filter(|l| !l.trim().is_empty());
        let header = lines.next().expect("scalars.csv must have a header");
        let columns: HashMap<String, usize> = header
            .split(',')
            .enumerate()
            .map(|(i, col)| (col.trim().to_string(), i))
            .collect();
        let mut rows = Vec::new();
        for line in lines {
            let values: Vec<f64> = line
                .split(',')
                .map(|field| field.trim().parse::<f64>().unwrap_or(f64::NAN))
                .collect();
            if values.len() == columns.len() {
                rows.push(values);
            }
        }
        Self { columns, rows }
    }

    fn col(&self, row_idx: usize, name: &str) -> f64 {
        let idx = *self
            .columns
            .get(name)
            .unwrap_or_else(|| panic!("missing scalars.csv column '{name}'"));
        self.rows[row_idx][idx]
    }
}

fn read_spin_diode_points(dir: &Path) -> Vec<SpinDiodeSweepPoint> {
    let manifest: MtjSweepManifestV1 = serde_json::from_str(
        &fs::read_to_string(dir.join("mtj_sweep_manifest.v1.json"))
            .expect("read mtj_sweep_manifest.v1.json"),
    )
    .expect("parse mtj_sweep_manifest.v1.json");
    assert_eq!(manifest.schema_version, "mtj_sweep_manifest.v1");
    serde_json::from_str(
        &fs::read_to_string(dir.join("spin_diode_sweep_points.json"))
            .expect("read spin_diode_sweep_points.json"),
    )
    .expect("parse spin_diode_sweep_points.json")
}

/// Build an INL VPW34-TJ8562 Benchmark B4 circular 3-layer stray-compensated-SAF MTJ nanopillar
/// (`uniform dx = dy = dz = 10 nm, ra_p = 1.0e-12 Ohm*m^2, v_breakdown = 2.0 V`,
/// 3D multilayer demag, zero `FrozenSpins` for strict CUDA parity).
fn b4_mtj_stack_base(
    diameter_nm: f64,
    fl_nz: usize,
    fl_ms: f64,
    fl_aex: f64,
    fl_alpha: f64,
    fl_init: InitialMagnetizationIR,
    circuit: ExternalCircuitIR,
    enable_oersted: bool,
) -> ProblemIR {
    let dx = 10.0e-9;
    let dz = 10.0e-9;
    let radius = 0.5 * diameter_nm * 1.0e-9;
    let ru_gap = 1.0e-9;
    let mgo_gap = 1.0e-9;
    let t_pl = dz;
    let t_rl = dz;
    let t_fl = (fl_nz as f64) * dz;

    let z_pl = 0.5 * t_pl;
    let z_rl = t_pl + ru_gap + 0.5 * t_rl;
    let z_fl = t_pl + ru_gap + t_rl + mgo_gap + 0.5 * t_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "inl_vpw34_b4_chirality_oft".to_string();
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
            saturation_magnetisation: 1.20e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.08,
            ..Default::default()
        },
        MaterialIR {
            name: "SAF_RL".to_string(),
            saturation_magnetisation: 0.96e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.08,
            ..Default::default()
        },
        MaterialIR {
            name: "FL_Vortex".to_string(),
            saturation_magnetisation: fl_ms,
            exchange_stiffness: fl_aex,
            damping: fl_alpha,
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
            material: "FL_Vortex".to_string(),
            initial_magnetization: Some(fl_init),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: Default::default(),
        },
    ];
    if enable_oersted {
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
    }
    ir.mtj_schema_version = Some("1.0.0".to_string());
    // Stiff compensated SAF keeps RL pinned along -y even during the 113 mT write pulse.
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
            j1: -2.0e-3,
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
        j_eb: 3.0e-3,
        k_rot: 0.0,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    // Low-RA barrier (1.0 Ohm*um^2) keeps V_barrier << V_bd = 2.0 V during Oersted-assisted write
    // while keeping RF current well below core expulsion in the -18 dBm spin-diode sweep.
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo_barrier".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "rl".to_string(),
            upper_object_id: "fl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: Some(1.0e-12),
        tmr_0: Some(1.60),
        g_p: None,
        g_ap: None,
        v_half: Some(0.55),
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1: 2.6e-5,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 2.5e-6,
        torkance_fl_b2: 0.0,
        v_breakdown: 2.0,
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
    ir.spin_torque_modules = vec![SpinTorqueModuleIR::InterfaceCpp {
        current_density: None,
        current_source: Some("mtj_charge".to_string()),
        degree: 0.6,
        spin_polarization: [0.0, -1.0, 0.0],
        interface_normal: [0.0, 0.0, 1.0],
        lambda_asymmetry: 1.0,
        epsilon_prime: 0.0,
    }];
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

/// 3-step deterministic chirality write protocol (`docs/physics/1050` §2.4):
/// - Step 1 (`0..0.15 ns`): elevated field line saturates FL along -y (~113 mT, P to RL) while
///   DC pillar current `i_write_a` (+/-6 mA) generates azimuthal Oersted field `B_oe(edge) ~= +/-20 mT`.
/// - Step 2 (`0.15..0.55 ns`): ramp `H_FL` linearly to zero under `i_write_a` -> deterministic vortex
///   nucleation with `C = sgn(i_write_a)`, then ramp `i_write_a` to zero (`0.55..0.65 ns`).
/// - Step 3 (`0.65..1.05 ns`): zero-current, zero-field remanence hold verifying non-volatility.
fn b4_chirality_write_problem(i_write_a: f64) -> ProblemIR {
    let n_init = ((-0.996_f64).powi(2) + 0.08_f64.powi(2)).sqrt();
    let fl_init = InitialMagnetizationIR::Uniform {
        value: [0.0, -0.996 / n_init, 0.08 / n_init],
    };
    let circuit = ExternalCircuitIR {
        id: "circ_2t_write".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
        tunnel_barrier_id: "mgo_barrier".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 5.0,
        r_shunt: None,
        c_pad: 0.0,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: i_write_a,
        dc_bias_voltage: None,
        dc_envelope: Some(serde_json::json!({
            "kind": "piecewise_linear",
            "points": [
                { "time_s": 0.0, "value": 1.0 },
                { "time_s": 0.65e-9, "value": 1.0 },
                { "time_s": 0.75e-9, "value": 0.0 },
                { "time_s": 1.15e-9, "value": 0.0 }
            ]
        })),
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 60.0e-9,
            "direction": [-1.0, 0.0, 0.0],
            "current_a": 55.0e-3,
            "time_envelope": {
                "kind": "piecewise_linear",
                "points": [
                    { "time_s": 0.0, "value": 1.0 },
                    { "time_s": 0.10e-9, "value": 1.0 },
                    { "time_s": 0.40e-9, "value": 0.0 },
                    { "time_s": 1.15e-9, "value": 0.0 }
                ]
            }
        })),
        enabled: true,
    };
    // d = 160 nm, L_FL = 30 nm (R/l_ex ~= 11.0, L/l_ex ~= 4.1) sits in the spontaneous vortex
    // nucleation regime (H_nuc > 0) so +/-10 mA Oersted bias deterministically selects C = +/-1.
    let mut ir = b4_mtj_stack_base(160.0, 3, 600.0e3, 12.0e-12, 0.30, fl_init, circuit, true);
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: GAMMA_LLG,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1.0e-12),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                OutputIR::Scalar {
                    name: "mtj_resistance".to_string(),
                    every_seconds: 50.0e-12,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: 50.0e-12,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: 50.0e-12,
                },
            ],
        },
        mechanics: None,
    };
    ir
}

fn b4_spin_diode_oft_sweep_problem(
    chirality: i32,
    fields_t: Vec<[f64; 3]>,
    enable_oersted: bool,
) -> ProblemIR {
    let fl_init = InitialMagnetizationIR::PresetTexture {
        preset_kind: "vortex".to_string(),
        preset_version: 2,
        preset_params: BTreeMap::from([
            ("circulation".to_string(), serde_json::json!(chirality)),
            ("core_polarity".to_string(), serde_json::json!(1)),
            ("core_radius".to_string(), serde_json::json!(12.0e-9)),
            ("plane".to_string(), serde_json::json!("xy")),
        ]),
        mapping: TextureMappingIR::default(),
        texture_transform: TextureTransform3DIR::default(),
    };
    let circuit = ExternalCircuitIR {
        id: "circ_4t_rf".to_string(),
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
        rf_power_dbm: Some(-14.0),
        rf_frequency_hz: Some(1.00e9),
        rf_phase_rad: std::f64::consts::FRAC_PI_2,
        field_line_drive: None,
        enabled: true,
    };
    let mut ir = b4_mtj_stack_base(120.0, 2, 550.0e3, 13.0e-12, 0.12, fl_init, circuit, enable_oersted);
    // Exact stray-compensated stiff SAF (zero FrozenSpins for strict CUDA parity): eliminates
    // zero-field FL core offset (< 0.2 nm) and suppresses dynamic RL Oersted-curl twisting while
    // low TMR_0 = 0.06 keeps inhomogeneous-J_z Oersted offset P_t^2*R << |X_eq(+-12 mT)|.
    ir.materials[0].saturation_magnetisation = 1.275e6;
    ir.materials[0].uniaxial_anisotropy = Some(4.0e5);
    ir.materials[0].anisotropy_axis = Some([0.0, 1.0, 0.0]);
    ir.materials[1].saturation_magnetisation = 0.912e6;
    ir.materials[1].uniaxial_anisotropy = Some(4.0e5);
    ir.materials[1].anisotropy_axis = Some([0.0, 1.0, 0.0]);
    ir.couplings[0].parameters = CouplingParametersIR::InterlayerExchange {
        binding: None,
        j1: -4.0e-3,
        j2: None,
    };
    ir.exchange_bias_interfaces[0].j_eb = 6.0e-3;
    ir.tunnel_barriers[0].tmr_0 = Some(0.06);
    ir.tunnel_barriers[0].v_half = None;
    ir.tunnel_barriers[0].torkance_dl_a1 = 6.0e-5;
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(1.0e-12),
    );
    ir.study = StudyIR::RfFrequencySweep {
        schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
        frequencies_hz: vec![1.00e9],
        rf_power_dbm: RfPowerSpecIR::Scalar(-14.0),
        circuit_id: Some("circ_4t_rf".to_string()),
        field_vector_t: None,
        field_schedule_t: Some(fields_t),
        dc_bias_current: 0.0,
        transient_cycles: 4,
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
fn benchmark_b4_three_step_deterministic_chirality_write_cpu() {
    let until_s = 1.15e-9;

    // +10 mA write -> CCW pillar Oersted (~25 mT) -> non-volatile C = +1 vortex at remanence
    let ir_pos = with_runtime_device(b4_chirality_write_problem(10.0e-3), "cpu");
    let dir_pos = TempDirGuard::new("write-pos-cpu");
    let res_pos = run_problem(&ir_pos, until_s, dir_pos.path())
        .expect("B4 +10 mA 3-step chirality write CPU run");
    assert_eq!(res_pos.status, RunStatus::Completed);
    let csv_pos = CsvTable::read(&dir_pos.path().join("scalars.csv"));
    let last_pos = csv_pos.rows.len() - 1;
    assert!(
        csv_pos.col(last_pos, "mtj_current_a").abs() < 1.0e-12,
        "Step 3 remanence must hold zero current, got {:.3e} A",
        csv_pos.col(last_pos, "mtj_current_a")
    );
    assert_eq!(
        csv_pos.col(last_pos, "vortex_core_polarity").round().abs() as i32,
        1,
        "+10 mA write must nucleate a non-volatile vortex core (|P|=1)"
    );
    assert_eq!(
        csv_pos.col(last_pos, "vortex_core_chirality").round() as i32,
        1,
        "+10 mA Oersted-assisted write must deterministically select C = +1 (CCW)"
    );

    // -10 mA write -> CW pillar Oersted (~-25 mT) -> non-volatile C = -1 vortex at remanence
    let ir_neg = with_runtime_device(b4_chirality_write_problem(-10.0e-3), "cpu");
    let dir_neg = TempDirGuard::new("write-neg-cpu");
    let res_neg = run_problem(&ir_neg, until_s, dir_neg.path())
        .expect("B4 -10 mA 3-step chirality write CPU run");
    assert_eq!(res_neg.status, RunStatus::Completed);
    let csv_neg = CsvTable::read(&dir_neg.path().join("scalars.csv"));
    let last_neg = csv_neg.rows.len() - 1;
    assert!(
        csv_neg.col(last_neg, "mtj_current_a").abs() < 1.0e-12,
        "Step 3 remanence must hold zero current, got {:.3e} A",
        csv_neg.col(last_neg, "mtj_current_a")
    );
    assert_eq!(
        csv_neg.col(last_neg, "vortex_core_polarity").round().abs() as i32,
        1,
        "-10 mA write must nucleate a non-volatile vortex core (|P|=1)"
    );
    assert_eq!(
        csv_neg.col(last_neg, "vortex_core_chirality").round() as i32,
        -1,
        "-10 mA Oersted-assisted write must deterministically select C = -1 (CW)"
    );
}

#[test]
fn benchmark_b4_chirality_spin_diode_oft_parity_and_ablation() {
    let fields_t = vec![[0.0, 0.0, 0.0], [0.0, 0.012, 0.0], [0.0, -0.012, 0.0]];

    let dir_cp = TempDirGuard::new("oft-cp-cpu");
    let dir_cm = TempDirGuard::new("oft-cm-cpu");
    let res_cp = run_problem(
        &with_runtime_device(
            b4_spin_diode_oft_sweep_problem(1, fields_t.clone(), true),
            "cpu",
        ),
        0.0,
        dir_cp.path(),
    )
    .expect("B4 C=+1 RfFrequencySweep");
    let res_cm = run_problem(
        &with_runtime_device(
            b4_spin_diode_oft_sweep_problem(-1, fields_t.clone(), true),
            "cpu",
        ),
        0.0,
        dir_cm.path(),
    )
    .expect("B4 C=-1 RfFrequencySweep");
    assert_eq!(res_cp.status, RunStatus::Completed);
    assert_eq!(res_cm.status, RunStatus::Completed);

    let pts_cp = read_spin_diode_points(dir_cp.path());
    let pts_cm = read_spin_diode_points(dir_cm.path());
    assert_eq!(pts_cp.len(), 3);
    assert_eq!(pts_cm.len(), 3);

    // Verify all 4 lock-in observables + exact signed sensitivity S = V_rec / P_inc on every point.
    let expected_p_w = 10.0_f64.powf((-14.0 - 30.0) / 10.0);
    for (label, pts, expected_c) in [("C=+1", &pts_cp, 1), ("C=-1", &pts_cm, -1)] {
        for pt in pts {
            assert!(
                (pt.rf_power_w - expected_p_w).abs() / expected_p_w < 1.0e-12,
                "{label}: rf_power_w mismatch"
            );
            assert!(pt.spin_diode_rectified_voltage_v.is_finite());
            assert!(pt.spin_diode_in_phase_v.is_finite());
            assert!(pt.spin_diode_quadrature_v.is_finite());
            assert!(pt.lockin_weight_s > 0.0);
            let s_expected = pt.spin_diode_rectified_voltage_v / pt.rf_power_w;
            let s_err = (pt.spin_diode_sensitivity_v_per_w - s_expected).abs();
            assert!(
                s_err <= 1.0e-10 * s_expected.abs().max(1.0),
                "{label}: signed sensitivity mismatch: actual={} expected={s_expected}",
                pt.spin_diode_sensitivity_v_per_w
            );
            assert_eq!(
                pt.vortex_core_chirality,
                Some(expected_c),
                "{label}: vortex chirality must stay {expected_c} under RF drive"
            );
        }
    }

    // Chirality difference Delta V_chir(H_y) = V_rec(+1, H_y) - V_rec(-1, H_y) = 2 * V_OFT(H_y)
    let dv_0 = pts_cp[0].spin_diode_rectified_voltage_v - pts_cm[0].spin_diode_rectified_voltage_v;
    let dv_pos =
        pts_cp[1].spin_diode_rectified_voltage_v - pts_cm[1].spin_diode_rectified_voltage_v;
    let dv_neg =
        pts_cp[2].spin_diode_rectified_voltage_v - pts_cm[2].spin_diode_rectified_voltage_v;

    assert!(
        dv_pos.abs() > 1.0e-7,
        "Oersted chirality splitting |Delta V_chir(+12 mT)| must be resolvable: dv_pos={dv_pos:.3e} V"
    );
    assert!(
        dv_0.abs() < 0.15 * dv_pos.abs(),
        "OFT chirality splitting must vanish near H_y=0: |dv_0|={:.3e} vs |dv_pos|={:.3e} (dv_neg={dv_neg:.3e}, x0_cp={:?}, x0_cm={:?})",
        dv_0.abs(),
        dv_pos.abs(),
        pts_cp[0].vortex_core_x_m,
        pts_cm[0].vortex_core_x_m,
    );
    assert!(
        dv_pos * dv_neg < 0.0,
        "Delta V_chir(H_y) = 2 V_OFT(H_y) must be odd in H_y: dv(+12mT)={dv_pos:.3e}, dv(-12mT)={dv_neg:.3e}"
    );
    let mag_asym = (dv_pos.abs() - dv_neg.abs()).abs() / dv_pos.abs().max(dv_neg.abs());
    assert!(
        mag_asym < 0.25,
        "odd-field symmetry |Delta V(+H)| ~= |Delta V(-H)| violated: dv_pos={dv_pos:.3e} dv_neg={dv_neg:.3e} (dv_0={dv_0:.3e}, x1_cp={:?}, x2_cp={:?})",
        pts_cp[1].vortex_core_x_m,
        pts_cp[2].vortex_core_x_m,
    );

    // Ablation: disabling OerstedField (STT-only) must collapse |Delta V_chir(+12 mT)| while
    // keeping chirality-even V_STT nonzero.
    let dir_abl_cp = TempDirGuard::new("ablation-cp-cpu");
    let dir_abl_cm = TempDirGuard::new("ablation-cm-cpu");
    run_problem(
        &with_runtime_device(
            b4_spin_diode_oft_sweep_problem(1, vec![[0.0, 0.012, 0.0]], false),
            "cpu",
        ),
        0.0,
        dir_abl_cp.path(),
    )
    .expect("B4 STT-only ablation C=+1");
    run_problem(
        &with_runtime_device(
            b4_spin_diode_oft_sweep_problem(-1, vec![[0.0, 0.012, 0.0]], false),
            "cpu",
        ),
        0.0,
        dir_abl_cm.path(),
    )
    .expect("B4 STT-only ablation C=-1");
    let abl_cp = read_spin_diode_points(dir_abl_cp.path());
    let abl_cm = read_spin_diode_points(dir_abl_cm.path());
    let dv_stt_only =
        abl_cp[0].spin_diode_rectified_voltage_v - abl_cm[0].spin_diode_rectified_voltage_v;
    let v_stt_even =
        0.5 * (abl_cp[0].spin_diode_rectified_voltage_v + abl_cm[0].spin_diode_rectified_voltage_v);
    assert!(
        dv_stt_only.abs() < 0.15 * dv_pos.abs(),
        "disabling OerstedField must collapse chirality splitting: |dv_stt_only|={:.3e} vs |dv_full|={:.3e}",
        dv_stt_only.abs(),
        dv_pos.abs()
    );
    assert!(
        v_stt_even.abs() > 1.0e-7,
        "chirality-even STT rectification V_STT must remain active in Oersted-off ablation: v_stt={v_stt_even:.3e} V"
    );
}

#[cfg(feature = "cuda")]
mod cuda_b4_parity_tests {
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
    fn benchmark_b4_chirality_and_oft_strict_cuda_cpu_parity() {
        if !cuda_ready("benchmark_b4_chirality_and_oft_strict_cuda_cpu_parity") {
            return;
        }

        // 1. 3-step chirality write (+10 mA -> C = +1) CPU vs strict CUDA parity.
        let write_base = b4_chirality_write_problem(10.0e-3);
        let cpu_w_dir = TempDirGuard::new("b4-write-cpu");
        let gpu_w_dir = TempDirGuard::new("b4-write-gpu");
        let cpu_w = run_problem(&with_runtime_device(write_base.clone(), "cpu"), 1.15e-9, cpu_w_dir.path())
            .expect("B4 write CPU");
        let gpu_w = run_problem(&with_runtime_device(write_base, "cuda"), 1.15e-9, gpu_w_dir.path())
            .expect("B4 write strict CUDA");
        assert_eq!(cpu_w.status, RunStatus::Completed);
        assert_eq!(gpu_w.status, RunStatus::Completed);
        assert_strict_cuda_residency(gpu_w_dir.path(), "B4 3-step chirality write");

        let csv_c = CsvTable::read(&cpu_w_dir.path().join("scalars.csv"));
        let csv_g = CsvTable::read(&gpu_w_dir.path().join("scalars.csv"));
        let lc = csv_c.rows.len() - 1;
        let lg = csv_g.rows.len() - 1;
        assert_eq!(
            csv_g.col(lg, "vortex_core_chirality").round() as i32,
            1,
            "CUDA 3-step write must produce C = +1"
        );
        assert_eq!(
            csv_g.col(lg, "vortex_core_polarity").round() as i32,
            csv_c.col(lc, "vortex_core_polarity").round() as i32
        );
        let dx = (csv_g.col(lg, "vortex_core_x_m") - csv_c.col(lc, "vortex_core_x_m")).abs();
        let dy = (csv_g.col(lg, "vortex_core_y_m") - csv_c.col(lc, "vortex_core_y_m")).abs();
        assert!(
            dx < 1.0e-11 && dy < 1.0e-11,
            "B4 write final core position CPU/GPU mismatch: dx={dx:.3e} dy={dy:.3e}"
        );

        // 2. RfFrequencySweep lock-in + Delta V_chir(+12 mT) CPU vs strict CUDA parity.
        let mut cpu_vrec = [0.0_f64; 2];
        let mut gpu_vrec = [0.0_f64; 2];
        for (idx, chirality) in [1_i32, -1_i32].into_iter().enumerate() {
            let sweep_base =
                b4_spin_diode_oft_sweep_problem(chirality, vec![[0.0, 0.012, 0.0]], true);
            let c_dir = TempDirGuard::new("b4-oft-cpu");
            let g_dir = TempDirGuard::new("b4-oft-gpu");
            let c_res = run_problem(&with_runtime_device(sweep_base.clone(), "cpu"), 0.0, c_dir.path())
                .expect("B4 OFT CPU");
            let g_res = run_problem(&with_runtime_device(sweep_base, "cuda"), 0.0, g_dir.path())
                .expect("B4 OFT strict CUDA");
            assert_eq!(c_res.status, RunStatus::Completed);
            assert_eq!(g_res.status, RunStatus::Completed);
            assert_strict_cuda_residency(g_dir.path(), "B4 RfFrequencySweep OFT");

            let cp = &read_spin_diode_points(c_dir.path())[0];
            let gp = &read_spin_diode_points(g_dir.path())[0];
            for (name, c_val, g_val) in [
                ("V_rec", cp.spin_diode_rectified_voltage_v, gp.spin_diode_rectified_voltage_v),
                ("V_I", cp.spin_diode_in_phase_v, gp.spin_diode_in_phase_v),
                ("V_Q", cp.spin_diode_quadrature_v, gp.spin_diode_quadrature_v),
                ("S", cp.spin_diode_sensitivity_v_per_w, gp.spin_diode_sensitivity_v_per_w),
            ] {
                let rel = (g_val - c_val).abs() / c_val.abs().max(1.0e-12);
                assert!(
                    rel < 1.0e-5,
                    "B4 C={chirality} {name} CPU/GPU parity failed: cpu={c_val:.12e} gpu={g_val:.12e} rel={rel:.3e}"
                );
            }
            cpu_vrec[idx] = cp.spin_diode_rectified_voltage_v;
            gpu_vrec[idx] = gp.spin_diode_rectified_voltage_v;
        }
        let dv_cpu = cpu_vrec[0] - cpu_vrec[1];
        let dv_gpu = gpu_vrec[0] - gpu_vrec[1];
        let dv_rel = (dv_gpu - dv_cpu).abs() / dv_cpu.abs().max(1.0e-12);
        assert!(
            dv_rel < 1.0e-5,
            "B4 Delta V_chir(+12 mT) CPU/GPU parity failed: cpu={dv_cpu:.12e} gpu={dv_gpu:.12e} rel={dv_rel:.3e}"
        );
    }
}
