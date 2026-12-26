#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::mtj::{
    ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED, ERR_MTJ_BROKEN_H1_UNIMPLEMENTED,
    ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN,
};
use fullmag_plan::plan;
use fullmag_runner::{is_native_fem_cpu_available, run_problem, RunResult, RunStatus};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m22c-{tag}-{}-{seq}",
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

fn attach_split_two_layer_prism_v3_mesh(ir: &mut ProblemIR, l1: f64, l2: f64) {
    // 20 nm x 20 nm square pillar split across z = l1:
    // nodes 0..8 belong to "rl" (marker 1), nodes 8..16 belong to "fl" (marker 2).
    let half_w = 10.0e-9;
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
            // Bottom rl cap (2 tri3, exterior marker 2)
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            // Split barrier Gamma_MgO minus (2 tri3, marker 102) & plus (2 tri3, marker 103)
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            // Top fl cap (2 tri3, exterior marker 2)
            FemFacetTypeIR::Tri3,
            FemFacetTypeIR::Tri3,
            // Sidewalls (8 quad4, exterior marker 2)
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
            // Bottom rl
            0, 2, 1, 0, 3, 2,
            // Barrier minus (rl top)
            4, 5, 6, 4, 6, 7,
            // Barrier plus (fl bottom)
            8, 9, 10, 8, 10, 11,
            // Top fl
            12, 13, 14, 12, 14, 15,
            // rl sidewalls
            0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7,
            // fl sidewalls
            8, 9, 13, 12, 9, 10, 14, 13, 10, 11, 15, 14, 11, 8, 12, 15,
        ],
        global_ordinals: (0..16).collect(),
    };

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m22c-split-two-layer".to_string(),
        nodes,
        cells,
        element_markers: vec![1, 1, 2, 2],
        facets,
        boundary_markers: vec![2, 2, 102, 102, 103, 103, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2],
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: std::collections::HashMap::new(),
    };

    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nodes_rl: BTreeSet<u32> = (0..8).collect();
    let nodes_fl: BTreeSet<u32> = (8..16).collect();
    let nod_rl = mixed_v3_node_order_digest(&nodes_rl);
    let nod_fl = mixed_v3_node_order_digest(&nodes_fl);
    let eod_rl = mixed_v3_element_order_digest(&[0, 1]);
    let eod_fl = mixed_v3_element_order_digest(&[2, 3]);

    let mut all_d = Vec::new();
    let mut all_s = Vec::new();
    let mut v_rl = 0.0;
    let mut v_fl = 0.0;
    for cell_idx in 0..4 {
        let pts: Vec<[f64; 3]> = mesh
            .cells
            .item_nodes(cell_idx)
            .unwrap()
            .iter()
            .map(|&n| mesh.nodes[n as usize])
            .collect();
        let (d, s, v) = prism6_jacobians_and_volume(&pts);
        all_d.extend(d);
        all_s.extend(s);
        if cell_idx < 2 {
            v_rl += v;
        } else {
            v_fl += v;
        }
    }
    let jmin = all_d.iter().copied().min_by(f64::total_cmp).unwrap();
    let sjmin = all_s.iter().copied().min_by(f64::total_cmp).unwrap();
    all_s.sort_by(f64::total_cmp);
    let sjp05 = all_s[((all_s.len() - 1) * 5) / 100];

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
    gamma_mgo.interface_topology_digest =
        mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let make_mat = |object_id: &str, nod: &str, eod: &str, marker: u32, mat: &MaterialIR| {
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
                ("Ku1".to_string(), serde_json::json!(0.0)),
                ("anisotropy_axis".to_string(), serde_json::json!([0.0, 0.0, 1.0])),
            ]),
        };
        field.field_digest =
            mixed_v3_body_material_field_digest(&field, "v3", &topo, marker, marker).unwrap();
        field
    };

    let ties = vec![[4, 8], [5, 9], [6, 10], [7, 11]];
    let ties_digest = mixed_v3_scalar_tie_pairs_digest(&ties);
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
                cell_family_counts: BTreeMap::from([("prism6".to_string(), 2)]),
                node_count: 8,
                element_count: 2,
                volume_m3: v_rl,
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
                cell_family_counts: BTreeMap::from([("prism6".to_string(), 2)]),
                node_count: 8,
                element_count: 2,
                volume_m3: v_fl,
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
            make_mat("rl", &nod_rl, &eod_rl, 1, &ir.materials[0]),
            make_mat("fl", &nod_fl, &eod_fl, 2, &ir.materials[1]),
        ],
        scalar_potential_tie_pairs: ties,
        scalar_potential_tie_pairs_digest: Some(ties_digest),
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
        jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
        scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
        magnetic_volume_m3: v_rl + v_fl,
        expected_magnetic_volume_m3: v_rl + v_fl,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: v_rl + v_fl,
        expected_shared_domain_volume_m3: v_rl + v_fl,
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
            ("1".to_string(), BTreeMap::from([("prism6".to_string(), 2)])),
            ("2".to_string(), BTreeMap::from([("prism6".to_string(), 2)])),
        ]),
        cell_family_counts_by_part: BTreeMap::from([(
            "magnetic".to_string(),
            BTreeMap::from([("prism6".to_string(), 4)]),
        )]),
        facet_family_counts_by_role_marker: BTreeMap::from([
            (
                "exterior:2".to_string(),
                BTreeMap::from([("quad4".to_string(), 8), ("tri3".to_string(), 4)]),
            ),
            (
                "material_interface:102".to_string(),
                BTreeMap::from([("tri3".to_string(), 2)]),
            ),
            (
                "material_interface:103".to_string(),
                BTreeMap::from([("tri3".to_string(), 2)]),
            ),
        ]),
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("M2.2c 2x2 split prism6 v3 certificate must validate");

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

#[derive(Clone)]
struct StackConfig {
    l1: f64,
    l2: f64,
    mgo_gap: f64,
    a_ex: f64,
    alpha_rl: f64,
    alpha_fl: f64,
    m0_rl: [f64; 3],
    m0_fl: [f64; 3],
    zeeman_b: [f64; 3],
    bias_v: f64,
    vcma_xi: f64,
    k_s: f64,
    a1: f64,
    a2: f64,
    b0: f64,
    b1: f64,
    b2: f64,
    bdr_c1_p: f64,
    bdr_c2_p: f64,
    bdr_c1_ap: f64,
    bdr_c2_ap: f64,
    v_half: Option<f64>,
    reaction_on_reference: bool,
    v_breakdown: f64,
    breakdown_policy: TunnelBreakdownPolicyIR,
    refresh_mode: TunnelRefreshModeIR,
    refresh_epsilon_m: Option<f64>,
    integrator: &'static str,
    dt_s: Option<f64>,
    adaptive: Option<AdaptiveTimeStepIR>,
}

impl Default for StackConfig {
    fn default() -> Self {
        Self {
            l1: 2.0e-9,
            l2: 1.6e-9,
            mgo_gap: 1.0e-9,
            a_ex: 1.5e-11,
            alpha_rl: 0.02,
            alpha_fl: 0.03,
            m0_rl: normalize3([0.15, 0.92, -0.36]),
            m0_fl: normalize3([0.62, -0.35, 0.70]),
            zeeman_b: [0.015, -0.020, 0.010],
            bias_v: 0.35,
            vcma_xi: -40.0e-15,
            k_s: 1.0e-4,
            a1: 1.2e-4,
            a2: 1.5e-5,
            b0: -1.5e-4,
            b1: 2.5e-5,
            b2: 4.0e-5,
            bdr_c1_p: 0.08,
            bdr_c2_p: 0.40,
            bdr_c1_ap: -0.04,
            bdr_c2_ap: 0.30,
            v_half: Some(0.55),
            reaction_on_reference: true,
            v_breakdown: 1.5,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            integrator: "rk4",
            dt_s: Some(2.0e-14),
            adaptive: None,
        }
    }
}

fn build_two_layer_problem(cfg: &StackConfig, fem: bool) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m22c_two_layer".to_string();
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
    let z_fl_center = if fem {
        cfg.l1 + 0.5 * cfg.l2
    } else {
        cfg.l1 + cfg.mgo_gap + 0.5 * cfg.l2
    };
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, cfg.l1],
                }),
                by: [0.0, 0.0, 0.5 * cfg.l1],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, cfg.l2],
                }),
                by: [0.0, 0.0, z_fl_center],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "CoFeB_RL".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: cfg.a_ex,
            damping: cfg.alpha_rl,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB_FL".to_string(),
            saturation_magnetisation: 0.95e6,
            exchange_stiffness: cfg.a_ex,
            damping: cfg.alpha_fl,
            ..Default::default()
        },
    ];
    ir.magnets = vec![
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB_RL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform { value: cfg.m0_rl }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform { value: cfg.m0_fl }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman { b: cfg.zeeman_b },
    ];
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cpu", "device_index": 0}),
    );
    ir.study = StudyIR::TimeEvolution {
        dynamics: DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: cfg.integrator.to_string(),
            fixed_timestep: cfg.dt_s,
            adaptive_timestep: cfg.adaptive.clone(),
            field_refresh: None,
            mechanics: None,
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

    if cfg.k_s != 0.0 || cfg.vcma_xi != 0.0 {
        ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
            id: "ipma_fl".to_string(),
            schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
            formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::AxialCap {
                object_id: "fl".to_string(),
                cap: AxialCapSelectorIR::Bottom,
            },
            k_s: cfg.k_s,
            vcma_xi: cfg.vcma_xi,
            barrier_thickness: Some(cfg.mgo_gap),
            normal: [0.0, 0.0, 1.0],
            tunnel_barrier_id: (cfg.vcma_xi != 0.0).then(|| "mgo".to_string()),
            enabled: true,
        }];
    }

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
        tmr_0: Some(1.5),
        g_p: None,
        g_ap: None,
        v_half: cfg.v_half,
        bdr_c1_p: cfg.bdr_c1_p,
        bdr_c2_p: cfg.bdr_c2_p,
        bdr_c1_ap: cfg.bdr_c1_ap,
        bdr_c2_ap: cfg.bdr_c2_ap,
        torkance_dl_a1: cfg.a1,
        torkance_dl_a2: cfg.a2,
        torkance_fl_b0: cfg.b0,
        torkance_fl_b1: cfg.b1,
        torkance_fl_b2: cfg.b2,
        v_breakdown: cfg.v_breakdown,
        breakdown_policy: cfg.breakdown_policy,
        refresh_mode: cfg.refresh_mode,
        refresh_epsilon_m: cfg.refresh_epsilon_m,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(cfg.mgo_gap),
        reaction_on_reference: cfg.reaction_on_reference,
        enabled: true,
    }];
    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "mtj_charge".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([0.0, 0.0, 0.0]),
        solve_region: None,
        conductivity_s_per_m: Some(2.0e6),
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

    if fem {
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: None,
            fem: Some(
                serde_json::from_value(serde_json::json!({"order": 1, "hmax": 10.0e-9}))
                    .expect("valid FemHintsIR"),
            ),
            hybrid: None,
        });
        ir.problem_meta.runtime_metadata.insert(
            "mtj_terminal_potentials_v".to_string(),
            serde_json::json!(cfg.bias_v),
        );
        attach_split_two_layer_prism_v3_mesh(&mut ir, cfg.l1, cfg.l2);
    } else {
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [10.0e-9, 10.0e-9, cfg.l1],
                default_cell: Some([10.0e-9, 10.0e-9, cfg.l1]),
                per_magnet: Some(BTreeMap::from([
                    (
                        "rl".to_string(),
                        FdmGridHintsIR {
                            cell: [10.0e-9, 10.0e-9, cfg.l1],
                        },
                    ),
                    (
                        "fl".to_string(),
                        FdmGridHintsIR {
                            cell: [10.0e-9, 10.0e-9, cfg.l2],
                        },
                    ),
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
        ir.external_circuits = vec![ExternalCircuitIR {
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
            dc_bias_current: 0.0,
            dc_bias_voltage: Some(cfg.bias_v),
            dc_envelope: None,
            rf_power_dbm: None,
            rf_frequency_hz: None,
            rf_phase_rad: 0.0,
            field_line_drive: None,
            enabled: true,
        }];
    }
    ir
}

fn average_slice(vals: &[[f64; 3]]) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for v in vals {
        sum[0] += v[0];
        sum[1] += v[1];
        sum[2] += v[2];
    }
    let inv = 1.0 / (vals.len() as f64);
    [sum[0] * inv, sum[1] * inv, sum[2] * inv]
}

fn max_vec3_diff(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b.iter())
        .flat_map(|(x, y)| [(x[0] - y[0]).abs(), (x[1] - y[1]).abs(), (x[2] - y[2]).abs()])
        .fold(0.0_f64, f64::max)
}

fn vec3_inf_diff(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0])
        .abs()
        .max((a[1] - b[1]).abs())
        .max((a[2] - b[2]).abs())
}

fn layer_averages_from_result(res: &RunResult, expected_fdm: bool) -> ([f64; 3], [f64; 3]) {
    if expected_fdm {
        // 2x2x1 cells per layer -> 4 cells RL then 4 cells FL
        assert_eq!(res.final_magnetization.len(), 8);
        (
            average_slice(&res.final_magnetization[0..4]),
            average_slice(&res.final_magnetization[4..8]),
        )
    } else {
        assert_eq!(res.final_magnetization.len(), 16);
        (
            average_slice(&res.final_magnetization[0..8]),
            average_slice(&res.final_magnetization[8..16]),
        )
    }
}

#[test]
fn mtj_m2_2c_gate1_zero_bias_b0_equals_iec_and_reaction_on_reference() {
    if !is_native_fem_cpu_available() {
        return;
    }
    let j1 = -0.65e-3;
    let until_s = 5.0e-13;
    let dt_s = 2.0e-14;

    // 1. Zero-bias b0 = -J1 equivalence with heterogeneous Ms_RL != Ms_FL and L1 != L2
    let mut cfg_iec = StackConfig {
        a_ex: 1.5e-11,
        zeeman_b: [0.02, -0.015, 0.01],
        bias_v: 0.0,
        vcma_xi: 0.0,
        k_s: 0.0,
        a1: 0.0,
        a2: 0.0,
        b0: 0.0,
        b1: 0.0,
        b2: 0.0,
        dt_s: Some(dt_s),
        ..Default::default()
    };
    let mut ir_iec = build_two_layer_problem(&cfg_iec, true);
    ir_iec.tunnel_barriers.clear();
    ir_iec.current_modules.clear();
    ir_iec.spin_torque_modules.clear();
    ir_iec.problem_meta.runtime_metadata.remove("mtj_terminal_potentials_v");
    ir_iec.couplings = vec![CouplingIR {
        coupling_id: "iec_mgo".to_string(),
        kind: CouplingKindIR::InterlayerExchange,
        source: CouplingEndpointIR::Surface {
            object: "rl".to_string(),
            selector: "auto_facing".to_string(),
        },
        target: CouplingEndpointIR::Surface {
            object: "fl".to_string(),
            selector: "auto_facing".to_string(),
        },
        enabled: true,
        parameters: CouplingParametersIR::InterlayerExchange { j1, j2: None, binding: None },
        capability_policy: CouplingCapabilityPolicyIR::RequireRuntime,
    }];

    cfg_iec.b0 = -j1;
    let ir_b0 = build_two_layer_problem(&cfg_iec, true);

    let d_iec = TempDirGuard::new("gate1-iec");
    let d_b0 = TempDirGuard::new("gate1-b0");
    let res_iec = run_problem(&ir_iec, until_s, d_iec.path()).expect("FEM IEC reference failed");
    let res_b0 = run_problem(&ir_b0, until_s, d_b0.path()).expect("FEM b0=-J1 run failed");

    let diff_b0 = max_vec3_diff(&res_iec.final_magnetization, &res_b0.final_magnetization);
    let move_rl = vec3_inf_diff(
        average_slice(&res_b0.final_magnetization[0..8]),
        cfg_iec.m0_rl,
    );
    let move_fl = vec3_inf_diff(
        average_slice(&res_b0.final_magnetization[8..16]),
        cfg_iec.m0_fl,
    );
    assert!(move_rl > 1.0e-4 && move_fl > 1.0e-4);
    assert!(
        diff_b0 < 1.0e-10,
        "Gate 1 zero-bias b0=-J1 mismatch vs InterlayerExchange: {diff_b0:.3e}"
    );

    // 2. reaction_on_reference=false vs true isolation check (a_ex=0, no Zeeman/iPMA)
    let cfg_no_react = StackConfig {
        a_ex: 0.0,
        zeeman_b: [0.0, 0.0, 0.0],
        bias_v: 0.35,
        vcma_xi: 0.0,
        k_s: 0.0,
        a1: 1.2e-4,
        a2: 0.0,
        b0: 0.0,
        b1: 0.0,
        b2: 0.0,
        reaction_on_reference: false,
        dt_s: Some(dt_s),
        ..Default::default()
    };
    let ir_no_react = build_two_layer_problem(&cfg_no_react, true);
    let mut cfg_react = cfg_no_react.clone();
    cfg_react.reaction_on_reference = true;
    let ir_react = build_two_layer_problem(&cfg_react, true);

    let d_nr = TempDirGuard::new("gate1-no-react");
    let d_yr = TempDirGuard::new("gate1-react");
    let res_nr = run_problem(&ir_no_react, until_s, d_nr.path()).expect("reaction=false run");
    let res_yr = run_problem(&ir_react, until_s, d_yr.path()).expect("reaction=true run");

    let rl_nr_drift = res_nr.final_magnetization[0..8]
        .iter()
        .map(|&m| vec3_inf_diff(m, cfg_no_react.m0_rl))
        .fold(0.0_f64, f64::max);
    let fl_nr_move = res_nr.final_magnetization[8..12]
        .iter()
        .map(|&m| vec3_inf_diff(m, cfg_no_react.m0_fl))
        .fold(0.0_f64, f64::max);
    let rl_yr_move = res_yr.final_magnetization[4..8]
        .iter()
        .map(|&m| vec3_inf_diff(m, cfg_react.m0_rl))
        .fold(0.0_f64, f64::max);

    assert!(
        rl_nr_drift < 1.0e-14,
        "reaction_on_reference=false must leave RL untouched, drift={rl_nr_drift:.3e}"
    );
    assert!(
        fl_nr_move > 1.0e-4,
        "reaction_on_reference=false must still drive FL barrier nodes, move={fl_nr_move:.3e}"
    );
    assert!(
        rl_yr_move > 1.0e-4,
        "reaction_on_reference=true must drive RL barrier nodes, move={rl_yr_move:.3e}"
    );
}

#[test]
fn mtj_m2_2c_gate2_dynamic_parity_fem_cpu_vs_fdm_m12_cpu() {
    if !is_native_fem_cpu_available() {
        return;
    }

    // Stiff through-thickness exchange makes 2-z-node FEM match 1-z-cell FDM FVM closely
    // while keeping explicit RK4 comfortably inside FEM-CPU-NUM-002 stability.
    let mut cfg = StackConfig {
        a_ex: 8.0e-11,
        dt_s: Some(5.0e-15),
        ..Default::default()
    };
    let until_s = 1.5e-12;

    let mut bias_trajectories = Vec::new();
    for bias in [0.35_f64, -0.35_f64] {
        cfg.bias_v = bias;
        let ir_fem = build_two_layer_problem(&cfg, true);
        let ir_fdm = build_two_layer_problem(&cfg, false);

        let d_fem = TempDirGuard::new("gate2-fem");
        let d_fdm = TempDirGuard::new("gate2-fdm");
        let res_fem = run_problem(&ir_fem, until_s, d_fem.path())
            .unwrap_or_else(|e| panic!("FEM CPU V={bias} failed: {}", e.message));
        let res_fdm = run_problem(&ir_fdm, until_s, d_fdm.path())
            .unwrap_or_else(|e| panic!("FDM M1.2 CPU V={bias} failed: {}", e.message));

        assert_eq!(res_fem.status, RunStatus::Completed);
        assert_eq!(res_fdm.status, RunStatus::Completed);

        let (fem_rl, fem_fl) = layer_averages_from_result(&res_fem, false);
        let (fdm_rl, fdm_fl) = layer_averages_from_result(&res_fdm, true);

        let diff_rl = vec3_inf_diff(fem_rl, fdm_rl);
        let diff_fl = vec3_inf_diff(fem_fl, fdm_fl);
        eprintln!(
            "Gate 2 V={bias:+.2} V: diff_rl={diff_rl:.3e} diff_fl={diff_fl:.3e} fem_fl={fem_fl:?} fdm_fl={fdm_fl:?}"
        );
        assert!(
            vec3_inf_diff(fem_fl, cfg.m0_fl) > 5.0e-3,
            "FL dynamics too small to test parity"
        );
        assert!(
            diff_rl < 5.0e-4 && diff_fl < 5.0e-4,
            "Gate 2 FEM vs FDM parity exceeded 5e-4 at V={bias}: rl={diff_rl:.3e}, fl={diff_fl:.3e}"
        );
        bias_trajectories.push((fem_rl, fem_fl));
    }

    let polarity_diff = vec3_inf_diff(bias_trajectories[0].1, bias_trajectories[1].1);
    assert!(
        polarity_diff > 1.0e-3,
        "Opposite biases must diverge measurably, diff={polarity_diff:.3e}"
    );

    // Dynamic VCMA control: vcma_xi = -40e-15 vs 0.0 on FEM CPU
    let mut cfg_no_vcma = cfg.clone();
    cfg_no_vcma.bias_v = 0.35;
    cfg_no_vcma.vcma_xi = 0.0;
    let d_nv = TempDirGuard::new("gate2-no-vcma");
    let res_nv =
        run_problem(&build_two_layer_problem(&cfg_no_vcma, true), until_s, d_nv.path())
            .expect("FEM no-VCMA control run failed");
    let (_, fem_fl_nv) = layer_averages_from_result(&res_nv, false);
    let vcma_shift = vec3_inf_diff(bias_trajectories[0].1, fem_fl_nv);
    assert!(
        vcma_shift > 1.0e-4,
        "Dynamic VCMA must measurably shift FEM FL dynamics: shift={vcma_shift:.3e}"
    );

    // Non-variational Relax with broken_h1_robin / dynamic VCMA must fail closed.
    let mut ir_relax = build_two_layer_problem(&cfg, true);
    ir_relax.study = StudyIR::Relaxation {
        algorithm: RelaxationAlgorithmIR::LlgOverdamped,
        dynamics: Some(DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "rk4".to_string(),
            fixed_timestep: Some(2.0e-14),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        }),
        stop: RelaxStopIR {
            torque_tolerance_apm: Some(1.0),
            energy_tolerance_j: None,
            max_steps: Some(100),
            max_relaxation_time_s: None,
        },
        sampling: SamplingIR {
            table_autosave: None,
            stage_autosave: None,
            outputs: Vec::new(),
        },
        mechanics: None,
    };
    let err = plan(&ir_relax).expect_err("FEM Relax with broken_h1_robin must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
        "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}, got {:?}",
        err.reasons
    );
}

#[test]
fn mtj_m2_2c_gate3_rk45_refresh_modes_and_breakdown_policies() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let until_s = 5.0e-13;

    // 1. Adaptive RK45 vs fixed-step RK4 reference (with BDR + dynamic VCMA + STT)
    let cfg_rk4 = StackConfig {
        integrator: "rk4",
        dt_s: Some(1.0e-14),
        adaptive: None,
        ..Default::default()
    };
    let cfg_rk45 = StackConfig {
        integrator: "rk45",
        dt_s: None,
        adaptive: Some(AdaptiveTimeStepIR {
            tolerance_mode: AdaptiveToleranceModeIR::MaxError,
            atol: 1.0e-7,
            rtol: 0.0,
            dt_initial: Some(1.0e-14),
            dt_min: 1.0e-16,
            dt_max: Some(5.0e-14),
            safety: 0.9,
            growth_limit: 2.5,
            shrink_limit: 0.2,
            max_spin_rotation: None,
            norm_tolerance: None,
        }),
        ..Default::default()
    };
    let d_rk4 = TempDirGuard::new("gate3-rk4");
    let d_rk45 = TempDirGuard::new("gate3-rk45");
    let r_rk4 = run_problem(&build_two_layer_problem(&cfg_rk4, true), until_s, d_rk4.path())
        .expect("FEM RK4 reference failed");
    let r_rk45 = run_problem(&build_two_layer_problem(&cfg_rk45, true), until_s, d_rk45.path())
        .expect("FEM RK45 adaptive run failed");
    assert_eq!(r_rk45.status, RunStatus::Completed);
    let rk_diff = max_vec3_diff(&r_rk4.final_magnetization, &r_rk45.final_magnetization);
    assert!(
        rk_diff < 1.0e-5,
        "Gate 3 RK45 vs RK4 mismatch: {rk_diff:.3e}"
    );

    // 2. Refresh modes on linear barrier
    let cfg_per = StackConfig {
        bdr_c1_p: 0.0,
        bdr_c2_p: 0.0,
        bdr_c1_ap: 0.0,
        bdr_c2_ap: 0.0,
        v_half: None,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        ..Default::default()
    };
    let cfg_lin = StackConfig {
        refresh_mode: TunnelRefreshModeIR::UnitBiasLinearScaling,
        ..cfg_per.clone()
    };
    let cfg_thr = StackConfig {
        refresh_mode: TunnelRefreshModeIR::MagnetizationThreshold,
        refresh_epsilon_m: Some(1.0e-3),
        ..cfg_per.clone()
    };
    let d_per = TempDirGuard::new("gate3-per");
    let d_lin = TempDirGuard::new("gate3-lin");
    let d_thr = TempDirGuard::new("gate3-thr");
    let r_per = run_problem(&build_two_layer_problem(&cfg_per, true), until_s, d_per.path())
        .expect("PerRkStage failed");
    let r_lin = run_problem(&build_two_layer_problem(&cfg_lin, true), until_s, d_lin.path())
        .expect("UnitBiasLinearScaling failed");
    let r_thr = run_problem(&build_two_layer_problem(&cfg_thr, true), until_s, d_thr.path())
        .expect("MagnetizationThreshold failed");

    let lin_diff = max_vec3_diff(&r_per.final_magnetization, &r_lin.final_magnetization);
    assert!(
        lin_diff < 1.0e-10,
        "UnitBiasLinearScaling vs PerRkStage mismatch on linear barrier: {lin_diff:.3e}"
    );
    let thr_diff = max_vec3_diff(&r_per.final_magnetization, &r_thr.final_magnetization);
    assert!(
        thr_diff < 5.0e-4,
        "MagnetizationThreshold vs PerRkStage mismatch: {thr_diff:.3e}"
    );

    // 3. Breakdown policy: AbortStage vs WarnAndRecord
    let cfg_abort = StackConfig {
        bias_v: 0.50,
        v_breakdown: 0.25,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        ..Default::default()
    };
    let d_abort = TempDirGuard::new("gate3-abort");
    let err = run_problem(
        &build_two_layer_problem(&cfg_abort, true),
        until_s,
        d_abort.path(),
    )
    .expect_err("AbortStage must fail when |dPhi| > v_breakdown");
    assert!(
        err.message.contains(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED),
        "expected {ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED}, got: {}",
        err.message
    );

    let cfg_warn = StackConfig {
        breakdown_policy: TunnelBreakdownPolicyIR::WarnAndRecord,
        ..cfg_abort.clone()
    };
    let d_warn = TempDirGuard::new("gate3-warn");
    let r_warn = run_problem(
        &build_two_layer_problem(&cfg_warn, true),
        until_s,
        d_warn.path(),
    )
    .expect("WarnAndRecord must complete");
    assert_eq!(r_warn.status, RunStatus::Completed);
}

#[test]
fn mtj_m2_2c_gate4_fem_gpu_strict_fail_closed() {
    let mut ir = build_two_layer_problem(&StackConfig::default(), true);
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );

    let planned = plan(&ir).expect("FEM GPU FP64 broken_h1_robin must plan in M2.2e");
    let BackendPlanIR::Fem(fem_plan) = planned.backend_plan else {
        panic!("expected FEM plan");
    };
    assert_eq!(
        fem_plan
            .mtj_interfaces
            .expect("mtj_interfaces")
            .tunnel_transport
            .expect("tunnel_transport")
            .engine,
        "fem_charge_tunnel_robin_cudss_cuda_v1"
    );

    let mut fp32 = ir;
    fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err = plan(&fp32).expect_err("FEM GPU FP32 broken_h1_robin must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err.reasons
    );

    let dir = TempDirGuard::new("gate4-gpu-fail");
    let run_err = run_problem(&fp32, 1.0e-13, dir.path())
        .expect_err("run_problem on FEM GPU FP32 must fail closed without CPU fallback");
    assert!(
        run_err
            .message
            .contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN),
        "unexpected run_problem error: {}",
        run_err.message
    );
}
