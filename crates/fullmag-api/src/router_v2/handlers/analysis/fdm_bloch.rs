//! Session-independent Bloch analysis of a saved FDM equilibrium.
use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use sha2::{Digest, Sha256};

use crate::{
    analysis::fdm_bloch::{self, output_root, validate_job_id},
    error::ApiError,
    router_v2::handlers::shared::{if_none_match_matches, stable_strong_etag},
    schemas::fdm_bloch::{FdmBlochJob, FdmBlochRequest},
    types::AppState,
};

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/fdm-bloch/jobs",
    request_body = FdmBlochRequest,
    responses(
        (status = 202, description = "CPU FP64 Bloch eigensolve started", body = FdmBlochJob),
        (status = 400, description = "Invalid path, sample count or mode count"),
        (status = 403, description = "Disallowed source or destination"),
        (status = 422, description = "Invalid request body"),
        (status = 429, description = "A Bloch worker is already running")
    ),
    tag = "analysis"
)]
pub async fn submit_fdm_bloch_job(
    State(state): State<Arc<AppState>>,
    Json(request): Json<FdmBlochRequest>,
) -> Result<(StatusCode, Json<FdmBlochJob>), ApiError> {
    let _compiled_verification_guard =
        crate::compiled_verification_lock::acquire_compute_admission_guard()?;
    let job = fdm_bloch::submit(&state, request).await?;
    Ok((StatusCode::ACCEPTED, Json(job)))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}",
    params(("job_id" = String, Path)),
    responses(
        (status = 200, description = "Current job or completed manifest", body = FdmBlochJob),
        (status = 400, description = "Invalid job identifier"),
        (status = 404, description = "Unknown job")
    ),
    tag = "analysis"
)]
pub async fn get_fdm_bloch_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Response, ApiError> {
    let job = job_snapshot(&state, job_id, false).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(job)).into_response())
}

#[utoipa::path(
    post,
    path = "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}/cancel",
    params(("job_id" = String, Path)),
    responses(
        (status = 200, description = "Cancelled or already terminal job", body = FdmBlochJob),
        (status = 400, description = "Invalid job identifier"),
        (status = 404, description = "Unknown job")
    ),
    tag = "analysis"
)]
pub async fn cancel_fdm_bloch_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<FdmBlochJob>, ApiError> {
    job_snapshot(&state, job_id, true).await.map(Json)
}

async fn job_snapshot(
    state: &AppState,
    id: String,
    cancel: bool,
) -> Result<FdmBlochJob, ApiError> {
    validate_job_id(&id)?;
    if let Some(job) = state.fdm_bloch_jobs.transient(&id, cancel) {
        return Ok(job);
    }
    let root = output_root(state);
    tokio::task::spawn_blocking(move || fdm_bloch::read_result(&root, &id))
        .await
        .map_err(|error| ApiError::internal(format!("Bloch result task failed: {error}")))?
}

#[utoipa::path(
    get,
    path = "/v2/analysis/postprocessing/fdm-bloch/jobs/{job_id}/modes/{sample_index}/{mode_index}",
    params(
        ("job_id" = String, Path),
        ("sample_index" = u32, Path, description = "Zero-based path sample"),
        ("mode_index" = u32, Path, description = "Zero-based mode within the sample"),
        ("If-None-Match" = Option<String>, Header)
    ),
    responses(
        (status = 200, description = "FMVP v2, f64, ReX ImX ReY ImY ReZ ImZ per cell",
            content_type = "application/octet-stream", headers(("ETag" = String, description = "SHA-256 of FMVP body"))),
        (status = 304, description = "Unchanged mode"),
        (status = 400, description = "Invalid identifier or indices"),
        (status = 404, description = "No published mode at this index"),
        (status = 409, description = "Invalid stored mode or manifest")
    ),
    tag = "analysis"
)]
pub async fn get_fdm_bloch_mode(
    State(state): State<Arc<AppState>>,
    Path((id, sample, mode)): Path<(String, u32, u32)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    validate_job_id(&id)?;
    let root = output_root(&state);
    let (bytes, etag) = tokio::task::spawn_blocking(move || {
        let bytes = fdm_bloch::read_mode(&root, &id, sample, mode)?;
        let etag = stable_strong_etag(&format!("{:x}", Sha256::digest(&bytes)));
        Ok::<_, ApiError>((bytes, etag))
    })
    .await
    .map_err(|error| ApiError::internal(format!("Bloch mode task failed: {error}")))??;

    let cache = [(header::ETAG, etag.as_str()), (header::CACHE_CONTROL, "private, no-cache")];
    if if_none_match_matches(&headers, &etag) {
        return Ok((StatusCode::NOT_MODIFIED, cache).into_response());
    }
    Ok((cache, [(header::CONTENT_TYPE, "application/octet-stream")], bytes).into_response())
}
