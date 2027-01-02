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
        "total_energy_plateau_range_J"
        | "total_energy_plateau_range_j"
        | "energy_plateau_range_j" => Some(StageMetricName::TotalEnergyPlateauRangeJ),
        "relaxation_time_s" => Some(StageMetricName::RelaxationTimeS),
        "steps" | "step" => Some(StageMetricName::Steps),
        "numerical_stagnation" => Some(StageMetricName::NumericalStagnation),
        // Verified FEM stopping metrics (`native_fem/runtime_info.rs:941` and
        // `live_accepted_projection.rs:2556,3116,3135`), all dimensionless (`"1"`).
        "representability_stationary" => Some(StageMetricName::RepresentabilityStationary),
        "max_residual_l2" => Some(StageMetricName::MaxResidualL2),
        "residual_relative_l2" => Some(StageMetricName::ResidualRelativeL2),
        "ksp_residual_norm" => Some(StageMetricName::KspResidualNorm),
        _ => None,
    }
}

enum ResolvedStageMetric {
    None,
    Verified(StageMetric),
    /// Stage carried a valid non-catalog stopping metric (or unnamed finite
    /// value) with `metric: None`; stage status is preserved as `Partial`
    /// with `WarningCode::MetricUnrepresented` and `metric: None`.
    Unrepresented,
}

fn resolve_stage_metric(record: &StageExecutionRecord) -> Result<ResolvedStageMetric, ReadError> {
    let value = match record.metric_value {
        Some(raw_value) => {
            Some(
                FiniteF64::new(raw_value).map_err(|_| ReadError::IntegrityMismatch {
                    diagnostic_id: "stage_metric_non_finite".to_string(),
                })?,
            )
        }
        None => None,
    };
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

    let raw_name = match record.metric_name.as_deref() {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                None
            } else {
                validate_domain_id(trimmed, "metric_name").map_err(|_| {
                    ReadError::IntegrityMismatch {
                        diagnostic_id: "stage_metric_name_invalid".to_string(),
                    }
                })?;
                Some(trimmed)
            }
        }
        None => None,
    };

    let from_kind = record.metric.map(StageMetricName::from);
    let from_name = raw_name.and_then(parse_exact_metric_name);

    let metric_name = match (from_kind, from_name, raw_name) {
        (Some(k), Some(n), _) => {
            if k == n {
                Some(k)
            } else if k == StageMetricName::NumericalStagnation
                && n == StageMetricName::RepresentabilityStationary
            {
                // Native FEM (`crates/fullmag-runner/src/native_fem/runtime_info.rs:922-943`)
                // emits `metric = NumericalStagnation` paired with
                // `metric_name = "representability_stationary"`.
                Some(StageMetricName::RepresentabilityStationary)
            } else {
                return Err(ReadError::IntegrityMismatch {
                    diagnostic_id: "stage_metric_name_mismatch".to_string(),
                });
            }
        }
        // Typed `StageMetricKind` paired with an unrecognized `metric_name`
        // fails closed so incompatible units can never be silently relabeled.
        (Some(_), None, Some(_)) => {
            return Err(ReadError::IntegrityMismatch {
                diagnostic_id: "stage_metric_name_unknown".to_string(),
            });
        }
        (Some(k), None, None) => Some(k),
        (None, Some(n), _) => Some(n),
        // Valid non-catalog stopping metric (e.g. `relative_llg_residual`,
        // `floquet_hill_max_backward_error`, `mtj_breakdown_ratio`) emitted
        // without a typed `StageMetricKind`: preserve stage status as Partial
        // with `WarningCode::MetricUnrepresented` instead of failing closed.
        (None, None, Some(_)) => return Ok(ResolvedStageMetric::Unrepresented),
        (None, None, None) => {
            if value.is_some() {
                return Ok(ResolvedStageMetric::Unrepresented);
            }
            None
        }
    };

    let (Some(name), Some(value)) = (metric_name, value) else {
        return Ok(ResolvedStageMetric::None);
    };

    Ok(ResolvedStageMetric::Verified(StageMetric::new(
        name, value, threshold,
    )))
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
                | StageStopReasonCode::Gradient
        )
    );
    if record.converged
        && (non_convergent_reason || record.status != StageLifecycleState::Completed)
    {
        return Err(ReadError::IntegrityMismatch {
            diagnostic_id: "stage_convergence_contradicts_stop_reason".to_string(),
        });
    }

    let (metric, metric_unrepresented) = match resolve_stage_metric(record)? {
        ResolvedStageMetric::None => (None, false),
        ResolvedStageMetric::Verified(metric) => (Some(metric), false),
        ResolvedStageMetric::Unrepresented => (None, true),
    };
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
    if metric_unrepresented {
        warnings.push(WarningCode::MetricUnrepresented);
    }
    let availability = if metric_unrepresented {
        Availability::Partial
    } else {
        Availability::Available
    };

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
        availability,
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::agent_control::auth::{ApprovedBinding, Secret};
    use crate::agent_control::context::resolve_bound;
    use crate::router_v2::middleware::version;
    use crate::types::{RunManifest, RuntimeLifecycleState, StageExecutionState};
    use fullmag_application::agent_control::{
        ObserverPermission, PrincipalId, SessionPin, OBSERVER_AUDIENCE,
    };
    use fullmag_ir::{StageCompletionIR, StageMetricKind, StageStopReason};
    use serde_json::json;
    use sha2::{Digest, Sha256};

    #[inline(never)]
    fn clone_snapshot_box(snapshot: &SessionStateResponse) -> Box<SessionStateResponse> {
        Box::new(snapshot.clone())
    }

    #[inline(never)]
    fn store_snapshot_box(
        slot: &mut Option<SessionStateResponse>,
        snapshot: Box<SessionStateResponse>,
    ) {
        *slot = Some(*snapshot);
    }

    async fn setup_solver_session(
        session_id: &str,
        stages: Vec<StageExecutionRecord>,
        active_stage_index: Option<usize>,
    ) -> (Arc<AppState>, Arc<GrantStore>, ReadContext, LiveRef) {
        let state = crate::router_v2::tests::test_app_state();
        let mut gw = [0u8; 32];
        gw.copy_from_slice(&Sha256::digest(b"gw-r15-solver"));
        let grants = Arc::new(GrantStore::new_observer(version::instance_id(), gw));

        let template = crate::router_v2::tests::test_app_state_with_live_session().await;
        let mut snapshot = {
            let guard = template.bound_session.current_live_state.read().await;
            clone_snapshot_box(guard.as_ref().expect("template snapshot"))
        };
        snapshot.session.session_id = session_id.to_string();
        snapshot.session.status = "completed".to_string();
        snapshot.latest_scalar_source = None;
        snapshot.clear_scalar_rows_with_cache();
        snapshot.run = Some(RunManifest {
            run_id: "run-fem-r15".to_string(),
            session_id: session_id.to_string(),
            status: "completed".to_string(),
            total_steps: 500,
            final_time: None,
            final_e_ex: None,
            final_e_demag: None,
            final_e_ext: None,
            final_e_ani: None,
            final_e_dmi: None,
            final_e_rotated_dmi: None,
            final_e_total: None,
            artifact_dir: "/secret/artifacts".to_string(),
        });
        let stage_statuses: Vec<StageLifecycleState> = stages.iter().map(|s| s.status).collect();
        let completed_stage_indexes: Vec<usize> = stages
            .iter()
            .enumerate()
            .filter_map(|(i, s)| (s.status == StageLifecycleState::Completed).then_some(i))
            .collect();
        snapshot.stage_execution_revision = 77;
        snapshot.stage_execution = Some(StageExecutionState {
            total_stages: stages.len(),
            completed_stage_indexes,
            stages,
            stage_statuses,
            active_stage_index,
            active_stage_kind: None,
            runtime_state: RuntimeLifecycleState::Completed,
        });

        let ctx = state.new_live_session_context(64, 1_700_000_000_000);
        let epoch_counter = state
            .allocate_live_session_epoch_at_least(1)
            .expect("allocate live session epoch");
        ctx.current_live_session_epoch
            .store(epoch_counter, Ordering::Release);
        let session_epoch =
            crate::router_v2::handlers::sessions::current_live_session_epoch(&snapshot);
        let request_scope_epoch = format!("{}:{epoch_counter}", state.request_scope_instance_id);
        {
            let mut guard = ctx.current_live_state.write().await;
            store_snapshot_box(&mut guard, snapshot);
        }
        state.register_or_rekey_live_session(None, session_id.to_string(), ctx, true);

        let pin = SessionPin {
            api_instance_id: version::instance_id().to_string(),
            session_id: session_id.to_string(),
            session_epoch,
            request_scope_epoch,
        };
        let permissions: BTreeSet<ObserverPermission> =
            ObserverPermission::ALL.into_iter().collect();
        let issued = grants
            .issue(ApprovedBinding {
                principal_id: PrincipalId::parse("codex-r15").unwrap(),
                audience: OBSERVER_AUDIENCE.to_string(),
                session_pin: pin,
                permissions,
                ttl: Duration::from_secs(900),
            })
            .expect("issue grant");
        let raw = issued.bearer_token.expose_str().unwrap().as_bytes().to_vec();
        let read_ctx = grants
            .authorize(&Secret::new(raw), "req-r15".to_string(), Instant::now())
            .expect("authorize grant");
        let bound = resolve_bound(&state, &grants, &read_ctx, None)
            .await
            .expect("initial bind");
        (state, grants, read_ctx, bound.live_ref)
    }

    fn record_from_completion(
        stage_id: &str,
        kind: &str,
        step: u64,
        time_s: f64,
        completion: &StageCompletionIR,
    ) -> StageExecutionRecord {
        // Mirrors `live_accepted_projection.rs:2443-2450` copying `StageCompletionIR`
        // directly onto `StageExecutionRecord`.
        let mut record: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": stage_id,
            "kind": kind,
            "status": completion.status,
            "completed_step": step,
            "applied_step": step,
            "applied_time_seconds": time_s,
        }))
        .expect("base StageExecutionRecord");
        record.reason = completion.reason;
        record.converged = completion.converged;
        record.metric = completion.metric;
        record.metric_name = completion.metric_name.clone();
        record.metric_value = completion.metric_value;
        record.threshold = completion.threshold;
        record
    }

    /// R15: Native FEM `representability_stationary` (`native_fem/runtime_info.rs:922-943`)
    /// and modal residual metrics (`live_accepted_projection.rs:2556,3116,3135`)
    /// project cleanly with pinned dimensionless unit `"1"`, and runner aliases
    /// (`"step"`, `"energy_plateau_range_j"`) map cleanly.
    #[tokio::test]
    async fn fem_and_modal_stopping_metrics_project_cleanly() {
        // 1. Exact native FEM representability_stationary completion shape
        //    validated through the real `accepted_field_materialization_worker::validate_completion`.
        let fem_stationary = StageCompletionIR {
            status: "completed".to_string(),
            converged: false,
            reason: Some(StageStopReason::Gradient),
            metric: Some(StageMetricKind::NumericalStagnation),
            metric_name: Some("representability_stationary".to_string()),
            metric_value: Some(1.25e-11),
            threshold: Some(1.0e-12),
        };
        crate::accepted_field_materialization_worker::validate_completion(&fem_stationary)
            .expect("real completion validator accepts native FEM representability_stationary");
        let fem_stationary_no_val = StageCompletionIR {
            metric_value: None,
            threshold: None,
            ..fem_stationary.clone()
        };
        crate::accepted_field_materialization_worker::validate_completion(&fem_stationary_no_val)
            .expect("real completion validator accepts metric-less representability_stationary");

        // 2. Exact modal solver completion & live progress shapes (`metric: None`).
        let modal_done: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "modal-1",
            "kind": "eigenmodes",
            "status": "completed",
            "converged": true,
            "metric_name": "max_residual_l2",
            "metric_value": 4.2e-9,
            "threshold": 1.0e-6
        }))
        .expect("modal max_residual_l2");
        let modal_iter: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "modal-iter",
            "kind": "eigenmodes",
            "status": "running",
            "converged": false,
            "metric_name": "residual_relative_l2",
            "metric_value": 2.5e-5
        }))
        .expect("modal residual_relative_l2");
        let modal_ksp: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "modal-ksp",
            "kind": "eigenmodes",
            "status": "running",
            "converged": false,
            "metric_name": "ksp_residual_norm",
            "metric_value": 8.1e-11
        }))
        .expect("modal ksp_residual_norm");

        // 3. Verified runner aliases: `"step"` and `"energy_plateau_range_j"`.
        let step_alias: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "budget-step",
            "kind": "relax",
            "status": "completed",
            "completed_step": 500,
            "reason": "max_steps",
            "converged": false,
            "metric": "steps",
            "metric_name": "step",
            "metric_value": 500.0,
            "threshold": 500.0
        }))
        .expect("step alias");
        let energy_alias: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "energy-alias",
            "kind": "relax",
            "status": "completed",
            "completed_step": 220,
            "reason": "energy",
            "converged": true,
            "metric": "total_energy_plateau_range_j",
            "metric_name": "energy_plateau_range_j",
            "metric_value": 1.0e-23,
            "threshold": 1.0e-21
        }))
        .expect("energy alias");

        let (state, grants, read_ctx, live_ref) = setup_solver_session(
            "sess-r15-fem",
            vec![
                record_from_completion("fem-stat", "relax", 310, 4.5e-10, &fem_stationary),
                record_from_completion(
                    "fem-stat-empty",
                    "relax",
                    311,
                    4.6e-10,
                    &fem_stationary_no_val,
                ),
                modal_done,
                modal_iter,
                modal_ksp,
                step_alias,
                energy_alias,
            ],
            Some(0),
        )
        .await;

        let obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("fem-stat"))
            .await
            .expect("fem-stat");
        assert_eq!(obs.availability, Availability::Available);
        assert!(obs.warnings.is_empty());
        let Some(ObservationData::SolverStatus(s)) = obs.data else {
            panic!("expected SolverStatus");
        };
        assert_eq!(s.status, "completed");
        assert!(!s.converged);
        assert_eq!(s.reason, Some(StageStopReasonCode::Gradient));
        let metric = s.metric.expect("representability_stationary metric");
        assert_eq!(metric.name, StageMetricName::RepresentabilityStationary);
        assert_eq!(metric.unit, "1");
        assert!((metric.value.value() - 1.25e-11).abs() < 1e-20);
        assert!((metric.threshold.unwrap().value() - 1.0e-12).abs() < 1e-20);

        let obs_empty = get_solver_status(
            &state,
            &grants,
            &read_ctx,
            &live_ref,
            Some("fem-stat-empty"),
        )
        .await
        .expect("fem-stat-empty");
        assert_eq!(obs_empty.availability, Availability::Available);
        assert!(obs_empty.warnings.is_empty());
        let Some(ObservationData::SolverStatus(s_empty)) = obs_empty.data else {
            panic!("expected SolverStatus");
        };
        assert!(s_empty.metric.is_none());

        for (stage_id, expected_name, expected_unit, expected_converged) in [
            ("modal-1", StageMetricName::MaxResidualL2, "1", true),
            ("modal-iter", StageMetricName::ResidualRelativeL2, "1", false),
            ("modal-ksp", StageMetricName::KspResidualNorm, "1", false),
            ("budget-step", StageMetricName::Steps, "1", false),
            (
                "energy-alias",
                StageMetricName::TotalEnergyPlateauRangeJ,
                "J",
                true,
            ),
        ] {
            let o = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some(stage_id))
                .await
                .expect(stage_id);
            assert_eq!(o.availability, Availability::Available, "stage {stage_id}");
            assert!(o.warnings.is_empty(), "stage {stage_id} warnings");
            let Some(ObservationData::SolverStatus(summary)) = o.data else {
                panic!("expected SolverStatus for {stage_id}");
            };
            assert_eq!(summary.converged, expected_converged, "stage {stage_id}");
            let m = summary.metric.expect("metric present");
            assert_eq!(m.name, expected_name, "stage {stage_id}");
            assert_eq!(m.unit, expected_unit, "stage {stage_id}");
        }
    }

    /// R15: Valid non-catalog stopping metrics emitted without a typed
    /// `StageMetricKind` (e.g. Floquet/driven-FRC/MTJ residuals) preserve ALL
    /// stage status fields as `Availability::Partial` with
    /// `WarningCode::MetricUnrepresented` and `metric: None`, instead of
    /// failing with `IntegrityMismatch`.
    #[tokio::test]
    async fn unrepresented_non_catalog_metric_preserves_stage_as_partial() {
        let floquet: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "floquet-1",
            "kind": "floquet_stability",
            "status": "completed",
            "completed_step": 42,
            "applied_time_seconds": 2.5e-9,
            "converged": true,
            "metric_name": "floquet_hill_max_backward_error",
            "metric_value": 3.1e-10,
            "threshold": 1.0e-8
        }))
        .expect("floquet stage");
        let llg_res: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "orbit-1",
            "kind": "driven_frc",
            "status": "completed",
            "completed_step": 99,
            "applied_time_seconds": 5.0e-9,
            "reason": "max_steps",
            "converged": false,
            "metric_name": "relative_llg_residual",
            "metric_value": 1.4e-4,
            "threshold": 1.0e-6
        }))
        .expect("relative_llg_residual stage");
        // Real runner frozen-domain completion accepted by `validate_completion`
        // (`accepted_field_materialization_worker.rs:1308-1310`): retains
        // `converged=true` without inventing a torque proof.
        let all_frozen = StageCompletionIR {
            status: "completed".to_string(),
            converged: true,
            reason: None,
            metric: None,
            metric_name: Some("all_active_dofs_frozen_relaxation".to_string()),
            metric_value: Some(0.0),
            threshold: None,
        };
        crate::accepted_field_materialization_worker::validate_completion(&all_frozen)
            .expect("real completion validator accepts all_active_dofs_frozen_relaxation");
        let frozen_record =
            record_from_completion("frozen-1", "relax", 0, 0.0, &all_frozen);

        let (state, grants, read_ctx, live_ref) = setup_solver_session(
            "sess-r15-partial",
            vec![floquet, llg_res, frozen_record],
            Some(0),
        )
        .await;

        let obs = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("floquet-1"))
            .await
            .expect("floquet partial");
        assert_eq!(obs.availability, Availability::Partial);
        assert_eq!(obs.warnings, vec![WarningCode::MetricUnrepresented]);
        let Some(ObservationData::SolverStatus(s)) = obs.data else {
            panic!("expected SolverStatus");
        };
        assert_eq!(s.stage_id, "floquet-1");
        assert_eq!(s.stage_kind.as_deref(), Some("floquet_stability"));
        assert_eq!(s.status, "completed");
        assert!(s.converged);
        assert_eq!(s.step, Some(DecimalU64::new(42)));
        assert!((s.solver_time_seconds.unwrap().value() - 2.5e-9).abs() < 1e-18);
        assert!(s.metric.is_none());
        assert_eq!(s.available_stage_ids, vec!["floquet-1", "orbit-1", "frozen-1"]);

        let obs2 = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("orbit-1"))
            .await
            .expect("orbit partial");
        assert_eq!(obs2.availability, Availability::Partial);
        assert_eq!(obs2.warnings, vec![WarningCode::MetricUnrepresented]);
        let Some(ObservationData::SolverStatus(s2)) = obs2.data else {
            panic!("expected SolverStatus");
        };
        assert!(!s2.converged);
        assert_eq!(s2.reason, Some(StageStopReasonCode::MaxSteps));
        assert!(s2.metric.is_none());

        let obs3 = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some("frozen-1"))
            .await
            .expect("all_active_dofs_frozen_relaxation partial");
        assert_eq!(obs3.availability, Availability::Partial);
        assert_eq!(obs3.warnings, vec![WarningCode::MetricUnrepresented]);
        let Some(ObservationData::SolverStatus(s3)) = obs3.data else {
            panic!("expected SolverStatus");
        };
        assert!(s3.converged);
        assert_eq!(s3.reason, None);
        assert!(s3.metric.is_none());
    }

    /// R15: Contradictory typed metrics, unknown names paired with a typed
    /// `StageMetricKind`, non-finite numbers, and control-char metric names
    /// STILL fail closed with `IntegrityMismatch`.
    #[tokio::test]
    async fn contradictory_or_corrupt_stage_metrics_fail_closed() {
        let mut cross_unit: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-cross-unit",
            "status": "completed",
            "converged": false,
            "metric": "max_torque_apm",
            "metric_name": "max_torque_T",
            "metric_value": 1.0e-3
        }))
        .unwrap();
        let typed_unknown: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-typed-unknown",
            "status": "completed",
            "converged": false,
            "metric": "max_torque_apm",
            "metric_name": "other",
            "metric_value": 1.0e-3
        }))
        .unwrap();
        let typed_wrong_fem: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-typed-fem",
            "status": "completed",
            "converged": false,
            "metric": "max_torque_apm",
            "metric_name": "representability_stationary",
            "metric_value": 1.0e-3
        }))
        .unwrap();
        let mut non_finite_unrepresented: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-nan",
            "status": "completed",
            "converged": false,
            "metric_name": "relative_llg_residual"
        }))
        .unwrap();
        non_finite_unrepresented.metric_value = Some(f64::NAN);
        let control_char_name: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-ctrl",
            "status": "completed",
            "converged": false,
            "metric_name": "bad\nmetric",
            "metric_value": 1.0
        }))
        .unwrap();

        let mut non_finite_threshold = cross_unit.clone();
        non_finite_threshold.stage_id = Some("bad-thr".to_string());
        non_finite_threshold.metric_name = Some("max_torque_apm".to_string());
        non_finite_threshold.threshold = Some(f64::INFINITY);
        cross_unit.threshold = Some(1.0e-4);

        let gradient_converged: StageExecutionRecord = serde_json::from_value(json!({
            "stage_id": "bad-grad-conv",
            "status": "completed",
            "reason": "gradient",
            "converged": true,
            "metric": "numerical_stagnation",
            "metric_name": "representability_stationary",
            "metric_value": 1.0e-11,
            "threshold": 1.0e-12
        }))
        .unwrap();

        let (state, grants, read_ctx, live_ref) = setup_solver_session(
            "sess-r15-fail",
            vec![
                cross_unit,
                typed_unknown,
                typed_wrong_fem,
                non_finite_unrepresented,
                control_char_name,
                non_finite_threshold,
                gradient_converged,
            ],
            None,
        )
        .await;

        for (stage_id, expected_diag) in [
            ("bad-cross-unit", "stage_metric_name_mismatch"),
            ("bad-typed-unknown", "stage_metric_name_unknown"),
            ("bad-typed-fem", "stage_metric_name_mismatch"),
            ("bad-nan", "stage_metric_non_finite"),
            ("bad-ctrl", "stage_metric_name_invalid"),
            ("bad-thr", "stage_threshold_non_finite"),
            ("bad-grad-conv", "stage_convergence_contradicts_stop_reason"),
        ] {
            let err = get_solver_status(&state, &grants, &read_ctx, &live_ref, Some(stage_id))
                .await
                .unwrap_err();
            match err {
                ReadError::IntegrityMismatch { diagnostic_id } => {
                    assert_eq!(diagnostic_id, expected_diag, "stage {stage_id}");
                }
                other => panic!("expected IntegrityMismatch for {stage_id}, got {other:?}"),
            }
        }
    }
}
