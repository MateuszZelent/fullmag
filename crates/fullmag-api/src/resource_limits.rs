//! Revisioned operator policy shared by API and accepted workers.
use fullmag_workspace::{Workspace, WorkspaceError};
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use utoipa::ToSchema;

pub(crate) const POLICY_KEY: &str = "workspace.resource_limits.v1";
const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;
pub(crate) const MAX_RESULT_ARTIFACT_BYTES: u64 = 64 * MIB;
// JSON numbers must round-trip losslessly through the generated browser client.
const MAX_SAFE_NUMBER: u64 = (1 << 53) - 1;
pub(crate) const DISK_SCRIPT_IMPORT_MAX_BYTES: u64 = 8 * MIB;
pub(crate) const SCRIPT_TEXT_IMPORT_MAX_BYTES: u64 = MIB;
pub(crate) const STEP_PROFILE_MAX_BYTES: u64 = 32 * MIB;
pub(crate) const JSON_REQUEST_MAX_BYTES: u64 = 128 * MIB;
pub(crate) const PROJECT_ARCHIVE_MAX_BYTES: usize = 64 * MIB as usize;
pub(crate) const WORKSPACE_ARCHIVE_MAX_BYTES: u64 = 2 * GIB;
// Classic ZIP supports at most 65 535 entries.
pub(crate) const WORKSPACE_ARCHIVE_MAX_FILES: usize = 60_000;
pub(crate) const WORKSPACE_HISTORY_MAX_ENTRIES: usize = 500;
pub(crate) const BOUNDED_PYTHON_HELPER_LOG_LIMIT: u64 = MIB;
pub(crate) const PYTHON_HELPER_TIMEOUT_SECONDS: u64 = 30;
pub(crate) const SOURCE_CAPTURE_TIMEOUT_SECONDS: u64 = 90;
pub(crate) const SCENE_PREPARATION_WAIT_SECONDS: u64 = 1800;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitId {
    ModalArtifactBytes,
    DiskFreeReserveBytes,
    ModalGpuReservationBytes,
    CudssPeakVramBytes,
    ModalHostRamBytes,
    SavedModalFields,
    ScriptImportBytes,
    StlImportBytes,
    SourceCaptureBytes,
    OperationElapsedSeconds,
    PhysicalDiskCapacity,
    PhysicalGpuCapacity,
    PhysicalRamCapacity,
    HostLeaseCapacity,
    ModalBundleV1Bytes,
    ModalManifestMetadataBytes,
    ModalManifestMembers,
    ScriptTextParserBytes,
    ScriptDiskParserBytes,
    StlParserBytes,
    StlParserTriangles,
    SourceCaptureParserBytes,
    SourceCaptureMetadataBytes,
    StepProfileReceiptBytes,
    LocalJsonRequestBytes,
    ProjectArchiveInputBytes,
    WorkspaceArchiveBytes,
    WorkspaceArchiveFiles,
    OutputHistoryMetadataBytes,
    OutputHistoryPageSamples,
    OutputHistoryPages,
    WorkspaceHistoryPageEntries,
    RecoveryLogBytes,
    PythonHelperLogBytes,
    PythonHelperDeadline,
    SourceCaptureDeadline,
    ScenePreparationWaitDeadline,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitCategory {
    StorageArtifacts,
    GpuMemory,
    SolversModal,
    ImportWorkspace,
    Timeouts,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitUnit {
    Bytes,
    Count,
    Seconds,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitEnforcement {
    WarnAndAsk,
    HardBlock,
    AllowWithWarning,
}

const REVIEW_MODES: &[LimitEnforcement] = &[
    LimitEnforcement::AllowWithWarning,
    LimitEnforcement::WarnAndAsk,
];
const PREFLIGHT_MODES: &[LimitEnforcement] = &[
    LimitEnforcement::AllowWithWarning,
    LimitEnforcement::WarnAndAsk,
    LimitEnforcement::HardBlock,
];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LimitScope {
    Workspace,
    Session,
    RunOverride,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, ToSchema)]
pub(crate) struct WorkspaceLimit {
    pub id: LimitId,
    pub category: LimitCategory,
    pub label: &'static str,
    pub description: &'static str,
    pub unit: LimitUnit,
    #[schema(required = true, nullable = true)]
    pub default_value: Option<u64>,
    #[schema(required = true, nullable = true)]
    pub current_value: Option<u64>,
    #[schema(required = true, nullable = true)]
    pub min_value: Option<u64>,
    #[schema(required = true, nullable = true)]
    pub max_value: Option<u64>,
    pub default_enforcement_mode: LimitEnforcement,
    pub enforcement_mode: LimitEnforcement,
    #[schema(value_type = Vec<LimitEnforcement>)]
    pub allowed_enforcement_modes: &'static [LimitEnforcement],
    pub requires_restart: bool,
    pub scope: LimitScope,
    pub editable: bool,
    pub allows_unlimited: bool,
}

const fn policy(
    id: LimitId,
    category: LimitCategory,
    label: &'static str,
    description: &'static str,
    unit: LimitUnit,
    minimum: u64,
    maximum: u64,
    default: Option<u64>,
) -> WorkspaceLimit {
    WorkspaceLimit {
        id,
        category,
        label,
        description,
        unit,
        default_value: default,
        current_value: default,
        min_value: Some(minimum),
        max_value: Some(maximum),
        default_enforcement_mode: LimitEnforcement::WarnAndAsk,
        enforcement_mode: LimitEnforcement::WarnAndAsk,
        allowed_enforcement_modes: match id {
            LimitId::CudssPeakVramBytes | LimitId::OperationElapsedSeconds => REVIEW_MODES,
            _ => PREFLIGHT_MODES,
        },
        requires_restart: false,
        scope: LimitScope::Workspace,
        editable: true,
        allows_unlimited: true,
    }
}

const fn safety(
    id: LimitId,
    category: LimitCategory,
    label: &'static str,
    description: &'static str,
    unit: LimitUnit,
    value: Option<u64>,
) -> WorkspaceLimit {
    WorkspaceLimit {
        id,
        category,
        label,
        description,
        unit,
        default_value: value,
        current_value: value,
        min_value: value,
        max_value: value,
        default_enforcement_mode: LimitEnforcement::HardBlock,
        enforcement_mode: LimitEnforcement::HardBlock,
        allowed_enforcement_modes: &[LimitEnforcement::HardBlock],
        requires_restart: false,
        scope: LimitScope::Workspace,
        editable: false,
        allows_unlimited: false,
    }
}

const REGISTRY: &[WorkspaceLimit] = &[
    policy(
        LimitId::ModalArtifactBytes, LimitCategory::StorageArtifacts,
        "Modal artifact budget",
        "Logical bytes of one modal generation, before deduplication. Preflight uses an estimate.",
        LimitUnit::Bytes, 1, MAX_SAFE_NUMBER, Some(2 * GIB),
    ),
    policy(
        LimitId::DiskFreeReserveBytes, LimitCategory::StorageArtifacts,
        "Free disk reserve",
        "Space to keep free after result writes. The default is at least 512 MiB or 5% of the estimated generation.",
        LimitUnit::Bytes, 0, MAX_SAFE_NUMBER, Some(512 * MIB),
    ),
    policy(
        LimitId::ModalGpuReservationBytes, LimitCategory::GpuMemory,
        "Eigensolve VRAM reservation budget",
        "Review the VRAM assigned by admission before starting Eigensolve.",
        LimitUnit::Bytes, 1, MAX_SAFE_NUMBER, None,
    ),
    policy(
        LimitId::CudssPeakVramBytes, LimitCategory::GpuMemory,
        "cuDSS symbolic VRAM peak",
        "Review the highest cuDSS factorization estimate retained with a completed modal result.",
        LimitUnit::Bytes, 1, MAX_SAFE_NUMBER, None,
    ),
    policy(
        LimitId::ModalHostRamBytes, LimitCategory::GpuMemory,
        "Eigensolve RAM budget",
        "Workspace threshold for the host RAM reserved by the modal worker. Worker and container allocations are checked separately.",
        LimitUnit::Bytes, 1, MAX_SAFE_NUMBER, None,
    ),
    policy(
        LimitId::SavedModalFields, LimitCategory::SolversModal,
        "Saved mode fields",
        "Threshold for the number of mode fields retained across the k samples of one modal stage.",
        LimitUnit::Count, 1, MAX_SAFE_NUMBER, None,
    ),
    policy(
        LimitId::ScriptImportBytes, LimitCategory::ImportWorkspace,
        "Script import budget",
        "Size threshold for importing a Python script. The entry point still checks its parser limit.",
        LimitUnit::Bytes, 1, DISK_SCRIPT_IMPORT_MAX_BYTES, None,
    ),
    policy(
        LimitId::StlImportBytes, LimitCategory::ImportWorkspace,
        "STL import budget",
        "File size threshold for an imported STL surface.",
        LimitUnit::Bytes, 1, fullmag_authoring::MAX_STL_FILE_BYTES as u64, None,
    ),
    policy(
        LimitId::SourceCaptureBytes, LimitCategory::ImportWorkspace,
        "Working source package budget",
        "Threshold for the verified bytes of captured source files before the first accepted step starts. Python runtime files have a separate protocol bound.",
        LimitUnit::Bytes, 1, fullmag_application::script_source_capture::SOURCE_LIMIT, None,
    ),
    policy(
        LimitId::OperationElapsedSeconds, LimitCategory::Timeouts,
        "Modal Solve review threshold",
        "Elapsed wall time that triggers a review after publishing a modal result.",
        LimitUnit::Seconds, 1, 31_536_000, None,
    ),
    safety(
        LimitId::PhysicalDiskCapacity, LimitCategory::StorageArtifacts,
        "Available filesystem capacity",
        "The operating system must provide enough space for each required write. Space is checked separately on each destination filesystem.",
        LimitUnit::Bytes, None,
    ),
    safety(
        LimitId::HostLeaseCapacity, LimitCategory::GpuMemory,
        "Admitted host lease",
        "The host resource ledger reserves CPU, memory, storage and GPU capacity across workers. An operation approval cannot enlarge a lease.",
        LimitUnit::Bytes, None,
    ),
    safety(
        LimitId::PhysicalGpuCapacity, LimitCategory::GpuMemory,
        "Available GPU memory",
        "The device and driver must have enough free VRAM for allocation and the solver's required safety reserve.",
        LimitUnit::Bytes, None,
    ),
    safety(
        LimitId::PhysicalRamCapacity, LimitCategory::GpuMemory,
        "Backend RAM capacity",
        "Actual host and container memory capacity. Eigensolve workers may have a smaller allocation.",
        LimitUnit::Bytes, None,
    ),
    safety(
        LimitId::ModalBundleV1Bytes, LimitCategory::StorageArtifacts,
        "Legacy modal bundle decoder",
        "The v1 decoder reads a contiguous binary payload. Streaming v2 results have a separate metadata bound.",
        LimitUnit::Bytes, Some(fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES as u64),
    ),
    safety(
        LimitId::ModalManifestMetadataBytes, LimitCategory::StorageArtifacts,
        "Modal manifest metadata",
        "Bounds JSON decoding of a streaming manifest. Member payloads are read separately.",
        LimitUnit::Bytes, Some(fullmag_application::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64),
    ),
    safety(
        LimitId::ModalManifestMembers, LimitCategory::SolversModal,
        "Modal generation member count",
        "Bounds the number of paths and digests validated by the manifest protocol.",
        LimitUnit::Count, Some(fullmag_application::MODAL_EIGEN_MANIFEST_MAX_MEMBERS as u64),
    ),
    safety(
        LimitId::ScriptTextParserBytes, LimitCategory::ImportWorkspace,
        "Inline script input",
        "Bounds allocation and parsing of the inline script text in the project import request.",
        LimitUnit::Bytes, Some(SCRIPT_TEXT_IMPORT_MAX_BYTES),
    ),
    safety(
        LimitId::ScriptDiskParserBytes, LimitCategory::ImportWorkspace,
        "Script input from disk",
        "Bounds memory used to read a script into editor or import state.",
        LimitUnit::Bytes, Some(DISK_SCRIPT_IMPORT_MAX_BYTES),
    ),
    safety(
        LimitId::StlParserBytes, LimitCategory::ImportWorkspace,
        "STL decoder input",
        "The STL decoder buffers the file and builds triangle and vertex tables in memory.",
        LimitUnit::Bytes, Some(fullmag_authoring::MAX_STL_FILE_BYTES as u64),
    ),
    safety(
        LimitId::StlParserTriangles, LimitCategory::ImportWorkspace,
        "STL decoder triangle count",
        "Limits the vertex and index tables allocated when validating an STL surface.",
        LimitUnit::Count, Some(fullmag_authoring::MAX_STL_TRIANGLES as u64),
    ),
    safety(
        LimitId::SourceCaptureParserBytes, LimitCategory::ImportWorkspace,
        "Source capture payload",
        "Bounds retained source buffers in the accepted Python capture protocol.",
        LimitUnit::Bytes, Some(fullmag_application::script_source_capture::SOURCE_LIMIT),
    ),
    safety(
        LimitId::SourceCaptureMetadataBytes, LimitCategory::ImportWorkspace,
        "Source capture metadata",
        "Bounds the response parsed by the source capture consumer.",
        LimitUnit::Bytes, Some(fullmag_application::script_source_capture::METADATA_LIMIT as u64),
    ),
    safety(
        LimitId::StepProfileReceiptBytes, LimitCategory::SolversModal,
        "Native step-profile receipt",
        "Bounds persistence and readback of per-attempt profiling diagnostics.",
        LimitUnit::Bytes, Some(STEP_PROFILE_MAX_BYTES),
    ),
    safety(
        LimitId::LocalJsonRequestBytes, LimitCategory::ImportWorkspace,
        "Local HTTP request body",
        "Bounds buffered JSON and base64 at the local bridge. Certain endpoints impose smaller bounds.",
        LimitUnit::Bytes, Some(JSON_REQUEST_MAX_BYTES),
    ),
    safety(
        LimitId::ProjectArchiveInputBytes, LimitCategory::ImportWorkspace,
        "Project archive request",
        "Bounds the uploaded bytes held while opening a portable project archive.",
        LimitUnit::Bytes, Some(PROJECT_ARCHIVE_MAX_BYTES as u64),
    ),
    safety(
        LimitId::WorkspaceArchiveBytes, LimitCategory::ImportWorkspace,
        "Workspace archive contents",
        "Bounds work and aggregate storage required to read a portable workspace archive.",
        LimitUnit::Bytes, Some(WORKSPACE_ARCHIVE_MAX_BYTES),
    ),
    safety(
        LimitId::WorkspaceArchiveFiles, LimitCategory::ImportWorkspace,
        "Workspace archive entry count",
        "Bounds archive enumeration and path validation.",
        LimitUnit::Count, Some(WORKSPACE_ARCHIVE_MAX_FILES as u64),
    ),
    safety(
        LimitId::OutputHistoryMetadataBytes, LimitCategory::StorageArtifacts,
        "Output history metadata",
        "Bounds decoding of the accepted output history index and page documents.",
        LimitUnit::Bytes, Some(fullmag_session::MAX_OUTPUT_HISTORY_METADATA_BYTES),
    ),
    safety(
        LimitId::OutputHistoryPageSamples, LimitCategory::StorageArtifacts,
        "Output history samples per page",
        "Bounds the sampling index validated by one history page.",
        LimitUnit::Count, Some(fullmag_session::MAX_OUTPUT_HISTORY_PAGE_SAMPLES as u64),
    ),
    safety(
        LimitId::OutputHistoryPages, LimitCategory::StorageArtifacts,
        "Output history page count",
        "Bounds the number of references validated by the history index.",
        LimitUnit::Count, Some(fullmag_session::MAX_OUTPUT_HISTORY_PAGES as u64),
    ),
    safety(
        LimitId::WorkspaceHistoryPageEntries, LimitCategory::ImportWorkspace,
        "Workspace history response entries",
        "Bounds the number of events returned in one workspace history response.",
        LimitUnit::Count, Some(WORKSPACE_HISTORY_MAX_ENTRIES as u64),
    ),
    safety(
        LimitId::RecoveryLogBytes, LimitCategory::StorageArtifacts,
        "Recovery log document",
        "Bounds the native service recovery log so restart can validate it within a fixed memory envelope.",
        LimitUnit::Bytes, Some(fullmag_session::runtime_service::MAX_RECOVERY_LOG_BYTES as u64),
    ),
    safety(
        LimitId::PythonHelperLogBytes, LimitCategory::ImportWorkspace,
        "Python helper diagnostics",
        "Bounds retained diagnostics from a script helper child process.",
        LimitUnit::Bytes, Some(BOUNDED_PYTHON_HELPER_LOG_LIMIT),
    ),
    safety(
        LimitId::PythonHelperDeadline, LimitCategory::Timeouts,
        "Python helper deadline",
        "Bounds synchronous script helpers so a stalled subprocess can be stopped and reaped.",
        LimitUnit::Seconds, Some(PYTHON_HELPER_TIMEOUT_SECONDS),
    ),
    safety(
        LimitId::SourceCaptureDeadline, LimitCategory::Timeouts,
        "Source capture deadline",
        "Bounds the child process that constructs and verifies the immutable Python input closure.",
        LimitUnit::Seconds, Some(SOURCE_CAPTURE_TIMEOUT_SECONDS),
    ),
    safety(
        LimitId::ScenePreparationWaitDeadline, LimitCategory::Timeouts,
        "Scene preparation response deadline",
        "Bounds the live API wait for an accepted preparation result and keeps it within the Control Room proxy deadline.",
        LimitUnit::Seconds, Some(SCENE_PREPARATION_WAIT_SECONDS),
    ),
];

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkspaceLimitChange {
    Set {
        id: LimitId,
        #[serde(deserialize_with = "required_nullable")]
        #[schema(required = true, nullable = true)]
        value: Option<u64>,
        enforcement_mode: LimitEnforcement,
    },
    Reset {
        id: LimitId,
    },
    ResetAll,
}

fn required_nullable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    Option::<u64>::deserialize(deserializer)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct LimitOverride {
    #[serde(deserialize_with = "required_nullable")]
    value: Option<u64>,
    enforcement_mode: LimitEnforcement,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LimitsPolicy {
    pub revision: u64,
    overrides: BTreeMap<LimitId, LimitOverride>,
}

#[derive(Debug)]
pub(crate) enum PolicyError {
    Invalid(String),
    StaleRevision,
    Database(WorkspaceError),
}

impl fmt::Display for PolicyError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => out.write_str(message),
            Self::StaleRevision => out.write_str("workspace limit settings have changed"),
            Self::Database(error) => fmt::Display::fmt(error, out),
        }
    }
}

impl std::error::Error for PolicyError {}

impl From<WorkspaceError> for PolicyError {
    fn from(error: WorkspaceError) -> Self {
        Self::Database(error)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, ToSchema)]
pub(crate) struct LimitWarning {
    pub limit_id: LimitId,
    pub label: String,
    pub unit: LimitUnit,
    pub enforcement_mode: LimitEnforcement,
    pub required_value: u64,
    pub threshold_value: u64,
    #[schema(required = true, nullable = true)]
    pub available_value: Option<u64>,
    /// Recommended persisted value, when one setting can satisfy the warning.
    #[schema(required = true, nullable = true)]
    pub setting_value: Option<u64>,
}

impl LimitsPolicy {
    pub(crate) fn load(path: &Path) -> Result<Self, PolicyError> {
        let (db, _) = Workspace::open(path)?;
        Ok(Self::decode(db.get_kv(POLICY_KEY)?)?)
    }

    pub(crate) fn update(
        path: &Path,
        expected_revision: u64,
        changes: &[WorkspaceLimitChange],
    ) -> Result<Self, PolicyError> {
        let (db, _) = Workspace::open(path)?;
        db.update_kv(POLICY_KEY, |stored| {
            match Self::patch_stored(stored, expected_revision, changes) {
                Ok((replacement, policy)) => Ok((replacement, Ok(policy))),
                Err(error) => Ok((None, Err(error))),
            }
        })?
    }

    /// Apply changes in the transaction owned by settings or an approval.
    pub(crate) fn patch_stored(
        stored: Option<serde_json::Value>,
        expected_revision: u64,
        changes: &[WorkspaceLimitChange],
    ) -> Result<(Option<serde_json::Value>, Self), PolicyError> {
        if changes.is_empty() || changes.len() > REGISTRY.len() {
            return Err(PolicyError::Invalid(
                "supply one or more limit changes".into(),
            ));
        }
        let mut policy = Self::decode(stored)?;
        if policy.revision != expected_revision {
            return Err(PolicyError::StaleRevision);
        }
        let previous = policy.overrides.clone();
        for change in changes {
            policy.apply(change).map_err(PolicyError::Invalid)?;
        }
        if previous == policy.overrides {
            return Ok((None, policy));
        }
        policy.revision = policy
            .revision
            .checked_add(1)
            .filter(|value| *value <= MAX_SAFE_NUMBER)
            .ok_or_else(|| PolicyError::Invalid("workspace limit revision exhausted".into()))?;
        let serialized = serde_json::to_value(&policy).map_err(WorkspaceError::from)?;
        Ok((Some(serialized), policy))
    }

    pub(crate) fn decode(stored: Option<serde_json::Value>) -> Result<Self, WorkspaceError> {
        let Some(stored) = stored else {
            return Ok(Self::default());
        };
        let policy: Self = serde_json::from_value(stored)?;
        for (&id, change) in &policy.overrides {
            validate_override(&definition(id), change.value).map_err(WorkspaceError::Invalid)?;
        }
        Ok(policy)
    }

    fn apply(&mut self, change: &WorkspaceLimitChange) -> Result<(), String> {
        match *change {
            WorkspaceLimitChange::Set {
                id,
                value,
                enforcement_mode,
            } => {
                let definition = definition(id);
                validate_override(&definition, value)?;
                if !definition
                    .allowed_enforcement_modes
                    .contains(&enforcement_mode)
                {
                    return Err(format!(
                        "{} is reviewed after publication",
                        definition.label
                    ));
                }
                if value == definition.default_value
                    && enforcement_mode == definition.default_enforcement_mode
                {
                    self.overrides.remove(&id);
                } else {
                    self.overrides.insert(
                        id,
                        LimitOverride {
                            value,
                            enforcement_mode,
                        },
                    );
                }
            }
            WorkspaceLimitChange::Reset { id } => {
                if !definition(id).editable {
                    return Err("this limit is read-only".into());
                }
                self.overrides.remove(&id);
            }
            WorkspaceLimitChange::ResetAll => self.overrides.clear(),
        }
        Ok(())
    }

    pub(crate) fn entry(&self, id: LimitId) -> WorkspaceLimit {
        self.resolved(definition(id))
    }

    pub(crate) fn entries(&self) -> Vec<WorkspaceLimit> {
        REGISTRY
            .iter()
            .cloned()
            .map(|limit| self.resolved(limit))
            .collect()
    }

    fn resolved(&self, mut limit: WorkspaceLimit) -> WorkspaceLimit {
        if let Some(setting) = self.overrides.get(&limit.id) {
            limit.current_value = setting.value;
            limit.enforcement_mode = setting.enforcement_mode;
        }
        limit
    }

    pub(crate) fn maximum_warning(
        &self,
        id: LimitId,
        required_value: u64,
        available_value: Option<u64>,
    ) -> Option<LimitWarning> {
        let limit = self.entry(id);
        let threshold_value = limit.current_value?;
        if required_value <= threshold_value {
            return None;
        }
        let setting_value = validate_override(&limit, Some(required_value))
            .ok()
            .map(|()| required_value);
        Some(LimitWarning {
            limit_id: id,
            label: limit.label.to_owned(),
            unit: limit.unit,
            enforcement_mode: limit.enforcement_mode,
            required_value,
            threshold_value,
            available_value,
            setting_value,
        })
    }

    pub(crate) fn disk_reserve_warning(
        &self,
        planned_write: u64,
        available: u64,
        estimated_generation_bytes: u64,
    ) -> Option<LimitWarning> {
        let limit = self.entry(LimitId::DiskFreeReserveBytes);
        let reserve = limit.current_value?;
        let reserve = if self.overrides.contains_key(&limit.id) {
            reserve
        } else {
            reserve.max(estimated_generation_bytes / 20)
        };
        let required = planned_write.saturating_add(reserve);
        if required <= available {
            return None;
        }
        Some(LimitWarning {
            limit_id: limit.id,
            label: limit.label.to_owned(),
            unit: limit.unit,
            enforcement_mode: limit.enforcement_mode,
            required_value: required,
            threshold_value: reserve,
            available_value: Some(available),
            setting_value: available.checked_sub(planned_write),
        })
    }
}

fn definition(id: LimitId) -> WorkspaceLimit {
    REGISTRY
        .iter()
        .find(|limit| limit.id == id)
        .expect("registered LimitId")
        .clone()
}

fn validate_override(limit: &WorkspaceLimit, value: Option<u64>) -> Result<(), String> {
    if !limit.editable {
        return Err(format!("{} is read-only", limit.label));
    }
    match value {
        None if limit.allows_unlimited => Ok(()),
        Some(value)
            if limit.min_value.is_none_or(|min| value >= min)
                && limit.max_value.is_none_or(|max| value <= max) =>
        {
            Ok(())
        }
        _ => Err(format!("{} is outside its allowed range", limit.label)),
    }
}

#[cfg(test)]
#[path = "resource_limits_tests.rs"]
mod tests;
