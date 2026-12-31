use super::*;
use crate::analysis::texture_jobs::{sha256_hex_bytes, TextureJobSupervisorPolicy, FMTB_CODEC_V1};
use crate::openapi_v2::openapi_json;
use axum::http::HeaderMap;
use base64::Engine as _;
use std::time::Duration;

fn minimal_valid_png() -> Vec<u8> {
    // 32x32 RGB PNG generated with valid zlib stream and CRC32
    use std::io::Write;
    let ihdr_data: [u8; 13] = [
        0, 0, 0, 32, // width = 32
        0, 0, 0, 32, // height = 32
        8,  // bit depth = 8
        2,  // color type = RGB
        0, 0, 0,
    ];
    let mut raw = Vec::new();
    for y in 0..32_u8 {
        raw.push(0); // PNG scanline filter
        for x in 0..32_u8 {
            raw.extend_from_slice(&[x * 7, y * 7, 245]);
        }
    }
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in &raw {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;
    let len = u16::try_from(raw.len()).unwrap();
    let mut idat_data = vec![0x78, 0x01, 0x01];
    idat_data.extend_from_slice(&len.to_le_bytes());
    idat_data.extend_from_slice(&(!len).to_le_bytes());
    idat_data.extend_from_slice(&raw);
    idat_data.extend_from_slice(&adler.to_be_bytes());

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                if crc & 1 != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut tagged = Vec::with_capacity(4 + data.len());
        tagged.extend_from_slice(tag);
        tagged.extend_from_slice(data);
        let c = crc32(&tagged);
        out.write_all(&tagged).unwrap();
        out.extend_from_slice(&c.to_be_bytes());
    }

    let mut png = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
    write_chunk(&mut png, b"IHDR", &ihdr_data);
    write_chunk(&mut png, b"IDAT", &idat_data);
    write_chunk(&mut png, b"IEND", &[]);
    png
}

async fn send_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<serde_json::Value>,
) -> (StatusCode, HeaderMap, serde_json::Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let req = builder
        .body(
            body.map(|v| Body::from(v.to_string()))
                .unwrap_or_else(Body::empty),
        )
        .unwrap();
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = body_bytes(resp).await;
    let json = serde_json::from_slice(&bytes).unwrap_or_else(|err| {
        panic!(
            "{method} {uri} returned status {status} with non-JSON body ({err}): {:?}",
            String::from_utf8_lossy(&bytes)
        )
    });
    (status, headers, json)
}

async fn wait_for_terminal_job(app: &axum::Router, job_id: &str) -> serde_json::Value {
    for _ in 0..1200 {
        let (status, _, job) = send_json(
            app,
            "GET",
            &format!("/v2/analysis/textures/jobs/{job_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{job}");
        if matches!(
            job["status"].as_str(),
            Some("completed" | "failed" | "cancelled")
        ) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("job {job_id} did not reach terminal state within timeout");
}

#[test]
fn openapi_v2_registers_all_magnetic_textures_subscriptions_jobs_results_and_pptx_routes() {
    let doc = openapi_json();
    let paths = &doc["paths"];

    // Verify /subscriptions (and NEVER /previews!) on live session textures
    assert!(
        paths["/v2/sessions/current/analysis/textures"]["get"].is_object(),
        "GET /v2/sessions/current/analysis/textures must be registered"
    );
    assert!(
        paths["/v2/sessions/current/analysis/textures/subscriptions"]["post"].is_object(),
        "POST /v2/sessions/current/analysis/textures/subscriptions must be registered"
    );
    assert!(
        paths["/v2/sessions/current/analysis/textures/subscriptions/{subscription_id}"]["delete"]
            .is_object(),
        "DELETE /v2/sessions/current/analysis/textures/subscriptions/{{subscription_id}} must be registered"
    );
    assert!(
        paths
            .get("/v2/sessions/current/analysis/textures/previews")
            .is_none(),
        "forbidden /previews route must NEVER appear in OpenAPI v2"
    );
    assert!(
        paths["/v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}"]["get"]
            .is_object()
    );

    // Explicit session_id projection must exist automatically
    assert!(paths["/v2/sessions/{session_id}/analysis/textures/subscriptions"]["post"].is_object());

    // Batch/spectroscopy job, result, binary block, and PPTX report routes
    for (route, method) in [
        ("/v2/analysis/textures/jobs", "post"),
        ("/v2/analysis/textures/jobs/{job_id}", "get"),
        ("/v2/analysis/textures/jobs/{job_id}/cancel", "post"),
        ("/v2/analysis/textures/results/{result_id}", "get"),
        ("/v2/analysis/textures/results/{result_id}/tracks", "get"),
        ("/v2/analysis/textures/results/{result_id}/events", "get"),
        (
            "/v2/analysis/textures/results/{result_id}/blocks/{block_id}",
            "get",
        ),
        ("/v2/analysis/reports/pptx", "post"),
        ("/v2/analysis/reports/pptx/{report_id}", "get"),
    ] {
        assert!(
            paths[route][method].is_object(),
            "{method} {route} must be registered in OpenAPI v2"
        );
    }

    let schemas = &doc["components"]["schemas"];
    for schema in [
        "LiveTexturesAnalysisResourceV2",
        "CreateTextureSubscriptionRequestV2",
        "LiveTextureSubscriptionResourceV2",
        "LiveTextureFrameResourceV2",
        "CreateTextureAnalysisJobRequestV2",
        "TextureAnalysisJobResourceV2",
        "TextureAnalysisResultManifestV2",
        "TopologicalModeClassificationResourceV2",
        "ThieleTrajectoryFitResourceV2",
        "ThreeMagnonBicoherenceResourceV2",
        "TopologicalPptxExportRequestV2",
        "TopologicalPptxExportReceiptV2",
    ] {
        assert!(
            schemas[schema].is_object(),
            "schema {schema} must be exported in OpenAPI v2"
        );
    }
}

#[tokio::test]
async fn live_subscriptions_revision_conflict_forced_gpu_rejection_and_initial_frame_extraction() {
    let mut state = (*test_app_state_with_live_session().await).clone();
    // Managed builds may compile from a private staging tree. Python modules
    // must be loaded from the mounted source checkout at test runtime.
    let compiled_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    state.repo_root = std::env::var_os("FULLMAG_REPO_ROOT")
        .map(PathBuf::from)
        .filter(|root| {
            root.join("packages/fullmag-py/src/fullmag/analysis/textures/live.py")
                .is_file()
        })
        .unwrap_or(compiled_root);
    assert!(
        state
            .repo_root
            .join("packages/fullmag-py/src/fullmag/analysis/textures/live.py")
            .is_file(),
        "Missing live Python module under test repo_root {}",
        state.repo_root.display()
    );
    let state = Arc::new(state);
    let mut scene = sample_scene_document();
    scene.revision = 7;
    let obj_id = scene.objects[0].id.clone();

    if let Some(snapshot) = state.current_live_state.write().await.as_mut() {
        snapshot.scene_document = Some(scene);
        // A certified physical grid is required for live texture analysis.
        let certificate = fullmag_ir::FdmGridCertificateIR::new_with_masks(
            [1.0e-9, 2.0e-9, 0.0],
            [4, 4, 1],
            [1.0e-9, 1.5e-9, 2.0e-9],
            16,
            1024,
            None,
            &[0; 16],
        )
        .unwrap()
        .with_object_ids(vec![obj_id.clone()])
        .with_magnetic_object_id(obj_id.clone());
        snapshot.metadata = Some(
            serde_json::json!({
                "execution_plan": { "backend_plan": {
                    "kind": "fdm", "grid_certificate": certificate,
                    "region_mask": vec![0u32; 16], "active_mask": null
                }}
            })
            .into(),
        );
        // Uniform magnetization has zero topological charge and no invented tracks.
        let mut flat_m = Vec::with_capacity(16 * 3);
        for _ in 0..16 {
            flat_m.extend_from_slice(&[0.0, 0.0, 1.0]);
        }
        snapshot.live_state = Some(LiveState {
            status: "running".to_string(),
            updated_at_unix_ms: 1000,
            latest_step: serde_json::from_value(serde_json::json!({
                "kind": "physical_observation",
                "step": 25,
                "time": 2.5e-10,
                "dt": 1.0e-11,
                "e_ex": 0.0,
                "e_demag": 0.0,
                "e_ext": 0.0,
                "e_total": 0.0,
                "max_dm_dt": 0.0,
                "max_h_eff": 0.0,
                "wall_time_ns": 100,
                "grid": [4, 4, 1],
                "magnetization": flat_m,
                "finished": false
            }))
            .expect("StepUpdateView JSON"),
        });
    }
    {
        let snapshot = state.current_live_state.read().await;
        let snapshot = snapshot.as_ref().unwrap();
        assert!(
            crate::router_v2::handlers::data::field_resolution::is_fdm_snapshot(snapshot),
            "Fixture must resolve to the FDM lane"
        );
        assert!(
            crate::session::qualified_live_magnetization(snapshot).is_some(),
            "Fixture must provide a qualified physical magnetization"
        );
        crate::analysis::live_texture_input::resolve_live_texture_input(
            snapshot,
            &obj_id,
            &Default::default(),
        )
        .expect("Fixture must resolve to certified physical texture input");
    }
    let app = build_v2_router().with_state(state.clone());

    // 1. Forced GPU analysis_device must be rejected fail-closed with 422
    let (status, _, gpu_err) = send_json(
        &app,
        "POST",
        "/v2/sessions/current/analysis/textures/subscriptions",
        Some(serde_json::json!({
            "object_id": obj_id,
            "analysis_device": "gpu",
            "expected_scene_revision": 7
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{gpu_err}");
    assert_eq!(gpu_err["code"], "unsupported_analysis_device_gpu");

    // 2. Stale expected_scene_revision must be rejected with 409 Conflict
    let (status, _, rev_err) = send_json(
        &app,
        "POST",
        "/v2/sessions/current/analysis/textures/subscriptions",
        Some(serde_json::json!({
            "object_id": obj_id,
            "analysis_device": "auto",
            "expected_scene_revision": 6
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{rev_err}");
    assert_eq!(rev_err["code"], "scene_revision_conflict");

    // 3. Valid subscription with analysis_device="auto" preserves requested="auto" -> resolved="cpu"
    let (status, _, sub) = send_json(
        &app,
        "POST",
        "/v2/sessions/current/analysis/textures/subscriptions",
        Some(serde_json::json!({
            "object_id": obj_id,
            "analysis_device": "auto",
            "expected_scene_revision": 7,
            "idempotency_key": "idem-live-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{sub}");
    assert_eq!(sub["requested_analysis_device"], "auto");
    assert_eq!(sub["resolved_analysis_device"], "cpu");
    let sub_id = sub["subscription_id"].as_str().unwrap().to_string();
    let mon_id = sub["monitor_id"].as_str().unwrap().to_string();

    // Idempotent replay returns 200 OK with same subscription_id
    let (status, _, replay) = send_json(
        &app,
        "POST",
        "/v2/sessions/current/analysis/textures/subscriptions",
        Some(serde_json::json!({
            "object_id": obj_id,
            "analysis_device": "auto",
            "expected_scene_revision": 7,
            "idempotency_key": "idem-live-1"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["subscription_id"], sub_id);

    // 4. GET live textures overview & initial extracted frame
    let (status, _, overview) =
        send_json(&app, "GET", "/v2/sessions/current/analysis/textures", None).await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    assert_eq!(overview["subscriptions"].as_array().unwrap().len(), 1);
    assert_eq!(overview["capabilities"]["gpu_analysis_supported"], false);

    let mut frame = serde_json::Value::Null;
    let mut status = StatusCode::NOT_FOUND;
    for _ in 0..600 {
        let response = send_json(
            &app,
            "GET",
            &format!("/v2/sessions/current/analysis/textures/{mon_id}/frames/latest"),
            None,
        )
        .await;
        status = response.0;
        frame = response.2;
        if status == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if status != StatusCode::OK {
        let (_, _, diagnostics) =
            send_json(&app, "GET", "/v2/sessions/current/analysis/textures", None).await;
        panic!("Live texture frame unavailable: HTTP {status}, response={frame}, overview={diagnostics}, repo_root={}",
            state.repo_root.display());
    }
    assert!(frame["detections"].as_array().unwrap().is_empty());
    assert!(frame["track_samples"].as_array().unwrap().is_empty());
    assert_eq!(frame["source_step"], 25);
    assert_eq!(frame["provenance"]["requested_analysis_device"], "auto");
    assert_eq!(frame["provenance"]["resolved_analysis_device"], "cpu");

    // 5. The owning session can release a subscription.
    let (status, _, deleted) = send_json(
        &app,
        "DELETE",
        &format!("/v2/sessions/current/analysis/textures/subscriptions/{sub_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{deleted}");
    assert_eq!(deleted["released"], true);

    // Recreate it before advancing the session epoch.
    let (status, _, replacement) = send_json(
        &app,
        "POST",
        "/v2/sessions/current/analysis/textures/subscriptions",
        Some(serde_json::json!({
            "object_id": obj_id,
            "analysis_device": "auto",
            "expected_scene_revision": 7,
            "idempotency_key": "idem-live-2"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{replacement}");
    let replacement_id = replacement["subscription_id"].as_str().unwrap().to_string();

    // A superseded owner cannot access or delete the old subscription.
    state
        .current_live_session_epoch
        .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    let (status, _, owner_err) = send_json(
        &app,
        "GET",
        &format!("/v2/sessions/current/analysis/textures/{mon_id}/frames/latest"),
        None,
    )
    .await;
    assert!(matches!(status, StatusCode::CONFLICT | StatusCode::NOT_FOUND), "{owner_err}");
    if status == StatusCode::CONFLICT {
        assert_eq!(owner_err["code"], "session_owner_mismatch");
    }

    let (status, _, deleted) = send_json(
        &app,
        "DELETE",
        &format!("/v2/sessions/current/analysis/textures/subscriptions/{replacement_id}"),
        None,
    )
    .await;
    assert!(matches!(status, StatusCode::CONFLICT | StatusCode::NOT_FOUND), "{deleted}");
    if status == StatusCode::CONFLICT {
        assert_eq!(deleted["code"], "session_owner_mismatch");
    }

    // The superseded subscription is eventually removed by its worker.
    for _ in 0..100 {
        if !state.live_textures.subscription_is_active(&replacement_id) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!state.live_textures.subscription_is_active(&replacement_id));
}

#[tokio::test]
async fn jobs_202_to_completed_cache_hit_binary_blocks_atomic_publication_cancellation_and_security(
) {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace_dir = temp.path().join("workspace");
    fs::create_dir_all(&workspace_dir).unwrap();

    let mut state_mut = (*test_app_state()).clone();
    state_mut.current_workspace_root = workspace_dir.clone();
    state_mut.submit_store_root = Some(workspace_dir.clone());
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    state_mut.repo_root = repo_root;
    let state = Arc::new(state_mut);
    let app = build_v2_router().with_state(state.clone());

    // Write a synthetic fullmag.skyrmion.v1 trajectory artifact inside the jailed workspace
    let traj_path = workspace_dir.join("fege_track.json");
    fs::write(
        &traj_path,
        serde_json::json!({
            "schema_version": "fullmag.skyrmion.v1",
            "time_kind": "physical_time_s",
            "samples": [
                {"time_s": 0.0, "x_m": 50.0e-9, "y_m": 20.0e-9, "q": -1.0},
                {"time_s": 1.0e-9, "x_m": 60.0e-9, "y_m": 22.0e-9, "q": -1.0},
                {"time_s": 2.0e-9, "x_m": 70.0e-9, "y_m": 24.0e-9, "q": -1.0}
            ]
        })
        .to_string(),
    )
    .unwrap();

    // 1. Forced GPU job request rejected with 422 before queueing
    let (status, _, gpu_err) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "track",
            "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
            "analysis_device": "gpu"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{gpu_err}");
    assert_eq!(gpu_err["code"], "unsupported_analysis_device_gpu");

    // 2. Path traversal ('..') and escaping symlink rejected fail-closed
    let (status, _, trav_err) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "track",
            "source": {"kind": "artifact_path", "path": "../outside.json"}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{trav_err}");
    assert!(trav_err["error"].as_str().unwrap().contains(".."));

    let outside_file = temp.path().join("secret_outside_jail.json");
    fs::write(&outside_file, "{}").unwrap();
    #[cfg(unix)]
    {
        let escape_link = workspace_dir.join("escape_link.json");
        std::os::unix::fs::symlink(&outside_file, &escape_link).unwrap();
        let (status, _, sym_err) = send_json(
            &app,
            "POST",
            "/v2/analysis/textures/jobs",
            Some(serde_json::json!({
                "operation": "track",
                "source": {"kind": "artifact_path", "path": escape_link.display().to_string()}
            })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{sym_err}");
        assert_eq!(sym_err["code"], "path_outside_allowed_roots");
    }

    // 3. Submit valid 202 job -> wait for completed -> fetch result, tracks, and binary FMTB.v1 block
    // Portable artifacts can be analyzed without an active live session.
    // Concurrent retries with the same key must install exactly one job.
    let request = serde_json::json!({
        "operation": "track",
        "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
        "analysis_device": "auto",
        "idempotency_key": "portable-track-1"
    });
    let (first, retry) = tokio::join!(
        send_json(&app, "POST", "/v2/analysis/textures/jobs", Some(request.clone())),
        send_json(&app, "POST", "/v2/analysis/textures/jobs", Some(request.clone())),
    );
    let (status, _, submitted) = first;
    assert_eq!(status, StatusCode::ACCEPTED, "{submitted}");
    assert_eq!(retry.0, StatusCode::ACCEPTED, "{}", retry.2);
    assert_eq!(submitted["job_id"], retry.2["job_id"]);
    let mut changed = request.clone();
    changed["parameters"] = serde_json::json!({"different_measurement": true});
    let (status, _, conflict) = send_json(
        &app, "POST", "/v2/analysis/textures/jobs", Some(changed),
    ).await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "idempotency_key_conflict");
    assert_eq!(submitted["cache_hit"], false);
    let job_id = submitted["job_id"].as_str().unwrap().to_string();
    let cache_key = submitted["cache_key"].as_str().unwrap().to_string();

    let finished_job = wait_for_terminal_job(&app, &job_id).await;
    assert_eq!(finished_job["status"], "completed", "{finished_job}");
    let result_id = finished_job["result_id"].as_str().unwrap().to_string();

    // A second context can submit the same file with the same idempotency
    // key. Reusing the first job URL would hide its early realtime revisions
    // behind the previous terminal revision in the browser.
    let mut second = (*test_app_state_with_live_session().await).clone();
    second.current_workspace_root = workspace_dir.clone();
    second.submit_store_root = Some(workspace_dir.clone());
    second.repo_root = state.repo_root.clone();
    let second = Arc::new(second);
    let second_app = build_v2_router().with_state(second.clone());
    let (status, _, independent) = send_json(
        &second_app, "POST", "/v2/analysis/textures/jobs", Some(request),
    ).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{independent}");
    assert_eq!(independent["cache_key"], cache_key);
    assert_eq!(independent["cache_hit"], false);
    assert_ne!(independent["job_id"], job_id);
    let independent = wait_for_terminal_job(
        &second_app, independent["job_id"].as_str().unwrap(),
    ).await;
    assert_eq!(independent["status"], "completed", "{independent}");
    assert_ne!(independent["result_id"], result_id);
    let (foreign, _, _) = send_json(
        &second_app, "GET", &format!("/v2/analysis/textures/jobs/{job_id}"), None,
    ).await;
    assert_eq!(foreign, StatusCode::NOT_FOUND);

    // 4. Re-submitting identical job hits SHA-256 cache immediately (202 with cache_hit=true & same result_id)
    let (status, _, cached_job) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "track",
            "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
            "analysis_device": "auto"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{cached_job}");
    assert_eq!(cached_job["cache_hit"], true);
    assert_eq!(cached_job["cache_key"], cache_key);
    assert_eq!(cached_job["result_id"], result_id);

    // 5. Atomic publication: forced recompute that fails mid-flight MUST NOT overwrite the completed cached result!
    let (status, _, failing_job) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "bicoherence_3ms",
            "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
            "parameters": {"force_recompute": true}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let failed_terminal =
        wait_for_terminal_job(&app, failing_job["job_id"].as_str().unwrap()).await;
    assert_eq!(
        failed_terminal["status"], "failed",
        "A three-sample record cannot establish 3MS"
    );
    assert!(failed_terminal["result_id"].is_null());

    // Previous completed result and cache entry remain 100% intact!
    let (status, res_headers, manifest) = send_json(
        &app,
        "GET",
        &format!("/v2/analysis/textures/results/{result_id}"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{manifest}");
    assert_eq!(manifest["schema_version"], "fullmag.magnetic_textures.v1");
    assert!(manifest["bicoherence_3ms"].is_null());
    assert_eq!(manifest["completeness"]["is_complete"], true);
    assert_eq!(manifest["completeness"]["recorded_sample_count"], 3);
    assert_eq!(
        manifest["provenance"]["resolved_execution"]["device"],
        "unknown"
    );
    assert!(res_headers.get(header::ETAG).is_some());

    let (status, _, tracks_page) = send_json(
        &app,
        "GET",
        &format!("/v2/analysis/textures/results/{result_id}/tracks?limit=2"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tracks_page["total_samples"], 3);
    assert_eq!(tracks_page["samples"].as_array().unwrap().len(), 2);

    assert!(tracks_page["samples"][0]["radius_m"].is_null());
    assert_eq!(tracks_page["samples"][1]["source_time_s"], 1.0e-9);
    // Fetch binary block and verify FMTB.v1 header + SHA-256 checksum
    let block_req = Request::builder()
        .method("GET")
        .uri(format!(
            "/v2/analysis/textures/results/{result_id}/blocks/tracks_txy"
        ))
        .body(Body::empty())
        .unwrap();
    let block_resp = app.clone().oneshot(block_req).await.unwrap();
    assert_eq!(block_resp.status(), StatusCode::OK);
    assert_eq!(
        block_resp.headers().get("x-fullmag-codec").unwrap(),
        FMTB_CODEC_V1
    );
    assert_eq!(block_resp.headers().get("x-fullmag-shape").unwrap(), "3,3");
    let expected_block_sha = block_resp
        .headers()
        .get("x-fullmag-sha256")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let block_bytes = axum::body::to_bytes(block_resp.into_body(), 10 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(&block_bytes[0..8], b"FMTB.v1\0");
    assert_eq!(sha256_hex_bytes(&block_bytes), expected_block_sha);

    // 6. Cancellation kills running worker cleanly without affecting completed results
    let (status, _, slow_job) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "classify_modes",
            "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
            "parameters": {"force_recompute": true}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let slow_job_id = slow_job["job_id"].as_str().unwrap();
    let (status, _, cancelled) = send_json(
        &app,
        "POST",
        &format!("/v2/analysis/textures/jobs/{slow_job_id}/cancel"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cancelled}");
    assert_eq!(cancelled["status"], "cancelled");

    // 7. Memory / RAM limit enforcement fails closed without crashing API process
    state.texture_jobs.set_policy(TextureJobSupervisorPolicy {
        timeout: Duration::from_secs(30),
        max_worker_memory_bytes: 128 * 1024 * 1024, // 128 MiB RLIMIT_AS
        max_stdout_bytes: 4 * 1024 * 1024,
    });
    let (status, _, oom_job) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({
            "operation": "detect",
            "source": {"kind": "artifact_path", "path": traj_path.display().to_string()},
            "parameters": {"force_recompute": true}
        })),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let oom_terminal = wait_for_terminal_job(&app, oom_job["job_id"].as_str().unwrap()).await;
    assert_eq!(oom_terminal["status"], "failed", "{oom_terminal}");

    // A reimport on a live context invalidates the first incarnation.
    {
        let _transition = second.current_live_session_transition.lock().await;
        second.current_live_session_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    let (status, _, body) = send_json(
        &second_app, "GET", &format!("/v2/analysis/textures/jobs/{}", independent["job_id"].as_str().unwrap()), None,
    ).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Portable jobs started in an empty workspace follow the registry epoch.
    // Open and retire a session, then exercise the old URLs again while empty.
    let before = crate::analysis::texture_jobs::empty_texture_workspace_scope(&state).await.unwrap();
    {
        let _registry = state.session_registry_transition.lock().await;
        let context = state.new_live_session_context(32, 0);
        *context.current_live_state.write().await = second.current_live_state.read().await.clone();
        state.allocate_live_session_epoch().unwrap();
        state.insert_live_session("test-session".into(), context, true);
        state.allocate_live_session_epoch().unwrap();
        assert!(state.remove_live_session("test-session").is_some());
    }
    let after = crate::analysis::texture_jobs::empty_texture_workspace_scope(&state).await.unwrap();
    assert_ne!(before, after);
    for uri in [
        format!("/v2/analysis/textures/jobs/{job_id}"),
        format!("/v2/analysis/textures/results/{result_id}"),
        format!("/v2/analysis/textures/results/{result_id}/tracks"),
        format!("/v2/analysis/textures/results/{result_id}/events"),
        format!("/v2/analysis/textures/results/{result_id}/blocks/tracks_txy"),
    ] {
        let (status, _, body) = send_json(&app, "GET", &uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}: {body}");
    }
    let (status, _, body) = send_json(
        &app, "POST", &format!("/v2/analysis/textures/jobs/{job_id}/cancel"), None,
    ).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = send_json(
        &app, "POST", "/v2/analysis/reports/pptx",
        Some(serde_json::json!({"result_id": result_id, "output_filename": "foreign.pptx",
            "output_dir": workspace_dir.display().to_string()})),
    ).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!workspace_dir.join("foreign.pptx").exists());
}

#[tokio::test]
async fn pptx_report_export_verifies_ooxml_zip_attachments_overwrite_guard_and_download_headers() {
    let temp = tempfile::tempdir().expect("tempdir");
    let workspace_dir = temp.path().join("pptx_workspace");
    fs::create_dir_all(&workspace_dir).unwrap();

    let mut state_mut = (*test_app_state_with_live_session().await).clone();
    state_mut.current_workspace_root = workspace_dir.clone();
    state_mut.submit_store_root = Some(workspace_dir.clone());
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    state_mut.repo_root = repo_root;
    let state = Arc::new(state_mut);
    let app = build_v2_router().with_state(state.clone());

    // 1. Path traversal in output_filename rejected
    let (status, _, bad_fn) = send_json(
        &app,
        "POST",
        "/v2/analysis/reports/pptx",
        Some(serde_json::json!({
            "output_filename": "../evil.pptx",
            "output_dir": workspace_dir.display().to_string()
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{bad_fn}");

    // 2. Spoofed ui_capture SHA-256 rejected with 422
    let png_bytes = minimal_valid_png();
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    let png_sha = sha256_hex_bytes(&png_bytes);

    let (status, _, bad_sha) = send_json(
        &app,
        "POST",
        "/v2/analysis/reports/pptx",
        Some(serde_json::json!({
            "output_filename": "bad_sha.pptx",
            "output_dir": workspace_dir.display().to_string(),
            "ui_capture_attachments": [{
                "slot_id": "viewport_3d",
                "png_base64": png_b64,
                "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                "label": "3D Skyrmion Core"
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad_sha}");
    assert_eq!(bad_sha["code"], "ui_capture_sha256_mismatch");

    let (status, _, missing) = send_json(
        &app,
        "POST",
        "/v2/analysis/reports/pptx",
        Some(serde_json::json!({"output_filename": "no-result.pptx",
            "output_dir": workspace_dir.display().to_string()})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{missing}");
    assert!(!workspace_dir.join("no-result.pptx").exists());

    // Legacy files contain one core per frame. Interleaved cores at the same
    // time must fail rather than be interpreted as one trajectory.
    let interleaved = workspace_dir.join("interleaved.json");
    fs::write(&interleaved, serde_json::json!({
        "schema": "fullmag.skyrmion.v1", "source": "legacy", "layer": 0,
        "time_kind": "physical_s",
        "samples": [
            {"track_id": "a", "time_s": 0.0, "x_m": 50e-9, "y_m": 20e-9, "q": -1.0, "status": "ok"},
            {"track_id": "b", "time_s": 0.0, "x_m": 90e-9, "y_m": 20e-9, "q": -1.0, "status": "ok"}
        ]
    }).to_string()).unwrap();
    let (status, _, submitted_interleaved) = send_json(
        &app, "POST", "/v2/analysis/textures/jobs",
        Some(serde_json::json!({"operation": "track",
            "source": {"kind": "artifact_path", "path": interleaved.display().to_string()}})),
    ).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{submitted_interleaved}");
    let failed = wait_for_terminal_job(&app, submitted_interleaved["job_id"].as_str().unwrap()).await;
    assert_eq!(failed["status"], "failed", "{failed}");
    assert!(failed["result_id"].is_null());

    let source = workspace_dir.join("trajectory.json");
    fs::write(
        &source,
        serde_json::json!({
            "schema": "fullmag.skyrmion.v1", "source": "trajectory", "layer": 0,
            "time_kind": "physical_s",
            "samples": [
                {"time_s": 0.0, "x_m": 50e-9, "y_m": 20e-9, "q": -1.0, "status": "ok"},
                {"time_s": 1.0e-9, "x_m": 60e-9, "y_m": 22e-9, "q": -1.0, "status": "ok"}
            ]
        }).to_string(),
    ).unwrap();
    let (status, _, submitted) = send_json(
        &app,
        "POST",
        "/v2/analysis/textures/jobs",
        Some(serde_json::json!({"operation":"track",
            "source": {"kind":"artifact_path", "path":source.display().to_string()}})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{submitted}");
    let measurement = wait_for_terminal_job(&app, submitted["job_id"].as_str().unwrap()).await;
    assert_eq!(measurement["status"], "completed", "{measurement}");

    let result_id = measurement["result_id"].as_str().unwrap();
    let (status, _, manifest) = send_json(
        &app, "GET", &format!("/v2/analysis/textures/results/{result_id}"), None,
    ).await;
    assert_eq!(status, StatusCode::OK, "{manifest}");
    let cache_key = manifest["cache_key"].as_str().unwrap();
    let revision = manifest["source"]["dataset_revision"].as_str().unwrap();
    for field in ["expected_result_cache_key", "expected_dataset_revision"] {
        let mut request = serde_json::json!({
            "result_id": result_id, "output_filename": "stale.pptx",
            "output_dir": workspace_dir.display().to_string()
        });
        request[field] = serde_json::json!("stale");
        let (status, _, error) = send_json(&app, "POST", "/v2/analysis/reports/pptx", Some(request)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error["code"], "pptx_revision_conflict");
    }
    let (status, _, source_only) = send_json(
        &app, "POST", "/v2/analysis/reports/pptx",
        Some(serde_json::json!({"source": {"kind": "artifact_path", "path": source.display().to_string()},
            "output_filename": "source-only.pptx", "output_dir": workspace_dir.display().to_string()})),
    ).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{source_only}");
    assert!(!workspace_dir.join("source-only.pptx").exists());

    // 3. Valid PPTX export succeeds atomically and verifies ZIP/OOXML
    let (status, _, receipt) = send_json(
        &app,
        "POST",
        "/v2/analysis/reports/pptx",
        Some(serde_json::json!({
            "result_id": result_id,
            "expected_result_cache_key": cache_key,
            "expected_dataset_revision": revision,
            "output_filename": "skyrmion_modes_report.pptx",
            "output_dir": workspace_dir.display().to_string(),
            "theme": "publication_light",
            "overwrite": false,
            "ui_capture_attachments": [{
                "slot_id": "viewport_3d",
                "png_base64": png_b64,
                "sha256": png_sha,
                "label": "3D Skyrmion Core"
            }]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{receipt}");
    assert_eq!(
        receipt["schema_version"],
        "fullmag.topological_report_pptx.v1"
    );
    assert_eq!(receipt["verified_zip_integrity"], true);
    assert_eq!(receipt["provenance_binding"]["result_id"], result_id);
    assert_eq!(receipt["provenance_binding"]["result_cache_key"], cache_key);
    assert_eq!(receipt["provenance_binding"]["source_id"], manifest["source"]["source_id"]);
    assert_eq!(receipt["provenance_binding"]["dataset_revision"], revision);
    assert_eq!(receipt["provenance_binding"]["requested_execution"], manifest["provenance"]["requested_execution"]);
    assert_eq!(receipt["provenance_binding"]["resolved_execution"], manifest["provenance"]["resolved_execution"]);
    assert!(receipt["slide_count"].as_u64().unwrap() >= 4);
    assert_eq!(receipt["plot_provenance_summary"]["data_render_count"], 1);
    assert_eq!(receipt["plot_provenance_summary"]["ui_capture_count"], 1);
    let report_id = receipt["report_id"].as_str().unwrap().to_string();
    let expected_pptx_sha = receipt["sha256"].as_str().unwrap().to_string();

    // 4. Implicit overwrite without overwrite=true rejected with 409 Conflict without clobbering existing file
    let (status, _, conflict) = send_json(
        &app,
        "POST",
        "/v2/analysis/reports/pptx",
        Some(serde_json::json!({
            "output_filename": "skyrmion_modes_report.pptx",
            "output_dir": workspace_dir.display().to_string(),
            "overwrite": false
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["code"], "pptx_output_already_exists");

    // 5. GET /v2/analysis/reports/pptx/{report_id} streams verified OOXML MIME & attachment headers
    let dl_req = Request::builder()
        .method("GET")
        .uri(format!("/v2/analysis/reports/pptx/{report_id}"))
        .body(Body::empty())
        .unwrap();
    let dl_resp = app.clone().oneshot(dl_req).await.unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert_eq!(
        dl_resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    let disp = dl_resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        disp.contains("attachment") && disp.contains("skyrmion_modes_report.pptx"),
        "unexpected Content-Disposition: {disp}"
    );
    assert_eq!(
        dl_resp.headers().get("x-fullmag-sha256").unwrap(),
        &expected_pptx_sha
    );
    let dl_bytes = axum::body::to_bytes(dl_resp.into_body(), 32 * 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(&dl_bytes[0..4], b"PK\x03\x04");
    assert_eq!(sha256_hex_bytes(&dl_bytes), expected_pptx_sha);
    {
        use std::io::Read as _;
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&dl_bytes)).unwrap();
        let mut notes = String::new();
        archive.by_name("ppt/notesSlides/notesSlide1.xml").unwrap().read_to_string(&mut notes).unwrap();
        assert!(notes.contains(cache_key) && notes.contains(revision));
        assert!(notes.contains("requested_execution") && notes.contains("resolved_execution"));
        assert!(notes.contains("requested_analysis_device") && notes.contains("resolved_analysis_device"));
    }

    // A report receipt and its source stay owned by the original epoch.
    {
        let _transition = state.current_live_session_transition.lock().await;
        state.current_live_session_epoch.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    let (status, _, body) = send_json(
        &app, "GET", &format!("/v2/analysis/reports/pptx/{report_id}"), None,
    ).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = send_json(
        &app, "POST", "/v2/analysis/reports/pptx",
        Some(serde_json::json!({"result_id": measurement["result_id"],
            "comparison_result_ids": [measurement["result_id"]],
            "output_filename": "foreign.pptx", "output_dir": workspace_dir.display().to_string()})),
    ).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!workspace_dir.join("foreign.pptx").exists());
}
