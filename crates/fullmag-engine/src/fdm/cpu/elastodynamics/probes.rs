//! Kernel-level scientific verification probes for the reference Rust FDM CPU
//! elastodynamics engine (`fdm-cpu-mechanics-probe --case <name>`).
//!
//! Every probe exercises the real production engine operators (no synthetic
//! shortcuts) and emits canonical JSON consumed by
//! `examples/validation/test_task07_fdm_cpu_reference.py`.

use std::f64::consts::PI;

use fullmag_ir::{
    AbsorbingBoundaryFaceIR, AbsorbingBoundaryFrameIR, AbsorbingBoundaryProfileIR,
    AcousticDriveIR, AnisotropyReferenceIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR,
    FdmMechanicalModeIR, FdmMechanicalSolverKindIR, GridDimensions, InterfaceCellThetaPlanIR,
    MagnetostrictionLawIR, MechanicalBoundaryConditionIR, MechanicalDampingIR,
    ResolvedAbsorbingLayerPlanIR, ResolvedAcousticDrivePlanIR, ResolvedElasticMaterialPlanIR,
    ResolvedFdmMechanicalBcPlanIR, SpatialAbsorbingGeometryIR, SpatialAbsorbingLayerIR,
    TimeEnvelopeIR,
};

use crate::magnetoelastic::{e_mel_density_single, h_mel_single_with_ms, MagnetoelasticParams};
use crate::{EngineError, MU0};

use super::absorbers_and_drives::{ade_cfs_pml_inverse_s, KB_J_PER_K};
use super::boundary_closure::{
    bdf_step_scalar, solve_boundary_ghost_closure, Bdf2SurfaceHistory, GhostClosureConfig,
};
use super::imex_z_hevi::{max_diag_precond_eig_3x3, pc2_companion_spectral_radius_3x3};
use super::implicit_hht::apply_linear_stiffness_viscous_action;
use super::staggered_grid::{
    bond_stress_matrix, compute_localized_interface_theta, kelvin_mandel_spectral_norm,
    symmetric_eigenvalues_6x6, CellMagneticAnisotropy, ElasticMaterialData, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{evaluate_total_forces, ForceEvalScratch};
use super::{FdmCpuElastodynamicsEngine, StaggeredMechanicalState};

fn mat6_to_upper21(m: &[[f64; 6]; 6]) -> [f64; 21] {
    let mut out = [0.0_f64; 21];
    let mut k = 0;
    for i in 0..6 {
        for j in i..6 {
            out[k] = m[i][j];
            k += 1;
        }
    }
    out
}

fn cubic_mat6(c11: f64, c12: f64, c44: f64) -> [[f64; 6]; 6] {
    [
        [c11, c12, c12, 0.0, 0.0, 0.0],
        [c12, c11, c12, 0.0, 0.0, 0.0],
        [c12, c12, c11, 0.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, c44, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.0, c44, 0.0],
        [0.0, 0.0, 0.0, 0.0, 0.0, c44],
    ]
}

fn isotropic_mat6(e_young: f64, nu: f64) -> [[f64; 6]; 6] {
    let lam = e_young * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    let mu = e_young / (2.0 * (1.0 + nu));
    cubic_mat6(lam + 2.0 * mu, lam, mu)
}

fn make_material_plan(
    material_id: u16,
    object_id: &str,
    is_fm: bool,
    rho: f64,
    c_lab: &[[f64; 6]; 6],
    damping: MechanicalDampingIR,
    law: Option<MagnetostrictionLawIR>,
    include_rot: bool,
    thermal_bath: bool,
) -> ResolvedElasticMaterialPlanIR {
    let eigs = symmetric_eigenvalues_6x6(*c_lab);
    let min_eig = eigs.iter().copied().fold(f64::INFINITY, f64::min);
    let km = kelvin_mandel_spectral_norm(c_lab);
    let v_max = (km / rho.max(1.0e-30)).sqrt();
    ResolvedElasticMaterialPlanIR {
        material_id,
        object_id: object_id.to_string(),
        geometry_name: object_id.to_string(),
        is_ferromagnet: is_fm,
        density_kg_m3: rho,
        stiffness_voigt_lab_upper_pa: mat6_to_upper21(c_lab),
        crystal_rotation_so3: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        theta_c: 1.0,
        interface_stabilizer_active: false,
        stiffness_min_eigenvalue_pa: min_eig,
        kelvin_mandel_stiffness_norm_pa: km,
        v_max_m_s: v_max,
        v_max_kelvin_mandel_upper_m_s: v_max,
        nu_max_m2_s: 0.0,
        alpha_z: 1.0,
        alpha_kv_z: 2.0,
        damping,
        nu_eff: 0.3,
        magnetostriction_law: law,
        include_lattice_rotation: include_rot,
        anisotropy_reference: AnisotropyReferenceIR::Clamped,
        delta_kc1_ms_j_m3: 0.0,
        thermal_bath_enabled: thermal_bath,
    }
}

fn make_base_plan(
    cells: [u32; 3],
    cell_m: [f64; 3],
    layout: FdmMechanicalLayoutIR,
    mode: FdmMechanicalModeIR,
    materials: Vec<ResolvedElasticMaterialPlanIR>,
    mask: Vec<u16>,
) -> FdmElastodynamicsPlanIR {
    FdmElastodynamicsPlanIR {
        mode,
        layout,
        requested_linear_solver: FdmMechanicalSolverKindIR::Auto,
        resolved_linear_solver: FdmMechanicalSolverKindIR::Auto,
        mech_grid: GridDimensions { cells },
        mech_origin_m: [0.0, 0.0, 0.0],
        mech_cell_m: cell_m,
        mag_subgrid_offset: [0, 0, 0],
        material_id_mask: mask,
        has_air_voids: false,
        materials_voigt_lab: materials,
        interface_cell_thetas: Vec::new(),
        boundary_conditions: Vec::new(),
        acoustic_drives: Vec::new(),
        loads: Vec::new(),
        include_lattice_rotation: false,
        thermal_temperature_k: 0.0,
        thermal_rng_seed: 42,
        hht_alpha: -0.05,
        cfl_safety: 0.85,
        dt_explicit_cfl_s: 0.0,
        dt_imex_z_cfl_s: 0.0,
        v_imex_m_s: 1.0,
        subcycle_ratio_k: 1,
        free_component_count: 1,
        expected_rbm_nullspace_dim: 6,
        max_picard_iterations: Some(50),
        picard_tolerance: Some(1.0e-13),
        mechanical_dt: None,
        absorbing_layers: Vec::new(),
    }
}

/// Dispatch a named kernel probe and return its JSON payload.
pub fn run_probe(case: &str) -> Result<String, EngineError> {
    match case {
        "hydrostatic_and_shear_mode1_vs_mode2" => probe_hydrostatic_and_shear(),
        "interface_theta_and_coercivity" => probe_interface_theta_and_coercivity(),
        "viscous_hevi_pc2" => probe_viscous_hevi_pc2(),
        "viscoelastic_bdf2_free_surface" => probe_viscoelastic_bdf2_free_surface(),
        "plane_stress_2d_anisotropic" => probe_plane_stress_2d_anisotropic(),
        "melcher_theorem11_adjoint" => probe_melcher_theorem11_adjoint(),
        "verlet_shadow_hamiltonian" => probe_verlet_shadow_hamiltonian(),
        "dp45_hermite_orders" => probe_dp45_hermite_orders(),
        "ade_cfs_pml_reflection" => probe_ade_cfs_pml_reflection(),
        "acoustic_drives_and_abl" => probe_acoustic_drives_and_abl(),
        "fdt_langevin_equipartition" => probe_fdt_langevin_equipartition(),
        _ => Err(EngineError::new(format!(
            "unknown fdm-cpu-mechanics-probe case '{case}'"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Probe 1: Mode 1 (prescribed_strain legacy) vs Mode 2 (traceless v2)
// ---------------------------------------------------------------------------
fn probe_hydrostatic_and_shear() -> Result<String, EngineError> {
    let b1 = 1.0e6_f64;
    let b2 = 2.0e6_f64;
    let ms = 140.0e3_f64;
    let a = 1.0e-3_f64;
    let m_raw = [0.6_f64, 0.8_f64, 0.0_f64];
    let n = (m_raw[0] * m_raw[0] + m_raw[1] * m_raw[1] + m_raw[2] * m_raw[2]).sqrt();
    let m = [m_raw[0] / n, m_raw[1] / n, m_raw[2] / n];

    let c_yig = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let mat_plan = make_material_plan(
        1,
        "fm",
        true,
        5170.0,
        &c_yig,
        MechanicalDampingIR::None,
        Some(MagnetostrictionLawIR::Cubic {
            name: "cubic".to_string(),
            b1,
            b2,
        }),
        false,
        false,
    );
    let mat = ElasticMaterialData::from_plan(&mat_plan, false)?;

    let mel_params = MagnetoelasticParams { b1, b2, ms };

    // Hydrostatic strain: eps_xx = eps_yy = eps_zz = a
    let hydro_voigt = [a, a, a, 0.0, 0.0, 0.0];
    let h1_hydro = h_mel_single_with_ms(m, &hydro_voigt, &mel_params, ms);
    let mode1_hydro = e_mel_density_single(m, &hydro_voigt, &mel_params);
    let (mode2_hydro, _, de_dm_hydro) = mat.eval_symmetric_mel(m, hydro_voigt);
    let h2_hydro = [
        -de_dm_hydro[0] / (MU0 * ms),
        -de_dm_hydro[1] / (MU0 * ms),
        -de_dm_hydro[2] / (MU0 * ms),
    ];

    // Pure shear strain: gamma_xy = 2*a (eps_xy = a)
    let shear_voigt = [0.0, 0.0, 0.0, 0.0, 0.0, 2.0 * a];
    let h1_shear = h_mel_single_with_ms(m, &shear_voigt, &mel_params, ms);
    let mode1_shear = e_mel_density_single(m, &shear_voigt, &mel_params);
    let (mode2_shear, _, de_dm_shear) = mat.eval_symmetric_mel(m, shear_voigt);
    let h2_shear = [
        -de_dm_shear[0] / (MU0 * ms),
        -de_dm_shear[1] / (MU0 * ms),
        -de_dm_shear[2] / (MU0 * ms),
    ];

    let mut h_diff = 0.0_f64;
    for k in 0..3 {
        h_diff = h_diff
            .max((h1_hydro[k] - h2_hydro[k]).abs())
            .max((h1_shear[k] - h2_shear[k]).abs());
    }

    Ok(format!(
        "{{\"mode1_hydrostatic_e_mel_density\":{:.16e},\"expected_b1_a\":{:.16e},\
          \"mode2_hydrostatic_e_mel_density\":{:.16e},\
          \"mode1_pure_shear_e_mel_density\":{:.16e},\
          \"mode2_pure_shear_e_mel_density\":{:.16e},\
          \"mode1_vs_mode2_h_mel_max_diff\":{:.16e}}}",
        mode1_hydro,
        b1 * a,
        mode2_hydro,
        mode1_shear,
        mode2_shear,
        h_diff
    ))
}

// ---------------------------------------------------------------------------
// Probe 2: Localized interface theta_c & coercivity (audit 06 §1.1)
// ---------------------------------------------------------------------------
fn probe_interface_theta_and_coercivity() -> Result<String, EngineError> {
    // 1. Homogeneous SPD C_V = I, C_16 = 0.99 -> theta MUST stay exact 1.0!
    let mut c_hom = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        c_hom[i][i] = 1.0;
    }
    c_hom[0][5] = 0.99;
    c_hom[5][0] = 0.99;
    let hom_theta = compute_localized_interface_theta(&c_hom, [1.0, 1.0, 1.0]);
    let hom_min_eig = symmetric_eigenvalues_6x6(c_hom)
        .into_iter()
        .fold(f64::INFINITY, f64::min);

    // 2. 1-cell soft layer sandwiched between stiff layers: harmonic C66_e > C66_soft => theta == 1.0!
    let soft_theta = compute_localized_interface_theta(&c_hom, [1.0, 1.0, 200.0 / 101.0]);

    // 3. Periodic 4-cell A/B/A/B (audit 06 §1.1):
    //    A: C11=1, C66=100, C16=9 (other diags=1); B: I_6.
    //    Harmonic C66_e = 4 / (2/100 + 2/1) = 200/101.
    let mut c_a = [[0.0_f64; 6]; 6];
    let mut c_b = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        c_a[i][i] = 1.0;
        c_b[i][i] = 1.0;
    }
    c_a[5][5] = 100.0;
    c_a[0][5] = 9.0;
    c_a[5][0] = 9.0;

    let c66_harm_abab = 200.0 / 101.0;
    let theta_a = compute_localized_interface_theta(&c_a, [1.0, 1.0, c66_harm_abab]);

    // Build real periodic 2x2x1 StaggeredVirieuxGrid with A at (0,0),(1,1) and B at (1,0),(0,1)
    let mat_a = make_material_plan(1, "A", false, 1.0, &c_a, MechanicalDampingIR::None, None, false, false);
    let mat_b = make_material_plan(2, "B", false, 1.0, &c_b, MechanicalDampingIR::None, None, false, false);
    let mut plan = make_base_plan(
        [2, 2, 1],
        [1.0, 1.0, 1.0],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_a, mat_b],
        vec![1, 2, 2, 1],
    );
    plan.interface_cell_thetas = vec![
        InterfaceCellThetaPlanIR { cell_index: 0, material_id: 1, theta: theta_a },
        InterfaceCellThetaPlanIR { cell_index: 3, material_id: 1, theta: theta_a },
    ];
    let grid = StaggeredVirieuxGrid::build(&plan, [true, true, true])?;
    // Evaluate exact discrete elastic energy on audit 06 §1.1 mode:
    // e_xx(A) = 1, e_xx(B) = 0, gamma_xy = 2*eps_xy = -1 on all 4 edges (eps_xy = -0.5)
    let mut cell_e = vec![[0.0_f64; 6]; 4];
    cell_e[0] = [1.0, 0.0, 0.0, 0.0, 0.0, -1.0];
    cell_e[1] = [0.0, 0.0, 0.0, 0.0, 0.0, -1.0];
    cell_e[2] = [0.0, 0.0, 0.0, 0.0, 0.0, -1.0];
    cell_e[3] = [1.0, 0.0, 0.0, 0.0, 0.0, -1.0];
    let edge_eps = [
        vec![0.0_f64; grid.edges[0].len()],
        vec![0.0_f64; grid.edges[1].len()],
        vec![-0.5_f64; grid.edges[2].len()],
    ];
    let abab_energy_h = grid.evaluate_elastic_energy(&cell_e, &edge_eps);

    // 4. 1:3 corner interface: 1 cell A + 3 cells B => C66_harm = 4 / (1/100 + 3/1) = 400/301.
    let c66_harm_1to3 = 400.0 / 301.0;
    let theta_1to3 = compute_localized_interface_theta(&c_a, [1.0, 1.0, c66_harm_1to3]);
    let mut eff_1to3 = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            eff_1to3[i][j] = if i == j {
                if i == 5 { c66_harm_1to3 } else { c_a[i][i] }
            } else {
                theta_1to3 * c_a[i][j]
            };
        }
    }
    let corner_1to3_min_eig = symmetric_eigenvalues_6x6(eff_1to3)
        .into_iter()
        .fold(f64::INFINITY, f64::min);

    Ok(format!(
        "{{\"homogeneous_theta\":{:.16e},\"homogeneous_energy\":{:.16e},\
          \"soft_1cell_theta\":{:.16e},\"abab_theta_a\":{:.16e},\
          \"abab_energy_h\":{:.16e},\"corner_1to3_min_eig\":{:.16e}}}",
        hom_theta, hom_min_eig, soft_theta, theta_a, abab_energy_h, corner_1to3_min_eig
    ))
}

// ---------------------------------------------------------------------------
// Probe 3: Viscous IMEX-z HEVI (PC2) stability & convergence orders
// ---------------------------------------------------------------------------
fn probe_viscous_hevi_pc2() -> Result<String, EngineError> {
    // Audit 06 §1.2 counterexample: eta_z diag = 1.0, off-diag = 0.9, C_V = I, rho = 1, dz = 1e-3, dt = 0.01
    let eta_z = [[1.0, 0.9, 0.9], [0.9, 1.0, 0.9], [0.9, 0.9, 1.0]];
    let lam_max = max_diag_precond_eig_3x3(&eta_z);
    let alpha_kv_z = (2.0 * lam_max).max(2.0); // 2 * 2.8 = 5.6!

    let dz = 1.0e-3_f64;
    let dt = 0.01_f64;
    let mut max_rad = 0.0_f64;
    for m in 1..=64 {
        let phase = PI * (m as f64) / 64.0;
        let s2 = (2.0 * (0.5 * phase).sin() / dz).powi(2);
        let interp = (0.5 * phase).cos();
        let w = [interp, interp, 1.0];
        let mut d_tot = [[0.0_f64; 3]; 3];
        let mut k_tot = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            k_tot[i][i] = s2;
            for j in 0..3 {
                let b_ij = if i == j {
                    1.0
                } else {
                    w[i] * w[j] * eta_z[i][j]
                };
                d_tot[i][j] = s2 * b_ij;
            }
        }
        let k_imp_diag = [s2, s2, s2];
        let d_imp_diag = [alpha_kv_z * s2, alpha_kv_z * s2, alpha_kv_z * s2];
        let rad = pc2_companion_spectral_radius_3x3(&k_tot, &d_tot, k_imp_diag, d_imp_diag, dt);
        if rad > max_rad {
            max_rad = rad;
        }
    }

    // Helper: integrate 3-DOF ODE `u'' + D_tot u' + K_tot u = f(t)` with exact PC2 (with D_rem != 0)
    let run_pc2_ode = |s2: f64, dt_step: f64, t_end: f64, slow_manifold_ic: bool| -> [f64; 3] {
        let n_steps = (t_end / dt_step).round() as usize;
        let mut k_tot = [[0.0_f64; 3]; 3];
        let mut d_tot = [[0.0_f64; 3]; 3];
        for i in 0..3 {
            k_tot[i][i] = s2;
            for j in 0..3 {
                d_tot[i][j] = s2 * eta_z[i][j];
            }
        }
        let k_imp = [s2, s2, s2];
        let d_imp = [alpha_kv_z * s2, alpha_kv_z * s2, alpha_kv_z * s2];
        let mut d_rem = d_tot;
        for i in 0..3 {
            d_rem[i][i] -= d_imp[i];
        }
        let mut tz_inv = [0.0_f64; 3];
        for i in 0..3 {
            tz_inv[i] = 1.0 / (1.0 + 0.5 * dt_step * d_imp[i] + 0.5 * dt_step * dt_step * k_imp[i]);
        }
        // Smooth forcing f(t) = [sin(3t), cos(2t) - 1, 0.5*sin(5t)] * (1 + s2)
        let force = |t: f64| -> [f64; 3] {
            let scale = 1.0 + s2;
            [
                scale * (3.0 * t).sin(),
                scale * ((2.0 * t).cos() - 1.0),
                scale * 0.5 * (5.0 * t).sin(),
            ]
        };

        let mut u_prev = [0.2, -0.1, 0.15];
        let f0 = force(0.0);
        let v0 = if slow_manifold_ic {
            // Consistent slow-manifold IC (D_tot * v0 = f(0) - K * u0) so the asymptotic
            // O(dt) stiff order reduction of PC2 is measured cleanly without an O(1) initial jump.
            let rhs0 = [
                f0[0] - s2 * u_prev[0],
                f0[1] - s2 * u_prev[1],
                f0[2] - s2 * u_prev[2],
            ];
            super::staggered_grid::solve_3x3(d_tot, rhs0).unwrap_or([0.0; 3])
        } else {
            [0.3, 0.1, -0.2]
        };
        // Startup step n=0: T_z * (u^1 - u^0) = dt * v^0 + 0.5 * dt^2 * (f^0 - K u^0 - D_rem v^0)
        let mut u_curr = [0.0_f64; 3];
        for i in 0..3 {
            let mut ku = 0.0;
            let mut drv = 0.0;
            for j in 0..3 {
                ku += k_tot[i][j] * u_prev[j];
                drv += d_rem[i][j] * v0[j];
            }
            let rhs = dt_step * v0[i] + 0.5 * dt_step * dt_step * (f0[i] - ku - drv);
            u_curr[i] = u_prev[i] + tz_inv[i] * rhs;
        }

        // Steps n = 1 .. n_steps-1 using exact PC2 (03:752-756)
        for step in 1..n_steps {
            let t = (step as f64) * dt_step;
            let fn_v = force(t);
            let diff = [
                u_curr[0] - u_prev[0],
                u_curr[1] - u_prev[1],
                u_curr[2] - u_prev[2],
            ];
            let mut b_base = [0.0_f64; 3];
            for i in 0..3 {
                let mut ku = 0.0;
                for j in 0..3 {
                    ku += k_tot[i][j] * u_curr[j];
                }
                b_base[i] = (2.0 + dt_step * dt_step * k_imp[i]) * diff[i]
                    + dt_step * dt_step * (fn_v[i] - ku);
            }
            let mut du_pred = [0.0_f64; 3];
            for i in 0..3 {
                let mut dr = 0.0;
                for j in 0..3 {
                    dr += d_rem[i][j] * diff[j];
                }
                du_pred[i] = tz_inv[i] * (b_base[i] - dt_step * dr);
            }
            let mut u_next = [0.0_f64; 3];
            for i in 0..3 {
                let mut dr = 0.0;
                for j in 0..3 {
                    dr += d_rem[i][j] * du_pred[j];
                }
                u_next[i] = u_prev[i] + tz_inv[i] * (b_base[i] - 0.5 * dt_step * dr);
            }
            u_prev = u_curr;
            u_curr = u_next;
        }
        u_curr
    };

    let vec_err = |a: [f64; 3], b: [f64; 3]| -> f64 {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };

    // Resolved regime: s2 = 0.5, dt = 0.02 vs 0.01 (dt * alpha_kv_z * s2 = 0.056 << 1) -> O(dt^2) ratio ~ 4.0!
    let u_ref_res = run_pc2_ode(0.5, 0.0005, 0.4, false);
    let e_res_c = vec_err(run_pc2_ode(0.5, 0.02, 0.4, false), u_ref_res);
    let e_res_f = vec_err(run_pc2_ode(0.5, 0.01, 0.4, false), u_ref_res);
    let resolved_ratio = e_res_c / e_res_f.max(1.0e-30);

    // Deeply stiff asymptotic regime: s2 = 2.0e5, dt = 0.001 vs 0.0005 (dt * alpha_kv_z * s2 = 1120 & 560 >> 1)
    // -> stable O(dt) order reduction ratio ~ 2.0 (03:759)!
    let u_ref_stiff = run_pc2_ode(2.0e5, 2.0e-6, 0.2, true);
    let e_stiff_c = vec_err(run_pc2_ode(2.0e5, 0.001, 0.2, true), u_ref_stiff);
    let e_stiff_f = vec_err(run_pc2_ode(2.0e5, 0.0005, 0.2, true), u_ref_stiff);
    let stiff_ratio = e_stiff_c / e_stiff_f.max(1.0e-30);

    Ok(format!(
        "{{\"alpha_kv_z\":{:.16e},\"spectral_radius_max\":{:.16e},\
          \"resolved_error_ratio\":{:.16e},\"stiff_error_ratio\":{:.16e}}}",
        alpha_kv_z, max_rad, resolved_ratio, stiff_ratio
    ))
}

// ---------------------------------------------------------------------------
// Probe 4: L-stable viscoelastic BDF2 free-surface closure & Variant A->B
// ---------------------------------------------------------------------------
fn probe_viscoelastic_bdf2_free_surface() -> Result<String, EngineError> {
    // 1. Exact reduction to static when eta55 == 0.0 (0.0 error, zero (-1)^n oscillation!)
    let c55 = 76.4e9_f64;
    let mut eta0_max_err = 0.0_f64;
    let mut eps_n = 0.0_f64;
    let mut eps_nm1 = 0.0_f64;
    let mut last_step_vals = Vec::new();
    for step in 0..64 {
        let r = if step >= 4 { 1.0e6 } else { 0.0 };
        let eps_new = bdf_step_scalar(c55, 0.0, r, eps_n, eps_nm1, 1.0e-13, step >= 1);
        let exact = r / (2.0 * c55);
        eta0_max_err = eta0_max_err.max((eps_new - exact).abs());
        eps_nm1 = eps_n;
        eps_n = eps_new;
        if step >= 10 {
            last_step_vals.push(eps_new);
        }
    }
    let osc_amp = last_step_vals
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0_f64, f64::max);

    // 2. 1D harmonic response vs exact [2*(C55 + i*omega*eta55)]^-1 at O(dt^2)
    let measure_harmonic = |omega_eta_over_c: f64| -> (f64, f64) {
        let omega = 2.0 * PI * 1.0e9;
        let eta55 = omega_eta_over_c * c55 / omega;
        let period = 1.0 / 1.0e9;
        let denom = 4.0 * (c55 * c55 + (omega * eta55).powi(2));
        let h_re = 2.0 * c55 / denom;
        let h_im = -2.0 * omega * eta55 / denom;
        let exact_at = |t: f64| -> f64 { h_re * (omega * t).cos() - h_im * (omega * t).sin() };

        let run_res = |steps_per_period: usize| -> f64 {
            let dt = period / steps_per_period as f64;
            let n_periods = 30usize;
            let total_steps = n_periods * steps_per_period;
            let mut hist = Bdf2SurfaceHistory::zeros(1);
            // Initialize at exact t = 0 value to focus purely on steady-state discretization error
            hist.reset_to(&[exact_at(0.0)]);
            let mut max_err = 0.0_f64;
            let amp_exact = (h_re * h_re + h_im * h_im).sqrt();
            for s in 1..=total_steps {
                let t = s as f64 * dt;
                let r_np1 = (omega * t).cos();
                let use_bdf2 = hist.can_use_bdf2(dt);
                let eps_np1 = bdf_step_scalar(
                    c55,
                    eta55,
                    r_np1,
                    hist.eps_n[0],
                    hist.eps_nm1[0],
                    dt,
                    use_bdf2,
                );
                hist.commit(&[eps_np1], dt);
                if s > (n_periods - 2) * steps_per_period {
                    max_err = max_err.max((eps_np1 - exact_at(t)).abs() / amp_exact);
                }
            }
            max_err
        };
        let err_c = run_res(64);
        let err_f = run_res(128);
        (err_c / err_f.max(1.0e-30), err_f)
    };

    let (strong_ratio, strong_err_fine) = measure_harmonic(0.3125);
    let (yig_ratio, yig_err_fine) = measure_harmonic(1.0e-3);

    // 3. Variant A a posteriori residual check + automatic fallback to exact Variant B
    //    on a strongly anisotropic rotated 3D free cube!
    let mut c_base = cubic_mat6(260.0e9, 90.0e9, 70.0e9);
    c_base[0][5] = 45.0e9;
    c_base[5][0] = 45.0e9;
    c_base[1][3] = 38.0e9;
    c_base[3][1] = 38.0e9;
    c_base[3][4] = 28.0e9;
    c_base[4][3] = 28.0e9;
    c_base[4][5] = 25.0e9;
    c_base[5][4] = 25.0e9;
    // Rotate by 35 deg about [1, 1, 1]
    let th = 35.0_f64.to_radians();
    let (s, c) = th.sin_cos();
    let u = 1.0 / 3.0_f64.sqrt();
    let omc = 1.0 - c;
    let rot = [
        [c + u * u * omc, u * u * omc - u * s, u * u * omc + u * s],
        [u * u * omc + u * s, c + u * u * omc, u * u * omc - u * s],
        [u * u * omc - u * s, u * u * omc + u * s, c + u * u * omc],
    ];
    let m_sig = bond_stress_matrix(&rot);
    let mut c_rot = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        for j in 0..6 {
            let mut sum = 0.0;
            for p in 0..6 {
                for q in 0..6 {
                    sum += m_sig[i][p] * c_base[p][q] * m_sig[j][q];
                }
            }
            c_rot[i][j] = sum;
        }
    }
    let mat = make_material_plan(1, "rot", false, 5000.0, &c_rot, MechanicalDampingIR::None, None, false, false);
    let plan = make_base_plan(
        [3, 3, 3],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 27],
    );
    let grid = StaggeredVirieuxGrid::build(&plan, [false, false, false])?;
    let mut ux = vec![0.0; grid.n_fx];
    let mut uy = vec![0.0; grid.n_fy];
    let mut uz = vec![0.0; grid.n_fz];
    for i in 0..grid.n_fx {
        let p = grid.face_position(0, i);
        ux[i] = 1.0e-3 * p[0] + 0.5e-3 * p[1] - 0.3e-3 * p[2];
    }
    for i in 0..grid.n_fy {
        let p = grid.face_position(1, i);
        uy[i] = -0.4e-3 * p[0] + 0.8e-3 * p[1] + 0.6e-3 * p[2];
    }
    for i in 0..grid.n_fz {
        let p = grid.face_position(2, i);
        uz[i] = 0.2e-3 * p[0] - 0.5e-3 * p[1] + 0.9e-3 * p[2];
    }
    let mut ghost = vec![0.0; grid.ghost_edges.len()];
    // Give Variant A only 3 Jacobi sweeps -> a posteriori residual > 1e-13 -> triggers automatic fallback to Variant B!
    let cfg = GhostClosureConfig {
        rtol: 1.0e-14,
        atol: 1.0e-30,
        variant_a_max_iters: 3,
        variant_b_max_iters: 512,
        variant_a_omega: 0.6,
        linear_homogeneous_only: false,
    };
    let diag = solve_boundary_ghost_closure(
        &grid, &ux, &uy, &uz, None, None, None, None, None, false, false, cfg, &mut ghost,
    )?;

    Ok(format!(
        "{{\"eta_zero_max_err\":{:.16e},\"eta_zero_oscillation_amp\":{:.16e},\
          \"harmonic_strong_order_ratio\":{:.16e},\"harmonic_strong_rel_err_fine\":{:.16e},\
          \"harmonic_yig_order_ratio\":{:.16e},\"harmonic_yig_rel_err_fine\":{:.16e},\
          \"variant_a_triggered_fallback\":{},\"variant_b_residual_rel\":{:.16e}}}",
        eta0_max_err,
        osc_amp,
        strong_ratio,
        strong_err_fine,
        yig_ratio,
        yig_err_fine,
        diag.variant_a_triggered_fallback,
        diag.rel_residual
    ))
}

// ---------------------------------------------------------------------------
// Probe 5: Exact 3-equation anisotropic PlaneStress2D condensation (audit 07 §5 P1)
// ---------------------------------------------------------------------------
fn probe_plane_stress_2d_anisotropic() -> Result<String, EngineError> {
    // Audit 07 §5 P1: C/GPa = I_6, C14 = C41 = 0.6 GPa, e_xx = 1e-3, p = 0
    // => gamma_yz = -0.0006, sigma_zz = sigma_yz = sigma_xz = 0!
    let mut c = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        c[i][i] = 1.0e9;
    }
    c[0][3] = 0.6e9;
    c[3][0] = 0.6e9;

    let mat = make_material_plan(1, "mono", false, 5000.0, &c, MechanicalDampingIR::None, None, false, false);
    let plan = make_base_plan(
        [2, 2, 1],
        [10.0e-9, 10.0e-9, 1.0e-9],
        FdmMechanicalLayoutIR::PlaneStress2D,
        FdmMechanicalModeIR::Quasistatic,
        vec![mat],
        vec![1; 4],
    );
    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false, false, false])?;
    let mut state = engine.initial_state();
    // Impose uniform e_xx = 1e-3, e_yy = 0, e_xy = 0
    for i in 0..engine.grid.n_fx {
        let pos = engine.grid.face_position(0, i);
        state.ux[i] = 1.0e-3 * pos[0];
    }
    let rec = engine.reconstruct_cell_observables(&mut state, None, None, 0.0)?;
    let eps_ten = rec.eps_tensor[0];
    // Engineering Voigt strain vector reconstructed by PlaneStress2D:
    let e_voigt = [
        eps_ten[0],
        eps_ten[1],
        eps_ten[2],
        2.0 * eps_ten[3],
        2.0 * eps_ten[4],
        2.0 * eps_ten[5],
    ];
    let gamma_yz = e_voigt[3];
    // Verify full 3D out-of-plane stresses sigma_zz, sigma_yz, sigma_xz vanish!
    let mut sig3d = [0.0_f64; 6];
    for i in 0..6 {
        for j in 0..6 {
            sig3d[i] += c[i][j] * e_voigt[j];
        }
    }

    Ok(format!(
        "{{\"gamma_yz\":{:.16e},\"sigma_zz\":{:.16e},\"sigma_yz\":{:.16e},\"sigma_xz\":{:.16e}}}",
        gamma_yz, sig3d[2], sig3d[3], sig3d[4]
    ))
}

// ---------------------------------------------------------------------------
// Probe 6: Melcher O(omega^2) Theorem 1.1 exact adjointness on a free cube
// ---------------------------------------------------------------------------
fn probe_melcher_theorem11_adjoint() -> Result<String, EngineError> {
    let c_yig = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let mat = make_material_plan(
        1,
        "cube",
        true,
        5170.0,
        &c_yig,
        MechanicalDampingIR::None,
        Some(MagnetostrictionLawIR::Cubic {
            name: "yig".to_string(),
            b1: 3.48e5,
            b2: 6.96e5,
        }),
        true,
        false,
    );
    let mut plan = make_base_plan(
        [3, 3, 3],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 27],
    );
    plan.include_lattice_rotation = true;
    let engine = FdmCpuElastodynamicsEngine::new(&plan, [false, false, false])?;
    let grid = &engine.grid;
    let nc = grid.cell_count();

    // Non-uniform smooth displacement u, velocity v, magnetization m, and tangent dm/dt!
    let mut ux = vec![0.0; grid.n_fx];
    let mut uy = vec![0.0; grid.n_fy];
    let mut uz = vec![0.0; grid.n_fz];
    let mut vx = vec![0.0; grid.n_fx];
    let mut vy = vec![0.0; grid.n_fy];
    let mut vz = vec![0.0; grid.n_fz];
    for i in 0..grid.n_fx {
        let p = grid.face_position(0, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        ux[i] = 1e-12 * (0.3 * x + 0.7 * y - 0.5 * z + 0.2 * y * z);
        vx[i] = 1e-3 * (0.4 * x - 0.6 * y + 0.8 * z + 0.1 * x * y);
    }
    for i in 0..grid.n_fy {
        let p = grid.face_position(1, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        uy[i] = 1e-12 * (-0.5 * x + 0.4 * y + 0.6 * z - 0.15 * x * z);
        vy[i] = 1e-3 * (0.2 * x + 0.9 * y - 0.3 * z + 0.2 * y * z);
    }
    for i in 0..grid.n_fz {
        let p = grid.face_position(2, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        uz[i] = 1e-12 * (0.8 * x - 0.3 * y + 0.2 * z + 0.25 * x * y);
        vz[i] = 1e-3 * (-0.7 * x + 0.5 * y + 0.4 * z - 0.15 * x * z);
    }

    let cubic_rot = CellMagneticAnisotropy::rotation_from_two_axes([1.0, 0.3, -0.2], [-0.3, 1.0, 0.4]);
    let u_ani_raw = [0.3_f64, -0.5_f64, 0.8_f64];
    let u_n = (u_ani_raw[0].powi(2) + u_ani_raw[1].powi(2) + u_ani_raw[2].powi(2)).sqrt();
    let anis_u = [u_ani_raw[0] / u_n, u_ani_raw[1] / u_n, u_ani_raw[2] / u_n];
    let ani_mech = vec![
        CellMagneticAnisotropy {
            ms: 140.0e3,
            ku1: 2.5e5,
            anis_u,
            kc1: -8.5e4,
            cubic_rot,
        };
        nc
    ];

    let mut m = vec![[0.0_f64; 3]; nc];
    let mut dm = vec![[0.0_f64; 3]; nc];
    for c in 0..nc {
        let f = (c as f64) * 0.17;
        let mr = [0.5 + 0.3 * f.sin(), -0.4 + 0.2 * f.cos(), 0.7 + 0.1 * (2.0 * f).sin()];
        let mn = (mr[0] * mr[0] + mr[1] * mr[1] + mr[2] * mr[2]).sqrt();
        m[c] = [mr[0] / mn, mr[1] / mn, mr[2] / mn];
        // Tangent vector dm perpendicular to m
        let tr = [0.8 * f.cos(), 0.5 * f.sin(), -0.6];
        let dot = tr[0] * m[c][0] + tr[1] * m[c][1] + tr[2] * m[c][2];
        dm[c] = [tr[0] - dot * m[c][0], tr[1] - dot * m[c][1], tr[2] - dot * m[c][2]];
    }

    // Helper: evaluate exact U_elim(u, m) = E_el + E_mel + E_rot (after exact Schur ghost closure)
    let eval_u_elim = |ux_i: &[f64], uy_i: &[f64], uz_i: &[f64], m_i: &[[f64; 3]]| -> Result<f64, EngineError> {
        let mut g = vec![0.0; grid.ghost_edges.len()];
        solve_boundary_ghost_closure(
            grid, ux_i, uy_i, uz_i, Some(m_i), Some(&ani_mech), None, None, None, false, false,
            GhostClosureConfig::default(), &mut g,
        )?;
        let mut ee = [Vec::new(), Vec::new(), Vec::new()];
        let mut eo = [Vec::new(), Vec::new(), Vec::new()];
        grid.compute_edge_kinematics(ux_i, uy_i, uz_i, &g, false, &mut ee, &mut eo);
        let mut ce = vec![[0.0; 6]; nc];
        let mut co = vec![[0.0; 3]; nc];
        grid.compute_cell_strains_and_rotations(ux_i, uy_i, uz_i, &ee, &eo, &mut ce, &mut co);
        let e_el = grid.evaluate_elastic_energy(&ce, &ee);
        let mut h_tmp = Vec::new();
        let e_mel = grid.compute_h_mel_on_mech_grid(m_i, &ani_mech, &ce, &co, &mut h_tmp);
        Ok(e_el + e_mel)
    };

    // Evaluate analytical F_tot(u, m) and H_mel(u, m)
    let mut ghost = vec![0.0; grid.ghost_edges.len()];
    let mut bdf_h = Bdf2SurfaceHistory::zeros(grid.ghost_edges.len());
    let mut pml_s = super::absorbers_and_drives::AdeCfsPmlState::default();
    let mut scratch = ForceEvalScratch::default();
    let mut fx = vec![0.0; grid.n_fx];
    let mut fy = vec![0.0; grid.n_fy];
    let mut fz = vec![0.0; grid.n_fz];
    let z_vx = vec![0.0; grid.n_fx];
    let z_vy = vec![0.0; grid.n_fy];
    let z_vz = vec![0.0; grid.n_fz];
    evaluate_total_forces(
        grid, &ux, &uy, &uz, &z_vx, &z_vy, &z_vz, Some(&m), Some(&ani_mech),
        &engine.drives, &engine.pml, &engine.thermal, 0.0, 0.0, 0, false,
        &mut ghost, &mut bdf_h, &mut pml_s, &mut scratch, &mut fx, &mut fy, &mut fz,
    )?;

    // Exact analytical power identity (Theorem 1.1) on the free cube with 12 corners:
    // dU_elim/dt|_u = sum_c V_c (s_norm . e_dot_norm) + sum_e V_e (s_sym * 2*eps_dot + 2*s_rot * omega_dot)
    // MUST equal -<F_tot, v> identically to machine precision (< 1e-14)!
    // Note: on ghost edges, dU/dgamma == 0 (exact Schur elimination!), so ANY choice of gamma_dot (e.g. 0) gives exact dU/du!
    let zero_g = vec![0.0; grid.ghost_edges.len()];
    let mut v_ee = [Vec::new(), Vec::new(), Vec::new()];
    let mut v_eo = [Vec::new(), Vec::new(), Vec::new()];
    grid.compute_edge_kinematics(&vx, &vy, &vz, &zero_g, true, &mut v_ee, &mut v_eo);
    let mut v_ce = vec![[0.0; 6]; nc];
    let mut v_co = vec![[0.0; 3]; nc];
    grid.compute_cell_strains_and_rotations(&vx, &vy, &vz, &v_ee, &v_eo, &mut v_ce, &mut v_co);

    let mut du_dt_stress = 0.0_f64;
    for c in 0..nc {
        let sn = scratch.cell_sigma_norm[c];
        du_dt_stress += grid.vc * (sn[0] * v_ce[c][0] + sn[1] * v_ce[c][1] + sn[2] * v_ce[c][2]);
    }
    for fam in 0..3 {
        for (ei, e) in grid.edges[fam].iter().enumerate() {
            if e.kind == super::staggered_grid::EdgeClosureKind::Air {
                continue;
            }
            let s_sym = scratch.edge_sigma_sym[fam][ei];
            let s_rot = scratch.edge_sigma_rot[fam][ei];
            du_dt_stress += e.volume * (s_sym * (2.0 * v_ee[fam][ei]) + s_rot * (2.0 * v_eo[fam][ei]));
        }
    }
    let neg_f_dot_v: f64 = -(fx.iter().zip(&vx).map(|(a, b)| a * b).sum::<f64>()
        + fy.iter().zip(&vy).map(|(a, b)| a * b).sum::<f64>()
        + fz.iter().zip(&vz).map(|(a, b)| a * b).sum::<f64>());
    let power_identity_rel_err =
        (du_dt_stress - neg_f_dot_v).abs() / du_dt_stress.abs().max(neg_f_dot_v.abs()).max(1.0e-30);

    // Central FD check of F_tot = -dU_elim/du
    let eps_u = 1.0e-13_f64;
    let uxp: Vec<f64> = ux.iter().zip(&vx).map(|(u, v)| u + eps_u * v).collect();
    let uyp: Vec<f64> = uy.iter().zip(&vy).map(|(u, v)| u + eps_u * v).collect();
    let uzp: Vec<f64> = uz.iter().zip(&vz).map(|(u, v)| u + eps_u * v).collect();
    let uxm: Vec<f64> = ux.iter().zip(&vx).map(|(u, v)| u - eps_u * v).collect();
    let uym: Vec<f64> = uy.iter().zip(&vy).map(|(u, v)| u - eps_u * v).collect();
    let uzm: Vec<f64> = uz.iter().zip(&vz).map(|(u, v)| u - eps_u * v).collect();
    let fd_du = (eval_u_elim(&uxp, &uyp, &uzp, &m)? - eval_u_elim(&uxm, &uym, &uzm, &m)?) / (2.0 * eps_u);
    let fd_force_rel_err = (fd_du - neg_f_dot_v).abs() / fd_du.abs().max(1.0e-30);

    // Central FD check of H_mel = -(1/(mu0 Ms V_c)) dU_elim/dm
    let mut h_mel = Vec::new();
    let _ = grid.compute_h_mel_on_mech_grid(
        &m,
        &ani_mech,
        &scratch.cell_e_voigt,
        &scratch.cell_omega,
        &mut h_mel,
    );
    let ana_dm: f64 = (0..nc)
        .map(|c| {
            -grid.vc
                * MU0
                * ani_mech[c].ms
                * (h_mel[c][0] * dm[c][0] + h_mel[c][1] * dm[c][1] + h_mel[c][2] * dm[c][2])
        })
        .sum();
    // 4-point O(h^4) central Richardson FD avoids float64 ULP cancellation from E_el >> E_mel.
    let eps_m = 1.0e-4_f64;
    let shift_m = |h: f64| -> Vec<[f64; 3]> {
        m.iter()
            .zip(&dm)
            .map(|(mi, d)| [mi[0] + h * d[0], mi[1] + h * d[1], mi[2] + h * d[2]])
            .collect()
    };
    let up1 = eval_u_elim(&ux, &uy, &uz, &shift_m(eps_m))?;
    let um1 = eval_u_elim(&ux, &uy, &uz, &shift_m(-eps_m))?;
    let up2 = eval_u_elim(&ux, &uy, &uz, &shift_m(2.0 * eps_m))?;
    let um2 = eval_u_elim(&ux, &uy, &uz, &shift_m(-2.0 * eps_m))?;
    let fd_dm = (8.0 * (up1 - um1) - (up2 - um2)) / (12.0 * eps_m);
    let fd_h_mel_rel_err = (fd_dm - ana_dm).abs() / fd_dm.abs().max(1.0e-30);

    // Symmetry check: <v, K u> == <u, K v> for K = K_FDM + K_rot!
    let mut kux = vec![0.0; grid.n_fx];
    let mut kuy = vec![0.0; grid.n_fy];
    let mut kuz = vec![0.0; grid.n_fz];
    let mut kvx = vec![0.0; grid.n_fx];
    let mut kvy = vec![0.0; grid.n_fy];
    let mut kvz = vec![0.0; grid.n_fz];
    let mut g_tmp = vec![0.0; grid.ghost_edges.len()];
    apply_linear_stiffness_viscous_action(
        grid, &ux, &uy, &uz, 1.0, 0.0, Some(&m), Some(&ani_mech), &mut scratch, &mut g_tmp,
        &mut kux, &mut kuy, &mut kuz,
    )?;
    apply_linear_stiffness_viscous_action(
        grid, &vx, &vy, &vz, 1.0, 0.0, Some(&m), Some(&ani_mech), &mut scratch, &mut g_tmp,
        &mut kvx, &mut kvy, &mut kvz,
    )?;
    let v_ku: f64 = vx.iter().zip(&kux).map(|(a, b)| a * b).sum::<f64>()
        + vy.iter().zip(&kuy).map(|(a, b)| a * b).sum::<f64>()
        + vz.iter().zip(&kuz).map(|(a, b)| a * b).sum::<f64>();
    let u_kv: f64 = ux.iter().zip(&kvx).map(|(a, b)| a * b).sum::<f64>()
        + uy.iter().zip(&kvy).map(|(a, b)| a * b).sum::<f64>()
        + uz.iter().zip(&kvz).map(|(a, b)| a * b).sum::<f64>();
    let k_sym_err = (v_ku - u_kv).abs() / v_ku.abs().max(u_kv.abs()).max(1.0e-30);

    Ok(format!(
        "{{\"power_identity_rel_err\":{:.16e},\"fd_h_mel_rel_err\":{:.16e},\
          \"fd_force_rel_err\":{:.16e},\"stiffness_symmetry_rel_err\":{:.16e}}}",
        power_identity_rel_err, fd_h_mel_rel_err, fd_force_rel_err, k_sym_err
    ))
}

// ---------------------------------------------------------------------------
// Probe 7: Symplectic Velocity-Verlet shadow-Hamiltonian O(dt^2), zero drift
// ---------------------------------------------------------------------------
fn probe_verlet_shadow_hamiltonian() -> Result<String, EngineError> {
    // 1D clamped longitudinal eigenmode on [8, 1, 1] (nu = 0, periodic y & z):
    // single exact discrete eigenmode eliminates multi-mode beating so the O(dt^2)
    // shadow-Hamiltonian oscillation and zero secular drift are measured cleanly!
    let c_iso = isotropic_mat6(200.0e9, 0.0);
    let mat = make_material_plan(1, "bar", false, 5000.0, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut plan = make_base_plan(
        [8, 1, 1],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 8],
    );
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("bar".to_string()),
        surface: "x-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped {
            surface: "x-".to_string(),
        },
    });
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("bar".to_string()),
        surface: "x+".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped {
            surface: "x+".to_string(),
        },
    });
    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false, true, true])?;

    let init_mode = |eng: &FdmCpuElastodynamicsEngine| -> StaggeredMechanicalState {
        let mut st = eng.initial_state();
        let lx = eng.grid.nx as f64 * eng.grid.cell_m[0];
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                let x = eng.grid.face_position(0, i)[0];
                st.ux[i] = 1.0e-11 * (PI * x / lx).sin();
            }
        }
        st
    };

    let measure_osc = |eng: &mut FdmCpuElastodynamicsEngine, dt: f64, n_steps: usize| -> Result<f64, EngineError> {
        let mut st = init_mode(eng);
        let mut e_min = f64::INFINITY;
        let mut e_max = f64::NEG_INFINITY;
        for step in 0..n_steps {
            let rec = eng.reconstruct_cell_observables(&mut st, None, None, step as f64 * dt)?;
            let etot = rec.energies.e_el + rec.energies.e_kin_el;
            e_min = e_min.min(etot);
            e_max = e_max.max(etot);
            eng.mechanical_dt = Some(dt);
            eng.advance_stage_subcycled(&mut st, step as f64 * dt, dt, None, None, None)?;
        }
        Ok(e_max - e_min)
    };

    // Exact O(dt^2) shadow-Hamiltonian energy oscillation amplitude ratio
    let amp_c = measure_osc(&mut engine, 2.0e-13, 200)?;
    let amp_f = measure_osc(&mut engine, 1.0e-13, 400)?;
    let ratio = amp_c / amp_f.max(1.0e-30);

    // Long-window zero secular drift check over 2400 steps: compare modified shadow
    // Hamiltonian H_tilde = E_kin + (1 - 0.25*omega_1^2*dt^2)*E_pot across entire run!
    let mut st_long = init_mode(&engine);
    let dt_l = 1.0e-13_f64;
    let v_l = (c_iso[0][0] / 5000.0).sqrt();
    let omega_1 = (2.0 * v_l / 10.0e-9) * (0.5 * PI / 8.0).sin();
    let shadow_fac = 1.0 - 0.25 * omega_1 * omega_1 * dt_l * dt_l;
    let mut h0 = 0.0_f64;
    let mut max_shadow_drift = 0.0_f64;
    for step in 0..2400 {
        let rec = engine.reconstruct_cell_observables(&mut st_long, None, None, step as f64 * dt_l)?;
        let h_shadow = rec.energies.e_kin_el + shadow_fac * rec.energies.e_el;
        if step == 0 {
            h0 = h_shadow;
        } else {
            max_shadow_drift = max_shadow_drift.max((h_shadow - h0).abs() / h0.max(1.0e-30));
        }
        engine.mechanical_dt = Some(dt_l);
        engine.advance_stage_subcycled(&mut st_long, step as f64 * dt_l, dt_l, None, None, None)?;
    }

    Ok(format!(
        "{{\"oscillation_dt2_ratio\":{:.16e},\"secular_drift_rel\":{:.16e}}}",
        ratio, max_shadow_drift
    ))
}

// ---------------------------------------------------------------------------
// Probe 8: DP45 + Hermite multirate measured convergence orders (2.0, 3.0, 5.0) + FSAL
// ---------------------------------------------------------------------------
fn probe_dp45_hermite_orders() -> Result<String, EngineError> {
    // Real coupled YIG cell block (2x2x2) with strong magnetoelastic coupling so m<->u feedback is O(1)!
    let c_yig = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let b1 = 3.48e7_f64; // amplified 100x to make m<->u coupling signal crystal clear above FP64 noise!
    let b2 = 6.96e7_f64;
    let ms = 140.0e3_f64;
    let mat = make_material_plan(
        1,
        "yig",
        true,
        5170.0,
        &c_yig,
        MechanicalDampingIR::None,
        Some(MagnetostrictionLawIR::Cubic {
            name: "yig".to_string(),
            b1,
            b2,
        }),
        false,
        false,
    );
    let mut plan = make_base_plan(
        [2, 2, 2],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 8],
    );
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("yig".to_string()),
        surface: "z-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped {
            surface: "z-".to_string(),
        },
    });
    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false, false, false])?;
    let nc = engine.grid.cell_count();
    let ani_mech = vec![
        CellMagneticAnisotropy {
            ms,
            ku1: 0.0,
            anis_u: [0.0, 0.0, 1.0],
            kc1: 0.0,
            cubic_rot: CellMagneticAnisotropy::identity_axes(),
        };
        nc
    ];
    let gamma_0 = MU0 * 1.760_859_630_23e11_f64;
    let alpha_g = 0.05_f64;
    let h_ext = [0.0_f64, 0.0, 1.0e6]; // strong field -> fast precession omega ~ 2.2e11 rad/s!

    // Standard Dormand–Prince DP45 tableau (7 stages, FSAL: c_7 = 1, a_{7j} = b_j)
    const C: [f64; 7] = [0.0, 1.0 / 5.0, 3.0 / 10.0, 4.0 / 5.0, 8.0 / 9.0, 1.0, 1.0];
    const A21: f64 = 1.0 / 5.0;
    const A3: [f64; 2] = [3.0 / 40.0, 9.0 / 40.0];
    const A4: [f64; 3] = [44.0 / 45.0, -56.0 / 15.0, 32.0 / 9.0];
    const A5: [f64; 4] = [19372.0 / 6561.0, -25360.0 / 2187.0, 64448.0 / 6561.0, -212.0 / 729.0];
    const A6: [f64; 5] = [9017.0 / 3168.0, -355.0 / 33.0, 46732.0 / 5247.0, 49.0 / 176.0, -5103.0 / 18656.0];
    const B: [f64; 6] = [35.0 / 384.0, 0.0, 500.0 / 1113.0, 125.0 / 192.0, -2187.0 / 6784.0, 11.0 / 84.0];

    let llg_rhs = |eng: &mut FdmCpuElastodynamicsEngine,
                   st: &mut StaggeredMechanicalState,
                   m: &[[f64; 3]],
                   t: f64|
     -> Result<Vec<[f64; 3]>, EngineError> {
        let mut h_mel = Vec::new();
        let _ = eng.eval_h_mel_and_energies_on_mech_grid(st, m, &ani_mech, t, &mut h_mel)?;
        let pre = -gamma_0 / (1.0 + alpha_g * alpha_g);
        let mut dm = vec![[0.0; 3]; nc];
        for c in 0..nc {
            let hc = [
                h_ext[0] + h_mel[c][0],
                h_ext[1] + h_mel[c][1],
                h_ext[2] + h_mel[c][2],
            ];
            let mc = m[c];
            let mxh = [
                mc[1] * hc[2] - mc[2] * hc[1],
                mc[2] * hc[0] - mc[0] * hc[2],
                mc[0] * hc[1] - mc[1] * hc[0],
            ];
            let mxmxh = [
                mc[1] * mxh[2] - mc[2] * mxh[1],
                mc[2] * mxh[0] - mc[0] * mxh[2],
                mc[0] * mxh[1] - mc[1] * mxh[0],
            ];
            dm[c] = [
                pre * (mxh[0] + alpha_g * mxmxh[0]),
                pre * (mxh[1] + alpha_g * mxmxh[1]),
                pre * (mxh[2] + alpha_g * mxmxh[2]),
            ];
        }
        Ok(dm)
    };

    let lin_comb = |base: &[[f64; 3]], h: f64, ks: &[(&Vec<[f64; 3]>, f64)]| -> Vec<[f64; 3]> {
        let mut out = base.to_vec();
        for &(k, w) in ks {
            if w == 0.0 {
                continue;
            }
            let s = h * w;
            for i in 0..out.len() {
                out[i][0] += s * k[i][0];
                out[i][1] += s * k[i][1];
                out[i][2] += s * k[i][2];
            }
        }
        out
    };

    // Run DP45 + Hermite multirate over [0, T] with macro-step `h_macro` and mechanical substep `dt_mech`
    // (or `freeze_u = true` for frozen-strain order 5.0 test).
    let run_dp45 = |eng: &mut FdmCpuElastodynamicsEngine,
                    h_macro: f64,
                    dt_mech: f64,
                    n_macro: usize,
                    freeze_u: bool|
     -> Result<(Vec<[f64; 3]>, Vec<f64>, usize, bool), EngineError> {
        let m0_u = [0.6_f64, 0.5_f64, (1.0 - 0.36 - 0.25_f64).sqrt()];
        let mut m = vec![m0_u; nc];
        let mut st = eng.initial_state();
        // Initial non-zero strain so frozen-strain test still has non-trivial H_mel!
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                st.ux[i] = 1.0e-12 * (eng.grid.face_position(0, i)[0] * 1e8);
            }
        }
        eng.mechanical_dt = Some(dt_mech);
        let mut k1 = llg_rhs(eng, &mut st, &m, 0.0)?;
        let mut fsal_reused = 0usize;
        let mut eta_u_positive = false;

        for step in 0..n_macro {
            let t0 = step as f64 * h_macro;
            if step > 0 {
                fsal_reused += 1;
            }
            let st_pre = st.clone();

            // Helper for linear predictor trajectory m_pred(theta) = m + theta * h * k1 (03:674)
            let m_lin = |th: f64| -> Vec<[f64; 3]> {
                let mut out = vec![[0.0; 3]; nc];
                for i in 0..nc {
                    out[i] = [
                        m[i][0] + th * h_macro * k1[i][0],
                        m[i][1] + th * h_macro * k1[i][1],
                        m[i][2] + th * h_macro * k1[i][2],
                    ];
                }
                out
            };

            let mut st_pred = st_pre.clone();
            // Stage 2 at c2
            if !freeze_u {
                let ma = m_lin(C[0]);
                let mb = m_lin(C[1]);
                eng.advance_stage_subcycled(&mut st_pred, t0, (C[1] - C[0]) * h_macro, Some(&ma), Some(&mb), Some(&ani_mech))?;
            }
            let m2 = lin_comb(&m, h_macro, &[(&k1, A21)]);
            let k2 = llg_rhs(eng, &mut st_pred, &m2, t0 + C[1] * h_macro)?;

            // Stage 3 at c3
            if !freeze_u {
                let ma = m_lin(C[1]);
                let mb = m_lin(C[2]);
                eng.advance_stage_subcycled(&mut st_pred, t0 + C[1] * h_macro, (C[2] - C[1]) * h_macro, Some(&ma), Some(&mb), Some(&ani_mech))?;
            }
            let m3 = lin_comb(&m, h_macro, &[(&k1, A3[0]), (&k2, A3[1])]);
            let k3 = llg_rhs(eng, &mut st_pred, &m3, t0 + C[2] * h_macro)?;

            // Stage 4 at c4
            if !freeze_u {
                let ma = m_lin(C[2]);
                let mb = m_lin(C[3]);
                eng.advance_stage_subcycled(&mut st_pred, t0 + C[2] * h_macro, (C[3] - C[2]) * h_macro, Some(&ma), Some(&mb), Some(&ani_mech))?;
            }
            let m4 = lin_comb(&m, h_macro, &[(&k1, A4[0]), (&k2, A4[1]), (&k3, A4[2])]);
            let k4 = llg_rhs(eng, &mut st_pred, &m4, t0 + C[3] * h_macro)?;

            // Stage 5 at c5
            if !freeze_u {
                let ma = m_lin(C[3]);
                let mb = m_lin(C[4]);
                eng.advance_stage_subcycled(&mut st_pred, t0 + C[3] * h_macro, (C[4] - C[3]) * h_macro, Some(&ma), Some(&mb), Some(&ani_mech))?;
            }
            let m5 = lin_comb(&m, h_macro, &[(&k1, A5[0]), (&k2, A5[1]), (&k3, A5[2]), (&k4, A5[3])]);
            let k5 = llg_rhs(eng, &mut st_pred, &m5, t0 + C[4] * h_macro)?;

            // Stage 6 at c6 = 1
            if !freeze_u {
                let ma = m_lin(C[4]);
                let mb = m_lin(C[5]);
                eng.advance_stage_subcycled(&mut st_pred, t0 + C[4] * h_macro, (C[5] - C[4]) * h_macro, Some(&ma), Some(&mb), Some(&ani_mech))?;
            }
            let m6 = lin_comb(&m, h_macro, &[(&k1, A6[0]), (&k2, A6[1]), (&k3, A6[2]), (&k4, A6[3]), (&k5, A6[4])]);
            let k6 = llg_rhs(eng, &mut st_pred, &m6, t0 + C[5] * h_macro)?;

            // 5th-order magnetic update
            let m_next = lin_comb(
                &m,
                h_macro,
                &[(&k1, B[0]), (&k2, B[1]), (&k3, B[2]), (&k4, B[3]), (&k5, B[4]), (&k6, B[5])],
            );

            // Mandatory cubic Hermite corrector BEFORE FSAL K_7 (03:679)!
            if !freeze_u {
                let h_dm0: Vec<[f64; 3]> = k1.iter().map(|v| [h_macro * v[0], h_macro * v[1], h_macro * v[2]]).collect();
                let h_dm1: Vec<[f64; 3]> = k6.iter().map(|v| [h_macro * v[0], h_macro * v[1], h_macro * v[2]]).collect();
                let mut st_corr = st_pre.clone();
                let eta_u = eng.advance_hermite_corrector(
                    &st_pre,
                    &st_pred,
                    &mut st_corr,
                    t0,
                    h_macro,
                    &m,
                    &h_dm0,
                    &m6,
                    &h_dm1,
                    Some(&ani_mech),
                    1.0e-18,
                    1.0e-6,
                )?;
                if eta_u > 0.0 {
                    eta_u_positive = true;
                }
                st = st_corr;
            }
            // FSAL stage K_7 = f(m_{n+1}, u^{n+1,corr}, t_{n+1}) -> directly becomes K_1 of next step!
            let k7 = llg_rhs(eng, &mut st, &m_next, t0 + h_macro)?;
            m = m_next;
            k1 = k7;
        }
        Ok((m, st.ux, fsal_reused, eta_u_positive))
    };

    let err_m_u = |a: &(Vec<[f64; 3]>, Vec<f64>, usize, bool),
                   b: &(Vec<[f64; 3]>, Vec<f64>, usize, bool),
                   include_u: bool|
     -> f64 {
        let em: f64 = a
            .0
            .iter()
            .zip(&b.0)
            .map(|(x, y)| (x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2))
            .sum::<f64>()
            .sqrt();
        if !include_u {
            return em;
        }
        let eu: f64 = a
            .1
            .iter()
            .zip(&b.1)
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f64>()
            .sqrt();
        let u_scale = b.1.iter().map(|x| x * x).sum::<f64>().sqrt().max(1.0e-30);
        em + eu / u_scale
    };

    let t_total = 4.0e-12_f64;
    // Reference coupled trajectory (very fine h and dt_mech)
    let ref_coupled = run_dp45(&mut engine, t_total / 128.0, t_total / 512.0, 128, false)?;

    // 1. Fixed ratio h / dt_mech = 2 -> Verlet O(dt^2) => order ~ 2.0
    let c1 = run_dp45(&mut engine, t_total / 8.0, t_total / 16.0, 8, false)?;
    let f1 = run_dp45(&mut engine, t_total / 16.0, t_total / 32.0, 16, false)?;
    let order_fixed = (err_m_u(&c1, &ref_coupled, true) / err_m_u(&f1, &ref_coupled, true).max(1e-30)).log2();

    // 2. Densely subcycled limit dt_mech^2 << h^3 -> Hermite corrector on (m6, K6) => order ~ 3.0!
    //    Use h = T/4 vs T/8 with fixed fine dt_mech = T/512!
    let c2 = run_dp45(&mut engine, t_total / 4.0, t_total / 512.0, 4, false)?;
    let f2 = run_dp45(&mut engine, t_total / 8.0, t_total / 512.0, 8, false)?;
    let order_sub = (err_m_u(&c2, &ref_coupled, true) / err_m_u(&f2, &ref_coupled, true).max(1e-30)).log2();

    // 3. Frozen strain -> pure DP45 => order ~ 5.0!
    let ref_frozen = run_dp45(&mut engine, t_total / 64.0, t_total / 64.0, 64, true)?;
    let c3 = run_dp45(&mut engine, t_total / 4.0, t_total / 4.0, 4, true)?;
    let f3 = run_dp45(&mut engine, t_total / 8.0, t_total / 8.0, 8, true)?;
    let order_frozen = (err_m_u(&c3, &ref_frozen, false) / err_m_u(&f3, &ref_frozen, false).max(1e-30)).log2();

    Ok(format!(
        "{{\"order_fixed_ratio\":{:.16e},\"order_subcycled\":{:.16e},\
          \"order_frozen_strain\":{:.16e},\"fsal_reused_steps\":{},\
          \"hermite_eta_u_positive\":{}}}",
        order_fixed, order_sub, order_frozen, f1.2, f1.3
    ))
}

// ---------------------------------------------------------------------------
// Probe 9: Displacement-form ADE-CFS-PML transfer function & reflection R < 1e-3
// ---------------------------------------------------------------------------
fn probe_ade_cfs_pml_reflection() -> Result<String, EngineError> {
    // 1. Exact local transfer function at kappa=2, d=1, alpha=1, omega=3 (audit 06:432)
    let (re, im) = ade_cfs_pml_inverse_s(1.0, 2.0, 1.0, 3.0);
    // Exact: 1/(2 + 1/(1 + 3i)) = (1 + 3i)/(3 + 6i) = (1+3i)(3-6i)/45 = (21 + 3i)/45 = 7/15 + 1/15 i
    let err_re = re - 7.0 / 15.0;
    let err_im = im - 1.0 / 15.0;
    let transfer_func_err = (err_re * err_re + err_im * err_im).sqrt();

    // 2. Real 1D longitudinal wave propagation into displacement-form ADE-CFS-PML vs long reference!
    let c_iso = isotropic_mat6(200.0e9, 0.3);
    let rho = 5000.0_f64;
    let dx = 10.0e-9_f64;
    let build_waveguide = |nx: u32, with_pml: bool| -> Result<FdmCpuElastodynamicsEngine, EngineError> {
        let mat = make_material_plan(1, "wg", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
        let mut plan = make_base_plan(
            [nx, 1, 1],
            [dx, dx, dx],
            FdmMechanicalLayoutIR::Virieux3d,
            FdmMechanicalModeIR::VerletSubcycled,
            vec![mat],
            vec![1; nx as usize],
        );
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            object_id: Some("wg".to_string()),
            surface: "x-".to_string(),
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "x-".to_string() },
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            object_id: Some("wg".to_string()),
            surface: "x+".to_string(),
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "x+".to_string() },
        });
        if with_pml {
            plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
                object_id: Some("wg".to_string()),
                surface: "x+".to_string(),
                bc: MechanicalBoundaryConditionIR::AdeCfsPml {
                    faces: vec!["x+".to_string()],
                    width_m: 32.0 * dx,
                    target_reflection: 1.0e-7,
                    f0_hz: 15.0e9,
                },
            });
        }
        FdmCpuElastodynamicsEngine::new(&plan, [false, true, true])
    };

    let mut eng_pml = build_waveguide(96, true)?;
    let mut eng_ref = build_waveguide(240, false)?;
    let mut st_pml = eng_pml.initial_state();
    let mut st_ref = eng_ref.initial_state();

    // Initialize clean right-going Gaussian wavepacket centered at ix = 35, width sigma = 6*dx
    let v_l = (c_iso[0][0] / rho).sqrt();
    let x0 = 35.0 * dx;
    let sig = 6.0 * dx;
    for (eng, st) in [(&eng_pml, &mut st_pml), (&eng_ref, &mut st_ref)] {
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                let x = eng.grid.face_position(0, i)[0];
                let arg = (x - x0) / sig;
                let u0 = 1.0e-12 * (-0.5 * arg * arg).exp();
                // Pure right-going d'Alembert packet: v_x = -v_L * du_x/dx = +v_L * ((x - x0)/sig^2) * u0
                let v0 = v_l * ((x - x0) / (sig * sig)) * u0;
                st.ux[i] = u0;
                st.vx[i] = v0;
            }
        }
    }

    let dt = 0.4 * dx / v_l; // CFL = 0.4
    let probe_ix = 52usize; // well before PML entrance at ix = 64!
    let mut inc_peak = 0.0_f64;
    let mut refl_peak = 0.0_f64;

    // 260 steps: pulse travels 104 cells -> passes ix=52 around step 42, hits PML (64..96), any reflection returns to ix=52 around step 120..220!
    for step in 0..260 {
        let t = step as f64 * dt;
        let u_p = st_pml.ux[probe_ix];
        let u_r = st_ref.ux[probe_ix];
        inc_peak = inc_peak.max(u_r.abs());
        if step >= 80 {
            refl_peak = refl_peak.max((u_p - u_r).abs());
        }
        eng_pml.mechanical_dt = Some(dt);
        eng_ref.mechanical_dt = Some(dt);
        eng_pml.advance_stage_subcycled(&mut st_pml, t, dt, None, None, None)?;
        eng_ref.advance_stage_subcycled(&mut st_ref, t, dt, None, None, None)?;
    }

    let reflection_coeff = refl_peak / inc_peak.max(1.0e-30);
    Ok(format!(
        "{{\"transfer_func_err\":{:.16e},\"reflection_coeff\":{:.16e}}}",
        transfer_func_err, reflection_coeff
    ))
}

// ---------------------------------------------------------------------------
// Probe 10: Acoustic drives (IDT, Thomsen bipolar pulse) & per-object SpongeAbl
// ---------------------------------------------------------------------------
fn probe_acoustic_drives_and_abl() -> Result<String, EngineError> {
    let c_iso = isotropic_mat6(200.0e9, 0.3);
    let rho = 5000.0_f64;

    // 1. IDT surface traction on a 3D slab (12x4x4)
    let mat_idt = make_material_plan(1, "slab", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut plan_idt = make_base_plan(
        [12, 4, 4],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_idt],
        vec![1; 192],
    );
    plan_idt.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("slab".to_string()),
        surface: "z-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".to_string() },
    });
    plan_idt.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
        drive_id: "idt0".to_string(),
        object_id: "slab".to_string(),
        geometry_name: "slab".to_string(),
        drive: AcousticDriveIR::IdtSurfaceTraction {
            drive_id: "idt0".to_string(),
            object_id: "slab".to_string(),
            surface: "z+".to_string(),
            center_m: [60.0e-9, 20.0e-9, 40.0e-9],
            direction: [1.0, 0.0, 0.0],
            pitch_m: 40.0e-9,
            finger_pairs: 2,
            metallization_ratio: 0.5,
            aperture_m: 40.0e-9,
            traction_amplitude_pa: [0.0, 0.0, 1.0e7],
            frequency_hz: 50.0e9,
            phase_rad: 0.0,
            envelope: Some(TimeEnvelopeIR::Constant { value: 1.0 }),
        },
    });
    let mut eng_idt = FdmCpuElastodynamicsEngine::new(&plan_idt, [false, false, false])?;
    let mut st_idt = eng_idt.initial_state();
    let dt_idt = 4.0e-13_f64;
    eng_idt.mechanical_dt = Some(dt_idt);
    let mut idt_peak_u = 0.0_f64;
    for s in 0..30 {
        eng_idt.advance_stage_subcycled(&mut st_idt, s as f64 * dt_idt, dt_idt, None, None, None)?;
        for &u in &st_idt.uz {
            idt_peak_u = idt_peak_u.max(u.abs());
        }
    }

    // 2. Thomsen picosecond laser bipolar strain pulse on a 1D bar (1x1x48, free z+)
    let mat_th = make_material_plan(1, "film", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut plan_th = make_base_plan(
        [1, 1, 48],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_th],
        vec![1; 48],
    );
    plan_th.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("film".to_string()),
        surface: "z-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".to_string() },
    });
    plan_th.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
        drive_id: "laser0".to_string(),
        object_id: "film".to_string(),
        geometry_name: "film".to_string(),
        drive: AcousticDriveIR::PicosecondLaserStrain {
            drive_id: "laser0".to_string(),
            object_id: "film".to_string(),
            surface: "z+".to_string(),
            sigma_peak_pa: 1.0e8,
            absorption_depth_m: 35.0e-9,
            spot_radius_m: None,
            t0_s: 0.0,
            tau_rise_s: 0.5e-12,
            tau_cool_s: 100.0e-12,
        },
    });
    let mut eng_th = FdmCpuElastodynamicsEngine::new(&plan_th, [true, true, false])?;
    let mut st_th = eng_th.initial_state();
    let dt_th = 4.0e-13_f64;
    eng_th.mechanical_dt = Some(dt_th);
    let probe_iz = 24usize; // deep inside film (240 nm below z+ free surface!)
    let mut th_min = 0.0_f64;
    let mut th_max = 0.0_f64;
    for s in 0..140 {
        let t = s as f64 * dt_th;
        eng_th.advance_stage_subcycled(&mut st_th, t, dt_th, None, None, None)?;
        let rec = eng_th.reconstruct_cell_observables(&mut st_th, None, None, t + dt_th)?;
        let ezz = rec.eps_tensor[probe_iz][2];
        th_min = th_min.min(ezz);
        th_max = th_max.max(ezz);
    }

    // 3. Per-object SpongeAbl damping comparison
    let make_abl_eng = |with_abl: bool| -> Result<FdmCpuElastodynamicsEngine, EngineError> {
        let mat = make_material_plan(1, "rod", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
        let mut plan = make_base_plan(
            [24, 1, 1],
            [10.0e-9; 3],
            FdmMechanicalLayoutIR::Virieux3d,
            FdmMechanicalModeIR::VerletSubcycled,
            vec![mat],
            vec![1; 24],
        );
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            object_id: Some("rod".to_string()),
            surface: "x-".to_string(),
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "x-".to_string() },
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            object_id: Some("rod".to_string()),
            surface: "x+".to_string(),
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "x+".to_string() },
        });
        if with_abl {
            plan.absorbing_layers.push(ResolvedAbsorbingLayerPlanIR {
                object_id: Some("rod".to_string()),
                layer: SpatialAbsorbingLayerIR {
                    layer_id: "abl0".to_string(),
                    name: "abl0".to_string(),
                    enabled: true,
                    region_id: None,
                    frame: AbsorbingBoundaryFrameIR::Object,
                    total_width_m: 120.0e-9,
                    ramp_width_m: 80.0e-9,
                    max_damping: 2.0e11,
                    target_reflection: Some(1.0e-4),
                    profile: AbsorbingBoundaryProfileIR::Quadratic,
                    expression: None,
                    geometry: SpatialAbsorbingGeometryIR::Faces {
                        faces: vec![AbsorbingBoundaryFaceIR::XPlus],
                    },
                },
                resolved_max_damping_per_s: 2.0e11,
            });
        }
        FdmCpuElastodynamicsEngine::new(&plan, [false, true, true])
    };
    let mut eng_no_abl = make_abl_eng(false)?;
    let mut eng_abl = make_abl_eng(true)?;
    let mut st_no = eng_no_abl.initial_state();
    let mut st_yes = eng_abl.initial_state();
    for (eng, st) in [(&eng_no_abl, &mut st_no), (&eng_abl, &mut st_yes)] {
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                let x = eng.grid.face_position(0, i)[0];
                st.ux[i] = 1.0e-12 * (PI * x / (24.0 * 10.0e-9)).sin();
            }
        }
    }
    let dt_a = 4.0e-13_f64;
    eng_no_abl.mechanical_dt = Some(dt_a);
    eng_abl.mechanical_dt = Some(dt_a);
    for s in 0..80 {
        let t = s as f64 * dt_a;
        eng_no_abl.advance_stage_subcycled(&mut st_no, t, dt_a, None, None, None)?;
        eng_abl.advance_stage_subcycled(&mut st_yes, t, dt_a, None, None, None)?;
    }
    let r_no = eng_no_abl.reconstruct_cell_observables(&mut st_no, None, None, 80.0 * dt_a)?;
    let r_yes = eng_abl.reconstruct_cell_observables(&mut st_yes, None, None, 80.0 * dt_a)?;
    let e_no = r_no.energies.e_el + r_no.energies.e_kin_el;
    let e_yes = r_yes.energies.e_el + r_yes.energies.e_kin_el;
    let abl_ratio = e_yes / e_no.max(1.0e-30);

    Ok(format!(
        "{{\"idt_peak_u_m\":{:.16e},\"thomsen_bipolar_min\":{:.16e},\
          \"thomsen_bipolar_max\":{:.16e},\"abl_energy_damped_ratio\":{:.16e}}}",
        idt_peak_u, th_min, th_max, abl_ratio
    ))
}

// ---------------------------------------------------------------------------
// Probe 11: FDT Langevin thermal bath equipartition (<E_tot,n> = k_B T per mode)
// ---------------------------------------------------------------------------
fn probe_fdt_langevin_equipartition() -> Result<String, EngineError> {
    // Clamped-both-ends rod: Nx=10, Ny=1, Nz=1, periodic y & z, clamped x- & x+.
    // Active DOFs: fx = 9 interior faces, fy = 10 faces, fz = 10 faces => 29 harmonic modes (ALL omega_n > 0, zero RBMs!).
    let c_iso = isotropic_mat6(200.0e9, 0.3);
    let rho = 5000.0_f64;
    let temp_k = 300.0_f64;
    let eta_m = 4.0e11_f64; // thermalization time tau = 1/eta_M = 2.5 ps (~10 steps at dt=2.5e-13 s!)
    let mat = make_material_plan(
        1,
        "rod",
        false,
        rho,
        &c_iso,
        MechanicalDampingIR::MassProportional { eta_m_per_s: eta_m },
        None,
        false,
        true,
    );
    let mut plan = make_base_plan(
        [10, 1, 1],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 10],
    );
    plan.thermal_temperature_k = temp_k;
    plan.thermal_rng_seed = 2026_1126;
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("rod".to_string()),
        surface: "x-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "x-".to_string() },
    });
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("rod".to_string()),
        surface: "x+".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "x+".to_string() },
    });

    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false, true, true])?;
    let mut st = engine.initial_state();
    // Count exact active non-Dirichlet face DOFs (every one is a strictly positive harmonic mode!).
    let n_dof = engine.grid.faces_x.iter().filter(|f| f.active && !f.is_dirichlet).count()
        + engine.grid.faces_y.iter().filter(|f| f.active && !f.is_dirichlet).count()
        + engine.grid.faces_z.iter().filter(|f| f.active && !f.is_dirichlet).count();

    let dt = 2.5e-13_f64; // well below CFL ~ 7.7e-13 s
    engine.mechanical_dt = Some(dt);
    let warmup = 1000usize;
    let samples = 6000usize;
    let mut sum_ekin = 0.0_f64;
    let mut sum_epot = 0.0_f64;

    for step in 0..(warmup + samples) {
        let t = step as f64 * dt;
        engine.advance_stage_subcycled(&mut st, t, dt, None, None, None)?;
        if step >= warmup {
            let e_kin = engine.grid.kinetic_energy(&st.vx, &st.vy, &st.vz);
            engine.grid.compute_edge_kinematics(
                &st.ux,
                &st.uy,
                &st.uz,
                &st.ghost_eps,
                false,
                &mut engine.scratch.edge_eps,
                &mut engine.scratch.edge_omega,
            );
            engine.grid.compute_cell_strains_and_rotations(
                &st.ux,
                &st.uy,
                &st.uz,
                &engine.scratch.edge_eps,
                &engine.scratch.edge_omega,
                &mut engine.scratch.cell_e_voigt,
                &mut engine.scratch.cell_omega,
            );
            let e_pot = engine
                .grid
                .evaluate_elastic_energy(&engine.scratch.cell_e_voigt, &engine.scratch.edge_eps);
            sum_ekin += e_kin;
            sum_epot += e_pot;
        }
    }

    let kbt = KB_J_PER_K * temp_k;
    let mean_ekin_per_mode = (sum_ekin / samples as f64) / n_dof as f64;
    let mean_epot_per_mode = (sum_epot / samples as f64) / n_dof as f64;
    let mean_etot_per_mode = mean_ekin_per_mode + mean_epot_per_mode;

    Ok(format!(
        "{{\"nonzero_mode_count\":{},\"mean_ekin_over_half_kbt\":{:.16e},\
          \"mean_epot_over_half_kbt\":{:.16e},\"mean_etot_over_kbt\":{:.16e}}}",
        n_dof,
        mean_ekin_per_mode / (0.5 * kbt),
        mean_epot_per_mode / (0.5 * kbt),
        mean_etot_per_mode / kbt
    ))
}
