//! Asset import endpoint under the canonical v2 contract.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::error::ApiError;
use crate::schemas::projects::ProjectFromScriptLimitGateResource;
use crate::types::{AppState, ImportSessionAssetRequest, SessionAssetImportResponse};

#[utoipa::path(
    post,
    path = "/v2/sessions/current/persistence/assets/import",
    request_body = ImportSessionAssetRequest,
    responses(
        (status = 200, description = "Asset imported", body = SessionAssetImportResponse),
        (status = 404, description = "No active workspace"),
        (status = 409, description = "STL budget confirmation required or the import scope changed", body = ProjectFromScriptLimitGateResource),
    ),
    tag = "persistence"
)]
pub async fn import_asset(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ImportSessionAssetRequest>,
) -> Result<Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    match crate::import_asset_for_current_workspace(&state, &request_context, req).await? {
        crate::SessionAssetImportOutcome::Imported(response) => Ok(Json(response).into_response()),
        crate::SessionAssetImportOutcome::LimitGate(gate) => {
            Ok((StatusCode::CONFLICT, Json(gate)).into_response())
        }
    }
}
