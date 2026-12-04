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
    solve_boundary_ghost_closure_v21, Bdf2SurfaceHistory, GhostClosureConfig,
};
use super::staggered_grid::{
    CellMagneticAnisotropy, ElasticStiffnessMode, MechanicalMagneticSource, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{evaluate_total_forces_v21, ForceEvalScratch};

/// Accumulate `scale * F_p(q)` where `F_p(q) = -B^T q` is the exact discrete nodal force
/// from isotropic cell normal stress `sigma_aa = -q_c` on all active non-Dirichlet faces.
pub(super) fn add_cell_pressure_force(
    grid: &StaggeredVirieuxGrid,
    cell_q: &[f64],
    scale: f64,
    fx: &mut [f64],
    fy: &mut [f64],
    fz: &mut [f64],
) {
    let ax = scale * grid.vc / grid.cell_m[0];
    let ay = scale * grid.vc / grid.cell_m[1];
    let az = scale * grid.vc / grid.cell_m[2];
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    for iz in 0..grid.nz {
        for iy in 0..grid.ny {
            for ix in 0..grid.nx {
                let c = grid.cell_idx(ix, iy, iz);
                if grid.material_id_mask[c] == 0 {
                    continue;
                }
                let q = cell_q[c];
                if q == 0.0 {
                    continue;
                }
                let (fx0, fx1) = grid.cell_normal_faces(0, ix, iy, iz);
                if grid.faces_x[fx0].active && !grid.faces_x[fx0].is_dirichlet {
                    fx[fx0] -= ax * q;
                }
                if grid.faces_x[fx1].active && !grid.faces_x[fx1].is_dirichlet {
                    fx[fx1] += ax * q;
                }
                let (fy0, fy1) = grid.cell_normal_faces(1, ix, iy, iz);
                if grid.faces_y[fy0].active && !grid.faces_y[fy0].is_dirichlet {
                    fy[fy0] -= ay * q;
                }
                if grid.faces_y[fy1].active && !grid.faces_y[fy1].is_dirichlet {
                    fy[fy1] += ay * q;
                }
                if !is_ps2d {
                    let (fz0, fz1) = grid.cell_normal_faces(2, ix, iy, iz);
                    if grid.faces_z[fz0].active && !grid.faces_z[fz0].is_dirichlet {
                        fz[fz0] -= az * q;
                    }
                    if grid.faces_z[fz1].active && !grid.faces_z[fz1].is_dirichlet {
                        fz[fz1] += az * q;
                    }
                }
            }
        }
    }
}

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
    apply_linear_stiffness_viscous_action_src(
        grid,
        px,
        py,
        pz,
        c_k,
        c_v,
        MechanicalMagneticSource::from_option(m_now, ani_mech),
        scratch,
        ghost_buf,
        yx,
        yy,
        yz,
    )
}

/// Unified linear stiffness + rotational stiffness + Kelvin–Voigt operator supporting SingleGrid & Multilayer.
/// Solves the exact consistent viscoelastic Schur ghost closure for `(C + (c_v / c_k) * eta)` and
/// reuses the solved `ghost_buf` for both elastic and viscous kinematics!
#[allow(clippy::too_many_arguments)]
pub fn apply_linear_stiffness_viscous_action_src(
    grid: &StaggeredVirieuxGrid,
    px: &[f64],
    py: &[f64],
    pz: &[f64],
    c_k: f64,
    c_v: f64,
    mag_src: MechanicalMagneticSource<'_>,
    scratch: &mut ForceEvalScratch,
    ghost_buf: &mut Vec<f64>,
    yx: &mut [f64],
    yy: &mut [f64],
    yz: &mut [f64],
) -> Result<(), EngineError> {
    apply_linear_stiffness_viscous_action_mode(
        grid,
        px,
        py,
        pz,
        c_k,
        c_v,
        mag_src,
        ElasticStiffnessMode::Full,
        scratch,
        ghost_buf,
        yx,
        yy,
        yz,
    )
}

/// v2.1 linear stiffness + Melcher/shape-rotation stiffness + Kelvin–Voigt + Barnett drag operator
/// with selectable `ElasticStiffnessMode` (`Full`, `Reduced`, `AugmentedLagrangian`).
#[allow(clippy::too_many_arguments)]
pub fn apply_linear_stiffness_viscous_action_mode(
    grid: &StaggeredVirieuxGrid,
    px: &[f64],
    py: &[f64],
    pz: &[f64],
    c_k: f64,
    c_v: f64,
    mag_src: MechanicalMagneticSource<'_>,
    stiffness_mode: ElasticStiffnessMode,
    scratch: &mut ForceEvalScratch,
    ghost_buf: &mut Vec<f64>,
    yx: &mut [f64],
    yy: &mut [f64],
    yz: &mut [f64],
) -> Result<(), EngineError> {
    scratch.ensure_sizes(grid);
    let nc = grid.cell_count();
    let lin_visc_ratio = if (grid.has_any_viscosity || grid.has_any_barnett)
        && c_v > 0.0
        && c_k.abs() > 1.0e-30
    {
        c_v / c_k
    } else {
        0.0
    };

    // Exact linear Schur ghost elimination for homogeneous Dirichlet & zero static loads,
    // including linearized Melcher + Nanson shape-rotation stiffness and linear viscoelastic
    // + Barnett drag ratio c_v / c_k so K_eff is strictly symmetric!
    let _ = solve_boundary_ghost_closure_v21(
        grid,
        px,
        py,
        pz,
        mag_src,
        None,
        None,
        None,
        None,
        false,
        true,
        GhostClosureConfig {
            linear_homogeneous_only: true,
            linear_viscous_ratio: lin_visc_ratio,
            stiffness_mode,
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

    // Homogeneous piezoelectric Schur action K_{u,phi} K_{phi,phi}^{-1} K_{u,phi}^T p
    // (including coupled free-surface ghost shear closure when piezo shear is non-zero!).
    let mut piezo_lin_active = false;
    if c_k.abs() > 0.0 {
        if let Some(piezo) = &grid.piezo {
            piezo_lin_active = true;
            piezo.solve_for_strain(grid, &scratch.cell_e_voigt, 0.0, true, &mut scratch.piezo_state)?;
            let ng = grid.ghost_edges.len();
            let mut has_piezo_shear = false;
            if ng > 0 {
                for cd in &piezo.cells {
                    let sp = scratch.piezo_state.sigma_piezo[cd.cell_idx];
                    if sp[3] != 0.0 || sp[4] != 0.0 || sp[5] != 0.0 {
                        has_piezo_shear = true;
                        break;
                    }
                }
            }
            if ng > 0 && has_piezo_shear {
                let mut prev_ghost = vec![0.0_f64; ng];
                for _iter in 0..16 {
                    prev_ghost.copy_from_slice(ghost_buf);
                    let _ = solve_boundary_ghost_closure_v21(
                        grid,
                        px,
                        py,
                        pz,
                        mag_src,
                        None,
                        Some(scratch.piezo_state.sigma_piezo.as_slice()),
                        None,
                        None,
                        false,
                        true,
                        GhostClosureConfig {
                            linear_homogeneous_only: true,
                            linear_viscous_ratio: lin_visc_ratio,
                            stiffness_mode,
                            ..GhostClosureConfig::default()
                        },
                        ghost_buf,
                    )?;
                    let mut max_dg = 0.0_f64;
                    let mut max_g = 0.0_f64;
                    for g in 0..ng {
                        max_dg = max_dg.max((ghost_buf[g] - prev_ghost[g]).abs());
                        max_g = max_g.max(ghost_buf[g].abs());
                    }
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
                    piezo.solve_for_strain(
                        grid,
                        &scratch.cell_e_voigt,
                        0.0,
                        true,
                        &mut scratch.piezo_state,
                    )?;
                    if max_dg <= 1.0e-14 * (max_g + 1.0e-15) {
                        break;
                    }
                }
            }
        }
    }

    // Build linearized Melcher rotational stress K_rot(m) * omega(p) and Nanson shape stiffness K_ss(m) * s(p).
    scratch.cell_mel_sym.fill([0.0; 6]);
    scratch.cell_mel_rot.fill([0.0; 3]);
    if piezo_lin_active {
        for c in 0..nc {
            scratch.cell_mel_sym[c] = scratch.piezo_state.sigma_piezo[c];
        }
    }
    if (grid.include_lattice_rotation || grid.has_any_shape_rotation) && mag_src.is_some() {
        for c in 0..nc {
            let Some(mat) = grid.cell_material(c) else {
                continue;
            };
            if !mat.is_ferromagnet {
                continue;
            }
            if grid.include_lattice_rotation && mat.include_lattice_rotation {
                let krot = mag_src.cell_melcher_stiffness_3x3(grid, c);
                let w = scratch.cell_omega[c];
                for r in 0..3 {
                    scratch.cell_mel_rot[c][r] =
                        krot[r][0] * w[0] + krot[r][1] * w[1] + krot[r][2] * w[2];
                }
            }
            if grid.has_any_shape_rotation && mat.include_shape_rotation {
                let (ss, sr) = mag_src.cell_shape_rotation_linear(
                    grid,
                    c,
                    scratch.cell_e_voigt[c],
                    scratch.cell_omega[c],
                );
                for j in 0..6 {
                    scratch.cell_mel_sym[c][j] += ss[j];
                }
                for j in 0..3 {
                    scratch.cell_mel_rot[c][j] += sr[j];
                }
            }
        }
    }

    // Reuse the EXACT solved ghost_buf kinematics for Kelvin–Voigt viscosity (scaled by c_v)
    // BEFORE scaling cell_e_voigt / edge_eps by c_k!
    let (cell_edot_opt, edge_edot_opt) = if grid.has_any_viscosity && c_v > 0.0 {
        for c in 0..nc {
            for a in 0..6 {
                scratch.cell_edot_voigt[c][a] = c_v * scratch.cell_e_voigt[c][a];
            }
        }
        for fam in 0..3 {
            for (dst, &src) in scratch.edge_edot[fam].iter_mut().zip(&scratch.edge_eps[fam]) {
                *dst = c_v * src;
            }
        }
        (
            Some(scratch.cell_edot_voigt.as_slice()),
            Some(&scratch.edge_edot),
        )
    } else {
        (None, None)
    };

    // Scale elastic strain & stiffness stresses by c_k so one pass yields -(c_k K + c_v C_KV + c_v D_Barnett) p!
    if (c_k - 1.0).abs() > 1.0e-15 {
        for c in 0..nc {
            for a in 0..6 {
                scratch.cell_e_voigt[c][a] *= c_k;
                scratch.cell_mel_sym[c][a] *= c_k;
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

    // Add linearized Barnett rotational drag stress c_v * D_Barnett * p (strictly PSD!).
    if grid.has_any_barnett && c_v > 0.0 && mag_src.is_some() {
        for c in 0..nc {
            let w = scratch.cell_omega[c];
            let omega_lat_p = [-c_v * w[0], c_v * w[1], -c_v * w[2]];
            let sd = mag_src.cell_barnett_drag_stress(grid, c, omega_lat_p);
            scratch.cell_mel_rot[c][0] += sd[0];
            scratch.cell_mel_rot[c][1] += sd[1];
            scratch.cell_mel_rot[c][2] += sd[2];
        }
    }

    grid.compute_stresses_from_kinematics_mode(
        &scratch.cell_e_voigt,
        cell_edot_opt,
        &scratch.edge_eps,
        edge_edot_opt,
        &scratch.cell_mel_sym,
        &scratch.cell_mel_rot,
        None,
        false,
        stiffness_mode,
        None,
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
    // assemble_forces returns F = -(c_k K + c_v C_KV + c_v D_Barnett) p => negate!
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
    step_implicit_hht_src(
        grid,
        hht_alpha,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        hht_state,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        MechanicalMagneticSource::from_option(m_start, ani_mech),
        MechanicalMagneticSource::from_option(m_end, ani_mech),
        abl,
        pml,
        drives,
        thermal,
        t_start,
        dt,
        step_id,
        rtol,
        max_iters,
    )
}

/// Unified 3D implicit `HHT-alpha` step supporting SingleGrid/Multilayer sources,
/// exact viscoelastic Schur Jacobian consistency, and symmetric FDT Langevin velocity kicks.
#[allow(clippy::too_many_arguments)]
pub fn step_implicit_hht_src(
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
    src_start: MechanicalMagneticSource<'_>,
    src_end: MechanicalMagneticSource<'_>,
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
    let mut dummy_p = Vec::new();
    let mut dummy_p_valid = false;
    step_implicit_hht_v21(
        grid,
        hht_alpha,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        hht_state,
        &mut dummy_p,
        &mut dummy_p_valid,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        src_start,
        src_end,
        None,
        None,
        abl,
        pml,
        drives,
        thermal,
        t_start,
        dt,
        step_id,
        rtol,
        max_iters,
    )
}

/// v2.1 3D implicit `HHT-alpha` step supporting Barnett/EdH coupling, Nanson shape rotation,
/// and exact finite-`lambda_split` Augmented-Lagrangian Uzawa mixed `u-p` saddle-point solves
/// when `grid.use_mixed_up_incompressible && !PlaneStress2D`.
#[allow(clippy::too_many_arguments)]
pub fn step_implicit_hht_v21(
    grid: &StaggeredVirieuxGrid,
    hht_alpha: f64,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    hht_state: &mut ImplicitHhtState,
    cell_pressure: &mut Vec<f64>,
    cell_pressure_valid: &mut bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    src_start: MechanicalMagneticSource<'_>,
    src_end: MechanicalMagneticSource<'_>,
    dm_dt_start: Option<&[[f64; 3]]>,
    dm_dt_end: Option<&[[f64; 3]]>,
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
    let use_mixed_up = grid.use_mixed_up_incompressible && !is_ps2d;
    let barnett_active = grid.has_any_barnett;
    let nc = grid.cell_count();
    let nfx = grid.n_fx;
    let nfy = grid.n_fy;
    let nfz = grid.n_fz;
    let off_y = nfx as u64;
    let off_z = (nfx + nfy) as u64;

    let mut div_un = Vec::new();
    if use_mixed_up {
        if cell_pressure.len() != nc {
            cell_pressure.resize(nc, 0.0);
            *cell_pressure_valid = false;
        }
        grid.compute_cell_divergence(ux, uy, uz, &mut div_un);
        if !*cell_pressure_valid {
            for c in 0..nc {
                if let Some(mat) = grid.cell_material(c) {
                    cell_pressure[c] = -mat.lambda_split * div_un[c];
                } else {
                    cell_pressure[c] = 0.0;
                }
            }
            *cell_pressure_valid = true;
        }
    }
    let res_mode = if use_mixed_up {
        ElasticStiffnessMode::Reduced
    } else {
        ElasticStiffnessMode::Full
    };
    let lhs_mode = if use_mixed_up {
        ElasticStiffnessMode::AugmentedLagrangian
    } else {
        ElasticStiffnessMode::Full
    };
    let p_n_opt = use_mixed_up.then_some(cell_pressure.as_slice());

    // Exact piecewise-constant FDT Langevin mass-damping thermal force f_th over [t_n, t_{n+1}]:
    // f_th = (M / dt) * (dv_1 + dv_2) has Var(f_th) = 2 * M * eta_M * k_B * T / dt.
    // Adding f_th/M to a_n during predictor, f_th to RHS, and subtracting f_th/M from stored a_{n+1}
    // yields EXACT all-orders discrete equipartition E[0.5 M v^2] == 0.5 k_B T == E[0.5 u^T K u] for ANY dt!
    let mut f_th_x = vec![0.0_f64; nfx];
    let mut f_th_y = vec![0.0_f64; nfy];
    let mut f_th_z = vec![0.0_f64; nfz];
    if thermal.enabled {
        let inv_dt = 1.0 / dt;
        for (i, info) in grid.faces_x.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let dv1 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 1, i as u64);
                let dv2 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 2, i as u64);
                f_th_x[i] = info.mass * inv_dt * (dv1 + dv2);
            }
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let dv1 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 1, off_y + i as u64);
                let dv2 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 2, off_y + i as u64);
                f_th_y[i] = info.mass * inv_dt * (dv1 + dv2);
            }
        }
        if !is_ps2d {
            for (i, info) in grid.faces_z.iter().enumerate() {
                if info.active && !info.is_dirichlet {
                    let dv1 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 1, off_z + i as u64);
                    let dv2 = thermal.half_kick_velocity_impulse(info.thermal_mass_damping, info.mass, dt, step_id, 2, off_z + i as u64);
                    f_th_z[i] = info.mass * inv_dt * (dv1 + dv2);
                }
            }
        }
    }

    // The full interval force participates in the predictor and the solve, then is
    // removed from the stored acceleration before the next independent draw.
    thermal.add_normal_stress_force(grid, step_id, dt, [&mut f_th_x, &mut f_th_y, &mut f_th_z]);
    let deterministic = ThermalMechanicalBath::default();

    // 1. Evaluate residual force F^n = f^n - K u^n - C_KV v^n at t_start.
    let mut fn_x = vec![0.0_f64; nfx];
    let mut fn_y = vec![0.0_f64; nfy];
    let mut fn_z = vec![0.0_f64; nfz];
    evaluate_total_forces_v21(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        src_start,
        dm_dt_start,
        barnett_active,
        res_mode,
        p_n_opt,
        drives,
        pml,
        &deterministic,
        t_start,
        dt,
        step_id,
        false,
        true,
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
    for (i, info) in grid.faces_x.iter().enumerate() {
        let a_eff = if info.active && !info.is_dirichlet && info.mass > 0.0 {
            hht_state.ax[i] + f_th_x[i] / info.mass
        } else {
            hht_state.ax[i]
        };
        at_x[i] = -inv_b_dt * vx[i] - c_a * a_eff;
        vt_x[i] = c_v_v * vx[i] + c_v_a * a_eff;
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        let a_eff = if info.active && !info.is_dirichlet && info.mass > 0.0 {
            hht_state.ay[i] + f_th_y[i] / info.mass
        } else {
            hht_state.ay[i]
        };
        at_y[i] = -inv_b_dt * vy[i] - c_a * a_eff;
        vt_y[i] = c_v_v * vy[i] + c_v_a * a_eff;
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            let a_eff = if info.active && !info.is_dirichlet && info.mass > 0.0 {
                hht_state.az[i] + f_th_z[i] / info.mass
            } else {
                hht_state.az[i]
            };
            at_z[i] = -inv_b_dt * vz[i] - c_a * a_eff;
            vt_z[i] = c_v_v * vz[i] + c_v_a * a_eff;
        }
    }

    // 3. Evaluate F^{n+1}(u^n, v_tilde, m^{n+1}, t_start + dt).
    let t_end = t_start + dt;
    let mut fnp1_x = vec![0.0_f64; nfx];
    let mut fnp1_y = vec![0.0_f64; nfy];
    let mut fnp1_z = vec![0.0_f64; nfz];
    evaluate_total_forces_v21(
        grid,
        ux,
        uy,
        uz,
        &vt_x,
        &vt_y,
        &vt_z,
        src_end,
        dm_dt_end,
        barnett_active,
        res_mode,
        p_n_opt,
        drives,
        pml,
        &deterministic,
        t_end,
        dt,
        step_id,
        false,
        true,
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
            rhs_x[i] = (1.0 + alpha) * f1 - alpha * fn_x[i] + f_th_x[i] - info.mass * at_x[i];
        }
    }
    for (i, info) in grid.faces_y.iter().enumerate() {
        if info.active && !info.is_dirichlet {
            let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
            let f1 = fnp1_y[i] - info.mass * g_f * vt_y[i];
            rhs_y[i] = (1.0 + alpha) * f1 - alpha * fn_y[i] + f_th_y[i] - info.mass * at_y[i];
        }
    }
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if info.active && !info.is_dirichlet {
                let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
                let f1 = fnp1_z[i] - info.mass * g_f * vt_z[i];
                rhs_z[i] = (1.0 + alpha) * f1 - alpha * fn_z[i] + f_th_z[i] - info.mass * at_z[i];
            }
        }
    }

    // 4. Solve SPD system A_HHT * du = rhs (or mixed u-p Augmented-Lagrangian Uzawa when incompressible).
    let c_k = 1.0 + alpha;
    let c_v = gamma * (1.0 + alpha) / (beta * dt);
    let (kdiag_x, kdiag_y, kdiag_z) = grid.approximate_stiffness_diagonal_mode(lhs_mode);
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

    if use_mixed_up {
        let mut r_p0 = vec![0.0_f64; nc];
        let mut rp0_norm2 = 0.0_f64;
        for c in 0..nc {
            if let Some(mat) = grid.cell_material(c) {
                r_p0[c] = -(cell_pressure[c] / mat.lambda_split + div_un[c]);
                rp0_norm2 += r_p0[c] * r_p0[c];
            }
        }
        let mut dp = vec![0.0_f64; nc];
        if rhs_norm > 1.0e-300 || rp0_norm2.sqrt() > 1.0e-300 {
            let mut dp_eff = vec![0.0_f64; nc];
            let mut q_rhs = vec![0.0_f64; nc];
            let mut div_du = vec![0.0_f64; nc];
            let mut bx_sw = vec![0.0_f64; nfx];
            let mut by_sw = vec![0.0_f64; nfy];
            let mut bz_sw = vec![0.0_f64; nfz];
            let mut rx = vec![0.0_f64; nfx];
            let mut ry = vec![0.0_f64; nfy];
            let mut rz = vec![0.0_f64; nfz];
            let mut zx = vec![0.0_f64; nfx];
            let mut zy = vec![0.0_f64; nfy];
            let mut zz = vec![0.0_f64; nfz];
            let mut px = vec![0.0_f64; nfx];
            let mut py = vec![0.0_f64; nfy];
            let mut pz = vec![0.0_f64; nfz];
            let mut apx = vec![0.0_f64; nfx];
            let mut apy = vec![0.0_f64; nfy];
            let mut apz = vec![0.0_f64; nfz];
            let mut ghost_tmp = vec![0.0_f64; grid.ghost_edges.len()];

            let inner_rtol = (rtol * 0.1).clamp(1.0e-14, 1.0e-11);
            let outer_rtol = rtol.clamp(1.0e-14, 1.0e-5);
            let max_uzawa = 128usize;
            let mut total_iters = 0usize;
            let mut last_rel = 1.0_f64;
            let max_pcg = max_iters.max(64);

            for sweep in 0..max_uzawa {
                for c in 0..nc {
                    if let Some(mat) = grid.cell_material(c) {
                        dp_eff[c] = (1.0 - mat.gamma_al / mat.lambda_split) * dp[c];
                        q_rhs[c] = dp_eff[c] + mat.gamma_al * r_p0[c];
                    } else {
                        dp_eff[c] = 0.0;
                        q_rhs[c] = 0.0;
                    }
                }
                bx_sw.copy_from_slice(&rhs_x);
                by_sw.copy_from_slice(&rhs_y);
                bz_sw.copy_from_slice(&rhs_z);
                add_cell_pressure_force(grid, &q_rhs, c_k, &mut bx_sw, &mut by_sw, &mut bz_sw);
                let sw_norm = (bx_sw.iter().map(|v| v * v).sum::<f64>()
                    + by_sw.iter().map(|v| v * v).sum::<f64>()
                    + bz_sw.iter().map(|v| v * v).sum::<f64>())
                .sqrt();

                if sw_norm > 1.0e-300 {
                    // Warm-start residual r = b_sw - A_AL * du
                    if sweep > 0 {
                        apply_linear_stiffness_viscous_action_mode(
                            grid,
                            &dux,
                            &duy,
                            &duz,
                            c_k,
                            c_v,
                            src_end,
                            ElasticStiffnessMode::AugmentedLagrangian,
                            scratch,
                            &mut ghost_tmp,
                            &mut apx,
                            &mut apy,
                            &mut apz,
                        )?;
                        for (i, info) in grid.faces_x.iter().enumerate() {
                            if info.active && !info.is_dirichlet {
                                let g_f = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
                                rx[i] = bx_sw[i] - (apx[i] + (inv_b_dt2 + c_v * g_f) * info.mass * dux[i]);
                            } else {
                                rx[i] = 0.0;
                            }
                        }
                        for (i, info) in grid.faces_y.iter().enumerate() {
                            if info.active && !info.is_dirichlet {
                                let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
                                ry[i] = by_sw[i] - (apy[i] + (inv_b_dt2 + c_v * g_f) * info.mass * duy[i]);
                            } else {
                                ry[i] = 0.0;
                            }
                        }
                        for (i, info) in grid.faces_z.iter().enumerate() {
                            if info.active && !info.is_dirichlet {
                                let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
                                rz[i] = bz_sw[i] - (apz[i] + (inv_b_dt2 + c_v * g_f) * info.mass * duz[i]);
                            } else {
                                rz[i] = 0.0;
                            }
                        }
                    } else {
                        rx.copy_from_slice(&bx_sw);
                        ry.copy_from_slice(&by_sw);
                        rz.copy_from_slice(&bz_sw);
                    }

                    let r_init = (rx.iter().map(|v| v * v).sum::<f64>()
                        + ry.iter().map(|v| v * v).sum::<f64>()
                        + rz.iter().map(|v| v * v).sum::<f64>())
                    .sqrt();
                    if r_init > inner_rtol * sw_norm {
                        let mut rz_dot = 0.0_f64;
                        for i in 0..nfx {
                            zx[i] = inv_m_x[i] * rx[i];
                            px[i] = zx[i];
                            rz_dot += rx[i] * zx[i];
                        }
                        for i in 0..nfy {
                            zy[i] = inv_m_y[i] * ry[i];
                            py[i] = zy[i];
                            rz_dot += ry[i] * zy[i];
                        }
                        for i in 0..nfz {
                            zz[i] = inv_m_z[i] * rz[i];
                            pz[i] = zz[i];
                            rz_dot += rz[i] * zz[i];
                        }
                        for _it in 1..=max_pcg {
                            total_iters += 1;
                            apply_linear_stiffness_viscous_action_mode(
                                grid,
                                &px,
                                &py,
                                &pz,
                                c_k,
                                c_v,
                                src_end,
                                ElasticStiffnessMode::AugmentedLagrangian,
                                scratch,
                                &mut ghost_tmp,
                                &mut apx,
                                &mut apy,
                                &mut apz,
                            )?;
                            for (i, info) in grid.faces_x.iter().enumerate() {
                                if info.active && !info.is_dirichlet {
                                    let g_f = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
                                    apx[i] += (inv_b_dt2 + c_v * g_f) * info.mass * px[i];
                                } else {
                                    apx[i] = 0.0;
                                }
                            }
                            for (i, info) in grid.faces_y.iter().enumerate() {
                                if info.active && !info.is_dirichlet {
                                    let g_f = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
                                    apy[i] += (inv_b_dt2 + c_v * g_f) * info.mass * py[i];
                                } else {
                                    apy[i] = 0.0;
                                }
                            }
                            for (i, info) in grid.faces_z.iter().enumerate() {
                                if info.active && !info.is_dirichlet {
                                    let g_f = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
                                    apz[i] += (inv_b_dt2 + c_v * g_f) * info.mass * pz[i];
                                } else {
                                    apz[i] = 0.0;
                                }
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
                            for i in 0..nfz {
                                duz[i] += alpha_cg * pz[i];
                                rz[i] -= alpha_cg * apz[i];
                                r_norm2 += rz[i] * rz[i];
                            }
                            if r_norm2.sqrt() <= inner_rtol * sw_norm {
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
                            for i in 0..nfz {
                                zz[i] = inv_m_z[i] * rz[i];
                                rz_new += rz[i] * zz[i];
                            }
                            let beta_cg = rz_new / rz_dot.max(1.0e-300);
                            rz_dot = rz_new;
                            for i in 0..nfx {
                                px[i] = zx[i] + beta_cg * px[i];
                            }
                            for i in 0..nfy {
                                py[i] = zy[i] + beta_cg * py[i];
                            }
                            for i in 0..nfz {
                                pz[i] = zz[i] + beta_cg * pz[i];
                            }
                        }
                    }
                }

                // Exact finite-lambda Uzawa pressure update & constraint residual check.
                grid.compute_cell_divergence(&dux, &duy, &duz, &mut div_du);
                let mut dp_diff2 = 0.0_f64;
                let mut dp_norm2 = 0.0_f64;
                let mut rp_err2 = 0.0_f64;
                let mut rp_scale2 = 0.0_f64;
                for c in 0..nc {
                    if let Some(mat) = grid.cell_material(c) {
                        let dp_new = dp_eff[c] + mat.gamma_al * (r_p0[c] - div_du[c]);
                        let ddiff = dp_new - dp[c];
                        dp_diff2 += ddiff * ddiff;
                        dp[c] = dp_new;
                        dp_norm2 += dp_new * dp_new;
                        let rp = dp_new / mat.lambda_split + div_du[c] - r_p0[c];
                        rp_err2 += rp * rp;
                        let s_c = (dp_new / mat.mu_eff).abs().max(div_du[c].abs()).max(r_p0[c].abs());
                        rp_scale2 += s_c * s_c;
                    }
                }
                let h_min = grid.cell_m[0].min(grid.cell_m[1]).min(grid.cell_m[2]).max(1.0e-30);
                let du_norm = (dux.iter().map(|&v| v * v).sum::<f64>()
                    + duy.iter().map(|&v| v * v).sum::<f64>()
                    + duz.iter().map(|&v| v * v).sum::<f64>())
                .sqrt();
                let eps_norm_floor = du_norm / h_min;
                let p_norm_floor = grid.mu_ref * eps_norm_floor;
                let dp_scale = dp_norm2.sqrt();
                let dp_denom = if dp_scale <= 1.0e-6 * p_norm_floor {
                    p_norm_floor
                } else {
                    dp_scale
                }
                .max(grid.mu_ref * 1.0e-30);
                let rp_scale = rp_scale2.sqrt();
                let rp_denom = if rp_scale <= 1.0e-6 * eps_norm_floor {
                    eps_norm_floor
                } else {
                    rp_scale
                }
                .max(1.0e-30);
                let rel_dp = if dp_diff2 == 0.0 {
                    0.0
                } else {
                    dp_diff2.sqrt() / dp_denom
                };
                let rel_rp = if rp_err2 == 0.0 {
                    0.0
                } else {
                    rp_err2.sqrt() / rp_denom
                };
                last_rel = rel_dp.max(rel_rp);
                if last_rel <= outer_rtol {
                    break;
                }
            }
            for c in 0..nc {
                if grid.material_id_mask[c] != 0 {
                    cell_pressure[c] += dp[c];
                }
            }
            hht_state.last_pcg_iters = total_iters;
            hht_state.last_rel_residual = last_rel;
            if !last_rel.is_finite() || last_rel > (rtol * 1.0e3).max(1.0e-6) {
                return Err(EngineError::new(format!(
                    "ImplicitHht mixed u-p Uzawa failed to converge: rel_res={last_rel:.3e} > {rtol:.3e} after {total_iters} inner PCG iters"
                )));
            }
        } else {
            hht_state.last_pcg_iters = 0;
            hht_state.last_rel_residual = 0.0;
        }
    } else if rhs_norm > 1.0e-300 {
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
            apply_linear_stiffness_viscous_action_mode(
                grid,
                &px,
                &py,
                &pz,
                c_k,
                c_v,
                src_end,
                ElasticStiffnessMode::Full,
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

    // Remove piecewise-constant interval force f_th from stored deterministic acceleration a_{n+1}^{det}
    // so step n+1 does not correlate with step n's thermal force.
    if thermal.enabled {
        for (i, info) in grid.faces_x.iter().enumerate() {
            if info.active && !info.is_dirichlet && info.mass > 0.0 {
                hht_state.ax[i] -= f_th_x[i] / info.mass;
            }
        }
        for (i, info) in grid.faces_y.iter().enumerate() {
            if info.active && !info.is_dirichlet && info.mass > 0.0 {
                hht_state.ay[i] -= f_th_y[i] / info.mass;
            }
        }
        if !is_ps2d {
            for (i, info) in grid.faces_z.iter().enumerate() {
                if info.active && !info.is_dirichlet && info.mass > 0.0 {
                    hht_state.az[i] -= f_th_z[i] / info.mass;
                }
            }
        }
    }

    // 6. Refresh consistent ghost closure & commit BDF2/PML history at t_end.
    let mut dummy_fx = vec![0.0; nfx];
    let mut dummy_fy = vec![0.0; nfy];
    let mut dummy_fz = vec![0.0; nfz];
    let p_np1_opt = use_mixed_up.then_some(cell_pressure.as_slice());
    evaluate_total_forces_v21(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        src_end,
        dm_dt_end,
        barnett_active,
        res_mode,
        p_np1_opt,
        drives,
        pml,
        &deterministic,
        t_end,
        dt,
        step_id,
        true,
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
