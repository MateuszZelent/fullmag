//! `/v2/workspace/drafts`: unsaved scene edits left by closed sessions.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::Json;
use serde::Serialize;
use utoipa::ToSchema;

use crate::error::ApiError;
use crate::scene_draft;
use crate::types::AppState;

/// Unsaved edits of one closed session.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct WorkspaceDraft {
    pub id: String,
    pub name: String,
    /// RFC 3339 time of the last stored edit.
    pub updated_at: String,
    pub object_count: u32,
    /// Script the session was opened from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_path: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct WorkspaceDraftList {
    /// Newest first. Drafts of open sessions are not listed.
    pub drafts: Vec<WorkspaceDraft>,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct WorkspaceDraftRestored {
    pub session_id: String,
    pub name: String,
}

#[utoipa::path(
    get,
    path = "/v2/workspace/drafts",
    responses(
        (status = 200, description = "Unsaved edits of closed sessions", body = WorkspaceDraftList),
    ),
    tag = "workspace"
)]
pub(crate) async fn list_drafts(
    State(state): State<Arc<AppState>>,
) -> Result<Json<WorkspaceDraftList>, ApiError> {
    let drafts = scene_draft::list(&state)
        .await?
        .into_iter()
        .map(|draft| WorkspaceDraft {
            object_count: u32::try_from(draft.scene_document.objects.len()).unwrap_or(u32::MAX),
            id: draft.draft_id,
            name: draft.name,
            updated_at: draft.updated_at,
            script_path: Some(draft.script_path).filter(|path| !path.trim().is_empty()),
        })
        .collect();
    Ok(Json(WorkspaceDraftList { drafts }))
}

#[utoipa::path(
    delete,
    path = "/v2/workspace/drafts/{id}",
    params(("id" = String, Path, description = "Draft id")),
    responses(
        (status = 200, description = "Draft removed; the remaining drafts", body = WorkspaceDraftList),
        (status = 404, description = "The draft no longer exists"),
        (status = 409, description = "The draft belongs to an open session, or the database is read-only"),
    ),
    tag = "workspace"
)]
pub(crate) async fn discard_draft(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<WorkspaceDraftList>, ApiError> {
    scene_draft::discard(&state, &id).await?;
    list_drafts(State(state)).await
}

#[utoipa::path(
    post,
    path = "/v2/workspace/drafts/{id}/restore",
    params(("id" = String, Path, description = "Draft id")),
    responses(
        (status = 200, description = "Draft opened in a new session; it stays unsaved", body = WorkspaceDraftRestored),
        (status = 404, description = "The draft no longer exists"),
        (status = 409, description = "The draft belongs to an open session or cannot be read"),
    ),
    tag = "workspace"
)]
pub(crate) async fn restore_draft(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<WorkspaceDraftRestored>, ApiError> {
    let (session_id, name) = scene_draft::restore(&state, &id).await?;
    Ok(Json(WorkspaceDraftRestored { session_id, name }))
}
