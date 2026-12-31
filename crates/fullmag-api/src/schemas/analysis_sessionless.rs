//! Schemas for Sessionless Analysis Data-Plane, Workspace Directory Browsing,
//! and Folder Sidecar Persistence (`.fullmag-analysis.json`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::{IntoParams, ToSchema};

use crate::schemas::postprocessing_definitions::{
    AnalysisInputRef, AnalyticalReferenceBinding, PostprocessingDataRef,
};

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

/// Registered data source entry inside a v2 `.fullmag-analysis.json` sidecar document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AnalysisSidecarSourceEntry {
    pub source_id: String,
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dataset_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology_fingerprint: Option<String>,
}

/// External persisted result artifact descriptor inside a v2 `.fullmag-analysis.json` sidecar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AnalysisSidecarPersistedResultRef {
    pub result_id: String,
    pub producer_instance_id: String,
    pub output_id: String,
    pub output_revision: String,
    pub artifact_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct SavedAnalysisRecordDto {
    pub record_id: String,
    pub kind: String,
    /// Legacy v1 single-source identifier. Omitted on v2 sourceless models, folders, and multi-input instances.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub module_id: String,
    pub label: String,
    #[serde(default = "default_sidecar_schema_version")]
    pub schema_version: String,
    /// v2 role: `"analysis_instance"`, `"analytical_model_instance"`, or `"analysis_folder"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_ref: Option<PostprocessingDataRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_refs: Vec<AnalysisInputRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analytical_refs: Vec<AnalyticalReferenceBinding>,
    #[schema(value_type = Object)]
    pub payload: Value,
    pub updated_at_iso: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub struct AnalysisSidecarDocument {
    #[serde(default = "default_sidecar_schema_version")]
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_id: Option<String>,
    /// Monotonic document revision bumped atomically on every successful write.
    #[serde(default)]
    pub revision: u64,
    /// Optional optimistic concurrency guard on PUT; must match the current on-disk revision or return 409.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<AnalysisSidecarSourceEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub persisted_results: Vec<AnalysisSidecarPersistedResultRef>,
    #[serde(default)]
    pub records: Vec<SavedAnalysisRecordDto>,
}

impl Default for AnalysisSidecarDocument {
    fn default() -> Self {
        Self {
            schema_version: default_sidecar_schema_version(),
            document_id: None,
            revision: 0,
            expected_revision: None,
            sources: Vec::new(),
            persisted_results: Vec::new(),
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
