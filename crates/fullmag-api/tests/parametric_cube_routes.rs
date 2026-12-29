use std::f64::consts::FRAC_PI_3;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::Arc;

use axum::body::{to_bytes, Body};
use axum::http::{header, Request, StatusCode};
use fullmag_api::parametric_cube::{
    decode_parametric_cube_fmpc01, encode_parametric_cube_fmpc01, router_for_cube_root,
    router_for_cube_store, Fmpc01ColumnData, Fmpc01Dtype, Fmpc01RankScope,
    ModeFieldOmittedByRetentionError, ParametricCubeManifestResponse, ParametricCubeStore,
    StaleEigenModeMeshError, FMPC01_FLAG_HAS_K_AXIS, FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY,
    FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES, FMPC01_FLAG_HAS_TRACKING, FMPC01_FLAG_IS_PARTIAL,
    FMPC01_HEADER_BYTES,
};
use fullmag_application::{
    CaseFailureRecord, CompletedCasePayload, EquilibriumScalarsPayload, ModalPointScalarsPayload,
    ModeField3DPayload, NominalMeshIdentity, ParametricAxisInitSpec, ParametricCubeInitSpec,
    ParametricCubeWriter,
};
use fullmag_ir::{
    ModalFieldRetentionKind, ModalFieldRetentionPolicy, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR,
};
use serde_json::{json, Value};
use tower::ServiceExt;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "fullmag-{prefix}-{}-{nonce}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_completed_case(
    case_index: usize,
    k_count: usize,
    mode_count: usize,
    node_count: usize,
) -> CompletedCasePayload {
    let mut modal_scalars = Vec::with_capacity(k_count);
    let mut mode_fields_3d = Vec::new();
    for k_idx in 0..k_count {
        let mut modes = Vec::with_capacity(mode_count);
        for m_idx in 0..mode_count {
            let base = (case_index * 100 + k_idx * 10 + m_idx) as f64;
            modes.push(ModalPointScalarsPayload {
                freq_hz: 5.0e9 + base * 1.25e8 + 0.123456789012345,
                linewidth_hz: 1.5e7 + base * 1.0e5 + 0.987654321098,
                eta_fmr: 0.85 - 0.05 * (m_idx as f64),
                bls_intensity: 0.42 + 0.03 * (k_idx as f64),
                ipr: 0.125 + 0.01 * (m_idx as f64),
                v_group_m_per_s: 1200.5 + 25.25 * (k_idx as f64),
                ellipticity: 0.35 + 0.02 * (m_idx as f64),
            });

            // Interleaved [re_x, im_x, re_y, im_y, re_z, im_z] per node.
            let mut dm = Vec::with_capacity(node_count * 6);
            for node in 0..node_count {
                let re_x = (case_index as f32) + 0.1 * (node as f32) + 1.0;
                let im_x = (k_idx as f32) + 0.2 * (m_idx as f32) + 0.5;
                let re_y = -0.5 * (node as f32) - 0.25;
                let im_y = 0.75 + 0.05 * (case_index as f32);
                let re_z = 0.3 * (m_idx as f32);
                let im_z = -0.4 * (k_idx as f32);
                dm.extend_from_slice(&[re_x, im_x, re_y, im_y, re_z, im_z]);
            }
            mode_fields_3d.push(ModeField3DPayload {
                k_index: k_idx,
                mode_index: m_idx,
                dm_re_im_interleaved_f32: dm,
            });
        }
        modal_scalars.push(modes);
    }

    let eq_nodes: Vec<[f64; 3]> = (0..node_count)
        .map(|node| {
            let angle = 0.1 * (case_index as f64) + 0.05 * (node as f64);
            [angle.cos(), angle.sin(), 0.0]
        })
        .collect();

    CompletedCasePayload {
        case_id: format!("case_{case_index:04}"),
        requested_execution: json!({
            "backend": "auto",
            "device": "gpu",
            "precision": "fp64"
        }),
        resolved_execution: json!({
            "backend": "fem_gpu",
            "device": "gpu",
            "gpu_uuid": "GPU-11111111-2222-3333-4444-555555555555",
            "fallback_used": false
        }),
        equilibrium_scalars: EquilibriumScalarsPayload {
            m_avg: [0.95 - 0.1 * (case_index as f64), 0.05 * (case_index as f64), 0.0],
            e_total_j: -1.234567890123e-16 * (1.0 + case_index as f64),
            e_zeeman_j: -1.0e-16,
            e_demag_j: 2.0e-17,
            e_exchange_j: 1.0e-17,
            e_anisotropy_j: 0.0,
            e_dmi_j: 0.0,
            max_torque_a_per_m: 1.25e-5 * (1.0 + case_index as f64),
        },
        equilibrium_m_nodes: Some(eq_nodes),
        modal_scalars,
        mode_fields_3d,
        shard_receipt_sha256: Some(format!("sha256:{:064x}", case_index + 1)),
    }
}

fn create_fixture_cube(
    root: &std::path::Path,
    dataset_id: &str,
    retention: ModalFieldRetentionPolicy,
    topology_fingerprint: &str,
    fail_last_case: bool,
) -> (PathBuf, u64) {
    let zarr_root = root.join(format!("{dataset_id}.zarr"));
    let case_count = 4usize; // 2x2 product sweep: B_ext_x (2) x angle (2)
    let k_count = 3usize;
    let mode_count = 4usize;
    let node_count = 5usize;

    let spec = ParametricCubeInitSpec {
        dataset_id: dataset_id.to_string(),
        sweep_node_id: "sweep_bias_2d".to_string(),
        axes: vec![
            ParametricAxisInitSpec {
                name: "B_ext_x".to_string(),
                si_unit: "A/m".to_string(),
                display_unit: "T".to_string(),
                components_per_entry: 1,
                values_si: vec![7957.747154594767, 7957.747154594767, 79577.47154594767, 79577.47154594767],
                shape: vec![2],
            },
            ParametricAxisInitSpec {
                name: "phi_ext".to_string(),
                si_unit: "rad".to_string(),
                display_unit: "deg".to_string(),
                components_per_entry: 1,
                values_si: vec![0.0, 0.5, 0.0, 0.5],
                shape: vec![2],
            },
        ],
        case_count,
        k_vectors_rad_per_m: vec![
            [0.0, 0.0, 0.0],
            [1.0e7, 0.0, 0.0],
            [2.0e7, 0.0, 0.0],
        ],
        k_path_s_rad_per_m: vec![0.0, 1.0e7, 2.0e7],
        mode_count,
        field_retention: retention,
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "pipelined_continuation".to_string(),
        nominal_mesh: Some(NominalMeshIdentity {
            topology_fingerprint: topology_fingerprint.to_string(),
            node_count,
            cell_count: 12,
            discretization: "fem".to_string(),
            grid_shape: None,
        }),
        study_pipeline_snapshot: None,
    };

    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init zarr");
    let commit_limit = if fail_last_case { case_count - 1 } else { case_count };
    for case_idx in 0..commit_limit {
        writer
            .commit_case_result(case_idx, sample_completed_case(case_idx, k_count, mode_count, node_count))
            .expect("commit case");
    }
    if fail_last_case {
        writer
            .mark_case_failed(case_count - 1, CaseFailureRecord::timeout("shard timeout"))
            .expect("mark failed");
    }

    let modal_len = case_count * k_count * mode_count;
    let mut branch_ids = vec![-1i32; modal_len];
    for c in 0..commit_limit {
        for k in 0..k_count {
            for m in 0..mode_count {
                branch_ids[(c * k_count + k) * mode_count + m] = (m + 10) as i32;
            }
        }
    }
    // edge_axis0_steps = (4 / 2) * (2 - 1) = 2 => 2 * 3 * 4 = 24
    let overlap_axis0: Vec<f64> = (0..24)
        .map(|idx| 0.99 - 0.01 * (idx as f64))
        .collect();
    // edge_k = 4 * (3 - 1) * 4 = 32
    let overlap_k: Vec<f64> = (0..32)
        .map(|idx| 0.95 - 0.005 * (idx as f64))
        .collect();
    let boundaries = vec![SwitchingBoundaryMarkerIR {
        axis_index: 0,
        between_samples: (0, 2),
        max_delta_m: 1.42,
        antiparallel_triggered: false,
    }];
    let holonomy = vec![PlaquetteHolonomyWarningIR {
        axis0_index: 0,
        k_index: 1,
        kind: "nontrivial_permutation_holonomy".to_string(),
        detail: "2-cycle on modes (0, 1)".to_string(),
    }];
    let rev = writer
        .commit_tracking_overlay(&branch_ids, &overlap_axis0, &overlap_k, &boundaries, &holonomy)
        .expect("commit tracking");
    (zarr_root, rev.revision)
}

fn decode_fmvp_v2_f32(bytes: &[u8]) -> (String, u8, [u32; 3], Vec<f32>) {
    assert!(bytes.len() >= 48, "FMVP buffer too short: {}", bytes.len());
    assert_eq!(&bytes[0..4], b"FMVP");
    assert_eq!(bytes[4], 2, "expected FMVP version 2");
    assert_eq!(bytes[5], 2, "expected FMVP KIND_F32 (2)");
    let n_comp = bytes[6];
    let metadata_len = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    assert_eq!(metadata_len, 0);
    let value_count = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
    let gx = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    let gy = u32::from_le_bytes(bytes[20..24].try_into().unwrap());
    let gz = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let id_slice = &bytes[28..44];
    let id_end = id_slice.iter().position(|&b| b == 0).unwrap_or(16);
    let quantity_id = std::str::from_utf8(&id_slice[..id_end]).unwrap().to_string();
    assert_eq!(bytes.len(), 48 + value_count * 4);
    let values = bytes[48..]
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();
    (quantity_id, n_comp, [gx, gy, gz], values)
}

#[tokio::test]
async fn manifest_route_returns_thin_json_etag_304_and_preserves_provenance() {
    let tmp = TempDirGuard::new("pcube-manifest");
    let fp = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let (_zarr_root, rev) = create_fixture_cube(
        tmp.path(),
        "ds_yig_fmr_01",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(2),
            stride: None,
            store_equilibrium_m: true,
        },
        fp,
        true,
    );

    let app = router_for_cube_root(tmp.path().to_path_buf(), Some(fp.to_string()));

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_yig_fmr_01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let etag = resp
        .headers()
        .get(header::ETAG)
        .expect("ETag header")
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(etag, format!("\"parametric-cube:ds_yig_fmr_01:r{rev}\""));

    let body_bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    let raw_json: Value = serde_json::from_slice(&body_bytes).unwrap();
    // Thin JSON control plane must never embed dense spectral arrays or 3D fields.
    assert!(raw_json.get("freq_hz").is_none());
    assert!(raw_json.get("eigenmodes_dm").is_none());
    assert!(raw_json.get("equilibrium_m").is_none());

    let manifest: ParametricCubeManifestResponse = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(manifest.dataset_id, "ds_yig_fmr_01");
    assert_eq!(manifest.revision, rev);
    assert_eq!(manifest.etag, etag);
    assert_eq!(manifest.status, "partial");
    assert_eq!(manifest.case_count, 4);
    assert_eq!(manifest.k_count, 3);
    assert_eq!(manifest.mode_count, 4);
    assert_eq!(manifest.completed_cases, 3);
    assert_eq!(manifest.failed_cases, 1);
    assert_eq!(manifest.failed_case_indices, vec![3]);
    assert_eq!(manifest.topology_fingerprint.as_deref(), Some(fp));
    assert_eq!(manifest.axes.len(), 2);
    assert_eq!(manifest.switching_boundaries.len(), 1);
    assert_eq!(manifest.plaquette_holonomy.len(), 1);
    assert_eq!(
        manifest.tensor_url,
        "/v2/sessions/current/analysis/parametric-cubes/ds_yig_fmr_01/tensor.bin"
    );
    assert_eq!(
        manifest.mode_field_url,
        "/v2/sessions/current/analysis/parametric-cubes/ds_yig_fmr_01/mode-field"
    );
    // Requested execution preserves "auto" separately from resolved_execution.
    assert_eq!(
        manifest.cases[0]
            .requested_execution
            .as_ref()
            .and_then(|v| v.get("backend"))
            .and_then(Value::as_str),
        Some("auto")
    );
    assert_eq!(
        manifest.cases[0]
            .resolved_execution
            .as_ref()
            .and_then(|v| v.get("backend"))
            .and_then(Value::as_str),
        Some("fem_gpu")
    );
    assert_eq!(manifest.cases[3].failure_code.as_deref(), Some("TIMEOUT"));

    // Conditional If-None-Match (strong and weak W/"...") -> 304 Not Modified
    let weak_etag = format!("W/{etag}");
    for candidate in [etag.as_str(), weak_etag.as_str()] {
        let resp_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/analysis/parametric-cubes/ds_yig_fmr_01")
                    .header(header::IF_NONE_MATCH, candidate)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED, "candidate={candidate}");
        assert_eq!(
            resp_304.headers().get(header::ETAG).unwrap().to_str().unwrap(),
            etag
        );
        assert!(to_bytes(resp_304.into_body(), usize::MAX).await.unwrap().is_empty());
    }

    // Unknown dataset -> 404
    let resp_404 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_missing")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_404.status(), StatusCode::NOT_FOUND);

    // Path traversal dataset_id -> 400 Bad Request
    let resp_traversal = app
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/..%2Fsecret")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_traversal.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn tensor_bin_route_streams_exact_fmpc01_with_rank_scope_6_narrowing_and_304() {
    let tmp = TempDirGuard::new("pcube-tensor");
    let fp = "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let (zarr_root, _rev) = create_fixture_cube(
        tmp.path(),
        "ds_tensor_01",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(2),
            stride: None,
            store_equilibrium_m: true,
        },
        fp,
        true,
    );

    let app = router_for_cube_root(tmp.path().to_path_buf(), Some(fp.to_string()));
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_tensor_01/tensor.bin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/octet-stream"
    );
    let etag = resp
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    assert!(bytes.len() >= FMPC01_HEADER_BYTES);
    assert_eq!(&bytes[0..6], b"FMPC01");
    assert_eq!(u16::from_le_bytes(bytes[6..8].try_into().unwrap()), 1);
    let flags = u16::from_le_bytes(bytes[8..10].try_into().unwrap());
    assert_eq!(
        flags,
        FMPC01_FLAG_HAS_K_AXIS
            | FMPC01_FLAG_HAS_TRACKING
            | FMPC01_FLAG_HAS_SWITCHING_BOUNDARIES
            | FMPC01_FLAG_HAS_PLAQUETTE_HOLONOMY
            | FMPC01_FLAG_IS_PARTIAL
    );
    assert_eq!(&bytes[56..64], &[0u8; 8]);
    assert_eq!(
        u64::from_le_bytes(bytes[48..56].try_into().unwrap()),
        bytes.len() as u64
    );

    let decoded = decode_parametric_cube_fmpc01(&bytes).expect("FMPC01 must decode cleanly");
    assert_eq!(decoded.header.axis_count, 2);
    assert_eq!(decoded.header.case_count, 4);
    assert_eq!(decoded.header.k_count, 3);
    assert_eq!(decoded.header.mode_count, 4);
    assert_eq!(decoded.metadata.dataset_id, "ds_tensor_01");
    assert_eq!(decoded.metadata.topology_fingerprint.as_deref(), Some(fp));
    assert_eq!(decoded.metadata.switching_boundaries.len(), 1);
    assert_eq!(decoded.metadata.plaquette_holonomy.len(), 1);

    // Verify rank_scope = 6 (k_only) on k_vec (id=2) and k_path_s (id=3)
    let k_vec_col = decoded.column_by_semantic_id(2).expect("k_vec column");
    assert_eq!(k_vec_col.descriptor.dtype, Fmpc01Dtype::F64);
    assert_eq!(k_vec_col.descriptor.rank_scope, Fmpc01RankScope::KOnly);
    assert_eq!(k_vec_col.descriptor.components_per_entry, 3);
    assert_eq!(k_vec_col.descriptor.element_count, 3);

    let k_path_col = decoded.column_by_semantic_id(3).expect("k_path_s column");
    assert_eq!(k_path_col.descriptor.dtype, Fmpc01Dtype::F64);
    assert_eq!(k_path_col.descriptor.rank_scope, Fmpc01RankScope::KOnly);
    assert_eq!(k_path_col.descriptor.components_per_entry, 1);
    assert_eq!(k_path_col.descriptor.element_count, 3);

    // Verify f64 precision preserved on freq_hz and documented f64->f32 narrowing on eta_fmr & overlaps
    let snapshot = ParametricCubeWriter::load_snapshot(&zarr_root).unwrap();
    let freq_col = decoded.column_by_semantic_id(20).expect("freq_hz");
    assert_eq!(freq_col.descriptor.dtype, Fmpc01Dtype::F64);
    let Fmpc01ColumnData::F64(freq_vals) = &freq_col.data else {
        panic!("freq_hz must be F64");
    };
    assert_eq!(freq_vals[0].to_bits(), snapshot.freq_hz[0].to_bits());
    // Failed case 3 remains NaN
    let failed_slot = snapshot.flat_modal_index(3, 0, 0).unwrap();
    assert!(freq_vals[failed_slot].is_nan());

    let eta_col = decoded.column_by_semantic_id(22).expect("eta_fmr");
    assert_eq!(eta_col.descriptor.dtype, Fmpc01Dtype::F32);
    let Fmpc01ColumnData::F32(eta_vals) = &eta_col.data else {
        panic!("eta_fmr must be F32");
    };
    assert_eq!(eta_vals[0], snapshot.eta_fmr[0] as f32);

    let ov_axis0_col = decoded.column_by_semantic_id(31).expect("overlap_prev_axis0");
    assert_eq!(ov_axis0_col.descriptor.dtype, Fmpc01Dtype::F32);
    assert_eq!(ov_axis0_col.descriptor.rank_scope, Fmpc01RankScope::EdgeAxis0);
    assert_eq!(ov_axis0_col.descriptor.element_count, 24);

    let ov_k_col = decoded.column_by_semantic_id(32).expect("overlap_prev_k");
    assert_eq!(ov_k_col.descriptor.dtype, Fmpc01Dtype::F32);
    assert_eq!(ov_k_col.descriptor.rank_scope, Fmpc01RankScope::EdgeK);
    assert_eq!(ov_k_col.descriptor.element_count, 32);

    let mask_col = decoded.column_by_semantic_id(33).expect("field_retained_mask");
    assert_eq!(mask_col.descriptor.dtype, Fmpc01Dtype::U8);
    let Fmpc01ColumnData::U8(mask_vals) = &mask_col.data else {
        panic!("field_retained_mask must be U8");
    };
    assert_eq!(mask_vals[snapshot.flat_modal_index(0, 0, 0).unwrap()], 1);
    assert_eq!(mask_vals[snapshot.flat_modal_index(0, 0, 1).unwrap()], 1);
    assert_eq!(mask_vals[snapshot.flat_modal_index(0, 0, 2).unwrap()], 0);
    assert_eq!(mask_vals[snapshot.flat_modal_index(0, 0, 3).unwrap()], 0);

    // Conditional 304 Not Modified on tensor.bin (strong and weak W/"...")
    let weak_etag = format!("W/{etag}");
    for candidate in [etag.as_str(), weak_etag.as_str()] {
        let resp_304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/v2/sessions/current/analysis/parametric-cubes/ds_tensor_01/tensor.bin")
                    .header(header::IF_NONE_MATCH, candidate)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED, "candidate={candidate}");
    }
}

#[test]
fn fmpc01_decoder_fails_closed_on_all_spec_4_5_violations_and_handles_degenerate_bounds() {
    let tmp = TempDirGuard::new("pcube-fmpc-failclosed");
    let fp = "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    let (zarr_root, _) = create_fixture_cube(
        tmp.path(),
        "ds_fc_01",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        fp,
        false,
    );
    let snapshot = ParametricCubeWriter::load_snapshot(&zarr_root).unwrap();
    let valid = encode_parametric_cube_fmpc01(&snapshot).expect("encode FMPC01");
    assert!(decode_parametric_cube_fmpc01(&valid).is_ok());

    // 1. Wrong magic
    let mut bad_magic = valid.clone();
    bad_magic[5] = b'2';
    assert!(decode_parametric_cube_fmpc01(&bad_magic).is_err());

    // 2. Unsupported version
    let mut bad_ver = valid.clone();
    bad_ver[6..8].copy_from_slice(&2u16.to_le_bytes());
    assert!(decode_parametric_cube_fmpc01(&bad_ver).is_err());

    // 3. Unknown flag bits (bit 5)
    let mut bad_flags = valid.clone();
    let flags = u16::from_le_bytes(bad_flags[8..10].try_into().unwrap()) | 0x0020;
    bad_flags[8..10].copy_from_slice(&flags.to_le_bytes());
    assert!(decode_parametric_cube_fmpc01(&bad_flags).is_err());

    // 4. Non-zero reserved byte
    let mut bad_reserved = valid.clone();
    bad_reserved[60] = 1;
    assert!(decode_parametric_cube_fmpc01(&bad_reserved).is_err());

    // 5. Truncated buffer / trailing byte
    let truncated = &valid[..valid.len() - 1];
    assert!(decode_parametric_cube_fmpc01(truncated).is_err());
    let mut trailing = valid.clone();
    trailing.push(0);
    assert!(decode_parametric_cube_fmpc01(&trailing).is_err());

    // 6. Non-zero metadata padding byte (when metadata_padded_len > metadata_json_len)
    let meta_len = u32::from_le_bytes(valid[28..32].try_into().unwrap()) as usize;
    let meta_padded = u32::from_le_bytes(valid[32..36].try_into().unwrap()) as usize;
    if meta_padded > meta_len {
        let mut bad_meta_pad = valid.clone();
        bad_meta_pad[FMPC01_HEADER_BYTES + meta_len] = 0xFF;
        assert!(decode_parametric_cube_fmpc01(&bad_meta_pad).is_err());
    }

    // 7. Unknown rank_scope = 7
    let col_table_off = u32::from_le_bytes(valid[36..40].try_into().unwrap()) as usize;
    let mut bad_scope = valid.clone();
    bad_scope[col_table_off + 3] = 7;
    assert!(decode_parametric_cube_fmpc01(&bad_scope).is_err());

    // 8. Misaligned column byte_offset
    let mut bad_align = valid.clone();
    let orig_col1_off = u64::from_le_bytes(
        bad_align[col_table_off + 32 + 8..col_table_off + 32 + 16]
            .try_into()
            .unwrap(),
    );
    bad_align[col_table_off + 32 + 8..col_table_off + 32 + 16]
        .copy_from_slice(&(orig_col1_off + 4).to_le_bytes());
    assert!(decode_parametric_cube_fmpc01(&bad_align).is_err());

    // 9. Overlapping column byte ranges (point col 1 to offset 0)
    let mut bad_overlap = valid.clone();
    bad_overlap[col_table_off + 32 + 8..col_table_off + 32 + 16]
        .copy_from_slice(&0u64.to_le_bytes());
    assert!(decode_parametric_cube_fmpc01(&bad_overlap).is_err());

    // 10. Wrong element_count on column 0
    let mut bad_count = valid.clone();
    bad_count[col_table_off + 24..col_table_off + 32].copy_from_slice(&999u64.to_le_bytes());
    assert!(decode_parametric_cube_fmpc01(&bad_count).is_err());

    // 10b. Non-zero inter-column alignment padding byte (3 cases x 1 k x 1 mode -> eta_fmr is 12 B => 4 B padding before bls_intensity)
    let pad_root = tmp.path().join("ds_pad_01.zarr");
    let pad_spec = ParametricCubeInitSpec {
        dataset_id: "ds_pad_01".to_string(),
        sweep_node_id: "sweep_pad".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "B_ext_x".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "T".to_string(),
            components_per_entry: 1,
            values_si: vec![1000.0, 2000.0, 3000.0],
            shape: vec![3],
        }],
        case_count: 3,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 1,
        field_retention: ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "independent".to_string(),
        nominal_mesh: None,
        study_pipeline_snapshot: None,
    };
    let mut pad_writer = ParametricCubeWriter::initialize_study_zarr(&pad_root, &pad_spec).unwrap();
    for c in 0..3 {
        pad_writer
            .commit_case_result(c, sample_completed_case(c, 1, 1, 2))
            .unwrap();
    }
    let pad_snapshot = ParametricCubeWriter::load_snapshot(&pad_root).unwrap();
    let pad_valid = encode_parametric_cube_fmpc01(&pad_snapshot).unwrap();
    let pad_decoded = decode_parametric_cube_fmpc01(&pad_valid).unwrap();
    let eta_desc = &pad_decoded.column_by_semantic_id(22).unwrap().descriptor;
    assert_eq!(eta_desc.byte_length, 12); // 3 * 4 bytes -> 4 bytes 0x00 padding to next 8B offset
    let pad_byte_pos = (pad_decoded.header.data_offset + eta_desc.byte_offset + eta_desc.byte_length) as usize;
    assert_eq!(pad_valid[pad_byte_pos], 0);
    let mut bad_inter_pad = pad_valid.clone();
    bad_inter_pad[pad_byte_pos] = 0x5A;
    assert!(decode_parametric_cube_fmpc01(&bad_inter_pad).is_err());

    // 11. Degenerate K0-only + 1-case + 0-mode cube (edge_axis0 = 0, edge_k = 0, case_k_mode = 0)
    let degen_root = tmp.path().join("ds_degen_01.zarr");
    let degen_spec = ParametricCubeInitSpec {
        dataset_id: "ds_degen_01".to_string(),
        sweep_node_id: "sweep_degen".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "B_ext_x".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "T".to_string(),
            components_per_entry: 1,
            values_si: vec![1000.0],
            shape: vec![1],
        }],
        case_count: 1,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 0,
        field_retention: ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::SpectrumOnly,
            top_k: None,
            stride: None,
            store_equilibrium_m: false,
        },
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "independent".to_string(),
        nominal_mesh: None,
        study_pipeline_snapshot: None,
    };
    let mut degen_writer =
        ParametricCubeWriter::initialize_study_zarr(&degen_root, &degen_spec).unwrap();
    degen_writer
        .commit_case_result(0, sample_completed_case(0, 1, 0, 3))
        .unwrap();
    let degen_snapshot = ParametricCubeWriter::load_snapshot(&degen_root).unwrap();
    let degen_bytes = encode_parametric_cube_fmpc01(&degen_snapshot).unwrap();
    let degen_decoded = decode_parametric_cube_fmpc01(&degen_bytes).unwrap();
    assert_eq!(degen_decoded.header.case_count, 1);
    assert_eq!(degen_decoded.header.k_count, 1);
    assert_eq!(degen_decoded.header.mode_count, 0);
    assert_eq!(
        degen_decoded.column_by_semantic_id(31).unwrap().descriptor.element_count,
        0
    );
    assert_eq!(
        degen_decoded.column_by_semantic_id(32).unwrap().descriptor.element_count,
        0
    );
    assert_eq!(
        degen_decoded.column_by_semantic_id(20).unwrap().descriptor.element_count,
        0
    );
}

#[tokio::test]
async fn mode_field_route_serves_fmvp_views_equilibrium_and_exact_409_payloads() {
    let tmp = TempDirGuard::new("pcube-mode-field");
    let fp = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    let wrong_fp = "sha256:9999999999999999999999999999999999999999999999999999999999999999";

    create_fixture_cube(
        tmp.path(),
        "ds_top2",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(2),
            stride: None,
            store_equilibrium_m: true,
        },
        fp,
        false,
    );

    create_fixture_cube(
        tmp.path(),
        "ds_speconly",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::SpectrumOnly,
            top_k: None,
            stride: None,
            store_equilibrium_m: false,
        },
        fp,
        false,
    );

    let app = router_for_cube_root(tmp.path().to_path_buf(), Some(fp.to_string()));

    // 1. Retained eigenmode_dm across real / imag / abs / phase with phase_rad = pi/3
    let phase_rad = FRAC_PI_3;
    let cos_p = phase_rad.cos();
    let sin_p = phase_rad.sin();
    // For case=0, k=1, mode=1, node=0:
    // re_x = 1.0, im_x = 1.0 + 0.2 + 0.5 = 1.7
    let re_x = 1.0_f64;
    let im_x = 1.7_f64;
    let rot_re_x = (re_x * cos_p - im_x * sin_p) as f32;
    let rot_im_x = (re_x * sin_p + im_x * cos_p) as f32;
    let abs_x = re_x.hypot(im_x) as f32;
    let arg_x = (re_x * sin_p + im_x * cos_p).atan2(re_x * cos_p - im_x * sin_p) as f32;

    for (view, expected_x0) in [
        ("real", rot_re_x),
        ("imag", rot_im_x),
        ("abs", abs_x),
        ("phase", arg_x),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=1&mode_index=1&view={view}&phase_rad={phase_rad}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "view={view}");
        assert_eq!(
            resp.headers()
                .get("x-fullmag-mesh-topology-hash")
                .unwrap()
                .to_str()
                .unwrap(),
            fp
        );
        let bytes = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let (qid, n_comp, grid, values) = decode_fmvp_v2_f32(&bytes);
        assert_eq!(qid, "eigenmode_dm");
        assert_eq!(n_comp, 3);
        assert_eq!(grid, [5, 1, 1]);
        assert!(
            (values[0] - expected_x0).abs() < 1e-5,
            "view={view}: got {}, expected {expected_x0}",
            values[0]
        );
    }

    // 2. EquilibriumM (without k_index / mode_index)
    let eq_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=1&field_kind=equilibrium_m")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(eq_resp.status(), StatusCode::OK);
    let eq_bytes = to_bytes(eq_resp.into_body(), usize::MAX).await.unwrap();
    let (qid, n_comp, grid, eq_values) = decode_fmvp_v2_f32(&eq_bytes);
    assert_eq!(qid, "equilibrium_m");
    assert_eq!(n_comp, 3);
    assert_eq!(grid, [5, 1, 1]);
    assert!((eq_values[0] - 0.1_f64.cos() as f32).abs() < 1e-6);
    assert!((eq_values[1] - 0.1_f64.sin() as f32).abs() < 1e-6);

    // 3. 409 mode_field_omitted_by_retention under TopModes(2) for mode_index = 3
    let omitted_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=2&mode_index=3")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(omitted_resp.status(), StatusCode::CONFLICT);
    let omitted_bytes = to_bytes(omitted_resp.into_body(), usize::MAX).await.unwrap();
    let omitted: ModeFieldOmittedByRetentionError =
        serde_json::from_slice(&omitted_bytes).expect("exact §5.3 omitted JSON");
    assert_eq!(omitted.error_code, "mode_field_omitted_by_retention");
    assert_eq!(omitted.dataset_id, "ds_top2");
    assert_eq!(omitted.case_index, 0);
    assert_eq!(omitted.k_index, Some(2));
    assert_eq!(omitted.mode_index, Some(3));
    assert_eq!(omitted.retention_policy.policy, ModalFieldRetentionKind::TopModes);
    assert_eq!(omitted.retention_policy.top_k, Some(2));
    assert!(omitted.message.contains("ModalFieldRetentionPolicy"));

    // 4. 409 mode_field_omitted_by_retention under SpectrumOnly + store_equilibrium_m=false
    for uri in [
        "/v2/sessions/current/analysis/parametric-cubes/ds_speconly/mode-field?case_index=0&k_index=0&mode_index=0",
        "/v2/sessions/current/analysis/parametric-cubes/ds_speconly/mode-field?case_index=0&field_kind=equilibrium_m",
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT, "uri={uri}");
        let payload: ModeFieldOmittedByRetentionError =
            serde_json::from_slice(&to_bytes(resp.into_body(), usize::MAX).await.unwrap()).unwrap();
        assert_eq!(payload.error_code, "mode_field_omitted_by_retention");
        assert_eq!(
            payload.retention_policy.policy,
            ModalFieldRetentionKind::SpectrumOnly
        );
    }

    // 5. 409 stale_eigen_mode_mesh via query expected_topology_fingerprint mismatch
    let stale_query_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=0&mode_index=0&expected_topology_fingerprint={wrong_fp}"
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale_query_resp.status(), StatusCode::CONFLICT);
    let stale_payload: StaleEigenModeMeshError = serde_json::from_slice(
        &to_bytes(stale_query_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .expect("exact §5.3 stale mesh JSON");
    assert_eq!(stale_payload.error_code, "stale_eigen_mode_mesh");
    assert_eq!(stale_payload.dataset_id, "ds_top2");
    assert_eq!(stale_payload.expected_topology_fingerprint, fp);
    assert_eq!(stale_payload.active_viewport_topology_fingerprint, wrong_fp);
    assert!(stale_payload.message.contains("stale_eigen_mode_mesh"));

    // 6. 409 stale_eigen_mode_mesh via active viewport mesh mismatch on store
    let stale_app = router_for_cube_root(tmp.path().to_path_buf(), Some(wrong_fp.to_string()));
    let stale_active_resp = stale_app
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=0&mode_index=0")
                .header(header::IF_NONE_MATCH, "*")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale_active_resp.status(), StatusCode::CONFLICT);
    let stale_active: StaleEigenModeMeshError = serde_json::from_slice(
        &to_bytes(stale_active_resp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(stale_active.error_code, "stale_eigen_mode_mesh");
    assert_eq!(stale_active.expected_topology_fingerprint, fp);
    assert_eq!(stale_active.active_viewport_topology_fingerprint, wrong_fp);

    // 7. Missing k_index / mode_index for eigenmode_dm -> 400 Bad Request
    let missing_idx_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_idx_resp.status(), StatusCode::BAD_REQUEST);

    // 8. Out-of-range indices -> 404 Not Found
    for uri in [
        "/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=99&k_index=0&mode_index=0",
        "/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=99&mode_index=0",
        "/v2/sessions/current/analysis/parametric-cubes/ds_top2/mode-field?case_index=0&k_index=0&mode_index=99",
    ] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "uri={uri}");
    }
}

#[test]
fn cross_language_rust_fmpc01_vector_round_trips_deterministically() {
    let tmp = TempDirGuard::new("pcube-cross-lang");
    let zarr_root = tmp.path().join("ds_xlang_01.zarr");
    let spec = ParametricCubeInitSpec {
        dataset_id: "ds_xlang_01".to_string(),
        sweep_node_id: "sweep_xlang".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "B_ext_x".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "T".to_string(),
            components_per_entry: 1,
            values_si: vec![1000.0, 2000.0],
            shape: vec![2],
        }],
        case_count: 2,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0], [1.5e7, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0, 1.5e7],
        mode_count: 2,
        field_retention: ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(1),
            stride: None,
            store_equilibrium_m: true,
        },
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "continuation".to_string(),
        nominal_mesh: Some(NominalMeshIdentity {
            topology_fingerprint:
                "sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789"
                    .to_string(),
            node_count: 2,
            cell_count: 4,
            discretization: "fem".to_string(),
            grid_shape: None,
        }),
        study_pipeline_snapshot: None,
    };
    let mut writer = ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).unwrap();
    for c in 0..2 {
        writer
            .commit_case_result(c, sample_completed_case(c, 2, 2, 2))
            .unwrap();
    }
    writer
        .commit_tracking_overlay(
            &[10, 11, 10, 11, 10, 11, 10, 11],
            &[0.98, 0.91, 0.96, 0.89],
            &[0.95, 0.90, 0.94, 0.88],
            &[SwitchingBoundaryMarkerIR {
                axis_index: 0,
                between_samples: (0, 1),
                max_delta_m: 0.75,
                antiparallel_triggered: false,
            }],
            &[PlaquetteHolonomyWarningIR {
                axis0_index: 0,
                k_index: 0,
                kind: "nontrivial_permutation_holonomy".to_string(),
                detail: "swap(0,1)".to_string(),
            }],
        )
        .unwrap();

    let snapshot = ParametricCubeWriter::load_snapshot(&zarr_root).unwrap();
    let bytes = encode_parametric_cube_fmpc01(&snapshot).unwrap();
    let decoded = decode_parametric_cube_fmpc01(&bytes).unwrap();
    assert_eq!(decoded.metadata.dataset_id, "ds_xlang_01");
    assert_eq!(decoded.header.case_count, 2);
    assert_eq!(decoded.header.k_count, 2);
    assert_eq!(decoded.header.mode_count, 2);
    assert_eq!(decoded.header.column_count, 17);

    if let Ok(out_path) = std::env::var("FULLMAG_WRITE_FMPC01_FIXTURE_PATH") {
        std::fs::write(&out_path, &bytes).expect("write cross-language FMPC01 fixture");
    }
}

#[test]
fn fmpc01_decoder_rejects_duplicate_non_axis_and_unknown_semantic_ids() {
    let tmp = TempDirGuard::new("pcube-fmpc-semantics");
    let fp = "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    let (zarr_root, _) = create_fixture_cube(
        tmp.path(),
        "ds_sem_01",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        fp,
        false,
    );
    let snapshot = ParametricCubeWriter::load_snapshot(&zarr_root).unwrap();
    let valid = encode_parametric_cube_fmpc01(&snapshot).unwrap();

    // Helper to rebuild metadata JSON + update a column's semantic_id in BOTH metadata and descriptor table
    let patch_column_semantic_id = |base: &[u8], col_idx: usize, new_semantic_id: u16| -> Vec<u8> {
        let meta_len = u32::from_le_bytes(base[28..32].try_into().unwrap()) as usize;
        let col_table_off = u32::from_le_bytes(base[36..40].try_into().unwrap()) as usize;
        let data_off = u64::from_le_bytes(base[40..48].try_into().unwrap()) as usize;
        let mut meta: Value =
            serde_json::from_slice(&base[FMPC01_HEADER_BYTES..FMPC01_HEADER_BYTES + meta_len])
                .unwrap();
        meta["columns"][col_idx]["semantic_id"] = json!(new_semantic_id);
        let new_meta_bytes = serde_json::to_vec(&meta).unwrap();
        let new_meta_padded = new_meta_bytes.len().next_multiple_of(8);
        let new_col_table_off = FMPC01_HEADER_BYTES + new_meta_padded;
        let col_table_len = data_off - col_table_off;
        let new_data_off = new_col_table_off + col_table_len;
        let payload_tail = &base[data_off..];
        let new_total = new_data_off + payload_tail.len();

        let mut out = Vec::with_capacity(new_total);
        out.extend_from_slice(&base[..FMPC01_HEADER_BYTES]);
        out[28..32].copy_from_slice(&(new_meta_bytes.len() as u32).to_le_bytes());
        out[32..36].copy_from_slice(&(new_meta_padded as u32).to_le_bytes());
        out[36..40].copy_from_slice(&(new_col_table_off as u32).to_le_bytes());
        out[40..48].copy_from_slice(&(new_data_off as u64).to_le_bytes());
        out[48..56].copy_from_slice(&(new_total as u64).to_le_bytes());
        out.extend_from_slice(&new_meta_bytes);
        out.resize(new_col_table_off, 0u8);

        let mut col_table = base[col_table_off..data_off].to_vec();
        let desc_off = col_idx * 32;
        col_table[desc_off..desc_off + 2].copy_from_slice(&new_semantic_id.to_le_bytes());
        out.extend_from_slice(&col_table);
        out.extend_from_slice(payload_tail);
        out
    };

    let decoded = decode_parametric_cube_fmpc01(&valid).unwrap();
    // 1. Duplicate non-axis semantic_id: overwrite linewidth_hz (id=21, f64 case_k_mode) with freq_hz (id=20, f64 case_k_mode)
    let lw_idx = decoded
        .columns
        .iter()
        .position(|c| c.descriptor.semantic_id == 21)
        .expect("linewidth_hz column");
    let dup_payload = patch_column_semantic_id(&valid, lw_idx, 20);
    let dup_err = decode_parametric_cube_fmpc01(&dup_payload)
        .expect_err("duplicate non-axis semantic_id must fail closed");
    assert!(
        dup_err.to_ascii_lowercase().contains("duplicate"),
        "expected duplicate error, got: {dup_err}"
    );

    // 2. Unknown semantic_id (e.g. 999) not in canonical §4.4 registry must fail closed
    let unknown_payload = patch_column_semantic_id(&valid, lw_idx, 999);
    let unknown_err = decode_parametric_cube_fmpc01(&unknown_payload)
        .expect_err("unknown semantic_id must fail closed");
    assert!(
        unknown_err.to_ascii_lowercase().contains("unknown"),
        "expected unknown semantic_id error, got: {unknown_err}"
    );
}

#[tokio::test]
async fn mode_field_supports_3d_fdm_grid_bare_hex_parity_negative_zero_and_early_304() {
    let tmp = TempDirGuard::new("pcube-fdm-3d");
    let fp_hex = "4444444444444444444444444444444444444444444444444444444444444444";
    let fp_prefixed = format!("sha256:{fp_hex}");

    // 1. Create a 3D FDM cube (4 x 3 x 2 = 24 cells) with explicit `grid_shape: Some([4, 3, 2])`
    let zarr_fdm = tmp.path().join("ds_fdm_3d.zarr");
    let spec_fdm = ParametricCubeInitSpec {
        dataset_id: "ds_fdm_3d".to_string(),
        sweep_node_id: "sweep_fdm".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "B_ext_x".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "T".to_string(),
            components_per_entry: 1,
            values_si: vec![1000.0],
            shape: vec![1],
        }],
        case_count: 1,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 1,
        field_retention: ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "independent".to_string(),
        nominal_mesh: Some(NominalMeshIdentity {
            topology_fingerprint: fp_prefixed.clone(),
            node_count: 24,
            cell_count: 24,
            discretization: "fdm".to_string(),
            grid_shape: Some([4, 3, 2]),
        }),
        study_pipeline_snapshot: None,
    };
    let mut writer = ParametricCubeWriter::initialize_study_zarr(&zarr_fdm, &spec_fdm).unwrap();
    writer
        .commit_case_result(0, sample_completed_case(0, 1, 1, 24))
        .unwrap();

    // Also create a legacy FDM cube with `grid_shape: None`
    let zarr_fdm_legacy = tmp.path().join("ds_fdm_legacy.zarr");
    let mut spec_legacy = spec_fdm.clone();
    spec_legacy.dataset_id = "ds_fdm_legacy".to_string();
    spec_legacy.nominal_mesh.as_mut().unwrap().grid_shape = None;
    let mut legacy_writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_fdm_legacy, &spec_legacy).unwrap();
    legacy_writer
        .commit_case_result(0, sample_completed_case(0, 1, 1, 24))
        .unwrap();

    let app_fdm = router_for_cube_store(Arc::new(
        ParametricCubeStore::for_root(tmp.path().to_path_buf(), Some(fp_hex.to_string()))
            .with_active_fdm_grid_shape(Some([4, 3, 2])),
    ));

    // Bare hex (no "sha256:") in BOTH store active_fp and query expected_topology_fingerprint matches "sha256:<hex>"!
    let resp_plus_zero = app_fdm
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/v2/sessions/current/analysis/parametric-cubes/ds_fdm_3d/mode-field?case_index=0&k_index=0&mode_index=0&phase_rad=0.0&expected_topology_fingerprint={}",
                    fp_hex.to_ascii_uppercase()
                ))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_plus_zero.status(), StatusCode::OK);
    let etag_plus_zero = resp_plus_zero
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let body_plus_zero = to_bytes(resp_plus_zero.into_body(), usize::MAX).await.unwrap();
    let (qid, n_comp, grid, values) = decode_fmvp_v2_f32(&body_plus_zero);
    assert_eq!(qid, "eigenmode_dm");
    assert_eq!(n_comp, 3);
    assert_eq!(grid, [4, 3, 2], "FDM FMVP v2 header must preserve 3D [nx, ny, nz]");
    assert_eq!(values.len(), 24 * 3);

    // EquilibriumM on FDM also emits [4, 3, 2]!
    let resp_eq = app_fdm
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fdm_legacy/mode-field?case_index=0&field_kind=equilibrium_m")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_eq.status(), StatusCode::OK);
    let (_, _, eq_grid, eq_vals) =
        decode_fmvp_v2_f32(&to_bytes(resp_eq.into_body(), usize::MAX).await.unwrap());
    assert_eq!(eq_grid, [4, 3, 2]);
    assert_eq!(eq_vals.len(), 24 * 3);

    // `-0.0` normalizes to `+0.0` in ETag AND weak ETag W/"..." triggers early 304 BEFORE reading chunk bytes!
    let chunk_path = ParametricCubeWriter::mode_field_chunk_path(&zarr_fdm, 0, 0, 0);
    std::fs::write(&chunk_path, b"corrupt-truncated-bytes").unwrap();
    let weak_etag = format!("W/{etag_plus_zero}");
    let resp_neg_zero_304 = app_fdm
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fdm_3d/mode-field?case_index=0&k_index=0&mode_index=0&phase_rad=-0.0")
                .header(header::IF_NONE_MATCH, weak_etag.as_str())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        resp_neg_zero_304.status(),
        StatusCode::NOT_MODIFIED,
        "-0.0 must match +0.0 ETag (even with W/ prefix) and short-circuit 304 BEFORE reading chunk bytes"
    );
    assert_eq!(
        resp_neg_zero_304
            .headers()
            .get("x-fullmag-mesh-topology-hash")
            .unwrap()
            .to_str()
            .unwrap(),
        fp_prefixed
    );

    // Mismatched active FDM grid shape [6, 2, 2] vs manifest [4, 3, 2] -> 409 stale_eigen_mode_mesh!
    let app_wrong_fdm_grid = router_for_cube_store(Arc::new(
        ParametricCubeStore::for_root(tmp.path().to_path_buf(), Some(fp_prefixed.clone()))
            .with_active_fdm_grid_shape(Some([6, 2, 2])),
    ));
    let resp_grid_conflict = app_wrong_fdm_grid
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fdm_3d/mode-field?case_index=0&field_kind=equilibrium_m")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_grid_conflict.status(), StatusCode::CONFLICT);
    let stale_fdm: StaleEigenModeMeshError = serde_json::from_slice(
        &to_bytes(resp_grid_conflict.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(stale_fdm.error_code, "stale_eigen_mode_mesh");

    // Legacy FDM cube without manifest grid_shape AND without active FDM grid shape -> fail-closed 422!
    let app_no_grid = router_for_cube_store(Arc::new(ParametricCubeStore::for_root(
        tmp.path().to_path_buf(),
        Some(fp_prefixed.clone()),
    )));
    let resp_missing_grid = app_no_grid
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fdm_legacy/mode-field?case_index=0&field_kind=equilibrium_m")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_missing_grid.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // FEM cube with mismatched active FEM node_count -> fail-closed 409 stale_eigen_mode_mesh!
    create_fixture_cube(
        tmp.path(),
        "ds_fem_5nodes",
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        &fp_prefixed,
        false,
    );
    let app_wrong_fem_nodes = router_for_cube_store(Arc::new(
        ParametricCubeStore::for_root(tmp.path().to_path_buf(), Some(fp_prefixed.clone()))
            .with_active_fem_node_count(Some(9)),
    ));
    let resp_fem_conflict = app_wrong_fem_nodes
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fem_5nodes/mode-field?case_index=0&k_index=0&mode_index=0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_fem_conflict.status(), StatusCode::CONFLICT);
    let stale_fem: StaleEigenModeMeshError = serde_json::from_slice(
        &to_bytes(resp_fem_conflict.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(stale_fem.error_code, "stale_eigen_mode_mesh");

    // Multi-byte UTF-8 expected_topology_fingerprint ("éééé") must return clean 409 (never panic on byte slicing)
    let resp_utf8_fp = app_fdm
        .oneshot(
            Request::builder()
                .uri("/v2/sessions/current/analysis/parametric-cubes/ds_fdm_3d/mode-field?case_index=0&k_index=0&mode_index=0&expected_topology_fingerprint=%C3%A9%C3%A9%C3%A9%C3%A9")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp_utf8_fp.status(), StatusCode::CONFLICT);
    let stale_utf8: StaleEigenModeMeshError = serde_json::from_slice(
        &to_bytes(resp_utf8_fp.into_body(), usize::MAX).await.unwrap(),
    )
    .unwrap();
    assert_eq!(stale_utf8.error_code, "stale_eigen_mode_mesh");
    assert_eq!(stale_utf8.active_viewport_topology_fingerprint, "éééé");
}

