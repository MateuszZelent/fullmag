//! Schemas for Sessionless Analysis Data-Plane, Workspace Directory Browsing,
//! and Folder Sidecar Persistence (`.fullmag-analysis.json`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

fn default_sidecar_schema_version() -> String {
    "1".to_string()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct WorkspaceBrowseQuery {
    /// Explicit absolute host directory path to browse. When omitted, defaults
    /// to the active workspace root or user home directory.
    pub path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceBrowseEntryKind {
    Dir,
    RunDir,
    Zarr,
    Hdf5,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct WorkspaceBrowseEntry {
    pub name: String,
    pub path: String,
    pub kind: WorkspaceBrowseEntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    pub readable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct WorkspaceBrowseResponse {
    pub current_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_path: Option<String>,
    pub entries: Vec<WorkspaceBrowseEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AnalysisSidecarQuery {
    /// Explicit canonicalizable absolute host directory containing `.fullmag-analysis.json`.
    pub folder_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct SavedAnalysisRecordDto {
    pub record_id: String,
    pub kind: String,
    pub source_id: String,
    pub module_id: String,
    pub label: String,
    #[serde(default = "default_sidecar_schema_version")]
    pub schema_version: String,
    #[schema(value_type = Object)]
    pub payload: Value,
    pub updated_at_iso: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AnalysisSidecarDocument {
    #[serde(default = "default_sidecar_schema_version")]
    pub schema_version: String,
    #[serde(default)]
    pub records: Vec<SavedAnalysisRecordDto>,
}

impl Default for AnalysisSidecarDocument {
    fn default() -> Self {
        Self {
            schema_version: default_sidecar_schema_version(),
            records: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunScopedFolderQuery {
    /// Optional explicit absolute host directory for standalone/external simulation folders.
    pub folder_path: Option<String>,
    /// Optional project identifier when resolving a durable project run.
    pub project_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunScopedFieldQuery {
    /// Optional explicit absolute host directory for standalone/external simulation folders.
    pub folder_path: Option<String>,
    /// Optional project identifier when resolving a durable project run.
    pub project_id: Option<String>,
    pub component: Option<String>,
    pub view: Option<String>,
    pub phase_rad: Option<f64>,
    pub scope_kind: Option<String>,
    pub scope_id: Option<String>,
    pub snapshot_id: Option<String>,
    pub stage_id: Option<String>,
    pub artifact_generation_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RunScopedTableRowsQuery {
    /// Optional explicit absolute host directory or table file path (`.csv`, `.tsv`, `.txt`, `.json`).
    pub folder_path: Option<String>,
    /// Optional project identifier when resolving a durable project run.
    pub project_id: Option<String>,
    /// Optional comma-separated subset of column IDs to return.
    pub columns: Option<String>,
    /// Optional inclusive simulation-time lower bound in seconds (applied when `t` or `time` exists).
    pub from_t: Option<f64>,
    /// Optional inclusive simulation-time upper bound in seconds (applied when `t` or `time` exists).
    pub to_t: Option<f64>,
    /// Optional hard limit on rows returned after filtering.
    pub limit: Option<u64>,
    /// Optional display point budget for min-max envelope decimation.
    pub target_points: Option<u64>,
}
