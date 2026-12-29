use axum::{extract::State, http::StatusCode, Json};
use fullmag_workspace::{OpenOutcome, Workspace};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::data_root::DataRootPolicy;
use crate::router_v2::handlers::fs::active_session_dir_for_state;
use crate::schemas::output_storage::{
    hdf5_unavailable_reason, supported_output_formats, OutputDataFormatSchema,
    OutputStorageDefaultsRequest, OutputStorageDefaultsResource,
};
use crate::server_mode::ServerDeploymentMode;
use crate::types::AppState;
use crate::ApiError;

const DEFAULTS_KEY: &str = "output_storage.defaults.v1";

#[utoipa::path(
    get,
    path = "/v2/platform/output-storage",
    responses(
        (status = 200, description = "Resolved output storage defaults and runtime format capabilities", body = OutputStorageDefaultsResource),
        (status = 500, description = "Storage defaults could not be read"),
    ),
    tag = "platform"
)]
pub async fn get_output_storage_defaults(
    State(state): State<Arc<AppState>>,
) -> Result<Json<OutputStorageDefaultsResource>, ApiError> {
    let policy = state.data_root_policy.clone();
    let settings = tokio::task::spawn_blocking(move || load_defaults_with_policy(&policy))
        .await
        .map_err(|_| ApiError::internal("output storage defaults read task failed"))??;
    Ok(Json(resource(settings)))
}

#[utoipa::path(
    put,
    path = "/v2/platform/output-storage",
    request_body = OutputStorageDefaultsRequest,
    responses(
        (status = 200, description = "Output storage defaults saved", body = OutputStorageDefaultsResource),
        (status = 400, description = "Invalid output storage defaults"),
        (status = 403, description = "Output or temporary directory outside server DataRootPolicy"),
        (status = 500, description = "Output storage defaults could not be saved"),
    ),
    tag = "platform"
)]
pub async fn put_output_storage_defaults(
    State(state): State<Arc<AppState>>,
    Json(settings): Json<OutputStorageDefaultsRequest>,
) -> Result<(StatusCode, Json<OutputStorageDefaultsResource>), ApiError> {
    settings.validate().map_err(ApiError::bad_request)?;
    let session_dir = active_session_dir_for_state(&state, None).await;
    validate_output_storage_policy(&settings, &state.data_root_policy, session_dir.as_deref())?;
    let saved = tokio::task::spawn_blocking(move || save_defaults(settings))
        .await
        .map_err(|_| ApiError::internal("output storage defaults write task failed"))??;
    Ok((StatusCode::OK, Json(resource(saved))))
}

/// Enforce `DataRootPolicy` on `output_parent` (must stay within `DataRootPolicy` / active `session_dir`)
/// and `temp_parent` (allowed under `<state_root>/tmp` or `DataRootPolicy`).
pub(crate) fn validate_output_storage_paths_policy(
    output_parent: Option<&str>,
    temp_parent: Option<&str>,
    policy: &DataRootPolicy,
    session_dir: Option<&Path>,
) -> Result<(), ApiError> {
    if !policy.is_locked() {
        return Ok(());
    }
    if let Some(raw_out) = output_parent.map(str::trim).filter(|s| !s.is_empty()) {
        policy.validate_output_parent(raw_out, session_dir)?;
    }
    if let Some(raw_tmp) = temp_parent.map(str::trim).filter(|s| !s.is_empty()) {
        policy.validate_temp_parent(raw_tmp)?;
    }
    Ok(())
}

pub(crate) fn validate_output_storage_policy(
    settings: &OutputStorageDefaultsRequest,
    policy: &DataRootPolicy,
    session_dir: Option<&Path>,
) -> Result<(), ApiError> {
    validate_output_storage_paths_policy(
        Some(settings.output_parent.as_str()),
        settings.temp_parent.as_deref(),
        policy,
        session_dir,
    )
}

pub(crate) fn load_defaults() -> Result<OutputStorageDefaultsRequest, ApiError> {
    let (workspace, outcome) = Workspace::open_default().map_err(|error| {
        ApiError::internal(format!("failed to open workspace defaults: {error}"))
    })?;
    if let OpenOutcome::Quarantined { backup, reason } = outcome {
        return Err(ApiError::internal(format!(
            "workspace defaults database was quarantined at {} and saved output settings were not read: {reason}",
            backup.display()
        )));
    }
    match workspace.get_kv(DEFAULTS_KEY).map_err(|error| {
        ApiError::internal(format!("failed to read output storage defaults: {error}"))
    })? {
        Some(value) => {
            let settings =
                serde_json::from_value::<OutputStorageDefaultsRequest>(value).map_err(|error| {
                    ApiError::internal(format!(
                        "saved output storage defaults are invalid: {error}"
                    ))
                })?;
            settings.validate_paths().map_err(|error| {
                ApiError::internal(format!(
                    "saved output storage defaults are invalid: {error}"
                ))
            })?;
            Ok(settings)
        }
        None => default_settings(),
    }
}

pub(crate) fn load_defaults_with_policy(
    policy: &DataRootPolicy,
) -> Result<OutputStorageDefaultsRequest, ApiError> {
    let (workspace, outcome) = Workspace::open_default().map_err(|error| {
        ApiError::internal(format!("failed to open workspace defaults: {error}"))
    })?;
    if let OpenOutcome::Quarantined { backup, reason } = outcome {
        return Err(ApiError::internal(format!(
            "workspace defaults database was quarantined at {} and saved output settings were not read: {reason}",
            backup.display()
        )));
    }
    match workspace.get_kv(DEFAULTS_KEY).map_err(|error| {
        ApiError::internal(format!("failed to read output storage defaults: {error}"))
    })? {
        Some(value) => {
            let settings =
                serde_json::from_value::<OutputStorageDefaultsRequest>(value).map_err(|error| {
                    ApiError::internal(format!(
                        "saved output storage defaults are invalid: {error}"
                    ))
                })?;
            settings.validate_paths().map_err(|error| {
                ApiError::internal(format!(
                    "saved output storage defaults are invalid: {error}"
                ))
            })?;
            if policy.is_locked()
                && validate_output_storage_policy(&settings, policy, None).is_err()
            {
                tracing::warn!(
                    stored_output_parent = %settings.output_parent,
                    "saved output storage defaults fall outside locked DataRootPolicy; falling back to persistent policy defaults"
                );
                return default_settings_for_policy(policy);
            }
            Ok(settings)
        }
        None => default_settings_for_policy(policy),
    }
}

pub(crate) fn default_settings_for_policy(
    policy: &DataRootPolicy,
) -> Result<OutputStorageDefaultsRequest, ApiError> {
    let output_parent = policy
        .default_output_parent()
        .into_os_string()
        .into_string()
        .map_err(|_| ApiError::internal("resolved output storage path is not valid UTF-8"))?;
    let temp_parent = match policy.default_temp_parent() {
        Some(path) => Some(
            path.into_os_string()
                .into_string()
                .map_err(|_| ApiError::internal("resolved temp storage path is not valid UTF-8"))?,
        ),
        None => None,
    };
    let settings = OutputStorageDefaultsRequest {
        output_parent,
        temp_parent,
        data_format: OutputDataFormatSchema::Zarr,
        cleanup: Default::default(),
        existing_output: Default::default(),
    };
    settings.validate_paths().map_err(|error| {
        ApiError::internal(format!(
            "resolved output storage defaults are invalid: {error}"
        ))
    })?;
    Ok(settings)
}

fn save_defaults(
    settings: OutputStorageDefaultsRequest,
) -> Result<OutputStorageDefaultsRequest, ApiError> {
    let (workspace, outcome) = Workspace::open_default().map_err(|error| {
        ApiError::internal(format!("failed to open workspace defaults: {error}"))
    })?;
    match outcome {
        OpenOutcome::Quarantined { backup, reason } => {
            return Err(ApiError::internal(format!(
                "workspace defaults database was quarantined at {}: {reason}",
                backup.display()
            )));
        }
        OpenOutcome::ReadOnlyNewerSchema { found, supported } => {
            return Err(ApiError::internal(format!(
                "workspace defaults database is read-only (schema {found}, supported {supported}); output settings were not saved"
            )));
        }
        OpenOutcome::Created | OpenOutcome::Ready | OpenOutcome::Migrated { .. } => {}
    }
    let value = serde_json::to_value(&settings).map_err(|error| {
        ApiError::internal(format!("failed to encode output storage defaults: {error}"))
    })?;
    workspace.set_kv(DEFAULTS_KEY, &value).map_err(|error| {
        ApiError::internal(format!("failed to save output storage defaults: {error}"))
    })?;
    Ok(settings)
}

fn default_settings() -> Result<OutputStorageDefaultsRequest, ApiError> {
    let is_remote = ServerDeploymentMode::from_env()
        .map(ServerDeploymentMode::is_remote)
        .unwrap_or(false);
    let output_parent = match std::env::var_os("FULLMAG_PROJECT_STORAGE_ROOT") {
        Some(root) => {
            let root = PathBuf::from(root);
            if !root.is_absolute() {
                return Err(ApiError::internal(
                    "FULLMAG_PROJECT_STORAGE_ROOT must be absolute to resolve output defaults",
                ));
            }
            root.join("runs").join("projects")
        }
        None if is_remote => {
            let data_root = std::env::var_os("FULLMAG_DATA_ROOT")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::current_dir().ok())
                .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
                .ok_or_else(|| {
                    ApiError::internal("failed to resolve remote data_root for output defaults")
                })?;
            data_root.join("results")
        }
        None => fullmag_workspace::state_dir()
            .map_err(|error| {
                ApiError::internal(format!(
                    "failed to resolve Fullmag state directory: {error}"
                ))
            })?
            .join("projects"),
    };
    let temp_parent = if is_remote {
        fullmag_workspace::state_dir()
            .ok()
            .and_then(|dir| dir.join("tmp").into_os_string().into_string().ok())
    } else {
        None
    };
    let output_parent = output_parent
        .into_os_string()
        .into_string()
        .map_err(|_| ApiError::internal("resolved output storage path is not valid UTF-8"))?;
    let settings = OutputStorageDefaultsRequest {
        output_parent,
        temp_parent,
        data_format: OutputDataFormatSchema::Zarr,
        cleanup: Default::default(),
        existing_output: Default::default(),
    };
    settings.validate_paths().map_err(|error| {
        ApiError::internal(format!(
            "resolved output storage defaults are invalid: {error}"
        ))
    })?;
    Ok(settings)
}

fn resource(settings: OutputStorageDefaultsRequest) -> OutputStorageDefaultsResource {
    OutputStorageDefaultsResource {
        output_parent: settings.output_parent,
        temp_parent: settings.temp_parent,
        data_format: settings.data_format,
        cleanup: settings.cleanup,
        existing_output: settings.existing_output,
        supported_formats: supported_output_formats(),
        hdf5_unavailable_reason: hdf5_unavailable_reason(),
    }
}
