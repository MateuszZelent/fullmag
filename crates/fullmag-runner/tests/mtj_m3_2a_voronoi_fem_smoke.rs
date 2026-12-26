#![cfg(feature = "fem-gpu")]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::plan;
use fullmag_runner::{
    is_native_fem_cpu_available, is_native_fem_gpu_available, run_problem, RunStatus,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
static FEM_GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m32a-fem-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp test dir");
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

fn acquire_fem_cpu_and_gpu() -> Option<std::sync::MutexGuard<'static, ()>> {
    let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
    let cpu_ok = is_native_fem_cpu_available();
    let gpu_ok = is_native_fem_gpu_available();
    if require_cuda {
        assert!(cpu_ok, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM CPU backend is unavailable");
        assert!(gpu_ok, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM GPU backend is unavailable");
    }
    if !(cpu_ok && gpu_ok) {
        return None;
    }
    Some(
        FEM_GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn tet_det3(nodes: &[[f64; 3]], tet: [u32; 4]) -> f64 {
    let p0 = nodes[tet[0] as usize];
    let p1 = nodes[tet[1] as usize];
    let p2 = nodes[tet[2] as usize];
    let p3 = nodes[tet[3] as usize];
    let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
    a[0] * (b[1] * c[2] - b[2] * c[1])
        - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

/// Build a regular `nx x ny x nz` box discretized into 6 positive-Jacobian Kuhn tetrahedra per cell.
fn build_positive_tet_slab_mesh(
    name: &str,
    nx: usize,
    ny: usize,
    nz: usize,
    lx: f64,
    ly: f64,
    lz: f64,
) -> MeshIR {
    let n_nodes_x = nx + 1;
    let n_nodes_y = ny + 1;
    let n_nodes_z = nz + 1;
    let node_id = |ix: usize, iy: usize, iz: usize| -> u32 {
        ((iz * n_nodes_y + iy) * n_nodes_x + ix) as u32
    };

    let mut nodes = Vec::with_capacity(n_nodes_x * n_nodes_y * n_nodes_z);
    for iz in 0..n_nodes_z {
        let z = lz * (iz as f64) / (nz as f64);
        for iy in 0..n_nodes_y {
            let y = -0.5 * ly + ly * (iy as f64) / (ny as f64);
            for ix in 0..n_nodes_x {
                let x = -0.5 * lx + lx * (ix as f64) / (nx as f64);
                nodes.push([x, y, z]);
            }
        }
    }

    let mut tets = Vec::with_capacity(nx * ny * nz * 6);
    for iz in 0..nz {
        for iy in 0..ny {
            for ix in 0..nx {
                let c000 = node_id(ix, iy, iz);
                let c100 = node_id(ix + 1, iy, iz);
                let c010 = node_id(ix, iy + 1, iz);
                let c110 = node_id(ix + 1, iy + 1, iz);
                let c001 = node_id(ix, iy, iz + 1);
                let c101 = node_id(ix + 1, iy, iz + 1);
                let c011 = node_id(ix, iy + 1, iz + 1);
                let c111 = node_id(ix + 1, iy + 1, iz + 1);

                let hex_tets = [
                    [c000, c100, c110, c111],
                    [c000, c110, c010, c111],
                    [c000, c010, c011, c111],
                    [c000, c011, c001, c111],
                    [c000, c001, c101, c111],
                    [c000, c101, c100, c111],
                ];
                for tet in hex_tets {
                    assert!(
                        tet_det3(&nodes, tet) > 0.0,
                        "degenerate or inverted tet {tet:?}"
                    );
                    tets.push(tet);
                }
            }
        }
    }

    // Extract exterior triangular facets appearing exactly once, with outward winding.
    let mut face_counts: BTreeMap<[u32; 3], (usize, [u32; 3])> = BTreeMap::new();
    for &[n0, n1, n2, n3] in &tets {
        let faces = [[n1, n2, n3], [n0, n3, n2], [n0, n1, n3], [n0, n2, n1]];
        for face in faces {
            let mut key = face;
            key.sort_unstable();
            face_counts
                .entry(key)
                .and_modify(|e| e.0 += 1)
                .or_insert((1, face));
        }
    }
    let boundary_tris: Vec<[u32; 3]> = face_counts
        .into_values()
        .filter_map(|(count, tri)| (count == 1).then_some(tri))
        .collect();
    let expected_boundary = 2 * 2 * (nx * ny + ny * nz + nx * nz);
    assert_eq!(boundary_tris.len(), expected_boundary);

    let elem_count = tets.len();
    let facet_count = boundary_tris.len();
    MeshIR {
        quadratic_geometry: None,
        mesh_name: name.to_string(),
        nodes,
        cells: FemConnectivityIR::from_tet4(tets),
        element_markers: vec![1; elem_count],
        facets: FemFacetConnectivityIR::from_tri3(boundary_tris),
        boundary_markers: vec![1; facet_count],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: Default::default(),
    }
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

fn base_single_slab_fem_ir(dt_s: f64) -> ProblemIR {
    let lx = 40.0e-9;
    let ly = 40.0e-9;
    let lz = 4.0e-9;
    let mesh = build_positive_tet_slab_mesh("strip", 4, 4, 1, lx, ly, lz);

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_2a_voronoi_fem_smoke".to_string();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(
            serde_json::from_value(serde_json::json!({
                "order": 1,
                "hmax": 12.0e-9,
            }))
            .expect("valid FemHintsIR"),
        ),
        hybrid: None,
    });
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
        uniaxial_anisotropy: None,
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
        EnergyTermIR::Zeeman {
            b: [0.020, -0.015, 0.010],
        },
    ];
    ir.geometry_assets = Some(GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "strip".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
    });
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

fn read_metadata_provenance(dir: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir.join("metadata.json"))
        .unwrap_or_else(|e| panic!("missing metadata.json in {}: {e}", dir.display()));
    let meta: serde_json::Value = serde_json::from_str(&raw).expect("parse metadata.json");
    meta["execution_provenance"].clone()
}

fn assert_strict_fem_gpu_provenance_json(label: &str, prov: &serde_json::Value) {
    assert_eq!(
        prov["execution_engine"], "fem_native_gpu",
        "{label}: expected execution_engine == fem_native_gpu, got {prov}"
    );
    let receipt = &prov["fem_gpu_execution_receipt"];
    assert!(receipt.is_object(), "{label}: missing fem_gpu_execution_receipt in {prov}");
    assert_eq!(receipt["resolved"], "device_resident", "{label}: receipt={receipt}");
    assert_eq!(receipt["executed"], "cuda_fem", "{label}: receipt={receipt}");
    assert_eq!(receipt["fallback_count"], 0, "{label}: receipt={receipt}");
    assert_eq!(
        receipt["executed_host_operator_mask"], 0,
        "{label}: receipt={receipt}"
    );
    assert_eq!(
        receipt["hot_loop_compute_h2d_bytes"], 0,
        "{label}: receipt={receipt}"
    );
    assert_eq!(
        receipt["hot_loop_compute_d2h_bytes"], 0,
        "{label}: receipt={receipt}"
    );
    assert_eq!(
        receipt["hot_loop_compute_host_sync_count"], 0,
        "{label}: receipt={receipt}"
    );
    assert!(
        receipt["accepted_step_count"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "{label}: expected accepted_step_count > 0 in {receipt}"
    );
}

fn assert_close(label: &str, lhs: f64, rhs: f64, tol: f64) {
    assert!(lhs.is_finite() && rhs.is_finite(), "{label}: non-finite lhs={lhs} rhs={rhs}");
    let scale = lhs.abs().max(rhs.abs()).max(1.0);
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= tol * scale,
        "{label}: lhs={lhs:.12e} rhs={rhs:.12e} diff={diff:.3e} > tol={tol:.1e}"
    );
}

#[test]
fn fem_voronoi_granular_cpu_gpu_parity_and_provenance() {
    let Some(_guard) = acquire_fem_cpu_and_gpu() else {
        return;
    };

    let dt_s = 1.0e-13;
    let until_s = 1.0e-11;
    let uniform_ir = with_runtime_device(base_single_slab_fem_ir(dt_s), "cpu");

    let mut voronoi_base = base_single_slab_fem_ir(dt_s);
    voronoi_base.voronoi_fields.push(VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: "strip".to_string(),
        grain_size: 12.0e-9,
        seed: 20261128,
        ms_std: 0.05,
        ku1_mean: 4.0e4,
        ku1_std: 1.5e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.75,
        cone_angle_rad: None,
        cone_axis: None,
    });

    let voronoi_cpu_ir = with_runtime_device(voronoi_base.clone(), "cpu");
    let voronoi_gpu_ir = with_runtime_device(voronoi_base, "cuda");

    let planned_cpu = plan(&voronoi_cpu_ir).expect("FEM CPU Voronoi plan must succeed");
    let BackendPlanIR::Fem(ref fem_plan) = planned_cpu.backend_plan else {
        panic!("expected FEM backend plan");
    };
    assert_eq!(fem_plan.voronoi_realizations.len(), 1);
    let plan_prov = &fem_plan.voronoi_realizations[0];
    assert_eq!(plan_prov.voronoi_realization_sha256.len(), 64);
    assert!(
        plan_prov.grain_count > 1,
        "expected multi-grain Voronoi realization, got {}",
        plan_prov.grain_count
    );
    assert!(fem_plan.material.ms_field.is_some());
    assert!(fem_plan.material.ku_field.is_some());
    assert!(fem_plan.anisotropy_axis_field.is_some());
    assert!(fem_plan.a_element_field.is_some());
    assert!(fem_plan.material.a_field.is_none());

    let tmp = TempDirGuard::new("voronoi");
    let d_ref = tmp.path().join("uniform-cpu");
    let d_cpu = tmp.path().join("voronoi-cpu");
    let d_gpu = tmp.path().join("voronoi-gpu");
    fs::create_dir_all(&d_ref).unwrap();
    fs::create_dir_all(&d_cpu).unwrap();
    fs::create_dir_all(&d_gpu).unwrap();

    let res_ref = run_problem(&uniform_ir, until_s, &d_ref)
        .unwrap_or_else(|e| panic!("uniform FEM CPU failed: {}", e.message));
    let res_cpu = run_problem(&voronoi_cpu_ir, until_s, &d_cpu)
        .unwrap_or_else(|e| panic!("Voronoi FEM CPU failed: {}", e.message));
    let res_gpu = run_problem(&voronoi_gpu_ir, until_s, &d_gpu)
        .unwrap_or_else(|e| panic!("Voronoi FEM GPU failed: {}", e.message));

    assert_eq!(res_ref.status, RunStatus::Completed);
    assert_eq!(res_cpu.status, RunStatus::Completed);
    assert_eq!(res_gpu.status, RunStatus::Completed);

    let prov_cpu = read_metadata_provenance(&d_cpu);
    let prov_gpu = read_metadata_provenance(&d_gpu);
    assert_strict_fem_gpu_provenance_json("voronoi_fem_gpu", &prov_gpu);

    for (label, prov) in [("cpu", &prov_cpu), ("gpu", &prov_gpu)] {
        let vr = prov["voronoi_realizations"]
            .as_array()
            .unwrap_or_else(|| panic!("{label}: missing voronoi_realizations in {prov}"));
        assert_eq!(vr.len(), 1);
        assert_eq!(
            vr[0]["voronoi_realization_sha256"].as_str(),
            Some(plan_prov.voronoi_realization_sha256.as_str())
        );
        assert_eq!(vr[0]["seed"].as_u64(), Some(plan_prov.seed));
    }

    let s_ref = res_ref.steps.last().expect("uniform final step");
    let s_cpu = res_cpu.steps.last().expect("voronoi cpu final step");
    let s_gpu = res_gpu.steps.last().expect("voronoi gpu final step");

    assert_close("voronoi mx", s_cpu.mx, s_gpu.mx, 1.0e-4);
    assert_close("voronoi my", s_cpu.my, s_gpu.my, 1.0e-4);
    assert_close("voronoi mz", s_cpu.mz, s_gpu.mz, 1.0e-4);
    assert_close("voronoi E_total", s_cpu.e_total, s_gpu.e_total, 1.0e-4);

    let dm = ((s_cpu.mx - s_ref.mx).powi(2)
        + (s_cpu.my - s_ref.my).powi(2)
        + (s_cpu.mz - s_ref.mz).powi(2))
    .sqrt();
    let e_scale = s_cpu.e_total.abs().max(s_ref.e_total.abs()).max(1.0e-24);
    let rel_de = (s_cpu.e_total - s_ref.e_total).abs() / e_scale;
    assert!(
        dm > 1.0e-5 || rel_de > 1.0e-5,
        "Voronoi disorder had no measurable effect vs uniform reference (dm={dm:.3e}, rel_de={rel_de:.3e})"
    );
}

#[test]
fn fem_sampled_ku1_and_anisotropy_axis_cpu_gpu_parity() {
    let Some(_guard) = acquire_fem_cpu_and_gpu() else {
        return;
    };

    let dt_s = 1.0e-13;
    let until_s = 1.0e-11;
    let uniform_ir = with_runtime_device(base_single_slab_fem_ir(dt_s), "cpu");

    let mut sampled_base = base_single_slab_fem_ir(dt_s);
    let nodes = sampled_base
        .geometry_assets
        .as_ref()
        .unwrap()
        .fem_domain_mesh_asset
        .as_ref()
        .unwrap()
        .mesh
        .as_ref()
        .unwrap()
        .nodes
        .clone();
    assert_eq!(nodes.len(), 50);

    let ku1_values: Vec<f64> = nodes
        .iter()
        .map(|p| 2.0e4 + 4.0e4 * ((p[0] + 20.0e-9) / 40.0e-9).clamp(0.0, 1.0))
        .collect();
    let mut axis_flat = Vec::with_capacity(nodes.len() * 3);
    for p in &nodes {
        let t = ((p[1] + 20.0e-9) / 40.0e-9).clamp(0.0, 1.0);
        let ax = normalize3([0.3 + 0.6 * t, 0.2 * (1.0 - t), 0.7]);
        axis_flat.extend_from_slice(&ax);
    }

    sampled_base.material_field_assets = vec![
        MaterialFieldAssetIR {
            asset_id: "fem_sampled_ku1".to_string(),
            artifact_path: None,
            parameter: MaterialParameterNameIR::Ku1,
            owner_object_id: "strip".to_string(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: MaterialFieldLocationIR::Node,
            component_count: 1,
            unit: "J/m^3".to_string(),
            values: ku1_values,
            min: 2.0e4,
            max: 6.0e4,
            mean: 4.0e4,
            provenance: MaterialFieldProvenanceIR::default(),
        },
        MaterialFieldAssetIR {
            asset_id: "fem_sampled_axis".to_string(),
            artifact_path: None,
            parameter: MaterialParameterNameIR::AnisotropyAxis,
            owner_object_id: "strip".to_string(),
            source_region_id: None,
            mesh_id: String::new(),
            mesh_generation_id: String::new(),
            location: MaterialFieldLocationIR::Node,
            component_count: 3,
            unit: "1".to_string(),
            values: axis_flat,
            min: 0.0,
            max: 1.0,
            mean: 0.5,
            provenance: MaterialFieldProvenanceIR::default(),
        },
    ];
    sampled_base.material_parameter_fields = vec![
        MaterialParameterAssignmentIR {
            assignment_id: "ku1_sampled".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: MaterialParameterNameIR::Ku1,
            priority: 10,
            conflict_policy: RegionConflictPolicyIR::HigherPriorityWins,
            value: MaterialParameterFieldIR::Sampled {
                asset_id: "fem_sampled_ku1".to_string(),
                component_count: 1,
                location: MaterialFieldLocationIR::Node,
                unit: "J/m^3".to_string(),
            },
        },
        MaterialParameterAssignmentIR {
            assignment_id: "axis_sampled".to_string(),
            owner_object: "strip".to_string(),
            region_id: None,
            parameter: MaterialParameterNameIR::AnisotropyAxis,
            priority: 10,
            conflict_policy: RegionConflictPolicyIR::HigherPriorityWins,
            value: MaterialParameterFieldIR::Sampled {
                asset_id: "fem_sampled_axis".to_string(),
                component_count: 3,
                location: MaterialFieldLocationIR::Node,
                unit: "1".to_string(),
            },
        },
    ];

    let sampled_cpu_ir = with_runtime_device(sampled_base.clone(), "cpu");
    let sampled_gpu_ir = with_runtime_device(sampled_base, "cuda");

    let tmp = TempDirGuard::new("sampled");
    let d_ref = tmp.path().join("uniform-cpu");
    let d_cpu = tmp.path().join("sampled-cpu");
    let d_gpu = tmp.path().join("sampled-gpu");
    fs::create_dir_all(&d_ref).unwrap();
    fs::create_dir_all(&d_cpu).unwrap();
    fs::create_dir_all(&d_gpu).unwrap();

    let res_ref = run_problem(&uniform_ir, until_s, &d_ref)
        .unwrap_or_else(|e| panic!("uniform FEM CPU failed: {}", e.message));
    let res_cpu = run_problem(&sampled_cpu_ir, until_s, &d_cpu)
        .unwrap_or_else(|e| panic!("sampled FEM CPU failed: {}", e.message));
    let res_gpu = run_problem(&sampled_gpu_ir, until_s, &d_gpu)
        .unwrap_or_else(|e| panic!("sampled FEM GPU failed: {}", e.message));

    assert_eq!(res_ref.status, RunStatus::Completed);
    assert_eq!(res_cpu.status, RunStatus::Completed);
    assert_eq!(res_gpu.status, RunStatus::Completed);

    let prov_gpu = read_metadata_provenance(&d_gpu);
    assert_strict_fem_gpu_provenance_json("sampled_fem_gpu", &prov_gpu);

    let s_ref = res_ref.steps.last().expect("uniform final step");
    let s_cpu = res_cpu.steps.last().expect("sampled cpu final step");
    let s_gpu = res_gpu.steps.last().expect("sampled gpu final step");

    assert_close("sampled mx", s_cpu.mx, s_gpu.mx, 1.0e-4);
    assert_close("sampled my", s_cpu.my, s_gpu.my, 1.0e-4);
    assert_close("sampled mz", s_cpu.mz, s_gpu.mz, 1.0e-4);
    assert_close("sampled E_total", s_cpu.e_total, s_gpu.e_total, 1.0e-4);

    let dm = ((s_cpu.mx - s_ref.mx).powi(2)
        + (s_cpu.my - s_ref.my).powi(2)
        + (s_cpu.mz - s_ref.mz).powi(2))
    .sqrt();
    let e_scale = s_cpu.e_total.abs().max(s_ref.e_total.abs()).max(1.0e-24);
    let rel_de = (s_cpu.e_total - s_ref.e_total).abs() / e_scale;
    assert!(
        dm > 1.0e-5 || rel_de > 1.0e-5,
        "Sampled Ku1/AnisotropyAxis had no measurable effect vs uniform reference (dm={dm:.3e}, rel_de={rel_de:.3e})"
    );
}
