use std::f64::consts::PI;

use fullmag_engine::circuit::{
    ExternalCircuitDae, MtjCircuitConfig, MtjCircuitTopology, MtjDcSourceKind,
};
use fullmag_engine::multilayer_mtj::{
    accumulate_multilayer_mtj_fields_and_energies, MtjLayerView,
};
use fullmag_engine::multilayer_mtj_oersted::{
    analytic_flat_strip_field_line_transfer_y, biot_savart_prism_kernel_m,
    biot_savart_semi_infinite_lead_kernel_m, MtjOerstedLayerSpec, MtjOerstedLeadClosure,
    MultilayerMtjOerstedRuntime,
};
use fullmag_engine::multilayer_mtj_transport::{
    apply_single_gilbert_conversion, evaluate_interface_cpp_stt_gilbert_sources,
    MtjBreakdownPolicy, MtjChargeLayerConfig, MtjTransportStackConfig, MtjTunnelBarrierConfig,
    MtjTunnelRefreshMode, MultilayerMtjTransportSolver,
};
use fullmag_engine::{DEFAULT_GYROMAGNETIC_RATIO, MU0};
use fullmag_ir::ResolvedFdmInterlayerCouplingIR;

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / n, v[1] / n, v[2] / n]
}

fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn build_four_layer_vpw34_stack(
    nx: usize,
    ny: usize,
    active_mask_2d: Option<Vec<bool>>,
    barrier_override: impl FnOnce(&mut MtjTunnelBarrierConfig),
) -> (MtjTransportStackConfig, f64) {
    let dx = 10.0e-9_f64;
    let dy = 10.0e-9_f64;
    let area = dx * dy;
    let dz_rl = 2.0e-9_f64;
    let dz_fl_bot = 2.0e-9_f64;
    let dz_ta = 0.21e-9_f64;
    let dz_fl_top_cell = 20.0e-9_f64;
    let nz_fl_top = 4usize;

    let mask_nz = |nz: usize| -> Option<Vec<bool>> {
        active_mask_2d.as_ref().map(|m2d| {
            let mut out = Vec::with_capacity(m2d.len() * nz);
            for _ in 0..nz {
                out.extend_from_slice(m2d);
            }
            out
        })
    };

    let n_xy = nx * ny;
    let all_cells: Vec<u32> = (0..n_xy as u32).collect();
    let top_cells: Vec<u32> = ((nz_fl_top - 1) * n_xy..nz_fl_top * n_xy)
        .map(|i| i as u32)
        .collect();

    let layers = vec![
        // Layer 0: Reference layer (CoFeB, 2.0 nm, mag layer 0)
        MtjChargeLayerConfig {
            magnetic_layer_index: Some(0),
            grid: [nx, ny, 1],
            cell_size: [dx, dy, dz_rl],
            origin: [0.0, 0.0, 0.0],
            sigma_scalar_spm: 6.0e5,
            sigma_cell_spm: None,
            active_mask: mask_nz(1),
        },
        // Layer 1: Free layer interface sublayer (CoFeB, 2.0 nm, mag layer 1)
        MtjChargeLayerConfig {
            magnetic_layer_index: Some(1),
            grid: [nx, ny, 1],
            cell_size: [dx, dy, dz_fl_bot],
            origin: [0.0, 0.0, dz_rl + 1.0e-9],
            sigma_scalar_spm: 6.0e5,
            sigma_cell_spm: None,
            active_mask: mask_nz(1),
        },
        // Layer 2: Non-magnetic 0.21 nm Ta bridge spacer
        MtjChargeLayerConfig {
            magnetic_layer_index: None,
            grid: [nx, ny, 1],
            cell_size: [dx, dy, dz_ta],
            origin: [0.0, 0.0, dz_rl + 1.0e-9 + dz_fl_bot],
            sigma_scalar_spm: 5.0e5,
            sigma_cell_spm: None,
            active_mask: mask_nz(1),
        },
        // Layer 3: Bulk CoFeSiB free layer (80 nm = 4 x 20 nm, mag layer 2)
        MtjChargeLayerConfig {
            magnetic_layer_index: Some(2),
            grid: [nx, ny, nz_fl_top],
            cell_size: [dx, dy, dz_fl_top_cell],
            origin: [0.0, 0.0, dz_rl + 1.0e-9 + dz_fl_bot + dz_ta],
            sigma_scalar_spm: 7.7e5,
            sigma_cell_spm: None,
            active_mask: mask_nz(nz_fl_top),
        },
    ];

    let ra_p = 5.0e-12_f64;
    let tmr_0 = 1.5_f64;
    let g_p = 1.0 / ra_p;
    let g_ap = g_p / (1.0 + tmr_0);

    let mut barrier = MtjTunnelBarrierConfig {
        id: "mgo_barrier".to_string(),
        lower_charge_layer_index: 0,
        upper_charge_layer_index: 1,
        lower_mag_layer_index: 0,
        upper_mag_layer_index: 1,
        lower_cell_ids: all_cells.clone(),
        upper_cell_ids: all_cells.clone(),
        face_areas_m2: vec![area; n_xy],
        g_p_s_per_m2: g_p,
        g_ap_s_per_m2: g_ap,
        v_half_v: None,
        bdr_c1_p_per_v: 0.0,
        bdr_c2_p_per_v2: 0.0,
        bdr_c1_ap_per_v: 0.0,
        bdr_c2_ap_per_v2: 0.0,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.0,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        reaction_on_reference: true,
        enable_stt: true,
        v_breakdown_v: 1.2,
        breakdown_policy: MtjBreakdownPolicy::AbortStage,
        refresh_mode: MtjTunnelRefreshMode::PerRkStage,
        stack_normal_unit: [0.0, 0.0, 1.0],
        barrier_thickness_m: Some(1.0e-9),
    };
    barrier_override(&mut barrier);

    let active_count = active_mask_2d
        .as_ref()
        .map_or(n_xy, |m| m.iter().filter(|&&b| b).count());
    let total_area = (active_count as f64) * area;

    let cfg = MtjTransportStackConfig {
        charge_layers: layers,
        interlayer_contact_resistance_ohm_m2: vec![0.0, 0.0, 0.0],
        barriers: vec![barrier],
        bottom_terminal_layer_index: 0,
        bottom_terminal_cells: all_cells,
        top_terminal_layer_index: 3,
        top_terminal_cells: top_cells,
        cg_rel_tol: 1.0e-12,
        flux_balance_tol: 1.0e-10,
        cg_max_iters: 2000,
        newton_max_iters: 16,
    };
    (cfg, total_area)
}

#[test]
fn var_dz_fvm_matches_exact_1d_series_resistor_across_sub_nm_ta_and_mgo() {
    let (cfg, total_area) = build_four_layer_vpw34_stack(4, 4, None, |_| {});
    let g_p = cfg.barriers[0].g_p_s_per_m2;
    let g_ap = cfg.barriers[0].g_ap_s_per_m2;
    let mut solver = MultilayerMtjTransportSolver::new(cfg).expect("valid 4-layer stack");

    let r_metal_area = 2.0e-9 / 6.0e5 + 2.0e-9 / 6.0e5 + 0.21e-9 / 5.0e5 + 80.0e-9 / 7.7e5;
    let m_rl = vec![[1.0, 0.0, 0.0]; 16];
    let m_fl_top = vec![[1.0, 0.0, 0.0]; 64];

    for (m_fl_vec, cos_theta) in [
        ([1.0, 0.0, 0.0], 1.0_f64),
        ([0.0, 1.0, 0.0], 0.0_f64),
        ([-1.0, 0.0, 0.0], -1.0_f64),
    ] {
        let m_fl = vec![m_fl_vec; 16];
        let views = [
            MtjLayerView {
                magnetization: &m_rl,
                active_mask: None,
                ms_scalar: 1.2e6,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
            },
            MtjLayerView {
                magnetization: &m_fl,
                active_mask: None,
                ms_scalar: 1.2e6,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
            },
            MtjLayerView {
                magnetization: &m_fl_top,
                active_mask: None,
                ms_scalar: 5.5e5,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 20e-9,
            },
        ];
        let v_app = 0.25_f64;
        let out = solver
            .solve_at_voltage(&views, v_app, 0.0)
            .expect("1D uniform stack solve should converge");

        let g_expected = 0.5 * (1.0 + cos_theta) * g_p + 0.5 * (1.0 - cos_theta) * g_ap;
        let r_expected = (r_metal_area + 1.0 / g_expected) / total_area;
        let i_expected = v_app / r_expected;

        assert!(
            (out.i_mtj_a - i_expected).abs() / i_expected <= 1.0e-12,
            "cos={cos_theta}: actual I={}, expected I={}",
            out.i_mtj_a,
            i_expected
        );
        assert!(out.flux_balance_residual <= 1.0e-12);
        let expected_dphi = (v_app / (r_metal_area + 1.0 / g_expected)) / g_expected;
        for &dphi in &out.barrier_delta_phi_v[0] {
            assert!((dphi - expected_dphi).abs() / expected_dphi <= 1.0e-12);
        }
        assert!(
            (out.joule_power_stack_w - v_app * out.i_mtj_a).abs() / (v_app * out.i_mtj_a) <= 1.0e-11
        );
        // z-line Thomas preconditioner solves uniform 1D stack in a single PCG iteration.
        assert!(out.cg_iterations <= 2, "got {} cg iters", out.cg_iterations);
    }
}

#[test]
fn lateral_vortex_current_crowding_conserves_flux_and_reduces_div_j() {
    let nx = 12usize;
    let ny = 12usize;
    let cx = 5.5_f64;
    let cy = 5.5_f64;
    let r_cells = 5.5_f64;
    let mut mask_2d = vec![false; nx * ny];
    let mut m_fl = vec![[0.0; 3]; nx * ny];
    for iy in 0..ny {
        for ix in 0..nx {
            let dx = ix as f64 - cx;
            let dy = iy as f64 - cy;
            let r = (dx * dx + dy * dy).sqrt();
            let idx = ix + nx * iy;
            if r <= r_cells {
                mask_2d[idx] = true;
                let mz = (-r * r / 2.0).exp();
                let m_in = (1.0 - mz * mz).max(0.0).sqrt();
                let (ux, uy) = if r > 1.0e-9 {
                    (-dy / r, dx / r)
                } else {
                    (0.0, 0.0)
                };
                m_fl[idx] = normalize3([m_in * ux, m_in * uy, mz]);
            }
        }
    }
    // Lower metallic conductivity to accentuate lateral vortex current crowding.
    let (mut cfg, _) = build_four_layer_vpw34_stack(nx, ny, Some(mask_2d.clone()), |_| {});
    cfg.charge_layers[3].sigma_scalar_spm = 1.0e4;
    let mut solver = MultilayerMtjTransportSolver::new(cfg).expect("vortex stack valid");

    let m_rl: Vec<[f64; 3]> = mask_2d
        .iter()
        .map(|&a| if a { [1.0, 0.0, 0.0] } else { [0.0; 3] })
        .collect();
    let mut m_fl_top = Vec::with_capacity(4 * nx * ny);
    for _ in 0..4 {
        m_fl_top.extend_from_slice(&m_fl);
    }
    let mask_top: Vec<bool> = (0..4).flat_map(|_| mask_2d.iter().copied()).collect();
    let views = [
        MtjLayerView {
            magnetization: &m_rl,
            active_mask: Some(&mask_2d),
            ms_scalar: 1.2e6,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
        },
        MtjLayerView {
            magnetization: &m_fl,
            active_mask: Some(&mask_2d),
            ms_scalar: 1.2e6,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
        },
        MtjLayerView {
            magnetization: &m_fl_top,
            active_mask: Some(&mask_top),
            ms_scalar: 5.5e5,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 20e-9,
        },
    ];

    let out = solver
        .solve_at_voltage(&views, 0.30, 0.0)
        .expect("vortex crowding FVM solve should converge");
    assert!(out.flux_balance_residual <= 1.0e-10);

    let max_lateral_j = out.j_c_a_per_m2[3]
        .iter()
        .map(|j| j[0].abs().max(j[1].abs()))
        .fold(0.0_f64, f64::max);
    assert!(
        max_lateral_j > 1.0e6,
        "expected significant lateral crowding current J_xy, got {max_lateral_j:.3e}"
    );
    let max_j = out.j_c_a_per_m2[0]
        .iter()
        .flatten()
        .map(|v| v.abs())
        .fold(0.0_f64, f64::max);
    assert!(
        out.max_abs_div_j_a_per_m3 <= 1.0e-8 * (max_j / 0.21e-9),
        "discrete divergence too large: {:.3e}",
        out.max_abs_div_j_a_per_m3
    );
}

#[test]
fn bdr_chord_conductance_matches_integral_of_g_diff_and_guards_monotonicity() {
    let (cfg, total_area) = build_four_layer_vpw34_stack(2, 2, None, |b| {
        b.bdr_c1_p_per_v = -0.18;
        b.bdr_c2_p_per_v2 = 0.65;
        b.bdr_c1_ap_per_v = -0.10;
        b.bdr_c2_ap_per_v2 = 0.40;
        b.v_half_v = Some(0.55);
    });
    let b = cfg.barriers[0].clone();

    // Numeric Simpson integration of G_diff(v) over [0, V] MUST equal g_chord(V) * V.
    for cos_theta in [-1.0_f64, -0.3, 0.4, 1.0] {
        for v_end in [-0.45_f64, 0.35, 0.70] {
            let n = 400usize;
            let dv = v_end / (n as f64);
            let mut integral = 0.0_f64;
            for k in 0..=n {
                let vk = (k as f64) * dv;
                let (_, gd) = b.conductance_and_diff(cos_theta, vk).expect("monotone");
                let w = if k == 0 || k == n {
                    1.0
                } else if k % 2 == 1 {
                    4.0
                } else {
                    2.0
                };
                integral += w * gd;
            }
            integral *= dv / 3.0;
            let (g_chord, _) = b.conductance_and_diff(cos_theta, v_end).expect("monotone");
            let j_chord = g_chord * v_end;
            assert!(
                (j_chord - integral).abs() / j_chord.abs().max(1.0) <= 1.0e-10,
                "cos={cos_theta}, V={v_end}: j_chord={j_chord}, integral={integral}"
            );
        }
    }

    // Monotonicity guard must reject negative differential conductance.
    let mut bad_b = b.clone();
    bad_b.bdr_c2_p_per_v2 = -10.0;
    let err = bad_b
        .conductance_and_diff(1.0, 0.5)
        .expect_err("non-monotone BDR must fail closed");
    assert!(err.to_string().contains("mtj_barrier_nonmonotone_conductance"));

    // Nonlinear 3D Newton FVM vs finite-difference tangent G_tan = dI_MTJ/dV_junc.
    let mut solver = MultilayerMtjTransportSolver::new(cfg).expect("valid nonlinear stack");
    let m_rl = vec![[1.0, 0.0, 0.0]; 4];
    let m_fl = vec![normalize3([0.6, 0.8, 0.0]); 4];
    let m_fl_top = vec![normalize3([0.6, 0.8, 0.0]); 16];
    let views = [
        MtjLayerView {
            magnetization: &m_rl,
            active_mask: None,
            ms_scalar: 1.2e6,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
        },
        MtjLayerView {
            magnetization: &m_fl,
            active_mask: None,
            ms_scalar: 1.2e6,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
        },
        MtjLayerView {
            magnetization: &m_fl_top,
            active_mask: None,
            ms_scalar: 5.5e5,
            ms_field: None,
            cell_volume_m3: 10e-9 * 10e-9 * 20e-9,
        },
    ];
    let v0 = 0.40_f64;
    let eps = 1.0e-6_f64;
    let out0 = solver.solve_at_voltage(&views, v0, 0.0).expect("v0");
    let out_p = solver.solve_at_voltage(&views, v0 + eps, 0.0).expect("v0+eps");
    let out_m = solver.solve_at_voltage(&views, v0 - eps, 0.0).expect("v0-eps");
    let fd_gtan = (out_p.i_mtj_a - out_m.i_mtj_a) / (2.0 * eps);
    assert!(
        (out0.g_tan_s - fd_gtan).abs() / fd_gtan <= 1.0e-8,
        "g_tan={}, fd_gtan={}",
        out0.g_tan_s,
        fd_gtan
    );
    // Exact 1D series relation check: V0 == I * R_metal + DeltaPhi.
    let r_metal_area = 2.0e-9 / 6.0e5 + 2.0e-9 / 6.0e5 + 0.21e-9 / 5.0e5 + 80.0e-9 / 7.7e5;
    let v_reconstructed = out0.i_mtj_a * (r_metal_area / total_area) + out0.barrier_delta_phi_v[0][0];
    assert!((v_reconstructed - v0).abs() <= 1.0e-12);
}

#[test]
fn refresh_modes_and_breakdown_abort_with_atomic_rollback() {
    // Reject nonlinear + unit_bias_linear_scaling at construction.
    let (bad_cfg, _) = build_four_layer_vpw34_stack(2, 2, None, |b| {
        b.bdr_c2_p_per_v2 = 0.5;
        b.refresh_mode = MtjTunnelRefreshMode::UnitBiasLinearScaling;
    });
    let err = MultilayerMtjTransportSolver::new(bad_cfg)
        .expect_err("nonlinear unit_bias_linear_scaling must fail closed");
    assert!(err
        .to_string()
        .contains("mtj_unit_bias_scaling_nonlinear_forbidden"));

    // Verify MagnetizationThreshold caching & refresh.
    let (cfg_thresh, _) = build_four_layer_vpw34_stack(2, 2, None, |b| {
        b.refresh_mode = MtjTunnelRefreshMode::MagnetizationThreshold { epsilon_m: 1.0e-2 };
        b.v_breakdown_v = 0.80;
        b.breakdown_policy = MtjBreakdownPolicy::AbortStage;
    });
    let mut solver = MultilayerMtjTransportSolver::new(cfg_thresh).expect("valid threshold stack");
    let m_rl = vec![[1.0, 0.0, 0.0]; 4];
    let m_fl = vec![[1.0, 0.0, 0.0]; 4];
    let m_fl_top = vec![[1.0, 0.0, 0.0]; 16];
    fn make_views<'a>(
        m_rl: &'a [[f64; 3]],
        mfl: &'a [[f64; 3]],
        m_fl_top: &'a [[f64; 3]],
    ) -> [MtjLayerView<'a>; 3] {
        [
            MtjLayerView {
                magnetization: m_rl,
                active_mask: None,
                ms_scalar: 1.2e6,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
            },
            MtjLayerView {
                magnetization: mfl,
                active_mask: None,
                ms_scalar: 1.2e6,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 2e-9,
            },
            MtjLayerView {
                magnetization: m_fl_top,
                active_mask: None,
                ms_scalar: 5.5e5,
                ms_field: None,
                cell_volume_m3: 10e-9 * 10e-9 * 20e-9,
            },
        ]
    }

    let views0 = make_views(&m_rl, &m_fl, &m_fl_top);
    let out1 = solver.solve_at_voltage(&views0, 0.2, 0.0).expect("first solve");
    assert!(!out1.reused_cached_factor);
    solver.commit_accepted_magnetization(&views0);

    // Small drift < 1e-2 reuses cached unit-bias factor.
    let m_fl_small = vec![normalize3([1.0, 2.0e-3, 0.0]); 4];
    let views_small = make_views(&m_rl, &m_fl_small, &m_fl_top);
    let out2 = solver
        .solve_at_voltage(&views_small, 0.3, 1.0e-12)
        .expect("cached reuse");
    assert!(out2.reused_cached_factor);

    // Large drift >= 1e-2 triggers fresh solve.
    let m_fl_big = vec![normalize3([0.0, 1.0, 0.0]); 4];
    let views_big = make_views(&m_rl, &m_fl_big, &m_fl_top);
    let out3 = solver
        .solve_at_voltage(&views_big, 0.3, 2.0e-12)
        .expect("fresh solve");
    assert!(!out3.reused_cached_factor);

    // Breakdown abort + atomic rollback on coupled circuit step.
    let ckt_cfg = MtjCircuitConfig {
        id: "dc_v".to_string(),
        topology: MtjCircuitTopology::FourTerminal,
        dc_source_kind: MtjDcSourceKind::Voltage,
        dc_bias_si: 0.2,
        rf_enabled: false,
        z0_ohm: 50.0,
        r_series_ohm: 0.0,
        r_shunt_ohm: None,
        c_pad_f: 20.0e-15,
        l_field_line_h: 0.0,
        bias_tee_c_f: None,
        bias_tee_l_h: None,
        r_load_ohm: None,
        rf_power_dbm: None,
        rf_frequency_hz: 0.0,
        rf_phase_rad: 0.0,
        newton_tol_v: 1.0e-12,
        newton_max_iters: 32,
        lockin_enabled: false,
        lockin_window_start_s: 0.0,
        lockin_window_end_s: None,
        v_dc_baseline_v: 0.0,
    };
    let mut ckt = ExternalCircuitDae::new(ckt_cfg).expect("valid circuit");
    solver
        .commit_coupled_step(&views_big, &mut ckt, 0.0, 0.0, 1.0, 0.0)
        .expect("safe 0.2 V init");
    let state_before = *ckt.accepted_state();
    // Drive 5x multiplier -> 1.0 V > V_bd = 0.80 V -> MUST abort & roll back bit-identically.
    let bd_err = solver
        .commit_coupled_step(&views_big, &mut ckt, 1.0e-12, 1.0e-12, 5.0, 0.0)
        .expect_err("breakdown must abort stage");
    assert!(bd_err.to_string().contains("mtj_barrier_breakdown_exceeded"));
    assert_eq!(*ckt.accepted_state(), state_before);

    // Under WarnAndRecord, exceeding V_bd succeeds and flags triggered == true.
    let (cfg_warn, _) = build_four_layer_vpw34_stack(2, 2, None, |b| {
        b.v_breakdown_v = 0.50;
        b.breakdown_policy = MtjBreakdownPolicy::WarnAndRecord;
    });
    let mut warn_solver = MultilayerMtjTransportSolver::new(cfg_warn).expect("valid warn stack");
    let out_warn = warn_solver
        .solve_at_voltage(&views_big, 0.70, 5.0e-12)
        .expect("warn_and_record must not abort");
    assert!(out_warn.breakdown.triggered);
    assert!(out_warn.breakdown.breakdown_ratio > 1.0);
}

#[test]
fn interface_cpp_stt_conservation_single_gilbert_and_iec_b0_equivalence() {
    let area = 10.0e-9 * 10.0e-9;
    let dz_rl = 2.0e-9_f64;
    let dz_fl = 2.5e-9_f64;
    let v_rl = area * dz_rl;
    let v_fl = area * dz_fl;
    let ms_rl = 1.25e6_f64;
    let ms_fl = 1.10e6_f64;
    let alpha = 0.08_f64;
    let j1_iec = -0.42e-3_f64;

    let m_rl = vec![normalize3([0.8, 0.5, 0.3]), normalize3([-0.3, 0.7, 0.65])];
    let m_fl = vec![normalize3([0.2, -0.9, 0.4]), normalize3([0.6, 0.2, -0.77])];
    let views = [
        MtjLayerView {
            magnetization: &m_rl,
            active_mask: None,
            ms_scalar: ms_rl,
            ms_field: None,
            cell_volume_m3: v_rl,
        },
        MtjLayerView {
            magnetization: &m_fl,
            active_mask: None,
            ms_scalar: ms_fl,
            ms_field: None,
            cell_volume_m3: v_fl,
        },
    ];

    // 1. Exact equivalence: b0 = -J_1 in InterfaceCppSTT == bilinear IEC J_1 in explicit LLG dm/dt!
    let barrier_b0 = MtjTunnelBarrierConfig {
        id: "stt_b0".to_string(),
        lower_charge_layer_index: 0,
        upper_charge_layer_index: 1,
        lower_mag_layer_index: 0,
        upper_mag_layer_index: 1,
        lower_cell_ids: vec![0, 1],
        upper_cell_ids: vec![0, 1],
        face_areas_m2: vec![area, area],
        g_p_s_per_m2: 2.0e11,
        g_ap_s_per_m2: 1.0e11,
        v_half_v: None,
        bdr_c1_p_per_v: 0.0,
        bdr_c2_p_per_v2: 0.0,
        bdr_c1_ap_per_v: 0.0,
        bdr_c2_ap_per_v2: 0.0,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: -j1_iec,
        torkance_fl_b1: 0.0,
        torkance_fl_b2: 0.0,
        reaction_on_reference: true,
        enable_stt: true,
        v_breakdown_v: 1.0,
        breakdown_policy: MtjBreakdownPolicy::AbortStage,
        refresh_mode: MtjTunnelRefreshMode::PerRkStage,
        stack_normal_unit: [0.0, 0.0, 1.0],
        barrier_thickness_m: Some(1.0e-9),
    };
    let t_g = evaluate_interface_cpp_stt_gilbert_sources(
        &[barrier_b0],
        &views,
        &[vec![0.0, 0.0]],
        DEFAULT_GYROMAGNETIC_RATIO,
    );

    let iec = [ResolvedFdmInterlayerCouplingIR {
        local_samples: Vec::new(),
        spacer: None,
        coupling_id: "iec_ref".to_string(),
        lower_layer_index: 0,
        upper_layer_index: 1,
        lower_cell_ids: vec![0, 1],
        upper_cell_ids: vec![0, 1],
        face_areas_m2: vec![area, area],
        j1_j_per_m2: j1_iec,
        j2_j_per_m2: 0.0,
    }];
    let iec_acc = accumulate_multilayer_mtj_fields_and_energies(&views, &iec, &[], &[]);
    let gamma_bar = DEFAULT_GYROMAGNETIC_RATIO / (1.0 + alpha * alpha);

    for (layer_idx, m_layer) in [m_rl.as_slice(), m_fl.as_slice()].into_iter().enumerate() {
        for cell in 0..2 {
            let m = m_layer[cell];
            let h = iec_acc.fields[layer_idx][cell];
            let mxh = cross3(m, h);
            let mxmxh = cross3(m, mxh);
            let dm_dt_iec = [
                -gamma_bar * (mxh[0] + alpha * mxmxh[0]),
                -gamma_bar * (mxh[1] + alpha * mxmxh[1]),
                -gamma_bar * (mxh[2] + alpha * mxmxh[2]),
            ];
            let dm_dt_stt = apply_single_gilbert_conversion(m, t_g[layer_idx][cell], alpha);
            for comp in 0..3 {
                let scale = dm_dt_iec[comp].abs().max(1.0);
                assert!(
                    (dm_dt_stt[comp] - dm_dt_iec[comp]).abs() / scale <= 1.0e-13,
                    "layer={layer_idx} cell={cell} comp={comp}: stt={} iec={}",
                    dm_dt_stt[comp],
                    dm_dt_iec[comp]
                );
            }
        }
    }

    // 2. Field-like angular-momentum conservation: (M_s*V/gamma_e) * (T_G^FL + T_G^RL) == 0.
    let mut barrier_fl_only = MtjTunnelBarrierConfig {
        id: "stt_fl".to_string(),
        lower_charge_layer_index: 0,
        upper_charge_layer_index: 1,
        lower_mag_layer_index: 0,
        upper_mag_layer_index: 1,
        lower_cell_ids: vec![0, 1],
        upper_cell_ids: vec![0, 1],
        face_areas_m2: vec![area, area],
        g_p_s_per_m2: 2.0e11,
        g_ap_s_per_m2: 1.0e11,
        v_half_v: None,
        bdr_c1_p_per_v: 0.0,
        bdr_c2_p_per_v2: 0.0,
        bdr_c1_ap_per_v: 0.0,
        bdr_c2_ap_per_v2: 0.0,
        torkance_dl_a1: 0.0,
        torkance_dl_a2: 0.0,
        torkance_fl_b0: 0.1e-3,
        torkance_fl_b1: 0.2e-3,
        torkance_fl_b2: 0.5e-3,
        reaction_on_reference: true,
        enable_stt: true,
        v_breakdown_v: 1.0,
        breakdown_policy: MtjBreakdownPolicy::AbortStage,
        refresh_mode: MtjTunnelRefreshMode::PerRkStage,
        stack_normal_unit: [0.0, 0.0, 1.0],
        barrier_thickness_m: Some(1.0e-9),
    };
    let t_fl = evaluate_interface_cpp_stt_gilbert_sources(
        &[barrier_fl_only.clone()],
        &views,
        &[vec![0.35, -0.20]],
        DEFAULT_GYROMAGNETIC_RATIO,
    );
    let gamma_e = DEFAULT_GYROMAGNETIC_RATIO / MU0;
    for cell in 0..2 {
        for comp in 0..3 {
            let tau_rl = t_fl[0][cell][comp] * (ms_rl * v_rl / gamma_e);
            let tau_fl = t_fl[1][cell][comp] * (ms_fl * v_fl / gamma_e);
            assert!((tau_rl + tau_fl).abs() <= 1.0e-28);
        }
    }

    // 3. Disabling reaction_on_reference leaves RL Gilbert source identically zero.
    barrier_fl_only.reaction_on_reference = false;
    let t_no_react = evaluate_interface_cpp_stt_gilbert_sources(
        &[barrier_fl_only],
        &views,
        &[vec![0.35, -0.20]],
        DEFAULT_GYROMAGNETIC_RATIO,
    );
    assert_eq!(t_no_react[0], vec![[0.0; 3]; 2]);
}

#[test]
fn multilayer_oersted_semi_infinite_lead_closure_matches_exact_ampere_and_strip_formula() {
    // 1. Exact analytical identity: bot lead + finite prism + top lead == infinite 2D wire prism!
    let dx = 10.0e-9_f64;
    let dy = 10.0e-9_f64;
    let h_slab = 18.0e-9_f64;
    let z_bot = 0.0_f64;
    let z_top = h_slab;
    let z_dst = 6.5e-9_f64;
    let z_mid = 0.5 * (z_bot + z_top);

    for (tx, ty) in [(20.0e-9, 0.0), (30.0e-9, 20.0e-9), (-10.0e-9, 40.0e-9)] {
        let g_slab = biot_savart_prism_kernel_m([tx, ty, z_dst - z_mid], [dx, dy, h_slab]);
        let g_bot =
            biot_savart_semi_infinite_lead_kernel_m(tx, ty, z_dst - z_bot, dx, dy);
        let g_top =
            biot_savart_semi_infinite_lead_kernel_m(tx, ty, z_top - z_dst, dx, dy);
        let g_half_inf = biot_savart_semi_infinite_lead_kernel_m(tx, ty, 0.0, dx, dy);
        let g_inf_x = 2.0 * g_half_inf[0];
        let g_inf_y = 2.0 * g_half_inf[1];
        let sum_x = g_slab[0] + g_bot[0] + g_top[0];
        let sum_y = g_slab[1] + g_bot[1] + g_top[1];
        assert!(
            (sum_x - g_inf_x).abs() <= g_inf_x.abs().max(1.0e-12) * 1.0e-12,
            "x mismatch at ({tx},{ty}): sum={sum_x} inf={g_inf_x}"
        );
        assert!(
            (sum_y - g_inf_y).abs() <= g_inf_y.abs().max(1.0e-12) * 1.0e-12,
            "y mismatch at ({tx},{ty}): sum={sum_y} inf={g_inf_y}"
        );
    }

    // 2. Thin circular nanopillar with uniform J_z + SemiInfiniteVerticalLeads reproduces Ampère's law!
    let nx = 24usize;
    let ny = 24usize;
    let cell_xy = 10.0e-9_f64;
    let cx = 11.5_f64 * cell_xy;
    let cy = 11.5_f64 * cell_xy;
    let radius_m = 10.0 * cell_xy;
    let mut mask = vec![false; nx * ny];
    let mut active_cells = 0usize;
    for iy in 0..ny {
        for ix in 0..nx {
            let x = (ix as f64 + 0.5) * cell_xy - cx;
            let y = (iy as f64 + 0.5) * cell_xy - cy;
            // Small FP tolerance avoids asymmetric IEEE-754 tie-breaking on exact Pythagorean boundary cells (6,8).
            if (x * x + y * y).sqrt() <= radius_m * (1.0 + 1.0e-12) {
                mask[ix + nx * iy] = true;
                active_cells += 1;
            }
        }
    }
    let layer0 = MtjOerstedLayerSpec {
        grid: [nx, ny, 1],
        cell_size: [cell_xy, cell_xy, 4.0e-9],
        origin: [0.0, 0.0, 0.0],
        active_mask: Some(mask.clone()),
    };
    let layer1 = MtjOerstedLayerSpec {
        grid: [nx, ny, 1],
        cell_size: [cell_xy, cell_xy, 16.0e-9],
        origin: [0.0, 0.0, 4.0e-9],
        active_mask: Some(mask.clone()),
    };

    // Include elevated flat-strip field line basis along +y.
    let h_fl_y = analytic_flat_strip_field_line_transfer_y(5.0e-6, 0.75e-6)
        .expect("valid INL field-line strip");
    assert!((h_fl_y - 8.15e4).abs() / 8.15e4 < 1.0e-2);
    assert!((MU0 * h_fl_y * 1.0e-3 - 0.102e-3).abs() / 0.102e-3 < 1.0e-2);

    let basis = vec![vec![[0.0, h_fl_y, 0.0]; nx * ny]; 2];
    let runtime = MultilayerMtjOerstedRuntime::new(
        vec![layer0.clone(), layer1.clone()],
        vec![layer0, layer1],
        MtjOerstedLeadClosure::SemiInfiniteVerticalLeads,
        Some(basis),
    )
    .expect("valid Oersted runtime");

    let i_total = 2.0e-3_f64; // +2 mA along +z
    let area_eff = (active_cells as f64) * cell_xy * cell_xy;
    let r_eff = (area_eff / PI).sqrt();
    let j_z = i_total / area_eff;
    let j_layer: Vec<[f64; 3]> = mask
        .iter()
        .map(|&a| if a { [0.0, 0.0, j_z] } else { [0.0; 3] })
        .collect();
    let h_pillar = runtime
        .compute_pillar_oersted_only(&[j_layer.clone(), j_layer.clone()])
        .expect("pillar Oersted solve");

    // Check interior points along +x (y ~ cy): H_y > 0 (CW from bottom = CCW from +z), H_z == 0.
    for ix in 13..19 {
        let cell = ix + nx * 12;
        let x = (ix as f64 + 0.5) * cell_xy - cx;
        let y = (12.0 + 0.5) * cell_xy - cy;
        let r = (x * x + y * y).sqrt();
        let h = h_pillar[1][cell];
        let h_phi_expected = i_total * r / (2.0 * PI * r_eff * r_eff);
        let h_phi_actual = (-y * h[0] + x * h[1]) / r;
        assert!(
            h_phi_actual > 0.0
                && (h_phi_actual - h_phi_expected).abs() / h_phi_expected < 0.03,
            "ix={ix}: actual={h_phi_actual:.2}, expected={h_phi_expected:.2}"
        );
        assert!(h[2].abs() <= 1.0e-9 * h_phi_expected);
    }

    // Check field-line superposition linearity.
    let i_fl = 5.0e-3_f64;
    let h_tot = runtime
        .compute_oersted_fields(&[j_layer.clone(), j_layer], i_fl)
        .expect("superposed Oersted solve");
    let probe = 12 + nx * 12;
    assert!(((h_tot[1][probe][1] - h_pillar[1][probe][1]) - i_fl * h_fl_y).abs() <= 1.0e-9);
}

#[test]
fn external_circuit_dae_small_signal_ac_impedance_ideal_and_finite_bias_tee() {
    let g_mtj = 1.0 / 200.0_f64; // 200 Ohm intrinsic junction
    let f_rf = 2.0e9_f64;
    let period = 1.0 / f_rf;

    for ideal_tee in [true, false] {
        let cfg = MtjCircuitConfig {
            id: if ideal_tee { "ideal_sr" } else { "finite_sr" }.to_string(),
            topology: MtjCircuitTopology::SeriesRectenna,
            dc_source_kind: MtjDcSourceKind::None,
            dc_bias_si: 0.0,
            rf_enabled: true,
            z0_ohm: 50.0,
            r_series_ohm: 22.0,
            r_shunt_ohm: Some(1200.0),
            c_pad_f: 35.0e-15,
            l_field_line_h: 0.45e-9,
            bias_tee_c_f: if ideal_tee { None } else { Some(1.0e-6) },
            bias_tee_l_h: if ideal_tee { None } else { Some(1.0e-6) },
            r_load_ohm: None,
            rf_power_dbm: Some(-20.0),
            rf_frequency_hz: f_rf,
            rf_phase_rad: 0.0,
            newton_tol_v: 1.0e-12,
            newton_max_iters: 32,
            lockin_enabled: true,
            lockin_window_start_s: 4.0 * period,
            lockin_window_end_s: Some(8.0 * period),
            v_dc_baseline_v: 0.0,
        };
        let (z_eff, _gamma, _p_abs, i_l_phasor, i_mtj_phasor) =
            cfg.small_signal_microwave_metrics(g_mtj);
        let v_node_phasor = i_l_phasor * z_eff;

        let mut dae = ExternalCircuitDae::new(cfg).expect("valid RF circuit");
        let eval_linear = |v: f64| -> fullmag_engine::Result<(f64, f64, f64)> {
            Ok((g_mtj * v, g_mtj, v.abs()))
        };
        dae.initialize_consistent_state(0.0, 1.0, 0.0, eval_linear)
            .expect("init");

        let steps_per_cycle = 100usize;
        let dt = period / (steps_per_cycle as f64);
        let total_steps = 8 * steps_per_cycle;
        let mut max_i_tot_last_cycle = 0.0_f64;
        let mut max_i_mtj_last_cycle = 0.0_f64;

        for step in 1..=total_steps {
            let t = (step as f64) * dt;
            let res = dae
                .commit_accepted_step(t, dt, 1.0, 0.0, eval_linear)
                .expect("step");
            assert!(res.kcl_kvl_residual <= 1.0e-12);
            if step > 6 * steps_per_cycle {
                max_i_tot_last_cycle = max_i_tot_last_cycle.max(res.i_tot_a.abs());
                max_i_mtj_last_cycle = max_i_mtj_last_cycle.max(res.i_mtj_a.abs());
            }
        }

        // Compare steady-state RF peak currents against analytical small-signal phasors (`1030` Eq. 117-118).
        let expected_il = i_l_phasor.norm();
        let expected_imtj = i_mtj_phasor.norm();
        assert!(
            (max_i_tot_last_cycle - expected_il).abs() / expected_il < 5.0e-3,
            "ideal={ideal_tee}: I_L actual={max_i_tot_last_cycle:.6e}, expected={expected_il:.6e}"
        );
        assert!(
            (max_i_mtj_last_cycle - expected_imtj).abs() / expected_imtj < 5.0e-3,
            "ideal={ideal_tee}: I_MTJ actual={max_i_mtj_last_cycle:.6e}, expected={expected_imtj:.6e}"
        );

        // Event-aligned lock-in on linear resistor must show zero DC rectification leakage and
        // recover exact Re/Im components of V_node_phasor.
        let s = dae.accepted_state();
        assert!((s.lockin_weight_s - 4.0 * period).abs() <= 1.0e-15 * period);
        let v_dc_mean = s.lockin_v_dc_acc / s.lockin_weight_s;
        let v_in_phase = 2.0 * s.lockin_in_phase_acc / s.lockin_weight_s;
        let v_quad = 2.0 * s.lockin_quad_acc / s.lockin_weight_s;
        let v_dc_limit = if ideal_tee { 1.0e-10 } else { 1.0e-7 };
        assert!(
            v_dc_mean.abs() < v_dc_limit,
            "ideal={ideal_tee}: unexpected DC leakage {v_dc_mean:.3e} V (limit={v_dc_limit:.1e})"
        );
        // v_node(t) = Re(V * e^{i omega t}) = Re(V)*cos(omega t) - Im(V)*sin(omega t).
        assert!(
            (v_in_phase - v_node_phasor.re).abs() / v_node_phasor.norm() < 5.0e-3,
            "ideal={ideal_tee}: in_phase={v_in_phase:.6e}, expected={:.6e}",
            v_node_phasor.re
        );
        assert!(
            (v_quad - (-v_node_phasor.im)).abs() / v_node_phasor.norm() < 5.0e-3,
            "ideal={ideal_tee}: quad={v_quad:.6e}, expected={:.6e}",
            -v_node_phasor.im
        );
    }
}

#[test]
fn external_circuit_dae_4t_vs_2t_dc_index1_zero_ringing_and_atomic_rollback() {
    let g_mtj = 1.0 / 100.0_f64;
    let eval_lin = |v: f64| -> fullmag_engine::Result<(f64, f64, f64)> {
        Ok((g_mtj * v, g_mtj, v.abs()))
    };

    // 4-terminal Kelvin sense: R_s == 0, I_FL == 0, V_mtj == V_junc.
    let cfg_4t = MtjCircuitConfig {
        id: "dc_4t".to_string(),
        topology: MtjCircuitTopology::FourTerminal,
        dc_source_kind: MtjDcSourceKind::Current,
        dc_bias_si: 1.5e-3,
        rf_enabled: false,
        z0_ohm: 50.0,
        r_series_ohm: 0.0,
        r_shunt_ohm: None,
        c_pad_f: 0.0,
        l_field_line_h: 0.0,
        bias_tee_c_f: None,
        bias_tee_l_h: None,
        r_load_ohm: None,
        rf_power_dbm: None,
        rf_frequency_hz: 0.0,
        rf_phase_rad: 0.0,
        newton_tol_v: 1.0e-12,
        newton_max_iters: 32,
        lockin_enabled: false,
        lockin_window_start_s: 0.0,
        lockin_window_end_s: None,
        v_dc_baseline_v: 0.0,
    };
    let mut dae_4t = ExternalCircuitDae::new(cfg_4t).expect("valid 4T");
    dae_4t
        .initialize_consistent_state(0.0, 0.0, 4.0e-3, eval_lin)
        .expect("init 4T");
    // Discontinuous jump dc_multiplier 0 -> 1 with C_p == 0, L_FL == 0 must have zero ringing!
    for step in 1..=5 {
        let t = (step as f64) * 1.0e-12;
        let res = dae_4t
            .commit_accepted_step(t, 1.0e-12, 1.0, 4.0e-3, eval_lin)
            .expect("step 4T");
        assert!(res.kcl_kvl_residual <= 1.0e-13);
        assert!((res.state.v_mtj_v - 0.15).abs() <= 1.0e-14);
        assert_eq!(res.i_field_line_a, 0.0);
        assert!((res.state.r_mtj_ohm - 100.0).abs() <= 1.0e-12);
    }

    // 2-terminal + independent FL: V_mtj == V_junc + R_s * I_tot, I_FL == I_FL_ext.
    let cfg_2t = MtjCircuitConfig {
        id: "dc_2t_fl".to_string(),
        topology: MtjCircuitTopology::TwoTerminalWithFieldLine,
        dc_source_kind: MtjDcSourceKind::Current,
        dc_bias_si: 1.5e-3,
        rf_enabled: false,
        z0_ohm: 50.0,
        r_series_ohm: 25.0,
        r_shunt_ohm: None,
        c_pad_f: 0.0,
        l_field_line_h: 0.0,
        bias_tee_c_f: None,
        bias_tee_l_h: None,
        r_load_ohm: None,
        rf_power_dbm: None,
        rf_frequency_hz: 0.0,
        rf_phase_rad: 0.0,
        newton_tol_v: 1.0e-12,
        newton_max_iters: 32,
        lockin_enabled: false,
        lockin_window_start_s: 0.0,
        lockin_window_end_s: None,
        v_dc_baseline_v: 0.0,
    };
    let mut dae_2t = ExternalCircuitDae::new(cfg_2t).expect("valid 2T+FL");
    let res_2t = dae_2t
        .initialize_consistent_state(0.0, 1.0, 7.0e-3, eval_lin)
        .expect("init 2T");
    assert!((res_2t.v_junc_v - 0.15).abs() <= 1.0e-14);
    assert!((res_2t.state.v_mtj_v - (0.15 + 25.0 * 1.5e-3)).abs() <= 1.0e-14);
    assert!((res_2t.state.r_mtj_ohm - 125.0).abs() <= 1.0e-12);
    assert!((res_2t.i_field_line_a - 7.0e-3).abs() <= 1.0e-15);

    // Atomic rollback snapshot check + M1.2C MtjCircuitStageSnapshot seam check.
    let snap = dae_2t.capture_snapshot();
    let expected_state = *dae_2t.accepted_state();
    let _ = dae_2t
        .commit_accepted_step(1.0e-12, 1.0e-12, 2.0, 9.0e-3, eval_lin)
        .expect("mutating step");
    assert_ne!(*dae_2t.accepted_state(), expected_state);
    dae_2t.restore_snapshot(snap);
    assert_eq!(*dae_2t.accepted_state(), expected_state);

    let obs_snap = dae_2t.stage_snapshot(80.0, 0.15 * 1.5e-3, 1.2);
    assert!((obs_snap.v_mtj_v - res_2t.state.v_mtj_v).abs() <= 1.0e-15);
    assert!((obs_snap.r_mtj_ohm - 125.0).abs() <= 1.0e-12);
    assert!((obs_snap.r_series_ohm - 25.0).abs() <= 1.0e-15);
    assert!((obs_snap.r_p_ref_ohm - 80.0).abs() <= 1.0e-15);
    assert!(
        (obs_snap.joule_power_w - (0.15 * 1.5e-3 + 25.0 * 1.5e-3 * 1.5e-3)).abs() <= 1.0e-15
    );
}
