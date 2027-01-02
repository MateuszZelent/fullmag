//! Execution identity & evidence projection (`fm_get_execution`, P06).
//!
//! Strictly separates the four execution tiers (`authored`, `requested`,
//! `resolved`, `executed`), preserves `"auto"` and launcher overrides, fails
//! closed on partial or divergent resolution, never equates planner resolution
//! or GPU detection with execution proof, and never promotes contract data into
//! scientific qualification.

use std::sync::Arc;

use fullmag_application::agent_control::{
    validate_domain_id, Availability, DecimalU64, ExecutedExecutionTier, ExecutionEvidence,
    ExecutionFallbackRecord, ExecutionModeCode, ExecutionSummary, ExecutionTier, LiveRef,
    Observation, ObservationData, ObservationSource, QualificationStatus, QualificationSummary,
    ReadContext, ReadError, RequestedExecutionTier, ResolvedExecutionTier, WarningCode,
};
use serde_json::Value;

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{resolve_bound_and_project, BoundRead};
use crate::router_v2::handlers::sessions::status::{
    active_lane_capability_snapshot, is_fem_snapshot,
};
use crate::types::{AppState, SessionStateResponse};

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || validate_domain_id(trimmed, "execution_field").is_err() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn non_empty_code(raw: &str, fallback: &'static str) -> String {
    non_empty_trimmed(raw).unwrap_or_else(|| fallback.to_string())
}

fn concrete_resolved_value(raw: Option<&str>) -> Option<String> {
    let value = raw.and_then(non_empty_trimmed)?;
    if value.eq_ignore_ascii_case("auto") || value.eq_ignore_ascii_case("unknown") {
        return None;
    }
    Some(value)
}

fn normalize_discretization(backend: &str, fallback: &str) -> String {
    let lower = backend.to_ascii_lowercase();
    if lower == "auto" {
        "auto".to_string()
    } else if lower.contains("hybrid") {
        "hybrid".to_string()
    } else if lower.contains("fem") {
        "fem".to_string()
    } else if lower.contains("fdm") {
        "fdm".to_string()
    } else {
        fallback.to_string()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ConcreteLaneTuple {
    backend: String,
    device: String,
    precision: String,
    mode: ExecutionModeCode,
}

enum TupleParse {
    Absent,
    Complete(ConcreteLaneTuple),
    IncompleteOrInvalid,
}

fn parse_session_resolved_tuple(snapshot: &SessionStateResponse) -> TupleParse {
    let fields = (
        snapshot.session.resolved_backend.as_deref(),
        snapshot.session.resolved_device.as_deref(),
        snapshot.session.resolved_precision.as_deref(),
        snapshot.session.resolved_mode.as_deref(),
    );
    match fields {
        (None, None, None, None) => TupleParse::Absent,
        (Some(b), Some(d), Some(p), Some(m)) => {
            let (Some(backend), Some(device), Some(precision), Some(mode)) = (
                concrete_resolved_value(Some(b)),
                concrete_resolved_value(Some(d)),
                concrete_resolved_value(Some(p)),
                ExecutionModeCode::parse(m),
            ) else {
                return TupleParse::IncompleteOrInvalid;
            };
            TupleParse::Complete(ConcreteLaneTuple {
                backend,
                device,
                precision,
                mode,
            })
        }
        _ => TupleParse::IncompleteOrInvalid,
    }
}

fn parse_metadata_resolved_tuple(snapshot: &SessionStateResponse) -> TupleParse {
    let Some(exec) = snapshot
        .metadata
        .as_deref()
        .and_then(|meta| meta.get("resolved_execution"))
    else {
        return TupleParse::Absent;
    };
    let Some(obj) = exec.as_object() else {
        return TupleParse::IncompleteOrInvalid;
    };
    let (Some(backend), Some(device), Some(precision), Some(mode)) = (
        concrete_resolved_value(obj.get("backend").and_then(Value::as_str)),
        concrete_resolved_value(obj.get("device").and_then(Value::as_str)),
        concrete_resolved_value(obj.get("precision").and_then(Value::as_str)),
        obj.get("mode")
            .and_then(Value::as_str)
            .and_then(ExecutionModeCode::parse),
    ) else {
        return TupleParse::IncompleteOrInvalid;
    };
    TupleParse::Complete(ConcreteLaneTuple {
        backend,
        device,
        precision,
        mode,
    })
}

fn resolve_consistent_lane_tuple(snapshot: &SessionStateResponse) -> Option<ConcreteLaneTuple> {
    match (
        parse_session_resolved_tuple(snapshot),
        parse_metadata_resolved_tuple(snapshot),
    ) {
        (TupleParse::Complete(s), TupleParse::Absent) => Some(s),
        (TupleParse::Absent, TupleParse::Complete(m)) => Some(m),
        (TupleParse::Complete(s), TupleParse::Complete(m)) if s == m => Some(s),
        _ => None,
    }
}

fn parse_json_u64(value: Option<&Value>) -> Option<u64> {
    let v = value?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    v.as_str()
        .and_then(|s| DecimalU64::parse_canonical(s).ok())
        .map(DecimalU64::value)
}

fn verify_attempt_execution_proof(
    snapshot: &SessionStateResponse,
    run_id: &str,
    attempt_id: &str,
    ownership_epoch: DecimalU64,
    resolved: &ResolvedExecutionTier,
    is_fem: bool,
) -> Option<ExecutedExecutionTier> {
    let proof = snapshot
        .metadata
        .as_deref()?
        .get("execution_proof")?
        .as_object()?;

    if proof.get("solve_started").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    if proof.get("run_id").and_then(Value::as_str) != Some(run_id) {
        return None;
    }
    if proof.get("attempt_id").and_then(Value::as_str) != Some(attempt_id) {
        return None;
    }
    if parse_json_u64(proof.get("ownership_epoch")) != Some(ownership_epoch.value()) {
        return None;
    }

    let backend = concrete_resolved_value(proof.get("backend").and_then(Value::as_str))?;
    let device = concrete_resolved_value(proof.get("device").and_then(Value::as_str))?;
    let precision = concrete_resolved_value(proof.get("precision").and_then(Value::as_str))?;
    let mode = proof
        .get("mode")
        .and_then(Value::as_str)
        .and_then(ExecutionModeCode::parse)?;

    // Fail closed if the execution proof contradicts the resolved lane identity.
    if backend != resolved.backend
        || device != resolved.device
        || precision != resolved.precision
        || mode != resolved.mode
    {
        return None;
    }

    let device_identity = proof
        .get("device_identity")
        .and_then(Value::as_str)
        .and_then(non_empty_trimmed);

    Some(ExecutedExecutionTier {
        discretization: normalize_discretization(&backend, if is_fem { "fem" } else { "fdm" }),
        backend,
        device,
        precision,
        mode,
        attempt_id: attempt_id.to_owned(),
        device_identity,
    })
}

fn is_pre_solve_lifecycle(state: &str) -> bool {
    matches!(
        state,
        "idle"
            | "pending"
            | "bootstrapping"
            | "materializing"
            | "materializing_script"
            | "waiting_for_compute"
            | "awaiting_command"
            | "awaiting_limit_confirmation"
    )
}

fn has_attempt_accepted_solve_step(
    snapshot: &SessionStateResponse,
    run_id: &str,
    attempt_id: &str,
    ownership_epoch: DecimalU64,
    worker_lifecycle_state: &str,
) -> bool {
    if is_pre_solve_lifecycle(worker_lifecycle_state) {
        return false;
    }
    let Some(accepted) = snapshot
        .latest_scalar_source
        .as_ref()
        .and_then(|src| src.accepted_live_identity.as_ref())
    else {
        return false;
    };
    if accepted.run_id != run_id
        || accepted.attempt_id != attempt_id
        || accepted.ownership_epoch != ownership_epoch.value()
    {
        return false;
    }
    let stage_has_step = snapshot
        .stage_execution
        .as_ref()
        .and_then(|se| se.active_stage_index.and_then(|idx| se.stages.get(idx)))
        .is_some_and(|stage| {
            stage.applied_step.is_some_and(|s| s > 0)
                || stage.completed_step.is_some_and(|s| s > 0)
        });
    snapshot.has_physical_scalar_observation_o1() || stage_has_step
}

fn map_qualification_status(raw: &str) -> QualificationStatus {
    match raw.trim() {
        "supported" => QualificationStatus::Supported,
        "semantic_only" => QualificationStatus::SemanticOnly,
        "deferred" => QualificationStatus::Deferred,
        "unsupported" => QualificationStatus::Unsupported,
        "stale" => QualificationStatus::Stale,
        // `"not_asserted"` and any unrecognized value stay `Unknown`: planner
        // availability or runtime GPU detection never asserts qualification.
        _ => QualificationStatus::Unknown,
    }
}

/// Pure in-memory zero-clone projection of execution tiers and evidence from
/// a borrowed `&SessionStateResponse`.
pub(crate) fn execution_summary(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
) -> Result<Observation, ReadError> {
    let is_fem = is_fem_snapshot(snapshot);
    let lane = active_lane_capability_snapshot(snapshot, is_fem);

    let authored = (|| {
        let backend = non_empty_trimmed(&lane.authored.backend)?;
        let device = non_empty_trimmed(&lane.authored.device)?;
        let precision = non_empty_trimmed(&lane.authored.precision)?;
        let mode = ExecutionModeCode::parse(&lane.authored.mode)?;
        Some(ExecutionTier {
            discretization: normalize_discretization(&backend, "unknown"),
            backend,
            device,
            precision,
            mode,
            intent_source: non_empty_trimmed(&lane.source.authored_intent),
        })
    })();

    let explicit_override = snapshot
        .metadata
        .as_deref()
        .and_then(|meta| {
            meta.pointer("/execution/launcher_override")
                .or_else(|| meta.pointer("/resolved_execution/launcher_override"))
        })
        .and_then(Value::as_bool);

    let requested = (|| {
        let backend = non_empty_trimmed(&lane.requested.backend)?;
        let device = non_empty_trimmed(&lane.requested.device)?;
        let precision = non_empty_trimmed(&lane.requested.precision)?;
        let mode = ExecutionModeCode::parse(&lane.requested.mode)?;
        let launcher_override = explicit_override.or_else(|| {
            authored.as_ref().map(|a| {
                a.backend != backend
                    || a.device != device
                    || a.precision != precision
                    || a.mode != mode
            })
        });
        Some(RequestedExecutionTier {
            discretization: normalize_discretization(
                &backend,
                if is_fem { "fem" } else { "fdm" },
            ),
            backend,
            device,
            precision,
            mode,
            launcher_override,
        })
    })();

    let resolved = resolve_consistent_lane_tuple(snapshot).map(|tuple| ResolvedExecutionTier {
        discretization: normalize_discretization(
            &tuple.backend,
            if is_fem { "fem" } else { "fdm" },
        ),
        backend: tuple.backend,
        device: tuple.device,
        precision: tuple.precision,
        mode: tuple.mode,
        runtime_family: snapshot
            .session
            .resolved_runtime_family
            .as_deref()
            .and_then(non_empty_trimmed),
        engine_id: snapshot
            .session
            .resolved_engine_id
            .as_deref()
            .and_then(non_empty_trimmed),
        worker_kind: snapshot
            .session
            .resolved_worker
            .as_deref()
            .and_then(non_empty_trimmed),
    });

    let worker_lifecycle_state = snapshot
        .stage_execution
        .as_ref()
        .map(|se| se.runtime_state.as_str().to_string())
        .unwrap_or_else(|| {
            non_empty_code(
                &crate::session::effective_runtime_status_code(snapshot),
                "unknown",
            )
        });

    let current_run_id = bound.live_ref.run_id.as_deref();
    let current_attempt = bound
        .live_ref
        .attempt_id
        .as_deref()
        .zip(bound.live_ref.ownership_epoch);

    let executed = match (current_run_id, current_attempt, resolved.as_ref()) {
        (Some(run_id), Some((attempt_id, owner_epoch)), Some(res)) => {
            verify_attempt_execution_proof(snapshot, run_id, attempt_id, owner_epoch, res, is_fem)
        }
        _ => None,
    };

    let (solve_started_proof, attempt_bound_proof, proof_source) = if executed.is_some() {
        (true, true, Some("attempt_execution_proof".to_string()))
    } else if let (Some(run_id), Some((attempt_id, owner_epoch))) =
        (current_run_id, current_attempt)
    {
        if has_attempt_accepted_solve_step(
            snapshot,
            run_id,
            attempt_id,
            owner_epoch,
            &worker_lifecycle_state,
        ) {
            (true, false, Some("accepted_live_scalar".to_string()))
        } else {
            (false, false, None)
        }
    } else {
        (false, false, None)
    };

    let mut missing_evidence = Vec::new();
    if current_run_id.is_none() {
        missing_evidence.push(WarningCode::NoRun);
    }
    if resolved.is_none() {
        missing_evidence.push(WarningCode::ResolutionIncomplete);
    }
    if current_run_id.is_some() && !solve_started_proof {
        missing_evidence.push(WarningCode::WorkerStartedSolveUnconfirmed);
    }
    if executed.is_none() {
        missing_evidence.push(WarningCode::ExecutionUnverified);
    }

    let fallback = snapshot
        .session
        .resolved_fallback
        .as_ref()
        .map(|fb| ExecutionFallbackRecord {
            occurred: fb.occurred,
            original_engine: non_empty_code(&fb.original_engine, "unknown"),
            fallback_engine: non_empty_code(&fb.fallback_engine, "unknown"),
            reason_code: non_empty_code(&fb.reason, "unknown"),
        });

    let qualification = QualificationSummary {
        status: map_qualification_status(&lane.qualification.status),
        evidence_ref: None,
    };

    let revision = DecimalU64::new(snapshot.state_version);
    if authored.is_none() && requested.is_none() {
        return Ok(Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::ExecutionIdentity,
            revision,
            missing_evidence,
        ));
    }

    let (availability, warnings) =
        if executed.is_some() && resolved.is_some() && missing_evidence.is_empty() {
            (Availability::Available, Vec::new())
        } else {
            (Availability::Partial, missing_evidence.clone())
        };

    let summary = ExecutionSummary {
        authored,
        requested,
        resolved,
        executed,
        evidence: ExecutionEvidence {
            worker_lifecycle_state,
            solve_started_proof,
            attempt_bound_proof,
            proof_source,
            missing_evidence,
        },
        fallback,
        qualification,
    };

    Ok(Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::ExecutionIdentity,
        revision,
        availability,
        data: Some(ObservationData::Execution(summary)),
        warnings,
        truncated: false,
        next_cursor: None,
    })
}

/// Resolve the pinned session and project `ExecutionSummary` under a single
/// brief read lock (zero snapshot clone).
pub(crate) async fn get_execution(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    expected: &LiveRef,
) -> Result<Observation, ReadError> {
    resolve_bound_and_project(state, grants, ctx, Some(expected), |bound, snapshot| {
        execution_summary(bound, snapshot)
    })
    .await
}
