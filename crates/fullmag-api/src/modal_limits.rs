//! Accepted modal budget boundaries. The native solver's capacity checks remain authoritative.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use fullmag_application::{
    ModalEigenManifestV2, TaskClaim, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
};
use fullmag_runtime_control::StudyOutputPayload;
use fullmag_session::SessionStore;
use serde_json::Value;

use crate::resource_limit_approval::{
    emit_limit_warnings, record_or_reuse_limit_approval, wait_for_worker_limit_approval,
    workspace_limit_database, LimitApprovalPhase, LimitApprovalRequest, LimitApprovalStatus,
};
use crate::resource_limits::{LimitId, LimitWarning, LimitsPolicy};

type StorageDemand = (PathBuf, u64);

pub(super) fn preflight(
    store: &SessionStore,
    claim: &TaskClaim,
    session_id: &str,
    prepared: &super::adapter::PreparedModalExecution,
    storage: &[StorageDemand],
    captured_source_bytes: Option<u64>,
    interrupted: Option<&AtomicBool>,
) -> Result<bool> {
    wait_for_worker_limit_approval(store, claim, session_id, interrupted, |policy| {
        let mut warnings = preflight_warnings(policy, prepared, storage)?;
        warnings.extend(policy.maximum_warning(
            LimitId::SavedModalFields,
            prepared.estimated_saved_mode_fields,
            None,
        ));
        warnings.extend(policy.maximum_warning(
            LimitId::ModalHostRamBytes,
            claim.lease.budget.memory_bytes,
            None,
        ));
        // The native cuDSS check measures live availability and factorization peak.
        if prepared.resolved_device() == "gpu" {
            warnings.extend(policy.maximum_warning(
                LimitId::ModalGpuReservationBytes,
                claim.lease.budget.gpu_memory_bytes,
                None,
            ));
        }
        if let Some(bytes) = captured_source_bytes {
            warnings.extend(policy.maximum_warning(LimitId::SourceCaptureBytes, bytes, None));
        }
        Ok(warnings)
    })
}

fn preflight_warnings(
    policy: &LimitsPolicy,
    prepared: &super::adapter::PreparedModalExecution,
    storage: &[StorageDemand],
) -> Result<Vec<LimitWarning>> {
    let mut least_remaining = None;
    for (filesystem, planned_write) in storage {
        let available =
            fullmag_runtime_control::local_resources::available_storage_bytes(filesystem)
                .with_context(|| {
                    format!(
                        "measure FEM modal attempt storage at {}",
                        filesystem.display()
                    )
                })?;
        let Some(remaining) = available.checked_sub(*planned_write) else {
            bail!(
                "fem_modal_storage_capacity_exceeded: {} has {available} bytes available and needs {planned_write} bytes for the estimated write",
                filesystem.display(),
            );
        };
        if least_remaining
            .as_ref()
            .is_none_or(|(smallest, _)| remaining < *smallest)
        {
            least_remaining = Some((
                remaining,
                policy.disk_reserve_warning(
                    *planned_write,
                    available,
                    prepared.estimated_generation_bytes,
                ),
            ));
        }
    }
    let disk = least_remaining.and_then(|(_, warning)| warning);
    let output = policy.maximum_warning(
        LimitId::ModalArtifactBytes,
        prepared.estimated_generation_bytes,
        None,
    );
    Ok(output.into_iter().chain(disk).collect())
}

/// The native generation has been committed and the CAS manifest is already
/// pinned. The accepted result completes normally while an over-budget
/// publication notice remains reviewable with the exact generation identity.
pub(super) fn record_publication(
    store: &SessionStore,
    claim: &TaskClaim,
    session_id: &str,
    output: &StudyOutputPayload,
    elapsed: Option<Duration>,
) -> Result<()> {
    let manifest = fullmag_application::decode_modal_eigen_manifest_v2(&output.bytes)?;
    let path = workspace_limit_database(store)?;
    let policy = LimitsPolicy::load(&path)?;
    let mut warnings: Vec<_> = [
        policy.maximum_warning(LimitId::ModalArtifactBytes, manifest.logical_bytes, None),
        elapsed.and_then(|duration| {
            policy.maximum_warning(LimitId::OperationElapsedSeconds, duration.as_secs(), None)
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    if policy
        .entry(LimitId::CudssPeakVramBytes)
        .current_value
        .is_some()
    {
        match read_cudss_symbolic_peak(store, &manifest) {
            Ok(Some(peak)) => warnings.extend(policy.maximum_warning(
                LimitId::CudssPeakVramBytes,
                peak.estimated_bytes,
                Some(peak.hard_capacity_bytes),
            )),
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "could not read modal cuDSS symbolic memory"),
        }
    }
    if warnings.is_empty() {
        return Ok(());
    }

    emit_limit_warnings(&warnings);
    let approval = record_or_reuse_limit_approval(
        &path,
        LimitApprovalRequest {
            session_id: session_id.to_owned(),
            claim: claim.identity(),
            phase: LimitApprovalPhase::Publication,
            generation_id: Some(manifest.generation_id),
            policy_revision: policy.revision,
            warnings,
            result_preserved: Some(true),
        },
    )?;
    if approval.status == LimitApprovalStatus::AwaitingLimitConfirmation {
        eprintln!("WARN completed modal generation is retained. Review limit approval {} in Control Room.", approval.id);
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct CudssPeak {
    estimated_bytes: u64,
    hard_capacity_bytes: u64,
}

fn read_cudss_symbolic_peak(
    store: &SessionStore,
    manifest: &ModalEigenManifestV2,
) -> Result<Option<CudssPeak>> {
    let member = manifest
        .members
        .get("eigen/diagnostics/solver.v1.json")
        .context("completed modal result has no solver diagnostics")?;
    let bytes = store
        .cas()
        .get_bounded(
            &member.object_ref,
            MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64,
        )?
        .context("completed modal cuDSS diagnostics missing from CAS")?;
    let diagnostics: Value = serde_json::from_slice(&bytes)?;
    Ok(cudss_symbolic_peak(&diagnostics))
}

fn cudss_symbolic_peak(diagnostics: &Value) -> Option<CudssPeak> {
    let per_sample = diagnostics["sample_solver_diagnostics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|sample| sample.get("diagnostics"));
    std::iter::once(diagnostics)
        .chain(per_sample)
        .filter_map(|diagnostic| {
            let observation = diagnostic.get("cudss_symbolic_memory_observation")?;
            if observation["schema_version"] != "cudss_symbolic_memory_observation.v1" {
                return None;
            }
            let estimated_bytes = observation["estimated_peak_device_bytes"].as_u64()?;
            let hard_capacity_bytes = observation["effective_hard_capacity_bytes"].as_u64()?;
            (estimated_bytes > 0 && estimated_bytes <= hard_capacity_bytes).then_some(CudssPeak {
                estimated_bytes,
                hard_capacity_bytes,
            })
        })
        .max_by_key(|peak| {
            (
                peak.estimated_bytes,
                std::cmp::Reverse(peak.hard_capacity_bytes),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cudss_peak_keeps_matching_hard_capacity() {
        let sample = |estimate, capacity| {
            json!({
                "diagnostics": {
                    "cudss_symbolic_memory_observation": {
                        "schema_version": "cudss_symbolic_memory_observation.v1",
                        "estimated_peak_device_bytes": estimate,
                        "effective_hard_capacity_bytes": capacity,
                    }
                }
            })
        };
        let diagnostics = json!({
            "device_memory_peak_bytes": 1000,
            "sample_solver_diagnostics": [sample(25, 100), sample(40, 90), sample(35, 45)],
        });

        assert_eq!(
            cudss_symbolic_peak(&diagnostics),
            Some(CudssPeak {
                estimated_bytes: 40,
                hard_capacity_bytes: 90
            }),
        );
        assert_eq!(
            cudss_symbolic_peak(&json!({"device_memory_peak_bytes": 1000})),
            None
        );
    }
}
