use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use fullmag_ir::{
    AxialCapSelectorIR, BackendPlanIR, BackendTarget, BoxFaceSelectorIR,
    CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR, CouplingKindIR,
    CouplingParametersIR, DiscretizationHintsIR, DynamicsIR, EnergyTermIR, ExchangeBiasAfModelIR,
    ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, FdmDemagHintsIR, FdmGridHintsIR,
    FdmHintsIR, GeometryEntryIR, GeometryIR, InitialMagnetizationIR, InterfacialAnisotropyIR,
    MagnetIR, MaterialFieldAssetIR, MaterialFieldLocationIR, MaterialFieldProvenanceIR,
    MaterialIR, MaterialParameterAssignmentIR, MaterialParameterFieldIR, MaterialParameterNameIR,
    OutputIR, ProblemIR, RegionConflictPolicyIR, RegionIR, RelaxationAlgorithmIR, RelaxStopIR,
    RequestedFemDemagIR, SamplingIR, StudyIR, SurfaceSelectorIR,
};
use fullmag_plan::plan;
use fullmag_runner::{is_native_fdm_cuda_available, run_problem, RunResult, RunStatus};

const K_BOLTZMANN: f64 = 1.380649e-23;
const MU0: f64 = 4.0 * std::f64::consts::PI * 1.0e-7;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("fullmag-{tag}-{}-{unique}", std::process::id()));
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

fn cuda_ready(test_name: &str) -> bool {
    if is_native_fdm_cuda_available() {
        return true;
    }
    if std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() == Ok("1") {
        panic!("{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but native CUDA FDM backend is unavailable");
    }
    eprintln!("skipping {test_name}: native CUDA FDM backend is unavailable");
    false
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn with_runtime_device(mut ir: ProblemIR, device: &str) -> ProblemIR {
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({
            "device": device,
            "device_index": if device == "cuda" || device == "gpu" {
                serde_json::json!(0)
            } else {
                serde_json::Value::Null
            },
        }),
    );
    ir
}

fn read_metadata_json(dir: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir.join("metadata.json")).expect("read metadata.json");
    serde_json::from_str(&raw).expect("parse metadata.json")
}

fn half_split_ms_alpha_bundle(
    owner_object: &str,
    nx: usize,
    ny: usize,
    ms_a: f64,
    alpha_a: f64,
    ms_b: f64,
    alpha_b: f64,
) -> (Vec<MaterialFieldAssetIR>, Vec<MaterialParameterAssignmentIR>) {
    let cell_count = nx * ny;
    let mut ms_values = Vec::with_capacity(cell_count);
    let mut alpha_values = Vec::with_capacity(cell_count);
    for idx in 0..cell_count {
        if idx < cell_count / 2 {
            ms_values.push(ms_a);
            alpha_values.push(alpha_a);
        } else {
            ms_values.push(ms_b);
            alpha_values.push(alpha_b);
        }
    }

    let make_asset = |suffix: &str, param: MaterialParameterNameIR, unit: &str, values: Vec<f64>| {
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = values.iter().sum::<f64>() / (values.len() as f64);
        MaterialFieldAssetIR {
            asset_id: format!("{owner_object}_{suffix}_asset"),
            artifact_path: None,
            parameter: param,
            owner_object_id: owner_object.to_string(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: MaterialFieldLocationIR::Cell,
            component_count: 1,
            unit: unit.to_string(),
            values,
            min,
            max,
            mean,
            provenance: MaterialFieldProvenanceIR::default(),
        }
    };

    let assets = vec![
        make_asset("ms", MaterialParameterNameIR::Ms, "A/m", ms_values),
        make_asset("alpha", MaterialParameterNameIR::Alpha, "1", alpha_values),
    ];
    let assignments = vec![
        (format!("{owner_object}_ms"), MaterialParameterNameIR::Ms, "A/m"),
        (
            format!("{owner_object}_alpha"),
            MaterialParameterNameIR::Alpha,
            "1",
        ),
    ]
    .into_iter()
    .zip(assets.iter().map(|a| a.asset_id.clone()))
    .map(|((assignment_id, parameter, unit), asset_id)| MaterialParameterAssignmentIR {
        assignment_id,
        owner_object: owner_object.to_string(),
        region_id: None,
        parameter,
        priority: 10,
        conflict_policy: RegionConflictPolicyIR::HigherPriorityWins,
        value: MaterialParameterFieldIR::Sampled {
            asset_id,
            component_count: 1,
            location: MaterialFieldLocationIR::Cell,
            unit: unit.to_string(),
        },
    })
    .collect();

    (assets, assignments)
}

fn multilayer_thermal_base_ir(
    nx: usize,
    ny: usize,
    dx: f64,
    dy: f64,
    dz0: f64,
    dz1: f64,
    with_demag: bool,
    with_mtj_interfaces: bool,
    dt_s: f64,
    temperature: Option<f64>,
    seed: Option<u64>,
) -> ProblemIR {
    let lx = nx as f64 * dx;
    let ly = ny as f64 * dy;
    let z0_center = 0.5 * dz0;
    let barrier_gap = 1.5e-9;
    let z1_center = dz0 + barrier_gap + 0.5 * dz1;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_3b_multilayer_thermal".to_string();
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [lx, ly, dz0],
                }),
                by: [0.0, 0.0, z0_center],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [lx, ly, dz1],
                }),
                by: [0.0, 0.0, z1_center],
            },
        ],
    };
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
    ir.materials = vec![
        MaterialIR {
            name: "CoFe30".to_string(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 18.0e-12,
            damping: 0.02,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB".to_string(),
            saturation_magnetisation: 8.0e5,
            exchange_stiffness: 15.0e-12,
            damping: 0.04,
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
                value: if with_mtj_interfaces {
                    normalize3([0.6, 0.8, 0.1])
                } else {
                    [0.0, 0.0, 1.0]
                },
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: if with_mtj_interfaces {
                    normalize3([-0.3, -0.7, 0.6])
                } else {
                    [0.0, 0.0, 1.0]
                },
            }),
            absorbing_boundary: None,
        },
    ];
    let mut energy_terms = Vec::new();
    if with_mtj_interfaces {
        energy_terms.push(EnergyTermIR::Exchange);
        energy_terms.push(EnergyTermIR::Zeeman {
            b: [0.02, -0.03, 0.015],
        });
    } else {
        energy_terms.push(EnergyTermIR::Zeeman {
            b: [0.0, 0.0, 1.0e-6],
        });
    }
    if with_demag {
        energy_terms.push(EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        });
    }
    if let Some(temp) = temperature {
        energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ir.energy_terms = energy_terms;
    ir.temperature = temperature;
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    let equal_dz = (dz0 - dz1).abs() <= 1.0e-15;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx, dy, dz0],
            default_cell: Some([dx, dy, dz0]),
            per_magnet: if equal_dz {
                None
            } else {
                Some(BTreeMap::from([
                    (
                        "pl".to_string(),
                        FdmGridHintsIR { cell: [dx, dy, dz0] },
                    ),
                    (
                        "rl".to_string(),
                        FdmGridHintsIR { cell: [dx, dy, dz1] },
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
    if with_mtj_interfaces {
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
                j2: Some(-0.08e-3),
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
            k_rot: 0.12e-3,
            direction: [0.0, 1.0, 0.0],
            af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
            af_thickness_m: None,
            af_anisotropy_j_per_m3: None,
            af_grain_size_m: None,
            af_seed: None,
            enabled: true,
        }];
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
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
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
    ir
}

fn max_abs_diff(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .flat_map(|(u, v)| [(u[0] - v[0]).abs(), (u[1] - v[1]).abs(), (u[2] - v[2]).abs()])
        .fold(0.0_f64, f64::max)
}

fn l1_diff(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(u, v)| (u[0] - v[0]).abs() + (u[1] - v[1]).abs() + (u[2] - v[2]).abs())
        .sum()
}

fn assert_unit_norm_and_finite_steps(label: &str, res: &RunResult) {
    assert_eq!(res.status, RunStatus::Completed, "{label}: expected Completed");
    assert!(
        !res.steps.is_empty(),
        "{label}: expected recorded step statistics"
    );
    for step in &res.steps {
        assert!(step.e_total.is_finite(), "{label}: non-finite e_total");
        assert!(step.mx.is_finite() && step.my.is_finite() && step.mz.is_finite());
    }
    for (idx, v) in res.final_magnetization.iter().enumerate() {
        let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        assert!(
            (norm - 1.0).abs() < 1.0e-12,
            "{label}: cell {idx} unit norm defect {}",
            (norm - 1.0).abs()
        );
    }
}

#[test]
fn m3_3b_multilayer_thermal_preserves_stream_between_runs() {
    // Binary dt avoids an extra fractional step at the split.
    let dt = 2.0_f64.powi(-47);
    let tmp = TempDirGuard::new("m33b-continuation");
    for device in ["cpu", "cuda"] {
        if device == "cuda" && !cuda_ready("multilayer thermal continuation") {
            continue;
        }
        for fixed in [Some(424242_u64), None] {
            let ir = with_runtime_device(multilayer_thermal_base_ir(
                8, 8, 5e-9, 5e-9, 2e-9, 6e-9, false, true, dt, Some(300.0), fixed,
            ), device);
            let mut initial = plan(&ir).unwrap();
            let BackendPlanIR::FdmMultilayer(ml) = &mut initial.backend_plan else {
                panic!("expected multilayer MTJ")
            };
            let seed = fixed.unwrap_or(56789);
            let stream = |next_interval| Some(fullmag_ir::ThermalStreamState {
                resolved_seed: seed, next_interval,
            });
            let config = ml.thermal_seed_config.as_mut().unwrap();
            if fixed.is_none() {
                config.policy = fullmag_ir::SeedPolicy::SystemEntropy;
                config.seed = None;
            }
            config.runtime_stream = stream(17);
            let run = |label: &str, plan: &fullmag_ir::ExecutionPlanIR, n: u64, next: u64| {
                let dir = tmp.path().join(format!("{device}-{seed}-{label}"));
                fs::create_dir_all(&dir).unwrap();
                let result = fullmag_runner::run_planned_problem_with_callback(
                    &ir, plan, n as f64 * dt, &dir, 3, |_| fullmag_runner::StepAction::Continue,
                ).unwrap();
                assert_eq!(result.status, RunStatus::Completed);
                let metadata = read_metadata_json(&dir);
                let thermal = &metadata["execution_provenance"]["thermal"];
                assert_eq!(thermal["resolved_seed"], seed);
                assert_eq!(thermal["accepted_interval_index"], next);
                result.final_magnetization
            };
            let reference = run("whole", &initial, 5, 22);
            let first = run("first", &initial, 2, 19);
            let BackendPlanIR::FdmMultilayer(ml) = &mut initial.backend_plan else { unreachable!() };
            let mut offset = 0;
            for layer in &mut ml.layers {
                let end = offset + layer.initial_magnetization.len();
                layer.initial_magnetization.copy_from_slice(&first[offset..end]);
                offset = end;
            }
            assert_eq!(offset, first.len());
            ml.thermal_seed_config.as_mut().unwrap().runtime_stream = stream(19);
            let actual = run("tail", &initial, 3, 22);
            let error = max_abs_diff(&reference, &actual);
            println!("multilayer thermal continuation {device} seed={seed} max_abs={error:e}");
            assert!(error < 1e-12, "{device}: divergent thermal trajectory, max_abs={error:e}");
        }
    }
}

#[test]
fn m3_3b_multilayer_mtj_variable_dz_cpu_gpu_replay_provenance_and_zero_transfers() {
    if !cuda_ready("m3_3b_multilayer_mtj_variable_dz_cpu_gpu_replay_provenance_and_zero_transfers") {
        return;
    }

    let tmp = TempDirGuard::new("m33b-replay");
    let nx = 8;
    let ny = 8;
    let dx = 5.0e-9;
    let dy = 5.0e-9;
    let dz0 = 2.0e-9;
    let dz1 = 6.0e-9;
    let dt_s = 1.0e-14;
    let until_s = 5.0e-14;

    let (assets, assignments) =
        half_split_ms_alpha_bundle("pl", nx, ny, 6.0e5, 0.02, 1.1e6, 0.05);

    let mut base_s1 = multilayer_thermal_base_ir(
        nx,
        ny,
        dx,
        dy,
        dz0,
        dz1,
        false,
        true,
        dt_s,
        Some(300.0),
        Some(424242),
    );
    base_s1.material_field_assets = assets.clone();
    base_s1.material_parameter_fields = assignments.clone();

    let mut base_s2 = base_s1.clone();
    base_s2.energy_terms.iter_mut().for_each(|term| {
        if let EnergyTermIR::ThermalNoise { seed, .. } = term {
            *seed = Some(999999);
        }
    });

    let mut base_t0 = multilayer_thermal_base_ir(
        nx, ny, dx, dy, dz0, dz1, false, true, dt_s, None, None,
    );
    base_t0.material_field_assets = assets;
    base_t0.material_parameter_fields = assignments;

    let mut base_entropy = base_s1.clone();
    base_entropy.energy_terms.iter_mut().for_each(|term| {
        if let EnergyTermIR::ThermalNoise { seed, .. } = term {
            *seed = None;
        }
    });

    // Verify planner sets temperature & thermal_seed_config cleanly on FdmMultilayerPlanIR.
    let planned_gpu = plan(&with_runtime_device(base_s1.clone(), "cuda"))
        .expect("multilayer MTJ thermal CUDA plan must succeed");
    let BackendPlanIR::FdmMultilayer(ref ml_plan) = planned_gpu.backend_plan else {
        panic!("expected FdmMultilayerPlanIR");
    };
    assert_eq!(ml_plan.temperature, Some(300.0));
    assert_eq!(
        ml_plan.layers[0].native_cell_size[2],
        dz0
    );
    assert_eq!(
        ml_plan.layers[1].native_cell_size[2],
        dz1
    );

    // 1. Both CPU & GPU: identical fixed seed replays deterministically, distinct seed diverges,
    // T=300K diverges from T=0K, and SystemEntropy records non-zero random_seed provenance.
    for device in ["cpu", "cuda"] {
        let d_a1 = tmp.path().join(format!("{device}-a1"));
        let d_a2 = tmp.path().join(format!("{device}-a2"));
        let d_b = tmp.path().join(format!("{device}-b"));
        let d_t0 = tmp.path().join(format!("{device}-t0"));
        let d_ent = tmp.path().join(format!("{device}-ent"));
        for d in [&d_a1, &d_a2, &d_b, &d_t0, &d_ent] {
            fs::create_dir_all(d).unwrap();
        }

        let res_a1 = run_problem(&with_runtime_device(base_s1.clone(), device), until_s, &d_a1)
            .expect("run fixed seed A1");
        let res_a2 = run_problem(&with_runtime_device(base_s1.clone(), device), until_s, &d_a2)
            .expect("run fixed seed A2");
        let res_b = run_problem(&with_runtime_device(base_s2.clone(), device), until_s, &d_b)
            .expect("run fixed seed B");
        let res_t0 = run_problem(&with_runtime_device(base_t0.clone(), device), until_s, &d_t0)
            .expect("run T=0 baseline");
        let res_ent = run_problem(&with_runtime_device(base_entropy.clone(), device), until_s, &d_ent)
            .expect("run SystemEntropy");

        assert_unit_norm_and_finite_steps(device, &res_a1);
        assert_unit_norm_and_finite_steps(&format!("{device}-ent"), &res_ent);

        let replay_diff = max_abs_diff(&res_a1.final_magnetization, &res_a2.final_magnetization);
        assert_eq!(
            replay_diff, 0.0,
            "{device}: fixed-seed replay was not bit-exact (max_diff={replay_diff:.3e})"
        );
        let seed_div = l1_diff(&res_a1.final_magnetization, &res_b.final_magnetization);
        assert!(
            seed_div > 1.0e-3,
            "{device}: distinct seeds did not diverge sufficiently ({seed_div:.3e})"
        );
        let t0_div = l1_diff(&res_a1.final_magnetization, &res_t0.final_magnetization);
        assert!(
            t0_div > 1.0e-3,
            "{device}: T=300K did not diverge from T=0K ({t0_div:.3e})"
        );

        let meta_ent = read_metadata_json(&d_ent);
        let prov = &meta_ent["execution_provenance"];
        let thermal = &prov["thermal"];
        assert_eq!(thermal["requested_seed_policy"], "system_entropy");
        assert_eq!(thermal["resolved_seed_policy"], "fixed");
        let resolved_seed = thermal["resolved_seed"]
            .as_u64()
            .expect("SystemEntropy must resolve to u64 seed");
        assert!(resolved_seed > 0, "resolved seed must be non-zero");
        assert_eq!(prov["random_seed"].as_u64(), Some(resolved_seed));

        if device == "cuda" {
            let meta_gpu = read_metadata_json(&d_a1);
            let prov_gpu = &meta_gpu["execution_provenance"];
            assert_eq!(
                prov_gpu["execution_engine"],
                "cuda_native_multilayer_convolution"
            );
            assert_eq!(prov_gpu["precision"], "double");
            assert!(
                prov_gpu.get("resolved_fallback").is_none_or(|v| v.is_null()),
                "CUDA thermal fallback must remain empty: {prov_gpu}"
            );
            let telem = &prov_gpu["fdm_multilayer_transfer_telemetry"];
            assert_eq!(telem["warm_step_h2d_transfer_count"], 0);
            assert_eq!(telem["warm_step_d2h_transfer_count"], 0);
        }
    }

    // 2. Also verify full 3D demag + MTJ + ThermalNoise on both CPU and GPU (equal dz with 3D FFT demag).
    let demag_ir = multilayer_thermal_base_ir(
        nx,
        ny,
        dx,
        dy,
        2.0e-9,
        2.0e-9,
        true,
        true,
        dt_s,
        Some(300.0),
        None,
    );
    for device in ["cpu", "cuda"] {
        let d_demag = tmp.path().join(format!("{device}-demag"));
        fs::create_dir_all(&d_demag).unwrap();
        let res = run_problem(&with_runtime_device(demag_ir.clone(), device), until_s, &d_demag)
            .expect("multilayer 3D demag thermal run failed");
        assert_unit_norm_and_finite_steps(&format!("{device}-demag"), &res);
        if device == "cuda" {
            let meta = read_metadata_json(&d_demag);
            let prov = &meta["execution_provenance"];
            assert_eq!(prov["execution_engine"], "cuda_native_multilayer_convolution");
            assert_eq!(
                prov["demag_operator_kind"],
                "native_multilayer_tensor_fft_newell"
            );
            assert_eq!(prov["fdm_multilayer_transfer_telemetry"]["warm_step_h2d_transfer_count"], 0);
            assert_eq!(prov["fdm_multilayer_transfer_telemetry"]["warm_step_d2h_transfer_count"], 0);
        }
    }
}

#[test]
fn m3_3b_multilayer_fdt_variance_scaling_across_dz_and_heterogeneity_cpu_and_gpu() {
    if !cuda_ready("m3_3b_multilayer_fdt_variance_scaling_across_dz_and_heterogeneity_cpu_and_gpu")
    {
        return;
    }

    let nx = 32usize;
    let ny = 16usize;
    let n = nx * ny;
    let dx = 4.0e-9;
    let dy = 4.0e-9;
    let dz0 = 2.0e-9;
    let dz1 = 6.0e-9;
    let dt_s = 1.0e-16;
    let temp_k = 300.0;
    let gamma = 2.211e5;

    let ms_l0a = 5.0e5;
    let alpha_l0a = 0.02;
    let ms_l0b = 1.0e6;
    let alpha_l0b = 0.06;
    let ms_l1 = 8.0e5;
    let alpha_l1 = 0.04;

    let (assets, assignments) =
        half_split_ms_alpha_bundle("pl", nx, ny, ms_l0a, alpha_l0a, ms_l0b, alpha_l0b);

    let expected_transverse_var = |ms: f64, alpha: f64, dz: f64| -> f64 {
        let vol = dx * dy * dz;
        let sigma2 = 2.0 * alpha * K_BOLTZMANN * temp_k / (gamma * MU0 * ms * vol * dt_s);
        let gbar = gamma / (1.0 + alpha * alpha);
        let per_component = (dt_s * gbar).powi(2) * (1.0 + alpha * alpha) * sigma2;
        2.0 * per_component
    };
    let exp_l0a = expected_transverse_var(ms_l0a, alpha_l0a, dz0);
    let exp_l0b = expected_transverse_var(ms_l0b, alpha_l0b, dz0);
    let exp_l1 = expected_transverse_var(ms_l1, alpha_l1, dz1);

    let tmp = TempDirGuard::new("m33b-fdt-var");
    let k_seeds = 8usize;

    for device in ["cpu", "cuda"] {
        let mut sum_sq_l0a = 0.0;
        let mut sum_sq_l0b = 0.0;
        let mut sum_sq_l1 = 0.0;

        for s in 0..k_seeds {
            let seed = 10_000 + s as u64;
            let mut ir = multilayer_thermal_base_ir(
                nx,
                ny,
                dx,
                dy,
                dz0,
                dz1,
                false,
                false,
                dt_s,
                Some(temp_k),
                Some(seed),
            );
            ir.material_field_assets = assets.clone();
            ir.material_parameter_fields = assignments.clone();

            let out_dir = tmp.path().join(format!("{device}-s{s}"));
            fs::create_dir_all(&out_dir).unwrap();
            let res = run_problem(&with_runtime_device(ir, device), dt_s, &out_dir)
                .expect("single-step FDT variance run");
            assert_eq!(res.final_magnetization.len(), 2 * n);

            for i in 0..n {
                let m0 = res.final_magnetization[i];
                let dsq0 = m0[0] * m0[0] + m0[1] * m0[1];
                if i < n / 2 {
                    sum_sq_l0a += dsq0;
                } else {
                    sum_sq_l0b += dsq0;
                }
                let m1 = res.final_magnetization[n + i];
                sum_sq_l1 += m1[0] * m1[0] + m1[1] * m1[1];
            }
        }

        let emp_l0a = sum_sq_l0a / ((k_seeds * (n / 2)) as f64);
        let emp_l0b = sum_sq_l0b / ((k_seeds * (n / 2)) as f64);
        let emp_l1 = sum_sq_l1 / ((k_seeds * n) as f64);

        for (label, actual, expected) in [
            ("L0_halfA_dz2nm", emp_l0a, exp_l0a),
            ("L0_halfB_dz2nm", emp_l0b, exp_l0b),
            ("L1_dz6nm", emp_l1, exp_l1),
        ] {
            let rel_err = (actual - expected).abs() / expected;
            eprintln!(
                "[FDT {device}] {label}: actual={actual:.6e} expected={expected:.6e} rel_err={:.2}%",
                rel_err * 100.0
            );
            assert!(
                rel_err < 0.15,
                "{device} {label}: FDT variance rel_err {:.2}% >= 15%",
                rel_err * 100.0
            );
        }
    }
}

#[test]
fn m3_3b_multilayer_thermal_fail_closed_guards() {
    let tmp = TempDirGuard::new("m33b-fail-closed");
    let dt_s = 1.0e-14;

    // 1. seed = 0 rejected by planner.
    let zero_seed = multilayer_thermal_base_ir(
        4, 4, 5.0e-9, 5.0e-9, 2.0e-9, 2.0e-9, true, true, dt_s, Some(300.0), Some(0),
    );
    let err = plan(&with_runtime_device(zero_seed, "cpu")).expect_err("seed=0 must fail closed");
    assert!(
        err.reasons.iter().any(|r| r.contains("positive")),
        "unexpected seed=0 error: {:?}",
        err.reasons
    );

    // 2. Forced CUDA FP32 + thermal rejected without fallback.
    let mut fp32_cuda = multilayer_thermal_base_ir(
        4, 4, 5.0e-9, 5.0e-9, 2.0e-9, 2.0e-9, true, true, dt_s, Some(300.0), Some(7),
    );
    fp32_cuda.backend_policy.execution_precision = ExecutionPrecision::Single;
    let fp32_cuda = with_runtime_device(fp32_cuda, "cuda");
    let fp32_rejected = match plan(&fp32_cuda) {
        Err(err) => !err.reasons.is_empty(),
        Ok(_) => run_problem(&fp32_cuda, dt_s, tmp.path()).is_err(),
    };
    assert!(fp32_rejected, "forced CUDA FP32 + thermal must fail closed");

    // 3. RK4 and ABM3 + thermal rejected on both CPU and CUDA.
    for integrator in ["rk4", "abm3"] {
        for device in ["cpu", "cuda"] {
            let mut bad_int = multilayer_thermal_base_ir(
                4, 4, 5.0e-9, 5.0e-9, 2.0e-9, 2.0e-9, true, true, dt_s, Some(300.0), Some(7),
            );
            if let StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg { integrator: ref mut name, .. },
                ..
            } = bad_int.study
            {
                *name = integrator.to_string();
            }
            let bad_int = with_runtime_device(bad_int, device);
            let rejected = match plan(&bad_int) {
                Err(_) => true,
                Ok(_) => run_problem(&bad_int, dt_s, tmp.path()).is_err(),
            };
            assert!(
                rejected,
                "{device} + {integrator} + thermal must fail closed"
            );
        }
    }

    // 4. Relaxation + thermal rejected on both CPU and CUDA.
    for device in ["cpu", "cuda"] {
        let mut relax_ir = multilayer_thermal_base_ir(
            4, 4, 5.0e-9, 5.0e-9, 2.0e-9, 2.0e-9, true, true, dt_s, Some(300.0), Some(7),
        );
        relax_ir.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::LlgOverdamped,
            dynamics: Some(DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "heun".to_string(),
                fixed_timestep: Some(dt_s),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            }),
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1.0e-3),
                energy_tolerance_j: None,
                max_steps: Some(10),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![],
            },
            mechanics: None,
        };
        let relax_ir = with_runtime_device(relax_ir, device);
        let rejected = match plan(&relax_ir) {
            Err(_) => true,
            Ok(_) => run_problem(&relax_ir, dt_s, tmp.path()).is_err(),
        };
        assert!(rejected, "{device} + Relaxation + thermal must fail closed");
    }
}
