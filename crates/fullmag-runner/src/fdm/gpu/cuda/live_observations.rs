//! Bounded native CUDA FDM live-observation handoff.
//!
//! The solver thread owns the native context and starts one full-grid native
//! snapshot per requested quantity at an accepted-step boundary. A single
//! bounded worker waits for those handles and materializes the Rust preview
//! fields. The worker never advances the solver, refreshes observables, or
//! mutates native physics state.

use fullmag_ir::FdmPlanIR;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::capabilities::GPU_M1_LIVE_PREVIEW_FIELDS;
use crate::dispatch::FdmEngine;
use crate::fdm::gpu::cuda::native::{NativeFdmBackend, NativeFdmPreviewSnapshot};
use crate::fdm::gpu::cuda::spin_transport::{GpuM1TransportSession, NativeGpuM1TransportAbi};
use crate::fdm::gpu::cuda::transport_publication::accepted_transport_field_snapshots;
use crate::quantities::{
    active_fdm_preview_quantities, field_materialization_quantity_ids, normalized_quantity_name,
    quantity_spec, QuantityId, QuantityShape,
};
use crate::types::{
    FieldSnapshot, LiveFieldMaterializationState, LiveFieldMaterializationStatus, LivePreviewField,
    LivePreviewRequest, RunError, StepStats,
};
use crate::DisplaySelectionState;

/// Keep native full-grid observations infrequent enough that a display request
/// cannot turn into a second solver loop. A changed demand bypasses this
/// interval once the previous bounded job has completed.
pub(crate) const LIVE_OBSERVATION_MIN_INTERVAL: Duration = Duration::from_millis(150);

/// Conservative host-side bound for one in-flight observation job. The native
/// snapshot allocation is device-owned, so the estimate accounts for the
/// copied f64 payload, the materialized field, and one conversion transient.
pub(crate) const LIVE_OBSERVATION_MAX_BYTES: u64 = 256 * 1024 * 1024;

const TERMINAL_HARVEST_BUDGET: Duration = Duration::from_millis(500);
const GPU_M1_NO_ACCEPTED_SAMPLE_MESSAGE: &str =
    "accepted GPU M1 preview is unavailable: no accepted spin sample is available";

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FdmLiveObservationTimings {
    pub(crate) harvest_query_wall_time_ns: u64,
    pub(crate) result_promotion_wall_time_ns: u64,
    pub(crate) can_accept_wall_time_ns: u64,
    pub(crate) vector_snapshot_schedule_wall_time_ns: u64,
    pub(crate) energy_snapshot_schedule_wall_time_ns: u64,
    pub(crate) queue_coalescing_wall_time_ns: u64,
    pub(crate) submit_wall_time_ns: u64,
    pub(crate) submit_stage_wall_time_ns: u64,
    pub(crate) submit_descriptor_wall_time_ns: u64,
    pub(crate) submit_channel_alloc_wall_time_ns: u64,
    pub(crate) submit_try_send_wall_time_ns: u64,
    pub(crate) submit_bookkeeping_wall_time_ns: u64,
    pub(crate) submit_thread_cpu_time_ns: u64,
}

impl FdmLiveObservationTimings {
    pub(crate) fn record_into(self, stats: &mut StepStats) {
        stats.preview_harvest_query_wall_time_ns = self.harvest_query_wall_time_ns;
        stats.preview_result_promotion_wall_time_ns = self.result_promotion_wall_time_ns;
        stats.preview_can_accept_wall_time_ns = self.can_accept_wall_time_ns;
        stats.preview_vector_snapshot_schedule_wall_time_ns =
            self.vector_snapshot_schedule_wall_time_ns;
        stats.preview_energy_snapshot_schedule_wall_time_ns =
            self.energy_snapshot_schedule_wall_time_ns;
        stats.preview_queue_coalescing_wall_time_ns = self.queue_coalescing_wall_time_ns;
        stats.preview_submit_wall_time_ns = self.submit_wall_time_ns;
        stats.preview_submit_stage_wall_time_ns = self.submit_stage_wall_time_ns;
        stats.preview_submit_descriptor_wall_time_ns = self.submit_descriptor_wall_time_ns;
        stats.preview_submit_channel_alloc_wall_time_ns = self.submit_channel_alloc_wall_time_ns;
        stats.preview_submit_try_send_wall_time_ns = self.submit_try_send_wall_time_ns;
        stats.preview_submit_bookkeeping_wall_time_ns = self.submit_bookkeeping_wall_time_ns;
        stats.preview_submit_thread_cpu_time_ns = self.submit_thread_cpu_time_ns;
    }
}

#[derive(Debug, Default)]
pub(crate) struct FdmLiveObservationPublication {
    pub(crate) preview_field: Option<LivePreviewField>,
    pub(crate) cached_preview_fields: Option<Vec<LivePreviewField>>,
    pub(crate) materialization_states: Vec<LiveFieldMaterializationStatus>,
    pub(crate) superseded_count: u64,
    pub(crate) wall_time_ns: u64,
    pub(crate) timings: FdmLiveObservationTimings,
}

impl FdmLiveObservationPublication {
    pub(crate) fn apply_to_stats(&mut self, stats: &mut StepStats) {
        stats.preview_wall_time_ns = self.wall_time_ns;
        stats.preview_superseded_count = self.superseded_count;
        stats.field_materialization_states = std::mem::take(&mut self.materialization_states);
        self.timings.record_into(stats);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObservationDemand {
    revision: u64,
    quantities: Vec<String>,
    active_quantity: Option<String>,
}

impl ObservationDemand {
    fn matches_request(&self, identity: &ObservationJobIdentity) -> bool {
        // A display revision identifies presentation/configuration state, not
        // the physical observation demand. Palette/HSL changes must not
        // supersede an otherwise identical full-grid capture.
        self.quantities == identity.quantities
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ObservationJobIdentity {
    request_revision: u64,
    source_step: u64,
    source_time_bits: u64,
    quantities: Vec<String>,
}

struct ObservationSnapshot {
    quantity: String,
    snapshot: ObservationFieldSnapshot,
}

enum ObservationFieldSnapshot {
    Native(NativeFdmPreviewSnapshot),
    /// Accepted GPU M1 output detached from the transport session before the
    /// worker starts. The source stamp remains the accepted solver sample.
    Materialized {
        field: FieldSnapshot,
        request: LivePreviewRequest,
        grid: [u32; 3],
    },
    /// `H_ant` or `H_drive`, resolved on the host from the plan's bases.
    Resolved {
        basis: Arc<FdmPlanIR>,
        request: LivePreviewRequest,
        grid: [u32; 3],
        time: f64,
    },
}

impl ObservationFieldSnapshot {
    fn into_live_preview_field(self, mask: Option<&[bool]>) -> Result<LivePreviewField, RunError> {
        match self {
            Self::Native(snapshot) => snapshot.into_live_preview_field(mask),
            Self::Materialized {
                field,
                request,
                grid,
            } => transport_preview_from_snapshot(field, &request, grid),
            Self::Resolved { basis, request, grid, time } => {
                let count = grid.into_iter().try_fold(1usize, |n, extent| {
                    n.checked_mul(extent as usize)
                }).ok_or_else(|| RunError { message: "antenna observation grid overflow".into() })?;
                let values = super::artifacts::copy_resolved_host_field(
                    &basis, &request.quantity, count, time,
                )?;
                Ok(crate::preview::build_grid_preview_field(&request, &values, grid, mask))
            }
        }
    }
}

struct ObservationJob {
    identity: ObservationJobIdentity,
    original_grid: [u32; 3],
    snapshots: Vec<ObservationSnapshot>,
    active_mask: Option<Vec<bool>>,
}

struct ObservationMaterializationError {
    quantity: String,
    message: String,
}

struct ObservationWorkerResult {
    identity: ObservationJobIdentity,
    fields: Vec<LivePreviewField>,
    errors: Vec<ObservationMaterializationError>,
}

#[derive(Debug, Clone, Copy)]
struct SourceStamp {
    revision: u64,
    step: u64,
    time: f64,
}

fn elapsed_ns(started: Instant) -> u64 {
    started.elapsed().as_nanos().min(u64::MAX as u128) as u64
}

fn unix_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn full_grid_request(
    display_state: &DisplaySelectionState,
    quantity: &str,
    original_grid: [u32; 3],
) -> LivePreviewRequest {
    let mut request = display_state.preview_request();
    request.quantity = quantity.to_string();
    request.component = "3D".to_string();
    request.layer = 0;
    request.all_layers = true;
    request.every_n = 1;
    request.x_chosen_size = original_grid[0];
    request.y_chosen_size = original_grid[1];
    request.auto_scale_enabled = false;
    // `max_points = 0` means no preview fitting. The resulting payload must
    // be full-grid or it is rejected by the worker instead of being relabeled.
    request.max_points = 0;
    request
}

fn transport_preview_from_snapshot(
    field: FieldSnapshot,
    request: &LivePreviewRequest,
    grid: [u32; 3],
) -> Result<LivePreviewField, RunError> {
    let quantity = normalized_quantity_name(&request.quantity)?;
    let expected_components = quantity_spec(quantity).map(|spec| spec.n_comp);
    if !GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity)
        || field.name != quantity
        || field.location != "cell"
        || expected_components != Some(field.component_count)
        || field.component_count == 0
        || field.revision == 0
    {
        return Err(RunError {
            message: format!("accepted GPU M1 preview '{quantity}' has an incompatible field identity"),
        });
    }
    // The catalogue declares the canonical 1, 3 or 9 components. The existing
    // transport publication preserves their order when projecting faces to cells.
    let preview_plan = crate::preview::plan_grid_preview(request, grid);
    let mut preview = crate::preview::build_grid_preview_field_from_flat_plan(
        request,
        &preview_plan,
        field.values,
        quantity,
        None,
    );
    validate_full_grid_field(&preview, grid)?;
    preview.source_step = field.step;
    preview.source_time_seconds = Some(field.time);
    preview.source_revision = field.revision;
    Ok(preview)
}

fn capture_gpu_m1_observation_fields(
    transport: Option<&GpuM1TransportSession<NativeGpuM1TransportAbi>>,
    module_id: Option<&str>,
    quantities: &[String],
    grid: [u32; 3],
    source_step: u64,
    source_time: f64,
    solver_dt: f64,
) -> Result<Vec<FieldSnapshot>, RunError> {
    let Some((transport, sequence)) = transport
        .and_then(|transport| transport.accepted_sequence().ok().map(|sequence| (transport, sequence)))
    else {
        return Err(RunError {
            message: GPU_M1_NO_ACCEPTED_SAMPLE_MESSAGE.into(),
        });
    };
    let module_id = module_id.ok_or_else(|| RunError {
        message: "GPU M1 preview has no resolved transport module".into(),
    })?;
    let artifacts = transport
        .readback_accepted_artifacts_for(quantities)
        .map_err(|error| RunError {
            message: format!("reading accepted GPU M1 preview fields failed: {error}"),
        })?;
    accepted_transport_field_snapshots(
        grid,
        artifacts,
        quantities,
        source_step,
        source_time,
        solver_dt,
        sequence,
        &format!("transport_module:{module_id}:full_solve_domain"),
    )
}

fn budgeted_m1_live_quantities(demand: Vec<String>, grid: [u32; 3]) -> Vec<String> {
    let mut bytes: u64 = 0;
    let mut quantities = Vec::new();
    for quantity in demand {
        if !GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity.as_str())
            || quantities.contains(&quantity)
        {
            continue;
        }
        let required = estimated_peak_bytes(std::slice::from_ref(&quantity), grid, 0);
        if bytes.saturating_add(required) <= LIVE_OBSERVATION_MAX_BYTES {
            bytes += required;
            quantities.push(quantity);
        }
    }
    quantities
}

/// Called on the accepted worker's heavy live-capture cadence. Couple the
/// transport values to the same original solver sample as its magnetization.
pub(super) fn capture_demanded_gpu_m1_previews(
    plan: &FdmPlanIR,
    transport: &GpuM1TransportSession<NativeGpuM1TransportAbi>,
    stats: &StepStats,
    config_revision: u64,
) -> Result<Vec<LivePreviewField>, RunError> {
    let Some(demand) = crate::live_quantity_demand() else {
        return Ok(Vec::new());
    };
    let grid = plan.grid.cells;
    // The display's active quantities precede other clients' recent reads.
    let quantities = budgeted_m1_live_quantities(demand, grid);
    if quantities.is_empty() {
        return Ok(Vec::new());
    }
    let mut fields = capture_gpu_m1_observation_fields(
        Some(transport),
        plan.spin_transport_plans
            .first()
            .map(|module| module.module_id.as_str()),
        &quantities,
        grid,
        stats.step,
        super::canonical_fdm_publication_time(plan, stats.time),
        stats.dt,
    )?;
    fields.sort_by_key(|field| quantities.iter().position(|name| name == &field.name));
    let display = DisplaySelectionState {
        revision: config_revision,
        ..Default::default()
    };
    let materialized_at = unix_time_ms();
    fields
        .into_iter()
        .map(|field| {
            let request = full_grid_request(&display, &field.name, grid);
            let mut preview = transport_preview_from_snapshot(field, &request, grid)?;
            preview.source_revision = config_revision;
            preview.materialized_at_unix_ms = materialized_at;
            Ok(preview)
        })
        .collect()
}

fn quantity_payload_bytes(quantity: &str, cell_count: usize) -> u64 {
    let component_count = quantity_spec(quantity)
        .map(|spec| spec.n_comp as usize)
        .unwrap_or(3);
    let values = cell_count
        .checked_mul(component_count)
        .and_then(|count| count.checked_mul(std::mem::size_of::<f64>()))
        .unwrap_or(usize::MAX);
    (values.min(u64::MAX as usize)) as u64
}

fn estimated_peak_bytes(
    quantities: &[String],
    original_grid: [u32; 3],
    active_mask_len: usize,
) -> u64 {
    let cell_count = (original_grid[0] as usize)
        .saturating_mul(original_grid[1] as usize)
        .saturating_mul(original_grid[2] as usize);
    quantities
        .iter()
        .fold(active_mask_len as u64, |total, quantity| {
            // Derived torque retains two captured inputs plus decoded vectors and
            // output/conversion buffers; budget them before starting the batch.
            let copies = if quantity == "torque" { 10 } else { 3 };
            total
                .saturating_add(quantity_payload_bytes(quantity, cell_count).saturating_mul(copies))
        })
}

fn stamp_captured_field(
    field: &mut LivePreviewField,
    identity: &ObservationJobIdentity,
    materialization_wall_time_ns: u64,
) {
    field.config_revision = identity.request_revision;
    field.source_step = identity.source_step;
    // This Some(0.0) is intentional: an explicitly captured step-0 source
    // must not be treated as an old producer with an unknown source time.
    field.source_time_seconds = Some(f64::from_bits(identity.source_time_bits));
    field.source_revision = identity.request_revision;
    field.materialized_at_unix_ms = unix_time_ms();
    field.materialization_wall_time_ns = materialization_wall_time_ns;
}

fn source_stamp_is_newer(stamp: SourceStamp, previous: SourceStamp) -> bool {
    // Accepted step/time identify the physical state. The display revision is
    // only a deterministic tie-breaker when two captures describe that same
    // accepted state.
    stamp.step > previous.step
        || (stamp.step == previous.step
            && (stamp.time.total_cmp(&previous.time) == std::cmp::Ordering::Greater
                || (stamp.time.total_cmp(&previous.time) == std::cmp::Ordering::Equal
                    && stamp.revision >= previous.revision)))
}

fn validate_full_grid_field(
    field: &LivePreviewField,
    original_grid: [u32; 3],
) -> Result<(), RunError> {
    if field.original_grid != original_grid || field.preview_grid != original_grid {
        return Err(RunError {
            message: format!(
                "native CUDA live observation '{}' returned grid {:?} for required full grid {:?}",
                field.quantity, field.preview_grid, original_grid
            ),
        });
    }
    if field.auto_downscaled {
        return Err(RunError {
            message: format!(
                "native CUDA live observation '{}' was auto-downscaled; reduced payloads are not published as full grid",
                field.quantity
            ),
        });
    }
    let expected_cells = (original_grid[0] as usize)
        .saturating_mul(original_grid[1] as usize)
        .saturating_mul(original_grid[2] as usize);
    let expected_components = quantity_spec(&field.quantity)
        .map(|spec| spec.n_comp as usize)
        .unwrap_or(3);
    let expected_values = expected_cells.saturating_mul(expected_components);
    if field.vector_field_values.len() != expected_values {
        return Err(RunError {
            message: format!(
                "native CUDA live observation '{}' returned {} values, expected {}",
                field.quantity,
                field.vector_field_values.len(),
                expected_values
            ),
        });
    }
    Ok(())
}

fn materialize_observation_job(job: ObservationJob) -> ObservationWorkerResult {
    let mut fields = Vec::new();
    let mut errors = Vec::new();
    for pending in job.snapshots {
        let materialization_started = Instant::now();
        match pending
            .snapshot
            .into_live_preview_field(job.active_mask.as_deref())
        {
            Ok(mut field) => {
                let materialization_wall_time_ns = elapsed_ns(materialization_started);
                if let Err(error) = validate_full_grid_field(&field, job.original_grid) {
                    errors.push(ObservationMaterializationError {
                        quantity: pending.quantity,
                        message: error.message,
                    });
                    continue;
                }
                stamp_captured_field(&mut field, &job.identity, materialization_wall_time_ns);
                fields.push(field);
            }
            Err(error) => errors.push(ObservationMaterializationError {
                quantity: pending.quantity,
                message: error.message,
            }),
        }
    }
    ObservationWorkerResult {
        identity: job.identity,
        fields,
        errors,
    }
}

fn observation_worker(
    job_rx: Receiver<ObservationJob>,
    result_tx: SyncSender<ObservationWorkerResult>,
) {
    while let Ok(job) = job_rx.recv() {
        let result = materialize_observation_job(job);
        if result_tx.send(result).is_err() {
            break;
        }
    }
}

fn requested_observation_demand(
    display_state: &DisplaySelectionState,
    supported: &BTreeSet<String>,
) -> (ObservationDemand, Vec<(String, String)>) {
    let mut requested = display_state.observation_quantities.clone();
    // Keep the active selection in the union while older callers are still
    // producing only `selection.quantity`.
    requested.push(display_state.selection.quantity.clone());
    // A solver-owned Frozen Spins mask is a spatial runtime diagnostic, not a
    // presentation choice. Keep it in the native observation demand whenever
    // the active plan exposes the quantity so script-authored interactive runs
    // publish the mask even when the user is viewing magnetization.
    if supported.contains(QuantityId::FrozenSpins.as_str()) {
        requested.push(QuantityId::FrozenSpins.as_str().to_string());
    }

    let mut quantities = Vec::new();
    let mut errors = BTreeMap::<String, String>::new();
    let mut active_quantity = None;
    for raw in requested {
        let canonical = match normalized_quantity_name(&raw) {
            Ok(name) => name,
            Err(error) => {
                errors.entry(raw.clone()).or_insert(error.message);
                continue;
            }
        };
        if quantity_spec(canonical).is_some_and(|spec| spec.shape == QuantityShape::GlobalScalar) {
            continue;
        }
        if !supported.contains(canonical) {
            errors.entry(canonical.to_string()).or_insert_with(|| {
                "quantity is unavailable for the active native CUDA FDM observation adapter"
                    .to_string()
            });
            continue;
        }
        if display_state.selection.quantity == raw {
            active_quantity = Some(canonical.to_string());
        }
        if !quantities.iter().any(|quantity| quantity == canonical) {
            quantities.push(canonical.to_string());
        }
    }
    (
        ObservationDemand {
            revision: display_state.revision,
            quantities,
            active_quantity,
        },
        errors.into_iter().collect(),
    )
}

pub(crate) struct FdmLiveObservationScheduler {
    resolved_basis: Arc<FdmPlanIR>,
    original_grid: [u32; 3],
    active_mask: Option<Vec<bool>>,
    supported: BTreeSet<String>,
    gpu_m1_module_id: Option<String>,
    job_tx: Option<SyncSender<ObservationJob>>,
    result_rx: Receiver<ObservationWorkerResult>,
    worker: Option<JoinHandle<()>>,
    in_flight: Option<ObservationJobIdentity>,
    in_flight_was_superseded: bool,
    current_demand: Option<ObservationDemand>,
    current_demand_errors: Vec<(String, String)>,
    statuses: BTreeMap<String, LiveFieldMaterializationStatus>,
    ready: BTreeMap<String, LivePreviewField>,
    last_source: BTreeMap<String, SourceStamp>,
    last_submit: Option<Instant>,
    force_schedule: bool,
    superseded_count: u64,
    worker_error: Option<String>,
    terminal: bool,
}

impl FdmLiveObservationScheduler {
    pub(crate) fn new(plan: &FdmPlanIR, original_grid: [u32; 3]) -> Self {
        Self::new_with_transport_support(plan, original_grid, false)
    }

    /// Construct the live runner scheduler when an accepted GPU M1 transport
    /// session is available. The session is still required at observation time;
    /// this only makes the explicit transport fields valid demand candidates.
    pub(crate) fn new_with_gpu_m1_transport(plan: &FdmPlanIR, original_grid: [u32; 3]) -> Self {
        Self::new_with_transport_support(plan, original_grid, true)
    }

    fn new_with_transport_support(
        plan: &FdmPlanIR,
        original_grid: [u32; 3],
        gpu_m1_transport_available: bool,
    ) -> Self {
        let mut supported = field_materialization_quantity_ids()
            .into_iter()
            .filter(|quantity| {
                active_fdm_preview_quantities(FdmEngine::CudaFdm, plan, &[*quantity])
                    .into_iter()
                    .any(|candidate| candidate == *quantity)
            })
            .map(str::to_string)
            .collect::<BTreeSet<_>>();
        let gpu_m1_module_id = gpu_m1_transport_available
            .then(|| {
                plan.spin_transport_plans
                    .first()
                    .map(|module| module.module_id.clone())
            })
            .flatten();
        if gpu_m1_module_id.is_some() {
            supported.extend(
                GPU_M1_LIVE_PREVIEW_FIELDS
                    .iter()
                    .map(|quantity| (*quantity).to_string()),
            );
        }
        let active_mask = plan.active_mask.clone();
        let (job_tx, job_rx) = mpsc::sync_channel(1);
        let (result_tx, result_rx) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("fullmag-fdm-cuda-live-observations".to_string())
            .spawn(move || observation_worker(job_rx, result_tx));
        let (worker, worker_error) = match worker {
            Ok(worker) => (Some(worker), None),
            Err(error) => (
                None,
                Some(format!(
                    "starting native CUDA live observation worker failed: {error}"
                )),
            ),
        };
        Self {
            resolved_basis: Arc::new(FdmPlanIR {
                antenna_zeeman_masks: plan.antenna_zeeman_masks.clone(),
                solved_antenna_drive_bases: plan.solved_antenna_drive_bases.clone(),
                regional_field_drive_bases: plan.regional_field_drive_bases.clone(),
                mask_field_term_bases: plan.mask_field_term_bases.clone(),
                time_stage: plan.time_stage.clone(),
                relaxation: plan.relaxation.clone(),
                ..FdmPlanIR::default()
            }),
            original_grid,
            active_mask,
            supported,
            gpu_m1_module_id,
            job_tx: worker.as_ref().map(|_| job_tx),
            result_rx,
            worker,
            in_flight: None,
            in_flight_was_superseded: false,
            current_demand: None,
            current_demand_errors: Vec::new(),
            statuses: BTreeMap::new(),
            ready: BTreeMap::new(),
            last_source: BTreeMap::new(),
            last_submit: None,
            force_schedule: false,
            superseded_count: 0,
            worker_error,
            terminal: false,
        }
    }

    pub(crate) fn observe(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        capture_step: u64,
        capture_time: f64,
        _solver_dt: f64,
    ) -> FdmLiveObservationPublication {
        self.observe_with_gpu_m1_transport(
            backend,
            display_state,
            capture_step,
            capture_time,
            _solver_dt,
            None,
        )
    }

    pub(crate) fn observe_with_gpu_m1_transport(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        capture_step: u64,
        capture_time: f64,
        solver_dt: f64,
        gpu_transport: Option<&GpuM1TransportSession<NativeGpuM1TransportAbi>>,
    ) -> FdmLiveObservationPublication {
        let started = Instant::now();
        if self.terminal {
            return FdmLiveObservationPublication::default();
        }
        let mut timings = FdmLiveObservationTimings::default();
        self.service(
            backend,
            display_state,
            capture_step,
            capture_time,
            solver_dt,
            gpu_transport,
            &mut timings,
        );
        self.take_publication(started, timings)
    }

    /// Finish while the native backend is still alive. Completed results are
    /// harvested after the bounded wait as well as after worker join, so a
    /// short run does not silently drop its only outstanding observation.
    pub(crate) fn finish(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        capture_step: u64,
        capture_time: f64,
        _solver_dt: f64,
    ) -> FdmLiveObservationPublication {
        self.finish_with_gpu_m1_transport(
            backend,
            display_state,
            capture_step,
            capture_time,
            _solver_dt,
            None,
        )
    }

    pub(crate) fn finish_with_gpu_m1_transport(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        capture_step: u64,
        capture_time: f64,
        solver_dt: f64,
        gpu_transport: Option<&GpuM1TransportSession<NativeGpuM1TransportAbi>>,
    ) -> FdmLiveObservationPublication {
        let started = Instant::now();
        if self.terminal {
            return FdmLiveObservationPublication::default();
        }
        let mut timings = FdmLiveObservationTimings::default();
        let (terminal_demand, _) = requested_observation_demand(display_state, &self.supported);
        let terminal_m1_quantities = terminal_demand
            .quantities
            .into_iter()
            .filter(|quantity| GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity.as_str()))
            .collect::<Vec<_>>();
        let terminal_publication_time =
            super::canonical_fdm_publication_time(&self.resolved_basis, capture_time);
        let has_accepted_m1_sample =
            gpu_transport.is_some_and(|transport| transport.accepted_sequence().is_ok());
        if has_accepted_m1_sample
            && !terminal_m1_quantities.is_empty()
            && !self.has_exact_source_stamp(
                &terminal_m1_quantities,
                capture_step,
                terminal_publication_time,
            )
        {
            self.force_schedule = true;
        }
        let last_submit_before_terminal_service = self.last_submit;
        self.service(
            backend,
            display_state,
            capture_step,
            capture_time,
            solver_dt,
            gpu_transport,
            &mut timings,
        );
        let terminal_capture_was_submitted =
            self.last_submit != last_submit_before_terminal_service;

        let deadline = Instant::now() + TERMINAL_HARVEST_BUDGET;
        self.wait_for_terminal_observation(deadline, &mut timings);
        if has_accepted_m1_sample
            && !terminal_m1_quantities.is_empty()
            && !self.has_exact_source_stamp(
                &terminal_m1_quantities,
                capture_step,
                terminal_publication_time,
            )
            && !terminal_capture_was_submitted
            && self.in_flight.is_none()
            && self.worker_error.is_none()
        {
            // An older in-flight observation can defer the terminal capture.
            // Retry once after it drains, still under the terminal wait budget.
            self.force_schedule = true;
            self.service(
                backend,
                display_state,
                capture_step,
                capture_time,
                solver_dt,
                gpu_transport,
                &mut timings,
            );
            self.wait_for_terminal_observation(deadline, &mut timings);
        }

        self.job_tx.take();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                self.worker_error = Some(
                    "native CUDA live observation worker panicked during terminal harvest"
                        .to_string(),
                );
            }
        }
        self.harvest(&mut timings);
        if self.in_flight.is_some() {
            self.mark_in_flight_error(
                "native CUDA live observation did not complete before backend teardown",
            );
        }
        self.terminal = true;
        self.take_publication(started, timings)
    }

    fn wait_for_terminal_observation(
        &mut self,
        deadline: Instant,
        timings: &mut FdmLiveObservationTimings,
    ) {
        while self.in_flight.is_some() {
            self.harvest(timings);
            if self.in_flight.is_none() {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match self
                .result_rx
                .recv_timeout(remaining.min(Duration::from_millis(20)))
            {
                Ok(result) => self.promote_result(result, timings),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.worker_error = Some(
                        "native CUDA live observation worker disconnected during terminal harvest"
                            .to_string(),
                    );
                    break;
                }
            }
        }
    }

    fn has_exact_source_stamp(&self, quantities: &[String], step: u64, time: f64) -> bool {
        !quantities.is_empty()
            && quantities.iter().all(|quantity| {
                self.last_source.get(quantity).is_some_and(|source| {
                    source.step == step && source.time.to_bits() == time.to_bits()
                })
            })
    }

    fn service(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        capture_step: u64,
        capture_time: f64,
        solver_dt: f64,
        gpu_transport: Option<&GpuM1TransportSession<NativeGpuM1TransportAbi>>,
        timings: &mut FdmLiveObservationTimings,
    ) {
        let harvest_started = Instant::now();
        self.harvest(timings);
        timings.harvest_query_wall_time_ns = elapsed_ns(harvest_started);

        let coalescing_started = Instant::now();
        // Display revisions are monotonic request/configuration identities.
        // Reuse the normalized demand while the revision is unchanged; when
        // only presentation changed, re-read no quantity data and keep the
        // physical capture state below.
        let (demand, requested_errors) = match self.current_demand.as_ref() {
            Some(current) if current.revision == display_state.revision => {
                (current.clone(), self.current_demand_errors.clone())
            }
            _ => requested_observation_demand(display_state, &self.supported),
        };
        let quantity_set_changed = self
            .current_demand
            .as_ref()
            .is_none_or(|current| current.quantities != demand.quantities);
        if quantity_set_changed {
            self.current_demand = Some(demand.clone());
            self.current_demand_errors = requested_errors.clone();
            self.force_schedule = demand
                .quantities
                .iter()
                .any(|quantity| !self.ready.contains_key(quantity));
            self.ready.retain(|quantity, _field| {
                demand
                    .quantities
                    .iter()
                    .any(|requested| requested == quantity)
            });
            self.statuses.clear();
            for (quantity, message) in &requested_errors {
                self.statuses.insert(
                    quantity.clone(),
                    LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: capture_step,
                        request_revision: demand.revision,
                        state: LiveFieldMaterializationState::Error,
                        error: Some(message.clone()),
                    },
                );
            }
            for quantity in &demand.quantities {
                let status = self
                    .ready
                    .get(quantity)
                    .map(|field| LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: field.source_step,
                        request_revision: demand.revision,
                        state: LiveFieldMaterializationState::Complete,
                        error: None,
                    });
                self.statuses.insert(
                    quantity.clone(),
                    status
                        .unwrap_or_else(|| pending_status(quantity, capture_step, demand.revision)),
                );
            }
        } else {
            // The quantity set is unchanged. Carry a new display revision for
            // status/configuration consumers, but preserve every physical
            // source stamp and every in-flight/ready science payload.
            self.current_demand = Some(demand.clone());
            self.current_demand_errors = requested_errors.clone();
            for (quantity, message) in &requested_errors {
                self.statuses.insert(
                    quantity.clone(),
                    LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: capture_step,
                        request_revision: demand.revision,
                        state: LiveFieldMaterializationState::Error,
                        error: Some(message.clone()),
                    },
                );
            }
            for quantity in &demand.quantities {
                if let Some(field) = self.ready.get(quantity) {
                    self.statuses.insert(
                        quantity.clone(),
                        LiveFieldMaterializationStatus {
                            quantity: quantity.clone(),
                            source_step: field.source_step,
                            request_revision: demand.revision,
                            state: LiveFieldMaterializationState::Complete,
                            error: None,
                        },
                    );
                } else if let Some(status) = self.statuses.get_mut(quantity) {
                    status.request_revision = demand.revision;
                } else {
                    self.statuses.insert(
                        quantity.clone(),
                        pending_status(quantity, capture_step, demand.revision),
                    );
                }
            }
        }
        timings.queue_coalescing_wall_time_ns = elapsed_ns(coalescing_started);

        if let Some(in_flight) = self.in_flight.as_ref() {
            if !demand.matches_request(in_flight) && !self.in_flight_was_superseded {
                self.in_flight_was_superseded = true;
                self.superseded_count = self.superseded_count.saturating_add(1);
                self.force_schedule = true;
                for status in self.statuses.values_mut() {
                    if status.state == LiveFieldMaterializationState::Pending {
                        status.state = LiveFieldMaterializationState::Superseded;
                        status.error = Some(
                            "observation demand was superseded by a newer visible request"
                                .to_string(),
                        );
                    }
                }
                // New-demand statuses are restored below, so only old
                // in-flight ownership is reported as Superseded.
                for quantity in &demand.quantities {
                    if !self.ready.contains_key(quantity) {
                        self.statuses.insert(
                            quantity.clone(),
                            pending_status(quantity, capture_step, demand.revision),
                        );
                    }
                }
            }
        }

        let accepted_m1_sample_arrived = demand.quantities.iter().any(|quantity| {
            GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity.as_str())
                && self.statuses.get(quantity).is_some_and(|status| {
                    status.state == LiveFieldMaterializationState::Error
                        && status.source_step < capture_step
                        && status
                            .error
                            .as_deref()
                            .is_some_and(|error| error == GPU_M1_NO_ACCEPTED_SAMPLE_MESSAGE)
                })
        });
        if accepted_m1_sample_arrived {
            self.force_schedule = true;
        }

        let can_accept_started = Instant::now();
        let can_accept = self.in_flight.is_none() && self.worker_error.is_none();
        timings.can_accept_wall_time_ns = elapsed_ns(can_accept_started);
        let due_by_rate = self
            .last_submit
            .is_none_or(|submitted| submitted.elapsed() >= LIVE_OBSERVATION_MIN_INTERVAL);
        if can_accept && !demand.quantities.is_empty() && (self.force_schedule || due_by_rate) {
            self.schedule(
                backend,
                display_state,
                &demand,
                capture_step,
                capture_time,
                solver_dt,
                gpu_transport,
                timings,
            );
        } else if self.worker_error.is_some() {
            let message = self
                .worker_error
                .clone()
                .unwrap_or_else(|| "native CUDA live observation worker unavailable".to_string());
            for quantity in &demand.quantities {
                self.statuses.insert(
                    quantity.clone(),
                    LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: capture_step,
                        request_revision: demand.revision,
                        state: LiveFieldMaterializationState::Error,
                        error: Some(message.clone()),
                    },
                );
            }
        }
    }

    fn schedule(
        &mut self,
        backend: &NativeFdmBackend,
        display_state: &DisplaySelectionState,
        demand: &ObservationDemand,
        capture_step: u64,
        capture_time: f64,
        solver_dt: f64,
        gpu_transport: Option<&GpuM1TransportSession<NativeGpuM1TransportAbi>>,
        timings: &mut FdmLiveObservationTimings,
    ) {
        let schedule_started = Instant::now();
        let descriptor_started = Instant::now();
        let identity = ObservationJobIdentity {
            request_revision: demand.revision,
            source_step: capture_step,
            source_time_bits: super::canonical_fdm_publication_time(
                &self.resolved_basis,
                capture_time,
            )
            .to_bits(),
            quantities: demand.quantities.clone(),
        };
        timings.submit_descriptor_wall_time_ns = elapsed_ns(descriptor_started);
        let active_mask_len = self.active_mask.as_ref().map_or(0, Vec::len);
        if estimated_peak_bytes(&demand.quantities, self.original_grid, active_mask_len)
            > LIVE_OBSERVATION_MAX_BYTES
        {
            let message = format!(
                "native CUDA live observation exceeds the {} MiB full-grid memory budget",
                LIVE_OBSERVATION_MAX_BYTES / (1024 * 1024)
            );
            for quantity in &demand.quantities {
                self.statuses.insert(
                    quantity.clone(),
                    LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: capture_step,
                        request_revision: demand.revision,
                        state: LiveFieldMaterializationState::Error,
                        error: Some(message.clone()),
                    },
                );
            }
            self.last_submit = Some(Instant::now());
            self.force_schedule = false;
            timings.submit_wall_time_ns = elapsed_ns(schedule_started);
            return;
        }

        let mut snapshots = Vec::with_capacity(demand.quantities.len());
        let mut schedule_vector_ns: u64 = 0;
        let mut schedule_energy_ns: u64 = 0;
        let m1_quantities = demand
            .quantities
            .iter()
            .filter(|quantity| GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if !m1_quantities.is_empty() {
            let started = Instant::now();
            let publication_time =
                super::canonical_fdm_publication_time(&self.resolved_basis, capture_time);
            let materialized = capture_gpu_m1_observation_fields(
                gpu_transport,
                self.gpu_m1_module_id.as_deref(),
                &m1_quantities,
                self.original_grid,
                capture_step,
                publication_time,
                solver_dt,
            );
            match materialized {
                Ok(fields) => {
                    for field in fields {
                        if field.step != capture_step
                            || field.time.to_bits() != publication_time.to_bits()
                            || !m1_quantities.iter().any(|name| name == &field.name)
                        {
                            self.statuses.insert(
                                field.name.clone(),
                                LiveFieldMaterializationStatus {
                                    quantity: field.name.clone(),
                                    source_step: capture_step,
                                    request_revision: demand.revision,
                                    state: LiveFieldMaterializationState::Error,
                                    error: Some(
                                        "accepted GPU M1 preview identity does not match the requested solver sample".into(),
                                    ),
                                },
                            );
                            continue;
                        }
                        let request =
                            full_grid_request(display_state, &field.name, self.original_grid);
                        snapshots.push(ObservationSnapshot {
                            quantity: field.name.clone(),
                            snapshot: ObservationFieldSnapshot::Materialized {
                                field,
                                request,
                                grid: self.original_grid,
                            },
                        });
                    }
                }
                Err(error) => {
                    for quantity in &m1_quantities {
                        self.statuses.insert(
                            quantity.clone(),
                            LiveFieldMaterializationStatus {
                                quantity: quantity.clone(),
                                source_step: capture_step,
                                request_revision: demand.revision,
                                state: LiveFieldMaterializationState::Error,
                                error: Some(error.message.clone()),
                            },
                        );
                    }
                }
            }
            let elapsed = elapsed_ns(started);
            for quantity in &m1_quantities {
                if quantity_spec(quantity)
                    .is_some_and(|spec| spec.shape == QuantityShape::SpatialScalar)
                {
                    schedule_energy_ns = schedule_energy_ns.saturating_add(elapsed);
                } else {
                    schedule_vector_ns = schedule_vector_ns.saturating_add(elapsed);
                }
            }
        }
        for quantity in &demand.quantities {
            if GPU_M1_LIVE_PREVIEW_FIELDS.contains(&quantity.as_str()) {
                continue;
            }
            let request = full_grid_request(display_state, quantity, self.original_grid);
            let started = Instant::now();
            let snapshot = if super::artifacts::is_host_resolved_field_quantity(quantity) {
                Ok(ObservationFieldSnapshot::Resolved {
                    basis: Arc::clone(&self.resolved_basis),
                    request,
                    grid: self.original_grid,
                    time: capture_time,
                })
            } else {
                backend
                    .begin_live_preview_snapshot(&request, self.original_grid)
                    .map(ObservationFieldSnapshot::Native)
            };
            match snapshot {
                Ok(snapshot) => snapshots.push(ObservationSnapshot {
                    quantity: quantity.clone(),
                    snapshot,
                }),
                Err(error) => {
                    self.statuses.insert(
                        quantity.clone(),
                        LiveFieldMaterializationStatus {
                            quantity: quantity.clone(),
                            source_step: capture_step,
                            request_revision: demand.revision,
                            state: LiveFieldMaterializationState::Error,
                            error: Some(error.message),
                        },
                    );
                }
            }
            let elapsed = elapsed_ns(started);
            if quantity_spec(quantity)
                .is_some_and(|spec| spec.shape == QuantityShape::SpatialScalar)
            {
                schedule_energy_ns = schedule_energy_ns.saturating_add(elapsed);
            } else {
                schedule_vector_ns = schedule_vector_ns.saturating_add(elapsed);
            }
        }
        timings.vector_snapshot_schedule_wall_time_ns = schedule_vector_ns;
        timings.energy_snapshot_schedule_wall_time_ns = schedule_energy_ns;
        timings.submit_stage_wall_time_ns = elapsed_ns(schedule_started);
        if snapshots.is_empty() {
            self.last_submit = Some(Instant::now());
            self.force_schedule = false;
            timings.submit_wall_time_ns = elapsed_ns(schedule_started);
            return;
        }

        let active_mask = self.active_mask.clone();
        let job = ObservationJob {
            identity: identity.clone(),
            original_grid: self.original_grid,
            snapshots,
            active_mask,
        };
        let channel_alloc_started = Instant::now();
        timings.submit_channel_alloc_wall_time_ns = elapsed_ns(channel_alloc_started);
        let Some(job_tx) = self.job_tx.as_ref() else {
            self.worker_error = Some("native CUDA live observation worker unavailable".to_string());
            self.last_submit = Some(Instant::now());
            self.force_schedule = false;
            timings.submit_wall_time_ns = elapsed_ns(schedule_started);
            return;
        };
        let try_send_started = Instant::now();
        match job_tx.try_send(job) {
            Ok(()) => {
                timings.submit_try_send_wall_time_ns = elapsed_ns(try_send_started);
                self.in_flight = Some(identity);
                self.in_flight_was_superseded = false;
                self.last_submit = Some(Instant::now());
                self.force_schedule = false;
                for quantity in &demand.quantities {
                    if self
                        .statuses
                        .get(quantity)
                        .is_none_or(|status| status.state != LiveFieldMaterializationState::Error)
                    {
                        self.statuses.insert(
                            quantity.clone(),
                            pending_status(quantity, capture_step, demand.revision),
                        );
                    }
                }
            }
            Err(TrySendError::Full(_job)) => {
                self.last_submit = Some(Instant::now());
                self.force_schedule = false;
                let message = "native CUDA live observation worker is busy; request was coalesced"
                    .to_string();
                for quantity in &demand.quantities {
                    self.statuses.insert(
                        quantity.clone(),
                        LiveFieldMaterializationStatus {
                            quantity: quantity.clone(),
                            source_step: capture_step,
                            request_revision: demand.revision,
                            state: LiveFieldMaterializationState::Error,
                            error: Some(message.clone()),
                        },
                    );
                }
            }
            Err(TrySendError::Disconnected(_job)) => {
                self.worker_error = Some(
                    "native CUDA live observation worker disconnected while submitting a job"
                        .to_string(),
                );
                self.last_submit = Some(Instant::now());
                self.force_schedule = false;
            }
        }
        timings.submit_try_send_wall_time_ns = elapsed_ns(try_send_started);
        timings.submit_bookkeeping_wall_time_ns = elapsed_ns(schedule_started);
        timings.submit_wall_time_ns = elapsed_ns(schedule_started);
    }

    fn harvest(&mut self, timings: &mut FdmLiveObservationTimings) {
        loop {
            match self.result_rx.try_recv() {
                Ok(result) => self.promote_result(result, timings),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker_error =
                        Some("native CUDA live observation worker disconnected".to_string());
                    break;
                }
            }
        }
    }

    fn promote_result(
        &mut self,
        result: ObservationWorkerResult,
        timings: &mut FdmLiveObservationTimings,
    ) {
        let promotion_started = Instant::now();
        let current = self
            .current_demand
            .as_ref()
            .is_some_and(|demand| demand.matches_request(&result.identity));
        let owns_result = self
            .in_flight
            .as_ref()
            .is_some_and(|identity| identity == &result.identity);
        if owns_result {
            self.in_flight = None;
            self.in_flight_was_superseded = false;
        }
        if !current || !owns_result {
            self.force_schedule = true;
            timings.result_promotion_wall_time_ns = timings
                .result_promotion_wall_time_ns
                .saturating_add(elapsed_ns(promotion_started));
            return;
        }
        for mut field in result.fields {
            if !self
                .current_demand
                .as_ref()
                .is_some_and(|demand| demand.quantities.iter().any(|q| q == &field.quantity))
            {
                continue;
            }
            let stamp = SourceStamp {
                revision: field.source_revision,
                step: field.source_step,
                time: field.source_time_seconds.unwrap_or_default(),
            };
            let newer = self
                .last_source
                .get(&field.quantity)
                .is_none_or(|previous| source_stamp_is_newer(stamp, *previous));
            if !newer {
                continue;
            }
            let current_revision = self
                .current_demand
                .as_ref()
                .map_or(field.config_revision, |demand| demand.revision);
            // Keep the accepted-state source stamp from the capture. Only the
            // presentation/config revision follows a newer display request.
            field.config_revision = current_revision;
            self.last_source.insert(field.quantity.clone(), stamp);
            self.statuses.insert(
                field.quantity.clone(),
                LiveFieldMaterializationStatus {
                    quantity: field.quantity.clone(),
                    source_step: field.source_step,
                    request_revision: current_revision,
                    state: LiveFieldMaterializationState::Complete,
                    error: None,
                },
            );
            self.ready.insert(field.quantity.clone(), field);
        }
        for error in result.errors {
            let current_revision = self
                .current_demand
                .as_ref()
                .map_or(result.identity.request_revision, |demand| demand.revision);
            self.statuses.insert(
                error.quantity.clone(),
                LiveFieldMaterializationStatus {
                    quantity: error.quantity,
                    source_step: result.identity.source_step,
                    request_revision: current_revision,
                    state: LiveFieldMaterializationState::Error,
                    error: Some(error.message),
                },
            );
        }
        timings.result_promotion_wall_time_ns = timings
            .result_promotion_wall_time_ns
            .saturating_add(elapsed_ns(promotion_started));
    }

    fn mark_in_flight_error(&mut self, message: &str) {
        let Some(identity) = self.in_flight.take() else {
            return;
        };
        if let Some(demand) = self.current_demand.as_ref() {
            for quantity in &demand.quantities {
                self.statuses.insert(
                    quantity.clone(),
                    LiveFieldMaterializationStatus {
                        quantity: quantity.clone(),
                        source_step: identity.source_step,
                        request_revision: identity.request_revision,
                        state: LiveFieldMaterializationState::Error,
                        error: Some(message.to_string()),
                    },
                );
            }
        }
    }

    fn take_publication(
        &mut self,
        started: Instant,
        timings: FdmLiveObservationTimings,
    ) -> FdmLiveObservationPublication {
        let display_revision = self.current_demand.as_ref().map(|demand| demand.revision);
        let active_quantity = self
            .current_demand
            .as_ref()
            .and_then(|demand| demand.active_quantity.as_deref());
        let preview_field = active_quantity
            .filter(|quantity| *quantity != "m")
            .and_then(|quantity| self.ready.remove(quantity))
            .map(|mut field| {
                if let Some(revision) = display_revision {
                    field.config_revision = revision;
                }
                field
            });
        let mut cached = Vec::new();
        if let Some(demand) = self.current_demand.as_ref() {
            for quantity in &demand.quantities {
                if Some(quantity.as_str()) == active_quantity && quantity != "m" {
                    continue;
                }
                if let Some(field) = self.ready.remove(quantity) {
                    let mut field = field;
                    if let Some(revision) = display_revision {
                        field.config_revision = revision;
                    }
                    cached.push(field);
                }
            }
        }
        FdmLiveObservationPublication {
            preview_field,
            cached_preview_fields: (!cached.is_empty()).then_some(cached),
            materialization_states: self.statuses.values().cloned().collect(),
            superseded_count: std::mem::take(&mut self.superseded_count),
            wall_time_ns: elapsed_ns(started),
            timings,
        }
    }
}

fn pending_status(
    quantity: &str,
    source_step: u64,
    request_revision: u64,
) -> LiveFieldMaterializationStatus {
    LiveFieldMaterializationStatus {
        quantity: quantity.to_string(),
        source_step,
        request_revision,
        state: LiveFieldMaterializationState::Pending,
        error: None,
    }
}

impl Drop for FdmLiveObservationScheduler {
    fn drop(&mut self) {
        // Callers must use `finish` while the backend is alive. This fallback
        // only closes the bounded channel and joins the materializer so no
        // worker or native snapshot handle escapes the scheduler.
        self.job_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        estimated_peak_bytes, full_grid_request, requested_observation_demand,
        source_stamp_is_newer, stamp_captured_field, ObservationDemand, ObservationFieldSnapshot,
        ObservationJobIdentity, SourceStamp, GPU_M1_LIVE_PREVIEW_FIELDS,
        LIVE_OBSERVATION_MAX_BYTES,
    };
    use crate::types::LivePreviewField;
    use crate::DisplaySelectionState;
    use std::collections::BTreeSet;

    #[test]
    fn legacy_relaxation_scheduler_keeps_the_publication_clock_predicate() {
        let mut plan = fullmag_ir::FdmPlanIR::default();
        plan.time_stage.start_time_s = 2e-12;
        plan.time_stage.study_kind = fullmag_ir::StudyKindIR::Unknown;
        plan.relaxation = Some(fullmag_ir::RelaxationControlIR {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: None, energy_tolerance_j: None,
                max_steps: Some(1), max_relaxation_time_s: None,
            },
        });
        let scheduler = super::FdmLiveObservationScheduler::new(&plan, [1,1,1]);
        assert_eq!(scheduler.resolved_basis.relaxation, plan.relaxation);
        assert_eq!(crate::fdm::gpu::cuda::canonical_fdm_publication_time(
            &scheduler.resolved_basis, 3e-12),
            crate::fdm::gpu::cuda::canonical_fdm_publication_time(&plan, 3e-12));
    }

    #[test]
    fn demand_consumes_visible_union_and_keeps_active_selection() {
        let mut display = DisplaySelectionState::default();
        display.revision = 11;
        display.observation_quantities = vec!["H_demag".to_string(), "m".to_string()];
        display.selection.quantity = "H_eff".to_string();
        let supported = ["m", "H_demag", "H_eff"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>();

        let (demand, errors) = requested_observation_demand(&display, &supported);

        assert!(errors.is_empty());
        assert_eq!(demand.revision, 11);
        assert_eq!(demand.quantities, ["H_demag", "m", "H_eff"]);
        assert_eq!(demand.active_quantity.as_deref(), Some("H_eff"));
    }

    #[test]
    fn demand_keeps_solver_owned_frozen_spins_mask_in_runtime_payload() {
        let mut display = DisplaySelectionState::default();
        display.revision = 12;
        display.observation_quantities = vec!["m".to_string()];
        display.selection.quantity = "m".to_string();
        let supported = ["m", "frozen_spins"]
            .into_iter()
            .map(str::to_string)
            .collect::<BTreeSet<_>>();

        let (demand, errors) = requested_observation_demand(&display, &supported);

        assert!(errors.is_empty());
        assert_eq!(demand.quantities, ["m", "frozen_spins"]);
        assert_eq!(demand.active_quantity.as_deref(), Some("m"));
    }

    #[test]
    fn gpu_m1_live_demand_is_explicit_and_budgeted_in_display_order() {
        let mut display = DisplaySelectionState {
            revision: 15,
            observation_quantities: GPU_M1_LIVE_PREVIEW_FIELDS.map(str::to_owned).to_vec(),
            ..Default::default()
        };
        let supported = std::iter::once("m")
            .chain(GPU_M1_LIVE_PREVIEW_FIELDS)
            .map(str::to_owned)
            .collect::<BTreeSet<_>>();

        let (demand, errors) = requested_observation_demand(&display, &supported);

        assert!(errors.is_empty());
        assert_eq!(
            demand.quantities,
            ["V_electric", "J_charge", "spin_potential", "spin_current_tensor", "torque_stt", "m"],
        );
        assert_eq!(
            super::budgeted_m1_live_quantities(demand.quantities, [64, 32, 7]),
            GPU_M1_LIVE_PREVIEW_FIELDS,
        );
        assert_eq!(
            super::budgeted_m1_live_quantities(
                ["spin_current_tensor", "J_charge", "spin_potential", "V_electric"]
                    .map(str::to_owned)
                    .to_vec(),
                [512, 256, 7],
            ),
            ["spin_current_tensor", "J_charge"],
        );

        display.observation_quantities.clear();
        let (m_only_demand, m_only_errors) = requested_observation_demand(&display, &supported);
        assert!(m_only_errors.is_empty());
        assert_eq!(m_only_demand.quantities, ["m"]);
        assert!(super::budgeted_m1_live_quantities(m_only_demand.quantities, [64, 32, 7]).is_empty());
    }

    #[test]
    fn materialized_m1_previews_keep_the_accepted_stamp_and_full_grid_components() {
        let grid = [2, 1, 1];
        let display = DisplaySelectionState { revision: 12, ..Default::default() };
        let fields = [
            ("V_electric", 1, "scalar"),
            ("J_charge", 3, "xyz"),
            ("spin_potential", 3, "xyz"),
            ("spin_current_tensor", 9, "row_major_Q_ia"),
            ("torque_stt", 3, "xyz"),
        ];
        for (quantity, components, order) in fields {
            let values = (1..=2 * u32::from(components)).map(f64::from).collect::<Vec<_>>();
            let field = super::FieldSnapshot::new(
                quantity, 17, 2.5e-12, 1.0e-13, components, order, "cell",
                "transport_module:spin:full_solve_domain", 18, values.clone(),
            ).unwrap();
            let snapshot = ObservationFieldSnapshot::Materialized {
                field,
                request: full_grid_request(&display, quantity, grid),
                grid,
            };

            // The first cell is outside magnetic support and still belongs to transport.
            let preview = snapshot.into_live_preview_field(Some(&[false, true])).unwrap();

            assert_eq!(preview.quantity, quantity);
            assert_eq!(preview.source_step, 17);
            assert_eq!(preview.source_time_seconds, Some(2.5e-12));
            assert_eq!(preview.source_revision, 18);
            assert_eq!(preview.original_grid, grid);
            assert_eq!(preview.preview_grid, grid);
            assert_eq!(preview.vector_field_values, values);
            assert!(preview.active_mask.is_none());
        }
    }

    #[test]
    fn full_grid_request_disables_preview_reduction() {
        let mut display = DisplaySelectionState::default();
        display.revision = 9;
        display.selection.quantity = "H_eff".to_string();
        display.selection.max_points = 1;
        let request = full_grid_request(&display, "H_eff", [8, 4, 2]);

        assert_eq!(request.component, "3D");
        assert_eq!(request.x_chosen_size, 8);
        assert_eq!(request.y_chosen_size, 4);
        assert!(!request.auto_scale_enabled);
        assert_eq!(request.max_points, 0);
        assert!(request.all_layers);
    }

    #[test]
    fn antenna_observation_uses_captured_time_and_shared_basis() {
        let basis = std::sync::Arc::new(fullmag_ir::FdmPlanIR {
            antenna_zeeman_masks: vec![fullmag_ir::ResolvedAntennaZeemanMaskIR {
                source: "antenna".into(),
                object: "magnet".into(),
                amplitude_b_t: 1e-3,
                direction: [0.0, 1.0, 0.0],
                spatial_profile: None,
                waveform: Some(fullmag_ir::TimeDependenceIR::Sinusoidal {
                    frequency_hz: 1.0, phase_rad: 0.0, offset: 0.0,
                }),
                field_xyz: vec![[2.0, 3.0, 4.0]; 2],
            }],
            ..fullmag_ir::FdmPlanIR::default()
        });
        for (time, sign) in [(0.25, 1.0), (0.75, -1.0)] {
            let snapshot = super::ObservationFieldSnapshot::Resolved {
                basis: std::sync::Arc::clone(&basis),
                request: full_grid_request(&DisplaySelectionState::default(), "H_ant", [2, 1, 1]),
                grid: [2, 1, 1],
                time,
            };
            let field = snapshot.into_live_preview_field(None).unwrap();
            assert_eq!(field.quantity, "H_ant");
            assert_eq!(field.original_grid, [2, 1, 1]);
            assert_eq!(field.vector_field_values, vec![2.0 * sign, 3.0 * sign, 4.0 * sign, 2.0 * sign, 3.0 * sign, 4.0 * sign]);
        }
    }

    #[test]
    fn full_grid_budget_is_explicit_and_bounded() {
        let quantities = vec!["m".to_string(), "H_eff".to_string()];
        assert!(estimated_peak_bytes(&quantities, [32, 32, 1], 0) < LIVE_OBSERVATION_MAX_BYTES);
        assert!(estimated_peak_bytes(&quantities, [8192, 8192, 4], 0) > LIVE_OBSERVATION_MAX_BYTES);
    }

    #[test]
    fn captured_step_zero_keeps_explicit_source_time_and_revision() {
        let mut field = LivePreviewField {
            config_revision: 0,
            source_step: 0,
            source_time_seconds: None,
            source_revision: 0,
            materialized_at_unix_ms: 0,
            materialization_wall_time_ns: 0,
            quantity: "m".to_string(),
            unit: "1".to_string(),
            spatial_kind: "grid".to_string(),
            quantity_domain: "magnetic_only".to_string(),
            preview_grid: [1, 1, 1],
            original_grid: [1, 1, 1],
            vector_field_values: vec![0.0, 0.0, 1.0],
            x_chosen_size: 1,
            y_chosen_size: 1,
            applied_x_chosen_size: 1,
            applied_y_chosen_size: 1,
            applied_layer_stride: 1,
            auto_downscaled: false,
            auto_downscale_message: None,
            active_mask: None,
        };
        let identity = super::ObservationJobIdentity {
            request_revision: 23,
            source_step: 0,
            source_time_bits: 0.0f64.to_bits(),
            quantities: vec!["m".to_string()],
        };
        stamp_captured_field(&mut field, &identity, 17);

        assert_eq!(field.source_step, 0);
        assert_eq!(field.source_time_seconds, Some(0.0));
        assert_eq!(field.source_revision, 23);
        assert_eq!(field.materialization_wall_time_ns, 17);
    }

    #[test]
    fn presentation_revision_does_not_supersede_same_quantity_demand() {
        let demand = ObservationDemand {
            revision: 23,
            quantities: vec!["H_eff".to_string()],
            active_quantity: Some("H_eff".to_string()),
        };
        let identity = ObservationJobIdentity {
            request_revision: 7,
            source_step: 4,
            source_time_bits: 4.0f64.to_bits(),
            quantities: vec!["H_eff".to_string()],
        };
        assert!(demand.matches_request(&identity));

        let changed_quantity = ObservationJobIdentity {
            quantities: vec!["H_demag".to_string()],
            ..identity
        };
        assert!(!demand.matches_request(&changed_quantity));
    }

    #[test]
    fn accepted_state_precedes_display_revision_in_source_ordering() {
        let older_state_with_newer_display_revision = SourceStamp {
            revision: 99,
            step: 3,
            time: 3.0,
        };
        let newer_accepted_state = SourceStamp {
            revision: 1,
            step: 4,
            time: 4.0,
        };
        assert!(source_stamp_is_newer(
            newer_accepted_state,
            older_state_with_newer_display_revision,
        ));
        assert!(!source_stamp_is_newer(
            older_state_with_newer_display_revision,
            newer_accepted_state,
        ));
    }
}
