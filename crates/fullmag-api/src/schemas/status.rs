use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

use crate::schemas::relaxation::RelaxationAlgorithm;

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy)]
pub enum DisplayViewMode {
    #[serde(rename = "2d")]
    TwoD,
    #[serde(rename = "3d")]
    ThreeD,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FieldComponent {
    X,
    Y,
    Z,
    Magnitude,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct LiveStatus {
    pub api_contract_version: String,
    pub runtime_bundle_version: String,
    /// Thin current-session summary. Full session persistence state is owned by persistence resources.
    pub session: SessionSummary,
    /// Thin run summary for header/status surfaces. Full run metadata is owned by `simulation/runs/*`.
    pub run: Option<RunSummary>,
    /// Thin solver summary for polling cadence and top-bar state. Detailed solver state is owned by `simulation/solver/status`.
    pub solver: SolverSummary,
    /// Independent solver, session-resource, connectivity, and commandability
    /// state. Consumers must not derive commandability from solver state.
    pub lifecycle: SessionLifecycleSummary,
    /// Current renderer/view selection. The writable display resource is `visualization/display`.
    pub display: DisplaySelection,
    /// Thin domain summary for adapter selection. Heavy topology is owned by `data/domain/topology` and meshing mesh resources.
    pub domain: DomainSummary,
    /// Revision pointers used to invalidate resource hooks. Heavy resources must be fetched from their owning endpoint.
    pub resources: ResourceRevisionMap,
    /// Canonical UI gating source for the current session. Platform and meshing capabilities have narrower ownership.
    pub capabilities: CapabilityMap,
    /// Thin latest energy summary for status surfaces. Energy samples/history are owned by `simulation/solver/energies/*`.
    pub energies: EnergySummary,
    /// Whether `simulation/solver/energies/current` can return a source-qualified current sample now.
    #[serde(default)]
    pub solver_energy_current_available: bool,
    /// Lightweight runtime metrics for status surfaces. Detailed logs/diagnostics live under `diagnostics/*`.
    pub metrics: MetricsSummary,
    /// Thin session GPU reservation summary (ADR 0090). Full reservation details
    /// live at `GET /v2/sessions/current/gpu-reservation`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_reservation: Option<crate::schemas::gpu::SessionGpuReservationSummary>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, PartialEq, Eq)]
pub struct SessionLifecycleSummary {
    pub solver: String,
    pub session_resource: SessionResourceLifecycle,
    pub connectivity: SessionConnectivity,
    pub commandability: SessionCommandability,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionResourceLifecycle {
    Active,
    Tombstoned,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionConnectivity {
    Connected,
    Degraded,
    Disconnected,
}

impl Default for SessionConnectivity {
    fn default() -> Self {
        Self::Connected
    }
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionCommandability {
    Allowed,
    Forbidden,
    ReadOnly,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SessionSummary {
    pub session_id: String,
    /// Scientific session identity shared with observation frames.
    pub session_epoch: String,
    /// API-instance and transition identity for current-session HTTP/cache ownership.
    pub request_scope_epoch: String,
    pub name: String,
    pub created_at: String,
    pub workspace_root: String,
    /// Dedicated per-session working directory on the server (distinct from user script folders).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_dir: Option<String>,
    /// Origin of the session's Python script. Absent when the session has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<crate::types::SessionScriptSummary>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct RunSummary {
    pub run_id: String,
    pub stage_index: u32,
    pub stage_label: String,
    pub stage_count: u32,
    pub started_at: String,
    pub solver_steps: u64,
    pub solver_time: f64,
    pub requested_device: String,
    pub resolved_device: String,
    pub selection_reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub calibration_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_confidence: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_gpu_ordinal: Option<u32>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SolverSummary {
    /// idle | running | paused | finished | error
    pub state: String,
    pub algorithm: Option<String>,
    pub relaxation_algorithm: Option<RelaxationAlgorithm>,
    pub dt: Option<f64>,
    #[serde(rename = "max_torque_T")]
    pub max_torque_t: Option<f64>,
    #[serde(rename = "max_torque_Apm")]
    pub max_torque_apm: Option<f64>,
    pub max_rhs_norm_per_s: Option<f64>,
    /// Deprecated ambiguous alias. When present it is in A/m.
    #[schema(deprecated)]
    pub max_torque: Option<f64>,
    pub converged: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DisplaySelection {
    pub active_quantity_id: String,
    pub view_mode: DisplayViewMode,
    pub field_component: FieldComponent,
    pub colormap: String,
    pub auto_contrast: bool,
    pub contrast_min: Option<f64>,
    pub contrast_max: Option<f64>,
    pub vector_glyphs: bool,
    pub vector_density: u32,
    pub slice_mode: String,
    pub slice_layer: i32,
    pub max_points: u32,
    pub x_chosen_size: u32,
    pub y_chosen_size: u32,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DomainSummary {
    pub generation_id: String,
    pub discretization: String,
    pub cell_count: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_scene_revision: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ResourceRevisionMap {
    pub topology_revision: u64,
    pub field_catalog_revision: u64,
    pub field_revision: u64,
    pub slice_revision: u64,
    pub artifact_revision: u64,
    pub command_completion_revision: u64,
    pub fields_revision: u64,
    pub scalars_revision: u64,
    pub domain_generation_id: String,
    pub artifacts_revision: u64,
    pub engine_log_revision: u64,
    pub solver_profile_revision: u64,
    pub display_revision: u64,
    pub workspace_revision: u64,
    pub mesh_revision: u64,
    pub mesh_build_revision: u64,
    pub commands_revision: u64,
    pub stages_revision: u64,
    pub simulation_preparation_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_revision: Option<u64>,
    #[serde(default)]
    pub script_revision: u64,
    #[serde(default)]
    pub session_files_revision: u64,
    pub visualization_state_revision: u64,
    /// Independent revision of the lightweight per-object modal visualization composition.
    pub mode_composition_revision: u64,
    pub region_topology_revision: u64,
    pub region_membership_revision: u64,
    pub region_coefficients_revision: u64,
    pub region_initial_state_revision: u64,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CapabilityMap {
    pub structured_grid: bool,
    pub explicit_topology: bool,
    pub binary_fields: bool,
    pub cell_fields: bool,
    pub node_fields: bool,
    pub scalar_history: bool,
    pub eigen_modes: bool,
    pub gpu_telemetry: bool,
    pub preview_2d: bool,
    pub preview_3d: bool,
    pub algorithms_available: Vec<String>,
    /// Supported file formats for field-state imports (`POST /v2/sessions/current/persistence/field-states/imports`).
    #[serde(default)]
    pub field_state_import_formats: Vec<String>,
    /// Planner-owned operation gating for the currently resolved execution lane.
    pub active_lane: ActiveLaneCapabilitySnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_authoring: Option<TransportAuthoringCapabilityMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mtj_authoring: Option<MtjAuthoringCapabilityMap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_authoring: Option<ScriptAuthoringCapabilityMap>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActiveLaneCapabilityState {
    Supported,
    SemanticOnly,
    Deferred,
    Unsupported,
    Stale,
}

/// Stable machine-readable classification for an active-lane operation reason.
/// Human-readable `reason` text may evolve without changing UI behavior.
#[derive(Debug, Serialize, Deserialize, ToSchema, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActiveLaneCapabilityReasonCode {
    CapabilitySupported,
    CapabilitySemanticOnly,
    CapabilityDeferred,
    CapabilityUnsupported,
    CapabilityStale,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneOperationCapability {
    pub state: ActiveLaneCapabilityState,
    pub reason_code: ActiveLaneCapabilityReasonCode,
    pub reason: String,
    pub requires: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneIdentity {
    pub backend: String,
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneCapabilitySource {
    /// `planner` when the snapshot is backed by resolved planner capabilities;
    /// `unavailable` when status must fail closed.
    pub kind: String,
    pub capability_profile_version: Option<String>,
    pub engine_id: Option<String>,
    /// Provenance of `authored`: canonical ProblemIR runtime selection.
    pub authored_intent: String,
    /// Provenance of `requested`: runtime resolution after launch overrides.
    pub effective_request: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneQualification {
    /// Capability availability does not imply scientific qualification.
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneFallback {
    pub occurred: bool,
    pub original_engine: String,
    pub fallback_engine: String,
    pub reason: String,
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveLaneCapabilitySnapshot {
    pub schema_version: String,
    pub authored: ActiveLaneIdentity,
    /// Effective execution request after launcher/environment overrides.
    pub requested: ActiveLaneIdentity,
    pub resolved: Option<ActiveLaneIdentity>,
    pub fallback: Option<ActiveLaneFallback>,
    pub source: ActiveLaneCapabilitySource,
    pub qualification: ActiveLaneQualification,
    pub operations: BTreeMap<String, ActiveLaneOperationCapability>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct TransportAuthoringCapability {
    pub status: String,
    pub authoring_allowed: bool,
    pub reason: String,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct TransportAuthoringCapabilityMap {
    pub contract_version: String,
    pub m1_one_way_steady: TransportAuthoringCapability,
    pub m2_reciprocal: TransportAuthoringCapability,
    pub m3_transient: TransportAuthoringCapability,
    pub gpu: TransportAuthoringCapability,
    pub single_precision: TransportAuthoringCapability,
    pub hybrid: TransportAuthoringCapability,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjAuthoringCapability {
    pub status: String,
    pub authoring_allowed: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MtjAuthoringCapabilityMap {
    pub contract_version: String,
    /// Authoring parity does not promote scientific runtime qualification (`unvalidated` here).
    pub validation_state: String,
    pub interlayer_exchange: MtjAuthoringCapability,
    pub exchange_bias: MtjAuthoringCapability,
    pub interfacial_anisotropy: MtjAuthoringCapability,
    pub voronoi_granular: MtjAuthoringCapability,
    pub tunnel_barrier: MtjAuthoringCapability,
    pub external_circuit: MtjAuthoringCapability,
    pub mtj_sweeps: MtjAuthoringCapability,
    pub fdm_multilayer_cpu: MtjAuthoringCapability,
    pub fdm_multilayer_gpu: MtjAuthoringCapability,
    pub fem_swept_prism_cpu: MtjAuthoringCapability,
    pub fem_swept_prism_gpu: MtjAuthoringCapability,
    pub thermal_sllg: MtjAuthoringCapability,
    pub valet_fert_3d: MtjAuthoringCapability,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ScriptAuthoringCapabilityMap {
    pub dsl_schema_version: String,
    pub surgical_sync: bool,
    pub scene_history_capacity: usize,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EnergySummary {
    pub total: Option<f64>,
    pub exchange: Option<f64>,
    pub demag: Option<f64>,
    pub zeeman: Option<f64>,
    pub anisotropy: Option<f64>,
    pub dmi: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct MetricsSummary {
    pub uptime_seconds: u64,
    pub total_steps: u64,
    /// Deprecated compatibility alias of the diagnostics end-to-end rate.
    #[schema(deprecated)]
    pub steps_per_second: Option<f64>,
}
