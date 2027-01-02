//! Solver stage completion projection (`fm_get_solver_status`, P06).
//!
//! Reads ONLY the borrowed in-memory `stage_execution` state under a brief
//! read lock. Preserves exact stop reasons, convergence flags (never coercing
//! `max_steps` or abort limits to `converged = true`), strictly separated SI
//! metrics (`max_torque_Apm` in `A/m`, `max_torque_T` in `T`,
//! `max_rhs_norm_per_s` in `1/s`), and contract-bound
//! `time_to_tolerance_seconds`. Never synthesizes convergence from scalars and
//! handles absent stage execution as `Availability::Unavailable` (HTTP 204
//! analog).

use std::sync::Arc;

use fullmag_application::agent_control::{
    validate_domain_id, Availability, DecimalU64, FiniteF64, LiveRef, Observation, ObservationData,
    ObservationSource, ReadContext, ReadError, SolverStageSummary, StageMetric, StageMetricName,
    StageStopReasonCode, WarningCode, MAX_STAGE_IDS,
};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{canonical_stage_id, resolve_bound_and_project, BoundRead};
use crate::router_v2::handlers::simulation::runtime::time_to_tolerance_seconds;
use crate::types::{AppState, SessionStateResponse, StageExecutionRecord, StageLifecycleState};

fn parse_exact_metric_name(raw: &str) -> Option<StageMetricName> {
    match raw.trim() {
        // `runtime.rs:746` stores `"max_torque_apm"`, while the MCP wire enum
        // uses `"max_torque_Apm"`; both explicitly name A/m (never T or 1/s).
        "max_torque_Apm" | "max_torque_apm" => Some(StageMetricName::MaxTorqueApm),
        "max_torque_T" => Some(StageMetricName::MaxTorqueT),
        "max_rhs_norm_per_s" => Some(StageMetricName::MaxRhsNormPerS),
        "total_energy_plateau_range_J" | "total_energy_plateau_range_j" => {
            Some(StageMetricName::TotalEnergyPlateauRangeJ)
        }
        "relaxation_time_s" => Some(StageMetricName::RelaxationTimeS),
        "steps" => Some(StageMetricName::Steps),
        "numerical_stagnation" => Some(StageMetricName::NumericalStagnation),
        _ => None,
    }
}

fn resolve_stage_metric(record: &StageExecutionRecord) -> Result<Option<StageMetric>, ReadError> {
    let from_kind = record.metric.map(StageMetricName::from);
    let raw_name = record
        .metric_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let from_name = match raw_name {
        Some(name) => match parse_exact_metric_name(name) {
            Some(parsed) => Some(parsed),
            None => {
                // Unknown metric name alongside a value or typed metric fails closed
                // so incompatible units can never be silently relabeled.
                if record.metric_value.is_some() || from_kind.is_some() {
                    return Err(ReadError::IntegrityMismatch {
                        diagnostic_id: "stage_metric_name_unknown".to_string(),
                    });
                }
                None
            }
        },
        None => None,
    };

    let metric_name = match (from_kind, from_name) {
        (Some(k), Some(n)) => {
            if k != n {
                return Err(ReadError::IntegrityMismatch {
                    diagnostic_id: "stage_metric_name_mismatch".to_string(),
                });
            }
            Some(k)
        }
        (Some(k), None) => Some(k),
        (None, Some(n)) => Some(n),
        (None, None) => None,
    };

    let (Some(name), Some(raw_value)) = (metric_name, record.metric_value) else {
        return Ok(None);
    };
    let value = FiniteF64::new(raw_value).map_err(|_| ReadError::IntegrityMismatch {
        diagnostic_id: "stage_metric_non_finite".to_string(),
    })?;
    let threshold = match record.threshold {
        Some(raw_threshold) => {
            Some(
                FiniteF64::new(raw_threshold).map_err(|_| ReadError::IntegrityMismatch {
                    diagnostic_id: "stage_threshold_non_finite".to_string(),
                })?,
            )
        }
        None => None,
    };

    Ok(Some(StageMetric::new(name, value, threshold)))
}

fn non_empty_domain_id(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || validate_domain_id(trimmed, "stage_field").is_err() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Pure in-memory zero-clone projection of solver stage completion status from
/// a borrowed `&SessionStateResponse`.
pub(crate) fn stage_summary(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
    stage_id: Option<&str>,
) -> Result<Observation, ReadError> {
    if let Some(requested) = stage_id {
        validate_domain_id(requested, "stage_id").map_err(|_| ReadError::InvalidFilter)?;
    }

    let revision = DecimalU64::new(snapshot.stage_execution_revision);

    if bound.live_ref.run_id.is_none() {
        return Ok(Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::StageExecution,
            revision,
            vec![WarningCode::NoRun],
        ));
    }

    let Some(se) = snapshot.stage_execution.as_ref().filter(|se| !se.stages.is_empty()) else {
        return Ok(Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::StageExecution,
            revision,
            vec![WarningCode::NoStageExecution],
        ));
    };

    let stage_list_truncated = se.stages.len() > MAX_STAGE_IDS;
    let available_stage_ids: Vec<String> = se
        .stages
        .iter()
        .enumerate()
        .take(MAX_STAGE_IDS)
        .map(|(index, record)| canonical_stage_id(record, index))
        .collect();

    let (selected_index, record) = match stage_id {
        Some(requested) => se
            .stages
            .iter()
            .enumerate()
            .find(|(index, rec)| {
                canonical_stage_id(rec, *index) == requested
                    || rec.authored_stage_id.as_deref().map(str::trim) == Some(requested)
            })
            .ok_or(ReadError::InvalidFilter)?,
        None => {
            if let Some(active_idx) = se.active_stage_index {
                let rec = se.stages.get(active_idx).ok_or(ReadError::StageRequired)?;
                (active_idx, rec)
            } else if se.stages.len() == 1 {
                (0, &se.stages[0])
            } else {
                return Err(ReadError::StageRequired);
            }
        }
    };

    let reason = record.reason.map(StageStopReasonCode::from);
    let non_convergent_reason = matches!(
        reason,
        Some(
            StageStopReasonCode::MaxSteps
                | StageStopReasonCode::MaxPseudotime
                | StageStopReasonCode::MaxPhysicalTime
                | StageStopReasonCode::UserCancelled
                | StageStopReasonCode::BackendError
        )
    );
    if record.converged
        && (non_convergent_reason || record.status != StageLifecycleState::Completed)
    {
        return Err(ReadError::IntegrityMismatch {
            diagnostic_id: "stage_convergence_contradicts_stop_reason".to_string(),
        });
    }

    let metric = resolve_stage_metric(record)?;
    let solver_time_seconds = match record.applied_time_seconds {
        Some(t) => Some(FiniteF64::new(t).map_err(|_| ReadError::IntegrityMismatch {
            diagnostic_id: "stage_time_non_finite".to_string(),
        })?),
        None => None,
    };
    let time_to_tol = time_to_tolerance_seconds(record).and_then(|v| FiniteF64::new(v).ok());

    let resolved_stage_id = canonical_stage_id(record, selected_index);
    let stage_kind = non_empty_domain_id(record.kind.as_deref()).or_else(|| {
        (se.active_stage_index == Some(selected_index))
            .then(|| non_empty_domain_id(se.active_stage_kind.as_deref()))
            .flatten()
    });
    let step = record
        .completed_step
        .or(record.applied_step)
        .map(DecimalU64::new);

    let mut warnings = Vec::new();
    if stage_list_truncated {
        warnings.push(WarningCode::StageListTruncated);
    }

    let summary = SolverStageSummary {
        stage_id: resolved_stage_id,
        stage_kind,
        status: record.status.as_str().to_string(),
        step,
        solver_time_seconds,
        converged: record.converged,
        reason,
        metric,
        time_to_tolerance_seconds: time_to_tol,
        available_stage_ids,
    };

    Ok(Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::StageExecution,
        revision,
        availability: Availability::Available,
        data: Some(ObservationData::SolverStatus(summary)),
        warnings,
        truncated: stage_list_truncated,
        next_cursor: None,
    })
}

/// Resolve the pinned session and project `SolverStageSummary` under a single
/// brief read lock (zero snapshot clone).
pub(crate) async fn get_solver_status(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    expected: &LiveRef,
    stage_id: Option<&str>,
) -> Result<Observation, ReadError> {
    resolve_bound_and_project(state, grants, ctx, Some(expected), |bound, snapshot| {
        stage_summary(bound, snapshot, stage_id)
    })
    .await
}
