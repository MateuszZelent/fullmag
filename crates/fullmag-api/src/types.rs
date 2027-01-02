//! API request/response types and view models.

use crate::schemas::commands::{
    CommandExecutionBinding, CommandResponse, RuntimeCommandPrecondition, RuntimeCommandTarget,
    RuntimeInitialStateRequest, SolverPolicyRequest,
};
use crate::schemas::diagnostics::SolverProfileResource;
use crate::schemas::hysteresis::HysteresisBookmarkSchema;
use crate::schemas::mode_composition::ModeCompositionResource;
use crate::schemas::realtime::RealtimeResourceChange;
use crate::schemas::runtime::FieldMaterializationRequirement;
use crate::schemas::visualization_state::{
    ClipVisualizationState, DomainVisualizationState, FemVisualizationState,
    PlanarVisualizationState, SamplingVisualizationState, SliceVisualizationState,
    TrimVisualizationState, VectorStyleVisualizationState, VisualizationCameraState,
    VisualizationClientAckEntry, VisualizationLayerState, VisualizationOverrideState,
};
use crate::schemas::workspace::{
    WorkspaceLayoutResource, WorkspaceRibbonResource, WorkspaceSelectionResource,
};
use fullmag_authoring::{SceneDocument, ScriptBuilderState};
use fullmag_runner::{
    BackendCapabilities, DisplaySelectionState, FemMeshPayload, LivePreviewField,
    LivePreviewRequest, RuntimeStatus,
};
use serde::{de, Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, watch, Mutex, RwLock};
use utoipa::ToSchema;

static NEXT_LIVE_SESSION_CONTEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) type CurrentPreviewConfig = LivePreviewRequest;
pub(crate) type CurrentDisplaySelection = DisplaySelectionState;
pub(crate) type CurrentWorkspaceSelection = WorkspaceSelectionResource;
pub(crate) type CurrentWorkspaceRibbon = WorkspaceRibbonResource;
pub(crate) type CurrentWorkspaceLayout = WorkspaceLayoutResource;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct DisplayPresentationState {
    pub colormap: String,
    pub contrast_min: Option<f64>,
    pub contrast_max: Option<f64>,
    pub vector_glyphs: bool,
    #[serde(default)]
    pub visualization_layers: Option<VisualizationLayerState>,
    #[serde(default)]
    pub visualization_domains: Option<DomainVisualizationState>,
    #[serde(default)]
    pub visualization_sampling: Option<SamplingVisualizationState>,
    #[serde(default)]
    pub visualization_fem: Option<FemVisualizationState>,
    #[serde(default)]
    pub visualization_slice: Option<SliceVisualizationState>,
    #[serde(default)]
    pub visualization_planar: Option<PlanarVisualizationState>,
    #[serde(default)]
    pub visualization_trim: Option<TrimVisualizationState>,
    #[serde(default)]
    pub visualization_camera: Option<VisualizationCameraState>,
    #[serde(default)]
    pub visualization_clip: Option<ClipVisualizationState>,
    #[serde(default)]
    pub visualization_vector_style: Option<VectorStyleVisualizationState>,
    #[serde(default)]
    pub visualization_overrides: Option<Vec<VisualizationOverrideState>>,
    /// Bounded restore diagnostics for presentation-schema migrations.
    #[serde(default)]
    pub visualization_restore_warnings: Vec<String>,
    #[serde(default)]
    pub mode_composition: ModeCompositionResource,
}

impl Default for DisplayPresentationState {
    fn default() -> Self {
        Self {
            colormap: "viridis".to_string(),
            contrast_min: None,
            contrast_max: None,
            vector_glyphs: false,
            visualization_layers: None,
            visualization_domains: None,
            visualization_sampling: None,
            visualization_fem: None,
            visualization_slice: None,
            visualization_planar: None,
            visualization_trim: None,
            visualization_camera: None,
            visualization_clip: None,
            visualization_vector_style: None,
            visualization_overrides: None,
            visualization_restore_warnings: Vec::new(),
            mode_composition: ModeCompositionResource::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum MeshCommandTarget {
    StudyDomain,
    AdaptiveFollowup,
    Airbox,
    ObjectMesh { object_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SyncedCanonicalScript {
    pub path: PathBuf,
    pub scene_revision: u64,
    pub scene_sha256: String,
    pub script_sha256: String,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub struct AfterCreateGpuHandoffHook {
    pub entered: Arc<tokio::sync::Notify>,
    pub resume: Arc<tokio::sync::Notify>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingGpuReservationReconcile {
    /// PUT committed new GPU lease `keep_reservation_id`; finish releasing `release_reservation_id`
    /// (and exact `release_target` when superseding an adopted/legacy lease outside `own_scope`).
    ReleaseSuperseded {
        release_reservation_id: String,
        release_target: Option<fullmag_runner::gpu_reservations::PendingReservationTarget>,
        keep_reservation_id: String,
    },
    /// DELETE committed OnCompute scene; finish releasing all leases in `own_scope`
    /// (plus exact `adopted_target` when an adopted/legacy lease was active).
    ReleaseAllForSession {
        adopted_target: Option<fullmag_runner::gpu_reservations::PendingReservationTarget>,
    },
}

/// Process-local cancellation handle for a running Python helper subprocess.
#[derive(Debug, Clone)]
pub(crate) struct PythonHelperCancelHandle {
    pub cancel_flag: Arc<std::sync::atomic::AtomicBool>,
    pub cancel_notify: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    pub child_pid: Arc<std::sync::Mutex<Option<u32>>>,
}

impl PythonHelperCancelHandle {
    pub(crate) fn new() -> Self {
        Self {
            cancel_flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cancel_notify: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
            child_pid: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancel_flag.load(Ordering::Acquire)
    }

    pub(crate) fn request_cancel(&self) {
        self.cancel_flag.store(true, Ordering::Release);
        let (lock, cvar) = &*self.cancel_notify;
        let mut notified = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *notified = true;
        cvar.notify_all();
    }
}

/// Process-local handle for an in-flight geometry-only FEM mesh build.
#[derive(Debug, Clone)]
pub(crate) struct ActiveGeometryMeshBuildHandle {
    pub command_id: String,
    pub cancel: PythonHelperCancelHandle,
}

impl ActiveGeometryMeshBuildHandle {
    pub(crate) fn new(command_id: String) -> Self {
        Self {
            command_id,
            cancel: PythonHelperCancelHandle::new(),
        }
    }

    pub(crate) fn request_cancel(&self) {
        self.cancel.request_cancel();
    }
}

/// Per-session live state isolated from other concurrent live sessions in the
/// same `fullmag-api` process.
#[derive(Debug, Clone)]
pub(crate) struct LiveSessionContext {
    /// Process-unique monotonic identifier distinguishing live session contexts
    /// even if a `session_id` is reused or an allocation address is recycled.
    pub context_id: u64,
    /// Immediate close notification channel set to `true` when this context is
    /// deleted or replaced, waking idle WebSocket subscribers immediately.
    pub closed_tx: watch::Sender<bool>,
    /// Monotonic revision of the durable current-workspace command journal.
    pub current_command_journal_revision: Arc<AtomicU64>,
    /// Live workspace snapshot for this session slot.
    pub current_live_state: Arc<RwLock<Option<SessionStateResponse>>>,
    /// Process-local proof installed only after explicit accepted-run
    /// reattach validation. It authorizes the read-only projector to rebind
    /// the durable run from an old API instance to this new process.
    pub accepted_run_reattach_identity:
        Arc<RwLock<Option<crate::development_accepted_restore::AcceptedRunReattachIdentity>>>,
    /// Lock order: current_live_session_transition precedes current-session state,
    /// resource, and realtime locks. It remains held through current-session publish.
    pub current_live_session_transition: Arc<Mutex<()>>,
    /// Changes whenever explicit authoring replaces this session slot.
    pub current_live_session_epoch: Arc<AtomicU64>,
    #[cfg(test)]
    pub current_live_realtime_before_send_hook:
        Arc<Mutex<Option<CurrentLiveRealtimeBeforeSendHook>>>,
    /// Backend-owned health of the runner-to-resource publication path.
    pub current_live_connectivity: Arc<RwLock<crate::schemas::status::SessionConnectivity>>,
    /// Last successfully accepted runner frame or idle liveness tick.
    /// Status/admission use it for degraded/disconnected transitions.
    pub current_live_last_seen_unix_ms: Arc<AtomicU64>,
    /// Last durably published preparation receipt for the active run.
    /// Kept outside the runner snapshot so the receipt cannot be replaced by
    /// a stale progress frame and remains available to the resource handler.
    pub current_live_preparation_receipt:
        Arc<RwLock<Option<fullmag_session::FmsPreparationReceipt>>>,
    /// Resource-first realtime events for `/v2/sessions/{session_id}/events/ws`.
    pub current_live_realtime_events: broadcast::Sender<CurrentLiveRealtimeEvent>,
    /// Bounded replay buffer for the resource-first realtime stream.
    pub current_live_realtime_replay: Arc<Mutex<VecDeque<CurrentLiveRealtimeEvent>>>,
    /// Monotonic sequence number for resource-first realtime events.
    pub current_live_realtime_next_seq: Arc<AtomicU64>,
    /// Pending backend-side coalesced realtime resource batches, before sequence assignment.
    pub current_live_realtime_pending_batches:
        Arc<Mutex<HashMap<String, CurrentLiveRealtimePendingBatch>>>,
    /// Latest-only QoS owner for lightweight `scalar.sample` events.
    pub current_live_realtime_scalar_sample_qos:
        Arc<Mutex<crate::CurrentLiveRealtimeScalarSampleQosState>>,
    /// Backend-owned effective realtime communication policy.
    pub current_live_realtime_policy:
        Arc<RwLock<crate::realtime_policy::CurrentLiveRealtimePolicyState>>,
    /// Typed display selection for this session slot.
    pub current_display_selection: Arc<RwLock<CurrentDisplaySelection>>,
    /// Presentation-only display options that are not part of runner semantics.
    pub current_display_presentation: Arc<RwLock<DisplayPresentationState>>,
    /// Latest viewport client acknowledgements for visualization state revisions.
    pub current_visualization_client_acks:
        Arc<RwLock<BTreeMap<String, VisualizationClientAckEntry>>>,
    /// Monotonic revision of the visualization client acknowledgement resource.
    pub current_visualization_client_ack_revision: Arc<AtomicU64>,
    /// External clients (Python live scripts) seen in this session (ADR 0068).
    pub current_session_clients:
        Arc<RwLock<BTreeMap<String, crate::schemas::session_clients::SessionClientEntry>>>,
    /// Monotonic revision of the session clients resource.
    pub current_session_clients_revision: Arc<AtomicU64>,
    /// Workspace-only selection state for this session.
    pub current_workspace_selection: Arc<RwLock<CurrentWorkspaceSelection>>,
    /// Workspace-only ribbon state for this session.
    pub current_workspace_ribbon: Arc<RwLock<CurrentWorkspaceRibbon>>,
    /// Workspace-only layout state for this session.
    pub current_workspace_layout: Arc<RwLock<CurrentWorkspaceLayout>>,
    /// Session-owned hysteresis point bookmarks keyed by canonical stage id.
    pub current_hysteresis_bookmarks: Arc<RwLock<BTreeMap<String, HysteresisBookmarkStageStore>>>,
    /// In-memory sequenced control queue for this session.
    pub current_control_queue: Arc<Mutex<VecDeque<SessionCommand>>>,
    /// Recent idempotent command responses keyed by request identity.
    pub current_command_responses: Arc<Mutex<VecDeque<(String, CommandResponse)>>>,
    /// Idempotency receipts for accepted Compute requests currently preparing
    /// outside the session transition fence. Entries are process-local and are
    /// retired when preparation commits or fails; the command journal carries
    /// the visible status and restart recovery terminalizes abandoned entries.
    pub current_live_compute_preparations:
        Arc<Mutex<HashMap<String, PendingLiveComputePreparation>>>,
    /// Recovered projection of the durable command journal used by
    /// resource-first command status endpoints.
    pub current_command_ledger: Arc<Mutex<VecDeque<TrackedCommandRecord>>>,
    /// Latest queued control sequence number.
    pub current_control_events: watch::Sender<u64>,
    /// Monotonic sequence generator for this session's control stream.
    pub current_control_next_seq: Arc<Mutex<u64>>,
    /// Session-bound authoritative frozen-spins preview metadata and dense mask backing.
    /// The mask is never serialized into status or another JSON control-plane resource.
    pub frozen_spins_previews: Arc<RwLock<crate::session::FrozenSpinsPreviewStore>>,
    /// Recently read spatial fields for this session's live observation demand.
    pub recent_field_requests: Arc<std::sync::Mutex<BTreeMap<String, std::time::Instant>>>,
    /// Metadata pinning the last canonical script written by `sync_current_live_scene_to_script`
    /// to the exact scene revision, scene digest, and rendered script bytes on disk.
    pub last_synced_canonical_script: Arc<RwLock<Option<SyncedCanonicalScript>>>,
    /// Pending post-commit GPU reservation release reconciliation intent when a
    /// registry release failed after committing the scene document.
    pub pending_gpu_reservation_reconcile: Arc<RwLock<Option<PendingGpuReservationReconcile>>>,
    /// Exact identity of the GPU reservation currently owned (or explicitly adopted)
    /// by this live session context, used to authorize explicit cross-generation
    /// renewal without ever overwriting an unrelated newer generation's lease.
    pub active_gpu_reservation_target:
        Arc<RwLock<Option<fullmag_runner::gpu_reservations::PendingReservationTarget>>>,
    /// Process-local cancel handles for active geometry-only FEM mesh builds keyed
    /// by `(session_id, session_epoch)`. Cleaned up on build completion or drop.
    pub active_geometry_mesh_builds:
        Arc<std::sync::Mutex<HashMap<(String, u64), ActiveGeometryMeshBuildHandle>>>,
    /// Monotonic revision of user-managed files in this session's dedicated `session_dir`.
    pub session_files_revision: Arc<AtomicU64>,
    /// Cached 3D preview thumbnail (client WebGL capture or server-rendered geometry).
    pub session_thumbnail:
        Arc<RwLock<Option<crate::router_v2::handlers::sessions::thumbnail::StoredSessionThumbnail>>>,
    /// Link between the live scene and its unsaved-edits row in `workspace.db`.
    pub scene_draft: Arc<Mutex<crate::scene_draft::DraftTracker>>,
    /// Last run that finished in this session, so that a later viewport capture
    /// of the same geometry can still become the preview of its results.
    pub finished_run_preview: Arc<RwLock<Option<crate::run_result_preview::FinishedRun>>>,
    /// Per-session live Magnetic Textures monitors, subscriptions, and frame snapshots.
    pub live_textures: Arc<crate::analysis::texture_jobs::LiveSessionTexturesStore>,
    /// Session-owned analysis jobs, verified results, cache and reports.
    pub texture_jobs: Arc<crate::analysis::texture_jobs::TextureJobSupervisor>,
}

impl LiveSessionContext {
    pub(crate) fn new(realtime_capacity: usize, initial_last_seen_unix_ms: u64) -> Self {
        #[cfg(test)]
        let hook = Arc::new(Mutex::new(None));
        Self::new_inner(
            realtime_capacity,
            initial_last_seen_unix_ms,
            #[cfg(test)]
            hook,
        )
    }

    #[cfg(test)]
    pub(crate) fn new_with_shared_hook(
        realtime_capacity: usize,
        initial_last_seen_unix_ms: u64,
        hook: Arc<Mutex<Option<CurrentLiveRealtimeBeforeSendHook>>>,
    ) -> Self {
        Self::new_inner(realtime_capacity, initial_last_seen_unix_ms, hook)
    }

    fn new_inner(
        realtime_capacity: usize,
        initial_last_seen_unix_ms: u64,
        #[cfg(test)] current_live_realtime_before_send_hook: Arc<
            Mutex<Option<CurrentLiveRealtimeBeforeSendHook>>,
        >,
    ) -> Self {
        Self {
            context_id: NEXT_LIVE_SESSION_CONTEXT_ID.fetch_add(1, Ordering::Relaxed),
            closed_tx: watch::channel(false).0,
            current_command_journal_revision: Arc::new(AtomicU64::new(0)),
            current_live_state: Arc::new(RwLock::new(None)),
            accepted_run_reattach_identity: Arc::new(RwLock::new(None)),
            current_live_session_transition: Arc::new(Mutex::new(())),
            current_live_session_epoch: Arc::new(AtomicU64::new(0)),
            #[cfg(test)]
            current_live_realtime_before_send_hook,
            current_live_connectivity: Arc::new(RwLock::new(
                crate::schemas::status::SessionConnectivity::Connected,
            )),
            current_live_last_seen_unix_ms: Arc::new(AtomicU64::new(initial_last_seen_unix_ms)),
            current_live_preparation_receipt: Arc::new(RwLock::new(None)),
            current_live_realtime_events: broadcast::channel(realtime_capacity).0,
            current_live_realtime_replay: Arc::new(Mutex::new(VecDeque::new())),
            current_live_realtime_next_seq: Arc::new(AtomicU64::new(0)),
            current_live_realtime_pending_batches: Arc::new(Mutex::new(HashMap::new())),
            current_live_realtime_scalar_sample_qos: Arc::new(Mutex::new(
                crate::CurrentLiveRealtimeScalarSampleQosState::default(),
            )),
            current_live_realtime_policy: Arc::new(RwLock::new(
                crate::realtime_policy::CurrentLiveRealtimePolicyState::default(),
            )),
            current_display_selection: Arc::new(RwLock::new(CurrentDisplaySelection::default())),
            current_display_presentation: Arc::new(RwLock::new(
                DisplayPresentationState::default(),
            )),
            current_visualization_client_acks: Arc::new(RwLock::new(BTreeMap::new())),
            current_visualization_client_ack_revision: Arc::new(AtomicU64::new(0)),
            current_session_clients: Arc::new(RwLock::new(BTreeMap::new())),
            current_session_clients_revision: Arc::new(AtomicU64::new(0)),
            current_workspace_selection: Arc::new(RwLock::new(
                CurrentWorkspaceSelection::default(),
            )),
            current_workspace_ribbon: Arc::new(RwLock::new(CurrentWorkspaceRibbon::default())),
            current_workspace_layout: Arc::new(RwLock::new(CurrentWorkspaceLayout::default())),
            current_hysteresis_bookmarks: Arc::new(RwLock::new(BTreeMap::new())),
            current_control_queue: Arc::new(Mutex::new(VecDeque::new())),
            current_command_responses: Arc::new(Mutex::new(VecDeque::new())),
            current_live_compute_preparations: Arc::new(Mutex::new(HashMap::new())),
            current_command_ledger: Arc::new(Mutex::new(VecDeque::new())),
            current_control_events: watch::channel(0).0,
            current_control_next_seq: Arc::new(Mutex::new(0)),
            frozen_spins_previews: Arc::new(RwLock::new(Default::default())),
            recent_field_requests: Arc::new(std::sync::Mutex::new(BTreeMap::new())),
            last_synced_canonical_script: Arc::new(RwLock::new(None)),
            pending_gpu_reservation_reconcile: Arc::new(RwLock::new(None)),
            active_gpu_reservation_target: Arc::new(RwLock::new(None)),
            active_geometry_mesh_builds: Arc::new(std::sync::Mutex::new(HashMap::new())),
            session_files_revision: Arc::new(AtomicU64::new(0)),
            session_thumbnail: Arc::new(RwLock::new(None)),
            scene_draft: Arc::new(Mutex::new(Default::default())),
            finished_run_preview: Arc::new(RwLock::new(None)),
            live_textures: Arc::new(Default::default()),
            texture_jobs: Arc::new(crate::analysis::texture_jobs::TextureJobSupervisor::new()),
        }
    }

    pub(crate) fn cancel_all_active_geometry_mesh_builds(&self) {
        let handles: Vec<ActiveGeometryMeshBuildHandle> = {
            let mut map = self
                .active_geometry_mesh_builds
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            map.drain().map(|(_, handle)| handle).collect()
        };
        for handle in handles {
            handle.request_cancel();
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AppState {
    /// Monotonic API bootstrap clock, independent of session lifecycle.
    pub api_started_at: std::time::Instant,
    /// Private pre-listener provenance. HTTP snapshots never carry this marker.
    pub development_restored_authoring: Arc<std::sync::OnceLock<
        crate::router_v2::handlers::platform::development_restore_input::RestoredAuthoringIdentity,
    >>,
    /// Lock order: mutation admission precedes the session-transition lock.
    pub development_admission:
        crate::router_v2::middleware::development_admission::DevelopmentAdmission,
    /// Immutable native launcher binding; ordinary API startup leaves it disabled.
    pub development_backend:
        crate::router_v2::handlers::platform::development_backend::DevelopmentBackendConfig,
    pub development_restart_transport:
        crate::router_v2::handlers::platform::development_transport::DevelopmentRestartTransportConfig,
    pub development_consumer_readiness:
        crate::development_consumer_readiness::DevelopmentConsumerReadiness,
    /// Short-lived desktop-app capability used only for local NodePolicy writes.
    pub local_compute_operator_token: Option<Arc<str>>,
    /// Optional explicit script-authoring pin (`FULLMAG_SCRIPT_AUTHORING_PIN`).
    /// When configured, script authoring mutations enforce it unconditionally.
    pub script_authoring_pin: Option<Arc<str>>,
    /// True ONLY at runtime startup for direct Docker DEV backends
    /// (`FULLMAG_DOCKER_ROLE == "backend"`, non-empty `FULLMAG_BUILD_CONTROL_VOLUME`,
    /// and `FULLMAG_SCRIPT_AUTHORING_PIN` unset), where the container entrypoint
    /// injects `FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN` solely for local CLI policy writes.
    pub docker_dev_browser_script_authoring: bool,
    /// Durable cross-process GPU reservation ledger (ADR 0090).
    pub gpu_reservations: fullmag_runner::gpu_reservations::GpuReservationRegistry,
    pub repo_root: PathBuf,
    /// Explicit server deployment mode, upload caps, auth/CORS, and server provenance identity.
    pub server_config: crate::server_mode::ServerRuntimeConfig,
    /// Immutable server data-root jail and HPC split local-state vs shared-data policy.
    pub data_root_policy: Arc<crate::data_root::DataRootPolicy>,
    /// Managed, project-owned run storage resolved before this API starts.
    pub submit_store_root: Option<PathBuf>,
    /// Immutable read authority only; never consulted by submission or execution.
    pub readonly_result_archive: Option<crate::readonly_result_archive::ReadonlyResultArchive>,
    /// Global durable bound for accepted runs that have not reached a terminal
    /// task catalog. Replays do not consume another backlog slot.
    pub submit_backlog_limit: NonZeroUsize,
    pub current_workspace_root: PathBuf,
    /// Per-canonical-path async locks serializing `/model/script/save` compare-and-save
    /// so concurrent writers cannot race on `expected_disk_sha256` (ADR 0091).
    pub script_save_locks: Arc<std::sync::Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>>,
    /// Optional hermetic override for `fullmag_workspace::default_database_path()` used by tests.
    pub workspace_db_path_override: Option<PathBuf>,
    /// Durable bounded journal for current-workspace command status. Tests
    /// that do not exercise filesystem recovery may leave it disabled.
    pub current_command_journal_store_root: Option<PathBuf>,
    /// Independent, read-only authored scenes. They never own a run or lease.
    pub session_previews: Arc<crate::router_v2::handlers::sessions::preview::SessionPreviews>,
    /// Unique to this API process; paired with the transition counter for browser request scope.
    pub request_scope_instance_id: String,
    /// Runtime feature flags for disabling heavy subsystems during diagnostics.
    pub feature_flags: crate::feature_flags::FeatureFlags,
    /// P4: binary projection/slice cache decoupled from the session snapshot lock.
    pub quantity_data_plane: Arc<crate::quantity_data_plane::QuantityDataPlaneStore>,
    /// One cancellable CPU analysis worker per API, independent of any live session.
    pub fdm_bloch_jobs: Arc<crate::analysis::fdm_bloch::FdmBlochJobs>,
    /// Concurrent live session registry keyed by `session_id`.
    /// Only locked synchronously to clone an `Arc<LiveSessionContext>` or insert/remove; never held across `.await`.
    pub live_sessions: Arc<std::sync::RwLock<HashMap<String, Arc<LiveSessionContext>>>>,
    /// Set of `session_id`s that have been replaced, deleted, retired, or rekeyed
    /// away in this API process. Prevents delayed unpinned v1 runner snapshots
    /// from reinstalling an old session while still allowing a fresh runner
    /// session ID to bootstrap after the last active session is deleted.
    pub retired_session_ids: Arc<std::sync::RwLock<std::collections::HashSet<String>>>,
    /// Process-level transition lock serializing session creation, replacement, rekeying, and deletion.
    /// Lock order: `session_registry_transition` precedes per-session `current_live_session_transition`,
    /// which precedes sync locks `live_sessions` -> `current_session_id` -> `retired_session_ids` -> `session_router_cache` -> `live_session_projectors`.
    pub session_registry_transition: Arc<Mutex<()>>,
    /// Process-monotonic live session epoch allocator shared across all
    /// `AppState` clones and `LiveSessionContext`s in this server instance.
    /// Starts at `1` so deleted and recreated/re-imported session IDs never
    /// reuse an old epoch from a prior incarnation.
    pub next_session_epoch: Arc<AtomicU64>,
    /// Default/current `session_id` targeted by `/v2/sessions/current/...` aliases.
    pub current_session_id: Arc<std::sync::RwLock<Option<String>>>,
    /// Per-session accepted-run projector `(context_id, cancel_tx)` keyed by `session_id`.
    pub live_session_projectors: Arc<std::sync::Mutex<HashMap<String, (u64, watch::Sender<bool>)>>>,
    /// Per-session cached Axum routers keyed by `session_id` + `LiveSessionContext.context_id`.
    pub session_router_cache: Arc<std::sync::RwLock<HashMap<String, (u64, axum::Router)>>>,
    /// Shared test hook inherited by every `LiveSessionContext` created through `AppState`.
    #[cfg(test)]
    pub current_live_realtime_before_send_hook:
        Arc<Mutex<Option<CurrentLiveRealtimeBeforeSendHook>>>,
    /// Test-only opt-in to exercise per-session projector registration without
    /// mutating the process-wide `FULLMAG_RUNTIME_SERVICE_CONFIG` environment variable.
    #[cfg(test)]
    pub force_session_projector_for_test: bool,
    /// Test-only synthetic host GPU inventory override for deterministic multi-GPU tests.
    #[cfg(test)]
    pub test_gpu_inventory_override:
        Arc<std::sync::Mutex<Option<Vec<fullmag_runner::gpu_inventory::GpuInventoryDevice>>>>,
    /// Test-only hook invoked during scene document commit to deterministically
    /// exercise concurrent reservation contention and commit failure rollback.
    #[cfg(test)]
    pub before_scene_commit_hook: Arc<Mutex<Option<BeforeSceneCommitHook>>>,
    /// Test-only fault injector forcing a failure immediately after a GPU-to-GPU
    /// session replacement handoff completes, verifying atomic `rollback_owner_handoff`.
    #[cfg(test)]
    pub fail_next_replace_after_handoff_for_test: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only fault injector forcing final validation inside managed live
    /// retirement to fail with `409` after archive publication so tests can verify
    /// that GPU leases remain intact and the session remains active and mutable.
    #[cfg(test)]
    pub fail_next_retirement_final_validation_for_test: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only fault injector forcing directory fsync failure inside
    /// `write_pending_gpu_release` so tests verify retirement aborts before GPU release.
    #[cfg(test)]
    pub fail_next_retirement_sidecar_write_sync_for_test: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only fault injector forcing rollback remove/sync failure inside
    /// `write_pending_gpu_release` after a directory fsync failure so tests verify
    /// `pending_retirement_fence` stays armed whenever on-disk state is uncertain.
    #[cfg(test)]
    pub fail_next_retirement_sidecar_rollback_for_test: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only fault injector forcing remove/sync failure inside
    /// `clear_pending_gpu_release` so tests verify the retirement fence stays armed
    /// until retry on an empty workspace clears the sidecar.
    #[cfg(test)]
    pub fail_next_retirement_sidecar_clear_for_test: Arc<std::sync::atomic::AtomicBool>,
    /// Test-only hook invoked inside `POST /v2/sessions` right after a GPU handoff
    /// completes and before session publication/rollback, allowing tests to cancel
    /// the Axum HTTP future mid-flight and verify detached completion/compensation.
    #[cfg(test)]
    pub after_create_gpu_handoff_hook: Arc<Mutex<Option<AfterCreateGpuHandoffHook>>>,
    /// Test-only hook invoked inside `DELETE /v2/sessions/{id}` right after GPU
    /// ledger release completes and before epoch bump / WS close / session removal,
    /// allowing tests to cancel the Axum HTTP future mid-flight and verify detached teardown.
    #[cfg(test)]
    pub after_delete_gpu_release_hook: Arc<Mutex<Option<AfterCreateGpuHandoffHook>>>,
    /// Test-only hook invoked inside `GET /model/script` right between rendering
    /// a stale generated canonical script and acquiring the CAS commit write lock,
    /// allowing deterministic interleaving with concurrent `POST /model/script/save`.
    #[cfg(test)]
    pub before_generated_script_refresh_commit_hook:
        Arc<Mutex<Option<BeforeGeneratedScriptRefreshCommitHook>>>,
    /// Active `LiveSessionContext` bound to this `AppState` handle (dereferenced by handlers).
    pub bound_session: Arc<LiveSessionContext>,
}

impl std::ops::Deref for AppState {
    type Target = LiveSessionContext;

    fn deref(&self) -> &Self::Target {
        &self.bound_session
    }
}

impl AppState {
    /// Allocate the next strictly positive, strictly monotonic live session
    /// epoch for this `AppState` / server process without wrapping `u64::MAX`.
    pub(crate) fn allocate_live_session_epoch(&self) -> Result<u64, crate::error::ApiError> {
        self.allocate_live_session_epoch_at_least(1)
    }

    /// Allocate a strictly fresh live session epoch that is strictly greater
    /// than any previously allocated epoch and at least `min_epoch`.
    pub(crate) fn allocate_live_session_epoch_at_least(
        &self,
        min_epoch: u64,
    ) -> Result<u64, crate::error::ApiError> {
        let mut current = self.next_session_epoch.load(Ordering::Acquire);
        loop {
            let candidate = current.max(min_epoch);
            let next = candidate.checked_add(1).ok_or_else(|| {
                crate::error::ApiError::conflict("current_live_session_epoch_exhausted")
            })?;
            match self.next_session_epoch.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Ok(candidate),
                Err(observed) => current = observed,
            }
        }
    }

    /// Advance `next_session_epoch` past an externally restored epoch value so
    /// subsequent session transitions allocate strictly higher epochs.
    pub(crate) fn advance_next_session_epoch_past(&self, restored_epoch: u64) {
        let floor = restored_epoch.saturating_add(1);
        let _ = self.next_session_epoch.fetch_max(floor, Ordering::AcqRel);
    }

    /// Allocate a fresh `LiveSessionContext` inheriting any process-wide test hooks.
    pub(crate) fn new_live_session_context(
        &self,
        realtime_capacity: usize,
        initial_last_seen_unix_ms: u64,
    ) -> Arc<LiveSessionContext> {
        #[cfg(test)]
        {
            Arc::new(LiveSessionContext::new_with_shared_hook(
                realtime_capacity,
                initial_last_seen_unix_ms,
                self.current_live_realtime_before_send_hook.clone(),
            ))
        }
        #[cfg(not(test))]
        {
            Arc::new(LiveSessionContext::new(
                realtime_capacity,
                initial_last_seen_unix_ms,
            ))
        }
    }

    /// Return a cheap clone of `AppState` whose dereferenced session context is `session`.
    pub(crate) fn with_live_session(&self, session: Arc<LiveSessionContext>) -> Arc<Self> {
        let mut cloned = self.clone();
        cloned.bound_session = session;
        Arc::new(cloned)
    }

    /// Look up an explicit live session by ID without holding the map lock across `.await`.
    pub(crate) fn get_live_session(&self, session_id: &str) -> Option<Arc<LiveSessionContext>> {
        self.live_sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(session_id)
            .cloned()
    }

    /// Return the currently active default `session_id`, if any.
    pub(crate) fn current_session_id(&self) -> Option<String> {
        self.current_session_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Atomically snapshot the current default `(session_id, LiveSessionContext)` pair
    /// by acquiring `live_sessions` and `current_session_id` coherently in canonical lock order.
    pub(crate) fn current_live_session_entry(&self) -> Option<(String, Arc<LiveSessionContext>)> {
        let map = self
            .live_sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current = self
            .current_session_id
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let id = current.as_ref()?;
        let ctx = map.get(id)?.clone();
        Some((id.clone(), ctx))
    }

    /// Resolve the `LiveSessionContext` for `/v2/sessions/current/...` requests.
    pub(crate) fn current_live_session(&self) -> Arc<LiveSessionContext> {
        if let Some((_, ctx)) = self.current_live_session_entry() {
            return ctx;
        }
        self.bound_session.clone()
    }

    /// Evict a cached per-session Axum router entry.
    pub(crate) fn evict_session_router(&self, session_id: &str) {
        self.session_router_cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
    }

    /// Returns `true` if `session_id` has previously been replaced, deleted,
    /// retired, or rekeyed away in this API process.
    pub(crate) fn is_session_id_retired(&self, session_id: &str) -> bool {
        self.retired_session_ids
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(session_id)
    }

    /// Central helper to register a new live session or rekey an existing one,
    /// keeping `live_sessions`, `current_session_id`, `retired_session_ids`,
    /// router cache, and projectors in sync.
    pub(crate) fn register_or_rekey_live_session(
        &self,
        old_id: Option<&str>,
        new_id: String,
        ctx: Arc<LiveSessionContext>,
        make_current: bool,
    ) {
        let new_ctx_id = ctx.context_id;
        let mut map = self
            .live_sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut current = self
            .current_session_id
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut retired = self
            .retired_session_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut cache = self
            .session_router_cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut projectors = self
            .live_session_projectors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(old) = old_id {
            if old != new_id {
                map.remove(old);
                retired.insert(old.to_string());
                cache.remove(old);
                if let Some((_, cancel_tx)) = projectors.remove(old) {
                    let _ = cancel_tx.send(true);
                }
            }
        }
        cache.remove(&new_id);
        if let Some(previous_ctx) = map.insert(new_id.clone(), ctx) {
            if previous_ctx.context_id != new_ctx_id {
                if let Some((_, cancel_tx)) = projectors.remove(&new_id) {
                    let _ = cancel_tx.send(true);
                }
            }
        }
        let old_was_current = old_id.is_some() && current.as_deref() == old_id;
        if make_current || old_was_current || current.is_none() {
            *current = Some(new_id);
        }
    }

    /// Atomically claim the empty-API bootstrap slot for a legacy v1 runner
    /// publisher. Succeeds only when the registry is empty and `session_id` has
    /// not been retired (replaced, deleted, retired, or rekeyed away).
    pub(crate) fn try_claim_initial_bootstrap_session(
        &self,
        session_id: String,
        ctx: Arc<LiveSessionContext>,
    ) -> bool {
        let mut map = self
            .live_sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !map.is_empty() {
            return false;
        }
        let mut current = self
            .current_session_id
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let retired = self
            .retired_session_ids
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if retired.contains(&session_id) {
            return false;
        }
        drop(retired);
        let mut cache = self
            .session_router_cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.remove(&session_id);
        map.insert(session_id.clone(), ctx);
        if current.is_none() {
            *current = Some(session_id);
        }
        true
    }

    /// Insert or replace a live session context in the registry.
    #[allow(dead_code)]
    pub(crate) fn insert_live_session(
        &self,
        session_id: String,
        ctx: Arc<LiveSessionContext>,
        make_current: bool,
    ) {
        self.register_or_rekey_live_session(None, session_id, ctx, make_current);
    }

    /// Remove a live session from the registry, record its ID as retired, cancel
    /// its projector, evict its cached router, and update `current_session_id`
    /// if it pointed to the removed session.
    pub(crate) fn remove_live_session(&self, session_id: &str) -> Option<Arc<LiveSessionContext>> {
        let mut map = self
            .live_sessions
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut current = self
            .current_session_id
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut retired = self
            .retired_session_ids
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut cache = self
            .session_router_cache
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut projectors = self
            .live_session_projectors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        retired.insert(session_id.to_string());
        cache.remove(session_id);
        if let Some((_, cancel_tx)) = projectors.remove(session_id) {
            let _ = cancel_tx.send(true);
        }
        let removed = map.remove(session_id);
        if removed.is_some() && current.as_deref() == Some(session_id) {
            // Fall back to another remaining session or None.
            *current = map.keys().next().cloned();
        }
        removed
    }

    /// Snapshot all registered `(session_id, LiveSessionContext)` pairs without holding locks across `.await`.
    pub(crate) fn all_live_sessions(&self) -> Vec<(String, Arc<LiveSessionContext>)> {
        self.live_sessions
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(id, ctx)| (id.clone(), ctx.clone()))
            .collect()
    }

    /// Ensure at most one background accepted-run projector is running for `session_id`
    /// bound to `ctx.context_id`. If an existing projector is bound to a different
    /// context, cancel it first before spawning a replacement bound to `ctx`.
    pub(crate) fn ensure_session_projector(
        &self,
        session_id: String,
        ctx: Arc<LiveSessionContext>,
    ) {
        let already_running = {
            let mut projectors = self
                .live_session_projectors
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match projectors.get(&session_id) {
                Some((existing_ctx_id, tx))
                    if *existing_ctx_id == ctx.context_id && !*tx.borrow() =>
                {
                    true
                }
                Some(_) => {
                    if let Some((_, previous)) = projectors.remove(&session_id) {
                        let _ = previous.send(true);
                    }
                    false
                }
                None => false,
            }
        };
        if !already_running {
            let session_state = self.with_live_session(ctx);
            crate::live_accepted_projection::spawn_for_session(session_state, session_id);
        }
    }

    /// Register a cancellation sender for a per-session projector, cancelling any prior one for the same ID.
    pub(crate) fn register_session_projector(
        &self,
        session_id: String,
        context_id: u64,
        cancel_tx: watch::Sender<bool>,
    ) {
        let mut projectors = self
            .live_session_projectors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, previous)) = projectors.insert(session_id, (context_id, cancel_tx)) {
            let _ = previous.send(true);
        }
    }

    /// Cancel and remove a per-session projector if one is running.
    pub(crate) fn cancel_session_projector(&self, session_id: &str) {
        let mut projectors = self
            .live_session_projectors
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((_, cancel_tx)) = projectors.remove(session_id) {
            let _ = cancel_tx.send(true);
        }
    }
}

/// Immutable identity captured before an async current-workspace operation.
///
/// Legacy `/sessions/current` routes still expose a session-scoped adapter, so
/// this pilot uses the durable session/run identity rather than pretending the
/// mutable `current` pointer is a project context.  A handler must validate it
/// again immediately before it reads or publishes state after an await.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CurrentLiveRequestContext {
    pub session_id: String,
    pub run_id: Option<String>,
    pub session_epoch: u64,
    pub request_scope_epoch: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HysteresisBookmarkStageStore {
    pub revision: u64,
    pub bookmarks: BTreeMap<String, HysteresisBookmarkSchema>,
}

#[derive(Debug, Clone)]
pub(crate) struct CurrentLiveRealtimeEvent {
    pub seq: u64,
    pub json: String,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct CurrentLiveRealtimeBeforeSendHook {
    pub admitted: Arc<tokio::sync::Notify>,
    pub resume: Arc<tokio::sync::Notify>,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct BeforeSceneCommitHook {
    pub target_session_id: String,
    pub entered: Arc<tokio::sync::Notify>,
    pub resume: Arc<tokio::sync::Notify>,
    pub fail_with_message: Option<String>,
}

#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct BeforeGeneratedScriptRefreshCommitHook {
    pub entered: Arc<tokio::sync::Notify>,
    pub resume: Arc<tokio::sync::Notify>,
}

#[derive(Debug, Clone)]
pub(crate) struct CurrentLiveRealtimePendingBatch {
    pub session_id: String,
    pub run_id: Option<String>,
    pub changes: Vec<RealtimeResourceChange>,
    pub window_ms: u32,
}

#[derive(Debug, Serialize)]
pub(crate) struct HealthResponse {
    pub status: &'static str,
    pub service: &'static str,
}

#[derive(Debug, Serialize)]
pub(crate) struct VisionResponse {
    pub north_star: &'static str,
    pub modes: [&'static str; 3],
    pub runtime_spine: &'static str,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct GpuTelemetryDevice {
    pub index: u32,
    pub name: String,
    pub utilization_gpu_percent: f64,
    pub utilization_memory_percent: f64,
    pub memory_used_mb: f64,
    pub memory_total_mb: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct GpuTelemetryResponse {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub sample_time_unix_ms: u128,
    pub devices: Vec<GpuTelemetryDevice>,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct CpuTelemetryResponse {
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub sample_time_unix_ms: u128,
    pub logical_cpus: u32,
    pub utilization_cpu_percent: f64,
    pub process_cpu_percent: f64,
    pub memory_used_mb: f64,
    pub memory_total_mb: f64,
    pub process_rss_mb: f64,
    pub process_threads: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_average_1m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_average_5m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_average_15m: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct SessionManifest {
    pub session_id: String,
    pub run_id: String,
    pub status: String,
    pub interactive_session_requested: bool,
    pub script_path: String,
    pub problem_name: String,
    pub requested_backend: String,
    #[serde(default)]
    pub explicit_selection: bool,
    #[serde(default = "default_auto")]
    pub authored_requested_device: String,
    #[serde(default = "default_auto")]
    pub requested_device: String,
    #[serde(default = "default_double")]
    pub requested_precision: String,
    #[serde(default = "default_strict")]
    pub requested_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_cpu_threads: Option<u32>,
    pub execution_mode: String,
    pub precision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_device: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_precision: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_runtime_family: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_engine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_cpu_threads: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_fallback: Option<fullmag_runner::ResolvedFallback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_crossover_decision: Option<fullmag_runner::FemCrossoverDecision>,
    #[serde(default)]
    pub session_dir: String,
    pub artifact_dir: String,
    pub started_at_unix_ms: u128,
    pub finished_at_unix_ms: u128,
    pub plan_summary: serde_json::Value,
}

fn default_auto() -> String {
    "auto".to_string()
}

fn default_double() -> String {
    "double".to_string()
}

fn default_strict() -> String {
    "strict".to_string()
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct RunManifest {
    pub run_id: String,
    pub session_id: String,
    pub status: String,
    pub total_steps: usize,
    pub final_time: Option<f64>,
    pub final_e_ex: Option<f64>,
    pub final_e_demag: Option<f64>,
    pub final_e_ext: Option<f64>,
    #[serde(default)]
    pub final_e_ani: Option<f64>,
    #[serde(default)]
    pub final_e_dmi: Option<f64>,
    #[serde(default)]
    pub final_e_rotated_dmi: Option<f64>,
    pub final_e_total: Option<f64>,
    pub artifact_dir: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct ArtifactEntry {
    pub path: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_owned_provenance: Option<RegionOwnedArtifactProvenance>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ToSchema)]
pub(crate) struct ArtifactResource {
    pub path: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_autosave: Option<StageAutosaveArtifactMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region_owned_provenance: Option<RegionOwnedArtifactProvenance>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ToSchema)]
pub(crate) struct StageAutosaveArtifactMetadata {
    pub schema_version: String,
    pub target: String,
    pub format: String,
    pub layout: String,
    pub resource_path: String,
    pub download_path: Option<String>,
    pub stages: Vec<StageAutosaveArtifactStageMetadata>,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ToSchema)]
pub(crate) struct StageAutosaveArtifactStageMetadata {
    pub stage_id: String,
    pub stage_index: u64,
    pub resource_path: String,
    pub download_path: Option<String>,
    pub status: String,
    pub complete: bool,
    pub table_quantities: Vec<String>,
    pub field_quantities: Vec<String>,
    pub table_sample_count: u64,
    pub field_sample_count: u64,
}

impl From<ArtifactEntry> for ArtifactResource {
    fn from(entry: ArtifactEntry) -> Self {
        Self {
            path: entry.path,
            kind: entry.kind,
            stage_autosave: None,
            region_owned_provenance: entry.region_owned_provenance,
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, ToSchema)]
pub(crate) struct RegionOwnedArtifactProvenance {
    pub scene_revision: u64,
    pub region_topology_revision: u64,
    pub region_membership_revision: u64,
    pub region_coefficients_revision: u64,
    pub region_initial_state_revision: u64,
    pub authored_region_count: u64,
    pub material_parameter_field_count: u64,
    pub coupling_count: u64,
    pub blocked_diagnostic_count: u64,
    pub deferred_diagnostic_count: u64,
}

pub(crate) fn region_owned_artifact_provenance(
    snapshot: &SessionStateResponse,
) -> Option<RegionOwnedArtifactProvenance> {
    let scene = snapshot.scene_document.as_ref()?;
    let authored_region_count = scene
        .objects
        .iter()
        .map(|object| object.regions.len() as u64)
        .sum::<u64>();
    let material_parameter_field_count = scene
        .objects
        .iter()
        .map(|object| object.material_parameter_fields.len() as u64)
        .sum::<u64>();
    let coupling_count = scene.couplings.len() as u64;
    if authored_region_count == 0 && material_parameter_field_count == 0 && coupling_count == 0 {
        return None;
    }

    let mut blocked_diagnostic_count = 0;
    let mut deferred_diagnostic_count = 0;
    for object in &scene.objects {
        for region in &object.regions {
            deferred_diagnostic_count += 1;
            if region.mesh_policy.is_some() {
                blocked_diagnostic_count += 1;
            }
            let region_has_material_parameter_field = object
                .material_parameter_fields
                .iter()
                .any(|field| field.region_id.as_deref() == Some(&region.region_id));
            if !region.material_overrides.is_empty() || region_has_material_parameter_field {
                blocked_diagnostic_count += 1;
            }
            if matches!(
                region.realization_policy,
                fullmag_authoring::SceneRegionRealizationPolicy::Conformal
                    | fullmag_authoring::SceneRegionRealizationPolicy::Project
            ) {
                blocked_diagnostic_count += 1;
            }
        }
    }

    Some(RegionOwnedArtifactProvenance {
        scene_revision: scene.revision,
        region_topology_revision: snapshot.region_realization_revisions.topology,
        region_membership_revision: snapshot.region_realization_revisions.membership,
        region_coefficients_revision: snapshot.region_realization_revisions.coefficients,
        region_initial_state_revision: snapshot.region_realization_revisions.initial_state,
        authored_region_count,
        material_parameter_field_count,
        coupling_count,
        blocked_diagnostic_count,
        deferred_diagnostic_count,
    })
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
pub(crate) struct ArtifactFileQuery {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct EigenModeQuery {
    pub index: u32,
    /// Optional k-sample index for multi-k (path) solves.
    /// When omitted, the legacy single-sample path is used.
    pub sample_index: Option<u32>,
}

#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EigenDispersionRow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_id: Option<String>,
    pub mode_index: u32,
    pub kx: f64,
    pub ky: f64,
    pub kz: f64,
    pub frequency_hz: f64,
    pub angular_frequency_rad_per_s: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_available: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode_field_resource_key: Option<String>,
}

#[derive(Debug, Serialize, Clone)]
pub(crate) struct EigenDispersionResponse {
    pub csv_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_metadata: Option<Value>,
    pub rows: Vec<EigenDispersionRow>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[allow(non_snake_case)]
pub(crate) struct ScalarRow {
    #[serde(default = "fullmag_quantities::StepDataKind::legacy_unclassified")]
    pub kind: fullmag_quantities::StepDataKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_progress: Option<fullmag_quantities::SolverProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation_frame: Option<crate::schemas::common::AcceptedObservationFrameRef>,
    pub step: u64,
    pub time: f64,
    pub solver_dt: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_estimate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_error: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dt_suggested: Option<f64>,
    #[serde(default)]
    pub rejected_attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pseudo_time_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_runtime_s: Option<f64>,
    pub mx: f64,
    pub my: f64,
    pub mz: f64,
    pub e_ex: f64,
    pub e_demag: f64,
    pub e_ext: f64,
    #[serde(default)]
    pub e_ani: f64,
    #[serde(default)]
    pub e_dmi: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_rotated_dmi: Option<f64>,
    pub e_total: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_spin_torque: Option<fullmag_runner::DirectSpinTorqueSample>,
    pub max_dm_dt: f64,
    pub max_h_eff: f64,
    pub max_h_demag: f64,
    #[serde(default)]
    pub max_torque_Apm: f64,
    #[serde(default)]
    pub max_torque_T: f64,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub per_object_scalars: HashMap<String, HashMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub table_expressions: Vec<String>,
    /// Explicit scalar metric keys left at `0.0` because the producing solver
    /// did not measure them (propagated from `StepStats::unmeasured_scalars`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unmeasured_scalars: std::collections::BTreeSet<String>,
}

impl ScalarRow {
    pub(crate) fn from_accepted_stats(stats: &fullmag_runner::StepStats) -> Self {
        Self {
            kind: stats.kind.clone(),
            solver_progress: stats.solver_progress.clone(),
            observation_frame: None,
            step: stats.step,
            time: stats.time,
            solver_dt: stats.dt,
            error_estimate: stats.error_estimate,
            max_error: stats.max_error,
            dt_suggested: stats.dt_suggested,
            rejected_attempts: stats.rejected_attempts,
            pseudo_time_s: stats.pseudo_time_s,
            active_runtime_s: None,
            mx: stats.mx,
            my: stats.my,
            mz: stats.mz,
            e_ex: stats.e_ex,
            e_demag: stats.e_demag,
            e_ext: stats.e_ext,
            e_ani: stats.e_ani,
            e_dmi: stats.e_dmi,
            e_rotated_dmi: if stats.unmeasured_scalars.contains("e_rotated_dmi") {
                None
            } else {
                Some(stats.e_rotated_dmi)
            },
            e_total: stats.e_total,
            direct_spin_torque: stats.direct_spin_torque,
            max_dm_dt: stats.max_dm_dt,
            max_h_eff: stats.max_h_eff,
            max_h_demag: stats.max_h_demag,
            max_torque_Apm: stats.max_torque_Apm,
            max_torque_T: stats.max_torque_T,
            per_object_scalars: stats.per_object_scalars.clone(),
            table_expressions: Vec::new(),
            unmeasured_scalars: stats.unmeasured_scalars.clone(),
        }
    }

    pub(crate) fn validate_record_kind(&self) -> Result<(), &'static str> {
        self.kind
            .validate_solver_progress(self.solver_progress.as_ref())?;
        if self.kind.is_solver_progress() {
            return Err("solver progress cannot be admitted as a physical scalar row");
        }
        Ok(())
    }

    pub(crate) fn is_physical_observation(&self) -> bool {
        self.kind.is_physical_observation() && self.validate_record_kind().is_ok()
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct LiveState {
    pub status: String,
    pub updated_at_unix_ms: u128,
    pub latest_step: StepUpdateView,
}

#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct EngineLogEntry {
    pub timestamp_unix_ms: u128,
    pub level: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
#[allow(non_snake_case)]
pub(crate) struct StepUpdateView {
    #[serde(default = "fullmag_quantities::StepDataKind::legacy_unclassified")]
    pub kind: fullmag_quantities::StepDataKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_progress: Option<fullmag_quantities::SolverProgress>,
    pub step: u64,
    pub time: f64,
    pub dt: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pseudo_time_s: Option<f64>,
    pub e_ex: f64,
    pub e_demag: f64,
    pub e_ext: f64,
    #[serde(default)]
    pub e_ani: f64,
    #[serde(default)]
    pub e_dmi: f64,
    #[serde(default, alias = "E_rotated_dmi")]
    pub e_rotated_dmi: f64,
    pub e_total: f64,
    pub max_dm_dt: f64,
    pub max_h_eff: f64,
    #[serde(default)]
    pub max_h_demag: f64,
    #[serde(default)]
    pub max_torque_Apm: f64,
    #[serde(default)]
    pub max_torque_all_Apm: f64,
    #[serde(default)]
    pub max_torque_T: f64,
    #[serde(default)]
    pub frozen_reference_max_drift: f64,
    #[serde(default)]
    pub active_dof_count: u64,
    #[serde(default)]
    pub frozen_dof_count: u64,
    #[serde(default)]
    pub free_dof_count: u64,
    pub wall_time_ns: u64,
    pub grid: [u32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fem_mesh_generation_id: Option<String>,
    /// Transitional input-only compatibility for legacy publishers.
    /// Ingestion promotes this payload to the top-level stage mesh resource;
    /// API responses never serialize it back into a step frame.
    #[serde(default, skip_serializing)]
    pub fem_mesh: Option<FemMeshPayload>,
    /// **Deprecated (Q16):** Spatial data now flows through `latest_fields`.
    /// Retained for backwards-compatible imports / load_state only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub magnetization: Option<Vec<f64>>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub per_object_scalars: HashMap<String, HashMap<String, f64>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_materialization_states: Vec<fullmag_runner::LiveFieldMaterializationStatus>,
    /// **Deprecated (Q17):** Never serialized to the frontend
    /// (`#[serde(skip_serializing)]`). Internal-only cache for preview
    /// rebuild; will be removed once preview pipeline is fully quantities-based.
    #[serde(skip_serializing)]
    pub preview_field: Option<LivePreviewField>,
    pub finished: bool,
}

impl StepUpdateView {
    pub(crate) fn validate_record_kind(&self) -> Result<(), &'static str> {
        self.kind
            .validate_solver_progress(self.solver_progress.as_ref())?;
        if self.kind.is_solver_progress()
            && (!self.per_object_scalars.is_empty()
                || self.magnetization.is_some()
                || self.preview_field.is_some()
                || !self.field_materialization_states.is_empty())
        {
            return Err("solver progress cannot include physical quantity payloads");
        }
        Ok(())
    }

    pub(crate) fn is_physical_observation(&self) -> bool {
        self.kind.is_physical_observation() && self.validate_record_kind().is_ok()
    }

    #[cfg(test)]
    pub(crate) fn is_solver_progress(&self) -> bool {
        self.kind.is_solver_progress() && self.validate_record_kind().is_ok()
    }
}

impl StepUpdateView {
    /// Convert to the canonical V2 wire format.
    ///
    /// Maps the flat scalar fields to `GlobalQuantityRow` and wraps any
    /// magnetization/preview data as `LiveQuantityFrame`s so the frontend
    /// can consume a single unified representation.
    #[cfg(test)]
    pub(crate) fn to_step_update_v2(&self) -> fullmag_quantities::StepUpdateV2 {
        use fullmag_quantities::{
            GlobalQuantityRow, LiveQuantityFrame, StepDiagnostics, StepUpdateV2,
        };

        let diagnostics = StepDiagnostics {
            kind: self.kind.clone(),
            solver_progress: self.solver_progress.clone(),
            step: self.step,
            time: self.time,
            dt: self.dt,
            wall_time_ns: self.wall_time_ns,
            max_torque_all_Apm: self.max_torque_all_Apm,
            frozen_reference_max_drift: self.frozen_reference_max_drift,
            active_dof_count: self.active_dof_count,
            frozen_dof_count: self.frozen_dof_count,
            free_dof_count: self.free_dof_count,
            ..Default::default()
        };

        let scalars = GlobalQuantityRow {
            kind: self.kind.clone(),
            step: self.step,
            time: self.time,
            e_ex: self.e_ex,
            e_demag: self.e_demag,
            e_ext: self.e_ext,
            e_ani: self.e_ani,
            e_dmi: self.e_dmi,
            e_rotated_dmi: self.e_rotated_dmi,
            e_total: self.e_total,
            max_dm_dt: self.max_dm_dt,
            max_h_eff: self.max_h_eff,
            max_h_demag: self.max_h_demag,
            max_torque_Apm: self.max_torque_Apm,
            max_torque_T: self.max_torque_T,
            per_object_scalars: self.per_object_scalars.clone(),
            ..Default::default()
        };

        let mut frames = Vec::new();
        if let Some(ref mag) = self.magnetization {
            frames.push(LiveQuantityFrame {
                quantity_id: "m".to_string(),
                unit: fullmag_quantities::quantity_unit("m").to_string(),
                grid: self.grid,
                n_comp: fullmag_quantities::quantity_spec("m")
                    .map(|spec| spec.n_comp)
                    .unwrap_or(3),
                values: mag.clone(),
                active_mask: None,
                provenance: None,
                spatial_kind: None,
                quantity_domain: None,
                layout: None,
            });
        }

        let update = StepUpdateV2 {
            diagnostics,
            scalars,
            frames,
            finished: self.finished,
        };
        update
            .validate()
            .expect("coherent API step view should convert to V2");
        update
    }
}

/// Identity of one accepted worker attempt's live observation. The worker
/// sequence is intentionally excluded: progress-only header revisions do not
/// create a new physical scalar sample.
pub(crate) use crate::schemas::scalars::ScalarSeriesIdentity as AcceptedLiveScalarIdentity;

impl AcceptedLiveScalarIdentity {
    pub(crate) fn from_header(
        header: &crate::accepted_study_worker::AcceptedLiveObservationHeader,
    ) -> Self {
        Self {
            run_id: header.run_id.clone(),
            task_id: header.task_id.clone(),
            step_id: header.step_id.clone(),
            case_id: crate::accepted_study_worker::DEFAULT_ACCEPTED_CASE_ID.into(),
            attempt_id: header.attempt_id.clone(),
            ownership_epoch: header.ownership_epoch,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CurrentScalarSeries {
    pub identity: AcceptedLiveScalarIdentity,
    /// Mirrors the current buffer, including replacement of an equal-step row.
    pub row_revisions: Vec<u64>,
}

/// Process-local scalar pins. Public reads expose the verified source and
/// series independently of transient worker header availability.
#[derive(Debug, Clone, Default)]
pub(crate) struct CurrentScalarSourceState {
    pub public_source: Option<crate::schemas::scalars::ScalarObservationSource>,
    /// Identity of the worker source from which the current physical scalar row
    /// was published, with the scalar revision bound by public_source.
    pub accepted_live_identity: Option<AcceptedLiveScalarIdentity>,
    /// Most recent active accepted header identity. None means the projector
    /// cannot currently authenticate a live worker observation.
    pub active_live_identity: Option<AcceptedLiveScalarIdentity>,
    pub series: Option<CurrentScalarSeries>,
}

/// O(1) physical-observation availability cache maintained alongside
/// `SessionStateResponse::scalar_rows` across publish, clear, restore, and
/// stage transitions so observer reads never scan `scalar_rows` under the
/// snapshot read lock (R10).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PhysicalScalarAvailabilityCache {
    pub observed_len: usize,
    pub observed_revision: u64,
    pub physical_count: usize,
}

#[derive(Debug, Serialize, Clone)]
pub(crate) struct SessionStateResponse {
    pub session_protocol_version: String,
    pub capability_profile_version: String,
    pub session: SessionManifest,
    pub run: Option<RunManifest>,
    pub live_state: Option<LiveState>,
    #[serde(skip, default)]
    pub coupled_checkpoint: Option<Value>,
    pub runtime_status: RuntimeStatusView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<BackendCapabilities>,
    pub metadata: Option<crate::shared_json::SharedJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_workspace: Option<crate::shared_json::SharedJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_execution: Option<StageExecutionState>,
    /// Process-local proof from the accepted catalog, scoped to its immutable run.
    #[serde(skip)]
    pub preclaim_cancelled_run_id: Option<String>,
    #[serde(skip_serializing)]
    pub simulation_preparation: Option<SimulationPreparationSnapshot>,
    /// Importer-issued geometry evidence; never serialized or accepted from a publisher.
    #[serde(skip)]
    pub imported_antenna_mesh_proof: Option<crate::session_persistence::antenna_mesh_import::ImportedAntennaMeshProof>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_document: Option<SceneDocument>,
    pub scalar_rows: Vec<ScalarRow>,
    /// O(1) physical-observation count cache synchronized on publish/clear/restore.
    #[serde(skip, default)]
    pub physical_scalar_cache: Option<PhysicalScalarAvailabilityCache>,
    /// Process-local source binding; never inferred by read handlers or
    /// deserialized from imported snapshots.
    #[serde(skip)]
    pub latest_scalar_source: Option<CurrentScalarSourceState>,
    /// Process-local accepted-projection evidence (verified FEM solver profile
    /// provenance, attempt execution proof, canonical launcher override, and
    /// active preflight limit approval). Never serialized or accepted from JSON.
    #[serde(skip, default)]
    pub accepted_projection_evidence: AcceptedProjectionEvidence,
    pub engine_log: Vec<EngineLogEntry>,
    pub solver_profile: SolverProfileResource,
    pub quantities: Vec<QuantityDescriptor>,
    pub fem_mesh: Option<crate::shared_mesh::SharedFemMesh>,
    pub latest_fields: LatestFields,
    /// Exact accepted-frame publication bindings. These are produced together
    /// with field/scalar acceptance and must never be reconstructed by a read handler.
    #[serde(skip, default)]
    pub field_publication_bundles: BTreeMap<String, crate::schemas::common::FieldPublicationBundle>,
    /// Authority issued by the Live preparation publisher for this process.
    #[serde(skip)]
    pub authored_initial_state: Option<crate::live_authored_initial_state::AuthoredInitialStatePublication>,
    /// Scoped reset receipt and pending publication for this live owner.
    #[serde(skip)]
    pub magnetization_applies: crate::live_authored_initial_state::MagnetizationApplyState,
    #[serde(skip_serializing, default)]
    pub preview_cache: CachedPreviewFields,
    pub artifacts: Vec<ArtifactEntry>,
    pub display_selection: CurrentDisplaySelection,
    pub preview_config: CurrentPreviewConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<PreviewState>,
    #[serde(skip_serializing, default)]
    pub builder_adapter: Option<ScriptBuilderState>,
    /// Monotonic state version counter.  Bumped on every publish.
    #[serde(skip)]
    pub state_version: u64,
    /// Monotonic revision for scalar history. Bumped when a scalar row is appended
    /// or the latest scalar row is replaced.
    #[serde(skip)]
    pub scalar_revision: u64,
    /// Revision for mesh config/report/topology/capabilities resources.
    #[serde(skip)]
    pub mesh_revision: u64,
    /// Revision for mesh build lifecycle resources.
    #[serde(skip)]
    pub mesh_build_revision: u64,
    /// Revision for field catalog availability/resource family.
    #[serde(skip)]
    pub field_catalog_revision: u64,
    /// Revision for field sample resources.
    #[serde(skip)]
    pub field_samples_revision: u64,
    /// Per-quantity revisions used by data/fields freshness validators.
    #[serde(skip, default)]
    pub field_quantity_revisions: BTreeMap<String, u64>,
    /// Last accepted complete terminal field generation from the internal
    /// runner bridge. It is internal state, not a browser resource payload.
    #[serde(skip, default)]
    pub accepted_terminal_field_generation: Option<CurrentLiveFieldGeneration>,
    /// Remesh events already consumed by this publisher/session incarnation.
    #[serde(skip, default)]
    pub accepted_mesh_reinitializations: std::collections::BTreeSet<String>,
    /// Highest accepted terminal generation per run. Retained durably so a
    /// restarted bridge can begin a new run at sequence 1 without admitting a
    /// delayed terminal frame from an earlier run.
    #[serde(skip, default)]
    pub terminal_field_generations: BTreeMap<String, u64>,
    /// Revision for simulation stage execution state.
    #[serde(skip)]
    pub stage_execution_revision: u64,
    /// Revision for the internal simulation preparation snapshot.
    #[serde(skip)]
    pub simulation_preparation_revision: u64,
    /// Independent region-realization product revisions; scene revision is not a substitute.
    #[serde(skip)]
    pub region_realization_revisions: fullmag_authoring::RegionRealizationRevisions,
    /// Server-owned applied script snapshot (`S2_applied`, ADR 0091).
    #[serde(skip, default)]
    pub applied_script: Option<AppliedScriptSnapshot>,
    /// Bounded ring buffer of the latest 32 committed `SceneDocument` revisions
    /// used for server-side `SCENE_AHEAD` diffing and paired undo/redo restore.
    #[serde(skip, default)]
    pub scene_history: VecDeque<SceneDocument>,
    /// Bounded ring buffer of paired historical script snapshots (cap 32)
    /// for atomic non-executing `POST /model/script/restore`.
    #[serde(skip, default)]
    pub script_restore_history: VecDeque<PairedScriptRestoreSnapshot>,
    /// Monotonic authoring script revision owned by the active session (`S2_applied`
    /// and disk-sync state, ADR 0091).
    #[serde(skip, default)]
    pub script_revision: u64,
    /// Monotonic revision of user-managed files in this session's dedicated `session_dir`.
    #[serde(skip, default)]
    pub session_files_revision: u64,
    /// Server-owned opaque active file binding identity (canonical path-key hash)
    /// used for R3 consent pinning without exposing renderer-controlled paths.
    #[serde(skip, default)]
    pub script_binding_id: String,
    /// Monotonic binding revision bumped whenever the active session's bound
    /// script file identity changes.
    #[serde(skip, default)]
    pub binding_revision: u64,
}

/// Maximum number of recent `SceneDocument` / paired script snapshots kept in
/// memory for surgical `SCENE_AHEAD` diffing and atomic paired undo/redo.
pub(crate) const SCENE_HISTORY_CAPACITY: usize = 32;

/// Process-local provenance for an accepted `SolverProfileResource` loaded by
/// `accepted_solver_profile::load_verified_projection` (which enforces
/// `sample.trace.is_none()` on FEM step profiles while verifying exact
/// `WorkerExecutionReceiptIdentity` against the durable catalog & journal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcceptedSolverProfileProvenance {
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub stage_sequence: u64,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub profile_content_sha256: String,
}

/// Concrete executed lane proven by validated worker runtime evidence
/// (`validate_accepted_state_execution_provenance` on terminal
/// `MagnetizationState` or validated `running_runtime_capabilities` on a
/// physical live observation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcceptedExecutedLaneProof {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
    pub engine_id: String,
    pub device_identity: Option<String>,
}

/// Process-local attempt-bound execution proof published by
/// `live_accepted_projection` (never deserialized from untrusted JSON or
/// inferred from planner resolution alone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AcceptedExecutionProof {
    pub run_id: String,
    pub task_id: String,
    pub step_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub solve_started: bool,
    pub executed_lane: Option<AcceptedExecutedLaneProof>,
    pub proof_source: String,
}

/// Process-local provenance for canonical `runtime_device_override`
/// (`source == "managed_launcher"`) on the accepted study catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LauncherDeviceOverrideProvenance {
    pub overridden: bool,
    pub device: Option<String>,
    pub source: Option<String>,
}

/// Process-local projection of an active preflight resource-limit confirmation
/// gate pinned to one attempt (defined in `resource_limit_approval` so
/// worker-only test roots stay decoupled from `crate::types`).
pub(crate) use crate::resource_limit_approval::ActiveLimitApprovalState;

/// Process-local evidence bundle maintained by `live_accepted_projection` and
/// cleared/replaced on session transitions. Never serialized into public JSON
/// or OpenAPI payloads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AcceptedProjectionEvidence {
    pub solver_profile_provenance: Option<AcceptedSolverProfileProvenance>,
    pub execution_proof: Option<AcceptedExecutionProof>,
    pub launcher_device_override: Option<LauncherDeviceOverrideProvenance>,
    pub active_limit_approval: Option<ActiveLimitApprovalState>,
}

/// Server-owned disk write policy governing `POST /v2/sessions/current/model/script/save`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiskWritePolicy {
    Direct,
    #[default]
    ExplicitSaveOnly,
    ExportCopyOnly,
    HostDialogRequired,
}

/// Server-owned applied script snapshot (`S2_applied`, ADR 0091).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct AppliedScriptSnapshot {
    pub source: String,
    pub source_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_sha256_at_apply: Option<String>,
    pub scene_revision: u64,
    #[serde(default)]
    pub bindings: Vec<fullmag_script_cst::ScriptEntityBinding>,
    #[serde(default)]
    pub runtime_trace: Vec<fullmag_script_cst::RuntimeCallSite>,
    #[serde(default)]
    pub unpatched_scene_drift: bool,
    #[serde(default)]
    pub dependency_fingerprints: BTreeMap<String, String>,
    /// `true` when this snapshot was synthesized purely by Fullmag from the
    /// canonical `SceneDocument` (starter template, canonical re-render, or
    /// canonical sync) rather than explicitly edited/applied by the user.
    #[serde(default)]
    pub generated_canonical: bool,
    /// Canonical SHA-256 of the `SceneDocument` this `generated_canonical`
    /// snapshot was synthesized or committed against, so `GET /model/script`
    /// and `.fms` export can tell whether `S2_applied` already matches the live
    /// scene without re-rendering or re-bumping `script_revision`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_scene_sha256: Option<String>,
}

/// Complete server-owned historical snapshot for atomic non-executing
/// `POST /v2/sessions/current/model/script/restore` (ADR 0091).
/// Stores the full verified `(scene_document, applied_script, binding)` tuple so
/// `/restore` never synthesizes client-supplied `(scene A, script B)` pairs, never
/// discards `runtime_trace`, and never inherits superseded `dependency_fingerprints`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct PairedScriptRestoreSnapshot {
    pub scene_revision: u64,
    pub script_revision: u64,
    pub scene_document: SceneDocument,
    pub applied_script: AppliedScriptSnapshot,
    pub script_binding_id: String,
    pub binding_revision: u64,
}

impl SessionStateResponse {
    /// Clear `scalar_rows` and reset the O(1) physical-observation cache after
    /// updating `scalar_revision`.
    pub(crate) fn clear_scalar_rows_with_cache(&mut self) {
        self.scalar_rows.clear();
        self.physical_scalar_cache = Some(PhysicalScalarAvailabilityCache {
            observed_len: 0,
            observed_revision: self.scalar_revision,
            physical_count: 0,
        });
    }

    /// Recompute the O(1) physical-observation count once on bulk restore/load
    /// outside hot read paths.
    pub(crate) fn sync_physical_scalar_cache(&mut self) {
        let physical_count = self
            .scalar_rows
            .iter()
            .filter(|row| row.is_physical_observation())
            .count();
        self.physical_scalar_cache = Some(PhysicalScalarAvailabilityCache {
            observed_len: self.scalar_rows.len(),
            observed_revision: self.scalar_revision,
            physical_count,
        });
    }

    /// Upsert one scalar row at the tail, advance `scalar_revision` on change,
    /// and maintain the O(1) physical-observation count delta atomically (R10).
    pub(crate) fn upsert_scalar_row_with_cache(&mut self, row: ScalarRow) -> bool {
        let prev_len = self.scalar_rows.len();
        let prev_revision = self.scalar_revision;
        let replaced_was_physical = self
            .scalar_rows
            .last()
            .filter(|last| last.step == row.step)
            .map(|last| last.is_physical_observation());
        let new_is_physical = row.is_physical_observation();
        if crate::session::upsert_scalar_row(&mut self.scalar_rows, row) {
            self.scalar_revision = self.scalar_revision.wrapping_add(1).max(1);
            self.record_scalar_row_upsert_delta(
                prev_len,
                prev_revision,
                replaced_was_physical,
                new_is_physical,
            );
            true
        } else {
            false
        }
    }

    /// Update the O(1) physical-observation count after `upsert_scalar_row`
    /// mutates `scalar_rows` and advances `scalar_revision`.
    pub(crate) fn record_scalar_row_upsert_delta(
        &mut self,
        prev_len: usize,
        prev_revision: u64,
        replaced_was_physical: Option<bool>,
        new_is_physical: bool,
    ) {
        if let Some(cache) = self.physical_scalar_cache {
            if cache.observed_len == prev_len && cache.observed_revision == prev_revision {
                let mut count = cache.physical_count;
                if replaced_was_physical == Some(true) {
                    count = count.saturating_sub(1);
                }
                if new_is_physical {
                    count = count.saturating_add(1);
                }
                self.physical_scalar_cache = Some(PhysicalScalarAvailabilityCache {
                    observed_len: self.scalar_rows.len(),
                    observed_revision: self.scalar_revision,
                    physical_count: count,
                });
                return;
            }
        }
        self.sync_physical_scalar_cache();
    }

    /// Strictly O(1) check for current physical scalar availability under a
    /// brief snapshot read lock (never scans `scalar_rows`).
    ///
    /// Aligned with `agent_control::results::evaluate_scalar_lineage`: rejects
    /// stale prior-stage series retained across stage A -> B transitions (even
    /// while `active_live_identity` or `active_stage_index` already moved to
    /// stage B) and rejects mismatched `public_source`/`accepted_live_identity`/
    /// `series` lineage so `fm_get_session.sources.scalars_present` agrees with
    /// `fm_get_results`.
    pub(crate) fn has_physical_scalar_observation_o1(&self) -> bool {
        if self.scalar_rows.is_empty() {
            return false;
        }
        let has_physical = if let Some(cache) = self.physical_scalar_cache {
            if cache.observed_len == self.scalar_rows.len()
                && cache.observed_revision == self.scalar_revision
            {
                cache.physical_count > 0
            } else {
                self.scalar_rows
                    .last()
                    .is_some_and(|row| row.is_physical_observation())
            }
        } else {
            self.scalar_rows
                .last()
                .is_some_and(|row| row.is_physical_observation())
        };
        if !has_physical {
            return false;
        }

        let Some(source) = self.latest_scalar_source.as_ref() else {
            return true;
        };

        let current_run_id = self
            .run
            .as_ref()
            .map(|r| r.run_id.trim())
            .filter(|id| !id.is_empty());

        let active_non_terminal_stage = self.stage_execution.as_ref().and_then(|se| {
            let idx = se.active_stage_index?;
            let record = se.stages.get(idx)?;
            if matches!(
                record.status,
                StageLifecycleState::Completed
                    | StageLifecycleState::Cancelled
                    | StageLifecycleState::Stopped
                    | StageLifecycleState::Failed
                    | StageLifecycleState::Skipped
            ) {
                return None;
            }
            Some(
                record
                    .stage_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("stage-{idx:03}")),
            )
        });

        let is_confirmed_terminal = self.run.as_ref().is_some_and(|run| {
            matches!(
                run.status.as_str(),
                "completed" | "failed" | "cancelled" | "stopped"
            )
        }) && self.stage_execution.as_ref().is_none_or(|se| {
            matches!(
                se.runtime_state,
                RuntimeLifecycleState::Completed
                    | RuntimeLifecycleState::Failed
                    | RuntimeLifecycleState::Cancelled
            )
        });

        if let Some(ps) = source.public_source.as_ref() {
            if ps.session_id != self.session.session_id
                || current_run_id.is_some_and(|run_id| ps.run_id != run_id)
                || ps.scalar_revision != self.scalar_revision
            {
                return false;
            }
        }

        if let Some(acc) = source.accepted_live_identity.as_ref() {
            if current_run_id.is_some_and(|run_id| acc.run_id != run_id)
                || active_non_terminal_stage
                    .as_deref()
                    .is_some_and(|stage| acc.step_id != stage)
            {
                return false;
            }
        }

        if source.active_live_identity.is_some() && source.accepted_live_identity.is_none() {
            return false;
        }

        if let Some(series) = source.series.as_ref() {
            if series.row_revisions.len() != self.scalar_rows.len()
                || current_run_id.is_some_and(|run_id| series.identity.run_id != run_id)
                || active_non_terminal_stage
                    .as_deref()
                    .is_some_and(|stage| series.identity.step_id != stage)
            {
                return false;
            }
            if let Some(active) = source.active_live_identity.as_ref() {
                if series.identity != *active {
                    return false;
                }
            }
            if let Some(acc) = source.accepted_live_identity.as_ref() {
                if series.identity != *acc {
                    return false;
                }
            }
            if source.active_live_identity.is_none() && source.accepted_live_identity.is_none() {
                if !(is_confirmed_terminal && source.public_source.is_some()) {
                    return false;
                }
            }
        }

        true
    }

    /// Push a committed `SceneDocument` into the bounded 32-revision ring buffer.
    pub(crate) fn record_scene_history(&mut self, scene: SceneDocument) {
        if let Some(last) = self.scene_history.back_mut() {
            if last.revision == scene.revision {
                *last = scene;
                return;
            }
        }
        self.scene_history.push_back(scene);
        while self.scene_history.len() > SCENE_HISTORY_CAPACITY {
            self.scene_history.pop_front();
        }
    }

    /// Look up a `SceneDocument` by revision from the live scene or 32-rev ring buffer.
    #[allow(dead_code)]
    pub(crate) fn scene_revision_in_history(&self, revision: u64) -> Option<&SceneDocument> {
        if let Some(current) = self.scene_document.as_ref() {
            if current.revision == revision {
                return Some(current);
            }
        }
        self.scene_history
            .iter()
            .rev()
            .find(|doc| doc.revision == revision)
    }

    /// Push a paired `(scene_revision, script_revision, source)` restore snapshot
    /// into the bounded 32-entry history ring buffer.
    pub(crate) fn record_script_restore_snapshot(&mut self, entry: PairedScriptRestoreSnapshot) {
        if let Some(last) = self.script_restore_history.back_mut() {
            if last.scene_revision == entry.scene_revision
                && last.script_revision == entry.script_revision
            {
                *last = entry;
                return;
            }
        }
        self.script_restore_history.push_back(entry);
        while self.script_restore_history.len() > SCENE_HISTORY_CAPACITY {
            self.script_restore_history.pop_front();
        }
    }

    /// Ensure server-owned `(script_binding_id, binding_revision)` matches the
    /// active session's canonical `script_path` key. Bumps `binding_revision`
    /// whenever the bound file identity changes.
    pub(crate) fn ensure_script_binding_identity(
        &mut self,
        workspace_root: &std::path::Path,
    ) -> (String, u64) {
        let computed = crate::script::compute_script_binding_id(
            &self.session.session_id,
            workspace_root,
            &self.session.script_path,
        );
        if self.script_binding_id != computed {
            self.script_binding_id = computed;
            self.binding_revision = self.binding_revision.saturating_add(1).max(1);
        } else if self.binding_revision == 0 {
            self.binding_revision = 1;
        }
        (self.script_binding_id.clone(), self.binding_revision)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SimulationPreparationSnapshot {
    pub preparation_id: String,
    pub revision: u64,
    pub status: String,
    pub active_stage_id: Option<String>,
    pub started_at_unix_ms: u64,
    pub completed_at_unix_ms: Option<u64>,
    pub stages: Vec<SimulationPreparationStageSnapshot>,
    pub log_tail: Vec<SimulationPreparationLogEntrySnapshot>,
    pub failure: Option<SimulationPreparationFailureSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SimulationPreparationClockAdjustmentSnapshot {
    pub observed_at_unix_ms: u64,
    pub stage_started_at_unix_ms: u64,
    pub backward_delta_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SimulationPreparationStageSnapshot {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub status: String,
    pub started_at_unix_ms: Option<u64>,
    pub completed_at_unix_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub clock_adjustment: Option<SimulationPreparationClockAdjustmentSnapshot>,
    pub progress_percent: Option<u8>,
    pub progress_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SimulationPreparationLogEntrySnapshot {
    pub timestamp_unix_ms: u64,
    pub level: String,
    pub stage_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SimulationPreparationFailureSnapshot {
    pub error_code: String,
    pub summary: String,
    pub detail: Option<String>,
    pub stage_id: String,
    pub diagnostics_correlation_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[allow(dead_code)]
pub(crate) struct SessionStateResponseView<'a> {
    pub session: &'a SessionManifest,
    pub run: Option<&'a RunManifest>,
    pub live_state: Option<&'a LiveState>,
    pub runtime_status: &'a RuntimeStatusView,
    pub metadata: Option<&'a Value>,
    pub mesh_workspace: Option<&'a Value>,
    pub stage_execution: Option<&'a StageExecutionState>,
    pub scene_document: Option<&'a SceneDocument>,
    pub scalar_rows: &'a [ScalarRow],
    pub scalar_rows_total: usize,
    pub engine_log: &'a [EngineLogEntry],
    pub solver_profile: &'a SolverProfileResource,
    pub quantities: &'a [QuantityDescriptor],
    pub fem_mesh: Option<&'a FemMeshPayload>,
    pub latest_fields: &'a LatestFields,
    pub artifacts: &'a [ArtifactEntry],
    pub display_selection: &'a CurrentDisplaySelection,
    pub preview_config: &'a CurrentPreviewConfig,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<&'a PreviewState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_update_v2: Option<fullmag_quantities::StepUpdateV2>,
    pub state_version: u64,
    pub region_realization_revisions: &'a fullmag_authoring::RegionRealizationRevisions,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct QuantityDescriptor {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub unit: String,
    pub location: String,
    pub available: bool,
    pub interactive_preview: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quick_access_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scalar_metric_key: Option<String>,
    // PH-01: extended contract fields
    pub n_comp: u8,
    pub domain: String,
    pub normalization_hint: String,
    pub supports_preview_2d: bool,
    pub supports_preview_3d: bool,
    pub supports_history: bool,
    pub supports_export: bool,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone)]
#[serde(transparent)]
pub(crate) struct LatestFields(
    // Node fields are large JSON arrays; snapshot clones share them.
    BTreeMap<String, crate::shared_json::SharedJson>,
    #[serde(skip)]
    BTreeMap<String, Arc<crate::accepted_field_binary::AcceptedFieldReader>>,
);

#[derive(Debug, Default, Clone)]
pub(crate) struct CachedPreviewFields {
    fields: BTreeMap<String, LivePreviewField>,
    // Keep the accepted source identity separate from payload data so a later
    // solver-progress callback cannot reclassify or erase a cached observation.
    accepted_preview_source_frames: BTreeMap<
        (String, u64, Option<u64>, u64, u64),
        (u64, crate::schemas::common::AcceptedObservationFrameRef),
    >,
    accepted_latest_source_frames:
        BTreeMap<String, crate::schemas::common::AcceptedObservationFrameRef>,
    next_accepted_source_sequence: u64,
}

impl LatestFields {
    pub(crate) fn get(&self, quantity: &str) -> Option<&Value> {
        self.0.get(quantity).map(|value| &**value)
    }

    /// The shared value itself, for memos keyed by its content version.
    pub(crate) fn get_shared(&self, quantity: &str) -> Option<&crate::shared_json::SharedJson> {
        self.0.get(quantity)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn insert(&mut self, quantity: String, value: Value) {
        self.1.remove(&quantity);
        self.0.insert(quantity, value.into());
    }

    pub(crate) fn remove(&mut self, quantity: &str) {
        self.0.remove(quantity);
        self.1.remove(quantity);
    }

    pub(crate) fn retain_quantity_from(&mut self, previous: &Self, quantity: &str) {
        self.remove(quantity);
        if let Some(value) = previous.0.get(quantity) {
            self.0.insert(quantity.to_string(), value.clone());
        }
        if let Some(reader) = previous.1.get(quantity) {
            self.1.insert(quantity.to_string(), Arc::clone(reader));
        }
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.0.iter().map(|(quantity, value)| (quantity, &**value))
    }

    pub(crate) fn entries_mut(&mut self) -> impl Iterator<Item = (&String, &mut Value)> {
        self.0.iter_mut().map(|(quantity, value)| (quantity, &mut **value))
    }

    pub(crate) fn binary_reader(
        &self,
        quantity: &str,
    ) -> Option<&Arc<crate::accepted_field_binary::AcceptedFieldReader>> {
        let reader = self.1.get(quantity)?;
        let reference = crate::accepted_field_binary::binary_field_ref_from_metadata(self.get(quantity)?)?;
        (reference == *reader.reference()).then_some(reader)
    }

    pub(crate) fn attach_binary(
        &mut self,
        quantity: String,
        reader: Arc<crate::accepted_field_binary::AcceptedFieldReader>,
    ) -> Result<(), crate::error::ApiError> {
        let raw = self
            .0
            .get(&quantity)
            .ok_or_else(|| crate::error::ApiError::conflict("binary field metadata is missing"))?
            .clone();
        let reference = crate::accepted_field_binary::binary_field_ref_from_metadata(&raw)
            .ok_or_else(|| crate::error::ApiError::conflict("binary field metadata is invalid"))?;
        if reference != *reader.reference() {
            return Err(crate::error::ApiError::conflict(
                "binary field reader does not match its metadata reference",
            ));
        }
        self.1.insert(quantity, reader);
        Ok(())
    }

    /// Merge raw field metadata and only those typed readers whose descriptors
    /// still match the incoming raw values.
    pub(crate) fn merge_from(&mut self, incoming: LatestFields) {
        let LatestFields(incoming_values, incoming_readers) = incoming;
        for (quantity, value) in incoming_values {
            self.1.remove(&quantity);
            self.0.insert(quantity.clone(), value);
            if let Some(reader) = incoming_readers.get(&quantity) {
                let _ = self.attach_binary(quantity, Arc::clone(reader));
            }
        }
    }

    pub(crate) fn binary_source_is_registered(&self, quantity: &str, raw: &Value) -> bool {
        if raw.get("accepted_binary_field").is_none() {
            return true;
        }
        let Some(reader) = self.binary_reader(quantity) else {
            return false;
        };
        crate::accepted_field_binary::binary_field_ref_from_metadata(raw)
            .is_some_and(|reference| reference == *reader.reference())
    }

}

impl CachedPreviewFields {
    pub(crate) fn get(&self, quantity: &str) -> Option<&LivePreviewField> {
        self.fields.get(quantity)
    }

    pub(crate) fn insert(&mut self, field: LivePreviewField) {
        self.fields.insert(field.quantity.clone(), field);
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&String, &LivePreviewField)> {
        self.fields.iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub(crate) fn forget_quantity(&mut self, quantity: &str) {
        self.fields.remove(quantity);
        self.accepted_latest_source_frames.remove(quantity);
        self.accepted_preview_source_frames.retain(|(id, _, _, _, _), _| id != quantity);
    }

    pub(crate) fn clear_fields(&mut self) {
        self.fields.clear();
    }

    pub(crate) fn retire_domain_payloads(&mut self) {
        self.fields.clear();
        self.accepted_latest_source_frames.clear();
        // Keep only the bounded provenance fingerprints for m. If an old
        // preview is replayed with matching sample metadata after remesh, its
        // identity must not be reconstructed from the new live frame.
        self.accepted_preview_source_frames
            .retain(|(quantity, _, _, _, _), _| quantity == "m");
    }

    pub(crate) fn remember_accepted_source(
        &mut self,
        field: &LivePreviewField,
        frame: crate::schemas::common::AcceptedObservationFrameRef,
    ) {
        self.next_accepted_source_sequence = self.next_accepted_source_sequence.wrapping_add(1);
        self.accepted_preview_source_frames.insert(
            preview_source_key(field),
            (self.next_accepted_source_sequence, frame),
        );
        let mut source_keys = self
            .accepted_preview_source_frames
            .iter()
            .filter(|((quantity, _, _, _, _), _)| quantity == &field.quantity)
            .map(|(key, (sequence, _))| (*sequence, key.clone()))
            .collect::<Vec<_>>();
        source_keys.sort_by_key(|(sequence, _)| *sequence);
        let excess = source_keys.len().saturating_sub(8);
        for (_, stale_key) in source_keys.into_iter().take(excess) {
            self.accepted_preview_source_frames.remove(&stale_key);
        }
    }

    pub(crate) fn accepted_source_frame(
        &self,
        field: &LivePreviewField,
    ) -> Option<&crate::schemas::common::AcceptedObservationFrameRef> {
        self.accepted_preview_source_frames
            .get(&preview_source_key(field))
            .map(|(_, frame)| frame)
    }

    pub(crate) fn remember_accepted_latest_source(
        &mut self,
        quantity: &str,
        frame: crate::schemas::common::AcceptedObservationFrameRef,
    ) {
        self.accepted_latest_source_frames
            .insert(quantity.to_string(), frame);
    }

    pub(crate) fn accepted_latest_source_frame(
        &self,
        quantity: &str,
    ) -> Option<&crate::schemas::common::AcceptedObservationFrameRef> {
        self.accepted_latest_source_frames.get(quantity)
    }
}

fn preview_source_key(field: &LivePreviewField) -> (String, u64, Option<u64>, u64, u64) {
    let payload_hash = field
        .vector_field_values
        .iter()
        .fold(1469598103934665603_u64, |hash, value| {
            hash.wrapping_mul(1099511628211)
                .wrapping_add(value.to_bits())
        });
    (
        field.quantity.clone(),
        field.source_step,
        field.source_time_seconds.map(f64::to_bits),
        field.source_revision,
        payload_hash,
    )
}

#[derive(Debug, Serialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum PreviewState {
    Spatial(SpatialPreviewState),
    GlobalScalar(GlobalScalarPreviewState),
}

impl<'de> Deserialize<'de> for PreviewState {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct PreviewKind {
            kind: String,
        }

        // Keep raw JSON until the typed reader runs: Value would discard
        // duplicate fields. Reading each variant directly also preserves
        // serde_json's numeric map-key adapter for FEM domain quality.
        let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
        let tag: PreviewKind = serde_json::from_str(raw.get()).map_err(de::Error::custom)?;
        match tag.kind.as_str() {
            "spatial" => serde_json::from_str::<SpatialPreviewState>(raw.get())
                .map(Self::Spatial)
                .map_err(de::Error::custom),
            "global_scalar" => serde_json::from_str::<GlobalScalarPreviewState>(raw.get())
                .map(Self::GlobalScalar)
                .map_err(de::Error::custom),
            other => Err(de::Error::custom(format!(
                "unknown preview state kind '{other}'"
            ))),
        }
    }
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct SpatialPreviewState {
    pub display_kind: String,
    pub config_revision: u64,
    pub source_step: u64,
    pub source_time: f64,
    pub spatial_kind: String,
    pub quantity: String,
    pub unit: String,
    pub quantity_domain: String,
    pub component: String,
    pub layer: usize,
    pub all_layers: bool,
    #[serde(rename = "type")]
    pub view_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_payload_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vector_field_values: Option<Vec<f64>>,
    pub scalar_field: Vec<[f64; 3]>,
    pub min: f64,
    pub max: f64,
    pub n_comp: usize,
    pub max_points: usize,
    pub data_points_count: usize,
    pub x_possible_sizes: Vec<usize>,
    pub y_possible_sizes: Vec<usize>,
    pub x_chosen_size: usize,
    pub y_chosen_size: usize,
    pub applied_x_chosen_size: usize,
    pub applied_y_chosen_size: usize,
    pub applied_layer_stride: usize,
    pub auto_scale_enabled: bool,
    pub auto_downscaled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_downscale_message: Option<String>,
    pub preview_grid: [usize; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fem_mesh: Option<FemMeshPayload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_node_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_face_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_mask: Option<Vec<bool>>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct GlobalScalarPreviewState {
    pub display_kind: String,
    pub config_revision: u64,
    pub source_step: u64,
    pub source_time: f64,
    pub quantity: String,
    pub unit: String,
    pub value: f64,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeStatusView {
    pub kind: RuntimeStatus,
    pub code: String,
    pub is_busy: bool,
    pub can_accept_commands: bool,
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct RuntimeStatusResource {
    pub kind: String,
    pub code: String,
    pub is_busy: bool,
    pub can_accept_commands: bool,
}

impl From<&RuntimeStatusView> for RuntimeStatusResource {
    fn from(value: &RuntimeStatusView) -> Self {
        Self {
            kind: format!("{:?}", value.kind).to_ascii_lowercase(),
            code: value.code.clone(),
            is_busy: value.is_busy,
            can_accept_commands: value.can_accept_commands,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub(crate) struct CurrentRuntimeEnvelope {
    pub runtime_status: RuntimeStatusResource,
    #[schema(value_type = Object, nullable = true)]
    pub capabilities: Option<Value>,
    #[schema(value_type = Object, nullable = true)]
    pub metadata: Option<Value>,
    #[schema(value_type = Object, nullable = true)]
    pub mesh_workspace: Option<Value>,
    #[schema(value_type = Object, nullable = true)]
    pub stage_execution: Option<Value>,
}

const fn default_preview_wait_timeout_ms() -> u64 {
    15_000
}

#[derive(Debug, Deserialize)]
pub(crate) struct ControlWaitQuery {
    #[serde(rename = "afterSeq", alias = "after_seq", default)]
    pub after_seq: u64,
    #[serde(rename = "timeoutMs", alias = "timeout_ms", default = "default_preview_wait_timeout_ms")]
    pub timeout_ms: u64,
    #[serde(rename = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
    #[serde(rename = "gridRefreshCommandId", alias = "grid_refresh_command_id", default)]
    pub grid_refresh_command_id: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub(crate) struct ImportSessionAssetRequest {
    pub file_name: String,
    pub content_base64: String,
    pub target_realization: String,
    #[serde(default)]
    pub limit_consent: Option<crate::schemas::projects::ProjectFromScriptLimitConsent>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SessionAssetImportResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    pub asset_id: String,
    pub session_id: String,
    pub artifact_ref: String,
    pub stored_path: String,
    pub target_realization: String,
    pub summary: ImportedAssetSummary,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub(crate) struct ScriptSyncRequest {
    #[serde(default)]
    pub overrides: Option<Value>,
    /// SceneDocument revision the caller exported from. When present, the
    /// sync fails with 409 `scene_revision_mismatch` unless the current scene
    /// has exactly this revision before and after rendering.
    #[serde(default)]
    pub expected_scene_revision: Option<u64>,
}

pub(crate) const SCRIPT_SYNC_FIDELITY_NOT_CHECKED: &str = "not_checked";

fn default_script_sync_fidelity() -> String {
    SCRIPT_SYNC_FIDELITY_NOT_CHECKED.to_string()
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub(crate) struct ScriptSyncResponse {
    /// Path of the file that received the canonical script. For a
    /// `user_file` session this is the managed export copy, never the
    /// user's own script.
    pub script_path: String,
    pub source_kind: String,
    pub entrypoint_kind: String,
    pub written: bool,
    pub bytes_written: usize,
    /// `export_copy` (user file left untouched, copy written to managed
    /// storage) or `script` (the session's managed script was written).
    #[serde(default)]
    pub written_to: String,
    /// True only when the session's own source script file was rewritten.
    /// Always false for `user_file` sessions.
    #[serde(default)]
    pub source_script_modified: bool,
    /// Managed export copy path for `user_file` sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_copy_path: Option<String>,
    /// Canonical source text written by this sync, read back under the same
    /// request so it matches `scene_revision` (no second GET required).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// SceneDocument revision the canonical source was rendered from; absent
    /// when the session has no SceneDocument.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<u64>,
    /// Round-trip fidelity verdict of the exported source. `not_checked`
    /// unless the exported script was actually lowered and compared.
    #[serde(default = "default_script_sync_fidelity")]
    pub fidelity: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub(crate) struct ScriptSourceResponse {
    pub script_path: String,
    pub source: String,
    pub bytes: usize,
    /// Script origin of the session: `user_file`, `generated`, `project` or `none`.
    #[serde(default)]
    pub origin: String,
    /// Managed export copy path for `user_file` sessions (the response
    /// carries the copy when it exists, otherwise the read-only original).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_copy_path: Option<String>,
    /// True when `source` is the canonical Fullmag rendering (managed script
    /// or managed export copy). False when a `user_file` session has no
    /// export copy yet and `source` is the user's original, unmodified file.
    #[serde(default)]
    pub canonical: bool,
    /// Monotonic authoring script revision owned by the active session (ADR 0091).
    #[serde(default)]
    pub script_revision: u64,
    /// SceneDocument revision associated with the current applied script / session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<u64>,
    /// Server-owned opaque active file binding identity (canonical `path_key` hash)
    /// used for R3 consent pinning without exposing renderer-controlled paths.
    #[serde(default)]
    pub script_binding_id: String,
    /// Monotonic binding revision incremented whenever the bound file identity changes.
    #[serde(default)]
    pub binding_revision: u64,
    /// Lowercase hex SHA-256 of the returned `source` UTF-8 bytes.
    #[serde(default)]
    pub source_sha256: String,
    /// Lowercase hex SHA-256 of the backing disk script file, when present on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_sha256: Option<String>,
    /// Bounded UTF-8 text (`<= 8 MiB`) of the server-owned backing disk script file,
    /// populated only when `disk_drift == true` so Compare Diff (vs-disk) and Reload
    /// operate on actual disk bytes (ADR 0091 / R2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_source: Option<String>,
    /// Server-resolved save policy for this session script (`direct`,
    /// `explicit_save_only`, `export_copy_only`, or `host_dialog_required`).
    #[serde(default)]
    pub disk_write_policy: DiskWritePolicy,
    /// True when the returned `source` differs from the backing disk file.
    #[serde(default)]
    pub unsaved_to_disk: bool,
    /// True when the backing disk file changed externally since last apply/load.
    #[serde(default)]
    pub disk_drift: bool,
    /// Dual-provenance / CST entity bindings for the returned script source.
    #[serde(default)]
    pub bindings: Vec<fullmag_script_cst::ScriptEntityBinding>,
    /// True when a UI mutation hit an Option-A-protected construct and could not
    /// be surgically patched into `S2_applied` (`SCENE_AHEAD_UNPATCHED`).
    #[serde(default)]
    pub unpatched_scene_drift: bool,
}

/// Where the current session's Python script comes from and whether Fullmag
/// may write to it.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
pub struct SessionScriptSummary {
    /// `user_file` (a file the user owns; Fullmag never writes it),
    /// `generated` (a script inside Fullmag-managed storage) or `none`.
    pub origin: String,
    pub path: String,
    /// False for `user_file`: syncs go to `managed_copy_path` instead.
    pub writable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_copy_path: Option<String>,
    /// Content hash of the script at the time of the request; only present on
    /// `GET /v2/sessions/current`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveSnapshotRequest {
    pub session_id: String,
    #[serde(default)]
    pub session: Option<SessionManifest>,
    #[serde(default)]
    pub session_status: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub mesh_workspace: Option<Value>,
    #[serde(default)]
    pub stage_execution: Option<StageExecutionState>,
    #[serde(default)]
    pub simulation_preparation: Option<SimulationPreparationSnapshot>,
    #[serde(default)]
    pub run: Option<RunManifest>,
    #[serde(default)]
    pub live_state: Option<LiveState>,
    #[serde(default)]
    pub frozen_spins_runtime_status: Option<fullmag_runner::constraints::FrozenSpinsRuntimeStatus>,
    #[serde(default)]
    pub coupled_checkpoint: Option<Value>,
    #[serde(default)]
    pub latest_scalar_row: Option<ScalarRow>,
    #[serde(default)]
    pub latest_fields: Option<LatestFields>,
    #[serde(default)]
    pub replace_latest_fields: bool,
    #[serde(default)]
    pub field_generation: Option<CurrentLiveFieldGeneration>,
    #[serde(default)]
    pub preview_fields: Option<Vec<LivePreviewField>>,
    #[serde(default)]
    pub clear_preview_cache: bool,
    #[serde(default)]
    pub engine_log: Option<Vec<EngineLogEntry>>,
    #[serde(default)]
    pub solver_profile: Option<SolverProfileResource>,
    /// Explicit mesh payload promoted to top-level — replaces the old implicit
    /// one-time-at-step-0 transmission that relied on API-side caching.
    /// Legacy payloads that still carry the mesh inside `live_state.latest_step`
    /// are also accepted for backwards compatibility.
    #[serde(default)]
    pub fem_mesh: Option<FemMeshPayload>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLivePreparationReceiptRequest {
    pub session_id: String,
    pub receipt: fullmag_application::PreparationReceipt,
}

/// Internal bridge request for materializing preparation from the current
/// immutable SceneDocument snapshot. ProblemIR is derived server-side through
/// the canonical Python DSL so callers cannot substitute different physics.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CurrentLivePreparationMaterializationRequest {
    pub session_id: String,
    pub preparation_id: String,
    pub scene_revision: u64,
    pub requested_execution: fullmag_application::RequestedExecution,
    pub display_projection: Value,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveHeartbeatRequest {
    pub session_id: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveSessionFrameRequest {
    pub session_id: String,
    #[serde(default)]
    pub session: Option<SessionManifest>,
    #[serde(default)]
    pub session_status: Option<String>,
    #[serde(default)]
    pub metadata: Option<Value>,
    #[serde(default)]
    pub mesh_workspace: Option<Value>,
    #[serde(default)]
    pub stage_execution: Option<StageExecutionState>,
    #[serde(default)]
    pub simulation_preparation: Option<SimulationPreparationSnapshot>,
    #[serde(default)]
    pub run: Option<RunManifest>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveRuntimeFrameRequest {
    pub session_id: String,
    #[serde(default)]
    pub live_state: Option<LiveState>,
    #[serde(default)]
    pub frozen_spins_runtime_status: Option<fullmag_runner::constraints::FrozenSpinsRuntimeStatus>,
    #[serde(default)]
    pub engine_log: Option<Vec<EngineLogEntry>>,
    #[serde(default)]
    pub solver_profile: Option<SolverProfileResource>,
    #[serde(default)]
    pub fem_mesh: Option<FemMeshPayload>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveScalarFrameRequest {
    pub session_id: String,
    #[serde(default)]
    pub latest_scalar_row: Option<ScalarRow>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CurrentLiveFieldFrameRequest {
    pub session_id: String,
    #[serde(default)]
    pub latest_fields: Option<LatestFields>,
    #[serde(default)]
    pub replace_latest_fields: bool,
    #[serde(default)]
    pub field_generation: Option<CurrentLiveFieldGeneration>,
    #[serde(default)]
    pub preview_fields: Option<Vec<LivePreviewField>>,
    #[serde(default)]
    pub clear_preview_cache: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct CurrentLiveFieldGeneration {
    pub run_id: String,
    pub sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct StageExecutionRecord {
    #[serde(default)]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored_stage_id: Option<String>,
    #[serde(default)]
    pub antenna_solve_stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub antenna_progress: Option<fullmag_runner::AntennaOperationProgress>,
    #[serde(default)]
    pub kind: Option<String>,
    pub status: StageLifecycleState,
    #[serde(default)]
    pub command_id: Option<String>,
    #[serde(default)]
    pub mesh_generation_id: Option<String>,
    #[serde(default)]
    pub mesh_topology_fingerprint: Option<String>,
    #[serde(default)]
    pub mesh_revision: Option<u64>,
    #[serde(default)]
    pub started_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub applied_step: Option<u64>,
    #[serde(default)]
    pub completed_step: Option<u64>,
    #[serde(default)]
    pub applied_time_seconds: Option<f64>,
    #[serde(default)]
    pub segment_id: Option<String>,
    #[serde(default)]
    pub completed_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub reason: Option<fullmag_ir::StageStopReason>,
    #[serde(default)]
    pub converged: bool,
    #[serde(default)]
    pub artifact_refs: Vec<String>,
    #[serde(default)]
    pub checkpoint_ref: Option<String>,
    #[serde(default)]
    pub loaded_state_ref: Option<String>,
    #[serde(default)]
    pub resume_from_checkpoint_ref: Option<String>,
    #[serde(default)]
    pub state_transition: Option<String>,
    #[serde(default)]
    pub state_transition_kind: Option<String>,
    #[serde(default)]
    pub state_transition_reason: Option<String>,
    #[serde(default)]
    pub state_transfer_operator_kind: Option<String>,
    #[serde(default)]
    pub state_transition_ui_presentation: Option<String>,
    #[serde(default)]
    pub metric: Option<fullmag_ir::StageMetricKind>,
    #[serde(default)]
    pub metric_name: Option<String>,
    #[serde(default)]
    pub metric_value: Option<f64>,
    #[serde(default)]
    pub threshold: Option<f64>,
    #[serde(default)]
    pub progress_percent: Option<f64>,
    #[serde(default)]
    pub progress_label: Option<String>,
    #[serde(default)]
    pub progress_detail: Option<String>,
    #[serde(default)]
    pub last_progress_unix_ms: Option<u64>,
    #[serde(default)]
    pub current_field_m_t: Option<f64>,
    #[serde(default)]
    pub current_point_index: Option<u32>,
    #[serde(default)]
    pub current_settle_step_index: Option<u32>,
    #[serde(default)]
    pub current_settle_step_kind: Option<String>,
    #[serde(default)]
    pub current_settle_step_method: Option<String>,
    /// Latest real adaptive FEM CPU admission sample for this stage.
    #[serde(default)]
    pub parallel_execution: Option<fullmag_runner::LiveParallelExecutionTelemetry>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RuntimeLifecycleState {
    Bootstrapping,
    Materializing,
    MaterializingScript,
    WaitingForCompute,
    #[serde(alias = "interactive", alias = "ready")]
    AwaitingCommand,
    Running,
    Paused,
    Breaking,
    Closing,
    Completed,
    Failed,
    Cancelled,
    Pending,
    #[serde(other)]
    Unknown,
}

impl RuntimeLifecycleState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bootstrapping => "bootstrapping",
            Self::Materializing => "materializing",
            Self::MaterializingScript => "materializing_script",
            Self::WaitingForCompute => "waiting_for_compute",
            Self::AwaitingCommand => "awaiting_command",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Breaking => "breaking",
            Self::Closing => "closing",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Pending => "pending",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StageLifecycleState {
    Pending,
    Running,
    Paused,
    Skipped,
    Completed,
    Cancelled,
    Stopped,
    Failed,
    #[serde(other)]
    Unknown,
}

impl StageLifecycleState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Skipped => "skipped",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub(crate) struct StageExecutionState {
    pub total_stages: usize,
    #[serde(default)]
    pub completed_stage_indexes: Vec<usize>,
    #[serde(default)]
    pub stages: Vec<StageExecutionRecord>,
    #[serde(default)]
    pub stage_statuses: Vec<StageLifecycleState>,
    #[serde(default)]
    pub active_stage_index: Option<usize>,
    #[serde(default)]
    pub active_stage_kind: Option<String>,
    pub runtime_state: RuntimeLifecycleState,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct SessionCommand {
    pub seq: u64,
    pub command_id: String,
    pub kind: String,
    pub created_at_unix_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<RuntimeCommandTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_binding: Option<CommandExecutionBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub precondition: Option<RuntimeCommandPrecondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_intent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_at_unix_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_state: Option<RuntimeInitialStateRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub torque_tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_tolerance: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_timestep: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_error: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_policy: Option<SolverPolicyRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_override: Option<crate::schemas::gpu::GpuSelectionRequestSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relax_algorithm: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relax_alpha: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_options: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_target: Option<MeshCommandTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_dataset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_sample_index: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_selection: Option<CurrentDisplaySelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_config: Option<CurrentPreviewConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stages: Option<Vec<fullmag_runner::SequenceStage>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_spins_runtime_plan_binding: Option<fullmag_ir::FrozenSpinsRuntimePlanBindingIR>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_materialization_requirements: Vec<FieldMaterializationRequirement>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_canonical_scene_fallback: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandLifecycleState {
    Queued,
    Accepted,
    Dispatched,
    Running,
    Completed,
    Rejected,
    Failed,
}

impl CommandLifecycleState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Accepted => "accepted",
            Self::Dispatched => "dispatched",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CommandCompletionState {
    Succeeded,
    Completed,
    Cancelled,
    Rejected,
    Failed,
    #[serde(other)]
    Unknown,
}

impl CommandCompletionState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Rejected => "rejected",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TrackedCommandRecord {
    pub command: SessionCommand,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub status: CommandLifecycleState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dispatched_at_unix_ms: Option<u128>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at_unix_ms: Option<u128>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_status: Option<CommandCompletionState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingLiveComputePreparation {
    pub request_sha256: String,
    pub command_id: String,
    pub request_id: Option<String>,
    pub session_id: String,
    pub session_epoch: u64,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ImportedAssetSummary {
    pub file_name: String,
    pub file_bytes: usize,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<BoundsSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triangle_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub element_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boundary_face_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct BoundsSummary {
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub size: [f64; 3],
}

pub(crate) fn uuid_v4_hex() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    format!("{:016x}{:08x}", nanos, pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_authoring::scene_document_from_script_builder;

    #[test]
    fn legacy_scalar_row_without_rotated_dmi_keeps_component_missing() {
        let row: ScalarRow = serde_json::from_value(serde_json::json!({
            "step": 1,
            "time": 0.0,
            "solver_dt": 1.0e-12,
            "mx": 0.0,
            "my": 0.0,
            "mz": 1.0,
            "e_ex": 0.0,
            "e_demag": 0.0,
            "e_ext": 0.0,
            "e_total": 0.0,
            "max_dm_dt": 0.0,
            "max_h_eff": 0.0,
            "max_h_demag": 0.0
        }))
        .expect("legacy scalar row should remain readable");
        assert_eq!(row.e_rotated_dmi, None);
        assert_eq!(row.kind, fullmag_quantities::StepDataKind::LegacyUnclassified);
        assert!(!row.is_physical_observation());
    }

    fn spatial_preview_with_domain_quality() -> Value {
        let fem_mesh = serde_json::json!({
            "mesh_name": "preview",
            "mesh_id": "mesh-1",
            "nodes": [[0.0, 0.0, 0.0]],
            "cells": {
                "types": [],
                "offsets": [],
                "nodes": [],
                "global_ordinals": [],
                "mesh_parts": []
            },
            "facets": {
                "types": [],
                "roles": [],
                "offsets": [],
                "nodes": [],
                "global_ordinals": []
            },
            "per_domain_quality": {
                "1": {
                    "n_elements": 1,
                    "sicn_min": 0.1,
                    "sicn_max": 0.9,
                    "sicn_mean": 0.5,
                    "sicn_p5": 0.2,
                    "gamma_min": 0.3,
                    "gamma_mean": 0.6,
                    "volume_min": 1.0,
                    "volume_max": 1.0,
                    "volume_mean": 1.0,
                    "volume_std": 0.0,
                    "avg_quality": 0.5
                }
            }
        });
        serde_json::json!({
            "kind": "spatial",
            "display_kind": "m",
            "config_revision": 4,
            "source_step": 12,
            "source_time": 0.25,
            "spatial_kind": "mesh",
            "quantity": "m",
            "unit": "1",
            "quantity_domain": "magnetic_only",
            "component": "3D",
            "layer": 0,
            "all_layers": true,
            "type": "3D",
            "scalar_field": [[1.0, 0.0, 0.0]],
            "min": 0.0,
            "max": 1.0,
            "n_comp": 3,
            "max_points": 1,
            "data_points_count": 1,
            "x_possible_sizes": [1],
            "y_possible_sizes": [1],
            "x_chosen_size": 1,
            "y_chosen_size": 1,
            "applied_x_chosen_size": 1,
            "applied_y_chosen_size": 1,
            "applied_layer_stride": 1,
            "auto_scale_enabled": true,
            "auto_downscaled": false,
            "preview_grid": [1, 1, 1],
            "fem_mesh": fem_mesh
        })
    }

    #[test]
    fn preview_state_spatial_round_trips_numeric_domain_quality_keys() {
        let value = spatial_preview_with_domain_quality();
        let parsed: PreviewState = serde_json::from_value(value.clone())
            .expect("spatial preview with numeric domain keys should deserialize");
        let PreviewState::Spatial(spatial) = &parsed else {
            panic!("expected spatial preview state");
        };
        assert!(spatial
            .fem_mesh
            .as_ref()
            .expect("spatial preview mesh")
            .per_domain_quality
            .contains_key(&1));

        let encoded = serde_json::to_value(&parsed).expect("spatial preview should serialize");
        assert_eq!(encoded["kind"], "spatial");
        assert!(encoded["fem_mesh"]["per_domain_quality"]["1"].is_object());
        let round_tripped: PreviewState = serde_json::from_value(encoded)
            .expect("serialized spatial preview should deserialize again");
        let PreviewState::Spatial(round_tripped) = round_tripped else {
            panic!("expected spatial preview state after round trip");
        };
        assert!(round_tripped
            .fem_mesh
            .expect("round-tripped spatial preview mesh")
            .per_domain_quality
            .contains_key(&1));
    }

    #[test]
    fn preview_state_global_scalar_deserializes_through_explicit_kind_dispatch() {
        let parsed: PreviewState = serde_json::from_value(serde_json::json!({
            "kind": "global_scalar",
            "display_kind": "total_energy",
            "config_revision": 5,
            "source_step": 13,
            "source_time": 0.5,
            "quantity": "e_total",
            "unit": "J",
            "value": -2.5
        }))
        .expect("global scalar preview should deserialize");
        let PreviewState::GlobalScalar(scalar) = parsed else {
            panic!("expected global scalar preview state");
        };
        assert_eq!(scalar.quantity, "e_total");
        assert_eq!(scalar.value, -2.5);
    }

    #[test]
    fn preview_state_rejects_malformed_kind_and_view_type_without_coercion() {
        for malformed in [
            serde_json::json!({"kind": "unknown"}),
            serde_json::json!({"kind": 1}),
            serde_json::json!({}),
        ] {
            assert!(
                serde_json::from_value::<PreviewState>(malformed).is_err(),
                "malformed preview kind must be rejected"
            );
        }

        let mut malformed_type = spatial_preview_with_domain_quality();
        malformed_type["type"] = serde_json::json!(3);
        assert!(
            serde_json::from_value::<PreviewState>(malformed_type).is_err(),
            "spatial preview type must remain a string"
        );
    }

    #[test]
    fn preview_state_raw_json_rejects_duplicate_fields_and_kind() {
        let scalar = r#"{"kind":"global_scalar","display_kind":"total_energy",
            "config_revision":5,"source_step":13,"source_time":0.5,
            "quantity":"e_total","unit":"J","value":-2.5}"#;
        for (raw, field) in [
            (
                scalar.replace("\"value\":-2.5", "\"value\":-2.5,\"value\":5.0"),
                "value",
            ),
            (
                scalar.replace(
                    "\"kind\":\"global_scalar\"",
                    "\"kind\":\"spatial\",\"kind\":\"global_scalar\"",
                ),
                "kind",
            ),
        ] {
            let error = serde_json::from_slice::<PreviewState>(raw.as_bytes())
                .expect_err("duplicate known preview fields must be rejected");
            assert!(error
                .to_string()
                .contains(&format!("duplicate field `{field}`")));
        }

        let spatial = serde_json::to_string(&spatial_preview_with_domain_quality()).unwrap();
        let duplicate_nested = spatial.replace(
            "\"mesh_name\":\"preview\"",
            "\"mesh_name\":\"preview\",\"mesh_name\":\"other\"",
        );
        assert_ne!(spatial, duplicate_nested);
        let error = serde_json::from_slice::<PreviewState>(duplicate_nested.as_bytes())
            .expect_err("duplicate known mesh fields must be rejected");
        assert!(error.to_string().contains("duplicate field `mesh_name`"));
    }

    #[test]
    fn preview_state_raw_json_preserves_numeric_domain_keys_and_unknown_fields() {
        let spatial = serde_json::to_string(&spatial_preview_with_domain_quality()).unwrap();
        let with_unknown = spatial.replacen(
            "{",
            "{\"future_preview_field\":1,\"future_preview_field\":2,",
            1,
        );
        let parsed: PreviewState = serde_json::from_slice(with_unknown.as_bytes())
            .expect("unknown fields remain ignored and numeric map keys remain valid");
        let PreviewState::Spatial(spatial) = parsed else {
            panic!("expected spatial preview state");
        };
        assert!(spatial
            .fem_mesh
            .unwrap()
            .per_domain_quality
            .contains_key(&1));
    }

    fn sample_builder() -> ScriptBuilderState {
        ScriptBuilderState {
            automatic_mesh: None,
            shared_domain_mesh_source: None,
            interactive_session_requested: None,
            wait_for_solve: None,
            material_assets: None,
            revision: 3,
            compute_resources: None,
            execution_profile: None,
            execution_layers: vec![],
            backend: None,
            requested_backend: None,
            requested_device: None,
            requested_precision: None,
            requested_mode: Some("strict".to_string()),
            cpu_threads: None,
            parallel_execution: None,
            pbc: None,
            fem_demag_solver_policy: None,
            fem_bb_preconditioner: None,
            fem_magnetization_order: None,
            fem_geometry_order: None,
            fem_p2_formulation: None,
            fem_demag_accuracy_contract: None,
            fem_domain_mesh: None,
            exchange_enabled: true,
            demag_enabled: true,
            demag_realization: None,
            fdm: None,
            external_field: None,
            thermal_noise: None,
            dynamics: None,
            thermodynamics: None,
            rotated_interfacial_dmi: None,
            rotated_interfacial_dmi_object_ids: None,
            solver: fullmag_authoring::ScriptBuilderSolverState {
                integrator: "rk45".to_string(),
                fixed_timestep: String::new(),
                relax_algorithm: String::new(),
                torque_tolerance: "1e-4".to_string(),
                energy_tolerance: String::new(),
                max_relax_steps: "1000".to_string(),
                ..fullmag_authoring::ScriptBuilderSolverState::default()
            },
            mesh: fullmag_authoring::ScriptBuilderMeshState {
                algorithm_2d: Some(6),
                algorithm_3d: Some(1),
                size_mode: Some("predefined".to_string()),
                hmax: String::new(),
                hmin: String::new(),
                maximum_element_size: Some(String::new()),
                minimum_element_size: Some(String::new()),
                calibrate_for: Some("general_physics".to_string()),
                size_preset: Some("normal".to_string()),
                size_factor: 1.0,
                size_from_curvature: 0,
                curvature_factor: Some(String::new()),
                growth_rate: String::new(),
                maximum_element_growth_rate: Some(String::new()),
                narrow_regions: 0,
                narrow_region_resolution: Some(String::new()),
                resolved_size_from_curvature: None,
                resolved_narrow_regions: None,
                resolved_growth_rate: None,
                smoothing_steps: 1,
                optimize: String::new(),
                optimize_iterations: 1,
                compute_quality: Some(false),
                per_element_quality: Some(false),
                interface_hmax: None,
                interface_thickness: None,
                transition_distance: None,
                transition_growth: None,
                adaptive_enabled: false,
                adaptive_policy: "manual".to_string(),
                adaptive_indicator: Some("geometric_only".to_string()),
                adaptive_target_quantity: Some("auto".to_string()),
                adaptive_convergence_metric: Some("energy_delta".to_string()),
                adaptive_theta: 0.3,
                adaptive_h_min: String::new(),
                adaptive_h_max: String::new(),
                adaptive_max_passes: 5,
                adaptive_error_tolerance: String::new(),
                order: None,
                periodic_pair_ids: Vec::new(),
                build_requested: None,
                source: None,
                domain_mesh_mode: None,
                domain_mesh_source: None,
                domain_region_markers: None,
                domain_object_region_markers: None,
            },
            universe: None,
            domain_frame: None,
            stages: Vec::new(),
            study_pipeline: None,
            table_autosave: None,
            output_storage: None,
            initial_state: None,
            geometries: vec![fullmag_authoring::ScriptBuilderGeometryEntry {
                geometry_name: None,
                source_asset: None,
                name: "body".to_string(),
                object_id: None,
                region_name: None,
                geometry_kind: "Box".to_string(),
                geometry_params: serde_json::json!({ "size": [1.0, 1.0, 1.0] }),
                bounds_min: None,
                bounds_max: None,
                material: fullmag_authoring::ScriptBuilderMaterialState {
                    ms: Some(800e3),
                    aex: Some(13e-12),
                    alpha: Some(0.02),
                    ..Default::default()
                },
                magnetization: fullmag_authoring::ScriptBuilderMagnetizationState {
                    kind: "preset_texture".to_string(),
                    value: None,
                    seed: None,
                    source_path: None,
                    source_format: None,
                    dataset: None,
                    sample_index: None,
                    mapping: None,
                    texture_transform: None,
                    preset_kind: Some("uniform".to_string()),
                    preset_params: Some(serde_json::json!({ "direction": [1.0, 0.0, 0.0] })),
                    preset_version: Some(1),
                    ui_label: Some("Uniform".to_string()),
                },
                physics_stack: vec![],
                mesh: None,
                object_regions: Vec::new(),
                allocated_region_ids: Vec::new(),
                material_parameter_fields: Vec::new(),
                voronoi_fields: Vec::new(),
                absorbing_boundary: None,
                visualization_hint: Default::default(),
            }],
            mesh_interfaces: Vec::new(),
            field_drives: Vec::new(),
            mask_field_drives: Vec::new(),
            planar_monitors: Vec::new(),
            texture_monitors: Vec::new(),
            current_modules: Vec::new(),
            current_transports: Vec::new(),
            spin_transports: Vec::new(),
            spin_torques: Vec::new(),
            oersted_terms: Vec::new(),
            antenna_port_modes: Vec::new(),
            antenna_field_solve_stages: Vec::new(),
            antenna_target_projections: Vec::new(),
            solved_antenna_drives: Vec::new(),
            antenna_spectrum_requests: Vec::new(),
            elasticity_modules: Vec::new(),
            magnetoelastic_modules: Vec::new(),
            piezoelectric_modules: Vec::new(),
            electric_bcs: Vec::new(),
            acoustic_drives: Vec::new(),
            mechanical_bcs: Vec::new(),
            mechanical_interfaces: Vec::new(),
            mechanical_loads: Vec::new(),
            tunnel_barriers: Vec::new(),
            exchange_bias_interfaces: Vec::new(),
            interfacial_anisotropies: Vec::new(),
            external_circuits: Vec::new(),
            excitation_analysis: None,
        }
    }

    #[test]
    fn session_state_response_view_serializes_scene_document_only() {
        let builder = sample_builder();
        let scene_document = scene_document_from_script_builder(&builder);
        let response = SessionStateResponse {
            preclaim_cancelled_run_id: None,
            session_protocol_version: "1".to_string(),
            capability_profile_version: "2026-04-04".to_string(),
            coupled_checkpoint: None,
            imported_antenna_mesh_proof: None,
            capabilities: None,
            session: SessionManifest {
                session_id: "s1".to_string(),
                run_id: "r1".to_string(),
                status: "idle".to_string(),
                interactive_session_requested: false,
                script_path: String::new(),
                problem_name: "demo".to_string(),
                requested_backend: "auto".to_string(),
                explicit_selection: false,
                authored_requested_device: "auto".to_string(),
                requested_device: "auto".to_string(),
                requested_precision: "double".to_string(),
                requested_mode: "strict".to_string(),
                requested_cpu_threads: None,
                execution_mode: "strict".to_string(),
                precision: "double".to_string(),
                resolved_backend: None,
                resolved_device: None,
                resolved_precision: None,
                resolved_mode: None,
                resolved_runtime_family: None,
                resolved_engine_id: None,
                resolved_worker: None,
                resolved_cpu_threads: None,
                resolved_fallback: None,
                fem_crossover_decision: None,
                session_dir: String::new(),
                artifact_dir: String::new(),
                started_at_unix_ms: 0,
                finished_at_unix_ms: 0,
                plan_summary: serde_json::json!({}),
            },
            run: None,
            live_state: None,
            runtime_status: RuntimeStatusView {
                kind: RuntimeStatus::Unknown,
                code: "idle".to_string(),
                is_busy: false,
                can_accept_commands: true,
            },
            metadata: None,
            mesh_workspace: None,
            stage_execution: None,
            simulation_preparation: None,
            scene_document: Some(scene_document),
            scalar_rows: Vec::new(),
            physical_scalar_cache: None,
            latest_scalar_source: None,
            accepted_projection_evidence: Default::default(),
            engine_log: Vec::new(),
            solver_profile: SolverProfileResource::default(),
            quantities: Vec::new(),
            fem_mesh: None,
            latest_fields: LatestFields::default(),
            field_publication_bundles: BTreeMap::new(),
            authored_initial_state: None,
            magnetization_applies: Default::default(),
            preview_cache: CachedPreviewFields::default(),
            artifacts: Vec::new(),
            display_selection: CurrentDisplaySelection::default(),
            preview_config: CurrentPreviewConfig::default(),
            preview: None,
            builder_adapter: Some(builder),
            state_version: 0,
            scalar_revision: 0,
            mesh_revision: 0,
            mesh_build_revision: 0,
            field_catalog_revision: 0,
            field_samples_revision: 0,
            field_quantity_revisions: BTreeMap::new(),
            accepted_terminal_field_generation: None,
            terminal_field_generations: BTreeMap::new(),
            accepted_mesh_reinitializations: Default::default(),
            stage_execution_revision: 0,
            simulation_preparation_revision: 0,
            region_realization_revisions: fullmag_authoring::RegionRealizationRevisions::default(),
            applied_script: None,
            scene_history: VecDeque::new(),
            script_restore_history: VecDeque::new(),
            script_revision: 0,
            session_files_revision: 0,
            script_binding_id: String::new(),
            binding_revision: 0,
        };

        let value = serde_json::to_value(SessionStateResponseView {
            session: &response.session,
            run: response.run.as_ref(),
            live_state: response.live_state.as_ref(),
            runtime_status: &response.runtime_status,
            metadata: response.metadata.as_deref(),
            mesh_workspace: response.mesh_workspace.as_deref(),
            stage_execution: response.stage_execution.as_ref(),
            scene_document: response.scene_document.as_ref(),
            scalar_rows: &response.scalar_rows,
            engine_log: &response.engine_log,
            solver_profile: &response.solver_profile,
            quantities: &response.quantities,
            fem_mesh: response.fem_mesh.as_deref(),
            latest_fields: &response.latest_fields,
            artifacts: &response.artifacts,
            display_selection: &response.display_selection,
            preview_config: &response.preview_config,
            preview: response.preview.as_ref(),
            step_update_v2: None,
            scalar_rows_total: 0,
            state_version: 0,
            region_realization_revisions: &response.region_realization_revisions,
        })
        .expect("response should serialize");

        assert!(value.get("scene_document").is_some());
        assert!(value.get("builder_adapter").is_none());
        assert!(value.get("script_builder").is_none());
        assert!(value.get("model_builder_graph").is_none());
    }

    #[test]
    fn control_wait_query_accepts_grid_refresh_command_pin() {
        let query: ControlWaitQuery = serde_json::from_value(serde_json::json!({
            "afterSeq": 4,
            "timeoutMs": 1000,
            "sessionId": "session-a",
            "gridRefreshCommandId": "cmd-grid-a"
        }))
        .expect("control wait query should deserialize the internal grid refresh pin");

        assert_eq!(query.after_seq, 4);
        assert_eq!(query.grid_refresh_command_id.as_deref(), Some("cmd-grid-a"));
    }

    #[test]
    fn step_update_v2_uses_registry_metadata_for_magnetization() {
        let view = StepUpdateView {
            kind: fullmag_quantities::StepDataKind::PhysicalObservation,
            solver_progress: None,
            step: 12,
            time: 1.25,
            dt: 1.0e-12,
            pseudo_time_s: None,
            e_ex: 0.0,
            e_demag: 0.0,
            e_ext: 0.0,
            e_ani: 0.0,
            e_dmi: 0.0,
            e_rotated_dmi: 0.0,
            e_total: 0.0,
            max_dm_dt: 0.0,
            max_h_eff: 0.0,
            max_h_demag: 0.0,
            max_torque_Apm: 0.0,
            max_torque_T: 0.0,
            max_torque_all_Apm: 0.0,
            frozen_reference_max_drift: 0.0,
            active_dof_count: 0,
            frozen_dof_count: 0,
            free_dof_count: 0,
            wall_time_ns: 0,
            grid: [2, 1, 1],
            fem_mesh_generation_id: None,
            fem_mesh: None,
            magnetization: Some(vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0]),
            per_object_scalars: Default::default(),
            field_materialization_states: Vec::new(),
            preview_field: None,
            finished: false,
        };

        let v2 = view.to_step_update_v2();
        let frame = v2
            .frames
            .iter()
            .find(|entry| entry.quantity_id == "m")
            .expect("missing magnetization frame");
        let spec = fullmag_quantities::quantity_spec("m").expect("missing quantity spec");

        assert_eq!(frame.unit, spec.unit);
        assert_eq!(frame.n_comp, spec.n_comp);
        assert!(!frame.unit.is_empty());
    }

    fn minimal_step_view_json() -> Value {
        serde_json::json!({
            "kind": "physical_observation",
            "step": 1,
            "time": 0.0,
            "dt": 1.0e-12,
            "e_ex": 0.0,
            "e_demag": 0.0,
            "e_ext": 0.0,
            "e_total": 0.0,
            "max_dm_dt": 0.0,
            "max_h_eff": 0.0,
            "wall_time_ns": 0,
            "grid": [1, 1, 1],
            "finished": false
        })
    }

    #[test]
    fn step_update_view_kind_roundtrips_and_missing_kind_stays_legacy() {
        let serialized = minimal_step_view_json();
        let view: StepUpdateView =
            serde_json::from_value(serialized.clone()).expect("typed step view decodes");
        assert!(view.is_physical_observation());
        let roundtrip: StepUpdateView = serde_json::from_value(
            serde_json::to_value(&view).expect("step view serializes"),
        )
        .expect("typed step view roundtrips");
        assert_eq!(roundtrip.kind, fullmag_quantities::StepDataKind::PhysicalObservation);

        let mut legacy = serialized.clone();
        legacy
            .as_object_mut()
            .expect("step view is an object")
            .remove("kind");
        let legacy: StepUpdateView =
            serde_json::from_value(legacy).expect("legacy step view remains readable");
        assert_eq!(legacy.kind, fullmag_quantities::StepDataKind::LegacyUnclassified);
        assert!(!legacy.is_physical_observation());

        let mut unknown = serialized;
        unknown["kind"] = serde_json::json!("future_kind");
        assert!(serde_json::from_value::<StepUpdateView>(unknown).is_err());
    }

    #[test]
    fn step_update_view_rejects_missing_or_contradictory_progress_channel() {
        let mut progress = minimal_step_view_json();
        progress["kind"] = serde_json::json!("solver_progress");
        let missing_payload: StepUpdateView =
            serde_json::from_value(progress.clone()).expect("record shape decodes");
        assert!(missing_payload.validate_record_kind().is_err());

        progress["solver_progress"] = serde_json::json!({
            "kind": "fem_eigen",
            "metrics": { "progress_fraction": 0.5 }
        });
        progress["magnetization"] = serde_json::json!([1.0, 0.0, 0.0]);
        let contradictory: StepUpdateView =
            serde_json::from_value(progress).expect("record shape decodes");
        assert!(contradictory.validate_record_kind().is_err());
    }
}
