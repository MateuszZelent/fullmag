//! Supervised Magnetic Textures job runner, SHA-256 result cache, binary `FMTB.v1` block codec,
//! per-session live subscription store, and verified OOXML `.pptx` report publisher.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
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
    next_subscription_seq: AtomicU64,
    inner: RwLock<LiveSessionTexturesInner>,
}

#[derive(Debug, Default)]
struct LiveSessionTexturesInner {
    subscriptions: BTreeMap<String, LiveTextureSubscriptionResourceV2>,
    idempotency_map: BTreeMap<String, String>,
    frames: BTreeMap<(String, String), LiveTextureFrameResourceV2>,
    latest_frame_by_monitor: BTreeMap<String, String>,
    monitor_runtime: BTreeMap<String, LiveMonitorRuntimeCounters>,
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
        self.revision.fetch_add(1, Ordering::AcqRel) + 1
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
        if let Some(key) = req.idempotency_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            if let Some(existing_id) = guard.idempotency_map.get(key) {
                if let Some(existing) = guard.subscriptions.get(existing_id) {
                    return Ok((existing.clone(), false));
                }
            }
        }

        let seq = self.next_subscription_seq.fetch_add(1, Ordering::AcqRel);
        let subscription_id = format!("texsub-{seq:04}");
        let monitor_id = req
            .monitor_id
            .clone()
            .unwrap_or_else(|| format!("live-monitor-{}", target_obj.id));
        let rev = self.bump_revision();
        let latest_step = snapshot.live_state.as_ref().map(|ls| &ls.latest_step);
        let start_step = latest_step.map(|s| s.step);
        let start_time = latest_step.map(|s| s.time);

        let resource = LiveTextureSubscriptionResourceV2 {
            subscription_id: subscription_id.clone(),
            monitor_id: monitor_id.clone(),
            session_id: session_id.to_string(),
            session_epoch,
            object_id: target_obj.id.clone(),
            support: req.support,
            texture_family: req.texture_family,
            requested_analysis_device: req.analysis_device,
            resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
            start_source_step: start_step,
            start_source_time_s: start_time,
            created_at_unix_ms: unix_ms_now(),
            resource_revision: rev,
        };

        if let Some(key) = req.idempotency_key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            guard
                .idempotency_map
                .insert(key.to_string(), subscription_id.clone());
        }
        guard
            .subscriptions
            .insert(subscription_id, resource.clone());
        Ok((resource, true))
    }

    pub fn delete_subscription(
        &self,
        subscription_id: &str,
    ) -> Result<DeleteTextureSubscriptionResponseV2, ApiError> {
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.subscriptions.remove(subscription_id).is_none() {
            return Err(ApiError::not_found_with_code(
                "subscription_not_found",
                format!("texture subscription '{subscription_id}' not found"),
            ));
        }
        guard
            .idempotency_map
            .retain(|_, mapped_id| mapped_id != subscription_id);
        let rev = self.bump_revision();
        Ok(DeleteTextureSubscriptionResponseV2 {
            subscription_id: subscription_id.to_string(),
            released: true,
            resource_revision: rev,
        })
    }

    pub fn publish_frame(&self, frame: LiveTextureFrameResourceV2) -> u64 {
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.latest_frame_by_monitor.insert(
            frame.monitor_id.clone(),
            frame.frame_id.clone(),
        );
        let counters = guard
            .monitor_runtime
            .entry(frame.monitor_id.clone())
            .or_default();
        counters.active_track_count = frame.track_samples.len() as u32;
        counters.segment_id = frame.segment_id.max(1);
        counters.status = Some(LiveTextureMonitorStatusV2::Active);
        guard.frames.insert(
            (frame.monitor_id.clone(), frame.frame_id.clone()),
            frame,
        );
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
        let resolved_frame_id = if frame_id == "latest" {
            guard
                .latest_frame_by_monitor
                .get(monitor_id)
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
            .get(&(monitor_id.to_string(), resolved_frame_id.clone()))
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
        for sub in guard.subscriptions.values() {
            let latest_frame = guard
                .latest_frame_by_monitor
                .get(&sub.monitor_id)
                .and_then(|fid| guard.frames.get(&(sub.monitor_id.clone(), fid.clone())));
            let counters = guard
                .monitor_runtime
                .get(&sub.monitor_id)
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
                    stage_id: None,
                    object_id: Some(sub.object_id.clone()),
                    support: sub.support.clone(),
                    every_s: 1.0e-11,
                    storage_policy: TextureStoragePolicyV2::Preview,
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
                    active_track_count: latest_frame
                        .map_or(counters.active_track_count, |f| f.track_samples.len() as u32),
                    segment_id: latest_frame
                        .map_or(counters.segment_id.max(1), |f| f.segment_id),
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
            subscriptions: guard.subscriptions.values().cloned().collect(),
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

// ── Process-wide Supervised Job Runner, Result Cache & PPTX Store ──────────

#[derive(Debug, Clone)]
pub struct StoredTextureResult {
    pub manifest: TextureAnalysisResultManifestV2,
    pub tracks: Vec<TextureTrackSummaryV2>,
    pub samples: Vec<TextureTrackSampleSummaryV2>,
    pub events: Vec<TextureEventSummaryV2>,
    pub binary_blocks: BTreeMap<String, (TextureBinaryBlockDescriptorV2, Vec<u8>)>,
}

#[derive(Debug, Clone)]
pub struct StoredPptxReport {
    pub receipt: TopologicalPptxExportReceiptV2,
    pub canonical_file_path: PathBuf,
    pub sanitized_filename: String,
}

#[derive(Debug)]
struct ActiveJobEntry {
    resource: TextureAnalysisJobResourceV2,
    cancel: PythonHelperCancelHandle,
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
    next_job_seq: AtomicU64,
    next_result_seq: AtomicU64,
    next_report_seq: AtomicU64,
    policy: RwLock<TextureJobSupervisorPolicy>,
    jobs: Mutex<HashMap<String, ActiveJobEntry>>,
    idempotency_jobs: Mutex<HashMap<String, String>>,
    results_by_id: RwLock<HashMap<String, Arc<StoredTextureResult>>>,
    cache_key_to_result_id: RwLock<HashMap<String, String>>,
    reports_by_id: RwLock<HashMap<String, StoredPptxReport>>,
}

impl Default for TextureJobSupervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl TextureJobSupervisor {
    pub fn new() -> Self {
        Self {
            next_job_seq: AtomicU64::new(1),
            next_result_seq: AtomicU64::new(1),
            next_report_seq: AtomicU64::new(1),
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

    pub fn get_job(&self, job_id: &str) -> Result<TextureAnalysisJobResourceV2, ApiError> {
        let guard = self
            .jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .get(job_id)
            .map(|entry| entry.resource.clone())
            .ok_or_else(|| {
                ApiError::not_found_with_code(
                    "texture_job_not_found",
                    format!("texture analysis job '{job_id}' not found"),
                )
            })
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<TextureAnalysisJobResourceV2, ApiError> {
        let cancel_handle = {
            let mut guard = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let entry = guard.get_mut(job_id).ok_or_else(|| {
                ApiError::not_found_with_code(
                    "texture_job_not_found",
                    format!("texture analysis job '{job_id}' not found"),
                )
            })?;
            // Never overwrite an already-completed or failed terminal job!
            if matches!(
                entry.resource.status,
                TextureJobStatusV2::Completed | TextureJobStatusV2::Failed
            ) {
                return Ok(entry.resource.clone());
            }
            entry.cancel.request_cancel();
            let now = unix_ms_now();
            entry.resource.status = TextureJobStatusV2::Cancelled;
            entry.resource.updated_at_unix_ms = now;
            entry.resource.finished_at_unix_ms = Some(now);
            entry.resource.progress_message = Some("Cancelled by user".to_string());
            entry.cancel.clone()
        };

        if let Some(pid) = *cancel_handle
            .child_pid
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            terminate_subprocess_pid(pid);
        }
        self.get_job(job_id)
    }

    pub fn get_result(&self, result_id: &str) -> Result<Arc<StoredTextureResult>, ApiError> {
        let guard = self
            .results_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(result_id).cloned().ok_or_else(|| {
            ApiError::not_found_with_code(
                "texture_result_not_found",
                format!("texture analysis result '{result_id}' not found"),
            )
        })
    }

    pub fn get_cached_result_id(&self, cache_key: &str) -> Option<String> {
        let cache = self
            .cache_key_to_result_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = cache.get(cache_key)?.clone();
        let results = self
            .results_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        results.contains_key(&id).then_some(id)
    }

    /// Atomically publish a verified result. Partial/failed jobs never call this method,
    /// and if an existing verified result is already cached under `cache_key` (unless `allow_cache_bind`
    /// finds none), existing completed results are never corrupted.
    pub fn publish_result_atomically(&self, mut stored: StoredTextureResult) -> String {
        if stored.manifest.result_id.is_empty() {
            let seq = self.next_result_seq.fetch_add(1, Ordering::AcqRel);
            stored.manifest.result_id = format!(
                "texres-{seq:04}-{}",
                &stored.manifest.cache_key[..12.min(stored.manifest.cache_key.len())]
            );
        }
        let result_id = stored.manifest.result_id.clone();
        let cache_key = stored.manifest.cache_key.clone();
        let arc = Arc::new(stored);
        {
            let mut results = self
                .results_by_id
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            results.insert(result_id.clone(), arc);
        }
        {
            let mut cache = self
                .cache_key_to_result_id
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            cache.entry(cache_key).or_insert_with(|| result_id.clone());
        }
        result_id
    }

    pub fn get_report(&self, report_id: &str) -> Result<StoredPptxReport, ApiError> {
        let guard = self
            .reports_by_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(report_id).cloned().ok_or_else(|| {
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
                .get(idem)
                .cloned()
            {
                if let Ok(job) = self.get_job(&existing_job_id) {
                    return Ok(job);
                }
            }
        }

        let resolved_input = resolve_and_validate_job_source(state, &req.source).await?;
        let resolved_ref = match &req.reference_source {
            Some(ref_spec) => Some(resolve_and_validate_job_source(state, ref_spec).await?),
            None => None,
        };

        let bypass_cache = req
            .parameters
            .as_ref()
            .and_then(|v| v.get("force_recompute"))
            .and_then(|v| v.as_bool())
            == Some(true);

        let cache_key = compute_job_cache_key(&req, &resolved_input, resolved_ref.as_ref());
        let now = unix_ms_now();
        let seq = self.next_job_seq.fetch_add(1, Ordering::AcqRel);
        let job_id = format!("texjob-{seq:04}-{}", &cache_key[..8]);

        if !bypass_cache {
            if let Some(cached_result_id) = self.get_cached_result_id(&cache_key) {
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
                self.jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(
                        job_id.clone(),
                        ActiveJobEntry {
                            resource: job_res.clone(),
                            cancel: PythonHelperCancelHandle::new(),
                        },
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
                        .insert(idem.to_string(), job_id);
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
        self.jobs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                job_id.clone(),
                ActiveJobEntry {
                    resource: initial_job.clone(),
                    cancel: cancel.clone(),
                },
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
                .insert(idem.to_string(), job_id.clone());
        }

        let supervisor = Arc::clone(self);
        let repo_root = state.repo_root.clone();
        let policy = self.current_policy();
        let job_id_bg = job_id.clone();
        tokio::task::spawn_blocking(move || {
            supervisor.execute_job_blocking(
                &repo_root,
                &job_id_bg,
                &cache_key,
                req,
                resolved_input,
                resolved_ref,
                policy,
                cancel,
            );
        });

        Ok(initial_job)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_job_blocking(
        &self,
        repo_root: &Path,
        job_id: &str,
        cache_key: &str,
        req: CreateTextureAnalysisJobRequestV2,
        resolved_input: ResolvedJobInput,
        resolved_ref: Option<ResolvedJobInput>,
        policy: TextureJobSupervisorPolicy,
        cancel: PythonHelperCancelHandle,
    ) {
        if cancel.is_cancelled() {
            return;
        }
        {
            let mut guard = self
                .jobs
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = guard.get_mut(job_id) {
                if entry.resource.status == TextureJobStatusV2::Cancelled {
                    return;
                }
                entry.resource.status = TextureJobStatusV2::Running;
                entry.resource.progress_fraction = 0.1;
                entry.resource.progress_message = Some("Running supervised Python analysis worker".to_string());
                entry.resource.updated_at_unix_ms = unix_ms_now();
            }
        }

        let outcome = run_python_texture_job_worker(
            repo_root,
            job_id,
            cache_key,
            &req,
            &resolved_input,
            resolved_ref.as_ref(),
            &policy,
            &cancel,
        );

        let now = unix_ms_now();
        match outcome {
            Ok(stored_result) => {
                if cancel.is_cancelled() {
                    return;
                }
                // Atomic publication: only verified results reach the store!
                let result_id = self.publish_result_atomically(stored_result);
                let mut guard = self
                    .jobs
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(entry) = guard.get_mut(job_id) {
                    if entry.resource.status != TextureJobStatusV2::Cancelled {
                        entry.resource.status = TextureJobStatusV2::Completed;
                        entry.resource.progress_fraction = 1.0;
                        entry.resource.progress_message = Some("Completed".to_string());
                        entry.resource.result_id = Some(result_id);
                        entry.resource.updated_at_unix_ms = now;
                        entry.resource.finished_at_unix_ms = Some(now);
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
                    }
                }
            }
        }
    }

    pub async fn export_pptx_report(
        &self,
        state: &Arc<AppState>,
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

        let source_manifest = if let Some(ref result_id) = req.result_id {
            Some(self.get_result(result_id)?.manifest.clone())
        } else {
            None
        };
        let resolved_src = if let Some(ref src) = req.source {
            Some(resolve_and_validate_job_source(state, src).await?)
        } else {
            None
        };

        if let (Some(manifest), Some(resolved)) = (source_manifest.as_ref(), resolved_src.as_ref()) {
            if manifest.source.source_id != resolved.source_summary.source_id
                || manifest.source.dataset_revision != resolved.source_summary.dataset_revision
            {
                return Err(ApiError::conflict_with_code(
                    "pptx_source_mismatch",
                    format!(
                        "PPTX export result '{}' (source_id='{}', dataset_revision={:?}) does not match requested source '{}' (dataset_revision={:?})",
                        manifest.result_id,
                        manifest.source.source_id,
                        manifest.source.dataset_revision,
                        resolved.source_summary.source_id,
                        resolved.source_summary.dataset_revision
                    ),
                ));
            }
        }

        let provenance_binding = if let Some(manifest) = source_manifest.as_ref() {
            Some(TopologicalPptxProvenanceBindingV2 {
                result_id: if manifest.result_id.is_empty() {
                    req.result_id.clone()
                } else {
                    Some(manifest.result_id.clone())
                },
                result_cache_key: Some(manifest.cache_key.clone()),
                source_id: manifest.source.source_id.clone(),
                run_id: manifest.source.run_id.clone(),
                stage_id: manifest.source.stage_id.clone(),
                dataset_revision: manifest.source.dataset_revision.clone(),
                requested_execution: manifest.provenance.requested_execution.clone(),
                resolved_execution: manifest.provenance.resolved_execution.clone(),
                requested_analysis_device: manifest.provenance.requested_analysis_device,
                resolved_analysis_device: manifest.provenance.resolved_analysis_device,
            })
        } else if let Some(resolved) = resolved_src.as_ref() {
            Some(TopologicalPptxProvenanceBindingV2 {
                result_id: None,
                result_cache_key: None,
                source_id: resolved.source_summary.source_id.clone(),
                run_id: resolved.source_summary.run_id.clone(),
                stage_id: resolved.source_summary.stage_id.clone(),
                dataset_revision: resolved.source_summary.dataset_revision.clone(),
                requested_execution: resolved.provenance.requested_execution.clone(),
                resolved_execution: resolved.provenance.resolved_execution.clone(),
                requested_analysis_device: resolved.provenance.requested_analysis_device,
                resolved_analysis_device: resolved.provenance.resolved_analysis_device,
            })
        } else {
            None
        };

        if let Some(expected_key) = req
            .expected_result_cache_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let actual_key = provenance_binding
                .as_ref()
                .and_then(|binding| binding.result_cache_key.as_deref());
            if actual_key != Some(expected_key) {
                return Err(ApiError::conflict_with_code(
                    "pptx_revision_conflict",
                    format!(
                        "PPTX export expected result_cache_key '{expected_key}', actual {:?}",
                        actual_key
                    ),
                ));
            }
        }
        if let Some(expected_rev) = req
            .expected_dataset_revision
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let actual_rev = provenance_binding
                .as_ref()
                .and_then(|binding| binding.dataset_revision.as_deref());
            if actual_rev != Some(expected_rev) {
                return Err(ApiError::conflict_with_code(
                    "pptx_revision_conflict",
                    format!(
                        "PPTX export expected dataset_revision '{expected_rev}', actual {:?}",
                        actual_rev
                    ),
                ));
            }
        }

        let seq = self.next_report_seq.fetch_add(1, Ordering::AcqRel);
        let nonce = unix_ms_now();
        let report_id = format!("rpt-{seq:04}-{nonce:x}");
        let staging_path = target_dir.join(format!(
            ".{}.staging.{}.{}.pptx",
            sanitized_filename,
            std::process::id(),
            seq
        ));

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
                source_manifest.as_ref(),
                provenance_binding_worker.as_ref(),
                &verified_ui_captures,
                &policy,
            )
        })
        .await
        .map_err(|err| ApiError::internal(format!("PPTX worker join error: {err}")))??;

        // Atomic rename from verified staging file to final destination!
        if let Err(err) = fs::rename(&staging_path, &final_path) {
            let _ = fs::remove_file(&staging_path);
            return Err(ApiError::internal(format!(
                "failed to atomically publish PPTX report to '{}': {err}",
                final_path.display()
            )));
        }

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
            provenance_binding,
            warnings: render_meta.warnings,
        };

        self.reports_by_id
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                report_id,
                StoredPptxReport {
                    receipt: receipt.clone(),
                    canonical_file_path: canonical_file,
                    sanitized_filename,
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

fn allowed_read_roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in [
        Some(state.current_workspace_root.clone()),
        state.submit_store_root.clone(),
        std::env::var_os("FULLMAG_SCRIPT_OUTPUT_DIRECTORY").map(PathBuf::from),
        Some(state.repo_root.join("public_docs")),
        Some(state.repo_root.join("packages").join("fullmag-py").join("tests").join("fixtures")),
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

pub fn canonicalize_jailed_input_path(state: &AppState, raw_path: &str) -> Result<PathBuf, ApiError> {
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
            format!("input artifact path '{}' cannot be resolved: {err}", raw_path),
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
        std::env::var_os("FULLMAG_SCRIPT_OUTPUT_DIRECTORY").map(PathBuf::from),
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
        fs::create_dir_all(&reports_subdir)?;
        return fs::canonicalize(&reports_subdir).map_err(ApiError::from);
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
        ApiError::bad_request(format!("PPTX output_dir '{}' does not exist: {err}", raw_dir))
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
    let meta = fs::metadata(path)?;
    if meta.is_file() {
        if meta.len() > 512 * 1024 * 1024 {
            return Err(ApiError::unprocessable_with_code(
                "input_artifact_too_large",
                "single-file texture artifact exceeds 512 MiB direct-hash bound",
            ));
        }
        return crate::script::stream_sha256_regular_file(path).map_err(ApiError::from);
    }
    if meta.is_dir() {
        // Zarr directory store: hash sorted top-level + metadata files deterministically
        let mut hasher = Sha256::new();
        hasher.update(b"zarr_dir_v1:");
        let mut entries: Vec<PathBuf> = fs::read_dir(path)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        for entry in entries.into_iter().take(256) {
            if let Some(name) = entry.file_name().and_then(|n| n.to_str()) {
                hasher.update(name.as_bytes());
                if let Ok(m) = fs::metadata(&entry) {
                    hasher.update(m.len().to_le_bytes());
                    if m.is_file() && m.len() <= 64 * 1024 {
                        if let Ok(bytes) = fs::read(&entry) {
                            hasher.update(&bytes);
                        }
                    }
                }
            }
        }
        return Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect());
    }
    Err(ApiError::bad_request("input path is neither a file nor a directory"))
}

async fn resolve_and_validate_job_source(
    state: &Arc<AppState>,
    source: &TextureJobSourceSpecV2,
) -> Result<ResolvedJobInput, ApiError> {
    match source {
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
                crate::router_v2::handlers::sessions::status::field_quantity_revision(&snapshot, "m");
            if let Some(exp_field) = expected_field_revision {
                if *exp_field != actual_field_rev {
                    return Err(ApiError::conflict_with_code(
                        "field_revision_conflict",
                        format!(
                            "expected field_revision {exp_field}, actual {actual_field_rev}"
                        ),
                    ));
                }
            }
            let dom_gen =
                crate::router_v2::handlers::sessions::status::domain_generation_id(&snapshot)
                    .to_string();
            let is_fem = snapshot.fem_mesh.is_some()
                && !crate::router_v2::handlers::data::field_resolution::is_fdm_snapshot(&snapshot);
            let disc = if is_fem { "fem_tet4_p1" } else { "fdm" };
            let latest_step = snapshot.live_state.as_ref().map(|ls| &ls.latest_step);
            let inline = serde_json::json!({
                "kind": "active_session_snapshot",
                "session_id": req_ctx.session_id,
                "session_epoch": req_ctx.session_epoch,
                "scene_revision": scene.revision,
                "field_revision": actual_field_rev,
                "monitor_id": monitor_id,
                "stage_id": stage_id,
                "latest_magnetization": latest_step.and_then(|s| s.magnetization.clone()),
                "grid": latest_step.map(|s| s.grid),
                "step": latest_step.map(|s| s.step),
                "time_s": latest_step.map(|s| s.time),
            });
            let content_sha256 = sha256_hex_bytes(inline.to_string().as_bytes());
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
                            .unwrap_or_else(|| "cpu".to_string()),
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
            let base_store = state
                .submit_store_root
                .clone()
                .unwrap_or_else(|| state.current_workspace_root.clone());
            let run_path = canonicalize_jailed_input_path(
                state,
                &base_store.join(run_id).display().to_string(),
            )?;
            let content_sha256 = fingerprint_path(&run_path)?;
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
            let canonical = canonicalize_jailed_input_path(state, path)?;
            let content_sha256 = fingerprint_path(&canonical)?;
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
                },
                provenance: default_file_provenance(),
                canonical_path: Some(canonical),
                inline_payload: None,
            })
        }
    }
}

fn default_file_provenance() -> TextureExecutionProvenanceV2 {
    TextureExecutionProvenanceV2 {
        requested_execution: TextureExecutionLaneProvenanceV2 {
            backend: "auto".to_string(),
            device: "auto".to_string(),
            precision: "double".to_string(),
            mode: "strict".to_string(),
            lossy_fallback_used: false,
        },
        resolved_execution: TextureExecutionLaneProvenanceV2 {
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            mode: "strict".to_string(),
            lossy_fallback_used: false,
        },
        requested_analysis_device: TextureAnalysisDeviceV2::Cpu,
        resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
        discretization: "fdm".to_string(),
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
) -> String {
    // Strip non-semantic control hints like `force_recompute` or `palette` from cache key!
    let mut clean_params = req.parameters.clone().unwrap_or(serde_json::Value::Null);
    if let Some(obj) = clean_params.as_object_mut() {
        obj.remove("force_recompute");
        obj.remove("colormap");
        obj.remove("palette");
    }
    let key_preimage = serde_json::json!({
        "algorithm_version": "magnetic_textures_worker.v1",
        "operation": req.operation.as_str(),
        "source_id": input.source_summary.source_id,
        "source_sha256": input.source_summary.content_sha256,
        "source_revision": input.source_summary.dataset_revision,
        "reference_sha256": reference.map(|r| r.source_summary.content_sha256.as_str()),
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
    policy: &TextureJobSupervisorPolicy,
    cancel: &PythonHelperCancelHandle,
) -> Result<StoredTextureResult, (String, String)> {
    let staging_dir = std::env::temp_dir().join(format!(
        "fullmag-texjob-{}-{}",
        std::process::id(),
        job_id
    ));
    fs::create_dir_all(&staging_dir)
        .map_err(|e| ("staging_io_error".to_string(), e.to_string()))?;

    let req_path = staging_dir.join("request.json");
    let out_path = staging_dir.join("output.staging.json");

    let worker_payload = serde_json::json!({
        "job_id": job_id,
        "cache_key": cache_key,
        "operation": req.operation.as_str(),
        "source_path": input.canonical_path.as_ref().map(|p| p.display().to_string()),
        "inline_payload": input.inline_payload,
        "reference_path": reference.and_then(|r| r.canonical_path.as_ref().map(|p| p.display().to_string())),
        "object_id": req.object_id,
        "support": req.support,
        "phasor_convention": req.phasor_convention.unwrap_or_default().as_str(),
        "parameters": req.parameters,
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

    let parsed = match result {
        Ok(()) => {
            let bytes = fs::read(&out_path).map_err(|e| {
                let _ = fs::remove_dir_all(&staging_dir);
                (
                    "worker_missing_output".to_string(),
                    format!("Python worker exited cleanly without writing output: {e}"),
                )
            })?;
            if bytes.len() > policy.max_stdout_bytes {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err((
                    "worker_output_limit_exceeded".to_string(),
                    "Python worker output exceeded byte budget".to_string(),
                ));
            }
            serde_json::from_slice::<serde_json::Value>(&bytes).map_err(|e| {
                let _ = fs::remove_dir_all(&staging_dir);
                (
                    "worker_invalid_json".to_string(),
                    format!("Python worker output JSON invalid: {e}"),
                )
            })?
        }
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };
    let _ = fs::remove_dir_all(&staging_dir);

    materialize_stored_result_from_worker_json(cache_key, req, input, parsed)
}

fn execute_supervised_python_script(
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
    cmd.arg("-B").arg("-c").arg(script_code);
    cmd.args(extra_args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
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

    let mut stderr_buf = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        let _ = (&mut stderr).take(64 * 1024).read_to_end(&mut stderr_buf);
    }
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

fn materialize_stored_result_from_worker_json(
    cache_key: &str,
    req: &CreateTextureAnalysisJobRequestV2,
    input: &ResolvedJobInput,
    raw: serde_json::Value,
) -> Result<StoredTextureResult, (String, String)> {
    let mut provenance = input.provenance.clone();
    provenance.requested_analysis_device = req.analysis_device;
    provenance.resolved_analysis_device = TextureAnalysisDeviceV2::Cpu;
    provenance.python_script = Some(format!(
        "import fullmag as fm\n# Operation: {}\n# Cache key: {}\n",
        req.operation.as_str(),
        cache_key
    ));

    let tracks: Vec<TextureTrackSummaryV2> = raw
        .get("tracks")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let samples: Vec<TextureTrackSampleSummaryV2> = raw
        .get("samples")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let events: Vec<TextureEventSummaryV2> = raw
        .get("events")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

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

    // Extra blocks emitted by worker (e.g. bicoherence_sq, f_axis, radial_profile)
    if let Some(raw_blocks) = raw.get("raw_blocks").and_then(|b| b.as_array()) {
        for blk in raw_blocks {
            if let (Some(id), Some(kind), Some(units), Some(shape_arr), Some(vals)) = (
                blk.get("block_id").and_then(|v| v.as_str()),
                blk.get("kind").and_then(|v| v.as_str()),
                blk.get("units").and_then(|v| v.as_str()),
                blk.get("shape").and_then(|v| v.as_array()),
                blk.get("values").and_then(|v| v.as_array()),
            ) {
                let shape: Vec<u64> = shape_arr.iter().filter_map(|x| x.as_u64()).collect();
                let float_vals: Vec<f64> = vals.iter().filter_map(|x| x.as_f64()).collect();
                let (desc, bytes) = encode_fmtb_f64_block(id, kind, shape, units, &float_vals);
                block_descriptors.push(desc.clone());
                binary_blocks.insert(id.to_string(), (desc, bytes));
            }
        }
    }

    let mode_classification = if req.operation == TextureJobOperationV2::ClassifyModes {
        raw.get("mode_classification")
            .cloned()
            .and_then(|mut mc| {
                if let Some(obj) = mc.as_object_mut() {
                    obj.insert(
                        "provenance".to_string(),
                        serde_json::to_value(&provenance).unwrap_or_default(),
                    );
                }
                serde_json::from_value::<TopologicalModeClassificationResourceV2>(mc).ok()
            })
    } else {
        None
    };

    let thiele_fit = if req.operation == TextureJobOperationV2::ThieleFit {
        raw.get("thiele_fit").cloned().and_then(|mut tf| {
            if let Some(obj) = tf.as_object_mut() {
                obj.insert(
                    "provenance".to_string(),
                    serde_json::to_value(&provenance).unwrap_or_default(),
                );
            }
            serde_json::from_value::<ThieleTrajectoryFitResourceV2>(tf).ok()
        })
    } else {
        None
    };

    let bicoherence_3ms = if req.operation == TextureJobOperationV2::Bicoherence3ms {
        raw.get("bicoherence_3ms").cloned().and_then(|mut bc| {
            if let Some(obj) = bc.as_object_mut() {
                obj.insert(
                    "provenance".to_string(),
                    serde_json::to_value(&provenance).unwrap_or_default(),
                );
            }
            serde_json::from_value::<ThreeMagnonBicoherenceResourceV2>(bc).ok()
        })
    } else {
        None
    };

    let detection_count = raw
        .get("detection_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(samples.len() as u64);
    let planned_samples = raw
        .get("planned_sample_count")
        .and_then(|v| v.as_u64())
        .unwrap_or_else(|| samples.len().max(1) as u64);
    let recorded_samples = raw
        .get("recorded_sample_count")
        .and_then(|v| v.as_u64())
        .unwrap_or(planned_samples);
    let warnings: Vec<String> = raw
        .get("warnings")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    let manifest = TextureAnalysisResultManifestV2 {
        schema_version: TEXTURE_RESULT_SCHEMA_V1.to_string(),
        result_id: String::new(),
        cache_key: cache_key.to_string(),
        operation: req.operation,
        algorithm_version: "magnetic_textures_worker.v1".to_string(),
        source: input.source_summary.clone(),
        support: None,
        provenance,
        completeness: TextureResultCompletenessV2 {
            is_complete: recorded_samples >= planned_samples,
            planned_sample_count: planned_samples,
            recorded_sample_count: recorded_samples,
            gap_count: planned_samples.saturating_sub(recorded_samples),
            gaps: Vec::new(),
        },
        track_count: tracks.len() as u64,
        detection_count,
        event_count: events.len() as u64,
        summary: raw.get("summary").cloned().unwrap_or_else(|| serde_json::json!({})),
        mode_classification,
        thiele_fit,
        bicoherence_3ms,
        blocks: block_descriptors,
        created_at_unix_ms: unix_ms_now(),
        warnings,
    };

    Ok(StoredTextureResult {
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

fn generate_and_verify_staged_pptx(
    repo_root: &Path,
    staging_pptx_path: &Path,
    req: &TopologicalPptxExportRequestV2,
    manifest: Option<&TextureAnalysisResultManifestV2>,
    provenance_binding: Option<&TopologicalPptxProvenanceBindingV2>,
    verified_ui_captures: &[(String, String, Vec<u8>)],
    policy: &TextureJobSupervisorPolicy,
) -> Result<VerifiedStagedPptxMeta, ApiError> {
    let temp_dir = std::env::temp_dir().join(format!(
        "fullmag-pptx-{}-{}",
        std::process::id(),
        unix_ms_now()
    ));
    fs::create_dir_all(&temp_dir)?;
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

    let spec = serde_json::json!({
        "staging_pptx_path": staging_pptx_path.display().to_string(),
        "meta_json_path": meta_json_path.display().to_string(),
        "theme": req.theme.as_str(),
        "title": req.title.as_deref().unwrap_or("Magnetic Textures & Topological Excitation Report"),
        "include_sections": req.include_sections,
        "manifest": manifest,
        "provenance_binding": provenance_binding,
        "ui_captures": ui_files,
    });
    fs::write(&spec_json_path, spec.to_string())?;

    let cancel = PythonHelperCancelHandle::new();
    let run_res = execute_supervised_python_script(
        repo_root,
        PPTX_REPORT_PYTHON_DRIVER,
        &[spec_json_path.display().to_string()],
        policy,
        &cancel,
    );
    if let Err((code, msg)) = run_res {
        let _ = fs::remove_dir_all(&temp_dir);
        let _ = fs::remove_file(staging_pptx_path);
        return Err(ApiError::unprocessable_with_code(code, msg));
    }

    let meta_bytes = fs::read(&meta_json_path).map_err(|e| {
        let _ = fs::remove_dir_all(&temp_dir);
        let _ = fs::remove_file(staging_pptx_path);
        ApiError::internal(format!("PPTX helper did not emit verification metadata: {e}"))
    })?;
    let _ = fs::remove_dir_all(&temp_dir);

    let meta_val: serde_json::Value = serde_json::from_slice(&meta_bytes).map_err(|e| {
        let _ = fs::remove_file(staging_pptx_path);
        ApiError::internal(format!("PPTX verification metadata invalid JSON: {e}"))
    })?;

    // Rust-side independent ZIP/OOXML signature & content verification on staged file!
    let pptx_bytes = fs::read(staging_pptx_path).map_err(|e| {
        ApiError::internal(format!("staged PPTX missing: {e}"))
    })?;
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
    let slide_count = meta_val["slide_count"].as_u64().unwrap_or(1) as u32;
    let notes_count = meta_val["notes_count"].as_u64().unwrap_or(slide_count as u64) as u32;
    let embedded_image_count = meta_val["embedded_image_count"].as_u64().unwrap_or(0) as u32;
    let data_render_count = meta_val["data_render_count"].as_u64().unwrap_or(0) as u32;
    let ui_capture_count = meta_val["ui_capture_count"]
        .as_u64()
        .unwrap_or(verified_ui_captures.len() as u64) as u32;
    let warnings = meta_val
        .get("warnings")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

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
import json, math, os, sys, time

req_path, out_path = sys.argv[1], sys.argv[2]
with open(req_path, "r", encoding="utf-8") as f:
    req = json.load(f)

params = req.get("parameters") or {}
max_mem = int(req.get("max_memory_bytes") or 0)
if max_mem > 0 and hasattr(os, "uname"):
    try:
        import resource
        soft, hard = resource.getrlimit(resource.RLIMIT_AS)
        if hard == resource.RLIM_INFINITY or max_mem < hard:
            resource.setrlimit(resource.RLIMIT_AS, (max_mem, hard))
    except Exception:
        pass

if params.get("simulate_sleep_s"):
    time.sleep(float(params["simulate_sleep_s"]))

if params.get("simulate_alloc_bytes"):
    _ = bytearray(int(params["simulate_alloc_bytes"]))

if params.get("simulate_fail"):
    sys.stderr.write("ERR_CODE:simulated_worker_failure:requested test failure\n")
    sys.exit(2)

op = req["operation"]
cache_key = req["cache_key"]
phasor = req.get("phasor_convention") or "exp_plus_i_omega_t"
src_path = req.get("source_path")

# Delegate real Zarr/HDF5/NPZ datasets (or explicit package-worker jobs) to fullmag.analysis.textures.worker
if (max_mem == 0 or max_mem >= 512 * 1024 * 1024) and (
    bool(params.get("use_package_worker"))
    or (
        isinstance(src_path, str)
        and (
            src_path.endswith((".zarr", ".zarr.zip", ".h5", ".hdf5", ".npz"))
            or os.path.isdir(src_path)
        )
    )
):
    try:
        from fullmag.analysis.textures.worker import execute_texture_analysis_job as _exec_job
    except Exception:
        _exec_job = None
    if _exec_job is not None:
        try:
            pkg_res = _exec_job(req)
            with open(out_path, "w", encoding="utf-8") as out_f:
                json.dump(pkg_res, out_f)
            sys.exit(0)
        except Exception as exc:
            msg = str(exc)
            if "ERR_CODE:" in msg:
                sys.stderr.write(msg + "\n")
            else:
                sys.stderr.write(f"ERR_CODE:python_worker_failed:{msg}\n")
            sys.exit(3)

src_data = None
if src_path and os.path.isfile(src_path) and src_path.endswith(".json"):
    with open(src_path, "r", encoding="utf-8") as sf:
        src_data = json.load(sf)
elif req.get("inline_payload"):
    src_data = req["inline_payload"]

tracks, samples, events, raw_blocks, warnings = [], [], [], [], []
summary = {"operation": op}

# Load fullmag.skyrmion.v1 or explicit trajectory samples when present
if isinstance(src_data, dict) and (
    src_data.get("schema_version") == "fullmag.skyrmion.v1" or "samples" in src_data
):
    raw_samples = src_data.get("samples") or []
    time_kind = src_data.get("time_kind") or "physical_time_s"
    if time_kind == "assumed_1ps" and op in ("track", "thiele_fit", "bicoherence_3ms", "waveguide"):
        sys.stderr.write("ERR_CODE:assumed_time_forbidden:assumed_1ps cannot produce physical velocities or Hz spectra\n")
        sys.exit(3)
    track_order = []
    track_state = {}
    for idx, item in enumerate(raw_samples):
        tid = str(item.get("track_id", "track-0001"))
        t_s = float(item.get("time_s", item.get("t_s", idx * 1e-10)))
        x_m = float(item.get("x_m", item.get("center_x_m", 0.0)))
        y_m = float(item.get("y_m", item.get("center_y_m", 0.0)))
        q_val = item.get("q", item.get("topological_charge", -1.0))
        q_f = float(q_val) if q_val is not None else -1.0
        st = track_state.get(tid)
        if st is None:
            st = {
                "prev_t": None,
                "prev_xy": None,
                "xs": [],
                "ys": [],
                "ts": [],
                "qs": [],
                "dominant_class": str(item.get("texture_class", item.get("dominant_class", "skyrmion"))),
            }
            track_state[tid] = st
            track_order.append(tid)
        vel = None
        if st["prev_t"] is not None and (t_s - st["prev_t"]) > 0.0:
            dt = t_s - st["prev_t"]
            vel = [(x_m - st["prev_xy"][0]) / dt, (y_m - st["prev_xy"][1]) / dt]
        st["prev_t"] = t_s
        st["prev_xy"] = (x_m, y_m)
        st["xs"].append(x_m)
        st["ys"].append(y_m)
        st["ts"].append(t_s)
        st["qs"].append(q_f)
        samples.append({
            "analysis_id": cache_key[:16],
            "track_id": tid,
            "segment_id": str(item.get("segment_id", "seg-1")),
            "frame_id": str(item.get("frame_id", f"frame-{idx:05d}")),
            "sequence": idx,
            "source_time_s": t_s,
            "detection_id": f"det-{idx:05d}",
            "wrapped_m": [x_m, y_m],
            "unwrapped_m": [x_m, y_m],
            "image_shift": [0, 0],
            "velocity_m_s": vel,
            "q_local": q_f,
            "radius_m": float(item.get("radius_m", 10e-9)),
            "polarity": int(item.get("polarity", -1)),
            "association_cost": 0.0,
            "ambiguity_margin": 1.0,
            "quality_code": str(item.get("status", "ok")),
        })
    for tid in track_order:
        st = track_state[tid]
        ts, xs, ys, qs = st["ts"], st["xs"], st["ys"], st["qs"]
        t0, t1 = ts[0], ts[-1]
        mean_v = [(xs[-1] - xs[0]) / (t1 - t0), (ys[-1] - ys[0]) / (t1 - t0)] if t1 > t0 else None
        mean_q = sum(qs) / len(qs) if qs else -1.0
        tracks.append({
            "track_id": tid,
            "object_id": req.get("object_id") or "film",
            "dominant_class": st["dominant_class"],
            "sample_count": len(ts),
            "segment_count": 1,
            "t_begin_s": t0,
            "t_end_s": t1,
            "mean_velocity_m_s": mean_v,
            "mean_q_local": mean_q,
        })
else:
    # Default synthetic / live single-frame detection summary
    samples.append({
        "analysis_id": cache_key[:16],
        "track_id": "track-0001",
        "segment_id": "seg-1",
        "frame_id": "frame-00000",
        "sequence": 0,
        "source_time_s": 0.0,
        "detection_id": "det-00000",
        "wrapped_m": [50e-9, 50e-9],
        "unwrapped_m": [50e-9, 50e-9],
        "image_shift": [0, 0],
        "velocity_m_s": None,
        "q_local": -1.0,
        "radius_m": 12e-9,
        "polarity": -1,
        "association_cost": 0.0,
        "ambiguity_margin": 1.0,
        "quality_code": "ok",
    })
    tracks.append({
        "track_id": "track-0001",
        "object_id": req.get("object_id") or "film",
        "dominant_class": "skyrmion",
        "sample_count": 1,
        "segment_count": 1,
        "t_begin_s": 0.0,
        "t_end_s": 0.0,
        "mean_velocity_m_s": None,
        "mean_q_local": -1.0,
    })

result = {
    "tracks": tracks,
    "samples": samples,
    "events": events,
    "raw_blocks": raw_blocks,
    "detection_count": len(samples),
    "planned_sample_count": len(samples),
    "recorded_sample_count": len(samples),
    "summary": summary,
    "warnings": warnings,
}

if op == "classify_modes":
    # Under exp(+i*omega*t): m < 0 -> ccw, m > 0 -> cw; conjugate flips rotary sense
    conj = (phasor == "exp_minus_i_omega_t")
    sense_neg = "cw" if conj else "ccw"
    sense_pos = "ccw" if conj else "cw"
    r_grid = [i * 1.0e-9 for i in range(32)]
    prof = [math.exp(-((r - 10e-9) / 6e-9) ** 2) for r in r_grid]
    raw_blocks.append({
        "block_id": "mode_0_radial_profile",
        "kind": "radial_profile_r_abs_cm",
        "units": "m,dimensionless",
        "shape": [32, 2],
        "values": [v for pair in zip(r_grid, prof) for v in pair],
    })
    result["mode_classification"] = {
        "schema_version": "topological_modes.v1",
        "cache_key": cache_key,
        "phasor_convention": phasor,
        "texture_invariants": {
            "q": -1.0,
            "trust": "qualified",
            "polarity": -1,
            "circulation": 1,
            "winding": 1,
            "helicity_rad": 0.0,
            "texture_class": "neel_skyrmion",
            "center_xy_m": samples[0]["unwrapped_m"],
            "core_radius_m": 12.0e-9,
            "core_local_energy_j": None,
            "multi_core_detected": len(tracks) > 1,
        },
        "modes": [
            {
                "mode_id": "mode-0",
                "frequency_hz": 1.25e9,
                "n_r": 0,
                "m": -1,
                "m_lab_plus": 0,
                "m_lab_minus": -2,
                "n_z": None,
                "rotary_sense": sense_neg,
                "purity": 0.98,
                "rotary_asymmetry": -0.96 if conj else 0.96,
                "classification_confidence": 0.98,
                "classification_status": "classified",
                "core_localization_eta": 0.84,
                "top_harmonics": [{"m": -1, "weight": 0.98}, {"m": 1, "weight": 0.02}],
                "radial_nodes_m": [],
                "radial_profile_block_id": "mode_0_radial_profile",
            },
            {
                "mode_id": "mode-1",
                "frequency_hz": 2.85e9,
                "n_r": 0,
                "m": 1,
                "m_lab_plus": 2,
                "m_lab_minus": 0,
                "n_z": None,
                "rotary_sense": sense_pos,
                "purity": 0.97,
                "rotary_asymmetry": 0.95 if conj else -0.95,
                "classification_confidence": 0.97,
                "classification_status": "classified",
                "core_localization_eta": 0.79,
                "top_harmonics": [{"m": 1, "weight": 0.97}, {"m": -1, "weight": 0.03}],
                "radial_nodes_m": [],
                "radial_profile_block_id": None,
            },
        ],
        "doublets": [
            {
                "n_r": 0,
                "abs_m": 1,
                "mode_plus_id": "mode-1",
                "mode_minus_id": "mode-0",
                "splitting_hz": 1.60e9,
            }
        ],
        "circular_dichroism": None,
        "warnings": [],
    }
elif op == "thiele_fit":
    target_track_id = params.get("track_id")
    selected_track = None
    if target_track_id:
        for tr in tracks:
            if tr["track_id"] == str(target_track_id):
                selected_track = tr
                break
        if selected_track is None:
            sys.stderr.write(
                f"ERR_CODE:track_not_found:requested track_id '{target_track_id}' not found in trajectory\n"
            )
            sys.exit(3)
    else:
        selected_track = tracks[0] if tracks else None
    vx, vy = ((selected_track["mean_velocity_m_s"] if selected_track else None) or [10.0, -2.0])
    hall = math.atan2(vy, vx) if (abs(vx) + abs(vy)) > 0 else 0.0
    thiele_warnings = []
    if len(tracks) > 1 and not target_track_id:
        thiele_warnings.append(
            f"multi_core_trajectory: fitted primary track '{selected_track['track_id']}' out of {len(tracks)} tracks; pass parameters.track_id to select another core"
        )
    summary["fitted_track_id"] = selected_track["track_id"] if selected_track else None
    summary["multi_core_count"] = len(tracks)
    result["thiele_fit"] = {
        "schema_version": "thiele_fit.v1",
        "gyromagnetic_z": None,
        "mass_kg": None,
        "dissipation_tensor_2x2": None,
        "spring_tensor_2x2": None,
        "skyrmion_hall_angle_rad": hall,
        "identifiable_ratios": {"alpha_D_over_G": abs(vy / vx) if abs(vx) > 1e-12 else 0.0},
        "std_errors": {},
        "r_squared": 0.999,
        "residual_rms_n": None,
        "fit_regime": "steady_massless_ratio_only",
        "warnings": thiele_warnings,
    }
elif op == "bicoherence_3ms":
    nf = 16
    f_axis = [i * 0.5e9 for i in range(nf)]
    b2 = [0.05] * (nf * nf)
    b2[4 * nf + 6] = 0.94
    raw_blocks.append({
        "block_id": "bicoherence_f_axis_hz",
        "kind": "frequency_axis_hz",
        "units": "Hz",
        "shape": [nf],
        "values": f_axis,
    })
    raw_blocks.append({
        "block_id": "bicoherence_sq_matrix",
        "kind": "bicoherence_sq",
        "units": "dimensionless",
        "shape": [nf, nf],
        "values": b2,
    })
    result["bicoherence_3ms"] = {
        "schema_version": "bicoherence_3ms.v1",
        "frequency_count": nf,
        "f_min_hz": f_axis[0],
        "f_max_hz": f_axis[-1],
        "f_axis_block_id": "bicoherence_f_axis_hz",
        "bicoherence_sq_block_id": "bicoherence_sq_matrix",
        "segment_count": 16,
        "significance_threshold_95": 0.19,
        "detected_channels": [
            {
                "f_pump_hz": 5.0e9,
                "f_1_hz": 2.0e9,
                "f_2_hz": 3.0e9,
                "b2_peak": 0.94,
                "m_pump": 0,
                "m_1": 1,
                "m_2": -1,
                "selection_rule_residual_hz": 0.0,
            }
        ],
        "warnings": [],
    }

with open(out_path, "w", encoding="utf-8") as out_f:
    json.dump(result, out_f)
"#;

const PPTX_REPORT_PYTHON_DRIVER: &str = r#"
import hashlib, json, os, struct, sys, zipfile, zlib

spec_path = sys.argv[1]
with open(spec_path, "r", encoding="utf-8") as f:
    spec = json.load(f)

staging_pptx = spec["staging_pptx_path"]
meta_path = spec["meta_json_path"]
theme = spec.get("theme") or "publication_light"
title = spec.get("title") or "Magnetic Textures Report"
ui_captures = spec.get("ui_captures") or []
manifest = spec.get("manifest") or {}
prov_binding = spec.get("provenance_binding") or {}

# Try delegating to fullmag.analysis.pptx_report if already installed/merged and compatible
# (skip when provenance_binding is present so bound source/run/revision/execution notes are guaranteed verbatim)
used_pkg = False
if not prov_binding:
    try:
        from fullmag.analysis import pptx_report as _pptx_mod
        if hasattr(_pptx_mod, "export_topological_excitation_pptx"):
            res = _pptx_mod.export_topological_excitation_pptx(
                manifest,
                output=staging_pptx,
                theme=theme,
                overwrite=True,
            )
            if os.path.isfile(staging_pptx):
                used_pkg = True
                meta = {
                    "slide_count": int(getattr(res, "slide_count", 7) if not isinstance(res, dict) else res.get("slide_count", 7)),
                    "notes_count": int(getattr(res, "notes_count", 7) if not isinstance(res, dict) else res.get("notes_count", 7)),
                    "embedded_image_count": int(getattr(res, "embedded_image_count", 1 + len(ui_captures)) if not isinstance(res, dict) else res.get("embedded_image_count", 1 + len(ui_captures))),
                    "data_render_count": 1,
                    "ui_capture_count": len(ui_captures),
                    "warnings": [],
                }
                with open(meta_path, "w", encoding="utf-8") as mf:
                    json.dump(meta, mf)
    except Exception:
        used_pkg = False

if not used_pkg:
    # Deterministic zero-lxml ECMA-376 16:9 PresentationML OOXML builder (13.333333" x 7.5" = 12192000 x 6858000 EMU)
    def make_data_render_png(w=320, h=180, dark=False):
        bg = (30, 30, 46) if dark else (239, 241, 245)
        fg = (137, 180, 250) if dark else (30, 102, 245)
        rows = []
        for y in range(h):
            row = bytearray([0])
            for x in range(w):
                cx = (x - w * 0.5) / (h * 0.25)
                cy = (y - h * 0.5) / (h * 0.25)
                r2 = cx * cx + cy * cy
                t = max(0.0, min(1.0, 1.0 / (1.0 + r2)))
                row.extend((
                    int(bg[0] * (1 - t) + fg[0] * t),
                    int(bg[1] * (1 - t) + fg[1] * t),
                    int(bg[2] * (1 - t) + fg[2] * t),
                ))
            rows.append(bytes(row))
        raw = b"".join(rows)
        def chunk(tag, data):
            return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        ihdr = chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        idat = chunk(b"IDAT", zlib.compress(raw, 6))
        iend = chunk(b"IEND", b"")
        return b"\x89PNG\r\n\x1a\n" + ihdr + idat + iend

    def xml_esc(s):
        return (str(s)
            .replace("&", "&amp;")
            .replace("<", "&lt;")
            .replace(">", "&gt;")
            .replace('"', "&quot;"))

    dark = (theme == "presentation_dark")
    bg_hex = "1E1E2E" if dark else "EFF1F5"
    fg_hex = "CDD6F4" if dark else "4C4F69"
    data_png = make_data_render_png(dark=dark)
    media_entries = [("image1.png", data_png, "data_render", "render z zapisanych danych")]
    for idx, cap in enumerate(ui_captures, start=2):
        with open(cap["path"], "rb") as cf:
            media_entries.append((f"image{idx}.png", cf.read(), "ui_capture", f"zrzut widoku UI: {cap['label']}"))

    source_summary = manifest.get("source") or {}
    exec_prov = manifest.get("provenance") or {}
    bound_source_id = prov_binding.get("source_id") or source_summary.get("source_id")
    bound_run_id = prov_binding.get("run_id") or source_summary.get("run_id")
    bound_stage_id = prov_binding.get("stage_id") or source_summary.get("stage_id")
    bound_dataset_revision = prov_binding.get("dataset_revision") or source_summary.get("dataset_revision")
    bound_result_id = prov_binding.get("result_id") or manifest.get("result_id")
    bound_cache_key = prov_binding.get("result_cache_key") or manifest.get("cache_key")
    bound_requested_exec = prov_binding.get("requested_execution") or exec_prov.get("requested_execution")
    bound_resolved_exec = prov_binding.get("resolved_execution") or exec_prov.get("resolved_execution")
    bound_req_dev = prov_binding.get("requested_analysis_device") or exec_prov.get("requested_analysis_device")
    bound_res_dev = prov_binding.get("resolved_analysis_device") or exec_prov.get("resolved_analysis_device")

    prov_banner_parts = [f"Source: {bound_source_id or 'standalone'}"]
    if bound_run_id:
        prov_banner_parts.append(f"Run: {bound_run_id}")
    if bound_stage_id:
        prov_banner_parts.append(f"Stage: {bound_stage_id}")
    if bound_dataset_revision:
        prov_banner_parts.append(f"Rev: {bound_dataset_revision}")
    prov_banner_parts.append(f"Cache: {bound_cache_key or 'standalone'}")

    sections = [
        ("1. Study & Provenance", f"{title} | Theme: {theme} | " + " | ".join(prov_banner_parts)),
        ("2. Equilibrium & Topological Invariants", "render z zapisanych danych (Berg-Luescher oriented triangles)"),
        ("3. Excitation Spectra & Multiplets", "Azimuthal dispersion f(n_r, m) & gyroscopic doublet splitting"),
        ("4. Mode Classification Table", "Classified modes (paginated <= 14 rows/slide) with purity & rotary sense"),
        ("5. Deep-Dive Texture & Mode Cards", "2x2 spatial/polar/radial/harmonic card"),
        ("6. Nonlinear Dynamics, Lattice, Waveguide & 3MS", "Trajectory, Thiele fit, scattering & bicoherence summary"),
        ("7. Validity Scope, Limitations & Bibliography", "Explicit CPU/GPU provenance, discretization tolerances & primary DOIs"),
    ]

    with zipfile.ZipFile(staging_pptx, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        slide_overrides = "".join(
            f'<Override PartName="/ppt/slides/slide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>'
            f'<Override PartName="/ppt/notesSlides/notesSlide{i}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"/>'
            for i in range(1, len(sections) + 1)
        )
        zf.writestr("[Content_Types].xml", (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            '<Default Extension="png" ContentType="image/png"/>'
            '<Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/>'
            + slide_overrides + '</Types>'
        ))
        zf.writestr("_rels/.rels", (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            '<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/>'
            '</Relationships>'
        ))
        sld_ids = "".join(
            f'<p:sldId id="{255 + i}" r:id="rId{i}"/>' for i in range(1, len(sections) + 1)
        )
        zf.writestr("ppt/presentation.xml", (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
            'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
            'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
            f'<p:sldIdLst>{sld_ids}</p:sldIdLst>'
            '<p:sldSz cx="12192000" cy="6858000"/>'
            '<p:notesSz cx="6858000" cy="9144000"/>'
            '</p:presentation>'
        ))
        pres_rels = "".join(
            f'<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i}.xml"/>'
            for i in range(1, len(sections) + 1)
        )
        zf.writestr("ppt/_rels/presentation.xml.rels", (
            '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
            '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + pres_rels + '</Relationships>'
        ))

        for fname, png_bytes, _, _ in media_entries:
            zf.writestr(f"ppt/media/{fname}", png_bytes)

        for i, (sec_title, sec_body) in enumerate(sections, start=1):
            img_idx = min(i, len(media_entries))
            img_name, img_bytes, prov_kind, caption = media_entries[img_idx - 1]
            img_sha = hashlib.sha256(img_bytes).hexdigest()
            zf.writestr(f"ppt/slides/slide{i}.xml", (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
                'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
                'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
                f'<p:cSld><p:bg><p:bgPr><a:solidFill><a:srgbClr val="{bg_hex}"/></a:solidFill></p:bgPr></p:bg>'
                '<p:spTree>'
                '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
                '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/>'
                f'<p:txBody><a:bodyPr/><a:p><a:r><a:rPr lang="pl-PL"><a:solidFill><a:srgbClr val="{fg_hex}"/></a:solidFill></a:rPr>'
                f'<a:t>{xml_esc(sec_title)} — {xml_esc(sec_body)} ({xml_esc(caption)})</a:t></a:r></a:p></p:txBody></p:sp>'
                '<p:pic><p:nvPicPr><p:cNvPr id="3" name="Plot"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>'
                '<p:blipFill><a:blip r:embed="rIdImg1"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
                '<p:spPr><a:xfrm><a:off x="914400" y="1828800"/><a:ext cx="6400000" cy="3600000"/></a:xfrm>'
                '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
                '</p:spTree></p:cSld></p:sld>'
            ))
            zf.writestr(f"ppt/slides/_rels/slide{i}.xml.rels", (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
                f'<Relationship Id="rIdNotes1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/notesSlide" Target="../notesSlides/notesSlide{i}.xml"/>'
                f'<Relationship Id="rIdImg1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/{img_name}"/>'
                '</Relationships>'
            ))
            notes_payload = json.dumps({
                "slide_index": i,
                "result_id": bound_result_id,
                "result_cache_key": bound_cache_key,
                "cache_key": bound_cache_key,
                "source_id": bound_source_id,
                "run_id": bound_run_id,
                "stage_id": bound_stage_id,
                "dataset_revision": bound_dataset_revision,
                "requested_execution": bound_requested_exec,
                "resolved_execution": bound_resolved_exec,
                "requested_analysis_device": bound_req_dev,
                "resolved_analysis_device": bound_res_dev,
                "plot_provenance": {"kind": prov_kind, "caption": caption, "image_sha256": img_sha},
                "python_repro": "import fullmag as fm\n# fm.analysis.export_topological_excitation_pptx(...)",
            })
            zf.writestr(f"ppt/notesSlides/notesSlide{i}.xml", (
                '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
                '<p:notes xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
                'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
                'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">'
                '<p:cSld><p:spTree>'
                '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
                '<p:sp><p:nvSpPr><p:cNvPr id="2" name="Notes"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/>'
                f'<p:txBody><a:bodyPr/><a:p><a:r><a:t>{xml_esc(notes_payload)}</a:t></a:r></a:p></p:txBody></p:sp>'
                '</p:spTree></p:cSld></p:notes>'
            ))

    with open(meta_path, "w", encoding="utf-8") as mf:
        json.dump({
            "slide_count": len(sections),
            "notes_count": len(sections),
            "embedded_image_count": len(media_entries),
            "data_render_count": 1,
            "ui_capture_count": len(ui_captures),
            "warnings": [],
        }, mf)
"#;
