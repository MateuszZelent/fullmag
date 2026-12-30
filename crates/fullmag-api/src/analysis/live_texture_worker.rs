//! Session-scoped causal texture analysis. Source geometry is resolved from the
//! active execution plan and the same Python tracker is used for replay.

use std::{
    sync::{atomic::Ordering, Arc, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use serde_json::{json, Value};

use crate::{
    analysis::{
        live_texture_input::resolve_live_texture_metadata, live_texture_process::LiveTextureProcess,
    },
    router_v2::handlers::{
        data::field_resolution::is_fdm_snapshot,
        sessions::status::{domain_generation_id, field_quantity_revision},
    },
    schemas::magnetic_textures::*,
    types::{AppState, SessionStateResponse},
};

// Only idle prewarming is limited here. A worker that starts processing
// releases its warmup slot and follows the existing supervisor lifecycle.
const TEXTURE_WARMUP_SLOTS: usize = 2;
const TEXTURE_WARMUP_TTL: Duration = Duration::from_secs(10);

fn texture_warmup_slots() -> &'static Arc<Semaphore> {
    static SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SLOTS.get_or_init(|| Arc::new(Semaphore::new(TEXTURE_WARMUP_SLOTS)))
}

#[derive(Default)]
struct TextureWarmup {
    attempted: Option<(String, bool)>,
    slot: Option<(OwnedSemaphorePermit, Instant)>,
    processing_started: bool,
}

impl TextureWarmup {
    fn reserve(&mut self, slots: &Arc<Semaphore>, run: &str, busy: bool, now: Instant) -> bool {
        if self.processing_started || self.slot.is_some()
            || self.attempted.as_ref().is_some_and(|(id, was_busy)| id == run && *was_busy == busy)
        {
            return false;
        }
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            return false;
        };
        self.attempted = Some((run.to_owned(), busy));
        self.slot = Some((slot, now + TEXTURE_WARMUP_TTL));
        true
    }

    fn expire(&mut self, now: Instant) -> bool {
        if self.slot.as_ref().is_some_and(|(_, deadline)| now >= *deadline) {
            self.slot = None;
            return true;
        }
        false
    }

    fn release(&mut self) {
        self.slot = None;
    }

    fn start_processing(&mut self) {
        self.processing_started = true;
        self.release();
    }
}

/// One immutable object and support per subscription. SharedJson clones
/// retain their version until the execution metadata is changed. Keep only
/// the compact, checked FDM geometry, never a field or a full execution plan.
#[derive(Default)]
struct TextureGeometryCache {
    layout: Option<(u64, String)>,
    fdm: Option<CachedFdmGeometry>,
}

struct CachedFdmGeometry {
    version: u64,
    grid: [u32; 3],
    object_id: String,
    support: TextureSupportRequestV2,
    input: Value,
}

impl TextureGeometryCache {
    fn matches_layout(
        &mut self, version: u64, expected: &str, compute: impl FnOnce() -> Option<String>,
    ) -> bool {
        if let Some((cached, digest)) = &self.layout {
            if *cached == version {
                return digest == expected;
            }
        }
        let Some(digest) = compute() else { return false };
        let matches = digest == expected;
        self.layout = Some((version, digest));
        matches
    }

    fn metadata(
        &mut self, snapshot: &SessionStateResponse, object_id: &str,
        support: &TextureSupportRequestV2,
    ) -> Result<Value, crate::error::ApiError> {
        let version = snapshot.metadata.as_ref().map(|m| m.version());
        let Some(version) = version.filter(|_| is_fdm_snapshot(snapshot)) else {
            return resolve_live_texture_metadata(snapshot, object_id, support);
        };
        let Some((values, grid, step)) = crate::session::qualified_live_magnetization(snapshot) else {
            return resolve_live_texture_metadata(snapshot, object_id, support);
        };
        if let Some(cached) = &self.fdm {
            if cached.version == version && cached.grid == grid && cached.object_id == object_id
                && &cached.support == support && values.iter().all(|v| v.is_finite())
            {
                // Qualification above checks shape, physical time and field
                // origin on every frame, including a reused topology.
                let mut input = cached.input.clone();
                input["step"] = json!(step);
                input["time_s"] = json!(snapshot.live_state.as_ref().expect("qualified step").latest_step.time);
                input["field_revision"] = json!(field_quantity_revision(snapshot, "m").max(1));
                return Ok(input);
            }
        }
        let input = resolve_live_texture_metadata(snapshot, object_id, support)?;
        self.fdm = Some(CachedFdmGeometry {
            version, grid, object_id: object_id.to_owned(), support: support.clone(), input: input.clone(),
        });
        Ok(input)
    }
}

fn texture_execution_projected(snapshot: &SessionStateResponse) -> bool {
    let s = &snapshot.session;
    [
        &s.resolved_backend,
        &s.resolved_device,
        &s.resolved_precision,
        &s.resolved_mode,
    ]
    .iter()
    .all(|field| field.as_deref().is_some_and(|value| !value.trim().is_empty()))
}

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
    handoff_unix_ms: Option<u64>,
) -> Result<LiveTextureFrameResourceV2, String> {
    let step = &snapshot
        .live_state
        .as_ref()
        .ok_or("Missing live state")?
        .latest_step;
    let support = &output["support"];
    let axes: [bool; 2] =
        serde_json::from_value(support["periodic_axes"].clone()).map_err(|e| e.to_string())?;
    let u_axis = serde_json::from_value(support["u_axis"].clone()).map_err(|e| e.to_string())?;
    let v_axis = serde_json::from_value(support["v_axis"].clone()).map_err(|e| e.to_string())?;
    let periodic_axes = super::texture_support::texture_periodic_axes(u_axis, v_axis, axes);
    let support = TextureSupportSummaryV2 {
        object_id: sub.object_id.clone(),
        plane: serde_json::from_value(support["plane"].clone()).map_err(|e| e.to_string())?,
        slice_mode: sub.support.slice_mode,
        slice_coordinate_m: support["slice_coordinate_m"].as_f64(),
        layer_index: support["layer_index"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        u_axis,
        v_axis,
        origin_m: serde_json::from_value(support["origin_m"].clone()).map_err(|e| e.to_string())?,
        cell_size_m: serde_json::from_value(support["cell_size_uv_m"].clone()).map_err(|e| e.to_string())?,
        periodic_bounds_uv_m: super::texture_support::texture_periodic_bounds(support),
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
        handoff_unix_ms,
        published_at_unix_ms: None,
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

// The accepted spool can become visible before its execution plan is
// projected into the session. Bound this wait so a broken projection is
// reported instead of silently leaving the monitor idle forever.
const TEXTURE_PLAN_WAIT_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TexturePlanReadiness {
    Ready,
    Waiting,
    Invalid,
    RunFailed,
    TimedOut,
}

fn texture_plan_readiness(
    present: bool,
    decoded: bool,
    runtime_status: &str,
    elapsed: Duration,
) -> TexturePlanReadiness {
    if decoded {
        TexturePlanReadiness::Ready
    } else if present {
        TexturePlanReadiness::Invalid
    } else if matches!(runtime_status, "failed" | "cancelled" | "closed" | "closing") {
        TexturePlanReadiness::RunFailed
    } else if elapsed >= TEXTURE_PLAN_WAIT_LIMIT {
        TexturePlanReadiness::TimedOut
    } else {
        TexturePlanReadiness::Waiting
    }
}

#[derive(Clone, Default)]
struct AcceptedTextureCursor {
    committed: Option<(String, u64)>,
    failed_attempt: Option<String>,
    drain_ready: bool,
}

impl AcceptedTextureCursor {
    fn is_blocked(&self, attempt: &str) -> bool {
        self.failed_attempt.as_deref() == Some(attempt)
    }

    fn acknowledge(&mut self, pending: Option<(String, u64)>) {
        if let Some(pending) = pending {
            self.committed = Some(pending);
            // There may be another retained sample. Poll it immediately,
            // keeping publication and checkpoint updates strictly ordered.
            self.drain_ready = true;
        }
    }

    fn take_drain_ready(&mut self) -> bool {
        std::mem::take(&mut self.drain_ready)
    }
}

// A managed sample is acknowledged only after publication or an intentional
// cadence skip. A failed sample blocks its attempt until a new subscription.
fn report_texture_frame_fault(
    state: &AppState,
    subscription_id: &str,
    failed_attempt: &mut Option<String>,
    attempt: Option<&str>,
    message: String,
) {
    if let Some(attempt) = attempt {
        *failed_attempt = Some(attempt.to_owned());
        state.live_textures.record_live_fault(
            subscription_id,
            format!("{message}; resubscribe to replay the accepted texture stream"),
        );
    } else {
        state.live_textures.record_live_fault(subscription_id, message);
    }
}

// This snapshot is a private clone. The checksum-verified accepted spool,
// not the prepared visual publication, is the authority for this field.
fn install_accepted_texture_step(
    snapshot: &mut SessionStateResponse,
    source_step: u64,
    time_s: f64,
    grid: [u32; 3],
    values: Vec<f64>,
) -> Result<(), String> {
    if snapshot.live_state.is_none() {
        let restored = serde_json::from_value(serde_json::json!({
            "status": "completed", "updated_at_unix_ms": 0,
            "latest_step": {
                "kind": "physical_observation", "step": source_step,
                "time": time_s, "dt": 0.0, "e_ex": 0.0, "e_demag": 0.0,
                "e_ext": 0.0, "e_total": 0.0, "max_dm_dt": 0.0, "max_h_eff": 0.0,
                "wall_time_ns": 0, "grid": grid, "finished": false
            }
        })).map_err(|error| format!("Cannot restore accepted texture frame: {error}"))?;
        snapshot.live_state = Some(restored);
    }
    let live = snapshot.live_state.as_mut().ok_or("Missing accepted texture state")?;
    live.latest_step.grid = grid;
    live.latest_step.step = source_step;
    live.latest_step.time = time_s;
    live.latest_step.kind = fullmag_quantities::StepDataKind::PhysicalObservation;
    live.latest_step.solver_progress = None;
    live.latest_step.magnetization = Some(values);
    // A prepared-state marker would cause qualified_live_magnetization to
    // reject this accepted frame. Do not modify the shared session snapshot.
    snapshot.authored_initial_state = None;
    Ok(())
}

/// Keep each subscription's checkpoint private and stop it at the session fence.
// A time fence belongs to the stream that was active at subscription time.
// A later run or attempt may restart its physical clock at zero.
fn subscription_time_bound(
    initial: Option<&crate::accepted_texture_spool::TextureStreamIdentity>,
    current: &crate::accepted_texture_spool::TextureStreamIdentity,
    start_time: Option<f64>,
    every_s: f64,
) -> Option<f64> {
    let initial = initial?;
    let same_stream = initial.run_id == current.run_id
        && initial.task_id == current.task_id
        && initial.attempt_id == current.attempt_id
        && initial.ownership_epoch == current.ownership_epoch
        && initial.stage_id == current.stage_id;
    if !same_stream {
        return None;
    }
    start_time.filter(|t| t.is_finite() && *t >= 0.0).map(|t| {
        let tolerance = (every_s * 1.0e-6).min(1.0e-18);
        (t - tolerance).max(0.0)
    })
}

pub(crate) fn start_subscription(
    state: Arc<AppState>,
    sub: LiveTextureSubscriptionResourceV2,
    initial_stream: Option<crate::accepted_texture_spool::TextureStreamIdentity>,
) {
    tokio::spawn(async move {
        let mut sequence = 0u64;
        let mut segment = 1u64;
        let mut checkpoint = None;
        let mut python_worker: Option<LiveTextureProcess> = None;
        let mut warmup = TextureWarmup::default();
        let mut geometry = TextureGeometryCache::default();
        let mut last_time: Option<f64> = None;
        let mut next_due: Option<f64> = None;
        let mut last_domain: Option<String> = None;
        let mut cursor = AcceptedTextureCursor::default();
        let mut failed_run: Option<String> = None;
        let mut failed_demand_run: Option<String> = None;
        // The fault is sticky for this attempt. A fresh subscription can
        // replay retained samples after the projection has been repaired.
        let mut pending_plan: Option<(String, Instant, bool)> = None;
        let mut demand_run: Option<String> = None;
        let mut ticker = tokio::time::interval(Duration::from_millis(50));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // The timer is for idle discovery, not a rate limit on an
            // existing backlog. Acknowledgements permit one immediate read.
            if !cursor.take_drain_ready() {
                ticker.tick().await;
            }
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
            if warmup.expire(Instant::now()) {
                python_worker = None;
            }
            let Some(mut snapshot) = state.current_live_state.read().await.clone() else {
                continue;
            };
            // Do not start a child for a superseded owner. Warmup sends no
            // field data; normal frame qualification and fencing still apply.
            if snapshot.session.session_id != sub.session_id {
                break;
            }
            if python_worker.is_none()
                && warmup.reserve(texture_warmup_slots(), &snapshot.session.run_id,
                    snapshot.runtime_status.is_busy, Instant::now())
            {
                let root = state.repo_root.clone();
                let spawned = tokio::task::spawn_blocking(move || LiveTextureProcess::spawn(&root)).await;
                if !state.live_textures.subscription_is_active(&sub.subscription_id)
                    || state.current_live_session_epoch.load(Ordering::Acquire) != sub.session_epoch
                {
                    break;
                }
                match spawned {
                    Ok(Ok(process)) => python_worker = Some(process),
                    _ => warmup.release(), // On-demand startup remains available.
                }
            }

            let mut authored_config = None;
            let mut accepted_cursor: Option<(String, u64)> = None;
            let mut handoff_unix_ms = None;
            // Managed runs use the accepted-worker spool, never the coalesced
            // viewport field. A local imported snapshot has no worker stream.
            if state.submit_store_root.is_some() {
                let root = state.submit_store_root.clone().unwrap();
                // Compute may allocate a new run after the subscription was
                // created. Reattach demand when that run directory appears.
                if demand_run.as_deref() != Some(snapshot.session.run_id.as_str())
                    && failed_demand_run.as_deref() != Some(snapshot.session.run_id.as_str())
                {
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
                        Ok(Err(error)) => {
                            failed_demand_run = Some(current_run);
                            state.live_textures.record_live_fault(&sub.subscription_id,
                                format!("Publish texture demand: {error:#}; resubscribe to retry"));
                        }
                        Err(error) => {
                            failed_demand_run = Some(current_run);
                            state.live_textures.record_live_fault(&sub.subscription_id,
                                format!("Publish texture demand: {error}; resubscribe to retry"));
                        }
                    }
                }
                let run_id = snapshot.session.run_id.clone();
                if failed_run.as_deref() == Some(run_id.as_str()) {
                    continue;
                }
                let read_run = run_id.clone();
                let blocked_cursor = cursor.clone();
                let monitor = sub.monitor_id.clone();
                let stage = sub.stage_id.clone();
                let registered = state
                    .live_textures
                    .accepted_stream(&sub.session_id, sub.session_epoch);
                let after_cursor = cursor.committed.clone();
                let initial_stream = initial_stream.clone();
                let start_time = sub.start_source_time_s;
                let every_s = sub.every_s;
                let read = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                    let authored = crate::accepted_texture_spool::authored_streams(&root, &run_id)?;
                    let mut matches = Vec::new();
                    for stream in authored {
                        let (dir, id, monitors, _) = &stream;
                        if !monitors.iter().any(|m| m.monitor_id == monitor) {
                            continue;
                        }
                        if let Some(stage) = stage.as_deref() {
                            if !crate::accepted_texture_spool::stream_targets_stage(dir, id, stage)? {
                                continue;
                            }
                        }
                        matches.push(stream);
                    }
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
                        if let Some(stage) = stage.as_deref() {
                            if !crate::accepted_texture_spool::stream_targets_stage(&dir, &id, stage)? {
                                return Ok(None);
                            }
                        }
                        (dir, id, None)
                    } else {
                        return Ok(None);
                    };
                    let attempt =
                        format!("{}:{}:{}:{}", id.run_id, id.task_id, id.attempt_id, id.ownership_epoch);
                    if blocked_cursor.is_blocked(&attempt) {
                        return Ok(None);
                    }
                    let after = after_cursor
                        .as_ref()
                        .filter(|(id, _)| id == &attempt)
                        .map(|(_, seq)| *seq);
                    // Keep the attempt identity on a failed field read. A new
                    // attempt may succeed while the broken one stays blocked.
                    let not_before = subscription_time_bound(
                        initial_stream.as_ref(), &id, start_time, every_s,
                    );
                    let sample_read = crate::accepted_texture_spool::read_next_sample(
                        &dir, &id, &monitor, after, not_before,
                    );
                    Ok(Some((attempt, id, sample_read, monitor_config)))
                })
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| format!("{e:#}")));
                let (attempt, identity, sample_read, monitor_config) = match read {
                    Ok(Some(value)) => value,
                    Ok(None) => continue,
                    Err(error) => {
                        failed_run = Some(read_run);
                        report_texture_frame_fault(&state, &sub.subscription_id,
                            &mut cursor.failed_attempt, None, format!("{error}; resubscribe to retry"));
                        continue;
                    }
                };
                let (sample, fault) = match sample_read {
                    Ok(value) => value,
                    Err(error) => {
                        report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                            Some(&attempt), format!("Read accepted texture sample: {error:#}"));
                        continue;
                    }
                };
                authored_config = monitor_config;
                let Some((reference, values)) = sample else {
                    if let Some(error) = fault {
                        report_texture_frame_fault(&state, &sub.subscription_id,
                            &mut cursor.failed_attempt, Some(&attempt), error);
                    }
                    continue;
                };
                if pending_plan.as_ref().is_some_and(|(id, _, faulted)| id == &attempt && *faulted) {
                    continue;
                }
                // Do not advance the spool cursor until the matching
                // execution plan and the actual engine have both been projected.
                // The worker can commit t=0 before the runtime capabilities
                // arrive. Never infer the resolved lane from requested intent.
                let plan = snapshot.metadata.as_ref().and_then(|m| m.execution_plan());
                let projected = texture_execution_projected(&snapshot);
                if plan.is_none() || !projected {
                    let present = snapshot.metadata.as_ref()
                        .and_then(|m| m.get("execution_plan"))
                        .is_some_and(|value| !value.is_null());
                    let waiting = pending_plan.get_or_insert_with(|| (attempt.clone(), Instant::now(), false));
                    if waiting.0 != attempt {
                        *waiting = (attempt.clone(), Instant::now(), false);
                    }
                    let status = crate::session::effective_runtime_status_code(&snapshot);
                    let readiness = texture_plan_readiness(present && plan.is_none(), false, &status, waiting.1.elapsed());
                    let error = match readiness {
                        TexturePlanReadiness::Waiting => continue,
                        TexturePlanReadiness::Invalid => "Accepted texture execution plan is invalid",
                        TexturePlanReadiness::RunFailed => "Run failed or closed before the texture execution plan became available",
                        TexturePlanReadiness::TimedOut if plan.is_some() => "Timed out waiting for the resolved texture execution backend, device, precision and mode; resubscribe after the runtime is projected",
                        TexturePlanReadiness::TimedOut => "Timed out waiting for the accepted texture execution plan; resubscribe after preparation succeeds",
                        TexturePlanReadiness::Ready => unreachable!(),
                    };
                    waiting.2 = true;
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        Some(&attempt), error.into());
                    continue;
                }
                pending_plan = None;
                let plan = plan.expect("execution plan checked above");
                let gap = cursor.committed.as_ref().and_then(|(id, seq)| {
                    (id == &attempt && reference.sequence > seq.saturating_add(1))
                        .then(|| reference.sequence - seq - 1)
                });
                let new_attempt = cursor.committed.as_ref().is_some_and(|(id, _)| id != &attempt);
                accepted_cursor = Some((attempt.clone(), reference.sequence));
                handoff_unix_ms = reference.handoff_unix_ms;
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
                if identity.space_fingerprint.as_ref().is_some_and(|fp| {
                    let metadata = snapshot.metadata.as_ref().expect("plan has metadata");
                    !geometry.matches_layout(metadata.version(), fp, || {
                        crate::accepted_study_worker::accepted_texture_layout_fingerprint(&plan)
                    })
                }) {
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        Some(&attempt), "Accepted texture layout differs from the current plan".into());
                    continue;
                }
                let grid = match &plan.backend_plan {
                    fullmag_ir::BackendPlanIR::Fdm(fdm) => fdm.grid.cells,
                    fullmag_ir::BackendPlanIR::Fem(fem) => {
                        [u32::try_from(fem.mesh.nodes.len()).unwrap_or(0), 1, 1]
                    }
                    _ => {
                        report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                            Some(&attempt), "Unsupported accepted texture layout".into());
                        continue;
                    }
                };
                if let Err(error) = install_accepted_texture_step(
                    &mut snapshot, reference.source_step, reference.time_s, grid, values,
                ) {
                    report_texture_frame_fault(&state, &sub.subscription_id,
                        &mut cursor.failed_attempt, Some(&attempt), error);
                    continue;
                }
            }
            let snapshot = Arc::new(snapshot);
            let Some(step) = snapshot.live_state.as_ref().map(|s| &s.latest_step) else {
                if let Some((attempt, _)) = accepted_cursor.as_ref() {
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        Some(attempt), "Missing accepted texture state".into());
                }
                continue;
            };
            if !step.is_physical_observation() || !step.time.is_finite() || step.time < 0.0 {
                if let Some((attempt, _)) = accepted_cursor.as_ref() {
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        Some(attempt), "Invalid accepted texture physical clock".into());
                }
                continue;
            }
            let tolerance = (sub.every_s * 1.0e-6).min(1.0e-18);
            if next_due.is_some_and(|t| step.time + tolerance < t) {
                // A different monitor's cadence can admit a spool sample.
                cursor.acknowledge(accepted_cursor);
                continue;
            }
            if crate::session::qualified_live_magnetization(&snapshot).is_none() {
                if let Some((attempt, _)) = accepted_cursor.as_ref() {
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        Some(attempt), "Accepted texture magnetization failed qualification".into());
                }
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
                match geometry.metadata(&snapshot, &sub.object_id, &sub.support) {
                    Ok(input) => input,
                    Err(error) => {
                        report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                            accepted_cursor.as_ref().map(|(attempt, _)| attempt.as_str()),
                            error.to_string());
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
            // Reuse the same child, releasing only its idle warmup slot.
            warmup.start_processing();
            let mut process = python_worker.take();
            let cancel_state = state.clone();
            let cancel_sub = sub.subscription_id.clone();
            let cancel_epoch = sub.session_epoch;
            let process_snapshot = Arc::clone(&snapshot);
            let result = tokio::task::spawn_blocking(move || {
                let result = (|| {
                    let (magnetization, _, _) = crate::session::qualified_live_magnetization(&process_snapshot)
                        .ok_or("Live magnetization is no longer qualified")?;
                    if process.is_none() {
                        process = Some(LiveTextureProcess::spawn(&root)?);
                    }
                    process.as_mut().expect("worker initialized").run_binary(
                        input,
                        magnetization,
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
                    handoff_unix_ms,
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
                    cursor.acknowledge(accepted_cursor);
                }
                Err(error) => {
                    checkpoint = None;
                    segment += 1;
                    report_texture_frame_fault(&state, &sub.subscription_id, &mut cursor.failed_attempt,
                        accepted_cursor.as_ref().map(|(attempt, _)| attempt.as_str()), error);
                    if accepted_cursor.is_some() {
                        continue;
                    }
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

#[cfg(test)]
mod texture_warmup_tests {
    use super::*;

    #[test]
    fn idle_workers_are_bounded_expire_and_do_not_restart_until_transition() {
        let slots = Arc::new(Semaphore::new(1));
        let now = Instant::now();
        let mut first = TextureWarmup::default();
        let mut second = TextureWarmup::default();
        assert!(first.reserve(&slots, "run-a", false, now));
        assert!(!second.reserve(&slots, "run-b", false, now));
        assert!(!first.expire(now + TEXTURE_WARMUP_TTL - Duration::from_millis(1)));
        assert!(first.expire(now + TEXTURE_WARMUP_TTL));
        assert!(!first.reserve(&slots, "run-a", false, now + TEXTURE_WARMUP_TTL));
        assert!(second.reserve(&slots, "run-b", false, now + TEXTURE_WARMUP_TTL));
        second.start_processing();
        assert!(!second.reserve(&slots, "run-c", true, now + TEXTURE_WARMUP_TTL));
        assert!(first.reserve(&slots, "run-a", true, now + TEXTURE_WARMUP_TTL));
    }

    #[test]
    fn failed_warmup_releases_slot_without_retrying_same_phase() {
        let slots = Arc::new(Semaphore::new(1));
        let mut warmup = TextureWarmup::default();
        let now = Instant::now();
        assert!(warmup.reserve(&slots, "run", false, now));
        warmup.release();
        assert_eq!(slots.available_permits(), 1);
        assert!(!warmup.reserve(&slots, "run", false, now));
        assert!(warmup.reserve(&slots, "next-run", false, now));
    }
}

#[cfg(test)]
mod texture_plan_readiness_tests {
    use super::*;

    #[test]
    fn texture_monitor_waits_for_resolved_execution_after_the_plan_is_ready() {
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(json!({"session_id": "test-session"})).unwrap();
        let mut current = crate::session::default_current_live_state(&request);
        current.session.requested_backend = "fdm".into();
        current.session.requested_device = "auto".into();
        current.session.resolved_backend = None;
        current.session.resolved_device = None;
        current.session.resolved_precision = None;
        current.session.resolved_mode = None;
        assert!(!texture_execution_projected(&current));
        current.session.resolved_backend = Some("fdm".into());
        current.session.resolved_device = Some("gpu".into());
        assert!(!texture_execution_projected(&current));
        current.session.resolved_precision = Some("double".into());
        current.session.resolved_mode = Some(" ".into());
        assert!(!texture_execution_projected(&current));
        current.session.resolved_mode = Some("strict".into());
        assert!(texture_execution_projected(&current));
        let provenance = lane(&current).unwrap();
        assert_eq!(provenance.requested_execution.device, "auto");
        assert_eq!(provenance.resolved_execution.device, "gpu");
    }

    #[test]
    fn missing_projection_waits_but_invalid_failed_and_timed_out_plans_are_reported() {
        let early = Duration::from_millis(10);
        assert_eq!(texture_plan_readiness(false, false, "running", early), TexturePlanReadiness::Waiting);
        assert_eq!(texture_plan_readiness(false, false, "completed", early), TexturePlanReadiness::Waiting);
        assert_eq!(texture_plan_readiness(true, false, "running", early), TexturePlanReadiness::Invalid);
        assert_eq!(texture_plan_readiness(false, false, "failed", early), TexturePlanReadiness::RunFailed);
        assert_eq!(texture_plan_readiness(false, false, "cancelled", early), TexturePlanReadiness::RunFailed);
        assert_eq!(texture_plan_readiness(false, false, "running", TEXTURE_PLAN_WAIT_LIMIT), TexturePlanReadiness::TimedOut);
        assert_eq!(texture_plan_readiness(true, true, "completed", TEXTURE_PLAN_WAIT_LIMIT), TexturePlanReadiness::Ready);
    }
}

#[cfg(test)]
mod accepted_texture_cursor_tests {
    use super::*;

    #[test]
    fn accepted_frame_supersedes_prepared_marker_only_in_private_snapshot() {
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(json!({"session_id": "test-session"})).unwrap();
        let mut current = crate::session::default_current_live_state(&request);
        current.session.requested_backend = "fdm".into();
        let origin = crate::schemas::common::AuthoredInitialStateOrigin {
            preparation_id: "prepare".into(),
            plan_fingerprint: "plan".into(),
            scene_revision: current.scene_document.as_ref().map(|scene| scene.revision).unwrap_or(0),
            initial_state_revision: 1,
            values_sha256: "prepared".into(),
        };
        current.authored_initial_state = Some(
            crate::live_authored_initial_state::AuthoredInitialStatePublication::new(&current, origin, 0.0),
        );
        assert!(crate::live_authored_initial_state::current_publication(&current).is_some());
        assert!(crate::session::qualified_live_magnetization(&current).is_none());
        let mut detached = current.clone();
        install_accepted_texture_step(&mut detached, 0, 0.0, [1, 1, 1], vec![0.0, 0.0, 1.0]).unwrap();
        let (values, grid, step) = crate::session::qualified_live_magnetization(&detached).unwrap();
        assert_eq!(values, &[0.0, 0.0, 1.0]);
        assert_eq!(grid, [1, 1, 1]);
        assert_eq!(step, 0);
        assert!(crate::live_authored_initial_state::current_publication(&current).is_some());
    }

    #[test]
    fn texture_geometry_reuses_only_the_identical_plan_and_updates_each_physical_sample() {
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(json!({"session_id": "test-texture-cache"})).unwrap();
        let mut current = crate::session::default_current_live_state(&request);
        current.session.requested_backend = "fdm".into();
        let mut cert = fullmag_ir::FdmGridCertificateIR::new_with_masks(
            [0.0; 3], [1; 3], [1e-9; 3], 1, 1024, Some(&[true]), &[0],
        ).unwrap().with_object_ids(vec!["film".into()]);
        cert.magnetic_object_id = Some("film".into());
        current.metadata = Some(json!({"execution_plan": {"backend_plan": {
            "kind":"fdm", "grid_certificate":cert, "active_mask":[true], "region_mask":[0],
        }}}).into());
        let support = TextureSupportRequestV2::default();
        let mut cache = TextureGeometryCache::default();
        install_accepted_texture_step(&mut current, 0, 0.0, [1; 3], vec![0.0, 0.0, 1.0]).unwrap();
        let first = cache.metadata(&current, "film", &support).unwrap();
        assert!(first.get("latest_magnetization").is_none());
        let version = current.metadata.as_ref().unwrap().version();
        assert!(cache.matches_layout(version, "a", || Some("a".into())));
        assert!(!cache.matches_layout(version, "b", || panic!("duplicate layout computation")));
        install_accepted_texture_step(&mut current, 2, 1e-12, [1; 3], vec![1.0, 0.0, 0.0]).unwrap();
        let next = cache.metadata(&current, "film", &support).unwrap();
        assert_eq!(next, resolve_live_texture_metadata(&current, "film", &support).unwrap());
        assert_eq!(next["step"], 2);
        assert_ne!(next["time_s"], first["time_s"]);
        assert!(cache.metadata(&current, "foreign", &support).is_err());
        let other = TextureSupportRequestV2 { layer_index: Some(1), ..support.clone() };
        assert!(cache.metadata(&current, "film", &other).is_err());
        current.metadata.as_mut().unwrap()["execution_plan"]["backend_plan"]["active_mask"] = json!([false]);
        let changed = current.metadata.as_ref().unwrap().version();
        assert!(!cache.matches_layout(changed, "a", || Some("b".into())));
        assert!(cache.metadata(&current, "film", &support).is_err());
    }

    #[test]
    fn acknowledged_samples_drain_once_and_idle_reads_wait() {
        let mut cursor = AcceptedTextureCursor::default();
        assert!(!cursor.take_drain_ready());
        cursor.acknowledge(Some(("run:attempt".into(), 0)));
        assert!(cursor.take_drain_ready());
        // No sample was available on the immediate read.
        assert!(!cursor.take_drain_ready());
        cursor.acknowledge(Some(("run:attempt".into(), 1)));
        assert!(cursor.take_drain_ready());
        cursor.acknowledge(None);
        assert!(!cursor.take_drain_ready());
        assert_eq!(cursor.committed, Some(("run:attempt".into(), 1)));
    }

    #[test]
    fn failed_middle_sample_is_not_acknowledged_or_retried_until_resubscribe() {
        let mut cursor = AcceptedTextureCursor::default();
        cursor.acknowledge(Some(("run:attempt".into(), 0)));
        cursor.failed_attempt = Some("run:attempt".into());
        assert!(cursor.is_blocked("run:attempt"));
        assert_eq!(cursor.committed, Some(("run:attempt".into(), 0)));
        assert!(!cursor.is_blocked("run:next-attempt"));
        assert!(!AcceptedTextureCursor::default().is_blocked("run:attempt"));
    }
}

#[cfg(test)]
mod subscription_time_bound_tests {
    use super::*;
    use crate::accepted_texture_spool::TextureStreamIdentity;

    fn stream() -> TextureStreamIdentity {
        TextureStreamIdentity {
            run_id: "run-a".into(),
            task_id: "task-a".into(),
            attempt_id: "attempt-a".into(),
            ownership_epoch: 1,
            stage_id: "dynamics".into(),
            space_fingerprint: None,
        }
    }

    #[test]
    fn fence_applies_only_to_the_original_stream() {
        let initial = stream();
        let same = stream();
        let t = 2.0e-11;
        let bound = subscription_time_bound(Some(&initial), &same, Some(t), 1.0e-12).unwrap();
        assert!(bound <= t);
        assert!(bound > 0.0);
        for changed in [
            TextureStreamIdentity { run_id: "run-b".into(), ..stream() },
            TextureStreamIdentity { task_id: "task-b".into(), ..stream() },
            TextureStreamIdentity { attempt_id: "attempt-b".into(), ..stream() },
            TextureStreamIdentity { ownership_epoch: 2, ..stream() },
            TextureStreamIdentity { stage_id: "next".into(), ..stream() },
        ] {
            assert_eq!(subscription_time_bound(Some(&initial), &changed, Some(t), 1.0e-12), None);
        }
        assert_eq!(subscription_time_bound(None, &same, Some(t), 1.0e-12), None);
        assert_eq!(subscription_time_bound(Some(&initial), &same, Some(f64::NAN), 1.0e-12), None);
        assert_eq!(subscription_time_bound(Some(&initial), &same, Some(0.0), 1.0e-12), Some(0.0));
    }
}
