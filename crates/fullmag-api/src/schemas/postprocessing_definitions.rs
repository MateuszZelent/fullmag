//! User-created Results / Analyze nodes owned by analysis modules (ADR 0054,
//! ADR 0096, spec frontend-v2/32 §8). Stored in the scene document so they are
//! saved with the project; they never affect the physics model or the script.

use fullmag_authoring::{
    SceneAnalysisInputRef, SceneAnalyticalReferenceBinding, SceneAnalyticalReferencePresentation,
    ScenePostprocessingDataRef, ScenePostprocessingDefinition,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use utoipa::ToSchema;

/// Published data identity a definition refers to; never array indices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PostprocessingDataRef {
    pub run_id: String,
    pub dataset_id: String,
    pub dataset_revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnalysisInputRef {
    SourceDataset {
        run_id: String,
        dataset_id: String,
        dataset_revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    InstanceOutput {
        instance_id: String,
        output_id: String,
        output_revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    AnalyticalModel {
        model_instance_id: String,
        model_revision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantity_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    ImportedReference {
        reference_id: String,
        file_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct AnalyticalReferencePresentation {
    #[serde(default = "default_true_bool")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_style: Option<String>,
}

fn default_true_bool() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct AnalyticalReferenceBinding {
    pub reference_id: String,
    /// One of `"link"`, `"copy"`, `"pin"`.
    pub binding_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_model_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub copied_config: Value,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub pinned_snapshot: Value,
    #[serde(default)]
    pub presentation: AnalyticalReferencePresentation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PostprocessingDefinition {
    pub definition_id: String,
    /// Bumped by the server on every change to this definition.
    #[serde(default)]
    pub revision: u64,
    /// Owning analysis module, e.g. `analysis.fft-spectrum` or `analysis.dispersion`.
    pub module_id: String,
    pub module_version: String,
    /// Versioned settings schema, e.g. `analysis.fft-spectrum.instance.v1`.
    pub definition_schema: String,
    /// Node template kind; must start with `<module_id>.`.
    pub node_kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_ref: Option<PostprocessingDataRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_definition_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<i32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input_refs: Vec<AnalysisInputRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub analytical_refs: Vec<AnalyticalReferenceBinding>,
    /// Module-owned settings validated by `definition_schema` on the client.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schema(additional_properties)]
    pub settings: BTreeMap<String, Value>,
}

impl From<AnalysisInputRef> for SceneAnalysisInputRef {
    fn from(value: AnalysisInputRef) -> Self {
        match value {
            AnalysisInputRef::SourceDataset {
                run_id,
                dataset_id,
                dataset_revision,
                source_path,
                label,
            } => Self::SourceDataset {
                run_id,
                dataset_id,
                dataset_revision,
                source_path,
                label,
            },
            AnalysisInputRef::InstanceOutput {
                instance_id,
                output_id,
                output_revision,
                label,
            } => Self::InstanceOutput {
                instance_id,
                output_id,
                output_revision,
                label,
            },
            AnalysisInputRef::AnalyticalModel {
                model_instance_id,
                model_revision,
                quantity_id,
                label,
            } => Self::AnalyticalModel {
                model_instance_id,
                model_revision,
                quantity_id,
                label,
            },
            AnalysisInputRef::ImportedReference {
                reference_id,
                file_name,
                label,
            } => Self::ImportedReference {
                reference_id,
                file_name,
                label,
            },
        }
    }
}

impl From<SceneAnalysisInputRef> for AnalysisInputRef {
    fn from(value: SceneAnalysisInputRef) -> Self {
        match value {
            SceneAnalysisInputRef::SourceDataset {
                run_id,
                dataset_id,
                dataset_revision,
                source_path,
                label,
            } => Self::SourceDataset {
                run_id,
                dataset_id,
                dataset_revision,
                source_path,
                label,
            },
            SceneAnalysisInputRef::InstanceOutput {
                instance_id,
                output_id,
                output_revision,
                label,
            } => Self::InstanceOutput {
                instance_id,
                output_id,
                output_revision,
                label,
            },
            SceneAnalysisInputRef::AnalyticalModel {
                model_instance_id,
                model_revision,
                quantity_id,
                label,
            } => Self::AnalyticalModel {
                model_instance_id,
                model_revision,
                quantity_id,
                label,
            },
            SceneAnalysisInputRef::ImportedReference {
                reference_id,
                file_name,
                label,
            } => Self::ImportedReference {
                reference_id,
                file_name,
                label,
            },
        }
    }
}

impl From<AnalyticalReferenceBinding> for SceneAnalyticalReferenceBinding {
    fn from(value: AnalyticalReferenceBinding) -> Self {
        Self {
            reference_id: value.reference_id,
            binding_mode: value.binding_mode,
            target_model_instance_id: value.target_model_instance_id,
            copied_config: value.copied_config,
            pinned_snapshot: value.pinned_snapshot,
            presentation: SceneAnalyticalReferencePresentation {
                visible: value.presentation.visible,
                color_token: value.presentation.color_token,
                line_style: value.presentation.line_style,
            },
        }
    }
}

impl From<SceneAnalyticalReferenceBinding> for AnalyticalReferenceBinding {
    fn from(value: SceneAnalyticalReferenceBinding) -> Self {
        Self {
            reference_id: value.reference_id,
            binding_mode: value.binding_mode,
            target_model_instance_id: value.target_model_instance_id,
            copied_config: value.copied_config,
            pinned_snapshot: value.pinned_snapshot,
            presentation: AnalyticalReferencePresentation {
                visible: value.presentation.visible,
                color_token: value.presentation.color_token,
                line_style: value.presentation.line_style,
            },
        }
    }
}

impl From<PostprocessingDefinition> for ScenePostprocessingDefinition {
    fn from(value: PostprocessingDefinition) -> Self {
        Self {
            definition_id: value.definition_id,
            revision: value.revision,
            module_id: value.module_id,
            module_version: value.module_version,
            definition_schema: value.definition_schema,
            node_kind: value.node_kind,
            label: value.label,
            data_ref: value.data_ref.map(|data_ref| ScenePostprocessingDataRef {
                run_id: data_ref.run_id,
                dataset_id: data_ref.dataset_id,
                dataset_revision: data_ref.dataset_revision,
                sample_id: data_ref.sample_id,
                item_id: data_ref.item_id,
                branch_id: data_ref.branch_id,
                field_id: data_ref.field_id,
            }),
            parent_definition_id: value.parent_definition_id,
            record_role: value.record_role,
            folder_id: value.folder_id,
            sort_order: value.sort_order,
            input_refs: value.input_refs.into_iter().map(Into::into).collect(),
            analytical_refs: value.analytical_refs.into_iter().map(Into::into).collect(),
            settings: if value.settings.is_empty() {
                Value::Null
            } else {
                Value::Object(value.settings.into_iter().collect::<Map<String, Value>>())
            },
        }
    }
}

impl From<ScenePostprocessingDefinition> for PostprocessingDefinition {
    fn from(value: ScenePostprocessingDefinition) -> Self {
        Self {
            definition_id: value.definition_id,
            revision: value.revision,
            module_id: value.module_id,
            module_version: value.module_version,
            definition_schema: value.definition_schema,
            node_kind: value.node_kind,
            label: value.label,
            data_ref: value.data_ref.map(|data_ref| PostprocessingDataRef {
                run_id: data_ref.run_id,
                dataset_id: data_ref.dataset_id,
                dataset_revision: data_ref.dataset_revision,
                sample_id: data_ref.sample_id,
                item_id: data_ref.item_id,
                branch_id: data_ref.branch_id,
                field_id: data_ref.field_id,
            }),
            parent_definition_id: value.parent_definition_id,
            record_role: value.record_role,
            folder_id: value.folder_id,
            sort_order: value.sort_order,
            input_refs: value.input_refs.into_iter().map(Into::into).collect(),
            analytical_refs: value.analytical_refs.into_iter().map(Into::into).collect(),
            settings: match value.settings {
                Value::Object(map) => map.into_iter().collect(),
                _ => BTreeMap::new(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PostprocessingDefinitionCollectionResource {
    pub scene_revision: u64,
    pub count: usize,
    pub definitions: Vec<PostprocessingDefinition>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PostprocessingDefinitionResource {
    pub scene_revision: u64,
    pub definition: PostprocessingDefinition,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PostprocessingDefinitionCreateRequest {
    pub expected_scene_revision: u64,
    pub definition: PostprocessingDefinition,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PostprocessingDefinitionPatchRequest {
    pub expected_scene_revision: u64,
    pub definition: PostprocessingDefinition,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PostprocessingDefinitionDeleteRequest {
    pub expected_scene_revision: u64,
}
