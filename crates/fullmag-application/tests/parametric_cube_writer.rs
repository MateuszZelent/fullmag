use std::fs;
use std::thread;
use std::time::{Duration, SystemTime};

use fullmag_application::parametric_cube_writer::{
    CaseFailureRecord, CaseSlotStatus, CompletedCasePayload, CubeCompleteness, CubeWriteError,
    EquilibriumScalarsPayload, ModalPointScalarsPayload, ModeField3DPayload, NominalMeshIdentity,
    ParametricAxisInitSpec, ParametricCubeInitSpec, ParametricCubeWriter,
    FULLMAG_STUDY_MANIFEST_SCHEMA_V1, PARAMETRIC_CUBE_SCHEMA_V1,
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

    // TopModes(2) wrote 2.0.0 and 2.0.1, NOT 2.0.2..2.0.5
    assert!(zarr_root.join("fields/eigenmodes_dm/2.0.0").is_file());
    assert!(zarr_root.join("fields/eigenmodes_dm/2.0.1").is_file());
    assert!(!zarr_root.join("fields/eigenmodes_dm/2.0.2").exists());
    assert!(!zarr_root.join("fields/eigenmodes_dm/2.0.5").exists());
    assert!(zarr_root.join("fields/equilibrium_m/2.0.0").is_file());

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
        zarr_root.join("fields/eigenmodes_dm/0.0.0"),
        zarr_root.join("fields/eigenmodes_dm/0.0.1"),
        zarr_root.join("fields/eigenmodes_dm/2.0.0"),
        zarr_root.join("fields/eigenmodes_dm/2.0.1"),
        zarr_root.join("fields/eigenmodes_dm/3.0.0"),
        zarr_root.join("fields/eigenmodes_dm/3.0.1"),
        zarr_root.join("fields/equilibrium_m/0.0.0"),
        zarr_root.join("fields/equilibrium_m/2.0.0"),
        zarr_root.join("fields/equilibrium_m/3.0.0"),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/0/0/0"),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/2/0/0"),
        zarr_root.join("parametric_cube/spectrum/freq_hz/c/3/0/0"),
    ];
    let before_mtimes: Vec<SystemTime> = untouched_paths.iter().map(|p| file_mtime(p)).collect();
    let before_bytes: Vec<Vec<u8>> = untouched_paths
        .iter()
        .map(|p| fs::read(p).expect("read before"))
        .collect();

    // Sleep briefly so any rewrite would produce a distinguishable mtime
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
    assert!(zarr_root.join("fields/eigenmodes_dm/1.0.0").is_file());
    assert!(zarr_root.join("fields/eigenmodes_dm/1.0.1").is_file());
    assert!(!zarr_root.join("fields/eigenmodes_dm/1.0.2").exists());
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
        .expect("chunk 2.0.1 must exist");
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
                .join(format!("fields/equilibrium_m/{case_idx}.0.0"))
                .is_file(),
            "equilibrium_m must be stored for case {case_idx}"
        );
        for k_idx in 0..2 {
            for m_idx in 0..mode_count {
                let path = stride_root
                    .join(format!("fields/eigenmodes_dm/{case_idx}.{k_idx}.{m_idx}"));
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
    // 3 retained cases * 2 k * 4 modes = 24 chunks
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
            .join(format!("fields/equilibrium_m/{case_idx}.0.0"))
            .exists());
        for m_idx in 0..mode_count {
            assert!(!spec_only_root
                .join(format!("fields/eigenmodes_dm/{case_idx}.0.{m_idx}"))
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
    // Descending then ascending hysteresis loop: +300 mT -> +100 mT -> -100 mT -> -300 mT -> +100 mT -> +300 mT (in A/m)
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

    // Also verify Zarr array metadata records ordering="declared"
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
    assert!(!zarr_root.join("fields/eigenmodes_dm/0.0.0").exists());
    assert!(!zarr_root.join("fields/equilibrium_m/0.0.0").exists());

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

    // Verify disk snapshot remained completely untouched (NaN scalars, 0 completed)
    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load untouched snap");
    assert_eq!(snap.manifest.revision, 0);
    assert_eq!(snap.manifest.completed_cases, 0);
    assert!(snap.e_total_j[0].is_nan());
    assert!(snap.freq_hz[0].is_nan());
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

    // branch_ids: [3, 2, 2] = 12 elements
    let branch_ids = vec![0, 1, 0, 1, 0, 1, 1, 0, 2, 3, 2, 3];
    // overlap_prev_axis0: [3-1, 2, 2] = 8 elements
    let overlap_prev_axis0 = vec![0.98, 0.96, 0.95, 0.94, 0.0, 0.0, 0.0, 0.0];
    // overlap_prev_k: [3, 2-1, 2] = 6 elements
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
    assert!(zarr_root
        .join("parametric_cube/tracking/switching_boundaries.v1.json")
        .is_file());
    assert!(zarr_root
        .join("parametric_cube/tracking/plaquette_holonomy.v1.json")
        .is_file());

    // Wrong length must fail closed without bumping revision
    let bad_err = writer
        .commit_tracking_overlay(&[0, 1], &overlap_prev_axis0, &overlap_prev_k, &[], &[])
        .expect_err("wrong branch_id length must fail");
    assert!(matches!(bad_err, CubeWriteError::InvalidPayload(_)));
    assert_eq!(writer.revision(), 4);

    // Load snapshot and verify exact round-trip of all tracking arrays & JSON diagnostics
    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load tracked snap");
    assert!(snap.manifest.has_tracking);
    assert_eq!(snap.manifest.switching_boundary_count, 1);
    assert_eq!(snap.manifest.plaquette_holonomy_warning_count, 1);
    assert_eq!(snap.branch_id, branch_ids);
    assert_eq!(snap.overlap_prev_axis0, overlap_prev_axis0);
    assert_eq!(snap.overlap_prev_k, overlap_prev_k);
    assert_eq!(snap.switching_boundaries, switching_boundaries);
    assert_eq!(snap.plaquette_holonomy, holonomy_warnings);
}

#[test]
fn all_failed_cases_transition_to_failed_and_auto_device_is_preserved_in_provenance() {
    let dir = tempdir().expect("tempdir");

    // 1. All cases failed -> CubeCompleteness::Failed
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

    // Re-initializing over existing store must fail closed
    let reinit_err = ParametricCubeWriter::initialize_study_zarr(&failed_root, &spec)
        .expect_err("must not silently overwrite existing zarr store");
    assert!(matches!(reinit_err, CubeWriteError::InvalidSpecification(_)));

    // 2. requested_execution.device = "auto" preserved verbatim when resolved to "cpu"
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
fn product_2d_sweep_vector_axis_and_equilibrium_only_sweep_roundtrip() {
    let dir = tempdir().expect("tempdir");

    // 1. 2D product sweep (outer N0=4 x inner N1=2 => case_count=8) with Stride(2):
    // Outer indices 0, 2, 3 (endpoint N0-1=3) are retained; outer index 1 (cases 2, 3) is omitted.
    let prod_root = dir.path().join("product_2d.zarr");
    let b_vals = vec![
        10.0, 10.0, 20.0, 20.0, 30.0, 30.0, 40.0, 40.0,
    ];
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
                values_si: b_vals.clone(),
                shape: vec![4, 2],
            },
            ParametricAxisInitSpec {
                name: "theta".to_string(),
                si_unit: "rad".to_string(),
                display_unit: "deg".to_string(),
                components_per_entry: 1,
                values_si: theta_vals.clone(),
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
    // edge_axis0_steps = (8 / 4) * (4 - 1) = 6; overlap_axis0 len = 6 * 1 * 2 = 12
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
                .join(format!("fields/eigenmodes_dm/{case_idx}.0.0"))
                .is_file(),
            expected_retained,
            "outer={outer} case={case_idx}"
        );
    }

    // 2. Equilibrium-only sweep (mode_count == 0) with 3-component vector axis
    let eq_root = dir.path().join("eq_only_vec.zarr");
    let vec_values = vec![
        100.0, 0.0, 0.0,
        0.0, 100.0, 0.0,
        -100.0, 0.0, 0.0,
    ];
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
fn fail_after_tracking_resets_only_failed_case_branch_ids_and_chunks() {
    let dir = tempdir().expect("tempdir");
    let zarr_root = dir.path().join("tracked_invalidation.zarr");
    let spec = make_init_spec(
        vec![10.0, 20.0],
        vec![[0.0, 0.0, 0.0]],
        vec![0.0],
        2,
        ModalFieldRetentionPolicy::default(),
        2,
    );
    let mut writer =
        ParametricCubeWriter::initialize_study_zarr(&zarr_root, &spec).expect("init");
    writer
        .commit_case_result(0, make_completed_case(0, 1, 2, 2, gpu_req(), gpu_res()))
        .expect("commit 0");
    writer
        .commit_case_result(1, make_completed_case(1, 1, 2, 2, gpu_req(), gpu_res()))
        .expect("commit 1");
    writer
        .commit_tracking_overlay(&[0, 1, 0, 1], &[0.99, 0.98], &[], &[], &[])
        .expect("track");

    // Mark case 1 failed after tracking -> case 1 resets to NaN/-1/0 and its 3D chunks vanish,
    // while case 0 retains its branch_ids [0, 1] and 3D chunks untouched.
    let rev = writer
        .mark_case_failed(1, CaseFailureRecord::timeout("post-hoc invalidation"))
        .expect("mark 1 failed");
    assert_eq!(rev.status, CubeCompleteness::Partial);
    assert!(!zarr_root.join("fields/eigenmodes_dm/1.0.0").exists());
    assert!(!zarr_root.join("fields/equilibrium_m/1.0.0").exists());
    assert!(zarr_root.join("fields/eigenmodes_dm/0.0.0").is_file());

    let snap = ParametricCubeWriter::load_snapshot(&zarr_root).expect("load snap");
    assert_eq!(snap.branch_id, vec![0, 1, -1, -1]);
    assert!(snap.freq_hz[0].is_finite());
    assert!(snap.freq_hz[2].is_nan());
    assert_eq!(snap.field_retained_mask, vec![1, 1, 0, 0]);
}
