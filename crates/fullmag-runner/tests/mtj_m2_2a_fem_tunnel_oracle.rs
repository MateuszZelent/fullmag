#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

use fullmag_ir::{
    BackendTarget, ExecutionPrecision, FemCellMeshPartIR, FemCellTypeIR, FemConnectivityIR,
    FemFacetConnectivityIR, FemFacetRoleIR, FemFacetTypeIR, MeshIR, MultilayerAxisIR, ProblemIR,
    ResolvedFemMtjTransportIR, ResolvedFemTunnelBarrierIR, SurfaceSelectorIR,
    TunnelBarrierFormulationIR, TunnelBarrierInterfaceIR, TunnelBreakdownPolicyIR,
    TunnelRefreshModeIR,
};
use fullmag_plan::mtj::ERR_MTJ_BROKEN_H1_UNIMPLEMENTED;
use fullmag_plan::plan;
use fullmag_runner::{solve_fem_mtj_tunnel_transport_cpu, FemTunnelOracleResult};

struct TwoColumnSplitTestFixture {
    mesh: MeshIR,
    area: f64,
    l1: f64,
    l2: f64,
    sigma1: f64,
    sigma2: f64,
    minus_facet: [u32; 3],
    plus_facet: [u32; 3],
    minus_terminal_nodes: Vec<u32>,
    plus_terminal_nodes: Vec<u32>,
}

fn build_two_column_split_mesh() -> TwoColumnSplitTestFixture {
    let lx = 20.0e-9;
    let ly = 15.0e-9;
    let area = 0.5 * lx * ly;
    let l1 = 4.0e-9;
    let l2 = 6.0e-9;
    let sigma1 = 1.2e6;
    let sigma2 = 2.8e6;

    let z_planes = [0.0, 2.0e-9, 4.0e-9, 4.0e-9, 7.0e-9, 10.0e-9];
    let mut nodes = Vec::with_capacity(18);
    for &z in &z_planes {
        nodes.push([0.0, 0.0, z]);
        nodes.push([lx, 0.0, z]);
        nodes.push([0.0, ly, z]);
    }

    let cells = FemConnectivityIR {
        types: vec![
            FemCellTypeIR::Prism6,
            FemCellTypeIR::Prism6,
            FemCellTypeIR::Prism6,
            FemCellTypeIR::Prism6,
        ],
        offsets: vec![0, 6, 12, 18, 24],
        nodes: vec![
            0, 1, 2, 3, 4, 5,
            3, 4, 5, 6, 7, 8,
            9, 10, 11, 12, 13, 14,
            12, 13, 14, 15, 16, 17,
        ],
        global_ordinals: vec![0, 1, 2, 3],
        mesh_parts: vec![
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::Magnetic,
            FemCellMeshPartIR::Magnetic,
        ],
    };

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut facet_global_ordinals = Vec::new();
    let mut boundary_markers = Vec::new();

    let tri_facets: &[([u32; 3], u32)] = &[
        ([0, 2, 1], 1),
        ([6, 7, 8], 10),
        ([9, 11, 10], 11),
        ([15, 16, 17], 2),
    ];
    for &(nodes_tri, marker) in tri_facets {
        facet_types.push(FemFacetTypeIR::Tri3);
        facet_roles.push(FemFacetRoleIR::Exterior);
        facet_nodes.extend_from_slice(&nodes_tri);
        facet_offsets.push(facet_nodes.len() as u32);
        facet_global_ordinals.push(boundary_markers.len() as u64);
        boundary_markers.push(marker);
    }

    let quad_facets: &[([u32; 4], u32)] = &[
        ([0, 1, 4, 3], 3),
        ([1, 2, 5, 4], 3),
        ([2, 0, 3, 5], 3),
        ([3, 4, 7, 6], 3),
        ([4, 5, 8, 7], 3),
        ([5, 3, 6, 8], 3),
        ([9, 10, 13, 12], 3),
        ([10, 11, 14, 13], 3),
        ([11, 9, 12, 14], 3),
        ([12, 13, 16, 15], 3),
        ([13, 14, 17, 16], 3),
        ([14, 12, 15, 17], 3),
    ];
    for &(nodes_quad, marker) in quad_facets {
        facet_types.push(FemFacetTypeIR::Quad4);
        facet_roles.push(FemFacetRoleIR::Exterior);
        facet_nodes.extend_from_slice(&nodes_quad);
        facet_offsets.push(facet_nodes.len() as u32);
        facet_global_ordinals.push(boundary_markers.len() as u64);
        boundary_markers.push(marker);
    }

    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: "fem-m22a-two-column-split".to_string(),
        nodes,
        cells,
        element_markers: vec![1, 1, 2, 2],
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
        per_domain_quality: Default::default(),
    };

    TwoColumnSplitTestFixture {
        mesh,
        area,
        l1,
        l2,
        sigma1,
        sigma2,
        minus_facet: [6, 7, 8],
        plus_facet: [9, 10, 11],
        minus_terminal_nodes: vec![0, 1, 2],
        plus_terminal_nodes: vec![15, 16, 17],
    }
}

fn make_transport_ir(
    f: &TwoColumnSplitTestFixture,
    g_p: f64,
    g_ap: f64,
    v_half_v: Option<f64>,
    c1_p: f64,
    c2_p: f64,
    c1_ap: f64,
    c2_ap: f64,
) -> ResolvedFemMtjTransportIR {
    ResolvedFemMtjTransportIR {
        operator_version: "fem_charge_tunnel_broken_h1_robin.v1".to_string(),
        engine: "fem_charge_tunnel_robin_hypre_cpu_v1".to_string(),
        tunnel_barriers: vec![ResolvedFemTunnelBarrierIR {
            id: "mgo".to_string(),
            marker_name: "Gamma_MgO".to_string(),
            minus_object_id: "pl".to_string(),
            plus_object_id: "rl".to_string(),
            minus_body_marker: 1,
            plus_body_marker: 2,
            unit_normal: [0.0, 0.0, 1.0],
            minus_facet_nodes: vec![f.minus_facet],
            plus_facet_nodes: vec![f.plus_facet],
            facet_areas_m2: vec![f.area],
            g_p_s_per_m2: g_p,
            g_ap_s_per_m2: g_ap,
            v_half_v,
            bdr_c1_p_per_v: c1_p,
            bdr_c2_p_per_v2: c2_p,
            bdr_c1_ap_per_v: c1_ap,
            bdr_c2_ap_per_v2: c2_ap,
            torkance_dl_a1: 0.0,
            torkance_dl_a2: 0.0,
            torkance_fl_b0: 0.0,
            torkance_fl_b1: 0.0,
            torkance_fl_b2: 0.0,
            v_breakdown_v: 2.0,
            breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
            refresh_mode: TunnelRefreshModeIR::PerRkStage,
            refresh_epsilon_m: None,
            barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
            barrier_spacer_id: None,
            barrier_thickness_m: None,
            barrier_element_indices: Vec::new(),
            barrier_element_facet_indices: Vec::new(),
            reaction_on_reference: true,
            interface_topology_digest: "sha256:test".to_string(),
        }],
        conduction_object_ids: vec!["pl".to_string(), "rl".to_string()],
        element_conductivity_spm: vec![f.sigma1, f.sigma1, f.sigma2, f.sigma2],
        minus_terminal_nodes: f.minus_terminal_nodes.clone(),
        plus_terminal_nodes: f.plus_terminal_nodes.clone(),
        linear_rel_tol: 1.0e-13,
        linear_max_iters: 2000,
        newton_rel_tol: 1.0e-11,
        newton_max_iters: 40,
        minus_terminal_potential_v: 0.0,
        plus_terminal_potential_v: 0.0,
        enable_interface_stt: false,
        bind_vcma_voltage_view: false,
        external_circuit: None,
        oersted: Default::default(),
        provenance_identifiers: vec![
            "operator:fem_charge_tunnel_broken_h1_robin.v1".to_string(),
            "engine:fem_charge_tunnel_robin_hypre_cpu_v1".to_string(),
            "formula:tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        ],
    }
}

fn uniform_angle_node_m(angle_rad: f64) -> Vec<[f64; 3]> {
    let mut node_m = Vec::with_capacity(18);
    for _ in 0..9 {
        node_m.push([1.0, 0.0, 0.0]);
    }
    let m_plus = [angle_rad.cos(), angle_rad.sin(), 0.0];
    for _ in 9..18 {
        node_m.push(m_plus);
    }
    node_m
}

fn eval_bdr_chord_ref(
    g_p: f64,
    g_ap: f64,
    v_half: Option<f64>,
    c1_p: f64,
    c2_p: f64,
    c1_ap: f64,
    c2_ap: f64,
    cos_theta: f64,
    v: f64,
) -> f64 {
    let c = cos_theta.clamp(-1.0, 1.0);
    let w_p = 0.5 * (1.0 + c);
    let w_ap = 0.5 * (1.0 - c);
    let gp = g_p * (1.0 + c1_p * v + c2_p * v * v);
    let gap = g_ap * (1.0 + c1_ap * v + c2_ap * v * v);
    if let Some(vh) = v_half.filter(|&x| x > 0.0) {
        let denom = 1.0 + (v / vh) * (v / vh);
        gap + ((gp - gap) / denom) * w_p
    } else {
        gp * w_p + gap * w_ap
    }
}

fn bisection_1d_bdr(
    v_minus_minus_plus: f64,
    r_series: f64,
    area: f64,
    g_p: f64,
    g_ap: f64,
    v_half: Option<f64>,
    c1_p: f64,
    c2_p: f64,
    c1_ap: f64,
    c2_ap: f64,
    cos_theta: f64,
) -> f64 {
    let res = |dphi: f64| -> f64 {
        let g = eval_bdr_chord_ref(g_p, g_ap, v_half, c1_p, c2_p, c1_ap, c2_ap, cos_theta, dphi);
        let cur = area * g * dphi;
        cur * r_series + dphi - v_minus_minus_plus
    };
    let mut lo = v_minus_minus_plus.min(0.0) - 0.1;
    let mut hi = v_minus_minus_plus.max(0.0) + 0.1;
    assert!(res(lo) < 0.0 && res(hi) > 0.0);
    for _ in 0..120 {
        let mid = 0.5 * (lo + hi);
        if res(mid) <= 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn assert_rel_near(actual: f64, expected: f64, rel_tol: f64, label: &str) {
    let diff = (actual - expected).abs();
    let rel = diff / expected.abs().max(1.0e-30);
    assert!(
        actual.is_finite() && rel <= rel_tol,
        "{label}: actual={actual:.15e} expected={expected:.15e} rel={rel:.3e} > {rel_tol:.3e}"
    );
}

#[test]
fn mtj_m2_2a_rust_1d_analytical_linear_p_ap_and_tmr_ratio() {
    let f = build_two_column_split_mesh();
    let g_p = 1.25e11;
    let tmr_0 = 1.5;
    let g_ap = g_p / (1.0 + tmr_0);
    let transport = make_transport_ir(&f, g_p, g_ap, None, 0.0, 0.0, 0.0, 0.0);

    let r1 = f.l1 / (f.sigma1 * f.area);
    let r2 = f.l2 / (f.sigma2 * f.area);
    let v_minus = 0.8;
    let v_plus = 0.2;
    let dv = v_minus - v_plus;

    let solve_at = |angle: f64, g_eff: f64| -> FemTunnelOracleResult {
        let node_m = uniform_angle_node_m(angle);
        let res =
            solve_fem_mtj_tunnel_transport_cpu(&f.mesh, &transport, &node_m, v_minus, v_plus)
                .expect("CPU tunnel Robin oracle solve should succeed");
        assert!(res.converged);
        assert_eq!(res.resolved_solver, "hypre_boomeramg_pcg");
        assert!(res.flux_balance_rel_error <= 1.0e-9);
        let r_expected = r1 + 1.0 / (g_eff * f.area) + r2;
        let i_expected = dv / r_expected;
        assert_rel_near(res.current_a, i_expected, 1.0e-9, "linear 1D current");
        assert_rel_near(res.resistance_ohm, r_expected, 1.0e-9, "linear 1D resistance");
        res
    };

    let res_p = solve_at(0.0, g_p);
    let res_ap = solve_at(std::f64::consts::PI, g_ap);
    let _res_90 = solve_at(std::f64::consts::FRAC_PI_2, 0.5 * (g_p + g_ap));

    let tmr_ratio = res_p.current_a / res_ap.current_a;
    let expected_ratio =
        (r1 + r2 + 1.0 / (g_ap * f.area)) / (r1 + r2 + 1.0 / (g_p * f.area));
    assert_rel_near(tmr_ratio, expected_ratio, 1.0e-9, "exact TMR current ratio");
    assert!(
        ((tmr_ratio - (1.0 + tmr_0)) / (1.0 + tmr_0)).abs() < 1.0e-3,
        "barrier-dominated I_P/I_AP ({tmr_ratio:.6}) should match 1+tmr_0 ({:.6}) within 0.1%",
        1.0 + tmr_0
    );
}

#[test]
fn mtj_m2_2a_rust_nonlinear_bdr_and_v_half_matches_bisection() {
    let f = build_two_column_split_mesh();
    let g_p = 1.25e11;
    let g_ap = 5.0e10;
    let v_half = Some(0.35);
    let (c1_p, c2_p, c1_ap, c2_ap) = (0.35, 1.15, 0.20, 0.70);
    let transport = make_transport_ir(&f, g_p, g_ap, v_half, c1_p, c2_p, c1_ap, c2_ap);

    let theta = std::f64::consts::FRAC_PI_4;
    let cos_theta = theta.cos();
    let node_m = uniform_angle_node_m(theta);
    let r_series = f.l1 / (f.sigma1 * f.area) + f.l2 / (f.sigma2 * f.area);

    for (v_minus, v_plus) in [(0.0, 0.48), (0.48, 0.0)] {
        let res =
            solve_fem_mtj_tunnel_transport_cpu(&f.mesh, &transport, &node_m, v_minus, v_plus)
                .expect("nonlinear BDR CPU Robin oracle solve should succeed");
        assert!(res.converged);
        assert!(res.newton_iterations >= 1);
        assert!(res.flux_balance_rel_error <= 1.0e-9);

        let dphi_ref = bisection_1d_bdr(
            v_minus - v_plus,
            r_series,
            f.area,
            g_p,
            g_ap,
            v_half,
            c1_p,
            c2_p,
            c1_ap,
            c2_ap,
            cos_theta,
        );
        let g_ref = eval_bdr_chord_ref(
            g_p, g_ap, v_half, c1_p, c2_p, c1_ap, c2_ap, cos_theta, dphi_ref,
        );
        let current_ref = f.area * g_ref * dphi_ref;
        assert_rel_near(res.mean_delta_phi_v, dphi_ref, 1.0e-8, "nonlinear BDR dPhi");
        assert_rel_near(res.current_a, current_ref, 1.0e-8, "nonlinear BDR current");
    }
}

#[test]
fn mtj_m2_2a_public_plan_still_fails_closed_broken_h1() {
    let mut ir = ProblemIR::bootstrap_example();
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.tunnel_barriers.push(TunnelBarrierInterfaceIR {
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
        v_breakdown: 1.0,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::BrokenH1Robin,
        barrier_thickness_m: Some(1.0e-9),
        reaction_on_reference: true,
        enabled: true,
    });

    let err = plan(&ir).expect_err("public FEM broken_h1_robin must fail closed until M2.2c");
    assert!(
        err.reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_BROKEN_H1_UNIMPLEMENTED)),
        "expected {ERR_MTJ_BROKEN_H1_UNIMPLEMENTED}, got {:?}",
        err.reasons
    );
}
