use super::*;
use fullmag_ir::{BackendPlanIR, ExecutionPlanIR, ProblemIR};
use serde_json::json;

fn tiny_relax_problem(field: [f64; 3], stage: &str) -> ProblemIR {
    let mut problem: ProblemIR = serde_json::from_value(json!({
        "ir_version": fullmag_ir::IR_VERSION,
        "problem_meta": {
            "name": "native_fmr_map_fixture", "description": "Small P1 field continuation",
            "script_language": "python", "script_source": null,
            "script_api_version": fullmag_ir::IR_VERSION,
            "serializer_version": fullmag_ir::IR_VERSION,
            "entrypoint_kind": "build", "source_hash": null,
            "runtime_metadata": {
                "runtime_selection": {"device":"cpu","precision":"double"},
                "producer_run_id": "run-native-fmr-map",
                "producer_stage_id": stage,
                "producer_stage_kind": "relaxation"
            }, "backend_revision": null, "seeds": []
        },
        "geometry": {"entries":[{"kind":"box","name":"strip","size":[1e-8,1e-8,1e-8]}]},
        "regions": [{"name":"strip","geometry":"strip"}],
        "materials": [{
            "name":"Py","saturation_magnetisation":800000.0,
            "exchange_stiffness":1.3e-11,"damping":0.02,
            "uniaxial_anisotropy":null,"anisotropy_axis":null
        }],
        "magnets": [{
            "name":"strip","region":"strip","material":"Py",
            "initial_magnetization":{"kind":"uniform","value":[0.98, 0.198997487421324, 0.0]}
        }],
        "energy_terms": [{"kind":"exchange"},{"kind":"zeeman","B":field}],
        "study": {
            "kind":"relaxation","algorithm":"projected_gradient_bb",
            "stop":{"torque_tolerance_apm":100.0,"max_steps":1000},
            "sampling":{"outputs":[]}
        },
        "backend_policy": {
            "requested_backend":"fem","execution_precision":"double",
            "discretization_hints":{"fdm":null,"fem":{"order":1,"hmax":1e-8},"hybrid":null}
        },
        "validation_profile":{"execution_mode":"strict"}
    }))
    .expect("P1 Relax ProblemIR");
    let mesh = fullmag_ir::MeshIR {
        quadratic_geometry: None,
        mesh_name: "one_tetrahedron".into(),
        nodes: vec![
            [0.0, 0.0, 0.0],
            [1e-8, 0.0, 0.0],
            [0.0, 1e-8, 0.0],
            [0.0, 0.0, 1e-8],
        ],
        cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3]]),
        element_markers: vec![1],
        facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![
            [0, 2, 1],
            [0, 1, 3],
            [0, 3, 2],
            [1, 2, 3],
        ]),
        boundary_markers: vec![1, 2, 3, 4],
        periodic_boundary_pairs: vec![],
        periodic_node_pairs: vec![],
        per_domain_quality: Default::default(),
    };
    problem.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
        fdm_grid_assets: vec![],
        fem_mesh_assets: vec![],
        fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
            mesh_source: None,
            mesh: Some(mesh),
            region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                geometry_name: "strip".into(),
                marker: 1,
            }],
            object_region_markers: vec![],
            build_report: None,
        }),
    });
    problem
}

fn run_native_relax(
    problem: &ProblemIR,
    plan: &ExecutionPlanIR,
    directory: &Path,
    stage: &str,
) -> FemRelaxStageHandoff {
    // The native dispatch requires a positive horizon, including for PG-BB.
    // The torque criterion and max_steps above control the minimization.
    let result = fullmag_runner::run_planned_problem(problem, plan, 1e-9, directory)
        .expect("native P1 Relax must run");
    assert_eq!(result.status, fullmag_runner::RunStatus::Completed);
    let completion = result.completion.as_ref().expect("native Relax completion");
    assert!(
        completion.qualifies_driven_equilibrium(),
        "Relax must converge: {completion:?}"
    );
    let BackendPlanIR::Fem(fem) = &plan.backend_plan else {
        panic!("FEM Relax plan")
    };
    let read = |path: &str| std::fs::read(directory.join(path)).expect("native certificate member");
    let (certified, recomputed) =
        fullmag_runner::CertifiedFemEquilibriumFields::artifact_paths_for_material(&fem.material);
    let bundle = FemRelaxStageHandoff {
        producer: FemRelaxStageHandoffProducer {
            run_id: "run-native-fmr-map".into(),
            step_id: stage.into(),
            task_id: fullmag_session::task_id_for_study_step("run-native-fmr-map", stage).unwrap(),
            attempt_id: format!("attempt-{stage}"),
            ownership_epoch: 1,
            resource_id: "cpu-fixture".into(),
            lease_token_sha256: format!("sha256:{}", "a".repeat(64)),
        },
        source_run_id: "run-native-fmr-map".into(),
        source_stage_id: stage.into(),
        source_stage_kind: SOURCE_STAGE_KIND.into(),
        prepared_execution_plan_json: serde_json::to_vec(plan).unwrap(),
        relax_completion_json: serde_json::to_vec(completion).unwrap(),
        equilibrium_m0_json: serde_json::to_vec(&result.final_magnetization).unwrap(),
        lane_evidence_json: None,
        accepted_fields_json: read(
            fullmag_runner::CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(
                &fem.material,
            ),
        ),
        certified_fields_json: read(certified),
        linearization_certificate_json: read(recomputed),
        producer_provenance_json: read(
            fullmag_runner::FEM_RELAXATION_PRODUCER_PROVENANCE_RELATIVE_PATH,
        ),
    };
    let encoded =
        encode_fem_relax_stage_handoff(&bundle, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES).unwrap();
    let signed = seal_portable_handoff(&encoded, &[9; 32]).unwrap();
    let decoded = decode_fem_relax_stage_handoff(
        open_portable_handoff(&signed, &[9; 32]).unwrap(),
        FEM_RELAX_STAGE_HANDOFF_MAX_BYTES,
    )
    .unwrap();
    replay_portable_handoff(&decoded).expect("native Relax certificates must replay");
    decoded
}

fn response_problem(base: &ProblemIR, frequencies: Vec<f64>) -> ProblemIR {
    let mut problem = base.clone();
    problem.study = serde_json::from_value(json!({
        "kind":"frequency_response",
        "dynamics":{"kind":"llg","gyromagnetic_ratio":221100.0,"integrator":"heun","fixed_timestep":1e-13},
        "operator":{"kind":"linearized_llg","include_demag":false},
        "equilibrium":{"kind":"provided"},
        "k_sampling":{"kind":"single","k_vector":[0.0,0.0,0.0]},
        "normalization":"unit_l2","damping_policy":"include",
        "excitation":{"field_au_per_m":[0.0,1000.0,0.0],"phase_rad":0.0},
        "frequencies_hz":{"values_hz":frequencies},
        "sampling":{"outputs":[{"kind":"frequency_response_output","observable":"absorbed_power_density"}]}
    })).expect("P1 RF StudyIR");
    let metadata = &mut problem.problem_meta.runtime_metadata;
    for key in [
        "producer_run_id",
        "producer_stage_id",
        "producer_stage_kind",
    ] {
        metadata.remove(key);
    }
    problem
}

fn run_native_response(
    base: &ProblemIR,
    handoff: &AcceptedFemRelaxStageHandoff,
    m0: &[[f64; 3]],
    frequencies: Vec<f64>,
    directory: &Path,
    stage: &str,
) -> Vec<serde_json::Value> {
    let problem = response_problem(base, frequencies.clone());
    let target = fullmag_plan::plan(&problem).expect("RF plan");
    let bound = fullmag_runner::materialize_accepted_fem_frequency_response_relax_handoff(
        &target, handoff, m0,
    )
    .expect("bind certified native M0 to RF");
    let BackendPlanIR::FemFrequencyResponse(rf) = &bound.backend_plan else {
        unreachable!()
    };
    assert!(fullmag_runner::frequency_response_equilibrium_verified(rf));
    let identity = fullmag_runner::eigen::FrequencyDomainArtifactIdentity::try_new(
        "session:native",
        "run:native",
        stage,
        "runtime:native",
    )
    .unwrap();
    let started = std::time::Instant::now();
    let result = fullmag_runner::run_planned_problem_with_artifact_identity(
        &problem, &bound, 1e-9, directory, &identity,
    )
    .expect("native P1 frequency response must run");
    assert_eq!(result.status, fullmag_runner::RunStatus::Completed);
    assert_eq!(
        result.steps.last().map(|step| step.step),
        Some(frequencies.len() as u64)
    );
    let sweep: serde_json::Value = serde_json::from_slice(
        &std::fs::read(directory.join("response/magnetic_response_sweep.v1.json")).unwrap(),
    )
    .unwrap();
    let points = sweep["points"].as_array().expect("RF sweep points").clone();
    assert_eq!(points.len(), frequencies.len());
    for (point, frequency) in points.iter().zip(frequencies) {
        assert_eq!(point["frequency_hz"].as_f64().unwrap(), frequency);
        let power = point["absorbed_power_density"]
            .as_f64()
            .expect("physical absorbed power");
        assert!(power.is_finite() && power >= 0.0);
        assert_eq!(point["absorbed_power_density_provenance"]["units"], "W/m^3");
        assert_eq!(
            point["absorbed_power_density_provenance"]["physical_power_density"],
            true
        );
        let residual = point["relative_residual_l2_norm"]
            .as_f64()
            .expect("native residual");
        assert!((0.0..=1e-3).contains(&residual), "unconverged native point: {residual}");
    }
    eprintln!(
        "{stage}: {} points in {:?}",
        points.len(),
        started.elapsed()
    );
    points
}

#[test]
fn fmr_map_native_p1_two_fields_two_bands() {
    let root = tempfile::tempdir().expect("temporary native FMR directory");
    let first = tiny_relax_problem([0.05, 0.0, 0.0], "relax-0");
    let first_plan = fullmag_plan::plan(&first).expect("first Relax plan");
    let first_bundle =
        run_native_relax(&first, &first_plan, &root.path().join("relax-0"), "relax-0");
    let (first_handoff, first_m0) = replay_portable_handoff(&first_bundle).unwrap();
    let second = tiny_relax_problem([0.08, 0.01, 0.0], "relax-1");
    let second_plan = fullmag_plan::plan(&second).expect("second Relax plan");
    let (BackendPlanIR::Fem(first_fem), BackendPlanIR::Fem(second_fem)) =
        (&first_plan.backend_plan, &second_plan.backend_plan)
    else {
        panic!("FEM plans")
    };
    fullmag_runner::validate_fem_relax_seed_compatibility(first_fem, second_fem).unwrap();
    let layout = fullmag_runner::study_magnetization_layout_for_plan(&first_plan).unwrap();
    let seeded =
        fullmag_runner::materialize_study_magnetization_input(&second_plan, &layout, &first_m0)
            .unwrap();
    let BackendPlanIR::Fem(seeded_fem) = &seeded.backend_plan else {
        unreachable!()
    };
    assert_eq!(seeded_fem.initial_magnetization, first_m0);
    let second_bundle = run_native_relax(&second, &seeded, &root.path().join("relax-1"), "relax-1");
    let (second_handoff, second_m0) = replay_portable_handoff(&second_bundle).unwrap();
    assert_ne!(
        first_m0, second_m0,
        "changing the field must change the relaxed state"
    );
    for (field_index, (base, handoff, m0)) in [
        (&first, &first_handoff, &first_m0),
        (&second, &second_handoff, &second_m0),
    ]
    .into_iter()
    .enumerate()
    {
        let mut boundary_points = Vec::new();
        for band in 0..2 {
            // 301 evenly spaced samples from 1 to 4 GHz, split without
            // duplicating the middle point between the two native runs.
            let range = if band == 0 { 0..151 } else { 151..301 };
            let frequencies: Vec<_> = range.map(|i| 1e9 + f64::from(i) * 1e7).collect();
            let stage = format!("stage:{field_index}:{band}");
            let points = run_native_response(
                base,
                handoff,
                m0,
                frequencies,
                &root.path().join(format!("rf-{field_index}-{band}")),
                &stage,
            );
            if band == 0 {
                // Starting a fresh Krylov history at index 76 must preserve
                // the response, including the first point after the split.
                let mut split = Vec::new();
                for (part, indices) in [0..76, 76..151].into_iter().enumerate() {
                    split.extend(run_native_response(
                        base,
                        handoff,
                        m0,
                        indices.map(|i| 1e9 + f64::from(i) * 1e7).collect(),
                        &root.path().join(format!("split-{field_index}-{part}")),
                        &format!("split:{field_index}:{part}"),
                    ));
                }
                assert_eq!(split.len(), points.len());
                let mut peak = 0.0_f64;
                let mut max_error = 0.0_f64;
                for (unsplit, segmented) in points.iter().zip(&split) {
                    assert_eq!(unsplit["frequency_hz"], segmented["frequency_hz"]);
                    let reference = unsplit["absorbed_power_density"].as_f64().unwrap();
                    let actual = segmented["absorbed_power_density"].as_f64().unwrap();
                    peak = peak.max(reference);
                    max_error = max_error.max((actual - reference).abs());
                }
                eprintln!("field={field_index} 151 vs 76 + 75 max error over peak {:e}", max_error / peak);
                assert!(peak > 0.0 && max_error < 2e-3 * peak);
            }
            boundary_points.push(if band == 0 {
                points.last().unwrap().clone()
            } else {
                points[0].clone()
            });
        }
        for (index, frequency) in [2.5e9, 2.51e9].into_iter().enumerate() {
            let stage = format!("single:{field_index}:{index}");
            let single = run_native_response(
                base,
                handoff,
                m0,
                vec![frequency],
                &root.path().join(format!("single-{field_index}-{index}")),
                &stage,
            );
            let swept_power = boundary_points[index]["absorbed_power_density"]
                .as_f64()
                .unwrap();
            let single_power = single[0]["absorbed_power_density"].as_f64().unwrap();
            let relative_error = (swept_power - single_power).abs() / single_power.abs().max(1e-30);
            eprintln!("field={field_index} frequency={frequency}: sweep/single power relative difference {relative_error:e}");
            assert!(
                relative_error < 2e-3,
                "sweep and single-point absorbed power differ by {relative_error:e}"
            );
        }
    }
}
