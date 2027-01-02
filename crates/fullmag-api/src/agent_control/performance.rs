//! Bounded, inert `fm_get_performance` projection for `observer.v1` (P07).
//!
//! Strictly reads borrowed in-memory state via `BoundRead::with_snapshot` /
//! `resolve_bound_and_project` without cloning `SessionStateResponse`, enabling
//! profiler collection, opening disk stores, or comparing unrelated windows.
//!
//! Attempt-bound lineage proof (`accepted_solver_profile.rs:83`):
//! `SolverProfileResource` does not carry `(run_id, attempt_id, ownership_epoch)`
//! at the top level, and accepted FEM step profiles (`accepted_step_profile.rs`)
//! intentionally require `sample.trace.is_none()`. A closed solver profile
//! sample is admitted ONLY when EITHER:
//! 1. `sample.trace` explicitly proves membership in the pinned
//!    `(run_id, attempt_id, ownership_epoch)` and active stage sequence, OR
//! 2. `sample.trace.is_none()` AND process-local
//!    `snapshot.accepted_projection_evidence.solver_profile_provenance`
//!    (populated exclusively by `live_accepted_projection` from
//!    `accepted_solver_profile::load_verified_projection`) proves the exact
//!    `(run_id, attempt_id, ownership_epoch, active_stage)` and matches the
//!    canonical content digest of `snapshot.solver_profile`.
//! Without either attempt-bound lineage proof, solver profile data is withheld
//! with `WarningCode::SourceUnverified`.

use std::sync::Arc;

use fullmag_application::agent_control::{
    Availability, DecimalU64, FiniteF64, Observation, ObservationData, ObservationSource,
    PerformanceQuery, PerformanceSummary, RateMeasurement, ReadContext, ReadError, StageTimingsMs,
    StepRange, WarningCode,
};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{
    canonical_stage_id, resolve_bound_and_project, BoundRead,
};
use crate::schemas::diagnostics::{
    RateMetricResource, SolverProfileStepSampleResource,
};
use crate::types::{AppState, SessionStateResponse, StageLifecycleState};

const SOLVER_TRACE_FORMAT_VERSION: &str = "fullmag.solver_trace.v1";
const RATE_UNIT_STEPS_PER_SECOND: &str = "steps/s";
const SCOPE_SOLVER_CLOSED_WINDOW: &str = "solver_closed_window";
const SCOPE_END_TO_END_WINDOW: &str = "end_to_end_window";
const SCOPE_PUBLISH_WINDOW: &str = "publish_window";

fn push_unique_warning(warnings: &mut Vec<WarningCode>, code: WarningCode) {
    if !warnings.contains(&code) {
        warnings.push(code);
    }
}

fn active_stage_sequence_and_id(snapshot: &SessionStateResponse) -> Option<(u64, String, bool)> {
    let se = snapshot.stage_execution.as_ref()?;
    let idx = se.active_stage_index?;
    let record = se.stages.get(idx)?;
    let is_terminal = matches!(
        record.status,
        StageLifecycleState::Completed
            | StageLifecycleState::Cancelled
            | StageLifecycleState::Stopped
            | StageLifecycleState::Failed
            | StageLifecycleState::Skipped
    );
    Some((idx as u64, canonical_stage_id(record, idx), is_terminal))
}

fn has_study_attempt_identity(snapshot: &SessionStateResponse) -> bool {
    snapshot.latest_scalar_source.as_ref().is_some_and(|source| {
        source.active_live_identity.is_some()
            || source.accepted_live_identity.is_some()
            || source.series.is_some()
    })
}

/// Verify that a closed solver profile step sample explicitly proves membership
/// in the pinned run/attempt and active stage.
///
/// - When `attempt_pin` is present OR `latest_scalar_source` carries any Study
///   identity (`active_live_identity` / `accepted_live_identity` / `series`),
///   strict attempt-bound proof is required (`run_generation ==
///   "{run_id}@{attempt_id}@{ownership_epoch}"`, rejecting bare `run_id` and
///   `trace == None` such as `accepted_solver_profile::load_projection`).
/// - In a direct-runner single-attempt live session (`attempt_pin == None` and
///   no Study identity), a valid `fullmag.solver_trace.v1` trace proving
///   `run_generation == run_id` (matching `fullmag-cli/src/live_workspace.rs`),
///   matching `stage_sequence`, `accepted_step`, and canonical `value` is
///   admitted; `trace == None`, wrong `run_id`, or wrong `stage_sequence` still
///   fail closed.
fn sample_proves_pinned_attempt(
    sample: &SolverProfileStepSampleResource,
    run_id: &str,
    attempt_pin: Option<(&str, u64)>,
    study_identity_present: bool,
    active_stage_sequence: Option<u64>,
) -> bool {
    if sample.span_step_count == 0 {
        return false;
    }
    let Some(trace) = sample.trace.as_ref() else {
        return false;
    };
    if trace.format != SOLVER_TRACE_FORMAT_VERSION {
        return false;
    }
    if trace.trace_id.accepted_step != sample.span_last_step {
        return false;
    }
    if let Some(expected_stage_seq) = active_stage_sequence {
        if trace.trace_id.stage_sequence != expected_stage_seq {
            return false;
        }
    }

    let expected_run_generation = if let Some((attempt_id, ownership_epoch)) = attempt_pin {
        format!("{run_id}@{attempt_id}@{ownership_epoch}")
    } else if study_identity_present {
        // Study session without a resolved active attempt (e.g. stage A -> B
        // transition or unverified accepted projection): fail closed.
        return false;
    } else {
        // Direct-runner single-attempt live session (`live_workspace.rs`).
        run_id.to_string()
    };

    if trace.trace_id.run_generation != expected_run_generation {
        return false;
    }
    let expected_value = format!(
        "{}:{}:{}:{}",
        trace.trace_id.run_generation,
        trace.trace_id.stage_sequence,
        trace.trace_id.accepted_step,
        trace.trace_id.sample_sequence
    );
    trace.trace_id.value == expected_value
}

/// Verify that an accepted FEM step profile (`sample.trace == None`, as
/// enforced by `accepted_step_profile::validate_snapshot`) carries matching
/// process-local provenance populated by `live_accepted_projection` from
/// `accepted_solver_profile::load_verified_projection` AND whose content digest
/// still matches `snapshot.solver_profile`.
fn accepted_projection_proves_pinned_attempt(
    snapshot: &SessionStateResponse,
    sample: &SolverProfileStepSampleResource,
    run_id: &str,
    attempt_pin: Option<(&str, u64)>,
    active_stage_sequence: Option<u64>,
    active_non_terminal_stage: Option<&str>,
) -> bool {
    if sample.span_step_count == 0 || sample.trace.is_some() {
        return false;
    }
    let Some((attempt_id, ownership_epoch)) = attempt_pin else {
        return false;
    };
    let Some(prov) = snapshot
        .accepted_projection_evidence
        .solver_profile_provenance
        .as_ref()
    else {
        return false;
    };
    if prov.run_id != run_id
        || prov.attempt_id != attempt_id
        || prov.ownership_epoch != ownership_epoch
    {
        return false;
    }
    if let Some(expected_stage_seq) = active_stage_sequence {
        if prov.stage_sequence != expected_stage_seq {
            return false;
        }
    }
    if let Some(expected_stage_id) = active_non_terminal_stage {
        if prov.step_id != expected_stage_id {
            return false;
        }
    }
    crate::live_accepted_projection::profile_content_identity(&snapshot.solver_profile)
        .ok()
        .as_deref()
        == Some(prov.profile_content_sha256.as_str())
}

/// Verify that live publisher diagnostics belong to this pinned live session,
/// run, request scope epoch, and active attempt (or direct-runner live session).
fn live_publisher_proves_pinned_attempt(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
    run_id: &str,
    attempt_pin: Option<(&str, u64)>,
    study_identity_present: bool,
    active_non_terminal_stage: Option<&str>,
) -> bool {
    let Some(source) = snapshot.latest_scalar_source.as_ref() else {
        return false;
    };
    let public_matches = source.public_source.as_ref().is_some_and(|ps| {
        ps.session_id == bound.live_ref.session_id
            && ps.run_id == run_id
            && ps.request_scope_epoch == bound.live_ref.request_scope_epoch
    });
    if !public_matches {
        return false;
    }
    if let Some((attempt_id, ownership_epoch)) = attempt_pin {
        let id_matches = |id: &crate::types::AcceptedLiveScalarIdentity| {
            id.run_id == run_id
                && id.attempt_id == attempt_id
                && id.ownership_epoch == ownership_epoch
                && active_non_terminal_stage.is_none_or(|stage| id.step_id == stage)
        };
        source
            .active_live_identity
            .as_ref()
            .is_some_and(id_matches)
            || source
                .accepted_live_identity
                .as_ref()
                .is_some_and(id_matches)
    } else {
        // Direct-runner single-attempt live session with valid `public_source`
        // and zero Study identities; reject Study sessions without attempt_pin.
        !study_identity_present
    }
}

fn convert_rate_metric(
    metric: &RateMetricResource,
    window_scope: &'static str,
) -> Option<RateMeasurement> {
    if metric.window_step_count == 0 || metric.window_wall_time_ns == 0 {
        return None;
    }
    let value = FiniteF64::new(metric.value).ok()?;
    if value.value() < 0.0 {
        return None;
    }
    Some(RateMeasurement {
        value,
        unit: RATE_UNIT_STEPS_PER_SECOND.to_string(),
        source_revision: DecimalU64::new(metric.source_revision),
        window_step_count: DecimalU64::new(metric.window_step_count),
        window_wall_time_ns: DecimalU64::new(metric.window_wall_time_ns),
        window_scope: window_scope.to_string(),
    })
}

fn rate_from_window(
    step_count: u64,
    wall_time_ns: u64,
    source_revision: u64,
    window_scope: &'static str,
) -> Option<RateMeasurement> {
    if step_count == 0 || wall_time_ns == 0 {
        return None;
    }
    let raw = (step_count as f64) * 1.0e9 / (wall_time_ns as f64);
    let value = FiniteF64::new(raw).ok()?;
    Some(RateMeasurement {
        value,
        unit: RATE_UNIT_STEPS_PER_SECOND.to_string(),
        source_revision: DecimalU64::new(source_revision),
        window_step_count: DecimalU64::new(step_count),
        window_wall_time_ns: DecimalU64::new(wall_time_ns),
        window_scope: window_scope.to_string(),
    })
}

fn ns_to_ms(ns: u64) -> Option<FiniteF64> {
    FiniteF64::new(ns as f64 / 1_000_000.0).ok()
}

fn phase_duration_ms(
    sample: &SolverProfileStepSampleResource,
    candidate_ids: &[&str],
) -> Option<FiniteF64> {
    if let Some(window) = sample
        .phase_windows
        .iter()
        .find(|w| candidate_ids.contains(&w.id.as_str()))
    {
        return ns_to_ms(window.mean_wall_time_ns);
    }
    sample
        .phases
        .iter()
        .find(|p| candidate_ids.contains(&p.id.as_str()))
        .and_then(|p| ns_to_ms(p.wall_time_ns))
}

fn extract_stage_timings(sample: &SolverProfileStepSampleResource) -> Option<StageTimingsMs> {
    let per_step_total_ns = if sample.profiled_step_total_ns > 0 {
        Some(sample.profiled_step_total_ns / sample.span_step_count.max(1))
    } else if sample.total_ns > 0 {
        Some(sample.total_ns)
    } else {
        None
    };

    let timings = StageTimingsMs {
        total_step_ms: per_step_total_ns.and_then(ns_to_ms),
        exchange_ms: phase_duration_ms(sample, &["exchange"]),
        demag_ms: phase_duration_ms(sample, &["demag_total", "demag"]),
        local_fields_ms: phase_duration_ms(sample, &["local_terms", "local_fields"]),
        rhs_ms: phase_duration_ms(sample, &["rhs_total"]),
        // Never map `"rhs_total"` (`stats.rhs_wall_time_ns`) to `integrator_ms` (R16).
        integrator_ms: phase_duration_ms(sample, &["integrator"]),
        publish_ms: phase_duration_ms(sample, &["publisher_replace", "publish"]),
    };

    if timings.total_step_ms.is_some()
        || timings.exchange_ms.is_some()
        || timings.demag_ms.is_some()
        || timings.local_fields_ms.is_some()
        || timings.rhs_ms.is_some()
        || timings.integrator_ms.is_some()
        || timings.publish_ms.is_some()
    {
        Some(timings)
    } else {
        None
    }
}

/// Pure in-memory zero-clone projection of a borrowed `&SessionStateResponse`
/// into `fm_get_performance`'s `Observation`.
pub(crate) fn summarize_performance(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
) -> Observation {
    let profile = &snapshot.solver_profile;
    let profile_revision = DecimalU64::new(profile.revision);

    let Some(run_id) = bound.live_ref.run_id.as_deref() else {
        return Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::ProfilerWindow,
            profile_revision,
            vec![WarningCode::NoRun],
        );
    };

    let attempt_pin = bound
        .live_ref
        .attempt_id
        .as_deref()
        .zip(bound.live_ref.ownership_epoch.map(DecimalU64::value));
    let study_identity_present = has_study_attempt_identity(snapshot);
    let active_stage_info = active_stage_sequence_and_id(snapshot);
    let active_stage_seq = active_stage_info.as_ref().map(|(seq, _, _)| *seq);
    let active_non_terminal_stage = active_stage_info
        .as_ref()
        .filter(|(_, _, is_terminal)| !*is_terminal)
        .map(|(_, id, _)| id.as_str());

    let profiler_enabled = profile.config.enabled;

    // Locate the latest closed solver step window (excluding zero-step finalization records).
    let latest_closed_sample = profile
        .latest_samples
        .iter()
        .rev()
        .find(|sample| sample.span_step_count > 0);

    let verified_sample = latest_closed_sample.filter(|sample| {
        sample_proves_pinned_attempt(
            sample,
            run_id,
            attempt_pin,
            study_identity_present,
            active_stage_seq,
        ) || accepted_projection_proves_pinned_attempt(
            snapshot,
            sample,
            run_id,
            attempt_pin,
            active_stage_seq,
            active_non_terminal_stage,
        )
    });
    let has_unverified_solver_data = (latest_closed_sample.is_some()
        || profile.rates.solver_steps_per_second.is_some()
        || profile.rates.end_to_end_steps_per_second.is_some())
        && verified_sample.is_none();

    // Only emit solver-window measurements when the closed sample proves membership
    // in the pinned attempt. Keep each rate's own window metadata strictly separate.
    let (window_id, window_revision, window_step_range, solver_rate, end_to_end_rate, stage_timings_ms) =
        if let Some(sample) = verified_sample {
            let start_step = sample.span_first_step;
            let end_step = sample.span_last_step.max(start_step);
            let solver_rate = profile
                .rates
                .solver_steps_per_second
                .as_ref()
                .and_then(|m| convert_rate_metric(m, SCOPE_SOLVER_CLOSED_WINDOW))
                .or_else(|| {
                    rate_from_window(
                        sample.span_step_count,
                        sample.native_solver_wall_time_ns,
                        profile.revision,
                        SCOPE_SOLVER_CLOSED_WINDOW,
                    )
                });
            let end_to_end_rate = profile
                .rates
                .end_to_end_steps_per_second
                .as_ref()
                .and_then(|m| convert_rate_metric(m, SCOPE_END_TO_END_WINDOW))
                .or_else(|| {
                    rate_from_window(
                        sample.span_step_count,
                        sample.span_monotonic_wall_time_ns,
                        profile.revision,
                        SCOPE_END_TO_END_WINDOW,
                    )
                });
            (
                Some(format!("win-{}-{start_step}..{end_step}", profile.revision)),
                Some(profile_revision),
                Some(StepRange {
                    start_step: DecimalU64::new(start_step),
                    end_step: DecimalU64::new(end_step),
                }),
                solver_rate,
                end_to_end_rate,
                extract_stage_timings(sample),
            )
        } else {
            (None, None, None, None, None, None)
        };

    // Publisher window is strictly independent from the solver profile window (O10).
    let publish_rate = if live_publisher_proves_pinned_attempt(
        bound,
        snapshot,
        run_id,
        attempt_pin,
        study_identity_present,
        active_non_terminal_stage,
    ) {
        profile
            .rates
            .published_steps_per_second
            .as_ref()
            .and_then(|m| convert_rate_metric(m, SCOPE_PUBLISH_WINDOW))
            .or_else(|| {
                profile.live_publisher.as_ref().and_then(|lp| {
                    rate_from_window(
                        lp.successful_publish_step_count,
                        lp.successful_publish_window_wall_time_ns,
                        lp.successful_publish_source_revision,
                        SCOPE_PUBLISH_WINDOW,
                    )
                })
            })
    } else {
        None
    };

    let has_any_verified_measurement =
        verified_sample.is_some() || solver_rate.is_some() || end_to_end_rate.is_some() || publish_rate.is_some();

    if !has_any_verified_measurement {
        let mut warnings = Vec::new();
        if has_unverified_solver_data {
            push_unique_warning(&mut warnings, WarningCode::SourceUnverified);
        } else if !profiler_enabled {
            push_unique_warning(&mut warnings, WarningCode::ProfileDisabled);
        } else {
            push_unique_warning(&mut warnings, WarningCode::NoClosedWindow);
        }
        return Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::ProfilerWindow,
            profile_revision,
            warnings,
        );
    }

    let mut warnings = Vec::new();
    if !profiler_enabled {
        push_unique_warning(&mut warnings, WarningCode::ProfileDisabled);
    }
    if has_unverified_solver_data {
        push_unique_warning(&mut warnings, WarningCode::SourceUnverified);
    }
    if verified_sample.is_none()
        || solver_rate.is_none()
        || end_to_end_rate.is_none()
        || publish_rate.is_none()
    {
        push_unique_warning(&mut warnings, WarningCode::NoClosedWindow);
    }

    let availability = if warnings.is_empty() {
        Availability::Available
    } else {
        Availability::Partial
    };

    Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::ProfilerWindow,
        revision: profile_revision,
        availability,
        data: Some(ObservationData::Performance(PerformanceSummary {
            profiler_enabled,
            window_id,
            window_revision,
            window_step_range,
            solver_rate,
            end_to_end_rate,
            publish_rate,
            stage_timings_ms,
        })),
        warnings,
        truncated: false,
        next_cursor: None,
    }
}

/// Read `fm_get_performance` through an existing [`BoundRead`] under a brief
/// read lock (zero snapshot clone).
pub(crate) async fn performance(read: &BoundRead) -> Result<Observation, ReadError> {
    read.with_snapshot(&read.revision_set_for_run_attempt(), |snapshot| {
        Ok(summarize_performance(read, snapshot))
    })
    .await
}

/// Resolve the pinned session and project `PerformanceSummary` under a single
/// brief read lock (zero snapshot clone).
pub(crate) async fn get_performance(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    query: &PerformanceQuery,
) -> Result<Observation, ReadError> {
    query
        .expected
        .validate()
        .map_err(|_| ReadError::InvalidFilter)?;
    resolve_bound_and_project(state, grants, ctx, Some(&query.expected), |bound, snapshot| {
        Ok(summarize_performance(bound, snapshot))
    })
    .await
}
