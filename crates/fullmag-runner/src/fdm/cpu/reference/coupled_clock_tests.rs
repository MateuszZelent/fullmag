use super::{execute_reference_fdm, tests::make_test_plan};
use fullmag_ir::{
    AnisotropyReferenceIR, FdmElastodynamicsPlanIR, FdmMechanicalLayoutIR, FdmMechanicalModeIR,
    FdmMechanicalSolverKindIR, FdmPlanIR, GridDimensions, MagnetostrictionLawIR, MechanicalDampingIR,
    OutputIR, ResolvedElasticMaterialPlanIR,
};

pub(in crate::fdm::cpu) fn coupled_test_elastodynamics() -> FdmElastodynamicsPlanIR {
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
