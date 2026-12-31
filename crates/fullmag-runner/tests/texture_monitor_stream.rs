use fullmag_ir::{
    TextureAnalysisDeviceIR, TextureFamilyIR, TextureMonitorIR, TextureMonitorPlaneIR,
    TextureMonitorSupportIR, TextureSliceModeIR, TextureStoragePolicyIR,
};
use fullmag_runner::texture_monitor::{
    TextureCommittedChunkReceipt, TextureMonitorObserver, TextureMonitorStreamConfig,
    TextureObserveOutcome, TextureObserverError, TextureObserverHealth, TextureObserverLifecycle,
    TextureOwnershipFence, TextureStepDisposition, TextureStepKind,
    DEFAULT_LIVE_FULL_FIELD_MAX_SAMPLES, PREVIEW_MAX_PENDING_FRAMES,
};
use fullmag_runner::texture_support::{
    extract_fdm_plaquette_support, ExtractedTextureSupport, FdmGridSupportInput,
    OrientedSupportPlane,
};

fn sample_owner() -> TextureOwnershipFence {
    TextureOwnershipFence {
        run_id: "run-1".to_string(),
        stage_id: "stage-run".to_string(),
        attempt_id: "attempt-1".to_string(),
        ownership_epoch: 1,
        session_generation: 7,
    }
}

fn sample_monitor(policy: TextureStoragePolicyIR, every_s: f64) -> TextureMonitorIR {
    TextureMonitorIR {
        monitor_id: "tex-live".to_string(),
        name: "Live Skyrmion Monitor".to_string(),
        stage_id: Some("stage-run".to_string()),
        object_id: Some("disk".to_string()),
        support: TextureMonitorSupportIR {
            plane: TextureMonitorPlaneIR::Xy,
            slice_mode: TextureSliceModeIR::Midplane,
            slice_coordinate_m: None,
            layer_index: None,
            slab_thickness_m: None,
            region_id: None,
            mask_id: None,
            roi_bounds_m: None,
        },
        every_s,
        storage_policy: policy,
        texture_family: TextureFamilyIR::Skyrmion,
        analysis_device: TextureAnalysisDeviceIR::Auto,
        config: None,
    }
}

fn tiny_extracted_support() -> ExtractedTextureSupport {
    let grid = [4, 4, 1];
    let magnetization = vec![[0.0, 0.0, 1.0]; 16];
    let owners = vec![Some("disk"); 16];
    extract_fdm_plaquette_support(FdmGridSupportInput {
        grid,
        origin_m: [0.0, 0.0, 0.0],
        cell_size_m: [2.0e-9, 2.0e-9, 1.0e-9],
        magnetization: &magnetization,
        cell_object_ids: &owners,
        target_object_id: "disk",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        layer_index: Some(0),
        roi_uv_bounds_m: None,
        mesh_revision: 1,
    })
    .expect("4x4 FDM support should extract cleanly")
}

#[test]
fn schedule_records_exact_measurement_count_across_1000_accepted_steps_independent_of_10_ui_refreshes_and_rejected_steps(
) {
    // 1000 accepted steps of dt = 1 ps (0..=1000 ps), scheduled every_s = 10 ps -> 101 samples (t = 0, 10, ..., 1000 ps).
    // Even if UI LiveFieldCadence refreshes only 10 times (every 100 steps) and 250 rejected RK45 trial steps occur,
    // the texture monitor observer must record all 101 scheduled measurements.
    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Tracks, 10.0e-12);
    let mut observer =
        TextureMonitorObserver::new(TextureMonitorStreamConfig::new(monitor, owner.clone()))
            .expect("observer must initialize");
    let support = tiny_extracted_support();

    let mut ui_refresh_count = 0usize;
    for step in 0..=1000u64 {
        let t_s = (step as f64) * 1.0e-12;
        if step % 4 == 1 {
            // Simulate an adaptive integrator rejected trial step ahead of accepted step
            let rejected = observer
                .observe_step_support(
                    &owner,
                    TextureStepDisposition::Rejected,
                    TextureStepKind::PhysicalTime,
                    step,
                    t_s + 5.0e-12,
                    1,
                    1,
                    &support,
                )
                .expect("rejected step must not error");
            assert_eq!(rejected, TextureObserveOutcome::IgnoredRejectedStep);
        }

        if step > 0 && step % 100 == 0 {
            ui_refresh_count += 1;
        }

        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                step,
                t_s,
                ui_refresh_count as u64,
                1,
                &support,
            )
            .expect("accepted step observation must succeed");
    }

    assert_eq!(ui_refresh_count, 10);
    assert_eq!(observer.rejected_step_count(), 250);
    assert_eq!(observer.durable_tracks_count(), 101);

    // Clearing the ephemeral preview buffer at stage end must NOT remove durable tracks.
    observer.clear_ephemeral_preview_buffer();
    assert_eq!(observer.queued_len(), 0);
    assert_eq!(observer.durable_tracks_count(), 101);

    let report = observer.finalize_stage();
    assert!(report.is_complete);
    assert!(!report.partial);
    assert_eq!(report.planned_sample_count, 101);
    assert_eq!(report.recorded_sample_count, 101);
    assert_eq!(
        report.requested_analysis_device,
        TextureAnalysisDeviceIR::Auto
    );
    assert_eq!(
        report.resolved_analysis_device,
        TextureAnalysisDeviceIR::Cpu
    );
    assert!(report.gaps.is_empty());
}

#[test]
fn preview_completion_counts_delivered_frames_after_queue_is_drained() {
    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Preview, 1.0e-24);
    let mut observer = TextureMonitorObserver::new(
        TextureMonitorStreamConfig::new(monitor, owner.clone()),
    ).unwrap();
    let support = tiny_extracted_support();
    for (step, time) in [(0, 0.0), (1, 1.0e-12)] {
        assert!(matches!(observer.observe_step_support(
            &owner, TextureStepDisposition::Accepted, TextureStepKind::PhysicalTime,
            step, time, step + 1, 1, &support,
        ).unwrap(), TextureObserveOutcome::Enqueued { .. }));
        observer.pop_next_queued_frame().unwrap();
    }
    let report = observer.finalize_stage();
    assert_eq!(report.recorded_sample_count, 2);
    assert_eq!(report.planned_sample_count, 2);
    assert!(report.is_complete);
}

#[test]
fn preview_policy_caps_queue_at_two_frames_keeps_newest_and_breaks_segment_on_drop() {
    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Preview, 1.0e-11);
    let mut observer =
        TextureMonitorObserver::new(TextureMonitorStreamConfig::new(monitor, owner.clone()))
            .expect("observer must initialize");
    let support = tiny_extracted_support();

    // Enqueue 4 frames without draining -> max 2 retained (sequences 2 and 3), 2 dropped (0 and 1).
    for seq in 0..4u64 {
        let outcome = observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                seq * 10,
                (seq as f64) * 1.0e-11,
                seq + 1,
                1,
                &support,
            )
            .expect("preview enqueue must succeed");
        if seq >= PREVIEW_MAX_PENDING_FRAMES as u64 {
            assert!(matches!(
                outcome,
                TextureObserveOutcome::Enqueued {
                    dropped_oldest_preview: true,
                    ..
                }
            ));
        }
    }

    assert_eq!(observer.queued_len(), PREVIEW_MAX_PENDING_FRAMES);
    assert_eq!(observer.dropped_preview_count(), 2);
    assert_eq!(observer.gaps().len(), 1);
    assert_eq!(observer.gaps()[0].first_missing_sequence, 0);
    assert_eq!(observer.gaps()[0].last_missing_sequence, 1);

    let first_retained = observer.pop_next_queued_frame().expect("frame 2");
    let second_retained = observer.pop_next_queued_frame().expect("frame 3");
    assert_eq!(first_retained.sequence, 2);
    assert!(
        first_retained.segment_break,
        "retained frame after drop must carry segment_break=true"
    );
    assert!(first_retained.segment_id > 1);
    assert_eq!(second_retained.sequence, 3);
    assert!(second_retained.segment_id >= first_retained.segment_id);

    let report = observer.finalize_stage();
    assert!(!report.is_complete);
    assert_eq!(report.dropped_preview_count, 2);
}

#[test]
fn pause_cancel_worker_crash_isolation_and_ownership_fencing_protect_solver() {
    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Tracks, 1.0e-11);
    let mut observer =
        TextureMonitorObserver::new(TextureMonitorStreamConfig::new(monitor, owner.clone()))
            .expect("observer must initialize");
    let support = tiny_extracted_support();

    // Non-physical relaxation iterations are ignored cleanly
    assert_eq!(
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::RelaxationIteration,
                1,
                1.0e-11,
                1,
                1,
                &support
            )
            .unwrap(),
        TextureObserveOutcome::IgnoredNonPhysicalClock
    );

    // Foreign owner / stale attempt_id is rejected fail-closed
    let mut stale_owner = owner.clone();
    stale_owner.attempt_id = "stale-attempt-0".to_string();
    assert!(matches!(
        observer.observe_step_support(
            &stale_owner,
            TextureStepDisposition::Accepted,
            TextureStepKind::PhysicalTime,
            1,
            0.0,
            1,
            1,
            &support
        ),
        Err(TextureObserverError::OwnershipMismatch { .. })
    ));

    // Frame 0 succeeds
    assert!(matches!(
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                0,
                0.0,
                1,
                1,
                &support
            )
            .unwrap(),
        TextureObserveOutcome::Enqueued { sequence: 0, .. }
    ));

    // Pause skips without failing solver
    observer.pause();
    assert_eq!(*observer.lifecycle(), TextureObserverLifecycle::Paused);
    assert_eq!(
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                10,
                1.0e-11,
                2,
                1,
                &support
            )
            .unwrap(),
        TextureObserveOutcome::SkippedPaused
    );
    observer.resume();

    // Worker crash isolates failure: solver step returns Ok(SkippedWorkerFaulted) and records gap
    observer.record_worker_fault("python_worker_exit_137_oom");
    assert!(matches!(
        observer.health(),
        TextureObserverHealth::Faulted { .. }
    ));
    assert_eq!(
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                10,
                1.0e-11,
                2,
                1,
                &support
            )
            .unwrap(),
        TextureObserveOutcome::SkippedWorkerFaulted { frame_sequence: 1 }
    );

    // Worker recovery starts a new segment with explicit segment_break
    observer.recover_worker();
    let recovered = observer
        .observe_step_support(
            &owner,
            TextureStepDisposition::Accepted,
            TextureStepKind::PhysicalTime,
            20,
            2.0e-11,
            3,
            1,
            &support,
        )
        .unwrap();
    let TextureObserveOutcome::Enqueued {
        sequence: 2,
        segment_id,
        ..
    } = recovered
    else {
        panic!("expected recovered enqueue, got {recovered:?}");
    };
    assert!(segment_id > 1);
    assert!(observer.durable_frame(2).unwrap().segment_break);

    // Cancel stops further observations cleanly
    observer.cancel();
    assert_eq!(
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                30,
                3.0e-11,
                4,
                1,
                &support
            )
            .unwrap(),
        TextureObserveOutcome::SkippedCancelled
    );

    let report = observer.finalize_stage();
    assert!(!report.is_complete);
    assert!(report.partial);
    assert_eq!(report.missing_durable_sequences, vec![1]);
}

#[test]
fn replayable_policy_refuses_open_chunks_and_verifies_final_partial_chunk_on_completion() {
    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Replayable, 1.0e-11);
    let mut observer =
        TextureMonitorObserver::new(TextureMonitorStreamConfig::new(monitor, owner.clone()))
            .expect("observer must initialize");
    let support = tiny_extracted_support();

    // 5 frames total: chunk-0 (0,1,2) + final incomplete chunk-1 (3,4)
    for seq in 0..5u64 {
        observer
            .observe_step_support(
                &owner,
                TextureStepDisposition::Accepted,
                TextureStepKind::PhysicalTime,
                seq,
                (seq as f64) * 1.0e-11,
                seq + 1,
                1,
                &support,
            )
            .unwrap();
    }

    observer.register_open_chunk("chunk-0");
    assert!(matches!(
        observer.read_committed_chunk_sequences("chunk-0"),
        Err(TextureObserverError::OpenChunkNotReadable { .. })
    ));
    assert!(matches!(
        observer.commit_durable_chunk(TextureCommittedChunkReceipt {
            chunk_id: "chunk-0".to_string(),
            sequences: vec![0, 1, 2],
            sha256: "deadbeef".to_string(),
            closed: false,
        }),
        Err(TextureObserverError::OpenChunkNotReadable { .. })
    ));

    // Close and commit chunk-0, leaving final partial chunk-1 uncommitted first -> incomplete!
    observer
        .commit_durable_chunk(TextureCommittedChunkReceipt {
            chunk_id: "chunk-0".to_string(),
            sequences: vec![0, 1, 2],
            sha256: "sha-chunk-0".to_string(),
            closed: true,
        })
        .expect("closed chunk-0 must commit");
    assert_eq!(
        observer.read_committed_chunk_sequences("chunk-0").unwrap(),
        &[0, 1, 2]
    );

    // Commit final incomplete batch chunk-1 (sequences 3, 4) -> stage completion becomes 100% complete!
    observer
        .commit_durable_chunk(TextureCommittedChunkReceipt {
            chunk_id: "chunk-1-tail".to_string(),
            sequences: vec![3, 4],
            sha256: "sha-chunk-1".to_string(),
            closed: true,
        })
        .expect("closed tail chunk must commit");

    let report = observer.finalize_stage();
    assert!(report.is_complete);
    assert!(report.missing_durable_sequences.is_empty());
    assert_eq!(report.planned_sample_count, 5);
    assert_eq!(report.recorded_sample_count, 5);
}

#[test]
fn planar_slice_succeeds_even_when_3d_volume_exceeds_live_full_field_2_pow_21_limit() {
    // 256 x 256 x 64 = 4,194,304 cells (> 2^21 = 2,097,152 live full-field limit),
    // while a single verified 2D planar slice is 256 x 256 = 65,536 cells (~5.2 MiB < 32 MiB budget).
    let nx = 128usize;
    let ny = 128usize;
    let nz = 129usize; // 128 * 128 * 129 = 2,113,536 > 2^21
    assert!(nx * ny * nz > DEFAULT_LIVE_FULL_FIELD_MAX_SAMPLES);

    // Extract a single-layer carrier representing the materialized midplane slice
    let magnetization = vec![[0.0, 0.0, 1.0]; nx * ny];
    let owners = vec![Some("disk"); nx * ny];
    let slice_support = extract_fdm_plaquette_support(FdmGridSupportInput {
        grid: [nx, ny, 1],
        origin_m: [0.0, 0.0, 0.0],
        cell_size_m: [2.0e-9, 2.0e-9, 2.0e-9],
        magnetization: &magnetization,
        cell_object_ids: &owners,
        target_object_id: "disk",
        plane: OrientedSupportPlane::Xy,
        flip_normal: false,
        layer_index: Some(0),
        roi_uv_bounds_m: None,
        mesh_revision: 1,
    })
    .expect("materialized planar slice must extract cleanly");

    let owner = sample_owner();
    let monitor = sample_monitor(TextureStoragePolicyIR::Preview, 1.0e-11);
    let mut observer =
        TextureMonitorObserver::new(TextureMonitorStreamConfig::new(monitor, owner.clone()))
            .unwrap();
    let outcome = observer
        .observe_step_support(
            &owner,
            TextureStepDisposition::Accepted,
            TextureStepKind::PhysicalTime,
            1,
            0.0,
            1,
            1,
            &slice_support,
        )
        .unwrap();
    assert!(matches!(outcome, TextureObserveOutcome::Enqueued { .. }));
}
