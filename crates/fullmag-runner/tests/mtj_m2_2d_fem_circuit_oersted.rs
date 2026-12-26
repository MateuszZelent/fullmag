#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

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
use fullmag_runner::{is_native_fem_cpu_available, run_problem, RunResult, RunStatus};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m22d1-{tag}-{}-{seq}",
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
        mesh_name: "fem-m22d1-split-two-layer".to_string(),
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
        .expect("M2.2d1 2x2 split prism6 v3 certificate must validate");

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
struct TwoLayerCircuitConfig {
    l1: f64,
    l2: f64,
    mgo_gap: f64,
    a_ex: f64,
    ra_p: f64,
    sigma_s_per_m: f64,
    with_oersted: bool,
    torkances: [f64; 5], // a1, a2, b0, b1, b2
    vcma_xi: f64,
    k_s: f64,
    v_half: Option<f64>,
    bdr_coeffs: [f64; 4], // c1_p, c2_p, c1_ap, c2_ap
    v_breakdown: f64,
    breakdown_policy: TunnelBreakdownPolicyIR,
    integrator: &'static str,
    dt_s: Option<f64>,
    adaptive: Option<AdaptiveTimeStepIR>,
    outputs: Vec<OutputIR>,
}

impl Default for TwoLayerCircuitConfig {
    fn default() -> Self {
        Self {
            l1: 2.0e-9,
            l2: 1.6e-9,
            mgo_gap: 1.0e-9,
            a_ex: 8.0e-11,
            ra_p: 8.0e-12,
            sigma_s_per_m: 1.0e7,
            with_oersted: false,
            torkances: [1.2e-4, 1.5e-5, 0.0, 2.5e-5, 4.0e-5],
            vcma_xi: -35.0e-15,
            k_s: 1.0e-4,
            v_half: Some(0.55),
            bdr_coeffs: [0.08, 0.40, -0.04, 0.30],
            v_breakdown: 1.5,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            integrator: "rk4",
            dt_s: Some(5.0e-15),
            adaptive: None,
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: 1.0e-12,
            }],
        }
    }
}

fn build_problem(cfg: &TwoLayerCircuitConfig, circuit: Option<ExternalCircuitIR>, fem: bool) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m22d1_two_layer".to_string();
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
            damping: 0.02,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB_FL".to_string(),
            saturation_magnetisation: 0.95e6,
            exchange_stiffness: cfg.a_ex,
            damping: 0.03,
            ..Default::default()
        },
    ];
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
    if cfg.with_oersted {
        ir.energy_terms.push(EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        });
    }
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
            outputs: cfg.outputs.clone(),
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
        ra_p: Some(cfg.ra_p),
        tmr_0: Some(1.5),
        g_p: None,
        g_ap: None,
        v_half: cfg.v_half,
        bdr_c1_p: cfg.bdr_coeffs[0],
        bdr_c2_p: cfg.bdr_coeffs[1],
        bdr_c1_ap: cfg.bdr_coeffs[2],
        bdr_c2_ap: cfg.bdr_coeffs[3],
        torkance_dl_a1: cfg.torkances[0],
        torkance_dl_a2: cfg.torkances[1],
        torkance_fl_b0: cfg.torkances[2],
        torkance_fl_b1: cfg.torkances[3],
        torkance_fl_b2: cfg.torkances[4],
        v_breakdown: cfg.v_breakdown,
        breakdown_policy: cfg.breakdown_policy,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(cfg.mgo_gap),
        reaction_on_reference: true,
        enabled: true,
    }];
    ir.current_modules = vec![CurrentModuleIR::CurrentTransport {
        name: "mtj_charge".to_string(),
        model: CurrentTransportModelIR::PrescribedDensity,
        current_density: Some([0.0, 0.0, 0.0]),
        solve_region: None,
        conductivity_s_per_m: Some(cfg.sigma_s_per_m),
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
    if let Some(circ) = circuit {
        ir.external_circuits = vec![circ];
    }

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
    }
    ir
}

fn read_electrical_final(dir: &Path) -> serde_json::Value {
    let path = dir.join("mtj/electrical_final.v1.json");
    let raw = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!("missing MTJ final electrical artifact at {}: {e}", path.display())
    });
    serde_json::from_str(&raw).expect("parse mtj/electrical_final.v1.json")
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

fn vec3_inf_diff(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0])
        .abs()
        .max((a[1] - b[1]).abs())
        .max((a[2] - b[2]).abs())
}

fn layer_averages_from_result(res: &RunResult, expected_fdm: bool) -> ([f64; 3], [f64; 3]) {
    if expected_fdm {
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

fn assert_scalar_close(label: &str, lhs: f64, rhs: f64, rel_tol: f64, abs_tol: f64) {
    let scale = lhs.abs().max(rhs.abs());
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= rel_tol * scale + abs_tol,
        "{label}: fem={lhs:.12e} fdm={rhs:.12e} diff={diff:.3e} (rel_tol={rel_tol:.1e}, abs_tol={abs_tol:.1e})"
    );
}

fn circuit_4t_mode1() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_4t_dc".to_string(),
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
        dc_envelope: Some(
            serde_json::to_value(TimeEnvelopeIR::Constant { value: 1.0 })
                .expect("serialize constant TimeEnvelopeIR"),
        ),
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    }
}

fn circuit_4t_mode3_rf() -> ExternalCircuitIR {
    ExternalCircuitIR {
        id: "circ_4t_rf".to_string(),
        schema_version: "mtj_external_circuit.v1".to_string(),
        topology: ExternalCircuitTopologyIR::FourTerminal,
        tunnel_barrier_id: "mgo".to_string(),
        top_terminal_id: "top".to_string(),
        bottom_terminal_id: "bottom".to_string(),
        z0: 50.0,
        r_series: 0.0,
        r_shunt: Some(10_000.0),
        c_pad: 2.0e-15,
        l_field_line: 0.0,
        bias_tee_c: Some(10.0e-12),
        bias_tee_l: Some(2.0e-9),
        r_load: Some(500.0),
        dc_bias_current: 4.0e-5,
        dc_bias_voltage: None,
        dc_envelope: None,
        rf_power_dbm: Some(-5.0),
        rf_frequency_hz: Some(5.0e9),
        rf_phase_rad: 0.35,
        field_line_drive: None,
        enabled: true,
    }
}

fn circuit_2t_fl() -> ExternalCircuitIR {
    ExternalCircuitIR {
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
    }
}

fn circuit_series_rectenna() -> ExternalCircuitIR {
    ExternalCircuitIR {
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
        bias_tee_c: None,
        bias_tee_l: None,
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
    }
}

#[test]
fn fem_m22d1_external_circuit_topologies_match_fdm_m12_cpu_parity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let until_s = 1.5e-12;
    let dt_s = 5.0e-15;
    let base_cfg = TwoLayerCircuitConfig {
        dt_s: Some(dt_s),
        ..Default::default()
    };

    for (tag, with_oersted, circ) in [
        ("4t-mode1-dc", false, circuit_4t_mode1()),
        ("4t-mode3-rf", false, circuit_4t_mode3_rf()),
        ("2tfl-oersted", true, circuit_2t_fl()),
        ("rectenna-rf", true, circuit_series_rectenna()),
    ] {
        let mut cfg = base_cfg.clone();
        cfg.with_oersted = with_oersted;
        let ir_fem = build_problem(&cfg, Some(circ.clone()), true);
        let ir_fdm = build_problem(&cfg, Some(circ.clone()), false);

        let d_fem = TempDirGuard::new(&format!("parity-{tag}-fem"));
        let d_fdm = TempDirGuard::new(&format!("parity-{tag}-fdm"));

        let res_fem = run_problem(&ir_fem, until_s, d_fem.path())
            .unwrap_or_else(|e| panic!("{tag}: FEM CPU failed: {}", e.message));
        let res_fdm = run_problem(&ir_fdm, until_s, d_fdm.path())
            .unwrap_or_else(|e| panic!("{tag}: FDM M1.2 CPU failed: {}", e.message));

        assert_eq!(res_fem.status, RunStatus::Completed);
        assert_eq!(res_fdm.status, RunStatus::Completed);

        let (fem_rl, fem_fl) = layer_averages_from_result(&res_fem, false);
        let (fdm_rl, fdm_fl) = layer_averages_from_result(&res_fdm, true);
        let diff_rl = vec3_inf_diff(fem_rl, fdm_rl);
        let diff_fl = vec3_inf_diff(fem_fl, fdm_fl);
        eprintln!("{tag}: diff_rl={diff_rl:.3e}, diff_fl={diff_fl:.3e}");
        assert!(
            diff_rl <= 2.0e-3 && diff_fl <= 2.0e-3,
            "{tag}: FEM vs FDM magnetization parity exceeded 2e-3: rl={diff_rl:.3e} fl={diff_fl:.3e}"
        );

        let e_fem = read_electrical_final(d_fem.path());
        let e_fdm = read_electrical_final(d_fdm.path());
        assert_eq!(e_fem["schema_version"], "mtj_electrical_final.v1");
        assert_eq!(e_fem["breakdown_triggered"], false);

        for key in [
            "v_mtj_v",
            "i_mtj_a",
            "i_field_line_a",
            "r_mtj_ohm",
            "g_mtj_s",
            "r_p_ref_ohm",
            "joule_power_w",
            "v_c_pad_v",
            "v_c_bias_tee_v",
            "i_l_bias_tee_a",
            "i_l_field_line_a",
            "lockin_v_dc_acc",
            "lockin_in_phase_acc",
            "lockin_quad_acc",
            "lockin_weight_s",
        ] {
            let fv = e_fem[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{tag}: FEM missing {key}"));
            let mv = e_fdm[key]
                .as_f64()
                .unwrap_or_else(|| panic!("{tag}: FDM missing {key}"));
            assert_scalar_close(&format!("{tag}:{key}"), fv, mv, 5.0e-3, 1.0e-12);
        }

        if circ.rf_power_dbm.is_some() {
            let w = e_fem["lockin_weight_s"].as_f64().unwrap();
            assert!(
                w > 1.0e-13,
                "{tag}: RF drive must accumulate positive lockin_weight_s, got {w}"
            );
        }
    }
}

#[test]
fn fem_m22d1_pillar_oersted_is_nonvariational_and_reverses_with_polarity() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let until_s = 3.0e-12;
    let dt_s = 5.0e-15;
    let make_oersted_ir = |current_a: f64, with_oersted: bool, dt_step: f64| {
        let cfg = TwoLayerCircuitConfig {
            ra_p: 5.0e-14,
            sigma_s_per_m: 1.0e7,
            with_oersted,
            torkances: [0.0; 5],
            vcma_xi: 0.0,
            k_s: 0.0,
            v_half: None,
            bdr_coeffs: [0.0; 4],
            dt_s: Some(dt_step),
            outputs: vec![OutputIR::Scalar {
                name: "E_total".to_string(),
                every_seconds: dt_step,
            }],
            ..Default::default()
        };
        let mut circ = circuit_4t_mode1();
        circ.r_shunt = None;
        circ.c_pad = 0.0;
        circ.dc_bias_current = current_a;
        circ.dc_envelope = None;
        build_problem(&cfg, Some(circ), true)
    };

    // Near-t=0 non-variational energy invariance: H_oe shifts max_h_eff strongly
    // while leaving conservative E_ext and E_total invariant.
    let dt_tiny = 1.0e-18;
    let d_off_t0 = TempDirGuard::new("oersted-off-t0");
    let d_pos_t0 = TempDirGuard::new("oersted-pos-t0");
    let r_off_t0 = run_problem(&make_oersted_ir(2.0e-3, false, dt_tiny), dt_tiny, d_off_t0.path())
        .expect("Oersted OFF t0 run failed");
    let r_pos_t0 = run_problem(&make_oersted_ir(2.0e-3, true, dt_tiny), dt_tiny, d_pos_t0.path())
        .expect("Oersted +I t0 run failed");
    let s0_off = r_off_t0.steps.last().expect("tiny step without Oersted");
    let s0_pos = r_pos_t0.steps.last().expect("tiny step with Oersted");
    assert!(
        (s0_off.e_total - s0_pos.e_total).abs() <= 1.0e-28,
        "Oersted must not change conservative E_total at t->0: off={} pos={}",
        s0_off.e_total,
        s0_pos.e_total
    );
    assert!(
        (s0_off.e_ext - s0_pos.e_ext).abs() <= 1.0e-28,
        "Oersted must not change conservative E_ext at t->0: off={} pos={}",
        s0_off.e_ext,
        s0_pos.e_ext
    );
    assert!(
        (s0_pos.max_h_eff - s0_off.max_h_eff).abs() > 100.0,
        "Oersted must enter H_eff directly at t->0: off={} pos={}",
        s0_off.max_h_eff,
        s0_pos.max_h_eff
    );

    let d_off = TempDirGuard::new("oersted-off");
    let d_pos = TempDirGuard::new("oersted-pos");
    let d_neg = TempDirGuard::new("oersted-neg");

    let r_off = run_problem(&make_oersted_ir(2.0e-3, false, dt_s), until_s, d_off.path())
        .expect("Oersted OFF run failed");
    let r_pos = run_problem(&make_oersted_ir(2.0e-3, true, dt_s), until_s, d_pos.path())
        .expect("Oersted +I run failed");
    let r_neg = run_problem(&make_oersted_ir(-2.0e-3, true, dt_s), until_s, d_neg.path())
        .expect("Oersted -I run failed");

    let mut max_deflect = 0.0_f64;
    let mut max_asym = 0.0_f64;
    for i in 0..r_off.final_magnetization.len() {
        let m0 = r_off.final_magnetization[i];
        let mp = r_pos.final_magnetization[i];
        let mn = r_neg.final_magnetization[i];
        let dp = [mp[0] - m0[0], mp[1] - m0[1], mp[2] - m0[2]];
        let dn = [mn[0] - m0[0], mn[1] - m0[1], mn[2] - m0[2]];
        let mag_p = dp[0].abs().max(dp[1].abs()).max(dp[2].abs());
        let sum_pn = (dp[0] + dn[0])
            .abs()
            .max((dp[1] + dn[1]).abs())
            .max((dp[2] + dn[2]).abs());
        max_deflect = max_deflect.max(mag_p);
        max_asym = max_asym.max(sum_pn);
    }
    eprintln!("pillar Oersted deflection={max_deflect:.3e} polarity_sum_asym={max_asym:.3e}");
    assert!(
        max_deflect > 1.0e-4,
        "pillar Oersted must measurably deflect m(t), got max_deflect={max_deflect:.3e}"
    );
    assert!(
        max_asym < 0.1 * max_deflect,
        "reversing bias polarity must reverse Oersted deflection: asym={max_asym:.3e} deflect={max_deflect:.3e}"
    );
}

#[test]
fn fem_m22d1_electrical_csv_observables_on_rk45_and_breakdown_policies() {
    if !is_native_fem_cpu_available() {
        return;
    }

    let until_s = 1.0e-12;
    let mut outputs = vec![OutputIR::Scalar {
        name: "E_total".to_string(),
        every_seconds: 2.0e-13,
    }];
    for name in [
        "mtj_resistance",
        "mtj_conductance",
        "mtj_voltage",
        "mtj_current",
        "mtj_tmr",
        "mtj_joule_power",
        "mtj_breakdown_ratio",
        "spin_diode_rectified_voltage",
        "spin_diode_in_phase",
        "spin_diode_quadrature",
        "spin_diode_sensitivity",
    ] {
        outputs.push(OutputIR::Scalar {
            name: name.to_string(),
            every_seconds: 2.0e-13,
        });
    }

    let rk45_cfg = TwoLayerCircuitConfig {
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
        outputs: outputs.clone(),
        ..Default::default()
    };
    let d_rk45 = TempDirGuard::new("rk45-csv");
    let res_rk45 = run_problem(&build_problem(&rk45_cfg, Some(circuit_4t_mode3_rf()), true), until_s, d_rk45.path())
        .expect("FEM RK45 with electrical & spin-diode outputs failed");
    assert_eq!(res_rk45.status, RunStatus::Completed);

    let csv_raw = fs::read_to_string(d_rk45.path().join("scalars.csv")).expect("read scalars.csv");
    let mut lines = csv_raw.lines();
    let header: Vec<&str> = lines.next().expect("csv header").split(',').collect();
    let expected_cols = [
        "mtj_resistance_ohm",
        "mtj_conductance_s",
        "mtj_voltage_v",
        "mtj_current_a",
        "mtj_tmr",
        "mtj_joule_power_w",
        "mtj_breakdown_ratio",
        "spin_diode_rectified_voltage_v",
        "spin_diode_in_phase_v",
        "spin_diode_quadrature_v",
        "spin_diode_sensitivity_v_per_w",
    ];
    for col in expected_cols {
        assert!(
            header.contains(&col),
            "scalars.csv header missing canonical column '{col}': {header:?}"
        );
    }
    let last_line = lines.last().expect("scalars.csv must contain at least one row");
    let last_fields: Vec<&str> = last_line.split(',').collect();
    assert_eq!(last_fields.len(), header.len());

    let col_val = |col: &str| -> f64 {
        let idx = header.iter().position(|&h| h == col).unwrap();
        last_fields[idx].parse::<f64>().unwrap()
    };
    let elec_final = read_electrical_final(d_rk45.path());
    assert_scalar_close("csv:r_mtj", col_val("mtj_resistance_ohm"), elec_final["r_mtj_ohm"].as_f64().unwrap(), 1.0e-10, 1.0e-12);
    assert_scalar_close("csv:v_mtj", col_val("mtj_voltage_v"), elec_final["v_mtj_v"].as_f64().unwrap(), 1.0e-10, 1.0e-12);
    assert_scalar_close("csv:i_mtj", col_val("mtj_current_a"), elec_final["i_mtj_a"].as_f64().unwrap(), 1.0e-10, 1.0e-12);
    assert!(col_val("spin_diode_rectified_voltage_v").is_finite());
    assert!(col_val("spin_diode_in_phase_v").is_finite());
    assert!(col_val("spin_diode_quadrature_v").is_finite());
    assert!(col_val("spin_diode_sensitivity_v_per_w").is_finite());

    // Breakdown policy: AbortStage vs WarnAndRecord
    let mut bd_circ = circuit_4t_mode1();
    bd_circ.dc_bias_current = 0.0;
    bd_circ.dc_bias_voltage = Some(0.50);
    let bd_outputs: Vec<OutputIR> = outputs
        .into_iter()
        .filter(|out| !matches!(out, OutputIR::Scalar { name, .. } if name.starts_with("spin_diode_")))
        .collect();
    let mut bd_abort_cfg = TwoLayerCircuitConfig {
        v_breakdown: 0.25,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        outputs: bd_outputs,
        ..Default::default()
    };
    let d_abort = TempDirGuard::new("bd-abort");
    let abort_err = run_problem(
        &build_problem(&bd_abort_cfg, Some(bd_circ.clone()), true),
        2.0e-13,
        d_abort.path(),
    )
    .expect_err("AbortStage must fail when |dPhi| > v_breakdown");
    assert!(
        abort_err.message.contains(ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED),
        "expected {ERR_MTJ_BARRIER_BREAKDOWN_EXCEEDED}, got: {}",
        abort_err.message
    );

    bd_abort_cfg.breakdown_policy = TunnelBreakdownPolicyIR::WarnAndRecord;
    let d_warn = TempDirGuard::new("bd-warn");
    let r_warn = run_problem(&build_problem(&bd_abort_cfg, Some(bd_circ), true), 2.0e-13, d_warn.path())
        .expect("WarnAndRecord must complete");
    assert_eq!(r_warn.status, RunStatus::Completed);
    let elec_warn = read_electrical_final(d_warn.path());
    assert_eq!(elec_warn["breakdown_triggered"], true);
    assert!(elec_warn["breakdown_ratio"].as_f64().unwrap() > 1.0);
    let warn_last_step = r_warn.steps.last().unwrap().mtj_electrical.expect("mtj_electrical");
    assert!(warn_last_step.mtj_breakdown_ratio > 1.0);
}

#[test]
fn fem_m22d1_planner_and_runtime_fail_closed_gates() {
    let cfg = TwoLayerCircuitConfig::default();

    // 1. Duplicate drive (ExternalCircuit + mtj_terminal_potentials_v)
    let mut dup = build_problem(&cfg, Some(circuit_4t_mode1()), true);
    dup.problem_meta
        .runtime_metadata
        .insert("mtj_terminal_potentials_v".to_string(), serde_json::json!(0.2));
    let err = plan(&dup).expect_err("duplicate terminal drive must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)
                && r.contains("mtj_terminal_potentials_v")),
        "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH} mentioning mtj_terminal_potentials_v, got {:?}",
        err.reasons
    );

    // 2. Forced GPU FP64 with FEM ExternalCircuit plans cleanly; invalid forced GPU FP32 fails closed (zero CPU fallback)
    let mut gpu = build_problem(&cfg, Some(circuit_4t_mode1()), true);
    gpu.validation_profile.execution_mode = ExecutionMode::Strict;
    gpu.backend_policy.execution_precision = ExecutionPrecision::Double;
    gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": "cuda", "device_index": 0}),
    );
    let planned_gpu = plan(&gpu).expect("forced GPU FEM FP64 ExternalCircuit must plan in M2.2e");
    let BackendPlanIR::Fem(fem_gpu_plan) = planned_gpu.backend_plan else {
        panic!("expected FEM plan");
    };
    let tt_gpu = fem_gpu_plan
        .mtj_interfaces
        .expect("mtj_interfaces")
        .tunnel_transport
        .expect("tunnel_transport");
    assert_eq!(tt_gpu.engine, "fem_charge_tunnel_robin_cudss_cuda_v1");
    assert!(tt_gpu.external_circuit.is_some());
    assert!(
        tt_gpu
            .provenance_identifiers
            .iter()
            .any(|p| p == "engine:mtj_circuit_stage_dae_cuda_v1"),
        "expected CUDA circuit DAE provenance identifier, got {:?}",
        tt_gpu.provenance_identifiers
    );

    let mut gpu_fp32 = gpu;
    gpu_fp32.backend_policy.execution_precision = ExecutionPrecision::Single;
    let err = plan(&gpu_fp32).expect_err("forced GPU FEM FP32 ExternalCircuit must fail closed");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN)),
        "expected {ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN}, got {:?}",
        err.reasons
    );
    let d_gpu = TempDirGuard::new("gpu-fail-closed");
    let run_err = run_problem(&gpu_fp32, 1.0e-13, d_gpu.path())
        .expect_err("run_problem forced GPU FEM FP32 ExternalCircuit must fail closed");
    assert!(
        run_err
            .message
            .contains(ERR_MTJ_FORCED_GPU_FALLBACK_FORBIDDEN),
        "unexpected forced-GPU error: {}",
        run_err.message
    );

    // 3. SolvedAntennaDrive field-line drive rejected on FEM
    let mut solved_ant = circuit_2t_fl();
    solved_ant.field_line_drive = Some(serde_json::json!("ant_drive_1"));
    let ant_ir = build_problem(&cfg, Some(solved_ant), true);
    let ant_err = plan(&ant_ir).expect_err("SolvedAntennaDrive on FEM must fail closed");
    assert!(
        !ant_err.reasons.is_empty(),
        "expected planner rejection for SolvedAntennaDrive on FEM"
    );
}
