use std::fs;
use std::thread;
use std::time::{Duration, SystemTime};

use fullmag_application::parametric_cube_writer::{
    equilibrium_m_chunk_rel_path, mode_field_chunk_rel_path, CaseFailureRecord, CaseSlotStatus,
    CompletedCasePayload, CubeCompleteness, CubeWriteError, EquilibriumScalarsPayload,
    ModalPointScalarsPayload, ModeField3DPayload, NominalMeshIdentity, ParametricAxisInitSpec,
    ParametricCubeInitSpec, ParametricCubeWriter, FULLMAG_STUDY_MANIFEST_SCHEMA_V1,
    PARAMETRIC_CUBE_SCHEMA_V1,
};
use fullmag_ir::{
    ModalFieldRetentionKind, ModalFieldRetentionPolicy, PlaquetteHolonomyWarningIR,
    SwitchingBoundaryMarkerIR,
};
use serde_json::json;
use tempfile::tempdir;

fn make_nominal_mesh(node_count: usize) -> NominalMeshIdentity {
    NominalMeshIdentity {
        topology_fingerprint:
            "sha256:1111111111111111111111111111111111111111111111111111111111111111".to_string(),
        node_count,
        cell_count: node_count * 4,
        discretization: "fem".to_string(),
        grid_shape: None,
    }
}

fn make_init_spec(
    values_si: Vec<f64>,
    k_vectors: Vec<[f64; 3]>,
    k_path_s: Vec<f64>,
    mode_count: usize,
    field_retention: ModalFieldRetentionPolicy,
    node_count: usize,
) -> ParametricCubeInitSpec {
    let case_count = values_si.len();
    ParametricCubeInitSpec {
        dataset_id: "ds_yig_fmr_test".to_string(),
        sweep_node_id: "sweep_bias_field".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "B_ext_x".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "mT".to_string(),
            components_per_entry: 1,
            values_si,
            shape: vec![case_count],
        }],
        case_count,
        k_vectors_rad_per_m: k_vectors,
        k_path_s_rad_per_m: k_path_s,
        mode_count,
        field_retention,
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "pipelined_continuation".to_string(),
        nominal_mesh: Some(make_nominal_mesh(node_count)),
        study_pipeline_snapshot: Some(json!({
            "version": "study_pipeline.v3",
            "nodes": [{ "node_kind": "sweep", "id": "sweep_bias_field" }]
        })),
    }
}

fn make_completed_case(
    case_index: usize,
    k_count: usize,
    mode_count: usize,
    node_count: usize,
    requested_execution: serde_json::Value,
    resolved_execution: serde_json::Value,
) -> CompletedCasePayload {
    let base_freq = 2.0e9 + (case_index as f64) * 0.5e9;
    let mut modal_scalars = Vec::with_capacity(k_count);
    let mut mode_fields_3d = Vec::with_capacity(k_count * mode_count);

    for k_idx in 0..k_count {
        let mut modes = Vec::with_capacity(mode_count);
        for m_idx in 0..mode_count {
            modes.push(ModalPointScalarsPayload {
                freq_hz: base_freq + (k_idx as f64) * 1.0e8 + (m_idx as f64) * 2.5e8,
                linewidth_hz: 1.2e6 + (m_idx as f64) * 1.0e5,
                eta_fmr: 1.0 / ((m_idx + 1) as f64),
                bls_intensity: 0.8 / ((m_idx + 1) as f64),
                ipr: 0.05 * ((m_idx + 1) as f64),
                v_group_m_per_s: if k_count > 1 {
                    150.0 + (k_idx as f64) * 10.0
                } else {
                    0.0
                },
                ellipticity: 0.4 + 0.05 * (m_idx as f64),
            });

            let mut dm = Vec::with_capacity(node_count * 6);
            for node_idx in 0..node_count {
                let tag = (case_index * 100 + k_idx * 10 + m_idx) as f32;
                let n = node_idx as f32;
                dm.extend_from_slice(&[
                    tag + n + 0.1,
                    0.2,
                    tag + n + 0.3,
                    0.4,
                    tag + n + 0.5,
                    0.6,
                ]);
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
        .map(|node_idx| {
            let angle = (case_index as f64) * 0.1 + (node_idx as f64) * 0.01;
            [angle.cos(), angle.sin(), 0.0]
        })
        .collect();

    CompletedCasePayload {
        case_id: format!("case_{case_index:04}"),
        requested_execution,
        resolved_execution,
        equilibrium_scalars: EquilibriumScalarsPayload {
            m_avg: [0.95 - 0.02 * (case_index as f64), 0.05, 0.0],
            e_total_j: -1.0e-15 * (1.0 + case_index as f64),
            e_zeeman_j: -0.7e-15 * (1.0 + case_index as f64),
            e_demag_j: 0.2e-15,
            e_exchange_j: 0.1e-15,
            e_anisotropy_j: -0.6e-15,
            e_dmi_j: 0.0,
            max_torque_a_per_m: 1.5e-5,
        },
        equilibrium_m_nodes: Some(eq_nodes),
        modal_scalars,
        mode_fields_3d,
        shard_receipt_sha256: Some(format!("{case_index:064x}")),
    }
}

fn gpu_req() -> serde_json::Value {
    json!({
        "backend": "fem",
        "device": "gpu",
        "precision": "double",
        "mode": "strict"
    })
}

fn gpu_res() -> serde_json::Value {
    json!({
        "backend": "fem",
        "device": "gpu",
        "precision": "double",
        "mode": "strict",
        "gpu_uuid": "GPU-12345678-1234-1234-1234-123456789abc",
        "fallback_used": false
    })
}

fn file_mtime(path: &std::path::Path) -> SystemTime {
    fs::metadata(path)
        .unwrap_or_else(|e| panic!("metadata failed for {}: {e}", path.display()))
        .modified()
        .expect("mtime available")
}

#[test]
fn out_of_order_shard_arrival_and_single_case_retry_converge_to_complete_cube() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("yig_scan.zarr");
    let node_count = 4;
    let mode_count = 6;
    let spec = make_init_spec(
        vec![10_000.0, 20_000.0, 30_000.0, 40_000.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        mode_count,
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::TopModes,
            top_k: Some(2),
            stride: None,
            store_equilibrium_m: true,
        },
        node_count,
    );

    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init zarr");
    assert_eq!(writer.manifest().schema, FULLMAG_STUDY_MANIFEST_SCHEMA_V1);
    assert_eq!(writer.manifest().cube_schema, PARAMETRIC_CUBE_SCHEMA_V1);
    assert_eq!(writer.manifest().status, CubeCompleteness::InProgress);
    assert_eq!(writer.revision(), 0);
    assert_eq!(writer.pending_or_failed_case_indices(), vec![0, 1, 2, 3]);
    assert!(zarr_root.join("zarr.json").is_file());
    assert!(zarr_root.join("fullmag-study-manifest.v1.json").is_file());
    assert!(zarr_root
        .join("shared/nominal_mesh/mesh_identity.v1.json")
        .is_file());
    assert!(zarr_root.join("parametric_cube/zarr.json").is_file());

    // Sparse Zarr v3 initialization: zero eager empty per-case chunk files created on init
    assert!(!zarr_root
        .join("parametric_cube/spectrum/freq_hz/c")
        .exists());
    assert!(!zarr_root
        .join("parametric_cube/equilibrium_scalars/e_total_j/c")
        .exists());

    // Out-of-order shard arrival: case 2 arrives BEFORE case 0
    let rev1 = writer
        .commit_case_result(
            2,
            make_completed_case(2, 1, mode_count, node_count, gpu_req(), gpu_res()),
        )
        .expect("commit case 2");
    assert_eq!(rev1.revision, 1);
    assert_eq!(rev1.status, CubeCompleteness::Partial);
    assert_eq!(rev1.completed_cases, 1);
    assert_eq!(rev1.pending_cases, 3);
    assert_eq!(rev1.retained_mode_field_chunks, 2);

    // TopModes(2) wrote Zarr v3 5D keys 2.0.0.0.0 and 2.0.1.0.0, NOT 2.0.2.0.0..2.0.5.0.0
    assert_eq!(
        mode_field_chunk_rel_path(2, 0, 0),
        "fields/eigenmodes_dm/2.0.0.0.0"
    );
    assert!(zarr_root.join(mode_field_chunk_rel_path(2, 0, 0)).is_file());
    assert!(zarr_root.join(mode_field_chunk_rel_path(2, 0, 1)).is_file());
    assert!(!zarr_root.join(mode_field_chunk_rel_path(2, 0, 2)).exists());
    assert!(!zarr_root.join(mode_field_chunk_rel_path(2, 0, 5)).exists());
    assert!(zarr_root.join(equilibrium_m_chunk_rel_path(2)).is_file());

    // Verify Zarr v3 rank parity: shape.len() == key.split('.').count() for both 5D and 3D field arrays
    let eig_meta: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(zarr_root.join("fields/eigenmodes_dm/zarr.json"))
            .expect("read eigenmodes_dm zarr.json"),
    )
    .expect("parse eigenmodes_dm zarr.json");
    let eig_rank = eig_meta["shape"].as_array().expect("5D shape").len();
    let eig_key = mode_field_chunk_rel_path(2, 0, 0)
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    assert_eq!(eig_rank, 5);
    assert_eq!(eig_key.split('.').count(), eig_rank);

    let eq_meta: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(zarr_root.join("fields/equilibrium_m/zarr.json"))
            .expect("read equilibrium_m zarr.json"),
    )
    .expect("parse equilibrium_m zarr.json");
    let eq_rank = eq_meta["shape"].as_array().expect("3D shape").len();
    let eq_key = equilibrium_m_chunk_rel_path(2)
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    assert_eq!(eq_rank, 3);
    assert_eq!(eq_key.split('.').count(), eq_rank);

    // Commit case 0, mark case 1 failed (OOM), commit case 3
    writer
        .commit_case_result(
            0,
            make_completed_case(0, 1, mode_count, node_count, gpu_req(), gpu_res()),
        )
        .expect("commit case 0");
    let rev_fail = writer
        .mark_case_failed(1, CaseFailureRecord::oom("CUDA out of memory on worker-2"))
        .expect("mark case 1 failed");
    assert_eq!(rev_fail.status, CubeCompleteness::Partial);
    assert_eq!(rev_fail.failed_cases, 1);

    let rev_partial = writer
        .commit_case_result(
            3,
            make_completed_case(3, 1, mode_count, node_count, gpu_req(), gpu_res()),
        )
        .expect("commit case 3");
    assert_eq!(rev_partial.revision, 4);
    assert_eq!(rev_partial.status, CubeCompleteness::Partial);
    assert_eq!(rev_partial.completed_cases, 3);
    assert_eq!(rev_partial.failed_cases, 1);
    assert_eq!(rev_partial.pending_cases, 0);
    assert_eq!(rev_partial.retained_mode_field_chunks, 6);
    assert_eq!(writer.pending_or_failed_case_indices(), vec![1]);

    // Verify all 6 frequencies for case 2 are stored even though only 2 3D fields were retained,
    // and failed case 1 remains NaN / mask 0.
    let partial_snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load partial snap");
    assert_eq!(partial_snap.manifest.status, CubeCompleteness::Partial);
    assert_eq!(partial_snap.manifest.failed_case_indices, vec![1]);
    assert_eq!(partial_snap.manifest.cases[1].status, CaseSlotStatus::Failed);
    assert_eq!(
        partial_snap.manifest.cases[1]
            .failure
            .as_ref()
            .map(|f| f.code.as_str()),
        Some("OOM")
    );
    for m_idx in 0..mode_count {
        let idx2 = partial_snap.flat_modal_index(2, 0, m_idx).unwrap();
        let expected_f = 2.0e9 + 2.0 * 0.5e9 + (m_idx as f64) * 2.5e8;
        assert!((partial_snap.freq_hz[idx2] - expected_f).abs() < 1e-6);
        assert_eq!(
            partial_snap.field_retained_mask[idx2],
            if m_idx < 2 { 1 } else { 0 }
        );
        let idx1 = partial_snap.flat_modal_index(1, 0, m_idx).unwrap();
        assert!(partial_snap.freq_hz[idx1].is_nan());
        assert_eq!(partial_snap.field_retained_mask[idx1], 0);
        assert_eq!(partial_snap.branch_id[idx1], -1);
    }
    assert!(partial_snap.e_total_j[1].is_nan());

    // Capture mtimes & bytes of committed case 0, 2, 3 chunk files BEFORE retrying case 1
    let untouched_paths = vec![
        zarr_root.join(mode_field_chunk_rel_path(0, 0, 0)),
        zarr_root.join(mode_field_chunk_rel_path(0, 0, 1)),
        zarr_root.join(mode_field_chunk_rel_path(2, 0, 0)),
        zarr_root.join(mode_field_chunk_rel_path(2, 0, 1)),
        zarr_root.join(mode_field_chunk_rel_path(3, 0, 0)),
        zarr_root.join(mode_field_chunk_rel_path(3, 0, 1)),
        zarr_root.join(equilibrium_m_chunk_rel_path(0)),
        zarr_root.join(equilibrium_m_chunk_rel_path(2)),
        zarr_root.join(equilibrium_m_chunk_rel_path(3)),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/0/0/0"),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/2/0/0"),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/3/0/0"),
    ];
    let before_mtimes: Vec<SystemTime> = untouched_paths.iter().map(|p| file_mtime(p)).collect();
    let before_bytes: Vec<Vec<u8>> = untouched_paths
        .iter()
        .map(|p| fs::read(p).expect("read before"))
        .collect();

    thread::sleep(Duration::from_millis(25));

    // Re-open existing store from disk (simulating orchestrator restart before selective retry)
    let mut reopened = ParametricCubeWriter::open_existing(&zarr_root).expect("open existing");
    assert_eq!(reopened.revision(), 4);
    assert_eq!(reopened.manifest().status, CubeCompleteness::Partial);
    assert_eq!(reopened.pending_or_failed_case_indices(), vec![1]);

    // Selective retry of ONLY case 1
    let rev_complete = reopened
        .commit_case_result(
            1,
            make_completed_case(1, 1, mode_count, node_count, gpu_req(), gpu_res()),
        )
        .expect("retry commit case 1");
    assert_eq!(rev_complete.revision, 5);
    assert_eq!(rev_complete.status, CubeCompleteness::Complete);
    assert_eq!(rev_complete.completed_cases, 4);
    assert_eq!(rev_complete.failed_cases, 0);
    assert_eq!(rev_complete.pending_cases, 0);
    assert_eq!(rev_complete.retained_mode_field_chunks, 8);
    assert!(reopened.pending_or_failed_case_indices().is_empty());

    // Confirm case 0, 2, 3 files were NEVER rewritten (identical mtime AND identical bytes)
    for (idx, path) in untouched_paths.iter().enumerate() {
        assert_eq!(
            file_mtime(path),
            before_mtimes[idx],
            "retry of case 1 must not rewrite {}",
            path.display()
        );
        assert_eq!(
            fs::read(path).expect("read after"),
            before_bytes[idx],
            "retry of case 1 must not alter bytes of {}",
            path.display()
        );
    }

    // Confirm case 1 failure was cleared and its chunks & scalars exist
    assert!(zarr_root.join(mode_field_chunk_rel_path(1, 0, 0)).is_file());
    assert!(zarr_root.join(mode_field_chunk_rel_path(1, 0, 1)).is_file());
    assert!(!zarr_root.join(mode_field_chunk_rel_path(1, 0, 2)).exists());
    assert!(!zarr_root.join(".staging").exists());

    // Re-open again and verify 100% state reconstruction + chunk reader parity
    let reopened_final =
        ParametricCubeWriter::open_existing(&zarr_root).expect("open existing complete");
    assert_eq!(reopened_final.revision(), 5);
    assert_eq!(reopened_final.manifest().status, CubeCompleteness::Complete);
    assert!(reopened_final.manifest().cases[1].failure.is_none());
    assert_eq!(
        reopened_final.manifest().cases[1].status,
        CaseSlotStatus::Completed
    );

    let chunk_2_0_1 = ParametricCubeWriter::read_mode_field_chunk(&zarr_root, 2, 0, 1)
        .expect("read retained chunk")
        .expect("chunk 2.0.1.0.0 must exist");
    assert_eq!(chunk_2_0_1.len(), node_count * 6);
    assert!((chunk_2_0_1[0] - 201.1).abs() < 1e-5);

    let chunk_2_0_2 = ParametricCubeWriter::read_mode_field_chunk(&zarr_root, 2, 0, 2)
        .expect("read omitted chunk");
    assert!(chunk_2_0_2.is_none());

    let eq_1 = ParametricCubeWriter::read_equilibrium_m_chunk(&zarr_root, 1)
        .expect("read eq chunk")
        .expect("eq chunk 1 must exist");
    assert_eq!(eq_1.len(), node_count);
}

#[test]
fn stride_and_spectrum_only_retention_policies_gate_3d_fields_while_preserving_full_spectrum_and_equilibrium_m(
) {
    let dir = tempdir().expect("tempdir");
    let node_count = 3;
    let mode_count = 4;

    // Part A: Stride(3) over 6 cases (indices 0..=5), store_equilibrium_m = true.
    // Per ADR 0093 §4 & Note 0835, retains every stride-th outer case (0, 3) AND endpoints (0, 5),
    // omitting interior non-stride cases (1, 2, 4) while keeping full spectral scalars & equilibrium_m.
    let stride_root = dir.path().join("stride_study.zarr");
    let stride_spec = make_init_spec(
        vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0],
        vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0e6]],
        vec![0.0, 1.0e6],
        mode_count,
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::Stride,
            top_k: None,
            stride: Some(3),
            store_equilibrium_m: true,
        },
        node_count,
    );
    let mut stride_writer =
        ParametricCubeWriter::initialize_study_zarr(&stride_root, &stride_spec)
            .expect("init stride");
    for case_idx in 0..6 {
        stride_writer
            .commit_case_result(
                case_idx,
                make_completed_case(case_idx, 2, mode_count, node_count, gpu_req(), gpu_res()),
            )
            .expect("commit stride case");
    }
    let stride_snap = ParametricCubeWriter::load_snapshot(&stride_root).expect("load stride snap");
    assert_eq!(stride_snap.manifest.status, CubeCompleteness::Complete);
    for case_idx in 0..6 {
        let should_retain = case_idx == 0 || case_idx == 3 || case_idx == 5;
        assert!(
            stride_root
                .join(equilibrium_m_chunk_rel_path(case_idx))
                .is_file(),
            "equilibrium_m must be stored for case {case_idx}"
        );
        for k_idx in 0..2 {
            for m_idx in 0..mode_count {
                let path = stride_root.join(mode_field_chunk_rel_path(case_idx, k_idx, m_idx));
                assert_eq!(
                    path.is_file(),
                    should_retain,
                    "unexpected 3D chunk retention for ({case_idx}, {k_idx}, {m_idx})"
                );
                let flat = stride_snap.flat_modal_index(case_idx, k_idx, m_idx).unwrap();
                assert!(stride_snap.freq_hz[flat].is_finite());
                assert!(stride_snap.eta_fmr[flat].is_finite());
                assert!(stride_snap.bls_intensity[flat].is_finite());
                assert!(stride_snap.ipr[flat].is_finite());
                assert!(stride_snap.v_group_m_per_s[flat].is_finite());
                assert!(stride_snap.ellipticity[flat].is_finite());
                assert_eq!(
                    stride_snap.field_retained_mask[flat],
                    if should_retain { 1 } else { 0 }
                );
            }
        }
    }
    assert_eq!(stride_snap.manifest.retained_mode_field_chunks, 24);

    // Part B: SpectrumOnly with store_equilibrium_m = false writes ZERO 3D field chunks
    // and zero equilibrium_m chunks, leaves no .staging dir, and preserves full spectrum.
    let spec_only_root = dir.path().join("spectrum_only.zarr");
    let spec_only_spec = make_init_spec(
        vec![100.0, 200.0, 300.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        mode_count,
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::SpectrumOnly,
            top_k: None,
            stride: None,
            store_equilibrium_m: false,
        },
        node_count,
    );
    let mut spec_only_writer =
        ParametricCubeWriter::initialize_study_zarr(&spec_only_root, &spec_only_spec)
            .expect("init spectrum_only");
    for case_idx in 0..3 {
        let rev = spec_only_writer
            .commit_case_result(
                case_idx,
                make_completed_case(case_idx, 1, mode_count, node_count, gpu_req(), gpu_res()),
            )
            .expect("commit spectrum_only case");
        assert_eq!(rev.retained_mode_field_chunks, 0);
    }
    assert!(!spec_only_root.join(".staging").exists());
    for case_idx in 0..3 {
        assert!(!spec_only_root
            .join(equilibrium_m_chunk_rel_path(case_idx))
            .exists());
        for m_idx in 0..mode_count {
            assert!(!spec_only_root
                .join(mode_field_chunk_rel_path(case_idx, 0, m_idx))
                .exists());
        }
    }
    let spec_only_snap =
        ParametricCubeWriter::load_snapshot(&spec_only_root).expect("load spectrum_only snap");
    assert_eq!(spec_only_snap.manifest.retained_mode_field_chunks, 0);
    assert!(spec_only_snap.freq_hz.iter().all(|f| f.is_finite()));
    assert!(spec_only_snap.field_retained_mask.iter().all(|&m| m == 0));
    assert!(ParametricCubeWriter::read_equilibrium_m_chunk(&spec_only_root, 0)
        .expect("read eq none")
        .is_none());
}

#[test]
fn descending_hysteresis_axis_preserves_declared_order_without_sorting() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("hysteresis_loop.zarr");
    let mu0 = 4.0 * std::f64::consts::PI * 1.0e-7;
    let declared_values = vec![
        0.300 / mu0,
        0.100 / mu0,
        -0.100 / mu0,
        -0.300 / mu0,
        0.100 / mu0,
        0.300 / mu0,
    ];
    let spec = make_init_spec(
        declared_values.clone(),
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        2,
        ModalFieldRetentionPolicy::default(),
        2,
    );

    ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init hysteresis");
    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load hysteresis");
    assert_eq!(snap.axes.len(), 1);
    assert_eq!(snap.axes[0].spec.ordering, "declared");
    assert_eq!(snap.axes[0].values_si, declared_values);

    let axis_meta_raw =
        fs::read_to_string(zarr_root.join("parametric_cube/axes/axis_00_B_ext_x/zarr.json"))
            .expect("read axis zarr.json");
    let axis_meta: serde_json::Value =
        serde_json::from_str(&axis_meta_raw).expect("parse axis zarr.json");
    assert_eq!(axis_meta["attributes"]["ordering"], json!("declared"));
}

#[test]
fn gpu_to_cpu_provenance_violation_is_rejected_fail_closed() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("gpu_strict.zarr");
    let spec = make_init_spec(
        vec![10_000.0, 20_000.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        3,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init gpu strict");

    // 1. Requested GPU, resolved CPU -> fail-closed ExecutionLaneViolation
    let bad_cpu_payload = make_completed_case(
        0,
        1,
        3,
        2,
        json!({ "backend": "fem", "device": "gpu", "mode": "strict" }),
        json!({ "backend": "fem", "device": "cpu", "mode": "strict", "fallback_used": true }),
    );
    let err = writer
        .commit_case_result(0, bad_cpu_payload)
        .expect_err("must reject GPU->CPU fallback");
    assert!(
        matches!(err, CubeWriteError::ExecutionLaneViolation { case_index: 0, .. }),
        "expected ExecutionLaneViolation, got {err:?}"
    );
    assert_eq!(writer.revision(), 0);
    assert_eq!(writer.manifest().status, CubeCompleteness::InProgress);
    assert!(!zarr_root.join(mode_field_chunk_rel_path(0, 0, 0)).exists());
    assert!(!zarr_root.join(equilibrium_m_chunk_rel_path(0)).exists());

    // 2. Requested GPU, resolved GPU but fallback_used=true -> fail-closed ExecutionLaneViolation
    let bad_fallback_flag = make_completed_case(
        0,
        1,
        3,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({ "backend": "fem", "device": "gpu", "fallback_used": true }),
    );
    let err2 = writer
        .commit_case_result(0, bad_fallback_flag)
        .expect_err("must reject fallback_used=true on forced GPU");
    assert!(matches!(
        err2,
        CubeWriteError::ExecutionLaneViolation { case_index: 0, .. }
    ));
    assert_eq!(writer.revision(), 0);

    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load untouched snap");
    assert_eq!(snap.manifest.revision, 0);
    assert_eq!(snap.manifest.completed_cases, 0);
    assert!(snap.e_total_j[0].is_nan());
    assert!(snap.freq_hz[0].is_nan());
}

#[test]
fn pools_nested_provenance_and_fallback_occurred_and_cpu_missing_device_fail_closed() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("pools_prov.zarr");
    let spec = make_init_spec(
        vec![10_000.0, 20_000.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        2,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init pools prov");

    // 1. Nested pools.rs payload with resolved_fallback.occurred == true -> rejected
    let bad_effective_fb = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({
            "requested_device": "gpu",
            "effective_execution": {
                "backend": "fem",
                "effective_device": "gpu",
                "resolved_fallback": { "occurred": true, "reason": "cuda_init_failed" }
            },
            "command_resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "gpu_uuid": "GPU-1111"
            }
        }),
    );
    assert!(matches!(
        writer.commit_case_result(0, bad_effective_fb),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));

    // 2. Nested pools.rs payload where command_resolved_execution has fallback.occurred == true -> rejected
    let bad_cmd_fb = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({
            "requested_device": "gpu",
            "effective_execution": { "backend": "fem", "device": "gpu" },
            "command_resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "fallback": { "occurred": true }
            }
        }),
    );
    assert!(matches!(
        writer.commit_case_result(0, bad_cmd_fb),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));

    // 3. Nested pools.rs payload where effective_execution=gpu but command_resolved_execution=cpu -> rejected
    let mismatch_dev = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({
            "requested_device": "gpu",
            "effective_execution": { "backend": "fem", "device": "gpu" },
            "command_resolved_execution": { "backend": "fem", "device": "cpu" }
        }),
    );
    assert!(matches!(
        writer.commit_case_result(0, mismatch_dev),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));

    // 4. Nested pools.rs payload with backend mismatch between effective_execution and command_resolved_execution -> rejected
    let mismatch_backend = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "auto", "device": "auto" }),
        json!({
            "effective_execution": { "backend": "fem", "device": "gpu" },
            "command_resolved_execution": { "backend": "fdm", "device": "gpu" }
        }),
    );
    assert!(matches!(
        writer.commit_case_result(0, mismatch_backend),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));

    // 5. Empty gpu_uuid in command_resolved_execution -> rejected
    let empty_uuid = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({
            "requested_device": "gpu",
            "effective_execution": { "backend": "fem", "device": "gpu" },
            "command_resolved_execution": { "backend": "fem", "device": "gpu", "gpu_uuid": "   " }
        }),
    );
    assert!(matches!(
        writer.commit_case_result(0, empty_uuid),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));

    // 6. Explicit CPU request with missing resolved device -> rejected fail-closed
    let cpu_missing_dev = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "cpu" }),
        json!({ "backend": "fem" }),
    );
    assert!(matches!(
        writer.commit_case_result(0, cpu_missing_dev),
        Err(CubeWriteError::ExecutionLaneViolation { case_index: 0, .. })
    ));
    assert_eq!(writer.revision(), 0);

    // 7. Valid nested pools.rs GPU payload succeeds
    let valid_nested = make_completed_case(
        0,
        1,
        2,
        2,
        json!({ "backend": "fem", "device": "gpu" }),
        json!({
            "requested_device": "gpu",
            "effective_execution": {
                "backend": "fem",
                "effective_device": "gpu",
                "resolved_fallback": { "occurred": false }
            },
            "command_resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "fallback_used": false,
                "gpu_uuid": "GPU-abcdef01-2345-6789-abcd-ef0123456789"
            }
        }),
    );
    let rev = writer
        .commit_case_result(0, valid_nested)
        .expect("valid nested pools.rs provenance must succeed");
    assert_eq!(rev.revision, 1);
}

#[test]
fn tracking_overlay_commits_branch_ids_switching_boundaries_and_holonomy_atomically() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("tracked_2d.zarr");
    let case_count = 3;
    let k_count = 2;
    let mode_count = 2;
    let spec = make_init_spec(
        vec![50_000.0, 25_000.0, -25_000.0],
        vec![[0.0, 0.0, 0.0], [0.0, 0.0, 5.0e6]],
        vec![0.0, 5.0e6],
        mode_count,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init 2d");
    for c in 0..case_count {
        writer
            .commit_case_result(
                c,
                make_completed_case(c, k_count, mode_count, 2, gpu_req(), gpu_res()),
            )
            .expect("commit 2d case");
    }

    let branch_ids = vec![0, 1, 0, 1, 0, 1, 1, 0, 2, 3, 2, 3];
    // overlap_prev_axis0: [3-1, 2, 2] = 8 elements (NaN allowed for severed switching edge)
    let overlap_prev_axis0 = vec![0.98, 0.96, 0.95, 0.94, f64::NAN, f64::NAN, f64::NAN, f64::NAN];
    let overlap_prev_k = vec![0.99, 0.97, 0.92, 0.91, 0.96, 0.95];
    let switching_boundaries = vec![SwitchingBoundaryMarkerIR {
        axis_index: 0,
        between_samples: (1, 2),
        max_delta_m: 1.98,
        antiparallel_triggered: true,
    }];
    let holonomy_warnings = vec![PlaquetteHolonomyWarningIR {
        axis0_index: 0,
        k_index: 0,
        kind: "nontrivial_permutation".to_string(),
        detail: "modes (0, 1) transposed around plaquette (0, 0)".to_string(),
    }];

    // Reject branch_id < -1, infinite overlaps, and out-of-bounds plaquette indices
    assert!(matches!(
        writer.commit_tracking_overlay(
            &[-2, 1, 0, 1, 0, 1, 1, 0, 2, 3, 2, 3],
            &overlap_prev_axis0,
            &overlap_prev_k,
            &[],
            &[]
        ),
        Err(CubeWriteError::InvalidPayload(_))
    ));
    assert!(matches!(
        writer.commit_tracking_overlay(
            &branch_ids,
            &[f64::INFINITY, 0.96, 0.95, 0.94, 0.0, 0.0, 0.0, 0.0],
            &overlap_prev_k,
            &[],
            &[]
        ),
        Err(CubeWriteError::InvalidPayload(_))
    ));
    assert!(matches!(
        writer.commit_tracking_overlay(
            &branch_ids,
            &overlap_prev_axis0,
            &overlap_prev_k,
            &[],
            &[PlaquetteHolonomyWarningIR {
                axis0_index: 2, // axis0_index + 1 == 3 >= axis0_len(3) -> invalid plaquette
                k_index: 0,
                kind: "bad".to_string(),
                detail: "out of bounds".to_string(),
            }]
        ),
        Err(CubeWriteError::InvalidPayload(_))
    ));
    assert!(matches!(
        writer.commit_tracking_overlay(
            &branch_ids,
            &overlap_prev_axis0,
            &overlap_prev_k,
            &[],
            &[PlaquetteHolonomyWarningIR {
                axis0_index: 0,
                k_index: 1, // k_index + 1 == 2 >= k_count(2) -> invalid plaquette
                kind: "bad".to_string(),
                detail: "out of bounds".to_string(),
            }]
        ),
        Err(CubeWriteError::InvalidPayload(_))
    ));

    let rev = writer
        .commit_tracking_overlay(
            &branch_ids,
            &overlap_prev_axis0,
            &overlap_prev_k,
            &switching_boundaries,
            &holonomy_warnings,
        )
        .expect("commit tracking overlay");
    assert_eq!(rev.revision, 4);
    assert_eq!(rev.status, CubeCompleteness::Complete);
    assert!(!zarr_root.join(".staging").exists());

    // Wrong length must fail closed without bumping revision
    let bad_err = writer
        .commit_tracking_overlay(&[0, 1], &overlap_prev_axis0, &overlap_prev_k, &[], &[])
        .expect_err("wrong branch_id length must fail");
    assert!(matches!(bad_err, CubeWriteError::InvalidPayload(_)));
    assert_eq!(writer.revision(), 4);

    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load tracked snap");
    assert!(snap.manifest.has_tracking);
    assert_eq!(snap.manifest.switching_boundary_count, 1);
    assert_eq!(snap.manifest.plaquette_holonomy_warning_count, 1);
    assert_eq!(snap.branch_id, branch_ids);
    assert_eq!(snap.overlap_prev_axis0[0], 0.98);
    assert!(snap.overlap_prev_axis0[4].is_nan());
    assert_eq!(snap.overlap_prev_k, overlap_prev_k);
    assert_eq!(snap.switching_boundaries, switching_boundaries);
    assert_eq!(snap.plaquette_holonomy, holonomy_warnings);

    // Verify flat_edge_axis0_index & flat_edge_k_index indexing helpers
    let e0_k1_m1 = snap.flat_edge_axis0_index(0, 0, 1, 1).unwrap();
    assert!((snap.overlap_prev_axis0[e0_k1_m1] - 0.94).abs() < 1e-12);
    assert!(snap.flat_edge_axis0_index(2, 0, 0, 0).is_none());
    let c2_k0_m1 = snap.flat_edge_k_index(2, 0, 1).unwrap();
    assert!((snap.overlap_prev_k[c2_k0_m1] - 0.95).abs() < 1e-12);
    assert!(snap.flat_edge_k_index(0, 1, 0).is_none());
}

#[test]
fn all_failed_cases_transition_to_failed_and_auto_device_is_preserved_in_provenance() {
    let dir = tempdir().expect("tempdir");

    let failed_root = dir.path().join("all_failed.zarr");
    let spec = make_init_spec(
        vec![1.0, 2.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        1,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&failed_root, &spec).expect("init failed");
    let r1 = writer
        .mark_case_failed(0, CaseFailureRecord::timeout("walltime exceeded"))
        .expect("fail 0");
    assert_eq!(r1.status, CubeCompleteness::InProgress);
    let r2 = writer
        .mark_case_failed(1, CaseFailureRecord::lane_violation("no GPU available"))
        .expect("fail 1");
    assert_eq!(r2.status, CubeCompleteness::Failed);
    assert_eq!(r2.failed_cases, 2);
    assert_eq!(r2.completed_cases, 0);

    let reinit_err = ParametricCubeWriter::initialize_study_zarr(&failed_root, &spec)
        .expect_err("must not silently overwrite existing zarr store");
    assert!(matches!(reinit_err, CubeWriteError::InvalidSpecification(_)));

    let auto_root = dir.path().join("auto_prov.zarr");
    let mut auto_writer =
        ParametricCubeWriter::initialize_study_zarr(&auto_root, &spec).expect("init auto");
    auto_writer
        .commit_case_result(
            0,
            make_completed_case(
                0,
                1,
                1,
                2,
                json!({ "backend": "auto", "device": "auto" }),
                json!({ "backend": "fdm", "device": "cpu" }),
            ),
        )
        .expect("commit auto->cpu");
    let snap = ParametricCubeWriter::load_snapshot(&auto_root).expect("load auto snap");
    assert_eq!(
        snap.manifest.cases[0].requested_execution,
        Some(json!({ "backend": "auto", "device": "auto" }))
    );
    assert_eq!(
        snap.manifest.cases[0].resolved_execution,
        Some(json!({ "backend": "fdm", "device": "cpu" }))
    );
}

#[test]
fn axis_name_path_traversal_rejected_and_128_char_axis_name_roundtrips() {
    let dir = tempdir().expect("tempdir");

    for bad_name in ["../x", "a/b", "a\\b", "", "bad name", &"a".repeat(129)] {
        let mut spec = make_init_spec(
            vec![1.0, 2.0],
            vec![[0.0, 0.0, 0.0]],
            vec![0.0],
            1,
            ModalFieldRetentionPolicy::default(),
            2,
        );
        spec.axes[0].name = bad_name.to_string();
        let root = dir.path().join("bad_axis.zarr");
        assert!(
            matches!(
                ParametricCubeWriter::initialize_study_zarr(&root, &spec),
                Err(CubeWriteError::InvalidSpecification(_))
            ),
            "axis name '{bad_name}' must be rejected"
        );
    }

    // 128-char axis name must initialize, commit, reopen via open_existing, and load_snapshot cleanly
    let long_name = "B".repeat(128);
    let mut long_spec = make_init_spec(
        vec![10.0, 20.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        1,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    long_spec.axes[0].name = long_name.clone();
    let long_root = dir.path().join("long_axis_128.zarr");
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&long_root, &long_spec).expect("init 128");
    writer
        .commit_case_result(0, make_completed_case(0, 1, 1, 2, gpu_req(), gpu_res()))
        .expect("commit 0");

    let reopened = ParametricCubeWriter::open_existing(&long_root).expect("reopen 128-char axis");
    assert_eq!(reopened.manifest().axes[0].name, long_name);
    assert_eq!(
        reopened.manifest().axes[0].array_name,
        format!("axis_00_{long_name}")
    );
    let snap = ParametricCubeWriter::load_snapshot(&long_root).expect("load 128-char axis");
    assert_eq!(snap.axes[0].values_si, vec![10.0, 20.0]);
}

#[test]
fn modal_scalars_reject_nan_inf_and_dangling_mode_fields_3d() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path().join("modal_validation.zarr");
    let spec = make_init_spec(
        vec![10.0, 20.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        4,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer = ParametricCubeWriter::initialize_study_zarr(&root, &spec).expect("init");

    // 1. NaN in modal_scalars -> rejected
    let mut nan_case = make_completed_case(0, 1, 4, 2, gpu_req(), gpu_res());
    nan_case.modal_scalars[0][1].v_group_m_per_s = f64::NAN;
    assert!(matches!(
        writer.commit_case_result(0, nan_case),
        Err(CubeWriteError::InvalidPayload(_))
    ));

    // 2. +Inf in modal_scalars -> rejected
    let mut inf_case = make_completed_case(0, 1, 4, 2, gpu_req(), gpu_res());
    inf_case.modal_scalars[0][0].freq_hz = f64::INFINITY;
    assert!(matches!(
        writer.commit_case_result(0, inf_case),
        Err(CubeWriteError::InvalidPayload(_))
    ));

    // 3. mode_fields_3d referencing mode_index >= modal_scalars[k].len() -> rejected
    let mut dangling_field_case = make_completed_case(0, 1, 4, 2, gpu_req(), gpu_res());
    dangling_field_case.modal_scalars[0].truncate(2); // only modes 0, 1 have scalars
    // mode_fields_3d still has modes 0, 1, 2, 3!
    assert!(matches!(
        writer.commit_case_result(0, dangling_field_case),
        Err(CubeWriteError::InvalidPayload(_))
    ));

    assert_eq!(writer.revision(), 0);
}

#[test]
fn all_retention_overwrite_fewer_modes_and_full_tracking_invalidation() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path().join("full_invalidation.zarr");
    let case_count = 4;
    let k_count = 2;
    let mode_count = 3;
    let spec = make_init_spec(
        vec![40.0, 30.0, 20.0, 10.0],
        vec![[0.0, 0.0, 0.0], [0.0, 0.0, 1.0e6]],
        vec![0.0, 1.0e6],
        mode_count,
        ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::All,
            top_k: None,
            stride: None,
            store_equilibrium_m: true,
        },
        2,
    );
    let mut writer = ParametricCubeWriter::initialize_study_zarr(&root, &spec).expect("init");
    for c in 0..case_count {
        writer
            .commit_case_result(
                c,
                make_completed_case(c, k_count, mode_count, 2, gpu_req(), gpu_res()),
            )
            .expect("commit case");
    }
    // ModalFieldRetentionKind::All retains all 4 * 2 * 3 = 24 chunks
    assert_eq!(writer.manifest().retained_mode_field_chunks, 24);
    assert!(root.join(mode_field_chunk_rel_path(0, 1, 2)).is_file());

    // Commit full tracking overlay
    let branch_ids = vec![0, 1, 2].repeat(case_count * k_count);
    let overlap_axis0 = vec![0.95; (case_count - 1) * k_count * mode_count];
    let overlap_k = vec![0.97; case_count * (k_count - 1) * mode_count];
    let boundaries = vec![
        SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (0, 1),
            max_delta_m: 1.5,
            antiparallel_triggered: false,
        },
        SwitchingBoundaryMarkerIR {
            axis_index: 0,
            between_samples: (2, 3),
            max_delta_m: 1.8,
            antiparallel_triggered: true,
        },
    ];
    let holonomy = vec![
        PlaquetteHolonomyWarningIR {
            axis0_index: 0, // spans cases 0..=1
            k_index: 0,
            kind: "nontrivial_permutation".to_string(),
            detail: "plaquette (0,0)".to_string(),
        },
        PlaquetteHolonomyWarningIR {
            axis0_index: 2, // spans cases 2..=3
            k_index: 0,
            kind: "nontrivial_permutation".to_string(),
            detail: "plaquette (2,0)".to_string(),
        },
    ];
    writer
        .commit_tracking_overlay(&branch_ids, &overlap_axis0, &overlap_k, &boundaries, &holonomy)
        .expect("commit tracking");
    assert!(writer.manifest().has_tracking);

    // 1. Overwrite Completed case 0 with fewer modes (2 instead of 3):
    //    - stale 3D chunks 0.0.2.0.0 and 0.1.2.0.0 must be deleted
    //    - tracking touching case 0 must be fully invalidated while edges (1->2) & (2->3) remain intact
    let mut fewer_modes = make_completed_case(0, k_count, 2, 2, gpu_req(), gpu_res());
    fewer_modes.case_id = "case_0000_rerun".to_string();
    writer
        .commit_case_result(0, fewer_modes)
        .expect("overwrite case 0 with 2 modes");

    assert!(!root.join(mode_field_chunk_rel_path(0, 0, 2)).exists());
    assert!(!root.join(mode_field_chunk_rel_path(0, 1, 2)).exists());
    assert!(root.join(mode_field_chunk_rel_path(0, 0, 1)).is_file());
    assert!(!writer.manifest().has_tracking);
    assert_eq!(writer.manifest().switching_boundary_count, 1);
    assert_eq!(writer.manifest().plaquette_holonomy_warning_count, 1);

    let snap_after_overwrite = ParametricCubeWriter::load_snapshot(&root).expect("load snap 1");
    assert!(snap_after_overwrite.freq_hz[snap_after_overwrite.flat_modal_index(0, 0, 2).unwrap()].is_nan());
    assert_eq!(
        snap_after_overwrite.field_retained_mask[snap_after_overwrite.flat_modal_index(0, 0, 2).unwrap()],
        0
    );
    assert!(ParametricCubeWriter::read_mode_field_chunk(&root, 0, 0, 2)
        .expect("read removed mode")
        .is_none());
    // Case 0 branch_ids reset to -1, case 1..3 preserved
    assert_eq!(
        snap_after_overwrite.branch_id[snap_after_overwrite.flat_modal_index(0, 0, 0).unwrap()],
        -1
    );
    assert_eq!(
        snap_after_overwrite.branch_id[snap_after_overwrite.flat_modal_index(2, 0, 1).unwrap()],
        1
    );
    // Incident axis0 edge (0->1) is NaN, non-incident (1->2) and (2->3) preserved
    assert!(
        snap_after_overwrite.overlap_prev_axis0
            [snap_after_overwrite.flat_edge_axis0_index(0, 0, 0, 0).unwrap()]
        .is_nan()
    );
    assert!(
        (snap_after_overwrite.overlap_prev_axis0
            [snap_after_overwrite.flat_edge_axis0_index(1, 0, 0, 0).unwrap()]
            - 0.95)
            .abs()
            < 1e-12
    );
    // Case 0 overlap_prev_k is NaN, case 2 preserved
    assert!(
        snap_after_overwrite.overlap_prev_k[snap_after_overwrite.flat_edge_k_index(0, 0, 0).unwrap()]
            .is_nan()
    );
    assert!(
        (snap_after_overwrite.overlap_prev_k[snap_after_overwrite.flat_edge_k_index(2, 0, 0).unwrap()]
            - 0.97)
            .abs()
            < 1e-12
    );
    assert_eq!(snap_after_overwrite.switching_boundaries.len(), 1);
    assert_eq!(snap_after_overwrite.switching_boundaries[0].between_samples, (2, 3));
    assert_eq!(snap_after_overwrite.plaquette_holonomy.len(), 1);
    assert_eq!(snap_after_overwrite.plaquette_holonomy[0].axis0_index, 2);

    // 2. Now mark case 2 failed (even while has_tracking is already false!):
    //    - case 2 branch_id, overlap_prev_k, BOTH incident edges (1->2) and (2->3),
    //      boundary (2,3), and plaquette (2,0) must ALL be invalidated, while case 1 & 3 branch_ids survive!
    writer
        .mark_case_failed(2, CaseFailureRecord::timeout("post-tracking failure"))
        .expect("mark case 2 failed");
    let snap_after_fail = ParametricCubeWriter::load_snapshot(&root).expect("load snap 2");
    assert!(!snap_after_fail.manifest.has_tracking);
    assert_eq!(snap_after_fail.manifest.switching_boundary_count, 0);
    assert_eq!(snap_after_fail.manifest.plaquette_holonomy_warning_count, 0);
    assert!(snap_after_fail.switching_boundaries.is_empty());
    assert!(snap_after_fail.plaquette_holonomy.is_empty());
    assert_eq!(
        snap_after_fail.branch_id[snap_after_fail.flat_modal_index(2, 0, 0).unwrap()],
        -1
    );
    assert_eq!(
        snap_after_fail.branch_id[snap_after_fail.flat_modal_index(3, 0, 2).unwrap()],
        2
    );
    assert!(
        snap_after_fail.overlap_prev_axis0
            [snap_after_fail.flat_edge_axis0_index(1, 0, 0, 0).unwrap()]
        .is_nan()
    );
    assert!(
        snap_after_fail.overlap_prev_axis0
            [snap_after_fail.flat_edge_axis0_index(2, 0, 0, 0).unwrap()]
        .is_nan()
    );
    assert!(
        snap_after_fail.overlap_prev_k[snap_after_fail.flat_edge_k_index(2, 0, 0).unwrap()]
            .is_nan()
    );
    assert!(
        (snap_after_fail.overlap_prev_k[snap_after_fail.flat_edge_k_index(3, 0, 0).unwrap()] - 0.97)
            .abs()
            < 1e-12
    );
}

#[test]
fn crash_recovery_stale_cube_zarr_json_and_pending_slot_torn_read_isolation() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path().join("crash_recovery.zarr");
    let spec = make_init_spec(
        vec![10.0, 20.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        2,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer = ParametricCubeWriter::initialize_study_zarr(&root, &spec).expect("init");
    writer
        .commit_case_result(0, make_completed_case(0, 1, 2, 2, gpu_req(), gpu_res()))
        .expect("commit case 0");
    assert_eq!(writer.revision(), 1);

    // Simulate crash during case 1 write BEFORE fullmag-study-manifest.v1.json was updated:
    // Plant uncommitted stray files for Pending case 1!
    let stray_freq = root.join("parametric_cube/spectrum/freq_hz/c/1/0/0");
    fs::create_dir_all(stray_freq.parent().unwrap()).unwrap();
    fs::write(&stray_freq, [0u8; 16]).unwrap();

    let stray_dm = root.join(mode_field_chunk_rel_path(1, 0, 0));
    fs::create_dir_all(stray_dm.parent().unwrap()).unwrap();
    fs::write(&stray_dm, [0u8; 48]).unwrap();

    let stray_eq = root.join(equilibrium_m_chunk_rel_path(1));
    fs::create_dir_all(stray_eq.parent().unwrap()).unwrap();
    fs::write(&stray_eq, [0u8; 48]).unwrap();

    // Also simulate crash between authoritative manifest write (rev 1) and derived parametric_cube/zarr.json (rev 0)
    let cube_meta_path = root.join("parametric_cube/zarr.json");
    let mut cube_meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cube_meta_path).unwrap()).unwrap();
    cube_meta["attributes"]["revision"] = json!(0);
    fs::write(&cube_meta_path, serde_json::to_vec_pretty(&cube_meta).unwrap()).unwrap();

    // 1. Readers accept recoverable cube_rev < manifest.revision AND ignore stray Pending case 1 files (zero torn reads!)
    let snap = ParametricCubeWriter::load_snapshot(&root).expect("load snapshot with stale cube meta");
    assert_eq!(snap.manifest.revision, 1);
    assert!(snap.freq_hz[snap.flat_modal_index(0, 0, 0).unwrap()].is_finite());
    assert!(snap.freq_hz[snap.flat_modal_index(1, 0, 0).unwrap()].is_nan());
    assert_eq!(snap.field_retained_mask[snap.flat_modal_index(1, 0, 0).unwrap()], 0);
    assert!(ParametricCubeWriter::read_mode_field_chunk(&root, 1, 0, 0)
        .expect("read pending mode field")
        .is_none());
    assert!(ParametricCubeWriter::read_equilibrium_m_chunk(&root, 1)
        .expect("read pending eq")
        .is_none());

    // 2. open_existing self-heals parametric_cube/zarr.json back to revision 1
    let mut recovered = ParametricCubeWriter::open_existing(&root).expect("recover via open_existing");
    let healed_meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cube_meta_path).unwrap()).unwrap();
    assert_eq!(healed_meta["attributes"]["revision"], json!(1));

    // 3. mark_case_failed on Pending case 1 unconditionally cleans up the stray files on disk
    recovered
        .mark_case_failed(1, CaseFailureRecord::oom("aborted write"))
        .expect("mark pending case 1 failed");
    assert!(!stray_freq.exists());
    assert!(!stray_dm.exists());
    assert!(!stray_eq.exists());

    // 4. Tampered cube_rev > manifest.revision MUST still fail closed (CorruptStore)
    let mut future_meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&cube_meta_path).unwrap()).unwrap();
    future_meta["attributes"]["revision"] = json!(99);
    fs::write(&cube_meta_path, serde_json::to_vec_pretty(&future_meta).unwrap()).unwrap();
    assert!(matches!(
        ParametricCubeWriter::open_existing(&root),
        Err(CubeWriteError::CorruptStore(_))
    ));
}

#[test]
fn nominal_mesh_none_updates_field_zarr_shape_uniform_and_variable_geometry() {
    let dir = tempdir().expect("tempdir");
    let root = dir.path().join("dynamic_mesh.zarr");
    let spec = ParametricCubeInitSpec {
        dataset_id: "ds_geom_sweep".to_string(),
        sweep_node_id: "sweep_width".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "width_m".to_string(),
            si_unit: "m".to_string(),
            display_unit: "nm".to_string(),
            components_per_entry: 1,
            values_si: vec![100e-9, 100e-9, 200e-9],
            shape: vec![3],
        }],
        case_count: 3,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 1,
        field_retention: ModalFieldRetentionPolicy::default(),
        invalidation_scope: "geometry_and_mesh".to_string(),
        state_policy: "independent".to_string(),
        nominal_mesh: None,
        study_pipeline_snapshot: None,
    };

    let mut writer = ParametricCubeWriter::initialize_study_zarr(&root, &spec).expect("init");
    let read_shapes = || -> (serde_json::Value, serde_json::Value) {
        let dm = serde_json::from_str(
            &fs::read_to_string(root.join("fields/eigenmodes_dm/zarr.json")).unwrap(),
        )
        .unwrap();
        let eq = serde_json::from_str(
            &fs::read_to_string(root.join("fields/equilibrium_m/zarr.json")).unwrap(),
        )
        .unwrap();
        (dm, eq)
    };

    // Initially N_nodes == 0
    let (dm0, eq0) = read_shapes();
    assert_eq!(dm0["shape"], json!([3, 1, 1, 0, 3]));
    assert_eq!(eq0["shape"], json!([3, 0, 3]));

    // Case 0 with 5 nodes updates both shapes to uniform N_nodes = 5
    writer
        .commit_case_result(0, make_completed_case(0, 1, 1, 5, gpu_req(), gpu_res()))
        .expect("commit case 0 (5 nodes)");
    let (dm1, eq1) = read_shapes();
    assert_eq!(dm1["shape"], json!([3, 1, 1, 5, 3]));
    assert_eq!(dm1["attributes"]["variable_node_count"], json!(false));
    assert_eq!(eq1["shape"], json!([3, 5, 3]));

    // Case 1 with same 5 nodes preserves uniform N_nodes = 5
    writer
        .commit_case_result(1, make_completed_case(1, 1, 1, 5, gpu_req(), gpu_res()))
        .expect("commit case 1 (5 nodes)");
    let (dm2, eq2) = read_shapes();
    assert_eq!(dm2["shape"], json!([3, 1, 1, 5, 3]));
    assert_eq!(eq2["shape"], json!([3, 5, 3]));

    // Case 2 with 7 nodes (geometry_and_mesh) marks variable_node_count = true without falsifying shape
    writer
        .commit_case_result(2, make_completed_case(2, 1, 1, 7, gpu_req(), gpu_res()))
        .expect("commit case 2 (7 nodes)");
    let (dm3, eq3) = read_shapes();
    assert_eq!(dm3["shape"], json!([3, 1, 1, 0, 3]));
    assert_eq!(dm3["attributes"]["variable_node_count"], json!(true));
    assert_eq!(dm3["attributes"]["observed_node_count_range"], json!([5, 7]));
    assert_eq!(eq3["shape"], json!([3, 0, 3]));
    assert_eq!(eq3["attributes"]["variable_node_count"], json!(true));

    // Per-case chunk readers accurately decode both 5-node case 0 and 7-node case 2
    assert_eq!(
        ParametricCubeWriter::read_mode_field_chunk(&root, 0, 0, 0)
            .unwrap()
            .unwrap()
            .len(),
        5 * 6
    );
    assert_eq!(
        ParametricCubeWriter::read_mode_field_chunk(&root, 2, 0, 0)
            .unwrap()
            .unwrap()
            .len(),
        7 * 6
    );
    assert_eq!(
        ParametricCubeWriter::read_equilibrium_m_chunk(&root, 2)
            .unwrap()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn product_2d_sweep_vector_axis_and_equilibrium_only_sweep_roundtrip() {
    let dir = tempdir().expect("tempdir");

    let prod_root = dir.path().join("product_2d.zarr");
    let b_vals = vec![10.0, 10.0, 20.0, 20.0, 30.0, 30.0, 40.0, 40.0];
    let theta_vals = vec![0.0, 1.57, 0.0, 1.57, 0.0, 1.57, 0.0, 1.57];
    let prod_spec = ParametricCubeInitSpec {
        dataset_id: "ds_2d_product".to_string(),
        sweep_node_id: "sweep_2d".to_string(),
        axes: vec![
            ParametricAxisInitSpec {
                name: "B_ext_x".to_string(),
                si_unit: "A/m".to_string(),
                display_unit: "mT".to_string(),
                components_per_entry: 1,
                values_si: b_vals,
                shape: vec![4, 2],
            },
            ParametricAxisInitSpec {
                name: "theta".to_string(),
                si_unit: "rad".to_string(),
                display_unit: "deg".to_string(),
                components_per_entry: 1,
                values_si: theta_vals,
                shape: vec![2],
            },
        ],
        case_count: 8,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 2,
        field_retention: ModalFieldRetentionPolicy {
            policy: ModalFieldRetentionKind::Stride,
            top_k: None,
            stride: Some(2),
            store_equilibrium_m: true,
        },
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "independent".to_string(),
        nominal_mesh: None,
        study_pipeline_snapshot: None,
    };

    let mut prod_writer =
        ParametricCubeWriter::initialize_study_zarr(&prod_root, &prod_spec).expect("init 2d");
    assert_eq!(prod_writer.manifest().edge_axis0_steps(), 6);
    assert_eq!(prod_writer.manifest().overlap_axis0_element_count(), 12);
    assert_eq!(prod_writer.manifest().overlap_k_element_count(), 0);

    for case_idx in 0..8 {
        prod_writer
            .commit_case_result(
                case_idx,
                make_completed_case(case_idx, 1, 2, 3, gpu_req(), gpu_res()),
            )
            .expect("commit 2d product case");
    }
    for case_idx in 0..8 {
        let outer = case_idx / 2;
        let expected_retained = outer == 0 || outer == 2 || outer == 3;
        assert_eq!(
            prod_root
                .join(mode_field_chunk_rel_path(case_idx, 0, 0))
                .is_file(),
            expected_retained,
            "outer={outer} case={case_idx}"
        );
    }

    // Verify 2D product flat_edge_axis0_index layout
    let ov_2d: Vec<f64> = (0..12).map(|i| 0.5 + (i as f64) * 0.01).collect();
    prod_writer
        .commit_tracking_overlay(&vec![0; 16], &ov_2d, &[], &[], &[])
        .expect("commit 2d tracking");
    let prod_snap = ParametricCubeWriter::load_snapshot(&prod_root).expect("load 2d snap");
    // outer_edge=1 (outer 1->2), inner_index=1, k=0, mode=1 => step_idx = 1*2 + 1 = 3 => flat = 3*2 + 1 = 7
    assert_eq!(prod_snap.flat_edge_axis0_index(1, 1, 0, 1), Some(7));
    assert!((prod_snap.overlap_prev_axis0[7] - 0.57).abs() < 1e-12);

    // Equilibrium-only sweep (mode_count == 0) with 3-component vector axis
    let eq_root = dir.path().join("eq_only_vec.zarr");
    let vec_values = vec![100.0, 0.0, 0.0, 0.0, 100.0, 0.0, -100.0, 0.0, 0.0];
    let eq_spec = ParametricCubeInitSpec {
        dataset_id: "ds_eq_only".to_string(),
        sweep_node_id: "sweep_vec_field".to_string(),
        axes: vec![ParametricAxisInitSpec {
            name: "H_ext".to_string(),
            si_unit: "A/m".to_string(),
            display_unit: "A/m".to_string(),
            components_per_entry: 3,
            values_si: vec_values.clone(),
            shape: vec![3, 3],
        }],
        case_count: 3,
        k_vectors_rad_per_m: vec![[0.0, 0.0, 0.0]],
        k_path_s_rad_per_m: vec![0.0],
        mode_count: 0,
        field_retention: ModalFieldRetentionPolicy::default(),
        invalidation_scope: "equilibrium_fixed_mesh".to_string(),
        state_policy: "continuation".to_string(),
        nominal_mesh: Some(make_nominal_mesh(2)),
        study_pipeline_snapshot: None,
    };
    let mut eq_writer =
        ParametricCubeWriter::initialize_study_zarr(&eq_root, &eq_spec).expect("init eq only");
    eq_writer
        .commit_case_result(
            0,
            CompletedCasePayload {
                case_id: "case_0000".to_string(),
                requested_execution: gpu_req(),
                resolved_execution: gpu_res(),
                equilibrium_scalars: EquilibriumScalarsPayload {
                    m_avg: [1.0, 0.0, 0.0],
                    e_total_j: -1.0e-15,
                    e_zeeman_j: -1.0e-15,
                    e_demag_j: 0.0,
                    e_exchange_j: 0.0,
                    e_anisotropy_j: 0.0,
                    e_dmi_j: 0.0,
                    max_torque_a_per_m: 1e-6,
                },
                equilibrium_m_nodes: Some(vec![[1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]),
                modal_scalars: vec![],
                mode_fields_3d: vec![],
                shard_receipt_sha256: None,
            },
        )
        .expect("commit eq only case 0");
    let eq_snap = ParametricCubeWriter::load_snapshot(&eq_root).expect("load eq snap");
    assert_eq!(eq_snap.axes[0].values_si, vec_values);
    assert!(eq_snap.freq_hz.is_empty());
    assert!(eq_snap.branch_id.is_empty());
    assert!(eq_snap.field_retained_mask.is_empty());
}

#[test]
fn python_fm_sweep_parametric_zarr_loads_cleanly_in_rust_snapshot() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("py_fm_sweep_parity.zarr");
    let py_src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/fullmag-py/src");
    let py_code = r#"
import sys
from pathlib import Path
from fullmag.live.sweep import SweepResult, _write_parametric_cube_zarr

zarr_root = Path(sys.argv[1])
points = [{"H": 0.30}, {"H": 0.20}, {"H": 0.10}]
results = [
    SweepResult(
        index=0,
        point={"H": 0.30},
        group="http://127.0.0.1:8080",
        value=0.60,
        provenance={
            "requested_execution": {"backend": "fdm", "device": "auto", "precision": "double"},
            "resolved_execution": {"backend": "fdm", "device": "gpu", "precision": "double"},
        },
    ),
    SweepResult(
        index=1,
        point={"H": 0.20},
        group="http://127.0.0.1:8080",
        value=None,
        error=RuntimeError("coercive branch failure"),
        provenance={
            "requested_execution": {"backend": "fdm", "device": "auto", "precision": "double"},
            "resolved_execution": None,
        },
    ),
    SweepResult(
        index=2,
        point={"H": 0.10},
        group="http://127.0.0.1:8080",
        value={"m_avg": [0.0, 1.0, 0.0], "e_total_j": -2.5e-18},
        provenance={
            "requested_execution": {"backend": "fdm", "device": "gpu", "precision": "double"},
            "resolved_execution": {"backend": "fdm", "device": "gpu", "precision": "double"},
        },
    ),
]
_write_parametric_cube_zarr(
    zarr_root=zarr_root,
    points=points,
    results=results,
    explicit_device=None,
)
"#;
    let output = std::process::Command::new("python3")
        .arg("-c")
        .arg(py_code)
        .arg(&zarr_root)
        .env("PYTHONPATH", &py_src)
        .output()
        .expect("spawn python3 for fm.sweep parametric_zarr parity check");
    assert!(
        output.status.success(),
        "python3 writer failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let reopened =
        ParametricCubeWriter::open_existing(&zarr_root).expect("open_existing on Python Zarr");
    assert_eq!(reopened.manifest().status, CubeCompleteness::Partial);
    assert_eq!(reopened.manifest().failed_case_indices, vec![1]);

    let snap = ParametricCubeWriter::load_snapshot(&zarr_root)
        .expect("ParametricCubeWriter::load_snapshot must succeed on fm.sweep() Zarr");
    assert_eq!(snap.manifest.case_count, 3);
    assert_eq!(snap.manifest.completed_cases, 2);
    assert_eq!(snap.manifest.failed_cases, 1);
    assert_eq!(snap.manifest.failed_case_indices, vec![1]);
    assert_eq!(snap.axes[0].spec.name, "H");
    assert_eq!(snap.axes[0].values_si, vec![0.30, 0.20, 0.10]);

    // Case 0: completed with non-dict scalar return -> all 8 chunks materialized as NaN
    assert!(snap.m_avg[0..3].iter().all(|v| v.is_nan()));
    assert!(snap.e_total_j[0].is_nan());
    assert!(snap.e_dmi_j[0].is_nan());
    assert!(snap.max_torque_a_per_m[0].is_nan());

    // Case 1: failed -> NaN fill
    assert!(snap.m_avg[3..6].iter().all(|v| v.is_nan()));
    assert!(snap.e_total_j[1].is_nan());

    // Case 2: completed with finite m_avg & e_total_j, omitted scalars materialized as NaN
    assert_eq!(&snap.m_avg[6..9], &[0.0, 1.0, 0.0]);
    assert!((snap.e_total_j[2] - (-2.5e-18)).abs() < 1e-30);
    assert!(snap.e_dmi_j[2].is_nan());
}

#[test]
fn nominal_mesh_identity_grid_shape_is_backwards_compatible_and_validated() {
    // 1. Legacy JSON without `grid_shape` must deserialize cleanly to `grid_shape: None`.
    let legacy_json = json!({
        "topology_fingerprint": "sha256:2222222222222222222222222222222222222222222222222222222222222222",
        "node_count": 24,
        "cell_count": 24,
        "discretization": "fdm"
    });
    let decoded: NominalMeshIdentity =
        serde_json::from_value(legacy_json).expect("legacy NominalMeshIdentity must deserialize");
    assert_eq!(decoded.grid_shape, None);
    let reserialized = serde_json::to_value(&decoded).expect("serialize legacy NominalMeshIdentity");
    assert!(reserialized.get("grid_shape").is_none());

    // 2. Valid 3D FDM grid_shape persists across manifest round-trip.
    let dir = tempdir().expect("tempdir");
    let valid_root = dir.path().join("fdm_grid_ok.zarr");
    let mut valid_spec = make_init_spec(
        vec![1000.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        1,
        ModalFieldRetentionPolicy::default(),
        24,
    );
    valid_spec.nominal_mesh = Some(NominalMeshIdentity {
        topology_fingerprint:
            "sha256:3333333333333333333333333333333333333333333333333333333333333333".to_string(),
        node_count: 24,
        cell_count: 24,
        discretization: "fdm".to_string(),
        grid_shape: Some([4, 3, 2]),
    });
    ParametricCubeWriter::initialize_study_zarr(&valid_root, &valid_spec)
        .expect("valid FDM grid_shape must initialize");
    let loaded = ParametricCubeWriter::load_manifest(&valid_root).expect("load FDM manifest");
    assert_eq!(
        loaded.nominal_mesh.as_ref().and_then(|m| m.grid_shape),
        Some([4, 3, 2])
    );

    // 3. Mismatched grid_shape product or grid_shape on FEM fails closed.
    let mut bad_product = valid_spec.clone();
    bad_product.nominal_mesh.as_mut().unwrap().grid_shape = Some([4, 3, 3]);
    assert!(matches!(
        ParametricCubeWriter::initialize_study_zarr(&dir.path().join("bad_prod.zarr"), &bad_product),
        Err(CubeWriteError::InvalidSpecification(_))
    ));

    let mut bad_fem = valid_spec.clone();
    bad_fem.nominal_mesh.as_mut().unwrap().discretization = "fem".to_string();
    assert!(matches!(
        ParametricCubeWriter::initialize_study_zarr(&dir.path().join("bad_fem.zarr"), &bad_fem),
        Err(CubeWriteError::InvalidSpecification(_))
    ));
}
