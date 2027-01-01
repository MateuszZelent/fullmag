//! Buffered asynchronous artifact streaming for long-running solver outputs.
//!
//! Public `run_problem*` entry points use this pipeline to move large field
//! snapshots off the hot simulation path as early as possible. The channel is
//! bounded, so the solver gets back-pressure instead of unbounded RAM growth if
//! disk I/O falls behind.

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
use crate::artifacts::try_field_unit;
use crate::artifacts::{
    write_field_snapshot_artifact, write_scalar_row_with_schema,
    write_scalars_csv_header_with_schema, FieldArtifactContext, ScalarsCsvSchema,
};
use crate::autosave_storage::{
    AutosaveTargetState, AutosaveTargetWriter, ContinuousIndexEntry, FieldSampleLayout,
    StageManifest, StageManifestIdentity, StageSampleCoordinate,
};
#[cfg(feature = "cuda")]
use crate::fdm::gpu::cuda::native::{
    NativeFdmFieldSnapshot, NativeFieldSnapshotInfo, NativeFieldSnapshotScalarType,
};
#[cfg(feature = "fem-native")]
use crate::native_fem::{NativeFemFieldSnapshot, NativeFemFieldSnapshotInfo};
use crate::schedules::FieldScheduleClock;
use crate::table_autosave::{TableAutosaveConfig, TableStore};
use crate::types::{ExecutionProvenance, FemMeshPayload, FieldSnapshot, RunError, SolverAttemptRecord, StepStats};
use fullmag_engine::{
    AdaptiveAttemptDecision, AdaptiveAttemptReason, AdaptiveAttemptRecord,
    MAX_ADAPTIVE_ATTEMPT_RECORDS,
};

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
use std::collections::HashMap;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    mpsc::{self, SyncSender},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) const DEFAULT_ARTIFACT_PIPELINE_CAPACITY: usize = 4;
#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
const ZARR_FIELD_METADATA_BATCH_SAMPLES: usize = 8;
#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
const ZARR_FIELD_METADATA_FLUSH_INTERVAL: Duration = Duration::from_secs(30);
const ARTIFACT_METADATA_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Encoding of the per-sample field series in `fields/` (one file per sample).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldArtifactStorage {
    Json,
    Zarr,
}

/// Returns the per-sample encoding and whether the series was asked for by name.
///
/// `single` (the default) keeps each requested field only in the primary store
/// (`results.zarr` or `results.h5`). `json` and `zarr` additionally write the
/// per-sample series, which some qualification tools read.
fn configured_field_artifact_storage() -> Result<(FieldArtifactStorage, bool), RunError> {
    match std::env::var("FULLMAG_ARTIFACT_FIELD_STORAGE")
        .ok()
        .as_deref()
        .unwrap_or("single")
    {
        "single" => Ok((FieldArtifactStorage::Json, false)),
        "json" => Ok((FieldArtifactStorage::Json, true)),
        "zarr" => Ok((FieldArtifactStorage::Zarr, true)),
        value => Err(RunError {
            message: format!(
                "unsupported FULLMAG_ARTIFACT_FIELD_STORAGE={value:?}; expected single, json or zarr"
            ),
        }),
    }
}

/// Fields that a later step reads from their per-sample files.
const PER_SAMPLE_TRANSPORT_FIELDS: [&str; 5] = [
    "V_electric",
    "J_charge",
    "spin_potential",
    "spin_current_tensor",
    "torque_stt",
];

/// Requested fields that the primary store holds completely, so a second copy
/// with one file per sample would only repeat the same values.
fn single_store_fields(
    problem: &fullmag_ir::ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> BTreeSet<String> {
    use fullmag_ir::{BackendPlanIR, FdmMechanicalModeIR, FemMechanicalModeIR, OutputIR};
    let sampling = problem.study.sampling();
    let Some(policy) = sampling.stage_autosave.as_ref() else {
        return BTreeSet::new();
    };
    // Finite-k analysis reads the per-sample `m` and `H_drive` series.
    let finite_k = problem
        .problem_meta
        .runtime_metadata
        .get("spin_wave_response")
        .and_then(|request| request.get("analysis"))
        .and_then(serde_json::Value::as_str)
        == Some("finite_k");
    if policy.format == fullmag_ir::AutosaveFormatIR::Txt || finite_k {
        return BTreeSet::new();
    }
    // The next stage loads the final quasistatic displacement from its file.
    let quasistatic = match &plan.backend_plan {
        BackendPlanIR::Fem(fem) => fem
            .mechanics
            .as_ref()
            .is_some_and(|m| m.mode == FemMechanicalModeIR::QuasistaticElasticity),
        BackendPlanIR::Fdm(fdm) => fdm
            .elastodynamics
            .as_ref()
            .is_some_and(|m| m.mode == FdmMechanicalModeIR::Quasistatic),
        _ => false,
    };
    policy
        .fields
        .iter()
        .filter(|field| {
            let same_cadence = field.every_steps.is_some()
                || sampling.outputs.iter().all(|output| match output {
                    OutputIR::Field { name, every_seconds }
                    | OutputIR::FieldResolvedAuto { name, every_seconds, .. } => {
                        name != &field.quantity || Some(*every_seconds) == field.every_seconds
                    }
                    _ => true,
                });
            same_cadence
                && !(quasistatic && field.quantity == "u")
                && !PER_SAMPLE_TRANSPORT_FIELDS.contains(&field.quantity.as_str())
        })
        .map(|field| field.quantity.clone())
        .collect()
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ArtifactPipelineSummary {
    pub solver_trace: Option<Arc<crate::solver_diagnostics::PendingSolverTrace>>,
    pub solver_resume: Option<crate::solver_recovery::ResumeProvenance>,
    pub scalar_rows_written: usize,
    pub field_snapshots_written: usize,
    pub writer_jobs_completed: usize,
    pub artifact_writer_job_wall_time_ns: u64,
    pub scalar_row_writer_wall_time_ns: u64,
    pub field_snapshot_writer_wall_time_ns: u64,
    pub native_field_snapshot_writer_wall_time_ns: u64,
    /// The study table must use the same time origin as the streamed FEM fields.
    pub fem_output_clock: Option<FieldScheduleClock>,
    /// Root of stage-autosave artifacts, including the default same-root case.
    /// Finalization after writer drain uses the exact stage identity below.
    pub autosave_root: Option<PathBuf>,
    /// Exact stage manifests opened by the Zarr stage writer.
    pub stage_autosave_completion_target: Option<StageAutosaveCompletionTarget>,
    /// Exact regular-field `.zattrs` paths opened by this writer. These runs
    /// have a stage ID but no stage index contract.
    pub regular_zarr_completion_targets: Vec<RegularZarrCompletionTarget>,
    /// Binds finalization to the run output and its problem identity.
    pub output_dir: Option<PathBuf>,
    pub producer_identity: Option<ArtifactProducerIdentity>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArtifactProducerIdentity {
    pub problem_name: String,
    pub ir_version: String,
    pub source_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageAutosaveCompletionTarget {
    pub identity: StageManifestIdentity,
    pub stage_manifest_path: PathBuf,
    pub artifact_manifest_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RegularZarrCompletionTarget {
    pub stage_id: String,
    pub attrs_path: PathBuf,
}

pub(crate) fn completion_stage_id_for_problem(problem: &fullmag_ir::ProblemIR) -> String {
    problem
        .problem_meta
        .runtime_metadata
        .get("active_stage_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(&problem.problem_meta.entrypoint_kind)
        .to_string()
}

#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(not(any(feature = "cuda", feature = "fem-native")), allow(dead_code))]
pub(crate) struct ArtifactPipelineDiagnosticsSnapshot {
    pub current_queue_depth: u64,
    pub max_queue_depth: u64,
    pub writer_jobs_completed: u64,
    pub artifact_writer_job_wall_time_ns: u64,
    pub scalar_row_writer_wall_time_ns: u64,
    pub field_snapshot_writer_wall_time_ns: u64,
    pub native_field_snapshot_writer_wall_time_ns: u64,
}

#[derive(Default)]
struct ArtifactPipelineDiagnosticsState {
    activity: Option<crate::StageActivity>,
    current_queue_depth: AtomicU64,
    max_queue_depth: AtomicU64,
    writer_jobs_completed: AtomicU64,
    #[cfg_attr(not(feature = "cuda"), allow(dead_code))]
    writer_activity_seq: AtomicU64,
    artifact_writer_job_wall_time_ns: AtomicU64,
    scalar_row_writer_wall_time_ns: AtomicU64,
    field_snapshot_writer_wall_time_ns: AtomicU64,
    native_field_snapshot_writer_wall_time_ns: AtomicU64,
}

impl ArtifactPipelineDiagnosticsState {
    fn note_writer_activity(&self) {
        self.writer_activity_seq.fetch_add(1, Ordering::Relaxed);
    }

    fn snapshot(&self) -> ArtifactPipelineDiagnosticsSnapshot {
        ArtifactPipelineDiagnosticsSnapshot {
            current_queue_depth: self.current_queue_depth.load(Ordering::Relaxed),
            max_queue_depth: self.max_queue_depth.load(Ordering::Relaxed),
            writer_jobs_completed: self.writer_jobs_completed.load(Ordering::Relaxed),
            artifact_writer_job_wall_time_ns: self
                .artifact_writer_job_wall_time_ns
                .load(Ordering::Relaxed),
            scalar_row_writer_wall_time_ns: self
                .scalar_row_writer_wall_time_ns
                .load(Ordering::Relaxed),
            field_snapshot_writer_wall_time_ns: self
                .field_snapshot_writer_wall_time_ns
                .load(Ordering::Relaxed),
            native_field_snapshot_writer_wall_time_ns: self
                .native_field_snapshot_writer_wall_time_ns
                .load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
#[cfg_attr(not(any(feature = "cuda", feature = "fem-native")), allow(dead_code))]
pub(crate) struct ArtifactEnqueueMetrics {
    pub block_wall_time_ns: u64,
    pub estimated_bytes: u64,
    pub queue_depth_after: usize,
    pub diagnostics: ArtifactPipelineDiagnosticsSnapshot,
}

#[cfg_attr(not(any(feature = "cuda", feature = "fem-native")), allow(dead_code))]
pub(crate) fn apply_artifact_enqueue_metrics(
    stats: &mut StepStats,
    metrics: ArtifactEnqueueMetrics,
) {
    stats.artifact_enqueue_block_wall_time_ns = stats
        .artifact_enqueue_block_wall_time_ns
        .saturating_add(metrics.block_wall_time_ns);
    stats.artifact_enqueue_bytes = stats
        .artifact_enqueue_bytes
        .saturating_add(metrics.estimated_bytes);
    stats.artifact_queue_depth_max = stats
        .artifact_queue_depth_max
        .max(metrics.queue_depth_after as u64)
        .max(metrics.diagnostics.max_queue_depth);
    stats.artifact_queue_depth_current = metrics.diagnostics.current_queue_depth;
    stats.artifact_writer_jobs_completed = metrics.diagnostics.writer_jobs_completed;
    stats.artifact_writer_job_wall_time_ns = metrics.diagnostics.artifact_writer_job_wall_time_ns;
    stats.artifact_scalar_row_writer_wall_time_ns =
        metrics.diagnostics.scalar_row_writer_wall_time_ns;
    stats.artifact_field_snapshot_writer_wall_time_ns =
        metrics.diagnostics.field_snapshot_writer_wall_time_ns;
    stats.artifact_native_field_snapshot_writer_wall_time_ns = metrics
        .diagnostics
        .native_field_snapshot_writer_wall_time_ns;
    stats.wall_time_ns = stats
        .wall_time_ns
        .saturating_add(metrics.block_wall_time_ns);
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CpuAdaptiveAttemptBatch {
    records: [AdaptiveAttemptRecord; MAX_ADAPTIVE_ATTEMPT_RECORDS],
    count: usize,
    target_step: u64,
    time: f64,
    enable_demag: bool,
    estimator_order: u32,
}

impl CpuAdaptiveAttemptBatch {
    pub(crate) fn new(
        attempts: &[AdaptiveAttemptRecord],
        target_step: u64,
        time: f64,
        enable_demag: bool,
        estimator_order: u32,
    ) -> Self {
        let count = attempts.len().min(MAX_ADAPTIVE_ATTEMPT_RECORDS);
        let mut records = [AdaptiveAttemptRecord::default(); MAX_ADAPTIVE_ATTEMPT_RECORDS];
        records[..count].copy_from_slice(&attempts[..count]);
        Self {
            records,
            count,
            target_step,
            time,
            enable_demag,
            estimator_order,
        }
    }

    fn materialize_into(self, target: &mut Vec<SolverAttemptRecord>) {
        target.clear();
        target.reserve(self.count);
        for record in &self.records[..self.count] {
            target.push(SolverAttemptRecord {
                attempt: u64::from(record.attempt),
                adaptive_controller_policy_version: Some(
                    record.controller_policy_version.to_string(),
                ),
                error_norm_type: None,
                active_node_count: None,
                active_measure: None,
                normalization_denominator: None,
                max_scaled_error: None,
                weighted_rms_error: None,
                target_step: self.target_step,
                time: self.time,
                dt_attempt: record.dt_attempt,
                eta: record.normalized_error,
                max_norm_defect: None,
                max_spin_rotation: None,
                decision: adaptive_attempt_decision_name(record.decision).to_string(),
                reason: adaptive_attempt_reason_name(record.reason).to_string(),
                dt_next: record.dt_next,
                demag_solves: if self.enable_demag {
                    record.rhs_evals
                } else {
                    0
                },
                demag_iterations: 0,
                demag_residual: 0.0,
                rhs_evals: record.rhs_evals,
                estimator_order: self.estimator_order as i32,
            });
        }
    }
}

fn adaptive_attempt_decision_name(decision: AdaptiveAttemptDecision) -> &'static str {
    match decision {
        AdaptiveAttemptDecision::Accepted => "accepted",
        AdaptiveAttemptDecision::Retry => "retry",
        AdaptiveAttemptDecision::Failed => "failed",
    }
}

fn adaptive_attempt_reason_name(reason: AdaptiveAttemptReason) -> &'static str {
    match reason {
        AdaptiveAttemptReason::WithinTolerance => "within_tolerance",
        AdaptiveAttemptReason::ErrorAboveTolerance => "error_above_tolerance",
        AdaptiveAttemptReason::DtMinExhausted => "dt_min_exhausted",
        AdaptiveAttemptReason::NonFiniteError => "non_finite_error",
        AdaptiveAttemptReason::RetryLimitExhausted => "retry_limit_exhausted",
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FieldSampleTargets {
    RegularAndStage,
    RegularOnly,
    StageOnly,
}

impl FieldSampleTargets {
    fn includes_regular(self) -> bool { self != Self::StageOnly }
    fn includes_stage(self) -> bool { self != Self::RegularOnly }
}

fn stage_component_major_values(values: &[f64], components: usize) -> std::borrow::Cow<'_, [f64]> {
    if components == 1 || values.len() <= components {
        std::borrow::Cow::Borrowed(values)
    } else {
        std::borrow::Cow::Owned(FieldSnapshot::component_major_values(values, components).collect())
    }
}

/// Native snapshots store every value of one component before the next one.
#[cfg(any(feature = "cuda", feature = "fem-native"))]
fn native_sample_layout(component_count: usize, location: &str) -> FieldSampleLayout {
    FieldSampleLayout {
        component_count,
        component_order: "xyz".into(),
        component_major: true,
        location: location.into(),
        scope: "full".into(),
    }
}

/// `target` relative to `base`, with `..` where it lies outside `base`.
fn relative_location(base: &Path, root: &Path, location: &str) -> String {
    let base: Vec<_> = base.components().collect();
    let root: Vec<_> = root.components().collect();
    let shared = base.iter().zip(&root).take_while(|(a, b)| a == b).count();
    let mut parts = vec!["..".to_string(); base.len() - shared];
    parts.extend(
        root[shared..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    parts.push(location.to_string());
    parts.join("/")
}

enum ArtifactJob {
    #[cfg(feature = "fem-native")]
    BeginScript(PathBuf),
    #[cfg(feature = "fem-native")]
    Checkpoint {
        last: Box<StepStats>,
        acknowledgement: mpsc::Sender<crate::script_recovery::OutputPrefix>,
    },
    FieldScheduleStart { origin_s: f64, clock: FieldScheduleClock },
    TerminalHistory(serde_json::Value),
    ScalarRow(StepStats),
    #[cfg_attr(
        not(any(feature = "fem-native", test)),
        expect(
            dead_code,
            reason = "only native FEM time runs stream the solver trace"
        )
    )]
    SolverStep(StepStats),
    #[cfg_attr(
        not(any(feature = "fem-native", test)),
        expect(dead_code, reason = "native FEM stage autosave records are produced by the fem-native lane")
    )]
    StageAutosaveScalarRow(StepStats),
    FieldSnapshot {
        targets: FieldSampleTargets,
        schedule_time_s: f64,
        snapshot: FieldSnapshot,
        provenance: ExecutionProvenance,
    },
    #[cfg(feature = "cuda")]
    NativeFieldSnapshot {
        schedule_time_s: f64,
        snapshot: NativeFdmFieldSnapshot,
        provenance: ExecutionProvenance,
    },
    #[cfg(feature = "cuda")]
    NativeFieldSnapshotBarrier {
        acknowledgement: mpsc::Sender<Result<(), String>>,
    },
    #[cfg(feature = "fem-native")]
    NativeFemFieldSnapshot {
        targets: FieldSampleTargets,
        snapshot: NativeFemFieldSnapshot,
        provenance: ExecutionProvenance,
    },
    #[cfg(feature = "fem-native")]
    StageAutosaveLastFemField { name: String, step: u64, time: f64, solver_dt: f64 },
    UpdateProvenance {
        provenance: ExecutionProvenance,
        acknowledgement: mpsc::Sender<Result<(), String>>,
    },
    #[cfg(any(feature = "cuda", test))]
    FailedRunProvenance {
        provenance: ExecutionProvenance,
        primary_error: String,
        acknowledgement: mpsc::Sender<Result<(), String>>,
    },
    TerminalCpuAdaptiveAttempts {
        batch: CpuAdaptiveAttemptBatch,
        acknowledgement: mpsc::Sender<Result<(), String>>,
    },
    #[cfg(test)]
    TestWriterBarrier {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    },
    Shutdown,
}

impl ArtifactJob {
    fn estimated_bytes(&self) -> u64 {
        match self {
            ArtifactJob::FieldScheduleStart { .. } => 0,
            ArtifactJob::TerminalHistory(value) => value.to_string().len() as u64,
            ArtifactJob::ScalarRow(_)
            | ArtifactJob::StageAutosaveScalarRow(_)
            | ArtifactJob::SolverStep(_) => std::mem::size_of::<StepStats>() as u64,
            ArtifactJob::FieldSnapshot { snapshot, .. } => snapshot
                .values
                .len()
                .saturating_mul(std::mem::size_of::<f64>())
                as u64,
            #[cfg(feature = "cuda")]
            ArtifactJob::NativeFieldSnapshot { .. } => 0,
            #[cfg(feature = "cuda")]
            ArtifactJob::NativeFieldSnapshotBarrier { .. } => 0,
            #[cfg(feature = "fem-native")]
            ArtifactJob::NativeFemFieldSnapshot { .. } | ArtifactJob::StageAutosaveLastFemField { .. } => 0,
            #[cfg(any(feature = "cuda", test))]
            ArtifactJob::FailedRunProvenance { .. } => 0,
            ArtifactJob::TerminalCpuAdaptiveAttempts { batch, .. } => batch
                .count
                .saturating_mul(std::mem::size_of::<AdaptiveAttemptRecord>())
                as u64,
            ArtifactJob::UpdateProvenance { .. } => 0,
            #[cfg(test)]
            ArtifactJob::TestWriterBarrier { .. } => 0,
            #[cfg(feature = "fem-native")]
            ArtifactJob::BeginScript(_) | ArtifactJob::Checkpoint { .. } => 0,
            ArtifactJob::Shutdown => 0,
        }
    }
}

#[derive(Clone)]
pub(crate) struct ArtifactPipelineSender {
    #[cfg(any(feature = "fem-native", test))]
    pub(crate) stream_solver_steps: bool,
    pub(crate) solver_recovery: Option<crate::solver_recovery::StepRecovery>,
    tx: SyncSender<ArtifactJob>,
    queue_depth: Arc<AtomicUsize>,
    diagnostics: Arc<ArtifactPipelineDiagnosticsState>,
    physics_execution_context: Option<crate::physics_graph_execution::PhysicsGraphExecutionContext>,
    has_physical_time_stage_autosave_table: bool,
    accepted_step_fields: Arc<Vec<(String, u64)>>,
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    accepted_step_table_every: Option<u64>,
    scalars_schema: ScalarsCsvSchema,
    vortex_tracker_params: Option<crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    #[cfg(feature = "fem-native")]
    pub(crate) thermal_spectrum_request: Option<serde_json::Value>,
}

impl ArtifactPipelineSender {
    #[cfg(feature = "fem-native")]
    pub(crate) fn activity(&self) -> Option<crate::StageActivity> {
        self.diagnostics.activity.clone()
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn begin_script(&self, control: &Path) -> Result<(), RunError> {
        if !self.stream_solver_steps {
            return Err(RunError {
                message: "script continuation requires the streamed FEM solver trace".into(),
            });
        }
        self.push(ArtifactJob::BeginScript(control.to_path_buf()))?;
        Ok(())
    }

    #[cfg(any(feature = "fem-native", test))]
    pub(crate) fn send_solver_step(&self, step: StepStats) -> Result<(), RunError> {
        self.push(ArtifactJob::SolverStep(step)).map(|_| ())
    }

    pub(crate) fn requests_vortex_core(&self) -> bool {
        self.scalars_schema.include_vortex_core
    }

    pub(crate) fn vortex_tracker_params(
        &self,
    ) -> Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams> {
        self.vortex_tracker_params.as_ref()
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn has_accepted_step_fields(&self) -> bool {
        !self.accepted_step_fields.is_empty()
    }

    pub(crate) fn has_accepted_step_autosave_schedules(&self) -> bool {
        let has_field_schedule = !self.accepted_step_fields.is_empty();
        #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
        {
            has_field_schedule || self.accepted_step_table_every.is_some()
        }
        #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
        {
            has_field_schedule
        }
    }

    pub(crate) fn has_physical_time_stage_autosave_table(&self) -> bool {
        self.has_physical_time_stage_autosave_table
    }

    fn push(&self, job: ArtifactJob) -> Result<ArtifactEnqueueMetrics, RunError> {
        let estimated_bytes = job.estimated_bytes();
        let queue_depth_after = self.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
        self.diagnostics
            .current_queue_depth
            .store(queue_depth_after as u64, Ordering::Relaxed);
        update_atomic_max(&self.diagnostics.max_queue_depth, queue_depth_after as u64);
        let enqueue_start = std::time::Instant::now();
        self.tx.send(job).map_err(|_| {
            let queue_depth_after_rollback = self
                .queue_depth
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                    Some(depth.saturating_sub(1))
                })
                .map(|previous| previous.saturating_sub(1))
                .unwrap_or(0);
            self.diagnostics
                .current_queue_depth
                .store(queue_depth_after_rollback as u64, Ordering::Relaxed);
            RunError {
                message: "artifact writer thread became unavailable while streaming solver outputs"
                    .to_string(),
            }
        })?;
        let block_wall_time_ns = enqueue_start.elapsed().as_nanos() as u64;
        Ok(ArtifactEnqueueMetrics {
            block_wall_time_ns,
            estimated_bytes,
            queue_depth_after,
            diagnostics: self.diagnostics.snapshot(),
        })
    }

    #[cfg(any(feature = "cuda", test))]
    fn publish_failed_run_provenance(
        &self,
        provenance: ExecutionProvenance,
        primary_error: String,
    ) -> Result<(), RunError> {
        self.publish_failed_run_provenance_with_timeout(
            provenance,
            primary_error,
            Duration::from_secs(10),
        )
    }

    fn publish_terminal_cpu_adaptive_attempts(
        &self,
        batch: CpuAdaptiveAttemptBatch,
    ) -> Result<(), RunError> {
        self.publish_terminal_cpu_adaptive_attempts_with_timeout(batch, Duration::from_secs(10))
    }

    fn publish_terminal_cpu_adaptive_attempts_with_timeout(
        &self,
        batch: CpuAdaptiveAttemptBatch,
        timeout: Duration,
    ) -> Result<(), RunError> {
        let deadline = std::time::Instant::now() + timeout;
        let (acknowledgement, completed) = mpsc::channel();
        let mut job = ArtifactJob::TerminalCpuAdaptiveAttempts {
            batch,
            acknowledgement,
        };
        let queue_depth_after = self.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
        self.diagnostics
            .current_queue_depth
            .store(queue_depth_after as u64, Ordering::Relaxed);
        update_atomic_max(&self.diagnostics.max_queue_depth, queue_depth_after as u64);
        loop {
            match self.tx.try_send(job) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Full(returned)) => {
                    job = returned;
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        self.rollback_queue_depth();
                        return Err(RunError {
                            message: "timed out enqueueing terminal solver attempts".into(),
                        });
                    }
                    thread::park_timeout(remaining.min(Duration::from_millis(1)));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.rollback_queue_depth();
                    return Err(RunError {
                        message:
                            "artifact writer stopped before terminal solver attempts were queued"
                                .into(),
                    });
                }
            }
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match completed.recv_timeout(remaining) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(RunError { message }),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RunError {
                message: "timed out waiting for terminal solver attempts".into(),
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RunError {
                message: "artifact writer stopped before terminal solver attempts were durable"
                    .into(),
            }),
        }
    }

    #[cfg(feature = "cuda")]
    fn drain_prior_native_field_snapshots(&self) -> Result<(), RunError> {
        // Bound inactivity rather than total Zarr drain duration so bursts of
        // queued native snapshots flushing over slow host mounts do not fail
        // while the writer thread is actively making progress.
        self.drain_prior_native_field_snapshots_with_timeout(Duration::from_secs(60))
    }

    #[cfg(feature = "cuda")]
    fn drain_prior_native_field_snapshots_with_timeout(
        &self,
        stall_timeout: Duration,
    ) -> Result<(), RunError> {
        let mut last_activity = self
            .diagnostics
            .writer_activity_seq
            .load(Ordering::Relaxed);
        let mut last_progress = std::time::Instant::now();
        let refresh_progress =
            |last_activity: &mut u64, last_progress: &mut std::time::Instant| {
                let current = self
                    .diagnostics
                    .writer_activity_seq
                    .load(Ordering::Relaxed);
                if current != *last_activity {
                    *last_activity = current;
                    *last_progress = std::time::Instant::now();
                    true
                } else {
                    false
                }
            };
        let (acknowledgement, completed) = mpsc::channel();
        let mut job = ArtifactJob::NativeFieldSnapshotBarrier { acknowledgement };
        let queue_depth_after = self.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
        self.diagnostics
            .current_queue_depth
            .store(queue_depth_after as u64, Ordering::Relaxed);
        update_atomic_max(&self.diagnostics.max_queue_depth, queue_depth_after as u64);

        loop {
            match self.tx.try_send(job) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Full(returned)) => {
                    job = returned;
                    refresh_progress(&mut last_activity, &mut last_progress);
                    let remaining = stall_timeout.saturating_sub(last_progress.elapsed());
                    if remaining.is_zero() {
                        self.rollback_queue_depth();
                        return Err(RunError {
                            message: "timed out enqueueing native field snapshot barrier".into(),
                        });
                    }
                    thread::park_timeout(remaining.min(Duration::from_millis(5)));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.rollback_queue_depth();
                    return Err(RunError {
                        message: "artifact writer stopped before native field snapshot barrier was queued"
                            .into(),
                    });
                }
            }
        }

        last_activity = self
            .diagnostics
            .writer_activity_seq
            .load(Ordering::Relaxed);
        last_progress = std::time::Instant::now();
        loop {
            let remaining = stall_timeout.saturating_sub(last_progress.elapsed());
            if remaining.is_zero() {
                if refresh_progress(&mut last_activity, &mut last_progress) {
                    continue;
                }
                return Err(RunError {
                    message: "timed out waiting for native field snapshots to drain".into(),
                });
            }
            match completed.recv_timeout(remaining) {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(message)) => return Err(RunError { message }),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !refresh_progress(&mut last_activity, &mut last_progress) {
                        return Err(RunError {
                            message: "timed out waiting for native field snapshots to drain".into(),
                        });
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(RunError {
                        message: "artifact writer stopped before native field snapshots drained"
                            .into(),
                    });
                }
            }
        }
    }

    fn update_provenance(&self, provenance: ExecutionProvenance) -> Result<(), RunError> {
        let (acknowledgement, completed) = mpsc::channel();
        // Final metadata follows earlier samples on the writer queue. Stage
        // shutdown already joins the writer, so a separate deadline here could
        // fail the run even when the subsequent drain succeeds.
        self.push(ArtifactJob::UpdateProvenance {
            provenance,
            acknowledgement,
        })
        .map_err(|_| RunError {
            message: "artifact writer stopped before provenance update was queued".into(),
        })?;
        completed
            .recv()
            .map_err(|_| RunError {
                message: "artifact writer stopped before provenance update completed".into(),
            })?
            .map_err(|message| RunError { message })
    }

    #[cfg(any(feature = "cuda", test))]
    fn publish_failed_run_provenance_with_timeout(
        &self,
        provenance: ExecutionProvenance,
        primary_error: String,
        timeout: Duration,
    ) -> Result<(), RunError> {
        let deadline = std::time::Instant::now() + timeout;
        let (acknowledgement, completed) = mpsc::channel();
        let mut job = ArtifactJob::FailedRunProvenance {
            provenance,
            primary_error,
            acknowledgement,
        };
        let queue_depth_after = self.queue_depth.fetch_add(1, Ordering::Relaxed) + 1;
        self.diagnostics
            .current_queue_depth
            .store(queue_depth_after as u64, Ordering::Relaxed);
        update_atomic_max(&self.diagnostics.max_queue_depth, queue_depth_after as u64);

        loop {
            match self.tx.try_send(job) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Full(returned_job)) => {
                    job = returned_job;
                    let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        self.rollback_queue_depth();
                        return Err(RunError {
                            message:
                                "timed out enqueueing durable failed-run provenance publication"
                                    .into(),
                        });
                    }
                    thread::park_timeout(remaining.min(Duration::from_millis(1)));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.rollback_queue_depth();
                    return Err(RunError {
                        message: "artifact writer became unavailable before failed-run provenance could be queued"
                            .into(),
                    });
                }
            }
        }

        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match completed.recv_timeout(remaining) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(message)) => Err(RunError { message }),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(RunError {
                message: "timed out waiting for durable failed-run provenance publication".into(),
            }),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(RunError {
                message: "artifact writer stopped before failed-run provenance was durable".into(),
            }),
        }
    }

    fn rollback_queue_depth(&self) {
        let queue_depth_after_rollback = self
            .queue_depth
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                Some(depth.saturating_sub(1))
            })
            .map(|previous| previous.saturating_sub(1))
            .unwrap_or(0);
        self.diagnostics
            .current_queue_depth
            .store(queue_depth_after_rollback as u64, Ordering::Relaxed);
    }
}

pub(crate) struct ArtifactPipeline {
    tx: Option<SyncSender<ArtifactJob>>,
    handle: Option<JoinHandle<Result<ArtifactPipelineSummary, String>>>,
    queue_depth: Arc<AtomicUsize>,
    diagnostics: Arc<ArtifactPipelineDiagnosticsState>,
    physics_execution_context: Option<crate::physics_graph_execution::PhysicsGraphExecutionContext>,
    has_physical_time_stage_autosave_table: bool,
    accepted_step_fields: Arc<Vec<(String, u64)>>,
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    accepted_step_table_every: Option<u64>,
    scalars_schema: ScalarsCsvSchema,
    vortex_tracker_params: Option<crate::fdm::multilayer::ResolvedVortexTrackerParams>,
    #[cfg(feature = "fem-native")]
    pub(crate) thermal_spectrum_request: Option<serde_json::Value>,
}

impl ArtifactPipeline {
    /// Start the legacy artifact stream used by the unit-test recorder and
    /// older runner call sites.  The production path should prefer
    /// `start_for_problem_with_autosave_root`, but this wrapper preserves the
    /// same writer contract without enabling stage autosave.
    #[cfg(test)]
    pub(crate) fn start(
        output_dir: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
    ) -> Result<Self, RunError> {
        Self::start_with_stage_autosave_roots(
            output_dir.clone(),
            output_dir,
            field_context,
            capacity,
            None,
            None,
        )
    }

    pub(crate) fn start_for_problem_and_plan(
        problem: &fullmag_ir::ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        output_dir: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
    ) -> Result<Self, RunError> {
        Self::start_for_problem_and_plan_with_autosave_root(
            problem,
            plan,
            output_dir.clone(),
            output_dir,
            field_context,
            capacity,
        )
    }

    pub(crate) fn start_for_problem_and_plan_with_autosave_root(
        problem: &fullmag_ir::ProblemIR,
        plan: &fullmag_ir::ExecutionPlanIR,
        output_dir: PathBuf,
        autosave_root: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
    ) -> Result<Self, RunError> {
        let stage_id = completion_stage_id_for_problem(problem);
        let stage_autosave = problem
            .study
            .sampling()
            .stage_autosave
            .clone()
            .map(|policy| {
                let mesh = match &plan.backend_plan {
                    fullmag_ir::BackendPlanIR::Fem(fem)
                        if policy.format == fullmag_ir::AutosaveFormatIR::Zarr
                            && policy.fields.iter().any(|field| field.quantity == "m") =>
                    {
                        Some(Box::new(FemMeshPayload::from(fem)))
                    }
                    _ => None,
                };
                let target_domains = if policy.format == fullmag_ir::AutosaveFormatIR::Zarr
                    && !policy.fields.is_empty()
                {
                    crate::autosave_zarr::ZarrTargetDomainsPayload::from_problem_and_plan(
                        problem,
                        plan,
                        mesh.as_deref(),
                    )
                    .map(Box::new)
                } else {
                    None
                };
                StageAutosavePipelineConfig {
                    stage_id: stage_id.clone(),
                    policy,
                    mesh,
                    target_domains,
                }
            });
        let physics_execution_context =
            crate::physics_graph_execution::PhysicsGraphExecutionContext::from_problem_and_plan(
                problem, plan,
            )?;
        let scalars_schema = ScalarsCsvSchema::from_problem_and_plan(problem, plan);
        let vortex_tracker_params = match &plan.backend_plan {
            fullmag_ir::BackendPlanIR::FdmMultilayer(ml) => Some(
                crate::fdm::multilayer::resolve_vortex_tracker_params(
                    ml,
                    Some(&problem.problem_meta.runtime_metadata),
                ),
            ),
            fullmag_ir::BackendPlanIR::Fdm(_) | fullmag_ir::BackendPlanIR::Fem(_) => {
                let (target_object_id, config) =
                    crate::fdm::multilayer::resolve_vortex_tracker_config(Some(
                        &problem.problem_meta.runtime_metadata,
                    ));
                Some(crate::fdm::multilayer::ResolvedVortexTrackerParams {
                    target_layer_index: 0,
                    target_object_id,
                    config,
                })
            }
            _ => None,
        };
        let (field_storage, per_sample_series) = configured_field_artifact_storage()?;
        let single_store = if per_sample_series {
            BTreeSet::new()
        } else {
            single_store_fields(problem, plan)
        };
        #[allow(unused_mut)]
        let mut pipeline = Self::start_with_full_config(
            output_dir,
            autosave_root,
            field_context,
            capacity,
            stage_autosave,
            Some(physics_execution_context),
            Some(stage_id),
            field_storage,
            scalars_schema,
            vortex_tracker_params,
            single_store,
        )?;
        #[cfg(feature = "fem-native")]
        {
            pipeline.thermal_spectrum_request =
                crate::spin_wave_sampling::requested_thermal_spectrum(problem).cloned();
        }
        Ok(pipeline)
    }

    #[cfg(test)]
    fn start_with_physics_execution_context(
        output_dir: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
        physics_execution_context: crate::physics_graph_execution::PhysicsGraphExecutionContext,
    ) -> Result<Self, RunError> {
        Self::start_with_stage_autosave_roots(
            output_dir.clone(),
            output_dir,
            field_context,
            capacity,
            None,
            Some(physics_execution_context),
        )
    }

    #[cfg(test)]
    fn start_with_stage_autosave_roots(
        output_dir: PathBuf,
        autosave_root: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
        stage_autosave: Option<StageAutosavePipelineConfig>,
        physics_execution_context: Option<
            crate::physics_graph_execution::PhysicsGraphExecutionContext,
        >,
    ) -> Result<Self, RunError> {
        let stage_id = stage_autosave
            .as_ref()
            .map(|config| config.stage_id.clone());
        Self::start_with_stage_autosave_roots_and_identity(
            output_dir,
            autosave_root,
            field_context,
            capacity,
            stage_autosave,
            physics_execution_context,
            stage_id,
        )
    }

    fn start_with_stage_autosave_roots_and_identity(
        output_dir: PathBuf,
        autosave_root: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
        stage_autosave: Option<StageAutosavePipelineConfig>,
        physics_execution_context: Option<
            crate::physics_graph_execution::PhysicsGraphExecutionContext,
        >,
        stage_id: Option<String>,
    ) -> Result<Self, RunError> {
        let (field_storage, _) = configured_field_artifact_storage()?;
        Self::start_with_stage_autosave_roots_and_identity_and_field_storage(
            output_dir,
            autosave_root,
            field_context,
            capacity,
            stage_autosave,
            physics_execution_context,
            stage_id,
            field_storage,
        )
    }

    fn start_with_stage_autosave_roots_and_identity_and_field_storage(
        output_dir: PathBuf,
        autosave_root: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
        stage_autosave: Option<StageAutosavePipelineConfig>,
        physics_execution_context: Option<
            crate::physics_graph_execution::PhysicsGraphExecutionContext,
        >,
        stage_id: Option<String>,
        field_storage: FieldArtifactStorage,
    ) -> Result<Self, RunError> {
        Self::start_with_full_config(
            output_dir,
            autosave_root,
            field_context,
            capacity,
            stage_autosave,
            physics_execution_context,
            stage_id,
            field_storage,
            ScalarsCsvSchema::default(),
            None,
            BTreeSet::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn start_with_full_config(
        output_dir: PathBuf,
        autosave_root: PathBuf,
        field_context: FieldArtifactContext,
        capacity: usize,
        stage_autosave: Option<StageAutosavePipelineConfig>,
        physics_execution_context: Option<
            crate::physics_graph_execution::PhysicsGraphExecutionContext,
        >,
        stage_id: Option<String>,
        field_storage: FieldArtifactStorage,
        scalars_schema: ScalarsCsvSchema,
        vortex_tracker_params: Option<crate::fdm::multilayer::ResolvedVortexTrackerParams>,
        single_store: BTreeSet<String>,
    ) -> Result<Self, RunError> {
        fs::create_dir_all(&output_dir).map_err(|error| RunError {
            message: format!(
                "failed to create artifact output directory '{}': {}",
                output_dir.display(),
                error
            ),
        })?;
        let accepted_step_fields = Arc::new(
            stage_autosave
                .as_ref()
                .map(|config| {
                    config
                        .policy
                        .fields
                        .iter()
                        .filter_map(|field| {
                            field
                                .every_steps
                                .map(|every| (field.quantity.clone(), every))
                        })
                        .collect()
                })
                .unwrap_or_default(),
        );
        #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
        let accepted_step_table_every = stage_autosave
            .as_ref()
            .and_then(|config| config.policy.table.as_ref())
            .and_then(|table| table.accepted_step_cadence());
        let has_physical_time_stage_autosave_table = stage_autosave
            .as_ref()
            .and_then(|config| config.policy.table.as_ref())
            .is_some_and(|table| table.accepted_step_cadence().is_none());
        let queue_depth = Arc::new(AtomicUsize::new(0));
        let writer_queue_depth = Arc::clone(&queue_depth);
        let diagnostics = Arc::new(ArtifactPipelineDiagnosticsState {
            activity: crate::StageActivity::current(),
            ..Default::default()
        });
        let writer_diagnostics = Arc::clone(&diagnostics);
        let (tx, rx) = mpsc::sync_channel::<ArtifactJob>(capacity.max(1));
        let handle = thread::Builder::new()
            .name("fullmag-artifact-writer".into())
            .spawn(move || {
                writer_loop(
                    &output_dir,
                    &autosave_root,
                    field_context,
                    rx,
                    writer_queue_depth,
                    writer_diagnostics,
                    stage_autosave,
                    field_storage,
                    stage_id,
                    scalars_schema,
                    single_store,
                )
            })
            .map_err(|error| RunError {
                message: format!("failed to spawn artifact writer thread: {}", error),
            })?;

        Ok(Self {
            tx: Some(tx),
            handle: Some(handle),
            queue_depth,
            diagnostics,
            physics_execution_context,
            has_physical_time_stage_autosave_table,
            accepted_step_fields,
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            accepted_step_table_every,
            scalars_schema,
            vortex_tracker_params,
            #[cfg(feature = "fem-native")]
            thermal_spectrum_request: None,
        })
    }

    pub(crate) fn sender(&self) -> ArtifactPipelineSender {
        ArtifactPipelineSender {
            solver_recovery: None,
            #[cfg(any(feature = "fem-native", test))]
            stream_solver_steps: false,
            tx: self
                .tx
                .as_ref()
                .expect("artifact pipeline sender requested after finish")
                .clone(),
            queue_depth: Arc::clone(&self.queue_depth),
            diagnostics: Arc::clone(&self.diagnostics),
            physics_execution_context: self.physics_execution_context.clone(),
            has_physical_time_stage_autosave_table: self.has_physical_time_stage_autosave_table,
            accepted_step_fields: Arc::clone(&self.accepted_step_fields),
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            accepted_step_table_every: self.accepted_step_table_every,
            scalars_schema: self.scalars_schema,
            vortex_tracker_params: self.vortex_tracker_params.clone(),
            #[cfg(feature = "fem-native")]
            thermal_spectrum_request: self.thermal_spectrum_request.clone(),
        }
    }

    pub(crate) fn activity(&self) -> Option<crate::StageActivity> {
        self.diagnostics.activity.clone()
    }

    pub(crate) fn finish(&mut self) -> Result<ArtifactPipelineSummary, RunError> {
        let mut shutdown_send_failed = false;
        if let Some(tx) = self.tx.take() {
            if let Some(activity) = &self.diagnostics.activity {
                activity.runner("sending writer shutdown");
            }
            shutdown_send_failed = tx.send(ArtifactJob::Shutdown).is_err();
        }

        let Some(handle) = self.handle.take() else {
            return Ok(ArtifactPipelineSummary::default());
        };
        if let Some(activity) = &self.diagnostics.activity {
            activity.runner("waiting for writer");
        }
        let result = handle
            .join()
            .map_err(|_| RunError {
                message: "artifact writer thread panicked".to_string(),
            })?
            .map_err(|message| RunError { message });
        if let Some(activity) = &self.diagnostics.activity {
            activity.runner("checking writer result");
            activity.writer(if result.is_ok() { "closed" } else { "failed" });
        }
        if shutdown_send_failed {
            return result.map_err(|error| RunError {
                message: format!(
                    "artifact writer channel closed before shutdown signal: {}",
                    error.message
                ),
            });
        }
        result
    }
}

#[derive(Clone)]
struct StageAutosavePipelineConfig {
    stage_id: String,
    policy: fullmag_ir::StageAutosaveIR,
    mesh: Option<Box<FemMeshPayload>>,
    target_domains: Option<Box<crate::autosave_zarr::ZarrTargetDomainsPayload>>,
}

enum StageAutosaveWriter {
    Txt(crate::autosave_txt::TxtAutosaveWriter),
    Zarr(crate::autosave_zarr::ZarrAutosaveWriter),
    #[cfg(feature = "stage-autosave-hdf5")]
    Hdf5(crate::autosave_hdf5::Hdf5AutosaveWriter),
}

impl AutosaveTargetWriter for StageAutosaveWriter {
    fn begin_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        match self {
            Self::Txt(writer) => writer.begin_stage(manifest),
            Self::Zarr(writer) => writer.begin_stage(manifest),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.begin_stage(manifest),
        }
    }
    fn describe_field(&mut self, quantity: &str, layout: &FieldSampleLayout) {
        match self {
            Self::Txt(writer) => writer.describe_field(quantity, layout),
            Self::Zarr(writer) => writer.describe_field(quantity, layout),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.describe_field(quantity, layout),
        }
    }
    fn append_table_row(
        &mut self,
        entry: &ContinuousIndexEntry,
        values: &[f64],
    ) -> Result<(), String> {
        match self {
            Self::Txt(writer) => writer.append_table_row(entry, values),
            Self::Zarr(writer) => writer.append_table_row(entry, values),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.append_table_row(entry, values),
        }
    }
    fn append_field_sample(
        &mut self,
        entry: &ContinuousIndexEntry,
        quantity: &str,
        values: &[f64],
    ) -> Result<(), String> {
        match self {
            Self::Txt(writer) => writer.append_field_sample(entry, quantity, values),
            Self::Zarr(writer) => writer.append_field_sample(entry, quantity, values),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.append_field_sample(entry, quantity, values),
        }
    }
    fn finish_stage(&mut self, manifest: &StageManifest) -> Result<(), String> {
        match self {
            Self::Txt(writer) => writer.finish_stage(manifest),
            Self::Zarr(writer) => writer.finish_stage(manifest),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.finish_stage(manifest),
        }
    }
}

impl StageAutosaveWriter {
    /// Returns whether buffered field samples became visible to readers.
    fn flush_due(&mut self, now: Instant) -> Result<bool, String> {
        match self {
            Self::Zarr(writer) => {
                writer.flush_due(now)?;
                writer.flush_field_metadata_due(now)
            }
            Self::Txt(_) => Ok(false),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.flush_due(now),
        }
    }

    fn flush_field_metadata_pending(&mut self) -> Result<(), String> {
        match self {
            Self::Zarr(writer) => writer.flush_field_metadata_pending(),
            Self::Txt(_) => Ok(()),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.flush_pending(),
        }
    }

    fn flush_final_fields(&mut self) -> Result<(), String> {
        match self {
            Self::Zarr(writer) => writer.flush_final_fields(),
            _ => self.flush_field_metadata_pending(),
        }
    }
}

struct StageAutosaveRuntime {
    // CUDA can schedule fields relative to a nonzero published table origin.
    field_clock: FieldScheduleClock,
    table_clock: FieldScheduleClock,
    state: AutosaveTargetState,
    writer: StageAutosaveWriter,
    table: Option<TableStore>,
    fields: std::collections::BTreeMap<String, FieldCadenceState>,
    relaxation_clock: bool,
    last_stats: Option<StepStats>,
    completion_target: Option<StageAutosaveCompletionTarget>,
    /// Folder of the active stage below the autosave root (the file for HDF5).
    fields_location: String,
    #[cfg(feature = "fem-native")]
    frame_index: Option<crate::script_recovery::FrameWriter>,
}

struct FieldCadenceState {
    every_seconds: Option<f64>,
    every_steps: Option<u64>,
    next_time_s: f64,
    last_step: Option<u64>,
    only_copy: bool,
}

impl StageAutosaveRuntime {
    fn update_provenance(&mut self, provenance: &serde_json::Value) -> Result<(), String> {
        self.state.update_active_provenance(provenance.clone())?;
        self.writer.update_provenance(provenance)
    }

    fn new(
        output_dir: &Path,
        config: StageAutosavePipelineConfig,
        fdm_texture_layout: Option<serde_json::Value>,
    ) -> Result<Self, String> {
        let policy = config.policy;
        let writer = match policy.format {
            fullmag_ir::AutosaveFormatIR::Txt => {
                StageAutosaveWriter::Txt(crate::autosave_txt::TxtAutosaveWriter::new(output_dir))
            }
            fullmag_ir::AutosaveFormatIR::Zarr => {
                StageAutosaveWriter::Zarr(
                    crate::autosave_zarr::ZarrAutosaveWriter::new(output_dir)
                        .with_fem_mesh(config.mesh)
                        .with_fdm_texture_layout(fdm_texture_layout)
                        .with_target_domains(config.target_domains),
                )
            }
            fullmag_ir::AutosaveFormatIR::Hdf5 => {
                #[cfg(feature = "stage-autosave-hdf5")]
                {
                    StageAutosaveWriter::Hdf5(crate::autosave_hdf5::Hdf5AutosaveWriter::new(
                        output_dir,
                    ))
                }
                #[cfg(not(feature = "stage-autosave-hdf5"))]
                {
                    return Err("HDF5 stage autosave requested, but capability 'stage_autosave_hdf5' is unavailable".into());
                }
            }
        };
        let table = policy
            .table
            .as_ref()
            .map(TableAutosaveConfig::from_ir)
            .transpose()?
            .map(TableStore::new);
        let table_quantities = table
            .as_ref()
            .map(TableStore::column_ids)
            .unwrap_or_default();
        let relaxation_clock = policy
            .fields
            .iter()
            .any(|field| field.every_steps.is_some())
            || policy
                .table
                .as_ref()
                .is_some_and(|table| table.every_steps.is_some());
        let fields = policy
            .fields
            .iter()
            .map(|field| {
                (
                    field.quantity.clone(),
                    FieldCadenceState {
                        every_seconds: field.every_seconds,
                        every_steps: field.every_steps,
                        next_time_s: 0.0,
                        last_step: None,
                        only_copy: false,
                    },
                )
            })
            .collect();
        let mut runtime = Self {
            state: AutosaveTargetState::resume(output_dir, &policy.target)?,
            writer,
            table,
            fields,
            field_clock: FieldScheduleClock::Solver,
            table_clock: FieldScheduleClock::Solver,
            relaxation_clock,
            last_stats: None,
            completion_target: None,
            fields_location: String::new(),
            #[cfg(feature = "fem-native")]
            frame_index: None,
        };
        let (completion_target, fields_location) = {
            let manifest = runtime.state.begin_stage(
                &mut runtime.writer,
                config.stage_id,
                policy.layout,
                policy.format,
                table_quantities,
                policy
                    .fields
                    .iter()
                    .map(|field| field.quantity.clone())
                    .collect(),
            )?;
            let location = if policy.format == fullmag_ir::AutosaveFormatIR::Hdf5 {
                format!("{}.h5", manifest.target)
            } else {
                format!(
                    "{}.zarr/stages/stage_{:04}_{}/fields",
                    manifest.target, manifest.stage_index, manifest.stage_id
                )
            };
            (runtime.writer.completion_target(output_dir, manifest), location)
        };
        runtime.completion_target = completion_target;
        runtime.fields_location = fields_location;
        Ok(runtime)
    }

    fn append_scalar(&mut self, stats: &StepStats) -> Result<(), String> {
        self.last_stats = Some(stats.clone());
        let Some(table) = self.table.as_mut() else {
            return Ok(());
        };
        if !table.append_if_due_on_clock(stats, self.table_clock)? {
            return Ok(());
        }
        let values = table
            .last_row()
            .expect("due append created a row")
            .values
            .clone();
        let coordinate = coordinate(self.relaxation_clock, stats);
        self.state
            .append_table_row(&mut self.writer, coordinate, &values)?;
        Ok(())
    }

    fn append_host_field(
        &mut self, snapshot: &FieldSnapshot, schedule_time_s: f64, field_storage: FieldArtifactStorage,
    ) -> Result<bool, String> {
        if !self.fields.contains_key(&snapshot.name) { return Ok(false); }
        // Replay uses a host snapshot for the same component-major Zarr field
        // that native FEM writes directly in a live script.
        #[cfg(feature = "fem-native")]
        let field_storage = if self.frame_index.is_some() {
            FieldArtifactStorage::Zarr
        } else {
            field_storage
        };
        let layout = FieldSampleLayout {
            component_count: usize::from(snapshot.component_count),
            component_order: snapshot.component_order.clone(),
            component_major: field_storage == FieldArtifactStorage::Zarr,
            location: snapshot.location.clone(),
            scope: snapshot.scope.clone(),
        };
        let values = if layout.component_major {
            stage_component_major_values(&snapshot.values, layout.component_count)
        } else {
            std::borrow::Cow::Borrowed(snapshot.values.as_slice())
        };
        self.writer.describe_field(&snapshot.name, &layout);
        self.append_field_values(&snapshot.name, snapshot.step, snapshot.time, snapshot.solver_dt, schedule_time_s, &values)
    }

    #[cfg(feature = "fem-native")]
    fn append_native_fem_field(&mut self, snapshot: &mut NativeFemFieldSnapshot) -> Result<bool, String> {
        if !self.fields.contains_key(&snapshot.name) { return Ok(false); }
        let (name, step, time, dt) = (snapshot.name.clone(), snapshot.step, snapshot.time, snapshot.solver_dt);
        let (values, info) = snapshot.flat_values().map_err(|error| error.message)?;
        self.writer.describe_field(&name, &native_sample_layout(info.component_count, "node"));
        self.append_field_values(&name, step, time, dt, time, &stage_component_major_values(values, info.component_count))
    }

    fn flush_due(&mut self, now: Instant) -> Result<bool, String> {
        self.writer.flush_due(now)
    }

    fn flush_field_metadata_pending(&mut self) -> Result<(), String> {
        self.writer.flush_field_metadata_pending()
    }

    fn flush_final_fields(&mut self) -> Result<(), String> {
        self.writer.flush_final_fields()
    }

    /// The stage holds the only copy of this field, so it keeps every sample the
    /// solver sends. The solver already applies the requested cadence and adds
    /// the final state, which usually lies off that cadence.
    fn keep_every_sample(&mut self, name: &str) {
        if let Some(cadence) = self.fields.get_mut(name) {
            cadence.only_copy = true;
        }
    }

    /// Returns whether the sample was due and is now part of the stage.
    fn append_field_values(
        &mut self,
        name: &str,
        step: u64,
        time: f64,
        solver_dt: f64,
        schedule_time_s: f64,
        values: &[f64],
    ) -> Result<bool, String> {
        let Some(cadence) = self.fields.get_mut(name) else {
            return Ok(false);
        };
        if cadence.last_step == Some(step) {
            return Ok(false);
        }
        let due = if cadence.only_copy || cadence.every_steps.is_some() {
            true
        } else if let Some(every_seconds) = cadence.every_seconds {
            self.field_clock.advance_autosave_if_due(
                &mut cadence.next_time_s,
                every_seconds,
                schedule_time_s,
            )
        } else {
            false
        };
        if !due {
            return Ok(false);
        }
        cadence.last_step = Some(step);
        self.state.append_field_sample(
            &mut self.writer,
            coordinate(
                self.relaxation_clock,
                &StepStats {
                    step,
                    time,
                    dt: solver_dt,
                    ..StepStats::default()
                },
            ),
            name,
            values,
        )?;
        #[cfg(feature = "fem-native")]
        if let Some(index) = self.frame_index.as_mut() {
            index.append(step, time, solver_dt, values)?;
        }
        Ok(true)
    }

    fn finish(mut self) -> Result<(), String> {
        if let (Some(table), Some(stats)) = (self.table.as_mut(), self.last_stats.as_ref()) {
            if table.append_final_if_needed(stats)? {
                let row = table.last_row().expect("final append created a row");
                self.state.append_table_row(
                    &mut self.writer,
                    coordinate(self.relaxation_clock, stats),
                    &row.values,
                )?;
            }
        }
        self.state.finish_stage(&mut self.writer).map(|_| ())
    }
}

fn coordinate(relaxation_clock: bool, stats: &StepStats) -> StageSampleCoordinate {
    if relaxation_clock {
        StageSampleCoordinate::AcceptedStep {
            accepted_step: stats.step,
        }
    } else {
        StageSampleCoordinate::PhysicalTime { time_s: stats.time }
    }
}

impl Drop for ArtifactPipeline {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(ArtifactJob::Shutdown);
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(crate) struct ArtifactRecorder {
    field_snapshots: Vec<FieldSnapshot>,
    field_snapshot_count: usize,
    #[cfg(feature = "fem-native")]
    last_field_samples: std::collections::BTreeMap<String, Option<(u64, f64)>>,
    /// The pending accepted step for a streamed FEM run, or the full trace
    /// for other consumers. Scalar and field cadence are independent.
    solver_steps: Vec<StepStats>,
    cpu_adaptive_attempts: Vec<CpuAdaptiveAttemptBatch>,
    terminal_history_enabled: bool,
    pipeline: Option<ArtifactPipelineSender>,
    provenance: ExecutionProvenance,
    physics_execution_context: Option<crate::physics_graph_execution::PhysicsGraphExecutionContext>,
    accepted_step_fields: Arc<Vec<(String, u64)>>,
    accepted_step_field_last_sample: std::collections::BTreeMap<String, u64>,
    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    accepted_step_table_every: Option<u64>,
}

impl ArtifactRecorder {
    #[cfg(feature = "fem-native")]
    pub(crate) fn checkpoint_outputs(
        &self,
    ) -> Result<crate::script_recovery::OutputPrefix, RunError> {
        let writer = self.solver_trace_sender().ok_or_else(|| RunError {
            message: "missing FEM solver writer".into(),
        })?;
        let last = self.solver_steps.last().ok_or_else(|| RunError {
            message: "missing accepted step at the script checkpoint".into(),
        })?;
        let (acknowledgement, rx) = mpsc::channel();
        writer.push(ArtifactJob::Checkpoint {
            last: Box::new(last.clone()),
            acknowledgement,
        })?;
        rx.recv().map_err(|_| RunError {
            message: "the FEM output writer failed before the checkpoint".into(),
        })
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn solver_recovery(&self) -> Option<crate::solver_recovery::StepRecovery> {
        self.pipeline.as_ref()?.solver_recovery.clone()
    }

    pub(crate) fn requests_vortex_core(&self) -> bool {
        self.pipeline
            .as_ref()
            .is_some_and(|pipeline| pipeline.scalars_schema.include_vortex_core)
    }

    pub(crate) fn vortex_tracker_params(
        &self,
    ) -> Option<&crate::fdm::multilayer::ResolvedVortexTrackerParams> {
        self.pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.vortex_tracker_params.as_ref())
    }

    pub(crate) fn in_memory(provenance: ExecutionProvenance) -> Self {
        Self {
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            #[cfg(feature = "fem-native")]
            last_field_samples: Default::default(),
            solver_steps: Vec::new(),
            cpu_adaptive_attempts: Vec::new(),
            terminal_history_enabled: false,
            pipeline: None,
            provenance,
            physics_execution_context: None,
            accepted_step_fields: Arc::new(Vec::new()),
            accepted_step_field_last_sample: std::collections::BTreeMap::new(),
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            accepted_step_table_every: None,
        }
    }

    pub(crate) fn streaming(
        provenance: ExecutionProvenance,
        pipeline: ArtifactPipelineSender,
    ) -> Self {
        let accepted_step_fields = Arc::clone(&pipeline.accepted_step_fields);
        #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
        let accepted_step_table_every = pipeline.accepted_step_table_every;
        let physics_execution_context = pipeline.physics_execution_context.clone();
        Self {
            field_snapshots: Vec::new(),
            field_snapshot_count: 0,
            #[cfg(feature = "fem-native")]
            last_field_samples: Default::default(),
            solver_steps: Vec::new(),
            cpu_adaptive_attempts: Vec::new(),
            terminal_history_enabled: false,
            pipeline: Some(pipeline),
            provenance,
            physics_execution_context,
            accepted_step_fields,
            accepted_step_field_last_sample: std::collections::BTreeMap::new(),
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            accepted_step_table_every,
        }
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn separates_fem_llg_field_schedules(&self, plan: &fullmag_ir::FemPlanIR) -> bool {
        !self.accepted_step_fields.is_empty() && crate::fem::relax::llg_overdamped::uses_pure_damping(plan)
    }

    pub(crate) fn due_accepted_step_fields(
        &mut self,
        accepted_step: u64,
        final_sample: bool,
    ) -> Vec<String> {
        let due = self
            .accepted_step_fields
            .iter()
            .filter(|(name, every)| {
                (final_sample || accepted_step % *every == 0)
                    && self.accepted_step_field_last_sample.get(name) != Some(&accepted_step)
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        for name in &due {
            self.accepted_step_field_last_sample
                .insert(name.clone(), accepted_step);
        }
        due
    }

    pub(crate) fn has_accepted_step_table(&self) -> bool {
        #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
        {
            self.accepted_step_table_every.is_some()
        }
        #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
        {
            false
        }
    }

    #[cfg_attr(
        not(any(feature = "cuda", feature = "fem-gpu", test)),
        expect(dead_code, reason = "CUDA and FEM GPU accepted-step autosave paths use table cadence")
    )]
    pub(crate) fn accepted_step_table_due(&self, accepted_step: u64) -> bool {
        #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
        {
            self.accepted_step_table_every
                .is_some_and(|every| every > 0 && accepted_step % every == 0)
        }
        #[cfg(not(any(feature = "cuda", feature = "fem-gpu")))]
        {
            let _ = accepted_step;
            false
        }
    }

    pub(crate) fn begin_terminal_history(&mut self, outputs: &[fullmag_ir::OutputIR]) -> Result<(), RunError> {
        let pipeline = self.pipeline.as_ref().ok_or_else(|| RunError {
            message: "terminal history requires the existing streaming writer".into(),
        })?;
        if self.terminal_history_enabled { return Err(RunError { message: "terminal history already enabled".into() }); }
        let header = serde_json::json!({"kind": "header", "schema_version": "fullmag.runner.output_inventory.v1", "outputs": outputs});
        if header.to_string().len() > 128 * 1024 { return Err(RunError { message: "terminal output configuration exceeds metadata budget".into() }); }
        pipeline.push(ArtifactJob::TerminalHistory(header))?;
        self.terminal_history_enabled = true;
        Ok(())
    }

    pub(crate) fn record_history_schedule_causes(&self, step: u64, time: f64,
        collection: &str, schedules: &[crate::schedules::OutputSchedule]) -> Result<(), RunError> {
        if !self.terminal_history_enabled { return Ok(()); }
        let pipeline = self.pipeline.as_ref().expect("terminal history requires a writer");
        for (index, schedule) in schedules.iter().enumerate()
            .filter(|(_, schedule)| crate::schedules::is_due(time, schedule.next_time)) {
            pipeline.push(ArtifactJob::TerminalHistory(serde_json::json!({
                "kind": "cause", "step": step, "time_s": time, "collection": collection,
                "schedule_index": index, "name": schedule.name, "cause": "scheduled",
            })))?;
        }
        Ok(())
    }

    pub(crate) fn record_history_field_cause(&self, step: u64, time: f64, schedule_index: usize, name: &str)
        -> Result<(), RunError> {
        if !self.terminal_history_enabled { return Ok(()); }
        self.pipeline.as_ref().expect("terminal history requires a writer").push(ArtifactJob::TerminalHistory(
            serde_json::json!({"kind": "cause", "step": step, "time_s": time, "collection": "field",
                "schedule_index": schedule_index, "name": name, "cause": "scheduled"})))?;
        Ok(())
    }

    pub(crate) fn record_history_final_cause(&self, step: u64, time: f64) -> Result<(), RunError> {
        if !self.terminal_history_enabled { return Ok(()); }
        self.pipeline.as_ref().expect("terminal history requires a writer").push(
            ArtifactJob::TerminalHistory(serde_json::json!({"kind": "cause", "step": step,
                "time_s": time, "collection": "all", "schedule_index": null, "name": null, "cause": "final"})))?;
        Ok(())
    }

    pub(crate) fn record_scalar(
        &mut self,
        stats: &StepStats,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            return pipeline.push(ArtifactJob::ScalarRow(stats.clone()));
        }
        Ok(ArtifactEnqueueMetrics::default())
    }

    /// Enqueue a scalar sample for the StageAutosave table without writing legacy traces.
    #[cfg_attr(
        not(any(feature = "fem-native", test)),
        expect(dead_code, reason = "native FEM stage autosave publishes this scalar row")
    )]
    pub(crate) fn record_stage_autosave_scalar(
        &mut self,
        stats: &StepStats,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            return pipeline.push(ArtifactJob::StageAutosaveScalarRow(stats.clone()));
        }
        Ok(ArtifactEnqueueMetrics::default())
    }

    #[cfg(any(feature = "fem-native", test))]
    pub(crate) fn solver_trace_sender(&self) -> Option<&ArtifactPipelineSender> {
        self.pipeline
            .as_ref()
            .filter(|writer| writer.stream_solver_steps)
    }

    /// Keep the last accepted step mutable until finalization records its costs.
    /// The CLI also needs the first row and the first positive timing samples.
    #[cfg(any(feature = "fem-native", test))]
    pub(crate) fn record_fem_step(
        &mut self,
        stats: StepStats,
        output: &mut Vec<StepStats>,
    ) -> Result<(), RunError> {
        if let Some(writer) = self
            .pipeline
            .as_ref()
            .filter(|writer| writer.stream_solver_steps)
        {
            if let Some(previous) = self.solver_steps.pop() {
                writer.send_solver_step(previous)?;
            }
            if let Some((last, earlier)) = output.split_last() {
                let first_create = last.backend_create_wall_time_ns > 0
                    && earlier
                        .iter()
                        .all(|row| row.backend_create_wall_time_ns == 0);
                let first_demag = last.demag_solver_apply_wall_time_ns > 0
                    && earlier
                        .iter()
                        .all(|row| row.demag_solver_apply_wall_time_ns == 0);
                if !earlier.is_empty() && !first_create && !first_demag {
                    output.pop();
                }
            }
        }
        self.record_solver_step(&stats);
        output.push(stats);
        Ok(())
    }

    /// Retain one accepted solver step for the LLG diagnostics artifacts.
    ///
    /// This is deliberately separate from [`record_scalar`]: output cadence
    /// may be sparse (or absent), while accepted-step telemetry must preserve
    /// every controller decision and its attempt records.
    pub(crate) fn record_solver_step(&mut self, stats: &StepStats) {
        self.observe_physics_execution();
        self.solver_steps.push(stats.clone());
    }

    pub(crate) fn record_cpu_adaptive_attempts(&mut self, batch: CpuAdaptiveAttemptBatch) {
        self.cpu_adaptive_attempts.push(batch);
    }

    pub(crate) fn publish_terminal_cpu_adaptive_attempts(
        &mut self,
        batch: CpuAdaptiveAttemptBatch,
    ) -> Result<(), RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            pipeline.publish_terminal_cpu_adaptive_attempts(batch)?;
        }
        Ok(())
    }

    pub(crate) fn observe_physics_execution(&mut self) {
        if let Some(context) = self.physics_execution_context.as_ref() {
            context.observe_workflow(&mut self.provenance);
        }
    }

    pub(crate) fn observe_energy_evaluation(&mut self) {
        if let Some(context) = self.physics_execution_context.as_ref() {
            context.observe_energy_evaluation(&mut self.provenance);
        }
    }

    pub(crate) fn take_solver_steps(&mut self) -> Vec<StepStats> {
        let mut batches = std::mem::take(&mut self.cpu_adaptive_attempts)
            .into_iter()
            .peekable();
        for step in &mut self.solver_steps {
            if batches
                .peek()
                .is_some_and(|batch| batch.target_step == step.step)
            {
                batches
                    .next()
                    .expect("peeked adaptive attempt batch")
                    .materialize_into(&mut step.solver_attempts);
            }
        }
        assert!(
            batches.next().is_none(),
            "CPU adaptive attempt batch has no matching accepted solver step"
        );
        std::mem::take(&mut self.solver_steps)
    }

    /// Replaces runtime provenance after a run has measured counters that are
    /// unavailable before the first step. Existing queued field snapshots keep
    /// their immutable capture-time provenance.
    #[cfg(any(feature = "cuda", feature = "fem-gpu", test))]
    pub(crate) fn update_provenance(&mut self, provenance: ExecutionProvenance) {
        self.provenance = provenance;
    }

    pub(crate) fn provenance_snapshot(&self) -> ExecutionProvenance {
        self.provenance.clone()
    }

    pub(crate) fn replace_provenance_synchronously(
        &mut self,
        provenance: ExecutionProvenance,
    ) -> Result<(), RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            pipeline.update_provenance(provenance.clone())?;
        }
        self.provenance = provenance;
        Ok(())
    }

    #[cfg(any(feature = "cuda", test))]
    pub(crate) fn publish_failed_run_provenance(
        &mut self,
        primary: &RunError,
    ) -> Result<(), RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            pipeline
                .publish_failed_run_provenance(self.provenance.clone(), primary.message.clone())?;
        }
        Ok(())
    }

    #[cfg(any(feature = "cuda", feature = "fem-native"))]
    pub(crate) fn is_streaming(&self) -> bool {
        self.pipeline.is_some()
    }

    /// Queue the same first deadline that the producer sets before emitting any fields.
    pub(crate) fn start_field_schedule(
        &self,
        origin_s: f64,
        clock: FieldScheduleClock,
    ) -> Result<(), RunError> {
        if let Some(pipeline) = self.pipeline.as_ref() {
            pipeline.push(ArtifactJob::FieldScheduleStart { origin_s, clock })?;
        }
        Ok(())
    }

    /// Only the native FEM finalizer needs to deduplicate scheduled terminal fields.
    #[cfg(feature = "fem-native")]
    pub(crate) fn track_fem_field_samples<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        self.last_field_samples = names.into_iter()
            .map(|name| (name.to_owned(), None))
            .collect();
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn last_field_sample(&self, name: &str) -> Option<(u64, f64)> {
        self.last_field_samples.get(name).copied().flatten()
    }

    pub(crate) fn record_field_snapshot(
        &mut self,
        snapshot: FieldSnapshot,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        self.record_field_snapshot_at_schedule_time(snapshot.time, snapshot)
    }

    /// The producer may use a stage-local output clock and publish an absolute timestamp.
    pub(crate) fn record_field_snapshot_at_schedule_time(
        &mut self,
        schedule_time_s: f64,
        snapshot: FieldSnapshot,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        self.record_field_sample_at(
            schedule_time_s,
            snapshot,
            FieldSampleTargets::RegularAndStage,
        )
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn record_field_sample(
        &mut self,
        snapshot: FieldSnapshot,
        targets: FieldSampleTargets,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        self.record_field_sample_at(snapshot.time, snapshot, targets)
    }

    fn record_field_sample_at(
        &mut self,
        schedule_time_s: f64,
        snapshot: FieldSnapshot,
        targets: FieldSampleTargets,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        #[cfg(feature = "fem-native")]
        let stamp = self.last_field_samples
            .get_mut(snapshot.name.as_str())
            .map(|slot| (slot, (snapshot.step, snapshot.time)));
        let mut metrics = ArtifactEnqueueMetrics::default();
        if let Some(pipeline) = self.pipeline.as_ref() {
            metrics = pipeline.push(ArtifactJob::FieldSnapshot {
                targets,
                schedule_time_s,
                snapshot,
                provenance: self.provenance.clone(),
            })?;
        } else if targets.includes_regular() {
            self.field_snapshots.push(snapshot);
        } else {
            return Err(RunError { message: "field autosave requires the streaming artifact pipeline".into() });
        }
        if targets.includes_regular() {
            #[cfg(feature = "fem-native")]
            if let Some((slot, point)) = stamp {
                *slot = Some(point);
            }
            self.field_snapshot_count += 1;
        }
        Ok(metrics)
    }

    #[cfg(feature = "cuda")]
    pub(crate) fn drain_prior_native_field_snapshots(&self) -> Result<(), RunError> {
        let pipeline = self.pipeline.as_ref().ok_or_else(|| RunError {
            message: "native field snapshot barrier requires the streaming artifact pipeline"
                .to_string(),
        })?;
        pipeline.drain_prior_native_field_snapshots()
    }

    #[cfg(feature = "cuda")]
    pub(crate) fn record_native_field_snapshot(
        &mut self,
        schedule_time_s: f64,
        snapshot: NativeFdmFieldSnapshot,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        let Some(pipeline) = self.pipeline.as_ref() else {
            return Err(RunError {
                message: "native CUDA field snapshots require the streaming artifact pipeline"
                    .to_string(),
            });
        };
        let metrics = pipeline.push(ArtifactJob::NativeFieldSnapshot {
            schedule_time_s,
            snapshot,
            provenance: self.provenance.clone(),
        })?;
        self.field_snapshot_count += 1;
        Ok(metrics)
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn autosave_last_regular_fem_field(&self, name: &str, stats: &StepStats) -> Result<(), RunError> {
        let pipeline = self.pipeline.as_ref().ok_or_else(|| RunError {
            message: "field autosave requires the streaming artifact pipeline".into(),
        })?;
        pipeline.push(ArtifactJob::StageAutosaveLastFemField {
            name: name.to_owned(), step: stats.step, time: stats.time, solver_dt: stats.dt,
        })?;
        Ok(())
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn record_native_fem_field_snapshot(
        &mut self,
        snapshot: NativeFemFieldSnapshot,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        self.record_native_fem_field_sample(snapshot, FieldSampleTargets::RegularAndStage)
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn record_native_fem_field_sample(
        &mut self,
        snapshot: NativeFemFieldSnapshot,
        targets: FieldSampleTargets,
    ) -> Result<ArtifactEnqueueMetrics, RunError> {
        let Some(pipeline) = self.pipeline.as_ref() else {
            return Err(RunError {
                message: "native FEM field snapshots require the streaming artifact pipeline"
                    .to_string(),
            });
        };
        let stamp = self.last_field_samples
            .get_mut(snapshot.name.as_str())
            .map(|slot| (slot, (snapshot.step, snapshot.time)));
        let metrics = pipeline.push(ArtifactJob::NativeFemFieldSnapshot {
            targets,
            snapshot,
            provenance: self.provenance.clone(),
        })?;
        if targets.includes_regular() {
            if let Some((slot, point)) = stamp {
                *slot = Some(point);
            }
            self.field_snapshot_count += 1;
        }
        Ok(metrics)
    }

    pub(crate) fn finish(self) -> (Vec<FieldSnapshot>, usize, ExecutionProvenance) {
        (
            self.field_snapshots,
            self.field_snapshot_count,
            self.provenance,
        )
    }
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NativeSnapshotScalarType {
    #[allow(dead_code)]
    F32,
    F64,
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
#[derive(Debug, Clone, Copy)]
struct NativeVectorSnapshotInfo {
    cell_count: usize,
    component_count: usize,
    scalar_bytes: usize,
    scalar_type: NativeSnapshotScalarType,
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
impl NativeVectorSnapshotInfo {
    fn decode_f64(&self, bytes: &[u8]) -> Result<Vec<f64>, String> {
        if self.scalar_bytes == 0 || bytes.len() % self.scalar_bytes != 0 {
            return Err("native field snapshot payload has invalid byte length".into());
        }
        match self.scalar_type {
            NativeSnapshotScalarType::F64 => bytes
                .chunks_exact(8)
                .map(|chunk| {
                    <[u8; 8]>::try_from(chunk)
                        .map(f64::from_le_bytes)
                        .map_err(|_| "invalid f64 snapshot chunk".to_string())
                })
                .collect(),
            NativeSnapshotScalarType::F32 => bytes
                .chunks_exact(4)
                .map(|chunk| {
                    <[u8; 4]>::try_from(chunk)
                        .map(|bytes| f32::from_le_bytes(bytes) as f64)
                        .map_err(|_| "invalid f32 snapshot chunk".to_string())
                })
                .collect(),
        }
    }
}

#[cfg(feature = "cuda")]
impl From<NativeFieldSnapshotInfo> for NativeVectorSnapshotInfo {
    fn from(info: NativeFieldSnapshotInfo) -> Self {
        Self {
            cell_count: info.cell_count,
            component_count: info.component_count,
            scalar_bytes: info.scalar_bytes,
            scalar_type: match info.scalar_type {
                NativeFieldSnapshotScalarType::F32 => NativeSnapshotScalarType::F32,
                NativeFieldSnapshotScalarType::F64 => NativeSnapshotScalarType::F64,
            },
        }
    }
}

#[cfg(feature = "fem-native")]
impl From<NativeFemFieldSnapshotInfo> for NativeVectorSnapshotInfo {
    fn from(info: NativeFemFieldSnapshotInfo) -> Self {
        Self {
            cell_count: info.node_count,
            component_count: info.component_count,
            scalar_bytes: info.scalar_bytes,
            scalar_type: NativeSnapshotScalarType::F64,
        }
    }
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
struct ZarrFieldSeriesWriter {
    root_dir: PathBuf,
    zarray_path: PathBuf,
    info: NativeVectorSnapshotInfo,
    component_order: String,
    location: String,
    scope: String,
    sample_count: usize,
    published_sample_count: usize,
    samples_writer: BufWriter<File>,
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
impl ZarrFieldSeriesWriter {
    fn get_or_open<'a>(
        writers: &'a mut HashMap<String, Self>,
        fields_dir: &Path,
        context: &FieldArtifactContext,
        provenance: &ExecutionProvenance,
        observable: &str,
        info: NativeVectorSnapshotInfo,
        component_order: impl Into<String>,
        location: impl Into<String>,
        scope: impl Into<String>,
    ) -> Result<&'a mut Self, String> {
        use std::collections::hash_map::Entry;
        // Opening initializes the on-disk index, so it is only safe for a new series.
        let entry = match writers.entry(observable.to_owned()) {
            Entry::Occupied(entry) => return Ok(entry.into_mut()),
            Entry::Vacant(entry) => entry,
        };

        let component_order = component_order.into();
        let location = location.into();
        let scope = scope.into();
        let root_dir = fields_dir.join(format!("{observable}.zarr"));
        fs::create_dir_all(&root_dir).map_err(|error| {
            format!(
                "failed to create Zarr field store '{}': {}",
                root_dir.display(),
                error
            )
        })?;

        let zattrs_path = root_dir.join(".zattrs");
        let component_order_json = if info.component_count == 1 {
            serde_json::json!(["scalar"])
        } else if component_order == "xyz" {
            serde_json::json!(["x", "y", "z"])
        } else if component_order == "xx,yy,zz,yz,xz,xy" {
            serde_json::json!(["xx", "yy", "zz", "yz", "xz", "xy"])
        } else if component_order == "xx,xy,xz,yx,yy,yz,zx,zy,zz" {
            serde_json::json!(["xx", "xy", "xz", "yx", "yy", "yz", "zx", "zy", "zz"])
        } else {
            serde_json::Value::String(component_order.clone())
        };
        let provenance_json = crate::artifacts::artifact_provenance_json(context, provenance);
        let unit = try_field_unit(observable).map_err(|error| error.message)?;
        let mut attrs = serde_json::json!({
            "observable": observable,
            "unit": unit,
            "axes": ["sample", "component", "cell"],
            "component_count": info.component_count,
            "component_order": component_order_json,
            "storage_layout": "soa_component_major",
            "location": location,
            "scope": scope,
            "sample_index_file": "samples.csv",
            "layout": context.layout.clone(),
            "provenance": provenance_json,
        });
        let prov_ref = attrs.get("provenance").cloned();
        crate::autosave_zarr::enrich_mechanical_zarr_attrs(&mut attrs, observable, prov_ref.as_ref());
        fs::write(
            &zattrs_path,
            serde_json::to_vec_pretty(&attrs)
                .map_err(|error| format!("failed to serialize Zarr attrs: {}", error))?,
        )
        .map_err(|error| {
            format!(
                "failed to write Zarr attrs '{}': {}",
                zattrs_path.display(),
                error
            )
        })?;

        let samples_path = root_dir.join("samples.csv");
        let mut samples_writer = BufWriter::new(File::create(&samples_path).map_err(|error| {
            format!(
                "failed to create Zarr sample index '{}': {}",
                samples_path.display(),
                error
            )
        })?);
        writeln!(
            samples_writer,
            "sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count"
        )
        .map_err(|error| {
            format!(
                "failed to initialize Zarr sample index '{}': {}",
                samples_path.display(),
                error
            )
        })?;

        let writer = Self {
            zarray_path: root_dir.join(".zarray"),
            root_dir,
            info,
            component_order,
            location,
            scope,
            sample_count: 0,
            published_sample_count: 0,
            samples_writer,
        };
        writer.write_zarray_metadata(0)?;
        Ok(entry.insert(writer))
    }

    fn update_provenance(
        &self,
        context: &FieldArtifactContext,
        provenance: &ExecutionProvenance,
    ) -> Result<(), String> {
        let path = self.root_dir.join(".zattrs");
        let mut attrs: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).map_err(|error| {
                format!("failed to read Zarr attrs '{}': {error}", path.display())
            })?)
            .map_err(|error| {
                format!("failed to decode Zarr attrs '{}': {error}", path.display())
            })?;
        let prov_json = crate::artifacts::artifact_provenance_json(context, provenance);
        attrs["provenance"] = prov_json.clone();
        if let Some(obs) = attrs
            .get("observable")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
        {
            crate::autosave_zarr::enrich_mechanical_zarr_attrs(&mut attrs, &obs, Some(&prov_json));
        }
        crate::autosave_zarr::write_json_atomic(&path, &attrs)
            .map_err(|error| format!("failed to update Zarr attrs '{}': {error}", path.display()))
    }

    #[cfg(feature = "cuda")]
    fn append_fdm_snapshot(&mut self, snapshot: &mut NativeFdmFieldSnapshot) -> Result<(), String> {
        let info = snapshot
            .info()
            .map_err(|error| format!("failed to query CUDA snapshot info: {}", error.message))?;
        let name = snapshot.name.clone();
        self.append_payload(
            name.as_str(),
            snapshot.step,
            snapshot.time,
            snapshot.solver_dt,
            info.into(),
            |writer| {
                snapshot
                    .write_payload(writer)
                    .map(|_| ())
                    .map_err(|error| error.message)
            },
        )
    }

    #[cfg(feature = "fem-native")]
    fn append_fem_snapshot(&mut self, snapshot: &mut NativeFemFieldSnapshot) -> Result<(), String> {
        let info = snapshot.info().map_err(|error| {
            format!(
                "failed to query native FEM snapshot info: {}",
                error.message
            )
        })?;
        let name = snapshot.name.clone();
        self.append_payload(
            name.as_str(),
            snapshot.step,
            snapshot.time,
            snapshot.solver_dt,
            info.into(),
            |writer| {
                snapshot
                    .write_payload(writer)
                    .map(|_| ())
                    .map_err(|error| error.message)
            },
        )
    }

    fn append_field_snapshot(&mut self, snapshot: &FieldSnapshot) -> Result<(), String> {
        let component_count = usize::from(snapshot.component_count);
        let cell_count = snapshot.sample_count();
        let info = NativeVectorSnapshotInfo {
            cell_count,
            component_count,
            scalar_bytes: std::mem::size_of::<f64>(),
            scalar_type: NativeSnapshotScalarType::F64,
        };
        if snapshot.component_order != self.component_order
            || snapshot.location != self.location
            || snapshot.scope != self.scope
        {
            return Err(format!(
                "inconsistent Zarr snapshot metadata for '{}'",
                snapshot.name
            ));
        }
        self.append_payload(
            &snapshot.name,
            snapshot.step,
            snapshot.time,
            snapshot.solver_dt,
            info,
            |writer| {
                for value in FieldSnapshot::component_major_values(&snapshot.values, component_count) {
                    writer.write_all(&value.to_le_bytes()).map_err(|error| error.to_string())?;
                }
                Ok(())
            },
        )
    }

    fn append_payload<F>(
        &mut self,
        snapshot_name: &str,
        step: u64,
        time: f64,
        solver_dt: f64,
        info: NativeVectorSnapshotInfo,
        write_payload: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&mut BufWriter<File>) -> Result<(), String>,
    {
        if info.cell_count != self.info.cell_count
            || info.component_count != self.info.component_count
            || info.scalar_bytes != self.info.scalar_bytes
            || info.scalar_type != self.info.scalar_type
        {
            return Err(format!(
                "inconsistent Zarr snapshot payload for '{}'",
                snapshot_name
            ));
        }

        let chunk_key = format!("{}.0.0", self.sample_count);
        let chunk_path = self.root_dir.join(&chunk_key);
        let mut chunk_file = BufWriter::new(File::create(&chunk_path).map_err(|error| {
            format!(
                "failed to create Zarr chunk '{}': {}",
                chunk_path.display(),
                error
            )
        })?);
        write_payload(&mut chunk_file)?;
        chunk_file.flush().map_err(|error| {
            format!(
                "failed to flush Zarr chunk '{}': {}",
                chunk_path.display(),
                error
            )
        })?;

        writeln!(
            self.samples_writer,
            "{},{},{:.15e},{:.15e},{},{},{},{}",
            self.sample_count,
            step,
            time,
            solver_dt,
            chunk_key,
            zarr_dtype(self.info.scalar_type),
            self.info.scalar_bytes,
            self.info.cell_count
        )
        .map_err(|error| {
            format!(
                "failed to append Zarr sample index '{}': {}",
                self.root_dir.join("samples.csv").display(),
                error
            )
        })?;

        self.sample_count += 1;
        Ok(())
    }

    fn last_chunk_path(&self) -> Result<PathBuf, String> {
        let sample_index = self
            .sample_count
            .checked_sub(1)
            .ok_or_else(|| "native Zarr writer has no completed sample".to_string())?;
        Ok(self.root_dir.join(format!("{sample_index}.0.0")))
    }

    fn last_chunk_values_f64(&self) -> Result<Vec<f64>, String> {
        let path = self.last_chunk_path()?;
        let bytes = fs::read(&path).map_err(|error| {
            format!("failed to read field chunk '{}': {error}", path.display())
        })?;
        self.info.decode_f64(&bytes)
    }

    fn has_pending_metadata(&self) -> bool {
        self.sample_count != self.published_sample_count
    }

    fn flush_metadata(&mut self) -> Result<bool, String> {
        if !self.has_pending_metadata() {
            return Ok(false);
        }
        self.samples_writer.flush().map_err(|error| {
            format!(
                "failed to flush Zarr sample index for '{}': {error}",
                self.root_dir.display()
            )
        })?;
        self.write_zarray_metadata(self.sample_count)?;
        self.published_sample_count = self.sample_count;
        Ok(true)
    }

    fn write_zarray_metadata(&self, sample_count: usize) -> Result<(), String> {
        crate::autosave_zarr::write_json_atomic(
            &self.zarray_path,
            &serde_json::json!({
                "zarr_format": 2,
                "shape": [sample_count, self.info.component_count, self.info.cell_count],
                "chunks": [1, self.info.component_count, self.info.cell_count],
                "dtype": zarr_dtype(self.info.scalar_type),
                "compressor": serde_json::Value::Null,
                "fill_value": 0.0,
                "order": "C",
                "filters": serde_json::Value::Null,
                "dimension_separator": ".",
            }),
        )
        .map_err(|error| {
            format!(
                "failed to atomically replace Zarr metadata '{}': {}",
                self.zarray_path.display(),
                error
            )
        })
    }
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
#[derive(Default)]
struct ZarrFieldMetadataBatch {
    pending_samples: usize,
    last_flush: Option<Instant>,
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
impl ZarrFieldMetadataBatch {
    fn record_sample(&mut self) {
        self.pending_samples = self.pending_samples.saturating_add(1);
    }

    fn flush_if_due(
        &mut self,
        writers: &mut HashMap<String, ZarrFieldSeriesWriter>,
        frames_index: &mut crate::frames_index::FramesIndexWriter,
        now: Instant,
        force: bool,
    ) -> Result<bool, String> {
        if self.pending_samples == 0 {
            return Ok(false);
        }
        let age_due = self
            .last_flush
            .is_some_and(|last_flush| now.duration_since(last_flush) >= ZARR_FIELD_METADATA_FLUSH_INTERVAL);
        if !force
            && self.last_flush.is_some()
            && self.pending_samples < ZARR_FIELD_METADATA_BATCH_SAMPLES
            && !age_due
        {
            return Ok(false);
        }

        for writer in writers.values_mut() {
            writer.flush_metadata()?;
        }
        // The frame index is published only after every referenced Zarr shape
        // and samples.csv row is visible.
        frames_index.flush()?;
        self.pending_samples = 0;
        self.last_flush = Some(now);
        Ok(true)
    }
}

#[cfg(any(test, feature = "cuda", feature = "fem-native"))]
fn zarr_dtype(scalar_type: NativeSnapshotScalarType) -> &'static str {
    match scalar_type {
        NativeSnapshotScalarType::F32 => "<f4",
        NativeSnapshotScalarType::F64 => "<f8",
    }
}

fn write_terminal_history_line(writer: &mut BufWriter<File>, value: &serde_json::Value) -> Result<(), String> {
    serde_json::to_writer(&mut *writer, value).map_err(|error| error.to_string())?;
    writer.write_all(b"\n").map_err(|error| error.to_string())
}

/// Index one sample of the primary store. The index is published after the store.
fn record_stored_frame(
    frames_index: &mut crate::frames_index::FramesIndexWriter,
    store_fields: &Option<String>,
    name: &str,
    step: u64,
    time: f64,
) -> Result<(), String> {
    let location = store_fields.as_deref().unwrap_or_default();
    let path = if location.ends_with(".h5") {
        location.to_string()
    } else {
        format!("{location}/{name}")
    };
    frames_index.record_buffered(name, step, time, path, None)
}

#[allow(clippy::too_many_arguments)]
fn writer_loop(
    output_dir: &Path,
    autosave_root: &Path,
    field_context: FieldArtifactContext,
    rx: mpsc::Receiver<ArtifactJob>,
    queue_depth: Arc<AtomicUsize>,
    diagnostics: Arc<ArtifactPipelineDiagnosticsState>,
    stage_autosave_config: Option<StageAutosavePipelineConfig>,
    field_storage: FieldArtifactStorage,
    regular_zarr_stage_id: Option<String>,
    scalars_schema: ScalarsCsvSchema,
    single_store: BTreeSet<String>,
) -> Result<ArtifactPipelineSummary, String> {
    let report = |phase: &'static str| {
        if let Some(activity) = &diagnostics.activity {
            activity.writer(phase);
        }
    };
    report("starting");
    if crate::artifacts::is_non_zero_mpi_rank() {
        // Under multi-rank MPI, only rank 0 owns the shared output directory.
        // Non-zero ranks drain the channel without creating or clobbering disk files,
        // acknowledging synchronous provenance/barrier jobs so callers never observe
        // a spurious disconnected-channel error.
        while let Ok(job) = rx.recv() {
            let _ = queue_depth.try_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                Some(depth.saturating_sub(1))
            });
            match job {
                ArtifactJob::UpdateProvenance {
                    acknowledgement, ..
                }
                | ArtifactJob::TerminalCpuAdaptiveAttempts {
                    acknowledgement, ..
                } => {
                    let _ = acknowledgement.send(Ok(()));
                }
                #[cfg(feature = "cuda")]
                ArtifactJob::NativeFieldSnapshotBarrier { acknowledgement } => {
                    let _ = acknowledgement.send(Ok(()));
                }
                #[cfg(any(feature = "cuda", test))]
                ArtifactJob::FailedRunProvenance {
                    acknowledgement, ..
                } => {
                    let _ = acknowledgement.send(Ok(()));
                }
                ArtifactJob::Shutdown => break,
                _ => {}
            }
        }
        return Ok(ArtifactPipelineSummary {
            output_dir: Some(output_dir.to_path_buf()),
            ..ArtifactPipelineSummary::default()
        });
    }
    fs::create_dir_all(output_dir)
        .map_err(|error| format!("failed to prepare output directory: {}", error))?;

    let scalars_path = output_dir.join("scalars.csv");
    let fields_dir = output_dir.join("fields");
    // Describes the per-sample series, so it exists only next to one.
    let mut storage_descriptor_written = false;
    let mut describe_field_storage = move |storage: &str| -> Result<(), String> {
        if !std::mem::replace(&mut storage_descriptor_written, true) {
            let document = serde_json::json!({
                "schema_version": "fullmag_field_storage.v1",
                "storage": storage,
                "authoritative": true,
            });
            fs::write(
                output_dir.join("field-storage.v1.json"),
                serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?,
            )
            .map_err(|error| format!("failed to write field storage metadata: {error}"))?;
        }
        Ok(())
    };
    let descriptor_name = match field_storage {
        FieldArtifactStorage::Json => "json_snapshot_files",
        FieldArtifactStorage::Zarr => "zarr_v2_uncompressed",
    };
    let mut summary = ArtifactPipelineSummary {
        autosave_root: stage_autosave_config
            .as_ref()
            .map(|_| autosave_root.to_path_buf()),
        output_dir: Some(output_dir.to_path_buf()),
        producer_identity: Some(ArtifactProducerIdentity {
            problem_name: field_context.problem_name.clone(),
            ir_version: field_context.ir_version.clone(),
            source_hash: field_context.source_hash.clone(),
        }),
        ..ArtifactPipelineSummary::default()
    };
    let mut scalar_writer: Option<BufWriter<File>> = None;
    let mut frames_index = crate::frames_index::FramesIndexWriter::new(
        output_dir,
        stage_autosave_config
            .as_ref()
            .map(|config| config.stage_id.clone()),
    );
    let mut stage_autosave = stage_autosave_config
        .map(|config| {
            let layout = crate::artifacts::compact_fdm_texture_layout(&field_context.layout);
            StageAutosaveRuntime::new(autosave_root, config, layout)
        })
        .transpose()?;
    let store_fields = stage_autosave.as_ref().map(|runtime| {
        relative_location(output_dir, autosave_root, &runtime.fields_location)
    });
    summary.stage_autosave_completion_target = stage_autosave
        .as_ref()
        .and_then(|runtime| runtime.completion_target.clone());
    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
    let mut zarr_writers: HashMap<String, ZarrFieldSeriesWriter> = HashMap::new();
    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
    // Native CUDA/FEM snapshots always write Zarr, including when host
    // snapshots use JSON. The pending batch alone controls publication.
    let mut zarr_field_metadata = ZarrFieldMetadataBatch::default();

    let mut solver_writer = None;
    #[cfg(feature = "fem-native")]
    let mut script_initial = None;
    let mut terminal_history: Option<BufWriter<File>> = None;
    let mut history_ordinals = std::collections::BTreeMap::<String, u64>::new();
    let mut scalar_byte_offset = {
        let mut header = Vec::new();
        write_scalars_csv_header_with_schema(&mut header, scalars_schema)
            .map_err(|error| error.to_string())?;
        header.len() as u64
    };
    report("receiving samples");
    loop {
        let job = match rx.recv_timeout(ARTIFACT_METADATA_POLL_INTERVAL) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let now = Instant::now();
                if let Some(runtime) = stage_autosave.as_mut() {
                    if runtime.flush_due(now)? {
                        frames_index.flush()?;
                    }
                }
                #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
                zarr_field_metadata.flush_if_due(
                    &mut zarr_writers,
                    &mut frames_index,
                    now,
                    false,
                )?;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        queue_depth
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |depth| {
                Some(depth.saturating_sub(1))
            })
            .ok();
        diagnostics.current_queue_depth.store(
            queue_depth.load(Ordering::Relaxed) as u64,
            Ordering::Relaxed,
        );
        diagnostics.note_writer_activity();
        // The output inventory names the file of every sample, so it needs the series.
        let in_single_store =
            |name: &str| terminal_history.is_none() && single_store.contains(name);
        match job {
            #[cfg(feature = "fem-native")]
            ArtifactJob::StageAutosaveLastFemField { name, .. } if in_single_store(&name) => {
                // The regular sample at this stamp already went to the stage.
            }
            ArtifactJob::FieldSnapshot { schedule_time_s, snapshot, .. }
                if in_single_store(&snapshot.name) =>
            {
                let start = Instant::now();
                let runtime = stage_autosave.as_mut().ok_or("field autosave received without an active stage")?;
                runtime.keep_every_sample(&snapshot.name);
                if runtime.append_host_field(&snapshot, schedule_time_s, field_storage)? {
                    record_stored_frame(&mut frames_index, &store_fields, &snapshot.name, snapshot.step, snapshot.time)?;
                    summary.field_snapshots_written += 1;
                }
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::FieldSnapshot, start.elapsed());
            }
            #[cfg(feature = "cuda")]
            ArtifactJob::NativeFieldSnapshot { schedule_time_s, mut snapshot, .. }
                if in_single_store(&snapshot.name) =>
            {
                let start = Instant::now();
                let runtime = stage_autosave.as_mut().ok_or("CUDA field autosave received without an active stage")?;
                runtime.keep_every_sample(&snapshot.name);
                let mut payload = Vec::new();
                let info = NativeVectorSnapshotInfo::from(
                    snapshot.write_payload(&mut payload).map_err(|error| error.message)?,
                );
                runtime.writer.describe_field(&snapshot.name, &native_sample_layout(info.component_count, "sample"));
                let values = info.decode_f64(&payload)?;
                if runtime.append_field_values(&snapshot.name, snapshot.step, snapshot.time, snapshot.solver_dt, schedule_time_s, &values)? {
                    record_stored_frame(&mut frames_index, &store_fields, &snapshot.name, snapshot.step, snapshot.time)?;
                    summary.field_snapshots_written += 1;
                }
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::NativeFieldSnapshot, start.elapsed());
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::NativeFemFieldSnapshot { mut snapshot, .. } if in_single_store(&snapshot.name) => {
                let start = Instant::now();
                let runtime = stage_autosave.as_mut().ok_or("FEM field autosave received without an active stage")?;
                runtime.keep_every_sample(&snapshot.name);
                if runtime.append_native_fem_field(&mut snapshot)? {
                    record_stored_frame(&mut frames_index, &store_fields, &snapshot.name, snapshot.step, snapshot.time)?;
                    summary.field_snapshots_written += 1;
                }
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::NativeFieldSnapshot, start.elapsed());
            }
            ArtifactJob::FieldScheduleStart { origin_s, clock } => {
                if matches!(clock, FieldScheduleClock::Fem { .. }) {
                    summary.fem_output_clock = Some(clock);
                }
                if let Some(runtime) = stage_autosave.as_mut() {
                    runtime.field_clock = clock.at_origin(origin_s);
                    runtime.table_clock = clock;
                    for cadence in runtime.fields.values_mut() {
                        cadence.next_time_s = cadence
                            .every_seconds
                            .map_or(origin_s, |period| clock.first_deadline(origin_s, period));
                    }
                }
            }
            ArtifactJob::TerminalHistory(mut value) => {
                if value.get("kind").and_then(serde_json::Value::as_str) == Some("cause") {
                    let ordinal = match value.get("collection").and_then(serde_json::Value::as_str) {
                        Some("scalar") => Some(history_ordinals.get("scalar-row").copied().unwrap_or(0)),
                        Some("field") => value.get("name").and_then(serde_json::Value::as_str)
                            .map(|name| history_ordinals.get(&format!("field:{name}")).copied().unwrap_or(0)),
                        _ => None,
                    };
                    value["sample_ordinal"] = serde_json::json!(ordinal);
                }
                if value.get("kind").and_then(serde_json::Value::as_str) == Some("header") {
                    if terminal_history.is_some() || summary.scalar_rows_written != 0 || summary.field_snapshots_written != 0 {
                        return Err("terminal history must begin once before output samples".into());
                    }
                    terminal_history = Some(BufWriter::new(std::fs::OpenOptions::new().write(true).create_new(true)
                        .open(output_dir.join("terminal-output-inventory.v1.jsonl")).map_err(|error| error.to_string())?));
                }
                let writer = terminal_history.as_mut().ok_or("terminal history event has no header")?;
                write_terminal_history_line(writer, &value)?;
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::BeginScript(control) => {
                if let Some(runtime) = stage_autosave
                    .as_mut()
                    .filter(|runtime| !runtime.fields.is_empty())
                {
                    if runtime.fields.len() != 1 || !single_store.contains("m") {
                        return Err(
                            "script continuation requires a single Zarr magnetization series"
                                .into(),
                        );
                    }
                    runtime.frame_index = Some(crate::script_recovery::FrameWriter::new(
                        &control,
                        &autosave_root.join(&runtime.fields_location).join("m"),
                    )?);
                }
                solver_writer = Some(
                    crate::solver_diagnostics::SolverTraceWriter::for_script(output_dir, &control)
                        .map_err(|e| format!("cannot start script solver trace: {e}"))?,
                );
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::Checkpoint {
                last,
                acknowledgement,
            } => {
                let trace = solver_writer
                    .as_mut()
                    .ok_or("missing script writer")?
                    .checkpoint()
                    .map_err(|e| format!("cannot commit the script solver trace: {e}"))?;
                let frames = if let Some(runtime) = stage_autosave.as_mut() {
                    runtime.flush_field_metadata_pending()?;
                    runtime
                        .frame_index
                        .as_mut()
                        .map(|index| index.checkpoint())
                        .transpose()?
                } else {
                    None
                };
                acknowledgement
                    .send(crate::script_recovery::OutputPrefix {
                        trace,
                        frames,
                        initial: script_initial.clone(),
                        last,
                    })
                    .map_err(|_| "the solver stopped before the checkpoint")?;
            }
            ArtifactJob::SolverStep(stats) => {
                let start = Instant::now();
                if solver_writer.is_none() {
                    solver_writer = Some(
                        crate::solver_diagnostics::SolverTraceWriter::new(output_dir)
                            .map_err(|error| format!("cannot stage solver trace: {error}"))?,
                    );
                }
                solver_writer
                    .as_mut()
                    .expect("opened solver trace")
                    .append(&stats)
                    .map_err(|error| format!("cannot write solver step {}: {error}", stats.step))?;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::SolverStep,
                    start.elapsed(),
                );
            }
            ArtifactJob::ScalarRow(stats) => {
                let job_start = std::time::Instant::now();
                if scalar_writer.is_none() {
                    let file = File::create(&scalars_path).map_err(|error| {
                        format!(
                            "failed to create scalar trace '{}': {}",
                            scalars_path.display(),
                            error
                        )
                    })?;
                    let mut writer = BufWriter::new(file);
                    write_scalars_csv_header_with_schema(&mut writer, scalars_schema).map_err(
                        |error| {
                            format!(
                                "failed to write scalar trace header '{}': {}",
                                scalars_path.display(),
                                error
                            )
                        },
                    )?;
                    scalar_writer = Some(writer);
                }
                let scalar_row = if terminal_history.is_some() {
                    let mut row = Vec::with_capacity(512);
                    write_scalar_row_with_schema(&mut row, &stats, scalars_schema)
                        .map_err(|error| error.to_string())?;
                    row
                } else { Vec::new() };
                let writer = scalar_writer.as_mut().expect("scalar writer initialized before row write");
                (if terminal_history.is_some() { writer.write_all(&scalar_row) }
                    else { write_scalar_row_with_schema(writer, &stats, scalars_schema) })
                .map_err(|error| {
                    format!(
                        "failed to append scalar trace row to '{}': {}",
                        scalars_path.display(),
                        error
                    )
                })?;
                if let Some(writer) = terminal_history.as_mut() {
                    let stream = "scalar-row".to_string();
                    let ordinal = history_ordinals.entry(stream.clone()).or_default();
                    write_terminal_history_line(writer, &serde_json::json!({
                        "kind": "sample", "stream_id": stream, "ordinal": *ordinal,
                        "collection": "scalar", "quantity_id": null,
                        "step": stats.step, "time_s": stats.time, "solver_dt_s": stats.dt,
                        "relative_path": "scalars.csv", "byte_offset": scalar_byte_offset,
                        "writer_byte_count": scalar_row.len(), "payload_codec_id": "fullmag.runner.scalar_csv_row", "payload_codec_version": "v1",
                    }))?;
                    *ordinal = ordinal.checked_add(1).ok_or("terminal scalar ordinal overflow")?;
                }
                scalar_byte_offset = scalar_byte_offset.checked_add(scalar_row.len() as u64).ok_or("scalar byte offset overflow")?;
                if let Some(runtime) = stage_autosave.as_mut() {
                    runtime.append_scalar(&stats)?;
                }
                summary.scalar_rows_written += 1;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::ScalarRow,
                    job_start.elapsed(),
                );
            }
            ArtifactJob::StageAutosaveScalarRow(stats) => {
                #[cfg(feature = "fem-native")]
                if stats.step == 0 && solver_writer.is_some() {
                    script_initial = Some(Box::new(stats.clone()));
                }
                let job_start = std::time::Instant::now();
                let runtime = stage_autosave
                    .as_mut()
                    .ok_or("stage-autosave scalar row received without an active stage")?;
                runtime.append_scalar(&stats)?;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::StageAutosaveTableRow,
                    job_start.elapsed(),
                );
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::StageAutosaveLastFemField { name, step, time, solver_dt } => {
                let start = Instant::now();
                // The same-stage recorder has already enqueued the regular field at this stamp.
                // FIFO delivery makes its payload available without another device transfer.
                let runtime = stage_autosave.as_mut().ok_or("FEM field autosave received without an active stage")?;
                let values = if let Some(writer) = zarr_writers.get(&name) {
                    runtime.writer.describe_field(&name, &FieldSampleLayout {
                        component_count: writer.info.component_count,
                        component_order: writer.component_order.clone(),
                        component_major: true,
                        location: writer.location.clone(),
                        scope: writer.scope.clone(),
                    });
                    writer.last_chunk_values_f64()?
                } else {
                    #[derive(serde::Deserialize)]
                    struct StoredField<T> { values: Vec<T> }
                    let path = output_dir.join(crate::frames_index::snapshot_relative_path(&name, step, true));
                    let reader = std::io::BufReader::new(File::open(&path).map_err(|e| format!("read regular FEM field {}: {e}", path.display()))?);
                    // The CPU antenna carrier uses JSON sample triples. Native mechanics writes
                    // interleaved scalar/xyz/Voigt components on its compact mechanical node map.
                    if crate::fem::relax::snapshots::is_antenna_field_snapshot(&name) {
                        serde_json::from_reader::<_, StoredField<[f64; 3]>>(reader).map_err(|e| e.to_string())?.values.into_flattened()
                    } else {
                        serde_json::from_reader::<_, StoredField<f64>>(reader).map_err(|e| e.to_string())?.values
                    }
                };
                runtime
                    .append_field_values(&name, step, time, solver_dt, time, &values)?;
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::FieldSnapshot, start.elapsed());
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::FieldSnapshot { targets: FieldSampleTargets::StageOnly, snapshot, schedule_time_s, .. } => {
                let start = Instant::now();
                let runtime = stage_autosave.as_mut().ok_or("field autosave received without an active stage")?;
                runtime.append_host_field(&snapshot, schedule_time_s, field_storage)?;
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::FieldSnapshot, start.elapsed());
            }
            ArtifactJob::FieldSnapshot {
                targets,
                schedule_time_s,
                snapshot,
                provenance,
            } => {
                let job_start = std::time::Instant::now();
                describe_field_storage(descriptor_name)?;
                match field_storage {
                    FieldArtifactStorage::Json => {
                        write_field_snapshot_artifact(
                            &fields_dir,
                            &field_context,
                            &provenance,
                            &snapshot,
                        )
                        .map_err(|error| {
                            format!(
                                "failed to write field snapshot '{}' step {}: {}",
                                snapshot.name, snapshot.step, error
                            )
                        })?;
                        let relative = crate::frames_index::snapshot_relative_path(
                            &snapshot.name,
                            snapshot.step,
                            true,
                        );
                        let bytes = fs::metadata(output_dir.join(&relative))
                            .ok()
                            .map(|meta| meta.len());
                        if let Some(writer) = terminal_history.as_mut() {
                            let stream = format!("field:{}", snapshot.name);
                            let ordinal = history_ordinals.entry(stream.clone()).or_default();
                            let count = fs::metadata(output_dir.join(&relative)).map_err(|error| error.to_string())?.len();
                            write_terminal_history_line(writer, &serde_json::json!({
                                "kind": "sample", "stream_id": stream, "ordinal": *ordinal,
                                "collection": "field", "quantity_id": snapshot.name,
                                "step": snapshot.step, "time_s": snapshot.time, "solver_dt_s": snapshot.solver_dt,
                                "relative_path": relative, "byte_offset": 0, "writer_byte_count": count,
                                "payload_codec_id": "fullmag.runner.field_snapshot_json", "payload_codec_version": "v1",
                            }))?;
                            *ordinal = ordinal.checked_add(1).ok_or("terminal field ordinal overflow")?;
                        }
                        frames_index.record(
                            &snapshot.name,
                            snapshot.step,
                            snapshot.time,
                            relative,
                            bytes,
                        )?;
                    }
                    FieldArtifactStorage::Zarr => {
                        #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
                        {
                            let info = NativeVectorSnapshotInfo {
                                cell_count: snapshot.sample_count(),
                                component_count: usize::from(snapshot.component_count),
                                scalar_bytes: std::mem::size_of::<f64>(),
                                scalar_type: NativeSnapshotScalarType::F64,
                            };
                            let writer = ZarrFieldSeriesWriter::get_or_open(
                                &mut zarr_writers,
                                &fields_dir,
                                &field_context,
                                &provenance,
                                &snapshot.name,
                                info,
                                snapshot.component_order.as_str(),
                                snapshot.location.as_str(),
                                snapshot.scope.as_str(),
                            )?;
                            writer.append_field_snapshot(&snapshot)?;
                            frames_index.record_buffered(
                                &snapshot.name,
                                snapshot.step,
                                snapshot.time,
                                crate::frames_index::snapshot_relative_path(
                                    &snapshot.name,
                                    snapshot.step,
                                    false,
                                ),
                                None,
                            )?;
                            zarr_field_metadata.record_sample();
                        }
                        #[cfg(not(any(test, feature = "cuda", feature = "fem-native")))]
                        {
                            return Err(
                                "Zarr field artifacts require a native CUDA or FEM build"
                                    .into(),
                            );
                        }
                    }
                }
                if let Some(runtime) = stage_autosave.as_mut().filter(|_| targets.includes_stage()) {
                    runtime.append_host_field(&snapshot, schedule_time_s, field_storage)?;
                }
                summary.field_snapshots_written += 1;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::FieldSnapshot,
                    job_start.elapsed(),
                );
            }
            #[cfg(feature = "cuda")]
            ArtifactJob::NativeFieldSnapshot {
                schedule_time_s,
                mut snapshot,
                provenance,
            } => {
                let job_start = std::time::Instant::now();
                describe_field_storage(descriptor_name)?;
                let info = snapshot.info().map_err(|error| {
                    format!("failed to query CUDA snapshot info: {}", error.message)
                })?;
                let writer = ZarrFieldSeriesWriter::get_or_open(
                    &mut zarr_writers,
                    &fields_dir,
                    &field_context,
                    &provenance,
                    &snapshot.name,
                    info.into(),
                    "xyz",
                    "sample",
                    "full",
                )?;
                writer.append_fdm_snapshot(&mut snapshot)?;
                frames_index.record_buffered(
                    &snapshot.name,
                    snapshot.step,
                    snapshot.time,
                    crate::frames_index::snapshot_relative_path(&snapshot.name, snapshot.step, false),
                    None,
                )?;
                zarr_field_metadata.record_sample();
                if let Some(runtime) = stage_autosave.as_mut() {
                    let values = writer.last_chunk_values_f64()?;
                    runtime.writer.describe_field(
                        &snapshot.name,
                        &native_sample_layout(writer.info.component_count, "sample"),
                    );
                    runtime.append_field_values(
                        &snapshot.name,
                        snapshot.step,
                        snapshot.time,
                        snapshot.solver_dt,
                        schedule_time_s,
                        &values,
                    )?;
                }
                summary.field_snapshots_written += 1;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::NativeFieldSnapshot,
                    job_start.elapsed(),
                );
            }
            #[cfg(feature = "cuda")]
            ArtifactJob::NativeFieldSnapshotBarrier { acknowledgement } => {
                // The writer is FIFO: all earlier CUDA snapshot jobs have
                // completed and dropped their native handles before this ack.
                // Preserve that visibility contract while Zarr metadata is
                // buffered: publish payload indexes before acknowledging.
                let result = (|| -> Result<(), String> {
                    zarr_field_metadata.flush_if_due(
                        &mut zarr_writers,
                        &mut frames_index,
                        Instant::now(),
                        true,
                    )?;
                    // Stage samples are copies in RAM: they hold no native
                    // handle, so they follow their own periodic flush.
                    Ok(())
                })();
                match result {
                    Ok(()) => {
                        let _ = acknowledgement.send(Ok(()));
                    }
                    Err(error) => {
                        let _ = acknowledgement.send(Err(error.clone()));
                        return Err(error);
                    }
                }
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::NativeFemFieldSnapshot { targets: FieldSampleTargets::StageOnly, mut snapshot, .. } => {
                let start = Instant::now();
                let runtime = stage_autosave.as_mut().ok_or("FEM field autosave received without an active stage")?;
                runtime.append_native_fem_field(&mut snapshot)?;
                record_writer_job_time(&mut summary, &diagnostics, ArtifactWriterJobKind::NativeFieldSnapshot, start.elapsed());
            }
            #[cfg(feature = "fem-native")]
            ArtifactJob::NativeFemFieldSnapshot {
                targets,
                mut snapshot,
                provenance,
            } => {
                let job_start = std::time::Instant::now();
                describe_field_storage(descriptor_name)?;
                let info = snapshot.info().map_err(|error| {
                    format!(
                        "failed to query native FEM snapshot info: {}",
                        error.message
                    )
                })?;
                let writer = ZarrFieldSeriesWriter::get_or_open(
                    &mut zarr_writers,
                    &fields_dir,
                    &field_context,
                    &provenance,
                    &snapshot.name,
                    info.into(),
                    "xyz",
                    "node",
                    "full",
                )?;
                writer.append_fem_snapshot(&mut snapshot)?;
                frames_index.record_buffered(
                    &snapshot.name,
                    snapshot.step,
                    snapshot.time,
                    crate::frames_index::snapshot_relative_path(&snapshot.name, snapshot.step, false),
                    None,
                )?;
                zarr_field_metadata.record_sample();
                if let Some(runtime) = stage_autosave.as_mut().filter(|_| targets.includes_stage()) {
                    runtime.append_native_fem_field(&mut snapshot)?;
                }
                summary.field_snapshots_written += 1;
                record_writer_job_time(
                    &mut summary,
                    &diagnostics,
                    ArtifactWriterJobKind::NativeFieldSnapshot,
                    job_start.elapsed(),
                );
            }
            #[cfg(any(feature = "cuda", test))]
            ArtifactJob::FailedRunProvenance {
                provenance,
                primary_error,
                acknowledgement,
            } => {
                let result = (|| -> Result<(), String> {
                    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
                    zarr_field_metadata.flush_if_due(
                        &mut zarr_writers,
                        &mut frames_index,
                        Instant::now(),
                        true,
                    )?;
                    if let Some(runtime) = stage_autosave.as_mut() {
                        runtime.flush_field_metadata_pending()?;
                    }
                    write_failed_run_provenance_atomic(output_dir, &provenance, &primary_error)
                })();
                let _ = acknowledgement.send(result);
            }
            ArtifactJob::TerminalCpuAdaptiveAttempts {
                batch,
                acknowledgement,
            } => {
                let result = write_terminal_cpu_adaptive_attempts(output_dir, &batch);
                let _ = acknowledgement.send(result);
            }
            ArtifactJob::UpdateProvenance {
                provenance,
                acknowledgement,
            } => {
                let artifact_provenance =
                    crate::artifacts::artifact_provenance_json(&field_context, &provenance);
                let result = (|| -> Result<(), String> {
                    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
                    zarr_field_metadata.flush_if_due(
                        &mut zarr_writers,
                        &mut frames_index,
                        Instant::now(),
                        true,
                    )?;
                    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
                    for writer in zarr_writers.values() {
                        writer.update_provenance(&field_context, &provenance)?;
                    }
                    if let Some(runtime) = stage_autosave.as_mut() {
                        // Final metadata follows the last sample.
                        runtime.flush_final_fields()?;
                        runtime.update_provenance(&artifact_provenance)?;
                    }
                    Ok(())
                })();
                let _ = acknowledgement.send(result);
            }
            #[cfg(test)]
            ArtifactJob::TestWriterBarrier { entered, release } => {
                entered
                    .send(())
                    .map_err(|_| "test writer barrier observer was dropped".to_string())?;
                release
                    .recv()
                    .map_err(|_| "test writer barrier was released by channel closure".to_string())?;
            }
            ArtifactJob::Shutdown => break,
        }

        let now = Instant::now();
        if let Some(runtime) = stage_autosave.as_mut() {
            if runtime.flush_due(now)? {
                frames_index.flush()?;
            }
        }
        #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
        zarr_field_metadata.flush_if_due(
            &mut zarr_writers,
            &mut frames_index,
            now,
            false,
        )?;
    }

    if let Some(writer) = solver_writer {
        report("closing solver trace");
        summary.solver_trace = writer
            .finish()
            .map_err(|error| format!("cannot close solver trace: {error}"))?
            .map(Arc::new);
    }
    report("flushing traces");
    if let Some(mut writer) = terminal_history {
        write_terminal_history_line(&mut writer, &serde_json::json!({
            "kind": "seal", "schema_version": "fullmag.runner.output_inventory_seal.v1",
            "streams": history_ordinals, "scalar_rows_written": summary.scalar_rows_written,
            "field_snapshots_written": summary.field_snapshots_written,
        }))?;
        writer.flush().map_err(|error| format!("terminal history drain failed: {error}"))?;
    }
    if let Some(mut writer) = scalar_writer {
        writer.flush().map_err(|error| {
            format!(
                "failed to flush scalar trace '{}': {}",
                scalars_path.display(),
                error
            )
        })?;
    }

    if let Some(runtime) = stage_autosave.as_mut() {
        report("flushing final fields");
        runtime.flush_final_fields()?;
    }

    report("flushing field metadata");
    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
    zarr_field_metadata.flush_if_due(
        &mut zarr_writers,
        &mut frames_index,
        Instant::now(),
        true,
    )?;

    #[cfg(any(test, feature = "cuda", feature = "fem-native"))]
    if let Some(stage_id) = regular_zarr_stage_id.as_ref() {
        summary.regular_zarr_completion_targets = zarr_writers
            .values()
            .map(|writer| RegularZarrCompletionTarget {
                stage_id: stage_id.clone(),
                attrs_path: writer.root_dir.join(".zattrs"),
            })
            .collect();
    }

    #[cfg(not(any(test, feature = "cuda", feature = "fem-native")))]
    let _ = regular_zarr_stage_id;

    report("closing frame index");
    frames_index.finish()?;
    if let Some(runtime) = stage_autosave {
        report("closing stage autosave");
        runtime.finish()?;
    }

    Ok(summary)
}

impl StageAutosaveWriter {
    fn completion_target(
        &self,
        output_dir: &Path,
        manifest: &StageManifest,
    ) -> Option<StageAutosaveCompletionTarget> {
        let Self::Zarr(writer) = self else {
            return None;
        };
        let stage_path = writer
            .store_path(&manifest.target)
            .join("stages")
            .join(format!(
                "stage_{:04}_{}",
                manifest.stage_index, manifest.stage_id
            ));
        Some(StageAutosaveCompletionTarget {
            identity: StageManifestIdentity {
                target: manifest.target.clone(),
                stage_id: manifest.stage_id.clone(),
                stage_index: manifest.stage_index,
            },
            stage_manifest_path: stage_path.join("manifest.json"),
            artifact_manifest_path: output_dir.join(format!("{}.autosave.json", manifest.target)),
        })
    }

    fn update_provenance(&mut self, provenance: &serde_json::Value) -> Result<(), String> {
        match self {
            Self::Zarr(writer) => writer.update_provenance(provenance),
            Self::Txt(_) => Ok(()),
            #[cfg(feature = "stage-autosave-hdf5")]
            Self::Hdf5(writer) => writer.update_provenance(provenance),
        }
    }
}

#[cfg(any(feature = "cuda", test))]
fn write_failed_run_provenance_atomic(
    output_dir: &Path,
    provenance: &ExecutionProvenance,
    primary_error: &str,
) -> Result<(), String> {
    static TEMPORARY_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let final_path = output_dir.join("failed-run-provenance.v1.json");
    let temporary_path = output_dir.join(format!(
        ".failed-run-provenance.v1.json.{}.{}.tmp",
        std::process::id(),
        TEMPORARY_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let payload = serde_json::to_vec_pretty(&serde_json::json!({
        "schema_version": "fullmag_failed_run_provenance.v1",
        "primary_error": primary_error,
        "execution_provenance": provenance,
    }))
    .map_err(|error| format!("failed to serialize failed-run provenance: {error}"))?;
    let result = (|| -> Result<(), String> {
        let file = File::create(&temporary_path).map_err(|error| {
            format!(
                "failed to create temporary failed-run provenance '{}': {error}",
                temporary_path.display()
            )
        })?;
        let mut writer = BufWriter::new(file);
        writer
            .write_all(&payload)
            .map_err(|error| format!("failed to write failed-run provenance: {error}"))?;
        writer
            .write_all(b"\n")
            .map_err(|error| format!("failed to terminate failed-run provenance: {error}"))?;
        writer
            .flush()
            .map_err(|error| format!("failed to flush failed-run provenance: {error}"))?;
        writer
            .get_ref()
            .sync_all()
            .map_err(|error| format!("failed to sync failed-run provenance: {error}"))?;
        fs::rename(&temporary_path, &final_path).map_err(|error| {
            format!(
                "failed to atomically publish failed-run provenance '{}': {error}",
                final_path.display()
            )
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary_path);
    }
    result
}

fn write_terminal_cpu_adaptive_attempts(
    output_dir: &Path,
    batch: &CpuAdaptiveAttemptBatch,
) -> Result<(), String> {
    let path = output_dir.join("solver_attempts.csv");
    let write_header = fs::metadata(&path)
        .map(|meta| meta.len() == 0)
        .unwrap_or(true);
    let file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|error| format!("failed to open '{}': {error}", path.display()))?;
    let mut attempts = BufWriter::new(file);
    if write_header {
        writeln!(attempts, "attempt,target_step,t_s,dt_attempt_s,eta,max_norm_defect,max_spin_rotation_rad,decision,reason,dt_next_s,demag_solves,demag_iterations,demag_residual,rhs_evals,estimator_order,adaptive_controller_policy_version,error_norm_type,active_node_count,active_measure,normalization_denominator,max_scaled_error,weighted_rms_error")
            .map_err(|error| format!("failed to write '{}': {error}", path.display()))?;
    }
    for record in &batch.records[..batch.count] {
        let decision = adaptive_attempt_decision_name(record.decision);
        let reason = adaptive_attempt_reason_name(record.reason);
        let demag_solves = if batch.enable_demag {
            record.rhs_evals
        } else {
            0
        };
        writeln!(
            attempts,
            "{},{},{:.17e},{:.17e},{:.17e},,,{},{},{:.17e},{},0,{:.17e},{},{},{},,,,,,",
            record.attempt,
            batch.target_step,
            batch.time,
            record.dt_attempt,
            record.normalized_error,
            decision,
            reason,
            record.dt_next,
            demag_solves,
            0.0,
            record.rhs_evals,
            batch.estimator_order,
            record.controller_policy_version,
        )
        .map_err(|error| format!("failed to write '{}': {error}", path.display()))?;
    }
    attempts
        .flush()
        .map_err(|error| format!("failed to flush '{}': {error}", path.display()))?;
    attempts
        .get_ref()
        .sync_all()
        .map_err(|error| format!("failed to sync '{}': {error}", path.display()))
}

enum ArtifactWriterJobKind {
    ScalarRow,
    SolverStep,
    StageAutosaveTableRow,
    FieldSnapshot,
    #[cfg(any(feature = "cuda", feature = "fem-native"))]
    NativeFieldSnapshot,
}

fn record_writer_job_time(
    summary: &mut ArtifactPipelineSummary,
    diagnostics: &ArtifactPipelineDiagnosticsState,
    kind: ArtifactWriterJobKind,
    duration: std::time::Duration,
) {
    let wall_time_ns = duration.as_nanos().min(u128::from(u64::MAX)) as u64;
    summary.writer_jobs_completed = summary.writer_jobs_completed.saturating_add(1);
    summary.artifact_writer_job_wall_time_ns = summary
        .artifact_writer_job_wall_time_ns
        .saturating_add(wall_time_ns);
    diagnostics.note_writer_activity();
    diagnostics
        .writer_jobs_completed
        .fetch_add(1, Ordering::Relaxed);
    diagnostics
        .artifact_writer_job_wall_time_ns
        .fetch_add(wall_time_ns, Ordering::Relaxed);
    match kind {
        ArtifactWriterJobKind::ScalarRow => {
            summary.scalar_row_writer_wall_time_ns = summary
                .scalar_row_writer_wall_time_ns
                .saturating_add(wall_time_ns);
            diagnostics
                .scalar_row_writer_wall_time_ns
                .fetch_add(wall_time_ns, Ordering::Relaxed);
        }
        ArtifactWriterJobKind::StageAutosaveTableRow | ArtifactWriterJobKind::SolverStep => {}
        ArtifactWriterJobKind::FieldSnapshot => {
            summary.field_snapshot_writer_wall_time_ns = summary
                .field_snapshot_writer_wall_time_ns
                .saturating_add(wall_time_ns);
            diagnostics
                .field_snapshot_writer_wall_time_ns
                .fetch_add(wall_time_ns, Ordering::Relaxed);
        }
        #[cfg(any(feature = "cuda", feature = "fem-native"))]
        ArtifactWriterJobKind::NativeFieldSnapshot => {
            summary.native_field_snapshot_writer_wall_time_ns = summary
                .native_field_snapshot_writer_wall_time_ns
                .saturating_add(wall_time_ns);
            diagnostics
                .native_field_snapshot_writer_wall_time_ns
                .fetch_add(wall_time_ns, Ordering::Relaxed);
        }
    }
}

fn update_atomic_max(target: &AtomicU64, value: u64) {
    let mut current = target.load(Ordering::Relaxed);
    while value > current {
        match target.compare_exchange_weak(current, value, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(next) => current = next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn nested_and_concurrent_stages_have_independent_activity() {
        use crate::StageActivity;
        let outer = StageActivity::default();
        assert_eq!(outer.description(), "");
        outer.observe(|| {
            let from_pipeline = StageActivity::current().unwrap();
            from_pipeline.runner("waiting for writer");
            let inner = StageActivity::default();
            inner.observe(|| {
                StageActivity::current().unwrap().runner("solving");
                assert!(inner.description().contains("solving"));
            });
            assert!(inner.description().contains("runner returned"));
            std::thread::spawn(move || {
                assert!(StageActivity::current().is_none());
                from_pipeline.writer("closing index");
            })
            .join()
            .unwrap();
            let text = StageActivity::current().unwrap().description();
            assert!(text.contains("waiting for writer") && text.contains("closing index"));
        });
        assert!(StageActivity::current().is_none());
    }

    #[test]
    fn stage_activity_reports_blocked_drain_without_releasing_writer() {
        let out = tempfile::tempdir().unwrap();
        let activity = crate::StageActivity::default();
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "stage-activity".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline = activity.observe(|| {
            ArtifactPipeline::start(out.path().to_owned(), context, 1).unwrap()
        });
        let barrier = || {
            let (entered, waiting) = mpsc::channel();
            let (resume, release) = mpsc::channel();
            pipeline.sender().push(ArtifactJob::TestWriterBarrier { entered, release }).unwrap();
            (waiting, resume)
        };
        let (waiting, resume) = barrier();
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        // This second barrier fills the only channel slot. Shutdown cannot
        // enter until the writer leaves the first barrier.
        let (waiting_again, resume_again) = barrier();
        let drain = thread::spawn(move || pipeline.finish());
        let start = Instant::now();
        while !activity.description().contains("sending writer shutdown") {
            assert!(start.elapsed() < Duration::from_secs(5), "{}", activity.description());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!drain.is_finished());
        resume.send(()).unwrap();
        waiting_again.recv_timeout(Duration::from_secs(5)).unwrap();
        let start = Instant::now();
        while !activity.description().contains("waiting for writer") {
            assert!(start.elapsed() < Duration::from_secs(5), "{}", activity.description());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!drain.is_finished());
        assert!(activity.description().contains("writer=[receiving samples]"));
        resume_again.send(()).unwrap();
        drain.join().unwrap().unwrap();
        assert!(activity.description().contains("writer=[closed]"));
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn native_field_snapshot_barrier_waits_for_prior_writer_jobs() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-native-field-barrier-{}-{unique}",
            std::process::id()
        ));
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "native-field-barrier".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline = ArtifactPipeline::start(output_dir.clone(), context, 2)
            .expect("start artifact pipeline");
        let sender = pipeline.sender();
        let (prior_acknowledgement, prior_completed) = mpsc::channel();
        sender
            .push(ArtifactJob::FailedRunProvenance {
                provenance: ExecutionProvenance::default(),
                primary_error: "barrier ordering regression".into(),
                acknowledgement: prior_acknowledgement,
            })
            .expect("enqueue prior writer job");

        sender
            .drain_prior_native_field_snapshots()
            .expect("barrier should acknowledge after prior writer job");
        assert!(
            output_dir.join("failed-run-provenance.v1.json").exists(),
            "barrier ack must follow completion of queued writer jobs"
        );
        assert_eq!(
            prior_completed
                .recv_timeout(Duration::from_secs(1))
                .expect("prior job acknowledgement"),
            Ok(())
        );

        drop(sender);
        pipeline.finish().expect("finish artifact pipeline");
        fs::remove_dir_all(output_dir).expect("remove barrier test output");
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn native_field_snapshot_barrier_extends_deadline_while_writer_makes_progress() {
        let (tx, receiver) = mpsc::sync_channel(1);
        let sender = isolated_pipeline_sender(tx, 0);
        let progress_diagnostics = Arc::clone(&sender.diagnostics);
        let active_writer = thread::spawn(move || {
            let job = receiver.recv().expect("receive snapshot barrier job");
            for _ in 0..2 {
                thread::sleep(Duration::from_millis(25));
                progress_diagnostics.note_writer_activity();
            }
            let ArtifactJob::NativeFieldSnapshotBarrier { acknowledgement } = job else {
                panic!("expected NativeFieldSnapshotBarrier");
            };
            let _ = acknowledgement.send(Ok(()));
        });
        sender
            .drain_prior_native_field_snapshots_with_timeout(Duration::from_millis(35))
            .expect("barrier must succeed while writer activity continues advancing");
        active_writer.join().expect("active writer exits cleanly");
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn native_field_snapshot_barrier_times_out_when_writer_is_stalled() {
        let (tx, receiver) = mpsc::sync_channel(1);
        let sender = isolated_pipeline_sender(tx, 0);
        let stalled = thread::spawn(move || {
            let job = receiver.recv().expect("receive snapshot barrier job");
            thread::sleep(Duration::from_millis(75));
            drop(job);
        });
        let error = sender
            .drain_prior_native_field_snapshots_with_timeout(Duration::from_millis(25))
            .expect_err("stalled barrier without writer activity must time out");
        assert!(
            error
                .message
                .contains("waiting for native field snapshots to drain"),
            "{}",
            error.message,
        );
        stalled.join().expect("stalled receiver exits");
    }

    #[test]
    fn flat_field_snapshot_estimate_counts_each_stored_scalar_once() {
        let job = ArtifactJob::FieldSnapshot {
            targets: FieldSampleTargets::RegularAndStage,
            schedule_time_s: 0.0,
            snapshot: FieldSnapshot::new(
                "spin_current_tensor",
                0,
                0.0,
                0.0,
                9,
                "row_major_Q_ia",
                "node",
                "full",
                1,
                vec![0.0; 18],
            )
            .expect("valid flat tensor snapshot"),
            provenance: ExecutionProvenance::default(),
        };

        assert_eq!(
            job.estimated_bytes(),
            18 * std::mem::size_of::<f64>() as u64
        );
    }

    #[test]
    fn blocked_artifact_writer_does_not_ack_each_table_or_field_sample_and_finish_drains() {
        const FIELD_BYTES: usize = 3 * 1024 * 1024;
        const FIELD_VALUES: usize = FIELD_BYTES / std::mem::size_of::<f64>();

        let output = tempfile::tempdir().expect("temporary artifact output");
        let autosave = tempfile::tempdir().expect("temporary autosave output");
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "blocked-artifact-writer".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": FIELD_VALUES}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let stage_autosave = StageAutosavePipelineConfig {
            stage_id: "run".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Continuous,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: Some(fullmag_ir::TableAutosaveIR {
                    kind: "table_autosave".into(),
                    table_id: "default".into(),
                    sample_period_s: None,
                    sample_period_policy: None,
                    resolved_sample_period_s: None,
                    every_steps: Some(1),
                    quantities: vec!["step".into()],
                    expressions: Vec::new(),
                }),
                fields: vec![fullmag_ir::FieldAutosaveIR {
                    kind: "field_autosave".into(),
                    quantity: "m".into(),
                    every_seconds: None,
                    sample_period_policy: None,
                    every_steps: Some(1),
                }],
            },
        };
        let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
            output.path().to_path_buf(),
            autosave.path().to_path_buf(),
            context,
            2,
            Some(stage_autosave),
            None,
            Some("run".into()),
            FieldArtifactStorage::Zarr,
        )
        .expect("start background artifact writer");
        let sender = pipeline.sender();
        let (writer_entered, entered) = mpsc::channel();
        let (release, release_writer) = mpsc::channel();
        sender
            .push(ArtifactJob::TestWriterBarrier {
                entered: writer_entered,
                release: release_writer,
            })
            .expect("enqueue slow-writer barrier");
        entered
            .recv_timeout(Duration::from_secs(5))
            .expect("writer is blocked before processing sample jobs");

        let (producer_done, producer_result) = mpsc::channel();
        let producer_sender = sender.clone();
        let producer = thread::spawn(move || {
            let mut recorder = ArtifactRecorder::streaming(
                ExecutionProvenance::default(),
                producer_sender,
            );
            let result = (|| -> Result<(), RunError> {
                recorder.record_stage_autosave_scalar(&StepStats {
                    step: 1,
                    time: 0.0,
                    ..StepStats::default()
                })?;
                recorder.record_field_snapshot(
                    FieldSnapshot::new(
                        "m",
                        1,
                        0.0,
                        0.0,
                        1,
                        "scalar",
                        "cell",
                        "full",
                        1,
                        vec![0.25; FIELD_VALUES],
                    )
                    .expect("valid 3 MiB field snapshot"),
                )?;
                Ok(())
            })();
            let _ = producer_done.send(result.map_err(|error| error.message));
        });

        // The writer is deliberately stalled. Both producer calls must finish
        // after bounded queue insertion without waiting for physical writes.
        let enqueued_while_blocked = producer_result.recv_timeout(Duration::from_secs(5));
        let stage = autosave
            .path()
            .join("state.zarr/stages/stage_0000_run");
        let field_chunk = stage.join("fields/m/0.0");
        assert!(!field_chunk.exists(), "writer barrier must hold field disk I/O");
        assert!(
            !output.path().join("fields/m.zarr").exists(),
            "regular Zarr store is created by the background writer"
        );

        release.send(()).expect("release slow writer");
        let producer_result = match enqueued_while_blocked {
            Ok(result) => result,
            Err(_) => producer_result
                .recv_timeout(Duration::from_secs(5))
                .expect("producer resumes after writer release"),
        };
        producer.join().expect("producer thread exits");
        assert!(
            producer_result.is_ok(),
            "producer should enqueue without a per-sample writer acknowledgement: {producer_result:?}"
        );

        drop(sender);
        let summary = pipeline.finish().expect("finish drains queued artifact jobs");
        assert_eq!(summary.field_snapshots_written, 1);

        let regular_field = output.path().join("fields/m.zarr");
        let regular_shape: serde_json::Value = serde_json::from_slice(
            &fs::read(regular_field.join(".zarray")).expect("regular field metadata"),
        )
        .expect("valid regular Zarr metadata");
        assert_eq!(regular_shape["shape"], serde_json::json!([1, 1, FIELD_VALUES]));
        assert_eq!(
            fs::metadata(regular_field.join("0.0.0"))
                .expect("regular field chunk")
                .len(),
            FIELD_BYTES as u64
        );

        let stage_shape: serde_json::Value = serde_json::from_slice(
            &fs::read(stage.join("fields/m/.zarray")).expect("stage field metadata"),
        )
        .expect("valid stage Zarr metadata");
        assert_eq!(stage_shape["shape"], serde_json::json!([1, FIELD_VALUES]));
        assert_eq!(
            fs::metadata(&field_chunk).expect("stage field chunk").len(),
            FIELD_BYTES as u64
        );
        assert!(stage.join("table/0.0").exists());

        let index = crate::autosave_zarr::read_logical_index(&autosave.path().join("state.zarr"))
            .expect("published stage index");
        assert_eq!(index.len(), 2);
        assert_eq!(index[0].sample_kind, crate::autosave_storage::AutosaveSampleKind::Table);
        assert_eq!(index[1].sample_kind, crate::autosave_storage::AutosaveSampleKind::Field);
        assert_eq!(index[1].payload_ref, "stages/stage_0000_run/fields/m/0");

        let frames: crate::frames_index::FramesIndexDocument = serde_json::from_slice(
            &fs::read(output.path().join("frames.json")).expect("published regular frame index"),
        )
        .expect("valid frame index");
        assert_eq!(frames.frames.len(), 1);
        assert_eq!(frames.frames[0].quantity_ids, ["m"]);
    }

    #[test]
    fn coupled_cpu_relaxation_samples_only_accepted_states_and_uses_loaded_plateau() {
        use crate::fdm::cpu::elastodynamics_driver::record_relaxation_state;
        use crate::relaxation::RelaxationEnergyPlateauWindow;
        use fullmag_ir::{RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR, StageStopReason};

        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        recorder.accepted_step_fields = Arc::new(vec![("m".into(), 2), ("u".into(), 3)]);
        let control = RelaxationControlIR {
            algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
            stop: RelaxStopIR {
                torque_tolerance_apm: Some(1e-6),
                energy_tolerance_j: Some(1e-26),
                max_steps: Some(100),
                max_relaxation_time_s: None,
            },
        };
        let mut window = RelaxationEnergyPlateauWindow::default();
        let mut steps = Vec::new();
        for step in 0..=50 {
            let stats = crate::types::StepStats {
                step,
                e_total: 1e-20 * step as f64,
                max_torque_Apm: 10.0,
                ..Default::default()
            };
            // Only the loaded energy plateaus. The initial observation is outside the window.
            let (mut fields, completion) = record_relaxation_state(
                &control,
                &mut window,
                &mut recorder,
                &mut steps,
                stats,
                -1e-20,
                ["m", "sigma"].into_iter(),
            )
            .unwrap();
            let terminal = step == 50;
            let mut expected = Vec::new();
            if step % 2 == 0 || terminal {
                expected.push("m");
            }
            if step == 0 || terminal {
                expected.push("sigma");
            }
            if step % 3 == 0 || terminal {
                expected.push("u");
            }
            fields.sort();
            assert_eq!(fields, expected);
            assert_eq!(steps.len(), step as usize + 1);
            if terminal {
                let reason = completion.expect("50 accepted samples");
                assert!(reason.converged);
                assert_eq!(reason.reason, Some(StageStopReason::Energy));
                assert_eq!(reason.metric_value, Some(0.0));
            } else {
                assert!(completion.is_none());
            }
        }
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let mut steps = Vec::new();
        let (fields, end) = record_relaxation_state(
            &control,
            &mut RelaxationEnergyPlateauWindow::default(),
            &mut recorder,
            &mut steps,
            crate::types::StepStats::default(),
            0.0,
            ["m", "u"].into_iter(),
        )
        .unwrap();
        assert_eq!(fields, ["m", "u"]);
        assert_eq!(steps.len(), 1);
        assert_eq!(end.unwrap().reason, Some(StageStopReason::Torque));
    }

    #[test]
    fn accepted_step_field_policy_samples_step_zero_and_forces_one_terminal_sample() {
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        recorder.accepted_step_fields =
            Arc::new(vec![("m".into(), 2), ("H_rotated_dmi".into(), 3)]);

        assert_eq!(
            recorder.due_accepted_step_fields(0, false),
            vec!["m".to_string(), "H_rotated_dmi".to_string()]
        );
        assert!(recorder.due_accepted_step_fields(0, false).is_empty());
        assert!(recorder.due_accepted_step_fields(1, false).is_empty());
        assert_eq!(
            recorder.due_accepted_step_fields(2, false),
            vec!["m".to_string()]
        );
        assert_eq!(
            recorder.due_accepted_step_fields(2, true),
            vec!["H_rotated_dmi".to_string()]
        );
        assert!(recorder.due_accepted_step_fields(2, true).is_empty());
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn fem_minimizer_publishes_one_scalar_per_state_including_initial_equilibrium() {
        use crate::autosave_storage::StageSampleCoordinate;
        use crate::dispatch::{execute_fem, test_tiny_fem_plan, FemEngine};
        use fullmag_ir::{RelaxStopIR, RelaxationAlgorithmIR, RelaxationControlIR};

        if !crate::native_fem::is_cpu_available() {
            assert_ne!(std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref(), Ok("1"));
            return;
        }
        for (tolerance, expected) in [(Some(1.0e30), vec![0_u64]), (None, vec![0, 1])] {
            let output = tempfile::tempdir().unwrap();
            let recording = tempfile::tempdir().unwrap();
            let mut config = physical_field_autosave_config(1.0);
            config.policy.fields.clear();
            config.policy.table = Some(fullmag_ir::TableAutosaveIR {
                kind: "table_autosave".into(),
                table_id: "default".into(),
                sample_period_s: None,
                sample_period_policy: None,
                resolved_sample_period_s: None,
                every_steps: Some(1),
                quantities: vec!["step".into()],
                expressions: Vec::new(),
            });
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "fem-minimizer".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fem"}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
                output.path().into(), recording.path().into(), context, 2, Some(config),
                None, Some("run".into()), FieldArtifactStorage::Zarr,
            ).unwrap();
            let mut plan = test_tiny_fem_plan();
            plan.external_field = Some([0.0, 0.0, 2.0e5]);
            plan.relaxation = Some(RelaxationControlIR {
                algorithm: RelaxationAlgorithmIR::ProjectedGradientBb,
                stop: RelaxStopIR {
                    torque_tolerance_apm: tolerance,
                    energy_tolerance_j: None,
                    max_steps: Some(if tolerance.is_some() { 5 } else { 1 }),
                    max_relaxation_time_s: None,
                },
            });
            let run = execute_fem(
                FemEngine::CpuNative, &plan, 1e-12, &[], None, Some(pipeline.sender()),
            ).unwrap();
            let rows = run.result.steps.iter().map(|row| row.step).collect::<Vec<_>>();
            assert_eq!(rows, expected);
            let confirmation = run.auxiliary_artifacts.iter().find(|item| {
                item.relative_path == "solver/terminal_observation.v1.json"
            });
            if tolerance.is_some() {
                let obs: StepStats = serde_json::from_slice(&confirmation.unwrap().bytes).unwrap();
                assert_eq!(obs.step, 0);
                assert_eq!(run.result.completion.unwrap().reason, Some(fullmag_ir::StageStopReason::Torque));
            } else {
                assert!(confirmation.is_none());
            }
            assert_eq!(pipeline.finish().unwrap().scalar_rows_written, expected.len());
            let index = crate::autosave_zarr::read_logical_index(
                &recording.path().join("state.zarr"),
            ).unwrap();
            let steps = index.iter().map(|item| match item.coordinate {
                StageSampleCoordinate::AcceptedStep { accepted_step } => accepted_step,
                other => panic!("unexpected table coordinate {other:?}"),
            }).collect::<Vec<_>>();
            assert_eq!(steps, expected);

            let memory = execute_fem(FemEngine::CpuNative, &plan, 1e-12, &[], None, None).unwrap();
            assert_eq!(memory.result.steps.len(), 1);
            let last = memory.result.steps.last().unwrap();
            assert_eq!(last.step, *expected.last().unwrap());
            if tolerance.is_some() {
                let completion = memory.result.completion.as_ref().unwrap();
                assert_eq!(completion.metric_value, Some(last.max_torque_Apm));
            }
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn cuda_direct_minimizers_save_each_due_field_at_the_accepted_step() {
        use crate::autosave_storage::StageSampleCoordinate;
        use crate::fdm::gpu::cuda::{execute::execute_cuda_fdm, native::is_cuda_available};
        use fullmag_ir::{BackendTarget, ExecutionMode, FdmPlanIR, OutputIR, RelaxationAlgorithmIR};

        if !is_cuda_available() {
            assert_ne!(std::env::var("FULLMAG_REQUIRE_CUDA_TESTS").as_deref(), Ok("1"));
            return;
        }

        for algorithm in [
            RelaxationAlgorithmIR::ProjectedGradientBb,
            RelaxationAlgorithmIR::NonlinearCg,
        ] {
            let output = tempfile::tempdir().unwrap();
            let recording = tempfile::tempdir().unwrap();
            let mut config = physical_field_autosave_config(1.0);
            config.policy.fields[0].every_seconds = None;
            config.policy.fields[0].every_steps = Some(1);
            config.policy.fields.push(fullmag_ir::FieldAutosaveIR {
                quantity: "H_eff".into(),
                every_steps: Some(2),
                ..config.policy.fields[0].clone()
            });
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "cuda-minimizer".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fdm", "grid": [4, 4, 1]}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
                output.path().into(), recording.path().into(), context, 2, Some(config),
                None, Some("run".into()), FieldArtifactStorage::Zarr,
            ).unwrap();

            let mut plan = FdmPlanIR {
                grid: fullmag_ir::GridDimensions { cells: [4, 4, 1] },
                cell_size: [4e-9; 3],
                precision: fullmag_ir::ExecutionPrecision::Double,
                enable_exchange: true,
                enable_demag: false,
                external_field: Some([1e5, 0.0, 0.0]),
                initial_magnetization: vec![[0.6, 0.8, 0.0]; 16],
                gyromagnetic_ratio: 2.211e5,
                relaxation: Some(fullmag_ir::RelaxationControlIR {
                    algorithm,
                    stop: fullmag_ir::RelaxStopIR {
                        torque_tolerance_apm: None,
                        energy_tolerance_j: None,
                        max_steps: Some(3),
                        max_relaxation_time_s: None,
                    },
                }),
                ..FdmPlanIR::default()
            };
            plan.material.saturation_magnetisation = 8e5;
            plan.material.exchange_stiffness = 1.3e-11;
            plan.material.damping = 0.5;
            // Both the ordinary output and stage autosave request the terminal m.
            let outputs = [OutputIR::Field { name: "m".into(), every_seconds: 1e-12 }];
            let run = execute_cuda_fdm(
                BackendTarget::Fdm, "gpu", ExecutionMode::Strict, &plan, 1e-9,
                &outputs, None, Some(pipeline.sender()), None,
            ).expect("three accepted CUDA relaxation steps");
            assert_eq!(run.result.steps.last().unwrap().step, 3);
            let summary = pipeline.finish().unwrap();
            assert_eq!(summary.field_snapshots_written, 7);
            let index = crate::autosave_zarr::read_logical_index(
                &recording.path().join("state.zarr"),
            ).unwrap();
            assert_eq!(index.len(), 7);
            let frames: crate::frames_index::FramesIndexDocument =
                serde_json::from_slice(&fs::read(output.path().join("frames.json")).unwrap()).unwrap();
            for (name, expected) in [("m", vec![0, 1, 2, 3]), ("H_eff", vec![0, 2, 3])] {
                let part = format!("/fields/{name}/");
                let recorded = index.iter()
                    .filter(|item| item.payload_ref.contains(&part))
                    .map(|item| match item.coordinate {
                        StageSampleCoordinate::AcceptedStep { accepted_step } => accepted_step,
                        other => panic!("unexpected field coordinate {other:?}"),
                    })
                    .collect::<Vec<_>>();
                assert_eq!(recorded, expected, "autosave {name}");
                let ordinary = frames.frames.iter()
                    .filter(|entry| entry.quantity_ids.iter().any(|id| id == name))
                    .map(|entry| entry.step)
                    .collect::<Vec<_>>();
                assert_eq!(ordinary, expected, "frame index {name}");
            }
        }
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn compact_fem_scalar_and_tensor_autosave_preserve_the_native_layout() {
        let values = [0., 1., 2., 3., 4., 5., 6., 7., 8., 9., 10., 11.];
        let scalar = stage_component_major_values(&values, 1);
        assert_eq!(scalar.as_ptr(), values.as_ptr());
        assert_eq!(stage_component_major_values(&values, 6).as_ref(),
                   [0., 6., 1., 7., 2., 8., 3., 9., 4., 10., 5., 11.]);
    }

    #[cfg(feature = "fem-native")]
    #[test]
    fn fem_llg_regular_and_accepted_step_displacements_have_independent_samples() {
        use crate::fem::relax::snapshots::field_sample_targets;
        for storage in [FieldArtifactStorage::Json, FieldArtifactStorage::Zarr] {
            for regular_period in [None, Some(1), Some(3)] {
                let output = tempfile::tempdir().unwrap();
                let recording = tempfile::tempdir().unwrap();
                let mut config = physical_field_autosave_config(1.0);
                config.policy.fields[0].quantity = "u".into();
                config.policy.fields[0].every_seconds = None;
                config.policy.fields[0].every_steps = Some(2);
                let context = FieldArtifactContext {
                    snapshot_owner: None,
                    problem_name: "fem-llg".into(),
                    ir_version: "v0".into(),
                    source_hash: None,
                    execution_mode: fullmag_ir::ExecutionMode::Strict,
                    layout: serde_json::json!({"kind": "fem"}),
                    magnetization_field_semantics: Ok(None),
                    execution_resolution: None,
                };
                let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
                    output.path().into(), recording.path().into(), context, 2,
                    Some(config), None, Some("relax".into()), storage,
                ).unwrap();
                let provenance = ExecutionProvenance {
                    fem_mech_submesh_node_indices: Some(vec![6, 2]),
                    ..ExecutionProvenance::default()
                };
                let mut recorder = ArtifactRecorder::streaming(provenance, pipeline.sender());
                recorder.track_fem_field_samples(["u"]);
                // The explicit terminal flush revisits the same accepted state at k=5.
                for (step, terminal) in (0..=5).map(|k| (k, false)).chain([(5, true)]) {
                    let time = step as f64 * 0.125;
                    let regular = regular_period.is_some_and(|n| {
                        if terminal {
                            recorder.last_field_sample("u") != Some((step, time))
                        } else {
                            step % n == 0
                        }
                    });
                    let accepted = recorder.due_accepted_step_fields(step, terminal);
                    if terminal && !regular && recorder.last_field_sample("u") == Some((step, time)) {
                        assert_eq!(accepted, ["u"]);
                        recorder.autosave_last_regular_fem_field("u", &StepStats { step, time, dt: 0.125, ..StepStats::default() }).unwrap();
                        continue;
                    }
                    for (name, targets) in
                        field_sample_targets(regular.then_some("u"), accepted, true)
                    {
                        let snap = FieldSnapshot::new(
                            name,
                            step,
                            time,
                            0.125,
                            3,
                            "xyz",
                            "node",
                            "mech_submesh",
                            step + 1,
                            (0..6).map(|i| (step * 10 + i) as f64).collect(),
                        )
                        .unwrap();
                        recorder.record_field_sample(snap, targets).unwrap();
                    }
                }
                drop(recorder);
                let summary = pipeline.finish().unwrap();
                let expected_regular = match regular_period {
                    None => vec![],
                    Some(1) => vec![0, 1, 2, 3, 4, 5],
                    _ => vec![0, 3, 5],
                };
                assert_eq!(
                    summary.field_snapshots_written,
                    expected_regular.len()
                );
                if !expected_regular.is_empty() {
                    let frames: crate::frames_index::FramesIndexDocument = serde_json::from_slice(
                        &fs::read(output.path().join("frames.json")).unwrap(),
                    )
                    .unwrap();
                    assert_eq!(
                        frames
                            .frames
                            .iter()
                            .map(|frame| frame.step)
                            .collect::<Vec<_>>(),
                        expected_regular
                    );
                }
                if regular_period.is_some() {
                    let (file, key) = match storage {
                        FieldArtifactStorage::Json => ("fields/u/step_000005.json", "/layout/explicit_node_indices"),
                        FieldArtifactStorage::Zarr => ("fields/u.zarr/.zattrs", "/mech_node_indices"),
                    };
                    let meta: serde_json::Value = serde_json::from_slice(&fs::read(output.path().join(file)).unwrap()).unwrap();
                    assert_eq!(meta.pointer(key), Some(&serde_json::json!([6, 2])));
                }
                let root = recording.path().join("state.zarr");
                let index = crate::autosave_zarr::read_logical_index(&root).unwrap();
                let mut steps = vec![];
                for row in index {
                    let StageSampleCoordinate::AcceptedStep { accepted_step: k } = row.coordinate
                    else {
                        panic!("expected accepted step")
                    };
                    steps.push(k);
                    // The reference names a row; one chunk file holds several rows.
                    let (array, sample) = row.payload_ref.rsplit_once('/').unwrap();
                    let sample: usize = sample.parse().unwrap();
                    let meta: serde_json::Value = serde_json::from_slice(
                        &fs::read(root.join(array).join(".zarray")).unwrap(),
                    )
                    .unwrap();
                    let [rows, width] =
                        serde_json::from_value::<[usize; 2]>(meta["chunks"].clone()).unwrap();
                    let bytes =
                        fs::read(root.join(array).join(format!("{}.0", sample / rows))).unwrap();
                    let row_bytes = width * 8;
                    let values: Vec<_> = bytes[sample % rows * row_bytes..][..row_bytes]
                        .chunks_exact(8)
                        .map(|b| f64::from_le_bytes(b.try_into().unwrap()))
                        .collect();
                    let order = match storage {
                        FieldArtifactStorage::Json => [0, 1, 2, 3, 4, 5],
                        FieldArtifactStorage::Zarr => [0, 3, 1, 4, 2, 5],
                    };
                    assert_eq!(values, order.map(|i| (10 * k + i) as f64));
                }
                assert_eq!(steps, [0, 2, 4, 5]);
            }
        }
    }

    #[test]
    fn failed_run_provenance_is_durable_without_success_finish() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-failed-run-provenance-{}-{unique}",
            std::process::id()
        ));
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "failed-fdm-gpu-run".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let pipeline = ArtifactPipeline::start(output_dir.clone(), context, 2)
            .expect("start artifact pipeline");
        let mut provenance = ExecutionProvenance {
            execution_engine: "cuda_fdm".into(),
            precision: "double".into(),
            ..ExecutionProvenance::default()
        };
        provenance.fdm_gpu_execution_receipt = Some(
            crate::types::FdmGpuExecutionReceipt::strict_unvalidated("double"),
        );
        let mut recorder = ArtifactRecorder::streaming(provenance, pipeline.sender());
        let primary = RunError {
            message: "injected failure after create/step".into(),
        };

        recorder
            .publish_failed_run_provenance(&primary)
            .expect("failed-run provenance publication");
        drop(recorder);
        drop(pipeline);

        let document: serde_json::Value = serde_json::from_slice(
            &fs::read(output_dir.join("failed-run-provenance.v1.json"))
                .expect("durable failed-run provenance"),
        )
        .expect("valid failed-run provenance JSON");
        assert_eq!(
            document["schema_version"],
            "fullmag_failed_run_provenance.v1"
        );
        assert_eq!(document["primary_error"], primary.message);
        assert_eq!(
            document["execution_provenance"]["fdm_gpu_execution_receipt"]["validation_state"],
            "unvalidated"
        );
        for success_marker in ["metadata.json", "manifest.json", "run-result.json"] {
            assert!(
                !output_dir.join(success_marker).exists(),
                "failed-run publication must not create {success_marker}"
            );
        }
        fs::remove_dir_all(output_dir).expect("remove failed-run fixture");
    }

    fn isolated_pipeline_sender(
        tx: SyncSender<ArtifactJob>,
        initial_depth: usize,
    ) -> ArtifactPipelineSender {
        ArtifactPipelineSender {
            solver_recovery: None,
            #[cfg(any(feature = "fem-native", test))]
            stream_solver_steps: false,
            tx,
            queue_depth: Arc::new(AtomicUsize::new(initial_depth)),
            diagnostics: Arc::new(ArtifactPipelineDiagnosticsState::default()),
            physics_execution_context: None,
            has_physical_time_stage_autosave_table: false,
            accepted_step_fields: Arc::new(Vec::new()),
            #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
            accepted_step_table_every: None,
            scalars_schema: ScalarsCsvSchema::default(),
            vortex_tracker_params: None,
            #[cfg(feature = "fem-native")]
            thermal_spectrum_request: None,
        }
    }

    #[cfg(any(feature = "cuda", feature = "fem-gpu"))]
    #[test]
    fn accepted_step_table_cadence_is_detected_without_field_schedules() {
        let (tx, _rx) = std::sync::mpsc::sync_channel(1);
        let mut sender = isolated_pipeline_sender(tx, 0);
        sender.accepted_step_table_every = Some(10);
        assert!(sender.has_accepted_step_autosave_schedules());
        assert!(!sender.has_physical_time_stage_autosave_table());

        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        recorder.accepted_step_table_every = Some(10);
        assert!(recorder.has_accepted_step_table());
        assert!(recorder.accepted_step_table_due(0));
        assert!(!recorder.accepted_step_table_due(9));
        assert!(recorder.accepted_step_table_due(10));
        assert!(recorder.accepted_step_table_due(20));
        assert!(!recorder.accepted_step_table_due(271));
    }

    fn terminal_attempt_batch(target_step: u64) -> CpuAdaptiveAttemptBatch {
        CpuAdaptiveAttemptBatch::new(
            &[AdaptiveAttemptRecord {
                controller_policy_version: fullmag_engine::FDM_ADAPTIVE_CONTROLLER_POLICY_VERSION,
                attempt: 1,
                dt_attempt: 1e-12,
                normalized_error: 2.0,
                decision: AdaptiveAttemptDecision::Failed,
                reason: AdaptiveAttemptReason::DtMinExhausted,
                dt_next: 1e-12,
                rhs_evals: 4,
            }],
            target_step,
            0.0,
            false,
            2,
        )
    }

    #[test]
    fn terminal_attempt_full_queue_timeout_rolls_back_depth() {
        let (tx, receiver) = mpsc::sync_channel(1);
        tx.send(ArtifactJob::Shutdown).expect("fill test queue");
        let sender = isolated_pipeline_sender(tx, 1);
        let error = sender
            .publish_terminal_cpu_adaptive_attempts_with_timeout(
                terminal_attempt_batch(1),
                Duration::from_millis(25),
            )
            .expect_err("full queue must time out");
        assert!(error.message.contains("timed out enqueueing"));
        assert_eq!(sender.queue_depth.load(Ordering::Relaxed), 1);
        assert_eq!(
            sender
                .diagnostics
                .current_queue_depth
                .load(Ordering::Relaxed),
            1
        );
        drop(receiver);
    }

    #[test]
    fn terminal_attempt_disconnected_queue_rolls_back_depth() {
        let (tx, receiver) = mpsc::sync_channel(1);
        drop(receiver);
        let sender = isolated_pipeline_sender(tx, 0);
        let error = sender
            .publish_terminal_cpu_adaptive_attempts_with_timeout(
                terminal_attempt_batch(1),
                Duration::from_millis(25),
            )
            .expect_err("disconnected queue must fail");
        assert!(error
            .message
            .contains("before terminal solver attempts were queued"));
        assert_eq!(sender.queue_depth.load(Ordering::Relaxed), 0);
        assert_eq!(
            sender
                .diagnostics
                .current_queue_depth
                .load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn terminal_attempt_stalled_ack_uses_remaining_deadline() {
        let (tx, receiver) = mpsc::sync_channel(1);
        let sender = isolated_pipeline_sender(tx, 0);
        let stalled = thread::spawn(move || {
            let job = receiver.recv().expect("receive terminal attempt job");
            thread::sleep(Duration::from_millis(75));
            drop(job);
        });
        let error = sender
            .publish_terminal_cpu_adaptive_attempts_with_timeout(
                terminal_attempt_batch(1),
                Duration::from_millis(25),
            )
            .expect_err("stalled acknowledgement must time out");
        assert!(error
            .message
            .contains("waiting for terminal solver attempts"));
        stalled.join().expect("stalled receiver exits");
    }

    #[test]
    fn fem_trace_keeps_one_mutable_step_and_the_first_timing_samples() {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut sender = isolated_pipeline_sender(tx, 0);
        sender.stream_solver_steps = true;
        let mut recorder = ArtifactRecorder::streaming(ExecutionProvenance::default(), sender);
        let mut output = Vec::new();
        for step in 1..=512 {
            let stats = StepStats {
                step,
                backend_create_wall_time_ns: if step == 2 { 10 } else { 0 },
                demag_solver_apply_wall_time_ns: if step >= 4 { 25 } else { 0 },
                ..StepStats::default()
            };
            recorder.record_fem_step(stats, &mut output).unwrap();
            assert!(output.len() <= 4);
            assert_eq!(recorder.solver_steps.len(), 1);
            if step > 1 {
                let ArtifactJob::SolverStep(previous) = rx.try_recv().unwrap() else {
                    panic!("expected an accepted step");
                };
                assert_eq!(previous.step, step - 1);
            }
        }
        let kept: Vec<_> = output.iter().map(|row| row.step).collect();
        assert_eq!(kept, [1, 2, 4, 512]);
        let mut last = recorder.take_solver_steps().pop().unwrap();
        last.finalization_wall_time_ns = 211;
        recorder
            .solver_trace_sender()
            .unwrap()
            .send_solver_step(last)
            .unwrap();
        let ArtifactJob::SolverStep(final_step) = rx.try_recv().unwrap() else {
            panic!("expected the corrected final step");
        };
        assert_eq!(final_step.step, 512);
        assert_eq!(final_step.finalization_wall_time_ns, 211);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn full_history_consumers_keep_the_fem_output_and_diagnostics() {
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        let mut output = Vec::new();
        for step in 1..=9 {
            recorder
                .record_fem_step(
                    StepStats {
                        step,
                        ..Default::default()
                    },
                    &mut output,
                )
                .unwrap();
        }
        assert_eq!(output.len(), 9);
        assert_eq!(recorder.take_solver_steps().len(), 9);
    }

    #[test]
    fn recorder_materializes_multiple_adaptive_batches_in_step_order() {
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        for step in 1..=2 {
            recorder.record_cpu_adaptive_attempts(terminal_attempt_batch(step));
            recorder.record_solver_step(&StepStats {
                step,
                time: step as f64 * 1e-12,
                dt: 1e-12,
                ..StepStats::default()
            });
        }

        let steps = recorder.take_solver_steps();

        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].solver_attempts[0].target_step, 1);
        assert_eq!(steps[1].solver_attempts[0].target_step, 2);
        assert_eq!(steps[0].solver_attempts[0].decision, "failed");
        assert_eq!(steps[1].solver_attempts[0].reason, "dt_min_exhausted");
    }

    #[test]
    #[should_panic(expected = "no matching accepted solver step")]
    fn recorder_rejects_unmatched_adaptive_batch_in_release_visible_path() {
        let mut recorder = ArtifactRecorder::in_memory(ExecutionProvenance::default());
        recorder.record_cpu_adaptive_attempts(terminal_attempt_batch(2));
        recorder.record_solver_step(&StepStats {
            step: 1,
            ..StepStats::default()
        });

        let _ = recorder.take_solver_steps();
    }

    #[test]
    fn failed_run_provenance_full_queue_obeys_one_bounded_deadline() {
        let (tx, receiver) = mpsc::sync_channel(1);
        tx.send(ArtifactJob::Shutdown).expect("fill test queue");
        let sender = isolated_pipeline_sender(tx, 1);
        let deadline = Duration::from_millis(25);
        let started = std::time::Instant::now();
        let error = sender
            .publish_failed_run_provenance_with_timeout(
                ExecutionProvenance::default(),
                "primary".into(),
                deadline,
            )
            .expect_err("full queue must time out without blocking forever");
        assert!(error.message.contains("timed out"));
        assert!(started.elapsed() < Duration::from_millis(250));
        drop(receiver);
    }

    #[test]
    fn failed_run_provenance_disconnected_queue_returns_immediately() {
        let (tx, receiver) = mpsc::sync_channel(1);
        drop(receiver);
        let sender = isolated_pipeline_sender(tx, 0);
        let started = std::time::Instant::now();
        let error = sender
            .publish_failed_run_provenance_with_timeout(
                ExecutionProvenance::default(),
                "primary".into(),
                Duration::from_millis(100),
            )
            .expect_err("disconnected queue must fail");
        assert!(error.message.contains("unavailable"));
        assert!(started.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn provenance_update_reports_a_disconnected_writer() {
        let (tx, receiver) = mpsc::sync_channel(1);
        drop(receiver);
        let sender = isolated_pipeline_sender(tx, 0);
        let error = sender
            .update_provenance(ExecutionProvenance::default())
            .expect_err("disconnected writer must fail");
        assert!(error
            .message
            .contains("artifact writer stopped before provenance update was queued"));
    }

    #[test]
    fn terminal_provenance_accepts_acknowledgement_after_slow_writer_drain() {
        let (tx, receiver) = mpsc::sync_channel(1);
        let sender = isolated_pipeline_sender(tx, 0);
        let producer =
            thread::spawn(move || sender.update_provenance(ExecutionProvenance::default()));
        let job = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("receive terminal provenance update");
        let ArtifactJob::UpdateProvenance {
            acknowledgement, ..
        } = job
        else {
            panic!("expected terminal provenance update");
        };

        // Simulate storage completing successfully past the old 10-second limit.
        thread::sleep(Duration::from_millis(10_100));
        let _ = acknowledgement.send(Ok(()));
        producer
            .join()
            .expect("producer exits after the writer acknowledgement")
            .expect("successful write must complete the terminal provenance update");
    }

    #[test]
    fn provenance_update_reports_a_write_failure() {
        let (tx, receiver) = mpsc::sync_channel(1);
        let sender = isolated_pipeline_sender(tx, 0);
        let producer =
            thread::spawn(move || sender.update_provenance(ExecutionProvenance::default()));
        let job = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("receive terminal provenance update");
        let ArtifactJob::UpdateProvenance {
            acknowledgement, ..
        } = job
        else {
            panic!("expected terminal provenance update");
        };
        let write_error = "failed to sync Zarr table metadata";
        acknowledgement
            .send(Err(write_error.into()))
            .expect("send writer failure");

        let error = producer
            .join()
            .expect("producer exits after the writer acknowledgement")
            .expect_err("writer failure must fail the terminal provenance update");
        assert_eq!(error.message, write_error);
    }

    #[test]
    fn recorder_streams_transport_scalar_vector_and_tensor_fields() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-transport-streaming-{}-{unique}",
            std::process::id()
        ));
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "transport".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fem", "node_count": 2}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let mut pipeline = ArtifactPipeline::start(output_dir.clone(), context, 2)
            .expect("start artifact pipeline");
        let mut recorder = ArtifactRecorder::streaming(
            ExecutionProvenance {
                execution_engine: "fem_cpu_native".into(),
                precision: "double".into(),
                ..ExecutionProvenance::default()
            },
            pipeline.sender(),
        );
        for (name, components, order, values, revision) in [
            ("V_electric", 1, "scalar", vec![1.0, 0.0], 1),
            ("J_charge", 3, "xyz", vec![1.0; 6], 2),
            ("spin_current_tensor", 9, "row_major_Q_ia", vec![1.0; 18], 3),
        ] {
            recorder
                .record_field_snapshot(
                    FieldSnapshot::new(
                        name,
                        0,
                        0.0,
                        0.0,
                        components,
                        order,
                        "node",
                        "transport_module:spin:full_solve_domain",
                        revision,
                        values,
                    )
                    .expect("valid transport snapshot"),
                )
                .expect("enqueue transport snapshot");
        }
        assert_eq!(recorder.finish().1, 3);
        let summary = pipeline.finish().expect("finish artifact pipeline");
        assert_eq!(summary.field_snapshots_written, 3);
        for (name, components, unit) in [
            ("V_electric", 1, "V"),
            ("J_charge", 3, "A/m^2"),
            ("spin_current_tensor", 9, "A/m^2"),
        ] {
            let bytes = fs::read(
                output_dir
                    .join("fields")
                    .join(name)
                    .join("step_000000.json"),
            )
            .expect("streamed transport field");
            let payload: serde_json::Value =
                serde_json::from_slice(&bytes).expect("transport field JSON");
            assert_eq!(payload["component_count"], components);
            assert_eq!(payload["unit"], unit);
        }
        fs::remove_dir_all(output_dir).expect("remove transport artifact fixture");
    }

    #[test]
    fn regular_zarr_metadata_batches_samples_and_publishes_frame_index_after_shapes() {
        let output = tempfile::tempdir().expect("temporary run output");
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "zarr-metadata-batch".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "cell_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let info = NativeVectorSnapshotInfo {
            cell_count: 1,
            component_count: 1,
            scalar_bytes: std::mem::size_of::<f64>(),
            scalar_type: NativeSnapshotScalarType::F64,
        };
        let mut writers = HashMap::new();
        ZarrFieldSeriesWriter::get_or_open(
            &mut writers,
            &output.path().join("fields"),
            &context,
            &ExecutionProvenance::default(),
            "m",
            info,
            "scalar",
            "cell",
            "full",
        )
        .expect("open regular field store");
        let mut frames_index = crate::frames_index::FramesIndexWriter::new(output.path(), None);
        let mut metadata_batch = ZarrFieldMetadataBatch::default();
        let start = Instant::now();

        for (step, value) in [(0, 1.0), (1, 2.0)] {
            let snapshot = FieldSnapshot::new(
                "m",
                step,
                step as f64,
                1.0,
                1,
                "scalar",
                "cell",
                "full",
                step + 1,
                vec![value],
            )
            .expect("valid scalar field snapshot");
            writers
                .get_mut("m")
                .expect("open field writer")
                .append_field_snapshot(&snapshot)
                .expect("append sample payload");
            frames_index
                .record_buffered(
                    "m",
                    step,
                    snapshot.time,
                    crate::frames_index::snapshot_relative_path("m", step, false),
                    None,
                )
                .expect("buffer frame entry");
            metadata_batch.record_sample();
            let now = start + Duration::from_secs(u64::from(step));
            metadata_batch
                .flush_if_due(&mut writers, &mut frames_index, now, false)
                .expect("flush due metadata");
        }

        let field = output.path().join("fields/m.zarr");
        let held_shape: serde_json::Value =
            serde_json::from_slice(&fs::read(field.join(".zarray")).unwrap()).unwrap();
        assert_eq!(held_shape["shape"], serde_json::json!([1, 1, 1]));
        assert!(field.join("1.0.0").exists(), "second payload is already written");
        let held_frames: crate::frames_index::FramesIndexDocument = serde_json::from_slice(
            &fs::read(output.path().join("frames.json")).expect("first frame publication"),
        )
        .unwrap();
        assert_eq!(held_frames.frames.len(), 1);

        metadata_batch
            .flush_if_due(
                &mut writers,
                &mut frames_index,
                start + ZARR_FIELD_METADATA_FLUSH_INTERVAL,
                false,
            )
            .expect("age deadline publishes pending samples");
        let published_shape: serde_json::Value =
            serde_json::from_slice(&fs::read(field.join(".zarray")).unwrap()).unwrap();
        assert_eq!(published_shape["shape"], serde_json::json!([2, 1, 1]));
        let samples = fs::read_to_string(field.join("samples.csv")).unwrap();
        assert_eq!(samples.lines().count(), 3, "header plus two ordered samples");
        let frames: crate::frames_index::FramesIndexDocument = serde_json::from_slice(
            &fs::read(output.path().join("frames.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(frames.frames.len(), 2);
        assert_eq!(frames.frames[0].step, 0);
        assert_eq!(frames.frames[1].step, 1);
    }

    #[test]
    fn zarr_field_sample_indexes_survive_interleaved_buffer_flushes() {
        let output = tempfile::tempdir().expect("temporary run output");
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "zarr-sample-index".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "grid": [1, 1, 1]}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        // Each index must cross the BufWriter capacity: for shorter runs a final
        // flush can mask truncation caused by re-opening an active series.
        const STEPS: u64 = 513;
        let series = [("m", 1), ("H_eff", 2)];
        let (tx, rx) = mpsc::channel();
        for step in 0..STEPS {
            for (name, stride) in series {
                if step % stride == 0 {
                    let snapshot = FieldSnapshot::new(
                        name,
                        step,
                        step as f64,
                        1.0,
                        3,
                        "xyz",
                        "sample",
                        "full",
                        step + 1,
                        vec![step as f64, 0.0, 0.0],
                    )
                    .expect("valid snapshot");
                    tx.send(ArtifactJob::FieldSnapshot {
                        targets: FieldSampleTargets::RegularAndStage,
                        schedule_time_s: snapshot.time,
                        snapshot,
                        provenance: ExecutionProvenance::default(),
                    })
                    .expect("queue field snapshot");
                }
            }
        }
        drop(tx);
        writer_loop(
            output.path(),
            output.path(),
            context,
            rx,
            Arc::default(),
            Arc::default(),
            None,
            FieldArtifactStorage::Zarr,
            None,
            ScalarsCsvSchema::default(),
            BTreeSet::new(),
        )
        .expect("drain field snapshots");

        for (name, stride) in series {
            let dir = output.path().join("fields").join(format!("{name}.zarr"));
            let csv = fs::read_to_string(dir.join("samples.csv")).unwrap();
            let mut rows = csv.lines();
            assert_eq!(
                rows.next(),
                Some("sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count")
            );
            let shape: serde_json::Value =
                serde_json::from_slice(&fs::read(dir.join(".zarray")).unwrap()).unwrap();
            let count = STEPS.div_ceil(stride);
            assert_eq!(shape["shape"], serde_json::json!([count, 3, 1]));
            for sample in 0..count {
                let step = sample * stride;
                let chunk = format!("{sample}.0.0");
                let expected = format!(
                    "{sample},{step},{:.15e},{:.15e},{chunk},<f8,8,1",
                    step as f64, 1.0
                );
                assert_eq!(
                    rows.next(),
                    Some(expected.as_str()),
                    "{name} sample {sample}"
                );
                let bytes = fs::read(dir.join(chunk)).unwrap();
                assert_eq!(bytes.len(), 24);
                assert_eq!(&bytes[..8], &(step as f64).to_le_bytes());
            }
            assert_eq!(rows.next(), None);
        }
    }

    #[cfg(feature = "cuda")]
    #[test]
    fn zarr_writer_preserves_regular_transport_snapshot_shape_and_soa_order() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let fields_dir = std::env::temp_dir().join(format!(
            "fullmag-transport-zarr-{}-{unique}",
            std::process::id()
        ));
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "transport-zarr".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "grid": [2, 1, 1]}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let info = NativeVectorSnapshotInfo {
            cell_count: 2,
            component_count: 3,
            scalar_bytes: 8,
            scalar_type: NativeSnapshotScalarType::F64,
        };
        let mut writers = HashMap::new();
        let writer = ZarrFieldSeriesWriter::get_or_open(
            &mut writers,
            &fields_dir,
            &context,
            &ExecutionProvenance::default(),
            "J_charge",
            info,
            "xyz",
            "sample",
            "full",
        )
        .expect("open Zarr writer");
        let snapshot = FieldSnapshot::new(
            "J_charge",
            4,
            2.0e-12,
            5.0e-15,
            3,
            "xyz",
            "sample",
            "full",
            5,
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
        )
        .expect("valid snapshot");
        writer
            .append_field_snapshot(&snapshot)
            .expect("append regular snapshot");
        writer.samples_writer.flush().expect("flush sample index");

        let payload = fs::read(fields_dir.join("J_charge.zarr/0.0.0")).expect("read chunk");
        let values = payload
            .chunks_exact(8)
            .map(|chunk| f64::from_le_bytes(chunk.try_into().expect("f64 chunk")))
            .collect::<Vec<_>>();
        assert_eq!(values, vec![1.0, 4.0, 2.0, 5.0, 3.0, 6.0]);
        let zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(fields_dir.join("J_charge.zarr/.zattrs")).expect("read zattrs"),
        )
        .expect("decode zattrs");
        assert_eq!(zattrs["storage_layout"], "soa_component_major");
        assert_eq!(
            zattrs["component_order"],
            serde_json::json!(["x", "y", "z"])
        );
        drop(writers);
        fs::remove_dir_all(fields_dir).expect("remove Zarr fixture");
    }

    #[test]
    fn streaming_field_metadata_captures_exact_ids_after_owner_observation() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-exact-physics-streaming-{}-{unique}",
            std::process::id()
        ));
        let field_context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "exact-physics-streaming".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "grid": [1, 1, 1]}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let execution_context =
            crate::physics_graph_execution::PhysicsGraphExecutionContext::from_exact_ids_for_test(
                ["torque:strip"],
            );
        let mut pipeline = ArtifactPipeline::start_with_physics_execution_context(
            output_dir.clone(),
            field_context,
            2,
            execution_context,
        )
        .expect("start artifact pipeline");
        let mut recorder =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());

        recorder.observe_physics_execution();
        recorder
            .record_field_snapshot(
                FieldSnapshot::new(
                    "m",
                    1,
                    1.0e-13,
                    1.0e-13,
                    3,
                    "xyz",
                    "cell",
                    "full",
                    1,
                    vec![1.0, 0.0, 0.0],
                )
                .expect("valid field snapshot"),
            )
            .expect("enqueue field snapshot");
        let (_, _, provenance) = recorder.finish();
        assert_eq!(provenance.executed_physics_module_ids, vec!["torque:strip"]);
        pipeline.finish().expect("finish artifact pipeline");

        let bytes = fs::read(output_dir.join("fields/m/step_000001.json"))
            .expect("streamed field metadata");
        let payload: serde_json::Value =
            serde_json::from_slice(&bytes).expect("field artifact JSON");
        assert_eq!(
            payload["provenance"]["executed_physics_module_ids"],
            serde_json::json!(["torque:strip"])
        );
        let request = || crate::types::ExecutionRequestProvenance {
            backend: "fdm".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
        };
        let resolution = crate::types::FinalExecutionResolutionProvenance {
            authored_request: request(),
            effective_request: request(),
            resolved_execution: request(),
            resolution_mode: "exact".into(),
            fallback_occurred: false,
            fallback_reason: None,
        };
        crate::artifacts::finalize_streamed_artifact_provenance(&output_dir, &resolution)
            .expect("finalize streamed execution provenance");
        let finalized: serde_json::Value = serde_json::from_slice(
            &fs::read(output_dir.join("fields/m/step_000001.json"))
                .expect("read finalized field metadata"),
        )
        .expect("decode finalized field artifact");
        assert_eq!(
            finalized["provenance"]["execution_resolution"],
            serde_json::to_value(resolution).expect("serialize execution resolution")
        );
        fs::remove_dir_all(output_dir).expect("remove exact physics fixture");
    }

    fn physical_field_autosave_config(period: f64) -> StageAutosavePipelineConfig {
        StageAutosavePipelineConfig {
            stage_id: "run".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Continuous,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: None,
                fields: vec![fullmag_ir::FieldAutosaveIR {
                    kind: "field_autosave".into(),
                    quantity: "m".into(),
                    every_seconds: Some(period),
                    sample_period_policy: None,
                    every_steps: None,
                }],
            },
        }
    }

    #[test]
    fn physical_table_includes_the_last_accepted_time_once() {
        let period = 60e-12;
        for off_cadence in [false, true] {
            let output = tempfile::tempdir().unwrap();
            let mut config = physical_field_autosave_config(period);
            config.policy.fields.clear();
            config.policy.table = Some(fullmag_ir::TableAutosaveIR {
                kind: "table_autosave".into(),
                table_id: "default".into(),
                sample_period_s: Some(period),
                sample_period_policy: None,
                resolved_sample_period_s: None,
                every_steps: None,
                quantities: vec!["step".into()],
                expressions: Vec::new(),
            });
            let mut runtime = StageAutosaveRuntime::new(output.path(), config, None).unwrap();
            let mut expected: Vec<_> = (0..=66).map(|k| k as f64 * period).collect();
            if off_cadence {
                expected.push(4e-9);
            }
            for (step, &time) in expected.iter().enumerate() {
                runtime.append_scalar(&StepStats {
                    step: step as u64,
                    time,
                    ..StepStats::default()
                }).unwrap();
            }
            runtime.finish().unwrap();
            let index = crate::autosave_zarr::read_logical_index(
                &output.path().join("state.zarr"),
            ).unwrap();
            assert_eq!(index.len(), expected.len());
            for (row, time) in index.iter().zip(expected) {
                let StageSampleCoordinate::PhysicalTime { time_s } = row.coordinate else {
                    panic!("expected physical time, got {:?}", row.coordinate);
                };
                assert!(crate::time_events::same_physical_time(time_s, time));
            }
        }
    }

    #[test]
    fn field_autosave_preserves_snapshots_admitted_by_the_output_clock() {
        let output = tempfile::tempdir().expect("temporary field autosave");
        let period = 10e-12;
        let tolerance = crate::schedules::OUTPUT_TIME_TOLERANCE;
        let mut runtime = StageAutosaveRuntime::new(output.path(), physical_field_autosave_config(period), None)
            .expect("start autosave");
        let dt = 0.4e-12;
        let early = period - 2.0 * tolerance;
        let admitted = period - 0.5 * tolerance;
        assert!(!crate::schedules::is_due(early, period));
        assert!(crate::schedules::is_due(admitted, period));
        for (step, time) in [
            (1, dt),
            (24, early),
            (25, admitted),
            (25, admitted),
            (50, 2.0 * period),
        ] {
            runtime
                .append_field_values("m", step, time, dt, time, &[0.0, 0.0, 1.0])
                .expect("record field snapshot");
        }
        runtime.finish().expect("finish field autosave");
        let index = fs::read_to_string(output.path().join("state.zarr/continuous/index.jsonl"))
            .expect("read exported frame index");
        let times: Vec<f64> = index
            .lines()
            .map(|line| {
                let row: serde_json::Value = serde_json::from_str(line).expect("decode index row");
                row["coordinate"]["time_s"].as_f64().expect("field time")
            })
            .collect();
        assert_eq!(times.len(), 3);
        for (actual, expected) in times.iter().zip([dt, admitted, 2.0 * period]) {
            assert!((actual - expected).abs() <= period * 1e-14);
        }
    }

    #[test]
    fn only_copy_keeps_the_final_sample_off_the_cadence() {
        let output = tempfile::tempdir().expect("temporary field autosave");
        let period = 10e-12;
        let mut runtime = StageAutosaveRuntime::new(output.path(), physical_field_autosave_config(period), None)
            .expect("start autosave");
        // The producer already applied the cadence; the last state repeats step 3.
        for (step, time) in [(0, 0.0), (1, period), (3, 1.3 * period), (3, 1.3 * period)] {
            runtime.keep_every_sample("m");
            runtime
                .append_field_values("m", step, time, 1e-12, time, &[0.0, 0.0, 1.0])
                .expect("record field snapshot");
        }
        runtime.finish().expect("finish field autosave");
        let index = fs::read_to_string(output.path().join("state.zarr/continuous/index.jsonl"))
            .expect("read frame index");
        assert_eq!(index.lines().count(), 3);
    }

    #[test]
    fn a_resumed_stage_autosave_field_waits_for_the_next_tick() {
        let period = 8e-12;
        // The first segment stored the sample at 168 ps before it paused there.
        for (start, expected) in [(166.5e-12, vec![168e-12, 176e-12]), (168e-12, vec![176e-12])] {
            let output = tempfile::tempdir().unwrap();
            let recording = tempfile::tempdir().unwrap();
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "resumed-field-clock".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fdm", "grid_cells": [1, 1, 1]}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
                output.path().into(),
                recording.path().into(),
                context,
                2,
                Some(physical_field_autosave_config(period)),
                None,
                Some("run".into()),
                FieldArtifactStorage::Json,
            )
            .unwrap();
            let mut recorder =
                ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
            let clock = FieldScheduleClock::Fem {
                origin: 0.0, offset: 0.0, end: 180e-12, resumed_at: Some(start),
            };
            recorder.start_field_schedule(start, clock).unwrap();
            let samples = [(0, start), (1, start + 0.5e-12), (3, 168e-12), (19, 176e-12)];
            for (step, time) in samples {
                // 168 ps lies in the past of the second case.
                if step == 3 && start == 168e-12 {
                    continue;
                }
                let snapshot = FieldSnapshot::new(
                    "m", step, time, 0.5e-12, 3, "xyz", "sample", "full",
                    step + 1, vec![0.0, 0.0, 1.0],
                )
                .unwrap();
                recorder.record_field_snapshot(snapshot).unwrap();
            }
            drop(recorder);
            pipeline.finish().unwrap();
            let index = fs::read_to_string(recording.path().join("state.zarr/continuous/index.jsonl"))
                .unwrap();
            let times: Vec<f64> = index
                .lines()
                .map(|line| {
                    let row: serde_json::Value = serde_json::from_str(line).unwrap();
                    row["coordinate"]["time_s"].as_f64().unwrap()
                })
                .collect();
            assert_eq!(times.len(), expected.len(), "{times:?}");
            for (time, tick) in times.iter().zip(&expected) {
                assert!((time - tick).abs() < 1e-24, "{time} {tick}");
            }
        }
    }

    #[test]
    fn duplicate_mechanical_initial_field_does_not_consume_the_next_deadline() {
        let output = tempfile::tempdir().expect("temporary field autosave");
        let period = 1e-18;
        let mut runtime = StageAutosaveRuntime::new(output.path(), physical_field_autosave_config(period), None)
            .expect("start autosave");
        runtime.field_clock = FieldScheduleClock::Mechanics(0.0);
        for (step, time) in [(0, 0.0), (0, 0.0), (1, period), (1, period)] {
            runtime
                .append_field_values("m", step, time, period, time, &[0.0, 0.0, 1.0])
                .expect("write mechanical field");
        }
        runtime.finish().expect("finish field recording");
        let index = fs::read_to_string(output.path().join("state.zarr/continuous/index.jsonl"))
            .expect("read field index");
        let times: Vec<_> = index.lines().map(|line| {
            let row: serde_json::Value = serde_json::from_str(line).expect("decode index row");
            row["coordinate"]["time_s"].as_f64().expect("physical time")
        }).collect();
        assert_eq!(times, [0.0, period]);
    }

    #[test]
    fn field_autosave_filters_on_the_producer_clock_and_publishes_physical_time() {
        let period = 10e-12;
        let tolerance = crate::schedules::OUTPUT_TIME_TOLERANCE;
        let origin = period - 0.75 * tolerance;
        let early = period - 2.0 * tolerance;
        let due = period - 0.5 * tolerance;
        for (storage, absolute_clock) in [
            (FieldArtifactStorage::Json, None),
            (FieldArtifactStorage::Zarr, None),
            (FieldArtifactStorage::Json, Some(FieldScheduleClock::Solver)),
            (FieldArtifactStorage::Zarr, Some(FieldScheduleClock::Solver)),
            (FieldArtifactStorage::Json, Some(FieldScheduleClock::Mechanics(origin))),
            (FieldArtifactStorage::Zarr, Some(FieldScheduleClock::Mechanics(origin))),
            (FieldArtifactStorage::Zarr, Some(FieldScheduleClock::Fem { origin, offset: 0.0, end: origin + 2.0 * period, resumed_at: None })),
        ] {
            let due = if matches!(absolute_clock, Some(FieldScheduleClock::Mechanics(_) | FieldScheduleClock::Fem { .. })) {
                period
            } else {
                due
            };
            let output = tempfile::tempdir().expect("temporary field output");
            let recording = tempfile::tempdir().expect("temporary stage recording");
            let context = FieldArtifactContext {
                snapshot_owner: None,
                problem_name: "offset-field-clock".into(),
                ir_version: "v0".into(),
                source_hash: None,
                execution_mode: fullmag_ir::ExecutionMode::Strict,
                layout: serde_json::json!({"kind": "fdm", "grid_cells": [1, 1, 1]}),
                magnetization_field_semantics: Ok(None),
                execution_resolution: None,
            };
            let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots_and_identity_and_field_storage(
                output.path().into(),
                recording.path().into(),
                context,
                2,
                Some(physical_field_autosave_config(period)),
                None,
                Some("run".into()),
                storage,
            )
            .expect("start field writer");
            let mut recorder =
                ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
            if let Some(clock) = absolute_clock {
                recorder.start_field_schedule(origin, clock).expect("initialize field schedule");
            }
            for (step, local) in [(0, 0.0), (24, early), (25, due), (50, 2.0 * period)] {
                let snapshot = FieldSnapshot::new(
                    "m", step, origin + local, 0.4e-12, 3, "xyz", "sample", "full",
                    step + 1, vec![0.0, 0.0, 1.0],
                )
                .expect("valid field");
                if absolute_clock.is_some() {
                    recorder.record_field_snapshot(snapshot)
                } else {
                    recorder.record_field_snapshot_at_schedule_time(local, snapshot)
                }
                .expect("enqueue field");
            }
            drop(recorder);
            let summary = pipeline.finish().expect("drain field writer");
            assert_eq!(
                summary.fem_output_clock,
                absolute_clock.filter(|clock| matches!(clock, FieldScheduleClock::Fem { .. })),
            );
            let index = fs::read_to_string(recording.path().join("state.zarr/continuous/index.jsonl"))
                .expect("read stage coordinates");
            let times: Vec<_> = index
                .lines()
                .map(|line| {
                    let row: serde_json::Value = serde_json::from_str(line).expect("decode index row");
                    row["coordinate"]["time_s"].as_f64().expect("physical time")
                })
                .collect();
            assert_eq!(times.len(), 3);
            for (time, local) in times.iter().zip([0.0, due, 2.0 * period]) {
                assert!((*time - (origin + local)).abs() < 1e-25);
            }
        }
    }

    #[test]
    fn initial_stage_autosave_table_scalar_does_not_write_legacy_scalar_trace() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-stage-autosave-t0-output-{}-{unique}",
            std::process::id()
        ));
        let autosave_root = std::env::temp_dir().join(format!(
            "fullmag-stage-autosave-t0-root-{}-{unique}",
            std::process::id()
        ));
        let field_context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "stage-autosave-t0".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fem", "node_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let stage_autosave = StageAutosavePipelineConfig {
            stage_id: "run".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Separate,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: Some(fullmag_ir::TableAutosaveIR {
                    kind: "table_autosave".into(),
                    table_id: "default".into(),
                    sample_period_s: Some(1.0e-12),
                    sample_period_policy: None,
                    resolved_sample_period_s: None,
                    every_steps: None,
                    quantities: vec!["step".into()],
                    expressions: Vec::new(),
                }),
                fields: Vec::new(),
            },
        };
        let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots(
            output_dir.clone(),
            autosave_root.clone(),
            field_context,
            2,
            Some(stage_autosave),
            None,
        )
        .expect("start artifact pipeline");
        let sender = pipeline.sender();
        assert!(sender.has_physical_time_stage_autosave_table());
        let mut recorder = ArtifactRecorder::streaming(ExecutionProvenance::default(), sender);
        recorder
            .record_stage_autosave_scalar(&StepStats {
                step: 0,
                time: 0.0,
                ..StepStats::default()
            })
            .expect("enqueue initial StageAutosave table row");

        let summary = pipeline.finish().expect("finish artifact pipeline");
        assert_eq!(summary.scalar_rows_written, 0);
        assert!(!output_dir.join("scalars.csv").exists());
        let stage_manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_run/manifest.json"))
                .expect("read StageAutosave stage manifest"),
        )
        .expect("decode StageAutosave stage manifest");
        assert_eq!(stage_manifest["table_sample_count"], 1);
        fs::remove_dir_all(output_dir).expect("remove t0 artifact output");
        fs::remove_dir_all(autosave_root).expect("remove t0 autosave output");
    }

    #[test]
    fn separate_stage_autosave_root_is_recorded_for_final_provenance() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-autosave-provenance-output-{}-{unique}",
            std::process::id()
        ));
        let autosave_root = std::env::temp_dir().join(format!(
            "fullmag-autosave-provenance-root-{}-{unique}",
            std::process::id()
        ));
        let field_context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "autosave-provenance".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm", "grid": [1, 1, 1]}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let stage_autosave = StageAutosavePipelineConfig {
            stage_id: "relax".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Separate,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: None,
                fields: vec![fullmag_ir::FieldAutosaveIR {
                    kind: "field_autosave".into(),
                    quantity: "m".into(),
                    every_seconds: None,
                    sample_period_policy: None,
                    every_steps: Some(1),
                }],
            },
        };
        let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots(
            output_dir.clone(),
            autosave_root.clone(),
            field_context,
            2,
            Some(stage_autosave),
            None,
        )
        .expect("start artifact pipeline");
        let mut recorder =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
        recorder
            .record_field_snapshot(
                FieldSnapshot::new(
                    "m",
                    1,
                    1.0e-13,
                    1.0e-13,
                    3,
                    "xyz",
                    "cell",
                    "full",
                    1,
                    vec![1.0, 0.0, 0.0],
                )
                .expect("valid field snapshot"),
            )
            .expect("enqueue field snapshot");
        let summary = pipeline.finish().expect("finish artifact pipeline");
        assert_eq!(summary.autosave_root, Some(autosave_root.clone()));

        let request = || crate::types::ExecutionRequestProvenance {
            backend: "fdm".into(),
            device: "cpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
        };
        let resolution = crate::types::FinalExecutionResolutionProvenance {
            authored_request: request(),
            effective_request: request(),
            resolved_execution: request(),
            resolution_mode: "exact".into(),
            fallback_occurred: false,
            fallback_reason: None,
        };
        crate::artifacts::finalize_stage_autosave_provenance(&autosave_root, &resolution)
            .expect("finalize separate stage autosave provenance");

        let root_zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/.zattrs")).expect("read root zattrs"),
        )
        .expect("decode root zattrs");
        let stage_manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/manifest.json"))
                .expect("read stage manifest"),
        )
        .expect("decode stage manifest");
        let field_zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/fields/m/.zattrs"))
                .expect("read field zattrs"),
        )
        .expect("decode field zattrs");
        let expected = serde_json::to_value(&resolution).expect("serialize resolution");
        assert_eq!(root_zattrs["provenance"]["execution_resolution"], expected);
        assert_eq!(
            stage_manifest["provenance"]["execution_resolution"],
            serde_json::to_value(&resolution).expect("serialize resolution")
        );
        assert_eq!(
            field_zattrs["provenance"]["execution_resolution"],
            serde_json::to_value(&resolution).expect("serialize resolution")
        );
        fs::remove_dir_all(output_dir).expect("remove autosave output fixture");
        fs::remove_dir_all(autosave_root).expect("remove autosave provenance fixture");
    }

    #[test]
    fn fdm_multilayer_terminal_provenance_is_preserved_across_zarr_metadata_updates() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-fdm-multilayer-provenance-output-{}-{unique}",
            std::process::id()
        ));
        let autosave_root = std::env::temp_dir().join(format!(
            "fullmag-fdm-multilayer-provenance-autosave-{}-{unique}",
            std::process::id()
        ));
        let field_context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "fdm-multilayer-provenance".into(),
            ir_version: "v0".into(),
            source_hash: Some("source-hash".into()),
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fdm_multilayer", "grid": [1, 1, 1]}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let stage_autosave = StageAutosavePipelineConfig {
            stage_id: "relax".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Separate,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: None,
                fields: vec![fullmag_ir::FieldAutosaveIR {
                    kind: "field_autosave".into(),
                    quantity: "m".into(),
                    every_seconds: None,
                    sample_period_policy: None,
                    every_steps: Some(1),
                }],
            },
        };
        let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots(
            output_dir.clone(),
            autosave_root.clone(),
            field_context.clone(),
            2,
            Some(stage_autosave),
            None,
        )
        .expect("start streaming FDM multilayer pipeline");
        let mut recorder = ArtifactRecorder::streaming(
            ExecutionProvenance {
                execution_engine: "cuda_native_multilayer_convolution".into(),
                precision: "double".into(),
                ..ExecutionProvenance::default()
            },
            pipeline.sender(),
        );
        recorder
            .record_field_snapshot(
                FieldSnapshot::new(
                    "m",
                    1,
                    1.0e-13,
                    1.0e-13,
                    3,
                    "xyz",
                    "cell",
                    "full",
                    1,
                    vec![1.0, 0.0, 0.0],
                )
                .expect("valid FDM multilayer snapshot"),
            )
            .expect("enqueue FDM multilayer snapshot");
        let initial_provenance = recorder.provenance_snapshot();
        recorder
            .replace_provenance_synchronously(initial_provenance)
            .expect("drain accepted snapshot before terminal provenance");

        let field_chunk = autosave_root.join("state.zarr/stages/stage_0000_relax/fields/m/0.0");
        let field_payload_before_terminal_update =
            fs::read(&field_chunk).expect("read accepted field payload");
        let terminal_provenance = ExecutionProvenance {
            execution_engine: "cuda_native_multilayer_convolution".into(),
            precision: "double".into(),
            demag_operator_kind: Some("native_multilayer_tensor_fft_newell".into()),
            fft_backend: Some("cuFFT".into()),
            requested_energy_minimizer: Some("projected_gradient_bb".into()),
            resolved_energy_minimizer: Some("projected_gradient_bb".into()),
            energy_minimizer_realization: Some("cuda_native_projected_gradient_bb".into()),
            requested_demag_realization: Some("native_multilayer_tensor_fft_newell".into()),
            resolved_demag_realization: Some("native_multilayer_tensor_fft_newell".into()),
            ..ExecutionProvenance::default()
        };
        recorder
            .replace_provenance_synchronously(terminal_provenance.clone())
            .expect("publish terminal FDM multilayer provenance to open stores");
        let request = || crate::types::ExecutionRequestProvenance {
            backend: "fdm".into(),
            device: "gpu".into(),
            precision: "double".into(),
            mode: "strict".into(),
        };
        let resolution = crate::types::FinalExecutionResolutionProvenance {
            authored_request: request(),
            effective_request: request(),
            resolved_execution: request(),
            resolution_mode: "exact".into(),
            fallback_occurred: false,
            fallback_reason: None,
        };
        let mut expected_provenance =
            crate::artifacts::artifact_provenance_json(&field_context, &terminal_provenance);
        expected_provenance["execution_resolution"] =
            serde_json::to_value(&resolution).expect("serialize execution resolution");
        drop(recorder);
        pipeline.finish().expect("finish streaming pipeline");
        crate::artifacts::finalize_stage_autosave_provenance(&autosave_root, &resolution)
            .expect("finalize stage autosave execution resolution");

        let root_zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/.zattrs")).expect("read root zattrs"),
        )
        .expect("decode root zattrs");
        let stage_manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/manifest.json"))
                .expect("read stage manifest"),
        )
        .expect("decode stage manifest");
        let field_zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/fields/m/.zattrs"))
                .expect("read field zattrs"),
        )
        .expect("decode field zattrs");
        for provenance in [
            &root_zattrs["provenance"],
            &stage_manifest["provenance"],
            &field_zattrs["provenance"],
        ] {
            assert_eq!(provenance, &expected_provenance);
            assert_eq!(
                provenance["execution_engine"],
                "cuda_native_multilayer_convolution"
            );
            assert_eq!(
                provenance["demag_operator_kind"],
                "native_multilayer_tensor_fft_newell"
            );
            assert_eq!(
                provenance["requested_energy_minimizer"],
                "projected_gradient_bb"
            );
            assert_eq!(
                provenance["resolved_demag_realization"],
                "native_multilayer_tensor_fft_newell"
            );
            assert_eq!(
                provenance["execution_resolution"],
                serde_json::to_value(&resolution).unwrap()
            );
            for key in [
                "built_at_utc",
                "git_commit",
                "worktree_state",
                "source_snapshot_sha256",
            ] {
                assert!(
                    provenance["build_identity"].get(key).is_some(),
                    "missing build_identity.{key}"
                );
            }
        }
        assert_eq!(
            fs::read(&field_chunk).expect("read field payload after provenance update"),
            field_payload_before_terminal_update,
            "provenance updates must not rewrite field payloads"
        );
        fs::remove_dir_all(output_dir).expect("remove FDM multilayer artifact output");
        fs::remove_dir_all(autosave_root).expect("remove FDM multilayer autosave output");
    }

    #[cfg(feature = "fem-gpu")]
    #[test]
    fn streaming_capture_writes_fem_gpu_receipt_to_field_zattrs() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let output_dir = std::env::temp_dir().join(format!(
            "fullmag-fem-receipt-stream-output-{}-{unique}",
            std::process::id()
        ));
        let autosave_root = std::env::temp_dir().join(format!(
            "fullmag-fem-receipt-stream-autosave-{}-{unique}",
            std::process::id()
        ));
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "fem-receipt-stream".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"kind": "fem", "node_count": 1}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let stage_autosave = StageAutosavePipelineConfig {
            stage_id: "relax".into(),
            mesh: None,
            target_domains: None,
            policy: fullmag_ir::StageAutosaveIR {
                kind: "stage_autosave".into(),
                target: "state".into(),
                layout: fullmag_ir::AutosaveLayoutIR::Separate,
                format: fullmag_ir::AutosaveFormatIR::Zarr,
                table: None,
                fields: vec![fullmag_ir::FieldAutosaveIR {
                    kind: "field_autosave".into(),
                    quantity: "m".into(),
                    every_seconds: None,
                    sample_period_policy: None,
                    every_steps: Some(1),
                }],
            },
        };
        let mut pipeline = ArtifactPipeline::start_with_stage_autosave_roots(
            output_dir.clone(),
            autosave_root.clone(),
            context.clone(),
            2,
            Some(stage_autosave),
            None,
        )
        .expect("start streaming pipeline");
        let mut recorder =
            ArtifactRecorder::streaming(ExecutionProvenance::default(), pipeline.sender());
        let receipt = crate::types::FemGpuExecutionReceipt {
            requested: "strict_device".into(),
            resolved: "device_resident".into(),
            executed: "cuda_fem".into(),
            execution_class: crate::types::FemGpuExecutionClass::DeviceResident,
            device_ordinal: 0,
            precision: "double".into(),
            integrator: "heun".into(),
            required_operator_mask: 0x3ff,
            resolved_device_operator_mask: 0x3ff,
            resolved_host_operator_mask: 0,
            resolved_unknown_operator_mask: 0,
            executed_device_operator_mask: 0x3ff,
            executed_host_operator_mask: 0,
            executed_unknown_operator_mask: 0,
            fallback_count: 0,
            accepted_step_count: 1,
            rejected_attempt_count: 0,
            failed_attempt_count: 0,
            hot_loop_compute_h2d_bytes: 0,
            hot_loop_compute_d2h_bytes: 0,
            hot_loop_compute_host_sync_count: 0,
            cuda_wait_mode: None,
            accounting_valid: true,
        };
        recorder
            .record_field_snapshot(
                FieldSnapshot::new(
                    "m",
                    1,
                    1.0e-13,
                    1.0e-13,
                    3,
                    "xyz",
                    "node",
                    "full",
                    1,
                    vec![1.0, 0.0, 0.0],
                )
                .expect("valid FEM snapshot"),
            )
            .expect("enqueue accepted FEM snapshot before receipt");
        let mut final_provenance = recorder.provenance_snapshot();
        final_provenance.fem_gpu_execution_receipt = Some(receipt.clone());
        recorder
            .replace_provenance_synchronously(final_provenance)
            .expect("update already-open stores before terminal capture");
        recorder
            .record_field_snapshot(
                FieldSnapshot::new(
                    "m",
                    2,
                    2.0e-13,
                    1.0e-13,
                    3,
                    "xyz",
                    "node",
                    "full",
                    2,
                    vec![0.0, 1.0, 0.0],
                )
                .expect("valid terminal FEM snapshot"),
            )
            .expect("enqueue terminal FEM snapshot after receipt update");
        let expected_full_provenance =
            crate::artifacts::artifact_provenance_json(&context, &recorder.provenance_snapshot());
        drop(recorder);
        pipeline.finish().expect("finish streaming pipeline");

        let zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/fields/m/.zattrs"))
                .expect("read streamed FEM field zattrs"),
        )
        .expect("decode streamed FEM field zattrs");
        let root_zattrs: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/.zattrs"))
                .expect("read existing autosave root zattrs"),
        )
        .expect("decode existing autosave root zattrs");
        let stage_manifest: serde_json::Value = serde_json::from_slice(
            &fs::read(autosave_root.join("state.zarr/stages/stage_0000_relax/manifest.json"))
                .expect("read finished stage manifest"),
        )
        .expect("decode finished stage manifest");
        assert_eq!(root_zattrs["provenance"], expected_full_provenance);
        assert_eq!(stage_manifest["provenance"], root_zattrs["provenance"]);
        assert_eq!(zattrs["provenance"], root_zattrs["provenance"]);
        assert_eq!(
            zattrs["provenance"]["fem_gpu_execution_receipt"],
            serde_json::to_value(receipt).expect("serialize FEM receipt")
        );
        assert_eq!(
            root_zattrs["provenance"]["fem_gpu_execution_receipt"],
            zattrs["provenance"]["fem_gpu_execution_receipt"]
        );
        fs::remove_dir_all(output_dir).expect("remove streaming output fixture");
        fs::remove_dir_all(autosave_root).expect("remove streaming autosave fixture");
    }

    #[test]
    fn finite_strain_fields_write_tensor_zarr_schema_and_component_major_values() {
        let output = tempfile::tempdir().expect("temporary output root");
        let fields_dir = output.path().join("fields");
        fs::create_dir_all(&fields_dir).expect("create fields directory");
        let context = FieldArtifactContext {
            snapshot_owner: None,
            problem_name: "finite-strain-output".into(),
            ir_version: "v0".into(),
            source_hash: None,
            execution_mode: fullmag_ir::ExecutionMode::Strict,
            layout: serde_json::json!({"backend": "fdm", "mech_grid": {"cells": [2, 1, 1]}}),
            magnetization_field_semantics: Ok(None),
            execution_resolution: None,
        };
        let provenance = ExecutionProvenance::default();
        let expected_voigt = serde_json::json!(["xx", "yy", "zz", "yz", "xz", "xy"]);
        let expected_pk1_order =
            serde_json::json!(["xx", "xy", "xz", "yx", "yy", "yz", "zx", "zy", "zz"]);

        for (name, components, order, unit) in [
            ("gl_strain", 6usize, "xx,yy,zz,yz,xz,xy", "1"),
            ("pk2_stress", 6usize, "xx,yy,zz,yz,xz,xy", "Pa"),
            ("pk1_stress", 9usize, "xx,xy,xz,yx,yy,yz,zx,zy,zz", "Pa"),
        ] {
            let values = (0..2 * components).map(|v| v as f64).collect::<Vec<_>>();
            let snapshot = FieldSnapshot::new(
                name,
                3,
                3.0e-12,
                1.0e-12,
                components as u8,
                order,
                "cell",
                "mech_grid",
                4,
                values.clone(),
            )
            .expect("finite-strain snapshot shape");
            let info = NativeVectorSnapshotInfo {
                cell_count: 2,
                component_count: components,
                scalar_bytes: std::mem::size_of::<f64>(),
                scalar_type: NativeSnapshotScalarType::F64,
            };
            let mut writers = HashMap::new();
            let writer = ZarrFieldSeriesWriter::get_or_open(
                &mut writers,
                &fields_dir,
                &context,
                &provenance,
                name,
                info,
                order,
                "cell",
                "mech_grid",
            )
            .expect("open finite-strain Zarr series");
            writer
                .append_field_snapshot(&snapshot)
                .expect("append sample");
            writer.flush_metadata().expect("publish sample metadata");
            drop(writer);

            let store = fields_dir.join(format!("{name}.zarr"));
            let attrs: serde_json::Value =
                serde_json::from_slice(&fs::read(store.join(".zattrs")).expect("read Zarr attrs"))
                    .expect("parse Zarr attrs");
            let zarray: serde_json::Value = serde_json::from_slice(
                &fs::read(store.join(".zarray")).expect("read Zarr array metadata"),
            )
            .expect("parse Zarr array metadata");
            assert_eq!(attrs["observable"], name);
            assert_eq!(attrs["unit"], unit);
            assert_eq!(attrs["component_count"], components);
            assert_eq!(zarray["shape"], serde_json::json!([1, components, 2]));
            if components == 6 {
                assert_eq!(attrs["component_order"], expected_voigt);
                if name == "gl_strain" {
                    assert_eq!(attrs["strain_storage"], "tensor");
                }
            } else {
                assert_eq!(attrs["component_order"], expected_pk1_order);
            }
            let actual = fs::read(store.join("0.0.0"))
                .expect("read Zarr data chunk")
                .chunks_exact(8)
                .map(|bytes| f64::from_le_bytes(bytes.try_into().expect("f64 chunk value")))
                .collect::<Vec<_>>();
            let expected = (0..components)
                .flat_map(|component| [values[component], values[components + component]])
                .collect::<Vec<_>>();
            assert_eq!(
                actual, expected,
                "{name} values must be component-major in Zarr"
            );
        }
    }
}
