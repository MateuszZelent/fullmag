//! MTJ authoring model endpoints and clone-only validation.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;

use crate::error::ApiError;
use crate::router_v2::handlers::model::authoring::check_base_scene_revision;
use crate::router_v2::handlers::mtj_authoring_policy::evaluate_mtj_candidate;
use crate::schemas::authoring::SceneResource;
use crate::schemas::mtj::{
    ExchangeBiasCommitResource, ExchangeBiasListResource, ExchangeBiasMutationRequest,
    ExternalCircuitCommitResource, ExternalCircuitListResource, ExternalCircuitMutationRequest,
    InterfacialAnisotropyCommitResource, InterfacialAnisotropyListResource,
    InterfacialAnisotropyMutationRequest, MtjAuthoringDeleteRequest, MtjValidationRequest,
    MtjValidationResponse, TunnelBarrierCommitResource, TunnelBarrierListResource,
    TunnelBarrierMutationRequest,
};
use crate::types::AppState;
use fullmag_authoring::{
    SceneDocument, SceneExchangeBiasInterface, SceneExternalCircuit, SceneInterfacialAnisotropy,
    SceneTunnelBarrier,
};

fn to_scene_resource(scene: SceneDocument) -> Result<SceneResource, ApiError> {
    SceneResource::from_scene_document(scene)
        .map_err(|error| ApiError::internal(format!("failed to serialize scene document: {error}")))
}

fn validate_scene_or_422(scene: &SceneDocument) -> Result<(), ApiError> {
    fullmag_authoring::validate_scene_document(scene)
        .map_err(|error| ApiError::unprocessable(error.message))
}

fn push_created_item<T: Clone + HasAuthoringIdentity>(
    items: &mut Vec<T>,
    _resource: &T,
    id: Option<&str>,
    is_known: bool,
    family_label: &str,
) -> Result<(), ApiError> {
    if !is_known {
        return Err(ApiError::bad_request(format!(
            "unsupported {family_label} variants are read-only"
        )));
    }
    let id = id
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ApiError::bad_request(format!("{family_label} id must be non-empty")))?;
    if items.iter().any(|existing| existing_id_matches(existing, id)) {
        return Err(ApiError::conflict(format!(
            "duplicate {family_label} id '{id}'"
        )));
    }
    Ok(())
}

trait HasAuthoringIdentity {
    fn authoring_id(&self) -> Option<&str>;
    fn is_known(&self) -> bool;
}

impl HasAuthoringIdentity for SceneTunnelBarrier {
    fn authoring_id(&self) -> Option<&str> {
        self.id()
    }
    fn is_known(&self) -> bool {
        self.known().is_some()
    }
}

impl HasAuthoringIdentity for SceneExchangeBiasInterface {
    fn authoring_id(&self) -> Option<&str> {
        self.id()
    }
    fn is_known(&self) -> bool {
        self.known().is_some()
    }
}

impl HasAuthoringIdentity for SceneInterfacialAnisotropy {
    fn authoring_id(&self) -> Option<&str> {
        self.id()
    }
    fn is_known(&self) -> bool {
        self.known().is_some()
    }
}

impl HasAuthoringIdentity for SceneExternalCircuit {
    fn authoring_id(&self) -> Option<&str> {
        self.id()
    }
    fn is_known(&self) -> bool {
        self.known().is_some()
    }
}

fn existing_id_matches<T: HasAuthoringIdentity>(item: &T, id: &str) -> bool {
    item.authoring_id() == Some(id)
}

async fn create_mtj_item<T, FGetMut>(
    state: &Arc<AppState>,
    base_revision: u64,
    resource: T,
    family_label: &str,
    items_mut: FGetMut,
) -> Result<(u64, T, SceneResource), ApiError>
where
    T: Clone + HasAuthoringIdentity,
    FGetMut: Fn(&mut SceneDocument) -> &mut Vec<T>,
{
    let ctx = crate::capture_current_live_request_context(state).await?;
    let mut scene =
        Box::pin(crate::get_or_load_current_live_scene_document_for_context(state, &ctx)).await?;
    check_base_scene_revision(&scene, Some(base_revision))?;
    push_created_item(
        items_mut(&mut scene),
        &resource,
        resource.authoring_id(),
        resource.is_known(),
        family_label,
    )?;
    items_mut(&mut scene).push(resource.clone());
    validate_scene_or_422(&scene)?;
    let committed =
        Box::pin(crate::commit_current_live_scene_document_for_context(state, &ctx, scene)).await?;
    Ok((committed.revision, resource, to_scene_resource(committed)?))
}

async fn patch_mtj_item<T, FGetMut>(
    state: &Arc<AppState>,
    id: &str,
    base_revision: u64,
    resource: T,
    family_label: &str,
    items_mut: FGetMut,
) -> Result<(u64, T, SceneResource), ApiError>
where
    T: Clone + HasAuthoringIdentity,
    FGetMut: Fn(&mut SceneDocument) -> &mut Vec<T>,
{
    let ctx = crate::capture_current_live_request_context(state).await?;
    let mut scene =
        Box::pin(crate::get_or_load_current_live_scene_document_for_context(state, &ctx)).await?;
    check_base_scene_revision(&scene, Some(base_revision))?;
    if !resource.is_known() {
        return Err(ApiError::bad_request(format!(
            "unsupported {family_label} variants are read-only"
        )));
    }
    if resource.authoring_id() != Some(id) {
        return Err(ApiError::bad_request(format!(
            "known {family_label} resource id must match path id"
        )));
    }
    let items = items_mut(&mut scene);
    let slot = items
        .iter_mut()
        .find(|item| item.authoring_id() == Some(id))
        .ok_or_else(|| ApiError::not_found(format!("{family_label} not found: {id}")))?;
    if !slot.is_known() {
        return Err(ApiError::bad_request(format!(
            "unsupported {family_label} variants are read-only"
        )));
    }
    *slot = resource.clone();
    validate_scene_or_422(&scene)?;
    let committed =
        Box::pin(crate::commit_current_live_scene_document_for_context(state, &ctx, scene)).await?;
    Ok((committed.revision, resource, to_scene_resource(committed)?))
}

async fn delete_mtj_item<T, FGetMut>(
    state: &Arc<AppState>,
    id: &str,
    base_revision: u64,
    family_label: &str,
    items_mut: FGetMut,
) -> Result<(u64, T, SceneResource), ApiError>
where
    T: Clone + HasAuthoringIdentity,
    FGetMut: Fn(&mut SceneDocument) -> &mut Vec<T>,
{
    let ctx = crate::capture_current_live_request_context(state).await?;
    let mut scene =
        Box::pin(crate::get_or_load_current_live_scene_document_for_context(state, &ctx)).await?;
    check_base_scene_revision(&scene, Some(base_revision))?;
    let items = items_mut(&mut scene);
    let idx = items
        .iter()
        .position(|item| item.authoring_id() == Some(id))
        .ok_or_else(|| ApiError::not_found(format!("{family_label} not found: {id}")))?;
    if !items[idx].is_known() {
        return Err(ApiError::bad_request(format!(
            "unsupported {family_label} variants are read-only"
        )));
    }
    let removed = items.remove(idx);
    validate_scene_or_422(&scene)?;
    let committed =
        Box::pin(crate::commit_current_live_scene_document_for_context(state, &ctx, scene)).await?;
    Ok((committed.revision, removed, to_scene_resource(committed)?))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/tunnel-barriers", responses((status = 200, body = TunnelBarrierListResource)), tag = "model")]
pub async fn get_tunnel_barriers(
    State(state): State<Arc<AppState>>,
) -> Result<Json<TunnelBarrierListResource>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    Ok(Json(TunnelBarrierListResource {
        scene_revision: scene.revision,
        items: scene.tunnel_barriers,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/tunnel-barriers/{id}", params(("id" = String, Path)), responses((status = 200, body = SceneTunnelBarrier), (status = 404)), tag = "model")]
pub async fn get_tunnel_barrier(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<SceneTunnelBarrier>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    scene
        .tunnel_barriers
        .into_iter()
        .find(|item| item.id() == Some(id.as_str()))
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("tunnel barrier not found: {id}")))
}

#[utoipa::path(post, path = "/v2/sessions/current/model/tunnel-barriers", request_body = TunnelBarrierMutationRequest, responses((status = 200, body = TunnelBarrierCommitResource), (status = 409)), tag = "model")]
pub async fn create_tunnel_barrier(
    State(state): State<Arc<AppState>>,
    Json(req): Json<TunnelBarrierMutationRequest>,
) -> Result<Json<TunnelBarrierCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(create_mtj_item(
        &state,
        req.base_revision,
        req.resource,
        "tunnel barrier",
        |s| &mut s.tunnel_barriers,
    ))
    .await?;
    Ok(Json(TunnelBarrierCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(patch, path = "/v2/sessions/current/model/tunnel-barriers/{id}", params(("id" = String, Path)), request_body = TunnelBarrierMutationRequest, responses((status = 200, body = TunnelBarrierCommitResource), (status = 409)), tag = "model")]
pub async fn patch_tunnel_barrier(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<TunnelBarrierMutationRequest>,
) -> Result<Json<TunnelBarrierCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(patch_mtj_item(
        &state,
        &id,
        req.base_revision,
        req.resource,
        "tunnel barrier",
        |s| &mut s.tunnel_barriers,
    ))
    .await?;
    Ok(Json(TunnelBarrierCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(delete, path = "/v2/sessions/current/model/tunnel-barriers/{id}", params(("id" = String, Path)), request_body = MtjAuthoringDeleteRequest, responses((status = 200, body = TunnelBarrierCommitResource), (status = 409)), tag = "model")]
pub async fn delete_tunnel_barrier(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<MtjAuthoringDeleteRequest>,
) -> Result<Json<TunnelBarrierCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(delete_mtj_item(
        &state,
        &id,
        req.base_revision,
        "tunnel barrier",
        |s| &mut s.tunnel_barriers,
    ))
    .await?;
    Ok(Json(TunnelBarrierCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/exchange-bias-interfaces", responses((status = 200, body = ExchangeBiasListResource)), tag = "model")]
pub async fn get_exchange_bias_interfaces(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ExchangeBiasListResource>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    Ok(Json(ExchangeBiasListResource {
        scene_revision: scene.revision,
        items: scene.exchange_bias_interfaces,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/exchange-bias-interfaces/{id}", params(("id" = String, Path)), responses((status = 200, body = SceneExchangeBiasInterface), (status = 404)), tag = "model")]
pub async fn get_exchange_bias_interface(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<SceneExchangeBiasInterface>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    scene
        .exchange_bias_interfaces
        .into_iter()
        .find(|item| item.id() == Some(id.as_str()))
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("exchange bias interface not found: {id}")))
}

#[utoipa::path(post, path = "/v2/sessions/current/model/exchange-bias-interfaces", request_body = ExchangeBiasMutationRequest, responses((status = 200, body = ExchangeBiasCommitResource), (status = 409)), tag = "model")]
pub async fn create_exchange_bias_interface(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExchangeBiasMutationRequest>,
) -> Result<Json<ExchangeBiasCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(create_mtj_item(
        &state,
        req.base_revision,
        req.resource,
        "exchange bias interface",
        |s| &mut s.exchange_bias_interfaces,
    ))
    .await?;
    Ok(Json(ExchangeBiasCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(patch, path = "/v2/sessions/current/model/exchange-bias-interfaces/{id}", params(("id" = String, Path)), request_body = ExchangeBiasMutationRequest, responses((status = 200, body = ExchangeBiasCommitResource), (status = 409)), tag = "model")]
pub async fn patch_exchange_bias_interface(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ExchangeBiasMutationRequest>,
) -> Result<Json<ExchangeBiasCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(patch_mtj_item(
        &state,
        &id,
        req.base_revision,
        req.resource,
        "exchange bias interface",
        |s| &mut s.exchange_bias_interfaces,
    ))
    .await?;
    Ok(Json(ExchangeBiasCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(delete, path = "/v2/sessions/current/model/exchange-bias-interfaces/{id}", params(("id" = String, Path)), request_body = MtjAuthoringDeleteRequest, responses((status = 200, body = ExchangeBiasCommitResource), (status = 409)), tag = "model")]
pub async fn delete_exchange_bias_interface(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<MtjAuthoringDeleteRequest>,
) -> Result<Json<ExchangeBiasCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(delete_mtj_item(
        &state,
        &id,
        req.base_revision,
        "exchange bias interface",
        |s| &mut s.exchange_bias_interfaces,
    ))
    .await?;
    Ok(Json(ExchangeBiasCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/interfacial-anisotropies", responses((status = 200, body = InterfacialAnisotropyListResource)), tag = "model")]
pub async fn get_interfacial_anisotropies(
    State(state): State<Arc<AppState>>,
) -> Result<Json<InterfacialAnisotropyListResource>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    Ok(Json(InterfacialAnisotropyListResource {
        scene_revision: scene.revision,
        items: scene.interfacial_anisotropies,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/interfacial-anisotropies/{id}", params(("id" = String, Path)), responses((status = 200, body = SceneInterfacialAnisotropy), (status = 404)), tag = "model")]
pub async fn get_interfacial_anisotropy(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<SceneInterfacialAnisotropy>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    scene
        .interfacial_anisotropies
        .into_iter()
        .find(|item| item.id() == Some(id.as_str()))
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("interfacial anisotropy not found: {id}")))
}

#[utoipa::path(post, path = "/v2/sessions/current/model/interfacial-anisotropies", request_body = InterfacialAnisotropyMutationRequest, responses((status = 200, body = InterfacialAnisotropyCommitResource), (status = 409)), tag = "model")]
pub async fn create_interfacial_anisotropy(
    State(state): State<Arc<AppState>>,
    Json(req): Json<InterfacialAnisotropyMutationRequest>,
) -> Result<Json<InterfacialAnisotropyCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(create_mtj_item(
        &state,
        req.base_revision,
        req.resource,
        "interfacial anisotropy",
        |s| &mut s.interfacial_anisotropies,
    ))
    .await?;
    Ok(Json(InterfacialAnisotropyCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(patch, path = "/v2/sessions/current/model/interfacial-anisotropies/{id}", params(("id" = String, Path)), request_body = InterfacialAnisotropyMutationRequest, responses((status = 200, body = InterfacialAnisotropyCommitResource), (status = 409)), tag = "model")]
pub async fn patch_interfacial_anisotropy(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<InterfacialAnisotropyMutationRequest>,
) -> Result<Json<InterfacialAnisotropyCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(patch_mtj_item(
        &state,
        &id,
        req.base_revision,
        req.resource,
        "interfacial anisotropy",
        |s| &mut s.interfacial_anisotropies,
    ))
    .await?;
    Ok(Json(InterfacialAnisotropyCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(delete, path = "/v2/sessions/current/model/interfacial-anisotropies/{id}", params(("id" = String, Path)), request_body = MtjAuthoringDeleteRequest, responses((status = 200, body = InterfacialAnisotropyCommitResource), (status = 409)), tag = "model")]
pub async fn delete_interfacial_anisotropy(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<MtjAuthoringDeleteRequest>,
) -> Result<Json<InterfacialAnisotropyCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(delete_mtj_item(
        &state,
        &id,
        req.base_revision,
        "interfacial anisotropy",
        |s| &mut s.interfacial_anisotropies,
    ))
    .await?;
    Ok(Json(InterfacialAnisotropyCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/external-circuits", responses((status = 200, body = ExternalCircuitListResource)), tag = "model")]
pub async fn get_external_circuits(
    State(state): State<Arc<AppState>>,
) -> Result<Json<ExternalCircuitListResource>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    Ok(Json(ExternalCircuitListResource {
        scene_revision: scene.revision,
        items: scene.external_circuits,
    }))
}

#[utoipa::path(get, path = "/v2/sessions/current/model/external-circuits/{id}", params(("id" = String, Path)), responses((status = 200, body = SceneExternalCircuit), (status = 404)), tag = "model")]
pub async fn get_external_circuit(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<SceneExternalCircuit>, ApiError> {
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    scene
        .external_circuits
        .into_iter()
        .find(|item| item.id() == Some(id.as_str()))
        .map(Json)
        .ok_or_else(|| ApiError::not_found(format!("external circuit not found: {id}")))
}

#[utoipa::path(post, path = "/v2/sessions/current/model/external-circuits", request_body = ExternalCircuitMutationRequest, responses((status = 200, body = ExternalCircuitCommitResource), (status = 409)), tag = "model")]
pub async fn create_external_circuit(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExternalCircuitMutationRequest>,
) -> Result<Json<ExternalCircuitCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(create_mtj_item(
        &state,
        req.base_revision,
        req.resource,
        "external circuit",
        |s| &mut s.external_circuits,
    ))
    .await?;
    Ok(Json(ExternalCircuitCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(patch, path = "/v2/sessions/current/model/external-circuits/{id}", params(("id" = String, Path)), request_body = ExternalCircuitMutationRequest, responses((status = 200, body = ExternalCircuitCommitResource), (status = 409)), tag = "model")]
pub async fn patch_external_circuit(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ExternalCircuitMutationRequest>,
) -> Result<Json<ExternalCircuitCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(patch_mtj_item(
        &state,
        &id,
        req.base_revision,
        req.resource,
        "external circuit",
        |s| &mut s.external_circuits,
    ))
    .await?;
    Ok(Json(ExternalCircuitCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(delete, path = "/v2/sessions/current/model/external-circuits/{id}", params(("id" = String, Path)), request_body = MtjAuthoringDeleteRequest, responses((status = 200, body = ExternalCircuitCommitResource), (status = 409)), tag = "model")]
pub async fn delete_external_circuit(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<MtjAuthoringDeleteRequest>,
) -> Result<Json<ExternalCircuitCommitResource>, ApiError> {
    let (scene_revision, resource, committed_scene) = Box::pin(delete_mtj_item(
        &state,
        &id,
        req.base_revision,
        "external circuit",
        |s| &mut s.external_circuits,
    ))
    .await?;
    Ok(Json(ExternalCircuitCommitResource {
        scene_revision,
        resource,
        committed_scene,
    }))
}

#[utoipa::path(post, path = "/v2/sessions/current/model/mtj-validation", request_body = MtjValidationRequest, responses((status = 200, body = MtjValidationResponse), (status = 409)), tag = "model")]
pub async fn validate_mtj_candidate(
    State(state): State<Arc<AppState>>,
    Json(req): Json<MtjValidationRequest>,
) -> Result<Json<MtjValidationResponse>, ApiError> {
    if req.validation_version != "mtj-authoring-validation.v1" {
        return Err(ApiError::bad_request("unsupported MTJ validation version"));
    }
    let ctx = crate::capture_current_live_request_context(&state).await?;
    let scene = crate::get_or_load_current_live_scene_document_for_context(&state, &ctx).await?;
    check_base_scene_revision(&scene, Some(req.base_revision))?;
    Ok(Json(evaluate_mtj_candidate(&scene, req.candidate)))
}
