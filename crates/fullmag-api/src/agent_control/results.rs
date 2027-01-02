//! Bounded, lineage-verified, inert `fm_get_results` projection for `observer.v1` (P07).
//!
//! Strictly reads borrowed in-memory state via `BoundRead::with_snapshot` /
//! `resolve_bound_and_project`. Never opens disk stores or scans artifact
//! directories, never admits `SolverProgress`/`LegacyUnclassified` rows as
//! physical scalars, never fabricates `0.0` for missing quantities, enforces
//! single-lineage provenance, caps scalars at `MAX_RESULT_SCALARS` (8), and
//! caps opaque stage result references at `MAX_RESULT_REFS` (25).

use std::fmt::Write as _;
use std::sync::Arc;

use fullmag_application::agent_control::{
    validate_domain_id, validate_sha256_hex, Availability, DecimalU64, FiniteF64, Observation,
    ObservationData, ObservationSource, QuantityValueStatus, ReadContext, ReadError, ReadQuery,
    ResultsQuery, ResultsSummary, ScalarObservation, ScalarQuantityEntry, StageResultRef,
    WarningCode, MAX_RESULT_REFS, MAX_RESULT_SCALARS,
};
use sha2::{Digest, Sha256};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{canonical_stage_id, resolve_bound_and_project, BoundRead};
use crate::types::{
    AppState, RuntimeLifecycleState, ScalarRow, SessionStateResponse, StageExecutionRecord,
    StageLifecycleState,
};

const DEFAULT_SCALAR_QUANTITIES: [&str; MAX_RESULT_SCALARS] = [
    "mx_mean",
    "my_mean",
    "mz_mean",
    "e_total",
    "e_ex",
    "e_demag",
    "max_torque_Apm",
    "max_dm_dt",
];

fn push_unique_warning(warnings: &mut Vec<WarningCode>, code: WarningCode) {
    if !warnings.contains(&code) {
        warnings.push(code);
    }
}

#[derive(Clone, Copy)]
struct ScalarCatalogEntry {
    unit: &'static str,
    metric_key: &'static str,
    canonical_catalog_id: Option<&'static str>,
    extract: fn(&ScalarRow) -> Option<f64>,
}

fn lookup_scalar_row_catalog(quantity_id: &str) -> Option<ScalarCatalogEntry> {
    match quantity_id {
        "mx_mean" | "mx" => Some(ScalarCatalogEntry {
            unit: "1",
            metric_key: "mx",
            canonical_catalog_id: None,
            extract: |r| Some(r.mx),
        }),
        "my_mean" | "my" => Some(ScalarCatalogEntry {
            unit: "1",
            metric_key: "my",
            canonical_catalog_id: None,
            extract: |r| Some(r.my),
        }),
        "mz_mean" | "mz" => Some(ScalarCatalogEntry {
            unit: "1",
            metric_key: "mz",
            canonical_catalog_id: None,
            extract: |r| Some(r.mz),
        }),
        "e_total" | "E_total" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_total",
            canonical_catalog_id: Some("E_total"),
            extract: |r| Some(r.e_total),
        }),
        "e_ex" | "E_ex" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_ex",
            canonical_catalog_id: Some("E_ex"),
            extract: |r| Some(r.e_ex),
        }),
        "e_demag" | "E_demag" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_demag",
            canonical_catalog_id: Some("E_demag"),
            extract: |r| Some(r.e_demag),
        }),
        "e_ext" | "E_ext" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_ext",
            canonical_catalog_id: Some("E_ext"),
            extract: |r| Some(r.e_ext),
        }),
        "e_ani" | "E_ani" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_ani",
            canonical_catalog_id: Some("E_ani"),
            extract: |r| Some(r.e_ani),
        }),
        "e_dmi" | "E_dmi" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_dmi",
            canonical_catalog_id: Some("E_dmi"),
            extract: |r| Some(r.e_dmi),
        }),
        "e_rotated_dmi" | "E_rotated_dmi" => Some(ScalarCatalogEntry {
            unit: "J",
            metric_key: "e_rotated_dmi",
            canonical_catalog_id: Some("E_rotated_dmi"),
            extract: |r| r.e_rotated_dmi,
        }),
        "max_torque_Apm" => Some(ScalarCatalogEntry {
            unit: "A/m",
            metric_key: "max_torque_Apm",
            canonical_catalog_id: None,
            extract: |r| Some(r.max_torque_Apm),
        }),
        "max_torque_T" => Some(ScalarCatalogEntry {
            unit: "T",
            metric_key: "max_torque_T",
            canonical_catalog_id: None,
            extract: |r| Some(r.max_torque_T),
        }),
        "max_dm_dt" => Some(ScalarCatalogEntry {
            unit: "1/s",
            metric_key: "max_dm_dt",
            canonical_catalog_id: None,
            extract: |r| Some(r.max_dm_dt),
        }),
        "max_h_eff" => Some(ScalarCatalogEntry {
            unit: "A/m",
            metric_key: "max_h_eff",
            canonical_catalog_id: None,
            extract: |r| Some(r.max_h_eff),
        }),
        "max_h_demag" => Some(ScalarCatalogEntry {
            unit: "A/m",
            metric_key: "max_h_demag",
            canonical_catalog_id: None,
            extract: |r| Some(r.max_h_demag),
        }),
        "solver_dt" => Some(ScalarCatalogEntry {
            unit: "s",
            metric_key: "solver_dt",
            canonical_catalog_id: None,
            extract: |r| Some(r.solver_dt),
        }),
        "pseudo_time_s" => Some(ScalarCatalogEntry {
            unit: "s",
            metric_key: "pseudo_time_s",
            canonical_catalog_id: None,
            extract: |r| r.pseudo_time_s,
        }),
        "active_runtime_s" => Some(ScalarCatalogEntry {
            unit: "s",
            metric_key: "active_runtime_s",
            canonical_catalog_id: None,
            extract: |r| r.active_runtime_s,
        }),
        "error_estimate" => Some(ScalarCatalogEntry {
            unit: "1",
            metric_key: "error_estimate",
            canonical_catalog_id: None,
            extract: |r| r.error_estimate,
        }),
        "max_error" => Some(ScalarCatalogEntry {
            unit: "1",
            metric_key: "max_error",
            canonical_catalog_id: None,
            extract: |r| r.max_error,
        }),
        "dt_suggested" => Some(ScalarCatalogEntry {
            unit: "s",
            metric_key: "dt_suggested",
            canonical_catalog_id: None,
            extract: |r| r.dt_suggested,
        }),
        _ => None,
    }
}

struct ResolvedQuantityRequest {
    quantity_id: String,
    unit: String,
    row_entry: Option<ScalarCatalogEntry>,
}

fn normalize_unit(unit: &str) -> String {
    let trimmed = unit.trim();
    if trimmed.is_empty() || trimmed == "dimensionless" {
        "1".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_requested_quantities(
    snapshot: &SessionStateResponse,
    requested: Option<&[String]>,
) -> Result<Vec<ResolvedQuantityRequest>, ReadError> {
    let raw_ids: Vec<String> = match requested {
        Some(ids) => {
            if ids.is_empty() || ids.len() > MAX_RESULT_SCALARS {
                return Err(ReadError::InvalidFilter);
            }
            let mut deduped = Vec::with_capacity(ids.len());
            for id in ids {
                validate_domain_id(id, "quantity_id").map_err(|_| ReadError::InvalidFilter)?;
                if !deduped.iter().any(|existing| existing == id) {
                    deduped.push(id.clone());
                }
            }
            deduped
        }
        None => DEFAULT_SCALAR_QUANTITIES
            .iter()
            .map(|id| (*id).to_string())
            .collect(),
    };

    let mut resolved = Vec::with_capacity(raw_ids.len());
    for qid in raw_ids {
        if let Some(entry) = lookup_scalar_row_catalog(&qid) {
            resolved.push(ResolvedQuantityRequest {
                quantity_id: qid,
                unit: entry.unit.to_string(),
                row_entry: Some(entry),
            });
            continue;
        }
        if let Some(spec) = fullmag_quantities::quantity_spec(&qid) {
            resolved.push(ResolvedQuantityRequest {
                quantity_id: qid,
                unit: normalize_unit(spec.unit),
                row_entry: None,
            });
            continue;
        }
        if let Some(desc) = snapshot.quantities.iter().find(|q| {
            q.id == qid || q.scalar_metric_key.as_deref() == Some(qid.as_str())
        }) {
            resolved.push(ResolvedQuantityRequest {
                quantity_id: qid,
                unit: normalize_unit(&desc.unit),
                row_entry: None,
            });
            continue;
        }
        return Err(ReadError::InvalidFilter);
    }

    Ok(resolved)
}

fn quantity_is_explicitly_unavailable(
    snapshot: &SessionStateResponse,
    req: &ResolvedQuantityRequest,
) -> bool {
    snapshot.quantities.iter().any(|desc| {
        if desc.available {
            return false;
        }
        desc.id == req.quantity_id
            || desc.scalar_metric_key.as_deref() == Some(req.quantity_id.as_str())
            || req.row_entry.is_some_and(|entry| {
                desc.scalar_metric_key.as_deref() == Some(entry.metric_key)
                    || entry
                        .canonical_catalog_id
                        .is_some_and(|cid| desc.id == cid)
            })
    })
}

fn row_quantity_is_unmeasured(row: &ScalarRow, req: &ResolvedQuantityRequest) -> bool {
    if row.unmeasured_scalars.is_empty() {
        return false;
    }
    if row.unmeasured_scalars.contains(&req.quantity_id) {
        return true;
    }
    req.row_entry.is_some_and(|entry| {
        row.unmeasured_scalars.contains(entry.metric_key)
            || entry
                .canonical_catalog_id
                .is_some_and(|cid| row.unmeasured_scalars.contains(cid))
    })
}

fn is_confirmed_terminal_run(snapshot: &SessionStateResponse) -> bool {
    let run_terminal = snapshot.run.as_ref().is_some_and(|run| {
        matches!(
            run.status.as_str(),
            "completed" | "failed" | "cancelled" | "stopped"
        )
    });
    if !run_terminal {
        return false;
    }
    snapshot.stage_execution.as_ref().is_none_or(|se| {
        matches!(
            se.runtime_state,
            RuntimeLifecycleState::Completed
                | RuntimeLifecycleState::Failed
                | RuntimeLifecycleState::Cancelled
        )
    })
}

fn active_non_terminal_stage_id(snapshot: &SessionStateResponse) -> Option<String> {
    let se = snapshot.stage_execution.as_ref()?;
    let idx = se.active_stage_index?;
    let record = se.stages.get(idx)?;
    if matches!(
        record.status,
        StageLifecycleState::Completed
            | StageLifecycleState::Cancelled
            | StageLifecycleState::Stopped
            | StageLifecycleState::Failed
            | StageLifecycleState::Skipped
    ) {
        return None;
    }
    Some(canonical_stage_id(record, idx))
}

enum ScalarLineageState<'a> {
    NoPhysicalRow,
    OtherStage,
    Verified {
        row: &'a ScalarRow,
        attempt_id: Option<String>,
        ownership_epoch: Option<DecimalU64>,
        stage_id: Option<String>,
    },
    Unverified {
        row: &'a ScalarRow,
    },
    Mismatched,
}

fn evaluate_scalar_lineage<'a>(
    bound: &BoundRead,
    snapshot: &'a SessionStateResponse,
    current_run_id: &str,
    requested_stage_id: Option<&str>,
) -> ScalarLineageState<'a> {
    // O(1) short-circuit via synchronized R10 physical-observation cache so long
    // LegacyUnclassified/SolverProgress buffers are never scanned under the read lock.
    if snapshot.physical_scalar_cache.is_some_and(|cache| {
        cache.observed_len == snapshot.scalar_rows.len()
            && cache.observed_revision == snapshot.scalar_revision
            && cache.physical_count == 0
    }) {
        return ScalarLineageState::NoPhysicalRow;
    }

    let Some(row) = snapshot
        .scalar_rows
        .iter()
        .rev()
        .find(|candidate| candidate.is_physical_observation())
    else {
        return ScalarLineageState::NoPhysicalRow;
    };

    if let Some(frame) = row.observation_frame.as_ref() {
        if frame.session_epoch != bound.live_ref.session_epoch || frame.source_step != row.step {
            return ScalarLineageState::Mismatched;
        }
    }

    let Some(source) = snapshot.latest_scalar_source.as_ref() else {
        if let Some(req_stage) = requested_stage_id {
            if bound.active_stage_id.as_deref() != Some(req_stage) {
                return ScalarLineageState::OtherStage;
            }
        }
        return ScalarLineageState::Unverified { row };
    };

    if let Some(ps) = source.public_source.as_ref() {
        if ps.session_id != bound.live_ref.session_id
            || ps.run_id != current_run_id
            || ps.request_scope_epoch != bound.live_ref.request_scope_epoch
            || ps.scalar_revision != snapshot.scalar_revision
            || ps.source_step != row.step
        {
            return ScalarLineageState::Mismatched;
        }
    }

    let active_stage = active_non_terminal_stage_id(snapshot);
    let expected_attempt = bound.live_ref.attempt_id.as_deref();
    let expected_epoch = bound.live_ref.ownership_epoch.map(DecimalU64::value);

    if let Some(acc) = source.accepted_live_identity.as_ref() {
        if acc.run_id != current_run_id
            || expected_attempt.is_some_and(|a| acc.attempt_id != a)
            || expected_epoch.is_some_and(|e| acc.ownership_epoch != e)
            || active_stage.as_deref().is_some_and(|st| acc.step_id != st)
        {
            return ScalarLineageState::Mismatched;
        }
    }

    if let Some(series) = source.series.as_ref() {
        if series.identity.run_id != current_run_id
            || series.row_revisions.len() != snapshot.scalar_rows.len()
            || expected_attempt.is_some_and(|a| series.identity.attempt_id != a)
            || expected_epoch.is_some_and(|e| series.identity.ownership_epoch != e)
            || active_stage
                .as_deref()
                .is_some_and(|st| series.identity.step_id != st)
        {
            return ScalarLineageState::Mismatched;
        }
    }

    let Some(_ps) = source.public_source.as_ref() else {
        if let Some(req_stage) = requested_stage_id {
            let unverified_stage = source
                .accepted_live_identity
                .as_ref()
                .map(|id| id.step_id.as_str())
                .or(bound.active_stage_id.as_deref());
            if unverified_stage != Some(req_stage) {
                return ScalarLineageState::OtherStage;
            }
        }
        return ScalarLineageState::Unverified { row };
    };

    if expected_attempt.is_some() {
        let proven_step_id = if let Some(acc) = source.accepted_live_identity.as_ref() {
            Some(acc.step_id.as_str())
        } else if is_confirmed_terminal_run(snapshot)
            && source.active_live_identity.is_none()
            && source.accepted_live_identity.is_none()
        {
            source.series.as_ref().map(|s| s.identity.step_id.as_str())
        } else {
            None
        };

        if let Some(step_id) = proven_step_id {
            if let Some(req_stage) = requested_stage_id {
                if step_id != req_stage {
                    return ScalarLineageState::OtherStage;
                }
            }
            let verified_stage_id = {
                let trimmed = step_id.trim();
                (!trimmed.is_empty() && validate_domain_id(trimmed, "stage_id").is_ok())
                    .then(|| trimmed.to_owned())
            };
            return ScalarLineageState::Verified {
                row,
                attempt_id: bound.live_ref.attempt_id.clone(),
                ownership_epoch: bound.live_ref.ownership_epoch,
                stage_id: verified_stage_id,
            };
        }
        return if source.series.is_some() {
            ScalarLineageState::Mismatched
        } else {
            ScalarLineageState::Unverified { row }
        };
    }

    // No attempt pinned on LiveRef: admit direct-runner scalar only when no
    // conflicting Study attempt/series metadata exists, and strictly honor
    // `requested_stage_id` against `bound.active_stage_id`.
    if source.active_live_identity.is_none()
        && source.accepted_live_identity.is_none()
        && source.series.is_none()
    {
        if let Some(req_stage) = requested_stage_id {
            if bound.active_stage_id.as_deref() != Some(req_stage) {
                return ScalarLineageState::OtherStage;
            }
        }
        ScalarLineageState::Verified {
            row,
            attempt_id: None,
            ownership_epoch: None,
            stage_id: bound.active_stage_id.clone(),
        }
    } else {
        ScalarLineageState::Mismatched
    }
}

fn opaque_stage_ref_id(
    session_id: &str,
    run_id: &str,
    stage_id: &str,
    kind: &str,
    raw_ref: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(session_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(run_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(stage_id.as_bytes());
    hasher.update(b"\0");
    hasher.update(kind.as_bytes());
    hasher.update(b"\0");
    hasher.update(raw_ref.as_bytes());
    let digest = hasher.finalize();

    let mut hex = String::with_capacity(24);
    for byte in &digest[..12] {
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("res-{kind}-{hex}")
}

fn safe_stage_id_for_ref(record: &StageExecutionRecord, index: usize) -> String {
    let candidate = canonical_stage_id(record, index);
    if validate_domain_id(&candidate, "stage_id").is_ok() {
        candidate
    } else {
        format!("stage-{index:03}")
    }
}

fn collect_stage_result_refs(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
    current_run_id: &str,
    requested_stage_id: Option<&str>,
) -> Result<(Vec<StageResultRef>, bool), ReadError> {
    let Some(stage_execution) = snapshot.stage_execution.as_ref() else {
        if requested_stage_id.is_some() {
            return Err(ReadError::InvalidFilter);
        }
        return Ok((Vec::new(), false));
    };

    let selected_stages: Vec<(usize, &StageExecutionRecord)> =
        if let Some(req_stage) = requested_stage_id {
            let Some(found) = stage_execution
                .stages
                .iter()
                .enumerate()
                .find(|(idx, record)| canonical_stage_id(record, *idx) == req_stage)
            else {
                return Err(ReadError::InvalidFilter);
            };
            vec![found]
        } else {
            stage_execution.stages.iter().enumerate().collect()
        };

    let mut refs = Vec::new();
    let mut truncated = false;

    'outer: for (idx, record) in selected_stages {
        let stage_id = safe_stage_id_for_ref(record, idx);
        let ref_availability = if record.status == StageLifecycleState::Completed {
            Availability::Available
        } else {
            Availability::Partial
        };

        let candidates = record
            .artifact_refs
            .iter()
            .map(|r| ("stage_artifact", r.as_str()))
            .chain(
                record
                    .checkpoint_ref
                    .as_deref()
                    .into_iter()
                    .map(|r| ("stage_checkpoint", r)),
            )
            .chain(
                record
                    .loaded_state_ref
                    .as_deref()
                    .into_iter()
                    .map(|r| ("loaded_state", r)),
            );

        for (kind, raw_ref) in candidates {
            let trimmed = raw_ref.trim();
            if trimmed.is_empty() {
                continue;
            }
            if refs.len() >= MAX_RESULT_REFS {
                truncated = true;
                break 'outer;
            }
            let content_sha256 = validate_sha256_hex(trimmed)
                .ok()
                .map(|()| trimmed.to_string());
            refs.push(StageResultRef {
                ref_id: opaque_stage_ref_id(
                    &bound.live_ref.session_id,
                    current_run_id,
                    &stage_id,
                    kind,
                    trimmed,
                ),
                stage_id: stage_id.clone(),
                kind: kind.to_string(),
                content_sha256,
                availability: ref_availability,
            });
        }
    }

    Ok((refs, truncated))
}

/// Pure in-memory zero-clone projection of a borrowed `&SessionStateResponse`
/// into `fm_get_results`'s `Observation`.
pub(crate) fn summarize_results(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
    stage_id: Option<&str>,
    quantity_ids: Option<&[String]>,
) -> Result<Observation, ReadError> {
    if let Some(sid) = stage_id {
        validate_domain_id(sid, "stage_id").map_err(|_| ReadError::InvalidFilter)?;
    }
    let requested_quantities = resolve_requested_quantities(snapshot, quantity_ids)?;

    let scalar_revision = DecimalU64::new(snapshot.scalar_revision);
    let Some(current_run_id) = bound.live_ref.run_id.as_deref() else {
        return Ok(Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::ScalarAndStageResults,
            scalar_revision,
            vec![WarningCode::NoRun],
        ));
    };

    let (stage_result_refs, refs_truncated) =
        collect_stage_result_refs(bound, snapshot, current_run_id, stage_id)?;

    let mut warnings = Vec::new();
    let mut has_missing_quantity = false;
    let mut verified_stage_id: Option<String> = None;

    let latest_scalar = match evaluate_scalar_lineage(bound, snapshot, current_run_id, stage_id) {
        ScalarLineageState::NoPhysicalRow | ScalarLineageState::OtherStage => {
            push_unique_warning(&mut warnings, WarningCode::QuantityUnavailable);
            None
        }
        ScalarLineageState::Mismatched => {
            push_unique_warning(&mut warnings, WarningCode::ScalarLineageMismatch);
            push_unique_warning(&mut warnings, WarningCode::SourceUnverified);
            None
        }
        ScalarLineageState::Unverified { row } => {
            push_unique_warning(&mut warnings, WarningCode::SourceUnverified);
            let quantities = requested_quantities
                .iter()
                .map(|req| ScalarQuantityEntry {
                    quantity_id: req.quantity_id.clone(),
                    unit: req.unit.clone(),
                    status: QuantityValueStatus::Unlinked,
                    value: None,
                })
                .collect();
            Some(ScalarObservation {
                run_id: current_run_id.to_string(),
                attempt_id: None,
                ownership_epoch: None,
                step: DecimalU64::new(row.step),
                time_seconds: FiniteF64::new(row.time).ok(),
                scalar_revision,
                quantities,
            })
        }
        ScalarLineageState::Verified {
            row,
            attempt_id,
            ownership_epoch,
            stage_id: proven_stage_id,
        } => {
            verified_stage_id = proven_stage_id;
            let mut quantities = Vec::with_capacity(requested_quantities.len());
            for req in &requested_quantities {
                if quantity_is_explicitly_unavailable(snapshot, req)
                    || row_quantity_is_unmeasured(row, req)
                {
                    has_missing_quantity = true;
                    quantities.push(ScalarQuantityEntry {
                        quantity_id: req.quantity_id.clone(),
                        unit: req.unit.clone(),
                        status: QuantityValueStatus::Missing,
                        value: None,
                    });
                    continue;
                }
                let finite_value = req
                    .row_entry
                    .and_then(|entry| (entry.extract)(row))
                    .and_then(|raw| FiniteF64::new(raw).ok());
                match finite_value {
                    Some(value) => quantities.push(ScalarQuantityEntry {
                        quantity_id: req.quantity_id.clone(),
                        unit: req.unit.clone(),
                        status: QuantityValueStatus::Verified,
                        value: Some(value),
                    }),
                    None => {
                        has_missing_quantity = true;
                        quantities.push(ScalarQuantityEntry {
                            quantity_id: req.quantity_id.clone(),
                            unit: req.unit.clone(),
                            status: QuantityValueStatus::Missing,
                            value: None,
                        });
                    }
                }
            }
            Some(ScalarObservation {
                run_id: current_run_id.to_string(),
                attempt_id,
                ownership_epoch,
                step: DecimalU64::new(row.step),
                time_seconds: FiniteF64::new(row.time).ok(),
                scalar_revision,
                quantities,
            })
        }
    };

    if has_missing_quantity {
        push_unique_warning(&mut warnings, WarningCode::QuantityUnavailable);
    }
    if refs_truncated {
        push_unique_warning(&mut warnings, WarningCode::ResultsRefsTruncated);
    }

    if latest_scalar.is_none() && stage_result_refs.is_empty() {
        if warnings.is_empty() {
            push_unique_warning(&mut warnings, WarningCode::QuantityUnavailable);
        }
        return Ok(Observation::unavailable(
            bound.live_ref.clone(),
            ObservationSource::ScalarAndStageResults,
            scalar_revision,
            warnings,
        ));
    }

    let any_non_verified_quantity = latest_scalar.as_ref().is_some_and(|obs| {
        obs.quantities
            .iter()
            .any(|q| q.status != QuantityValueStatus::Verified)
    });
    let availability = if latest_scalar.is_none()
        || has_missing_quantity
        || any_non_verified_quantity
        || warnings.contains(&WarningCode::SourceUnverified)
        || warnings.contains(&WarningCode::ScalarLineageMismatch)
    {
        Availability::Partial
    } else {
        Availability::Available
    };

    let summary_stage_id = stage_id
        .map(str::to_owned)
        .or(verified_stage_id)
        .or_else(|| bound.active_stage_id.clone());

    Ok(Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::ScalarAndStageResults,
        revision: scalar_revision,
        availability,
        data: Some(ObservationData::Results(ResultsSummary {
            stage_id: summary_stage_id,
            latest_scalar,
            stage_result_refs,
        })),
        warnings,
        truncated: refs_truncated,
        next_cursor: None,
    })
}

/// Read `fm_get_results` through an existing [`BoundRead`] under a brief
/// read lock (zero snapshot clone).
pub(crate) async fn results(
    read: &BoundRead,
    stage_id: Option<&str>,
    quantity_ids: Option<&[String]>,
) -> Result<Observation, ReadError> {
    if let Some(sid) = stage_id {
        validate_domain_id(sid, "stage_id").map_err(|_| ReadError::InvalidFilter)?;
    }
    if let Some(ids) = quantity_ids {
        if ids.is_empty() || ids.len() > MAX_RESULT_SCALARS {
            return Err(ReadError::InvalidFilter);
        }
        for id in ids {
            validate_domain_id(id, "quantity_id").map_err(|_| ReadError::InvalidFilter)?;
        }
    }
    read.with_snapshot(&read.revision_set_for_run_attempt(), |snapshot| {
        summarize_results(read, snapshot, stage_id, quantity_ids)
    })
    .await
}

/// Resolve the pinned session and project `ResultsSummary` under a single
/// brief read lock (zero snapshot clone).
pub(crate) async fn get_results(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    query: &ResultsQuery,
) -> Result<Observation, ReadError> {
    ReadQuery::GetResults(query.clone()).validate()?;
    resolve_bound_and_project(state, grants, ctx, Some(&query.expected), |bound, snapshot| {
        summarize_results(
            bound,
            snapshot,
            query.stage_id.as_deref(),
            query.quantity_ids.as_deref(),
        )
    })
    .await
}
