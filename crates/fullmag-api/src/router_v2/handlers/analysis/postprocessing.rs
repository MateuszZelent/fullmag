//! Persistent user-created Results nodes (ADR 0054, spec frontend-v2/32 §8).
//!
//! Definitions live in the scene document so they are saved with the project
//! and restored with it. Every mutation goes through the scene revision check
//! and the authoring validation of the committed scene.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    Json,
};
use fullmag_authoring::{SceneDocument, ScenePostprocessingDefinition};

use crate::{
    error::ApiError,
    schemas::{
        PostprocessingDefinition, PostprocessingDefinitionCollectionResource,
        PostprocessingDefinitionCreateRequest, PostprocessingDefinitionDeleteRequest,
        PostprocessingDefinitionPatchRequest, PostprocessingDefinitionResource,
    },
    types::AppState,
};

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/postprocessing/definitions",
    responses((status = 200, body = PostprocessingDefinitionCollectionResource)),
    tag = "analysis"
)]
pub async fn list_postprocessing_definitions(
    State(state): State<Arc<AppState>>,
) -> Result<Json<PostprocessingDefinitionCollectionResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    Ok(Json(collection_resource(scene)))
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/postprocessing/definitions",
    request_body = PostprocessingDefinitionCreateRequest,
    responses(
        (status = 200, body = PostprocessingDefinitionResource),
        (status = 400, description = "Invalid definition"),
        (status = 409, description = "Revision or identity conflict")
    ),
    tag = "analysis"
)]
pub async fn create_postprocessing_definition(
    State(state): State<Arc<AppState>>,
    Json(request): Json<PostprocessingDefinitionCreateRequest>,
) -> Result<Json<PostprocessingDefinitionResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    check_scene_revision(scene.revision, request.expected_scene_revision)?;
    let definition_id = request.definition.definition_id.clone();
    if find_definition(&scene, &definition_id).is_some() {
        return Err(ApiError::conflict(format!(
            "duplicate_postprocessing_definition_id: {definition_id}"
        )));
    }
    let mut definition = ScenePostprocessingDefinition::from(request.definition);
    definition.revision = 1;
    scene.analysis.postprocessing_definitions.push(definition);
    let committed =
        crate::commit_current_live_scene_document_for_context(&state, &request_context, scene)
            .await?;
    definition_resource(&committed, &definition_id).map(Json)
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/postprocessing/definitions/{definition_id}",
    params(("definition_id" = String, Path)),
    responses(
        (status = 200, body = PostprocessingDefinitionResource),
        (status = 404, description = "Definition missing")
    ),
    tag = "analysis"
)]
pub async fn get_postprocessing_definition(
    State(state): State<Arc<AppState>>,
    Path(definition_id): Path<String>,
) -> Result<Json<PostprocessingDefinitionResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    definition_resource(&scene, &definition_id).map(Json)
}

#[utoipa::path(
    patch,
    path = "/v2/sessions/current/analysis/postprocessing/definitions/{definition_id}",
    params(("definition_id" = String, Path)),
    request_body = PostprocessingDefinitionPatchRequest,
    responses(
        (status = 200, body = PostprocessingDefinitionResource),
        (status = 400, description = "Invalid definition"),
        (status = 404, description = "Definition missing"),
        (status = 409, description = "Revision conflict")
    ),
    tag = "analysis"
)]
pub async fn patch_postprocessing_definition(
    State(state): State<Arc<AppState>>,
    Path(definition_id): Path<String>,
    Json(request): Json<PostprocessingDefinitionPatchRequest>,
) -> Result<Json<PostprocessingDefinitionResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    check_scene_revision(scene.revision, request.expected_scene_revision)?;
    if request.definition.definition_id != definition_id {
        return Err(ApiError::bad_request(
            "postprocessing_definition_id_mismatch: path id and payload id differ",
        ));
    }
    let existing = scene
        .analysis
        .postprocessing_definitions
        .iter_mut()
        .find(|definition| definition.definition_id == definition_id)
        .ok_or_else(|| missing_definition(&definition_id))?;
    if existing.module_id != request.definition.module_id {
        return Err(ApiError::bad_request(
            "postprocessing_definition_owner_changed: module_id cannot change",
        ));
    }
    let next_revision = existing.revision.checked_add(1).ok_or_else(|| {
        ApiError::conflict_with_code(
            "postprocessing_definition_revision_overflow",
            "postprocessing definition revision cannot be incremented",
        )
    })?;
    let mut next = ScenePostprocessingDefinition::from(request.definition);
    next.revision = next_revision;
    *existing = next;
    let committed =
        crate::commit_current_live_scene_document_for_context(&state, &request_context, scene)
            .await?;
    definition_resource(&committed, &definition_id).map(Json)
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/current/analysis/postprocessing/definitions/{definition_id}",
    params(("definition_id" = String, Path)),
    request_body = PostprocessingDefinitionDeleteRequest,
    responses(
        (status = 200, body = PostprocessingDefinitionCollectionResource),
        (status = 404, description = "Definition missing"),
        (status = 409, description = "Revision conflict or definition has children")
    ),
    tag = "analysis"
)]
pub async fn delete_postprocessing_definition(
    State(state): State<Arc<AppState>>,
    Path(definition_id): Path<String>,
    Json(request): Json<PostprocessingDefinitionDeleteRequest>,
) -> Result<Json<PostprocessingDefinitionCollectionResource>, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let mut scene =
        crate::get_or_load_current_live_scene_document_for_context(&state, &request_context)
            .await?;
    check_scene_revision(scene.revision, request.expected_scene_revision)?;
    let target_def = find_definition(&scene, &definition_id)
        .cloned()
        .ok_or_else(|| missing_definition(&definition_id))?;

    let mut blocking_consumers: Vec<String> = Vec::new();
    for definition in &scene.analysis.postprocessing_definitions {
        if definition.definition_id == definition_id {
            continue;
        }
        if definition.parent_definition_id.as_deref() == Some(&definition_id) {
            blocking_consumers.push(format!("{}(parent)", definition.definition_id));
            continue;
        }
        let uses_as_input = definition.input_refs.iter().any(|input_ref| match input_ref {
            fullmag_authoring::SceneAnalysisInputRef::InstanceOutput { instance_id, .. } => {
                instance_id == &definition_id
            }
            fullmag_authoring::SceneAnalysisInputRef::AnalyticalModel {
                model_instance_id, ..
            } => model_instance_id == &definition_id,
            fullmag_authoring::SceneAnalysisInputRef::SourceDataset { .. }
            | fullmag_authoring::SceneAnalysisInputRef::ImportedReference { .. } => false,
        });
        if uses_as_input {
            blocking_consumers.push(format!("{}(input_ref)", definition.definition_id));
            continue;
        }
        let uses_as_link = definition.analytical_refs.iter().any(|binding| {
            binding.binding_mode == "link"
                && binding.target_model_instance_id.as_deref() == Some(&definition_id)
        });
        if uses_as_link {
            blocking_consumers.push(format!("{}(analytical_link)", definition.definition_id));
        }
    }
    if !blocking_consumers.is_empty() {
        return Err(ApiError::conflict_with_code(
            "postprocessing_definition_has_consumers",
            format!(
                "cannot delete '{definition_id}' while referenced by active consumers: {}",
                blocking_consumers.join(", ")
            ),
        ));
    }

    // Spec 36 §5: deleting a folder promotes its direct children up one level.
    if target_def.record_role.as_deref() == Some("analysis_folder") {
        let promoted_parent = target_def.folder_id.clone();
        for definition in &mut scene.analysis.postprocessing_definitions {
            if definition.folder_id.as_deref() == Some(&definition_id) {
                definition.folder_id = promoted_parent.clone();
            }
        }
    }

    scene
        .analysis
        .postprocessing_definitions
        .retain(|definition| definition.definition_id != definition_id);
    let committed =
        crate::commit_current_live_scene_document_for_context(&state, &request_context, scene)
            .await?;
    Ok(Json(collection_resource(committed)))
}

fn check_scene_revision(current: u64, expected: u64) -> Result<(), ApiError> {
    if current == expected {
        Ok(())
    } else {
        Err(ApiError::conflict(format!(
            "scene_revision_conflict: expected {expected}, current {current}"
        )))
    }
}

fn find_definition<'a>(
    scene: &'a SceneDocument,
    definition_id: &str,
) -> Option<&'a ScenePostprocessingDefinition> {
    scene
        .analysis
        .postprocessing_definitions
        .iter()
        .find(|definition| definition.definition_id == definition_id)
}

fn missing_definition(definition_id: &str) -> ApiError {
    ApiError::not_found(format!(
        "postprocessing definition not found: {definition_id}"
    ))
}

fn definition_resource(
    scene: &SceneDocument,
    definition_id: &str,
) -> Result<PostprocessingDefinitionResource, ApiError> {
    let definition = find_definition(scene, definition_id)
        .cloned()
        .ok_or_else(|| missing_definition(definition_id))?;
    Ok(PostprocessingDefinitionResource {
        scene_revision: scene.revision,
        definition: PostprocessingDefinition::from(definition),
    })
}

fn collection_resource(scene: SceneDocument) -> PostprocessingDefinitionCollectionResource {
    let definitions = scene
        .analysis
        .postprocessing_definitions
        .into_iter()
        .map(PostprocessingDefinition::from)
        .collect::<Vec<_>>();
    PostprocessingDefinitionCollectionResource {
        scene_revision: scene.revision,
        count: definitions.len(),
        definitions,
    }
}
