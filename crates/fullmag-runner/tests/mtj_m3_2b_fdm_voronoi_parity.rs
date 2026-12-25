use std::fs;
use std::path::{Path, PathBuf};

use fullmag_ir::{
    AxialCapSelectorIR, BackendPlanIR, BackendTarget, BoxFaceSelectorIR,
    CouplingCapabilityPolicyIR, CouplingEndpointIR, CouplingIR, CouplingKindIR,
    CouplingParametersIR, DiscretizationHintsIR, DynamicsIR, EnergyTermIR, ExchangeBiasAfModelIR,
    ExchangeBiasInterfaceIR, ExecutionMode, ExecutionPrecision, FdmDemagHintsIR, FdmHintsIR, GeometryEntryIR, GeometryIR, InitialMagnetizationIR, InterfacialAnisotropyIR,
    MagnetIR, MaterialFieldAssetIR, MaterialFieldLocationIR, MaterialFieldProvenanceIR,
    MaterialIR, MaterialParameterAssignmentIR, MaterialParameterFieldIR, MaterialParameterNameIR,
    OutputIR, ProblemIR, RegionConflictPolicyIR, RegionIR, RequestedFemDemagIR, SamplingIR,
    StudyIR, SurfaceSelectorIR, VoronoiAxisDistributionIR, VoronoiParameterFieldIR,
};
use fullmag_plan::plan;
use fullmag_runner::{is_native_fdm_cuda_available, run_problem, RunResult, RunStatus};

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

fn assert_close(label: &str, actual: f64, expected: f64, tol: f64) {
    let scale = actual.abs().max(expected.abs()).max(1.0e-30);
    let diff = (actual - expected).abs();
    assert!(
        diff <= tol * scale || diff <= tol,
        "{label}: actual={actual:.12e} expected={expected:.12e} diff={diff:.3e} tol={tol:.1e}"
    );
}

fn assert_run_parity(label: &str, gpu: &RunResult, cpu: &RunResult, tol: f64) {
    assert_eq!(gpu.status, RunStatus::Completed, "{label}: GPU status");
    assert_eq!(cpu.status, RunStatus::Completed, "{label}: CPU status");
    assert_eq!(gpu.final_magnetization.len(), cpu.final_magnetization.len());

    let max_cell_diff = gpu
        .final_magnetization
        .iter()
        .zip(cpu.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        max_cell_diff <= tol,
        "{label}: final_magnetization max cell diff {max_cell_diff:.3e} > {tol:.1e}"
    );

    let gs = gpu.steps.last().expect("gpu final step");
    let cs = cpu.steps.last().expect("cpu final step");
    assert_close(&format!("{label}.mx"), gs.mx, cs.mx, tol);
    assert_close(&format!("{label}.my"), gs.my, cs.my, tol);
    assert_close(&format!("{label}.mz"), gs.mz, cs.mz, tol);
    assert_close(&format!("{label}.e_ex"), gs.e_ex, cs.e_ex, tol);
    assert_close(&format!("{label}.e_ani"), gs.e_ani, cs.e_ani, tol);
    assert_close(&format!("{label}.e_ext"), gs.e_ext, cs.e_ext, tol);
    assert_close(&format!("{label}.e_demag"), gs.e_demag, cs.e_demag, tol);
    assert_close(&format!("{label}.e_total"), gs.e_total, cs.e_total, tol);
}

fn assert_nontrivial_disorder(label: &str, res: &RunResult, baseline: &RunResult) {
    let s = res.steps.last().expect("disordered final step");
    let b = baseline.steps.last().expect("uniform final step");
    let dm = ((s.mx - b.mx).powi(2) + (s.my - b.my).powi(2) + (s.mz - b.mz).powi(2)).sqrt();
    let e_scale = s.e_total.abs().max(b.e_total.abs()).max(1.0e-24);
    let rel_de = (s.e_total - b.e_total).abs() / e_scale;
    assert!(
        dm > 1.0e-5 || rel_de > 1.0e-5,
        "{label}: spatial disorder produced negligible difference vs uniform baseline (dm={dm:.3e}, rel_de={rel_de:.3e})"
    );
}

fn cell_sampled_field_bundle(
    owner_object: &str,
    nx: usize,
    ny: usize,
    nz: usize,
) -> (Vec<MaterialFieldAssetIR>, Vec<MaterialParameterAssignmentIR>) {
    let cell_count = nx * ny * nz;
    let mut ms_values = Vec::with_capacity(cell_count);
    let mut a_values = Vec::with_capacity(cell_count);
    let mut alpha_values = Vec::with_capacity(cell_count);
    let mut ku1_values = Vec::with_capacity(cell_count);
    let mut ku2_values = Vec::with_capacity(cell_count);
    let mut axis_values = Vec::with_capacity(cell_count * 3);

    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let fx = if nx > 1 { (x as f64) / ((nx - 1) as f64) } else { 0.5 };
                let fy = if ny > 1 { (y as f64) / ((ny - 1) as f64) } else { 0.5 };
                let fz = if nz > 1 { (z as f64) / ((nz - 1) as f64) } else { 0.5 };

                ms_values.push(7.5e5 + 3.0e5 * fx);
                a_values.push(1.0e-11 + 8.0e-12 * fy);
                alpha_values.push(0.015 + 0.025 * (0.5 * (fx + fy)));
                ku1_values.push(2.0e4 + 5.0e4 * (0.6 * fx + 0.4 * fy));
                ku2_values.push(0.4e4 + 1.2e4 * (1.0 - fy));
                let ax = normalize3([0.25 + 0.55 * fx, -0.35 + 0.70 * fy, 0.50 + 0.25 * fz]);
                axis_values.extend_from_slice(&ax);
            }
        }
    }

    let make_scalar_asset = |id: String, param: MaterialParameterNameIR, unit: &str, values: Vec<f64>| {
        let min = values.iter().copied().fold(f64::INFINITY, f64::min);
        let max = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = values.iter().sum::<f64>() / (values.len() as f64);
        MaterialFieldAssetIR {
            asset_id: id,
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
        make_scalar_asset(
            format!("{owner_object}_sampled_ms"),
            MaterialParameterNameIR::Ms,
            "A/m",
            ms_values,
        ),
        make_scalar_asset(
            format!("{owner_object}_sampled_a"),
            MaterialParameterNameIR::Aex,
            "J/m",
            a_values,
        ),
        make_scalar_asset(
            format!("{owner_object}_sampled_alpha"),
            MaterialParameterNameIR::Alpha,
            "1",
            alpha_values,
        ),
        make_scalar_asset(
            format!("{owner_object}_sampled_ku1"),
            MaterialParameterNameIR::Ku1,
            "J/m^3",
            ku1_values,
        ),
        make_scalar_asset(
            format!("{owner_object}_sampled_ku2"),
            MaterialParameterNameIR::Ku2,
            "J/m^3",
            ku2_values,
        ),
        MaterialFieldAssetIR {
            asset_id: format!("{owner_object}_sampled_axis"),
            artifact_path: None,
            parameter: MaterialParameterNameIR::AnisotropyAxis,
            owner_object_id: owner_object.to_string(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: MaterialFieldLocationIR::Cell,
            component_count: 3,
            unit: "1".to_string(),
            values: axis_values,
            min: -1.0,
            max: 1.0,
            mean: 0.0,
            provenance: MaterialFieldProvenanceIR::default(),
        },
    ];

    let assignments = vec![
        (format!("{owner_object}_ms"), MaterialParameterNameIR::Ms, "A/m", 1),
        (format!("{owner_object}_a"), MaterialParameterNameIR::Aex, "J/m", 1),
        (format!("{owner_object}_alpha"), MaterialParameterNameIR::Alpha, "1", 1),
        (format!("{owner_object}_ku1"), MaterialParameterNameIR::Ku1, "J/m^3", 1),
        (format!("{owner_object}_ku2"), MaterialParameterNameIR::Ku2, "J/m^3", 1),
        (
            format!("{owner_object}_axis"),
            MaterialParameterNameIR::AnisotropyAxis,
            "1",
            3,
        ),
    ]
    .into_iter()
    .zip(assets.iter().map(|a| a.asset_id.clone()))
    .map(|((assignment_id, parameter, unit, component_count), asset_id)| {
        MaterialParameterAssignmentIR {
            assignment_id,
            owner_object: owner_object.to_string(),
            region_id: None,
            parameter,
            priority: 10,
            conflict_policy: RegionConflictPolicyIR::HigherPriorityWins,
            value: MaterialParameterFieldIR::Sampled {
                asset_id,
                component_count,
                location: MaterialFieldLocationIR::Cell,
                unit: unit.to_string(),
            },
        }
    })
    .collect();

    (assets, assignments)
}

fn single_grid_slab_base_ir(dt_s: f64, ku1_uniform: Option<f64>) -> ProblemIR {
    let lx = 40.0e-9;
    let ly = 40.0e-9;
    let lz = 4.0e-9;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_2b_single_grid_fdm_voronoi".to_string();
    ir.geometry = GeometryIR {
        entries: vec![GeometryEntryIR::Translate {
            name: "strip".to_string(),
            base: Box::new(GeometryEntryIR::Box {
                name: "strip_box".to_string(),
                size: [lx, ly, lz],
            }),
            by: [0.0, 0.0, 0.5 * lz],
        }],
    };
    ir.regions = vec![RegionIR {
        name: "strip_reg".to_string(),
        geometry: "strip".to_string(),
    }];
    ir.materials = vec![MaterialIR {
        name: "Py".to_string(),
        saturation_magnetisation: 800.0e3,
        exchange_stiffness: 13.0e-12,
        damping: 0.02,
        uniaxial_anisotropy: ku1_uniform,
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    }];
    ir.magnets = vec![MagnetIR {
        name: "strip".to_string(),
        object_id: Some("strip".to_string()),
        region: "strip_reg".to_string(),
        material: "Py".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.55, 0.35, 0.76]),
        }),
        absorbing_boundary: None,
    }];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        },
        EnergyTermIR::Zeeman {
            b: [0.020, -0.015, 0.010],
        },
    ];
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, 4.0e-9],
            default_cell: Some([5.0e-9, 5.0e-9, 4.0e-9]),
            per_magnet: None,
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
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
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

fn multilayer_mtj_base_ir(dt_s: f64, ku1_uniform: Option<f64>) -> ProblemIR {
    let lx = 40.0e-9;
    let ly = 40.0e-9;
    let pl_thickness = 2.0e-9;
    let rl_thickness = 2.0e-9;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_2b_multilayer_fdm_voronoi".to_string();
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [lx, ly, pl_thickness],
                }),
                by: [0.0, 0.0, 1.0e-9],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [lx, ly, rl_thickness],
                }),
                by: [0.0, 0.0, 3.5e-9],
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
            saturation_magnetisation: 1.25e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.01,
            uniaxial_anisotropy: ku1_uniform,
            anisotropy_axis: Some([0.0, 0.0, 1.0]),
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.008,
            uniaxial_anisotropy: ku1_uniform,
            anisotropy_axis: Some([0.0, 0.0, 1.0]),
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
                value: normalize3([0.6, 0.8, 0.1]),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([-0.3, -0.7, 0.6]),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        },
        EnergyTermIR::Zeeman {
            b: [0.020, -0.030, 0.015],
        },
    ];
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, pl_thickness],
            default_cell: Some([5.0e-9, 5.0e-9, pl_thickness]),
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
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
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

#[test]
fn fdm_single_grid_voronoi_and_sampled_fp64_cpu_cuda_parity() {
    if !cuda_ready("fdm_single_grid_voronoi_and_sampled_fp64_cpu_cuda_parity") {
        return;
    }

    let dt_s = 2.0e-14;
    let until_s = 3.0e-12;
    let tmp = TempDirGuard::new("fdm-sg-m32b");

    // Baseline uniform reference
    let uniform_ir = with_runtime_device(single_grid_slab_base_ir(dt_s, Some(4.0e4)), "cpu");
    let d_uniform = tmp.path().join("uniform-cpu");
    fs::create_dir_all(&d_uniform).unwrap();
    let res_uniform =
        run_problem(&uniform_ir, until_s, &d_uniform).expect("uniform single-grid FDM CPU failed");
    assert_eq!(res_uniform.status, RunStatus::Completed);

    // Subcase 1: Voronoi granular disorder (Ms, Ku1, AnisotropyAxis, gb_exchange_scale)
    let mut voronoi_base = single_grid_slab_base_ir(dt_s, None);
    voronoi_base.voronoi_fields.push(VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: "strip".to_string(),
        grain_size: 10.0e-9,
        seed: 20261128,
        ms_std: 0.05,
        ku1_mean: 4.0e4,
        ku1_std: 1.5e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.7,
        cone_angle_rad: None,
        cone_axis: None,
    });
    let planned_voronoi = plan(&with_runtime_device(voronoi_base.clone(), "cuda"))
        .expect("single-grid Voronoi CUDA plan must succeed");
    let BackendPlanIR::Fdm(ref fdm_plan) = planned_voronoi.backend_plan else {
        panic!("expected FdmBackendPlanIR");
    };
    assert_eq!(fdm_plan.voronoi_realizations.len(), 1);
    let plan_vr = &fdm_plan.voronoi_realizations[0];
    assert!(plan_vr.grain_count > 1);
    assert_eq!(plan_vr.voronoi_realization_sha256.len(), 64);

    let d_v_cpu = tmp.path().join("voronoi-cpu");
    let d_v_gpu = tmp.path().join("voronoi-gpu");
    fs::create_dir_all(&d_v_cpu).unwrap();
    fs::create_dir_all(&d_v_gpu).unwrap();
    let res_v_cpu = run_problem(&with_runtime_device(voronoi_base.clone(), "cpu"), until_s, &d_v_cpu)
        .expect("single-grid Voronoi CPU run failed");
    let res_v_gpu = run_problem(&with_runtime_device(voronoi_base, "cuda"), until_s, &d_v_gpu)
        .expect("single-grid Voronoi CUDA run failed");

    assert_run_parity("single_grid_voronoi", &res_v_gpu, &res_v_cpu, 1.0e-4);
    assert_nontrivial_disorder("single_grid_voronoi", &res_v_cpu, &res_uniform);

    for (label, dir) in [("cpu", &d_v_cpu), ("gpu", &d_v_gpu)] {
        let meta = read_metadata_json(dir);
        let vr = meta["execution_provenance"]["voronoi_realizations"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}: missing voronoi_realizations in {meta}"));
        assert_eq!(vr.len(), 1);
        assert_eq!(
            vr[0]["voronoi_realization_sha256"].as_str(),
            Some(plan_vr.voronoi_realization_sha256.as_str())
        );
    }
    let meta_v_gpu = read_metadata_json(&d_v_gpu);
    let prov_v_gpu = &meta_v_gpu["execution_provenance"];
    let engine = prov_v_gpu["execution_engine"].as_str().unwrap_or("");
    assert!(
        engine == "cuda_fdm" || engine == "fdm_cuda",
        "unexpected single-grid CUDA engine: {engine}"
    );
    assert_eq!(prov_v_gpu["precision"], "double");
    assert!(
        prov_v_gpu.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "single-grid Voronoi CUDA unexpectedly fell back: {prov_v_gpu}"
    );

    // Subcase 2: Cellwise Sampled (Ms, Aex, Alpha, Ku1, Ku2, AnisotropyAxis)
    let mut sampled_base = single_grid_slab_base_ir(dt_s, None);
    let (assets, assignments) = cell_sampled_field_bundle("strip", 8, 8, 1);
    sampled_base.material_field_assets = assets;
    sampled_base.material_parameter_fields = assignments;

    let d_s_cpu = tmp.path().join("sampled-cpu");
    let d_s_gpu = tmp.path().join("sampled-gpu");
    fs::create_dir_all(&d_s_cpu).unwrap();
    fs::create_dir_all(&d_s_gpu).unwrap();
    let res_s_cpu = run_problem(&with_runtime_device(sampled_base.clone(), "cpu"), until_s, &d_s_cpu)
        .expect("single-grid Sampled CPU run failed");
    let res_s_gpu = run_problem(&with_runtime_device(sampled_base, "cuda"), until_s, &d_s_gpu)
        .expect("single-grid Sampled CUDA run failed");

    assert_run_parity("single_grid_sampled", &res_s_gpu, &res_s_cpu, 1.0e-4);
    assert_nontrivial_disorder("single_grid_sampled", &res_s_cpu, &res_uniform);

    let meta_s_gpu = read_metadata_json(&d_s_gpu);
    let prov_s_gpu = &meta_s_gpu["execution_provenance"];
    let s_engine = prov_s_gpu["execution_engine"].as_str().unwrap_or("");
    assert!(
        s_engine == "cuda_fdm" || s_engine == "fdm_cuda",
        "unexpected single-grid Sampled CUDA engine: {s_engine}"
    );
    assert_eq!(prov_s_gpu["precision"], "double");
    assert!(
        prov_s_gpu.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "single-grid Sampled CUDA unexpectedly fell back: {prov_s_gpu}"
    );
}

#[test]
fn fdm_multilayer_mtj_voronoi_and_sampled_fp64_cpu_cuda_parity() {
    if !cuda_ready("fdm_multilayer_mtj_voronoi_and_sampled_fp64_cpu_cuda_parity") {
        return;
    }

    let dt_s = 1.0e-14;
    let until_s = 2.0e-12;
    let tmp = TempDirGuard::new("fdm-ml-m32b");

    // Uniform MTJ reference baseline
    let uniform_ir = with_runtime_device(multilayer_mtj_base_ir(dt_s, Some(4.0e4)), "cpu");
    let d_uniform = tmp.path().join("uniform-cpu");
    fs::create_dir_all(&d_uniform).unwrap();
    let res_uniform =
        run_problem(&uniform_ir, until_s, &d_uniform).expect("uniform multilayer MTJ CPU failed");
    assert_eq!(res_uniform.status, RunStatus::Completed);

    // Combined MTJ stack: Voronoi on pl + cellwise Sampled (all 6 params) on rl
    let mut mixed_base = multilayer_mtj_base_ir(dt_s, None);
    mixed_base.voronoi_fields.push(VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: "pl".to_string(),
        grain_size: 10.0e-9,
        seed: 20261206,
        ms_std: 0.05,
        ku1_mean: 4.0e4,
        ku1_std: 1.5e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.7,
        cone_angle_rad: None,
        cone_axis: None,
    });
    let (rl_assets, rl_assignments) = cell_sampled_field_bundle("rl", 8, 8, 1);
    mixed_base.material_field_assets = rl_assets;
    mixed_base.material_parameter_fields = rl_assignments;

    let planned = plan(&with_runtime_device(mixed_base.clone(), "cuda"))
        .expect("multilayer Voronoi+Sampled CUDA plan must succeed");
    let BackendPlanIR::FdmMultilayer(ref ml_plan) = planned.backend_plan else {
        panic!("expected FdmMultilayerPlanIR");
    };
    assert_eq!(ml_plan.voronoi_realizations.len(), 1);
    let plan_vr = &ml_plan.voronoi_realizations[0];
    assert!(plan_vr.grain_count > 1);
    assert_eq!(plan_vr.voronoi_realization_sha256.len(), 64);

    let d_cpu = tmp.path().join("mixed-cpu");
    let d_gpu = tmp.path().join("mixed-gpu");
    fs::create_dir_all(&d_cpu).unwrap();
    fs::create_dir_all(&d_gpu).unwrap();
    let res_cpu = run_problem(&with_runtime_device(mixed_base.clone(), "cpu"), until_s, &d_cpu)
        .expect("multilayer Voronoi+Sampled CPU failed");
    let res_gpu = run_problem(&with_runtime_device(mixed_base, "cuda"), until_s, &d_gpu)
        .expect("multilayer Voronoi+Sampled CUDA failed");

    assert_run_parity("multilayer_voronoi_sampled", &res_gpu, &res_cpu, 1.0e-4);
    assert_nontrivial_disorder("multilayer_voronoi_sampled", &res_cpu, &res_uniform);

    for (label, dir) in [("cpu", &d_cpu), ("gpu", &d_gpu)] {
        let meta = read_metadata_json(dir);
        let vr = meta["execution_provenance"]["voronoi_realizations"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}: missing voronoi_realizations in {meta}"));
        assert_eq!(vr.len(), 1);
        assert_eq!(
            vr[0]["voronoi_realization_sha256"].as_str(),
            Some(plan_vr.voronoi_realization_sha256.as_str())
        );
    }

    let meta_gpu = read_metadata_json(&d_gpu);
    let prov = &meta_gpu["execution_provenance"];
    assert_eq!(
        prov["execution_engine"],
        "cuda_native_multilayer_convolution"
    );
    assert_eq!(prov["precision"], "double");
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "multilayer Voronoi+Sampled CUDA fell back unexpectedly: {prov}"
    );
    let telem = &prov["fdm_multilayer_transfer_telemetry"];
    assert_eq!(telem["warm_step_h2d_transfer_count"], 0);
    assert_eq!(telem["warm_step_d2h_transfer_count"], 0);
}

#[test]
fn fdm_forced_cuda_fp32_spatial_material_fail_closed() {
    let dt_s = 1.0e-14;
    let until_s = 1.0e-12;
    let tmp = TempDirGuard::new("fdm-fp32-fail-closed");

    // 1. Multilayer Voronoi/Sampled under forced CUDA FP32 must reject in planner without silent fallback
    let mut ml_fp32 = with_runtime_device(multilayer_mtj_base_ir(dt_s, None), "cuda");
    ml_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    ml_fp32.voronoi_fields.push(VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: "pl".to_string(),
        grain_size: 10.0e-9,
        seed: 20261206,
        ms_std: 0.05,
        ku1_mean: 4.0e4,
        ku1_std: 1.5e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.7,
        cone_angle_rad: None,
        cone_axis: None,
    });
    let ml_err = plan(&ml_fp32).expect_err("forced CUDA FP32 multilayer Voronoi must fail closed");
    let ml_diag = ml_err.reasons.join("\n");
    assert!(
        ml_diag.contains("mtj_voronoi_sampled_field_unsupported")
            || ml_diag.contains("fdm_cuda_multilayer_material_field_unqualified"),
        "unexpected FP32 multilayer Voronoi rejection diagnostic: {ml_diag}"
    );
    assert!(
        ml_diag.contains("mtj_forced_gpu_fallback_forbidden"),
        "expected forced GPU no-fallback diagnostic on FP32 multilayer Voronoi: {ml_diag}"
    );

    // 1b. Multilayer cellwise Sampled fields under forced CUDA FP32 must reject without fallback
    let mut ml_sampled_fp32 = with_runtime_device(multilayer_mtj_base_ir(dt_s, None), "cuda");
    ml_sampled_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let (rl_assets, rl_assignments) = cell_sampled_field_bundle("rl", 8, 8, 1);
    ml_sampled_fp32.material_field_assets = rl_assets;
    ml_sampled_fp32.material_parameter_fields = rl_assignments;
    let ml_s_err =
        plan(&ml_sampled_fp32).expect_err("forced CUDA FP32 multilayer Sampled must fail closed");
    let ml_s_diag = ml_s_err.reasons.join("\n");
    assert!(
        ml_s_diag.contains("fdm_cuda_multilayer_material_field_unqualified")
            || ml_s_diag.contains("mtj_voronoi_sampled_field_unsupported"),
        "unexpected FP32 multilayer Sampled rejection diagnostic: {ml_s_diag}"
    );

    // 2. Single-grid spatial anisotropy (Sampled Ku1/Ku2/AnisotropyAxis & Voronoi) under forced CUDA FP32
    let mut sg_sampled_fp32 = with_runtime_device(single_grid_slab_base_ir(dt_s, None), "cuda");
    sg_sampled_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let (assets, assignments) = cell_sampled_field_bundle("strip", 8, 8, 1);
    sg_sampled_fp32.material_field_assets = assets;
    sg_sampled_fp32.material_parameter_fields = assignments;

    if let Ok(_) = plan(&sg_sampled_fp32) {
        let d_out = tmp.path().join("sg-sampled-fp32");
        fs::create_dir_all(&d_out).unwrap();
        let err = run_problem(&sg_sampled_fp32, until_s, &d_out)
            .expect_err("forced CUDA FP32 single-grid Sampled spatial fields must not run or fall back to CPU");
        assert!(
            !err.message.is_empty(),
            "expected explicit fail-closed error message"
        );
    }

    let mut sg_voronoi_fp32 = with_runtime_device(single_grid_slab_base_ir(dt_s, None), "cuda");
    sg_voronoi_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    sg_voronoi_fp32.voronoi_fields.push(VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: "strip".to_string(),
        grain_size: 10.0e-9,
        seed: 20261128,
        ms_std: 0.05,
        ku1_mean: 4.0e4,
        ku1_std: 1.5e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.7,
        cone_angle_rad: None,
        cone_axis: None,
    });
    if let Ok(_) = plan(&sg_voronoi_fp32) {
        let d_out = tmp.path().join("sg-voronoi-fp32");
        fs::create_dir_all(&d_out).unwrap();
        let err = run_problem(&sg_voronoi_fp32, until_s, &d_out)
            .expect_err("forced CUDA FP32 single-grid Voronoi spatial fields must not run or fall back to CPU");
        assert!(
            !err.message.is_empty(),
            "expected explicit fail-closed error message"
        );
    }
}
