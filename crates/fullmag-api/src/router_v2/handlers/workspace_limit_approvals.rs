use std::{sync::Arc, time::Duration};

use axum::{
    extract::{Path as AxumPath, State},
    Json,
};
use fullmag_application::{
    decode_modal_eigen_manifest_v2, RunId, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
    MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_session::{FmsTaskLifecycle, ReadTransaction, SessionStore};
use serde::Deserialize;
use utoipa::ToSchema;

use crate::error::ApiError;
use crate::resource_limit_approval::{
    decide_limit_approval, find_limit_approval_binding, list_limit_approvals,
    validate_preflight_claim_readonly, LimitApprovalBinding, LimitApprovalError,
    LimitApprovalPhase, LimitApprovalResource, LimitApprovalStatus, LimitDecisionAction,
};
use crate::resource_limits::LimitsPolicy;
use crate::types::AppState;

use super::workspace_limits::{map_policy_error, workspace_db_path};

const STORE_READ_WAIT: Duration = Duration::from_secs(4);

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LimitDecisionRequest {
    pub expected_revision: u64,
    pub action: LimitDecisionAction,
}

#[utoipa::path(
    get,
    path = "/v2/sessions/current/workspace/limit-approvals",
    responses(
        (status = 200, description = "Limit notices for the current accepted run", body = Vec<LimitApprovalResource>),
        (status = 404, description = "No active workspace"),
    ),
    tag = "workspace"
)]
pub(crate) async fn get_limit_approvals(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<LimitApprovalResource>>, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &context).await?;
    let Some(run_id) = current_accepted_run_id(&state).await? else {
        return Ok(Json(Vec::new()));
    };
    let Some(root) = state.submit_store_root.clone() else {
        return Ok(Json(Vec::new()));
    };
    let path = workspace_db_path(&state)?;
    tokio::task::spawn_blocking(move || {
        let records =
            list_limit_approvals(&path, &context.session_id, &run_id).map_err(approval_error)?;
        if records.is_empty() {
            return Ok(Json(records));
        }
        let store = SessionStore::open_existing(root)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let fence =
            fullmag_runtime_control::acquire_store_read_transaction(&store, STORE_READ_WAIT)
                .map_err(|error| ApiError::internal(error.to_string()))?;
        let policy = LimitsPolicy::load(&path).map_err(map_policy_error)?;
        let mut current = Vec::new();
        for record in records {
            if record.phase == LimitApprovalPhase::Preflight
                && (record.policy_revision != policy.revision
                    || record.status == LimitApprovalStatus::Cancelled)
            {
                continue;
            }
            let binding = match find_limit_approval_binding(
                &path,
                &context.session_id,
                &run_id,
                &record.id,
            ) {
                Ok(binding) => binding,
                Err(LimitApprovalError::NotFound) => continue,
                Err(error) => return Err(approval_error(error)),
            };
            match validate_binding(&store, &fence, &binding, false) {
                Ok(()) => current.push(record),
                Err(error) if error.code.as_deref() == Some("limit_approval_stale") => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Json(current))
    })
    .await
    .map_err(|error| ApiError::internal(format!("read limit approvals: {error}")))?
}

#[utoipa::path(
    post,
    path = "/v2/sessions/current/workspace/limit-approvals/{id}",
    params(("id" = String, Path, description = "Exact current-run approval identifier")),
    request_body = LimitDecisionRequest,
    responses(
        (status = 200, description = "Limit decision persisted", body = LimitApprovalResource),
        (status = 404, description = "No current accepted run or approval"),
        (status = 409, description = "Approval or policy revision changed, or approval is no longer actionable"),
    ),
    tag = "workspace"
)]
pub(crate) async fn post_limit_decision(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
    Json(decision): Json<LimitDecisionRequest>,
) -> Result<Json<LimitApprovalResource>, ApiError> {
    let context = crate::capture_current_live_request_context(&state).await?;
    let _transition = state.current_live_session_transition.lock().await;
    crate::validate_current_live_request_context(&state, &context).await?;
    let run_id = current_accepted_run_id(&state)
        .await?
        .ok_or_else(|| ApiError::not_found("there is no current accepted run"))?;
    let root = state
        .submit_store_root
        .clone()
        .ok_or_else(|| ApiError::not_found("there is no accepted session store"))?;
    let path = workspace_db_path(&state)?;
    let state_for_sync = Arc::clone(&state);
    let applied = tokio::task::spawn_blocking(move || {
        let store = SessionStore::open_existing(root)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        let fence =
            fullmag_runtime_control::acquire_store_read_transaction(&store, STORE_READ_WAIT)
                .map_err(|error| ApiError::internal(error.to_string()))?;
        let binding = find_limit_approval_binding(&path, &context.session_id, &run_id, &id)
            .map_err(approval_error)?;
        validate_binding(&store, &fence, &binding, true)?;
        let applied = decide_limit_approval(
            &path,
            &binding,
            &id,
            decision.expected_revision,
            decision.action,
        )
        .map_err(approval_error)?;
        Ok::<_, ApiError>(applied)
    })
    .await
    .map_err(|error| ApiError::internal(format!("write limit decision: {error}")))??;

    // Immediately synchronize in-memory session state when a preflight gate leaves
    // `AwaitingLimitConfirmation`, so inert readers never wait for the next poll tick (R13).
    if applied.resource.status != LimitApprovalStatus::AwaitingLimitConfirmation {
        let mut current = state_for_sync.current_live_state.write().await;
        if let Some(snapshot) = current.as_mut() {
            let matches_active = snapshot
                .accepted_projection_evidence
                .active_limit_approval
                .as_ref()
                .is_some_and(|active| {
                    active.approval_id == applied.resource.id
                        || (active.run_id == applied.binding.claim.run_id.as_str()
                            && active.task_id == applied.binding.claim.task_id.as_str()
                            && active.attempt_id == applied.binding.claim.attempt_id.as_str()
                            && active.ownership_epoch == applied.binding.claim.ownership_epoch.value())
                });
            if matches_active {
                snapshot.accepted_projection_evidence.active_limit_approval = None;
                snapshot.state_version = snapshot.state_version.wrapping_add(1);
            }
        }
    }

    Ok(Json(applied.resource))
}

async fn current_accepted_run_id(state: &AppState) -> Result<Option<RunId>, ApiError> {
    let current = state.current_live_state.read().await;
    current
        .as_ref()
        .and_then(|snapshot| snapshot.mesh_workspace.as_ref())
        .and_then(|workspace| workspace.get("accepted_run_id"))
        .and_then(serde_json::Value::as_str)
        .map(|id| RunId::parse(id).map_err(|error| ApiError::internal(error.to_string())))
        .transpose()
}

fn validate_binding(
    store: &SessionStore,
    transaction: &ReadTransaction,
    binding: &LimitApprovalBinding,
    verify_generation: bool,
) -> Result<(), ApiError> {
    let claim = &binding.claim;
    if binding.phase == LimitApprovalPhase::Preflight {
        return validate_preflight_claim_readonly(store, transaction, claim)
            .map_err(|error| stale_approval(error.to_string()));
    }

    let run = store
        .read_run_catalog(claim.run_id.as_str())
        .map_err(|error| ApiError::internal(error.to_string()))?
        .ok_or_else(|| stale_approval("the accepted run catalog is unavailable"))?;
    let published_task = run.tasks.iter().any(|task| {
        task.task_id == claim.task_id.as_str()
            && task.attempt_id.as_deref() == Some(claim.attempt_id.as_str())
            && task.ownership_epoch == Some(claim.ownership_epoch.value())
            && task.lifecycle == FmsTaskLifecycle::Succeeded
    });
    if !published_task {
        return Err(stale_approval(
            "the solved generation has not reached durable completion",
        ));
    }
    if !verify_generation {
        return Ok(());
    }

    let catalog = store
        .read_artifact_catalog(claim.run_id.as_str())
        .map_err(|error| ApiError::internal(error.to_string()))?
        .ok_or_else(|| stale_approval("the published artifact catalog is unavailable"))?;
    for entry in catalog.entries.iter().filter(|entry| {
        entry.task_id == claim.task_id.as_str()
            && entry.attempt_id == claim.attempt_id.as_str()
            && entry.ownership_epoch == claim.ownership_epoch.value()
            && entry
                .study_output
                .as_ref()
                .is_some_and(|output| output.port_id == MODAL_EIGEN_OUTPUT_PORT)
    }) {
        let Some(object) = &entry.object_ref else {
            continue;
        };
        let bytes = store
            .cas()
            .get_bounded(object, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64)
            .map_err(|error| ApiError::internal(error.to_string()))?
            .ok_or_else(|| ApiError::internal("published modal manifest is missing from CAS"))?;
        let manifest = decode_modal_eigen_manifest_v2(&bytes)
            .map_err(|error| ApiError::internal(error.to_string()))?;
        if Some(manifest.generation_id.as_str()) == binding.generation_id.as_deref() {
            return Ok(());
        }
    }
    Err(stale_approval(
        "the publication notice belongs to a different generation",
    ))
}

fn stale_approval(message: impl Into<String>) -> ApiError {
    ApiError::conflict_with_code("limit_approval_stale", message)
}

fn approval_error(error: LimitApprovalError) -> ApiError {
    match error {
        LimitApprovalError::Invalid(message) => ApiError::bad_request(message),
        LimitApprovalError::NotFound => ApiError::not_found(error.to_string()),
        LimitApprovalError::Database(_) | LimitApprovalError::Policy(_) => {
            ApiError::internal(error.to_string())
        }
        _ => stale_approval(error.to_string()),
    }
}
