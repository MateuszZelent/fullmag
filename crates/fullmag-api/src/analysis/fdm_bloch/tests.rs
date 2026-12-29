use super::*;
use axum::{body::Body, http::{Request, StatusCode}};
use serde_json::json;
use tower::ServiceExt;

fn request() -> FdmBlochRequest {
    serde_json::from_value(json!({
        "path": "/input.zarr", "route": "G", "intervals": 2, "count": 1
    })).unwrap()
}

fn fixture(root: &Path) -> Pending {
    let pending = Pending::new(root, &request()).unwrap();
    let dir = pending.output();
    fs::create_dir_all(&dir).unwrap();
    let manifest = json!({
        "grid": [2, 1, 1], "cell_m": [5e-9, 5e-9, 5e-9], "m0_dir": [1., 0., 0.],
        "source_hash": "a".repeat(64), "max_residual": 1e-10,
        "samples": [{
            "sample_index": 0, "sample_id": "g", "label": "Γ", "k_vector_rad_per_m": [0., 0., 0.],
            "modes": [{
                "mode_index": 0, "branch_id": "b0", "frequency_hz": 6e9,
                "residual": 1e-10, "overlap": 1., "quantity_id": "bloch-0-0"
            }]
        }]
    });
    fs::write(dir.join("manifest.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    fs::write(dir.join("provenance.json"), b"{}").unwrap();
    let values = [0., 0., 1., 0., 0., -0.5, 0., 0., 0., 0., 0., 0.];
    let bytes: Vec<_> = values.into_iter().flat_map(f64::to_le_bytes).collect();
    fs::write(dir.join("mode-0-0.bin"), bytes).unwrap();
    pending
}

#[test]
fn fdm_bloch_cancellation_wins_before_publish_and_holds_slot_until_exit() {
    let root = tempfile::tempdir().unwrap();
    let jobs = FdmBlochJobs::default();
    let (job, cancel) = jobs.reserve().unwrap();
    let id = &job.job_id;
    assert_eq!(jobs.transient(id, true).unwrap().state, FdmBlochState::Cancelled);
    assert!(cancel.is_cancelled());
    assert_eq!(jobs.reserve().unwrap_err().status, StatusCode::TOO_MANY_REQUESTS);
    jobs.finish(id, Ok(fixture(root.path())));
    assert_eq!(jobs.transient(id, true).unwrap().state, FdmBlochState::Cancelled);
    assert!(jobs.reserve().is_ok());
    assert!(!root.path().join("fdm-bloch").join(id).exists());
}

#[test]
fn fdm_bloch_publishes_complete_result_and_roundtrips_exact_fmvp_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let jobs = FdmBlochJobs::default();
    let (job, _) = jobs.reserve().unwrap();
    let id = &job.job_id;
    let pending = fixture(root.path());
    pending.check(&request()).unwrap();
    assert!(read_result(root.path(), id).is_err());
    jobs.finish(id, Ok(pending));
    drop(jobs);

    let result = read_result(root.path(), id).unwrap();
    assert_eq!(result.state, FdmBlochState::Succeeded);
    assert_eq!(result.result.unwrap().samples[0].modes[0].frequency_hz, 6e9);
    assert!(read_mode(root.path(), id, 1, 0).is_err());
    let bytes = read_mode(root.path(), id, 0, 0).unwrap();
    assert_eq!(&bytes[..8], b"FMVP\x02\x01\x06\0");
    assert_eq!(&bytes[28..37], b"bloch-0-0");
    assert_eq!(bytes.len(), 48 + 12 * 8);
    assert_eq!(&bytes[88..96], &(-0.5_f64).to_le_bytes());
    assert_eq!(&bytes[96..], &[0; 48]);
}

#[test]
fn fdm_bloch_refuses_truncated_modes_and_oversized_requests() {
    let root = tempfile::tempdir().unwrap();
    let pending = fixture(root.path());
    fs::write(pending.output().join("mode-0-0.bin"), [0; 8]).unwrap();
    assert!(pending.check(&request()).is_err());
    let mut req = request();
    req.count = 32;
    assert_eq!(req.sample_count().unwrap(), 1);
    req.route = FdmBlochRoute::Gxmyg;
    assert!(req.sample_count().is_err()); // 9 × 32 > 256
    req.count = 4;
    assert_eq!(req.sample_count().unwrap(), 9);
    req.intervals = 0;
    assert!(req.sample_count().is_err());
}

#[cfg(unix)]
#[test]
fn fdm_bloch_rejects_symlinked_inputs_and_mode_files() {
    let root = tempfile::tempdir().unwrap();
    let pending = fixture(root.path());
    let mode = pending.output().join("mode-0-0.bin");
    fs::rename(&mode, root.path().join("outside")).unwrap();
    std::os::unix::fs::symlink(root.path().join("outside"), mode).unwrap();
    assert!(pending.check(&request()).is_err());
    assert!(check_input_tree(&pending.output()).is_err());
}

#[tokio::test]
async fn fdm_bloch_routes_reject_invalid_ids_and_traversal_without_live_session() {
    let app = crate::router_v2::build_v2_router().with_state(crate::router_v2::tests::test_app_state());
    let base = "/v2/analysis/postprocessing/fdm-bloch/jobs";
    for (method, tail) in [("GET", "/invalid"), ("POST", "/invalid/cancel"), ("GET", "/invalid/modes/0/0")] {
        let response = app.clone().oneshot(Request::builder()
            .method(method).uri(format!("{base}{tail}")).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let body = json!({"path": "/input/../other.zarr", "route": "G", "intervals": 1, "count": 1});
    let response = app.oneshot(Request::post(base).header("content-type", "application/json")
        .body(Body::from(body.to_string())).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}
