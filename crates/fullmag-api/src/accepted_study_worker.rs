use anyhow::{bail, Context, Result};
use fullmag_application::DecodedStudyArtifact;
use fullmag_authoring::{
    StudyAcceptancePolicy, StudyOutputPort, StudyPortDataKind,
};
use fullmag_ir::ExecutionPlanIR;
use fullmag_runner::{
    AcceptedStateGeneration, AcceptedStateId, AcceptedStateRef, FdmCpuAcceptedStateSnapshotV1,
    FdmGpuAcceptedStateSnapshotV1, FdmMultilayerObservationLane,
    FdmMultilayerObservationSnapshotV1, RunResult, RunStatus, StepAction,
    FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE, FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE,
    FDM_MULTILAYER_OBSERVATION_SNAPSHOT_FILE,
};
use fullmag_runtime_control::{AcceptedWorkerStep, ObservationSourcePayload, StudyOutputPayload};
use fullmag_session::{
    communication_policy::LIVE_REALTIME_FIELD_SAMPLE_COALESCE_WINDOW_MS, SessionStore,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[path = "accepted_retained_current_worker.rs"]
mod accepted_retained_current_worker;
#[path = "accepted_retained_preparation_worker.rs"]
mod accepted_retained_preparation_worker;
#[path = "accepted_hysteresis_worker.rs"]
mod accepted_hysteresis_worker;

#[path = "accepted_solver_profile.rs"]
pub(crate) mod accepted_solver_profile;
#[path = "accepted_antenna_progress.rs"]
pub(crate) mod accepted_antenna_progress;
#[path = "completed_inspection_recovery.rs"]
pub(crate) mod completed_inspection_recovery;
#[path = "recovered_modal_publication.rs"]
pub(crate) mod recovered_modal_publication;

#[path = "accepted_fdm_gpu_charge.rs"]
pub(crate) mod fdm_gpu_charge;

#[path = "accepted_frequency_response_lifecycle.rs"]
pub(crate) mod frequency_response_lifecycle;

#[path = "accepted_modal_lifecycle.rs"]
pub(crate) mod modal_lifecycle;

#[path = "accepted_scalar_history.rs"]
pub(crate) mod scalar_history;

#[path = "accepted_step_recovery.rs"]
pub(crate) mod step_recovery;

use crate::accepted_worker_execution_receipt;
use crate::accepted_worker_execution_receipt::{
    validate_reported_native_failure_started,
    worker_execution_identity_from_plan, WorkerExecutionReceiptIdentity,
    WorkerExecutionStartedReceipt, WORKER_EXECUTION_RECEIPT_SCHEMA,
    WORKER_EXECUTION_STARTED_RECEIPT,
};

#[path = "accepted_live_layout_mask.rs"]
mod accepted_live_layout_mask;

#[cfg(test)]
#[path = "accepted_live_layout_tests.rs"]
mod accepted_live_layout_tests;

#[cfg(test)]
#[path = "accepted_frequency_response_receipt_tests.rs"]
mod frequency_response_receipt_tests;

const RUNNER_INITIAL_STATE_FILE: &str = "m_initial.json";
pub(crate) const RUNNER_FINAL_STATE_FILE: &str = "m_final.json";
const WORKER_PRELAUNCH_FAILED_RECEIPT: &str = "worker_prelaunch_failed.v1.json";
const WORKER_EXECUTION_COMPLETED_RECEIPT: &str = "worker_execution_completed.v1.json";

// Live observation channel (accepted worker -> current-live projector).
//
// The accepted worker is a separate process. It publishes a bounded,
// overwritten observation sidecar in its private attempt directory. A second
// header retains the latest payload with derived fields through M-only updates; the API
// projector reads that sidecar for a `Running` task and turns it into the
// ordinary current-live resource revisions. The sidecar is not a durable
// output: it is not CAS-pinned and never replaces the final accepted state.
// When the solver returns, the field payload is removed and only a scalar
// header of the last step remains. The runner owns the field cadence: it
// copies magnetization (device-to-host on GPU) and evaluates the observation
// catalog only for steps admitted by `ACCEPTED_LIVE_FIELD_EVERY_N` and at most
// once per `LIVE_REALTIME_FIELD_SAMPLE_COALESCE_WINDOW_MS` of wall time, and republishes
// the last accepted step when its loop ends. The worker writes every payload
// it receives and at most one scalar-only header per
// `ACCEPTED_LIVE_SCALAR_MIN_INTERVAL`.
pub(crate) const ACCEPTED_LIVE_OBSERVATION_FILE: &str = "live_observation.v1.json";
pub(crate) const ACCEPTED_LIVE_FIELDS_FILE: &str = "live_fields.v1.json";
pub(crate) const ACCEPTED_LIVE_OBSERVATION_SCHEMA: &str = "fullmag.accepted_live_observation.v1";
const ACCEPTED_LIVE_MAGNETIZATION_PREFIX: &str = "live_observation_m.";
const ACCEPTED_LIVE_MAGNETIZATION_SUFFIX: &str = ".f64le";
pub(crate) const ACCEPTED_LIVE_FIELD_EVERY_N: u64 = 1;
const ACCEPTED_LIVE_SCALAR_MIN_INTERVAL: Duration = Duration::from_millis(500);
pub(crate) const ACCEPTED_OBSERVABLE_CAPTURE_FILE: &str = "accepted_observables_capture.v1.json";
const ACCEPTED_LIVE_MAX_FIELD_BYTES: u64 = 128 * 1024 * 1024;
/// Upper bound for one live magnetization payload (2^21 samples = 48 MiB).
pub(crate) const ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES: usize = 1 << 21;
const ACCEPTED_LIVE_HEADER_MAX_BYTES: u64 = 256 * 1024;
const ACCEPTED_LIVE_RECENT_CLOCK_SAMPLES: usize = 256;

/// Bounded live observation header written by an accepted worker attempt.
/// The accepted worker dispatcher admits one case per ordinary Live task.
pub(crate) const DEFAULT_ACCEPTED_CASE_ID: &str = "default";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AcceptedLiveObservationHeader {
    pub(crate) schema_version: String,
    pub(crate) run_id: String,
    pub(crate) task_id: String,
    pub(crate) step_id: String,
    pub(crate) attempt_id: String,
    pub(crate) ownership_epoch: u64,
    /// Requested realization lane, e.g. `fdm_gpu` or `fem_cpu`.
    pub(crate) realization: String,
    pub(crate) sequence: u64,
    pub(crate) written_at_unix_ms: u64,
    /// Bounded scalar runner statistics of the latest accepted step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) stats: Option<fullmag_runner::StepStats>,
    /// Latest hysteresis sweep/settle progress reported by the runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hysteresis_progress: Option<AcceptedLiveHysteresisProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) operation_progress: Option<fullmag_runner::AntennaOperationProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) magnetization: Option<AcceptedLiveMagnetizationRef>,
}

/// Latest hysteresis field/settle progress reported by `fullmag_runner::StepUpdate`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct AcceptedLiveHysteresisProgress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) field_m_t: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) point_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) settle_step_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) settle_step_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) settle_step_method: Option<String>,
}

/// Reference to the latest bounded live magnetization payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct AcceptedLiveMagnetizationRef {
    pub(crate) sequence: u64,
    pub(crate) source_step: u64,
    pub(crate) source_time_s: f64,
    pub(crate) solver_dt_s: f64,
    pub(crate) sample_count: u64,
    pub(crate) file_name: String,
    pub(crate) content_sha256: String,
    /// Exact study layout of the pinned execution plan.
    pub(crate) layout: serde_json::Value,
    pub(crate) space_fingerprint: String,
    /// Large FDM cell or FEM P1 node support is stored in an immutable sidecar; readers hydrate
    /// it before returning the canonical layout to projection consumers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) active_support_mask: Option<accepted_live_layout_mask::LiveSupportMaskRef>,
    /// Present only for native FEM local-node AoS payloads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) fem_local_node_map: Option<fullmag_runner::LiveFemLocalNodeMapIdentity>,
    /// Other complete quantities in the same binary payload and source frame.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) fields: Vec<AcceptedLiveFieldRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct AcceptedLiveFieldRef {
    pub(crate) quantity_id: String,
    pub(crate) n_comp: usize,
    /// Offset in f64 values, after the complete magnetization payload.
    pub(crate) value_offset: u64,
    pub(crate) value_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) spatial_kind: Option<String>,
}

/// Decoded live observation for one running accepted task attempt.
#[derive(Debug, Clone)]
pub(crate) struct AcceptedLiveObservation {
    pub(crate) header: AcceptedLiveObservationHeader,
    /// Present only when the payload referenced by the header was read and
    /// verified in this poll.
    pub(crate) magnetization_values: Option<Vec<[f64; 3]>>,
    pub(crate) fields: Vec<fullmag_runner::AcceptedMaterializedField>,
}

struct AcceptedLiveMagnetizationDomain {
    layout: serde_json::Value,
    space_fingerprint: String,
    sample_count: usize,
    full_generation_bytes: u64,
}

fn accepted_live_field_cadence(
    sample_count: usize,
    full_generation_bytes: u64,
    max_magnetization_bytes: u64,
) -> fullmag_runner::LiveFieldCadence {
    let min_interval = Duration::from_millis(u64::from(
        LIVE_REALTIME_FIELD_SAMPLE_COALESCE_WINDOW_MS,
    ));
    let magnetization_bytes = u64::try_from(sample_count.saturating_mul(3).saturating_mul(8))
        .unwrap_or(u64::MAX);
    let publishable = sample_count > 0
        && sample_count <= ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES
        && magnetization_bytes <= max_magnetization_bytes;
    let every_n = if !publishable {
        u64::MAX
    } else if full_generation_bytes <= max_magnetization_bytes {
        ACCEPTED_LIVE_FIELD_EVERY_N
    } else {
        // Retain the coarser stride for large observation generations.
        // The writer still bounds the requested quantities by byte budget.
        100
    };
    fullmag_runner::LiveFieldCadence::new(every_n, min_interval)
}

#[cfg(test)]
mod accepted_live_field_cadence_tests {
    use super::{accepted_live_field_cadence, ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES};
    use fullmag_session::communication_policy::LIVE_REALTIME_FIELD_SAMPLE_COALESCE_WINDOW_MS;
    use std::time::Duration;

    const LIVE_FIELD_INTERVAL: Duration =
        Duration::from_millis(LIVE_REALTIME_FIELD_SAMPLE_COALESCE_WINDOW_MS as u64);

    #[test]
    fn publishable_field_cadence_uses_the_shared_wall_interval() {
        let cadence = accepted_live_field_cadence(4, 128, 128);

        assert_eq!(cadence.every_n(), 1);
        assert_eq!(cadence.min_interval(), LIVE_FIELD_INTERVAL);
    }

    #[test]
    fn oversized_catalog_keeps_its_bounded_step_fallback() {
        let cadence = accepted_live_field_cadence(4, 129, 128);

        assert_eq!(cadence.every_n(), 100);
        assert_eq!(cadence.min_interval(), LIVE_FIELD_INTERVAL);
    }

    #[test]
    fn unpublishable_magnetization_disables_heavy_captures() {
        let oversized_sample_count = accepted_live_field_cadence(
            ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES + 1,
            u64::MAX,
            u64::MAX,
        );
        let over_byte_budget = accepted_live_field_cadence(4, 128, 95);

        assert_eq!(oversized_sample_count.every_n(), u64::MAX);
        assert_eq!(over_byte_budget.every_n(), u64::MAX);
    }
}

/// Worker-side writer of the bounded live observation sidecar. Every failure
/// is logged and swallowed: live observation never changes solver control,
/// the durable Start/Stop protocol, or the final accepted outputs.
pub(crate) struct AcceptedLiveObservationWriter {
    attempt_output_dir: PathBuf,
    run_id: String,
    task_id: String,
    step_id: String,
    attempt_id: String,
    ownership_epoch: u64,
    realization: String,
    magnetization_domain: Option<AcceptedLiveMagnetizationDomain>,
    max_magnetization_bytes: u64,
    sequence: u64,
    magnetization_sequence: u64,
    last_scalar_write: Option<Instant>,
    current_magnetization: Option<AcceptedLiveMagnetizationRef>,
    retained_field_payload: Option<String>,
    recent_clock: std::collections::VecDeque<(u64, f64, f64)>,
    reported_failure: bool,
    terminal_spool: Option<crate::accepted_observation_spool::TerminalObservationSpool>,
    terminal_storage_budget: u64,
    terminal_field_budget: u64,
    live_demand: crate::accepted_live_demand::AcceptedLiveDemandReader,
    pub(crate) texture_spool: crate::accepted_texture_spool::TextureSpoolWriter,
    /// Last physical step stats, kept for the final scalar header.
    last_stats: Option<fullmag_runner::StepStats>,
    /// Last hysteresis sweep/settle progress reported on `StepUpdate`.
    last_hysteresis_progress: Option<AcceptedLiveHysteresisProgress>,
}

impl AcceptedLiveObservationWriter {
    pub(crate) fn new(
        attempt_output_dir: &Path,
        accepted_step: &AcceptedWorkerStep,
        execution_plan: &ExecutionPlanIR,
        realization: String,
    ) -> Self {
        let mut magnetization_domain = accepted_live_magnetization_domain(execution_plan);
        if let Some(domain) = magnetization_domain.as_mut() {
            let lane = match realization.as_str() {
                "fdm_cpu" => Some(fullmag_runner::AcceptedMaterializationLane::FdmCpu),
                "fdm_gpu" => Some(fullmag_runner::AcceptedMaterializationLane::FdmGpu),
                "fem_cpu" => Some(fullmag_runner::AcceptedMaterializationLane::FemCpu),
                "fem_gpu" => Some(fullmag_runner::AcceptedMaterializationLane::FemGpu),
                _ => None,
            };
            let components = lane.and_then(|lane| fullmag_runner::accepted_observation_quantity_ids(execution_plan, lane).ok())
                .map(|ids| ids.iter().filter_map(|id| fullmag_quantities::quantity_spec(id))
                    .map(|spec| u64::from(spec.n_comp)).sum::<u64>())
                .unwrap_or(u64::MAX);
            // Include the explicit m payload beside the full field generation.
            domain.full_generation_bytes = (domain.sample_count as u64)
                .saturating_mul(components.saturating_add(3)).saturating_mul(8);
        }
        // Script compilation preserves authored stage IDs while accepted tasks
        // use durable execution IDs. Verify the mapping, including expansion
        // index, before associating a monitor with this attempt.
        let authored_stage_id = accepted_step.problem.problem_meta.runtime_metadata
            .get("active_stage_id").and_then(serde_json::Value::as_str)
            .filter(|id| fullmag_plan::study_lowering::texture_monitor_targets_step(
                &accepted_step.problem, id, &accepted_step.step_id,
            ));
        let monitors = accepted_step.problem.study.sampling().outputs.iter().filter_map(|output| {
            match output {
                fullmag_ir::OutputIR::TextureMonitor(m)
                    if m.stage_id.as_deref().is_none_or(|id|
                        fullmag_plan::study_lowering::texture_monitor_targets_step(
                            &accepted_step.problem, id, &accepted_step.step_id,
                        )) => Some(m),
                _ => None,
            }
        }).collect::<Vec<_>>();
        let authored_every_s = monitors.iter().map(|m| m.every_s).filter(|v| v.is_finite() && *v > 0.0).reduce(f64::min);
        let replayable = monitors.iter().any(|m| m.storage_policy != fullmag_ir::TextureStoragePolicyIR::Preview);
        let texture_spool = crate::accepted_texture_spool::TextureSpoolWriter::new(
            attempt_output_dir, accepted_step.claim.run_id.as_str(), accepted_step.claim.task_id.as_str(),
            accepted_step.claim.attempt_id.as_str(), accepted_step.claim.ownership_epoch.value(),
            authored_every_s, replayable, accepted_step.claim.lease.budget.storage_bytes / 4,
            monitors.into_iter().cloned().collect(),
            &accepted_step.step_id,
        ).with_authored_stage_id(authored_stage_id);
        Self {
            attempt_output_dir: attempt_output_dir.to_path_buf(),
            run_id: accepted_step.claim.run_id.as_str().to_owned(),
            task_id: accepted_step.claim.task_id.as_str().to_owned(),
            step_id: accepted_step.step_id.clone(),
            attempt_id: accepted_step.claim.attempt_id.as_str().to_owned(),
            ownership_epoch: accepted_step.claim.ownership_epoch.value(),
            realization,
            magnetization_domain,
            // Keep the current M, the retained field payload and a staged
            // replacement well inside the attempt budget for durable outputs.
            max_magnetization_bytes: (accepted_step.claim.lease.budget.storage_bytes / 8)
                .min(accepted_step.claim.lease.budget.memory_bytes / 8)
                .min(ACCEPTED_LIVE_MAX_FIELD_BYTES),
            sequence: 0,
            magnetization_sequence: 0,
            last_scalar_write: None,
            current_magnetization: None,
            retained_field_payload: None,
            recent_clock: std::collections::VecDeque::new(),
            reported_failure: false,
            terminal_spool: None,
            texture_spool,
            terminal_storage_budget: accepted_step.claim.lease.budget.storage_bytes / 4,
            terminal_field_budget: accepted_step.claim.lease.budget.memory_bytes / 16,
            live_demand: crate::accepted_live_demand::AcceptedLiveDemandReader::new(
                attempt_output_dir,
                accepted_step.claim.run_id.as_str(),
            ),
            last_stats: None,
            last_hysteresis_progress: None,
        }
    }

    /// Runner cadence for live field payloads. Avoids costly device-to-host
    /// snapshots when the bounded observation writer cannot publish this
    /// plan's magnetization domain, and caps captures by the shared field
    /// publication interval otherwise.
    /// Scalar headers remain enabled independently of this cadence.
    pub(crate) fn field_cadence(&self) -> fullmag_runner::LiveFieldCadence {
        match self.magnetization_domain.as_ref() {
            Some(domain) => accepted_live_field_cadence(
                domain.sample_count,
                domain.full_generation_bytes,
                self.max_magnetization_bytes,
            ),
            None => accepted_live_field_cadence(
                0,
                u64::MAX,
                self.max_magnetization_bytes,
            ),
        }
    }

    /// Observe one runner update. Always returns without blocking the solver
    /// on a failed write.
    pub(crate) fn observe(&mut self, update: &fullmag_runner::StepUpdate) {
        // The displayed quantities apply from the runner's next live capture.
        self.live_demand.refresh();
        self.texture_spool.refresh();
        if update.terminal_field_snapshot {
            // Keep the original-context endpoint for recovery and later CAS
            // binding. It is validated against m_final, never used as state.
            if let Err(error) = self.write_terminal_capture(update) {
                self.report_failure(&error);
            }
            // Fragments belong to the durable terminal channel. Publishing
            // each fragment as a live generation would expose partial fields
            // and duplicate expensive m writes after the integrator stopped.
            return;
        }
        if update.finished {
            // The final state is committed through the durable output path.
            return;
        }
        let stats = &update.stats;
        if stats.is_physical_observation() {
            self.last_stats = Some(stats.clone());
        }
        if update.hysteresis_field_m_t.is_some()
            || update.hysteresis_point_index.is_some()
            || update.hysteresis_settle_step_index.is_some()
            || update.hysteresis_settle_step_kind.is_some()
            || update.hysteresis_settle_step_method.is_some()
        {
            self.last_hysteresis_progress = Some(AcceptedLiveHysteresisProgress {
                field_m_t: update.hysteresis_field_m_t,
                point_index: update.hysteresis_point_index,
                settle_step_index: update.hysteresis_settle_step_index,
                settle_step_kind: update.hysteresis_settle_step_kind.clone(),
                settle_step_method: update.hysteresis_settle_step_method.clone(),
            });
        }
        self.recent_clock.push_back((stats.step, stats.time, stats.dt));
        while self.recent_clock.len() > ACCEPTED_LIVE_RECENT_CLOCK_SAMPLES {
            self.recent_clock.pop_front();
        }
        let now = Instant::now();
        let scalar_due = self
            .last_scalar_write
            .is_none_or(|last| now.duration_since(last) >= ACCEPTED_LIVE_SCALAR_MIN_INTERVAL);
        // Texture demand uses the accepted physical clock, independently of
        // the UI's wall-clock coalescing interval.
        let texture_due = stats.is_physical_observation() && self.texture_spool.due(stats.time);
        let field_due = update.magnetization.is_some() && (!self.texture_spool.active() || scalar_due || texture_due);
        if !field_due && !scalar_due {
            return;
        }
        let mut staged_magnetization = None;
        let mut field_publication_error = None;
        if field_due {
            match self.write_magnetization(update) {
                Ok(Some((reference, payload))) => {
                    if texture_due {
                        if let Err(error) = self.texture_spool.record_payload(&reference, &payload) {
                            self.report_failure(&error);
                        }
                    }
                    staged_magnetization = Some(reference);
                },
                Ok(None) => {}
                Err(error) => {
                    field_publication_error = Some(error);
                }
            }
        }
        let previous_magnetization = staged_magnetization
            .as_ref()
            .and_then(|reference| self.current_magnetization.replace(reference.clone()));
        // A lane may leave some steps' diagnostics unobserved (FDM CUDA with a
        // requested stats policy). The header carries the latest physical
        // stats then, so the projector does not miss them between two reads.
        let header_stats = if stats.is_physical_observation() {
            stats.clone()
        } else {
            self.last_stats.clone().unwrap_or_else(|| stats.clone())
        };
        if let Some(error) = field_publication_error {
            let previous = self.current_magnetization.take();
            match self.write_header(&header_stats) {
                Ok(()) => {
                    if let Some(previous) = previous {
                        self.remove_unreferenced_payload(&previous.file_name);
                    }
                    self.last_scalar_write = Some(now);
                    self.report_failure(&error);
                }
                Err(scalar_error) => {
                    self.current_magnetization = previous;
                    self.report_failure(&anyhow::anyhow!(
                        "{error:#}; scalar-only live header also failed: {scalar_error:#}"
                    ));
                }
            }
            return;
        }
        if let Err(error) = self.write_header(&header_stats) {
            let rollback_magnetization = if staged_magnetization.is_some() {
                self.current_magnetization.take();
                previous_magnetization
            } else {
                self.current_magnetization.take()
            };
            if let Some(staged) = staged_magnetization.as_ref() {
                let _ = fs::remove_file(self.attempt_output_dir.join(&staged.file_name));
            }
            // A field/support failure must not pin the scalar cursor at an old
            // step. Publish this update without m, retaining the old payload
            // only if the scalar-only header also cannot be written.
            self.current_magnetization = None;
            match self.write_header(&header_stats) {
                Ok(()) => {
                    if let Some(previous) = rollback_magnetization {
                        self.remove_unreferenced_payload(&previous.file_name);
                    }
                    self.last_scalar_write = Some(now);
                    self.report_failure(&error);
                }
                Err(scalar_error) => {
                    self.current_magnetization = rollback_magnetization;
                    self.report_failure(&anyhow::anyhow!(
                        "{error:#}; scalar-only live header also failed: {scalar_error:#}"
                    ));
                }
            }
            return;
        }
        self.last_scalar_write = Some(now);
        if let Some(previous) = previous_magnetization {
            self.remove_unreferenced_payload(&previous.file_name);
        }
    }

    fn remove_unreferenced_payload(&self, file_name: &str) {
        if self.retained_field_payload.as_deref() != Some(file_name)
            && self.current_magnetization.as_ref().is_none_or(|reference| reference.file_name != file_name)
        {
            let _ = fs::remove_file(self.attempt_output_dir.join(file_name));
        }
    }

    /// Remove the live field payload after the solver returned. The durable
    /// output manifest is the only source of the final accepted state.
    ///
    /// A scalar-only header of the last step is kept: a run that ends between
    /// two projector ticks would otherwise publish no scalar row at all, and
    /// the projector recovers its final row only from this header.
    pub(crate) fn finish(mut self) {
        self.texture_spool.finish();
        let payload = self.current_magnetization.take();
        let final_stats = self.last_stats.take();
        let kept = final_stats
            .as_ref()
            .is_some_and(|stats| stats.is_physical_observation())
            && final_stats
                .as_ref()
                .is_some_and(|stats| self.write_header(stats).is_ok());
        if !kept {
            let _ = fs::remove_file(self.attempt_output_dir.join(ACCEPTED_LIVE_OBSERVATION_FILE));
        }
        let _ = fs::remove_file(self.attempt_output_dir.join(ACCEPTED_LIVE_FIELDS_FILE));
        if let Some(retained) = self.retained_field_payload.take() {
            self.remove_unreferenced_payload(&retained);
        }
        if let Some(reference) = payload {
            self.remove_unreferenced_payload(&reference.file_name);
        }
        self.live_demand.finish();
    }

    fn write_terminal_capture(&mut self, update: &fullmag_runner::StepUpdate) -> Result<()> {
        crate::accepted_observation_spool::write_fragment(
            &self.attempt_output_dir, &mut self.terminal_spool, update,
            self.terminal_storage_budget, self.terminal_field_budget,
        )
    }

    fn write_magnetization(
        &mut self,
        update: &fullmag_runner::StepUpdate,
    ) -> Result<Option<(AcceptedLiveMagnetizationRef, Vec<u8>)>> {
        let (Some(domain), Some(values)) =
            (self.magnetization_domain.as_ref(), update.magnetization.as_ref())
        else {
            return Ok(None);
        };
        let Some(carrier) = update.magnetization_carrier.as_ref() else {
            return Ok(None);
        };
        let source_clock = carrier.source_clock;
        let source_step = source_clock.accepted_step;
        let fem_local_node_map = match self.realization.as_str() {
            "fem_cpu" | "fem_gpu" => {
                let Some(map) = carrier.fem_local_node_map.as_ref() else {
                    return Ok(None);
                };
                if map.mesh_generation_id.is_empty()
                    || map.local_node_index_map_sha256.is_empty()
                    || map.node_count != domain.sample_count
                    || update.fem_mesh_generation_id.as_deref()
                        != Some(map.mesh_generation_id.as_str())
                {
                    return Ok(None);
                }
                Some(map.clone())
            }
            "fdm_cpu" | "fdm_gpu" if carrier.fem_local_node_map.is_none() => None,
            _ => return Ok(None),
        };
        if carrier.layout != domain.layout {
            return Ok(None);
        }
        if domain.sample_count == 0
            || domain.sample_count > ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES
            || values.len() != domain.sample_count.saturating_mul(3)
            || values.iter().any(|value| !value.is_finite())
        {
            // A live payload that does not exactly match the pinned study
            // domain is not published; there is no interpolation or remap.
            return Ok(None);
        }
        let byte_count = u64::try_from(values.len().saturating_mul(8)).unwrap_or(u64::MAX);
        if byte_count > self.max_magnetization_bytes {
            return Ok(None);
        }
        // An asynchronous native handoff may deliver magnetization from an
        // earlier accepted step. Bind it to that step's own clock, or skip it.
        if update
            .stats
            .magnetization_source_step
            .is_some_and(|step| step != source_step)
        {
            return Ok(None);
        }
        let Some(&(_, source_time_s, solver_dt_s)) = self
            .recent_clock
            .iter()
            .rev()
            .find(|(step, _, _)| *step == source_step)
        else {
            return Ok(None);
        };
        let expected_dt = (solver_dt_s > 0.0).then_some(solver_dt_s);
        if !source_time_s.is_finite()
            || source_time_s < 0.0
            || source_clock.time_seconds.to_bits() != source_time_s.to_bits()
            || source_clock.dt_seconds != expected_dt
            || source_clock.validate().is_err()
        {
            return Ok(None);
        }
        let capture = fullmag_runner::capture_live_solver_observables(update)
            .map_err(anyhow::Error::msg)?;
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        let mut fields = Vec::new();
        if let Some(capture) = capture {
            for field in capture.fields {
                if field.quantity_id == "m" { continue; }
                let field_bytes = (field.values.len() as u64).saturating_mul(8);
                if (bytes.len() as u64).saturating_add(field_bytes) > self.max_magnetization_bytes {
                    // A complete quantity is either present or absent. Never
                    // truncate its samples to satisfy the observation budget.
                    continue;
                }
                fields.push(AcceptedLiveFieldRef {
                    quantity_id: field.quantity_id,
                    n_comp: field.n_comp,
                    value_offset: (bytes.len() / 8) as u64,
                    value_count: field.values.len() as u64,
                    spatial_kind: field.spatial_kind,
                });
                for value in field.values { bytes.extend_from_slice(&value.to_le_bytes()); }
            }
        }
        let sequence = self.magnetization_sequence.saturating_add(1);
        let file_name = format!(
            "{ACCEPTED_LIVE_MAGNETIZATION_PREFIX}{sequence}{ACCEPTED_LIVE_MAGNETIZATION_SUFFIX}"
        );
        write_live_file_atomically(&self.attempt_output_dir, &file_name, &bytes)?;
        self.magnetization_sequence = sequence;
        let reference = AcceptedLiveMagnetizationRef {
            sequence,
            source_step,
            source_time_s,
            solver_dt_s,
            sample_count: domain.sample_count as u64,
            file_name,
            content_sha256: fullmag_application::study_artifact_content_sha256(&bytes),
            layout: domain.layout.clone(),
            space_fingerprint: domain.space_fingerprint.clone(),
            active_support_mask: None,
            fem_local_node_map,
            fields,
        };
        Ok(Some((reference, bytes)))
    }

    fn write_header(&mut self, stats: &fullmag_runner::StepStats) -> Result<()> {
        let sequence = self.sequence.saturating_add(1);
        let (magnetization, pending_support_mask) = match self.current_magnetization.as_ref() {
            Some(reference) => {
                let (reference, pending) =
                    accepted_live_layout_mask::compact_reference_for_header(reference)?;
                (Some(reference), pending)
            }
            None => (None, None),
        };
        let header = AcceptedLiveObservationHeader {
            schema_version: ACCEPTED_LIVE_OBSERVATION_SCHEMA.to_owned(),
            run_id: self.run_id.clone(),
            task_id: self.task_id.clone(),
            step_id: self.step_id.clone(),
            attempt_id: self.attempt_id.clone(),
            ownership_epoch: self.ownership_epoch,
            realization: self.realization.clone(),
            sequence,
            written_at_unix_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
                .unwrap_or(0),
            stats: Some(stats.clone()),
            hysteresis_progress: self.last_hysteresis_progress.clone(),
            operation_progress: None,
            magnetization,
        };
        let bytes = serde_json::to_vec(&header).context("serialize live observation header")?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > ACCEPTED_LIVE_HEADER_MAX_BYTES {
            bail!("live observation header exceeds its bounded size");
        }
        if let Some(pending) = pending_support_mask {
            accepted_live_layout_mask::publish_immutable_mask(
                &self.attempt_output_dir,
                &pending.reference,
                &pending.bytes,
            )?;
        }
        write_live_file_atomically(&self.attempt_output_dir, ACCEPTED_LIVE_OBSERVATION_FILE, &bytes)?;
        self.sequence = sequence;
        if let Some(reference) = header.magnetization.as_ref().filter(|reference| {
            !reference.fields.is_empty()
                && self.retained_field_payload.as_deref() != Some(reference.file_name.as_str())
        }) {
            // The two headers reference the same binary. Only the latest
            // field-bearing payload remains pinned after a newer M-only frame.
            match write_live_file_atomically(&self.attempt_output_dir, ACCEPTED_LIVE_FIELDS_FILE, &bytes) {
                Ok(()) => {
                    if let Some(previous) = self.retained_field_payload.replace(reference.file_name.clone()) {
                        self.remove_unreferenced_payload(&previous);
                    }
                }
                Err(error) => self.report_failure(&error),
            }
        }
        Ok(())
    }

    fn report_failure(&mut self, error: &anyhow::Error) {
        if !self.reported_failure {
            self.reported_failure = true;
            eprintln!(
                "accepted worker live observation disabled for this publication: {error:#}"
            );
        }
    }
}

/// Fingerprint of the physical state layout used by accepted texture samples.
pub(crate) fn accepted_texture_layout_fingerprint(plan: &ExecutionPlanIR) -> Option<String> {
    accepted_live_magnetization_domain(plan).map(|domain| domain.space_fingerprint)
}

fn accepted_live_magnetization_domain(
    execution_plan: &ExecutionPlanIR,
) -> Option<AcceptedLiveMagnetizationDomain> {
    let (expected_backend, sample_count) = match &execution_plan.backend_plan {
        fullmag_ir::BackendPlanIR::Fdm(fdm) => ("fdm", fdm.initial_magnetization.len()),
        fullmag_ir::BackendPlanIR::FdmMultilayer(multilayer) => {
            let layout = fullmag_runner::study_magnetization_layout_for_plan(execution_plan).ok()?;
            let layout_layers = layout.get("layers")?.as_array()?;
            if layout_layers.len() != multilayer.layers.len() {
                return None;
            }
            let mut expected_offset = 0usize;
            for (layer, descriptor) in multilayer.layers.iter().zip(layout_layers) {
                let offset = descriptor.get("value_offset")?.as_u64()?;
                let count = descriptor.get("value_count")?.as_u64()?;
                if usize::try_from(offset).ok()? != expected_offset
                    || usize::try_from(count).ok()? != layer.initial_magnetization.len()
                    || descriptor.get("layer_id").and_then(serde_json::Value::as_str)
                        != Some(layer.layer_id.as_str())
                {
                    return None;
                }
                expected_offset = expected_offset.checked_add(layer.initial_magnetization.len())?;
            }
            ("fdm_multilayer", expected_offset)
        }
        fullmag_ir::BackendPlanIR::Fem(fem) if fem.fe_order == 1 => {
            ("fem", fem.mesh.nodes.len())
        }
        fullmag_ir::BackendPlanIR::Fem(fem) if fem.is_p2_magnetization() => {
            ("fem", fem.mesh.p2_tet4_dof_count().ok()?)
        }
        _ => return None,
    };
    let layout = fullmag_runner::study_magnetization_layout_for_plan(execution_plan).ok()?;
    if layout.get("backend").and_then(serde_json::Value::as_str) != Some(expected_backend) {
        return None;
    }
    let space_fingerprint = fullmag_application::study_state_layout_sha256(&layout).ok()?;
    Some(AcceptedLiveMagnetizationDomain {
        layout,
        space_fingerprint,
        sample_count,
        full_generation_bytes: u64::MAX,
    })
}

fn is_lower_hex_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Validate `accepted_provenance` and `applied_script_source_sha256` inside
/// `RunSpec.parameters["live_workspace"]` (ADR 0091), returning the exact
/// `applied_script_identity` token mixed into `run_id`/`study_id` when present.
fn validate_accepted_script_provenance(
    live_workspace: &serde_json::Map<String, serde_json::Value>,
) -> Result<Option<String>> {
    let applied_sha_field = match live_workspace.get("applied_script_source_sha256") {
        None => None,
        Some(value) => {
            let sha = value
                .as_str()
                .filter(|candidate| is_lower_hex_sha256(candidate))
                .context("accepted worker applied_script_source_sha256 must be a 64-hex SHA-256")?;
            Some(sha)
        }
    };
    let Some(prov_value) = live_workspace.get("accepted_provenance") else {
        if applied_sha_field.is_some() {
            bail!("accepted worker applied_script_source_sha256 requires accepted_provenance");
        }
        return Ok(None);
    };
    let prov = prov_value
        .as_object()
        .context("accepted worker accepted_provenance metadata must be an object")?;
    if prov.get("schema_version").and_then(serde_json::Value::as_str)
        != Some("accepted_script_provenance.v1")
    {
        bail!("accepted worker received unsupported accepted_provenance schema_version");
    }
    match prov.get("execution_source").and_then(serde_json::Value::as_str) {
        Some("s2_applied") => {
            const ALLOWED_S2_KEYS: &[&str] = &[
                "schema_version",
                "execution_source",
                "source_hash",
                "applied_scene_revision",
                "logical_script_path",
                "canonical_scene_fallback",
                "dependency_fingerprints",
            ];
            if prov.len() != ALLOWED_S2_KEYS.len()
                || prov
                    .keys()
                    .any(|key| !ALLOWED_S2_KEYS.contains(&key.as_str()))
            {
                bail!("accepted worker s2_applied accepted_provenance has unexpected fields");
            }
            if prov
                .get("canonical_scene_fallback")
                .and_then(serde_json::Value::as_bool)
                != Some(false)
            {
                bail!("accepted worker s2_applied provenance must set canonical_scene_fallback=false");
            }
            let source_hash = prov
                .get("source_hash")
                .and_then(serde_json::Value::as_str)
                .filter(|candidate| is_lower_hex_sha256(candidate))
                .context("accepted worker s2_applied provenance source_hash is invalid")?;
            if let Some(applied_sha) = applied_sha_field {
                if applied_sha != source_hash {
                    bail!(
                        "accepted worker applied_script_source_sha256 differs from accepted_provenance.source_hash"
                    );
                }
            }
            if prov
                .get("applied_scene_revision")
                .and_then(serde_json::Value::as_u64)
                .is_none()
                || prov
                    .get("logical_script_path")
                    .and_then(serde_json::Value::as_str)
                    .is_none()
            {
                bail!("accepted worker s2_applied provenance metadata is invalid");
            }
            let deps = prov
                .get("dependency_fingerprints")
                .and_then(serde_json::Value::as_object)
                .context("accepted worker s2_applied provenance dependency_fingerprints must be an object")?;
            if deps.iter().any(|(key, value)| {
                key.trim().is_empty()
                    || !value
                        .as_str()
                        .is_some_and(is_lower_hex_sha256)
            }) {
                bail!("accepted worker s2_applied provenance dependency_fingerprints entry is invalid");
            }
            Ok(Some(format!("s2_applied:{source_hash}")))
        }
        Some("canonical_scene_fallback") => {
            const ALLOWED_FALLBACK_KEYS: &[&str] = &[
                "schema_version",
                "execution_source",
                "canonical_scene_fallback",
                "fallback_reason",
                "superseded_applied_source_sha256",
                "superseded_applied_scene_revision",
                "unpatched_scene_drift",
            ];
            if prov.len() != ALLOWED_FALLBACK_KEYS.len()
                || prov
                    .keys()
                    .any(|key| !ALLOWED_FALLBACK_KEYS.contains(&key.as_str()))
            {
                bail!("accepted worker canonical_scene_fallback accepted_provenance has unexpected fields");
            }
            if applied_sha_field.is_some() {
                bail!("accepted worker canonical_scene_fallback cannot carry applied_script_source_sha256");
            }
            if prov
                .get("canonical_scene_fallback")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
            {
                bail!("accepted worker canonical_scene_fallback provenance must set canonical_scene_fallback=true");
            }
            let superseded_hash = prov
                .get("superseded_applied_source_sha256")
                .and_then(serde_json::Value::as_str)
                .filter(|candidate| is_lower_hex_sha256(candidate))
                .context("accepted worker canonical_scene_fallback superseded_applied_source_sha256 is invalid")?;
            if prov
                .get("fallback_reason")
                .and_then(serde_json::Value::as_str)
                .is_none_or(|reason| reason.trim().is_empty())
                || prov
                    .get("superseded_applied_scene_revision")
                    .and_then(serde_json::Value::as_u64)
                    .is_none()
                || prov
                    .get("unpatched_scene_drift")
                    .and_then(serde_json::Value::as_bool)
                    .is_none()
            {
                bail!("accepted worker canonical_scene_fallback provenance metadata is invalid");
            }
            Ok(Some(format!("canonical_scene_fallback:{superseded_hash}")))
        }
        _ => bail!("accepted worker received unsupported accepted_provenance execution_source"),
    }
}

pub(crate) fn validate_accepted_worker_parameters(
    parameters: &serde_json::Value,
    accepted_step_id: &str,
    allow_operation_profile: bool,
    allow_cuda_trace: bool,
) -> Result<()> {
    if parameters.get(crate::accepted_solver_profile::PARAMETER).is_some() && !allow_operation_profile {
        bail!("solver_profile is supported only for accepted closed-loop inspection");
    }
    crate::accepted_solver_profile::config(parameters)?;
    if crate::accepted_solver_profile::cuda_trace::config(parameters)?.is_some() && !allow_cuda_trace {
        bail!("cuda_trace is supported only for accepted FEM GPU execution");
    }
    let parameters = parameters
        .as_object()
        .context("accepted worker RunSpec parameters must be an object")?;
    for key in parameters.keys() {
        if key != "live_workspace" && key != fullmag_session::ACCEPTED_RUN_START_POLICY_KEY
            && key != crate::accepted_solver_profile::PARAMETER
            && key != crate::accepted_solver_profile::cuda_trace::PARAMETER {
            bail!("accepted worker has no binding for RunSpec parameter `{key}`");
        }
    }

    if let Some(policy) = parameters.get(fullmag_session::ACCEPTED_RUN_START_POLICY_KEY) {
        fullmag_session::accepted_run_start_policy_is_manual(policy)
            .context("accepted worker received an unsupported run-start policy")?;
    }

    if let Some(live_workspace) = parameters.get("live_workspace") {
        let live_workspace = live_workspace
            .as_object()
            .context("accepted worker live_workspace metadata must be an object")?;
        const ALLOWED_LIVE_WORKSPACE_KEYS: &[&str] = &[
            "api_instance_id",
            "session_id",
            "session_epoch",
            "scene_revision",
            "execution_input",
            "command_id",
            "request_idempotency_key",
            "request_receipt",
            "step_id",
            "command",
            "startup_source_sha256",
            "initial_state_source",
            "study_history_parent",
            "accepted_provenance",
            "applied_script_source_sha256",
        ];
        if let Some(key) = live_workspace
            .keys()
            .find(|key| !ALLOWED_LIVE_WORKSPACE_KEYS.contains(&key.as_str()))
        {
            bail!("accepted worker has no binding for live_workspace field `{key}`");
        }
        let _ = validate_accepted_script_provenance(live_workspace)?;
        if let Some(value) = live_workspace.get("study_history_parent") {
            crate::study_execution_contract::parse_study_history_parent(value)?;
        }
        if let Some(value) = live_workspace.get("request_receipt") {
            let receipt: fullmag_session::LiveComputeRequestReceipt = serde_json::from_value(value.clone())
                .context("accepted worker received an invalid live Compute receipt")?;
            receipt.validate()?;
            if live_workspace.get("command_id").and_then(serde_json::Value::as_str)
                != Some(receipt.command_id.as_str())
            {
                bail!("accepted worker live Compute receipt has a different command ID");
            }
        }
        for key in ["api_instance_id", "session_id"] {
            if live_workspace
                .get(key)
                .and_then(serde_json::Value::as_str)
                .is_none_or(str::is_empty)
            {
                bail!("accepted worker live_workspace field `{key}` is invalid");
            }
        }
        if live_workspace
            .get("session_epoch")
            .and_then(serde_json::Value::as_u64)
            .is_none()
            || live_workspace
                .get("scene_revision")
                .and_then(serde_json::Value::as_u64)
                .is_none()
        {
            bail!("accepted worker live_workspace revision metadata is invalid");
        }
        if let Some(identity) = live_workspace.get("execution_input") {
            let identity = identity
                .as_object()
                .context("accepted worker execution_input metadata must be an object")?;
            if identity.len() != 2
                || identity.get("schema_version").and_then(serde_json::Value::as_str)
                    != Some("fullmag.scene_execution_input.v1")
                || identity
                    .get("sha256")
                    .and_then(serde_json::Value::as_str)
                    .is_none_or(|digest| {
                        digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
            {
                bail!("accepted worker execution_input identity is invalid");
            }
        }
        for key in ["command_id", "request_idempotency_key"] {
            if let Some(value) = live_workspace.get(key) {
                if !value.is_null()
                    && value
                        .as_str()
                        .is_none_or(|value| value.trim().is_empty())
                {
                    bail!("accepted worker live_workspace field `{key}` is invalid");
                }
            }
        }
        if let Some(step_id) = live_workspace.get("step_id") {
            if !step_id.is_null()
                && step_id.as_str().is_none_or(|step_id| step_id != accepted_step_id)
            {
                bail!("accepted worker live_workspace step binding does not match its task");
            }
        }
        if let Some(command) = live_workspace.get("command") {
            if !command.is_null() && !command.is_object() {
                bail!("accepted worker live_workspace command metadata is invalid");
            }
        }
        if let Some(source_digest) = live_workspace.get("startup_source_sha256") {
            if !source_digest.is_null()
                && source_digest.as_str().is_none_or(|digest| {
                    digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
            {
                bail!("accepted worker startup source identity is invalid");
            }
        }
    }

    Ok(())
}

pub(crate) fn write_live_file_atomically(dir: &Path, file_name: &str, bytes: &[u8]) -> Result<()> {
    let temporary = dir.join(format!(".{file_name}.tmp"));
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary)
            .with_context(|| format!("open live observation file `{}`", temporary.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("write live observation file `{}`", temporary.display()))?;
    }
    fs::rename(&temporary, dir.join(file_name))
        .with_context(|| format!("publish live observation file `{file_name}`"))
}

/// Read the live observation of one running accepted task attempt. Returns
/// `Ok(None)` when the attempt has not published one. The magnetization
/// payload is read only when its sequence differs from
/// `known_magnetization_sequence`; a payload that was replaced between the
/// header and payload reads is treated as not yet available.
pub(crate) fn read_accepted_live_observation(
    store_root: &Path,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    known_magnetization_sequence: Option<u64>,
) -> Result<Option<AcceptedLiveObservation>> {
    read_live_observation_file(
        store_root, run_id, task_id, step_id, attempt_id, ownership_epoch,
        known_magnetization_sequence, ACCEPTED_LIVE_OBSERVATION_FILE,
    )
}

pub(crate) fn read_retained_accepted_live_fields(
    store_root: &Path,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    known_field_sequence: Option<u64>,
) -> Result<Option<AcceptedLiveObservation>> {
    let observation = read_live_observation_file(
        store_root, run_id, task_id, step_id, attempt_id, ownership_epoch,
        known_field_sequence, ACCEPTED_LIVE_FIELDS_FILE,
    )?;
    Ok(observation.filter(|observation| !observation.fields.is_empty()))
}

#[allow(clippy::too_many_arguments)]
fn read_live_observation_file(
    store_root: &Path,
    run_id: &str,
    task_id: &str,
    step_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    known_magnetization_sequence: Option<u64>,
    header_file_name: &str,
) -> Result<Option<AcceptedLiveObservation>> {
    for value in [run_id, task_id, attempt_id] {
        fullmag_session::repository_path::validate_store_id(value)
            .context("accepted live observation identity is invalid")?;
    }
    let attempt_dir = store_root
        .join("runs")
        .join(run_id)
        .join("worker-attempts")
        .join(task_id)
        .join(attempt_id)
        .join(format!("epoch-{ownership_epoch}"));
    match fs::symlink_metadata(attempt_dir.join(header_file_name)) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("inspect accepted live observation"),
    }
    let header_bytes = match read_explicit_runner_artifact(
        &attempt_dir,
        header_file_name,
        ACCEPTED_LIVE_HEADER_MAX_BYTES,
    ) {
        Ok(bytes) => bytes,
        // The worker may have removed the sidecar after the solver returned.
        Err(_) => return Ok(None),
    };
    let mut header: AcceptedLiveObservationHeader = serde_json::from_slice(&header_bytes)
        .context("decode accepted live observation header")?;
    if header.schema_version != ACCEPTED_LIVE_OBSERVATION_SCHEMA
        || header.run_id != run_id
        || header.task_id != task_id
        || header.step_id != step_id
        || header.attempt_id != attempt_id
        || header.ownership_epoch != ownership_epoch
    {
        bail!("accepted live observation identity differs from its task attempt");
    }
    accepted_antenna_progress::validate_header_payload(&header)?;
    if header_file_name == ACCEPTED_LIVE_FIELDS_FILE
        && header.magnetization.as_ref().is_none_or(|reference| {
            reference.fields.is_empty()
                || known_magnetization_sequence.is_some_and(|known| reference.sequence <= known)
        })
    {
        return Ok(None);
    }
    if let Some(reference) = header.magnetization.as_mut() {
        accepted_live_layout_mask::hydrate_reference_layout(&attempt_dir, reference)?;
    }
    let mut magnetization_values = None;
    let mut fields = Vec::new();
    if let Some(reference) = header.magnetization.as_ref() {
        if known_magnetization_sequence != Some(reference.sequence) {
            if let Some((values, decoded_fields)) = read_live_magnetization(&attempt_dir, reference)? {
                magnetization_values = Some(values);
                fields = decoded_fields;
            }
        }
    }
    Ok(Some(AcceptedLiveObservation {
        header,
        magnetization_values,
        fields,
    }))
}

#[allow(dead_code)]
fn read_live_magnetization(
    attempt_dir: &Path,
    reference: &AcceptedLiveMagnetizationRef,
) -> Result<Option<(Vec<[f64; 3]>, Vec<fullmag_runner::AcceptedMaterializedField>)>> {
    if !reference.file_name.starts_with(ACCEPTED_LIVE_MAGNETIZATION_PREFIX)
        || !reference.file_name.ends_with(ACCEPTED_LIVE_MAGNETIZATION_SUFFIX)
        || reference.file_name.contains(['/', '\\'])
    {
        bail!("accepted live magnetization file name is invalid");
    }
    let sample_count = usize::try_from(reference.sample_count)
        .ok()
        .filter(|count| *count > 0 && *count <= ACCEPTED_LIVE_MAX_MAGNETIZATION_SAMPLES)
        .context("accepted live magnetization sample count is outside its bound")?;
    let mut value_count = sample_count * 3;
    let mut seen = BTreeSet::new();
    for field in &reference.fields {
        let spec = fullmag_quantities::quantity_spec(&field.quantity_id)
            .context("accepted live field quantity is unknown")?;
        if field.quantity_id == "m" || !seen.insert(field.quantity_id.as_str())
            || !matches!(
                spec.shape,
                fullmag_quantities::QuantityShape::VectorField
                    | fullmag_quantities::QuantityShape::SpatialScalar
                    | fullmag_quantities::QuantityShape::TensorField
            )
            || field.n_comp != spec.n_comp as usize || field.n_comp == 0
            || usize::try_from(field.value_offset).ok() != Some(value_count)
            || usize::try_from(field.value_count).ok() != sample_count.checked_mul(field.n_comp)
        { bail!("accepted live quantity shape or binary offset is invalid"); }
        value_count = value_count.checked_add(sample_count.checked_mul(field.n_comp)
            .context("accepted live field value count overflows")?)
            .context("accepted live binary value count overflows")?;
    }
    let expected_bytes = value_count.checked_mul(8).context("accepted live binary size overflows")?;
    if expected_bytes as u64 > ACCEPTED_LIVE_MAX_FIELD_BYTES {
        bail!("accepted live fields exceed their binary payload bound");
    }
    let bytes = match read_explicit_runner_artifact(
        attempt_dir,
        &reference.file_name,
        expected_bytes as u64,
    ) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(None),
    };
    if bytes.len() != expected_bytes
        || fullmag_application::study_artifact_content_sha256(&bytes) != reference.content_sha256
    {
        // Replaced or truncated between the header and payload reads.
        return Ok(None);
    }
    let mut values = Vec::with_capacity(sample_count);
    for chunk in bytes[..sample_count * 24].chunks_exact(24) {
        let component = |offset: usize| {
            let mut raw = [0u8; 8];
            raw.copy_from_slice(&chunk[offset..offset + 8]);
            f64::from_le_bytes(raw)
        };
        let value = [component(0), component(8), component(16)];
        if value.iter().any(|item| !item.is_finite()) {
            bail!("accepted live magnetization contains a non-finite sample");
        }
        values.push(value);
    }
    let backend = reference.layout.get("backend").and_then(serde_json::Value::as_str)
        .context("accepted live field layout has no backend")?;
    let (carrier_id, role) = match backend {
        "fdm" => ("fdm:magnetic", "magnetic"),
        "fdm_multilayer" => ("fdm_multilayer:native_layers", "layer_native"),
        "fem" => ("fem:local_nodes", "magnetic"),
        _ => bail!("accepted live field backend is invalid"),
    };
    let mut fields = Vec::with_capacity(reference.fields.len());
    for field in &reference.fields {
        let start = usize::try_from(field.value_offset)?.checked_mul(8).context("field offset overflows")?;
        let len = usize::try_from(field.value_count)?.checked_mul(8).context("field length overflows")?;
        let values = bytes[start..start + len].chunks_exact(8).map(|chunk| {
            let mut raw = [0u8; 8]; raw.copy_from_slice(chunk); f64::from_le_bytes(raw)
        }).collect::<Vec<_>>();
        if values.iter().any(|value| !value.is_finite()) { bail!("accepted live field contains nonfinite values"); }
        fields.push(fullmag_runner::AcceptedMaterializedField {
            quantity_id: field.quantity_id.clone(), carrier_id: carrier_id.into(), role: role.into(),
            n_comp: field.n_comp, values, layout: reference.layout.clone(),
            spatial_kind: field.spatial_kind.clone(),
        });
    }
    Ok(Some((values, fields)))
}

#[cfg(test)]
mod accepted_live_observation_shape_tests {
    use super::{
        read_live_magnetization, AcceptedLiveFieldRef, AcceptedLiveMagnetizationRef,
        ACCEPTED_LIVE_MAGNETIZATION_PREFIX, ACCEPTED_LIVE_MAGNETIZATION_SUFFIX,
    };

    #[test]
    fn reader_accepts_native_transport_scalar_vector_and_tensor_layouts() {
        let directory = tempfile::tempdir().expect("temporary accepted attempt");
        let values = (0..19).map(f64::from).collect::<Vec<_>>();
        let bytes = values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect::<Vec<_>>();
        let file_name =
            format!("{ACCEPTED_LIVE_MAGNETIZATION_PREFIX}1{ACCEPTED_LIVE_MAGNETIZATION_SUFFIX}");
        std::fs::write(directory.path().join(&file_name), &bytes)
            .expect("write accepted live field payload");

        let fields = [
            ("V_electric", 1usize, 3u64),
            ("J_charge", 3, 4),
            ("spin_potential", 3, 7),
            ("spin_current_tensor", 9, 10),
        ]
        .into_iter()
        .map(|(quantity_id, n_comp, value_offset)| AcceptedLiveFieldRef {
            quantity_id: quantity_id.to_string(),
            n_comp,
            value_offset,
            value_count: n_comp as u64,
            spatial_kind: Some("fdm_cells".to_string()),
        })
        .collect();
        let reference = AcceptedLiveMagnetizationRef {
            sequence: 1,
            source_step: 1,
            source_time_s: 1.0e-12,
            solver_dt_s: 1.0e-13,
            sample_count: 1,
            file_name,
            content_sha256: fullmag_application::study_artifact_content_sha256(&bytes),
            layout: serde_json::json!({
                "backend": "fdm",
                "grid_cells": [1, 1, 1]
            }),
            space_fingerprint: "accepted-grid".to_string(),
            active_support_mask: None,
            fem_local_node_map: None,
            fields,
        };

        let (magnetization, fields) = read_live_magnetization(directory.path(), &reference)
            .expect("accepted payload shape should validate")
            .expect("accepted payload should be present");

        assert_eq!(magnetization, vec![[0.0, 1.0, 2.0]]);
        assert_eq!(
            fields.iter().map(|field| field.n_comp).collect::<Vec<_>>(),
            vec![1, 3, 3, 9]
        );
        assert_eq!(
            fields.iter().map(|field| field.values.len()).collect::<Vec<_>>(),
            vec![1, 3, 3, 9]
        );
        assert_eq!(
            fields[3].values,
            (10..19).map(f64::from).collect::<Vec<_>>()
        );
    }
}

// Claim validation is read-only and idempotent, but it contends with the
// supervisor heartbeat, the scheduler, the API and this worker's own control
// thread for the writer; on a Docker Desktop host folder 30 s was not enough.
// Keep this retry local to claim validation; never replay worker startup or
// solver effects.
const ACCEPTED_WORKER_CLAIM_RETRY_LIMIT: Duration = fullmag_runtime_control::WORKER_STORE_WRITER_WAIT;
const ACCEPTED_WORKER_CLAIM_RETRY_DELAY: Duration = Duration::from_millis(10);
const ACCEPTED_WORKER_GPU_INVENTORY_RETRY_LIMIT: Duration = Duration::from_secs(30);
const ACCEPTED_WORKER_SAMPLE_RETRY_DELAY: Duration = Duration::from_secs(1);
const ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MIN_DELAY: Duration = Duration::from_millis(5);
const ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MAX_DELAY: Duration = Duration::from_millis(40);

pub(crate) struct AcceptedRunnerExecution {
    pub(crate) terminal_publication: Option<fullmag_runtime_control::PreparedTerminalPublicationV4>,
    pub(crate) status: RunStatus,
    pub(crate) completed_step_count: usize,
    pub(crate) outputs: Vec<StudyOutputPayload>,
    pub(crate) attempt_output_dir: PathBuf,
    pub(crate) recovered_from_receipt: bool,
    pub(crate) accepted_state_ref: Option<AcceptedStateRef>,
    pub(crate) observation_source: Option<ObservationSourcePayload>,
    pub(crate) terminal_stats: Option<fullmag_runner::StepStats>,
    pub(crate) completion: Option<fullmag_ir::StageCompletionIR>,
}

pub(crate) enum AcceptedWorkerProcessOutcome {
    Completed(AcceptedWorkerProcessResult),
    Stopped { acknowledged_heartbeat_count: usize },
}

struct WorkerControlLoop {
    interrupt_requested: Arc<AtomicBool>,
    execution_finished: Arc<AtomicBool>,
    handle: JoinHandle<Result<WorkerControlLoopResult>>,
}

struct WorkerControlLoopResult {
    stop_received: bool,
    acknowledged_heartbeat_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerPrelaunchFailedReceipt {
    identity: WorkerExecutionReceiptIdentity,
    error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerExecutionOutputReference {
    port_id: String,
    case_id: String,
    data_kind: String,
    codec_id: String,
    codec_version: String,
    object_ref: String,
    byte_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerObservationSourceReference {
    accepted_state_ref: AcceptedStateRef,
    snapshot_object_ref: String,
    snapshot_byte_count: u64,
    state_object_ref: String,
    state_byte_count: u64,
    grid_cells: [u32; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerExecutionCompletedReceipt {
    schema_version: String,
    identity: WorkerExecutionReceiptIdentity,
    status: RunStatus,
    completed_step_count: usize,
    outputs: Vec<WorkerExecutionOutputReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted_state_ref: Option<AcceptedStateRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_source: Option<WorkerObservationSourceReference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerExecutionCompletedReceiptV2 {
    schema_version: String,
    identity: WorkerExecutionReceiptIdentity,
    status: RunStatus,
    completed_step_count: usize,
    outputs: Vec<WorkerExecutionOutputReference>,
    accepted_state_ref: AcceptedStateRef,
    terminal_publication: fullmag_runtime_control::PreparedTerminalPublicationV4,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerExecutionCompletedReceiptV3 {
    #[serde(deserialize_with = "deserialize_completed_worker_receipt_v3_schema")]
    schema_version: String,
    identity: WorkerExecutionReceiptIdentity,
    status: RunStatus,
    completed_step_count: usize,
    outputs: Vec<WorkerExecutionOutputReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted_state_ref: Option<AcceptedStateRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_source: Option<WorkerObservationSourceReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_publication: Option<fullmag_runtime_control::PreparedTerminalPublicationV4>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_stats: Option<fullmag_runner::StepStats>,
}

fn deserialize_completed_worker_receipt_v3_schema<'de, D>(
    deserializer: D,
) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let version = String::deserialize(deserializer)?;
    if version != "fullmag.accepted_worker_execution.v3" {
        return Err(serde::de::Error::custom("expected completed worker receipt v3"));
    }
    Ok(version)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerExecutionCompletedReceiptV4 {
    #[serde(deserialize_with = "deserialize_completed_worker_receipt_v4_schema")]
    schema_version: String,
    identity: WorkerExecutionReceiptIdentity,
    status: RunStatus,
    completed_step_count: usize,
    outputs: Vec<WorkerExecutionOutputReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accepted_state_ref: Option<AcceptedStateRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    observation_source: Option<WorkerObservationSourceReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_publication: Option<fullmag_runtime_control::PreparedTerminalPublicationV4>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    terminal_stats: Option<fullmag_runner::StepStats>,
    completion: Option<fullmag_ir::StageCompletionIR>,
}

fn deserialize_completed_worker_receipt_v4_schema<'de, D>(
    deserializer: D,
) -> std::result::Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let version = String::deserialize(deserializer)?;
    if version != "fullmag.accepted_worker_execution.v4" {
        return Err(serde::de::Error::custom("expected completed worker receipt v4"));
    }
    Ok(version)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WorkerExecutionCompletedReceiptWire {
    V4(WorkerExecutionCompletedReceiptV4),
    V3(WorkerExecutionCompletedReceiptV3),
    V1(WorkerExecutionCompletedReceipt),
    V2(WorkerExecutionCompletedReceiptV2),
}

struct RecoveredWorkerExecutionReceipt {
    schema_version: String,
    identity: WorkerExecutionReceiptIdentity,
    status: RunStatus,
    completed_step_count: usize,
    outputs: Vec<WorkerExecutionOutputReference>,
    accepted_state_ref: Option<AcceptedStateRef>,
    observation_source: Option<WorkerObservationSourceReference>,
    terminal_stats: Option<fullmag_runner::StepStats>,
    completion: Option<fullmag_ir::StageCompletionIR>,
}

/// Reserve one private runner output directory for the exact active task
/// attempt. The leaf is exclusive; workers must also pass the durable inbox
/// before invoking the solver, and must reconcile rather than replay a pending
/// command after restart.
pub(crate) fn create_private_attempt_output_dir(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
) -> Result<PathBuf> {
    verify_host_worker_launch(store, claim)?;
    for (value, label) in [
        (claim.run_id.as_str(), "run_id"),
        (claim.task_id.as_str(), "task_id"),
        (claim.attempt_id.as_str(), "attempt_id"),
    ] {
        fullmag_session::repository_path::validate_store_id(value)
            .with_context(|| format!("worker attempt {label} is invalid"))?;
    }

    // The API projection and scheduler share this store; a busy writer is
    // transient and nothing was reserved yet, so wait for the lock.
    let _writer = retry_store_writer_busy(|| store.write_transaction())
        .context("lock session store before reserving worker attempt output")?;
    let current_claim = retry_worker_claim_store_busy(
        store,
        claim.run_id.as_str(),
        claim.task_id.as_str(),
        || fullmag_runtime_control::load_current_task_claim(
            store,
            &claim.run_id,
            claim.task_id.as_str(),
        ),
    )
    .context("worker attempt output requires a current durable claim")?;
    if !claim.is_same_or_renewed_by(&current_claim) {
        bail!("worker attempt output claim is stale");
    }

    let root = store.root();
    let runs_root = require_real_directory(&root.join("runs"))?;
    let run_root = require_real_directory(&runs_root.join(claim.run_id.as_str()))?;
    let worker_root = ensure_real_child_directory(&run_root, "worker-attempts")?;
    let task_root = ensure_real_child_directory(&worker_root, claim.task_id.as_str())?;
    let attempt_root = ensure_real_child_directory(&task_root, claim.attempt_id.as_str())?;
    let epoch_dir = attempt_root.join(format!("epoch-{}", claim.ownership_epoch.value()));
    match fs::create_dir(&epoch_dir) {
        Ok(()) => Ok(epoch_dir),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            bail!("worker attempt output directory already exists; reconcile before replay")
        }
        Err(error) => Err(error).with_context(|| {
            format!(
                "create private worker attempt output directory `{}`",
                epoch_dir.display()
            )
        }),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcceptedFemRuntime {
    pub(crate) resolved_device: String,
    pub(crate) gpu_uuid: Option<String>,
}

/// Resolve the FEM lane from the authoritative lease rather than from a
/// process environment or a resource-id naming convention.
pub(crate) fn resolve_requested_fem_device(
    requested: &str,
    kind: fullmag_session::FmsResourceKind,
    gpu_memory_bytes: u64,
) -> Result<&'static str> {
    match (kind, gpu_memory_bytes) {
        (fullmag_session::FmsResourceKind::Cpu, 0) => match requested {
            "auto" | "cpu" => Ok("cpu"),
            "gpu" => bail!("accepted FEM GPU request has a CPU lease"),
            other => bail!("accepted FEM request has unsupported device `{other}`"),
        },
        (fullmag_session::FmsResourceKind::Gpu, value) if value > 0 => match requested {
            "auto" | "gpu" => Ok("gpu"),
            "cpu" => bail!("accepted FEM CPU request has a GPU lease"),
            other => bail!("accepted FEM request has unsupported device `{other}`"),
        },
        (fullmag_session::FmsResourceKind::Cpu, _) => {
            bail!("CPU FEM lease must have zero GPU budget")
        }
        (fullmag_session::FmsResourceKind::Gpu, 0) => {
            bail!("GPU FEM lease must have a positive GPU budget")
        }
        (kind, _) => bail!("accepted FEM requires a CPU or GPU lease, got {kind:?}"),
    }
}

fn validate_active_fms_lease_matches_claim(
    lease: &fullmag_session::FmsResourceLease,
    claim: &fullmag_application::TaskClaim,
) -> Result<()> {
    if lease.state != fullmag_session::FmsResourceLeaseState::Active {
        bail!("worker execution requires an active local lease");
    }
    let kind_matches = match (&claim.lease.kind, lease.kind) {
        (
            fullmag_application::ResourceKind::Cpu,
            fullmag_session::FmsResourceKind::Cpu,
        )
        | (
            fullmag_application::ResourceKind::Gpu,
            fullmag_session::FmsResourceKind::Gpu,
        )
        | (
            fullmag_application::ResourceKind::Storage,
            fullmag_session::FmsResourceKind::Storage,
        )
        | (
            fullmag_application::ResourceKind::Meshing,
            fullmag_session::FmsResourceKind::Meshing,
        ) => true,
        _ => false,
    };
    let budget_matches = lease.budget.cpu_millis == claim.lease.budget.cpu_millis
        && lease.budget.memory_bytes == claim.lease.budget.memory_bytes
        && lease.budget.gpu_memory_bytes == claim.lease.budget.gpu_memory_bytes
        && lease.budget.storage_bytes == claim.lease.budget.storage_bytes;
    if lease.run_id != claim.run_id.as_str()
        || lease.task_id != claim.task_id.as_str()
        || lease.attempt_id != claim.attempt_id.as_str()
        || lease.ownership_epoch != claim.ownership_epoch.value()
        || lease.resource_id != claim.lease.resource_id
        || lease.lease_token != claim.lease.lease_token.as_str()
        || !kind_matches
        || !budget_matches
        || lease.heartbeat_sequence < claim.lease.heartbeat_sequence
    {
        bail!("active local lease does not match the worker task claim");
    }
    Ok(())
}

/// The durable lease is authoritative; omitting a CLI flag cannot downgrade a
/// host-bound attempt into the legacy execution path. Lock order is host→store.
fn verify_host_worker_launch_for_claim(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    require_gpu_binding: bool,
) -> Result<Option<String>> {
    let lease = retry_worker_claim_store_busy(
        store,
        claim.run_id.as_str(),
        claim.task_id.as_str(),
        || {
            store.read_active_resource_lease_for_task(
                claim.run_id.as_str(),
                claim.task_id.as_str(),
            )
        },
    )?
    .context("worker execution requires its active local lease")?;
    validate_active_fms_lease_matches_claim(&lease, claim)?;
    let require_gpu_binding =
        requires_gpu_host_binding(lease.kind, require_gpu_binding);
    let Some(binding) = lease.host_launch_binding.as_ref() else {
        if require_gpu_binding {
            bail!("accepted GPU execution requires a host launch binding");
        }
        return Ok(None);
    };
    let token = std::env::var("FULLMAG_HOST_LAUNCH_TOKEN")
        .context("host-bound worker requires its supervisor launch permit")?;
    let ledger = retry_worker_claim_store_busy(
        store,
        claim.run_id.as_str(),
        claim.task_id.as_str(),
        || {
            fullmag_session::host_resource_ledger::HostResourceLedger::open_for_current_application(
                &binding.ledger_root,
                binding.policy.clone(),
            )
        },
    )?;
    if binding.policy.requires_runtime_readiness() {
        let expected_generation = binding.require_runtime_generation_sha256()?;
        retry_worker_claim_store_busy(
            store,
            claim.run_id.as_str(),
            claim.task_id.as_str(),
            || ledger.validate_runtime_generation(expected_generation),
        )?;
    }
    let retry_limit = if lease.kind == fullmag_session::FmsResourceKind::Gpu {
        ACCEPTED_WORKER_GPU_INVENTORY_RETRY_LIMIT
    } else {
        ACCEPTED_WORKER_CLAIM_RETRY_LIMIT
    };
    let reservation = retry_worker_launch_validation(
        store,
        claim.run_id.as_str(),
        claim.task_id.as_str(),
        || ledger.validate_worker_launch(store, &lease, &token),
        retry_limit,
        std::thread::sleep,
    )?;
    if lease.kind == fullmag_session::FmsResourceKind::Gpu {
        if reservation.exclusive_gpu_uuids.len() != 1
            || reservation.gpu_vram_bytes_by_uuid.len() != 1
        {
            bail!("host GPU worker has no exact single-device allocation");
        }
        let uuid = reservation
            .exclusive_gpu_uuids
            .iter()
            .next()
            .context("host GPU worker has no physical allocation")?;
        // The host ledger accounts VRAM per physical UUID. Its aggregate
        // budget intentionally carries zero GPU bytes (the admission contract
        // enforces this); the task lease carries this device's VRAM budget.
        if reservation.budget.gpu_memory_bytes != 0
            || reservation.gpu_vram_bytes_by_uuid.get(uuid)
                != Some(&lease.budget.gpu_memory_bytes)
        {
            bail!("host GPU worker VRAM reservation differs from its task lease");
        }
        if std::env::var("CUDA_VISIBLE_DEVICES").ok().as_deref() != Some(uuid.as_str())
            || std::env::var("FULLMAG_FDM_GPU_INDEX").ok().as_deref() != Some("0")
            || std::env::var("FULLMAG_FEM_GPU_INDEX").ok().as_deref() != Some("0")
        {
            bail!("host GPU worker environment differs from its exact single-device allocation");
        }
        return Ok(Some(uuid.clone()));
    }
    Ok(None)
}

/// A consumed launch permit can be revalidated without replaying Start.
/// An expired sample from the same owner, transient GPU inventory and store
/// contention are retryable. Every poll checks cancellation and revalidates
/// the original lease and token. No ledger locks are held while sleeping.
fn retry_worker_launch_validation<T>(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    mut operation: impl FnMut() -> Result<T>,
    retry_limit: Duration,
    mut sleep: impl FnMut(Duration),
) -> Result<T> {
    let deadline = Instant::now() + retry_limit;
    let mut writer_busy_observations = 0_u32;
    let mut transient_inventory_observations = 0_u32;
    let mut expired_sample_observations = 0_u32;
    let mut reported_wait = false;
    loop {
        let cancellation_intent = match store.read_task_cancellation_intent(run_id, task_id) {
            Ok(intent) => intent,
            Err(error) if is_store_writer_busy(&error) => {
                writer_busy_observations = writer_busy_observations.saturating_add(1);
                if Instant::now() >= deadline {
                    return Err(worker_launch_validation_timeout(
                        error,
                        writer_busy_observations,
                        transient_inventory_observations,
                        expired_sample_observations,
                    ));
                }
                if !reported_wait {
                    eprintln!(
                        "accepted worker waiting for launch validation (session-store writer is busy)"
                    );
                    reported_wait = true;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                sleep(accepted_launch_writer_retry_delay(writer_busy_observations - 1)
                    .min(remaining));
                continue;
            }
            Err(error) => {
                return Err(error).context(
                    "failed to check durable cancellation before accepted worker launch",
                );
            }
        };
        if cancellation_intent.is_some() {
            bail!("accepted worker launch validation cancelled by durable task cancellation");
        }
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) => {
                let writer_busy = is_store_writer_busy(&error);
                let inventory_reason = transient_gpu_inventory_reason(&error);
                let expired = error.is::<fullmag_session::host_resource_ledger::ComputeNodeSampleExpired>();
                if !writer_busy && !expired && inventory_reason.is_none() {
                    return Err(error);
                }
                let retry_delay = if writer_busy {
                    writer_busy_observations = writer_busy_observations.saturating_add(1);
                    accepted_launch_writer_retry_delay(writer_busy_observations - 1)
                } else if expired {
                    expired_sample_observations = expired_sample_observations.saturating_add(1);
                    ACCEPTED_WORKER_SAMPLE_RETRY_DELAY
                } else {
                    transient_inventory_observations =
                        transient_inventory_observations.saturating_add(1);
                    ACCEPTED_WORKER_SAMPLE_RETRY_DELAY
                };
                if Instant::now() >= deadline {
                    return Err(worker_launch_validation_timeout(
                        error,
                        writer_busy_observations,
                        transient_inventory_observations,
                        expired_sample_observations,
                    ));
                }
                if expired && !reported_wait {
                    eprintln!("accepted worker waiting for a fresh compute-node sample");
                    reported_wait = true;
                } else if let Some(reason) = inventory_reason {
                    if !reported_wait {
                        eprintln!(
                            "accepted worker waiting for a fresh GPU inventory sample (probe reason: {reason:?})"
                        );
                        reported_wait = true;
                    }
                } else if !reported_wait {
                    eprintln!(
                        "accepted worker waiting for launch validation (session-store writer is busy)"
                    );
                    reported_wait = true;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                sleep(retry_delay.min(remaining));
            }
        }
    }
}

fn accepted_launch_writer_retry_delay(retry_index: u32) -> Duration {
    use std::hash::{Hash, Hasher};

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::thread::current().id().hash(&mut hasher);
    std::process::id().hash(&mut hasher);
    retry_index.hash(&mut hasher);
    let min_ms = ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MIN_DELAY.as_millis() as u64;
    let span_ms = ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MAX_DELAY
        .saturating_sub(ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MIN_DELAY)
        .as_millis() as u64
        + 1;
    Duration::from_millis(min_ms + hasher.finish() % span_ms)
}

fn worker_launch_validation_timeout(
    error: anyhow::Error,
    writer_busy_observations: u32,
    transient_inventory_observations: u32,
    expired_sample_observations: u32,
) -> anyhow::Error {
    // StoreWriterBusy must not escape as an error source: callers wrap output
    // directory reservation in a generic store retry and would replay the
    // whole launch validation after its own deadline.
    anyhow::anyhow!(
        "timed out waiting for current inventory during accepted worker launch (store_writer_busy_observations={writer_busy_observations}, transient_gpu_inventory_observations={transient_inventory_observations}, expired_sample_observations={expired_sample_observations}): {error:#}"
    )
}

fn transient_gpu_inventory_reason(error: &anyhow::Error) -> Option<
    fullmag_session::compute_node_snapshot::UnavailableReason,
> {
    error
        .chain()
        .find_map(|cause| {
            cause
                .downcast_ref::<
                    fullmag_session::host_resource_ledger::TransientGpuInventoryUnavailable,
                >()
                .map(|unavailable| unavailable.reason)
        })
}

fn requires_gpu_host_binding(
    lease_kind: fullmag_session::FmsResourceKind,
    caller_requires_gpu_binding: bool,
) -> bool {
    caller_requires_gpu_binding || lease_kind == fullmag_session::FmsResourceKind::Gpu
}

fn verify_host_worker_launch(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
) -> Result<()> {
    verify_host_worker_launch_for_claim(store, claim, false).map(|_| ())
}

pub(crate) fn resolve_accepted_fem_runtime(
    store: &SessionStore,
    accepted_step: &AcceptedWorkerStep,
) -> Result<AcceptedFemRuntime> {
    let lease = retry_worker_claim_store_busy(
        store,
        accepted_step.claim.run_id.as_str(),
        accepted_step.claim.task_id.as_str(),
        || {
            store.read_active_resource_lease_for_task(
                accepted_step.claim.run_id.as_str(),
                accepted_step.claim.task_id.as_str(),
            )
        },
    )?
    .context("accepted FEM execution requires its active local lease")?;
    validate_active_fms_lease_matches_claim(&lease, &accepted_step.claim)?;
    let resolved_device = resolve_requested_fem_device(
        accepted_step.resolved_input.requested_execution.device.as_str(),
        lease.kind,
        lease.budget.gpu_memory_bytes,
    )?;
    let gpu_uuid = verify_host_worker_launch_for_claim(
        store,
        &accepted_step.claim,
        resolved_device == "gpu",
    )?;
    if resolved_device == "gpu" && gpu_uuid.is_none() {
        bail!("accepted FEM GPU execution has no authoritative device UUID");
    }
    Ok(AcceptedFemRuntime {
        resolved_device: resolved_device.to_owned(),
        gpu_uuid,
    })
}

fn require_real_directory(path: &Path) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("inspect worker output parent `{}`", path.display()))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        bail!(
            "worker output parent `{}` must be a real directory",
            path.display()
        );
    }
    Ok(path.to_path_buf())
}

fn ensure_real_child_directory(parent: &Path, name: &str) -> Result<PathBuf> {
    fullmag_session::repository_path::validate_store_id(name)
        .context("worker output path component is invalid")?;
    let path = parent.join(name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                bail!(
                    "worker output path `{}` must be a real directory",
                    path.display()
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir(&path)
                .with_context(|| format!("create worker output directory `{}`", path.display()))?;
            let metadata = fs::symlink_metadata(&path).with_context(|| {
                format!("reinspect worker output directory `{}`", path.display())
            })?;
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                bail!(
                    "worker output path `{}` must be a real directory",
                    path.display()
                );
            }
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("inspect worker output directory `{}`", path.display()));
        }
    }
    Ok(path)
}

pub(crate) fn existing_private_attempt_output_dir(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
) -> Result<PathBuf> {
    existing_private_attempt_output_dir_for_identity(
        store,
        claim.run_id.as_str(),
        claim.task_id.as_str(),
        claim.attempt_id.as_str(),
        claim.ownership_epoch.value(),
    )
}

pub(crate) fn existing_private_attempt_output_dir_for_identity(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
) -> Result<PathBuf> {
    for (value, label) in [(run_id, "run_id"), (task_id, "task_id"), (attempt_id, "attempt_id")] {
        fullmag_session::repository_path::validate_store_id(value)
            .with_context(|| format!("worker attempt {label} is invalid"))?;
    }
    if ownership_epoch == 0 {
        bail!("worker attempt ownership epoch must be positive");
    }
    let root = store.root();
    let runs_root = require_real_directory(&root.join("runs"))?;
    let run_root = require_real_directory(&runs_root.join(run_id))?;
    let worker_root = require_real_directory(&run_root.join("worker-attempts"))?;
    let task_root = require_real_directory(&worker_root.join(task_id))?;
    let attempt_root = require_real_directory(&task_root.join(attempt_id))?;
    require_real_directory(&attempt_root.join(format!("epoch-{ownership_epoch}")))
}

/// Establish the narrow prelaunch-failure proof from the attempt receipts and
/// the durable worker inbox. The caller verifies the catalog against the
/// accepted Study before relying on this evidence.
pub(crate) fn prelaunch_failure_proves_applied_start(
    store: &SessionStore,
    catalog: &fullmag_session::FmsRunCatalog,
    task: &fullmag_session::FmsTaskCatalogEntry,
) -> Result<bool> {
    let (Some(attempt_id), Some(ownership_epoch)) =
        (task.attempt_id.as_deref(), task.ownership_epoch)
    else {
        return Ok(false);
    };
    let read_transaction = store.read_transaction()?;
    let current_catalog = store
        .read_run_catalog(&catalog.run_id)?
        .context("prelaunch failure run catalog disappeared")?;
    if &current_catalog != catalog {
        bail!("prelaunch failure run catalog changed since its projection snapshot");
    }
    let attempt = match existing_private_attempt_output_dir_for_identity(
        store,
        catalog.run_id.as_str(),
        &task.task_id,
        attempt_id,
        ownership_epoch,
    ) {
        Ok(path) => path,
        Err(error) if is_not_found_error(&error) => return Ok(false),
        Err(error) => return Err(error),
    };
    let Some(started) = read_attempt_receipt::<WorkerExecutionStartedReceipt>(
        &attempt,
        WORKER_EXECUTION_STARTED_RECEIPT,
    )? else {
        return Ok(false);
    };
    let Some(failure) = read_attempt_receipt::<WorkerPrelaunchFailedReceipt>(
        &attempt,
        WORKER_PRELAUNCH_FAILED_RECEIPT,
    )? else {
        return Ok(false);
    };
    let claim = &started.identity.claim;
    if failure.error.trim().is_empty()
        || !started.identity.matches_same_attempt(&failure.identity)
        || claim.run_id.as_str() != catalog.run_id.as_str()
        || claim.task_id.as_str() != task.task_id.as_str()
        || claim.attempt_id.as_str() != attempt_id
        || claim.ownership_epoch.value() != ownership_epoch
        || task.resource_id.as_deref() != Some(claim.lease.resource_id.as_str())
    {
        bail!("prelaunch failure receipts differ from the current run task attempt");
    }

    // The actual prelaunch storage failure is published before any solver
    // output exists. Unknown files and directories fail closed, including
    // live magnetization sidecars with their own file names.
    let mut receipt_count = 0;
    for entry in fs::read_dir(&attempt).context("list prelaunch failure attempt evidence")? {
        let entry = entry.context("read prelaunch failure attempt entry")?;
        receipt_count += 1;
        if receipt_count > 2 {
            bail!("prelaunch failure attempt contains extra execution evidence");
        }
        let name = entry.file_name().into_string()
            .map_err(|_| anyhow::anyhow!("prelaunch failure attempt has a non-UTF8 entry"))?;
        if !matches!(name.as_str(), WORKER_EXECUTION_STARTED_RECEIPT | WORKER_PRELAUNCH_FAILED_RECEIPT) {
            bail!("prelaunch failure attempt contains unexpected execution evidence");
        }
        let metadata = fs::symlink_metadata(entry.path())
            .context("inspect prelaunch failure attempt evidence")?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            bail!("prelaunch failure attempt receipts must be regular files");
        }
    }
    if receipt_count != 2 {
        bail!("prelaunch failure attempt must contain exactly two receipts");
    }

    let empty_checkpoint = fullmag_application::WorkerCommandInbox::new(claim).checkpoint();
    let inbox_path = fullmag_session::FmsWorkerInboxRecord::new(
        serde_json::to_value(empty_checkpoint)?,
    )?
    .relative_path()?;
    let inbox_bytes = fullmag_session::repository_path::read_bounded_regular_file(
        store.root(),
        &inbox_path,
        usize::try_from(fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES)
            .context("worker inbox metadata budget does not fit in memory")?,
    )
    .context("read bounded durable worker inbox for prelaunch failure proof")?;
    let record: fullmag_session::FmsWorkerInboxRecord = serde_json::from_slice(&inbox_bytes)
        .context("decode durable worker inbox for prelaunch failure proof")?;
    record.validate().context("validate durable worker inbox record")?;
    if record.relative_path()? != inbox_path {
        bail!("prelaunch failure worker inbox path differs from its claim");
    }
    let checkpoint = serde_json::from_value(record.payload)
        .context("decode typed worker inbox checkpoint for prelaunch failure proof")?;
    let inbox = fullmag_application::WorkerCommandInbox::restore(claim, checkpoint)
        .context("restore typed worker inbox for prelaunch failure proof")?;
    let checkpoint = inbox.checkpoint();
    if checkpoint.pending.is_some() || checkpoint.claim != claim.identity() {
        bail!("prelaunch failure worker inbox has an uncertain or foreign command");
    }
    let starts = checkpoint.applied.iter()
        .filter(|command| matches!(&command.command, fullmag_application::WorkerCommand::Start))
        .collect::<Vec<_>>();
    if starts.len() != 1 {
        bail!("prelaunch failure worker inbox must contain exactly one applied Start");
    }
    let start = starts[0];
    if start.message_id != started.identity.start_message_id
        || start.sequence != started.identity.start_sequence
        || !start.claim.matches_claim(claim)
    {
        bail!("prelaunch failure Started receipt differs from its applied Start");
    }
    drop(read_transaction);
    validate_reported_native_failure_started(store, &attempt, claim, start)
        .context("validate prelaunch failure Started receipt against the accepted plan")?;
    Ok(true)
}

pub(crate) fn write_immutable_attempt_receipt<T: Serialize>(
    attempt_output_dir: &Path,
    file_name: &str,
    receipt: &T,
) -> Result<()> {
    let path = attempt_output_dir.join(file_name);
    let bytes = serde_json::to_vec_pretty(receipt).context("serialize worker execution receipt")?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .with_context(|| format!("create immutable worker receipt `{}`", path.display()))?;
    file.write_all(&bytes)
        .with_context(|| format!("write worker receipt `{}`", path.display()))?;
    file.sync_all()
        .with_context(|| format!("sync worker receipt `{}`", path.display()))?;
    drop(file);
    #[cfg(unix)]
    std::fs::File::open(attempt_output_dir)?.sync_all()?;
    Ok(())
}

pub(crate) fn read_attempt_receipt<T: serde::de::DeserializeOwned>(
    attempt_output_dir: &Path,
    file_name: &str,
) -> Result<Option<T>> {
    let path = attempt_output_dir.join(file_name);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("inspect `{}`", path.display())),
    };
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("worker receipt `{}` must be a regular file", path.display());
    }
    if metadata.len() > fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES {
        bail!("worker receipt exceeds existing control-document metadata budget");
    }
    let bytes = read_explicit_runner_artifact(attempt_output_dir,file_name,
        fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES)?;
    let receipt = serde_json::from_slice(&bytes)
        .with_context(|| format!("parse worker receipt `{}`", path.display()))?;
    Ok(Some(receipt))
}

pub(crate) fn worker_execution_receipt_identity(
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    case_id: &str,
) -> Result<WorkerExecutionReceiptIdentity> {
    worker_execution_identity_from_plan(start, &accepted_step.claim, &accepted_step.execution_plan, case_id)
}

fn accepted_state_ref_from_runner_snapshot(
    attempt_output_dir: &Path,
    accepted_step: &AcceptedWorkerStep,
    required_for_supported_lane: bool,
) -> Result<Option<AcceptedStateRef>> {
    if matches!(
        &accepted_step.execution_plan.backend_plan,
        fullmag_ir::BackendPlanIR::FdmMultilayer(_)
    ) {
        return accepted_fdm_multilayer_observation_state_ref(
            attempt_output_dir,
            accepted_step,
            required_for_supported_lane,
        );
    }
    let fullmag_ir::BackendPlanIR::Fdm(fdm_plan) = &accepted_step.execution_plan.backend_plan
    else {
        return Ok(None);
    };
    let requested_device = accepted_step
        .resolved_input
        .requested_execution
        .device
        .as_str();
    let accepted_cuda_frozen = requested_device == "gpu"
        && accepted_step.resolved_input.frozen_stage_context.is_some();
    if !fdm_plan.spin_transport_plans.is_empty()
        || (fdm_plan.frozen_spins.is_some() && !accepted_cuda_frozen)
    {
        return Ok(None);
    }
    if requested_device == "gpu"
        && (!fdm_plan.fdm_gpu_charge_transports.is_empty()
            || fdm_plan.temperature.unwrap_or(0.0) > 0.0
            || fdm_plan.thermal_seed_config.is_some())
    {
        return Ok(None);
    }
    let snapshot_file = match requested_device {
        "cpu" => FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE,
        "gpu" => FDM_GPU_ACCEPTED_STATE_SNAPSHOT_FILE,
        _ => return Ok(None),
    };
    let snapshot_path = attempt_output_dir.join(snapshot_file);
    match fs::symlink_metadata(&snapshot_path) {
        Ok(_) => {}
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && !required_for_supported_lane =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "inspect accepted state snapshot `{}`",
                    snapshot_path.display()
                )
            });
        }
    }
    let bytes = read_explicit_runner_artifact(attempt_output_dir, snapshot_file, 64 * 1024)
        .with_context(|| format!("read accepted FDM {requested_device} state snapshot"))?;
    let (clock, clock_digest, state_digest) = match requested_device {
        "cpu" => {
            let snapshot: FdmCpuAcceptedStateSnapshotV1 =
                serde_json::from_slice(&bytes).context("decode accepted FDM CPU state snapshot")?;
            snapshot
                .validate()
                .map_err(|error| anyhow::anyhow!(error.to_string()))
                .context("validate accepted FDM CPU state snapshot")?;
            (snapshot.clock, snapshot.clock_digest, snapshot.state_digest)
        }
        "gpu" => {
            let snapshot: FdmGpuAcceptedStateSnapshotV1 =
                serde_json::from_slice(&bytes).context("decode accepted FDM GPU state snapshot")?;
            snapshot
                .validate()
                .map_err(|error| anyhow::anyhow!(error.to_string()))
                .context("validate accepted FDM GPU state snapshot")?;
            (snapshot.clock, snapshot.clock_digest, snapshot.state_digest)
        }
        _ => unreachable!("requested device was matched above"),
    };

    let plan_digest = format!(
        "sha256:{}",
        fullmag_session::canonical_json_sha256(&serde_json::json!({
            "schema_version": "fullmag.accepted-state-plan.v1",
            "problem": &accepted_step.problem,
            "execution_plan": &accepted_step.execution_plan,
            "requested_execution": &accepted_step.resolved_input.requested_execution,
        }))
    );
    let reference = AcceptedStateRef {
        id: AcceptedStateId {
            run_id: accepted_step.claim.run_id.as_str().to_string(),
            stage_id: Some(accepted_step.step_id.clone()),
            accepted_step: clock.accepted_step,
            clock_digest,
            state_digest,
            domain_digest: accepted_step
                .resolved_input
                .preparation
                .plan_fingerprint
                .clone(),
            plan_digest,
        },
        generation: AcceptedStateGeneration {
            runtime_epoch: accepted_step.claim.ownership_epoch.value(),
            accepted_revision: clock.accepted_step,
        },
    };
    reference
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .with_context(|| format!("validate accepted FDM {requested_device} state reference"))?;
    Ok(Some(reference))
}

fn accepted_fdm_multilayer_observation_state_ref(
    attempt_output_dir: &Path,
    accepted_step: &AcceptedWorkerStep,
    required_for_supported_lane: bool,
) -> Result<Option<AcceptedStateRef>> {
    let requested_device = accepted_step
        .resolved_input
        .requested_execution
        .device
        .as_str();
    let snapshot_path = attempt_output_dir.join(FDM_MULTILAYER_OBSERVATION_SNAPSHOT_FILE);
    match fs::symlink_metadata(&snapshot_path) {
        Ok(_) => {}
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound && !required_for_supported_lane =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "inspect FDM multilayer observation snapshot `{}`",
                    snapshot_path.display()
                )
            });
        }
    }
    let snapshot_bytes = read_explicit_runner_artifact(
        attempt_output_dir,
        FDM_MULTILAYER_OBSERVATION_SNAPSHOT_FILE,
        64 * 1024,
    )
    .context("read FDM multilayer observation snapshot")?;
    let snapshot: FdmMultilayerObservationSnapshotV1 =
        serde_json::from_slice(&snapshot_bytes)
            .context("decode FDM multilayer observation snapshot")?;
    snapshot
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate FDM multilayer observation snapshot")?;
    let expected_lane = match requested_device {
        "cpu" => FdmMultilayerObservationLane::Cpu,
        "gpu" => FdmMultilayerObservationLane::Gpu,
        _ => return Ok(None),
    };
    if snapshot.execution_lane != expected_lane {
        bail!(
            "accepted FDM multilayer observation has unsupported requested/resolved lane binding ({requested_device}, {})",
            snapshot.execution_engine
        );
    }

    let canonical_layout = fullmag_runner::study_magnetization_layout_for_plan(
        &accepted_step.execution_plan,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("resolve canonical accepted FDM multilayer state layout")?;
    let state_bytes = read_explicit_runner_artifact(
        attempt_output_dir,
        RUNNER_FINAL_STATE_FILE,
        accepted_step.claim.lease.budget.storage_bytes,
    )
    .context("read FDM multilayer terminal magnetization artifact")?;
    let decoded = fullmag_application::decode_study_artifact_bytes(
        "state",
        fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
        fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
        &state_bytes,
    )
    .context("decode FDM multilayer terminal magnetization artifact")?;
    let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
        bail!("FDM multilayer state codec did not produce magnetization");
    };
    let state_engine = state
        .provenance
        .get("execution_engine")
        .and_then(serde_json::Value::as_str)
        .context("FDM multilayer terminal magnetization has no actual execution engine")?;
    let lossy_fallback = state
        .provenance
        .get("lossy_fallback_used")
        .and_then(serde_json::Value::as_bool);
    if state_engine != snapshot.execution_engine
        || state
            .provenance
            .get("resolved_fallback")
            .is_some_and(|value| !value.is_null())
        || lossy_fallback != Some(false)
    {
        bail!("FDM multilayer terminal magnetization has a different or fallback execution identity");
    }
    if state.layout != canonical_layout {
        bail!("FDM multilayer terminal magnetization layout differs from the accepted plan");
    }
    fullmag_runner::materialize_study_magnetization_input(
        &accepted_step.execution_plan,
        &state.layout,
        &state.values,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("validate exact FDM multilayer terminal sample count and layout")?;
    snapshot
        .validate_against(&state.layout, &state.values)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("bind FDM multilayer observation snapshot to terminal magnetization")?;
    let state_dt = (state.solver_dt_s > 0.0).then_some(state.solver_dt_s);
    if snapshot.clock.accepted_step != state.step
        || snapshot.clock.time_seconds.to_bits() != state.time_s.to_bits()
        || snapshot.clock.dt_seconds.map(f64::to_bits) != state_dt.map(f64::to_bits)
    {
        bail!("FDM multilayer observation clock differs from terminal magnetization artifact");
    }

    let plan_digest = format!(
        "sha256:{}",
        fullmag_session::canonical_json_sha256(&serde_json::json!({
            "schema_version": "fullmag.accepted-state-plan.v1",
            "problem": &accepted_step.problem,
            "execution_plan": &accepted_step.execution_plan,
            "requested_execution": &accepted_step.resolved_input.requested_execution,
        }))
    );
    let reference = AcceptedStateRef {
        id: AcceptedStateId {
            run_id: accepted_step.claim.run_id.as_str().to_string(),
            stage_id: Some(accepted_step.step_id.clone()),
            accepted_step: snapshot.clock.accepted_step,
            clock_digest: snapshot.clock_digest,
            state_digest: snapshot.state_digest,
            domain_digest: accepted_step
                .resolved_input
                .preparation
                .plan_fingerprint
                .clone(),
            plan_digest,
        },
        generation: AcceptedStateGeneration {
            runtime_epoch: accepted_step.claim.ownership_epoch.value(),
            accepted_revision: snapshot.clock.accepted_step,
        },
    };
    reference
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate accepted FDM multilayer observation state reference")?;
    Ok(Some(reference))
}

fn collect_fdm_cpu_observation_source(
    attempt_output_dir: &Path,
    accepted_step: &AcceptedWorkerStep,
    accepted_state_ref: Option<&AcceptedStateRef>,
    max_output_bytes: u64,
) -> Result<Option<ObservationSourcePayload>> {
    let Some(grid_cells) = fdm_cpu_observation_grid(accepted_step) else {
        return Ok(None);
    };
    let accepted_state_ref = accepted_state_ref
        .cloned()
        .context("supported FDM CPU observation source has no accepted state reference")?;
    let snapshot_bytes = read_explicit_runner_artifact(
        attempt_output_dir,
        FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE,
        max_output_bytes,
    )
    .context("read FDM CPU observation accepted-state snapshot")?;
    let state_bytes = read_explicit_runner_artifact(
        attempt_output_dir,
        RUNNER_FINAL_STATE_FILE,
        max_output_bytes,
    )
    .context("read FDM CPU observation terminal state")?;
    let payload = ObservationSourcePayload {
        accepted_state_ref,
        snapshot_bytes,
        state_bytes,
        grid_cells,
    };
    payload
        .validate()
        .context("validate FDM CPU observation source before worker receipt")?;
    let snapshot: FdmCpuAcceptedStateSnapshotV1 =
        serde_json::from_slice(&payload.snapshot_bytes)
            .context("decode FDM CPU observation snapshot for adapter proof")?;
    let state = fullmag_application::decode_study_artifact_bytes(
        "state",
        fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
        fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
        &payload.state_bytes,
    )
    .context("decode FDM CPU observation terminal state for adapter proof")?;
    let DecodedStudyArtifact::MagnetizationState(state) = state else {
        bail!("FDM CPU observation state codec did not produce magnetization");
    };
    fullmag_runner::ObservationRuntime::from_fdm_cpu_accepted_state(
        payload.accepted_state_ref.id.clone(),
        snapshot,
        payload.grid_cells,
        state.values,
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
    .context("materialize isolated FDM CPU ObservationRuntime before publication")?;
    Ok(Some(payload))
}


fn collect_terminal_study_publication(store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot, step: &AcceptedWorkerStep,
    plan: &ExecutionPlanIR, root: &Path, outputs: &[StudyOutputPayload])
    -> Result<Option<fullmag_runtime_control::PreparedTerminalPublicationV4>> {
    let fullmag_ir::BackendPlanIR::Fdm(fdm) = &plan.backend_plan else { return Ok(None); };
    if !fdm.spin_transport_plans.iter().any(|transport|transport.fdm_cpu_double_transient.is_some()) { return Ok(None); }
    if step.resolved_input.frozen_stage_context.is_none() { bail!("M3 terminal source lacks admitted full activation history"); }
    let maximum = step.claim.lease.budget.storage_bytes.min(64*1024*1024);
    let snapshot_bytes = read_explicit_runner_artifact(root,fullmag_runner::FDM_CPU_ACCEPTED_STATE_SNAPSHOT_FILE_V2,64*1024)?;
    let snapshot = fullmag_runner::FdmCpuAcceptedStateSnapshotV2::decode_metadata(&snapshot_bytes)
        .map_err(|error|anyhow::anyhow!(error.to_string()))?;
    let mut total = snapshot_bytes.len() as u64;
    let mut primary_preimages = Vec::with_capacity(4);
    for (id,_,path) in fullmag_runner::TERMINAL_PRIMARY_ROLES {
        let semantic = snapshot.primary_carriers.iter().find(|carrier|carrier.carrier_id==id).context("terminal semantic role missing")?;
        if semantic.byte_count>maximum { bail!("terminal primary exceeds bounded artifact budget"); }
        total = total.checked_add(semantic.byte_count).context("terminal primary byte count overflow")?;
        if total>step.claim.lease.budget.storage_bytes { bail!("terminal primary package exceeds admitted storage budget"); }
        let bytes = read_explicit_runner_artifact(root,path,semantic.byte_count)?;
        if bytes.len() as u64 != semantic.byte_count || fullmag_session::hex_sha256(&bytes)!=semantic.preimage_sha256 {
            bail!("terminal primary artifact differs from its exact semantic raw binding");
        }
        primary_preimages.push(fullmag_runner::TerminalPrimaryPreimage {carrier_id:id.into(),bytes});
    }
    let legacy_m=read_explicit_runner_artifact(root,RUNNER_FINAL_STATE_FILE,maximum)?;
    let decoded=fullmag_application::decode_study_artifact_bytes("state",fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
        fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,&legacy_m)?;
    let DecodedStudyArtifact::MagnetizationState(sample)=decoded else {bail!("terminal raw M has another codec");};
    if sample.step>snapshot.clock.accepted_step || !fullmag_runner::terminal_output_times_coalesce(sample.time_s,snapshot.clock.time_seconds) {
        bail!("legacy sampled M clock is not an alias of the actual terminal primary bundle");
    }
    let state_bytes=fullmag_application::materialize_study_state_at_terminal_clock(&legacy_m,snapshot.clock)?;
    let source = fullmag_runtime_control::ObservationSourcePayloadV2 {snapshot_bytes,
        state_bytes,primary_preimages,
        coverage_bytes:read_explicit_runner_artifact(root,"solver/terminal_output_coverage.v1.json",fullmag_session::MAX_OUTPUT_HISTORY_METADATA_BYTES)?,
    };
    fullmag_runtime_control::prepare_terminal_study_publication(store,accepted,step,plan,&source,outputs,root).map(Some)
}

fn fdm_cpu_observation_grid(accepted_step: &AcceptedWorkerStep) -> Option<[u32; 3]> {
    let fullmag_ir::BackendPlanIR::Fdm(fdm_plan) = &accepted_step.execution_plan.backend_plan
    else {
        return None;
    };
    (accepted_step.resolved_input.requested_execution.device == "cpu"
        && fdm_plan.spin_transport_plans.is_empty()
        && fdm_plan.frozen_spins.is_none())
    .then_some(fdm_plan.grid.cells)
}

#[derive(Clone, Copy)]
enum WorkerOutputContract<'plan> {
    Legacy,
    FdmGpuCharge(&'plan str),
    RetainedCurrentV6,
    RetainedAssetFieldV7,
    RetainedDirectV7,
}

impl<'plan> WorkerOutputContract<'plan> {
    fn for_fdm(plan: &'plan fullmag_ir::BackendPlanIR) -> Self {
        fdm_gpu_charge::module_id(plan).map_or(Self::Legacy, Self::FdmGpuCharge)
    }
}

fn expected_output_binding(
    port: &StudyOutputPort,
) -> Result<(&'static str, &'static str, &'static str)> {
    expected_output_binding_for_contract(port, WorkerOutputContract::Legacy)
}

fn expected_output_binding_for_contract(
    port: &StudyOutputPort,
    contract: WorkerOutputContract<'_>,
) -> Result<(&'static str, &'static str, &'static str)> {
    if matches!(contract, WorkerOutputContract::FdmGpuCharge(_))
        && !matches!(port.data_kind, StudyPortDataKind::InitialState | StudyPortDataKind::State)
    {
        bail!("stationary FDM GPU charge transport cannot produce output `{}`", port.port_id);
    }
    if matches!(contract, WorkerOutputContract::RetainedCurrentV6 | WorkerOutputContract::RetainedAssetFieldV7 | WorkerOutputContract::RetainedDirectV7) {
        if port.port_id != fullmag_authoring::ANTENNA_INSPECTION_OUTPUT_PORT_ID
            || port.data_kind != StudyPortDataKind::Artifact {
            bail!("retained-current worker permits only its inspection Artifact output");
        }
        return Ok(("artifact",
            fullmag_antenna_artifacts::retained_current::RETAINED_CURRENT_FIELD_CODEC_ID,
            if matches!(contract, WorkerOutputContract::RetainedDirectV7) {
                fullmag_antenna_artifacts::retained_current::RETAINED_CURRENT_FIELD_CODEC_VERSION_V2
            } else { fullmag_antenna_artifacts::retained_current::RETAINED_CURRENT_FIELD_CODEC_VERSION }));
    }
    match port.data_kind {
        StudyPortDataKind::Artifact if port.port_id == fullmag_application::MODAL_EIGEN_OUTPUT_PORT => Ok((
            "artifact", fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID,
            fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_VERSION,
        )),
        StudyPortDataKind::Artifact if port.port_id == fullmag_application::FEM_RELAX_STAGE_HANDOFF_PORT_ID => Ok((
            "artifact", fullmag_application::FEM_RELAX_STAGE_HANDOFF_CODEC_ID,
            fullmag_application::FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
        )),
        StudyPortDataKind::Artifact if port.port_id == "response" => Ok((
            "artifact", fullmag_application::FREQUENCY_RESPONSE_INDEX_CODEC_ID,
            fullmag_application::FREQUENCY_RESPONSE_CODEC_VERSION,
        )),
        StudyPortDataKind::Artifact if port.port_id.strip_prefix("response-frequency-")
            .and_then(|suffix| suffix.parse::<u64>().ok())
            .is_some_and(|index| port.port_id == format!("response-frequency-{index:06}")) => Ok((
            "artifact", fullmag_application::FREQUENCY_RESPONSE_POINT_CODEC_ID,
            fullmag_application::FREQUENCY_RESPONSE_CODEC_VERSION,
        )),
        StudyPortDataKind::Artifact if port.port_id == "inspection" => Ok((
            "artifact", fullmag_application::ANTENNA_INSPECTION_BUNDLE_CODEC_ID,
            fullmag_application::ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION,
        )),
        StudyPortDataKind::InitialState => Ok((
            "initial_state",
            fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
            fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
        )),
        StudyPortDataKind::State => Ok((
            "state",
            fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
            fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
        )),
        StudyPortDataKind::Scalar if port.port_id == "total_energy" => Ok((
            "scalar",
            fullmag_application::STUDY_SCALAR_CODEC_ID,
            fullmag_application::STUDY_SCALAR_CODEC_VERSION,
        )),
        StudyPortDataKind::Artifact
            if port.port_id == fullmag_authoring::ANTENNA_INSPECTION_OUTPUT_PORT_ID =>
        {
            Ok((
                "artifact",
                fullmag_application::STUDY_ANTENNA_INSPECTION_CODEC_ID,
                fullmag_application::STUDY_ANTENNA_INSPECTION_CODEC_VERSION,
            ))
        }
        unsupported => bail!(
            "accepted worker receipt has no output binding for `{unsupported:?}` port `{}`",
            port.port_id
        ),
    }
}

fn frozen_output_binding(port: &StudyOutputPort, codec_id: &str, version: &str) -> bool {
    matches!(port.data_kind, StudyPortDataKind::State | StudyPortDataKind::InitialState)
        && codec_id == fullmag_application::STUDY_FROZEN_STATE_CODEC_ID
        && version == fullmag_application::STUDY_FROZEN_STATE_CODEC_VERSION
}

fn legacy_modal_output_binding(port: &StudyOutputPort, codec_id: &str, version: &str) -> bool {
    port.data_kind == StudyPortDataKind::Artifact
        && port.port_id == fullmag_application::MODAL_EIGEN_OUTPUT_PORT
        && codec_id == fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_ID
        && version == fullmag_application::MODAL_EIGEN_BUNDLE_CODEC_VERSION
}

fn persist_completed_worker_execution(
    store: &SessionStore,
    attempt_output_dir: &Path,
    identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    status: RunStatus,
    completed_step_count: usize,
    outputs: &[StudyOutputPayload],
    accepted_state_ref: Option<&AcceptedStateRef>,
    observation_source: Option<&ObservationSourcePayload>,
    terminal_stats: Option<&fullmag_runner::StepStats>,
    completion: Option<&fullmag_ir::StageCompletionIR>,
) -> Result<()> {
    persist_completed_worker_execution_with_terminal(store,attempt_output_dir,identity,declared_outputs,
        status,completed_step_count,outputs,accepted_state_ref,observation_source,None,terminal_stats,completion)
}

fn persist_completed_worker_execution_with_terminal(
    store: &SessionStore,
    attempt_output_dir: &Path,
    identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    status: RunStatus,
    completed_step_count: usize,
    outputs: &[StudyOutputPayload],
    accepted_state_ref: Option<&AcceptedStateRef>,
    observation_source: Option<&ObservationSourcePayload>,
    terminal_publication: Option<&fullmag_runtime_control::PreparedTerminalPublicationV4>,
    terminal_stats: Option<&fullmag_runner::StepStats>,
    completion: Option<&fullmag_ir::StageCompletionIR>,
) -> Result<()> {
    persist_completed_worker_execution_with_contract(store, attempt_output_dir, identity,
        declared_outputs, status, completed_step_count, outputs, accepted_state_ref,
        observation_source, terminal_publication, terminal_stats, completion, WorkerOutputContract::Legacy)
}

fn persist_completed_worker_execution_with_contract(
    store: &SessionStore,
    attempt_output_dir: &Path,
    identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    status: RunStatus,
    completed_step_count: usize,
    outputs: &[StudyOutputPayload],
    accepted_state_ref: Option<&AcceptedStateRef>,
    observation_source: Option<&ObservationSourcePayload>,
    terminal_publication: Option<&fullmag_runtime_control::PreparedTerminalPublicationV4>,
    terminal_stats: Option<&fullmag_runner::StepStats>,
    completion: Option<&fullmag_ir::StageCompletionIR>,
    output_contract: WorkerOutputContract<'_>,
) -> Result<()> {
    if matches!(output_contract, WorkerOutputContract::RetainedCurrentV6 | WorkerOutputContract::RetainedAssetFieldV7 | WorkerOutputContract::RetainedDirectV7)
        && (declared_outputs.len() != 1 || outputs.len() != 1
            || status != RunStatus::Completed || completed_step_count != 1
            || accepted_state_ref.is_some() || observation_source.is_some()
            || terminal_publication.is_some() || terminal_stats.is_some() || completion.is_some()) {
        bail!("retained-current completion cannot contain magnetic state or another output shape");
    }
    let mut declared = BTreeMap::new();
    for port in declared_outputs {
        if declared.insert(port.port_id.as_str(), port).is_some() {
            bail!(
                "accepted worker declares duplicate output port `{}`",
                port.port_id
            );
        }
    }
    let mut output_refs = Vec::with_capacity(outputs.len());
    let mut seen = BTreeSet::new();
    let mut unique_object_sizes = BTreeMap::new();
    for output in outputs {
        let object_ref = fullmag_application::study_artifact_content_sha256(&output.bytes);
        unique_object_sizes.entry(object_ref).or_insert(
            u64::try_from(output.bytes.len())
                .context("accepted worker output byte count overflowed")?,
        );
    }
    if let Some(source) = observation_source {
        source.validate()?;
        if accepted_state_ref != Some(&source.accepted_state_ref) {
            bail!("worker observation source differs from accepted state reference");
        }
        for bytes in [&source.snapshot_bytes, &source.state_bytes] {
            let object_ref = fullmag_application::study_artifact_content_sha256(bytes);
            unique_object_sizes.entry(object_ref).or_insert(
                u64::try_from(bytes.len())
                    .context("accepted worker observation byte count overflowed")?,
            );
        }
    }
    let terminal_stats = terminal_stats.and_then(|stats| {
        let validation = accepted_state_ref
            .context("terminal scalar statistics require an accepted state reference")
            .and_then(|reference| validate_terminal_stats_binding(stats, reference, &identity.claim))
            .and_then(|()| {
                let length = serde_json::to_vec(stats)?.len() as u64;
                if length > 256 * 1024 {
                    bail!("terminal scalar statistics exceed their bounded receipt budget");
                }
                Ok(())
            });
        match validation {
            Ok(()) => Some(stats),
            Err(error) => {
                tracing::warn!(error = %error, "accepted terminal scalar statistics omitted; physical result remains complete");
                None
            }
        }
    });
    let unique_byte_count = unique_object_sizes
        .values()
        .try_fold(0_u64, |total, size| total.checked_add(*size))
        .context("accepted worker persisted byte count overflowed")?;
    if unique_byte_count > identity.claim.lease.budget.storage_bytes {
        bail!("accepted worker persisted artifacts exceed the attempt storage budget");
    }
    for output in outputs {
        if !seen.insert(output.port_id.as_str()) {
            bail!(
                "accepted worker output port `{}` is duplicated",
                output.port_id
            );
        }
        let port = declared.get(output.port_id.as_str()).with_context(|| {
            format!("accepted worker output `{}` is undeclared", output.port_id)
        })?;
        let (data_kind, codec_id, codec_version) = expected_output_binding_for_contract(port, output_contract)?;
        if output.case_id != identity.case_id
            || ((output.codec_id != codec_id || output.codec_version != codec_version)
                && !frozen_output_binding(port, &output.codec_id, &output.codec_version))
        {
            bail!("accepted worker output codec version is not registered");
        }
        let object_ref = retry_store_writer_busy(|| store.cas().put(&output.bytes))?;
        output_refs.push(WorkerExecutionOutputReference {
            port_id: output.port_id.clone(),
            case_id: output.case_id.clone(),
            data_kind: data_kind.into(),
            codec_id: output.codec_id.clone(),
            codec_version: output.codec_version.clone(),
            object_ref,
            byte_count: u64::try_from(output.bytes.len())
                .context("accepted worker output byte count overflowed")?,
        });
    }
    if seen.len() != declared.len() {
        bail!("accepted worker execution produced an incomplete output set");
    }
    let observation_source = observation_source
        .map(|source| -> Result<WorkerObservationSourceReference> {
            let snapshot_object_ref =
                retry_store_writer_busy(|| store.cas().put(&source.snapshot_bytes))?;
            let state_object_ref =
                retry_store_writer_busy(|| store.cas().put(&source.state_bytes))?;
            Ok(WorkerObservationSourceReference {
                accepted_state_ref: source.accepted_state_ref.clone(),
                snapshot_object_ref,
                snapshot_byte_count: u64::try_from(source.snapshot_bytes.len())
                    .context("observation snapshot byte count overflowed")?,
                state_object_ref,
                state_byte_count: u64::try_from(source.state_bytes.len())
                    .context("observation state byte count overflowed")?,
                grid_cells: source.grid_cells,
            })
        })
        .transpose()?;
    if let Some(terminal) = terminal_publication {
        if status != RunStatus::Completed || observation_source.is_some()
            || accepted_state_ref != Some(&terminal.manifest.accepted_state_ref) {
            bail!("terminal completed receipt has incompatible legacy observation fields");
        }
    }
    if let Some(completion) = completion {
        crate::accepted_field_materialization_worker::validate_completion(completion)?;
        if status != RunStatus::Completed || accepted_state_ref.is_none() {
            bail!("completion evidence requires a completed exact accepted state");
        }
    }
    let receipt = WorkerExecutionCompletedReceiptV4 {
        schema_version: "fullmag.accepted_worker_execution.v4".into(),
        identity: identity.clone(), status, completed_step_count, outputs: output_refs,
        accepted_state_ref: accepted_state_ref.cloned(), observation_source,
        terminal_publication: terminal_publication.cloned(), terminal_stats: terminal_stats.cloned(),
        completion: completion.cloned(),
    };
    if serde_json::to_vec_pretty(&receipt)?.len() as u64 > fullmag_session::MAX_TERMINAL_CATALOG_METADATA_BYTES {
        bail!("completed worker receipt exceeds the existing bounded metadata owner");
    }
    write_immutable_attempt_receipt(attempt_output_dir, WORKER_EXECUTION_COMPLETED_RECEIPT, &receipt)
}

fn validate_terminal_stats_binding(
    stats: &fullmag_runner::StepStats,
    accepted_state_ref: &AcceptedStateRef,
    claim: &fullmag_application::TaskClaim,
) -> Result<()> {
    crate::accepted_field_materialization_worker::validate_scalar_row_stats(stats)?;
    accepted_state_ref
        .validate()
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let clock = fullmag_quantities::ObservationClock {
        accepted_step: stats.step,
        time_seconds: stats.time,
        dt_seconds: (stats.dt > 0.0).then_some(stats.dt),
    };
    clock.validate().map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if accepted_state_ref.id.run_id != claim.run_id.as_str()
        || accepted_state_ref.generation.runtime_epoch != claim.ownership_epoch.value()
        || accepted_state_ref.id.accepted_step != stats.step
        || accepted_state_ref.id.clock_digest
            != clock.digest().map_err(|error| anyhow::anyhow!(error.to_string()))?
    {
        bail!("terminal scalar statistics differ from the exact accepted state clock or claim");
    }
    Ok(())
}

fn terminal_stats_is_recordable(
    stats: &fullmag_runner::StepStats,
    accepted_state_ref: &AcceptedStateRef,
    claim: &fullmag_application::TaskClaim,
) -> bool {
    let validation = validate_terminal_stats_binding(stats, accepted_state_ref, claim)
        .and_then(|()| {
            if serde_json::to_vec(stats)?.len() as u64 > 256 * 1024 {
                bail!("terminal scalar statistics exceed their bounded receipt budget");
            }
            Ok(())
        });
    if let Err(error) = validation {
        tracing::warn!(error = %error,
            "accepted terminal scalar statistics omitted; physical result remains complete");
        return false;
    }
    true
}

fn terminal_stats_identity(
    stats: Option<&fullmag_runner::StepStats>,
) -> Result<Option<String>> {
    stats.map(|stats| {
        let value = serde_json::to_value(stats).context("serialize terminal scalar identity")?;
        Ok(fullmag_session::canonical_json_sha256(&value))
    }).transpose()
}

fn read_recovered_worker_object(
    store: &SessionStore,
    object_ref: &str,
    expected_bytes: u64,
    max_bytes: u64,
) -> Result<Vec<u8>> {
    if expected_bytes > max_bytes {
        bail!("recovered worker object exceeds its read budget");
    }
    let length = store
        .cas()
        .verified_length(object_ref)?
        .context("completed worker CAS object is missing")?;
    if length != expected_bytes {
        bail!("completed worker CAS object has a mismatched byte count");
    }
    if length == 0 {
        return Ok(Vec::new());
    }
    let range = store
        .cas()
        .get_verified_range(object_ref, 0, length, max_bytes)?
        .context("completed worker CAS object disappeared during recovery")?;
    if range.object_length != expected_bytes {
        bail!("completed worker CAS object changed length during recovery");
    }
    Ok(range.bytes)
}

fn read_completed_worker_receipt(
    attempt_output_dir: &Path,
    expected_identity: &WorkerExecutionReceiptIdentity,
) -> Result<WorkerExecutionCompletedReceiptWire> {
    let started: WorkerExecutionStartedReceipt =
        read_attempt_receipt(attempt_output_dir, WORKER_EXECUTION_STARTED_RECEIPT)?
            .context("existing attempt has no durable started receipt; refusing to rerun")?;
    if !started.identity.matches_same_attempt(expected_identity) {
        bail!("existing worker start receipt belongs to another command or claim");
    }
    read_attempt_receipt(attempt_output_dir, WORKER_EXECUTION_COMPLETED_RECEIPT)?.context(
        "worker outcome is unknown because no completed receipt exists; refusing to rerun",
    )
}

fn read_completed_worker_receipt_for_publication(
    store: &SessionStore,
    attempt_output_dir: &Path,
    expected_identity: &WorkerExecutionReceiptIdentity,
) -> Result<WorkerExecutionCompletedReceiptWire> {
    retry_store_writer_busy(|| {
        // Publication alone waits for the metadata writer. Existing read-only
        // callers may already hold a shared transaction and must never upgrade it.
        let _transaction = store.write_transaction()?;
        read_completed_worker_receipt(attempt_output_dir, expected_identity)
    })
}

fn recover_completed_worker_execution(
    store: &SessionStore,
    attempt_output_dir: &Path,
    expected_identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    max_output_bytes: u64,
    expected_accepted_state_ref: Option<&AcceptedStateRef>,
    expected_observation_grid: Option<[u32; 3]>,
) -> Result<AcceptedRunnerExecution> {
    recover_completed_worker_execution_with_contract(store, attempt_output_dir, expected_identity,
        declared_outputs, max_output_bytes, expected_accepted_state_ref, expected_observation_grid,
        WorkerOutputContract::Legacy)
}

fn recover_completed_worker_execution_with_contract(
    store: &SessionStore,
    attempt_output_dir: &Path,
    expected_identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    max_output_bytes: u64,
    expected_accepted_state_ref: Option<&AcceptedStateRef>,
    expected_observation_grid: Option<[u32; 3]>,
    output_contract: WorkerOutputContract<'_>,
) -> Result<AcceptedRunnerExecution> {
    let wire = read_completed_worker_receipt(attempt_output_dir, expected_identity)?;
    recover_completed_worker_execution_from_receipt(store, attempt_output_dir, expected_identity,
        declared_outputs, max_output_bytes, expected_accepted_state_ref, expected_observation_grid,
        output_contract, wire)
}

fn recover_completed_worker_execution_from_receipt(
    store: &SessionStore,
    attempt_output_dir: &Path,
    expected_identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    max_output_bytes: u64,
    expected_accepted_state_ref: Option<&AcceptedStateRef>,
    expected_observation_grid: Option<[u32; 3]>,
    output_contract: WorkerOutputContract<'_>,
    wire: WorkerExecutionCompletedReceiptWire,
) -> Result<AcceptedRunnerExecution> {
    let (completed, terminal_publication) = match wire {
        WorkerExecutionCompletedReceiptWire::V1(receipt) => (
            RecoveredWorkerExecutionReceipt {
                schema_version: receipt.schema_version, identity: receipt.identity, status: receipt.status,
                completed_step_count: receipt.completed_step_count, outputs: receipt.outputs,
                accepted_state_ref: receipt.accepted_state_ref, observation_source: receipt.observation_source,
                terminal_stats: None, completion: None,
            },
            None,
        ),
        WorkerExecutionCompletedReceiptWire::V2(receipt) => (
            RecoveredWorkerExecutionReceipt {
                schema_version: receipt.schema_version, identity: receipt.identity, status: receipt.status,
                completed_step_count: receipt.completed_step_count, outputs: receipt.outputs,
                accepted_state_ref: Some(receipt.accepted_state_ref), observation_source: None,
                terminal_stats: None, completion: None,
            },
            Some(receipt.terminal_publication),
        ),
        WorkerExecutionCompletedReceiptWire::V3(receipt) => (
            RecoveredWorkerExecutionReceipt {
                schema_version: receipt.schema_version, identity: receipt.identity, status: receipt.status,
                completed_step_count: receipt.completed_step_count, outputs: receipt.outputs,
                accepted_state_ref: receipt.accepted_state_ref, observation_source: receipt.observation_source,
                terminal_stats: receipt.terminal_stats, completion: None,
            },
            receipt.terminal_publication,
        ),
        WorkerExecutionCompletedReceiptWire::V4(receipt) => (
            RecoveredWorkerExecutionReceipt {
                schema_version: receipt.schema_version, identity: receipt.identity, status: receipt.status,
                completed_step_count: receipt.completed_step_count, outputs: receipt.outputs,
                accepted_state_ref: receipt.accepted_state_ref, observation_source: receipt.observation_source,
                terminal_stats: receipt.terminal_stats, completion: receipt.completion,
            },
            receipt.terminal_publication,
        ),
    };
    let terminal_receipt = terminal_publication.as_ref();
    let version_valid = match terminal_receipt {
        Some(terminal) => matches!(completed.schema_version.as_str(),
                "fullmag.accepted_worker_execution.v2" | "fullmag.accepted_worker_execution.v3" | "fullmag.accepted_worker_execution.v4")
            && completed.observation_source.is_none() && expected_observation_grid.is_none()
            && expected_accepted_state_ref.is_none()
            && completed.accepted_state_ref.as_ref() == Some(&terminal.manifest.accepted_state_ref),
        None => matches!(completed.schema_version.as_str(),
                WORKER_EXECUTION_RECEIPT_SCHEMA | "fullmag.accepted_worker_execution.v3" | "fullmag.accepted_worker_execution.v4")
            && completed.accepted_state_ref.as_ref() == expected_accepted_state_ref,
    };
    // A stationary CUDA charge solve has a committed electrical snapshot and
    // unchanged M, with no magnetic steps. Only its pinned plan permits zero.
    let valid_steps = match output_contract {
        WorkerOutputContract::FdmGpuCharge(_) => {
            completed.completed_step_count == 0
                && completed.identity.claim.lease.kind == fullmag_application::ResourceKind::Gpu
                && !completed.outputs.is_empty()
                && completed.accepted_state_ref.is_none()
                && completed.observation_source.is_none()
                && terminal_receipt.is_none()
                && completed.terminal_stats.is_none()
                && completed.completion.is_none()
        }
        _ => completed.completed_step_count > 0,
    };
    if !version_valid
        || !completed.identity.matches_same_attempt(expected_identity)
        || completed.status != RunStatus::Completed
        || !valid_steps
    {
        bail!("completed worker receipt is invalid for the current accepted Start");
    }
    if let Some(completion) = completed.completion.as_ref() {
        crate::accepted_field_materialization_worker::validate_completion(completion)?;
        if completed.accepted_state_ref.is_none() { bail!("completion receipt has no accepted state"); }
    }
    if let Some(stats) = completed.terminal_stats.as_ref() {
        let reference = completed.accepted_state_ref.as_ref()
            .context("completed worker terminal statistics have no accepted state reference")?;
        validate_terminal_stats_binding(stats, reference, &expected_identity.claim)?;
        if serde_json::to_vec(stats)?.len() as u64 > 256 * 1024 {
            bail!("completed worker terminal statistics exceed their bounded receipt budget");
        }
    }

    let mut declared = BTreeMap::new();
    for port in declared_outputs {
        if declared.insert(port.port_id.as_str(), port).is_some() {
            bail!(
                "accepted worker declares duplicate output port `{}`",
                port.port_id
            );
        }
    }
    if completed.outputs.len() != declared.len() {
        bail!("completed worker receipt has an incomplete output set");
    }
    // Enforce the aggregate budget before materializing any recovered payload.
    let mut planned_object_sizes = BTreeMap::new();
    let mut record_size = |object_ref: &str, bytes: u64| -> Result<()> {
        if let Some(previous) = planned_object_sizes.insert(object_ref.to_owned(), bytes) {
            if previous != bytes {
                bail!("completed worker receipt has conflicting CAS object sizes");
            }
        }
        Ok(())
    };
    for output in &completed.outputs {
        if output.codec_id == "fullmag.antenna.inspection_package"
            && output.byte_count > u64::try_from(
                fullmag_antenna_artifacts::package::ANTENNA_INSPECTION_PACKAGE_MAX_BYTES,
            )?
        {
            bail!("recovered antenna package exceeds its codec read budget");
        }
        if output.codec_id == fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID
            && output.byte_count > u64::try_from(
                fullmag_application::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
            )?
        {
            bail!("recovered modal eigen manifest exceeds its codec read budget");
        }
        record_size(&output.object_ref, output.byte_count)?;
    }
    if let Some(source) = &completed.observation_source {
        record_size(&source.snapshot_object_ref, source.snapshot_byte_count)?;
        record_size(&source.state_object_ref, source.state_byte_count)?;
    }
    let planned_bytes = planned_object_sizes
        .values()
        .try_fold(0_u64, |total, size| total.checked_add(*size))
        .context("recovered worker planned byte count overflowed")?;
    if planned_bytes > max_output_bytes {
        bail!("recovered worker artifacts exceed the attempt storage budget");
    }
    let mut seen = BTreeSet::new();
    let mut unique_object_sizes = BTreeMap::new();
    let mut planned_bytes=0u64;
    let mut planned_objects=BTreeSet::new();
    for output in &completed.outputs {
        if planned_objects.insert(&output.object_ref) { planned_bytes=planned_bytes.checked_add(output.byte_count).context("receipt bytes overflow")?; }
    }
    if let Some(source)=&completed.observation_source {
        for (hash,size) in [(&source.snapshot_object_ref,source.snapshot_byte_count),(&source.state_object_ref,source.state_byte_count)] {
            if planned_objects.insert(hash) { planned_bytes=planned_bytes.checked_add(size).context("receipt observation bytes overflow")?; }
        }
    }
    if planned_bytes>max_output_bytes { bail!("completed receipt exceeds caller artifact byte budget"); }
    let mut outputs = Vec::with_capacity(completed.outputs.len());
    let mut charge_snapshot = match output_contract {
        WorkerOutputContract::FdmGpuCharge(id) => Some(fdm_gpu_charge::SnapshotCheck::new(id)),
        _ => None,
    };
    for output in &completed.outputs {
        if !seen.insert(output.port_id.as_str()) {
            bail!(
                "completed worker receipt duplicates output `{}`",
                output.port_id
            );
        }
        let port = declared.get(output.port_id.as_str()).with_context(|| {
            format!("completed worker output `{}` is undeclared", output.port_id)
        })?;
        let (data_kind, codec_id, codec_version) = expected_output_binding_for_contract(port, output_contract)?;
        if output.case_id != expected_identity.case_id
            || output.data_kind != data_kind
            || ((output.codec_id != codec_id || output.codec_version != codec_version)
                && !frozen_output_binding(port, &output.codec_id, &output.codec_version)
                && !legacy_modal_output_binding(port, &output.codec_id, &output.codec_version))
        {
            bail!(
                "completed worker output `{}` differs from its accepted port",
                output.port_id
            );
        }
        let bytes = read_recovered_worker_object(
            store,
            &output.object_ref,
            output.byte_count,
            max_output_bytes,
        ).with_context(|| {
            format!(
                "completed worker CAS output `{}` is missing",
                output.port_id
            )
        })?;
        if u64::try_from(bytes.len()).context("recovered output size overflowed")?
            != output.byte_count
        {
            bail!(
                "completed worker output `{}` has a mismatched byte count",
                output.port_id
            );
        }
        let decoded = fullmag_application::decode_study_artifact_bytes(
            data_kind,
            &output.codec_id,
            &output.codec_version,
            &bytes,
        )
        .with_context(|| format!("validate recovered worker output `{}`", output.port_id))?;
        if let Some(check) = &mut charge_snapshot {
            check.observe(&decoded)?;
        }
        outputs.push(StudyOutputPayload {
            port_id: output.port_id.clone(),
            case_id: output.case_id.clone(),
            codec_id: output.codec_id.clone(),
            codec_version: output.codec_version.clone(),
            bytes,
        });
        unique_object_sizes
            .entry(output.object_ref.clone())
            .or_insert(output.byte_count);
    }
    if seen.len() != declared.len() {
        bail!("completed worker receipt omits an accepted output port");
    }
    let observation_source = match (&completed.observation_source, expected_observation_grid) {
        (Some(source), Some(grid_cells)) => {
            if Some(&source.accepted_state_ref) != expected_accepted_state_ref
                || source.grid_cells != grid_cells
            {
                bail!("completed worker observation source differs from the accepted attempt");
            }
            let snapshot_bytes = read_recovered_worker_object(
                store,
                &source.snapshot_object_ref,
                source.snapshot_byte_count,
                max_output_bytes,
            )?;
            let state_bytes = read_recovered_worker_object(
                store,
                &source.state_object_ref,
                source.state_byte_count,
                max_output_bytes,
            )?;
            if u64::try_from(snapshot_bytes.len())? != source.snapshot_byte_count
                || u64::try_from(state_bytes.len())? != source.state_byte_count
            {
                bail!("completed worker observation source has a mismatched byte count");
            }
            unique_object_sizes
                .entry(source.snapshot_object_ref.clone())
                .or_insert(source.snapshot_byte_count);
            unique_object_sizes
                .entry(source.state_object_ref.clone())
                .or_insert(source.state_byte_count);
            let payload = ObservationSourcePayload {
                accepted_state_ref: source.accepted_state_ref.clone(),
                snapshot_bytes,
                state_bytes,
                grid_cells,
            };
            payload
                .validate()
                .context("validate recovered worker observation source")?;
            Some(payload)
        }
        (None, None) => None,
        _ => bail!("completed worker receipt has an invalid observation source presence"),
    };
    let unique_byte_count = unique_object_sizes
        .values()
        .try_fold(0_u64, |total, size| total.checked_add(*size))
        .context("recovered worker persisted byte count overflowed")?;
    if unique_byte_count > max_output_bytes {
        bail!("recovered worker artifacts exceed the attempt storage budget");
    }
    Ok(AcceptedRunnerExecution {
        terminal_publication,
        status: completed.status,
        completed_step_count: completed.completed_step_count,
        outputs,
        attempt_output_dir: attempt_output_dir.to_path_buf(),
        recovered_from_receipt: true,
        accepted_state_ref: completed.accepted_state_ref,
        observation_source,
        terminal_stats: completed.terminal_stats,
        completion: completed.completion,
    })
}

/// Read immutable accepted inputs from CAS and apply the supported same-space
/// magnetization state to a copy of the accepted plan. Unsupported required
/// inputs fail closed; the worker must not run with regenerated defaults.
pub(crate) fn materialize_resolved_study_inputs(
    store: &SessionStore,
    accepted_step: &AcceptedWorkerStep,
) -> Result<ExecutionPlanIR> {
    // Dispatch, replay and terminal observations must bind the same certified
    // Relax artifact. Never fall back to the authored state on a bad pin.
    if matches!(&accepted_step.execution_plan.backend_plan, fullmag_ir::BackendPlanIR::Fem(_)) {
        if let Some(plan) = crate::accepted_relax_equilibrium::materialize_fmr_map_handoff(store, accepted_step)? {
            return Ok(plan);
        }
    }
    fullmag_runtime_control::materialize_accepted_worker_execution_plan(store, accepted_step)
}

/// Match canonical CLI stage timing: relaxation may have only a step or
/// convergence limit. A static observation has no integration horizon.
/// Infinity stays a runner argument; the authored optional horizon is unchanged.
pub(crate) fn accepted_runner_horizon(accepted_step: &AcceptedWorkerStep) -> Result<f64> {
    let until_seconds =
        fullmag_application::script_stage_materialization::resolve_script_until_seconds(
            &accepted_step.problem,
            accepted_step.until_seconds,
        )?;
    if until_seconds == 0.0
        && matches!(&accepted_step.problem.study, fullmag_ir::StudyIR::Hysteresis { .. })
    {
        return Ok(0.0);
    }
    if until_seconds == 0.0
        && accepted_step.until_seconds.is_none()
        && accepted_step.problem.static_field_probe().map_err(anyhow::Error::msg)?.is_some()
    {
        return Ok(0.0);
    }
    if until_seconds.is_nan()
        || until_seconds <= 0.0
        || (!until_seconds.is_finite()
            && !matches!(&accepted_step.problem.study, fullmag_ir::StudyIR::Relaxation { .. }))
    {
        bail!("accepted worker runner horizon is invalid");
    }
    Ok(until_seconds)
}

#[cfg(test)]
std::thread_local! {
    static START_EXECUTION_ENTRIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn accepted_start_execution_entries_for_test() -> usize {
    START_EXECUTION_ENTRIES.with(std::cell::Cell::get)
}

/// Execute a Start using the immutable accepted snapshot already validated by
/// `run_pending_accepted_start`. Recheck the durable worker boundary before
/// dispatch, but do not reload the immutable study/catalog payload.
fn execute_accepted_worker_start_from_snapshot(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    case_id: &str,
    interrupt_requested: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    #[cfg(test)]
    START_EXECUTION_ENTRIES.with(|count| count.set(count.get() + 1));
    validate_accepted_worker_start_preconditions(store, start, accepted_step, case_id)?;
    execute_accepted_worker_start_with_snapshot(
        store,
        accepted,
        start,
        accepted_step,
        case_id,
        interrupt_requested,
    )
}

fn validate_accepted_worker_start_preconditions(
    store: &SessionStore,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    case_id: &str,
) -> Result<()> {
    if !matches!(&start.command, fullmag_application::WorkerCommand::Start) {
        bail!("accepted runner execution requires a durable Start command");
    }
    fullmag_session::repository_path::validate_store_id(case_id)
        .context("accepted worker case id is invalid")?;
    if !start.claim.matches_claim(&accepted_step.claim) {
        bail!("accepted Start does not match the worker task claim");
    }
    let inbox_checkpoint = retry_store_writer_busy(|| {
        fullmag_runtime_control::recover_worker_inbox(store, &accepted_step.claim)
    })
    .context("load durable worker inbox before accepted Start execution")?
    .checkpoint();
    let start_is_pending = inbox_checkpoint.pending.as_ref() == Some(start);
    let start_is_applied = inbox_checkpoint
        .applied
        .iter()
        .any(|command| command == start);
    if (!start_is_pending && !start_is_applied)
        || inbox_checkpoint
            .applied
            .iter()
            .filter(|command| {
                matches!(
                    &command.command,
                    fullmag_application::WorkerCommand::Prepare { .. }
                )
            })
            .count()
            != 1
    {
        bail!("accepted Start is not the durable command after one applied Prepare");
    }
    let current_claim = retry_worker_claim_store_busy(
        store,
        accepted_step.claim.run_id.as_str(),
        accepted_step.claim.task_id.as_str(),
        || {
            fullmag_runtime_control::load_current_task_claim(
                store,
                &accepted_step.claim.run_id,
                accepted_step.claim.task_id.as_str(),
            )
        },
    )
    .context("accepted Start no longer owns the current task claim")?;
    if !accepted_step.claim.is_same_or_renewed_by(&current_claim) {
        bail!("accepted Start worker context has a stale task claim");
    }

    Ok(())
}

fn has_inactive_time_dependent_slonczewski(
    problem: &fullmag_ir::ProblemIR,
    plan: &fullmag_ir::ExecutionPlanIR,
) -> bool {
    // Use the immutable authored inventory and the planner's normalized
    // activation. An omitted or unsupported module is not an inactive stage.
    let [fullmag_ir::SpinTorqueModuleIR::Slonczewski {
        id: Some(id),
        time_expression: Some(_),
        ..
    }] = problem.spin_torque_modules.as_slice() else {
        return false;
    };
    plan.provenance.physics_graph.as_ref().is_some_and(|graph| {
        graph.modules.iter().any(|module| {
            module.kind == "spin_torque" && module.module_id.as_str() == id.as_str() && module.status == "inactive"
        })
    })
}

/// Validate numeric execution before reserving an attempt. Field/state f64
/// codecs do not require the CUDA integrator to use internal double storage.
fn accepted_fdm_execution_precision(
    request: &fullmag_application::RequestedExecution,
    problem_precision: fullmag_ir::ExecutionPrecision,
    single_grid: Option<&fullmag_ir::FdmPlanIR>,
    has_frozen_terminal_context: bool,
    has_inactive_time_expression: bool,
) -> Result<fullmag_ir::ExecutionPrecision> {
    use fullmag_ir::ExecutionPrecision;
    let precision = match (request.device.as_str(), request.precision.as_str()) {
        ("cpu" | "gpu", "double") => ExecutionPrecision::Double,
        ("gpu", "single") if single_grid.is_some() && !has_frozen_terminal_context => ExecutionPrecision::Single,
        _ => bail!("accepted FDM execution requires CPU/GPU double or single-grid GPU single; frozen terminal single is unsupported"),
    };
    let has_time_expression = single_grid
        .is_some_and(|plan| plan.slonczewski_time_expression.is_some());
    let extended_time_expression = request.mode == "extended"
        && matches!(request.device.as_str(), "cpu" | "gpu")
        && precision == ExecutionPrecision::Double
        && !has_frozen_terminal_context
        && single_grid.is_some_and(|plan| {
            plan.spin_transport_plans.is_empty()
                && plan.fdm_gpu_charge_transports.is_empty()
                && if has_time_expression {
                    plan.integrator == Some(fullmag_ir::IntegratorChoice::Rk45)
                        && plan.relaxation.is_none()
                } else {
                    has_inactive_time_expression
                        && plan.current_density.is_none()
                        && plan.stt_spin_polarization.is_none()
                        && plan.sot_current_density.is_none()
                        && plan.sot_drive.is_none()
                }
        });
    if request.backend != "fdm"
        || (request.mode == "strict" && has_time_expression)
        || (request.mode != "strict" && !extended_time_expression)
    {
        bail!("accepted FDM execution requires strict mode or the explicit extended FP64 FDM Slonczewski time-expression lane");
    }
    if problem_precision != precision {
        bail!("accepted FDM request precision differs from immutable ProblemIR precision");
    }
    if let Some(plan) = single_grid {
        if plan.precision != precision {
            bail!("accepted FDM request precision differs from resolved single-grid precision");
        }
        plan.precision_policy
            .validate_for(precision)
            .map_err(anyhow::Error::msg)?;
    }
    Ok(precision)
}

fn execute_accepted_worker_start_with_snapshot(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    case_id: &str,
    interrupt_requested: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let study_step = accepted
        .study
        .steps
        .iter()
        .find(|step| step.step_id == accepted_step.step_id)
        .context("accepted worker step is missing from its immutable StudyPlan")?;
    if !matches!(&study_step.acceptance, StudyAcceptancePolicy::Any) {
        bail!("accepted worker has no evaluator for this scientific acceptance policy");
    }
    let mut output_ports = BTreeSet::new();
    for port in &study_step.outputs {
        fullmag_session::repository_path::validate_store_id(&port.port_id)
            .with_context(|| format!("accepted output port `{}` is invalid", port.port_id))?;
        if !output_ports.insert(port.port_id.as_str()) {
            bail!(
                "accepted study declares duplicate output port `{}`",
                port.port_id
            );
        }
        let retained = matches!(study_step.kind,
            fullmag_authoring::StudyStepKind::RetainedCurrentFieldInspection { .. });
        let contract = if retained {
            match &accepted_step.execution_plan.backend_plan {
                fullmag_ir::BackendPlanIR::AntennaRetainedCurrentFieldInspection(_) => {
                    accepted_retained_current_worker::validate_protocol(start, accepted_step, study_step)?;
                    WorkerOutputContract::RetainedCurrentV6
                }
                fullmag_ir::BackendPlanIR::AntennaRetainedDirectFieldInspection(_) => {
                    accepted_retained_preparation_worker::validate_protocol(start, accepted_step, study_step)?;
                    WorkerOutputContract::RetainedDirectV7
                }
                fullmag_ir::BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) => {
                    accepted_retained_preparation_worker::validate_protocol(start, accepted_step, study_step)?;
                    WorkerOutputContract::RetainedAssetFieldV7
                }
                _ => bail!("retained-current operation requires its explicitly versioned backend plan"),
            }
        } else { WorkerOutputContract::for_fdm(&accepted_step.execution_plan.backend_plan) };
        expected_output_binding_for_contract(port, contract)?;
    }

    let specification = &accepted.run.specification;
    crate::study_execution_contract::validate_worker_initial_state_binding(
        specification,
        &accepted.study,
        accepted_step,
    )
    .context("validate accepted live initial state before dispatch")?;
    crate::accepted_solver_profile::validate_resolved_study_profile(
        &specification.parameters,
        &accepted.study,
        &accepted.catalog,
        &accepted.lowered,
    )?;
    let immutable_problem = accepted
        .catalog
        .entries()
        .iter()
        .find(|entry| entry.step_id() == accepted_step.step_id)
        .context("accepted worker step has no immutable catalog entry")?
        .problem();
    accepted_step
        .resolved_input
        .validate_execution_for_problem(specification, immutable_problem)
        .context("validate accepted task execution before dispatch")?;
    fullmag_runner::validate_execution_plan_mechanics_support(&accepted_step.execution_plan)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate magnetoelastic runtime execution capability before dispatch")?;
    let request = &accepted_step.resolved_input.requested_execution;
    if matches!(&accepted_step.execution_plan.backend_plan,
        fullmag_ir::BackendPlanIR::AntennaRetainedCurrentFieldInspection(_)) {
        return accepted_retained_current_worker::execute(
            store, accepted, start, accepted_step, study_step, case_id, interrupt_requested);
    }
    if matches!(&accepted_step.execution_plan.backend_plan,
        fullmag_ir::BackendPlanIR::AntennaRetainedPreparationFieldInspection(_)
            | fullmag_ir::BackendPlanIR::AntennaRetainedDirectFieldInspection(_)) {
        return accepted_retained_preparation_worker::execute(
            store, accepted, start, accepted_step, study_step, case_id, interrupt_requested);
    }
    if matches!(study_step.kind, fullmag_authoring::StudyStepKind::ClosedLoopInspection { .. }) {
        return execute_accepted_closed_loop_worker_start(store, accepted, start, accepted_step, study_step, case_id, interrupt_requested);
    }
    if matches!(
        &accepted_step.execution_plan.backend_plan,
        fullmag_ir::BackendPlanIR::AntennaExternalLeadInspection(_)
    ) {
        crate::accepted_antenna_inspection_worker::validate_declared_outputs(&study_step.outputs)?;
        return execute_accepted_antenna_worker_start(
            store,
            accepted,
            start,
            accepted_step,
            study_step,
            case_id,
            interrupt_requested,
        );
    }
    if matches!(&accepted_step.execution_plan.backend_plan,
        fullmag_ir::BackendPlanIR::FemFrequencyResponse(_)) {
        return frequency_response_lifecycle::execute(
            store, accepted, start, accepted_step, study_step, case_id, interrupt_requested);
    }
    if matches!(&accepted_step.execution_plan.backend_plan, fullmag_ir::BackendPlanIR::FemEigen(_))
        || accepted_step.execution_plan.backend_plan.bdmm_eigen().is_some()
    {
        validate_accepted_worker_parameters(&specification.parameters, &accepted_step.step_id, false, false)?;
        return modal_lifecycle::execute(
            store, accepted, start, accepted_step, study_step, case_id, interrupt_requested);
    }
    if matches!(&accepted_step.problem.study, fullmag_ir::StudyIR::Hysteresis { .. }) {
        return accepted_hysteresis_worker::execute(
            store,
            accepted,
            start,
            accepted_step,
            study_step,
            case_id,
            interrupt_requested,
        );
    }
    let is_fem_relax = matches!(
        &accepted_step.execution_plan.backend_plan, fullmag_ir::BackendPlanIR::Fem(fem)
            if fem.relaxation.is_some()
    );
    if study_step.outputs.iter().any(|port| {
        port.data_kind == StudyPortDataKind::Artifact
            && (!is_fem_relax || port.port_id != fullmag_application::FEM_RELAX_STAGE_HANDOFF_PORT_ID)
    }) {
        bail!("time-domain solver only supports an artifact output for the certified FEM Relax handoff");
    }
    // Validate the same bounded RunSpec metadata before backend dispatch;
    // FEM must not bypass the live-workspace/start-policy binding guard.
    validate_accepted_worker_parameters(&specification.parameters, &accepted_step.step_id,
        request.backend == "fem", request.backend == "fem")?;
    if request.backend == "fem" {
        crate::accepted_fem_study_worker::validate_declared_outputs(&study_step.outputs)
            .context("validate accepted FEM output contract before recovery or reservation")?;
        return execute_accepted_fem_worker_start(
            store,
            accepted,
            start,
            accepted_step,
            study_step,
            case_id,
            interrupt_requested,
        );
    }
    let single_grid = match &accepted_step.execution_plan.backend_plan {
        fullmag_ir::BackendPlanIR::Fdm(plan) => Some(plan),
        _ => None,
    };
    accepted_fdm_execution_precision(request,
        accepted_step.problem.backend_policy.execution_precision,
        single_grid,
        accepted_step.resolved_input.frozen_stage_context.is_some(),
        request.mode == "extended"
            && !single_grid.is_some_and(|plan| plan.slonczewski_time_expression.is_some())
            && has_inactive_time_dependent_slonczewski(
                &accepted_step.problem,
                &accepted_step.execution_plan,
            ),
    )?;
    if !specification.seeds.is_empty()
        || !accepted_step.problem.problem_meta.seeds.is_empty()
    {
        bail!("accepted worker has no binding for RunSpec parameters or seeds");
    }
    let lease_matches_request = matches!(
        (
            request.device.as_str(),
            &accepted_step.claim.lease.kind,
            accepted_step.claim.lease.budget.gpu_memory_bytes,
        ),
        ("cpu", fullmag_application::ResourceKind::Cpu, 0)
            | ("gpu", fullmag_application::ResourceKind::Gpu, 1..)
    );
    if !lease_matches_request {
        bail!(
            "accepted FDM {} execution requires a matching {} resource lease and VRAM budget",
            request.device,
            request.device.to_uppercase()
        );
    }
    // The precision/lane check above admitted only these two concrete modes.
    let execution_mode = if request.mode == "extended" {
        fullmag_ir::ExecutionMode::Extended
    } else {
        fullmag_ir::ExecutionMode::Strict
    };
    if accepted_step.problem.backend_policy.requested_backend != fullmag_ir::BackendTarget::Fdm
        || accepted_step.problem.validation_profile.execution_mode != execution_mode
        || accepted_step.execution_plan.common.requested_backend != fullmag_ir::BackendTarget::Fdm
        || accepted_step.execution_plan.common.resolved_backend != fullmag_ir::BackendTarget::Fdm
        || accepted_step.execution_plan.common.execution_mode != execution_mode
        || !matches!(
            &accepted_step.execution_plan.backend_plan,
            fullmag_ir::BackendPlanIR::Fdm(_) | fullmag_ir::BackendPlanIR::FdmMultilayer(_)
        )
    {
        bail!(
            "accepted worker execution plan differs from the admitted FDM mode or backend"
        );
    }
    if let fullmag_ir::BackendPlanIR::FdmMultilayer(plan) =
        &accepted_step.execution_plan.backend_plan
    {
        fullmag_runner::validate_accepted_fdm_multilayer_execution_lane(
            plan,
            request.device.as_str(),
        )
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("validate accepted FDM multilayer lane before attempt reservation")?;
    }
    if let Ok(value) = std::env::var("FULLMAG_FDM_EXECUTION") {
        let normalized = value.replace("cuda", "gpu");
        if normalized != request.device {
            bail!(
                "FULLMAG_FDM_EXECUTION overrides the accepted {} device request",
                request.device
            );
        }
    }

    let until_seconds = accepted_runner_horizon(accepted_step)?;
    let execution_plan = materialize_resolved_study_inputs(store, accepted_step)
        .context("materialize accepted CAS inputs for the runner")?;
    let charge_module = fdm_gpu_charge::module_id(&execution_plan.backend_plan);
    if let Some(module_id) = charge_module {
        fdm_gpu_charge::validate_module_id(module_id)?;
        fdm_gpu_charge::validate_charge_graph(&accepted_step.problem)?;
        if accepted_step.resolved_input.frozen_stage_context.is_some()
            || single_grid.is_some_and(|plan| plan.frozen_spins.is_some())
        {
            bail!("CUDA frozen stage lifecycle cannot use the charge-only route");
        }
        if study_step.outputs.is_empty() {
            bail!("stationary CUDA charge requires a state output for receipt verification");
        }
    }
    let receipt_identity = worker_execution_receipt_identity(start, accepted_step, case_id)?;
    match existing_private_attempt_output_dir(store, &accepted_step.claim) {
        Ok(existing_path) => {
            return recover_accepted_fdm_worker_attempt(
                store,
                accepted_step,
                &receipt_identity,
                &study_step.outputs,
                existing_path,
            )
        }
        Err(error) if is_not_found_error(&error) => {}
        Err(error) => return Err(error).context("inspect existing accepted FDM attempt"),
    }
    // Keep the authored runtime selection intact. The managed lease is an
    // effective runtime override, recorded separately for provenance.
    let mut problem = accepted_step.problem.clone();
    problem.problem_meta.runtime_metadata.insert("performance_execution_identity".into(),
        serde_json::json!({
            "run_id": accepted_step.claim.run_id.as_str(),
            "task_id": accepted_step.claim.task_id.as_str(),
            "step_id": accepted_step.step_id,
            "attempt_id": accepted_step.claim.attempt_id.as_str(),
            "ownership_epoch": accepted_step.claim.ownership_epoch.value(),
        }));
    problem
        .problem_meta
        .runtime_metadata
        .insert(
            "runtime_device_override".into(),
            serde_json::json!({
                "device": request.device.clone(),
                "source": "managed_launcher"
            }),
        );
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &problem,
        store,
        &accepted_step.claim,
        &accepted_step.step_id,
    )?;
    let attempt_output_dir = match retry_store_writer_busy(|| {
        create_private_attempt_output_dir(store, &accepted_step.claim)
    }) {
        Ok(path) => {
            write_immutable_attempt_receipt(
                &path,
                WORKER_EXECUTION_STARTED_RECEIPT,
                &WorkerExecutionStartedReceipt {
                    identity: receipt_identity.clone(),
                },
            )
            .context("persist worker start receipt before the solver side effect")?;
            path
        }
        Err(reservation_error) => {
            let Ok(existing_path) =
                existing_private_attempt_output_dir(store, &accepted_step.claim)
            else {
                return Err(reservation_error)
                    .context("reserve output directory for the accepted worker attempt");
            };
            return recover_accepted_fdm_worker_attempt(
                store,
                accepted_step,
                &receipt_identity,
                &study_step.outputs,
                existing_path,
            );
        }
    };

    // Reserve project storage only after the authoritative private attempt.
    // A rejected reservation has a durable no-solver outcome, never a bare STARTED.
    let mut storage = prepare_accepted_project_storage(
        &problem,
        store,
        accepted,
        accepted_step,
        &receipt_identity,
        &attempt_output_dir,
    )?;
    if let Some(storage) = &storage {
        problem.problem_meta.runtime_metadata.insert(
            "resolved_output_storage".into(),
            serde_json::to_value(storage.resolved())?,
        );
    }
    let storage_attempt_dir = attempt_output_dir.clone();
    let mut live_observation = AcceptedLiveObservationWriter::new(
        &attempt_output_dir,
        accepted_step,
        &execution_plan,
        format!("fdm_{}", request.device),
    );
    let execution: Result<AcceptedRunnerExecution> = (|| {
        let display_selection = fullmag_runner::DisplaySelectionState::default;
        let field_cadence = live_observation.field_cadence();
        let frozen = match accepted_step.resolved_input.frozen_stage_context.as_ref() {
            Some(binding) => {
                let fullmag_ir::BackendPlanIR::Fdm(plan) = &execution_plan.backend_plan else {
                    bail!("admitted frozen stage does not have an FDM plan");
                };
                Some(fullmag_runtime_control::frozen_stage_lifecycle::load_execution_context(store,
                    &accepted_step.claim.run_id, &accepted_step.step_id, plan,
                    &accepted_step.claim, binding)?)
            }
            None => None,
        };
        let runner_result = if let Some(context) = &frozen {
            fullmag_runner::run_planned_problem_with_live_preview_and_frozen_stage_context_and_observer(
                &problem, &execution_plan, until_seconds, &attempt_output_dir,
                storage.as_ref().map(|value| value.data_root()).unwrap_or(&attempt_output_dir),
                interrupt_requested, &context.frozen, context.source_frozen_plan.as_ref(),
                field_cadence, |update| {
                    live_observation.observe(&update);
                    StepAction::Continue
                })
        } else {
        fullmag_runner::run_with_accepted_step_recovery(
            &problem,
            &execution_plan,
            None,
            until_seconds,
            &attempt_output_dir,
            storage.as_ref().map(|value| value.data_root()).unwrap_or(&attempt_output_dir),
            field_cadence,
            &display_selection,
            interrupt_requested,
            step_recovery::bind(
                store, &attempt_output_dir, &receipt_identity, &execution_plan,
                until_seconds, &request.device, None,
            )?,
            |update| {
                // Charge-only completion has no physical magnetic scalar sample.
                if charge_module.is_none() {
                    live_observation.observe(&update);
                }
                StepAction::Continue
            },
        )
        };
        let result = runner_result
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .with_context(|| format!("execute accepted FDM {} runner plan", request.device))?;
        if result.status == RunStatus::Cancelled {
            return Ok(AcceptedRunnerExecution {
        terminal_publication: None,
                status: result.status,
                completed_step_count: result.steps.len(),
                outputs: Vec::new(),
                attempt_output_dir,
                recovered_from_receipt: false,
                accepted_state_ref: None,
                observation_source: None,
                terminal_stats: None, completion: None,
            });
        }
        if result.status != RunStatus::Completed {
            bail!(
                "accepted FDM {} runner did not complete successfully",
                request.device
            );
        }
        let terminal_stats = result.steps.last().cloned();
        let lifecycle = if frozen.is_some() {
            let bytes = read_explicit_runner_artifact(&attempt_output_dir,
                "solver/frozen_output_lifecycle.v1.json", 64 * 1024 * 1024)?;
            Some(fullmag_runner::constraints::FrozenOutputLifecycleV1::decode(&bytes)?)
        } else { None };
        let mut charge_snapshot = charge_module.map(fdm_gpu_charge::SnapshotCheck::new);
        let outputs = collect_runner_study_outputs_with_lifecycle(
            &study_step.outputs,
            case_id,
            &result,
            &attempt_output_dir,
            accepted_step.claim.lease.budget.storage_bytes,
            lifecycle.as_ref(),
            charge_snapshot.as_mut(),
        )
        .context("collect explicit typed outputs from the accepted runner attempt")?;
        let terminal_publication = if result.status == RunStatus::Completed {
            collect_terminal_study_publication(store,&accepted,accepted_step,&execution_plan,&attempt_output_dir,&outputs)?
        } else { None };
        let accepted_state_ref = if let Some(terminal) = &terminal_publication {
            Some(terminal.manifest.accepted_state_ref.clone())
        } else { accepted_state_ref_from_runner_snapshot(&attempt_output_dir, accepted_step, true)? };
        let terminal_stats = terminal_stats.filter(|stats| {
            accepted_state_ref.as_ref().is_some_and(|reference| {
                terminal_stats_is_recordable(stats, reference, &accepted_step.claim)
            })
        });
        // Transport lanes can publish completed outputs without an exact
        // observation state. Keep state-bound completion metadata optional.
        let completion = result.completion.filter(|_| accepted_state_ref.is_some());
        let observation_source = collect_fdm_cpu_observation_source(
            &attempt_output_dir,
            accepted_step,
            accepted_state_ref.as_ref(),
            accepted_step.claim.lease.budget.storage_bytes,
        )?;
        if charge_snapshot.is_some() && (!result.steps.is_empty() || accepted_state_ref.is_some()
            || observation_source.is_some() || terminal_publication.is_some())
        {
            bail!("stationary CUDA charge cannot publish a magnetic step or terminal state");
        }
        if let Some(storage) = &mut storage {
            if let Some(check) = &charge_snapshot {
                fdm_gpu_charge::stage_artifacts(&attempt_output_dir, storage.data_root(), check)?;
            }
            storage.finish(true, &attempt_output_dir)?;
        }
        if accepted.run.specification.parameters.get("live_workspace").is_some() {
            if let Err(error) = scalar_history::prepare_scalar_history(
                store, &attempt_output_dir, accepted_step, &receipt_identity, &outputs,
            ) {
                tracing::warn!(task = %accepted_step.claim.task_id.as_str(), error = %error,
                    "solver scalar history could not be archived");
            }
        }
        persist_completed_worker_execution_with_contract(
            store,
            &attempt_output_dir,
            &receipt_identity,
            &study_step.outputs,
            result.status,
            result.steps.len(),
            &outputs,
            accepted_state_ref.as_ref(),
            observation_source.as_ref(),
            terminal_publication.as_ref(),
            terminal_stats.as_ref(),
            completion.as_ref(),
            WorkerOutputContract::for_fdm(&execution_plan.backend_plan),
        )
        .context("persist immutable completed worker output receipt")?;

        Ok(AcceptedRunnerExecution {
        terminal_publication,
            status: result.status,
            completed_step_count: result.steps.len(),
            outputs,
            attempt_output_dir,
            recovered_from_receipt: false,
            accepted_state_ref,
            observation_source,
            terminal_stats,
            completion,
        })
    })();
    let storage_result = if let Some(storage) = &mut storage {
        let success = execution
            .as_ref()
            .is_ok_and(|result| result.status == RunStatus::Completed);
        match &execution {
            Ok(result) if result.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(success, &storage_attempt_dir)
    } else {
        Ok(())
    };
    // Keep the last live field and its original clock visible while the
    // artifact writer publishes the stage. Always drain it, even on error.
    live_observation.finish();
    storage_result?;
    execution
}

/// These existing live/start-policy fields describe orchestration only. Physical
/// parameters still have no binding in inspection workers. Validate against
/// immutable acceptance, never the current API incarnation (cold recovery).
pub(crate) fn validate_accepted_inspection_run_parameters(
    specification: &fullmag_application::RunSpecification,
    step_id: &str,
) -> Result<()> {
    validate_inspection_run_parameters(specification, step_id, false)
}

pub(crate) fn validate_inspection_run_parameters(
    specification: &fullmag_application::RunSpecification,
    step_id: &str,
    allow_operation_profile: bool,
) -> Result<()> {
    validate_accepted_worker_parameters(&specification.parameters, step_id, allow_operation_profile, false)?;
    let parameters = specification.parameters.as_object()
        .context("inspection RunSpec parameters must be an object")?;
    if parameters.keys().any(|key| {
        key != "live_workspace" && key != fullmag_session::ACCEPTED_RUN_START_POLICY_KEY
            && key != crate::accepted_solver_profile::PARAMETER
    }) {
        bail!("accepted inspection has no binding for physical RunSpec parameters");
    }
    let Some(live) = parameters.get("live_workspace") else { return Ok(()); };
    let live = live.as_object().context("inspection live workspace binding must be an object")?;
    let expected_keys: BTreeSet<_> = [
        "api_instance_id", "session_id", "session_epoch", "scene_revision", "command_id",
        "request_idempotency_key", "step_id", "command", "startup_source_sha256",
    ].into_iter().collect();
    // The shared worker validator above has already decoded and validated the
    // HTTP receipt and accepted script provenance. They are orchestration evidence.
    if live
        .keys()
        .map(String::as_str)
        .filter(|key| {
            !matches!(
                *key,
                "execution_input"
                    | "study_history_parent"
                    | "request_receipt"
                    | "accepted_provenance"
                    | "applied_script_source_sha256"
            )
        })
        .collect::<BTreeSet<_>>()
        != expected_keys
    {
        bail!("inspection live workspace binding has unsupported fields");
    }
    let text = |key: &str| -> Result<&str> {
        live.get(key).and_then(serde_json::Value::as_str)
            .filter(|value| !value.is_empty())
            .with_context(|| format!("inspection live workspace `{key}` is missing"))
    };
    let api = text("api_instance_id")?;
    let session = text("session_id")?;
    let command = text("command_id")?;
    let epoch = live["session_epoch"].as_u64().context("inspection session epoch is invalid")?;
    let revision = live["scene_revision"].as_u64().context("inspection scene revision is invalid")?;
    let request_key = if live["request_idempotency_key"].is_null() {
        ""
    } else {
        text("request_idempotency_key")?
    };
    if !live["step_id"].is_null() && live["step_id"].as_str() != Some(step_id) {
        bail!("inspection live workspace selects another step");
    }
    let applied_script_identity = validate_accepted_script_provenance(live)?;
    let identity = match applied_script_identity.as_deref() {
        Some(applied_id) => {
            format!("{api}\0{session}\0{epoch}\0{revision}\0{command}\0{request_key}\0{applied_id}")
        }
        None => format!("{api}\0{session}\0{epoch}\0{revision}\0{command}\0{request_key}"),
    };
    let digest = fullmag_session::hex_sha256(identity.as_bytes());
    let project_digest = fullmag_session::hex_sha256(format!("{api}\0{session}").as_bytes());
    if specification.run_id.as_str() != format!("run-live-{digest}")
        || specification.study.study_id.as_str() != format!("live-study-{digest}")
        || specification.snapshot.project_id.as_str() != format!("project-live-{project_digest}")
        || specification.snapshot.definition_revision != revision
    {
        bail!("inspection live workspace differs from its immutable run/project/study binding");
    }
    let authored_command = &live["command"];
    if live["startup_source_sha256"].is_null() {
        if authored_command.get("command_id").and_then(serde_json::Value::as_str) != Some(command)
            || authored_command.get("kind").and_then(serde_json::Value::as_str) != Some("solve")
        {
            bail!("inspection live command must be the accepted Solve command");
        }
    } else {
        let source = text("startup_source_sha256")?;
        if source.len() != 64 || !source.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || authored_command != &serde_json::json!({
                "kind": "startup_script", "request_id": command, "source_sha256": source,
            })
            || request_key != command || !live["step_id"].is_null()
        {
            bail!("inspection startup source differs from its accepted command");
        }
    }
    Ok(())
}

/// Same supervised Start/Stop/receipt owner as solver tasks; the physical effect remains in the canonical runner.
fn execute_accepted_closed_loop_worker_start(
    store:&SessionStore, accepted:&fullmag_runtime_control::AcceptedStudySnapshot,
    start:&fullmag_application::WorkerCommandEnvelope, accepted_step:&AcceptedWorkerStep,
    study_step:&fullmag_authoring::StudyStep, case_id:&str, interrupt_requested:Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let request=&accepted_step.resolved_input.requested_execution;
    if start.schema_version!=fullmag_application::CLOSED_LOOP_WORKER_PROTOCOL_SCHEMA
        || accepted_step.resolved_input.schema_version!=fullmag_application::CLOSED_LOOP_RESOLVED_TASK_INPUT_SCHEMA
        || request.backend!="fem" || !matches!(request.device.as_str(),"cpu"|"auto") || request.precision!="double" || request.mode!="strict"
        || accepted_step.until_seconds.is_some() || !accepted_step.resolved_input.inputs.is_empty()
        || study_step.outputs.len()!=1 || study_step.outputs[0].port_id!="inspection" || study_step.outputs[0].data_kind!=StudyPortDataKind::Artifact
        || !accepted.run.specification.seeds.is_empty() || !accepted_step.problem.problem_meta.seeds.is_empty() {
        bail!("accepted inspection requires v4 FEM CPU/auto strict double, one artifact, no horizon/state/seeds");
    }
    validate_inspection_run_parameters(&accepted.run.specification, &study_step.step_id, true)?;
    if !store.accepted_run_start_permitted(accepted.run.specification.run_id.as_str())? {
        bail!("accepted inspection refuses to execute before explicit Compute release");
    }
    let maximum=fullmag_runtime_control::study_inspection::inspection_bundle_budget(&accepted_step.claim)?;
    let receipt=accepted.read_task_preparation(store, accepted_step.claim.task_id.as_str())?;
    if !matches!(&receipt, fullmag_application::AcceptedPreparationReceipt::ClosedLoop(_)) || receipt.binding()?!=accepted_step.resolved_input.preparation {
        bail!("accepted inspection lacks exact source-mesh native readiness");
    }
    let fullmag_authoring::StudyStepKind::ClosedLoopInspection {stage_id,port_mode_id,output_id}=&study_step.kind else { bail!("inspection kind missing"); };
    let operation=fullmag_plan::validate_closed_loop_operation(&accepted_step.problem,stage_id,port_mode_id,output_id)?;
    let fullmag_plan::AntennaFieldSolveExecutionPlan::ClosedLoopInspection {input,requested_execution,output_id}=operation else { bail!("inspection operation mismatch"); };
    let identity=worker_execution_receipt_identity(start,accepted_step,case_id)?;
    let recover=|path:&Path| -> Result<AcceptedRunnerExecution> {
        let result=recover_completed_worker_execution(store,path,&identity,&study_step.outputs,maximum as u64,None,None)?;
        if result.completed_step_count!=1 || result.outputs.len()!=1 { bail!("inspection receipt has another execution shape"); }
        fullmag_runtime_control::study_inspection::validate_accepted_inspection_bytes(&accepted_step.problem,study_step,&result.outputs[0].bytes,maximum)?;
        Ok(result)
    };
    match existing_private_attempt_output_dir(store,&accepted_step.claim) {
        Ok(path)=>return recover(&path).context("recover inspection without repeating native side effect"),
        Err(error) if is_not_found_error(&error)=>{},
        Err(error)=>return Err(error).context("inspect owned inspection attempt"),
    }
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(&accepted_step.problem,store,&accepted_step.claim,&accepted_step.step_id)?;
    let attempt=match retry_store_writer_busy(||create_private_attempt_output_dir(store,&accepted_step.claim)) {
        Ok(path)=>path,
        Err(error)=>match existing_private_attempt_output_dir(store,&accepted_step.claim) {
            Ok(path)=>return recover(&path),
            Err(_)=>return Err(error).context("reserve inspection attempt before native side effect"),
        },
    };
    write_immutable_attempt_receipt(&attempt,WORKER_EXECUTION_STARTED_RECEIPT,&WorkerExecutionStartedReceipt {identity:identity.clone()})?;
    let mut storage=prepare_accepted_project_storage(&accepted_step.problem,store,accepted,accepted_step,&identity,&attempt)?;
    let operation_started = Instant::now();
    let execution:Result<AcceptedRunnerExecution>=accepted_antenna_progress::with_progress(
        &attempt, accepted_step, &input, |observer| {
        let config = crate::accepted_solver_profile::config(&accepted.run.specification.parameters)?;
        let mut profile = fullmag_runner::SolverProfileState::new(config.clone().unwrap_or_default());
        let result = fullmag_runner::execute_antenna_closed_loop_inspection_observed_typed(
            &input, &requested_execution, &output_id, interrupt_requested,
            config.as_ref(), &mut profile, Some(observer));
        if config.is_some() {
            if let Err(error) = crate::accepted_solver_profile::persist(&attempt, &identity, &profile) {
                return Err(match result {
                    Ok(_) => error.context("persist accepted operation diagnostics before terminal outcome"),
                    Err(native) => anyhow::Error::new(native).context(format!("operation diagnostics persistence also failed: {error:#}")),
                });
            }
        }
        let artifacts=match result {
            Ok(artifacts)=>artifacts,
            Err(_error) if interrupt_requested.is_some_and(|flag|flag.load(Ordering::Acquire))=>return Ok(AcceptedRunnerExecution {
        terminal_publication: None,status:RunStatus::Cancelled,completed_step_count:0,outputs:vec![],attempt_output_dir:attempt.clone(),recovered_from_receipt:false,accepted_state_ref:None,observation_source:None,terminal_stats:None,completion:None}),
            Err(error)=>return Err(anyhow::Error::new(error)).context("execute canonical full-volume inspection"),
        };
        let manifest_path=format!("antenna/field_solutions/{output_id}/manifest.v2.json");
        let mut manifest=None;let mut payloads=BTreeMap::new();let mut total=0usize;
        for artifact in artifacts {
            total=total.checked_add(artifact.bytes.len()).context("inspection output byte overflow")?;
            if total>maximum { bail!("inspection output exceeds admitted byte reserve"); }
            if artifact.relative_path==manifest_path {
                if manifest.replace(artifact.bytes).is_some() { bail!("inspection manifest duplicated"); }
            } else if payloads.insert(artifact.relative_path,artifact.bytes).is_some() { bail!("inspection payload duplicated"); }
        }
        let manifest=manifest.context("canonical inspection manifest absent")?;
        let bytes=fullmag_application::encode_antenna_inspection_bundle(&manifest,&payloads,maximum)?;
        drop(payloads);drop(manifest);
        fullmag_runtime_control::study_inspection::validate_accepted_inspection_bytes(&accepted_step.problem,study_step,&bytes,maximum)?;
        if interrupt_requested.is_some_and(|flag|flag.load(Ordering::Acquire)) {
            return Ok(AcceptedRunnerExecution {
        terminal_publication: None,status:RunStatus::Cancelled,completed_step_count:0,outputs:vec![],attempt_output_dir:attempt.clone(),recovered_from_receipt:false,accepted_state_ref:None,observation_source:None,terminal_stats:None,completion:None});
        }
        observer(fullmag_runner::AntennaOperationProgress {
            phase: fullmag_runner::AntennaOperationPhase::PublishingResult,
            completed_targets: input.field_sampling.positions_xyz_m.len() as u64,
            total_targets: input.field_sampling.positions_xyz_m.len() as u64,
            source_cells: input.conductivity_spm_per_element.len() as u64,
            elapsed_seconds: operation_started.elapsed().as_secs_f64(),
        });
        let output=StudyOutputPayload {port_id:"inspection".into(),case_id:case_id.into(),codec_id:fullmag_application::ANTENNA_INSPECTION_BUNDLE_CODEC_ID.into(),codec_version:fullmag_application::ANTENNA_INSPECTION_BUNDLE_CODEC_VERSION.into(),bytes};
        let root=storage.as_ref().map(|value|value.data_root()).unwrap_or(&attempt);
        // One owned framing file; no untrusted payload path is extracted to the filesystem.
        let mut file=OpenOptions::new().write(true).create_new(true).open(root.join("antenna-inspection.bundle"))?;
        file.write_all(&output.bytes)?;file.sync_all()?;drop(file);
        #[cfg(unix)]
        std::fs::File::open(root)?.sync_all()?;
        if let Some(storage)=&mut storage { storage.finish(true,&attempt)?; }
        persist_completed_worker_execution(store,&attempt,&identity,&study_step.outputs,RunStatus::Completed,1,std::slice::from_ref(&output),None,None,None,None)?;
        Ok(AcceptedRunnerExecution {
        terminal_publication: None,status:RunStatus::Completed,completed_step_count:1,outputs:vec![output],attempt_output_dir:attempt.clone(),recovered_from_receipt:false,accepted_state_ref:None,observation_source:None,terminal_stats:None,completion:None})
    });
    if let Some(storage)=&mut storage {
        match &execution { Ok(result) if result.status==RunStatus::Cancelled=>storage.note_outcome("cancelled",None),Err(error)=>storage.note_outcome("failed",Some(format!("{error:#}"))),_=>{} }
        storage.finish(execution.as_ref().is_ok_and(|result|result.status==RunStatus::Completed),&attempt)?;
    }
    execution
}

fn execute_accepted_fem_worker_start(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    interrupt_requested: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let receipt_identity = worker_execution_receipt_identity(start, accepted_step, case_id)?;
    let runtime = resolve_accepted_fem_runtime(store, accepted_step)
        .context("resolve accepted FEM CPU/GPU device from the active lease")?;
    let existing_attempt = match existing_private_attempt_output_dir(store, &accepted_step.claim) {
        Ok(path) => Some(path),
        Err(error) if is_not_found_error(&error) => None,
        Err(error) => return Err(error).context("inspect existing accepted FEM worker attempt"),
    };
    if let Some(existing_path) = existing_attempt {
        return recover_accepted_fem_worker_attempt(
            store,
            accepted_step,
            &receipt_identity,
            &study_step.outputs,
            existing_path,
            &runtime,
        )
        .context("recover completed accepted FEM worker attempt without rerunning solver");
    }

    let prepared = crate::accepted_fem_study_worker::prepare_accepted_fem_execution(
        store,
        accepted,
        accepted_step,
        study_step,
        case_id,
        &runtime,
    )
    .context("prepare accepted FEM CPU/GPU execution before attempt reservation")?;
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &prepared.problem,
        store,
        &accepted_step.claim,
        &accepted_step.step_id,
    )?;
    let attempt_output_dir = match retry_store_writer_busy(|| {
        create_private_attempt_output_dir(store, &accepted_step.claim)
    }) {
        Ok(path) => {
            write_immutable_attempt_receipt(
                &path,
                WORKER_EXECUTION_STARTED_RECEIPT,
                &WorkerExecutionStartedReceipt {
                    identity: receipt_identity.clone(),
                },
            )
            .context("persist worker start receipt before the FEM solver side effect")?;
            path
        }
        Err(reservation_error) => {
            let existing_path =
                match existing_private_attempt_output_dir(store, &accepted_step.claim) {
                    Ok(path) => path,
                    Err(_error) => {
                        return Err(reservation_error).context(
                            "reserve output directory for the accepted FEM worker attempt",
                        )
                    }
                };
            return recover_accepted_fem_worker_attempt(
                store,
                accepted_step,
                &receipt_identity,
                &prepared.output_ports,
                existing_path,
                &runtime,
            )
            .context("recover completed accepted FEM worker attempt without rerunning solver");
        }
    };

    let mut storage = prepare_accepted_project_storage(
        &prepared.problem,
        store,
        accepted,
        accepted_step,
        &receipt_identity,
        &attempt_output_dir,
    )?;
    let storage_attempt_dir = attempt_output_dir.clone();
    let execution: Result<AcceptedRunnerExecution> = (|| {
        let mut profile = crate::accepted_solver_profile::step_profile::Capture::new(
            crate::accepted_solver_profile::config(&accepted.run.specification.parameters)?.unwrap_or_default());
        let outcome = crate::accepted_fem_study_worker::execute_accepted_fem_attempt(
            accepted_step,
            &prepared,
            &attempt_output_dir,
            step_recovery::bind(
                store, &attempt_output_dir, &receipt_identity, &prepared.execution_plan,
                prepared.until_seconds, &prepared.resolved_device, prepared.gpu_uuid.as_deref(),
            )?,
            storage
                .as_ref()
                .map(|value| value.data_root())
                .unwrap_or(&attempt_output_dir),
            interrupt_requested,
            &mut profile,
            || crate::accepted_solver_profile::cuda_capture::Capture::start(
                prepared.cuda_trace.as_ref(), &attempt_output_dir, &receipt_identity,
                prepared.gpu_uuid.as_deref()),
        );
        let profile_outcome = match &outcome {
            Ok(crate::accepted_fem_study_worker::AcceptedFemExecutionOutcome::Completed(_)) =>
                crate::accepted_solver_profile::step_profile::Outcome::Completed,
            Ok(crate::accepted_fem_study_worker::AcceptedFemExecutionOutcome::Cancelled { .. }) =>
                crate::accepted_solver_profile::step_profile::Outcome::Cancelled,
            Err(_) => crate::accepted_solver_profile::step_profile::Outcome::Failed,
        };
        if let Err(error) = profile.persist(&attempt_output_dir, &receipt_identity, profile_outcome) {
            eprintln!("accepted FEM step profile persistence failed: {error:#}");
        }
        let outcome = outcome.context("execute accepted FEM CPU/GPU worker attempt")?;
        match outcome {
            crate::accepted_fem_study_worker::AcceptedFemExecutionOutcome::Cancelled {
                completed_step_count,
                attempt_output_dir,
            } => Ok(AcceptedRunnerExecution {
        terminal_publication: None,
                status: RunStatus::Cancelled,
                completed_step_count,
                outputs: Vec::new(),
                attempt_output_dir,
                recovered_from_receipt: false,
                accepted_state_ref: None,
                observation_source: None,
                terminal_stats: None, completion: None,
            }),
            crate::accepted_fem_study_worker::AcceptedFemExecutionOutcome::Completed(
                execution,
            ) => {
                let terminal_stats = execution.terminal_stats.as_ref().filter(|stats| {
                    terminal_stats_is_recordable(stats, &execution.accepted_state_ref, &accepted_step.claim)
                }).cloned();
                if let Some(storage) = &mut storage {
                    storage.finish(true, &execution.attempt_output_dir)?;
                }
                if accepted.run.specification.parameters.get("live_workspace").is_some() {
                    if let Err(error) = scalar_history::prepare_scalar_history(
                        store, &execution.attempt_output_dir, accepted_step, &receipt_identity, &execution.outputs,
                    ) {
                        tracing::warn!(task = %accepted_step.claim.task_id.as_str(), error = %error,
                            "solver scalar history could not be archived");
                    }
                }
                persist_completed_worker_execution(
                    store,
                    &execution.attempt_output_dir,
                    &receipt_identity,
                    &prepared.output_ports,
                    execution.status,
                    execution.completed_step_count,
                    &execution.outputs,
                    Some(&execution.accepted_state_ref),
                    None,
                    terminal_stats.as_ref(),
                    execution.completion.as_ref(),
                )
                .context("persist immutable completed FEM worker output receipt")?;
                Ok(AcceptedRunnerExecution {
        terminal_publication: None,
                    status: execution.status,
                    completed_step_count: execution.completed_step_count,
                    outputs: execution.outputs,
                    attempt_output_dir: execution.attempt_output_dir,
                    recovered_from_receipt: false,
                    accepted_state_ref: Some(execution.accepted_state_ref),
                    observation_source: None,
                    terminal_stats,
                    completion: execution.completion,
                })
            }
        }
    })();
    if let Some(storage) = &mut storage {
        let success = execution
            .as_ref()
            .is_ok_and(|result| result.status == RunStatus::Completed);
        match &execution {
            Ok(result) if result.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(success, &storage_attempt_dir)?;
    }
    execution
}

fn execute_accepted_antenna_worker_start(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    step: &AcceptedWorkerStep,
    study_step: &fullmag_authoring::StudyStep,
    case_id: &str,
    interrupt: Option<&AtomicBool>,
) -> Result<AcceptedRunnerExecution> {
    let identity = worker_execution_receipt_identity(start, step, case_id)?;
    // Preparation is checked on recovery too; a completed receipt is never a
    // substitute for the immutable accepted request/preparation binding.
    let prepared = crate::accepted_antenna_inspection_worker::prepare(
        store, accepted, step, study_step, case_id,
    )?;
    let recover = |path: PathBuf| -> Result<AcceptedRunnerExecution> {
        let current = retry_worker_claim_store_busy(
            store,
            step.claim.run_id.as_str(),
            step.claim.task_id.as_str(),
            || {
                fullmag_runtime_control::load_current_task_claim(
                    store,
                    &step.claim.run_id,
                    step.claim.task_id.as_str(),
                )
            },
        )?;
        if !step.claim.is_same_or_renewed_by(&current) {
            bail!("antenna inspection recovery belongs to a stale claim");
        }
        refuse_known_prelaunch_failure(&path, &identity)?;
        let recovered = recover_completed_worker_execution(
            store,
            &path,
            &identity,
            &prepared.output_ports,
            step.claim.lease.budget.storage_bytes,
            None,
            None,
        )?;
        if recovered.completed_step_count != 1 || recovered.outputs.len() != 1 {
            bail!("antenna inspection completed receipt must contain one solve and one output");
        }
        crate::accepted_antenna_inspection_worker::validate_package(
            &recovered.outputs[0].bytes,
            &prepared.execution_plan,
        )?;
        Ok(recovered)
    };
    match existing_private_attempt_output_dir(store, &step.claim) {
        Ok(path) => return recover(path),
        Err(error) if is_not_found_error(&error) => {}
        Err(error) => return Err(error).context("inspect existing antenna inspection attempt"),
    }
    crate::accepted_project_storage::AcceptedProjectStorage::preflight(
        &prepared.problem,
        store,
        &step.claim,
        &step.step_id,
    )?;
    let attempt =
        match retry_store_writer_busy(|| create_private_attempt_output_dir(store, &step.claim)) {
            Ok(path) => {
                write_immutable_attempt_receipt(
                    &path,
                    WORKER_EXECUTION_STARTED_RECEIPT,
                    &WorkerExecutionStartedReceipt {
                        identity: identity.clone(),
                    },
                )?;
                path
            }
            Err(error) => match existing_private_attempt_output_dir(store, &step.claim) {
                Ok(path) => return recover(path),
                Err(_) => return Err(error).context("reserve antenna inspection attempt"),
            },
        };
    let mut storage = prepare_accepted_project_storage(
        &prepared.problem,
        store,
        accepted,
        step,
        &identity,
        &attempt,
    )?;
    let execution: Result<AcceptedRunnerExecution> = (|| {
        let outcome = crate::accepted_antenna_inspection_worker::execute(
            &prepared,
            step.claim.lease.budget.storage_bytes,
            interrupt,
        )?;
        let (status, count, outputs) = match outcome {
            crate::accepted_antenna_inspection_worker::InspectionOutcome::Cancelled => {
                (RunStatus::Cancelled, 0, Vec::new())
            }
            crate::accepted_antenna_inspection_worker::InspectionOutcome::Completed(outputs) => {
                (RunStatus::Completed, 1, outputs)
            }
        };
        if status == RunStatus::Completed {
            if let Some(storage) = &mut storage {
                crate::accepted_antenna_inspection_worker::stage_project_output(
                    storage.data_root(),
                    &outputs[0].bytes,
                    &prepared.execution_plan,
                )?;
                // Recovery may trust a completed receipt only after project export is durable.
                storage.finish(true, &attempt)?;
            }
            persist_completed_worker_execution(
                store,
                &attempt,
                &identity,
                &prepared.output_ports,
                status,
                count,
                &outputs,
                None,
                None,
                None,
                None,
            )?;
        }
        Ok(AcceptedRunnerExecution {
        terminal_publication: None,
            status,
            completed_step_count: count,
            outputs,
            attempt_output_dir: attempt.clone(),
            recovered_from_receipt: false,
            accepted_state_ref: None,
            observation_source: None,
            terminal_stats: None, completion: None,
        })
    })();
    if let Some(storage) = &mut storage {
        match &execution {
            Ok(value) if value.status == RunStatus::Cancelled => {
                storage.note_outcome("cancelled", None)
            }
            Err(error) => storage.note_outcome("failed", Some(format!("{error:#}"))),
            _ => {}
        }
        storage.finish(
            execution
                .as_ref()
                .is_ok_and(|v| v.status == RunStatus::Completed),
            &attempt,
        )?;
    }
    execution
}

fn prepare_accepted_project_storage(
    problem: &fullmag_ir::ProblemIR,
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    accepted_step: &AcceptedWorkerStep,
    identity: &WorkerExecutionReceiptIdentity,
    attempt: &Path,
) -> Result<Option<crate::accepted_project_storage::AcceptedProjectStorage>> {
    let manifest = crate::accepted_project_storage::accepted_run_manifest(
        &accepted.run.specification.snapshot,
        &accepted_step.resolved_input.requested_execution,
        &accepted_step.resolved_input.specification_fingerprint,
        &accepted_step.claim,
        accepted_step.execution_plan.common.resolved_backend,
    );
    match crate::accepted_project_storage::AcceptedProjectStorage::prepare(
        problem,
        store,
        &accepted_step.claim,
        &accepted_step.step_id,
        manifest,
    ) {
        Ok(storage) => Ok(storage),
        Err(error) => {
            write_immutable_attempt_receipt(
                attempt,
                WORKER_PRELAUNCH_FAILED_RECEIPT,
                &WorkerPrelaunchFailedReceipt {
                    identity: identity.clone(),
                    error: error.to_string(),
                },
            )
            .context("persist known storage preparation failure before any solver side effect")?;
            Err(error).context("project storage preparation failed; no solver was launched")
        }
    }
}

fn refuse_known_prelaunch_failure(
    attempt: &Path,
    identity: &WorkerExecutionReceiptIdentity,
) -> Result<()> {
    if let Some(failure) = read_attempt_receipt::<WorkerPrelaunchFailedReceipt>(
        attempt,
        WORKER_PRELAUNCH_FAILED_RECEIPT,
    )? {
        let started: WorkerExecutionStartedReceipt =
            read_attempt_receipt(attempt, WORKER_EXECUTION_STARTED_RECEIPT)?
                .context("prelaunch failure has no matching durable worker start")?;
        if !started.identity.matches_same_attempt(identity)
            || !failure.identity.matches_same_attempt(identity)
        {
            bail!("prelaunch failure receipt belongs to another accepted Start");
        }
        bail!(
            "accepted worker failed before solver launch: {}",
            failure.error
        );
    }
    Ok(())
}

fn recover_accepted_fdm_worker_attempt(
    store: &SessionStore,
    accepted_step: &AcceptedWorkerStep,
    identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    existing_path: PathBuf,
) -> Result<AcceptedRunnerExecution> {
    let current_claim = retry_worker_claim_store_busy(
        store,
        accepted_step.claim.run_id.as_str(),
        accepted_step.claim.task_id.as_str(),
        || {
            fullmag_runtime_control::load_current_task_claim(
                store,
                &accepted_step.claim.run_id,
                accepted_step.claim.task_id.as_str(),
            )
        },
    )
    .context("reconcile accepted worker receipt under the current claim")?;
    if !accepted_step.claim.is_same_or_renewed_by(&current_claim) {
        bail!("accepted worker receipt belongs to a stale task claim");
    }
    refuse_known_prelaunch_failure(&existing_path, identity)?;
    let expected_accepted_state_ref =
        accepted_state_ref_from_runner_snapshot(&existing_path, accepted_step, false)?;
    let recovered = recover_completed_worker_execution_with_contract(
        store,
        &existing_path,
        identity,
        declared_outputs,
        accepted_step.claim.lease.budget.storage_bytes,
        expected_accepted_state_ref.as_ref(),
        fdm_cpu_observation_grid(accepted_step),
        WorkerOutputContract::for_fdm(&accepted_step.execution_plan.backend_plan),
    )
    .context("recover completed accepted worker attempt without rerunning solver")?;
    if let Some(terminal) = &recovered.terminal_publication {
        fullmag_runtime_control::validate_prepared_terminal_publication(store,accepted_step,terminal)?;
    }
    Ok(recovered)
}

fn recover_accepted_fem_worker_attempt(
    store: &SessionStore,
    accepted_step: &AcceptedWorkerStep,
    receipt_identity: &WorkerExecutionReceiptIdentity,
    declared_outputs: &[StudyOutputPort],
    existing_path: PathBuf,
    runtime: &AcceptedFemRuntime,
) -> Result<AcceptedRunnerExecution> {
    let current_claim = retry_worker_claim_store_busy(
        store,
        accepted_step.claim.run_id.as_str(),
        accepted_step.claim.task_id.as_str(),
        || {
            fullmag_runtime_control::load_current_task_claim(
                store,
                &accepted_step.claim.run_id,
                accepted_step.claim.task_id.as_str(),
            )
        },
    )
    .context("reconcile accepted FEM worker receipt under the current claim")?;
    if !accepted_step.claim.is_same_or_renewed_by(&current_claim) {
        bail!("accepted FEM worker receipt belongs to a stale task claim");
    }
    refuse_known_prelaunch_failure(&existing_path, receipt_identity)?;
    let wire = read_completed_worker_receipt(&existing_path, receipt_identity)?;
    let completion = match &wire {
        WorkerExecutionCompletedReceiptWire::V4(receipt) => receipt.completion.as_ref(),
        _ => None,
    };
    let expected_accepted_state_ref =
        crate::accepted_fem_study_worker::accepted_state_ref_from_attempt_snapshot(
            &existing_path,
            accepted_step,
            runtime,
            store,
            completion,
        )
        .context("load accepted FEM state identity for receipt recovery")?;
    recover_completed_worker_execution_from_receipt(
        store,
        &existing_path,
        receipt_identity,
        declared_outputs,
        accepted_step.claim.lease.budget.storage_bytes,
        Some(&expected_accepted_state_ref),
        None,
        WorkerOutputContract::Legacy,
        wire,
    )
}

fn is_not_found_error(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound)
    })
}

pub(crate) struct AcceptedWorkerProcessResult {
    pub(crate) execution: AcceptedRunnerExecution,
    pub(crate) output_catalog: fullmag_session::FmsArtifactCatalog,
    pub(crate) receipt_recovered_before_publication: bool,
}

/// Execute one exact, already-claimed durable Start in a worker process.
/// This is deliberately a one-shot adapter, not a scheduler: it never selects
/// a task, claims a resource, retries an ambiguous pending inbox command, or
/// releases the physical resource lease. Those actions require a supervisor
/// that can observe worker-process exit and reconcile uncertain effects.
pub(crate) fn run_pending_accepted_start(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
) -> Result<AcceptedWorkerProcessOutcome> {
    fullmag_session::repository_path::validate_store_id(run_id)
        .context("accepted worker run id is invalid")?;
    fullmag_session::repository_path::validate_store_id(task_id)
        .context("accepted worker task id is invalid")?;
    let run_id = fullmag_application::RunId::parse(run_id.to_owned())
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    let intent = store
        .read_run_intent(run_id.as_str())?
        .context("accepted worker run intent is missing")?;
    let specification: fullmag_application::RunSpecification =
        serde_json::from_value(intent.specification.clone())
            .context("accepted worker RunSpec is invalid")?;
    if specification.run_id != run_id {
        bail!("accepted worker RunSpec belongs to another run");
    }
    // A worker process may be restored after its scheduler admitted the task.
    // Recheck the immutable Compute release immediately before loading the
    // accepted study or executing a solver. Legacy runs without the optional
    // manual policy remain permitted by the session gate.
    if !store.accepted_run_start_permitted(run_id.as_str())? {
        bail!("accepted worker refuses to execute before explicit Compute release");
    }
    let snapshot_started_at = Instant::now();
    let accepted = retry_store_writer_busy(|| {
        fullmag_runtime_control::load_accepted_study_snapshot(
            store,
            &run_id,
            &specification.snapshot.project_id,
        )
    })
    .context("load immutable accepted study for worker process")?;
    eprintln!(
        "accepted worker immutable study snapshot loaded (elapsed_ms={})",
        snapshot_started_at.elapsed().as_millis()
    );
    let claim = retry_worker_claim_store_busy(
        store,
        run_id.as_str(),
        task_id,
        || fullmag_runtime_control::load_current_task_claim(store, &run_id, task_id),
    )
    .context("worker process requires the exact active durable task claim")?;
    verify_host_worker_launch(store, &claim)?;
    let recovered =
        retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, &claim))
            .context("worker process could not recover the durable coordinator")?;
    let starts = recovered
        .commands
        .iter()
        .filter(|command| {
            command.claim.matches_claim(&claim)
                && matches!(&command.command, fullmag_application::WorkerCommand::Start)
        })
        .collect::<Vec<_>>();
    if starts.len() != 1 {
        bail!("worker process requires exactly one durable Start for its claim");
    }
    let start = starts[0].clone();
    if !matches!(
        recovered.coordinator.phase(),
        fullmag_application::CoordinatorPhase::Preparing
            | fullmag_application::CoordinatorPhase::Running
            | fullmag_application::CoordinatorPhase::Stopping
    ) {
        bail!("worker process cannot execute Start in the recovered coordinator phase");
    }

    let mut inbox = retry_store_writer_busy(|| {
        let worker_store = SessionStore::open_existing(store.root().to_path_buf())
            .context("open the durable worker inbox store")?;
        fullmag_runtime_control::DurableWorkerInbox::recover(worker_store, claim.clone())
            .context("worker process requires an existing durable inbox")
    })?;
    let inbox_checkpoint = inbox.checkpoint();
    if inbox_checkpoint.claim != claim.identity()
        || inbox_checkpoint
            .applied
            .iter()
            .filter(|command| {
                matches!(
                    &command.command,
                    fullmag_application::WorkerCommand::Prepare { .. }
                )
            })
            .count()
            != 1
    {
        bail!("worker inbox does not contain exactly one prepared claim");
    }

    if inbox_checkpoint
        .applied
        .iter()
        .any(|command| command == &start)
    {
        bail!("worker process Start was already consumed; no solver was launched");
    }

    accepted_worker_test_fail_before_start_effect()?;

    if let Some(pending) = inbox_checkpoint.pending.as_ref() {
        if pending != &start {
            bail!("worker inbox has another pending command and requires reconciliation");
        }
        inbox
            .confirm_applied(&start)
            .map_err(|error| anyhow::anyhow!(error.to_string()))?;
        return apply_accepted_start_effect(store, &accepted, &claim, &start);
    }

    let disposition = inbox
        .receive(&start, |envelope| {
            if envelope != &start {
                return Err(fullmag_application::ExecutionError::ProtocolFenceRejected);
            }
            let current_claim = retry_worker_claim_store_busy(
                store,
                claim.run_id.as_str(),
                claim.task_id.as_str(),
                || {
                    fullmag_runtime_control::load_current_task_claim(
                        store,
                        &claim.run_id,
                        claim.task_id.as_str(),
                    )
                },
            )
            .map_err(|error| {
                fullmag_application::ExecutionError::Invalid(format!(
                    "revalidate worker process claim: {error:#}"
                ))
            })?;
            if !claim.is_same_or_renewed_by(&current_claim) {
                return Err(fullmag_application::ExecutionError::ProtocolFenceRejected);
            }
            Ok(())
        })
        .map_err(|error| anyhow::anyhow!(error.to_string()))?;
    if disposition != fullmag_application::ProtocolDisposition::Accepted {
        bail!("worker process Start was already consumed; no solver was launched");
    }
    apply_accepted_start_effect(store, &accepted, &claim, &start)
}

fn recover_accepted_completion_for_publication(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    start: &fullmag_application::WorkerCommandEnvelope,
    accepted_step: &AcceptedWorkerStep,
    execution: &AcceptedRunnerExecution,
) -> Result<AcceptedRunnerExecution> {
    retry_store_writer_busy(|| {
        validate_accepted_worker_start_preconditions(store, start, accepted_step, "default")?;
        let step = accepted.study.steps.iter()
            .find(|step| step.step_id == accepted_step.step_id)
            .context("completed worker step is missing from its immutable StudyPlan")?;
        let contract = match &accepted_step.execution_plan.backend_plan {
            fullmag_ir::BackendPlanIR::AntennaRetainedCurrentFieldInspection(_) =>
                WorkerOutputContract::RetainedCurrentV6,
            fullmag_ir::BackendPlanIR::AntennaRetainedPreparationFieldInspection(_) =>
                WorkerOutputContract::RetainedAssetFieldV7,
            fullmag_ir::BackendPlanIR::AntennaRetainedDirectFieldInspection(_) =>
                WorkerOutputContract::RetainedDirectV7,
            plan => WorkerOutputContract::for_fdm(plan),
        };
        let identity = worker_execution_receipt_identity(start, accepted_step, "default")?;
        refuse_known_prelaunch_failure(&execution.attempt_output_dir, &identity)?;
        // Inputs and scientific bindings were validated before the one native
        // dispatch. Read its exact immutable completion here, never its launcher.
        let expected_state = if execution.terminal_publication.is_some() {
            None
        } else {
            execution.accepted_state_ref.as_ref()
        };
        let wire = read_completed_worker_receipt_for_publication(
            store, &execution.attempt_output_dir, &identity,
        )?;
        // The metadata writer guard has ended; immutable CAS validation is shared
        // with the existing read-only recovery path.
        let recovered = recover_completed_worker_execution_from_receipt(
            store, &execution.attempt_output_dir, &identity, &step.outputs,
            accepted_step.claim.lease.budget.storage_bytes, expected_state,
            execution.observation_source.as_ref().map(|source| source.grid_cells), contract, wire,
        )?;
        if let Some(terminal) = &recovered.terminal_publication {
            fullmag_runtime_control::validate_prepared_terminal_publication(store, accepted_step, terminal)?;
        }
        Ok(recovered)
    })
}

fn captured_source_bytes_for_first_task(
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    step_id: &str,
) -> Option<u64> {
    let bytes = accepted.captured_source_bytes?;
    let first = accepted.lowered.steps.iter().find(|step| {
        matches!(step.status, fullmag_plan::StudyStepLoweringStatus::Planned)
    })?;
    (first.step_id == step_id).then_some(bytes)
}

fn check_source_capture_limit(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    step: &AcceptedWorkerStep,
    interrupt: &AtomicBool,
) -> Result<bool> {
    let Some(bytes) = captured_source_bytes_for_first_task(accepted, &step.step_id) else {
        return Ok(true);
    };
    let Some(session_id) = accepted.run.specification.parameters
        .pointer("/live_workspace/session_id")
        .and_then(serde_json::Value::as_str)
    else {
        return Ok(true);
    };
    match existing_private_attempt_output_dir(store, &step.claim) {
        Ok(_) => return Ok(true),
        Err(error) if is_not_found_error(&error) => (),
        Err(error) => return Err(error).context("inspect attempt for source package preflight"),
    }

    crate::resource_limit_approval::wait_for_worker_limit_approval(
        store,
        &step.claim,
        session_id,
        Some(interrupt),
        |policy| {
            Ok(policy.maximum_warning(
                crate::resource_limits::LimitId::SourceCaptureBytes,
                bytes,
                None,
            ).into_iter().collect())
        },
    )
}

fn apply_accepted_start_effect(
    store: &SessionStore,
    accepted: &fullmag_runtime_control::AcceptedStudySnapshot,
    claim: &fullmag_application::TaskClaim,
    start: &fullmag_application::WorkerCommandEnvelope,
) -> Result<AcceptedWorkerProcessOutcome> {
    let start_rehydration_started_at = Instant::now();
    let accepted_step = retry_store_writer_busy(|| {
        fullmag_runtime_control::load_accepted_worker_step_for_start_from_snapshot(
            store,
            accepted,
            start,
        )
    })
    .context("load accepted worker step")?;
    eprintln!(
        "accepted worker Start context rehydrated from immutable snapshot (elapsed_ms={})",
        start_rehydration_started_at.elapsed().as_millis()
    );
    let recovered_coordinator =
        retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, claim))
            .context("recover worker coordinator before Start")?;
    let mut coordinator =
        fullmag_application::DurableWorkerCoordinator::new(recovered_coordinator.coordinator);
    match coordinator.phase() {
        fullmag_application::CoordinatorPhase::Preparing => {
            commit_worker_event(
                store,
                &mut coordinator,
                fullmag_application::WorkerEvent::Started,
            )
            .context("persist worker Started event")?;
        }
        fullmag_application::CoordinatorPhase::Running
        | fullmag_application::CoordinatorPhase::Terminal => {}
        _ => bail!("accepted Start is no longer runnable"),
    }

    let control = WorkerControlLoop::start(store.root(), claim.clone())?;
    accepted_worker_test_delay_after_started(&control.interrupt_requested)?;
    // The modal worker combines this with its disk, RAM and VRAM preflight.
    if !matches!(&accepted_step.execution_plan.backend_plan, fullmag_ir::BackendPlanIR::FemEigen(_))
        && accepted_step.execution_plan.backend_plan.bdmm_eigen().is_none()
        && !check_source_capture_limit(store, accepted, &accepted_step, &control.interrupt_requested)?
    {
        let control_result = finish_worker_control(store, claim, control)?;
        return publish_worker_stopped(store, claim, control_result);
    }

    let execution = execute_accepted_worker_start_from_snapshot(
        store,
        accepted,
        start,
        &accepted_step,
        DEFAULT_ACCEPTED_CASE_ID,
        Some(&control.interrupt_requested),
    );
    let execution = match execution {
        Ok(execution) => execution,
        Err(error) if error.is::<crate::accepted_relax_equilibrium::RelaxHandoffBudgetExhausted>()
            || error.chain().any(|cause| matches!(
                cause.downcast_ref::<fullmag_runner::ClosedLoopExecutionError>(),
                Some(fullmag_runner::ClosedLoopExecutionError::NativeCallFailed { .. })
            )) => {
            return publish_native_call_failure(store, claim, control, error);
        }
        Err(error) => return Err(error).context("execute accepted worker Start"),
    };
    if execution.status == RunStatus::Cancelled {
        let control_result = finish_worker_control(store, claim, control)?;
        return publish_worker_stopped(store, claim, control_result);
    }
    let receipt_store = retry_store_writer_busy(|| {
        SessionStore::open_existing(store.root().to_path_buf())
            .context("reopen worker receipt store")
    })?;
    let durable_execution = recover_accepted_completion_for_publication(
        &receipt_store, accepted, start, &accepted_step, &execution,
    )
    .context("recover completed worker receipt before publication")?;
    if !durable_execution.recovered_from_receipt
        || durable_execution.status != execution.status
        || durable_execution.completed_step_count != execution.completed_step_count
        || durable_execution.outputs != execution.outputs
        || durable_execution.accepted_state_ref != execution.accepted_state_ref
        || durable_execution.terminal_publication != execution.terminal_publication
        || durable_execution.completion != execution.completion
        || terminal_stats_identity(durable_execution.terminal_stats.as_ref())?
            != terminal_stats_identity(execution.terminal_stats.as_ref())?
    {
        bail!("worker receipt recovery differs from the completed runner output");
    }
    // Evaluate immutable terminal observables while this process still owns
    // the solver's resource lease. HTTP handlers only adopt the CAS bundle.
    if !control.interrupt_requested.load(Ordering::Acquire)
        && accepted_step.execution_plan.backend_plan.bdmm_eigen().is_none()
        && !matches!(
            accepted_step.execution_plan.backend_plan,
            fullmag_ir::BackendPlanIR::FemFrequencyResponse(_) | fullmag_ir::BackendPlanIR::FemEigen(_)
        )
    {
        if accepted.run.specification.parameters.get("live_workspace").is_some() {
            let receipt = worker_execution_receipt_identity(start, &accepted_step, DEFAULT_ACCEPTED_CASE_ID)?;
            scalar_history::publish_scalar_history(
                store, &durable_execution.attempt_output_dir, &accepted_step, &receipt, &durable_execution.outputs,
            ).context("publish accepted scalar history")?;
        }
        crate::accepted_field_materialization_worker::prepare_and_publish(
            store, accepted, &accepted_step, &durable_execution,
        )
        .context("publish accepted terminal observables")?;
    }
    let retire_unpublished_modal_pins_after_stop = |store: &SessionStore| {
        if durable_execution
            .outputs
            .iter()
            .any(|output| output.codec_id == fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID)
        {
            if let Err(error) = retry_store_writer_busy(|| {
                crate::accepted_fem_modal_worker::release_unpublished_modal_publication_pins_for_outputs(
                    store,
                    &durable_execution.outputs,
                )
            }) {
                tracing::warn!(
                    error = %error,
                    "deferring scoped modal CAS pin cleanup after Stopped attempt"
                );
            }
        }
    };
    if control.interrupt_requested.load(Ordering::Acquire) {
        let control_result = finish_worker_control(store, claim, control)?;
        let stopped = publish_worker_stopped(store, claim, control_result)?;
        retire_unpublished_modal_pins_after_stop(store);
        return Ok(stopped);
    }
    loop {
        let recovered_before_completing =
            retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, claim))
                .context("recover worker coordinator before completion barrier")?;
        match recovered_before_completing.coordinator.phase() {
            fullmag_application::CoordinatorPhase::Stopping => {
                let control_result = finish_worker_control(store, claim, control)?;
                let stopped = publish_worker_stopped(store, claim, control_result)?;
                retire_unpublished_modal_pins_after_stop(store);
                return Ok(stopped);
            }
            fullmag_application::CoordinatorPhase::Running => {
                let mut coordinator = fullmag_application::DurableWorkerCoordinator::new(
                    recovered_before_completing.coordinator,
                );
                match commit_worker_event(
                    store,
                    &mut coordinator,
                    fullmag_application::WorkerEvent::Completing,
                ) {
                    Ok(()) => break,
                    Err(error) => {
                        let raced = retry_store_writer_busy(|| {
                            fullmag_runtime_control::recover_coordinator(store, claim)
                        })
                        .context("recover worker completion barrier race")?;
                        if raced.coordinator.phase()
                            == fullmag_application::CoordinatorPhase::Stopping
                        {
                            let control_result = finish_worker_control(store, claim, control)?;
                            let stopped = publish_worker_stopped(store, claim, control_result)?;
                            retire_unpublished_modal_pins_after_stop(store);
                            return Ok(stopped);
                        }
                        return Err(error).context("persist worker Completing event");
                    }
                }
            }
            _ => bail!("accepted worker completion barrier requires a running coordinator"),
        }
    }
    let control_result = finish_worker_control(store, claim, control)?;
    if control_result.stop_received {
        let stopped = publish_worker_stopped(store, claim, control_result)?;
        retire_unpublished_modal_pins_after_stop(store);
        return Ok(stopped);
    }
    let published = retry_store_writer_busy(|| {
        // Hold one (re-entrant) writer lease across the whole publication.
        // Its CAS puts and catalog append are separate transactions; on a
        // slow store a busy writer between them restarted the publication
        // from scratch until the retry budget ran out.
        let _publication = store.write_transaction()?;
        if let Some(terminal) = &durable_execution.terminal_publication {
            fullmag_runtime_control::publish_terminal_study_outputs(store,accepted,claim,
                &accepted_step.step_id,&durable_execution.outputs,terminal)
        } else {
        fullmag_runtime_control::publish_study_outputs(
            store,
            accepted,
            claim,
            &accepted_step.step_id,
            &durable_execution.outputs,
            durable_execution.accepted_state_ref.as_ref(),
            durable_execution.observation_source.as_ref(),
        )
        }
    })
    .context("publish accepted worker outputs")?;
    retry_store_writer_busy(|| {
        fullmag_runtime_control::validate_study_task_completion(store, claim)
    })
    .context("validate accepted worker completion barrier")?;
    if durable_execution
        .outputs
        .iter()
        .any(|output| output.codec_id == fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID)
    {
        if let Err(error) = retry_store_writer_busy(|| {
            crate::accepted_fem_modal_worker::release_modal_publication_pins_for_outputs(
                store,
                claim.run_id.as_str(),
                &published,
                claim.task_id.as_str(),
                claim.attempt_id.as_str(),
                claim.ownership_epoch.value(),
                &durable_execution.outputs,
            )
        }) {
            tracing::warn!(
                error = %error,
                "deferring scoped modal CAS pin retirement after durable output catalog commit"
            );
        }
    }
    let recovered_before_completion =
        retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, claim))
            .context("recover worker coordinator before completion publication")?;
    let mut coordinator =
        fullmag_application::DurableWorkerCoordinator::new(recovered_before_completion.coordinator);
    match coordinator.phase() {
        fullmag_application::CoordinatorPhase::Running => {
            commit_worker_event(
                store,
                &mut coordinator,
                fullmag_application::WorkerEvent::Completed {
                    assessment: fullmag_application::ScientificAssessment::Unassessed,
                },
            )
            .context("persist worker Completed event")?;
        }
        fullmag_application::CoordinatorPhase::Terminal
            if matches!(
                coordinator.checkpoint().task.lifecycle,
                fullmag_application::TaskLifecycle::Succeeded
            ) => {}
        _ => bail!("accepted worker completion requires a running or succeeded coordinator"),
    }
    Ok(AcceptedWorkerProcessOutcome::Completed(
        AcceptedWorkerProcessResult {
            execution,
            output_catalog: published,
            receipt_recovered_before_publication: true,
        },
    ))
}

/// Freeze new heartbeats with the existing Completing barrier, drain every
/// prior control command, then publish failure. Terminal events forbid ACKs.
fn publish_native_call_failure(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    control: WorkerControlLoop,
    error: anyhow::Error,
) -> Result<AcceptedWorkerProcessOutcome> {
    {
        let _transaction = retry_store_writer_busy(|| store.write_transaction())?;
        let recovered = fullmag_runtime_control::recover_coordinator(store, claim)?;
        let mut coordinator =
            fullmag_application::DurableWorkerCoordinator::new(recovered.coordinator);
        match coordinator.phase() {
            fullmag_application::CoordinatorPhase::Stopping => {}
            fullmag_application::CoordinatorPhase::Running => {
                commit_worker_event(store, &mut coordinator,
                    fullmag_application::WorkerEvent::Completing)?;
            }
            _ => bail!("native failure barrier requires the exact running or stopping claim"),
        }
    }
    let control_result = finish_worker_control(store, claim, control)?;
    if control_result.stop_received {
        return publish_worker_stopped(store, claim, control_result);
    }
    let stopped = {
        let _transaction = retry_store_writer_busy(|| store.write_transaction())?;
        let recovered = fullmag_runtime_control::recover_coordinator(store, claim)?;
        let mut coordinator =
            fullmag_application::DurableWorkerCoordinator::new(recovered.coordinator);
        match coordinator.phase() {
            fullmag_application::CoordinatorPhase::Stopping => true,
            fullmag_application::CoordinatorPhase::Running => {
                commit_worker_event(store, &mut coordinator,
                    fullmag_application::WorkerEvent::Failed {
                        retryable: false, reason: format!("{error:#}"),
                    })?;
                false
            }
            _ => bail!("native failure publication requires the exact running or stopping claim"),
        }
    };
    if stopped {
        let interrupt = AtomicBool::new(false);
        let consumed = consume_worker_control_commands(store, claim, &interrupt)?;
        return publish_worker_stopped(store, claim, consumed);
    }
    // The process remains unsuccessful. Only its fenced terminal report and
    // the supervisor's reaped-child proof permit release of this allocation.
    Err(error).context("reported nonretryable prepared native failure")
}

fn finish_worker_control(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    control: WorkerControlLoop,
) -> Result<WorkerControlLoopResult> {
    let mut result = control.finish()?;
    let final_interrupt = AtomicBool::new(false);
    let final_result = consume_worker_control_commands(store, claim, &final_interrupt)?;
    result.stop_received |= final_result.stop_received;
    result.acknowledged_heartbeat_count += final_result.acknowledged_heartbeat_count;
    Ok(result)
}

fn publish_worker_stopped(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    control_result: WorkerControlLoopResult,
) -> Result<AcceptedWorkerProcessOutcome> {
    if !control_result.stop_received {
        bail!("runner cancellation requires an applied durable worker Stop command");
    }
    let recovered =
        retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, claim))
            .context("recover worker coordinator before Stopped acknowledgement")?;
    let mut coordinator = fullmag_application::DurableWorkerCoordinator::new(recovered.coordinator);
    match coordinator.phase() {
        fullmag_application::CoordinatorPhase::Stopping => {
            commit_worker_event(
                store,
                &mut coordinator,
                fullmag_application::WorkerEvent::Stopped,
            )
            .context("persist worker-originated Stopped event")?;
        }
        fullmag_application::CoordinatorPhase::Terminal
            if matches!(
                coordinator.checkpoint().task.lifecycle,
                fullmag_application::TaskLifecycle::Cancelled
            ) => {}
        _ => bail!("worker Stopped acknowledgement requires a durable Stop command"),
    }
    Ok(AcceptedWorkerProcessOutcome::Stopped {
        acknowledged_heartbeat_count: control_result.acknowledged_heartbeat_count,
    })
}

impl WorkerControlLoop {
    fn start(store_root: &Path, claim: fullmag_application::TaskClaim) -> Result<Self> {
        let interrupt_requested = Arc::new(AtomicBool::new(false));
        let execution_finished = Arc::new(AtomicBool::new(false));
        let thread_interrupt = Arc::clone(&interrupt_requested);
        let thread_finished = Arc::clone(&execution_finished);
        let store_root = store_root.to_path_buf();
        let handle = std::thread::Builder::new()
            .name("fullmag-accepted-worker-control".into())
            .spawn(move || {
                let store = SessionStore::open_existing(store_root)
                    .context("open session store for worker control loop")?;
                let mut inbox = recover_worker_control_inbox(&store, &claim)?;
                let mut acknowledged_heartbeat_count = 0_usize;
                loop {
                    let consumed = consume_worker_control_commands_with_inbox(
                        &store,
                        &claim,
                        &thread_interrupt,
                        &mut inbox,
                    )?;
                    acknowledged_heartbeat_count += consumed.acknowledged_heartbeat_count;
                    if consumed.stop_received {
                        return Ok(WorkerControlLoopResult {
                            stop_received: true,
                            acknowledged_heartbeat_count,
                        });
                    }
                    if thread_finished.load(Ordering::Acquire) {
                        return Ok(WorkerControlLoopResult {
                            stop_received: false,
                            acknowledged_heartbeat_count,
                        });
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            })
            .context("spawn accepted worker control loop")?;
        Ok(Self {
            interrupt_requested,
            execution_finished,
            handle,
        })
    }

    fn finish(self) -> Result<WorkerControlLoopResult> {
        self.execution_finished.store(true, Ordering::Release);
        self.handle
            .join()
            .map_err(|_| anyhow::anyhow!("accepted worker control loop panicked"))?
    }
}

fn consume_worker_control_commands(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    interrupt_requested: &AtomicBool,
) -> Result<WorkerControlLoopResult> {
    let mut inbox = recover_worker_control_inbox(store, claim)?;
    consume_worker_control_commands_with_inbox(store, claim, interrupt_requested, &mut inbox)
}

fn recover_worker_control_inbox(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
) -> Result<fullmag_runtime_control::DurableWorkerInbox> {
    let store_root = store.root().to_path_buf();
    retry_store_writer_busy(|| {
        let worker_store = SessionStore::open_existing(store_root.clone())
            .context("open durable worker inbox store for control command")?;
        fullmag_runtime_control::DurableWorkerInbox::recover(worker_store, claim.clone())
    })
    .context("recover durable worker inbox for control command")
}

fn consume_worker_control_commands_with_inbox(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    interrupt_requested: &AtomicBool,
    inbox: &mut fullmag_runtime_control::DurableWorkerInbox,
) -> Result<WorkerControlLoopResult> {
    let mut acknowledged_heartbeat_count = 0_usize;
    loop {
        let checkpoint = inbox.checkpoint();
        if checkpoint.claim != claim.identity() {
            bail!("worker control inbox belongs to a stale task claim");
        }
        if checkpoint.pending.is_some() {
            bail!("worker control inbox has an uncertain pending command");
        }
        let catalog = store
            .read_run_catalog(claim.run_id.as_str())?
            .context("worker control command requires its run catalog")?;
        let task = catalog
            .tasks
            .iter()
            .find(|task| task.task_id == claim.task_id.as_str())
            .context("worker control command task is missing from its run catalog")?;
        if task.attempt_id.as_deref() != Some(claim.attempt_id.as_str())
            || task.ownership_epoch != Some(claim.ownership_epoch.value())
        {
            bail!("worker control catalog belongs to a stale task claim");
        }
        let durable_command_count = task
            .coordinator_watermark
            .as_ref()
            .map_or(0, |watermark| watermark.command_sequence);
        if durable_command_count <= checkpoint.applied.len() as u64 {
            return Ok(WorkerControlLoopResult {
                stop_received: false,
                acknowledged_heartbeat_count,
            });
        }
        let recovered =
            retry_store_writer_busy(|| fullmag_runtime_control::recover_coordinator(store, claim))
                .context("recover coordinator for worker control command")?;
        let Some(command) = recovered.commands.get(checkpoint.applied.len()).cloned() else {
            return Ok(WorkerControlLoopResult {
                stop_received: false,
                acknowledged_heartbeat_count,
            });
        };
        match &command.command {
            fullmag_application::WorkerCommand::Heartbeat {
                lease_heartbeat_sequence,
            } => {
                inbox.receive_control(&command, |_| Ok(()))?;
                // Keep recovery, duplicate detection, and ACK publication under
                // one writer fence so Completing cannot stale this watermark.
                let _transaction = retry_store_writer_busy(|| store.write_transaction())?;
                let recovered_after_apply =
                    fullmag_runtime_control::recover_coordinator(store, claim)
                        .context("recover coordinator before worker HeartbeatAck")?;
                if !recovered_after_apply.events.iter().any(|event| {
                    matches!(
                        &event.event,
                        fullmag_application::WorkerEvent::HeartbeatAck {
                            lease_heartbeat_sequence: acknowledged
                        } if acknowledged == lease_heartbeat_sequence
                    )
                }) {
                    let mut coordinator = fullmag_application::DurableWorkerCoordinator::new(
                        recovered_after_apply.coordinator,
                    );
                    commit_worker_event(
                        store,
                        &mut coordinator,
                        fullmag_application::WorkerEvent::HeartbeatAck {
                            lease_heartbeat_sequence: *lease_heartbeat_sequence,
                        },
                    )
                    .context("persist worker-originated HeartbeatAck")?;
                }
                acknowledged_heartbeat_count += 1;
            }
            fullmag_application::WorkerCommand::Stop { .. } => {
                inbox.receive_control(&command, |_| {
                    interrupt_requested.store(true, Ordering::Release);
                    Ok(())
                })?;
                return Ok(WorkerControlLoopResult {
                    stop_received: true,
                    acknowledged_heartbeat_count,
                });
            }
            fullmag_application::WorkerCommand::Prepare { .. }
            | fullmag_application::WorkerCommand::Start => {
                bail!("worker control loop found an unapplied startup command")
            }
            fullmag_application::WorkerCommand::Release => {
                bail!("worker control loop received Release before terminal process exit")
            }
        }
    }
}

fn accepted_worker_test_fail_before_start_effect() -> Result<()> {
    if std::env::var("FULLMAG_ENABLE_TEST_HOOKS").as_deref() == Ok("1")
        && std::env::var("FULLMAG_TEST_ACCEPTED_WORKER_FAIL_BEFORE_EFFECT").as_deref() == Ok("1")
    {
        bail!("controlled accepted worker failure before durable side effect");
    }
    Ok(())
}

fn retry_store_writer_busy<T>(operation: impl FnMut() -> Result<T>) -> Result<T> {
    fullmag_runtime_control::retry_worker_store_transient(operation)
}

/// Retry only idempotent claim/lease validation while honoring a durable
/// cancellation intent. Durable inbox, journal, and solver effects keep
/// their existing reconciliation boundaries and are never replayed here.
fn retry_worker_claim_store_busy<T>(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    mut operation: impl FnMut() -> Result<T>,
) -> Result<T> {
    let deadline = Instant::now() + ACCEPTED_WORKER_CLAIM_RETRY_LIMIT;
    loop {
        match operation() {
            Ok(value) => return Ok(value),
            Err(error)
                if is_store_writer_busy(&error) && Instant::now() < deadline =>
            {
                if store
                    .read_task_cancellation_intent(run_id, task_id)?
                    .is_some()
                {
                    bail!("accepted worker claim operation cancelled by durable task cancellation");
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(error);
                }
                std::thread::sleep(ACCEPTED_WORKER_CLAIM_RETRY_DELAY.min(remaining));
            }
            Err(error) => return Err(error),
        }
    }
}

fn accepted_worker_test_delay_after_started(interrupt_requested: &AtomicBool) -> Result<()> {
    if std::env::var("FULLMAG_ENABLE_TEST_HOOKS").as_deref() != Ok("1") {
        return Ok(());
    }
    let Some(value) = std::env::var_os("FULLMAG_TEST_ACCEPTED_WORKER_AFTER_STARTED_DELAY_MS")
    else {
        return Ok(());
    };
    let milliseconds = value
        .to_str()
        .context("accepted worker test delay must be valid UTF-8")?
        .parse::<u64>()
        .context("accepted worker test delay must be an integer")?;
    if milliseconds == 0 || milliseconds > 30_000 {
        bail!("accepted worker test delay must be within 1..=30000 milliseconds");
    }
    let deadline = Instant::now() + Duration::from_millis(milliseconds);
    while Instant::now() < deadline && !interrupt_requested.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn commit_worker_event(
    store: &SessionStore,
    coordinator: &mut fullmag_application::DurableWorkerCoordinator,
    event: fullmag_application::WorkerEvent,
) -> Result<()> {
    for _ in 0..8 {
        let checkpoint = coordinator.checkpoint();
        let sequence = checkpoint
            .event_sequence
            .checked_add(1)
            .context("worker event sequence exhausted")?;
        let envelope = fullmag_application::WorkerEventEnvelope {
            schema_version: coordinator.protocol_schema().into(),
            message_id: uuid::Uuid::new_v4().simple().to_string(),
            sequence,
            claim: checkpoint.claim.identity(),
            event: event.clone(),
        };
        let expected = envelope.clone();
        let mut publication_error = None;
        let result = coordinator.commit_event(envelope, |transition| {
            fullmag_runtime_control::commit_transition(store, transition)
                .map(|_| ())
                .map_err(|error| {
                    publication_error = Some(error);
                    fullmag_application::CoordinatorError::Invalid(
                        "durable worker event publication failed".into(),
                    )
                })
        });
        match (result, publication_error) {
            (Ok(_), None) => return Ok(()),
            (_, Some(error)) if is_store_writer_busy(&error) => {
                match retry_pending_worker_event(store, coordinator, &expected) {
                    Ok(()) => return Ok(()),
                    Err(error) if is_coordinator_watermark_conflict(&error) => {
                        let claim = coordinator.claim().clone();
                        let recovered = retry_store_writer_busy(|| {
                            fullmag_runtime_control::recover_coordinator(store, &claim)
                        })
                        .context("recover worker coordinator after retried transition race")?;
                        *coordinator = fullmag_application::DurableWorkerCoordinator::new(
                            recovered.coordinator,
                        );
                    }
                    Err(error) => return Err(error),
                }
            }
            (_, Some(error)) if is_coordinator_watermark_conflict(&error) => {
                let claim = coordinator.claim().clone();
                let recovered = retry_store_writer_busy(|| {
                    fullmag_runtime_control::recover_coordinator(store, &claim)
                })
                .context("recover worker coordinator after concurrent transition")?;
                *coordinator =
                    fullmag_application::DurableWorkerCoordinator::new(recovered.coordinator);
            }
            (_, Some(error)) => return Err(error).context("publish durable worker event"),
            (Err(error), None) => {
                return Err(anyhow::Error::new(error)).context("commit worker event");
            }
        }
    }
    bail!("worker event publication exceeded concurrent transition retry limit")
}

/// Re-publish the coordinator's retained event. Only the busy writer is
/// retried, with the worker wait: the supervisor, the scheduler passes and the
/// API take the unfair writer back to back, so a five-second lockstep poll
/// failed running tasks on a 9p host folder (HeartbeatAck lagged 8-20 s).
fn retry_pending_worker_event(
    store: &SessionStore,
    coordinator: &mut fullmag_application::DurableWorkerCoordinator,
    expected: &fullmag_application::WorkerEventEnvelope,
) -> Result<()> {
    let published = fullmag_runtime_control::retry_store_writer_busy_within(
        fullmag_runtime_control::WORKER_STORE_WRITER_WAIT,
        || {
            let mut publication_error = None;
            let result = coordinator.retry_publication(|transition| {
                fullmag_runtime_control::commit_transition(store, transition)
                    .map(|_| ())
                    .map_err(|error| {
                        publication_error = Some(error);
                        fullmag_application::CoordinatorError::Invalid(
                            "durable worker event publication retry failed".into(),
                        )
                    })
            });
            match (result, publication_error) {
                (Ok(message), None) => Ok(message),
                (_, Some(error)) => Err(error),
                (Err(error), None) => Err(anyhow::Error::new(error)),
            }
        },
    )
    .context("publish durable worker event")?;
    match published {
        fullmag_application::CoordinatorMessage::Event(envelope) if envelope == *expected => {
            Ok(())
        }
        fullmag_application::CoordinatorMessage::Event(_) => {
            bail!("retried worker event differs from the retained publication")
        }
        fullmag_application::CoordinatorMessage::Command(_) => {
            bail!("retried worker publication is not an event")
        }
    }
}

fn is_store_writer_busy(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| cause.is::<fullmag_session::StoreWriterBusy>())
}

fn is_coordinator_watermark_conflict(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("coordinator journal cross-stream watermark changed")
}

/// Convert the runner's explicit output files and terminal result into the
/// typed allow-list required by accepted study publication.
pub(crate) fn collect_runner_study_outputs(
    declared: &[StudyOutputPort],
    case_id: &str,
    result: &RunResult,
    attempt_output_dir: &Path,
    max_output_bytes: u64,
) -> Result<Vec<StudyOutputPayload>> {
    collect_runner_study_outputs_with_lifecycle(declared, case_id, result, attempt_output_dir,
        max_output_bytes, None, None)
}

fn collect_runner_study_outputs_with_lifecycle(
    declared: &[StudyOutputPort],
    case_id: &str,
    result: &RunResult,
    attempt_output_dir: &Path,
    max_output_bytes: u64,
    lifecycle: Option<&fullmag_runner::constraints::FrozenOutputLifecycleV1>,
    mut charge_snapshot: Option<&mut fdm_gpu_charge::SnapshotCheck<'_>>,
) -> Result<Vec<StudyOutputPayload>> {
    if result.status != RunStatus::Completed {
        bail!("accepted study outputs require a completed runner result");
    }
    fullmag_session::repository_path::validate_store_id(case_id)
        .context("accepted worker case id is invalid")?;

    let mut seen_ports = BTreeSet::new();
    let mut seen_object_hashes = BTreeSet::new();
    let mut cached_final_state: Option<(Vec<u8>, &'static str, &'static str)> = None;
    let mut outputs = Vec::with_capacity(declared.len());
    let mut total_bytes = 0_u64;
    for port in declared {
        fullmag_session::repository_path::validate_store_id(&port.port_id).with_context(|| {
            format!("accepted worker output port `{}` is invalid", port.port_id)
        })?;
        if !seen_ports.insert(port.port_id.as_str()) {
            bail!(
                "accepted worker output port `{}` is duplicated",
                port.port_id
            );
        }

        match port.data_kind {
            StudyPortDataKind::InitialState => {
                let bytes = read_explicit_runner_artifact(
                    attempt_output_dir,
                    RUNNER_INITIAL_STATE_FILE,
                    max_output_bytes.saturating_sub(total_bytes),
                )?;
                push_typed_output(
                    &mut outputs,
                    &mut total_bytes,
                    &mut seen_object_hashes,
                    charge_snapshot.as_deref_mut(),
                    max_output_bytes,
                    port,
                    case_id,
                    "initial_state",
                    fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
                    fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
                    bytes,
                )?;
            }
            StudyPortDataKind::State => {
                // Read, validate, and encode `RUNNER_FINAL_STATE_FILE` once and share it across
                // `final_state` and any aliased post-stage `SaveState` ports without double-counting
                // identical CAS bytes against `max_output_bytes`.
                if cached_final_state.is_none() {
                    let bytes = read_explicit_runner_artifact(
                        attempt_output_dir,
                        RUNNER_FINAL_STATE_FILE,
                        max_output_bytes.saturating_sub(total_bytes),
                    )?;
                    let encoded = if let Some(lifecycle) = lifecycle {
                        let decoded = fullmag_application::decode_study_artifact_bytes(
                            "state",
                            fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
                            fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
                            &bytes,
                        )?;
                        let DecodedStudyArtifact::MagnetizationState(state) = decoded else {
                            bail!("terminal M codec returned another state kind");
                        };
                        // Runner already validated the child against the actual terminal state.
                        // The envelope binds that state semantically; its raw hash covers the whole envelope.
                        let child = lifecycle
                            .frozen_spins
                            .as_ref()
                            .map(serde_json::to_string)
                            .transpose()?
                            .map(serde_json::value::RawValue::from_string)
                            .transpose()?;
                        let set = serde_json::value::RawValue::from_string(serde_json::to_string(
                            &lifecycle.frozen_activation_set,
                        )?)?;
                        if let Some(child) = &lifecycle.frozen_spins {
                            if state.step > child.step
                                || !fullmag_runner::terminal_output_times_coalesce(
                                    child.time_s,
                                    state.time_s,
                                )
                                || child.magnetization.len() != state.values.len()
                                || child
                                    .magnetization
                                    .iter()
                                    .flatten()
                                    .zip(state.values.iter().flatten())
                                    .any(|(left, right)| left.to_bits() != right.to_bits())
                            {
                                bail!("terminal lifecycle child differs from final M output");
                            }
                        }
                        let terminal_clock = lifecycle.frozen_spins.as_ref().map(|child| {
                            fullmag_quantities::ObservationClock {
                                accepted_step: child.step,
                                time_seconds: child.time_s,
                                dt_seconds: (child.dt > 0.0).then_some(child.dt),
                            }
                        });
                        (
                            fullmag_application::encode_frozen_study_state(
                                &bytes,
                                child.as_deref(),
                                &set,
                                terminal_clock,
                            )?,
                            fullmag_application::STUDY_FROZEN_STATE_CODEC_ID,
                            fullmag_application::STUDY_FROZEN_STATE_CODEC_VERSION,
                        )
                    } else {
                        (
                            bytes,
                            fullmag_application::STUDY_MAGNETIZATION_CODEC_ID,
                            fullmag_application::STUDY_MAGNETIZATION_CODEC_VERSION,
                        )
                    };
                    cached_final_state = Some(encoded);
                }
                let (bytes, codec_id, codec_version) =
                    cached_final_state.as_ref().expect("cached final state").clone();
                push_typed_output(
                    &mut outputs,
                    &mut total_bytes,
                    &mut seen_object_hashes,
                    charge_snapshot.as_deref_mut(),
                    max_output_bytes,
                    port,
                    case_id,
                    "state",
                    codec_id,
                    codec_version,
                    bytes,
                )?;
            }
            StudyPortDataKind::Scalar if port.port_id == "total_energy" => {
                let final_step = result
                    .steps
                    .last()
                    .context("total_energy output requires a final runner step")?;
                let bytes = fullmag_application::encode_study_scalar_artifact(
                    "E_total",
                    "J",
                    final_step.e_total,
                    final_step.step,
                    final_step.time,
                )?;
                push_typed_output(
                    &mut outputs,
                    &mut total_bytes,
                    &mut seen_object_hashes,
                    charge_snapshot.as_deref_mut(),
                    max_output_bytes,
                    port,
                    case_id,
                    "scalar",
                    fullmag_application::STUDY_SCALAR_CODEC_ID,
                    fullmag_application::STUDY_SCALAR_CODEC_VERSION,
                    bytes,
                )?;
            }
            StudyPortDataKind::Scalar => {
                bail!(
                    "accepted worker has no explicit runner binding for scalar output port `{}`",
                    port.port_id
                );
            }
            unsupported => bail!(
                "accepted worker output kind `{unsupported:?}` has no registered runner binding"
            ),
        }
    }

    if let Some(check) = charge_snapshot.as_deref() {
        check.verify_result(&result.final_magnetization)?;
    }
    Ok(outputs)
}

#[allow(clippy::too_many_arguments)]
fn push_typed_output(
    outputs: &mut Vec<StudyOutputPayload>,
    total_bytes: &mut u64,
    seen_object_hashes: &mut BTreeSet<String>,
    charge_snapshot: Option<&mut fdm_gpu_charge::SnapshotCheck<'_>>,
    max_output_bytes: u64,
    port: &StudyOutputPort,
    case_id: &str,
    data_kind: &str,
    codec_id: &str,
    codec_version: &str,
    bytes: Vec<u8>,
) -> Result<()> {
    let content_hash = fullmag_application::study_artifact_content_sha256(&bytes);
    let is_new_object = !seen_object_hashes.contains(&content_hash);
    let next_total = if is_new_object {
        let byte_count =
            u64::try_from(bytes.len()).context("study output byte count overflowed")?;
        let candidate = total_bytes
            .checked_add(byte_count)
            .context("study output aggregate byte count overflowed")?;
        if candidate > max_output_bytes {
            bail!(
                "accepted study outputs exceed the attempt storage budget ({candidate} > {max_output_bytes} bytes)"
            );
        }
        candidate
    } else {
        *total_bytes
    };
    let decoded = fullmag_application::decode_study_artifact_bytes(data_kind, codec_id, codec_version, &bytes)
        .with_context(|| {
            format!(
                "runner bytes for output port `{}` are invalid",
                port.port_id
            )
        })?;
    if let Some(check) = charge_snapshot {
        // Reject inconsistent GPU evidence before project publication or a durable completion.
        check.observe(&decoded)?;
    }
    outputs.push(StudyOutputPayload {
        port_id: port.port_id.clone(),
        case_id: case_id.to_owned(),
        codec_id: codec_id.to_owned(),
        codec_version: codec_version.to_owned(),
        bytes,
    });
    if is_new_object {
        seen_object_hashes.insert(content_hash);
        *total_bytes = next_total;
    }
    Ok(())
}

pub(crate) fn read_explicit_runner_artifact(
    attempt_output_dir: &Path,
    file_name: &str,
    max_bytes: u64,
) -> Result<Vec<u8>> {
    let root_metadata = fs::symlink_metadata(attempt_output_dir).with_context(|| {
        format!(
            "inspect worker attempt output directory `{}`",
            attempt_output_dir.display()
        )
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        bail!("worker attempt output root must be a real directory");
    }
    let root = attempt_output_dir.canonicalize().with_context(|| {
        format!(
            "canonicalize worker attempt output directory `{}`",
            attempt_output_dir.display()
        )
    })?;
    let path = attempt_output_dir.join(file_name);
    let metadata = fs::symlink_metadata(&path)
        .with_context(|| format!("required runner artifact `{file_name}` is missing"))?;
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        bail!("required runner artifact `{file_name}` must be a regular file");
    }
    if metadata.len() == 0 || metadata.len() > max_bytes {
        bail!(
            "runner artifact `{file_name}` size {} is outside the remaining attempt storage budget {max_bytes}",
            metadata.len()
        );
    }
    let canonical_file = path
        .canonicalize()
        .with_context(|| format!("canonicalize runner artifact `{file_name}`"))?;
    if !canonical_file.starts_with(&root) {
        bail!("runner artifact `{file_name}` escapes the private attempt output directory");
    }
    let bytes =
        fs::read(&canonical_file).with_context(|| format!("read runner artifact `{file_name}`"))?;
    if u64::try_from(bytes.len()).ok() != Some(metadata.len()) {
        bail!("runner artifact `{file_name}` changed while it was being read");
    }
    Ok(bytes)
}

#[cfg(test)]
mod accepted_fdm_precision_tests {
    use super::accepted_fdm_execution_precision;
    use fullmag_application::RequestedExecution;
    use fullmag_ir::{ExecutionPrecision as Precision, FdmPlanIR, FdmPrecisionPolicyIR};

    fn request(device: &str, precision: &str) -> RequestedExecution {
        RequestedExecution {
            backend: "fdm".into(),
            device: device.into(),
            precision: precision.into(),
            mode: "strict".into(),
            minimum_resources: None,
        }
    }

    fn plan(precision: Precision) -> FdmPlanIR {
        FdmPlanIR {
            precision,
            precision_policy: FdmPrecisionPolicyIR::resolve(precision),
            ..Default::default()
        }
    }

    #[test]
    fn retains_cpu_gpu_double_and_admits_matching_single_grid_cuda_single() {
        let double = plan(Precision::Double);
        for device in ["cpu", "gpu"] {
            assert_eq!(
                accepted_fdm_execution_precision(
                    &request(device, "double"),
                    Precision::Double,
                    Some(&double),
                    false,
                    false,
                )
                .unwrap(),
                Precision::Double
            );
            assert_eq!(
                accepted_fdm_execution_precision(
                    &request(device, "double"),
                    Precision::Double,
                    None,
                    false,
                    false,
                )
                .unwrap(),
                Precision::Double
            );
        }
        let single = plan(Precision::Single);
        assert_eq!(
            accepted_fdm_execution_precision(
                &request("gpu", "single"),
                Precision::Single,
                Some(&single),
                false,
                false,
            )
            .unwrap(),
            Precision::Single
        );
    }

    #[test]
    fn refuses_cpu_multilayer_and_frozen_terminal_single_without_fallback() {
        let single = plan(Precision::Single);
        for (device, grid, frozen) in [
            ("cpu", Some(&single), false),
            ("gpu", None, false),
            ("gpu", Some(&single), true),
            ("auto", Some(&single), false),
        ] {
            assert!(accepted_fdm_execution_precision(
                &request(device, "single"),
                Precision::Single,
                grid,
                frozen,
                false,
            )
            .is_err());
        }
        let mut extended = request("gpu", "single");
        extended.mode = "extended".into();
        assert!(accepted_fdm_execution_precision(
            &extended,
            Precision::Single,
            Some(&single),
            false,
            false,
        )
        .is_err());
    }

    #[test]
    fn admits_extended_only_for_the_fp64_rk45_current_expression_lanes() {
        let mut single = plan(Precision::Double);
        single.integrator = Some(fullmag_ir::IntegratorChoice::Rk45);
        single.slonczewski_time_expression = Some(fullmag_ir::TimeExpressionIR {
            source: "sin(t)".into(), constants: Default::default(), event_times_s: Vec::new(),
        });

        for device in ["cpu", "gpu"] {
            let mut request = request(device, "double");
            request.mode = "extended".into();
            assert_eq!(
                accepted_fdm_execution_precision(&request, Precision::Double, Some(&single), false, false).unwrap(),
                Precision::Double,
                "device={device}",
            );
        }

        let mut strict_gpu = request("gpu", "double");
        strict_gpu.mode = "strict".into();
        assert!(accepted_fdm_execution_precision(&strict_gpu, Precision::Double, Some(&single), false, false).is_err());
        single.integrator = Some(fullmag_ir::IntegratorChoice::Heun);
        let mut extended_cpu = request("cpu", "double");
        extended_cpu.mode = "extended".into();
        assert!(accepted_fdm_execution_precision(&extended_cpu, Precision::Double, Some(&single), false, false).is_err());
    }

    #[test]
    fn admits_inactive_time_expression_stages_without_enabling_constant_current() {
        let mut request = request("gpu", "double");
        request.mode = "extended".into();
        let mut stage = plan(Precision::Double);
        stage.integrator = Some(fullmag_ir::IntegratorChoice::Rk23);
        assert_eq!(
            accepted_fdm_execution_precision(&request, Precision::Double, Some(&stage), false, true)
                .unwrap(),
            Precision::Double,
        );
        assert!(
            accepted_fdm_execution_precision(&request, Precision::Double, Some(&stage), false, false)
                .is_err()
        );
        assert!(
            accepted_fdm_execution_precision(&request, Precision::Double, Some(&stage), true, true)
                .is_err()
        );
        stage.current_density = Some([1.0, 0.0, 0.0]);
        assert!(
            accepted_fdm_execution_precision(&request, Precision::Double, Some(&stage), false, true)
                .is_err()
        );
    }

    #[test]
    fn rejects_request_ir_plan_and_numeric_policy_mismatches() {
        let single = plan(Precision::Single);
        assert!(accepted_fdm_execution_precision(
            &request("gpu", "single"),
            Precision::Double,
            Some(&single),
            false,
            false,
        )
        .is_err());
        assert!(accepted_fdm_execution_precision(
            &request("gpu", "single"),
            Precision::Single,
            Some(&plan(Precision::Double)),
            false,
            false,
        )
        .is_err());
        let mut bad_policy = single.clone();
        bad_policy.precision_policy.reduction = Precision::Single;
        assert!(accepted_fdm_execution_precision(
            &request("gpu", "single"),
            Precision::Single,
            Some(&bad_policy),
            false,
            false,
        )
        .is_err());
        assert!(accepted_fdm_execution_precision(
            &request("gpu", "double"),
            Precision::Double,
            Some(&single),
            false,
            false,
        )
        .is_err());
    }
}

#[cfg(test)]
mod closed_loop_run_parameter_tests {
    use super::validate_accepted_inspection_run_parameters;
    use fullmag_application::{ProjectId, ProjectSnapshot, RequestedExecution, RequestedResourceBudget,
        RunId, RunSpecification, StudyId, StudyReference};
    use serde_json::json;

    #[test]
    fn cuda_trace_passes_fem_worker_binding_but_never_inspection_binding() {
        let mut specification = startup();
        specification.parameters[crate::accepted_solver_profile::cuda_trace::PARAMETER] = json!({
            "schema_version": "accepted_cuda_trace.v1", "max_bytes": 67108864, "max_duration_ms": 60000
        });
        super::validate_accepted_worker_parameters(&specification.parameters, "step", true, true).unwrap();
        assert!(super::validate_accepted_worker_parameters(&specification.parameters, "step", false, false).is_err());
        for allow_profile in [false, true] {
            assert!(super::validate_inspection_run_parameters(&specification, "step", allow_profile).is_err());
        }
        specification.parameters[crate::accepted_solver_profile::cuda_trace::PARAMETER]["max_bytes"] = json!(0);
        assert!(super::validate_accepted_worker_parameters(&specification.parameters, "step", true, true).is_err());
    }

    fn startup() -> RunSpecification {
        let source = "a".repeat(64);
        let identity = fullmag_session::hex_sha256(b"api\0session\01\07\0request\0request");
        let project = fullmag_session::hex_sha256(b"api\0session");
        let mut specification = RunSpecification::new(
            ProjectSnapshot {
                project_id: ProjectId::parse(format!("project-live-{project}")).unwrap(),
                definition_revision: 7,
                definition_sha256: "b".repeat(64),
            },
            StudyReference {
                study_id: StudyId::parse(format!("live-study-{identity}")).unwrap(),
                plan_version: "study_plan.v4".into(),
                plan_sha256: "c".repeat(64),
            },
            "d".repeat(64),
            json!({"live_workspace": {
                "api_instance_id": "api", "session_id": "session", "session_epoch": 1,
                "scene_revision": 7, "command_id": "request", "request_idempotency_key": "request",
                "step_id": null, "startup_source_sha256": source,
                "command": {"kind": "startup_script", "request_id": "request", "source_sha256": source},
            }}),
            RequestedExecution { backend: "fem".into(), device: "cpu".into(),
                precision: "double".into(), mode: "strict".into(),
                minimum_resources: Some(RequestedResourceBudget {
                    cpu_millis: 1000, memory_bytes: 1024, gpu_memory_bytes: 0, storage_bytes: 1024,
                }),
            },
        );
        specification.run_id = RunId::parse(format!("run-live-{identity}")).unwrap();
        specification.validate().unwrap();
        specification
    }

    #[test]
    fn startup_control_metadata_is_not_an_unbound_physics_parameter() {
        let mut specification = startup();
        validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
        specification.parameters[fullmag_session::ACCEPTED_RUN_START_POLICY_KEY] = json!({
            "schema_version": "accepted_run_start_policy.v1", "mode": "manual",
        });
        // The existing durable start gate separately requires the exact Compute release.
        validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
        specification.parameters = json!({});
        validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
    }

    #[test]
    fn startup_and_solve_accept_versioned_input_identity_and_legacy_binding() {
        let mut solve = startup();
        solve.parameters["live_workspace"]["command"] = json!({
            "kind": "solve", "command_id": "request",
        });
        solve.parameters["live_workspace"]["startup_source_sha256"] = json!(null);
        solve.parameters["live_workspace"]["request_idempotency_key"] = json!(null);
        let solve_identity = fullmag_session::hex_sha256(b"api\0session\01\07\0request\0");
        solve.run_id = RunId::parse(format!("run-live-{solve_identity}")).unwrap();
        solve.study.study_id = StudyId::parse(format!("live-study-{solve_identity}")).unwrap();
        for mut specification in [startup(), solve] {
            validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
            specification.parameters["live_workspace"]["execution_input"] = json!({
                "schema_version": fullmag_authoring::SCENE_EXECUTION_INPUT_SCHEMA,
                "sha256": "f".repeat(64),
            });
            validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
            for mode in ["manual", "automatic"] {
                specification.parameters[fullmag_session::ACCEPTED_RUN_START_POLICY_KEY] = json!({
                    "schema_version": "accepted_run_start_policy.v1", "mode": mode,
                });
                validate_accepted_inspection_run_parameters(&specification, "inspect").unwrap();
            }
        }
    }

    #[test]
    fn solve_inspection_accepts_validated_http_receipt_and_rejects_unbound_metadata() {
        let mut solve = startup();
        solve.parameters["live_workspace"]["command"] = json!({
            "kind": "solve", "command_id": "request",
        });
        solve.parameters["live_workspace"]["startup_source_sha256"] = json!(null);
        let receipt = fullmag_session::LiveComputeRequestReceipt {
            key_sha256: "a".repeat(64),
            request_sha256: "b".repeat(64),
            command_id: "request".into(),
            request_id: Some("http-request".into()),
            command_kind: Some("solve".into()),
            client_intent_id: Some("client-intent".into()),
            requested_target: Some(json!({"kind": "study"})),
        };
        solve.parameters["live_workspace"]["request_receipt"] = serde_json::to_value(receipt).unwrap();
        validate_accepted_inspection_run_parameters(&solve, "inspect").unwrap();
        for allow_profile in [false, true] {
            super::validate_inspection_run_parameters(&solve, "inspect", allow_profile).unwrap();
        }
        for (key, value) in [
            ("key_sha256", json!("invalid")),
            ("request_sha256", json!("invalid")),
            ("command_id", json!("another-command")),
            ("command_kind", json!("unknown")),
            ("requested_target", json!({})),
            ("unexpected", json!(true)),
        ] {
            let mut invalid = solve.clone();
            invalid.parameters["live_workspace"]["request_receipt"][key] = value;
            assert!(validate_accepted_inspection_run_parameters(&invalid, "inspect").is_err(), "{key}");
        }
        let mut invalid = solve.clone();
        invalid.parameters["live_workspace"]["request_receipt"] = json!(null);
        assert!(validate_accepted_inspection_run_parameters(&invalid, "inspect").is_err());
        for key in ["unexpected", "initial_state_source"] {
            let mut invalid = solve.clone();
            invalid.parameters["live_workspace"][key] = json!({});
            assert!(validate_accepted_inspection_run_parameters(&invalid, "inspect").is_err(), "{key}");
        }
    }

    #[test]
    fn malformed_versioned_input_identity_and_start_policy_are_rejected() {
        for identity in [
            json!(null),
            json!({"schema_version": "unknown", "sha256": "f".repeat(64)}),
            json!({"schema_version": fullmag_authoring::SCENE_EXECUTION_INPUT_SCHEMA,
                "sha256": "not-a-digest"}),
            json!({"schema_version": fullmag_authoring::SCENE_EXECUTION_INPUT_SCHEMA,
                "sha256": "g".repeat(64)}),
            json!({"schema_version": fullmag_authoring::SCENE_EXECUTION_INPUT_SCHEMA,
                "sha256": "f".repeat(64), "extra": true}),
        ] {
            let mut specification = startup();
            specification.parameters["live_workspace"]["execution_input"] = identity;
            assert!(validate_accepted_inspection_run_parameters(&specification, "inspect").is_err());
        }
        for policy in [
            json!(null),
            json!({"schema_version": "unknown", "mode": "manual"}),
            json!({"schema_version": "accepted_run_start_policy.v1", "mode": "unknown"}),
            json!({"schema_version": "accepted_run_start_policy.v1", "mode": "manual", "extra": true}),
        ] {
            let mut specification = startup();
            specification.parameters[fullmag_session::ACCEPTED_RUN_START_POLICY_KEY] = policy;
            assert!(validate_accepted_inspection_run_parameters(&specification, "inspect").is_err());
        }
    }

    #[test]
    fn unknown_physics_foreign_live_context_and_source_substitution_are_rejected() {
        let original = startup();
        for (pointer, value) in [
            ("/parameters/temperature", json!(300)),
            ("/parameters/live_workspace/extra", json!(true)),
            ("/parameters/live_workspace/session_epoch", json!(2)),
            ("/parameters/live_workspace/scene_revision", json!(8)),
            ("/parameters/live_workspace/step_id", json!("foreign")),
            ("/parameters/live_workspace/startup_source_sha256", json!("e".repeat(64))),
        ] {
            let mut value_spec = serde_json::to_value(&original).unwrap();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            value_spec.pointer_mut(parent).unwrap().as_object_mut().unwrap().insert(key.into(), value);
            let changed: RunSpecification = serde_json::from_value(value_spec).unwrap();
            assert!(validate_accepted_inspection_run_parameters(&changed, "inspect").is_err(), "{pointer}");
        }
    }
}

#[cfg(test)]
mod accepted_fem_runtime_tests {
    use super::resolve_requested_fem_device;

    #[test]
    fn auto_resolves_from_authoritative_cpu_or_gpu_lease() {
        assert_eq!(
            resolve_requested_fem_device(
                "auto",
                fullmag_session::FmsResourceKind::Cpu,
                0
            )
            .unwrap(),
            "cpu"
        );
        assert_eq!(
            resolve_requested_fem_device(
                "auto",
                fullmag_session::FmsResourceKind::Gpu,
                8 * 1024 * 1024
            )
            .unwrap(),
            "gpu"
        );
    }

    #[test]
    fn explicit_device_mismatch_and_invalid_budget_fail_closed() {
        assert!(resolve_requested_fem_device(
            "gpu",
            fullmag_session::FmsResourceKind::Cpu,
            0
        )
        .is_err());
        assert!(resolve_requested_fem_device(
            "cpu",
            fullmag_session::FmsResourceKind::Gpu,
            8 * 1024 * 1024
        )
        .is_err());
        assert!(resolve_requested_fem_device(
            "auto",
            fullmag_session::FmsResourceKind::Cpu,
            1
        )
        .is_err());
        assert!(resolve_requested_fem_device(
            "auto",
            fullmag_session::FmsResourceKind::Gpu,
            0
        )
        .is_err());
    }

    #[test]
    fn gpu_lane_is_scoped_to_receipted_time_evolution_or_llg() {
        let source = include_str!("accepted_fem_study_worker.rs");
        assert!(source.contains("StudyIR::TimeEvolution { .. }"));
        assert!(source.contains("RelaxationAlgorithmIR::LlgOverdamped"));
        assert!(source.contains("does not have a native execution receipt"));
    }

    #[test]
    fn host_gpu_admission_keeps_claim_lease_and_environment_fences() {
        let source = include_str!("accepted_study_worker.rs");
        for needle in [
            "validate_active_fms_lease_matches_claim",
            "lease.heartbeat_sequence < claim.lease.heartbeat_sequence",
            "require_gpu_binding",
            "gpu_vram_bytes_by_uuid",
            "FULLMAG_FEM_GPU_INDEX",
        ] {
            assert!(source.contains(needle), "missing host GPU fence: {needle}");
        }
    }

    #[test]
    fn common_host_launch_gate_requires_binding_for_gpu_but_not_cpu() {
        assert!(super::requires_gpu_host_binding(
            fullmag_session::FmsResourceKind::Gpu,
            false
        ));
        assert!(!super::requires_gpu_host_binding(
            fullmag_session::FmsResourceKind::Cpu,
            false
        ));
        assert!(super::requires_gpu_host_binding(
            fullmag_session::FmsResourceKind::Cpu,
            true
        ));
    }

    #[test]
    fn restored_manual_worker_requires_exact_compute_release_before_claim_recovery() {
        let directory = tempfile::tempdir().unwrap();
        let store = fullmag_session::SessionStore::open(directory.path().join("store")).unwrap();
        let run_id = "run-manual-worker-recovery";
        let task_id = "task-recovered";
        let intent = fullmag_session::FmsRunIntent::new(
            run_id,
            "intent-manual-worker-recovery",
            serde_json::json!({
                "schema_version": "run_spec.v2",
                "run_id": run_id,
                "snapshot": {
                    "project_id": "project-manual-worker-recovery",
                    "definition_revision": 1,
                    "definition_sha256": "a".repeat(64)
                },
                "study": {
                    "study_id": "study-manual-worker-recovery",
                    "plan_version": "study_plan.v2",
                    "plan_sha256": "b".repeat(64)
                },
                "study_catalog_sha256": "c".repeat(64),
                "parameters": {
                    (fullmag_session::ACCEPTED_RUN_START_POLICY_KEY): {
                        "schema_version": "accepted_run_start_policy.v1",
                        "mode": "manual"
                    }
                },
                "seeds": {},
                "dependencies": [],
                "immutable_assets": [],
                "requested_execution": {
                    "backend": "fdm",
                    "device": "cpu",
                    "precision": "double",
                    "mode": "strict",
                    "minimum_resources": {
                        "cpu_millis": 100,
                        "memory_bytes": 1,
                        "gpu_memory_bytes": 0,
                        "storage_bytes": 1
                    }
                }
            }),
        );
        store.commit_run_intent(&intent).unwrap();
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: vec![fullmag_session::FmsTaskCatalogEntry {
                    task_id: task_id.into(),
                    input_fingerprint: "d".repeat(64),
                    lifecycle: fullmag_session::FmsTaskLifecycle::Preparing,
                    readiness: fullmag_session::FmsTaskReadiness::Ready,
                    observation: None,
                    attempt_id: Some("attempt-recovered".into()),
                    ownership_epoch: Some(1),
                    resolved_input_fingerprint: None,
                    artifact_ids: Vec::new(),
                    resource_id: Some("resource-cpu".into()),
                    coordinator_watermark: None,
                    coordinator_genesis: None,
                }],
            })
            .unwrap();

        let error = match super::run_pending_accepted_start(&store, run_id, task_id) {
            Ok(_) => panic!("manual worker recovery must not execute without a release"),
            Err(error) => error,
        };
        assert!(
            format!("{error:#}").contains("explicit Compute release"),
            "missing exact release must fail before claim recovery: {error:#}"
        );
    }
}

#[cfg(test)]
mod accepted_worker_claim_retry_tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    use std::thread;
    use std::time::Duration;

    fn unclaimed_task(task_id: &str) -> fullmag_session::FmsTaskCatalogEntry {
        fullmag_session::FmsTaskCatalogEntry {
            task_id: task_id.into(),
            input_fingerprint: "a".repeat(64),
            lifecycle: fullmag_session::FmsTaskLifecycle::Queued,
            readiness: fullmag_session::FmsTaskReadiness::Ready,
            observation: None,
            attempt_id: None,
            ownership_epoch: Some(1),
            resolved_input_fingerprint: None,
            artifact_ids: Vec::new(),
            resource_id: None,
            coordinator_watermark: None,
            coordinator_genesis: None,
        }
    }

    fn cancellation_store() -> (tempfile::TempDir, SessionStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let run_id = "run-worker-claim-cancel";
        let task_id = "task-worker-claim-cancel";
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: vec![unclaimed_task(task_id)],
            })
            .unwrap();
        store
            .request_task_cancellation_intent(
                run_id,
                task_id,
                "cancel-worker-claim",
                1,
                "operator requested cancellation",
            )
            .unwrap();
        (directory, store)
    }

    #[test]
    fn typed_native_writer_conflict_retries_after_release() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let holder_store = SessionStore::open(store.root().to_path_buf()).unwrap();
        let (acquired_sender, acquired_receiver) = sync_channel(1);
        let (release_sender, release_receiver) = sync_channel(1);
        let holder = thread::spawn(move || {
            let transaction = holder_store.write_transaction().unwrap();
            acquired_sender.send(()).unwrap();
            release_receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            drop(transaction);
        });
        acquired_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let mut busy_count = 0_u32;
        let mut release_sender = Some(release_sender);
        let result = retry_worker_claim_store_busy(
            &store,
            "run-worker-claim-retry",
            "task-worker-claim-retry",
            || match store.write_transaction() {
                Ok(transaction) => {
                    drop(transaction);
                    Ok(())
                }
                Err(error) => {
                    busy_count = busy_count.saturating_add(1);
                    if busy_count == 1 {
                        release_sender.take().unwrap().send(()).unwrap();
                    }
                    Err(error)
                }
            },
        );
        if let Some(sender) = release_sender.take() {
            sender.send(()).unwrap();
        }
        holder.join().unwrap();

        assert!(result.is_ok(), "typed writer conflict should retry: {result:#?}");
        assert!(
            busy_count > 0,
            "the fixture must observe a native typed StoreWriterBusy conflict"
        );
    }

    #[test]
    fn textual_busy_and_nonbusy_errors_are_not_retried() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        for message in [
            "session store writer is busy: fake textual error",
            "claim validation failed permanently",
        ] {
            let mut attempts = 0_u32;
            let error = retry_worker_claim_store_busy(
                &store,
                "run-worker-claim-error",
                "task-worker-claim-error",
                || {
                    attempts = attempts.saturating_add(1);
                    Err::<(), _>(anyhow::anyhow!(message))
                },
            )
            .unwrap_err();
            assert_eq!(attempts, 1, "error must fail closed without replay: {message}");
            assert!(format!("{error:#}").contains(message));
        }
    }

    #[test]
    fn durable_cancellation_stops_a_typed_busy_retry() {
        let (_directory, store) = cancellation_store();
        let mut attempts = 0_u32;
        let error = retry_worker_claim_store_busy(
            &store,
            "run-worker-claim-cancel",
            "task-worker-claim-cancel",
            || {
                attempts = attempts.saturating_add(1);
                Err::<(), _>(anyhow::Error::new(fullmag_session::StoreWriterBusy))
            },
        )
        .unwrap_err();

        assert_eq!(attempts, 1, "durable cancellation must stop before retry");
        assert!(format!("{error:#}").contains("cancelled by durable task cancellation"));
    }

    fn gpu_validation_store() -> (tempfile::TempDir, SessionStore) {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        store
            .commit_run_catalog(&fullmag_session::FmsRunCatalog {
                schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: "run-worker-gpu-launch-retry".into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                tasks: vec![unclaimed_task("task-worker-gpu-launch-retry")],
            })
            .unwrap();
        (directory, store)
    }

    #[test]
    fn woodpile_worker_rechecks_only_matching_expired_samples_before_launch() {
        use fullmag_session::host_resource_ledger::{ComputeNodeSampleExpired, ComputeNodeSampleNotCurrent};

        let (_directory, store) = gpu_validation_store();
        let expired = || anyhow::Error::new(ComputeNodeSampleNotCurrent)
            .context(ComputeNodeSampleExpired)
            .context("compute node sample expired");
        let probe = |first: anyhow::Error, limit: Duration| {
            let mut first = Some(first);
            let mut delays = Vec::new();
            let result = retry_worker_launch_validation(
                &store,
                "run-worker-gpu-launch-retry",
                "task-worker-gpu-launch-retry",
                || first.take().map_or(Ok(7_u32), Err),
                limit,
                |delay| delays.push(delay),
            );
            (result, delays)
        };
        let (result, delays) = probe(expired(), Duration::from_secs(5));
        assert_eq!(result.unwrap(), 7);
        assert_eq!(delays.len(), 1);
        assert!(!delays[0].is_zero());
        for error in [
            anyhow::Error::new(ComputeNodeSampleNotCurrent),
            anyhow::anyhow!("compute node sample expired"),
            anyhow::anyhow!("worker process has no matching durable host launch permit"),
        ] {
            let (result, delays) = probe(error, Duration::from_secs(5));
            assert!(result.is_err() && delays.is_empty());
        }
        let (result, delays) = probe(expired(), Duration::ZERO);
        assert!(delays.is_empty());
        let error = result.unwrap_err();
        assert!(!error.is::<ComputeNodeSampleExpired>());
        assert!(error.to_string().contains("expired_sample_observations=1"));
    }

    #[test]
    fn launch_validation_checks_cancellation_before_accessing_the_ledger() {
        let (_directory, store) = cancellation_store();
        let result: Result<()> = retry_worker_launch_validation(
            &store,
            "run-worker-claim-cancel",
            "task-worker-claim-cancel",
            || panic!("cancelled task must not be admitted"),
            Duration::from_secs(5),
            |_| panic!("cancelled task must not wait"),
        );
        assert!(result.unwrap_err().to_string().contains("cancelled by durable task cancellation"));
    }

    #[test]
    fn gpu_launch_validation_retries_a_real_writer_conflict_with_bounded_jitter() {
        let (_directory, store) = gpu_validation_store();
        let holder_store = SessionStore::open(store.root().to_path_buf()).unwrap();
        let (acquired_sender, acquired_receiver) = sync_channel(1);
        let (release_sender, release_receiver) = sync_channel(1);
        let (released_sender, released_receiver) = sync_channel(1);
        let holder = thread::spawn(move || {
            let transaction = holder_store.write_transaction().unwrap();
            acquired_sender.send(()).unwrap();
            release_receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            drop(transaction);
            released_sender.send(()).unwrap();
        });
        acquired_receiver
            .recv_timeout(Duration::from_secs(1))
            .unwrap();

        let mut release_sender = Some(release_sender);
        let mut observed_delays = Vec::new();
        let result = retry_worker_launch_validation(
            &store,
            "run-worker-gpu-launch-retry",
            "task-worker-gpu-launch-retry",
            || {
                let transaction = store.write_transaction()?;
                drop(transaction);
                Ok(())
            },
            ACCEPTED_WORKER_GPU_INVENTORY_RETRY_LIMIT,
            |delay| {
                observed_delays.push(delay);
                if let Some(sender) = release_sender.take() {
                    sender.send(()).unwrap();
                    released_receiver
                        .recv_timeout(Duration::from_secs(1))
                        .unwrap();
                }
            },
        );
        if let Some(sender) = release_sender.take() {
            sender.send(()).unwrap();
            released_receiver
                .recv_timeout(Duration::from_secs(1))
                .unwrap();
        }
        holder.join().unwrap();

        assert!(result.is_ok(), "writer conflict must retry: {result:#?}");
        assert!(
            !observed_delays.is_empty(),
            "fixture must observe and retry a typed native writer conflict"
        );
        assert!(observed_delays.iter().all(|delay| {
            *delay >= ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MIN_DELAY
                && *delay <= ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MAX_DELAY
        }));
    }

    #[test]
    fn gpu_launch_writer_retry_delay_is_bounded_and_phase_varied() {
        let first = accepted_launch_writer_retry_delay(0);
        assert_eq!(
            first,
            accepted_launch_writer_retry_delay(0),
            "the process/thread/attempt tuple gives a reproducible delay"
        );
        let delays = (0..128)
            .map(accepted_launch_writer_retry_delay)
            .collect::<std::collections::BTreeSet<_>>();
        assert!(
            delays.len() > 20,
            "retry cadence should not stay phase-locked: {delays:?}"
        );
        assert!(delays.iter().all(|delay| {
            *delay >= ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MIN_DELAY
                && *delay <= ACCEPTED_WORKER_LAUNCH_WRITER_RETRY_MAX_DELAY
        }));
    }

    #[test]
    fn gpu_launch_writer_timeout_is_terminal_for_outer_store_retries() {
        let (_directory, store) = gpu_validation_store();
        let outer_attempts = std::cell::Cell::new(0_u32);
        let validation_attempts = std::cell::Cell::new(0_u32);
        let result: anyhow::Result<()> = fullmag_runtime_control::retry_worker_store_transient(|| {
            outer_attempts.set(outer_attempts.get().saturating_add(1));
            retry_worker_launch_validation(
                &store,
                "run-worker-gpu-launch-retry",
                "task-worker-gpu-launch-retry",
                || {
                    validation_attempts.set(validation_attempts.get().saturating_add(1));
                    Err(anyhow::Error::new(fullmag_session::StoreWriterBusy))
                },
                Duration::ZERO,
                |_| {},
            )
        });

        assert!(result.is_err());
        let error = result.unwrap_err();
        assert!(
            !is_store_writer_busy(&error),
            "the timeout must not preserve StoreWriterBusy as an error source"
        );
        let message = format!("{error:#}");
        assert!(message.contains("store_writer_busy_observations=1"));
        assert!(message.contains("transient_gpu_inventory_observations=0"));
        assert_eq!(validation_attempts.get(), 1);
        assert_eq!(
            outer_attempts.get(),
            1,
            "outer writer retry must not replay output reservation"
        );
    }
}


#[cfg(test)]
mod native_failure_protocol_tests {
    use fullmag_application::{
        CoordinatorPhase, ResourceBudget, ResourceKind, ResourceLease, RunId,
        TaskLifecycle, TaskRecord, WorkerCoordinator, WorkerEvent, WorkerEventEnvelope,
        WORKER_PROTOCOL_SCHEMA,
    };

    fn running() -> WorkerCoordinator {
        let mut task = TaskRecord::new(RunId::parse("run-native-failure-contract").unwrap(), "a".repeat(64)).unwrap();
        task.queue().unwrap();
        let claim = task.claim(ResourceLease::new("cpu-native-failure", ResourceKind::Cpu,
            ResourceBudget { cpu_millis: 1000, memory_bytes: 1024, gpu_memory_bytes: 0, storage_bytes: 1024 },
        ).unwrap()).unwrap();
        task.begin_running(&claim).unwrap();
        WorkerCoordinator::new(task, claim).unwrap()
    }

    fn event(coordinator: &WorkerCoordinator, sequence: u64, event: WorkerEvent) -> WorkerEventEnvelope {
        WorkerEventEnvelope {
            schema_version: WORKER_PROTOCOL_SCHEMA.into(),
            message_id: format!("native-failure-event-{sequence}"), sequence,
            claim: coordinator.claim().identity(), event,
        }
    }

    #[test]
    fn completing_drains_pending_heartbeat_before_terminal_failure() {
        let mut coordinator = running();
        let heartbeat = coordinator.heartbeat().unwrap();
        let sequence = coordinator.claim().lease.heartbeat_sequence;
        let completing = event(&coordinator, 1, WorkerEvent::Completing);
        coordinator.accept_event(completing.clone()).unwrap();
        assert_eq!(coordinator.phase(), CoordinatorPhase::Running);
        let ack = event(&coordinator, 2, WorkerEvent::HeartbeatAck { lease_heartbeat_sequence: sequence });
        coordinator.accept_event(ack.clone()).unwrap();
        let failed = event(&coordinator, 3, WorkerEvent::Failed { retryable: false, reason: "returned native error".into() });
        coordinator.accept_event(failed.clone()).unwrap();
        assert_eq!(coordinator.task().lifecycle, TaskLifecycle::Failed);
        let restored = WorkerCoordinator::restore(coordinator.checkpoint(), &[heartbeat], &[completing, ack, failed]).unwrap();
        assert_eq!(restored.phase(), CoordinatorPhase::Terminal);
        let late = event(&coordinator, 4, WorkerEvent::HeartbeatAck { lease_heartbeat_sequence: sequence });
        assert!(coordinator.accept_event(late).is_err());
    }

    #[test]
    fn stop_winning_either_failure_fence_remains_cancellation() {
        for completing_first in [false, true] {
            let mut coordinator = running();
            let mut next = 1;
            if completing_first {
                coordinator.accept_event(event(&coordinator, next, WorkerEvent::Completing)).unwrap();
                next += 1;
            }
            coordinator.stop("operator stop").unwrap();
            assert_eq!(coordinator.phase(), CoordinatorPhase::Stopping);
            coordinator.accept_event(event(&coordinator, next, WorkerEvent::Stopped)).unwrap();
            assert_eq!(coordinator.task().lifecycle, TaskLifecycle::Cancelled);
            assert!(coordinator.accept_event(event(&coordinator, next + 1,
                WorkerEvent::Failed { retryable: false, reason: "late native failure".into() })).is_err());
        }
    }
}

#[cfg(test)]
mod completion_receipt_tests {
    use super::*;

    #[test]
    fn fdm_gpu_charge_receipt_reopens_without_magnetic_steps() {
        use fullmag_application::{ResourceBudget, ResourceKind, ResourceLease, RunId, TaskRecord};
        use serde_json::json;

        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let mut task = TaskRecord::new(RunId::parse("run-charge").unwrap(), "a".repeat(64)).unwrap();
        task.queue().unwrap();
        let budget = ResourceBudget {
            cpu_millis: 1000, memory_bytes: 1 << 20, gpu_memory_bytes: 1 << 20, storage_bytes: 1 << 20,
        };
        let claim = task.claim(ResourceLease::new("gpu-charge", ResourceKind::Gpu, budget).unwrap()).unwrap();
        let identity = WorkerExecutionReceiptIdentity {
            schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(), claim,
            start_message_id: "start".into(), start_sequence: 1,
            case_id: "default".into(), plan_fingerprint: "c".repeat(64),
        };
        let attempt = directory.path().join("attempt");
        fs::create_dir(&attempt).unwrap();
        write_immutable_attempt_receipt(&attempt, WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt { identity: identity.clone() }).unwrap();
        let layout = json!({
            "backend": "fdm", "origin_m": [0.0, 0.0, 0.0], "grid_cells": [2, 1, 1],
            "cell_size": [1.0e-8, 1.0e-8, 1.0e-8], "total_cell_count": 2,
            "grid_fingerprint": "a".repeat(64),
        });
        let result = RunResult {
            status: RunStatus::Completed, steps: vec![], completion: None,
            final_magnetization: vec![[1.0, 0.0, 0.0]; 2],
        };
        let state = json!({
            "observable": "m", "unit": "1", "step": 0, "time": 0.0, "solver_dt": 0.0,
            "layout": layout,
            "provenance": {
                "execution_engine": "cuda_fdm_charge_only", "lossy_fallback_used": false,
                "executed_physics_module_ids": ["charge"],
                "charge_transport": {
                    "schema_version": "fullmag.fdm.gpu_charge_execution.v1", "module_id": "charge",
                    "requested_backend": "fdm", "requested_execution_mode": "strict",
                    "requested_precision": "double", "resolved_precision": "double",
                    "requested_device": "gpu", "resolved_device": "gpu", "fallbacks_triggered": [],
                    "resolved_engine": "cuda_fdm_charge_only", "accepted_sequence": 1,
                    "snapshot_content_digest": "1".repeat(64),
                },
            },
            "state_identity": {
                "schema_version": fullmag_application::MAGNETIZATION_STATE_IDENTITY_SCHEMA,
                "backend": "fdm", "sample_count": 2,
                "layout_sha256": fullmag_application::study_state_layout_sha256(&layout).unwrap(),
            },
            "values": result.final_magnetization,
        });
        for name in [RUNNER_INITIAL_STATE_FILE, RUNNER_FINAL_STATE_FILE] {
            fs::write(attempt.join(name), serde_json::to_vec(&state).unwrap()).unwrap();
        }
        let ports = [
            StudyOutputPort { port_id: "initial_state".into(), data_kind: StudyPortDataKind::InitialState },
            StudyOutputPort { port_id: "final_state".into(), data_kind: StudyPortDataKind::State },
        ];
        let collect = |module_id: &str| collect_runner_study_outputs_with_lifecycle(
            &ports, "default", &result, &attempt, 1 << 20, None,
            Some(&mut fdm_gpu_charge::SnapshotCheck::new(module_id)),
        );
        assert!(collect("foreign").is_err());
        let outputs = collect("charge").unwrap();
        let contract = WorkerOutputContract::FdmGpuCharge("charge");
        persist_completed_worker_execution_with_contract(
            &store, &attempt, &identity, &ports, result.status, result.steps.len(), &outputs,
            None, None, None, None, None, contract,
        ).unwrap();
        let recover = |contract| recover_completed_worker_execution_with_contract(
            &store, &attempt, &identity, &ports, 1 << 20, None, None, contract,
        );
        assert!(recover(WorkerOutputContract::Legacy).is_err());
        assert!(recover(WorkerOutputContract::FdmGpuCharge("other")).is_err());
        let recovered = recover(contract).unwrap();
        assert_eq!(recovered.completed_step_count, 0);
        assert!(recovered.terminal_stats.is_none());
        assert!(recovered.accepted_state_ref.is_none());
        assert_eq!(recovered.outputs, outputs);
        let mut other_plan = identity.clone();
        other_plan.plan_fingerprint = "d".repeat(64);
        assert!(recover_completed_worker_execution_with_contract(
            &store, &attempt, &other_plan, &ports, 1 << 20, None, None, contract,
        ).is_err());
        // Use valid CAS objects to check the semantic fence, including a foreign
        // or missing module and an otherwise valid second snapshot.
        let recover_changed_final = |changed: &serde_json::Value| {
            let bytes = serde_json::to_vec(changed).unwrap();
            let mut wire = read_completed_worker_receipt(&attempt, &identity).unwrap();
            let WorkerExecutionCompletedReceiptWire::V4(receipt) = &mut wire else {
                panic!("expected a V4 worker receipt");
            };
            let output = receipt.outputs.iter_mut().find(|port| port.port_id == "final_state").unwrap();
            output.object_ref = store.cas().put(&bytes).unwrap();
            output.byte_count = bytes.len() as u64;
            recover_completed_worker_execution_from_receipt(
                &store, &attempt, &identity, &ports, 1 << 20, None, None, contract, wire,
            )
        };
        for (pointer, invalid) in [
            ("/charge_transport/resolved_device", json!("cpu")),
            ("/charge_transport/fallbacks_triggered", json!(["gpu_to_cpu"])),
            ("/charge_transport/accepted_sequence", json!(0)),
            ("/charge_transport/snapshot_content_digest", json!(null)),
            ("/charge_transport/module_id", json!("foreign")),
            ("/executed_physics_module_ids", json!(["foreign"])),
        ] {
            let mut corrupted = state.clone();
            *corrupted["provenance"].pointer_mut(pointer).unwrap() = invalid;
            assert!(recover_changed_final(&corrupted).is_err(), "{pointer}");
        }
        for (object, key) in [("/provenance", "executed_physics_module_ids"),
            ("/provenance/charge_transport", "module_id")] {
            let mut missing = state.clone();
            missing.pointer_mut(object).unwrap().as_object_mut().unwrap().remove(key).unwrap();
            assert!(recover_changed_final(&missing).is_err(), "{key}");
        }
        for (field, value) in [("snapshot_content_digest", json!("2".repeat(64))),
            ("accepted_sequence", json!(2))] {
            let mut other_snapshot = state.clone();
            other_snapshot["provenance"]["charge_transport"][field] = value;
            let err = recover_changed_final(&other_snapshot).err().unwrap();
            assert!(err.to_string().contains("different CUDA snapshots"));
        }
        // The committed CUDA identity alone cannot authenticate a changed M payload.
        let mut changed_m = state.clone();
        changed_m["values"][0] = json!([0.0, 1.0, 0.0]);
        let error = recover_changed_final(&changed_m).err().unwrap();
        assert!(error.to_string().contains("magnetization"), "{error:#}");
        let mut changed_time = state.clone();
        changed_time["time"] = json!(1.0);
        assert!(recover_changed_final(&changed_time).is_err());
        let explicit = StudyOutputPort { port_id: "total_energy".into(), data_kind: StudyPortDataKind::Scalar };
        assert!(expected_output_binding_for_contract(&explicit, contract).is_err());
        assert!(collect_runner_study_outputs(&[explicit], "default", &result, &attempt, 1 << 20).is_err());
    }

    #[test]
    fn v4_completion_survives_recovery_and_legacy_receipts_remain_unknown() {
        use fullmag_application::{ResourceBudget, ResourceKind, ResourceLease, RunId, TaskRecord};
        use crate::accepted_field_materialization_worker::completion_tests::fixture;
        for (reason, converged) in [(fullmag_ir::StageStopReason::Torque, true),
            (fullmag_ir::StageStopReason::Energy, true), (fullmag_ir::StageStopReason::MaxSteps, false)] {
            let directory = tempfile::tempdir().unwrap();
            let store = SessionStore::open(directory.path().join("store")).unwrap();
            let mut task = TaskRecord::new(RunId::parse("run-completion").unwrap(), "a".repeat(64)).unwrap();
            task.queue().unwrap();
            let claim = task.claim(ResourceLease::new("cpu-completion", ResourceKind::Cpu,
                ResourceBudget { cpu_millis: 1000, memory_bytes: 1024 * 1024,
                    gpu_memory_bytes: 0, storage_bytes: 1024 * 1024 }).unwrap()).unwrap();
            let identity = WorkerExecutionReceiptIdentity {
                schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(), claim,
                start_message_id: "start".into(), start_sequence: 1,
                case_id: "case".into(), plan_fingerprint: "c".repeat(64),
            };
            let (record, _) = fixture(reason, converged);
            for legacy in [false, true] {
                let attempt = directory.path().join(if legacy { "legacy" } else { "v4" });
                std::fs::create_dir(&attempt).unwrap();
                write_immutable_attempt_receipt(&attempt, WORKER_EXECUTION_STARTED_RECEIPT,
                    &WorkerExecutionStartedReceipt { identity: identity.clone() }).unwrap();
                if legacy {
                    write_immutable_attempt_receipt(&attempt, WORKER_EXECUTION_COMPLETED_RECEIPT,
                        &WorkerExecutionCompletedReceipt {
                            schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(), identity: identity.clone(),
                            status: RunStatus::Completed, completed_step_count: 7, outputs: vec![],
                            accepted_state_ref: Some(record.source.clone()), observation_source: None,
                        }).unwrap();
                } else {
                    persist_completed_worker_execution(&store, &attempt, &identity, &[],
                        RunStatus::Completed, 7, &[], Some(&record.source), None, None,
                        Some(&record.completion)).unwrap();
                }
                let recovered = recover_completed_worker_execution(&store, &attempt, &identity, &[],
                    1024 * 1024, Some(&record.source), None).unwrap();
                assert!(recovered.recovered_from_receipt);
                assert_eq!(recovered.completion, (!legacy).then(|| record.completion.clone()));
                if !legacy {
                    // The prepublication fence must distinguish every original
                    // completion field, including absence, after durable recovery.
                    assert_ne!(recovered.completion, None);
                    for change in 0..7 {
                        let mut different = record.completion.clone();
                        match change {
                            0 => different.status = "failed".into(),
                            1 => different.converged = !different.converged,
                            2 => different.reason = None,
                            3 => different.metric = None,
                            4 => different.metric_name = None,
                            5 => different.metric_value = None,
                            _ => different.threshold = None,
                        }
                        assert_ne!(recovered.completion, Some(different));
                    }
                }
                let mut foreign = identity.clone();
                foreign.start_message_id = "another-start".into();
                assert!(recover_completed_worker_execution(&store, &attempt, &foreign, &[],
                    1024 * 1024, Some(&record.source), None).is_err());
            }
        }
    }
}


#[cfg(test)]
mod publication_receipt_tests {
    use super::*;
    use std::sync::mpsc::sync_channel;
    use std::thread;

    fn fixture() -> (tempfile::TempDir, SessionStore, PathBuf, WorkerExecutionReceiptIdentity,
                      AcceptedStateRef, fullmag_ir::StageCompletionIR) {
        use fullmag_application::{ResourceBudget, ResourceKind, ResourceLease, RunId, TaskRecord};
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let mut task = TaskRecord::new(RunId::parse("run-completion").unwrap(), "a".repeat(64)).unwrap();
        task.queue().unwrap();
        let claim = task.claim(ResourceLease::new("cpu-completed-read", ResourceKind::Cpu,
            ResourceBudget { cpu_millis: 1000, memory_bytes: 1024*1024,
                gpu_memory_bytes: 0, storage_bytes: 1024*1024 }).unwrap()).unwrap();
        let identity = WorkerExecutionReceiptIdentity {
            schema_version: WORKER_EXECUTION_RECEIPT_SCHEMA.into(), claim,
            start_message_id: "start".into(), start_sequence: 1,
            case_id: "case".into(), plan_fingerprint: "c".repeat(64),
        };
        let (record, _) = crate::accepted_field_materialization_worker::completion_tests::fixture(
            fullmag_ir::StageStopReason::MaxSteps, false);
        let attempt = directory.path().join("attempt");
        std::fs::create_dir(&attempt).unwrap();
        write_immutable_attempt_receipt(&attempt, WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt { identity: identity.clone() }).unwrap();
        persist_completed_worker_execution(&store, &attempt, &identity, &[],
            RunStatus::Completed, 7, &[], Some(&record.source), None, None,
            Some(&record.completion)).unwrap();
        (directory, store, attempt, identity, record.source, record.completion)
    }

    #[test]
    fn completed_receipt_read_preserves_existing_shared_transaction() {
        let (_directory, store, attempt, identity, source, completion) = fixture();
        let reader_store = SessionStore::open_existing(store.root().to_path_buf()).unwrap();
        let holder_store = SessionStore::open_existing(store.root().to_path_buf()).unwrap();
        let transaction = holder_store.read_transaction().unwrap();
        let (finished, result) = sync_channel(1);
        let reader = thread::spawn(move || {
            finished.send(recover_completed_worker_execution(&reader_store, &attempt,
                &identity, &[], 1024*1024, Some(&source), None)).unwrap();
        });
        let while_shared = result.recv_timeout(Duration::from_secs(2));
        drop(transaction);
        let recovered = match while_shared {
            Ok(outcome) => {
                reader.join().unwrap();
                outcome.unwrap()
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let _ = result.recv_timeout(Duration::from_secs(5));
                reader.join().unwrap();
                panic!("completed read attempted to upgrade its caller's shared store lock");
            }
            Err(error) => {
                reader.join().unwrap();
                panic!("completed reader disconnected: {error}");
            }
        };
        assert!(recovered.recovered_from_receipt);
        assert_eq!(recovered.completion, Some(completion));
    }

    #[test]
    fn completed_receipt_waits_for_busy_store_before_publication() {
        let (_directory, store, attempt, identity, source, completion) = fixture();
        let reader_store = SessionStore::open_existing(store.root().to_path_buf()).unwrap();
        let holder_store = SessionStore::open_existing(store.root().to_path_buf()).unwrap();
        let started_before = std::fs::read(attempt.join(WORKER_EXECUTION_STARTED_RECEIPT)).unwrap();
        let completed_before = std::fs::read(attempt.join(WORKER_EXECUTION_COMPLETED_RECEIPT)).unwrap();
        let transaction = holder_store.write_transaction().unwrap();
        let (entered, started) = sync_channel(1);
        let (finished, result) = sync_channel(1);
        let reader_attempt = attempt.clone();
        let reader = thread::spawn(move || {
            entered.send(()).unwrap();
            let outcome = read_completed_worker_receipt_for_publication(
                &reader_store, &reader_attempt, &identity,
            ).and_then(|wire| recover_completed_worker_execution_from_receipt(
                &reader_store, &reader_attempt, &identity, &[], 1024*1024,
                Some(&source), None, WorkerOutputContract::Legacy, wire,
            ));
            finished.send(outcome).unwrap();
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let while_busy = result.recv_timeout(Duration::from_millis(100));
        drop(transaction);
        // Always release the real writer and join before evaluating assertions.
        let recovered = match while_busy {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) =>
                result.recv_timeout(Duration::from_secs(5)).unwrap(),
            Ok(outcome) => {
                reader.join().unwrap();
                panic!("completed read did not wait for the actual store writer: {}",
                    outcome.err().map(|error| format!("{error:#}")).unwrap_or_default());
            }
            Err(error) => panic!("completed reader disconnected: {error}"),
        }.unwrap();
        reader.join().unwrap();
        assert!(recovered.recovered_from_receipt);
        assert!(recovered.outputs.is_empty());
        assert_eq!(recovered.completion, Some(completion));
        assert!(recovered.accepted_state_ref.is_some());
        assert_eq!(std::fs::read(attempt.join(WORKER_EXECUTION_STARTED_RECEIPT)).unwrap(), started_before);
        assert_eq!(std::fs::read(attempt.join(WORKER_EXECUTION_COMPLETED_RECEIPT)).unwrap(), completed_before);
    }

    #[test]
    fn completed_receipt_missing_never_dispatches_again() {
        let (_directory, store, attempt, identity, source, _) = fixture();
        let missing = attempt.join("absent-attempt");
        let error = recover_completed_worker_execution(&store, &missing, &identity,
            &[], 1024*1024, Some(&source), None).err().unwrap();
        assert!(format!("{error:#}").contains("refusing to rerun"));
        assert!(!missing.exists(), "a completed read must never reserve or start another attempt");
        let completed = attempt.join(WORKER_EXECUTION_COMPLETED_RECEIPT);
        let saved = attempt.join("saved-completed.json");
        std::fs::rename(&completed, &saved).unwrap();
        let started_before = std::fs::read(attempt.join(WORKER_EXECUTION_STARTED_RECEIPT)).unwrap();
        let error = recover_completed_worker_execution(&store, &attempt, &identity,
            &[], 1024*1024, Some(&source), None).err().unwrap();
        assert!(format!("{error:#}").contains("refusing to rerun"));
        assert!(!completed.exists());
        assert_eq!(std::fs::read(attempt.join(WORKER_EXECUTION_STARTED_RECEIPT)).unwrap(), started_before);
        assert!(saved.exists());
    }

    #[test]
    fn completed_receipt_identity_mismatch_is_not_retried() {
        let (_directory, store, attempt, mut identity, source, _) = fixture();
        identity.start_message_id = "foreign-start".into();
        let mut calls = 0;
        let error = retry_store_writer_busy(|| {
            calls += 1;
            recover_completed_worker_execution(&store, &attempt, &identity,
                &[], 1024*1024, Some(&source), None)
        }).err().unwrap();
        assert_eq!(calls, 1);
        assert!(format!("{error:#}").contains("another command or claim"));
    }
}
