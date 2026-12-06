use super::*;
use axum::http::Method;
use serde_json::{json, Value};

#[tokio::test]
async fn platform_gpus_and_recommend_endpoints_return_valid_schema() {
    let state = test_app_state();
    let app = crate::router_v2::build_v2_router().with_state(state);

    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v2/platform/gpus")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(&body_bytes(res).await).unwrap();
    assert_eq!(body["schema_version"], "fullmag.platform_gpus.v1");
    assert!(body["devices"].is_array());
    assert!(body["active_reservations"].is_array());

    let rec_res = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/platform/gpus/recommend")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "selector": "any_compatible",
                        "selection_policy": "most_free_vram"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rec_res.status(), StatusCode::OK);
    let rec_body: Value = serde_json::from_slice(&body_bytes(rec_res).await).unwrap();
    assert_eq!(rec_body["schema_version"], "fullmag.gpu_recommendation.v1");
    assert!(rec_body["eligible"].is_boolean());
}

#[tokio::test]
async fn create_session_supports_fem_gpu_double_and_auto_device_and_rejects_cpu_with_gpu_selection() {
    let state = test_app_state();
    let app = crate::router_v2::build_v2_app(state.clone());

    // Reject gpu_selection paired with device="cpu"
    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "CPU Conflict",
                        "backend": "fdm",
                        "device": "cpu",
                        "precision": "double",
                        "gpu_selection": {
                            "selector": "any_compatible",
                            "selection_policy": "auto"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // Accept FEM GPU double with on_compute gpu_selection
    let fem_gpu = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "FEM GPU Study",
                        "backend": "fem",
                        "device": "gpu",
                        "precision": "double",
                        "gpu_selection": {
                            "selector": "any_compatible",
                            "selection_policy": "least_utilized",
                            "allocation_mode": "on_compute"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fem_gpu.status(), StatusCode::CREATED);
    let fem_body: Value = serde_json::from_slice(&body_bytes(fem_gpu).await).unwrap();
    assert_eq!(fem_body["status"]["requested_execution"]["backend"], "fem");
    assert_eq!(fem_body["status"]["requested_execution"]["device"], "gpu");
    assert!(fem_body.get("gpu_reservation").is_none());

    // Study runtime resource exposes persisted gpu_selection
    let study_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v2/sessions/current/model/study")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(study_res.status(), StatusCode::OK);
    let study_body: Value = serde_json::from_slice(&body_bytes(study_res).await).unwrap();
    assert_eq!(study_body["gpu_selection"]["selector"], "any_compatible");
    assert_eq!(
        study_body["gpu_selection"]["selection_policy"],
        "least_utilized"
    );
    assert_eq!(study_body["gpu_selection"]["allocation_mode"], "on_compute");

    // Patch study runtime gpu_selection to required UUID, then reset to null
    let patched = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri("/v2/sessions/current/model/study")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "gpu_selection": {
                            "selector": "required",
                            "device_uuids": ["GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f"],
                            "selection_policy": "highest_compute_capability",
                            "allocation_mode": "on_compute"
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(patched.status(), StatusCode::OK);
    let patched_body: Value = serde_json::from_slice(&body_bytes(patched).await).unwrap();
    assert_eq!(patched_body["gpu_selection"]["selector"], "required");
    assert_eq!(
        patched_body["gpu_selection"]["device_uuids"][0],
        "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f"
    );

    // Replace current session with device="auto" and verify resolved_device stays None on manifest
    let auto_res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v2/sessions")
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({
                        "name": "Auto Device Study",
                        "backend": "fdm",
                        "device": "auto",
                        "precision": "double",
                        "replace_current": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auto_res.status(), StatusCode::CREATED);
    let current_ctx = state.current_live_session();
    let current = current_ctx.current_live_state.read().await;
    assert_eq!(
        current.as_ref().unwrap().session.requested_device,
        "auto"
    );
    assert_eq!(current.as_ref().unwrap().session.resolved_device, None);
}

#[tokio::test]
async fn openapi_spec_exposes_multi_gpu_routes_and_schemas() {
    let doc = crate::openapi_v2::openapi_json();
    let paths = doc["paths"].as_object().expect("openapi paths");
    assert!(paths.contains_key("/v2/platform/gpus"));
    assert!(paths.contains_key("/v2/platform/gpus/recommend"));
    assert!(paths.contains_key("/v2/sessions/current/gpu-reservation"));

    let schemas = doc["components"]["schemas"]
        .as_object()
        .expect("openapi schemas");
    for name in [
        "PlatformGpuInventoryResource",
        "PlatformGpuDeviceResource",
        "GpuRecommendationRequest",
        "GpuRecommendationResource",
        "SessionGpuReservationRequest",
        "SessionGpuReservationResource",
        "SessionGpuReservationSummary",
        "GpuSelectionRequestSchema",
        "GpuSelectionPolicySchema",
        "GpuAllocationModeSchema",
    ] {
        assert!(schemas.contains_key(name), "missing OpenAPI schema {name}");
    }
}
