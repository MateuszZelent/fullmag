use super::{execute_reference_fdm, tests::make_test_plan};
use fullmag_ir::{
    AnisotropyReferenceIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, FdmMechanicalModeIR,
    FdmMechanicalSolverKindIR, FdmPlanIR, GridDimensions, MagnetostrictionLawIR, MechanicalDampingIR,
    OutputIR, ResolvedElasticMaterialPlanIR,
};

pub(crate) fn coupled_test_elastodynamics() -> FdmElastodynamicsPlanIR {
    FdmElastodynamicsPlanIR {
        mode: FdmMechanicalModeIR::VerletSubcycled,
        layout: FdmMechanicalLayoutIR::PlaneStress2D,
        requested_linear_solver: FdmMechanicalSolverKindIR::Auto,
        resolved_linear_solver: FdmMechanicalSolverKindIR::Auto,
        mech_grid: GridDimensions { cells: [1, 1, 1] },
        mech_origin_m: [0.0, 0.0, 0.0],
        mech_cell_m: [2.0e-9, 2.0e-9, 2.0e-9],
        mag_subgrid_offset: [0, 0, 0],
        material_id_mask: vec![1],
        has_air_voids: false,
        materials_voigt_lab: vec![ResolvedElasticMaterialPlanIR {
            material_id: 1,
            object_id: "magnet".to_string(),
            geometry_name: "magnet".to_string(),
            is_ferromagnet: true,
            density_kg_m3: 5_000.0,
            // Isotropic lambda=1 GPa, mu=0.65 GPa, in symmetric Voigt upper order.
            stiffness_voigt_lab_upper_pa: [
                2.3e9, 1.0e9, 1.0e9, 0.0, 0.0, 0.0, 2.3e9, 1.0e9, 0.0, 0.0, 0.0, 2.3e9,
                0.0, 0.0, 0.0, 0.65e9, 0.0, 0.0, 0.65e9, 0.0, 0.65e9,
            ],
            crystal_rotation_so3: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            theta_c: 1.0,
            interface_stabilizer_active: false,
            stiffness_min_eigenvalue_pa: 0.65e9,
            kelvin_mandel_stiffness_norm_pa: 4.3e9,
            v_max_m_s: 1_000.0,
            v_max_kelvin_mandel_upper_m_s: 1_000.0,
            nu_max_m2_s: 0.0,
            alpha_z: 1.0,
            alpha_kv_z: 2.0,
            damping: MechanicalDampingIR::None,
            nu_eff: 0.303030303030303,
            magnetostriction_law: Some(MagnetostrictionLawIR::Cubic {
                name: "test".to_string(),
                b1: 1.0e6,
                b2: 1.0e6,
            }),
            include_lattice_rotation: false,
            anisotropy_reference: AnisotropyReferenceIR::Clamped,
            delta_kc1_ms_j_m3: 0.0,
            thermal_bath_enabled: false,
            include_shape_rotation: false,
            shape_normal: [0.0, 0.0, 1.0],
            include_barnett_gyromagnetic: false,
            kinematics: fullmag_ir::ElasticKinematicsIR::SmallStrain,
            constitutive_model: fullmag_ir::FiniteStrainConstitutiveModelIR::SaintVenantKirchhoff,
            piezoelectric: None,
        }],
        stationary_magnetic_materials: Vec::new(),
        interface_cell_thetas: Vec::new(),
        boundary_conditions: Vec::new(),
        acoustic_drives: Vec::new(),
        loads: Vec::new(),
        include_lattice_rotation: false,
        thermal_temperature_k: 0.0,
        thermal_rng_seed: 42,
        hht_alpha: 0.0,
        cfl_safety: 0.85,
        dt_explicit_cfl_s: 1.0e-13,
        dt_imex_z_cfl_s: 0.0,
        v_imex_m_s: 1_000.0,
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

fn coupled_test_plan(dt: f64) -> FdmPlanIR {
    FdmPlanIR {
        grid: GridDimensions { cells: [1, 1, 1] },
        cell_size: [2.0e-9, 2.0e-9, 2.0e-9],
        region_mask: vec![0],
        initial_magnetization: vec![[1.0, 0.0, 0.0]],
        external_field: Some([0.0, 0.0, 1.0e5]),
        fixed_timestep: Some(dt),
        elastodynamics: Some(coupled_test_elastodynamics()),
        ..make_test_plan()
    }
}

#[test]
fn coupled_fdm_prescribed_strain_keeps_the_first_deadline_and_the_terminal_state() {
    let dt = 1.0e-22;
    let end = 2.5 * dt;
    for legacy in [false, true] {
        let strain = [2.0e-6, -1.0e-6, -1.0e-6, 0.0, 0.0, 1.0e-6];
        let mut plan = coupled_test_plan(dt);
        if legacy {
            plan.elastodynamics = None;
            plan.mel_uniform_strain = Some(strain);
            plan.mel_b1 = Some(1.0e6);
            plan.mel_b2 = Some(1.0e6);
        } else {
            let mechanics = plan.elastodynamics.as_mut().unwrap();
            mechanics.mode = FdmMechanicalModeIR::PrescribedStrain;
            mechanics.loads = vec![fullmag_ir::MechanicalLoadIR::PrescribedStrain { strain }];
        }
        let outputs = [
            OutputIR::Field { name: "H_eff".into(), every_seconds: 2.0 * dt },
            OutputIR::Field { name: "m".into(), every_seconds: 1.0e-12 },
            OutputIR::Scalar { name: "E_total".into(), every_seconds: 2.0 * dt },
        ];
        let run = execute_reference_fdm(&plan, end, &outputs, None, None).expect("prescribed strain");
        let fields = |name: &str| run.field_snapshots.iter()
            .filter(|s| s.name == name)
            .map(|s| (s.step, s.time))
            .collect::<Vec<_>>();
        assert_eq!(fields("H_eff"), [(0, 0.0), (2, 2.0 * dt), (3, end)]);
        assert_eq!(fields("m"), [(0, 0.0), (3, end)]);
        let scalar_steps = run.result.steps.iter().map(|s| s.step).collect::<Vec<_>>();
        assert_eq!(scalar_steps, [0, 2, 3]);
    }
}

#[test]
fn coupled_fdm_prescribed_strain_checks_progress_before_rounding_the_last_step() {
    let h = 1.0e-22_f64;
    let mut plan = fixed_strain_plan(h);
    let outputs = [OutputIR::Field { name: "m".into(), every_seconds: h }];
    for (nominal, end, steps) in [
        (1.0e-13, 1.0e-29, 1),
        (h, h.next_down(), 1),
        (h, h.next_up(), 1),
        (h, h * (1.0 + 1.0e-10), 2),
    ] {
        plan.fixed_timestep = Some(nominal);
        let run = execute_reference_fdm(&plan, end, &outputs, None, None).expect("fixed strain");
        let last = run.result.steps.last().unwrap();
        assert_eq!((last.step, last.time), (steps, end));
        assert_eq!(last.dt, (end - (steps - 1) as f64 * nominal).min(nominal));
        let field = run.field_snapshots.last().unwrap();
        assert_eq!((field.step, field.time), (steps, end));
    }
    plan.time_stage.start_time_s = 1.0;
    assert!(execute_reference_fdm(&plan, h, &outputs, None, None).is_err());
}

#[test]
fn coupled_fdm_prescribed_strain_respects_adaptive_endpoint_policy() {
    use fullmag_ir::{AdaptiveTimeStepIR, AdaptiveToleranceModeIR, IntegratorChoice};
    let h = 1.0e-22;
    let mut plan = fixed_strain_plan(h);
    plan.fixed_timestep = None;
    plan.adaptive_timestep = Some(AdaptiveTimeStepIR {
        tolerance_mode: AdaptiveToleranceModeIR::MaxError,
        atol: 1.0e-6,
        rtol: 0.0,
        dt_initial: Some(h),
        dt_min: h / 50.0,
        dt_max: Some(h),
        safety: 0.9,
        growth_limit: 2.0,
        shrink_limit: 0.25,
        max_spin_rotation: None,
        norm_tolerance: None,
    });
    // A drive edge is an interior event, not a physical stage endpoint.
    // It may not borrow the RK45 exception or be extended to dt_min.
    for method in [IntegratorChoice::Rk45, IntegratorChoice::Rk23] {
        let mut pulse = regional_pulse_plan(h);
        pulse.integrator = Some(method);
        pulse.fixed_timestep = None;
        pulse.adaptive_timestep = plan.adaptive_timestep.clone();
        pulse.adaptive_timestep.as_mut().unwrap().dt_min = h;
        let err = execute_reference_fdm(&pulse, h, &[], None, None)
            .err()
            .expect("an internal edge cannot be skipped by an adaptive minimum step");
        assert!(err.message.contains("below dt_min"), "{}", err.message);
    }
    let outputs = [OutputIR::Field { name: "m".into(), every_seconds: h }];
    for (end, steps) in [(0.005 * h, 1), (2.01 * h, 3)] {
        plan.integrator = Some(IntegratorChoice::Rk45);
        let run = execute_reference_fdm(&plan, end, &outputs, None, None).expect("RK45 endpoint");
        let last = run.result.steps.last().unwrap();
        assert_eq!((last.step, last.time), (steps, end));
        assert_eq!(last.dt, end - (steps - 1) as f64 * h);
        plan.integrator = Some(IntegratorChoice::Rk23);
        let err = execute_reference_fdm(&plan, end, &outputs, None, None)
            .err()
            .expect("RK23 cannot extend a stage up to dt_min");
        assert!(err.message.contains("dt_min"), "{}", err.message);
    }
}

fn fixed_strain_plan(dt: f64) -> FdmPlanIR {
    let mut plan = coupled_test_plan(dt);
    plan.elastodynamics = None;
    plan.mel_uniform_strain = Some([1.0e-6; 6]);
    plan.mel_b1 = Some(1.0e6);
    plan.mel_b2 = Some(1.0e6);
    plan
}

#[test]
fn coupled_fdm_prescribed_strain_separates_drive_edges_from_sampling_periods() {
    // Requesting more samples than accepted states is a coalescing operation.
    let h = 1.0e-14;
    let outputs = [OutputIR::Field { name: "m".into(), every_seconds: 0.25 * h }];
    let run = execute_reference_fdm(&fixed_strain_plan(h), h, &outputs, None, None).unwrap();
    assert_eq!(run.result.steps.last().unwrap().step, 1);
    assert_eq!(run.field_snapshots.len(), 2);

    // Drive edges are physical events even if they are separated by less than 1 as.
    let dt = 1.0e-22;
    let plan = regional_pulse_plan(dt);
    let outputs = [OutputIR::Field { name: "m".into(), every_seconds: 0.25 * dt }];
    let run = execute_reference_fdm(&plan, dt, &outputs, None, None).unwrap();
    let times = run.field_snapshots.iter().map(|frame| frame.time).collect::<Vec<_>>();
    assert_eq!(times, [0.0, 0.25 * dt, 0.75 * dt, dt]);
}

fn regional_pulse_plan(dt: f64) -> FdmPlanIR {
    let mut plan = fixed_strain_plan(dt);
    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
    let drive = fullmag_ir::RegionalFieldDriveIR {
        id: "pulse".into(),
        name: "Pulse".into(),
        kind: fullmag_ir::FieldDriveKindIR::Regional,
        enabled: true,
        target: fullmag_ir::FieldTargetIR::Global {},
        amplitude_b_t: 1.0e-3,
        direction: [0.0, 1.0, 0.0],
        spatial_profile: fullmag_ir::FieldSpatialProfileIR::Uniform {},
        waveform: fullmag_ir::TimeDependenceIR::Pulse { t_on: 0.25 * dt, t_off: 0.75 * dt },
        time_origin: fullmag_ir::FieldTimeOriginIR::StageLocal,
        activation: fullmag_ir::DriveActivationIR::AllTimeEvolution {},
        migration: None,
    };
    plan.regional_field_drive_bases = vec![fullmag_ir::ResolvedRegionalFieldDriveBasisIR {
        drive: drive.clone(),
        field_xyz: vec![[0.0, 1.0e-3 / crate::MU0, 0.0]],
        projection_signature: "pulse".into(),
    }];
    plan.field_drives = vec![drive];
    plan
}

fn assert_half_pulse_rotation(mut plan: FdmPlanIR, h_y: f64, dt: f64) {
    plan.enable_exchange = false;
    plan.enable_demag = false;
    plan.external_field = None;
    plan.material.damping = 0.0;
    plan.mel_uniform_strain = Some([0.0; 6]);
    let run = execute_reference_fdm(&plan, dt, &[], None, None).unwrap();
    let mz = run.result.final_magnetization[0][2];
    let expected = -(plan.gyromagnetic_ratio * h_y * dt / 2.0).sin();
    assert!((mz - expected).abs() < 1e-12, "m_z={mz}, expected {expected}");
}

#[test]
fn coupled_fdm_regional_pulse_delivers_the_full_spin_rotation() {
    let dt = 2.0_f64.powi(-47);
    assert_half_pulse_rotation(regional_pulse_plan(dt), 1.0e-3 / crate::MU0, dt);

    // Advance the elastic lattice but decouple it for an analytic spin check.
    let mut plan = coupled_test_plan(dt);
    let pulse = regional_pulse_plan(dt);
    plan.field_drives = pulse.field_drives;
    plan.regional_field_drive_bases = pulse.regional_field_drive_bases;
    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
    plan.enable_exchange = false;
    plan.enable_demag = false;
    plan.external_field = None;
    plan.material.damping = 0.0;
    plan.elastodynamics.as_mut().unwrap().materials_voigt_lab[0].magnetostriction_law = None;
    let outputs = [OutputIR::Field { name: "m".into(), every_seconds: dt / 4.0 }];
    let angle = plan.gyromagnetic_ratio * (1.0e-3 / crate::MU0) * (dt / 2.0);
    use fullmag_ir::IntegratorChoice::{Heun, Rk4, Rk23, Rk45};
    for method in [Heun, Rk4, Rk23, Rk45] {
        plan.integrator = Some(method);
        let check = |run: crate::types::ExecutedRun| {
            let mz = run.result.final_magnetization[0][2];
            let times = run.field_snapshots.iter().map(|frame| frame.time).collect::<Vec<_>>();
            assert_eq!(times, [0.0, dt / 4.0, 0.75 * dt, dt], "{method:?}");
            assert_eq!(run.result.steps.last().unwrap().step, 3);
            assert!((mz + angle.sin()).abs() < 1e-12, "{method:?} m_z={mz}, angle={angle}");
        };
        check(execute_reference_fdm(&plan, dt, &outputs, None, None).unwrap());
        #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
        check(crate::fdm::cpu::native_hpc::execute_native_hpc_fdm(
            &plan, dt, &outputs, None, None, None,
        ).unwrap());
    }
}

#[test]
fn coupled_fdm_direct_torques_advance_the_lattice_coupled_spin() {
    check_spin_torques(false);
}

#[test]
fn coupled_fdm_prescribed_strain_tracks_the_current_window() {
    check_spin_torques(true);
}

fn check_spin_torques(prescribed: bool) {
    // With no field, alpha = 0, Lambda = 1, p = y and m(0) = x the
    // Slonczewski solution is (sech(a t), -tanh(a t), 0). A damping-like
    // SOT with xi_DL = P has the opposite sign for these chosen currents.
    let h = 2.0_f64.powi(-47);
    let mut plan = coupled_test_plan(h);
    plan.integrator = Some(fullmag_ir::IntegratorChoice::Rk45);
    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
    plan.enable_exchange = false;
    plan.enable_demag = false;
    plan.external_field = None;
    plan.material.damping = 0.0;
    if prescribed {
        plan.elastodynamics = None;
        plan.mel_uniform_strain = Some([0.0; 6]);
        plan.mel_b1 = Some(3.0e6);
        plan.mel_b2 = Some(1.0e6);
    } else {
        plan.elastodynamics.as_mut().unwrap().materials_voigt_lab[0].magnetostriction_law = None;
    }
    let j = 1.0e11;
    let p = 0.4;
    let thickness = plan.cell_size[2];
    let rate = (plan.gyromagnetic_ratio / crate::MU0) * (1.054_571_817e-34 / 1.602_176_634e-19)
        * j * p / (2.0 * plan.material.saturation_magnetisation * thickness);
    let check = |plan: &FdmPlanIR, count: u64, angle: f64| {
        let verify = |run: crate::types::ExecutedRun| {
            let m = run.result.final_magnetization[0];
            assert_eq!(run.result.steps.last().unwrap().step, count);
            assert!((m[0] - angle.cosh().recip()).abs() < 1e-13, "{m:?}");
            assert!((m[1] - angle.tanh()).abs() < 1e-13, "{m:?}, expected {}", angle.tanh());
            assert!(m[2].abs() < 1e-13, "{m:?}");
        };
        verify(execute_reference_fdm(plan, h, &[], None, None).unwrap());
        #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
        if !prescribed {
            verify(crate::fdm::cpu::native_hpc::execute_native_hpc_fdm(
                plan, h, &[], None, None, None,
            ).unwrap());
        }
    };

    let mut stt = plan.clone();
    stt.current_density = Some([0.0, 0.0, j]);
    stt.stt_spin_polarization = Some([0.0, 1.0, 0.0]);
    stt.stt_degree = Some(p);
    stt.stt_lambda = Some(1.0);
    stt.stt_thickness = Some(thickness);
    stt.slonczewski_formula_version = Some("slonczewski.fullmag.v2".into());
    stt.slonczewski_stack_normal = Some([0.0, 0.0, 1.0]);
    stt.slonczewski_active_mask = Some(vec![true]);
    check(&stt, 1, -rate * h);
    let (on, off) = (h / 4.0, 0.75 * h);
    stt.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
        source: "heaviside(t - t_on) - heaviside(t - t_off)".into(),
        constants: [("t_on".into(), on), ("t_off".into(), off)].into_iter().collect(),
        event_times_s: vec![on, off],
    });
    check(&stt, 3, -rate * (off - on));
    // The full representable step before the current starts has zero area,
    // even when a fractional RK stage rounds to the right endpoint.
    let mut before = stt.clone();
    before.time_stage.start_time_s = on.next_down();
    let interval = on - before.time_stage.start_time_s;
    before.fixed_timestep = Some(interval);
    let zero = execute_reference_fdm(&before, interval, &[], None, None).unwrap();
    assert_eq!(zero.result.steps.last().unwrap().time, on);
    assert_eq!(zero.result.final_magnetization, before.initial_magnetization);

    // The full next representable interval lies inside this pulse.
    // Use a relative check: the entire spin rotation is smaller than
    // the usual absolute tolerance for a macroscopic trajectory.
    let mut pulse = stt.clone();
    let a = 1.0e-9_f64;
    let b = a.next_up();
    pulse.time_stage.start_time_s = a;
    pulse.fixed_timestep = Some(b - a);
    pulse.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
        source: "heaviside(t - a) - heaviside(t - b)".into(),
        constants: [("a".into(), a), ("b".into(), b)].into_iter().collect(),
        event_times_s: vec![a, b],
    });
    let driven = execute_reference_fdm(&pulse, b - a, &[], None, None).unwrap();
    let last = driven.result.steps.last().unwrap();
    assert_eq!((last.step, last.time), (1, b));
    let expected = -(rate * (b - a)).tanh();
    let measured = driven.result.final_magnetization[0][1];
    assert!((measured / expected - 1.0).abs() < 1e-10, "{measured} vs {expected}");

    stt.slonczewski_active_mask = Some(vec![false]);
    check(&stt, 3, 0.0);

    plan.sot_formula_version = Some("prescribed_sot.fullmag.v1".into());
    plan.sot_xi_dl = Some(p);
    plan.sot_xi_fl = Some(0.0);
    plan.sot_sigma = Some([0.0, 1.0, 0.0]);
    plan.sot_thickness = Some(thickness);
    plan.sot_target = Some(fullmag_ir::RegionRefIR {
        object_id: "magnet".into(),
        region_id: None,
    });
    plan.sot_active_mask = Some(vec![true]);
    for (current, value) in [(j, 1.0), (-j, 0.5), (j, 0.0)] {
        plan.sot_current_density = Some(current);
        plan.sot_envelope = Some(fullmag_ir::TimeEnvelopeIR::Constant { value });
        plan.sot_drive = Some(fullmag_ir::PrescribedSotV1DriveIR::SignedScalar {
            current_density_apm2: current,
            sigma_hat: [0.0, 1.0, 0.0],
            envelope: plan.sot_envelope.clone(),
        });
        check(&plan, 1, rate * h * (current / j) * value);
    }
}

#[test]
fn coupled_fdm_rounded_difference_keeps_the_authored_pulse_edges() {
    // The representable difference does not round-trip to the authored
    // instant. Exercise reconstruction on either side of the discontinuity.
    let scale = 1.0 / 1024.0;
    let h = 3.0e-11 * scale;
    for (start, origin, offset) in [
        (7.0e-12 * scale, 1.0e-12 * scale, 2.1e-11 * scale),
        (1.0e-11 * scale, 0.0, 2.5e-11 * scale),
    ] {
        let on = origin + offset;
        let off = on + 1.0e-11 * scale;
        assert_ne!(start + (on - start), on);
        let mut plan = regional_pulse_plan(h);
        plan.enable_exchange = false;
        plan.enable_demag = false;
        plan.external_field = None;
        plan.material.damping = 0.0;
        plan.mel_uniform_strain = Some([0.0; 6]);
        plan.time_stage.start_time_s = start;
        plan.time_stage.waveform_origin_time_s = Some(origin);
        let drive = &mut plan.field_drives[0];
        drive.time_origin = if origin == 0.0 {
            fullmag_ir::FieldTimeOriginIR::Absolute
        } else {
            fullmag_ir::FieldTimeOriginIR::StageLocal
        };
        drive.waveform = fullmag_ir::TimeDependenceIR::Pulse { t_on: offset, t_off: off - origin };
        plan.regional_field_drive_bases[0].drive = drive.clone();
        let outputs = [OutputIR::Field { name: "m".into(), every_seconds: h / 8.0 }];
        let run = execute_reference_fdm(&plan, h, &outputs, None, None).unwrap();
        let mz = run.result.final_magnetization[0][2];
        let angle = plan.gyromagnetic_ratio * (1.0e-3 / crate::MU0) * (off - on);
        assert!((mz + angle.sin()).abs() < 1e-12, "m_z={mz}, angle={angle}");
        let times = run.field_snapshots.iter().map(|frame| frame.time).collect::<Vec<_>>();
        assert_eq!(times, [start, on, (off - origin) + origin, start + h]);
        assert_eq!(run.result.steps.last().unwrap().step, 3);
    }
}

#[test]
fn coupled_fdm_cylinder_pulse_delivers_the_full_spin_rotation() {
    let dt = 2.0_f64.powi(-47);
    let mut plan = fixed_strain_plan(dt);
    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
    plan.has_oersted_cylinder = true;
    plan.oersted_realization = Some(fullmag_ir::OerstedRealization::InfiniteCylinder);
    plan.oersted_current = Some(2.0e-3);
    plan.oersted_radius = Some(1.0e-8);
    plan.oersted_center = Some([-4.0e-9, 1.0e-9, 0.0]);
    plan.oersted_axis = Some([0.0, 0.0, 1.0]);
    plan.oersted_time_dep_kind = 2;
    plan.oersted_time_dep_t_on = 0.25 * dt;
    plan.oersted_time_dep_t_off = 0.75 * dt;
    let peak = 2.0e-3 * 5.0e-9 / (std::f64::consts::TAU * 1.0e-16);
    assert_half_pulse_rotation(plan, peak, dt);
}

#[test]
fn coupled_fdm_prescribed_strain_observes_cylinder_pulse_edges() {
    // All four absolute times are exact. Use a short nonzero origin so the
    // test distinguishes stage-local offsets from absolute pulse boundaries.
    let dt = 2.0_f64.powi(-73);
    let mut plan = fixed_strain_plan(dt);
    plan.time_stage.study_kind = fullmag_ir::StudyKindIR::TimeEvolution;
    plan.time_stage.start_time_s = 2.0 * dt;
    plan.has_oersted_cylinder = true;
    plan.oersted_current = Some(2.0e-3);
    plan.oersted_radius = Some(10.0e-9);
    plan.oersted_realization = Some(fullmag_ir::OerstedRealization::InfiniteCylinder);
    plan.oersted_axis = Some([0.0, 0.0, 1.0]);
    plan.oersted_time_dep_kind = 2;
    plan.oersted_time_dep_t_on = 2.25 * dt;
    plan.oersted_time_dep_t_off = 2.75 * dt;
    use crate::solver_runtime::engine::FdmEngine;
    use crate::solvers::fdm::execute::execute_fdm;
    let outputs = [OutputIR::Field { name: "H_eff".into(), every_seconds: 0.25 * dt }];
    for origin in [[0.0; 3], [8e-9, -4e-9, 12e-9]] {
        plan.origin_m = origin;
        let certificate = fullmag_ir::FdmGridCertificateIR::new_with_masks(
            origin, plan.grid.cells, plan.cell_size, 1,
            fullmag_plan::FDM_GRID_ESTIMATED_BYTES_PER_CELL, None, &plan.region_mask,
        ).unwrap().with_object_ids(vec!["magnet".into()]);
        plan.grid_certificate = Some(certificate);
        // The cell centre is 5 nm to the right of the axis in either grid.
        plan.oersted_center = Some([origin[0] - 4.0e-9, origin[1] + 1.0e-9, origin[2]]);
        let run = execute_fdm(FdmEngine::CpuReference, &plan, dt, &outputs, None, None).unwrap();
        let fields = run.field_snapshots;
        let times = fields.iter().map(|frame| frame.time).collect::<Vec<_>>();
        assert_eq!(times, [2.0 * dt, 2.25 * dt, 2.75 * dt, 3.0 * dt]);
        let peak = 2.0e-3_f64 * 5.0e-9 / (std::f64::consts::TAU * 1.0e-16);
        for (frame, expected) in fields.iter().zip([0.0, peak, 0.0, 0.0]) {
            assert!((frame.values[1] - fields[0].values[1] - expected).abs() < 1.0e-6);
        }
    }
    let rejected = |engine, p: &FdmPlanIR| {
        let err = execute_fdm(engine, p, dt, &outputs, None, None).err().unwrap();
        assert!(err.message.contains("oersted"), "{}", err.message);
    };
    rejected(FdmEngine::CpuNativeHpc, &plan);
    let mut other = plan.clone();
    other.elastodynamics = Some(coupled_test_elastodynamics());
    rejected(FdmEngine::CpuReference, &other);
    plan.grid_certificate.as_mut().unwrap().object_ids.push("other".into());
    rejected(FdmEngine::CpuReference, &plan);
}

#[test]
fn coupled_fdm_clock_also_preserves_the_pure_elastic_step_and_terminal_snapshot() {
    let dt = 1.0e-22;
    let mut plan = coupled_test_plan(dt);
    plan.initial_magnetization.clear();
    plan.enable_exchange = false;
    plan.external_field = None;
    let material = &mut plan.elastodynamics.as_mut().unwrap().materials_voigt_lab[0];
    material.is_ferromagnet = false;
    material.magnetostriction_law = None;
    assert!(plan.is_elastic_only());
    let outputs = [OutputIR::Field {
        name: "u".to_string(),
        every_seconds: 2.0 * dt,
    }];
    let artifacts = crate::artifact_pipeline::ArtifactRecorder::in_memory(Default::default());
    let executed = crate::fdm::cpu::elastodynamics_driver::execute_pure_elastic_fdm_cpu(
        &plan, 2.5 * dt, &outputs, artifacts,
    )
    .expect("pure mechanics must respect the selected step");
    assert_eq!(executed.result.steps.len(), 4);
    let last = executed.result.steps.last().unwrap();
    assert_eq!(last.step, 3);
    assert_eq!(last.time, 2.5 * dt);
    assert!((last.dt - 0.5 * dt).abs() <= 16.0 * f64::EPSILON * dt);
    let frames: Vec<_> = executed.field_snapshots.iter().map(|field| field.step).collect();
    assert_eq!(frames, [0, 2, 3]);
}

#[test]
fn coupled_fdm_cpu_steps_and_saves_when_horizon_equals_dt_below_old_tolerance() {
    let dt = 1.0e-22;
    let plan = coupled_test_plan(dt);
    let outputs = [
        OutputIR::Field {
            name: "m".to_string(),
            every_seconds: 1.0e-15,
        },
        OutputIR::Field {
            name: "u".to_string(),
            every_seconds: 1.0e-15,
        },
        OutputIR::Scalar {
            name: "E_total".to_string(),
            every_seconds: 1.0e-15,
        },
    ];
    let output = tempfile::tempdir().expect("temporary output directory");
    let context = crate::artifacts::FieldArtifactContext {
        snapshot_owner: None,
        problem_name: "coupled-sub-epsilon-step".to_string(),
        ir_version: "v0".to_string(),
        source_hash: None,
        execution_mode: fullmag_ir::ExecutionMode::Strict,
        layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
        magnetization_field_semantics: Ok(None),
        execution_resolution: None,
    };
    let mut pipeline = crate::artifact_pipeline::ArtifactPipeline::start(
        output.path().to_path_buf(),
        context,
        2,
    )
    .expect("artifact pipeline");
    let executed = execute_reference_fdm(&plan, dt, &outputs, None, Some(pipeline.sender()))
        .expect("coupled FDM CPU should execute its single tiny timestep");
    pipeline.finish().expect("finish artifact pipeline");

    assert_eq!(
        executed.result.steps.iter().map(|stats| stats.step).collect::<Vec<_>>(),
        [0, 1],
        "until == dt must publish the initial state and one accepted step"
    );
    let terminal = executed.result.steps.last().expect("terminal stats");
    assert_eq!(terminal.time.to_bits(), dt.to_bits());
    assert_eq!(terminal.dt.to_bits(), dt.to_bits());
    assert_ne!(
        executed.result.final_magnetization[0].map(f64::to_bits),
        plan.initial_magnetization[0].map(f64::to_bits),
        "the accepted coupled step must advance the magnetic state"
    );

    let scalar_rows = std::fs::read_to_string(output.path().join("scalars.csv"))
        .expect("saved scalar trace");
    let mut lines = scalar_rows.lines();
    let header: Vec<_> = lines.next().unwrap().split(',').collect();
    let last: Vec<_> = lines.last().unwrap().split(',').collect();
    let scalar = |name| last[header.iter().position(|&s| s == name).unwrap()].parse::<f64>().unwrap();
    assert_eq!(scalar("step"), 1.0);
    assert_eq!(scalar("time"), terminal.time);
    assert_eq!(scalar("solver_dt"), terminal.dt);
    let frames: serde_json::Value = serde_json::from_slice(
        &std::fs::read(output.path().join("frames.json")).expect("saved field frame index"),
    )
    .expect("decode saved field frame index");
    let frames = frames["frames"].as_array().expect("frame list");
    for quantity in ["m", "u"] {
        assert!(
            frames.iter().any(|frame| {
                frame["step"].as_u64() == Some(1)
                    && frame["time_s"].as_f64() == Some(dt)
                    && frame["quantity_ids"].as_array().is_some_and(|ids| {
                        ids.iter().any(|id| id.as_str() == Some(quantity))
                    })
            }),
            "saved terminal step 1 is missing field {quantity}: {frames:?}"
        );
    }
}

#[test]
fn coupled_fdm_loaded_relaxation_publishes_initial_and_accepted_fields_on_cpu() {
    use fullmag_ir::{MechanicalLoadIR, RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR};
    // This tilt makes the first descent step increase stored energy but
    // decrease the reduced potential. See the 40 nm test case in note 0710.
    let mut plan = coupled_test_plan(1e-14);
    plan.cell_size = [10e-9; 3];
    plan.grid.cells = [4; 3];
    plan.region_mask = vec![0; 64];
    plan.initial_magnetization = vec![[0.96, 0.28, 0.0]; 64];
    plan.material.saturation_magnetisation = 140e3;
    plan.material.exchange_stiffness = 3.7e-12;
    plan.external_field = None;
    let mechanics = plan.elastodynamics.as_mut().unwrap();
    mechanics.mode = FdmMechanicalModeIR::Quasistatic;
    mechanics.layout = FdmMechanicalLayoutIR::Virieux3d;
    mechanics.requested_linear_solver = FdmMechanicalSolverKindIR::DirectCudssMkl;
    mechanics.resolved_linear_solver = FdmMechanicalSolverKindIR::DirectCudssMkl;
    mechanics.mech_grid = plan.grid.clone();
    mechanics.mech_cell_m = plan.cell_size;
    mechanics.material_id_mask = vec![1; 64];
    mechanics.picard_tolerance = Some(1e-14);
    let mat = &mut mechanics.materials_voigt_lab[0];
    mat.density_kg_m3 = 5170.0;
    mat.stiffness_voigt_lab_upper_pa = [
        269e9, 107.7e9, 107.7e9, 0.0, 0.0, 0.0, 269e9, 107.7e9, 0.0, 0.0, 0.0, 269e9, 0.0, 0.0,
        0.0, 76.4e9, 0.0, 0.0, 76.4e9, 0.0, 76.4e9,
    ];
    mat.stiffness_min_eigenvalue_pa = 76.4e9;
    mat.kelvin_mandel_stiffness_norm_pa = 484.4e9;
    mat.magnetostriction_law = Some(MagnetostrictionLawIR::Cubic {
        name: "tilted".into(),
        b1: -4.839e6,
        b2: -3.438e6,
    });
    mechanics.loads = vec![MechanicalLoadIR::PrescribedStress {
        stress: [-1.613e6, 0.8065e6, 0.8065e6, 0.0, 0.0, 0.0],
    }];
    let outputs = ["m", "u", "eps", "sigma"].map(|name| OutputIR::Field {
        name: name.into(),
        every_seconds: 1e-12,
    });
    for algorithm in [
        RelaxationAlgorithmIR::ProjectedGradientBb,
        RelaxationAlgorithmIR::NonlinearCg,
    ] {
        plan.relaxation = Some(RelaxationControlIR {
            algorithm,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1e-12),
                energy_tolerance_j: None,
                max_steps: Some(1),
                max_relaxation_time_s: None,
            },
        });
        let check = |run: crate::types::ExecutedRun| {
            let steps = &run.result.steps;
            assert_eq!(steps.iter().map(|s| s.step).collect::<Vec<_>>(), [0, 1]);
            assert_eq!(steps[0].time, steps[1].time);
            assert!((steps[0].max_torque_Apm - 47.06929876189744).abs() < 1e-5);
            assert!((steps[1].mx - 0.9299115063759766).abs() < 1e-7);
            let delta = (steps[1].e_total - steps[0].e_total) / (40e-9_f64).powi(3);
            assert!(
                (delta - 3.0323233738506623).abs() < 1e-5,
                "stored energy change {delta} J/m^3"
            );
            for field in ["m", "u", "eps", "sigma"] {
                let sampled = run
                    .field_snapshots
                    .iter()
                    .filter(|s| s.name == field)
                    .map(|s| s.step)
                    .collect::<Vec<_>>();
                assert_eq!(sampled, [0, 1], "{field}");
            }
        };
        check(execute_reference_fdm(&plan, f64::INFINITY, &outputs, None, None).unwrap());
        #[cfg(any(feature = "cuda", feature = "fdm-native-cpu"))]
        check(
            crate::fdm::cpu::native_hpc::execute_native_hpc_fdm(
                &plan,
                f64::INFINITY,
                &outputs,
                None,
                None,
                None,
            )
            .unwrap(),
        );
    }
}

#[test]
fn coupled_fdm_cpu_unbounded_relaxation_respects_the_step_limit() {
    let mut plan = coupled_test_plan(1e-22);
    plan.relaxation = Some(fullmag_ir::RelaxationControlIR {
        algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
        stop: fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: None,
            energy_tolerance_j: None,
            max_steps: Some(2),
            max_relaxation_time_s: None,
        },
    });
    let executed = execute_reference_fdm(&plan, f64::INFINITY, &[], None, None)
        .expect("step-limited relaxation does not require a finite horizon");
    let last = executed.result.steps.last().unwrap();
    assert_eq!(last.step, 2);
    assert_eq!(last.time, 2e-22);
}

#[test]
fn coupled_fdm_cpu_advances_a_partial_final_interval_below_old_tolerance() {
    let dt = 1.0e-22;
    let end = 2.5e-22;
    let plan = coupled_test_plan(dt);
    let outputs = [OutputIR::Field {
        name: "m".into(),
        every_seconds: 2.0 * dt,
    }];
    let executed = execute_reference_fdm(&plan, end, &outputs, None, None)
        .expect("coupled FDM CPU should advance a partial final interval");

    assert_eq!(
        executed.result.steps.iter().map(|stats| stats.step).collect::<Vec<_>>(),
        [0, 1, 2, 3],
        "the final interval must be reached through two full steps and one partial step"
    );
    let terminal = executed.result.steps.last().expect("terminal stats");
    let frames: Vec<_> = executed.field_snapshots.iter().map(|field| field.step).collect();
    assert_eq!(frames, [0, 2, 3]);
    let saved = executed.field_snapshots.last().unwrap();
    assert_eq!(saved.time, terminal.time);
    assert_eq!(saved.values.as_slice(), executed.result.final_magnetization[0].as_slice());
    let time_tolerance = 16.0 * f64::EPSILON * end;
    let dt_tolerance = 16.0 * f64::EPSILON * dt;
    assert!((terminal.time - end).abs() <= time_tolerance);
    assert!((terminal.dt - 0.5 * dt).abs() <= dt_tolerance);
    assert_ne!(
        executed.result.final_magnetization[0].map(f64::to_bits),
        plan.initial_magnetization[0].map(f64::to_bits)
    );
}
