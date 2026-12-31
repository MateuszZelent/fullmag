#![recursion_limit = "512"]

mod adapters;
mod authoring_model;
mod builder;
mod execution_input;
mod domain_mesh_source;
mod geometry;
mod geometry_features;
mod imported_surface;
mod local_mesh_rules;
mod material_requirements;
mod material_source;
mod mtj;
mod physics_graph;
mod region_revisions;
mod scene;
mod scene_study_plan;
mod spin_transport;
mod study_contract;
mod universe_state;
mod validation;

pub use adapters::{
    normalize_scene_document_magnetization_assets, normalize_scene_document_study_pipeline_labels,
    scene_document_from_script_builder, scene_document_problem_projection,
    scene_document_to_script_builder, scene_document_to_script_builder_overrides,
    SceneProblemProjection,
};
pub use authoring_model::{
    model_definition_from_scene_document, model_definition_from_value,
    scene_document_model_definition, ComponentDefinition, ModelDefinition, PhysicsConfiguration,
    AUTHORING_MODEL_SCHEMA_VERSION, COMPONENT_DEFINITION_SCHEMA_VERSION,
    PHYSICS_CONFIGURATION_SCHEMA_VERSION,
};
pub use builder::*;
pub use domain_mesh_source::{ScriptBuilderSharedDomainMeshSource, ScriptBuilderDomainMarkerOwner, ScriptBuilderDomainMarkerTable, validate_shared_domain_mesh_source};
pub use execution_input::{
    scene_execution_input_identity, scene_execution_input_view, SceneExecutionInputIdentity,
    SCENE_EXECUTION_INPUT_SCHEMA,
};
pub use geometry::*;
pub use geometry_features::*;
pub use imported_surface::{parse_stl_surface, ImportedTriangleSurface, MAX_STL_FILE_BYTES, MAX_STL_TRIANGLES};
pub use local_mesh_rules::validate_local_mesh_rules;
pub use material_requirements::*;
pub use material_source::*;
pub use mtj::*;
pub use physics_graph::*;
pub use region_revisions::*;
pub use scene::*;
pub use scene_study_plan::scene_document_to_study_plan;
pub use spin_transport::*;
pub use study_contract::*;
pub use validation::{
    validate_analytical_reference_binding, validate_postprocessing_data_ref_and_inputs,
    validate_scene_document, validate_scene_document_for_authoring, SceneDocumentValidationError,
};

mod imported_geometry;
pub use imported_geometry::{imported_stl_parameters, ImportedStlParameters};
