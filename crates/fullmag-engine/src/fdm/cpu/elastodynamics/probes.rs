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
    TimeEnvelopeExtrapolationIR, TimeEnvelopeIR, TimeEnvelopeInterpolationIR,
};

use crate::magnetoelastic::{e_mel_density_single, h_mel_single_with_ms, MagnetoelasticParams};
use crate::{EngineError, MU0};

use super::absorbers_and_drives::{
    ade_cfs_pml_inverse_s, compile_time_envelope, eval_compiled_time_envelope, KB_J_PER_K,
};
use super::boundary_closure::{
    bdf_step_scalar, solve_boundary_ghost_closure, solve_boundary_ghost_closure_with_source,
    Bdf2SurfaceHistory, GhostClosureConfig,
};
use super::imex_z_hevi::{max_diag_precond_eig_3x3, pc2_companion_spectral_radius_3x3};
use super::implicit_hht::apply_linear_stiffness_viscous_action;
use super::staggered_grid::{
    bond_stress_matrix, compute_localized_interface_theta, kelvin_mandel_spectral_norm,
    symmetric_eigenvalues_6x6, CellMagneticAnisotropy, ElasticMaterialData,
    MechanicalMagneticSource, MultilayerCellOverlap, MultilayerOverlapTable, StaggeredVirieuxGrid,
};
use super::verlet_multirate::{evaluate_total_forces, evaluate_total_forces_ex, ForceEvalScratch};
use super::{
    step_dp45_hermite_coupled, CoupledMechanicsTarget, CoupledMultirateStepConfig,
    FdmCpuElastodynamicsEngine, MultilayerMagneticMapping, StaggeredMechanicalState,
};

#[cfg(test)]
mod quasistatic_source_work_tests {
    use super::*;
    use fullmag_ir::{
        ElectricBoundaryConditionIR, MechanicalLoadIR, ResolvedElectricBoundaryPlanIR,
        ResolvedPiezoelectricMaterialPlanIR,
    };

    fn test_body(layout: FdmMechanicalLayoutIR) -> FdmElastodynamicsPlanIR {
        let c = cubic_mat6(10.0, 2.0, 4.0);
        let mat = make_material_plan(
            1,
            "block",
            false,
            1.0,
            &c,
            MechanicalDampingIR::None,
            None,
            false,
            false,
        );
        make_base_plan(
            [2, 2, 2],
            [0.5; 3],
            layout,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; 8],
        )
    }

    #[test]
    fn lebedev_potential_derivative_matches_nodal_force_with_stress_and_body_loads() {
        let mut plan = test_body(FdmMechanicalLayoutIR::Lebedev4Grid);
        plan.loads = vec![
            MechanicalLoadIR::PrescribedStress {
                stress: [0.02, -0.01, -0.01, 0.0, 0.0, 0.03],
            },
            MechanicalLoadIR::BodyForce {
                f: [0.3, -0.2, 0.05],
            },
        ];
        plan.boundary_conditions
            .push(ResolvedFdmMechanicalBcPlanIR {
                object_id: None,
                surface: "z-".into(),
                bc: MechanicalBoundaryConditionIR::Clamped {
                    surface: "z-".into(),
                },
            });
        let engine = FdmCpuElastodynamicsEngine::new(&plan, [false; 3]).unwrap();
        let grid = engine.lebedev.as_ref().unwrap();
        let state = engine.initial_state().lebedev.unwrap();
        let mut u = state.u;
        let mut v = state.v;
        let mut f = u.clone();
        let drive = vec![[0.0, 0.0, 0.01, 0.002, 0.0, 0.0]; 8];
        for (s, nodes) in grid.disp_nodes.iter().enumerate() {
            for (i, node) in nodes.iter().enumerate() {
                for a in 0..3 {
                    if node.active && !node.dirichlet_mask[a] {
                        u[s][i][a] = 0.001 * (node.pos[a] + (s + 1) as f64);
                        v[s][i][a] = [0.1, -0.2, 0.4][a] + 0.3 * node.pos[(a + 1) % 3];
                    }
                }
            }
        }
        grid.evaluate_forces_and_energies(
            &u,
            None,
            None,
            None,
            Some(&drive),
            true,
            Some(&mut f),
            None,
        );
        let dot: f64 = f
            .iter()
            .flatten()
            .flatten()
            .zip(v.iter().flatten().flatten())
            .map(|(f, v)| f * v)
            .sum();
        let energy = |h: f64| {
            let mut trial = u.clone();
            for (x, dx) in trial
                .iter_mut()
                .flatten()
                .flatten()
                .zip(v.iter().flatten().flatten())
            {
                *x += h * dx;
            }
            let (elastic, mel, potential) = grid.evaluate_with_load_potential(
                &trial,
                None,
                None,
                None,
                Some(&drive),
                true,
                None,
                None,
                true,
            );
            elastic + mel + potential
        };
        let h = 1e-5;
        let slope = (energy(h) - energy(-h)) / (2.0 * h);
        assert!(dot.abs() > 1e-4);
        assert!((slope + dot).abs() < 1e-8 * dot.abs(), "{slope} {dot}");
    }

    #[test]
    fn gauss_source_work_matches_voltage_times_charge_and_vanishes_for_homogeneous_solve() {
        let mut plan = test_body(FdmMechanicalLayoutIR::Virieux3d);
        plan.has_piezoelectricity = true;
        plan.floating_electrode_count = 1;
        let mut e = [[0.0; 6]; 3];
        e[2][2] = 0.1;
        plan.materials_voigt_lab[0].piezoelectric = Some(ResolvedPiezoelectricMaterialPlanIR {
            e_voigt_lab_c_per_m2: e,
            epsilon_s_lab_upper_f_per_m: [2.0, 0.0, 0.0, 2.0, 0.0, 2.0],
            epsilon_s_min_eigenvalue_f_per_m: 2.0,
            free_charge_density_c_per_m3: 0.2,
        });
        let electrode = |surface: &str, electrode_index, bc| ResolvedElectricBoundaryPlanIR {
            object_id: Some("block".into()),
            material_id: Some(1),
            surface: surface.into(),
            electrode_index,
            bc,
        };
        plan.electric_bcs = vec![
            electrode(
                "z-",
                None,
                ElectricBoundaryConditionIR::Grounded {
                    surface: "z-".into(),
                },
            ),
            electrode(
                "z+",
                Some(0),
                ElectricBoundaryConditionIR::FloatingElectrode {
                    surface: "z+".into(),
                    electrode_id: "top".into(),
                    total_charge_c: 0.3,
                },
            ),
        ];
        let grid = StaggeredVirieuxGrid::build(&plan, [false; 3]).unwrap();
        let pz = grid.piezo.as_ref().unwrap();
        let mut state = super::super::piezo::PiezoEvalState::default();
        pz.solve_for_strain(&grid, &[[0.0; 6]; 8], 0.0, false, &mut state)
            .unwrap();
        let work =
            0.2 * grid.vc * state.phi_e.iter().sum::<f64>() + 0.3 * state.floating_voltages[0];
        assert!(work > 0.0 && state.floating_voltages[0] > 0.0);
        assert!((work - 2.0 * state.e_elec_j).abs() < 1e-10 * work);
        assert!((state.charge_work_j - work).abs() < 1e-12 * work);
        pz.solve_for_strain(&grid, &[[0.1; 6]; 8], 0.0, true, &mut state)
            .unwrap();
        assert_eq!(state.charge_work_j, 0.0);
        plan.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        let msg = FdmCpuElastodynamicsEngine::new(&plan, [false; 3])
            .err()
            .expect("unavailable Gauss coupling");
        assert!(msg
            .to_string()
            .contains("quasistatic_piezo_v22_unsupported"));
    }
}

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
        include_shape_rotation: false,
        shape_normal: [0.0, 0.0, 1.0],
        include_barnett_gyromagnetic: false,
        kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
        constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        piezoelectric: None,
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
        stationary_magnetic_materials: Vec::new(),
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
        use_mixed_up_incompressible: false,
        mechanical_interfaces: Vec::new(),
        kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
        nonlinear_solver: None,
        has_piezoelectricity: false,
        electric_bcs: Vec::new(),
        floating_electrode_count: 0,
        unpinned_piezo_component_count: 0,
    }
}

fn probe_scoped_opposite_pml_profiles() -> Result<String, EngineError> {
    let c = isotropic_mat6(100.0, 0.25);
    let mut plan = make_base_plan([8, 2, 2], [1.0; 3], FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![make_material_plan(1, "A", false, 1.0, &c, MechanicalDampingIR::None, None, false, false),
             make_material_plan(2, "B", false, 1.0, &c, MechanicalDampingIR::None, None, false, false)],
        (0..32).map(|c| if (c / 8) % 2 == 0 { 1 } else { 2 }).collect());
    for (surface, width, f0) in [("A:x-", 1.0, 2.0), ("A:x+", 2.0, 3.0)] {
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: surface.into(), object_id: None,
            bc: MechanicalBoundaryConditionIR::AdeCfsPml {
                faces: vec![surface.into()], width_m: width, target_reflection: 0.01, f0_hz: f0,
            },
        });
    }
    let engine = FdmCpuElastodynamicsEngine::new(&plan, [false; 3])?;
    let axis = &engine.pml.axes[0];
    let (left, _, alpha_l) = axis.eval(0.5, &[1]);
    let (right, _, alpha_r) = axis.eval(7.5, &[1]);
    let (other, _, _) = axis.eval(7.5, &[2]);
    Ok(format!("{{\"left\":{left},\"right\":{right},\"other\":{other},\"alpha_left\":{alpha_l},\"alpha_right\":{alpha_r}}}"))
}

fn probe_staggered_energy_partition() -> Result<String, EngineError> {
    let c = isotropic_mat6(100.0, 0.25);
    let mat = make_material_plan(1, "elastic", false, 2.0, &c, MechanicalDampingIR::None, None, false, false);
    let plan = make_base_plan([2; 3], [1.0; 3], FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled, vec![mat], vec![1; 8]);
    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [true; 3])?;
    let mut state = engine.initial_state();
    for z in 0..2 {
        for y in 0..2 {
            for x in 0..2 {
                let f = engine.grid.fx_idx(x, y, z);
                state.vx[f] = if x == 0 { 1.0 } else { -1.0 };
                state.ux[f] = if y == 0 { 0.01 } else { -0.01 };
            }
        }
    }
    let snapshot = engine.reconstruct_cell_observables(&mut state, None, None, 0.0)?;
    Ok(format!("{{\"elastic_density\":{:?},\"kinetic_density\":{:?},\"elastic\":{},\"kinetic\":{}}}",
        snapshot.eden_el, snapshot.eden_kin_el, snapshot.energies.e_el, snapshot.energies.e_kin_el))
}

fn probe_material_local_rayleigh_bath() -> Result<String, EngineError> {
    let c = isotropic_mat6(100.0, 0.25);
    let material = |id, name: &str, density, rate, bath| make_material_plan(
        id, name, false, density, &c,
        MechanicalDampingIR::MassProportional { eta_m_per_s: rate }, None, false, bath,
    );
    let mut plan = make_base_plan(
        [2, 2, 2], [1.0; 3], FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![material(1, "hot", 1.0, 2.0, true), material(2, "cold", 3.0, 8.0, false)],
        vec![1, 2, 1, 2, 1, 2, 1, 2],
    );
    plan.thermal_temperature_k = 300.0;
    let grid = StaggeredVirieuxGrid::build(&plan, [false; 3])?;
    let bath = super::absorbers_and_drives::ThermalMechanicalBath::build(&plan, &grid);
    let rates: Vec<_> = grid.faces_x[..3].iter().map(|f| f.thermal_mass_damping).collect();
    let damping: Vec<_> = grid.faces_x[..3].iter().map(|f| f.rayleigh_damping).collect();
    let impulses: Vec<_> = grid.faces_x[..3].iter().map(|f|
        bath.half_kick_velocity_impulse(f.thermal_mass_damping, f.mass, 0.01, 7, 1, 0)
    ).collect();
    Ok(format!("{{\"bath_per_s\":{rates:?},\"total_per_s\":{damping:?},\"impulse_m_s\":{impulses:?}}}"))
}

/// Dispatch a named kernel probe and return its JSON payload.
pub fn run_probe(case: &str) -> Result<String, EngineError> {
    match case {
        "hydrostatic_and_shear_mode1_vs_mode2" => probe_hydrostatic_and_shear(),
        "interface_theta_and_coercivity" => probe_interface_theta_and_coercivity(),
        "material_local_rayleigh_bath" => probe_material_local_rayleigh_bath(),
        "staggered_energy_partition" => probe_staggered_energy_partition(),
        "scoped_opposite_pml_profiles" => probe_scoped_opposite_pml_profiles(),
        "viscous_hevi_pc2" => probe_viscous_hevi_pc2(),
        "viscoelastic_bdf2_free_surface" => probe_viscoelastic_bdf2_free_surface(),
        "plane_stress_2d_anisotropic" => probe_plane_stress_2d_anisotropic(),
        "melcher_theorem11_adjoint" => probe_melcher_theorem11_adjoint(),
        "verlet_shadow_hamiltonian" => probe_verlet_shadow_hamiltonian(),
        "dp45_hermite_orders" => probe_dp45_hermite_orders(),
        "ade_cfs_pml_reflection" => probe_ade_cfs_pml_reflection(),
        "acoustic_drives_and_abl" => probe_acoustic_drives_and_abl(),
        "fdt_langevin_equipartition" => probe_fdt_langevin_equipartition(),
        "lebedev4_triclinic_interface" => probe_lebedev4_triclinic_interface(),
        "multilayer_partial_fill_adjoint" => probe_multilayer_partial_fill_adjoint(),
        "lysmer_kuhlemeyer_and_tabulated_envelope" => probe_lysmer_kuhlemeyer_and_tabulated_envelope(),
        "v22_so3_rotation" => probe_v22_so3_rotation(),
        "v22_uniaxial_telemetry" => probe_v22_uniaxial_telemetry(),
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

    // Real production FdmCpuElastodynamicsEngine (ImexZHevi) with anisotropic Kelvin–Voigt viscosity
    // on a thin 3D slab (dx = dy = 50 nm, dz = 2 nm) with free z+ surface and clamped z- base!
    let c_slab = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let mut eta_aniso = [[0.0_f64; 6]; 6];
    let eta0 = 0.02_f64; // Pa s -> nu ~ 4e-6 m^2/s -> stiff vertical parabolic CFL!
    for i in 0..6 {
        eta_aniso[i][i] = eta0;
    }
    // Strong anisotropic shear/normal Kelvin–Voigt cross-coupling:
    eta_aniso[2][3] = 0.45 * eta0;
    eta_aniso[3][2] = 0.45 * eta0;
    eta_aniso[2][4] = 0.45 * eta0;
    eta_aniso[4][2] = 0.45 * eta0;
    eta_aniso[3][4] = 0.35 * eta0;
    eta_aniso[4][3] = 0.35 * eta0;
    let mut mat_imex = make_material_plan(
        1,
        "thin_slab",
        false,
        5170.0,
        &c_slab,
        MechanicalDampingIR::KelvinVoigt {
            viscosity_voigt_pa_s: mat6_to_upper21(&eta_aniso),
        },
        None,
        false,
        false,
    );
    let eta_z_block = [
        [eta_aniso[4][4], eta_aniso[4][3], eta_aniso[4][2]],
        [eta_aniso[3][4], eta_aniso[3][3], eta_aniso[3][2]],
        [eta_aniso[2][4], eta_aniso[2][3], eta_aniso[2][2]],
    ];
    mat_imex.alpha_kv_z = (2.0 * max_diag_precond_eig_3x3(&eta_z_block)).max(2.0);
    let mut plan_imex = make_base_plan(
        [3, 3, 4],
        [50.0e-9, 50.0e-9, 2.0e-9],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::ImexZHevi,
        vec![mat_imex],
        vec![1; 36],
    );
    plan_imex.dt_imex_z_cfl_s = 2.5e-12;
    plan_imex.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("thin_slab".to_string()),
        surface: "z-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".to_string() },
    });
    let mut eng_imex = FdmCpuElastodynamicsEngine::new(&plan_imex, [true, true, false])?;
    let init_imex_state = |eng: &FdmCpuElastodynamicsEngine| -> StaggeredMechanicalState {
        let mut st = eng.initial_state();
        let lz = 4.0 * 2.0e-9;
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                let z = eng.grid.face_position(0, i)[2];
                st.ux[i] = 1.0e-12 * (0.5 * PI * z / lz).sin();
            }
        }
        for i in 0..eng.grid.n_fz {
            if eng.grid.faces_z[i].active && !eng.grid.faces_z[i].is_dirichlet {
                let z = eng.grid.face_position(2, i)[2];
                st.uz[i] = 0.6e-12 * (0.5 * PI * z / lz).sin();
            }
        }
        st
    };
    let mut st_stiff = init_imex_state(&eng_imex);
    // Genuine stiff vertical step strictly exceeding explicit CFL (> 5x dt_explicit_cfl_s)
    // and strictly below horizontal IMEX-z CFL (so n_sub == 1, NO silent subcycling!).
    let dt_stiff = (10.0 * eng_imex.dt_explicit_cfl_s).min(0.8 * eng_imex.dt_imex_z_cfl_s);
    let engine_stiff_cfl_ratio = dt_stiff / eng_imex.dt_explicit_cfl_s.max(1.0e-30);
    eng_imex.mechanical_dt = Some(dt_stiff);
    let e_init = {
        let r0 = eng_imex.reconstruct_cell_observables(&mut st_stiff, None, None, 0.0)?;
        r0.energies.e_el + r0.energies.e_kin_el
    };
    for step in 0..40 {
        eng_imex.advance_stage_subcycled(
            &mut st_stiff,
            step as f64 * dt_stiff,
            dt_stiff,
            None,
            None,
            None,
        )?;
    }
    let e_final = {
        let rf = eng_imex.reconstruct_cell_observables(&mut st_stiff, None, None, 40.0 * dt_stiff)?;
        rf.energies.e_el + rf.energies.e_kin_el
    };
    let engine_stiff_stable = e_final.is_finite()
        && e_init > 0.0
        && e_final <= e_init * 1.02
        && st_stiff.bdf2_hist.step_count == 40;

    // Resolved-regime temporal convergence on the real production ImexZHevi engine (weak viscosity -> O(dt^2))
    let mut mat_res = make_material_plan(
        1,
        "thin_slab",
        false,
        5170.0,
        &c_slab,
        MechanicalDampingIR::KelvinVoigt {
            viscosity_voigt_pa_s: mat6_to_upper21(&{
                let mut e = [[0.0; 6]; 6];
                for i in 0..6 {
                    e[i][i] = 1.0e-4;
                }
                e[2][3] = 0.3e-4;
                e[3][2] = 0.3e-4;
                e
            }),
        },
        None,
        false,
        false,
    );
    mat_res.alpha_kv_z = 4.0;
    let mut plan_res = plan_imex.clone();
    plan_res.materials_voigt_lab = vec![mat_res];
    let mut eng_res = FdmCpuElastodynamicsEngine::new(&plan_res, [true, true, false])?;
    let run_engine_t = |eng: &mut FdmCpuElastodynamicsEngine, n_steps: usize, t_tot: f64| -> Result<Vec<f64>, EngineError> {
        let mut st = init_imex_state(eng);
        let dt_s = t_tot / (n_steps as f64);
        eng.mechanical_dt = Some(dt_s);
        for k in 0..n_steps {
            eng.advance_stage_subcycled(&mut st, k as f64 * dt_s, dt_s, None, None, None)?;
        }
        let mut out = st.ux;
        out.extend_from_slice(&st.uy);
        out.extend_from_slice(&st.uz);
        Ok(out)
    };
    let t_conv = 4.0e-13_f64;
    let u_eng_ref = run_engine_t(&mut eng_res, 64, t_conv)?;
    let u_eng_c = run_engine_t(&mut eng_res, 8, t_conv)?;
    let u_eng_f = run_engine_t(&mut eng_res, 16, t_conv)?;
    let l2_diff = |a: &[f64], b: &[f64]| -> f64 {
        a.iter().zip(b).map(|(x, y)| (x - y).powi(2)).sum::<f64>().sqrt()
    };
    let engine_resolved_order =
        (l2_diff(&u_eng_c, &u_eng_ref) / l2_diff(&u_eng_f, &u_eng_ref).max(1.0e-30)).log2();

    Ok(format!(
        "{{\"alpha_kv_z\":{:.16e},\"spectral_radius_max\":{:.16e},\
          \"resolved_error_ratio\":{:.16e},\"stiff_error_ratio\":{:.16e},\
          \"engine_stiff_stable\":{},\"engine_stiff_energy_ratio\":{:.16e},\
          \"engine_stiff_cfl_ratio\":{:.16e},\
          \"engine_bdf2_steps\":{},\"engine_resolved_order\":{:.16e}}}",
        alpha_kv_z,
        max_rad,
        resolved_ratio,
        stiff_ratio,
        engine_stiff_stable,
        e_final / e_init.max(1.0e-30),
        engine_stiff_cfl_ratio,
        st_stiff.bdf2_hist.step_count,
        engine_resolved_order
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
        ..GhostClosureConfig::default()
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

    // 2. Variational energy consistency with nonzero p_b(m) AND nonzero cell_drive_stress:
    //    verify d(E_el + E_mel + E_drv)/dm == -mu0 * Ms * V * H_mel to < 1e-11!
    let mut c_fm = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    c_fm[0][3] = 35.0e9;
    c_fm[3][0] = 35.0e9;
    c_fm[1][4] = -25.0e9;
    c_fm[4][1] = -25.0e9;
    c_fm[5][2] = 20.0e9;
    c_fm[2][5] = 20.0e9;
    let mut eta_ps = [[0.0_f64; 6]; 6];
    for i in 0..6 {
        eta_ps[i][i] = 2.0e-3;
    }
    eta_ps[0][3] = 0.8e-3;
    eta_ps[3][0] = 0.8e-3;
    let mat_fm = make_material_plan(
        1,
        "ps2d_fm",
        true,
        5170.0,
        &c_fm,
        MechanicalDampingIR::KelvinVoigt {
            viscosity_voigt_pa_s: mat6_to_upper21(&eta_ps),
        },
        Some(MagnetostrictionLawIR::Cubic {
            name: "yig".to_string(),
            b1: 3.48e5,
            b2: 6.96e5,
        }),
        false,
        false,
    );
    let mut plan_fm = make_base_plan(
        [2, 2, 1],
        [10.0e-9, 10.0e-9, 2.0e-9],
        FdmMechanicalLayoutIR::PlaneStress2D,
        FdmMechanicalModeIR::Quasistatic,
        vec![mat_fm],
        vec![1; 4],
    );
    // Add nonzero cell drive stress (including out-of-plane sigma_zz!)
    plan_fm.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
        drive_id: "drv_ps2d".to_string(),
        object_id: "ps2d_fm".to_string(),
        geometry_name: "ps2d_fm".to_string(),
        drive: AcousticDriveIR::PicosecondLaserStrain {
            drive_id: "drv_ps2d".to_string(),
            object_id: "ps2d_fm".to_string(),
            surface: "z+".to_string(),
            sigma_peak_pa: 5.0e6,
            absorption_depth_m: 1.0e-6,
            spot_radius_m: None,
            t0_s: 0.0,
            tau_rise_s: 0.1e-9,
            tau_cool_s: 100.0e-9,
        },
    });
    let mut eng_fm = FdmCpuElastodynamicsEngine::new(&plan_fm, [false, false, false])?;
    let mut st_fm = eng_fm.initial_state();
    for i in 0..eng_fm.grid.n_fx {
        let p = eng_fm.grid.face_position(0, i);
        st_fm.ux[i] = 2.0e-6 * p[0] - 1.0e-6 * p[1];
    }
    for i in 0..eng_fm.grid.n_fy {
        let p = eng_fm.grid.face_position(1, i);
        st_fm.uy[i] = 1.5e-6 * p[0] + 3.0e-6 * p[1];
    }
    let ani_fm = vec![
        CellMagneticAnisotropy {
            ms: 140.0e3,
            ku1: 0.0,
            anis_u: [0.0, 0.0, 1.0],
            kc1: 0.0,
            cubic_rot: CellMagneticAnisotropy::identity_axes(),
        };
        4
    ];
    // Tilted m so p_zz, p_yz, p_xz are ALL strongly non-zero!
    let m_base_raw = [0.48_f64, -0.52_f64, 0.706_f64];
    let mn = (m_base_raw[0].powi(2) + m_base_raw[1].powi(2) + m_base_raw[2].powi(2)).sqrt();
    let m_base = vec![[m_base_raw[0] / mn, m_base_raw[1] / mn, m_base_raw[2] / mn]; 4];
    let dm_raw = [0.6_f64, 0.5_f64, -0.2_f64];
    let dot_md = dm_raw[0] * m_base[0][0] + dm_raw[1] * m_base[0][1] + dm_raw[2] * m_base[0][2];
    let dm_vec = vec![
        [
            dm_raw[0] - dot_md * m_base[0][0],
            dm_raw[1] - dot_md * m_base[0][1],
            dm_raw[2] - dot_md * m_base[0][2],
        ];
        4
    ];
    let mut h_ps = Vec::new();
    let _sum_base = eng_fm.eval_h_mel_and_energies_on_mech_grid(
        &mut st_fm,
        &m_base,
        &ani_fm,
        0.5e-9,
        &mut h_ps,
    )?;
    let ana_dm: f64 = (0..4)
        .map(|c| {
            -eng_fm.grid.vc
                * MU0
                * ani_fm[c].ms
                * (h_ps[c][0] * dm_vec[c][0] + h_ps[c][1] * dm_vec[c][1] + h_ps[c][2] * dm_vec[c][2])
        })
        .sum();
    // Evaluate total condensed potential U_cond(m) = E_el + E_mel + int p_drv . e*(u, m) dV!
    let eval_u_ps2d = |eng: &mut FdmCpuElastodynamicsEngine, m_in: &[[f64; 3]]| -> Result<f64, EngineError> {
        let mut st_tmp = st_fm.clone();
        let mut h_tmp = Vec::new();
        let s = eng.eval_h_mel_and_energies_on_mech_grid(&mut st_tmp, m_in, &ani_fm, 0.5e-9, &mut h_tmp)?;
        // Add drive potential V_c * sum_c p_drv . e_v^*(c)
        let mut e_drv = 0.0;
        let rec = eng.reconstruct_cell_observables(&mut st_tmp, Some(m_in), Some(&ani_fm), 0.5e-9)?;
        let drv = &eng.scratch.cell_drive_stress;
        if !drv.is_empty() {
            for c in 0..4 {
                let et = rec.eps_tensor[c];
                let ev = [et[0], et[1], et[2], 2.0 * et[3], 2.0 * et[4], 2.0 * et[5]];
                for a in 0..6 {
                    e_drv += eng.grid.vc * drv[c][a] * ev[a];
                }
            }
        }
        Ok(s.e_el + s.e_mel + e_drv)
    };
    let eps_m = 1.0e-4_f64;
    let shift_m = |h: f64| -> Vec<[f64; 3]> {
        m_base
            .iter()
            .zip(&dm_vec)
            .map(|(mi, d)| [mi[0] + h * d[0], mi[1] + h * d[1], mi[2] + h * d[2]])
            .collect()
    };
    let up1 = eval_u_ps2d(&mut eng_fm, &shift_m(eps_m))?;
    let um1 = eval_u_ps2d(&mut eng_fm, &shift_m(-eps_m))?;
    let up2 = eval_u_ps2d(&mut eng_fm, &shift_m(2.0 * eps_m))?;
    let um2 = eval_u_ps2d(&mut eng_fm, &shift_m(-2.0 * eps_m))?;
    let fd_dm = (8.0 * (up1 - um1) - (up2 - um2)) / (12.0 * eps_m);
    let ps2d_variational_grad_rel_err = (fd_dm - ana_dm).abs() / fd_dm.abs().max(1.0e-30);

    // 3. Condensed Kelvin–Voigt viscosity damping in PlaneStress2D (no drives, initial velocity -> energy decays!)
    let mut plan_visc = plan_fm.clone();
    plan_visc.acoustic_drives.clear();
    plan_visc.mode = FdmMechanicalModeIR::VerletSubcycled;
    let mut inplane_eta = [[0.0; 6]; 6];
    for a in [0, 1, 5] { inplane_eta[a][a] = eta_ps[a][a]; }
    plan_visc.materials_voigt_lab[0].damping = MechanicalDampingIR::KelvinVoigt {
        viscosity_voigt_pa_s: mat6_to_upper21(&inplane_eta),
    };
    let mut eng_visc = FdmCpuElastodynamicsEngine::new(&plan_visc, [false, false, false])?;
    let mut st_v = eng_visc.initial_state();
    for i in 0..eng_visc.grid.n_fx {
        let p = eng_visc.grid.face_position(0, i);
        st_v.ux[i] = 1.0e-12 * (p[0] * 1.0e8);
        st_v.vx[i] = 1.0 * (p[0] * 1.0e8 - 1.0);
    }
    let e_v0 = {
        let r = eng_visc.reconstruct_cell_observables(&mut st_v, None, None, 0.0)?;
        r.energies.e_el + r.energies.e_kin_el
    };
    let dt_v = 0.25 * eng_visc.dt_explicit_cfl_s;
    eng_visc.mechanical_dt = Some(dt_v);
    for k in 0..40 {
        eng_visc.advance_stage_subcycled(&mut st_v, k as f64 * dt_v, dt_v, None, None, None)?;
    }
    let e_v1 = {
        let r = eng_visc.reconstruct_cell_observables(&mut st_v, None, None, 40.0 * dt_v)?;
        r.energies.e_el + r.energies.e_kin_el
    };
    let ps2d_viscous_energy_ratio = e_v1 / e_v0.max(1.0e-30);

    Ok(format!(
        "{{\"gamma_yz\":{:.16e},\"sigma_zz\":{:.16e},\"sigma_yz\":{:.16e},\"sigma_xz\":{:.16e},\
          \"ps2d_variational_grad_rel_err\":{:.16e},\"ps2d_viscous_energy_ratio\":{:.16e}}}",
        gamma_yz, sig3d[2], sig3d[3], sig3d[4], ps2d_variational_grad_rel_err, ps2d_viscous_energy_ratio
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

    // Exercise the REAL production `step_dp45_hermite_coupled` directly (zero local DP45 reimplementation!).
    let target = CoupledMechanicsTarget::SingleGrid {
        ani_mech: &ani_mech,
        mapping: None,
    };

    let llg_rhs_into = |eng: &mut FdmCpuElastodynamicsEngine,
                        st: &mut StaggeredMechanicalState,
                        m: &[[f64; 3]],
                        t: f64,
                        dm_out: &mut [[f64; 3]]|
     -> Result<(), EngineError> {
        let mut h_mel = Vec::new();
        let _ = eng.eval_h_mel_and_energies_on_mech_grid(st, m, &ani_mech, t, &mut h_mel)?;
        let pre = -gamma_0 / (1.0 + alpha_g * alpha_g);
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
            dm_out[c] = [
                pre * (mxh[0] + alpha_g * mxmxh[0]),
                pre * (mxh[1] + alpha_g * mxmxh[1]),
                pre * (mxh[2] + alpha_g * mxmxh[2]),
            ];
        }
        Ok(())
    };

    // Run REAL production `step_dp45_hermite_coupled` over [0, T] with macro-step `h_macro` and `dt_mech`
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
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                st.ux[i] = 1.0e-12 * (eng.grid.face_position(0, i)[0] * 1e8);
            }
        }
        eng.mechanical_dt = Some(dt_mech);
        let mut fsal_k1: Option<Vec<[f64; 3]>> = None;
        let mut fsal_reused = 0usize;
        let mut eta_u_positive = false;
        let cfg = CoupledMultirateStepConfig {
            atol_m: 1.0e-6,
            rtol_m: 1.0e-6,
            atol_u: 1.0e-18,
            rtol_u: 1.0e-6,
            renormalize_final_m: false,
            freeze_mechanics: freeze_u,
            force_accept: true,
        };

        for step in 0..n_macro {
            let t0 = step as f64 * h_macro;
            let out = step_dp45_hermite_coupled(
                eng,
                &mut st,
                &mut m,
                None,
                &mut fsal_k1,
                &target,
                t0,
                h_macro,
                cfg,
                &llg_rhs_into,
            )?;
            if out.fsal_reused {
                fsal_reused += 1;
            }
            if out.eta_u > 0.0 {
                eta_u_positive = true;
            }
        }
        Ok((m, st.ux, fsal_reused, eta_u_positive))
    };

    // Also verify REAL adaptive rejection + transactional StaggeredMechanicalState rollback when h is too large!
    let mut adaptive_rollback_verified = false;
    {
        let m0_u = [0.6_f64, 0.5_f64, (1.0 - 0.36 - 0.25_f64).sqrt()];
        let mut m_ad = vec![m0_u; nc];
        let mut st_ad = engine.initial_state();
        for i in 0..engine.grid.n_fx {
            if engine.grid.faces_x[i].active && !engine.grid.faces_x[i].is_dirichlet {
                st_ad.ux[i] = 1.0e-12 * (engine.grid.face_position(0, i)[0] * 1e8);
            }
        }
        let ux_before = st_ad.ux.clone();
        let step_before = st_ad.step_counter;
        engine.mechanical_dt = Some(0.5e-12);
        let mut fsal_ad: Option<Vec<[f64; 3]>> = None;
        let strict_cfg = CoupledMultirateStepConfig {
            atol_m: 1.0e-7,
            rtol_m: 1.0e-7,
            atol_u: 1.0e-20,
            rtol_u: 1.0e-7,
            renormalize_final_m: true,
            freeze_mechanics: false,
            force_accept: false,
        };
        let rej = step_dp45_hermite_coupled(
            &mut engine,
            &mut st_ad,
            &mut m_ad,
            None,
            &mut fsal_ad,
            &target,
            0.0,
            2.0e-11,
            strict_cfg,
            &llg_rhs_into,
        )?;
        if !rej.accepted
            && rej.eta_total > 1.0
            && st_ad.ux == ux_before
            && st_ad.step_counter == step_before
            && fsal_ad.is_some()
        {
            // Retry at smaller step reusing FSAL k1 -> must accept!
            let acc = step_dp45_hermite_coupled(
                &mut engine,
                &mut st_ad,
                &mut m_ad,
                None,
                &mut fsal_ad,
                &target,
                0.0,
                2.0e-14,
                strict_cfg,
                &llg_rhs_into,
            )?;
            adaptive_rollback_verified = acc.accepted && acc.fsal_reused && acc.eta_total <= 1.0;
        }
    }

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

    // 4. Quasistatic DP45 verification: exact RK stage equilibrium u*(m_stage) => O(h^5) convergence,
    //    exact mechanical equilibrium at committed m_next (< 1e-12), and exact FSAL consistency!
    let mut plan_qs = plan.clone();
    plan_qs.mode = FdmMechanicalModeIR::Quasistatic;
    plan_qs.picard_tolerance = Some(1.0e-14);
    let mut eng_qs = FdmCpuElastodynamicsEngine::new(&plan_qs, [false, false, false])?;
    let run_qs_dp45 = |eng: &mut FdmCpuElastodynamicsEngine,
                       h_macro: f64,
                       n_macro: usize|
     -> Result<(Vec<[f64; 3]>, StaggeredMechanicalState, Option<Vec<[f64; 3]>>), EngineError> {
        let m0_u = [0.6_f64, 0.5_f64, (1.0 - 0.36 - 0.25_f64).sqrt()];
        let mut m = vec![m0_u; nc];
        let mut st = eng.initial_state();
        eng.solve_quasistatic(&mut st, Some(&m), Some(&ani_mech), 0.0)?;
        let mut fsal_k1: Option<Vec<[f64; 3]>> = None;
        let cfg_qs = CoupledMultirateStepConfig {
            atol_m: 1.0e-6,
            rtol_m: 1.0e-6,
            atol_u: 1.0e-18,
            rtol_u: 1.0e-6,
            renormalize_final_m: false,
            freeze_mechanics: false,
            force_accept: true,
        };
        for step in 0..n_macro {
            let t0 = step as f64 * h_macro;
            let _ = step_dp45_hermite_coupled(
                eng,
                &mut st,
                &mut m,
                None,
                &mut fsal_k1,
                &target,
                t0,
                h_macro,
                cfg_qs,
                &llg_rhs_into,
            )?;
        }
        Ok((m, st, fsal_k1))
    };
    let (m_qs_ref, _, _) = run_qs_dp45(&mut eng_qs, t_total / 32.0, 32)?;
    let (m_qs_c, mut st_qs_c, fsal_qs_c) = run_qs_dp45(&mut eng_qs, t_total / 4.0, 4)?;
    let (m_qs_f, _, _) = run_qs_dp45(&mut eng_qs, t_total / 8.0, 8)?;
    let l2_m = |a: &[[f64; 3]], b: &[[f64; 3]]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    let quasistatic_dp45_order =
        (l2_m(&m_qs_c, &m_qs_ref) / l2_m(&m_qs_f, &m_qs_ref).max(1.0e-30)).log2();
    // Verify committed (st_qs_c, m_qs_c) is in exact mechanical equilibrium: ||F_tot(u, m_next)|| / ||F_mel(m_next)||!
    let mut fx_res = vec![0.0; eng_qs.grid.n_fx];
    let mut fy_res = vec![0.0; eng_qs.grid.n_fy];
    let mut fz_res = vec![0.0; eng_qs.grid.n_fz];
    let mut fx_rhs = vec![0.0; eng_qs.grid.n_fx];
    let mut fy_rhs = vec![0.0; eng_qs.grid.n_fy];
    let mut fz_rhs = vec![0.0; eng_qs.grid.n_fz];
    let zvx = vec![0.0; eng_qs.grid.n_fx];
    let zvy = vec![0.0; eng_qs.grid.n_fy];
    let zvz = vec![0.0; eng_qs.grid.n_fz];
    let mut g_res = st_qs_c.ghost_eps.clone();
    let mut b_res = Bdf2SurfaceHistory::zeros(g_res.len());
    let mut p_res = super::absorbers_and_drives::AdeCfsPmlState::default();
    let mut sc_res = ForceEvalScratch::default();
    evaluate_total_forces(
        &eng_qs.grid, &st_qs_c.ux, &st_qs_c.uy, &st_qs_c.uz, &zvx, &zvy, &zvz,
        Some(&m_qs_c), Some(&ani_mech), &eng_qs.drives, &eng_qs.pml, &eng_qs.thermal,
        t_total, 0.0, 0, false, &mut g_res, &mut b_res, &mut p_res, &mut sc_res,
        &mut fx_res, &mut fy_res, &mut fz_res,
    )?;
    let zux = vec![0.0; eng_qs.grid.n_fx];
    let zuy = vec![0.0; eng_qs.grid.n_fy];
    let zuz = vec![0.0; eng_qs.grid.n_fz];
    evaluate_total_forces(
        &eng_qs.grid, &zux, &zuy, &zuz, &zvx, &zvy, &zvz,
        Some(&m_qs_c), Some(&ani_mech), &eng_qs.drives, &eng_qs.pml, &eng_qs.thermal,
        t_total, 0.0, 0, false, &mut g_res, &mut b_res, &mut p_res, &mut sc_res,
        &mut fx_rhs, &mut fy_rhs, &mut fz_rhs,
    )?;
    let f_norm = |a: &[f64], b: &[f64], c: &[f64]| -> f64 {
        (a.iter().map(|x| x * x).sum::<f64>()
            + b.iter().map(|x| x * x).sum::<f64>()
            + c.iter().map(|x| x * x).sum::<f64>())
        .sqrt()
    };
    let quasistatic_final_residual =
        f_norm(&fx_res, &fy_res, &fz_res) / f_norm(&fx_rhs, &fy_rhs, &fz_rhs).max(1.0e-30);
    // Verify FSAL k7 matches fresh LLG RHS evaluated at (m_next, u*(m_next))!
    let mut k_fresh = vec![[0.0; 3]; nc];
    llg_rhs_into(&mut eng_qs, &mut st_qs_c, &m_qs_c, t_total, &mut k_fresh)?;
    let k_cached = fsal_qs_c.unwrap_or_else(|| vec![[0.0; 3]; nc]);
    let quasistatic_fsal_err = l2_m(&k_cached, &k_fresh) / l2_m(&k_fresh, &vec![[0.0; 3]; nc]).max(1.0e-30);

    Ok(format!(
        "{{\"order_fixed_ratio\":{:.16e},\"order_subcycled\":{:.16e},\
          \"order_frozen_strain\":{:.16e},\"fsal_reused_steps\":{},\
          \"hermite_eta_u_positive\":{},\"adaptive_rollback_verified\":{},\
          \"quasistatic_dp45_order\":{:.16e},\"quasistatic_final_residual\":{:.16e},\
          \"quasistatic_fsal_err\":{:.16e}}}",
        order_fixed,
        order_sub,
        order_frozen,
        f1.2,
        f1.3,
        adaptive_rollback_verified,
        quasistatic_dp45_order,
        quasistatic_final_residual,
        quasistatic_fsal_err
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

    // 3. Verify ADE-CFS-PML with "all" on x-periodic grid skips x-axis (activating only y/z)
    //    and fails closed on unrecognized face tokens.
    let mat_p = make_material_plan(1, "pbox", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut plan_per_pml = make_base_plan(
        [4, 4, 4],
        [dx, dx, dx],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_p.clone()],
        vec![1; 64],
    );
    plan_per_pml.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "all".to_string(),
        bc: MechanicalBoundaryConditionIR::AdeCfsPml {
            faces: vec!["all".to_string()],
            width_m: 10.0 * dx,
            target_reflection: 1.0e-6,
            f0_hz: 10.0e9,
        },
    });
    let eng_per_pml = FdmCpuElastodynamicsEngine::new(&plan_per_pml, [true, false, false])?;
    let periodic_x_skipped = eng_per_pml.pml.enabled
        && !eng_per_pml.pml.axes[0].active(false)
        && !eng_per_pml.pml.axes[0].active(true)
        && eng_per_pml.pml.axes[1].active(false)
        && eng_per_pml.pml.axes[1].active(true)
        && eng_per_pml.pml.axes[2].active(false)
        && eng_per_pml.pml.axes[2].active(true);

    let mut plan_bad_pml = make_base_plan(
        [4, 4, 4],
        [dx, dx, dx],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_p],
        vec![1; 64],
    );
    plan_bad_pml.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "unassigned_pml_face".to_string(),
        bc: MechanicalBoundaryConditionIR::AdeCfsPml {
            faces: vec!["unassigned_pml_face".to_string()],
            width_m: 10.0 * dx,
            target_reflection: 1.0e-6,
            f0_hz: 10.0e9,
        },
    });
    let invalid_face_failed_closed =
        FdmCpuElastodynamicsEngine::new(&plan_bad_pml, [false, false, false]).is_err();

    Ok(format!(
        "{{\"transfer_func_err\":{:.16e},\"reflection_coeff\":{:.16e},\
          \"periodic_x_skipped\":{},\"invalid_face_failed_closed\":{}}}",
        transfer_func_err, reflection_coeff, periodic_x_skipped, invalid_face_failed_closed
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

    // Also verify FDT thermal bath equipartition on ImexZHevi and ImplicitHht (Finding 8)!
    let mut plan_imex = plan.clone();
    plan_imex.mode = FdmMechanicalModeIR::ImexZHevi;
    let mut eng_imex = FdmCpuElastodynamicsEngine::new(&plan_imex, [false, true, true])?;
    let mut st_imex = eng_imex.initial_state();
    eng_imex.mechanical_dt = Some(dt);
    let mut sum_ekin_imex = 0.0_f64;
    for step in 0..3000 {
        eng_imex.advance_stage_subcycled(&mut st_imex, step as f64 * dt, dt, None, None, None)?;
        if step >= 600 {
            sum_ekin_imex += eng_imex.grid.kinetic_energy(&st_imex.vx, &st_imex.vy, &st_imex.vz);
        }
    }
    let imex_ekin_ratio = ((sum_ekin_imex / 2400.0) / n_dof as f64) / (0.5 * kbt);

    let mut plan_hht = plan.clone();
    plan_hht.mode = FdmMechanicalModeIR::ImplicitHht;
    plan_hht.hht_alpha = 0.0;
    let mut eng_hht = FdmCpuElastodynamicsEngine::new(&plan_hht, [false, true, true])?;
    let mut st_hht = eng_hht.initial_state();
    let dt_hht = 5.0e-13_f64;
    eng_hht.mechanical_dt = Some(dt_hht);
    let mut sum_ekin_hht = 0.0_f64;
    for step in 0..2000 {
        eng_hht.advance_stage_subcycled(&mut st_hht, step as f64 * dt_hht, dt_hht, None, None, None)?;
        if step >= 400 {
            sum_ekin_hht += eng_hht.grid.kinetic_energy(&st_hht.vx, &st_hht.vy, &st_hht.vz);
        }
    }
    let hht_ekin_ratio = ((sum_ekin_hht / 1600.0) / n_dof as f64) / (0.5 * kbt);

    Ok(format!(
        "{{\"nonzero_mode_count\":{},\"mean_ekin_over_half_kbt\":{:.16e},\
          \"mean_epot_over_half_kbt\":{:.16e},\"mean_etot_over_kbt\":{:.16e},\
          \"imex_ekin_over_half_kbt\":{:.16e},\"hht_ekin_over_half_kbt\":{:.16e}}}",
        n_dof,
        mean_ekin_per_mode / (0.5 * kbt),
        mean_epot_per_mode / (0.5 * kbt),
        mean_etot_per_mode / kbt,
        imex_ekin_ratio,
        hht_ekin_ratio
    ))
}

// ---------------------------------------------------------------------------
// Probe 12: Real 4-subgrid Lebedev4Grid on heterogeneous triclinic interface
// ---------------------------------------------------------------------------
fn probe_lebedev4_triclinic_interface() -> Result<String, EngineError> {
    // Heterogeneous triclinic A/B checkerboard in 3D with strong off-diagonal couplings!
    let mut c_a = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    c_a[0][3] = 32.0e9;
    c_a[3][0] = 32.0e9;
    c_a[0][5] = 45.0e9;
    c_a[5][0] = 45.0e9;
    c_a[1][4] = -28.0e9;
    c_a[4][1] = -28.0e9;
    c_a[3][5] = 22.0e9;
    c_a[5][3] = 22.0e9;

    let mut c_b = isotropic_mat6(40.0e9, 0.28);
    c_b[0][4] = -6.0e9;
    c_b[4][0] = -6.0e9;
    c_b[2][5] = 5.0e9;
    c_b[5][2] = 5.0e9;

    let mat_a = make_material_plan(
        1,
        "triclinic_A",
        true,
        5170.0,
        &c_a,
        MechanicalDampingIR::None,
        Some(MagnetostrictionLawIR::Cubic {
            name: "yig".to_string(),
            b1: 3.48e5,
            b2: 6.96e5,
        }),
        true,
        false,
    );
    let mat_b = make_material_plan(
        2,
        "triclinic_B",
        false,
        2400.0,
        &c_b,
        MechanicalDampingIR::None,
        None,
        false,
        false,
    );
    let mut mask = Vec::with_capacity(8);
    for iz in 0..2 {
        for iy in 0..2 {
            for ix in 0..2 {
                mask.push(if (ix + iy + iz) % 2 == 0 { 1 } else { 2 });
            }
        }
    }
    let mut plan = make_base_plan(
        [2, 2, 2],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Lebedev4Grid,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_a, mat_b],
        mask,
    );
    plan.include_lattice_rotation = true;
    plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "z-".to_string(),
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".to_string() },
    });

    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false, false, false])?;
    let leb = engine
        .lebedev
        .as_ref()
        .ok_or_else(|| EngineError::new("expected Lebedev4Grid to be active"))?
        .clone();
    let theta_all_one = engine.grid.theta_cell.iter().all(|&t| (t - 1.0).abs() <= 1.0e-15);

    let ani_mech = vec![
        CellMagneticAnisotropy {
            ms: 140.0e3,
            ku1: 1.5e5,
            anis_u: [0.0, 0.0, 1.0],
            kc1: -5.0e4,
            cubic_rot: CellMagneticAnisotropy::identity_axes(),
        };
        8
    ];
    let m_field = vec![[0.6_f64, 0.48_f64, (1.0 - 0.36 - 0.2304_f64).sqrt()]; 8];

    // 1. Check strict SPD elastic energy and central-FD power identity `<F, v> == -dU/du . v`!
    let mut st = engine.initial_state();
    {
        let ls = st.lebedev.as_mut().unwrap();
        for s in 0..4 {
            for (i, n) in leb.disp_nodes[s].iter().enumerate() {
                if !n.active {
                    continue;
                }
                let p = n.pos;
                let u_val = [
                    1.0e-12 * (0.4 * p[0] * 1e8 + 0.7 * p[1] * 1e8 + 0.3 * p[2] * 1e8),
                    1.0e-12 * (-0.5 * p[0] * 1e8 + 0.6 * p[1] * 1e8 + 0.2 * p[2] * 1e8),
                    1.0e-12 * (0.3 * p[0] * 1e8 - 0.4 * p[1] * 1e8 + 0.8 * p[2] * 1e8),
                ];
                let v_val = [
                    1.0e-3 * (0.5 * p[0] * 1e8 - 0.3 * p[1] * 1e8 + 0.6 * p[2] * 1e8),
                    1.0e-3 * (0.2 * p[0] * 1e8 + 0.4 * p[1] * 1e8 - 0.5 * p[2] * 1e8),
                    1.0e-3 * (-0.4 * p[0] * 1e8 + 0.7 * p[1] * 1e8 + 0.2 * p[2] * 1e8),
                ];
                for a in 0..3 {
                    if !n.dirichlet_mask[a] {
                        ls.u[s][i][a] = u_val[a];
                        ls.v[s][i][a] = v_val[a];
                    }
                }
            }
        }
    }
    let ls_ref = st.lebedev.as_ref().unwrap().clone();
    let mut f_buf: [Vec<[f64; 3]>; 4] = std::array::from_fn(|s| vec![[0.0; 3]; leb.disp_nodes[s].len()]);
    let (e_el0, _e_mel0) = leb.evaluate_forces_and_energies(
        &ls_ref.u,
        None,
        Some(&m_field),
        Some(&ani_mech),
        None,
        true,
        Some(&mut f_buf),
        None,
    );
    let mut f_dot_v = 0.0;
    for s in 0..4 {
        for i in 0..f_buf[s].len() {
            for a in 0..3 {
                f_dot_v += f_buf[s][i][a] * ls_ref.v[s][i][a];
            }
        }
    }
    let eps_u = 1.0e-12_f64;
    let mut u_p = ls_ref.u.clone();
    let mut u_m = ls_ref.u.clone();
    for s in 0..4 {
        for i in 0..u_p[s].len() {
            for a in 0..3 {
                u_p[s][i][a] += eps_u * ls_ref.v[s][i][a];
                u_m[s][i][a] -= eps_u * ls_ref.v[s][i][a];
            }
        }
    }
    let (ep_el, ep_mel) = leb.evaluate_forces_and_energies(
        &u_p,
        None,
        Some(&m_field),
        Some(&ani_mech),
        None,
        true,
        None,
        None,
    );
    let (em_el, em_mel) = leb.evaluate_forces_and_energies(
        &u_m,
        None,
        Some(&m_field),
        Some(&ani_mech),
        None,
        true,
        None,
        None,
    );
    let fd_du = ((ep_el + ep_mel) - (em_el + em_mel)) / (2.0 * eps_u);
    let force_fd_rel_err = (fd_du + f_dot_v).abs() / fd_du.abs().max(1.0e-30);

    // 2. Symplectic Verlet evolution on real Lebedev4Grid over 100 steps -> strictly bounded total energy!
    let dt = 0.10 * engine.dt_explicit_cfl_s;
    engine.mechanical_dt = Some(dt);
    let mut h_tmp = Vec::new();
    let s0 = engine.eval_h_mel_and_energies_on_mech_grid(&mut st, &m_field, &ani_mech, 0.0, &mut h_tmp)?;
    let e_tot_0 = s0.e_el + s0.e_mel + s0.e_kin_el;
    let mut max_rel_drift = 0.0_f64;
    for k in 0..100 {
        engine.advance_stage_subcycled(
            &mut st,
            k as f64 * dt,
            dt,
            Some(&m_field),
            Some(&m_field),
            Some(&ani_mech),
        )?;
        let sk = engine.eval_h_mel_and_energies_on_mech_grid(
            &mut st,
            &m_field,
            &ani_mech,
            (k + 1) as f64 * dt,
            &mut h_tmp,
        )?;
        let e_tot_k = sk.e_el + sk.e_mel + sk.e_kin_el;
        max_rel_drift = max_rel_drift.max((e_tot_k - e_tot_0).abs() / e_tot_0.abs().max(1.0e-30));
    }

    // 3. Quasistatic equilibrium solve on Lebedev4Grid
    let mut st_qs = engine.initial_state();
    let qs_rep = engine.solve_quasistatic(&mut st_qs, Some(&m_field), Some(&ani_mech), 0.0)?;

    // 4. Fail-closed checks on Lebedev4Grid for unsupported features (PrescribedTraction, Thermal, LK, unknown object_id)
    let mut plan_tr = plan.clone();
    plan_tr.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "z+".to_string(),
        bc: MechanicalBoundaryConditionIR::PrescribedTraction {
            surface: "z+".to_string(),
            t: [0.0, 0.0, 1.0e6],
        },
    });
    let tr_rejected = FdmCpuElastodynamicsEngine::new(&plan_tr, [false, false, false]).is_err();

    let mut plan_th = plan.clone();
    plan_th.thermal_temperature_k = 300.0;
    plan_th.materials_voigt_lab[0].thermal_bath_enabled = true;
    let th_rejected = FdmCpuElastodynamicsEngine::new(&plan_th, [false, false, false]).is_err();

    let mut plan_lk = plan.clone();
    plan_lk.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "z+".to_string(),
        bc: MechanicalBoundaryConditionIR::LysmerKuhlemeyer {
            surface: "z+".to_string(),
        },
    });
    let lk_rejected = FdmCpuElastodynamicsEngine::new(&plan_lk, [false, false, false]).is_err();

    let mut plan_bad_oid = plan.clone();
    plan_bad_oid.boundary_conditions[0].object_id = Some("nonexistent_body".to_string());
    let bad_oid_rejected =
        FdmCpuElastodynamicsEngine::new(&plan_bad_oid, [false, false, false]).is_err();

    let unsupported_features_failed_closed =
        tr_rejected && th_rejected && lk_rejected && bad_oid_rejected;

    // 5. Verify Lebedev4Grid `all_exterior` RollerSymmetry:
    //    (a) on bonded 2-layer stack (iz=0 triclinic_A, iz=1 triclinic_B), `triclinic_A:all`
    //        MUST NOT pin internal bonded interface nodes at z=10nm while constraining exposed z=0!
    let mut plan_stack = plan.clone();
    plan_stack.material_id_mask = vec![1, 1, 1, 1, 2, 2, 2, 2];
    plan_stack.boundary_conditions = vec![ResolvedFdmMechanicalBcPlanIR {
        object_id: Some("triclinic_A".to_string()),
        surface: "all".to_string(),
        bc: MechanicalBoundaryConditionIR::RollerSymmetry {
            surface: "triclinic_A:all".to_string(),
        },
    }];
    let eng_stack = FdmCpuElastodynamicsEngine::new(&plan_stack, [false, false, false])?;
    let leb_stack = eng_stack
        .lebedev
        .as_ref()
        .ok_or_else(|| EngineError::new("expected Lebedev4Grid on bonded stack"))?;
    let eps_p = 1.0e-15;
    let stack_iface_corner_free = leb_stack.disp_nodes[0].iter().any(|n| {
        n.active
            && (n.pos[0] - 10.0e-9).abs() < eps_p
            && (n.pos[1] - 10.0e-9).abs() < eps_p
            && (n.pos[2] - 10.0e-9).abs() < eps_p
            && n.dirichlet_mask == [false, false, false]
    });
    let stack_iface_zfaces_free = leb_stack.disp_nodes[3]
        .iter()
        .filter(|n| n.active && (n.pos[2] - 10.0e-9).abs() < eps_p)
        .all(|n| n.dirichlet_mask == [false, false, false]);
    let stack_bottom_zfaces_pinned = leb_stack.disp_nodes[3]
        .iter()
        .filter(|n| n.active && n.pos[2].abs() < eps_p)
        .all(|n| n.dirichlet_mask[2]);
    let all_exterior_roller_interface_free =
        stack_iface_corner_free && stack_iface_zfaces_free && stack_bottom_zfaces_pinned;

    //    (b) on stepped 4x2x2 body (base iz=0 all 1, cap iz=1 ix in 1..3), `all` RollerSymmetry
    //        MUST constrain both s=3 face-center and s=0 corner on the exposed lower shoulder (z=10nm),
    //        while leaving interior node (x=20nm, y=10nm, z=10nm) free!
    let mut step_mask = vec![0u16; 4 * 2 * 2];
    for iy in 0..2 {
        for ix in 0..4 {
            step_mask[iy * 4 + ix] = 1;
        }
        for ix in 1..3 {
            step_mask[(2 + iy) * 4 + ix] = 1;
        }
    }
    let mut plan_step = make_base_plan(
        [4, 2, 2],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Lebedev4Grid,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![plan.materials_voigt_lab[0].clone()],
        step_mask,
    );
    plan_step.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        object_id: None,
        surface: "all".to_string(),
        bc: MechanicalBoundaryConditionIR::RollerSymmetry {
            surface: "all".to_string(),
        },
    });
    let eng_step = FdmCpuElastodynamicsEngine::new(&plan_step, [false, false, false])?;
    let leb_step = eng_step
        .lebedev
        .as_ref()
        .ok_or_else(|| EngineError::new("expected Lebedev4Grid on stepped body"))?;
    let shoulder_face_pinned = leb_step.disp_nodes[3].iter().any(|n| {
        n.active
            && (n.pos[0] - 5.0e-9).abs() < eps_p
            && (n.pos[1] - 5.0e-9).abs() < eps_p
            && (n.pos[2] - 10.0e-9).abs() < eps_p
            && n.dirichlet_mask[2]
    });
    let shoulder_corner_pinned = leb_step.disp_nodes[0].iter().any(|n| {
        n.active
            && n.pos[0].abs() < eps_p
            && (n.pos[1] - 10.0e-9).abs() < eps_p
            && (n.pos[2] - 10.0e-9).abs() < eps_p
            && n.dirichlet_mask[2]
    });
    let step_interior_free = leb_step.disp_nodes[0].iter().any(|n| {
        n.active
            && (n.pos[0] - 20.0e-9).abs() < eps_p
            && (n.pos[1] - 10.0e-9).abs() < eps_p
            && (n.pos[2] - 10.0e-9).abs() < eps_p
            && n.dirichlet_mask == [false, false, false]
    });
    let all_exterior_roller_step_corners_ok =
        shoulder_face_pinned && shoulder_corner_pinned && step_interior_free;

    Ok(format!(
        "{{\"lebedev_active\":true,\"theta_all_one\":{},\"elastic_energy_initial\":{:.16e},\
          \"force_fd_rel_err\":{:.16e},\"verlet_max_energy_drift\":{:.16e},\
          \"quasistatic_rel_residual\":{:.16e},\"unsupported_features_failed_closed\":{},\
          \"all_exterior_roller_interface_free\":{},\"all_exterior_roller_step_corners_ok\":{}}}",
        theta_all_one,
        e_el0,
        force_fd_rel_err,
        max_rel_drift,
        qs_rep.rel_residual,
        unsupported_features_failed_closed,
        all_exterior_roller_interface_free,
        all_exterior_roller_step_corners_ok
    ))
}

// ---------------------------------------------------------------------------
// Probe 13: Multilayer exact partial-fill (f_c = 0.5) & overlapping-layer adjointness
// ---------------------------------------------------------------------------
fn probe_multilayer_partial_fill_adjoint() -> Result<String, EngineError> {
    let c_yig = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let mat = make_material_plan(
        1,
        "ml_slab",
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
        [2, 2, 2],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat],
        vec![1; 8],
    );
    plan.include_lattice_rotation = true;
    let engine = FdmCpuElastodynamicsEngine::new(&plan, [false, false, false])?;
    let grid = &engine.grid;
    let nc = grid.cell_count();
    let vc = grid.vc;

    // Layer 0: partial fill f_c = 0.5 on cells 0..4 (z=0), V_nat = 0.5 * vc, Ms = 140 kA/m, Ku1 = 2e5, u = [0, 0, 1]
    // Layer 1: overlaps cells 2..6 (f_c = 0.35 on cells 2,3; f_c = 0.75 on cells 4,5), Ms = 800 kA/m,
    //          Ku1 = 4.5e5, u = [1/sqrt(2), 1/sqrt(2), 0], Kc1 = -6e4, rotated cubic axes!
    let mut cell_overlaps = vec![Vec::new(); nc];
    for c in 0..4 {
        cell_overlaps[c].push(MultilayerCellOverlap {
            layer: 0,
            native_idx: c,
            overlap_vol: 0.5 * vc,
        });
    }
    for (idx, &c) in [2usize, 3, 4, 5].iter().enumerate() {
        let frac = if c < 4 { 0.35 } else { 0.75 };
        cell_overlaps[c].push(MultilayerCellOverlap {
            layer: 1,
            native_idx: idx,
            overlap_vol: frac * vc,
        });
    }
    let inv_s2 = 1.0 / 2.0_f64.sqrt();
    let ani_l0 = vec![
        CellMagneticAnisotropy {
            ms: 140.0e3,
            ku1: 2.0e5,
            anis_u: [0.0, 0.0, 1.0],
            kc1: -3.0e4,
            cubic_rot: CellMagneticAnisotropy::identity_axes(),
        };
        4
    ];
    let ani_l1 = vec![
        CellMagneticAnisotropy {
            ms: 800.0e3,
            ku1: 4.5e5,
            anis_u: [inv_s2, inv_s2, 0.0],
            kc1: -6.0e4,
            cubic_rot: CellMagneticAnisotropy::rotation_from_two_axes([1.0, 0.4, -0.2], [-0.4, 1.0, 0.3]),
        };
        4
    ];
    let table = MultilayerOverlapTable {
        cell_overlaps,
        layer_anis: vec![ani_l0, ani_l1],
        layer_native_volumes: vec![0.5 * vc, 0.6 * vc],
    };
    let mapping = MultilayerMagneticMapping::from_overlap_table(table, vec![[2, 2, 1], [2, 2, 1]]);

    // Non-uniform smooth displacement u, velocity v, and distinct layer magnetizations m0, m1 + tangents dm0, dm1
    let mut ux = vec![0.0; grid.n_fx];
    let mut uy = vec![0.0; grid.n_fy];
    let mut uz = vec![0.0; grid.n_fz];
    let mut vx = vec![0.0; grid.n_fx];
    let mut vy = vec![0.0; grid.n_fy];
    let mut vz = vec![0.0; grid.n_fz];
    for i in 0..grid.n_fx {
        let p = grid.face_position(0, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        ux[i] = 1e-13 * (0.4 * x + 0.6 * y - 0.3 * z + 0.15 * y * z);
        vx[i] = 1e-3 * (0.3 * x - 0.7 * y + 0.5 * z);
    }
    for i in 0..grid.n_fy {
        let p = grid.face_position(1, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        uy[i] = 1e-13 * (-0.5 * x + 0.3 * y + 0.7 * z - 0.1 * x * z);
        vy[i] = 1e-3 * (0.5 * x + 0.6 * y - 0.4 * z);
    }
    for i in 0..grid.n_fz {
        let p = grid.face_position(2, i);
        let (x, y, z) = (p[0] * 1e8, p[1] * 1e8, p[2] * 1e8);
        uz[i] = 1e-13 * (0.6 * x - 0.2 * y + 0.5 * z + 0.2 * x * y);
        vz[i] = 1e-3 * (-0.6 * x + 0.4 * y + 0.3 * z);
    }

    let make_m_dm = |seed: f64| -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
        let mut mv = Vec::with_capacity(4);
        let mut dmv = Vec::with_capacity(4);
        for i in 0..4 {
            let f = seed + i as f64 * 0.37;
            let raw = [0.5 + 0.3 * f.sin(), -0.4 + 0.25 * f.cos(), 0.7 + 0.1 * (2.0 * f).sin()];
            let n = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
            let mi = [raw[0] / n, raw[1] / n, raw[2] / n];
            let tr = [0.7 * f.cos(), 0.4 * f.sin(), -0.5];
            let dot = tr[0] * mi[0] + tr[1] * mi[1] + tr[2] * mi[2];
            mv.push(mi);
            dmv.push([tr[0] - dot * mi[0], tr[1] - dot * mi[1], tr[2] - dot * mi[2]]);
        }
        (mv, dmv)
    };
    let (m0, dm0) = make_m_dm(0.5);
    let (m1, dm1) = make_m_dm(2.1);

    let eval_u_ml = |ux_i: &[f64],
                     uy_i: &[f64],
                     uz_i: &[f64],
                     ml0: &[[f64; 3]],
                     ml1: &[[f64; 3]]|
     -> Result<f64, EngineError> {
        let refs = [ml0, ml1];
        let src = MechanicalMagneticSource::Multilayer {
            table: &mapping.table,
            layer_ms: &refs,
        };
        let mut g = vec![0.0; grid.ghost_edges.len()];
        solve_boundary_ghost_closure_with_source(
            grid, ux_i, uy_i, uz_i, src, None, None, None, false, false,
            GhostClosureConfig::default(), &mut g,
        )?;
        let mut ee = [Vec::new(), Vec::new(), Vec::new()];
        let mut eo = [Vec::new(), Vec::new(), Vec::new()];
        grid.compute_edge_kinematics(ux_i, uy_i, uz_i, &g, false, &mut ee, &mut eo);
        let mut ce = vec![[0.0; 6]; nc];
        let mut co = vec![[0.0; 3]; nc];
        grid.compute_cell_strains_and_rotations(ux_i, uy_i, uz_i, &ee, &eo, &mut ce, &mut co);
        let e_el = grid.evaluate_elastic_energy_with_mag_source(&ce, &ee, src, None, false);
        let e_mel = grid.accumulate_h_mel_multilayer(
            &mapping.table,
            &refs,
            &ce,
            &co,
            None,
            false,
            None,
            None,
        );
        Ok(e_el + e_mel)
    };

    // Analytical forces F and layer H_mel
    let refs = [m0.as_slice(), m1.as_slice()];
    let src = MechanicalMagneticSource::Multilayer {
        table: &mapping.table,
        layer_ms: &refs,
    };
    let mut ghost = vec![0.0; grid.ghost_edges.len()];
    let mut bdf_h = Bdf2SurfaceHistory::zeros(grid.ghost_edges.len());
    let mut pml_s = super::absorbers_and_drives::AdeCfsPmlState::default();
    let mut scratch = ForceEvalScratch::default();
    let mut fx = vec![0.0; grid.n_fx];
    let mut fy = vec![0.0; grid.n_fy];
    let mut fz = vec![0.0; grid.n_fz];
    let zvx = vec![0.0; grid.n_fx];
    let zvy = vec![0.0; grid.n_fy];
    let zvz = vec![0.0; grid.n_fz];
    evaluate_total_forces_ex(
        grid, &ux, &uy, &uz, &zvx, &zvy, &zvz, src,
        &engine.drives, &engine.pml, &engine.thermal, 0.0, 0.0, 0, false, false,
        &mut ghost, &mut bdf_h, &mut pml_s, &mut scratch, &mut fx, &mut fy, &mut fz,
    )?;

    // Check force FD: -<F, v> == dU/du . v
    let neg_f_dot_v: f64 = -(fx.iter().zip(&vx).map(|(a, b)| a * b).sum::<f64>()
        + fy.iter().zip(&vy).map(|(a, b)| a * b).sum::<f64>()
        + fz.iter().zip(&vz).map(|(a, b)| a * b).sum::<f64>());
    let eps_u = 1.0e-13_f64;
    let uxp: Vec<f64> = ux.iter().zip(&vx).map(|(u, v)| u + eps_u * v).collect();
    let uyp: Vec<f64> = uy.iter().zip(&vy).map(|(u, v)| u + eps_u * v).collect();
    let uzp: Vec<f64> = uz.iter().zip(&vz).map(|(u, v)| u + eps_u * v).collect();
    let uxm: Vec<f64> = ux.iter().zip(&vx).map(|(u, v)| u - eps_u * v).collect();
    let uym: Vec<f64> = uy.iter().zip(&vy).map(|(u, v)| u - eps_u * v).collect();
    let uzm: Vec<f64> = uz.iter().zip(&vz).map(|(u, v)| u - eps_u * v).collect();
    let fd_du = (eval_u_ml(&uxp, &uyp, &uzp, &m0, &m1)? - eval_u_ml(&uxm, &uym, &uzm, &m0, &m1)?)
        / (2.0 * eps_u);
    let fd_force_rel_err = (fd_du - neg_f_dot_v).abs() / fd_du.abs().max(1.0e-30);

    // Check H_mel FD across BOTH partial-fill + overlapping layers!
    let mut h0 = vec![[0.0; 3]; 4];
    let mut h1 = vec![[0.0; 3]; 4];
    {
        let mut h_refs: [&mut [[f64; 3]]; 2] = [h0.as_mut_slice(), h1.as_mut_slice()];
        let _ = grid.accumulate_h_mel_multilayer(
            &mapping.table,
            &refs,
            &scratch.cell_e_voigt,
            &scratch.cell_omega,
            None,
            false,
            Some(&mut h_refs),
            None,
        );
    }
    let mut ana_dm = 0.0_f64;
    for (l_idx, (hl, dml)) in [(&h0, &dm0), (&h1, &dm1)].iter().enumerate() {
        let v_nat = mapping.table.layer_native_volumes[l_idx];
        for i in 0..4 {
            let ms = mapping.table.layer_anis[l_idx][i].ms;
            ana_dm += -v_nat
                * MU0
                * ms
                * (hl[i][0] * dml[i][0] + hl[i][1] * dml[i][1] + hl[i][2] * dml[i][2]);
        }
    }
    // Linear strain in the mechanical cell index, with m parallel to x or y in
    // the two layers. Part of native cell (layer 0, index 0) extends into cell 6.
    let mut density_table = mapping.table.clone();
    density_table.cell_overlaps[0][0].overlap_vol = 0.25 * vc;
    density_table.cell_overlaps[6].push(MultilayerCellOverlap {
        layer: 0, native_idx: 0, overlap_vol: 0.25 * vc,
    });
    let mx = [[1.0, 0.0, 0.0]; 4];
    let my = [[0.0, 1.0, 0.0]; 4];
    let density_strain: Vec<_> = (0..nc).map(|c| [1e-4 * (c+1) as f64, 0., 0., 0., 0., 0.]).collect();
    let density_rotation = vec![[0.0; 3]; nc];
    let mut native = [vec![0.0; 4], vec![0.0; 4]];
    let mut mechanical = vec![0.0; nc];
    let integrated = grid.accumulate_multilayer_mel_outputs(&density_table, &[&mx, &my],
        &density_strain, &density_rotation, None, false, None, Some(&mut mechanical), Some(&mut native));
    let unit = 3.48e5 * 1e-4 / 3.0;
    let expected = [
        [8.0*unit, 4.0*unit, 6.0*unit, 8.0*unit],
        [-3.0*0.35/0.6*unit, -4.0*0.35/0.6*unit, -5.0*0.75/0.6*unit, -6.0*0.75/0.6*unit],
    ];
    let native_density_relative_error = native.iter().flatten().zip(expected.iter().flatten())
        .map(|(value, target)| (value-target).abs() / target.abs()).fold(0.0_f64, f64::max);
    let native_joules: f64 = native.iter().zip(&density_table.layer_native_volumes)
        .map(|(row, volume)| row.iter().sum::<f64>() * volume).sum();
    let partition_relative_error = (integrated - native_joules).abs()
        .max((integrated - vc * mechanical.iter().sum::<f64>()).abs()) / integrated.abs();

    let eps_m = 1.0e-4_f64;
    let shift = |base: &[[f64; 3]], d: &[[f64; 3]], h: f64| -> Vec<[f64; 3]> {
        base.iter()
            .zip(d)
            .map(|(a, b)| [a[0] + h * b[0], a[1] + h * b[1], a[2] + h * b[2]])
            .collect()
    };
    let up1 = eval_u_ml(&ux, &uy, &uz, &shift(&m0, &dm0, eps_m), &shift(&m1, &dm1, eps_m))?;
    let um1 = eval_u_ml(&ux, &uy, &uz, &shift(&m0, &dm0, -eps_m), &shift(&m1, &dm1, -eps_m))?;
    let up2 = eval_u_ml(&ux, &uy, &uz, &shift(&m0, &dm0, 2.0 * eps_m), &shift(&m1, &dm1, 2.0 * eps_m))?;
    let um2 = eval_u_ml(&ux, &uy, &uz, &shift(&m0, &dm0, -2.0 * eps_m), &shift(&m1, &dm1, -2.0 * eps_m))?;
    let fd_dm = (8.0 * (up1 - um1) - (up2 - um2)) / (12.0 * eps_m);
    let fd_h_mel_rel_err = (fd_dm - ana_dm).abs() / fd_dm.abs().max(1.0e-30);

    Ok(format!(
        "{{\"fd_force_rel_err\":{fd_force_rel_err:.16e},\"fd_h_mel_rel_err\":{fd_h_mel_rel_err:.16e},\"native_density_relative_error\":{native_density_relative_error:.16e},\"energy_partition_relative_error\":{partition_relative_error:.16e}}}"
    ))
}

// ---------------------------------------------------------------------------
// Probe 14: Lysmer–Kuhlemeyer shear impedance, IDT cos() phase, & Tabulated envelope
// ---------------------------------------------------------------------------
fn probe_lysmer_kuhlemeyer_and_tabulated_envelope() -> Result<String, EngineError> {
    // 1. Shear wave (u_x propagating along z) hitting Lysmer–Kuhlemeyer vs TractionFree z+ boundary!
    let c_iso = isotropic_mat6(200.0e9, 0.3);
    let rho = 5000.0_f64;
    let dz = 10.0e-9_f64;
    let nz = 48u32;
    let v_t = (c_iso[4][4] / rho).sqrt();
    let build_shear_bar = |use_lk: bool| -> Result<FdmCpuElastodynamicsEngine, EngineError> {
        let mat = make_material_plan(1, "bar", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
        let mut plan = make_base_plan(
            [1, 1, nz],
            [dz, dz, dz],
            FdmMechanicalLayoutIR::Virieux3d,
            FdmMechanicalModeIR::VerletSubcycled,
            vec![mat],
            vec![1; nz as usize],
        );
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            object_id: Some("bar".to_string()),
            surface: "z-".to_string(),
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".to_string() },
        });
        if use_lk {
            plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
                object_id: Some("bar".to_string()),
                surface: "z+".to_string(),
                bc: MechanicalBoundaryConditionIR::LysmerKuhlemeyer { surface: "z+".to_string() },
            });
        }
        FdmCpuElastodynamicsEngine::new(&plan, [true, true, false])
    };
    let mut eng_lk = build_shear_bar(true)?;
    let mut eng_free = build_shear_bar(false)?;
    let mut st_lk = eng_lk.initial_state();
    let mut st_free = eng_free.initial_state();
    let z0 = 24.0 * dz;
    let sig = 4.0 * dz;
    for (eng, st) in [(&eng_lk, &mut st_lk), (&eng_free, &mut st_free)] {
        for i in 0..eng.grid.n_fx {
            if eng.grid.faces_x[i].active && !eng.grid.faces_x[i].is_dirichlet {
                let z = eng.grid.face_position(0, i)[2];
                let arg = (z - z0) / sig;
                let u0 = 1.0e-12 * (-0.5 * arg * arg).exp();
                let v0 = v_t * ((z - z0) / (sig * sig)) * u0; // pure +z propagating shear pulse!
                st.ux[i] = u0;
                st.vx[i] = v0;
            }
        }
    }
    let dt = 0.35 * dz / v_t;
    eng_lk.mechanical_dt = Some(dt);
    eng_free.mechanical_dt = Some(dt);
    // Run 120 steps (~42 cells travel -> pulse reaches z+ at 24 cells and gets absorbed by LK!)
    for step in 0..120 {
        let t = step as f64 * dt;
        eng_lk.advance_stage_subcycled(&mut st_lk, t, dt, None, None, None)?;
        eng_free.advance_stage_subcycled(&mut st_free, t, dt, None, None, None)?;
    }
    let e_lk = {
        let r = eng_lk.reconstruct_cell_observables(&mut st_lk, None, None, 120.0 * dt)?;
        r.energies.e_el + r.energies.e_kin_el
    };
    let e_free = {
        let r = eng_free.reconstruct_cell_observables(&mut st_free, None, None, 120.0 * dt)?;
        r.energies.e_el + r.energies.e_kin_el
    };
    let lk_shear_energy_ratio = e_lk / e_free.max(1.0e-30);

    // 2. IDT cos(2*pi*f*t + phi) at t = 0 with phase = 0 must be NONZERO (+1.0)!
    let mat_idt = make_material_plan(1, "slab", false, rho, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut plan_idt = make_base_plan(
        [8, 2, 2],
        [10.0e-9; 3],
        FdmMechanicalLayoutIR::Virieux3d,
        FdmMechanicalModeIR::VerletSubcycled,
        vec![mat_idt],
        vec![1; 32],
    );
    plan_idt.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
        drive_id: "idt_cos".to_string(),
        object_id: "slab".to_string(),
        geometry_name: "slab".to_string(),
        drive: AcousticDriveIR::IdtSurfaceTraction {
            drive_id: "idt_cos".to_string(),
            object_id: "slab".to_string(),
            surface: "z+".to_string(),
            center_m: [40.0e-9, 10.0e-9, 20.0e-9],
            direction: [1.0, 0.0, 0.0],
            pitch_m: 40.0e-9,
            finger_pairs: 2,
            metallization_ratio: 0.5,
            aperture_m: 20.0e-9,
            traction_amplitude_pa: [1.0e6, 0.0, 2.0e6],
            frequency_hz: 5.0e9,
            phase_rad: 0.0,
            envelope: Some(TimeEnvelopeIR::Constant { value: 1.0 }),
        },
    });
    let eng_idt = FdmCpuElastodynamicsEngine::new(&plan_idt, [false, false, false])?;
    let mut dummy_cell = Vec::new();
    let mut gt = super::boundary_closure::DynamicGhostTractions::default();
    eng_idt.drives.eval_stresses_and_tractions(
        0.0,
        eng_idt.grid.cell_count(),
        eng_idt.grid.ghost_edges.len(),
        &mut dummy_cell,
        &mut gt,
    )?;
    let mut fx0 = vec![0.0; eng_idt.grid.n_fx];
    let mut fy0 = vec![0.0; eng_idt.grid.n_fy];
    let mut fz0 = vec![0.0; eng_idt.grid.n_fz];
    eng_idt
        .drives
        .add_face_forces(&eng_idt.grid, &gt, 0.0, &mut fx0, &mut fy0, &mut fz0)?;
    let max_fz_t0 = fz0.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
    let idt_t0_cos_nonzero = max_fz_t0 > 1.0e-12;

    // 3. TimeEnvelopeIR::Tabulated real JSON file loading + piecewise-linear interpolation
    //    + fail-closed missing artifact + fail-closed TimeEnvelopeExtrapolationIR::Error out-of-range!
    let tmp_path = std::env::temp_dir().join("fullmag_task07_tabulated_env_probe.json");
    std::fs::write(
        &tmp_path,
        r#"{"times_s": [0.0, 1.0e-9, 2.0e-9], "values": [0.0, 2.0, 1.0]}"#,
    )
    .map_err(|e| EngineError::new(format!("failed to write temp tabulated envelope: {e}")))?;
    let tab_env = TimeEnvelopeIR::Tabulated {
        artifact_ref: tmp_path.to_string_lossy().to_string(),
        interpolation: TimeEnvelopeInterpolationIR::Linear,
        extrapolation: TimeEnvelopeExtrapolationIR::Zero,
        bandwidth_hz: None,
    };
    let compiled = compile_time_envelope(&tab_env)?;
    let v_mid = eval_compiled_time_envelope(Some(&compiled), 0.5e-9)?;
    let v_late = eval_compiled_time_envelope(Some(&compiled), 1.5e-9)?;
    let v_after = eval_compiled_time_envelope(Some(&compiled), 3.0e-9)?;
    let tabulated_interp_err = (v_mid - 1.0).abs().max((v_late - 1.5).abs()).max(v_after.abs());

    let tab_err_env = TimeEnvelopeIR::Tabulated {
        artifact_ref: tmp_path.to_string_lossy().to_string(),
        interpolation: TimeEnvelopeInterpolationIR::Linear,
        extrapolation: TimeEnvelopeExtrapolationIR::Error,
        bandwidth_hz: None,
    };
    let compiled_err = compile_time_envelope(&tab_err_env)?;
    let in_range_ok = (eval_compiled_time_envelope(Some(&compiled_err), 0.5e-9)? - 1.0).abs() < 1.0e-15;
    let below_fails = eval_compiled_time_envelope(Some(&compiled_err), -1.0e-10).is_err();
    let above_fails = eval_compiled_time_envelope(Some(&compiled_err), 3.0e-9).is_err();
    let extrapolation_error_failed_closed = in_range_ok && below_fails && above_fails;
    let _ = std::fs::remove_file(&tmp_path);

    let missing_env = TimeEnvelopeIR::Tabulated {
        artifact_ref: "/nonexistent/fullmag_missing_tabulated_envelope.json".to_string(),
        interpolation: TimeEnvelopeInterpolationIR::Linear,
        extrapolation: TimeEnvelopeExtrapolationIR::Zero,
        bandwidth_hz: None,
    };
    let missing_artifact_failed_closed = compile_time_envelope(&missing_env).is_err();

    Ok(format!(
        "{{\"lk_shear_energy_ratio\":{:.16e},\"idt_t0_cos_nonzero\":{},\
          \"tabulated_interp_err\":{:.16e},\"missing_artifact_failed_closed\":{},\
          \"extrapolation_error_failed_closed\":{}}}",
        lk_shear_energy_ratio,
        idt_t0_cos_nonzero,
        tabulated_interp_err,
        missing_artifact_failed_closed,
        extrapolation_error_failed_closed
    ))
}

// ---------------------------------------------------------------------------
// Track B2 (v2.2) Probe A: SO(3) Rigid-Rotation Frame Indifference
// ---------------------------------------------------------------------------
fn rodrigues_rotation(axis: [f64; 3], theta_rad: f64) -> [[f64; 3]; 3] {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    let [kx, ky, kz] = [axis[0] / n, axis[1] / n, axis[2] / n];
    let c = theta_rad.cos();
    let s = theta_rad.sin();
    let omc = 1.0 - c;
    [
        [c + kx * kx * omc, kx * ky * omc - kz * s, kx * kz * omc + ky * s],
        [ky * kx * omc + kz * s, c + ky * ky * omc, ky * kz * omc - kx * s],
        [kz * kx * omc - ky * s, kz * ky * omc + kx * s, c + kz * kz * omc],
    ]
}

fn eval_rotation_probe_config(
    axis: [f64; 3],
    theta_deg: f64,
    kinematics: fullmag_ir::ElasticKinematicsIR,
    constitutive: fullmag_ir::FiniteStrainConstitutiveModelIR,
    c_mat: &[[f64; 6]; 6],
) -> Result<(f64, f64, f64, f64), EngineError> {
    let mut mat = make_material_plan(1, "block", false, 5170.0, c_mat, MechanicalDampingIR::None, None, false, false);
    mat.kinematics = kinematics;
    mat.constitutive_model = constitutive;
    let mut plan = make_base_plan(
        [4, 4, 4],
        [1.0e-8; 3],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::Quasistatic,
        vec![mat],
        vec![1; 64],
    );
    plan.kinematics = kinematics;
    let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false; 3])?;
    let mut state = engine.initial_state();
    let q = rodrigues_rotation(axis, theta_deg.to_radians());
    let apply_rot = |p: [f64; 3]| -> [f64; 3] {
        [
            (q[0][0] - 1.0) * p[0] + q[0][1] * p[1] + q[0][2] * p[2],
            q[1][0] * p[0] + (q[1][1] - 1.0) * p[1] + q[1][2] * p[2],
            q[2][0] * p[0] + q[2][1] * p[1] + (q[2][2] - 1.0) * p[2],
        ]
    };
    for i in 0..engine.grid.n_fx {
        state.ux[i] = apply_rot(engine.grid.face_position(0, i))[0];
    }
    for i in 0..engine.grid.n_fy {
        state.uy[i] = apply_rot(engine.grid.face_position(1, i))[1];
    }
    for i in 0..engine.grid.n_fz {
        state.uz[i] = apply_rot(engine.grid.face_position(2, i))[2];
    }
    let rec = engine.reconstruct_cell_observables(&mut state, None, None, 0.0)?;
    let max_strain = rec
        .eps_tensor
        .iter()
        .flat_map(|e| e.iter().copied())
        .map(f64::abs)
        .fold(0.0_f64, f64::max);
    let max_stress = rec
        .sigma_tensor
        .iter()
        .flat_map(|s| s.iter().copied())
        .map(f64::abs)
        .fold(0.0_f64, f64::max);
    let min_j = if kinematics == fullmag_ir::ElasticKinematicsIR::GreenLagrange {
        engine.v22_telemetry(&state).min_deformation_jacobian
    } else {
        1.0
    };
    Ok((max_strain, max_stress, rec.energies.e_el, min_j))
}

fn probe_v22_so3_rotation() -> Result<String, EngineError> {
    let c_cubic = cubic_mat6(269.0e9, 107.7e9, 76.4e9);
    let c_iso = isotropic_mat6(200.0e9, 0.3);
    let angles = [30.0_f64, 60.0_f64, 90.0_f64];
    let mut max_gl_e = 0.0_f64;
    let mut max_pk2_s = 0.0_f64;
    let mut max_psi = 0.0_f64;
    let mut min_j_all = f64::INFINITY;
    let mut max_ss_s = 0.0_f64;
    let mut max_ss_e = 0.0_f64;
    let mut entries = Vec::new();
    for &ang in &angles {
        let (ge, gs, gpsi, gj) = eval_rotation_probe_config(
            [0.0, 0.0, 1.0],
            ang,
            fullmag_ir::ElasticKinematicsIR::GreenLagrange,
            fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            &c_cubic,
        )?;
        let (_se, ss, spsi, _) = eval_rotation_probe_config(
            [0.0, 0.0, 1.0],
            ang,
            fullmag_ir::ElasticKinematicsIR::SmallStrain,
            fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            &c_cubic,
        )?;
        max_gl_e = max_gl_e.max(ge);
        max_pk2_s = max_pk2_s.max(gs);
        max_psi = max_psi.max(gpsi);
        min_j_all = min_j_all.min(gj);
        max_ss_s = max_ss_s.max(ss);
        max_ss_e = max_ss_e.max(spsi);
        entries.push(format!(
            "{{\"theta_deg\":{ang:.1},\"max_abs_gl_strain\":{ge:.16e},\"max_abs_pk2_stress_pa\":{gs:.16e},\"strain_energy_j\":{gpsi:.16e},\"min_jacobian\":{gj:.16e},\"small_strain_max_stress_pa\":{ss:.16e},\"small_strain_energy_j\":{spsi:.16e}}}"
        ));
    }
    let (ob_e, _ob_s, ob_psi, ob_j) = eval_rotation_probe_config(
        [1.0, 2.0, 3.0],
        60.0,
        fullmag_ir::ElasticKinematicsIR::GreenLagrange,
        fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
        &c_cubic,
    )?;
    let (nh_e, _nh_s, nh_psi, nh_j) = eval_rotation_probe_config(
        [1.0, 2.0, 3.0],
        90.0,
        fullmag_ir::ElasticKinematicsIR::GreenLagrange,
        fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean,
        &c_iso,
    )?;
    min_j_all = min_j_all.min(ob_j).min(nh_j);
    let ok = max_gl_e < 1.0e-12
        && max_psi < 1.0e-22
        && ob_e < 1.0e-12
        && nh_e < 1.0e-12
        && max_ss_s > 1.0e9
        && (min_j_all - 1.0).abs() < 1.0e-12;
    Ok(format!(
        "{{\"max_abs_gl_strain\":{max_gl_e:.16e},\"max_abs_pk2_stress_pa\":{max_pk2_s:.16e},\
          \"strain_energy_j\":{max_psi:.16e},\"small_strain_max_stress_pa\":{max_ss_s:.16e},\
          \"small_strain_energy_j\":{max_ss_e:.16e},\"min_jacobian\":{min_j_all:.16e},\
          \"oblique_max_abs_gl_strain\":{ob_e:.16e},\"oblique_strain_energy_j\":{ob_psi:.16e},\
          \"neohookean_max_abs_gl_strain\":{nh_e:.16e},\"neohookean_strain_energy_j\":{nh_psi:.16e},\
          \"angles_deg\":[30.0,60.0,90.0],\"per_angle\":[{}],\"ok\":{ok}}}",
        entries.join(",")
    ))
}

// ---------------------------------------------------------------------------
// Track B2 (v2.2) Probe B: Uniaxial SVK/Neo-Hookean + Schoenberg + J<=0 Guard
// ---------------------------------------------------------------------------
fn probe_v22_uniaxial_telemetry() -> Result<String, EngineError> {
    let e_young = 200.0e9_f64;
    let nu = 0.3_f64;
    let c_iso = isotropic_mat6(e_young, nu);
    let lam_stretch = 1.2_f64;
    let h = 1.0e-8_f64;
    let nz = 4usize;
    let lz = (nz as f64) * h;

    let run_uniaxial_traction = |constitutive: fullmag_ir::FiniteStrainConstitutiveModelIR,
                                 p_zz_target: f64|
     -> Result<(f64, f64, f64, u32, f64, f64, f64), EngineError> {
        let mut mat = make_material_plan(1, "bar", false, 7800.0, &c_iso, MechanicalDampingIR::None, None, false, false);
        mat.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        mat.constitutive_model = constitutive;
        let mut plan = make_base_plan(
            [2, 2, nz as u32],
            [h; 3],
            FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; 4 * nz],
        );
        plan.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        plan.nonlinear_solver = Some(fullmag_ir::NonlinearMechanicsSolverConfigIR {
            newton_max_iterations: 25,
            newton_rtol: 1.0e-11,
            newton_atol: 1.0e-14,
            load_steps: 2,
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z-".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::RollerSymmetry { surface: "z-".into() },
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z+".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::PrescribedTraction {
                surface: "z+".into(),
                t: [0.0, 0.0, p_zz_target],
            },
        });
        let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false; 3])?;
        let mut state = engine.initial_state();
        engine.solve_quasistatic(&mut state, None, None, 0.0)?;
        let rec = engine.reconstruct_cell_observables(&mut state, None, None, 0.0)?;
        let tel = engine.v22_telemetry(&state);
        let s_zz = rec.sigma_tensor[0][2];
        let e_zz = rec.eps_tensor[0][2];
        let e_xx = rec.eps_tensor[0][0];
        Ok((
            s_zz,
            e_zz,
            e_xx,
            tel.last_newton_iterations,
            tel.last_newton_rel_residual,
            tel.min_deformation_jacobian,
            tel.max_green_lagrange_strain,
        ))
    };

    let e_zz_ref = 0.5 * (lam_stretch * lam_stretch - 1.0);
    let svk_szz_ref = e_young * e_zz_ref;
    let svk_pzz_ref = lam_stretch * svk_szz_ref;
    let svk_exx_ref = -nu * e_zz_ref;
    let (svk_szz, svk_ezz, svk_exx, svk_nit, svk_rres, svk_min_j, svk_max_e) =
        run_uniaxial_traction(fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff, svk_pzz_ref)?;
    let svk_rel_err = ((svk_szz - svk_szz_ref) / svk_szz_ref).abs()
        .max(((svk_ezz - e_zz_ref) / e_zz_ref).abs())
        .max(((svk_exx - svk_exx_ref) / svk_exx_ref.abs()).abs());

    let mu = c_iso[3][3];
    let lam_l = c_iso[0][1];
    // Analytical Neo-Hookean uniaxial lateral stretch: mu*(lt^2 - 1) + lam_l * ln(lam * lt^2) = 0
    let mut lt2 = 1.0_f64;
    for _ in 0..40 {
        let j = lam_stretch * lt2;
        let f = mu * (lt2 - 1.0) + lam_l * j.ln();
        let df = mu + lam_l / lt2;
        lt2 -= f / df;
    }
    let j_nh_ref = lam_stretch * lt2;
    let nh_szz_ref = mu * (1.0 - 1.0 / (lam_stretch * lam_stretch))
        + lam_l * j_nh_ref.ln() / (lam_stretch * lam_stretch);
    let nh_pzz_ref = lam_stretch * nh_szz_ref;
    let nh_exx_ref = 0.5 * (lt2 - 1.0);
    let (nh_szz, nh_ezz, nh_exx, nh_nit, nh_rres, nh_min_j, _nh_max_e) =
        run_uniaxial_traction(fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean, nh_pzz_ref)?;
    let nh_rel_err = ((nh_szz - nh_szz_ref) / nh_szz_ref).abs()
        .max(((nh_ezz - e_zz_ref) / e_zz_ref).abs())
        .max(((nh_exx - nh_exx_ref) / nh_exx_ref.abs()).abs());

    // Fail-closed J <= 0 inversion test (prescribed displacement compressing lambda = -0.1)
    let inverted_rejected = {
        let mut mat = make_material_plan(1, "inv", false, 7800.0, &c_iso, MechanicalDampingIR::None, None, false, false);
        mat.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        mat.constitutive_model = fullmag_ir::FiniteStrainConstitutiveModelIR::NeoHookean;
        let mut plan = make_base_plan(
            [2, 2, nz as u32],
            [h; 3],
            FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; 4 * nz],
        );
        plan.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z-".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".into() },
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z+".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::PrescribedDisplacement {
                surface: "z+".into(),
                u: [0.0, 0.0, -1.1 * lz],
            },
        });
        match FdmCpuElastodynamicsEngine::new(&plan, [false; 3]) {
            Ok(mut eng) => {
                let mut st = eng.initial_state();
                eng.solve_quasistatic(&mut st, None, None, 0.0).is_err()
            }
            Err(_) => true,
        }
    };

    // Schoenberg axial interface test
    let k_n = 1.0e16_f64;
    let k_t = 5.0e15_f64;
    let sigma0 = 1.0e8_f64;
    let m1 = make_material_plan(1, "bot", false, 7800.0, &c_iso, MechanicalDampingIR::None, None, false, false);
    let m2 = make_material_plan(2, "top", false, 7800.0, &c_iso, MechanicalDampingIR::None, None, false, false);
    let mut mask = vec![1u16; 16];
    for i in 8..16 {
        mask[i] = 2;
    }
    let mut sp_plan = make_base_plan(
        [2, 2, 4],
        [h; 3],
        FdmMechanicalLayoutIR::VirieuxSplitAnis,
        FdmMechanicalModeIR::Quasistatic,
        vec![m1, m2],
        mask,
    );
    sp_plan.mechanical_interfaces.push(fullmag_ir::ResolvedMechanicalInterfacePlanIR {
        id: "if0".into(),
        object_a: "bot".into(),
        object_b: "top".into(),
        material_id_a: 1,
        material_id_b: 2,
        normal_lab: [0.0, 0.0, 1.0],
        tangent1_lab: [1.0, 0.0, 0.0],
        tangent2_lab: [0.0, 1.0, 0.0],
        k_principal_pa_per_m: [k_n, k_t, k_t],
        d_principal_pa_s_per_m: [0.0; 3],
        k_lab_upper6_pa_per_m: [k_t, 0.0, 0.0, k_t, 0.0, k_n],
        d_lab_upper6_pa_s_per_m: [0.0; 6],
        fdm_axis: Some(2),
        contact_face_count: 4,
    });
    sp_plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        surface: "z-".into(),
        object_id: None,
        bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".into() },
    });
    sp_plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
        surface: "z+".into(),
        object_id: None,
        bc: MechanicalBoundaryConditionIR::PrescribedTraction {
            surface: "z+".into(),
            t: [0.0, 0.0, sigma0],
        },
    });
    let mut sp_eng = FdmCpuElastodynamicsEngine::new(&sp_plan, [true, true, false])?;
    let mut sp_st = sp_eng.initial_state();
    sp_eng.solve_quasistatic(&mut sp_st, None, None, 0.0)?;
    let sp_tel = sp_eng.v22_telemetry(&sp_st);
    let area = 4.0 * h * h;
    let e_if_ref = 0.5 * area * sigma0 * sigma0 / k_n;
    let jump_ref = sigma0 / k_n;
    let jump_num = sp_st.v22.u_split_plus[0] - sp_st.uz[sp_eng.grid.v22.split_faces[0].face_idx];
    let schoenberg_jump_rel_err = ((jump_num - jump_ref) / jump_ref).abs();
    let schoenberg_e_if_rel_err = ((sp_tel.interface_energy_j - e_if_ref) / e_if_ref).abs();

    let last_newton_iterations = svk_nit.max(nh_nit);
    let last_newton_rel_residual = svk_rres.max(nh_rres);
    let ok = svk_rel_err < 1.0e-10
        && nh_rel_err < 1.0e-10
        && svk_nit <= 6
        && nh_nit <= 6
        && inverted_rejected
        && schoenberg_jump_rel_err < 1.0e-10
        && schoenberg_e_if_rel_err < 1.0e-10;
    Ok(format!(
        "{{\"last_newton_iterations\":{last_newton_iterations},\
          \"last_newton_rel_residual\":{last_newton_rel_residual:.16e},\
          \"svk_szz_pa\":{svk_szz:.16e},\"svk_ezz\":{svk_ezz:.16e},\"svk_rel_err\":{svk_rel_err:.16e},\
          \"svk_newton_iterations\":{svk_nit},\"svk_rel_residual\":{svk_rres:.16e},\
          \"svk_min_jacobian\":{svk_min_j:.16e},\"svk_max_gl_strain\":{svk_max_e:.16e},\
          \"neohookean_szz_pa\":{nh_szz:.16e},\"neohookean_rel_err\":{nh_rel_err:.16e},\
          \"neohookean_newton_iterations\":{nh_nit},\"neohookean_rel_residual\":{nh_rres:.16e},\
          \"neohookean_min_jacobian\":{nh_min_j:.16e},\"inverted_rejected\":{inverted_rejected},\
          \"schoenberg_interface_count\":{},\"schoenberg_interface_energy_j\":{:.16e},\
          \"schoenberg_jump_rel_err\":{schoenberg_jump_rel_err:.16e},\
          \"schoenberg_e_if_rel_err\":{schoenberg_e_if_rel_err:.16e},\"ok\":{ok}}}",
        sp_tel.schoenberg_interface_count, sp_tel.interface_energy_j
    ))
}

#[cfg(test)]
mod rigid_curvature_tests {
    use super::*;
    use super::super::quasistatic::{build_rbm_nullspace, build_rbm_nullspace_src};

    #[test]
    fn weak_physical_rotation_and_true_nullspace_are_distinct() {
        let c = cubic_mat6(200e9, 100e9, 50e9);
        let mat = make_material_plan(1, "cube", true, 7800., &c, MechanicalDampingIR::None,
            None, true, false);
        let mut plan = make_base_plan([4; 3], [1e-8; 3], FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic, vec![mat], vec![1; 64]);
        plan.include_lattice_rotation = true;
        let grid = StaggeredVirieuxGrid::build(&plan, [false; 3]).unwrap();
        let classify = |ku1, m| {
            let ani = CellMagneticAnisotropy { ms: 8e5, ku1, anis_u: [0., 0., 1.],
                ..CellMagneticAnisotropy::default() };
            build_rbm_nullspace(&grid, Some(&[m; 64]), Some(&[ani; 64]),
                &mut ForceEvalScratch::default()).map(|(basis, pins)| (basis.len(), pins.len()))
        };
        assert_eq!(classify(0., [0., 0., 1.]).unwrap(), (6, 6));
        for ku in [1.0, 1e-6] {
            assert_eq!(classify(ku, [0., 0., 1.]).unwrap(), (4, 4));
            let err = classify(ku, [1., 0., 0.]).unwrap_err();
            assert!(err.to_string().contains("rotational instability"), "{err}");
        }

        let cubic = CellMagneticAnisotropy { ms: 8e5, kc1: 1.0,
            cubic_rot: CellMagneticAnisotropy::identity_axes(), ..CellMagneticAnisotropy::default() };
        let ranks = build_rbm_nullspace(&grid, Some(&[[0., 0., 1.]; 64]), Some(&[cubic; 64]),
            &mut ForceEvalScratch::default()).unwrap();
        assert_eq!((ranks.0.len(), ranks.1.len()), (4, 4));

        // Two overlapping easy-axis phases stiffen distinct pairs of rotations.
        let z = [0., 0., 1.];
        let x = [1., 0., 0.];
        let anis = |axis| CellMagneticAnisotropy { ms: 8e5, ku1: 1.0, anis_u: axis,
            ..CellMagneticAnisotropy::default() };
        let table = MultilayerOverlapTable {
            cell_overlaps: (0..64).map(|c| vec![
                MultilayerCellOverlap { layer: 0, native_idx: c, overlap_vol: 0.75 * grid.vc },
                MultilayerCellOverlap { layer: 1, native_idx: c, overlap_vol: 0.25 * grid.vc },
            ]).collect(),
            layer_anis: vec![vec![anis(z); 64], vec![anis(x); 64]],
            layer_native_volumes: vec![0.75 * grid.vc, 0.25 * grid.vc],
        };
        let (mz, mx) = ([z; 64], [x; 64]);
        let layers = [mz.as_slice(), mx.as_slice()];
        let src = MechanicalMagneticSource::Multilayer { table: &table, layer_ms: &layers };
        let (basis, pins) = build_rbm_nullspace_src(&grid, src, &mut ForceEvalScratch::default()).unwrap();
        assert_eq!((basis.len(), pins.len()), (3, 3));
    }
}

#[cfg(test)]
mod plane_stress_relaxation_tests {
    use super::*;
    use rustfft::num_complex::Complex64;

    #[test]
    fn exact_dynamic_schur_detects_a_missing_plane_stress_state() {
        let w = Complex64::new(0.0, 1.0);
        let full = 2.0 + w - 1.0 / (2.0 + w);
        assert!((full - Complex64::new(1.6, 1.2)).norm() < 1e-14);
        assert!(((-1.0 / (2.0 + w)) - Complex64::new(-0.4, 0.2)).norm() < 1e-14);
        assert_eq!((2.0 + w) * -0.5 + 1.0, Complex64::new(0.0, -0.5));
        assert!((full - Complex64::new(1.5, 1.25)).norm() > 0.1);

        for scale in [1.0e-14, 1.0, 1.0e11] {
            let mut c = [[0.0; 6]; 6];
            let mut eta = [[0.0; 6]; 6];
            for i in 0..6 { c[i][i] = 2.0 * scale; eta[i][i] = scale; }
            c[0][2] = scale;
            c[2][0] = scale;
            let mat = make_material_plan(1, "film", false, 5000.0, &c,
                MechanicalDampingIR::KelvinVoigt { viscosity_voigt_pa_s: mat6_to_upper21(&eta) },
                None, false, false);
            let mut plan = make_base_plan([2,2,1], [1e-9;3], FdmMechanicalLayoutIR::PlaneStress2D,
                FdmMechanicalModeIR::VerletSubcycled, vec![mat], vec![1;4]);
            for mode in [FdmMechanicalModeIR::VerletSubcycled, FdmMechanicalModeIR::ImexZHevi,
                         FdmMechanicalModeIR::ImplicitHht] {
                plan.mode = mode;
                assert!(plan.validate_plane_stress_viscosity().unwrap_err().contains("in-plane strain rate"));
            }
            plan.mode = FdmMechanicalModeIR::Quasistatic;
            assert!(plan.validate_plane_stress_viscosity().is_ok());
            plan.mode = FdmMechanicalModeIR::VerletSubcycled;
            plan.layout = FdmMechanicalLayoutIR::VirieuxSplitAnis;
            assert!(plan.validate_plane_stress_viscosity().is_ok());
        }
    }

    #[test]
    fn memoryless_sources_are_tested_on_their_traction_directions() {
        let c = cubic_mat6(2.0, 0.5, 1.0);
        let b1_only = MagnetostrictionLawIR::Cubic { name: "c".into(), b1: 1.0, b2: 0.0 };
        let row = make_material_plan(1, "film", true, 1.0, &c,
            MechanicalDampingIR::Rayleigh { alpha_r_per_s: 0.0, beta_r_s: 1e-14 },
            Some(b1_only), false, false);
        let mut p = make_base_plan([2,2,1], [1e-9;3], FdmMechanicalLayoutIR::PlaneStress2D,
            FdmMechanicalModeIR::VerletSubcycled, vec![row], vec![1;4]);
        assert!(p.validate_plane_stress_viscosity().unwrap_err().contains("magnetostrictive"));
        p.stationary_magnetic_materials.push(1);
        p.loads.push(fullmag_ir::MechanicalLoadIR::PrescribedStress {stress:[0.,0.,1.,0.,0.,0.]});
        assert!(p.validate_plane_stress_viscosity().is_ok());
        p.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
            drive_id: "pump".into(), object_id:"film".into(), geometry_name:"film".into(),
            drive: AcousticDriveIR::PicosecondLaserStrain { drive_id:"pump".into(), object_id:"film".into(),
                surface:"x+".into(), sigma_peak_pa:1.0, absorption_depth_m:1e-8, spot_radius_m:None,
                t0_s:0.0, tau_rise_s:1e-12, tau_cool_s:1e-9 },
        });
        assert!(p.validate_plane_stress_viscosity().unwrap_err().contains("laser"));

        let AcousticDriveIR::PicosecondLaserStrain { absorption_depth_m, .. } = &mut p.acoustic_drives[0].drive else { unreachable!() };
        *absorption_depth_m = 1e-20;
        assert!(p.validate_plane_stress_viscosity().is_ok());
        let AcousticDriveIR::PicosecondLaserStrain { absorption_depth_m, .. } = &mut p.acoustic_drives[0].drive else { unreachable!() };
        *absorption_depth_m = 1e-8;

        let mut opposite = p.acoustic_drives[0].clone();
        let AcousticDriveIR::PicosecondLaserStrain { sigma_peak_pa, .. } = &mut opposite.drive else { unreachable!() };
        *sigma_peak_pa = -1.0;
        p.acoustic_drives.push(opposite);
        assert!(p.validate_plane_stress_viscosity().is_ok());
        p.acoustic_drives.pop();

        // Only transverse yz is viscous. Both laser and axial B1-only sources lie
        // in the kernel of eta_bb C_bb^-1 in this crystal orientation.
        let mut eta = [[0.;6];6];
        eta[3][3] = 1e-14;
        p.materials_voigt_lab[0].damping = MechanicalDampingIR::Combined {
            eta_m_per_s: 1.0, viscosity_voigt_pa_s: mat6_to_upper21(&eta) };
        p.stationary_magnetic_materials.clear();
        assert!(p.validate_plane_stress_viscosity().is_ok());
        let h = 0.5_f64.sqrt();
        p.materials_voigt_lab[0].crystal_rotation_so3 = [[1.,0.,0.],[0.,h,-h],[0.,h,h]];
        assert!(p.validate_plane_stress_viscosity().unwrap_err().contains("magnetostrictive"));
        p.acoustic_drives.clear();
        p.materials_voigt_lab[0].damping = MechanicalDampingIR::MassProportional {eta_m_per_s:1.0};
        assert!(p.validate_plane_stress_viscosity().is_ok());
    }

}

#[cfg(test)]
mod elastic_pk1_snapshot_tests {
    use super::*;

    #[test]
    fn green_lagrange_pk1_snapshot_uses_elastic_stress_under_magnetoelastic_load() {
        let c = cubic_mat6(200.0e9, 100.0e9, 50.0e9);
        let mut mat = make_material_plan(
            1,
            "loaded_fm",
            true,
            7800.0,
            &c,
            MechanicalDampingIR::None,
            Some(MagnetostrictionLawIR::Cubic {
                name: "pk1-regression".into(),
                b1: 2.0e8,
                b2: 0.0,
            }),
            false,
            false,
        );
        mat.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        let mut plan = make_base_plan(
            [2, 2, 4],
            [1.0e-8; 3],
            FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; 16],
        );
        plan.kinematics = fullmag_ir::ElasticKinematicsIR::GreenLagrange;
        plan.nonlinear_solver = Some(fullmag_ir::NonlinearMechanicsSolverConfigIR {
            newton_max_iterations: 25,
            newton_rtol: 1.0e-11,
            newton_atol: 1.0e-14,
            load_steps: 2,
        });
        // Pin normal motion on three orthogonal faces to remove rigid rotations
        // while allowing a diagonal stretch and transverse contraction.
        for face in ["x-", "y-", "z-"] {
            plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
                surface: face.into(),
                object_id: None,
                bc: MechanicalBoundaryConditionIR::RollerSymmetry { surface: face.into() },
            });
        }
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z+".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::PrescribedTraction {
                surface: "z+".into(),
                t: [0.0, 0.0, 1.0e9],
            },
        });

        let nc = plan.material_id_mask.len();
        let m = vec![[1.0, 0.0, 0.0]; nc];
        let ani = vec![CellMagneticAnisotropy { ms: 8.0e5, ..Default::default() }; nc];
        let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [false; 3]).unwrap();
        let mut state = engine.initial_state();
        engine.solve_quasistatic(&mut state, Some(&m), Some(&ani), 0.0).unwrap();
        let rec = engine.reconstruct_cell_observables(&mut state, Some(&m), Some(&ani), 0.0).unwrap();

        let c = nc / 2;
        let e = rec.gl_strain_voigt[c];
        assert!(e[3..].iter().all(|v| v.abs() < 1.0e-10));
        // A symmetric strain does not determine the rotation of the reference
        // basis. Recover F from displacements and the closed boundary equations.
        use super::super::v22_mechanics::{solve_v22_auxiliary_closure, V22CellStateCache};
        let mut cache = V22CellStateCache::default();
        solve_v22_auxiliary_closure(
            &engine.grid, &state.ux, &state.uy, &state.uz, &state.v22.u_split_plus,
            None, MechanicalMagneticSource::SingleGrid { m_mech: &m, ani_mech: &ani },
            None, None, 1.0, true, true, &mut state.v22.edge_slip_w,
            &mut state.v22.gl_ghost_g, &mut cache,
        ).unwrap();
        let f = cache.f_mat[c];
        let s = rec.pk2_stress_voigt[c];
        let s_mat = [
            [s[0], s[5], s[4]],
            [s[5], s[1], s[3]],
            [s[4], s[3], s[2]],
        ];
        let actual = rec.pk1_stress_9[c];
        for i in 0..3 {
            for j in 0..3 {
                let expected: f64 = (0..3).map(|k| f[i][k] * s_mat[k][j]).sum();
                assert!(
                    (actual[3 * i + j] - expected).abs() <= 1.0e-9 * expected.abs().max(1.0),
                    "PK1[{i},{j}]={} expected F*S_el={expected}", actual[3 * i + j]
                );
            }
        }

        let mat = ElasticMaterialData::from_plan(&plan.materials_voigt_lab[0], false).unwrap();
        let (_, s_mel, _) = mat.eval_symmetric_mel(m[c], e);
        assert!(s_mel[2].abs() > 1.0e6, "test needs a nonzero magnetoelastic load");
        let total_pk1_zz = f[2][2] * (s[2] + s_mel[2]);
        assert!((actual[8] - total_pk1_zz).abs() > 0.5 * (f[2][2] * s_mel[2]).abs());
    }
}

#[cfg(test)]
mod split_traction_tests {
    use super::*;

    const DT: f64 = 5.0e-14;
    const DZ: f64 = 1.0e-8;
    const DENSITY: f64 = 2700.0;

    fn engine(traction: [f64; 3]) -> FdmCpuElastodynamicsEngine {
        let c = isotropic_mat6(70e9, 0.3);
        let mut plan = make_base_plan(
            [2, 2, 4], [DZ; 3], FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::VerletSubcycled,
            vec![
                make_material_plan(1, "bot", false, DENSITY, &c, MechanicalDampingIR::None, None, false, false),
                make_material_plan(2, "top", false, DENSITY, &c, MechanicalDampingIR::None, None, false, false),
            ],
            [vec![1; 8], vec![2; 8]].concat(),
        );
        let k_n = 2.0e18;
        let k_t = 1.0e18;
        plan.mechanical_interfaces.push(fullmag_ir::ResolvedMechanicalInterfacePlanIR {
            id: "if0".into(),
            object_a: "bot".into(),
            object_b: "top".into(),
            material_id_a: 1,
            material_id_b: 2,
            normal_lab: [0.0, 0.0, 1.0],
            tangent1_lab: [1.0, 0.0, 0.0],
            tangent2_lab: [0.0, 1.0, 0.0],
            k_principal_pa_per_m: [k_n, k_t, k_t],
            d_principal_pa_s_per_m: [0.0; 3],
            k_lab_upper6_pa_per_m: [k_t, 0.0, 0.0, k_t, 0.0, k_n],
            d_lab_upper6_pa_s_per_m: [0.0; 6],
            fdm_axis: Some(2),
            contact_face_count: 4,
        });
        plan.boundary_conditions.push(ResolvedFdmMechanicalBcPlanIR {
            surface: "z-".into(),
            object_id: None,
            bc: MechanicalBoundaryConditionIR::Clamped { surface: "z-".into() },
        });
        plan.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
            drive_id: "mixed".into(),
            object_id: "top".into(),
            geometry_name: "top".into(),
            drive: AcousticDriveIR::IdtSurfaceTraction {
                drive_id: "mixed".into(),
                object_id: "top".into(),
                surface: "z+".into(),
                center_m: [-4.9e-7, 1.0e-8, 4.0e-8],
                direction: [1.0, 0.0, 0.0],
                pitch_m: 2.0e-6,
                finger_pairs: 1,
                metallization_ratio: 0.5,
                aperture_m: 2.0e-7,
                traction_amplitude_pa: traction,
                frequency_hz: 1.0,
                phase_rad: 0.0,
                envelope: None,
            },
        });
        let mut engine = FdmCpuElastodynamicsEngine::new(&plan, [true, true, false]).unwrap();
        engine.mechanical_dt = Some(DT);
        engine
    }

    #[test]
    fn mixed_idt_first_drift_matches_the_applied_surface_traction() {
        let pressure = [1.0e7, -4.0e6, 2.5e6];
        let mut solver = engine(pressure);
        let mut state = solver.initial_state();
        solver.advance_stage_subcycled(&mut state, 0.0, DT, None, None, None).unwrap();
        let fields = solver.reconstruct_cell_observables(&mut state, None, None, DT).unwrap();
        // The entire periodic cross section lies under the negative finger.
        // During the first drift there is no internal elastic force. Averaging
        // the normal displacement of the half-mass boundary face with the
        // unmoved inner face gives the same cell mass per area as in shear.
        for ix in 0..2 {
            for iy in 0..2 {
                let top = fields.u[solver.grid.cell_idx(ix, iy, 3)];
                for axis in 0..3 {
                    let expected = -0.5 * pressure[axis] * DT * DT / (DENSITY * DZ);
                    let relative = (top[axis] - expected).abs() / expected.abs();
                    assert!(relative < 1e-12, "first drift ({ix}, {iy}), axis {axis}: {relative}");
                }
            }
        }
    }

    fn response(traction: [f64; 3]) -> StaggeredMechanicalState {
        let mut engine = engine(traction);
        let dt = DT;
        let mut state = engine.initial_state();
        for n in 0..12 {
            engine.advance_stage_subcycled(&mut state, n as f64 * dt, dt, None, None, None).unwrap();
        }
        state
    }

    #[test]
    fn mixed_idt_traction_superposes_normal_and_shear_drives() {
        let x = response([1.0e7, 0.0, 0.0]);
        let y = response([0.0, 1.0e7, 0.0]);
        let z = response([0.0, 0.0, 1.0e7]);
        let both = response([1.0e7; 3]);
        for (u, a, b, c) in [
            (&both.ux, &x.ux, &y.ux, &z.ux),
            (&both.uy, &x.uy, &y.uy, &z.uy),
            (&both.uz, &x.uz, &y.uz, &z.uz),
        ] {
            let peak = u.iter().map(|x| x.abs()).fold(0.0, f64::max);
            assert!(peak > 0.0);
            let error = (0..u.len()).map(|i| (u[i] - a[i] - b[i] - c[i]).abs()).fold(0.0, f64::max);
            assert!(error < 1e-11 * peak, "mixed traction relative error {}", error / peak);
        }
    }
}

#[cfg(test)]
mod quasistatic_load_potential_tests {
    use super::*;

    const LOAD_PA: [f64; 6] = [2.0, -3.0, 4.0, 5.0, 6.0, 7.0];
    const ENGINEERING_STRAIN: [f64; 6] = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6];

    fn loaded_grid(layout: FdmMechanicalLayoutIR, cells: [u32; 3]) -> StaggeredVirieuxGrid {
        let c = cubic_mat6(10.0, 2.0, 4.0);
        let mat = make_material_plan(
            1,
            "load-test",
            false,
            1.0,
            &c,
            MechanicalDampingIR::None,
            None,
            false,
            false,
        );
        let n_cells = (cells[0] * cells[1] * cells[2]) as usize;
        let mut plan = make_base_plan(
            cells,
            [1.0; 3],
            layout,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; n_cells],
        );
        plan.loads
            .push(fullmag_ir::MechanicalLoadIR::PrescribedStress { stress: LOAD_PA });
        StaggeredVirieuxGrid::build(&plan, [false; 3]).unwrap()
    }

    #[test]
    fn prescribed_stress_potential_uses_engineering_shear_and_all_six_components() {
        let grid = loaded_grid(FdmMechanicalLayoutIR::VirieuxSplitAnis, [1, 1, 1]);
        let state = StaggeredMechanicalState::zeros(&grid, false);
        let evaluate = |strain: [f64; 6]| {
            grid.static_load_potential_j(
                &state,
                &[strain],
                MechanicalMagneticSource::None,
                None,
                None,
                0.0,
                false,
            )
        };
        // Contract physical tensors independently of the Voigt implementation.
        // Each off-diagonal tensor entry is half its engineering shear.
        let stress = [[2.0, 7.0, 6.0], [7.0, -3.0, 5.0], [6.0, 5.0, 4.0]];
        let strain = [[0.1, 0.3, 0.25], [0.3, 0.2, 0.2], [0.25, 0.2, 0.3]];
        let work: f64 = stress
            .iter()
            .flatten()
            .zip(strain.iter().flatten())
            .map(|(s, e)| s * e)
            .sum();
        let potential = evaluate(ENGINEERING_STRAIN);
        assert!((potential + grid.vc * work).abs() < 1.0e-13, "potential={potential}");

        let components = [(0, 0), (1, 1), (2, 2), (1, 2), (0, 2), (0, 1)];
        for (c, (i, j)) in components.into_iter().enumerate() {
            let mut isolated = [0.0; 6];
            isolated[c] = ENGINEERING_STRAIN[c];
            let mut term = stress[i][j] * strain[i][j];
            if i != j {
                term += stress[j][i] * strain[j][i];
            }
            assert!((evaluate(isolated) + grid.vc * term).abs() < 1.0e-13, "component {c}");
        }
    }

    #[test]
    fn plane_stress_load_potential_includes_reconstructed_out_of_plane_strain() {
        let grid = loaded_grid(FdmMechanicalLayoutIR::PlaneStress2D, [2, 2, 1]);
        let state = StaggeredMechanicalState::zeros(&grid, false);
        let in_plane = [0.1, 0.2, 0.0, 0.0, 0.0, 0.6];
        let strains = [in_plane; 4];
        let material = grid.cell_material(0).expect("test material");
        let ps = material
            .plane_stress
            .as_ref()
            .expect("PlaneStress2D condensation");
        let eb = ps.reconstruct_eb(
            [in_plane[0], in_plane[1], in_plane[5]],
            [-LOAD_PA[2], -LOAD_PA[3], -LOAD_PA[4]],
        );
        let full = [in_plane[0], in_plane[1], eb[0], eb[1], eb[2], in_plane[5]];
        let expected = -4.0 * grid.vc * (0..6).map(|i| LOAD_PA[i] * full[i]).sum::<f64>();
        let potential = grid.static_load_potential_j(
            &state,
            &strains,
            MechanicalMagneticSource::None,
            None,
            None,
            0.0,
            false,
        );
        assert!(
            (potential - expected).abs() < 1.0e-13 * expected.abs().max(1.0),
            "potential={potential}, expected={expected}"
        );
        assert!(
            eb.iter().any(|&v| v != 0.0),
            "test must exercise reconstructed components"
        );
    }
}

#[cfg(test)]
mod acoustic_cell_load_potential_tests {
    use super::super::absorbers_and_drives::AcousticDriveEvaluator;
    use super::*;

    #[test]
    fn thomsen_drive_potential_uses_signed_stress_from_production_evaluator() {
        let c = cubic_mat6(10.0, 2.0, 4.0);
        let mat = make_material_plan(
            1,
            "laser-load-test",
            false,
            1.0,
            &c,
            MechanicalDampingIR::None,
            None,
            false,
            false,
        );
        let mut plan = make_base_plan(
            [1, 1, 1],
            [1.0; 3],
            FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1],
        );
        plan.acoustic_drives.push(ResolvedAcousticDrivePlanIR {
            drive_id: "laser".into(),
            object_id: "laser-load-test".into(),
            geometry_name: "laser-load-test".into(),
            drive: AcousticDriveIR::PicosecondLaserStrain {
                drive_id: "laser".into(),
                object_id: "laser-load-test".into(),
                surface: "z+".into(),
                sigma_peak_pa: 8.0,
                absorption_depth_m: 1.0,
                spot_radius_m: None,
                t0_s: 0.0,
                tau_rise_s: 1.0,
                tau_cool_s: 10.0,
            },
        });
        let grid = StaggeredVirieuxGrid::build(&plan, [false; 3]).unwrap();
        let evaluator = AcousticDriveEvaluator::build(&plan, &grid).unwrap();
        let mut drive_stress = Vec::new();
        let mut ghost_tractions = super::super::boundary_closure::DynamicGhostTractions::default();
        evaluator
            .eval_stresses_and_tractions(
                1.0,
                grid.cell_count(),
                grid.ghost_edges.len(),
                &mut drive_stress,
                &mut ghost_tractions,
            )
            .unwrap();
        assert!(drive_stress.iter().flatten().any(|&v| v < 0.0));
        let strain = [0.2, 0.3, 0.4, 0.0, 0.0, 0.0];
        let expected = grid.vc
            * drive_stress[0]
                .iter()
                .zip(strain)
                .map(|(s, e)| s * e)
                .sum::<f64>();
        let state = StaggeredMechanicalState::zeros(&grid, false);
        let actual = grid.static_load_potential_j(
            &state,
            &[strain],
            MechanicalMagneticSource::None,
            Some(&drive_stress),
            None,
            0.0,
            false,
        );
        assert!(
            (actual - expected).abs() < 1.0e-12 * expected.abs().max(1.0),
            "actual={actual}, expected={expected}"
        );
        assert!(
            actual < 0.0,
            "compressive eigenstress must have signed potential"
        );
    }
}

#[cfg(test)]
mod linear_ghost_variational_work_tests {
    use super::super::staggered_grid::EdgeClosureKind;
    use super::*;

    fn tangential_grid(surface: &str, traction: [f64; 3]) -> StaggeredVirieuxGrid {
        let c = cubic_mat6(10.0, 2.0, 4.0);
        let mat = make_material_plan(
            1,
            "ghost-load-derivative-test",
            false,
            1.0,
            &c,
            MechanicalDampingIR::None,
            None,
            false,
            false,
        );
        let mut plan = make_base_plan(
            [2, 2, 2],
            [1.0; 3],
            FdmMechanicalLayoutIR::VirieuxSplitAnis,
            FdmMechanicalModeIR::Quasistatic,
            vec![mat],
            vec![1; 8],
        );
        plan.boundary_conditions
            .push(ResolvedFdmMechanicalBcPlanIR {
                object_id: None,
                surface: surface.to_string(),
                bc: MechanicalBoundaryConditionIR::PrescribedTraction {
                    surface: surface.to_string(),
                    t: traction,
                },
            });
        StaggeredVirieuxGrid::build(&plan, [false; 3]).unwrap()
    }

    fn get_face(state: &StaggeredMechanicalState, axis: usize, face: usize) -> f64 {
        match axis {
            0 => state.ux[face],
            1 => state.uy[face],
            _ => state.uz[face],
        }
    }

    fn set_face(state: &mut StaggeredMechanicalState, axis: usize, face: usize, value: f64) {
        match axis {
            0 => state.ux[face] = value,
            1 => state.uy[face] = value,
            _ => state.uz[face] = value,
        }
    }

    fn assert_known_gamma_work_derivative_matches_force_scatter(
        surface: &str,
        traction: [f64; 3],
        kind: EdgeClosureKind,
    ) {
        let grid = tangential_grid(surface, traction);
        let mut state = StaggeredMechanicalState::zeros(&grid, false);
        let selected = grid
            .ghost_edges
            .iter()
            .find_map(|&(fam_i, ei)| {
                let edge = &grid.edges[fam_i][ei];
                (edge.kind == kind && (edge.static_t_p_on_q != 0.0 || edge.static_t_q_on_p != 0.0))
                    .then_some((fam_i, ei))
            })
            .expect("traction must map to the requested ghost closure");
        let (fam_i, ei) = selected;
        let edge = &grid.edges[fam_i][ei];
        let (p, q) = edge.family.axes();
        let (known_axis, known_minus, known_plus) = match kind {
            EdgeClosureKind::GhostQ => (q, edge.fq_minus, edge.fq_plus),
            EdgeClosureKind::GhostP => (p, edge.fp_minus, edge.fp_plus),
            _ => unreachable!(),
        };
        assert!(
            known_minus != usize::MAX || known_plus != usize::MAX,
            "ghost closure must expose at least one known face DOF"
        );
        if known_minus != usize::MAX && known_plus != usize::MAX {
            set_face(&mut state, known_axis, known_minus, -0.25);
            set_face(&mut state, known_axis, known_plus, 0.35);
        } else if known_plus != usize::MAX {
            set_face(&mut state, known_axis, known_plus, 0.35);
        } else {
            set_face(&mut state, known_axis, known_minus, -0.25);
        }
        state.ghost_eps.fill(0.17);
        let (gamma1, gamma2) = grid.edge_known_gammas(edge, &state.ux, &state.uy, &state.uz, false);
        let known_gamma = if kind == EdgeClosureKind::GhostQ {
            gamma2
        } else {
            gamma1
        };
        assert!(
            known_gamma.abs() > 0.0,
            "fixture needs a nonzero known gradient"
        );

        let face = if known_plus != usize::MAX {
            known_plus
        } else {
            known_minus
        };
        let original = get_face(&state, known_axis, face);
        let h = 1.0e-6;
        set_face(&mut state, known_axis, face, original + h);
        let plus = grid.static_load_potential_j(
            &state,
            &vec![[0.0; 6]; grid.cell_count()],
            MechanicalMagneticSource::None,
            None,
            None,
            0.0,
            false,
        );
        set_face(&mut state, known_axis, face, original - h);
        let minus = grid.static_load_potential_j(
            &state,
            &vec![[0.0; 6]; grid.cell_count()],
            MechanicalMagneticSource::None,
            None,
            None,
            0.0,
            false,
        );
        set_face(&mut state, known_axis, face, original);
        let d_potential_du = (plus - minus) / (2.0 * h);

        // At the imposed shear traction, the production force scatter's reciprocal
        // shear component is s_qp = target on GhostQ and s_pq = target on GhostP.
        let mut sigma_sym: [Vec<f64>; 3] =
            std::array::from_fn(|family| vec![0.0; grid.edges[family].len()]);
        let sigma_rot: [Vec<f64>; 3] =
            std::array::from_fn(|family| vec![0.0; grid.edges[family].len()]);
        for (family, edges) in grid.edges.iter().enumerate() {
            for (edge_index, e) in edges.iter().enumerate() {
                let target = match kind {
                    EdgeClosureKind::GhostQ if e.kind == kind => {
                        e.sign_q as f64 * e.static_t_p_on_q
                    }
                    EdgeClosureKind::GhostP if e.kind == kind => {
                        e.sign_p as f64 * e.static_t_q_on_p
                    }
                    _ => 0.0,
                };
                sigma_sym[family][edge_index] = target;
            }
        }
        let mut fx = vec![0.0; state.ux.len()];
        let mut fy = vec![0.0; state.uy.len()];
        let mut fz = vec![0.0; state.uz.len()];
        grid.assemble_forces_from_stresses(
            &vec![[0.0; 3]; grid.cell_count()],
            &sigma_sym,
            &sigma_rot,
            true,
            &mut fx,
            &mut fy,
            &mut fz,
        );
        let scattered_force = match known_axis {
            0 => fx[face],
            1 => fy[face],
            _ => fz[face],
        };
        assert!(scattered_force.abs() > 0.1);
        let scale = d_potential_du.abs().max(scattered_force.abs()).max(1.0);
        assert!(
            (d_potential_du + scattered_force).abs() <= 1.0e-8 * scale,
            "kind={kind:?}, axis={known_axis}, face={face}, dPhi/du={d_potential_du}, force={scattered_force}"
        );
    }

    #[test]
    fn linear_ghost_q_known_gamma_work_derivative_matches_force_scatter() {
        for wall in ["y-", "y+"] {
            assert_known_gamma_work_derivative_matches_force_scatter(
                wall,
                [1.0, 0.0, 0.0],
                EdgeClosureKind::GhostQ,
            );
        }
    }

    #[test]
    fn linear_ghost_p_known_gamma_work_derivative_matches_force_scatter() {
        for wall in ["x-", "x+"] {
            assert_known_gamma_work_derivative_matches_force_scatter(
                wall,
                [0.0, 1.0, 0.0],
                EdgeClosureKind::GhostP,
            );
        }
    }
}
