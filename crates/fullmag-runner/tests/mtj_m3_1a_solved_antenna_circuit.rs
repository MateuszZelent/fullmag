#![cfg(feature = "fem-native")]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_engine::multilayer_mtj_oersted::analytic_flat_strip_field_line_transfer_y;
use fullmag_ir::*;
use fullmag_plan::mtj::ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH;
use fullmag_plan::plan;
use fullmag_runner::{
    is_native_fem_cpu_available, materialize_fdm_multilayer_solved_antenna_drives_v03,
    materialize_fem_solved_antenna_drives_v03, run_planned_problem, AntennaFieldSolutionAsset,
    AntennaFieldSolutionSignatures, AntennaSampleCarrier, AuxiliaryArtifact, RunResult, RunStatus,
};
use sha2::{Digest, Sha256};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m31a-{tag}-{}-{seq}",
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

#[cfg(feature = "fem-gpu")]
static FEM_GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(feature = "fem-gpu")]
const ISOLATED_TEST_ENV: &str = "FULLMAG_M31A_ISOLATED_TEST_CHILD";

#[cfg(feature = "fem-gpu")]
fn run_isolated_fem_gpu_test(test_name: &str, body: impl FnOnce()) {
    if std::env::var_os(ISOLATED_TEST_ENV).is_some() {
        let require_cuda = std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_some();
        let gpu_ok = fullmag_runner::is_native_fem_gpu_available();
        if require_cuda {
            assert!(
                gpu_ok,
                "FULLMAG_REQUIRE_CUDA_TESTS set, but FEM GPU backend is unavailable"
            );
        }
        if !gpu_ok {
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

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
            0, 1, 2, 4, 5, 6, 0, 2, 3, 4, 6, 7, 8, 9, 10, 12, 13, 14, 8, 10, 11, 12, 14, 15,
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
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 8, 9, 10, 8, 10, 11, 12, 13, 14, 12, 14, 15, 0, 1,
            5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7, 8, 9, 13, 12, 9, 10, 14, 13, 10, 11, 15, 14,
            11, 8, 12, 15,
        ],
        global_ordinals: (0..16).collect(),
    };

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m31a-split-two-layer".to_string(),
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
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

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
                (
                    "Ms".to_string(),
                    serde_json::json!(mat.saturation_magnetisation),
                ),
                ("Aex".to_string(), serde_json::json!(mat.exchange_stiffness)),
                ("alpha".to_string(), serde_json::json!(mat.damping)),
                ("Ku1".to_string(), serde_json::json!(0.0)),
                (
                    "anisotropy_axis".to_string(),
                    serde_json::json!([0.0, 0.0, 1.0]),
                ),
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
        .expect("M3.1a 2x2 split prism6 v3 certificate must validate");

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

const STRIP_WIDTH_M: f64 = 200.0e-9;
const STRIP_HEIGHT_M: f64 = 200.0e-9;
const STRIP_DIR: [f64; 3] = [1.0, 0.0, 0.0];
const L1_M: f64 = 2.0e-9;
const L2_M: f64 = 1.6e-9;
const MGO_GAP_M: f64 = 1.0e-9;

fn build_circuit_2t_fl(field_line_drive: serde_json::Value) -> ExternalCircuitIR {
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
        field_line_drive: Some(field_line_drive),
        enabled: true,
    }
}

fn build_circuit_series_rectenna(field_line_drive: serde_json::Value) -> ExternalCircuitIR {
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
        field_line_drive: Some(field_line_drive),
        enabled: true,
    }
}

struct SolvedAntennaBindingSpec<'a> {
    asset_id: &'a str,
    solution_id: &'a str,
    content_digest: &'a str,
    drive: SolvedAntennaDriveIR,
}

fn attach_antenna_stage_and_drive(
    ir: &mut ProblemIR,
    fem: bool,
    binding: SolvedAntennaBindingSpec<'_>,
) {
    for (name, z) in [("fl_strip", 210.0e-9), ("fl_ret", 240.0e-9)] {
        ir.geometry.entries.push(GeometryEntryIR::Translate {
            name: name.to_string(),
            base: Box::new(GeometryEntryIR::Box {
                name: format!("{name}_box"),
                size: [200.0e-9, 200.0e-9, 20.0e-9],
            }),
            by: [0.0, 0.0, z],
        });
    }
    let mut strip_def: ChargeTransportDefinitionIR = serde_json::from_value(serde_json::json!({
        "domain": [{"object_id": "fl_strip"}, {"object_id": "fl_ret"}],
        "materials": [],
        "boundaries": [
            {
                "id": "fl_in",
                "kind": "voltage_electrode",
                "potential_V": 1.0,
                "surfaces": [{"object_id": "fl_strip", "surface_id": "x_min", "orientation": [-1.0, 0.0, 0.0]}]
            },
            {
                "id": "fl_out",
                "kind": "voltage_electrode",
                "potential_V": 0.0,
                "surfaces": [{"object_id": "fl_strip", "surface_id": "x_max", "orientation": [1.0, 0.0, 0.0]}]
            },
            {
                "id": "ret_in",
                "kind": "voltage_electrode",
                "potential_V": 0.0,
                "surfaces": [{"object_id": "fl_ret", "surface_id": "x_min", "orientation": [-1.0, 0.0, 0.0]}]
            },
            {
                "id": "ret_out",
                "kind": "voltage_electrode",
                "potential_V": 1.0,
                "surfaces": [{"object_id": "fl_ret", "surface_id": "x_max", "orientation": [1.0, 0.0, 0.0]}]
            }
        ],
        "gauge": "dirichlet_reference",
        "solver": {
            "engine": "cg",
            "linear": {
                "relative_tolerance": 1.0e-10,
                "absolute_tolerance": 0.0,
                "max_iterations": 100
            },
            "operator_version": if fem {
                "fem_charge_conforming_h1_p1.transparent.v1"
            } else {
                "fv_charge_harmonic_v1"
            },
            "physical_residual_version": "charge_balance_integrated_l2.v1"
        }
    }))
    .expect("valid strip ChargeTransportDefinitionIR");
    strip_def.materials = strip_def
        .domain
        .iter()
        .map(|r| ChargeTransportMaterialAssignmentIR {
            region: r.clone(),
            material: ChargeTransportMaterialIR {
                sigma_spm: 1.0e7,
                sigma_parallel_spm: None,
                sigma_perpendicular_spm: None,
                sigma_ahe_spm: None,
            },
        })
        .collect();
    ir.current_modules.push(CurrentModuleIR::CurrentTransport {
        name: "fl_strip_charge".to_string(),
        model: CurrentTransportModelIR::OhmicPoisson,
        current_density: None,
        solve_region: None,
        conductivity_s_per_m: None,
        coupling: TransportCouplingIR::OneWay,
        time_envelope: None,
        definition: Some(strip_def),
    });
    ir.antenna_port_modes.push(AntennaPortModeIR {
        schema_version: ANTENNA_PORT_MODE_SCHEMA_VERSION_V2.to_string(),
        id: binding.drive.port_mode_id.clone(),
        source_object_id: "fl_strip".to_string(),
        current_transport_id: "fl_strip_charge".to_string(),
        branches: vec![
            AntennaPortBranchV2IR {
                id: "main".to_string(),
                inlet_terminal_ref: "fl_in".to_string(),
                outlet_terminal_ref: "fl_out".to_string(),
                signed_weight: 1.0,
            },
            AntennaPortBranchV2IR {
                id: "ret".to_string(),
                inlet_terminal_ref: "ret_in".to_string(),
                outlet_terminal_ref: "ret_out".to_string(),
                signed_weight: -1.0,
            },
        ],
        normalization: None,
        normalization_current_a: ANTENNA_NORMALIZATION_CURRENT_A,
    });
    ir.antenna_field_solve_stages.push(AntennaFieldSolveStageIR {
        id: "stage_fl".to_string(),
        source_object_id: "fl_strip".to_string(),
        current_transport_id: "fl_strip_charge".to_string(),
        port_mode_ids: vec![binding.drive.port_mode_id.clone()],
        conservative_current_view_ref: Some("fl_strip_charge:rt0".to_string()),
        retained_current_source: None,
        retained_source_preparation: None,
        model: AntennaFieldModelIR::QuasistaticConductionBiotSavart3d,
        oersted_realization: AntennaOerstedRealizationIR::DirectTetraQuadrature,
        surface_field_policy: None,
        conductor_mesh_policy: "full_3d".to_string(),
        field_sampling_domain: FieldTargetIR::Global {},
        target_refs: vec![FieldTargetIR::Global {}],
        solver_policy: "direct".to_string(),
        outputs: vec![AntennaNamedOutputIR {
            id: binding.solution_id.to_string(),
            quantity: "H_ant_basis".to_string(),
        }],
    });
    ir.antenna_target_projections.push(AntennaTargetProjectionRefIR {
        id: binding.drive.projection_ref.clone(),
        solution: AntennaSolutionRefIR::Published(AntennaFieldSolutionRefIR {
            stage_id: "stage_fl".to_string(),
            output_id: binding.solution_id.to_string(),
            asset_id: binding.asset_id.to_string(),
            content_digest: binding.content_digest.to_string(),
        }),
        target: FieldTargetIR::Global {},
        output_id: "h_fl".to_string(),
    });
    ir.solved_antenna_drives.push(binding.drive);
}

fn build_problem(
    fem: bool,
    device: &str,
    dt_s: f64,
    circuit: ExternalCircuitIR,
    solved_binding: Option<SolvedAntennaBindingSpec<'_>>,
) -> ProblemIR {
    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_1a_solved_antenna".to_string();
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
        L1_M + 0.5 * L2_M
    } else {
        L1_M + MGO_GAP_M + 0.5 * L2_M
    };
    ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, L1_M],
                }),
                by: [0.0, 0.0, 0.5 * L1_M],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, L2_M],
                }),
                by: [0.0, 0.0, z_fl_center],
            },
        ],
    };
    ir.materials = vec![
        MaterialIR {
            name: "CoFeB_RL".to_string(),
            saturation_magnetisation: 1.10e6,
            exchange_stiffness: 8.0e-11,
            damping: 0.02,
            ..Default::default()
        },
        MaterialIR {
            name: "CoFeB_FL".to_string(),
            saturation_magnetisation: 0.95e6,
            exchange_stiffness: 8.0e-11,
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
        EnergyTermIR::OerstedField {
            id: Some("mtj_oersted".to_string()),
            model: OerstedFieldModelIR::FromCurrentSolution,
            source: "mtj_charge".to_string(),
            realization: None,
        },
    ];
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({"device": device, "device_index": 0}),
    );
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
    ir.interfacial_anisotropies = vec![InterfacialAnisotropyIR {
        id: "ipma_fl".to_string(),
        schema_version: "mtj_interfacial_anisotropy.v1".to_string(),
        formula_version: "interfacial_pma_vcma.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::AxialCap {
            object_id: "fl".to_string(),
            cap: AxialCapSelectorIR::Bottom,
        },
        k_s: 1.0e-4,
        vcma_xi: -35.0e-15,
        barrier_thickness: Some(MGO_GAP_M),
        normal: [0.0, 0.0, 1.0],
        tunnel_barrier_id: Some("mgo".to_string()),
        enabled: true,
    }];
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
        v_half: Some(0.55),
        bdr_c1_p: 0.08,
        bdr_c2_p: 0.40,
        bdr_c1_ap: -0.04,
        bdr_c2_ap: 0.30,
        torkance_dl_a1: 1.2e-4,
        torkance_dl_a2: 1.5e-5,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 2.5e-5,
        torkance_fl_b2: 4.0e-5,
        v_breakdown: 1.5,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(MGO_GAP_M),
        reaction_on_reference: true,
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
    ir.external_circuits = vec![circuit];

    if let Some(binding) = solved_binding {
        attach_antenna_stage_and_drive(&mut ir, fem, binding);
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
        attach_split_two_layer_prism_v3_mesh(&mut ir, L1_M, L2_M);
    } else {
        ir.backend_policy.requested_backend = BackendTarget::Fdm;
        ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
            fdm: Some(FdmHintsIR {
                cell: [10.0e-9, 10.0e-9, L1_M],
                default_cell: Some([10.0e-9, 10.0e-9, L1_M]),
                per_magnet: Some(BTreeMap::from([
                    (
                        "rl".to_string(),
                        FdmGridHintsIR {
                            cell: [10.0e-9, 10.0e-9, L1_M],
                        },
                    ),
                    (
                        "fl".to_string(),
                        FdmGridHintsIR {
                            cell: [10.0e-9, 10.0e-9, L2_M],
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

fn encode_f64_le(values: impl IntoIterator<Item = f64>) -> Vec<u8> {
    let mut bytes = Vec::new();
    for v in values {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    bytes
}

fn build_synthetic_antenna_asset(
    asset_id: &str,
    solution_id: &str,
    port_mode_id: &str,
    sample_positions_unique: &[[f64; 3]],
    z_ref_m: f64,
) -> (String, AntennaFieldSolutionAsset) {
    let conductor_positions = vec![[-10.0e-9, 0.0, 210.0e-9], [10.0e-9, 0.0, 210.0e-9]];
    let conductor_bytes = encode_f64_le(conductor_positions.iter().flatten().copied());
    let conductor_sha = sha256_hex(&conductor_bytes);
    let conductor_path = format!("antenna/field_solutions/{solution_id}/conductor_positions_xyz_m.f64le");

    let sample_bytes = encode_f64_le(sample_positions_unique.iter().flatten().copied());
    let sample_sha = sha256_hex(&sample_bytes);
    let sample_path = format!("antenna/field_solutions/{solution_id}/sample_positions_xyz_m.f64le");

    let b_hat = [-STRIP_DIR[1], STRIP_DIR[0], 0.0];
    let z_strip = z_ref_m + STRIP_HEIGHT_M;
    let h_per_amp: Vec<[f64; 3]> = sample_positions_unique
        .iter()
        .map(|p| {
            let elev = (z_strip - p[2]).max(1.0e-12);
            let t = analytic_flat_strip_field_line_transfer_y(STRIP_WIDTH_M, elev)
                .expect("analytic_flat_strip_field_line_transfer_y");
            [t * b_hat[0], t * b_hat[1], t * b_hat[2]]
        })
        .collect();

    let pot_bytes = encode_f64_le([1.0, 0.0]);
    let pot_sha = sha256_hex(&pot_bytes);
    let pot_path =
        format!("antenna/field_solutions/{solution_id}/{port_mode_id}/electric_potential_per_ampere.f64le");

    let cur_bytes = encode_f64_le([1.0e7, 0.0, 0.0, 1.0e7, 0.0, 0.0]);
    let cur_sha = sha256_hex(&cur_bytes);
    let cur_path =
        format!("antenna/field_solutions/{solution_id}/{port_mode_id}/current_density_per_ampere.f64le");

    let field_bytes = encode_f64_le(h_per_amp.iter().flatten().copied());
    let field_sha = sha256_hex(&field_bytes);
    let field_path =
        format!("antenna/field_solutions/{solution_id}/{port_mode_id}/magnetic_field_per_ampere.f64le");

    let sigs = AntennaFieldSolutionSignatures {
        current_solution_signature: format!("sha256:{}", "1".repeat(64)),
        field_solution_signature: format!("sha256:{}", "2".repeat(64)),
        target_projection_signatures: BTreeMap::from([(
            "global".to_string(),
            format!("sha256:{}", "3".repeat(64)),
        )]),
        dependency_signatures: None,
    };
    let carrier = AntennaSampleCarrier {
        domain: FieldTargetIR::Global {},
        carrier_kind: "fem_mesh_asset:global".to_string(),
        location: "node".to_string(),
        topology_digest: format!("sha256:{}", "4".repeat(64)),
    };

    let mut manifest = serde_json::json!({
        "schema_version": "antenna_field_solution.v1",
        "asset_id": asset_id,
        "status": "ready",
        "solution_id": solution_id,
        "source_object_id": "fl_strip",
        "current_transport_id": "fl_strip_charge",
        "stage_id": "stage_fl",
        "geometry_revision": "geom-1",
        "material_revision": "mat-1",
        "mesh_digest": "mesh-1",
        "requested_execution": {"device": "auto"},
        "resolved_execution": {"device": "cpu", "precision": "double"},
        "gauge_policy": "dirichlet_reference",
        "solver_policy": {"relative_tolerance": 1.0e-10},
        "signatures": sigs,
        "conductor_positions": {
            "path": conductor_path,
            "sha256": conductor_sha,
            "scalar_type": "float64_le",
            "layout": "node_xyz_interleaved",
            "unit": "m",
            "value_count": conductor_positions.len() * 3
        },
        "sample_positions": {
            "path": sample_path,
            "sha256": sample_sha,
            "scalar_type": "float64_le",
            "layout": "sample_xyz_interleaved",
            "unit": "m",
            "value_count": sample_positions_unique.len() * 3
        },
        "sample_carrier": carrier,
        "assumptions": [
            "linear_ohmic_conduction",
            "nonmagnetic_background",
            "quasistatic_free_current_field",
            "no_eddy_current_backreaction"
        ],
        "bases": [{
            "port_mode_id": port_mode_id,
            "measured_positive_terminal_current_a": 1.0,
            "normalization_current_a": 1.0,
            "normalization_scale": 1.0,
            "current_balance_certificate_digest": "balance-1",
            "electric_potential_per_ampere": {
                "path": pot_path,
                "sha256": pot_sha,
                "scalar_type": "float64_le",
                "layout": "node_scalar",
                "unit": "V/A",
                "value_count": conductor_positions.len()
            },
            "current_density_per_ampere": {
                "path": cur_path,
                "sha256": cur_sha,
                "scalar_type": "float64_le",
                "layout": "sample_xyz_interleaved",
                "unit": "A/m^2/A",
                "value_count": conductor_positions.len() * 3
            },
            "magnetic_field_per_ampere": {
                "path": field_path,
                "sha256": field_sha,
                "scalar_type": "float64_le",
                "layout": "sample_xyz_interleaved",
                "unit": "A/m/A",
                "value_count": sample_positions_unique.len() * 3
            },
            "quadrature_diagnostics": {
                "operator_version": fullmag_ir::ANTENNA_VECTOR_POTENTIAL_OPERATOR_VERSION
            },
            "oersted_operator_version": fullmag_ir::ANTENNA_VECTOR_POTENTIAL_OPERATOR_VERSION
        }]
    });
    let canonical = serde_json::to_vec(&manifest).expect("canonical manifest json");
    let content_digest = format!("sha256:{}", sha256_hex(&canonical));
    manifest["content_digest"] = serde_json::Value::String(content_digest.clone());
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).expect("pretty manifest");

    let asset = AntennaFieldSolutionAsset {
        manifest_bytes,
        payloads: vec![
            AuxiliaryArtifact {
                relative_path: conductor_path,
                bytes: conductor_bytes,
            },
            AuxiliaryArtifact {
                relative_path: sample_path,
                bytes: sample_bytes,
            },
            AuxiliaryArtifact {
                relative_path: pot_path,
                bytes: pot_bytes,
            },
            AuxiliaryArtifact {
                relative_path: cur_path,
                bytes: cur_bytes,
            },
            AuxiliaryArtifact {
                relative_path: field_path,
                bytes: field_bytes,
            },
        ],
    };
    (content_digest, asset)
}

fn deduplicate_coords(coords: &[[f64; 3]]) -> Vec<[f64; 3]> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for &p in coords {
        let key = p.map(|v| if v == 0.0 { 0.0_f64.to_bits() } else { v.to_bits() });
        if seen.insert(key) {
            out.push(p);
        }
    }
    out
}

fn read_electrical_final(dir: &Path) -> serde_json::Value {
    let raw = fs::read_to_string(dir.join("mtj/electrical_final.v1.json"))
        .expect("read mtj/electrical_final.v1.json");
    serde_json::from_str(&raw).expect("parse mtj/electrical_final.v1.json")
}

fn assert_results_close(
    label: &str,
    a_res: &RunResult,
    a_dir: &Path,
    b_res: &RunResult,
    b_dir: &Path,
    tol: f64,
) {
    assert_eq!(a_res.status, RunStatus::Completed);
    assert_eq!(b_res.status, RunStatus::Completed);
    assert_eq!(a_res.final_magnetization.len(), b_res.final_magnetization.len());
    let max_dm = a_res
        .final_magnetization
        .iter()
        .zip(&b_res.final_magnetization)
        .flat_map(|(a, b)| [(a[0] - b[0]).abs(), (a[1] - b[1]).abs(), (a[2] - b[2]).abs()])
        .fold(0.0_f64, f64::max);
    assert!(
        max_dm <= tol,
        "{label}: final_magnetization max diff {max_dm:.3e} > {tol:.1e}"
    );

    let ea = read_electrical_final(a_dir);
    let eb = read_electrical_final(b_dir);
    for key in [
        "v_mtj_v",
        "i_mtj_a",
        "i_field_line_a",
        "r_mtj_ohm",
        "g_mtj_s",
        "joule_power_w",
        "v_c_pad_v",
        "i_l_field_line_a",
        "lockin_v_dc_acc",
        "lockin_weight_s",
    ] {
        let va = ea[key].as_f64().unwrap();
        let vb = eb[key].as_f64().unwrap();
        let diff = (va - vb).abs();
        let bound = tol * va.abs().max(vb.abs()).max(1.0);
        assert!(
            diff <= bound,
            "{label}:{key} diff={diff:.3e} > {bound:.3e} (a={va:.12e}, b={vb:.12e})"
        );
    }
}

fn solved_drive_ir(peak_current_a: f64) -> SolvedAntennaDriveIR {
    SolvedAntennaDriveIR {
        id: "ant_fl".to_string(),
        name: "Field line antenna".to_string(),
        projection_ref: "proj_fl".to_string(),
        port_mode_id: "port_1".to_string(),
        peak_current_a,
        waveform: TimeDependenceIR::Constant,
        bandwidth_declaration: None,
        time_origin: FieldTimeOriginIR::StageLocal,
        activation: DriveActivationIR::AllTimeEvolution {},
    }
}

fn run_fem_parity_suite(device: &str, expect_gpu_provenance: bool) {
    let dt_s = 5.0e-15;
    let until_s = 1.0e-12;
    let z_ref_fem = L1_M + 0.5 * L2_M;

    // 1. TwoTerminalWithFieldLine: AnalyticStrip vs SolvedAntennaDrive (inheriting peak_current_a)
    let ir_strip_2t = build_problem(
        true,
        device,
        dt_s,
        build_circuit_2t_fl(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": STRIP_WIDTH_M,
            "height_m": STRIP_HEIGHT_M,
            "direction": STRIP_DIR,
            "peak_current_a": 1.2e-2
        })),
        None,
    );
    let plan_strip_2t = plan(&ir_strip_2t).expect("plan FEM AnalyticStrip 2T+FL");
    let d_strip_2t = TempDirGuard::new(&format!("fem-{device}-2t-strip"));
    let res_strip_2t = run_planned_problem(&ir_strip_2t, &plan_strip_2t, until_s, d_strip_2t.path())
        .expect("run FEM AnalyticStrip 2T+FL");

    let dummy_probe = build_problem(
        true,
        device,
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_fl",
            solution_id: "sol_fl",
            content_digest: &format!("sha256:{}", "0".repeat(64)),
            drive: solved_drive_ir(1.2e-2),
        }),
    );
    let fem_nodes = match &plan(&dummy_probe).unwrap().backend_plan {
        BackendPlanIR::Fem(f) => f.mesh.nodes.clone(),
        _ => unreachable!(),
    };
    let unique_fem_nodes = deduplicate_coords(&fem_nodes);
    let (digest, asset) = build_synthetic_antenna_asset(
        "asset_fl",
        "sol_fl",
        "port_1",
        &unique_fem_nodes,
        z_ref_fem,
    );
    let assets = BTreeMap::from([("asset_fl".to_string(), asset)]);

    let ir_sol_2t = build_problem(
        true,
        device,
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_fl",
            solution_id: "sol_fl",
            content_digest: &digest,
            drive: solved_drive_ir(1.2e-2),
        }),
    );
    let mut plan_sol_2t = plan(&ir_sol_2t).expect("plan FEM SolvedAntennaDrive 2T+FL");
    {
        let BackendPlanIR::Fem(fem_plan) = &mut plan_sol_2t.backend_plan else {
            panic!("expected FEM plan");
        };
        materialize_fem_solved_antenna_drives_v03(&ir_sol_2t, fem_plan, &assets)
            .expect("materialize FEM SolvedAntennaDrive 2T+FL");
    }
    let d_sol_2t = TempDirGuard::new(&format!("fem-{device}-2t-sol"));
    let res_sol_2t = run_planned_problem(&ir_sol_2t, &plan_sol_2t, until_s, d_sol_2t.path())
        .expect("run FEM SolvedAntennaDrive 2T+FL");
    assert_results_close(
        &format!("fem-{device}-2tfl"),
        &res_strip_2t,
        d_strip_2t.path(),
        &res_sol_2t,
        d_sol_2t.path(),
        1.0e-12,
    );

    if expect_gpu_provenance {
        let meta: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(d_sol_2t.path().join("metadata.json")).expect("metadata"),
        )
        .unwrap();
        let prov = &meta["execution_provenance"];
        assert_eq!(
            prov["execution_engine"], "fem_native_gpu",
            "expected GPU execution provenance, got {meta}"
        );
        let receipt = &prov["fem_gpu_execution_receipt"];
        assert_eq!(receipt["resolved"], "device_resident", "receipt={receipt}");
        assert_eq!(receipt["executed"], "cuda_fem", "receipt={receipt}");
        assert_eq!(receipt["fallback_count"], 0, "receipt={receipt}");
    }

    // 2. SeriesRectenna: AnalyticStrip vs SolvedAntennaDrive with peak_current_a = 1e-3 and 5.0
    // (must match AnalyticStrip < 1e-12 and be invariant < 1e-13 wrt peak_current_a — zero double counting!)
    let ir_strip_rect = build_problem(
        true,
        device,
        dt_s,
        build_circuit_series_rectenna(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": STRIP_WIDTH_M,
            "height_m": STRIP_HEIGHT_M,
            "direction": STRIP_DIR
        })),
        None,
    );
    let plan_strip_rect = plan(&ir_strip_rect).expect("plan FEM AnalyticStrip SeriesRectenna");
    let d_strip_rect = TempDirGuard::new(&format!("fem-{device}-rect-strip"));
    let res_strip_rect =
        run_planned_problem(&ir_strip_rect, &plan_strip_rect, until_s, d_strip_rect.path())
            .expect("run FEM AnalyticStrip SeriesRectenna");

    let mut rect_runs = Vec::new();
    for peak_i in [1.0e-3_f64, 5.0_f64] {
        let ir_rect = build_problem(
            true,
            device,
            dt_s,
            build_circuit_series_rectenna(serde_json::json!("ant_fl")),
            Some(SolvedAntennaBindingSpec {
                asset_id: "asset_fl",
                solution_id: "sol_fl",
                content_digest: &digest,
                drive: solved_drive_ir(peak_i),
            }),
        );
        let mut plan_rect = plan(&ir_rect).expect("plan FEM SolvedAntennaDrive SeriesRectenna");
        {
            let BackendPlanIR::Fem(fem_plan) = &mut plan_rect.backend_plan else {
                panic!("expected FEM plan");
            };
            materialize_fem_solved_antenna_drives_v03(&ir_rect, fem_plan, &assets)
                .expect("materialize FEM SolvedAntennaDrive SeriesRectenna");
        }
        let d_rect = TempDirGuard::new(&format!("fem-{device}-rect-{peak_i:.0e}"));
        let res_rect = run_planned_problem(&ir_rect, &plan_rect, until_s, d_rect.path())
            .expect("run FEM SolvedAntennaDrive SeriesRectenna");
        assert_results_close(
            &format!("fem-{device}-rectenna-{peak_i:.0e}"),
            &res_strip_rect,
            d_strip_rect.path(),
            &res_rect,
            d_rect.path(),
            1.0e-12,
        );
        rect_runs.push((res_rect, d_rect));
    }
    assert_results_close(
        &format!("fem-{device}-rectenna-non-double-count"),
        &rect_runs[0].0,
        rect_runs[0].1.path(),
        &rect_runs[1].0,
        rect_runs[1].1.path(),
        1.0e-13,
    );
}

fn run_fdm_multilayer_parity_suite(device: &str, check_cuda_residency: bool) {
    let dt_s = 5.0e-15;
    let until_s = 1.0e-12;
    let z_ref_fdm = L1_M + MGO_GAP_M + 0.5 * L2_M;

    let ir_strip_2t = build_problem(
        false,
        device,
        dt_s,
        build_circuit_2t_fl(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": STRIP_WIDTH_M,
            "height_m": STRIP_HEIGHT_M,
            "direction": STRIP_DIR,
            "peak_current_a": 1.2e-2
        })),
        None,
    );
    let plan_strip_2t = plan(&ir_strip_2t).expect("plan FDM AnalyticStrip 2T+FL");
    let d_strip_2t = TempDirGuard::new(&format!("fdm-{device}-2t-strip"));
    let res_strip_2t = run_planned_problem(&ir_strip_2t, &plan_strip_2t, until_s, d_strip_2t.path())
        .expect("run FDM AnalyticStrip 2T+FL");

    let mut fdm_centers = Vec::new();
    if let BackendPlanIR::FdmMultilayer(ref ml) = plan_strip_2t.backend_plan {
        for layer in &ml.layers {
            let [nx, ny, nz] = layer.native_grid;
            for z in 0..nz {
                for y in 0..ny {
                    for x in 0..nx {
                        fdm_centers.push([
                            layer.native_origin[0] + (f64::from(x) + 0.5) * layer.native_cell_size[0],
                            layer.native_origin[1] + (f64::from(y) + 0.5) * layer.native_cell_size[1],
                            layer.native_origin[2] + (f64::from(z) + 0.5) * layer.native_cell_size[2],
                        ]);
                    }
                }
            }
        }
    } else {
        panic!("expected FdmMultilayer plan");
    }
    let (digest, asset) = build_synthetic_antenna_asset(
        "asset_fdm_fl",
        "sol_fdm_fl",
        "port_1",
        &fdm_centers,
        z_ref_fdm,
    );
    let assets = BTreeMap::from([("asset_fdm_fl".to_string(), asset)]);

    let ir_sol_2t = build_problem(
        false,
        device,
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_fdm_fl",
            solution_id: "sol_fdm_fl",
            content_digest: &digest,
            drive: solved_drive_ir(1.2e-2),
        }),
    );
    let mut plan_sol_2t = plan(&ir_sol_2t).expect("plan FDM SolvedAntennaDrive 2T+FL");
    {
        let BackendPlanIR::FdmMultilayer(ml) = &mut plan_sol_2t.backend_plan else {
            panic!("expected FdmMultilayer plan");
        };
        materialize_fdm_multilayer_solved_antenna_drives_v03(&ir_sol_2t, ml, &assets)
            .expect("materialize FDM SolvedAntennaDrive 2T+FL");
    }
    let d_sol_2t = TempDirGuard::new(&format!("fdm-{device}-2t-sol"));
    let res_sol_2t = run_planned_problem(&ir_sol_2t, &plan_sol_2t, until_s, d_sol_2t.path())
        .expect("run FDM SolvedAntennaDrive 2T+FL");
    assert_results_close(
        &format!("fdm-{device}-2tfl"),
        &res_strip_2t,
        d_strip_2t.path(),
        &res_sol_2t,
        d_sol_2t.path(),
        1.0e-12,
    );

    if check_cuda_residency {
        let meta: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(d_sol_2t.path().join("metadata.json")).expect("metadata"),
        )
        .unwrap();
        let telem = &meta["execution_provenance"]["fdm_multilayer_transfer_telemetry"];
        assert_eq!(telem["warm_step_h2d_transfer_count"], 0);
        assert_eq!(telem["warm_step_d2h_transfer_count"], 0);
    }

    let ir_strip_rect = build_problem(
        false,
        device,
        dt_s,
        build_circuit_series_rectenna(serde_json::json!({
            "kind": "analytic_strip",
            "width_m": STRIP_WIDTH_M,
            "height_m": STRIP_HEIGHT_M,
            "direction": STRIP_DIR
        })),
        None,
    );
    let plan_strip_rect = plan(&ir_strip_rect).expect("plan FDM AnalyticStrip SeriesRectenna");
    let d_strip_rect = TempDirGuard::new(&format!("fdm-{device}-rect-strip"));
    let res_strip_rect =
        run_planned_problem(&ir_strip_rect, &plan_strip_rect, until_s, d_strip_rect.path())
            .expect("run FDM AnalyticStrip SeriesRectenna");

    let mut rect_runs = Vec::new();
    for peak_i in [1.0e-3_f64, 5.0_f64] {
        let ir_rect = build_problem(
            false,
            device,
            dt_s,
            build_circuit_series_rectenna(serde_json::json!("ant_fl")),
            Some(SolvedAntennaBindingSpec {
                asset_id: "asset_fdm_fl",
                solution_id: "sol_fdm_fl",
                content_digest: &digest,
                drive: solved_drive_ir(peak_i),
            }),
        );
        let mut plan_rect = plan(&ir_rect).expect("plan FDM SolvedAntennaDrive SeriesRectenna");
        {
            let BackendPlanIR::FdmMultilayer(ml) = &mut plan_rect.backend_plan else {
                panic!("expected FdmMultilayer plan");
            };
            materialize_fdm_multilayer_solved_antenna_drives_v03(&ir_rect, ml, &assets)
                .expect("materialize FDM SolvedAntennaDrive SeriesRectenna");
        }
        let d_rect = TempDirGuard::new(&format!("fdm-{device}-rect-{peak_i:.0e}"));
        let res_rect = run_planned_problem(&ir_rect, &plan_rect, until_s, d_rect.path())
            .expect("run FDM SolvedAntennaDrive SeriesRectenna");
        assert_results_close(
            &format!("fdm-{device}-rectenna-{peak_i:.0e}"),
            &res_strip_rect,
            d_strip_rect.path(),
            &res_rect,
            d_rect.path(),
            1.0e-12,
        );
        rect_runs.push((res_rect, d_rect));
    }
    assert_results_close(
        &format!("fdm-{device}-rectenna-non-double-count"),
        &rect_runs[0].0,
        rect_runs[0].1.path(),
        &rect_runs[1].0,
        rect_runs[1].1.path(),
        1.0e-13,
    );
}

#[test]
fn m3_1a_fem_cpu_solved_antenna_matches_analytic_strip_and_avoids_double_counting() {
    if !is_native_fem_cpu_available() {
        return;
    }
    run_fem_parity_suite("cpu", false);
}

#[cfg(feature = "fem-gpu")]
#[test]
fn m3_1a_fem_gpu_solved_antenna_matches_analytic_strip_isolated() {
    run_isolated_fem_gpu_test(
        "m3_1a_fem_gpu_solved_antenna_matches_analytic_strip_isolated",
        || run_fem_parity_suite("cuda", true),
    );
}

#[test]
fn m3_1a_fdm_multilayer_cpu_solved_antenna_matches_analytic_strip_and_avoids_double_counting() {
    run_fdm_multilayer_parity_suite("cpu", false);
}

#[cfg(feature = "cuda")]
#[test]
fn m3_1a_fdm_multilayer_gpu_solved_antenna_matches_analytic_strip() {
    if !fullmag_runner::is_native_fdm_cuda_available() {
        if std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref() == Ok("1") {
            panic!("FULLMAG_REQUIRE_CUDA_TESTS=1 but FDM CUDA backend is unavailable");
        }
        return;
    }
    run_fdm_multilayer_parity_suite("cuda", true);
}

#[test]
fn m3_1a_fail_closed_tampered_digest_missing_drive_and_shape_mismatch() {
    let dt_s = 5.0e-15;

    // 1. Missing drive_id fails closed at plan() on both FEM and FDM.
    for fem in [true, false] {
        let ir_missing = build_problem(
            fem,
            "cpu",
            dt_s,
            build_circuit_2t_fl(serde_json::json!({"drive_id": "missing_drive"})),
            None,
        );
        let err = plan(&ir_missing).expect_err("missing drive_id must fail closed");
        assert!(
            err.reasons
                .iter()
                .any(|r| r.contains(ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH)),
            "expected {ERR_MTJ_CIRCUIT_TOPOLOGY_MISMATCH}, got {:?}",
            err.reasons
        );
    }

    // 2. Unmaterialized SolvedAntennaDrive fails closed at run_planned_problem() before execution.
    let fake_digest = format!("sha256:{}", "a".repeat(64));
    for fem in [true, false] {
        let ir_unmat = build_problem(
            fem,
            "cpu",
            dt_s,
            build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
            Some(SolvedAntennaBindingSpec {
                asset_id: "asset_x",
                solution_id: "sol_x",
                content_digest: &fake_digest,
                drive: solved_drive_ir(1.0e-2),
            }),
        );
        let plan_unmat = plan(&ir_unmat).expect("plan with valid refs should succeed");
        let dir = TempDirGuard::new(if fem { "unmat-fem" } else { "unmat-fdm" });
        let run_err = run_planned_problem(&ir_unmat, &plan_unmat, dt_s, dir.path())
            .expect_err("running without materializing SolvedAntennaDrive must fail closed");
        assert!(
            run_err.message.contains("mtj_field_line_basis_missing"),
            "expected mtj_field_line_basis_missing, got: {}",
            run_err.message
        );
    }

    // 3. Tampered payload SHA-256 and missing carrier sample coordinate fail closed on both FEM and FDM.
    let base_ir = build_problem(
        true,
        "cpu",
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_tamper",
            solution_id: "sol_tamper",
            content_digest: &fake_digest,
            drive: solved_drive_ir(1.0e-2),
        }),
    );
    let fem_nodes = match &plan(&base_ir).unwrap().backend_plan {
        BackendPlanIR::Fem(f) => deduplicate_coords(&f.mesh.nodes),
        _ => unreachable!(),
    };
    let (good_digest, good_asset) = build_synthetic_antenna_asset(
        "asset_tamper",
        "sol_tamper",
        "port_1",
        &fem_nodes,
        L1_M + 0.5 * L2_M,
    );
    let ir_good = build_problem(
        true,
        "cpu",
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_tamper",
            solution_id: "sol_tamper",
            content_digest: &good_digest,
            drive: solved_drive_ir(1.0e-2),
        }),
    );
    let mut tampered = good_asset.clone();
    tampered.payloads.last_mut().unwrap().bytes[0] ^= 0xFF;
    let tampered_assets = BTreeMap::from([("asset_tamper".to_string(), tampered)]);
    let mut plan_good = plan(&ir_good).unwrap();
    let BackendPlanIR::Fem(fem_plan) = &mut plan_good.backend_plan else {
        unreachable!()
    };
    let err_tamper = materialize_fem_solved_antenna_drives_v03(&ir_good, fem_plan, &tampered_assets)
        .expect_err("tampered payload must fail SHA-256 verification");
    assert!(
        err_tamper.message.contains("sha256") || err_tamper.message.contains("mismatch"),
        "unexpected tamper error: {}",
        err_tamper.message
    );

    // Truncated sample carrier (drops one node coordinate -> node lookup/shape mismatch fails closed)
    let (short_digest, short_asset) = build_synthetic_antenna_asset(
        "asset_tamper",
        "sol_tamper",
        "port_1",
        &fem_nodes[..fem_nodes.len() - 1],
        L1_M + 0.5 * L2_M,
    );
    let ir_short = build_problem(
        true,
        "cpu",
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_tamper",
            solution_id: "sol_tamper",
            content_digest: &short_digest,
            drive: solved_drive_ir(1.0e-2),
        }),
    );
    let mut plan_short = plan(&ir_short).unwrap();
    let BackendPlanIR::Fem(fem_short) = &mut plan_short.backend_plan else {
        unreachable!()
    };
    let short_assets = BTreeMap::from([("asset_tamper".to_string(), short_asset)]);
    let err_short =
        materialize_fem_solved_antenna_drives_v03(&ir_short, fem_short, &short_assets)
            .expect_err("missing target sample coordinate must fail closed");
    assert!(
        !err_short.message.is_empty(),
        "expected error for incomplete sample carrier"
    );

    // Same fail-closed check on multilayer FDM with FEM-sized carrier (outside FDM cell centers)
    let ir_fdm_bad = build_problem(
        false,
        "cpu",
        dt_s,
        build_circuit_2t_fl(serde_json::json!({"drive_id": "ant_fl"})),
        Some(SolvedAntennaBindingSpec {
            asset_id: "asset_tamper",
            solution_id: "sol_tamper",
            content_digest: &good_digest,
            drive: solved_drive_ir(1.0e-2),
        }),
    );
    let mut plan_fdm_bad = plan(&ir_fdm_bad).unwrap();
    let BackendPlanIR::FdmMultilayer(ml_bad) = &mut plan_fdm_bad.backend_plan else {
        unreachable!()
    };
    let good_assets = BTreeMap::from([("asset_tamper".to_string(), good_asset)]);
    materialize_fdm_multilayer_solved_antenna_drives_v03(&ir_fdm_bad, ml_bad, &good_assets)
        .expect_err("FDM multilayer projection onto FEM node carrier must fail closed");
}
