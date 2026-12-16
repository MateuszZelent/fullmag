//! Symplectic Velocity-Verlet (`Kick-Drift-Kick`), Kelvin–Mandel explicit CFL
//! estimation, and FSAL-preserving Stage-Synchronized Predictor–Corrector
//! Hermite Multirate coupling (`03` §3.2, `0710` §3.1).

use fullmag_ir::FdmMechanicalLayoutIR;

use crate::EngineError;

use super::absorbers_and_drives::{
    AcousticDriveEvaluator, AdeCfsPmlEngine, AdeCfsPmlState, PerObjectAblDamping,
    ThermalMechanicalBath,
};
use super::boundary_closure::{
    solve_boundary_ghost_closure_v21, Bdf2SurfaceHistory, DynamicGhostTractions,
    GhostClosureConfig, ViscoelasticGhostStep,
};
use super::piezo::PiezoEvalState;
use super::staggered_grid::{
    CellMagneticAnisotropy, ElasticStiffnessMode, MechanicalMagneticSource, StaggeredVirieuxGrid,
};

/// Compute the certified explicit Verlet CFL timestep `dt_cfl` [s] from grid spacing
/// and lab-frame Kelvin–Mandel wave speeds / kinematic viscosities (`03` §3.1).
pub fn compute_explicit_cfl_s(grid: &StaggeredVirieuxGrid, cfl_safety: f64) -> f64 {
    let inv_h2 = if grid.layout == FdmMechanicalLayoutIR::PlaneStress2D {
        1.0 / (grid.cell_m[0] * grid.cell_m[0]) + 1.0 / (grid.cell_m[1] * grid.cell_m[1])
    } else {
        1.0 / (grid.cell_m[0] * grid.cell_m[0])
            + 1.0 / (grid.cell_m[1] * grid.cell_m[1])
            + 1.0 / (grid.cell_m[2] * grid.cell_m[2])
    };
    let inv_h = inv_h2.sqrt().max(1.0e-30);
    let mut dt_min = f64::INFINITY;
    for mat in &grid.materials {
        let mut v = mat.v_max.max(1.0e-30);
        if let Some(pz) = &mat.piezoelectric {
            if mat.density > 0.0 {
                // Account for piezoelectric stiffening C^D = C^E + e^T (eps^S)^{-1} e in explicit CFL bound.
                let mut max_diag = 0.0_f64;
                for a in 0..3 {
                    let eps_aa = pz.eps_s[a][a].max(1.0e-30);
                    for i in 0..6 {
                        let c_d_ii = mat.c_lab[i][i] + (pz.e_voigt[a][i] * pz.e_voigt[a][i]) / eps_aa;
                        max_diag = max_diag.max(c_d_ii);
                    }
                }
                v = v.max((max_diag / mat.density).max(0.0).sqrt());
            }
        }
        let dt_hyp = 1.0 / (v * inv_h);
        let dt_mat = if mat.nu_max > 0.0 {
            let dt_par = 1.0 / (2.0 * mat.nu_max * inv_h2);
            let zeta = dt_hyp / dt_par;
            dt_hyp * ((1.0 + zeta * zeta).sqrt() - zeta)
        } else {
            dt_hyp
        };
        dt_min = dt_min.min(dt_mat);
    }
    let dt_bulk = if !dt_min.is_finite() || dt_min <= 0.0 {
        1.0e-15
    } else {
        cfl_safety.clamp(0.05, 0.99) * dt_min
    };
    super::v22_mechanics::refine_cfl_for_schoenberg(grid, dt_bulk, cfl_safety)
}

/// Compute horizontal `(x, y)` IMEX-z HEVI CFL timestep [s] when the vertical `z` stiffness
/// and Kelvin–Voigt viscosity are treated implicitly (independent of `dz`).
pub fn compute_imex_z_cfl_s(grid: &StaggeredVirieuxGrid, cfl_safety: f64) -> f64 {
    let inv_h_xy2 = 1.0 / (grid.cell_m[0] * grid.cell_m[0])
        + 1.0 / (grid.cell_m[1] * grid.cell_m[1]);
    let inv_h_xy = inv_h_xy2.sqrt().max(1.0e-30);
    let mut dt_min = f64::INFINITY;
    for mat in &grid.materials {
        let v = mat.v_max.max(1.0e-30);
        let dt_hyp = 1.0 / (v * inv_h_xy);
        let dt_mat = if mat.nu_max > 0.0 {
            let dt_par = 1.0 / (2.0 * mat.nu_max * inv_h_xy2);
            let zeta = dt_hyp / dt_par;
            dt_hyp * ((1.0 + zeta * zeta).sqrt() - zeta)
        } else {
            dt_hyp
        };
        dt_min = dt_min.min(dt_mat);
    }
    if !dt_min.is_finite() || dt_min <= 0.0 {
        1.0e-15
    } else {
        cfl_safety.clamp(0.05, 0.99) * dt_min
    }
}

/// Reusable scratch buffers for force evaluation on `StaggeredVirieuxGrid`.
#[derive(Debug, Clone, Default)]
pub struct ForceEvalScratch {
    pub static_load_potential_j: f64,
    pub edge_eps: [Vec<f64>; 3],
    pub edge_omega: [Vec<f64>; 3],
    pub edge_edot: [Vec<f64>; 3],
    pub edge_odot: [Vec<f64>; 3],
    pub cell_e_voigt: Vec<[f64; 6]>,
    pub cell_omega: Vec<[f64; 3]>,
    pub cell_edot_voigt: Vec<[f64; 6]>,
    pub cell_odot: Vec<[f64; 3]>,
    pub cell_mel_sym: Vec<[f64; 6]>,
    pub cell_mel_rot: Vec<[f64; 3]>,
    pub cell_omega_lat: Vec<[f64; 3]>,
    pub cell_edh_rot: Vec<[f64; 3]>,
    pub cell_drive_stress: Vec<[f64; 6]>,
    pub cell_drv_piezo: Vec<[f64; 6]>,
    pub piezo_state: PiezoEvalState,
    pub ghost_tractions: DynamicGhostTractions,
    pub cell_sigma_norm: Vec<[f64; 3]>,
    pub edge_sigma_sym: [Vec<f64>; 3],
    pub edge_sigma_rot: [Vec<f64>; 3],
}

impl ForceEvalScratch {
    pub fn ensure_sizes(&mut self, grid: &StaggeredVirieuxGrid) {
        let nc = grid.cell_count();
        if self.cell_e_voigt.len() != nc {
            self.cell_e_voigt.resize(nc, [0.0; 6]);
            self.cell_omega.resize(nc, [0.0; 3]);
            self.cell_edot_voigt.resize(nc, [0.0; 6]);
            self.cell_odot.resize(nc, [0.0; 3]);
            self.cell_mel_sym.resize(nc, [0.0; 6]);
            self.cell_mel_rot.resize(nc, [0.0; 3]);
            self.cell_omega_lat.resize(nc, [0.0; 3]);
            self.cell_edh_rot.resize(nc, [0.0; 3]);
            self.cell_sigma_norm.resize(nc, [0.0; 3]);
        }
        if grid.piezo.is_some() && self.cell_drv_piezo.len() != nc {
            self.cell_drv_piezo.resize(nc, [0.0; 6]);
        }
        for fam in 0..3 {
            let ne = grid.edges[fam].len();
            if self.edge_eps[fam].len() != ne {
                self.edge_eps[fam].resize(ne, 0.0);
                self.edge_omega[fam].resize(ne, 0.0);
                self.edge_edot[fam].resize(ne, 0.0);
                self.edge_odot[fam].resize(ne, 0.0);
                self.edge_sigma_sym[fam].resize(ne, 0.0);
                self.edge_sigma_rot[fam].resize(ne, 0.0);
            }
        }
    }
}

/// Evaluate total staggered forces `F_tot = -dU_elim/du + F_visc + F_ext(t)` on all active faces.
/// Also solves and updates `ghost_eps` (using viscoelastic `BDF2`/`BDF1` when `eta > 0`),
/// optionally advancing `bdf2_history` and `pml_state`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_total_forces(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    m_mech: Option<&[[f64; 3]]>,
    ani_mech: Option<&[CellMagneticAnisotropy]>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    dt_visc_pml: f64,
    step_id: u64,
    advance_history: bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    fx_out: &mut [f64],
    fy_out: &mut [f64],
    fz_out: &mut [f64],
) -> Result<(), EngineError> {
    evaluate_total_forces_ex(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        MechanicalMagneticSource::from_option(m_mech, ani_mech),
        drives,
        pml,
        thermal,
        t_s,
        dt_visc_pml,
        step_id,
        advance_history,
        true,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        fx_out,
        fy_out,
        fz_out,
    )
}

/// Extended total-force evaluation accepting unified SingleGrid/Multilayer magnetic sources
/// and optional `use_viscous_bdf2` switch (`false` lets `IMEX-z HEVI` compute pure elastic
/// forces without mutating `bdf2_hist` with zero velocities).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_total_forces_ex(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    dt_visc_pml: f64,
    step_id: u64,
    advance_history: bool,
    use_viscous_bdf2: bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    fx_out: &mut [f64],
    fy_out: &mut [f64],
    fz_out: &mut [f64],
) -> Result<(), EngineError> {
    evaluate_total_forces_v21(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        mag_src,
        None,
        false,
        ElasticStiffnessMode::Full,
        None,
        drives,
        pml,
        thermal,
        t_s,
        dt_visc_pml,
        step_id,
        advance_history,
        use_viscous_bdf2,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        fx_out,
        fy_out,
        fz_out,
    )
}

/// v2.1 total-force evaluation adding Nanson shape-rotation stress, reciprocal
/// Barnett/Einstein–de Haas antisymmetric stress (`include_barnett_edh`), and
/// volumetric–deviatoric `stiffness_mode` + mixed cell pressure `cell_pressure`.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_total_forces_v21(
    grid: &StaggeredVirieuxGrid,
    ux: &[f64],
    uy: &[f64],
    uz: &[f64],
    vx: &[f64],
    vy: &[f64],
    vz: &[f64],
    mag_src: MechanicalMagneticSource<'_>,
    dm_dt_mech: Option<&[[f64; 3]]>,
    include_barnett_edh: bool,
    stiffness_mode: ElasticStiffnessMode,
    cell_pressure: Option<&[f64]>,
    drives: &AcousticDriveEvaluator,
    pml: &AdeCfsPmlEngine,
    thermal: &ThermalMechanicalBath,
    t_s: f64,
    dt_visc_pml: f64,
    step_id: u64,
    advance_history: bool,
    use_viscous_bdf2: bool,
    ghost_eps: &mut Vec<f64>,
    bdf2_hist: &mut Bdf2SurfaceHistory,
    pml_state: &mut AdeCfsPmlState,
    scratch: &mut ForceEvalScratch,
    fx_out: &mut [f64],
    fy_out: &mut [f64],
    fz_out: &mut [f64],
) -> Result<(), EngineError> {
    scratch.ensure_sizes(grid);
    let nc = grid.cell_count();
    let ng = grid.ghost_edges.len();

    // 1. Evaluate dynamic acoustic drives & Kelvin–Voigt thermal stresses.
    drives.eval_stresses_and_tractions(
        t_s,
        nc,
        ng,
        &mut scratch.cell_drive_stress,
        &mut scratch.ghost_tractions,
    )?;
    // One stationary stochastic stress realization per time interval. HHT needs the
    // same force at both RHS endpoints, even when BDF2/PML history is read-only.
    if thermal.enabled && thermal.has_kv_noise && dt_visc_pml > 0.0 {
        if scratch.cell_drive_stress.is_empty() {
            scratch.cell_drive_stress.resize(nc, [0.0; 6]);
            scratch.cell_drive_stress.fill([0.0; 6]);
        }
        thermal.add_kelvin_voigt_thermal_stress(grid, step_id, dt_visc_pml, &mut scratch.cell_drive_stress);
    }
    let cell_drv_opt = (!scratch.cell_drive_stress.is_empty()).then_some(scratch.cell_drive_stress.as_slice());
    let dyn_tr_opt = drives.has_ghost_tractions.then_some(&scratch.ghost_tractions);

    // 1b. Precompute reciprocal Barnett / Einstein–de Haas stress when active.
    let barnett_edh_active = include_barnett_edh && grid.has_any_barnett && mag_src.is_some();
    if barnett_edh_active {
        grid.compute_cell_omega_lat(vx, vy, vz, None, &mut scratch.cell_omega_lat);
        for c in 0..nc {
            scratch.cell_edh_rot[c] =
                mag_src.cell_barnett_edh_stress(grid, c, dm_dt_mech, scratch.cell_omega_lat[c]);
        }
    }
    let edh_opt = barnett_edh_active.then_some(scratch.cell_edh_rot.as_slice());

    // 2. Solve boundary ghost closure (exact static or L-stable BDF2 viscoelastic + LK shear impedance).
    let visc_dt = if use_viscous_bdf2 && grid.has_any_viscosity && dt_visc_pml > 0.0 {
        dt_visc_pml
    } else {
        0.0
    };
    let visc_step = (visc_dt > 0.0 || grid.has_any_shear_impedance).then_some(ViscoelasticGhostStep {
        dt: visc_dt,
        history: bdf2_hist,
        vx,
        vy,
        vz,
    });
    let _diag = solve_boundary_ghost_closure_v21(
        grid,
        ux,
        uy,
        uz,
        mag_src,
        edh_opt,
        cell_drv_opt,
        dyn_tr_opt,
        visc_step.as_ref(),
        true,
        false,
        GhostClosureConfig {
            stiffness_mode,
            ..GhostClosureConfig::default()
        },
        ghost_eps,
    )?;

    // 3. Edge & cell kinematics for u (with ADE-CFS-PML coordinate stretching).
    let pml_active = pml.enabled && pml_state.enabled;
    let defer_pml_commit = pml_active && advance_history && grid.piezo.is_some() && ng > 0;
    let pml_step_advance = advance_history && !defer_pml_commit;

    grid.compute_edge_kinematics(
        ux,
        uy,
        uz,
        ghost_eps,
        false,
        &mut scratch.edge_eps,
        &mut scratch.edge_omega,
    );
    if pml_active {
        pml.stretch_edge_kinematics(
            grid,
            ux,
            uy,
            uz,
            &mut scratch.edge_eps,
            &mut scratch.edge_omega,
            pml_state,
            dt_visc_pml,
            pml_step_advance,
        );
    }
    grid.compute_cell_strains_and_rotations(
        ux,
        uy,
        uz,
        &scratch.edge_eps,
        &scratch.edge_omega,
        &mut scratch.cell_e_voigt,
        &mut scratch.cell_omega,
    );
    if pml_active {
        pml.stretch_cell_normal_strains(
            grid,
            &mut scratch.cell_e_voigt,
            pml_state,
            dt_visc_pml,
            pml_step_advance,
        );
    }

    // 3b. Coupled quasi-electrostatic piezoelectric Gauss solve + exact free-surface ghost closure.
    let cell_drv_final_opt = if let Some(piezo) = &grid.piezo {
        piezo.solve_for_strain(grid, &scratch.cell_e_voigt, t_s, false, &mut scratch.piezo_state)?;
        let merge_drv_piezo = |drv: &[[f64; 6]], sig_p: &[[f64; 6]], out: &mut [[f64; 6]]| {
            let has_drv = !drv.is_empty();
            for c in 0..nc {
                for a in 0..6 {
                    out[c][a] = (if has_drv { drv[c][a] } else { 0.0 }) + sig_p[c][a];
                }
            }
        };
        merge_drv_piezo(
            &scratch.cell_drive_stress,
            &scratch.piezo_state.sigma_piezo,
            &mut scratch.cell_drv_piezo,
        );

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
            for _iter in 0..64 {
                prev_ghost.copy_from_slice(ghost_eps);
                let _ = solve_boundary_ghost_closure_v21(
                    grid,
                    ux,
                    uy,
                    uz,
                    mag_src,
                    edh_opt,
                    Some(scratch.cell_drv_piezo.as_slice()),
                    dyn_tr_opt,
                    visc_step.as_ref(),
                    true,
                    false,
                    GhostClosureConfig {
                        stiffness_mode,
                        ..GhostClosureConfig::default()
                    },
                    ghost_eps,
                )?;
                let mut max_dg = 0.0_f64;
                let mut max_g = 0.0_f64;
                for g in 0..ng {
                    max_dg = max_dg.max((ghost_eps[g] - prev_ghost[g]).abs());
                    max_g = max_g.max(ghost_eps[g].abs());
                }
                grid.compute_edge_kinematics(
                    ux,
                    uy,
                    uz,
                    ghost_eps,
                    false,
                    &mut scratch.edge_eps,
                    &mut scratch.edge_omega,
                );
                if pml_active {
                    pml.stretch_edge_kinematics(
                        grid,
                        ux,
                        uy,
                        uz,
                        &mut scratch.edge_eps,
                        &mut scratch.edge_omega,
                        pml_state,
                        dt_visc_pml,
                        false,
                    );
                }
                grid.compute_cell_strains_and_rotations(
                    ux,
                    uy,
                    uz,
                    &scratch.edge_eps,
                    &scratch.edge_omega,
                    &mut scratch.cell_e_voigt,
                    &mut scratch.cell_omega,
                );
                if pml_active {
                    pml.stretch_cell_normal_strains(
                        grid,
                        &mut scratch.cell_e_voigt,
                        pml_state,
                        dt_visc_pml,
                        false,
                    );
                }
                piezo.solve_for_strain(
                    grid,
                    &scratch.cell_e_voigt,
                    t_s,
                    false,
                    &mut scratch.piezo_state,
                )?;
                merge_drv_piezo(
                    &scratch.cell_drive_stress,
                    &scratch.piezo_state.sigma_piezo,
                    &mut scratch.cell_drv_piezo,
                );
                if max_dg <= 1.0e-15 * (max_g + 1.0e-18) {
                    break;
                }
            }
        }
        if defer_pml_commit {
            grid.compute_edge_kinematics(
                ux,
                uy,
                uz,
                ghost_eps,
                false,
                &mut scratch.edge_eps,
                &mut scratch.edge_omega,
            );
            pml.stretch_edge_kinematics(
                grid,
                ux,
                uy,
                uz,
                &mut scratch.edge_eps,
                &mut scratch.edge_omega,
                pml_state,
                dt_visc_pml,
                true,
            );
            grid.compute_cell_strains_and_rotations(
                ux,
                uy,
                uz,
                &scratch.edge_eps,
                &scratch.edge_omega,
                &mut scratch.cell_e_voigt,
                &mut scratch.cell_omega,
            );
            pml.stretch_cell_normal_strains(
                grid,
                &mut scratch.cell_e_voigt,
                pml_state,
                dt_visc_pml,
                true,
            );
        }
        Some(scratch.cell_drv_piezo.as_slice())
    } else {
        cell_drv_opt
    };

    // 4. Optional velocity kinematics for Kelvin–Voigt viscosity (using BDF2/BDF1 rate on ghost edges!).
    let (cell_edot_opt, edge_edot_opt) = if use_viscous_bdf2 && grid.has_any_viscosity {
        // Construct ghost strain-rate from BDF2/BDF1 on ghost edges for consistent viscous stress.
        let mut ghost_edot = vec![0.0_f64; ng];
        if dt_visc_pml > 0.0 && bdf2_hist.eps_n.len() == ng {
            let use_bdf2 = bdf2_hist.can_use_bdf2(dt_visc_pml);
            for g in 0..ng {
                ghost_edot[g] = if use_bdf2 {
                    (3.0 * ghost_eps[g] - 4.0 * bdf2_hist.eps_n[g] + bdf2_hist.eps_nm1[g])
                        / (2.0 * dt_visc_pml)
                } else {
                    (ghost_eps[g] - bdf2_hist.eps_n[g]) / dt_visc_pml
                };
            }
        }
        grid.compute_edge_kinematics(
            vx,
            vy,
            vz,
            &ghost_edot,
            true,
            &mut scratch.edge_edot,
            &mut scratch.edge_odot,
        );
        grid.compute_cell_strains_and_rotations(
            vx,
            vy,
            vz,
            &scratch.edge_edot,
            &scratch.edge_odot,
            &mut scratch.cell_edot_voigt,
            &mut scratch.cell_odot,
        );
        (
            Some(scratch.cell_edot_voigt.as_slice()),
            Some(&scratch.edge_edot),
        )
    } else {
        (None, None)
    };

    if advance_history && use_viscous_bdf2 && grid.has_any_viscosity && dt_visc_pml > 0.0 {
        bdf2_hist.commit(ghost_eps, dt_visc_pml);
    }

    // 5. Magnetoelastic symmetric + Melcher O(omega^2) + Nanson shape-rotation + Barnett/EdH stresses.
    scratch.cell_mel_sym.fill([0.0; 6]);
    scratch.cell_mel_rot.fill([0.0; 3]);
    if mag_src.is_some() {
        for c in 0..nc {
            let Some(mat) = grid.cell_material(c) else {
                continue;
            };
            if !mat.is_ferromagnet {
                continue;
            }
            scratch.cell_mel_sym[c] = mag_src.cell_symmetric_mel_stress(grid, c);
            if mat.include_lattice_rotation && grid.include_lattice_rotation {
                let (_, s_rot) = mag_src.cell_melcher_rotational(grid, c, scratch.cell_omega[c]);
                scratch.cell_mel_rot[c] = s_rot;
            }
            if mat.include_shape_rotation && grid.has_any_shape_rotation {
                let (_, ss, sr) = mag_src.cell_shape_rotation(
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
            if barnett_edh_active {
                scratch.cell_mel_rot[c][0] += scratch.cell_edh_rot[c][0];
                scratch.cell_mel_rot[c][1] += scratch.cell_edh_rot[c][1];
                scratch.cell_mel_rot[c][2] += scratch.cell_edh_rot[c][2];
            }
        }
    }

    // 6. Total stresses & force assembly + ADE-CFS-PML stress divergence + dynamic drives.
    grid.compute_stresses_from_kinematics_mode(
        &scratch.cell_e_voigt,
        cell_edot_opt,
        &scratch.edge_eps,
        edge_edot_opt,
        &scratch.cell_mel_sym,
        &scratch.cell_mel_rot,
        cell_drv_final_opt,
        true,
        stiffness_mode,
        cell_pressure,
        &mut scratch.cell_sigma_norm,
        &mut scratch.edge_sigma_sym,
        &mut scratch.edge_sigma_rot,
    );
    grid.assemble_forces_from_stresses(
        &scratch.cell_sigma_norm,
        &scratch.edge_sigma_sym,
        &scratch.edge_sigma_rot,
        true,
        fx_out,
        fy_out,
        fz_out,
    );
    if pml.enabled && pml_state.enabled {
        pml.apply_stress_divergence_pml(
            grid,
            &scratch.cell_sigma_norm,
            &scratch.edge_sigma_sym,
            &scratch.edge_sigma_rot,
            fx_out,
            fy_out,
            fz_out,
            pml_state,
            dt_visc_pml,
            advance_history,
        );
    }
    drives.add_face_forces(grid, &scratch.ghost_tractions, t_s, fx_out, fy_out, fz_out)?;
    Ok(())
}

/// Execute ONE symplectic Velocity-Verlet substep (`Kick - Drift - Kick`) with
/// Crank–Nicolson mass/ABL/impedance damping and exact discrete FDT Langevin half-kicks.
#[allow(clippy::too_many_arguments)]
pub fn step_verlet_substep(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    fx_cache: &mut [f64],
    fy_cache: &mut [f64],
    fz_cache: &mut [f64],
    forces_valid: &mut bool,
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
) -> Result<(), EngineError> {
    step_verlet_substep_src(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        fx_cache,
        fy_cache,
        fz_cache,
        forces_valid,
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
    )
}

/// Unified Velocity-Verlet substep supporting SingleGrid and exact Multilayer magnetic sources.
#[allow(clippy::too_many_arguments)]
pub fn step_verlet_substep_src(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    fx_cache: &mut [f64],
    fy_cache: &mut [f64],
    fz_cache: &mut [f64],
    forces_valid: &mut bool,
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
) -> Result<(), EngineError> {
    step_verlet_substep_v21(
        grid,
        ux,
        uy,
        uz,
        vx,
        vy,
        vz,
        fx_cache,
        fy_cache,
        fz_cache,
        forces_valid,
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
    )
}

/// v2.1 Velocity-Verlet substep supporting Barnett / Einstein–de Haas `dm_dt` coupling.
#[allow(clippy::too_many_arguments)]
pub fn step_verlet_substep_v21(
    grid: &StaggeredVirieuxGrid,
    ux: &mut [f64],
    uy: &mut [f64],
    uz: &mut [f64],
    vx: &mut [f64],
    vy: &mut [f64],
    vz: &mut [f64],
    fx_cache: &mut [f64],
    fy_cache: &mut [f64],
    fz_cache: &mut [f64],
    forces_valid: &mut bool,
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
) -> Result<(), EngineError> {
    if dt <= 0.0 {
        return Ok(());
    }
    let is_ps2d = grid.layout == FdmMechanicalLayoutIR::PlaneStress2D;
    let barnett_active = grid.has_any_barnett;

    // Ensure cached F(t_start) is available (zero extra work on consecutive substeps!).
    // Re-evaluate when thermal KV noise or velocity/dm_dt-dependent Barnett EdH is active.
    if !*forces_valid || thermal.has_kv_noise || barnett_active {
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
            ElasticStiffnessMode::Full,
            None,
            drives,
            pml,
            thermal,
            t_start,
            dt,
            step_id,
            false,
            true,
            ghost_eps,
            bdf2_hist,
            pml_state,
            scratch,
            fx_cache,
            fy_cache,
            fz_cache,
        )?;
        *forces_valid = true;
    }

    // Half-kick 1 + full Drift for x, y, z faces.
    let half_dt = 0.5 * dt;
    for (i, info) in grid.faces_x.iter().enumerate() {
        if !info.active {
            continue;
        }
        if info.is_dirichlet {
            ux[i] = info.dirichlet_value;
            vx[i] = 0.0;
            continue;
        }
        let gamma = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
        let c_half = 0.25 * gamma * dt;
        let noise = thermal.half_kick_velocity_impulse(
            info.thermal_mass_damping,
            info.mass,
            dt,
            step_id,
            1,
            i as u64,
        );
        let v_half = ((1.0 - c_half) * vx[i] + (half_dt / info.mass) * fx_cache[i] + noise)
            / (1.0 + c_half);
        vx[i] = v_half;
        ux[i] += dt * v_half;
    }

    let off_y = grid.n_fx as u64;
    for (i, info) in grid.faces_y.iter().enumerate() {
        if !info.active {
            continue;
        }
        if info.is_dirichlet {
            uy[i] = info.dirichlet_value;
            vy[i] = 0.0;
            continue;
        }
        let gamma = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
        let c_half = 0.25 * gamma * dt;
        let noise = thermal.half_kick_velocity_impulse(
            info.thermal_mass_damping,
            info.mass,
            dt,
            step_id,
            1,
            off_y + i as u64,
        );
        let v_half = ((1.0 - c_half) * vy[i] + (half_dt / info.mass) * fy_cache[i] + noise)
            / (1.0 + c_half);
        vy[i] = v_half;
        uy[i] += dt * v_half;
    }

    let off_z = (grid.n_fx + grid.n_fy) as u64;
    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if !info.active {
                continue;
            }
            if info.is_dirichlet {
                uz[i] = info.dirichlet_value;
                vz[i] = 0.0;
                continue;
            }
            let gamma = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
            let c_half = 0.25 * gamma * dt;
            let noise = thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                1,
                off_z + i as u64,
            );
            let v_half = ((1.0 - c_half) * vz[i] + (half_dt / info.mass) * fz_cache[i] + noise)
                / (1.0 + c_half);
            vz[i] = v_half;
            uz[i] += dt * v_half;
        }
    }

    // Force evaluation at t_end = t_start + dt using u^{n+1} and v^{n+1/2}.
    let t_end = t_start + dt;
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
        ElasticStiffnessMode::Full,
        None,
        drives,
        pml,
        thermal,
        t_end,
        dt,
        step_id,
        true,
        true,
        ghost_eps,
        bdf2_hist,
        pml_state,
        scratch,
        fx_cache,
        fy_cache,
        fz_cache,
    )?;
    *forces_valid = true;

    // Half-kick 2 using F(t_end).
    for (i, info) in grid.faces_x.iter().enumerate() {
        if !info.active || info.is_dirichlet {
            continue;
        }
        let gamma = info.rayleigh_damping + abl.face_x[i] + info.impedance_normal / info.mass;
        let c_half = 0.25 * gamma * dt;
        let noise = thermal.half_kick_velocity_impulse(
            info.thermal_mass_damping,
            info.mass,
            dt,
            step_id,
            2,
            i as u64,
        );
        vx[i] = ((1.0 - c_half) * vx[i] + (half_dt / info.mass) * fx_cache[i] + noise)
            / (1.0 + c_half);
    }

    for (i, info) in grid.faces_y.iter().enumerate() {
        if !info.active || info.is_dirichlet {
            continue;
        }
        let gamma = info.rayleigh_damping + abl.face_y[i] + info.impedance_normal / info.mass;
        let c_half = 0.25 * gamma * dt;
        let noise = thermal.half_kick_velocity_impulse(
            info.thermal_mass_damping,
            info.mass,
            dt,
            step_id,
            2,
            off_y + i as u64,
        );
        vy[i] = ((1.0 - c_half) * vy[i] + (half_dt / info.mass) * fy_cache[i] + noise)
            / (1.0 + c_half);
    }

    if !is_ps2d {
        for (i, info) in grid.faces_z.iter().enumerate() {
            if !info.active || info.is_dirichlet {
                continue;
            }
            let gamma = info.rayleigh_damping + abl.face_z[i] + info.impedance_normal / info.mass;
            let c_half = 0.25 * gamma * dt;
            let noise = thermal.half_kick_velocity_impulse(
                info.thermal_mass_damping,
                info.mass,
                dt,
                step_id,
                2,
                off_z + i as u64,
            );
            vz[i] = ((1.0 - c_half) * vz[i] + (half_dt / info.mass) * fz_cache[i] + noise)
                / (1.0 + c_half);
        }
    }

    Ok(())
}

/// Evaluate cubic Hermite unit-sphere magnetization interpolant `m_H(theta)` on `theta in [0, 1]`
/// given `(m0, dm0_dt * h, m1, dm1_dt * h)` (`03:679`).
#[inline]
pub fn eval_cubic_hermite_m(
    m0: &[[f64; 3]],
    h_dm0: &[[f64; 3]],
    m1: &[[f64; 3]],
    h_dm1: &[[f64; 3]],
    theta: f64,
    out: &mut [[f64; 3]],
) {
    let t = theta.clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    for i in 0..m0.len() {
        let x = h00 * m0[i][0] + h10 * h_dm0[i][0] + h01 * m1[i][0] + h11 * h_dm1[i][0];
        let y = h00 * m0[i][1] + h10 * h_dm0[i][1] + h01 * m1[i][1] + h11 * h_dm1[i][1];
        let z = h00 * m0[i][2] + h10 * h_dm0[i][2] + h01 * m1[i][2] + h11 * h_dm1[i][2];
        let n = (x * x + y * y + z * z).sqrt();
        if n > 1.0e-30 {
            out[i] = [x / n, y / n, z / n];
        } else {
            out[i] = m0[i];
        }
    }
}

/// Evaluate cubic Hermite unit-sphere magnetization interpolant `m_H(theta)` AND its exact
/// tangent time derivative `dm_H/dt(theta) = (1 / h_n) * d(r / ||r||)/d(theta)` on `theta in [0, 1]`.
#[inline]
pub fn eval_cubic_hermite_m_and_dm_dt(
    m0: &[[f64; 3]],
    h_dm0: &[[f64; 3]],
    m1: &[[f64; 3]],
    h_dm1: &[[f64; 3]],
    theta: f64,
    h_n: f64,
    m_out: &mut [[f64; 3]],
    dm_dt_out: &mut [[f64; 3]],
) {
    let t = theta.clamp(0.0, 1.0);
    let t2 = t * t;
    let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    let dh00 = 6.0 * t2 - 6.0 * t;
    let dh10 = 3.0 * t2 - 4.0 * t + 1.0;
    let dh01 = -6.0 * t2 + 6.0 * t;
    let dh11 = 3.0 * t2 - 2.0 * t;
    let inv_h = if h_n > 1.0e-300 { 1.0 / h_n } else { 0.0 };
    for i in 0..m0.len() {
        let rx = h00 * m0[i][0] + h10 * h_dm0[i][0] + h01 * m1[i][0] + h11 * h_dm1[i][0];
        let ry = h00 * m0[i][1] + h10 * h_dm0[i][1] + h01 * m1[i][1] + h11 * h_dm1[i][1];
        let rz = h00 * m0[i][2] + h10 * h_dm0[i][2] + h01 * m1[i][2] + h11 * h_dm1[i][2];
        let n = (rx * rx + ry * ry + rz * rz).sqrt();
        if n > 1.0e-30 {
            let inv_n = 1.0 / n;
            let mx = rx * inv_n;
            let my = ry * inv_n;
            let mz = rz * inv_n;
            m_out[i] = [mx, my, mz];
            let drx = dh00 * m0[i][0] + dh10 * h_dm0[i][0] + dh01 * m1[i][0] + dh11 * h_dm1[i][0];
            let dry = dh00 * m0[i][1] + dh10 * h_dm0[i][1] + dh01 * m1[i][1] + dh11 * h_dm1[i][1];
            let drz = dh00 * m0[i][2] + dh10 * h_dm0[i][2] + dh01 * m1[i][2] + dh11 * h_dm1[i][2];
            let dot = mx * drx + my * dry + mz * drz;
            let fac = inv_h * inv_n;
            dm_dt_out[i] = [
                fac * (drx - dot * mx),
                fac * (dry - dot * my),
                fac * (drz - dot * mz),
            ];
        } else {
            m_out[i] = m0[i];
            dm_dt_out[i] = [0.0; 3];
        }
    }
}

/// Compute dimensionless Hermite corrector error norm `eta_u` (`03:684`):
/// `eta_u = max_f |u_corr - u_pred| / (atol_u + rtol_u * max(|u_ref|, |u_corr|))`.
pub fn compute_hermite_eta_u(
    ux_ref: &[f64],
    uy_ref: &[f64],
    uz_ref: &[f64],
    ux_pred: &[f64],
    uy_pred: &[f64],
    uz_pred: &[f64],
    ux_corr: &[f64],
    uy_corr: &[f64],
    uz_corr: &[f64],
    atol_u: f64,
    rtol_u: f64,
) -> f64 {
    let mut max_err = 0.0_f64;
    for ((&r, &p), &c) in ux_ref.iter().zip(ux_pred).zip(ux_corr) {
        let scale = atol_u + rtol_u * r.abs().max(c.abs());
        max_err = max_err.max((c - p).abs() / scale);
    }
    for ((&r, &p), &c) in uy_ref.iter().zip(uy_pred).zip(uy_corr) {
        let scale = atol_u + rtol_u * r.abs().max(c.abs());
        max_err = max_err.max((c - p).abs() / scale);
    }
    for ((&r, &p), &c) in uz_ref.iter().zip(uz_pred).zip(uz_corr) {
        let scale = atol_u + rtol_u * r.abs().max(c.abs());
        max_err = max_err.max((c - p).abs() / scale);
    }
    max_err
}
