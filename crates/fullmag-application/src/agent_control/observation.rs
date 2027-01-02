//! Closed transport-neutral query, observation, and domain-error DTOs for
//! `fullmag.mcp.observer.v1`.
//!
//! No Axum types, no arbitrary `serde_json::Value` escape hatches, no host paths,
//! no raw Python/STL payloads, and no unredacted log strings appear in these types.

use crate::agent_control::identity::{
    validate_cursor_handle, validate_domain_id, validate_sha256_hex, DecimalU64, FiniteF64,
    IdentityError, LiveRef, ObserverPermission,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::{self, Display};

/// Default page size for paginated observer queries (`fm_get_model`, `fm_get_diagnostics`).
pub const DEFAULT_PAGE_LIMIT: u8 = 10;

/// Maximum page size for paginated observer queries.
pub const MAX_PAGE_LIMIT: u8 = 25;

/// Maximum number of stage identifiers returned in `fm_get_session` / `fm_get_solver_status`.
pub const MAX_STAGE_IDS: usize = 25;

/// Maximum number of diagnostic records scanned in memory per `fm_get_diagnostics` call.
pub const MAX_DIAGNOSTICS_SCAN: u32 = 100;

/// Maximum number of scalar quantity IDs requested/returned in `fm_get_results`.
pub const MAX_RESULT_SCALARS: usize = 8;

/// Maximum number of opaque stage result references returned in `fm_get_results`.
pub const MAX_RESULT_REFS: usize = 25;

// ---------------------------------------------------------------------------
// Queries (exact 8 variants for observer.v1)
// ---------------------------------------------------------------------------

/// Input arguments for `fm_get_model`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelQuery {
    pub expected: LiveRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
}

/// Input arguments for `fm_get_script`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptQuery {
    pub expected: LiveRef,
}

/// Input arguments for `fm_get_execution`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionQuery {
    pub expected: LiveRef,
}

/// Input arguments for `fm_get_solver_status`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolverStatusQuery {
    pub expected: LiveRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
}

/// Input arguments for `fm_get_performance`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceQuery {
    pub expected: LiveRef,
}

/// Severity filter accepted by `fm_get_diagnostics`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverityFilter {
    Warning,
    Error,
    #[default]
    All,
}

/// Input arguments for `fm_get_diagnostics`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsQuery {
    pub expected: LiveRef,
    #[serde(default)]
    pub severity: DiagnosticSeverityFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
}

/// Input arguments for `fm_get_results`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultsQuery {
    pub expected: LiveRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantity_ids: Option<Vec<String>>,
}

/// Closed 8-variant query enum corresponding 1:1 with the `observer.v1` tool catalog.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadQuery {
    GetSession,
    GetModel(ModelQuery),
    GetScript(ScriptQuery),
    GetExecution(ExecutionQuery),
    GetSolverStatus(SolverStatusQuery),
    GetPerformance(PerformanceQuery),
    GetDiagnostics(DiagnosticsQuery),
    GetResults(ResultsQuery),
}

impl ReadQuery {
    pub const fn tool_name(&self) -> &'static str {
        match self {
            Self::GetSession => "fm_get_session",
            Self::GetModel(_) => "fm_get_model",
            Self::GetScript(_) => "fm_get_script",
            Self::GetExecution(_) => "fm_get_execution",
            Self::GetSolverStatus(_) => "fm_get_solver_status",
            Self::GetPerformance(_) => "fm_get_performance",
            Self::GetDiagnostics(_) => "fm_get_diagnostics",
            Self::GetResults(_) => "fm_get_results",
        }
    }

    pub const fn required_permission(&self) -> ObserverPermission {
        match self {
            Self::GetSession => ObserverPermission::SessionRead,
            Self::GetModel(_) => ObserverPermission::ModelSummary,
            Self::GetScript(_) => ObserverPermission::ScriptMetadata,
            Self::GetExecution(_) => ObserverPermission::ExecutionRead,
            Self::GetSolverStatus(_) => ObserverPermission::SolverRead,
            Self::GetPerformance(_) => ObserverPermission::PerformanceRead,
            Self::GetDiagnostics(_) => ObserverPermission::DiagnosticsSummary,
            Self::GetResults(_) => ObserverPermission::ResultsSummary,
        }
    }

    pub const fn expected_source(&self) -> ObservationSource {
        match self {
            Self::GetSession => ObservationSource::LiveSession,
            Self::GetModel(_) => ObservationSource::SceneDocument,
            Self::GetScript(_) => ObservationSource::AppliedScript,
            Self::GetExecution(_) => ObservationSource::ExecutionIdentity,
            Self::GetSolverStatus(_) => ObservationSource::StageExecution,
            Self::GetPerformance(_) => ObservationSource::ProfilerWindow,
            Self::GetDiagnostics(_) => ObservationSource::SessionDiagnostics,
            Self::GetResults(_) => ObservationSource::ScalarAndStageResults,
        }
    }

    pub fn expected_ref(&self) -> Option<&LiveRef> {
        match self {
            Self::GetSession => None,
            Self::GetModel(q) => Some(&q.expected),
            Self::GetScript(q) => Some(&q.expected),
            Self::GetExecution(q) => Some(&q.expected),
            Self::GetSolverStatus(q) => Some(&q.expected),
            Self::GetPerformance(q) => Some(&q.expected),
            Self::GetDiagnostics(q) => Some(&q.expected),
            Self::GetResults(q) => Some(&q.expected),
        }
    }

    /// Validate domain constraints on query parameters before reaching `Observer::read`.
    pub fn validate(&self) -> Result<(), ReadError> {
        if let Some(expected) = self.expected_ref() {
            expected
                .validate()
                .map_err(|_| ReadError::InvalidFilter)?;
        }
        match self {
            Self::GetSession | Self::GetScript(_) | Self::GetExecution(_) | Self::GetPerformance(_) => Ok(()),
            Self::GetModel(q) => {
                if q.object_id.is_some() && q.cursor.is_some() {
                    return Err(ReadError::InvalidFilter);
                }
                if let Some(ref object_id) = q.object_id {
                    validate_domain_id(object_id, "object_id")
                        .map_err(|_| ReadError::InvalidFilter)?;
                }
                if let Some(ref cursor) = q.cursor {
                    validate_cursor_handle(cursor).map_err(|_| ReadError::InvalidCursor)?;
                }
                if let Some(limit) = q.limit {
                    if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
                        return Err(ReadError::InvalidFilter);
                    }
                }
                Ok(())
            }
            Self::GetSolverStatus(q) => {
                if let Some(ref stage_id) = q.stage_id {
                    validate_domain_id(stage_id, "stage_id")
                        .map_err(|_| ReadError::InvalidFilter)?;
                }
                Ok(())
            }
            Self::GetDiagnostics(q) => {
                if let Some(limit) = q.limit {
                    if !(1..=MAX_PAGE_LIMIT).contains(&limit) {
                        return Err(ReadError::InvalidFilter);
                    }
                }
                Ok(())
            }
            Self::GetResults(q) => {
                if let Some(ref stage_id) = q.stage_id {
                    validate_domain_id(stage_id, "stage_id")
                        .map_err(|_| ReadError::InvalidFilter)?;
                }
                if let Some(ref ids) = q.quantity_ids {
                    if ids.is_empty() || ids.len() > MAX_RESULT_SCALARS {
                        return Err(ReadError::InvalidFilter);
                    }
                    for id in ids {
                        validate_domain_id(id, "quantity_id")
                            .map_err(|_| ReadError::InvalidFilter)?;
                    }
                }
                Ok(())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Shared Observation Envelope Primitives
// ---------------------------------------------------------------------------

/// Availability state required on every observer response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    Available,
    Partial,
    Unavailable,
}

/// Authoritative in-memory source backing an observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservationSource {
    LiveSession,
    SceneDocument,
    AppliedScript,
    ExecutionIdentity,
    StageExecution,
    ProfilerWindow,
    SessionDiagnostics,
    ScalarAndStageResults,
}

/// Closed allowlist of structured warning/unavailability reason codes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningCode {
    SceneNotLoaded,
    NoAppliedScript,
    NoRun,
    NoStageExecution,
    ProfileDisabled,
    NoClosedWindow,
    SourceUnverified,
    ExecutionUnverified,
    ResolutionIncomplete,
    WorkerStartedSolveUnconfirmed,
    StageListTruncated,
    DiagnosticsScanTruncated,
    ResultsRefsTruncated,
    ScalarLineageMismatch,
    QuantityUnavailable,
    ScriptSceneDriftUnknown,
    ObjectNotFound,
    MetricUnrepresented,
}

// ---------------------------------------------------------------------------
// 1. fm_get_session
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSourceAvailability {
    pub scene_loaded: bool,
    pub script_applied: bool,
    pub run_present: bool,
    pub stage_execution_present: bool,
    pub solver_profile_present: bool,
    pub scalars_present: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OperationAvailability {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_code: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionActiveLaneSummary {
    pub authored_backend: String,
    pub requested_backend: String,
    pub resolved_backend: Option<String>,
    pub operations: BTreeMap<String, OperationAvailability>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSummary {
    pub session_status: String,
    pub runtime_status: String,
    pub connectivity_status: String,
    pub active_stage_id: Option<String>,
    pub stage_ids: Vec<String>,
    pub stage_ids_truncated: bool,
    pub sources: SessionSourceAvailability,
    pub api_version: String,
    pub catalog_version: String,
    pub active_lane: SessionActiveLaneSummary,
}

// ---------------------------------------------------------------------------
// 2. fm_get_model
// ---------------------------------------------------------------------------

/// Strictly allowlisted SI material parameters exported by `fm_get_model`.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum AllowedSiParameter {
    #[serde(rename = "Ms")]
    Ms,
    #[serde(rename = "Aex")]
    Aex,
    #[serde(rename = "A_perp")]
    APerp,
    #[serde(rename = "alpha")]
    Alpha,
    #[serde(rename = "Ku1")]
    Ku1,
    #[serde(rename = "Ku2")]
    Ku2,
    #[serde(rename = "Kc1")]
    Kc1,
    #[serde(rename = "Kc2")]
    Kc2,
    #[serde(rename = "Kc3")]
    Kc3,
    #[serde(rename = "Dind")]
    Dind,
    #[serde(rename = "Dbulk")]
    Dbulk,
    #[serde(rename = "Tc")]
    Tc,
    #[serde(rename = "density_kg_m3")]
    DensityKgM3,
    #[serde(rename = "youngs_modulus_pa")]
    YoungsModulusPa,
    #[serde(rename = "poissons_ratio")]
    PoissonsRatio,
}

impl AllowedSiParameter {
    pub const fn unit(self) -> &'static str {
        match self {
            Self::Ms => "A/m",
            Self::Aex | Self::APerp => "J/m",
            Self::Alpha | Self::PoissonsRatio => "1",
            Self::Ku1 | Self::Ku2 | Self::Kc1 | Self::Kc2 | Self::Kc3 => "J/m^3",
            Self::Dind | Self::Dbulk => "J/m^2",
            Self::Tc => "K",
            Self::DensityKgM3 => "kg/m^3",
            Self::YoungsModulusPa => "Pa",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SiParameterValue {
    pub value: FiniteF64,
    pub unit: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelMaterialSummary {
    pub material_id: String,
    pub material_class: String,
    pub si_parameters: BTreeMap<AllowedSiParameter, SiParameterValue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelObjectSummary {
    pub object_id: String,
    pub role: String,
    pub geometry_kind: String,
    pub material_ref: Option<ModelMaterialSummary>,
    pub physics_modules: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSummary {
    pub total_objects: DecimalU64,
    pub objects: Vec<ModelObjectSummary>,
}

// ---------------------------------------------------------------------------
// 3. fm_get_script
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptSourceKind {
    GeneratedCanonical,
    UserApplied,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptSceneSyncState {
    Aligned,
    Diverged,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptDivergenceReason {
    SceneRevisionChanged,
    UnpatchedSceneDrift,
    MissingScene,
    Unknown,
}

/// Disk state is explicitly `Unknown` in `observer.v1` because cold reads never touch disk.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptDiskState {
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptMetadata {
    pub source_kind: ScriptSourceKind,
    pub content_sha256: String,
    pub script_revision: DecimalU64,
    pub linked_scene_revision: DecimalU64,
    pub current_scene_revision: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_scene_sha256: Option<String>,
    pub scene_sync_state: ScriptSceneSyncState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divergence_reason: Option<ScriptDivergenceReason>,
    pub disk_state: ScriptDiskState,
}

impl ScriptMetadata {
    pub fn validate(&self) -> Result<(), IdentityError> {
        validate_sha256_hex(&self.content_sha256)?;
        if let Some(ref sha) = self.generated_scene_sha256 {
            validate_sha256_hex(sha)?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 4. fm_get_execution
// ---------------------------------------------------------------------------

/// Canonical execution mode vocabulary matching `fullmag_ir::ExecutionMode`
/// (`strict | extended | hybrid`). Stage kinds such as `"relax"` are never valid modes.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionModeCode {
    Strict,
    Extended,
    Hybrid,
}

impl ExecutionModeCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Extended => "extended",
            Self::Hybrid => "hybrid",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "strict" => Some(Self::Strict),
            "extended" => Some(Self::Extended),
            "hybrid" => Some(Self::Hybrid),
            _ => None,
        }
    }
}

impl From<fullmag_ir::ExecutionMode> for ExecutionModeCode {
    fn from(value: fullmag_ir::ExecutionMode) -> Self {
        match value {
            fullmag_ir::ExecutionMode::Strict => Self::Strict,
            fullmag_ir::ExecutionMode::Extended => Self::Extended,
            fullmag_ir::ExecutionMode::Hybrid => Self::Hybrid,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionTier {
    pub backend: String,
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub mode: ExecutionModeCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent_source: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedExecutionTier {
    pub backend: String,
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub mode: ExecutionModeCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_override: Option<bool>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedExecutionTier {
    pub backend: String,
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub mode: ExecutionModeCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_kind: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutedExecutionTier {
    pub backend: String,
    pub discretization: String,
    pub device: String,
    pub precision: String,
    pub mode: ExecutionModeCode,
    pub attempt_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_identity: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionEvidence {
    pub worker_lifecycle_state: String,
    pub solve_started_proof: bool,
    pub attempt_bound_proof: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof_source: Option<String>,
    pub missing_evidence: Vec<WarningCode>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionFallbackRecord {
    pub occurred: bool,
    pub original_engine: String,
    pub fallback_engine: String,
    pub reason_code: String,
}

/// Planner/qualification vocabulary (preserved without collapsing into runtime detection).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualificationStatus {
    Supported,
    SemanticOnly,
    Deferred,
    Unsupported,
    Stale,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QualificationSummary {
    pub status: QualificationStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_ref: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionSummary {
    pub authored: Option<ExecutionTier>,
    pub requested: Option<RequestedExecutionTier>,
    pub resolved: Option<ResolvedExecutionTier>,
    pub executed: Option<ExecutedExecutionTier>,
    pub evidence: ExecutionEvidence,
    pub fallback: Option<ExecutionFallbackRecord>,
    pub qualification: QualificationSummary,
}

// ---------------------------------------------------------------------------
// 5. fm_get_solver_status
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StageStopReasonCode {
    Torque,
    Energy,
    MaxSteps,
    MaxPseudotime,
    MaxPhysicalTime,
    UserCancelled,
    BackendError,
    Gradient,
}

impl From<fullmag_ir::StageStopReason> for StageStopReasonCode {
    fn from(value: fullmag_ir::StageStopReason) -> Self {
        match value {
            fullmag_ir::StageStopReason::Torque => Self::Torque,
            fullmag_ir::StageStopReason::Energy => Self::Energy,
            fullmag_ir::StageStopReason::MaxSteps => Self::MaxSteps,
            fullmag_ir::StageStopReason::MaxPseudotime => Self::MaxPseudotime,
            fullmag_ir::StageStopReason::MaxPhysicalTime => Self::MaxPhysicalTime,
            fullmag_ir::StageStopReason::UserCancelled => Self::UserCancelled,
            fullmag_ir::StageStopReason::BackendError => Self::BackendError,
            fullmag_ir::StageStopReason::Gradient => Self::Gradient,
        }
    }
}

/// Strictly separated convergence/stop metric names with pinned SI units.
/// Never conflates `max_torque_Apm`, `max_torque_T`, and `max_rhs_norm_per_s`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum StageMetricName {
    #[serde(rename = "max_torque_Apm")]
    MaxTorqueApm,
    #[serde(rename = "max_torque_T")]
    MaxTorqueT,
    #[serde(rename = "max_rhs_norm_per_s")]
    MaxRhsNormPerS,
    #[serde(rename = "total_energy_plateau_range_J")]
    TotalEnergyPlateauRangeJ,
    #[serde(rename = "relaxation_time_s")]
    RelaxationTimeS,
    #[serde(rename = "steps")]
    Steps,
    #[serde(rename = "numerical_stagnation")]
    NumericalStagnation,
    #[serde(rename = "representability_stationary")]
    RepresentabilityStationary,
    #[serde(rename = "max_residual_l2")]
    MaxResidualL2,
    #[serde(rename = "residual_relative_l2")]
    ResidualRelativeL2,
    #[serde(rename = "ksp_residual_norm")]
    KspResidualNorm,
}

impl StageMetricName {
    pub const fn unit(self) -> &'static str {
        match self {
            Self::MaxTorqueApm => "A/m",
            Self::MaxTorqueT => "T",
            Self::MaxRhsNormPerS => "1/s",
            Self::TotalEnergyPlateauRangeJ => "J",
            Self::RelaxationTimeS => "s",
            Self::Steps
            | Self::NumericalStagnation
            | Self::RepresentabilityStationary
            | Self::MaxResidualL2
            | Self::ResidualRelativeL2
            | Self::KspResidualNorm => "1",
        }
    }
}

impl From<fullmag_ir::StageMetricKind> for StageMetricName {
    fn from(value: fullmag_ir::StageMetricKind) -> Self {
        match value {
            fullmag_ir::StageMetricKind::MaxTorqueApm => Self::MaxTorqueApm,
            fullmag_ir::StageMetricKind::TotalEnergyPlateauRangeJ => Self::TotalEnergyPlateauRangeJ,
            fullmag_ir::StageMetricKind::RelaxationTimeS => Self::RelaxationTimeS,
            fullmag_ir::StageMetricKind::Steps => Self::Steps,
            fullmag_ir::StageMetricKind::NumericalStagnation => Self::NumericalStagnation,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageMetric {
    pub name: StageMetricName,
    pub value: FiniteF64,
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<FiniteF64>,
}

impl StageMetric {
    pub fn new(name: StageMetricName, value: FiniteF64, threshold: Option<FiniteF64>) -> Self {
        Self {
            name,
            value,
            unit: name.unit().to_owned(),
            threshold,
        }
    }

    pub fn validate(&self) -> Result<(), IdentityError> {
        if self.unit != self.name.unit() {
            return Err(IdentityError::InvalidChars("metric.unit"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SolverStageSummary {
    pub stage_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_kind: Option<String>,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_time_seconds: Option<FiniteF64>,
    pub converged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<StageStopReasonCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<StageMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_tolerance_seconds: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_stage_ids: Vec<String>,
}

// ---------------------------------------------------------------------------
// 6. fm_get_performance
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRange {
    pub start_step: DecimalU64,
    pub end_step: DecimalU64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateMeasurement {
    pub value: FiniteF64,
    pub unit: String,
    pub source_revision: DecimalU64,
    pub window_step_count: DecimalU64,
    pub window_wall_time_ns: DecimalU64,
    pub window_scope: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageTimingsMs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_step_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rhs_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exchange_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub demag_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_fields_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrator_ms: Option<FiniteF64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_ms: Option<FiniteF64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformanceSummary {
    pub profiler_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_revision: Option<DecimalU64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_step_range: Option<StepRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solver_rate: Option<RateMeasurement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_to_end_rate: Option<RateMeasurement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_rate: Option<RateMeasurement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_timings_ms: Option<StageTimingsMs>,
}

// ---------------------------------------------------------------------------
// 7. fm_get_diagnostics
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SafeParamValue {
    Bool(bool),
    Int(i64),
    Uint(DecimalU64),
    Float(FiniteF64),
    Code(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticEntry {
    pub code: String,
    pub category: String,
    pub severity: DiagnosticSeverity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<DecimalU64>,
    pub safe_params: BTreeMap<String, SafeParamValue>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsPage {
    pub scanned_records: u32,
    pub unclassified_count: u32,
    pub entries: Vec<DiagnosticEntry>,
}

// ---------------------------------------------------------------------------
// 8. fm_get_results
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuantityValueStatus {
    Verified,
    Missing,
    Unlinked,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarQuantityEntry {
    pub quantity_id: String,
    pub unit: String,
    pub status: QuantityValueStatus,
    pub value: Option<FiniteF64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarObservation {
    pub run_id: String,
    pub attempt_id: Option<String>,
    pub ownership_epoch: Option<DecimalU64>,
    pub step: DecimalU64,
    pub time_seconds: Option<FiniteF64>,
    pub scalar_revision: DecimalU64,
    pub quantities: Vec<ScalarQuantityEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StageResultRef {
    pub ref_id: String,
    pub stage_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_sha256: Option<String>,
    pub availability: Availability,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultsSummary {
    pub stage_id: Option<String>,
    pub latest_scalar: Option<ScalarObservation>,
    pub stage_result_refs: Vec<StageResultRef>,
}

// ---------------------------------------------------------------------------
// Observation & ObservationData (8 closed variants)
// ---------------------------------------------------------------------------

/// Closed 8-variant data payload matching `ReadQuery`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ObservationData {
    Session(SessionSummary),
    Model(ModelSummary),
    Script(ScriptMetadata),
    Execution(ExecutionSummary),
    SolverStatus(SolverStageSummary),
    Performance(PerformanceSummary),
    Diagnostics(DiagnosticsPage),
    Results(ResultsSummary),
}

impl ObservationData {
    pub const fn expected_tool_name(&self) -> &'static str {
        match self {
            Self::Session(_) => "fm_get_session",
            Self::Model(_) => "fm_get_model",
            Self::Script(_) => "fm_get_script",
            Self::Execution(_) => "fm_get_execution",
            Self::SolverStatus(_) => "fm_get_solver_status",
            Self::Performance(_) => "fm_get_performance",
            Self::Diagnostics(_) => "fm_get_diagnostics",
            Self::Results(_) => "fm_get_results",
        }
    }
}

/// Transport-neutral observation returned by `Observer::read`.
#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub ref_pin: LiveRef,
    pub source: ObservationSource,
    pub revision: DecimalU64,
    pub availability: Availability,
    pub data: Option<ObservationData>,
    pub warnings: Vec<WarningCode>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}

impl Observation {
    /// Construct an `unavailable` observation (`data = None`) with explicit reason warnings.
    pub fn unavailable(
        ref_pin: LiveRef,
        source: ObservationSource,
        revision: DecimalU64,
        warnings: Vec<WarningCode>,
    ) -> Self {
        Self {
            ref_pin,
            source,
            revision,
            availability: Availability::Unavailable,
            data: None,
            warnings,
            truncated: false,
            next_cursor: None,
        }
    }
}

// ---------------------------------------------------------------------------
// Domain Errors
// ---------------------------------------------------------------------------

/// Closed set of domain read errors returned by `Observer::read`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadError {
    ScopeStale,
    InstanceChanged,
    GrantRevoked,
    RevisionConflict,
    RunChanged,
    AttemptChanged,
    StageRequired,
    InvalidFilter,
    InvalidCursor,
    ObservationBusy { retry_after_ms: Option<u32> },
    AdmissionClosed { retry_after_ms: Option<u32> },
    ResultTooLarge,
    IntegrityMismatch { diagnostic_id: String },
}

impl ReadError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ScopeStale => "scope_stale",
            Self::InstanceChanged => "instance_changed",
            Self::GrantRevoked => "scope_stale",
            Self::RevisionConflict => "revision_conflict",
            Self::RunChanged => "run_changed",
            Self::AttemptChanged => "attempt_changed",
            Self::StageRequired => "stage_required",
            Self::InvalidFilter => "invalid_filter",
            Self::InvalidCursor => "invalid_cursor",
            Self::ObservationBusy { .. } => "observation_busy",
            Self::AdmissionClosed { .. } => "admission_closed",
            Self::ResultTooLarge => "result_too_large",
            Self::IntegrityMismatch { .. } => "integrity_mismatch",
        }
    }

    pub const fn retryable(&self) -> bool {
        matches!(
            self,
            Self::ObservationBusy { .. } | Self::AdmissionClosed { .. }
        )
    }

    pub const fn next_action(&self) -> &'static str {
        match self {
            Self::ScopeStale | Self::InstanceChanged | Self::GrantRevoked => "obtain_new_grant",
            Self::RevisionConflict | Self::RunChanged | Self::AttemptChanged => {
                "refresh_session_ref"
            }
            Self::StageRequired => "specify_stage_id",
            Self::InvalidFilter => "correct_arguments",
            Self::InvalidCursor => "restart_pagination",
            Self::ObservationBusy { .. } | Self::AdmissionClosed { .. } => {
                "retry_once_after_backoff"
            }
            Self::ResultTooLarge => "reduce_page_or_filter",
            Self::IntegrityMismatch { .. } => "report_diagnostic_id_to_operator",
        }
    }
}

impl Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code())
    }
}

impl std::error::Error for ReadError {}
