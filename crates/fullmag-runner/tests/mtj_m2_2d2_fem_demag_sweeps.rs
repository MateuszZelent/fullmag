#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::mtj::{
    ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED, ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN,
    ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE,
};
use fullmag_plan::plan;
use fullmag_runner::hysteresis::{HysteresisMetrics, HysteresisPoint};
use fullmag_runner::mtj_sweeps::{
    BiasCurrentSweepPoint, IvSweepPoint, MtjSweepManifestV1, SpinDiodeSweepPoint,
};
use fullmag_runner::{is_native_fem_cpu_available, run_problem, RunResult, RunStatus};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m22d2-{tag}-{}-{seq}",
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

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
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

/// Build an exact 2-layer split-interface (or conformal) shared-airbox mesh from
/// `SplitAirboxFixture::build` geometry, avoiding nonmagnetic prisms so v3 certificate
/// proves 100% conformity with `TransitionAir` (`Pyramid5`) and `FarAir` (`Tet4`).
fn attach_split_two_layer_prism_airbox_v3_mesh(
    ir: &mut ProblemIR,
    half_w: f64,
    l1: f64,
    l2: f64,
    d_air: f64,
    rl_mat: &MaterialIR,
    fl_mat: &MaterialIR,
    split_midplane: bool,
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
    if split_midplane {
        for c in 0..4 {
            fl_bot_split[c] = push_node(in_xy[c][0], in_xy[c][1], z_levels[2]);
            tie_pairs.push([shared_z[2][c], fl_bot_split[c]]);
        }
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

    // Inner magnetic slabs (s=1 RL, s=2 FL) use Prism6; air slabs (s=0, s=3) use conforming Tet4.
    let inner_bot = [
        shared_z[0],
        shared_z[1],
        if split_midplane { fl_bot_split } else { shared_z[2] },
        shared_z[3],
    ];
    let inner_top = [shared_z[1], shared_z[2], shared_z[3], shared_z[4]];

    for s in 0..4 {
        let lo = inner_bot[s];
        let hi = inner_top[s];
        if s == 1 || s == 2 {
            let mk = if split_midplane {
                if s == 1 { 1 } else { 2 }
            } else {
                1
            };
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
            // Split each prism into 3 conformal tet4 with matching quad face diagonals (a0->c2, b1->d3):
            // Prism (lo0, lo1, lo2, hi0, hi1, hi2) with cap diagonal (0, 2) and lateral diagonals
            // (0,1)-(hi1), (1,2)-(hi2), (0,2)-(hi2):
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[1], lo[2], hi[2]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[1], hi[2], hi[1]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], hi[1], hi[2], hi[0]);
            // Prism (lo0, lo2, lo3, hi0, hi2, hi3):
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[2], lo[3], hi[2]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], lo[3], hi[2], hi[3]);
            add_pos_tet(&nodes, &mut add_cell, lo[0], hi[3], hi[2], hi[0]);
        }
    }

    // Track TransitionAir <-> FarAir shared tri3 interface faces cleanly via map.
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
                assert!(
                    tet_det3(&nodes, aq, bq, cq, cp) > 0.0 && tet_det3(&nodes, aq, cq, dq, cp) > 0.0
                );
                add_cell(
                    FemCellTypeIR::Pyramid5,
                    &[aq, bq, cq, dq, cp],
                    0,
                    FemCellMeshPartIR::TransitionAir,
                );
            } else if e < 2 {
                // Prism side face diagonal matches inner slab (e=0 uses (0,1)->hi[1]=cq, e=1 uses (1,2)->hi[2]=cq => (aq, cq))
                add_pos_tet(&nodes, &mut add_cell, aq, bq, cq, cp);
                add_pos_tet(&nodes, &mut add_cell, aq, cq, dq, cp);
            } else {
                // Prism2 lateral faces (e=2 and e=3) both use inner diagonal (bq, dq)
                // so collar tets match the inner air Tet4 decomposition conformally.
                add_pos_tet(&nodes, &mut add_cell, aq, bq, dq, cp);
                add_pos_tet(&nodes, &mut add_cell, bq, cq, dq, cp);
            }

            add_pos_tet(&nodes, &mut add_cell, aq, bp, bq, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, ap, bp, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, dq, dp, cp);
            add_pos_tet(&nodes, &mut add_cell, aq, dp, ap, cp);

            add_facet(
                FemFacetTypeIR::Tri3,
                FemFacetRoleIR::Exterior,
                &[ap, cp, bp],
                outer_marker,
            );
            add_facet(
                FemFacetTypeIR::Tri3,
                FemFacetRoleIR::Exterior,
                &[ap, dp, cp],
                outer_marker,
            );

            if s == 1 || s == 2 {
                if !split_midplane || s == 1 {
                    add_facet(
                        FemFacetTypeIR::Quad4,
                        FemFacetRoleIR::MaterialInterface,
                        &[aq, bq, cq, dq],
                        interface_marker,
                    );
                } else {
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
            }
            if s == 0 {
                add_facet(
                    FemFacetTypeIR::Tri3,
                    FemFacetRoleIR::Exterior,
                    &[aq, bp, bq],
                    outer_marker,
                );
                add_facet(
                    FemFacetTypeIR::Tri3,
                    FemFacetRoleIR::Exterior,
                    &[aq, ap, bp],
                    outer_marker,
                );
            }
            if s == 3 {
                add_facet(
                    FemFacetTypeIR::Tri3,
                    FemFacetRoleIR::Exterior,
                    &[dq, cp, dp],
                    outer_marker,
                );
                add_facet(
                    FemFacetTypeIR::Tri3,
                    FemFacetRoleIR::Exterior,
                    &[dq, cq, cp],
                    outer_marker,
                );
            }
        }
    }

    // Bottom cap of inner air (z = -d_air) and top cap (z = l1 + l2 + d_air)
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

    // Inner magnetic-to-air z=0 (RL bottom) and z=l1+l2 (FL top) interface facets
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

    let (ord_minus_0, ord_minus_1, ord_plus_0, ord_plus_1) = if split_midplane {
        let m0 = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &[shared_z[2][0], shared_z[2][1], shared_z[2][2]],
            102,
        );
        let m1 = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &[shared_z[2][0], shared_z[2][2], shared_z[2][3]],
            102,
        );
        let p0 = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &[fl_bot_split[0], fl_bot_split[1], fl_bot_split[2]],
            103,
        );
        let p1 = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &[fl_bot_split[0], fl_bot_split[2], fl_bot_split[3]],
            103,
        );
        (m0, m1, p0, p1)
    } else {
        // Single-body conformal stack has no midplane material interface facet at z = l1.
        (0, 0, 0, 0)
    };

    let cell_count = cell_types.len();
    let facet_count = facet_types.len();
    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: if split_midplane {
            "fem-m22d2-split-airbox".to_string()
        } else {
            "fem-m22d2-conformal-airbox".to_string()
        },
        nodes: nodes.clone(),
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

    // Count shared TransitionAir <-> FarAir tri3 faces using sorted node keys.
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
    let (
        magnetic_regions,
        body_separation_pairs,
        interface_markers,
        body_material_fields,
        region_markers,
        authored_count,
    ) = if split_midplane {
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
        (
            vec![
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
            vec![BodyPairContactV3IR {
                body_a: "fl".to_string(),
                body_b: "rl".to_string(),
                contact_state: "touching_split_interface".to_string(),
                min_gap_m: 0.0,
                shared_node_count: 0,
                spacer_id: None,
                interface_marker_name: Some("Gamma_MgO".to_string()),
            }],
            vec![gamma_mgo],
            vec![
                make_body_material_field("rl", &nod_rl, &eod_rl, 1, rl_mat, &topo),
                make_body_material_field("fl", &nod_fl, &eod_fl, 2, fl_mat, &topo),
            ],
            vec![
                FemDomainRegionMarkerIR {
                    geometry_name: "rl".to_string(),
                    marker: 1,
                },
                FemDomainRegionMarkerIR {
                    geometry_name: "fl".to_string(),
                    marker: 2,
                },
            ],
            2u32,
        )
    } else {
        let nod_stack = mixed_v3_node_order_digest(&stats.per_marker_nodes[&1]);
        let eod_stack = mixed_v3_element_order_digest(&stats.per_marker_elems[&1]);
        (
            vec![MagneticRegionV3IR {
                object_id: "stack".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: stats.per_marker_families[&1].clone(),
                node_count: stats.per_marker_nodes[&1].len() as u64,
                element_count: stats.per_marker_elems[&1].len() as u64,
                volume_m3: stats.per_marker_vols[&1],
                node_order_digest: nod_stack.clone(),
                element_order_digest: eod_stack.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: 2,
                    realized_layer_count: 2,
                    magnetic_plane_coordinates_m: vec![0.0, l1, l1 + l2],
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_stack.clone(),
                }),
            }],
            Vec::new(),
            Vec::new(),
            vec![make_body_material_field(
                "stack",
                &nod_stack,
                &eod_stack,
                1,
                rl_mat,
                &topo,
            )],
            vec![FemDomainRegionMarkerIR {
                geometry_name: "stack".to_string(),
                marker: 1,
            }],
            1u32,
        )
    };
    let _ = fl_mat;

    let tie_digest = if tie_pairs.is_empty() {
        None
    } else {
        Some(mixed_v3_scalar_tie_pairs_digest(&tie_pairs))
    };

    let (mag_min, mag_max) = if split_midplane {
        (
            [
                stats.per_marker_bounds[&1].0[0].min(stats.per_marker_bounds[&2].0[0]),
                stats.per_marker_bounds[&1].0[1].min(stats.per_marker_bounds[&2].0[1]),
                stats.per_marker_bounds[&1].0[2].min(stats.per_marker_bounds[&2].0[2]),
            ],
            [
                stats.per_marker_bounds[&1].1[0].max(stats.per_marker_bounds[&2].1[0]),
                stats.per_marker_bounds[&1].1[1].max(stats.per_marker_bounds[&2].1[1]),
                stats.per_marker_bounds[&1].1[2].max(stats.per_marker_bounds[&2].1[2]),
            ],
        )
    } else {
        stats.per_marker_bounds[&1]
    };

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions,
        spacer_regions: Vec::new(),
        body_separation_pairs,
        interface_markers,
        body_material_fields,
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
        interface_marker: interface_marker,
        outer_boundary_marker: outer_marker,
        magnetic_bounds_min_m: mag_min,
        magnetic_bounds_max_m: mag_max,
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
        .expect("M2.2d2 shared-airbox v3 certificate must validate");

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
                authored_regions_count: Some(authored_count),
                realized_regions_count: Some(authored_count),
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
        mesh_name: "fem-m22d2-split-two-layer".to_string(),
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
        .expect("M2.2d2 split prism6 v3 certificate must validate");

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

fn attach_physical_spacer_two_layer_prism_v3_mesh(
    ir: &mut ProblemIR,
    half_w: f64,
    l1: f64,
    gap: f64,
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
    let z_levels = [0.0, l1, l1 + gap, l1 + gap + l2];
    let mut nodes = Vec::with_capacity(16);
    for &z in &z_levels {
        for &[x, y] in &corners {
            nodes.push([x, y, z]);
        }
    }

    let cells = FemConnectivityIR {
        types: vec![FemCellTypeIR::Prism6; 6],
        offsets: vec![0, 6, 12, 18, 24, 30, 36],
        nodes: vec![
            0, 1, 2, 4, 5, 6,
            0, 2, 3, 4, 6, 7,
            4, 5, 6, 8, 9, 10,
            4, 6, 7, 8, 10, 11,
            8, 9, 10, 12, 13, 14,
            8, 10, 11, 12, 14, 15,
        ],
        global_ordinals: vec![0, 1, 2, 3, 4, 5],
        mesh_parts: vec![
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::TransitionAir,
            FemCellMeshPartIR::TransitionAir,
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::Magnetic,
        ],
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
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
            FemFacetRoleIR::Exterior,
        ],
        offsets: vec![
            0, 3, 6, 9, 12, 15, 18, 21, 24, 28, 32, 36, 40, 44, 48, 52, 56, 60, 64, 68, 72,
        ],
        nodes: vec![
            0, 2, 1, 0, 3, 2,
            4, 5, 6, 4, 6, 7,
            8, 9, 10, 8, 10, 11,
            12, 13, 14, 12, 14, 15,
            0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7,
            4, 5, 9, 8, 5, 6, 10, 9, 6, 7, 11, 10, 7, 4, 8, 11,
            8, 9, 13, 12, 9, 10, 14, 13, 10, 11, 15, 14, 11, 8, 12, 15,
        ],
        global_ordinals: (0..20).collect(),
    };

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m22d2-physical-spacer".to_string(),
        nodes,
        cells,
        element_markers: vec![1, 1, 0, 0, 2, 2],
        facets,
        boundary_markers: vec![
            2, 2, 102, 102, 103, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
        ],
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
        pairing_kind: "matched_facet_pair".to_string(),
        facet_count: 2,
        area_m2: a0 + a1,
        max_in_plane_offset_m: gap,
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
                    magnetic_plane_coordinates_m: vec![l1 + gap, l1 + gap + l2],
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fl.clone(),
                }),
            },
        ],
        spacer_regions: vec![SpacerRegionV3IR {
            spacer_id: "mgo_spacer".to_string(),
            spacer_kind: "tunnel_barrier".to_string(),
            lower_object_id: "rl".to_string(),
            upper_object_id: "fl".to_string(),
            thickness_m: gap,
            z_bounds_m: [l1, l1 + gap],
            prism_element_count: 2,
            volume_m3: stats.air_vol,
            interface_marker_name: "Gamma_MgO".to_string(),
        }],
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fl".to_string(),
            body_b: "rl".to_string(),
            contact_state: "spacer_coupled".to_string(),
            min_gap_m: gap,
            shared_node_count: 0,
            spacer_id: Some("mgo_spacer".to_string()),
            interface_marker_name: Some("Gamma_MgO".to_string()),
        }],
        interface_markers: vec![gamma_mgo],
        body_material_fields: vec![
            make_body_material_field("rl", &nod_rl, &eod_rl, 1, rl_mat, &topo),
            make_body_material_field("fl", &nod_fl, &eod_fl, 2, fl_mat, &topo),
        ],
        scalar_potential_tie_pairs: Vec::new(),
        scalar_potential_tie_pairs_digest: None,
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
        magnetic_bounds_max_m: [half_w, half_w, l1 + gap + l2],
        airbox_bounds_min_m: [-half_w, -half_w, 0.0],
        airbox_bounds_max_m: [half_w, half_w, l1 + gap + l2],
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
        .expect("M2.2d2 physical-spacer matched_facet_pair v3 certificate must validate");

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
    let n_sec = 8usize;
    let pts_per_plane = 1 + 2 * n_sec; // 17 nodes per z-plane
    let z_levels = [0.0, l1, l1, l1 + l2];
    let mut nodes = Vec::with_capacity(4 * pts_per_plane);
    for &z in &z_levels {
        nodes.push([0.0, 0.0, z]);
        for &r in &[inner_r_m, radius_m] {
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

    for (layer_idx, (lo_off, hi_off, marker)) in [
        (0u32, pts_per_plane as u32, 1u32),
        (2 * pts_per_plane as u32, 3 * pts_per_plane as u32, 2u32),
    ]
    .into_iter()
    .enumerate()
    {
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
        let _ = layer_idx;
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

    // RL bottom cap (exterior)
    for &[a, b, c] in &tris_ccw {
        add_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[a, c, b], 2);
    }
    // RL top (Gamma_MgO minus, marker 102)
    let rl_top_off = pts_per_plane as u32;
    let fl_bot_off = 2 * pts_per_plane as u32;
    let mut gamma_pairs = Vec::with_capacity(tris_ccw.len());
    let mut area_tot = 0.0_f64;
    for &[a, b, c] in &tris_ccw {
        let m_tri = [rl_top_off + a, rl_top_off + b, rl_top_off + c];
        let ord_m = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &m_tri,
            102,
        );
        let p_tri = [fl_bot_off + a, fl_bot_off + b, fl_bot_off + c];
        let ord_p = add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            &p_tri,
            103,
        );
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
    // FL top cap (exterior)
    let fl_top_off = 3 * pts_per_plane as u32;
    for &[a, b, c] in &tris_ccw {
        add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            &[fl_top_off + a, fl_top_off + b, fl_top_off + c],
            2,
        );
    }
    // Lateral quad4 exterior walls for RL and FL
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
        mesh_name: "fem-m22d2-vortex-disk".to_string(),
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
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([radius_m, radius_m]),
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
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([radius_m, radius_m]),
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
        magnetic_bounds_min_m: stats.all_bounds.0,
        magnetic_bounds_max_m: stats.all_bounds.1,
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
        .expect("M2.2d2 vortex disk v3 certificate must validate");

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

fn attach_fdm_two_layer_hints(ir: &mut ProblemIR, full_w: f64, l1: f64, l2: f64) {
    ir.backend_policy.requested_backend = BackendTarget::Fdm;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(FdmHintsIR {
            cell: [0.5 * full_w, 0.5 * full_w, l1],
            default_cell: Some([0.5 * full_w, 0.5 * full_w, l1]),
            per_magnet: Some(BTreeMap::from([
                ("rl".to_string(), FdmGridHintsIR { cell: [0.5 * full_w, 0.5 * full_w, l1] }),
                ("fl".to_string(), FdmGridHintsIR { cell: [0.5 * full_w, 0.5 * full_w, l2] }),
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
}

fn attach_fem_double_hints(ir: &mut ProblemIR, hmax: f64) {
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(
            serde_json::from_value(serde_json::json!({"order": 1, "hmax": hmax}))
                .expect("valid FemHintsIR"),
        ),
        hybrid: None,
    });
}

fn base_two_layer_box_ir(
    half_w: f64,
    l1: f64,
    mgo_gap: f64,
    l2: f64,
    fem: bool,
    physical_spacer: bool,
) -> (ProblemIR, MaterialIR, MaterialIR) {
    let full_w = 2.0 * half_w;
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m22d2_two_layer".to_string();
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
    let z_fl_center = if fem && !physical_spacer {
        l1 + 0.5 * l2
    } else {
        l1 + mgo_gap + 0.5 * l2
    };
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
                by: [0.0, 0.0, z_fl_center],
            },
        ],
    };
    let rl_mat = MaterialIR {
        name: "CoFeB_RL".to_string(),
        saturation_magnetisation: 1.05e6,
        exchange_stiffness: 2.0e-11,
        damping: 0.25,
        uniaxial_anisotropy: Some(1.5e5),
        anisotropy_axis: Some([0.0, 1.0, 0.0]),
        ..Default::default()
    };
    let fl_mat = MaterialIR {
        name: "CoFeB_FL".to_string(),
        saturation_magnetisation: 0.90e6,
        exchange_stiffness: 1.5e-11,
        damping: 0.25,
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
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([0.1, 1.0, 0.0]),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![EnergyTermIR::Exchange];
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    let mut ir = with_runtime_device(ir, "cpu");
    if !fem {
        attach_fdm_two_layer_hints(&mut ir, full_w, l1, l2);
    } else {
        attach_fem_double_hints(&mut ir, half_w);
    }
    (ir, rl_mat, fl_mat)
}

fn attach_tunnel_transport_and_circuit(
    ir: &mut ProblemIR,
    circuit: Option<ExternalCircuitIR>,
    mgo_gap: f64,
    with_bdr: bool,
    with_oersted: bool,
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
        bdr_c1_p: if with_bdr { 0.05 } else { 0.0 },
        bdr_c2_p: if with_bdr { 0.45 } else { 0.0 },
        bdr_c1_ap: if with_bdr { -0.05 } else { 0.0 },
        bdr_c2_ap: if with_bdr { 1.10 } else { 0.0 },
        torkance_dl_a1: 1.2e-4,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 2.0e-5,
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
        conductivity_s_per_m: Some(1.0e8),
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

fn assert_scalar_close(label: &str, lhs: f64, rhs: f64, rel_tol: f64, abs_tol: f64) {
    let scale = lhs.abs().max(rhs.abs());
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= rel_tol * scale + abs_tol,
        "{label}: lhs={lhs:.12e} rhs={rhs:.12e} diff={diff:.3e} (rel_tol={rel_tol:.1e}, abs_tol={abs_tol:.1e})"
    );
}

fn read_demag_phi_zarr_step(run_dir: &std::path::Path, target_step: u64) -> Vec<f64> {
    let zarr_dir = run_dir.join("fields/demag_phi.zarr");
    let csv = fs::read_to_string(zarr_dir.join("samples.csv"))
        .unwrap_or_else(|e| panic!("read {}: {e}", zarr_dir.join("samples.csv").display()));
    let mut matched: Option<(String, usize)> = None;
    for line in csv.lines().skip(1) {
        let cols: Vec<&str> = line.split(',').collect();
        if cols.len() >= 8 && cols[1].trim().parse::<u64>().ok() == Some(target_step) {
            assert_eq!(cols[5].trim(), "<f8", "demag_phi Zarr dtype must be <f8");
            assert_eq!(cols[6].trim(), "8", "demag_phi Zarr scalar_bytes must be 8");
            let cell_count: usize = cols[7].trim().parse().expect("parse cell_count");
            matched = Some((cols[4].trim().to_string(), cell_count));
        }
    }
    let (chunk_key, cell_count) = matched.unwrap_or_else(|| {
        panic!(
            "no demag_phi Zarr sample found for step {target_step} in {}:\n{csv}",
            zarr_dir.display()
        )
    });
    let bytes = fs::read(zarr_dir.join(&chunk_key))
        .unwrap_or_else(|e| panic!("read demag_phi chunk {chunk_key}: {e}"));
    assert_eq!(
        bytes.len(),
        cell_count * 8,
        "demag_phi chunk {chunk_key} byte length mismatch (expected 1 f64 component per node)"
    );
    bytes
        .chunks_exact(8)
        .map(|chunk| f64::from_le_bytes(chunk.try_into().unwrap()))
        .collect()
}

#[test]
fn fem_m22d2_split_interface_airbox_demag_continuity_and_conformal_parity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let half_w = 4.0e-9;
    let l1 = 10.0e-9;
    let l2 = 10.0e-9;
    let d_air = 10.0e-9;
    let dt_s = 1.0e-14;
    // Stay strictly above schedules::OUTPUT_TIME_TOLERANCE (1e-18 s) so step_000001 field snapshots emit.
    let dt_iso_s = 2.0e-18;

    let m_uniform = normalize3([0.3, 0.4, 0.86]);
    for realization in [
        RequestedFemDemagIR::PoissonRobin,
        RequestedFemDemagIR::PoissonDirichlet,
    ] {
        // 1. Exact isomorphism check: identical material & uniform m on split 2-body stack vs single-body conformal stack.
        let (mut ir_split, mut rl_mat, _) = base_two_layer_box_ir(half_w, l1, 0.0, l2, true, false);
        rl_mat.uniaxial_anisotropy = None;
        rl_mat.anisotropy_axis = None;
        ir_split.materials[0].uniaxial_anisotropy = None;
        ir_split.materials[0].anisotropy_axis = None;
        ir_split.materials[1] = rl_mat.clone();
        ir_split.materials[1].name = "CoFeB_RL_copy".to_string();
        ir_split.magnets[1].material = "CoFeB_RL_copy".to_string();
        ir_split.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: m_uniform,
        });
        ir_split.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: m_uniform,
        });
        ir_split.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Demag { realization },
        ];
        ir_split.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(dt_iso_s),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![
                    OutputIR::Scalar {
                        name: "E_demag".to_string(),
                        every_seconds: dt_iso_s,
                    },
                    OutputIR::Field {
                        name: "demag_phi".to_string(),
                        every_seconds: dt_iso_s,
                    },
                ],
            },
            mechanics: None,
        };
        ir_split
            .backend_policy
            .discretization_hints
            .as_mut()
            .unwrap()
            .fem
            .as_mut()
            .unwrap()
            .demag_solver_policy = Some(FemLinearSolverPolicy {
            rtol: 1.0e-12,
            ..Default::default()
        });
        let fl_copy = ir_split.materials[1].clone();
        attach_split_two_layer_prism_airbox_v3_mesh(
            &mut ir_split,
            half_w,
            l1,
            l2,
            d_air,
            &rl_mat,
            &fl_copy,
            true,
        );

        let mut ir_conf = ir_split.clone();
        ir_conf.regions = vec![RegionIR {
            name: "stack_reg".to_string(),
            geometry: "stack".to_string(),
        }];
        ir_conf.geometry = GeometryIR {
            entries: vec![GeometryEntryIR::Translate {
                name: "stack".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "stack_box".to_string(),
                    size: [2.0 * half_w, 2.0 * half_w, l1 + l2],
                }),
                by: [0.0, 0.0, 0.5 * (l1 + l2)],
            }],
        };
        ir_conf.materials = vec![rl_mat.clone()];
        ir_conf.magnets = vec![MagnetIR {
            name: "stack".to_string(),
            object_id: Some("stack".to_string()),
            region: "stack_reg".to_string(),
            material: rl_mat.name.clone(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform { value: m_uniform }),
            absorbing_boundary: None,
        }];
        attach_split_two_layer_prism_airbox_v3_mesh(
            &mut ir_conf,
            half_w,
            l1,
            l2,
            d_air,
            &rl_mat,
            &rl_mat,
            false,
        );

        let d_split = TempDirGuard::new("airbox-split");
        let d_conf = TempDirGuard::new("airbox-conf");
        let res_split = run_problem(&ir_split, dt_iso_s, d_split.path())
            .unwrap_or_else(|e| panic!("{realization:?} split airbox failed: {}", e.message));
        let res_conf = run_problem(&ir_conf, dt_iso_s, d_conf.path())
            .unwrap_or_else(|e| panic!("{realization:?} conformal airbox failed: {}", e.message));
        assert_eq!(res_split.status, RunStatus::Completed);
        assert_eq!(res_conf.status, RunStatus::Completed);

        let e_demag_split = res_split.steps.last().unwrap().e_demag;
        let e_demag_conf = res_conf.steps.last().unwrap().e_demag;
        assert!(
            e_demag_split.is_finite() && e_demag_split > 0.0,
            "{realization:?} E_demag must be finite positive: {e_demag_split}"
        );
        assert_scalar_close(
            &format!("{realization:?} E_demag split vs conformal"),
            e_demag_split,
            e_demag_conf,
            1.0e-10,
            1.0e-30,
        );

        // Verify scalar potential continuity |phi[u] - phi[v]| < 1e-12 across tie pairs & match to conformal
        // using planned (packed) node indices, since `fullmag_plan::plan` packs magnetic nodes first and
        // remaps `scalar_potential_tie_pairs` accordingly.
        let planned_split = plan(&ir_split).expect("plan split airbox");
        let planned_conf = plan(&ir_conf).expect("plan conformal airbox");
        let fem_split = match &planned_split.backend_plan {
            BackendPlanIR::Fem(fem) => fem,
            other => panic!("expected FEM plan for split airbox, got {other:?}"),
        };
        let fem_conf = match &planned_conf.backend_plan {
            BackendPlanIR::Fem(fem) => fem,
            other => panic!("expected FEM plan for conformal airbox, got {other:?}"),
        };
        let find_conf_node = |pos: [f64; 3]| -> usize {
            fem_conf
                .mesh
                .nodes
                .iter()
                .position(|p| {
                    (p[0] - pos[0]).abs() < 1.0e-15
                        && (p[1] - pos[1]).abs() < 1.0e-15
                        && (p[2] - pos[2]).abs() < 1.0e-15
                })
                .unwrap_or_else(|| panic!("no conformal node matching {pos:?}"))
        };

        let phi_vals = read_demag_phi_zarr_step(d_split.path(), 1);
        assert_eq!(phi_vals.len(), 44);
        let phi_conf_vals = read_demag_phi_zarr_step(d_conf.path(), 1);
        assert_eq!(phi_conf_vals.len(), 40);

        let tie_pairs = &fem_split
            .mesh_build_report
            .as_ref()
            .unwrap()
            .mixed_layer_topology_certificate_v3
            .as_ref()
            .unwrap()
            .scalar_potential_tie_pairs;
        assert_eq!(tie_pairs.len(), 4);
        for &[u, v] in tie_pairs {
            let pos_u = fem_split.mesh.nodes[u as usize];
            let pos_v = fem_split.mesh.nodes[v as usize];
            assert!(
                (pos_u[0] - pos_v[0]).abs() < 1.0e-15
                    && (pos_u[1] - pos_v[1]).abs() < 1.0e-15
                    && (pos_u[2] - pos_v[2]).abs() < 1.0e-15,
                "{realization:?} tied pair ({u}, {v}) not coincident in packed mesh: {pos_u:?} vs {pos_v:?}"
            );
            let phi_u = phi_vals[u as usize];
            let phi_v = phi_vals[v as usize];
            let jump = (phi_u - phi_v).abs();
            assert!(
                jump < 1.0e-12,
                "{realization:?} split-interface tie ({u}, {v}) continuity violated: |phi_u - phi_v|={jump:.3e} (phi_u={phi_u:.6e}, phi_v={phi_v:.6e})"
            );
            let conf_idx = find_conf_node(pos_u);
            let phi_ref = phi_conf_vals[conf_idx];
            assert_scalar_close(
                &format!("{realization:?} phi tie ({u},{v}) vs conformal({conf_idx})"),
                phi_u,
                phi_ref,
                1.0e-10,
                1.0e-12,
            );
        }

        // Verify final magnetization on magnetic nodes matches conformal reference using planned node indices.
        let mut tie_node_set = BTreeSet::new();
        for &[u, v] in tie_pairs {
            tie_node_set.insert(u as usize);
            tie_node_set.insert(v as usize);
        }
        let mut mag_nodes = BTreeSet::new();
        for (ci, &marker) in fem_split.mesh.element_markers.iter().enumerate() {
            if marker != 0 {
                for &nid in fem_split.mesh.cells.item_nodes(ci).unwrap() {
                    mag_nodes.insert(nid as usize);
                }
            }
        }
        let outer_mag_nodes: Vec<usize> = mag_nodes.difference(&tie_node_set).copied().collect();
        assert_eq!(outer_mag_nodes.len(), 8);
        for nid in outer_mag_nodes {
            let conf_idx = find_conf_node(fem_split.mesh.nodes[nid]);
            for c in 0..3 {
                assert_scalar_close(
                    &format!("{realization:?} m_final outer node {nid}[{c}] vs conf({conf_idx})"),
                    res_split.final_magnetization[nid][c],
                    res_conf.final_magnetization[conf_idx][c],
                    1.0e-10,
                    1.0e-10,
                );
            }
        }
        for &[u, v] in tie_pairs {
            let conf_idx = find_conf_node(fem_split.mesh.nodes[u as usize]);
            for c in 0..3 {
                let m_mid_avg = 0.5
                    * (res_split.final_magnetization[u as usize][c]
                        + res_split.final_magnetization[v as usize][c]);
                assert_scalar_close(
                    &format!("{realization:?} m_final midplane avg ({u},{v})[{c}] vs conf({conf_idx})"),
                    m_mid_avg,
                    res_conf.final_magnetization[conf_idx][c],
                    1.0e-5,
                    1.0e-5,
                );
            }
        }
    }

    // 2. Discontinuous Ms & m across Gamma_MgO with PoissonRobin: H1 phi continuity + preserved m jump.
    let (mut ir_disc, mut rl_mat_d, mut fl_mat_d) =
        base_two_layer_box_ir(half_w, l1, 0.0, l2, true, false);
    rl_mat_d.uniaxial_anisotropy = None;
    rl_mat_d.anisotropy_axis = None;
    fl_mat_d.uniaxial_anisotropy = None;
    fl_mat_d.anisotropy_axis = None;
    ir_disc.materials[0].uniaxial_anisotropy = None;
    ir_disc.materials[0].anisotropy_axis = None;
    ir_disc.materials[1].uniaxial_anisotropy = None;
    ir_disc.materials[1].anisotropy_axis = None;
    ir_disc.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([0.3, 0.4, 0.86]),
    });
    ir_disc.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([-0.2, 0.7, 0.68]),
    });
    ir_disc.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::PoissonRobin,
        },
    ];
    ir_disc.study = StudyIR::TimeEvolution {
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
                    name: "E_demag".to_string(),
                    every_seconds: dt_s,
                },
                OutputIR::Field {
                    name: "demag_phi".to_string(),
                    every_seconds: dt_s,
                },
            ],
        },
        mechanics: None,
    };
    ir_disc
        .backend_policy
        .discretization_hints
        .as_mut()
        .unwrap()
        .fem
        .as_mut()
        .unwrap()
        .demag_solver_policy = Some(FemLinearSolverPolicy {
        rtol: 1.0e-12,
        ..Default::default()
    });
    attach_split_two_layer_prism_airbox_v3_mesh(
        &mut ir_disc,
        half_w,
        l1,
        l2,
        d_air,
        &rl_mat_d,
        &fl_mat_d,
        true,
    );
    let d_disc = TempDirGuard::new("airbox-split-disc");
    let res_disc = run_problem(&ir_disc, dt_s, d_disc.path())
        .unwrap_or_else(|e| panic!("discontinuous PoissonRobin split airbox failed: {}", e.message));
    assert_eq!(res_disc.status, RunStatus::Completed);
    let e_demag_disc = res_disc.steps.last().unwrap().e_demag;
    assert!(e_demag_disc.is_finite() && e_demag_disc > 0.0);
    let planned_disc = plan(&ir_disc).expect("plan discontinuous split airbox");
    let fem_disc = match &planned_disc.backend_plan {
        BackendPlanIR::Fem(fem) => fem,
        other => panic!("expected FEM plan for discontinuous split airbox, got {other:?}"),
    };
    let tie_pairs_disc = &fem_disc
        .mesh_build_report
        .as_ref()
        .unwrap()
        .mixed_layer_topology_certificate_v3
        .as_ref()
        .unwrap()
        .scalar_potential_tie_pairs;
    assert_eq!(tie_pairs_disc.len(), 4);

    let phi_disc_vals = read_demag_phi_zarr_step(d_disc.path(), 1);
    assert_eq!(phi_disc_vals.len(), 44);
    for &[u, v] in tie_pairs_disc {
        let phi_u = phi_disc_vals[u as usize];
        let phi_v = phi_disc_vals[v as usize];
        assert!(
            (phi_u - phi_v).abs() < 1.0e-12,
            "discontinuous PoissonRobin tie ({u},{v}) jump too large: {:.3e}",
            (phi_u - phi_v).abs()
        );
        let dm = (0..3)
            .map(|c| {
                (res_disc.final_magnetization[u as usize][c]
                    - res_disc.final_magnetization[v as usize][c])
                    .powi(2)
            })
            .sum::<f64>()
            .sqrt();
        assert!(
            dm > 0.3,
            "sharp magnetization jump across split Gamma_MgO must remain intact (dm={dm:.3e})"
        );
    }
}

#[test]
fn fem_m22d2_physical_spacer_matched_facet_pair_oersted_gap_closure() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let half_w = 10.0e-9;
    let l1 = 2.0e-9;
    let gap = 1.0e-9;
    let l2 = 2.0e-9;
    let dt_s = 1.0e-14;
    let until_s = 2.0e-13;

    let run_case = |tag: &str, dc_current_a: f64, with_oersted: bool| -> RunResult {
        let (mut ir, rl_mat, fl_mat) = base_two_layer_box_ir(half_w, l1, gap, l2, true, true);
        let circ = ExternalCircuitIR {
            id: "circ_4t".to_string(),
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
            dc_bias_current: dc_current_a,
            dc_bias_voltage: None,
            dc_envelope: None,
            rf_power_dbm: None,
            rf_frequency_hz: None,
            rf_phase_rad: 0.0,
            field_line_drive: None,
            enabled: true,
        };
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), gap, false, with_oersted);
        ir.tunnel_barriers[0].ra_p = Some(1.0e-13);
        // Disable STT to isolate pure gap-closed Oersted deflection vs polarity reversal.
        ir.tunnel_barriers[0].torkance_dl_a1 = 0.0;
        ir.tunnel_barriers[0].torkance_fl_b1 = 0.0;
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
                    name: "mtj_resistance".to_string(),
                    every_seconds: dt_s,
                }],
            },
            mechanics: None,
        };
        attach_physical_spacer_two_layer_prism_v3_mesh(
            &mut ir, half_w, l1, gap, l2, &rl_mat, &fl_mat,
        );
        plan(&ir).expect("matched_facet_pair physical-spacer IR must plan");
        let dir = TempDirGuard::new(tag);
        let res = run_problem(&ir, until_s, dir.path()).expect("matched_facet_pair run");
        assert_eq!(res.status, RunStatus::Completed);
        res
    };

    let r_off = run_case("spacer-oe-off", 1.5e-3, false);
    let r_pos = run_case("spacer-oe-pos", 1.5e-3, true);
    let r_neg = run_case("spacer-oe-neg", -1.5e-3, true);

    let elec = r_pos
        .steps
        .last()
        .unwrap()
        .mtj_electrical
        .as_ref()
        .expect("mtj_electrical populated on matched_facet_pair");
    assert!(elec.mtj_resistance_ohm.is_finite() && elec.mtj_resistance_ohm > 1.0);
    assert!(elec.mtj_current_a.is_finite() && elec.mtj_current_a > 1.0e-3);

    let mut max_deflect = 0.0_f64;
    let mut max_asym = 0.0_f64;
    for i in 0..r_off.final_magnetization.len() {
        let m0 = r_off.final_magnetization[i];
        let mp = r_pos.final_magnetization[i];
        let mn = r_neg.final_magnetization[i];
        let dp = [mp[0] - m0[0], mp[1] - m0[1], mp[2] - m0[2]];
        let dn = [mn[0] - m0[0], mn[1] - m0[1], mn[2] - m0[2]];
        max_deflect = max_deflect.max(dp[0].abs().max(dp[1].abs()).max(dp[2].abs()));
        max_asym = max_asym.max(
            (dp[0] + dn[0])
                .abs()
                .max((dp[1] + dn[1]).abs())
                .max((dp[2] + dn[2]).abs()),
        );
    }
    assert!(max_deflect > 1.0e-6, "gap-closed Oersted deflected m by {max_deflect:.3e}");
    assert!(
        max_asym < 0.05 * max_deflect,
        "reversing -I_dc must reverse Oersted deflection: asym={max_asym:.3e} deflect={max_deflect:.3e}"
    );
}

fn build_hysteresis_problem(
    fem: bool,
    dc_bias_current: f64,
    circuit_opt: Option<ExternalCircuitIR>,
    fields_mt: Vec<f64>,
) -> ProblemIR {
    let half_w = 10.0e-9;
    let l1 = 2.0e-9;
    let gap = 1.0e-9;
    let l2 = 2.0e-9;
    let (mut ir, rl_mat, fl_mat) = base_two_layer_box_ir(half_w, l1, gap, l2, fem, false);
    // Strong uniaxial pinning on RL (+y), soft FL starting along +y and sweeping past switching field.
    ir.materials[0].uniaxial_anisotropy = Some(1.0e6);
    ir.materials[1].uniaxial_anisotropy = Some(1.0e4);
    ir.materials[0].damping = 0.5;
    ir.materials[1].damping = 0.5;
    ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: [0.0, 1.0, 0.0],
    });
    ir.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([0.2, 0.98, 0.0]),
    });

    attach_tunnel_transport_and_circuit(&mut ir, circuit_opt.clone(), gap, false, false);
    ir.tunnel_barriers[0].torkance_dl_a1 = 0.0;
    ir.tunnel_barriers[0].torkance_fl_b1 = 0.0;
    ir.problem_meta.runtime_metadata.insert(
        "mtj_sweep_dt_s".to_string(),
        serde_json::json!(5.0e-13),
    );
    let settle_step = SettleStepIR::Relax {
        method: "llg_overdamped".to_string(),
        alpha: 0.5,
        torque_tolerance: 1.0e4,
        max_steps: 600,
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
        field_values_mT: Some(fields_mt),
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
        dc_bias_current,
        circuit_id: circuit_opt.map(|c| c.id),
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
    if fem {
        let rl_m = ir.materials[0].clone();
        let fl_m = ir.materials[1].clone();
        attach_split_two_layer_prism_v3_mesh(&mut ir, half_w, l1, l2, &rl_m, &fl_m);
        let _ = (rl_mat, fl_mat);
    }
    ir
}

#[test]
fn fem_m22d2_electrical_hysteresis_implicit_4t_probe_and_fdm_parity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let fields_mt = vec![100.0, 0.0, -150.0, -300.0];
    // 1. Implicit 4T probe (no explicit ExternalCircuitIR, dc_bias_current == 0.0)
    let ir_fem_probe = build_hysteresis_problem(true, 0.0, None, fields_mt.clone());
    let ir_fdm_probe = build_hysteresis_problem(false, 0.0, None, fields_mt.clone());

    let d_fem = TempDirGuard::new("hyst-4t-fem");
    let d_fdm = TempDirGuard::new("hyst-4t-fdm");
    let res_fem = run_problem(&ir_fem_probe, 0.0, d_fem.path()).expect("FEM 4T probe hysteresis");
    let res_fdm = run_problem(&ir_fdm_probe, 0.0, d_fdm.path()).expect("FDM 4T probe hysteresis");
    assert_eq!(res_fem.status, RunStatus::Completed);
    assert_eq!(res_fdm.status, RunStatus::Completed);

    let pts_fem: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(d_fem.path().join("hysteresis_points.json")).unwrap(),
    )
    .unwrap();
    let pts_fdm: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(d_fdm.path().join("hysteresis_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pts_fem.len(), fields_mt.len());

    let metrics_fem: HysteresisMetrics = serde_json::from_str(
        &fs::read_to_string(d_fem.path().join("hysteresis_metrics.json")).unwrap(),
    )
    .unwrap();
    let elec_metrics = metrics_fem
        .electrical_metrics
        .as_ref()
        .expect("electrical_metrics populated");
    assert_eq!(elec_metrics.recorded_point_count, fields_mt.len());
    assert!(
        elec_metrics.r_max_ohm > 1.8 * elec_metrics.r_min_ohm,
        "FL reversal must produce AP/P TMR switching: R_min={} R_max={}",
        elec_metrics.r_min_ohm,
        elec_metrics.r_max_ohm
    );

    let prov_json: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(d_fem.path().join("hysteresis_execution_provenance.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(prov_json["execution_engine"], "fem_cpu_native");
    assert!(d_fem
        .path()
        .join("hysteresis.zarr/observables/mtj_resistance_ohm/.zarray")
        .is_file());
    assert!(d_fem
        .path()
        .join("hysteresis.zarr/observables/mtj_tmr/.zarray")
        .is_file());

    for (pf, pd) in pts_fem.iter().zip(pts_fdm.iter()) {
        let lf = pf.per_layer_m_avg.as_ref().expect("FEM per_layer_m_avg");
        assert!(lf.contains_key("rl") && lf.contains_key("fl"));
        let rf = pf.mtj_resistance_ohm.unwrap();
        let rd = pd.mtj_resistance_ohm.unwrap();
        assert_scalar_close(
            &format!("H={} mT mtj_resistance_ohm FEM vs FDM", pf.field_value_mT),
            rf,
            rd,
            1.0e-2,
            1.0e-9,
        );
    }

    // 2. Active non-zero DC bias with LlgOverdamped
    let circ_dc = ExternalCircuitIR {
        id: "circ_hyst_dc".to_string(),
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
    let ir_dc = build_hysteresis_problem(true, 1.0e-5, Some(circ_dc), vec![50.0, -250.0]);
    let d_dc = TempDirGuard::new("hyst-dc-fem");
    let res_dc = run_problem(&ir_dc, 0.0, d_dc.path()).expect("FEM DC-biased hysteresis");
    assert_eq!(res_dc.status, RunStatus::Completed);
    let pts_dc: Vec<HysteresisPoint> = serde_json::from_str(
        &fs::read_to_string(d_dc.path().join("hysteresis_points.json")).unwrap(),
    )
    .unwrap();
    assert!(pts_dc[0].mtj_current_a.unwrap() > 5.0e-6);
}

#[test]
fn fem_m22d2_iv_sweep_voltage_current_breakdown_guardrail_and_fdm_parity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let make_iv = |fem: bool, mode: IvSweepModeIR, schedule: Vec<f64>| -> ProblemIR {
        let half_w = 10.0e-9;
        let l1 = 2.0e-9;
        let gap = 1.0e-9;
        let l2 = 2.0e-9;
        let (mut ir, rl_mat, fl_mat) = base_two_layer_box_ir(half_w, l1, gap, l2, fem, false);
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
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), gap, true, false);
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
        if fem {
            let rl_m = ir.materials[0].clone();
            let fl_m = ir.materials[1].clone();
            attach_split_two_layer_prism_v3_mesh(&mut ir, half_w, l1, l2, &rl_m, &fl_m);
            let _ = (rl_mat, fl_mat);
        }
        ir
    };

    // 1. Voltage-mode sweep with clean points + breakdown trip at 1.05 V (v_breakdown = 1.0 V, ratio >= 0.90)
    let v_sched = vec![0.20, 0.50, 1.05, 1.20];
    let ir_v_fem = make_iv(true, IvSweepModeIR::Voltage, v_sched.clone());
    let ir_v_fdm = make_iv(false, IvSweepModeIR::Voltage, v_sched);

    let d_v_fem = TempDirGuard::new("iv-v-fem");
    let d_v_fdm = TempDirGuard::new("iv-v-fdm");
    let res_v_fem = run_problem(&ir_v_fem, 0.0, d_v_fem.path()).expect("FEM Voltage IvSweep");
    let res_v_fdm = run_problem(&ir_v_fdm, 0.0, d_v_fdm.path()).expect("FDM Voltage IvSweep");
    assert_eq!(res_v_fem.status, RunStatus::Completed);
    assert_eq!(res_v_fdm.status, RunStatus::Completed);

    let man_v: MtjSweepManifestV1 = serde_json::from_str(
        &fs::read_to_string(d_v_fem.path().join("mtj_sweep_manifest.v1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(man_v.completed_points, 2);
    assert_eq!(man_v.status, "stopped_breakdown_guardrail");
    assert_eq!(
        man_v.diagnostic_code.as_deref(),
        Some(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED)
    );

    let pts_v_fem: Vec<IvSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_v_fem.path().join("iv_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pts_v_fdm: Vec<IvSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_v_fdm.path().join("iv_sweep_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pts_v_fem.len(), 3);
    assert_eq!(pts_v_fem[0].status, "completed");
    assert_eq!(pts_v_fem[1].status, "completed");
    assert_eq!(pts_v_fem[2].status, "stopped_breakdown_guardrail");
    assert_eq!(
        pts_v_fem[2].diagnostic_code.as_deref(),
        Some(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED)
    );

    // Clean points must match FDM CPU within 1e-3 relative tolerance (BDR roll-off reduces R at 0.50 V).
    for i in 0..2 {
        assert_scalar_close(
            &format!("Voltage IvSweep pt[{i}] current_a"),
            pts_v_fem[i].mtj_current_a,
            pts_v_fdm[i].mtj_current_a,
            1.0e-3,
            1.0e-12,
        );
        assert_scalar_close(
            &format!("Voltage IvSweep pt[{i}] resistance_ohm"),
            pts_v_fem[i].mtj_resistance_ohm,
            pts_v_fdm[i].mtj_resistance_ohm,
            1.0e-3,
            1.0e-9,
        );
    }
    assert!(d_v_fem
        .path()
        .join("iv_sweep.zarr/observables/mtj_current_a/.zarray")
        .is_file());

    // 2. Current-mode sweep
    let i_sched = vec![5.0e-6, 1.5e-5];
    let ir_i_fem = make_iv(true, IvSweepModeIR::Current, i_sched.clone());
    let ir_i_fdm = make_iv(false, IvSweepModeIR::Current, i_sched);
    let d_i_fem = TempDirGuard::new("iv-i-fem");
    let d_i_fdm = TempDirGuard::new("iv-i-fdm");
    let res_i_fem = run_problem(&ir_i_fem, 0.0, d_i_fem.path()).expect("FEM Current IvSweep");
    let res_i_fdm = run_problem(&ir_i_fdm, 0.0, d_i_fdm.path()).expect("FDM Current IvSweep");
    assert_eq!(res_i_fem.status, RunStatus::Completed);
    assert_eq!(res_i_fdm.status, RunStatus::Completed);

    let pts_i_fem: Vec<IvSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_i_fem.path().join("iv_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pts_i_fdm: Vec<IvSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_i_fdm.path().join("iv_sweep_points.json")).unwrap(),
    )
    .unwrap();
    for i in 0..2 {
        assert_scalar_close(
            &format!("Current IvSweep pt[{i}] voltage_v"),
            pts_i_fem[i].mtj_voltage_v,
            pts_i_fdm[i].mtj_voltage_v,
            1.0e-3,
            1.0e-12,
        );
    }
}

#[test]
fn fem_m22d2_bias_current_sweep_vortex_polarity_symmetry_and_psd() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let make_vortex_bias = |polarity: i32| -> ProblemIR {
        let radius_m = 60.0e-9;
        let inner_r_m = 12.0e-9;
        let l1 = 2.0e-9;
        let l2 = 4.0e-9;
        let mut ir = ProblemIR::bootstrap_example();
        ir.problem_meta.name = format!("fem_m22d2_vortex_p_{polarity}");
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
        let rl_mat = MaterialIR {
            name: "RL_CoFeB".to_string(),
            saturation_magnetisation: 1.0e6,
            exchange_stiffness: 1.8e-11,
            damping: 0.05,
            uniaxial_anisotropy: Some(5.0e5),
            anisotropy_axis: Some([0.0, 1.0, 0.0]),
            ..Default::default()
        };
        let fl_mat = MaterialIR {
            name: "FL_CoFeSiB".to_string(),
            saturation_magnetisation: 550.0e3,
            exchange_stiffness: 1.3e-11,
            damping: 0.02,
            ..Default::default()
        };
        ir.materials = vec![rl_mat.clone(), fl_mat.clone()];
        ir.magnets = vec![
            MagnetIR {
                name: "rl".to_string(),
                object_id: Some("rl".to_string()),
                region: "rl_reg".to_string(),
                material: "RL_CoFeB".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                    value: [0.0, 1.0, 0.0],
                }),
                absorbing_boundary: None,
            },
            MagnetIR {
                name: "fl".to_string(),
                object_id: Some("fl".to_string()),
                region: "fl_reg".to_string(),
                material: "FL_CoFeSiB".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::PresetTexture {
                    preset_kind: "vortex".to_string(),
                    preset_version: 2,
                    preset_params: BTreeMap::from([
                        ("circulation".to_string(), serde_json::json!(1)),
                        ("core_polarity".to_string(), serde_json::json!(polarity)),
                        ("core_radius".to_string(), serde_json::json!(25.0e-9)),
                        ("plane".to_string(), serde_json::json!("xy")),
                    ]),
                    mapping: TextureMappingIR::default(),
                    texture_transform: TextureTransform3DIR::default(),
                }),
                absorbing_boundary: None,
            },
        ];
        ir.energy_terms = vec![
            EnergyTermIR::Exchange,
            EnergyTermIR::Zeeman {
                b: [0.0, 0.004, 0.0],
            },
        ];
        let circ = ExternalCircuitIR {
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
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), 1.0e-9, false, false);
        ir = with_runtime_device(ir, "cpu");
        attach_fem_double_hints(&mut ir, 30.0e-9);
        ir.problem_meta.runtime_metadata.insert(
            "mtj_sweep_dt_s".to_string(),
            serde_json::json!(2.0e-13),
        );
        ir.study = StudyIR::BiasCurrentSweep {
            schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
            currents_a: vec![0.0, 2.0e-5],
            transient_discard_s: 1.0e-12,
            window_duration_s: 8.0e-12,
            circuit_id: Some("circ_bias".to_string()),
            record_psd: true,
            record_vortex_core: true,
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
        };
        attach_vortex_disk_split_two_layer_v3_mesh(
            &mut ir, radius_m, inner_r_m, l1, l2, &rl_mat, &fl_mat,
        );
        ir
    };

    let d_pos = TempDirGuard::new("bias-vortex-p1");
    let d_neg = TempDirGuard::new("bias-vortex-m1");
    let r_pos = run_problem(&make_vortex_bias(1), 0.0, d_pos.path()).expect("Bias sweep p=+1");
    let r_neg = run_problem(&make_vortex_bias(-1), 0.0, d_neg.path()).expect("Bias sweep p=-1");
    assert_eq!(r_pos.status, RunStatus::Completed);
    assert_eq!(r_neg.status, RunStatus::Completed);

    let pts_pos: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_pos.path().join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pts_neg: Vec<BiasCurrentSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_neg.path().join("bias_current_sweep_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pts_pos.len(), 2);
    assert_eq!(pts_neg.len(), 2);

    for (pp, pn) in pts_pos.iter().zip(pts_neg.iter()) {
        assert_eq!(pp.vortex_core_polarity, Some(1));
        assert_eq!(pn.vortex_core_polarity, Some(-1));
        assert_eq!(pp.vortex_core_chirality, Some(1));
        assert_eq!(pn.vortex_core_chirality, Some(1));
        let rp = pp.vortex_core_radius_m.expect("p=+1 core_radius_m");
        let rn = pn.vortex_core_radius_m.expect("p=-1 core_radius_m");
        assert!(rp > 0.0 && rp.is_finite());
        assert_scalar_close("vortex core radius symmetry +1 vs -1", rp, rn, 1.0e-3, 1.0e-12);
        let disp_p = pp.vortex_core_x_m.unwrap().hypot(pp.vortex_core_y_m.unwrap());
        let disp_n = pn.vortex_core_x_m.unwrap().hypot(pn.vortex_core_y_m.unwrap());
        assert_scalar_close(
            "vortex core radial displacement symmetry +1 vs -1",
            disp_p,
            disp_n,
            1.0e-2,
            1.0e-11,
        );
        assert!(pp.f_peak_hz.is_finite() && pp.f_peak_hz >= 0.0);
        assert!(pp.v_rms_v.is_finite() && pp.v_rms_v >= 0.0);
    }

    for rel in [
        "bias_current_sweep.zarr/observables/v_mtj_mean_v/.zarray",
        "bias_current_sweep.zarr/traces/pt_1/mtj_voltage_v/.zarray",
        "bias_current_sweep.zarr/psd/pt_1/frequencies_hz/.zarray",
        "bias_current_sweep.zarr/psd/pt_1/psd_v2_per_hz/.zarray",
    ] {
        assert!(d_pos.path().join(rel).is_file(), "missing {rel}");
    }
}

#[test]
fn fem_m22d2_rf_frequency_sweep_series_rectenna_snapshots_and_fdm_parity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let freqs = vec![5.0e9, 10.0e9];
    let make_rf = |fem: bool| -> ProblemIR {
        let half_w = 10.0e-9;
        let l1 = 2.0e-9;
        let gap = 1.0e-9;
        let l2 = 2.0e-9;
        let (mut ir, rl_mat, fl_mat) = base_two_layer_box_ir(half_w, l1, gap, l2, fem, false);
        ir.materials[0].damping = 0.03;
        ir.materials[1].damping = 0.03;
        ir.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.1, 0.99, 0.0]),
        });
        ir.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.6, 0.75, 0.25]),
        });
        let circ = ExternalCircuitIR {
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
            rf_frequency_hz: Some(freqs[0]),
            rf_phase_rad: 0.25,
            field_line_drive: Some(serde_json::json!({
                "kind": "analytic_strip",
                "width_m": 200.0e-9,
                "height_m": 100.0e-9,
                "direction": [1.0, 0.0, 0.0]
            })),
            enabled: true,
        };
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ), gap, true, true);
        ir.tunnel_barriers[0].ra_p = Some(1.5e-12);
        ir.problem_meta.runtime_metadata.insert(
            "mtj_sweep_dt_s".to_string(),
            serde_json::json!(2.0e-13),
        );
        ir.study = StudyIR::RfFrequencySweep {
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
        if fem {
            let rl_m = ir.materials[0].clone();
            let fl_m = ir.materials[1].clone();
            attach_split_two_layer_prism_v3_mesh(&mut ir, half_w, l1, l2, &rl_m, &fl_m);
            let _ = (rl_mat, fl_mat);
        }
        ir
    };

    let d_fem = TempDirGuard::new("rf-fem");
    let d_fdm = TempDirGuard::new("rf-fdm");
    let res_fem = run_problem(&make_rf(true), 0.0, d_fem.path()).expect("FEM RfFrequencySweep");
    let res_fdm = run_problem(&make_rf(false), 0.0, d_fdm.path()).expect("FDM RfFrequencySweep");
    assert_eq!(res_fem.status, RunStatus::Completed);
    assert_eq!(res_fdm.status, RunStatus::Completed);

    let pts_fem: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_fem.path().join("spin_diode_sweep_points.json")).unwrap(),
    )
    .unwrap();
    let pts_fdm: Vec<SpinDiodeSweepPoint> = serde_json::from_str(
        &fs::read_to_string(d_fdm.path().join("spin_diode_sweep_points.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(pts_fem.len(), freqs.len());

    for (i, (pf, pd)) in pts_fem.iter().zip(pts_fdm.iter()).enumerate() {
        assert_scalar_close(
            &format!("RfFrequencySweep[{i}] lockin_weight_s"),
            pf.lockin_weight_s,
            1.0 / freqs[i],
            1.0e-12,
            1.0e-24,
        );
        assert_scalar_close(
            &format!("RfFrequencySweep[{i}] mtj_resistance_ohm FEM vs FDM"),
            pf.mtj_resistance_ohm,
            pd.mtj_resistance_ohm,
            2.0e-3,
            1.0e-9,
        );
        assert_scalar_close(
            &format!("RfFrequencySweep[{i}] spin_diode_rectified_voltage_v FEM vs FDM"),
            pf.spin_diode_rectified_voltage_v,
            pd.spin_diode_rectified_voltage_v,
            1.0e-2,
            1.0e-7,
        );
    }

    // Verify FEM spatial snapshot Zarr shapes ([n_t, n_nodes, 3] and [n_nodes, 3]).
    let m_zarray: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(d_fem.path().join("spin_diode_sweep.zarr/snapshots/pt_0/m/.zarray"))
            .unwrap(),
    )
    .unwrap();
    let pos_zarray: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(
            d_fem
                .path()
                .join("spin_diode_sweep.zarr/snapshots/pt_0/node_positions_m/.zarray"),
        )
        .unwrap(),
    )
    .unwrap();
    assert!(d_fem
        .path()
        .join("spin_diode_sweep.zarr/snapshots/pt_0/timestamps_s/.zarray")
        .is_file());
    assert!(d_fem
        .path()
        .join("spin_diode_sweep.zarr/observables/spin_diode_rectified_voltage_v/.zarray")
        .is_file());
    let m_shape = m_zarray["shape"].as_array().unwrap();
    assert_eq!(m_shape.len(), 3);
    assert!(m_shape[0].as_u64().unwrap() >= 2);
    assert_eq!(m_shape[1].as_u64().unwrap(), 8);
    assert_eq!(m_shape[2].as_u64().unwrap(), 3);
    assert_eq!(pos_zarray["shape"], serde_json::json!([8, 3]));
}

#[test]
fn fem_m22d2_fail_closed_guards_strict_gpu_and_fredkin_koehler() {
    let half_w = 4.0e-9;
    let l1 = 10.0e-9;
    let l2 = 10.0e-9;
    let d_air = 10.0e-9;

    // 1. Strict GPU FP64 airbox (PoissonRobin / PoissonDirichlet) with tie_pairs plans cleanly in M2.2e,
    // while forced GPU FP32 airbox fails closed without silent CPU fallback.
    let (mut ir_air_gpu, rl_mat, fl_mat) = base_two_layer_box_ir(half_w, l1, 0.0, l2, true, false);
    ir_air_gpu = with_runtime_device(ir_air_gpu, "cuda");
    ir_air_gpu.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::PoissonRobin,
        },
    ];
    attach_split_two_layer_prism_airbox_v3_mesh(
        &mut ir_air_gpu,
        half_w,
        l1,
        l2,
        d_air,
        &rl_mat,
        &fl_mat,
        true,
    );
    let planned_air_gpu = plan(&ir_air_gpu).expect("FEM GPU FP64 split-tie PoissonRobin airbox must plan in M2.2e");
    assert!(matches!(planned_air_gpu.backend_plan, BackendPlanIR::Fem(_)));

    let mut ir_air_gpu_fp32 = ir_air_gpu.clone();
    ir_air_gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err_air_gpu = plan(&ir_air_gpu_fp32).unwrap_err();
    assert!(
        err_air_gpu
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)
                || r.contains("fem_mtj_touching_split_interface_demag_unsupported")
                || r.contains("precision_not_double")),
        "expected fail-closed strict GPU FP32 airbox rejection: {:?}",
        err_air_gpu.reasons
    );

    // 2. FredkinKoehler rejected fail-closed on touching_split_interface (both CPU and forced GPU).
    let mut ir_fk = with_runtime_device(ir_air_gpu.clone(), "cpu");
    ir_fk.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Demag {
            realization: RequestedFemDemagIR::FredkinKoehler,
        },
    ];
    let err_fk = plan(&ir_fk).unwrap_err();
    assert!(
        !err_fk.reasons.is_empty(),
        "FredkinKoehler on touching_split_interface must fail closed"
    );
    let ir_fk_gpu = with_runtime_device(ir_fk, "cuda");
    let err_fk_gpu = plan(&ir_fk_gpu).unwrap_err();
    assert!(
        !err_fk_gpu.reasons.is_empty(),
        "Forced GPU FredkinKoehler on touching_split_interface must fail closed"
    );

    // 3. Strict GPU FP64 admits electrical Hysteresis, IvSweep, BiasCurrentSweep, RfFrequencySweep,
    // while forced GPU FP32 fails closed without silent CPU fallback.
    let hyst_gpu = with_runtime_device(
        build_hysteresis_problem(true, 0.0, None, vec![50.0, -50.0]),
        "cuda",
    );
    plan(&hyst_gpu).expect("FEM GPU FP64 electrical Hysteresis must plan in M2.2e");

    let mut hyst_gpu_fp32 = hyst_gpu;
    hyst_gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err_hyst = plan(&hyst_gpu_fp32).unwrap_err();
    assert!(
        err_hyst.reasons.iter().any(|r| {
            r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)
                || r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)
        }),
        "expected strict GPU FP32 fail-closed for FEM electrical Hysteresis: {:?}",
        err_hyst.reasons
    );

    let circ = ExternalCircuitIR {
        id: "circ_gpu_rej".to_string(),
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

    for (label, study) in [
        (
            "IvSweep",
            StudyIR::IvSweep {
                schema_version: "mtj_iv_sweep_stage.v1".to_string(),
                mode: IvSweepModeIR::Voltage,
                schedule: vec![0.1, 0.2],
                circuit_id: Some("circ_gpu_rej".to_string()),
                settle_policy: "damped_llg_steady_state".to_string(),
                stop_on_breakdown_ratio: 0.95,
                record_per_layer_magnetization: false,
                sampling: SamplingIR {
                    table_autosave: None,
                    stage_autosave: None,
                    outputs: Vec::new(),
                },
            },
        ),
        (
            "BiasCurrentSweep",
            StudyIR::BiasCurrentSweep {
                schema_version: "mtj_bias_current_sweep_stage.v1".to_string(),
                currents_a: vec![0.0, 1.0e-4],
                transient_discard_s: 1.0e-12,
                window_duration_s: 5.0e-12,
                circuit_id: Some("circ_gpu_rej".to_string()),
                record_psd: true,
                record_vortex_core: true,
                sampling: SamplingIR {
                    table_autosave: None,
                    stage_autosave: None,
                    outputs: Vec::new(),
                },
            },
        ),
        (
            "RfFrequencySweep",
            StudyIR::RfFrequencySweep {
                schema_version: "mtj_rf_frequency_sweep_stage.v1".to_string(),
                frequencies_hz: vec![5.0e9],
                rf_power_dbm: RfPowerSpecIR::Scalar(-20.0),
                circuit_id: Some("circ_gpu_rej".to_string()),
                field_vector_t: Some([0.0, 0.01, 0.0]),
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
            },
        ),
    ] {
        let (mut ir, rl_m, fl_m) = base_two_layer_box_ir(10.0e-9, 2.0e-9, 1.0e-9, 2.0e-9, true, false);
        attach_tunnel_transport_and_circuit(&mut ir, Some(circ.clone()), 1.0e-9, false, false);
        ir = with_runtime_device(ir, "cuda");
        ir.study = study;
        attach_split_two_layer_prism_v3_mesh(&mut ir, 10.0e-9, 2.0e-9, 2.0e-9, &rl_m, &fl_m);
        plan(&ir).unwrap_or_else(|e| panic!("{label}: FEM GPU FP64 must plan in M2.2e, got {:?}", e.reasons));

        let mut ir_fp32 = ir.clone();
        ir_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
        let err = plan(&ir_fp32).unwrap_err();
        assert!(
            err.reasons.iter().any(|r| {
                r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)
                    || r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)
            }),
            "{label}: expected strict GPU FP32 fail-closed error, got {:?}",
            err.reasons
        );
    }
}
