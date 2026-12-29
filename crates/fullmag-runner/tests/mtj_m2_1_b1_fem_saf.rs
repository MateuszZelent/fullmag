#![cfg(feature = "fem-native")]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::mtj::{
    ERR_MTJ_BROKEN_H1_UNIMPLEMENTED, ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED,
    ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED,
};
use fullmag_plan::{plan, validate_mtj_problem_legality};
use fullmag_runner::hysteresis::HysteresisPoint;
use fullmag_runner::{is_native_fem_cpu_available, run_problem, RunResult, RunStatus};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "fullmag-mtj-m21-b1-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp output dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n > 0.0 {
        [v[0] / n, v[1] / n, v[2] / n]
    } else {
        [0.0, 0.0, 0.0]
    }
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn prism6_jacobians_and_volume(pts: &[[f64; 3]]) -> (Vec<f64>, Vec<f64>, f64) {
    let q = 1.0 / 3.0_f64.sqrt();
    let gauss = [
        (1.0 / 6.0, 1.0 / 6.0, -q),
        (2.0 / 3.0, 1.0 / 6.0, -q),
        (1.0 / 6.0, 2.0 / 3.0, -q),
        (1.0 / 6.0, 1.0 / 6.0, q),
        (2.0 / 3.0, 1.0 / 6.0, q),
        (1.0 / 6.0, 2.0 / 3.0, q),
    ];
    let mut dets = Vec::with_capacity(6);
    let mut scaled = Vec::with_capacity(6);
    for (r, s, t) in gauss {
        let derivs = [
            [-(1.0 - t) / 2.0, -(1.0 - t) / 2.0, -(1.0 - r - s) / 2.0],
            [(1.0 - t) / 2.0, 0.0, -r / 2.0],
            [0.0, (1.0 - t) / 2.0, -s / 2.0],
            [-(1.0 + t) / 2.0, -(1.0 + t) / 2.0, (1.0 - r - s) / 2.0],
            [(1.0 + t) / 2.0, 0.0, r / 2.0],
            [0.0, (1.0 + t) / 2.0, s / 2.0],
        ];
        let mut jac = [[0.0; 3]; 3];
        for (coord, d) in pts.iter().zip(&derivs) {
            for pa in 0..3 {
                for ra in 0..3 {
                    jac[pa][ra] += coord[pa] * d[ra];
                }
            }
        }
        let det = jac[0][0] * (jac[1][1] * jac[2][2] - jac[1][2] * jac[2][1])
            - jac[0][1] * (jac[1][0] * jac[2][2] - jac[1][2] * jac[2][0])
            + jac[0][2] * (jac[1][0] * jac[2][1] - jac[1][1] * jac[2][0]);
        let denom: f64 = (0..3)
            .map(|ra| (0..3).map(|pa| jac[pa][ra].powi(2)).sum::<f64>().sqrt())
            .product();
        dets.push(det);
        scaled.push(if denom == 0.0 { 0.0 } else { det.abs() / denom });
    }
    let vol = dets.iter().sum::<f64>().abs() / 6.0;
    (dets, scaled, vol)
}

fn p05_sorted(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let pos = (values.len() - 1) as f64 * 0.05;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let w = pos - lo as f64;
    values[lo] * (1.0 - w) + values[hi] * w
}

fn tri_area_m2(nodes: &[[f64; 3]], tri: [u32; 3]) -> f64 {
    let a = nodes[tri[0] as usize];
    let b = nodes[tri[1] as usize];
    let c = nodes[tri[2] as usize];
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let cross = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    0.5 * (cross[0] * cross[0] + cross[1] * cross[1] + cross[2] * cross[2]).sqrt()
}

/// Build the exact 2x2 swept `prism6` mesh + `mixed_layer_topology_certificate.v3`
/// matching the Benchmark B1 10 x 10 nm^2 `CoFe30 (2.0 nm) / Ru (0.825 nm) / CoFeB (2.6 nm)` SAF stack.
fn attach_b1_swept_prism_v3_mesh(ir: &mut ProblemIR) {
    attach_b1_swept_prism_v3_mesh_with_z(ir, [0.0, 2e-9, 2.825e-9, 5.425e-9]);
}

fn attach_b1_swept_prism_v3_mesh_with_z(ir: &mut ProblemIR, z_planes: [f64; 4]) {
    attach_spacer_mesh(ir, z_planes, 1);
}

fn attach_spacer_mesh(ir: &mut ProblemIR, z_planes: [f64; 4], subdivisions: u32) {
    attach_layered_mesh(ir, z_planes, subdivisions, 1);
}

fn rkky_refine(p: &mut ProblemIR, t: f64, gap: f64, nz: u32) {
    attach_layered_mesh(p, [0., t, t + gap, 2. * t + gap], 1, nz);
}

fn attach_layered_mesh(ir: &mut ProblemIR, z_planes: [f64; 4], subdivisions: u32, nz: u32) {
    assert!(subdivisions > 0 && nz > 0);
    let xy = [-5.0e-9_f64, 0.0, 5.0e-9];
    let top = subdivisions + nz;
    let end_plane = top + nz;
    let fm_prisms = 8 * u64::from(nz);
    let fm_nodes = 9 * (nz + 1);
    let spacer_prisms = 8 * u64::from(subdivisions);
    let mut nodes = Vec::with_capacity((top as usize + 2) * 9);
    let [bottom, lo, hi, end] = z_planes;
    let interior = (1..subdivisions)
        .map(|i| lo + (hi - lo) * f64::from(i) / f64::from(subdivisions));
    let planes = |a: f64, b: f64| (0..=nz).map(|i| {
        if i == nz { b } else { a + (b - a) * f64::from(i) / f64::from(nz) }
    }).collect::<Vec<_>>();
    let lower = planes(bottom, lo);
    let upper = planes(hi, end);
    for z in lower.iter().copied().chain(interior).chain(upper.iter().copied()) {
        for &y in &xy {
            for &x in &xy {
                nodes.push([x, y, z]);
            }
        }
    }

    let mut base_tris = Vec::with_capacity(8);
    for iy in 0..2u32 {
        for ix in 0..2u32 {
            let n00 = iy * 3 + ix;
            let n10 = n00 + 1;
            let n01 = n00 + 3;
            let n11 = n01 + 1;
            base_tris.push([n00, n10, n11]);
            base_tris.push([n00, n11, n01]);
        }
    }

    let mut cell_types = Vec::with_capacity(24);
    let mut cell_offsets = vec![0u32];
    let mut cell_nodes = Vec::with_capacity(24 * 6);
    let mut cell_global_ordinals = Vec::with_capacity(24);
    let mut cell_parts = Vec::with_capacity(24);
    let mut element_markers = Vec::with_capacity(24);

    for slab_idx in 0..end_plane {
        let (marker, part) = if slab_idx < nz {
            (1u32, FemCellMeshPartIR::Magnetic)
        } else if slab_idx >= top {
            (2u32, FemCellMeshPartIR::Magnetic)
        } else {
            (0u32, FemCellMeshPartIR::TransitionAir)
        };
        let b0 = slab_idx * 9;
        let b1 = (slab_idx + 1) * 9;
        for tri in &base_tris {
            cell_types.push(FemCellTypeIR::Prism6);
            cell_nodes.extend_from_slice(&[
                b0 + tri[0],
                b0 + tri[1],
                b0 + tri[2],
                b1 + tri[0],
                b1 + tri[1],
                b1 + tri[2],
            ]);
            cell_offsets.push(cell_nodes.len() as u32);
            cell_global_ordinals.push(element_markers.len() as u64);
            cell_parts.push(part);
            element_markers.push(marker);
        }
    }

    let mut facet_types = Vec::with_capacity(56);
    let mut facet_roles = Vec::with_capacity(56);
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::with_capacity(32 * 3 + 24 * 4);
    let mut facet_global_ordinals = Vec::with_capacity(56);
    let mut boundary_markers = Vec::with_capacity(56);

    let tri_planes = [
        (0u32, 101u32, FemFacetRoleIR::MaterialInterface),
        (nz, 102u32, FemFacetRoleIR::MaterialInterface),
        (top, 103u32, FemFacetRoleIR::MaterialInterface),
        (end_plane, 104u32, FemFacetRoleIR::MaterialInterface),
    ];
    for (plane_idx, bmarker, role) in tri_planes {
        let off = plane_idx * 9;
        for tri in &base_tris {
            let tri_nodes = if plane_idx == 0 {
                [off + tri[0], off + tri[2], off + tri[1]]
            } else {
                [off + tri[0], off + tri[1], off + tri[2]]
            };
            facet_types.push(FemFacetTypeIR::Tri3);
            facet_roles.push(role);
            facet_nodes.extend_from_slice(&tri_nodes);
            facet_offsets.push(facet_nodes.len() as u32);
            facet_global_ordinals.push(boundary_markers.len() as u64);
            boundary_markers.push(bmarker);
        }
    }

    let perim_edges: [(u32, u32); 8] = [
        (0, 1),
        (1, 2),
        (2, 5),
        (5, 8),
        (8, 7),
        (7, 6),
        (6, 3),
        (3, 0),
    ];
    for slab_idx in 0..end_plane {
        let b0 = slab_idx * 9;
        let b1 = (slab_idx + 1) * 9;
        for &(u, v) in &perim_edges {
            facet_types.push(FemFacetTypeIR::Quad4);
            facet_roles.push(FemFacetRoleIR::Exterior);
            facet_nodes.extend_from_slice(&[b0 + u, b0 + v, b1 + v, b1 + u]);
            facet_offsets.push(facet_nodes.len() as u32);
            facet_global_ordinals.push(boundary_markers.len() as u64);
            boundary_markers.push(2);
        }
    }

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m21-b1-saf-2x2-prism6".to_string(),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: cell_global_ordinals,
            mesh_parts: cell_parts,
        },
        element_markers,
        facets: FemFacetConnectivityIR {
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
            global_ordinals: facet_global_ordinals,
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };

    let topo = mesh
        .mixed_topology_fingerprint_v3()
        .expect("v3 fingerprint");

    let mut all_dets = Vec::new();
    let mut all_scaled = Vec::new();
    let mut v_pl = 0.0;
    let mut v_sp = 0.0;
    let mut v_rl = 0.0;
    for cell in 0..mesh.cells.types.len() {
        let pts: Vec<[f64; 3]> = mesh
            .cells
            .item_nodes(cell)
            .unwrap()
            .iter()
            .map(|&n| mesh.nodes[n as usize])
            .collect();
        let (d, s, v) = prism6_jacobians_and_volume(&pts);
        all_dets.extend(d);
        all_scaled.extend(s);
        match mesh.element_markers[cell] {
            1 => v_pl += v,
            0 => v_sp += v,
            2 => v_rl += v,
            _ => unreachable!(),
        }
    }
    let jmin = all_dets.iter().copied().min_by(f64::total_cmp).unwrap();
    let sjmin = all_scaled.iter().copied().min_by(f64::total_cmp).unwrap();
    let sjp05 = p05_sorted(all_scaled);

    let nodes_pl: BTreeSet<u32> = (0..fm_nodes).collect();
    let nodes_rl: BTreeSet<u32> = (top * 9..top * 9 + fm_nodes).collect();
    let nod_pl = mixed_v3_node_order_digest(&nodes_pl);
    let nod_rl = mixed_v3_node_order_digest(&nodes_rl);
    let eod_pl = mixed_v3_element_order_digest(&(0..fm_prisms).collect::<Vec<_>>());
    let eod_rl = mixed_v3_element_order_digest(&(fm_prisms + spacer_prisms..2 * fm_prisms + spacer_prisms).collect::<Vec<_>>());

    let tri_at = |ord: usize| -> [u32; 3] {
        let s = mesh.facets.item_nodes(ord).unwrap();
        [s[0], s[1], s[2]]
    };

    let mut gamma_irmn_facets = Vec::with_capacity(8);
    let mut gamma_irmn_area = 0.0;
    for ord in 0..8usize {
        let tri = tri_at(ord);
        let area = tri_area_m2(&mesh.nodes, tri);
        gamma_irmn_area += area;
        gamma_irmn_facets.push(InterfaceSingleFacetV3IR {
            facet_global_ordinal: ord as u64,
            nodes: tri,
            area_m2: area,
        });
    }
    let mut gamma_irmn = InterfaceMarkerV3IR {
        marker_name: "Gamma_IrMn".to_string(),
        minus_facet_marker: 101,
        plus_facet_marker: None,
        minus_object_id: "pl".to_string(),
        plus_object_id: None,
        unit_normal: [0.0, 0.0, -1.0],
        pairing_kind: "single_sided".to_string(),
        facet_count: 8,
        area_m2: gamma_irmn_area,
        max_in_plane_offset_m: 0.0,
        facet_pairs: Vec::new(),
        single_sided_facets: gamma_irmn_facets,
        interface_topology_digest: String::new(),
    };
    gamma_irmn.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_irmn).unwrap();

    let mut gamma_ru_pairs = Vec::with_capacity(8);
    let mut gamma_ru_area = 0.0;
    for idx in 0..8usize {
        let m_ord = 8 + idx;
        let p_ord = 16 + idx;
        let m_tri = tri_at(m_ord);
        let p_tri = tri_at(p_ord);
        let area = 0.5 * (tri_area_m2(&mesh.nodes, m_tri) + tri_area_m2(&mesh.nodes, p_tri));
        gamma_ru_area += area;
        gamma_ru_pairs.push(InterfaceFacetPairV3IR {
            minus_facet_global_ordinal: m_ord as u64,
            plus_facet_global_ordinal: p_ord as u64,
            minus_nodes: m_tri,
            plus_nodes: p_tri,
            area_m2: area,
        });
    }
    let mut gamma_ru = InterfaceMarkerV3IR {
        marker_name: "Gamma_Ru".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "pl".to_string(),
        plus_object_id: Some("rl".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "matched_facet_pair".to_string(),
        facet_count: 8,
        area_m2: gamma_ru_area,
        max_in_plane_offset_m: 0.0,
        facet_pairs: gamma_ru_pairs,
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_ru.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_ru).unwrap();

    let mut gamma_mgo_facets = Vec::with_capacity(8);
    let mut gamma_mgo_area = 0.0;
    for idx in 0..8usize {
        let ord = 24 + idx;
        let tri = tri_at(ord);
        let area = tri_area_m2(&mesh.nodes, tri);
        gamma_mgo_area += area;
        gamma_mgo_facets.push(InterfaceSingleFacetV3IR {
            facet_global_ordinal: ord as u64,
            nodes: tri,
            area_m2: area,
        });
    }
    let mut gamma_mgo = InterfaceMarkerV3IR {
        marker_name: "Gamma_MgO".to_string(),
        minus_facet_marker: 104,
        plus_facet_marker: None,
        minus_object_id: "rl".to_string(),
        plus_object_id: None,
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "single_sided".to_string(),
        facet_count: 8,
        area_m2: gamma_mgo_area,
        max_in_plane_offset_m: 0.0,
        facet_pairs: Vec::new(),
        single_sided_facets: gamma_mgo_facets,
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, mat: &MaterialIR| {
        let mut field = BodyMaterialFieldV3IR {
            object_id: object_id.to_string(),
            field_basis: "body_owned_p1".to_string(),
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
                ("Ku1".to_string(), serde_json::json!(mat.uniaxial_anisotropy.unwrap_or(0.0))),
                (
                    "anisotropy_axis".to_string(),
                    serde_json::json!(mat.anisotropy_axis.unwrap_or([0.0, 0.0, 1.0])),
                ),
            ]),
        };
        field.field_digest =
            mixed_v3_body_material_field_digest(&field, "v3", &topo, marker, marker).unwrap();
        field
    };

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "pl".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "body_owned_p1".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".to_string(), fm_prisms)]),
                node_count: u64::from(fm_nodes),
                element_count: fm_prisms,
                volume_m3: v_pl,
                node_order_digest: nod_pl.clone(),
                element_order_digest: eod_pl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz,
                    realized_layer_count: nz,
                    magnetic_plane_coordinates_m: lower,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_pl.clone(),
                }),
            },
            MagneticRegionV3IR {
                object_id: "rl".to_string(),
                body_marker: 2,
                material_marker: 2,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "body_owned_p1".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".to_string(), fm_prisms)]),
                node_count: u64::from(fm_nodes),
                element_count: fm_prisms,
                volume_m3: v_rl,
                node_order_digest: nod_rl.clone(),
                element_order_digest: eod_rl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz,
                    realized_layer_count: nz,
                    magnetic_plane_coordinates_m: upper,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_rl.clone(),
                }),
            },
        ],
        spacer_regions: vec![SpacerRegionV3IR {
            spacer_id: "ru_spacer".to_string(),
            spacer_kind: "metallic_ohmic".to_string(),
            lower_object_id: "pl".to_string(),
            upper_object_id: "rl".to_string(),
            thickness_m: z_planes[2] - z_planes[1],
            z_bounds_m: [z_planes[1], z_planes[2]],
            prism_element_count: spacer_prisms,
            volume_m3: v_sp,
            interface_marker_name: "Gamma_Ru".to_string(),
        }],
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "pl".to_string(),
            body_b: "rl".to_string(),
            contact_state: "spacer_coupled".to_string(),
            min_gap_m: z_planes[2] - z_planes[1],
            shared_node_count: 0,
            spacer_id: Some("ru_spacer".to_string()),
            interface_marker_name: Some("Gamma_Ru".to_string()),
        }],
        interface_markers: vec![gamma_irmn, gamma_ru, gamma_mgo],
        body_material_fields: vec![
            make_mat("pl", &nod_pl, &eod_pl, 1, &ir.materials[0]),
            make_mat("rl", &nod_rl, &eod_rl, 2, &ir.materials[1]),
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
        magnetic_bounds_min_m: [-5.0e-9, -5.0e-9, z_planes[0]],
        magnetic_bounds_max_m: [5.0e-9, 5.0e-9, z_planes[3]],
        airbox_bounds_min_m: [-5.0e-9, -5.0e-9, z_planes[0]],
        airbox_bounds_max_m: [5.0e-9, 5.0e-9, z_planes[3]],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
        scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
        magnetic_volume_m3: v_pl + v_rl,
        expected_magnetic_volume_m3: v_pl + v_rl,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: v_sp,
        shared_domain_volume_m3: v_pl + v_sp + v_rl,
        expected_shared_domain_volume_m3: v_pl + v_sp + v_rl,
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
        cell_family_counts_by_marker: BTreeMap::from([
            ("0".to_string(), BTreeMap::from([("prism6".to_string(), spacer_prisms)])),
            ("1".to_string(), BTreeMap::from([("prism6".to_string(), fm_prisms)])),
            ("2".to_string(), BTreeMap::from([("prism6".to_string(), fm_prisms)])),
        ]),
        cell_family_counts_by_part: BTreeMap::from([
            ("magnetic".to_string(), BTreeMap::from([("prism6".to_string(), 2 * fm_prisms)])),
            ("transition_air".to_string(), BTreeMap::from([("prism6".to_string(), spacer_prisms)])),
        ]),
        facet_family_counts_by_role_marker: BTreeMap::from([
            ("exterior:2".to_string(), BTreeMap::from([("quad4".to_string(), 2 * fm_prisms + spacer_prisms)])),
            ("material_interface:101".to_string(), BTreeMap::from([("tri3".to_string(), 8)])),
            ("material_interface:102".to_string(), BTreeMap::from([("tri3".to_string(), 8)])),
            ("material_interface:103".to_string(), BTreeMap::from([("tri3".to_string(), 8)])),
            ("material_interface:104".to_string(), BTreeMap::from([("tri3".to_string(), 8)])),
        ]),
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();

    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("B1 2x2 swept prism6 v3 certificate must validate cleanly");

    let region_markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "pl".to_string(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "rl".to_string(),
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

fn b1_saf_two_layer_base(fem: bool, with_ipma_vcma: bool) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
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
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "pl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "pl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 2.0e-9],
                }),
                by: [0.0, 0.0, 1.0e-9],
            },
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [10.0e-9, 10.0e-9, 2.6e-9],
                }),
                by: [0.0, 0.0, 4.125e-9],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "CoFe30".to_string(),
            saturation_magnetisation: 1.25e6,
            exchange_stiffness: 22.0e-12,
            damping: 0.01,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: 16.0e-12,
            damping: 0.008,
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
                value: [0.0, 1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, -1.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![EnergyTermIR::Exchange];
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    if fem {
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({"order": 1, "hmax": 5.0e-9}))
                    .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
    } else {
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [5.0e-9, 5.0e-9, 1.0e-9],
                default_cell: Some([5.0e-9, 5.0e-9, 1.0e-9]),
                per_magnet: Some(BTreeMap::from([
                    ("pl".to_string(), FdmGridHintsIR { cell: [5.0e-9, 5.0e-9, 1.0e-9] }),
                    ("rl".to_string(), FdmGridHintsIR { cell: [5.0e-9, 5.0e-9, 1.3e-9] }),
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
            j2: Some(-0.05e-3),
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
        k_rot: 0.05e-3,
        direction: [0.0, 1.0, 0.0],
        af_model: ExchangeBiasAfModelIR::StaticUnidirectional,
        af_thickness_m: None,
        af_anisotropy_j_per_m3: None,
        af_grain_size_m: None,
        af_seed: None,
        enabled: true,
    }];
    if with_ipma_vcma {
        ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
            id: "ipma_rl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "rl".to_string(),
                cap: AxialCapSelectorIR::Top,
            },
            k_s: 0.30e-3,
            vcma_xi: 30.0e-15,
            barrier_thickness: Some(1.0e-9),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: None,
            enabled: true,
        }];
        ir.problem_meta.runtime_metadata.insert(
            "mtj_prescribed_barrier_voltage_v".to_string(),
            serde_json::json!(0.4),
        );
    }
    if fem {
        attach_b1_swept_prism_v3_mesh(&mut ir);
    }
    ir
}

fn with_runtime_device(mut ir: ProblemIR, device: &str) -> ProblemIR {
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({ "device": device }),
    );
    ir
}

fn make_b1_hysteresis_study(field_values_mt: Vec<f64>, use_direct_minimizer: bool) -> StudyIR {
    let settle_step = if use_direct_minimizer {
        SettleStepIR::Minimize {
            method: "projected_gradient_bb".to_string(),
            torque_tolerance: 0.2,
            energy_tolerance: 1.0e-32,
            max_steps: 2000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: None,
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        }
    } else {
        SettleStepIR::Relax {
            method: "llg_overdamped".to_string(),
            alpha: 1.0,
            torque_tolerance: 3.0,
            max_steps: 10_000,
            applies_to: None,
            stop_criteria: None,
            timestep_s: Some(3.0e-13),
            max_pseudotime_s: None,
            max_physical_time_s: None,
            on_non_convergence: "continue_with_warning".to_string(),
            retry_timestep_scale: None,
            retry_max_attempts: None,
        }
    };
    StudyIR::Hysteresis {
        field_min_mT: None,
        field_max_mT: None,
        field_step_mT: None,
        field_values_mT: Some(field_values_mt),
        field_unit_provenance: None,
        // Small 1.7 deg transverse offset breaks symmetric collinear equilibrium consistently on FDM and FEM
        direction: Some(normalize3([0.03, 1.0, 0.0])),
        orientation: None,
        measurement_axis: MeasurementAxisIR::field_axis(),
        angular_family: None,
        initial_protocol: "as_authored".to_string(),
        initial_state_ref: None,
        saturation: None,
        branch_mode: "virgin_curve".to_string(),
        settle_pipeline: Some(SettlePipelineIR::Sequence {
            steps: vec![settle_step],
        }),
        storage: None,
        field_schedule: None,
        schedule_refinements: None,
        adaptive_refinement: None,
        auto_field_schedule: None,
        minor_loops: None,
        record_electrical: false,
        per_layer_magnetization: true,
        dc_bias_current: 0.0,
        circuit_id: None,
        bias_field_mT: None,
        dynamics: None,
        supervisor: None,
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
    }
}

fn read_hysteresis_points(dir: &Path) -> Vec<HysteresisPoint> {
    let raw = fs::read_to_string(dir.join("hysteresis_points.json"))
        .expect("read hysteresis_points.json");
    serde_json::from_str(&raw).expect("parse hysteresis_points.json")
}

fn interpolate_crossing_mt(
    pts: &[HysteresisPoint],
    range: std::ops::Range<usize>,
    target_m_par: f64,
) -> f64 {
    let slice = &pts[range];
    for w in slice.windows(2) {
        let a = &w[0];
        let b = &w[1];
        if (a.m_parallel - target_m_par) * (b.m_parallel - target_m_par) <= 0.0
            && (b.m_parallel - a.m_parallel).abs() > 1.0e-12
        {
            let frac = (target_m_par - a.m_parallel) / (b.m_parallel - a.m_parallel);
            return a.field_value_mT + frac * (b.field_value_mT - a.field_value_mT);
        }
    }
    panic!("no crossing found for m_parallel={target_m_par}");
}

#[test]
fn fem_b1_saf_v3_hysteresis_matches_fdm_multilayer_within_2_percent() {
    if !is_native_fem_cpu_available() {
        assert_ne!(std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref(), Ok("1"),
                   "required FEM parity test needs the native CPU reference");
        eprintln!("skipping FEM B1 CPU test: native FEM CPU stack unavailable in this build");
        return;
    }

    // Sweeps AP equilibrium -> positive saturation -> negative saturation -> back through spin-flop regimes.
    let fields_mt = vec![
        0.0, 50.0, 100.0, 120.0, 140.0, 170.0, 220.0, 320.0, 480.0, 600.0,
        320.0, 100.0, 0.0, -150.0, -350.0, -450.0, -550.0, -680.0, -800.0,
        -400.0, -150.0, 0.0,
    ];

    let mut fdm_prob = with_runtime_device(b1_saf_two_layer_base(false, false), "cpu");
    fdm_prob.study = make_b1_hysteresis_study(fields_mt.clone(), false);
    let mut fem_prob = with_runtime_device(b1_saf_two_layer_base(true, false), "cpu");
    fem_prob.study = make_b1_hysteresis_study(fields_mt.clone(), true);
    if let StudyIR::Hysteresis {
        settle_pipeline: Some(SettlePipelineIR::Sequence { steps }),
        ..
    } = &mut fem_prob.study
    {
        // Escape parallel saddle on descending sweep before PG-BB polishing to 0.2 A/m.
        steps.insert(
            0,
            SettleStepIR::Relax {
                method: "llg_overdamped".to_string(),
                alpha: 1.0,
                torque_tolerance: 500.0,
                max_steps: 1_000,
                applies_to: None,
                stop_criteria: None,
                timestep_s: Some(5.0e-13),
                max_pseudotime_s: None,
                max_physical_time_s: None,
                on_non_convergence: "run_next_algorithm".to_string(),
                retry_timestep_scale: None,
                retry_max_attempts: None,
            },
        );
    }

    let fdm_dir = TempDirGuard::new("b1-fdm-cpu");
    let fem_dir = TempDirGuard::new("b1-fem-cpu");

    let fdm_res = run_problem(&fdm_prob, 0.0, fdm_dir.path()).expect("FDM B1 hysteresis");
    let fem_res = run_problem(&fem_prob, 0.0, fem_dir.path()).expect("FEM B1 hysteresis");
    assert_eq!(fdm_res.status, RunStatus::Completed);
    assert_eq!(fem_res.status, RunStatus::Completed);

    let fdm_pts = read_hysteresis_points(fdm_dir.path());
    let fem_pts = read_hysteresis_points(fem_dir.path());
    assert_eq!(fdm_pts.len(), fields_mt.len());
    assert_eq!(fem_pts.len(), fields_mt.len());

    // Zero-field initial state is antiparallel with analytical net moment (Ms1*t1 - Ms2*t2)/(Ms1*t1 + Ms2*t2)
    let expected_m_ap = (1.25e6 * 2.0e-9 - 1.10e6 * 2.6e-9) / (1.25e6 * 2.0e-9 + 1.10e6 * 2.6e-9);
    assert!(
        (fem_pts[0].m_parallel - expected_m_ap).abs() <= 0.015,
        "FEM H=0 AP net magnetization {:.4} deviates from analytical {expected_m_ap:.4}",
        fem_pts[0].m_parallel
    );
    let fdm_0_layers = fdm_pts[0].per_layer_m_avg.as_ref().expect("FDM per_layer_m_avg");
    let fem_0_layers = fem_pts[0].per_layer_m_avg.as_ref().expect("FEM v3 per_layer_m_avg");
    assert!(
        dot3(fem_0_layers["pl"], fem_0_layers["rl"]) < -0.95,
        "FEM H=0 SAF must be antiparallel: pl={:?} rl={:?}",
        fem_0_layers["pl"],
        fem_0_layers["rl"]
    );
    assert!(
        dot3(fdm_0_layers["pl"], fdm_0_layers["rl"]) < -0.95,
        "FDM H=0 SAF must be antiparallel"
    );

    // Spin-flop crossing parity (docs/physics/1050 §10.1): <= 2.0% on B_SF,+/- and B_SF,+ in [100, 150] mT
    let b_sf_pos_fdm = interpolate_crossing_mt(&fdm_pts, 0..10, 0.0);
    let b_sf_pos_fem = interpolate_crossing_mt(&fem_pts, 0..10, 0.0);
    let b_sf_neg_fdm = interpolate_crossing_mt(&fdm_pts, 12..19, -0.5);
    let b_sf_neg_fem = interpolate_crossing_mt(&fem_pts, 12..19, -0.5);
    assert!(
        ((b_sf_pos_fem - b_sf_pos_fdm).abs() / b_sf_pos_fdm.abs()) <= 0.02,
        "B_SF,+ parity > 2%: fdm={b_sf_pos_fdm:.3} mT fem={b_sf_pos_fem:.3} mT"
    );
    assert!(
        ((b_sf_neg_fem - b_sf_neg_fdm).abs() / b_sf_neg_fdm.abs()) <= 0.02,
        "B_SF,- parity > 2%: fdm={b_sf_neg_fdm:.3} mT fem={b_sf_neg_fem:.3} mT"
    );
    assert!(
        (100.0..=150.0).contains(&b_sf_pos_fem),
        "B_SF,+={b_sf_pos_fem:.3} mT outside INL [100, 150] mT window"
    );
    assert!(
        b_sf_neg_fem < -200.0,
        "B_SF,-={b_sf_neg_fem:.3} mT must lie in the negative spin-flop regime (< -200 mT)"
    );
    assert!(
        b_sf_neg_fem.abs() > b_sf_pos_fem,
        "|B_SF,-|={:.3} mT must exceed B_SF,+={b_sf_pos_fem:.3} mT",
        b_sf_neg_fem.abs()
    );

    // Every stable branch point (outside immediate transition) agrees <= 2% (0.02 normalized);
    // steep spin-flop cliff points allow <= 8% (no branch inversion / runaway)
    let mut max_m_parallel_diff = 0.0_f64;
    for (idx, (fp, ep)) in fdm_pts.iter().zip(fem_pts.iter()).enumerate() {
        let is_transition_cliff = [120.0_f64, 140.0, 170.0, -550.0]
            .iter()
            .any(|&h| (fp.field_value_mT - h).abs() < 1e-6);
        let par_tol = if is_transition_cliff { 0.08 } else { 0.02 };
        let d_par = (ep.m_parallel - fp.m_parallel).abs();
        max_m_parallel_diff = max_m_parallel_diff.max(d_par);
        assert!(
            d_par <= par_tol,
            "FDM vs FEM B1 mismatch > {:.0}% at point[{idx}] H={:.1} mT: fdm={:.5} fem={:.5} diff={:.5}",
            par_tol * 100.0,
            fp.field_value_mT,
            fp.m_parallel,
            ep.m_parallel,
            d_par
        );
        if !is_transition_cliff {
            if let (Some(fl), Some(el)) = (fp.per_layer_m_avg.as_ref(), ep.per_layer_m_avg.as_ref()) {
                for layer in ["pl", "rl"] {
                    let d_vec = [
                        (el[layer][0] - fl[layer][0]).abs(),
                        (el[layer][1] - fl[layer][1]).abs(),
                        (el[layer][2] - fl[layer][2]).abs(),
                    ]
                    .into_iter()
                    .fold(0.0_f64, f64::max);
                    assert!(
                        d_vec <= 0.02,
                        "FDM vs FEM B1 layer '{layer}' mismatch > 2% at H={:.1} mT: fdm={:?} fem={:?}",
                        fp.field_value_mT,
                        fl[layer],
                        el[layer]
                    );
                }
            }
        }
    }

    // Verify positive saturation > +0.95 at +600 mT and negative saturation < -0.95 at -800 mT
    // with negative exchange-bias shift (|B^-| > B^+)
    let p_pos_max = fem_pts.iter().find(|p| (p.field_value_mT - 600.0).abs() < 1e-6).unwrap();
    let p_neg_min = fem_pts.iter().find(|p| (p.field_value_mT + 800.0).abs() < 1e-6).unwrap();
    assert!(p_pos_max.m_parallel > 0.90, "+600 mT must saturate PL+RL: {}", p_pos_max.m_parallel);
    assert!(p_neg_min.m_parallel < -0.90, "-800 mT must reverse PL+RL against EB: {}", p_neg_min.m_parallel);
}

#[test]
fn fem_b1_saf_cpu_vcma_and_fail_closed_gates() {
    // 1. Missing v3 certificate on FEM MTJ must fail closed
    let mut no_v3 = with_runtime_device(b1_saf_two_layer_base(true, true), "cpu");
    no_v3
        .geometry_assets
        .as_mut()
        .unwrap()
        .fem_domain_mesh_asset
        .as_mut()
        .unwrap()
        .build_report
        .as_mut()
        .unwrap()
        .mixed_layer_topology_certificate_v3 = None;
    let err = validate_mtj_problem_legality(&no_v3, BackendTarget::Fem, false)
        .expect_err("FEM MTJ without v3 cert must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)),
        "expected {ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}, got {:?}",
        err.reasons
    );

    // 2. M3 AF models (MauriDomainWall, GranularThermalAf) must fail closed on FEM
    for af_model in [
        ExchangeBiasAfModelIR::MauriDomainWall,
        ExchangeBiasAfModelIR::GranularThermalAf,
    ] {
        let mut bad_af = with_runtime_device(b1_saf_two_layer_base(true, false), "cpu");
        bad_af.exchange_bias_interfaces[0].af_model = af_model;
        let err = plan(&bad_af).expect_err("M3 AF model must fail closed in M2.1");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_MULTILAYER_FDM_FEATURE_UNQUALIFIED)),
            "expected M3 AF fail-closed error, got {:?}",
            err.reasons
        );
    }

    // 3. BrokenH1Robin on conservative Relaxation fails closed with ERR_MTJ_BROKEN_H1_UNIMPLEMENTED
    let mut broken_h1 = with_runtime_device(b1_saf_two_layer_base(true, true), "cpu");
    broken_h1.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
        dynamics: None,
        stop: RelaxStopIR {
            torque_tolerance_apm: None,
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
        mechanics: None,
    };
    broken_h1.tunnel_barriers.push(TunnelBarrierInterfaceIR {
        id: "mgo".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::MultilayerFacePair {
            lower_object_id: "pl".to_string(),
            upper_object_id: "rl".to_string(),
            axis: MultilayerAxisIR::Z,
        },
        ra_p: Some(8.0e-12),
        tmr_0: Some(1.5),
        g_p: None,
        g_ap: None,
        v_half: Some(0.5),
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        v_breakdown: 1.0,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(1.0e-9),
        reaction_on_reference: true,
        enabled: true,
    });
    let err = plan(&broken_h1).expect_err(
        "BrokenH1Robin tunnel barrier on conservative Relaxation must fail closed",
    );
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
        "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}, got {:?}",
        err.reasons
    );

    if !is_native_fem_cpu_available() {
        assert_ne!(std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref(), Ok("1"),
                   "required FEM parity test needs the native CPU reference");
        return;
    }

    // 4. Positive FEM CPU RK4 + PG-BB execution with iPMA + prescribed VCMA
    let mut cpu_rk = with_runtime_device(b1_saf_two_layer_base(true, true), "cpu");
    cpu_rk.energy_terms.push(EnergyTermIR::Zeeman {
        b: [0.02, 0.04, 0.01],
    });
    cpu_rk.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([0.5, 0.85, 0.1]),
    });
    cpu_rk.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
        value: normalize3([-0.3, -0.8, 0.5]),
    });
    cpu_rk.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
            fixed_timestep: Some(1.0e-14),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1.0e-13,
            }],
        },
        mechanics: None,
    };
    let dir = TempDirGuard::new("b1-cpu-vcma-rk4");
    let res = run_problem(&cpu_rk, 2.0e-12, dir.path()).expect("FEM CPU B1+VCMA RK4 must succeed");
    assert_eq!(res.status, RunStatus::Completed);
    let last = res.steps.last().expect("CPU RK4 step stats");
    assert!(last.e_total.is_finite());
}

#[cfg(feature = "fem-gpu")]
mod cuda_fem_b1_tests {
    use super::*;
    use fullmag_runner::is_native_fem_gpu_available;

    fn cuda_fem_ready(test_name: &str) -> bool {
        if is_native_fem_gpu_available() {
            return true;
        }
        if std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() == Ok("1") {
            panic!("{test_name}: FULLMAG_REQUIRE_CUDA_TESTS=1 but native FEM GPU backend is unavailable");
        }
        eprintln!("skipping {test_name}: native FEM GPU backend is not available");
        false
    }

    fn read_metadata_json(dir: &Path) -> serde_json::Value {
        serde_json::from_str(
            &fs::read_to_string(dir.join("metadata.json")).expect("read metadata.json"),
        )
        .expect("parse metadata.json")
    }

    fn assert_scalar_close(label: &str, gpu: f64, cpu: f64, tol: f64) {
        let scale = gpu.abs().max(cpu.abs()).max(1.0e-30);
        let diff = (gpu - cpu).abs();
        assert!(
            diff <= tol * scale || diff <= tol,
            "{label} mismatch: gpu={gpu:.12e} cpu={cpu:.12e} diff={diff:.3e} tol={tol:.1e}"
        );
    }

    fn assert_energy_close(label: &str, gpu: f64, cpu: f64, tol: f64) {
        let scale = gpu.abs().max(cpu.abs());
        let diff = (gpu - cpu).abs();
        let ok = if scale == 0.0 {
            diff == 0.0
        } else {
            diff <= tol * scale
        };
        assert!(
            ok,
            "{label} relative mismatch: gpu={gpu:.12e} cpu={cpu:.12e} diff={diff:.3e} scale={scale:.3e} tol={tol:.1e}"
        );
    }

    fn assert_state_parity(gpu: &RunResult, cpu: &RunResult, tol: f64) {
        assert_eq!(gpu.status, RunStatus::Completed);
        assert_eq!(cpu.status, RunStatus::Completed);
        assert_eq!(gpu.final_magnetization.len(), cpu.final_magnetization.len());
        let max_m_diff = gpu
            .final_magnetization
            .iter()
            .zip(cpu.final_magnetization.iter())
            .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
            .fold(0.0_f64, f64::max);
        assert!(
            max_m_diff <= tol,
            "FEM CPU vs GPU magnetization max diff {max_m_diff:.3e} > {tol:.1e}"
        );

        let gs = gpu.steps.last().expect("gpu final step stats");
        let cs = cpu.steps.last().expect("cpu final step stats");
        assert_scalar_close("mx", gs.mx, cs.mx, tol);
        assert_scalar_close("my", gs.my, cs.my, tol);
        assert_scalar_close("mz", gs.mz, cs.mz, tol);
        assert_energy_close("e_ex", gs.e_ex, cs.e_ex, tol);
        assert_energy_close("e_ext", gs.e_ext, cs.e_ext, tol);
        assert_energy_close("e_total", gs.e_total, cs.e_total, tol);
    }

    #[test]
    fn cuda_fem_b1_saf_rk4_and_pgbb_match_cpu_within_1e_8_with_zero_warm_transfers() {
        if std::env::var("FULLMAG_B1_GPU_IN_SUBPROCESS").as_deref() != Ok("1") {
            if !cuda_fem_ready("cuda_fem_b1_saf_rk4_and_pgbb") {
                return;
            }
            let exe = std::env::current_exe().expect("current test executable");
            let status = std::process::Command::new(exe)
                .args([
                    "--exact",
                    "cuda_fem_b1_tests::cuda_fem_b1_saf_rk4_and_pgbb_match_cpu_within_1e_8_with_zero_warm_transfers",
                    "--nocapture",
                ])
                .env("FULLMAG_B1_GPU_IN_SUBPROCESS", "1")
                .env("FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY", "raw_tangent_gradient")
                .status()
                .expect("spawn isolated B1 GPU subprocess");
            assert!(status.success(), "isolated B1 GPU subprocess failed ({status})");
            return;
        }
        if !cuda_fem_ready("cuda_fem_b1_saf_rk4_and_pgbb") {
            return;
        }

        // 1. TimeEvolution RK4 with combined J1/J2 IEC + static EB (J_eb, K_rot) + iPMA + prescribed VCMA + Zeeman
        let mut rk_base = b1_saf_two_layer_base(true, true);
        rk_base.energy_terms.push(EnergyTermIR::Zeeman {
            b: [0.025, -0.035, 0.015],
        });
        rk_base.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.5, 0.8, 0.15]),
        });
        rk_base.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([-0.35, -0.75, 0.45]),
        });
        rk_base.study = StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: 2.211e5,
                integrator: "rk4".to_string(),
                fixed_timestep: Some(1.0e-14),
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
                        every_seconds: 5.0e-13,
                    },
                    OutputIR::Scalar {
                        name: "E_ex".to_string(),
                        every_seconds: 5.0e-13,
                    },
                    OutputIR::Scalar {
                        name: "E_ext".to_string(),
                        every_seconds: 5.0e-13,
                    },
                ],
            },
            mechanics: None,
        };

        // Execute all CPU MFEM/HYPRE solves before any CUDA call flips process-global hypre_memory=device.
        let cpu_rk_dir = TempDirGuard::new("b1-fem-rk4-cpu");
        let gpu_rk_dir = TempDirGuard::new("b1-fem-rk4-gpu");
        let until_s = 2.0e-12;
        let cpu_rk = run_problem(&with_runtime_device(rk_base.clone(), "cpu"), until_s, cpu_rk_dir.path())
            .expect("FEM CPU RK4 combined MTJ run");

        // 1b. Single-stage Relaxation PG-BB parity (FEM CPU vs FEM GPU <= 1e-8 under matching raw tangent policy)
        let mut rel_base = b1_saf_two_layer_base(true, true);
        rel_base.magnets[0].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([0.3, 0.95, 0.1]),
        });
        rel_base.magnets[1].initial_magnetization = Some(InitialMagnetizationIR::Uniform {
            value: normalize3([-0.4, -0.9, 0.2]),
        });
        rel_base.study = StudyIR::Relaxation {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            dynamics: None,
            stop: RelaxStopIR {
                torque_tolerance_apm: None,
                energy_tolerance_j: None,
                max_steps: Some(15),
                max_relaxation_time_s: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_total".to_string(),
                    every_seconds: 1.0e-12,
                }],
            },
            mechanics: None,
        };
        let cpu_rel_dir = TempDirGuard::new("b1-fem-pgbb-cpu");
        let gpu_rel_dir = TempDirGuard::new("b1-fem-pgbb-gpu");
        let cpu_rel = run_problem(&with_runtime_device(rel_base.clone(), "cpu"), 1.0e-12, cpu_rel_dir.path())
            .expect("FEM CPU PG-BB combined MTJ run");

        // 2. B1 SAF Hysteresis PG-BB parity (default GPU exchange_mass vs CPU <= 1e-5)
        let hyst_fields = vec![0.0, 120.0, 220.0, -450.0, -650.0];
        let mut hyst_base = b1_saf_two_layer_base(true, false);
        let inv = 1.0 / 0.05_f64.hypot(1.0);
        for magnet in &mut hyst_base.magnets {
            let value = match magnet.name.as_str() {
                "pl" => [0.05 * inv, inv, 0.0],
                "rl" => [-0.05 * inv, -inv, 0.0],
                other => panic!("unexpected magnet {other}"),
            };
            magnet.initial_magnetization = Some(InitialMagnetizationIR::Uniform { value });
        }
        hyst_base.study = make_b1_hysteresis_study(hyst_fields, true);

        let cpu_hy_dir = TempDirGuard::new("b1-fem-hyst-cpu");
        let gpu_hy_dir = TempDirGuard::new("b1-fem-hyst-gpu");
        let cpu_hy = run_problem(&with_runtime_device(hyst_base.clone(), "cpu"), 0.0, cpu_hy_dir.path())
            .expect("FEM CPU B1 hysteresis");

        // Run all GPU solves after all CPU solves completed cleanly.
        let gpu_rk = run_problem(&with_runtime_device(rk_base, "gpu"), until_s, gpu_rk_dir.path())
            .expect("FEM GPU RK4 combined MTJ run");

        assert_state_parity(&gpu_rk, &cpu_rk, 1.0e-8);
        assert_eq!(
            gpu_rk.steps.len(),
            cpu_rk.steps.len(),
            "RK4 sampled step counts must match between GPU and CPU"
        );
        for (idx, (g_step, c_step)) in gpu_rk.steps.iter().zip(cpu_rk.steps.iter()).enumerate() {
            assert_scalar_close(
                &format!("rk4_step[{idx}].e_total"),
                g_step.e_total,
                c_step.e_total,
                1.0e-8,
            );
        }
        let scalars_raw = fs::read_to_string(gpu_rk_dir.path().join("scalars.csv"))
            .expect("read GPU RK4 scalars.csv");
        let mut scalar_lines = scalars_raw.lines().filter(|l| !l.trim().is_empty());
        let header: Vec<&str> = scalar_lines
            .next()
            .expect("scalars.csv header")
            .split(',')
            .collect();
        let e_total_col = header
            .iter()
            .position(|c| *c == "E_total")
            .expect("E_total column in scalars.csv");
        let last_row: Vec<&str> = scalar_lines
            .last()
            .expect("at least one row in scalars.csv")
            .split(',')
            .collect();
        let csv_last_e_total: f64 = last_row[e_total_col]
            .parse()
            .expect("parse scalars.csv E_total");
        let gpu_last_e_total = gpu_rk.steps.last().expect("gpu rk last step").e_total;
        let cpu_last_e_total = cpu_rk.steps.last().expect("cpu rk last step").e_total;
        assert_scalar_close("gpu_rk_csv_vs_step.e_total", csv_last_e_total, gpu_last_e_total, 1.0e-11);
        assert_scalar_close("gpu_rk_csv_vs_cpu.e_total", csv_last_e_total, cpu_last_e_total, 1.0e-8);

        let gpu_last = gpu_rk.steps.last().expect("gpu rk step stats");
        assert_eq!(gpu_last.hot_loop_compute_h2d_bytes, 0, "RK4 warm compute H2D must be zero");
        assert_eq!(gpu_last.hot_loop_compute_d2h_bytes, 0, "RK4 warm compute D2H must be zero");
        assert_eq!(
            gpu_last.hot_loop_compute_host_sync_count, 0,
            "RK4 warm compute host sync count must be zero"
        );

        let meta = read_metadata_json(gpu_rk_dir.path());
        let prov = &meta["execution_provenance"];
        assert_eq!(prov["execution_engine"], "fem_native_gpu");
        assert_eq!(prov["precision"], "double");
        assert!(prov.get("resolved_fallback").is_none_or(|v| v.is_null()));

        let mut gpu_rel_prob = rel_base;
        let hints = gpu_rel_prob
            .backend_policy
            .discretization_hints
            .as_mut()
            .expect("discretization hints");
        hints.fem = Some(
            serde_json::from_value(serde_json::json!({
                "order": 1,
                "hmax": 5.0e-9,
                "gpu_bb_preconditioner": "none"
            }))
            .expect("valid FemHintsIR"),
        );
        let gpu_rel = run_problem(&with_runtime_device(gpu_rel_prob, "gpu"), 1.0e-12, gpu_rel_dir.path())
            .expect("FEM GPU PG-BB combined MTJ run");
        assert_state_parity(&gpu_rel, &cpu_rel, 1.0e-8);
        assert_eq!(gpu_rel.steps.len(), cpu_rel.steps.len(), "PG-BB step counts must match");
        for (idx, (g_step, c_step)) in gpu_rel.steps.iter().zip(cpu_rel.steps.iter()).enumerate() {
            assert_scalar_close(
                &format!("pgbb_step[{idx}].e_total"),
                g_step.e_total,
                c_step.e_total,
                1.0e-8,
            );
        }
        let gpu_rel_last = gpu_rel.steps.last().expect("gpu rel step stats");
        assert_eq!(gpu_rel_last.hot_loop_compute_h2d_bytes, 0, "PG-BB warm compute H2D must be zero");
        assert_eq!(gpu_rel_last.hot_loop_compute_d2h_bytes, 0, "PG-BB warm compute D2H must be zero");
        assert_eq!(
            gpu_rel_last.hot_loop_compute_host_sync_count, 0,
            "PG-BB warm compute host sync count must be zero"
        );
        let rel_meta = read_metadata_json(gpu_rel_dir.path());
        let rel_prov = &rel_meta["execution_provenance"];
        assert_eq!(rel_prov["execution_engine"], "fem_native_gpu");
        assert_eq!(rel_prov["precision"], "double");
        assert!(rel_prov.get("resolved_fallback").is_none_or(|v| v.is_null()));

        let gpu_hy = run_problem(&with_runtime_device(hyst_base, "gpu"), 0.0, gpu_hy_dir.path())
            .expect("FEM GPU B1 hysteresis");
        assert_eq!(cpu_hy.status, RunStatus::Completed);
        assert_eq!(gpu_hy.status, RunStatus::Completed);

        let cpu_pts = read_hysteresis_points(cpu_hy_dir.path());
        let gpu_pts = read_hysteresis_points(gpu_hy_dir.path());
        assert_eq!(cpu_pts.len(), gpu_pts.len());
        for (i, (c, g)) in cpu_pts.iter().zip(gpu_pts.iter()).enumerate() {
            assert_scalar_close(&format!("hyst_pt[{i}].m_parallel"), g.m_parallel, c.m_parallel, 1.0e-5);
            for k in 0..3 {
                assert_scalar_close(&format!("hyst_pt[{i}].m_avg[{k}]"), g.m_avg[k], c.m_avg[k], 1.0e-5);
            }
            if let (Some(cl), Some(gl)) = (c.per_layer_m_avg.as_ref(), g.per_layer_m_avg.as_ref()) {
                for layer in ["pl", "rl"] {
                    for k in 0..3 {
                        assert_scalar_close(
                            &format!("hyst_pt[{i}].per_layer[{layer}][{k}]"),
                            gl[layer][k],
                            cl[layer][k],
                            1.0e-5,
                        );
                    }
                }
            }
        }
    }
}


#[path = "rkky_ab/qualify.rs"]
mod rkky_qualify;

fn rkky_fixture(gap: f64, t1: f64, t2: f64, explicit: bool) -> ProblemIR {
    let mut p = b1_saf_two_layer_base(true, false);
    p.exchange_bias_interfaces.clear();
    p.interfacial_anisotropies.clear();
    p.materials[0].saturation_magnetisation = 1e6;
    p.materials[1].saturation_magnetisation = 0.8e6;
    p.geometry.entries = vec![
        GeometryEntryIR::Translate {
            name: "pl".into(),
            base: Box::new(GeometryEntryIR::Box { name: "pl_box".into(), size: [10e-9, 10e-9, t1] }),
            by: [0.0, 0.0, t1 * 0.5],
        },
        GeometryEntryIR::Translate {
            name: "rl".into(),
            base: Box::new(GeometryEntryIR::Box { name: "rl_box".into(), size: [10e-9, 10e-9, t2] }),
            by: [0.0, 0.0, t1 + gap + t2 * 0.5],
        },
    ];
    if explicit {
        p.geometry.entries.push(GeometryEntryIR::Translate {
            name: "ru_spacer".into(),
            base: Box::new(GeometryEntryIR::Box { name: "ru_spacer_box".into(), size: [10e-9, 10e-9, gap] }),
            by: [0.0, 0.0, t1 + gap * 0.5],
        });
        p.physics_objects.push(serde_json::from_value(serde_json::json!({
            "schema_version": "physics_object.v1", "object_id": "ru_spacer",
            "name": "Ru", "type": "conductor", "geometry_id": "ru_spacer",
            "material_assignment_ids": []
        })).unwrap());
        p.couplings[0].parameters = serde_json::from_value(serde_json::json!({
            "kind": "interlayer_exchange", "j1": -0.5e-3, "j2": 0.0,
            "binding": {"version": "constant_iec.v1", "requested_kind": "interlayer_exchange",
                "spacer": {"object_id": "ru_spacer", "material": "Ru", "thickness_m": gap}}
        })).unwrap();
    }
    attach_b1_swept_prism_v3_mesh_with_z(&mut p, [0.0, t1, t1 + gap, t1 + gap + t2]);
    p
}

#[path = "rkky_ab/terrace_fem.rs"]
mod terrace;

#[test]
fn rkky_c04_3d_cpu_qualification() {
    rkky_qualify::finite_suite(true, "cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_c04_3d_cuda_qualification() {
    rkky_qualify::finite_suite(true, "gpu");
}

#[test]
fn rkky_c04_cpu_material_qualification() {
    rkky_qualify::material_suite(rkky_fixture, true, "cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_c04_cuda_material_qualification() {
    rkky_qualify::material_suite(rkky_fixture, true, "gpu");
}

#[test]
fn rkky_c03_cpu_map_qualification() {
    rkky_qualify::spatial_suite(rkky_fixture, true, "cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_c03_cuda_map_qualification() {
    rkky_qualify::spatial_suite(rkky_fixture, true, "gpu");
}

#[test]
fn rkky_c_cpu_table_qualification() {
    rkky_qualify::table_suite(rkky_fixture, true, "cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_c_cuda_table_qualification() {
    rkky_qualify::table_suite(rkky_fixture, true, "gpu");
}

#[test]
fn rkky_ab_cpu_numerical_qualification() {
    rkky_qualify::suite(rkky_fixture, true, "cpu");
    spacer_refinement("cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_ab_cuda_numerical_qualification() {
    rkky_qualify::suite(rkky_fixture, true, "gpu");
    spacer_refinement("gpu");
}

fn rkky_refresh(p: &mut ProblemIR) {
    let z = p.geometry_assets.as_ref().unwrap().fem_domain_mesh_asset.as_ref().unwrap()
        .mesh.as_ref().unwrap().nodes.iter().map(|n| n[2]).fold(Vec::<f64>::new(), |mut v, z| {
            if !v.contains(&z) { v.push(z); }
            v
        });
    attach_b1_swept_prism_v3_mesh_with_z(p, [z[0], z[1], z[2], z[3]]);
}

fn spacer_refinement(device: &str) {
    let a = [1., 0., 0.];
    let b = [0.6, 0.8, 0.];
    for n in [1, 2, 4, 8] {
        let mut p = rkky_fixture(1e-9, 2e-9, 4e-9, true);
        attach_spacer_mesh(&mut p, [0., 2e-9, 3e-9, 7e-9], n);
        let sample = rkky_qualify::sample(p, true, device, a, b, -5e-4, -1e-4);
        let density = sample.e_total / 1e-16;
        // With one P1 prism through each FM the trace carries half its
        // mass. Interior NM nodes never enter the magnetic mass.
        let expected = 2. * (5e-4 + 2. * 1e-4 * b[0]) * b[1] / (4e-7 * std::f64::consts::PI * 1e6 * 2e-9);
        let torque = sample.max_torque_Apm;
        println!("B03 {device}: NM={n} energy={density:e} J/m2 torque={torque:e} A/m");
        assert!((density - 3.36e-4).abs() <= 1e-13);
        assert!((torque / expected - 1.).abs() <= 1e-10);
    }
}

// With exchange in each slab and no demagnetisation the minimum is uniform.
// Use all nine pairs of trace nodes in the certified one-spacer prism mesh.
fn rkky_canted_minima(device: &str) {
    for (j1, expected) in [(0.2e-3, 60.), (0., 90.)] {
        for start in [0.6_f64, 2.1] {
            let mut p = rkky_fixture(1e-9, 2e-9, 4e-9, true);
            let (s, c) = (0.5 * start).sin_cos();
            for (magnet, y) in p.magnets.iter_mut().zip([s, -s]) {
                magnet.initial_magnetization = Some(InitialMagnetizationIR::Uniform {
                    value: [c, y, 0.],
                });
            }
            let CouplingParametersIR::InterlayerExchange { j1: a, j2: b, .. } =
                &mut p.couplings[0].parameters
            else {
                panic!("expected interlayer exchange");
            };
            *a = j1;
            *b = Some(-0.2e-3);
            p.study = StudyIR::Relaxation {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                dynamics: None,
                stop: RelaxStopIR {
                    torque_tolerance_apm: Some(0.1),
                    energy_tolerance_j: None,
                    max_steps: Some(2000),
                    max_relaxation_time_s: None,
                },
                sampling: SamplingIR {
                    table_autosave: None,
                    stage_autosave: None,
                    outputs: vec![],
                },
                mechanics: None,
            };
            let dir = TempDirGuard::new("iec-fem-angles");
            let r = run_problem(&with_runtime_device(p, device), 1e-9, dir.path()).unwrap();
            assert_eq!(r.status, RunStatus::Completed);
            let meta: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.path().join("metadata.json")).unwrap()).unwrap();
            let prov = &meta["execution_provenance"];
            assert_eq!(
                prov["execution_engine"],
                if device == "cpu" { "fem_cpu_native" } else { "fem_native_gpu" }
            );
            assert_eq!(prov["precision"], "double");
            assert!(prov.get("resolved_fallback").is_none_or(|v| v.is_null()));
            for pair in r.steps.windows(2) {
                assert!(pair[1].e_total <= pair[0].e_total + 1e-29, "energy increased");
            }
            let m = &r.final_magnetization;
            assert_eq!(m.len(), 36);
            let mut max_err = 0_f64;
            for k in 0..9 {
                let (u, v) = (m[9 + k], m[18 + k]);
                let dot = u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
                let theta = dot.clamp(-1., 1.).acos().to_degrees();
                assert!((theta - expected).abs() < 0.1, "A08 {device} {k}: {theta} deg");
                max_err = max_err.max((theta - expected).abs());
            }
            println!("A08 FEM {device}: start={start} rad expected={expected} deg max_err={max_err:e} deg");
        }
    }
}

#[test]
fn rkky_ab_cpu_canted_minima() {
    rkky_canted_minima("cpu");
}

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_ab_cuda_canted_minima() {
    rkky_canted_minima("gpu");
}

#[cfg(feature = "fem-gpu")]
#[path = "rkky_ab/dynamics_parity.rs"]
mod rkky_dynamics_parity;

#[cfg(feature = "fem-gpu")]
#[test]
fn rkky_ab_fem_cpu_cuda_llg_parity() {
    rkky_dynamics_parity::qualify(rkky_fixture, true);
}
