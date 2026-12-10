//! Operator recovery of a failed stage in the current accepted Study.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StageRecoveryResource {
    pub session_id: String,
    pub session_epoch: String,
    pub request_scope_epoch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// A failed attempt remains visible until an operator decision or a new run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<StageRecoveryNotice>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StageRecoveryPhase {
    Preparation,
    Execution,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StageRecoveryNotice {
    pub failure_id: String,
    pub phase: StageRecoveryPhase,
    pub stage_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stage_kind: Option<String>,
    pub message: String,
    pub catalog_revision: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_completed_stage_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_completed_stage_kind: Option<String>,
    pub can_retry: bool,
    /// Last verified absolute accepted step in the failed worker attempt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_step: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_time_s: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkpoint_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_unavailable_reason: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageRecoveryRetryRequest {
    pub run_id: String,
    pub failure_id: String,
    pub expected_catalog_revision: u64,
    /// Omit for a stage restart. A digest authorizes only this exact saved state.
    #[serde(default)]
    pub resume_checkpoint_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StageRecoveryRetryDisposition {
    Accepted,
    Replayed,
}

#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StageRecoveryRetryResource {
    pub run_id: String,
    pub failure_id: String,
    pub disposition: StageRecoveryRetryDisposition,
}
