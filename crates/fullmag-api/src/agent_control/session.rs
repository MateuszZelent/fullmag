//! Inert in-memory `fm_get_session` projection for `observer.v1` (P04).
//!
//! Reads ONLY borrowed in-memory state under a single brief read lock. Never
//! clones `SessionStateResponse`, triggers connectivity probes, lists other
//! sessions, renders thumbnails, renews GPU leases, touches disk, or switches
//! the active tab, and never exposes user problem names or host paths.

use std::collections::BTreeMap;
use std::sync::Arc;

use fullmag_application::agent_control::{
    Availability, DecimalU64, Observation, ObservationData, ObservationSource,
    OperationAvailability, ReadContext, ReadError, SessionActiveLaneSummary,
    SessionSourceAvailability, SessionSummary, WarningCode, MAX_STAGE_IDS,
};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{canonical_stage_id, resolve_bound_and_project, BoundRead};
use crate::router_v2::handlers::sessions::status::{
    active_lane_capability_snapshot, is_fem_snapshot,
};
use crate::router_v2::middleware::version;
use crate::schemas::status::{
    ActiveLaneCapabilityReasonCode, ActiveLaneCapabilityState, SessionConnectivity,
};
use crate::types::{AppState, SessionStateResponse};

/// Observer catalog version reported by `fm_get_session`.
pub(crate) const OBSERVER_CATALOG_VERSION: &str = "fullmag.mcp.observer.v1";

fn non_empty_code(raw: &str, fallback: &'static str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn connectivity_status_str(connectivity: SessionConnectivity) -> &'static str {
    match connectivity {
        SessionConnectivity::Connected => "connected",
        SessionConnectivity::Degraded => "degraded",
        SessionConnectivity::Disconnected => "disconnected",
    }
}

fn active_lane_reason_code_str(code: ActiveLaneCapabilityReasonCode) -> &'static str {
    match code {
        ActiveLaneCapabilityReasonCode::CapabilitySupported => "capability_supported",
        ActiveLaneCapabilityReasonCode::CapabilitySemanticOnly => "capability_semantic_only",
        ActiveLaneCapabilityReasonCode::CapabilityDeferred => "capability_deferred",
        ActiveLaneCapabilityReasonCode::CapabilityUnsupported => "capability_unsupported",
        ActiveLaneCapabilityReasonCode::CapabilityStale => "capability_stale",
    }
}

/// Enforce the JSON Schema `patternProperties` constraint `^[a-z][a-z0-9_.-]{0,63}$`.
pub(crate) fn is_safe_schema_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 || !bytes[0].is_ascii_lowercase() {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.' | b'-'))
}

/// Pure in-memory zero-clone projection of a borrowed `&SessionStateResponse`
/// into `fm_get_session`'s `Observation`.
pub(crate) fn summarize_session(bound: &BoundRead, snapshot: &SessionStateResponse) -> Observation {
    let session_status = non_empty_code(&snapshot.session.status, "unknown");
    let runtime_status = non_empty_code(
        &crate::session::effective_runtime_status_code(snapshot),
        "unknown",
    );
    let connectivity_status = connectivity_status_str(bound.connectivity).to_string();

    let (stage_ids, stage_ids_truncated) = match snapshot.stage_execution.as_ref() {
        Some(stage_execution) => {
            let truncated = stage_execution.stages.len() > MAX_STAGE_IDS;
            let ids = stage_execution
                .stages
                .iter()
                .enumerate()
                .take(MAX_STAGE_IDS)
                .map(|(index, record)| canonical_stage_id(record, index))
                .collect();
            (ids, truncated)
        }
        None => (Vec::new(), false),
    };

    let sources = SessionSourceAvailability {
        scene_loaded: snapshot.scene_document.is_some(),
        script_applied: snapshot.applied_script.is_some(),
        run_present: snapshot.run.is_some(),
        stage_execution_present: snapshot.stage_execution.is_some(),
        solver_profile_present: snapshot.solver_profile.config.enabled
            || !snapshot.solver_profile.latest_samples.is_empty(),
        // Reverse scan hits the latest physical sample in O(1) on active runs.
        scalars_present: snapshot
            .scalar_rows
            .iter()
            .rev()
            .any(|row| row.is_physical_observation()),
    };

    let is_fem = is_fem_snapshot(snapshot);
    let lane = active_lane_capability_snapshot(snapshot, is_fem);
    let operations: BTreeMap<String, OperationAvailability> = lane
        .operations
        .into_iter()
        .filter(|(key, _)| is_safe_schema_key(key))
        .map(|(key, cap)| {
            (
                key,
                OperationAvailability {
                    available: cap.state == ActiveLaneCapabilityState::Supported,
                    reason_code: Some(active_lane_reason_code_str(cap.reason_code).to_string()),
                },
            )
        })
        .collect();

    let active_lane = SessionActiveLaneSummary {
        authored_backend: non_empty_code(&lane.authored.backend, "unknown"),
        requested_backend: non_empty_code(&lane.requested.backend, "unknown"),
        resolved_backend: lane
            .resolved
            .as_ref()
            .map(|r| r.backend.trim().to_string())
            .filter(|backend| !backend.is_empty()),
        operations,
    };

    let mut warnings = Vec::new();
    if stage_ids_truncated {
        warnings.push(WarningCode::StageListTruncated);
    }

    let summary = SessionSummary {
        session_status,
        runtime_status,
        connectivity_status,
        active_stage_id: bound.active_stage_id.clone(),
        stage_ids,
        stage_ids_truncated,
        sources,
        api_version: version::CONTRACT_VERSION.to_string(),
        catalog_version: OBSERVER_CATALOG_VERSION.to_string(),
        active_lane,
    };

    Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::LiveSession,
        revision: DecimalU64::new(snapshot.state_version),
        availability: Availability::Available,
        data: Some(ObservationData::Session(summary)),
        warnings,
        truncated: stage_ids_truncated,
        next_cursor: None,
    }
}

/// Resolve the pinned session and project `SessionSummary` under a single brief
/// read lock (zero snapshot clone), re-checking grant liveness before returning.
pub(crate) async fn get_session(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
) -> Result<Observation, ReadError> {
    resolve_bound_and_project(state, grants, ctx, None, |bound, snapshot| {
        Ok(summarize_session(bound, snapshot))
    })
    .await
}
