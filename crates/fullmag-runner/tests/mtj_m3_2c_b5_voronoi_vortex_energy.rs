#![cfg(all(feature = "cuda", feature = "fem-gpu"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::plan;
use fullmag_runner::hysteresis::HysteresisPoint;
use fullmag_runner::mtj_sweeps::{BiasCurrentSweepPoint, MtjSweepManifestV1};
use fullmag_runner::{
    is_native_fdm_cuda_available, is_native_fem_cpu_available, is_native_fem_gpu_available,
    run_problem, RunStatus,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
static GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-b5-m32c-{tag}-{}-{seq}",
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

fn acquire_all_four_lanes(test_name: &str) -> Option<std::sync::MutexGuard<'static, ()>> {
    let require_cuda = std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() == Ok("1");
    let fdm_gpu_ok = is_native_fdm_cuda_available();
    let fem_cpu_ok = is_native_fem_cpu_available();
    let fem_gpu_ok = is_native_fem_gpu_available();
    if require_cuda {
        assert!(
            fdm_gpu_ok,
            "{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but FDM CUDA backend is unavailable"
        );
        assert!(
            fem_cpu_ok,
            "{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but FEM CPU backend is unavailable"
        );
        assert!(
            fem_gpu_ok,
            "{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but FEM GPU backend is unavailable"
        );
    }
    if !(fdm_gpu_ok && fem_cpu_ok && fem_gpu_ok) {
        return None;
    }
    Some(
        GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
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

fn with_vortex_diagnostics(mut ir: ProblemIR, target_object_id: &str) -> ProblemIR {
    ir.problem_meta.runtime_metadata.insert(
        "vortex_diagnostics".to_string(),
        serde_json::json!({
            "target_object_id": target_object_id,
            "min_abs_mz": 0.5,
            "centroid_exponent": 4.0,
            "chirality_inner_radius": 15.0e-9,
            "aperture_radius": 16.0e-9,
        }),
    );
    ir
}

fn vortex_texture(polarity: i32, chirality: i32, core_radius_m: f64) -> InitialMagnetizationIR {
    InitialMagnetizationIR::PresetTexture {
        preset_kind: "vortex".to_string(),
        preset_version: 2,
        preset_params: BTreeMap::from([
            ("circulation".to_string(), serde_json::json!(chirality)),
            ("core_polarity".to_string(), serde_json::json!(polarity)),
            ("core_radius".to_string(), serde_json::json!(core_radius_m)),
            ("plane".to_string(), serde_json::json!("xy")),
        ]),
        mapping: TextureMappingIR::default(),
        texture_transform: TextureTransform3DIR::default(),
    }
}

fn read_metadata_json(dir: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir.join("metadata.json"))
        .unwrap_or_else(|e| panic!("missing metadata.json in {}: {e}", dir.display()));
    serde_json::from_str(&raw).expect("parse metadata.json")
}

fn assert_close(label: &str, lhs: f64, rhs: f64, rel_tol: f64, abs_tol: f64) {
    assert!(
        lhs.is_finite() && rhs.is_finite(),
        "{label}: non-finite lhs={lhs} rhs={rhs}"
    );
    let scale = lhs.abs().max(rhs.abs());
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= rel_tol * scale + abs_tol,
        "{label}: lhs={lhs:.12e} rhs={rhs:.12e} diff={diff:.3e} (rel_tol={rel_tol:.1e}, abs_tol={abs_tol:.1e})"
    );
}

fn assert_strict_fdm_gpu_provenance(label: &str, prov: &serde_json::Value, multilayer: bool) {
    let engine = prov["execution_engine"].as_str().unwrap_or("");
    if multilayer {
        assert_eq!(
            engine, "cuda_native_multilayer_convolution",
            "{label}: unexpected multilayer GPU engine in {prov}"
        );
        let telem = &prov["fdm_multilayer_transfer_telemetry"];
        assert_eq!(telem["warm_step_h2d_transfer_count"], 0, "{label}: {prov}");
        assert_eq!(telem["warm_step_d2h_transfer_count"], 0, "{label}: {prov}");
    } else {
        assert!(
            engine == "cuda_fdm" || engine == "fdm_cuda",
            "{label}: unexpected single-grid FDM GPU engine '{engine}' in {prov}"
        );
    }
    assert_eq!(prov["precision"], "double", "{label}: {prov}");
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "{label}: FDM GPU unexpectedly fell back to CPU: {prov}"
    );
}

fn assert_strict_fem_gpu_provenance(label: &str, prov: &serde_json::Value) {
    assert_eq!(
        prov["execution_engine"], "fem_native_gpu",
        "{label}: expected execution_engine == fem_native_gpu, got {prov}"
    );
    let receipt = &prov["fem_gpu_execution_receipt"];
    assert!(
        receipt.is_object(),
        "{label}: missing fem_gpu_execution_receipt in {prov}"
    );
    assert_eq!(receipt["resolved"], "device_resident", "{label}: {receipt}");
    assert_eq!(receipt["executed"], "cuda_fem", "{label}: {receipt}");
    assert_eq!(receipt["fallback_count"], 0, "{label}: {receipt}");
    assert_eq!(receipt["executed_host_operator_mask"], 0, "{label}: {receipt}");
    assert_eq!(receipt["hot_loop_compute_h2d_bytes"], 0, "{label}: {receipt}");
    assert_eq!(receipt["hot_loop_compute_d2h_bytes"], 0, "{label}: {receipt}");
    assert_eq!(receipt["hot_loop_compute_host_sync_count"], 0, "{label}: {receipt}");
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "{label}: FEM GPU unexpectedly fell back: {prov}"
    );
}

fn assert_vortex_row_parity(
    label: &str,
    lhs: &fullmag_quantities::step_data::VortexCoreObservablesRow,
    rhs: &fullmag_quantities::step_data::VortexCoreObservablesRow,
    rel_tol: f64,
) {
    assert_eq!(lhs.polarity, rhs.polarity, "{label}: polarity mismatch");
    assert_eq!(lhs.chirality, rhs.chirality, "{label}: chirality mismatch");
    assert_eq!(
        lhs.multi_core_detected, rhs.multi_core_detected,
        "{label}: multi_core_detected mismatch"
    );
    assert_close(&format!("{label}.x_m"), lhs.x_m, rhs.x_m, rel_tol, 1.0e-15);
    assert_close(&format!("{label}.y_m"), lhs.y_m, rhs.y_m, rel_tol, 1.0e-15);
    assert_close(
        &format!("{label}.core_radius_m"),
        lhs.core_radius_m,
        rhs.core_radius_m,
        rel_tol,
        1.0e-15,
    );
    assert_close(
        &format!("{label}.core_local_energy_j"),
        lhs.core_local_energy_j,
        rhs.core_local_energy_j,
        rel_tol,
        1.0e-26,
    );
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

                for tet in [
                    [c000, c100, c110, c111],
                    [c000, c110, c010, c111],
                    [c000, c010, c011, c111],
                    [c000, c011, c001, c111],
                    [c000, c001, c101, c111],
                    [c000, c101, c100, c111],
                ] {
                    assert!(tet_det3(&nodes, tet) > 0.0, "inverted tet {tet:?}");
                    tets.push(tet);
                }
            }
        }
    }

    let mut face_counts: BTreeMap<[u32; 3], (usize, [u32; 3])> = BTreeMap::new();
    for &[n0, n1, n2, n3] in &tets {
        for face in [[n1, n2, n3], [n0, n3, n2], [n0, n1, n3], [n0, n2, n1]] {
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

fn voronoi_field_for(object_id: &str, grain_size_m: f64, seed: u64) -> VoronoiParameterFieldIR {
    VoronoiParameterFieldIR {
        kind: "voronoi_granular".to_string(),
        schema_version: "voronoi_granular_field.v1".to_string(),
        object_id: object_id.to_string(),
        grain_size: grain_size_m,
        seed,
        ms_std: 0.08,
        ku1_mean: 3.0e4,
        ku1_std: 1.2e4,
        axis_distribution: VoronoiAxisDistributionIR::UniformInPlane,
        gb_exchange_scale: 0.70,
        cone_angle_rad: None,
        cone_axis: None,
    }
}

fn standalone_fdm_vortex_disk_ir(
    dt_s: f64,
    init: InitialMagnetizationIR,
    with_voronoi: bool,
) -> ProblemIR {
    let diameter = 100.0e-9;
    let thickness = 10.0e-9;
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "b5_t0_standalone_fdm_vortex".to_string();
    ir.geometry = GeometryIR {
        entries: vec![GeometryEntryIR::Translate {
            name: "fl".to_string(),
            base: Box::new(GeometryEntryIR::Cylinder {
                name: "fl_cyl".to_string(),
                radius: 0.5 * diameter,
                height: thickness,
                axis: [0.0, 0.0, 1.0],
            }),
            by: [0.0, 0.0, 0.5 * thickness],
        }],
    };
    ir.regions = vec![RegionIR {
        name: "fl_reg".to_string(),
        geometry: "fl".to_string(),
    }];
    ir.materials = vec![MaterialIR {
        name: "CoFeSiB".to_string(),
        saturation_magnetisation: 550.0e3,
        exchange_stiffness: 13.0e-12,
        damping: 0.05,
        uniaxial_anisotropy: None,
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    }];
    ir.magnets = vec![MagnetIR {
        name: "fl".to_string(),
        object_id: Some("fl".to_string()),
        region: "fl_reg".to_string(),
        material: "CoFeSiB".to_string(),
        initial_magnetization: Some(init),
        absorbing_boundary: None,
    }];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        },
        EnergyTermIR::Zeeman {
            b: [0.005, -0.003, 0.0],
        },
    ];
    if with_voronoi {
        ir.voronoi_fields
            .push(voronoi_field_for("fl", 15.0e-9, 20261206));
    }
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, 5.0e-9],
            default_cell: Some([5.0e-9, 5.0e-9, 5.0e-9]),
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
            outputs: vec![
                OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: dt_s,
                },
            ],
        },
        mechanics: None,
    };
    with_vortex_diagnostics(ir, "fl")
}

fn standalone_fem_vortex_slab_ir(
    dt_s: f64,
    init: InitialMagnetizationIR,
    with_voronoi: bool,
) -> ProblemIR {
    let lx = 100.0e-9;
    let ly = 100.0e-9;
    let lz = 10.0e-9;
    let mesh = build_positive_tet_slab_mesh("fl", 10, 10, 1, lx, ly, lz);

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "b5_t0_standalone_fem_vortex".to_string();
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
            name: "fl".to_string(),
            base: Box::new(GeometryEntryIR::Box {
                name: "fl_box".to_string(),
                size: [lx, ly, lz],
            }),
            by: [0.0, 0.0, 0.5 * lz],
        }],
    };
    ir.regions = vec![RegionIR {
        name: "fl_reg".to_string(),
        geometry: "fl".to_string(),
    }];
    ir.materials = vec![MaterialIR {
        name: "CoFeSiB".to_string(),
        saturation_magnetisation: 550.0e3,
        exchange_stiffness: 13.0e-12,
        damping: 0.05,
        uniaxial_anisotropy: None,
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    }];
    ir.magnets = vec![MagnetIR {
        name: "fl".to_string(),
        object_id: Some("fl".to_string()),
        region: "fl_reg".to_string(),
        material: "CoFeSiB".to_string(),
        initial_magnetization: Some(init),
        absorbing_boundary: None,
    }];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.005, -0.003, 0.0],
        },
    ];
    if with_voronoi {
        ir.voronoi_fields
            .push(voronoi_field_for("fl", 18.0e-9, 20261207));
    }
    ir.geometry_assets = Some(GeometryAssetsIR {
        fdm_grid_assets: Vec::new(),
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "fl".to_string(),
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
            outputs: vec![
                OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_state".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: dt_s,
                },
            ],
        },
        mechanics: None,
    };
    with_vortex_diagnostics(ir, "fl")
}

#[test]
fn b5_t0_standalone_voronoi_vortex_4lane_core_energy_parity() {
    let Some(_guard) = acquire_all_four_lanes("b5_t0_standalone_voronoi_vortex_4lane_core_energy_parity") else {
        return;
    };

    let dt_s = 2.0e-13;
    let until_s = 4.0e-12;
    let init = vortex_texture(1, 1, 12.0e-9);
    let tmp = TempDirGuard::new("test1");

    // 1. FDM CPU vs FDM GPU on circular Voronoi vortex disk + uniform baseline
    let fdm_uniform =
        with_runtime_device(standalone_fdm_vortex_disk_ir(dt_s, init.clone(), false), "cpu");
    let fdm_voronoi_base = standalone_fdm_vortex_disk_ir(dt_s, init.clone(), true);
    let fdm_voronoi_cpu = with_runtime_device(fdm_voronoi_base.clone(), "cpu");
    let fdm_voronoi_gpu = with_runtime_device(fdm_voronoi_base, "cuda");

    let d_fdm_u = tmp.path().join("fdm-u");
    let d_fdm_c = tmp.path().join("fdm-c");
    let d_fdm_g = tmp.path().join("fdm-g");
    fs::create_dir_all(&d_fdm_u).unwrap();
    fs::create_dir_all(&d_fdm_c).unwrap();
    fs::create_dir_all(&d_fdm_g).unwrap();

    let res_fdm_u = run_problem(&fdm_uniform, until_s, &d_fdm_u).expect("FDM uniform CPU");
    let res_fdm_c = run_problem(&fdm_voronoi_cpu, until_s, &d_fdm_c).expect("FDM Voronoi CPU");
    let res_fdm_g = run_problem(&fdm_voronoi_gpu, until_s, &d_fdm_g).expect("FDM Voronoi GPU");

    assert_eq!(res_fdm_u.status, RunStatus::Completed);
    assert_eq!(res_fdm_c.status, RunStatus::Completed);
    assert_eq!(res_fdm_g.status, RunStatus::Completed);

    let meta_fdm_g = read_metadata_json(&d_fdm_g);
    assert_strict_fdm_gpu_provenance("fdm_voronoi_gpu", &meta_fdm_g["execution_provenance"], false);

    let su_fdm = res_fdm_u.steps.last().expect("fdm uniform final");
    let sc_fdm = res_fdm_c.steps.last().expect("fdm cpu final");
    let sg_fdm = res_fdm_g.steps.last().expect("fdm gpu final");

    let vcu_fdm = su_fdm.vortex_core.expect("fdm uniform vortex_core");
    let vcc_fdm = sc_fdm.vortex_core.expect("fdm cpu vortex_core");
    let vcg_fdm = sg_fdm.vortex_core.expect("fdm gpu vortex_core");
    assert_eq!(vcc_fdm.polarity, 1);
    assert_eq!(vcc_fdm.chirality, 1);
    assert!(vcc_fdm.core_radius_m.is_finite() && vcc_fdm.core_radius_m > 0.0);
    assert!(vcc_fdm.core_local_energy_j.is_finite() && vcc_fdm.core_local_energy_j.abs() > 1.0e-23);

    assert_vortex_row_parity("fdm_voronoi_vortex", &vcg_fdm, &vcc_fdm, 1.0e-4);
    assert_close("fdm_voronoi.e_total", sg_fdm.e_total, sc_fdm.e_total, 1.0e-4, 1.0e-26);

    let fdm_energy_shift = (vcc_fdm.core_local_energy_j - vcu_fdm.core_local_energy_j).abs()
        / vcu_fdm.core_local_energy_j.abs().max(1.0e-26);
    let fdm_e_tot_shift = (sc_fdm.e_total - su_fdm.e_total).abs() / su_fdm.e_total.abs().max(1.0e-26);
    assert!(
        fdm_energy_shift > 1.0e-4 || fdm_e_tot_shift > 1.0e-4,
        "FDM Voronoi disorder showed negligible shift vs uniform: rel_ecore={fdm_energy_shift:.3e} rel_etot={fdm_e_tot_shift:.3e}"
    );

    // 2. FEM CPU vs FEM GPU on Tet4 Voronoi vortex slab + uniform baseline
    let fem_uniform =
        with_runtime_device(standalone_fem_vortex_slab_ir(dt_s, init.clone(), false), "cpu");
    let fem_voronoi_base = standalone_fem_vortex_slab_ir(dt_s, init, true);
    let fem_voronoi_cpu = with_runtime_device(fem_voronoi_base.clone(), "cpu");
    let fem_voronoi_gpu = with_runtime_device(fem_voronoi_base, "cuda");

    let d_fem_u = tmp.path().join("fem-u");
    let d_fem_c = tmp.path().join("fem-c");
    let d_fem_g = tmp.path().join("fem-g");
    fs::create_dir_all(&d_fem_u).unwrap();
    fs::create_dir_all(&d_fem_c).unwrap();
    fs::create_dir_all(&d_fem_g).unwrap();

    let res_fem_u = run_problem(&fem_uniform, until_s, &d_fem_u).expect("FEM uniform CPU");
    let res_fem_c = run_problem(&fem_voronoi_cpu, until_s, &d_fem_c).expect("FEM Voronoi CPU");
    let res_fem_g = run_problem(&fem_voronoi_gpu, until_s, &d_fem_g).expect("FEM Voronoi GPU");

    assert_eq!(res_fem_u.status, RunStatus::Completed);
    assert_eq!(res_fem_c.status, RunStatus::Completed);
    assert_eq!(res_fem_g.status, RunStatus::Completed);

    let meta_fem_g = read_metadata_json(&d_fem_g);
    assert_strict_fem_gpu_provenance("fem_voronoi_gpu", &meta_fem_g["execution_provenance"]);

    let su_fem = res_fem_u.steps.last().expect("fem uniform final");
    let sc_fem = res_fem_c.steps.last().expect("fem cpu final");
    let sg_fem = res_fem_g.steps.last().expect("fem gpu final");

    let vcu_fem = su_fem.vortex_core.expect("fem uniform vortex_core");
    let vcc_fem = sc_fem.vortex_core.expect("fem cpu vortex_core");
    let vcg_fem = sg_fem.vortex_core.expect("fem gpu vortex_core");
    assert_eq!(vcc_fem.polarity, 1);
    assert_eq!(vcc_fem.chirality, 1);
    assert!(vcc_fem.core_radius_m.is_finite() && vcc_fem.core_radius_m > 0.0);
    assert!(vcc_fem.core_local_energy_j.is_finite() && vcc_fem.core_local_energy_j.abs() > 1.0e-23);

    assert_vortex_row_parity("fem_voronoi_vortex", &vcg_fem, &vcc_fem, 1.0e-4);
    assert_close("fem_voronoi.e_total", sg_fem.e_total, sc_fem.e_total, 1.0e-4, 1.0e-26);

    let fem_energy_shift = (vcc_fem.core_local_energy_j - vcu_fem.core_local_energy_j).abs()
        / vcu_fem.core_local_energy_j.abs().max(1.0e-26);
    let fem_e_tot_shift = (sc_fem.e_total - su_fem.e_total).abs() / su_fem.e_total.abs().max(1.0e-26);
    assert!(
        fem_energy_shift > 1.0e-4 || fem_e_tot_shift > 1.0e-4,
        "FEM Voronoi disorder showed negligible shift vs uniform: rel_ecore={fem_energy_shift:.3e} rel_etot={fem_e_tot_shift:.3e}"
    );
}

#[test]
fn b5_t0_voronoi_vortex_hysteresis_4lane_landscape_and_zarr() {
    let Some(_guard) = acquire_all_four_lanes("b5_t0_voronoi_vortex_hysteresis_4lane_landscape_and_zarr") else {
        return;
    };

    let dt_s = 5.0e-13;
    let init = vortex_texture(1, 1, 12.0e-9);
    let make_hyst_study = || -> StudyIR {
        StudyIR::Hysteresis {
            field_min_mT: None,
            field_max_mT: None,
            field_step_mT: None,
            field_values_mT: Some(vec![0.0, 4.0, -4.0]),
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
                steps: vec![SettleStepIR::Relax {
                    method: "llg_overdamped".to_string(),
                    alpha: 0.5,
                    torque_tolerance: 100.0,
                    max_steps: 8,
                    applies_to: None,
                    stop_criteria: None,
                    timestep_s: Some(dt_s),
                    max_pseudotime_s: None,
                    max_physical_time_s: None,
                    on_non_convergence: "continue_with_warning".to_string(),
                    retry_timestep_scale: None,
                    retry_max_attempts: None,
                }],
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
            per_layer_magnetization: false,
            dc_bias_current: 0.0,
            circuit_id: None,
            bias_field_mT: None,
            dynamics: None,
            supervisor: None,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![
                    OutputIR::Scalar {
                        name: "E_total".to_string(),
                        every_seconds: dt_s,
                    },
                    OutputIR::Scalar {
                        name: "vortex_core_local_energy".to_string(),
                        every_seconds: dt_s,
                    },
                ],
            },
        }
    };

    let tmp = TempDirGuard::new("test2-hyst");

    let mut fdm_base = standalone_fdm_vortex_disk_ir(dt_s, init.clone(), true);
    fdm_base.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        },
    ];
    fdm_base.study = make_hyst_study();

    let mut fem_base = standalone_fem_vortex_slab_ir(dt_s, init, true);
    fem_base.energy_terms = vec![EnergyTermIR::Exchange];
    fem_base.study = make_hyst_study();

    let read_pts = |dir: &Path| -> Vec<HysteresisPoint> {
        serde_json::from_str(
            &fs::read_to_string(dir.join("hysteresis_points.json"))
                .unwrap_or_else(|e| panic!("missing hysteresis_points.json in {}: {e}", dir.display())),
        )
        .expect("parse hysteresis_points.json")
    };

    let assert_hyst_pair = |lane: &str, ir_base: ProblemIR| {
        let d_cpu = tmp.path().join(format!("{lane}-cpu"));
        let d_gpu = tmp.path().join(format!("{lane}-gpu"));
        fs::create_dir_all(&d_cpu).unwrap();
        fs::create_dir_all(&d_gpu).unwrap();

        let r_cpu = run_problem(&with_runtime_device(ir_base.clone(), "cpu"), 0.0, &d_cpu)
            .unwrap_or_else(|e| panic!("{lane} CPU hysteresis failed: {}", e.message));
        let r_gpu = run_problem(&with_runtime_device(ir_base, "cuda"), 0.0, &d_gpu)
            .unwrap_or_else(|e| panic!("{lane} GPU hysteresis failed: {}", e.message));
        assert_eq!(r_cpu.status, RunStatus::Completed);
        assert_eq!(r_gpu.status, RunStatus::Completed);

        let pts_cpu = read_pts(&d_cpu);
        let pts_gpu = read_pts(&d_gpu);
        assert_eq!(pts_cpu.len(), 3, "{lane}: expected 3 hysteresis points");
        assert_eq!(pts_gpu.len(), 3, "{lane}: expected 3 hysteresis points");

        for (dir, kind) in [(&d_cpu, "cpu"), (&d_gpu, "gpu")] {
            assert!(
                dir.join("hysteresis.zarr/observables/vortex_core_local_energy_j/.zarray")
                    .is_file(),
                "{lane} {kind}: missing vortex_core_local_energy_j Zarr dataset"
            );
            assert!(
                dir.join("hysteresis.zarr/observables/vortex_core_x_m/.zarray")
                    .is_file(),
                "{lane} {kind}: missing vortex_core_x_m Zarr dataset"
            );
        }

        for (i, (pc, pg)) in pts_cpu.iter().zip(pts_gpu.iter()).enumerate() {
            assert_eq!(pc.vortex_core_polarity, Some(1), "{lane}[{i}] cpu P");
            assert_eq!(pg.vortex_core_polarity, Some(1), "{lane}[{i}] gpu P");
            assert_eq!(pc.vortex_core_chirality, Some(1), "{lane}[{i}] cpu C");
            assert_eq!(pg.vortex_core_chirality, Some(1), "{lane}[{i}] gpu C");

            let rc = pc.vortex_core_radius_m.expect("cpu radius");
            let rg = pg.vortex_core_radius_m.expect("gpu radius");
            let ec = pc.vortex_core_local_energy_j.expect("cpu core energy");
            let eg = pg.vortex_core_local_energy_j.expect("gpu core energy");
            assert!(rc.is_finite() && rc > 0.0);
            assert!(ec.is_finite() && ec.abs() > 1.0e-23, "{lane}[{i}] ec={ec}");
            assert_close(&format!("{lane}[{i}].x_m"), pg.vortex_core_x_m.unwrap(), pc.vortex_core_x_m.unwrap(), 1.0e-4, 1.0e-15);
            assert_close(&format!("{lane}[{i}].y_m"), pg.vortex_core_y_m.unwrap(), pc.vortex_core_y_m.unwrap(), 1.0e-4, 1.0e-15);
            assert_close(&format!("{lane}[{i}].radius_m"), rg, rc, 1.0e-4, 1.0e-15);
            assert_close(&format!("{lane}[{i}].core_local_energy_j"), eg, ec, 1.0e-4, 1.0e-26);
        }

        let prov_gpu: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(d_gpu.join("hysteresis_execution_provenance.json")).unwrap(),
        )
        .unwrap();
        if lane == "fem" {
            assert_strict_fem_gpu_provenance("hyst_fem_gpu", &prov_gpu);
        } else {
            assert_strict_fdm_gpu_provenance("hyst_fdm_gpu", &prov_gpu, false);
        }
    };

    assert_hyst_pair("fdm", fdm_base);
    assert_hyst_pair("fem", fem_base);
}

// ── Split-interface Prism6 FEM MTJ vortex builder (adapted from M2.2e) ───────

fn tri_area_m2(nodes: &[[f64; 3]], tri: [u32; 3]) -> f64 {
    let a = nodes[tri[0] as usize];
    let b = nodes[tri[1] as usize];
    let c = nodes[tri[2] as usize];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cr = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    0.5 * (cr[0] * cr[0] + cr[1] * cr[1] + cr[2] * cr[2]).sqrt()
}

fn family_name(ct: FemCellTypeIR) -> &'static str {
    match ct {
        FemCellTypeIR::Prism6 => "prism6",
        FemCellTypeIR::Pyramid5 => "pyramid5",
        FemCellTypeIR::Tet4 => "tet4",
        FemCellTypeIR::Hex8 => "hex8",
    }
}

fn part_name(part: FemCellMeshPartIR) -> &'static str {
    match part {
        FemCellMeshPartIR::Magnetic => "magnetic",
        FemCellMeshPartIR::TransitionAir => "transition_air",
        FemCellMeshPartIR::FarAir => "far_air",
    }
}

fn facet_family_name(ft: FemFacetTypeIR) -> &'static str {
    match ft {
        FemFacetTypeIR::Tri3 => "tri3",
        FemFacetTypeIR::Quad4 => "quad4",
    }
}

fn facet_role_name(role: FemFacetRoleIR) -> &'static str {
    match role {
        FemFacetRoleIR::Exterior => "exterior",
        FemFacetRoleIR::MaterialInterface => "material_interface",
        FemFacetRoleIR::PeriodicSeam => "periodic_seam",
    }
}

fn make_body_material_field(
    object_id: &str,
    nod: &str,
    eod: &str,
    marker: u32,
    mat: &MaterialIR,
    topo: &str,
) -> BodyMaterialFieldV3IR {
    let mut field = BodyMaterialFieldV3IR {
        object_id: object_id.to_string(),
        field_basis: "element_dg0".to_string(),
        coefficient_domains: vec![
            "Ms".to_string(),
            "Aex".to_string(),
            "alpha".to_string(),
            "Ku1".to_string(),
            "anisotropy_axis".to_string(),
        ],
        air_interpolation_policy: "forbidden".to_string(),
        cross_body_interpolation_policy: "forbidden".to_string(),
        node_order_digest: nod.to_string(),
        element_order_digest: eod.to_string(),
        field_digest: String::new(),
        values: BTreeMap::from([
            ("Ms".to_string(), serde_json::json!(mat.saturation_magnetisation)),
            ("Aex".to_string(), serde_json::json!(mat.exchange_stiffness)),
            ("alpha".to_string(), serde_json::json!(mat.damping)),
            (
                "Ku1".to_string(),
                serde_json::json!(mat.uniaxial_anisotropy.unwrap_or(0.0)),
            ),
            (
                "anisotropy_axis".to_string(),
                serde_json::json!(mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0])),
            ),
        ]),
    };
    field.field_digest =
        mixed_v3_body_material_field_digest(&field, "v3", topo, marker, marker).unwrap();
    field
}

fn attach_vortex_disk_split_two_layer_v3_mesh(
    ir: &mut ProblemIR,
    radius_m: f64,
    inner_r_m: f64,
    l1: f64,
    l2: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    let n_sec = 8usize;
    let pts_per_plane = 1 + 2 * n_sec;
    let z_levels = [0.0, l1, l1, l1 + l2];
    let inner_frac = inner_r_m / radius_m;
    let mut nodes = Vec::with_capacity(4 * pts_per_plane);
    for &z in &z_levels {
        nodes.push([0.0, 0.0, z]);
        for &r in &[inner_frac * radius_m, radius_m] {
            for k in 0..n_sec {
                let ang = 2.0 * std::f64::consts::PI * (k as f64) / (n_sec as f64);
                nodes.push([r * ang.cos(), r * ang.sin(), z]);
            }
        }
    }

    let mut tris_ccw = Vec::<[u32; 3]>::with_capacity(3 * n_sec);
    for k in 0..n_sec {
        let kn = (k + 1) % n_sec;
        let i0 = 1 + k as u32;
        let i1 = 1 + kn as u32;
        let o0 = (1 + n_sec + k) as u32;
        let o1 = (1 + n_sec + kn) as u32;
        tris_ccw.push([0, i0, i1]);
        tris_ccw.push([i0, o0, o1]);
        tris_ccw.push([i0, o1, i1]);
    }

    let mut cell_types = Vec::new();
    let mut cell_offsets = vec![0u32];
    let mut cell_nodes = Vec::new();
    let mut cell_markers = Vec::new();
    let mut cell_parts = Vec::new();
    let mut cell_ordinals = Vec::new();

    for (lo_off, hi_off, marker) in [
        (0u32, pts_per_plane as u32, 1u32),
        (2 * pts_per_plane as u32, 3 * pts_per_plane as u32, 2u32),
    ] {
        for &[a, b, c] in &tris_ccw {
            let ord = cell_types.len() as u64;
            cell_types.push(FemCellTypeIR::Prism6);
            cell_nodes.extend_from_slice(&[
                lo_off + a,
                lo_off + b,
                lo_off + c,
                hi_off + a,
                hi_off + b,
                hi_off + c,
            ]);
            cell_offsets.push(cell_nodes.len() as u32);
            cell_markers.push(marker);
            cell_parts.push(FemCellMeshPartIR::Magnetic);
            cell_ordinals.push(ord);
        }
    }

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut add_facet = |ft: FemFacetTypeIR, role: FemFacetRoleIR, verts: &[u32], marker: u32| -> u64 {
        let ord = facet_types.len() as u64;
        facet_types.push(ft);
        facet_roles.push(role);
        boundary_markers.push(marker);
        facet_nodes.extend_from_slice(verts);
        facet_offsets.push(facet_nodes.len() as u32);
        ord
    };

    for &[a, b, c] in &tris_ccw {
        add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[a, c, b], 2);
    }
    let rl_top_off = pts_per_plane as u32;
    let fl_bot_off = 2 * pts_per_plane as u32;
    let mut gamma_pairs = Vec::with_capacity(tris_ccw.len());
    let mut area_tot = 0.0_f64;
    for &[a, b, c] in &tris_ccw {
        let m_tri = [rl_top_off + a, rl_top_off + b, rl_top_off + c];
        let ord_m = add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::MaterialInterface, &m_tri, 102);
        let p_tri = [fl_bot_off + a, fl_bot_off + b, fl_bot_off + c];
        let ord_p = add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::MaterialInterface, &p_tri, 103);
        let area = tri_area_m2(&nodes, m_tri);
        area_tot += area;
        gamma_pairs.push(InterfaceFacetPairV3IR {
            minus_facet_global_ordinal: ord_m,
            plus_facet_global_ordinal: ord_p,
            minus_nodes: m_tri,
            plus_nodes: p_tri,
            area_m2: area,
        });
    }
    let fl_top_off = 3 * pts_per_plane as u32;
    for &[a, b, c] in &tris_ccw {
        add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            &[fl_top_off + a, fl_top_off + b, fl_top_off + c],
            2,
        );
    }
    for (lo_off, hi_off) in [(0u32, rl_top_off), (fl_bot_off, fl_top_off)] {
        for k in 0..n_sec {
            let kn = (k + 1) % n_sec;
            let o0 = (1 + n_sec + k) as u32;
            let o1 = (1 + n_sec + kn) as u32;
            add_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                &[lo_off + o0, lo_off + o1, hi_off + o1, hi_off + o0],
                2,
            );
        }
    }

    let facet_count = facet_types.len();
    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "b5-vortex-mtj-disk".to_string(),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: cell_ordinals,
            mesh_parts: cell_parts,
        },
        element_markers: cell_markers,
        facets: FemFacetConnectivityIR {
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
            global_ordinals: (0..facet_count as u64).collect(),
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: Default::default(),
    };

    let mut jacobians: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut scaled_j: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut by_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut by_part: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut mag_vol = 0.0_f64;
    let mut per_marker_vols = BTreeMap::new();
    let mut per_marker_elems: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    let mut per_marker_nodes: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut per_marker_families: BTreeMap<u32, BTreeMap<String, u64>> = BTreeMap::new();
    for elem_idx in 0..mesh.cells.types.len() {
        let ct = mesh.cells.types[elem_idx];
        let mk = mesh.element_markers[elem_idx];
        let part = mesh.cells.mesh_parts[elem_idx];
        let node_ids = mesh.cells.item_nodes(elem_idx).unwrap();
        let pts: Vec<[f64; 3]> = node_ids.iter().map(|&n| mesh.nodes[n as usize]).collect();
        let fam = family_name(ct).to_string();
        jacobians.entry(fam.clone()).or_default().extend(cell_jacobian_determinants(ct, &pts));
        scaled_j.entry(fam.clone()).or_default().extend(cell_scaled_jacobians(ct, &pts));
        let vol = cell_volume(ct, &pts).unwrap();
        *by_marker.entry(mk.to_string()).or_default().entry(fam.clone()).or_insert(0) += 1;
        *by_part.entry(part_name(part).to_string()).or_default().entry(fam.clone()).or_insert(0) += 1;
        mag_vol += vol;
        *per_marker_vols.entry(mk).or_insert(0.0) += vol;
        per_marker_elems.entry(mk).or_default().push(mesh.cells.global_ordinals[elem_idx]);
        *per_marker_families.entry(mk).or_default().entry(fam).or_insert(0) += 1;
        let nset = per_marker_nodes.entry(mk).or_default();
        for &nid in node_ids {
            nset.insert(nid);
        }
    }
    let mut jmin = BTreeMap::new();
    for (k, v) in jacobians {
        jmin.insert(k, v.into_iter().min_by(f64::total_cmp).unwrap());
    }
    let mut sjmin = BTreeMap::new();
    let mut sjp05 = BTreeMap::new();
    for (k, mut v) in scaled_j {
        v.sort_by(f64::total_cmp);
        sjmin.insert(k.clone(), v[0]);
        let idx = ((v.len() - 1) * 5) / 100;
        sjp05.insert(k, v[idx]);
    }
    let mut facet_map: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for idx in 0..mesh.facets.types.len() {
        let key = format!("{}:{}", facet_role_name(mesh.facets.roles[idx]), mesh.boundary_markers[idx]);
        *facet_map
            .entry(key)
            .or_default()
            .entry(facet_family_name(mesh.facets.types[idx]).to_string())
            .or_insert(0) += 1;
    }

    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_rl = mixed_v3_node_order_digest(&per_marker_nodes[&1]);
    let nod_fl = mixed_v3_node_order_digest(&per_marker_nodes[&2]);
    let eod_rl = mixed_v3_element_order_digest(&per_marker_elems[&1]);
    let eod_fl = mixed_v3_element_order_digest(&per_marker_elems[&2]);

    let mut gamma_mgo = InterfaceMarkerV3IR {
        marker_name: "Gamma_MgO".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "rl".to_string(),
        plus_object_id: Some("fl".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "split_coincident_pair".to_string(),
        facet_count: gamma_pairs.len() as u64,
        area_m2: area_tot,
        max_in_plane_offset_m: 0.0,
        facet_pairs: gamma_pairs,
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let tie_pairs: Vec<[u32; 2]> = (0..pts_per_plane as u32)
        .map(|k| [rl_top_off + k, fl_bot_off + k])
        .collect();
    let tie_digest = Some(mixed_v3_scalar_tie_pairs_digest(&tie_pairs));

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "rl".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([radius_m, radius_m]),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: per_marker_families[&1].clone(),
                node_count: per_marker_nodes[&1].len() as u64,
                element_count: per_marker_elems[&1].len() as u64,
                volume_m3: per_marker_vols[&1],
                node_order_digest: nod_rl.clone(),
                element_order_digest: eod_rl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: 1,
                    realized_layer_count: 1,
                    magnetic_plane_coordinates_m: vec![0.0, l1],
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_rl.clone(),
                }),
            },
            MagneticRegionV3IR {
                object_id: "fl".to_string(),
                body_marker: 2,
                material_marker: 2,
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([radius_m, radius_m]),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: per_marker_families[&2].clone(),
                node_count: per_marker_nodes[&2].len() as u64,
                element_count: per_marker_elems[&2].len() as u64,
                volume_m3: per_marker_vols[&2],
                node_order_digest: nod_fl.clone(),
                element_order_digest: eod_fl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: 1,
                    realized_layer_count: 1,
                    magnetic_plane_coordinates_m: vec![l1, l1 + l2],
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fl.clone(),
                }),
            },
        ],
        spacer_regions: Vec::new(),
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fl".to_string(),
            body_b: "rl".to_string(),
            contact_state: "touching_split_interface".to_string(),
            min_gap_m: 0.0,
            shared_node_count: 0,
            spacer_id: None,
            interface_marker_name: Some("Gamma_MgO".to_string()),
        }],
        interface_markers: vec![gamma_mgo],
        body_material_fields: vec![
            make_body_material_field("rl", &nod_rl, &eod_rl, 1, rl_mat, &topo),
            make_body_material_field("fl", &nod_fl, &eod_fl, 2, fl_mat, &topo),
        ],
        scalar_potential_tie_pairs: tie_pairs,
        scalar_potential_tie_pairs_digest: tie_digest,
        requested_algorithm_3d: 1,
        transition_algorithm_3d: 1,
        tetrahedral_algorithm_3d: 1,
        optimizer: None,
        optimizer_iterations: 0,
        requested_sweep_direction: "z".to_string(),
        resolved_sweep_direction: "z".to_string(),
        transition_shell_thickness_m: 0.0,
        transition_shell_interface_tri3_count: 0,
        interface_marker: 10,
        outer_boundary_marker: 2,
        magnetic_bounds_min_m: [-radius_m, -radius_m, 0.0],
        magnetic_bounds_max_m: [radius_m, radius_m, l1 + l2],
        airbox_bounds_min_m: [-radius_m, -radius_m, 0.0],
        airbox_bounds_max_m: [radius_m, radius_m, l1 + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: jmin,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: sjmin,
        scaled_jacobian_p05_by_family: sjp05,
        magnetic_volume_m3: mag_vol,
        expected_magnetic_volume_m3: mag_vol,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: mag_vol,
        expected_shared_domain_volume_m3: mag_vol,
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
        facet_family_counts_by_role_marker: facet_map,
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("B5 FEM vortex MTJ v3 certificate must validate");

    let region_markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "rl".to_string(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "fl".to_string(),
            marker: 2,
        },
    ];
    ir.geometry_assets = Some(GeometryAssetsIR {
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
                effective_per_object_targets: std::collections::HashMap::new(),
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
}

#[test]
fn b5_t0_multilayer_mtj_vortex_polarity_neg1_and_fem_sweep_core_energy() {
    let Some(_guard) =
        acquire_all_four_lanes("b5_t0_multilayer_mtj_vortex_polarity_neg1_and_fem_sweep_core_energy")
    else {
        return;
    };

    let tmp = TempDirGuard::new("test3-mtj");

    // 3a. Multilayer FDM MTJ with Voronoi on free layer (P=-1, C=-1)
    let dt_ml = 1.0e-14;
    let until_ml = 2.0e-12;
    let radius_fdm = 50.0e-9;
    let t_rl = 4.0e-9;
    let t_fl = 4.0e-9;
    let mut ml_ir = ProblemIR::bootstrap_example();
    ml_ir.problem_meta.name = "b5_t0_multilayer_fdm_vortex".to_string();
    ml_ir.mtj_schema_version = Some("1.0.0".to_string());
    ml_ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "rl_cyl".to_string(),
                    radius: radius_fdm,
                    height: t_rl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, 0.5 * t_rl],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "fl_cyl".to_string(),
                    radius: radius_fdm,
                    height: t_fl,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, t_rl + 1.0e-9 + 0.5 * t_fl],
            },
        ],
    };
    ml_ir.regions = vec![
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    ml_ir.materials = vec![
        MaterialIR {
            name: "RL".to_string(),
            saturation_magnetisation: 1.05e6,
            exchange_stiffness: 18.0e-12,
            damping: 0.03,
            uniaxial_anisotropy: Some(2.0e5),
            anisotropy_axis: Some([0.0, 1.0, 0.0]),
            ..Default::default()
        },
        MaterialIR {
            name: "FL".to_string(),
            saturation_magnetisation: 550.0e3,
            exchange_stiffness: 13.0e-12,
            damping: 0.03,
            uniaxial_anisotropy: None,
            anisotropy_axis: Some([0.0, 0.0, 1.0]),
            ..Default::default()
        },
    ];
    ml_ir.magnets = vec![
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, -1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "FL".to_string(),
            initial_magnetization: Some(vortex_texture(-1, -1, 12.0e-9)),
            absorbing_boundary: None,
        },
    ];
    ml_ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::Auto,
        },
        EnergyTermIR::Zeeman {
            b: [0.004, -0.004, 0.0],
        },
    ];
    ml_ir
        .voronoi_fields
        .push(voronoi_field_for("fl", 15.0e-9, 20261208));
    ml_ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ml_ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ml_ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ml_ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [5.0e-9, 5.0e-9, t_rl],
            default_cell: Some([5.0e-9, 5.0e-9, t_rl]),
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
    ml_ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
            fixed_timestep: Some(dt_ml),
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
                    every_seconds: dt_ml,
                },
                OutputIR::Scalar {
                    name: "vortex_core_local_energy".to_string(),
                    every_seconds: dt_ml,
                },
            ],
        },
        mechanics: None,
    };
    ml_ir = with_vortex_diagnostics(ml_ir, "fl");

    let d_ml_c = tmp.path().join("ml-fdm-cpu");
    let d_ml_g = tmp.path().join("ml-fdm-gpu");
    fs::create_dir_all(&d_ml_c).unwrap();
    fs::create_dir_all(&d_ml_g).unwrap();
    let res_ml_c = run_problem(&with_runtime_device(ml_ir.clone(), "cpu"), until_ml, &d_ml_c)
        .expect("multilayer FDM CPU failed");
    let res_ml_g = run_problem(&with_runtime_device(ml_ir, "cuda"), until_ml, &d_ml_g)
        .expect("multilayer FDM GPU failed");
    assert_eq!(res_ml_c.status, RunStatus::Completed);
    assert_eq!(res_ml_g.status, RunStatus::Completed);

    let meta_ml_g = read_metadata_json(&d_ml_g);
    assert_strict_fdm_gpu_provenance("ml_fdm_gpu", &meta_ml_g["execution_provenance"], true);

    let vcc_ml = res_ml_c.steps.last().unwrap().vortex_core.expect("ml cpu vortex");
    let vcg_ml = res_ml_g.steps.last().unwrap().vortex_core.expect("ml gpu vortex");
    assert_eq!(vcc_ml.polarity, -1);
    assert_eq!(vcc_ml.chirality, -1);
    assert!(vcc_ml.core_local_energy_j.is_finite() && vcc_ml.core_local_energy_j.abs() > 1.0e-23);
    assert_vortex_row_parity("ml_fdm_vortex", &vcg_ml, &vcc_ml, 1.0e-4);

    // 3b. FEM split-interface Prism6 MTJ BiasCurrentSweep (P=-1, C=-1) verifying moving-aperture core_local_energy_j != 0
    let radius_m = 60.0e-9;
    let inner_r_m = 12.0e-9;
    let l1 = 2.0e-9;
    let l2 = 4.0e-9;
    let mut ir_bias = ProblemIR::bootstrap_example();
    ir_bias.problem_meta.name = "b5_t0_fem_mtj_sweep_vortex".to_string();
    ir_bias.mtj_schema_version = Some("1.0.0".to_string());
    ir_bias.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "rl_cyl".to_string(),
                    radius: radius_m,
                    height: l1,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, 0.5 * l1],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "fl_cyl".to_string(),
                    radius: radius_m,
                    height: l2,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, l1 + 0.5 * l2],
            },
        ],
    };
    ir_bias.regions = vec![
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    let rl_mat = MaterialIR {
        name: "CoFeB_RL".to_string(),
        saturation_magnetisation: 1.0e6,
        exchange_stiffness: 1.8e-11,
        damping: 0.05,
        uniaxial_anisotropy: Some(5.0e5),
        anisotropy_axis: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    let fl_mat = MaterialIR {
        name: "CoFeB_FL".to_string(),
        saturation_magnetisation: 550.0e3,
        exchange_stiffness: 1.3e-11,
        damping: 0.02,
        uniaxial_anisotropy: Some(1.5e4),
        anisotropy_axis: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    ir_bias.materials = vec![rl_mat.clone(), fl_mat.clone()];
    ir_bias.magnets = vec![
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB_RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(vortex_texture(-1, -1, 25.0e-9)),
            absorbing_boundary: None,
        },
    ];
    ir_bias.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.0, 0.004, 0.0],
        },
    ];
    ir_bias.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo".to_string(),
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
        v_half: None,
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1: 1.2e-4,
        torkance_dl_a2: 1.5e-5,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 2.0e-5,
        torkance_fl_b2: 3.0e-5,
        v_breakdown: 1.0,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(1.0e-9),
        reaction_on_reference: false,
        enabled: true,
    }];
    ir_bias.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "mtj_charge".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([0.0, 0.0, 0.0]),
        solve_region: None,
        conductivity_s_per_m: Some(1.0e7),
        coupling: TransportCouplingIR::default(),
        time_envelope: None,
        definition: None,
    }];
    ir_bias.spin_torque_modules = vec![SpinTorqueModuleIR::InterfaceCpp {
        current_density: None,
        current_source: Some("mtj_charge".to_string()),
        degree: 0.5,
        spin_polarization: [0.0, -1.0, 0.0],
        interface_normal: [0.0, 0.0, 1.0],
        lambda_asymmetry: 1.0,
        epsilon_prime: 0.0,
    }];
    ir_bias.external_circuits = vec![ExternalCircuitIR {
        id: "circ_bias".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo".to_string(),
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
    }];
    ir_bias.backend_policy.requested_backend = BackendTarget::Fem;
    ir_bias.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir_bias.validation_profile.execution_mode = ExecutionMode::Strict;
    ir_bias.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(serde_json::from_value(serde_json::json!({"order": 1, "hmax": 30.0e-9})).unwrap()),
        hybrid: None,
    });
    ir_bias.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(2.0e-13),
    );
    ir_bias.study = StudyIR::BiasCurrentSweep {
        schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
        currents_a: vec![0.0, 1.5e-5],
        transient_discard_s: 1.0e-12,
        window_duration_s: 4.0e-12,
        circuit_id: Some("circ_bias".to_string()),
        record_psd: false,
        record_vortex_core: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    ir_bias = with_vortex_diagnostics(ir_bias, "fl");
    attach_vortex_disk_split_two_layer_v3_mesh(
        &mut ir_bias,
        radius_m,
        inner_r_m,
        l1,
        l2,
        &rl_mat,
        &fl_mat,
    );

    let d_bias_c = tmp.path().join("bias-fem-cpu");
    let d_bias_g = tmp.path().join("bias-fem-gpu");
    fs::create_dir_all(&d_bias_c).unwrap();
    fs::create_dir_all(&d_bias_g).unwrap();
    let rb_c = run_problem(&with_runtime_device(ir_bias.clone(), "cpu"), 0.0, &d_bias_c)
        .expect("FEM BiasCurrentSweep CPU failed");
    let rb_g = run_problem(&with_runtime_device(ir_bias, "cuda"), 0.0, &d_bias_g)
        .expect("FEM BiasCurrentSweep GPU failed");
    assert_eq!(rb_c.status, RunStatus::Completed);
    assert_eq!(rb_g.status, RunStatus::Completed);

    let pb_c: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_bias_c.join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pb_g: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_bias_g.join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pb_c.len(), 2);
    assert_eq!(pb_g.len(), 2);

    for (i, (pc, pg)) in pb_c.iter().zip(pb_g.iter()).enumerate() {
        assert_eq!(pc.vortex_core_polarity, Some(-1), "fem sweep[{i}] cpu P=-1");
        assert_eq!(pg.vortex_core_polarity, Some(-1), "fem sweep[{i}] gpu P=-1");
        assert_eq!(pc.vortex_core_chirality, Some(-1), "fem sweep[{i}] cpu C=-1");
        assert_eq!(pg.vortex_core_chirality, Some(-1), "fem sweep[{i}] gpu C=-1");
        let ec = pc.vortex_core_local_energy_j.expect("cpu core_local_energy_j");
        let eg = pg.vortex_core_local_energy_j.expect("gpu core_local_energy_j");
        assert!(
            ec.is_finite() && ec.abs() > 1.0e-22,
            "FEM sweep[{i}] must compute non-zero moving-aperture core_local_energy_j (got {ec})"
        );
        assert_close(&format!("fem_sweep[{i}].core_local_energy_j"), eg, ec, 1.0e-4, 1.0e-26);
        assert_close(
            &format!("fem_sweep[{i}].core_radius_m"),
            pg.vortex_core_radius_m.unwrap(),
            pc.vortex_core_radius_m.unwrap(),
            1.0e-4,
            1.0e-15,
        );
    }

    let man_g: MtjSweepManifestV1 = serde_json::from_str(
        &fs::read_to_string(d_bias_g.join("mtj_sweep_manifest.v1.json")).unwrap(),
    )
    .unwrap();
    let man_prov = serde_json::to_value(&man_g.execution_provenance).unwrap();
    assert_strict_fem_gpu_provenance("bias_sweep_fem_gpu", &man_prov);
}

#[test]
fn b5_t0_expelled_vortex_nan_and_forced_gpu_fp32_fail_closed() {
    let Some(_guard) =
        acquire_all_four_lanes("b5_t0_expelled_vortex_nan_and_forced_gpu_fp32_fail_closed")
    else {
        return;
    };

    let dt_s = 2.0e-13;
    let until_s = 6.0e-13;
    let sat_init = InitialMagnetizationIR::Uniform {
        value: normalize3([1.0, 0.0, 0.0]),
    };
    let tmp = TempDirGuard::new("test4-expelled");

    let fdm_sat = standalone_fdm_vortex_disk_ir(dt_s, sat_init.clone(), false);
    let fem_sat = standalone_fem_vortex_slab_ir(dt_s, sat_init, false);

    for (label, ir) in [
        ("fdm_cpu", with_runtime_device(fdm_sat.clone(), "cpu")),
        ("fdm_gpu", with_runtime_device(fdm_sat, "cuda")),
        ("fem_cpu", with_runtime_device(fem_sat.clone(), "cpu")),
        ("fem_gpu", with_runtime_device(fem_sat, "cuda")),
    ] {
        let dir = tmp.path().join(label);
        fs::create_dir_all(&dir).unwrap();
        let res = run_problem(&ir, until_s, &dir)
            .unwrap_or_else(|e| panic!("{label} saturated disk failed: {}", e.message));
        assert_eq!(res.status, RunStatus::Completed, "{label}");
        let vc = res
            .steps
            .last()
            .and_then(|s| s.vortex_core)
            .unwrap_or_else(|| panic!("{label}: missing expelled vortex_core row"));
        assert_eq!(vc.polarity, 0, "{label}: expelled polarity must be 0");
        assert_eq!(vc.chirality, 0, "{label}: expelled chirality must be 0");
        assert!(vc.x_m.is_nan(), "{label}: expelled x_m must be NaN");
        assert!(vc.y_m.is_nan(), "{label}: expelled y_m must be NaN");
        assert!(vc.core_radius_m.is_nan(), "{label}: expelled r_core must be NaN");
        assert!(
            vc.core_local_energy_j.is_nan(),
            "{label}: expelled core_local_energy_j must be NaN"
        );
        assert!(!vc.multi_core_detected, "{label}: expelled multi_core must be false");
    }

    // Forced CUDA FP32 with Voronoi + vortex_core_local_energy must fail closed (never CPU fallback)
    let mut fdm_fp32 =
        with_runtime_device(standalone_fdm_vortex_disk_ir(dt_s, vortex_texture(1, 1, 12.0e-9), true), "cuda");
    fdm_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    if plan(&fdm_fp32).is_ok() {
        let d_fp32 = tmp.path().join("fdm-fp32");
        fs::create_dir_all(&d_fp32).unwrap();
        let err = run_problem(&fdm_fp32, until_s, &d_fp32)
            .expect_err("forced FDM CUDA FP32 with Voronoi must fail closed without CPU fallback");
        assert!(!err.message.is_empty());
    }

    let mut fem_fp32 =
        with_runtime_device(standalone_fem_vortex_slab_ir(dt_s, vortex_texture(1, 1, 12.0e-9), true), "cuda");
    fem_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let fem_err = plan(&fem_fp32)
        .expect_err("forced FEM CUDA FP32 with Voronoi must fail closed in planner");
    assert!(!fem_err.reasons.is_empty());
}
