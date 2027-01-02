//! Bounded, classified, inert `fm_get_diagnostics` projection for `observer.v1` (P07).
//!
//! Strictly reads borrowed in-memory state via `BoundRead::with_snapshot` /
//! `resolve_bound_and_project`. Never opens SQLite (`Workspace::open_default`),
//! never touches disk, never replays raw log payloads/paths/secrets/prompt text,
//! scans at most `MAX_DIAGNOSTICS_SCAN` (100) records, and emits only closed
//! allowlisted codes/categories with safe schema-valid parameter keys.

use std::collections::BTreeMap;
use std::sync::Arc;

use fullmag_application::agent_control::{
    Availability, DecimalU64, DiagnosticEntry, DiagnosticSeverity, DiagnosticSeverityFilter,
    DiagnosticsPage, DiagnosticsQuery, Observation, ObservationData, ObservationSource,
    ReadContext, ReadError, ReadQuery, SafeParamValue, WarningCode, DEFAULT_PAGE_LIMIT,
    MAX_DIAGNOSTICS_SCAN, MAX_PAGE_LIMIT,
};

use crate::agent_control::auth::GrantStore;
use crate::agent_control::context::{resolve_bound_and_project, BoundRead};
use crate::agent_control::session::is_safe_schema_key;
use crate::types::{AppState, EngineLogEntry, SessionStateResponse, StageLifecycleState};

/// Maximum UTF-8 byte prefix inspected per log entry so multi-megabyte log
/// entries are classified in O(1) time and memory without full allocations.
const MAX_LOG_INSPECT_BYTES: usize = 512;

/// Maximum UTF-8 byte prefix inspected for short tag fields (`source`/`phase_id`).
const MAX_TAG_INSPECT_BYTES: usize = 64;

enum LogLevelClass {
    Severity(DiagnosticSeverity),
    Informational,
    Unknown,
}

fn classify_log_level(raw: &str) -> LogLevelClass {
    let trimmed = raw.trim();
    if trimmed.len() > 32 {
        return LogLevelClass::Unknown;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "error" | "err" | "fatal" | "critical" => {
            LogLevelClass::Severity(DiagnosticSeverity::Error)
        }
        "warn" | "warning" => LogLevelClass::Severity(DiagnosticSeverity::Warning),
        "info" | "debug" | "trace" => LogLevelClass::Informational,
        _ => LogLevelClass::Unknown,
    }
}

fn severity_matches(severity: DiagnosticSeverity, filter: DiagnosticSeverityFilter) -> bool {
    match filter {
        DiagnosticSeverityFilter::All => true,
        DiagnosticSeverityFilter::Warning => severity == DiagnosticSeverity::Warning,
        DiagnosticSeverityFilter::Error => severity == DiagnosticSeverity::Error,
    }
}

fn bounded_ascii_lowercase_prefix(raw: &str, max_bytes: usize) -> String {
    let mut end = raw.len().min(max_bytes);
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    raw[..end].to_ascii_lowercase()
}

/// Extract a bounded base-10 `u64` parameter immediately following `key_eq`
/// at a token boundary (never copying arbitrary text).
fn extract_u64_param(haystack: &str, key_eq: &str) -> Option<u64> {
    let bytes = haystack.as_bytes();
    let mut offset = 0;
    while let Some(rel) = haystack[offset..].find(key_eq) {
        let pos = offset + rel;
        let boundary_ok = pos == 0
            || !(bytes[pos - 1].is_ascii_alphanumeric() || bytes[pos - 1] == b'_');
        if boundary_ok {
            let rest = &haystack[pos + key_eq.len()..];
            let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
            if (1..=20).contains(&digits_len) {
                if let Ok(parsed) = rest[..digits_len].parse::<u64>() {
                    return Some(parsed);
                }
            }
        }
        offset = pos.saturating_add(1);
        while offset < haystack.len() && !haystack.is_char_boundary(offset) {
            offset += 1;
        }
    }
    None
}

fn insert_safe_param(
    params: &mut BTreeMap<String, SafeParamValue>,
    key: &'static str,
    value: SafeParamValue,
) {
    if is_safe_schema_key(key) {
        params.insert(key.to_string(), value);
    }
}

/// Strictly closed allowlist classifier for `EngineLogEntry`.
///
/// Every returned `code`, `category`, `safe_params` key, and `SafeParamValue::Code`
/// is a static constant. ZERO bytes of raw message, source, phase, path, secret,
/// or stack trace text are ever copied into the returned `DiagnosticEntry`.
fn classify_engine_log_entry(
    entry: &EngineLogEntry,
    severity: DiagnosticSeverity,
) -> Option<DiagnosticEntry> {
    let msg = bounded_ascii_lowercase_prefix(&entry.message, MAX_LOG_INSPECT_BYTES);
    let src = entry
        .source
        .as_deref()
        .map(|s| bounded_ascii_lowercase_prefix(s, MAX_TAG_INSPECT_BYTES));

    let step = extract_u64_param(&msg, "step=").map(DecimalU64::new);
    let mut safe_params = BTreeMap::new();

    if msg.contains("max_steps") || msg.contains("step limit") {
        if let Some(max_steps) = extract_u64_param(&msg, "max_steps=") {
            insert_safe_param(
                &mut safe_params,
                "max_steps",
                SafeParamValue::Uint(DecimalU64::new(max_steps)),
            );
        }
        return Some(DiagnosticEntry {
            code: "solver_step_limit_reached".to_string(),
            category: "solver".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("max_pseudotime")
        || msg.contains("max_physical_time")
        || msg.contains("max_relaxation_time")
    {
        return Some(DiagnosticEntry {
            code: "solver_time_limit_reached".to_string(),
            category: "solver".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("numerical_stagnation")
        || msg.contains("stagnation")
        || msg.contains("failed to converge")
    {
        return Some(DiagnosticEntry {
            code: "solver_convergence_stagnated".to_string(),
            category: "solver".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("out of memory")
        || msg.contains("cuda oom")
        || msg.contains("cuda_error_out_of_memory")
        || (src.as_deref() == Some("gpu") && msg.contains("vram"))
    {
        return Some(DiagnosticEntry {
            code: "gpu_memory_pressure".to_string(),
            category: "gpu".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if (msg.contains("gpu reservation") || msg.contains("gpu lease"))
        && (msg.contains("conflict") || msg.contains("unavailable") || msg.contains("expired"))
    {
        return Some(DiagnosticEntry {
            code: "gpu_lease_contention".to_string(),
            category: "gpu".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("poisson")
        && (msg.contains("residual") || msg.contains("diverged") || msg.contains("not converged"))
    {
        return Some(DiagnosticEntry {
            code: "poisson_solver_warning".to_string(),
            category: "demag".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if (msg.contains("solver-profile") || msg.contains("profiler"))
        && msg.contains("persist")
        && msg.contains("fail")
    {
        return Some(DiagnosticEntry {
            code: "profiler_persistence_failed".to_string(),
            category: "profiler".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("publisher")
        && (msg.contains("backpressure")
            || msg.contains("coalesced")
            || msg.contains("lag")
            || msg.contains("dropped"))
    {
        return Some(DiagnosticEntry {
            code: "publisher_backpressure".to_string(),
            category: "publisher".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("mesh")
        && (msg.contains("degenerate")
            || msg.contains("inverted")
            || msg.contains("negative jacobian"))
    {
        return Some(DiagnosticEntry {
            code: "mesh_quality_warning".to_string(),
            category: "mesh".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    if msg.contains("native abi error")
        || msg.contains("backend_error")
        || msg.contains("backend execution failed")
    {
        return Some(DiagnosticEntry {
            code: "backend_execution_error".to_string(),
            category: "backend".to_string(),
            severity,
            step,
            safe_params,
        });
    }

    None
}

fn stop_reason_static_code(reason: fullmag_ir::StageStopReason) -> &'static str {
    match reason {
        fullmag_ir::StageStopReason::Torque => "torque",
        fullmag_ir::StageStopReason::Energy => "energy",
        fullmag_ir::StageStopReason::MaxSteps => "max_steps",
        fullmag_ir::StageStopReason::MaxPseudotime => "max_pseudotime",
        fullmag_ir::StageStopReason::MaxPhysicalTime => "max_physical_time",
        fullmag_ir::StageStopReason::UserCancelled => "user_cancelled",
        fullmag_ir::StageStopReason::BackendError => "backend_error",
        fullmag_ir::StageStopReason::Gradient => "gradient",
    }
}

/// Collect bounded typed in-memory diagnostic records from non-log state
/// (preparation failure, profiler persistence failure, execution fallback,
/// failed or limit-stopped stages) without ever replaying raw text.
fn collect_structured_diagnostics(snapshot: &SessionStateResponse) -> Vec<DiagnosticEntry> {
    let mut out = Vec::new();

    if snapshot
        .simulation_preparation
        .as_ref()
        .is_some_and(|prep| prep.failure.is_some())
    {
        out.push(DiagnosticEntry {
            code: "preparation_failed".to_string(),
            category: "preparation".to_string(),
            severity: DiagnosticSeverity::Error,
            step: None,
            safe_params: BTreeMap::new(),
        });
    }

    if snapshot.solver_profile.persistence_failed {
        out.push(DiagnosticEntry {
            code: "profiler_persistence_failed".to_string(),
            category: "profiler".to_string(),
            severity: DiagnosticSeverity::Warning,
            step: None,
            safe_params: BTreeMap::new(),
        });
    }

    if snapshot.session.resolved_fallback.is_some() {
        out.push(DiagnosticEntry {
            code: "execution_fallback_occurred".to_string(),
            category: "execution".to_string(),
            severity: DiagnosticSeverity::Warning,
            step: None,
            safe_params: BTreeMap::new(),
        });
    }

    if let Some(se) = snapshot.stage_execution.as_ref() {
        for (idx, record) in se.stages.iter().enumerate().rev() {
            if out.len() >= MAX_DIAGNOSTICS_SCAN as usize {
                break;
            }
            let step = record
                .completed_step
                .or(record.applied_step)
                .map(DecimalU64::new);
            let mut safe_params = BTreeMap::new();
            insert_safe_param(
                &mut safe_params,
                "stage_index",
                SafeParamValue::Uint(DecimalU64::new(idx as u64)),
            );

            match record.status {
                StageLifecycleState::Failed => {
                    if let Some(reason) = record.reason {
                        insert_safe_param(
                            &mut safe_params,
                            "stop_reason",
                            SafeParamValue::Code(stop_reason_static_code(reason).to_string()),
                        );
                    }
                    out.push(DiagnosticEntry {
                        code: "stage_failed".to_string(),
                        category: "solver".to_string(),
                        severity: DiagnosticSeverity::Error,
                        step,
                        safe_params,
                    });
                }
                StageLifecycleState::Cancelled => {
                    out.push(DiagnosticEntry {
                        code: "stage_cancelled".to_string(),
                        category: "solver".to_string(),
                        severity: DiagnosticSeverity::Warning,
                        step,
                        safe_params,
                    });
                }
                StageLifecycleState::Completed if !record.converged => {
                    if let Some(reason) = record.reason {
                        let (code, sev) = match reason {
                            fullmag_ir::StageStopReason::MaxSteps => {
                                ("solver_step_limit_reached", DiagnosticSeverity::Warning)
                            }
                            fullmag_ir::StageStopReason::MaxPseudotime
                            | fullmag_ir::StageStopReason::MaxPhysicalTime => {
                                ("solver_time_limit_reached", DiagnosticSeverity::Warning)
                            }
                            fullmag_ir::StageStopReason::BackendError => {
                                ("backend_execution_error", DiagnosticSeverity::Error)
                            }
                            _ => continue,
                        };
                        insert_safe_param(
                            &mut safe_params,
                            "stop_reason",
                            SafeParamValue::Code(stop_reason_static_code(reason).to_string()),
                        );
                        out.push(DiagnosticEntry {
                            code: code.to_string(),
                            category: "solver".to_string(),
                            severity: sev,
                            step,
                            safe_params,
                        });
                    }
                }
                _ => {}
            }
        }
    }

    out
}

/// Pure in-memory zero-clone projection of a borrowed `&SessionStateResponse`
/// into `fm_get_diagnostics`'s `Observation`.
pub(crate) fn summarize_diagnostics(
    bound: &BoundRead,
    snapshot: &SessionStateResponse,
    severity: DiagnosticSeverityFilter,
    limit: u8,
) -> Observation {
    let page_limit = usize::from(limit.clamp(1, MAX_PAGE_LIMIT));
    let scan_cap = MAX_DIAGNOSTICS_SCAN as usize;

    let structured = collect_structured_diagnostics(snapshot);
    let total_available = snapshot.engine_log.len().saturating_add(structured.len());
    let scan_truncated = total_available > scan_cap;

    let mut scanned_records: u32 = 0;
    let mut unclassified_count: u32 = 0;
    let mut entries: Vec<DiagnosticEntry> = Vec::with_capacity(page_limit);
    let mut page_truncated = false;

    // 1. Scan newest in-memory engine log records backwards up to MAX_DIAGNOSTICS_SCAN.
    for log_entry in snapshot.engine_log.iter().rev() {
        if (scanned_records as usize) >= scan_cap {
            break;
        }
        scanned_records = scanned_records.saturating_add(1);

        match classify_log_level(&log_entry.level) {
            LogLevelClass::Informational => {}
            LogLevelClass::Unknown => {
                if severity == DiagnosticSeverityFilter::All {
                    unclassified_count = unclassified_count.saturating_add(1);
                }
            }
            LogLevelClass::Severity(sev) => {
                if !severity_matches(sev, severity) {
                    continue;
                }
                match classify_engine_log_entry(log_entry, sev) {
                    Some(classified) => {
                        if entries.len() < page_limit {
                            entries.push(classified);
                        } else {
                            page_truncated = true;
                        }
                    }
                    None => {
                        unclassified_count = unclassified_count.saturating_add(1);
                    }
                }
            }
        }
    }

    // 2. Scan typed in-memory structured diagnostic signals within the same 100-record budget.
    for structured_entry in structured {
        if (scanned_records as usize) >= scan_cap {
            break;
        }
        scanned_records = scanned_records.saturating_add(1);
        if !severity_matches(structured_entry.severity, severity) {
            continue;
        }
        if entries.len() < page_limit {
            entries.push(structured_entry);
        } else {
            page_truncated = true;
        }
    }

    let mut warnings = Vec::new();
    if scan_truncated {
        warnings.push(WarningCode::DiagnosticsScanTruncated);
    }

    Observation {
        ref_pin: bound.live_ref.clone(),
        source: ObservationSource::SessionDiagnostics,
        revision: DecimalU64::new(snapshot.state_version),
        availability: Availability::Available,
        data: Some(ObservationData::Diagnostics(DiagnosticsPage {
            scanned_records,
            unclassified_count,
            entries,
        })),
        warnings,
        truncated: scan_truncated || page_truncated,
        next_cursor: None,
    }
}

/// Read `fm_get_diagnostics` through an existing [`BoundRead`] under a brief
/// read lock (zero snapshot clone).
pub(crate) async fn diagnostics(
    read: &BoundRead,
    severity: DiagnosticSeverityFilter,
    limit: Option<u8>,
) -> Result<Observation, ReadError> {
    let effective_limit = limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    if !(1..=MAX_PAGE_LIMIT).contains(&effective_limit) {
        return Err(ReadError::InvalidFilter);
    }
    read.with_snapshot(&read.revision_set_for_run_attempt(), |snapshot| {
        Ok(summarize_diagnostics(
            read,
            snapshot,
            severity,
            effective_limit,
        ))
    })
    .await
}

/// Resolve the pinned session and project `DiagnosticsPage` under a single
/// brief read lock (zero snapshot clone).
pub(crate) async fn get_diagnostics(
    state: &Arc<AppState>,
    grants: &Arc<GrantStore>,
    ctx: &ReadContext,
    query: &DiagnosticsQuery,
) -> Result<Observation, ReadError> {
    ReadQuery::GetDiagnostics(query.clone()).validate()?;
    let effective_limit = query.limit.unwrap_or(DEFAULT_PAGE_LIMIT);
    resolve_bound_and_project(state, grants, ctx, Some(&query.expected), |bound, snapshot| {
        Ok(summarize_diagnostics(
            bound,
            snapshot,
            query.severity,
            effective_limit,
        ))
    })
    .await
}
