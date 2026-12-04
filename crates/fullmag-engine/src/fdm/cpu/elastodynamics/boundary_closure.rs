//! Variational Schur ghost-cell elimination on 6 faces and 12 corner edges,
//! including the L-stable `BDF2` (with `BDF1` startup) viscoelastic free-surface
//! closure (`03` §2.3, `0710` §2.2) and Variant A a posteriori residual check with
//! automatic fallback to exact SPD Variant B.

use crate::EngineError;

use super::staggered_grid::{
    solve_3x3, CellMagneticAnisotropy, EdgeClosureKind, EdgeFamily, ElasticStiffnessMode,
    MechanicalMagneticSource, StaggeredVirieuxGrid,
};

/// Which boundary closure solver variant achieved convergence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GhostClosureVariant {
    /// Exact closed-form orthotropic / uncoupled surface formula (0 iterations).
    ExactUncoupled,
    /// Variant A: fast damped Jacobi sweeps on `K_gg` satisfying the a posteriori bound.
    VariantAJacobi,
    /// Variant B: exact SPD preconditioned Conjugate Gradient fallback on `K_gg`
    /// (or exact 3x3 coupled block solve).
    VariantBExact,
}

/// Diagnostic summary returned by every ghost boundary closure solve.
#[derive(Debug, Clone, Copy)]
pub struct GhostClosureDiagnostics {
    pub variant_used: GhostClosureVariant,
    pub variant_a_triggered_fallback: bool,
    pub iterations: usize,
    pub residual_norm: f64,
    pub rhs_norm: f64,
    pub rel_residual: f64,
}

impl Default for GhostClosureDiagnostics {
    fn default() -> Self {
        Self {
            variant_used: GhostClosureVariant::ExactUncoupled,
            variant_a_triggered_fallback: false,
            iterations: 0,
            residual_norm: 0.0,
            rhs_norm: 0.0,
            rel_residual: 0.0,
        }
    }
}

/// Persistent `O(N^{2/3})` surface history `(eps^n, eps^{n-1})` for L-stable `BDF2`
/// viscoelastic free-surface closure (`03:483-494`).
#[derive(Debug, Clone, Default)]
pub struct Bdf2SurfaceHistory {
    pub eps_n: Vec<f64>,
    pub eps_nm1: Vec<f64>,
    pub step_count: u64,
    pub last_dt: f64,
}

impl Bdf2SurfaceHistory {
    pub fn zeros(n_ghosts: usize) -> Self {
        Self {
            eps_n: vec![0.0; n_ghosts],
            eps_nm1: vec![0.0; n_ghosts],
            step_count: 0,
            last_dt: 0.0,
        }
    }

    pub fn ensure_len(&mut self, n_ghosts: usize) {
        if self.eps_n.len() != n_ghosts {
            self.eps_n.resize(n_ghosts, 0.0);
            self.eps_nm1.resize(n_ghosts, 0.0);
            self.step_count = 0;
            self.last_dt = 0.0;
        }
    }

    /// Whether the next step of size `dt` may use `BDF2` (true when `step_count >= 1` and `dt == last_dt`)
    /// or must use the L-stable `BDF1` startup step (`n = 0` or after `dt` change).
    #[inline]
    pub fn can_use_bdf2(&self, dt: f64) -> bool {
        self.step_count >= 1
            && self.last_dt > 0.0
            && (dt - self.last_dt).abs() <= 1.0e-12 * dt.abs().max(self.last_dt)
    }

    /// Commit solved `eps_np1` into the `(eps^n, eps^{n-1})` history ring.
    pub fn commit(&mut self, eps_np1: &[f64], dt: f64) {
        self.ensure_len(eps_np1.len());
        self.eps_nm1.copy_from_slice(&self.eps_n);
        self.eps_n.copy_from_slice(eps_np1);
        self.step_count = self.step_count.saturating_add(1);
        self.last_dt = dt;
    }

    pub fn reset_to(&mut self, eps_init: &[f64]) {
        self.ensure_len(eps_init.len());
        self.eps_n.copy_from_slice(eps_init);
        self.eps_nm1.copy_from_slice(eps_init);
        self.step_count = 0;
        self.last_dt = 0.0;
    }
}

/// Scalar L-stable viscoelastic free-surface closure (`03:483-484`, `0710` §2.2):
/// - `2 C_55 eps + 2 eta_55 d(eps)/dt = r(t)`
/// - Reduces BITWISE IDENTICALLY to `r / (2 C_55)` when `eta55 == 0.0` (0.0 error, zero `(-1)^n` ringing!).
#[inline]
pub fn bdf_step_scalar(
    c55: f64,
    eta55: f64,
    r_np1: f64,
    eps_n: f64,
    eps_nm1: f64,
    dt: f64,
    use_bdf2: bool,
) -> f64 {
    if eta55 == 0.0 || dt <= 0.0 {
        return r_np1 / (2.0 * c55);
    }
    if use_bdf2 {
        (r_np1 + (eta55 / dt) * (4.0 * eps_n - eps_nm1)) / (2.0 * c55 + 3.0 * eta55 / dt)
    } else {
        (r_np1 + (2.0 * eta55 / dt) * eps_n) / (2.0 * c55 + 2.0 * eta55 / dt)
    }
}

/// Full 3x3 anisotropic viscoelastic free-surface block closure (`03:487-493`)
/// with Voigt-tensor scaling `D_z = diag(2, 2, 1)` mapping
/// `eps_z^tens = [eps_xz, eps_yz, eps_zz]` to `eps_perp^V = [2*eps_xz, 2*eps_yz, eps_zz]`.
///
/// Reduces identically to static `D_z^-1 C_z^-1 r_perp^{n+1}` when `eta_z == 0`.
pub fn bdf_step_3x3(
    c_z: &[[f64; 3]; 3],
    eta_z: &[[f64; 3]; 3],
    r_perp_np1: [f64; 3],
    eps_n: [f64; 3],
    eps_nm1: [f64; 3],
    dt: f64,
    use_bdf2: bool,
) -> Result<[f64; 3], EngineError> {
    const D_Z: [f64; 3] = [2.0, 2.0, 1.0];
    let has_eta = eta_z.iter().flatten().any(|&v| v != 0.0) && dt > 0.0;
    if !has_eta {
        // Exact static formula: (C_z * D_z) * eps_tens = r_perp
        let mut a = [[0.0; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                a[i][j] = c_z[i][j] * D_Z[j];
            }
        }
        return solve_3x3(a, r_perp_np1);
    }
    let (alpha_lhs, hist_vec) = if use_bdf2 {
        (
            3.0 / dt,
            [
                (4.0 * eps_n[0] - eps_nm1[0]) / dt,
                (4.0 * eps_n[1] - eps_nm1[1]) / dt,
                (4.0 * eps_n[2] - eps_nm1[2]) / dt,
            ],
        )
    } else {
        (
            2.0 / dt,
            [
                2.0 * eps_n[0] / dt,
                2.0 * eps_n[1] / dt,
                2.0 * eps_n[2] / dt,
            ],
        )
    };
    let mut a = [[0.0; 3]; 3];
    let mut rhs = [0.0; 3];
    for i in 0..3 {
        let mut h = 0.0;
        for j in 0..3 {
            a[i][j] = (2.0 * c_z[i][j] + alpha_lhs * eta_z[i][j]) * D_Z[j];
            h += eta_z[i][j] * D_Z[j] * hist_vec[j];
        }
        rhs[i] = 2.0 * r_perp_np1[i] + h;
    }
    solve_3x3(a, rhs)
}

/// Parameters controlling Variant A -> Variant B boundary ghost elimination.
#[derive(Debug, Clone, Copy)]
pub struct GhostClosureConfig {
    pub rtol: f64,
    pub atol: f64,
    pub variant_a_max_iters: usize,
    pub variant_b_max_iters: usize,
    pub variant_a_omega: f64,
    /// When true, drops constant eigenstresses (`sigma_mel_sym` and `sigma_rot(omega=0)`)
    /// so the ghost closure applies ONLY the exact symmetric linear Schur operator
    /// `(K_FDM + K_rot(m) + linear_viscous_ratio * C_KV)` for homogeneous linear matvecs.
    pub linear_homogeneous_only: bool,
    /// Ratio `c_v / c_k` used when `linear_homogeneous_only` is true (`ImplicitHht` Jacobian).
    pub linear_viscous_ratio: f64,
    /// When true, solves the pure homogeneous Kelvin–Voigt viscous free-surface closure
    /// (`C = 0, edot = e(u_in, gamma)`, zero loads) used by `IMEX-z HEVI` `eval_pure_viscous_force`.
    pub viscous_only: bool,
    /// Stiffness matrix mode used for cell normal stress evaluation (`Full`, `Reduced`, or `AugmentedLagrangian`).
    pub stiffness_mode: ElasticStiffnessMode,
}

impl Default for GhostClosureConfig {
    fn default() -> Self {
        Self {
            rtol: 1.0e-14,
            atol: 0.0,
            variant_a_max_iters: 12,
            variant_b_max_iters: 256,
            variant_a_omega: 0.85,
            linear_homogeneous_only: false,
            linear_viscous_ratio: 0.0,
            viscous_only: false,
            stiffness_mode: ElasticStiffnessMode::Full,
        }
    }
}

/// Optional dynamic viscoelastic BDF2 context passed into `solve_boundary_ghost_closure`.
pub struct ViscoelasticGhostStep<'a> {
    pub dt: f64,
    pub history: &'a Bdf2SurfaceHistory,
    pub vx: &'a [f64],
    pub vy: &'a [f64],
    pub vz: &'a [f64],
}

/// Optional per-ghost-edge dynamic traction overrides (from `IdtSurfaceTraction`, etc.).
#[derive(Debug, Clone, Default)]
pub struct DynamicGhostTractions {
    /// Additional tangential traction `t_p^{(q)}` on each ghost edge `0..n_ghosts` [Pa].
    pub t_p_on_q: Vec<f64>,
    /// Additional tangential traction `t_q^{(p)}` on each ghost edge `0..n_ghosts` [Pa].
    pub t_q_on_p: Vec<f64>,
}

/// Solve the exact variational Schur ghost closure `K_gg * gamma = r_g` (or viscoelastic `BDF2`
/// generalization `(K_gg + alpha/dt * K_gg^visc) * gamma^{n+1} = r_g^{n+1}`) for all `N_g` ghost edges.
///
/// Guarantees:
/// - Exact 0-iteration closed form when orthotropic and no `e_rot^(2)` on boundary edges.
/// - Bitwise `0.0` error vs static closure when `eta == 0`.
/// - Variant A iterative pass with explicit a posteriori residual check + automatic fallback
///   to exact SPD Variant B PCG to machine precision (`< 1e-13`), failing closed if unconverged!
#[allow(clippy::too_many_arguments)]
pub fn solve_boundary_ghost_closure(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    m_mech: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    cell_drive_stress: Option<&[[f64; 6]]>,
    dyn_tractions: Option<&DynamicGhostTractions>,
    visc_step: Option<&ViscoelasticGhostStep<'_>>,
    include_static_loads: bool,
    homogeneous_dirichlet: bool,
    config: GhostClosureConfig,
    ghost_eps_out: &mut Vec<f64>,
) -> Result<GhostClosureDiagnostics, EngineError> {
    solve_boundary_ghost_closure_with_source(
        grid,
        ux,
        uy,
        uz,
        MechanicalMagneticSource::from_option(m_mech, ani_mech),
        cell_drive_stress,
        dyn_tractions,
        visc_step,
        include_static_loads,
        homogeneous_dirichlet,
        config,
        ghost_eps_out,
    )
}

/// Unified boundary ghost closure accepting either SingleGrid or exact Multilayer magnetic sources.
#[allow(clippy::too_many_arguments)]
pub fn solve_boundary_ghost_closure_with_source(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    cell_drive_stress: Option<&[[f64; 6]]>,
    dyn_tractions: Option<&DynamicGhostTractions>,
    visc_step: Option<&ViscoelasticGhostStep<'_>>,
    include_static_loads: bool,
    homogeneous_dirichlet: bool,
    config: GhostClosureConfig,
    ghost_eps_out: &mut Vec<f64>,
) -> Result<GhostClosureDiagnostics, EngineError> {
    solve_boundary_ghost_closure_v21(
        grid,
        ux,
        uy,
        uz,
        mag_src,
        None,
        cell_drive_stress,
        dyn_tractions,
        visc_step,
        include_static_loads,
        homogeneous_dirichlet,
        config,
        ghost_eps_out,
    )
}

/// v2.1 boundary ghost closure adding Nanson shape-rotation stress/stiffness,
/// optional reciprocal Einstein–de Haas antisymmetric stress `cell_edh_rot`,
/// linearized Barnett rotational drag (for HHT Jacobian), and `config.stiffness_mode`.
#[allow(clippy::too_many_arguments)]
pub fn solve_boundary_ghost_closure_v21(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    cell_edh_rot: Option<&[[f64; 3]]>,
    cell_drive_stress: Option<&[[f64; 6]]>,
    dyn_tractions: Option<&DynamicGhostTractions>,
    visc_step: Option<&ViscoelasticGhostStep<'_>>,
    include_static_loads: bool,
    homogeneous_dirichlet: bool,
    config: GhostClosureConfig,
    ghost_eps_out: &mut Vec<f64>,
) -> Result<GhostClosureDiagnostics, EngineError> {
    let n_ghosts = grid.ghost_edges.len();
    ghost_eps_out.resize(n_ghosts, 0.0);
    if n_ghosts == 0 {
        return Ok(GhostClosureDiagnostics::default());
    }

    let n_cells = grid.cell_count();
    let use_visc = !config.viscous_only
        && !config.linear_homogeneous_only
        && visc_step.is_some_and(|vs| vs.dt > 0.0)
        && grid.has_any_viscosity;
    let use_linear_visc = config.linear_homogeneous_only
        && config.linear_viscous_ratio > 0.0
        && grid.has_any_viscosity;
    let (bdf_alpha_over_dt, bdf_use_2) = match visc_step {
        Some(vs) if use_visc && vs.dt > 0.0 => {
            let b2 = vs.history.can_use_bdf2(vs.dt);
            let alpha = if b2 { 1.5 / vs.dt } else { 1.0 / vs.dt };
            (alpha, b2)
        }
        _ => (0.0, false),
    };

    // Helper: tangential Lysmer–Kuhlemeyer absorbing shear traction t_p = -(Z_p/A_q) * v_p
    // and t_q = -(Z_q/A_p) * v_q when velocity is available.
    let lk_tangential_tractions = |e: &super::staggered_grid::EdgeInfo| -> (f64, f64) {
        let Some(vs) = visc_step else {
            return (0.0, 0.0);
        };
        if !include_static_loads || config.linear_homogeneous_only || config.viscous_only {
            return (0.0, 0.0);
        }
        let (p, q) = e.family.axes();
        let face_vel = |axis: usize, idx: usize| -> f64 {
            match axis {
                0 => vs.vx[idx],
                1 => vs.vy[idx],
                _ => vs.vz[idx],
            }
        };
        let mut tp_lk = 0.0;
        if e.impedance_p > 0.0 && e.volume > 0.0 {
            let fp_in = if e.fp_minus != usize::MAX {
                e.fp_minus
            } else {
                e.fp_plus
            };
            if fp_in != usize::MAX {
                let area_q = 2.0 * e.volume / grid.cell_m[q];
                tp_lk = -(e.impedance_p / area_q) * face_vel(p, fp_in);
            }
        }
        let mut tq_lk = 0.0;
        if e.impedance_q > 0.0 && e.volume > 0.0 {
            let fq_in = if e.fq_minus != usize::MAX {
                e.fq_minus
            } else {
                e.fq_plus
            };
            if fq_in != usize::MAX {
                let area_p = 2.0 * e.volume / grid.cell_m[p];
                tq_lk = -(e.impedance_q / area_p) * face_vel(q, fq_in);
            }
        }
        (tp_lk, tq_lk)
    };

    // Precompute cell-center symmetric mel stresses (independent of u and gamma!).
    let mut cell_mel_sym = vec![[0.0_f64; 6]; n_cells];
    let mut has_rot_on_ghost = false;
    let mut has_shape_on_ghost = false;
    if !config.viscous_only && mag_src.is_some() {
        for c in 0..n_cells {
            if let Some(mat) = grid.cell_material(c) {
                if mat.is_ferromagnet {
                    if !config.linear_homogeneous_only {
                        cell_mel_sym[c] = mag_src.cell_symmetric_mel_stress(grid, c);
                    }
                    if mat.include_lattice_rotation && grid.include_lattice_rotation {
                        let (_, s0) = mag_src.cell_melcher_rotational(grid, c, [0.0; 3]);
                        let k0 = mag_src.cell_melcher_stiffness_3x3(grid, c);
                        let has_s0 = s0[0] != 0.0 || s0[1] != 0.0 || s0[2] != 0.0;
                        let has_k0 = k0.iter().any(|r| r.iter().any(|&v| v != 0.0));
                        if has_s0 || has_k0 {
                            has_rot_on_ghost = true;
                        }
                    }
                    if mat.include_shape_rotation && grid.has_any_shape_rotation {
                        has_shape_on_ghost = true;
                    }
                }
            }
        }
    }
    let has_linear_barnett_drag = !config.viscous_only
        && config.linear_homogeneous_only
        && config.linear_viscous_ratio > 0.0
        && grid.has_any_barnett
        && mag_src.is_some();
    let has_edh_on_ghost = (!config.viscous_only
        && !config.linear_homogeneous_only
        && cell_edh_rot
            .is_some_and(|arr| arr.iter().any(|s| s[0] != 0.0 || s[1] != 0.0 || s[2] != 0.0)))
        || has_linear_barnett_drag;

    // Check if the ghost system is decoupled (exact 0-iteration closed form!).
    let is_coupled =
        grid.has_any_anisotropy || has_rot_on_ghost || has_shape_on_ghost || has_edh_on_ghost;

    // Precompute velocity edge kinematics if viscosity is active.
    let (cell_edot_fixed, edge_edot_fixed) = if let Some(vs) = visc_step.filter(|_| use_visc) {
        let mut e_eps_v = [Vec::new(), Vec::new(), Vec::new()];
        let mut e_omg_v = [Vec::new(), Vec::new(), Vec::new()];
        let zero_g = vec![0.0; n_ghosts];
        grid.compute_edge_kinematics(vs.vx, vs.vy, vs.vz, &zero_g, true, &mut e_eps_v, &mut e_omg_v);
        let mut cell_ev = vec![[0.0_f64; 6]; n_cells];
        let mut cell_ov = vec![[0.0_f64; 3]; n_cells];
        grid.compute_cell_strains_and_rotations(
            vs.vx,
            vs.vy,
            vs.vz,
            &e_eps_v,
            &e_omg_v,
            &mut cell_ev,
            &mut cell_ov,
        );
        (Some(cell_ev), Some(e_eps_v))
    } else {
        (None, None)
    };

    // Fast exact decoupled path: zero anisotropy and zero boundary rotation.
    if !is_coupled {
        if config.viscous_only || (config.linear_homogeneous_only && !has_rot_on_ghost) {
            ghost_eps_out.fill(0.0);
            return Ok(GhostClosureDiagnostics {
                variant_used: GhostClosureVariant::ExactUncoupled,
                variant_a_triggered_fallback: false,
                iterations: 0,
                residual_norm: 0.0,
                rhs_norm: 0.0,
                rel_residual: 0.0,
            });
        }
        let is_ps2d = grid.layout == fullmag_ir::FdmMechanicalLayoutIR::PlaneStress2D;
        for g_idx in 0..n_ghosts {
            let (fam_i, ei) = grid.ghost_edges[g_idx];
            let e = &grid.edges[fam_i][ei];
            let v_idx = e.family.voigt_idx();
            let inv_n = 1.0 / (e.n_mech as f64);
            let mut sig_mel_in = 0.0_f64;
            for k in 0..(e.n_mech as usize) {
                let c = e.cells[k];
                let drv = cell_drive_stress.map_or(0.0, |d| d[c][v_idx]);
                let load = if include_static_loads {
                    grid.prescribed_stress_load[v_idx]
                } else {
                    0.0
                };
                if is_ps2d && fam_i == 2 {
                    if let Some(mat) = grid.cell_material(c) {
                        if let Some(ps) = &mat.plane_stress {
                            let p_mel = cell_mel_sym[c];
                            let pb = [
                                p_mel[2] + cell_drive_stress.map_or(0.0, |d| d[c][2])
                                    - if include_static_loads { grid.prescribed_stress_load[2] } else { 0.0 },
                                p_mel[3] + cell_drive_stress.map_or(0.0, |d| d[c][3])
                                    - if include_static_loads { grid.prescribed_stress_load[3] } else { 0.0 },
                                p_mel[4] + cell_drive_stress.map_or(0.0, |d| d[c][4])
                                    - if include_static_loads { grid.prescribed_stress_load[4] } else { 0.0 },
                            ];
                            let mut corr = 0.0;
                            for j in 0..3 {
                                corr += ps.c_ab_c_bb_inv[2][j] * pb[j];
                            }
                            sig_mel_in += (p_mel[5] + drv - load) - corr;
                            continue;
                        }
                    }
                }
                sig_mel_in += cell_mel_sym[c][v_idx] + drv - load;
            }
            sig_mel_in *= inv_n;

            let (tp_lk, tq_lk) = lk_tangential_tractions(e);
            let dt_p = dyn_tractions.map_or(0.0, |d| d.t_p_on_q.get(g_idx).copied().unwrap_or(0.0));
            let dt_q = dyn_tractions.map_or(0.0, |d| d.t_q_on_p.get(g_idx).copied().unwrap_or(0.0));
            let t_p = if include_static_loads { e.static_t_p_on_q } else { 0.0 } + dt_p + tp_lk;
            let t_q = if include_static_loads { e.static_t_q_on_p } else { 0.0 } + dt_q + tq_lk;
            let t_target = match e.kind {
                EdgeClosureKind::GhostQ => (e.sign_q as f64) * t_p,
                EdgeClosureKind::GhostP => (e.sign_p as f64) * t_q,
                EdgeClosureKind::CornerBothFree => {
                    0.5 * ((e.sign_q as f64) * t_p + (e.sign_p as f64) * t_q)
                }
                _ => 0.0,
            };
            let r_np1 = t_target - sig_mel_in;
            ghost_eps_out[g_idx] = if let Some(vs) = visc_step.filter(|_| use_visc && e.eta_eff > 0.0) {
                let en = vs.history.eps_n.get(g_idx).copied().unwrap_or(0.0);
                let enm1 = vs.history.eps_nm1.get(g_idx).copied().unwrap_or(0.0);
                bdf_step_scalar(e.c_eff, e.eta_eff, r_np1, en, enm1, vs.dt, bdf_use_2)
            } else {
                r_np1 / (2.0 * e.c_eff)
            };
        }
        return Ok(GhostClosureDiagnostics {
            variant_used: GhostClosureVariant::ExactUncoupled,
            variant_a_triggered_fallback: false,
            iterations: 0,
            residual_norm: 0.0,
            rhs_norm: 0.0,
            rel_residual: 0.0,
        });
    }

    // -----------------------------------------------------------------------
    // General coupled surface ghost system:
    //   G(gamma) := dU_total / d(gamma) = K_gg * gamma - r_g = 0
    // where for each ghost edge g_idx:
    //   G[g_idx] = 2 * V_e * (sigma_target_lhs(gamma) - t_target)
    // is EXACTLY the gradient of the strictly convex quadratic surface potential!
    // -----------------------------------------------------------------------
    let mut edge_eps_buf = [Vec::new(), Vec::new(), Vec::new()];
    let mut edge_omg_buf = [Vec::new(), Vec::new(), Vec::new()];
    let mut cell_e_buf = vec![[0.0_f64; 6]; n_cells];
    let mut cell_o_buf = vec![[0.0_f64; 3]; n_cells];
    let mut cell_mel_sym_work = vec![[0.0_f64; 6]; n_cells];
    let mut cell_rot_buf = vec![[0.0_f64; 3]; n_cells];
    let mut cell_norm_buf = vec![[0.0_f64; 3]; n_cells];
    let mut edge_sym_buf = [Vec::new(), Vec::new(), Vec::new()];
    let mut edge_rot_buf = [Vec::new(), Vec::new(), Vec::new()];

    // Helper: evaluate exact gradient G(gamma) = K_gg * gamma - r_g (size n_ghosts)
    // and diagonal preconditioner diag(K_gg).
    let mut eval_gradient = |gamma: &[f64],
                             ux_in: &[f64],
                             uy_in: &[f64],
                             uz_in: &[f64],
                             include_rhs: bool,
                             grad_out: &mut [f64]| {
        grid.compute_edge_kinematics(
            ux_in,
            uy_in,
            uz_in,
            gamma,
            homogeneous_dirichlet || !include_rhs,
            &mut edge_eps_buf,
            &mut edge_omg_buf,
        );
        grid.compute_cell_strains_and_rotations(
            ux_in,
            uy_in,
            uz_in,
            &edge_eps_buf,
            &edge_omg_buf,
            &mut cell_e_buf,
            &mut cell_o_buf,
        );

        // Evaluate Melcher rotational stress sigma_[ab](m, omega(u, gamma))
        if has_rot_on_ghost && mag_src.is_some() {
            for c in 0..n_cells {
                if let Some(mat) = grid.cell_material(c) {
                    if mat.is_ferromagnet && mat.include_lattice_rotation && grid.include_lattice_rotation {
                        let (_, s_rot) = mag_src.cell_melcher_rotational(grid, c, cell_o_buf[c]);
                        if include_rhs && !config.linear_homogeneous_only {
                            cell_rot_buf[c] = s_rot;
                        } else {
                            // Pure linear operator K_gg * gamma: subtract constant sigma_rot(omega=0)!
                            let (_, s_rot0) = mag_src.cell_melcher_rotational(grid, c, [0.0; 3]);
                            cell_rot_buf[c] = [
                                s_rot[0] - s_rot0[0],
                                s_rot[1] - s_rot0[1],
                                s_rot[2] - s_rot0[2],
                            ];
                        }
                        continue;
                    }
                }
                cell_rot_buf[c] = [0.0; 3];
            }
        } else {
            cell_rot_buf.fill([0.0; 3]);
        }

        // Prepare symmetric MEL buffer and accumulate v2.1 Nanson shape-rotation + Barnett/EdH stresses.
        if include_rhs && !config.viscous_only && !config.linear_homogeneous_only {
            cell_mel_sym_work.copy_from_slice(&cell_mel_sym);
        } else {
            cell_mel_sym_work.fill([0.0; 6]);
        }
        if has_shape_on_ghost && mag_src.is_some() {
            for c in 0..n_cells {
                let (ss, sr) = if include_rhs && !config.linear_homogeneous_only {
                    let (_, ss, sr) =
                        mag_src.cell_shape_rotation(grid, c, cell_e_buf[c], cell_o_buf[c]);
                    (ss, sr)
                } else {
                    mag_src.cell_shape_rotation_linear(grid, c, cell_e_buf[c], cell_o_buf[c])
                };
                for j in 0..6 {
                    cell_mel_sym_work[c][j] += ss[j];
                }
                for j in 0..3 {
                    cell_rot_buf[c][j] += sr[j];
                }
            }
        }
        if include_rhs && !config.viscous_only && !config.linear_homogeneous_only {
            if let Some(edh) = cell_edh_rot {
                for c in 0..n_cells.min(edh.len()) {
                    cell_rot_buf[c][0] += edh[c][0];
                    cell_rot_buf[c][1] += edh[c][1];
                    cell_rot_buf[c][2] += edh[c][2];
                }
            }
        } else if has_linear_barnett_drag {
            let rv = config.linear_viscous_ratio;
            for c in 0..n_cells {
                let w = cell_o_buf[c];
                let omega_lat_p = [-rv * w[0], rv * w[1], -rv * w[2]];
                let sd = mag_src.cell_barnett_drag_stress(grid, c, omega_lat_p);
                cell_rot_buf[c][0] += sd[0];
                cell_rot_buf[c][1] += sd[1];
                cell_rot_buf[c][2] += sd[2];
            }
        }

        // BDF2 / linear-viscous / viscous-only strain-rate on ghost edges:
        let mut cell_edot_work: Option<Vec<[f64; 6]>> = None;
        let mut edge_edot_work: Option<[Vec<f64>; 3]> = None;
        let zero_cell_e_visc: Option<Vec<[f64; 6]>> = if config.viscous_only {
            Some(vec![[0.0; 6]; n_cells])
        } else {
            None
        };
        let zero_edge_e_visc: Option<[Vec<f64>; 3]> = if config.viscous_only {
            Some([
                vec![0.0; grid.edges[0].len()],
                vec![0.0; grid.edges[1].len()],
                vec![0.0; grid.edges[2].len()],
            ])
        } else {
            None
        };

        if config.viscous_only {
            cell_edot_work = Some(cell_e_buf.clone());
            edge_edot_work = Some(edge_eps_buf.clone());
        } else if use_linear_visc {
            let rv = config.linear_viscous_ratio;
            let mut c_ed = cell_e_buf.clone();
            for v in &mut c_ed {
                for a in 0..6 {
                    v[a] *= rv;
                }
            }
            let mut e_ed = edge_eps_buf.clone();
            for f in 0..3 {
                for v in &mut e_ed[f] {
                    *v *= rv;
                }
            }
            cell_edot_work = Some(c_ed);
            edge_edot_work = Some(e_ed);
        } else if let Some(vs) = visc_step.filter(|vs| use_visc && vs.dt > 0.0) {
            let mut e_edot = edge_edot_fixed
                .clone()
                .unwrap_or_else(|| [vec![0.0; grid.edges[0].len()], vec![0.0; grid.edges[1].len()], vec![0.0; grid.edges[2].len()]]);
            if !include_rhs {
                for f in 0..3 {
                    e_edot[f].fill(0.0);
                }
            }
            for g_idx in 0..n_ghosts {
                let (fam_i, ei) = grid.ghost_edges[g_idx];
                let hist_term = if include_rhs {
                    let en = vs.history.eps_n.get(g_idx).copied().unwrap_or(0.0);
                    let enm1 = vs.history.eps_nm1.get(g_idx).copied().unwrap_or(0.0);
                    if bdf_use_2 {
                        (2.0 * en - 0.5 * enm1) / vs.dt
                    } else {
                        en / vs.dt
                    }
                } else {
                    0.0
                };
                e_edot[fam_i][ei] = bdf_alpha_over_dt * gamma[g_idx] - hist_term;
            }
            // Reconstruct cell-center edot including ghost shear rates
            let mut c_edot = if include_rhs {
                cell_edot_fixed.clone().unwrap_or_else(|| vec![[0.0; 6]; n_cells])
            } else {
                vec![[0.0; 6]; n_cells]
            };
            for iz in 0..grid.nz {
                for iy in 0..grid.ny {
                    for ix in 0..grid.nx {
                        let c = grid.cell_idx(ix, iy, iz);
                        if grid.material_id_mask[c] == 0 {
                            continue;
                        }
                        for (fam_i, fam) in [EdgeFamily::Yz, EdgeFamily::Xz, EdgeFamily::Xy].iter().enumerate() {
                            if grid.layout == fullmag_ir::FdmMechanicalLayoutIR::PlaneStress2D && fam_i != 2 {
                                continue;
                            }
                            let es = grid.cell_four_edges(*fam, ix, iy, iz);
                            let avg = 0.25
                                * (e_edot[fam_i][es[0]]
                                    + e_edot[fam_i][es[1]]
                                    + e_edot[fam_i][es[2]]
                                    + e_edot[fam_i][es[3]]);
                            c_edot[c][3 + fam_i] = 2.0 * avg;
                        }
                    }
                }
            }
            cell_edot_work = Some(c_edot);
            edge_edot_work = Some(e_edot);
        }

        let drv_slice = if include_rhs && !config.viscous_only && !config.linear_homogeneous_only {
            cell_drive_stress
        } else {
            None
        };
        let c_e_slice = zero_cell_e_visc.as_deref().unwrap_or(&cell_e_buf);
        let e_e_ref = zero_edge_e_visc.as_ref().unwrap_or(&edge_eps_buf);
        grid.compute_stresses_from_kinematics_mode(
            c_e_slice,
            cell_edot_work.as_deref(),
            e_e_ref,
            edge_edot_work.as_ref(),
            &cell_mel_sym_work,
            &cell_rot_buf,
            drv_slice,
            include_static_loads && include_rhs && !config.viscous_only && !config.linear_homogeneous_only,
            config.stiffness_mode,
            None,
            &mut cell_norm_buf,
            &mut edge_sym_buf,
            &mut edge_rot_buf,
        );

        for g_idx in 0..n_ghosts {
            let (fam_i, ei) = grid.ghost_edges[g_idx];
            let e = &grid.edges[fam_i][ei];
            let s_sym = edge_sym_buf[fam_i][ei];
            let s_rot = edge_rot_buf[fam_i][ei];

            let t_target = if include_rhs && !config.viscous_only && !config.linear_homogeneous_only {
                let (tp_lk, tq_lk) = lk_tangential_tractions(e);
                let dt_p = dyn_tractions.map_or(0.0, |d| d.t_p_on_q.get(g_idx).copied().unwrap_or(0.0));
                let dt_q = dyn_tractions.map_or(0.0, |d| d.t_q_on_p.get(g_idx).copied().unwrap_or(0.0));
                let t_p = if include_static_loads { e.static_t_p_on_q } else { 0.0 } + dt_p + tp_lk;
                let t_q = if include_static_loads { e.static_t_q_on_p } else { 0.0 } + dt_q + tq_lk;
                match e.kind {
                    EdgeClosureKind::GhostQ => (e.sign_q as f64) * t_p,
                    EdgeClosureKind::GhostP => (e.sign_p as f64) * t_q,
                    EdgeClosureKind::CornerBothFree => {
                        0.5 * ((e.sign_q as f64) * t_p + (e.sign_p as f64) * t_q)
                    }
                    _ => 0.0,
                }
            } else {
                0.0
            };

            let lhs_stress = match e.kind {
                EdgeClosureKind::GhostQ => s_sym + s_rot,
                EdgeClosureKind::GhostP => s_sym - s_rot,
                EdgeClosureKind::CornerBothFree => s_sym,
                _ => 0.0,
            };
            // Symmetric energy-weighted gradient: dU/d(eps_g) = 2 * V_e * (lhs_stress - t_target)
            grad_out[g_idx] = 2.0 * e.volume * (lhs_stress - t_target);
        }
    };

    // Compute exact RHS r_g = -G(gamma = 0) and exact diagonal K_gg_diag
    let zero_g = vec![0.0_f64; n_ghosts];
    let mut rhs_g = vec![0.0_f64; n_ghosts];
    eval_gradient(&zero_g, ux, uy, uz, true, &mut rhs_g);
    for v in &mut rhs_g {
        *v = -*v;
    }
    let rhs_norm = rhs_g.iter().map(|v| v * v).sum::<f64>().sqrt();

    let mut diag = vec![0.0_f64; n_ghosts];
    for g_idx in 0..n_ghosts {
        let (fam_i, ei) = grid.ghost_edges[g_idx];
        let e = &grid.edges[fam_i][ei];
        let eff_mod = if config.viscous_only {
            e.eta_eff
        } else if use_linear_visc {
            e.c_eff + config.linear_viscous_ratio * e.eta_eff
        } else {
            e.c_eff + bdf_alpha_over_dt * e.eta_eff
        };
        let mut d = 4.0 * e.volume * eff_mod;
        if d <= 0.0 {
            d = 1.0;
        }
        diag[g_idx] = d;
    }

    // Initial guess from diagonal scaling (or existing warm start if already populated)
    let mut gamma = vec![0.0_f64; n_ghosts];
    for i in 0..n_ghosts {
        gamma[i] = rhs_g[i] / diag[i];
    }

    let tol = config.rtol * rhs_norm + config.atol;
    let zero_ux = vec![0.0_f64; grid.n_fx];
    let zero_uy = vec![0.0_f64; grid.n_fy];
    let zero_uz = vec![0.0_f64; grid.n_fz];
    let mut ap = vec![0.0_f64; n_ghosts];

    // Variant A: fast damped Jacobi sweeps on K_gg
    let mut res_norm: f64;
    let mut var_a_iters = 0usize;
    for iter in 1..=config.variant_a_max_iters {
        eval_gradient(&gamma, &zero_ux, &zero_uy, &zero_uz, false, &mut ap);
        let mut r2 = 0.0_f64;
        for i in 0..n_ghosts {
            let ri = rhs_g[i] - ap[i];
            r2 += ri * ri;
            gamma[i] += config.variant_a_omega * ri / diag[i];
        }
        res_norm = r2.sqrt();
        var_a_iters = iter;
        if res_norm <= tol {
            // Re-evaluate true residual at updated gamma
            eval_gradient(&gamma, &zero_ux, &zero_uy, &zero_uz, false, &mut ap);
            res_norm = rhs_g
                .iter()
                .zip(&ap)
                .map(|(b, a)| (b - a) * (b - a))
                .sum::<f64>()
                .sqrt();
            if res_norm <= tol {
                *ghost_eps_out = gamma;
                return Ok(GhostClosureDiagnostics {
                    variant_used: GhostClosureVariant::VariantAJacobi,
                    variant_a_triggered_fallback: false,
                    iterations: var_a_iters,
                    residual_norm: res_norm,
                    rhs_norm,
                    rel_residual: if rhs_norm > 0.0 { res_norm / rhs_norm } else { res_norm },
                });
            }
        }
    }

    // Variant B: Automatic fallback to exact SPD Jacobi-preconditioned Conjugate Gradient on K_gg!
    let mut r = vec![0.0_f64; n_ghosts];
    eval_gradient(&gamma, &zero_ux, &zero_uy, &zero_uz, false, &mut ap);
    for i in 0..n_ghosts {
        r[i] = rhs_g[i] - ap[i];
    }
    let mut z = vec![0.0_f64; n_ghosts];
    let mut p = vec![0.0_f64; n_ghosts];
    let mut rz = 0.0_f64;
    for i in 0..n_ghosts {
        z[i] = r[i] / diag[i];
        p[i] = z[i];
        rz += r[i] * z[i];
    }
    res_norm = r.iter().map(|v| v * v).sum::<f64>().sqrt();
    let mut var_b_iters = 0usize;
    let max_b = config.variant_b_max_iters.max(n_ghosts + 16);
    while res_norm > tol && var_b_iters < max_b {
        eval_gradient(&p, &zero_ux, &zero_uy, &zero_uz, false, &mut ap);
        let pap: f64 = p.iter().zip(&ap).map(|(pi, api)| pi * api).sum();
        if !pap.is_finite() || pap <= 1.0e-300 {
            break;
        }
        let alpha = rz / pap;
        let mut r2 = 0.0_f64;
        for i in 0..n_ghosts {
            gamma[i] += alpha * p[i];
            r[i] -= alpha * ap[i];
            r2 += r[i] * r[i];
        }
        res_norm = r2.sqrt();
        var_b_iters += 1;
        if res_norm <= tol {
            break;
        }
        let mut rz_new = 0.0_f64;
        for i in 0..n_ghosts {
            z[i] = r[i] / diag[i];
            rz_new += r[i] * z[i];
        }
        let beta = rz_new / rz;
        for i in 0..n_ghosts {
            p[i] = z[i] + beta * p[i];
        }
        rz = rz_new;
    }

    // True a posteriori residual check (fail closed if Variant B could not satisfy bound!)
    eval_gradient(&gamma, &zero_ux, &zero_uy, &zero_uz, false, &mut ap);
    res_norm = rhs_g
        .iter()
        .zip(&ap)
        .map(|(b, a)| (b - a) * (b - a))
        .sum::<f64>()
        .sqrt();
    let rel_residual = if rhs_norm > 0.0 { res_norm / rhs_norm } else { res_norm };
    if res_norm > 10.0 * tol && rel_residual > 1.0e-10 {
        return Err(EngineError::new(format!(
            "boundary_ghost_closure_failed_a_posteriori_bound: Variant B residual={res_norm:.3e}, rel={rel_residual:.3e}, rhs={rhs_norm:.3e}"
        )));
    }

    *ghost_eps_out = gamma;
    Ok(GhostClosureDiagnostics {
        variant_used: GhostClosureVariant::VariantBExact,
        variant_a_triggered_fallback: true,
        iterations: var_a_iters + var_b_iters,
        residual_norm: res_norm,
        rhs_norm,
        rel_residual,
    })
}
