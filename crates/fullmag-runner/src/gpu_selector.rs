//! Deterministic, explainable Smart GPU Placement Engine (ADR 0090).
//!
//! Evaluates every physical GPU in a `GpuInventorySnapshot` against hard
//! eligibility gates (selector membership, CUDA visibility, compiled
//! architecture compatibility, operator policy, exclusive reservations, VRAM
//! requirement) and ranks eligible GPUs according to `GpuSelectionPolicyIR`.
//! Never silently falls back to CPU or to an incompatible/excluded GPU.

use crate::gpu_inventory::{GpuEligibilityStatus, GpuInventoryDevice, GpuInventorySnapshot};
use crate::gpu_reservations::{
    normalize_gpu_uuid, record_matches_owner_scope, GpuReservationOwnerKind, OwnerReleaseScope,
    PendingReservationTarget,
};
use fullmag_ir::{GpuAllocationModeIR, GpuSelectionPolicyIR, GpuSelectorIR};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuSelectionRequest {
    #[serde(default)]
    pub selector: GpuSelectorIR,
    #[serde(default)]
    pub device_uuids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_device_index: Option<u32>,
    #[serde(default)]
    pub selection_policy: GpuSelectionPolicyIR,
    #[serde(default)]
    pub allocation_mode: GpuAllocationModeIR,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_vram_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_owner_id: Option<String>,
    /// Optional `<api_instance_id>:<session_epoch>` generation token of the caller
    /// so a reservation held by another live generation of the same `owner_id` is
    /// NOT misclassified as `ReservedByCurrentOwner`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_owner_generation: Option<String>,
    /// Optional exact prior lease explicitly authorized for cross-generation renewal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_prior_reservation: Option<PendingReservationTarget>,
    /// Optional session owner whose existing reservation is being atomically
    /// handed off during targeted replacement and therefore should not block selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferable_owner_id: Option<String>,
    /// Optional `<api_instance_id>:<session_epoch>` scope token of the replaced
    /// session so a newer generation of `transferable_owner_id` is never treated
    /// as transferable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferable_owner_generation: Option<String>,
    /// Optional exact adopted legacy lease held by `transferable_owner_id` so
    /// targeted replacement can also hand off an adopted legacy reservation on
    /// the same GPU without widening scope to other generations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transferable_owner_target: Option<PendingReservationTarget>,
    #[serde(default = "default_true")]
    pub require_process_cuda_visibility: bool,
}

fn default_true() -> bool {
    true
}

impl Default for GpuSelectionRequest {
    fn default() -> Self {
        Self {
            selector: GpuSelectorIR::AnyCompatible,
            device_uuids: Vec::new(),
            requested_device_index: None,
            selection_policy: GpuSelectionPolicyIR::Auto,
            allocation_mode: GpuAllocationModeIR::OnCompute,
            min_vram_bytes: None,
            current_owner_id: None,
            current_owner_generation: None,
            expected_prior_reservation: None,
            transferable_owner_id: None,
            transferable_owner_generation: None,
            transferable_owner_target: None,
            require_process_cuda_visibility: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuCandidateEvaluation {
    pub uuid: String,
    pub host_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_ordinal: Option<u32>,
    pub name: String,
    pub compute_capability: String,
    pub eligible: bool,
    pub eligibility: GpuEligibilityStatus,
    pub reason: String,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSelectionDecision {
    pub selected: GpuInventoryDevice,
    pub score: f64,
    pub selection_reason: String,
    pub promoted_existing_reservation: bool,
    pub candidates: Vec<GpuCandidateEvaluation>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSelectionError {
    pub code: String,
    pub message: String,
    pub candidates: Vec<GpuCandidateEvaluation>,
}

impl std::fmt::Display for GpuSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for GpuSelectionError {}

/// Evaluate every device in `snapshot` against `request` and return all
/// candidate scores and eligibility reasons (useful for UI previews and
/// provenance diagnostics).
pub fn evaluate_gpu_candidates(
    snapshot: &GpuInventorySnapshot,
    request: &GpuSelectionRequest,
) -> Vec<GpuCandidateEvaluation> {
    let normalized_requested: Vec<String> = request
        .device_uuids
        .iter()
        .filter_map(|u| normalize_gpu_uuid(u))
        .collect();

    snapshot
        .devices
        .iter()
        .map(|device| evaluate_single_device(device, request, &normalized_requested))
        .collect()
}

/// Deterministically select the best eligible physical GPU for `request`, or
/// fail closed with a detailed diagnostic explaining why every candidate was
/// rejected.
pub fn select_gpu(
    snapshot: &GpuInventorySnapshot,
    request: &GpuSelectionRequest,
) -> Result<GpuSelectionDecision, GpuSelectionError> {
    if snapshot.devices.is_empty() {
        return Err(GpuSelectionError {
            code: "no_gpus_available".into(),
            message: snapshot
                .reason
                .clone()
                .unwrap_or_else(|| "No NVIDIA CUDA GPUs are available on this host.".into()),
            candidates: Vec::new(),
        });
    }

    let normalized_requested: Vec<String> = request
        .device_uuids
        .iter()
        .filter_map(|u| normalize_gpu_uuid(u))
        .collect();

    // Fail closed if explicit UUID(s) were requested and none exist on the host at all.
    if matches!(
        request.selector,
        GpuSelectorIR::Required | GpuSelectorIR::AllowList
    ) {
        if normalized_requested.is_empty() {
            return Err(GpuSelectionError {
                code: "invalid_gpu_selector".into(),
                message: "Explicit GPU selector requires at least one physical GPU UUID.".into(),
                candidates: evaluate_gpu_candidates(snapshot, request),
            });
        }
        if request.selector == GpuSelectorIR::Required {
            let target = &normalized_requested[0];
            if !snapshot.devices.iter().any(|d| &d.uuid == target) {
                return Err(GpuSelectionError {
                    code: "requested_gpu_not_found".into(),
                    message: format!(
                        "Requested GPU '{target}' was not found among the {} host GPU(s).",
                        snapshot.devices.len()
                    ),
                    candidates: evaluate_gpu_candidates(snapshot, request),
                });
            }
        }
    }

    let evaluations = evaluate_gpu_candidates(snapshot, request);
    let mut ranked: Vec<(&GpuInventoryDevice, &GpuCandidateEvaluation)> = snapshot
        .devices
        .iter()
        .zip(evaluations.iter())
        .filter(|(_, eval)| eval.eligible)
        .collect();

    if ranked.is_empty() {
        let has_conflict = evaluations.iter().any(|e| {
            matches!(
                e.eligibility,
                GpuEligibilityStatus::ReservedByOther | GpuEligibilityStatus::BusyActiveCompute
            ) && (normalized_requested.is_empty() || normalized_requested.contains(&e.uuid))
        });
        let has_arch_mismatch = evaluations.iter().any(|e| {
            e.eligibility == GpuEligibilityStatus::IncompatibleArchitecture
                && (normalized_requested.is_empty() || normalized_requested.contains(&e.uuid))
        });
        let code = if has_conflict {
            "gpu_reservation_conflict"
        } else if has_arch_mismatch {
            "gpu_architecture_incompatible"
        } else {
            "no_eligible_gpu"
        };
        let detail = evaluations
            .iter()
            .map(|e| format!("GPU {} ({}, sm_{}): {}", e.host_index, e.name, e.compute_capability.replace('.', ""), e.reason))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(GpuSelectionError {
            code: code.into(),
            message: format!(
                "No eligible GPU satisfies selector '{}' with policy '{}'. Candidates: {detail}",
                selector_label(request.selector),
                request.selection_policy.as_str(),
            ),
            candidates: evaluations,
        });
    }

    ranked.sort_by(|(dev_a, eval_a), (dev_b, eval_b)| {
        // 1. Always promote/reuse a GPU already reserved by the current owner.
        let own_a = eval_a.eligibility == GpuEligibilityStatus::ReservedByCurrentOwner;
        let own_b = eval_b.eligibility == GpuEligibilityStatus::ReservedByCurrentOwner;
        match own_b.cmp(&own_a) {
            Ordering::Equal => {}
            other => return other,
        }
        // 2. Primary score descending (policy-specific).
        match eval_b
            .score
            .partial_cmp(&eval_a.score)
            .unwrap_or(Ordering::Equal)
        {
            Ordering::Equal => {}
            other => return other,
        }
        // 3. Secondary tie-breaks: free VRAM desc, lower utilization, higher CC, canonical UUID asc.
        dev_b
            .memory_free_bytes
            .cmp(&dev_a.memory_free_bytes)
            .then_with(|| {
                dev_a
                    .utilization_gpu_percent
                    .partial_cmp(&dev_b.utilization_gpu_percent)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                (dev_b.compute_capability_major, dev_b.compute_capability_minor)
                    .cmp(&(dev_a.compute_capability_major, dev_a.compute_capability_minor))
            })
            .then_with(|| dev_a.uuid.cmp(&dev_b.uuid))
    });

    let (winner_dev, winner_eval) = ranked[0];
    let promoted = winner_eval.eligibility == GpuEligibilityStatus::ReservedByCurrentOwner;
    let free_gib = winner_dev.memory_free_bytes as f64 / GIB;
    let total_gib = winner_dev.memory_total_bytes as f64 / GIB;
    let selection_reason = if promoted {
        format!(
            "Reusing active reservation on GPU {} ({}, {:.1}/{:.1} GiB free)",
            winner_dev.host_index, winner_dev.name, free_gib, total_gib
        )
    } else if request.selector == GpuSelectorIR::Required {
        format!(
            "Explicitly pinned GPU {} ({}, sm_{}, {:.1}/{:.1} GiB free)",
            winner_dev.host_index,
            winner_dev.name,
            winner_dev.compute_capability.replace('.', ""),
            free_gib,
            total_gib
        )
    } else {
        format!(
            "Selected GPU {} ({}, sm_{}, {:.1}/{:.1} GiB free, {:.0}% load) via '{}' policy among {} eligible GPU(s)",
            winner_dev.host_index,
            winner_dev.name,
            winner_dev.compute_capability.replace('.', ""),
            free_gib,
            total_gib,
            winner_dev.utilization_gpu_percent,
            request.selection_policy.as_str(),
            ranked.len(),
        )
    };

    Ok(GpuSelectionDecision {
        selected: winner_dev.clone(),
        score: winner_eval.score,
        selection_reason,
        promoted_existing_reservation: promoted,
        candidates: evaluations,
    })
}

fn evaluate_single_device(
    device: &GpuInventoryDevice,
    request: &GpuSelectionRequest,
    normalized_requested: &[String],
) -> GpuCandidateEvaluation {
    let base = |eligible: bool, eligibility: GpuEligibilityStatus, reason: String, score: f64| {
        GpuCandidateEvaluation {
            uuid: device.uuid.clone(),
            host_index: device.host_index,
            cuda_ordinal: device.cuda_ordinal,
            name: device.name.clone(),
            compute_capability: device.compute_capability.clone(),
            eligible,
            eligibility,
            reason,
            score,
        }
    };

    // 1. Selector filter (Required / AllowList / legacy ordinal)
    match request.selector {
        GpuSelectorIR::Required => {
            if normalized_requested.first().map(String::as_str) != Some(device.uuid.as_str()) {
                return base(
                    false,
                    GpuEligibilityStatus::ExcludedByPolicy,
                    "Not the explicitly requested GPU UUID.".into(),
                    0.0,
                );
            }
        }
        GpuSelectorIR::AllowList => {
            if !normalized_requested.contains(&device.uuid) {
                return base(
                    false,
                    GpuEligibilityStatus::ExcludedByPolicy,
                    "Not included in the selected GPU allow-list pool.".into(),
                    0.0,
                );
            }
        }
        GpuSelectorIR::AnyCompatible => {
            if let Some(requested_idx) = request.requested_device_index {
                let matches_ordinal = device.cuda_ordinal == Some(requested_idx)
                    || (device.cuda_ordinal.is_none() && device.host_index == requested_idx);
                if !matches_ordinal {
                    return base(
                        false,
                        GpuEligibilityStatus::ExcludedByPolicy,
                        format!("Legacy CUDA index {requested_idx} targets a different GPU."),
                        0.0,
                    );
                }
            }
        }
    }

    // 2. Compiled CUDA architecture compatibility
    if !device.arch_compatible {
        return base(
            false,
            GpuEligibilityStatus::IncompatibleArchitecture,
            device.arch_compatibility_reason.clone().unwrap_or_else(|| {
                format!(
                    "Compute capability sm_{}{} is incompatible with this build.",
                    device.compute_capability_major, device.compute_capability_minor
                )
            }),
            0.0,
        );
    }

    // 3. Operator node policy
    if !device.policy_allowed {
        return base(
            false,
            GpuEligibilityStatus::ExcludedByPolicy,
            "Excluded by the host compute-node policy.".into(),
            0.0,
        );
    }

    // 4. Process CUDA visibility (e.g. CUDA_VISIBLE_DEVICES mask)
    if request.require_process_cuda_visibility && device.cuda_ordinal.is_none() {
        return base(
            false,
            GpuEligibilityStatus::MaskedByEnvironment,
            "Hidden from this process by CUDA_VISIBLE_DEVICES.".into(),
            0.0,
        );
    }

    // 5. Minimum VRAM budget check
    if let Some(min_vram) = request.min_vram_bytes {
        if device.memory_free_bytes < min_vram {
            return base(
                false,
                GpuEligibilityStatus::InsufficientVram,
                format!(
                    "Free VRAM {:.2} GiB is below requested minimum {:.2} GiB.",
                    device.memory_free_bytes as f64 / GIB,
                    min_vram as f64 / GIB
                ),
                0.0,
            );
        }
    }

    // 6. Active reservation / active compute ownership check
    let mut eligibility = GpuEligibilityStatus::Available;
    if let Some(res) = &device.reservation {
        let caller_scope = request
            .current_owner_generation
            .as_deref()
            .map(OwnerReleaseScope::from_scope_epoch)
            .unwrap_or_default();
        let owned_by_caller = request
            .current_owner_id
            .as_deref()
            .is_some_and(|owner| {
                owner == res.owner_id
                    && (record_matches_owner_scope(res, caller_scope)
                        || request
                            .expected_prior_reservation
                            .as_ref()
                            .is_some_and(|exp| exp.matches_record(res)))
            });
        let transferable_scope = request
            .transferable_owner_generation
            .as_deref()
            .map(OwnerReleaseScope::from_scope_epoch)
            .unwrap_or_default();
        let owned_by_transferable = res.owner_kind == GpuReservationOwnerKind::Session
            && request
                .transferable_owner_id
                .as_deref()
                .is_some_and(|owner| {
                    owner == res.owner_id
                        && (record_matches_owner_scope(res, transferable_scope)
                            || request
                                .transferable_owner_target
                                .as_ref()
                                .is_some_and(|target| target.matches_record(res)))
                });
        if owned_by_caller {
            eligibility = GpuEligibilityStatus::ReservedByCurrentOwner;
        } else if owned_by_transferable {
            eligibility = GpuEligibilityStatus::Available;
        } else {
            let status = match res.owner_kind {
                GpuReservationOwnerKind::ComputeRun => GpuEligibilityStatus::BusyActiveCompute,
                GpuReservationOwnerKind::Session | GpuReservationOwnerKind::PythonScript => {
                    GpuEligibilityStatus::ReservedByOther
                }
            };
            let label = match res.owner_kind {
                GpuReservationOwnerKind::ComputeRun => {
                    format!("Busy computing '{}'", res.owner_label)
                }
                GpuReservationOwnerKind::Session => {
                    format!("Reserved by session '{}'", res.owner_label)
                }
                GpuReservationOwnerKind::PythonScript => {
                    format!("Reserved by script '{}'", res.owner_label)
                }
            };
            return base(false, status, label, 0.0);
        }
    }

    // 7. Compute deterministic score for eligible device
    let score = compute_policy_score(device, request.selection_policy);
    let free_gib = device.memory_free_bytes as f64 / GIB;
    let total_gib = device.memory_total_bytes as f64 / GIB;
    let reason = if eligibility == GpuEligibilityStatus::ReservedByCurrentOwner {
        format!(
            "Reserved by this session ({:.1}/{:.1} GiB free, {:.0}% load)",
            free_gib, total_gib, device.utilization_gpu_percent
        )
    } else {
        format!(
            "Eligible ({:.1}/{:.1} GiB free, {:.0}% load, score {:.1})",
            free_gib, total_gib, device.utilization_gpu_percent, score
        )
    };
    base(true, eligibility, reason, score)
}

fn compute_policy_score(device: &GpuInventoryDevice, policy: GpuSelectionPolicyIR) -> f64 {
    let total = device.memory_total_bytes.max(1) as f64;
    let free = device.memory_free_bytes as f64;
    let used = device.memory_used_bytes as f64;
    let free_ratio = (free / total).clamp(0.0, 1.0);
    let used_ratio = (used / total).clamp(0.0, 1.0);
    let free_gib = free / GIB;
    let idle_ratio = (1.0 - device.utilization_gpu_percent.clamp(0.0, 100.0) / 100.0).clamp(0.0, 1.0);
    let sm = (device.compute_capability_major * 10 + device.compute_capability_minor) as f64;
    let arch_norm = ((sm - 60.0) / 40.0).clamp(0.0, 1.0);

    match policy {
        GpuSelectionPolicyIR::Auto => {
            let vram_headroom = (free_gib / 24.0).clamp(0.0, 1.0);
            let pressure_penalty = if used_ratio > 0.15 {
                6.0 * used_ratio
            } else {
                0.0
            };
            (45.0 * free_ratio + 25.0 * vram_headroom + 20.0 * idle_ratio + 10.0 * arch_norm
                - pressure_penalty)
                .max(0.0)
        }
        GpuSelectionPolicyIR::MostFreeVram => {
            // Free GiB dominates, with tiny tie-break bonuses for low load & higher arch.
            free_gib * 10.0 + idle_ratio * 0.5 + arch_norm * 0.1
        }
        GpuSelectionPolicyIR::LeastUtilized => {
            idle_ratio * 70.0 + free_ratio * 25.0 + arch_norm * 5.0
        }
        GpuSelectionPolicyIR::HighestComputeCapability => {
            sm * 10.0 + free_ratio * 5.0 + idle_ratio * 2.0
        }
    }
}

fn selector_label(selector: GpuSelectorIR) -> &'static str {
    match selector {
        GpuSelectorIR::AnyCompatible => "any_compatible",
        GpuSelectorIR::AllowList => "allow_list",
        GpuSelectorIR::Required => "required",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu_reservations::GpuReservationRecord;

    const UUID_3080: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
    const UUID_2080_1: &str = "GPU-29800bbf-865d-2464-c143-8caef386f74a";
    const UUID_2080_2: &str = "GPU-51cf02ae-8254-00fd-d535-c0b492a42a1f";

    fn three_gpu_snapshot(all_compatible: bool) -> GpuInventorySnapshot {
        let mib = 1024_u64 * 1024;
        GpuInventorySnapshot {
            status: "available".into(),
            reason: None,
            sample_time_unix_ms: 1_000,
            compiled_cuda_architectures: if all_compatible {
                vec!["75-real".into(), "86-real".into()]
            } else {
                vec!["86-real".into()]
            },
            cuda_visible_devices_mask: None,
            devices: vec![
                GpuInventoryDevice {
                    uuid: UUID_3080.into(),
                    host_index: 0,
                    cuda_ordinal: Some(0),
                    name: "NVIDIA GeForce RTX 3080".into(),
                    pci_bus_id: "00000000:09:00.0".into(),
                    compute_capability: "8.6".into(),
                    compute_capability_major: 8,
                    compute_capability_minor: 6,
                    memory_total_bytes: 10240 * mib,
                    memory_free_bytes: 9574 * mib,
                    memory_used_bytes: 480 * mib,
                    utilization_gpu_percent: 0.0,
                    utilization_memory_percent: 0.0,
                    temperature_c: Some(35.0),
                    arch_compatible: true,
                    arch_compatibility_reason: None,
                    policy_allowed: true,
                    reservation: None,
                },
                GpuInventoryDevice {
                    uuid: UUID_2080_1.into(),
                    host_index: 1,
                    cuda_ordinal: if all_compatible { Some(1) } else { None },
                    name: "NVIDIA GeForce RTX 2080 Ti".into(),
                    pci_bus_id: "00000000:41:00.0".into(),
                    compute_capability: "7.5".into(),
                    compute_capability_major: 7,
                    compute_capability_minor: 5,
                    memory_total_bytes: 11264 * mib,
                    memory_free_bytes: 11027 * mib,
                    memory_used_bytes: 0,
                    utilization_gpu_percent: 0.0,
                    utilization_memory_percent: 0.0,
                    temperature_c: Some(31.0),
                    arch_compatible: all_compatible,
                    arch_compatibility_reason: if all_compatible {
                        None
                    } else {
                        Some("Device sm_75 is incompatible with compiled CUDA target(s): 86-real".into())
                    },
                    policy_allowed: true,
                    reservation: None,
                },
                GpuInventoryDevice {
                    uuid: UUID_2080_2.into(),
                    host_index: 2,
                    cuda_ordinal: if all_compatible { Some(2) } else { None },
                    name: "NVIDIA GeForce RTX 2080 Ti".into(),
                    pci_bus_id: "00000000:42:00.0".into(),
                    compute_capability: "7.5".into(),
                    compute_capability_major: 7,
                    compute_capability_minor: 5,
                    memory_total_bytes: 11264 * mib,
                    memory_free_bytes: 9029 * mib,
                    memory_used_bytes: 1999 * mib,
                    utilization_gpu_percent: 25.0,
                    utilization_memory_percent: 18.0,
                    temperature_c: Some(46.0),
                    arch_compatible: all_compatible,
                    arch_compatibility_reason: if all_compatible {
                        None
                    } else {
                        Some("Device sm_75 is incompatible with compiled CUDA target(s): 86-real".into())
                    },
                    policy_allowed: true,
                    reservation: None,
                },
            ],
            active_reservations: Vec::new(),
        }
    }

    #[test]
    fn heterogeneous_single_arch_build_auto_selects_only_compatible_gpu_and_rejects_incompatible_pin() {
        let snapshot = three_gpu_snapshot(false);
        let decision = select_gpu(&snapshot, &GpuSelectionRequest::default()).unwrap();
        assert_eq!(decision.selected.uuid, UUID_3080);

        let err = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selector: GpuSelectorIR::Required,
                device_uuids: vec![UUID_2080_1.into()],
                ..Default::default()
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "gpu_architecture_incompatible");
    }

    #[test]
    fn policies_rank_three_compatible_gpus_as_intended() {
        let snapshot = three_gpu_snapshot(true);

        // MostFreeVram picks GPU 1 (11027 MiB free vs 9574 / 9029).
        let vram = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selection_policy: GpuSelectionPolicyIR::MostFreeVram,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(vram.selected.uuid, UUID_2080_1);

        // HighestComputeCapability picks GPU 0 (sm_86 RTX 3080).
        let cc = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selection_policy: GpuSelectionPolicyIR::HighestComputeCapability,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cc.selected.uuid, UUID_3080);

        // AllowList restricting to the two 2080 Ti cards picks GPU 1 over loaded GPU 2.
        let pool = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selector: GpuSelectorIR::AllowList,
                device_uuids: vec![UUID_2080_1.into(), UUID_2080_2.into()],
                selection_policy: GpuSelectionPolicyIR::Auto,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(pool.selected.uuid, UUID_2080_1);
    }

    #[test]
    fn skips_gpu_reserved_by_other_session_and_promotes_own_reservation() {
        let mut snapshot = three_gpu_snapshot(true);
        snapshot.devices[1].reservation = Some(GpuReservationRecord {
            reservation_id: "res-1".into(),
            gpu_uuid: UUID_2080_1.into(),
            gpu_name: "NVIDIA GeForce RTX 2080 Ti".into(),
            gpu_ordinal_hint: Some(1),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "session-A".into(),
            owner_label: "MTJ Study".into(),
            api_instance_id: None,
            owner_generation: None,
            host_pid: None,
            boot_id: None,
            pid_namespace_id: None,
            created_at_unix_ms: 100,
            heartbeat_at_unix_ms: 100,
            expires_at_unix_ms: 999_999,
        });

        // Session B with MostFreeVram skips GPU 1 (reserved by Session A) and picks GPU 0.
        let other = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selection_policy: GpuSelectionPolicyIR::MostFreeVram,
                current_owner_id: Some("session-B".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(other.selected.uuid, UUID_3080);
        assert!(!other.promoted_existing_reservation);

        // Session A with HighestComputeCapability still promotes its own reservation on GPU 1.
        let own = select_gpu(
            &snapshot,
            &GpuSelectionRequest {
                selection_policy: GpuSelectionPolicyIR::HighestComputeCapability,
                current_owner_id: Some("session-A".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(own.selected.uuid, UUID_2080_1);
        assert!(own.promoted_existing_reservation);
    }
}
