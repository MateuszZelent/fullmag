//! Artifact endpoints — list and streamed get (wildcard `*artifact_id` and `?path=` query route).

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderMap, HeaderValue};
use serde::Deserialize;
use utoipa::IntoParams;

use crate::artifacts::{
    read_stage_autosave_metadata, sanitize_artifact_relative_path, try_resolve_artifact_path,
};
use crate::data_root::DataRootPolicy;
use crate::error::ApiError;
use crate::router_v2::handlers::fs::{snapshot_session_dir, stream_existing_file_response};
use crate::session::{current_artifact_dir, read_artifacts_from_dir};
use crate::types::{AppState, ArtifactResource};

#[derive(Clone, Debug, Deserialize, IntoParams)]
pub struct ArtifactContentQuery {
    /// Relative artifact path (e.g. `imports/disk.stl` or `field-states/m.ovf`).
    pub path: String,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/artifacts",
    responses(
        (status = 200, description = "List of artifacts", body = Vec<crate::types::ArtifactResource>),
        (status = 304, description = "Artifact list not modified for the supplied ETag"),
        (status = 404, description = "No active workspace"),
    ),
    tag = "data"
)]
pub async fn list_artifacts(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let guard = state.current_live_state.read().await;
    let snapshot = guard
        .as_ref()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
    crate::ensure_current_live_request_context(
        snapshot,
        &request_context,
        state
            .current_live_session_epoch
            .load(std::sync::atomic::Ordering::Acquire),
    )?;
    let artifact_dir = current_artifact_dir(snapshot);
    let stage_execution = snapshot.stage_execution.clone();
    let provenance_by_path = snapshot
        .artifacts
        .iter()
        .filter_map(|entry| {
            entry
                .region_owned_provenance
                .clone()
                .map(|provenance| (entry.path.clone(), provenance))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut entries = snapshot.artifacts.clone();
    if let Some(artifact_dir) = artifact_dir.as_deref() {
        for disk_entry in read_artifacts_from_dir(Some(artifact_dir))?
            .into_iter()
            .filter(|entry| entry.kind == "stage_autosave")
        {
            if !entries.iter().any(|entry| entry.path == disk_entry.path) {
                entries.push(disk_entry);
            }
        }
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    let mut body = entries
        .into_iter()
        .map(|entry| {
            let mut resource = ArtifactResource::from(entry);
            if resource.region_owned_provenance.is_none() {
                resource.region_owned_provenance = provenance_by_path.get(&resource.path).cloned();
            }
            resource
        })
        .collect::<Vec<_>>();
    if let Some(artifact_dir) = artifact_dir {
        for artifact in &mut body {
            if artifact.kind != "stage_autosave" {
                continue;
            }
            let relative = sanitize_artifact_relative_path(&artifact.path)?;
            let mut metadata = read_stage_autosave_metadata(&artifact_dir.join(relative))?;
            for stage in &mut metadata.stages {
                if stage.complete {
                    continue;
                }
                if let Some(runtime_stage) = stage_execution.as_ref().and_then(|execution| {
                    execution.stages.iter().find(|runtime| {
                        runtime.stage_id.as_deref() == Some(stage.stage_id.as_str())
                    })
                }) {
                    stage.status = runtime_stage.status.as_str().to_string();
                }
            }
            artifact.stage_autosave = Some(metadata);
        }
    }
    let artifact_fingerprint = body
        .iter()
        .map(|entry| format!("{}:{}:{:?}", entry.kind, entry.path, entry.stage_autosave))
        .collect::<Vec<_>>()
        .join("|");
    let etag = crate::router_v2::handlers::shared::stable_strong_etag(&format!(
        "artifacts:{}:{}",
        body.len(),
        artifact_fingerprint
    ));
    Ok(crate::router_v2::handlers::shared::conditional_json_response(&headers, &etag, &body))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/artifacts/content",
    params(ArtifactContentQuery),
    responses(
        (status = 200, description = "Streamed artifact content (reverse-proxy safe query path)"),
        (status = 400, description = "Invalid artifact path"),
        (status = 403, description = "Symlink or forbidden path"),
        (status = 404, description = "Artifact not found"),
    ),
    tag = "data"
)]
pub async fn get_artifact_content(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ArtifactContentQuery>,
) -> Result<axum::response::Response, ApiError> {
    serve_artifact_by_relative_path(state, &query.path).await
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/data/artifacts/{artifact_id}",
    params(
        ("artifact_id" = String, Path, description = "Artifact relative path (supports nested segments)"),
    ),
    responses(
        (status = 200, description = "Streamed artifact content"),
        (status = 403, description = "Symlink or forbidden path"),
        (status = 404, description = "Artifact not found"),
    ),
    tag = "data"
)]
pub async fn get_artifact(
    State(state): State<Arc<AppState>>,
    AxumPath(artifact_id): AxumPath<String>,
) -> Result<axum::response::Response, ApiError> {
    serve_artifact_by_relative_path(state, &artifact_id).await
}

async fn serve_artifact_by_relative_path(
    state: Arc<AppState>,
    raw_artifact_path: &str,
) -> Result<axum::response::Response, ApiError> {
    let request_context = crate::capture_current_live_request_context(&state).await?;
    let (artifact_dir, session_dir) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        (current_artifact_dir(snapshot), snapshot_session_dir(snapshot))
    };

    let trimmed = raw_artifact_path.trim().trim_start_matches('/');
    let relative = sanitize_artifact_relative_path(trimmed)?;
    let relative_str = relative.to_string_lossy().replace('\\', "/");

    let resolved: Option<PathBuf> = if let Some(ref art_dir) = artifact_dir {
        if art_dir.is_dir() {
            if let Some(found) = try_resolve_artifact_path(art_dir, &relative_str)? {
                Some(found)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    }
    .or_else(|| {
        session_dir.as_ref().and_then(|sdir| {
            DataRootPolicy::resolve_relative_in_dir(sdir, &relative_str)
                .ok()
                .filter(|p| p.is_file())
        })
    });

    let resolved = resolved
        .ok_or_else(|| ApiError::not_found(format!("artifact '{}' not found", trimmed)))?;

    let content_type = match resolved.extension().and_then(|ext| ext.to_str()) {
        Some("json") => "application/json; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    let file_name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact.bin")
        .to_string();

    crate::validate_current_live_request_context(&state, &request_context).await?;
    let mut response = stream_existing_file_response(resolved, &file_name)?;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    Ok(response)
}
