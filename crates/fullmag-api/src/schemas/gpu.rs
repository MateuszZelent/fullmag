//! OpenAPI v2 schemas for multi-GPU discovery, smart recommendation,
//! session-scoped GPU reservations, and per-compute GPU overrides (ADR 0090).

use fullmag_ir::{GpuAllocationModeIR, GpuResourcesIR, GpuSelectionPolicyIR, GpuSelectorIR};
use fullmag_runner::{
    gpu_inventory::{GpuEligibilityStatus, GpuInventoryDevice, GpuInventorySnapshot},
    gpu_reservations::{GpuReservationOwnerKind, GpuReservationRecord},
    gpu_selector::GpuCandidateEvaluation,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::schemas::compute_profiles::GpuSelectorSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuSelectionPolicySchema {
    #[default]
    Auto,
    MostFreeVram,
    LeastUtilized,
    HighestComputeCapability,
}

impl From<GpuSelectionPolicySchema> for GpuSelectionPolicyIR {
    fn from(value: GpuSelectionPolicySchema) -> Self {
        match value {
            GpuSelectionPolicySchema::Auto => Self::Auto,
            GpuSelectionPolicySchema::MostFreeVram => Self::MostFreeVram,
            GpuSelectionPolicySchema::LeastUtilized => Self::LeastUtilized,
            GpuSelectionPolicySchema::HighestComputeCapability => Self::HighestComputeCapability,
        }
    }
}

impl From<GpuSelectionPolicyIR> for GpuSelectionPolicySchema {
    fn from(value: GpuSelectionPolicyIR) -> Self {
        match value {
            GpuSelectionPolicyIR::Auto => Self::Auto,
            GpuSelectionPolicyIR::MostFreeVram => Self::MostFreeVram,
            GpuSelectionPolicyIR::LeastUtilized => Self::LeastUtilized,
            GpuSelectionPolicyIR::HighestComputeCapability => Self::HighestComputeCapability,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuAllocationModeSchema {
    #[default]
    OnCompute,
    SessionReserved,
}

impl From<GpuAllocationModeSchema> for GpuAllocationModeIR {
    fn from(value: GpuAllocationModeSchema) -> Self {
        match value {
            GpuAllocationModeSchema::OnCompute => Self::OnCompute,
            GpuAllocationModeSchema::SessionReserved => Self::SessionReserved,
        }
    }
}

impl From<GpuAllocationModeIR> for GpuAllocationModeSchema {
    fn from(value: GpuAllocationModeIR) -> Self {
        match value {
            GpuAllocationModeIR::OnCompute => Self::OnCompute,
            GpuAllocationModeIR::SessionReserved => Self::SessionReserved,
        }
    }
}

impl From<GpuSelectorSchema> for GpuSelectorIR {
    fn from(value: GpuSelectorSchema) -> Self {
        match value {
            GpuSelectorSchema::AnyCompatible => Self::AnyCompatible,
            GpuSelectorSchema::AllowList => Self::AllowList,
            GpuSelectorSchema::Required => Self::Required,
        }
    }
}

impl From<GpuSelectorIR> for GpuSelectorSchema {
    fn from(value: GpuSelectorIR) -> Self {
        match value {
            GpuSelectorIR::AnyCompatible => Self::AnyCompatible,
            GpuSelectorIR::AllowList => Self::AllowList,
            GpuSelectorIR::Required => Self::Required,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuEligibilityStatusSchema {
    Available,
    ReservedByCurrentOwner,
    ReservedByOther,
    BusyActiveCompute,
    IncompatibleArchitecture,
    ExcludedByPolicy,
    MaskedByEnvironment,
    InsufficientVram,
}

impl From<GpuEligibilityStatus> for GpuEligibilityStatusSchema {
    fn from(value: GpuEligibilityStatus) -> Self {
        match value {
            GpuEligibilityStatus::Available => Self::Available,
            GpuEligibilityStatus::ReservedByCurrentOwner => Self::ReservedByCurrentOwner,
            GpuEligibilityStatus::ReservedByOther => Self::ReservedByOther,
            GpuEligibilityStatus::BusyActiveCompute => Self::BusyActiveCompute,
            GpuEligibilityStatus::IncompatibleArchitecture => Self::IncompatibleArchitecture,
            GpuEligibilityStatus::ExcludedByPolicy => Self::ExcludedByPolicy,
            GpuEligibilityStatus::MaskedByEnvironment => Self::MaskedByEnvironment,
            GpuEligibilityStatus::InsufficientVram => Self::InsufficientVram,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpuReservationOwnerKindSchema {
    Session,
    ComputeRun,
    PythonScript,
}

impl From<GpuReservationOwnerKind> for GpuReservationOwnerKindSchema {
    fn from(value: GpuReservationOwnerKind) -> Self {
        match value {
            GpuReservationOwnerKind::Session => Self::Session,
            GpuReservationOwnerKind::ComputeRun => Self::ComputeRun,
            GpuReservationOwnerKind::PythonScript => Self::PythonScript,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GpuReservationResource {
    pub reservation_id: String,
    pub gpu_uuid: String,
    pub gpu_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_ordinal_hint: Option<u32>,
    pub owner_kind: GpuReservationOwnerKindSchema,
    pub owner_id: String,
    pub owner_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_instance_id: Option<String>,
    pub created_at_unix_ms: u64,
    pub heartbeat_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

impl From<&GpuReservationRecord> for GpuReservationResource {
    fn from(record: &GpuReservationRecord) -> Self {
        Self {
            reservation_id: record.reservation_id.clone(),
            gpu_uuid: record.gpu_uuid.clone(),
            gpu_name: record.gpu_name.clone(),
            gpu_ordinal_hint: record.gpu_ordinal_hint,
            owner_kind: record.owner_kind.into(),
            owner_id: record.owner_id.clone(),
            owner_label: record.owner_label.clone(),
            api_instance_id: record.api_instance_id.clone(),
            created_at_unix_ms: record.created_at_unix_ms,
            heartbeat_at_unix_ms: record.heartbeat_at_unix_ms,
            expires_at_unix_ms: record.expires_at_unix_ms,
        }
    }
}

/// Canonical GPU selection request shared across `POST /v2/sessions`,
/// `GET/PATCH /v2/sessions/current/model/study`, and `gpu_override` on
/// compute commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
pub struct GpuSelectionRequestSchema {
    #[serde(default)]
    pub selector: Option<GpuSelectorSchema>,
    #[serde(default)]
    pub device_uuids: Vec<String>,
    #[serde(default)]
    pub selection_policy: Option<GpuSelectionPolicySchema>,
    #[serde(default)]
    pub allocation_mode: Option<GpuAllocationModeSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_per_device_bytes: Option<u64>,
}

impl GpuSelectionRequestSchema {
    pub fn to_gpu_resources_ir(&self) -> Result<GpuResourcesIR, String> {
        let selector: GpuSelectorIR = self
            .selector
            .unwrap_or(GpuSelectorSchema::AnyCompatible)
            .into();
        let mut normalized_uuids = Vec::with_capacity(self.device_uuids.len());
        for raw in &self.device_uuids {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let norm = fullmag_runner::gpu_reservations::normalize_gpu_uuid(trimmed)
                .ok_or_else(|| format!("invalid GPU UUID '{trimmed}'; expected GPU-<uuid>"))?;
            if !normalized_uuids.contains(&norm) {
                normalized_uuids.push(norm);
            }
        }
        match selector {
            GpuSelectorIR::AnyCompatible if !normalized_uuids.is_empty() => {
                return Err(
                    "gpu_selection.device_uuids must be empty when selector is any_compatible"
                        .to_string(),
                );
            }
            GpuSelectorIR::AllowList | GpuSelectorIR::Required if normalized_uuids.is_empty() => {
                return Err(format!(
                    "gpu_selection.device_uuids must not be empty when selector is {selector:?}"
                ));
            }
            GpuSelectorIR::Required if normalized_uuids.len() != 1 => {
                return Err(
                    "gpu_selection.selector=required accepts exactly one physical GPU UUID"
                        .to_string(),
                );
            }
            _ => {}
        }
        if self.vram_per_device_bytes == Some(0) {
            return Err("gpu_selection.vram_per_device_bytes must be positive".to_string());
        }
        let ir = GpuResourcesIR {
            selector,
            device_uuids: normalized_uuids,
            devices_per_task: 1,
            vram_per_device_bytes: self.vram_per_device_bytes,
            selection_policy: self.selection_policy.unwrap_or_default().into(),
            allocation_mode: self.allocation_mode.unwrap_or_default().into(),
        };
        fullmag_ir::ComputeResourcesIR {
            gpu: Some(ir.clone()),
            ..Default::default()
        }
        .validate()
        .map_err(|errs| errs.join("; "))?;
        Ok(ir)
    }

    pub fn from_gpu_resources_ir(ir: &GpuResourcesIR) -> Self {
        Self {
            selector: Some(ir.selector.into()),
            device_uuids: ir.device_uuids.clone(),
            selection_policy: Some(ir.selection_policy.into()),
            allocation_mode: Some(ir.allocation_mode.into()),
            vram_per_device_bytes: ir.vram_per_device_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
pub struct SessionGpuReservationRequest {
    #[serde(default)]
    pub selector: Option<GpuSelectorSchema>,
    #[serde(default)]
    pub device_uuids: Vec<String>,
    #[serde(default)]
    pub selection_policy: Option<GpuSelectionPolicySchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_vram_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

/// Thin reservation summary embedded on `GET /v2/sessions/current/status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SessionGpuReservationSummary {
    pub allocation_mode: GpuAllocationModeSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_ordinal_hint: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_unix_ms: Option<u64>,
}

/// Full session GPU reservation resource returned by
/// `GET/PUT/DELETE /v2/sessions/current/gpu-reservation`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SessionGpuReservationResource {
    pub session_id: String,
    pub allocation_mode: GpuAllocationModeSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<GpuReservationResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PlatformGpuDeviceResource {
    pub uuid: String,
    pub host_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_ordinal: Option<u32>,
    pub name: String,
    pub pci_bus_id: String,
    pub compute_capability: String,
    pub compute_capability_major: u32,
    pub compute_capability_minor: u32,
    pub memory_total_bytes: u64,
    pub memory_free_bytes: u64,
    pub memory_used_bytes: u64,
    pub utilization_gpu_percent: f64,
    pub utilization_memory_percent: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature_c: Option<f64>,
    pub arch_compatible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch_compatibility_reason: Option<String>,
    pub policy_allowed: bool,
    pub eligibility: GpuEligibilityStatusSchema,
    pub eligibility_reason: String,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<GpuReservationResource>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct PlatformGpuInventoryResource {
    pub schema_version: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub sample_time_unix_ms: u64,
    pub compiled_cuda_architectures: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_visible_devices_mask: Option<String>,
    pub devices: Vec<PlatformGpuDeviceResource>,
    pub active_reservations: Vec<GpuReservationResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_gpu_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GpuCandidateEvaluationResource {
    pub uuid: String,
    pub host_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cuda_ordinal: Option<u32>,
    pub name: String,
    pub compute_capability: String,
    pub eligible: bool,
    pub eligibility: GpuEligibilityStatusSchema,
    pub reason: String,
    pub score: f64,
}

impl From<&GpuCandidateEvaluation> for GpuCandidateEvaluationResource {
    fn from(eval: &GpuCandidateEvaluation) -> Self {
        Self {
            uuid: eval.uuid.clone(),
            host_index: eval.host_index,
            cuda_ordinal: eval.cuda_ordinal,
            name: eval.name.clone(),
            compute_capability: eval.compute_capability.clone(),
            eligible: eval.eligible,
            eligibility: eval.eligibility.into(),
            reason: eval.reason.clone(),
            score: eval.score,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
pub struct GpuRecommendationRequest {
    #[serde(default)]
    pub selector: Option<GpuSelectorSchema>,
    #[serde(default)]
    pub device_uuids: Vec<String>,
    #[serde(default)]
    pub selection_policy: Option<GpuSelectionPolicySchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_vram_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct GpuRecommendationResource {
    pub schema_version: String,
    pub eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_gpu_uuid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_gpu_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_cuda_ordinal: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub candidates: Vec<GpuCandidateEvaluationResource>,
}

pub fn build_platform_gpu_device_resource(
    device: &GpuInventoryDevice,
    eval: Option<&GpuCandidateEvaluation>,
) -> PlatformGpuDeviceResource {
    PlatformGpuDeviceResource {
        uuid: device.uuid.clone(),
        host_index: device.host_index,
        cuda_ordinal: device.cuda_ordinal,
        name: device.name.clone(),
        pci_bus_id: device.pci_bus_id.clone(),
        compute_capability: device.compute_capability.clone(),
        compute_capability_major: device.compute_capability_major,
        compute_capability_minor: device.compute_capability_minor,
        memory_total_bytes: device.memory_total_bytes,
        memory_free_bytes: device.memory_free_bytes,
        memory_used_bytes: device.memory_used_bytes,
        utilization_gpu_percent: device.utilization_gpu_percent,
        utilization_memory_percent: device.utilization_memory_percent,
        temperature_c: device.temperature_c,
        arch_compatible: device.arch_compatible,
        arch_compatibility_reason: device.arch_compatibility_reason.clone(),
        policy_allowed: device.policy_allowed,
        eligibility: eval
            .map(|e| e.eligibility.into())
            .unwrap_or(GpuEligibilityStatusSchema::Available),
        eligibility_reason: eval
            .map(|e| e.reason.clone())
            .unwrap_or_else(|| "Available".to_string()),
        score: eval.map(|e| e.score).unwrap_or(0.0),
        reservation: device.reservation.as_ref().map(GpuReservationResource::from),
    }
}

pub fn build_platform_gpu_inventory_resource(
    snapshot: &GpuInventorySnapshot,
    evaluations: &[GpuCandidateEvaluation],
    recommended_gpu_uuid: Option<String>,
    recommendation_reason: Option<String>,
) -> PlatformGpuInventoryResource {
    let devices = snapshot
        .devices
        .iter()
        .map(|dev| {
            let eval = evaluations.iter().find(|e| e.uuid == dev.uuid);
            build_platform_gpu_device_resource(dev, eval)
        })
        .collect();
    PlatformGpuInventoryResource {
        schema_version: "fullmag.platform_gpus.v1".to_string(),
        status: snapshot.status.clone(),
        reason: snapshot.reason.clone(),
        sample_time_unix_ms: snapshot.sample_time_unix_ms,
        compiled_cuda_architectures: snapshot.compiled_cuda_architectures.clone(),
        cuda_visible_devices_mask: snapshot.cuda_visible_devices_mask.clone(),
        devices,
        active_reservations: snapshot
            .active_reservations
            .iter()
            .map(GpuReservationResource::from)
            .collect(),
        recommended_gpu_uuid,
        recommendation_reason,
    }
}
