#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

use fullmag_engine::fdm::cpu::transport::{
    ChargeBoundaryCondition, ChargeBoundaryConditions, CoupledChargeSpinBoundaryConditions,
    CoupledChargeSpinMaterialFields, CoupledChargeSpinProblem, CoupledChargeSpinSolverConfig,
    OrientedSpinInterface, ReciprocalConstitutiveMaterial, SpinBoundaryCondition,
    SpinBoundaryConditions, SpinInterfaceLaw, SpinMemoryLossReservoirLaw, SpinReactionLengths,
    SpinTorqueTargets, StructuredSpinFace,
};
use fullmag_engine::{CellSize, GridShape};
use fullmag_ir::{
    cell_jacobian_determinants, cell_scaled_jacobians, cell_volume,
    mixed_v3_body_material_field_digest, mixed_v3_certificate_digest,
    mixed_v3_deterministic_inputs, mixed_v3_element_order_digest,
    mixed_v3_interface_marker_digest, mixed_v3_node_order_digest,
    mixed_v3_scalar_tie_pairs_digest, validate_mixed_layer_topology_certificate_v3_against_mesh,
    BackendPlanIR, BackendPolicyIR, BackendTarget, BodyMaterialFieldV3IR, BodyPairContactV3IR,
    ChargeBoundaryIR, ChargePotentialGaugeIR, ChargeSolverPolicyIR, ChargeTransportDefinitionIR,
    ChargeTransportMaterialAssignmentIR, ChargeTransportMaterialIR, CurrentModuleIR,
    CurrentTransportModelIR, DisabledReactionIR, DiscretizationHintsIR, DynamicsIR, EnergyTermIR,
    ExactSweepEvidenceV3IR, ExecutionDevice, ExecutionMode, ExecutionPrecision, FemCellMeshPartIR,
    FemCellTypeIR, FemConnectivityIR, FemDomainMeshAssetIR, FemDomainRegionMarkerIR,
    FemFacetConnectivityIR, FemFacetRoleIR, FemFacetTypeIR, FemHintsIR, FemPlanIR,
    FemSharedDomainBuildReportIR, GeometryAssetsIR, GeometryEntryIR, GeometryIR,
    InitialMagnetizationIR, InterfaceFacetPairV3IR, InterfaceMarkerV3IR,
    LinearTransportSolverPolicyIR, MagnetIR, MagneticRegionV3IR, MaterialIR, MeshIR,
    MixedLayerTopologyCertificateV3IR, OutputIR, PhysicsObjectIR, PhysicsObjectTypeIR, ProblemIR,
    ProblemMeta, ReactionLengthIR, RegionIR, RegionRefIR, RequestedTransportExecutionIR,
    SamplingIR, SpacerRegionV3IR, SpinBoundaryIR, SpinInterfaceIR, SpinMemoryLossReservoirIR,
    SpinSolverPolicyIR, SpinTorqueModuleIR, SpinTransportMaterialAssignmentIR,
    SpinTransportMaterialIR, SpinTransportModeIR, SpinTransportModuleIR, StudyIR, SurfaceRefIR,
    SurfaceSelectorIR, TransportCouplingIR, TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR,
    TunnelBreakdownPolicyIR, TunnelRefreshModeIR, ValidationProfileIR, IR_VERSION,
    MIXED_CERTIFICATE_V3_SCHEMA_VERSION, MIXED_V3_GMSH_VERSION, MIXED_V3_QUALITY_METRIC,
    MIXED_V3_STRATEGY_BODY_ONLY, MTJ_SCHEMA_VERSION,
};
use fullmag_plan::plan;
use fullmag_runner::{
    attempt_fem_tier2_pgbb_relax_step, run_fem_tier2_spin_transport_session, run_problem,
    FemTier2InterfaceObsSummary, FemTier2SessionResult, RunStatus, MU0,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

static FEM_GPU_TEST_LOCK: Mutex<()> = Mutex::new(());

const CONSTITUTIVE_V1: &str = "transport_constitutive.reciprocal.fullmag.v1";
const TIER2_OPERATOR_V1: &str = "fem_charge_spin_broken_h1_mortar.v1";
const RESIDUAL_V1: &str = "transport_balance_integrated_l2.v1";
const CONFORMING_CHARGE_OP_V1: &str = "fem_charge_conforming_h1_p1.transparent.v1";
const CONFORMING_SPIN_OP_V1: &str = "fem_charge_spin_conforming_h1_p1.transparent.v1";
const CONFORMING_CHARGE_RES_V1: &str = "charge_balance_integrated_l2.v1";
const GAMMA0_DEFAULT: f64 = 2.211e5;

fn assert_scalar_close(label: &str, actual: f64, expected: f64, rtol: f64, atol: f64) {
    assert!(
        actual.is_finite() && expected.is_finite(),
        "{label}: non-finite values actual={actual} expected={expected}"
    );
    let diff = (actual - expected).abs();
    let scale = expected.abs().max(actual.abs());
    let tol = (rtol * scale).max(atol);
    assert!(
        diff <= tol,
        "{label}: actual={actual:.9e} expected={expected:.9e} diff={diff:.3e} tol={tol:.3e}"
    );
}

fn assert_vec3_close(label: &str, actual: [f64; 3], expected: [f64; 3], rtol: f64, atol: f64) {
    let diff = ((actual[0] - expected[0]).powi(2)
        + (actual[1] - expected[1]).powi(2)
        + (actual[2] - expected[2]).powi(2))
    .sqrt();
    let norm_exp =
        (expected[0].powi(2) + expected[1].powi(2) + expected[2].powi(2)).sqrt();
    let norm_act = (actual[0].powi(2) + actual[1].powi(2) + actual[2].powi(2)).sqrt();
    let tol = (rtol * norm_exp.max(norm_act)).max(atol);
    assert!(
        diff <= tol,
        "{label}: actual={actual:?} expected={expected:?} diff={diff:.3e} tol={tol:.3e}"
    );
}

fn mesh_cell_volume(mesh: &MeshIR, elem_idx: usize) -> f64 {
    let cell_type = mesh.cells.types[elem_idx];
    let nodes = mesh.cells.item_nodes(elem_idx).expect("cell nodes");
    let pts: Vec<[f64; 3]> = nodes.iter().map(|&n| mesh.nodes[n as usize]).collect();
    cell_volume(cell_type, &pts).unwrap()
}

fn compute_cert_v3_mesh_stats(
    mesh: &MeshIR,
) -> (
    BTreeMap<String, BTreeMap<String, u64>>,
    BTreeMap<String, BTreeMap<String, u64>>,
    BTreeMap<String, BTreeMap<String, u64>>,
    BTreeMap<String, f64>,
    BTreeMap<String, f64>,
    BTreeMap<String, f64>,
) {
    let mut by_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut by_part: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut jacobians: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    let mut scaled_jacobians: BTreeMap<String, Vec<f64>> = BTreeMap::new();

    for (ord, &cell_type) in mesh.cells.types.iter().enumerate() {
        let fam = match cell_type {
            FemCellTypeIR::Tet4 => "tet4",
            FemCellTypeIR::Pyramid5 => "pyramid5",
            FemCellTypeIR::Prism6 => "prism6",
            FemCellTypeIR::Hex8 => "hex8",
        };
        let part_str = match mesh.cells.mesh_parts[ord] {
            FemCellMeshPartIR::Magnetic => "magnetic",
            FemCellMeshPartIR::TransitionAir => "transition_air",
            FemCellMeshPartIR::FarAir => "far_air",
        };
        *by_marker
            .entry(mesh.element_markers[ord].to_string())
            .or_default()
            .entry(fam.to_string())
            .or_default() += 1;
        *by_part
            .entry(part_str.to_string())
            .or_default()
            .entry(fam.to_string())
            .or_default() += 1;

        let pts: Vec<[f64; 3]> = mesh
            .cells
            .item_nodes(ord)
            .unwrap()
            .iter()
            .map(|&n| mesh.nodes[n as usize])
            .collect();
        jacobians
            .entry(fam.to_string())
            .or_default()
            .extend(cell_jacobian_determinants(cell_type, &pts));
        scaled_jacobians
            .entry(fam.to_string())
            .or_default()
            .extend(cell_scaled_jacobians(cell_type, &pts));
    }

    let mut facets_by_role_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for (ord, &role) in mesh.facets.roles.iter().enumerate() {
        let role_str = match role {
            FemFacetRoleIR::Exterior => "exterior",
            FemFacetRoleIR::MaterialInterface => "material_interface",
            FemFacetRoleIR::PeriodicSeam => "periodic_seam",
        };
        let ft_str = match mesh.facets.types[ord] {
            FemFacetTypeIR::Tri3 => "tri3",
            FemFacetTypeIR::Quad4 => "quad4",
        };
        let key = format!("{role_str}:{}", mesh.boundary_markers[ord]);
        *facets_by_role_marker
            .entry(key)
            .or_default()
            .entry(ft_str.to_string())
            .or_default() += 1;
    }

    let jmin_map = jacobians
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().min_by(f64::total_cmp).unwrap()))
        .collect();
    let mut sjmin_map = BTreeMap::new();
    let mut sjp05_map = BTreeMap::new();
    for (k, mut v) in scaled_jacobians {
        v.sort_by(f64::total_cmp);
        sjmin_map.insert(k.clone(), v[0]);
        let pos = (v.len() - 1) as f64 * 0.05;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        let w = pos - lo as f64;
        sjp05_map.insert(k, v[lo] * (1.0 - w) + v[hi] * w);
    }

    (
        by_marker,
        by_part,
        facets_by_role_marker,
        jmin_map,
        sjmin_map,
        sjp05_map,
    )
}

fn linear_policy() -> LinearTransportSolverPolicyIR {
    LinearTransportSolverPolicyIR {
        relative_tolerance: 1.0e-12,
        absolute_tolerance: 0.0,
        max_iterations: 4000,
    }
}

fn device_str(device: ExecutionDevice) -> &'static str {
    match device {
        ExecutionDevice::Gpu => "gpu",
        ExecutionDevice::Cpu => "cpu",
        ExecutionDevice::Auto => "auto",
    }
}

fn make_problem_meta(name: &str, device: ExecutionDevice) -> ProblemMeta {
    let mut meta = ProblemMeta {
        name: name.to_string(),
        description: None,
        script_language: "python".to_string(),
        script_source: None,
        script_api_version: IR_VERSION.to_string(),
        serializer_version: IR_VERSION.to_string(),
        entrypoint_kind: "build".to_string(),
        source_hash: None,
        runtime_metadata: BTreeMap::new(),
        backend_revision: None,
        seeds: Vec::new(),
    };
    meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({
            "device": device_str(device),
            "execution_precision": "double",
        }),
    );
    meta
}

fn build_bilayer_column_problem(
    name: &str,
    lx: f64,
    ly: f64,
    l1: f64,
    l2: f64,
    nz_pt: usize,
    nz_fm: usize,
    lambda_sf_pt_m: f64,
    m_fm: [f64; 3],
    device: ExecutionDevice,
    dt_s: f64,
) -> ProblemIR {
    assert!(nz_pt >= 1 && nz_fm >= 1);
    let m_norm = (m_fm[0] * m_fm[0] + m_fm[1] * m_fm[1] + m_fm[2] * m_fm[2]).sqrt();
    let m_fm = [m_fm[0] / m_norm, m_fm[1] / m_norm, m_fm[2] / m_norm];

    let xy_pts = [[0.0, 0.0], [lx, 0.0], [lx, ly], [0.0, ly]];
    let mut nodes: Vec<[f64; 3]> = Vec::new();
    for k in 0..=nz_pt {
        let z = l1 * (k as f64) / (nz_pt as f64);
        for &[x, y] in &xy_pts {
            nodes.push([x, y, z]);
        }
    }
    let fm_node_base = nodes.len() as u32;
    for k in 0..=nz_fm {
        let z = l1 + l2 * (k as f64) / (nz_fm as f64);
        for &[x, y] in &xy_pts {
            nodes.push([x, y, z]);
        }
    }

    let mut cell_nodes = Vec::new();
    let mut cell_offsets = Vec::new();
    let mut cell_types = Vec::new();
    let mut mesh_parts = Vec::new();
    let mut element_markers = Vec::new();
    let mut push_prism_layer = |base_layer: u32, marker: u32| {
        let b = base_layer;
        let t = base_layer + 4;
        for tri in [[b, b + 1, b + 2, t, t + 1, t + 2], [b, b + 2, b + 3, t, t + 2, t + 3]] {
            cell_types.push(FemCellTypeIR::Prism6);
            cell_offsets.push(cell_nodes.len() as u32);
            cell_nodes.extend_from_slice(&tri);
            mesh_parts.push(FemCellMeshPartIR::Magnetic);
            element_markers.push(marker);
        }
    };
    for k in 0..nz_pt {
        push_prism_layer((k * 4) as u32, 1);
    }
    for k in 0..nz_fm {
        push_prism_layer(fm_node_base + (k * 4) as u32, 2);
    }
    cell_offsets.push(cell_nodes.len() as u32);
    let elem_count = cell_types.len();

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = Vec::new();
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut push_facet = |ftype: FemFacetTypeIR, role: FemFacetRoleIR, marker: u32, ns: &[u32]| -> u64 {
        let ord = facet_types.len() as u64;
        facet_types.push(ftype);
        facet_roles.push(role);
        facet_offsets.push(facet_nodes.len() as u32);
        facet_nodes.extend_from_slice(ns);
        boundary_markers.push(marker);
        ord
    };

    // pt bottom z = 0 (exterior marker 3)
    push_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, 3, &[0, 2, 1]);
    push_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, 3, &[0, 3, 2]);
    // pt top minus interface z = l1 (marker 102)
    let pt_top = (nz_pt * 4) as u32;
    let m_ord0 = push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        102,
        &[pt_top, pt_top + 1, pt_top + 2],
    );
    let m_ord1 = push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        102,
        &[pt_top, pt_top + 2, pt_top + 3],
    );
    // fm bottom plus interface z = l1 (marker 103)
    let p_ord0 = push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        103,
        &[fm_node_base, fm_node_base + 1, fm_node_base + 2],
    );
    let p_ord1 = push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        103,
        &[fm_node_base, fm_node_base + 2, fm_node_base + 3],
    );
    // fm top z = l1 + l2 (exterior marker 3)
    let fm_top = fm_node_base + (nz_fm * 4) as u32;
    push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        3,
        &[fm_top, fm_top + 1, fm_top + 2],
    );
    push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        3,
        &[fm_top, fm_top + 2, fm_top + 3],
    );
    // sidewalls (marker 3)
    for k in 0..nz_pt {
        let b = (k * 4) as u32;
        let t = b + 4;
        for &(a0, a1) in &[(0u32, 1u32), (1, 2), (2, 3), (3, 0)] {
            push_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                3,
                &[b + a0, b + a1, t + a1, t + a0],
            );
        }
    }
    for k in 0..nz_fm {
        let b = fm_node_base + (k * 4) as u32;
        let t = b + 4;
        for &(a0, a1) in &[(0u32, 1u32), (1, 2), (2, 3), (3, 0)] {
            push_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                3,
                &[b + a0, b + a1, t + a1, t + a0],
            );
        }
    }
    facet_offsets.push(facet_nodes.len() as u32);
    let facet_count = facet_types.len();

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: name.to_string(),
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..elem_count as u64).collect(),
            mesh_parts,
        },
        element_markers,
        facets: FemFacetConnectivityIR {
            global_ordinals: (0..facet_count as u64).collect(),
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: Default::default(),
    };

    let area = 0.5 * lx * ly;
    let pt_nodes: BTreeSet<u32> = (0..fm_node_base).collect();
    let fm_nodes: BTreeSet<u32> = (fm_node_base..(mesh.nodes.len() as u32)).collect();
    let pt_elems: Vec<u64> = (0..(nz_pt * 2) as u64).collect();
    let fm_elems: Vec<u64> = ((nz_pt * 2) as u64..(elem_count as u64)).collect();
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_pt = mixed_v3_node_order_digest(&pt_nodes);
    let nod_fm = mixed_v3_node_order_digest(&fm_nodes);
    let eod_pt = mixed_v3_element_order_digest(&pt_elems);
    let eod_fm = mixed_v3_element_order_digest(&fm_elems);

    let mut iface = InterfaceMarkerV3IR {
        marker_name: "Gamma_pt_fm".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "pt".to_string(),
        plus_object_id: Some("fm".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: "split_coincident_pair".to_string(),
        facet_count: 2,
        area_m2: lx * ly,
        max_in_plane_offset_m: 0.0,
        facet_pairs: vec![
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: m_ord0,
                plus_facet_global_ordinal: p_ord0,
                minus_nodes: [pt_top, pt_top + 1, pt_top + 2],
                plus_nodes: [fm_node_base, fm_node_base + 1, fm_node_base + 2],
                area_m2: area,
            },
            InterfaceFacetPairV3IR {
                minus_facet_global_ordinal: m_ord1,
                plus_facet_global_ordinal: p_ord1,
                minus_nodes: [pt_top, pt_top + 2, pt_top + 3],
                plus_nodes: [fm_node_base, fm_node_base + 2, fm_node_base + 3],
                area_m2: area,
            },
        ],
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    iface.interface_topology_digest = mixed_v3_interface_marker_digest(&iface).unwrap();

    let mut field_pt = BodyMaterialFieldV3IR {
        object_id: "pt".to_string(),
        field_basis: "element_dg0".to_string(),
        coefficient_domains: vec![
            "Ms".into(),
            "Aex".into(),
            "alpha".into(),
            "Ku1".into(),
            "anisotropy_axis".into(),
        ],
        air_interpolation_policy: "forbidden".to_string(),
        cross_body_interpolation_policy: "forbidden".to_string(),
        node_order_digest: nod_pt.clone(),
        element_order_digest: eod_pt.clone(),
        field_digest: String::new(),
        values: BTreeMap::from([
            ("Ms".into(), serde_json::json!(0.0)),
            ("Aex".into(), serde_json::json!(0.0)),
            ("alpha".into(), serde_json::json!(0.0)),
            ("Ku1".into(), serde_json::json!(0.0)),
            ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
        ]),
    };
    field_pt.field_digest =
        mixed_v3_body_material_field_digest(&field_pt, "v3", &topo, 1, 1).unwrap();

    let mut field_fm = BodyMaterialFieldV3IR {
        object_id: "fm".to_string(),
        field_basis: "element_dg0".to_string(),
        coefficient_domains: vec![
            "Ms".into(),
            "Aex".into(),
            "alpha".into(),
            "Ku1".into(),
            "anisotropy_axis".into(),
        ],
        air_interpolation_policy: "forbidden".to_string(),
        cross_body_interpolation_policy: "forbidden".to_string(),
        node_order_digest: nod_fm.clone(),
        element_order_digest: eod_fm.clone(),
        field_digest: String::new(),
        values: BTreeMap::from([
            ("Ms".into(), serde_json::json!(1.0e6)),
            ("Aex".into(), serde_json::json!(1.5e-11)),
            ("alpha".into(), serde_json::json!(0.02)),
            ("Ku1".into(), serde_json::json!(0.0)),
            ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
        ]),
    };
    field_fm.field_digest =
        mixed_v3_body_material_field_digest(&field_fm, "v3", &topo, 2, 2).unwrap();

    let ties = vec![
        [pt_top, fm_node_base],
        [pt_top + 1, fm_node_base + 1],
        [pt_top + 2, fm_node_base + 2],
        [pt_top + 3, fm_node_base + 3],
    ];
    let ties_digest = Some(mixed_v3_scalar_tie_pairs_digest(&ties));

    let (by_marker, by_part, facets_summary, jmin_map, sjmin_map, sjp05_map) =
        compute_cert_v3_mesh_stats(&mesh);
    let pt_planes: Vec<f64> = (0..=nz_pt)
        .map(|k| l1 * (k as f64) / (nz_pt as f64))
        .collect();
    let fm_planes: Vec<f64> = (0..=nz_fm)
        .map(|k| l1 + l2 * (k as f64) / (nz_fm as f64))
        .collect();

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "pt".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".into(), (nz_pt * 2) as u64)]),
                node_count: pt_nodes.len() as u64,
                element_count: (nz_pt * 2) as u64,
                volume_m3: lx * ly * l1,
                node_order_digest: nod_pt.clone(),
                element_order_digest: eod_pt,
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_pt as u32,
                    realized_layer_count: nz_pt as u32,
                    magnetic_plane_coordinates_m: pt_planes,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_pt,
                }),
            },
            MagneticRegionV3IR {
                object_id: "fm".to_string(),
                body_marker: 2,
                material_marker: 2,
                geometry_kind: "box".to_string(),
                frustum_radii_m: None,
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".into(), (nz_fm * 2) as u64)]),
                node_count: fm_nodes.len() as u64,
                element_count: (nz_fm * 2) as u64,
                volume_m3: lx * ly * l2,
                node_order_digest: nod_fm.clone(),
                element_order_digest: eod_fm,
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_fm as u32,
                    realized_layer_count: nz_fm as u32,
                    magnetic_plane_coordinates_m: fm_planes,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fm,
                }),
            },
        ],
        spacer_regions: Vec::new(),
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fm".to_string(),
            body_b: "pt".to_string(),
            contact_state: "touching_split_interface".to_string(),
            min_gap_m: 0.0,
            shared_node_count: 0,
            spacer_id: None,
            interface_marker_name: Some("Gamma_pt_fm".to_string()),
        }],
        interface_markers: vec![iface],
        body_material_fields: vec![field_pt, field_fm],
        scalar_potential_tie_pairs: ties,
        scalar_potential_tie_pairs_digest: ties_digest,
        requested_algorithm_3d: 1,
        transition_algorithm_3d: 1,
        tetrahedral_algorithm_3d: 1,
        optimizer: None,
        optimizer_iterations: 0,
        requested_sweep_direction: "z".to_string(),
        resolved_sweep_direction: "z".to_string(),
        transition_shell_thickness_m: 0.0,
        transition_shell_interface_tri3_count: 0,
        interface_marker: 102,
        outer_boundary_marker: 3,
        magnetic_bounds_min_m: [0.0, 0.0, 0.0],
        magnetic_bounds_max_m: [lx, ly, l1 + l2],
        airbox_bounds_min_m: [0.0, 0.0, 0.0],
        airbox_bounds_max_m: [lx, ly, l1 + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: jmin_map,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: sjmin_map,
        scaled_jacobian_p05_by_family: sjp05_map,
        magnetic_volume_m3: lx * ly * (l1 + l2),
        expected_magnetic_volume_m3: lx * ly * (l1 + l2),
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: 0.0,
        shared_domain_volume_m3: lx * ly * (l1 + l2),
        expected_shared_domain_volume_m3: lx * ly * (l1 + l2),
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
        facet_family_counts_by_role_marker: facets_summary,
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("NM|FM bilayer cert_v3 must validate");

    let region_markers = vec![
        FemDomainRegionMarkerIR {
            geometry_name: "pt".to_string(),
            marker: 1,
        },
        FemDomainRegionMarkerIR {
            geometry_name: "fm".to_string(),
            marker: 2,
        },
    ];
    let pt_reg = RegionRefIR {
        object_id: "pt".to_string(),
        region_id: None,
    };
    let fm_reg = RegionRefIR {
        object_id: "fm".to_string(),
        region_id: None,
    };
    let sidewalls: Vec<SurfaceRefIR> = ["left", "right", "front", "back"]
        .into_iter()
        .flat_map(|s| {
            [
                SurfaceRefIR {
                    object_id: "pt".to_string(),
                    surface_id: s.to_string(),
                    orientation: [1.0, 0.0, 0.0],
                },
                SurfaceRefIR {
                    object_id: "fm".to_string(),
                    surface_id: s.to_string(),
                    orientation: [1.0, 0.0, 0.0],
                },
            ]
        })
        .collect();

    ProblemIR {
        ir_version: IR_VERSION.to_string(),
        problem_meta: make_problem_meta(name, device),
        geometry: GeometryIR {
            entries: vec![
                GeometryEntryIR::Box {
                    name: "pt".to_string(),
                    size: [lx, ly, l1],
                },
                GeometryEntryIR::Box {
                    name: "fm".to_string(),
                    size: [lx, ly, l2],
                },
            ],
        },
        geometry_assets: Some(GeometryAssetsIR {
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
                    effective_per_object_targets: Default::default(),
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
        }),
        regions: vec![
            RegionIR {
                name: "pt".to_string(),
                geometry: "pt".to_string(),
            },
            RegionIR {
                name: "fm".to_string(),
                geometry: "fm".to_string(),
            },
        ],
        object_regions: Vec::new(),
        materials: vec![MaterialIR {
            name: "fm_mat".to_string(),
            saturation_magnetisation: 1.0e6,
            exchange_stiffness: 1.5e-11,
            damping: 0.02,
            uniaxial_anisotropy: None,
            anisotropy_axis: None,
            uniaxial_anisotropy_k2: None,
            cubic_anisotropy_kc1: None,
            cubic_anisotropy_kc2: None,
            cubic_anisotropy_kc3: None,
            cubic_anisotropy_axis1: None,
            cubic_anisotropy_axis2: None,
            ms_field: None,
            a_field: None,
            alpha_field: None,
            ku_field: None,
            ku2_field: None,
            kc1_field: None,
            kc2_field: None,
            kc3_field: None,
            interfacial_dmi: None,
            bulk_dmi: None,
            dind_field: None,
            dbulk_field: None,
            exchange_stiffness_perp: None,
            a_perp_field: None,
            curie_temperature: None,
            curie_temperature_field: None,
        }],
        material_parameter_fields: Vec::new(),
        magnets: vec![MagnetIR {
            object_id: Some("fm".to_string()),
            name: "fm".to_string(),
            region: "fm".to_string(),
            material: "fm_mat".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform { value: m_fm }),
            absorbing_boundary: None,
        }],
        selections: Vec::new(),
        magnetization_constraints: Vec::new(),
        couplings: Vec::new(),
        planar_monitors: Vec::new(),
        energy_terms: vec![EnergyTermIR::Exchange],
        study: StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: GAMMA0_DEFAULT,
                integrator: "rk45".to_string(),
                fixed_timestep: Some(dt_s),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![OutputIR::Scalar {
                    name: "E_ex".to_string(),
                    every_seconds: dt_s,
                }],
            },
            mechanics: None,
        },
        backend_policy: BackendPolicyIR {
            requested_backend: BackendTarget::Fem,
            execution_precision: ExecutionPrecision::Double,
            fdm_precision_policy: None,
            discretization_hints: Some(DiscretizationHintsIR {
                fdm: None,
                fem: Some(FemHintsIR {
                    p2_formulation: None,
                    geometry_order: None,
                    gpu_bb_preconditioner: None,
                    order: 1,
                    hmax: lx,
                    mesh: None,
                    demag_solver_policy: None,
                }),
                hybrid: None,
            }),
        },
        validation_profile: ValidationProfileIR {
            execution_mode: ExecutionMode::Strict,
        },
        current_modules: vec![CurrentModuleIR::CurrentTransport {
            name: "charge".to_string(),
            model: CurrentTransportModelIR::MagnetoresistivePoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::Bidirectional,
            time_envelope: None,
            definition: Some(ChargeTransportDefinitionIR {
                domain: vec![pt_reg.clone(), fm_reg.clone()],
                materials: vec![
                    ChargeTransportMaterialAssignmentIR {
                        region: pt_reg.clone(),
                        material: ChargeTransportMaterialIR {
                            sigma_spm: 5.0e6,
                            sigma_parallel_spm: Some(5.0e6),
                            sigma_perpendicular_spm: Some(5.0e6),
                            sigma_ahe_spm: Some(0.0),
                        },
                    },
                    ChargeTransportMaterialAssignmentIR {
                        region: fm_reg.clone(),
                        material: ChargeTransportMaterialIR {
                            sigma_spm: 2.0e6,
                            sigma_parallel_spm: Some(2.2e6),
                            sigma_perpendicular_spm: Some(1.9e6),
                            sigma_ahe_spm: Some(0.0),
                        },
                    },
                ],
                boundaries: vec![
                    ChargeBoundaryIR::VoltageElectrode {
                        id: "drive".to_string(),
                        surfaces: vec![SurfaceRefIR {
                            object_id: "pt".to_string(),
                            surface_id: "bottom".to_string(),
                            orientation: [0.0, 0.0, -1.0],
                        }],
                        potential_v: 0.05,
                    },
                    ChargeBoundaryIR::VoltageElectrode {
                        id: "ground".to_string(),
                        surfaces: vec![SurfaceRefIR {
                            object_id: "fm".to_string(),
                            surface_id: "top".to_string(),
                            orientation: [0.0, 0.0, 1.0],
                        }],
                        potential_v: 0.0,
                    },
                    ChargeBoundaryIR::Insulating {
                        id: "sidewalls".to_string(),
                        surfaces: sidewalls.clone(),
                    },
                ],
                gauge: ChargePotentialGaugeIR::DirichletReference,
                solver: ChargeSolverPolicyIR {
                    engine: "auto".to_string(),
                    linear: linear_policy(),
                    physical_residual_version: RESIDUAL_V1.to_string(),
                    operator_version: TIER2_OPERATOR_V1.to_string(),
                },
                conservative_current_view: None,
                conservative_current_source: None,
                external_lead_preparation: None,
                structured_current_closure: None,
            }),
        }],
        field_drives: Vec::new(),
        mask_field_drives: Vec::new(),
        antenna_port_modes: Vec::new(),
        antenna_field_solve_stages: Vec::new(),
        antenna_target_projections: Vec::new(),
        solved_antenna_drives: Vec::new(),
        antenna_spectrum_requests: Vec::new(),
        excitation_analysis: None,
        spin_torque_modules: vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".to_string(),
            id: "t2_torque".to_string(),
            solve_id: "spin".to_string(),
            target: fm_reg.clone(),
            formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
        }],
        spin_transport_modules: vec![SpinTransportModuleIR {
            schema_version: "spin_transport.v1".to_string(),
            id: "spin".to_string(),
            current_source_id: "charge".to_string(),
            mode: SpinTransportModeIR::Steady,
            domain: vec![pt_reg.clone(), fm_reg.clone()],
            materials: vec![
                SpinTransportMaterialAssignmentIR {
                    region: pt_reg.clone(),
                    material: SpinTransportMaterialIR {
                        sigma_s_spm: 5.0e6,
                        polarization_p: 0.0,
                        theta_sh: 0.12,
                        lambda_sf_m: lambda_sf_pt_m,
                        lambda_j_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                        lambda_phi_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
                        spin_capacitance_as_per_v_m3: None,
                        capacitance_formula_version: None,
                        density_of_states_per_spin_j_inv_m3: None,
                    },
                },
                SpinTransportMaterialAssignmentIR {
                    region: fm_reg.clone(),
                    material: SpinTransportMaterialIR {
                        sigma_s_spm: 2.0e6,
                        polarization_p: 0.4,
                        theta_sh: 0.0,
                        lambda_sf_m: 1.0e-8,
                        lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
                        lambda_phi_m: ReactionLengthIR::Enabled(4.0e-9),
                        spin_capacitance_as_per_v_m3: None,
                        capacitance_formula_version: None,
                        density_of_states_per_spin_j_inv_m3: None,
                    },
                },
            ],
            interfaces: vec![SpinInterfaceIR::MixingConductance {
                id: "pt_fm".to_string(),
                normal_to_ferromagnet: [0.0, 0.0, 1.0],
                normal_side: pt_reg,
                ferromagnet_side: fm_reg,
                normal_surface: Some(SurfaceRefIR {
                    object_id: "pt".to_string(),
                    surface_id: "z+".to_string(),
                    orientation: [0.0, 0.0, 1.0],
                }),
                ferromagnet_surface: Some(SurfaceRefIR {
                    object_id: "fm".to_string(),
                    surface_id: "z-".to_string(),
                    orientation: [0.0, 0.0, -1.0],
                }),
                g_up_spm2: 1.8e14,
                g_down_spm2: 0.6e14,
                g_r_spm2: 4.2e14,
                g_i_spm2: 0.7e14,
                g_sml_spm2: 0.0,
                spin_memory_loss: Some(SpinMemoryLossReservoirIR {
                    g_n_spm2: 1.2e14,
                    g_f_spm2: 0.9e14,
                    g_lattice_spm2: 0.8e14,
                    formula_version: "sml_reservoir.fullmag.v2".to_string(),
                }),
                absorption: "full".to_string(),
                formula_version: "magnetoelectronic.fullmag.v2".to_string(),
            }],
            boundaries: vec![
                SpinBoundaryIR::SpecifiedSpinPotential {
                    id: "pt_spin_inj".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "pt".to_string(),
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    }],
                    spin_potential_v: [0.04, 0.01, 0.0],
                },
                SpinBoundaryIR::SpinSink {
                    id: "fm_sink".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "fm".to_string(),
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    }],
                },
                SpinBoundaryIR::SpinInsulating {
                    id: "sidewalls".to_string(),
                    surfaces: sidewalls,
                },
            ],
            solver: SpinSolverPolicyIR {
                engine: "auto".to_string(),
                linear: linear_policy(),
                physical_residual_version: RESIDUAL_V1.to_string(),
                operator_version: TIER2_OPERATOR_V1.to_string(),
                default_external_boundary: "spin_insulating".to_string(),
                reciprocal_nonlinear: None,
            },
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Fem,
                device,
                precision: ExecutionPrecision::Double,
                execution_mode: ExecutionMode::Strict,
            },
            constitutive_version: CONSTITUTIVE_V1.to_string(),
        }],
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        temperature: None,
        elastic_materials: Vec::new(),
        elastic_bodies: Vec::new(),
        magnetostriction_laws: Vec::new(),
        elasticity_modules: Vec::new(),
        magnetoelastic_modules: Vec::new(),
        piezoelectric_modules: Vec::new(),
        acoustic_drives: Vec::new(),
        mechanical_bcs: Vec::new(),
        mechanical_loads: Vec::new(),
        electric_bcs: Vec::new(),
        mechanical_interfaces: Vec::new(),
        equilibrium_mechanical_state: None,
        air_box_policy: None,
        pbc: None,
        mesh_semantics: None,
        physics_graph: None,
        physics_objects: vec![
            PhysicsObjectIR::new("pt", "pt", PhysicsObjectTypeIR::Conductor, "pt"),
            PhysicsObjectIR::new("fm", "fm", PhysicsObjectTypeIR::Ferromagnet, "fm"),
        ],
        mtj_schema_version: None,
        exchange_bias_interfaces: Vec::new(),
        interfacial_anisotropies: Vec::new(),
        tunnel_barriers: Vec::new(),
        external_circuits: Vec::new(),
        voronoi_fields: Vec::new(),
        material_field_assets: Vec::new(),
        thermodynamics: None,
    }
}

fn build_d40nm_pmtj_cylinder_problem(
    is_2b: bool,
    device: ExecutionDevice,
) -> ProblemIR {
    let r_outer = 20.0e-9_f64;
    let r_mid = 10.0e-9_f64;
    let l1 = 4.0e-9_f64;
    let t_b = 1.0e-9_f64;
    let l2 = 4.0e-9_f64;
    let n_sec = 16usize;
    let nz_rl = 2usize;
    let nz_fl = 2usize;
    let z_fl_bot = if is_2b { l1 + t_b } else { l1 };
    let z_top = z_fl_bot + l2;

    // 2D disk triangulation: node 0 = center, 1..=n_sec = mid ring, (n_sec+1)..=(2*n_sec) = outer ring
    let ring_stride = 1 + 2 * n_sec;
    let mut xy = Vec::with_capacity(ring_stride);
    xy.push([0.0, 0.0]);
    for &radius in &[r_mid, r_outer] {
        for s in 0..n_sec {
            let theta = 2.0 * std::f64::consts::PI * (s as f64) / (n_sec as f64);
            xy.push([radius * theta.cos(), radius * theta.sin()]);
        }
    }
    let mut disk_tris: Vec<[usize; 3]> = Vec::with_capacity(3 * n_sec);
    let mut outer_edges: Vec<[usize; 2]> = Vec::with_capacity(n_sec);
    for s in 0..n_sec {
        let s_next = (s + 1) % n_sec;
        let i0 = 1 + s;
        let i1 = 1 + s_next;
        let o0 = 1 + n_sec + s;
        let o1 = 1 + n_sec + s_next;
        disk_tris.push([0, i0, i1]);
        disk_tris.push([i0, o0, o1]);
        disk_tris.push([i0, o1, i1]);
        outer_edges.push([o0, o1]);
    }
    let tri_area_2d = |tri: [usize; 3]| -> f64 {
        let a = xy[tri[0]];
        let b = xy[tri[1]];
        let c = xy[tri[2]];
        0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1])).abs()
    };

    let mut nodes: Vec<[f64; 3]> = Vec::new();
    let mut push_slice = |z: f64| -> usize {
        let base = nodes.len();
        for &[x, y] in &xy {
            nodes.push([x, y, z]);
        }
        base
    };

    let mut rl_slices = Vec::with_capacity(nz_rl + 1);
    for k in 0..=nz_rl {
        rl_slices.push(push_slice(l1 * (k as f64) / (nz_rl as f64)));
    }
    let mut fl_slices = Vec::with_capacity(nz_fl + 1);
    for k in 0..=nz_fl {
        fl_slices.push(push_slice(z_fl_bot + l2 * (k as f64) / (nz_fl as f64)));
    }

    let mut cell_nodes = Vec::new();
    let mut cell_offsets = Vec::new();
    let mut cell_types = Vec::new();
    let mut mesh_parts = Vec::new();
    let mut element_markers = Vec::new();

    let mut push_prism_slice =
        |b_off: usize, t_off: usize, part: FemCellMeshPartIR, marker: u32| {
            for &tri in &disk_tris {
                cell_types.push(FemCellTypeIR::Prism6);
                cell_offsets.push(cell_nodes.len() as u32);
                cell_nodes.extend_from_slice(&[
                    (b_off + tri[0]) as u32,
                    (b_off + tri[1]) as u32,
                    (b_off + tri[2]) as u32,
                    (t_off + tri[0]) as u32,
                    (t_off + tri[1]) as u32,
                    (t_off + tri[2]) as u32,
                ]);
                mesh_parts.push(part);
                element_markers.push(marker);
            }
        };

    for k in 0..nz_rl {
        push_prism_slice(rl_slices[k], rl_slices[k + 1], FemCellMeshPartIR::Magnetic, 1);
    }
    let rl_elem_end = nz_rl * disk_tris.len();
    let fl_elem_start = rl_elem_end;
    for k in 0..nz_fl {
        push_prism_slice(fl_slices[k], fl_slices[k + 1], FemCellMeshPartIR::Magnetic, 2);
    }
    let fl_elem_end = fl_elem_start + nz_fl * disk_tris.len();
    if is_2b {
        push_prism_slice(
            *rl_slices.last().unwrap(),
            fl_slices[0],
            FemCellMeshPartIR::TransitionAir,
            0,
        );
    }
    cell_offsets.push(cell_nodes.len() as u32);
    let elem_count = cell_types.len();

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = Vec::new();
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut push_facet = |ftype: FemFacetTypeIR, role: FemFacetRoleIR, marker: u32, ns: &[u32]| -> u64 {
        let ord = facet_types.len() as u64;
        facet_types.push(ftype);
        facet_roles.push(role);
        facet_offsets.push(facet_nodes.len() as u32);
        facet_nodes.extend_from_slice(ns);
        boundary_markers.push(marker);
        ord
    };

    // Bottom cap rl (exterior marker 3)
    for &tri in &disk_tris {
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            3,
            &[tri[0] as u32, tri[2] as u32, tri[1] as u32],
        );
    }
    // Interface minus (rl top, marker 102)
    let rl_top_off = *rl_slices.last().unwrap();
    let mut minus_ords = Vec::with_capacity(disk_tris.len());
    let mut minus_tri_nodes = Vec::with_capacity(disk_tris.len());
    for &tri in &disk_tris {
        let nodes_tri = [
            (rl_top_off + tri[0]) as u32,
            (rl_top_off + tri[1]) as u32,
            (rl_top_off + tri[2]) as u32,
        ];
        let ord = push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            102,
            &nodes_tri,
        );
        minus_ords.push(ord);
        minus_tri_nodes.push(nodes_tri);
    }
    // Interface plus (fl bottom, marker 103)
    let fl_bot_off = fl_slices[0];
    let mut plus_ords = Vec::with_capacity(disk_tris.len());
    let mut plus_tri_nodes = Vec::with_capacity(disk_tris.len());
    for &tri in &disk_tris {
        let nodes_tri = [
            (fl_bot_off + tri[0]) as u32,
            (fl_bot_off + tri[1]) as u32,
            (fl_bot_off + tri[2]) as u32,
        ];
        let ord = push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::MaterialInterface,
            103,
            &nodes_tri,
        );
        plus_ords.push(ord);
        plus_tri_nodes.push(nodes_tri);
    }
    // Top cap fl (exterior marker 3)
    let fl_top_off = *fl_slices.last().unwrap();
    for &tri in &disk_tris {
        push_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            3,
            &[
                (fl_top_off + tri[0]) as u32,
                (fl_top_off + tri[1]) as u32,
                (fl_top_off + tri[2]) as u32,
            ],
        );
    }
    // Curved sidewalls (marker 3, left unassigned -> natural Neumann)
    for k in 0..nz_rl {
        let b = rl_slices[k];
        let t = rl_slices[k + 1];
        for &[o0, o1] in &outer_edges {
            push_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                3,
                &[(b + o0) as u32, (b + o1) as u32, (t + o1) as u32, (t + o0) as u32],
            );
        }
    }
    if is_2b {
        for &[o0, o1] in &outer_edges {
            push_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                3,
                &[
                    (rl_top_off + o0) as u32,
                    (rl_top_off + o1) as u32,
                    (fl_bot_off + o1) as u32,
                    (fl_bot_off + o0) as u32,
                ],
            );
        }
    }
    for k in 0..nz_fl {
        let b = fl_slices[k];
        let t = fl_slices[k + 1];
        for &[o0, o1] in &outer_edges {
            push_facet(
                FemFacetTypeIR::Quad4,
                FemFacetRoleIR::Exterior,
                3,
                &[(b + o0) as u32, (b + o1) as u32, (t + o1) as u32, (t + o0) as u32],
            );
        }
    }
    facet_offsets.push(facet_nodes.len() as u32);
    let facet_count = facet_types.len();

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: if is_2b {
            "d40nm-pmtj-2b".to_string()
        } else {
            "d40nm-pmtj-2a".to_string()
        },
        nodes,
        cells: FemConnectivityIR {
            types: cell_types,
            offsets: cell_offsets,
            nodes: cell_nodes,
            global_ordinals: (0..elem_count as u64).collect(),
            mesh_parts,
        },
        element_markers,
        facets: FemFacetConnectivityIR {
            global_ordinals: (0..facet_count as u64).collect(),
            types: facet_types,
            roles: facet_roles,
            offsets: facet_offsets,
            nodes: facet_nodes,
        },
        boundary_markers,
        periodic_boundary_pairs: Vec::new(),
        periodic_node_pairs: Vec::new(),
        per_domain_quality: Default::default(),
    };

    let rl_nodes: BTreeSet<u32> = (0..(fl_bot_off as u32)).collect();
    let fl_nodes: BTreeSet<u32> = ((fl_bot_off as u32)..(mesh.nodes.len() as u32)).collect();
    let rl_elems: Vec<u64> = (0..rl_elem_end as u64).collect();
    let fl_elems: Vec<u64> = (fl_elem_start as u64..fl_elem_end as u64).collect();
    let topo = mesh.mixed_topology_fingerprint_v3().unwrap();
    let nod_rl = mixed_v3_node_order_digest(&rl_nodes);
    let nod_fl = mixed_v3_node_order_digest(&fl_nodes);
    let eod_rl = mixed_v3_element_order_digest(&rl_elems);
    let eod_fl = mixed_v3_element_order_digest(&fl_elems);

    let area_tot: f64 = disk_tris.iter().map(|&t| tri_area_2d(t)).sum();
    let facet_pairs: Vec<InterfaceFacetPairV3IR> = (0..disk_tris.len())
        .map(|i| InterfaceFacetPairV3IR {
            minus_facet_global_ordinal: minus_ords[i],
            plus_facet_global_ordinal: plus_ords[i],
            minus_nodes: minus_tri_nodes[i],
            plus_nodes: plus_tri_nodes[i],
            area_m2: tri_area_2d(disk_tris[i]),
        })
        .collect();
    let mut gamma_mgo = InterfaceMarkerV3IR {
        marker_name: "Gamma_MgO".to_string(),
        minus_facet_marker: 102,
        plus_facet_marker: Some(103),
        minus_object_id: "rl".to_string(),
        plus_object_id: Some("fl".to_string()),
        unit_normal: [0.0, 0.0, 1.0],
        pairing_kind: if is_2b {
            "matched_facet_pair".to_string()
        } else {
            "split_coincident_pair".to_string()
        },
        facet_count: facet_pairs.len() as u64,
        area_m2: area_tot,
        max_in_plane_offset_m: 0.0,
        facet_pairs,
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let mk_mag_field = |oid: &str, nod: &str, eod: &str, mk: u32, ms: f64| {
        let mut f = BodyMaterialFieldV3IR {
            object_id: oid.to_string(),
            field_basis: "element_dg0".to_string(),
            coefficient_domains: vec![
                "Ms".into(),
                "Aex".into(),
                "alpha".into(),
                "Ku1".into(),
                "anisotropy_axis".into(),
            ],
            air_interpolation_policy: "forbidden".to_string(),
            cross_body_interpolation_policy: "forbidden".to_string(),
            node_order_digest: nod.to_string(),
            element_order_digest: eod.to_string(),
            field_digest: String::new(),
            values: BTreeMap::from([
                ("Ms".into(), serde_json::json!(ms)),
                ("Aex".into(), serde_json::json!(1.5e-11)),
                ("alpha".into(), serde_json::json!(0.02)),
                ("Ku1".into(), serde_json::json!(0.0)),
                ("anisotropy_axis".into(), serde_json::json!([0.0, 0.0, 1.0])),
            ]),
        };
        f.field_digest = mixed_v3_body_material_field_digest(&f, "v3", &topo, mk, mk).unwrap();
        f
    };

    let ties: Vec<[u32; 2]> = if is_2b {
        Vec::new()
    } else {
        (0..ring_stride)
            .map(|k| [(rl_top_off + k) as u32, (fl_bot_off + k) as u32])
            .collect()
    };
    let ties_digest = (!ties.is_empty()).then(|| mixed_v3_scalar_tie_pairs_digest(&ties));

    let v_rl: f64 = (0..rl_elem_end).map(|e| mesh_cell_volume(&mesh, e)).sum();
    let v_fl: f64 = (fl_elem_start..fl_elem_end)
        .map(|e| mesh_cell_volume(&mesh, e))
        .sum();
    let v_bar: f64 = if is_2b {
        (fl_elem_end..elem_count)
            .map(|e| mesh_cell_volume(&mesh, e))
            .sum()
    } else {
        0.0
    };

    let (by_marker, by_part, facets_summary, jmin_map, sjmin_map, sjp05_map) =
        compute_cert_v3_mesh_stats(&mesh);
    let rl_planes: Vec<f64> = (0..=nz_rl)
        .map(|k| l1 * (k as f64) / (nz_rl as f64))
        .collect();
    let fl_planes: Vec<f64> = (0..=nz_fl)
        .map(|k| z_fl_bot + l2 * (k as f64) / (nz_fl as f64))
        .collect();

    let mut cert = MixedLayerTopologyCertificateV3IR {
        schema_version: MIXED_CERTIFICATE_V3_SCHEMA_VERSION.to_string(),
        certificate_status: "accepted".to_string(),
        magnetic_regions: vec![
            MagneticRegionV3IR {
                object_id: "rl".to_string(),
                body_marker: 1,
                material_marker: 1,
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([r_outer, r_outer]),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".into(), rl_elem_end as u64)]),
                node_count: rl_nodes.len() as u64,
                element_count: rl_elem_end as u64,
                volume_m3: v_rl,
                node_order_digest: nod_rl.clone(),
                element_order_digest: eod_rl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_rl as u32,
                    realized_layer_count: nz_rl as u32,
                    magnetic_plane_coordinates_m: rl_planes,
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
                frustum_radii_m: Some([r_outer, r_outer]),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([(
                    "prism6".into(),
                    (fl_elem_end - fl_elem_start) as u64,
                )]),
                node_count: fl_nodes.len() as u64,
                element_count: (fl_elem_end - fl_elem_start) as u64,
                volume_m3: v_fl,
                node_order_digest: nod_fl.clone(),
                element_order_digest: eod_fl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: nz_fl as u32,
                    realized_layer_count: nz_fl as u32,
                    magnetic_plane_coordinates_m: fl_planes,
                    plane_tolerance_m: 1.0e-12,
                    topology_fingerprint_version: "v3".to_string(),
                    topology_fingerprint: topo.clone(),
                    node_order_digest: nod_fl.clone(),
                }),
            },
        ],
        spacer_regions: if is_2b {
            vec![SpacerRegionV3IR {
                spacer_id: "mgo_spacer".to_string(),
                spacer_kind: "tunnel_barrier".to_string(),
                lower_object_id: "rl".to_string(),
                upper_object_id: "fl".to_string(),
                thickness_m: t_b,
                z_bounds_m: [l1, l1 + t_b],
                prism_element_count: disk_tris.len() as u64,
                volume_m3: v_bar,
                interface_marker_name: "Gamma_MgO".to_string(),
            }]
        } else {
            Vec::new()
        },
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fl".to_string(),
            body_b: "rl".to_string(),
            contact_state: if is_2b {
                "spacer_coupled".to_string()
            } else {
                "touching_split_interface".to_string()
            },
            min_gap_m: if is_2b { t_b } else { 0.0 },
            shared_node_count: 0,
            spacer_id: if is_2b {
                Some("mgo_spacer".to_string())
            } else {
                None
            },
            interface_marker_name: Some("Gamma_MgO".to_string()),
        }],
        interface_markers: vec![gamma_mgo],
        body_material_fields: vec![
            mk_mag_field("rl", &nod_rl, &eod_rl, 1, 1.1e6),
            mk_mag_field("fl", &nod_fl, &eod_fl, 2, 1.0e6),
        ],
        scalar_potential_tie_pairs: ties,
        scalar_potential_tie_pairs_digest: ties_digest,
        requested_algorithm_3d: 1,
        transition_algorithm_3d: 1,
        tetrahedral_algorithm_3d: 1,
        optimizer: None,
        optimizer_iterations: 0,
        requested_sweep_direction: "z".to_string(),
        resolved_sweep_direction: "z".to_string(),
        transition_shell_thickness_m: 0.0,
        transition_shell_interface_tri3_count: 0,
        interface_marker: 102,
        outer_boundary_marker: 3,
        magnetic_bounds_min_m: [-r_outer, -r_outer, 0.0],
        magnetic_bounds_max_m: [r_outer, r_outer, z_top],
        airbox_bounds_min_m: [-r_outer, -r_outer, 0.0],
        airbox_bounds_max_m: [r_outer, r_outer, z_top],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: jmin_map,
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: sjmin_map,
        scaled_jacobian_p05_by_family: sjp05_map,
        magnetic_volume_m3: v_rl + v_fl,
        expected_magnetic_volume_m3: v_rl + v_fl,
        magnetic_relative_volume_error: 0.0,
        air_volume_m3: v_bar,
        shared_domain_volume_m3: v_rl + v_bar + v_fl,
        expected_shared_domain_volume_m3: v_rl + v_bar + v_fl,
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
        facet_family_counts_by_role_marker: facets_summary,
    };
    cert.certificate_digest = mixed_v3_certificate_digest(&cert).unwrap();
    validate_mixed_layer_topology_certificate_v3_against_mesh(&mesh, &cert)
        .expect("d=40nm p-MTJ cert_v3 must validate");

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
    let rl_reg = RegionRefIR {
        object_id: "rl".to_string(),
        region_id: None,
    };
    let fl_reg = RegionRefIR {
        object_id: "fl".to_string(),
        region_id: None,
    };

    let m_fl = [
        60.0_f64.to_radians().sin(),
        0.0,
        60.0_f64.to_radians().cos(),
    ];

    let charge_mat = |reg: RegionRefIR| ChargeTransportMaterialAssignmentIR {
        region: reg,
        material: ChargeTransportMaterialIR {
            sigma_spm: 5.0e6,
            sigma_parallel_spm: Some(5.5e6),
            sigma_perpendicular_spm: Some(4.8e6),
            sigma_ahe_spm: Some(0.0),
        },
    };
    let spin_mat = |reg: RegionRefIR| SpinTransportMaterialAssignmentIR {
        region: reg,
        material: SpinTransportMaterialIR {
            sigma_s_spm: 5.0e6,
            polarization_p: 0.4,
            theta_sh: 0.0,
            lambda_sf_m: 1.0e-8,
            lambda_j_m: ReactionLengthIR::Enabled(1.5e-9),
            lambda_phi_m: ReactionLengthIR::Enabled(4.0e-9),
            spin_capacitance_as_per_v_m3: None,
            capacitance_formula_version: None,
            density_of_states_per_spin_j_inv_m3: None,
        },
    };

    ProblemIR {
        ir_version: IR_VERSION.to_string(),
        problem_meta: make_problem_meta(
            if is_2b { "pmtj_2b" } else { "pmtj_2a" },
            device,
        ),
        geometry: GeometryIR {
            entries: vec![
                GeometryEntryIR::Cylinder {
                    name: "rl".to_string(),
                    radius: r_outer,
                    height: l1,
                    axis: [0.0, 0.0, 1.0],
                },
                GeometryEntryIR::Cylinder {
                    name: "fl".to_string(),
                    radius: r_outer,
                    height: l2,
                    axis: [0.0, 0.0, 1.0],
                },
            ],
        },
        geometry_assets: Some(GeometryAssetsIR {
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
                    effective_per_object_targets: Default::default(),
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
        }),
        regions: vec![
            RegionIR {
                name: "rl".to_string(),
                geometry: "rl".to_string(),
            },
            RegionIR {
                name: "fl".to_string(),
                geometry: "fl".to_string(),
            },
        ],
        object_regions: Vec::new(),
        materials: vec![
            MaterialIR {
                name: "rl_mat".to_string(),
                saturation_magnetisation: 1.1e6,
                exchange_stiffness: 1.5e-11,
                damping: 0.02,
                uniaxial_anisotropy: None,
                anisotropy_axis: None,
                uniaxial_anisotropy_k2: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
            MaterialIR {
                name: "fl_mat".to_string(),
                saturation_magnetisation: 1.0e6,
                exchange_stiffness: 1.5e-11,
                damping: 0.02,
                uniaxial_anisotropy: None,
                anisotropy_axis: None,
                uniaxial_anisotropy_k2: None,
                cubic_anisotropy_kc1: None,
                cubic_anisotropy_kc2: None,
                cubic_anisotropy_kc3: None,
                cubic_anisotropy_axis1: None,
                cubic_anisotropy_axis2: None,
                ms_field: None,
                a_field: None,
                alpha_field: None,
                ku_field: None,
                ku2_field: None,
                kc1_field: None,
                kc2_field: None,
                kc3_field: None,
                interfacial_dmi: None,
                bulk_dmi: None,
                dind_field: None,
                dbulk_field: None,
                exchange_stiffness_perp: None,
                a_perp_field: None,
                curie_temperature: None,
                curie_temperature_field: None,
            },
        ],
        material_parameter_fields: Vec::new(),
        magnets: vec![
            MagnetIR {
                object_id: Some("rl".to_string()),
                name: "rl".to_string(),
                region: "rl".to_string(),
                material: "rl_mat".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                    value: [0.0, 0.0, 1.0],
                }),
                absorbing_boundary: None,
            },
            MagnetIR {
                object_id: Some("fl".to_string()),
                name: "fl".to_string(),
                region: "fl".to_string(),
                material: "fl_mat".to_string(),
                initial_magnetization: Some(InitialMagnetizationIR::Uniform { value: m_fl }),
                absorbing_boundary: None,
            },
        ],
        selections: Vec::new(),
        magnetization_constraints: Vec::new(),
        couplings: Vec::new(),
        planar_monitors: Vec::new(),
        energy_terms: vec![EnergyTermIR::Exchange],
        study: StudyIR::TimeEvolution {
            dynamics: DynamicsIR::Llg {
                gyromagnetic_ratio: GAMMA0_DEFAULT,
                integrator: "rk45".to_string(),
                fixed_timestep: Some(1.0e-14),
                adaptive_timestep: None,
                field_refresh: None,
                mechanics: None,
            },
            sampling: SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: Vec::new(),
            },
            mechanics: None,
        },
        backend_policy: BackendPolicyIR {
            requested_backend: BackendTarget::Fem,
            execution_precision: ExecutionPrecision::Double,
            fdm_precision_policy: None,
            discretization_hints: Some(DiscretizationHintsIR {
                fdm: None,
                fem: Some(FemHintsIR {
                    p2_formulation: None,
                    geometry_order: None,
                    gpu_bb_preconditioner: None,
                    order: 1,
                    hmax: 4.0e-9,
                    mesh: None,
                    demag_solver_policy: None,
                }),
                hybrid: None,
            }),
        },
        validation_profile: ValidationProfileIR {
            execution_mode: ExecutionMode::Strict,
        },
        current_modules: vec![CurrentModuleIR::CurrentTransport {
            name: "charge".to_string(),
            model: CurrentTransportModelIR::MagnetoresistivePoisson,
            current_density: None,
            solve_region: None,
            conductivity_s_per_m: None,
            coupling: TransportCouplingIR::Bidirectional,
            time_envelope: None,
            definition: Some(ChargeTransportDefinitionIR {
                domain: vec![rl_reg.clone(), fl_reg.clone()],
                materials: vec![charge_mat(rl_reg.clone()), charge_mat(fl_reg.clone())],
                boundaries: vec![
                    ChargeBoundaryIR::VoltageElectrode {
                        id: "bottom_drive".to_string(),
                        surfaces: vec![SurfaceRefIR {
                            object_id: "rl".to_string(),
                            surface_id: "bottom".to_string(),
                            orientation: [0.0, 0.0, -1.0],
                        }],
                        potential_v: 0.2,
                    },
                    ChargeBoundaryIR::VoltageElectrode {
                        id: "top_ground".to_string(),
                        surfaces: vec![SurfaceRefIR {
                            object_id: "fl".to_string(),
                            surface_id: "top".to_string(),
                            orientation: [0.0, 0.0, 1.0],
                        }],
                        potential_v: 0.0,
                    },
                ],
                gauge: ChargePotentialGaugeIR::DirichletReference,
                solver: ChargeSolverPolicyIR {
                    engine: "auto".to_string(),
                    linear: linear_policy(),
                    physical_residual_version: RESIDUAL_V1.to_string(),
                    operator_version: TIER2_OPERATOR_V1.to_string(),
                },
                conservative_current_view: None,
                conservative_current_source: None,
                external_lead_preparation: None,
                structured_current_closure: None,
            }),
        }],
        field_drives: Vec::new(),
        mask_field_drives: Vec::new(),
        antenna_port_modes: Vec::new(),
        antenna_field_solve_stages: Vec::new(),
        antenna_target_projections: Vec::new(),
        solved_antenna_drives: Vec::new(),
        antenna_spectrum_requests: Vec::new(),
        excitation_analysis: None,
        spin_torque_modules: vec![SpinTorqueModuleIR::DriftDiffusionSpinTorque {
            schema_version: "drift_diffusion_spin_torque.v1".to_string(),
            id: "fl_torque".to_string(),
            solve_id: "spin".to_string(),
            target: fl_reg.clone(),
            formula_version: "transport_torque_angular_momentum.fullmag.v1".to_string(),
        }],
        spin_transport_modules: vec![SpinTransportModuleIR {
            schema_version: "spin_transport.v1".to_string(),
            id: "spin".to_string(),
            current_source_id: "charge".to_string(),
            mode: SpinTransportModeIR::Steady,
            domain: vec![rl_reg.clone(), fl_reg.clone()],
            materials: vec![spin_mat(rl_reg), spin_mat(fl_reg)],
            interfaces: Vec::new(),
            boundaries: vec![
                SpinBoundaryIR::SpinSink {
                    id: "rl_bottom_sink".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "rl".to_string(),
                        surface_id: "bottom".to_string(),
                        orientation: [0.0, 0.0, -1.0],
                    }],
                },
                SpinBoundaryIR::SpinSink {
                    id: "fl_top_sink".to_string(),
                    surfaces: vec![SurfaceRefIR {
                        object_id: "fl".to_string(),
                        surface_id: "top".to_string(),
                        orientation: [0.0, 0.0, 1.0],
                    }],
                },
            ],
            solver: SpinSolverPolicyIR {
                engine: "auto".to_string(),
                linear: linear_policy(),
                physical_residual_version: RESIDUAL_V1.to_string(),
                operator_version: TIER2_OPERATOR_V1.to_string(),
                default_external_boundary: "spin_insulating".to_string(),
                reciprocal_nonlinear: None,
            },
            requested_execution: RequestedTransportExecutionIR {
                discretization: BackendTarget::Fem,
                device,
                precision: ExecutionPrecision::Double,
                execution_mode: ExecutionMode::Strict,
            },
            constitutive_version: CONSTITUTIVE_V1.to_string(),
        }],
        current_density: None,
        stt_degree: None,
        stt_beta: None,
        stt_spin_polarization: None,
        stt_lambda: None,
        stt_epsilon_prime: None,
        stt_thickness: None,
        stt_fixed_layer_position: None,
        temperature: None,
        elastic_materials: Vec::new(),
        elastic_bodies: Vec::new(),
        magnetostriction_laws: Vec::new(),
        elasticity_modules: Vec::new(),
        magnetoelastic_modules: Vec::new(),
        piezoelectric_modules: Vec::new(),
        acoustic_drives: Vec::new(),
        mechanical_bcs: Vec::new(),
        mechanical_loads: Vec::new(),
        electric_bcs: Vec::new(),
        mechanical_interfaces: Vec::new(),
        equilibrium_mechanical_state: None,
        air_box_policy: None,
        pbc: None,
        mesh_semantics: None,
        physics_graph: None,
        physics_objects: vec![
            PhysicsObjectIR::new("rl", "rl", PhysicsObjectTypeIR::Ferromagnet, "rl"),
            PhysicsObjectIR::new("fl", "fl", PhysicsObjectTypeIR::Ferromagnet, "fl"),
        ],
        mtj_schema_version: Some(MTJ_SCHEMA_VERSION.to_string()),
        exchange_bias_interfaces: Vec::new(),
        interfacial_anisotropies: Vec::new(),
        tunnel_barriers: vec![TunnelBarrierInterfaceIR {
            id: "mgo".to_string(),
            schema_version: "mtj_tunnel_barrier.v1".to_string(),
            formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
            surface_selector: SurfaceSelectorIR::InterfaceMarker {
                marker_name: "Gamma_MgO".to_string(),
                minus_object_id: "rl".to_string(),
                plus_object_id: "fl".to_string(),
                normal: [0.0, 0.0, 1.0],
            },
            ra_p: None,
            tmr_0: None,
            g_p: Some(1.25e11),
            g_ap: Some(5.0e10),
            v_half: None,
            bdr_c1_p: 0.0,
            bdr_c2_p: 0.0,
            bdr_c1_ap: 0.0,
            bdr_c2_ap: 0.0,
            torkance_dl_a1: 0.0,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 0.0,
            torkance_fl_b2: 0.0,
            v_breakdown: 1.5,
            breakdown_policy: TunnelBreakdownPolicyIR::WarnAndRecord,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: if is_2b {
                TunnelBarrierFormulationIR::VolumetricEffectiveSigma
            } else {
                TunnelBarrierFormulationIR::BrokenH1Robin
            },
            barrier_thickness_m: if is_2b { Some(t_b) } else { None },
            reaction_on_reference: true,
            enabled: true,
        }],
        external_circuits: Vec::new(),
        voronoi_fields: Vec::new(),
        material_field_assets: Vec::new(),
        thermodynamics: None,
    }
}

fn extract_fem_plan(problem: &ProblemIR) -> FemPlanIR {
    let exec_plan = plan(problem).unwrap_or_else(|e| {
        panic!("fullmag_plan::plan failed for '{}': {:?}", problem.problem_meta.name, e.reasons)
    });
    match exec_plan.backend_plan {
        BackendPlanIR::Fem(fem_plan) => fem_plan,
        other => panic!("expected FemPlanIR, got {other:?}"),
    }
}

fn assert_interface_obs_close(
    label: &str,
    a: &FemTier2InterfaceObsSummary,
    b: &FemTier2InterfaceObsSummary,
    rtol: f64,
    atol: f64,
) {
    assert_scalar_close(
        &format!("{label}.charge_current_a"),
        a.charge_current_a,
        b.charge_current_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.incoming_longitudinal_a"),
        a.incoming_longitudinal_a,
        b.incoming_longitudinal_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.backflow_longitudinal_a"),
        a.backflow_longitudinal_a,
        b.backflow_longitudinal_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.absorbed_transverse_a"),
        a.absorbed_transverse_a,
        b.absorbed_transverse_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.normal_to_reservoir_a"),
        a.normal_to_reservoir_a,
        b.normal_to_reservoir_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.ferromagnet_to_reservoir_a"),
        a.ferromagnet_to_reservoir_a,
        b.ferromagnet_to_reservoir_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.reservoir_to_lattice_a"),
        a.reservoir_to_lattice_a,
        b.reservoir_to_lattice_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.from_side_outgoing_a"),
        a.from_side_outgoing_a,
        b.from_side_outgoing_a,
        rtol,
        atol,
    );
    assert_vec3_close(
        &format!("{label}.to_side_transmitted_a"),
        a.to_side_transmitted_a,
        b.to_side_transmitted_a,
        rtol,
        atol,
    );
    assert_scalar_close(
        &format!("{label}.sml_surface_power_w"),
        a.sml_surface_power_w,
        b.sml_surface_power_w,
        rtol,
        atol,
    );
}

fn assert_session_parity(
    label: &str,
    gpu: &FemTier2SessionResult,
    cpu: &FemTier2SessionResult,
    rtol: f64,
    atol: f64,
) {
    assert_scalar_close(
        &format!("{label}.total_charge_current_a"),
        gpu.state.total_charge_current_a,
        cpu.state.total_charge_current_a,
        rtol,
        atol,
    );
    assert_scalar_close(
        &format!("{label}.max_torque_per_s"),
        gpu.state.max_torque_per_s,
        cpu.state.max_torque_per_s,
        rtol,
        atol,
    );
    assert_eq!(gpu.fields.potential_v.len(), cpu.fields.potential_v.len());
    for (i, (&vg, &vc)) in gpu
        .fields
        .potential_v
        .iter()
        .zip(cpu.fields.potential_v.iter())
        .enumerate()
    {
        assert_scalar_close(&format!("{label}.potential[{i}]"), vg, vc, rtol, atol);
    }
    for (i, (mg, mc)) in gpu
        .fields
        .mu_s_xyz
        .chunks_exact(3)
        .zip(cpu.fields.mu_s_xyz.chunks_exact(3))
        .enumerate()
    {
        assert_vec3_close(
            &format!("{label}.mu_s[{i}]"),
            [mg[0], mg[1], mg[2]],
            [mc[0], mc[1], mc[2]],
            rtol,
            atol,
        );
    }
    for (i, (tg, tc)) in gpu
        .fields
        .torque_xyz
        .chunks_exact(3)
        .zip(cpu.fields.torque_xyz.chunks_exact(3))
        .enumerate()
    {
        assert_vec3_close(
            &format!("{label}.torque[{i}]"),
            [tg[0], tg[1], tg[2]],
            [tc[0], tc[1], tc[2]],
            rtol,
            atol,
        );
    }
    for (i, (&mg, &mc)) in gpu
        .final_magnetization
        .iter()
        .zip(cpu.final_magnetization.iter())
        .enumerate()
    {
        assert_vec3_close(&format!("{label}.final_m[{i}]"), mg, mc, rtol, 1.0e-12);
    }
    assert_eq!(gpu.interfaces.len(), cpu.interfaces.len());
    for (i, (og, oc)) in gpu.interfaces.iter().zip(cpu.interfaces.iter()).enumerate() {
        assert_interface_obs_close(&format!("{label}.iface[{i}]"), og, oc, rtol, atol);
    }
}

fn mean_barrier_drop_v(fem_plan: &FemPlanIR, potential_v: &[f64]) -> f64 {
    let cert = fem_plan
        .mesh_build_report
        .as_ref()
        .and_then(|r| r.mixed_layer_topology_certificate_v3.as_ref())
        .expect("cert_v3 present on fem_plan");
    let marker = &cert.interface_markers[0];
    let mut num = 0.0_f64;
    let mut den = 0.0_f64;
    for pair in &marker.facet_pairs {
        let mut avg_dv = 0.0_f64;
        for a in 0..3 {
            avg_dv += potential_v[pair.minus_nodes[a] as usize]
                - potential_v[pair.plus_nodes[a] as usize];
        }
        avg_dv /= 3.0;
        num += pair.area_m2 * avg_dv;
        den += pair.area_m2;
    }
    num / den
}

#[test]
fn tier2_nm_fm_mixing_sml_end_to_end_cpu_gpu_parity_and_rk45() {
    let _guard = FEM_GPU_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let theta = 40.0_f64.to_radians();
    let m_fm = [0.0, theta.sin(), theta.cos()];
    let dt_s = 1.0e-14;

    let prob_cpu = build_bilayer_column_problem(
        "m3_1c_nm_fm_cpu",
        8.0e-9,
        8.0e-9,
        4.0e-9,
        4.0e-9,
        2,
        2,
        1.2e-8,
        m_fm,
        ExecutionDevice::Cpu,
        dt_s,
    );
    let prob_gpu = build_bilayer_column_problem(
        "m3_1c_nm_fm_gpu",
        8.0e-9,
        8.0e-9,
        4.0e-9,
        4.0e-9,
        2,
        2,
        1.2e-8,
        m_fm,
        ExecutionDevice::Gpu,
        dt_s,
    );

    let fem_plan_cpu = extract_fem_plan(&prob_cpu);
    let fem_plan_gpu = extract_fem_plan(&prob_gpu);

    assert!(attempt_fem_tier2_pgbb_relax_step(&fem_plan_cpu).is_err());
    assert!(attempt_fem_tier2_pgbb_relax_step(&fem_plan_gpu).is_err());

    let res_cpu = run_fem_tier2_spin_transport_session(&fem_plan_cpu, Some(dt_s), 3)
        .expect("CPU Tier-2 3-step RK45 session must succeed");
    let res_gpu = run_fem_tier2_spin_transport_session(&fem_plan_gpu, Some(dt_s), 3)
        .expect("GPU Tier-2 3-step RK45 session must succeed");

    for (tag, res, expected_gpu) in [("CPU", &res_cpu, false), ("GPU", &res_gpu, true)] {
        assert!(res.state.enabled, "{tag}: tier2 must be enabled");
        assert!(res.state.last_converged, "{tag}: tier2 must converge");
        assert_eq!(res.state.resolved_on_gpu, expected_gpu, "{tag}: device flag");
        assert!(
            res.state.max_onsager_asymmetry < 1.0e-12,
            "{tag}: max_onsager_asymmetry={}",
            res.state.max_onsager_asymmetry
        );
        assert!(
            res.state.torque_balance_rel_error < 1.0e-12,
            "{tag}: torque_balance_rel_error={}",
            res.state.torque_balance_rel_error
        );
        assert!(res.state.total_charge_current_a > 0.0, "{tag}: current > 0");
        assert!(res.state.max_torque_per_s > 0.0, "{tag}: torque > 0");
        assert_eq!(res.interfaces.len(), 1);
        let iface = &res.interfaces[0];
        assert!(iface.sml_surface_power_w > 0.0, "{tag}: SML power > 0");
        assert!(
            iface.flux_balance_abs_error_a < 1.0e-12,
            "{tag}: flux balance err={}",
            iface.flux_balance_abs_error_a
        );
        let abs_norm = (iface.absorbed_transverse_a[0].powi(2)
            + iface.absorbed_transverse_a[1].powi(2)
            + iface.absorbed_transverse_a[2].powi(2))
        .sqrt();
        assert!(abs_norm > 0.0, "{tag}: absorbed transverse spin flux > 0");
    }

    assert_eq!(
        res_gpu.compute_host_to_device_bytes, 0,
        "GPU hot loop must not issue H2D compute transfers"
    );
    assert_eq!(
        res_gpu.compute_device_to_host_bytes, 0,
        "GPU hot loop must not issue D2H compute transfers"
    );
    assert_session_parity("nm_fm_3step_rk45", &res_gpu, &res_cpu, 1.0e-10, 1.0e-14);

    let dir_cpu = tempfile::TempDir::new().unwrap();
    let dir_gpu = tempfile::TempDir::new().unwrap();
    let run_cpu = run_problem(&prob_cpu, 2.0e-14, dir_cpu.path()).expect("run_problem CPU");
    let run_gpu = run_problem(&prob_gpu, 2.0e-14, dir_gpu.path()).expect("run_problem GPU");
    assert_eq!(run_cpu.status, RunStatus::Completed);
    assert_eq!(run_gpu.status, RunStatus::Completed);
}

#[test]
fn tier2_pmtj_40nm_cylinder_2a_vs_2b_polarized_and_gpu_parity() {
    let _guard = FEM_GPU_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    let p_2a_cpu = extract_fem_plan(&build_d40nm_pmtj_cylinder_problem(false, ExecutionDevice::Cpu));
    let p_2a_gpu = extract_fem_plan(&build_d40nm_pmtj_cylinder_problem(false, ExecutionDevice::Gpu));
    let p_2b_cpu = extract_fem_plan(&build_d40nm_pmtj_cylinder_problem(true, ExecutionDevice::Cpu));
    let p_2b_gpu = extract_fem_plan(&build_d40nm_pmtj_cylinder_problem(true, ExecutionDevice::Gpu));

    let r_2a_cpu = run_fem_tier2_spin_transport_session(&p_2a_cpu, None, 0).unwrap();
    let r_2a_gpu = run_fem_tier2_spin_transport_session(&p_2a_gpu, None, 0).unwrap();
    let r_2b_cpu = run_fem_tier2_spin_transport_session(&p_2b_cpu, None, 0).unwrap();
    let r_2b_gpu = run_fem_tier2_spin_transport_session(&p_2b_gpu, None, 0).unwrap();

    for (tag, res, is_gpu) in [
        ("2A-CPU", &r_2a_cpu, false),
        ("2A-GPU", &r_2a_gpu, true),
        ("2B-CPU", &r_2b_cpu, false),
        ("2B-GPU", &r_2b_gpu, true),
    ] {
        assert!(res.state.last_converged, "{tag}: must converge");
        assert_eq!(res.state.resolved_on_gpu, is_gpu, "{tag}: gpu flag");
        assert!(
            res.state.total_charge_current_a > 0.0,
            "{tag}: total_charge_current_a must be > 0"
        );
        assert!(
            res.state.max_torque_per_s > 0.0,
            "{tag}: polarized p-MTJ max_torque_per_s must be > 0"
        );
    }

    assert_session_parity("pmtj_40nm_2a", &r_2a_gpu, &r_2a_cpu, 1.0e-10, 1.0e-14);
    assert_session_parity("pmtj_40nm_2b", &r_2b_gpu, &r_2b_cpu, 1.0e-10, 1.0e-14);

    let r_2a_rk_gpu =
        run_fem_tier2_spin_transport_session(&p_2a_gpu, Some(1.0e-14), 1).unwrap();
    let r_2b_rk_gpu =
        run_fem_tier2_spin_transport_session(&p_2b_gpu, Some(1.0e-14), 1).unwrap();
    assert_eq!(r_2a_rk_gpu.compute_host_to_device_bytes, 0);
    assert_eq!(r_2a_rk_gpu.compute_device_to_host_bytes, 0);
    assert_eq!(r_2b_rk_gpu.compute_host_to_device_bytes, 0);
    assert_eq!(r_2b_rk_gpu.compute_device_to_host_bytes, 0);

    let dv_2a = mean_barrier_drop_v(&p_2a_cpu, &r_2a_cpu.fields.potential_v);
    let dv_2b = mean_barrier_drop_v(&p_2b_cpu, &r_2b_cpu.fields.potential_v);
    assert!(dv_2a > 0.0 && dv_2b > 0.0);

    assert_scalar_close(
        "pmtj_40nm_2a_vs_2b_current",
        r_2b_cpu.state.total_charge_current_a,
        r_2a_cpu.state.total_charge_current_a,
        1.0e-2,
        1.0e-15,
    );
    assert_scalar_close(
        "pmtj_40nm_2a_vs_2b_delta_v",
        dv_2b,
        dv_2a,
        1.0e-2,
        1.0e-15,
    );
    assert_scalar_close(
        "pmtj_40nm_2a_vs_2b_max_torque",
        r_2b_cpu.state.max_torque_per_s,
        r_2a_cpu.state.max_torque_per_s,
        1.0e-2,
        1.0e-12,
    );
}

#[test]
fn tier2_nm_fm_1d_z_fem_vs_fdm_reference_parity() {
    let lx = 4.0e-9;
    let ly = 4.0e-9;
    let l1 = 8.0e-9;
    let l2 = 8.0e-9;
    let nz_pt = 32usize;
    let nz_fm = 32usize;
    let dz = l1 / (nz_pt as f64);
    let theta = 40.0_f64.to_radians();
    let m_fm = [0.0, theta.sin(), theta.cos()];
    let lambda_sf_pt = 1.2e-8;

    let fem_prob = build_bilayer_column_problem(
        "m3_1c_1d_z_fem",
        lx,
        ly,
        l1,
        l2,
        nz_pt,
        nz_fm,
        lambda_sf_pt,
        m_fm,
        ExecutionDevice::Cpu,
        1.0e-15,
    );
    let fem_plan = extract_fem_plan(&fem_prob);
    let fem_res = run_fem_tier2_spin_transport_session(&fem_plan, None, 0)
        .expect("1D-z FEM Tier-2 eval must succeed");

    // Compute W_i = sum_{e in FM, i in e} V_e / 6 on the uniform Prism6 FM mesh
    let mut fm_nodal_weights = vec![0.0_f64; fem_plan.mesh.nodes.len()];
    let fm_marker = 2u32;
    for elem_idx in 0..fem_plan.mesh.cell_count() {
        if fem_plan.mesh.element_markers[elem_idx] != fm_marker {
            continue;
        }
        let vol = mesh_cell_volume(&fem_plan.mesh, elem_idx);
        let nodes = fem_plan.mesh.cells.item_nodes(elem_idx).unwrap();
        for &nid in nodes {
            fm_nodal_weights[nid as usize] += vol / 6.0;
        }
    }
    let mut fem_int_torque = [0.0_f64; 3];
    for (nid, &w_i) in fm_nodal_weights.iter().enumerate() {
        if w_i > 0.0 {
            fem_int_torque[0] += w_i * fem_res.fields.torque_xyz[nid * 3];
            fem_int_torque[1] += w_i * fem_res.fields.torque_xyz[nid * 3 + 1];
            fem_int_torque[2] += w_i * fem_res.fields.torque_xyz[nid * 3 + 2];
        }
    }

    // FDM 1x1x64 reference with identical material parameters and BCs
    let nz_tot = nz_pt + nz_fm;
    let pt_mat = ReciprocalConstitutiveMaterial {
        sigma_s_per_m: 5.0e6,
        sigma_spin_s_per_m: 5.0e6,
        sigma_parallel_s_per_m: 5.0e6,
        sigma_perpendicular_s_per_m: 5.0e6,
        sigma_ahe_s_per_m: 0.0,
        polarization: 0.0,
        spin_hall_angle: 0.12,
    };
    let fm_mat = ReciprocalConstitutiveMaterial {
        sigma_s_per_m: 2.0e6,
        sigma_spin_s_per_m: 2.0e6,
        sigma_parallel_s_per_m: 2.2e6,
        sigma_perpendicular_s_per_m: 1.9e6,
        sigma_ahe_s_per_m: 0.0,
        polarization: 0.4,
        spin_hall_angle: 0.0,
    };
    let mut magnetic_active_mask = vec![false; nz_tot];
    let mut reciprocal = vec![pt_mat; nz_tot];
    let mut magnetization = vec![[0.0; 3]; nz_tot];
    let mut reactions = vec![
        SpinReactionLengths {
            spin_flip_m: Some(lambda_sf_pt),
            exchange_m: None,
            dephasing_m: None,
        };
        nz_tot
    ];
    let mut region_ids = vec![1u32; nz_tot];
    let mut target_cells = vec![false; nz_tot];
    let mut ms_cells = vec![0.0_f64; nz_tot];
    for c in nz_pt..nz_tot {
        magnetic_active_mask[c] = true;
        reciprocal[c] = fm_mat;
        magnetization[c] = m_fm;
        reactions[c] = SpinReactionLengths {
            spin_flip_m: Some(1.0e-8),
            exchange_m: Some(1.5e-9),
            dephasing_m: Some(4.0e-9),
        };
        region_ids[c] = 2;
        target_cells[c] = true;
        ms_cells[c] = 1.0e6;
    }

    let boundary = CoupledChargeSpinBoundaryConditions {
        charge: ChargeBoundaryConditions {
            z_min: ChargeBoundaryCondition::Voltage(0.05),
            z_max: ChargeBoundaryCondition::Voltage(0.0),
            ..Default::default()
        },
        spin: SpinBoundaryConditions {
            z_min: SpinBoundaryCondition::SpecifiedPotential([0.04, 0.01, 0.0]),
            z_max: SpinBoundaryCondition::SpinSink,
            ..Default::default()
        },
    };
    let fdm_problem = CoupledChargeSpinProblem::new(
        GridShape::new(1, 1, nz_tot).unwrap(),
        CellSize::new(lx, ly, dz).unwrap(),
        CoupledChargeSpinMaterialFields {
            magnetic_active_mask,
            reciprocal,
            magnetization,
            reactions,
        },
        None,
        boundary,
    )
    .unwrap()
    .with_interfaces(
        region_ids,
        vec![OrientedSpinInterface {
            face: StructuredSpinFace {
                axis: 2,
                negative_cell: nz_pt - 1,
                positive_cell: nz_pt,
            },
            from_cell: nz_pt - 1,
            to_cell: nz_pt,
            law: SpinInterfaceLaw::MixingConductance {
                g_up_s_per_m2: 1.8e14,
                g_down_s_per_m2: 0.6e14,
                g_r_s_per_m2: 4.2e14,
                g_i_s_per_m2: 0.7e14,
                g_sml_s_per_m2: 0.0,
                sml_reservoir: Some(SpinMemoryLossReservoirLaw {
                    g_n_s_per_m2: 1.2e14,
                    g_f_s_per_m2: 0.9e14,
                    g_lattice_s_per_m2: 0.8e14,
                }),
                magnetization: m_fm,
            },
        }],
    )
    .unwrap()
    .with_torque_targets(SpinTorqueTargets {
        target_cells,
        saturation_magnetization_a_per_m: ms_cells,
        gamma_e_rad_per_s_t: GAMMA0_DEFAULT / MU0,
    })
    .unwrap();

    let fdm_sol = fdm_problem
        .solve(CoupledChargeSpinSolverConfig::default(), None)
        .expect("FDM 1D coupled solve must succeed");
    let fdm_current_a = fdm_sol.cell_charge_current_density_a_per_m2[0][2] * (lx * ly);
    let cell_vol = lx * ly * dz;
    let mut fdm_int_torque = [0.0_f64; 3];
    for c in nz_pt..nz_tot {
        let t = fdm_sol.transport_gilbert_torque_per_s[c];
        fdm_int_torque[0] += cell_vol * t[0];
        fdm_int_torque[1] += cell_vol * t[1];
        fdm_int_torque[2] += cell_vol * t[2];
    }

    assert!(fem_res.state.total_charge_current_a > 0.0 && fdm_current_a > 0.0);
    assert_scalar_close(
        "1d_z_fem_vs_fdm_charge_current_a",
        fem_res.state.total_charge_current_a,
        fdm_current_a,
        1.0e-2,
        1.0e-15,
    );
    let fem_torque_norm =
        (fem_int_torque[0].powi(2) + fem_int_torque[1].powi(2) + fem_int_torque[2].powi(2)).sqrt();
    let fdm_torque_norm =
        (fdm_int_torque[0].powi(2) + fdm_int_torque[1].powi(2) + fdm_int_torque[2].powi(2)).sqrt();
    assert!(fem_torque_norm > 0.0 && fdm_torque_norm > 0.0);
    assert_vec3_close(
        "1d_z_fem_vs_fdm_volume_integrated_torque",
        fem_int_torque,
        fdm_int_torque,
        1.0e-2,
        1.0e-30,
    );
}

#[test]
fn tier2_fail_closed_gates_and_conforming_h1_preserved() {
    let base = build_bilayer_column_problem(
        "m3_1c_gates",
        8.0e-9,
        8.0e-9,
        4.0e-9,
        4.0e-9,
        1,
        1,
        1.2e-8,
        [0.0, 0.0, 1.0],
        ExecutionDevice::Cpu,
        1.0e-14,
    );

    // 1. Legacy g_sml_Spm2 > 0 rejected
    let mut bad_sml = base.clone();
    if let SpinInterfaceIR::MixingConductance { g_sml_spm2, .. } =
        &mut bad_sml.spin_transport_modules[0].interfaces[0]
    {
        *g_sml_spm2 = 1.0e13;
    }
    assert!(plan(&bad_sml).is_err(), "legacy g_sml_Spm2 > 0 must fail");

    // 2. g_lattice_Spm2 <= 0 rejected
    let mut bad_lat = base.clone();
    if let SpinInterfaceIR::MixingConductance {
        spin_memory_loss: Some(sml),
        ..
    } = &mut bad_lat.spin_transport_modules[0].interfaces[0]
    {
        sml.g_lattice_spm2 = 0.0;
    }
    assert!(plan(&bad_lat).is_err(), "g_lattice <= 0 must fail");

    // 3. Schur complement violation P = 0.99 rejected
    let mut bad_schur = base.clone();
    bad_schur.spin_transport_modules[0].materials[1]
        .material
        .polarization_p = 0.99;
    assert!(
        plan(&bad_schur).is_err(),
        "Schur complement violation must fail"
    );

    // 4. Missing cert_v3 rejected
    let mut no_cert = base.clone();
    no_cert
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
    assert!(plan(&no_cert).is_err(), "missing cert_v3 must fail");

    // 5. EquipotentialCurrentTerminal rejected on Tier-2
    let mut bad_eqp = base.clone();
    if let CurrentModuleIR::CurrentTransport {
        definition: Some(charge),
        ..
    } = &mut bad_eqp.current_modules[0]
    {
        charge.boundaries.push(ChargeBoundaryIR::EquipotentialCurrentTerminal {
            id: "bad_eqp".to_string(),
            surfaces: vec![SurfaceRefIR {
                object_id: "pt".to_string(),
                surface_id: "bottom".to_string(),
                orientation: [0.0, 0.0, -1.0],
            }],
        });
    }
    assert!(
        plan(&bad_eqp).is_err(),
        "EquipotentialCurrentTerminal must fail on Tier-2"
    );

    // 6. Unsplit shared interface nodes rejected
    let mut unsplit = base.clone();
    let asset = unsplit
        .geometry_assets
        .as_mut()
        .unwrap()
        .fem_domain_mesh_asset
        .as_mut()
        .unwrap();
    let cert = asset
        .build_report
        .as_mut()
        .unwrap()
        .mixed_layer_topology_certificate_v3
        .as_mut()
        .unwrap();
    cert.body_separation_pairs[0].shared_node_count = 4;
    assert!(plan(&unsplit).is_err(), "unsplit shared nodes must fail");

    // 7. Conforming-H1 preserved rejections on single-body box mesh: forced GPU and MixingConductance
    let mut conf_base = base;
    conf_base.geometry.entries = vec![GeometryEntryIR::Box {
        name: "fm".to_string(),
        size: [8.0e-9, 8.0e-9, 4.0e-9],
    }];
    conf_base.regions = vec![RegionIR {
        name: "fm".to_string(),
        geometry: "fm".to_string(),
    }];
    conf_base.physics_objects = vec![PhysicsObjectIR::new(
        "fm",
        "fm",
        PhysicsObjectTypeIR::Ferromagnet,
        "fm",
    )];
    let single_mesh = {
        let lx = 8.0e-9;
        let ly = 8.0e-9;
        let lz = 4.0e-9;
        let mut fnodes = Vec::new();
        let mut foffsets = Vec::new();
        let mut bmarkers = Vec::new();
        let tris: [(u32, [u32; 3]); 12] = [
            // bottom (marker 1)
            (1, [0, 2, 1]),
            (1, [0, 3, 2]),
            // top (marker 2)
            (2, [4, 5, 6]),
            (2, [4, 6, 7]),
            // sidewalls (marker 3)
            (3, [0, 1, 5]),
            (3, [0, 5, 4]),
            (3, [1, 2, 6]),
            (3, [1, 6, 5]),
            (3, [2, 3, 7]),
            (3, [2, 7, 6]),
            (3, [3, 0, 4]),
            (3, [3, 4, 7]),
        ];
        for (m, ns) in tris {
            foffsets.push(fnodes.len() as u32);
            fnodes.extend_from_slice(&ns);
            bmarkers.push(m);
        }
        foffsets.push(fnodes.len() as u32);
        MeshIR {
            quadratic_geometry: None,
            mesh_name: "conforming-fm-box".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [lx, 0.0, 0.0],
                [lx, ly, 0.0],
                [0.0, ly, 0.0],
                [0.0, 0.0, lz],
                [lx, 0.0, lz],
                [lx, ly, lz],
                [0.0, ly, lz],
            ],
            cells: FemConnectivityIR {
                types: vec![FemCellTypeIR::Tet4; 6],
                offsets: vec![0, 4, 8, 12, 16, 20, 24],
                nodes: vec![
                    0, 1, 2, 6,
                    0, 2, 3, 6,
                    0, 3, 7, 6,
                    0, 7, 4, 6,
                    0, 4, 5, 6,
                    0, 5, 1, 6,
                ],
                global_ordinals: (0..6).collect(),
                mesh_parts: vec![FemCellMeshPartIR::Magnetic; 6],
            },
            element_markers: vec![1; 6],
            facets: FemFacetConnectivityIR {
                global_ordinals: (0..12).collect(),
                types: vec![FemFacetTypeIR::Tri3; 12],
                roles: vec![FemFacetRoleIR::Exterior; 12],
                offsets: foffsets,
                nodes: fnodes,
            },
            boundary_markers: bmarkers,
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: Default::default(),
        }
    };
    conf_base.geometry_assets = Some(GeometryAssetsIR {
        fem_mesh_assets: Vec::new(),
        fem_domain_mesh_asset: Some(FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(single_mesh),
            region_markers: vec![FemDomainRegionMarkerIR {
                geometry_name: "fm".to_string(),
                marker: 1,
            }],
            object_region_markers: Vec::new(),
            build_report: None,
        }),
        fdm_grid_assets: Vec::new(),
    });
    let fm_reg = RegionRefIR {
        object_id: "fm".to_string(),
        region_id: None,
    };
    let fm_sidewalls: Vec<SurfaceRefIR> = ["left", "right", "front", "back"]
        .into_iter()
        .map(|s| SurfaceRefIR {
            object_id: "fm".to_string(),
            surface_id: s.to_string(),
            orientation: [1.0, 0.0, 0.0],
        })
        .collect();
    if let CurrentModuleIR::CurrentTransport {
        model,
        coupling,
        solve_region,
        conductivity_s_per_m,
        definition: Some(charge),
        ..
    } = &mut conf_base.current_modules[0]
    {
        *model = CurrentTransportModelIR::OhmicPoisson;
        *coupling = TransportCouplingIR::OneWay;
        *solve_region = None;
        *conductivity_s_per_m = None;
        charge.domain = vec![fm_reg.clone()];
        charge.materials = vec![ChargeTransportMaterialAssignmentIR {
            region: fm_reg.clone(),
            material: ChargeTransportMaterialIR {
                sigma_spm: 4.0e6,
                sigma_parallel_spm: None,
                sigma_perpendicular_spm: None,
                sigma_ahe_spm: None,
            },
        }];
        charge.boundaries = vec![
            ChargeBoundaryIR::VoltageElectrode {
                id: "drive".to_string(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "fm".to_string(),
                    surface_id: "bottom".to_string(),
                    orientation: [0.0, 0.0, -1.0],
                }],
                potential_v: 0.05,
            },
            ChargeBoundaryIR::VoltageElectrode {
                id: "ground".to_string(),
                surfaces: vec![SurfaceRefIR {
                    object_id: "fm".to_string(),
                    surface_id: "top".to_string(),
                    orientation: [0.0, 0.0, 1.0],
                }],
                potential_v: 0.0,
            },
            ChargeBoundaryIR::Insulating {
                id: "sidewalls".to_string(),
                surfaces: fm_sidewalls.clone(),
            },
        ];
        charge.solver.engine = "cg".to_string();
        charge.solver.operator_version = CONFORMING_CHARGE_OP_V1.to_string();
        charge.solver.physical_residual_version = CONFORMING_CHARGE_RES_V1.to_string();
    }
    conf_base.spin_torque_modules.clear();
    let spin_conf = &mut conf_base.spin_transport_modules[0];
    spin_conf.domain = vec![fm_reg.clone()];
    spin_conf.materials = vec![SpinTransportMaterialAssignmentIR {
        region: fm_reg.clone(),
        material: SpinTransportMaterialIR {
            sigma_s_spm: 5.0e6,
            polarization_p: 0.4,
            theta_sh: 0.1,
            lambda_sf_m: 1.0e-8,
            lambda_j_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
            lambda_phi_m: ReactionLengthIR::Disabled(DisabledReactionIR::Disabled),
            spin_capacitance_as_per_v_m3: None,
            capacitance_formula_version: None,
            density_of_states_per_spin_j_inv_m3: None,
        },
    }];
    spin_conf.interfaces.clear();
    spin_conf.boundaries = vec![
        SpinBoundaryIR::SpinSink {
            id: "bot_sink".to_string(),
            surfaces: vec![SurfaceRefIR {
                object_id: "fm".to_string(),
                surface_id: "bottom".to_string(),
                orientation: [0.0, 0.0, -1.0],
            }],
        },
        SpinBoundaryIR::SpinSink {
            id: "top_sink".to_string(),
            surfaces: vec![SurfaceRefIR {
                object_id: "fm".to_string(),
                surface_id: "top".to_string(),
                orientation: [0.0, 0.0, 1.0],
            }],
        },
        SpinBoundaryIR::SpinInsulating {
            id: "sidewalls".to_string(),
            surfaces: fm_sidewalls,
        },
    ];
    spin_conf.constitutive_version = "transport_constitutive.one_way.fullmag.v1".to_string();
    spin_conf.solver.operator_version = CONFORMING_SPIN_OP_V1.to_string();
    spin_conf.solver.physical_residual_version = RESIDUAL_V1.to_string();

    let mut conf_gpu = conf_base.clone();
    conf_gpu.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        serde_json::json!({ "device": "gpu", "execution_precision": "double" }),
    );
    conf_gpu.spin_transport_modules[0]
        .requested_execution
        .device = ExecutionDevice::Gpu;
    let err_conf_gpu = plan(&conf_gpu).expect_err("conforming-H1 must still reject forced GPU");
    assert!(
        err_conf_gpu
            .reasons
            .iter()
            .any(|r| r.contains("CPU") || r.contains("GPU") || r.contains("gpu")),
        "expected conforming-H1 GPU rejection reason, got {:?}",
        err_conf_gpu.reasons
    );

    let mut conf_mix = conf_base;
    conf_mix.spin_transport_modules[0].interfaces = vec![SpinInterfaceIR::MixingConductance {
        id: "self_mix".to_string(),
        normal_to_ferromagnet: [0.0, 0.0, 1.0],
        normal_side: fm_reg.clone(),
        ferromagnet_side: fm_reg,
        normal_surface: None,
        ferromagnet_surface: None,
        g_up_spm2: 1.8e14,
        g_down_spm2: 0.6e14,
        g_r_spm2: 4.2e14,
        g_i_spm2: 0.7e14,
        g_sml_spm2: 0.0,
        spin_memory_loss: None,
        absorption: "full".to_string(),
        formula_version: "magnetoelectronic.fullmag.v2".to_string(),
    }];
    let err_conf_mix =
        plan(&conf_mix).expect_err("conforming-H1 must still reject MixingConductance");
    assert!(
        err_conf_mix
            .reasons
            .iter()
            .any(|r| r.to_ascii_lowercase().contains("mixing")
                || r.to_ascii_lowercase().contains("transparent")
                || r.contains("M1")),
        "expected conforming-H1 MixingConductance rejection, got {:?}",
        err_conf_mix.reasons
    );
}
