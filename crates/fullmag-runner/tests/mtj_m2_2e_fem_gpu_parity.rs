#![cfg(feature = "fem-gpu")]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::mtj::{
    ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED, ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH,
    ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN,
};
use fullmag_plan::plan;
use fullmag_runner::hysteresis::{HysteresisMetrics, HysteresisPoint};
use fullmag_runner::mtj_sweeps::{
    BiasCurrentSweepPoint, IvSweepPoint, MtjSweepManifestV1, SpinDiodeSweepPoint,
};
use fullmag_runner::{
    is_native_fem_cpu_available, is_native_fem_gpu_available, run_problem, RunStatus,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m22e-gpu-{tag}-{}-{seq}",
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

static FEM_GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
const ISOLATED_TEST_ENV: &str = "FULLMAG_M22E_ISOLATED_TEST_CHILD";

fn acquire_fem_gpu_and_cpu_guard() -> Option<std::sync::MutexGuard<'static, ()>> {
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

fn run_isolated_fem_gpu_test(test_name: &str, body: impl FnOnce()) {
    if std::env::var_os(ISOLATED_TEST_ENV).is_some() {
        if acquire_fem_gpu_and_cpu_guard().is_none() {
            return;
        }
        body();
        return;
    }

    let _guard = FEM_GPU_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let exe = std::env::current_exe().expect("resolve test executable path");
    let output = std::process::Command::new(exe)
        .args(["--exact", test_name, "--nocapture"])
        .env(ISOLATED_TEST_ENV, "1")
        .output()
        .unwrap_or_else(|e| panic!("spawn isolated test child for {test_name}: {e}"));
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    assert!(
        output.status.success(),
        "isolated test child '{test_name}' failed (status={}):\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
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

fn assert_scalar_close(label: &str, lhs: f64, rhs: f64, rel_tol: f64, abs_tol: f64) {
    assert!(
        lhs.is_finite() && rhs.is_finite(),
        "{label}: non-finite comparison lhs={lhs} rhs={rhs}"
    );
    let scale = lhs.abs().max(rhs.abs());
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= rel_tol * scale + abs_tol,
        "{label}: lhs={lhs:.12e} rhs={rhs:.12e} diff={diff:.3e} (rel_tol={rel_tol:.1e}, abs_tol={abs_tol:.1e})"
    );
}

fn assert_mag_close(label: &str, lhs: &[[f64; 3]], rhs: &[[f64; 3]], tol: f64) {
    assert_eq!(lhs.len(), rhs.len(), "{label}: node count mismatch");
    let mut max_diff = 0.0_f64;
    for (i, (a, b)) in lhs.iter().zip(rhs.iter()).enumerate() {
        for c in 0..3 {
            let d = (a[c] - b[c]).abs();
            max_diff = max_diff.max(d);
            assert!(
                d <= tol,
                "{label}: node[{i}][{c}] lhs={:.12e} rhs={:.12e} diff={d:.3e} > tol={tol:.1e}",
                a[c],
                b[c]
            );
        }
    }
    eprintln!("{label}: max_m_diff={max_diff:.3e}");
}

fn assert_strict_fem_gpu_provenance_json(label: &str, prov: &serde_json::Value) {
    assert_eq!(
        prov["execution_engine"], "fem_native_gpu",
        "{label}: expected execution_engine == fem_native_gpu, got {}",
        prov
    );
    let receipt = &prov["fem_gpu_execution_receipt"];
    assert!(
        receipt.is_object(),
        "{label}: missing fem_gpu_execution_receipt in {prov}"
    );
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

fn read_metadata_provenance(dir: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir.join("metadata.json"))
        .unwrap_or_else(|e| panic!("missing metadata.json in {}: {e}", dir.display()));
    let meta: serde_json::Value = serde_json::from_str(&raw).expect("parse metadata.json");
    meta["execution_provenance"].clone()
}

fn read_electrical_final(dir: &Path) -> serde_json::Value {
    let path = dir.join("mtj/electrical_final.v1.json");
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("missing {}: {e}", path.display()));
    serde_json::from_str(&raw).expect("parse mtj/electrical_final.v1.json")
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

fn tet_det3(nodes: &[[f64; 3]], i0: u32, i1: u32, i2: u32, i3: u32) -> f64 {
    let p0 = nodes[i0 as usize];
    let p1 = nodes[i1 as usize];
    let p2 = nodes[i2 as usize];
    let p3 = nodes[i3 as usize];
    let a = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let b = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let c = [p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]];
    a[0] * (b[1] * c[2] - b[2] * c[1])
        - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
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

struct MeshStatsSummary {
    jmin: BTreeMap<String, f64>,
    sjmin: BTreeMap<String, f64>,
    sjp05: BTreeMap<String, f64>,
    by_marker: BTreeMap<String, BTreeMap<String, u64>>,
    by_part: BTreeMap<String, BTreeMap<String, u64>>,
    mag_vol: f64,
    air_vol: f64,
    per_marker_vols: BTreeMap<u32, f64>,
    per_marker_elems: BTreeMap<u32, Vec<u64>>,
    per_marker_nodes: BTreeMap<u32, BTreeSet<u32>>,
    per_marker_families: BTreeMap<u32, BTreeMap<String, u64>>,
    per_marker_bounds: BTreeMap<u32, ([f64; 3], [f64; 3])>,
    all_bounds: ([f64; 3], [f64; 3]),
}

fn summarize_mesh_stats(mesh: &MeshIR) -> MeshStatsSummary {
    let mut jacobians: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut scaled_j: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut by_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut by_part: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut mag_vol = 0.0_f64;
    let mut air_vol = 0.0_f64;
    let mut per_marker_vols = BTreeMap::new();
    let mut per_marker_elems: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    let mut per_marker_nodes: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut per_marker_families: BTreeMap<u32, BTreeMap<String, u64>> = BTreeMap::new();
    let mut per_marker_bounds: BTreeMap<u32, ([f64; 3], [f64; 3])> = BTreeMap::new();
    let mut all_min = [f64::INFINITY; 3];
    let mut all_max = [f64::NEG_INFINITY; 3];

    for p in &mesh.nodes {
        for c in 0..3 {
            all_min[c] = all_min[c].min(p[c]);
            all_max[c] = all_max[c].max(p[c]);
        }
    }

    for elem_idx in 0..mesh.cells.types.len() {
        let ct = mesh.cells.types[elem_idx];
        let mk = mesh.element_markers[elem_idx];
        let part = mesh.cells.mesh_parts[elem_idx];
        let node_ids = mesh.cells.item_nodes(elem_idx).unwrap();
        let pts: Vec<[f64; 3]> = node_ids.iter().map(|&n| mesh.nodes[n as usize]).collect();
        let fam = family_name(ct).to_string();

        jacobians
            .entry(fam.clone())
            .or_default()
            .extend(cell_jacobian_determinants(ct, &pts));
        scaled_j
            .entry(fam.clone())
            .or_default()
            .extend(cell_scaled_jacobians(ct, &pts));

        let vol = cell_volume(ct, &pts).expect("valid cell volume");
        *by_marker
            .entry(mk.to_string())
            .or_default()
            .entry(fam.clone())
            .or_insert(0) += 1;
        *by_part
            .entry(part_name(part).to_string())
            .or_default()
            .entry(fam.clone())
            .or_insert(0) += 1;

        if mk == 0 {
            air_vol += vol;
        } else {
            mag_vol += vol;
            *per_marker_vols.entry(mk).or_insert(0.0) += vol;
            per_marker_elems
                .entry(mk)
                .or_default()
                .push(mesh.cells.global_ordinals[elem_idx]);
            *per_marker_families
                .entry(mk)
                .or_default()
                .entry(fam)
                .or_insert(0) += 1;
            let nset = per_marker_nodes.entry(mk).or_default();
            let bnd = per_marker_bounds
                .entry(mk)
                .or_insert(([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]));
            for &nid in node_ids {
                nset.insert(nid);
                let p = mesh.nodes[nid as usize];
                for c in 0..3 {
                    bnd.0[c] = bnd.0[c].min(p[c]);
                    bnd.1[c] = bnd.1[c].max(p[c]);
                }
            }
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

    MeshStatsSummary {
        jmin,
        sjmin,
        sjp05,
        by_marker,
        by_part,
        mag_vol,
        air_vol,
        per_marker_vols,
        per_marker_elems,
        per_marker_nodes,
        per_marker_families,
        per_marker_bounds,
        all_bounds: (all_min, all_max),
    }
}

fn summarize_facets_by_role_marker(mesh: &MeshIR) -> BTreeMap<String, BTreeMap<String, u64>> {
    let mut out: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for idx in 0..mesh.facets.types.len() {
        let key = format!(
            "{}:{}",
            facet_role_name(mesh.facets.roles[idx]),
            mesh.boundary_markers[idx]
        );
        *out.entry(key)
            .or_default()
            .entry(facet_family_name(mesh.facets.types[idx]).to_string())
            .or_insert(0) += 1;
    }
    out
}

fn attach_split_two_layer_prism_airbox_v3_mesh(
    ir: &mut ProblemIR,
    half_w: f64,
    l1: f64,
    l2: f64,
    d_air: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    let z_levels = [-d_air, 0.0, l1, l1 + l2, l1 + l2 + d_air];
    let in_xy = [
        [-half_w, -half_w],
        [half_w, -half_w],
        [half_w, half_w],
        [-half_w, half_w],
    ];
    let out_xy = [
        [-half_w - d_air, -half_w - d_air],
        [half_w + d_air, -half_w - d_air],
        [half_w + d_air, half_w + d_air],
        [-half_w - d_air, half_w + d_air],
    ];

    let mut nodes: Vec<[f64; 3]> = Vec::new();
    let mut push_node = |x: f64, y: f64, z: f64| -> u32 {
        let id = nodes.len() as u32;
        nodes.push([x, y, z]);
        id
    };

    let mut shared_z = [[0u32; 4]; 5];
    for zi in 0..5 {
        for c in 0..4 {
            shared_z[zi][c] = push_node(in_xy[c][0], in_xy[c][1], z_levels[zi]);
        }
    }
    let mut fl_bot_split = [0u32; 4];
    let mut tie_pairs = Vec::new();
    for c in 0..4 {
        fl_bot_split[c] = push_node(in_xy[c][0], in_xy[c][1], z_levels[2]);
        tie_pairs.push([shared_z[2][c], fl_bot_split[c]]);
    }

    let mut outer_ring = [[0u32; 4]; 5];
    for zi in 0..5 {
        for c in 0..4 {
            outer_ring[zi][c] = push_node(out_xy[c][0], out_xy[c][1], z_levels[zi]);
        }
    }

    let mut cell_types = Vec::new();
    let mut cell_offsets = vec![0u32];
    let mut cell_nodes = Vec::new();
    let mut cell_markers = Vec::new();
    let mut cell_parts = Vec::new();

    let mut add_cell = |ct: FemCellTypeIR, verts: &[u32], marker: u32, part: FemCellMeshPartIR| {
        cell_types.push(ct);
        cell_markers.push(marker);
        cell_parts.push(part);
        cell_nodes.extend_from_slice(verts);
        cell_offsets.push(cell_nodes.len() as u32);
    };

    let add_pos_tet = |nodes_ref: &[[f64; 3]],
                       add_cell_fn: &mut dyn FnMut(FemCellTypeIR, &[u32], u32, FemCellMeshPartIR),
                       i0: u32,
                       i1: u32,
                       i2: u32,
                       i3: u32| {
        let verts = if tet_det3(nodes_ref, i0, i1, i2, i3) < 0.0 {
            [i0, i2, i1, i3]
        } else {
            [i0, i1, i2, i3]
        };
        assert!(tet_det3(nodes_ref, verts[0], verts[1], verts[2], verts[3]) > 0.0);
        add_cell_fn(FemCellTypeIR::Tet4, &verts, 0, FemCellMeshPartIR::FarAir);
    };

    let inner_bot = [shared_z[0], shared_z[1], fl_bot_split, shared_z[3]];
    let inner_top = [shared_z[1], shared_z[2], shared_z[3], shared_z[4]];

    for s in 0..4 {
        let lo = inner_bot[s];
        let hi = inner_top[s];
        if s == 1 || s == 2 {
            let mk = if s == 1 { 1 } else { 2 };
            add_cell(
                FemCellTypeIR::Prism6,
                &[lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]],
                mk,
                FemCellMeshPartIR::Magnetic,
            );
            add_cell(
                FemCellTypeIR::Prism6,
                &[lo[0], lo[2], lo[3], hi[0], hi[2], hi[3]],
                mk,
                FemCellMeshPartIR::Magnetic,
            );
        } else {
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[1], lo[2], hi[2]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[1], hi[2], hi[1]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], hi[1], hi[2], hi[0]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[2], lo[3], hi[2]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[3], hi[2], hi[3]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], hi[3], hi[2], hi[0]);
        }
    }

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let outer_marker = 99u32;
    let interface_marker = 12u32;

    let mut add_facet = |ft: FemFacetTypeIR, role: FemFacetRoleIR, verts: &[u32], marker: u32| -> u64 {
        let ord = facet_types.len() as u64;
        facet_types.push(ft);
        facet_roles.push(role);
        boundary_markers.push(marker);
        facet_nodes.extend_from_slice(verts);
        facet_offsets.push(facet_nodes.len() as u32);
        ord
    };

    for s in 0..4 {
        let lo = shared_z[s];
        let hi = shared_z[s + 1];
        let o_lo = outer_ring[s];
        let o_hi = outer_ring[s + 1];
        for e in 0..4 {
            let en = (e + 1) % 4;
            let aq = lo[e];
            let bq = lo[en];
            let cq = hi[en];
            let dq = hi[e];
            let ap = o_lo[e];
            let bp = o_lo[en];
            let cp = o_hi[en];
            let dp = o_hi[e];

            if s == 1 || s == 2 {
                add_cell(
                    FemCellTypeIR::Pyramid5,
                    &[aq, bq, cq, dq, cp],
                    0,
                    FemCellMeshPartIR::TransitionAir,
                );
            } else if e < 2 {
                add_pos_tet(&nodes, &mut add_cell, aq, bq, cq, cp);
                add_pos_tet(&nodes, &mut add_cell, aq, cq, dq, cp);
            } else {
                add_pos_tet(&nodes, &mut add_cell, aq, bq, dq, cp);
                add_pos_tet(&nodes, &mut add_cell, bq, cq, dq, cp);
            }

            add_pos_tet(&nodes, &mut add_cell, aq, bp, bq, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, ap, bp, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, dq, dp, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, dp, ap, cp);

            add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[ap, cp, bp], outer_marker);
            add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[ap, dp, cp], outer_marker);

            if s == 1 {
                add_facet(
                    FemFacetTypeIR::Quad4,
                    FemFacetRoleIR::MaterialInterface,
                    &[aq, bq, cq, dq],
                    interface_marker,
                );
            } else if s == 2 {
                add_facet(
                    FemFacetTypeIR::Quad4,
                    FemFacetRoleIR::MaterialInterface,
                    &[aq, bq, cq, dq],
                    interface_marker,
                );
                add_facet(
                    FemFacetTypeIR::Quad4,
                    FemFacetRoleIR::MaterialInterface,
                    &[inner_bot[2][e], inner_bot[2][en], cq, dq],
                    interface_marker,
                );
            }
            if s == 0 {
                add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[aq, bp, bq], outer_marker);
                add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[aq, ap, bp], outer_marker);
            }
            if s == 3 {
                add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[dq, cp, dp], outer_marker);
                add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[dq, cq, cp], outer_marker);
            }
        }
    }

    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        &[shared_z[0][0], shared_z[0][2], shared_z[0][1]],
        outer_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        &[shared_z[0][0], shared_z[0][3], shared_z[0][2]],
        outer_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        &[shared_z[4][0], shared_z[4][1], shared_z[4][2]],
        outer_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        &[shared_z[4][0], shared_z[4][2], shared_z[4][3]],
        outer_marker,
    );

    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[1][0], shared_z[1][2], shared_z[1][1]],
        interface_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[1][0], shared_z[1][3], shared_z[1][2]],
        interface_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[3][0], shared_z[3][1], shared_z[3][2]],
        interface_marker,
    );
    add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[3][0], shared_z[3][2], shared_z[3][3]],
        interface_marker,
    );

    let ord_minus_0 = add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[2][0], shared_z[2][1], shared_z[2][2]],
        102,
    );
    let ord_minus_1 = add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[shared_z[2][0], shared_z[2][2], shared_z[2][3]],
        102,
    );
    let ord_plus_0 = add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[fl_bot_split[0], fl_bot_split[1], fl_bot_split[2]],
        103,
    );
    let ord_plus_1 = add_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &[fl_bot_split[0], fl_bot_split[2], fl_bot_split[3]],
        103,
    );

    let cell_count = cell_types.len();
    let facet_count = facet_types.len();
    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m22e-split-airbox".to_string(),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..cell_count as u64).collect(),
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
        per_domain_quality: std::collections::HashMap::new(),
    };

    let mut face_parts: BTreeMap<Vec<u32>, BTreeSet<FemCellMeshPartIR>> = BTreeMap::new();
    let local_faces_for = |ct: FemCellTypeIR| -> &'static [&'static [usize]] {
        match ct {
            FemCellTypeIR::Tet4 => &[&[0, 1, 2], &[0, 1, 3], &[0, 2, 3], &[1, 2, 3]],
            FemCellTypeIR::Prism6 => &[
                &[0, 1, 2],
                &[3, 4, 5],
                &[0, 1, 4, 3],
                &[1, 2, 5, 4],
                &[0, 2, 5, 3],
            ],
            FemCellTypeIR::Pyramid5 => &[
                &[0, 1, 2, 3],
                &[0, 1, 4],
                &[1, 2, 4],
                &[2, 3, 4],
                &[3, 0, 4],
            ],
            FemCellTypeIR::Hex8 => &[],
        }
    };
    for ci in 0..cell_count {
        let cn = mesh.cells.item_nodes(ci).unwrap();
        let part = mesh.cells.mesh_parts[ci];
        for lf in local_faces_for(mesh.cells.types[ci]) {
            let mut key: Vec<u32> = lf.iter().map(|&idx| cn[idx]).collect();
            key.sort_unstable();
            face_parts.entry(key).or_default().insert(part);
        }
    }
    let shell_tri3_count = face_parts
        .iter()
        .filter(|(k, parts)| {
            k.len() == 3
                && *parts
                    == &BTreeSet::from([
                        FemCellMeshPartIR::TransitionAir,
                        FemCellMeshPartIR::FarAir,
                    ])
        })
        .count() as u64;

    let stats = summarize_mesh_stats(&mesh);
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_rl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&1]);
    let nod_fl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&2]);
    let eod_rl = mixed_v3_element_order_digest(&stats.per_marker_elems[&1]);
    let eod_fl = mixed_v3_element_order_digest(&stats.per_marker_elems[&2]);
    let a0 = tri_area_m2(&mesh.nodes, [shared_z[2][0], shared_z[2][1], shared_z[2][2]]);
    let a1 = tri_area_m2(&mesh.nodes, [shared_z[2][0], shared_z[2][2], shared_z[2][3]]);
    let mut gamma_mgo = InterfaceMarkerV3IR {
        marker_name: "Gamma_MgO".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "rl".to_string(),
        plus_object_id: Some("fl".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "split_coincident_pair".to_string(),
        facet_count: 2,
        area_m2: a0 + a1,
        max_in_plane_offset_m: 0.0,
        facet_pairs: vec![
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: ord_minus_0,
                plus_facet_global_ordinal: ord_plus_0,
                minus_nodes: [shared_z[2][0], shared_z[2][1], shared_z[2][2]],
                plus_nodes: [fl_bot_split[0], fl_bot_split[1], fl_bot_split[2]],
                area_m2: a0,
            },
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: ord_minus_1,
                plus_facet_global_ordinal: ord_plus_1,
                minus_nodes: [shared_z[2][0], shared_z[2][2], shared_z[2][3]],
                plus_nodes: [fl_bot_split[0], fl_bot_split[2], fl_bot_split[3]],
                area_m2: a1,
            },
        ],
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let tie_digest = Some(mixed_v3_scalar_tie_pairs_digest(&tie_pairs));
    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "rl".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&1].clone(),
                node_count: stats.per_marker_nodes[&1].len() as u64,
                element_count: stats.per_marker_elems[&1].len() as u64,
                volume_m3: stats.per_marker_vols[&1],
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
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&2].clone(),
                node_count: stats.per_marker_nodes[&2].len() as u64,
                element_count: stats.per_marker_elems[&2].len() as u64,
                volume_m3: stats.per_marker_vols[&2],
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
        transition_shell_thickness_m: d_air,
        transition_shell_interface_tri3_count: shell_tri3_count,
        interface_marker,
        outer_boundary_marker: outer_marker,
        magnetic_bounds_min_m: [
            stats.per_marker_bounds[&1].0[0].min(stats.per_marker_bounds[&2].0[0]),
            stats.per_marker_bounds[&1].0[1].min(stats.per_marker_bounds[&2].0[1]),
            stats.per_marker_bounds[&1].0[2].min(stats.per_marker_bounds[&2].0[2]),
        ],
        magnetic_bounds_max_m: [
            stats.per_marker_bounds[&1].1[0].max(stats.per_marker_bounds[&2].1[0]),
            stats.per_marker_bounds[&1].1[1].max(stats.per_marker_bounds[&2].1[1]),
            stats.per_marker_bounds[&1].1[2].max(stats.per_marker_bounds[&2].1[2]),
        ],
        airbox_bounds_min_m: stats.all_bounds.0,
        airbox_bounds_max_m: stats.all_bounds.1,
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: stats.jmin,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: stats.sjmin,
        scaled_jacobian_p05_by_family: stats.sjp05,
        magnetic_volume_m3: stats.mag_vol,
        expected_magnetic_volume_m3: stats.mag_vol,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: stats.air_vol,
        shared_domain_volume_m3: stats.mag_vol + stats.air_vol,
        expected_shared_domain_volume_m3: stats.mag_vol + stats.air_vol,
        shared_domain_relative_volume_error: 0.0,
        marker_coverage_complete: true,
        nonconforming_face_count: 0,
        orphan_face_count: 0,
        nonmanifold_face_count: 0,
        coincident_interface_face_count: 0,
        deterministic_inputs: mixed_v3_deterministic_inputs(
            MIXED_V3_STRATEGY_SHARED_AIRBOX,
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
        strategy: MIXED_V3_STRATEGY_SHARED_AIRBOX.to_string(),
        effective_gmsh_thread_count: 1,
        cell_family_counts_by_marker: stats.by_marker,
        cell_family_counts_by_part: stats.by_part,
        facet_family_counts_by_role_marker: summarize_facets_by_role_marker(&mesh),
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("M2.2e split-airbox v3 certificate must validate");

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

fn attach_split_two_layer_prism_v3_mesh(
    ir: &mut ProblemIR,
    half_w: f64,
    l1: f64,
    l2: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    let corners = [
        [-half_w, -half_w],
        [half_w, -half_w],
        [half_w, half_w],
        [-half_w, half_w],
    ];
    let z_levels = [0.0, l1, l1, l1 + l2];
    let mut nodes = Vec::with_capacity(16);
    for &z in &z_levels {
        for &[x, y] in &corners {
            nodes.push([x, y, z]);
        }
    }

    let cells = FemConnectivityIR {
        types: vec![FemCellTypeIR::Prism6; 4],
        offsets: vec![0, 6, 12, 18, 24],
        nodes: vec![
            0, 1, 2, 4, 5, 6,
            0, 2, 3, 4, 6, 7,
            8, 9, 10, 12, 13, 14,
            8, 10, 11, 12, 14, 15,
        ],
        global_ordinals: vec![0, 1, 2, 3],
        mesh_parts: vec![FemCellMeshPartIR::Magnetic; 4],
    };

    let facets = FemFacetConnectivityIR {
        types: vec![
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
            FemFacetTypeIR::Quad4,
        ],
        roles: vec![
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::MaterialInterface,
            FemFacetRoleIR::MaterialInterface,
            FemFacetRoleIR::MaterialInterface,
            FemFacetRoleIR::MaterialInterface,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
        ],
        offsets: vec![
            0, 3, 6, 9, 12, 15, 18, 21, 24, 28, 32, 36, 40, 44, 48, 52, 56,
        ],
        nodes: vec![
            0, 2, 1, 0, 3, 2,
            4, 5, 6, 4, 6, 7,
            8, 9, 10, 8, 10, 11,
            12, 13, 14, 12, 14, 15,
            0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7,
            8, 9, 13, 12, 9, 10, 14, 13, 10, 11, 15, 14, 11, 8, 12, 15,
        ],
        global_ordinals: (0..16).collect(),
    };

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m22e-split-two-layer".to_string(),
        nodes,
        cells,
        element_markers: vec![1, 1, 2, 2],
        facets,
        boundary_markers: vec![2, 2, 102, 102, 103, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };

    let stats = summarize_mesh_stats(&mesh);
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_rl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&1]);
    let nod_fl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&2]);
    let eod_rl = mixed_v3_element_order_digest(&stats.per_marker_elems[&1]);
    let eod_fl = mixed_v3_element_order_digest(&stats.per_marker_elems[&2]);

    let a0 = tri_area_m2(&mesh.nodes, [4, 5, 6]);
    let a1 = tri_area_m2(&mesh.nodes, [4, 6, 7]);
    let mut gamma_mgo = InterfaceMarkerV3IR {
        marker_name: "Gamma_MgO".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "rl".to_string(),
        plus_object_id: Some("fl".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "split_coincident_pair".to_string(),
        facet_count: 2,
        area_m2: a0 + a1,
        max_in_plane_offset_m: 0.0,
        facet_pairs: vec![
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: 2,
                plus_facet_global_ordinal: 4,
                minus_nodes: [4, 5, 6],
                plus_nodes: [8, 9, 10],
                area_m2: a0,
            },
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: 3,
                plus_facet_global_ordinal: 5,
                minus_nodes: [4, 6, 7],
                plus_nodes: [8, 10, 11],
                area_m2: a1,
            },
        ],
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "rl".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&1].clone(),
                node_count: 8,
                element_count: 2,
                volume_m3: stats.per_marker_vols[&1],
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
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&2].clone(),
                node_count: 8,
                element_count: 2,
                volume_m3: stats.per_marker_vols[&2],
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
        scalar_potential_tie_pairs: vec![[4, 8], [5, 9], [6, 10], [7, 11]],
        scalar_potential_tie_pairs_digest: Some(mixed_v3_scalar_tie_pairs_digest(&[
            [4, 8],
            [5, 9],
            [6, 10],
            [7, 11],
        ])),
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
        magnetic_bounds_min_m: [-half_w, -half_w, 0.0],
        magnetic_bounds_max_m: [half_w, half_w, l1 + l2],
        airbox_bounds_min_m: [-half_w, -half_w, 0.0],
        airbox_bounds_max_m: [half_w, half_w, l1 + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: stats.jmin,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: stats.sjmin,
        scaled_jacobian_p05_by_family: stats.sjp05,
        magnetic_volume_m3: stats.mag_vol,
        expected_magnetic_volume_m3: stats.mag_vol,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: stats.mag_vol,
        expected_shared_domain_volume_m3: stats.mag_vol,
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
        cell_family_counts_by_marker: stats.by_marker,
        cell_family_counts_by_part: stats.by_part,
        facet_family_counts_by_role_marker: summarize_facets_by_role_marker(&mesh),
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("M2.2e body-only split v3 certificate must validate");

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

fn attach_vortex_axisymmetric_split_two_layer_v3_mesh(
    ir: &mut ProblemIR,
    z_radii: [f64; 4],
    inner_frac: f64,
    l1: f64,
    l2: f64,
    geometry_kind: &str,
    frustum_rl: [f64; 2],
    frustum_fl: [f64; 2],
    mesh_name: &str,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    let n_sec = 8usize;
    let pts_per_plane = 1 + 2 * n_sec;
    let z_levels = [0.0, l1, l1, l1 + l2];
    let r_max = z_radii.into_iter().fold(0.0_f64, f64::max);
    let mut nodes = Vec::with_capacity(4 * pts_per_plane);
    for (&z, &r_outer) in z_levels.iter().zip(z_radii.iter()) {
        let r_inner = inner_frac * r_outer;
        nodes.push([0.0, 0.0, z]);
        for &r in &[r_inner, r_outer] {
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
        mesh_name: mesh_name.to_string(),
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
        per_domain_quality: std::collections::HashMap::new(),
    };

    let stats = summarize_mesh_stats(&mesh);
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_rl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&1]);
    let nod_fl = mixed_v3_node_order_digest(&stats.per_marker_nodes[&2]);
    let eod_rl = mixed_v3_element_order_digest(&stats.per_marker_elems[&1]);
    let eod_fl = mixed_v3_element_order_digest(&stats.per_marker_elems[&2]);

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
                geometry_kind: geometry_kind.to_string(),
                frustum_radii_m: Some(frustum_rl),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&1].clone(),
                node_count: stats.per_marker_nodes[&1].len() as u64,
                element_count: stats.per_marker_elems[&1].len() as u64,
                volume_m3: stats.per_marker_vols[&1],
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
                geometry_kind: geometry_kind.to_string(),
                frustum_radii_m: Some(frustum_fl),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&2].clone(),
                node_count: stats.per_marker_nodes[&2].len() as u64,
                element_count: stats.per_marker_elems[&2].len() as u64,
                volume_m3: stats.per_marker_vols[&2],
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
        magnetic_bounds_min_m: [-r_max, -r_max, 0.0],
        magnetic_bounds_max_m: [r_max, r_max, l1 + l2],
        airbox_bounds_min_m: [-r_max, -r_max, 0.0],
        airbox_bounds_max_m: [r_max, r_max, l1 + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: stats.jmin,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: stats.sjmin,
        scaled_jacobian_p05_by_family: stats.sjp05,
        magnetic_volume_m3: stats.mag_vol,
        expected_magnetic_volume_m3: stats.mag_vol,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: stats.mag_vol,
        expected_shared_domain_volume_m3: stats.mag_vol,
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
        cell_family_counts_by_marker: stats.by_marker,
        cell_family_counts_by_part: stats.by_part,
        facet_family_counts_by_role_marker: summarize_facets_by_role_marker(&mesh),
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("M2.2e vortex disk v3 certificate must validate");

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

fn attach_vortex_disk_split_two_layer_v3_mesh(
    ir: &mut ProblemIR,
    radius_m: f64,
    inner_r_m: f64,
    l1: f64,
    l2: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    attach_vortex_axisymmetric_split_two_layer_v3_mesh(
        ir,
        [radius_m; 4],
        inner_r_m / radius_m,
        l1,
        l2,
        "cylinder",
        [radius_m, radius_m],
        [radius_m, radius_m],
        "fem-m22e-vortex-disk",
        rl_mat,
        fl_mat,
    );
}

fn attach_tapered_cone_vortex_split_two_layer_v3_mesh(
    ir: &mut ProblemIR,
    r_bot: f64,
    r_mid: f64,
    r_top: f64,
    inner_frac: f64,
    l1: f64,
    l2: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
) {
    attach_vortex_axisymmetric_split_two_layer_v3_mesh(
        ir,
        [r_bot, r_mid, r_mid, r_top],
        inner_frac,
        l1,
        l2,
        "cone_frustum",
        [r_bot, r_mid],
        [r_mid, r_top],
        "fem-m22e-tapered-cone-vortex",
        rl_mat,
        fl_mat,
    );
}

fn attach_fem_double_hints(ir: &mut ProblemIR, hmax: f64, gpu_strategy: Option<&str>) {
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    let fem_json = match gpu_strategy {
        Some(strat) => serde_json::json!({
            "order": 1,
            "hmax": hmax,
            "demag_solver_policy": {
                "rtol": 1.0e-12,
                "gpu_strategy": strat
            }
        }),
        None => serde_json::json!({"order": 1, "hmax": hmax}),
    };
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(serde_json::from_value(fem_json).expect("valid FemHintsIR")),
        hybrid: None,
    });
}

fn base_fem_two_layer_ir(half_w: f64, l1: f64, l2: f64) -> (ProblemIR, MaterialIR, MaterialIR) {
    let full_w = 2.0 * half_w;
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m22e_fem_gpu_parity".to_string();
    ir.mtj_schema_version = Some("1.0.0".to_string());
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
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [full_w, full_w, l1],
                }),
                by: [0.0, 0.0, 0.5 * l1],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [full_w, full_w, l2],
                }),
                by: [0.0, 0.0, l1 + 0.5 * l2],
            },
        ],
    };
    let rl_mat = MaterialIR {
        name: "CoFeB_RL".to_string(),
        saturation_magnetisation: 1.05e6,
        exchange_stiffness: 2.0e-11,
        damping: 0.05,
        uniaxial_anisotropy: Some(1.5e5),
        anisotropy_axis: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    let fl_mat = MaterialIR {
        name: "CoFeB_FL".to_string(),
        saturation_magnetisation: 0.90e6,
        exchange_stiffness: 1.5e-11,
        damping: 0.03,
        uniaxial_anisotropy: Some(1.2e4),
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
                value: normalize3([0.15, 0.92, -0.36]),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([0.62, -0.35, 0.70]),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.015, -0.020, 0.010],
        },
    ];
    ir = with_runtime_device(ir, "cpu");
    attach_fem_double_hints(&mut ir, half_w, None);
    (ir, rl_mat, fl_mat)
}

fn attach_tunnel_transport_and_circuit(
    ir: &mut ProblemIR,
    circuit: Option<ExternalCircuitIR>,
    mgo_gap: f64,
    with_bdr: bool,
    with_oersted: bool,
    reaction_on_reference: bool,
    vcma_xi: f64,
) {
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
        v_half: if with_bdr { Some(0.55) } else { None },
        bdr_c1_p: if with_bdr { 0.06 } else { 0.0 },
        bdr_c2_p: if with_bdr { 0.40 } else { 0.0 },
        bdr_c1_ap: if with_bdr { -0.04 } else { 0.0 },
        bdr_c2_ap: if with_bdr { 0.85 } else { 0.0 },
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
        barrier_thickness_m: Some(mgo_gap),
        reaction_on_reference,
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
    if vcma_xi != 0.0 {
        ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
            id: "ipma_fl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "fl".to_string(),
                cap: AxialCapSelectorIR::Bottom,
            },
            k_s: 1.0e-4,
            vcma_xi,
            barrier_thickness: Some(mgo_gap),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: Some("mgo".to_string()),
            enabled: true,
        }];
    }
    if with_oersted {
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
    }
    if let Some(circ) = circuit {
        ir.external_circuits = vec![circ];
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TimeEvolutionParitySummary {
    final_magnetization: Vec<[f64; 3]>,
    e_total: f64,
    e_demag: f64,
    e_ex: f64,
    e_ani: f64,
    mtj_resistance_ohm: f64,
    mtj_voltage_v: f64,
    mtj_current_a: f64,
    mtj_tmr_ratio: f64,
    mtj_joule_power_w: f64,
    mtj_breakdown_ratio: f64,
}

#[test]
fn fem_gpu_time_evolution_linear_and_nonlinear_bdr_vcma_stt_split_demag_parity() {
    let half_w = 4.0e-9;
    let l1 = 10.0e-9;
    let l2 = 10.0e-9;
    let d_air = 10.0e-9;
    let dt_s = 5.0e-15;
    let until_s = 2.5e-13;
    let cases = [
        ("lin-cudss-react1", false, true, "cudss", "cudss_direct"),
        ("bdr-amg-react0", true, false, "cg_amg", "hypre_krylov"),
    ];

    let build_case = |with_bdr: bool, reaction_on_ref: bool, gpu_strategy: &str| -> ProblemIR {
        let (mut ir_base, rl_mat, fl_mat) = base_fem_two_layer_ir(half_w, l1, l2);
        ir_base.energy_terms.push(EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::PoissonRobin,
        });
        attach_fem_double_hints(&mut ir_base, half_w, Some(gpu_strategy));
        attach_tunnel_transport_and_circuit(
            &mut ir_base,
            None,
            1.0e-9,
            with_bdr,
            false,
            reaction_on_ref,
            -35.0e-15,
        );
        ir_base.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!({"minus_v": 0.42, "plus_v": 0.0}),
        );
        ir_base.study = StudyIR::TimeEvolution {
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
                        name: "mtj_resistance".to_string(),
                        every_seconds: dt_s,
                    },
                    OutputIR::Scalar {
                        name: "mtj_voltage".to_string(),
                        every_seconds: dt_s,
                    },
                    OutputIR::Scalar {
                        name: "mtj_current".to_string(),
                        every_seconds: dt_s,
                    },
                ],
            },
            mechanics: None,
        };
        attach_split_two_layer_prism_airbox_v3_mesh(
            &mut ir_base,
            half_w,
            l1,
            l2,
            d_air,
            &rl_mat,
            &fl_mat,
        );
        ir_base
    };

    const TE_PHASE_ENV: &str = "FULLMAG_M22E_TE_PHASE";
    const TE_ROOT_ENV: &str = "FULLMAG_M22E_TE_ROOT";
    match std::env::var(TE_PHASE_ENV).ok().as_deref() {
        Some("cpu") => {
            let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
            if !is_native_fem_cpu_available() {
                assert!(!require_cuda, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM CPU backend is unavailable");
                return;
            }
            let root = PathBuf::from(std::env::var(TE_ROOT_ENV).expect("FULLMAG_M22E_TE_ROOT set"));
            for (tag, with_bdr, reaction_on_ref, gpu_strategy, _) in cases {
                let ir_cpu = with_runtime_device(build_case(with_bdr, reaction_on_ref, gpu_strategy), "cpu");
                plan(&ir_cpu).expect("FEM CPU airbox+transport plan");
                let d_cpu = root.join(format!("{tag}-cpu"));
                fs::create_dir_all(&d_cpu).expect("create te cpu dir");
                let res_cpu = run_problem(&ir_cpu, until_s, &d_cpu)
                    .unwrap_or_else(|e| panic!("{tag}: FEM CPU failed: {}", e.message));
                assert_eq!(res_cpu.status, RunStatus::Completed);
                let s_cpu = res_cpu.steps.last().unwrap();
                let ec = s_cpu.mtj_electrical.as_ref().expect("CPU mtj_electrical");
                let summary = TimeEvolutionParitySummary {
                    final_magnetization: res_cpu.final_magnetization,
                    e_total: s_cpu.e_total,
                    e_demag: s_cpu.e_demag,
                    e_ex: s_cpu.e_ex,
                    e_ani: s_cpu.e_ani,
                    mtj_resistance_ohm: ec.mtj_resistance_ohm,
                    mtj_voltage_v: ec.mtj_voltage_v,
                    mtj_current_a: ec.mtj_current_a,
                    mtj_tmr_ratio: ec.mtj_tmr_ratio,
                    mtj_joule_power_w: ec.mtj_joule_power_w,
                    mtj_breakdown_ratio: ec.mtj_breakdown_ratio,
                };
                fs::write(
                    root.join(format!("{tag}-cpu.summary.json")),
                    serde_json::to_string(&summary).unwrap(),
                )
                .unwrap();
            }
        }
        Some("gpu") => {
            let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
            if !is_native_fem_gpu_available() {
                assert!(!require_cuda, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM GPU backend is unavailable");
                return;
            }
            let root = PathBuf::from(std::env::var(TE_ROOT_ENV).expect("FULLMAG_M22E_TE_ROOT set"));
            for (tag, with_bdr, reaction_on_ref, gpu_strategy, expected_gpu_solver) in cases {
                let summary_path = root.join(format!("{tag}-cpu.summary.json"));
                if !summary_path.is_file() {
                    assert!(!require_cuda, "missing CPU parity summary for {tag}");
                    return;
                }
                let summary: TimeEvolutionParitySummary =
                    serde_json::from_str(&fs::read_to_string(&summary_path).unwrap()).unwrap();
                let ir_gpu = with_runtime_device(build_case(with_bdr, reaction_on_ref, gpu_strategy), "cuda");
                plan(&ir_gpu).expect("FEM GPU airbox+transport plan");
                let d_gpu = root.join(format!("{tag}-gpu"));
                fs::create_dir_all(&d_gpu).expect("create te gpu dir");
                let res_gpu = run_problem(&ir_gpu, until_s, &d_gpu)
                    .unwrap_or_else(|e| panic!("{tag}: FEM GPU failed: {}", e.message));
                assert_eq!(res_gpu.status, RunStatus::Completed);
                assert_mag_close(&format!("{tag} m_final"), &res_gpu.final_magnetization, &summary.final_magnetization, 1.0e-6);

                let s_gpu = res_gpu.steps.last().unwrap();
                assert_scalar_close(&format!("{tag} E_total"), s_gpu.e_total, summary.e_total, 1.0e-5, 1.0e-26);
                assert_scalar_close(&format!("{tag} E_demag"), s_gpu.e_demag, summary.e_demag, 1.0e-5, 1.0e-26);
                assert_scalar_close(&format!("{tag} E_ex"), s_gpu.e_ex, summary.e_ex, 1.0e-5, 1.0e-26);
                assert_scalar_close(&format!("{tag} E_ani"), s_gpu.e_ani, summary.e_ani, 1.0e-5, 1.0e-26);

                let eg = s_gpu.mtj_electrical.as_ref().expect("GPU mtj_electrical");
                assert_scalar_close(&format!("{tag} mtj_resistance_ohm"), eg.mtj_resistance_ohm, summary.mtj_resistance_ohm, 1.0e-5, 1.0e-12);
                assert_scalar_close(&format!("{tag} mtj_voltage_v"), eg.mtj_voltage_v, summary.mtj_voltage_v, 1.0e-5, 1.0e-12);
                assert_scalar_close(&format!("{tag} mtj_current_a"), eg.mtj_current_a, summary.mtj_current_a, 1.0e-5, 1.0e-12);
                assert_scalar_close(&format!("{tag} mtj_tmr_ratio"), eg.mtj_tmr_ratio, summary.mtj_tmr_ratio, 1.0e-5, 1.0e-12);
                assert_scalar_close(&format!("{tag} mtj_joule_power_w"), eg.mtj_joule_power_w, summary.mtj_joule_power_w, 1.0e-5, 1.0e-18);
                assert_scalar_close(&format!("{tag} mtj_breakdown_ratio"), eg.mtj_breakdown_ratio, summary.mtj_breakdown_ratio, 1.0e-5, 1.0e-12);

                let prov_gpu = read_metadata_provenance(&d_gpu);
                assert_strict_fem_gpu_provenance_json(tag, &prov_gpu);
                assert_eq!(
                    prov_gpu["fem_poisson_demag"]["resolved_linear_solver"],
                    expected_gpu_solver,
                    "{tag}: expected {expected_gpu_solver}, got {}",
                    prov_gpu["fem_poisson_demag"]
                );
            }
        }
        other => {
            if let Some(unexpected) = other {
                panic!("unexpected {TE_PHASE_ENV}={unexpected}");
            }
            let _guard = FEM_GPU_TEST_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let root = TempDirGuard::new("te-split-demag");
            let exe = std::env::current_exe().expect("resolve test executable path");
            let test_name = "fem_gpu_time_evolution_linear_and_nonlinear_bdr_vcma_stt_split_demag_parity";
            for phase in ["cpu", "gpu"] {
                let output = std::process::Command::new(&exe)
                    .args(["--exact", test_name, "--nocapture"])
                    .env(TE_PHASE_ENV, phase)
                    .env(TE_ROOT_ENV, root.path())
                    .output()
                    .unwrap_or_else(|e| panic!("spawn {phase} child for {test_name}: {e}"));
                if !output.stderr.is_empty() {
                    eprint!("{}", String::from_utf8_lossy(&output.stderr));
                }
                assert!(
                    output.status.success(),
                    "isolated {phase} child '{test_name}' failed (status={}):\nstdout:\n{}\nstderr:\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr),
                );
            }
        }
    }
}

#[test]
fn fem_gpu_external_circuit_and_oersted_topologies_parity() {
    run_isolated_fem_gpu_test(
        "fem_gpu_external_circuit_and_oersted_topologies_parity",
        || {

    let half_w = 10.0e-9;
    let l1 = 2.0e-9;
    let l2 = 2.0e-9;
    let dt_s = 5.0e-15;
    let until_s = 5.0e-13;

    let circ_4t = ExternalCircuitIR {
        id: "circ_4t".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 0.0,
        r_shunt: Some(5000.0),
        c_pad: 2.0e-15,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 8.0e-5,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    };

    let circ_2t_fl = ExternalCircuitIR {
        id: "circ_2t_fl".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
        tunnel_barrier_id: "mgo".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 25.0,
        r_shunt: Some(20_000.0),
        c_pad: 2.0e-15,
        l_field_line: 0.0,
        bias_tee_c: None,
        bias_tee_l: None,
        r_load: None,
        dc_bias_current: 0.0,
        dc_bias_voltage: Some(0.28),
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 200.0e-9,
            "direction": [1.0, 0.0, 0.0],
            "peak_current_a": 1.2e-2
        })),
        enabled: true,
    };

    let circ_rect = ExternalCircuitIR {
        id: "circ_rect".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::SeriesRectenna,
        tunnel_barrier_id: "mgo".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 25.0,
        r_shunt: Some(20_000.0),
        c_pad: 2.0e-15,
        l_field_line: 0.25e-9,
        bias_tee_c: Some(10.0e-12),
        bias_tee_l: Some(2.0e-9),
        r_load: Some(500.0),
        dc_bias_current: 5.0e-5,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: Some(0.0),
        rf_frequency_hz: Some(5.0e9),
        rf_phase_rad: 0.25,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 200.0e-9,
            "direction": [1.0, 0.0, 0.0]
        })),
        enabled: true,
    };

    let mut cpu_cases = Vec::new();
    for (tag, with_oersted, circ) in [
        ("4t", false, circ_4t),
        ("2tfl-oersted", true, circ_2t_fl),
        ("rectenna-finite-bt", true, circ_rect),
    ] {
        let (mut ir, rl_mat, fl_mat) = base_fem_two_layer_ir(half_w, l1, l2);
        attach_tunnel_transport_and_circuit(
            &mut ir,
            Some(circ.clone()),
            1.0e-9,
            true,
            with_oersted,
            true,
            -30.0e-15,
        );
        let mut outputs = vec![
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
                name: "mtj_current".to_string(),
                every_seconds: dt_s,
            },
        ];
        if circ.rf_power_dbm.is_some() {
            outputs.push(OutputIR::Scalar {
                name: "spin_diode_rectified_voltage".to_string(),
                every_seconds: dt_s,
            });
        }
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
                outputs,
            },
            mechanics: None,
        };
        attach_split_two_layer_prism_v3_mesh(&mut ir, half_w, l1, l2, &rl_mat, &fl_mat);

        let ir_cpu = with_runtime_device(ir.clone(), "cpu");
        let ir_gpu = with_runtime_device(ir, "cuda");
        let d_cpu = TempDirGuard::new(&format!("circ-{tag}-cpu"));

        let r_cpu = run_problem(&ir_cpu, until_s, d_cpu.path())
            .unwrap_or_else(|e| panic!("{tag}: CPU failed: {}", e.message));
        assert_eq!(r_cpu.status, RunStatus::Completed);
        cpu_cases.push((tag, ir_gpu, d_cpu, r_cpu));
    }

    for (tag, ir_gpu, d_cpu, r_cpu) in cpu_cases {
        let d_gpu = TempDirGuard::new(&format!("circ-{tag}-gpu"));
        let r_gpu = run_problem(&ir_gpu, until_s, d_gpu.path())
            .unwrap_or_else(|e| panic!("{tag}: GPU failed: {}", e.message));
        assert_eq!(r_gpu.status, RunStatus::Completed);

        assert_mag_close(&format!("{tag} m_final"), &r_gpu.final_magnetization, &r_cpu.final_magnetization, 1.0e-6);

        let ec = r_cpu.steps.last().unwrap().mtj_electrical.as_ref().unwrap();
        let eg = r_gpu.steps.last().unwrap().mtj_electrical.as_ref().unwrap();
        assert_scalar_close(&format!("{tag} mtj_resistance_ohm"), eg.mtj_resistance_ohm, ec.mtj_resistance_ohm, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("{tag} mtj_voltage_v"), eg.mtj_voltage_v, ec.mtj_voltage_v, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("{tag} mtj_current_a"), eg.mtj_current_a, ec.mtj_current_a, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("{tag} spin_diode_rectified_voltage_v"), eg.spin_diode_rectified_voltage_v, ec.spin_diode_rectified_voltage_v, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("{tag} spin_diode_in_phase_v"), eg.spin_diode_in_phase_v, ec.spin_diode_in_phase_v, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("{tag} spin_diode_quadrature_v"), eg.spin_diode_quadrature_v, ec.spin_diode_quadrature_v, 1.0e-5, 1.0e-12);

        let ef_c = read_electrical_final(d_cpu.path());
        let ef_g = read_electrical_final(d_gpu.path());
        assert_scalar_close(
            &format!("{tag} lockin_weight_s"),
            ef_g["lockin_weight_s"].as_f64().unwrap(),
            ef_c["lockin_weight_s"].as_f64().unwrap(),
            1.0e-5,
            1.0e-24,
        );

        let prov_gpu = read_metadata_provenance(d_gpu.path());
        assert_strict_fem_gpu_provenance_json(tag, &prov_gpu);
    }
        },
    );
}

#[test]
fn fem_gpu_electrical_hysteresis_with_split_demag_parity() {
    run_isolated_fem_gpu_test(
        "fem_gpu_electrical_hysteresis_with_split_demag_parity",
        || {

    let half_w = 4.0e-9;
    let l1 = 10.0e-9;
    let l2 = 10.0e-9;
    let d_air = 10.0e-9;
    let fields_mt = vec![100.0, 0.0, -150.0, -300.0];

    let (mut ir, mut rl_mat, mut fl_mat) = base_fem_two_layer_ir(half_w, l1, l2);
    rl_mat.uniaxial_anisotropy = Some(1.0e6);
    rl_mat.anisotropy_axis = Some([0.0, 1.0, 0.0]);
    rl_mat.damping = 0.5;
    fl_mat.uniaxial_anisotropy = Some(1.0e4);
    fl_mat.anisotropy_axis = Some([0.0, 1.0, 0.0]);
    fl_mat.damping = 0.5;
    ir.materials = vec![rl_mat.clone(), fl_mat.clone()];
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [0.0, 1.0, 0.0],
    });
    ir.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([0.2, 0.98, 0.0]),
    });
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::PoissonRobin,
        },
    ];
    attach_fem_double_hints(&mut ir, half_w, Some("cudss"));
    attach_tunnel_transport_and_circuit(&mut ir, None, 1.0e-9, false, false, true, 0.0);
    ir.tunnel_barriers[0].torkance_dl_a1 = 0.0;
    ir.tunnel_barriers[0].torkance_dl_a2 = 0.0;
    ir.tunnel_barriers[0].torkance_fl_b1 = 0.0;
    ir.tunnel_barriers[0].torkance_fl_b2 = 0.0;
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(5.0e-13),
    );
    let settle_step = SettleStepIR::Relax {
        method: "llg_overdamped".to_string(),
        alpha: 0.5,
        torque_tolerance: 1.0e4,
        max_steps: 400,
        applies_to: None,
        stop_criteria: None,
        timestep_s: Some(5.0e-13),
        max_pseudotime_s: None,
        max_physical_time_s: None,
        on_non_convergence: "continue_with_warning".to_string(),
        retry_timestep_scale: None,
        retry_max_attempts: None,
    };
    ir.study = StudyIR::Hysteresis {
        field_min_mT: None,
        field_max_mT: None,
        field_step_mT: None,
        field_values_mT: Some(fields_mt.clone()),
        field_unit_provenance: None,
        direction: None,
        orientation: Some(FieldOrientationIR::Global {
            vector: normalize3([0.08, 1.0, 0.0]),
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
        dc_bias_current: 0.0,
        circuit_id: None,
        bias_field_mT: None,
        dynamics: None,
        supervisor: None,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1.0e-12,
            }],
        },
    };
    attach_split_two_layer_prism_airbox_v3_mesh(&mut ir, half_w, l1, l2, d_air, &rl_mat, &fl_mat);

    let ir_cpu = with_runtime_device(ir.clone(), "cpu");
    let ir_gpu = with_runtime_device(ir, "cuda");
    let d_cpu = TempDirGuard::new("hyst-cpu");
    let d_gpu = TempDirGuard::new("hyst-gpu");

    let r_cpu = run_problem(&ir_cpu, 0.0, d_cpu.path()).expect("FEM CPU hysteresis");
    let r_gpu = run_problem(&ir_gpu, 0.0, d_gpu.path()).expect("FEM GPU hysteresis");
    assert_eq!(r_cpu.status, RunStatus::Completed);
    assert_eq!(r_gpu.status, RunStatus::Completed);

    let pts_cpu: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(d_cpu.path().join("hysteresis_points.json")).unwrap(),
    )
    .unwrap();
    let pts_gpu: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(d_gpu.path().join("hysteresis_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pts_cpu.len(), fields_mt.len());
    assert_eq!(pts_gpu.len(), fields_mt.len());

    for (i, (pc, pg)) in pts_cpu.iter().zip(pts_gpu.iter()).enumerate() {
        for c in 0..3 {
            assert_scalar_close(
                &format!("hyst pt[{i}] m_avg[{c}]"),
                pg.m_avg[c],
                pc.m_avg[c],
                1.0e-4,
                1.0e-6,
            );
        }
        assert_scalar_close(
            &format!("hyst pt[{i}] mtj_resistance_ohm"),
            pg.mtj_resistance_ohm.unwrap(),
            pc.mtj_resistance_ohm.unwrap(),
            1.0e-4,
            1.0e-9,
        );
    }

    let m_cpu: HysteresisMetrics = serde_json::from_str(
        &fs::read_to_string(d_cpu.path().join("hysteresis_metrics.json")).unwrap(),
    )
    .unwrap();
    let m_gpu: HysteresisMetrics = serde_json::from_str(
        &fs::read_to_string(d_gpu.path().join("hysteresis_metrics.json")).unwrap(),
    )
    .unwrap();
    let ec = m_cpu.electrical_metrics.unwrap();
    let eg = m_gpu.electrical_metrics.unwrap();
    assert!(eg.r_max_ohm > 1.8 * eg.r_min_ohm, "expected FL switching on GPU");
    assert_scalar_close("hyst tmr_loop_ratio", eg.tmr_loop_ratio, ec.tmr_loop_ratio, 1.0e-4, 1.0e-9);

    let prov_gpu: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(d_gpu.path().join("hysteresis_execution_provenance.json")).unwrap(),
    )
    .unwrap();
    assert_strict_fem_gpu_provenance_json("hysteresis", &prov_gpu);
    assert_eq!(prov_gpu["fem_poisson_demag"]["resolved_linear_solver"], "cudss_direct");
        },
    );
}

#[test]
fn fem_gpu_iv_bias_rf_sweeps_parity() {
    run_isolated_fem_gpu_test(
        "fem_gpu_iv_bias_rf_sweeps_parity",
        || {

    let assert_sweep_manifest_gpu = |label: &str, dir: &Path| {
        let man: MtjSweepManifestV1 = serde_json::from_str(
            &fs::read_to_string(dir.join("mtj_sweep_manifest.v1.json")).unwrap(),
        )
        .unwrap();
        let man_prov = serde_json::to_value(&man.execution_provenance).unwrap();
        assert_strict_fem_gpu_provenance_json(&format!("{label}-manifest"), &man_prov);
        let meta_prov = read_metadata_provenance(dir);
        assert_strict_fem_gpu_provenance_json(&format!("{label}-metadata"), &meta_prov);
    };

    // 1. IvSweep (Voltage with breakdown guardrail + Current)
    let make_iv = |mode: IvSweepModeIR, schedule: Vec<f64>| -> ProblemIR {
        let half_w = 10.0e-9;
        let l1 = 2.0e-9;
        let l2 = 2.0e-9;
        let (mut ir, rl_mat, fl_mat) = base_fem_two_layer_ir(half_w, l1, l2);
        let circ = ExternalCircuitIR {
            id: "circ_iv".to_string(),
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
        };
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), 1.0e-9, true, false, true, 0.0);
        ir.problem_meta.runtime_metadata.insert(
            "mtj_sweep_dt_s".to_string(),
            serde_json::json!(2.0e-13),
        );
        ir.problem_meta.runtime_metadata.insert(
            "mtj_sweep_max_steps".to_string(),
            serde_json::json!(15u64),
        );
        ir.study = StudyIR::IvSweep {
            schema_version: "mtj_iv_sweep_stage.v1".to_string(),
            mode,
            schedule,
            circuit_id: Some("circ_iv".to_string()),
            settle_policy: "damped_llg_steady_state".to_string(),
            stop_on_breakdown_ratio: 0.90,
            record_per_layer_magnetization: true,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        attach_split_two_layer_prism_v3_mesh(&mut ir, half_w, l1, l2, &rl_mat, &fl_mat);
        ir
    };

    let mut iv_cpu_runs = Vec::new();
    for (tag, mode, sched) in [
        ("iv-v", IvSweepModeIR::Voltage, vec![0.20, 0.50, 1.05, 1.20]),
        ("iv-i", IvSweepModeIR::Current, vec![5.0e-6, 1.5e-5]),
    ] {
        let ir = make_iv(mode.clone(), sched);
        let d_cpu = TempDirGuard::new(&format!("{tag}-cpu"));
        let r_cpu = run_problem(&with_runtime_device(ir.clone(), "cpu"), 0.0, d_cpu.path()).unwrap();
        assert_eq!(r_cpu.status, RunStatus::Completed);
        iv_cpu_runs.push((tag, mode, ir, d_cpu));
    }

    // 2. BiasCurrentSweep (vortex disk + PSD + vortex core)
    let radius_m = 60.0e-9;
    let inner_r_m = 12.0e-9;
    let l1 = 2.0e-9;
    let l2 = 4.0e-9;
    let (mut ir_bias, mut rl_v, mut fl_v) = base_fem_two_layer_ir(radius_m, l1, l2);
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
    rl_v.saturation_magnetisation = 1.0e6;
    rl_v.exchange_stiffness = 1.8e-11;
    rl_v.damping = 0.05;
    rl_v.uniaxial_anisotropy = Some(5.0e5);
    rl_v.anisotropy_axis = Some([0.0, 1.0, 0.0]);
    fl_v.saturation_magnetisation = 550.0e3;
    fl_v.exchange_stiffness = 1.3e-11;
    fl_v.damping = 0.02;
    fl_v.uniaxial_anisotropy = None;
    fl_v.anisotropy_axis = None;
    ir_bias.materials = vec![rl_v.clone(), fl_v.clone()];
    ir_bias.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [0.0, 1.0, 0.0],
    });
    ir_bias.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::PresetTexture {
        preset_kind: "vortex".to_string(),
        preset_version: 2,
        preset_params: BTreeMap::from([
            ("circulation".to_string(), serde_json::json!(1)),
            ("core_polarity".to_string(), serde_json::json!(1)),
            ("core_radius".to_string(), serde_json::json!(25.0e-9)),
            ("plane".to_string(), serde_json::json!("xy")),
        ]),
        mapping: TextureMappingIR::default(),
        texture_transform: TextureTransform3DIR::default(),
    });
    ir_bias.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.0, 0.004, 0.0],
        },
    ];
    let circ_bias = ExternalCircuitIR {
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
    };
    attach_tunnel_transport_and_circuit(&mut ir_bias, Some(circ_bias), 1.0e-9, false, false, true, 0.0);
    attach_fem_double_hints(&mut ir_bias, 30.0e-9, None);
    ir_bias.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(2.0e-13),
    );
    ir_bias.study = StudyIR::BiasCurrentSweep {
        schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
        currents_a: vec![0.0, 2.0e-5],
        transient_discard_s: 1.0e-12,
        window_duration_s: 6.0e-12,
        circuit_id: Some("circ_bias".to_string()),
        record_psd: true,
        record_vortex_core: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    attach_vortex_disk_split_two_layer_v3_mesh(&mut ir_bias, radius_m, inner_r_m, l1, l2, &rl_v, &fl_v);

    let d_bias_cpu = TempDirGuard::new("bias-cpu");
    let rb_cpu = run_problem(&with_runtime_device(ir_bias.clone(), "cpu"), 0.0, d_bias_cpu.path()).unwrap();
    assert_eq!(rb_cpu.status, RunStatus::Completed);

    // 3. RfFrequencySweep (SeriesRectenna + lockin + spatial FFT snapshots)
    let half_w = 10.0e-9;
    let (mut ir_rf, rl_r, fl_r) = base_fem_two_layer_ir(half_w, 2.0e-9, 2.0e-9);
    let circ_rf = ExternalCircuitIR {
        id: "circ_rect".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::SeriesRectenna,
        tunnel_barrier_id: "mgo".to_string(),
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
        rf_power_dbm: Some(-15.0),
        rf_frequency_hz: Some(5.0e9),
        rf_phase_rad: 0.25,
        field_line_drive: Some(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": 200.0e-9,
            "height_m": 100.0e-9,
            "direction": [1.0, 0.0, 0.0]
        })),
        enabled: true,
    };
    attach_tunnel_transport_and_circuit(&mut ir_rf, Some(circ_rf), 1.0e-9, true, true, true, 0.0);
    ir_rf.tunnel_barriers[0].ra_p = Some(1.5e-12);
    ir_rf.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(2.0e-13),
    );
    let freqs = vec![5.0e9, 10.0e9];
    ir_rf.study = StudyIR::RfFrequencySweep {
        schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
        frequencies_hz: freqs.clone(),
        rf_power_dbm: RfPowerSpecIR::Scalar(-15.0),
        circuit_id: Some("circ_rect".to_string()),
        field_vector_t: Some([0.0, 0.01, 0.0]),
        field_schedule_t: None,
        dc_bias_current: 0.0,
        transient_cycles: 1,
        average_cycles: 1,
        lockin_demodulation: true,
        record_spatial_fft_snapshots: true,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    };
    attach_split_two_layer_prism_v3_mesh(&mut ir_rf, half_w, 2.0e-9, 2.0e-9, &rl_r, &fl_r);

    let d_rf_cpu = TempDirGuard::new("rf-cpu");
    let rr_cpu = run_problem(&with_runtime_device(ir_rf.clone(), "cpu"), 0.0, d_rf_cpu.path()).unwrap();
    assert_eq!(rr_cpu.status, RunStatus::Completed);

    // Run all GPU sweep phases after all CPU phases complete in this process.
    for (tag, mode, ir, d_cpu) in iv_cpu_runs {
        let d_gpu = TempDirGuard::new(&format!("{tag}-gpu"));
        let r_gpu = run_problem(&with_runtime_device(ir, "cuda"), 0.0, d_gpu.path()).unwrap();
        assert_eq!(r_gpu.status, RunStatus::Completed);

        let pts_cpu: Vec<IvSweepPoint> = serde_json::from_str(
            &fs::read_to_string(d_cpu.path().join("iv_sweep_points.json")).unwrap(),
        )
        .unwrap();
        let pts_gpu: Vec<IvSweepPoint> = serde_json::from_str(
            &fs::read_to_string(d_gpu.path().join("iv_sweep_points.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(pts_cpu.len(), pts_gpu.len());
        for (i, (pc, pg)) in pts_cpu.iter().zip(pts_gpu.iter()).enumerate() {
            assert_eq!(pg.status, pc.status, "{tag}[{i}] status");
            assert_eq!(pg.diagnostic_code, pc.diagnostic_code, "{tag}[{i}] diag");
            assert_scalar_close(&format!("{tag}[{i}] current"), pg.mtj_current_a, pc.mtj_current_a, 1.0e-5, 1.0e-12);
            assert_scalar_close(&format!("{tag}[{i}] voltage"), pg.mtj_voltage_v, pc.mtj_voltage_v, 1.0e-5, 1.0e-12);
            assert_scalar_close(&format!("{tag}[{i}] R"), pg.mtj_resistance_ohm, pc.mtj_resistance_ohm, 1.0e-5, 1.0e-9);
        }
        if matches!(mode, IvSweepModeIR::Voltage) {
            let man_gpu: MtjSweepManifestV1 = serde_json::from_str(
                &fs::read_to_string(d_gpu.path().join("mtj_sweep_manifest.v1.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(man_gpu.status, "stopped_breakdown_guardrail");
            assert_eq!(man_gpu.diagnostic_code.as_deref(), Some(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED));
        }
        assert!(d_gpu.path().join("iv_sweep.zarr/observables/mtj_current_a/.zarray").is_file());
        assert_sweep_manifest_gpu(tag, d_gpu.path());
    }

    let d_bias_gpu = TempDirGuard::new("bias-gpu");
    let rb_gpu = run_problem(&with_runtime_device(ir_bias, "cuda"), 0.0, d_bias_gpu.path()).unwrap();
    assert_eq!(rb_gpu.status, RunStatus::Completed);

    let pb_cpu: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_bias_cpu.path().join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pb_gpu: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_bias_gpu.path().join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    for (i, (pc, pg)) in pb_cpu.iter().zip(pb_gpu.iter()).enumerate() {
        assert_eq!(pg.vortex_core_polarity, pc.vortex_core_polarity);
        assert_eq!(pg.vortex_core_chirality, pc.vortex_core_chirality);
        assert_scalar_close(&format!("bias[{i}] v_mtj_mean_v"), pg.v_mtj_mean_v, pc.v_mtj_mean_v, 1.0e-5, 1.0e-12);
        assert_scalar_close(&format!("bias[{i}] v_rms_v"), pg.v_rms_v, pc.v_rms_v, 1.0e-4, 1.0e-12);
        assert_scalar_close(&format!("bias[{i}] core_radius"), pg.vortex_core_radius_m.unwrap(), pc.vortex_core_radius_m.unwrap(), 1.0e-4, 1.0e-12);
    }
    assert!(d_bias_gpu.path().join("bias_current_sweep.zarr/psd/pt_1/psd_v2_per_hz/.zarray").is_file());
    assert_sweep_manifest_gpu("bias", d_bias_gpu.path());

    let d_rf_gpu = TempDirGuard::new("rf-gpu");
    let rr_gpu = run_problem(&with_runtime_device(ir_rf, "cuda"), 0.0, d_rf_gpu.path()).unwrap();
    assert_eq!(rr_gpu.status, RunStatus::Completed);

    let pr_cpu: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_rf_cpu.path().join("spin_diode_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pr_gpu: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_rf_gpu.path().join("spin_diode_sweep_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pr_gpu.len(), freqs.len());
    for (i, (pc, pg)) in pr_cpu.iter().zip(pr_gpu.iter()).enumerate() {
        assert_scalar_close(&format!("rf[{i}] lockin_weight_s"), pg.lockin_weight_s, pc.lockin_weight_s, 1.0e-12, 1.0e-24);
        assert_scalar_close(&format!("rf[{i}] R"), pg.mtj_resistance_ohm, pc.mtj_resistance_ohm, 1.0e-5, 1.0e-9);
        assert_scalar_close(&format!("rf[{i}] V_rec"), pg.spin_diode_rectified_voltage_v, pc.spin_diode_rectified_voltage_v, 1.0e-5, 1.0e-12);
    }
    assert!(d_rf_gpu.path().join("spin_diode_sweep.zarr/snapshots/pt_0/m/.zarray").is_file());
    assert!(d_rf_gpu.path().join("spin_diode_sweep.zarr/observables/spin_diode_rectified_voltage_v/.zarray").is_file());
    assert_sweep_manifest_gpu("rf", d_rf_gpu.path());
        },
    );
}

#[test]
fn fem_gpu_mtj_fail_closed_and_auto_provenance_contracts() {
    run_isolated_fem_gpu_test(
        "fem_gpu_mtj_fail_closed_and_auto_provenance_contracts",
        || {

    let half_w = 5.0e-9;
    let l1 = 2.0e-9;
    let l2 = 2.0e-9;
    let (mut base, rl_mat, fl_mat) = base_fem_two_layer_ir(half_w, l1, l2);
    attach_tunnel_transport_and_circuit(&mut base, None, 1.0e-9, false, false, true, 0.0);
    base.problem_meta.runtime_metadata.insert(
        "mtj_terminal_potentials_v".to_string(),
        serde_json::json!({"minus_v": 0.25, "plus_v": 0.0}),
    );
    base.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
            fixed_timestep: Some(5.0e-15),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 5.0e-15,
            }],
        },
        mechanics: None,
    };
    attach_split_two_layer_prism_v3_mesh(&mut base, half_w, l1, l2, &rl_mat, &fl_mat);

    // 1. Forced GPU + Single precision fails closed
    let mut fp32 = with_runtime_device(base.clone(), "cuda");
    fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err_fp32 = plan(&fp32).expect_err("forced GPU FP32 MTJ must fail closed");
    assert!(
        err_fp32
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err_fp32.reasons
    );

    // 2. Forced GPU + fixed-step thermal noise > 0 K plans legally (M3.3a);
    // forced GPU + adaptive rk45 thermal noise fails closed without CPU fallback.
    let mut therm_fixed = with_runtime_device(base.clone(), "cuda");
    therm_fixed.temperature = Some(300.0);
    let therm_plan = plan(&therm_fixed).expect("forced GPU fixed-step thermal MTJ must plan");
    assert!(matches!(therm_plan.backend_plan, fullmag_ir::BackendPlanIR::Fem(_)));

    let mut therm_adaptive = with_runtime_device(base.clone(), "cuda");
    therm_adaptive.temperature = Some(300.0);
    if let StudyIR::TimeEvolution {
        dynamics:
            DynamicsIR::Llg {
                integrator,
                fixed_timestep,
                adaptive_timestep,
                ..
            },
        ..
    } = &mut therm_adaptive.study
    {
        *integrator = "rk45".to_string();
        *fixed_timestep = None;
        *adaptive_timestep = Some(fullmag_ir::AdaptiveTimeStepIR {
            tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::Advanced,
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
    let err_therm = plan(&therm_adaptive).expect_err("forced GPU adaptive thermal MTJ must fail closed");
    assert!(
        err_therm
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err_therm.reasons
    );

    // 3. Forced GPU + abm3 fails closed
    let mut abm3 = with_runtime_device(base.clone(), "cuda");
    if let StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg { integrator, .. },
        ..
    } = &mut abm3.study
    {
        *integrator = "abm3".to_string();
    }
    let err_abm3 = plan(&abm3).expect_err("forced GPU abm3 MTJ must fail closed");
    assert!(
        err_abm3
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err_abm3.reasons
    );

    // 4. Forced GPU + unresolved SolvedAntennaDrive fails closed (M3.1 admits
    // valid solved antenna drives on FEM GPU and rejects missing drive_id).
    let mut ant = with_runtime_device(base.clone(), "cuda");
    ant.external_circuits.push(ExternalCircuitIR {
        id: "circ_ant".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::TwoTerminalWithFieldLine,
        tunnel_barrier_id: "mgo".to_string(),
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
        dc_bias_current: 0.0,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: Some(serde_json::json!({ "drive_id": "ant1" })),
        enabled: true,
    });
    let err_ant = plan(&ant).expect_err("forced GPU unresolved SolvedAntennaDrive must fail closed");
    assert!(
        err_ant
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)
                && r.contains("missing solved_antenna_drive 'ant1'")),
        "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH} missing drive_id, got {:?}",
        err_ant.reasons
    );
    assert!(
        err_ant
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err_ant.reasons
    );

    // 5. device == "auto" runs cleanly and preserves requested "auto" in provenance
    let auto_ir = with_runtime_device(base, "auto");
    let d_auto = TempDirGuard::new("auto-prov");
    let res_auto = run_problem(&auto_ir, 1.0e-14, d_auto.path()).expect("FEM auto MTJ must run");
    assert_eq!(res_auto.status, RunStatus::Completed);
    let prov = read_metadata_provenance(d_auto.path());
    assert_eq!(
        prov["execution_resolution"]["authored_request"]["device"],
        "auto",
        "auto authored_request device must be preserved in provenance: {prov}"
    );
    assert_eq!(
        prov["execution_resolution"]["effective_request"]["device"],
        "auto",
        "auto effective_request device must be preserved in provenance: {prov}"
    );
    assert_eq!(
        prov["fem_crossover_decision"]["requested"],
        "auto",
        "fem_crossover_decision.requested must preserve auto: {prov}"
    );
        },
    );
}

#[derive(serde::Serialize, serde::Deserialize)]
struct TaperedConeB4CaseSummary {
    tag: String,
    final_magnetization: Vec<[f64; 3]>,
    mtj_resistance_ohm: f64,
    spin_diode_in_phase_v: f64,
    spin_diode_quadrature_v: f64,
    spin_diode_rectified_voltage_v: f64,
}

#[test]
fn fem_gpu_tapered_cone_vortex_b4_chirality_and_rectenna_parity() {
    let r_bot = 40.0e-9;
    let r_mid = 38.0e-9;
    let r_top = 34.0e-9;
    let inner_frac = 0.5;
    let l1 = 4.0e-9;
    let l2 = 12.0e-9;
    let freq_hz = 5.0e9;

    let build_cone_b4 = |circulation: i64, hy_t: f64| -> ProblemIR {
        let (mut ir, mut rl_mat, mut fl_mat) = base_fem_two_layer_ir(r_bot, l1, l2);
        ir.geometry = GeometryIR {
            entries: vec![
                GeometryEntryIR::Translate {
                    name: "rl".to_string(),
                    base: Box::new(GeometryEntryIR::Cone {
                        name: "rl_cone".to_string(),
                        radius_bottom: r_bot,
                        radius_top: r_mid,
                        height: l1,
                        axis: [0.0, 0.0, 1.0],
                    }),
                    by: [0.0, 0.0, 0.5 * l1],
                },
                GeometryEntryIR::Translate {
                    name: "fl".to_string(),
                    base: Box::new(GeometryEntryIR::Cone {
                        name: "fl_cone".to_string(),
                        radius_bottom: r_mid,
                        radius_top: r_top,
                        height: l2,
                        axis: [0.0, 0.0, 1.0],
                    }),
                    by: [0.0, 0.0, l1 + 0.5 * l2],
                },
            ],
        };
        rl_mat.saturation_magnetisation = 1.0e6;
        rl_mat.exchange_stiffness = 1.8e-11;
        rl_mat.damping = 0.05;
        rl_mat.uniaxial_anisotropy = Some(5.0e5);
        rl_mat.anisotropy_axis = Some([0.0, 1.0, 0.0]);
        fl_mat.saturation_magnetisation = 550.0e3;
        fl_mat.exchange_stiffness = 1.3e-11;
        fl_mat.damping = 0.02;
        fl_mat.uniaxial_anisotropy = None;
        fl_mat.anisotropy_axis = None;
        ir.materials = vec![rl_mat.clone(), fl_mat.clone()];
        ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: [0.0, 1.0, 0.0],
        });
        ir.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::PresetTexture {
            preset_kind: "vortex".to_string(),
            preset_version: 2,
            preset_params: BTreeMap::from([
                ("circulation".to_string(), serde_json::json!(circulation)),
                ("core_polarity".to_string(), serde_json::json!(1)),
                ("core_radius".to_string(), serde_json::json!(12.0e-9)),
                ("plane".to_string(), serde_json::json!("xy")),
            ]),
            mapping: TextureMappingIR::default(),
            texture_transform: TextureTransform3DIR::default(),
        });
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman { b: [0.0, hy_t, 0.0] },
        ];
        let circ = ExternalCircuitIR {
            id: "circ_cone_b4".to_string(),
            schema_version: "mtj_external_circuit.v1".to_string(),
            topology: ExternalCircuitTopologyIR::SeriesRectenna,
            tunnel_barrier_id: "mgo".to_string(),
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
            rf_power_dbm: Some(-15.0),
            rf_frequency_hz: Some(freq_hz),
            rf_phase_rad: 0.25,
            field_line_drive: Some(serde_json::json!({
                "kind": "analytic_strip",
                "width_m": 200.0e-9,
                "height_m": 100.0e-9,
                "direction": [1.0, 0.0, 0.0]
            })),
            enabled: true,
        };
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), 1.0e-9, true, true, true, 0.0);
        ir.tunnel_barriers[0].ra_p = Some(1.5e-12);
        attach_fem_double_hints(&mut ir, 20.0e-9, None);
        ir.problem_meta.runtime_metadata.insert(
            "mtj_sweep_dt_s".to_string(),
            serde_json::json!(2.0e-13),
        );
        ir.study = StudyIR::RfFrequencySweep {
            schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
            frequencies_hz: vec![freq_hz],
            rf_power_dbm: RfPowerSpecIR::Scalar(-15.0),
            circuit_id: Some("circ_cone_b4".to_string()),
            field_vector_t: Some([0.0, hy_t, 0.0]),
            field_schedule_t: None,
            dc_bias_current: 0.0,
            transient_cycles: 1,
            average_cycles: 1,
            lockin_demodulation: true,
            record_spatial_fft_snapshots: false,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        attach_tapered_cone_vortex_split_two_layer_v3_mesh(
            &mut ir,
            r_bot,
            r_mid,
            r_top,
            inner_frac,
            l1,
            l2,
            &rl_mat,
            &fl_mat,
        );
        ir
    };

    let b4_cases = [
        ("hy0-cpos", 1i64, 0.0_f64),
        ("hy0-cneg", -1i64, 0.0_f64),
        ("hy15-cpos", 1i64, 0.015_f64),
        ("hy15-cneg", -1i64, 0.015_f64),
    ];

    const B4_PHASE_ENV: &str = "FULLMAG_M22E_B4_PHASE";
    const B4_ROOT_ENV: &str = "FULLMAG_M22E_B4_ROOT";
    match std::env::var(B4_PHASE_ENV).ok().as_deref() {
        Some("cpu") => {
            let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
            if !is_native_fem_cpu_available() {
                assert!(!require_cuda, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM CPU backend is unavailable");
                return;
            }
            let root = PathBuf::from(std::env::var(B4_ROOT_ENV).expect("FULLMAG_M22E_B4_ROOT set"));
            let mut summaries = Vec::with_capacity(b4_cases.len());
            for (tag, circ_sign, hy_t) in b4_cases {
                let ir_cpu = with_runtime_device(build_cone_b4(circ_sign, hy_t), "cpu");
                plan(&ir_cpu).expect("tapered cone B4 FEM CPU plan must succeed");
                let d_cpu = root.join(format!("{tag}-cpu"));
                fs::create_dir_all(&d_cpu).expect("create b4 cpu dir");
                let r_cpu = run_problem(&ir_cpu, 0.0, &d_cpu)
                    .unwrap_or_else(|e| panic!("{tag}: FEM CPU B4 failed: {}", e.message));
                assert_eq!(r_cpu.status, RunStatus::Completed);
                let pts: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
                    &fs::read_to_string(d_cpu.join("spin_diode_sweep_points.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(pts.len(), 1);
                let pt = &pts[0];
                summaries.push(TaperedConeB4CaseSummary {
                    tag: tag.to_string(),
                    final_magnetization: r_cpu.final_magnetization,
                    mtj_resistance_ohm: pt.mtj_resistance_ohm,
                    spin_diode_in_phase_v: pt.spin_diode_in_phase_v,
                    spin_diode_quadrature_v: pt.spin_diode_quadrature_v,
                    spin_diode_rectified_voltage_v: pt.spin_diode_rectified_voltage_v,
                });
            }
            fs::write(
                root.join("b4-cpu-summaries.json"),
                serde_json::to_string(&summaries).unwrap(),
            )
            .unwrap();
        }
        Some("gpu") => {
            let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
            if !is_native_fem_gpu_available() {
                assert!(!require_cuda, "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM GPU backend is unavailable");
                return;
            }
            let root = PathBuf::from(std::env::var(B4_ROOT_ENV).expect("FULLMAG_M22E_B4_ROOT set"));
            let cpu_summaries: Vec<TaperedConeB4CaseSummary> = serde_json::from_str(
                &fs::read_to_string(root.join("b4-cpu-summaries.json")).unwrap(),
            )
            .unwrap();

            let mut cpu_vrec = BTreeMap::new();
            let mut gpu_vrec = BTreeMap::new();
            for ((tag, circ_sign, hy_t), sc) in b4_cases.iter().zip(cpu_summaries.iter()) {
                assert_eq!(sc.tag, *tag);
                let ir_gpu = with_runtime_device(build_cone_b4(*circ_sign, *hy_t), "cuda");
                plan(&ir_gpu).expect("tapered cone B4 FEM GPU plan must succeed");
                let d_gpu = root.join(format!("{tag}-gpu"));
                fs::create_dir_all(&d_gpu).expect("create b4 gpu dir");
                let r_gpu = run_problem(&ir_gpu, 0.0, &d_gpu)
                    .unwrap_or_else(|e| panic!("{tag}: FEM GPU B4 failed: {}", e.message));
                assert_eq!(r_gpu.status, RunStatus::Completed);
                assert_mag_close(&format!("{tag} m_final"), &r_gpu.final_magnetization, &sc.final_magnetization, 1.0e-6);

                let pts_gpu: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
                    &fs::read_to_string(d_gpu.join("spin_diode_sweep_points.json")).unwrap(),
                )
                .unwrap();
                assert_eq!(pts_gpu.len(), 1);
                let pg = &pts_gpu[0];
                assert_scalar_close(&format!("{tag} R_mtj"), pg.mtj_resistance_ohm, sc.mtj_resistance_ohm, 1.0e-4, 1.0e-12);
                assert_scalar_close(&format!("{tag} V_in_phase"), pg.spin_diode_in_phase_v, sc.spin_diode_in_phase_v, 1.0e-4, 1.0e-12);
                assert_scalar_close(&format!("{tag} V_quad"), pg.spin_diode_quadrature_v, sc.spin_diode_quadrature_v, 1.0e-4, 1.0e-12);
                assert_scalar_close(
                    &format!("{tag} V_rec"),
                    pg.spin_diode_rectified_voltage_v,
                    sc.spin_diode_rectified_voltage_v,
                    1.0e-4,
                    1.0e-12,
                );

                let man: MtjSweepManifestV1 = serde_json::from_str(
                    &fs::read_to_string(d_gpu.join("mtj_sweep_manifest.v1.json")).unwrap(),
                )
                .unwrap();
                assert_strict_fem_gpu_provenance_json(
                    &format!("{tag}-manifest"),
                    &serde_json::to_value(&man.execution_provenance).unwrap(),
                );
                assert_strict_fem_gpu_provenance_json(
                    &format!("{tag}-metadata"),
                    &read_metadata_provenance(&d_gpu),
                );
                cpu_vrec.insert(*tag, sc.spin_diode_rectified_voltage_v);
                gpu_vrec.insert(*tag, pg.spin_diode_rectified_voltage_v);
            }

            let dv_chir_0_cpu = (cpu_vrec["hy0-cpos"] - cpu_vrec["hy0-cneg"]).abs();
            let dv_chir_0_gpu = (gpu_vrec["hy0-cpos"] - gpu_vrec["hy0-cneg"]).abs();
            let dv_chir_15_cpu = (cpu_vrec["hy15-cpos"] - cpu_vrec["hy15-cneg"]).abs();
            let dv_chir_15_gpu = (gpu_vrec["hy15-cpos"] - gpu_vrec["hy15-cneg"]).abs();
            eprintln!(
                "[B4 tapered-cone chirality] |dV_chir(0)| CPU={dv_chir_0_cpu:.3e} V GPU={dv_chir_0_gpu:.3e} V; |dV_chir(15mT)| CPU={dv_chir_15_cpu:.3e} V GPU={dv_chir_15_gpu:.3e} V"
            );
            assert!(
                dv_chir_15_gpu > 1.0e-9 && dv_chir_15_cpu > 1.0e-9,
                "expected nonzero B4 chirality splitting at Hy=15mT, got CPU={dv_chir_15_cpu:.3e} GPU={dv_chir_15_gpu:.3e}"
            );
            assert!(
                dv_chir_15_gpu > dv_chir_0_gpu && dv_chir_15_cpu > dv_chir_0_cpu,
                "expected |dV_chir(15mT)| > |dV_chir(0)|, got 0mT=(cpu={dv_chir_0_cpu:.3e}, gpu={dv_chir_0_gpu:.3e}) vs 15mT=(cpu={dv_chir_15_cpu:.3e}, gpu={dv_chir_15_gpu:.3e})"
            );
            assert_scalar_close("B4 dV_chir(15mT)", dv_chir_15_gpu, dv_chir_15_cpu, 1.0e-4, 1.0e-12);
        }
        other => {
            if let Some(unexpected) = other {
                panic!("unexpected {B4_PHASE_ENV}={unexpected}");
            }
            let _guard = FEM_GPU_TEST_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let root = TempDirGuard::new("tapered-cone-b4");
            let exe = std::env::current_exe().expect("resolve test executable path");
            let test_name = "fem_gpu_tapered_cone_vortex_b4_chirality_and_rectenna_parity";
            for phase in ["cpu", "gpu"] {
                let output = std::process::Command::new(&exe)
                    .args(["--exact", test_name, "--nocapture"])
                    .env(B4_PHASE_ENV, phase)
                    .env(B4_ROOT_ENV, root.path())
                    .output()
                    .unwrap_or_else(|e| panic!("spawn {phase} child for {test_name}: {e}"));
                if !output.stderr.is_empty() {
                    eprint!("{}", String::from_utf8_lossy(&output.stderr));
                }
                assert!(
                    output.status.success(),
                    "isolated {phase} child '{test_name}' failed (status={}):\nstdout:\n{}\nstderr:\n{}",
                    output.status,
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr),
                );
            }
        }
    }
}
