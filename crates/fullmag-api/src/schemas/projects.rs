//! Project-document transport schemas.
//!
//! These endpoints carry a validated `.fms` archive as bytes encoded in JSON.
//! They do not publish a filesystem target and do not touch a runtime session;
//! durable Save remains owned by the repository adapter selected by the host.

use fullmag_session::{
    FmsObservationState, FmsTaskCatalogEntry, FmsTaskLifecycle, FmsTaskReadiness,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use utoipa::ToSchema;

pub(crate) use crate::resource_limits::PROJECT_ARCHIVE_MAX_BYTES;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectCreateRequest {
    /// User-facing project name. It is the only authoring input accepted by
    /// the first bytes-only create operation.
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectArchiveRequest {
    /// Stable label used for diagnostics; it is not a filesystem path.
    pub display_name: String,
    /// Base64-encoded `.fms` archive bytes.
    pub archive_base64: String,
}

/// Runtime-free authoring update for a portable project archive.  The scene
/// map is parsed through the typed `fullmag_authoring::SceneDocument` contract
/// by the handler; the surrounding archive remains source-preserving.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectAuthoringUpdateRequest {
    /// Stable label used for diagnostics; it is not a filesystem path.
    pub display_name: String,
    /// Base64-encoded `.fms` archive bytes.
    pub archive_base64: String,
    /// Project identity observed by the caller.
    pub expected_project_id: String,
    /// Definition revision observed by the caller.
    pub expected_revision: u64,
    /// Complete typed `scene.v2` document supplied by the authoring surface.
    pub scene_document: BTreeMap<String, serde_json::Value>,
    /// Optional applied working Python script (`S2_applied`) persisted to
    /// `project/source.py` (archiving previous versions under `project/source-history/{sha256}.py`
    /// while leaving archival `project/source/script.py` strictly immutable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub applied_source: Option<String>,
}

/// Complete immutable submission inputs. The server parses the JSON objects
/// into their versioned application, authoring and planner contracts.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRunSubmitRequest {
    /// Exact base64-encoded portable project archive accepted for this run.
    pub archive_base64: String,
    /// Versioned `run_intent.v1` object; parsed and validated by the application contract.
    pub run_intent: BTreeMap<String, serde_json::Value>,
    /// Versioned `study_plan.v1/v2/v3/v4`; v4 adds typed inspection operations and captured source.
    pub study_plan: BTreeMap<String, serde_json::Value>,
    /// Immutable study catalog: legacy v1, or v2 with pinned execution profiles and field origins.
    pub study_problem_catalog: BTreeMap<String, serde_json::Value>,
    /// Explicit immutable asset ID to path inside `project/assets/`.
    pub asset_paths: BTreeMap<String, String>,
}

/// Immutable independent batch submission. The server deserializes
/// `batch_request` into the versioned application contract before accepting it.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectBatchSubmitRequest {
    /// Exact base64-encoded portable project archive accepted for this batch.
    pub archive_base64: String,
    /// Client intent key used to recover an ACK after a timeout.
    pub idempotency_key: String,
    /// Versioned `BatchExpansionRequest` object, including template and axes.
    pub batch_request: BTreeMap<String, serde_json::Value>,
    /// Versioned immutable StudyPlan used by the batch template.
    pub study_plan: BTreeMap<String, serde_json::Value>,
    /// Immutable StudyProblemCatalog pinned by the batch template.
    pub study_problem_catalog: BTreeMap<String, serde_json::Value>,
    /// Explicit immutable asset ID to path inside `project/assets/`.
    pub asset_paths: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchSubmitResource {
    pub disposition: ProjectRunSubmitDisposition,
    pub batch_id: String,
    /// Logical digest stored in the expansion manifest.
    pub manifest_sha256: String,
    pub case_count: u64,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams, ToSchema)]
pub(crate) struct ProjectBatchListQuery {
    /// Page size, from 1 to 100; defaults to 50.
    pub limit: Option<u32>,
    /// Last BatchId returned on the previous page.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchListResource {
    pub project_id: String,
    pub batches: Vec<ProjectBatchSummaryResource>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchSummaryResource {
    pub batch_id: String,
    pub accepted_at: String,
    pub manifest_sha256: String,
    pub case_count: u64,
    pub max_parallel_cases: Option<u32>,
    pub failure_policy: ProjectBatchFailurePolicy,
    /// Committed `next_case_index` watermark; a durable child may be visible in
    /// Cases before this cursor advances after publication.
    pub published_case_count: u64,
    /// Revision used to fence pause, resume, and cancel-admission commands.
    pub command_revision: u64,
    /// State of the committed expansion cursor, which can lag a durable child.
    pub expansion_state: ProjectBatchExpansionState,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectBatchFailurePolicy {
    ContinueIndependent,
    StopAdmission,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectBatchExpansionState {
    Pending,
    Expanding,
    Complete,
    Stopped,
    Paused,
    Cancelled,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectBatchCommandRequest {
    pub command_id: String,
    pub expected_revision: u64,
    pub action: ProjectBatchCommandAction,
    pub reason: String,
    /// Required only when action is `retry`; targets one task in one stable batch case.
    #[serde(default)]
    pub retry: Option<ProjectBatchRetryRequest>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectBatchCommandAction {
    PauseAdmission,
    ResumeAdmission,
    CancelAdmission,
    Retry,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectBatchRetryRequest {
    pub case_id: String,
    pub task_id: String,
    pub retry_id: String,
    #[schema(minimum = 1)]
    pub expected_catalog_revision: u64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectBatchCommandDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchCommandResource {
    pub disposition: ProjectBatchCommandDisposition,
    pub batch_id: String,
    pub command_id: String,
    pub action: ProjectBatchCommandAction,
    pub revision: u64,
    pub command_revision: u64,
    pub expansion_state: ProjectBatchExpansionState,
    /// Present when the command creates or replays one case task attempt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry: Option<ProjectBatchRetryResource>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchRetryResource {
    pub case_id: String,
    pub task: ProjectRunTaskRetryResource,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams, ToSchema)]
pub(crate) struct ProjectBatchCasesQuery {
    /// Page size, from 1 to 100; defaults to 50.
    pub limit: Option<u32>,
    /// Last CaseId returned on the previous page.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchCasesResource {
    pub batch_id: String,
    /// Axis names and canonical units for the parameter tuples in this manifest.
    pub axes: Vec<ProjectBatchAxisSummaryResource>,
    pub cases: Vec<ProjectBatchCaseSummaryResource>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchAxisSummaryResource {
    pub name: String,
    pub canonical_unit: String,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectBatchCaseState {
    /// No durable child RunIntent is published for this case yet.
    PendingExpansion,
    /// The child RunIntent is published, but its task catalog is not present.
    PendingMaterialization,
    /// The child task catalog is durable; task lifecycle is reported below.
    Materialized,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchCaseSummaryResource {
    pub case_id: String,
    pub planned_run_id: String,
    pub parameter_tuple: BTreeMap<String, serde_json::Value>,
    pub state: ProjectBatchCaseState,
    /// Present only when the durable child intent matches this batch case.
    pub published_run: Option<ProjectBatchCasePublishedRunResource>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchCasePublishedRunResource {
    /// Run identity confirmed by the durable child RunIntent.
    pub run_id: String,
    pub catalog_state: ProjectRunCatalogState,
    pub catalog_revision: Option<u64>,
    pub tasks: Vec<ProjectBatchCaseTaskSummaryResource>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectBatchCaseTaskSummaryResource {
    pub task_id: String,
    pub lifecycle: ProjectRunTaskLifecycle,
    /// True when a durable pre-claim cancellation request exists for this task.
    pub cancellation_requested: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunSubmitResource {
    pub disposition: ProjectRunSubmitDisposition,
    /// Reflects whether the durable task catalog exists at response time.
    pub execution_state: ProjectRunExecutionState,
    pub run_id: String,
    pub payload_fingerprint: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunResource {
    pub project_id: String,
    pub run_id: String,
    pub payload_fingerprint: String,
    pub scheduling_priority: i32,
    pub requested_execution: ProjectRunRequestedExecutionResource,
    pub catalog_state: ProjectRunCatalogState,
    pub catalog_revision: Option<u64>,
    pub tasks: Vec<ProjectRunTaskResource>,
}

#[derive(Debug, Clone, Deserialize, utoipa::IntoParams, ToSchema)]
pub(crate) struct ProjectRunListQuery {
    /// Page size, from 1 to 100; defaults to 50.
    pub limit: Option<u32>,
    /// Opaque next_cursor returned on the previous page.
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunListResource {
    pub project_id: String,
    pub runs: Vec<ProjectRunSummaryResource>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunSummaryResource {
    pub run_id: String,
    pub accepted_at: String,
    pub payload_fingerprint: String,
    pub scheduling_priority: i32,
    pub requested_execution: ProjectRunRequestedExecutionResource,
    pub catalog_state: ProjectRunCatalogState,
    pub catalog_revision: Option<u64>,
    pub task_count: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunRequestedExecutionResource {
    pub backend: String,
    pub device: String,
    pub precision: String,
    pub mode: String,
    pub minimum_resources: Option<ProjectRunMinimumResourceBudgetResource>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunMinimumResourceBudgetResource {
    pub cpu_millis: u64,
    pub memory_bytes: u64,
    pub gpu_memory_bytes: u64,
    pub storage_bytes: u64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunCatalogState {
    PendingMaterialization,
    Materialized,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskResource {
    pub task_id: String,
    pub input_fingerprint: String,
    pub lifecycle: ProjectRunTaskLifecycle,
    pub readiness: ProjectRunTaskReadiness,
    pub observation: Option<ProjectRunObservationState>,
    pub attempt_id: Option<String>,
    pub ownership_epoch: Option<u64>,
    pub resolved_input_fingerprint: Option<String>,
    pub artifact_ids: Vec<String>,
    pub resource_id: Option<String>,
    pub accepted_state_ref: Option<crate::schemas::common::AcceptedStateRefResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(required = false, nullable = false)]
    pub execution: Option<ProjectRunTaskExecutionResource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancellation_intent: Option<ProjectRunTaskCancellationSummary>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskExecutionResource {
    pub step_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(
        required = false,
        nullable = false,
        value_type = crate::schemas::compute_preview::ExecutionMaterializationSchema
    )]
    pub materialization: Option<fullmag_ir::MaterializedExecutionRequestIR>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskCancellationSummary {
    pub cancellation_id: String,
    pub reason: String,
    pub expected_catalog_revision: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunTaskLifecycle {
    Accepted,
    Queued,
    Preparing,
    Running,
    Stopping,
    Succeeded,
    Failed,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum ProjectRunTaskReadiness {
    Ready,
    Blocked { reason: String },
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunObservationState {
    Live,
    Stale,
    Disconnected,
    Reconciling,
}

impl From<FmsTaskCatalogEntry> for ProjectRunTaskResource {
    fn from(task: FmsTaskCatalogEntry) -> Self {
        let lifecycle = ProjectRunTaskLifecycle::from(task.lifecycle);
        let readiness = match task.readiness {
            FmsTaskReadiness::Ready => ProjectRunTaskReadiness::Ready,
            FmsTaskReadiness::Blocked { reason } => ProjectRunTaskReadiness::Blocked { reason },
        };
        let observation = task.observation.map(|observation| match observation {
            FmsObservationState::Live => ProjectRunObservationState::Live,
            FmsObservationState::Stale => ProjectRunObservationState::Stale,
            FmsObservationState::Disconnected => ProjectRunObservationState::Disconnected,
            FmsObservationState::Reconciling => ProjectRunObservationState::Reconciling,
        });
        Self {
            task_id: task.task_id,
            input_fingerprint: task.input_fingerprint,
            lifecycle,
            readiness,
            observation,
            attempt_id: task.attempt_id,
            ownership_epoch: task.ownership_epoch,
            resolved_input_fingerprint: task.resolved_input_fingerprint,
            artifact_ids: task.artifact_ids,
            resource_id: task.resource_id,
            accepted_state_ref: None,
            execution: None,
            cancellation_intent: None,
        }
    }
}

impl From<FmsTaskLifecycle> for ProjectRunTaskLifecycle {
    fn from(lifecycle: FmsTaskLifecycle) -> Self {
        match lifecycle {
            FmsTaskLifecycle::Accepted => ProjectRunTaskLifecycle::Accepted,
            FmsTaskLifecycle::Queued => ProjectRunTaskLifecycle::Queued,
            FmsTaskLifecycle::Preparing => ProjectRunTaskLifecycle::Preparing,
            FmsTaskLifecycle::Running => ProjectRunTaskLifecycle::Running,
            FmsTaskLifecycle::Stopping => ProjectRunTaskLifecycle::Stopping,
            FmsTaskLifecycle::Succeeded => ProjectRunTaskLifecycle::Succeeded,
            FmsTaskLifecycle::Failed => ProjectRunTaskLifecycle::Failed,
            FmsTaskLifecycle::Cancelled => ProjectRunTaskLifecycle::Cancelled,
            FmsTaskLifecycle::Interrupted => ProjectRunTaskLifecycle::Interrupted,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunMaterializationResource {
    pub run_id: String,
    pub catalog_revision: u64,
    pub task_ids: Vec<String>,
    /// Task identities are durable, but preparation and scheduling are pending.
    pub execution_state: ProjectRunExecutionState,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRunTaskCancellationRequest {
    /// Stable operator-visible reason persisted in the request or Stop command.
    pub reason: String,
    /// Supply together with expected_catalog_revision for pre-claim cancellation.
    #[serde(default)]
    pub cancellation_id: Option<String>,
    #[serde(default)]
    pub expected_catalog_revision: Option<u64>,
}

/// Revision-fenced request to create a fresh attempt for one terminal task.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRunTaskRetryRequest {
    /// Stable idempotency identity for this operator retry request.
    pub retry_id: String,
    /// Catalog revision observed by the caller before requesting the retry.
    pub expected_catalog_revision: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskRetryResource {
    pub disposition: ProjectRunTaskRetryDisposition,
    pub run_id: String,
    pub task_id: String,
    pub retry_id: String,
    /// Attempt that was terminal when the retry was requested.
    pub previous_attempt_id: String,
    pub previous_ownership_epoch: u64,
    /// Retry ACK reports the durable task state, not solver completion.
    pub lifecycle: ProjectRunTaskLifecycle,
    pub catalog_revision: u64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunTaskRetryDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(untagged)]
pub(crate) enum ProjectRunTaskCancellationResource {
    Stop(ProjectRunTaskStopResource),
    Requested(ProjectRunTaskCancellationIntentResource),
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskCancellationIntentResource {
    pub disposition: ProjectRunTaskCancellationDisposition,
    pub run_id: String,
    pub task_id: String,
    pub cancellation_id: String,
    pub cancellation_state: ProjectRunTaskCancellationState,
    pub lifecycle: ProjectRunTaskLifecycle,
    pub catalog_revision: u64,
    pub expected_catalog_revision: u64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunTaskCancellationState {
    Requested,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunTaskStopResource {
    pub disposition: ProjectRunTaskCancellationDisposition,
    pub run_id: String,
    pub task_id: String,
    pub command_id: String,
    pub lifecycle: ProjectRunTaskLifecycle,
    pub catalog_revision: u64,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunTaskCancellationDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunSubmitDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectRunExecutionState {
    PendingMaterialization,
    PendingPreparation,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum ProjectDocumentMode {
    ReadWrite,
    ReadOnly { reason: String },
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectMigrationResource {
    pub source_schema: String,
    pub target_schema: String,
    pub migrated: bool,
    pub can_write: bool,
    pub warnings: Vec<String>,
    pub preserved_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectArchiveDurability {
    MemoryOnly,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectDocumentResource {
    pub project_id: String,
    pub name: String,
    pub schema_version: String,
    pub revision: u64,
    pub persisted_revision: Option<u64>,
    pub dirty: bool,
    pub mode: ProjectDocumentMode,
    pub source_hash: Option<String>,
    pub migration: ProjectMigrationResource,
    /// Validated runtime-free authoring scene, available only on eligible Open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authoring_scene_document: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// Canonical or source-preserving `.fms` bytes for the next host adapter.
    pub archive_base64: String,
    /// Bytes-only transport never claims filesystem or power-loss durability.
    pub durability: ProjectArchiveDurability,
}

/// Largest script text accepted by `POST /v2/persistence/projects/from-script`.
pub(crate) const SCRIPT_IMPORT_MAX_BYTES: usize = crate::resource_limits::SCRIPT_TEXT_IMPORT_MAX_BYTES as usize;

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectFromScriptSource {
    /// File name shown in provenance; it is not a filesystem path.
    pub name: String,
    /// UTF-8 Python source, at most 1 MiB.
    pub text: String,
}

/// Explicit statement that the person agreed to run the script.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectFromScriptConsent {
    /// Must be `true`: the operation executes the script in the Python helper.
    pub executed_by_user: bool,
}

/// One-time decision for an exact, preflighted script import. The server
/// re-captures the inputs and checks the current workspace policy before it
/// consumes this approval.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectFromScriptLimitConsent {
    pub approval_id: String,
    /// The policy revision observed after the user's explicit decision. For
    /// `raise_and_continue`, this is the revision returned by the limits PATCH.
    pub expected_policy_revision: u64,
    pub action: ProjectFromScriptLimitConsentAction,
}

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProjectFromScriptLimitConsentAction {
    ContinueOnce,
    RaiseAndContinue,
}

/// Turns a Python script into a project. The operation EXECUTES the script in
/// the Python helper (same trust model as a script run), so the request must
/// carry explicit consent.
///
/// Provide exactly one of `source` (inline UTF-8 text up to 1 MiB),
/// `script_item_id` (or alias `workspace_item_id`, referencing a registered
/// script in `workspace.db` within `DataRootPolicy`, up to 8 MiB), or
/// `server_path` (a server-side `.py` file inside `DataRootPolicy` or the
/// active `session_dir`, up to 8 MiB).
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub(crate) struct ProjectFromScriptRequest {
    /// Inline UTF-8 script text (at most 1 MiB).
    #[serde(default)]
    pub source: Option<ProjectFromScriptSource>,
    /// Registered workspace script item id (decimal string; alias `workspace_item_id`).
    #[serde(default, alias = "workspace_item_id")]
    pub script_item_id: Option<String>,
    /// Server-side `.py` script path inside `DataRootPolicy` or the active `session_dir`.
    #[serde(default)]
    pub server_path: Option<String>,
    /// Project name; defaults to the script file stem.
    #[serde(default)]
    pub project_name: Option<String>,
    /// Where the script came from (for example `template:umag-sp1`,
    /// `mx3:model.mx3`, `script_file`); recorded in `script.json`.
    #[serde(default)]
    pub origin: Option<String>,
    #[serde(default)]
    pub consent: Option<ProjectFromScriptConsent>,
    /// Request-specific consent returned by an over-budget preflight. It is
    /// bound to the exact script and captured dependency bytes.
    #[serde(default)]
    pub limit_consent: Option<ProjectFromScriptLimitConsent>,
}

/// A preflight result returned with HTTP 409. `approval_id` is present when
/// this exact request has an available one-time decision.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectFromScriptLimitGateResource {
    pub code: String,
    pub message: String,
    #[schema(required = true, nullable = true)]
    pub approval_id: Option<String>,
    pub policy_revision: u64,
    /// SHA-256 identity of the operation and its exact captured content.
    pub content_sha256: String,
    pub warnings: Vec<crate::resource_limits::LimitWarning>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ScriptRoundTripState {
    /// The scene re-rendered to Python lowers to the same key physics fields.
    Verified,
    /// The re-rendered script differs or does not lower; the notes say how.
    Failed,
    /// The comparison could not run; the notes say why.
    NotChecked,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ScriptFidelityResource {
    /// The helper exported a SceneDocument from the script.
    pub scene_exported: bool,
    pub round_trip: ScriptRoundTripState,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectScriptImportResource {
    pub name: String,
    pub sha256: String,
    pub origin: String,
    pub exported_at: String,
    /// Archive path of the embedded original script.
    pub script_path: String,
    pub fidelity: ScriptFidelityResource,
}

/// The created project (same fields as create/open) plus what was imported.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectFromScriptResource {
    /// Exact authoring scene embedded in this archive; new imports always provide it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene_document: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(flatten)]
    pub project: ProjectDocumentResource,
    pub script_import: ProjectScriptImportResource,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectRunIntentRequest {
    pub archive_base64: String,
    /// Revision of the exact archived definition observed by the author.
    pub expected_revision: u64,
    /// Explicit RunIntentAuthoring: run_id, idempotency_key, parameters, seeds,
    /// dependencies, scheduling_priority and requested_execution. No defaults
    /// or identities are inferred from a live session.
    pub run_authoring: BTreeMap<String, serde_json::Value>,
    pub study_plan: BTreeMap<String, serde_json::Value>,
    pub study_problem_catalog: BTreeMap<String, serde_json::Value>,
    pub asset_paths: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub(crate) struct ProjectRunIntentResource {
    pub project_id: String,
    pub definition_revision: u64,
    pub payload_fingerprint: String,
    /// Canonical run_intent.v1 for the existing Submit operation. Submit must
    /// receive the same archive, Study, catalog and asset bindings. It repeats
    /// validation and checks published profiles before durable acceptance.
    pub run_intent: BTreeMap<String, serde_json::Value>,
}
