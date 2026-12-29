#![cfg(any(feature = "fem-gpu", feature = "fem-native"))]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use fullmag_ir::*;
use fullmag_plan::mtj::{
    ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED, ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE,
    ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS,
};
use fullmag_plan::plan;
use fullmag_runner::{
    run_problem, solve_fem_mtj_tunnel_transport_cpu, FemTunnelOracleResult, RunStatus,
};

#[cfg(feature = "fem-gpu")]
use fullmag_runner::{is_native_fem_cpu_available, is_native_fem_gpu_available};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);
#[cfg(feature = "fem-gpu")]
static FEM_GPU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fullmag-mtj-m3-1b-{tag}-{}-{seq}",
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

fn prism6_jacobian_and_volume(pts: &[[f64; 3]]) -> (Vec<f64>, Vec<f64>, f64) {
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

fn percentile_05(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let pos = (values.len() - 1) as f64 * 0.05;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let w = pos - lo as f64;
    values[lo] * (1.0 - w) + values[hi] * w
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
    let f_res = |dphi: f64| -> f64 {
        let g = eval_bdr_chord_ref(g_p, g_ap, v_half, c1_p, c2_p, c1_ap, c2_ap, cos_theta, dphi);
        let cur = area * g * dphi;
        cur * r_series + dphi - v_minus_minus_plus
    };
    let mut lo = v_minus_minus_plus.min(0.0) - 0.1;
    let mut hi = v_minus_minus_plus.max(0.0) + 0.1;
    assert!(f_res(lo) < 0.0 && f_res(hi) > 0.0, "bisection bracket failed");
    for _ in 0..120 {
        let mid = 0.5 * (lo + hi);
        if f_res(mid) <= 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

fn assert_scalar_close(label: &str, lhs: f64, rhs: f64, rel_tol: f64, abs_tol: f64) {
    assert!(
        lhs.is_finite() && rhs.is_finite(),
        "{label}: non-finite lhs={lhs} rhs={rhs}"
    );
    let scale = lhs.abs().max(rhs.abs());
    let diff = (lhs - rhs).abs();
    assert!(
        diff <= rel_tol * scale + abs_tol,
        "{label}: lhs={lhs:.12e} rhs={rhs:.12e} diff={diff:.3e} rel={:.3e} (tol rel={rel_tol:.1e}, abs={abs_tol:.1e})",
        if scale > 0.0 { diff / scale } else { diff }
    );
}

#[cfg(feature = "fem-gpu")]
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

struct Column2BTestFixture {
    mesh: MeshIR,
    area: f64,
    l1: f64,
    l2: f64,
    t_b: f64,
    sigma1: f64,
    sigma2: f64,
    nz_barrier: usize,
    minus_nodes: [u32; 3],
    plus_nodes: [u32; 3],
    barrier_mid_nodes: Vec<u32>,
    barrier_elem_indices: Vec<u32>,
    minus_terminal_nodes: Vec<u32>,
    plus_terminal_nodes: Vec<u32>,
    element_conductivity_spm: Vec<f64>,
}

fn build_2b_column_mesh(nz_barrier: usize) -> Column2BTestFixture {
    assert!(nz_barrier >= 1);
    let lx = 20.0e-9;
    let ly = 15.0e-9;
    let area = 0.5 * lx * ly;
    let l1 = 4.0e-9;
    let t_b = 1.0e-9;
    let l2 = 6.0e-9;
    let sigma1 = 1.2e6;
    let sigma2 = 2.8e6;

    // Planes: bottom electrode (0, 2nm, 4nm), barrier interior planes (4..4+t_b), top electrode (+3nm, +6nm)
    let mut z_planes = vec![0.0, 2.0e-9, l1];
    for step in 1..nz_barrier {
        z_planes.push(l1 + t_b * (step as f64) / (nz_barrier as f64));
    }
    z_planes.push(l1 + t_b);
    z_planes.push(l1 + t_b + 3.0e-9);
    z_planes.push(l1 + t_b + l2);

    let n_planes = z_planes.len();
    let mut nodes = Vec::with_capacity(n_planes * 3);
    for &z in &z_planes {
        nodes.push([0.0, 0.0, z]);
        nodes.push([lx, 0.0, z]);
        nodes.push([0.0, ly, z]);
    }

    let n_cells = n_planes - 1;
    let mut cell_nodes = Vec::with_capacity(n_cells * 6);
    let mut cell_parts = Vec::with_capacity(n_cells);
    let mut element_markers = Vec::with_capacity(n_cells);
    let mut element_conductivity_spm = Vec::with_capacity(n_cells);
    let mut barrier_elem_indices = Vec::new();

    for c in 0..n_cells {
        let lo = (3 * c) as u32;
        let hi = (3 * (c + 1)) as u32;
        cell_nodes.extend_from_slice(&[lo, lo + 1, lo + 2, hi, hi + 1, hi + 2]);
        if c < 2 {
            cell_parts.push(FemCellMeshPartIR::Magnetic);
            element_markers.push(1);
            element_conductivity_spm.push(sigma1);
        } else if c < 2 + nz_barrier {
            cell_parts.push(FemCellMeshPartIR::TransitionAir);
            element_markers.push(0);
            element_conductivity_spm.push(0.0);
            barrier_elem_indices.push(c as u32);
        } else {
            cell_parts.push(FemCellMeshPartIR::Magnetic);
            element_markers.push(2);
            element_conductivity_spm.push(sigma2);
        }
    }

    let cells = FemConnectivityIR {
        types: vec![FemCellTypeIR::Prism6; n_cells],
        offsets: (0..=n_cells).map(|i| (i * 6) as u32).collect(),
        nodes: cell_nodes,
        global_ordinals: (0..n_cells as u64).collect(),
        mesh_parts: cell_parts,
    };

    let minus_nodes = [6, 7, 8];
    let plus_plane_idx = 2 + nz_barrier;
    let p_base = (3 * plus_plane_idx) as u32;
    let plus_nodes = [p_base, p_base + 1, p_base + 2];
    let mut barrier_mid_nodes = Vec::new();
    for step in 1..nz_barrier {
        let base = (3 * (2 + step)) as u32;
        barrier_mid_nodes.extend_from_slice(&[base, base + 1, base + 2]);
    }
    let top_base = (3 * (n_planes - 1)) as u32;

    let mut facet_types = Vec::new();
    let mut facet_roles = Vec::new();
    let mut facet_offsets = vec![0u32];
    let mut facet_nodes = Vec::new();
    let mut boundary_markers = Vec::new();
    let mut push_facet = |ft: FemFacetTypeIR, role: FemFacetRoleIR, vs: &[u32], marker: u32| {
        facet_types.push(ft);
        facet_roles.push(role);
        facet_nodes.extend_from_slice(vs);
        facet_offsets.push(facet_nodes.len() as u32);
        boundary_markers.push(marker);
    };
    push_facet(FemFacetTypeIR::Tri3, FemFacetRoleIR::Exterior, &[0, 2, 1], 1);
    push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &minus_nodes,
        10,
    );
    push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::MaterialInterface,
        &plus_nodes,
        11,
    );
    push_facet(
        FemFacetTypeIR::Tri3,
        FemFacetRoleIR::Exterior,
        &[top_base, top_base + 1, top_base + 2],
        2,
    );
    for c in 0..n_cells {
        let b = (3 * c) as u32;
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            &[b, b + 1, b + 4, b + 3],
            3,
        );
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            &[b + 1, b + 2, b + 5, b + 4],
            3,
        );
        push_facet(
            FemFacetTypeIR::Quad4,
            FemFacetRoleIR::Exterior,
            &[b + 2, b, b + 3, b + 5],
            3,
        );
    }

    let facet_count = facet_types.len();
    let mesh = MeshIR {
        quadratic_geometry: None,
        mesh_name: format!("fem-m3-1b-2b-col-nz{nz_barrier}"),
        nodes,
        cells,
        element_markers,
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

    Column2BTestFixture {
        mesh,
        area,
        l1,
        l2,
        t_b,
        sigma1,
        sigma2,
        nz_barrier,
        minus_nodes,
        plus_nodes,
        barrier_mid_nodes,
        barrier_elem_indices,
        minus_terminal_nodes: vec![0, 1, 2],
        plus_terminal_nodes: vec![top_base, top_base + 1, top_base + 2],
        element_conductivity_spm,
    }
}

fn make_2b_column_transport(
    f: &Column2BTestFixture,
    g_p: f64,
    g_ap: f64,
    v_half_v: Option<f64>,
    c1_p: f64,
    c2_p: f64,
    c1_ap: f64,
    c2_ap: f64,
) -> ResolvedFemMtjTransportIR {
    let n_bar = f.barrier_elem_indices.len();
    ResolvedFemMtjTransportIR {
        operator_version: "fem_charge_tunnel_volumetric_sigma.v1".to_string(),
        engine: "fem_charge_tunnel_volumetric_cpu_v1".to_string(),
        tunnel_barriers: vec![ResolvedFemTunnelBarrierIR {
            id: "mgo".to_string(),
            marker_name: "Gamma_MgO".to_string(),
            minus_object_id: "rl".to_string(),
            plus_object_id: "fl".to_string(),
            minus_body_marker: 1,
            plus_body_marker: 2,
            unit_normal: [0.0, 0.0, 1.0],
            minus_facet_nodes: vec![f.minus_nodes],
            plus_facet_nodes: vec![f.plus_nodes],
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
            barrier_formulation: TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
            barrier_spacer_id: Some("mgo_spacer".to_string()),
            barrier_thickness_m: Some(f.t_b),
            barrier_element_indices: f.barrier_elem_indices.clone(),
            barrier_element_facet_indices: vec![0; n_bar],
            reaction_on_reference: true,
            interface_topology_digest: "sha256:m3-1b-test".to_string(),
        }],
        conduction_object_ids: vec!["rl".to_string(), "fl".to_string()],
        element_conductivity_spm: f.element_conductivity_spm.clone(),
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
            "operator:fem_charge_tunnel_volumetric_sigma.v1".to_string(),
            "engine:fem_charge_tunnel_volumetric_cpu_v1".to_string(),
            "formula:mtj_tier2_fiorentini_volumetric_sigma.v1".to_string(),
        ],
    }
}

fn uniform_angle_2b_node_m(f: &Column2BTestFixture, angle_rad: f64) -> Vec<[f64; 3]> {
    let n_nodes = f.mesh.nodes.len();
    let mid_set: BTreeSet<u32> = f.barrier_mid_nodes.iter().copied().collect();
    let plus_start = f.plus_nodes[0];
    let m_plus = [angle_rad.cos(), angle_rad.sin(), 0.0];
    (0..n_nodes as u32)
        .map(|nid| {
            if mid_set.contains(&nid) {
                // Verify m_validation_dof accepts zero magnetization on interior spacer nodes!
                [0.0, 0.0, 0.0]
            } else if nid >= plus_start {
                m_plus
            } else {
                [1.0, 0.0, 0.0]
            }
        })
        .collect()
}

fn assert_1d_column_2b_gates(f: &Column2BTestFixture) {
    let g_p = 1.25e11;
    let g_ap = 5.0e10;
    let r_series = f.l1 / (f.sigma1 * f.area) + f.l2 / (f.sigma2 * f.area);

    // 1. Linear 2B across P, AP, 90 deg (< 1e-10 vs 1D analytic and flux balance)
    let tr_lin = make_2b_column_transport(f, g_p, g_ap, None, 0.0, 0.0, 0.0, 0.0);
    for (angle, g_expected) in [
        (0.0, g_p),
        (std::f64::consts::PI, g_ap),
        (0.5 * std::f64::consts::PI, 0.5 * (g_p + g_ap)),
    ] {
        let m = uniform_angle_2b_node_m(f, angle);
        let res: FemTunnelOracleResult =
            solve_fem_mtj_tunnel_transport_cpu(&f.mesh, &tr_lin, &m, 0.8, 0.2)
                .expect("2B 1D column linear solve must succeed");
        assert!(res.converged);
        assert_scalar_close("flux_balance", res.flux_balance_rel_error, 0.0, 0.0, 1.0e-10);
        let r_tot = r_series + 1.0 / (g_expected * f.area);
        let i_expected = 0.6 / r_tot;
        assert_scalar_close("linear_2b_current", res.current_a, i_expected, 1.0e-10, 1.0e-22);
        assert_scalar_close("linear_2b_resistance", res.resistance_ohm, r_tot, 1.0e-10, 1.0e-12);
        if f.nz_barrier == 2 {
            let phi_m = res.potential_v[f.minus_nodes[0] as usize];
            let phi_p = res.potential_v[f.plus_nodes[0] as usize];
            let phi_mid = res.potential_v[f.barrier_mid_nodes[0] as usize];
            assert_scalar_close(
                "linear_2b_mid_spacer_phi",
                phi_mid,
                0.5 * (phi_m + phi_p),
                1.0e-10,
                1.0e-15,
            );
        }
    }

    // 2. Nonlinear BDR + v_half at 60 deg (< 1e-10 vs bisection oracle and flux balance)
    let tr_nl = make_2b_column_transport(f, g_p, g_ap, Some(0.35), 0.20, 0.90, 0.10, 0.50);
    let theta = std::f64::consts::FRAC_PI_3;
    let m_nl = uniform_angle_2b_node_m(f, theta);
    for (v_m, v_p) in [(0.0, 0.50), (0.50, 0.0)] {
        let res = solve_fem_mtj_tunnel_transport_cpu(&f.mesh, &tr_nl, &m_nl, v_m, v_p)
            .expect("2B 1D column nonlinear solve must succeed");
        assert!(res.converged);
        assert_scalar_close("nl_flux_balance", res.flux_balance_rel_error, 0.0, 0.0, 1.0e-10);
        let dphi_ref = bisection_1d_bdr(
            v_m - v_p,
            r_series,
            f.area,
            g_p,
            g_ap,
            Some(0.35),
            0.20,
            0.90,
            0.10,
            0.50,
            theta.cos(),
        );
        let g_ref = eval_bdr_chord_ref(
            g_p,
            g_ap,
            Some(0.35),
            0.20,
            0.90,
            0.10,
            0.50,
            theta.cos(),
            dphi_ref,
        );
        let cur_ref = f.area * g_ref * dphi_ref;
        assert_scalar_close("nl_2b_dphi", res.mean_delta_phi_v, dphi_ref, 1.0e-10, 1.0e-15);
        assert_scalar_close("nl_2b_current", res.current_a, cur_ref, 1.0e-10, 1.0e-22);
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

/// Builds a d = 40 nm (R = 20 nm) physical-spacer p-MTJ cylinder (`rl` + MgO spacer + `fl`)
/// with a `matched_facet_pair` Gamma_MgO marker and `SpacerRegionV3IR { spacer_kind: "tunnel_barrier" }`.
fn build_d40nm_pmtj_cylinder_problem(
    formulation: TunnelBarrierFormulationIR,
    nz_barrier: usize,
    device: &str,
    with_bdr: bool,
    dt_s: f64,
    refresh_mode: TunnelRefreshModeIR,
) -> ProblemIR {
    assert!(nz_barrier >= 1);
    let r_outer = 20.0e-9; // d = 40 nm
    let r_inner = 10.0e-9;
    let l1 = 4.0e-9;
    let t_b = 1.0e-9;
    let l2 = 1.5e-9;
    let n_sec = 8usize;
    let pts_per_plane = 1 + 2 * n_sec;

    let mut ir = ProblemIR::bootstrap_example();
    ir.problem_meta.name = "mtj_m3_1b_d40nm_pmtj".to_string();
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
                    radius: r_outer,
                    height: l1,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, 0.5 * l1],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Cylinder {
                    name: "fl_cyl".to_string(),
                    radius: r_outer,
                    height: l2,
                    axis: [0.0, 0.0, 1.0],
                }),
                by: [0.0, 0.0, l1 + t_b + 0.5 * l2],
            },
        ],
    };
    let rl_mat = MaterialIR {
        name: "CoFeB_RL_PMA".to_string(),
        saturation_magnetisation: 1.05e6,
        exchange_stiffness: 2.0e-11,
        damping: 0.05,
        uniaxial_anisotropy: Some(6.0e5),
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    };
    let fl_mat = MaterialIR {
        name: "CoFeB_FL_PMA".to_string(),
        saturation_magnetisation: 0.90e6,
        exchange_stiffness: 1.5e-11,
        damping: 0.03,
        uniaxial_anisotropy: Some(1.5e5),
        anisotropy_axis: Some([0.0, 0.0, 1.0]),
        ..Default::default()
    };
    ir.materials = vec![rl_mat.clone(), fl_mat.clone()];
    // Non-uniform p-MTJ texture: slightly canted RL + vortex-core non-uniform FL
    ir.magnets = vec![
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB_RL_PMA".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: normalize3([0.12, 0.04, 0.992]),
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB_FL_PMA".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::PresetTexture {
                preset_kind: "vortex".to_string(),
                preset_version: 2,
                preset_params: BTreeMap::from([
                    ("circulation".to_string(), serde_json::json!(1)),
                    ("core_polarity".to_string(), serde_json::json!(1)),
                ]),
                mapping: Default::default(),
                texture_transform: Default::default(),
            }),
            absorbing_boundary: None,
        },
    ];
    ir.energy_terms = vec![
        EnergyTermIR::Exchange,
        EnergyTermIR::Zeeman {
            b: [0.015, -0.010, 0.040],
        },
    ];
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
    ir.backend_policy.requested_backend = BackendTarget::Fem;
    ir.backend_policy.execution_precision = ExecutionPrecision::Double;
    ir.validation_profile.execution_mode = ExecutionMode::Strict;
    ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: None,
        fem: Some(
            serde_json::from_value(serde_json::json!({
                "order": 1,
                "hmax": 10.0e-9
            }))
            .expect("valid FemHintsIR"),
        ),
        hybrid: None,
    });
    ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
        id: "mgo".to_string(),
        schema_version: "mtj_tunnel_barrier.v1".to_string(),
        formula_version: "tunnel_barrier_bdr_torkance.fullmag.v1".to_string(),
        surface_selector: SurfaceSelectorIR::InterfaceMarker {
            marker_name: "Gamma_MgO".to_string(),
            minus_object_id: "rl".to_string(),
            plus_object_id: "fl".to_string(),
            normal: [0.0, 0.0, 1.0],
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
        v_breakdown: 1.2,
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode,
        refresh_epsilon_m: None,
        barrier_formulation: formulation,
        barrier_thickness_m: Some(t_b),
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
        spin_polarization: [0.0, 0.0, -1.0],
        interface_normal: [0.0, 0.0, 1.0],
        lambda_asymmetry: 1.0,
        epsilon_prime: 0.0,
    }];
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
        barrier_thickness: Some(t_b),
        normal: [0.0, 0.0, 1.0],
        tunnel_barrier_id: Some("mgo".to_string()),
        enabled: true,
    }];
    ir.external_circuits = vec![ExternalCircuitIR {
        id: "circ_pmtj_4t".to_string(),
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
        dc_bias_current: 0.0,
        dc_bias_voltage: Some(0.32),
        dc_envelope: None,
        rf_power_dbm: None,
        rf_frequency_hz: None,
        rf_phase_rad: 0.0,
        field_line_drive: None,
        enabled: true,
    }];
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

    // Build contiguous Prism6 cylinder with nz_barrier TransitionAir spacer layers
    let mut z_levels = vec![0.0, l1];
    for step in 1..nz_barrier {
        z_levels.push(l1 + t_b * (step as f64) / (nz_barrier as f64));
    }
    z_levels.push(l1 + t_b);
    z_levels.push(l1 + t_b + l2);
    let n_planes = z_levels.len();

    let mut nodes = Vec::with_capacity(n_planes * pts_per_plane);
    for &z in &z_levels {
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

    for p in 0..(n_planes - 1) {
        let lo_off = (p * pts_per_plane) as u32;
        let hi_off = ((p + 1) * pts_per_plane) as u32;
        let (marker, part) = if p == 0 {
            (1u32, FemCellMeshPartIR::Magnetic)
        } else if p <= nz_barrier {
            (0u32, FemCellMeshPartIR::TransitionAir)
        } else {
            (2u32, FemCellMeshPartIR::Magnetic)
        };
        for &[a, b, c] in &tris_ccw {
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
            cell_parts.push(part);
        }
    }
    let cell_count = cell_types.len();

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
    let fl_bot_off = ((1 + nz_barrier) * pts_per_plane) as u32;
    let fl_top_off = ((2 + nz_barrier) * pts_per_plane) as u32;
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
    for &[a, b, c] in &tris_ccw {
        add_facet(
            FemFacetTypeIR::Tri3,
            FemFacetRoleIR::Exterior,
            &[fl_top_off + a, fl_top_off + b, fl_top_off + c],
            2,
        );
    }
    for p in 0..(n_planes - 1) {
        let lo_off = (p * pts_per_plane) as u32;
        let hi_off = ((p + 1) * pts_per_plane) as u32;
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
        mesh_name: format!("fem-m3-1b-d40nm-pmtj-nz{nz_barrier}"),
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
        per_domain_quality: Default::default(),
    };

    let mut all_dets = Vec::new();
    let mut all_scaled = Vec::new();
    let mut per_marker_vols: BTreeMap<u32, f64> = BTreeMap::new();
    let mut per_marker_elems: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    let mut per_marker_nodes: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    let mut by_marker: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut by_part: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for ci in 0..cell_count {
        let mk = mesh.element_markers[ci];
        let part_str = match mesh.cells.mesh_parts[ci] {
            FemCellMeshPartIR::Magnetic => "magnetic",
            FemCellMeshPartIR::TransitionAir => "transition_air",
            FemCellMeshPartIR::FarAir => "far_air",
        };
        *by_marker
            .entry(mk.to_string())
            .or_default()
            .entry("prism6".to_string())
            .or_insert(0) += 1;
        *by_part
            .entry(part_str.to_string())
            .or_default()
            .entry("prism6".to_string())
            .or_insert(0) += 1;
        let cn = mesh.cells.item_nodes(ci).unwrap();
        let pts: Vec<[f64; 3]> = cn.iter().map(|&n| mesh.nodes[n as usize]).collect();
        let (dets, sc, vol) = prism6_jacobian_and_volume(&pts);
        all_dets.extend(dets);
        all_scaled.extend(sc);
        *per_marker_vols.entry(mk).or_insert(0.0) += vol;
        per_marker_elems
            .entry(mk)
            .or_default()
            .push(mesh.cells.global_ordinals[ci]);
        let nset = per_marker_nodes.entry(mk).or_default();
        for &nid in cn {
            nset.insert(nid);
        }
    }
    let jmin = all_dets.into_iter().min_by(f64::total_cmp).unwrap();
    let sjmin = all_scaled.iter().copied().min_by(f64::total_cmp).unwrap();
    let sjp05 = percentile_05(all_scaled);
    let mut facets_summary: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    for idx in 0..facet_count {
        let role_str = match mesh.facets.roles[idx] {
            FemFacetRoleIR::Exterior => "exterior",
            FemFacetRoleIR::MaterialInterface => "material_interface",
            FemFacetRoleIR::PeriodicSeam => "periodic_seam",
        };
        let ft_str = match mesh.facets.types[idx] {
            FemFacetTypeIR::Tri3 => "tri3",
            FemFacetTypeIR::Quad4 => "quad4",
        };
        let key = format!("{role_str}:{}", mesh.boundary_markers[idx]);
        *facets_summary
            .entry(key)
            .or_default()
            .entry(ft_str.to_string())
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
        pairing_kind: "matched_facet_pair".to_string(),
        facet_count: gamma_pairs.len() as u64,
        area_m2: area_tot,
        max_in_plane_offset_m: 0.0,
        facet_pairs: gamma_pairs,
        single_sided_facets: Vec::new(),
        interface_topology_digest: String::new(),
    };
    gamma_mgo.interface_topology_digest = mixed_v3_interface_marker_digest(&gamma_mgo).unwrap();

    let v_rl = per_marker_vols[&1];
    let v_bar = per_marker_vols[&0];
    let v_fl = per_marker_vols[&2];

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
                cell_family_counts: BTreeMap::from([("prism6".to_string(), (3 * n_sec) as u64)]),
                node_count: per_marker_nodes[&1].len() as u64,
                element_count: per_marker_elems[&1].len() as u64,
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
                geometry_kind: "cylinder".to_string(),
                frustum_radii_m: Some([r_outer, r_outer]),
                material_basis: "element_dg0".to_string(),
                cell_family_counts: BTreeMap::from([("prism6".to_string(), (3 * n_sec) as u64)]),
                node_count: per_marker_nodes[&2].len() as u64,
                element_count: per_marker_elems[&2].len() as u64,
                volume_m3: v_fl,
                node_order_digest: nod_fl.clone(),
                element_order_digest: eod_fl.clone(),
                exact_sweep: Some(ExactSweepEvidenceV3IR {
                    sweep_direction_requested: "z".to_string(),
                    sweep_direction_resolved: "z".to_string(),
                    requested_layer_count: 1,
                    realized_layer_count: 1,
                    magnetic_plane_coordinates_m: vec![l1 + t_b, l1 + t_b + l2],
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
            thickness_m: t_b,
            z_bounds_m: [l1, l1 + t_b],
            prism_element_count: (nz_barrier * 3 * n_sec) as u64,
            volume_m3: v_bar,
            interface_marker_name: "Gamma_MgO".to_string(),
        }],
        body_separation_pairs: vec![BodyPairContactV3IR {
            body_a: "fl".to_string(),
            body_b: "rl".to_string(),
            contact_state: "spacer_coupled".to_string(),
            min_gap_m: t_b,
            shared_node_count: 0,
            spacer_id: Some("mgo_spacer".to_string()),
            interface_marker_name: Some("Gamma_MgO".to_string()),
        }],
        interface_markers: vec![gamma_mgo],
        body_material_fields: vec![
            make_body_material_field("rl", &nod_rl, &eod_rl, 1, &rl_mat, &topo),
            make_body_material_field("fl", &nod_fl, &eod_fl, 2, &fl_mat, &topo),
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
        interface_marker: 102,
        outer_boundary_marker: 2,
        magnetic_bounds_min_m: [-r_outer, -r_outer, 0.0],
        magnetic_bounds_max_m: [r_outer, r_outer, l1 + t_b + l2],
        airbox_bounds_min_m: [-r_outer, -r_outer, 0.0],
        airbox_bounds_max_m: [r_outer, r_outer, l1 + t_b + l2],
        magnetic_bounds_relative_error: 0.0,
        airbox_bounds_relative_error: 0.0,
        jacobian_minima_m3_by_family: BTreeMap::from([("prism6".to_string(), jmin)]),
        quality_metric: MIXED_V3_QUALITY_METRIC.to_string(),
        scaled_jacobian_minima_by_family: BTreeMap::from([("prism6".to_string(), sjmin)]),
        scaled_jacobian_p05_by_family: BTreeMap::from([("prism6".to_string(), sjp05)]),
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
        .expect("d=40nm p-MTJ physical-spacer v3 certificate must validate");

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
    ir
}

#[test]
fn m3_1b_1d_pillar_analytic_and_flux_balance_below_1e10() {
    for nz in [1usize, 2usize] {
        let f = build_2b_column_mesh(nz);
        assert_1d_column_2b_gates(&f);
        eprintln!(
            "[M3.1b Gate (a)] 1D pillar nz_barrier={nz} passed linear + BDR + v_half < 1e-10 and flux_balance < 1e-10"
        );
    }
}

#[test]
fn m3_1b_d40nm_pmtj_cylinder_2b_vs_2a_below_1pct() {
    let dt_s = 5.0e-15;
    let until_s = 3.0e-14; // 6 RK4 steps

    let ir_2a = build_d40nm_pmtj_cylinder_problem(
        TunnelBarrierFormulationIR::BrokenH1Robin,
        1,
        "cpu",
        true,
        dt_s,
        TunnelRefreshModeIR::PerRkStage,
    );
    let ir_2b = build_d40nm_pmtj_cylinder_problem(
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
        1,
        "cpu",
        true,
        dt_s,
        TunnelRefreshModeIR::PerRkStage,
    );

    let p_2b = plan(&ir_2b).expect("2B p-MTJ cylinder must plan");
    assert!(p_2b
        .provenance
        .notes
        .iter()
        .any(|n| n == "mtj:operator:fem_charge_tunnel_volumetric_sigma.v1"));
    assert!(p_2b
        .provenance
        .notes
        .iter()
        .any(|n| n == "mtj:formula:mtj_tier2_fiorentini_volumetric_sigma.v1"));
    plan(&ir_2a).expect("2A p-MTJ cylinder on matched_facet_pair must plan");

    let dir_2a = TempDirGuard::new("d40-2a");
    let dir_2b = TempDirGuard::new("d40-2b");

    let res_2a = run_problem(&ir_2a, until_s, dir_2a.path()).expect("2A p-MTJ run must succeed");
    let res_2b = run_problem(&ir_2b, until_s, dir_2b.path()).expect("2B p-MTJ run must succeed");
    assert_eq!(res_2a.status, RunStatus::Completed);
    assert_eq!(res_2b.status, RunStatus::Completed);

    let s2a = res_2a.steps.last().unwrap();
    let s2b = res_2b.steps.last().unwrap();
    let e2a = s2a.mtj_electrical.as_ref().expect("2A mtj_electrical");
    let e2b = s2b.mtj_electrical.as_ref().expect("2B mtj_electrical");

    let ef2a: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir_2a.path().join("mtj/electrical_final.v1.json")).unwrap(),
    )
    .unwrap();
    let ef2b: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(dir_2b.path().join("mtj/electrical_final.v1.json")).unwrap(),
    )
    .unwrap();

    assert_scalar_close(
        "d40nm_2b_vs_2a_mtj_current_a",
        e2b.mtj_current_a,
        e2a.mtj_current_a,
        1.0e-2,
        1.0e-12,
    );
    assert_scalar_close(
        "d40nm_2b_vs_2a_mtj_resistance_ohm",
        e2b.mtj_resistance_ohm,
        e2a.mtj_resistance_ohm,
        1.0e-2,
        1.0e-12,
    );
    assert_scalar_close(
        "d40nm_2b_vs_2a_mtj_voltage_v",
        e2b.mtj_voltage_v,
        e2a.mtj_voltage_v,
        1.0e-2,
        1.0e-12,
    );
    assert_scalar_close(
        "d40nm_2b_vs_2a_max_barrier_v",
        ef2b["max_barrier_voltage_v"].as_f64().unwrap(),
        ef2a["max_barrier_voltage_v"].as_f64().unwrap(),
        1.0e-2,
        1.0e-12,
    );

    let avg_m = |nodes: &[[f64; 3]]| -> [f64; 3] {
        let mut s = [0.0; 3];
        for v in nodes {
            s[0] += v[0];
            s[1] += v[1];
            s[2] += v[2];
        }
        let n = nodes.len() as f64;
        [s[0] / n, s[1] / n, s[2] / n]
    };
    let m_avg_2a = avg_m(&res_2a.final_magnetization);
    let m_avg_2b = avg_m(&res_2b.final_magnetization);
    for c in 0..3 {
        assert!(
            (m_avg_2b[c] - m_avg_2a[c]).abs() < 1.0e-2,
            "d=40nm p-MTJ avg_m[{c}] 2B={:.6e} vs 2A={:.6e}",
            m_avg_2b[c],
            m_avg_2a[c]
        );
    }

    let i_rel = ((e2b.mtj_current_a - e2a.mtj_current_a) / e2a.mtj_current_a).abs();
    let r_rel = ((e2b.mtj_resistance_ohm - e2a.mtj_resistance_ohm) / e2a.mtj_resistance_ohm).abs();
    let v_rel = ((e2b.mtj_voltage_v - e2a.mtj_voltage_v) / e2a.mtj_voltage_v).abs();
    eprintln!(
        "[M3.1b Gate (b)] d=40nm p-MTJ 2B vs 2A: I_rel={i_rel:.3e}, R_rel={r_rel:.3e}, V_rel={v_rel:.3e}"
    );
}

#[cfg(feature = "fem-gpu")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Gpu2BParitySummary {
    tag: String,
    final_magnetization: Vec<[f64; 3]>,
    mtj_resistance_ohm: f64,
    mtj_voltage_v: f64,
    mtj_current_a: f64,
    max_barrier_voltage_v: f64,
}

#[cfg(feature = "fem-gpu")]
fn assert_strict_fem_gpu_provenance_json(label: &str, prov: &serde_json::Value) {
    assert_eq!(
        prov["execution_engine"], "fem_native_gpu",
        "{label}: expected execution_engine == fem_native_gpu, got {prov}"
    );
    let receipt = &prov["fem_gpu_execution_receipt"];
    assert!(receipt.is_object(), "{label}: missing fem_gpu_execution_receipt");
    assert_eq!(receipt["resolved"], "device_resident", "{label}: receipt={receipt}");
    assert_eq!(receipt["executed"], "cuda_fem", "{label}: receipt={receipt}");
    assert_eq!(receipt["fallback_count"], 0, "{label}: receipt={receipt}");
    assert_eq!(receipt["executed_host_operator_mask"], 0, "{label}: receipt={receipt}");
    assert_eq!(receipt["hot_loop_compute_h2d_bytes"], 0, "{label}: receipt={receipt}");
    assert_eq!(receipt["hot_loop_compute_d2h_bytes"], 0, "{label}: receipt={receipt}");
    assert_eq!(receipt["hot_loop_compute_host_sync_count"], 0, "{label}: receipt={receipt}");
    assert!(
        receipt["accepted_step_count"]
            .as_u64()
            .is_some_and(|n| n > 0),
        "{label}: expected accepted_step_count > 0"
    );
}

#[cfg(feature = "fem-gpu")]
#[test]
fn m3_1b_fem_cpu_vs_gpu_2b_parity_and_strict_provenance() {
    let dt_s = 5.0e-15;
    let until_s = 2.0e-14; // 4 RK4 steps
    let cases = [
        ("nz1-nl-bdr-per-rk", 1usize, true, TunnelRefreshModeIR::PerRkStage),
        (
            "nz2-lin-unit-scale",
            2usize,
            false,
            TunnelRefreshModeIR::UnitBiasLinearScaling,
        ),
    ];

    const PHASE_ENV: &str = "FULLMAG_M31B_2B_PHASE";
    const ROOT_ENV: &str = "FULLMAG_M31B_2B_ROOT";
    match std::env::var(PHASE_ENV).ok().as_deref() {
        Some("cpu") => {
            if !is_native_fem_cpu_available() {
                assert!(
                    std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_none(),
                    "FEM CPU backend unavailable"
                );
                return;
            }
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            let mut out = Vec::new();
            for (tag, nz, with_bdr, refresh) in cases {
                let ir = build_d40nm_pmtj_cylinder_problem(
                    TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
                    nz,
                    "cpu",
                    with_bdr,
                    dt_s,
                    refresh,
                );
                let planned = plan(&ir).expect("CPU 2B plan must succeed");
                assert!(planned
                    .provenance
                    .notes
                    .iter()
                    .any(|n| n == "mtj:operator:fem_charge_tunnel_volumetric_sigma.v1"));
                let d_cpu = root.join(format!("{tag}-cpu"));
                fs::create_dir_all(&d_cpu).unwrap();
                let res = run_problem(&ir, until_s, &d_cpu).expect("CPU 2B run must succeed");
                assert_eq!(res.status, RunStatus::Completed);
                let ec = res.steps.last().unwrap().mtj_electrical.as_ref().unwrap();
                let ef: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(d_cpu.join("mtj/electrical_final.v1.json")).unwrap(),
                )
                .unwrap();
                out.push(Gpu2BParitySummary {
                    tag: tag.to_string(),
                    final_magnetization: res.final_magnetization,
                    mtj_resistance_ohm: ec.mtj_resistance_ohm,
                    mtj_voltage_v: ec.mtj_voltage_v,
                    mtj_current_a: ec.mtj_current_a,
                    max_barrier_voltage_v: ef["max_barrier_voltage_v"].as_f64().unwrap(),
                });
            }
            fs::write(
                root.join("cpu_summaries.json"),
                serde_json::to_string(&out).unwrap(),
            )
            .unwrap();
        }
        Some("gpu") => {
            if !is_native_fem_gpu_available() {
                assert!(
                    std::env::var_os("FULLMAG_REQUIRE_CUDA_TESTS").is_none(),
                    "FEM GPU backend unavailable"
                );
                return;
            }
            let root = PathBuf::from(std::env::var(ROOT_ENV).unwrap());
            let cpu_sums: Vec<Gpu2BParitySummary> = serde_json::from_str(
                &fs::read_to_string(root.join("cpu_summaries.json")).unwrap(),
            )
            .unwrap();
            for ((tag, nz, with_bdr, refresh), sc) in cases.iter().zip(cpu_sums.iter()) {
                assert_eq!(sc.tag, *tag);
                let ir = build_d40nm_pmtj_cylinder_problem(
                    TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
                    *nz,
                    "cuda",
                    *with_bdr,
                    dt_s,
                    refresh.clone(),
                );
                let planned = plan(&ir).expect("GPU 2B plan must succeed");
                assert!(planned
                    .provenance
                    .notes
                    .iter()
                    .any(|n| n == "mtj:operator:fem_charge_tunnel_volumetric_sigma.v1"));
                assert!(planned
                    .provenance
                    .notes
                    .iter()
                    .any(|n| n == "mtj:formula:mtj_tier2_fiorentini_volumetric_sigma.v1"));
                let BackendPlanIR::Fem(ref fem_plan) = planned.backend_plan else {
                    panic!("expected FEM plan");
                };
                let tr = fem_plan
                    .mtj_interfaces
                    .as_ref()
                    .unwrap()
                    .tunnel_transport
                    .as_ref()
                    .unwrap();
                assert_eq!(tr.engine, "fem_charge_tunnel_volumetric_cudss_cuda_v1");

                let d_gpu = root.join(format!("{tag}-gpu"));
                fs::create_dir_all(&d_gpu).unwrap();
                let res = run_problem(&ir, until_s, &d_gpu).expect("GPU 2B run must succeed");
                assert_eq!(res.status, RunStatus::Completed);
                assert_mag_close(
                    &format!("{tag} m_final"),
                    &res.final_magnetization,
                    &sc.final_magnetization,
                    1.0e-7,
                );
                let eg = res.steps.last().unwrap().mtj_electrical.as_ref().unwrap();
                let ef: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(d_gpu.join("mtj/electrical_final.v1.json")).unwrap(),
                )
                .unwrap();
                assert_scalar_close(
                    &format!("{tag} mtj_current_a"),
                    eg.mtj_current_a,
                    sc.mtj_current_a,
                    1.0e-7,
                    1.0e-12,
                );
                assert_scalar_close(
                    &format!("{tag} mtj_resistance_ohm"),
                    eg.mtj_resistance_ohm,
                    sc.mtj_resistance_ohm,
                    1.0e-7,
                    1.0e-12,
                );
                assert_scalar_close(
                    &format!("{tag} mtj_voltage_v"),
                    eg.mtj_voltage_v,
                    sc.mtj_voltage_v,
                    1.0e-7,
                    1.0e-12,
                );
                assert_scalar_close(
                    &format!("{tag} max_barrier_voltage_v"),
                    ef["max_barrier_voltage_v"].as_f64().unwrap(),
                    sc.max_barrier_voltage_v,
                    1.0e-7,
                    1.0e-12,
                );

                let meta: serde_json::Value = serde_json::from_str(
                    &fs::read_to_string(d_gpu.join("metadata.json")).unwrap(),
                )
                .unwrap();
                assert_strict_fem_gpu_provenance_json(tag, &meta["execution_provenance"]);
                eprintln!("[M3.1b Gate (c)] {tag} FEM CPU vs GPU 2B parity < 1e-7 & strict GPU provenance passed");
            }
        }
        other => {
            if let Some(unexpected) = other {
                panic!("unexpected {PHASE_ENV}={unexpected}");
            }
            let _guard = FEM_GPU_TEST_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let root = TempDirGuard::new("cpu-gpu-2b");
            let exe = std::env::current_exe().unwrap();
            let test_name = "m3_1b_fem_cpu_vs_gpu_2b_parity_and_strict_provenance";
            for phase in ["cpu", "gpu"] {
                let output = std::process::Command::new(&exe)
                    .args(["--exact", test_name, "--nocapture"])
                    .env(PHASE_ENV, phase)
                    .env(ROOT_ENV, root.path())
                    .output()
                    .unwrap_or_else(|e| panic!("spawn {phase} child: {e}"));
                if !output.stderr.is_empty() {
                    eprint!("{}", String::from_utf8_lossy(&output.stderr));
                }
                assert!(
                    output.status.success(),
                    "isolated {phase} child failed: {}",
                    String::from_utf8_lossy(&output.stdout)
                );
            }
        }
    }
}

#[test]
fn m3_1b_fail_closed_fdm_and_invalid_topology() {
    // 1. Missing barrier_thickness_m on FEM 2B must fail closed.
    let mut no_thick = build_d40nm_pmtj_cylinder_problem(
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
        1,
        "cpu",
        false,
        5.0e-15,
        TunnelRefreshModeIR::PerRkStage,
    );
    no_thick.tunnel_barriers[0].barrier_thickness_m = None;
    let err_no_thick = plan(&no_thick).expect_err("2B missing thickness must fail closed");
    assert!(
        err_no_thick
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS)),
        "expected {ERR_MTJ_VOLUMETRIC_SIGMA_MISSING_THICKNESS}, got {:?}",
        err_no_thick.reasons
    );

    // 2. Thickness mismatch with SpacerRegionV3IR must fail closed.
    let mut bad_thick = build_d40nm_pmtj_cylinder_problem(
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
        1,
        "cpu",
        false,
        5.0e-15,
        TunnelRefreshModeIR::PerRkStage,
    );
    bad_thick.tunnel_barriers[0].barrier_thickness_m = Some(2.5e-9);
    let err_bad_thick = plan(&bad_thick).expect_err("2B thickness mismatch must fail closed");
    assert!(
        err_bad_thick
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)),
        "expected {ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}, got {:?}",
        err_bad_thick.reasons
    );

    // 3. metallic_ohmic spacer kind (or split_coincident_pair without tunnel_barrier spacer) must fail closed for 2B.
    let mut non_tunnel_spacer = build_d40nm_pmtj_cylinder_problem(
        TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
        1,
        "cpu",
        false,
        5.0e-15,
        TunnelRefreshModeIR::PerRkStage,
    );
    if let Some(ref mut assets) = non_tunnel_spacer.geometry_assets {
        if let Some(ref mut dom) = assets.fem_domain_mesh_asset {
            if let Some(ref mut report) = dom.build_report {
                if let Some(ref mut cert) = report.mixed_layer_topology_certificate_v3 {
                    cert.spacer_regions[0].spacer_kind = "metallic_ohmic".to_string();
                    cert.certificate_digest = mixed_v3_certificate_digest(cert).unwrap();
                }
            }
        }
    }
    let err_spacer_kind = plan(&non_tunnel_spacer)
        .expect_err("2B on metallic_ohmic spacer without tunnel_barrier kind must fail closed");
    assert!(
        err_spacer_kind
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED)),
        "expected {ERR_MTJ_MIXED_CERTIFICATE_V3_REQUIRED}, got {:?}",
        err_spacer_kind.reasons
    );

    // 4. Multilayer FDM must reject VolumetricEffectiveSigma fail-closed.
    let mut fdm_ir = ProblemIR::bootstrap_example();
    fdm_ir.mtj_schema_version = Some("1.0.0".to_string());
    fdm_ir.backend_policy.requested_backend = BackendTarget::Fdm;
    fdm_ir.regions = vec![
        RegionIR {
            name: "rl_reg".to_string(),
            geometry: "rl".to_string(),
        },
        RegionIR {
            name: "fl_reg".to_string(),
            geometry: "fl".to_string(),
        },
    ];
    fdm_ir.geometry = GeometryIR {
        entries: vec![
            GeometryEntryIR::Translate {
                name: "rl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "rl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, 4.0e-9],
                }),
                by: [0.0, 0.0, 2.0e-9],
            },
            GeometryEntryIR::Translate {
                name: "fl".to_string(),
                base: Box::new(GeometryEntryIR::Box {
                    name: "fl_box".to_string(),
                    size: [20.0e-9, 20.0e-9, 2.0e-9],
                }),
                by: [0.0, 0.0, 6.0e-9],
            },
        ],
    };
    let mat = MaterialIR {
        name: "CoFeB".to_string(),
        saturation_magnetisation: 1.0e6,
        exchange_stiffness: 1.5e-11,
        damping: 0.03,
        ..Default::default()
    };
    fdm_ir.materials = vec![mat];
    fdm_ir.magnets = vec![
        MagnetIR {
            name: "rl".to_string(),
            object_id: Some("rl".to_string()),
            region: "rl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [0.0, 0.0, 1.0],
            }),
            absorbing_boundary: None,
        },
        MagnetIR {
            name: "fl".to_string(),
            object_id: Some("fl".to_string()),
            region: "fl_reg".to_string(),
            material: "CoFeB".to_string(),
            initial_magnetization: Some(InitialMagnetizationIR::Uniform {
                value: [1.0, 0.0, 0.0],
            }),
            absorbing_boundary: None,
        },
    ];
    fdm_ir.backend_policy.discretization_hints = Some(DiscretizationHintsIR {
        fdm: Some(
            serde_json::from_value(serde_json::json!({
                "mode": "multilayer",
                "axis": "z",
                "per_magnet": {
                    "rl": { "cell": [10.0e-9, 10.0e-9, 4.0e-9] },
                    "fl": { "cell": [10.0e-9, 10.0e-9, 2.0e-9] }
                }
            }))
            .expect("valid FdmHintsIR"),
        ),
        fem: None,
        hybrid: None,
    });
    fdm_ir.tunnel_barriers = vec![TunnelBarrierInterfaceIR {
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
        breakdown_policy: TunnelBreakdownPolicyIR::AbortStage,
        refresh_mode: TunnelRefreshModeIR::PerRkStage,
        refresh_epsilon_m: None,
        barrier_formulation: TunnelBarrierFormulationIR::VolumetricEffectiveSigma,
        barrier_thickness_m: Some(1.0e-9),
        reaction_on_reference: true,
        enabled: true,
    }];
    let err_fdm = plan(&fdm_ir).expect_err("Multilayer FDM must reject VolumetricEffectiveSigma");
    assert!(
        err_fdm
            .reasons
            .iter()
            .any(|r| r.contains(ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE)),
        "expected {ERR_MTJ_TUNNEL_BARRIER_UNSUPPORTED_LANE}, got {:?}",
        err_fdm.reasons
    );
}
