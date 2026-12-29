//! Session-scoped causal texture analysis. Source geometry is resolved from the
//! active execution plan and the same Python tracker is used for replay.

use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use serde_json::{json, Value};

use crate::{
    analysis::{
        live_texture_input::resolve_live_texture_input, live_texture_process::LiveTextureProcess,
    },
    router_v2::handlers::{
        data::field_resolution::is_fdm_snapshot,
        sessions::status::{domain_generation_id, field_quantity_revision},
    },
    schemas::magnetic_textures::*,
    types::{AppState, SessionStateResponse},
};

fn lane(snapshot: &SessionStateResponse) -> Result<TextureExecutionProvenanceV2, String> {
    let s = &snapshot.session;
    let field = field_quantity_revision(snapshot, "m").max(1);
    let fem = !is_fdm_snapshot(snapshot);
    Ok(TextureExecutionProvenanceV2 {
        requested_execution: TextureExecutionLaneProvenanceV2 {
            backend: s.requested_backend.clone(),
            device: s.requested_device.clone(),
            precision: s.requested_precision.clone(),
            mode: s.requested_mode.clone(),
            lossy_fallback_used: false,
        },
        resolved_execution: TextureExecutionLaneProvenanceV2 {
            backend: s
                .resolved_backend
                .clone()
                .ok_or("Missing resolved backend")?,
            device: s.resolved_device.clone().ok_or("Missing resolved device")?,
            precision: s
                .resolved_precision
                .clone()
                .ok_or("Missing resolved precision")?,
            mode: s.resolved_mode.clone().ok_or("Missing resolved mode")?,
            lossy_fallback_used: s.resolved_fallback.is_some(),
        },
        requested_analysis_device: TextureAnalysisDeviceV2::Cpu,
        resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
        discretization: if fem { "fem_tet4_p1" } else { "fdm" }.into(),
        field_revision: Some(field.to_string()),
        mesh_revision: fem.then(|| snapshot.mesh_revision.max(1).to_string()),
        domain_generation_id: Some(domain_generation_id(snapshot).to_string()),
        python_script: None,
    })
}

fn make_frame(
    snapshot: &SessionStateResponse,
    sub: &LiveTextureSubscriptionResourceV2,
    output: &Value,
    sequence: u64,
    segment: u64,
    segment_break: bool,
) -> Result<LiveTextureFrameResourceV2, String> {
    let step = &snapshot
        .live_state
        .as_ref()
        .ok_or("Missing live state")?
        .latest_step;
    let support = &output["support"];
    let plane = support["plane"].as_str().ok_or("Missing support plane")?;
    let axes: [bool; 2] =
        serde_json::from_value(support["periodic_axes"].clone()).map_err(|e| e.to_string())?;
    let periodic_axes = match plane {
        "xy" => [axes[0], axes[1], false],
        "xz" => [axes[0], false, axes[1]],
        "yz" => [false, axes[0], axes[1]],
        _ => return Err("Invalid support plane".into()),
    };
    let support = TextureSupportSummaryV2 {
        object_id: sub.object_id.clone(),
        plane: serde_json::from_value(support["plane"].clone()).map_err(|e| e.to_string())?,
        slice_mode: sub.support.slice_mode,
        slice_coordinate_m: support["slice_coordinate_m"].as_f64(),
        layer_index: support["layer_index"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        u_axis: serde_json::from_value(support["u_axis"].clone()).map_err(|e| e.to_string())?,
        v_axis: serde_json::from_value(support["v_axis"].clone()).map_err(|e| e.to_string())?,
        normal: serde_json::from_value(support["normal_axis"].clone())
            .map_err(|e| e.to_string())?,
        discretization: support["discretization"]
            .as_str()
            .ok_or("Missing discretization")?
            .into(),
        method_id: support["method_id"]
            .as_str()
            .ok_or("Missing support method")?
            .into(),
        periodic_axes,
        roi_bounds_m: sub.support.roi_bounds_m,
    };
    let mut tracks: Vec<TextureTrackSampleSummaryV2> =
        serde_json::from_value(output["track_samples"].clone()).map_err(|e| e.to_string())?;
    let frame_id = format!("{}-f{sequence:06}", sub.monitor_id);
    for track in &mut tracks {
        track.frame_id.clone_from(&frame_id);
        track.sequence = sequence;
    }
    let field = field_quantity_revision(snapshot, "m").max(1);
    let fem = !is_fdm_snapshot(snapshot);
    let mut provenance = lane(snapshot)?;
    provenance.requested_analysis_device = sub.requested_analysis_device;
    Ok(LiveTextureFrameResourceV2 {
        schema_version: TEXTURE_FRAME_SCHEMA_V1.into(),
        monitor_id: sub.monitor_id.clone(),
        frame_id,
        sequence,
        segment_id: segment,
        segment_break,
        source_step: step.step,
        source_time_s: step.time,
        time_kind: "physical_time".into(),
        session_id: sub.session_id.clone(),
        session_epoch: sub.session_epoch,
        field_revision: Some(field),
        mesh_revision: fem.then(|| snapshot.mesh_revision.max(1)),
        domain_generation_id: domain_generation_id(snapshot).to_string(),
        support,
        q_total: output["q_total"].as_f64(),
        q_unassigned_residual: output["q_unassigned_residual"].as_f64(),
        detections: serde_json::from_value(output["detections"].clone())
            .map_err(|e| e.to_string())?,
        track_samples: tracks,
        events: serde_json::from_value(output["events"].clone()).map_err(|e| e.to_string())?,
        overlay_block_id: None,
        field_available: true,
        provenance,
        warnings: serde_json::from_value(output["warnings"].clone()).unwrap_or_default(),
    })
}

/// Keep each subscription's checkpoint private and stop it at the session fence.
pub(crate) fn start_subscription(state: Arc<AppState>, sub: LiveTextureSubscriptionResourceV2) {
    tokio::spawn(async move {
        let mut sequence = 0u64;
        let mut segment = 1u64;
        let mut checkpoint = None;
        let mut python_worker: Option<LiveTextureProcess> = None;
        let mut last_time: Option<f64> = None;
        let mut next_due: Option<f64> = None;
        let mut last_domain: Option<String> = None;
        let mut native_cursor: Option<(String, u64)> = None;
        let mut demand_run: Option<String> = None;
        let mut ticker = tokio::time::interval(Duration::from_millis(50));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if !state
                .live_textures
                .subscription_is_active(&sub.subscription_id)
            {
                break;
            }
            let Ok(context) = crate::capture_current_live_request_context(&state).await else {
                break;
            };
            if context.session_id != sub.session_id || context.session_epoch != sub.session_epoch {
                break;
            }
            let Some(mut snapshot) = state.current_live_state.read().await.clone() else {
                continue;
            };

            let mut authored_config = None;
            // Managed runs use the accepted-worker spool, never the coalesced
            // viewport field. A local imported snapshot has no worker stream.
            if state.submit_store_root.is_some() {
                let root = state.submit_store_root.clone().unwrap();
                // Compute may allocate a new run after the subscription was
                // created. Reattach demand when that run directory appears.
                if demand_run.as_deref() != Some(snapshot.session.run_id.as_str()) {
                    let current_run = snapshot.session.run_id.clone();
                    let previous = demand_run.take();
                    let demand = state
                        .live_textures
                        .demanded_intervals(&sub.session_id, sub.session_epoch);
                    let demand_root = root.clone();
                    let next_run = current_run.clone();
                    let written = tokio::task::spawn_blocking(move || {
                        if let Some(previous) = previous {
                            let _ = crate::accepted_texture_spool::write_demand(
                                &demand_root,
                                &previous,
                                vec![],
                            );
                        }
                        crate::accepted_texture_spool::write_demand(&demand_root, &next_run, demand)
                    })
                    .await;
                    match written {
                        Ok(Ok(true)) => demand_run = Some(current_run),
                        Ok(Ok(false)) => {}
                        Ok(Err(error)) => state.live_textures.record_live_fault(
                            &sub.subscription_id,
                            format!("Publish texture demand: {error:#}"),
                        ),
                        Err(error) => state
                            .live_textures
                            .record_live_fault(&sub.subscription_id, error.to_string()),
                    }
                }
                let run_id = snapshot.session.run_id.clone();
                let monitor = sub.monitor_id.clone();
                let stage = sub.stage_id.clone();
                let registered = state
                    .live_textures
                    .accepted_stream(&sub.session_id, sub.session_epoch);
                let after_cursor = native_cursor.clone();
                let not_before = sub.start_source_time_s;
                let read = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let authored = crate::accepted_texture_spool::authored_streams(&root, &run_id)?;
                    let mut matches = authored
                        .into_iter()
                        .filter(|(_, id, monitors, _)| {
                            stage.as_ref().is_none_or(|s| s == &id.stage_id)
                                && monitors.iter().any(|m| m.monitor_id == monitor)
                        })
                        .collect::<Vec<_>>();
                    if matches.len() > 1 {
                        anyhow::bail!("ambiguous authored texture monitor");
                    }
                    let (dir, id, monitor_config) = if let Some((dir, id, monitors, _)) =
                        matches.pop()
                    {
                        let config = monitors
                            .iter()
                            .find(|m| m.monitor_id == monitor)
                            .and_then(|m| m.config.clone());
                        (dir, id, config)
                    } else if let Some((dir, header)) = registered {
                        let id = crate::accepted_texture_spool::TextureStreamIdentity::from_header(
                            &header,
                        );
                        if stage.as_ref().is_some_and(|s| s != &id.stage_id) {
                            return Ok(None);
                        }
                        (dir, id, None)
                    } else {
                        return Ok(None);
                    };
                    let attempt =
                        format!("{}:{}:{}", id.task_id, id.attempt_id, id.ownership_epoch);
                    let after = after_cursor
                        .as_ref()
                        .filter(|(id, _)| id == &attempt)
                        .map(|(_, seq)| *seq);
                    let (sample, fault) = crate::accepted_texture_spool::read_next_sample(
                        &dir, &id, &monitor, after, not_before,
                    )?;
                    Ok(Some((attempt, id, sample, fault, monitor_config)))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| format!("{e:#}")));
                let (attempt, identity, sample, fault, monitor_config) = match read {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(error) => {
                        state
                            .live_textures
                            .record_live_fault(&sub.subscription_id, error);
                        continue;
                    }
                };
                authored_config = monitor_config;
                let Some((reference, values)) = sample else {
                    if let Some(error) = fault {
                        state
                            .live_textures
                            .record_live_fault(&sub.subscription_id, error);
                    }
                    continue;
                };
                let gap = native_cursor.as_ref().and_then(|(id, seq)| {
                    (id == &attempt && reference.sequence > seq.saturating_add(1))
                        .then(|| reference.sequence - seq - 1)
                });
                let new_attempt = native_cursor.as_ref().is_some_and(|(id, _)| id != &attempt);
                native_cursor = Some((attempt, reference.sequence));
                if gap.is_some() || new_attempt {
                    checkpoint = None;
                    segment += 1;
                    if new_attempt {
                        last_time = None;
                        next_due = None;
                    }
                    if let Some(count) = gap {
                        state
                            .live_textures
                            .record_live_gap(&sub.subscription_id, count);
                    }
                }
                // Reopened completed runs must use the exact same physical
                // layout as the worker that recorded the samples.
                let Some(plan) = snapshot.metadata.as_ref().and_then(|m| m.execution_plan()) else {
                    state.live_textures.record_live_fault(
                        &sub.subscription_id,
                        "Accepted texture execution plan is unavailable".into(),
                    );
                    continue;
                };
                if identity.space_fingerprint.as_ref().is_some_and(|fp| {
                    crate::accepted_study_worker::accepted_texture_layout_fingerprint(&plan)
                        .as_ref()
                        != Some(fp)
                }) {
                    state.live_textures.record_live_fault(
                        &sub.subscription_id,
                        "Accepted texture layout differs from the current plan".into(),
                    );
                    continue;
                }
                let grid = match &plan.backend_plan {
                    fullmag_ir::BackendPlanIR::Fdm(fdm) => fdm.grid.cells,
                    fullmag_ir::BackendPlanIR::Fem(fem) => {
                        [u32::try_from(fem.mesh.nodes.len()).unwrap_or(0), 1, 1]
                    }
                    _ => {
                        state.live_textures.record_live_fault(
                            &sub.subscription_id,
                            "Unsupported accepted texture layout".into(),
                        );
                        continue;
                    }
                };
                if snapshot.live_state.is_none() {
                    let restored = serde_json::from_value(serde_json::json!({
                        "status": "completed", "updated_at_unix_ms": 0,
                        "latest_step": {
                            "kind": "physical_observation", "step": reference.source_step,
                            "time": reference.time_s, "dt": 0.0, "e_ex": 0.0, "e_demag": 0.0,
                            "e_ext": 0.0, "e_total": 0.0, "max_dm_dt": 0.0, "max_h_eff": 0.0,
                            "wall_time_ns": 0, "grid": grid, "finished": false
                        }
                    }));
                    let Ok(live) = restored else {
                        state.live_textures.record_live_fault(
                            &sub.subscription_id,
                            "Cannot restore accepted texture frame".into(),
                        );
                        continue;
                    };
                    snapshot.live_state = Some(live);
                }
                let Some(live) = snapshot.live_state.as_mut() else {
                    continue;
                };
                live.latest_step.grid = grid;
                live.latest_step.step = reference.source_step;
                live.latest_step.time = reference.time_s;
                live.latest_step.kind = fullmag_quantities::StepDataKind::PhysicalObservation;
                live.latest_step.solver_progress = None;
                live.latest_step.magnetization = Some(values);
            }
            let Some(step) = snapshot.live_state.as_ref().map(|s| &s.latest_step) else {
                continue;
            };
            if !step.is_physical_observation() || !step.time.is_finite() || step.time < 0.0 {
                continue;
            }
            let tolerance = (sub.every_s * 1.0e-6).min(1.0e-18);
            if next_due.is_some_and(|t| step.time + tolerance < t) {
                continue;
            }
            if crate::session::qualified_live_magnetization(&snapshot).is_none() {
                continue;
            }
            let domain = domain_generation_id(&snapshot).to_string();
            let changed = last_domain.as_ref().is_some_and(|d| d != &domain)
                || last_time.is_some_and(|t| step.time <= t);
            if changed {
                checkpoint = None;
                segment += 1;
            }
            let mut input =
                match resolve_live_texture_input(&snapshot, &sub.object_id, &sub.support) {
                    Ok(input) => input,
                    Err(error) => {
                        state
                            .live_textures
                            .record_live_fault(&sub.subscription_id, error.to_string());
                        last_time = Some(step.time);
                        continue;
                    }
                };
            input["session_id"] = json!(sub.session_id);
            input["session_epoch"] = json!(sub.session_epoch);
            input["monitor_id"] = json!(sub.monitor_id);
            input["stage_id"] = json!(sub.stage_id);
            input["sequence"] = json!(sequence);
            input["texture_family"] = json!(sub.texture_family);
            input["monitor_config"] = json!(authored_config);
            input["storage_policy"] = json!(sub.storage_policy);
            input["mesh_revision"] = if is_fdm_snapshot(&snapshot) {
                Value::Null
            } else {
                json!(snapshot.mesh_revision.max(1))
            };
            let root = state.repo_root.clone();
            let saved = checkpoint.clone();
            let analysis_id = sub.subscription_id.clone();
            let mut process = python_worker.take();
            let cancel_state = state.clone();
            let cancel_sub = sub.subscription_id.clone();
            let cancel_epoch = sub.session_epoch;
            let result = tokio::task::spawn_blocking(move || {
                let result = (|| {
                    if process.is_none() {
                        process = Some(LiveTextureProcess::spawn(&root)?);
                    }
                    process.as_mut().expect("worker initialized").run(
                        input,
                        saved,
                        &analysis_id,
                        sequence,
                        || {
                            !cancel_state
                                .live_textures
                                .subscription_is_active(&cancel_sub)
                                || cancel_state
                                    .current_live_session_epoch
                                    .load(Ordering::Acquire)
                                    != cancel_epoch
                        },
                    )
                })();
                if result.is_err() {
                    process = None;
                }
                (process, result)
            })
            .await;
            let result = match result {
                Ok((process, result)) => {
                    python_worker = process;
                    result
                }
                Err(error) => Err(error.to_string()),
            };
            let Ok(current) = crate::capture_current_live_request_context(&state).await else {
                break;
            };
            if current.session_id != sub.session_id
                || current.session_epoch != sub.session_epoch
                || !state
                    .live_textures
                    .subscription_is_active(&sub.subscription_id)
            {
                break;
            }
            match result.and_then(|out| {
                make_frame(
                    &snapshot,
                    &sub,
                    &out,
                    sequence,
                    segment,
                    changed || segment > 1 && checkpoint.is_none(),
                )
                .map(|frame| (out, frame))
            }) {
                Ok((out, frame)) => {
                    checkpoint = Some(out["state"].clone());
                    state
                        .live_textures
                        .publish_frame(&sub.subscription_id, frame);
                    sequence += 1;
                    last_domain = Some(domain);
                }
                Err(error) => {
                    checkpoint = None;
                    segment += 1;
                    state
                        .live_textures
                        .record_live_fault(&sub.subscription_id, error);
                }
            }
            let due = next_due.unwrap_or(step.time);
            let next = due
                + (((step.time + tolerance - due) / sub.every_s)
                    .floor()
                    .max(0.0)
                    + 1.0)
                    * sub.every_s;
            next_due = Some(if next > step.time + tolerance {
                next
            } else {
                f64::INFINITY
            });
            last_time = Some(step.time);
        }

        // A superseded session cannot delete its old subscription through the
        // public API. Release its resources using the original owner fence.
        let removed = state
            .live_textures
            .delete_subscription(&sub.subscription_id, &sub.session_id, sub.session_epoch)
            .is_ok();
        if removed {
            if let (Some(root), Some(run)) = (state.submit_store_root.clone(), demand_run) {
                let current = state.current_live_state.read().await.clone();
                let demand = match current {
                    Some(snapshot) if snapshot.session.run_id == run => {
                        let epoch = state.current_live_session_epoch.load(Ordering::Acquire);
                        state
                            .live_textures
                            .demanded_intervals(&snapshot.session.session_id, epoch)
                    }
                    _ => Vec::new(),
                };
                let _ = tokio::task::spawn_blocking(move || {
                    crate::accepted_texture_spool::write_demand(&root, &run, demand)
                })
                .await;
            }
        }
    });
}
