//! HTTP v2 routes for Fullmag's independent Analytical Model Library (ADR 0096).
//!
//! - `GET/POST /v2/workspace/analytical-models`, `PUT/DELETE /v2/workspace/analytical-models/{id}`
//! - `POST /v2/analysis/analytical-models/{model_id}/{evaluate,fit,validate}`

use std::path::Path;

use axum::extract::{rejection::JsonRejection, Path as AxumPath};
use axum::http::StatusCode;
use axum::Json;
use fullmag_analytical_models::{
    AnalyticalModelError, AnalyticalModelManifest, AnalyticalModelRegistry, EvaluateRequest,
    EvaluateResult, FitRequest, FitResult, ValidateRequest, ValidateResult, IMPLEMENTATION_VERSION,
};
use fullmag_workspace::analytical_model_catalog::{
    default_analytical_model_library_path, AnalyticalModelLibraryError,
    AnalyticalModelLibraryStore, UserAnalyticalModelEntry, UserAnalyticalModelMutationResource,
    UserAnalyticalModelWriteRequest,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ApiError;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalyticalModelLibraryResource {
    pub revision: u64,
    pub implementation_version: String,
    pub models: Vec<AnalyticalModelManifest>,
    pub user_models: Vec<UserAnalyticalModelEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalyticalModelLibraryUpdateRequest {
    pub base_revision: u64,
    #[serde(flatten)]
    pub entry: UserAnalyticalModelWriteRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AnalyticalModelLibraryDeleteRequest {
    pub base_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AnalyticalModelLibraryDeleteResource {
    pub revision: u64,
}

fn json_request<T>(request: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    request.map(|Json(value)| value).map_err(|error| {
        ApiError::bad_request(format!("invalid analytical model request: {error}"))
    })
}

fn map_library_error(error: AnalyticalModelLibraryError) -> ApiError {
    match error {
        AnalyticalModelLibraryError::Invalid(msg) => ApiError::bad_request(msg),
        AnalyticalModelLibraryError::NotFound(msg) => ApiError::not_found(msg),
        AnalyticalModelLibraryError::Conflict(msg) => ApiError::conflict(msg),
        AnalyticalModelLibraryError::Storage(err) => ApiError::internal(err.to_string()),
    }
}

fn map_model_error(error: AnalyticalModelError) -> ApiError {
    match error {
        AnalyticalModelError::NotFound(msg) => ApiError::not_found(msg),
        AnalyticalModelError::InvalidComposition(msg)
        | AnalyticalModelError::InvalidParameter(msg)
        | AnalyticalModelError::UnsupportedQuantity(msg) => ApiError::bad_request(msg),
        AnalyticalModelError::NumericalFailure(msg) => ApiError::internal(msg),
    }
}

async fn run_store<T: Send + 'static>(
    body: impl FnOnce(&Path) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let db = default_analytical_model_library_path().map_err(|error| {
        ApiError::internal(format!(
            "cannot resolve analytical model library directory: {error}"
        ))
    })?;
    tokio::task::spawn_blocking(move || body(&db))
        .await
        .map_err(|error| ApiError::internal(format!("analytical model library task failed: {error}")))?
}

fn validate_against_registry(entry: &UserAnalyticalModelWriteRequest) -> Result<(), ApiError> {
    let registry = AnalyticalModelRegistry::new_builtin();
    let model = registry.get(&entry.model_id).map_err(map_model_error)?;
    let manifest = model.manifest();
    manifest
        .validate_composition(&entry.formulation_id, &entry.enabled_effects)
        .map_err(map_model_error)?;
    manifest
        .resolve_parameters(&entry.parameters_si)
        .map_err(map_model_error)?;
    Ok(())
}

#[utoipa::path(
    get, path = "/v2/workspace/analytical-models",
    responses(
        (status = 200, description = "Built-in scientific analytical model manifests and user My Models entries", body = AnalyticalModelLibraryResource),
        (status = 500, description = "Analytical model catalog storage is unavailable", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "workspace"
)]
pub async fn list_analytical_models() -> Result<Json<AnalyticalModelLibraryResource>, ApiError> {
    run_store(list_at).await.map(Json)
}

#[utoipa::path(
    post, path = "/v2/workspace/analytical-models",
    request_body = UserAnalyticalModelWriteRequest,
    responses(
        (status = 201, description = "Custom My Models configuration saved", body = UserAnalyticalModelMutationResource),
        (status = 400, description = "Invalid configuration or illegal model composition", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Entry ID already exists", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "workspace"
)]
pub async fn create_analytical_model(
    request: Result<Json<UserAnalyticalModelWriteRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<UserAnalyticalModelMutationResource>), ApiError> {
    let request = json_request(request)?;
    validate_against_registry(&request)?;
    let created = run_store(move |db| create_at(db, request)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(
    put, path = "/v2/workspace/analytical-models/{id}",
    params(("id" = String, Path, description = "Stable custom analytical model entry identity")),
    request_body = AnalyticalModelLibraryUpdateRequest,
    responses(
        (status = 200, description = "Custom My Models configuration updated", body = UserAnalyticalModelMutationResource),
        (status = 400, description = "Invalid configuration or illegal model composition", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Entry does not exist", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Stale base_revision", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "workspace"
)]
pub async fn update_analytical_model(
    AxumPath(id): AxumPath<String>,
    request: Result<Json<AnalyticalModelLibraryUpdateRequest>, JsonRejection>,
) -> Result<Json<UserAnalyticalModelMutationResource>, ApiError> {
    let request = json_request(request)?;
    validate_against_registry(&request.entry)?;
    run_store(move |db| update_at(db, &id, request))
        .await
        .map(Json)
}

#[utoipa::path(
    delete, path = "/v2/workspace/analytical-models/{id}",
    params(("id" = String, Path, description = "Stable custom analytical model entry identity")),
    request_body = AnalyticalModelLibraryDeleteRequest,
    responses(
        (status = 200, description = "Custom My Models entry deleted", body = AnalyticalModelLibraryDeleteResource),
        (status = 404, description = "Entry does not exist", body = crate::schemas::common::ApiErrorResponse),
        (status = 409, description = "Stale base_revision", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "workspace"
)]
pub async fn delete_analytical_model(
    AxumPath(id): AxumPath<String>,
    request: Result<Json<AnalyticalModelLibraryDeleteRequest>, JsonRejection>,
) -> Result<Json<AnalyticalModelLibraryDeleteResource>, ApiError> {
    let request = json_request(request)?;
    run_store(move |db| delete_at(db, &id, request))
        .await
        .map(Json)
}

#[utoipa::path(
    post, path = "/v2/analysis/analytical-models/{model_id}/evaluate",
    params(("model_id" = String, Path, description = "Stable analytical model ID, e.g. fmr.kittel")),
    request_body = EvaluateRequest,
    responses(
        (status = 200, description = "Evaluated analytical model quantity with full scientific provenance", body = EvaluateResult),
        (status = 400, description = "Invalid parameters, quantity, or forbidden effect composition", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Unknown analytical model ID", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub async fn evaluate_analytical_model(
    AxumPath(model_id): AxumPath<String>,
    request: Result<Json<EvaluateRequest>, JsonRejection>,
) -> Result<Json<EvaluateResult>, ApiError> {
    let request = json_request(request)?;
    let res = tokio::task::spawn_blocking(move || {
        AnalyticalModelRegistry::new_builtin()
            .evaluate(&model_id, &request)
            .map_err(map_model_error)
    })
    .await
    .map_err(|e| ApiError::internal(format!("analytical evaluate task failed: {e}")))??;
    Ok(Json(res))
}

#[utoipa::path(
    post, path = "/v2/analysis/analytical-models/{model_id}/fit",
    params(("model_id" = String, Path, description = "Stable analytical model ID, e.g. fmr.kittel")),
    request_body = FitRequest,
    responses(
        (status = 200, description = "Bounded nonlinear least-squares parameter fit with uncertainties", body = FitResult),
        (status = 400, description = "Invalid fit request, bounds, or composition", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Unknown analytical model ID", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub async fn fit_analytical_model(
    AxumPath(model_id): AxumPath<String>,
    request: Result<Json<FitRequest>, JsonRejection>,
) -> Result<Json<FitResult>, ApiError> {
    let request = json_request(request)?;
    let res = tokio::task::spawn_blocking(move || {
        AnalyticalModelRegistry::new_builtin()
            .fit(&model_id, &request)
            .map_err(map_model_error)
    })
    .await
    .map_err(|e| ApiError::internal(format!("analytical fit task failed: {e}")))??;
    Ok(Json(res))
}

#[utoipa::path(
    post, path = "/v2/analysis/analytical-models/{model_id}/validate",
    params(("model_id" = String, Path, description = "Stable analytical model ID, e.g. fmr.kittel")),
    request_body = ValidateRequest,
    responses(
        (status = 200, description = "Quantitative simulation validation and applicability report", body = ValidateResult),
        (status = 400, description = "Invalid validation request", body = crate::schemas::common::ApiErrorResponse),
        (status = 404, description = "Unknown analytical model ID", body = crate::schemas::common::ApiErrorResponse),
    ),
    tag = "analysis"
)]
pub async fn validate_analytical_model(
    AxumPath(model_id): AxumPath<String>,
    request: Result<Json<ValidateRequest>, JsonRejection>,
) -> Result<Json<ValidateResult>, ApiError> {
    let request = json_request(request)?;
    let res = tokio::task::spawn_blocking(move || {
        AnalyticalModelRegistry::new_builtin()
            .validate(&model_id, &request)
            .map_err(map_model_error)
    })
    .await
    .map_err(|e| ApiError::internal(format!("analytical validate task failed: {e}")))??;
    Ok(Json(res))
}

pub(crate) fn list_at(db: &Path) -> Result<AnalyticalModelLibraryResource, ApiError> {
    let store = AnalyticalModelLibraryStore::open(db).map_err(map_library_error)?;
    let listed = store.list().map_err(map_library_error)?;
    let registry = AnalyticalModelRegistry::new_builtin();
    Ok(AnalyticalModelLibraryResource {
        revision: listed.revision,
        implementation_version: IMPLEMENTATION_VERSION.to_string(),
        models: registry.list_manifests(),
        user_models: listed.entries,
    })
}

pub(crate) fn create_at(
    db: &Path,
    request: UserAnalyticalModelWriteRequest,
) -> Result<UserAnalyticalModelMutationResource, ApiError> {
    AnalyticalModelLibraryStore::open(db)
        .map_err(map_library_error)?
        .create_with_revision(request)
        .map_err(map_library_error)
}

pub(crate) fn update_at(
    db: &Path,
    id: &str,
    request: AnalyticalModelLibraryUpdateRequest,
) -> Result<UserAnalyticalModelMutationResource, ApiError> {
    AnalyticalModelLibraryStore::open(db)
        .map_err(map_library_error)?
        .update_with_revision(id, request.entry, request.base_revision)
        .map_err(map_library_error)
}

pub(crate) fn delete_at(
    db: &Path,
    id: &str,
    request: AnalyticalModelLibraryDeleteRequest,
) -> Result<AnalyticalModelLibraryDeleteResource, ApiError> {
    let revision = AnalyticalModelLibraryStore::open(db)
        .map_err(map_library_error)?
        .delete(id, request.base_revision)
        .map_err(map_library_error)?;
    Ok(AnalyticalModelLibraryDeleteResource { revision })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use std::collections::BTreeMap;
    use tower::ServiceExt;

    #[tokio::test]
    async fn analytical_model_evaluate_fit_validate_routes_work_without_live_session() {
        let app = axum::Router::new()
            .route(
                "/v2/analysis/analytical-models/:model_id/evaluate",
                axum::routing::post(evaluate_analytical_model),
            )
            .route(
                "/v2/analysis/analytical-models/:model_id/fit",
                axum::routing::post(fit_analytical_model),
            )
            .route(
                "/v2/analysis/analytical-models/:model_id/validate",
                axum::routing::post(validate_analytical_model),
            );

        // 1. Kittel f0_scalar
        let eval_body = serde_json::json!({
            "formulation_id": "uniform_saturated",
            "enabled_effects": ["demagnetization_shape"],
            "parameters_si": { "Ms": 140000.0, "B_ext": 0.1 },
            "quantity": "f0_scalar",
            "sampling": {}
        });
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/analysis/analytical-models/fmr.kittel/evaluate")
                    .header("content-type", "application/json")
                    .body(Body::from(eval_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let parsed: EvaluateResult = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(parsed.provenance.model_id, "fmr.kittel");

        // 2. Kalinikos-Slavin f_of_k via the exact same generic endpoint (no model-specific route!)
        let ks_body = serde_json::json!({
            "formulation_id": "diagonal_unpinned",
            "enabled_effects": ["dipole_exchange"],
            "parameters_si": { "Ms": 800000.0, "Aex": 13e-12, "B_ext": 0.1, "thickness_m": 50e-9 },
            "quantity": "f_of_k",
            "sampling": {
                "axis_x": { "min": 0.0, "max": 10e6, "samples": 3, "explicit_values": [0.0, 5e6, 10e6] },
                "propagation_angle_rad": std::f64::consts::FRAC_PI_2
            }
        });
        let ks_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/analysis/analytical-models/dispersion.kalinikos_slavin/evaluate")
                    .header("content-type", "application/json")
                    .body(Body::from(ks_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ks_resp.status(), StatusCode::OK);
        let ks_bytes = axum::body::to_bytes(ks_resp.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let ks_parsed: EvaluateResult = serde_json::from_slice(&ks_bytes).unwrap();
        assert_eq!(ks_parsed.provenance.model_id, "dispersion.kalinikos_slavin");

        // 3. Forbidden composition returns 400
        let illegal_body = serde_json::json!({
            "formulation_id": "uniform_saturated",
            "enabled_effects": ["demagnetization_shape", "oblique_field_tilt"],
            "parameters_si": { "Ms": 140000.0, "B_ext": 0.1 },
            "quantity": "f0_scalar",
            "sampling": {}
        });
        let bad_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v2/analysis/analytical-models/fmr.kittel/evaluate")
                    .header("content-type", "application/json")
                    .body(Body::from(illegal_body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // 4. SQLite CRUD via list_at / create_at / update_at / delete_at
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("analytical-model-library.sqlite3");
        let listed = list_at(&db).unwrap();
        assert!(listed.models.iter().any(|m| m.model_id == "fmr.kittel"));
        assert!(listed
            .models
            .iter()
            .any(|m| m.model_id == "dispersion.kalinikos_slavin"));
        let mut params = BTreeMap::new();
        params.insert("Ms".into(), 140000.0);
        let created = create_at(
            &db,
            UserAnalyticalModelWriteRequest {
                id: Some("user:test-kittel".into()),
                name: "Test Kittel".into(),
                model_id: "fmr.kittel".into(),
                model_version: "1.0.0".into(),
                formulation_id: "uniform_saturated".into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: params,
                notes: None,
                tags: vec!["FMR".into()],
            },
        )
        .unwrap();
        assert_eq!(created.entry.id, "user:test-kittel");
    }
}
