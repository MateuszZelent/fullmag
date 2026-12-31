use super::*;
use crate::script_stage_contract::ResolvedScriptStageAction;
use crate::script_stage_contract::ScriptAntennaAuthoringInventory;
use fullmag_ir::ProblemIR;
use serde_json::json;

#[test]
fn standalone_antenna_pipeline_replans_without_conflating_authored_and_physical_ids() {
    let input: ScriptExecutionConfig = serde_json::from_str(include_str!(
        "../../../tests/fixtures/runtime/antenna-standalone-pipeline.json"
    ))
    .unwrap();
    let expected_plan = serde_json::to_value(fullmag_plan::plan(&input.ir).unwrap()).unwrap();
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap();
    assert_eq!(compiled.executions.len(), 2);
    assert_ne!(
        compiled.executions[0].execution_id,
        compiled.executions[1].execution_id
    );
    assert!(compiled.nodes[0].execution_ids.is_empty());
    for (index, owner) in ["first-inspection", "repeat-inspection"].iter().enumerate() {
        let execution = &compiled.executions[index];
        let stage = &execution.stage;
        let provenance = stage.provenance.as_ref().unwrap();
        assert_eq!(provenance.authored_step_id, *owner);
        assert_eq!(provenance.ancestor_group_ids, vec!["antenna-group"]);
        assert_eq!(provenance.expansion_index, 0);
        assert_eq!(
            stage.ir.problem_meta.runtime_metadata["active_stage_id"],
            *owner
        );
        assert_eq!(stage.until_seconds, 0.0);
        assert!(stage.ir.magnets.is_empty());
        assert!(stage.ir.energy_terms.is_empty());
        assert_eq!(stage.ir.antenna_field_solve_stages.len(), 1);
        let Some(ResolvedScriptStageAction::AntennaExternalLeadInspection {
            input, output_id, ..
        }) = &stage.action
        else {
            panic!("raw external-lead inspection must not become a field basis or LLG stage");
        };
        assert_eq!(input.stage.id, "inspect_antenna");
        assert_eq!(input.port.id, "port");
        assert_eq!(output_id, "inspection");
        let plan = fullmag_plan::plan(&stage.ir).unwrap();
        assert_eq!(serde_json::to_value(plan).unwrap(), expected_plan);
        assert_eq!(
            compiled.nodes[index + 1].execution_ids,
            vec![execution.execution_id.clone()]
        );
    }
}

fn config() -> ScriptExecutionConfig {
    ScriptExecutionConfig {
        ir: ProblemIR::bootstrap_example(),
        antenna_inventory: ScriptAntennaAuthoringInventory::default(),
        shared_geometry_assets: None,
        default_until_seconds: None,
        study_pipeline: Some(serde_json::from_value(json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {"node_kind": "group", "id": "outer", "label": "Outer", "children": [
                    {"node_kind": "primitive", "id": "current", "label": "Current", "stage_kind": "set_current",
                     "payload": {"current_density": 123.0, "direction": [0, 1, 0]}},
                    {"node_kind": "macro", "id": "macro", "label": "Relax and run", "macro_kind": "relax_run",
                     "config": {"run_until_seconds": 1e-12}}
                ]},
                {"node_kind": "group", "id": "off", "label": "Off", "enabled": false, "children": [
                    {"node_kind": "primitive", "id": "off-child", "label": "Not executed", "stage_kind": "unsupported"}
                ]},
                {"node_kind": "primitive", "id": "trailing-current", "label": "Trailing edit", "stage_kind": "set_current",
                 "payload": {"current_density": 456.0}}
            ]
        })).unwrap()),
        stages: Vec::new(),
    }
}

fn captured_field_pipeline(first_payload: serde_json::Value) -> ScriptExecutionConfig {
    let mut input = config();
    input
        .ir
        .energy_terms
        .push(fullmag_ir::EnergyTermIR::Zeeman {
            b: [0.099, 0.0, 0.0],
        });
    input.study_pipeline = Some(
        serde_json::from_value(json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {"node_kind": "primitive", "id": "relax", "label": "Relax", "stage_kind": "relax",
                 "source": "script_imported", "payload": first_payload},
                {"node_kind": "primitive", "id": "run", "label": "Run", "stage_kind": "run",
                 "source": "script_imported", "payload": {
                     "until_seconds": 1e-12, "external_field": [0.01, 0.0, 0.0],
                     "gilbert_damping_by_object": {"strip": 0.15}
                 }},
                {"node_kind": "primitive", "id": "inherits", "label": "Inherits", "stage_kind": "run",
                 "source": "script_imported", "payload": {"until_seconds": 2e-12}}
            ]
        }))
        .unwrap(),
    );
    input
}

#[test]
fn imported_run_and_relax_replay_uniform_fields_without_changing_the_base_ir() {
    for (capture, expected) in [
        (json!(null), None),
        (json!([0.0, 0.0, 0.0]), Some([0.0; 3])),
    ] {
        let input = captured_field_pipeline(json!({"max_steps": 4, "external_field": capture}));
        let compiled = materialize_script_pipeline_with_output_policy_bounded(
            input,
            fullmag_ir::configure_project_autosave_policy,
            3,
        )
        .unwrap();
        let fields: Vec<_> = compiled
            .executions
            .iter()
            .map(|execution| {
                let ir = &execution.stage.ir;
                assert!(ir
                    .energy_terms
                    .iter()
                    .any(|term| matches!(term, fullmag_ir::EnergyTermIR::Exchange)));
                ir.energy_terms.iter().find_map(|term| match term {
                    fullmag_ir::EnergyTermIR::Zeeman { b } => Some(*b),
                    _ => None,
                })
            })
            .collect();
        assert_eq!(
            fields,
            vec![expected, Some([0.01, 0.0, 0.0]), Some([0.099, 0.0, 0.0])]
        );
        assert_eq!(compiled.executions[1].stage.ir.materials[0].damping, 0.15);
        assert_eq!(compiled.executions[2].stage.ir.materials[0].damping, 0.02);
    }
}

#[test]
fn accepted_field_capture_rejects_invalid_vectors_and_ui_owned_overrides() {
    let malformed =
        captured_field_pipeline(json!({"max_steps": 4, "external_field": [0.0, true, 0.0]}));
    let mut ui_owned =
        captured_field_pipeline(json!({"max_steps": 4, "external_field": [0.0, 0.0, 0.0]}));
    let StudyPipelineNode::Primitive { source, .. } =
        &mut ui_owned.study_pipeline.as_mut().unwrap().nodes[0]
    else {
        panic!("expected a primitive Run or Relax");
    };
    *source = Some("ui_authored".into());

    for (input, message) in [
        (malformed, "finite vector in tesla"),
        (ui_owned, "requires a script-imported Run or Relax"),
    ] {
        let error = materialize_script_pipeline_with_output_policy_bounded(
            input,
            fullmag_ir::configure_project_autosave_policy,
            3,
        )
        .err()
        .unwrap();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

#[test]
fn compilation_preserves_the_tree_without_fictitious_group_or_mutator_execution() {
    let input = config();
    let authored = serde_json::to_value(input.study_pipeline.as_ref().unwrap()).unwrap();
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&compiled.authored_pipeline).unwrap(),
        authored
    );
    assert_eq!(
        compiled.authored_pipeline_sha256,
        fullmag_ir::canonical_ir_json_sha256(&authored).unwrap()
    );
    assert_eq!(
        compiled
            .nodes
            .iter()
            .map(|node| node.authored_step_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "outer",
            "current",
            "macro",
            "off",
            "off-child",
            "trailing-current"
        ]
    );
    assert_eq!(compiled.executions.len(), 2);
    for node in &compiled.nodes {
        if node.authored_step_id != "macro" {
            assert!(node.execution_ids.is_empty());
        }
        if node.authored_step_id == "off" || node.authored_step_id == "off-child" {
            assert!(!node.effectively_enabled);
        }
    }
    let owner = &compiled.nodes[2];
    assert_eq!(owner.ancestor_group_ids, vec!["outer"]);
    assert_eq!(owner.execution_ids.len(), 2);
    assert_ne!(owner.execution_ids[0], owner.execution_ids[1]);
    for (index, execution) in compiled.executions.iter().enumerate() {
        assert_eq!(execution.execution_id, owner.execution_ids[index]);
        assert_eq!(execution.stage.ir.current_density, Some([0.0, 123.0, 0.0]));
        assert_eq!(
            execution.stage.ir.problem_meta.runtime_metadata["active_stage_id"],
            "macro"
        );
        assert_eq!(
            execution.stage.provenance.as_ref().unwrap().expansion_index,
            index
        );
    }
}

#[test]
fn expanded_run_retains_identity_without_an_authored_texture_monitor() {
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        config(), fullmag_ir::configure_project_autosave_policy, 2,
    ).unwrap();
    let run = &compiled.executions[1];
    let problem = &run.stage.ir;
    assert!(matches!(problem.study, fullmag_ir::StudyIR::TimeEvolution { .. }));
    assert!(!problem.study.sampling().outputs.iter()
        .any(|out| matches!(out, fullmag_ir::OutputIR::TextureMonitor(_))));
    assert_eq!(problem.problem_meta.runtime_metadata[
        fullmag_plan::study_lowering::SCRIPT_EXECUTION_EXPANSION_INDEX_KEY
    ], json!(1));
    assert!(fullmag_plan::study_lowering::texture_monitor_targets_step(
        problem, "macro", &run.execution_id,
    ));
    assert!(!fullmag_plan::study_lowering::texture_monitor_targets_step(
        problem, "other", &run.execution_id,
    ));
}

#[test]
fn execution_ids_are_deterministic_and_not_changed_by_presentation_edits() {
    let first = materialize_script_pipeline_with_output_policy_bounded(
        config(),
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap();
    let mut edited = config();
    if let StudyPipelineNode::Group { label, .. } =
        &mut edited.study_pipeline.as_mut().unwrap().nodes[0]
    {
        *label = "Renamed group".into();
    }
    let second = materialize_script_pipeline_with_output_policy_bounded(
        edited,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap();
    assert_ne!(
        first.authored_pipeline_sha256,
        second.authored_pipeline_sha256
    );
    assert_eq!(
        first
            .executions
            .iter()
            .map(|item| &item.execution_id)
            .collect::<Vec<_>>(),
        second
            .executions
            .iter()
            .map(|item| &item.execution_id)
            .collect::<Vec<_>>()
    );
}

#[test]
fn execution_ids_are_portable_even_when_authored_ids_are_not_path_components() {
    let mut input = config();
    let authored_id = "antenna/źródło:CON";
    if let StudyPipelineNode::Group { children, .. } =
        &mut input.study_pipeline.as_mut().unwrap().nodes[0]
    {
        if let StudyPipelineNode::Macro { id, .. } = &mut children[1] {
            *id = authored_id.into();
        }
    }
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap();
    assert_eq!(compiled.executions.len(), 2);
    assert_eq!(compiled.nodes[2].authored_step_id, authored_id);
    for execution in &compiled.executions {
        let digest = execution
            .execution_id
            .strip_prefix("script-execution-")
            .unwrap();
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert!(execution.execution_id.len() <= 200);
        assert!(execution
            .execution_id
            .bytes()
            .all(|byte| { byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.') }));
        assert_eq!(
            execution
                .stage
                .provenance
                .as_ref()
                .unwrap()
                .authored_step_id,
            authored_id
        );
    }
}

#[test]
fn compilation_rejects_duplicate_authored_identity_and_missing_pipeline() {
    let mut input = config();
    let duplicate = input.study_pipeline.as_ref().unwrap().nodes[0].clone();
    input.study_pipeline.as_mut().unwrap().nodes.push(duplicate);
    assert!(materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap_err()
    .to_string()
    .contains("duplicate study pipeline node id"));
    let mut missing = config();
    missing.study_pipeline = None;
    assert!(materialize_script_pipeline_with_output_policy_bounded(
        missing,
        fullmag_ir::configure_project_autosave_policy,
        2,
    )
    .unwrap_err()
    .to_string()
    .contains("requires an authored study_pipeline"));
}

#[test]
fn empty_and_disabled_pipelines_do_not_create_a_legacy_solver_execution() {
    for nodes in [
        json!([]),
        json!([{
            "node_kind": "group", "id": "off", "label": "Off", "enabled": false,
            "children": [{"node_kind": "primitive", "id": "child", "label": "Child", "stage_kind": "unsupported"}]
        }]),
    ] {
        let mut input = config();
        input.study_pipeline = Some(
            serde_json::from_value(json!({
                "version": "study_pipeline.v1", "nodes": nodes,
            }))
            .unwrap(),
        );
        let compiled = materialize_script_pipeline_with_output_policy_bounded(
            input,
            fullmag_ir::configure_project_autosave_policy,
            1,
        )
        .unwrap();
        assert!(compiled.executions.is_empty());
        assert!(compiled
            .nodes
            .iter()
            .all(|node| node.execution_ids.is_empty()));
    }
}

#[test]
fn compilation_preserves_the_existing_macro_expansion_budget() {
    let error = materialize_script_pipeline_with_output_policy_bounded(
        config(),
        fullmag_ir::configure_project_autosave_policy,
        1,
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("preview limit of 1 stages"));
}

#[test]
fn primitive_after_macro_owns_its_execution_and_updated_model() {
    let mut input = config();
    input.study_pipeline.as_mut().unwrap().nodes.push(
        serde_json::from_value(json!({
            "node_kind": "primitive", "id": "later", "label": "Later", "stage_kind": "relax",
        }))
        .unwrap(),
    );
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        3,
    )
    .unwrap();
    assert_eq!(compiled.executions.len(), 3);
    let later = &compiled.executions[2];
    assert_eq!(later.stage.ir.current_density, Some([456.0, 0.0, 0.0]));
    assert_eq!(
        later.stage.ir.problem_meta.runtime_metadata["active_stage_id"],
        "later"
    );
    assert_eq!(later.stage.provenance.as_ref().unwrap().expansion_index, 0);
    assert_eq!(
        compiled.nodes.last().unwrap().execution_ids,
        vec![later.execution_id.clone()]
    );
    assert!(compiled.nodes[2]
        .execution_ids
        .iter()
        .all(|id| id != &later.execution_id));
}

#[test]
fn compilation_rejects_ambiguous_explicit_and_pipeline_inputs() {
    let mut input = config();
    input.stages.push(
        serde_json::from_value(json!({
            "ir": ProblemIR::bootstrap_example(),
            "entrypoint_kind": "explicit",
            "default_until_seconds": 1e-12,
        }))
        .unwrap(),
    );
    assert!(materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        3,
    )
    .unwrap_err()
    .to_string()
    .contains("cannot mix explicit stages with study_pipeline"));
}

// These regressions use the actual explicit materializer; they do not replay snapshots from the final base.
fn physical_snapshots() -> ScriptExecutionConfig {
    let base=ProblemIR::bootstrap_example();
    let mut first=crate::script_stage_materialization::materialize_pipeline_relax(&base,&std::collections::BTreeMap::from([
        ("max_steps".into(),json!(4)),("fixed_timestep".into(),json!(1e-14))])).unwrap().ir;
    first.current_density=Some([1.0,0.0,0.0]);first.problem_meta.runtime_metadata.insert("active_stage_id".into(),json!("relax"));
    let mut second=base;second.current_density=Some([2.0,0.0,0.0]);second.problem_meta.runtime_metadata.insert("active_stage_id".into(),json!("run"));
    ScriptExecutionConfig {ir:second.clone(),antenna_inventory:Default::default(),shared_geometry_assets:None,default_until_seconds:Some(1e-12),
        study_pipeline:Some(serde_json::from_value(json!({"version":"study_pipeline.v1","nodes":[
            {"node_kind":"primitive","id":"relax","label":"Relax","stage_kind":"relax","payload":{"max_steps":4}},
            {"node_kind":"primitive","id":"run","label":"Run","stage_kind":"run","payload":{"until_seconds":1e-12}}
        ]})).unwrap()),stages:vec![
            crate::script_stage_contract::ScriptExecutionStage{ir:first,default_until_seconds:None,entrypoint_kind:"flat_relax".into(),action:None},
            crate::script_stage_contract::ScriptExecutionStage{ir:second,default_until_seconds:Some(1e-12),entrypoint_kind:"flat_run".into(),action:None},
        ]}
}
#[test]
fn explicit_physical_snapshots_preserve_earlier_state_and_provenance() {
    let compiled=materialize_script_pipeline_with_output_policy_bounded(physical_snapshots(),fullmag_ir::configure_project_autosave_policy,2).unwrap();
    assert_eq!(compiled.executions.len(),2);
    assert!(matches!(compiled.executions[0].stage.ir.study,fullmag_ir::StudyIR::Relaxation{..}));
    assert_eq!(compiled.executions[0].stage.ir.current_density,Some([1.0,0.0,0.0]));
    assert_eq!(compiled.executions[1].stage.ir.current_density,Some([2.0,0.0,0.0]));
    assert_eq!(compiled.executions[0].stage.provenance.as_ref().unwrap().authored_step_id,"relax");
    assert_eq!(compiled.executions[1].stage.provenance.as_ref().unwrap().authored_step_id,"run");
}
#[test]
fn explicit_physical_snapshots_refuse_unknown_duplicate_disabled_and_kind_mismatch() {
    let mut unknown=physical_snapshots();unknown.stages[0].ir.problem_meta.runtime_metadata.insert("active_stage_id".into(),json!("unknown"));
    let mut duplicate=physical_snapshots();duplicate.stages[1].ir.problem_meta.runtime_metadata.insert("active_stage_id".into(),json!("relax"));
    let mut disabled=physical_snapshots();if let StudyPipelineNode::Primitive{enabled,..}=&mut disabled.study_pipeline.as_mut().unwrap().nodes[0] {*enabled=false;}
    let mut mismatch=physical_snapshots();mismatch.stages[0].ir.study=mismatch.stages[1].ir.study.clone();
    let mut missing=physical_snapshots();missing.stages.remove(0);
    for config in [unknown,duplicate,disabled,mismatch,missing] {
        assert!(materialize_script_pipeline_with_output_policy_bounded(config,fullmag_ir::configure_project_autosave_policy,2).is_err());
    }
}
#[test]
fn explicit_physical_snapshots_refuse_unknown_version_and_authored_duplicate() {
    let mut version=physical_snapshots();version.study_pipeline.as_mut().unwrap().version="future".into();
    let mut duplicate=physical_snapshots();let pipeline=duplicate.study_pipeline.as_mut().unwrap();pipeline.nodes.push(pipeline.nodes[0].clone());
    for config in [version,duplicate] {assert!(materialize_script_pipeline_with_output_policy_bounded(config,fullmag_ir::configure_project_autosave_policy,3).is_err());}
}

// These tests isolate the dual-representation coverage gate. Actual operation
// planning remains owned by the existing explicit antenna materializer.
fn antenna_action_snapshots() -> ScriptExecutionConfig {
    use crate::script_stage_contract::{ScriptExecutionStage, ScriptExecutionStageAction};
    let mut input = config();
    input.study_pipeline = Some(serde_json::from_value(json!({
        "version": "study_pipeline.v1", "nodes": [
            {"node_kind": "primitive", "id": "first-owner", "label": "First", "stage_kind": "antenna_field_solve",
                "payload": {"stage_id": "first-definition", "port_mode_id": "first-port"}},
            {"node_kind": "primitive", "id": "second-owner", "label": "Second", "stage_kind": "antenna_field_solve",
                "payload": {"stage_id": "second-definition", "port_mode_ids": ["second-port"]}}
        ]
    })).unwrap());
    input.stages = [("first-owner", "first-definition", "first-port"),
        ("second-owner", "second-definition", "second-port")].into_iter().map(|(owner, definition, port)| {
        let mut ir = input.ir.clone();
        ir.problem_meta.runtime_metadata.insert("active_stage_id".into(), json!(owner));
        // Closed-loop capture precedes the action and legitimately retains its
        // pre-action TimeEvolution StudyIR; this is not a synthetic LLG step.
        ScriptExecutionStage { ir, default_until_seconds: None,
            entrypoint_kind: "flat_antenna_field_solve".into(),
            action: Some(ScriptExecutionStageAction::AntennaFieldSolve {
                stage_id: definition.into(), port_mode_id: None, port_mode_ids: vec![port.into()],
            }) }
    }).collect();
    input
}

fn validate_snapshot_gate(input: &ScriptExecutionConfig) -> Result<()> {
    let document = input.study_pipeline.as_ref().unwrap();
    let mut nodes = Vec::new();
    collect_node_bindings(&document.nodes, &[], true, &mut nodes);
    validate_physical_snapshot_coverage(document, &nodes, input)
}

#[test]
fn transport_current_snapshots_require_the_same_authored_terminal_currents() {
    use crate::script_stage_contract::{ScriptExecutionStage, ScriptExecutionStageAction};

    let mut input = physical_snapshots();
    let mut snapshot = input.stages[1].ir.clone();
    snapshot.problem_meta.runtime_metadata
        .insert("active_stage_id".into(), json!("pulse-current"));
    input.study_pipeline.as_mut().unwrap().nodes.insert(1, serde_json::from_value(json!({
        "node_kind": "primitive",
        "id": "pulse-current",
        "label": "Pulse current",
        "stage_kind": "set_transport_current",
        "payload": {
            "module_id": "charge",
            "terminal_outward_current_density_Apm2": {"left": -2.6e10, "right": 2.6e10}
        }
    })).unwrap());
    let mut action = ScriptExecutionStageAction::SetTransportCurrent {
        module_id: "charge".into(),
        terminal_outward_current_density_apm2: BTreeMap::from([
            ("left".into(), -2.6e10),
            ("right".into(), 2.6e10),
        ]),
    };
    input.stages.insert(1, ScriptExecutionStage {
        ir: snapshot,
        default_until_seconds: None,
        entrypoint_kind: "flat_set_transport_current".into(),
        action: Some(action.clone()),
    });

    validate_snapshot_gate(&input).unwrap();
    let ScriptExecutionStageAction::SetTransportCurrent {
        terminal_outward_current_density_apm2, ..
    } = &mut action else { unreachable!() };
    terminal_outward_current_density_apm2.insert("right".into(), 0.0);
    input.stages[1].action = Some(action);
    let error = validate_snapshot_gate(&input).unwrap_err();
    assert!(error.to_string().contains("differs from its authored payload"));
}

#[test]
fn antenna_action_snapshots_match_exact_selection_without_conflating_owner_id() {
    assert!(validate_snapshot_gate(&antenna_action_snapshots()).is_ok());
    assert!(validate_snapshot_gate(&physical_snapshots()).is_ok());
}

#[test]
fn primitive_execution_intent_antenna_snapshots_accept_boolean_flags() {
    for interactive in [false, true] {
        for wait in [false, true] {
            let mut input = antenna_action_snapshots();
            for (index, node) in input.study_pipeline.as_mut().unwrap().nodes.iter_mut().enumerate() {
                if let StudyPipelineNode::Primitive { payload, .. } = node {
                    payload.insert("interactive_session_requested".into(), json!(interactive));
                    payload.insert("wait_for_solve".into(), json!(wait));
                    input.stages[index].ir.problem_meta.runtime_metadata.insert(
                        "interactive_session_requested".into(), json!(interactive));
                    input.stages[index].ir.problem_meta.runtime_metadata.insert(
                        "wait_for_solve".into(), json!(wait));
                }
            }
            let before = serde_json::to_value((&input.study_pipeline,
                input.stages.iter().map(|stage| &stage.ir).collect::<Vec<_>>())).unwrap();
            validate_snapshot_gate(&input).unwrap();
            let after = serde_json::to_value((&input.study_pipeline,
                input.stages.iter().map(|stage| &stage.ir).collect::<Vec<_>>())).unwrap();
            assert_eq!(after, before);
        }
    }
}

#[test]
fn primitive_execution_intent_antenna_snapshots_reject_non_boolean_flags() {
    for key in ["interactive_session_requested", "wait_for_solve"] {
        for value in [json!(null), json!("false"), json!(0), json!([]), json!({})] {
            let mut input = antenna_action_snapshots();
            if let StudyPipelineNode::Primitive { payload, .. } =
                &mut input.study_pipeline.as_mut().unwrap().nodes[0]
            {
                payload.insert(key.into(), value);
            }
            let error = validate_snapshot_gate(&input).unwrap_err().to_string();
            assert!(error.contains(&format!("payload.{key} must be a boolean")), "{error}");
        }
    }
}

#[test]
fn antenna_action_snapshots_reject_mismatched_selection_and_action() {
    use crate::script_stage_contract::ScriptExecutionStageAction;
    let mut wrong_stage = antenna_action_snapshots();
    if let Some(ScriptExecutionStageAction::AntennaFieldSolve { stage_id, .. }) = &mut wrong_stage.stages[0].action {
        *stage_id = "second-definition".into();
    }
    let mut wrong_port = antenna_action_snapshots();
    if let Some(ScriptExecutionStageAction::AntennaFieldSolve { port_mode_ids, .. }) = &mut wrong_port.stages[0].action {
        *port_mode_ids = vec!["second-port".into()];
    }
    let mut ambiguous_port = antenna_action_snapshots();
    if let Some(ScriptExecutionStageAction::AntennaFieldSolve { port_mode_id, .. }) = &mut ambiguous_port.stages[0].action {
        *port_mode_id = Some("first-port".into());
    }
    let mut unknown_payload = antenna_action_snapshots();
    if let StudyPipelineNode::Primitive { payload, .. } = &mut unknown_payload.study_pipeline.as_mut().unwrap().nodes[0] {
        payload.insert("unknown".into(), json!(true));
    }
    let mut wrong_action = antenna_action_snapshots();
    wrong_action.stages[0].action = Some(ScriptExecutionStageAction::ChangeDevice { device: "cpu".into() });
    let mut missing_action = antenna_action_snapshots();
    missing_action.stages[0].action = None;
    for input in [wrong_stage, wrong_port, ambiguous_port, unknown_payload, wrong_action, missing_action] {
        assert!(validate_snapshot_gate(&input).is_err());
    }
}

#[test]
fn antenna_action_snapshots_preserve_complete_ordered_enabled_coverage() {
    let mut missing = antenna_action_snapshots(); missing.stages.pop();
    let mut duplicate = antenna_action_snapshots(); duplicate.stages[1] = duplicate.stages[0].clone();
    let mut disabled = antenna_action_snapshots();
    if let StudyPipelineNode::Primitive { enabled, .. } = &mut disabled.study_pipeline.as_mut().unwrap().nodes[0] { *enabled = false; }
    let mut reordered = antenna_action_snapshots(); reordered.stages.swap(0, 1);
    for input in [missing, duplicate, disabled, reordered] { assert!(validate_snapshot_gate(&input).is_err()); }
}

#[test]
fn physical_clock_crosses_relaxation_and_macro_expansion_without_advancing_during_relax() {
    let mut input = config();
    input.ir.problem_meta.runtime_metadata.insert("stage_start_time_s".into(), json!(4e-12));
    input.study_pipeline = Some(serde_json::from_value(json!({"version":"study_pipeline.v1","nodes":[
        {"node_kind":"macro","id":"first","label":"First","macro_kind":"relax_run","config":{"run_until_seconds":1e-12}},
        {"node_kind":"macro","id":"second","label":"Second","macro_kind":"relax_run","config":{"run_until_seconds":2e-12}}
    ]})).unwrap());
    let compiled = materialize_script_pipeline_with_output_policy_bounded(input,
        fullmag_ir::configure_project_autosave_policy, 4).unwrap();
    assert_eq!(compiled.executions.len(), 4);
    let starts: Vec<_> = compiled.executions.iter()
        .filter(|execution| matches!(execution.stage.ir.study, fullmag_ir::StudyIR::TimeEvolution { .. }))
        .map(|execution| read_physical_stage_start(&execution.stage.ir).unwrap()).collect();
    assert_eq!(starts, vec![4e-12, 4e-12 + 1e-12]);
}

fn spectral_study_pipeline() -> ScriptExecutionConfig {
    let mut input = config();
    input.study_pipeline = Some(
        serde_json::from_value(json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "node_kind": "primitive",
                    "id": "orbit-2a",
                    "label": "Conservative orbit",
                    "stage_kind": "nonlinear_dispersion",
                    "payload": {
                        "seed_angle_rad": 0.1,
                        "frequency_seed_rad_s": 1.0e9,
                        "action_target_j_s": 1.0e-24
                    }
                },
                {
                    "node_kind": "primitive",
                    "id": "orbit-stability",
                    "label": "Orbit stability",
                    "stage_kind": "floquet_stability",
                    "payload": {"orbit_stage_id": "orbit-2a"}
                },
                {
                    "node_kind": "primitive",
                    "id": "coupled-modes",
                    "label": "Dispersive modes",
                    "stage_kind": "dispersive_nep",
                    "payload": {
                        "frequency_min_hz": 1.0e9,
                        "frequency_max_hz": 2.0e9
                    }
                }
            ]
        }))
        .unwrap(),
    );
    input
}

#[test]
fn spectral_studies_materialize_from_authored_payload_and_require_an_earlier_2a_orbit() {
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        spectral_study_pipeline(),
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap();
    assert_eq!(compiled.executions.len(), 3);
    let fullmag_ir::StudyIR::FloquetStability { stability, sampling, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        panic!("Floquet authoring payload must materialize into FloquetStability");
    };
    assert_eq!(stability.orbit_stage_id, "orbit-2a");
    assert_eq!(stability.num_exponents, 12);
    assert_eq!(stability.hill_harmonics, 8);
    assert!(sampling.outputs.is_empty());
    let fullmag_ir::StudyIR::DispersiveNep { nep, sampling, .. } =
        &compiled.executions[2].stage.ir.study
    else {
        panic!("dispersive NEP authoring payload must materialize into DispersiveNep");
    };
    assert_eq!(nep.equilibrium_source, fullmag_ir::DispersiveNepEquilibriumIR::Relax);
    assert_eq!(nep.max_candidates, 24);
    assert!(sampling.outputs.is_empty());
}

#[test]
fn periodic_driven_2b_floquet_keeps_signed_q_and_pins_hbm_source_method() {
    let mut input = config();
    input.study_pipeline = Some(
        serde_json::from_value(json!({
            "version": "study_pipeline.v1",
            "nodes": [
                {
                    "node_kind": "primitive",
                    "id": "orbit-2b",
                    "label": "Driven periodic orbit",
                    "stage_kind": "nonlinear_dispersion",
                    "payload": {
                        "method": "hbm_s2",
                        "regime": "driven_frc",
                        "driven_response": {
                            "frequency_start_hz": 1.0e9,
                            "frequency_stop_hz": 2.0e9,
                            "excitation_field_a_per_m": [0.0, 100.0, 0.0],
                            "excitation_quadrature_field_a_per_m": [0.0, 0.0, 100.0],
                            "excitation_phase_rad": 0.25
                        }
                    }
                },
                {
                    "node_kind": "primitive",
                    "id": "orbit-stability",
                    "label": "Signed-Q stability",
                    "stage_kind": "floquet_stability",
                    "payload": {
                        "orbit_stage_id": "orbit-2b",
                        "orbit_method": "hbm_s2",
                        "modulation_q_grid": [[1.0e7, 0.0, 0.0], [-1.0e7, 0.0, 0.0]]
                    }
                }
            ]
        }))
        .unwrap(),
    );
    let compiled = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap();
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        panic!("Floquet authoring payload must materialize into FloquetStability");
    };
    assert_eq!(
        stability.orbit_method,
        Some(fullmag_ir::NonlinearOrbitMethodIR::HbmS2)
    );
    assert_eq!(
        stability.modulation_q_grid,
        vec![[1.0e7, 0.0, 0.0], [-1.0e7, 0.0, 0.0]]
    );
}

#[test]
fn spectral_explicit_snapshots_must_match_authored_payload_parameters() {
    use crate::script_stage_contract::ScriptExecutionStage;

    let mut input = spectral_study_pipeline();
    let materialized = materialize_script_stages_with_output_policy_bounded(
        input.clone(),
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap();
    input.stages = materialized
        .into_iter()
        .map(|stage| ScriptExecutionStage {
            ir: stage.ir,
            default_until_seconds: Some(stage.until_seconds),
            entrypoint_kind: stage.entrypoint_kind,
            action: None,
        })
        .collect();
    materialize_script_pipeline_with_output_policy_bounded(
        input.clone(),
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .expect("matching explicit snapshots should compile");

    for index in 0..3 {
        let mut mismatch = input.clone();
        let StudyPipelineNode::Primitive { payload, .. } =
            &mut mismatch.study_pipeline.as_mut().unwrap().nodes[index]
        else {
            unreachable!();
        };
        payload.insert("fixed_timestep".into(), json!(3.0e-15));
        let error = materialize_script_pipeline_with_output_policy_bounded(
            mismatch,
            fullmag_ir::configure_project_autosave_policy,
            8,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("authored dynamics"), "{error}");
    }

    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &mut input.stages[1].ir.study
    else {
        unreachable!();
    };
    stability.num_exponents += 1;
    let error = materialize_script_pipeline_with_output_policy_bounded(
        input,
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("floquet_stability snapshot") && error.contains("authored parameters"), "{error}");
}

#[test]
fn spectral_pipeline_checks_source_band_and_axis_before_creating_a_solver() {
    fn payload(
        input: &mut ScriptExecutionConfig,
        index: usize,
    ) -> &mut BTreeMap<String, serde_json::Value> {
        let StudyPipelineNode::Primitive { payload, .. } =
            &mut input.study_pipeline.as_mut().unwrap().nodes[index]
        else {
            unreachable!();
        };
        payload
    }

    let compile = |input| {
        materialize_script_pipeline_with_output_policy_bounded(
            input,
            fullmag_ir::configure_project_autosave_policy,
            8,
        )
    };
    for (index, key, value, expected) in [
        (0, "future_option", json!(null), "future_option"),
        (0, "future_option", json!(""), "future_option"),
        (0, "output_phase_count", json!(129), "output_phase_count"),
        (1, "hill_harmonics", json!(7), "cover"),
        (1, "modulation_q_grid", json!([[1.0, 0.0, 0.0]]), "conservative HBM"),
    ] {
        let mut input = spectral_study_pipeline();
        payload(&mut input, 1).insert("orbit_method".into(), json!("hbm_s2"));
        payload(&mut input, index).insert(key.into(), value);
        let error = format!("{:#}", compile(input).unwrap_err());
        assert!(error.contains(expected), "{error}");
    }
    let mut minimal = spectral_study_pipeline();
    payload(&mut minimal, 0).insert("harmonics".into(), json!(1));
    payload(&mut minimal, 0).insert("output_phase_count".into(), json!(3));
    let compiled = compile(minimal.clone()).unwrap();
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        unreachable!();
    };
    assert_eq!(stability.hill_harmonics, 1);
    payload(&mut minimal, 1).insert("hill_harmonics".into(), json!(2));
    assert!(compile(minimal).unwrap_err().to_string().contains("output_phase_count"));

    let mut tw = spectral_study_pipeline();
    let mesh: serde_json::Value = serde_json::from_str(include_str!(
        "../../fullmag-ir/tests/fixtures/waveguide_cross_section_mesh.v1.json"
    ))
    .unwrap();
    let mut reference = vec![[0.0; 3]; mesh["nodes_uv_m"].as_array().unwrap().len()];
    for node in [5, 6, 9, 10] {
        reference[node] = [1.0, 0.0, 0.0];
    }
    let c = std::f64::consts::FRAC_1_SQRT_2;
    let orbit = payload(&mut tw, 0);
    orbit.remove("action_target_j_s");
    orbit.insert("method".into(), json!("tw_bloch_s2"));
    orbit.insert("waveguide".into(), json!({
        "frame": {
            "origin_m": [0.0, 0.0, 0.0], "axis_unit": [c, c, 0.0],
            "e_u": [0.0, 0.0, 1.0], "e_v": [c, -c, 0.0]
        },
        "cross_section_mesh": mesh,
        "k_vector_rad_per_m": [1.0e6, 1.0e6, 0.0],
        "reference_m_xyz": reference
    }));
    let floquet = payload(&mut tw, 1);
    floquet.insert("orbit_method".into(), json!("tw_bloch_s2"));
    floquet.insert("modulation_q_grid".into(), json!([[1e6, 1e6, 0], [-1e6, -1e6, 0]]));
    compile(tw.clone()).expect("signed axial modulation in the rotated frame");
    let mut zero = tw.clone();
    payload(&mut zero, 0).get_mut("waveguide").unwrap()["k_vector_rad_per_m"] =
        json!([0.0, 0.0, 0.0]);
    assert!(compile(zero).unwrap_err().to_string().contains("nonzero carrier"));
    payload(&mut tw, 1).insert("modulation_q_grid".into(), json!([[1e6, -1e6, 0]]));
    assert!(compile(tw).unwrap_err().to_string().contains("axial"));
}

#[test]
fn spectral_pipeline_rejects_late_or_wrong_kind_sources_and_accepts_auto_oscillator_floquet() {
    let mut late = spectral_study_pipeline();
    late.study_pipeline.as_mut().unwrap().nodes.swap(0, 1);
    let error = materialize_script_pipeline_with_output_policy_bounded(
        late,
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("stage 'orbit-stability' references forward source stage 'orbit-2a'"), "{error}");

    let mut wrong_kind = spectral_study_pipeline();
    if let Some(crate::script_stage_contract::StudyPipelineNode::Primitive { stage_kind, .. }) =
        wrong_kind.study_pipeline.as_mut().unwrap().nodes.first_mut()
    {
        *stage_kind = "relax".into();
    }
    let error = materialize_script_pipeline_with_output_policy_bounded(
        wrong_kind,
        fullmag_ir::configure_project_autosave_policy,
        8,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("source 'orbit-2a' does not identify an authored nonlinear_dispersion primitive"), "{error}");

    let auto_oscillator_pipeline = || {
        let mut input = spectral_study_pipeline();
        let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
            &mut input.study_pipeline.as_mut().unwrap().nodes[0]
        else {
            unreachable!();
        };
        payload.remove("action_target_j_s");
        payload.insert("method".into(), json!("hbm_s2"));
        payload.insert("regime".into(), json!("auto_oscillator"));
        payload.insert(
            "auto_oscillator".into(),
            json!({
                "current_density_a_per_m2": 1.0e11
            }),
        );
        let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
            &mut input.study_pipeline.as_mut().unwrap().nodes[1]
        else {
            unreachable!();
        };
        payload.insert("orbit_method".into(), json!("hbm_s2"));
        input
    };
    let compile = |input| {
        materialize_script_pipeline_with_output_policy_bounded(
            input,
            fullmag_ir::configure_project_autosave_policy,
            8,
        )
    };

    let compiled = compile(auto_oscillator_pipeline()).unwrap();
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        unreachable!();
    };
    assert_eq!(
        stability.orbit_method,
        Some(fullmag_ir::NonlinearOrbitMethodIR::HbmS2)
    );
    assert_eq!(stability.modulation_q_grid, vec![[0.0; 3]]);
    assert!(matches!(
        &stability.arc_step_selector,
        fullmag_ir::FloquetArcStepSelectorIR::Selection(fullmag_ir::FloquetArcSelectionIR::Last)
    ));

    // Legacy finite HBM scripts may leave the optional method unspecified.
    // They resolve to HBM without rewriting their authored payload.
    let mut inferred = auto_oscillator_pipeline();
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut inferred.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.remove("orbit_method");
    let compiled = compile(inferred).unwrap();
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        unreachable!();
    };
    assert_eq!(stability.orbit_method, None);

    let mut all_points = auto_oscillator_pipeline();
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut all_points.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.insert("arc_step_selector".into(), json!("all"));
    let compiled = compile(all_points).unwrap();
    let fullmag_ir::StudyIR::FloquetStability { stability, .. } =
        &compiled.executions[1].stage.ir.study
    else {
        unreachable!();
    };
    assert!(matches!(
        &stability.arc_step_selector,
        fullmag_ir::FloquetArcStepSelectorIR::Selection(fullmag_ir::FloquetArcSelectionIR::All)
    ));

    let mut one_point = auto_oscillator_pipeline();
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut one_point.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.insert("arc_step_selector".into(), json!([0]));
    compile(one_point).expect("point zero is valid for a single-orbit source");

    for (selector, expected) in [
        (json!([1]), "outside the source point range 0..1"),
        (json!([0, 0]), "strictly increasing"),
    ] {
        let mut invalid = auto_oscillator_pipeline();
        let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
            &mut invalid.study_pipeline.as_mut().unwrap().nodes[1]
        else {
            unreachable!();
        };
        payload.insert("arc_step_selector".into(), selector);
        let error = format!("{:#}", compile(invalid).unwrap_err());
        assert!(error.contains(expected), "{error}");
    }

    let mut palc = auto_oscillator_pipeline();
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload: orbit, .. } =
        &mut palc.study_pipeline.as_mut().unwrap().nodes[0]
    else {
        unreachable!();
    };
    orbit.get_mut("auto_oscillator").unwrap()["second_current_density_a_per_m2"] = json!(2.0e11);
    orbit.get_mut("auto_oscillator").unwrap()["second_seed_angle_rad"] = json!(0.2);
    orbit.get_mut("auto_oscillator").unwrap()["second_frequency_seed_rad_s"] = json!(1.1e9);
    orbit.get_mut("auto_oscillator").unwrap()["continuation"] = json!({"max_steps": 12});
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut palc.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.insert("arc_step_selector".into(), json!([13]));
    compile(palc.clone()).expect("the final requested point is index 13 for 2+12 points");
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut palc.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.insert("arc_step_selector".into(), json!([14]));
    let error = format!("{:#}", compile(palc).unwrap_err());
    assert!(
        error.contains("outside the source point range 0..14"),
        "{error}"
    );

    let mut nonzero_q = auto_oscillator_pipeline();
    let crate::script_stage_contract::StudyPipelineNode::Primitive { payload, .. } =
        &mut nonzero_q.study_pipeline.as_mut().unwrap().nodes[1]
    else {
        unreachable!();
    };
    payload.insert("modulation_q_grid".into(), json!([[1.0, 0.0, 0.0]]));
    let error = format!("{:#}", compile(nonzero_q).unwrap_err());
    assert!(error.contains("auto_oscillator Floquet requires exactly one Q=0 sector"), "{error}");
}
