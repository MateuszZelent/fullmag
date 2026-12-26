#![cfg(all(feature = "cuda", feature = "fem-gpu"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::plan;
use fullmag_runner::{
    is_native_fdm_cuda_available, is_native_fem_cpu_available, is_native_fem_gpu_available,
    run_problem, RunResult, RunStatus,
};

const K_BOLTZMANN: f64 = 1.380649e-23;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
static GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-m33c-{tag}-{}-{seq}",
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
    assert_eq!(
        receipt["hot_loop_compute_host_sync_count"], 0,
        "{label}: {receipt}"
    );
    assert!(
        prov.get("resolved_fallback").is_none_or(|v| v.is_null()),
        "{label}: FEM GPU unexpectedly fell back: {prov}"
    );
}

fn assert_unit_norm_and_finite_steps(label: &str, res: &RunResult) {
    assert_eq!(res.status, RunStatus::Completed, "{label}: expected Completed");
    assert!(!res.steps.is_empty(), "{label}: expected non-empty step history");
    for step in &res.steps {
        assert!(step.e_total.is_finite(), "{label}: non-finite e_total");
        assert!(step.mx.is_finite() && step.my.is_finite() && step.mz.is_finite());
    }
    let mut active_count = 0usize;
    for (idx, v) in res.final_magnetization.iter().enumerate() {
        if *v == [0.0, 0.0, 0.0] {
            continue;
        }
        active_count += 1;
        let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        assert!(
            (norm - 1.0).abs() < 1.0e-11,
            "{label}: dof {idx} unit norm defect {}",
            (norm - 1.0).abs()
        );
    }
    assert!(active_count > 0, "{label}: expected at least one active DOF");
}

fn assert_system_entropy_provenance(label: &str, dir: &Path) {
    let meta = read_metadata_json(dir);
    let prov = &meta["execution_provenance"];
    let thermal = &prov["thermal"];
    assert_eq!(
        thermal["requested_seed_policy"], "system_entropy",
        "{label}: expected system_entropy policy in {prov}"
    );
    assert_eq!(
        thermal["resolved_seed_policy"], "fixed",
        "{label}: expected resolved fixed policy in {prov}"
    );
    let resolved_seed = thermal["resolved_seed"]
        .as_u64()
        .unwrap_or_else(|| panic!("{label}: expected nonzero u64 resolved_seed in {prov}"));
    assert!(resolved_seed > 0, "{label}: resolved_seed must be non-zero");
    assert_eq!(
        prov["random_seed"].as_u64(),
        Some(resolved_seed),
        "{label}: random_seed must match thermal.resolved_seed in {prov}"
    );
}

fn assert_replay_exact(label: &str, lhs: &RunResult, rhs: &RunResult) {
    let sl = lhs.steps.last().expect("lhs final step");
    let sr = rhs.steps.last().expect("rhs final step");
    assert_close(&format!("{label}.e_total"), sl.e_total, sr.e_total, 1.0e-13, 1.0e-28);
    assert_close(&format!("{label}.mx"), sl.mx, sr.mx, 1.0e-13, 1.0e-14);
    assert_close(&format!("{label}.my"), sl.my, sr.my, 1.0e-13, 1.0e-14);
    assert_close(&format!("{label}.mz"), sl.mz, sr.mz, 1.0e-13, 1.0e-14);
    assert_eq!(
        lhs.final_magnetization.len(),
        rhs.final_magnetization.len(),
        "{label}: magnetization vector length mismatch"
    );
    let max_dm = lhs
        .final_magnetization
        .iter()
        .zip(rhs.final_magnetization.iter())
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        max_dm <= 1.0e-13,
        "{label}: replay magnetization max_abs_diff={max_dm:.3e} > 1e-13"
    );
}

fn l1_m_diff(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .map(|(u, v)| (u[0] - v[0]).abs() + (u[1] - v[1]).abs() + (u[2] - v[2]).abs())
        .sum()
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

// ── Test 1 builders: 4-lane Boltzmann equipartition FDT ──────────────────────

fn fdm_multilayer_fdt_ir(
    dt_s: f64,
    sample_every_s: f64,
    temperature: Option<f64>,
    seed: Option<u64>,
) -> ProblemIR {
    let nx = 8usize;
    let ny = 8usize;
    let dx = 15.0e-9;
    let dy = 15.0e-9;
    let dz0 = 10.0e-9;
    let dz1 = 15.0e-9;
    let lx = nx as f64 * dx;
    let ly = ny as f64 * dy;
    let gap = 2.0e-9;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "m33c_fdm_multilayer_boltzmann_fdt".to_string();
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [lx, ly, dz0],
                }),
                by: [0.0, 0.0, 0.5 * dz0],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [lx, ly, dz1],
                }),
                by: [0.0, 0.0, dz0 + gap + 0.5 * dz1],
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
    ir.materials = vec![MaterialIR {
        name: "FdtMat".to_string(),
        saturation_magnetisation: 8.0e5,
        exchange_stiffness: 1.3e-11,
        damping: 0.5,
        uniaxial_anisotropy: None,
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    }];
    ir.magnets = vec![
        MagnetIR {
            name: "pl".to_string(),
            object_id: Some("pl".to_string()),
            region: "pl_reg".to_string(),
            material: "FdtMat".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, 1.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "FdtMat".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, 1.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman { b: [0.0, 0.0, 2.0] },
    ];
    if let Some(temp) = temperature {
        ir.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ir.temperature = temperature;
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [dx, dy, dz0],
            default_cell: Some([dx, dy, dz0]),
            per_magnet: Some(BTreeMap::from([
                ("pl".to_string(), FdmGridHintsIR { cell: [dx, dy, dz0] }),
                ("rl".to_string(), FdmGridHintsIR { cell: [dx, dy, dz1] }),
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
                every_seconds: sample_every_s,
            }],
        },
        mechanics: None,
    };
    ir
}

fn fem_tet4_fdt_ir(
    dt_s: f64,
    sample_every_s: f64,
    temperature: Option<f64>,
    seed: Option<u64>,
) -> ProblemIR {
    let nx = 5usize;
    let ny = 5usize;
    let nz = 3usize;
    let lx = 75.0e-9;
    let ly = 75.0e-9;
    let lz = 45.0e-9;
    let mesh = build_positive_tet_slab_mesh("fl", nx, ny, nz, lx, ly, lz);

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "m33c_fem_tet4_boltzmann_fdt".to_string();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(
            serde_json::from_value(serde_json::json!({
                "order": 1,
                "hmax": 18.0e-9,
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
        name: "FdtMat".to_string(),
        saturation_magnetisation: 8.0e5,
        exchange_stiffness: 1.3e-11,
        damping: 0.5,
        uniaxial_anisotropy: None,
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    }];
    ir.magnets = vec![MagnetIR {
        name: "fl".to_string(),
        object_id: Some("fl".to_string()),
        region: "fl_reg".to_string(),
        material: "FdtMat".to_string(),
        initial_magnetization: Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 0.0, 1.0],
        }),
        absorbing_boundary: None,
    }];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman { b: [0.0, 0.0, 2.0] },
    ];
    if let Some(temp) = temperature {
        ir.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ir.temperature = temperature;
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
                every_seconds: sample_every_s,
            }],
        },
        mechanics: None,
    };
    ir
}

#[test]
fn four_lane_boltzmann_equipartition_fdt_replay_and_system_entropy() {
    let Some(_guard) =
        acquire_all_four_lanes("four_lane_boltzmann_equipartition_fdt_replay_and_system_entropy")
    else {
        return;
    };

    let tmp = TempDirGuard::new("fdt-4lane");
    let dt_s = 3.0e-14;
    let sample_every_s = 3.0e-13;
    let until_s = 1.2e-10;
    let burn_in_s = 2.0e-11;
    let ms = 8.0e5;
    let b0 = 2.0;
    let temp_k = 300.0;
    let fixed_seed = 33_001_u64;

    let fdm_v_tot = 64.0 * 15.0e-9 * 15.0e-9 * (10.0e-9 + 15.0e-9);
    let fdm_n_dof = 128usize;
    let fdm_e_min = -ms * fdm_v_tot * b0;

    let fem_v_tot = 75.0e-9 * 75.0e-9 * 45.0e-9;
    let fem_n_dof = 6usize * 6usize * 4usize; // 144 nodes
    let fem_e_min = -ms * fem_v_tot * b0;

    // 0. T = 0 control check on CPU lanes confirms exact analytical E_min ground state.
    for (label, ir, e_min) in [
        (
            "fdm_t0_ctrl",
            with_runtime_device(fdm_multilayer_fdt_ir(dt_s, dt_s, None, None), "cpu"),
            fdm_e_min,
        ),
        (
            "fem_t0_ctrl",
            with_runtime_device(fem_tet4_fdt_ir(dt_s, dt_s, None, None), "cpu"),
            fem_e_min,
        ),
    ] {
        let dir = tmp.path().join(label);
        fs::create_dir_all(&dir).unwrap();
        let res = run_problem(&ir, 20.0 * dt_s, &dir)
            .unwrap_or_else(|e| panic!("{label} failed: {}", e.message));
        assert_unit_norm_and_finite_steps(label, &res);
        let e0 = res.steps.first().unwrap().e_total;
        let e_last = res.steps.last().unwrap().e_total;
        assert_close(&format!("{label}.e0"), e0, e_min, 1.0e-10, 1.0e-23);
        assert_close(&format!("{label}.e_last"), e_last, e_min, 1.0e-10, 1.0e-23);
    }

    // 1. Long Boltzmann equipartition run across all 4 lanes.
    let fdm_base = fdm_multilayer_fdt_ir(dt_s, sample_every_s, Some(temp_k), Some(fixed_seed));
    let fem_base = fem_tet4_fdt_ir(dt_s, sample_every_s, Some(temp_k), Some(fixed_seed));

    let run_equipartition =
        |label: &str, ir: ProblemIR, n_dof: usize, e_min: f64, is_fdm: bool, is_gpu: bool| -> f64 {
            let dir = tmp.path().join(label);
            fs::create_dir_all(&dir).unwrap();
            let res = run_problem(&ir, until_s, &dir)
                .unwrap_or_else(|e| panic!("{label} FDT run failed: {}", e.message));
            assert_unit_norm_and_finite_steps(label, &res);

            if is_gpu {
                let meta = read_metadata_json(&dir);
                let prov = &meta["execution_provenance"];
                if is_fdm {
                    assert_strict_fdm_gpu_provenance(label, prov, true);
                } else {
                    assert_strict_fem_gpu_provenance(label, prov);
                }
            }

            let e0 = res.steps.first().unwrap().e_total;
            assert!(
                (e0 - e_min).abs() / e_min.abs() < 5.0e-3,
                "{label}: initial energy e0={e0:.6e} unexpected vs e_min={e_min:.6e}"
            );

            let post: Vec<f64> = res
                .steps
                .iter()
                .filter(|s| s.time >= burn_in_s - 1.0e-18)
                .map(|s| s.e_total - e_min)
                .collect();
            assert!(
                post.len() >= 200,
                "{label}: insufficient post-burn-in samples ({})",
                post.len()
            );
            let mean_excess = post.iter().sum::<f64>() / (post.len() as f64);
            let expected_excess = (n_dof as f64) * K_BOLTZMANN * temp_k;
            let ratio = mean_excess / expected_excess;
            eprintln!(
                "[Boltzmann FDT {label}] samples={} <dE>={mean_excess:.6e} J, N*kB*T={expected_excess:.6e} J, R={ratio:.4}",
                post.len()
            );
            assert!(
                (0.92..=1.08).contains(&ratio),
                "{label}: equipartition ratio R={ratio:.4} outside [0.92, 1.08]"
            );
            ratio
        };

    let r_fdm_cpu = run_equipartition(
        "fdm_cpu",
        with_runtime_device(fdm_base.clone(), "cpu"),
        fdm_n_dof,
        fdm_e_min,
        true,
        false,
    );
    let r_fdm_gpu = run_equipartition(
        "fdm_gpu",
        with_runtime_device(fdm_base.clone(), "cuda"),
        fdm_n_dof,
        fdm_e_min,
        true,
        true,
    );
    let r_fem_cpu = run_equipartition(
        "fem_cpu",
        with_runtime_device(fem_base.clone(), "cpu"),
        fem_n_dof,
        fem_e_min,
        false,
        false,
    );
    let r_fem_gpu = run_equipartition(
        "fem_gpu",
        with_runtime_device(fem_base.clone(), "cuda"),
        fem_n_dof,
        fem_e_min,
        false,
        true,
    );

    assert!(
        (r_fdm_gpu - r_fdm_cpu).abs() <= 0.10,
        "FDM GPU vs CPU equipartition delta {:.4} > 0.10",
        (r_fdm_gpu - r_fdm_cpu).abs()
    );
    assert!(
        (r_fem_gpu - r_fem_cpu).abs() <= 0.10,
        "FEM GPU vs CPU equipartition delta {:.4} > 0.10",
        (r_fem_gpu - r_fem_cpu).abs()
    );
    assert!(
        (r_fem_cpu - r_fdm_cpu).abs() <= 0.10,
        "FEM CPU vs FDM CPU equipartition delta {:.4} > 0.10",
        (r_fem_cpu - r_fdm_cpu).abs()
    );
    assert!(
        (r_fem_gpu - r_fdm_gpu).abs() <= 0.10,
        "FEM GPU vs FDM GPU equipartition delta {:.4} > 0.10",
        (r_fem_gpu - r_fdm_gpu).abs()
    );

    // 2. Fixed-seed deterministic replay + SystemEntropy provenance across all 4 lanes.
    let short_until = 20.0 * dt_s;
    let fdm_short = fdm_multilayer_fdt_ir(dt_s, dt_s, Some(temp_k), Some(fixed_seed));
    let fem_short = fem_tet4_fdt_ir(dt_s, dt_s, Some(temp_k), Some(fixed_seed));
    let fdm_ent = fdm_multilayer_fdt_ir(dt_s, dt_s, Some(temp_k), None);
    let fem_ent = fem_tet4_fdt_ir(dt_s, dt_s, Some(temp_k), None);

    for (label, fixed_ir, ent_ir, is_fdm, is_gpu) in [
        ("fdm_cpu", &fdm_short, &fdm_ent, true, false),
        ("fdm_gpu", &fdm_short, &fdm_ent, true, true),
        ("fem_cpu", &fem_short, &fem_ent, false, false),
        ("fem_gpu", &fem_short, &fem_ent, false, true),
    ] {
        let dev = if is_gpu { "cuda" } else { "cpu" };
        let d_r1 = tmp.path().join(format!("{label}-r1"));
        let d_r2 = tmp.path().join(format!("{label}-r2"));
        let d_ent = tmp.path().join(format!("{label}-ent"));
        fs::create_dir_all(&d_r1).unwrap();
        fs::create_dir_all(&d_r2).unwrap();
        fs::create_dir_all(&d_ent).unwrap();

        let r1 = run_problem(&with_runtime_device(fixed_ir.clone(), dev), short_until, &d_r1)
            .expect("fixed replay 1");
        let r2 = run_problem(&with_runtime_device(fixed_ir.clone(), dev), short_until, &d_r2)
            .expect("fixed replay 2");
        assert_replay_exact(&format!("{label}_fixed"), &r1, &r2);

        let ent = run_problem(&with_runtime_device(ent_ir.clone(), dev), 10.0 * dt_s, &d_ent)
            .expect("SystemEntropy run");
        assert_unit_norm_and_finite_steps(&format!("{label}_ent"), &ent);
        assert_system_entropy_provenance(label, &d_ent);
        if is_gpu {
            let meta = read_metadata_json(&d_ent);
            let prov = &meta["execution_provenance"];
            if is_fdm {
                assert_strict_fdm_gpu_provenance(&format!("{label}_ent"), prov, true);
            } else {
                assert_strict_fem_gpu_provenance(&format!("{label}_ent"), prov);
            }
        }
    }
}

// ── Test 2 builders: B5 Voronoi thermal 300 K + Prism6 mixed_v3 MTJ thermal ──

fn multilayer_fdm_b5_vortex_ir(dt_s: f64, temperature: Option<f64>, seed: Option<u64>) -> ProblemIR {
    let radius_fdm = 50.0e-9;
    let t_rl = 4.0e-9;
    let t_fl = 4.0e-9;
    let mut ml_ir = ProblemIR::bootstrap_example();
    ml_ir.problem_meta.name = "m33c_b5_multilayer_fdm_thermal_vortex".to_string();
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
    if let Some(temp) = temperature {
        ml_ir.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ml_ir.temperature = temperature;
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
    with_vortex_diagnostics(ml_ir, "fl")
}

fn fem_tet4_b5_vortex_ir(dt_s: f64, temperature: Option<f64>, seed: Option<u64>) -> ProblemIR {
    let lx = 100.0e-9;
    let ly = 100.0e-9;
    let lz = 10.0e-9;
    let mesh = build_positive_tet_slab_mesh("fl", 10, 10, 1, lx, ly, lz);

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "m33c_b5_fem_tet4_thermal_vortex".to_string();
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
        initial_magnetization: Some(vortex_texture(1, 1, 12.0e-9)),
        absorbing_boundary: None,
    }];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.005, -0.003, 0.0],
        },
    ];
    if let Some(temp) = temperature {
        ir.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ir.temperature = temperature;
    ir
        .voronoi_fields
        .push(voronoi_field_for("fl", 18.0e-9, 20261207));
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
        mesh_name: "m33c-vortex-mtj-disk".to_string(),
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
        .expect("M3.3c FEM MTJ v3 certificate must validate");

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

fn fem_prism6_mtj_thermal_ir(dt_s: f64, temperature: Option<f64>, seed: Option<u64>) -> ProblemIR {
    let radius_m = 60.0e-9;
    let inner_r_m = 12.0e-9;
    let l1 = 2.0e-9;
    let l2 = 4.0e-9;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "m33c_fem_prism6_mtj_thermal".to_string();
    ir.mtj_schema_version = Some("1.0.0".to_string());
    ir.geometry = GeometryIR {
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
    ir.materials = vec![rl_mat.clone(), fl_mat.clone()];
    ir.magnets = vec![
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
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.0, 0.004, 0.0],
        },
    ];
    if let Some(temp) = temperature {
        ir.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: temp,
            seed,
        });
    }
    ir.temperature = temperature;
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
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
    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "mtj_charge".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([0.0, 0.0, 0.0]),
        solve_region: None,
        conductivity_s_per_m: Some(1.0e7),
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
    ir.external_circuits = vec![ExternalCircuitIR {
        id: "circ_mtj".to_string(),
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
        dc_bias_current: 1.5e-5,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    }];
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(
            serde_json::from_value(serde_json::json!({"order": 1, "hmax": 30.0e-9})).unwrap(),
        ),
        hybrid: None,
    });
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
            outputs: vec![
                OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "mtj_resistance".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Scalar {
                    name: "mtj_voltage".to_string(),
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
    ir = with_vortex_diagnostics(ir, "fl");
    attach_vortex_disk_split_two_layer_v3_mesh(
        &mut ir,
        radius_m,
        inner_r_m,
        l1,
        l2,
        &rl_mat,
        &fl_mat,
    );
    ir
}

#[test]
fn four_lane_b5_voronoi_vortex_thermal_300k_and_prism6_mtj_parity() {
    let Some(_guard) =
        acquire_all_four_lanes("four_lane_b5_voronoi_vortex_thermal_300k_and_prism6_mtj_parity")
    else {
        return;
    };

    let tmp = TempDirGuard::new("b5-thermal-4lane");

    // Part A: Multilayer FDM CPU & CUDA B5 Voronoi vortex at T=300 K vs T=0 K
    let dt_b5 = 2.0e-14;
    let until_b5 = 1.0e-12;
    let fdm_t0_ir = multilayer_fdm_b5_vortex_ir(dt_b5, None, None);
    let fdm_t300_ir = multilayer_fdm_b5_vortex_ir(dt_b5, Some(300.0), Some(77_101));

    for (label, device, is_gpu) in [("fdm_b5_cpu", "cpu", false), ("fdm_b5_gpu", "cuda", true)] {
        let d_t0 = tmp.path().join(format!("{label}-t0"));
        let d_r1 = tmp.path().join(format!("{label}-t300-r1"));
        let d_r2 = tmp.path().join(format!("{label}-t300-r2"));
        fs::create_dir_all(&d_t0).unwrap();
        fs::create_dir_all(&d_r1).unwrap();
        fs::create_dir_all(&d_r2).unwrap();

        let r_t0 = run_problem(&with_runtime_device(fdm_t0_ir.clone(), device), until_b5, &d_t0)
            .unwrap_or_else(|e| panic!("{label} T=0 failed: {}", e.message));
        let r_1 = run_problem(&with_runtime_device(fdm_t300_ir.clone(), device), until_b5, &d_r1)
            .unwrap_or_else(|e| panic!("{label} T=300 r1 failed: {}", e.message));
        let r_2 = run_problem(&with_runtime_device(fdm_t300_ir.clone(), device), until_b5, &d_r2)
            .unwrap_or_else(|e| panic!("{label} T=300 r2 failed: {}", e.message));

        assert_unit_norm_and_finite_steps(label, &r_1);
        assert_replay_exact(label, &r_1, &r_2);
        let t0_div = l1_m_diff(&r_1.final_magnetization, &r_t0.final_magnetization);
        assert!(
            t0_div > 1.0e-3,
            "{label}: T=300K did not diverge from T=0K (l1={t0_div:.3e})"
        );

        let vc = r_1.steps.last().unwrap().vortex_core.expect("fdm vortex_core");
        assert_eq!(vc.polarity, -1, "{label}: polarity");
        assert_eq!(vc.chirality, -1, "{label}: chirality");
        assert!(
            vc.core_local_energy_j.is_finite() && vc.core_local_energy_j.abs() > 1.0e-23,
            "{label}: unexpected core_local_energy_j={}",
            vc.core_local_energy_j
        );

        let meta = read_metadata_json(&d_r1);
        let prov = &meta["execution_provenance"];
        assert!(
            prov["voronoi_realizations"]
                .as_array()
                .is_some_and(|a| a.len() == 1),
            "{label}: missing voronoi_realizations in {prov}"
        );
        assert_eq!(prov["thermal"]["resolved_seed"], 77_101, "{label}: {prov}");
        if is_gpu {
            assert_strict_fdm_gpu_provenance(label, prov, true);
        }
    }

    // Part B: FEM Tet4 CPU & CUDA B5 Voronoi vortex at T=300 K vs T=0 K
    let fem_t0_ir = fem_tet4_b5_vortex_ir(dt_b5, None, None);
    let fem_t300_ir = fem_tet4_b5_vortex_ir(dt_b5, Some(300.0), Some(77_202));

    for (label, device, is_gpu) in [("fem_b5_cpu", "cpu", false), ("fem_b5_gpu", "cuda", true)] {
        let d_t0 = tmp.path().join(format!("{label}-t0"));
        let d_r1 = tmp.path().join(format!("{label}-t300-r1"));
        let d_r2 = tmp.path().join(format!("{label}-t300-r2"));
        fs::create_dir_all(&d_t0).unwrap();
        fs::create_dir_all(&d_r1).unwrap();
        fs::create_dir_all(&d_r2).unwrap();

        let r_t0 = run_problem(&with_runtime_device(fem_t0_ir.clone(), device), until_b5, &d_t0)
            .unwrap_or_else(|e| panic!("{label} T=0 failed: {}", e.message));
        let r_1 = run_problem(&with_runtime_device(fem_t300_ir.clone(), device), until_b5, &d_r1)
            .unwrap_or_else(|e| panic!("{label} T=300 r1 failed: {}", e.message));
        let r_2 = run_problem(&with_runtime_device(fem_t300_ir.clone(), device), until_b5, &d_r2)
            .unwrap_or_else(|e| panic!("{label} T=300 r2 failed: {}", e.message));

        assert_unit_norm_and_finite_steps(label, &r_1);
        assert_replay_exact(label, &r_1, &r_2);
        let t0_div = l1_m_diff(&r_1.final_magnetization, &r_t0.final_magnetization);
        assert!(
            t0_div > 1.0e-3,
            "{label}: T=300K did not diverge from T=0K (l1={t0_div:.3e})"
        );

        let vc = r_1.steps.last().unwrap().vortex_core.expect("fem vortex_core");
        assert_eq!(vc.polarity, 1, "{label}: polarity");
        assert_eq!(vc.chirality, 1, "{label}: chirality");
        assert!(
            vc.core_local_energy_j.is_finite() && vc.core_local_energy_j.abs() > 1.0e-23,
            "{label}: unexpected core_local_energy_j={}",
            vc.core_local_energy_j
        );

        let meta = read_metadata_json(&d_r1);
        let prov = &meta["execution_provenance"];
        assert!(
            prov["voronoi_realizations"]
                .as_array()
                .is_some_and(|a| a.len() == 1),
            "{label}: missing voronoi_realizations in {prov}"
        );
        assert_eq!(prov["thermal"]["resolved_seed"], 77_202, "{label}: {prov}");
        if is_gpu {
            assert_strict_fem_gpu_provenance(label, prov);
        }
    }

    // Part C: FEM CPU & CUDA 2-layer Prism6 (mixed_certificate_v3) MTJ with BrokenH1Robin + STT + ExternalCircuit + ThermalNoise(300K)
    let dt_mtj = 2.0e-14;
    let until_mtj = 1.0e-12;
    let p6_t0_ir = fem_prism6_mtj_thermal_ir(dt_mtj, None, None);
    let p6_t300_ir = fem_prism6_mtj_thermal_ir(dt_mtj, Some(300.0), Some(77_303));

    for (label, device, is_gpu) in [
        ("fem_prism6_mtj_cpu", "cpu", false),
        ("fem_prism6_mtj_gpu", "cuda", true),
    ] {
        let d_t0 = tmp.path().join(format!("{label}-t0"));
        let d_r1 = tmp.path().join(format!("{label}-t300-r1"));
        let d_r2 = tmp.path().join(format!("{label}-t300-r2"));
        fs::create_dir_all(&d_t0).unwrap();
        fs::create_dir_all(&d_r1).unwrap();
        fs::create_dir_all(&d_r2).unwrap();

        let r_t0 = run_problem(&with_runtime_device(p6_t0_ir.clone(), device), until_mtj, &d_t0)
            .unwrap_or_else(|e| panic!("{label} T=0 failed: {}", e.message));
        let r_1 = run_problem(&with_runtime_device(p6_t300_ir.clone(), device), until_mtj, &d_r1)
            .unwrap_or_else(|e| panic!("{label} T=300 r1 failed: {}", e.message));
        let r_2 = run_problem(&with_runtime_device(p6_t300_ir.clone(), device), until_mtj, &d_r2)
            .unwrap_or_else(|e| panic!("{label} T=300 r2 failed: {}", e.message));

        assert_unit_norm_and_finite_steps(label, &r_1);
        assert_replay_exact(label, &r_1, &r_2);
        let t0_div = l1_m_diff(&r_1.final_magnetization, &r_t0.final_magnetization);
        assert!(
            t0_div > 1.0e-3,
            "{label}: T=300K did not diverge from T=0K (l1={t0_div:.3e})"
        );
        let vc = r_1.steps.last().unwrap().vortex_core.expect("prism6 vortex_core");
        assert!(
            vc.core_local_energy_j.is_finite() && vc.core_local_energy_j.abs() > 1.0e-23,
            "{label}: unexpected Prism6 core_local_energy_j={}",
            vc.core_local_energy_j
        );

        let meta = read_metadata_json(&d_r1);
        let prov = &meta["execution_provenance"];
        assert_eq!(prov["thermal"]["resolved_seed"], 77_303, "{label}: {prov}");
        if is_gpu {
            assert_strict_fem_gpu_provenance(label, prov);
        }
    }
}

#[test]
fn four_lane_thermal_fail_closed_contract_guards() {
    let dt_s = 3.0e-14;

    let set_adaptive = |ir: &mut ProblemIR| {
        if let StudyIR::TimeEvolution {
            dynamics:
                DynamicsIR::Llg {
                    integrator,
                    fixed_timestep,
                    adaptive_timestep,
                    ..
                },
            ..
        } = &mut ir.study
        {
            *integrator = "rk45".to_string();
            *fixed_timestep = None;
            *adaptive_timestep = Some(AdaptiveTimeStepIR {
                tolerance_mode: AdaptiveToleranceModeIR::Advanced,
                atol: 1.0e-6,
                rtol: 1.0e-4,
                dt_initial: Some(1.0e-15),
                dt_min: 1.0e-16,
                dt_max: Some(1.0e-14),
                safety: 0.9,
                growth_limit: 2.0,
                shrink_limit: 0.2,
                max_spin_rotation: None,
                norm_tolerance: None,
            });
        }
    };

    let set_relax = |ir: &mut ProblemIR| {
        ir.study = StudyIR::Relaxation {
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
    };

    // 1. FDM multilayer thermal: FP32, rk4, abm3, adaptive, Relaxation, seed=0 must fail closed.
    let mut fdm_fp32 = with_runtime_device(
        fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)),
        "cuda",
    );
    fdm_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    assert!(
        plan(&fdm_fp32).is_err(),
        "FDM multilayer CUDA FP32 + thermal must fail closed"
    );

    for int_name in ["rk4", "abm3"] {
        for dev in ["cpu", "cuda"] {
            let mut bad = with_runtime_device(
                fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)),
                dev,
            );
            if let StudyIR::TimeEvolution {
                dynamics: DynamicsIR::Llg { integrator, .. },
                ..
            } = &mut bad.study
            {
                *integrator = int_name.to_string();
            }
            assert!(
                plan(&bad).is_err(),
                "FDM multilayer {dev} + {int_name} + thermal must fail closed"
            );
        }
    }

    let mut fdm_adapt = with_runtime_device(
        fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)),
        "cuda",
    );
    set_adaptive(&mut fdm_adapt);
    assert!(
        plan(&fdm_adapt).is_err(),
        "FDM multilayer adaptive + thermal must fail closed"
    );

    for dev in ["cpu", "cuda"] {
        let mut fdm_rel = with_runtime_device(
            fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)),
            dev,
        );
        set_relax(&mut fdm_rel);
        assert!(
            plan(&fdm_rel).is_err(),
            "FDM multilayer {dev} + Relaxation + thermal must fail closed"
        );
    }

    // 2. FEM GPU thermal: FP32 and adaptive timestep must fail closed without CPU fallback.
    let mut fem_fp32 =
        with_runtime_device(fem_tet4_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)), "cuda");
    fem_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    assert!(
        plan(&fem_fp32).is_err(),
        "FEM GPU FP32 + thermal must fail closed"
    );

    let mut fem_adapt =
        with_runtime_device(fem_tet4_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)), "cuda");
    set_adaptive(&mut fem_adapt);
    assert!(
        plan(&fem_adapt).is_err(),
        "FEM GPU adaptive + thermal must fail closed"
    );

    // 3. FEM CPU/GPU Relaxation + thermal must fail closed.
    for dev in ["cpu", "cuda"] {
        let mut fem_rel =
            with_runtime_device(fem_tet4_fdt_ir(dt_s, dt_s, Some(300.0), Some(7)), dev);
        set_relax(&mut fem_rel);
        assert!(
            plan(&fem_rel).is_err(),
            "FEM {dev} + Relaxation + thermal must fail closed"
        );
    }

    // 4. seed=0, duplicate ThermalNoise, and conflicting Problem.temperature on both FDM & FEM.
    for (label, base) in [
        ("fdm", fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(0))),
        ("fem", fem_tet4_fdt_ir(dt_s, dt_s, Some(300.0), Some(0))),
    ] {
        assert!(
            plan(&with_runtime_device(base, "cpu")).is_err(),
            "{label}: seed=0 must fail closed"
        );
    }

    for (label, mut base) in [
        ("fdm", fdm_multilayer_fdt_ir(dt_s, dt_s, Some(300.0), Some(7))),
        ("fem", fem_tet4_fdt_ir(dt_s, dt_s, Some(300.0), Some(7))),
    ] {
        let mut dup = base.clone();
        dup.energy_terms.push(EnergyTermIR::ThermalNoise {
            temperature: 300.0,
            seed: Some(8),
        });
        assert!(
            plan(&with_runtime_device(dup, "cpu")).is_err(),
            "{label}: duplicate ThermalNoise must fail closed"
        );

        base.temperature = Some(250.0);
        assert!(
            plan(&with_runtime_device(base, "cpu")).is_err(),
            "{label}: conflicting Problem.temperature must fail closed"
        );
    }
}
