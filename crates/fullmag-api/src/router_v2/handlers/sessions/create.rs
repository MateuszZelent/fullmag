use axum::{extract::State, http::StatusCode, Json};
use fullmag_authoring::{SceneDocument, SceneMetadata, SceneStudyState};
use serde_json::json;
use std::sync::{atomic::Ordering, Arc};

use crate::{
    clear_current_live_session_non_gpu_resources, current_live_realtime_state_from_snapshot,
    default_current_live_state, publish_current_live_realtime_batch_changed,
    release_or_persist_session_gpu_reservations_scoped_with_adopted, SessionGpuReleaseOutcome,
    schemas::{
        authoring::SceneResource,
        sessions::{
            CreateSessionRequest, CreateSessionResponse, ScratchSceneDocumentResource,
            ScratchSessionRevisionsResource, ScratchSessionStatusResource,
            SessionExecutionResource,
        },
    },
    types::{AppState, CurrentLiveSnapshotRequest, SessionManifest},
    unix_time_millis_now, uuid_v4_hex, ApiError,
};

#[utoipa::path(
    post,
    path = "/v2/sessions",
    request_body = CreateSessionRequest,
    responses((status = 201, body = CreateSessionResponse), (status = 400), (status = 409)),
    tag = "sessions"
)]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(request): Json<CreateSessionRequest>,
) -> Result<(StatusCode, Json<CreateSessionResponse>), ApiError> {
    if request.create_new_slot && request.replace_current {
        return Err(ApiError::with_status_and_code(
            StatusCode::BAD_REQUEST,
            "invalid_session_create_flags",
            "create_new_slot and replace_current cannot both be true",
        ));
    }
    let name = request.name.trim().to_string();
    if name.is_empty() {
        return Err(ApiError::bad_request("session name must not be empty"));
    }
    let execution = validated_execution(&request)?;
    let validated_gpu_ir = if let Some(ref gpu_sel) = request.gpu_selection {
        if execution.device.eq_ignore_ascii_case("cpu") {
            return Err(ApiError::bad_request(
                "gpu_selection cannot be combined with device='cpu'",
            ));
        }
        Some(gpu_sel.to_gpu_resources_ir().map_err(ApiError::bad_request)?)
    } else {
        None
    };

    let mut scene_document = create_empty_scene_document(&request)?;
    if let Some(ref storage) = scene_document.study.output_storage {
        crate::router_v2::handlers::platform::output_storage::validate_output_storage_paths_policy(
            storage.output_dir.as_deref(),
            storage.temp_dir.as_deref(),
            &state.data_root_policy,
            None,
        )?;
    }
    if let Some(ref gpu_ir) = validated_gpu_ir {
        let mut resources = scene_document
            .study
            .compute_resources
            .clone()
            .unwrap_or_default();
        resources.gpu = Some(gpu_ir.clone());
        scene_document.study.compute_resources = Some(resources);
    }
    let session_id = scene_document.scene.id.clone();

    // Acquire `session_registry_transition` BEFORE spawning the detached task
    // so (a) cancellation before the lock spawns nothing, and (b) cancellation
    // after spawning holds `session_registry_transition` until the detached
    // GPU handoff -> publication / rollback sequence finishes, blocking any
    // concurrent `development_restart` / `live_retirement` freeze from racing
    // ahead while the HTTP admission permit is dropped.
    let registry_transition = state.session_registry_transition.clone().lock_owned().await;
    tokio::spawn(async move {
        create_session_detached(
            state,
            registry_transition,
            request,
            name,
            execution,
            validated_gpu_ir,
            scene_document,
            session_id,
        )
        .await
    })
    .await
    .map_err(|err| ApiError::internal(format!("session creation task failed: {err}")))?
}

async fn create_session_detached(
    state: Arc<AppState>,
    _registry_transition: tokio::sync::OwnedMutexGuard<()>,
    request: CreateSessionRequest,
    name: String,
    execution: SessionExecutionResource,
    validated_gpu_ir: Option<fullmag_ir::GpuResourcesIR>,
    mut scene_document: SceneDocument,
    session_id: String,
) -> Result<(StatusCode, Json<CreateSessionResponse>), ApiError> {
    let name = name.as_str();
    let new_ctx = state.new_live_session_context(
        256,
        u64::try_from(unix_time_millis_now()).unwrap_or(u64::MAX),
    );

    let make_current: bool;
    let replaced_old_id: Option<String>;
    let replaced_old_scope: Option<String>;
    let acquired_handoff: Option<fullmag_runner::gpu_reservations::GpuReservationHandoffOutcome>;
    let new_epoch: u64;
    let scene_resource: SceneResource;

    if request.create_new_slot {
        new_epoch = state.allocate_live_session_epoch()?;
        let new_owner_generation = format!("{}:{new_epoch}", state.request_scope_instance_id);
        acquired_handoff = acquire_session_reservation_for_create(
            &state,
            &session_id,
            name,
            validated_gpu_ir.as_ref(),
            &mut scene_document,
            None,
            None,
            Some(new_owner_generation),
        )
        .await?;
        scene_resource = match SceneResource::from_scene_document(scene_document.clone()) {
            Ok(scene) => scene,
            Err(error) => {
                let mut api_err = ApiError::internal(format!(
                    "failed to serialize empty authoring scene: {error}"
                ));
                if let Some(handoff) = acquired_handoff {
                    if let Some(recovery_note) =
                        rollback_acquired_handoff(&state, &session_id, handoff).await
                    {
                        api_err.message = format!("{}; {recovery_note}", api_err.message);
                    }
                }
                return Err(api_err);
            }
        };
        make_current = state.current_session_id().is_none();
        replaced_old_id = None;
        replaced_old_scope = None;
    } else if request.replace_current {
        let explicit_target_id = request
            .replace_session_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);

        let target: Option<(String, Arc<crate::types::LiveSessionContext>)> =
            if let Some(ref target_id) = explicit_target_id {
                if let Some(ctx) = state.get_live_session(target_id) {
                    Some((target_id.clone(), ctx))
                } else {
                    let matches_bound = state
                        .bound_session
                        .current_live_state
                        .read()
                        .await
                        .as_ref()
                        .is_some_and(|existing| existing.session.session_id == *target_id);
                    if matches_bound {
                        Some((target_id.clone(), state.bound_session.clone()))
                    } else {
                        None
                    }
                }
            } else if let Some(cur_id) = state.current_session_id() {
                state.get_live_session(&cur_id).map(|ctx| (cur_id, ctx))
            } else {
                let bound_id = state
                    .bound_session
                    .current_live_state
                    .read()
                    .await
                    .as_ref()
                    .map(|existing| existing.session.session_id.clone());
                bound_id.map(|id| (id, state.bound_session.clone()))
            };

        if let Some((old_id, old_ctx)) = target {
            let _old_transition = old_ctx.current_live_session_transition.lock().await;
            let old_epoch = old_ctx.current_live_session_epoch.load(Ordering::Acquire);
            if let Some(expected_epoch) = request.replace_session_epoch {
                if old_epoch != expected_epoch {
                    return Err(ApiError::conflict_with_code(
                        "request_context_stale",
                        format!(
                            "replace_session_epoch {expected_epoch} does not match target session '{old_id}' epoch {old_epoch}"
                        ),
                    ));
                }
            }
            let old_scope_epoch = format!("{}:{old_epoch}", state.request_scope_instance_id);
            if let Some(raw_scope) = request.replace_session_scope.as_deref() {
                let (expected_session_id, expected_scope_epoch) =
                    parse_replace_session_scope(raw_scope).map_err(|reason| {
                        ApiError::conflict_with_code(
                            "request_context_stale",
                            format!("replace_session_scope is invalid or stale: {reason}"),
                        )
                    })?;
                if let Some(expected_id) = expected_session_id.as_deref() {
                    if expected_id != old_id {
                        return Err(ApiError::conflict_with_code(
                            "request_context_stale",
                            format!(
                                "replace_session_scope session '{expected_id}' does not match target session '{old_id}'"
                            ),
                        ));
                    }
                }
                if expected_scope_epoch != old_scope_epoch {
                    return Err(ApiError::conflict_with_code(
                        "request_context_stale",
                        format!(
                            "replace_session_scope '{expected_scope_epoch}' does not match target session '{old_id}' scope '{old_scope_epoch}'"
                        ),
                    ));
                }
            }
            let old_snapshot_scope = {
                let guard = old_ctx.current_live_state.read().await;
                match guard.as_ref() {
                    Some(snap) => crate::router_v2::session_scope_for_live_snapshot(
                        &state.request_scope_instance_id,
                        old_epoch,
                        snap,
                    ),
                    None => format!(
                        "session={}&request_scope_epoch={}",
                        crate::router_v2::middleware::session_scope::encode_uri_component(&old_id),
                        crate::router_v2::middleware::session_scope::encode_uri_component(
                            &old_scope_epoch
                        ),
                    ),
                }
            };
            let old_adopted_target = old_ctx.active_gpu_reservation_target.read().await.clone();
            // Allocate both epochs BEFORE performing the atomic GPU reservation
            // handoff so no fallible step remains between handoff and commit.
            let retired_epoch = state.allocate_live_session_epoch()?;
            new_epoch = state.allocate_live_session_epoch()?;
            let new_owner_generation = format!("{}:{new_epoch}", state.request_scope_instance_id);
            // Atomically hand off any prior GPU reservation held by `old_id`
            // matching ONLY `old_scope_epoch` (plus any exact adopted legacy lease
            // recorded in `old_adopted_target`) if the replacement reservation
            // succeeds; on failure, `old_id`'s exact GPU reservation record and
            // session state remain untouched, and a newer generation of `old_id`
            // on a shared ledger is NEVER touched.
            acquired_handoff = acquire_session_reservation_for_create(
                &state,
                &session_id,
                name,
                validated_gpu_ir.as_ref(),
                &mut scene_document,
                Some((&old_id, &old_scope_epoch)),
                old_adopted_target.clone(),
                Some(new_owner_generation),
            )
            .await?;

            #[cfg(test)]
            if acquired_handoff.is_some() {
                let maybe_hook = state.after_create_gpu_handoff_hook.lock().await.take();
                if let Some(hook) = maybe_hook {
                    hook.entered.notify_one();
                    hook.resume.notified().await;
                }
            }

            // Complete ALL fallible post-handoff steps BEFORE detaching/clearing `old_ctx`.
            // If ANY step fails after a GPU-to-GPU handoff, atomically roll back the
            // handoff (`rollback_owner_handoff_target`) so `old_id` stays alive with its
            // EXACT prior GPU reservation(s) and `session_id` holds zero leases.
            let post_handoff_result: Result<SceneResource, ApiError> = (|| {
                #[cfg(test)]
                if state
                    .fail_next_replace_after_handoff_for_test
                    .swap(false, Ordering::AcqRel)
                {
                    return Err(ApiError::internal(
                        "injected post-handoff replacement failure",
                    ));
                }
                SceneResource::from_scene_document(scene_document.clone()).map_err(|error| {
                    ApiError::internal(format!(
                        "failed to serialize empty authoring scene: {error}"
                    ))
                })
            })();
            scene_resource = match post_handoff_result {
                Ok(scene) => scene,
                Err(mut error) => {
                    if let Some(handoff) = acquired_handoff {
                        if let Some(recovery_note) =
                            rollback_acquired_handoff(&state, &session_id, handoff).await
                        {
                            error.message = format!("{}; {recovery_note}", error.message);
                        }
                    }
                    return Err(error);
                }
            };

            let was_current = state.current_session_id().as_deref() == Some(old_id.as_str())
                || state.current_session_id().is_none();
            let old_state = state.with_live_session(old_ctx.clone());
            // When `acquired_handoff` is `Some`, `reserve_with_scoped_owner_handoff_detailed`
            // ALREADY atomically removed ALL of `old_id`'s scoped reservations in one locked
            // transaction — skip the redundant second `release_by_owner` call!
            // Only release `old_id`'s leases here when replacing with a CPU/OnCompute
            // session (`acquired_handoff.is_none()`), strictly scoped to `old_scope_epoch`.
            if acquired_handoff.is_none() {
                match release_or_persist_session_gpu_reservations_scoped_with_adopted(
                    &old_state,
                    &old_id,
                    Some(&old_scope_epoch),
                    old_adopted_target.as_ref(),
                )
                .await
                {
                    SessionGpuReleaseOutcome::Released => {}
                    SessionGpuReleaseOutcome::DurablyQueued { error } => {
                        tracing::warn!(
                            session_id = %old_id,
                            error = %error.message,
                            "GPU reservation release during session replacement failed; exact reservation IDs durably queued"
                        );
                    }
                    SessionGpuReleaseOutcome::FailedNotDurable { error, .. } => {
                        return Err(error);
                    }
                }
            }
            clear_current_live_session_non_gpu_resources(&old_state).await;
            *old_ctx.current_live_state.write().await = None;
            old_ctx
                .current_live_session_epoch
                .store(retired_epoch, Ordering::Release);
            old_ctx.cancel_all_active_geometry_mesh_builds();
            old_ctx.closed_tx.send_replace(true);
            state.cancel_session_projector(&old_id);
            state.evict_session_router(&old_id);
            replaced_old_id = Some(old_id);
            replaced_old_scope = Some(old_snapshot_scope);
            make_current = was_current;
        } else if let Some(ref missing_id) = explicit_target_id {
            if request.replace_session_epoch.is_some() || request.replace_session_scope.is_some() {
                return Err(ApiError::conflict_with_code(
                    "request_context_stale",
                    format!("target session '{missing_id}' is no longer active"),
                ));
            }
            return Err(ApiError::not_found_with_code(
                "session_not_found",
                format!("live session '{missing_id}' was not found"),
            ));
        } else {
            if request.replace_session_epoch.is_some() || request.replace_session_scope.is_some() {
                return Err(ApiError::conflict_with_code(
                    "request_context_stale",
                    "no active target session matches replace_session_epoch/replace_session_scope",
                ));
            }
            new_epoch = state.allocate_live_session_epoch()?;
            let new_owner_generation = format!("{}:{new_epoch}", state.request_scope_instance_id);
            acquired_handoff = acquire_session_reservation_for_create(
                &state,
                &session_id,
                name,
                validated_gpu_ir.as_ref(),
                &mut scene_document,
                None,
                None,
                Some(new_owner_generation),
            )
            .await?;
            scene_resource = match SceneResource::from_scene_document(scene_document.clone()) {
                Ok(scene) => scene,
                Err(error) => {
                    let mut api_err = ApiError::internal(format!(
                        "failed to serialize empty authoring scene: {error}"
                    ));
                    if let Some(handoff) = acquired_handoff {
                        if let Some(recovery_note) =
                            rollback_acquired_handoff(&state, &session_id, handoff).await
                        {
                            api_err.message = format!("{}; {recovery_note}", api_err.message);
                        }
                    }
                    return Err(api_err);
                }
            };
            replaced_old_id = None;
            replaced_old_scope = None;
            make_current = state.current_session_id().is_none();
        }
    } else {
        let has_active_current = if let Some(cur_id) = state.current_session_id() {
            if let Some(ctx) = state.get_live_session(&cur_id) {
                ctx.current_live_state.read().await.is_some()
            } else {
                false
            }
        } else {
            state.bound_session.current_live_state.read().await.is_some()
        };
        if has_active_current {
            return Err(ApiError::conflict_with_code(
                "session_already_active",
                "an active local session already exists; set replace_current to replace it or create_new_slot to open a concurrent session",
            ));
        }
        new_epoch = state.allocate_live_session_epoch()?;
        let new_owner_generation = format!("{}:{new_epoch}", state.request_scope_instance_id);
        acquired_handoff = acquire_session_reservation_for_create(
            &state,
            &session_id,
            name,
            validated_gpu_ir.as_ref(),
            &mut scene_document,
            None,
            None,
            Some(new_owner_generation),
        )
        .await?;
        scene_resource = match SceneResource::from_scene_document(scene_document.clone()) {
            Ok(scene) => scene,
            Err(error) => {
                let mut api_err = ApiError::internal(format!(
                    "failed to serialize empty authoring scene: {error}"
                ));
                if let Some(handoff) = acquired_handoff {
                    if let Some(recovery_note) =
                        rollback_acquired_handoff(&state, &session_id, handoff).await
                    {
                        api_err.message = format!("{}; {recovery_note}", api_err.message);
                    }
                }
                return Err(api_err);
            }
        };
        replaced_old_id = None;
        replaced_old_scope = None;
        make_current = true;
    }

    let acquired_reservation = acquired_handoff.map(|handoff| handoff.record);
    *new_ctx.active_gpu_reservation_target.write().await = acquired_reservation
        .as_ref()
        .map(fullmag_runner::gpu_reservations::PendingReservationTarget::from_record);
    let mut snapshot = scratch_snapshot(&session_id, name, &execution, scene_document);
    crate::session_files::ensure_snapshot_has_session_dir(&state.data_root_policy, &mut snapshot)?;

    {
        let mut current = new_ctx.current_live_state.write().await;
        new_ctx
            .current_live_session_epoch
            .store(new_epoch, Ordering::Release);
        *current = Some(snapshot.clone());
    }

    state.register_or_rekey_live_session(
        replaced_old_id.as_deref(),
        session_id.clone(),
        new_ctx.clone(),
        make_current,
    );
    state.ensure_session_projector(session_id.clone(), new_ctx.clone());

    let session_state = state.with_live_session(new_ctx);
    let display_revision = session_state.current_display_selection.read().await.revision;
    let realtime_state = current_live_realtime_state_from_snapshot(
        session_state.as_ref(),
        &snapshot,
        display_revision,
    )
    .await;
    publish_current_live_realtime_batch_changed(
        session_state.as_ref(),
        &realtime_state,
        false,
        0,
    )
    .await?;

    let scene = scene_resource;
    Ok((
        StatusCode::CREATED,
        Json(CreateSessionResponse {
            session_id,
            status: ScratchSessionStatusResource {
                requested_execution: execution.clone(),
                effective_execution: execution,
                fallback: None,
                portable_fem_relax_handoff_ready: Some(
                    crate::accepted_relax_equilibrium::portable_handoff_ready(),
                ),
            },
            scene_document: ScratchSceneDocumentResource {
                schema_version: "0.3".to_string(),
                version: scene.version,
                revision: scene.revision,
                scene: scene.scene,
                objects: scene.objects,
            },
            revisions: ScratchSessionRevisionsResource {
                state_version: snapshot.state_version,
                scene_revision: snapshot
                    .scene_document
                    .as_ref()
                    .map(|scene| scene.revision)
                    .unwrap_or_default(),
            },
            gpu_reservation: acquired_reservation
                .as_ref()
                .map(crate::schemas::gpu::GpuReservationResource::from),
            replaced_session_scope: replaced_old_scope,
        }),
    ))
}

#[utoipa::path(
    delete,
    path = "/v2/sessions/{session_id}",
    params(
        ("session_id" = String, Path, description = "Live session identifier"),
        crate::schemas::session_files::DeleteSessionQuery,
    ),
    responses(
        (status = 204, description = "Live session closed"),
        (status = 404, description = "Live session not found"),
        (status = 409, description = "Stale session scope"),
    ),
    tag = "sessions"
)]
pub async fn delete_session(
    State(state): State<Arc<AppState>>,
    axum::extract::Path(session_id): axum::extract::Path<String>,
    axum::extract::Query(query): axum::extract::Query<
        crate::schemas::session_files::DeleteSessionQuery,
    >,
) -> Result<StatusCode, ApiError> {
    let purge_files = query.purge_files.unwrap_or(false);
    // Acquire `session_registry_transition` BEFORE spawning so cancellation
    // before lock acquisition spawns nothing, and cancellation after spawning
    // keeps both registry and session locks held until GPU release + session
    // teardown finish atomically (blocking freeze/retirement or concurrent ops).
    let registry_transition = state.session_registry_transition.clone().lock_owned().await;
    let target_ctx = if let Some(ctx) = state.get_live_session(&session_id) {
        Some(ctx)
    } else {
        let matches_bound = state
            .bound_session
            .current_live_state
            .read()
            .await
            .as_ref()
            .is_some_and(|snapshot| snapshot.session.session_id == session_id);
        if matches_bound {
            Some(state.bound_session.clone())
        } else {
            None
        }
    };

    let Some(ctx) = target_ctx else {
        // Idempotent retry after a prior DELETE closed the session context but
        // encountered a transient GPU reservation release failure.
        let registry = crate::router_v2::handlers::platform::gpus::session_gpu_registry(&state);
        let owner_id = session_id.clone();
        let reconciled = tokio::task::spawn_blocking(move || {
            // Cancellation cannot let a replacement session race this retry.
            let _registry_transition = registry_transition;
            let pending = registry.try_pending_owner_release(
                fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
                &owner_id,
            )?;
            if pending.is_some() {
                registry.reconcile_pending_releases()?;
            }
            Ok::<_, fullmag_runner::gpu_reservations::GpuReservationError>(pending.is_some())
        })
        .await
        .map_err(|err| {
            ApiError::internal(format!("GPU reservation reconciliation task failed: {err}"))
        })?
        .map_err(|err| ApiError::internal(err.to_string()))?;
        if reconciled {
            return Ok(StatusCode::NO_CONTENT);
        }
        return Err(ApiError::not_found_with_code(
            "session_not_found",
            format!("live session '{session_id}' was not found"),
        ));
    };

    let session_transition = ctx.current_live_session_transition.clone().lock_owned().await;
    let (request_scope_epoch, recorded_session_dir) = {
        let live_guard = ctx.current_live_state.read().await;
        let Some(snapshot) = live_guard
            .as_ref()
            .filter(|snapshot| snapshot.session.session_id == session_id)
        else {
            drop(live_guard);
            state.remove_live_session(&session_id);
            return Err(ApiError::not_found_with_code(
                "session_not_found",
                format!("live session '{session_id}' was not found"),
            ));
        };
        let actual_epoch = ctx.current_live_session_epoch.load(Ordering::Acquire);
        let scope_epoch = format!("{}:{actual_epoch}", state.request_scope_instance_id);
        crate::ensure_current_live_request_scope(snapshot, &scope_epoch)?;
        let recorded_dir = (!snapshot.session.session_dir.trim().is_empty())
            .then(|| snapshot.session.session_dir.clone());
        (scope_epoch, recorded_dir)
    };

    let adopted_target = ctx.active_gpu_reservation_target.read().await.clone();
    tokio::spawn(async move {
        delete_session_detached(
            state,
            ctx,
            session_id,
            request_scope_epoch,
            adopted_target,
            purge_files,
            recorded_session_dir,
            registry_transition,
            session_transition,
        )
        .await
    })
    .await
    .map_err(|err| ApiError::internal(format!("session deletion task failed: {err}")))?
}

async fn delete_session_detached(
    state: Arc<AppState>,
    ctx: Arc<crate::types::LiveSessionContext>,
    session_id: String,
    request_scope_epoch: String,
    adopted_target: Option<fullmag_runner::gpu_reservations::PendingReservationTarget>,
    purge_files: bool,
    recorded_session_dir: Option<String>,
    _registry_transition: tokio::sync::OwnedMutexGuard<()>,
    _session_transition: tokio::sync::OwnedMutexGuard<()>,
) -> Result<StatusCode, ApiError> {
    let target_state = state.with_live_session(ctx.clone());
    // Require either successful release (or 0 leases) OR durable persistence of
    // exact target leases matching ONLY `request_scope_epoch` (plus any exact
    // adopted legacy lease recorded on `ctx`) BEFORE removing the session from
    // `live_sessions` or clearing `current_live_state`.
    let gpu_outcome = release_or_persist_session_gpu_reservations_scoped_with_adopted(
        &target_state,
        &session_id,
        Some(&request_scope_epoch),
        adopted_target.as_ref(),
    )
    .await;
    if let SessionGpuReleaseOutcome::FailedNotDurable { error, .. } = gpu_outcome {
        return Err(error);
    }

    #[cfg(test)]
    {
        let maybe_hook = state.after_delete_gpu_release_hook.lock().await.take();
        if let Some(hook) = maybe_hook {
            hook.entered.notify_one();
            hook.resume.notified().await;
        }
    }

    let retired_epoch = state.allocate_live_session_epoch()?;
    clear_current_live_session_non_gpu_resources(&target_state).await;
    *ctx.current_live_state.write().await = None;
    ctx.current_live_session_epoch
        .store(retired_epoch, Ordering::Release);
    ctx.cancel_all_active_geometry_mesh_builds();
    ctx.closed_tx.send_replace(true);
    state.remove_live_session(&session_id);
    if purge_files {
        let policy = state.data_root_policy.clone();
        let sid = session_id.clone();
        let recorded = recorded_session_dir;
        if let Err(error) = tokio::task::spawn_blocking(move || {
            crate::session_files::purge_session_dir_safely(&policy, &sid, recorded.as_deref())
        })
        .await
        .map_err(|e| ApiError::internal(format!("session purge task failed: {e}")))
        .and_then(|res| res)
        {
            tracing::warn!(session_id = %session_id, "failed to purge session_dir: {error}");
        }
    }
    // Propagate any GPU reservation release failure even when the durable
    // pending marker was persisted so the caller knows reconciliation is
    // pending (retrying DELETE or running GPU inventory/reserve finishes it).
    if let SessionGpuReleaseOutcome::DurablyQueued { error } = gpu_outcome {
        return Err(error);
    }
    Ok(StatusCode::NO_CONTENT)
}

fn validated_request_scope_epoch_token(raw: &str) -> Result<String, &'static str> {
    if raw.is_empty()
        || raw.len() > 512
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err("malformed request_scope_epoch");
    }
    let Some((instance, epoch_str)) = raw.rsplit_once(':') else {
        return Err("request_scope_epoch must contain '<api_instance_id>:<session_epoch>'");
    };
    if instance.is_empty() {
        return Err("request_scope_epoch is missing api_instance_id");
    }
    match epoch_str.parse::<u64>() {
        Ok(epoch) if epoch > 0 => Ok(raw.to_string()),
        _ => Err("request_scope_epoch must end with a positive numeric epoch"),
    }
}

/// Parse `CreateSessionRequest.replace_session_scope`, accepting:
/// 1. Full canonical Control Room scope (`session=<enc>&epoch=<enc>&request_scope_epoch=<enc>`)
/// 2. Two-component query scope (`session=<enc>&request_scope_epoch=<enc>`)
/// 3. Direct `<api_instance_id>:<session_epoch>` token
fn parse_replace_session_scope(raw: &str) -> Result<(Option<String>, String), &'static str> {
    if raw.is_empty()
        || raw.len() > 2048
        || raw
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err("empty or malformed scope");
    }
    if raw.contains('=') || raw.contains('&') {
        if let Ok(full) =
            crate::router_v2::middleware::session_scope::parse_expected_session_scope(raw)
        {
            let scope_epoch = validated_request_scope_epoch_token(&full.request_scope_epoch)?;
            return Ok((Some(full.session_id), scope_epoch));
        }
        let mut parts = raw.split('&');
        let session_part = parts.next().ok_or("missing session component")?;
        let scope_epoch_part = parts
            .next()
            .ok_or("missing request_scope_epoch component")?;
        if parts.next().is_some() {
            return Err("unexpected session scope component");
        }
        let session_enc = session_part
            .strip_prefix("session=")
            .ok_or("session component must start with session=")?;
        let scope_epoch_enc = scope_epoch_part
            .strip_prefix("request_scope_epoch=")
            .ok_or("second component must start with request_scope_epoch=")?;
        let session_id =
            crate::router_v2::middleware::session_scope::decode_canonical_component(session_enc)
                .ok_or("invalid session component")?;
        let scope_epoch_raw =
            crate::router_v2::middleware::session_scope::decode_canonical_component(scope_epoch_enc)
                .ok_or("invalid request_scope_epoch component")?;
        let scope_epoch = validated_request_scope_epoch_token(&scope_epoch_raw)?;
        return Ok((Some(session_id), scope_epoch));
    }
    let scope_epoch = validated_request_scope_epoch_token(raw)?;
    Ok((None, scope_epoch))
}

fn validated_execution(
    request: &CreateSessionRequest,
) -> Result<SessionExecutionResource, ApiError> {
    if fullmag_runner::scratch_authoring_capabilities(
        &request.backend,
        &request.device,
        &request.precision,
    )
    .is_none()
    {
        return Err(ApiError::bad_request(
            "supported scratch execution is fdm|fem cpu|auto|gpu double or fdm auto|gpu single",
        ));
    }
    Ok(SessionExecutionResource {
        backend: request.backend.clone(),
        device: request.device.clone(),
        precision: request.precision.clone(),
    })
}

/// Roll back an acquired GPU handoff and, on storage/task failure, durably record
/// a `PendingHandoffRollback` covering BOTH ends (`remove_target` + `restore_records`).
/// Returns `Some(recovery_status_note)` whenever rollback hit a conflict or required
/// deferred recovery so callers surface the exact recovery status explicitly.
async fn rollback_acquired_handoff(
    state: &AppState,
    session_id: &str,
    handoff: fullmag_runner::gpu_reservations::GpuReservationHandoffOutcome,
) -> Option<String> {
    let target =
        fullmag_runner::gpu_reservations::PendingReservationTarget::from_record(&handoff.record);
    let rollback_reg = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let rollback_target = target.clone();
    let rollback_owner = session_id.to_string();
    let replaced_records = handoff.replaced_records;
    let replaced_for_recovery = replaced_records.clone();
    let outcome = tokio::task::spawn_blocking(move || {
        rollback_reg.rollback_owner_handoff_target(
            &rollback_target,
            fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
            &rollback_owner,
            replaced_records,
        )
    })
    .await;
    match outcome {
        Ok(Ok(())) => None,
        Ok(Err(fullmag_runner::gpu_reservations::GpuReservationError::Conflict {
            gpu_uuid,
            held_by,
        })) => {
            // `rollback_owner_handoff_target` already committed removal of `handoff.record`;
            // only restoration of a prior GPU conflicted with another live owner/generation.
            let detail = format!(
                "aborted replacement lease '{}' was removed, but prior GPU {} is now held by {} '{}' (generation {:?})",
                target.reservation_id,
                gpu_uuid,
                held_by.owner_kind.as_str(),
                held_by.owner_id,
                held_by.owner_generation,
            );
            tracing::warn!(
                session_id = %session_id,
                gpu_uuid = %gpu_uuid,
                held_by_owner = %held_by.owner_id,
                held_by_generation = ?held_by.owner_generation,
                "{detail}"
            );
            Some(format!("gpu_handoff_rollback_partial_conflict: {detail}"))
        }
        Ok(Err(err)) => {
            let reason = format!("rollback_owner_handoff failed: {err}");
            tracing::error!(
                session_id = %session_id,
                reservation_id = %target.reservation_id,
                restore_count = replaced_for_recovery.len(),
                error = %err,
                "failed to roll back GPU handoff; persisting durable PendingHandoffRollback recovery state"
            );
            Some(
                persist_handoff_rollback_recovery(
                    state,
                    session_id,
                    target,
                    replaced_for_recovery,
                    reason,
                )
                .await,
            )
        }
        Err(join_err) => {
            let reason = format!("rollback_owner_handoff task join failed: {join_err}");
            tracing::error!(
                session_id = %session_id,
                reservation_id = %target.reservation_id,
                restore_count = replaced_for_recovery.len(),
                error = %join_err,
                "GPU handoff rollback task failed; persisting durable PendingHandoffRollback recovery state"
            );
            Some(
                persist_handoff_rollback_recovery(
                    state,
                    session_id,
                    target,
                    replaced_for_recovery,
                    reason,
                )
                .await,
            )
        }
    }
}

async fn persist_handoff_rollback_recovery(
    state: &AppState,
    session_id: &str,
    remove_target: fullmag_runner::gpu_reservations::PendingReservationTarget,
    restore_records: Vec<fullmag_runner::gpu_reservations::GpuReservationRecord>,
    reason: String,
) -> String {
    let reg = crate::router_v2::handlers::platform::gpus::session_gpu_registry(state);
    let entry = fullmag_runner::gpu_reservations::PendingHandoffRollback {
        recovery_id: uuid_v4_hex(),
        owner_kind: fullmag_runner::gpu_reservations::GpuReservationOwnerKind::Session,
        new_owner_id: session_id.to_string(),
        remove_target: remove_target.clone(),
        restore_records,
        conflict_detail: Some(reason.clone()),
        recorded_at_unix_ms: fullmag_runner::gpu_reservations::now_unix_ms(),
    };
    let persist_outcome =
        tokio::task::spawn_blocking(move || reg.record_handoff_rollback_recovery(entry)).await;
    match persist_outcome {
        Ok(Ok(_)) => format!(
            "gpu_handoff_rollback_recovery_queued: {reason} (durable recovery recorded for '{}')",
            remove_target.reservation_id
        ),
        Ok(Err(persist_err)) => {
            tracing::error!(
                session_id = %session_id,
                reservation_id = %remove_target.reservation_id,
                error = %persist_err,
                "failed to durably persist PendingHandoffRollback recovery state; retained in-process fallback only"
            );
            format!(
                "gpu_handoff_rollback_recovery_not_durable: {reason}; additionally failed to persist durable handoff rollback recovery: {persist_err}"
            )
        }
        Err(join_err) => {
            tracing::error!(
                session_id = %session_id,
                reservation_id = %remove_target.reservation_id,
                error = %join_err,
                "PendingHandoffRollback persistence task failed"
            );
            format!(
                "gpu_handoff_rollback_recovery_not_durable: {reason}; recovery persistence task failed: {join_err}"
            )
        }
    }
}

async fn acquire_session_reservation_for_create(
    state: &Arc<AppState>,
    session_id: &str,
    name: &str,
    validated_gpu_ir: Option<&fullmag_ir::GpuResourcesIR>,
    scene_document: &mut SceneDocument,
    replacing_owner: Option<(&str, &str)>,
    replacing_adopted_target: Option<fullmag_runner::gpu_reservations::PendingReservationTarget>,
    owner_generation: Option<String>,
) -> Result<Option<fullmag_runner::gpu_reservations::GpuReservationHandoffOutcome>, ApiError> {
    let Some(gpu_ir) = validated_gpu_ir.filter(|gpu| {
        gpu.allocation_mode == fullmag_ir::GpuAllocationModeIR::SessionReserved
    }) else {
        return Ok(None);
    };

    let reserve_req = crate::schemas::gpu::SessionGpuReservationRequest {
        selector: Some(gpu_ir.selector.into()),
        device_uuids: gpu_ir.device_uuids.clone(),
        selection_policy: Some(gpu_ir.selection_policy.into()),
        min_vram_bytes: gpu_ir.vram_per_device_bytes,
        ttl_ms: None,
        label: Some(format!("Session '{name}'")),
    };
    let (outcome, _reason) =
        crate::router_v2::handlers::sessions::gpu_reservation::acquire_session_gpu_reservation_with_handoff(
            state,
            session_id,
            name,
            &reserve_req,
            replacing_owner,
            replacing_adopted_target,
            owner_generation,
        )
        .await?;

    // Record the exact reserved GPU UUID in the scene's compute_resources
    // if caller chose any_compatible + session_reserved.
    if let Some(resources) = scene_document.study.compute_resources.as_mut() {
        if let Some(gpu) = resources.gpu.as_mut() {
            if gpu.selector == fullmag_ir::GpuSelectorIR::AnyCompatible
                && gpu.device_uuids.is_empty()
            {
                gpu.selector = fullmag_ir::GpuSelectorIR::Required;
                gpu.device_uuids = vec![outcome.record.gpu_uuid.clone()];
            }
        }
    }
    Ok(Some(outcome))
}

pub(crate) fn create_empty_scene_document(
    request: &CreateSessionRequest,
) -> Result<SceneDocument, ApiError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(ApiError::bad_request("session name must not be empty"));
    }
    let output_storage = request
        .output_storage
        .as_ref()
        .map(|settings| settings.validated_ir().map_err(ApiError::bad_request))
        .transpose()?;
    Ok(SceneDocument {
        version: "scene.v2".to_string(),
        revision: 0,
        scene: SceneMetadata {
            id: format!("session-{}", uuid_v4_hex()),
            name: name.to_string(),
            source_of_truth: "ui".to_string(),
            authoring_schema: "0.3".to_string(),
        },
        universe: None,
        objects: Vec::new(),
        couplings: Vec::new(),
        materials: Vec::new(),
        magnetization_assets: Vec::new(),
        field_drives: Default::default(),
        monitors: Default::default(),
        selections: Vec::new(),
        magnetization_constraints: Vec::new(),
        current_modules: Default::default(),
        current_transports: Vec::new(),
        spin_transports: Vec::new(),
        spin_torques: Vec::new(),
        oersted_fields: Vec::new(),
        antenna_port_modes: Vec::new(),
        antenna_field_solve_stages: Vec::new(),
        antenna_target_projections: Vec::new(),
        solved_antenna_drives: Vec::new(),
        antenna_spectrum_requests: Vec::new(),
        elasticity_modules: Vec::new(),
        magnetoelastic_modules: Vec::new(),
        piezoelectric_modules: Vec::new(),
        electric_bcs: Vec::new(),
        acoustic_drives: Vec::new(),
        mechanical_bcs: Vec::new(),
        mechanical_interfaces: Vec::new(),
        mechanical_loads: Vec::new(),
        tunnel_barriers: Vec::new(),
        exchange_bias_interfaces: Vec::new(),
        interfacial_anisotropies: Vec::new(),
        external_circuits: Vec::new(),
        study: SceneStudyState {
            shared_domain_mesh_source: None,
            requested_backend: request.backend.clone(),
            requested_device: request.device.clone(),
            requested_precision: request.precision.clone(),
            requested_mode: "strict".to_string(),
            output_storage,
            ..Default::default()
        },
        outputs: Default::default(),
        editor: Default::default(),
        analysis: Default::default(),
    })
}

fn scratch_snapshot(
    session_id: &str,
    name: &str,
    execution: &SessionExecutionResource,
    scene_document: SceneDocument,
) -> crate::types::SessionStateResponse {
    let now = unix_time_millis_now();
    let manifest = SessionManifest {
        session_id: session_id.to_string(),
        run_id: format!("run-{session_id}"),
        status: "awaiting_command".to_string(),
        interactive_session_requested: true,
        script_path: String::new(),
        problem_name: name.to_string(),
        requested_backend: execution.backend.clone(),
        explicit_selection: true,
        authored_requested_device: execution.device.clone(),
        requested_device: execution.device.clone(),
        requested_precision: execution.precision.clone(),
        requested_mode: "strict".to_string(),
        requested_cpu_threads: None,
        execution_mode: "strict".to_string(),
        precision: execution.precision.clone(),
        resolved_backend: Some(execution.backend.clone()),
        resolved_device: if execution.device.eq_ignore_ascii_case("auto") {
            None
        } else {
            Some(execution.device.clone())
        },
        resolved_precision: Some(execution.precision.clone()),
        resolved_mode: Some("strict".to_string()),
        // Scratch authoring publishes a lane capability preview; no executable
        // runtime has been resolved or launched yet. Keep runtime provenance
        // empty until the first real resolution instead of inventing a family.
        resolved_runtime_family: None,
        resolved_engine_id: None,
        resolved_worker: None,
        resolved_cpu_threads: None,
        resolved_fallback: None,
        fem_crossover_decision: None,
        session_dir: String::new(),
        artifact_dir: String::new(),
        started_at_unix_ms: now,
        finished_at_unix_ms: 0,
        plan_summary: json!({
            "requested_execution": execution,
            "effective_execution": execution,
            "fallback": null,
        }),
    };
    let mut snapshot = default_current_live_state(&CurrentLiveSnapshotRequest {
        frozen_spins_runtime_status: None,
        session_id: session_id.to_string(),
        session: Some(manifest),
        session_status: None,
        metadata: None,
        mesh_workspace: None,
        stage_execution: None,
        simulation_preparation: None,
        run: None,
        live_state: None,
        coupled_checkpoint: None,
        latest_scalar_row: None,
        latest_fields: None,
        replace_latest_fields: false,
        field_generation: None,
        preview_fields: None,
        clear_preview_cache: true,
        engine_log: None,
        solver_profile: None,
        fem_mesh: None,
    });
    snapshot.capabilities = fullmag_runner::scratch_authoring_capabilities(
        &execution.backend,
        &execution.device,
        &execution.precision,
    );
    snapshot.metadata = Some(json!({
        "requested_execution": execution,
        "effective_execution": execution,
        "fallback": null,
    }).into());
    snapshot.scene_document = Some(scene_document);
    snapshot
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn busy_gpu_handoff_rollback_is_bounded_and_restores_exact_lease() {
        use fullmag_runner::gpu_reservations::{
            GpuReservationOwnerKind, GpuReservationRegistry, GpuReservationRequest,
            PendingReservationTarget,
        };
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let mut state = crate::router_v2::tests::test_app_state_with_live_session().await;
        Arc::get_mut(&mut state).unwrap().gpu_reservations = GpuReservationRegistry::open(&path);
        let registry = &state.gpu_reservations;
        let request = GpuReservationRequest {
            gpu_uuid: "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f".into(),
            gpu_name: "test GPU".into(),
            gpu_ordinal_hint: Some(0),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "test-session".into(),
            owner_label: "test".into(),
            api_instance_id: None,
            owner_generation: None,
            ttl_ms: None,
            replace_owner_reservations: true,
        };
        let prior = registry.reserve(request.clone()).unwrap();
        let acquired = registry.reserve_with_scoped_owner_handoff_detailed(
            GpuReservationRequest {
                api_instance_id: Some("api".into()),
                owner_generation: Some("api:2".into()),
                ..request
            },
            None,
            Some(&PendingReservationTarget::from_record(&prior)),
        ).unwrap();
        assert_eq!(acquired.replaced_records, [prior.clone()]);
        let before = std::fs::read(&path).unwrap();
        let lock = std::fs::File::create(dir.path().join("gpu.json.lock")).unwrap();
        lock.try_lock().unwrap();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let signalled = wait.recv_timeout(Duration::from_secs(5)).is_ok();
            drop(lock);
            signalled
        });
        let result = tokio::time::timeout(
            Duration::from_secs(2), rollback_acquired_handoff(&state, "test-session", acquired),
        ).await.expect("rollback or its marker waited for the watchdog");
        assert!(result.unwrap().contains("gpu_handoff_rollback_recovery_not_durable"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        release.send(()).unwrap();
        assert!(watchdog.join().unwrap());
        assert_eq!(registry.pending_handoff_rollbacks().len(), 1);
        registry.reconcile_pending_releases().unwrap();
        assert_eq!(registry.list_active().unwrap(), [prior]);
        assert!(registry.pending_handoff_rollbacks().is_empty());
    }

    #[test]
    fn create_empty_scene_document_uses_request_name_and_generates_session_id() {
        let request = CreateSessionRequest {
            name: " Scratch ".to_string(),
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            replace_session_id: None,
            replace_session_epoch: None,
            replace_session_scope: None,
            create_new_slot: false,
            output_storage: None,
            gpu_selection: None,
        };

        let scene = create_empty_scene_document(&request).expect("request must create a scene");

        assert_eq!(scene.scene.name, "Scratch");
        assert!(scene.scene.id.starts_with("session-"));
        assert!(scene.objects.is_empty());
        assert_eq!(scene.study.requested_backend, "fdm");
        assert_eq!(scene.study.requested_device, "cpu");
        assert_eq!(scene.study.requested_precision, "double");
    }

    #[test]
    fn scratch_snapshot_publishes_cpu_lane_capabilities_before_first_command() {
        let request = CreateSessionRequest {
            name: "Scratch".to_string(),
            backend: "fdm".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            replace_session_id: None,
            replace_session_epoch: None,
            replace_session_scope: None,
            create_new_slot: false,
            output_storage: None,
            gpu_selection: None,
        };
        let execution = validated_execution(&request).expect("scratch execution must validate");
        let scene = create_empty_scene_document(&request).expect("scene must be created");
        let snapshot = scratch_snapshot("session-test", "Scratch", &execution, scene);
        let capabilities = snapshot
            .capabilities
            .expect("scratch sessions need a lane capability snapshot before authoring");

        assert_eq!(snapshot.session.resolved_backend.as_deref(), Some("fdm"));
        assert!(snapshot.session.resolved_runtime_family.is_none());
        assert!(snapshot.session.resolved_engine_id.is_none());
        assert_eq!(capabilities.engine_id.as_str(), "fdm_cpu_reference");
        assert!(capabilities
            .supported_terms
            .iter()
            .any(|term| term == "exchange"));
    }

    #[test]
    fn scratch_snapshot_publishes_fem_cpu_lane_capabilities_before_first_command() {
        let request = CreateSessionRequest {
            name: "Scratch FEM".to_string(),
            backend: "fem".to_string(),
            device: "cpu".to_string(),
            precision: "double".to_string(),
            replace_current: false,
            replace_session_id: None,
            replace_session_epoch: None,
            replace_session_scope: None,
            create_new_slot: false,
            output_storage: None,
            gpu_selection: None,
        };
        let execution = validated_execution(&request).expect("scratch execution must validate");
        let scene = create_empty_scene_document(&request).expect("scene must be created");
        let snapshot = scratch_snapshot("session-test", "Scratch FEM", &execution, scene);
        let capabilities = snapshot
            .capabilities
            .expect("FEM scratch sessions need a lane capability snapshot before authoring");

        assert_eq!(snapshot.session.resolved_backend.as_deref(), Some("fem"));
        assert!(snapshot.session.resolved_runtime_family.is_none());
        assert!(snapshot.session.resolved_engine_id.is_none());
        assert_eq!(capabilities.engine_id.as_str(), "fem_cpu_native");
        assert!(capabilities
            .supported_terms
            .iter()
            .any(|term| term == "exchange"));
    }
}
