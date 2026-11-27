//! Unconditionally stable 3D Implicit Hilber–Hughes–Taylor (`HHT-alpha`,
//! `alpha in [-1/3, 0]`, `beta = (1 - alpha)^2 / 4`, `gamma = 1/2 - alpha`)
//! elastodynamics integrator solved via matrix-free preconditioned Conjugate
//! Gradient (`03` §3.3.B, `0710` §3.3).

use fullmag_ir::FdmMechanicalLayoutIR;

use crate::EngineError;

use super::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, AdeCfsPmlState, PerObjectAblDamping,
    ThermalMechanicalBath,
};
use super::boundary_closure::{
    solve_boundary_ghost_closure, Bdf2SurfaceHistory, GhostClosureConfig,
};
use super::staggered_grid::{
    melcher_rotational_stiffness_3x3, CellMagneticAnisotropy, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{evaluate_total_forces, ForceEvalScratch};

/// Persistent acceleration buffer `a^n` for `HHT-alpha`.
#[derive(Debug, Clone, Default)]
pub struct ImplicitHhtState {
    pub initialized: bool,
    pub ax: Vec<f64>,
    pub ay: Vec<f64>,
    pub az: Vec<f64>,
    pub last_pcg_iters: usize,
    pub last_rel_residual: f64,
}

impl ImplicitHhtState {
    pub fn zeros(n_fx: usize, n_fy: usize, n_fz: usize) -> Self {
        Self {
            initialized: false,
            ax: vec![0.0; n_fx],
            ay: vec![0.0; n_fy],
            az: vec![0.0; n_fz],
            last_pcg_iters: 0,
            last_rel_residual: 0.0,
        }
    }
}

/// Apply the exact homogeneous linear elastic + rotational-stiffness + Kelvin–Voigt action
/// `y = c_k * (K_FDM + K_rot) * p + c_v * C_KV * p` (zero loads, homogeneous Dirichlet, exact Schur ghost elimination!).
#[allow(clippy::too_many_arguments)]
pub fn apply_linear_stiffness_viscous_action(
    grid: &StaggeredVirieuxGrid,
    px: &[f64],
    py: &[f64],
    pz: &[f64],
    c_k: f64,
    c_v: f64,
    m_now: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    scratch: &mut ForceEvalScratch,
    ghost_buf: &mut Vec<f64>,
    yx: &mut [f64],
    yy: &mut [f64],
    yz: &mut [f64],
) -> Result<(), EngineError> {
    scratch.ensure_sizes(grid);
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();

    // Exact linear Schur ghost elimination for homogeneous Dirichlet & zero static loads,
    // including the exact linearized Melcher rotational stiffness K_rot(m) so that
    // K_eff = (K_FDM + K_rot)_elim is strictly symmetric to machine precision!
    let _ = solve_boundary_ghost_closure(
        grid,
        px,
        py,
        pz,
        m_now,
        ani_mech,
        None,
        None,
        None,
        false,
        true,
        GhostClosureConfig {
            linear_homogeneous_only: true,
            ..GhostClosureConfig::default()
        },
        ghost_buf,
    )?;

    grid.compute_edge_kinematics(
        px,
        py,
        pz,
        ghost_buf,
        true,
        &mut scratch.edge_eps,
        &mut scratch.edge_omega,
    );
    grid.compute_cell_strains_and_rotations(
        px,
        py,
        pz,
        &scratch.edge_eps,
        &scratch.edge_omega,
        &mut scratch.cell_e_voigt,
        &mut scratch.cell_omega,
    );

    // Build linearized Melcher rotational stress K_rot(m) * omega(p) if active.
    scratch.cell_mel_sym.fill([0.0; 6]);
    scratch.cell_mel_rot.fill([0.0; 3]);
    if grid.include_lattice_rotation {
        if let (Some(m_arr), Some(ani_arr)) = (m_now, ani_mech) {
            for c in 0..nc {
                let Some(mat) = grid.cell_material(c) else {
                    continue;
                };
                if mat.is_ferromagnet
                    && mat.include_lattice_rotation
                    && ani_arr[c].ms > 0.0
                    && (ani_arr[c].ku1 != 0.0 || ani_arr[c].kc1 != 0.0)
                {
                    let krot = melcher_rotational_stiffness_3x3(m_arr[c], &ani_arr[c]);
                    let w = scratch.cell_omega[c];
                    for r in 0..3 {
                        scratch.cell_mel_rot[c][r] =
                            krot[r][0] * w[0] + krot[r][1] * w[1] + krot[r][2] * w[2];
                    }
                }
            }
        }
    }

    // Compute -K * p via compute_stresses_from_kinematics (with elastic only) + optional viscous C_KV * p.
    // Scale strain by c_k and velocity-strain by c_v so one pass yields -(c_k K + c_v C_KV) p!
    if (c_k - 1.0).abs() > 1.0e-15 {
        for c in 0..nc {
            for a in 0..6 {
                scratch.cell_e_voigt[c][a] *= c_k;
            }
            for a in 0..3 {
                scratch.cell_mel_rot[c][a] *= c_k;
            }
        }
        for fam in 0..3 {
            for v in &mut scratch.edge_eps[fam] {
                *v *= c_k;
            }
        }
    }

    let (cell_edot_opt, edge_edot_opt) = if grid.has_any_viscosity && c_v > 0.0 {
        // Compute unscaled viscous kinematics for p (scaled by c_v)
        let zero_g = vec![0.0_f64; ng];
        grid.compute_edge_kinematics(
            px,
            py,
            pz,
            &zero_g,
            true,
            &mut scratch.edge_edot,
            &mut scratch.edge_odot,
        );
        grid.compute_cell_strains_and_rotations(
            px,
            py,
            pz,
            &scratch.edge_edot,
            &scratch.edge_odot,
            &mut scratch.cell_edot_voigt,
            &mut scratch.cell_odot,
        );
        for c in 0..nc {
            for a in 0..6 {
                scratch.cell_edot_voigt[c][a] *= c_v;
            }
        }
        for fam in 0..3 {
            for v in &mut scratch.edge_edot[fam] {
                *v *= c_v;
            }
        }
        (
            Some(scratch.cell_edot_voigt.as_slice()),
            Some(&scratch.edge_edot),
        )
    } else {
        (None, None)
    };

    grid.compute_stresses_from_kinematics(
        &scratch.cell_e_voigt,
        cell_edot_opt,
        &scratch.edge_eps,
        edge_edot_opt,
        &scratch.cell_mel_sym,
        &scratch.cell_mel_rot,
        None,
        false,
        &mut scratch.cell_sigma_norm,
        &mut scratch.edge_sigma_sym,
        &mut scratch.edge_sigma_rot,
    );
    grid.assemble_forces_from_stresses(
        &scratch.cell_sigma_norm,
        &scratch.edge_sigma_sym,
        &scratch.edge_sigma_rot,
        false,
        yx,
        yy,
        yz,
    );
    // assemble_forces returns F = -(c_k K + c_v C_KV) p => negate to obtain +(c_k K + c_v C_KV) p!
    for v in yx.iter_mut() {
        *v = -*v;
    }
    for v in yy.iter_mut() {
        *v = -*v;
    }
    for v in yz.iter_mut() {
        *v = -*v;
    }
    Ok(())
}

/// Advance one 3D implicit `HHT-alpha` step of size `dt` (`03:771-778`).
#[allow(clippy::too_many_arguments)]
pub fn step_implicit_hht(
    grid: &StaggeredVirieuxGrid,
    hht_alpha: f64,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    hht_state: &mut ImplicitHhtState,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    m_start: Option<&[[f64; 3]]>,
    m_end: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    abl: &PerObjectAblDamping,
    pml: &AdeCfsPmlEngine,
    drives: &AcousticDriveEvaluator,
    thermal: &ThermalMechanicalBath,
    t_start: f64,
    dt: f64,
    step_id: u64,
    rtol: f64,
    max_iters: usize,
) -> Result<(), EngineError> {
    if dt <= 0.0 {
        return Ok(());
    }
    let alpha = hht_alpha.clamp(-1.0 / 3.0, 0.0);
    let beta = 0.25 * (1.0 - alpha) * (1.0 - alpha);
    let gamma = 0.5 - alpha;
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;

    // 1. Evaluate residual force F^n = f^n - K u^n - C_KV v^n at t_start.
    let mut fn_x = vec![0.0_f64; nfx];
    let mut fn_y = vec![0.0_f64; nfy];
    let mut fn_z = vec![0.0_f64; nfz];
    evaluate_total_forces(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        m_start,
        ani_mech,
        drives,
        pml,
        thermal,
        t_start,
        dt,
        step_id,
        false,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut fn_x,
        &mut fn_y,
        &mut fn_z,
    )?;

    // Subtract linear mass-proportional/ABL/impedance damping from F^n:
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
            fn_x[i] -= info.mass * g_f * vx[i];
        } else {
            fn_x[i] = 0.0;
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
            fn_y[i] -= info.mass * g_f * vy[i];
        } else {
            fn_y[i] = 0.0;
        }
    }
    for (i, info) in grid.faces_z.iter().enumerate() {
        if !is_ps2d && info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
            fn_z[i] -= info.mass * g_f * vz[i];
        } else {
            fn_z[i] = 0.0;
        }
    }

    // Initialize consistent acceleration a^0 = M^-1 F^0 if first step.
    if !hht_state.initialized {
        hht_state.ax.resize(nfx, 0.0);
        hht_state.ay.resize(nfy, 0.0);
        hht_state.az.resize(nfz, 0.0);
        for (i, info) in grid.faces_x.iter().enumerate() {
            hht_state.ax[i] = if info.active && !info.is_dirichlet {
                fn_x[i] / info.mass
            } else {
                0.0
            };
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            hht_state.ay[i] = if info.active && !info.is_dirichlet {
                fn_y[i] / info.mass
            } else {
                0.0
            };
        }
        for (i, info) in grid.faces_z.iter().enumerate() {
            hht_state.az[i] = if !is_ps2d && info.active && !info.is_dirichlet {
                fn_z[i] / info.mass
            } else {
                0.0
            };
        }
        hht_state.initialized = true;
    }

    // 2. Predictor acceleration a_tilde and velocity v_tilde for du = 0.
    let inv_b_dt = 1.0 / (beta * dt);
    let inv_b_dt2 = 1.0 / (beta * dt * dt);
    let c_a = (1.0 - 2.0 * beta) / (2.0 * beta);
    let c_v_v = 1.0 - gamma / beta;
    let c_v_a = dt * (1.0 - gamma / (2.0 * beta));
    let g_over_b_dt = gamma / (beta * dt);

    let mut at_x = vec![0.0_f64; nfx];
    let mut at_y = vec![0.0_f64; nfy];
    let mut at_z = vec![0.0_f64; nfz];
    let mut vt_x = vec![0.0_f64; nfx];
    let mut vt_y = vec![0.0_f64; nfy];
    let mut vt_z = vec![0.0_f64; nfz];
    for i in 0..nfx {
        at_x[i] = -inv_b_dt * vx[i] - c_a * hht_state.ax[i];
        vt_x[i] = c_v_v * vx[i] + c_v_a * hht_state.ax[i];
    }
    for i in 0..nfy {
        at_y[i] = -inv_b_dt * vy[i] - c_a * hht_state.ay[i];
        vt_y[i] = c_v_v * vy[i] + c_v_a * hht_state.ay[i];
    }
    if !is_ps2d {
        for i in 0..nfz {
            at_z[i] = -inv_b_dt * vz[i] - c_a * hht_state.az[i];
            vt_z[i] = c_v_v * vz[i] + c_v_a * hht_state.az[i];
        }
    }

    // 3. Evaluate F^{n+1}(u^n, v_tilde, m^{n+1}, t_start + dt).
    let t_end = t_start + dt;
    let mut fnp1_x = vec![0.0_f64; nfx];
    let mut fnp1_y = vec![0.0_f64; nfy];
    let mut fnp1_z = vec![0.0_f64; nfz];
    evaluate_total_forces(
        grid,
        ux,
        uy,
        uz,
        &vt_x,
        &vt_y,
        &vt_z,
        m_end,
        ani_mech,
        drives,
        pml,
        thermal,
        t_end,
        dt,
        step_id,
        false,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut fnp1_x,
        &mut fnp1_y,
        &mut fnp1_z,
    )?;

    // Assemble HHT RHS: r = (1+alpha)*(f^{n+1} - K u^n - C v_tilde) - alpha*(f^n - K u^n - C v^n) - M a_tilde
    let mut rhs_x = vec![0.0_f64; nfx];
    let mut rhs_y = vec![0.0_f64; nfy];
    let mut rhs_z = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
            let f1 = fnp1_x[i] - info.mass * g_f * vt_x[i];
            rhs_x[i] = (1.0 + alpha) * f1 - alpha * fn_x[i] - info.mass * at_x[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
            let f1 = fnp1_y[i] - info.mass * g_f * vt_y[i];
            rhs_y[i] = (1.0 + alpha) * f1 - alpha * fn_y[i] - info.mass * at_y[i];
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
                let f1 = fnp1_z[i] - info.mass * g_f * vt_z[i];
                rhs_z[i] = (1.0 + alpha) * f1 - alpha * fn_z[i] - info.mass * at_z[i];
            }
        }
    }

    // 4. Solve SPD system A_HHT * du = rhs via Jacobi-preconditioned Conjugate Gradient.
    let c_k = 1.0 + alpha;
    let c_v = gamma * (1.0 + alpha) / (beta * dt);
    let (kdiag_x, kdiag_y, kdiag_z) = grid.approximate_stiffness_diagonal();
    let mut inv_m_x = vec![0.0_f64; nfx];
    let mut inv_m_y = vec![0.0_f64; nfy];
    let mut inv_m_z = vec![0.0_f64; nfz];
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
            let d = (inv_b_dt2 + c_v * g_f) * info.mass + c_k * kdiag_x[i];
            inv_m_x[i] = 1.0 / d.max(1.0e-30);
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
            let d = (inv_b_dt2 + c_v * g_f) * info.mass + c_k * kdiag_y[i];
            inv_m_y[i] = 1.0 / d.max(1.0e-30);
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
                let d = (inv_b_dt2 + c_v * g_f) * info.mass + c_k * kdiag_z[i];
                inv_m_z[i] = 1.0 / d.max(1.0e-30);
            }
        }
    }

    let rhs_norm = (rhs_x.iter().map(|v| v * v).sum::<f64>()
        + rhs_y.iter().map(|v| v * v).sum::<f64>()
        + rhs_z.iter().map(|v| v * v).sum::<f64>())
    .sqrt();

    let mut dux = vec![0.0_f64; nfx];
    let mut duy = vec![0.0_f64; nfy];
    let mut duz = vec![0.0_f64; nfz];

    if rhs_norm > 1.0e-300 {
        let mut rx = rhs_x;
        let mut ry = rhs_y;
        let mut rz = rhs_z;
        let mut zx = vec![0.0_f64; nfx];
        let mut zy = vec![0.0_f64; nfy];
        let mut zz = vec![0.0_f64; nfz];
        for i in 0..nfx {
            zx[i] = inv_m_x[i] * rx[i];
        }
        for i in 0..nfy {
            zy[i] = inv_m_y[i] * ry[i];
        }
        for i in 0..nfz {
            zz[i] = inv_m_z[i] * rz[i];
        }
        let mut px = zx.clone();
        let mut py = zy.clone();
        let mut pz = zz.clone();
        let mut apx = vec![0.0_f64; nfx];
        let mut apy = vec![0.0_f64; nfy];
        let mut apz = vec![0.0_f64; nfz];
        let mut ghost_tmp = vec![0.0_f64; grid.ghost_edges.len()];

        let mut rz_dot: f64 = rx.iter().zip(&zx).map(|(a, b)| a * b).sum::<f64>()
            + ry.iter().zip(&zy).map(|(a, b)| a * b).sum::<f64>()
            + rz.iter().zip(&zz).map(|(a, b)| a * b).sum::<f64>();

        let mut iters = 0usize;
        let mut rel_res = 1.0_f64;
        for it in 1..=max_iters.max(64) {
            iters = it;
            apply_linear_stiffness_viscous_action(
                grid,
                &px,
                &py,
                &pz,
                c_k,
                c_v,
                m_end,
                ani_mech,
                scratch,
                &mut ghost_tmp,
                &mut apx,
                &mut apy,
                &mut apz,
            )?;
            // Add diagonal mass + mass-damping terms
            for (i, info) in grid.faces_x.iter().enumerate() {
                if info.active && !info.is_dirichlet {
                    let g_f =
                        info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
                    apx[i] += (inv_b_dt2 + c_v * g_f) * info.mass * px[i];
                } else {
                    apx[i] = 0.0;
                }
            }
            for (i, info) in grid.faces_y.iter().enumerate() {
                if info.active && !info.is_dirichlet {
                    let g_f =
                        info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
                    apy[i] += (inv_b_dt2 + c_v * g_f) * info.mass * py[i];
                } else {
                    apy[i] = 0.0;
                }
            }
            if !is_ps2d {
                for (i, info) in grid.faces_z.iter().enumerate() {
                    if info.active && !info.is_dirichlet {
                        let g_f = info.rayleigh_damping
                            + abl.face_z[i]
                            + info.impedance_normal / info.mass;
                        apz[i] += (inv_b_dt2 + c_v * g_f) * info.mass * pz[i];
                    } else {
                        apz[i] = 0.0;
                    }
                }
            } else {
                apz.fill(0.0);
            }

            let p_ap: f64 = px.iter().zip(&apx).map(|(a, b)| a * b).sum::<f64>()
                + py.iter().zip(&apy).map(|(a, b)| a * b).sum::<f64>()
                + pz.iter().zip(&apz).map(|(a, b)| a * b).sum::<f64>();
            if p_ap <= 1.0e-300 {
                break;
            }
            let alpha_cg = rz_dot / p_ap;
            let mut r_norm2 = 0.0;
            for i in 0..nfx {
                dux[i] += alpha_cg * px[i];
                rx[i] -= alpha_cg * apx[i];
                r_norm2 += rx[i] * rx[i];
            }
            for i in 0..nfy {
                duy[i] += alpha_cg * py[i];
                ry[i] -= alpha_cg * apy[i];
                r_norm2 += ry[i] * ry[i];
            }
            if !is_ps2d {
                for i in 0..nfz {
                    duz[i] += alpha_cg * pz[i];
                    rz[i] -= alpha_cg * apz[i];
                    r_norm2 += rz[i] * rz[i];
                }
            }
            rel_res = r_norm2.sqrt() / rhs_norm;
            if rel_res <= rtol {
                break;
            }
            let mut rz_new = 0.0;
            for i in 0..nfx {
                zx[i] = inv_m_x[i] * rx[i];
                rz_new += rx[i] * zx[i];
            }
            for i in 0..nfy {
                zy[i] = inv_m_y[i] * ry[i];
                rz_new += ry[i] * zy[i];
            }
            if !is_ps2d {
                for i in 0..nfz {
                    zz[i] = inv_m_z[i] * rz[i];
                    rz_new += rz[i] * zz[i];
                }
            }
            let beta_cg = rz_new / rz_dot.max(1.0e-300);
            rz_dot = rz_new;
            for i in 0..nfx {
                px[i] = zx[i] + beta_cg * px[i];
            }
            for i in 0..nfy {
                py[i] = zy[i] + beta_cg * py[i];
            }
            if !is_ps2d {
                for i in 0..nfz {
                    pz[i] = zz[i] + beta_cg * pz[i];
                }
            }
        }
        hht_state.last_pcg_iters = iters;
        hht_state.last_rel_residual = rel_res;
        if rel_res > (rtol * 1.0e3).max(1.0e-6) {
            return Err(EngineError::new(format!(
                "ImplicitHht PCG failed to converge: rel_res={rel_res:.3e} > {rtol:.3e} after {iters} iters"
            )));
        }
    } else {
        hht_state.last_pcg_iters = 0;
        hht_state.last_rel_residual = 0.0;
    }

    // 5. Commit Newmark/HHT updates: u^{n+1} = u^n + du, v^{n+1} = v_tilde + (gamma/(beta*dt))*du, a^{n+1} = a_tilde + (1/(beta*dt^2))*du
    for (i, info) in grid.faces_x.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            ux[i] += dux[i];
            vx[i] = vt_x[i] + g_over_b_dt * dux[i];
            hht_state.ax[i] = at_x[i] + inv_b_dt2 * dux[i];
        } else if info.active && info.is_dirichlet {
            ux[i] = info.dirichlet_value;
            vx[i] = 0.0;
            hht_state.ax[i] = 0.0;
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            uy[i] += duy[i];
            vy[i] = vt_y[i] + g_over_b_dt * duy[i];
            hht_state.ay[i] = at_y[i] + inv_b_dt2 * duy[i];
        } else if info.active && info.is_dirichlet {
            uy[i] = info.dirichlet_value;
            vy[i] = 0.0;
            hht_state.ay[i] = 0.0;
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                uz[i] += duz[i];
                vz[i] = vt_z[i] + g_over_b_dt * duz[i];
                hht_state.az[i] = at_z[i] + inv_b_dt2 * duz[i];
            } else if info.active && info.is_dirichlet {
                uz[i] = info.dirichlet_value;
                vz[i] = 0.0;
                hht_state.az[i] = 0.0;
            }
        }
    }

    // 6. Refresh consistent ghost closure & commit BDF2/PML history at t_end.
    let mut dummy_fx = vec![0.0; nfx];
    let mut dummy_fy = vec![0.0; nfy];
    let mut dummy_fz = vec![0.0; nfz];
    evaluate_total_forces(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        m_end,
        ani_mech,
        drives,
        pml,
        thermal,
        t_end,
        dt,
        step_id,
        true,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        &mut dummy_fx,
        &mut dummy_fy,
        &mut dummy_fz,
    )?;

    Ok(())
}
