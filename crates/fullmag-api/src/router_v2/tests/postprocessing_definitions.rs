use super::*;

async fn seeded_app(revision: u64) -> axum::Router {
    let state = test_app_state_with_live_session().await;
    let mut scene = sample_scene_document();
    scene.revision = revision;
    if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
        snapshot.scene_document = Some(scene);
        snapshot.session.script_path.clear();
    }
    build_v2_router().with_state(state)
}

async fn seeded_app_with_definition_revision(
    scene_revision: u64,
    definition_revision: u64,
) -> axum::Router {
    let state = test_app_state_with_live_session().await;
    let mut scene = sample_scene_document();
    scene.revision = scene_revision;

    let mut definition: fullmag_authoring::ScenePostprocessingDefinition =
        serde_json::from_value(mode_visualization("viz-boundary"))
            .expect("the postprocessing fixture should deserialize");
    definition.revision = definition_revision;
    scene.analysis.postprocessing_definitions.push(definition);

    let scene: fullmag_authoring::SceneDocument = serde_json::from_value(
        serde_json::to_value(scene).expect("the imported scene should serialize"),
    )
    .expect("the imported scene should deserialize with its u64 revision intact");
    fullmag_authoring::validate_scene_document_for_authoring(&scene)
        .expect("the imported scene with a boundary definition revision should be legal");

    if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
        snapshot.scene_document = Some(scene);
        snapshot.session.script_path.clear();
    }
    build_v2_router().with_state(state)
}

fn mode_visualization(definition_id: &str) -> serde_json::Value {
    serde_json::json!({
        "definition_id": definition_id,
        "module_id": "analysis.dispersion",
        "module_version": "0.1.0",
        "definition_schema": "analysis.dispersion.mode_visualization.v1",
        "node_kind": "analysis.dispersion.mode_visualization",
        "label": "Branch 1 · ky +15 rad/um · 12.025 GHz",
        "data_ref": {
            "run_id": "run-1",
            "dataset_id": "modal-k-path",
            "dataset_revision": "r7",
            "sample_id": "sample-0006",
            "item_id": "mode-0001"
        },
        "settings": {"placement": "beside", "part": "real", "component": "y"}
    })
}

async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, serde_json::Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(body.map(|value| Body::from(value.to_string())).unwrap_or_else(Body::empty))
        .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    (status, body_json(response).await)
}

const DEFINITIONS: &str = "/v2/sessions/current/analysis/postprocessing/definitions";

#[tokio::test]
async fn postprocessing_definition_crud_is_revisioned_and_saved_in_the_scene() {
    let app = seeded_app(4).await;

    let (status, created) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": 4,
            "definition": mode_visualization("viz-1")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["definition"]["revision"], 1);
    assert_eq!(created["definition"]["data_ref"]["item_id"], "mode-0001");
    let mut revision = created["scene_revision"].as_u64().unwrap();
    assert!(revision > 4);

    let (status, conflict) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": 4,
            "definition": mode_visualization("viz-2")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");

    let (status, duplicate) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": revision,
            "definition": mode_visualization("viz-1")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{duplicate}");

    let mut patched_definition = mode_visualization("viz-1");
    patched_definition["settings"]["placement"] = serde_json::json!("below");
    let (status, patched) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/viz-1"),
        Some(serde_json::json!({
            "expected_scene_revision": revision,
            "definition": patched_definition
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(patched["definition"]["revision"], 2);
    assert_eq!(patched["definition"]["settings"]["placement"], "below");
    revision = patched["scene_revision"].as_u64().unwrap();

    let (status, listed) = send(&app, "GET", DEFINITIONS, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["scene_revision"].as_u64(), Some(revision));

    let (status, deleted) = send(
        &app,
        "DELETE",
        &format!("{DEFINITIONS}/viz-1"),
        Some(serde_json::json!({"expected_scene_revision": revision})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["count"], 0);

    let (status, _) = send(&app, "GET", &format!("{DEFINITIONS}/viz-1"), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn postprocessing_definition_revision_overflow_conflicts_without_mutating_the_scene() {
    let app = seeded_app_with_definition_revision(4, u64::MAX).await;
    let mut updated_definition = mode_visualization("viz-boundary");
    updated_definition["label"] = serde_json::json!("Updated label");

    let (status, error) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/viz-boundary"),
        Some(serde_json::json!({
            "expected_scene_revision": 4,
            "definition": updated_definition
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(
        error["code"],
        "postprocessing_definition_revision_overflow"
    );

    let (status, persisted) = send(&app, "GET", DEFINITIONS, None).await;
    assert_eq!(status, StatusCode::OK, "{persisted}");
    assert_eq!(persisted["scene_revision"].as_u64(), Some(4));
    assert_eq!(persisted["count"], 1);
    assert_eq!(
        persisted["definitions"][0]["revision"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(
        persisted["definitions"][0]["label"],
        "Branch 1 · ky +15 rad/um · 12.025 GHz"
    );
}

#[tokio::test]
async fn postprocessing_definition_revision_near_max_increments_once() {
    let app = seeded_app_with_definition_revision(4, u64::MAX - 1).await;
    let mut updated_definition = mode_visualization("viz-boundary");
    updated_definition["label"] = serde_json::json!("Updated label");

    let (status, patched) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/viz-boundary"),
        Some(serde_json::json!({
            "expected_scene_revision": 4,
            "definition": updated_definition
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{patched}");
    assert_eq!(
        patched["definition"]["revision"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(patched["definition"]["label"], "Updated label");
    assert_eq!(patched["scene_revision"].as_u64(), Some(5));

    let (status, persisted) = send(&app, "GET", DEFINITIONS, None).await;
    assert_eq!(status, StatusCode::OK, "{persisted}");
    assert_eq!(persisted["scene_revision"].as_u64(), Some(5));
    assert_eq!(
        persisted["definitions"][0]["revision"].as_u64(),
        Some(u64::MAX)
    );
    assert_eq!(persisted["definitions"][0]["label"], "Updated label");
}

#[tokio::test]
async fn postprocessing_definitions_reject_foreign_node_kinds_and_owner_changes() {
    let app = seeded_app(1).await;
    let mut foreign = mode_visualization("viz-foreign");
    foreign["node_kind"] = serde_json::json!("analysis.resonance.spectrum");
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": 1, "definition": foreign})),
    )
    .await;
    assert!(status.is_client_error(), "{status} {rejected}");

    let (status, created) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": 1,
            "definition": mode_visualization("viz-1")
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let revision = created["scene_revision"].as_u64().unwrap();
    let mut moved = mode_visualization("viz-1");
    moved["module_id"] = serde_json::json!("analysis.resonance");
    moved["node_kind"] = serde_json::json!("analysis.resonance.mode_visualizations");
    let (status, rejected) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/viz-1"),
        Some(serde_json::json!({"expected_scene_revision": revision, "definition": moved})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
}

#[tokio::test]
async fn postprocessing_definitions_support_sourceless_analytical_models_multi_input_and_folders() {
    let app = seeded_app(10).await;

    // 1. Legacy v1 definition (`data_ref` + Carbon #2 `mode_id`) coexists cleanly alongside v2 nodes.
    let mut legacy_v1 = mode_visualization("viz-legacy-v1");
    legacy_v1["data_ref"]["branch_id"] = serde_json::json!("branch-0");
    legacy_v1["data_ref"]["mode_id"] = serde_json::json!("mode-0001");
    let (status, created_v1) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": 10,
            "definition": legacy_v1
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created_v1}");
    assert_eq!(created_v1["definition"]["data_ref"]["mode_id"], "mode-0001");
    let rev0 = created_v1["scene_revision"].as_u64().unwrap();

    // 2. Folder node (`analysis_folder`, sourceless).
    let folder = serde_json::json!({
        "definition_id": "folder-fmr",
        "module_id": "analysis.workspace",
        "module_version": "1.0.0",
        "definition_schema": "analysis.workspace.folder.v2",
        "node_kind": "analysis.workspace.folder",
        "label": "FMR Study",
        "record_role": "analysis_folder",
        "sort_order": 0
    });
    let (status, created_folder) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": rev0,
            "definition": folder
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created_folder}");
    assert!(created_folder["definition"]["data_ref"].is_null());
    let rev_folder = created_folder["scene_revision"].as_u64().unwrap();

    // 3. Producer FFT instance (run-fdm) + sourceless draft instance.
    let fft_fdm = serde_json::json!({
        "definition_id": "fft-fdm",
        "module_id": "analysis.fft-spectrum",
        "module_version": "1.0.0",
        "definition_schema": "analysis.fft-spectrum.instance.v2",
        "node_kind": "analysis.fft-spectrum.instance",
        "label": "FFT · FDM",
        "record_role": "analysis_instance",
        "folder_id": "folder-fmr",
        "sort_order": 1,
        "input_refs": [
            {
                "kind": "source_dataset",
                "run_id": "run-fdm",
                "stage_id": "ringdown",
                "dataset_id": "traj-fdm",
                "dataset_revision": "r1",
                "role": "primary",
                "sample_id": "sample-fdm-0",
                "mode_id": "mode-fdm-0"
            }
        ]
    });
    let (status, created_fft) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": rev_folder,
            "definition": fft_fdm
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created_fft}");
    let rev_fft = created_fft["scene_revision"].as_u64().unwrap();

    // 4. Sourceless analytical model instance inside folder-fmr.
    let analytical_model = serde_json::json!({
        "definition_id": "amodel-kittel-1",
        "module_id": "analysis.analytical-model",
        "module_version": "1.0.0",
        "definition_schema": "analysis.analytical-model.instance.v1",
        "node_kind": "analysis.analytical-model.instance",
        "label": "Kittel · YIG 100 nm",
        "record_role": "analytical_model_instance",
        "folder_id": "folder-fmr",
        "sort_order": 2,
        "settings": {
            "model_id": "fmr.kittel",
            "formulation_id": "uniform_saturated",
            "parameters": { "Ms": 140000.0 }
        }
    });
    let (status, created_model) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": rev_fft,
            "definition": analytical_model
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created_model}");
    assert!(created_model["definition"]["data_ref"].is_null());
    assert_eq!(
        created_model["definition"]["record_role"],
        "analytical_model_instance"
    );
    let rev1 = created_model["scene_revision"].as_u64().unwrap();

    // 5. Multi-input comparison across two runs + producer output + analytical model + Carbon #2 IDs.
    let comparison = serde_json::json!({
        "definition_id": "cmp-1",
        "module_id": "analysis.comparison",
        "module_version": "1.0.0",
        "definition_schema": "analysis.comparison.instance.v1",
        "node_kind": "analysis.comparison.instance",
        "label": "FDM vs FEM vs Kittel",
        "record_role": "analysis_instance",
        "folder_id": "folder-fmr",
        "sort_order": 3,
        "input_refs": [
            {
                "kind": "instance_output",
                "instance_id": "fft-fdm",
                "output_id": "spectrum",
                "output_revision": "r1",
                "role": "series_a",
                "branch_id": "branch-fdm",
                "mode_id": "mode-fdm-0",
                "sample_id": "sample-fdm-0",
                "label": "FFT · FDM"
            },
            {
                "kind": "source_dataset",
                "run_id": "run-fem",
                "stage_id": "ringdown",
                "dataset_id": "spectrum-fem",
                "dataset_revision": "r3",
                "role": "series_b",
                "branch_id": "branch-fem",
                "mode_id": "mode-fem-0",
                "sample_id": "sample-fem-0",
                "label": "FFT · FEM"
            },
            {
                "kind": "analytical_model",
                "model_instance_id": "amodel-kittel-1",
                "model_revision": "1",
                "role": "theory",
                "quantity_id": "f0_scalar",
                "branch_id": "kittel-main",
                "mode_id": "kittel-m0",
                "sample_id": "kittel-s0",
                "label": "Kittel · YIG 100 nm"
            }
        ],
        "analytical_refs": [
            {
                "reference_id": "ref-1",
                "binding_mode": "link",
                "quantity_id": "f0_scalar",
                "target_model_instance_id": "amodel-kittel-1",
                "branch_id": "kittel-main",
                "mode_id": "kittel-m0",
                "sample_id": "kittel-s0",
                "presentation": { "visible": true, "color_token": "--fm-chart-peach", "line_style": "dashed" }
            },
            {
                "reference_id": "ref-2",
                "binding_mode": "pin",
                "quantity_id": "f0_scalar",
                "branch_id": "kittel-main",
                "mode_id": "kittel-m0",
                "sample_id": "kittel-s0",
                "pinned_snapshot": { "model_id": "fmr.kittel", "model_version": "1.0.0", "f0_hz": 8.88e9 },
                "presentation": { "visible": true, "line_style": "dotted" }
            }
        ]
    });
    let (status, created_cmp) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({
            "expected_scene_revision": rev1,
            "definition": comparison
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created_cmp}");
    assert_eq!(created_cmp["definition"]["input_refs"].as_array().unwrap().len(), 3);
    assert_eq!(created_cmp["definition"]["analytical_refs"].as_array().unwrap().len(), 2);
    assert_eq!(created_cmp["definition"]["input_refs"][2]["mode_id"], "kittel-m0");
    assert_eq!(created_cmp["definition"]["analytical_refs"][1]["sample_id"], "kittel-s0");
    let rev2 = created_cmp["scene_revision"].as_u64().unwrap();

    // 6. Consumer-guarded DELETE: deleting `fft-fdm` or `amodel-kittel-1` while referenced by `cmp-1` MUST fail 409.
    let (status, del_fft) = send(
        &app,
        "DELETE",
        &format!("{DEFINITIONS}/fft-fdm"),
        Some(serde_json::json!({ "expected_scene_revision": rev2 })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{del_fft}");
    assert_eq!(del_fft["code"], "postprocessing_definition_has_consumers");

    let (status, del_model) = send(
        &app,
        "DELETE",
        &format!("{DEFINITIONS}/amodel-kittel-1"),
        Some(serde_json::json!({ "expected_scene_revision": rev2 })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{del_model}");
    assert_eq!(del_model["code"], "postprocessing_definition_has_consumers");

    // 7. Invalid binding mode, incomplete pin, mixed link+pin, dangling ref, conflicting v1/v2, and compute cycle MUST be rejected.
    let mut bad_binding = comparison.clone();
    bad_binding["definition_id"] = serde_json::json!("cmp-bad");
    bad_binding["analytical_refs"][0]["binding_mode"] = serde_json::json!("magic");
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": bad_binding})),
    )
    .await;
    assert!(status.is_client_error(), "{status} {rejected}");

    let mut bad_pin = comparison.clone();
    bad_pin["definition_id"] = serde_json::json!("cmp-bad-pin");
    bad_pin["analytical_refs"] = serde_json::json!([{
        "reference_id": "pin-empty",
        "binding_mode": "pin",
        "pinned_snapshot": { "model_id": "fmr.kittel", "model_version": "1.0.0" }
    }]);
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": bad_pin})),
    )
    .await;
    assert!(status.is_client_error(), "incomplete pin must fail: {status} {rejected}");

    let mut mixed_link_copy = comparison.clone();
    mixed_link_copy["definition_id"] = serde_json::json!("cmp-mixed-ref");
    mixed_link_copy["analytical_refs"] = serde_json::json!([{
        "reference_id": "ref-mixed",
        "binding_mode": "link",
        "target_model_instance_id": "amodel-kittel-1",
        "copied_config": { "model_id": "fmr.kittel" }
    }]);
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": mixed_link_copy})),
    )
    .await;
    assert!(status.is_client_error(), "mixed link+copy must fail: {status} {rejected}");

    let dangling_folder = serde_json::json!({
        "definition_id": "draft-bad-folder",
        "module_id": "analysis.analytical-study",
        "module_version": "1.0.0",
        "definition_schema": "analysis.workspace.instance.v2",
        "node_kind": "analysis.analytical-study.instance",
        "label": "Dangling Folder",
        "record_role": "analysis_instance",
        "folder_id": "does-not-exist"
    });
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": dangling_folder})),
    )
    .await;
    assert!(status.is_client_error(), "dangling folder_id must fail: {status} {rejected}");

    let conflicting_v1_v2 = serde_json::json!({
        "definition_id": "conflict-def",
        "module_id": "analysis.fft-spectrum",
        "module_version": "1.0.0",
        "definition_schema": "analysis.fft-spectrum.instance.v2",
        "node_kind": "analysis.fft-spectrum.instance",
        "label": "Conflicting v1/v2",
        "record_role": "analysis_instance",
        "data_ref": { "run_id": "run-fdm", "dataset_id": "traj-fdm", "dataset_revision": "r1" },
        "input_refs": [
            { "kind": "source_dataset", "run_id": "run-fem", "dataset_id": "traj-fem", "dataset_revision": "r2" }
        ]
    });
    let (status, rejected) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": conflicting_v1_v2})),
    )
    .await;
    assert!(status.is_client_error(), "conflicting v1/v2 must fail: {status} {rejected}");

    // Patching `fft-fdm` to depend on `cmp-1` creates a 2-hop compute cycle `fft-fdm -> cmp-1 -> fft-fdm` and MUST fail.
    let mut cyclic_fft = fft_fdm.clone();
    cyclic_fft["input_refs"] = serde_json::json!([
        { "kind": "instance_output", "instance_id": "cmp-1", "output_id": "diff", "output_revision": "1" }
    ]);
    let (status, rejected) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/fft-fdm"),
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": cyclic_fft})),
    )
    .await;
    assert!(status.is_client_error(), "compute DAG cycle must fail: {status} {rejected}");

    // 8. Deleting folder `folder-fmr` promotes its children (`fft-fdm`, `amodel-kittel-1`, `cmp-1`) to top-level (`folder_id: null`).
    let (status, after_del_folder) = send(
        &app,
        "DELETE",
        &format!("{DEFINITIONS}/folder-fmr"),
        Some(serde_json::json!({"expected_scene_revision": rev2})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after_del_folder}");
    let defs = after_del_folder["definitions"].as_array().unwrap();
    assert!(defs.iter().all(|d| d["definition_id"] != "folder-fmr"));
    assert!(defs.iter().all(|d| d["folder_id"].is_null()));
}

#[tokio::test]
async fn postprocessing_definitions_reject_folder_cycles_independently_of_compute_graph() {
    let app = seeded_app(1).await;

    let folder_a = serde_json::json!({
        "definition_id": "folder-a",
        "module_id": "analysis.workspace",
        "module_version": "1.0.0",
        "definition_schema": "analysis.workspace.folder.v2",
        "node_kind": "analysis.workspace.folder",
        "label": "Folder A",
        "record_role": "analysis_folder"
    });
    let (status, res_a) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": 1, "definition": folder_a})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res_a}");
    let rev1 = res_a["scene_revision"].as_u64().unwrap();

    let folder_b = serde_json::json!({
        "definition_id": "folder-b",
        "module_id": "analysis.workspace",
        "module_version": "1.0.0",
        "definition_schema": "analysis.workspace.folder.v2",
        "node_kind": "analysis.workspace.folder",
        "label": "Folder B",
        "record_role": "analysis_folder",
        "folder_id": "folder-a"
    });
    let (status, res_b) = send(
        &app,
        "POST",
        DEFINITIONS,
        Some(serde_json::json!({"expected_scene_revision": rev1, "definition": folder_b})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res_b}");
    let rev2 = res_b["scene_revision"].as_u64().unwrap();

    // Reparenting `folder-a` under `folder-b` creates a folder cycle and MUST fail.
    let mut cyclic_folder_a = folder_a;
    cyclic_folder_a["folder_id"] = serde_json::json!("folder-b");
    let (status, rejected) = send(
        &app,
        "PATCH",
        &format!("{DEFINITIONS}/folder-a"),
        Some(serde_json::json!({"expected_scene_revision": rev2, "definition": cyclic_folder_a})),
    )
    .await;
    assert!(status.is_client_error(), "folder cycle must fail: {status} {rejected}");
}
