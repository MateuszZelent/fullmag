//! OpenAPI v2 handlers for Magnetic Textures live session observation, batch/spectroscopy jobs,
//! binary `FMTB.v1` payload blocks, and verified OOXML `.pptx` report generation/download.

use std::fs;
use std::sync::Arc;

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    Json,
};

use crate::{
    analysis::texture_jobs::{sha256_hex_bytes, FMTB_CODEC_V1},
    error::ApiError,
    router_v2::handlers::{
        data::field_resolution::is_fdm_snapshot,
        sessions::status::{domain_generation_id, field_quantity_revision},
    },
    schemas::magnetic_textures::*,
    types::AppState,
};

fn build_etag(token: &str) -> String {
    format!("\"{token}\"")
}

fn etag_matches(headers: &HeaderMap, expected_etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| {
            raw.split(',').map(str::trim).any(|item| {
                item == "*"
                    || item == expected_etag
                    || item.trim_start_matches("W/") == expected_etag
            })
        })
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/textures",
    responses(
        (status = 200, description = "Live Magnetic Textures monitors, subscriptions, lag, and capabilities", body = LiveTexturesAnalysisResourceV2),
        (status = 404, description = "No active live workspace"),
        (status = 409, description = "Stale session scope")
    ),
    tag = "analysis"
)]
pub async fn get_live_textures_analysis(
    State(state): State<Arc<AppState>>,
) -> Result<Json<LiveTexturesAnalysisResourceV2>, ApiError> {
    let req_ctx = crate::capture_current_live_request_context(&state).await?;
    let snapshot = state
        .current_live_state
        .read()
        .await
        .clone()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    let field_rev = snapshot
        .live_state
        .as_ref()
        .and_then(|ls| ls.latest_step.magnetization.as_ref())
        .map(|_| field_quantity_revision(&snapshot, "m").max(1));
    let is_fem = snapshot.fem_mesh.is_some() && !is_fdm_snapshot(&snapshot);
    let mesh_rev = is_fem.then(|| snapshot.mesh_revision.max(1));
    let dom_gen = domain_generation_id(&snapshot).to_string();

    let mut resource = state.live_textures.snapshot_live_resource(
        &req_ctx.session_id,
        req_ctx.session_epoch,
        &snapshot,
        field_rev,
        mesh_rev,
        dom_gen,
    );
    if let Some(root) = state.submit_store_root.clone() {
        let run = snapshot.session.run_id.clone();
        let streams = tokio::task::spawn_blocking(move || {
            crate::accepted_texture_spool::authored_streams(&root, &run)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(format!("read authored texture monitors: {e:#}")))?;
        for (_, identity, monitors, completed) in streams {
            for monitor in monitors {
                if resource.monitors.iter().any(|m| {
                    m.monitor_id == monitor.monitor_id
                        && m.stage_id.as_deref() == Some(identity.stage_id.as_str())
                }) {
                    continue;
                }
                let support: TextureSupportRequestV2 = serde_json::from_value(
                    serde_json::to_value(&monitor.support)
                        .map_err(|e| ApiError::internal(e.to_string()))?,
                )
                .map_err(|e| ApiError::internal(e.to_string()))?;
                resource.monitors.push(LiveTextureMonitorSummaryV2 {
                    monitor_id: monitor.monitor_id,
                    name: monitor.name,
                    stage_id: Some(identity.stage_id.clone()),
                    object_id: monitor.object_id,
                    support,
                    every_s: monitor.every_s,
                    storage_policy: serde_json::from_value(
                        serde_json::to_value(monitor.storage_policy).unwrap(),
                    )
                    .unwrap(),
                    texture_family: serde_json::from_value(
                        serde_json::to_value(monitor.texture_family).unwrap(),
                    )
                    .unwrap(),
                    requested_analysis_device: serde_json::from_value(
                        serde_json::to_value(monitor.analysis_device).unwrap(),
                    )
                    .unwrap(),
                    resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
                    status: if completed {
                        LiveTextureMonitorStatusV2::Completed
                    } else {
                        LiveTextureMonitorStatusV2::Idle
                    },
                    latest_frame_id: None,
                    latest_sequence: None,
                    latest_source_step: None,
                    latest_source_time_s: None,
                    lag_frames: 0,
                    lag_s: 0.0,
                    dropped_frame_count: 0,
                    gap_count: 0,
                    active_track_count: 0,
                    segment_id: 1,
                    warnings: vec![],
                });
            }
        }
    }
    if let Some(scene) = snapshot.scene_document.as_ref() {
        for monitor in &scene.monitors.textures {
            if resource.monitors.iter().any(|m| m.monitor_id == monitor.monitor_id) {
                continue;
            }
            resource.monitors.push(LiveTextureMonitorSummaryV2 {
                monitor_id: monitor.monitor_id.clone(),
                name: monitor.name.clone(),
                stage_id: monitor.stage_id.clone(),
                object_id: monitor.object_id.clone(),
                support: serde_json::from_value(serde_json::to_value(&monitor.support)
                    .map_err(|e| ApiError::internal(e.to_string()))?)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
                every_s: monitor.every_s,
                storage_policy: serde_json::from_value(serde_json::to_value(monitor.storage_policy)
                    .map_err(|e| ApiError::internal(e.to_string()))?)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
                texture_family: serde_json::from_value(serde_json::to_value(monitor.texture_family)
                    .map_err(|e| ApiError::internal(e.to_string()))?)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
                requested_analysis_device: serde_json::from_value(serde_json::to_value(monitor.analysis_device)
                    .map_err(|e| ApiError::internal(e.to_string()))?)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
                resolved_analysis_device: TextureAnalysisDeviceV2::Cpu,
                status: LiveTextureMonitorStatusV2::Idle,
                latest_frame_id: None, latest_sequence: None, latest_source_step: None,
                latest_source_time_s: None, lag_frames: 0, lag_s: 0.0, dropped_frame_count: 0,
                gap_count: 0, active_track_count: 0, segment_id: 1, warnings: vec![],
            });
        }
    }
    Ok(Json(resource))
}

fn apply_authored_texture_monitor(
    request: &mut CreateTextureSubscriptionRequestV2,
    monitor: &fullmag_ir::TextureMonitorIR,
    stage_id: Option<&str>,
) -> Result<(), ApiError> {
            if monitor
                .object_id
                .as_ref()
                .is_some_and(|o| o != &request.object_id)
            {
                return Err(ApiError::conflict_with_code(
                    "texture_object_mismatch",
                    "Authored monitor targets a different object",
                ));
            }
            request.stage_id = stage_id.map(str::to_owned).or_else(|| request.stage_id.clone());
            request.storage_policy = Some(
                serde_json::from_value(
                    serde_json::to_value(monitor.storage_policy)
                        .map_err(|e| ApiError::internal(e.to_string()))?,
                )
                .map_err(|e| ApiError::internal(e.to_string()))?,
            );
            request.support = serde_json::from_value(
                serde_json::to_value(&monitor.support)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
            request.texture_family = serde_json::from_value(
                serde_json::to_value(monitor.texture_family)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
            request.analysis_device = serde_json::from_value(
                serde_json::to_value(monitor.analysis_device)
                    .map_err(|e| ApiError::internal(e.to_string()))?,
            )
            .map_err(|e| ApiError::internal(e.to_string()))?;
            request.config = Some(serde_json::json!({"every_s": monitor.every_s}));
    Ok(())
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/analysis/textures/subscriptions",
    request_body = CreateTextureSubscriptionRequestV2,
    responses(
        (status = 201, description = "Live Magnetic Textures subscription created", body = LiveTextureSubscriptionResourceV2),
        (status = 200, description = "Idempotent replay of existing subscription", body = LiveTextureSubscriptionResourceV2),
        (status = 404, description = "Session or target object not found"),
        (status = 409, description = "Scene revision or session scope conflict"),
        (status = 422, description = "Forced GPU analysis device or unsupported geometry rejected")
    ),
    tag = "analysis"
)]
pub async fn create_live_texture_subscription(
    State(state): State<Arc<AppState>>,
    Json(mut request): Json<CreateTextureSubscriptionRequestV2>,
) -> Result<Response, ApiError> {
    let req_ctx = crate::capture_current_live_request_context(&state).await?;
    let snapshot = state
        .current_live_state
        .read()
        .await
        .clone()
        .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;

    // Scene declarations are available before Solve creates an accepted spool.
    if let (Some(scene), Some(monitor_id)) = (&snapshot.scene_document, &request.monitor_id) {
        let matches = scene.monitors.textures.iter().filter(|m| &m.monitor_id == monitor_id
            && request.stage_id.as_deref().is_none_or(|stage| m.stage_id.as_deref().is_none_or(|id| id == stage)))
            .collect::<Vec<_>>();
        if matches.len() > 1 {
            return Err(ApiError::conflict_with_code("texture_monitor_ambiguous", "Specify the authored stage_id"));
        }
        if let Some(monitor) = matches.first() {
            apply_authored_texture_monitor(&mut request, monitor, monitor.stage_id.as_deref())?;
        }
    }

    // A named authored monitor owns its support and cadence, including when
    // the script has already completed before the viewport subscribes.
    if let (Some(root), Some(monitor_id)) =
        (state.submit_store_root.clone(), request.monitor_id.clone())
    {
        let run = snapshot.session.run_id.clone();
        let streams = tokio::task::spawn_blocking(move || {
            crate::accepted_texture_spool::authored_streams(&root, &run)
        })
        .await
        .map_err(|e| ApiError::internal(e.to_string()))?
        .map_err(|e| ApiError::internal(format!("read authored texture monitors: {e:#}")))?;
        let mut matches = Vec::new();
        for (_, id, monitors, _) in &streams {
            if request.stage_id.as_ref().is_some_and(|s| s != &id.stage_id) {
                continue;
            }
            for monitor in monitors {
                if monitor.monitor_id == monitor_id {
                    matches.push((id, monitor));
                }
            }
        }
        if matches.len() > 1 {
            return Err(ApiError::conflict_with_code(
                "texture_monitor_ambiguous",
                "Specify the authored stage_id",
            ));
        }
        if let Some((id, monitor)) = matches.first() {
            apply_authored_texture_monitor(&mut request, monitor, Some(&id.stage_id))?;
        }
    }

    let (subscription, created) = state.live_textures.create_subscription(
        &req_ctx.session_id,
        req_ctx.session_epoch,
        &snapshot,
        request,
    )?;

    if created {
        if let Some(root) = state.submit_store_root.as_deref() {
            if let Err(error) = crate::accepted_texture_spool::write_demand(
                root,
                &snapshot.session.run_id,
                state
                    .live_textures
                    .demanded_intervals(&req_ctx.session_id, req_ctx.session_epoch),
            ) {
                let _ = state.live_textures.delete_subscription(
                    &subscription.subscription_id,
                    &req_ctx.session_id,
                    req_ctx.session_epoch,
                );
                return Err(ApiError::internal(format!(
                    "publish texture demand: {error:#}"
                )));
            }
        }
        crate::analysis::live_texture_realtime::start(state.clone());
        let initial_stream = state.live_textures
            .accepted_stream(&req_ctx.session_id, req_ctx.session_epoch)
            .filter(|(_, header)| header.run_id == snapshot.session.run_id)
            .map(|(_, header)| crate::accepted_texture_spool::TextureStreamIdentity::from_header(&header));
        crate::analysis::live_texture_worker::start_subscription(
            state.clone(),
            subscription.clone(),
            initial_stream,
        );
    }

    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(subscription)).into_response())
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/current/analysis/textures/subscriptions/{subscription_id}",
    params(("subscription_id" = String, Path, description = "Live texture subscription identifier")),
    responses(
        (status = 200, description = "Live Magnetic Textures subscription released", body = DeleteTextureSubscriptionResponseV2),
        (status = 404, description = "Subscription not found"),
        (status = 409, description = "Stale session scope")
    ),
    tag = "analysis"
)]
pub async fn delete_live_texture_subscription(
    State(state): State<Arc<AppState>>,
    Path(subscription_id): Path<String>,
) -> Result<Json<DeleteTextureSubscriptionResponseV2>, ApiError> {
    let req_ctx = crate::capture_current_live_request_context(&state).await?;
    let deleted = state.live_textures.delete_subscription(
        &subscription_id,
        &req_ctx.session_id,
        req_ctx.session_epoch,
    )?;
    if let Some(root) = state.submit_store_root.as_deref() {
        let snapshot = state.current_live_state.read().await.clone();
        if let Some(snapshot) = snapshot {
            crate::accepted_texture_spool::write_demand(
                root,
                &snapshot.session.run_id,
                state
                    .live_textures
                    .demanded_intervals(&req_ctx.session_id, req_ctx.session_epoch),
            )
            .map_err(|e| ApiError::internal(format!("publish texture demand: {e:#}")))?;
        }
    }
    Ok(Json(deleted))
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/analysis/textures/{monitor_id}/frames/{frame_id}",
    params(
        ("monitor_id" = String, Path, description = "Texture monitor identifier"),
        ("frame_id" = String, Path, description = "Texture frame identifier or `latest`")
    ),
    responses(
        (status = 200, description = "Consistent live texture frame with detections, track samples, and provenance", body = LiveTextureFrameResourceV2),
        (status = 404, description = "Monitor or frame not found"),
        (status = 409, description = "Session owner mismatch or stale scope")
    ),
    tag = "analysis"
)]
pub async fn get_live_texture_frame(
    State(state): State<Arc<AppState>>,
    Path((monitor_id, frame_id)): Path<(String, String)>,
) -> Result<Json<LiveTextureFrameResourceV2>, ApiError> {
    let req_ctx = crate::capture_current_live_request_context(&state).await?;
    let frame = state.live_textures.get_frame(
        &monitor_id,
        &frame_id,
        &req_ctx.session_id,
        req_ctx.session_epoch,
    )?;
    Ok(Json(frame))
}

// ── Batch / Spectroscopy Jobs & Results ──────────────────────────────────────

#[utoipa::path(
    post,
    path = "/v2/analysis/textures/jobs",
    request_body = CreateTextureAnalysisJobRequestV2,
    responses(
        (status = 202, description = "Texture analysis job accepted (or immediately fulfilled from verified SHA-256 cache)", body = TextureAnalysisJobResourceV2),
        (status = 400, description = "Invalid request or path traversal rejected"),
        (status = 403, description = "Path escapes jailed server data roots"),
        (status = 404, description = "Source artifact or session not found"),
        (status = 409, description = "Revision or owner mismatch"),
        (status = 422, description = "Forced GPU analysis device or unsupported input rejected")
    ),
    tag = "analysis"
)]
pub async fn submit_texture_analysis_job(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateTextureAnalysisJobRequestV2>,
) -> Result<Response, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let job = state.texture_jobs.submit_job(&state, request).await?;
    Ok((StatusCode::ACCEPTED, Json(job)).into_response())
}

#[utoipa::path(
    get,
    path = "/v2/analysis/textures/jobs/{job_id}",
    params(("job_id" = String, Path, description = "Texture analysis job identifier")),
    responses(
        (status = 200, description = "Texture analysis job status and diagnostics", body = TextureAnalysisJobResourceV2),
        (status = 404, description = "Job not found")
    ),
    tag = "analysis"
)]
pub async fn get_texture_analysis_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<TextureAnalysisJobResourceV2>, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let job = state.texture_jobs.get_job(&job_id)?;
    Ok(Json(job))
}

#[utoipa::path(
    post,
    path = "/v2/analysis/textures/jobs/{job_id}/cancel",
    params(("job_id" = String, Path, description = "Texture analysis job identifier")),
    responses(
        (status = 200, description = "Texture analysis job cancelled without affecting simulation solver", body = TextureAnalysisJobResourceV2),
        (status = 404, description = "Job not found")
    ),
    tag = "analysis"
)]
pub async fn cancel_texture_analysis_job(
    State(state): State<Arc<AppState>>,
    Path(job_id): Path<String>,
) -> Result<Json<TextureAnalysisJobResourceV2>, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let job = state.texture_jobs.cancel_job(&job_id)?;
    Ok(Json(job))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/textures/results/{result_id}",
    params(
        ("result_id" = String, Path, description = "Texture analysis result identifier"),
        ("If-None-Match" = Option<String>, Header, description = "Conditional ETag")
    ),
    responses(
        (status = 200, description = "Versioned texture analysis result manifest", body = TextureAnalysisResultManifestV2,
            headers(("ETag" = String, description = "Result cache ETag"))),
        (status = 304, description = "Not Modified"),
        (status = 404, description = "Result not found")
    ),
    tag = "analysis"
)]
pub async fn get_texture_analysis_result(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(result_id): Path<String>,
) -> Result<Response, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let stored = state.texture_jobs.get_result(&result_id)?;
    let etag = build_etag(&format!("sha256:{}", stored.manifest.cache_key));
    if etag_matches(&headers, &etag) {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, HeaderValue::from_str(&etag).unwrap())],
        )
            .into_response());
    }
    let mut resp = Json(stored.manifest.clone()).into_response();
    if let Ok(hv) = HeaderValue::from_str(&etag) {
        resp.headers_mut().insert(header::ETAG, hv);
    }
    Ok(resp)
}

#[utoipa::path(
    get,
    path = "/v2/analysis/textures/results/{result_id}/tracks",
    params(
        ("result_id" = String, Path, description = "Texture analysis result identifier"),
        TextureTracksQueryV2
    ),
    responses(
        (status = 200, description = "Paginated and time-windowed texture tracks and samples", body = TextureTracksPageResourceV2),
        (status = 404, description = "Result not found")
    ),
    tag = "analysis"
)]
pub async fn get_texture_analysis_result_tracks(
    State(state): State<Arc<AppState>>,
    Path(result_id): Path<String>,
    Query(query): Query<TextureTracksQueryV2>,
) -> Result<Json<TextureTracksPageResourceV2>, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let stored = state.texture_jobs.get_result(&result_id)?;
    let filtered_tracks: Vec<TextureTrackSummaryV2> = stored
        .tracks
        .iter()
        .filter(|t| {
            query
                .track_id
                .as_deref()
                .is_none_or(|wanted| t.track_id == wanted)
        })
        .cloned()
        .collect();
    let filtered_samples: Vec<TextureTrackSampleSummaryV2> = stored
        .samples
        .iter()
        .filter(|s| {
            query
                .track_id
                .as_deref()
                .is_none_or(|wanted| s.track_id == wanted)
                && query.t_min_s.is_none_or(|lo| s.source_time_s >= lo)
                && query.t_max_s.is_none_or(|hi| s.source_time_s <= hi)
        })
        .cloned()
        .collect();

    let total_samples = filtered_samples.len() as u64;
    let offset = query.offset.unwrap_or(0).min(filtered_samples.len());
    let limit = query.limit.unwrap_or(500).clamp(1, 10_000);
    let end = offset.saturating_add(limit).min(filtered_samples.len());

    Ok(Json(TextureTracksPageResourceV2 {
        result_id,
        total_tracks: filtered_tracks.len() as u64,
        total_samples,
        offset,
        limit,
        tracks: filtered_tracks,
        samples: filtered_samples[offset..end].to_vec(),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/textures/results/{result_id}/events",
    params(
        ("result_id" = String, Path, description = "Texture analysis result identifier"),
        TextureEventsQueryV2
    ),
    responses(
        (status = 200, description = "Paginated and filtered topological texture events", body = TextureEventsPageResourceV2),
        (status = 404, description = "Result not found")
    ),
    tag = "analysis"
)]
pub async fn get_texture_analysis_result_events(
    State(state): State<Arc<AppState>>,
    Path(result_id): Path<String>,
    Query(query): Query<TextureEventsQueryV2>,
) -> Result<Json<TextureEventsPageResourceV2>, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let stored = state.texture_jobs.get_result(&result_id)?;
    let filtered: Vec<TextureEventSummaryV2> = stored
        .events
        .iter()
        .filter(|ev| {
            query.kind.as_deref().is_none_or(|k| ev.kind == k)
                && query.track_id.as_deref().is_none_or(|tid| {
                    ev.before_ids.iter().any(|x| x == tid) || ev.after_ids.iter().any(|x| x == tid)
                })
                && query.t_min_s.is_none_or(|lo| ev.t_end_s >= lo)
                && query.t_max_s.is_none_or(|hi| ev.t_begin_s <= hi)
        })
        .cloned()
        .collect();

    let total_events = filtered.len() as u64;
    let offset = query.offset.unwrap_or(0).min(filtered.len());
    let limit = query.limit.unwrap_or(200).clamp(1, 5_000);
    let end = offset.saturating_add(limit).min(filtered.len());

    Ok(Json(TextureEventsPageResourceV2 {
        result_id,
        total_events,
        offset,
        limit,
        events: filtered[offset..end].to_vec(),
    }))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/textures/results/{result_id}/blocks/{block_id}",
    params(
        ("result_id" = String, Path, description = "Texture analysis result identifier"),
        ("block_id" = String, Path, description = "Binary payload block identifier"),
        ("If-None-Match" = Option<String>, Header, description = "Conditional ETag")
    ),
    responses(
        (status = 200, description = "Self-describing FMTB.v1 binary numerical payload block", content_type = "application/octet-stream",
            headers(
                ("ETag" = String, description = "Block SHA-256 ETag"),
                ("x-fullmag-codec" = String, description = "Binary block codec version"),
                ("x-fullmag-dtype" = String, description = "Element numeric dtype"),
                ("x-fullmag-shape" = String, description = "Comma-separated tensor shape"),
                ("x-fullmag-units" = String, description = "SI units"),
                ("x-fullmag-sha256" = String, description = "Full block SHA-256 digest")
            )
        ),
        (status = 304, description = "Not Modified"),
        (status = 404, description = "Result or block not found")
    ),
    tag = "analysis"
)]
pub async fn get_texture_analysis_result_block(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path((result_id, block_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let stored = state.texture_jobs.get_result(&result_id)?;
    let (desc, bytes) = stored.binary_blocks.get(&block_id).ok_or_else(|| {
        ApiError::not_found_with_code(
            "texture_block_not_found",
            format!("binary block '{block_id}' not found in result '{result_id}'"),
        )
    })?;

    let etag = build_etag(&format!("sha256:{}", desc.sha256));
    if etag_matches(&headers, &etag) {
        return Ok((
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, HeaderValue::from_str(&etag).unwrap())],
        )
            .into_response());
    }

    let shape_csv = desc
        .shape
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",");

    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::ETAG, &etag)
        .header("x-fullmag-codec", FMTB_CODEC_V1)
        .header("x-fullmag-dtype", &desc.dtype)
        .header("x-fullmag-shape", shape_csv)
        .header("x-fullmag-units", &desc.units)
        .header("x-fullmag-sha256", &desc.sha256)
        .body(Body::from(bytes.clone()))
        .map_err(|err| ApiError::internal(err.to_string()))?;
    let _ = &mut resp;
    Ok(resp)
}

// ── OOXML Presentation (.pptx) Report Export & Verified Download ─────────────

#[utoipa::path(
    post,
    path = "/v2/analysis/reports/pptx",
    request_body = TopologicalPptxExportRequestV2,
    responses(
        (status = 200, description = "Atomically generated and verified 16:9 OOXML .pptx report receipt", body = TopologicalPptxExportReceiptV2),
        (status = 400, description = "Invalid filename, path traversal, or PNG header"),
        (status = 403, description = "Output directory escapes allowed writable storage roots"),
        (status = 404, description = "Referenced result_id not found"),
        (status = 409, description = "Target .pptx already exists and overwrite=false"),
        (status = 422, description = "Attachment SHA-256 mismatch or PPTX generation error")
    ),
    tag = "analysis"
)]
pub async fn export_topological_pptx_report(
    State(state): State<Arc<AppState>>,
    Json(request): Json<TopologicalPptxExportRequestV2>,
) -> Result<Json<TopologicalPptxExportReceiptV2>, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let receipt = state
        .texture_jobs
        .export_pptx_report(&state, request)
        .await?;
    Ok(Json(receipt))
}

#[utoipa::path(
    get,
    path = "/v2/analysis/reports/pptx/{report_id}",
    params(("report_id" = String, Path, description = "Verified PPTX report identifier")),
    responses(
        (status = 200, description = "Verified OOXML .pptx presentation binary attachment",
            content_type = "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            headers(
                ("Content-Disposition" = String, description = "Attachment filename"),
                ("ETag" = String, description = "Verified SHA-256 ETag"),
                ("x-fullmag-sha256" = String, description = "Verified SHA-256 hex digest")
            )
        ),
        (status = 404, description = "Report ID or underlying file not found"),
        (status = 409, description = "On-disk PPTX failed post-publication SHA-256 verification")
    ),
    tag = "analysis"
)]
pub async fn download_topological_pptx_report(
    State(state): State<Arc<AppState>>,
    Path(report_id): Path<String>,
) -> Result<Response, ApiError> {
    crate::capture_optional_current_live_request_context(&state).await?;
    let stored = state.texture_jobs.get_report(&report_id)?;
    let bytes = fs::read(&stored.canonical_file_path).map_err(|_| {
        ApiError::not_found_with_code(
            "pptx_file_missing",
            format!(
                "verified PPTX file for report '{}' is no longer present on disk",
                report_id
            ),
        )
    })?;
    let actual_sha = sha256_hex_bytes(&bytes);
    if actual_sha != stored.receipt.sha256 || (bytes.len() as u64) != stored.receipt.size_bytes {
        return Err(ApiError::conflict_with_code(
            "pptx_integrity_mismatch",
            "on-disk PPTX digest differs from verified export receipt",
        ));
    }

    let content_disp = format!(
        "attachment; filename=\"{}\"",
        stored.sanitized_filename.replace('"', "_")
    );
    let etag = build_etag(&format!("sha256:{actual_sha}"));

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        )
        .header(header::CONTENT_DISPOSITION, content_disp)
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::ETAG, etag)
        .header("x-fullmag-sha256", actual_sha)
        .body(Body::from(bytes))
        .map_err(|err| ApiError::internal(err.to_string()))
}
