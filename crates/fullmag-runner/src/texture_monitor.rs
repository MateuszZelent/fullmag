//! Accepted-step magnetic texture monitor observer and exact FDM / FEM P1 planar support extraction.
//!
//! Design invariants:
//! - Completely decoupled from `LiveFieldCadence` (UI refresh throttling never changes measurement count).
//! - Rejected integrator trial steps and non-physical relaxation iterations never emit transport samples.
//! - Backpressure policies (`Preview`, `Tracks`, `Replayable`) preserve explicit drop/gap provenance and segment breaks.
//! - Worker faults are isolated so solver execution never panics or corrupts state.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::f64::consts::{FRAC_PI_2, PI};

use fullmag_ir::{
    TextureAnalysisDeviceIR, TextureFamilyIR, TextureMonitorIR, TextureMonitorPlaneIR,
    TextureSliceModeIR, TextureStoragePolicyIR,
};
use serde::{Deserialize, Serialize};

/// Historical live full-volume sample limit (`2^21` cells/nodes) for comparison tests.
pub const DEFAULT_LIVE_FULL_FIELD_MAX_SAMPLES: usize = 1 << 21;
/// Preview backpressure limit: keep at most 2 pending frames (newest retained on overflow).
pub const PREVIEW_MAX_PENDING_FRAMES: usize = 2;
/// Schedule tolerance in seconds for floating-point step boundary comparisons.
pub const TEXTURE_SCHEDULE_TIME_TOLERANCE_S: f64 = 1.0e-18;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureStepDisposition {
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureStepKind {
    PhysicalTime,
    RelaxationIteration,
    AssumedIndex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureObserverLifecycle {
    Running,
    Paused,
    Cancelled,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum TextureObserverHealth {
    Healthy,
    Faulted { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureOwnershipFence {
    pub run_id: String,
    pub stage_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub session_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextureStreamGap {
    pub first_missing_sequence: u64,
    pub last_missing_sequence: u64,
    pub t_begin_s: f64,
    pub t_end_s: f64,
    pub reason: String,
    pub segment_after: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextureFrameCapture {
    pub frame_id: String,
    pub monitor_id: String,
    pub sequence: u64,
    pub segment_id: u64,
    pub segment_break: bool,
    pub source_step: u64,
    pub source_time_s: f64,
    pub time_kind: TextureStepKind,
    pub field_revision: u64,
    pub mesh_revision: u64,
    pub q_total: f64,
    pub signed_moment_center_uv_m: Option<[f64; 2]>,
    pub valid_triangle_count: usize,
    pub payload_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextureCommittedChunkReceipt {
    pub chunk_id: String,
    pub sequences: Vec<u64>,
    pub sha256: String,
    pub closed: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TextureObserveOutcome {
    IgnoredRejectedStep,
    IgnoredNonPhysicalClock,
    NotDue,
    SkippedPaused,
    SkippedCancelled,
    SkippedWorkerFaulted { frame_sequence: u64 },
    BudgetExceededGapRecorded { frame_sequence: u64, reason: String },
    Enqueued {
        frame_id: String,
        sequence: u64,
        segment_id: u64,
        dropped_oldest_preview: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextureObserverError {
    OwnershipMismatch { expected: String, actual: String },
    InvalidEverySeconds,
    InvalidSourceTime,
    ForcedGpuUnsupported,
    OpenChunkNotReadable { chunk_id: String },
    SupportExtraction(support::TextureSupportError),
}

impl std::fmt::Display for TextureObserverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OwnershipMismatch { expected, actual } => {
                write!(f, "texture observer ownership mismatch: expected {expected}, got {actual}")
            }
            Self::InvalidEverySeconds => write!(f, "texture observer requires finite positive every_s"),
            Self::InvalidSourceTime => write!(f, "texture observer requires a finite, nonnegative, advancing physical clock"),
            Self::ForcedGpuUnsupported => {
                write!(f, "texture observer analysis_device='gpu' is unsupported in v1")
            }
            Self::OpenChunkNotReadable { chunk_id } => {
                write!(
                    f,
                    "replayable chunk '{chunk_id}' is still open and cannot be read for catch-up"
                )
            }
            Self::SupportExtraction(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for TextureObserverError {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextureMonitorCompletionReport {
    pub monitor_id: String,
    pub storage_policy: TextureStoragePolicyIR,
    pub requested_analysis_device: TextureAnalysisDeviceIR,
    pub resolved_analysis_device: TextureAnalysisDeviceIR,
    pub planned_sample_count: u64,
    pub recorded_sample_count: u64,
    pub dropped_preview_count: u64,
    pub rejected_step_count: u64,
    pub gaps: Vec<TextureStreamGap>,
    pub missing_durable_sequences: Vec<u64>,
    pub is_complete: bool,
    pub partial: bool,
}

#[derive(Debug, Clone)]
pub struct TextureMonitorStreamConfig {
    pub monitor: TextureMonitorIR,
    pub owner: TextureOwnershipFence,
    pub stage_start_time_s: f64,
    pub max_frame_bytes: usize,
    pub max_queue_bytes: usize,
}

impl TextureMonitorStreamConfig {
    pub fn new(monitor: TextureMonitorIR, owner: TextureOwnershipFence) -> Self {
        Self {
            monitor,
            owner,
            stage_start_time_s: 0.0,
            max_frame_bytes: 32 * 1024 * 1024,
            max_queue_bytes: 128 * 1024 * 1024,
        }
    }
}

pub struct TextureMonitorObserver {
    config: TextureMonitorStreamConfig,
    lifecycle: TextureObserverLifecycle,
    health: TextureObserverHealth,
    next_due_time_s: f64,
    last_sampled_time_s: Option<f64>,
    next_sequence: u64,
    current_segment_id: u64,
    pending_segment_break: bool,
    queued_frames: VecDeque<TextureFrameCapture>,
    queued_bytes: usize,
    durable_tracks_ledger: BTreeMap<u64, TextureFrameCapture>,
    planned_sequences: Vec<(u64, f64)>,
    open_chunks: BTreeSet<String>,
    committed_chunks: BTreeMap<String, TextureCommittedChunkReceipt>,
    committed_durable_sequences: BTreeSet<u64>,
    dropped_preview_count: u64,
    delivered_preview_count: u64,
    rejected_step_count: u64,
    gaps: Vec<TextureStreamGap>,
}

impl TextureMonitorObserver {
    pub fn new(config: TextureMonitorStreamConfig) -> Result<Self, TextureObserverError> {
        if !config.monitor.every_s.is_finite() || config.monitor.every_s <= 0.0 {
            return Err(TextureObserverError::InvalidEverySeconds);
        }
        if config.monitor.analysis_device == TextureAnalysisDeviceIR::Gpu {
            return Err(TextureObserverError::ForcedGpuUnsupported);
        }
        let start = config.stage_start_time_s;
        Ok(Self {
            config,
            lifecycle: TextureObserverLifecycle::Running,
            health: TextureObserverHealth::Healthy,
            next_due_time_s: start,
            last_sampled_time_s: None,
            next_sequence: 0,
            current_segment_id: 1,
            pending_segment_break: false,
            queued_frames: VecDeque::new(),
            queued_bytes: 0,
            durable_tracks_ledger: BTreeMap::new(),
            planned_sequences: Vec::new(),
            open_chunks: BTreeSet::new(),
            committed_chunks: BTreeMap::new(),
            committed_durable_sequences: BTreeSet::new(),
            dropped_preview_count: 0,
            delivered_preview_count: 0,
            rejected_step_count: 0,
            gaps: Vec::new(),
        })
    }

    pub fn lifecycle(&self) -> &TextureObserverLifecycle {
        &self.lifecycle
    }

    pub fn health(&self) -> &TextureObserverHealth {
        &self.health
    }

    pub fn queued_len(&self) -> usize {
        self.queued_frames.len()
    }

    pub fn dropped_preview_count(&self) -> u64 {
        self.dropped_preview_count
    }

    pub fn rejected_step_count(&self) -> u64 {
        self.rejected_step_count
    }

    pub fn gaps(&self) -> &[TextureStreamGap] {
        &self.gaps
    }

    pub fn durable_tracks_count(&self) -> usize {
        self.durable_tracks_ledger.len()
    }

    pub fn pause(&mut self) {
        if self.lifecycle == TextureObserverLifecycle::Running {
            self.lifecycle = TextureObserverLifecycle::Paused;
        }
    }

    pub fn resume(&mut self) {
        if self.lifecycle == TextureObserverLifecycle::Paused {
            self.lifecycle = TextureObserverLifecycle::Running;
        }
    }

    pub fn cancel(&mut self) {
        self.lifecycle = TextureObserverLifecycle::Cancelled;
    }

    /// Isolate analysis worker crashes or timeouts without aborting or corrupting the solver.
    pub fn record_worker_fault(&mut self, reason: impl Into<String>) {
        self.health = TextureObserverHealth::Faulted {
            reason: reason.into(),
        };
        self.current_segment_id += 1;
        self.pending_segment_break = true;
    }

    /// Recover after restarting a supervised worker, beginning a fresh trajectory segment.
    pub fn recover_worker(&mut self) {
        if matches!(self.health, TextureObserverHealth::Faulted { .. }) {
            self.health = TextureObserverHealth::Healthy;
            self.current_segment_id += 1;
            self.pending_segment_break = true;
        }
    }

    fn verify_owner(&self, owner: &TextureOwnershipFence) -> Result<(), TextureObserverError> {
        if &self.config.owner != owner {
            return Err(TextureObserverError::OwnershipMismatch {
                expected: format!(
                    "{}:{}:{}:{}",
                    self.config.owner.run_id,
                    self.config.owner.attempt_id,
                    self.config.owner.ownership_epoch,
                    self.config.owner.session_generation
                ),
                actual: format!(
                    "{}:{}:{}:{}",
                    owner.run_id,
                    owner.attempt_id,
                    owner.ownership_epoch,
                    owner.session_generation
                ),
            });
        }
        Ok(())
    }

    /// Observe one solver step using an already-extracted planar support slice.
    ///
    /// Notice that `LiveFieldCadence` is intentionally absent: UI refresh throttling
    /// never suppresses scheduled texture measurements.
    #[allow(clippy::too_many_arguments)]
    pub fn observe_step_support(
        &mut self,
        owner: &TextureOwnershipFence,
        disposition: TextureStepDisposition,
        step_kind: TextureStepKind,
        source_step: u64,
        source_time_s: f64,
        field_revision: u64,
        mesh_revision: u64,
        extracted_support: &support::ExtractedTextureSupport,
    ) -> Result<TextureObserveOutcome, TextureObserverError> {
        self.verify_owner(owner)?;

        if disposition == TextureStepDisposition::Rejected {
            self.rejected_step_count += 1;
            return Ok(TextureObserveOutcome::IgnoredRejectedStep);
        }

        if step_kind != TextureStepKind::PhysicalTime {
            return Ok(TextureObserveOutcome::IgnoredNonPhysicalClock);
        }

        match self.lifecycle {
            TextureObserverLifecycle::Paused => return Ok(TextureObserveOutcome::SkippedPaused),
            TextureObserverLifecycle::Cancelled | TextureObserverLifecycle::Completed => {
                return Ok(TextureObserveOutcome::SkippedCancelled);
            }
            TextureObserverLifecycle::Running => {}
        }

        let every_s = self.config.monitor.every_s;
        if !source_time_s.is_finite() || source_time_s < 0.0
            || self.last_sampled_time_s.is_some_and(|last| source_time_s < last)
        {
            return Err(TextureObserverError::InvalidSourceTime);
        }
        let tolerance = TEXTURE_SCHEDULE_TIME_TOLERANCE_S.min(every_s * 1.0e-6);
        if source_time_s + tolerance < self.next_due_time_s {
            return Ok(TextureObserveOutcome::NotDue);
        }
        if self
            .last_sampled_time_s
            .is_some_and(|last| (source_time_s - last).abs() <= tolerance)
        {
            return Ok(TextureObserveOutcome::NotDue);
        }

        let sequence = self.next_sequence;
        self.next_sequence += 1;
        self.last_sampled_time_s = Some(source_time_s);
        // A solver may jump across many sampling periods. Advance directly
        // to the next grid point without iterating over missed periods.
        let periods = ((source_time_s + tolerance - self.next_due_time_s) / every_s).floor().max(0.0) + 1.0;
        let next_due = self.next_due_time_s + periods * every_s;
        self.next_due_time_s = if next_due.is_finite() && next_due > source_time_s + tolerance {
            next_due
        } else {
            f64::INFINITY
        };
        self.planned_sequences.push((sequence, source_time_s));

        if let TextureObserverHealth::Faulted { reason } = &self.health {
            let reason_clone = format!("worker_fault:{reason}");
            self.record_gap(sequence, source_time_s, reason_clone);
            return Ok(TextureObserveOutcome::SkippedWorkerFaulted {
                frame_sequence: sequence,
            });
        }

        let payload_bytes = extracted_support.estimated_payload_bytes();
        if payload_bytes > self.config.max_frame_bytes {
            let reason = format!(
                "frame_byte_budget_exceeded:{}B>{}B",
                payload_bytes, self.config.max_frame_bytes
            );
            self.current_segment_id += 1;
            self.pending_segment_break = true;
            self.record_gap(sequence, source_time_s, reason.clone());
            return Ok(TextureObserveOutcome::BudgetExceededGapRecorded {
                frame_sequence: sequence,
                reason,
            });
        }

        let mut dropped_oldest_preview = false;
        match self.config.monitor.storage_policy {
            TextureStoragePolicyIR::Preview => {
                while self.queued_frames.len() >= PREVIEW_MAX_PENDING_FRAMES
                    || (self.queued_bytes + payload_bytes > self.config.max_queue_bytes
                        && !self.queued_frames.is_empty())
                {
                    if let Some(evicted) = self.queued_frames.pop_front() {
                        self.queued_bytes = self.queued_bytes.saturating_sub(evicted.payload_bytes);
                        self.dropped_preview_count += 1;
                        dropped_oldest_preview = true;
                        self.current_segment_id += 1;
                        self.pending_segment_break = true;
                        self.record_gap(
                            evicted.sequence,
                            evicted.source_time_s,
                            "preview_backpressure_drop".to_string(),
                        );
                    }
                }
            }
            TextureStoragePolicyIR::Tracks | TextureStoragePolicyIR::Replayable => {
                if self.queued_bytes + payload_bytes > self.config.max_queue_bytes {
                    let reason = "queue_byte_budget_exceeded".to_string();
                    self.current_segment_id += 1;
                    self.pending_segment_break = true;
                    self.record_gap(sequence, source_time_s, reason.clone());
                    return Ok(TextureObserveOutcome::BudgetExceededGapRecorded {
                        frame_sequence: sequence,
                        reason,
                    });
                }
            }
        }

        let segment_break = self.pending_segment_break;
        self.pending_segment_break = false;
        let segment_id = self.current_segment_id;
        let frame_id = format!("{}-f{:06}", self.config.monitor.monitor_id, sequence);
        let capture = TextureFrameCapture {
            frame_id: frame_id.clone(),
            monitor_id: self.config.monitor.monitor_id.clone(),
            sequence,
            segment_id,
            segment_break,
            source_step,
            source_time_s,
            time_kind: step_kind,
            field_revision,
            mesh_revision,
            q_total: extracted_support.charge,
            signed_moment_center_uv_m: extracted_support.signed_moment_center_uv_m,
            valid_triangle_count: extracted_support.triangles.len(),
            payload_bytes,
        };

        if matches!(
            self.config.monitor.storage_policy,
            TextureStoragePolicyIR::Tracks | TextureStoragePolicyIR::Replayable
        ) {
            self.durable_tracks_ledger.insert(sequence, capture.clone());
        }
        self.queued_bytes += capture.payload_bytes;
        self.queued_frames.push_back(capture);

        Ok(TextureObserveOutcome::Enqueued {
            frame_id,
            sequence,
            segment_id,
            dropped_oldest_preview,
        })
    }

    fn record_gap(&mut self, sequence: u64, time_s: f64, reason: String) {
        let segment_after = self.current_segment_id;
        if let Some(last) = self.gaps.last_mut() {
            if last.reason == reason && last.last_missing_sequence + 1 == sequence {
                last.last_missing_sequence = sequence;
                last.t_end_s = time_s;
                last.segment_after = segment_after;
                return;
            }
        }
        self.gaps.push(TextureStreamGap {
            first_missing_sequence: sequence,
            last_missing_sequence: sequence,
            t_begin_s: time_s,
            t_end_s: time_s,
            reason,
            segment_after,
        });
    }

    /// Pop the next queued frame for the supervised worker.
    pub fn pop_next_queued_frame(&mut self) -> Option<TextureFrameCapture> {
        let frame = self.queued_frames.pop_front()?;
        self.queued_bytes = self.queued_bytes.saturating_sub(frame.payload_bytes);
        if self.config.monitor.storage_policy == TextureStoragePolicyIR::Preview {
            self.delivered_preview_count += 1;
        }
        Some(frame)
    }

    /// Register an open chunk writer (`Replayable` mode must never read open chunks!).
    pub fn register_open_chunk(&mut self, chunk_id: impl Into<String>) {
        self.open_chunks.insert(chunk_id.into());
    }

    /// Publish a closed, verified chunk so `Replayable` mode can mark those sequences durable.
    pub fn commit_durable_chunk(
        &mut self,
        receipt: TextureCommittedChunkReceipt,
    ) -> Result<(), TextureObserverError> {
        if !receipt.closed {
            return Err(TextureObserverError::OpenChunkNotReadable {
                chunk_id: receipt.chunk_id,
            });
        }
        self.open_chunks.remove(&receipt.chunk_id);
        for &seq in &receipt.sequences {
            self.committed_durable_sequences.insert(seq);
        }
        self.committed_chunks
            .insert(receipt.chunk_id.clone(), receipt);
        Ok(())
    }

    /// Catch up on a chunk in `Replayable` mode; fails closed if the chunk is still open.
    pub fn read_committed_chunk_sequences(
        &self,
        chunk_id: &str,
    ) -> Result<&[u64], TextureObserverError> {
        if self.open_chunks.contains(chunk_id) {
            return Err(TextureObserverError::OpenChunkNotReadable {
                chunk_id: chunk_id.to_string(),
            });
        }
        self.committed_chunks
            .get(chunk_id)
            .map(|receipt| receipt.sequences.as_slice())
            .ok_or_else(|| TextureObserverError::OpenChunkNotReadable {
                chunk_id: chunk_id.to_string(),
            })
    }

    /// Delete the ephemeral live preview queue at stage completion without touching durable results.
    pub fn clear_ephemeral_preview_buffer(&mut self) {
        self.queued_frames.clear();
        self.queued_bytes = 0;
    }

    pub fn durable_frame(&self, sequence: u64) -> Option<&TextureFrameCapture> {
        self.durable_tracks_ledger.get(&sequence)
    }

    /// Finalize the stage, comparing durable records against the planned schedule.
    pub fn finalize_stage(&mut self) -> TextureMonitorCompletionReport {
        self.lifecycle = TextureObserverLifecycle::Completed;
        let planned_sample_count = self.planned_sequences.len() as u64;
        let (recorded_sample_count, missing_durable_sequences, is_complete) =
            match self.config.monitor.storage_policy {
                TextureStoragePolicyIR::Preview => {
                    let count = self.delivered_preview_count;
                    let complete = count == planned_sample_count && self.dropped_preview_count == 0 && self.gaps.is_empty();
                    (count, Vec::new(), complete)
                }
                TextureStoragePolicyIR::Tracks => {
                    let missing: Vec<u64> = self
                        .planned_sequences
                        .iter()
                        .map(|(seq, _)| *seq)
                        .filter(|seq| !self.durable_tracks_ledger.contains_key(seq))
                        .collect();
                    let count = self.durable_tracks_ledger.len() as u64;
                    let complete = missing.is_empty() && self.gaps.is_empty();
                    (count, missing, complete)
                }
                TextureStoragePolicyIR::Replayable => {
                    let missing: Vec<u64> = self
                        .planned_sequences
                        .iter()
                        .map(|(seq, _)| *seq)
                        .filter(|seq| !self.committed_durable_sequences.contains(seq))
                        .collect();
                    let count = self.committed_durable_sequences.len() as u64;
                    let complete =
                        missing.is_empty() && self.gaps.is_empty() && self.open_chunks.is_empty();
                    (count, missing, complete)
                }
            };

        TextureMonitorCompletionReport {
            monitor_id: self.config.monitor.monitor_id.clone(),
            storage_policy: self.config.monitor.storage_policy,
            requested_analysis_device: self.config.monitor.analysis_device,
            resolved_analysis_device: TextureAnalysisDeviceIR::Cpu,
            planned_sample_count,
            recorded_sample_count,
            dropped_preview_count: self.dropped_preview_count,
            rejected_step_count: self.rejected_step_count,
            gaps: self.gaps.clone(),
            missing_durable_sequences,
            is_complete,
            partial: !is_complete && recorded_sample_count > 0,
        }
    }

    pub fn texture_family(&self) -> TextureFamilyIR {
        self.config.monitor.texture_family
    }

    pub fn support_plane(&self) -> TextureMonitorPlaneIR {
        self.config.monitor.support.plane
    }

    pub fn slice_mode(&self) -> TextureSliceModeIR {
        self.config.monitor.support.slice_mode
    }
}

pub mod support {
    use super::*;

    pub const MIN_UNIT_VECTOR_NORM: f64 = 1.0e-12;
    pub const SOLID_ANGLE_EXCEPTION_EPSILON: f64 = 1.0e-14;
    pub const ANTIPODAL_ANGLE_EPSILON_RAD: f64 = 1.0e-8;
    pub const UNDER_RESOLVED_EDGE_ANGLE_RAD: f64 = FRAC_PI_2;
    pub const MIN_MOMENT_CHARGE_DENOMINATOR: f64 = 1.0e-3;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum OrientedSupportPlane {
        Xy,
        Xz,
        Yz,
    }

    impl OrientedSupportPlane {
        /// Canonical right-handed `(u_axis, v_axis, normal)` matching `PlanarFrameIR::axis_preset`
        /// and `0940` (`xz` has normal `-y` so `u × v = n`).
        pub const fn canonical_frame(self, flip_normal: bool) -> ([f64; 3], [f64; 3], [f64; 3]) {
            let (u, v, n) = match self {
                Self::Xy => ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
                Self::Xz => ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
                Self::Yz => ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            };
            if flip_normal {
                // Reverse normal n -> -n and swap orientation by negating v -> -v so (u × v) · n = +1.
                (u, [-v[0], -v[1], -v[2]], [-n[0], -n[1], -n[2]])
            } else {
                (u, v, n)
            }
        }

        pub const fn normal_axis_index(self) -> usize {
            match self {
                Self::Xy => 2,
                Self::Xz => 1,
                Self::Yz => 0,
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum FemCarrierDiscretization {
        Tet4P1,
        Prism6P1,
        Hex8P1,
        Tet10P2,
        HigherOrder { fe_order: u8 },
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum TextureSupportError {
        UnsupportedDiscretization { reason: String },
        MeshRevisionMismatch { expected: u64, actual: u64 },
        GridDimensionMismatch { expected: usize, actual: usize },
        LayerIndexOutOfBounds { layer: usize, layer_count: usize },
        ObjectNotFound { object_id: String },
        EmptySupport { object_id: String },
        InvalidMagnetization { vertex_index: usize },
        ExceptionalSphericalTriangle { triangle_index: usize },
        NodeIndexOutOfBounds { node: usize, node_count: usize },
        NonManifoldSupport {
            nonmanifold_edges: usize,
            orientation_mismatches: usize,
        },
    }

    impl std::fmt::Display for TextureSupportError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::UnsupportedDiscretization { reason } => {
                    write!(f, "unsupported discretization: {reason}")
                }
                Self::MeshRevisionMismatch { expected, actual } => {
                    write!(
                        f,
                        "mesh revision mismatch: expected revision {expected}, got {actual}"
                    )
                }
                Self::GridDimensionMismatch { expected, actual } => {
                    write!(
                        f,
                        "grid buffer length mismatch: expected {expected}, got {actual}"
                    )
                }
                Self::LayerIndexOutOfBounds { layer, layer_count } => {
                    write!(
                        f,
                        "slice layer index {layer} out of bounds for {layer_count} layers"
                    )
                }
                Self::ObjectNotFound { object_id } => {
                    write!(f, "target object_id '{object_id}' has no cells/elements in carrier")
                }
                Self::EmptySupport { object_id } => {
                    write!(
                        f,
                        "planar cut produced empty oriented support for object_id '{object_id}'"
                    )
                }
                Self::InvalidMagnetization { vertex_index } => {
                    write!(
                        f,
                        "invalid or zero-norm magnetization at support vertex {vertex_index}"
                    )
                }
                Self::ExceptionalSphericalTriangle { triangle_index } => {
                    write!(
                        f,
                        "ambiguous antipodal spherical triangle at index {triangle_index}"
                    )
                }
                Self::NodeIndexOutOfBounds { node, node_count } => {
                    write!(
                        f,
                        "element node index {node} out of bounds for {node_count} nodes"
                    )
                }
                Self::NonManifoldSupport {
                    nonmanifold_edges,
                    orientation_mismatches,
                } => write!(
                    f,
                    "non-manifold support topology (nonmanifold_edges={nonmanifold_edges}, orientation_mismatches={orientation_mismatches})"
                ),
            }
        }
    }

    impl std::error::Error for TextureSupportError {}

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SupportManifoldSummary {
        pub connected_component_count: usize,
        pub boundary_edge_count: usize,
        pub boundary_loop_count: usize,
        pub nonmanifold_edge_count: usize,
        pub orientation_mismatch_count: usize,
    }

    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ExtractedTextureSupport {
        pub object_id: String,
        pub plane: OrientedSupportPlane,
        pub flip_normal: bool,
        pub u_axis: [f64; 3],
        pub v_axis: [f64; 3],
        pub normal: [f64; 3],
        pub slice_coordinate_m: f64,
        pub mesh_revision: u64,
        pub points_uv_m: Vec<[f64; 2]>,
        pub points_world_m: Vec<[f64; 3]>,
        pub samples: Vec<[f64; 3]>,
        pub triangles: Vec<[usize; 3]>,
        pub triangle_areas_m2: Vec<f64>,
        pub triangle_centroids_uv_m: Vec<[f64; 2]>,
        pub triangle_charges: Vec<f64>,
        pub charge: f64,
        pub signed_moment_center_uv_m: Option<[f64; 2]>,
        pub total_area_m2: f64,
        pub max_edge_angle_rad: f64,
        pub under_resolved: bool,
        pub topology: SupportManifoldSummary,
    }

    impl ExtractedTextureSupport {
        pub fn estimated_payload_bytes(&self) -> usize {
            self.points_uv_m.len() * 16
                + self.points_world_m.len() * 24
                + self.samples.len() * 24
                + self.triangles.len() * 32
                + 256
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct FdmGridSupportInput<'a> {
        pub grid: [usize; 3],
        pub origin_m: [f64; 3],
        pub cell_size_m: [f64; 3],
        pub magnetization: &'a [[f64; 3]],
        pub cell_object_ids: &'a [Option<&'a str>],
        pub target_object_id: &'a str,
        pub plane: OrientedSupportPlane,
        pub flip_normal: bool,
        pub layer_index: Option<usize>,
        pub roi_uv_bounds_m: Option<(f64, f64, f64, f64)>,
        pub mesh_revision: u64,
    }

    /// Extract an `object_id`-scoped FDM planar support using strict 4-corner plaquette ownership.
    ///
    /// A plaquette `(iu, iv) -> (iu+1, iv) -> (iu+1, iv+1) -> (iu, iv+1)` is admitted if and only
    /// if ALL FOUR corner cells belong to `target_object_id`. Touching neighbor objects, voids, and
    /// interior holes never form bridging triangles across boundaries.
    pub fn extract_fdm_plaquette_support(
        input: FdmGridSupportInput<'_>,
    ) -> Result<ExtractedTextureSupport, TextureSupportError> {
        let [nx, ny, nz] = input.grid;
        let total_cells = nx * ny * nz;
        if input.magnetization.len() != total_cells || input.cell_object_ids.len() != total_cells {
            return Err(TextureSupportError::GridDimensionMismatch {
                expected: total_cells,
                actual: input.magnetization.len().min(input.cell_object_ids.len()),
            });
        }
        if !input
            .cell_object_ids
            .iter()
            .any(|owner| *owner == Some(input.target_object_id))
        {
            return Err(TextureSupportError::ObjectNotFound {
                object_id: input.target_object_id.to_string(),
            });
        }

        let (nu, nv, layer_count) = match input.plane {
            OrientedSupportPlane::Xy => (nx, ny, nz),
            OrientedSupportPlane::Xz => (nx, nz, ny),
            OrientedSupportPlane::Yz => (ny, nz, nx),
        };
        if layer_count == 0 {
            return Err(TextureSupportError::EmptySupport {
                object_id: input.target_object_id.to_string(),
            });
        }
        let layer = input.layer_index.unwrap_or((layer_count - 1) / 2);
        if layer >= layer_count {
            return Err(TextureSupportError::LayerIndexOutOfBounds { layer, layer_count });
        }
        if nu < 2 || nv < 2 {
            return Err(TextureSupportError::EmptySupport {
                object_id: input.target_object_id.to_string(),
            });
        }

        let (u_axis, v_axis, normal) = input.plane.canonical_frame(input.flip_normal);
        let cell_3d = |iu: usize, iv: usize| -> (usize, [f64; 3]) {
            let (ix, iy, iz) = match input.plane {
                OrientedSupportPlane::Xy => (iu, iv, layer),
                OrientedSupportPlane::Xz => (iu, layer, iv),
                OrientedSupportPlane::Yz => (layer, iu, iv),
            };
            let idx = (iz * ny + iy) * nx + ix;
            let world = [
                input.origin_m[0] + (ix as f64 + 0.5) * input.cell_size_m[0],
                input.origin_m[1] + (iy as f64 + 0.5) * input.cell_size_m[1],
                input.origin_m[2] + (iz as f64 + 0.5) * input.cell_size_m[2],
            ];
            (idx, world)
        };

        let (_, sample_world0) = cell_3d(0, 0);
        let slice_coordinate_m = sample_world0[input.plane.normal_axis_index()];

        let in_roi = |uv: [f64; 2]| -> bool {
            match input.roi_uv_bounds_m {
                Some((u_min, u_max, v_min, v_max)) => {
                    uv[0] >= u_min && uv[0] <= u_max && uv[1] >= v_min && uv[1] <= v_max
                }
                None => true,
            }
        };

        let mut vertex_remap: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        let mut points_uv_m = Vec::new();
        let mut points_world_m = Vec::new();
        let mut samples = Vec::new();
        let mut triangles = Vec::new();

        for iv in 0..(nv - 1) {
            for iu in 0..(nu - 1) {
                let corners = [(iu, iv), (iu + 1, iv), (iu + 1, iv + 1), (iu, iv + 1)];
                let mut corner_data = [(0usize, [0.0; 3], [0.0; 2]); 4];
                let mut all_owned = true;
                for (slot, &(cu, cv)) in corners.iter().enumerate() {
                    let (cell_idx, world) = cell_3d(cu, cv);
                    let uv = [dot3(world, u_axis), dot3(world, v_axis)];
                    if input.cell_object_ids[cell_idx] != Some(input.target_object_id)
                        || !in_roi(uv)
                    {
                        all_owned = false;
                        break;
                    }
                    corner_data[slot] = (cell_idx, world, uv);
                }
                if !all_owned {
                    continue;
                }

                let mut local_vid = [0usize; 4];
                for (slot, &(cu, cv)) in corners.iter().enumerate() {
                    let (cell_idx, world, uv) = corner_data[slot];
                    let vid = *vertex_remap.entry((cu, cv)).or_insert_with(|| {
                        let next = samples.len();
                        points_uv_m.push(uv);
                        points_world_m.push(world);
                        samples.push(input.magnetization[cell_idx]);
                        next
                    });
                    local_vid[slot] = vid;
                }

                for tri in [
                    [local_vid[0], local_vid[1], local_vid[2]],
                    [local_vid[0], local_vid[2], local_vid[3]],
                ] {
                    let oriented = orient_triangle_ccw_uv(&points_uv_m, tri);
                    if triangle_area_uv(&points_uv_m, oriented) > 1.0e-30 {
                        triangles.push(oriented);
                    }
                }
            }
        }

        if triangles.is_empty() {
            return Err(TextureSupportError::EmptySupport {
                object_id: input.target_object_id.to_string(),
            });
        }

        finalize_extracted_support(
            input.target_object_id.to_string(),
            input.plane,
            input.flip_normal,
            u_axis,
            v_axis,
            normal,
            slice_coordinate_m,
            input.mesh_revision,
            points_uv_m,
            points_world_m,
            samples,
            triangles,
        )
    }

    #[derive(Debug, Clone, Copy)]
    pub struct FemTet4SupportInput<'a> {
        pub discretization: FemCarrierDiscretization,
        pub mesh_revision: u64,
        pub expected_mesh_revision: Option<u64>,
        pub nodes_world_m: &'a [[f64; 3]],
        pub magnetization: &'a [[f64; 3]],
        pub elements: &'a [[u32; 4]],
        pub element_object_ids: &'a [Option<&'a str>],
        /// Optional map from `elements` node indices into canonical global node IDs
        /// (verifying invariance under local per-part node numbering).
        pub local_to_global_node_ids: Option<&'a [u32]>,
        pub target_object_id: &'a str,
        pub plane: OrientedSupportPlane,
        pub flip_normal: bool,
        pub slice_coordinate_m: Option<f64>,
        pub roi_uv_bounds_m: Option<(f64, f64, f64, f64)>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum CutVertexKey {
        Node(u32),
        Edge(u32, u32),
    }

    /// Extract an exact `object_id`-scoped FEM P1 (`Tet4`) planar cut support with barycentric
    /// edge interpolation, shared-edge deduplication, and Berg-Lüscher oriented charge.
    pub fn extract_fem_tet4_p1_plane_cut_support(
        input: FemTet4SupportInput<'_>,
    ) -> Result<ExtractedTextureSupport, TextureSupportError> {
        match input.discretization {
            FemCarrierDiscretization::Tet4P1 => {}
            other => {
                return Err(TextureSupportError::UnsupportedDiscretization {
                    reason: format!(
                        "FEM texture planar topology requires Tet4 P1 exact tetrahedron cut; got {other:?}"
                    ),
                });
            }
        }
        if let Some(expected_rev) = input.expected_mesh_revision {
            if expected_rev != input.mesh_revision {
                return Err(TextureSupportError::MeshRevisionMismatch {
                    expected: expected_rev,
                    actual: input.mesh_revision,
                });
            }
        }
        if input.nodes_world_m.len() != input.magnetization.len() {
            return Err(TextureSupportError::GridDimensionMismatch {
                expected: input.nodes_world_m.len(),
                actual: input.magnetization.len(),
            });
        }
        if input.elements.len() != input.element_object_ids.len() {
            return Err(TextureSupportError::GridDimensionMismatch {
                expected: input.elements.len(),
                actual: input.element_object_ids.len(),
            });
        }
        if let Some(remap) = input.local_to_global_node_ids {
            if remap.len() != input.nodes_world_m.len() {
                return Err(TextureSupportError::GridDimensionMismatch {
                    expected: input.nodes_world_m.len(),
                    actual: remap.len(),
                });
            }
        }

        let owned_elements: Vec<[u32; 4]> = input
            .elements
            .iter()
            .zip(input.element_object_ids.iter())
            .filter_map(|(tet, owner)| (*owner == Some(input.target_object_id)).then_some(*tet))
            .collect();
        if owned_elements.is_empty() {
            return Err(TextureSupportError::ObjectNotFound {
                object_id: input.target_object_id.to_string(),
            });
        }

        let normal_axis = input.plane.normal_axis_index();
        let mut n_min = f64::INFINITY;
        let mut n_max = f64::NEG_INFINITY;
        for tet in &owned_elements {
            for &local_node in tet {
                let idx = local_node as usize;
                let node = *input.nodes_world_m.get(idx).ok_or(
                    TextureSupportError::NodeIndexOutOfBounds {
                        node: idx,
                        node_count: input.nodes_world_m.len(),
                    },
                )?;
                n_min = n_min.min(node[normal_axis]);
                n_max = n_max.max(node[normal_axis]);
            }
        }
        let slice_coordinate_m = input
            .slice_coordinate_m
            .unwrap_or_else(|| 0.5 * (n_min + n_max));
        let span = (n_max - n_min).abs().max(1.0e-12);
        let eps = span * 1.0e-12;

        let (u_axis, v_axis, normal) = input.plane.canonical_frame(input.flip_normal);
        let canonical_node_id = |local_node: u32| -> u32 {
            input
                .local_to_global_node_ids
                .and_then(|map| map.get(local_node as usize).copied())
                .unwrap_or(local_node)
        };

        let in_roi = |uv: [f64; 2]| -> bool {
            match input.roi_uv_bounds_m {
                Some((u_min, u_max, v_min, v_max)) => {
                    uv[0] >= u_min && uv[0] <= u_max && uv[1] >= v_min && uv[1] <= v_max
                }
                None => true,
            }
        };

        let tet_edges = [(0usize, 1usize), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)];
        let mut vertex_map: BTreeMap<CutVertexKey, usize> = BTreeMap::new();
        let mut points_uv_m = Vec::new();
        let mut points_world_m = Vec::new();
        let mut samples = Vec::new();
        let mut triangles = Vec::new();
        let mut seen_canonical_triangles: BTreeSet<[usize; 3]> = BTreeSet::new();

        for tet in &owned_elements {
            #[derive(Clone, Copy)]
            struct CutHit {
                key: CutVertexKey,
                world: [f64; 3],
                uv: [f64; 2],
                sample: [f64; 3],
            }

            let mut hits: Vec<CutHit> = Vec::with_capacity(4);
            let mut push_hit = |hit: CutHit| {
                if let Some(existing) = hits.iter_mut().find(|existing| {
                    existing.key == hit.key
                        || ((existing.uv[0] - hit.uv[0]).abs() <= eps
                            && (existing.uv[1] - hit.uv[1]).abs() <= eps)
                }) {
                    if matches!(hit.key, CutVertexKey::Node(_))
                        && matches!(existing.key, CutVertexKey::Edge(_, _))
                    {
                        *existing = hit;
                    }
                    return;
                }
                hits.push(hit);
            };

            for (ea, eb) in tet_edges {
                let la = tet[ea];
                let lb = tet[eb];
                let pa = input.nodes_world_m[la as usize];
                let pb = input.nodes_world_m[lb as usize];
                let ma = input.magnetization[la as usize];
                let mb = input.magnetization[lb as usize];
                let da = pa[normal_axis] - slice_coordinate_m;
                let db = pb[normal_axis] - slice_coordinate_m;
                let ga = canonical_node_id(la);
                let gb = canonical_node_id(lb);

                if da.abs() <= eps && db.abs() <= eps {
                    push_hit(CutHit {
                        key: CutVertexKey::Node(ga),
                        world: pa,
                        uv: [dot3(pa, u_axis), dot3(pa, v_axis)],
                        sample: ma,
                    });
                    push_hit(CutHit {
                        key: CutVertexKey::Node(gb),
                        world: pb,
                        uv: [dot3(pb, u_axis), dot3(pb, v_axis)],
                        sample: mb,
                    });
                } else if da.abs() <= eps {
                    push_hit(CutHit {
                        key: CutVertexKey::Node(ga),
                        world: pa,
                        uv: [dot3(pa, u_axis), dot3(pa, v_axis)],
                        sample: ma,
                    });
                } else if db.abs() <= eps {
                    push_hit(CutHit {
                        key: CutVertexKey::Node(gb),
                        world: pb,
                        uv: [dot3(pb, u_axis), dot3(pb, v_axis)],
                        sample: mb,
                    });
                } else if (da > 0.0) != (db > 0.0) {
                    // Canonicalize edge orientation by global node ID so shared edges across
                    // adjacent tetrahedra evaluate identical floating-point barycentric weights!
                    let ((low_g, low_p, low_m, low_d), (high_g, high_p, high_m, high_d)) =
                        if ga <= gb {
                            ((ga, pa, ma, da), (gb, pb, mb, db))
                        } else {
                            ((gb, pb, mb, db), (ga, pa, ma, da))
                        };
                    let t = (low_d / (low_d - high_d)).clamp(0.0, 1.0);
                    let one_minus_t = 1.0 - t;
                    let world = [
                        one_minus_t * low_p[0] + t * high_p[0],
                        one_minus_t * low_p[1] + t * high_p[1],
                        one_minus_t * low_p[2] + t * high_p[2],
                    ];
                    let sample = [
                        one_minus_t * low_m[0] + t * high_m[0],
                        one_minus_t * low_m[1] + t * high_m[1],
                        one_minus_t * low_m[2] + t * high_m[2],
                    ];
                    push_hit(CutHit {
                        key: CutVertexKey::Edge(low_g, high_g),
                        world,
                        uv: [dot3(world, u_axis), dot3(world, v_axis)],
                        sample,
                    });
                }
            }

            if hits.len() < 3 {
                continue;
            }
            if !hits.iter().all(|hit| in_roi(hit.uv)) {
                continue;
            }

            let center = hits.iter().fold([0.0, 0.0], |acc, h| {
                [acc[0] + h.uv[0], acc[1] + h.uv[1]]
            });
            let center = [center[0] / hits.len() as f64, center[1] / hits.len() as f64];
            hits.sort_by(|a, b| {
                let aa = (a.uv[1] - center[1]).atan2(a.uv[0] - center[0]);
                let bb = (b.uv[1] - center[1]).atan2(b.uv[0] - center[0]);
                aa.total_cmp(&bb)
            });

            let poly_vids: Vec<usize> = hits
                .iter()
                .map(|hit| {
                    *vertex_map.entry(hit.key).or_insert_with(|| {
                        let next = samples.len();
                        points_uv_m.push(hit.uv);
                        points_world_m.push(hit.world);
                        samples.push(hit.sample);
                        next
                    })
                })
                .collect();

            for i in 1..(poly_vids.len() - 1) {
                let tri = orient_triangle_ccw_uv(
                    &points_uv_m,
                    [poly_vids[0], poly_vids[i], poly_vids[i + 1]],
                );
                if triangle_area_uv(&points_uv_m, tri) <= 1.0e-30 {
                    continue;
                }
                let mut canonical = tri;
                canonical.sort_unstable();
                if seen_canonical_triangles.insert(canonical) {
                    triangles.push(tri);
                }
            }
        }

        if triangles.is_empty() {
            return Err(TextureSupportError::EmptySupport {
                object_id: input.target_object_id.to_string(),
            });
        }

        finalize_extracted_support(
            input.target_object_id.to_string(),
            input.plane,
            input.flip_normal,
            u_axis,
            v_axis,
            normal,
            slice_coordinate_m,
            input.mesh_revision,
            points_uv_m,
            points_world_m,
            samples,
            triangles,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finalize_extracted_support(
        object_id: String,
        plane: OrientedSupportPlane,
        flip_normal: bool,
        u_axis: [f64; 3],
        v_axis: [f64; 3],
        normal: [f64; 3],
        slice_coordinate_m: f64,
        mesh_revision: u64,
        points_uv_m: Vec<[f64; 2]>,
        points_world_m: Vec<[f64; 3]>,
        samples: Vec<[f64; 3]>,
        triangles: Vec<[usize; 3]>,
    ) -> Result<ExtractedTextureSupport, TextureSupportError> {
        let mut normalized = Vec::with_capacity(samples.len());
        for (vertex_index, sample) in samples.iter().copied().enumerate() {
            normalized.push(
                normalize_unit(sample)
                    .ok_or(TextureSupportError::InvalidMagnetization { vertex_index })?,
            );
        }

        let topology = inspect_manifold(samples.len(), &triangles);
        if topology.nonmanifold_edge_count > 0 || topology.orientation_mismatch_count > 0 {
            return Err(TextureSupportError::NonManifoldSupport {
                nonmanifold_edges: topology.nonmanifold_edge_count,
                orientation_mismatches: topology.orientation_mismatch_count,
            });
        }

        let mut triangle_areas_m2 = Vec::with_capacity(triangles.len());
        let mut triangle_centroids_uv_m = Vec::with_capacity(triangles.len());
        let mut triangle_charges = Vec::with_capacity(triangles.len());

        let mut q_sum = 0.0_f64;
        let mut q_comp = 0.0_f64;
        let mut mu_sum = 0.0_f64;
        let mut mu_comp = 0.0_f64;
        let mut mv_sum = 0.0_f64;
        let mut mv_comp = 0.0_f64;
        let mut total_area_m2 = 0.0_f64;
        let mut max_edge_angle_rad = 0.0_f64;

        for (triangle_index, &tri) in triangles.iter().enumerate() {
            let a = normalized[tri[0]];
            let b = normalized[tri[1]];
            let c = normalized[tri[2]];
            let edge_angles = [edge_angle(a, b), edge_angle(b, c), edge_angle(c, a)];
            for &ang in &edge_angles {
                if PI - ang <= ANTIPODAL_ANGLE_EPSILON_RAD {
                    return Err(TextureSupportError::ExceptionalSphericalTriangle {
                        triangle_index,
                    });
                }
                max_edge_angle_rad = max_edge_angle_rad.max(ang);
            }
            let numerator = dot3(a, cross3(b, c));
            let denominator = 1.0 + dot3(a, b) + dot3(b, c) + dot3(c, a);
            if numerator.abs() <= SOLID_ANGLE_EXCEPTION_EPSILON
                && denominator.abs() <= SOLID_ANGLE_EXCEPTION_EPSILON
            {
                return Err(TextureSupportError::ExceptionalSphericalTriangle { triangle_index });
            }
            let dq = 2.0 * numerator.atan2(denominator) / (4.0 * PI);
            let area = triangle_area_uv(&points_uv_m, tri);
            let centroid = [
                (points_uv_m[tri[0]][0] + points_uv_m[tri[1]][0] + points_uv_m[tri[2]][0]) / 3.0,
                (points_uv_m[tri[0]][1] + points_uv_m[tri[1]][1] + points_uv_m[tri[2]][1]) / 3.0,
            ];
            triangle_areas_m2.push(area);
            triangle_centroids_uv_m.push(centroid);
            triangle_charges.push(dq);
            total_area_m2 += area;

            neumaier_add(&mut q_sum, &mut q_comp, dq);
            neumaier_add(&mut mu_sum, &mut mu_comp, dq * centroid[0]);
            neumaier_add(&mut mv_sum, &mut mv_comp, dq * centroid[1]);
        }

        let charge = q_sum + q_comp;
        let signed_moment_center_uv_m = (charge.abs() > MIN_MOMENT_CHARGE_DENOMINATOR).then(|| {
            [
                (mu_sum + mu_comp) / charge,
                (mv_sum + mv_comp) / charge,
            ]
        });

        Ok(ExtractedTextureSupport {
            object_id,
            plane,
            flip_normal,
            u_axis,
            v_axis,
            normal,
            slice_coordinate_m,
            mesh_revision,
            points_uv_m,
            points_world_m,
            samples,
            triangles,
            triangle_areas_m2,
            triangle_centroids_uv_m,
            triangle_charges,
            charge,
            signed_moment_center_uv_m,
            total_area_m2,
            max_edge_angle_rad,
            under_resolved: max_edge_angle_rad >= UNDER_RESOLVED_EDGE_ANGLE_RAD,
            topology,
        })
    }

    fn orient_triangle_ccw_uv(points_uv: &[[f64; 2]], mut tri: [usize; 3]) -> [usize; 3] {
        let a = points_uv[tri[0]];
        let b = points_uv[tri[1]];
        let c = points_uv[tri[2]];
        let signed_twice_area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if signed_twice_area < 0.0 {
            tri.swap(1, 2);
        }
        tri
    }

    fn triangle_area_uv(points_uv: &[[f64; 2]], tri: [usize; 3]) -> f64 {
        let a = points_uv[tri[0]];
        let b = points_uv[tri[1]];
        let c = points_uv[tri[2]];
        0.5 * ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs()
    }

    fn inspect_manifold(vertex_count: usize, triangles: &[[usize; 3]]) -> SupportManifoldSummary {
        let mut edges: BTreeMap<(usize, usize), Vec<(usize, usize, usize)>> = BTreeMap::new();
        let mut adj = vec![Vec::<usize>::new(); triangles.len()];
        for (ti, &tri) in triangles.iter().enumerate() {
            if tri.iter().any(|&v| v >= vertex_count) {
                continue;
            }
            for (from, to) in [(tri[0], tri[1]), (tri[1], tri[2]), (tri[2], tri[0])] {
                let key = if from < to { (from, to) } else { (to, from) };
                edges.entry(key).or_default().push((ti, from, to));
            }
        }
        let mut boundary_edges = Vec::new();
        let mut nonmanifold_edge_count = 0;
        let mut orientation_mismatch_count = 0;
        for incidence in edges.values() {
            match incidence.as_slice() {
                [(_, from, to)] => boundary_edges.push((*from, *to)),
                [(t1, f1, to1), (t2, f2, to2)] => {
                    adj[*t1].push(*t2);
                    adj[*t2].push(*t1);
                    if f1 != to2 || to1 != f2 {
                        orientation_mismatch_count += 1;
                    }
                }
                many => {
                    nonmanifold_edge_count += 1;
                    for i in 0..many.len() {
                        for j in (i + 1)..many.len() {
                            adj[many[i].0].push(many[j].0);
                            adj[many[j].0].push(many[i].0);
                        }
                    }
                }
            }
        }

        let mut visited = vec![false; triangles.len()];
        let mut connected_component_count = 0;
        for ti in 0..triangles.len() {
            if visited[ti] {
                continue;
            }
            connected_component_count += 1;
            visited[ti] = true;
            let mut stack = vec![ti];
            while let Some(cur) = stack.pop() {
                for &nxt in &adj[cur] {
                    if !visited[nxt] {
                        visited[nxt] = true;
                        stack.push(nxt);
                    }
                }
            }
        }

        let mut b_adj: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for &(from, to) in &boundary_edges {
            b_adj.entry(from).or_default().push(to);
            b_adj.entry(to).or_default().push(from);
        }
        let mut b_visited = BTreeSet::new();
        let mut boundary_loop_count = 0;
        for &v in b_adj.keys() {
            if !b_visited.insert(v) {
                continue;
            }
            boundary_loop_count += 1;
            let mut stack = vec![v];
            while let Some(cur) = stack.pop() {
                if let Some(nbrs) = b_adj.get(&cur) {
                    for &nbr in nbrs {
                        if b_visited.insert(nbr) {
                            stack.push(nbr);
                        }
                    }
                }
            }
        }

        SupportManifoldSummary {
            connected_component_count,
            boundary_edge_count: boundary_edges.len(),
            boundary_loop_count,
            nonmanifold_edge_count,
            orientation_mismatch_count,
        }
    }

    fn normalize_unit(v: [f64; 3]) -> Option<[f64; 3]> {
        if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
            return None;
        }
        let scale = v[0].abs().max(v[1].abs()).max(v[2].abs());
        if scale <= MIN_UNIT_VECTOR_NORM {
            return None;
        }
        let sx = v[0] / scale;
        let sy = v[1] / scale;
        let sz = v[2] / scale;
        let norm = (sx * sx + sy * sy + sz * sz).sqrt() * scale;
        if !norm.is_finite() || norm <= MIN_UNIT_VECTOR_NORM {
            return None;
        }
        Some([v[0] / norm, v[1] / norm, v[2] / norm])
    }

    fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }

    fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }

    fn edge_angle(a: [f64; 3], b: [f64; 3]) -> f64 {
        let diff = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
        let sum = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
        let dn = (diff[0] * diff[0] + diff[1] * diff[1] + diff[2] * diff[2]).sqrt();
        let sn = (sum[0] * sum[0] + sum[1] * sum[1] + sum[2] * sum[2]).sqrt();
        2.0 * dn.atan2(sn)
    }

    fn neumaier_add(sum: &mut f64, compensation: &mut f64, value: f64) {
        let t = *sum + value;
        if sum.abs() >= value.abs() {
            *compensation += (*sum - t) + value;
        } else {
            *compensation += (value - t) + *sum;
        }
        *sum = t;
    }
}
