use std::path::PathBuf;
use std::sync::Arc;

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::error::ApiError;
use crate::resource_limits::{
    LimitId, LimitsPolicy, PolicyError, WorkspaceLimit, WorkspaceLimitChange,
};
use crate::types::AppState;

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct WorkspaceLimitsResource {
    pub revision: u64,
    pub limits: Vec<WorkspaceLimit>,
    /// Free bytes on the filesystem of the accepted session store.
    #[schema(required = true, nullable = true)]
    pub storage_free_bytes: Option<u64>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkspaceLimitsPatch {
    pub expected_revision: u64,
    pub changes: Vec<WorkspaceLimitChange>,
}

#[utoipa::path(
    get,
    path = "/v2/workspace/limits",
    responses(
        (status = 200, description = "Workspace resource limits and filesystem capacity", body = WorkspaceLimitsResource),
    ),
    tag = "workspace"
)]
pub(crate) async fn get_workspace_limits(
    State(state): State<Arc<AppState>>,
) -> Result<Json<WorkspaceLimitsResource>, ApiError> {
    run(&state, |path| LimitsPolicy::load(&path))
        .await
        .map(Json)
}

#[utoipa::path(
    patch,
    path = "/v2/workspace/limits",
    request_body = WorkspaceLimitsPatch,
    responses(
        (status = 200, description = "Workspace policy saved with its current revision", body = WorkspaceLimitsResource),
        (status = 400, description = "Invalid policy change"),
        (status = 409, description = "Policy revision changed or workspace database is read-only"),
    ),
    tag = "workspace"
)]
pub(crate) async fn patch_workspace_limits(
    State(state): State<Arc<AppState>>,
    Json(patch): Json<WorkspaceLimitsPatch>,
) -> Result<Json<WorkspaceLimitsResource>, ApiError> {
    run(&state, move |path| {
        LimitsPolicy::update(&path, patch.expected_revision, &patch.changes)
    })
    .await
    .map(Json)
}

async fn run(
    state: &AppState,
    action: impl FnOnce(PathBuf) -> Result<LimitsPolicy, PolicyError> + Send + 'static,
) -> Result<WorkspaceLimitsResource, ApiError> {
    let path = workspace_db_path(state)?;
    let storage = state.submit_store_root.clone();
    tokio::task::spawn_blocking(move || {
        let policy = action(path).map_err(map_policy_error)?;
        let storage_free_bytes = storage.as_deref().and_then(|path| {
            fullmag_runtime_control::local_resources::available_storage_bytes(path).ok()
        });
        let ram_capacity =
            fullmag_runtime_control::compute_node_probe::current_process_memory_capacity_bytes()
                .ok();
        let mut limits = policy.entries();
        if let Some(ram) = limits
            .iter_mut()
            .find(|row| row.id == LimitId::PhysicalRamCapacity)
        {
            ram.current_value = ram_capacity;
        }
        Ok(WorkspaceLimitsResource {
            revision: policy.revision,
            limits,
            storage_free_bytes,
        })
    })
    .await
    .map_err(|error| ApiError::internal(format!("read workspace limits: {error}")))?
}

pub(crate) fn workspace_db_path(state: &AppState) -> Result<PathBuf, ApiError> {
    state.workspace_db_path_override.clone().map_or_else(
        || {
            fullmag_workspace::default_database_path()
                .map_err(|error| ApiError::internal(error.to_string()))
        },
        Ok,
    )
}

pub(crate) fn map_policy_error(error: PolicyError) -> ApiError {
    match error {
        PolicyError::Invalid(message) => ApiError::bad_request(message),
        PolicyError::StaleRevision => {
            ApiError::conflict_with_code("workspace_limits_revision_mismatch", error.to_string())
        }
        PolicyError::Database(fullmag_workspace::WorkspaceError::ReadOnly { .. }) => {
            ApiError::conflict_with_code("workspace_read_only", error.to_string())
        }
        PolicyError::Database(error) => ApiError::internal(error.to_string()),
    }
}
