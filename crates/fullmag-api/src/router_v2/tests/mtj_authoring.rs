use super::*;
use axum::http::header;
use serde_json::{json, Value};
use std::f64::consts::PI;

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(
            body.map(|value| Body::from(value.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let response = Box::pin(app.clone().oneshot(request)).await.unwrap();
    let status = response.status();
    let value = Box::pin(body_json(response)).await;
    (status, value)
}

async fn send_raw(app: &axum::Router, method: &str, uri: &str) -> (StatusCode, String, Vec<u8>) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let response = Box::pin(app.clone().oneshot(request)).await.unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, content_type, bytes)
}

async fn seeded_mtj_app(revision: u64, artifact_dir: Option<&std::path::Path>) -> (Arc<AppState>, axum::Router) {
    let state = test_app_state_with_live_session().await;
    let mut scene = sample_scene_document();
    scene.revision = revision;

    let base_obj = scene.objects[0].clone();
    let mut ref_layer = base_obj.clone();
    ref_layer.id = "ref_layer".to_string();
    ref_layer.name = "ref_layer".to_string();
    ref_layer.geometry.geometry_name = None;

    let mut free_layer = base_obj;
    free_layer.id = "free_layer".to_string();
    free_layer.name = "free_layer".to_string();
    free_layer.geometry.geometry_name = None;

    scene.objects.push(ref_layer);
    scene.objects.push(free_layer);

    if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
        snapshot.scene_document = Some(scene);
        snapshot.session.script_path.clear();
        if let Some(dir) = artifact_dir {
            snapshot.session.artifact_dir = dir.display().to_string();
        }
    }
    let app = build_v2_router().with_state(state.clone());
    (state, app)
}

fn multilayer_pair_selector() -> Value {
    json!({
        "kind": "multilayer_face_pair",
        "lower_object_id": "ref_layer",
        "upper_object_id": "free_layer",
        "axis": "z"
    })
}

fn box_face_selector(object_id: &str, face: &str) -> Value {
    json!({
        "kind": "box_face",
        "object_id": object_id,
        "face": face
    })
}

fn sample_tunnel_barrier(id: &str) -> Value {
    json!({
        "id": id,
        "surface_selector": multilayer_pair_selector(),
        "ra_p": 12.0e-12,
        "tmr_0": 1.2,
        "v_half": 0.45,
        "v_breakdown": 1.4,
        "refresh_mode": "per_rk_stage",
        "barrier_formulation": "broken_h1_robin",
        "reaction_on_reference": true,
        "enabled": true
    })
}

fn sample_exchange_bias(id: &str) -> Value {
    json!({
        "id": id,
        "surface_selector": box_face_selector("ref_layer", "bottom"),
        "J_eb": 8.5e-4,
        "K_rot": 1.5e-4,
        "direction": [1.0, 0.0, 0.0],
        "af_model": "static_unidirectional",
        "enabled": true
    })
}

fn sample_ipma(id: &str, tunnel_barrier_id: Option<&str>) -> Value {
    json!({
        "id": id,
        "surface_selector": box_face_selector("free_layer", "bottom"),
        "K_s": 1.1e-3,
        "vcma_xi": 4.5e-14,
        "barrier_thickness": 1.2e-9,
        "tunnel_barrier_id": tunnel_barrier_id,
        "normal": [0.0, 0.0, 1.0],
        "enabled": true
    })
}

fn sample_external_circuit(id: &str, tunnel_barrier_id: &str) -> Value {
    json!({
        "id": id,
        "topology": "four_terminal",
        "tunnel_barrier_id": tunnel_barrier_id,
        "z0": 50.0,
        "r_series": 10.0,
        "dc_bias_current": 1.0e-4,
        "rf_power_dbm": -18.0,
        "rf_frequency_hz": 450.0e6,
        "enabled": true
    })
}

#[tokio::test]
async fn mtj_status_exposes_unvalidated_mtj_authoring_capabilities() {
    let (_state, app) = seeded_mtj_app(2, None).await;
    let (status, body) = send_json(&app, "GET", "/v2/sessions/current/status", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mtj = &body["capabilities"]["mtj_authoring"];
    assert_eq!(mtj["contract_version"], "mtj-authoring-capabilities.v1");
    assert_eq!(mtj["validation_state"], "unvalidated");
    assert_eq!(mtj["tunnel_barrier"]["status"], "semantic_only");
    assert_eq!(mtj["tunnel_barrier"]["authoring_allowed"], true);
    assert_eq!(mtj["external_circuit"]["status"], "semantic_only");
    assert_eq!(mtj["mtj_sweeps"]["status"], "semantic_only");
    assert_eq!(mtj["fdm_multilayer_gpu"]["status"], "semantic_only");
    assert_eq!(mtj["fem_swept_prism_gpu"]["status"], "semantic_only");
}

#[tokio::test]
async fn mtj_crud_endpoints_enforce_revisions_and_reject_unsupported_mutations() {
    Box::pin(async {
        let (_state, app) = Box::pin(seeded_mtj_app(5, None)).await;
        let mut rev = 5u64;

        // 1. Tunnel barrier create -> get -> conflict -> patch -> get list
        let (status, tb_created) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/tunnel-barriers",
            Some(json!({
                "base_revision": rev,
                "resource": sample_tunnel_barrier("tb_mgo")
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{tb_created}");
        rev = tb_created["scene_revision"].as_u64().unwrap();
        assert_eq!(rev, 6);

        let (status, stale) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/tunnel-barriers",
            Some(json!({
                "base_revision": 5,
                "resource": sample_tunnel_barrier("tb_stale")
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale}");

        let mut tb_patched = sample_tunnel_barrier("tb_mgo");
        tb_patched["tmr_0"] = json!(1.45);
        let (status, tb_patch_res) = Box::pin(send_json(
            &app,
            "PATCH",
            "/v2/sessions/current/model/tunnel-barriers/tb_mgo",
            Some(json!({
                "base_revision": rev,
                "resource": tb_patched
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{tb_patch_res}");
        rev = tb_patch_res["scene_revision"].as_u64().unwrap();
        assert_eq!(tb_patch_res["resource"]["tmr_0"], 1.45);

        // 2. Exchange bias create -> get -> delete -> recreate
        let (status, eb_created) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/exchange-bias-interfaces",
            Some(json!({
                "base_revision": rev,
                "resource": sample_exchange_bias("eb_afm")
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{eb_created}");
        rev = eb_created["scene_revision"].as_u64().unwrap();

        let (status, eb_item) = Box::pin(send_json(
            &app,
            "GET",
            "/v2/sessions/current/model/exchange-bias-interfaces/eb_afm",
            None,
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{eb_item}");
        assert_eq!(eb_item["id"], "eb_afm");

        let (status, eb_deleted) = Box::pin(send_json(
            &app,
            "DELETE",
            "/v2/sessions/current/model/exchange-bias-interfaces/eb_afm",
            Some(json!({ "base_revision": rev })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{eb_deleted}");
        rev = eb_deleted["scene_revision"].as_u64().unwrap();

        // 3. Interfacial anisotropy create -> patch -> list
        let (status, ipma_created) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/interfacial-anisotropies",
            Some(json!({
                "base_revision": rev,
                "resource": sample_ipma("ipma_fl", Some("tb_mgo"))
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{ipma_created}");
        rev = ipma_created["scene_revision"].as_u64().unwrap();

        let (status, ipma_list) = Box::pin(send_json(
            &app,
            "GET",
            "/v2/sessions/current/model/interfacial-anisotropies",
            None,
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{ipma_list}");
        assert_eq!(ipma_list["items"].as_array().unwrap().len(), 1);

        // 4. External circuit create -> get -> unsupported rejection
        let (status, circ_created) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/external-circuits",
            Some(json!({
                "base_revision": rev,
                "resource": sample_external_circuit("circ_4t", "tb_mgo")
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{circ_created}");
        rev = circ_created["scene_revision"].as_u64().unwrap();

        let (status, circ_item) = Box::pin(send_json(
            &app,
            "GET",
            "/v2/sessions/current/model/external-circuits/circ_4t",
            None,
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{circ_item}");
        assert_eq!(circ_item["tunnel_barrier_id"], "tb_mgo");

        // Unsupported read-only payload rejected with 400 Bad Request
        let (status, rejected) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/tunnel-barriers",
            Some(json!({
                "base_revision": rev,
                "resource": {
                    "kind": "future_tunnel_barrier",
                    "id": "tb_future"
                }
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{rejected}");
    })
    .await;
}

#[tokio::test]
async fn mtj_validation_endpoint_is_clone_only_and_classifies_rules() {
    Box::pin(async {
        let (state, app) = Box::pin(seeded_mtj_app(10, None)).await;
        let initial_rev = 10u64;

        // Missing refresh_epsilon_m + nonlinear unit_bias_linear_scaling preview
        let mut bad_tb = sample_tunnel_barrier("tb_bad");
        bad_tb["refresh_mode"] = json!("magnetization_threshold");
        let (status, resp) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/mtj-validation",
            Some(json!({
                "validation_version": "mtj-authoring-validation.v1",
                "base_revision": initial_rev,
                "candidate": {
                    "kind": "tunnel_barrier",
                    "operation": "create",
                    "resource": bad_tb
                }
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        assert_eq!(resp["valid"], false);
        assert_eq!(resp["scene_revision"], initial_rev);
        let codes: Vec<&str> = resp["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect();
        assert!(
            codes.contains(&"mtj_refresh_epsilon_missing"),
            "expected mtj_refresh_epsilon_missing in {codes:?}"
        );

        // unit_bias_linear_scaling with nonlinear v_half
        let mut linear_nonlinear = sample_tunnel_barrier("tb_lin");
        linear_nonlinear["refresh_mode"] = json!("unit_bias_linear_scaling");
        let (status, resp) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/mtj-validation",
            Some(json!({
                "validation_version": "mtj-authoring-validation.v1",
                "base_revision": initial_rev,
                "candidate": {
                    "kind": "tunnel_barrier",
                    "operation": "create",
                    "resource": linear_nonlinear
                }
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        assert_eq!(resp["valid"], false);
        let codes: Vec<&str> = resp["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect();
        assert!(
            codes.contains(&"mtj_unit_bias_scaling_nonlinear_forbidden"),
            "expected mtj_unit_bias_scaling_nonlinear_forbidden in {codes:?}"
        );

        // Missing barrier id on external circuit
        let (status, resp) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/mtj-validation",
            Some(json!({
                "validation_version": "mtj-authoring-validation.v1",
                "base_revision": initial_rev,
                "candidate": {
                    "kind": "external_circuit",
                    "operation": "create",
                    "resource": sample_external_circuit("circ_bad", "missing_tb")
                }
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        let codes: Vec<&str> = resp["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect();
        assert!(
            codes.contains(&"mtj_circuit_topology_mismatch"),
            "expected mtj_circuit_topology_mismatch in {codes:?}"
        );

        // Non-static exchange bias model -> planner legality preview error
        let mut eb_rot = sample_exchange_bias("eb_rot");
        eb_rot["af_model"] = json!("granular_thermal_af");
        let (status, resp) = Box::pin(send_json(
            &app,
            "POST",
            "/v2/sessions/current/model/mtj-validation",
            Some(json!({
                "validation_version": "mtj-authoring-validation.v1",
                "base_revision": initial_rev,
                "candidate": {
                    "kind": "exchange_bias",
                    "operation": "create",
                    "resource": eb_rot
                }
            })),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{resp}");
        let codes: Vec<&str> = resp["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect();
        assert!(
            codes.contains(&"mtj_multilayer_fdm_feature_unqualified"),
            "expected mtj_multilayer_fdm_feature_unqualified in {codes:?}"
        );

        // Clone-only invariant: scene revision and collections were NOT mutated
        let snapshot = state.current_live_state.read().await;
        let scene = snapshot.as_ref().unwrap().scene_document.as_ref().unwrap();
        assert_eq!(scene.revision, initial_rev);
        assert!(scene.tunnel_barriers.is_empty());
        assert!(scene.exchange_bias_interfaces.is_empty());
        assert!(scene.external_circuits.is_empty());
    })
    .await;
}

fn write_f64_le_file(path: &std::path::Path, values: &[f64]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut bytes = Vec::with_capacity(values.len() * 8);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
}

#[tokio::test]
async fn mtj_analysis_sweep_and_spatial_fft_endpoints_serve_stage_and_zarr_fmvp() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();

    // Stage-isolated artifacts under stages/stage_rf and stages/stage_iv
    let stage_iv = root.join("stages/stage_iv");
    let stage_bc = root.join("stages/stage_bc");
    let stage_rf = root.join("stages/stage_rf");
    std::fs::create_dir_all(&stage_iv).unwrap();
    std::fs::create_dir_all(&stage_bc).unwrap();
    std::fs::create_dir_all(&stage_rf).unwrap();

    let manifest = json!({
        "schema_version": "mtj_sweep_manifest.v1",
        "study_kind": "iv_sweep",
        "circuit_id": "circ_4t",
        "status": "completed",
        "stop_reason": null,
        "diagnostic_code": null,
        "point_count": 1,
        "completed_points": 1,
        "max_breakdown_ratio": 0.15,
        "zarr_store": "iv_sweep.zarr",
        "points_json": "iv_sweep_points.json",
        "execution_provenance": null
    });
    std::fs::write(
        stage_iv.join("mtj_sweep_manifest.v1.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    std::fs::write(
        stage_iv.join("iv_sweep_points.json"),
        serde_json::to_string_pretty(&json!([{
            "point_index": 0,
            "mode": "voltage",
            "source_value": 0.2,
            "mtj_voltage_v": 0.2,
            "mtj_current_a": 1.1e-4,
            "mtj_resistance_ohm": 1818.18,
            "mtj_conductance_s": 5.5e-4,
            "mtj_tmr": 1.15,
            "mtj_joule_power_w": 2.2e-5,
            "max_barrier_voltage_v": 0.2,
            "mtj_breakdown_ratio": 0.15,
            "status": "completed",
            "diagnostic_code": null,
            "settle_steps": 100,
            "converged": true,
            "m_avg": [1.0, 0.0, 0.0],
            "vortex_core_local_energy_j": 1.2e-18
        }]))
        .unwrap(),
    )
    .unwrap();

    std::fs::write(
        stage_bc.join("bias_current_sweep_points.json"),
        serde_json::to_string_pretty(&json!([{
            "point_index": 0,
            "current_a": -2.0e-4,
            "v_mtj_mean_v": -0.35,
            "v_rms_v": 0.012,
            "mtj_resistance_ohm": 1750.0,
            "mtj_tmr": 1.10,
            "mtj_joule_power_w": 7.0e-5,
            "mtj_breakdown_ratio": 0.25,
            "f_peak_hz": 4.2e8,
            "delta_f_fwhm_hz": 1.8e7,
            "p_rf_w": 4.0e-9,
            "mean_orbit_radius_m": 18.0e-9,
            "status": "completed",
            "diagnostic_code": null,
            "m_avg": [0.9, 0.1, 0.0]
        }]))
        .unwrap(),
    )
    .unwrap();

    let f_hz = 450.0e6_f64;
    std::fs::write(
        stage_rf.join("spin_diode_sweep_points.json"),
        serde_json::to_string_pretty(&json!([{
            "point_index": 0,
            "frequency_hz": f_hz,
            "rf_power_dbm": -20.0,
            "rf_power_w": 1.0e-5,
            "field_vector_t": [0.0, 0.0, 0.0],
            "dc_bias_current_a": 0.0,
            "spin_diode_rectified_voltage_v": 2.4e-4,
            "spin_diode_in_phase_v": 2.0e-4,
            "spin_diode_quadrature_v": 1.33e-4,
            "spin_diode_sensitivity_v_per_w": 24.0,
            "rf_to_dc_efficiency": 1.15e-5,
            "mtj_resistance_ohm": 1600.0,
            "mtj_tmr": 1.2,
            "mtj_breakdown_ratio": 0.02,
            "lockin_window_start_s": 0.0,
            "lockin_window_end_s": 1.0 / f_hz,
            "lockin_weight_s": 1.0 / f_hz,
            "steps_per_cycle": 16,
            "status": "completed",
            "diagnostic_code": null,
            "snapshot_zarr_group": "snapshots/pt_0"
        }]))
        .unwrap(),
    )
    .unwrap();

    // Write Zarr v2 snapshot pt_0 with 2x2x1 FDM grid and 16 time samples
    let zarr_root = stage_rf.join("spin_diode_sweep.zarr");
    let snap_dir = zarr_root.join("snapshots/pt_0");
    std::fs::create_dir_all(&snap_dir).unwrap();
    std::fs::write(zarr_root.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
    std::fs::write(zarr_root.join("snapshots/.zgroup"), r#"{"zarr_format":2}"#).unwrap();
    std::fs::write(snap_dir.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
    std::fs::write(
        snap_dir.join(".zattrs"),
        serde_json::to_string(&json!({
            "frequency_hz": f_hz,
            "rf_power_dbm": -20.0,
            "grid_xyz": [2, 2, 1],
            "layer_index": 1,
            "layer_object_id": "free_layer"
        }))
        .unwrap(),
    )
    .unwrap();

    let n_t = 16usize;
    let timestamps: Vec<f64> = (0..n_t)
        .map(|k| (k as f64) / ((n_t as f64) * f_hz))
        .collect();
    std::fs::create_dir_all(snap_dir.join("timestamps_s")).unwrap();
    std::fs::write(
        snap_dir.join("timestamps_s/.zarray"),
        serde_json::to_string(&json!({
            "zarr_format": 2,
            "shape": [n_t],
            "chunks": [n_t],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": 0.0,
            "order": "C",
            "filters": null
        }))
        .unwrap(),
    )
    .unwrap();
    write_f64_le_file(&snap_dir.join("timestamps_s/0"), &timestamps);

    let mut m_flat = Vec::with_capacity(n_t * 4 * 3);
    for &t in &timestamps {
        let phase = 2.0 * PI * f_hz * t;
        // cell 0: mz = 0.25 * cos(wt), cell 1: mz = 0.50 * sin(wt), cells 2,3: static 0
        m_flat.extend_from_slice(&[1.0, 0.0, 0.25 * phase.cos()]);
        m_flat.extend_from_slice(&[1.0, 0.0, 0.50 * phase.sin()]);
        m_flat.extend_from_slice(&[1.0, 0.0, 0.1]);
        m_flat.extend_from_slice(&[1.0, 0.0, -0.1]);
    }
    std::fs::create_dir_all(snap_dir.join("m")).unwrap();
    std::fs::write(
        snap_dir.join("m/.zarray"),
        serde_json::to_string(&json!({
            "zarr_format": 2,
            "shape": [n_t, 1, 2, 2, 3],
            "chunks": [n_t, 1, 2, 2, 3],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": 0.0,
            "order": "C",
            "filters": null
        }))
        .unwrap(),
    )
    .unwrap();
    write_f64_le_file(&snap_dir.join("m/0.0.0.0.0"), &m_flat);

    let (_state, app) = Box::pin(seeded_mtj_app(1, Some(root))).await;

    let (status, iv_res) = Box::pin(send_json(
        &app,
        "GET",
        "/v2/sessions/current/analysis/iv-sweep/stage_iv",
        None,
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{iv_res}");
    assert_eq!(iv_res["points"].as_array().unwrap().len(), 1);
    assert_eq!(iv_res["points"][0]["mtj_tmr"], 1.15);
    assert_eq!(iv_res["manifest"]["circuit_id"], "circ_4t");

    let (status, bc_res) = Box::pin(send_json(
        &app,
        "GET",
        "/v2/sessions/current/analysis/bias-current-sweep/stage_bc",
        None,
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{bc_res}");
    assert_eq!(bc_res["points"][0]["f_peak_hz"], 4.2e8);

    let (status, rf_res) = Box::pin(send_json(
        &app,
        "GET",
        "/v2/sessions/current/analysis/rf-frequency-sweep/stage_rf",
        None,
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{rf_res}");
    assert_eq!(rf_res["points"][0]["spin_diode_rectified_voltage_v"], 2.4e-4);

    let (status, fft_meta) = Box::pin(send_json(
        &app,
        "GET",
        "/v2/sessions/current/analysis/spatial-fft/stage_rf?window_function=rectangular&source_component=mz",
        None,
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{fft_meta}");
    assert_eq!(fft_meta["n_comp"], 2);
    assert_eq!(fft_meta["quantity_id"], "mtj_spatial_fft");
    assert_eq!(fft_meta["grid_xyz"], json!([2, 2, 1]));
    assert_eq!(fft_meta["layer_object_id"], "free_layer");
    assert_eq!(fft_meta["layer_index"], 1);
    assert_eq!(fft_meta["available_points"].as_array().unwrap().len(), 1);

    let (status, ctype, bin) = Box::pin(send_raw(
        &app,
        "GET",
        "/v2/sessions/current/analysis/spatial-fft/stage_rf/field.bin?window_function=rectangular&source_component=mz",
    ))
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ctype, "application/octet-stream");
    assert_eq!(&bin[0..4], b"FMVP");
    assert_eq!(bin[4], 2); // v2
    assert_eq!(bin[5], 1); // f64
    assert_eq!(bin[6], 2); // n_comp = 2
    assert_eq!(bin.len(), 48 + 4 * 2 * 8);

    let f64_at = |idx: usize| -> f64 {
        let start = 48 + idx * 8;
        f64::from_le_bytes(bin[start..start + 8].try_into().unwrap())
    };
    let amp0 = f64_at(0);
    let phase0 = f64_at(1);
    let amp1 = f64_at(2);
    let phase1 = f64_at(3);
    assert!((amp0 - 0.25).abs() < 1e-6, "amp0={amp0}");
    assert!(phase0.abs() < 1e-6, "phase0={phase0}");
    assert!((amp1 - 0.50).abs() < 1e-6, "amp1={amp1}");
    assert!((phase1 + PI / 2.0).abs() < 1e-6, "phase1={phase1}");
    assert!(f64_at(4).abs() < 1e-12, "static cell must have 0 dynamic FFT amp");

    // Invalid query rejected cleanly with 400
    let (status, bad_query) = Box::pin(send_json(
        &app,
        "GET",
        "/v2/sessions/current/analysis/spatial-fft/stage_rf?window_function=bogus",
        None,
    ))
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_query}");
}
