//! Supervised Magnetic Textures job runner, SHA-256 result cache, binary `FMTB.v1` block codec,
//! per-session live subscription store, and verified OOXML `.pptx` report publisher.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::schemas::magnetic_textures::*;
use crate::types::{AppState, PythonHelperCancelHandle, SessionStateResponse};

pub const FMTB_CODEC_V1: &str = "FMTB.v1";
const FMTB_MAGIC_V1: &[u8; 8] = b"FMTB.v1\0";
const DEFAULT_JOB_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_MAX_WORKER_STDOUT_BYTES: usize = 32 * 1024 * 1024;
const DEFAULT_MAX_UI_CAPTURE_PNG_BYTES: usize = 16 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

pub fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Hash the complete resolved physical input while excluding only runtime ownership
/// counters. Geometry, masks, selected object, stage, time and magnetization remain bound.
fn portable_live_texture_sha256(snapshot: &serde_json::Value) -> Result<String, ApiError> {
    let object = snapshot.as_object().ok_or_else(|| ApiError::bad_request("Invalid live texture snapshot"))?;
    if !["latest_magnetization", "magnetization"].iter().any(|key|
        object.get(*key).and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty()))
        || !object.contains_key("object_id") || !object.contains_key("kind")
    {
        return Err(ApiError::bad_request("Live texture snapshot lacks physical source evidence"));
    }
    let physical: BTreeMap<&str, &serde_json::Value> = object.iter()
        .filter(|(key, _)| !matches!(key.as_str(),
            "session_id" | "session_epoch" | "scene_revision" | "field_revision" | "mesh_revision"))
        .map(|(key, value)| (key.as_str(), value)).collect();
    struct HashWriter<'a>(&'a mut Sha256);
    impl Write for HashWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let mut digest = Sha256::new();
    digest.update(b"fullmag.live-texture-source.v1\0");
    {
        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, HashWriter(&mut digest));
        serde_json::to_writer(&mut writer, &physical).map_err(|e| ApiError::bad_request(e.to_string()))?;
        writer.flush().map_err(|e| ApiError::bad_request(e.to_string()))?;
    }
    Ok(digest.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Encode an `f64` array into a self-describing `FMTB.v1` binary payload block with embedded SHA-256.
pub fn encode_fmtb_f64_block(
    block_id: impl Into<String>,
    kind: impl Into<String>,
    shape: Vec<u64>,
    units: impl Into<String>,
    values: &[f64],
) -> (TextureBinaryBlockDescriptorV2, Vec<u8>) {
    let mut raw_payload = Vec::with_capacity(values.len() * 8);
    for &val in values {
        raw_payload.extend_from_slice(&val.to_le_bytes());
    }
    let payload_digest = Sha256::digest(&raw_payload);
    let ndim = u32::try_from(shape.len()).unwrap_or(1);

    let header_len = 8 + 4 + 4 + (shape.len() * 8) + 32;
    let mut encoded = Vec::with_capacity(header_len + raw_payload.len());
    encoded.extend_from_slice(FMTB_MAGIC_V1);
    encoded.extend_from_slice(&1u32.to_le_bytes()); // dtype 1 = float64_le
    encoded.extend_from_slice(&ndim.to_le_bytes());
    for &dim in &shape {
        encoded.extend_from_slice(&dim.to_le_bytes());
    }
    encoded.extend_from_slice(&payload_digest);
    encoded.extend_from_slice(&raw_payload);

    let sha256 = sha256_hex_bytes(&encoded);
    let descriptor = TextureBinaryBlockDescriptorV2 {
        block_id: block_id.into(),
        kind: kind.into(),
        codec: FMTB_CODEC_V1.to_string(),
        dtype: "float64_le".to_string(),
        shape,
        units: units.into(),
        byte_length: encoded.len() as u64,
        sha256,
    };
    (descriptor, encoded)
}

/// Per-session live texture monitor & subscription store isolated inside `LiveSessionContext`.
#[derive(Debug)]
pub struct LiveSessionTexturesStore {
    revision: AtomicU64,
    revision_tx: tokio::sync::watch::Sender<u64>,
    realtime_started: AtomicBool,
    next_subscription_seq: AtomicU64,
    inner: RwLock<LiveSessionTexturesInner>,
}

#[derive(Debug, Default)]
struct LiveSessionTexturesInner {
    subscriptions: BTreeMap<String, LiveTextureSubscriptionResourceV2>,
    idempotency_map: BTreeMap<(String, u64, String), String>,
    frames: BTreeMap<(String, String), LiveTextureFrameResourceV2>,
    latest_frame_by_monitor: BTreeMap<String, String>,
    monitor_runtime: BTreeMap<String, LiveMonitorRuntimeCounters>,
    accepted_streams: BTreeMap<
        (String, u64),
        (
            PathBuf,
            crate::accepted_study_worker::AcceptedLiveObservationHeader,
        ),
    >,
}

#[derive(Debug, Clone, Default)]
pub struct LiveMonitorRuntimeCounters {
    pub lag_frames: u64,
    pub lag_s: f64,
    pub dropped_frame_count: u64,
    pub gap_count: u64,
    pub active_track_count: u32,
    pub segment_id: u64,
    pub status: Option<LiveTextureMonitorStatusV2>,
    pub warnings: Vec<String>,
}

impl Default for LiveSessionTexturesStore {
    fn default() -> Self {
        Self {
            revision: AtomicU64::new(1),
            revision_tx: tokio::sync::watch::channel(1).0,
            realtime_started: AtomicBool::new(false),
            next_subscription_seq: AtomicU64::new(1),
            inner: RwLock::new(LiveSessionTexturesInner::default()),
        }
    }
}

impl LiveSessionTexturesStore {
    pub fn current_revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn bump_revision(&self) -> u64 {
        let revision = self.revision.fetch_add(1, Ordering::AcqRel) + 1;
        // Concurrent writers may reach the notification channel out of order.
        self.revision_tx.send_if_modified(|current| {
            if *current >= revision {
                return false;
            }
            *current = revision;
            true
        });
        revision
    }

    pub(crate) fn subscribe_revisions(&self) -> tokio::sync::watch::Receiver<u64> {
        self.revision_tx.subscribe()
    }

    pub(crate) fn claim_realtime_listener(&self) -> bool {
        !self.realtime_started.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn release_realtime_listener(&self) {
        self.realtime_started.store(false, Ordering::Release);
    }

    pub fn create_subscription(
        &self,
        session_id: &str,
        session_epoch: u64,
        snapshot: &SessionStateResponse,
        req: CreateTextureSubscriptionRequestV2,
    ) -> Result<(LiveTextureSubscriptionResourceV2, bool), ApiError> {
        if req.analysis_device == TextureAnalysisDeviceV2::Gpu {
            return Err(ApiError::unprocessable_with_code(
                "unsupported_analysis_device_gpu",
                "Magnetic Textures v1 executes analysis on CPU; forced analysis_device='gpu' is rejected without silent fallback",
            ));
        }

        let scene = snapshot
            .scene_document
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no authoring scene in current session"))?;
        if let Some(expected_rev) = req.expected_scene_revision {
            if expected_rev != scene.revision {
                return Err(ApiError::conflict_with_code(
                    "scene_revision_conflict",
                    format!(
                        "expected scene_revision {}, but current scene_revision is {}",
                        expected_rev, scene.revision
                    ),
                ));
            }
        }
        let target_obj = scene
            .objects
            .iter()
            .find(|obj| obj.id == req.object_id || obj.name == req.object_id)
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "object_not_found",
                    format!("magnetic object '{}' not found in scene", req.object_id),
                )
            })?;

        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(key) = req
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            if let Some(existing_id) =
                guard
                    .idempotency_map
                    .get(&(session_id.into(), session_epoch, key.to_string()))
            {
                if let Some(existing) = guard.subscriptions.get(existing_id) {
                    return Ok((existing.clone(), false));
                }
            }
        }

        let every_s = req
            .config
            .as_ref()
            .and_then(|v| v.get("every_s"))
            .and_then(serde_json::Value::as_f64)
            .unwrap_or(1.0e-11);
        if !every_s.is_finite() || every_s <= 0.0 {
            return Err(ApiError::unprocessable_with_code(
                "invalid_texture_cadence",
                "Texture sampling interval must be finite and positive",
            ));
        }
        let monitor_id = req
            .monitor_id
            .clone()
            .unwrap_or_else(|| format!("live-monitor-{}", target_obj.id));
        if guard.subscriptions.values().any(|s| {
            s.session_id == session_id
                && s.session_epoch == session_epoch
                && s.monitor_id == monitor_id
        }) {
            return Err(ApiError::conflict_with_code(
                "texture_monitor_already_subscribed",
                "Monitor already has an active subscription",
            ));
        }
        let seq = self.next_subscription_seq.fetch_add(1, Ordering::AcqRel);
        let subscription_id = format!("texsub-{seq:04}");
        let rev = self.bump_revision();
        let latest_step = snapshot.live_state.as_ref().map(|ls| &ls.latest_step);
        let start_step = latest_step.map(|s| s.step);
        let start_time = latest_step.map(|s| s.time);

        let resource = LiveTextureSubscriptionResourceV2 {
            subscription_id: subscription_id.clone(),
            monitor_id: monitor_id.clone(),
            stage_id: req.stage_id,
            storage_policy: req.storage_policy,
            session_id: session_id.to_string(),
            session_epoch,
            object_id: target_obj.id.clone(),
            support: req.support,
            texture_family: req.texture_family,
            requested_analysis_device: req.analysis_device,
            resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
            start_source_step: start_step,
            start_source_time_s: start_time,
            every_s,
            created_at_unix_ms: unix_ms_now(),
            resource_revision: rev,
        };

        if let Some(key) = req
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
        {
            guard.idempotency_map.insert(
                (session_id.into(), session_epoch, key.to_string()),
                subscription_id.clone(),
            );
        }
        guard
            .subscriptions
            .insert(subscription_id, resource.clone());
        Ok((resource, true))
    }

    pub fn delete_subscription(
        &self,
        subscription_id: &str,
        session_id: &str,
        session_epoch: u64,
    ) -> Result<DeleteTextureSubscriptionResponseV2, ApiError> {
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard
            .subscriptions
            .get(subscription_id)
            .is_some_and(|s| s.session_id != session_id || s.session_epoch != session_epoch)
        {
            return Err(ApiError::conflict_with_code(
                "session_owner_mismatch",
                "Subscription belongs to a superseded session epoch",
            ));
        }
        if guard.subscriptions.remove(subscription_id).is_none() {
            return Err(ApiError::not_found_with_code(
                "subscription_not_found",
                format!("texture subscription '{subscription_id}' not found"),
            ));
        }
        guard
            .idempotency_map
            .retain(|_, mapped_id| mapped_id != subscription_id);
        guard.latest_frame_by_monitor.remove(subscription_id);
        guard.monitor_runtime.remove(subscription_id);
        guard
            .frames
            .retain(|(owner, _), _| owner != subscription_id);
        let rev = self.bump_revision();
        Ok(DeleteTextureSubscriptionResponseV2 {
            subscription_id: subscription_id.to_string(),
            released: true,
            resource_revision: rev,
        })
    }

    pub(crate) fn register_accepted_stream(
        &self,
        session_id: &str,
        epoch: u64,
        root: &Path,
        header: crate::accepted_study_worker::AcceptedLiveObservationHeader,
    ) {
        let dir = root
            .join("runs")
            .join(&header.run_id)
            .join("worker-attempts")
            .join(&header.task_id)
            .join(&header.attempt_id)
            .join(format!("epoch-{}", header.ownership_epoch));
        self.inner
            .write()
            .unwrap_or_else(|p| p.into_inner())
            .accepted_streams
            .insert((session_id.into(), epoch), (dir, header));
    }

    pub(crate) fn accepted_stream(
        &self,
        session_id: &str,
        epoch: u64,
    ) -> Option<(
        PathBuf,
        crate::accepted_study_worker::AcceptedLiveObservationHeader,
    )> {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .accepted_streams
            .get(&(session_id.into(), epoch))
            .cloned()
    }

    pub(crate) fn demanded_intervals(&self, session_id: &str, epoch: u64) -> Vec<f64> {
        let mut intervals = self
            .inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .subscriptions
            .values()
            .filter(|s| s.session_id == session_id && s.session_epoch == epoch)
            .map(|s| s.every_s)
            .collect::<Vec<_>>();
        intervals.sort_by(f64::total_cmp);
        intervals.dedup_by(|a, b| a.to_bits() == b.to_bits());
        intervals
    }

    pub fn subscription_is_active(&self, subscription_id: &str) -> bool {
        self.inner
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .subscriptions
            .contains_key(subscription_id)
    }

    pub fn record_live_gap(&self, subscription_id: &str, count: u64) {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let counters = guard
            .monitor_runtime
            .entry(subscription_id.into())
            .or_default();
        counters.gap_count = counters.gap_count.saturating_add(1);
        counters.dropped_frame_count = counters.dropped_frame_count.saturating_add(count);
        counters.warnings = vec!["Accepted texture samples were evicted before analysis".into()];
        self.bump_revision();
    }

    pub fn record_live_fault(&self, subscription_id: &str, reason: String) {
        let mut guard = self.inner.write().unwrap_or_else(|p| p.into_inner());
        let counters = guard
            .monitor_runtime
            .entry(subscription_id.to_string())
            .or_default();
        // An idle source can report the same fault on every worker tick.
        // Do not fill the realtime replay buffer with identical invalidations.
        if counters.status == Some(LiveTextureMonitorStatusV2::Faulted)
            && counters.warnings.len() == 1
            && counters.warnings[0] == reason
        {
            return;
        }
        counters.status = Some(LiveTextureMonitorStatusV2::Faulted);
        counters.warnings = vec![reason];
        self.bump_revision();
    }

    pub fn publish_frame(&self, owner: &str, mut frame: LiveTextureFrameResourceV2) -> u64 {
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(subscription_id) = guard
            .subscriptions
            .values()
            .find(|sub| {
                sub.subscription_id == owner
                    && sub.monitor_id == frame.monitor_id
                    && sub.session_id == frame.session_id
                    && sub.session_epoch == frame.session_epoch
            })
            .map(|sub| sub.subscription_id.clone())
        else {
            return self.current_revision();
        };
        guard
            .latest_frame_by_monitor
            .insert(subscription_id.clone(), frame.frame_id.clone());
        let counters = guard
            .monitor_runtime
            .entry(subscription_id.clone())
            .or_default();
        counters.active_track_count = frame.track_samples.len() as u32;
        counters.segment_id = frame.segment_id.max(1);
        counters.status = Some(LiveTextureMonitorStatusV2::Active);
        let monitor = frame.monitor_id.clone();
        let sequence = frame.sequence;
        frame.published_at_unix_ms = Some(unix_ms_now()).filter(|t| *t > 0 && *t < u64::MAX);
        guard
            .frames
            .insert((subscription_id.clone(), frame.frame_id.clone()), frame);
        if sequence >= 256 {
            let expired = format!("{monitor}-f{:06}", sequence - 256);
            guard.frames.remove(&(subscription_id, expired));
        }
        self.bump_revision()
    }

    pub fn get_frame(
        &self,
        monitor_id: &str,
        frame_id: &str,
        expected_session_id: &str,
        expected_session_epoch: u64,
    ) -> Result<LiveTextureFrameResourceV2, ApiError> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let subscription = guard.subscriptions.values().find(|s| {
            s.monitor_id == monitor_id
                && s.session_id == expected_session_id
                && s.session_epoch == expected_session_epoch
        });
        let subscription_id = match subscription {
            Some(s) => &s.subscription_id,
            None if guard
                .subscriptions
                .values()
                .any(|s| s.monitor_id == monitor_id) =>
            {
                return Err(ApiError::conflict_with_code(
                    "session_owner_mismatch",
                    "texture monitor belongs to a superseded session epoch",
                ))
            }
            None => {
                return Err(ApiError::not_found_with_code(
                    "texture_frame_not_found",
                    "texture monitor not found",
                ))
            }
        };
        let resolved_frame_id = if frame_id == "latest" {
            guard
                .latest_frame_by_monitor
                .get(subscription_id)
                .cloned()
                .ok_or_else(|| {
                    ApiError::not_found_with_code(
                        "texture_frame_not_found",
                        format!("no published frames yet for texture monitor '{monitor_id}'"),
                    )
                })?
        } else {
            frame_id.to_string()
        };
        let frame = guard
            .frames
            .get(&(subscription_id.clone(), resolved_frame_id.clone()))
            .cloned()
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "texture_frame_not_found",
                    format!(
                        "texture frame '{resolved_frame_id}' not found on monitor '{monitor_id}'"
                    ),
                )
            })?;
        if frame.session_id != expected_session_id || frame.session_epoch != expected_session_epoch
        {
            return Err(ApiError::conflict_with_code(
                "session_owner_mismatch",
                "texture frame belongs to a superseded session epoch",
            ));
        }
        Ok(frame)
    }

    pub fn snapshot_live_resource(
        &self,
        session_id: &str,
        session_epoch: u64,
        snapshot: &SessionStateResponse,
        field_revision: Option<u64>,
        mesh_revision: Option<u64>,
        domain_generation_id: String,
    ) -> LiveTexturesAnalysisResourceV2 {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let scene_revision = snapshot
            .scene_document
            .as_ref()
            .map_or(0, |scene| scene.revision);

        let mut monitors_by_id: BTreeMap<String, LiveTextureMonitorSummaryV2> = BTreeMap::new();
        for sub in guard
            .subscriptions
            .values()
            .filter(|s| s.session_id == session_id && s.session_epoch == session_epoch)
        {
            let latest_frame = guard
                .latest_frame_by_monitor
                .get(&sub.subscription_id)
                .and_then(|fid| {
                    guard
                        .frames
                        .get(&(sub.subscription_id.clone(), fid.clone()))
                });
            let counters = guard
                .monitor_runtime
                .get(&sub.subscription_id)
                .cloned()
                .unwrap_or_default();
            let latest_step = snapshot.live_state.as_ref().map(|ls| &ls.latest_step);
            let solver_step = latest_step.map(|s| s.step);
            let solver_time = latest_step.map(|s| s.time);
            let lag_s = match (solver_time, latest_frame.map(|f| f.source_time_s)) {
                (Some(st), Some(ft)) if st > ft => st - ft,
                _ => counters.lag_s,
            };
            let lag_frames = match (solver_step, latest_frame.map(|f| f.source_step)) {
                (Some(ss), Some(fs)) if ss > fs => ss - fs,
                _ => counters.lag_frames,
            };
            monitors_by_id.insert(
                sub.monitor_id.clone(),
                LiveTextureMonitorSummaryV2 {
                    monitor_id: sub.monitor_id.clone(),
                    name: format!("Live Textures ({})", sub.object_id),
                    stage_id: sub.stage_id.clone(),
                    object_id: Some(sub.object_id.clone()),
                    support: sub.support.clone(),
                    every_s: sub.every_s,
                    storage_policy: sub
                        .storage_policy
                        .unwrap_or(TextureStoragePolicyV2::Preview),
                    texture_family: sub.texture_family,
                    requested_analysis_device: sub.requested_analysis_device,
                    resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
                    status: counters.status.unwrap_or(if latest_frame.is_some() {
                        LiveTextureMonitorStatusV2::Active
                    } else {
                        LiveTextureMonitorStatusV2::Idle
                    }),
                    latest_frame_id: latest_frame.map(|f| f.frame_id.clone()),
                    latest_sequence: latest_frame.map(|f| f.sequence),
                    latest_source_step: latest_frame.map(|f| f.source_step),
                    latest_source_time_s: latest_frame.map(|f| f.source_time_s),
                    lag_frames,
                    lag_s,
                    dropped_frame_count: counters.dropped_frame_count,
                    gap_count: counters.gap_count,
                    active_track_count: latest_frame.map_or(counters.active_track_count, |f| {
                        f.track_samples.len() as u32
                    }),
                    segment_id: latest_frame.map_or(counters.segment_id.max(1), |f| f.segment_id),
                    warnings: counters.warnings,
                },
            );
        }

        let mut unavailable_reasons = BTreeMap::new();
        unavailable_reasons.insert(
            "gpu_analysis".to_string(),
            "Magnetic Textures v1 executes detection, tracking, and spectroscopy on CPU; GPU simulation sources remain supported via host planar extraction.".to_string(),
        );

        LiveTexturesAnalysisResourceV2 {
            schema_version: LIVE_TEXTURES_SCHEMA_V1.to_string(),
            session_id: session_id.to_string(),
            session_epoch,
            resource_revision: self.current_revision(),
            scene_revision,
            field_revision,
            mesh_revision,
            domain_generation_id,
            monitors: monitors_by_id.into_values().collect(),
            subscriptions: guard
                .subscriptions
                .values()
                .filter(|s| s.session_id == session_id && s.session_epoch == session_epoch)
                .cloned()
                .collect(),
            capabilities: LiveTextureCapabilitiesV2 {
                live_tracking_supported: true,
                fdm_plaquette_supported: true,
                fem_p1_plane_cut_supported: true,
                gpu_analysis_supported: false,
                supported_analysis_devices: vec![
                    TextureAnalysisDeviceV2::Cpu,
                    TextureAnalysisDeviceV2::Auto,
                ],
                pptx_export_supported: true,
                unavailable_reasons,
            },
        }
    }
}

// ── Session-owned Supervised Job Runner, Result Cache & PPTX Store ──────────

#[derive(Debug, Clone)]
pub struct StoredTextureResult {
    // Comparison settings exclude the per-result track identifier.
    report_settings_sha256: String,
    pub manifest: TextureAnalysisResultManifestV2,
    pub tracks: Vec<TextureTrackSummaryV2>,
    pub samples: Vec<TextureTrackSampleSummaryV2>,
    pub events: Vec<TextureEventSummaryV2>,
    pub binary_blocks: BTreeMap<String, (TextureBinaryBlockDescriptorV2, Vec<u8>)>,
}

// Comparison payloads contain only bounded, derived measurements. The original
// result remains the authority for source identity and scientific provenance.
const REPORT_PREVIEW_POINTS: usize = 128;
const REPORT_PREVIEW_MODES: usize = 64;
const MAX_REPORT_COMPARISONS: usize = 16;

fn report_settings_sha256(req: &CreateTextureAnalysisJobRequestV2) -> String {
    let mut parameters = req.parameters.clone().unwrap_or(serde_json::Value::Null);
    if let Some(map) = parameters.as_object_mut() {
        for key in ["track_id", "force_recompute", "colormap", "palette"] {
            map.remove(key);
        }
    }
    let settings = serde_json::json!({
        "parameters": parameters,
        "analysis_device": req.analysis_device,
        "phasor_convention": req.phasor_convention.unwrap_or_default().as_str(),
        "has_reference": req.reference_source.is_some(),
    });
    sha256_hex_bytes(settings.to_string().as_bytes())
}

fn report_preview_indices(total: usize, limit: usize) -> Vec<usize> {
    if total <= limit {
        return (0..total).collect();
    }
    if limit < 2 {
        return Vec::new();
    }
    (0..limit)
        .map(|i| ((i as u128 * (total - 1) as u128) / (limit - 1) as u128) as usize)
        .collect()
}

fn report_sources_compatible(a: &TextureSourceSummaryV2, b: &TextureSourceSummaryV2) -> bool {
    let valid = |source: &TextureSourceSummaryV2| {
        !source.source_id.trim().is_empty()
            && !source.source_kind.trim().is_empty()
            && source.content_sha256.len() == 64
            && source.content_sha256.bytes().all(|b| b.is_ascii_hexdigit())
    };
    let named_dataset = |source: &TextureSourceSummaryV2| {
        source.stage_id.as_deref().is_some_and(|s| !s.trim().is_empty())
            && source.dataset_id.as_deref().is_some_and(|s| !s.trim().is_empty())
    };
    valid(a) && valid(b) && a.source_kind == b.source_kind
        && a.stage_id == b.stage_id && a.dataset_id == b.dataset_id
        && (a.content_sha256.eq_ignore_ascii_case(&b.content_sha256)
            || (named_dataset(a) && named_dataset(b)))
}

fn report_comparison_compatible(
    primary: &TextureAnalysisResultManifestV2,
    other: &TextureAnalysisResultManifestV2,
) -> bool {
    let support_valid = |support: &Option<TextureSupportSummaryV2>| {
        support.as_ref().is_some_and(|s| {
            !s.object_id.trim().is_empty()
                && !s.discretization.trim().is_empty()
                && !s.method_id.trim().is_empty()
        })
    };
    primary.completeness.is_complete
        && other.completeness.is_complete
        && primary.result_id != other.result_id
        && primary.operation == other.operation
        && !primary.algorithm_version.trim().is_empty()
        && primary.algorithm_version == other.algorithm_version
        && report_sources_compatible(&primary.source, &other.source)
        && support_valid(&primary.support)
        && primary.support == other.support
}

fn report_preview(result: &StoredTextureResult, selected_modes: &[String]) -> serde_json::Value {
    use serde_json::json;
    let summary = &result.manifest.summary;
    let track_indices = report_preview_indices(result.samples.len(), REPORT_PREVIEW_POINTS);
    let tracks: Vec<_> = track_indices.iter().map(|&i| {
        let p = &result.samples[i];
        json!({"record_index": i, "track_id": p.track_id, "segment_id": p.segment_id,
            "sequence": p.sequence, "time_s": p.source_time_s, "unwrapped_m": p.unwrapped_m})
    }).collect();
    let modes: Vec<_> = result.manifest.mode_classification.as_ref()
        .into_iter().flat_map(|m| m.modes.iter())
        .filter(|m| selected_modes.is_empty() || selected_modes.contains(&m.mode_id)).collect();
    let mode_rows: Vec<_> = modes.iter().take(REPORT_PREVIEW_MODES).map(|m| {
        json!({"mode_id": m.mode_id, "frequency_hz": m.frequency_hz, "m": m.m, "purity": m.purity})
    }).collect();
    let mut metrics = Vec::new();
    for (key, label, unit) in [
        ("mean_psi6_abs", "Mean local |psi6|", "1"),
        ("global_psi6_abs", "Global |psi6|", "1"),
        ("mean_psi4_abs", "Mean local |psi4|", "1"),
        ("global_psi4_abs", "Global |psi4|", "1"),
        ("bulk_defect_count", "Bulk defects", "count"),
        ("dislocation_57_count", "5-7 dislocations", "count"),
        ("hall_angle_deg", "Hall angle", "deg"),
    ] {
        if let Some(value) = summary.get(key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()) {
            metrics.push(json!({"key": key, "label": label, "unit": unit, "value": value}));
        }
    }
    let mut series = Vec::new();
    // Only named scalar observables are copied. Do not copy field or spectral matrices.
    for (domain, x_key, x_unit, key, label, y_unit) in [
        (summary, "times_s", "s", "s_m", "Along guide", "m"),
        (summary, "times_s", "s", "u_m", "Across guide", "m"),
        (summary.get("scattering").unwrap_or(&serde_json::Value::Null), "frequencies_hz", "Hz", "transmission_power", "Transmission power", "1"),
        (summary.get("scattering").unwrap_or(&serde_json::Value::Null), "frequencies_hz", "Hz", "reflection_power", "Reflection power", "1"),
        (summary.get("scattering").unwrap_or(&serde_json::Value::Null), "frequencies_hz", "Hz", "relative_phase_shift_rad", "Relative phase", "rad"),
    ] {
        let (Some(xs), Some(ys)) = (domain.get(x_key).and_then(|v| v.as_array()), domain.get(key).and_then(|v| v.as_array())) else { continue; };
        if xs.is_empty() || xs.len() != ys.len() { continue; }
        let indices = report_preview_indices(xs.len(), REPORT_PREVIEW_POINTS);
        let points: Vec<_> = indices.iter().filter_map(|&i| {
            let x = xs[i].as_f64()?;
            let y = ys[i].as_f64()?;
            (x.is_finite() && y.is_finite()).then(|| json!({"index": i, "x": x, "y": y}))
        }).collect();
        if !points.is_empty() {
            series.push(json!({"key": key, "label": label, "x_unit": x_unit, "y_unit": y_unit,
                "original_count": xs.len(), "sampling": if xs.len() > REPORT_PREVIEW_POINTS { "uniform_record_index" } else { "none" },
                "points": points}));
        }
    }
    json!({"schema_version": "fullmag.texture_report_preview.v1", "settings_sha256": result.report_settings_sha256,
        "tracks": {"original_count": result.samples.len(), "sampling": if result.samples.len() > REPORT_PREVIEW_POINTS { "uniform_record_index" } else { "none" }, "items": tracks},
        "modes": {"original_count": modes.len(), "sampling": if modes.len() > REPORT_PREVIEW_MODES { "prefix" } else { "none" }, "items": mode_rows},
        "metrics": metrics, "series": series})
}

#[derive(Debug, Clone)]
pub struct StoredPptxReport {
    pub receipt: TopologicalPptxExportReceiptV2,
    pub canonical_file_path: PathBuf,
    pub sanitized_filename: String,
}

/// Ownership is pinned to the live context and its current incarnation. An
/// empty workspace also has a distinct epoch for portable file-based imports.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TextureJobScope {
    session_id: Option<String>,
    epoch: u64,
}

// Called with the registry transition held. The allocator also advances on
// retirement, so an empty -> live -> empty cycle cannot reuse a token.
fn empty_texture_scope_token(state: &AppState) -> String {
    format!("{}:{}", state.request_scope_instance_id, state.next_session_epoch.load(Ordering::Acquire))
}

pub(crate) async fn empty_texture_workspace_scope(state: &AppState) -> Option<String> {
    let _registry = state.session_registry_transition.lock().await;
    if state.current_session_id().is_some() || state.bound_session.current_live_state.read().await.is_some() {
        return None;
    }
    Some(empty_texture_scope_token(state))
}

impl TextureJobScope {
    pub(crate) async fn capture(state: &Arc<AppState>) -> Result<Self, ApiError> {
        let expected_empty = crate::router_v2::middleware::session_scope::current_expected_empty_texture_scope();
        // Empty workspace admission is serialized with creation and retirement.
        let _registry = state.session_registry_transition.lock().await;
        let context = crate::capture_optional_current_live_request_context(state).await?;
        if expected_empty.as_ref().is_some_and(|token|
            context.is_some() || state.current_session_id().is_some() || *token != empty_texture_scope_token(state))
        {
            return Err(ApiError::conflict_with_code("texture_session_changed", "Empty workspace scope changed"));
        }
        if context.is_some() && *state.closed_tx.borrow() {
            return Err(ApiError::conflict_with_code(
                "texture_session_changed",
                "Session context is closed",
            ));
        }
        Ok(match context {
            Some(context) => Self {
                session_id: Some(context.session_id),
                epoch: context.session_epoch,
            },
            None => Self {
                session_id: None,
                epoch: state.next_session_epoch.load(Ordering::Acquire),
            },
        })
    }

    // Call while holding the registry and current_live_session_transition locks.
    async fn ensure_current(&self, state: &AppState) -> Result<(), ApiError> {
        let snapshot = state.current_live_state.read().await;
        let actual_id = snapshot.as_ref().map(|s| s.session.session_id.as_str());
        let actual_epoch = if self.session_id.is_some() {
            state.current_live_session_epoch.load(Ordering::Acquire)
        } else {
            state.next_session_epoch.load(Ordering::Acquire)
        };
        if (self.session_id.is_some() && *state.closed_tx.borrow())
            || (self.session_id.is_none() && state.current_session_id().is_some())
            || actual_id != self.session_id.as_deref()
            || actual_epoch != self.epoch
        {
            return Err(ApiError::conflict_with_code(
                "texture_session_changed",
                "Session changed during texture analysis admission",
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct ScopedTextureResource<T> {
    scope: TextureJobScope,
    value: T,
}

#[derive(Debug)]
struct ActiveJobEntry {
    scope: TextureJobScope,
    resource: TextureAnalysisJobResourceV2,
    cancel: PythonHelperCancelHandle,
    revision: u64,
    changes: tokio::sync::mpsc::UnboundedSender<(u64, TextureJobStatusV2)>,
}

impl ActiveJobEntry {
    // Called while holding the jobs lock, after updating the resource.
    fn announce_change(&mut self) {
        self.revision = self.revision.checked_add(1).expect("texture job revision exhausted");
        let _ = self.changes.send((self.revision, self.resource.status));
    }
}

// Session re-import can advance the epoch without closing the context. A job
// from that incarnation is no longer addressable and must stop consuming CPU.
async fn wait_for_texture_job_scope_retirement(
    scope: TextureJobScope,
    epoch: Arc<AtomicU64>,
    mut closed: tokio::sync::watch::Receiver<bool>,
    mut finished: tokio::sync::oneshot::Receiver<()>,
) -> bool {
    loop {
        if epoch.load(Ordering::Acquire) != scope.epoch
            || (scope.session_id.is_some() && *closed.borrow())
        {
            return true;
        }
        tokio::select! {
            biased;
            _ = &mut finished => return false,
            changed = closed.changed(), if scope.session_id.is_some() => {
                if changed.is_err() {
                    return true;
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
}

fn start_texture_job_realtime(
    state: Arc<AppState>,
    scope: TextureJobScope,
    job_id: String,
    mut changes: tokio::sync::mpsc::UnboundedReceiver<(u64, TextureJobStatusV2)>,
) {
    tokio::spawn(async move {
        let mut closed = state.closed_tx.subscribe();
        loop {
            let change = tokio::select! {
                change = changes.recv() => change,
                result = closed.changed() => {
                    if result.is_err() || *closed.borrow() { break; }
                    continue;
                }
            };
            let Some((revision, status)) = change else { break; };
            {
                // Fence publication against replacement of this session context.
                let _transition = state.current_live_session_transition.lock().await;
                let identity = state.current_live_state.read().await.as_ref().map(|snapshot| {
                    (snapshot.session.session_id.clone(), snapshot.run.as_ref().map(|run| run.run_id.clone()))
                });
                let Some((session_id, run_id)) = identity else { break; };
                if Some(&session_id) != scope.session_id.as_ref()
                    || state.current_live_session_epoch.load(Ordering::Acquire) != scope.epoch
                    || *closed.borrow()
                { break; }
                let change = crate::schemas::realtime::RealtimeResourceChange {
                    resource: crate::schemas::realtime::RealtimeResourceName::AnalysisTextureJobs,
                    revision,
                    resource_id: Some(job_id.clone()),
                    quantity_ids: Vec::new(),
                    broad: false,
                    domain_generation_id: None,
                    recommended_fetch: Some(format!("/v2/analysis/textures/jobs/{job_id}")),
                };
                if let Err(error) = crate::publish_current_live_realtime_resource_changes(
                    &state, session_id, run_id, vec![change], false, 0,
                ).await {
                    eprintln!("Failed to publish texture job invalidation: {error}");
                }
            }
            if matches!(status, TextureJobStatusV2::Completed |
                TextureJobStatusV2::Failed | TextureJobStatusV2::Cancelled) {
                break;
            }
        }
    });
}

#[derive(Debug, Clone)]
pub struct TextureJobSupervisorPolicy {
    pub timeout: Duration,
    pub max_worker_memory_bytes: u64,
    pub max_stdout_bytes: usize,
}

impl Default for TextureJobSupervisorPolicy {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_JOB_TIMEOUT,
            max_worker_memory_bytes: 2 * 1024 * 1024 * 1024, // 2 GiB
            max_stdout_bytes: DEFAULT_MAX_WORKER_STDOUT_BYTES,
        }
    }
}

#[derive(Debug)]
pub struct TextureJobSupervisor {
    policy: RwLock<TextureJobSupervisorPolicy>,
    jobs: Mutex<HashMap<String, ActiveJobEntry>>,
    idempotency_jobs: Mutex<HashMap<(TextureJobScope, String), String>>,
    results_by_id: RwLock<HashMap<String, ScopedTextureResource<Arc<StoredTextureResult>>>>,
    cache_key_to_result_id: RwLock<HashMap<(TextureJobScope, String), String>>,
    reports_by_id: RwLock<HashMap<String, ScopedTextureResource<StoredPptxReport>>>,
}

impl Default for TextureJobSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl TextureJobSupervisor {
    pub fn new() -> Self {
        Self {
            policy: RwLock::new(TextureJobSupervisorPolicy::default()),
            jobs: Mutex::new(HashMap::new()),
            idempotency_jobs: Mutex::new(HashMap::new()),
            results_by_id: RwLock::new(HashMap::new()),
            cache_key_to_result_id: RwLock::new(HashMap::new()),
            reports_by_id: RwLock::new(HashMap::new()),
        }
    }

    pub fn set_policy(&self, policy: TextureJobSupervisorPolicy) {
        *self
            .policy
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = policy;
    }

    pub fn current_policy(&self) -> TextureJobSupervisorPolicy {
        self.policy
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    // Admission holds the session transition lock until the job and its
    // idempotency entry are installed. This function never awaits.
    fn insert_job(
        &self,
        state: &Arc<AppState>,
        scope: &TextureJobScope,
        resource: TextureAnalysisJobResourceV2,
        cancel: PythonHelperCancelHandle,
    ) {
        let job_id = resource.job_id.clone();
        let status = resource.status;
        let (changes, receiver) = tokio::sync::mpsc::unbounded_channel();
        let _ = changes.send((1, status));
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                job_id.clone(),
                ActiveJobEntry {
                    scope: scope.clone(),
                    resource,
                    cancel,
                    revision: 1,
                    changes,
                },
            );
        if scope.session_id.is_some() {
            start_texture_job_realtime(state.clone(), scope.clone(), job_id, receiver);
        }
    }

    pub(crate) fn get_job(
        &self,
        scope: &TextureJobScope,
        job_id: &str,
    ) -> Result<TextureAnalysisJobResourceV2, ApiError> {
        let guard = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(job_id)
            .filter(|entry| &entry.scope == scope)
            .map(|entry| entry.resource.clone())
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "texture_job_not_found",
                    format!("texture analysis job '{job_id}' not found"),
                )
            })
    }

    // Each LiveSessionContext has its own supervisor. A re-import can reuse
    // that context with a new epoch, leaving large results unreachable. Call
    // only after checking the new scope under the session transition lock.
    fn retain_current_scope(&self, current: &TextureJobScope) {
        // Publication holds the jobs lock while installing the result.
        // A retired worker can no longer publish after this point. It also
        // checks its cancellation flag before spawning and while polling.
        self.jobs.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, entry| {
            if &entry.scope == current {
                return true;
            }
            entry.cancel.request_cancel();
            false
        });
        self.idempotency_jobs.lock().unwrap_or_else(|e| e.into_inner())
            .retain(|(scope, _), _| scope == current);
        self.results_by_id.write().unwrap_or_else(|e| e.into_inner())
            .retain(|_, entry| &entry.scope == current);
        self.cache_key_to_result_id.write().unwrap_or_else(|e| e.into_inner())
            .retain(|(scope, _), _| scope == current);
        // Only retire in-memory handles. Never remove an exported file.
        self.reports_by_id.write().unwrap_or_else(|e| e.into_inner())
            .retain(|_, entry| &entry.scope == current);
    }

    pub(crate) fn cancel_job(
        &self,
        scope: &TextureJobScope,
        job_id: &str,
    ) -> Result<TextureAnalysisJobResourceV2, ApiError> {
        let cancel_handle = {
            let mut guard = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = guard
                .get_mut(job_id)
                .filter(|entry| &entry.scope == scope)
                .ok_or_else(|| {
                    ApiError::not_found_with_code(
                        "texture_job_not_found",
                        format!("texture analysis job '{job_id}' not found"),
                    )
                })?;
            // Never overwrite an already-completed or failed terminal job!
            if matches!(
                entry.resource.status,
                TextureJobStatusV2::Completed
                    | TextureJobStatusV2::Failed
                    | TextureJobStatusV2::Cancelled
            ) {
                return Ok(entry.resource.clone());
            }
            entry.cancel.request_cancel();
            let now = unix_ms_now();
            entry.resource.status = TextureJobStatusV2::Cancelled;
            entry.resource.updated_at_unix_ms = now;
            entry.resource.finished_at_unix_ms = Some(now);
            entry.resource.progress_message = Some("Cancelled by user".to_string());
            entry.announce_change();
            entry.cancel.clone()
        };

        if let Some(pid) = *cancel_handle
            .child_pid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            terminate_subprocess_pid(pid);
        }
        self.get_job(scope, job_id)
    }

    pub(crate) fn get_result(
        &self,
        scope: &TextureJobScope,
        result_id: &str,
    ) -> Result<Arc<StoredTextureResult>, ApiError> {
        let guard = self
            .results_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(result_id)
            .filter(|entry| &entry.scope == scope)
            .map(|entry| entry.value.clone())
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "texture_result_not_found",
                    format!("texture analysis result '{result_id}' not found"),
                )
            })
    }

    fn get_cached_result_id(&self, scope: &TextureJobScope, cache_key: &str) -> Option<String> {
        let cache = self
            .cache_key_to_result_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = cache.get(&(scope.clone(), cache_key.to_owned()))?.clone();
        let results = self
            .results_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        results
            .get(&id)
            .is_some_and(|entry| &entry.scope == scope)
            .then_some(id)
    }

    /// Publish only verified results. An existing complete cache entry remains
    /// authoritative even when a forced recomputation produces another result.
    fn publish_result_atomically(
        &self,
        scope: &TextureJobScope,
        mut stored: StoredTextureResult,
    ) -> String {
        if stored.manifest.result_id.is_empty() {
            stored.manifest.result_id = format!("texres-{}", uuid::Uuid::new_v4().simple());
        }
        let result_id = stored.manifest.result_id.clone();
        let cache_key = stored.manifest.cache_key.clone();
        let cacheable = stored.manifest.completeness.is_complete;
        let arc = Arc::new(stored);
        {
            let mut results = self
                .results_by_id
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            results.insert(
                result_id.clone(),
                ScopedTextureResource {
                    scope: scope.clone(),
                    value: arc,
                },
            );
        }
        if cacheable {
            let mut cache = self
                .cache_key_to_result_id
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache
                .entry((scope.clone(), cache_key))
                .or_insert_with(|| result_id.clone());
        }
        result_id
    }

    pub(crate) fn get_report(
        &self,
        scope: &TextureJobScope,
        report_id: &str,
    ) -> Result<StoredPptxReport, ApiError> {
        let guard = self
            .reports_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(report_id)
            .filter(|entry| &entry.scope == scope)
            .map(|entry| entry.value.clone())
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "pptx_report_not_found",
                    format!("PPTX report '{report_id}' not found"),
                )
            })
    }

    pub async fn submit_job(
        self: &Arc<Self>,
        state: &Arc<AppState>,
        req: CreateTextureAnalysisJobRequestV2,
    ) -> Result<TextureAnalysisJobResourceV2, ApiError> {
        if req.analysis_device == TextureAnalysisDeviceV2::Gpu {
            return Err(ApiError::unprocessable_with_code(
                "unsupported_analysis_device_gpu",
                "Magnetic Textures v1 executes analysis on CPU; forced analysis_device='gpu' is rejected without silent fallback",
            ));
        }

        let scope = TextureJobScope::capture(state).await?;
        let resolved_input = resolve_and_validate_job_source(state, &req.source, &req).await?;
        let resolved_ref = match &req.reference_source {
            Some(ref_spec) => Some(resolve_and_validate_job_source(state, ref_spec, &req).await?),
            None => None,
        };

        let mut incident = IncidentSources::new();
        for (case, spec) in incident_source_specs(&req)? {
            let input = resolve_and_validate_job_source(state, &spec, &req).await?;
            incident.insert(case, input);
        }

        let bypass_cache = req
            .parameters
            .as_ref()
            .and_then(|v| v.get("force_recompute"))
            .and_then(|v| v.as_bool())
            == Some(true);

        let cache_key =
            compute_job_cache_key(&req, &resolved_input, resolved_ref.as_ref(), &incident);
        // Serialize the check and installation with other submissions and
        // session replacement. Source resolution happens before this lock.
        let _registry = state.session_registry_transition.lock().await;
        let _transition = state.current_live_session_transition.lock().await;
        scope.ensure_current(state).await?;
        self.retain_current_scope(&scope);
        if let Some(idem) = req
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some(existing_job_id) = self
                .idempotency_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&(scope.clone(), idem.to_owned()))
                .cloned()
            {
                if let Ok(job) = self.get_job(&scope, &existing_job_id) {
                    if job.cache_key != cache_key {
                        return Err(ApiError::conflict_with_code(
                            "idempotency_key_conflict",
                            "The source or measurement selection changed for this idempotency key",
                        ));
                    }
                    return Ok(job);
                }
            }
        }

        let now = unix_ms_now();
        // A browser observes resource revisions by URL across workspaces.
        // Per-context counters repeat for the same source, so a fresh job
        // must have a distinct URL even after a session or API restart.
        let job_id = format!("texjob-{}", uuid::Uuid::new_v4().simple());

        if !bypass_cache {
            if let Some(cached_result_id) = self.get_cached_result_id(&scope, &cache_key) {
                let job_res = TextureAnalysisJobResourceV2 {
                    schema_version: TEXTURE_JOB_SCHEMA_V1.to_string(),
                    job_id: job_id.clone(),
                    operation: req.operation,
                    status: TextureJobStatusV2::Completed,
                    cache_key,
                    cache_hit: true,
                    progress_fraction: 1.0,
                    progress_message: Some("Reused verified cached result".to_string()),
                    result_id: Some(cached_result_id),
                    requested_analysis_device: req.analysis_device,
                    resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
                    created_at_unix_ms: now,
                    updated_at_unix_ms: now,
                    finished_at_unix_ms: Some(now),
                    error_code: None,
                    error_message: None,
                    warnings: Vec::new(),
                };
                self.insert_job(
                    state,
                    &scope,
                    job_res.clone(),
                    PythonHelperCancelHandle::new(),
                );
                if let Some(idem) = req
                    .idempotency_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    self.idempotency_jobs
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .insert((scope.clone(), idem.to_string()), job_id);
                }
                return Ok(job_res);
            }
        }

        let cancel = PythonHelperCancelHandle::new();
        let initial_job = TextureAnalysisJobResourceV2 {
            schema_version: TEXTURE_JOB_SCHEMA_V1.to_string(),
            job_id: job_id.clone(),
            operation: req.operation,
            status: TextureJobStatusV2::Queued,
            cache_key: cache_key.clone(),
            cache_hit: false,
            progress_fraction: 0.0,
            progress_message: Some("Queued for supervised CPU execution".to_string()),
            result_id: None,
            requested_analysis_device: req.analysis_device,
            resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
            finished_at_unix_ms: None,
            error_code: None,
            error_message: None,
            warnings: Vec::new(),
        };
        self.insert_job(state, &scope, initial_job.clone(), cancel.clone());
        if let Some(idem) = req
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.idempotency_jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert((scope.clone(), idem.to_string()), job_id.clone());
        }

        let supervisor = Arc::clone(self);
        let repo_root = state.repo_root.clone();
        let policy = self.current_policy();
        let job_id_bg = job_id.clone();
        // A same-ID re-import advances the epoch without closing the context.
        // Observe both forms of retirement, including an initially empty scope.
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let closed = state.closed_tx.subscribe();
            let epoch = if scope.session_id.is_some() {
                state.current_live_session_epoch.clone()
            } else {
                state.next_session_epoch.clone()
            };
            let cancel_supervisor = Arc::clone(self);
            let cancel_scope = scope.clone();
            let cancel_job_id = job_id.clone();
            tokio::spawn(async move {
                if wait_for_texture_job_scope_retirement(
                    cancel_scope.clone(), epoch, closed, finished_rx,
                ).await {
                    let _ = cancel_supervisor.cancel_job(&cancel_scope, &cancel_job_id);
                }
            });
        }
        tokio::task::spawn_blocking(move || {
            supervisor.execute_job_blocking(
                &scope,
                &repo_root,
                &job_id_bg,
                &cache_key,
                req,
                resolved_input,
                resolved_ref,
                incident,
                policy,
                cancel,
            );
            let _ = finished_tx.send(());
        });

        Ok(initial_job)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_job_blocking(
        &self,
        scope: &TextureJobScope,
        repo_root: &Path,
        job_id: &str,
        cache_key: &str,
        req: CreateTextureAnalysisJobRequestV2,
        resolved_input: ResolvedJobInput,
        resolved_ref: Option<ResolvedJobInput>,
        incident: IncidentSources,
        policy: TextureJobSupervisorPolicy,
        cancel: PythonHelperCancelHandle,
    ) {
        {
            let mut guard = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = guard.get_mut(job_id) {
                if entry.resource.status == TextureJobStatusV2::Cancelled {
                    return;
                }
                if cancel.is_cancelled() {
                    let now = unix_ms_now();
                    entry.resource.status = TextureJobStatusV2::Cancelled;
                    entry.resource.progress_message = Some("Cancelled".to_string());
                    entry.resource.updated_at_unix_ms = now;
                    entry.resource.finished_at_unix_ms = Some(now);
                    entry.announce_change();
                    return;
                }
                entry.resource.status = TextureJobStatusV2::Running;
                entry.resource.progress_fraction = 0.1;
                entry.resource.progress_message =
                    Some("Running supervised Python analysis worker".to_string());
                entry.resource.updated_at_unix_ms = unix_ms_now();
                entry.announce_change();
            } else {
                return;
            }
        }

        let outcome = run_python_texture_job_worker(
            repo_root,
            job_id,
            cache_key,
            &req,
            &resolved_input,
            resolved_ref.as_ref(),
            &incident,
            &policy,
            &cancel,
        );

        let now = unix_ms_now();
        match outcome {
            Ok(stored_result) => {
                let mut guard = self
                    .jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(entry) = guard.get_mut(job_id) {
                    if entry.resource.status != TextureJobStatusV2::Cancelled {
                        if cancel.is_cancelled() {
                            entry.resource.status = TextureJobStatusV2::Cancelled;
                            entry.resource.progress_message = Some("Cancelled".to_string());
                            entry.resource.updated_at_unix_ms = now;
                            entry.resource.finished_at_unix_ms = Some(now);
                            entry.announce_change();
                            return;
                        }
                        // Cancellation and publication share the jobs lock.
                        let result_id = self.publish_result_atomically(scope, stored_result);
                        entry.resource.status = TextureJobStatusV2::Completed;
                        entry.resource.progress_fraction = 1.0;
                        entry.resource.progress_message = Some("Completed".to_string());
                        entry.resource.result_id = Some(result_id);
                        entry.resource.updated_at_unix_ms = now;
                        entry.resource.finished_at_unix_ms = Some(now);
                        entry.announce_change();
                    }
                }
            }
            Err((code, message)) => {
                let mut guard = self
                    .jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(entry) = guard.get_mut(job_id) {
                    if entry.resource.status != TextureJobStatusV2::Cancelled {
                        if cancel.is_cancelled() || code == "texture_job_cancelled" {
                            entry.resource.status = TextureJobStatusV2::Cancelled;
                            entry.resource.progress_message = Some("Cancelled".to_string());
                        } else {
                            entry.resource.status = TextureJobStatusV2::Failed;
                            entry.resource.error_code = Some(code);
                            entry.resource.error_message = Some(message);
                        }
                        entry.resource.updated_at_unix_ms = now;
                        entry.resource.finished_at_unix_ms = Some(now);
                        entry.announce_change();
                    }
                }
            }
        }
    }

    pub(crate) async fn export_pptx_report(
        &self,
        state: &Arc<AppState>,
        scope: &TextureJobScope,
        req: TopologicalPptxExportRequestV2,
    ) -> Result<TopologicalPptxExportReceiptV2, ApiError> {
        let sanitized_filename = validate_pptx_filename(&req.output_filename)?;
        let target_dir = resolve_writable_pptx_output_dir(state, req.output_dir.as_deref())?;
        let final_path = target_dir.join(&sanitized_filename);

        // Reject symlink target even before opening
        if let Ok(meta) = fs::symlink_metadata(&final_path) {
            if meta.file_type().is_symlink() {
                return Err(ApiError::bad_request(
                    "invalid_pptx_output_symlink: refusing to write PPTX through a symlink",
                ));
            }
            if !req.overwrite {
                return Err(ApiError::conflict_with_code(
                    "pptx_output_already_exists",
                    format!(
                        "PPTX output '{}' already exists and overwrite=false",
                        final_path.display()
                    ),
                ));
            }
        }

        // Validate all ui_capture_attachments (base64, PNG signature, IHDR > 0, SHA-256 match)
        let mut verified_ui_captures: Vec<(String, String, Vec<u8>)> = Vec::new();
        for att in &req.ui_capture_attachments {
            if att.slot_id.trim().is_empty() {
                return Err(ApiError::bad_request(
                    "ui_capture_attachments.slot_id must not be empty",
                ));
            }
            let raw_b64 = att
                .png_base64
                .strip_prefix("data:image/png;base64,")
                .unwrap_or(&att.png_base64);
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(raw_b64.trim())
                .map_err(|err| {
                    ApiError::bad_request(format!(
                        "invalid base64 in ui_capture_attachments '{}': {err}",
                        att.slot_id
                    ))
                })?;
            if decoded.len() > DEFAULT_MAX_UI_CAPTURE_PNG_BYTES {
                return Err(ApiError::unprocessable_with_code(
                    "ui_capture_too_large",
                    format!("ui_capture '{}' exceeds 16 MiB limit", att.slot_id),
                ));
            }
            verify_png_header(&decoded, &att.slot_id)?;
            let actual_sha = sha256_hex_bytes(&decoded);
            if !att.sha256.trim().eq_ignore_ascii_case(&actual_sha) {
                return Err(ApiError::unprocessable_with_code(
                    "ui_capture_sha256_mismatch",
                    format!(
                        "ui_capture '{}' sha256 mismatch (expected {}, got {})",
                        att.slot_id, att.sha256, actual_sha
                    ),
                ));
            }
            verified_ui_captures.push((att.slot_id.clone(), att.label.clone(), decoded));
        }

        let result_id = req
            .result_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| {
                ApiError::unprocessable_with_code(
                    "texture_result_required",
                    "Run the analysis first and export the returned result_id",
                )
            })?;
        if req.source.is_some() {
            return Err(ApiError::bad_request(
                "Specify only result_id for a measured report",
            ));
        }
        let source_result = self.get_result(scope, result_id)?;
        if !source_result.manifest.completeness.is_complete {
            return Err(ApiError::unprocessable_with_code(
                "texture_result_incomplete",
                "Cannot export an incomplete analysis as a completed measurement",
            ));
        }

        // Bind the receipt and rendered notes to the same scoped, measured result.
        let manifest = &source_result.manifest;
        let provenance_binding = TopologicalPptxProvenanceBindingV2 {
            result_id: Some(manifest.result_id.clone()),
            result_cache_key: Some(manifest.cache_key.clone()),
            source_id: manifest.source.source_id.clone(),
            run_id: manifest.source.run_id.clone(),
            stage_id: manifest.source.stage_id.clone(),
            dataset_revision: manifest.source.dataset_revision.clone(),
            requested_execution: manifest.provenance.requested_execution.clone(),
            resolved_execution: manifest.provenance.resolved_execution.clone(),
            requested_analysis_device: manifest.provenance.requested_analysis_device,
            resolved_analysis_device: manifest.provenance.resolved_analysis_device,
        };
        for (expected, actual, label) in [
            (req.expected_result_cache_key.as_deref(), Some(manifest.cache_key.as_str()), "result_cache_key"),
            (req.expected_dataset_revision.as_deref(), manifest.source.dataset_revision.as_deref(), "dataset_revision"),
        ] {
            if let Some(expected) = expected {
                if Some(expected.trim()) != actual {
                    return Err(ApiError::conflict_with_code(
                        "pptx_revision_conflict",
                        format!("PPTX export expected {label} '{expected}', actual {actual:?}"),
                    ));
                }
            }
        }

        if req.comparison_result_ids.len() > MAX_REPORT_COMPARISONS {
            return Err(ApiError::bad_request("Too many report comparisons"));
        }
        let mut comparisons = Vec::new();
        let mut seen = std::collections::BTreeSet::from([result_id]);
        for id in &req.comparison_result_ids {
            if !seen.insert(id.as_str()) || id.trim().is_empty() {
                return Err(ApiError::bad_request(
                    "Report comparisons need distinct result IDs",
                ));
            }
            let reference = self.get_result(scope, id)?;
            let other = &reference.manifest;
            if !report_comparison_compatible(&source_result.manifest, other)
                || source_result.report_settings_sha256 != reference.report_settings_sha256
            {
                return Err(ApiError::unprocessable_with_code(
                    "incompatible_texture_results",
                    "Comparisons require complete results with matching operation, algorithm, settings, source kind and measurement support",
                ));
            }
            // Avoid copying full field data or spectral matrices into the control payload.
            comparisons.push(serde_json::json!({
                "result_id": other.result_id, "cache_key": other.cache_key,
                "source": other.source, "support": other.support, "provenance": other.provenance,
                "operation": other.operation, "algorithm_version": other.algorithm_version,
                "completeness": other.completeness, "track_count": other.track_count,
                "detection_count": other.detection_count, "event_count": other.event_count,
                "report_preview": report_preview(&reference, &[]),
            }));
        }
        let report_id = format!("rpt-{}", uuid::Uuid::new_v4().simple());
        let staging = tempfile::Builder::new()
            .prefix(".texture-publish-")
            .tempdir_in(&target_dir)?;
        let staging_path = staging.path().join("verified.pptx");

        let repo_root = state.repo_root.clone();
        let policy = self.current_policy();
        let req_clone = req.clone();
        let staging_clone = staging_path.clone();
        let provenance_binding_worker = provenance_binding.clone();

        let render_meta = tokio::task::spawn_blocking(move || {
            generate_and_verify_staged_pptx(
                &repo_root,
                &staging_clone,
                &req_clone,
                &source_result,
                &comparisons,
                &provenance_binding_worker,
                &verified_ui_captures,
                &policy,
            )
        })
        .await
        .map_err(|err| ApiError::internal(format!("PPTX worker join error: {err}")))??;

        // Fence the filesystem publication and receipt against session replacement.
        let _registry = state.session_registry_transition.lock().await;
        let _transition = state.current_live_session_transition.lock().await;
        scope.ensure_current(state).await?;
        // Publish without a check-then-replace race if another exporter won the filename.
        let publish = if req.overwrite {
            fs::rename(&staging_path, &final_path)
        } else {
            fs::hard_link(&staging_path, &final_path)
        };
        publish.map_err(|err| match err.kind() {
            std::io::ErrorKind::AlreadyExists => ApiError::conflict_with_code(
                "pptx_output_already_exists",
                "Report name is already in use",
            ),
            _ => ApiError::internal(format!("Cannot publish verified report: {err}")),
        })?;

        let canonical_file = fs::canonicalize(&final_path).unwrap_or_else(|_| final_path.clone());
        let receipt = TopologicalPptxExportReceiptV2 {
            schema_version: TOPOLOGICAL_REPORT_PPTX_SCHEMA_V1.to_string(),
            report_id: report_id.clone(),
            download_path: format!("/v2/analysis/reports/pptx/{report_id}"),
            output_path: canonical_file.display().to_string(),
            size_bytes: render_meta.size_bytes,
            sha256: render_meta.sha256,
            slide_count: render_meta.slide_count,
            notes_count: render_meta.notes_count,
            embedded_image_count: render_meta.embedded_image_count,
            verified_zip_integrity: true,
            theme: req.theme,
            plot_provenance_summary: PlotProvenanceSummaryV2 {
                data_render_count: render_meta.data_render_count,
                ui_capture_count: render_meta.ui_capture_count,
            },
            provenance_binding: Some(provenance_binding),
            warnings: render_meta.warnings,
        };

        self.reports_by_id
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                report_id,
                ScopedTextureResource {
                    scope: scope.clone(),
                    value: StoredPptxReport {
                        receipt: receipt.clone(),
                        canonical_file_path: canonical_file,
                        sanitized_filename,
                    },
                },
            );

        Ok(receipt)
    }
}

// ── Path Security, Source Resolution & Cache Key ───────────────────────────

#[derive(Debug, Clone)]
struct ResolvedJobInput {
    source_summary: TextureSourceSummaryV2,
    provenance: TextureExecutionProvenanceV2,
    canonical_path: Option<PathBuf>,
    inline_payload: Option<serde_json::Value>,
}

type IncidentSources = BTreeMap<&'static str, ResolvedJobInput>;

/// Only the API may interpret file locations for the incident-wave controls.
/// W0 and W1 pass exactly the same admission and fingerprinting as the two
/// trajectory sources. A client cannot supply an internal worker path.
fn incident_source_specs(
    req: &CreateTextureAnalysisJobRequestV2,
) -> Result<BTreeMap<&'static str, TextureJobSourceSpecV2>, ApiError> {
    let mut specs = BTreeMap::new();
    let Some(params) = &req.parameters else {
        return Ok(specs);
    };
    let Some(raw) = params.get("incident_sources") else {
        return Ok(specs);
    };
    let case = params
        .pointer("/protocol/source_case")
        .and_then(|v| v.as_str());
    if req.operation.as_str() != "waveguide"
        || !matches!(case, Some("W4" | "W5"))
        || params
            .pointer("/protocol/reference_case")
            .and_then(|v| v.as_str())
            != Some("W2")
        || req.reference_source.is_none()
        || !raw.as_object().is_some_and(|sources| sources.len() == 2)
    {
        return Err(ApiError::bad_request(
            "incident_sources requires W1 and W0 for W4/W2 or W5/W2",
        ));
    }
    for case in ["W1", "W0"] {
        let source = raw
            .get(case)
            .ok_or_else(|| ApiError::bad_request(format!("Missing incident control {case}")))?;
        let spec = serde_json::from_value::<TextureJobSourceSpecV2>(source.clone())
            .map_err(|e| ApiError::bad_request(format!("Invalid control {case}: {e}")))?;
        if matches!(spec, TextureJobSourceSpecV2::ActiveSession { .. } | TextureJobSourceSpecV2::StudyResult { .. }) {
            return Err(ApiError::bad_request(
                "Incident controls require two recorded field series",
            ));
        }
        specs.insert(case, spec);
    }
    Ok(specs)
}

fn incident_worker_inputs(incident: &IncidentSources) -> Option<serde_json::Value> {
    if incident.is_empty() {
        return None;
    }
    let sources: serde_json::Map<String, serde_json::Value> = incident
        .iter()
        .map(|(case, item)| {
            let summary = &item.source_summary;
            (
                (*case).to_owned(),
                serde_json::json!({
                    "path": item.canonical_path.as_ref().map(|p| p.display().to_string()),
                    "stage_id": summary.stage_id,
                    "dataset_id": summary.dataset_id,
                    "fingerprint": summary.content_sha256,
                }),
            )
        })
        .collect();
    Some(serde_json::Value::Object(sources))
}

fn reject_dotdot_and_nul(raw: &str) -> Result<&Path, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ApiError::bad_request(
            "invalid_path: path must be non-empty and must not contain NUL bytes",
        ));
    }
    let p = Path::new(trimmed);
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(ApiError::bad_request(
                "invalid_path_traversal: parent directory '..' segments are forbidden",
            ));
        }
    }
    Ok(p)
}

// The host setting identifies a checkout subtree. Docker maps that exact
// directory to a separate writable mount and publishes its runtime path.
fn texture_script_output_root() -> Option<PathBuf> {
    std::env::var_os("FULLMAG_SCRIPT_OUTPUT_ROOT")
        .or_else(|| std::env::var_os("FULLMAG_SCRIPT_OUTPUT_DIRECTORY"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn allowed_read_roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in [
        Some(state.current_workspace_root.clone()),
        state.submit_store_root.clone(),
        texture_script_output_root(),
        Some(state.repo_root.join("public_docs")),
        Some(
            state
                .repo_root
                .join("packages")
                .join("fullmag-py")
                .join("tests")
                .join("fixtures"),
        ),
        crate::script::state_root(&state.repo_root).ok(),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(canon) = fs::canonicalize(&candidate) {
            if !roots.contains(&canon) {
                roots.push(canon);
            }
        }
    }
    roots
}

pub fn canonicalize_jailed_input_path(
    state: &AppState,
    raw_path: &str,
) -> Result<PathBuf, ApiError> {
    let candidate = reject_dotdot_and_nul(raw_path)?;
    let full = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        state.current_workspace_root.join(candidate)
    };

    // Walk prefix components before canonicalizing so we can return a dedicated symlink error
    // if any component is a symlink escaping the allowed roots.
    let canonical = fs::canonicalize(&full).map_err(|err| {
        ApiError::not_found_with_code(
            "artifact_path_not_found",
            format!(
                "input artifact path '{}' cannot be resolved: {err}",
                raw_path
            ),
        )
    })?;

    let roots = allowed_read_roots(state);
    if !roots.iter().any(|root| canonical.starts_with(root)) {
        return Err(ApiError::with_status_and_code(
            axum::http::StatusCode::FORBIDDEN,
            "path_outside_allowed_roots",
            format!(
                "canonicalized path '{}' escapes allowed server data roots",
                canonical.display()
            ),
        ));
    }
    Ok(canonical)
}

fn validate_pptx_filename(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err(ApiError::bad_request(
            "invalid_pptx_filename: output_filename must be a plain filename without path separators or '..'",
        ));
    }
    if !trimmed.to_ascii_lowercase().ends_with(".pptx") || trimmed.len() <= 5 {
        return Err(ApiError::bad_request(
            "invalid_pptx_filename: output_filename must end with '.pptx'",
        ));
    }
    Ok(trimmed.to_string())
}

fn resolve_writable_pptx_output_dir(
    state: &AppState,
    requested_dir: Option<&str>,
) -> Result<PathBuf, ApiError> {
    let mut allowed_writable = Vec::new();
    for root in [
        texture_script_output_root(),
        state.submit_store_root.clone(),
        crate::script::state_root(&state.repo_root).ok(),
        Some(state.current_workspace_root.clone()),
    ]
    .into_iter()
    .flatten()
    {
        let _ = fs::create_dir_all(&root);
        if let Ok(canon) = fs::canonicalize(&root) {
            if !canon.starts_with("/opt/fullmag/source") && !allowed_writable.contains(&canon) {
                allowed_writable.push(canon);
            }
        }
    }

    let default_dir = allowed_writable
        .first()
        .cloned()
        .ok_or_else(|| ApiError::internal("no writable PPTX export directory configured"))?;

    let Some(raw_dir) = requested_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        let reports_subdir = default_dir.join("reports");
        if !reports_subdir.exists() {
            fs::create_dir(&reports_subdir)?;
        }
        let canonical = fs::canonicalize(&reports_subdir)?;
        if canonical.parent() != Some(default_dir.as_path())
            || fs::symlink_metadata(&reports_subdir)?
                .file_type()
                .is_symlink()
        {
            return Err(ApiError::bad_request(
                "Report directory must remain inside the selected output root",
            ));
        }
        return Ok(canonical);
    };

    let rel_or_abs = reject_dotdot_and_nul(raw_dir)?;
    let candidate = if rel_or_abs.is_absolute() {
        rel_or_abs.to_path_buf()
    } else {
        default_dir.join(rel_or_abs)
    };
    if let Ok(meta) = fs::symlink_metadata(&candidate) {
        if meta.file_type().is_symlink() {
            return Err(ApiError::with_status_and_code(
                axum::http::StatusCode::FORBIDDEN,
                "path_outside_allowed_roots",
                "PPTX output_dir must not be a symlink",
            ));
        }
    }
    let canonical = fs::canonicalize(&candidate).map_err(|err| {
        ApiError::bad_request(format!(
            "PPTX output_dir '{}' does not exist: {err}",
            raw_dir
        ))
    })?;
    if !allowed_writable
        .iter()
        .any(|root| canonical.starts_with(root))
    {
        return Err(ApiError::with_status_and_code(
            axum::http::StatusCode::FORBIDDEN,
            "path_outside_allowed_roots",
            format!(
                "PPTX output_dir '{}' escapes allowed writable storage roots",
                canonical.display()
            ),
        ));
    }
    Ok(canonical)
}

fn fingerprint_path(path: &Path) -> Result<String, ApiError> {
    fn visit(path: &Path, digest: &mut Sha256) -> Result<(), ApiError> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_file() {
            digest.update(b"file:");
            digest.update(meta.len().to_le_bytes());
            digest.update(crate::script::stream_sha256_regular_file(path)?.as_bytes());
        } else if meta.is_dir() {
            let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
            entries.sort_by_key(|e| e.file_name());
            digest.update(b"dir:");
            digest.update((entries.len() as u64).to_le_bytes());
            for entry in entries {
                let name = entry.file_name();
                let bytes = name.as_encoded_bytes();
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
                visit(&entry.path(), digest)?;
            }
        } else {
            return Err(ApiError::unprocessable_with_code(
                "unsupported_texture_source",
                "Texture archives must contain only directories and regular files",
            ));
        }
        Ok(())
    }
    if path.is_file() {
        return crate::script::stream_sha256_regular_file(path).map_err(ApiError::from);
    }
    let mut digest = Sha256::new();
    digest.update(b"texture_archive_v2:");
    visit(path, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

async fn fingerprint_input(path: &Path) -> Result<String, ApiError> {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || fingerprint_path(&owned))
        .await
        .map_err(|e| ApiError::internal(format!("Cannot fingerprint texture source: {e}")))?
}

/// The run resolver can return an artifact folder, while the worker needs the
/// concrete field archive. Never take the first of several incompatible runs.
fn resolve_texture_archive(state: &AppState, raw: &str) -> Result<PathBuf, ApiError> {
    let source = canonicalize_jailed_input_path(state, raw)?;
    if source.is_file()
        || ["zarr.json", ".zgroup", ".zarray"]
            .iter()
            .any(|name| source.join(name).is_file())
    {
        return Ok(source);
    }
    let mut candidates = Vec::new();
    for entry in fs::read_dir(&source)? {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| {
                name.ends_with(".zarr")
                    || name.ends_with(".zarr.zip")
                    || name.ends_with(".h5")
                    || name.ends_with(".hdf5")
                    || name.ends_with(".skyrmion.json")
            })
        {
            candidates.push(path);
        }
    }
    match candidates.as_slice() {
        [path] => canonicalize_jailed_input_path(state, &path.display().to_string()),
        [] => Err(ApiError::not_found_with_code(
            "texture_archive_missing",
            "The selected run has no saved field archive. Select a Zarr, HDF5 or trajectory file.",
        )),
        _ => Err(ApiError::unprocessable_with_code(
            "texture_archive_ambiguous",
            "The selected folder has several texture inputs. Select the exact archive.",
        )),
    }
}

async fn resolve_and_validate_job_source(
    state: &Arc<AppState>,
    source: &TextureJobSourceSpecV2,
    req: &CreateTextureAnalysisJobRequestV2,
) -> Result<ResolvedJobInput, ApiError> {
    match source {
        TextureJobSourceSpecV2::StudyResult { identity } => {
            let object_id = req.object_id.as_deref().filter(|id| !id.trim().is_empty())
                .ok_or_else(|| ApiError::bad_request("Study texture analysis requires object_id"))?;
            let inline = crate::router_v2::handlers::persistence::solutions::study_state::resolve_study_texture_input(
                state.clone(), identity.clone(), object_id.to_owned(), req.support.clone().unwrap_or_default(),
            ).await?;
            let mut provenance = default_file_provenance();
            provenance.discretization = if inline["kind"] == "active_fem_snapshot" {
                "fem_tet4_p1".into()
            } else { "fdm".into() };
            Ok(ResolvedJobInput {
                source_summary: TextureSourceSummaryV2 {
                    source_id: format!("study:{}:{}:{}", identity.project_id, identity.run_id, identity.artifact_id),
                    source_kind: "saved_study".into(),
                    run_id: Some(identity.run_id.clone()),
                    stage_id: Some(identity.step_id.clone()),
                    dataset_id: Some(identity.artifact_id.clone()),
                    dataset_revision: Some(format!("sha256:{}", identity.artifact_sha256)),
                    session_id: None, session_epoch: None,
                    content_sha256: identity.artifact_sha256.clone(),
                    portable_content_sha256: Some(identity.artifact_sha256.clone()),
                },
                provenance, canonical_path: None, inline_payload: Some(inline),
            })
        }
        TextureJobSourceSpecV2::ActiveSession {
            stage_id,
            monitor_id,
            expected_scene_revision,
            expected_field_revision,
        } => {
            let req_ctx = crate::capture_current_live_request_context(state).await?;
            let snapshot = state
                .current_live_state
                .read()
                .await
                .clone()
                .ok_or_else(|| ApiError::not_found("no active live session"))?;
            let fence = crate::capture_current_live_request_context(state).await?;
            if snapshot.session.session_id != req_ctx.session_id
                || fence.session_id != req_ctx.session_id
                || fence.session_epoch != req_ctx.session_epoch
            {
                return Err(ApiError::conflict_with_code(
                    "texture_session_changed",
                    "Session changed while resolving the active texture source",
                ));
            }
            let stage = snapshot.stage_execution.as_ref().and_then(|execution| {
                let index = execution
                    .active_stage_index
                    .or_else(|| execution.completed_stage_indexes.last().copied())?;
                execution.stages.get(index)
            });
            let stream = state
                .live_textures
                .accepted_stream(&req_ctx.session_id, req_ctx.session_epoch);
            let observed_stage = stream
                .as_ref()
                .map(|(_, header)| header.step_id.as_str())
                .or_else(|| stage.and_then(|s| s.stage_id.as_deref()));
            if let Some(selected) = stage_id.as_deref() {
                let authored = stage
                    .filter(|s| s.stage_id.as_deref() == observed_stage)
                    .and_then(|s| s.authored_stage_id.as_deref());
                if ![observed_stage, authored].contains(&Some(selected)) {
                    return Err(ApiError::conflict_with_code("texture_stage_mismatch",
                        "The selected stage does not own the active field. Open the saved stage instead."));
                }
            }
            let stage_id = stage_id
                .clone()
                .or_else(|| observed_stage.map(str::to_owned));
            let scene = snapshot
                .scene_document
                .as_ref()
                .ok_or_else(|| ApiError::not_found("no authoring scene in current session"))?;
            if let Some(exp_scene) = expected_scene_revision {
                if *exp_scene != scene.revision {
                    return Err(ApiError::conflict_with_code(
                        "scene_revision_conflict",
                        format!(
                            "expected scene_revision {exp_scene}, actual {}",
                            scene.revision
                        ),
                    ));
                }
            }
            let actual_field_rev =
                crate::router_v2::handlers::sessions::status::field_quantity_revision(
                    &snapshot, "m",
                );
            if let Some(exp_field) = expected_field_revision {
                if *exp_field != actual_field_rev {
                    return Err(ApiError::conflict_with_code(
                        "field_revision_conflict",
                        format!("expected field_revision {exp_field}, actual {actual_field_rev}"),
                    ));
                }
            }
            let dom_gen =
                crate::router_v2::handlers::sessions::status::domain_generation_id(&snapshot)
                    .to_string();
            let is_fem = snapshot.fem_mesh.is_some()
                && !crate::router_v2::handlers::data::field_resolution::is_fdm_snapshot(&snapshot);
            let disc = if is_fem { "fem_tet4_p1" } else { "fdm" };
            let support = req.support.clone().unwrap_or_default();
            let object_id = req
                .object_id
                .as_deref()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    ApiError::bad_request("An active texture analysis requires object_id")
                })?;
            let mut inline = crate::analysis::live_texture_input::resolve_live_texture_input(
                &snapshot, object_id, &support,
            )?;
            inline["session_id"] = serde_json::json!(req_ctx.session_id);
            inline["session_epoch"] = serde_json::json!(req_ctx.session_epoch);
            inline["scene_revision"] = serde_json::json!(scene.revision);
            inline["mesh_revision"] = serde_json::json!(snapshot.mesh_revision);
            inline["monitor_id"] = serde_json::json!(monitor_id);
            inline["stage_id"] = serde_json::json!(stage_id);
            let content_sha256 = sha256_hex_bytes(inline.to_string().as_bytes());
            let portable_content_sha256 = portable_live_texture_sha256(&inline)?;
            Ok(ResolvedJobInput {
                source_summary: TextureSourceSummaryV2 {
                    source_id: format!("session:{}:e{}", req_ctx.session_id, req_ctx.session_epoch),
                    source_kind: "active_session".to_string(),
                    run_id: snapshot.run.as_ref().map(|r| r.run_id.clone()),
                    stage_id: stage_id.clone(),
                    dataset_id: monitor_id.clone(),
                    dataset_revision: Some(format!("r{actual_field_rev}")),
                    session_id: Some(req_ctx.session_id),
                    session_epoch: Some(req_ctx.session_epoch),
                    content_sha256,
                    portable_content_sha256: Some(portable_content_sha256),
                },
                provenance: TextureExecutionProvenanceV2 {
                    requested_execution: TextureExecutionLaneProvenanceV2 {
                        backend: snapshot.session.requested_backend.clone(),
                        device: snapshot.session.requested_device.clone(),
                        precision: snapshot.session.requested_precision.clone(),
                        mode: snapshot.session.requested_mode.clone(),
                        lossy_fallback_used: false,
                    },
                    resolved_execution: TextureExecutionLaneProvenanceV2 {
                        backend: snapshot
                            .session
                            .resolved_backend
                            .clone()
                            .unwrap_or_else(|| if is_fem { "fem" } else { "fdm" }.to_string()),
                        device: snapshot
                            .session
                            .resolved_device
                            .clone()
                            .unwrap_or_else(|| "unknown".to_string()),
                        precision: snapshot
                            .session
                            .resolved_precision
                            .clone()
                            .unwrap_or_else(|| snapshot.session.precision.clone()),
                        mode: snapshot
                            .session
                            .resolved_mode
                            .clone()
                            .unwrap_or_else(|| snapshot.session.execution_mode.clone()),
                        lossy_fallback_used: snapshot.session.resolved_fallback.is_some(),
                    },
                    requested_analysis_device: TextureAnalysisDeviceV2::Cpu,
                    resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
                    discretization: disc.to_string(),
                    field_revision: Some(actual_field_rev.to_string()),
                    mesh_revision: Some(snapshot.mesh_revision.to_string()),
                    domain_generation_id: Some(dom_gen),
                    python_script: None,
                },
                canonical_path: None,
                inline_payload: Some(inline),
            })
        }
        TextureJobSourceSpecV2::SavedRun {
            run_id,
            stage_id,
            dataset_id,
            expected_dataset_revision,
        } => {
            if run_id.trim().is_empty()
                || run_id.contains("..")
                || run_id.contains('/')
                || run_id.contains('\\')
            {
                return Err(ApiError::bad_request(
                    "invalid_run_id: run_id must be a single safe identifier",
                ));
            }
            let folder = crate::router_v2::handlers::analysis::sessionless_data::resolve_run_or_folder_artifact_dir(
                state, run_id, None, None,
            ).await?;
            let run_path = resolve_texture_archive(state, &folder.display().to_string())?;
            let content_sha256 = fingerprint_input(&run_path).await?;
            let actual_rev = format!("sha256:{}", &content_sha256[..16]);
            if let Some(expected_rev) = expected_dataset_revision {
                if expected_rev != &actual_rev {
                    return Err(ApiError::conflict_with_code(
                        "dataset_revision_conflict",
                        format!(
                            "expected dataset_revision '{expected_rev}', actual '{actual_rev}'"
                        ),
                    ));
                }
            }
            Ok(ResolvedJobInput {
                source_summary: TextureSourceSummaryV2 {
                    source_id: format!("run:{run_id}"),
                    source_kind: "saved_run".to_string(),
                    run_id: Some(run_id.clone()),
                    stage_id: stage_id.clone(),
                    dataset_id: dataset_id.clone(),
                    dataset_revision: Some(actual_rev),
                    session_id: None,
                    session_epoch: None,
                    content_sha256,
                    portable_content_sha256: None,
                },
                provenance: default_file_provenance(),
                canonical_path: Some(run_path),
                inline_payload: None,
            })
        }
        TextureJobSourceSpecV2::ArtifactPath {
            path,
            stage_id,
            dataset_id,
        } => {
            let canonical = resolve_texture_archive(state, path)?;
            let content_sha256 = fingerprint_input(&canonical).await?;
            Ok(ResolvedJobInput {
                source_summary: TextureSourceSummaryV2 {
                    source_id: format!("artifact:{}", &content_sha256[..16]),
                    source_kind: "standalone_file".to_string(),
                    run_id: None,
                    stage_id: stage_id.clone(),
                    dataset_id: dataset_id.clone(),
                    dataset_revision: Some(format!("sha256:{}", &content_sha256[..16])),
                    session_id: None,
                    session_epoch: None,
                    content_sha256,
                    portable_content_sha256: None,
                },
                provenance: default_file_provenance(),
                canonical_path: Some(canonical),
                inline_payload: None,
            })
        }
    }
}

fn default_file_provenance() -> TextureExecutionProvenanceV2 {
    // An imported trajectory need not be a solver artifact or even have a known mesh.
    let unknown = TextureExecutionLaneProvenanceV2 {
        backend: "unknown".into(),
        device: "unknown".into(),
        precision: "unknown".into(),
        mode: "unknown".into(),
        lossy_fallback_used: false,
    };
    TextureExecutionProvenanceV2 {
        requested_execution: unknown.clone(),
        resolved_execution: unknown,
        requested_analysis_device: TextureAnalysisDeviceV2::Cpu,
        resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
        discretization: "unknown".into(),
        field_revision: None,
        mesh_revision: None,
        domain_generation_id: None,
        python_script: None,
    }
}

fn compute_job_cache_key(
    req: &CreateTextureAnalysisJobRequestV2,
    input: &ResolvedJobInput,
    reference: Option<&ResolvedJobInput>,
    incident: &IncidentSources,
) -> String {
    // Strip non-semantic control hints like `force_recompute` or `palette` from cache key!
    let mut clean_params = req.parameters.clone().unwrap_or(serde_json::Value::Null);
    if let Some(obj) = clean_params.as_object_mut() {
        obj.remove("force_recompute");
        obj.remove("colormap");
        obj.remove("palette");
    }
    let key_preimage = serde_json::json!({
        "algorithm_version": "magnetic_textures_worker.v2",
        "operation": req.operation.as_str(),
        "source_id": input.source_summary.source_id,
        "source_sha256": input.source_summary.content_sha256,
        "source_revision": input.source_summary.dataset_revision,
        "stage_id": input.source_summary.stage_id,
        "dataset_id": input.source_summary.dataset_id,
        "reference": reference.map(|r| &r.source_summary),
        "incident_controls": incident.iter().map(|(case, item)| (*case, &item.source_summary))
            .collect::<BTreeMap<_, _>>(),
        "requested_analysis_device": req.analysis_device,
        "object_id": req.object_id,
        "support": req.support,
        "resolved_analysis_device": "cpu",
        "discretization": input.provenance.discretization,
        "phasor_convention": req.phasor_convention.unwrap_or_default().as_str(),
        "parameters": clean_params,
    });
    sha256_hex_bytes(key_preimage.to_string().as_bytes())
}

fn terminate_subprocess_pid(pid: u32) {
    #[cfg(unix)]
    {
        let _ = ProcessCommand::new("kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
    #[cfg(windows)]
    {
        let _ = ProcessCommand::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .status();
    }
}

fn resolve_python_executable() -> String {
    std::env::var("FULLMAG_PYTHON")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "python3".to_string())
}

fn build_pythonpath_env(repo_root: &Path) -> String {
    let mut parts = Vec::new();
    let pkg_src = repo_root.join("packages").join("fullmag-py").join("src");
    if pkg_src.is_dir() {
        parts.push(pkg_src.display().to_string());
    }
    if let Ok(existing) = std::env::var("PYTHONPATH") {
        if !existing.is_empty() {
            parts.push(existing);
        }
    }
    parts.join(if cfg!(windows) { ";" } else { ":" })
}

#[allow(clippy::too_many_arguments)]
fn run_python_texture_job_worker(
    repo_root: &Path,
    job_id: &str,
    cache_key: &str,
    req: &CreateTextureAnalysisJobRequestV2,
    input: &ResolvedJobInput,
    reference: Option<&ResolvedJobInput>,
    incident: &IncidentSources,
    policy: &TextureJobSupervisorPolicy,
    cancel: &PythonHelperCancelHandle,
) -> Result<StoredTextureResult, (String, String)> {
    let scratch = tempfile::Builder::new()
        .prefix("fullmag-texjob-")
        .tempdir()
        .map_err(|e| ("staging_io_error".to_string(), e.to_string()))?;
    let staging_dir = scratch.path();
    let req_path = staging_dir.join("request.json");
    let out_path = staging_dir.join("output.staging.json");

    let mut worker_parameters = req.parameters.clone();
    if let Some(fields) = worker_parameters.as_mut().and_then(|p| p.as_object_mut()) {
        fields.remove("incident_sources");
    }
    let worker_payload = serde_json::json!({
        "incident_sources": incident_worker_inputs(incident),
        "job_id": job_id,
        "cache_key": cache_key,
        "operation": req.operation.as_str(),
        "stage_id": input.source_summary.stage_id,
        "dataset_id": if input.canonical_path.is_some() { input.source_summary.dataset_id.as_deref() } else { None },
        "reference_stage_id": reference.and_then(|r| r.source_summary.stage_id.as_deref()),
        "reference_dataset_id": reference.and_then(|r| r.source_summary.dataset_id.as_deref()),
        "reference_inline_payload": reference.and_then(|r| r.inline_payload.as_ref()),
        "source_path": input.canonical_path.as_ref().map(|p| p.display().to_string()),
        "inline_payload": input.inline_payload,
        "reference_path": reference.and_then(|r| r.canonical_path.as_ref().map(|p| p.display().to_string())),
        "object_id": req.object_id,
        "support": req.support,
        "phasor_convention": req.phasor_convention.unwrap_or_default().as_str(),
        "parameters": worker_parameters,
        "max_memory_bytes": policy.max_worker_memory_bytes,
    });
    fs::write(&req_path, worker_payload.to_string())
        .map_err(|e| ("staging_io_error".to_string(), e.to_string()))?;

    let result = execute_supervised_python_script(
        repo_root,
        TEXTURE_JOB_PYTHON_DRIVER,
        &[
            req_path.display().to_string(),
            out_path.display().to_string(),
        ],
        policy,
        cancel,
    );

    let mut parsed = match result {
        Ok(()) => {
            let bytes = read_bounded_worker_output(&out_path, policy.max_stdout_bytes)?;
            serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| {
                (
                    "worker_invalid_json".to_string(),
                    format!("Python worker output JSON invalid: {e}"),
                )
            })?
        }
        Err(err) => {
            return Err(err);
        }
    };

    for source in std::iter::once(input)
        .chain(reference)
        .chain(incident.values())
    {
        if let Some(path) = &source.canonical_path {
            let actual = fingerprint_path(path)
                .map_err(|e| ("source_read_failed".into(), format!("{e:?}")))?;
            if actual != source.source_summary.content_sha256 {
                return Err((
                    "source_changed".into(),
                    "Input changed during analysis. Retry with a closed dataset".into(),
                ));
            }
        }
    }
    // JSON and sidecar share the worker output budget. The sidecar path is
    // derived only from the private supervisor output path.
    let json_len = fs::metadata(&out_path)
        .map_err(|e| ("worker_missing_output".into(), e.to_string()))?.len();
    let remaining = policy.max_stdout_bytes.saturating_sub(usize::try_from(json_len).unwrap_or(usize::MAX));
    let sidecars = super::texture_binary_sidecar::take_sidecar_blocks(
        &mut parsed, &out_path.with_extension("blocks.bin"), remaining)?;
    let mut stored = materialize_stored_result_from_worker_json(cache_key, req, input, parsed)?;
    for (descriptor, bytes) in sidecars {
        let id = descriptor.block_id.clone();
        if stored.binary_blocks.contains_key(&id) {
            return Err(invalid_worker(format!("Duplicate binary block {id}")));
        }
        stored.manifest.blocks.push(descriptor.clone());
        stored.binary_blocks.insert(id, (descriptor, bytes));
    }
    // Reproduce the exact, validated selection without interpolating user strings into source.
    if input.canonical_path.is_some() && reference.is_none_or(|r| r.canonical_path.is_some()) {
        let encoded = base64::engine::general_purpose::STANDARD.encode(worker_payload.to_string());
        let invocation = if req.parameters.as_ref().and_then(|p| p.get("waveguide_map")).is_some() {
            "from pathlib import Path\nresult = execute_texture_analysis_job(spec, binary_output_path=Path('waveguide_map.blocks.bin'))\n"
        } else {
            "result = execute_texture_analysis_job(spec)\n"
        };
        stored.manifest.provenance.python_script = Some(format!(
            "import json, base64\nfrom fullmag.analysis.textures.worker import execute_texture_analysis_job\nspec = json.loads(base64.b64decode('{encoded}'))\n{invocation}"
        ));
    }
    Ok(stored)
}

/// Read at most the admitted output budget plus one sentinel byte.
fn read_bounded_worker_output(path: &Path, limit: usize) -> Result<Vec<u8>, (String, String)> {
    let file = File::open(path).map_err(|error| (
        "worker_missing_output".to_string(),
        format!("Python worker output is unavailable: {error}"),
    ))?;
    let mut bytes = Vec::new();
    let max_read = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    file.take(max_read).read_to_end(&mut bytes).map_err(|error| (
        "worker_output_read_failed".to_string(), error.to_string(),
    ))?;
    if bytes.len() > limit {
        return Err(("worker_output_limit_exceeded".to_string(),
            "Python worker output exceeded byte budget".to_string()));
    }
    Ok(bytes)
}

/// Drain stderr while the child runs, retaining only the diagnostic prefix.
fn drain_worker_stderr(mut stderr: impl Read) -> Vec<u8> {
    const LIMIT: usize = 64 * 1024;
    let mut retained = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                let keep = count.min(LIMIT - retained.len());
                retained.extend_from_slice(&buffer[..keep]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    retained
}

pub(crate) fn execute_supervised_python_script(
    repo_root: &Path,
    script_code: &str,
    extra_args: &[String],
    policy: &TextureJobSupervisorPolicy,
    cancel: &PythonHelperCancelHandle,
) -> Result<(), (String, String)> {
    if cancel.is_cancelled() {
        return Err((
            "texture_job_cancelled".to_string(),
            "job cancelled before worker start".to_string(),
        ));
    }

    let mut cmd = ProcessCommand::new(resolve_python_executable());
    crate::compute_operator_env::remove_local_compute_operator_token(&mut cmd);
    cmd.arg("-B").arg("-c").arg(script_code);
    cmd.args(extra_args)
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("OMP_NUM_THREADS", "1")
        .env("MKL_NUM_THREADS", "1");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let pythonpath = build_pythonpath_env(repo_root);
    if !pythonpath.is_empty() {
        cmd.env("PYTHONPATH", pythonpath);
    }

    let mut child = cmd.spawn().map_err(|err| {
        (
            "python_worker_spawn_failed".to_string(),
            format!("failed to spawn supervised Python worker: {err}"),
        )
    })?;
    // A full stderr pipe must never prevent the worker from exiting.
    let stderr = child.stderr.take().expect("piped Python stderr");
    let (stderr_tx, stderr_rx) = std::sync::mpsc::sync_channel(1);
    if let Err(error) = std::thread::Builder::new()
        .name("texture-worker-stderr".into())
        .spawn(move || { let _ = stderr_tx.send(drain_worker_stderr(stderr)); })
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(("python_worker_reader_failed".into(), error.to_string()));
    }
    let pid = child.id();
    *cancel
        .child_pid
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(pid);

    let deadline = Instant::now() + policy.timeout;
    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            *cancel
                .child_pid
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            return Err((
                "texture_job_cancelled".to_string(),
                "Python analysis worker cancelled".to_string(),
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    *cancel
                        .child_pid
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                    return Err((
                        "python_helper_timeout".to_string(),
                        format!(
                            "Python analysis worker exceeded {:?} timeout",
                            policy.timeout
                        ),
                    ));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                *cancel
                    .child_pid
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                return Err(("python_worker_wait_error".to_string(), err.to_string()));
            }
        }
    };

    *cancel
        .child_pid
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

    // An inherited descriptor in a descendant must not stall the API.
    let stderr_buf = stderr_rx.recv_timeout(Duration::from_millis(250)).unwrap_or_default();
    if !status.success() {
        let stderr_text = String::from_utf8_lossy(&stderr_buf).trim().to_string();
        let code = if stderr_text.contains("MemoryError") || status.code() == Some(137) {
            "worker_memory_limit_exceeded"
        } else if stderr_text.contains("ERR_CODE:") {
            stderr_text
                .lines()
                .find_map(|l| l.strip_prefix("ERR_CODE:"))
                .and_then(|rest| rest.split_once(':').map(|(c, _)| c.trim()))
                .unwrap_or("python_worker_failed")
        } else {
            "python_worker_failed"
        };
        return Err((
            code.to_string(),
            if stderr_text.is_empty() {
                format!("Python worker exited with status {status}")
            } else {
                stderr_text
            },
        ));
    }
    Ok(())
}

type TextureWorkerError = (String, String);

fn invalid_worker(message: impl Into<String>) -> TextureWorkerError {
    ("worker_invalid_output".into(), message.into())
}

fn decode_value<T: serde::de::DeserializeOwned>(
    value: &serde_json::Value,
    name: &str,
) -> Result<T, TextureWorkerError> {
    serde_json::from_value(value.clone()).map_err(|e| invalid_worker(format!("{name}: {e}")))
}

fn decode_measurement<T: serde::de::DeserializeOwned>(
    raw: &serde_json::Value,
    name: &str,
    provenance: &TextureExecutionProvenanceV2,
) -> Result<Option<T>, TextureWorkerError> {
    let Some(mut item) = raw.get(name).filter(|v| !v.is_null()).cloned() else {
        return Ok(None);
    };
    let map = item.as_object_mut().ok_or_else(|| invalid_worker(name))?;
    map.insert("provenance".into(), serde_json::json!(provenance));
    decode_value(&item, name).map(Some)
}

fn measured_support(
    raw: &serde_json::Value,
) -> Result<Option<TextureSupportSummaryV2>, TextureWorkerError> {
    let mut support = raw["manifest"]["support"].clone();
    if support.is_null() {
        return Ok(None);
    }
    let periodic: [bool; 2] = decode_value(&support["periodic_axes"], "periodic_axes")?;
    if !matches!(support["plane"].as_str(), Some("xy" | "xz" | "yz")) {
        return Err(invalid_worker("Unknown measurement plane"));
    }
    let axes = super::texture_support::texture_periodic_axes(
        decode_value(&support["u_axis"], "u_axis")?,
        decode_value(&support["v_axis"], "v_axis")?,
        periodic,
    );
    let bounds = super::texture_support::texture_periodic_bounds(&support);
    support["periodic_bounds_uv_m"] = serde_json::json!(bounds);
    support["cell_size_m"] = support["cell_size_uv_m"].clone();
    support["periodic_axes"] = serde_json::json!(axes);
    support["normal"] = support["normal_axis"].clone();
    support["slice_mode"] = serde_json::json!(match support["slice_mode"].as_str() {
        Some("fdm_layer") => "layer_index",
        Some("fem_exact_plane") => "coordinate",
        Some("z_average_legacy") => "slab_average",
        _ => return Err(invalid_worker("Unknown slice method")),
    });
    if !support["roi_bounds_uv_m"].is_null() {
        let [u_min_m, u_max_m, v_min_m, v_max_m]: [f64; 4] =
            decode_value(&support["roi_bounds_uv_m"], "bounds")?;
        support["roi_bounds_m"] = serde_json::json!(TextureRoiBoundsV2 {
            u_min_m,
            u_max_m,
            v_min_m,
            v_max_m
        });
    }
    decode_value(&support, "support").map(Some)
}

fn measured_completeness(
    raw: &serde_json::Value,
) -> Result<TextureResultCompletenessV2, TextureWorkerError> {
    let recorded: u64 = decode_value(&raw["recorded_sample_count"], "recorded_sample_count")?;
    let planned: Option<u64> = decode_value(&raw["planned_sample_count"], "planned_sample_count")?;
    let declared: bool = decode_value(&raw["is_complete"], "is_complete")?;
    let mut gaps = Vec::new();
    if let Some(items) = raw.get("gaps").or_else(|| raw["manifest"].get("gaps")) {
        for gap in items
            .as_array()
            .ok_or_else(|| invalid_worker("Invalid gaps"))?
        {
            if let Some(sequence) = gap["sequence"].as_u64() {
                let time: Option<f64> = decode_value(&gap["time_s"], "gap.time_s")?;
                let reasons: Vec<String> = decode_value(&gap["reason_codes"], "gap.reason_codes")?;
                gaps.push(TextureGapRecordV2 {
                    first_missing_sequence: sequence,
                    last_missing_sequence: sequence,
                    t_begin_s: time,
                    t_end_s: time,
                    reason: reasons.join(", "),
                });
            } else {
                gaps.push(decode_value(gap, "gap")?);
            }
        }
    }
    let count = planned
        .unwrap_or(recorded)
        .saturating_sub(recorded)
        .max(gaps.len() as u64);
    Ok(TextureResultCompletenessV2 {
        is_complete: declared
            && raw["manifest"]["complete"] != false
            && count == 0
            && planned == Some(recorded),
        planned_sample_count: planned,
        recorded_sample_count: recorded,
        gap_count: count,
        gaps,
    })
}

fn materialize_stored_result_from_worker_json(
    cache_key: &str,
    req: &CreateTextureAnalysisJobRequestV2,
    input: &ResolvedJobInput,
    raw: serde_json::Value,
) -> Result<StoredTextureResult, (String, String)> {
    let mut provenance = input.provenance.clone();
    provenance.requested_analysis_device = req.analysis_device;
    provenance.resolved_analysis_device = TextureAnalysisDeviceV2::Cpu;
    if raw["ok"] != true || raw["operation"].as_str() != Some(req.operation.as_str()) {
        return Err(invalid_worker("Unsuccessful or mismatched worker response"));
    }
    let support = measured_support(&raw)?;
    if let Some(s) = &support {
        provenance.discretization = s.discretization.clone();
    }
    let origin = &raw["manifest"]["provenance"];
    if input.canonical_path.is_some() {
        for (field, lane) in [
            ("requested_execution", &mut provenance.requested_execution),
            ("resolved_execution", &mut provenance.resolved_execution),
        ] {
            if let Some(info) = origin[field].as_object() {
                for (key, dest) in [
                    ("backend", &mut lane.backend),
                    ("device", &mut lane.device),
                    ("precision", &mut lane.precision),
                    ("mode", &mut lane.mode),
                ] {
                    if let Some(value) = info.get(key).and_then(|v| v.as_str()) {
                        *dest = value.to_owned();
                    }
                }
                lane.lossy_fallback_used = info
                    .get("lossy_fallback_used")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
            }
        }
    }
    let tracks: Vec<TextureTrackSummaryV2> = decode_value(&raw["tracks"], "tracks")?;
    let samples: Vec<TextureTrackSampleSummaryV2> = decode_value(&raw["samples"], "samples")?;
    let events: Vec<TextureEventSummaryV2> = decode_value(&raw["events"], "events")?;

    let mut binary_blocks: BTreeMap<String, (TextureBinaryBlockDescriptorV2, Vec<u8>)> =
        BTreeMap::new();
    let mut block_descriptors = Vec::new();

    // Always publish a compact binary trajectory block `[N, 3]` `(t_s, x_m, y_m)` when samples exist
    if !samples.is_empty() {
        let mut flat = Vec::with_capacity(samples.len() * 3);
        for s in &samples {
            flat.push(s.source_time_s);
            flat.push(s.unwrapped_m[0]);
            flat.push(s.unwrapped_m[1]);
        }
        let (desc, bytes) = encode_fmtb_f64_block(
            "tracks_txy",
            "track_positions_txy",
            vec![samples.len() as u64, 3],
            "s,m,m",
            &flat,
        );
        block_descriptors.push(desc.clone());
        binary_blocks.insert("tracks_txy".to_string(), (desc, bytes));
    }

    let blocks = raw["raw_blocks"]
        .as_array()
        .ok_or_else(|| invalid_worker("Missing numerical blocks"))?;
    for block in blocks {
        let id: String = decode_value(&block["block_id"], "block_id")?;
        let kind: String = decode_value(&block["kind"], "kind")?;
        let units: String = decode_value(&block["units"], "units")?;
        let shape: Vec<u64> = decode_value(&block["shape"], "shape")?;
        let values: Vec<Option<f64>> = decode_value(&block["values"], "values")?;
        if shape.is_empty()
            || shape.iter().try_fold(1u64, |n, &d| n.checked_mul(d)) != Some(values.len() as u64)
            || binary_blocks.contains_key(&id)
            || id.is_empty()
        {
            return Err(invalid_worker(format!("Invalid or duplicate block {id}")));
        }
        // Invalid spectral bins remain missing in the binary payload. Never compact an axis.
        let values: Vec<f64> = values.into_iter().map(|x| x.unwrap_or(f64::NAN)).collect();
        let (desc, bytes) = encode_fmtb_f64_block(id.clone(), kind, shape, units, &values);
        block_descriptors.push(desc.clone());
        binary_blocks.insert(id, (desc, bytes));
    }

    let mode_classification = decode_measurement(&raw, "mode_classification", &provenance)?;
    let thiele_fit = decode_measurement(&raw, "thiele_fit", &provenance)?;
    let bicoherence_3ms = decode_measurement(&raw, "bicoherence_3ms", &provenance)?;
    let detection_count = decode_value(&raw["detection_count"], "detection_count")?;
    let warnings = decode_value(&raw["warnings"], "warnings")?;
    let completeness = measured_completeness(&raw)?;
    let mut summary = raw["summary"].clone();
    if let Some(detections) = raw.get("detections") {
        summary["detections"] = detections.clone();
    }
    let manifest = TextureAnalysisResultManifestV2 {
        schema_version: TEXTURE_RESULT_SCHEMA_V1.to_string(),
        result_id: String::new(),
        cache_key: cache_key.to_string(),
        operation: req.operation,
        algorithm_version: "magnetic_textures_worker.v2".to_string(),
        source: input.source_summary.clone(),
        support,
        provenance,
        completeness,
        track_count: tracks.len() as u64,
        detection_count,
        event_count: events.len() as u64,
        summary,
        mode_classification,
        thiele_fit,
        bicoherence_3ms,
        blocks: block_descriptors,
        created_at_unix_ms: unix_ms_now(),
        warnings,
    };

    Ok(StoredTextureResult {
        report_settings_sha256: report_settings_sha256(req),
        manifest,
        tracks,
        samples,
        events,
        binary_blocks,
    })
}

fn verify_png_header(bytes: &[u8], slot_id: &str) -> Result<(u32, u32), ApiError> {
    if bytes.len() < 24 || &bytes[0..8] != PNG_SIGNATURE || &bytes[12..16] != b"IHDR" {
        return Err(ApiError::bad_request(format!(
            "ui_capture '{slot_id}' is not a valid PNG image"
        )));
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return Err(ApiError::bad_request(format!(
            "ui_capture '{slot_id}' has zero PNG dimension ({width}x{height})"
        )));
    }
    Ok((width, height))
}

struct VerifiedStagedPptxMeta {
    size_bytes: u64,
    sha256: String,
    slide_count: u32,
    notes_count: u32,
    embedded_image_count: u32,
    data_render_count: u32,
    ui_capture_count: u32,
    warnings: Vec<String>,
}

// Borrow the measured arrays while serializing. Large reports must not clone
// the result or allocate a second complete JSON string in the API process.
#[derive(serde::Serialize)]
struct TextureReportSpec<'a, M: ?Sized, S> {
    output_path: String,
    meta_json_path: String,
    theme: &'a str,
    title: &'a str,
    include_sections: &'a [String],
    manifest: &'a M,
    samples: &'a [S],
    selected_mode_ids: &'a [String],
    comparison_results: &'a [serde_json::Value],
    report_preview: serde_json::Value,
    provenance_binding: Option<&'a TopologicalPptxProvenanceBindingV2>,
    ui_captures: &'a [serde_json::Value],
}

fn generate_and_verify_staged_pptx(
    repo_root: &Path,
    staging_pptx_path: &Path,
    req: &TopologicalPptxExportRequestV2,
    result: &StoredTextureResult,
    comparisons: &[serde_json::Value],
    provenance_binding: &TopologicalPptxProvenanceBindingV2,
    verified_ui_captures: &[(String, String, Vec<u8>)],
    policy: &TextureJobSupervisorPolicy,
) -> Result<VerifiedStagedPptxMeta, ApiError> {
    let scratch = tempfile::Builder::new().prefix("fullmag-pptx-").tempdir()?;
    let temp_dir = scratch.path();
    let spec_json_path = temp_dir.join("pptx_request.json");
    let meta_json_path = temp_dir.join("pptx_meta.json");

    let mut ui_files = Vec::new();
    for (idx, (slot_id, label, bytes)) in verified_ui_captures.iter().enumerate() {
        let img_path = temp_dir.join(format!("ui_capture_{idx}.png"));
        let mut f = File::create(&img_path)?;
        f.write_all(bytes)?;
        ui_files.push(serde_json::json!({
            "slot_id": slot_id,
            "label": label,
            "path": img_path.display().to_string(),
            "sha256": sha256_hex_bytes(bytes),
        }));
    }

    let spec = TextureReportSpec {
        output_path: staging_pptx_path.display().to_string(),
        meta_json_path: meta_json_path.display().to_string(),
        theme: req.theme.as_str(),
        title: req.title.as_deref().unwrap_or("Magnetic Textures & Topological Excitation Report"),
        include_sections: &req.include_sections,
        manifest: &result.manifest,
        samples: &result.samples,
        selected_mode_ids: &req.selected_mode_ids,
        comparison_results: comparisons,
        report_preview: report_preview(result, &req.selected_mode_ids),
        provenance_binding: Some(provenance_binding),
        ui_captures: &ui_files,
    };
    let mut spec_file = std::io::BufWriter::new(File::create(&spec_json_path)?);
    serde_json::to_writer(&mut spec_file, &spec)
        .map_err(|error| ApiError::internal(format!("Serialize texture report: {error}")))?;
    spec_file.flush()?;
    drop(spec_file);

    let cancel = PythonHelperCancelHandle::new();
    let run_res = execute_supervised_python_script(
        repo_root,
        PPTX_REPORT_PYTHON_DRIVER,
        &[spec_json_path.display().to_string()],
        policy,
        &cancel,
    );
    if let Err((code, msg)) = run_res {
        let _ = fs::remove_file(staging_pptx_path);
        return Err(ApiError::unprocessable_with_code(code, msg));
    }

    let meta_bytes = fs::read(&meta_json_path).map_err(|e| {
        let _ = fs::remove_file(staging_pptx_path);
        ApiError::internal(format!(
            "PPTX helper did not emit verification metadata: {e}"
        ))
    })?;

    let meta_val: serde_json::Value = serde_json::from_slice(&meta_bytes).map_err(|e| {
        let _ = fs::remove_file(staging_pptx_path);
        ApiError::internal(format!("PPTX verification metadata invalid JSON: {e}"))
    })?;

    // Rust-side independent ZIP/OOXML signature & content verification on staged file!
    let pptx_bytes = fs::read(staging_pptx_path)
        .map_err(|e| ApiError::internal(format!("staged PPTX missing: {e}")))?;
    if pptx_bytes.len() < 128
        || &pptx_bytes[0..4] != b"PK\x03\x04"
        || !pptx_bytes
            .windows(b"[Content_Types].xml".len())
            .any(|w| w == b"[Content_Types].xml")
        || !pptx_bytes
            .windows(b"ppt/presentation.xml".len())
            .any(|w| w == b"ppt/presentation.xml")
        || !pptx_bytes
            .windows(b"ppt/slides/slide1.xml".len())
            .any(|w| w == b"ppt/slides/slide1.xml")
    {
        let _ = fs::remove_file(staging_pptx_path);
        return Err(ApiError::internal(
            "staged PPTX failed Rust OOXML ZIP archive integrity check",
        ));
    }

    let sha256 = sha256_hex_bytes(&pptx_bytes);
    let count = |key: &str| {
        meta_val[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| ApiError::internal(format!("Invalid report audit count: {key}")))
    };
    let slide_count = count("slide_count")?;
    let notes_count = count("notes_count")?;
    let embedded_image_count = count("embedded_image_count")?;
    let data_render_count = count("data_render_count")?;
    let ui_capture_count = count("ui_capture_count")?;
    if meta_val["ok"] != true
        || meta_val["sha256"].as_str() != Some(sha256.as_str())
        || slide_count == 0
        || notes_count != slide_count
        || data_render_count.checked_add(ui_capture_count) != Some(embedded_image_count)
        || ui_capture_count as usize != verified_ui_captures.len()
    {
        return Err(ApiError::internal(
            "PPTX verification metadata does not match the output",
        ));
    }
    let warnings = serde_json::from_value(meta_val["warnings"].clone())
        .map_err(|e| ApiError::internal(format!("Invalid report warnings: {e}")))?;

    Ok(VerifiedStagedPptxMeta {
        size_bytes: pptx_bytes.len() as u64,
        sha256,
        slide_count,
        notes_count,
        embedded_image_count,
        data_render_count,
        ui_capture_count,
        warnings,
    })
}

const TEXTURE_JOB_PYTHON_DRIVER: &str = r#"
import json, sys
from pathlib import Path
request, output = map(Path, sys.argv[1:])
spec = json.loads(request.read_text(encoding="utf-8"))
try:
    if sys.platform.startswith("linux") and spec.get("max_memory_bytes"):
        import resource
        limit = int(spec["max_memory_bytes"])
        soft, hard = resource.getrlimit(resource.RLIMIT_AS)
        if hard != resource.RLIM_INFINITY:
            limit = min(limit, hard)
        resource.setrlimit(resource.RLIMIT_AS, (limit, hard))
    from fullmag.analysis.textures.worker import execute_texture_analysis_job
    result = execute_texture_analysis_job(spec, binary_output_path=output.with_suffix(".blocks.bin"))
    output.write_text(json.dumps(result, allow_nan=False), encoding="utf-8")
except ValueError as exc:
    sys.exit(str(exc) if str(exc).startswith("ERR_CODE:") else f"ERR_CODE:invalid_analysis_input:{exc}")
"#;

const PPTX_REPORT_PYTHON_DRIVER: &str = r#"
import json, sys
from pathlib import Path
from fullmag.analysis.textures.report_job import export_texture_report
spec = json.loads(Path(sys.argv[1]).read_text(encoding="utf-8"))
for attachment in spec["ui_captures"]:
    attachment["png_bytes"] = Path(attachment.pop("path")).read_bytes()
result = export_texture_report(spec)
Path(spec["meta_json_path"]).write_text(json.dumps(result, allow_nan=False), encoding="utf-8")
"#;

#[cfg(test)]
mod magnetic_textures_contracts {
    use super::*;
    use serde_json::json;

    #[test]
    fn report_settings_ignore_only_track_identity_and_presentation() {
        let mut a: CreateTextureAnalysisJobRequestV2 = serde_json::from_value(json!({
            "operation": "waveguide", "source": {"kind": "saved_run", "run_id": "a"},
            "parameters": {"track_id": "one", "waveguide": {"width_m": 1.0}}
        })).unwrap();
        let fingerprint = report_settings_sha256(&a);
        a.parameters.as_mut().unwrap()["track_id"] = json!("two");
        assert_eq!(fingerprint, report_settings_sha256(&a));
        a.parameters.as_mut().unwrap()["waveguide"]["width_m"] = json!(2.0);
        assert_ne!(fingerprint, report_settings_sha256(&a));
    }

    #[test]
    fn portable_live_texture_hash_binds_physics_not_session_counters() {
        let first = serde_json::json!({"kind":"active_session_snapshot","object_id":"film",
            "session_id":"a","session_epoch":1,"scene_revision":3,"field_revision":4,"mesh_revision":0,
            "stage_id":"pulse","step":5,"time_s":1e-12,"grid":{"nx":2,"ny":1,"nz":1},
            "active_mask":[true,true],"latest_magnetization":[1.0,0.0,0.0,0.0,1.0,0.0]});
        let mut reopened = first.clone();
        reopened["session_id"] = serde_json::json!("b");
        reopened["session_epoch"] = serde_json::json!(9);
        reopened["scene_revision"] = serde_json::json!(20);
        reopened["field_revision"] = serde_json::json!(30);
        reopened["mesh_revision"] = serde_json::json!(8);
        let hash = portable_live_texture_sha256(&first).unwrap();
        assert_eq!(hash, portable_live_texture_sha256(&reopened).unwrap());
        for (key, value) in [("object_id", serde_json::json!("other")),
            ("time_s", serde_json::json!(2e-12)), ("active_mask", serde_json::json!([true,false])),
            ("latest_magnetization", serde_json::json!([0.0,0.0,0.0,0.0,1.0,0.0]))] {
            let mut changed = reopened.clone();
            changed[key] = value;
            assert_ne!(hash, portable_live_texture_sha256(&changed).unwrap());
        }
        assert!(portable_live_texture_sha256(&serde_json::json!({"kind":"active_session_snapshot"})).is_err());
    }

    #[test]
    fn report_sources_require_the_same_identified_dataset() {
        let a = TextureSourceSummaryV2 {
            source_id: "run:a".into(), source_kind: "saved_run".into(),
            run_id: Some("a".into()), stage_id: Some("pulse".into()),
            dataset_id: Some("m".into()), dataset_revision: None,
            session_id: None, session_epoch: None, content_sha256: "a".repeat(64), portable_content_sha256: None,
        };
        let mut b = a.clone();
        b.source_id = "run:b".into();
        b.content_sha256 = "b".repeat(64);
        assert!(report_sources_compatible(&a, &b));
        b.dataset_id = Some("H".into());
        assert!(!report_sources_compatible(&a, &b));
        b.dataset_id = None;
        assert!(!report_sources_compatible(&a, &b));
        b = a.clone();
        b.content_sha256 = "invalid".into();
        assert!(!report_sources_compatible(&a, &b));
    }

    #[test]
    fn report_spec_serializes_borrowed_samples_without_unused_arrays() {
        let manifest = serde_json::json!({"result_id": "result-1"});
        let samples = vec![serde_json::json!({"track_id": "track-1", "source_time_s": 0.0})];
        let spec = TextureReportSpec {
            output_path: "report.pptx".into(),
            meta_json_path: "meta.json".into(),
            theme: "publication_light",
            title: "Test",
            include_sections: &[],
            manifest: &manifest,
            samples: &samples,
            selected_mode_ids: &[],
            comparison_results: &[],
            report_preview: serde_json::json!({}),
            provenance_binding: None,
            ui_captures: &[],
        };
        let mut bytes = Vec::new();
        serde_json::to_writer(&mut bytes, &spec).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["manifest"], manifest);
        assert_eq!(value["samples"][0], samples[0]);
        assert!(value.get("tracks").is_none());
        assert!(value.get("events").is_none());
    }

    #[test]
    fn identical_idle_faults_do_not_publish_repeated_revisions() {
        let store = LiveSessionTexturesStore::default();
        let mut revisions = store.subscribe_revisions();
        let initial = store.current_revision();
        store.record_live_fault("subscription", "waiting for source".into());
        assert_eq!(store.current_revision(), initial + 1);
        assert!(revisions.has_changed().unwrap());
        revisions.borrow_and_update();
        for _ in 0..100 {
            store.record_live_fault("subscription", "waiting for source".into());
        }
        assert_eq!(store.current_revision(), initial + 1);
        assert!(!revisions.has_changed().unwrap());
        store.record_live_fault("subscription", "source failed".into());
        assert_eq!(store.current_revision(), initial + 2);
        assert!(revisions.has_changed().unwrap());
    }

    #[test]
    fn report_preview_preserves_endpoints_and_bounds_record_count() {
        assert_eq!(report_preview_indices(0, 128), Vec::<usize>::new());
        assert_eq!(report_preview_indices(3, 128), vec![0, 1, 2]);
        let indices = report_preview_indices(1_000_000, 128);
        assert_eq!(indices.len(), 128);
        assert_eq!(indices.first(), Some(&0));
        assert_eq!(indices.last(), Some(&999_999));
        assert!(indices.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn changing_a_nested_chunk_invalidates_the_result_even_after_256_entries() {
        let temp = tempfile::tempdir().unwrap();
        for n in 0..260 {
            fs::write(temp.path().join(format!("attr-{n:03}")), b"x").unwrap();
        }
        let chunks = temp.path().join("z/m/c/1");
        fs::create_dir_all(&chunks).unwrap();
        let data = chunks.join("0");
        fs::write(&data, b"aa").unwrap();
        let before = fingerprint_path(temp.path()).unwrap();
        fs::write(&data, b"bb").unwrap();
        assert_ne!(before, fingerprint_path(temp.path()).unwrap());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&data, chunks.join("alias")).unwrap();
            assert!(fingerprint_path(temp.path()).is_err());
        }
    }

    #[test]
    fn incomplete_or_invalid_frames_never_become_complete() {
        let mut raw = json!({
            "planned_sample_count": 3, "recorded_sample_count": 3, "is_complete": true,
            "manifest": {"complete": false}, "gaps": []
        });
        assert!(!measured_completeness(&raw).unwrap().is_complete);
        raw["planned_sample_count"] = json!(5);
        assert_eq!(measured_completeness(&raw).unwrap().gap_count, 2);
        raw["planned_sample_count"] = json!(null);
        let unknown = measured_completeness(&raw).unwrap();
        assert!(!unknown.is_complete);
        assert!(unknown.planned_sample_count.is_none());
        raw["manifest"]["complete"] = json!(true);
        raw["planned_sample_count"] = json!(3);
        raw["gaps"] = json!([{"sequence":1,"reason_codes":["missing_frame"],"time_s":null}]);
        let result = measured_completeness(&raw).unwrap();
        assert!(!result.is_complete);
        assert_eq!(result.gaps[0].reason, "missing_frame");
        assert!(result.gaps[0].t_begin_s.is_none());
        raw["gaps"] = json!([]);
        assert!(measured_completeness(&raw).unwrap().is_complete);
        raw["gaps"] = json!([{"reason": "malformed"}]);
        assert!(measured_completeness(&raw).is_err());
    }

    #[test]
    fn incident_controls_must_be_a_pair_of_recorded_waveguide_sources() {
        let mut request: CreateTextureAnalysisJobRequestV2 = serde_json::from_value(json!({
            "operation": "waveguide",
            "source": {"kind":"artifact_path", "path":"w4.zarr"},
            "reference_source": {"kind":"artifact_path", "path":"w2.zarr"},
            "parameters": {
                "protocol": {"source_case":"W4", "reference_case":"W2"},
                "incident_sources": {
                    "W0": {"kind":"saved_run", "run_id":"baseline"},
                    "W1": {"kind":"artifact_path", "path":"w1.zarr", "stage_id":"propagate"}
                }
            }
        }))
        .unwrap();
        assert_eq!(incident_source_specs(&request).unwrap().len(), 2);
        request.parameters.as_mut().unwrap()["incident_sources"]["W1"] =
            json!({"kind":"active_session"});
        assert!(incident_source_specs(&request).is_err());
        request.parameters.as_mut().unwrap()["incident_sources"] =
            json!({"W0":{"path":"unchecked"}});
        assert!(incident_source_specs(&request).is_err());
        request.parameters = None;
        assert!(incident_source_specs(&request).unwrap().is_empty());
    }

    #[test]
    fn job_selection_and_reference_are_part_of_identity() {
        let request: CreateTextureAnalysisJobRequestV2 = serde_json::from_value(json!({
            "operation": "track",
            "source": {"kind":"artifact_path", "path":"measurement.zarr"}
        }))
        .unwrap();
        let mut input = ResolvedJobInput {
            source_summary: TextureSourceSummaryV2 {
                source_id: "artifact:1".into(),
                source_kind: "standalone_file".into(),
                run_id: None,
                stage_id: Some("pulse".into()),
                dataset_id: Some("m".into()),
                dataset_revision: None,
                session_id: None,
                session_epoch: None,
                content_sha256: "a".repeat(64),
                portable_content_sha256: None,
            },
            provenance: default_file_provenance(),
            canonical_path: Some("measurement.zarr".into()),
            inline_payload: None,
        };
        let original = input.clone();
        let key = compute_job_cache_key(&request, &input, None, &IncidentSources::new());
        input.source_summary.dataset_id = Some("m2".into());
        assert_ne!(
            key,
            compute_job_cache_key(&request, &input, None, &IncidentSources::new())
        );
        input.source_summary.dataset_id = Some("m".into());
        input.source_summary.stage_id = Some("relax".into());
        assert_ne!(
            key,
            compute_job_cache_key(&request, &input, None, &IncidentSources::new())
        );
        assert_ne!(
            compute_job_cache_key(&request, &input, Some(&input), &IncidentSources::new()),
            compute_job_cache_key(&request, &input, Some(&original), &IncidentSources::new())
        );
        let mut controls = IncidentSources::from([("W0", original.clone()), ("W1", input.clone())]);
        let before = compute_job_cache_key(&request, &input, None, &controls);
        controls
            .get_mut("W1")
            .unwrap()
            .source_summary
            .content_sha256 = "b".repeat(64);
        assert_ne!(
            before,
            compute_job_cache_key(&request, &input, None, &controls)
        );
        let payload = incident_worker_inputs(&controls).unwrap();
        assert_eq!(payload["W1"]["path"], "measurement.zarr");
        assert_eq!(payload["W1"]["fingerprint"], "b".repeat(64));
        let malformed =
            json!({"operation":"track", "ok":true, "tracks":[{}], "events":[], "samples":[]});
        let error = materialize_stored_result_from_worker_json(&key, &request, &input, malformed);
        assert!(matches!(error, Err((ref code, _)) if code == "worker_invalid_output"));
    }
}

#[cfg(test)]
mod texture_worker_bounds_tests {
    #[test]
    fn texture_worker_output_is_bounded_before_allocation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("output.json");
        std::fs::write(&path, b"12345").unwrap();
        assert_eq!(super::read_bounded_worker_output(&path, 5).unwrap(), b"12345");
        assert_eq!(super::read_bounded_worker_output(&path, 4).unwrap_err().0,
            "worker_output_limit_exceeded");
        assert_eq!(super::read_bounded_worker_output(&dir.path().join("missing"), 4)
            .unwrap_err().0, "worker_missing_output");
    }

    #[test]
    fn texture_worker_drains_stderr_beyond_the_retained_prefix() {
        let mut bytes = std::io::Cursor::new(vec![b'x'; 200_000]);
        let retained = super::drain_worker_stderr(&mut bytes);
        assert_eq!(retained.len(), 64 * 1024);
        assert_eq!(bytes.position(), 200_000);
    }

    #[test]
    fn texture_worker_noisy_stderr_does_not_deadlock() {
        let policy = super::TextureJobSupervisorPolicy {
            timeout: std::time::Duration::from_secs(10),
            ..Default::default()
        };
        let cancel = crate::types::PythonHelperCancelHandle::new();
        let result = super::execute_supervised_python_script(
            std::path::Path::new("."),
            "import sys; sys.stderr.write('x' * 200000); sys.exit(7)",
            &[], &policy, &cancel,
        );
        assert_eq!(result.unwrap_err().0, "python_worker_failed");
    }
}

#[cfg(test)]
mod texture_job_realtime_tests {
    use super::*;
    use axum::{body::Body, http::{Request, StatusCode}};
    use tower::ServiceExt;

    #[tokio::test]
    async fn job_scope_watch_detects_same_context_reimport_and_finishes_cleanly() {
        for session_id in [Some("session".to_string()), None] {
            let epoch = Arc::new(AtomicU64::new(7));
            let (closed_tx, closed_rx) = tokio::sync::watch::channel(false);
            let (_finished_tx, finished_rx) = tokio::sync::oneshot::channel();
            let scope = TextureJobScope { session_id, epoch: 7 };
            let watcher = tokio::spawn(wait_for_texture_job_scope_retirement(
                scope, epoch.clone(), closed_rx, finished_rx,
            ));
            // Re-import changes the incarnation without closing the context.
            epoch.store(8, Ordering::Release);
            assert!(tokio::time::timeout(Duration::from_secs(2), watcher)
                .await.unwrap().unwrap());
            assert!(!*closed_tx.borrow());
        }

        let epoch = Arc::new(AtomicU64::new(7));
        let (_closed_tx, closed_rx) = tokio::sync::watch::channel(false);
        let (finished_tx, finished_rx) = tokio::sync::oneshot::channel();
        finished_tx.send(()).unwrap();
        let scope = TextureJobScope { session_id: Some("session".to_string()), epoch: 7 };
        assert!(!wait_for_texture_job_scope_retirement(scope, epoch, closed_rx, finished_rx).await);
    }

    fn queued_job(id: &str) -> TextureAnalysisJobResourceV2 {
        TextureAnalysisJobResourceV2 {
            schema_version: TEXTURE_JOB_SCHEMA_V1.to_string(),
            job_id: id.to_string(),
            operation: TextureJobOperationV2::Track,
            status: TextureJobStatusV2::Queued,
            cache_key: "a".repeat(64),
            cache_hit: false,
            progress_fraction: 0.0,
            progress_message: None,
            result_id: None,
            requested_analysis_device: TextureAnalysisDeviceV2::Cpu,
            resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
            created_at_unix_ms: 1,
            updated_at_unix_ms: 1,
            finished_at_unix_ms: None,
            error_code: None,
            error_message: None,
            warnings: Vec::new(),
        }
    }

    async fn next_job_event(
        rx: &mut tokio::sync::broadcast::Receiver<crate::types::CurrentLiveRealtimeEvent>,
    ) -> serde_json::Value {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let record = rx.recv().await.expect("session realtime channel");
                let event: serde_json::Value = serde_json::from_str(&record.json).unwrap();
                if event["type"] == "resource.batch_changed" &&
                    event["payload"]["changes"][0]["resource"] == "analysis_texture_jobs"
                {
                    return event;
                }
            }
        }).await.expect("texture job invalidation")
    }

    #[test]
    fn results_cache_and_reports_are_scoped_to_session_and_epoch() {
        let supervisor = TextureJobSupervisor::new();
        let owner = TextureJobScope {
            session_id: Some("session-a".into()),
            epoch: 1,
        };
        let other = TextureJobScope {
            session_id: Some("session-b".into()),
            epoch: 1,
        };
        let later = TextureJobScope {
            session_id: Some("session-a".into()),
            epoch: 2,
        };
        let empty = TextureJobScope {
            session_id: None,
            epoch: 1,
        };
        let cache_key = "a".repeat(64);
        let result = StoredTextureResult {
            report_settings_sha256: "b".repeat(64),
            manifest: TextureAnalysisResultManifestV2 {
                schema_version: TEXTURE_RESULT_SCHEMA_V1.into(),
                result_id: String::new(),
                cache_key: cache_key.clone(),
                operation: TextureJobOperationV2::Track,
                algorithm_version: "test".into(),
                source: TextureSourceSummaryV2 {
                    source_id: "artifact:test".into(),
                    source_kind: "standalone_file".into(),
                    run_id: None,
                    stage_id: None,
                    dataset_id: None,
                    dataset_revision: None,
                    session_id: None,
                    session_epoch: None,
                    content_sha256: "c".repeat(64),
                    portable_content_sha256: None,
                },
                support: None,
                provenance: default_file_provenance(),
                completeness: TextureResultCompletenessV2 {
                    is_complete: true,
                    planned_sample_count: Some(0),
                    recorded_sample_count: 0,
                    gap_count: 0,
                    gaps: Vec::new(),
                },
                track_count: 0,
                detection_count: 0,
                event_count: 0,
                summary: serde_json::Value::Null,
                mode_classification: None,
                thiele_fit: None,
                bicoherence_3ms: None,
                blocks: Vec::new(),
                created_at_unix_ms: 0,
                warnings: Vec::new(),
            },
            tracks: Vec::new(),
            samples: Vec::new(),
            events: Vec::new(),
            binary_blocks: BTreeMap::new(),
        };
        let result_id = supervisor.publish_result_atomically(&owner, result);
        assert!(supervisor.get_result(&owner, &result_id).is_ok());
        assert_eq!(
            supervisor.get_cached_result_id(&owner, &cache_key),
            Some(result_id.clone())
        );
        let receipt = TopologicalPptxExportReceiptV2 {
            schema_version: TOPOLOGICAL_REPORT_PPTX_SCHEMA_V1.into(),
            report_id: "report-a".into(),
            download_path: String::new(),
            output_path: String::new(),
            size_bytes: 0,
            sha256: String::new(),
            slide_count: 0,
            notes_count: 0,
            embedded_image_count: 0,
            verified_zip_integrity: true,
            theme: Default::default(),
            plot_provenance_summary: PlotProvenanceSummaryV2 {
                data_render_count: 0,
                ui_capture_count: 0,
            },
            provenance_binding: None,
            warnings: Vec::new(),
        };
        supervisor.reports_by_id.write().unwrap().insert(
            "report-a".into(),
            ScopedTextureResource {
                scope: owner.clone(),
                value: StoredPptxReport {
                    receipt,
                    canonical_file_path: PathBuf::from("report-a.pptx"),
                    sanitized_filename: "report-a.pptx".into(),
                },
            },
        );
        assert!(supervisor.get_report(&owner, "report-a").is_ok());
        supervisor.retain_current_scope(&owner);
        assert!(supervisor.get_result(&owner, &result_id).is_ok());
        assert!(supervisor.get_report(&owner, "report-a").is_ok());
        for foreign in [other, later.clone(), empty] {
            assert!(supervisor.get_result(&foreign, &result_id).is_err());
            assert!(supervisor
                .get_cached_result_id(&foreign, &cache_key)
                .is_none());
            assert!(supervisor.get_report(&foreign, "report-a").is_err());
        }
        supervisor.retain_current_scope(&later);
        assert!(supervisor.results_by_id.read().unwrap().is_empty());
        assert!(supervisor.reports_by_id.read().unwrap().is_empty());
        assert!(supervisor.cache_key_to_result_id.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_workspace_after_retirement_allows_portable_scope() {
        let state = crate::router_v2::tests::test_app_state();
        state.closed_tx.send_replace(true);
        let scope = TextureJobScope::capture(&state).await.unwrap();
        assert_eq!(scope.session_id, None);
        let _transition = state.current_live_session_transition.lock().await;
        assert!(scope.ensure_current(&state).await.is_ok());
    }

    #[tokio::test]
    async fn portable_empty_scope_cannot_follow_a_session_switch_or_reuse_an_old_epoch() {
        let state = crate::router_v2::tests::test_app_state();
        let token = empty_texture_workspace_scope(&state).await.unwrap();
        let scope = TextureJobScope::capture(&state).await.unwrap();
        state.texture_jobs.insert_job(&state, &scope, queued_job("portable-job"), PythonHelperCancelHandle::new());
        let app = crate::router_v2::build_v2_app(state.clone());
        let request = || Request::get("/v2/analysis/textures/jobs/portable-job")
            .header("x-fullmag-empty-texture-scope", &token)
            .body(Body::empty()).unwrap();
        assert_eq!(app.clone().oneshot(request()).await.unwrap().status(), StatusCode::OK);

        let live = crate::router_v2::tests::test_app_state_with_live_session().await;
        let ctx = state.new_live_session_context(123, 0);
        *ctx.current_live_state.write().await = live.current_live_state.read().await.clone();
        state.allocate_live_session_epoch().unwrap();
        state.insert_live_session("test-session".into(), ctx, true);
        assert!(empty_texture_workspace_scope(&state).await.is_none());
        assert_eq!(app.clone().oneshot(request()).await.unwrap().status(), StatusCode::CONFLICT);
        assert!(scope.ensure_current(&state).await.is_err());

        state.allocate_live_session_epoch().unwrap();
        state.remove_live_session("test-session");
        let later = empty_texture_workspace_scope(&state).await.unwrap();
        assert_ne!(token, later);
        assert_eq!(app.oneshot(request()).await.unwrap().status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn job_transitions_are_replayed_and_isolated_from_other_sessions() {
        let root = crate::router_v2::tests::test_app_state_with_live_session().await;
        let other_ctx = root.new_live_session_context(32, 0);
        let mut snapshot = root.current_live_state.read().await.clone().unwrap();
        snapshot.session.session_id = "other-session".to_string();
        *other_ctx.current_live_state.write().await = Some(snapshot);
        root.live_sessions.write().unwrap().insert("other-session".to_string(), other_ctx.clone());
        *root.current_session_id.write().unwrap() = Some("other-session".to_string());
        let other = root.with_live_session(other_ctx);
        let mut original_events = root.current_live_realtime_events.subscribe();
        let mut other_events = other.current_live_realtime_events.subscribe();

        let scope = TextureJobScope::capture(&root).await.unwrap();
        let other_scope = TextureJobScope::capture(&other).await.unwrap();
        root.texture_jobs.insert_job(&root, &scope, queued_job("texjob-test"), PythonHelperCancelHandle::new());
        let queued = next_job_event(&mut original_events).await;
        assert_eq!(queued["session_id"], "test-session");
        assert_eq!(queued["contract_version"], "1.0.0");
        assert_eq!(queued["payload"]["changes"][0]["revision"], 1);
        assert_eq!(queued["payload"]["changes"][0]["resource_id"], "texjob-test");
        assert_eq!(queued["payload"]["changes"][0]["recommended_fetch"],
            "/v2/analysis/textures/jobs/texjob-test");
        assert!(other_events.try_recv().is_err());

        {
            let mut jobs = root.texture_jobs.jobs.lock().unwrap();
            let entry = jobs.get_mut("texjob-test").unwrap();
            entry.resource.status = TextureJobStatusV2::Running;
            entry.announce_change();
        }
        let running = next_job_event(&mut original_events).await;
        assert_eq!(running["payload"]["changes"][0]["revision"], 2);
        root.texture_jobs.cancel_job(&scope, "texjob-test").unwrap();
        let cancelled = next_job_event(&mut original_events).await;
        assert_eq!(cancelled["payload"]["changes"][0]["revision"], 3);
        assert_eq!(root.texture_jobs.get_job(&scope, "texjob-test").unwrap().status, TextureJobStatusV2::Cancelled);
        assert!(other.texture_jobs.get_job(&other_scope, "texjob-test").is_err());
        // Even if a supervisor is shared accidentally, neither another
        // session nor a later incarnation can access or cancel this job.
        assert!(root.texture_jobs.get_job(&other_scope, "texjob-test").is_err());
        assert!(root.texture_jobs.cancel_job(&other_scope, "texjob-test").is_err());
        let next_epoch = TextureJobScope { session_id: scope.session_id.clone(), epoch: scope.epoch + 1 };
        assert!(root.texture_jobs.get_job(&next_epoch, "texjob-test").is_err());
        assert!(root.texture_jobs.cancel_job(&next_epoch, "texjob-test").is_err());
        assert!(other_events.try_recv().is_err());
        let replay = root.current_live_realtime_replay.lock().await;
        assert!(replay.iter().any(|record| serde_json::from_str::<serde_json::Value>(&record.json)
            .is_ok_and(|event| event["payload"]["changes"][0]["resource"] == "analysis_texture_jobs"
                && event["payload"]["changes"][0]["revision"] == 3)));
        drop(replay);

        // Legacy unscoped analysis URLs target the default session. An explicit
        // scope still resolves the original session, without exposing its jobs
        // to the current session.
        let app = crate::router_v2::build_v2_app(root.clone());
        let request = || Request::get("/v2/analysis/textures/jobs/texjob-test");
        let response = app.clone().oneshot(request().body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let response = app.oneshot(request().header("x-fullmag-session-scope",
            "session=test-session&epoch=test-session%401700000000000&request_scope_epoch=test-api-instance%3A0")
            .body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        root.closed_tx.send_replace(true);
        other.closed_tx.send_replace(true);
    }
}

#[cfg(test)]
mod texture_report_session_routing_tests {
    use super::*;
    use axum::{body::Body, http::{Request, StatusCode}};
    use tower::ServiceExt;

    #[tokio::test]
    async fn report_download_uses_current_and_explicit_secondary_session_context() {
        let root = crate::router_v2::tests::test_app_state_with_live_session().await;
        let snapshot = root.current_live_state.read().await.clone().unwrap();
        let other_ctx = root.new_live_session_context(32, 0);
        let mut other_snapshot = snapshot.clone();
        other_snapshot.session.session_id = "other-session".into();
        *other_ctx.current_live_state.write().await = Some(other_snapshot.clone());
        other_ctx.current_live_session_epoch.store(42, Ordering::Release);
        root.insert_live_session("test-session".into(), root.bound_session.clone(), false);
        root.insert_live_session("other-session".into(), other_ctx.clone(), true);
        let other = root.with_live_session(other_ctx);
        let scope = TextureJobScope::capture(&other).await.unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.pptx");
        let bytes = b"test report bytes";
        fs::write(&path, bytes).unwrap();
        let receipt = TopologicalPptxExportReceiptV2 {
            schema_version: TOPOLOGICAL_REPORT_PPTX_SCHEMA_V1.into(),
            report_id: "rpt-test".into(),
            download_path: "/v2/analysis/reports/pptx/rpt-test".into(),
            output_path: path.display().to_string(),
            size_bytes: bytes.len() as u64,
            sha256: sha256_hex_bytes(bytes),
            slide_count: 1,
            notes_count: 0,
            embedded_image_count: 0,
            verified_zip_integrity: true,
            theme: Default::default(),
            plot_provenance_summary: PlotProvenanceSummaryV2 {
                data_render_count: 0, ui_capture_count: 0,
            },
            provenance_binding: None,
            warnings: Vec::new(),
        };
        other.texture_jobs.reports_by_id.write().unwrap().insert(
            "rpt-test".into(),
            ScopedTextureResource {
                scope,
                value: StoredPptxReport {
                    receipt, canonical_file_path: path, sanitized_filename: "report.pptx".into(),
                },
            },
        );
        let app = crate::router_v2::build_v2_app(root.clone());
        let request = || Request::get("/v2/analysis/reports/pptx/rpt-test");
        let response = app.clone().oneshot(request().body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        // A pinned secondary session must remain reachable when another is current.
        *root.current_session_id.write().unwrap() = Some("test-session".into());
        let scientific_epoch = crate::router_v2::handlers::sessions::current_live_session_epoch(&other_snapshot)
            .replace('%', "%25").replace('@', "%40");
        let request_epoch = format!("{}:42", root.request_scope_instance_id)
            .replace('%', "%25").replace(':', "%3A");
        let header = format!("session=other-session&epoch={scientific_epoch}&request_scope_epoch={request_epoch}");
        for uri in [
            "/v2/analysis/reports/pptx/rpt-test",
            "/v2/sessions/current/analysis/reports/pptx/rpt-test",
        ] {
            let response = app.clone().oneshot(Request::get(uri)
                .header("x-fullmag-session-scope", &header)
                .body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{uri}");
        }
    }
}
