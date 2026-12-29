use std::collections::{BTreeMap, HashMap};
use std::f64::consts::PI;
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
            "fullmag-b3-{tag}-{}-{seq}",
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

    fn has_column(&self, name: &str) -> bool {
        self.columns.contains_key(name)
    }

    fn col(&self, row_idx: usize, name: &str) -> f64 {
        let idx = *self
            .columns
            .get(name)
            .unwrap_or_else(|| panic!("missing scalars.csv column '{name}'"));
        self.rows[row_idx][idx]
    }
}

/// Read an uncompressed little-endian `<f8` Zarr v2 array regardless of whether it is stored
/// as a single chunk (`0`, `0.0`, ...) or chunked along axis 0 (`{i}.0`, `{i}.0.0...`).
fn read_zarr_f64_array(array_dir: &Path) -> (Vec<usize>, Vec<f64>) {
    let zarray: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(array_dir.join(".zarray")).expect("read .zarray"),
    )
    .expect("parse .zarray");
    let shape: Vec<usize> = zarray["shape"]
        .as_array()
        .expect("zarray shape array")
        .iter()
        .map(|v| v.as_u64().expect("shape u64") as usize)
        .collect();
    let chunks: Vec<usize> = zarray["chunks"]
        .as_array()
        .expect("zarray chunks array")
        .iter()
        .map(|v| v.as_u64().expect("chunks u64") as usize)
        .collect();
    let total_elems: usize = shape.iter().product();
    let ndim = shape.len();
    assert!(ndim >= 1, "zarr array must have at least 1 dimension");

    let zero_key = vec!["0"; ndim].join(".");
    let single_path = array_dir.join(&zero_key);
    let mut out = Vec::with_capacity(total_elems);
    if chunks == shape && single_path.is_file() {
        let bytes = fs::read(&single_path).expect("read single zarr chunk");
        assert_eq!(
            bytes.len(),
            total_elems * 8,
            "unexpected byte count in {}",
            single_path.display()
        );
        for chunk in bytes.chunks_exact(8) {
            out.push(f64::from_le_bytes(chunk.try_into().unwrap()));
        }
        return (shape, out);
    }

    // Fallback: chunked along axis 0 with full trailing dimensions.
    let c0 = chunks[0].max(1);
    let num_chunks = shape[0].div_ceil(c0);
    let trailing_zeros = if ndim > 1 {
        format!(".{}", vec!["0"; ndim - 1].join("."))
    } else {
        String::new()
    };
    let trailing_elems: usize = shape[1..].iter().product();
    for ci in 0..num_chunks {
        let key = format!("{ci}{trailing_zeros}");
        let bytes = fs::read(array_dir.join(&key))
            .unwrap_or_else(|e| panic!("read zarr chunk {key}: {e}"));
        let rows_in_chunk = (shape[0] - ci * c0).min(c0);
        let elems = rows_in_chunk * trailing_elems;
        assert!(
            bytes.len() >= elems * 8,
            "zarr chunk {key} too short: {} < {}",
            bytes.len(),
            elems * 8
        );
        for chunk in bytes[..elems * 8].chunks_exact(8) {
            out.push(f64::from_le_bytes(chunk.try_into().unwrap()));
        }
    }
    assert_eq!(out.len(), total_elems);
    (shape, out)
}

/// Evaluate a Hann-windowed two-sided DFT of complex trajectory `z_n = x_n + i y_n` over
/// uniform cadence `dt_s`, returning `(peak_abs_freq_hz, peak_power, median_power)`.
fn complex_gyrotropic_spectrum_peak(x: &[f64], y: &[f64], dt_s: f64) -> (f64, f64, f64) {
    let n = x.len();
    assert!(n >= 16 && y.len() == n);
    let mx = x.iter().sum::<f64>() / (n as f64);
    let my = y.iter().sum::<f64>() / (n as f64);
    let mut zr = Vec::with_capacity(n);
    let mut zi = Vec::with_capacity(n);
    for i in 0..n {
        let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
        zr.push((x[i] - mx) * w);
        zi.push((y[i] - my) * w);
    }

    // 8x frequency oversampling in the physical sub-3 GHz band (skipping DC < 150 MHz).
    let df_hz = 1.0 / ((n as f64) * dt_s * 8.0);
    let f_min = 150.0e6_f64;
    let f_max = (0.5 / dt_s).min(3.5e9);
    let mut powers = Vec::new();
    let mut best_f = 0.0_f64;
    let mut best_p = -1.0_f64;
    for sign in [-1.0_f64, 1.0_f64] {
        let mut f = f_min;
        while f <= f_max {
            let omega = sign * 2.0 * PI * f;
            let mut re = 0.0_f64;
            let mut im = 0.0_f64;
            for (k, (&rk, &ik)) in zr.iter().zip(zi.iter()).enumerate() {
                let phase = -omega * (k as f64) * dt_s;
                let (s, c) = phase.sin_cos();
                re += rk * c - ik * s;
                im += rk * s + ik * c;
            }
            let p = re * re + im * im;
            powers.push(p);
            if p > best_p {
                best_p = p;
                best_f = f;
            }
            f += df_hz;
        }
    }
    powers.sort_by(|a, b| a.total_cmp(b));
    let median = powers[powers.len() / 2];
    (best_f, best_p, median)
}

/// Evaluate real Hann-windowed temporal DFT power integrated over `[f_lo_hz, f_hi_hz]`.
fn real_band_spectral_power(signal: &[f64], dt_s: f64, f_lo_hz: f64, f_hi_hz: f64) -> f64 {
    let n = signal.len();
    assert!(n >= 8);
    let mean = signal.iter().sum::<f64>() / (n as f64);
    let windowed: Vec<f64> = signal
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let w = 0.5 * (1.0 - (2.0 * PI * i as f64 / (n - 1) as f64).cos());
            (v - mean) * w
        })
        .collect();
    let df = 1.0 / ((n as f64) * dt_s);
    let mut total = 0.0_f64;
    for k in 1..=(n / 2) {
        let f = (k as f64) * df;
        if f < f_lo_hz || f > f_hi_hz {
            continue;
        }
        let mut re = 0.0_f64;
        let mut im = 0.0_f64;
        for (i, &val) in windowed.iter().enumerate() {
            let phi = -2.0 * PI * (k as f64) * (i as f64) / (n as f64);
            let (s, c) = phi.sin_cos();
            re += val * c;
            im += val * s;
        }
        total += (re * re + im * im) / ((n * n) as f64);
    }
    total
}

/// Build an INL VPW34-TJ8562 Benchmark B3 circular 3-layer MTJ vortex stack (`d = 120 nm`,
/// uniform `dx = dy = dz = 10 nm`, `nz_pl = 1, nz_rl = 1, nz_fl = 2`, 3D multilayer demag,
/// zero `FrozenSpins` for bit-identical CPU + device-resident CUDA execution).
fn b3_vortex_stack_base(
    offset_x_m: f64,
    torkance_dl_a1: f64,
    circuit: ExternalCircuitIR,
    enable_oersted: bool,
) -> ProblemIR {
    let dx = 10.0e-9;
    let dz = 10.0e-9;
    let radius = 60.0e-9; // d = 120 nm
    let ru_gap = 1.0e-9;
    let mgo_gap = 1.0e-9;
    let t_pl = dz;
    let t_rl = dz;
    let t_fl = 2.0 * dz; // L = 20 nm (beta = L/R = 1/3)

    let z_pl = 0.5 * t_pl;
    let z_rl = t_pl + ru_gap + 0.5 * t_rl;
    let z_fl = t_pl + ru_gap + t_rl + mgo_gap + 0.5 * t_fl;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "inl_vpw34_b3_modes_fft".to_string();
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
            saturation_magnetisation: 1.15e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.05,
            ..Default::default()
        },
        MaterialIR {
            name: "FL_Vortex".to_string(),
            saturation_magnetisation: 600.0e3,
            exchange_stiffness: 13.0e-12,
            damping: 0.015,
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
        texture_transform: TextureTransform3DIR {
            translation: [offset_x_m, 0.0, 0.0],
            ..TextureTransform3DIR::default()
        },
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
            material: "FL_Vortex".to_string(),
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
    if enable_oersted {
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
            j1: -0.70e-3,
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
        j_eb: 1.0e-3,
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
        ra_p: Some(8.0e-12),
        tmr_0: Some(1.60),
        g_p: None,
        g_ap: None,
        v_half: Some(0.55),
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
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
        conductivity_s_per_m: Some(1.6e6),
        coupling: TransportCouplingIR::default(),
        time_envelope: None,
        definition: None,
    }];
    if torkance_dl_a1 != 0.0 {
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

fn four_terminal_zero_bias_circuit() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_4t".to_string(),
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
    }
}

fn b3_gyrotropic_ringdown_problem(dt_s: f64, sample_period_s: f64) -> ProblemIR {
    let mut ir = b3_vortex_stack_base(18.0e-9, 0.0, four_terminal_zero_bias_circuit(), false);
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: GAMMA_LLG,
            integrator: "heun".to_string(),
            fixed_timestep: Some(dt_s),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![
                OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: sample_period_s,
                },
                OutputIR::Scalar {
                    name: "mtj_resistance".to_string(),
                    every_seconds: sample_period_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: sample_period_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: sample_period_s,
                },
            ],
        },
        mechanics: None,
    };
    ir
}

#[test]
fn benchmark_b3_gyrotropic_ringdown_and_online_vortex_observables() {
    let dt_s = 7.5e-13;
    let sample_period_s = 20.0e-12;
    let until_s = 2.4e-9;

    let ir = with_runtime_device(b3_gyrotropic_ringdown_problem(dt_s, sample_period_s), "cpu");
    let dir = TempDirGuard::new("gyro-ringdown-cpu");
    let res = run_problem(&ir, until_s, dir.path()).expect("B3 gyrotropic ringdown CPU run");
    assert_eq!(res.status, RunStatus::Completed);

    // 1. Verify metadata.json exposes additive mtj_observables block.
    let meta: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir.path().join("metadata.json")).expect("read metadata.json"),
    )
    .expect("parse metadata.json");
    assert!(
        meta.get("mtj_observables").is_some_and(|v| v.is_object()),
        "metadata.json must carry additive mtj_observables metadata: {meta}"
    );

    // 2. Verify scalars.csv carries all 7 MTJ electrical + 6 vortex columns.
    let csv = CsvTable::read(&dir.path().join("scalars.csv"));
    for col in [
        "time",
        "mtj_resistance_ohm",
        "mtj_conductance_s",
        "mtj_voltage_v",
        "mtj_current_a",
        "mtj_tmr",
        "mtj_joule_power_w",
        "mtj_breakdown_ratio",
        "vortex_core_x_m",
        "vortex_core_y_m",
        "vortex_core_polarity",
        "vortex_core_chirality",
        "vortex_core_radius_m",
        "vortex_core_local_energy_j",
    ] {
        assert!(
            csv.has_column(col),
            "B3 scalars.csv missing expected column '{col}'"
        );
    }
    assert!(
        csv.rows.len() >= 100,
        "expected >=100 scalar samples over 2.4 ns, got {}",
        csv.rows.len()
    );

    let mut xs = Vec::with_capacity(csv.rows.len());
    let mut ys = Vec::with_capacity(csv.rows.len());
    let mut rs = Vec::with_capacity(csv.rows.len());
    for i in 0..csv.rows.len() {
        let pol = csv.col(i, "vortex_core_polarity").round() as i32;
        let chir = csv.col(i, "vortex_core_chirality").round() as i32;
        let x = csv.col(i, "vortex_core_x_m");
        let y = csv.col(i, "vortex_core_y_m");
        let r_core = csv.col(i, "vortex_core_radius_m");
        let e_core = csv.col(i, "vortex_core_local_energy_j");
        let r_mtj = csv.col(i, "mtj_resistance_ohm");
        assert_eq!(pol, 1, "vortex polarity drifted at row {i}: {pol}");
        assert_eq!(chir, 1, "vortex chirality drifted at row {i}: {chir}");
        assert!(x.is_finite() && y.is_finite(), "non-finite core pos at row {i}");
        assert!(
            r_core.is_finite() && r_core > 3.0e-9 && r_core < 42.0e-9,
            "vortex_core_radius_m out of physical range at row {i}: {r_core:.3e} m"
        );
        assert!(
            e_core.is_finite() && e_core.abs() > 1.0e-22,
            "vortex_core_local_energy_j must be finite and nonzero at row {i}: {e_core:.3e} J"
        );
        assert!(
            r_mtj.is_finite() && r_mtj > 500.0 && r_mtj < 2500.0,
            "mtj_resistance_ohm out of physical range at row {i}: {r_mtj:.2} Ohm"
        );
        xs.push(x);
        ys.push(y);
        rs.push(r_mtj);
    }

    // 3. Verify 2D gyrotropic orbit, damping decay, resistance modulation, and sub-thin-disk f_G.
    assert!(
        xs[0] > 8.0e-9,
        "initial core should start displaced along +x, got x[0]={:.3e} m",
        xs[0]
    );
    let max_abs_y = ys.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    assert!(
        max_abs_y > 3.0e-9,
        "gyrotropic orbit must develop transverse y motion, got max|y|={max_abs_y:.3e} m"
    );

    let quarter = xs.len() / 4;
    let rms_early = (xs[..quarter]
        .iter()
        .zip(&ys[..quarter])
        .map(|(x, y)| x * x + y * y)
        .sum::<f64>()
        / quarter as f64)
        .sqrt();
    let rms_late = (xs[xs.len() - quarter..]
        .iter()
        .zip(&ys[ys.len() - quarter..])
        .map(|(x, y)| x * x + y * y)
        .sum::<f64>()
        / quarter as f64)
        .sqrt();
    assert!(
        rms_late < rms_early,
        "damped gyrotropic orbit radius must decay: rms_early={rms_early:.3e} m, rms_late={rms_late:.3e} m"
    );

    let r_min = rs.iter().copied().fold(f64::INFINITY, f64::min);
    let r_max = rs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(
        r_max - r_min > 0.5,
        "gyrotropic core motion must modulate mtj_resistance_ohm: span={:.3} Ohm",
        r_max - r_min
    );

    // Guslienko thin-disk asymptote f0_thin = (5/(9*pi)) * (gamma*Ms/(2*pi)) * (L/R) = 1.244 GHz.
    let beta = 20.0e-9 / 60.0e-9;
    let f0_thin_hz = (5.0 / (9.0 * PI)) * (GAMMA_LLG * 600.0e3 / (2.0 * PI)) * beta;
    let dt_actual = csv.col(1, "time") - csv.col(0, "time");
    let (f_peak_hz, peak_p, median_p) = complex_gyrotropic_spectrum_peak(&xs, &ys, dt_actual);
    assert!(
        f_peak_hz >= 200.0e6 && f_peak_hz < f0_thin_hz,
        "gyrotropic f_G={:.3} GHz must lie strictly below thin-disk asymptote f0_thin={:.3} GHz",
        f_peak_hz * 1.0e-9,
        f0_thin_hz * 1.0e-9
    );
    assert!(
        peak_p > 5.0 * median_p,
        "gyrotropic spectral peak SNR too low: peak={peak_p:.3e}, median={median_p:.3e}"
    );
}

#[test]
fn benchmark_b3_ghz_pulse_and_spatial_fft_mode_map() {
    // Part A: Broadband 40 ps field-line pulse exciting GHz spin-wave modes on centered vortex.
    let mut pulse_circuit = four_terminal_zero_bias_circuit();
    pulse_circuit.id = "circ_2t_pulse".to_string();
    pulse_circuit.topology = ExternalCircuitTopologyIR::TwoTerminalWithFieldLine;
    pulse_circuit.r_series = 5.0;
    pulse_circuit.field_line_drive = Some(serde_json::json!({
        "kind": "analytic_strip",
        "width_m": 200.0e-9,
        "height_m": 60.0e-9,
        "direction": [1.0, 0.0, 0.0],
        "current_a": 10.0e-3,
        "time_envelope": {
            "kind": "pulse",
            "amplitude": 1.0,
            "t_on_s": 0.0,
            "t_off_s": 40.0e-12
        }
    }));
    let mut pulse_ir = b3_vortex_stack_base(0.0, 0.0, pulse_circuit, true);
    pulse_ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: GAMMA_LLG,
            integrator: "heun".to_string(),
            fixed_timestep: Some(7.5e-13),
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
                    every_seconds: 10.0e-12,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: 10.0e-12,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: 10.0e-12,
                },
            ],
        },
        mechanics: None,
    };
    let pulse_ir = with_runtime_device(pulse_ir, "cpu");
    let pulse_dir = TempDirGuard::new("ghz-pulse-cpu");
    let pulse_res = run_problem(&pulse_ir, 1.2e-9, pulse_dir.path())
        .expect("B3 broadband GHz pulse CPU run");
    assert_eq!(pulse_res.status, RunStatus::Completed);

    let pulse_csv = CsvTable::read(&pulse_dir.path().join("scalars.csv"));
    let post_pulse_r: Vec<f64> = (0..pulse_csv.rows.len())
        .filter(|&i| pulse_csv.col(i, "time") >= 50.0e-12)
        .map(|i| {
            assert_eq!(
                pulse_csv.col(i, "vortex_core_polarity").round() as i32,
                1,
                "pulse must not expel vortex core"
            );
            pulse_csv.col(i, "mtj_resistance_ohm")
        })
        .collect();
    assert!(post_pulse_r.len() >= 80);
    let r_span = post_pulse_r.iter().copied().fold(f64::NEG_INFINITY, f64::max)
        - post_pulse_r.iter().copied().fold(f64::INFINITY, f64::min);
    assert!(
        r_span > 0.2,
        "40 ps field-line pulse must excite measurable resistance ringdown, span={r_span:.4} Ohm"
    );
    let ghz_power = real_band_spectral_power(&post_pulse_r, 10.0e-12, 2.0e9, 20.0e9);
    assert!(
        ghz_power.is_finite() && ghz_power > 1.0e-6,
        "broadband pulse must populate GHz spin-wave band [2, 20] GHz, power={ghz_power:.3e}"
    );

    // Part B: RfFrequencySweep with record_spatial_fft_snapshots=true at 6.0 GHz +
    // exact 2D pixelwise Hann-windowed temporal DFT mode map verification (1040 §2.4).
    let rf_circuit = ExternalCircuitIR {
        id: "circ_rectenna_fft".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::SeriesRectenna,
        tunnel_barrier_id: "mgo_barrier".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 15.0,
        r_shunt: Some(1200.0),
        c_pad: 20.0e-15,
        l_field_line: 0.35e-9,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 0.0,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: Some(-10.0),
        rf_frequency_hz: Some(6.0e9),
        rf_phase_rad: 0.0,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 60.0e-9,
            "direction": [1.0, 0.0, 0.0]
        })),
        enabled: true,
    };
    let mut fft_ir = b3_vortex_stack_base(0.0, 2.95e-5, rf_circuit, true);
    fft_ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(5.0e-13),
    );
    fft_ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_snapshots_per_cycle".to_string(),
        serde_json::json!(8usize),
    );
    fft_ir.study = StudyIR::RfFrequencySweep {
        schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
        frequencies_hz: vec![6.0e9],
        rf_power_dbm: RfPowerSpecIR::Scalar(-10.0),
        circuit_id: Some("circ_rectenna_fft".to_string()),
        field_vector_t: Some([0.0, 0.0, 0.0]),
        field_schedule_t: None,
        dc_bias_current: 0.0,
        transient_cycles: 2,
        average_cycles: 4,
        lockin_demodulation: true,
        record_spatial_fft_snapshots: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    let fft_ir = with_runtime_device(fft_ir, "cpu");
    let fft_dir = TempDirGuard::new("spatial-fft-cpu");
    let fft_res = run_problem(&fft_ir, 0.0, fft_dir.path())
        .expect("B3 RfFrequencySweep spatial FFT snapshots CPU run");
    assert_eq!(fft_res.status, RunStatus::Completed);

    let manifest: MtjSweepManifestV1 = serde_json::from_str(
        &fs::read_to_string(fft_dir.path().join("mtj_sweep_manifest.v1.json"))
            .expect("read mtj_sweep_manifest.v1.json"),
    )
    .expect("parse mtj_sweep_manifest.v1.json");
    assert_eq!(manifest.schema_version, "mtj_sweep_manifest.v1");
    assert_eq!(manifest.point_count, 1);

    let pts: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(fft_dir.path().join("spin_diode_sweep_points.json"))
            .expect("read spin_diode_sweep_points.json"),
    )
    .expect("parse spin_diode_sweep_points.json");
    assert_eq!(pts.len(), 1);
    let snap_group = pts[0]
        .snapshot_zarr_group
        .as_deref()
        .expect("record_spatial_fft_snapshots=true must record snapshot_zarr_group");

    let snap_root = fft_dir.path().join("spin_diode_sweep.zarr").join(snap_group);
    let (ts_shape, timestamps_s) = read_zarr_f64_array(&snap_root.join("timestamps_s"));
    let (m_shape, m_data) = read_zarr_f64_array(&snap_root.join("m"));
    let n_t = ts_shape[0];
    assert!(n_t >= 16, "expected >=16 spatial FFT frames, got {n_t}");
    assert_eq!(m_shape[0], n_t);

    // Uniform timestamp cadence jitter < 1e-12 s (1040 §2.4).
    let dts: Vec<f64> = timestamps_s.windows(2).map(|w| w[1] - w[0]).collect();
    let dt_mean = dts.iter().sum::<f64>() / dts.len() as f64;
    let dt_target = 1.0 / (6.0e9 * 8.0);
    assert!(
        (dt_mean - dt_target).abs() / dt_target < 0.05,
        "snapshot cadence dt_mean={dt_mean:.3e} s disagrees with T/8={dt_target:.3e} s"
    );
    let max_jitter = dts
        .iter()
        .map(|&d| (d - dt_mean).abs())
        .fold(0.0_f64, f64::max);
    assert!(
        max_jitter < 1.0e-12,
        "spatial FFT snapshot cadence jitter {max_jitter:.3e} s exceeds 1 ps tolerance"
    );

    // Extract free layer (last 2 * 12 * 12 = 288 cells of the 4 * 12 * 12 = 576 multilayer stack).
    let stride_per_frame = m_data.len() / n_t;
    let nx = 12usize;
    let ny = 12usize;
    let fl_plane_cells = nx * ny;
    let fl_cell_offset = (stride_per_frame / 3) - 2 * fl_plane_cells;
    let f_drive = 6.0e9_f64;

    let mut amp_map = vec![0.0_f64; fl_plane_cells];
    let mut active_amps = Vec::new();
    let mut phases = Vec::new();
    let radius = 60.0e-9_f64;
    let dx = 10.0e-9_f64;
    for iy in 0..ny {
        let y = -radius + (iy as f64 + 0.5) * dx;
        for ix in 0..nx {
            let x = -radius + (ix as f64 + 0.5) * dx;
            let active = x * x + y * y <= radius * radius + 1.0e-24;
            let cell = ix + nx * iy;
            let mut series = Vec::with_capacity(n_t);
            for it in 0..n_t {
                let frame_base = it * stride_per_frame;
                // Average m_z over both z planes of the 20 nm free layer.
                let mz0 = m_data[frame_base + (fl_cell_offset + cell) * 3 + 2];
                let mz1 = m_data[frame_base + (fl_cell_offset + fl_plane_cells + cell) * 3 + 2];
                series.push(0.5 * (mz0 + mz1));
            }
            let mean_mz = series.iter().sum::<f64>() / (n_t as f64);
            let mut re = 0.0_f64;
            let mut im = 0.0_f64;
            for (it, &val) in series.iter().enumerate() {
                let w = 0.5 * (1.0 - (2.0 * PI * it as f64 / (n_t - 1) as f64).cos());
                let phi = -2.0 * PI * f_drive * (timestamps_s[it] - timestamps_s[0]);
                let (s, c) = phi.sin_cos();
                let dm = (val - mean_mz) * w;
                re += dm * c;
                im += dm * s;
            }
            let amp = (re * re + im * im).sqrt() / (n_t as f64);
            amp_map[cell] = amp;
            if active {
                active_amps.push(amp);
                phases.push(im.atan2(re));
            } else {
                assert!(
                    amp < 1.0e-15,
                    "inactive corner cell ({ix},{iy}) must have zero FFT amplitude, got {amp:.3e}"
                );
            }
        }
    }
    let max_amp = active_amps.iter().copied().fold(0.0_f64, f64::max);
    let mean_amp = active_amps.iter().sum::<f64>() / active_amps.len() as f64;
    assert!(
        max_amp.is_finite() && max_amp > 1.0e-6,
        "2D spatial FFT mode amplitude at 6 GHz must be nonzero: max_amp={max_amp:.3e}"
    );
    assert!(
        max_amp > 1.15 * mean_amp,
        "2D spatial FFT mode map must exhibit spatial structure: max={max_amp:.3e} mean={mean_amp:.3e}"
    );
    assert!(
        phases.iter().all(|p| p.is_finite() && *p >= -PI - 1e-12 && *p <= PI + 1e-12),
        "all 2D spatial FFT phases must lie in [-pi, pi]"
    );
}

#[cfg(feature = "cuda")]
mod cuda_b3_parity_tests {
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
    fn benchmark_b3_modes_and_vortex_strict_cuda_cpu_parity() {
        if !cuda_ready("benchmark_b3_modes_and_vortex_strict_cuda_cpu_parity") {
            return;
        }
        let base = b3_gyrotropic_ringdown_problem(7.5e-13, 40.0e-12);
        let until_s = 0.8e-9;

        let cpu_dir = TempDirGuard::new("b3-cuda-parity-cpu");
        let gpu_dir = TempDirGuard::new("b3-cuda-parity-gpu");

        let cpu_res = run_problem(&with_runtime_device(base.clone(), "cpu"), until_s, cpu_dir.path())
            .expect("B3 CPU reference ringdown");
        let gpu_res = run_problem(&with_runtime_device(base, "cuda"), until_s, gpu_dir.path())
            .expect("B3 strict CUDA ringdown");
        assert_eq!(cpu_res.status, RunStatus::Completed);
        assert_eq!(gpu_res.status, RunStatus::Completed);
        assert_strict_cuda_residency(gpu_dir.path(), "B3 gyrotropic ringdown");

        let cpu_csv = CsvTable::read(&cpu_dir.path().join("scalars.csv"));
        let gpu_csv = CsvTable::read(&gpu_dir.path().join("scalars.csv"));
        assert_eq!(cpu_csv.rows.len(), gpu_csv.rows.len());
        assert!(cpu_csv.rows.len() >= 15);

        for i in 0..cpu_csv.rows.len() {
            assert_eq!(
                gpu_csv.col(i, "vortex_core_polarity").round() as i32,
                cpu_csv.col(i, "vortex_core_polarity").round() as i32,
                "row {i} polarity mismatch"
            );
            assert_eq!(
                gpu_csv.col(i, "vortex_core_chirality").round() as i32,
                cpu_csv.col(i, "vortex_core_chirality").round() as i32,
                "row {i} chirality mismatch"
            );
            let dx = (gpu_csv.col(i, "vortex_core_x_m") - cpu_csv.col(i, "vortex_core_x_m")).abs();
            let dy = (gpu_csv.col(i, "vortex_core_y_m") - cpu_csv.col(i, "vortex_core_y_m")).abs();
            let dr = (gpu_csv.col(i, "vortex_core_radius_m")
                - cpu_csv.col(i, "vortex_core_radius_m"))
            .abs();
            assert!(
                dx < 1.0e-11 && dy < 1.0e-11 && dr < 1.0e-11,
                "row {i} vortex core geometry CPU/GPU mismatch: dx={dx:.3e} dy={dy:.3e} dr={dr:.3e}"
            );
            let ec = cpu_csv.col(i, "vortex_core_local_energy_j");
            let eg = gpu_csv.col(i, "vortex_core_local_energy_j");
            let e_rel = (eg - ec).abs() / ec.abs().max(1.0e-24);
            assert!(
                e_rel < 1.0e-6,
                "row {i} vortex_core_local_energy_j CPU/GPU mismatch: cpu={ec:.12e} gpu={eg:.12e} rel={e_rel:.3e}"
            );
            let rc = cpu_csv.col(i, "mtj_resistance_ohm");
            let rg = gpu_csv.col(i, "mtj_resistance_ohm");
            let r_rel = (rg - rc).abs() / rc.abs().max(1.0e-12);
            assert!(
                r_rel < 1.0e-6,
                "row {i} mtj_resistance_ohm CPU/GPU mismatch: cpu={rc:.12} gpu={rg:.12} rel={r_rel:.3e}"
            );
        }
    }
}
