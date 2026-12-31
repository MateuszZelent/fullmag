//! Canonical script-stage data materialization shared by CLI and preview.
//! Profile binding belongs to the caller/application resolver. The injected
//! output policy configures writers only; it must not perform I/O or spawn work.
//! This producer preserves legacy stage semantics and does not create a typed
//! StudyPlan, state dependencies, host allocation, or execution readiness.

use crate::script_stage_contract::{
    ResolvedScriptStage, ResolvedScriptStageAction, ScriptAntennaAuthoringInventory,
    ScriptExecutionConfig, ScriptExecutionStageAction, StageTransitionKind, StageTransitionMetadata,
    StageTransitionReason, StateTransferOperatorKind, StudyPipelineDocument, StudyPipelineNode,
    ScriptStageProvenance, StageMagnetizationAssignments, MAGNETIZATION_ASSIGNMENTS_KEY,
    STAGE_MAGNETIZATION_ASSIGNMENTS_KEY,
};
use anyhow::{bail, Context, Result};
use fullmag_ir::{
    MaskFieldDriveIR, MaskTermSelectorIR, OutputDataFormatIR, OutputIR, OutputStorageIR,
    ProblemIR, RegionalFieldDriveIR, TableAutosaveIR,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn resolve_script_until_seconds(
    ir: &ProblemIR,
    default_until_seconds: Option<f64>,
) -> Result<f64> {
    if ir.static_field_probe().map_err(anyhow::Error::msg)?.is_some() {
        if default_until_seconds.is_some_and(|duration| duration != 0.0) {
            bail!("static_field_probe requires zero elapsed time");
        }
        return Ok(0.0);
    }
    if let Some(until_seconds) = default_until_seconds {
        return Ok(until_seconds);
    }

    match &ir.study {
        fullmag_ir::StudyIR::AntennaFieldSolve { .. } => Ok(0.0),
        fullmag_ir::StudyIR::Relaxation { dynamics, stop, .. } => {
            Ok(resolve_relaxation_until_seconds(dynamics, stop))
        }
        fullmag_ir::StudyIR::TimeEvolution { .. } => bail!(
            "no stop time provided. Define DEFAULT_UNTIL in the script for time-evolution runs"
        ),
        fullmag_ir::StudyIR::Eigenmodes { .. } => Ok(0.0),
        fullmag_ir::StudyIR::FrequencyResponse { .. }
        | fullmag_ir::StudyIR::NonlinearDispersion { .. }
        | fullmag_ir::StudyIR::FloquetStability { .. }
        | fullmag_ir::StudyIR::DispersiveNep { .. } => Ok(0.0),
        fullmag_ir::StudyIR::Hysteresis { .. }
        | fullmag_ir::StudyIR::IvSweep { .. }
        | fullmag_ir::StudyIR::BiasCurrentSweep { .. }
        | fullmag_ir::StudyIR::RfFrequencySweep { .. }
        | fullmag_ir::StudyIR::FieldOnly { .. } => Ok(0.0),
    }
}

#[doc(hidden)]
pub fn resolve_relaxation_until_seconds(
    dynamics: &Option<fullmag_ir::DynamicsIR>,
    stop: &fullmag_ir::RelaxStopIR,
) -> f64 {
    if let Some(until_seconds) = stop.max_relaxation_time_s {
        return until_seconds;
    }
    let _ = dynamics;
    f64::INFINITY
}

#[cfg(test)]
mod canonical_relaxation_time_tests {
    use super::*;

    #[test]
    fn max_steps_does_not_synthesize_a_time_budget() {
        let dynamics = Some(fullmag_ir::DynamicsIR::Llg {
            gyromagnetic_ratio: 2.211e5,
            integrator: "heun".to_string(),
            fixed_timestep: Some(1.0e-13),
            adaptive_timestep: None,
            field_refresh: None,
            mechanics: None,
        });
        let stop = fullmag_ir::RelaxStopIR {
            torque_tolerance_apm: Some(1.0e-4),
            energy_tolerance_j: None,
            max_steps: Some(10),
            max_relaxation_time_s: None,
        };

        assert_eq!(
            resolve_relaxation_until_seconds(&dynamics, &stop),
            f64::INFINITY
        );
    }

    #[test]
    fn staged_fdm_current_keeps_cell_topology_but_moving_a_terminal_does_not() {
        let mut previous = ProblemIR::bootstrap_example();
        previous.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fdm;
        previous.current_modules.push(serde_json::from_value(serde_json::json!({
            "kind": "current_transport",
            "name": "charge",
            "model": "ohmic_poisson",
            "domain": [],
            "materials": [],
            "gauge": "zero_mean",
            "solver": {
                "engine": "cg",
                "linear": {"relative_tolerance": 1e-8, "absolute_tolerance": 0.0, "max_iterations": 100},
                "operator_version": "test",
                "physical_residual_version": "test"
            },
            "boundaries": [
                {"kind": "normal_current_electrode", "id": "in", "surfaces": [],
                    "outward_current_density_Apm2": 0.0}
            ],
        })).unwrap());

        let mut next = previous.clone();
        let fullmag_ir::CurrentModuleIR::CurrentTransport { definition: Some(definition), .. } =
            &mut next.current_modules[0] else { unreachable!() };
        let fullmag_ir::ChargeBoundaryIR::NormalCurrentElectrode {
            outward_current_density_apm2, ..
        } = &mut definition.boundaries[0] else { unreachable!() };
        *outward_current_density_apm2 = -2.6e10;
        assert!(compatible_physical_state_topology(&previous, &next));

        let fullmag_ir::CurrentModuleIR::CurrentTransport { definition: Some(definition), .. } =
            &mut next.current_modules[0] else { unreachable!() };
        let fullmag_ir::ChargeBoundaryIR::NormalCurrentElectrode { id, .. } =
            &mut definition.boundaries[0] else { unreachable!() };
        *id = "a-different-terminal".into();
        assert!(!compatible_physical_state_topology(&previous, &next));
    }

    #[test]
    fn preview_stage_budget_accumulates_and_preflights_sweeps() {
        let mut budget = Some(StageExpansionBudget::new(256));
        record_stage_count(&mut budget, 255).unwrap();

        let error = preflight_sweep_expansion(budget.as_ref(), 2, 1).unwrap_err();
        assert!(error.to_string().contains("preview limit of 256 stages"));
        assert_eq!(budget.unwrap().materialized_stages, 255);
    }

    #[test]
    fn preview_sweep_count_checks_multiplication_overflow() {
        let budget = StageExpansionBudget::new(usize::MAX);

        let error = preflight_sweep_expansion_for_len(Some(&budget), usize::MAX, 2).unwrap_err();
        assert!(error.to_string().contains("stage count overflowed"));
    }

    fn pipeline_config(nodes: Vec<StudyPipelineNode>) -> ScriptExecutionConfig {
        ScriptExecutionConfig {
            ir: ProblemIR::bootstrap_example(),
            antenna_inventory: ScriptAntennaAuthoringInventory::default(),
            shared_geometry_assets: None,
            default_until_seconds: None,
            study_pipeline: Some(StudyPipelineDocument {
                version: "study_pipeline.v1".to_string(),
                nodes,
            }),
            stages: Vec::new(),
        }
    }

    fn relax_primitive(id: &str) -> StudyPipelineNode {
        StudyPipelineNode::Primitive {
            id: id.to_string(),
            label: id.to_string(),
            enabled: true,
            notes: None,
            source: None,
            stage_kind: "relax".to_string(),
            payload: BTreeMap::new(),
        }
    }

    fn solve_declaration(id: &str) -> fullmag_ir::AntennaFieldSolveStageIR {
        fullmag_ir::AntennaFieldSolveStageIR {
            id: id.into(),
            source_object_id: "conductor".into(),
            current_transport_id: "current".into(),
            port_mode_ids: vec!["port".into()],
            conservative_current_view_ref: None,
            retained_current_source: None,
            retained_source_preparation: None,
            model: fullmag_ir::AntennaFieldModelIR::QuasistaticConductionBiotSavart3d,
            oersted_realization: fullmag_ir::AntennaOerstedRealizationIR::DirectTetraQuadrature,
            surface_field_policy: None,
            conductor_mesh_policy: "default".into(),
            field_sampling_domain: fullmag_ir::FieldTargetIR::Global {},
            target_refs: Vec::new(),
            solver_policy: "default".into(),
            outputs: Vec::new(),
        }
    }

    #[test]
    fn solve_action_selects_only_one_inventory_definition_and_rejects_conflict() {
        let selected = solve_declaration("selected");
        let inventory = ScriptAntennaAuthoringInventory {
            antenna_field_solve_stages: vec![selected.clone(), solve_declaration("inactive")],
            ..Default::default()
        };
        let mut problem = ProblemIR::bootstrap_example();
        select_antenna_solve_definition(&mut problem, &inventory, "selected").unwrap();
        assert_eq!(problem.antenna_field_solve_stages, vec![selected]);
        select_antenna_solve_definition(&mut problem, &inventory, "selected").unwrap();
        assert_eq!(problem.antenna_field_solve_stages.len(), 1);
        problem.antenna_field_solve_stages[0].solver_policy = "conflict".into();
        let before = problem.clone();
        assert!(select_antenna_solve_definition(&mut problem, &inventory, "selected").is_err());
        assert_eq!(serde_json::to_value(problem).unwrap(), serde_json::to_value(before).unwrap());
    }

    #[test]
    fn unsuccessful_solve_planning_does_not_activate_inventory_definition() {
        let mut problem = ProblemIR::bootstrap_example();
        let inventory = ScriptAntennaAuthoringInventory {
            antenna_field_solve_stages: vec![solve_declaration("solve")],
            ..Default::default()
        };
        let before = serde_json::to_value(&problem).unwrap();
        let payload = BTreeMap::from([
            ("stage_id".into(), serde_json::json!("solve")),
            ("port_mode_id".into(), serde_json::json!("port")),
        ]);
        assert!(materialize_pipeline_antenna_field_solve(&mut problem, &payload, &inventory).is_err());
        assert_eq!(serde_json::to_value(problem).unwrap(), before);
    }

    #[test]
    fn antenna_port_reference_has_one_rule_for_flat_and_pipeline_stages() {
        assert_eq!(select_antenna_port_reference(Some("port"), &[]).unwrap(), "port");
        assert_eq!(select_antenna_port_reference(None, &["port".into()]).unwrap(), "port");
        for (singular, plural) in [
            (None, vec![]),
            (Some(""), vec![]),
            (None, vec![" ".into()]),
            (Some("port"), vec!["port".into()]),
            (Some("port"), vec!["other".into()]),
            (None, vec!["port".into(), "other".into()]),
        ] {
            assert!(select_antenna_port_reference(singular, &plural).is_err());
        }
    }

    #[test]
    fn pipeline_rejects_ambiguous_or_malformed_ports_before_state_mutation() {
        for plural in [serde_json::json!(["port"]), serde_json::json!(null), serde_json::json!([3])] {
            let mut problem = ProblemIR::bootstrap_example();
            let before = serde_json::to_value(&problem).unwrap();
            let payload = BTreeMap::from([
                ("stage_id".into(), serde_json::json!("solve")),
                ("port_mode_id".into(), serde_json::json!("port")),
                ("port_mode_ids".into(), plural),
            ]);
            assert!(materialize_pipeline_antenna_field_solve(
                &mut problem, &payload, &ScriptAntennaAuthoringInventory::default()
            ).is_err());
            assert_eq!(serde_json::to_value(&problem).unwrap(), before);
        }
    }

    #[test]
    fn disabled_solve_group_does_not_activate_inventory_and_duplicate_owner_fails() {
        let mut config = pipeline_config(vec![StudyPipelineNode::Group {
            id: "disabled".into(), label: "disabled".into(), enabled: false,
            notes: None, source: None, collapsed: false,
            children: vec![StudyPipelineNode::Primitive {
                id: "solve-node".into(), label: "solve".into(), enabled: true,
                notes: None, source: None, stage_kind: "antenna_field_solve".into(),
                payload: BTreeMap::from([("stage_id".into(), serde_json::json!("solve")), ("port_mode_id".into(), serde_json::json!("port"))]),
            }],
        }, StudyPipelineNode::Primitive {
            id: "disabled-leaf".into(), label: "disabled solve".into(), enabled: false,
            notes: None, source: None, stage_kind: "antenna_field_solve".into(),
            payload: BTreeMap::from([("stage_id".into(), serde_json::json!("solve")), ("port_mode_id".into(), serde_json::json!("port"))]),
        }, relax_primitive("relax")]);
        config.antenna_inventory.antenna_field_solve_stages.push(solve_declaration("solve"));
        let stages = materialize_script_stages_with_output_policy(config.clone(), fullmag_ir::configure_project_autosave_policy).unwrap();
        assert_eq!(stages.len(), 1);
        assert!(stages[0].ir.antenna_field_solve_stages.is_empty());
        config.antenna_inventory.antenna_field_solve_stages.push(solve_declaration("solve"));
        assert!(materialize_script_stages_with_output_policy(config, fullmag_ir::configure_project_autosave_policy).unwrap_err().to_string().contains("duplicate antenna_field_solve_stages declaration id"));
    }

    #[test]
    fn primitive_execution_intent_applies_before_materialization() {
        let inventory = ScriptAntennaAuthoringInventory::default();
        let mut problem = ProblemIR::bootstrap_example();
        let flags = BTreeMap::from([
            ("interactive_session_requested".into(), serde_json::json!(false)),
            ("wait_for_solve".into(), serde_json::json!(true)),
        ]);
        let stage = materialize_pipeline_primitive(&mut problem, &inventory, "run", None, &flags, Some(1e-12))
            .unwrap().unwrap();
        assert_eq!(stage.ir.problem_meta.runtime_metadata["interactive_session_requested"], false);
        assert_eq!(stage.ir.problem_meta.runtime_metadata["wait_for_solve"], true);
        let action = BTreeMap::from([
            ("interactive_session_requested".into(), serde_json::json!(true)),
            ("wait_for_solve".into(), serde_json::json!(false)),
            ("current_density".into(), serde_json::json!(2.0)),
        ]);
        assert!(materialize_pipeline_primitive(&mut problem, &inventory, "set_current", None, &action, None).unwrap().is_none());
        assert_eq!(problem.problem_meta.runtime_metadata["interactive_session_requested"], true);
        assert_eq!(problem.problem_meta.runtime_metadata["wait_for_solve"], false);
        let inherited = materialize_pipeline_primitive(&mut problem, &inventory, "run", None, &BTreeMap::new(), Some(2e-12))
            .unwrap().unwrap();
        assert_eq!(inherited.ir.problem_meta.runtime_metadata["interactive_session_requested"], true);
        assert_eq!(inherited.ir.problem_meta.runtime_metadata["wait_for_solve"], false);
    }

    #[test]
    fn primitive_execution_intent_failure_restores_previous_metadata() {
        for initial in [None, Some(serde_json::json!("legacy raw value")), Some(serde_json::json!(true))] {
            for (kind, extra_key, extra_value) in [
                ("unknown_stage", "until_seconds", serde_json::json!(1e-12)),
                ("run", "unknown_payload_key", serde_json::json!(1)),
                ("run", "wait_for_solve", serde_json::json!(null)),
                ("antenna_field_solve", "stage_id", serde_json::json!("missing")),
            ] {
                let mut problem = ProblemIR::bootstrap_example();
                problem.problem_meta.runtime_metadata.remove("wait_for_solve");
                problem.problem_meta.runtime_metadata.remove("interactive_session_requested");
                if let Some(value) = &initial {
                    problem.problem_meta.runtime_metadata.insert("interactive_session_requested".into(), value.clone());
                }
                let before = problem.problem_meta.runtime_metadata.clone();
                let mut payload = BTreeMap::from([
                    ("interactive_session_requested".into(), serde_json::json!(false)),
                    ("wait_for_solve".into(), serde_json::json!(true)),
                ]);
                payload.insert(extra_key.into(), extra_value);
                assert!(materialize_pipeline_primitive(&mut problem, &ScriptAntennaAuthoringInventory::default(),
                    kind, None, &payload, Some(1e-12)).is_err(), "{kind}");
                assert_eq!(problem.problem_meta.runtime_metadata, before, "{kind}");
            }
        }
    }

    #[test]
    fn disabled_primitive_does_not_change_execution_intent() {
        let mut disabled = relax_primitive("disabled");
        let StudyPipelineNode::Primitive { enabled, payload, .. } = &mut disabled else { unreachable!() };
        *enabled = false;
        payload.insert("interactive_session_requested".into(), serde_json::json!(true));
        payload.insert("wait_for_solve".into(), serde_json::json!(true));
        let mut config = pipeline_config(vec![StudyPipelineNode::Group {
            id: "group".into(), label: "group".into(), enabled: true, notes: None, source: None,
            collapsed: false, children: vec![disabled, relax_primitive("enabled")],
        }]);
        config.ir.problem_meta.runtime_metadata.insert("interactive_session_requested".into(), serde_json::json!(false));
        config.ir.problem_meta.runtime_metadata.insert("wait_for_solve".into(), serde_json::json!(false));
        let stages = materialize_script_stages_with_output_policy(config, fullmag_ir::configure_project_autosave_policy).unwrap();
        assert_eq!(stages.len(), 1);
        assert_eq!(stages[0].ir.problem_meta.runtime_metadata["interactive_session_requested"], false);
        assert_eq!(stages[0].ir.problem_meta.runtime_metadata["wait_for_solve"], false);
    }

    #[test]
    fn preview_budget_counts_stages_across_nested_enabled_groups() {
        let nodes = vec![StudyPipelineNode::Group {
            id: "outer".to_string(),
            label: "outer".to_string(),
            enabled: true,
            notes: None,
            source: None,
            collapsed: false,
            children: vec![
                relax_primitive("first"),
                StudyPipelineNode::Group {
                    id: "inner".to_string(),
                    label: "inner".to_string(),
                    enabled: true,
                    notes: None,
                    source: None,
                    collapsed: false,
                    children: vec![relax_primitive("second")],
                },
            ],
        }];
        let stages = materialize_script_stages_with_output_policy_bounded(
            pipeline_config(nodes.clone()),
            fullmag_ir::configure_project_autosave_policy,
            2,
        )
        .unwrap();
        assert_eq!(stages.len(), 2);
        let first = stages[0].provenance.as_ref().unwrap();
        let second = stages[1].provenance.as_ref().unwrap();
        assert_eq!(first.authored_step_id, "first");
        assert_eq!(first.expansion_index, 0);
        assert_eq!(first.ancestor_group_ids, vec!["outer"]);
        assert_eq!(second.authored_step_id, "second");
        assert_eq!(second.ancestor_group_ids, vec!["outer", "inner"]);

        let error = materialize_script_stages_with_output_policy_bounded(
            pipeline_config(nodes),
            fullmag_ir::configure_project_autosave_policy,
            1,
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("preview limit of 1 stages"));
    }

    #[test]
    fn disabled_group_does_not_consume_preview_stage_budget() {
        let nodes = vec![
            StudyPipelineNode::Group {
                id: "disabled".to_string(),
                label: "disabled".to_string(),
                enabled: false,
                notes: None,
                source: None,
                collapsed: false,
                children: vec![StudyPipelineNode::Macro {
                    id: "unsupported".to_string(),
                    label: "unsupported".to_string(),
                    enabled: true,
                    notes: None,
                    source: None,
                    macro_kind: "unsupported".to_string(),
                    config: BTreeMap::new(),
                }],
            },
            relax_primitive("enabled"),
        ];
        let stages = materialize_script_stages_with_output_policy_bounded(
            pipeline_config(nodes),
            fullmag_ir::configure_project_autosave_policy,
            1,
        )
        .unwrap();
        assert_eq!(stages.len(), 1);
        assert_eq!(stages[0].provenance.as_ref().unwrap().authored_step_id, "enabled");
        assert!(stages[0].provenance.as_ref().unwrap().ancestor_group_ids.is_empty());
    }

    #[test]
    fn macro_captures_distinct_expansions_and_authored_source() {
        let config = pipeline_config(vec![StudyPipelineNode::Macro {
            id: "macro".into(),
            label: "Relax then Run".into(),
            enabled: true,
            notes: Some("Authored note".into()),
            source: Some("script.py:12".into()),
            macro_kind: "relax_run".into(),
            config: BTreeMap::from([("run_until_seconds".into(), serde_json::json!(1e-12))]),
        }]);
        let stages = materialize_script_stages_with_output_policy_bounded(
            config, fullmag_ir::configure_project_autosave_policy, 2,
        ).unwrap();
        assert_eq!(stages.len(), 2);
        for (index, stage) in stages.iter().enumerate() {
            let source = stage.provenance.as_ref().unwrap();
            assert_eq!(source.authored_step_id, "macro");
            assert_eq!(source.expansion_index, index);
            assert_eq!(source.label, "Relax then Run");
            assert_eq!(source.notes.as_deref(), Some("Authored note"));
            assert_eq!(source.source.as_deref(), Some("script.py:12"));
            assert!(source.ancestor_group_ids.is_empty());
            assert_eq!(stage.ir.problem_meta.runtime_metadata["active_stage_id"], "macro");
        }
    }

    #[test]
    fn group_provenance_does_not_leak_into_siblings() {
        let inner = StudyPipelineNode::Group {
            id: "inner".into(), label: "inner".into(), enabled: true,
            notes: None, source: None, collapsed: false,
            children: vec![relax_primitive("nested")],
        };
        let outer = StudyPipelineNode::Group {
            id: "outer".into(), label: "outer".into(), enabled: true,
            notes: None, source: None, collapsed: false,
            children: vec![inner, relax_primitive("outer-sibling")],
        };
        let stages = materialize_script_stages_with_output_policy_bounded(
            pipeline_config(vec![outer, relax_primitive("root-sibling")]),
            fullmag_ir::configure_project_autosave_policy, 3,
        ).unwrap();
        assert_eq!(stages.len(), 3);
        assert_eq!(stages[0].provenance.as_ref().unwrap().ancestor_group_ids, vec!["outer", "inner"]);
        assert_eq!(stages[1].provenance.as_ref().unwrap().ancestor_group_ids, vec!["outer"]);
        assert!(stages[2].provenance.as_ref().unwrap().ancestor_group_ids.is_empty());
    }

    #[test]
    fn pipeline_rejects_ambiguous_authored_ids_before_expansion() {
        let group = |id: &str, enabled, children| StudyPipelineNode::Group {
            id: id.into(), label: id.into(), enabled,
            notes: None, source: None, collapsed: false, children,
        };
        for nodes in [
            vec![relax_primitive("same"), relax_primitive("same")],
            vec![group("same", true, vec![relax_primitive("same")])],
            vec![
                group("left", true, vec![relax_primitive("same")]),
                group("right", true, vec![relax_primitive("same")]),
            ],
            vec![
                group("disabled", false, vec![relax_primitive("same")]),
                relax_primitive("same"),
            ],
        ] {
            let error = materialize_script_stages_with_output_policy_bounded(
                pipeline_config(nodes), fullmag_ir::configure_project_autosave_policy, 3,
            ).unwrap_err();
            assert!(error.to_string().contains("duplicate study pipeline node id 'same'"));
        }
        let error = materialize_script_stages_with_output_policy_bounded(
            pipeline_config(vec![group("disabled", false, vec![relax_primitive(" ")])]),
            fullmag_ir::configure_project_autosave_policy, 1,
        ).unwrap_err();
        assert!(error.to_string().contains("study pipeline node ids must not be empty"));
    }
}

#[cfg(test)]
mod antenna_stage_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn antenna_source_spectrum_pipeline_materializes_as_synthetic_stage() {
        let mut problem = ProblemIR::bootstrap_example();
        let payload = BTreeMap::from([("request".to_string(), json!({
            "id": "source_k",
            "solution_ref": {"kind": "stage_output", "stage_id": "solve_1", "output_id": "basis"},
            "target": {"kind": "global"},
            "transform": "spatial_fft",
            "sampling_plane": {
                "origin_m": [0.0, 0.0, 0.0],
                "axis_u": [1.0, 0.0, 0.0],
                "axis_v": [0.0, 1.0, 0.0],
                "extent_u_m": 1.0,
                "extent_v_m": 1.0,
                "sample_count_u": 4,
                "sample_count_v": 4,
                "interpolation": "fem_element",
                "outside_policy": "zero"
            },
            "window": "rectangular",
            "normalization": "unitary_discrete",
            "component": "x",
            "output_id": "spectrum"
        }))]);
        let inventory = ScriptAntennaAuthoringInventory::default();
        let stage = materialize_pipeline_antenna_source_spectrum(&mut problem, &payload, &inventory).unwrap();
        assert!(matches!(stage.action, Some(ResolvedScriptStageAction::AntennaSourceSpectrum { ref request_id }) if request_id == "source_k"));
        assert_eq!(stage.ir.antenna_spectrum_requests.len(), 1);
        assert_eq!(problem.antenna_spectrum_requests.len(), 1);
        materialize_pipeline_antenna_source_spectrum(&mut problem, &payload, &inventory).unwrap();
        assert_eq!(problem.antenna_spectrum_requests.len(), 1);
        let mut conflict = payload.clone();
        conflict.get_mut("request").unwrap()["output_id"] = json!("other");
        assert!(materialize_pipeline_antenna_source_spectrum(&mut problem, &conflict, &inventory)
            .unwrap_err()
            .to_string()
            .contains("conflicting antenna source-spectrum request id"));
        let mut declared = problem.antenna_spectrum_requests[0].clone();
        declared.component = "y".into();
        let inventory = ScriptAntennaAuthoringInventory {
            antenna_spectrum_requests: vec![declared],
            ..Default::default()
        };
        let before = serde_json::to_value(&problem).unwrap();
        assert!(materialize_pipeline_antenna_source_spectrum(&mut problem, &payload, &inventory)
            .unwrap_err().to_string().contains("conflicting antenna source-spectrum request declaration"));
        assert_eq!(serde_json::to_value(problem).unwrap(), before);
    }

    #[test]
    fn solved_antenna_drive_action_preserves_matching_base_model_without_duplicates() {
        let mut problem = ProblemIR::bootstrap_example();
        let projection: fullmag_ir::AntennaTargetProjectionRefIR = serde_json::from_value(json!({
            "id": "projection_1",
            "solution": {"kind": "stage_output", "stage_id": "solve_1", "output_id": "basis"},
            "target": {"kind": "global"},
            "output_id": "projected"
        })).unwrap();
        let drive: fullmag_ir::SolvedAntennaDriveIR = serde_json::from_value(json!({
            "id": "drive_1",
            "name": "Drive 1",
            "projection_ref": "projection_1",
            "port_mode_id": "port_1",
            "peak_current_a": 1.0,
            "waveform": {"kind": "constant"},
            "time_origin": "absolute",
            "activation": {"kind": "all_time_evolution"}
        })).unwrap();
        register_solved_antenna_drive(&mut problem, &projection, &drive).unwrap();
        register_solved_antenna_drive(&mut problem, &projection, &drive).unwrap();
        assert_eq!(problem.antenna_target_projections.len(), 1);
        assert_eq!(problem.solved_antenna_drives.len(), 1);
        let mut conflicting = drive.clone();
        conflicting.peak_current_a = 2.0;
        let inventory = ScriptAntennaAuthoringInventory {
            antenna_target_projections: vec![projection.clone()],
            solved_antenna_drives: vec![conflicting.clone()],
            ..Default::default()
        };
        assert!(check_solved_antenna_drive_declarations(&inventory, &projection, &drive)
            .unwrap_err().to_string().contains("conflicting antenna drive declaration"));
        assert!(register_solved_antenna_drive(&mut problem, &projection, &conflicting)
            .unwrap_err().to_string().contains("conflicting solved antenna drive id"));
    }
}

pub type StageOutputPolicy =
    fn(&mut ProblemIR, OutputDataFormatIR, f64) -> std::result::Result<(), String>;

pub fn materialize_script_stages_with_output_policy(
    config: ScriptExecutionConfig,
    output_policy: StageOutputPolicy,
) -> Result<Vec<ResolvedScriptStage>> {
    materialize_script_stages_with_stage_limit(config, output_policy, None)
}

pub fn materialize_script_stages_with_output_policy_bounded(
    config: ScriptExecutionConfig,
    output_policy: StageOutputPolicy,
    max_stages: usize,
) -> Result<Vec<ResolvedScriptStage>> {
    materialize_script_stages_with_stage_limit(config, output_policy, Some(max_stages))
}

#[derive(Debug, Clone, Copy)]
struct StageExpansionBudget {
    max_stages: usize,
    materialized_stages: usize,
}

impl StageExpansionBudget {
    fn new(max_stages: usize) -> Self {
        Self {
            max_stages,
            materialized_stages: 0,
        }
    }

    fn ensure_capacity(&self, additional: usize) -> Result<()> {
        let required = self
            .materialized_stages
            .checked_add(additional)
            .context("script stage expansion count overflowed")?;
        if required > self.max_stages {
            bail!(
                "script stage materialization exceeds the preview limit of {} stages",
                self.max_stages
            );
        }
        Ok(())
    }

    fn record(&mut self, count: usize) -> Result<()> {
        self.ensure_capacity(count)?;
        self.materialized_stages += count;
        Ok(())
    }
}

fn preflight_sweep_expansion(
    budget: Option<&StageExpansionBudget>,
    point_count: u64,
    stages_per_point: usize,
) -> Result<Option<usize>> {
    let Some(budget) = budget else {
        return Ok(None);
    };
    let point_count = usize::try_from(point_count)
        .context("script sweep point count does not fit in memory address space")?;
    preflight_sweep_expansion_for_len(Some(budget), point_count, stages_per_point)
}

fn preflight_sweep_expansion_for_len(
    budget: Option<&StageExpansionBudget>,
    point_count: usize,
    stages_per_point: usize,
) -> Result<Option<usize>> {
    let Some(budget) = budget else {
        return Ok(None);
    };
    let required = point_count
        .checked_mul(stages_per_point)
        .context("script sweep stage count overflowed")?;
    budget.ensure_capacity(required)?;
    Ok(Some(required))
}

fn ensure_stage_capacity(budget: Option<&StageExpansionBudget>, additional: usize) -> Result<()> {
    if let Some(budget) = budget {
        budget.ensure_capacity(additional)?;
    }
    Ok(())
}

fn record_stage_count(budget: &mut Option<StageExpansionBudget>, count: usize) -> Result<()> {
    if let Some(budget) = budget {
        budget.record(count)?;
    }
    Ok(())
}

fn materialize_script_stages_with_stage_limit(
    config: ScriptExecutionConfig,
    output_policy: StageOutputPolicy,
    max_stages: Option<usize>,
) -> Result<Vec<ResolvedScriptStage>> {
    let mut expansion_budget = max_stages.map(StageExpansionBudget::new);
    let ScriptExecutionConfig {
        mut ir,
        antenna_inventory,
        shared_geometry_assets,
        default_until_seconds,
        study_pipeline,
        stages,
    } = config;
    antenna_inventory.validate().map_err(anyhow::Error::msg)?;

    ensure_stage_capacity(expansion_budget.as_ref(), stages.len())?;
    if stages.is_empty() {
        ensure_stage_capacity(expansion_budget.as_ref(), 1)?;
    }

    if ir.geometry_assets.is_none() {
        ir.geometry_assets = shared_geometry_assets.clone();
    }

    let output_storage = ir
        .problem_meta
        .runtime_metadata
        .get("output_storage")
        .cloned()
        .map(|value| {
            serde_json::from_value::<OutputStorageIR>(value)
                .context("invalid output_storage metadata")
        })
        .transpose()?;
    if let Some(document) = study_pipeline.as_ref() {
        validate_texture_monitor_pipeline_targets(&document.nodes, &ir)?;
        for stage in &stages {
            validate_texture_monitor_pipeline_targets(&document.nodes, &stage.ir)?;
        }
    }
    if stages.is_empty() {
        if let Some(document) = study_pipeline {
            let mut materialized = materialize_study_pipeline(
                &document,
                &ir,
                &antenna_inventory,
                default_until_seconds,
                &mut expansion_budget,
            )?;
            validate_floquet_orbit_sources(&materialized, Some(&document))?;
            for stage in &mut materialized {
                configure_stage_output_storage(stage, output_storage.as_ref(), output_policy)?;
            }
            // An authored empty/all-disabled pipeline must not start a legacy solver.
            validate_antenna_equilibrium_dependencies(&materialized)?;
            return Ok(annotate_stage_transitions(materialized));
        }
        ensure_stage_capacity(expansion_budget.as_ref(), 1)?;
        let entrypoint_kind = ir.problem_meta.entrypoint_kind.clone();
        let entrypoint_kind = if entrypoint_kind.is_empty() {
            "direct_script".to_string()
        } else {
            entrypoint_kind
        };
        let until_seconds = if entrypoint_kind == "flat_workspace" {
            0.0
        } else {
            resolve_script_until_seconds(&ir, default_until_seconds)?
        };
        let mut stage = ResolvedScriptStage::solver(ir, until_seconds, entrypoint_kind);
        configure_stage_output_storage(&mut stage, output_storage.as_ref(), output_policy)?;
        resolve_stage_auto_sampling(&mut stage)?;
        let materialized = vec![stage];
        validate_floquet_orbit_sources(&materialized, None)?;
        return Ok(materialized);
    }

    let mut assignments_by_stage = study_pipeline.as_ref()
        .map(StudyPipelineDocument::magnetization_assignments_by_stage)
        .transpose()?.unwrap_or_default();
    let mut materialized = Vec::with_capacity(stages.len());
    let mut device_override: Option<String> = None;
    for mut stage in stages {
        if stage.ir.geometry_assets.is_none() {
            stage.ir.geometry_assets = shared_geometry_assets.clone();
        }
        if let Some(device) = device_override.as_deref() {
            set_runtime_selection_device(&mut stage.ir, device);
        }
        let mut static_probe_full_reset = None;
        if let Some(id) = stage.ir.problem_meta.runtime_metadata.get("active_stage_id")
            .and_then(Value::as_str).map(str::to_owned)
        {
            if let Some(assignments) = assignments_by_stage.remove(&id) {
                if stage.action.is_some() && !assignments.local().is_empty() {
                    bail!("authored stage '{id}' has no physical snapshot for its magnetization");
                }
                // Captured snapshots already include the independent DSL setters.
                for assignment in assignments.local() {
                    assignment.apply(&mut stage.ir).with_context(|| {
                        format!("invalid authored magnetization assignment for stage '{id}'")
                    })?;
                }
                static_probe_full_reset = assignments.static_probe_full_reset(&stage.ir)?;
            }
        }
        normalize_stage_sampling(&mut stage.ir);
        if let Some(action) = stage.action {
            if let ScriptExecutionStageAction::ChangeDevice { device } = &action {
                set_runtime_selection_device(&mut stage.ir, device);
                device_override = Some(device.clone());
            }
            materialized.push(resolve_explicit_stage_action(
                stage.ir,
                stage.entrypoint_kind,
                action,
                &antenna_inventory,
            )?);
        } else {
            let until_seconds =
                resolve_script_until_seconds(&stage.ir, stage.default_until_seconds)?;
            let mut resolved =
                ResolvedScriptStage::solver(stage.ir, until_seconds, stage.entrypoint_kind);
            resolved.static_probe_full_reset = static_probe_full_reset;
            configure_stage_output_storage(&mut resolved, output_storage.as_ref(), output_policy)?;
            resolve_stage_auto_sampling(&mut resolved)?;
            materialized.push(resolved);
        }
    }
    if let Some((id, _)) = assignments_by_stage.iter().find(|(_, value)| !value.local().is_empty()) {
        bail!("authored stage '{id}' has no physical snapshot for its magnetization");
    }
    validate_antenna_equilibrium_dependencies(&materialized)?;
    validate_floquet_orbit_sources(&materialized, study_pipeline.as_ref())?;
    Ok(annotate_stage_transitions(materialized))
}

/// Keep the declared order when present. For an omitted order, retain the
/// standalone default whenever it covers the source and fits its saved grid.
pub(crate) fn resolve_default_hill_band(
    stability: &mut fullmag_ir::FloquetStabilityParametersIR,
    payload: &BTreeMap<String, Value>,
    source: Option<&fullmag_ir::NonlinearOrbitParametersIR>,
) {
    if !payload.contains_key("hill_harmonics") {
        if let Some(orbit) = source {
            stability.hill_harmonics = stability
                .hill_harmonics
                .max(orbit.harmonics)
                .min(orbit.output_phase_count.saturating_sub(1) / 2);
        }
    }
}

fn validate_floquet_orbit_sources(
    stages: &[ResolvedScriptStage],
    pipeline: Option<&StudyPipelineDocument>,
) -> Result<()> {
    if !stages
        .iter()
        .any(|stage| matches!(&stage.ir.study, fullmag_ir::StudyIR::FloquetStability { .. }))
    {
        return Ok(());
    }
    if let Some(pipeline) = pipeline {
        validate_pipeline_node_ids(&pipeline.nodes, &mut BTreeSet::new())?;
    }

    let mut ids = BTreeMap::<String, Vec<usize>>::new();
    let mut stage_ids = Vec::with_capacity(stages.len());
    for (index, stage) in stages.iter().enumerate() {
        let snapshot_id = stage
            .ir
            .problem_meta
            .runtime_metadata
            .get("active_stage_id")
            .map(|value| {
                value
                    .as_str()
                    .context("active_stage_id snapshot must be a string")
            })
            .transpose()?
            .filter(|value| !value.trim().is_empty());
        if snapshot_id.is_some_and(|id| id != id.trim()) {
            bail!("active_stage_id snapshot must not contain surrounding whitespace");
        }
        let provenance_id = stage
            .provenance
            .as_ref()
            .map(|provenance| provenance.authored_step_id.as_str())
            .filter(|value| !value.trim().is_empty());
        if provenance_id.is_some_and(|id| id != id.trim()) {
            bail!("script stage provenance ID must not contain surrounding whitespace");
        }
        if stage.provenance.is_some() && provenance_id.is_none() {
            bail!("script stage provenance contains an empty authored ID");
        }
        if let (Some(provenance), Some(snapshot)) = (provenance_id, snapshot_id) {
            if provenance != snapshot {
                bail!("script stage active_stage_id snapshot differs from its authored provenance");
            }
        }
        let id = provenance_id.or(snapshot_id).map(str::to_owned);
        if let Some(id) = id.as_ref() {
            ids.entry(id.clone()).or_default().push(index);
        }
        stage_ids.push(id);
    }

    for (consumer_index, consumer) in stages.iter().enumerate() {
        let fullmag_ir::StudyIR::FloquetStability { stability, .. } = &consumer.ir.study else {
            continue;
        };
        let consumer_id = stage_ids[consumer_index].as_deref().with_context(|| {
            "floquet_stability requires a trusted active_stage_id snapshot when authored provenance is absent"
        })?;
        if ids.get(consumer_id).is_none_or(|matches| matches.len() != 1) {
            bail!("duplicate authored Floquet stage ID '{consumer_id}' in the ordered stage list");
        }
        if let Some(pipeline) = pipeline {
            let (enabled, kind) = authored_pipeline_stage_kind(&pipeline.nodes, &stability.orbit_stage_id)
                .with_context(|| format!("floquet orbit source '{}' is missing from the authored pipeline", stability.orbit_stage_id))?;
            if !enabled {
                bail!("floquet orbit source '{}' is disabled in the authored pipeline", stability.orbit_stage_id);
            }
            if kind != Some("nonlinear_dispersion") {
                bail!("floquet orbit source '{}' does not identify an authored nonlinear_dispersion primitive", stability.orbit_stage_id);
            }
            let (consumer_enabled, consumer_kind) = authored_pipeline_stage_kind(&pipeline.nodes, consumer_id)
                .with_context(|| format!("floquet stage '{consumer_id}' is missing from the authored pipeline"))?;
            if !consumer_enabled || consumer_kind != Some("floquet_stability") {
                bail!("floquet active_stage_id '{consumer_id}' disagrees with its enabled authored pipeline node");
            }
        }

        let source_matches = ids.get(&stability.orbit_stage_id).with_context(|| {
            format!(
                "floquet_stability stage '{consumer_id}' references missing or disabled authored source stage '{}' in this run",
                stability.orbit_stage_id
            )
        })?;
        if source_matches.len() != 1 {
            bail!("floquet orbit source '{}' has duplicate authored stage IDs in this run", stability.orbit_stage_id);
        }
        let source_index = source_matches[0];
        if source_index >= consumer_index {
            bail!("floquet_stability stage '{consumer_id}' references forward source stage '{}'", stability.orbit_stage_id);
        }
        use fullmag_ir::{NonlinearOrbitMethodIR, NonlinearOrbitRegimeIR, StudyIR};
        let StudyIR::NonlinearDispersion { orbit, .. } = &stages[source_index].ir.study else {
            bail!(
                "floquet orbit source '{}' must be an earlier nonlinear_dispersion stage",
                stability.orbit_stage_id
            );
        };
        let expected_method = stability.orbit_method.unwrap_or(NonlinearOrbitMethodIR::HbmS2);
        let supported = matches!(
            (orbit.method, orbit.regime),
            (
                NonlinearOrbitMethodIR::HbmS2,
                NonlinearOrbitRegimeIR::ConservativeNnm
                    | NonlinearOrbitRegimeIR::DrivenFrc
                    | NonlinearOrbitRegimeIR::AutoOscillator
            ) | (NonlinearOrbitMethodIR::TwBlochS2, NonlinearOrbitRegimeIR::ConservativeNnm)
        );
        if orbit.method != expected_method || !supported {
            bail!(
                "floquet orbit source '{}' must match the declared method and be a conservative HBM S2 or TW Bloch S2 orbit, a driven HBM S2 orbit, or an auto_oscillator HBM S2 orbit",
                stability.orbit_stage_id
            );
        }
        stability.validate().map_err(|errors| anyhow::anyhow!("{}", errors.join("; ")))?;
        if stability.hill_harmonics < orbit.harmonics {
            bail!("Floquet hill_harmonics must cover the source orbit harmonics");
        }
        if !(2 * stability.hill_harmonics + 1..=128).contains(&orbit.output_phase_count) {
            bail!("Floquet source output_phase_count must be between 2*hill_harmonics+1 and 128");
        }
        match orbit.method {
            NonlinearOrbitMethodIR::HbmS2 => {
                if orbit.regime == NonlinearOrbitRegimeIR::ConservativeNnm
                    && stability.modulation_q_grid.as_slice() != [[0.0; 3]]
                {
                    bail!("conservative HBM Floquet requires a single Q=0 sector");
                }
                if orbit.regime == NonlinearOrbitRegimeIR::AutoOscillator
                    && stability.modulation_q_grid.as_slice() != [[0.0; 3]]
                {
                    bail!("auto_oscillator Floquet requires exactly one Q=0 sector");
                }
            }
            NonlinearOrbitMethodIR::TwBlochS2 => {
                let waveguide = orbit.waveguide.as_ref()
                    .context("TW Floquet source requires a waveguide")?;
                let frame = fullmag_ir::validate_waveguide_frame(waveguide.frame)
                    .map_err(|err| anyhow::anyhow!("invalid TW Floquet frame: {err}"))?;
                let carrier = frame.project_global_k(waveguide.k_vector_rad_per_m)
                    .map_err(|err| anyhow::anyhow!("TW Floquet carrier must be axial: {err}"))?;
                if carrier.signed_k_rad_per_m() == 0.0 {
                    bail!("TW Floquet requires a nonzero carrier wave number k0");
                }
                for (index, q) in stability.modulation_q_grid.iter().enumerate() {
                    frame.project_global_k(*q).map_err(|err| {
                        anyhow::anyhow!("TW Floquet modulation_q_grid[{index}] must be axial: {err}")
                    })?;
                }
            }
        }
        if orbit.regime == NonlinearOrbitRegimeIR::AutoOscillator {
            let auto_oscillator = orbit.auto_oscillator.as_deref().with_context(|| {
                format!(
                    "auto_oscillator Floquet source '{}' is missing its validated source parameters",
                    stability.orbit_stage_id
                )
            })?;
            let point_count = auto_oscillator
                .continuation
                .as_ref()
                .map_or(Some(1), |policy| u64::from(policy.max_steps).checked_add(2))
                .context("auto_oscillator Floquet source point count overflows")?;
            stability
                .arc_step_selector
                .validate_for_point_count(point_count)
                .map_err(anyhow::Error::msg)?;
        }
    }
    Ok(())
}

fn authored_pipeline_stage_kind<'a>(
    nodes: &'a [StudyPipelineNode],
    id: &str,
) -> Option<(bool, Option<&'a str>)> {
    fn find<'a>(
        nodes: &'a [StudyPipelineNode],
        id: &str,
        ancestors_enabled: bool,
    ) -> Option<(bool, Option<&'a str>)> {
        for node in nodes {
            match node {
                StudyPipelineNode::Primitive {
                    id: node_id,
                    enabled,
                    stage_kind,
                    ..
                } if node_id == id => return Some((ancestors_enabled && *enabled, Some(stage_kind.as_str()))),
                StudyPipelineNode::Macro {
                    id: node_id,
                    enabled,
                    ..
                } if node_id == id => return Some((ancestors_enabled && *enabled, None)),
                StudyPipelineNode::Group {
                    id: node_id,
                    enabled,
                    children,
                    ..
                } => {
                    if node_id == id {
                        return Some((ancestors_enabled && *enabled, None));
                    }
                    if let Some(found) = find(children, id, ancestors_enabled && *enabled) {
                        return Some(found);
                    }
                }
                _ => {}
            }
        }
        None
    }
    find(nodes, id, true)
}

// Validate executable consumers, not inherited authoring inventory. Runtime
// acceptance, mesh/material signatures and target ROI remain mandatory gates.
fn validate_antenna_equilibrium_dependencies(stages: &[ResolvedScriptStage]) -> Result<()> {
    for (consumer_index, consumer) in stages.iter().enumerate() {
        let Some(ResolvedScriptStageAction::AntennaSourceSpectrum { request_id }) = &consumer.action else {
            continue;
        };
        let mut requests = consumer.ir.antenna_spectrum_requests.iter().filter(|request| &request.id == request_id);
        let request = requests.next().with_context(|| format!("spectrum action references missing request '{request_id}'"))?;
        if requests.next().is_some() {
            bail!("spectrum action references an ambiguous request '{request_id}'");
        }
        let Some(fullmag_ir::EquilibriumRefIR::Reference(
            fullmag_ir::EquilibriumReferenceIR::StageOutput { stage_id, output_id },
        )) = request.equilibrium_ref.as_ref() else {
            continue;
        };
        if stage_id.trim().is_empty() || output_id != "accepted_equilibrium" {
            bail!("spectrum '{request_id}' requires an explicit Relax stage and its accepted_equilibrium output");
        }
        let mut producers = stages.iter().enumerate().filter(|(_, stage)| {
            stage.action.is_none()
                && matches!(&stage.ir.study, fullmag_ir::StudyIR::Relaxation { .. })
                && stage.ir.problem_meta.runtime_metadata.get("active_stage_id")
                    .and_then(Value::as_str) == Some(stage_id.as_str())
        });
        let (producer_index, _) = producers.next().with_context(|| {
            format!("spectrum '{request_id}' references missing executable Relax stage '{stage_id}'")
        })?;
        if producers.next().is_some() {
            bail!("spectrum '{request_id}' references ambiguous Relax stage '{stage_id}'");
        }
        if producer_index >= consumer_index {
            bail!("spectrum '{request_id}' requires Relax stage '{stage_id}' before the spectrum stage");
        }
    }
    Ok(())
}

fn configure_stage_output_storage(
    stage: &mut ResolvedScriptStage,
    storage: Option<&OutputStorageIR>,
    output_policy: StageOutputPolicy,
) -> Result<()> {
    let Some(storage) = storage else {
        return Ok(());
    };
    if stage.action.is_some() || stage.entrypoint_kind == "flat_workspace" {
        return Ok(());
    }
    output_policy(&mut stage.ir, storage.data_format, stage.until_seconds)
        .map_err(|message| anyhow::anyhow!(message))
}

fn resolve_stage_auto_sampling(stage: &mut ResolvedScriptStage) -> Result<()> {
    if stage.action.is_none() && matches!(stage.ir.study, fullmag_ir::StudyIR::TimeEvolution { .. })
    {
        fullmag_plan::resolve_auto_sampling_for_stage(&mut stage.ir)
            .map_err(|error| anyhow::anyhow!(error.to_string().trim().to_owned()))?;
    }
    Ok(())
}

fn annotate_stage_transitions(mut stages: Vec<ResolvedScriptStage>) -> Vec<ResolvedScriptStage> {
    let transitions = (0..stages.len())
        .map(|index| {
            if index == 0 {
                None
            } else {
                Some(classify_stage_transition(
                    &stages[index - 1],
                    &stages[index],
                ))
            }
        })
        .collect::<Vec<_>>();
    for (stage, transition) in stages.iter_mut().zip(transitions.into_iter()) {
        stage.incoming_transition = transition;
    }
    stages
}

fn classify_stage_transition(
    previous: &ResolvedScriptStage,
    current: &ResolvedScriptStage,
) -> StageTransitionMetadata {
    if let Some(action) = current.action.as_ref() {
        return classify_action_stage_transition(action);
    }
    if requested_device(&previous.ir) != requested_device(&current.ir) {
        return StageTransitionMetadata::boundary(
            StageTransitionKind::BackendTransfer,
            StageTransitionReason::DeviceChange,
            Some(StateTransferOperatorKind::IdentityCopy),
        );
    }
    if previous.ir.backend_policy.requested_backend != current.ir.backend_policy.requested_backend {
        return StageTransitionMetadata::boundary(
            StageTransitionKind::BackendTransfer,
            StageTransitionReason::BackendChange,
            None,
        );
    }
    if same_runtime_state_topology(&previous.ir, &current.ir) {
        return StageTransitionMetadata::continue_in_place();
    }
    StageTransitionMetadata::unsupported(StageTransitionReason::IncompatibleImplicitState)
}

fn classify_action_stage_transition(action: &ResolvedScriptStageAction) -> StageTransitionMetadata {
    match action {
        ResolvedScriptStageAction::AntennaRetainedDirectInspection { .. }
        | ResolvedScriptStageAction::AntennaRetainedPreparationInspection { .. }
        | ResolvedScriptStageAction::AntennaRetainedCurrentInspection { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::AntennaRetainedCurrentInspection,
            StageTransitionReason::AntennaRetainedCurrentInspection,
            None,
        ),
        ResolvedScriptStageAction::AntennaClosedLoopInspection { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::AntennaClosedLoopInspection,
            StageTransitionReason::AntennaClosedLoopInspection,
            None,
        ),
        ResolvedScriptStageAction::AntennaExternalLeadInspection { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::AntennaExternalLeadInspection,
            StageTransitionReason::AntennaExternalLeadInspection,
            None,
        ),
        ResolvedScriptStageAction::AntennaFieldSolve { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::AntennaFieldSolve,
            StageTransitionReason::AntennaFieldSolve,
            None,
        ),
        ResolvedScriptStageAction::AntennaSourceSpectrum { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::AntennaSourceSpectrum,
            StageTransitionReason::AntennaSourceSpectrum,
            None,
        ),
        ResolvedScriptStageAction::SaveState { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::SaveCheckpoint,
            StageTransitionReason::UserExport,
            None,
        ),
        ResolvedScriptStageAction::LoadState { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::LoadState,
            StageTransitionReason::CheckpointLoad,
            Some(StateTransferOperatorKind::CheckpointLoad),
        ),
        ResolvedScriptStageAction::Export { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::ExportOnly,
            StageTransitionReason::UserExport,
            None,
        ),
        ResolvedScriptStageAction::ChangeDevice { .. } => StageTransitionMetadata::boundary(
            StageTransitionKind::BackendTransfer,
            StageTransitionReason::DeviceChange,
            Some(StateTransferOperatorKind::IdentityCopy),
        ),
        ResolvedScriptStageAction::AddFieldDrive { .. }
        | ResolvedScriptStageAction::AddMaskFieldDrive { .. }
        | ResolvedScriptStageAction::UpdateMaskFieldDrive { .. }
        | ResolvedScriptStageAction::RemoveFieldDrive { .. }
        | ResolvedScriptStageAction::TableAutosave { .. }
        | ResolvedScriptStageAction::Autosave { .. }
        | ResolvedScriptStageAction::FftResponse { .. }
        | ResolvedScriptStageAction::AddSolvedAntennaDrive { .. }
        | ResolvedScriptStageAction::SetTransportCurrent { .. }
        | ResolvedScriptStageAction::SetSpinTorqueEnabled { .. } => {
            StageTransitionMetadata::continue_in_place()
        }
    }
}

pub(crate) fn compatible_physical_state_topology(previous: &ProblemIR, current: &ProblemIR) -> bool {
    requested_device(previous) == requested_device(current)
        && same_runtime_state_topology(previous, current)
}

fn same_runtime_state_topology(previous: &ProblemIR, current: &ProblemIR) -> bool {
    previous.backend_policy.requested_backend == current.backend_policy.requested_backend
        && previous.backend_policy.execution_precision == current.backend_policy.execution_precision
        && previous.backend_policy.discretization_hints
            == current.backend_policy.discretization_hints
        && previous.geometry == current.geometry
        && previous.geometry_assets == current.geometry_assets
        && previous.regions == current.regions
        && same_material_topology(&previous.materials, &current.materials)
        && same_magnet_topology(&previous.magnets, &current.magnets)
        && (previous.current_modules == current.current_modules
            || (previous.backend_policy.requested_backend == fullmag_ir::BackendTarget::Fdm
                && previous.current_modules.len() == current.current_modules.len()
                && previous.current_modules.iter().zip(&current.current_modules)
                    .all(|(previous, current)| same_current_module_topology(previous, current))))
        && previous.spin_torque_modules == current.spin_torque_modules
        && previous.elastic_materials == current.elastic_materials
        && previous.elastic_bodies == current.elastic_bodies
        && previous.magnetostriction_laws == current.magnetostriction_laws
        && previous.mechanical_bcs == current.mechanical_bcs
        && previous.mechanical_interfaces == current.mechanical_interfaces
        && previous.mechanical_loads == current.mechanical_loads
        && previous.elasticity_modules == current.elasticity_modules
        && previous.magnetoelastic_modules == current.magnetoelastic_modules
        && previous.acoustic_drives == current.acoustic_drives
        && previous.air_box_policy == current.air_box_policy
        && previous.pbc == current.pbc
        && previous.mesh_semantics == current.mesh_semantics
}

fn same_current_module_topology(
    previous: &fullmag_ir::CurrentModuleIR,
    current: &fullmag_ir::CurrentModuleIR,
) -> bool {
    use fullmag_ir::{ChargeBoundaryIR::NormalCurrentElectrode, CurrentModuleIR::CurrentTransport};

    if previous == current {
        return true;
    }
    let mut previous = previous.clone();
    let (
        CurrentTransport { definition: Some(previous_definition), .. },
        CurrentTransport { definition: Some(current_definition), .. },
    ) = (&mut previous, current)
    else {
        return false;
    };

    // A staged current changes the boundary forcing without changing the
    // transported magnetization's cells or the identity of a terminal.
    for (previous_boundary, current_boundary) in
        previous_definition.boundaries.iter_mut().zip(&current_definition.boundaries)
    {
        if let (
            NormalCurrentElectrode { outward_current_density_apm2: previous_density, .. },
            NormalCurrentElectrode { outward_current_density_apm2: current_density, .. },
        ) = (previous_boundary, current_boundary)
        {
            *previous_density = *current_density;
        }
    }
    &previous == current
}

#[doc(hidden)]
pub fn requested_device(ir: &ProblemIR) -> String {
    ir.problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(Value::as_object)
        .and_then(|selection| selection.get("device"))
        .and_then(Value::as_str)
        .unwrap_or("auto")
        .to_string()
}

fn same_material_topology(
    previous: &[fullmag_ir::MaterialIR],
    current: &[fullmag_ir::MaterialIR],
) -> bool {
    previous.len() == current.len()
        && previous
            .iter()
            .zip(current.iter())
            .all(|(p, c)| p.name == c.name)
}

fn same_magnet_topology(
    previous: &[fullmag_ir::MagnetIR],
    current: &[fullmag_ir::MagnetIR],
) -> bool {
    previous.len() == current.len()
        && previous
            .iter()
            .zip(current.iter())
            .all(|(previous, current)| {
                previous.name == current.name
                    && previous.region == current.region
                    && previous.material == current.material
            })
}

fn resolve_antenna_field_solve_action(
    ir: &ProblemIR,
    stage_id: &str,
    port_mode_id: &str,
) -> Result<ResolvedScriptStageAction> {
    if ir.antenna_field_solve_stages.iter().any(|stage| stage.id == stage_id
        && (stage.retained_source_preparation.is_some() || stage.retained_current_source.is_some())
        && stage.oersted_realization == fullmag_ir::AntennaOerstedRealizationIR::DirectTetraQuadrature) {
        let plan = fullmag_plan::plan_retained_direct_field_inspection(ir, stage_id, port_mode_id)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        return Ok(ResolvedScriptStageAction::AntennaRetainedDirectInspection { plan });
    }
    if ir.antenna_field_solve_stages.iter().any(|stage| {
        stage.id == stage_id && stage.retained_source_preparation.is_some()
    }) {
        let plan = fullmag_plan::plan_retained_preparation_field_inspection(ir, stage_id, port_mode_id)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        return Ok(ResolvedScriptStageAction::AntennaRetainedPreparationInspection { plan });
    }
    if ir.antenna_field_solve_stages.iter().any(|stage| {
        stage.id == stage_id && stage.retained_current_source.is_some()
    }) {
        let plan = fullmag_plan::plan_retained_current_field_inspection(ir, stage_id, port_mode_id)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        return Ok(ResolvedScriptStageAction::AntennaRetainedCurrentInspection { plan });
    }
    let plan = fullmag_plan::plan_antenna_field_solve_execution(ir, stage_id, port_mode_id)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    Ok(match plan {
        fullmag_plan::AntennaFieldSolveExecutionPlan::FieldBasis(plan) => {
            ResolvedScriptStageAction::AntennaFieldSolve {
                stage_id: stage_id.into(),
                port_mode_id: port_mode_id.into(),
                plan,
            }
        }
        fullmag_plan::AntennaFieldSolveExecutionPlan::ClosedLoopInspection {
            input, requested_execution, output_id,
        } => ResolvedScriptStageAction::AntennaClosedLoopInspection {
            input, requested_execution, output_id,
        },
        fullmag_plan::AntennaFieldSolveExecutionPlan::ExternalLeadInspection {
            input,
            requested_execution,
            output_id,
        } => ResolvedScriptStageAction::AntennaExternalLeadInspection {
            input,
            requested_execution,
            output_id,
        },
    })
}

pub(crate) fn select_antenna_port_reference(singular: Option<&str>, plural: &[String]) -> Result<String> {
    match (singular, plural) {
        (Some(value), []) if !value.trim().is_empty() => {
            Ok(value.to_owned())
        }
        (None, [value]) if !value.trim().is_empty() => Ok(value.clone()),
        (Some(_), []) | (None, [_]) => {
            bail!("antenna_field_solve port reference must be a non-empty string")
        }
        (Some(_), _) => {
            bail!("antenna_field_solve cannot combine port_mode_id with non-empty port_mode_ids")
        }
        (None, _) => {
            bail!("antenna_field_solve requires port_mode_id or exactly one port_mode_ids entry")
        }
    }
}

fn resolve_explicit_stage_action(
    mut ir: ProblemIR,
    entrypoint_kind: String,
    action: ScriptExecutionStageAction,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
) -> Result<ResolvedScriptStage> {
    let (entrypoint_fallback, resolved_action) = match action {
        ScriptExecutionStageAction::AntennaFieldSolve {
            stage_id,
            port_mode_id,
            port_mode_ids,
        } => {
            let selected_port_mode_id =
                select_antenna_port_reference(port_mode_id.as_deref(), &port_mode_ids)?;
            select_antenna_solve_definition(&mut ir, antenna_inventory, &stage_id)?;
            if ir.magnets.is_empty() {
                ir.study = standalone_antenna_study(&stage_id, &selected_port_mode_id);
            }
            let resolved_action = resolve_antenna_field_solve_action(
                &ir, &stage_id, &selected_port_mode_id,
            )?;
            (
                "study_pipeline_antenna_field_solve",
                resolved_action,
            )
        }
        ScriptExecutionStageAction::AntennaSourceSpectrum { request } => {
            check_antenna_declaration(
                antenna_inventory.antenna_spectrum_requests.iter().find(|item| item.id == request.id),
                &request,
                "source-spectrum request",
                &request.id,
            )?;
            if let Some(existing) = ir.antenna_spectrum_requests.iter().find(|item| item.id == request.id) {
                if existing != &request {
                    bail!("conflicting antenna source-spectrum request id '{}'", request.id);
                }
            } else {
                ir.antenna_spectrum_requests.push(request.clone());
            }
            let request_id = request.id.clone();
            (
                "study_pipeline_antenna_source_spectrum",
                ResolvedScriptStageAction::AntennaSourceSpectrum { request_id },
            )
        }
        ScriptExecutionStageAction::AddSolvedAntennaDrive { projection, drive } => {
            check_solved_antenna_drive_declarations(antenna_inventory, &projection, &drive)?;
            register_solved_antenna_drive(&mut ir, &projection, &drive)?;
            (
                "study_pipeline_add_solved_antenna_drive",
                ResolvedScriptStageAction::AddSolvedAntennaDrive {
                    projection_id: projection.id,
                    drive_id: drive.id,
                },
            )
        }
        ScriptExecutionStageAction::SaveState {
            artifact_name,
            format,
            dataset,
        } => (
            "study_pipeline_save_state",
            ResolvedScriptStageAction::SaveState {
                artifact_name,
                format,
                dataset,
            },
        ),
        ScriptExecutionStageAction::LoadState {
            artifact_name,
            state_path,
            format,
            dataset,
            sample_index,
        } => (
            "study_pipeline_load_state",
            ResolvedScriptStageAction::LoadState {
                artifact_name,
                state_path,
                format,
                dataset,
                sample_index,
            },
        ),
        ScriptExecutionStageAction::Export {
            artifact_name,
            quantity,
            format,
            dataset,
        } => (
            "study_pipeline_export",
            ResolvedScriptStageAction::Export {
                artifact_name,
                quantity,
                format,
                dataset,
            },
        ),
        ScriptExecutionStageAction::ChangeDevice { device } => (
            "study_pipeline_change_device",
            ResolvedScriptStageAction::ChangeDevice { device },
        ),
        ScriptExecutionStageAction::AddFieldDrive { drive } => {
            ensure_field_drive_can_be_added(&ir, &drive)?;
            ir.field_drives.push(drive.clone());
            (
                "study_pipeline_add_field_drive",
                ResolvedScriptStageAction::AddFieldDrive { drive },
            )
        }
        ScriptExecutionStageAction::AddMaskFieldDrive { drive } => {
            ensure_mask_field_drive_can_be_added(&ir, &drive)?;
            ir.mask_field_drives.push(drive.clone());
            (
                "study_pipeline_add_mask_field_drive",
                ResolvedScriptStageAction::AddMaskFieldDrive { drive },
            )
        }
        ScriptExecutionStageAction::UpdateMaskFieldDrive {
            drive_id,
            term,
            mask_parameters,
            time_parameters,
        } => {
            update_mask_field_drive(
                &mut ir,
                &drive_id,
                term.as_ref(),
                &mask_parameters,
                &time_parameters,
            )?;
            (
                "study_pipeline_update_mask_field_drive",
                ResolvedScriptStageAction::UpdateMaskFieldDrive {
                    drive_id,
                    term,
                    mask_parameters,
                    time_parameters,
                },
            )
        }
        ScriptExecutionStageAction::RemoveFieldDrive { drive_id } => {
            remove_field_drive(&mut ir, &drive_id)?;
            (
                "study_pipeline_remove_field_drive",
                ResolvedScriptStageAction::RemoveFieldDrive { drive_id },
            )
        }
        ScriptExecutionStageAction::TableAutosave {
            enabled,
            table_autosave,
        } => {
            if enabled && table_autosave.is_none() {
                bail!("enabled table_autosave action requires table_autosave payload");
            }
            ir.study.sampling_mut().table_autosave = if enabled {
                table_autosave.clone()
            } else {
                None
            };
            (
                "study_pipeline_table_autosave",
                ResolvedScriptStageAction::TableAutosave {
                    enabled,
                    table_autosave,
                },
            )
        }
        ScriptExecutionStageAction::Autosave {
            enabled,
            quantity,
            output,
        } => {
            if enabled {
                let configured = output
                    .as_ref()
                    .context("enabled autosave action requires output payload")?;
                let name = time_output_name(configured)
                    .context("autosave action supports field, scalar, or snapshot outputs")?;
                let outputs = &mut ir.study.sampling_mut().outputs;
                outputs.retain(|candidate| time_output_name(candidate) != Some(name));
                outputs.push(configured.clone());
            } else if let Some(quantity) = quantity.as_deref() {
                ir.study
                    .sampling_mut()
                    .outputs
                    .retain(|candidate| time_output_name(candidate) != Some(quantity));
            } else {
                ir.study.sampling_mut().outputs.clear();
            }
            (
                "study_pipeline_autosave",
                ResolvedScriptStageAction::Autosave {
                    enabled,
                    quantity,
                    output,
                },
            )
        }
        ScriptExecutionStageAction::FftResponse { enabled, request } => {
            if enabled {
                let request = request
                    .as_ref()
                    .filter(|value| value.is_object())
                    .context("enabled fft_response action requires object request")?;
                ir.problem_meta
                    .runtime_metadata
                    .insert("spin_wave_response".to_string(), request.clone());
            } else {
                ir.problem_meta
                    .runtime_metadata
                    .remove("spin_wave_response");
            }
            (
                "study_pipeline_fft_response",
                ResolvedScriptStageAction::FftResponse { enabled, request },
            )
        }
        ScriptExecutionStageAction::SetTransportCurrent {
            module_id,
            terminal_outward_current_density_apm2,
        } => {
            let payload = BTreeMap::from([
                ("module_id".to_string(), Value::String(module_id.clone())),
                (
                    "terminal_outward_current_density_Apm2".to_string(),
                    serde_json::to_value(&terminal_outward_current_density_apm2)
                        .context("failed to encode set_transport_current payload")?,
                ),
            ]);
            apply_pipeline_set_transport_current(&mut ir, &payload)?;
            (
                "study_pipeline_set_transport_current",
                ResolvedScriptStageAction::SetTransportCurrent {
                    module_id,
                    terminal_outward_current_density_apm2,
                },
            )
        }
        ScriptExecutionStageAction::SetSpinTorqueEnabled { module_id, enabled } => {
            let payload = BTreeMap::from([
                ("module_id".to_string(), Value::String(module_id.clone())),
                ("enabled".to_string(), Value::Bool(enabled)),
            ]);
            apply_pipeline_set_spin_torque_enabled(&mut ir, &payload)?;
            (
                "study_pipeline_set_spin_torque_enabled",
                ResolvedScriptStageAction::SetSpinTorqueEnabled { module_id, enabled },
            )
        }
    };
    let entrypoint = if entrypoint_kind.trim().is_empty() {
        entrypoint_fallback.to_string()
    } else {
        entrypoint_kind
    };
    Ok(ResolvedScriptStage::synthetic(
        ir,
        entrypoint,
        resolved_action,
    ))
}

fn materialize_study_pipeline(
    document: &StudyPipelineDocument,
    base_ir: &ProblemIR,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
    default_until_seconds: Option<f64>,
    expansion_budget: &mut Option<StageExpansionBudget>,
) -> Result<Vec<ResolvedScriptStage>> {
    validate_pipeline_node_ids(&document.nodes, &mut BTreeSet::new())?;
    let assignments_by_stage = document.magnetization_assignments_by_stage()?;
    let mut stages = Vec::new();
    let mut current_ir = base_ir.clone();
    current_ir.problem_meta.runtime_metadata.insert(
        "study_pipeline".to_string(),
        serde_json::to_value(document).context("failed to preserve study pipeline provenance")?,
    );
    walk_study_pipeline_nodes(
        &document.nodes,
        &assignments_by_stage,
        &mut current_ir,
        antenna_inventory,
        default_until_seconds,
        &mut stages,
        expansion_budget,
        &[],
    )?;
    Ok(stages)
}

// A scoped monitor must name an authored Run, including the Run half of a
// relax_run macro. Filtering per execution must never hide an invalid target.
fn validate_texture_monitor_pipeline_targets(nodes: &[StudyPipelineNode], ir: &ProblemIR) -> Result<()> {
    fn target_kind<'a>(nodes: &'a [StudyPipelineNode], target: &str) -> Option<&'a str> {
        for node in nodes {
            match node {
                StudyPipelineNode::Primitive { id, stage_kind, .. } if id == target => return Some(stage_kind),
                StudyPipelineNode::Macro { id, macro_kind, .. } if id == target => return Some(macro_kind),
                StudyPipelineNode::Group { id, children, .. } => {
                    if id == target { return Some("group"); }
                    if let Some(kind) = target_kind(children, target) { return Some(kind); }
                }
                _ => {}
            }
        }
        None
    }
    for output in &ir.study.sampling().outputs {
        let fullmag_ir::OutputIR::TextureMonitor(monitor) = output else { continue; };
        let Some(target) = monitor.stage_id.as_deref() else { continue; };
        if !matches!(target_kind(nodes, target), Some("run" | "relax_run")) {
            bail!("texture_monitor '{}' targets missing or non-Run authored stage '{}'", monitor.monitor_id, target);
        }
    }
    Ok(())
}

pub(crate) fn validate_pipeline_node_ids(
    nodes: &[StudyPipelineNode],
    seen: &mut BTreeSet<String>,
) -> Result<()> {
    for node in nodes {
        let id = match node {
            StudyPipelineNode::Primitive { id, .. }
            | StudyPipelineNode::Macro { id, .. }
            | StudyPipelineNode::Group { id, .. } => id,
        };
        if id.trim().is_empty() {
            bail!("study pipeline node ids must not be empty");
        }
        if !seen.insert(id.clone()) {
            bail!("duplicate study pipeline node id '{id}'");
        }
        if let StudyPipelineNode::Group { children, .. } = node {
            validate_pipeline_node_ids(children, seen)?;
        }
    }
    Ok(())
}

fn walk_study_pipeline_nodes(
    nodes: &[StudyPipelineNode],
    assignments_by_stage: &BTreeMap<String, StageMagnetizationAssignments>,
    current_ir: &mut ProblemIR,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
    default_until_seconds: Option<f64>,
    out: &mut Vec<ResolvedScriptStage>,
    expansion_budget: &mut Option<StageExpansionBudget>,
    ancestor_group_ids: &[String],
) -> Result<()> {
    for node in nodes {
        match node {
            StudyPipelineNode::Primitive {
                id,
                enabled,
                stage_kind,
                payload,
                label,
                notes,
                source,
            } => {
                if !enabled {
                    continue;
                }
                let assignments = assignments_by_stage.get(id);
                if let Some(assignments) = assignments {
                    for assignment in assignments.independent() {
                        assignment.apply(current_ir).with_context(|| {
                            format!("invalid magnetization assignment before stage '{id}'")
                        })?;
                    }
                }
                if let Some(mut stage) = materialize_pipeline_primitive(
                    current_ir,
                    antenna_inventory,
                    stage_kind,
                    source.as_deref(),
                    payload,
                    default_until_seconds,
                )
                .with_context(|| format!("failed to materialize study pipeline node '{label}'"))?
                {
                    if let fullmag_ir::StudyIR::FloquetStability { stability, .. } = &mut stage.ir.study {
                        let source = out.iter().rev().find_map(|prior| {
                            let fullmag_ir::StudyIR::NonlinearDispersion { orbit, .. } = &prior.ir.study else {
                                return None;
                            };
                            (prior.provenance.as_ref()?.authored_step_id == stability.orbit_stage_id)
                                .then_some(orbit)
                        });
                        resolve_default_hill_band(stability, payload, source);
                    }
                    if let Some(assignments) = assignments {
                        for assignment in assignments.local() {
                            assignment.apply(&mut stage.ir).with_context(|| {
                                format!("invalid authored magnetization assignment for stage '{id}'")
                            })?;
                        }
                        stage.static_probe_full_reset = assignments.static_probe_full_reset(&stage.ir)?;
                    }
                    stage.provenance = Some(ScriptStageProvenance {
                        authored_step_id: id.clone(),
                        expansion_index: 0,
                        ancestor_group_ids: ancestor_group_ids.to_vec(),
                        label: label.clone(),
                        notes: notes.clone(),
                        source: source.clone(),
                    });
                    stage
                        .ir
                        .problem_meta
                        .runtime_metadata
                        .insert("active_stage_id".to_string(), Value::String(id.clone()));
                    normalize_stage_sampling(&mut stage.ir);
                    resolve_stage_auto_sampling(&mut stage)?;
                    ensure_stage_capacity(expansion_budget.as_ref(), 1)?;
                    record_stage_count(expansion_budget, 1)?;
                    out.push(stage);
                }
            }
            StudyPipelineNode::Macro {
                id,
                enabled,
                macro_kind,
                label,
                config,
                notes,
                source,
            } => {
                if !enabled {
                    continue;
                }
                let mut stages = materialize_pipeline_macro(
                    current_ir,
                    macro_kind,
                    config,
                    default_until_seconds,
                    expansion_budget.as_ref(),
                )
                .with_context(|| format!("failed to materialize study pipeline node '{label}'"))?;
                for (expansion_index, stage) in stages.iter_mut().enumerate() {
                    stage.provenance = Some(ScriptStageProvenance {
                        authored_step_id: id.clone(),
                        expansion_index,
                        ancestor_group_ids: ancestor_group_ids.to_vec(),
                        label: label.clone(),
                        notes: notes.clone(),
                        source: source.clone(),
                    });
                    stage
                        .ir
                        .problem_meta
                        .runtime_metadata
                        .insert("active_stage_id".to_string(), Value::String(id.clone()));
                    normalize_stage_sampling(&mut stage.ir);
                    resolve_stage_auto_sampling(stage)?;
                }
                record_stage_count(expansion_budget, stages.len())?;
                out.extend(stages);
            }
            StudyPipelineNode::Group {
                id, enabled, children, ..
            } => {
                if !enabled {
                    continue;
                }
                let mut ancestors = ancestor_group_ids.to_vec();
                ancestors.push(id.clone());
                walk_study_pipeline_nodes(
                    children,
                    assignments_by_stage,
                    current_ir,
                    antenna_inventory,
                    default_until_seconds,
                    out,
                    expansion_budget,
                    &ancestors,
                )?;
            }
        }
    }
    Ok(())
}

fn materialize_pipeline_primitive(
    current_ir: &mut ProblemIR,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
    stage_kind: &str,
    source: Option<&str>,
    payload: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
) -> Result<Option<ResolvedScriptStage>> {
    const EXECUTION_KEYS: [&str; 2] = ["interactive_session_requested", "wait_for_solve"];
    // Validate both fields before changing mutable workspace metadata. Keep raw
    // previous values so any parser/materializer refusal restores them exactly.
    let flags = EXECUTION_KEYS
        .iter()
        .filter_map(|key| payload.get(*key).map(|value| (*key, value)))
        .map(|(key, value)| {
            value
                .as_bool()
                .with_context(|| {
                    format!("study pipeline primitive payload.{key} must be a boolean")
                })
                .map(|value| (key, value))
        })
        .collect::<Result<Vec<_>>>()?;
    let previous = flags
        .iter()
        .map(|(key, _)| {
            (
                (*key).to_string(),
                current_ir.problem_meta.runtime_metadata.get(*key).cloned(),
            )
        })
        .collect::<Vec<_>>();
    let filtered;
    let payload = if flags.is_empty() {
        payload
    } else {
        filtered = payload
            .iter()
            .filter(|(key, _)| !EXECUTION_KEYS.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>();
        &filtered
    };
    for (key, value) in flags {
        current_ir
            .problem_meta
            .runtime_metadata
            .insert(key.into(), Value::Bool(value));
    }
    let result = (|| {
        let normalized_kind = stage_kind.trim().to_ascii_lowercase();
        let captured_base = if let Some(field) = payload.get("external_field") {
            if source != Some("script_imported") || !matches!(normalized_kind.as_str(), "run" | "relax") {
                bail!("stage external_field requires a script-imported Run or Relax");
            }
            let mut ir = current_ir.clone();
            apply_stage_external_field(&mut ir, field)?;
            Some(ir)
        } else {
            None
        };
        match normalized_kind.as_str() {
            "antenna_field_solve" => {
                materialize_pipeline_antenna_field_solve(current_ir, payload, antenna_inventory).map(Some)
            }
            "antenna_source_spectrum" => {
                materialize_pipeline_antenna_source_spectrum(current_ir, payload, antenna_inventory).map(Some)
            }
            "add_solved_antenna_drive" => {
                materialize_pipeline_add_solved_antenna_drive(current_ir, payload, antenna_inventory).map(Some)
            }
            "run" => {
                let script_imported = source == Some("script_imported");
                validate_pipeline_run_primitive_payload(payload, script_imported)?;
                let base = captured_base.as_ref().unwrap_or(current_ir);
                let mut stage = materialize_pipeline_run(base, payload, default_until_seconds)?;
                if script_imported {
                    apply_imported_run_capture(&mut stage.ir, payload)?;
                }
                Ok(Some(stage))
            }
            "relax" => {
                let base = captured_base.as_ref().unwrap_or(current_ir);
                materialize_pipeline_relax(base, payload).map(Some)
            }
            "eigenmodes" => materialize_pipeline_eigenmodes(current_ir, payload).map(Some),
            "nonlinear_dispersion" => {
                materialize_pipeline_nonlinear_dispersion(current_ir, payload).map(Some)
            }
            "floquet_stability" => {
                materialize_pipeline_floquet_stability(current_ir, payload).map(Some)
            }
            "dispersive_nep" => {
                materialize_pipeline_dispersive_nep(current_ir, payload).map(Some)
            }
            "frequency_response" => {
                materialize_pipeline_frequency_response(current_ir, payload).map(Some)
            }
            "set_field" => {
                apply_pipeline_set_field(current_ir, payload)?;
                Ok(None)
            }
            "set_current" => {
                apply_pipeline_set_current(current_ir, payload)?;
                Ok(None)
            }
            "set_transport_current" => {
                apply_pipeline_set_transport_current(current_ir, payload)?;
                Ok(None)
            }
            "set_spin_torque_enabled" => {
                apply_pipeline_set_spin_torque_enabled(current_ir, payload)?;
                Ok(None)
            }
            "save_state" => materialize_pipeline_save_state(current_ir, payload).map(Some),
            "load_state" => materialize_pipeline_load_state(current_ir, payload).map(Some),
            "export" => materialize_pipeline_export(current_ir, payload).map(Some),
            "change_device" => materialize_pipeline_change_device(current_ir, payload).map(Some),
            "add_field_drive" => materialize_pipeline_add_field_drive(current_ir, payload).map(Some),
            "add_mask_field_drive" => {
                materialize_pipeline_add_mask_field_drive(current_ir, payload).map(Some)
            }
            "update_mask_field_drive" => {
                materialize_pipeline_update_mask_field_drive(current_ir, payload).map(Some)
            }
            "remove_field_drive" => {
                materialize_pipeline_remove_field_drive(current_ir, payload).map(Some)
            }
            "table_autosave" => materialize_pipeline_table_autosave(current_ir, payload).map(Some),
            "autosave" => materialize_pipeline_autosave(current_ir, payload).map(Some),
            "fft_response" => materialize_pipeline_fft_response(current_ir, payload).map(Some),
            other => bail!(
                "study pipeline primitive stage '{}' is not yet executable by the runtime; materialize it into explicit stages first",
                other
            ),
        }
    })();
    if result.is_err() {
        for (key, value) in previous {
            if let Some(value) = value {
                current_ir.problem_meta.runtime_metadata.insert(key, value);
            } else {
                current_ir.problem_meta.runtime_metadata.remove(&key);
            }
        }
    }
    result
}

fn check_antenna_declaration<T: PartialEq>(
    declared: Option<&T>,
    selected: &T,
    kind: &str,
    id: &str,
) -> Result<()> {
    if declared.is_some_and(|item| item != selected) {
        bail!("conflicting antenna {kind} declaration id '{id}'");
    }
    Ok(())
}

fn select_antenna_solve_definition(
    problem: &mut ProblemIR,
    inventory: &ScriptAntennaAuthoringInventory,
    stage_id: &str,
) -> Result<()> {
    let declared = inventory.antenna_field_solve_stages.iter().find(|item| item.id == stage_id);
    let active = problem.antenna_field_solve_stages.iter()
        .filter(|item| item.id == stage_id)
        .collect::<Vec<_>>();
    if active.len() > 1 {
        bail!("duplicate active antenna solve definition id '{stage_id}'");
    }
    if let Some(declared) = declared {
        check_antenna_declaration(active.first().copied(), declared, "solve", stage_id)?;
        if active.is_empty() {
            problem.antenna_field_solve_stages.push(declared.clone());
        }
    }
    Ok(())
}

fn check_solved_antenna_drive_declarations(
    inventory: &ScriptAntennaAuthoringInventory,
    projection: &fullmag_ir::AntennaTargetProjectionRefIR,
    drive: &fullmag_ir::SolvedAntennaDriveIR,
) -> Result<()> {
    check_antenna_declaration(
        inventory.antenna_target_projections.iter().find(|item| item.id == projection.id),
        projection,
        "projection",
        &projection.id,
    )?;
    check_antenna_declaration(
        inventory.solved_antenna_drives.iter().find(|item| item.id == drive.id),
        drive,
        "drive",
        &drive.id,
    )
}

fn standalone_antenna_study(stage_id: &str, port_mode_id: &str) -> fullmag_ir::StudyIR {
    fullmag_ir::StudyIR::AntennaFieldSolve {
        selection: Some(fullmag_ir::AntennaFieldSolveSelectionIR {
            stage_id: stage_id.into(), port_mode_id: port_mode_id.into(),
        }),
        sampling: fullmag_ir::SamplingIR {
            outputs: vec![],
            table_autosave: None,
            stage_autosave: None,
        },
    }
}

pub(crate) fn parse_antenna_solve_selection(
    payload: &BTreeMap<String, Value>,
) -> Result<(String, String)> {
    // Snapshot coverage and retained-source admission also call this parser
    // directly, without the primitive materializer's execution-flag filtering.
    for key in ["interactive_session_requested", "wait_for_solve"] {
        if let Some(value) = payload.get(key) {
            if !value.is_boolean() {
                bail!("study pipeline primitive payload.{key} must be a boolean");
            }
        }
    }
    let unsupported = payload
        .keys()
        .filter(|key| {
            !matches!(
                key.as_str(),
                "kind" | "stage_id" | "port_mode_id" | "port_mode_ids" | "entrypoint_kind"
                    | "interactive_session_requested" | "wait_for_solve"
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    if !unsupported.is_empty() {
        bail!(
            "antenna_field_solve accepts only stage_id, port_mode_id(s), entrypoint_kind, and boolean execution flags; unsupported payload keys: {}",
            unsupported.join(", ")
        );
    }
    let stage_id = payload
        .get("stage_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .filter(|value| !value.trim().is_empty())
        .context("antenna_field_solve requires non-empty string payload.stage_id")?;
    let singular = payload.get("port_mode_id")
        .map(|value| value.as_str().context("antenna_field_solve payload.port_mode_id must be a string"))
        .transpose()?;
    let plural = payload.get("port_mode_ids")
        .map(|value| serde_json::from_value::<Vec<String>>(value.clone())
            .context("antenna_field_solve payload.port_mode_ids must be an array of strings"))
        .transpose()?.unwrap_or_default();
    let port_mode_id = select_antenna_port_reference(singular, &plural)?;
    Ok((stage_id, port_mode_id))
}

fn materialize_pipeline_antenna_field_solve(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
) -> Result<ResolvedScriptStage> {
    let (stage_id, port_mode_id) = parse_antenna_solve_selection(payload)?;
    let mut candidate = current_ir.clone();
    select_antenna_solve_definition(&mut candidate, antenna_inventory, &stage_id)?;
    if candidate.magnets.is_empty() {
        candidate.study = standalone_antenna_study(&stage_id, &port_mode_id);
    }
    let action = resolve_antenna_field_solve_action(&candidate, &stage_id, &port_mode_id)?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_antenna_field_solve".to_string());
    candidate.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    *current_ir = candidate;
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        action,
    ))
}

fn materialize_pipeline_antenna_source_spectrum(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
) -> Result<ResolvedScriptStage> {
    let request: fullmag_ir::AntennaSpectrumRequestIR = serde_json::from_value(
        payload.get("request").cloned().context("antenna_source_spectrum requires payload.request")?,
    )
    .context("antenna_source_spectrum payload.request is invalid")?;
    check_antenna_declaration(
        antenna_inventory.antenna_spectrum_requests.iter().find(|item| item.id == request.id),
        &request,
        "source-spectrum request",
        &request.id,
    )?;
    if let Some(existing) = current_ir.antenna_spectrum_requests.iter().find(|item| item.id == request.id) {
        if existing != &request {
            bail!("conflicting antenna source-spectrum request id '{}'", request.id);
        }
    } else {
        current_ir.antenna_spectrum_requests.push(request.clone());
    }
    let request_id = request.id.clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_antenna_source_spectrum".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::AntennaSourceSpectrum { request_id },
    ))
}

fn register_solved_antenna_drive(
    problem: &mut ProblemIR,
    projection: &fullmag_ir::AntennaTargetProjectionRefIR,
    drive: &fullmag_ir::SolvedAntennaDriveIR,
) -> Result<()> {
    if drive.projection_ref != projection.id {
        bail!("solved antenna drive '{}' must reference projection '{}'", drive.id, projection.id);
    }
    let existing_projection = problem.antenna_target_projections.iter().find(|item| item.id == projection.id);
    if existing_projection.is_some_and(|item| item != projection) {
        bail!("conflicting antenna projection id '{}'", projection.id);
    }
    let existing_drive = problem.solved_antenna_drives.iter().find(|item| item.id == drive.id);
    if existing_drive.is_some_and(|item| item != drive) {
        bail!("conflicting solved antenna drive id '{}'", drive.id);
    }
    if existing_projection.is_none() {
        problem.antenna_target_projections.push(projection.clone());
    }
    if existing_drive.is_none() {
        problem.solved_antenna_drives.push(drive.clone());
    }
    Ok(())
}

fn materialize_pipeline_add_solved_antenna_drive(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
    antenna_inventory: &ScriptAntennaAuthoringInventory,
) -> Result<ResolvedScriptStage> {
    let projection: fullmag_ir::AntennaTargetProjectionRefIR = serde_json::from_value(
        payload.get("projection").cloned().context("add_solved_antenna_drive requires payload.projection")?,
    )
    .context("add_solved_antenna_drive payload.projection is invalid")?;
    let drive: fullmag_ir::SolvedAntennaDriveIR = serde_json::from_value(
        payload.get("drive").cloned().context("add_solved_antenna_drive requires payload.drive")?,
    )
    .context("add_solved_antenna_drive payload.drive is invalid")?;
    check_solved_antenna_drive_declarations(antenna_inventory, &projection, &drive)?;
    register_solved_antenna_drive(current_ir, &projection, &drive)?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_add_solved_antenna_drive".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::AddSolvedAntennaDrive {
            projection_id: projection.id,
            drive_id: drive.id,
        },
    ))
}

fn materialize_pipeline_add_field_drive(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let drive_value = payload
        .get("drive")
        .cloned()
        .context("study pipeline add_field_drive requires payload.drive")?;
    let drive: RegionalFieldDriveIR = serde_json::from_value(drive_value)
        .context("study pipeline add_field_drive payload.drive is invalid")?;
    ensure_field_drive_can_be_added(current_ir, &drive)?;
    current_ir.field_drives.push(drive.clone());
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_add_field_drive".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::AddFieldDrive { drive },
    ))
}

fn materialize_pipeline_add_mask_field_drive(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let drive_value = payload
        .get("drive")
        .cloned()
        .context("study pipeline add_mask_field_drive requires payload.drive")?;
    let drive: MaskFieldDriveIR = serde_json::from_value(drive_value)
        .context("study pipeline add_mask_field_drive payload.drive is invalid")?;
    ensure_mask_field_drive_can_be_added(current_ir, &drive)?;
    current_ir.mask_field_drives.push(drive.clone());
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_add_mask_field_drive".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::AddMaskFieldDrive { drive },
    ))
}

fn materialize_pipeline_update_mask_field_drive(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let drive_id = payload
        .get("drive_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .context("study pipeline update_mask_field_drive requires string payload.drive_id")?;
    let term: Option<MaskTermSelectorIR> = payload
        .get("term")
        .filter(|value| !value.is_null())
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .context("study pipeline update_mask_field_drive payload.term must be a name or an index")?;
    let parameters = |key: &str| -> Result<BTreeMap<String, f64>> {
        payload
            .get(key)
            .filter(|value| !value.is_null())
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .with_context(|| {
                format!("study pipeline update_mask_field_drive payload.{key} must map names to numbers")
            })
            .map(Option::unwrap_or_default)
    };
    let mask_parameters = parameters("mask_parameters")?;
    let time_parameters = parameters("time_parameters")?;
    update_mask_field_drive(
        current_ir,
        &drive_id,
        term.as_ref(),
        &mask_parameters,
        &time_parameters,
    )?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_update_mask_field_drive".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::UpdateMaskFieldDrive {
            drive_id,
            term,
            mask_parameters,
            time_parameters,
        },
    ))
}

fn materialize_pipeline_remove_field_drive(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let drive_id = payload
        .get("drive_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .context("study pipeline remove_field_drive requires string payload.drive_id")?;
    remove_field_drive(current_ir, &drive_id)?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_remove_field_drive".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::RemoveFieldDrive { drive_id },
    ))
}

fn materialize_pipeline_table_autosave(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let table_autosave = if enabled {
        let value = payload
            .get("table_autosave")
            .cloned()
            .context("enabled table_autosave stage requires payload.table_autosave")?;
        let table: TableAutosaveIR = serde_json::from_value(value)
            .context("table_autosave stage payload.table_autosave is invalid")?;
        let explicit_is_valid = table
            .sample_period_s
            .is_some_and(|period| period.is_finite() && period > 0.0);
        if !explicit_is_valid && !table.requests_auto_sinc_cutoff() {
            bail!("table_autosave requires a positive finite sample_period_s or the auto_sinc_cutoff policy");
        }
        if table.quantities.is_empty() {
            bail!("table_autosave quantities must not be empty");
        }
        Some(table)
    } else {
        None
    };
    current_ir.study.sampling_mut().table_autosave = table_autosave.clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_table_autosave".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::TableAutosave {
            enabled,
            table_autosave,
        },
    ))
}

fn materialize_pipeline_autosave(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let quantity = payload_string(payload, "quantity");
    let output = if enabled {
        let value = payload
            .get("output")
            .cloned()
            .context("enabled autosave stage requires payload.output")?;
        let output: OutputIR =
            serde_json::from_value(value).context("autosave stage payload.output is invalid")?;
        let name = time_output_name(&output)
            .context("autosave stage supports field, scalar, or snapshot outputs")?;
        if quantity.as_deref().is_some_and(|quantity| quantity != name) {
            bail!("autosave quantity must match payload.output name");
        }
        let outputs = &mut current_ir.study.sampling_mut().outputs;
        outputs.retain(|candidate| time_output_name(candidate) != Some(name));
        outputs.push(output.clone());
        Some(output)
    } else {
        let outputs = &mut current_ir.study.sampling_mut().outputs;
        if let Some(quantity) = quantity.as_deref() {
            outputs.retain(|candidate| time_output_name(candidate) != Some(quantity));
        } else {
            outputs.clear();
        }
        None
    };
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_autosave".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::Autosave {
            enabled,
            quantity,
            output,
        },
    ))
}

fn materialize_pipeline_fft_response(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let request = if enabled {
        let request = payload
            .get("request")
            .cloned()
            .context("enabled fft_response stage requires payload.request")?;
        if !request.is_object() {
            bail!("fft_response payload.request must be an object");
        }
        current_ir
            .problem_meta
            .runtime_metadata
            .insert("spin_wave_response".to_string(), request.clone());
        Some(request)
    } else {
        current_ir
            .problem_meta
            .runtime_metadata
            .remove("spin_wave_response");
        None
    };
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_fft_response".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::FftResponse { enabled, request },
    ))
}

fn time_output_name(output: &OutputIR) -> Option<&str> {
    match output {
        OutputIR::Field { name, .. }
        | OutputIR::FieldAuto { name, .. }
        | OutputIR::FieldResolvedAuto { name, .. }
        | OutputIR::Scalar { name, .. }
        | OutputIR::ScalarAuto { name, .. }
        | OutputIR::ScalarResolvedAuto { name, .. } => Some(name),
        OutputIR::Snapshot { field, .. } => Some(field),
        _ => None,
    }
}

/// Ids are unique across regional drives and mask antennas.
fn field_drive_id_is_active(ir: &ProblemIR, drive_id: &str) -> bool {
    ir.field_drives.iter().any(|existing| existing.id == drive_id)
        || ir
            .mask_field_drives
            .iter()
            .any(|existing| existing.id == drive_id)
}

/// Add of an active id is not an upsert (Update changes an active antenna).
fn ensure_mask_field_drive_can_be_added(ir: &ProblemIR, drive: &MaskFieldDriveIR) -> Result<()> {
    if field_drive_id_is_active(ir, &drive.id) {
        bail!(
            "study pipeline field drive id '{}' already exists",
            drive.id
        );
    }
    Ok(())
}

/// Patch the active mask antenna atomically; its definition elsewhere is unchanged.
fn update_mask_field_drive(
    ir: &mut ProblemIR,
    drive_id: &str,
    term: Option<&MaskTermSelectorIR>,
    mask_parameters: &BTreeMap<String, f64>,
    time_parameters: &BTreeMap<String, f64>,
) -> Result<()> {
    let Some(index) = ir
        .mask_field_drives
        .iter()
        .position(|drive| drive.id == drive_id)
    else {
        if ir.field_drives.iter().any(|drive| drive.id == drive_id) {
            bail!(
                "mask_update_invalid: field drive '{}' is not a mask antenna",
                drive_id
            );
        }
        bail!(
            "mask_update_invalid: antenna '{}' is not active at this point",
            drive_id
        );
    };
    let updated = ir.mask_field_drives[index]
        .with_updated_parameters(term, mask_parameters, time_parameters)
        .map_err(anyhow::Error::msg)?;
    ir.mask_field_drives[index] = updated;
    Ok(())
}

fn ensure_field_drive_can_be_added(ir: &ProblemIR, drive: &RegionalFieldDriveIR) -> Result<()> {
    if ir
        .mask_field_drives
        .iter()
        .any(|existing| existing.id == drive.id)
    {
        bail!(
            "study pipeline field drive id '{}' already exists",
            drive.id
        );
    }
    if ir
        .field_drives
        .iter()
        .any(|existing| existing.id == drive.id)
    {
        bail!(
            "study pipeline field drive id '{}' already exists",
            drive.id
        );
    }
    if ir
        .field_drives
        .iter()
        .any(|existing| existing.name == drive.name)
    {
        bail!(
            "study pipeline field drive name '{}' already exists",
            drive.name
        );
    }
    Ok(())
}

fn remove_field_drive(ir: &mut ProblemIR, drive_id: &str) -> Result<()> {
    if drive_id.trim().is_empty() {
        bail!("study pipeline remove_field_drive drive_id must be non-empty");
    }
    if let Some(index) = ir
        .mask_field_drives
        .iter()
        .position(|drive| drive.id == drive_id)
    {
        ir.mask_field_drives.remove(index);
        return Ok(());
    }
    let Some(index) = ir
        .field_drives
        .iter()
        .position(|drive| drive.id == drive_id)
    else {
        bail!(
            "study pipeline field drive id '{}' does not exist",
            drive_id
        );
    };
    ir.field_drives.remove(index);
    Ok(())
}

fn materialize_pipeline_macro(
    current_ir: &mut ProblemIR,
    macro_kind: &str,
    config: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
    expansion_budget: Option<&StageExpansionBudget>,
) -> Result<Vec<ResolvedScriptStage>> {
    let normalized_kind = macro_kind.trim().to_ascii_lowercase();
    match normalized_kind.as_str() {
        "relax_run" => {
            ensure_stage_capacity(expansion_budget, 2)?;
            let mut stages = Vec::with_capacity(2);
            let mut relax_payload = config.clone();
            relax_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String("study_pipeline_relax_run_relax".to_string()),
            );
            stages.push(materialize_pipeline_relax(current_ir, &relax_payload)?);

            let mut run_payload = config.clone();
            run_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String("study_pipeline_relax_run_run".to_string()),
            );
            if let Some(until_seconds) =
                payload_f64(config, "run_until_seconds")?.or(default_until_seconds)
            {
                run_payload.insert(
                    "until_seconds".to_string(),
                    Value::String(until_seconds.to_string()),
                );
            }
            stages.push(materialize_pipeline_run(
                current_ir,
                &run_payload,
                default_until_seconds,
            )?);
            Ok(stages)
        }
        "relax_eigenmodes" => {
            ensure_stage_capacity(expansion_budget, 2)?;
            let mut stages = Vec::with_capacity(2);
            let mut relax_payload = config.clone();
            relax_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String("study_pipeline_relax_eigenmodes_relax".to_string()),
            );
            stages.push(materialize_pipeline_relax(current_ir, &relax_payload)?);

            let mut eigen_payload = config.clone();
            eigen_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String("study_pipeline_relax_eigenmodes_eigenmodes".to_string()),
            );
            stages.push(materialize_pipeline_eigenmodes(current_ir, &eigen_payload)?);
            Ok(stages)
        }
        "field_sweep_relax" | "field_sweep_relax_snapshot" => materialize_pipeline_field_sweep(
            current_ir,
            config,
            default_until_seconds,
            normalized_kind.as_str(),
            expansion_budget,
        ),
        "hysteresis_loop" => {
            materialize_pipeline_hysteresis_branch(
                current_ir,
                config,
                default_until_seconds,
                expansion_budget,
            )
        }
        "parameter_sweep" => {
            materialize_pipeline_parameter_sweep(
                current_ir,
                config,
                default_until_seconds,
                expansion_budget,
            )
        }
        other => bail!(
            "study pipeline macro '{}' is not yet executable by the runtime fallback; materialize it into explicit stages first",
            other
        ),
    }
}

fn time_domain_sampling_from(base: &fullmag_ir::SamplingIR) -> fullmag_ir::SamplingIR {
    let outputs: Vec<fullmag_ir::OutputIR> = base
        .outputs
        .iter()
        .filter(|output| {
            matches!(
                output,
                fullmag_ir::OutputIR::Field { .. }
                    | fullmag_ir::OutputIR::FieldAuto { .. }
                    | fullmag_ir::OutputIR::FieldResolvedAuto { .. }
                    | fullmag_ir::OutputIR::Scalar { .. }
                    | fullmag_ir::OutputIR::ScalarAuto { .. }
                    | fullmag_ir::OutputIR::ScalarResolvedAuto { .. }
                    | fullmag_ir::OutputIR::Snapshot { .. }
            )
        })
        .cloned()
        .collect();
    fullmag_ir::SamplingIR {
        table_autosave: base.table_autosave.clone(),
        stage_autosave: base.stage_autosave.clone(),
        outputs,
    }
}

/// Preserve physical-time texture monitors only on Run stages.
fn time_evolution_sampling_from(base: &fullmag_ir::SamplingIR) -> fullmag_ir::SamplingIR {
    let mut sampling = time_domain_sampling_from(base);
    sampling.outputs.extend(base.outputs.iter().filter(|output| {
        matches!(output, fullmag_ir::OutputIR::TextureMonitor(_))
    }).cloned());
    sampling
}

fn eigen_sampling_from(base: &fullmag_ir::SamplingIR, mode_count: u32) -> fullmag_ir::SamplingIR {
    let mut outputs: Vec<fullmag_ir::OutputIR> = base
        .outputs
        .iter()
        .filter(|output| {
            matches!(
                output,
                fullmag_ir::OutputIR::EigenSpectrum { .. }
                    | fullmag_ir::OutputIR::EigenMode { .. }
                    | fullmag_ir::OutputIR::DispersionCurve { .. }
            )
        })
        .cloned()
        .collect();
    for output in &mut outputs {
        if let fullmag_ir::OutputIR::EigenMode { indices, all_modes, .. } = output {
            if !*all_modes {
                indices.retain(|index| *index < mode_count);
            }
        }
    }
    outputs.retain(|output| {
        !matches!(
            output,
            fullmag_ir::OutputIR::EigenMode { all_modes, indices, branches, .. } if !all_modes && indices.is_empty() && branches.is_empty()
        )
    });
    if !outputs.iter().any(|output| {
        matches!(
            output,
            fullmag_ir::OutputIR::EigenSpectrum { .. } | fullmag_ir::OutputIR::EigenMode { .. }
        )
    }) {
        outputs.push(fullmag_ir::OutputIR::EigenSpectrum {
            quantity: fullmag_ir::CANONICAL_EIGEN_SPECTRUM_QUANTITY.to_string(),
            scope: None,
            fourier_projection: None,
        });
    }
    fullmag_ir::SamplingIR {
        table_autosave: base.table_autosave.clone(),
        stage_autosave: None,
        outputs,
    }
}

fn frequency_response_sampling_from(base: &fullmag_ir::SamplingIR) -> fullmag_ir::SamplingIR {
    fullmag_ir::SamplingIR {
        table_autosave: base.table_autosave.clone(),
        stage_autosave: None,
        outputs: base
            .outputs
            .iter()
            .filter(|output| {
                matches!(
                    output,
                    fullmag_ir::OutputIR::FrequencyResponseOutput { .. }
                        | fullmag_ir::OutputIR::EigenSpectrum { .. }
                        | fullmag_ir::OutputIR::EigenMode { .. }
                        | fullmag_ir::OutputIR::DispersionCurve { .. }
                )
            })
            .cloned()
            .collect(),
    }
}

fn normalize_stage_sampling(ir: &mut ProblemIR) {
    let active_stage = ir.problem_meta.runtime_metadata.get("active_stage_id")
        .and_then(Value::as_str).map(str::to_owned);
    match &mut ir.study {
        fullmag_ir::StudyIR::FieldOnly { .. } => {}
        fullmag_ir::StudyIR::AntennaFieldSolve { .. }
        | fullmag_ir::StudyIR::NonlinearDispersion { .. }
        | fullmag_ir::StudyIR::FloquetStability { .. }
        | fullmag_ir::StudyIR::DispersiveNep { .. } => {}
        fullmag_ir::StudyIR::TimeEvolution { sampling, .. } => {
            *sampling = time_evolution_sampling_from(sampling);
            if let Some(stage) = active_stage.as_deref() {
                sampling.outputs.retain(|output| !matches!(output,
                    fullmag_ir::OutputIR::TextureMonitor(m)
                        if m.stage_id.as_deref().is_some_and(|id| id != stage)
                ));
            }
        }
        fullmag_ir::StudyIR::Relaxation { sampling, .. }
        | fullmag_ir::StudyIR::Hysteresis { sampling, .. }
        | fullmag_ir::StudyIR::IvSweep { sampling, .. }
        | fullmag_ir::StudyIR::BiasCurrentSweep { sampling, .. }
        | fullmag_ir::StudyIR::RfFrequencySweep { sampling, .. } => {
            *sampling = time_domain_sampling_from(sampling);
        }
        fullmag_ir::StudyIR::Eigenmodes {
            sampling, count, ..
        } => {
            *sampling = eigen_sampling_from(sampling, *count);
        }
        fullmag_ir::StudyIR::FrequencyResponse { sampling, .. } => {
            *sampling = frequency_response_sampling_from(sampling);
        }
    }
}

#[doc(hidden)]
pub fn required_study_dynamics(
    study: &fullmag_ir::StudyIR,
    context: &str,
) -> Result<fullmag_ir::DynamicsIR> {
    study
        .optional_dynamics()
        .cloned()
        .with_context(|| format!("{context} requires explicit LLG dynamics"))
}

fn payload_field_is_set(payload: &BTreeMap<String, Value>, field: &str) -> bool {
    payload.get(field).is_some_and(|value| match value {
        Value::Null => false,
        Value::String(value) => !value.trim().is_empty(),
        _ => true,
    })
}

fn reject_direct_minimizer_llg_payload(
    algorithm: fullmag_ir::RelaxationAlgorithmIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    if algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped {
        return Ok(());
    }
    let rejected = [
        "integrator",
        "solver",
        "fixed_timestep",
        "dt",
        "max_error",
        "max_err",
        "dt_initial",
        "dt_min",
        "dt_max",
        "adaptive_timestep",
        "field_refresh",
        "demag_interval_s",
        "relax_alpha",
    ]
    .into_iter()
    .filter(|field| payload_field_is_set(payload, field))
    .collect::<Vec<_>>();
    if !rejected.is_empty() {
        bail!(
            "relaxation algorithm '{}' is a direct minimizer and rejects LLG-only controls: {}",
            algorithm.as_str(),
            rejected.join(", ")
        );
    }
    Ok(())
}

fn materialize_pipeline_run(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let dynamics = required_study_dynamics(&ir.study, "run pipeline stage")?;
    let sampling = time_evolution_sampling_from(ir.study.sampling());
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_run".to_string());
    let mechanics = ir.study.mechanics().cloned();
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    ir.study = fullmag_ir::StudyIR::TimeEvolution {
        dynamics,
        sampling,
        mechanics,
    };
    // A probe is local to this captured state. Never inherit it from a
    // preceding probe when replaying an ordinary run from a scene.
    ir.problem_meta.runtime_metadata.remove(fullmag_ir::STATIC_FIELD_PROBE_KEY);
    if let Some(request) = payload.get(fullmag_ir::STATIC_FIELD_PROBE_KEY) {
        if payload_f64(payload, "until_seconds")? != Some(0.0) {
            bail!("static_field_probe requires an explicit zero duration");
        }
        ir.problem_meta.runtime_metadata.insert(fullmag_ir::STATIC_FIELD_PROBE_KEY.into(), request.clone());
        *ir.study.sampling_mut() = fullmag_ir::SamplingIR {
            outputs: vec![], table_autosave: None, stage_autosave: None,
        };
    }
    attach_stage_autosave_from_payload(&mut ir, payload, "run")?;
    let until_seconds = resolve_script_until_seconds(
        &ir,
        payload_f64(payload, "until_seconds")?.or(default_until_seconds),
    )?;
    if until_seconds <= 0.0 && !payload.contains_key(fullmag_ir::STATIC_FIELD_PROBE_KEY) {
        bail!("run study pipeline stage requires a positive until_seconds value");
    }
    Ok(ResolvedScriptStage::solver(
        ir,
        until_seconds,
        entrypoint_kind,
    ))
}

#[cfg(test)]
#[test]
fn run_materialization_preserves_texture_monitors_in_native_and_imported_sampling() {
    let monitor: fullmag_ir::OutputIR = serde_json::from_value(serde_json::json!({
        "kind": "texture_monitor", "monitor_id": "texture-run", "name": "texture-run",
        "stage_id": "dynamics", "every_s": 4e-15, "support": {"plane": "xy"},
        "storage_policy": "replayable", "texture_family": "skyrmion", "analysis_device": "cpu"
    })).unwrap();
    let mut base = ProblemIR::bootstrap_example();
    base.study.sampling_mut().outputs.push(monitor.clone());
    let payload: BTreeMap<String, Value> = serde_json::from_value(serde_json::json!({
        "until_seconds": 8e-12
    })).unwrap();
    let mut native = materialize_pipeline_run(&base, &payload, None).unwrap().ir;
    normalize_stage_sampling(&mut native);
    assert!(native.study.sampling().outputs.iter().any(|o|
        matches!(o, fullmag_ir::OutputIR::TextureMonitor(m) if m.monitor_id == "texture-run")));

    let mut imported = materialize_pipeline_run(&ProblemIR::bootstrap_example(), &payload, None).unwrap().ir;
    let captured = serde_json::json!({"outputs": [monitor]});
    let imported_payload = BTreeMap::from([("sampling".into(), captured)]);
    apply_imported_run_capture(&mut imported, &imported_payload).unwrap();
    normalize_stage_sampling(&mut imported);
    assert!(imported.study.sampling().outputs.iter().any(|o|
        matches!(o, fullmag_ir::OutputIR::TextureMonitor(m) if m.monitor_id == "texture-run")));
    assert!(!time_domain_sampling_from(native.study.sampling()).outputs.iter()
        .any(|o| matches!(o, fullmag_ir::OutputIR::TextureMonitor(_))));
}

#[cfg(test)]
#[test]
fn script_imported_run_replays_its_captured_dynamics_and_sampling_after_duration_edit() {
    let base = ProblemIR::bootstrap_example();
    let mut payload: BTreeMap<String, Value> = serde_json::from_value(serde_json::json!({
        "kind": "run",
        "entrypoint_kind": "build",
        "integrator": "rk4",
        "fixed_timestep": "2e-15",
        "demag_interval_s": "5e-12",
        "until_seconds": "8e-12",
        "relax_algorithm": "",
        "torque_tolerance": "",
        "energy_tolerance": "",
        "max_steps": "",
        "sampling": {"outputs": [{"kind": "scalar", "name": "E_total", "every_seconds": 1e-12}]},
        "spin_wave_response": null,
    }))
    .unwrap();
    let magnet = &base.magnets[0];
    let object_id = magnet.object_id.as_ref().unwrap_or(&magnet.name);
    payload.insert("gilbert_damping_by_object".into(), serde_json::json!({(object_id): 1.0}));
    let materialize = |source: &str, payload: &BTreeMap<String, Value>| {
        materialize_pipeline_primitive(
            &mut base.clone(),
            &ScriptAntennaAuthoringInventory::default(),
            "run",
            Some(source),
            payload,
            None,
        )
    };
    assert!(materialize("ui_authored", &payload).is_err());
    let stage = materialize("script_imported", &payload).unwrap().unwrap();
    assert_eq!(stage.ir.materials.iter().find(|m| m.name == magnet.material).unwrap().damping, 1.0);
    assert_ne!(base.materials.iter().find(|m| m.name == magnet.material).unwrap().damping, 1.0);
    let mut invalid = payload.clone();
    invalid.insert("gilbert_damping_by_object".into(), serde_json::json!({"unknown-magnet": 1.0}));
    assert!(materialize("script_imported", &invalid).is_err());
    assert_eq!(stage.until_seconds, 8e-12);
    let fullmag_ir::StudyIR::TimeEvolution {
        dynamics, sampling, ..
    } = &stage.ir.study
    else {
        panic!("expected an imported Run");
    };
    let fullmag_ir::DynamicsIR::Llg {
        integrator,
        fixed_timestep,
        adaptive_timestep,
        field_refresh,
        ..
    } = dynamics
    else {
        panic!("expected LLG dynamics");
    };
    assert_eq!(integrator, "rk4");
    assert_eq!(*fixed_timestep, Some(2e-15));
    assert!(adaptive_timestep.is_none());
    assert_eq!(
        field_refresh
            .as_ref()
            .and_then(|refresh| refresh.demag_interval_s),
        Some(5e-12)
    );
    assert!(matches!(sampling.outputs.as_slice(),
        [OutputIR::Scalar { name, every_seconds, .. }] if name == "E_total" && *every_seconds == 1e-12
    ));
    let mut malformed = payload.clone();
    malformed.insert("fixed_timestep".into(), Value::String("NaN".into()));
    assert!(materialize("script_imported", &malformed).is_err());
    malformed = payload.clone();
    malformed.insert("unknown_solver_control".into(), Value::Bool(true));
    assert!(materialize("script_imported", &malformed).is_err());
    malformed = payload.clone();
    malformed.insert("integrator".into(), serde_json::json!({"bad": "rk4"}));
    assert!(materialize("script_imported", &malformed).is_err());
    let mut unsupported = payload;
    unsupported.insert(
        "relax_algorithm".into(),
        Value::String("nonlinear_cg".into()),
    );
    assert!(materialize("script_imported", &unsupported).is_err());
}

#[cfg(test)]
#[test]
fn static_field_probe_is_local_to_one_zero_duration_stage() {
    let base = ProblemIR::bootstrap_example();
    let payload: BTreeMap<String, Value> = serde_json::from_value(serde_json::json!({
        "kind":"run", "until_seconds":"0", "static_field_probe":{"quantity":"H_eff"}
    })).unwrap();
    let stage = materialize_pipeline_run(&base, &payload, None).unwrap();
    assert_eq!(stage.until_seconds, 0.0);
    assert_eq!(resolve_script_until_seconds(&stage.ir, None).unwrap(), 0.0);
    assert!(resolve_script_until_seconds(&stage.ir, Some(1e-9)).is_err());
    assert!(stage.ir.study.sampling().outputs.is_empty());
    let mut regular = BTreeMap::from([("until_seconds".into(), serde_json::json!(0.0))]);
    assert!(materialize_pipeline_run(&stage.ir, &regular, None).is_err());
    regular.insert("until_seconds".into(), serde_json::json!(1e-12));
    let next = materialize_pipeline_run(&stage.ir, &regular, None).unwrap();
    assert_eq!(next.until_seconds, 1e-12);
    assert_eq!(next.ir.static_field_probe().unwrap(), None);
}

#[cfg(test)]
#[test]
fn script_imported_run_preserves_each_adaptive_snapshot_and_explicit_clear() {
    let mut base = ProblemIR::bootstrap_example();
    let mut last_payload = BTreeMap::new();
    for (atol, initial, max) in [(1e-5, 1e-14, 1e-12), (1e-7, 2e-15, 2e-13)] {
        let policy = serde_json::json!({
            "tolerance_mode":"max_error", "atol":atol, "rtol":0.0,
            "dt_initial":initial,"dt_min":1e-18,"dt_max":max,
            "safety":0.9,"growth_limit":2.0,"shrink_limit":0.2
        });
        let payload: BTreeMap<String, Value> = serde_json::from_value(serde_json::json!({
            "kind":"run", "entrypoint_kind":"build", "integrator":"rk45",
            "fixed_timestep":"", "adaptive_timestep":policy, "until_seconds":"3e-11"
        }))
        .unwrap();
        let stage = materialize_pipeline_primitive(
            &mut base,
            &ScriptAntennaAuthoringInventory::default(),
            "run",
            Some("script_imported"),
            &payload,
            None,
        )
        .unwrap()
        .unwrap();
        let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = &stage.ir.study else {
            panic!("Run expected");
        };
        let fullmag_ir::DynamicsIR::Llg {
            adaptive_timestep,
            fixed_timestep,
            ..
        } = dynamics
        else {
            panic!("expected LLG dynamics");
        };
        assert_eq!(
            *adaptive_timestep,
            Some(serde_json::from_value(policy).unwrap())
        );
        assert!(fixed_timestep.is_none());
        assert_eq!(stage.until_seconds, 3e-11);
        base = stage.ir;
        last_payload = payload;
    }
    for value in [
        Value::String("invalid".into()),
        serde_json::json!({"atol":-1}),
        {
            let mut value = last_payload["adaptive_timestep"].clone();
            value["atol"] = serde_json::json!(-1);
            value
        },
        {
            let mut value = last_payload["adaptive_timestep"].clone();
            value["unknown_control"] = serde_json::json!(1);
            value
        },
    ] {
        let mut payload = last_payload.clone();
        payload.insert("adaptive_timestep".into(), value);
        assert!(materialize_pipeline_primitive(
            &mut base.clone(),
            &ScriptAntennaAuthoringInventory::default(),
            "run",
            Some("script_imported"),
            &payload,
            None
        )
        .is_err());
    }
    let mut conflict = last_payload.clone();
    conflict.insert("fixed_timestep".into(), serde_json::json!(1e-15));
    assert!(materialize_pipeline_primitive(
        &mut base.clone(),
        &ScriptAntennaAuthoringInventory::default(),
        "run",
        Some("script_imported"),
        &conflict,
        None
    )
    .is_err());
    let mut missing = last_payload.clone();
    missing.remove("adaptive_timestep");
    let error = materialize_pipeline_primitive(&mut base.clone(),
        &ScriptAntennaAuthoringInventory::default(), "run", Some("script_imported"), &missing, None).unwrap_err();
    assert!(error.to_string().contains("export the source script again"));
    last_payload.insert("adaptive_timestep".into(), Value::Null);
    let stage = materialize_pipeline_primitive(
        &mut base,
        &ScriptAntennaAuthoringInventory::default(),
        "run",
        Some("script_imported"),
        &last_payload,
        None,
    )
    .unwrap()
    .unwrap();
    let fullmag_ir::StudyIR::TimeEvolution { dynamics, .. } = stage.ir.study else {
        panic!("Run expected");
    };
    let fullmag_ir::DynamicsIR::Llg {
        adaptive_timestep, ..
    } = dynamics
    else {
        panic!("expected LLG dynamics");
    };
    assert!(adaptive_timestep.is_none());
}

fn validate_pipeline_run_primitive_payload(
    payload: &BTreeMap<String, Value>,
    script_imported: bool,
) -> Result<()> {
    let unsupported = payload
        .keys()
        .filter(|key| {
            let key = key.as_str();
            let run_fields = matches!(
                key,
                "entrypoint_kind"
                    | "kind"
                    | "stage_id"
                    | "until_seconds"
                    | fullmag_ir::STATIC_FIELD_PROBE_KEY
                    | "output_every_seconds"
                    | "autosave"
                    | MAGNETIZATION_ASSIGNMENTS_KEY
                    | STAGE_MAGNETIZATION_ASSIGNMENTS_KEY
            );
            let imported_fields = script_imported
                && (matches!(
                    key,
                    "integrator"
                        | "fixed_timestep"
                        | "adaptive_timestep"
                        | "demag_interval_s"
                        | "sampling"
                        | "spin_wave_response"
                        | "gilbert_damping_by_object"
                        | "external_field"
                ) || (matches!(
                    key,
                    "relax_algorithm" | "torque_tolerance" | "energy_tolerance" | "max_steps"
                ) && !payload_field_is_set(payload, key)));
            !run_fields && !imported_fields
        })
        .cloned()
        .collect::<Vec<_>>();
    if !unsupported.is_empty() {
        bail!(
            "run pipeline stage accepts only until_seconds; configure solver, table_autosave, autosave, and fft_response independently (unsupported: {})",
            unsupported.join(", ")
        );
    }
    Ok(())
}

/// Resolve object-scoped damping on the isolated Run IR. Objects sharing a
/// material must still agree on that material's effective Gilbert damping.
fn apply_run_damping(ir: &mut ProblemIR, value: &Value) -> Result<()> {
    let mut overrides: BTreeMap<String, f64> = serde_json::from_value(value.clone())
        .context("gilbert_damping_by_object must map magnetic object IDs to numbers")?;
    let mut effective = BTreeMap::new();
    for magnet in &ir.magnets {
        let id = magnet.object_id.as_ref().unwrap_or(&magnet.name);
        let material = ir.materials.iter().find(|item| item.name == magnet.material)
            .with_context(|| format!("missing material for magnetic object {id}"))?;
        let damping = overrides.remove(id).unwrap_or(material.damping);
        if !damping.is_finite() || damping < 0.0 {
            bail!("invalid Gilbert damping for magnetic object {id}");
        }
        if effective.insert(magnet.material.as_str(), damping).is_some_and(|prior| prior != damping) {
            bail!("conflicting run damping for objects sharing material {}", material.name);
        }
    }
    if let Some(id) = overrides.keys().next() {
        bail!("unknown magnetic object in run damping: {id}");
    }
    for material in &mut ir.materials {
        if let Some(damping) = effective.get(material.name.as_str()) {
            material.damping = *damping;
        }
    }
    Ok(())
}

/// Imported Python Run nodes carry the solver and output snapshot that was
/// captured for that particular Run. Preserve it on Scene-based re-execution.
fn apply_imported_run_capture(ir: &mut ProblemIR, payload: &BTreeMap<String, Value>) -> Result<()> {
    if let Some(value) = payload.get("gilbert_damping_by_object") {
        apply_run_damping(ir, value)?;
    }
    let fullmag_ir::StudyIR::TimeEvolution {
        dynamics, sampling, ..
    } = &mut ir.study
    else {
        bail!("script-imported Run did not materialize a time-evolution stage");
    };
    let (integrator, fixed_timestep, adaptive_timestep, field_refresh) = match dynamics {
        fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep,
            field_refresh,
            ..
        } => (integrator, fixed_timestep, adaptive_timestep, Some(field_refresh)),
        fullmag_ir::DynamicsIR::Llb {
            integrator,
            fixed_timestep,
            adaptive_timestep,
            ..
        } => (integrator, fixed_timestep, adaptive_timestep, None),
    };
    if let Some(value) = payload_string_value(payload.get("integrator"), "integrator")? {
        *integrator = value;
    }
    if payload.contains_key("fixed_timestep") {
        *fixed_timestep = payload_f64(payload, "fixed_timestep")?;
        if fixed_timestep.is_some() && !payload.contains_key("adaptive_timestep") {
            *adaptive_timestep = None;
        }
    }
    if let Some(value) = payload.get("adaptive_timestep") {
        *adaptive_timestep = decode_adaptive_timestep_snapshot(value, "script-imported Run")?;
    } else if fixed_timestep.is_none()
        && (adaptive_timestep.is_some()
            || matches!(integrator.as_str(), "auto" | "rk23" | "rk45" | "coupled_imex_ark2"))
    {
        bail!("script-imported adaptive Run lacks its adaptive_timestep snapshot; export the source script again");
    }
    if payload.contains_key("demag_interval_s") {
        let parsed = payload_f64(payload, "demag_interval_s")?.map(|interval| {
            fullmag_ir::FieldRefreshPolicyIR {
                demag_interval_s: Some(interval),
            }
        });
        if let Some(field_refresh) = field_refresh {
            *field_refresh = parsed;
        } else if parsed.is_some() {
            bail!("script-imported LLB Run does not support demag_interval_s field_refresh override");
        }
    }
    if let Some(value) = payload.get("sampling").filter(|value| !value.is_null()) {
        let mut captured: fullmag_ir::SamplingIR = serde_json::from_value(value.clone())
            .context("script-imported Run sampling is invalid")?;
        captured.stage_autosave = sampling.stage_autosave.clone();
        *sampling = time_evolution_sampling_from(&captured);
    }
    if let Some(value) = payload.get("spin_wave_response") {
        let metadata = &mut ir.problem_meta.runtime_metadata;
        match value {
            Value::Null => { metadata.remove("spin_wave_response"); }
            Value::Object(_) => { metadata.insert("spin_wave_response".into(), value.clone()); }
            _ => bail!("script-imported Run spin_wave_response must be an object"),
        }
    }
    ir.validate_before_execution_profile_binding()
        .map_err(|errors| anyhow::anyhow!(
            "script-imported Run IR validation failed: {}", errors.join("; ")
        ))?;
    Ok(())
}

#[doc(hidden)]
pub fn materialize_pipeline_relax(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut sampling = time_domain_sampling_from(ir.study.sampling());
    if let Some(value) = payload.get("table_autosave") {
        let table: TableAutosaveIR = serde_json::from_value(value.clone())
            .context("relax stage table_autosave is invalid")?;
        if table.accepted_step_cadence().is_none() {
            bail!("relax stage table_autosave must use a positive every_steps cadence");
        }
        if table.quantities.is_empty() {
            bail!("relax stage table_autosave quantities must not be empty");
        }
        sampling.table_autosave = Some(table);
    }
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_relax".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    let algorithm = payload_relaxation_algorithm(payload)?
        .unwrap_or(fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped);
    reject_direct_minimizer_llg_payload(algorithm, payload)?;
    let dynamics = if algorithm == fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped {
        let mut dynamics = required_study_dynamics(&ir.study, "LLG relaxation pipeline stage")?;
        apply_relax_dynamics_overrides(&mut dynamics, payload)?;
        apply_relax_alpha(&mut ir, payload)?;
        Some(dynamics)
    } else {
        None
    };
    let mechanics = ir.study.mechanics().cloned();
    ir.study = fullmag_ir::StudyIR::Relaxation {
        algorithm,
        dynamics,
        stop: payload_relax_stop(payload, true)?,
        sampling,
        mechanics,
    };
    attach_stage_autosave_from_payload(&mut ir, payload, "relax")?;
    ir.validate_before_execution_profile_binding()
        .map_err(|errors| anyhow::anyhow!(
            "relax stage IR validation failed: {}", errors.join("; ")
        ))?;
    let until_seconds = resolve_script_until_seconds(&ir, None)?;
    Ok(ResolvedScriptStage::solver(
        ir,
        until_seconds,
        entrypoint_kind,
    ))
}

fn attach_stage_autosave_from_payload(
    ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
    stage_kind: &str,
) -> Result<()> {
    let Some(value) = payload.get("autosave") else {
        ir.study.sampling_mut().stage_autosave = None;
        return Ok(());
    };
    let policy: fullmag_ir::StageAutosaveIR = serde_json::from_value(value.clone())
        .with_context(|| format!("{stage_kind} stage autosave payload is invalid"))?;
    policy.validate_for_study(&ir.study).map_err(|errors| {
        anyhow::anyhow!(
            "{stage_kind} stage autosave validation failed: {}",
            errors.join("; ")
        )
    })?;
    ir.study.sampling_mut().stage_autosave = Some(policy);
    Ok(())
}

#[doc(hidden)]
pub fn materialize_pipeline_eigenmodes(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut dynamics = required_study_dynamics(&ir.study, "eigenmodes pipeline stage")?;
    apply_dynamics_overrides(&mut dynamics, payload)?;
    let sampling = ir.study.sampling().clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_eigenmodes".to_string());
    let current_eigen = match &base_ir.study {
        fullmag_ir::StudyIR::Eigenmodes {
            operator,
            count,
            target,
            equilibrium,
            k_sampling,
            normalization,
            damping_policy,
            spin_wave_bc,
            ..
        } => Some((
            operator.clone(),
            *count,
            target.clone(),
            equilibrium.clone(),
            k_sampling.clone(),
            *normalization,
            *damping_policy,
            spin_wave_bc.clone(),
        )),
        _ => None,
    };
    let default_count = current_eigen
        .as_ref()
        .map(|current| current.1)
        .unwrap_or(10);
    let default_target = current_eigen
        .as_ref()
        .map(|current| current.2.clone())
        .unwrap_or(fullmag_ir::EigenTargetIR::Lowest);
    let default_equilibrium = current_eigen
        .as_ref()
        .map(|current| current.3.clone())
        .unwrap_or(fullmag_ir::EquilibriumSourceIR::RelaxedInitialState);
    let default_normalization = current_eigen
        .as_ref()
        .map(|current| current.5)
        .unwrap_or(fullmag_ir::EigenNormalizationIR::UnitL2);
    let default_damping_policy = current_eigen
        .as_ref()
        .map(|current| current.6)
        .unwrap_or(fullmag_ir::EigenDampingPolicyIR::Ignore);
    let default_spin_wave_bc = current_eigen
        .as_ref()
        .map(|current| current.7.clone())
        .unwrap_or_default();
    let default_operator = current_eigen
        .as_ref()
        .map(|current| current.0.kind)
        .unwrap_or(fullmag_ir::EigenOperatorIR::LinearizedLlg);
    let bias_field_sweep = match &base_ir.study {
        fullmag_ir::StudyIR::Eigenmodes {
            bias_field_sweep, ..
        } => bias_field_sweep.clone(),
        _ => None,
    };
    let default_magnetostatic_bc = match &base_ir.study {
        fullmag_ir::StudyIR::Eigenmodes {
            magnetostatic_bc, ..
        } => *magnetostatic_bc,
        _ => fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
    };
    let solver_policy_keys = [
        "eigen_solver_rtol",
        "eigen_solver_max_outer_iterations",
        "eigen_solver_max_linear_iterations",
    ];
    let has_solver_policy_overrides = solver_policy_keys
        .iter()
        .any(|key| payload.contains_key(*key));
    if has_solver_policy_overrides {
        // Missing keys inherit legacy base metadata. Present null/blank values
        // are explicit clears, matching the script builder's stage overrides.
        let base_solver_policy = if solver_policy_keys
            .iter()
            .any(|key| !payload.contains_key(*key))
        {
            ir.problem_meta
                .runtime_metadata
                .get("modal_solver_policy")
                .cloned()
                .map(serde_json::from_value::<fullmag_ir::FemEigenSolverPolicyIR>)
                .transpose()
                .context("invalid base runtime_metadata.modal_solver_policy")?
        } else {
            None
        };
        let residual_tolerance = if payload.contains_key("eigen_solver_rtol") {
            payload_f64(payload, "eigen_solver_rtol")?
        } else {
            base_solver_policy
                .as_ref()
                .and_then(|policy| policy.residual_tolerance)
        };
        let max_outer_iterations = if payload.contains_key("eigen_solver_max_outer_iterations") {
            payload_u32(payload, "eigen_solver_max_outer_iterations")?
        } else {
            base_solver_policy
                .as_ref()
                .and_then(|policy| policy.max_outer_iterations)
        };
        let max_linear_iterations = if payload.contains_key("eigen_solver_max_linear_iterations") {
            payload_u32(payload, "eigen_solver_max_linear_iterations")?
        } else {
            base_solver_policy
                .as_ref()
                .and_then(|policy| policy.max_linear_iterations)
        };
        if residual_tolerance.is_some_and(|rtol| !rtol.is_finite() || rtol <= 0.0) {
            bail!("eigen_solver_rtol must be finite and positive");
        }
        for (key, value) in [
            ("eigen_solver_max_outer_iterations", max_outer_iterations),
            ("eigen_solver_max_linear_iterations", max_linear_iterations),
        ] {
            if value == Some(0) {
                bail!("{key} must be positive");
            }
            if value.is_some_and(|iterations| iterations > i32::MAX as u32) {
                bail!("{key} must fit the native signed iteration limit");
            }
        }
        let solver_policy = fullmag_ir::FemEigenSolverPolicyIR {
            residual_tolerance,
            max_outer_iterations,
            max_linear_iterations,
        };
        if solver_policy.residual_tolerance.is_none()
            && solver_policy.max_outer_iterations.is_none()
            && solver_policy.max_linear_iterations.is_none()
        {
            ir.problem_meta
                .runtime_metadata
                .remove("modal_solver_policy");
        } else {
            let value = serde_json::to_value(solver_policy)
                .context("failed to serialize pipeline modal solver policy")?;
            ir.problem_meta
                .runtime_metadata
                .insert("modal_solver_policy".to_string(), value);
        }
    }
    let count = payload_u32(payload, "eigen_count")?.unwrap_or(default_count);
    let include_demag = payload_bool(payload, "eigen_include_demag")?.unwrap_or_else(|| {
        current_eigen
            .as_ref()
            .map(|current| current.0.include_demag)
            .unwrap_or(true)
    });

    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    let magnetostatic_bc = payload_eigen_magnetostatic_bc(payload, default_magnetostatic_bc)?;
    let k_sampling = payload_k_sampling(
        payload,
        current_eigen.as_ref().and_then(|current| current.4.clone()),
    )?;
    let mut sampling = eigen_sampling_from(&sampling, count);
    // Scene-authored modal dispersion requests its own result, even when the
    // workspace IR comes from a Relax stage with no frequency-domain outputs.
    if payload.get("eigen_calculation_mode").and_then(Value::as_str) == Some("dispersion_modal")
        && matches!(
            k_sampling.as_ref(),
            Some(fullmag_ir::KSamplingIR::Path { points, .. })
                if points.iter().any(|point| point.k_vector != [0.0; 3])
        )
        && !sampling
            .outputs
            .iter()
            .any(|output| matches!(output, fullmag_ir::OutputIR::DispersionCurve { .. }))
    {
        sampling.outputs.push(fullmag_ir::OutputIR::DispersionCurve {
            name: "dispersion".to_string(),
            include_branch_table: true,
        });
    }
    if matches!(
        magnetostatic_bc,
        fullmag_ir::MagnetostaticBoundaryConditionIR::PeriodicAirboxK0
            | fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0
    ) && !sampling
        .outputs
        .iter()
        .any(|output| matches!(output, fullmag_ir::OutputIR::EigenMode { .. }))
    {
        sampling.outputs.push(fullmag_ir::OutputIR::EigenMode {
            field: "mode".to_string(),
            all_modes: true,
            indices: Vec::new(),
            branches: Vec::new(),
            sample_selector: None,
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        });
    }
    ir.study = fullmag_ir::StudyIR::Eigenmodes {
        dynamics,
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: payload_eigen_operator(payload, default_operator)?,
            include_demag,
        },
        count,
        target: payload_eigen_target(payload, default_target)?,
        equilibrium: payload_equilibrium_source(payload, default_equilibrium)?,
        k_sampling,
        bias_field_sweep,
        normalization: payload_eigen_normalization(payload)?.unwrap_or(default_normalization),
        damping_policy: payload_eigen_damping_policy(payload)?.unwrap_or(default_damping_policy),
        spin_wave_bc: payload_spin_wave_bc(payload)?.unwrap_or(default_spin_wave_bc),
        magnetostatic_bc,
        sampling,
        mode_tracking: None,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
    };

    Ok(ResolvedScriptStage::solver(ir, 0.0, entrypoint_kind))
}

fn decode_adaptive_timestep_snapshot(
    value: &Value,
    context: &str,
) -> Result<Option<fullmag_ir::AdaptiveTimeStepIR>> {
    if let Some(object) = value.as_object() {
        for key in object.keys() {
            if !matches!(
                key.as_str(),
                "tolerance_mode"
                    | "atol"
                    | "rtol"
                    | "dt_initial"
                    | "dt_min"
                    | "dt_max"
                    | "safety"
                    | "growth_limit"
                    | "shrink_limit"
                    | "max_spin_rotation"
                    | "norm_tolerance"
            ) {
                bail!("{context} adaptive_timestep has unknown field: {key}");
            }
        }
    }
    serde_json::from_value(value.clone())
        .with_context(|| format!("{context} adaptive_timestep is invalid"))
}

fn validate_spectral_stage_kind(payload: &BTreeMap<String, Value>, stage_kind: &str) -> Result<()> {
    if let Some(kind) = payload.get("kind") {
        let authored_kind = kind
            .as_str()
            .context("spectral study stage kind must be a string")?;
        if authored_kind != stage_kind {
            bail!("spectral stage payload kind '{authored_kind}' does not match '{stage_kind}'");
        }
    }
    Ok(())
}

pub(crate) fn apply_spectral_dynamics_overrides(
    dynamics: &mut fullmag_ir::DynamicsIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    if payload_field_is_set(payload, "integrator") && payload_string(payload, "integrator").is_none() {
        bail!("spectral stage integrator must be a string");
    }
    apply_dynamics_overrides(dynamics, payload)?;
    let (fixed_timestep, adaptive_timestep) = match dynamics {
        fullmag_ir::DynamicsIR::Llg {
            fixed_timestep,
            adaptive_timestep,
            ..
        }
        | fullmag_ir::DynamicsIR::Llb {
            fixed_timestep,
            adaptive_timestep,
            ..
        } => (fixed_timestep, adaptive_timestep),
    };
    if let Some(value) = payload.get("adaptive_timestep") {
        *adaptive_timestep = decode_adaptive_timestep_snapshot(value, "spectral stage")?;
        if adaptive_timestep.is_some() {
            if payload_field_is_set(payload, "fixed_timestep") {
                bail!("spectral stage cannot combine fixed_timestep and adaptive_timestep");
            }
            *fixed_timestep = None;
        }
    } else if payload.contains_key("fixed_timestep") && fixed_timestep.is_some() {
        *adaptive_timestep = None;
    }
    Ok(())
}

pub(crate) fn parse_nonlinear_orbit_payload(
    payload: &BTreeMap<String, Value>,
) -> Result<fullmag_ir::NonlinearOrbitParametersIR> {
    use fullmag_ir::{
        AutoOscillatorParametersIR, NonlinearOrbitMethodIR, NonlinearOrbitParametersIR,
        NonlinearOrbitRegimeIR,
    };

    validate_spectral_stage_kind(payload, "nonlinear_dispersion")?;
    const ORBIT_FIELDS: &[&str] = &[
        "kind", "entrypoint_kind", "stage_id", "integrator", "fixed_timestep", "adaptive_timestep",
        "magnetization_assignments", "wait_for_solve", "interactive_session_requested",
        "method", "regime", "waveguide", "seed_angle_rad", "frequency_seed_rad_s", "action_target_j_s",
        "driven_response", "auto_oscillator", "harmonics", "phase_samples", "validation_samples", "output_phase_count",
        "llg_residual_rtol",
    ];
    for key in payload.keys() {
        if !ORBIT_FIELDS.contains(&key.as_str()) {
            bail!("unsupported nonlinear_dispersion payload field '{key}'");
        }
    }

    let regime = payload
        .get("regime")
        .cloned()
        .map(serde_json::from_value)
        .transpose()?
        .unwrap_or(NonlinearOrbitRegimeIR::ConservativeNnm);
    let (seed_angle_rad, frequency_seed_rad_s) = match regime {
        NonlinearOrbitRegimeIR::ConservativeNnm => (
            payload_f64(payload, "seed_angle_rad")?
                .context("nonlinear_dispersion requires seed_angle_rad")?,
            payload_f64(payload, "frequency_seed_rad_s")?
                .context("nonlinear_dispersion requires frequency_seed_rad_s")?,
        ),
        NonlinearOrbitRegimeIR::DrivenFrc => {
            for field in ["seed_angle_rad", "frequency_seed_rad_s", "action_target_j_s", "waveguide", "auto_oscillator"] {
                if payload_field_is_set(payload, field) {
                    bail!("driven_frc does not accept nonlinear_dispersion field '{field}'");
                }
            }
            (0.0, 0.0)
        }
        NonlinearOrbitRegimeIR::AutoOscillator => {
            for field in ["waveguide", "action_target_j_s", "driven_response"] {
                if payload_field_is_set(payload, field) {
                    bail!("auto_oscillator does not accept nonlinear_dispersion field '{field}'");
                }
            }
            (
                payload_f64(payload, "seed_angle_rad")?
                    .context("auto_oscillator requires seed_angle_rad")?,
                payload_f64(payload, "frequency_seed_rad_s")?
                    .context("auto_oscillator requires frequency_seed_rad_s")?,
            )
        }
    };
    let orbit = NonlinearOrbitParametersIR {
        method: payload.get("method").cloned().map(serde_json::from_value)
            .transpose()?.unwrap_or(NonlinearOrbitMethodIR::HbmS2),
        regime,
        waveguide: payload
            .get("waveguide")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .flatten(),
        driven_response: payload
            .get("driven_response")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .context("invalid nonlinear_dispersion driven_response")?
            .flatten(),
        auto_oscillator: payload
            .get("auto_oscillator")
            .cloned()
            .map(serde_json::from_value::<Option<AutoOscillatorParametersIR>>)
            .transpose()
            .context("invalid nonlinear_dispersion auto_oscillator")?
            .flatten()
            .map(Box::new),
        seed_angle_rad,
        frequency_seed_rad_s,
        action_target_j_s: payload_f64(payload, "action_target_j_s")?,
        harmonics: payload_u32(payload, "harmonics")?.unwrap_or(8),
        phase_samples: payload_u32(payload, "phase_samples")?,
        validation_samples: payload_u32(payload, "validation_samples")?,
        output_phase_count: payload_u32(payload, "output_phase_count")?.unwrap_or(64),
        llg_residual_rtol: payload_f64(payload, "llg_residual_rtol")?.unwrap_or(1e-8),
    };
    orbit.validate().map_err(|errors| anyhow::anyhow!("{}", errors.join("; ")))?;
    Ok(orbit)
}

const SPECTRAL_STAGE_COMMON_FIELDS: &[&str] = &[
    "kind",
    "stage_id",
    "entrypoint_kind",
    "integrator",
    "fixed_timestep",
    "adaptive_timestep",
    "magnetization_assignments",
    "wait_for_solve",
    "interactive_session_requested",
    "equilibrium_mechanics",
];

fn parse_spectral_stage_parameters<T>(
    payload: &BTreeMap<String, Value>,
    stage_kind: &str,
    parameter_fields: &[&str],
) -> Result<T>
where
    T: serde::de::DeserializeOwned,
{
    validate_spectral_stage_kind(payload, stage_kind)?;
    for key in payload.keys() {
        if !SPECTRAL_STAGE_COMMON_FIELDS.contains(&key.as_str())
            && !parameter_fields.contains(&key.as_str())
        {
            bail!("unsupported {stage_kind} payload field '{key}'");
        }
    }
    let parameters = Value::Object(
        payload
            .iter()
            .filter(|(key, _)| parameter_fields.contains(&key.as_str()))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    serde_json::from_value(parameters)
        .with_context(|| format!("invalid {stage_kind} study parameters"))
}

pub(crate) fn parse_floquet_stability_payload(
    payload: &BTreeMap<String, Value>,
) -> Result<fullmag_ir::FloquetStabilityParametersIR> {
    if payload.contains_key("equilibrium_mechanics") {
        bail!("equilibrium_mechanics is only supported by dispersive_nep stages");
    }
    const FIELDS: &[&str] = &[
        "orbit_stage_id",
        "orbit_method",
        "arc_step_selector",
        "modulation_q_grid",
        "hill_harmonics",
        "num_exponents",
        "goldstone_multiplier_tol",
    ];
    let parameters: fullmag_ir::FloquetStabilityParametersIR =
        parse_spectral_stage_parameters(payload, "floquet_stability", FIELDS)?;
    parameters
        .validate()
        .map_err(|errors| anyhow::anyhow!("{}", errors.join("; ")))?;
    Ok(parameters)
}

pub(crate) fn parse_dispersive_nep_payload(
    payload: &BTreeMap<String, Value>,
) -> Result<fullmag_ir::DispersiveNepParametersIR> {
    const FIELDS: &[&str] = &[
        "equilibrium_source",
        "frequency_min_hz",
        "frequency_max_hz",
        "k_vector",
        "provider",
        "engine",
        "max_candidates",
        "backward_error_tol",
        "min_magnetic_participation",
    ];
    let parameters: fullmag_ir::DispersiveNepParametersIR =
        parse_spectral_stage_parameters(payload, "dispersive_nep", FIELDS)?;
    parameters
        .validate()
        .map_err(|errors| anyhow::anyhow!("{}", errors.join("; ")))?;
    Ok(parameters)
}

pub(crate) fn parse_dispersive_nep_equilibrium_mechanics(
    payload: &BTreeMap<String, Value>,
    parameters: &fullmag_ir::DispersiveNepParametersIR,
) -> Result<Option<fullmag_ir::EquilibriumMechanicalStateIR>> {
    let Some(value) = payload.get("equilibrium_mechanics") else {
        return Ok(None);
    };
    if parameters.equilibrium_source != fullmag_ir::DispersiveNepEquilibriumIR::Provided {
        bail!("dispersive_nep equilibrium_mechanics payload is only valid with equilibrium_source='provided'");
    }
    let object = value
        .as_object()
        .context("dispersive_nep equilibrium_mechanics must be an object")?;
    const ALLOWED: &[&str] = &[
        "u0_tensor_id",
        "u0_sha256",
        "eps0_tensor_id",
        "elastic_residual_norm",
    ];
    if let Some(key) = object.keys().find(|key| !ALLOWED.contains(&key.as_str())) {
        bail!("unsupported dispersive_nep equilibrium_mechanics field '{key}'");
    }
    let equilibrium: fullmag_ir::EquilibriumMechanicalStateIR =
        serde_json::from_value(value.clone())
            .context("invalid dispersive_nep equilibrium_mechanics")?;
    if equilibrium
        .u0_sha256
        .as_deref()
        .is_none_or(|sha256| sha256.trim().is_empty())
    {
        bail!("dispersive_nep equilibrium_source='provided' requires equilibrium_mechanics with a pinned u0_sha256");
    }
    Ok(Some(equilibrium))
}

fn non_sampled_study_sampling() -> fullmag_ir::SamplingIR {
    fullmag_ir::SamplingIR {
        outputs: Vec::new(),
        table_autosave: None,
        stage_autosave: None,
    }
}

fn materialize_pipeline_floquet_stability(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut dynamics = required_study_dynamics(&ir.study, "floquet stability pipeline stage")?;
    apply_spectral_dynamics_overrides(&mut dynamics, payload)?;
    let stability = parse_floquet_stability_payload(payload)?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_floquet_stability".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    ir.study = fullmag_ir::StudyIR::FloquetStability {
        dynamics,
        stability,
        sampling: non_sampled_study_sampling(),
    };
    Ok(ResolvedScriptStage::solver(ir, 0.0, entrypoint_kind))
}

fn materialize_pipeline_dispersive_nep(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut dynamics = required_study_dynamics(&ir.study, "dispersive NEP pipeline stage")?;
    apply_spectral_dynamics_overrides(&mut dynamics, payload)?;
    let nep = parse_dispersive_nep_payload(payload)?;
    if let Some(equilibrium) =
        parse_dispersive_nep_equilibrium_mechanics(payload, &nep)?
    {
        ir.equilibrium_mechanical_state = Some(equilibrium);
    }
    if nep.equilibrium_source == fullmag_ir::DispersiveNepEquilibriumIR::Provided
        && ir
            .equilibrium_mechanical_state
            .as_ref()
            .and_then(|state| state.u0_sha256.as_deref())
            .is_none_or(|sha256| sha256.trim().is_empty())
    {
        bail!("dispersive_nep equilibrium_source='provided' requires a top-level pinned equilibrium_mechanical_state.u0_sha256");
    }
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_dispersive_nep".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    ir.study = fullmag_ir::StudyIR::DispersiveNep {
        dynamics,
        nep,
        sampling: non_sampled_study_sampling(),
    };
    Ok(ResolvedScriptStage::solver(ir, 0.0, entrypoint_kind))
}

fn materialize_pipeline_nonlinear_dispersion(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut dynamics = required_study_dynamics(&ir.study, "nonlinear dispersion pipeline stage")?;
    apply_spectral_dynamics_overrides(&mut dynamics, payload)?;
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_nonlinear_dispersion".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    ir.study = fullmag_ir::StudyIR::NonlinearDispersion {
        dynamics,
        orbit: parse_nonlinear_orbit_payload(payload)?,
        sampling: non_sampled_study_sampling(),
    };
    Ok(ResolvedScriptStage::solver(ir, 0.0, entrypoint_kind))
}

fn materialize_pipeline_frequency_response(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let mut dynamics = required_study_dynamics(&ir.study, "frequency-response pipeline stage")?;
    apply_dynamics_overrides(&mut dynamics, payload)?;
    let sampling = ir.study.sampling().clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_frequency_response".to_string());
    let current_frequency = match &base_ir.study {
        fullmag_ir::StudyIR::FrequencyResponse {
            operator,
            equilibrium,
            k_sampling,
            normalization,
            damping_policy,
            spin_wave_bc,
            excitation,
            frequencies_hz,
            ..
        } => Some((
            operator.clone(),
            equilibrium.clone(),
            k_sampling.clone(),
            *normalization,
            *damping_policy,
            spin_wave_bc.clone(),
            excitation.clone(),
            frequencies_hz.clone(),
        )),
        _ => None,
    };
    let include_demag = payload_bool(payload, "frequency_include_demag")?.unwrap_or_else(|| {
        current_frequency
            .as_ref()
            .map(|current| current.0.include_demag)
            .unwrap_or(true)
    });
    let default_equilibrium = current_frequency
        .as_ref()
        .map(|current| current.1.clone())
        .unwrap_or(fullmag_ir::EquilibriumSourceIR::Provided);
    let default_k_sampling = current_frequency
        .as_ref()
        .and_then(|current| current.2.clone());
    let default_normalization = current_frequency
        .as_ref()
        .map(|current| current.3)
        .unwrap_or(fullmag_ir::FrequencyResponseNormalizationIR::UnitL2);
    let default_damping_policy = current_frequency
        .as_ref()
        .map(|current| current.4)
        .unwrap_or(fullmag_ir::EigenDampingPolicyIR::Ignore);
    let default_spin_wave_bc = current_frequency
        .as_ref()
        .map(|current| current.5.clone())
        .unwrap_or_default();
    let default_magnetostatic_bc = match &base_ir.study {
        fullmag_ir::StudyIR::FrequencyResponse {
            magnetostatic_bc, ..
        } => *magnetostatic_bc,
        _ => fullmag_ir::MagnetostaticBoundaryConditionIR::default(),
    };
    let default_excitation = current_frequency
        .as_ref()
        .map(|current| current.6.field_au_per_m)
        .unwrap_or([0.0, 0.0, 1.0]);
    let default_excitation_phase_rad = current_frequency
        .as_ref()
        .map(|current| current.6.phase_rad)
        .unwrap_or(0.0);
    let default_frequencies = current_frequency
        .as_ref()
        .map(|current| current.7.values_hz.clone())
        .unwrap_or_else(|| vec![1.0e9]);
    let default_solver_policy = match &base_ir.study {
        fullmag_ir::StudyIR::FrequencyResponse { solver_policy, .. } => solver_policy.clone(),
        _ => None,
    };

    let frequencies_hz =
        payload_f64_array(payload, "frequency_values_hz")?.unwrap_or(default_frequencies);
    if frequencies_hz.is_empty()
        || frequencies_hz
            .iter()
            .any(|value| !value.is_finite() || *value <= 0.0)
    {
        bail!("study pipeline frequency_response stage requires positive frequency_values_hz");
    }
    let excitation_phase_rad = payload_f64(payload, "frequency_excitation_phase_rad")?
        .unwrap_or(default_excitation_phase_rad);
    if !excitation_phase_rad.is_finite() {
        bail!("study pipeline frequency_response stage requires finite frequency_excitation_phase_rad");
    }

    let frequency_payload = frequency_payload_as_eigen_payload(payload);
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    ir.study = fullmag_ir::StudyIR::FrequencyResponse {
        dynamics,
        operator: fullmag_ir::EigenOperatorConfigIR {
            kind: fullmag_ir::EigenOperatorIR::LinearizedLlg,
            include_demag,
        },
        equilibrium: payload_equilibrium_source(&frequency_payload, default_equilibrium)?,
        k_sampling: payload_k_sampling(&frequency_payload, default_k_sampling)?,
        normalization: payload_frequency_normalization(payload)?.unwrap_or(default_normalization),
        damping_policy: payload_eigen_damping_policy(&frequency_payload)?
            .unwrap_or(default_damping_policy),
        spin_wave_bc: payload_spin_wave_bc(&frequency_payload)?.unwrap_or(default_spin_wave_bc),
        magnetostatic_bc: payload_frequency_magnetostatic_bc(payload)?
            .unwrap_or(default_magnetostatic_bc),
        excitation: fullmag_ir::FrequencyExcitationIR {
            field_au_per_m: payload_vec3(
                payload,
                "frequency_excitation_field_au_per_m",
                default_excitation,
            )?,
            phase_rad: excitation_phase_rad,
            spatial_profile: payload
                .get("frequency_excitation_spatial_profile")
                .filter(|value| !value.is_null())
                .cloned()
                .map(serde_json::from_value::<fullmag_ir::SpatialRfProfileIR>)
                .transpose()
                .map_err(|error| {
                    anyhow::anyhow!("invalid frequency_excitation_spatial_profile: {error}")
                })?,
        },
        frequencies_hz: fullmag_ir::FrequencySweepIR {
            values_hz: frequencies_hz,
        },
        solver_policy: payload_frequency_solver_policy(payload, default_solver_policy)?,
        include_mechanics: false,
        equilibrium_mechanics: None,
        mechanical_damping_policy: None,
        sampling: fullmag_ir::SamplingIR {
            table_autosave: sampling.table_autosave,
            stage_autosave: None,
            outputs: vec![fullmag_ir::OutputIR::FrequencyResponseOutput {
                observable: payload_frequency_observable(payload)?,
            }],
        },
    };

    Ok(ResolvedScriptStage::solver(ir, 0.0, entrypoint_kind))
}

fn frequency_payload_as_eigen_payload(
    payload: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    let mut mapped = payload.clone();
    for (frequency_key, eigen_key) in [
        ("frequency_equilibrium_source", "eigen_equilibrium_source"),
        (
            "frequency_equilibrium_artifact",
            "eigen_equilibrium_artifact",
        ),
        ("frequency_damping_policy", "eigen_damping_policy"),
        ("frequency_k_vector", "eigen_k_vector"),
        ("frequency_spin_wave_bc", "eigen_spin_wave_bc"),
        ("frequency_spin_wave_bc_config", "eigen_spin_wave_bc_config"),
    ] {
        if let Some(value) = payload.get(frequency_key) {
            mapped.insert(eigen_key.to_string(), value.clone());
        }
    }
    mapped
}

fn materialize_pipeline_save_state(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_save_state".to_string());
    let artifact_name =
        payload_string(payload, "artifact_name").unwrap_or_else(|| "state_snapshot".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        ir,
        entrypoint_kind,
        ResolvedScriptStageAction::SaveState {
            artifact_name,
            format: payload_string(payload, "format"),
            dataset: payload_string(payload, "dataset"),
        },
    ))
}

fn materialize_pipeline_load_state(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_load_state".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        ir,
        entrypoint_kind,
        ResolvedScriptStageAction::LoadState {
            artifact_name: payload_string(payload, "artifact_name"),
            state_path: payload_string(payload, "state_path"),
            format: payload_string(payload, "format"),
            dataset: payload_string(payload, "dataset"),
            sample_index: payload_i64(payload, "sample_index")?,
        },
    ))
}

fn materialize_pipeline_export(
    base_ir: &ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let mut ir = base_ir.clone();
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_export".to_string());
    ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        ir,
        entrypoint_kind,
        ResolvedScriptStageAction::Export {
            artifact_name: payload_string(payload, "artifact_name"),
            quantity: payload_string(payload, "quantity")
                .unwrap_or_else(|| "magnetization".to_string()),
            format: payload_string(payload, "format").unwrap_or_else(|| "json".to_string()),
            dataset: payload_string(payload, "dataset"),
        },
    ))
}

fn materialize_pipeline_change_device(
    current_ir: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<ResolvedScriptStage> {
    let device = normalize_pipeline_device(
        payload_string(payload, "device")
            .unwrap_or_else(|| "auto".to_string())
            .as_str(),
    )?;
    set_runtime_selection_device(current_ir, &device);
    let entrypoint_kind = payload_string(payload, "entrypoint_kind")
        .unwrap_or_else(|| "study_pipeline_change_device".to_string());
    current_ir.problem_meta.entrypoint_kind = entrypoint_kind.clone();
    Ok(ResolvedScriptStage::synthetic(
        current_ir.clone(),
        entrypoint_kind,
        ResolvedScriptStageAction::ChangeDevice { device },
    ))
}

fn materialize_pipeline_field_sweep(
    current_ir: &mut ProblemIR,
    config: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
    macro_kind: &str,
    expansion_budget: Option<&StageExpansionBudget>,
) -> Result<Vec<ResolvedScriptStage>> {
    let start_mt = payload_f64(config, "start_mT")?.unwrap_or(-100.0);
    let stop_mt = payload_f64(config, "stop_mT")?.unwrap_or(100.0);
    let steps = payload_u64(config, "steps")?.unwrap_or(if macro_kind == "hysteresis_loop" {
        21
    } else {
        11
    });
    let relax_each = payload_bool(config, "relax_each")?.unwrap_or(true);
    let save_point_state = payload_bool(config, "save_point_state")?
        .unwrap_or(macro_kind == "field_sweep_relax_snapshot");
    let save_format = payload_string(config, "save_format");
    let save_dataset = payload_string(config, "save_dataset");
    let axis = payload_axis(config, "axis", [0.0, 0.0, 1.0])?;
    let settle_until_seconds = payload_f64(config, "settle_until_seconds")?
        .or(default_until_seconds)
        .unwrap_or(1e-12);

    if steps == 0 {
        bail!("study pipeline {macro_kind} requires steps >= 1");
    }
    if settle_until_seconds <= 0.0 {
        bail!("study pipeline {macro_kind} requires a positive settle_until_seconds");
    }

    let stage_multiplier = 1usize
        .checked_add(usize::from(relax_each))
        .and_then(|value| value.checked_add(usize::from(save_point_state)))
        .context("script sweep stage multiplier overflowed")?;
    let planned_stage_capacity =
        preflight_sweep_expansion(expansion_budget, steps, stage_multiplier)?;
    let sweep_values_mt = linear_sweep_values(start_mt, stop_mt, steps)?;
    let stage_capacity =
        planned_stage_capacity.unwrap_or_else(|| sweep_values_mt.len() * stage_multiplier);
    let mut stages = Vec::with_capacity(stage_capacity);

    for (point_index, amplitude_mt) in sweep_values_mt.iter().enumerate() {
        let field_t = scaled_axis(axis, *amplitude_mt * 1e-3);
        apply_pipeline_external_field(current_ir, field_t);

        let mut point_ir = current_ir.clone();
        apply_pipeline_external_field(&mut point_ir, field_t);

        let mut run_payload = config.clone();
        run_payload.insert(
            "entrypoint_kind".to_string(),
            Value::String(format!(
                "study_pipeline_{}_point_{:03}_run",
                macro_kind,
                point_index + 1
            )),
        );
        run_payload.insert(
            "until_seconds".to_string(),
            Value::String(settle_until_seconds.to_string()),
        );
        stages.push(materialize_pipeline_run(
            &point_ir,
            &run_payload,
            Some(settle_until_seconds),
        )?);

        if relax_each {
            let mut relax_payload = config.clone();
            relax_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_{}_point_{:03}_relax",
                    macro_kind,
                    point_index + 1
                )),
            );
            stages.push(materialize_pipeline_relax(&point_ir, &relax_payload)?);
        }

        if save_point_state {
            let mut save_payload = BTreeMap::<String, Value>::new();
            save_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_{}_point_{:03}_save_state",
                    macro_kind,
                    point_index + 1
                )),
            );
            save_payload.insert(
                "artifact_name".to_string(),
                Value::String(format!("{}_point_{:03}", macro_kind, point_index + 1)),
            );
            if let Some(format) = save_format.as_ref() {
                save_payload.insert("format".to_string(), Value::String(format.clone()));
            }
            if let Some(dataset) = save_dataset.as_ref() {
                save_payload.insert("dataset".to_string(), Value::String(dataset.clone()));
            }
            stages.push(materialize_pipeline_save_state(&point_ir, &save_payload)?);
        }
    }

    Ok(stages)
}

fn hysteresis_settle_stop(
    config: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
) -> Result<fullmag_ir::RelaxStopIR> {
    let mut settle_payload = match config.get("settle") {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>(),
        Some(Value::Null) | None => BTreeMap::new(),
        Some(_) => {
            bail!("study pipeline hysteresis_loop expects config.settle to be an object")
        }
    };

    for key in [
        "torque_tolerance_apm",
        "torque_tolerance",
        "energy_tolerance_j",
        "energy_tolerance",
        "max_steps",
        "max_relaxation_time_s",
        "max_pseudotime_s",
        "max_physical_time_s",
    ] {
        if !settle_payload.contains_key(key) {
            if let Some(value) = config.get(key) {
                settle_payload.insert(key.to_string(), value.clone());
            }
        }
    }
    if !settle_payload.contains_key("max_physical_time_s") {
        if let Some(settle_until_seconds) =
            payload_f64(config, "settle_until_seconds")?.or(default_until_seconds)
        {
            settle_payload.insert(
                "max_physical_time_s".to_string(),
                Value::String(settle_until_seconds.to_string()),
            );
        }
    }

    payload_relax_stop(&settle_payload, true)
}

fn inject_relax_stop_payload(
    payload: &mut BTreeMap<String, Value>,
    stop: &fullmag_ir::RelaxStopIR,
) {
    if let Some(value) = stop.torque_tolerance_apm {
        payload.insert(
            "torque_tolerance_apm".to_string(),
            Value::String(value.to_string()),
        );
    }
    if let Some(value) = stop.energy_tolerance_j {
        payload.insert(
            "energy_tolerance_j".to_string(),
            Value::String(value.to_string()),
        );
    }
    if let Some(value) = stop.max_steps {
        payload.insert("max_steps".to_string(), Value::String(value.to_string()));
    }
    if let Some(value) = stop.max_relaxation_time_s {
        payload.insert(
            "max_relaxation_time_s".to_string(),
            Value::String(value.to_string()),
        );
    }
}

fn materialize_pipeline_hysteresis_branch(
    current_ir: &mut ProblemIR,
    config: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
    expansion_budget: Option<&StageExpansionBudget>,
) -> Result<Vec<ResolvedScriptStage>> {
    let quantity = payload_string(config, "quantity").unwrap_or_else(|| "b_ext".to_string());
    if quantity != "b_ext" && quantity != "external_field" {
        bail!(
            "study pipeline hysteresis_loop currently supports only quantity='b_ext', got '{}'",
            quantity
        );
    }

    let axis = if config.contains_key("direction") {
        payload_axis(config, "direction", [0.0, 0.0, 1.0])?
    } else {
        payload_axis(config, "axis", [0.0, 0.0, 1.0])?
    };
    let save_point_state = payload_bool(config, "save_state")?
        .or(payload_bool(config, "save_point_state")?)
        .unwrap_or(false);
    let save_format = payload_string(config, "save_format");
    let save_dataset = payload_string(config, "save_dataset");
    let settle_stop = hysteresis_settle_stop(config, default_until_seconds)?;

    let stage_multiplier = 1usize
        .checked_add(usize::from(save_point_state))
        .context("script sweep stage multiplier overflowed")?;
    let explicit_values_t = if expansion_budget.is_none() {
        payload_f64_array(config, "field_values_t")?
    } else {
        None
    };
    let explicit_values_count = if let Some(values) = explicit_values_t.as_ref() {
        Some(values.len())
    } else if expansion_budget.is_some() {
        payload_f64_array_point_count(config, "field_values_t")?
    } else {
        None
    };
    let (sweep_values_t, planned_stage_capacity) = if let Some(explicit_values_t) =
        explicit_values_t
    {
        if explicit_values_t.is_empty() {
            bail!("study pipeline hysteresis_loop requires field_values_t to be non-empty");
        }
        let planned_capacity = preflight_sweep_expansion_for_len(
            expansion_budget,
            explicit_values_t.len(),
            stage_multiplier,
        )?;
        (explicit_values_t, planned_capacity)
    } else if let Some(point_count) = explicit_values_count {
        let planned_capacity =
            preflight_sweep_expansion_for_len(expansion_budget, point_count, stage_multiplier)?;
        let explicit_values_t = payload_f64_array(config, "field_values_t")?.ok_or_else(|| {
            anyhow::anyhow!("study pipeline hysteresis_loop requires field_values_t values")
        })?;
        if explicit_values_t.is_empty() {
            bail!("study pipeline hysteresis_loop requires field_values_t to be non-empty");
        }
        (explicit_values_t, planned_capacity)
    } else {
        let start_mt = payload_f64(config, "start_mT")?.unwrap_or(-100.0);
        let stop_mt = payload_f64(config, "stop_mT")?.unwrap_or(100.0);
        let steps = payload_u64(config, "steps")?.unwrap_or(21);
        if steps == 0 {
            bail!("study pipeline hysteresis_loop requires steps >= 1");
        }
        let planned_capacity =
            preflight_sweep_expansion(expansion_budget, steps, stage_multiplier)?;
        let values = linear_sweep_values(start_mt, stop_mt, steps)?
            .into_iter()
            .map(|value_mt| value_mt * 1e-3)
            .collect::<Vec<_>>();
        (values, planned_capacity)
    };

    let stage_capacity =
        planned_stage_capacity.unwrap_or_else(|| sweep_values_t.len() * stage_multiplier);
    let mut stages = Vec::with_capacity(stage_capacity);
    for (point_index, amplitude_t) in sweep_values_t.iter().enumerate() {
        let field_t = scaled_axis(axis, *amplitude_t);
        apply_pipeline_external_field(current_ir, field_t);

        let mut point_ir = current_ir.clone();
        apply_pipeline_external_field(&mut point_ir, field_t);

        let mut relax_payload = config.clone();
        relax_payload.insert(
            "entrypoint_kind".to_string(),
            Value::String(format!(
                "study_pipeline_hysteresis_branch_point_{:03}_relax",
                point_index + 1
            )),
        );
        inject_relax_stop_payload(&mut relax_payload, &settle_stop);
        stages.push(materialize_pipeline_relax(&point_ir, &relax_payload)?);

        if save_point_state {
            let mut save_payload = BTreeMap::<String, Value>::new();
            save_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_hysteresis_branch_point_{:03}_save_state",
                    point_index + 1
                )),
            );
            save_payload.insert(
                "artifact_name".to_string(),
                Value::String(format!("hysteresis_branch_point_{:03}", point_index + 1)),
            );
            if let Some(format) = save_format.as_ref() {
                save_payload.insert("format".to_string(), Value::String(format.clone()));
            }
            if let Some(dataset) = save_dataset.as_ref() {
                save_payload.insert("dataset".to_string(), Value::String(dataset.clone()));
            }
            stages.push(materialize_pipeline_save_state(&point_ir, &save_payload)?);
        }
    }

    Ok(stages)
}

#[derive(Debug, Clone, Copy)]
struct ParameterSweepSolvePattern {
    run_each: bool,
    relax_each: bool,
}

fn parameter_sweep_solve_pattern(
    config: &BTreeMap<String, Value>,
) -> Result<ParameterSweepSolvePattern> {
    let solve_kind = payload_string(config, "solve_kind")
        .unwrap_or_else(|| "run_relax".to_string())
        .trim()
        .to_ascii_lowercase();
    let pattern = match solve_kind.as_str() {
        "run" => ParameterSweepSolvePattern {
            run_each: true,
            relax_each: false,
        },
        "relax" => ParameterSweepSolvePattern {
            run_each: false,
            relax_each: true,
        },
        "run_relax" | "relax_run" => ParameterSweepSolvePattern {
            run_each: true,
            relax_each: true,
        },
        other => {
            bail!(
                "parameter_sweep solve_kind '{}' is not supported; use run, relax, or run_relax",
                other
            )
        }
    };
    Ok(pattern)
}

fn materialize_pipeline_parameter_sweep(
    current_ir: &mut ProblemIR,
    config: &BTreeMap<String, Value>,
    default_until_seconds: Option<f64>,
    expansion_budget: Option<&StageExpansionBudget>,
) -> Result<Vec<ResolvedScriptStage>> {
    let parameter = payload_string(config, "parameter")
        .or_else(|| payload_string(config, "quantity"))
        .unwrap_or_else(|| "b_ext".to_string())
        .trim()
        .to_ascii_lowercase();
    let axis = payload_axis(config, "axis", [0.0, 0.0, 1.0])?;
    let steps = payload_u64(config, "steps")?.unwrap_or(11);
    if steps == 0 {
        bail!("parameter_sweep requires steps >= 1");
    }

    let is_field_parameter = matches!(
        parameter.as_str(),
        "b_ext" | "external_field" | "zeeman_b" | "field" | "field_mt"
    );
    let is_current_parameter = matches!(
        parameter.as_str(),
        "current_density" | "j" | "j_ext" | "current"
    );
    if !is_field_parameter && !is_current_parameter {
        bail!(
            "parameter_sweep parameter '{}' is not supported yet; supported parameters: b_ext, current_density",
            parameter
        );
    }

    let start_raw = payload_f64(config, "start_value")?
        .or(payload_f64(config, "start")?)
        .or(payload_f64(config, "start_mT")?)
        .unwrap_or(if is_field_parameter { -100.0 } else { 0.0 });
    let stop_raw = payload_f64(config, "stop_value")?
        .or(payload_f64(config, "stop")?)
        .or(payload_f64(config, "stop_mT")?)
        .unwrap_or(if is_field_parameter { 100.0 } else { 1e10 });
    let unbounded_values_raw = if expansion_budget.is_none() {
        Some(linear_sweep_values(start_raw, stop_raw, steps)?)
    } else {
        None
    };
    let solve_pattern = parameter_sweep_solve_pattern(config)?;
    let save_point_state = payload_bool(config, "save_point_state")?.unwrap_or(false);
    let save_format = payload_string(config, "save_format");
    let save_dataset = payload_string(config, "save_dataset");

    let run_until_seconds = payload_f64(config, "run_until_seconds")?
        .or(payload_f64(config, "settle_until_seconds")?)
        .or(default_until_seconds)
        .unwrap_or(1e-12);
    if solve_pattern.run_each && run_until_seconds <= 0.0 {
        bail!("parameter_sweep requires positive run_until_seconds when solve_kind includes run");
    }

    let stage_multiplier = usize::from(solve_pattern.run_each)
        + usize::from(solve_pattern.relax_each)
        + usize::from(save_point_state);
    let stage_multiplier = stage_multiplier.max(1);
    let planned_stage_capacity =
        preflight_sweep_expansion(expansion_budget, steps, stage_multiplier)?;
    let values_raw = match unbounded_values_raw {
        Some(values) => values,
        None => linear_sweep_values(start_raw, stop_raw, steps)?,
    };
    let values_si = if is_field_parameter {
        values_raw
            .iter()
            .map(|value| value * 1e-3)
            .collect::<Vec<_>>()
    } else {
        values_raw
    };
    let stage_capacity =
        planned_stage_capacity.unwrap_or_else(|| values_si.len() * stage_multiplier);
    let mut stages = Vec::with_capacity(stage_capacity);
    for (point_index, value_si) in values_si.iter().enumerate() {
        if is_field_parameter {
            apply_pipeline_external_field(current_ir, scaled_axis(axis, *value_si));
        } else {
            current_ir.current_density = Some(scaled_axis(axis, *value_si));
        }

        let mut point_ir = current_ir.clone();
        if is_field_parameter {
            apply_pipeline_external_field(&mut point_ir, scaled_axis(axis, *value_si));
        } else {
            point_ir.current_density = Some(scaled_axis(axis, *value_si));
        }

        if solve_pattern.run_each {
            let mut run_payload = config.clone();
            run_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_parameter_sweep_point_{:03}_run",
                    point_index + 1
                )),
            );
            run_payload.insert(
                "until_seconds".to_string(),
                Value::String(run_until_seconds.to_string()),
            );
            stages.push(materialize_pipeline_run(
                &point_ir,
                &run_payload,
                Some(run_until_seconds),
            )?);
        }

        if solve_pattern.relax_each {
            let mut relax_payload = config.clone();
            relax_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_parameter_sweep_point_{:03}_relax",
                    point_index + 1
                )),
            );
            stages.push(materialize_pipeline_relax(&point_ir, &relax_payload)?);
        }

        if save_point_state {
            let mut save_payload = BTreeMap::<String, Value>::new();
            save_payload.insert(
                "entrypoint_kind".to_string(),
                Value::String(format!(
                    "study_pipeline_parameter_sweep_point_{:03}_save_state",
                    point_index + 1
                )),
            );
            save_payload.insert(
                "artifact_name".to_string(),
                Value::String(format!("parameter_sweep_point_{:03}", point_index + 1)),
            );
            if let Some(format) = save_format.as_ref() {
                save_payload.insert("format".to_string(), Value::String(format.clone()));
            }
            if let Some(dataset) = save_dataset.as_ref() {
                save_payload.insert("dataset".to_string(), Value::String(dataset.clone()));
            }
            stages.push(materialize_pipeline_save_state(&point_ir, &save_payload)?);
        }
    }
    Ok(stages)
}

fn apply_dynamics_overrides(
    dynamics: &mut fullmag_ir::DynamicsIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    match dynamics {
        fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            ..
        }
        | fullmag_ir::DynamicsIR::Llb {
            integrator,
            fixed_timestep,
            ..
        } => {
            let integrator_override = payload_string(payload, "integrator");
            if let Some(value) = integrator_override.as_ref() {
                *integrator = value.clone();
            }
            if payload.contains_key("fixed_timestep") {
                *fixed_timestep = payload_f64(payload, "fixed_timestep")?;
            } else if matches!(integrator_override.as_deref(), Some("rk45" | "rk23")) {
                *fixed_timestep = None;
            }
        }
    }
    Ok(())
}

fn apply_relax_dynamics_overrides(
    dynamics: &mut fullmag_ir::DynamicsIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    match dynamics {
        fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep,
            field_refresh,
            ..
        }
        | fullmag_ir::DynamicsIR::Llb {
            integrator,
            fixed_timestep,
            adaptive_timestep,
            field_refresh,
            ..
        } => {
            let integrator_override = payload_relax_integrator(payload)?;
            if let Some(value) = integrator_override.as_ref() {
                *integrator = value.clone();
            }

            let (fixed_step, dt_is_auto, fixed_step_was_provided) =
                payload_fixed_timestep(payload)?;
            let adaptive_value = payload_adaptive_timestep(payload)?;
            let max_error = payload_f64(payload, "max_error")?;
            let max_err = payload_f64(payload, "max_err")?;
            let dt_initial = payload_f64(payload, "dt_initial")?;
            let dt_min = payload_f64(payload, "dt_min")?;
            let dt_max = payload_f64(payload, "dt_max")?;

            if max_error.is_some() && max_err.is_some() {
                bail!("relax stage max_error and max_err cannot both be provided");
            }
            if adaptive_value.is_some()
                && (fixed_step.is_some()
                    || dt_is_auto
                    || max_error.is_some()
                    || max_err.is_some()
                    || dt_initial.is_some()
                    || dt_min.is_some()
                    || dt_max.is_some())
            {
                bail!(
                    "relax stage adaptive_timestep cannot be mixed with fixed timestep, max_error/max_err, or direct dt_initial/dt_min/dt_max controls"
                );
            }

            if dt_is_auto && max_error.is_none() {
                bail!("relax stage dt='auto' requires max_error with explicit dt_min and dt_max");
            }

            let requested_max_error = max_err.or(max_error);
            let requested_adaptive = if let Some(adaptive) = adaptive_value {
                Some(adaptive)
            } else if let Some(max_error) = requested_max_error {
                if max_error.is_finite() && max_error > 0.0 {
                    if max_err.is_none() && dt_initial.is_some() {
                        bail!(
                            "relax stage deprecated max_error cannot be mixed with dt_initial"
                        );
                    }
                    let dt_min = dt_min.context(
                        "executable adaptive relax stages require explicit dt_min and dt_max",
                    )?;
                    let dt_max = dt_max.context(
                        "executable adaptive relax stages require explicit dt_min and dt_max",
                    )?;
                    Some(fullmag_ir::AdaptiveTimeStepIR {
                        tolerance_mode: fullmag_ir::AdaptiveToleranceModeIR::MaxError,
                        atol: max_error,
                        rtol: 0.0,
                        dt_initial,
                        dt_min,
                        dt_max: Some(dt_max),
                        safety: 0.9,
                        growth_limit: 2.0,
                        shrink_limit: 0.2,
                        max_spin_rotation: None,
                        norm_tolerance: None,
                    })
                } else {
                    bail!("relax stage max_error/max_err must be finite and positive");
                }
            } else {
                if dt_initial.is_some() || dt_min.is_some() || dt_max.is_some() {
                    bail!("relax stage dt_initial/dt_min/dt_max require max_err or adaptive_timestep");
                }
                None
            };

            if let Some(adaptive) = requested_adaptive {
                if fixed_step.is_some() {
                    bail!(
                        "relax stage fixed_timestep cannot be combined with adaptive timestep controls"
                    );
                }
                *fixed_timestep = None;
                *adaptive_timestep = Some(adaptive);
            } else if let Some(fixed) = fixed_step {
                if !fixed.is_finite() || fixed <= 0.0 {
                    bail!("relax stage fixed timestep must be finite and positive");
                }
                *fixed_timestep = Some(fixed);
                *adaptive_timestep = None;
            } else if fixed_step_was_provided {
                *fixed_timestep = None;
            } else if integrator_override
                .as_deref()
                .is_some_and(|value| matches!(value, "rk23" | "rk45"))
                && adaptive_timestep.is_none()
            {
                *fixed_timestep = None;
            }

            if fixed_timestep.is_some() && adaptive_timestep.is_some() {
                bail!(
                    "relax stage fixed_timestep and adaptive_timestep are mutually exclusive"
                );
            }
            if adaptive_timestep.is_some() && !matches!(integrator.as_str(), "rk23" | "rk45" | "auto") {
                bail!("relax stage adaptive_timestep requires integrator rk23, rk45, or auto");
            }
            if let Some(policy) = payload_relax_field_refresh(payload)? {
                *field_refresh = Some(policy);
            }
        }
    }
    Ok(())
}

fn payload_relax_field_refresh(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::FieldRefreshPolicyIR>> {
    let nested = payload.get("field_refresh").filter(|value| !value.is_null())
        .map(|value| -> Result<_> {
            let object = value.as_object().context("relax stage field_refresh must be an object")?;
            if object.keys().any(|key| key != "demag_interval_s") {
                bail!("unknown relax stage field_refresh field");
            }
            payload_value_f64(object.get("demag_interval_s"), "field_refresh.demag_interval_s")
        })
        .transpose()?
        .flatten();
    let direct = payload_f64(payload, "demag_interval_s")?;
    if nested.zip(direct).is_some_and(|(nested, direct)| nested != direct) {
        bail!("relax stage demag_interval_s conflicts with field_refresh");
    }
    let Some(interval) = direct.or(nested) else {
        return Ok(None);
    };
    if !interval.is_finite() || interval <= 0.0 {
        bail!("relax stage demag_interval_s must be finite and positive");
    }
    Ok(Some(fullmag_ir::FieldRefreshPolicyIR { demag_interval_s: Some(interval) }))
}

fn apply_relax_alpha(ir: &mut ProblemIR, payload: &BTreeMap<String, Value>) -> Result<()> {
    let Some(relax_alpha) = payload_f64(payload, "relax_alpha")? else {
        return Ok(());
    };
    if !relax_alpha.is_finite() || relax_alpha < 0.0 {
        bail!("relax stage relax_alpha must be finite and nonnegative");
    }
    let magnetic_materials = ir
        .magnets
        .iter()
        .map(|magnet| magnet.material.clone())
        .collect::<BTreeSet<_>>();
    for material in &mut ir.materials {
        if magnetic_materials.contains(&material.name) {
            material.damping = relax_alpha;
        }
    }
    Ok(())
}

fn payload_relax_integrator(payload: &BTreeMap<String, Value>) -> Result<Option<String>> {
    let mut resolved: Option<(&str, String)> = None;
    for key in ["integrator", "solver"] {
        let Some(raw) = payload_string_value(payload.get(key), key)? else {
            continue;
        };
        let canonical = canonical_relax_integrator(&raw)?;
        if let Some((previous_key, previous)) = resolved.as_ref() {
            if previous != &canonical {
                bail!("relax stage integrator '{previous_key}' resolves to '{previous}' but '{key}' resolves to '{canonical}'");
            }
        } else {
            resolved = Some((key, canonical));
        }
    }
    Ok(resolved.map(|(_, value)| value))
}

fn canonical_relax_integrator(value: &str) -> Result<String> {
    let normalized = value.trim().to_ascii_lowercase();
    let canonical = match normalized.as_str() {
        "dp54" => "rk45",
        "bs23" | "rk32" | "auto" => "rk23",
        "heun" | "rk4" | "rk23" | "rk45" | "abm3" | "coupled_imex_ark2" => normalized.as_str(),
        _ => bail!("unsupported relax integrator/solver '{value}'"),
    };
    Ok(canonical.to_string())
}

fn payload_fixed_timestep(
    payload: &BTreeMap<String, Value>,
) -> Result<(Option<f64>, bool, bool)> {
    let mut fixed: Option<f64> = None;
    let mut auto = false;
    let mut specified = false;
    for key in ["fixed_timestep", "dt"] {
        let Some(raw) = payload.get(key) else {
            continue;
        };
        specified = true;
        if key == "dt"
            && raw
                .as_str()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("auto"))
        {
            auto = true;
            continue;
        }
        let parsed = payload_value_f64(Some(raw), key)?;
        if let Some(value) = parsed {
            if fixed.is_some_and(|previous| previous != value) {
                bail!("relax stage dt and fixed_timestep aliases conflict");
            }
            fixed = Some(value);
        }
    }
    if auto && fixed.is_some() {
        bail!("relax stage dt='auto' conflicts with fixed_timestep");
    }
    Ok((fixed, auto, specified))
}

fn payload_adaptive_timestep(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::AdaptiveTimeStepIR>> {
    let Some(raw) = payload.get("adaptive_timestep") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let object = raw
        .as_object()
        .context("relax stage adaptive_timestep must be an object")?;
    const ALLOWED_FIELDS: &[&str] = &[
        "tolerance_mode",
        "atol",
        "rtol",
        "dt_initial",
        "dt_min",
        "dt_max",
        "safety",
        "growth_limit",
        "shrink_limit",
        "max_spin_rotation",
        "norm_tolerance",
    ];
    if let Some(unsupported) = object
        .keys()
        .find(|key| !ALLOWED_FIELDS.contains(&key.as_str()))
    {
        bail!("unsupported relax stage adaptive_timestep field '{unsupported}'");
    }

    let tolerance_mode = match object.get("tolerance_mode") {
        None | Some(Value::Null) => fullmag_ir::AdaptiveToleranceModeIR::Advanced,
        Some(Value::String(value)) => match value.trim().to_ascii_lowercase().as_str() {
            "advanced" => fullmag_ir::AdaptiveToleranceModeIR::Advanced,
            "max_error" | "maximum_error" => fullmag_ir::AdaptiveToleranceModeIR::MaxError,
            _ => bail!("unsupported relax adaptive_timestep tolerance_mode '{value}'"),
        },
        Some(_) => bail!("relax adaptive_timestep tolerance_mode must be a string"),
    };
    let dt_min = adaptive_required_f64(object, "dt_min", None)?;
    let dt_max = adaptive_required_f64(object, "dt_max", None)?;
    Ok(Some(fullmag_ir::AdaptiveTimeStepIR {
        tolerance_mode,
        atol: adaptive_required_f64(object, "atol", Some(1.0e-6))?,
        rtol: adaptive_required_f64(object, "rtol", Some(1.0e-3))?,
        dt_initial: adaptive_optional_f64(object, "dt_initial")?,
        dt_min,
        dt_max: Some(dt_max),
        safety: adaptive_required_f64(object, "safety", Some(0.9))?,
        growth_limit: adaptive_required_f64(object, "growth_limit", Some(2.0))?,
        shrink_limit: adaptive_required_f64(object, "shrink_limit", Some(0.2))?,
        max_spin_rotation: adaptive_optional_f64(object, "max_spin_rotation")?,
        norm_tolerance: adaptive_optional_f64(object, "norm_tolerance")?,
    }))
}

fn adaptive_required_f64(
    object: &serde_json::Map<String, Value>,
    key: &str,
    default: Option<f64>,
) -> Result<f64> {
    match object.get(key) {
        None => default.context(format!("adaptive relax stage requires '{key}'")),
        Some(raw) => payload_value_f64(Some(raw), key)?
            .with_context(|| format!("relax adaptive_timestep.{key} is required")),
    }
}

fn adaptive_optional_f64(
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<f64>> {
    match object.get(key) {
        None => Ok(None),
        Some(raw) => payload_value_f64(Some(raw), key),
    }
}

fn payload_string(payload: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    match payload.get(key) {
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Some(Value::Number(value)) => Some(value.to_string()),
        Some(Value::Bool(value)) => Some(value.to_string()),
        _ => None,
    }
}

fn payload_string_value(value: Option<&Value>, key: &str) -> Result<Option<String>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(Value::Number(value)) => Ok(Some(value.to_string())),
        Some(Value::Bool(value)) => Ok(Some(value.to_string())),
        Some(_) => bail!("payload field '{key}' must be a string, number, boolean, or null"),
    }
}

fn normalize_pipeline_device(device: &str) -> Result<String> {
    let normalized = device.trim().to_ascii_lowercase();
    if matches!(normalized.as_str(), "auto" | "cpu" | "gpu" | "cuda") {
        return Ok(normalized);
    }
    if let Some(index) = normalized.strip_prefix("cuda:") {
        if !index.is_empty() && index.chars().all(|ch| ch.is_ascii_digit()) {
            return Ok(normalized);
        }
    }
    bail!("change_device requires device 'auto', 'cpu', 'gpu', 'cuda', or 'cuda:<index>'");
}

#[doc(hidden)]
pub fn set_runtime_selection_device(ir: &mut ProblemIR, device: &str) {
    let mut runtime_selection = ir
        .problem_meta
        .runtime_metadata
        .get("runtime_selection")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let (device_label, device_index) = if let Some(index) = device.strip_prefix("cuda:") {
        (
            "cuda".to_string(),
            index.parse::<i64>().ok().map(Value::from),
        )
    } else {
        (device.to_string(), None)
    };

    runtime_selection.insert("device".to_string(), Value::String(device_label.clone()));
    runtime_selection.insert("explicit_selection".to_string(), Value::Bool(true));

    if device_label == "cpu" || device_label == "auto" {
        runtime_selection.insert("gpu_count".to_string(), Value::from(0));
        runtime_selection.remove("device_index");
    } else {
        runtime_selection.insert("gpu_count".to_string(), Value::from(1));
        if let Some(index) = device_index {
            runtime_selection.insert("device_index".to_string(), index);
        } else {
            runtime_selection.remove("device_index");
        }
    }

    ir.problem_meta.runtime_metadata.insert(
        "runtime_selection".to_string(),
        Value::Object(runtime_selection),
    );
}

fn payload_value_f64(raw_value: Option<&Value>, key: &str) -> Result<Option<f64>> {
    let Some(raw_value) = raw_value else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<f64>()
                .with_context(|| format!("invalid floating-point value for payload field '{key}'"))
                .map(Some)
        }
        Value::Number(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("invalid numeric value for payload field '{key}'")),
        _ => bail!("payload field '{key}' must be a number or numeric string"),
    }
}

fn payload_f64(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<f64>> {
    payload_value_f64(payload.get(key), key)
}

fn payload_u64(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<u64>> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<u64>()
                .with_context(|| format!("invalid integer value for payload field '{key}'"))
                .map(Some)
        }
        Value::Number(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("invalid integer value for payload field '{key}'")),
        _ => bail!("payload field '{key}' must be an integer or integer string"),
    }
}

fn payload_u32(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<u32>> {
    payload_u64(payload, key)?.map_or(Ok(None), |value| {
        u32::try_from(value)
            .with_context(|| format!("payload field '{key}' does not fit into u32"))
            .map(Some)
    })
}

fn payload_i64(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<i64>> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .parse::<i64>()
                .with_context(|| format!("invalid integer value for payload field '{key}'"))
                .map(Some)
        }
        Value::Number(value) => value
            .as_i64()
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("invalid integer value for payload field '{key}'")),
        _ => bail!("payload field '{key}' must be an integer or integer string"),
    }
}

fn payload_bool(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<bool>> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::Bool(value) => Ok(Some(*value)),
        Value::String(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            match trimmed {
                "true" => Ok(Some(true)),
                "false" => Ok(Some(false)),
                _ => bail!("payload field '{key}' must be a boolean or 'true'/'false' string"),
            }
        }
        _ => bail!("payload field '{key}' must be a boolean"),
    }
}

fn payload_f64_array(payload: &BTreeMap<String, Value>, key: &str) -> Result<Option<Vec<f64>>> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::Array(values) => {
            let mut parsed = Vec::with_capacity(values.len());
            for (index, value) in values.iter().enumerate() {
                let component = match value {
                    Value::Number(number) => number.as_f64().ok_or_else(|| {
                        anyhow::anyhow!(
                            "invalid numeric component at payload field '{key}[{index}]'"
                        )
                    })?,
                    Value::String(text) => text.trim().parse::<f64>().with_context(|| {
                        format!(
                            "invalid floating-point component at payload field '{key}[{index}]'"
                        )
                    })?,
                    _ => {
                        bail!(
                            "payload field '{key}' must contain numeric values (array index {index})"
                        )
                    }
                };
                parsed.push(component);
            }
            Ok(Some(parsed))
        }
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            trimmed
                .split(',')
                .map(|component| {
                    component.trim().parse::<f64>().with_context(|| {
                        format!(
                            "invalid floating-point component in comma-separated payload field '{key}'"
                        )
                    })
                })
                .collect::<Result<Vec<_>>>()
                .map(Some)
        }
        _ => bail!("payload field '{key}' must be an array or comma-separated string"),
    }
}

fn payload_f64_array_point_count(
    payload: &BTreeMap<String, Value>,
    key: &str,
) -> Result<Option<usize>> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(None);
    };
    match raw_value {
        Value::Null => Ok(None),
        Value::Array(values) => Ok(Some(values.len())),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.split(',').count()))
            }
        }
        _ => bail!("payload field '{key}' must be an array or comma-separated string"),
    }
}

fn payload_vec3(
    payload: &BTreeMap<String, Value>,
    key: &str,
    default: [f64; 3],
) -> Result<[f64; 3]> {
    let Some(values) = payload_f64_array(payload, key)? else {
        return Ok(default);
    };
    if values.len() != 3 {
        bail!("payload field '{key}' must contain exactly 3 vector components");
    }
    if values.iter().any(|value| !value.is_finite()) {
        bail!("payload field '{key}' must contain finite vector components");
    }
    Ok([values[0], values[1], values[2]])
}

fn payload_relaxation_algorithm(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::RelaxationAlgorithmIR>> {
    let mut resolved: Option<(&str, fullmag_ir::RelaxationAlgorithmIR)> = None;
    for key in ["algorithm", "relax_algorithm"] {
        let Some(value) = payload_string_value(payload.get(key), key)? else {
            continue;
        };
        let algorithm = serde_json::from_value::<fullmag_ir::RelaxationAlgorithmIR>(
            Value::String(value.clone()),
        )
        .with_context(|| format!("invalid {key} in study pipeline payload"))?;
        if let Some((previous_key, previous)) = resolved.as_ref() {
            if *previous != algorithm {
                bail!("relax stage algorithm '{previous_key}' conflicts with '{key}'");
            }
        } else {
            resolved = Some((key, algorithm));
        }
    }
    Ok(resolved.map(|(_, algorithm)| algorithm))
}

fn payload_relax_stop(
    payload: &BTreeMap<String, Value>,
    apply_legacy_defaults: bool,
) -> Result<fullmag_ir::RelaxStopIR> {
    let torque_tolerance_apm =
        payload_f64(payload, "torque_tolerance_apm")?.or(payload_f64(payload, "torque_tolerance")?);
    let energy_tolerance_j =
        payload_f64(payload, "energy_tolerance_j")?.or(payload_f64(payload, "energy_tolerance")?);
    let max_steps = payload_u64(payload, "max_steps")?;
    let max_relaxation_time_s = payload_f64(payload, "max_relaxation_time_s")?;
    let max_pseudotime_s = payload_f64(payload, "max_pseudotime_s")?;
    let max_physical_time_s = payload_f64(payload, "max_physical_time_s")?;
    if max_relaxation_time_s.is_some()
        && (max_pseudotime_s.is_some() || max_physical_time_s.is_some())
    {
        bail!("max_relaxation_time_s conflicts with legacy max_pseudotime_s/max_physical_time_s");
    }
    if max_pseudotime_s.is_some()
        && max_physical_time_s.is_some()
        && max_pseudotime_s != max_physical_time_s
    {
        bail!("legacy max_pseudotime_s and max_physical_time_s conflict");
    }

    let any_explicit = torque_tolerance_apm.is_some()
        || energy_tolerance_j.is_some()
        || max_steps.is_some()
        || max_relaxation_time_s.is_some()
        || max_pseudotime_s.is_some()
        || max_physical_time_s.is_some();

    Ok(fullmag_ir::RelaxStopIR {
        torque_tolerance_apm: if apply_legacy_defaults && !any_explicit {
            Some(1e-4)
        } else {
            torque_tolerance_apm
        },
        energy_tolerance_j,
        max_steps: if apply_legacy_defaults && !any_explicit {
            Some(50_000)
        } else {
            max_steps
        },
        max_relaxation_time_s: max_relaxation_time_s
            .or(max_physical_time_s)
            .or(max_pseudotime_s),
    })
}

fn payload_eigen_operator(
    payload: &BTreeMap<String, Value>,
    default: fullmag_ir::EigenOperatorIR,
) -> Result<fullmag_ir::EigenOperatorIR> {
    let Some(value) = payload_string_value(payload.get("eigen_operator"), "eigen_operator")? else {
        return Ok(default);
    };
    if value == "bdmm" {
        let harmonics = payload_u32(payload, "bdmm_harmonics")?;
        let thickness_modes = payload_u32(payload, "bdmm_thickness_modes")?;
        if thickness_modes == Some(0) {
            bail!("bdmm_thickness_modes must be at least 1");
        }
        return Ok(fullmag_ir::EigenOperatorIR::Bdmm(fullmag_ir::BlochBasisIR {
            harmonics,
            thickness_modes,
        }));
    }
    serde_json::from_value(Value::String(value))
        .context("invalid eigen_operator in study pipeline payload")
}

fn payload_eigen_magnetostatic_bc(
    payload: &BTreeMap<String, Value>,
    default: fullmag_ir::MagnetostaticBoundaryConditionIR,
) -> Result<fullmag_ir::MagnetostaticBoundaryConditionIR> {
    let Some(value) = payload_string_value(
        payload.get("eigen_magnetostatic_bc"),
        "eigen_magnetostatic_bc",
    )?
    else {
        return Ok(default);
    };
    serde_json::from_value(Value::String(value))
        .context("invalid eigen_magnetostatic_bc in study pipeline payload")
}

fn payload_eigen_target(
    payload: &BTreeMap<String, Value>,
    default_target: fullmag_ir::EigenTargetIR,
) -> Result<fullmag_ir::EigenTargetIR> {
    let target_kind =
        payload_string(payload, "eigen_target").unwrap_or_else(|| match default_target {
            fullmag_ir::EigenTargetIR::Lowest => "lowest".to_string(),
            fullmag_ir::EigenTargetIR::Nearest { .. } => "nearest".to_string(),
            fullmag_ir::EigenTargetIR::FrequencyWindow { .. } => "frequency_window".to_string(),
        });
    match target_kind.as_str() {
        "lowest" => Ok(fullmag_ir::EigenTargetIR::Lowest),
        "nearest" => {
            let default_frequency = match default_target {
                fullmag_ir::EigenTargetIR::Nearest { frequency_hz } => Some(frequency_hz),
                fullmag_ir::EigenTargetIR::Lowest
                | fullmag_ir::EigenTargetIR::FrequencyWindow { .. } => None,
            };
            let frequency_hz = payload_f64(payload, "eigen_target_frequency")?
                .or(default_frequency)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "study pipeline eigenmodes stage with eigen_target='nearest' requires eigen_target_frequency"
                    )
                })?;
            Ok(fullmag_ir::EigenTargetIR::Nearest { frequency_hz })
        }
        "frequency_window" => {
            let (default_min, default_max) = match default_target {
                fullmag_ir::EigenTargetIR::FrequencyWindow {
                    frequency_min_hz,
                    frequency_max_hz,
                } => (Some(frequency_min_hz), Some(frequency_max_hz)),
                _ => (None, None),
            };
            let frequency_min_hz = payload_f64(payload, "eigen_frequency_min")?
                .or(payload_f64(payload, "frequency_min")?)
                .or(default_min)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "study pipeline eigenmodes stage with eigen_target='frequency_window' requires eigen_frequency_min"
                    )
                })?;
            let frequency_max_hz = payload_f64(payload, "eigen_frequency_max")?
                .or(payload_f64(payload, "frequency_max")?)
                .or(default_max)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "study pipeline eigenmodes stage with eigen_target='frequency_window' requires eigen_frequency_max"
                    )
                })?;
            Ok(fullmag_ir::EigenTargetIR::FrequencyWindow {
                frequency_min_hz,
                frequency_max_hz,
            })
        }
        other => bail!("unsupported eigen_target value '{other}'"),
    }
}

fn payload_equilibrium_source(
    payload: &BTreeMap<String, Value>,
    default_equilibrium: fullmag_ir::EquilibriumSourceIR,
) -> Result<fullmag_ir::EquilibriumSourceIR> {
    let default_label = match &default_equilibrium {
        fullmag_ir::EquilibriumSourceIR::Provided => "provided",
        fullmag_ir::EquilibriumSourceIR::RelaxedInitialState => "relax",
        fullmag_ir::EquilibriumSourceIR::Artifact { .. } => "artifact",
    };
    let source = payload_string(payload, "eigen_equilibrium_source")
        .unwrap_or_else(|| default_label.to_string());
    match source.as_str() {
        "provided" => Ok(fullmag_ir::EquilibriumSourceIR::Provided),
        "relax" => Ok(fullmag_ir::EquilibriumSourceIR::RelaxedInitialState),
        "artifact" => {
            let path = payload_string(payload, "eigen_equilibrium_artifact").or_else(|| {
                match default_equilibrium {
                    fullmag_ir::EquilibriumSourceIR::Artifact { path } => Some(path),
                    _ => None,
                }
            });
            let path = path.ok_or_else(|| {
                anyhow::anyhow!(
                    "study pipeline eigenmodes stage with equilibrium_source='artifact' requires eigen_equilibrium_artifact"
                )
            })?;
            Ok(fullmag_ir::EquilibriumSourceIR::Artifact { path })
        }
        other => bail!("unsupported eigen_equilibrium_source value '{other}'"),
    }
}

fn payload_eigen_normalization(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::EigenNormalizationIR>> {
    match payload_string(payload, "eigen_normalization") {
        Some(value) => serde_json::from_value(Value::String(value))
            .context("invalid eigen_normalization in study pipeline payload")
            .map(Some),
        None => Ok(None),
    }
}

fn payload_eigen_damping_policy(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::EigenDampingPolicyIR>> {
    match payload_string(payload, "eigen_damping_policy") {
        Some(value) => serde_json::from_value(Value::String(value))
            .context("invalid eigen_damping_policy in study pipeline payload")
            .map(Some),
        None => Ok(None),
    }
}

fn payload_frequency_normalization(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::FrequencyResponseNormalizationIR>> {
    match payload_string(payload, "frequency_normalization") {
        Some(value) => serde_json::from_value(Value::String(value))
            .context("invalid frequency_normalization in study pipeline payload")
            .map(Some),
        None => Ok(None),
    }
}

fn payload_frequency_observable(
    payload: &BTreeMap<String, Value>,
) -> Result<fullmag_ir::FrequencyResponseOutputIR> {
    let value = payload_string(payload, "frequency_observable")
        .unwrap_or_else(|| "susceptibility_tensor".to_string());
    serde_json::from_value(Value::String(value))
        .context("invalid frequency_observable in study pipeline payload")
}

fn payload_k_sampling(
    payload: &BTreeMap<String, Value>,
    default_sampling: Option<fullmag_ir::KSamplingIR>,
) -> Result<Option<fullmag_ir::KSamplingIR>> {
    let path = payload_string_value(payload.get("eigen_k_path"), "eigen_k_path")?
        .map(|value| parse_eigen_k_path(&value))
        .transpose()?;
    let parsed = match payload.get("eigen_k_vector") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                let values: Vec<f64> = trimmed
                    .split(',')
                    .map(|component| {
                        component.trim().parse::<f64>().with_context(|| {
                            "invalid eigen_k_vector component in study pipeline payload"
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                if values.len() != 3 {
                    bail!("eigen_k_vector must contain exactly 3 comma-separated values");
                }
                Some([values[0], values[1], values[2]])
            }
        }
        Some(Value::Array(values)) => {
            if values.len() != 3 {
                bail!("eigen_k_vector array must contain exactly 3 entries");
            }
            Some([
                values[0]
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("invalid eigen_k_vector[0] value"))?,
                values[1]
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("invalid eigen_k_vector[1] value"))?,
                values[2]
                    .as_f64()
                    .ok_or_else(|| anyhow::anyhow!("invalid eigen_k_vector[2] value"))?,
            ])
        }
        _ => bail!("eigen_k_vector must be a comma-separated string or 3-element array"),
    };
    match (parsed, path) {
        (Some(_), Some(_)) => bail!("eigen_k_vector and eigen_k_path cannot both be set"),
        (Some(k_vector), None) => Ok(Some(fullmag_ir::KSamplingIR::Single { k_vector })),
        (None, Some(path)) => Ok(Some(path)),
        (None, None) => Ok(default_sampling),
    }
}

fn parse_eigen_k_path(value: &str) -> Result<fullmag_ir::KSamplingIR> {
    let (control_points, options) = value.split_once('|').unwrap_or((value, ""));
    let points = control_points
        .split(';')
        .filter(|point| !point.trim().is_empty())
        .enumerate()
        .map(|(index, point)| {
            let entry = point.trim();
            let (label, vector_text) = match entry.split_once(':') {
                Some((label, vector_text)) => (label.trim().to_string(), vector_text.trim()),
                None => (format!("k{index}"), entry),
            };
            let label = if label.is_empty() {
                format!("k{index}")
            } else {
                label
            };
            let coordinates = vector_text
                .split(',')
                .map(|component| {
                    component
                        .trim()
                        .parse::<f64>()
                        .context("eigen_k_path coordinates must be finite numbers")
                })
                .collect::<Result<Vec<_>>>()?;
            if coordinates.len() != 3 || coordinates.iter().any(|value| !value.is_finite()) {
                bail!("eigen_k_path points must contain exactly three finite coordinates");
            }
            Ok(fullmag_ir::KPointIR {
                label: Some(label),
                k_vector: [coordinates[0], coordinates[1], coordinates[2]],
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if points.len() < 2 {
        bail!("eigen_k_path requires at least two control points");
    }

    let mut samples = None;
    let mut closed = false;
    for option in options.split(';').map(str::trim) {
        let Some((key, raw_value)) = option.split_once('=') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "samples" | "samples_per_segment" => {
                samples = Some(
                    raw_value
                        .split(',')
                        .filter(|sample| !sample.trim().is_empty())
                        .map(|sample| {
                            let parsed = sample
                                .trim()
                                .parse::<i128>()
                                .context("eigen_k_path samples must be integers")?;
                            let normalized = parsed.max(1);
                            u32::try_from(normalized)
                                .context("eigen_k_path samples must fit within u32")
                        })
                        .collect::<Result<Vec<_>>>()?,
                );
            }
            "closed" => {
                closed = match raw_value.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" => true,
                    "0" | "false" | "no" => false,
                    _ => bail!("eigen_k_path closed option must be 1/0, yes/no, or true/false"),
                };
            }
            _ => {}
        }
    }

    let segment_count = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    let mut samples_per_segment = samples.unwrap_or_default();
    if samples_per_segment.is_empty() {
        samples_per_segment = vec![41; segment_count];
    } else if samples_per_segment.len() == 1 && segment_count > 1 {
        samples_per_segment = vec![samples_per_segment[0]; segment_count];
    } else if samples_per_segment.len() != segment_count {
        bail!("eigen_k_path samples must match its segment count");
    }

    let sampling = fullmag_ir::KSamplingIR::Path {
        points,
        samples_per_segment,
        closed,
    };
    let errors = sampling.validation_errors("study pipeline eigen_k_path");
    if !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    Ok(sampling)
}

fn payload_spin_wave_bc(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::SpinWaveBoundaryConditionIR>> {
    let value = payload
        .get("eigen_spin_wave_bc_config")
        .filter(|value| !value.is_null())
        .or_else(|| payload.get("eigen_spin_wave_bc"));
    let value = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(value)) if value.trim().is_empty() => return Ok(None),
        Some(Value::String(value)) => Value::String(value.trim().to_string()),
        Some(value) => value.clone(),
    };
    serde_json::from_value(value)
        .context("invalid spin-wave boundary condition in study pipeline payload")
        .map(Some)
}

fn payload_frequency_magnetostatic_bc(
    payload: &BTreeMap<String, Value>,
) -> Result<Option<fullmag_ir::MagnetostaticBoundaryConditionIR>> {
    match payload_string(payload, "frequency_magnetostatic_bc") {
        Some(value) => serde_json::from_value(Value::String(value))
            .context("invalid frequency_magnetostatic_bc in study pipeline payload")
            .map(Some),
        None => Ok(None),
    }
}

fn payload_frequency_solver_policy(
    payload: &BTreeMap<String, Value>,
    default: Option<fullmag_ir::FrequencyResponseSolverPolicyIR>,
) -> Result<Option<fullmag_ir::FrequencyResponseSolverPolicyIR>> {
    let method = match payload_string(payload, "frequency_solver_method") {
        Some(value) => Some(
            serde_json::from_value(Value::String(value))
                .context("invalid frequency_solver_method in study pipeline payload")?,
        ),
        None => None,
    };
    let preconditioner = match payload_string(payload, "frequency_solver_preconditioner") {
        Some(value) => Some(
            serde_json::from_value(Value::String(value))
                .context("invalid frequency_solver_preconditioner in study pipeline payload")?,
        ),
        None => None,
    };
    let rtol = payload_f64(payload, "frequency_solver_rtol")?;
    let max_iterations = payload_u64(payload, "frequency_solver_max_iterations")?;
    let restart_iterations = payload_u64(payload, "frequency_solver_restart_iterations")?;
    let preconditioner_workspace_bytes = payload
        .get("frequency_solver_preconditioner_workspace_bytes")
        .map(|value| value.as_u64().context("frequency_solver_preconditioner_workspace_bytes must be an unsigned integer"))
        .transpose()?;
    if method.is_none()
        && preconditioner.is_none()
        && preconditioner_workspace_bytes.is_none()
        && rtol.is_none()
        && max_iterations.is_none()
        && restart_iterations.is_none()
    {
        return Ok(default);
    }
    if let Some(rtol) = rtol {
        if !rtol.is_finite() || rtol <= 0.0 {
            bail!("frequency_solver_rtol must be finite and positive");
        }
    }
    if matches!(max_iterations, Some(0)) {
        bail!("frequency_solver_max_iterations must be positive");
    }
    if matches!(restart_iterations, Some(0)) {
        bail!("frequency_solver_restart_iterations must be positive");
    }
    if let (Some(restart), Some(max)) = (restart_iterations, max_iterations) {
        if restart > max {
            bail!("frequency_solver_restart_iterations must be <= frequency_solver_max_iterations");
        }
    }
    let policy = fullmag_ir::FrequencyResponseSolverPolicyIR {
        method,
        preconditioner,
        preconditioner_workspace_bytes,
        rtol,
        max_iterations,
        restart_iterations,
    };
    policy.validate_preconditioner_workspace().map_err(anyhow::Error::msg)?;
    Ok(Some(policy))
}

#[test]
fn pipeline_preserves_lagrange_method_and_factorization_budget_without_preconditioner() {
    let payload = BTreeMap::from([
        ("frequency_solver_method".to_string(), Value::from("lagrange_direct_fp32")),
        ("frequency_solver_preconditioner_workspace_bytes".to_string(), Value::from(28u64 << 30)),
    ]);
    let policy = payload_frequency_solver_policy(&payload, None).unwrap().unwrap();
    assert_eq!(policy.method, Some(fullmag_ir::FrequencyResponseSolverMethodIR::LagrangeDirectFp32));
    assert_eq!(policy.preconditioner_workspace_bytes, Some(28u64 << 30));
    assert_eq!(policy.preconditioner, None);
    assert_eq!(policy.restart_iterations, None);
}

#[test]
fn pipeline_preserves_an_explicit_mixed_preconditioner_budget() {
    let key = "frequency_solver_preconditioner_workspace_bytes";
    let mut payload = BTreeMap::from([(key.to_owned(), Value::from(28u64 << 30))]);
    assert!(payload_frequency_solver_policy(&payload, None).is_err());
    payload.insert("frequency_solver_preconditioner".into(), "bernstein_poisson_fp32".into());
    let policy = payload_frequency_solver_policy(&payload, None).unwrap().unwrap();
    assert_eq!(policy.preconditioner_workspace_bytes, Some(28u64 << 30));
    for wrong in [Value::from("12"), Value::from(1.5), Value::from(0), Value::from((64u64 << 30) + 1)] {
        payload.insert(key.to_owned(), wrong);
        assert!(payload_frequency_solver_policy(&payload, None).is_err());
    }
}

fn apply_pipeline_set_field(
    problem: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    let axis = payload_axis(payload, "axis", [0.0, 0.0, 1.0])?;
    let field_mt = payload_f64(payload, "field_mT")?.unwrap_or(50.0);
    apply_pipeline_external_field(problem, scaled_axis(axis, field_mt * 1e-3));
    Ok(())
}

fn apply_pipeline_set_current(
    problem: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    let axis = payload_axis(payload, "direction", [1.0, 0.0, 0.0])?;
    let current_density = payload_f64(payload, "current_density")?.unwrap_or(1e10);
    problem.current_density = Some(scaled_axis(axis, current_density));
    Ok(())
}

fn apply_pipeline_set_transport_current(
    problem: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    let module_id = payload_string(payload, "module_id")
        .filter(|value| !value.trim().is_empty())
        .context("study pipeline set_transport_current requires payload.module_id")?;
    let raw_values = payload
        .get("terminal_outward_current_density_Apm2")
        .and_then(Value::as_object)
        .context(
            "study pipeline set_transport_current requires payload.terminal_outward_current_density_Apm2 object",
        )?;
    if raw_values.is_empty() {
        bail!("study pipeline set_transport_current terminal map must not be empty");
    }
    let mut values = BTreeMap::new();
    for (boundary_id, raw_value) in raw_values {
        if boundary_id.trim().is_empty() {
            bail!("study pipeline set_transport_current boundary ids must be non-empty");
        }
        let value = match raw_value {
            Value::Number(number) => number.as_f64(),
            Value::String(text) => text.trim().parse::<f64>().ok(),
            _ => None,
        }
        .with_context(|| {
            format!(
                "study pipeline set_transport_current boundary '{}' must carry a finite A/m^2 value",
                boundary_id
            )
        })?;
        if !value.is_finite() {
            bail!(
                "study pipeline set_transport_current boundary '{}' must carry a finite A/m^2 value",
                boundary_id
            );
        }
        values.insert(boundary_id.as_str(), value);
    }

    let matching: Vec<_> = problem
        .current_modules
        .iter()
        .enumerate()
        .filter_map(|(index, module)| match module {
            fullmag_ir::CurrentModuleIR::CurrentTransport { name, .. } if name == &module_id => {
                Some(index)
            }
            _ => None,
        })
        .collect();
    let [module_index] = matching.as_slice() else {
        bail!(
            "study pipeline set_transport_current module_id '{}' must identify exactly one CurrentTransport",
            module_id
        );
    };
    let fullmag_ir::CurrentModuleIR::CurrentTransport { definition, .. } =
        &mut problem.current_modules[*module_index]
    else {
        unreachable!("matching index must identify CurrentTransport");
    };
    let definition = definition
        .as_mut()
        .context("study pipeline set_transport_current requires a complete transport definition")?;
    let electrode_ids: std::collections::BTreeSet<_> = definition
        .boundaries
        .iter()
        .filter_map(|boundary| match boundary {
            fullmag_ir::ChargeBoundaryIR::NormalCurrentElectrode { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    let supplied_ids: std::collections::BTreeSet<_> = values.keys().copied().collect();
    if supplied_ids != electrode_ids {
        let missing: Vec<_> = electrode_ids.difference(&supplied_ids).copied().collect();
        let unexpected: Vec<_> = supplied_ids.difference(&electrode_ids).copied().collect();
        bail!(
            "study pipeline set_transport_current must cover exactly the normal-current electrodes; missing={:?}, unexpected={:?}",
            missing,
            unexpected
        );
    }
    for boundary in &mut definition.boundaries {
        if let fullmag_ir::ChargeBoundaryIR::NormalCurrentElectrode {
            id,
            outward_current_density_apm2,
            ..
        } = boundary
        {
            *outward_current_density_apm2 = values[id.as_str()];
        }
    }
    Ok(())
}

fn apply_pipeline_set_spin_torque_enabled(
    problem: &mut ProblemIR,
    payload: &BTreeMap<String, Value>,
) -> Result<()> {
    let module_id = payload_string(payload, "module_id")
        .filter(|value| !value.trim().is_empty())
        .context("study pipeline set_spin_torque_enabled requires payload.module_id")?;
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .context("study pipeline set_spin_torque_enabled requires boolean payload.enabled")?;

    let typed_matches = problem
        .spin_torque_modules
        .iter()
        .filter(|module| match module {
            fullmag_ir::SpinTorqueModuleIR::Slonczewski { id, .. }
            | fullmag_ir::SpinTorqueModuleIR::ZhangLi { id, .. } => {
                id.as_deref() == Some(module_id.as_str())
            }
            fullmag_ir::SpinTorqueModuleIR::DriftDiffusionSpinTorque { id, .. }
            | fullmag_ir::SpinTorqueModuleIR::PrescribedSot { id, .. } => id == &module_id,
            fullmag_ir::SpinTorqueModuleIR::InterfaceCpp { .. }
            | fullmag_ir::SpinTorqueModuleIR::DriftDiffusion { .. }
            | fullmag_ir::SpinTorqueModuleIR::SpinOrbitTorque { .. } => false,
        })
        .count();
    if typed_matches != 1 {
        bail!(
            "study pipeline set_spin_torque_enabled module_id '{}' must identify exactly one typed spin torque module",
            module_id
        );
    }

    let graph = problem
        .physics_graph
        .as_mut()
        .and_then(Value::as_object_mut)
        .context("study pipeline set_spin_torque_enabled requires physics_graph.v1")?;
    if graph.get("schema_version").and_then(Value::as_str) != Some("physics_graph.v1") {
        bail!("study pipeline set_spin_torque_enabled requires physics_graph.v1");
    }
    let modules = graph
        .get_mut("modules")
        .and_then(Value::as_array_mut)
        .context("physics_graph.v1 modules must be an array")?;
    let matching_graph_indices: Vec<_> = modules
        .iter()
        .enumerate()
        .filter_map(|(index, module)| {
            (module.get("id").and_then(Value::as_str) == Some(module_id.as_str())
                && module.get("kind").and_then(Value::as_str) == Some("spin_torque"))
            .then_some(index)
        })
        .collect();
    let [module_index] = matching_graph_indices.as_slice() else {
        bail!(
            "study pipeline set_spin_torque_enabled module_id '{}' must identify exactly one physics_graph spin_torque module",
            module_id
        );
    };
    let activation = if enabled { "active" } else { "inactive" };
    modules[*module_index]
        .as_object_mut()
        .expect("matching graph module must be an object")
        .insert(
            "activation".to_string(),
            Value::String(activation.to_string()),
        );

    let edges = graph
        .get_mut("edges")
        .and_then(Value::as_array_mut)
        .context("physics_graph.v1 edges must be an array")?;
    for edge in edges {
        if edge.get("target_id").and_then(Value::as_str) == Some(module_id.as_str()) {
            edge.as_object_mut()
                .expect("physics graph edge must be an object")
                .insert("status".to_string(), Value::String(activation.to_string()));
        }
    }
    propagate_disabled_transport_pipeline(graph, &module_id)?;
    Ok(())
}

fn graph_module_is_active(module: &Value) -> bool {
    matches!(
        module.get("activation").and_then(Value::as_str),
        Some("active" | "configured")
    )
}

fn set_graph_module_activation(module: &mut Value, active: bool) {
    module
        .as_object_mut()
        .expect("physics graph module must be an object")
        .insert(
            "activation".to_string(),
            Value::String(if active { "active" } else { "inactive" }.to_string()),
        );
}

/// Propagate a stage-local torque action through its solved transport pipeline.
///
/// The typed torque node is the user-facing switch, but an inactive transport
/// consumer must not leave its upstream charge/spin solver executable during a
/// preparation stage.  Conversely, enabling the torque reactivates the same
/// source and transport nodes before the following run.  The graph remains
/// present for provenance in both cases.
#[doc(hidden)]
pub fn propagate_disabled_transport_pipeline(
    graph: &mut serde_json::Map<String, Value>,
    changed_torque_id: &str,
) -> Result<()> {
    let modules = graph
        .get("modules")
        .and_then(Value::as_array)
        .context("physics_graph.v1 modules must be an array")?;
    let snapshot = modules
        .iter()
        .map(|module| {
            (
                module
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                module
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                module
                    .get("depends_on")
                    .and_then(Value::as_array)
                    .map(|dependencies| {
                        dependencies
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                graph_module_is_active(module),
            )
        })
        .collect::<Vec<_>>();
    let changed = snapshot
        .iter()
        .find(|(id, kind, _, _)| id == changed_torque_id && kind == "spin_torque");
    let Some((_, _, changed_dependencies, _)) = changed else {
        return Ok(());
    };
    let affected_transport_ids = changed_dependencies
        .iter()
        .filter(|dependency| {
            snapshot
                .iter()
                .any(|(id, kind, _, _)| id == *dependency && kind == "spin_transport")
        })
        .cloned()
        .collect::<Vec<_>>();
    if affected_transport_ids.is_empty() {
        return Ok(());
    }

    let mut desired_transport = BTreeMap::new();
    let mut affected_sources = BTreeMap::<String, Vec<String>>::new();
    for transport_id in &affected_transport_ids {
        let consumers = snapshot
            .iter()
            .filter(|(_, kind, dependencies, _)| {
                kind == "spin_torque" && dependencies.iter().any(|id| id == transport_id)
            })
            .collect::<Vec<_>>();
        if consumers.is_empty() {
            continue;
        }
        desired_transport.insert(
            transport_id.clone(),
            consumers.iter().any(|(_, _, _, active)| *active),
        );
        if let Some((_, _, dependencies, _)) = snapshot
            .iter()
            .find(|(id, kind, _, _)| id == transport_id && kind == "spin_transport")
        {
            for source_id in dependencies {
                if snapshot
                    .iter()
                    .any(|(id, kind, _, _)| id == source_id && kind == "current_transport")
                {
                    affected_sources
                        .entry(source_id.clone())
                        .or_default()
                        .push(transport_id.clone());
                }
            }
        }
    }

    let mut desired_source = BTreeMap::new();
    for (source_id, transports) in &affected_sources {
        let active_dependent = snapshot.iter().any(|(id, kind, dependencies, active)| {
            id != source_id
                && dependencies
                    .iter()
                    .any(|dependency| dependency == source_id)
                && if kind == "spin_transport" {
                    transports
                        .iter()
                        .find_map(|transport_id| {
                            (id == transport_id).then(|| desired_transport[transport_id])
                        })
                        .unwrap_or(*active)
                } else {
                    *active
                }
        });
        desired_source.insert(source_id.clone(), active_dependent);
    }

    let modules = graph
        .get_mut("modules")
        .and_then(Value::as_array_mut)
        .context("physics_graph.v1 modules must be an array")?;
    for module in modules.iter_mut() {
        let id = module.get("id").and_then(Value::as_str).unwrap_or_default();
        let kind = module
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(active) = desired_source.get(id) {
            set_graph_module_activation(module, *active);
            continue;
        }
        if kind == "spin_transport" {
            if let Some(active) = desired_transport.get(id) {
                let source_active = module
                    .get("depends_on")
                    .and_then(Value::as_array)
                    .and_then(|dependencies| dependencies.first())
                    .and_then(Value::as_str)
                    .and_then(|source_id| desired_source.get(source_id))
                    .copied()
                    .unwrap_or(true);
                set_graph_module_activation(module, *active && source_active);
            }
        }
    }

    let module_status = modules
        .iter()
        .filter_map(|module| {
            Some((
                module.get("id")?.as_str()?.to_string(),
                graph_module_is_active(module),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    for module in modules.iter_mut() {
        let kind = module
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !matches!(kind, "spin_interface" | "spin_torque" | "oersted_field") {
            continue;
        }
        let dependencies = module
            .get("depends_on")
            .and_then(Value::as_array)
            .map(|values| values.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default();
        if dependencies
            .iter()
            .any(|dependency| module_status.get(*dependency) == Some(&false))
        {
            set_graph_module_activation(module, false);
        } else if matches!(kind, "spin_interface" | "oersted_field") {
            set_graph_module_activation(module, true);
        }
    }

    let module_status = modules
        .iter()
        .filter_map(|module| {
            Some((
                module.get("id")?.as_str()?.to_string(),
                module
                    .get("activation")
                    .and_then(Value::as_str)
                    .unwrap_or("inactive")
                    .to_string(),
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let edges = graph
        .get_mut("edges")
        .and_then(Value::as_array_mut)
        .context("physics_graph.v1 edges must be an array")?;
    for edge in edges {
        let Some(target_id) = edge.get("target_id").and_then(Value::as_str) else {
            continue;
        };
        let Some(status) = module_status.get(target_id) else {
            continue;
        };
        edge.as_object_mut()
            .expect("physics graph edge must be an object")
            .insert("status".to_string(), Value::String(status.clone()));
    }
    Ok(())
}

fn apply_stage_external_field(problem: &mut ProblemIR, value: &Value) -> Result<()> {
    if value.is_null() {
        problem
            .energy_terms
            .retain(|term| !matches!(term, fullmag_ir::EnergyTermIR::Zeeman { .. }));
        return Ok(());
    }
    let field: [f64; 3] = serde_json::from_value(value.clone())
        .context("stage external_field must be a 3-component finite vector in tesla")?;
    if !field.iter().all(|component| component.is_finite()) {
        bail!("stage external_field must be a 3-component finite vector in tesla");
    }
    apply_pipeline_external_field(problem, field);
    Ok(())
}

fn apply_pipeline_external_field(problem: &mut ProblemIR, field_t: [f64; 3]) {
    for term in &mut problem.energy_terms {
        if let fullmag_ir::EnergyTermIR::Zeeman { b } = term {
            *b = field_t;
            return;
        }
    }
    problem
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::Zeeman { b: field_t });
}

fn payload_axis(
    payload: &BTreeMap<String, Value>,
    key: &str,
    default_axis: [f64; 3],
) -> Result<[f64; 3]> {
    let Some(raw_value) = payload.get(key) else {
        return Ok(default_axis);
    };
    match raw_value {
        Value::Null => Ok(default_axis),
        Value::String(value) => {
            if value.trim().is_empty() {
                Ok(default_axis)
            } else {
                parse_axis_spec(value, key)
            }
        }
        Value::Array(values) => {
            if values.len() != 3 {
                bail!("payload field '{key}' must contain exactly 3 axis components");
            }
            let axis = [
                values[0].as_f64().ok_or_else(|| {
                    anyhow::anyhow!("invalid axis component for payload field '{key}'")
                })?,
                values[1].as_f64().ok_or_else(|| {
                    anyhow::anyhow!("invalid axis component for payload field '{key}'")
                })?,
                values[2].as_f64().ok_or_else(|| {
                    anyhow::anyhow!("invalid axis component for payload field '{key}'")
                })?,
            ];
            normalize_axis(axis, key)
        }
        _ => bail!("payload field '{key}' must be an axis string or 3-element array"),
    }
}

fn parse_axis_spec(raw: &str, key: &str) -> Result<[f64; 3]> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let axis = match lower.as_str() {
        "x" | "+x" => Some([1.0, 0.0, 0.0]),
        "-x" => Some([-1.0, 0.0, 0.0]),
        "y" | "+y" => Some([0.0, 1.0, 0.0]),
        "-y" => Some([0.0, -1.0, 0.0]),
        "z" | "+z" => Some([0.0, 0.0, 1.0]),
        "-z" => Some([0.0, 0.0, -1.0]),
        _ => None,
    };
    if let Some(axis) = axis {
        return Ok(axis);
    }
    let values: Vec<f64> = trimmed
        .split(',')
        .map(|component| {
            component
                .trim()
                .parse::<f64>()
                .with_context(|| format!("invalid axis component in payload field '{key}'"))
        })
        .collect::<Result<Vec<_>>>()?;
    if values.len() != 3 {
        bail!("payload field '{key}' must be a named axis or 3 comma-separated values");
    }
    normalize_axis([values[0], values[1], values[2]], key)
}

fn normalize_axis(axis: [f64; 3], key: &str) -> Result<[f64; 3]> {
    let norm = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if norm <= f64::EPSILON {
        bail!("payload field '{key}' must not be the zero vector");
    }
    Ok([axis[0] / norm, axis[1] / norm, axis[2] / norm])
}

fn scaled_axis(axis: [f64; 3], magnitude: f64) -> [f64; 3] {
    [
        axis[0] * magnitude,
        axis[1] * magnitude,
        axis[2] * magnitude,
    ]
}

fn linear_sweep_values(start: f64, stop: f64, steps: u64) -> Result<Vec<f64>> {
    if steps == 0 {
        bail!("linear sweep requires at least one point");
    }
    if steps == 1 {
        return Ok(vec![start]);
    }
    let denominator = (steps - 1) as f64;
    Ok((0..steps)
        .map(|index| {
            let t = index as f64 / denominator;
            start + (stop - start) * t
        })
        .collect())
}

#[cfg(test)]
mod nonlinear_orbit_payload_tests {
    use super::*;

    #[test]
    fn nonlinear_orbit_payload_binds_kind_dynamics_and_the_resolved_grid() {
        let base = ProblemIR::bootstrap_example();
        let mut payload = BTreeMap::from([
            ("kind".into(), serde_json::json!("nonlinear_dispersion")),
            ("entrypoint_kind".into(), serde_json::json!("custom_orbit")),
            ("integrator".into(), serde_json::json!("rk4")),
            ("fixed_timestep".into(), serde_json::json!(4.0e-14)),
            ("seed_angle_rad".into(), serde_json::json!(0.25)),
            ("frequency_seed_rad_s".into(), serde_json::json!(1.0e9)),
        ]);
        let stage = materialize_pipeline_nonlinear_dispersion(&base, &payload).unwrap();
        assert_eq!(stage.entrypoint_kind, "custom_orbit");
        assert_eq!(stage.ir.problem_meta.entrypoint_kind, stage.entrypoint_kind);
        let fullmag_ir::StudyIR::NonlinearDispersion { dynamics, orbit, .. } = stage.ir.study else {
            panic!("expected an orbit stage");
        };
        let fullmag_ir::DynamicsIR::Llg { integrator, fixed_timestep, .. } = dynamics else {
            panic!("expected LLG dynamics");
        };
        assert_eq!(integrator, "rk4");
        assert_eq!(fixed_timestep, Some(4.0e-14));
        assert_eq!(orbit.resolved_phase_counts(), (65, 131));
        payload.insert("phase_samples".into(), serde_json::json!(1u32 << 31));
        assert!(parse_nonlinear_orbit_payload(&payload).is_err());
        payload.remove("phase_samples");
        for kind in [serde_json::json!("run"), serde_json::json!(7)] {
            payload.insert("kind".into(), kind);
            assert!(parse_nonlinear_orbit_payload(&payload).is_err());
        }
    }

    #[test]
    fn nonlinear_orbit_payload_switches_timestep_policy_without_inheriting_the_old_one() {
        let base = ProblemIR::bootstrap_example();
        let mut dynamics = required_study_dynamics(&base.study, "test").unwrap();
        let mut payload = BTreeMap::from([
            ("integrator".into(), serde_json::json!("rk45")),
            ("adaptive_timestep".into(), serde_json::json!({
                "tolerance_mode": "advanced", "atol": 1.0e-7, "rtol": 1.0e-5,
                "dt_min": 1.0e-17, "safety": 0.8, "growth_limit": 1.8, "shrink_limit": 0.25
            })),
        ]);
        apply_spectral_dynamics_overrides(&mut dynamics, &payload).unwrap();
        let fullmag_ir::DynamicsIR::Llg { fixed_timestep, adaptive_timestep, .. } = &dynamics else {
            panic!("expected LLG dynamics");
        };
        assert!(fixed_timestep.is_none());
        assert_eq!(adaptive_timestep.as_ref().unwrap().rtol, 1.0e-5);
        payload.insert("fixed_timestep".into(), serde_json::json!(4.0e-14));
        assert!(apply_spectral_dynamics_overrides(&mut dynamics, &payload).is_err());
        payload.remove("adaptive_timestep");
        payload.insert("integrator".into(), serde_json::json!("rk4"));
        apply_spectral_dynamics_overrides(&mut dynamics, &payload).unwrap();
        let fullmag_ir::DynamicsIR::Llg { fixed_timestep, adaptive_timestep, .. } = dynamics else {
            panic!("expected LLG dynamics");
        };
        assert_eq!(fixed_timestep, Some(4.0e-14));
        assert!(adaptive_timestep.is_none());
    }

    #[test]
    fn orbit_payload_preserves_authored_values_and_rejects_unsupported_wavevector() {
        let mut payload = BTreeMap::from([
            ("seed_angle_rad".into(), serde_json::json!(1.1344640137963142)),
            ("frequency_seed_rad_s".into(), serde_json::json!("3040343244.0822")),
            ("harmonics".into(), serde_json::json!(3)),
        ]);
        let orbit = parse_nonlinear_orbit_payload(&payload).unwrap();
        assert_eq!(orbit.seed_angle_rad, 1.1344640137963142);
        assert_eq!(orbit.frequency_seed_rad_s, 3040343244.0822);
        assert_eq!(orbit.harmonics, 3);

        payload.insert("k_sampling".into(), serde_json::json!({"kind": "k_path"}));
        let error = parse_nonlinear_orbit_payload(&payload).unwrap_err();
        assert!(error.to_string().contains("unsupported nonlinear_dispersion payload field"));
    }

    #[test]
    fn driven_frc_pipeline_preserves_rf_and_rejects_conservative_fields() {
        let mut payload = BTreeMap::from([
            ("regime".into(), serde_json::json!("driven_frc")),
            ("harmonics".into(), serde_json::json!(1)),
            (
                "driven_response".into(),
                serde_json::json!({
                    "frequency_start_hz": 4.0e9,
                    "frequency_stop_hz": 3.0e9,
                    "excitation_field_a_per_m": [900.0, 0.0, 0.0],
                    "excitation_quadrature_field_a_per_m": [0.0, 900.0, 0.0],
                    "excitation_phase_rad": 0.25,
                    "continuation": {"max_steps": 650}
                }),
            ),
        ]);
        let orbit = parse_nonlinear_orbit_payload(&payload).unwrap();
        let response = orbit.driven_response.as_ref().unwrap();
        assert_eq!(response.frequency_start_hz, 4.0e9);
        assert_eq!(response.frequency_stop_hz, 3.0e9);
        assert_eq!(response.excitation_quadrature_field_a_per_m, [0.0, 900.0, 0.0]);
        assert_eq!(response.excitation_phase_rad, 0.25);
        assert_eq!(response.continuation.max_steps, 650);

        payload.insert("seed_angle_rad".into(), serde_json::json!(0.0));
        let error = parse_nonlinear_orbit_payload(&payload).unwrap_err();
        assert!(error.to_string().contains("driven_frc does not accept"));
    }

    #[test]
    fn auto_oscillator_payload_round_trips_single_point_and_palc_branch() {
        let payload = BTreeMap::from([
            ("regime".into(), serde_json::json!("auto_oscillator")),
            ("method".into(), serde_json::json!("hbm_s2")),
            ("seed_angle_rad".into(), serde_json::json!(0.25)),
            ("frequency_seed_rad_s".into(), serde_json::json!(1.2e9)),
            ("harmonics".into(), serde_json::json!(3)),
            (
                "auto_oscillator".into(),
                serde_json::json!({"current_density_a_per_m2": -2.0e11}),
            ),
        ]);
        let orbit = parse_nonlinear_orbit_payload(&payload).unwrap();
        assert_eq!(orbit.auto_oscillator.as_ref().unwrap().power_balance_rtol, 1.0e-6);
        assert_eq!(
            serde_json::from_value::<fullmag_ir::NonlinearOrbitParametersIR>(
                serde_json::to_value(&orbit).unwrap()
            )
            .unwrap(),
            orbit
        );

        let mut branch = payload.clone();
        branch.insert(
            "auto_oscillator".into(),
            serde_json::json!({
                "current_density_a_per_m2": -2.0e11,
                "second_current_density_a_per_m2": -3.0e11,
                "second_seed_angle_rad": 0.4,
                "second_frequency_seed_rad_s": 1.3e9,
                "continuation": {"max_steps": 12}
            }),
        );
        let orbit = parse_nonlinear_orbit_payload(&branch).unwrap();
        assert_eq!(
            orbit.auto_oscillator.as_ref().unwrap().continuation.as_ref().unwrap().max_steps,
            12
        );
        let mut stage_payload = branch.clone();
        stage_payload.insert("kind".into(), serde_json::json!("nonlinear_dispersion"));
        stage_payload.insert("entrypoint_kind".into(), serde_json::json!("auto_round_trip"));
        let stage = materialize_pipeline_nonlinear_dispersion(
            &ProblemIR::bootstrap_example(),
            &stage_payload,
        )
        .unwrap();
        let fullmag_ir::StudyIR::NonlinearDispersion { orbit: staged_orbit, .. } = stage.ir.study
        else {
            panic!("expected a nonlinear orbit stage");
        };
        assert_eq!(staged_orbit, orbit);

        let mut incomplete = branch.clone();
        incomplete
            .get_mut("auto_oscillator")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("second_seed_angle_rad");
        assert!(parse_nonlinear_orbit_payload(&incomplete)
            .unwrap_err()
            .to_string()
            .contains("requires all"));
        for field in ["waveguide", "action_target_j_s", "driven_response"] {
            let mut invalid = branch.clone();
            invalid.insert(field.into(), serde_json::json!({}));
            assert!(parse_nonlinear_orbit_payload(&invalid).is_err(), "accepted {field}");
        }
    }
}

#[cfg(test)]
mod eigen_sampling_selector_tests {
    use super::*;

    #[test]
    fn preserves_all_and_branch_selectors_while_clipping_explicit_indices() {
        let mode = |all_modes, indices, branches| fullmag_ir::OutputIR::EigenMode {
            field: "mode".to_string(),
            all_modes,
            indices,
            branches,
            sample_selector: None,
            profile: fullmag_ir::ModalStorageProfileIR::Scientific,
            legacy_export: false,
        };
        let base = fullmag_ir::SamplingIR {
            outputs: vec![
                mode(true, vec![], vec![]),
                mode(false, vec![], vec![8]),
                mode(false, vec![0, 3], vec![]),
                mode(false, vec![3], vec![]),
                mode(false, vec![], vec![]),
            ],
            table_autosave: None,
            stage_autosave: None,
        };
        let sampled = eigen_sampling_from(&base, 2);
        let modes: Vec<_> = sampled.outputs.iter().filter_map(|output| match output {
            fullmag_ir::OutputIR::EigenMode { all_modes, indices, branches, .. } =>
                Some((*all_modes, indices.clone(), branches.clone())),
            _ => None,
        }).collect();
        assert_eq!(modes, vec![
            (true, vec![], vec![]),
            (false, vec![], vec![8]),
            (false, vec![0], vec![]),
        ]);
    }
}

#[cfg(test)]
mod pipeline_eigen_solver_policy_tests {
    use super::*;

    fn time_evolution_base() -> ProblemIR {
        let base = ProblemIR::bootstrap_example();
        assert!(matches!(
            &base.study,
            fullmag_ir::StudyIR::TimeEvolution { .. }
        ));
        base
    }

    fn policy_from_stage(
        stage: &ResolvedScriptStage,
    ) -> Option<fullmag_ir::FemEigenSolverPolicyIR> {
        stage
            .ir
            .problem_meta
            .runtime_metadata
            .get("modal_solver_policy")
            .cloned()
            .map(serde_json::from_value::<fullmag_ir::FemEigenSolverPolicyIR>)
            .transpose()
            .expect("materialized solver policy should match its typed IR model")
    }

    fn eigenmode_pipeline_stage(base: ProblemIR) -> ResolvedScriptStage {
        let config = ScriptExecutionConfig {
            ir: base,
            antenna_inventory: ScriptAntennaAuthoringInventory::default(),
            shared_geometry_assets: None,
            default_until_seconds: None,
            study_pipeline: Some(StudyPipelineDocument {
                version: "study_pipeline.v1".to_string(),
                nodes: vec![StudyPipelineNode::Primitive {
                    id: "eigenmodes".to_string(),
                    label: "Eigenmodes".to_string(),
                    enabled: true,
                    notes: None,
                    source: None,
                    stage_kind: "eigenmodes".to_string(),
                    payload: BTreeMap::new(),
                }],
            }),
            stages: Vec::new(),
        };
        let mut stages = materialize_script_stages_with_output_policy_bounded(
            config,
            fullmag_ir::configure_project_autosave_policy,
            1,
        )
        .expect("eigenmodes pipeline should materialize");
        assert_eq!(stages.len(), 1, "expected exactly one pipeline stage");
        stages.remove(0)
    }

    #[test]
    fn authored_bdmm_basis_survives_pipeline_lowering() {
        let payload = serde_json::from_value::<BTreeMap<String, Value>>(serde_json::json!({
            "eigen_operator": "bdmm",
            "bdmm_harmonics": 0,
            "bdmm_thickness_modes": 3
        }))
        .unwrap();
        assert_eq!(
            payload_eigen_operator(&payload, fullmag_ir::EigenOperatorIR::LinearizedLlg).unwrap(),
            fullmag_ir::EigenOperatorIR::Bdmm(fullmag_ir::BlochBasisIR {
                harmonics: Some(0),
                thickness_modes: Some(3),
            })
        );
        let mut full = payload.clone();
        full.remove("bdmm_harmonics");
        full.remove("bdmm_thickness_modes");
        assert_eq!(
            payload_eigen_operator(&full, fullmag_ir::EigenOperatorIR::LinearizedLlg).unwrap(),
            fullmag_ir::EigenOperatorIR::Bdmm(fullmag_ir::BlochBasisIR::default())
        );
        for invalid in [serde_json::json!(0), serde_json::json!(-1), serde_json::json!(1.5)] {
            let mut invalid_payload = payload.clone();
            invalid_payload.insert("bdmm_thickness_modes".to_string(), invalid);
            assert!(payload_eigen_operator(&invalid_payload, fullmag_ir::EigenOperatorIR::LinearizedLlg).is_err());
        }
    }

    #[test]
    fn authored_fem_floquet_eigen_configuration_survives_pipeline_lowering() {
        let mut base = time_evolution_base();
        base.backend_policy.requested_backend = fullmag_ir::BackendTarget::Fem;
        let payload = serde_json::from_value::<BTreeMap<String, Value>>(serde_json::json!({
            "eigen_count": "4",
            "eigen_calculation_mode": "dispersion_modal",
            "eigen_target": "frequency_window",
            "eigen_frequency_min": "9.5e9",
            "eigen_frequency_max": "1.05e10",
            "eigen_operator": "full_2x2",
            "eigen_include_demag": true,
            "eigen_equilibrium_source": "relax",
            "eigen_equilibrium_artifact": "",
            "eigen_normalization": "unit_l2",
            "eigen_damping_policy": "ignore",
            "eigen_k_vector": "",
            "eigen_k_path": "-60:-60000000,0,0; Γ:0,0,0; +60:60000000,0,0 | samples=12,12",
            "eigen_spin_wave_bc": {
                "kind": "floquet",
                "pair_ids": ["x_periodic", "y_periodic"],
                "phase_convention": "exp_minus_i_k_dot_delta_r"
            },
            "eigen_magnetostatic_bc": "floquet_airbox"
        }))
        .unwrap();
        let config = ScriptExecutionConfig {
            ir: base,
            antenna_inventory: ScriptAntennaAuthoringInventory::default(),
            shared_geometry_assets: None,
            default_until_seconds: None,
            study_pipeline: Some(StudyPipelineDocument {
                version: "study_pipeline.v1".to_string(),
                nodes: vec![StudyPipelineNode::Primitive {
                    id: "cofeb-floquet-eigenmodes".to_string(),
                    label: "CoFeB Floquet eigenmodes".to_string(),
                    enabled: true,
                    notes: None,
                    source: Some("script_imported".to_string()),
                    stage_kind: "eigenmodes".to_string(),
                    payload,
                }],
            }),
            stages: Vec::new(),
        };

        let stages = materialize_script_stages_with_output_policy_bounded(
            config,
            fullmag_ir::configure_project_autosave_policy,
            1,
        )
        .expect("authored FEM eigenmode stage should materialize through the normal entrypoint");
        assert_eq!(stages.len(), 1);
        let stage = &stages[0];
        assert_eq!(
            stage.ir.backend_policy.requested_backend,
            fullmag_ir::BackendTarget::Fem
        );
        let fullmag_ir::StudyIR::Eigenmodes {
            operator,
            target,
            equilibrium,
            k_sampling,
            spin_wave_bc,
            magnetostatic_bc,
            sampling,
            ..
        } = &stage.ir.study
        else {
            panic!("the pipeline stage should lower to an eigenmodes study");
        };
        assert_eq!(operator.kind, fullmag_ir::EigenOperatorIR::Full2x2);
        assert!(operator.include_demag);
        assert_eq!(
            target,
            &fullmag_ir::EigenTargetIR::FrequencyWindow {
                frequency_min_hz: 9.5e9,
                frequency_max_hz: 1.05e10,
            }
        );
        assert_eq!(
            equilibrium,
            &fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
        );
        assert_eq!(
            k_sampling.as_ref(),
            Some(&fullmag_ir::KSamplingIR::Path {
                points: vec![
                    fullmag_ir::KPointIR {
                        label: Some("-60".to_string()),
                        k_vector: [-60.0e6, 0.0, 0.0],
                    },
                    fullmag_ir::KPointIR {
                        label: Some("Γ".to_string()),
                        k_vector: [0.0; 3],
                    },
                    fullmag_ir::KPointIR {
                        label: Some("+60".to_string()),
                        k_vector: [60.0e6, 0.0, 0.0],
                    },
                ],
                samples_per_segment: vec![12, 12],
                closed: false,
            })
        );
        assert_eq!(
            spin_wave_bc.kind(),
            fullmag_ir::SpinWaveBoundaryKindIR::Floquet
        );
        assert_eq!(
            spin_wave_bc.boundary_pair_ids(),
            vec!["x_periodic", "y_periodic"]
        );
        assert_eq!(
            serde_json::to_value(spin_wave_bc).unwrap()["phase_convention"],
            serde_json::json!("exp_minus_i_k_dot_delta_r")
        );
        assert!(sampling.outputs.contains(&fullmag_ir::OutputIR::DispersionCurve {
            name: "dispersion".to_string(),
            include_branch_table: true,
        }));
        assert_eq!(
            magnetostatic_bc,
            &fullmag_ir::MagnetostaticBoundaryConditionIR::FloquetAirbox
        );
    }

    #[test]
    fn eigen_k_path_matches_authoring_default_and_shared_sample_syntax() {
        let default_path = parse_eigen_k_path("-60000000,0,0; 0,0,0; 60000000,0,0")
            .expect("an omitted sample option should use the authoring default");
        let fullmag_ir::KSamplingIR::Path {
            points,
            samples_per_segment,
            closed,
        } = default_path
        else {
            panic!("the authoring path should materialize as path sampling");
        };
        assert_eq!(
            points
                .iter()
                .map(|point| point.label.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("k0"), Some("k1"), Some("k2")]
        );
        assert_eq!(samples_per_segment, vec![41, 41]);
        assert!(!closed);

        let shared_samples =
            parse_eigen_k_path("-1,0,0; 0,0,0; 1,0,0 | samples_per_segment=7; closed=yes")
                .expect("one sample count should broadcast over a closed path");
        let fullmag_ir::KSamplingIR::Path {
            samples_per_segment,
            closed,
            ..
        } = shared_samples
        else {
            panic!("the authoring path should materialize as path sampling");
        };
        assert_eq!(samples_per_segment, vec![7, 7, 7]);
        assert!(closed);

        assert!(parse_eigen_k_path("G:NaN,0,0; X:1,0,0 | samples=2").is_err());
    }

    #[test]
    fn pipeline_eigenmodes_without_prior_eigen_outputs_use_canonical_spectrum() {
        let time_evolution = time_evolution_base();
        let relaxation = materialize_pipeline_relax(&time_evolution, &BTreeMap::new())
            .expect("time-evolution base should materialize a relaxation stage");

        for (base_kind, base) in [
            ("time-evolution", &time_evolution),
            ("relaxation", &relaxation.ir),
        ] {
            assert!(
                base.study.sampling().outputs.iter().all(|output| !matches!(
                    output,
                    fullmag_ir::OutputIR::EigenSpectrum { .. }
                        | fullmag_ir::OutputIR::EigenMode { .. }
                        | fullmag_ir::OutputIR::DispersionCurve { .. }
                )),
                "{base_kind} base should not contain prior eigen outputs"
            );

            let stage = eigenmode_pipeline_stage((*base).clone());
            let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &stage.ir.study else {
                panic!("{base_kind} base should materialize an eigenmodes stage");
            };
            assert_eq!(
                sampling.outputs,
                vec![fullmag_ir::OutputIR::EigenSpectrum {
                    quantity: fullmag_ir::CANONICAL_EIGEN_SPECTRUM_QUANTITY.to_string(),
                    scope: None,
                    fourier_projection: None,
                }],
                "{base_kind} base should receive only the canonical spectrum fallback"
            );
            stage.ir.validate().unwrap_or_else(|errors| {
                panic!("{base_kind} fallback should produce valid active IR: {errors:?}")
            });
        }
    }

    #[test]
    fn pipeline_eigenmodes_preserve_explicit_eigen_outputs() {
        let explicit_outputs = vec![
            fullmag_ir::OutputIR::EigenSpectrum {
                quantity: fullmag_ir::CANONICAL_EIGEN_SPECTRUM_QUANTITY.to_string(),
                scope: None,
                fourier_projection: None,
            },
            fullmag_ir::OutputIR::EigenMode {
                field: "mode".to_string(),
                all_modes: false,
                indices: vec![1],
                branches: Vec::new(),
                sample_selector: None,
                profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                legacy_export: false,
            },
        ];
        let mut base = time_evolution_base();
        let fullmag_ir::StudyIR::TimeEvolution { sampling, .. } = &mut base.study else {
            unreachable!("time_evolution_base returns a time-evolution study");
        };
        sampling.outputs = explicit_outputs.clone();

        let stage = eigenmode_pipeline_stage(base);
        let fullmag_ir::StudyIR::Eigenmodes { sampling, .. } = &stage.ir.study else {
            panic!("time-evolution base should materialize an eigenmodes stage");
        };
        assert_eq!(sampling.outputs, explicit_outputs);
        stage.ir.validate().expect("explicit canonical eigen outputs remain valid");
    }

    #[test]
    fn explicit_stage_policy_overrides_time_evolution_base_metadata() {
        let mut base = time_evolution_base();
        let base_policy = serde_json::json!({
            "residual_tolerance": 1.0e-3,
            "max_outer_iterations": 12,
            "max_linear_iterations": 34,
        });
        base.problem_meta
            .runtime_metadata
            .insert("modal_solver_policy".to_string(), base_policy.clone());
        base.problem_meta
            .runtime_metadata
            .insert("stage_marker".to_string(), serde_json::json!("preserve"));
        let payload = BTreeMap::from([
            ("eigen_count".to_string(), serde_json::json!("4")),
            ("eigen_solver_rtol".to_string(), serde_json::json!("1e-8")),
            (
                "eigen_solver_max_outer_iterations".to_string(),
                serde_json::json!("56"),
            ),
            (
                "eigen_solver_max_linear_iterations".to_string(),
                serde_json::json!("78"),
            ),
        ]);

        let stage = materialize_pipeline_eigenmodes(&base, &payload).unwrap();
        let policy = policy_from_stage(&stage).expect("explicit policy should be materialized");
        assert_eq!(policy.residual_tolerance, Some(1.0e-8));
        assert_eq!(policy.max_outer_iterations, Some(56));
        assert_eq!(policy.max_linear_iterations, Some(78));
        assert_eq!(
            stage.ir.problem_meta.runtime_metadata["stage_marker"],
            "preserve"
        );
        assert_eq!(
            base.problem_meta.runtime_metadata["modal_solver_policy"],
            base_policy
        );
        match &stage.ir.study {
            fullmag_ir::StudyIR::Eigenmodes { count, .. } => assert_eq!(*count, 4),
            other => panic!("expected materialized eigenmodes study, got {other:?}"),
        }
    }

    #[test]
    fn absent_policy_keys_preserve_legacy_metadata_without_inventing_defaults() {
        let mut base = time_evolution_base();
        base.problem_meta
            .runtime_metadata
            .insert("stage_marker".to_string(), serde_json::json!("preserve"));
        let legacy_policy = serde_json::json!({
            "residual_tolerance": 1.0e-4,
            "max_outer_iterations": 11,
            "max_linear_iterations": 22,
        });
        base.problem_meta
            .runtime_metadata
            .insert("modal_solver_policy".to_string(), legacy_policy.clone());

        let stage = materialize_pipeline_eigenmodes(&base, &BTreeMap::new()).unwrap();
        assert_eq!(
            stage.ir.problem_meta.runtime_metadata["modal_solver_policy"],
            legacy_policy
        );
        assert_eq!(
            stage.ir.problem_meta.runtime_metadata["stage_marker"],
            "preserve"
        );

        let no_policy_base = time_evolution_base();
        let no_policy_stage =
            materialize_pipeline_eigenmodes(&no_policy_base, &BTreeMap::new()).unwrap();
        assert!(!no_policy_stage
            .ir
            .problem_meta
            .runtime_metadata
            .contains_key("modal_solver_policy"));
    }

    #[test]
    fn blank_policy_fields_clear_and_absent_siblings_keep_their_base_values() {
        let mut base = time_evolution_base();
        base.problem_meta.runtime_metadata.insert(
            "modal_solver_policy".to_string(),
            serde_json::json!({
                "residual_tolerance": 1.0e-4,
                "max_outer_iterations": 11,
                "max_linear_iterations": 22,
            }),
        );
        let partial_clear =
            BTreeMap::from([("eigen_solver_rtol".to_string(), serde_json::json!(""))]);
        let stage = materialize_pipeline_eigenmodes(&base, &partial_clear).unwrap();
        let policy = policy_from_stage(&stage).expect("remaining base fields should be retained");
        assert_eq!(policy.residual_tolerance, None);
        assert_eq!(policy.max_outer_iterations, Some(11));
        assert_eq!(policy.max_linear_iterations, Some(22));

        let explicit_clear = BTreeMap::from([
            ("eigen_solver_rtol".to_string(), serde_json::json!(null)),
            (
                "eigen_solver_max_outer_iterations".to_string(),
                serde_json::json!(""),
            ),
            (
                "eigen_solver_max_linear_iterations".to_string(),
                serde_json::json!(null),
            ),
        ]);
        let cleared_stage = materialize_pipeline_eigenmodes(&base, &explicit_clear).unwrap();
        assert!(!cleared_stage
            .ir
            .problem_meta
            .runtime_metadata
            .contains_key("modal_solver_policy"));
    }

    #[test]
    fn malformed_and_nonpositive_policy_values_fail_during_materialization() {
        let base = time_evolution_base();
        for (key, value) in [
            ("eigen_solver_rtol", serde_json::json!("not-a-number")),
            ("eigen_solver_rtol", serde_json::json!(0.0)),
            ("eigen_solver_rtol", serde_json::json!("NaN")),
            ("eigen_solver_rtol", serde_json::json!("inf")),
            ("eigen_solver_max_outer_iterations", serde_json::json!(1.5)),
            (
                "eigen_solver_max_linear_iterations",
                serde_json::json!(u64::from(i32::MAX as u32) + 1),
            ),
            ("eigen_solver_max_outer_iterations", serde_json::json!("0")),
            ("eigen_solver_max_linear_iterations", serde_json::json!(0)),
        ] {
            let payload = BTreeMap::from([(key.to_string(), value)]);
            let error = materialize_pipeline_eigenmodes(&base, &payload)
                .expect_err("invalid solver policy must fail before a stage can be solved");
            assert!(error.to_string().contains(key), "{error}");
        }
    }
}

#[cfg(test)]
mod pipeline_relax_solver_payload_tests {
    use super::*;

    fn relax_node(id: &str, payload: Value) -> StudyPipelineNode {
        StudyPipelineNode::Primitive {
            id: id.to_string(),
            label: id.to_string(),
            enabled: true,
            notes: None,
            source: None,
            stage_kind: "relax".to_string(),
            payload: serde_json::from_value(payload)
                .expect("fixture relax payload must be a JSON object"),
        }
    }

    fn materialize_relax_nodes(
        base: ProblemIR,
        nodes: Vec<StudyPipelineNode>,
    ) -> Result<Vec<ResolvedScriptStage>> {
        materialize_script_stages_with_output_policy_bounded(
            ScriptExecutionConfig {
                ir: base,
                antenna_inventory: ScriptAntennaAuthoringInventory::default(),
                shared_geometry_assets: None,
                default_until_seconds: None,
                study_pipeline: Some(StudyPipelineDocument {
                    version: "study_pipeline.v1".to_string(),
                    nodes,
                }),
                stages: Vec::new(),
            },
            fullmag_ir::configure_project_autosave_policy,
            8,
        )
    }

    fn dynamics(stage: &ResolvedScriptStage) -> &fullmag_ir::DynamicsIR {
        let fullmag_ir::StudyIR::Relaxation {
            dynamics: Some(dynamics),
            ..
        } = &stage.ir.study
        else {
            panic!("expected a relaxation stage with LLG dynamics");
        };
        dynamics
    }

    #[test]
    fn pipeline_relax_payloads_materialize_canonical_controls_per_stage() {
        let mut base = ProblemIR::bootstrap_example();
        for material in &mut base.materials {
            material.damping = 0.45;
        }

        let stages = materialize_relax_nodes(
            base.clone(),
            vec![
                relax_node(
                    "adaptive",
                    serde_json::json!({
                        "kind": "relax",
                        "algorithm": "llg_overdamped",
                        "integrator": "dp54",
                        "relax_alpha": 0.25,
                        "field_refresh": {"demag_interval_s": 2e-12},
                        "adaptive_timestep": {
                            "tolerance_mode": "advanced",
                            "atol": 1e-6,
                            "rtol": 1e-3,
                            "dt_initial": 2e-15,
                            "dt_min": 1e-16,
                            "dt_max": 1e-12,
                            "safety": 0.9,
                            "growth_limit": 2.0,
                            "shrink_limit": 0.2
                        }
                    }),
                ),
                relax_node(
                    "fixed",
                    serde_json::json!({
                        "kind": "relax",
                        "relax_algorithm": "llg_overdamped",
                        "integrator": "heun",
                        "relax_alpha": "0.7",
                        "fixed_timestep": "5e-14",
                        "dt": "5e-14"
                    }),
                ),
                relax_node(
                    "max-error-alias",
                    serde_json::json!({
                        "kind": "relax",
                        "relax_algorithm": "llg_overdamped",
                        "solver": "bs23",
                        "relax_alpha": 0.8,
                        "max_err": "1e-5",
                        "dt_initial": "2e-15",
                        "dt_min": "1e-16",
                        "dt_max": "1e-12"
                    }),
                ),
                relax_node(
                    "deprecated-max-error",
                    serde_json::json!({
                        "kind": "relax",
                        "algorithm": "llg_overdamped",
                        "solver": "dp54",
                        "relax_alpha": 0.9,
                        "dt": "auto",
                        "max_error": "1e-4",
                        "dt_min": "1e-16",
                        "dt_max": "1e-12"
                    }),
                ),
            ],
        )
        .expect("valid Scene pipeline Relax payloads should materialize");

        assert_eq!(stages.len(), 4);
        let fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep: Some(adaptive),
            field_refresh: Some(field_refresh),
            ..
        } = dynamics(&stages[0])
        else {
            panic!("first stage should retain its adaptive dynamics");
        };
        assert_eq!(integrator, "rk45", "Python's dp54 alias resolves to rk45");
        assert_eq!(*fixed_timestep, None);
        assert_eq!(adaptive.tolerance_mode, fullmag_ir::AdaptiveToleranceModeIR::Advanced);
        assert_eq!(adaptive.atol, 1e-6);
        assert_eq!(adaptive.rtol, 1e-3);
        assert_eq!(adaptive.dt_initial, Some(2e-15));
        assert_eq!(adaptive.dt_min, 1e-16);
        assert_eq!(adaptive.dt_max, Some(1e-12));
        assert_eq!(adaptive.safety, 0.9);
        assert_eq!(adaptive.growth_limit, 2.0);
        assert_eq!(adaptive.shrink_limit, 0.2);
        assert_eq!(field_refresh.demag_interval_s, Some(2e-12));

        let fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep,
            ..
        } = dynamics(&stages[1])
        else {
            panic!("second stage should retain its fixed dynamics");
        };
        assert_eq!(integrator, "heun");
        assert_eq!(*fixed_timestep, Some(5e-14));
        assert_eq!(*adaptive_timestep, None);

        let fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep: Some(adaptive),
            ..
        } = dynamics(&stages[2])
        else {
            panic!("third stage should materialize the max_err convenience policy");
        };
        assert_eq!(integrator, "rk23", "Python's bs23 alias resolves to rk23");
        assert_eq!(*fixed_timestep, None);
        assert_eq!(adaptive.tolerance_mode, fullmag_ir::AdaptiveToleranceModeIR::MaxError);
        assert_eq!(adaptive.atol, 1e-5);
        assert_eq!(adaptive.rtol, 0.0);
        assert_eq!(adaptive.dt_initial, Some(2e-15));
        assert_eq!(adaptive.dt_min, 1e-16);
        assert_eq!(adaptive.dt_max, Some(1e-12));

        let fullmag_ir::DynamicsIR::Llg {
            integrator,
            fixed_timestep,
            adaptive_timestep: Some(adaptive),
            ..
        } = dynamics(&stages[3])
        else {
            panic!("fourth stage should materialize the deprecated max_error alias");
        };
        assert_eq!(integrator, "rk45");
        assert_eq!(*fixed_timestep, None);
        assert_eq!(adaptive.tolerance_mode, fullmag_ir::AdaptiveToleranceModeIR::MaxError);
        assert_eq!(adaptive.atol, 1e-4);
        assert_eq!(adaptive.rtol, 0.0);
        assert_eq!(adaptive.dt_initial, None);
        assert_eq!(adaptive.dt_min, 1e-16);
        assert_eq!(adaptive.dt_max, Some(1e-12));

        for (stage, expected_alpha) in stages.iter().zip([0.25, 0.7, 0.8, 0.9]) {
            let magnetic_materials = stage
                .ir
                .magnets
                .iter()
                .map(|magnet| magnet.material.as_str())
                .collect::<BTreeSet<_>>();
            assert!(!magnetic_materials.is_empty());
            assert!(stage
                .ir
                .materials
                .iter()
                .filter(|material| magnetic_materials.contains(material.name.as_str()))
                .all(|material| material.damping == expected_alpha));
            stage
                .ir
                .validate()
                .unwrap_or_else(|errors| panic!("materialized Relax IR must validate: {errors:?}"));
        }
        assert!(base
            .materials
            .iter()
            .all(|material| material.damping == 0.45));
    }

    #[test]
    fn pipeline_relax_rejects_conflicting_or_unsupported_llg_controls() {
        let base = ProblemIR::bootstrap_example();
        for payload in [
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "max_error": 1e-5,
                "max_err": 1e-5,
                "dt_min": 1e-16,
                "dt_max": 1e-12
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "fixed_timestep": 1e-13,
                "adaptive_timestep": {
                    "tolerance_mode": "advanced",
                    "atol": 1e-6,
                    "rtol": 1e-3,
                    "dt_initial": null,
                    "dt_min": 1e-16,
                    "dt_max": 1e-12,
                    "safety": 0.9,
                    "growth_limit": 2.0,
                    "shrink_limit": 0.2
                }
            }),
            serde_json::json!({
                "relax_algorithm": "projected_gradient_bb",
                "max_err": 1e-5,
                "dt_min": 1e-16,
                "dt_max": 1e-12
            }),
            serde_json::json!({
                "algorithm": "projected_gradient_bb",
                "dt": "1e-13"
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "integrator": "not-a-supported-integrator",
                "fixed_timestep": 1e-13
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "integrator": "heun",
                "solver": "rk4",
                "fixed_timestep": 1e-13
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "fixed_timestep": 1e-13,
                "dt": 2e-13
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "max_err": 1e-5,
                "dt_min": 1e-16
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "adaptive_timestep": {
                    "tolerance_mode": "advanced",
                    "atol": 1e-6,
                    "rtol": 1e-3,
                    "dt_initial": null,
                    "dt_min": 1e-12,
                    "dt_max": 1e-13,
                    "safety": 0.9,
                    "growth_limit": 2.0,
                    "shrink_limit": 0.2
                }
            }),
            serde_json::json!({
                "relax_algorithm": "llg_overdamped",
                "relax_alpha": "NaN",
                "fixed_timestep": 1e-13
            }),
        ] {
            let error = materialize_relax_nodes(base.clone(), vec![relax_node("relax", payload)])
                .expect_err("invalid or dropped Relax controls must fail before acceptance");
            assert!(!error.to_string().is_empty());
        }
    }
}
