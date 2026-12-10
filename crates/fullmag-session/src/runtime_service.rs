//! Durable ownership for one local runtime service per session store.
//!
//! The native file lock is authoritative.  The JSON descriptor is an
//! observable record of the last published state; it never replaces the
//! kernel lock and it is never used for PID- or age-based takeover.

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use uuid::Uuid;

use crate::repository_path::{
    checked_path, create_parent, reject_link, validate_relative_path, validate_store_id,
};
use crate::host_resource_ledger::{
    DockerNamespaceTeardownAttestation, HostResourceLedgerSnapshot,
};
use crate::runtime_service_host::RuntimeServiceHostExecution;
use crate::runtime_service_startup::RuntimeServiceStartupGuard;
use crate::store::SessionStore;
use crate::{
    FmsPreparationResourceOffer, FmsPreparationResourcePool, FmsSchedulerResourceOffer,
    FmsSchedulerResourcePool, FMS_PREPARATION_RESOURCE_POOL_SCHEMA,
    FMS_SCHEDULER_RESOURCE_POOL_SCHEMA,
};

pub mod retained_cancelled_runs;
pub mod retained_terminal_runs;
pub mod retained_attempt_histories;
pub mod retained_pending_inboxes;
pub mod retained_held_manual_runs;
pub mod container_recovery_proof;
mod retained_snapshot;
pub use retained_snapshot::validate_retained_snapshot;

pub const RUNTIME_SERVICE_OWNER_SCHEMA: &str = "runtime_service_owner.v1";
pub const RUNTIME_SERVICE_CONFIG_SCHEMA_V1: &str = "runtime_service_config.v1";
pub const RUNTIME_SERVICE_CONFIG_SCHEMA_V2: &str = "runtime_service_config.v2";
pub const RUNTIME_SERVICE_OWNER_PROTOCOL: &str = "stdin-v1";
pub const RUNTIME_SERVICE_OWNER_LOCK_PATH: &str = "runtime-services/OWNER.lock";
pub const RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH: &str = "runtime-services/OWNER.json";
pub const RUNTIME_SERVICE_RECOVERY_REQUEST_SCHEMA: &str = "runtime_service_recovery_request.v1";
pub const RUNTIME_SERVICE_RECOVERY_SCHEMA: &str = "runtime_service_recovery.v1";
/// Separate operator contract for recovering a stopped Docker runtime
/// namespace. The legacy Unknown-owner recovery remains v1 and is not
/// widened to accept a Ready owner or a Docker teardown attestation.
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA: &str =
    "runtime_service_container_recovery_request.v1";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2: &str =
    "runtime_service_container_recovery_request.v2";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3: &str =
    "runtime_service_container_recovery_request.v3";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4: &str =
    "runtime_service_container_recovery_request.v4";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5: &str =
    "runtime_service_container_recovery_request.v5";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6: &str = "runtime_service_container_recovery_request.v6";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7: &str = "runtime_service_container_recovery_request.v7";
pub const RUNTIME_SERVICE_CONTAINER_RECOVERY_SCHEMA: &str =
    "runtime_service_container_recovery.v1";

const LOCK_DESCRIPTOR: &[u8] = b"fullmag.runtime-service-owner.lock.v1\n";
const MAX_DESCRIPTOR_BYTES: usize = 256 * 1024;
const MAX_CHILDREN: usize = 32;
const MAX_HOST_BYTES: usize = 255;
const MAX_STATUS_BYTES: usize = 128;
const MAX_CONTROL_ADDRESS_BYTES: usize = 128;
const RUNTIME_SERVICE_COMPUTE_ROLE: &str = "compute";
const RUNTIME_SERVICE_PREPARATION_ROLE: &str = "preparation";
const MAX_RECOVERY_REQUEST_BYTES: usize = 256 * 1024;
const MAX_RECOVERY_RECEIPT_BYTES: usize = 256 * 1024;
pub const MAX_RECOVERY_LOG_BYTES: usize = 4 * 1024 * 1024;
const MAX_RECOVERY_ARCHIVED_FILES: usize = 32;
const RECOVERY_MANDATORY_ARCHIVED_FILES: usize = 12;
const RECOVERY_ARCHIVED_CONFIGURATION_KEY: &str = "configuration.json";
const CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY: &str = "configuration.json";
const CONTAINER_RECOVERY_MAX_TEXT_BYTES: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeServiceState {
    Starting,
    Ready,
    Draining,
    Drained,
    Failed,
    Unknown,
}

/// A scheduler checkpoint may be absent when the scheduler drained before
/// publishing its first completed-worker checkpoint. This is an attested
/// state, never a synthetic file or digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeServiceRecoveryAbsentSourceReason {
    SchedulerCheckpointNotPublished,
}

/// Operator authorization for recovering one specific runtime owner whose
/// outcome is still unknown.  The request is intentionally a complete typed
/// snapshot of the old owner; a PID, timestamp, or age is never sufficient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceRecoveryRequest {
    pub schema_version: String,
    pub request_id: String,
    pub config_sha256: String,
    pub owner_sha256: String,
    pub launch_sha256: String,
    pub expected_owner: RuntimeServiceOwnerDescriptor,
}

impl RuntimeServiceRecoveryRequest {
    pub fn validate(&self) -> Result<()> {
        if self.schema_version != RUNTIME_SERVICE_RECOVERY_REQUEST_SCHEMA {
            bail!("unsupported runtime service recovery request schema");
        }
        validate_canonical_uuid(&self.request_id, "runtime service recovery request id")?;
        validate_lower_hex(&self.config_sha256, "runtime service recovery config SHA-256", 64)?;
        validate_lower_hex(&self.owner_sha256, "runtime service recovery owner SHA-256", 64)?;
        validate_lower_hex(&self.launch_sha256, "runtime service recovery launch SHA-256", 64)?;
        validate_descriptor(&self.expected_owner)?;
        validate_canonical_uuid(
            &self.expected_owner.owner_token,
            "runtime service recovery owner token",
        )?;
        validate_canonical_uuid(
            &self.expected_owner.process_start_token,
            "runtime service recovery process-start token",
        )?;
        if self.expected_owner.state != RuntimeServiceState::Unknown {
            bail!("runtime service recovery requires an unknown expected owner");
        }
        Ok(())
    }
}

/// Durable result of a controlled recovery.  `status=prepared` is an
/// intermediate crash-recovery marker; successful public completion is always
/// `status=recovered` and `outcome=failed` because an Unknown owner cannot be
/// retroactively proven Drained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceRecoveryReceipt {
    pub schema_version: String,
    pub request_id: String,
    pub request_sha256: String,
    pub status: String,
    pub outcome: String,
    pub target_id: String,
    pub config_sha256: String,
    pub owner_sha256_before: String,
    pub owner_state_after: String,
    pub owner_sha256_after: String,
    pub archived_evidence_path: String,
    pub archived_evidence_sha256: String,
    pub archived_files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archived_absent_sources: BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>,
    pub historical_build_commit: String,
    pub historical_build_snapshot: String,
    pub executor_build_commit: String,
    pub executor_build_snapshot: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

/// Identifies which immutable application configuration was observed while
/// recovering a stopped runtime namespace. The bytes are pinned separately
/// from the parsed configuration because JSON formatting is part of the
/// operator authorization boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeServiceApplicationPin {
    ExternalOnly { raw_sha256: String },
    Persisted { raw_sha256: String },
}

impl RuntimeServiceApplicationPin {
    fn validate(&self) -> Result<()> {
        let digest = match self {
            Self::ExternalOnly { raw_sha256 } | Self::Persisted { raw_sha256 } => raw_sha256,
        };
        validate_lower_hex(digest, "runtime service application SHA-256", 64)
    }
}

/// One container in the operator's Docker inspection manifest. The native
/// service does not infer service identity from a container name; all fields
/// are explicitly pinned and matched against the teardown attestation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceContainerPin {
    pub container_id: String,
    pub image_id: String,
    pub config_sha256: String,
    pub service: String,
    pub compose_project: String,
    pub private_pid_namespace: bool,
    pub host_pid: bool,
    pub device_requests_sha256: String,
}

impl RuntimeServiceContainerPin {
    fn validate(&self) -> Result<()> {
        validate_lower_hex(
            &self.container_id,
            "runtime service container id",
            64,
        )?;
        let image_digest = self
            .image_id
            .strip_prefix("sha256:")
            .context("runtime service container image id must use sha256 identity")?;
        validate_lower_hex(
            image_digest,
            "runtime service container image digest",
            64,
        )?;
        validate_lower_hex(
            &self.config_sha256,
            "runtime service container config SHA-256",
            64,
        )?;
        validate_text(
            &self.service,
            "runtime service container service",
            CONTAINER_RECOVERY_MAX_TEXT_BYTES,
        )?;
        validate_text(
            &self.compose_project,
            "runtime service container Compose project",
            CONTAINER_RECOVERY_MAX_TEXT_BYTES,
        )?;
        validate_lower_hex(
            &self.device_requests_sha256,
            "runtime service container device request SHA-256",
            64,
        )?;
        if !self.private_pid_namespace || self.host_pid {
            bail!(
                "runtime service container recovery requires a private PID namespace without host PID"
            );
        }
        Ok(())
    }
}

/// Operator-authorized proof request for an already stopped Docker runtime
/// namespace. This is intentionally independent from
/// `RuntimeServiceRecoveryRequest`: a Ready owner is never accepted by the
/// legacy Unknown-owner path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceContainerRecoveryRequest {
    pub schema_version: String,
    pub request_id: String,
    pub config_sha256: String,
    pub owner_sha256: String,
    pub launch_sha256: String,
    pub expected_owner: RuntimeServiceOwnerDescriptor,
    pub store_root_sha256: String,
    pub application: RuntimeServiceApplicationPin,
    pub ledger_root_sha256: String,
    pub ledger_snapshot_sha256: String,
    pub docker_engine_id_sha256: String,
    pub docker_manifest_sha256: String,
    /// Digest of the immutable stop journal that records the prior owner
    /// proof. The native core never invents this evidence after teardown.
    pub prior_ready_owner_proof_sha256: String,
    pub device_release_resource_id: String,
    pub device_release_mapping_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_release_gpu_uuid: Option<String>,
    pub containers: Vec<RuntimeServiceContainerPin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_cancelled_runs: Option<Vec<retained_cancelled_runs::RetainedCancelledRunPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_terminal_runs: Option<Vec<retained_terminal_runs::RetainedTerminalRunPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retained_held_manual_runs: Option<Vec<retained_held_manual_runs::RetainedHeldManualRunPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_attempt_histories")]
    pub retained_attempt_histories: Option<Vec<retained_attempt_histories::RetainedAttemptHistoryPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_pending_inboxes")]
    pub retained_pending_inboxes: Option<Vec<retained_pending_inboxes::RetainedPendingInboxPin>>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_absent_inboxes")]
    pub retained_absent_inboxes: Option<Vec<retained_pending_inboxes::RetainedAbsentInboxPin>>,
}

// Absence preserves old requests; explicit null is not an alternate way to
// carry the v5-only field through an older schema.
fn deserialize_attempt_histories<'de, D>(deserializer: D) -> std::result::Result<Option<Vec<retained_attempt_histories::RetainedAttemptHistoryPin>>, D::Error>
where D: serde::Deserializer<'de> {
    Vec::<retained_attempt_histories::RetainedAttemptHistoryPin>::deserialize(deserializer).map(Some)
}

fn deserialize_pending_inboxes<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Vec<retained_pending_inboxes::RetainedPendingInboxPin>>, D::Error> {
    Vec::<retained_pending_inboxes::RetainedPendingInboxPin>::deserialize(d).map(Some)
}

fn deserialize_absent_inboxes<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Vec<retained_pending_inboxes::RetainedAbsentInboxPin>>, D::Error> {
    Vec::<retained_pending_inboxes::RetainedAbsentInboxPin>::deserialize(d).map(Some)
}

impl RuntimeServiceContainerRecoveryRequest {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7)
            && self.retained_attempt_histories.is_some()
        { bail!("attempt-history pins require the separate v5 recovery contract"); }
        if !matches!(self.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7)
            && self.retained_held_manual_runs.is_some()
        { bail!("held-manual run pins require the separate v4 recovery contract"); }
        if !matches!(self.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7) && self.retained_pending_inboxes.is_some() { bail!("pending inbox pins require v6"); }
        if self.schema_version != RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 && self.retained_absent_inboxes.is_some() { bail!("absent inbox pins require v7"); }
        let retains_runs = match self.schema_version.as_str() {
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA
                if self.retained_cancelled_runs.is_none()
                    && self.retained_terminal_runs.is_none() =>
            {
                false
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA => {
                bail!("v1 runtime service container recovery request cannot retain run pins")
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2 => {
                if self.retained_terminal_runs.is_some() {
                    bail!("v2 runtime service container recovery request cannot retain terminal runs");
                }
                let pins = self.retained_cancelled_runs.as_deref().context(
                    "v2 runtime service container recovery request requires retained cancelled-run pins",
                )?;
                validate_retained_cancelled_run_pins(pins)?;
                true
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3 => {
                if self.retained_cancelled_runs.is_some() {
                    bail!("v3 runtime service container recovery request cannot retain cancelled runs");
                }
                let pins = self.retained_terminal_runs.as_deref().context(
                    "v3 runtime service container recovery request requires retained terminal-run pins",
                )?;
                validate_retained_terminal_run_pins(pins)?;
                true
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4 => {
                if self.retained_cancelled_runs.is_some() { bail!("v4 cannot carry the cancelled-only list"); }
                let terminal = self.retained_terminal_runs.as_deref().context("v4 requires an explicit terminal subset, including an empty list")?;
                let held = self.retained_held_manual_runs.as_deref().context("v4 requires an explicit held-manual subset")?;
                retained_manual_held_run_ids(terminal, held)?;
                true
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 => {
                if self.retained_cancelled_runs.is_some() { bail!("v5 cannot carry the cancelled-only list"); }
                let terminal = self.retained_terminal_runs.as_deref().context("v5 requires an explicit terminal subset")?;
                let held = self.retained_held_manual_runs.as_deref().context("v5 requires an explicit held-manual subset")?;
                retained_manual_held_run_ids(terminal, held)?;
                let histories = self.retained_attempt_histories.as_deref().context("v5 requires explicit attempt-history pins")?;
                retained_attempt_histories::validate_pins(histories, terminal)?;
                if matches!(self.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7) { retained_pending_inboxes::validate_pins(self.retained_pending_inboxes.as_deref().context("v6 requires pending inbox pins")?, terminal)?; }
                if self.schema_version == RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 {
                    retained_pending_inboxes::validate_absent_pins(self.retained_absent_inboxes.as_deref().context("v7 requires absent inbox pins")?, terminal, self.retained_pending_inboxes.as_deref().context("v7 requires pending pins")?, histories)?;
                }
                true
            }
            _ => bail!("unsupported runtime service container recovery request schema"),
        };
        validate_canonical_uuid(&self.request_id, "runtime service container recovery request id")?;
        for (digest, field) in [
            (&self.config_sha256, "runtime service container recovery config SHA-256"),
            (&self.owner_sha256, "runtime service container recovery owner SHA-256"),
            (&self.launch_sha256, "runtime service container recovery launch SHA-256"),
            (&self.store_root_sha256, "runtime service container recovery store-root SHA-256"),
            (&self.ledger_root_sha256, "runtime service container recovery ledger-root SHA-256"),
            (
                &self.ledger_snapshot_sha256,
                "runtime service container recovery ledger snapshot SHA-256",
            ),
            (
                &self.docker_engine_id_sha256,
                "runtime service container recovery Docker engine SHA-256",
            ),
            (
                &self.docker_manifest_sha256,
                "runtime service container recovery Docker manifest SHA-256",
            ),
            (
                &self.prior_ready_owner_proof_sha256,
                "runtime service container recovery prior-ready proof SHA-256",
            ),
            (
                &self.device_release_mapping_sha256,
                "runtime service container recovery device mapping SHA-256",
            ),
        ] {
            validate_lower_hex(digest, field, 64)?;
        }
        self.application.validate()?;
        validate_descriptor(&self.expected_owner)?;
        validate_canonical_uuid(
            &self.expected_owner.owner_token,
            "runtime service container recovery owner token",
        )?;
        validate_canonical_uuid(
            &self.expected_owner.process_start_token,
            "runtime service container recovery process-start token",
        )?;
        if !matches!(
            self.expected_owner.state,
            RuntimeServiceState::Ready | RuntimeServiceState::Unknown
        ) {
            bail!(
                "runtime service container recovery requires a Ready or Unknown expected owner"
            );
        }
        if retains_runs {
            require_recoverable_owner_identity_v2(&self.expected_owner)?;
        } else {
            require_recoverable_owner_identity(&self.expected_owner)?;
        }
        validate_text(
            &self.device_release_resource_id,
            "runtime service container recovery device resource id",
            CONTAINER_RECOVERY_MAX_TEXT_BYTES,
        )?;
        if let Some(gpu_uuid) = self.device_release_gpu_uuid.as_deref() {
            validate_text(
                gpu_uuid,
                "runtime service container recovery GPU UUID",
                CONTAINER_RECOVERY_MAX_TEXT_BYTES,
            )?;
        }
        if self.containers.len() != 2 {
            bail!(
                "runtime service container recovery requires exactly backend and frontend containers"
            );
        }
        let mut ids = BTreeSet::new();
        let mut services = BTreeSet::new();
        let mut compose_project: Option<&str> = None;
        for container in &self.containers {
            container.validate()?;
            if let Some(expected_project) = compose_project {
                if expected_project != container.compose_project {
                    bail!(
                        "runtime service container recovery spans multiple Compose projects"
                    );
                }
            } else {
                compose_project = Some(container.compose_project.as_str());
            }
            if !ids.insert(container.container_id.as_str()) {
                bail!("runtime service container recovery repeats a container id");
            }
            if !services.insert(container.service.as_str()) {
                bail!("runtime service container recovery repeats a Compose service");
            }
        }
        if !services.contains("backend") || !services.contains("frontend") {
            bail!(
                "runtime service container recovery must pin exactly backend and frontend services"
            );
        }
        Ok(())
    }

    /// Digest of the canonical request value. The recovery entry point also
    /// receives the digest of the exact request file bytes, so formatting
    /// changes cannot replay an earlier operator authorization.
    pub fn canonical_sha256(&self) -> Result<String> {
        self.validate()?;
        Ok(crate::canonical_json_sha256(&serde_json::to_value(self)?))
    }
}

fn validate_retained_cancelled_run_pins(
    pins: &[retained_cancelled_runs::RetainedCancelledRunPin],
) -> Result<()> {
    if pins.is_empty() || pins.len() > retained_cancelled_runs::MAX_RETAINED_CANCELLED_RUN_PINS {
        bail!(
            "retained cancelled-run pin count must be between 1 and {}",
            retained_cancelled_runs::MAX_RETAINED_CANCELLED_RUN_PINS
        );
    }
    let mut run_ids = BTreeSet::new();
    for pin in pins {
        validate_store_id(&pin.run_id).context("retained cancelled-run pin id")?;
        validate_lower_hex(
            &pin.run_intent_sha256,
            "retained cancelled-run intent SHA-256",
            64,
        )?;
        validate_lower_hex(
            &pin.run_catalog_sha256,
            "retained cancelled-run catalog SHA-256",
            64,
        )?;
        if !run_ids.insert(pin.run_id.as_str()) {
            bail!("retained cancelled-run pins contain a duplicate run id");
        }
    }
    Ok(())
}

fn validate_retained_terminal_run_pins(
    pins: &[retained_terminal_runs::RetainedTerminalRunPin],
) -> Result<()> {
    if pins.is_empty() || pins.len() > retained_cancelled_runs::MAX_RETAINED_CANCELLED_RUN_PINS {
        bail!(
            "retained terminal-run pin count must be between 1 and {}",
            retained_cancelled_runs::MAX_RETAINED_CANCELLED_RUN_PINS
        );
    }
    let mut run_ids = BTreeSet::new();
    for pin in pins {
        validate_store_id(&pin.run_id).context("retained terminal-run pin id")?;
        validate_lower_hex(
            &pin.run_intent_sha256,
            "retained terminal-run intent SHA-256",
            64,
        )?;
        validate_lower_hex(
            &pin.run_catalog_sha256,
            "retained terminal-run catalog SHA-256",
            64,
        )?;
        if let Some(digest) = pin.artifact_catalog_sha256.as_deref() {
            validate_lower_hex(digest, "retained terminal-run artifact-catalog SHA-256", 64)?;
        }
        if !run_ids.insert(pin.run_id.as_str()) {
            bail!("retained terminal-run pins contain a duplicate run id");
        }
    }
    Ok(())
}

/// Validate only request shape and return the exact disjoint union IDs.
/// No caller-supplied byte budget or policy override is part of this contract.
fn retained_manual_held_run_ids(
    terminal: &[retained_terminal_runs::RetainedTerminalRunPin],
    held: &[retained_held_manual_runs::RetainedHeldManualRunPin],
) -> Result<BTreeSet<String>> {
    let total = terminal
        .len()
        .checked_add(held.len())
        .context("v4 retained-run count overflow")?;
    if held.is_empty() || total > retained_cancelled_runs::MAX_RETAINED_CANCELLED_RUN_PINS {
        bail!("v4 requires at least one held-manual run and at most 128 combined runs");
    }
    if !terminal.is_empty() {
        validate_retained_terminal_run_pins(terminal)?;
    }
    let mut ids = terminal
        .iter()
        .map(|pin| pin.run_id.clone())
        .collect::<BTreeSet<_>>();
    for pin in held {
        validate_store_id(&pin.run_id).context("held-manual run pin id")?;
        validate_lower_hex(&pin.run_intent_sha256, "held-manual intent SHA-256", 64)?;
        validate_lower_hex(&pin.run_catalog_sha256, "held-manual catalog SHA-256", 64)?;
        // The required non-optional enum has exactly this one serde value.
        match pin.start_release {
            retained_held_manual_runs::TypedExpectedAbsent::Absent => {}
        }
        if !ids.insert(pin.run_id.clone()) {
            bail!("v4 terminal and held-manual subsets must have unique disjoint run IDs");
        }
    }
    Ok(ids)
}

/// Recovery callers invoke this under the native startup/launch/owner/store/
/// ledger guards. Read-only inspection may also use it against an isolated,
/// stable snapshot. It preserves every run, start release and checkpoint;
/// only a recovery caller's later owner transition may write state.
fn validate_manual_held_union(
    store: &SessionStore,
    terminal: &[retained_terminal_runs::RetainedTerminalRunPin],
    held: &[retained_held_manual_runs::RetainedHeldManualRunPin],
) -> Result<BTreeSet<String>> {
    validate_retained_union(store, terminal, held, None, &[], &[])
}

fn validate_attempt_history_union(
    store: &SessionStore,
    terminal: &[retained_terminal_runs::RetainedTerminalRunPin],
    held: &[retained_held_manual_runs::RetainedHeldManualRunPin],
    histories: &[retained_attempt_histories::RetainedAttemptHistoryPin],
) -> Result<BTreeSet<String>> {
    retained_attempt_histories::validate_pins(histories, terminal)?;
    validate_retained_union(store, terminal, held, Some(histories), &[], &[])
}

fn validate_retained_union(
    store: &SessionStore,
    terminal: &[retained_terminal_runs::RetainedTerminalRunPin],
    held: &[retained_held_manual_runs::RetainedHeldManualRunPin],
    histories: Option<&[retained_attempt_histories::RetainedAttemptHistoryPin]>,
    pending: &[retained_pending_inboxes::RetainedPendingInboxPin],
    absent: &[retained_pending_inboxes::RetainedAbsentInboxPin],
) -> Result<BTreeSet<String>> {
    let expected = retained_manual_held_run_ids(terminal, held)?;
    let mut budget = if histories.is_some() { retained_cancelled_runs::ReadBudget::for_attempt_history_v5() }
        else { retained_cancelled_runs::ReadBudget::for_manual_held_v4() };
    if let Some(histories) = histories { retained_attempt_histories::validate_inventory(store, histories, &mut budget)?; }
    let actual = retained_cancelled_runs::list_run_inventory(store, &mut budget)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    if actual != expected {
        bail!("v4 retained subsets do not exactly cover the durable run inventory");
    }
    let held_facts = retained_held_manual_runs::validate_held_manual_runs_subset_with_budget(
        store,
        held,
        &mut budget,
    )?;
    let mut refs = held_facts.referenced_object_refs;
    let terminal_tasks = if let Some(histories) = histories {
        retained_terminal_runs::validate_terminal_runs_subset_with_absences(store, terminal, &mut budget, &mut refs, histories, pending, absent)?
    } else {
        retained_terminal_runs::validate_terminal_runs_subset(store, terminal, &mut budget, &mut refs)?
    };
    let total_tasks = held_facts
        .task_count
        .checked_add(terminal_tasks)
        .context("v4 retained task count overflow")?;
    if total_tasks > retained_cancelled_runs::MAX_RETAINED_CANCELLED_TASKS {
        bail!("v4 combined retained subsets exceed the task limit");
    }
    // Pins may belong to either subset, including held prepared-field CAS.
    // This must run once on their union, never independently on a partial set.
    retained_cancelled_runs::validate_run_cas_pins(store, &refs, &mut budget)?;
    let final_inventory = retained_cancelled_runs::list_run_inventory(store, &mut budget)?
        .into_iter()
        .collect::<BTreeSet<_>>();
    if final_inventory != expected {
        bail!("v4 durable run inventory changed before recovery");
    }
    if let Some(histories) = histories { retained_attempt_histories::validate_inventory(store, histories, &mut budget)?; }
    Ok(expected)
}

/// Durable result of a Docker namespace recovery. `failed` is the resulting
/// owner state; it means the previous owner is no longer admitted, never that
/// the old children were observed to drain successfully.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceContainerRecoveryReceipt {
    pub schema_version: String,
    pub request_id: String,
    pub request_sha256: String,
    pub status: String,
    pub outcome: String,
    pub target_id: String,
    pub config_sha256: String,
    pub owner_state_before: String,
    pub owner_sha256_before: String,
    pub owner_state_after: String,
    pub owner_sha256_after: String,
    pub store_root_sha256: String,
    pub application: RuntimeServiceApplicationPin,
    pub ledger_root_sha256: String,
    pub ledger_snapshot_sha256: String,
    pub attestation_sha256: String,
    pub docker_manifest_sha256: String,
    pub prior_ready_owner_proof_sha256: String,
    pub device_release_mapping_sha256: String,
    pub archived_evidence_path: String,
    pub archived_evidence_sha256: String,
    pub archived_files: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub archived_absent_sources: BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>,
    pub historical_build_commit: String,
    pub historical_build_snapshot: String,
    pub executor_build_commit: String,
    pub executor_build_snapshot: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

impl RuntimeServiceContainerRecoveryReceipt {
    fn validate(&self) -> Result<()> {
        if self.schema_version != RUNTIME_SERVICE_CONTAINER_RECOVERY_SCHEMA {
            bail!("unsupported runtime service container recovery receipt schema");
        }
        validate_canonical_uuid(&self.request_id, "runtime service container recovery receipt id")?;
        validate_store_id(&self.target_id).context("runtime service container recovery target id")?;
        validate_lower_hex(&self.request_sha256, "runtime service container recovery request SHA-256", 64)?;
        validate_lower_hex(&self.config_sha256, "runtime service container recovery config SHA-256", 64)?;
        validate_lower_hex(&self.owner_sha256_before, "runtime service container recovery owner SHA-256", 64)?;
        validate_lower_hex(&self.owner_sha256_after, "runtime service container recovery result owner SHA-256", 64)?;
        validate_lower_hex(&self.store_root_sha256, "runtime service container recovery store-root SHA-256", 64)?;
        validate_lower_hex(&self.ledger_root_sha256, "runtime service container recovery ledger-root SHA-256", 64)?;
        validate_lower_hex(&self.ledger_snapshot_sha256, "runtime service container recovery ledger snapshot SHA-256", 64)?;
        validate_lower_hex(&self.attestation_sha256, "runtime service container recovery attestation SHA-256", 64)?;
        validate_lower_hex(&self.docker_manifest_sha256, "runtime service container recovery Docker manifest SHA-256", 64)?;
        validate_lower_hex(
            &self.prior_ready_owner_proof_sha256,
            "runtime service container recovery prior-ready proof SHA-256",
            64,
        )?;
        validate_lower_hex(
            &self.device_release_mapping_sha256,
            "runtime service container recovery device mapping SHA-256",
            64,
        )?;
        validate_lower_hex(&self.archived_evidence_sha256, "runtime service container recovery archive SHA-256", 64)?;
        validate_lower_hex(&self.historical_build_commit, "runtime service historical build commit", 40)?;
        validate_lower_hex(&self.historical_build_snapshot, "runtime service historical build snapshot", 64)?;
        validate_lower_hex(&self.executor_build_commit, "runtime service recovery executor build commit", 40)?;
        validate_lower_hex(&self.executor_build_snapshot, "runtime service recovery executor build snapshot", 64)?;
        self.application.validate()?;
        if !matches!(self.owner_state_before.as_str(), "ready" | "unknown") {
            bail!("runtime service container recovery has an unsupported owner-before state");
        }
        if self.owner_state_after != "failed" {
            bail!("runtime service container recovery owner state must be failed");
        }
        if !matches!(
            self.outcome.as_str(),
            "empty_namespace_recovered"
                | "retained_cancelled_runs_recovered"
                | "retained_terminal_runs_recovered"
                | "retained_manual_held_runs_recovered"
                | "retained_attempt_history_recovered"
                | "retained_pending_inboxes_recovered"
                | "retained_absent_inboxes_recovered"
        ) {
            bail!("runtime service container recovery has an unsupported outcome");
        }
        if !matches!(self.status.as_str(), "prepared" | "recovered") {
            bail!("runtime service container recovery receipt has unsupported status");
        }
        if (self.status == "recovered") != self.completed_at.is_some() {
            bail!("runtime service container recovery completion timestamp mismatch");
        }
        let archive_path = Path::new(&self.archived_evidence_path);
        if !archive_path.is_absolute()
            || archive_path.components().any(|component| {
                matches!(component, std::path::Component::ParentDir)
            })
            || self.archived_evidence_path.chars().any(char::is_control)
        {
            bail!("runtime service container recovery archive path must be absolute and bounded");
        }
        if self.archived_files.is_empty()
            || self.archived_files.len() + self.archived_absent_sources.len()
                > MAX_RECOVERY_ARCHIVED_FILES
        {
            bail!("runtime service container recovery archive inventory is invalid");
        }
        for source in self.archived_absent_sources.keys() {
            validate_recovery_absent_source_path(source)?;
        }
        for (source, digest) in &self.archived_files {
            validate_recovery_archived_source_path(source)?;
            validate_lower_hex(digest, "runtime service container archived file SHA-256", 64)?;
        }
        if self.archived_files.keys().any(|source| {
            self.archived_absent_sources.contains_key(source)
        }) {
            bail!("runtime service container archive source is both present and absent");
        }
        if !self
            .archived_files
            .contains_key(CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY)
        {
            bail!("runtime service container archive is missing raw configuration bytes");
        }
        Ok(())
    }
}

impl RuntimeServiceRecoveryReceipt {
    fn validate(&self) -> Result<()> {
        if self.schema_version != RUNTIME_SERVICE_RECOVERY_SCHEMA {
            bail!("unsupported runtime service recovery receipt schema");
        }
        validate_canonical_uuid(&self.request_id, "runtime service recovery receipt id")?;
        validate_lower_hex(&self.request_sha256, "runtime service recovery request SHA-256", 64)?;
        validate_lower_hex(&self.config_sha256, "runtime service recovery config SHA-256", 64)?;
        validate_lower_hex(
            &self.owner_sha256_before,
            "runtime service recovery owner SHA-256",
            64,
        )?;
        if self.owner_state_after != "failed" {
            bail!("runtime service recovery owner state must be failed");
        }
        validate_lower_hex(
            &self.owner_sha256_after,
            "runtime service recovery result SHA-256",
            64,
        )?;
        validate_lower_hex(
            &self.archived_evidence_sha256,
            "runtime service recovery archive SHA-256",
            64,
        )?;
        validate_lower_hex(
            &self.historical_build_commit,
            "runtime service historical build commit",
            40,
        )?;
        validate_lower_hex(
            &self.historical_build_snapshot,
            "runtime service historical build snapshot",
            64,
        )?;
        validate_lower_hex(
            &self.executor_build_commit,
            "runtime service recovery executor build commit",
            40,
        )?;
        validate_lower_hex(
            &self.executor_build_snapshot,
            "runtime service recovery executor build snapshot",
            64,
        )?;
        let archive_path = Path::new(&self.archived_evidence_path);
        if !archive_path.is_absolute()
            || archive_path
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
            || self.archived_evidence_path.chars().any(char::is_control)
        {
            bail!("runtime service recovery archive path must be absolute and bounded");
        }
        if !matches!(self.status.as_str(), "prepared" | "recovered") {
            bail!("runtime service recovery receipt has unsupported status");
        }
        if self.outcome != "failed" {
            bail!("runtime service recovery outcome must be failed");
        }
        if (self.status == "recovered") != self.completed_at.is_some() {
            bail!("runtime service recovery receipt completion timestamp mismatch");
        }
        if self.archived_files.len() + self.archived_absent_sources.len()
            < RECOVERY_MANDATORY_ARCHIVED_FILES
            || self.archived_files.len() + self.archived_absent_sources.len()
                > MAX_RECOVERY_ARCHIVED_FILES
        {
            bail!("runtime service recovery archive evidence has an incomplete inventory");
        }
        if self
            .archived_files
            .keys()
            .any(|source| self.archived_absent_sources.contains_key(source))
        {
            bail!("runtime recovery archive source is both present and absent");
        }
        for source in self.archived_absent_sources.keys() {
            validate_recovery_absent_source_path(source)?;
        }
        if !self
            .archived_files
            .contains_key(RECOVERY_ARCHIVED_CONFIGURATION_KEY)
        {
            bail!("runtime service recovery archive is missing raw configuration bytes");
        }
        for (relative, digest) in &self.archived_files {
            validate_recovery_archived_source_path(relative)?;
            validate_lower_hex(digest, "runtime service archived file SHA-256", 64)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceChild {
    pub role: String,
    pub pid: u32,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceOwnerDescriptor {
    pub schema_version: String,
    pub owner_token: String,
    pub process_start_token: String,
    pub pid: u32,
    pub host: String,
    pub target_id: String,
    pub protocol: String,
    pub state: RuntimeServiceState,
    pub acquired_at: DateTime<Utc>,
    pub heartbeat_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_pool_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation_pool_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compute_pool_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preparation_pool_id: Option<String>,
    pub children: Vec<RuntimeServiceChild>,
}

/// The native lock and the last durable owner descriptor.
///
/// Dropping this value releases only the native file lock.  It deliberately
/// does not publish `drained`, `failed`, or any other synthetic terminal state.
pub struct RuntimeServiceOwner {
    _lock: File,
    descriptor_path: PathBuf,
    descriptor: RuntimeServiceOwnerDescriptor,
}

/// Holds the existing owner lock while a guarded terminal operation observes
/// and reconciles the matching owner descriptor. A missing or corrupt lock is
/// an error; `None` means another process still owns the native lock.
pub struct RuntimeServiceOwnerLockGuard {
    _lock: File,
    root: PathBuf,
}

impl RuntimeServiceOwnerLockGuard {
    /// Finish only a proof-backed successful-worker namespace recovery. The
    /// task remains successful; the old service owner failed, with unknown exits.
    pub fn finish_succeeded_namespace_recovery(
        &self, store: &SessionStore, expected: &RuntimeServiceOwnerDescriptor,
        before_sha256: &str, request: &crate::SucceededWorkerNamespaceTeardownRequest,
        attestation: &crate::SucceededWorkerNamespaceTeardownAttestation,
        ledger: &crate::host_resource_ledger::HostResourceLedger,
        candidate: Option<&crate::SucceededRecoveryCandidateStorage>,
    ) -> Result<()> {
        validate_descriptor(expected)?;
        #[cfg(not(target_os="linux"))]
        bail!("succeeded namespace owner recovery requires Linux");
        #[cfg(target_os="linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let lock_path=checked_path(store.root(),RUNTIME_SERVICE_OWNER_LOCK_PATH)?;
            reject_link(&lock_path)?;
            let actual=fs::metadata(lock_path)?;
            let held=self._lock.metadata()?;
            if actual.dev()!=held.dev() || actual.ino()!=held.ino()
                || fs::read_link("/proc/self/ns/pid")?.to_string_lossy()!=attestation.new_pid_namespace {
                bail!("namespace owner recovery is not holding this store's owner lock in the replacement namespace");
            }
            ledger.with_succeeded_namespace_teardown_release_fence(store,request,attestation,candidate, |_| {
                let path=checked_path(store.root(),RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
                let current=read_stable_regular_path(&path,MAX_RECOVERY_REQUEST_BYTES,"namespace owner")?;
                let mut failed=expected.clone();
                failed.state=RuntimeServiceState::Failed;
                failed.control_address=None;
                failed.children.clear();
                validate_descriptor(&failed)?;
                let after=serde_json::to_vec_pretty(&failed)?;
                if current!=after && (crate::hex_sha256(&current)!=before_sha256
                    || serde_json::from_slice::<RuntimeServiceOwnerDescriptor>(&current)?!=*expected) {
                    bail!("namespace owner changed before the exact recovery transition");
                }
                let receipt=serde_json::to_vec(&serde_json::json!({
                    "schema_version":"runtime_service_succeeded_namespace_owner_recovery.v1",
                    "teardown_request_sha256":request.request_sha256()?,"attestation_sha256":attestation.sha256()?,
                    "owner_sha256_before":before_sha256,"owner_sha256_after":crate::hex_sha256(&after),
                    "task_outcome":"succeeded","process_exit_status":"unknown","solve_replayed":false}))?;
                let relative=format!("runtime-services/succeeded-namespace-recovery/{}/owner-transition.json",request.request_id);
                let receipt_path=create_parent(store.root(),&relative)?;
                let mut options=OpenOptions::new();
                options.write(true).create_new(true);
                use std::os::unix::fs::OpenOptionsExt;
                options.custom_flags(libc::O_NOFOLLOW);
                match options.open(&receipt_path) {
                    Ok(mut file)=>{file.write_all(&receipt)?;file.sync_all()?;crate::durability::sync_directory(receipt_path.parent().context("owner recovery parent absent")?)?;},
                    Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{
                        if read_stable_regular_path(&receipt_path,MAX_RECOVERY_REQUEST_BYTES,"owner recovery receipt")?!=receipt {
                            bail!("namespace owner recovery receipt differs from the immutable transition");
                        }
                    },
                    Err(e)=>return Err(e.into()),
                }
                // Exact replay can observe cached bytes after an interrupted
                // fsync. Re-establish file and directory durability before owner.
                let mut durable_options=OpenOptions::new();
                durable_options.read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);
                let mut durable=durable_options.open(&receipt_path)?;
                let held=durable.metadata()?;
                let named=fs::symlink_metadata(&receipt_path)?;
                if !held.is_file() || held.nlink()!=1 || held.dev()!=named.dev() || held.ino()!=named.ino()
                    || read_bounded_from_file(&mut durable,MAX_RECOVERY_REQUEST_BYTES,"durable namespace owner receipt")?!=receipt {
                    bail!("namespace owner recovery receipt inode or bytes changed");
                }
                durable.sync_all()?;
                crate::durability::sync_directory(receipt_path.parent().context("owner recovery parent absent")?)?;
                let mut ancestor=receipt_path.parent().context("owner recovery parent absent")?;
                loop {
                    crate::durability::sync_directory(ancestor)?;
                    if ancestor==store.root() {break;}
                    ancestor=ancestor.parent().context("owner recovery archive escaped store")?;
                }
                if current!=after {persist_descriptor(&path,&failed)?;}
                if read_stable_regular_path(&path,MAX_RECOVERY_REQUEST_BYTES,"recovered namespace owner")?!=after {
                    bail!("namespace owner recovery publication differs");
                }
                Ok(())
            })
        }
    }

    /// Try to hold the existing owner lock without creating it.
    pub fn try_acquire_existing(root: &Path) -> Result<Option<Self>> {
        let path = checked_path(root, RUNTIME_SERVICE_OWNER_LOCK_PATH)?;
        Ok(try_open_existing_owner_lock(&path)?.map(|lock| Self { _lock: lock, root: root.to_path_buf() }))
    }

    /// A separate operational transition after a claimed interruption. It
    /// retains genuine child statuses and never publishes a drain or exit.
    /// The caller continues to hold startup/launch fencing across this call.
    pub fn acknowledge_claimed_interruption(
        &self, store: &SessionStore, expected: &RuntimeServiceOwnerDescriptor,
        receipt: &crate::host_resource_ledger::ClaimedWorkerInterruptionReceipt,
        ledger: &crate::host_resource_ledger::HostResourceLedger,
    ) -> Result<()> {
        use crate::host_resource_ledger::{HostReservationOwner, HostResourceReservationState};
        receipt.validate()?;
        validate_descriptor(expected)?;
        if store.root() != self.root.as_path() || expected.state != RuntimeServiceState::Unknown
            || expected.children.len() != 2
            || expected.children.iter().map(|child| child.role.as_str()).collect::<BTreeSet<_>>()
                != BTreeSet::from(["compute", "preparation"])
            || expected.children.iter().any(|child| !matches!(child.status.as_str(), "exited_success" | "exited_failure"))
        {
            bail!("claimed interruption requires the locked exact Unknown owner with retained terminal children");
        }
        // Reading the ledger validates its immutable v3 release proof first.
        let snapshot = ledger.read()?;
        ledger.verify_completed_claimed_interruption(receipt)?;
        let id = &receipt.request.identity;
        let released = snapshot.reservations.iter().find(|row|
            row.identity.store_id == id.store_id && row.identity.run_id == id.run_id
                && row.identity.task_id == id.task_id && row.identity.resource_id == id.resource_id
                && row.identity.lease_token == id.lease_token
                && row.identity.owner == (HostReservationOwner::Solver {
                    attempt_id: id.attempt_id.clone(), ownership_epoch: id.ownership_epoch,
                })) .context("claimed interruption owner acknowledgement lacks exact reservation")?;
        if released.state != HostResourceReservationState::Released
            || snapshot.reservations.iter().any(|row| row.state != HostResourceReservationState::Released)
            || store.read_claimed_worker_interruption(&id.run_id, &receipt.request.request_id)?.as_ref() != Some(receipt)
        {
            bail!("claimed interruption owner acknowledgement requires its complete durable release");
        }
        let _store = store.write_transaction()?;
        let owner_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
        let current_bytes = read_stable_regular_path(&owner_path, MAX_RECOVERY_REQUEST_BYTES, "claimed interruption owner")?;
        let current: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&current_bytes)?;
        let mut after = expected.clone();
        after.state = RuntimeServiceState::Failed;
        validate_descriptor(&after)?;
        let prefix = format!("runtime-services/claimed-worker-interruptions/{}", receipt.request.request_id);
        let before_relative = format!("{prefix}/owner-before.json");
        if current == *expected {
            if crate::hex_sha256(&current_bytes) != receipt.request.pins.owner_sha256 {
                bail!("claimed interruption owner-before CAS differs");
            }
            create_parent(store.root(), &before_relative)?;
            crate::host_resource_ledger::publish_immutable_exact(store.root(), &before_relative,
                &current_bytes, MAX_RECOVERY_REQUEST_BYTES)?;
        } else if current != after {
            bail!("claimed interruption owner changed before acknowledgement");
        }
        let archived = crate::repository_path::read_bounded_regular_file(store.root(),
            &before_relative, MAX_RECOVERY_REQUEST_BYTES)?;
        if crate::hex_sha256(&archived) != receipt.request.pins.owner_sha256
            || serde_json::from_slice::<RuntimeServiceOwnerDescriptor>(&archived)? != *expected
        {
            bail!("claimed interruption archived owner differs");
        }
        let ack_relative = format!("{prefix}/acknowledgement.json");
        let ack = serde_json::to_vec(&serde_json::json!({
            "schema_version": "runtime_service_claimed_interruption_ack.v1",
            "request_sha256": receipt.request.sha256()?, "receipt_sha256": receipt.sha256()?,
            "owner_before_sha256": receipt.request.pins.owner_sha256,
            "owner_after": after, "reason": "interrupted-no-final-state",
            "solve_replayed": false, "final_state_available": false,
        }))?;
        create_parent(store.root(), &ack_relative)?;
        crate::host_resource_ledger::publish_immutable_exact(store.root(), &ack_relative, &ack, MAX_RECOVERY_RECEIPT_BYTES)?;
        persist_descriptor(&owner_path, &after)
    }
}

impl RuntimeServiceOwner {
    /// Acquire the single service owner for the complete session store.
    ///
    /// A previous `starting`, `ready`, `draining`, or `unknown` descriptor is
    /// never taken over automatically, even when its native lock is currently
    /// free.  Controlled recovery is intentionally a later operation.
    pub fn acquire(store: &SessionStore, target_id: &str) -> Result<Self> {
        validate_store_id(target_id).context("runtime service target id")?;
        crate::writer::require_local_filesystem(store.root())?;
        let Some(_startup_guard) = RuntimeServiceStartupGuard::try_acquire(store.root())? else {
            bail!("runtime service startup is reserved by another operation");
        };
        store
            .assert_development_admission_open()
            .context("runtime service startup refused while development admission is closed")?;

        let lock_path = create_parent(store.root(), RUNTIME_SERVICE_OWNER_LOCK_PATH)?;
        let descriptor_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
        let (lock, created_lock) = open_owner_lock(&lock_path)?;
        let previous = read_descriptor(&descriptor_path)?;

        if created_lock && previous.is_some() {
            bail!(
                "runtime service descriptor exists without its stable owner lock; controlled recovery required"
            );
        }
        if !created_lock && previous.is_none() {
            bail!(
                "runtime service owner lock exists without a descriptor; controlled recovery required"
            );
        }
        if let Some(previous) = previous {
            validate_descriptor(&previous)?;
            if !matches!(
                previous.state,
                RuntimeServiceState::Drained | RuntimeServiceState::Failed
            ) {
                bail!(
                    "previous runtime service owner is `{}`; controlled recovery is required before takeover",
                    state_name(previous.state)
                );
            }
        }

        let now = Utc::now();
        let descriptor = RuntimeServiceOwnerDescriptor {
            schema_version: RUNTIME_SERVICE_OWNER_SCHEMA.into(),
            owner_token: Uuid::new_v4().to_string(),
            process_start_token: process_start_token(),
            pid: std::process::id(),
            host: host_identity()?,
            target_id: target_id.into(),
            protocol: RUNTIME_SERVICE_OWNER_PROTOCOL.into(),
            state: RuntimeServiceState::Starting,
            acquired_at: now,
            heartbeat_at: now,
            compute_pool_generation: None,
            preparation_pool_generation: None,
            control_address: None,
            build_commit: None,
            build_snapshot: None,
            compute_pool_id: None,
            preparation_pool_id: None,
            children: Vec::new(),
        };
        validate_descriptor(&descriptor)?;
        persist_descriptor(&descriptor_path, &descriptor)?;

        Ok(Self {
            _lock: lock,
            descriptor_path,
            descriptor,
        })
    }

    /// Publish the current service lifecycle and child observation.
    pub fn publish(
        &mut self,
        state: RuntimeServiceState,
        compute_pool_generation: Option<u64>,
        preparation_pool_generation: Option<u64>,
        children: Vec<RuntimeServiceChild>,
    ) -> Result<()> {
        self.publish_with_control_address(
            state,
            compute_pool_generation,
            preparation_pool_generation,
            children,
            self.descriptor.control_address.clone(),
        )
    }

    /// Publish lifecycle state and the loopback control endpoint together.
    pub fn publish_with_control_address(
        &mut self,
        state: RuntimeServiceState,
        compute_pool_generation: Option<u64>,
        preparation_pool_generation: Option<u64>,
        children: Vec<RuntimeServiceChild>,
        control_address: Option<String>,
    ) -> Result<()> {
        let mut descriptor = self.descriptor.clone();
        descriptor.state = state;
        descriptor.heartbeat_at = Utc::now();
        descriptor.compute_pool_generation = compute_pool_generation;
        descriptor.preparation_pool_generation = preparation_pool_generation;
        descriptor.children = children;
        descriptor.control_address = control_address;
        validate_descriptor(&descriptor)?;
        persist_descriptor(&self.descriptor_path, &descriptor)?;
        self.descriptor = descriptor;
        Ok(())
    }

    /// Update only the loopback control endpoint while retaining all state.
    pub fn set_control_address(&mut self, control_address: Option<String>) -> Result<()> {
        self.publish_with_control_address(
            self.descriptor.state,
            self.descriptor.compute_pool_generation,
            self.descriptor.preparation_pool_generation,
            self.descriptor.children.clone(),
            control_address,
        )
    }

    /// Pin the source identity used by the resident service and its children.
    ///
    /// A commit hash is the full 40-character Git object id and the source
    /// snapshot is the full 64-character SHA-256 digest.  The pair is stored
    /// together so an attach client cannot observe a half-pinned identity.
    pub fn set_build_identity(&mut self, build_commit: &str, build_snapshot: &str) -> Result<()> {
        validate_full_hash(build_commit, "runtime service build commit", 40)?;
        validate_full_hash(build_snapshot, "runtime service build snapshot", 64)?;
        let mut descriptor = self.descriptor.clone();
        descriptor.build_commit = Some(build_commit.to_owned());
        descriptor.build_snapshot = Some(build_snapshot.to_owned());
        validate_descriptor(&descriptor)?;
        persist_descriptor(&self.descriptor_path, &descriptor)?;
        self.descriptor = descriptor;
        Ok(())
    }

    /// Pin the build and scheduler pool identities used by a ready service.
    pub fn set_execution_identity(
        &mut self,
        build_commit: &str,
        build_snapshot: &str,
        compute_pool_id: &str,
        preparation_pool_id: &str,
    ) -> Result<()> {
        validate_full_hash(build_commit, "runtime service build commit", 40)?;
        validate_full_hash(build_snapshot, "runtime service build snapshot", 64)?;
        validate_store_id(compute_pool_id).context("runtime service compute pool id")?;
        validate_store_id(preparation_pool_id).context("runtime service preparation pool id")?;
        if compute_pool_id == preparation_pool_id {
            bail!("runtime service compute and preparation pool ids must be distinct");
        }
        let mut descriptor = self.descriptor.clone();
        descriptor.build_commit = Some(build_commit.to_owned());
        descriptor.build_snapshot = Some(build_snapshot.to_owned());
        descriptor.compute_pool_id = Some(compute_pool_id.to_owned());
        descriptor.preparation_pool_id = Some(preparation_pool_id.to_owned());
        validate_descriptor(&descriptor)?;
        persist_descriptor(&self.descriptor_path, &descriptor)?;
        self.descriptor = descriptor;
        Ok(())
    }

    pub fn descriptor(&self) -> &RuntimeServiceOwnerDescriptor {
        &self.descriptor
    }

    pub fn owner_token(&self) -> &str {
        &self.descriptor.owner_token
    }
}

impl Drop for RuntimeServiceOwner {
    fn drop(&mut self) {
        // `_lock` releases the kernel lock.  The descriptor remains the last
        // observed state; dropping an owner is never a synthetic drain.
    }
}

fn open_owner_lock(path: &Path) -> Result<(File, bool)> {
    let (mut file, created) = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => (file, true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (
            OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .with_context(|| {
                    format!("opening runtime service owner lock {}", path.display())
                })?,
            false,
        ),
        Err(error) => {
            return Err(error)
                .with_context(|| format!("creating runtime service owner lock {}", path.display()))
        }
    };

    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(anyhow::anyhow!("runtime service owner is already active"))
        }
        Err(TryLockError::Error(error)) => {
            return Err(error).context("acquiring native runtime service owner lock")
        }
    }

    if created {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(LOCK_DESCRIPTOR)?;
        file.sync_all()?;
        if let Some(parent) = path.parent() {
            crate::durability::sync_directory(parent)?;
        }
    }

    let descriptor = read_bounded_from_file(
        &mut file,
        LOCK_DESCRIPTOR.len(),
        "runtime service owner lock descriptor",
    )?;
    if descriptor != LOCK_DESCRIPTOR {
        bail!(
            "runtime service owner lock descriptor is missing or corrupt; controlled recovery required"
        );
    }
    Ok((file, created))
}

fn open_existing_owner_lock(path: &Path) -> Result<File> {
    try_open_existing_owner_lock(path)?.context("runtime service owner is already active")
}

fn try_open_existing_owner_lock(path: &Path) -> Result<Option<File>> {
    reject_link(path)?;
    let mut options=OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK); }
    let mut file = options.open(path)
        .with_context(|| format!("opening existing runtime service owner lock {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => {
            return Err(error).context("acquiring native runtime service owner lock")
        }
    }
    reject_link(path)?;
    #[cfg(unix)]
    { use std::os::unix::fs::MetadataExt; let held=file.metadata()?;let named=fs::symlink_metadata(path)?;
      if held.dev()!=named.dev() || held.ino()!=named.ino() || held.nlink()!=1 {bail!("runtime owner lock inode changed");} }
    let descriptor = read_bounded_from_file(
        &mut file,
        LOCK_DESCRIPTOR.len(),
        "runtime service owner lock descriptor",
    )?;
    if descriptor != LOCK_DESCRIPTOR {
        bail!(
            "runtime service owner lock descriptor is missing or corrupt; controlled recovery required"
        );
    }
    Ok(Some(file))
}

fn read_descriptor(path: &Path) -> Result<Option<RuntimeServiceOwnerDescriptor>> {
    let parent = path
        .parent()
        .context("runtime service descriptor has no parent")?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("runtime service descriptor name is not UTF-8")?;
    let checked = checked_path(parent, name)?;
    let path = checked.as_path();
    let Some(bytes) = read_bounded_path(path, "runtime service owner descriptor")? else {
        return Ok(None);
    };
    if bytes.is_empty() {
        bail!("empty runtime service owner descriptor; controlled recovery required");
    }
    let descriptor =
        serde_json::from_slice(&bytes).context("parsing runtime service owner descriptor")?;
    Ok(Some(descriptor))
}

fn persist_descriptor(path: &Path, descriptor: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    let data = serde_json::to_vec_pretty(descriptor)
        .context("serialize runtime service owner descriptor")?;
    crate::durability::atomic_write_owner(path, &data)
}

fn read_bounded_path(path: &Path, context: &str) -> Result<Option<Vec<u8>>> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("{context}: {}", path.display())),
    };
    Ok(Some(read_bounded_from_file(
        &mut file,
        MAX_DESCRIPTOR_BYTES,
        context,
    )?))
}

fn read_bounded_from_file(file: &mut File, maximum: usize, context: &str) -> Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .with_context(|| format!("read {context}"))?;
    if bytes.len() > maximum {
        bail!("{context} exceeds the bounded {} byte limit", maximum);
    }
    Ok(bytes)
}

/// Validate a received owner record without opening or writing a session store.
pub fn validate_descriptor(descriptor: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    if descriptor.schema_version != RUNTIME_SERVICE_OWNER_SCHEMA {
        bail!(
            "unsupported runtime service owner schema `{}`",
            descriptor.schema_version
        );
    }
    if descriptor.protocol != RUNTIME_SERVICE_OWNER_PROTOCOL {
        bail!(
            "unsupported runtime service owner protocol `{}`",
            descriptor.protocol
        );
    }
    Uuid::parse_str(&descriptor.owner_token).context("runtime service owner token is not UUID")?;
    Uuid::parse_str(&descriptor.process_start_token)
        .context("runtime service process start token is not UUID")?;
    if descriptor.pid == 0 {
        bail!("runtime service owner pid must be positive");
    }
    validate_text(
        &descriptor.host,
        "runtime service owner host",
        MAX_HOST_BYTES,
    )?;
    validate_store_id(&descriptor.target_id).context("runtime service target id")?;
    for (generation, name) in [
        (
            descriptor.compute_pool_generation,
            "compute pool generation",
        ),
        (
            descriptor.preparation_pool_generation,
            "preparation pool generation",
        ),
    ] {
        if generation == Some(0) {
            bail!("{name} must be positive when present");
        }
    }
    validate_build_identity(descriptor)?;
    validate_pool_identity(descriptor)?;
    validate_control_address(descriptor.control_address.as_deref())?;
    if descriptor.children.len() > MAX_CHILDREN {
        bail!("runtime service owner has too many child descriptors");
    }
    let mut roles = BTreeSet::new();
    let mut pids = BTreeSet::new();
    for child in &descriptor.children {
        validate_store_id(&child.role).context("runtime service child role")?;
        validate_text(
            &child.status,
            "runtime service child status",
            MAX_STATUS_BYTES,
        )?;
        if !matches!(
            child.status.as_str(),
            "running" | "unknown" | "exited_success" | "exited_failure"
        ) {
            bail!(
                "runtime service child `{}` has unsupported status `{}`",
                child.role,
                child.status
            );
        }
        if child.pid == 0 {
            bail!("runtime service child pid must be positive");
        }
        if !roles.insert(child.role.as_str()) {
            bail!("runtime service child role `{}` is duplicated", child.role);
        }
        if !pids.insert(child.pid) {
            bail!("runtime service child pid {} is duplicated", child.pid);
        }
    }
    match descriptor.state {
        RuntimeServiceState::Ready => {
            if descriptor
                .children
                .iter()
                .any(|child| child.status != "running")
            {
                bail!("ready runtime service requires running children");
            }
            if descriptor.compute_pool_generation.unwrap_or(0) == 0
                || descriptor.preparation_pool_generation.unwrap_or(0) == 0
            {
                bail!(
                    "ready runtime service requires positive compute and preparation generations"
                );
            }
            if descriptor.control_address.is_none() {
                bail!("ready runtime service requires a loopback control address");
            }
            if descriptor.build_commit.is_none() || descriptor.build_snapshot.is_none() {
                bail!("ready runtime service requires a pinned build identity");
            }
            if descriptor.compute_pool_id.is_none() || descriptor.preparation_pool_id.is_none() {
                bail!("ready runtime service requires pinned compute and preparation pool ids");
            }
            if roles.len() != 2
                || !roles.contains(RUNTIME_SERVICE_COMPUTE_ROLE)
                || !roles.contains(RUNTIME_SERVICE_PREPARATION_ROLE)
            {
                bail!("ready runtime service requires distinct compute and preparation children");
            }
        }
        RuntimeServiceState::Drained | RuntimeServiceState::Failed => {
            if descriptor.state == RuntimeServiceState::Drained
                && descriptor
                    .children
                    .iter()
                    .any(|child| child.status != "exited_success")
            {
                bail!("drained runtime service requires successful child exits");
            }
            if descriptor
                .children
                .iter()
                .any(|child| !matches!(child.status.as_str(), "exited_success" | "exited_failure"))
            {
                bail!("terminal runtime service state requires every child to have an exit status");
            }
        }
        RuntimeServiceState::Starting
        | RuntimeServiceState::Draining
        | RuntimeServiceState::Unknown => {}
    }
    Ok(())
}

fn require_recoverable_owner_identity(owner: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    if owner.children.len() != 2 {
        bail!("runtime service container recovery requires exactly two owner children");
    }
    expected_child_role(owner, RUNTIME_SERVICE_COMPUTE_ROLE)?;
    expected_child_role(owner, RUNTIME_SERVICE_PREPARATION_ROLE)?;
    if owner.state == RuntimeServiceState::Unknown
        && owner
            .children
            .iter()
            .any(|child| !matches!(child.status.as_str(), "running" | "unknown"))
    {
        bail!("unknown runtime service owner has a terminal child status");
    }
    if owner.build_commit.is_none()
        || owner.build_snapshot.is_none()
        || owner.compute_pool_generation.is_none()
        || owner.preparation_pool_generation.is_none()
        || owner.compute_pool_id.is_none()
        || owner.preparation_pool_id.is_none()
    {
        bail!("runtime service container recovery requires complete owner identity");
    }
    Ok(())
}

fn require_recoverable_owner_identity_v2(owner: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    if owner.children.len() != 2 {
        bail!("runtime service container recovery requires exactly two owner children");
    }
    expected_child_role(owner, RUNTIME_SERVICE_COMPUTE_ROLE)?;
    expected_child_role(owner, RUNTIME_SERVICE_PREPARATION_ROLE)?;
    if owner.build_commit.is_none()
        || owner.build_snapshot.is_none()
        || owner.compute_pool_generation.is_none()
        || owner.preparation_pool_generation.is_none()
        || owner.compute_pool_id.is_none()
        || owner.preparation_pool_id.is_none()
    {
        bail!("runtime service container recovery requires complete owner identity");
    }
    Ok(())
}

fn expected_child_role<'a>(
    owner: &'a RuntimeServiceOwnerDescriptor,
    role: &str,
) -> Result<&'a RuntimeServiceChild> {
    let children = owner
        .children
        .iter()
        .filter(|child| child.role == role)
        .collect::<Vec<_>>();
    if children.len() != 1 {
        bail!("runtime service container recovery requires exactly one child role {role}");
    }
    Ok(children[0])
}

fn absolute_path_sha256(path: &Path) -> Result<String> {
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        bail!("pinned path must be absolute without parent traversal");
    }
    Ok(crate::hex_sha256(path.to_string_lossy().as_bytes()))
}

fn application_pin_from_binding(binding: &RecoveryApplicationBinding) -> RuntimeServiceApplicationPin {
    match binding {
        RecoveryApplicationBinding::ExternalOnly { raw_sha256 } => {
            RuntimeServiceApplicationPin::ExternalOnly {
                raw_sha256: raw_sha256.clone(),
            }
        }
        RecoveryApplicationBinding::Persisted { raw_sha256 } => {
            RuntimeServiceApplicationPin::Persisted {
                raw_sha256: raw_sha256.clone(),
            }
        }
    }
}

fn validate_container_recovery_attestation(
    request: &RuntimeServiceContainerRecoveryRequest,
    request_sha256: &str,
    attestation: &DockerNamespaceTeardownAttestation,
) -> Result<()> {
    if attestation.request_sha256 != request_sha256 {
        bail!("Docker namespace teardown attestation belongs to another request");
    }
    if attestation.docker_engine_id_sha256 != request.docker_engine_id_sha256 {
        bail!("Docker namespace teardown attestation belongs to another Docker engine");
    }
    if attestation.manifest_sha256 != request.docker_manifest_sha256 {
        bail!("Docker namespace teardown attestation manifest differs from the request pin");
    }
    if attestation.device_release.resource_id != request.device_release_resource_id
        || attestation.device_release.gpu_uuid != request.device_release_gpu_uuid
        || attestation.device_release.mapping_sha256 != request.device_release_mapping_sha256
        || !attestation.device_release.mapping_detached
    {
        bail!("Docker namespace teardown attestation device release differs from the request");
    }
    if attestation.containers.len() != request.containers.len() {
        bail!("Docker namespace teardown attestation container count differs from the request");
    }
    let mut observed_ids = BTreeSet::new();
    for observed in &attestation.containers {
        if !observed_ids.insert(observed.container_id.as_str()) {
            bail!("Docker namespace teardown attestation repeats a container");
        }
        let requested = request
            .containers
            .iter()
            .find(|container| container.container_id == observed.container_id)
            .context("Docker namespace teardown attestation has an unknown container")?;
        if observed.image_id != requested.image_id
            || observed.config_sha256 != requested.config_sha256
            || observed.before.private_pid_namespace != requested.private_pid_namespace
            || observed.before.host_pid != requested.host_pid
            || observed.before.device_requests_sha256 != requested.device_requests_sha256
            || observed.after.device_requests_sha256 != requested.device_requests_sha256
        {
            bail!("Docker namespace teardown attestation container identity differs from request");
        }
    }
    Ok(())
}

fn validate_build_identity(descriptor: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    match (&descriptor.build_commit, &descriptor.build_snapshot) {
        (None, None) => Ok(()),
        (Some(commit), Some(snapshot)) => {
            validate_full_hash(commit, "runtime service build commit", 40)?;
            validate_full_hash(snapshot, "runtime service build snapshot", 64)
        }
        _ => bail!("runtime service build identity must contain commit and snapshot together"),
    }
}

fn validate_pool_identity(descriptor: &RuntimeServiceOwnerDescriptor) -> Result<()> {
    match (&descriptor.compute_pool_id, &descriptor.preparation_pool_id) {
        (None, None) => Ok(()),
        (Some(compute), Some(preparation)) => {
            validate_store_id(compute).context("runtime service compute pool id")?;
            validate_store_id(preparation).context("runtime service preparation pool id")?;
            if compute == preparation {
                bail!("runtime service compute and preparation pool ids must be distinct");
            }
            Ok(())
        }
        _ => bail!("runtime service pool identity must contain both pool ids together"),
    }
}

fn validate_full_hash(value: &str, field: &str, length: usize) -> Result<()> {
    if value.len() != length || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("{field} must be a full {length}-character hexadecimal hash");
    }
    Ok(())
}

fn validate_lower_hex(value: &str, field: &str, length: usize) -> Result<()> {
    if value.len() != length
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        bail!("{field} must be a lowercase {length}-character hexadecimal hash");
    }
    Ok(())
}

fn validate_canonical_uuid(value: &str, field: &str) -> Result<()> {
    let uuid = Uuid::parse_str(value).with_context(|| format!("{field} is not a UUID"))?;
    if uuid.is_nil() || uuid.to_string() != value {
        bail!("{field} must be a canonical nonzero UUID");
    }
    Ok(())
}

fn validate_text(value: &str, field: &str, maximum: usize) -> Result<()> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        bail!("{field} is empty, too long, or contains control characters");
    }
    Ok(())
}

fn validate_control_address(address: Option<&str>) -> Result<()> {
    let Some(address) = address else {
        return Ok(());
    };
    validate_text(
        address,
        "runtime service control address",
        MAX_CONTROL_ADDRESS_BYTES,
    )?;
    let parsed: SocketAddr = address
        .parse()
        .context("runtime service control address must be a socket address")?;
    if !parsed.ip().is_loopback() || parsed.port() == 0 {
        bail!("runtime service control address must be a nonzero loopback address");
    }
    Ok(())
}

fn state_name(state: RuntimeServiceState) -> &'static str {
    match state {
        RuntimeServiceState::Starting => "starting",
        RuntimeServiceState::Ready => "ready",
        RuntimeServiceState::Draining => "draining",
        RuntimeServiceState::Drained => "drained",
        RuntimeServiceState::Failed => "failed",
        RuntimeServiceState::Unknown => "unknown",
    }
}

fn process_start_token() -> String {
    static TOKEN: OnceLock<String> = OnceLock::new();
    TOKEN.get_or_init(|| Uuid::new_v4().to_string()).clone()
}

fn host_identity() -> Result<String> {
    for name in ["COMPUTERNAME", "HOSTNAME", "HOST"] {
        if let Ok(value) = std::env::var(name) {
            if !value.is_empty() {
                return Ok(value);
            }
        }
    }
    #[cfg(unix)]
    {
        let mut buffer = [0u8; 256];
        if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0 {
            let end = buffer
                .iter()
                .position(|byte| *byte == 0)
                .unwrap_or(buffer.len());
            return String::from_utf8(buffer[..end].to_vec()).context("hostname is not UTF-8");
        }
    }
    bail!("cannot establish runtime service host identity")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn store() -> SessionStore {
        let directory = tempdir().unwrap();
        let root = directory.keep();
        SessionStore::open(root).unwrap()
    }

    #[test]
    fn owner_publishes_control_endpoint_and_terminal_state() {
        let store = store();
        let mut owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        assert_eq!(owner.descriptor().state, RuntimeServiceState::Starting);
        owner
            .publish_with_control_address(
                RuntimeServiceState::Drained,
                Some(3),
                Some(4),
                vec![RuntimeServiceChild {
                    role: "accepted-scheduler".into(),
                    status: "exited_success".into(),
                    pid: 17,
                }],
                Some("127.0.0.1:43123".into()),
            )
            .unwrap();
        let descriptor: RuntimeServiceOwnerDescriptor = serde_json::from_slice(
            &std::fs::read(store.root().join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)).unwrap(),
        )
        .unwrap();
        assert_eq!(descriptor.state, RuntimeServiceState::Drained);
        assert_eq!(
            descriptor.control_address.as_deref(),
            Some("127.0.0.1:43123")
        );
    }

    #[test]
    fn nonterminal_descriptor_cannot_be_taken_over_after_native_unlock() {
        let directory = tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        {
            let mut owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
            owner
                .publish(RuntimeServiceState::Draining, None, None, Vec::new())
                .unwrap();
        }
        let reopened = SessionStore::open_existing(store.root()).unwrap();
        assert!(RuntimeServiceOwner::acquire(&reopened, "desktop-local").is_err());
    }

    #[test]
    fn active_native_lock_blocks_a_second_owner() {
        let directory = tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let _owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let reopened = SessionStore::open_existing(store.root()).unwrap();
        assert!(RuntimeServiceOwner::acquire(&reopened, "other-target").is_err());
    }

    #[test]
    fn existing_owner_lock_guard_blocks_terminal_observation_without_mutation() {
        let directory = tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let descriptor_path = store.root().join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH);
        let before = std::fs::read(&descriptor_path).unwrap();

        assert!(RuntimeServiceOwnerLockGuard::try_acquire_existing(store.root())
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(&descriptor_path).unwrap(), before);
        drop(owner);

        assert!(RuntimeServiceOwnerLockGuard::try_acquire_existing(store.root())
            .unwrap()
            .is_some());
    }

    #[test]
    fn ready_requires_identity_endpoint_generations_and_both_roles() {
        let store = store();
        let owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let mut descriptor = owner.descriptor().clone();
        descriptor.state = RuntimeServiceState::Ready;
        descriptor.children = vec![RuntimeServiceChild {
            role: RUNTIME_SERVICE_COMPUTE_ROLE.into(),
            pid: 17,
            status: "running".into(),
        }];
        assert!(validate_descriptor(&descriptor).is_err());

        descriptor.preparation_pool_generation = Some(2);
        descriptor.compute_pool_generation = Some(1);
        descriptor.control_address = Some("127.0.0.1:43123".into());
        descriptor.build_commit = Some("a".repeat(40));
        descriptor.build_snapshot = Some("b".repeat(64));
        assert!(validate_descriptor(&descriptor).is_err());
        descriptor.compute_pool_id = Some("compute".into());
        descriptor.preparation_pool_id = Some("preparation".into());

        descriptor.children.push(RuntimeServiceChild {
            role: RUNTIME_SERVICE_PREPARATION_ROLE.into(),
            pid: 18,
            status: "running".into(),
        });
        assert!(validate_descriptor(&descriptor).is_ok());
        descriptor.children[0].status = "exited_success".into();
        assert!(validate_descriptor(&descriptor).is_err());
    }

    #[test]
    fn child_identity_and_terminal_statuses_are_fail_closed() {
        let store = store();
        let owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let mut descriptor = owner.descriptor().clone();
        descriptor.children = vec![
            RuntimeServiceChild {
                role: RUNTIME_SERVICE_COMPUTE_ROLE.into(),
                pid: 17,
                status: "running".into(),
            },
            RuntimeServiceChild {
                role: RUNTIME_SERVICE_COMPUTE_ROLE.into(),
                pid: 17,
                status: "running".into(),
            },
        ];
        assert!(validate_descriptor(&descriptor).is_err());

        descriptor.children[1].role = RUNTIME_SERVICE_PREPARATION_ROLE.into();
        descriptor.children[1].pid = 18;
        descriptor.children[1].status = "unexpected".into();
        assert!(validate_descriptor(&descriptor).is_err());

        descriptor.children[1].status = "running".into();
        descriptor.state = RuntimeServiceState::Failed;
        assert!(validate_descriptor(&descriptor).is_err());
        descriptor.children[0].status = "exited_failure".into();
        descriptor.children[1].status = "exited_success".into();
        assert!(validate_descriptor(&descriptor).is_ok());
        descriptor.state = RuntimeServiceState::Drained;
        assert!(validate_descriptor(&descriptor).is_err());
        descriptor.children[0].status = "exited_success".into();
        assert!(validate_descriptor(&descriptor).is_ok());
    }

    #[test]
    fn build_identity_setter_requires_full_hashes() {
        let store = store();
        let mut owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let commit = "a".repeat(40);
        let snapshot = "b".repeat(64);
        assert!(owner.set_build_identity("short", &snapshot).is_err());
        assert!(owner.set_build_identity(&commit, &snapshot).is_ok());
        assert_eq!(
            owner.descriptor().build_commit.as_deref(),
            Some(commit.as_str())
        );
        assert_eq!(
            owner.descriptor().build_snapshot.as_deref(),
            Some(snapshot.as_str())
        );
    }

    #[test]
    fn execution_identity_pins_distinct_pool_ids() {
        let store = store();
        let mut owner = RuntimeServiceOwner::acquire(&store, "desktop-local").unwrap();
        let commit = "a".repeat(40);
        let snapshot = "b".repeat(64);
        assert!(owner
            .set_execution_identity(&commit, &snapshot, "compute", "compute",)
            .is_err());
        owner
            .set_execution_identity(&commit, &snapshot, "compute", "preparation")
            .unwrap();
        assert_eq!(
            owner.descriptor().compute_pool_id.as_deref(),
            Some("compute")
        );
        assert_eq!(
            owner.descriptor().preparation_pool_id.as_deref(),
            Some("preparation")
        );
    }
    #[test]
    fn service_operational_namespace_does_not_block_scientific_gc_preview() {
        let store = store();
        let owner = RuntimeServiceOwner::acquire(&store, "native-local").unwrap();
        let _plan = store.gc_preview().unwrap();
        assert!(store.root().join(RUNTIME_SERVICE_OWNER_LOCK_PATH).is_file());
        assert_eq!(owner.descriptor().state, RuntimeServiceState::Starting);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeServiceConfig {
    pub schema_version: String,
    pub store_root: PathBuf,
    pub target_id: String,
    pub compute_pool_id: String,
    pub preparation_pool_id: String,
    pub compute_resources: Vec<FmsSchedulerResourceOffer>,
    pub preparation_resources: Vec<FmsPreparationResourceOffer>,
    pub worker_timeout_seconds: u64,
    pub preparation_timeout_seconds: u64,
    pub heartbeat_interval_milliseconds: u64,
    pub startup_timeout_seconds: u64,
    pub drain_timeout_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_execution: Option<RuntimeServiceHostExecution>,
}

/// Serializes local launch decisions independently of the long-lived service lock.
pub struct RuntimeServiceLaunchGuard {
    _lock: File,
    record_path: PathBuf,
}

/// Validated paths owned by one launcher attempt under the launch guard.
pub struct RuntimeServiceLauncherPaths {
    pub configuration: PathBuf,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
}

impl RuntimeServiceLaunchGuard {
    /// Prepare only the launcher namespace while this attempt holds the guard.
    /// Files remain absent until the caller creates each one exclusively.
    pub fn prepare_launcher_paths(&self, launcher_id: &str) -> Result<RuntimeServiceLauncherPaths> {
        let id = Uuid::parse_str(launcher_id)?;
        if id.to_string() != launcher_id {
            bail!("launcher identifier must be a canonical UUID");
        }
        let root = self
            .record_path
            .parent()
            .and_then(Path::parent)
            .context("launch store root missing")?;
        crate::writer::require_local_filesystem(root)?;
        let configuration = create_parent(
            root,
            &format!("runtime-services/launchers/{launcher_id}.config.json"),
        )?;
        let stdout = checked_path(
            root,
            &format!("runtime-services/launchers/{launcher_id}.stdout.log"),
        )?;
        let stderr = checked_path(
            root,
            &format!("runtime-services/launchers/{launcher_id}.stderr.log"),
        )?;
        Ok(RuntimeServiceLauncherPaths {
            configuration,
            stdout,
            stderr,
        })
    }

    pub fn try_acquire_existing(root: &Path) -> Result<Option<Self>> {
        crate::writer::require_local_filesystem(root)?;
        let path = checked_path(root, "runtime-services/LAUNCH.lock")?;
        reject_link(&path)?;
        let mut options=OpenOptions::new();
        options.read(true).write(true);
        #[cfg(unix)]
        { use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK); }
        let lock = options.open(&path)?;
        if !lock.metadata()?.is_file() { bail!("runtime launch lock must be a regular file"); }
        match lock.try_lock() {
            Ok(()) => {
                reject_link(&path)?;
                #[cfg(unix)]
                { use std::os::unix::fs::MetadataExt; let held=lock.metadata()?; let named=fs::symlink_metadata(&path)?;
                  if held.dev()!=named.dev() || held.ino()!=named.ino() || held.nlink()!=1 {bail!("runtime launch lock inode changed");} }
                Ok(Some(Self { _lock: lock, record_path: checked_path(root, "runtime-services/LAUNCH.json")? }))
            },
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub fn try_acquire(root: &Path) -> Result<Option<Self>> {
        crate::writer::require_local_filesystem(root)?;
        let path = match create_parent(root, "runtime-services/LAUNCH.lock") {
            Ok(path) => path,
            Err(error)
                if error.chain().any(|e| {
                    e.downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
                }) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self {
                _lock: lock,
                record_path: checked_path(root, "runtime-services/LAUNCH.json")?,
            })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// A previous uncertain launch without a terminal owner is never retried.
    pub fn begin(&self, launch_id: &str, terminal_owner: bool) -> Result<()> {
        let path = self.checked_record_path()?;
        if let Some(bytes) = read_bounded_path(&path, "runtime launch record")? {
            let record: RuntimeServiceLaunchRecord = serde_json::from_slice(&bytes)?;
            if record.schema_version != "runtime_service_launch.v1"
                || !matches!(
                    record.state.as_str(),
                    "starting" | "spawned" | "ready" | "failed"
                )
            {
                bail!("invalid runtime launch record; controlled recovery required");
            }
            Uuid::parse_str(&record.launch_id)?;
            if record.pid == Some(0)
                || (matches!(record.state.as_str(), "spawned" | "ready") && record.pid.is_none())
            {
                bail!("invalid runtime launch PID observation");
            }
            if !terminal_owner && record.state != "failed" {
                bail!("previous runtime launch outcome unknown; controlled recovery required");
            }
        }
        self.publish(launch_id, "starting", None)
    }

    pub fn publish(&self, launch_id: &str, state: &str, pid: Option<u32>) -> Result<()> {
        Uuid::parse_str(launch_id)?;
        if !matches!(state, "starting" | "spawned" | "ready" | "failed") {
            bail!("invalid launch phase");
        }
        let record = RuntimeServiceLaunchRecord {
            schema_version: "runtime_service_launch.v1".into(),
            launch_id: launch_id.into(),
            state: state.into(),
            pid,
        };
        crate::durability::atomic_write_owner(
            &self.checked_record_path()?,
            &serde_json::to_vec(&record)?,
        )
    }

    fn checked_record_path(&self) -> Result<PathBuf> {
        checked_path(
            self.record_path
                .parent()
                .context("launch record parent missing")?,
            "LAUNCH.json",
        )
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeServiceLaunchRecord {
    schema_version: String,
    launch_id: String,
    state: String,
    pid: Option<u32>,
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn launcher_paths_are_guard_owned_and_do_not_create_files() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let guard = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        let id = Uuid::new_v4().to_string();
        let paths = guard.prepare_launcher_paths(&id).unwrap();
        assert!(store.root().join("runtime-services/launchers").is_dir());
        for path in [&paths.configuration, &paths.stdout, &paths.stderr] {
            assert_eq!(
                path.parent(),
                Some(store.root().join("runtime-services/launchers").as_path())
            );
            assert!(!path.exists());
        }
        assert!(RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .is_none());
        assert_eq!(
            paths.configuration.file_name().unwrap().to_str().unwrap(),
            format!("{id}.config.json")
        );
    }

    #[test]
    fn invalid_launcher_id_is_refused_before_namespace_creation() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let guard = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        for id in [
            "../escape",
            "/absolute",
            "not-a-uuid",
            "AAAAAAAA-AAAA-4AAA-AAAA-AAAAAAAAAAAA",
        ] {
            assert!(guard.prepare_launcher_paths(id).is_err());
            assert!(!store.root().join("runtime-services/launchers").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn launcher_namespace_symlink_is_refused() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let outside = directory.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let guard = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        std::os::unix::fs::symlink(&outside, store.root().join("runtime-services/launchers"))
            .unwrap();
        assert!(guard
            .prepare_launcher_paths(&Uuid::new_v4().to_string())
            .is_err());
        assert_eq!(std::fs::read_dir(outside).unwrap().count(), 0);
    }

    #[test]
    fn launch_lock_serializes_and_unknown_attempt_survives_guard_drop() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let first = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        assert!(RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .is_none());
        let first_id = Uuid::new_v4().to_string();
        first.begin(&first_id, false).unwrap();
        first.publish(&first_id, "spawned", Some(123)).unwrap();
        drop(first);
        let second = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        let next_id = Uuid::new_v4().to_string();
        assert!(second.begin(&next_id, false).is_err());
        second.publish(&first_id, "failed", Some(123)).unwrap();
        second.begin(&next_id, false).unwrap();
    }
}

impl RuntimeServiceConfig {
    /// Load the stable application configuration or initialize it once.
    /// The factory observes capacity only on first initialization, under the
    /// store writer lease. Corrupt or orphaned state never authorizes replacement.
    pub fn for_application(
        store: &SessionStore,
        target_id: &str,
        initialize: impl FnOnce() -> Result<Self>,
    ) -> Result<Self> {
        validate_store_id(target_id)?;
        // Use the same lock order as service startup: launch gate, then writer.
        let _launch = RuntimeServiceLaunchGuard::try_acquire(store.root())?
            .context("application runtime configuration launch guard is busy")?;
        let _writer = store.write_transaction()?;
        let path = checked_path(store.root(), "runtime-services/APPLICATION.json")?;
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {
                let config = Self::read(&path)?;
                config.require_application_binding(store, target_id)?;
                return Ok(config);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("observe application runtime configuration"),
        }
        for record in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.json",
        ] {
            let record = checked_path(store.root(), record)?;
            match std::fs::symlink_metadata(record) {
                Ok(_) => bail!("runtime service already has an owner or launch record without application configuration; explicit configuration or recovery required"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("observe existing runtime service before configuration"),
            }
        }
        let config = initialize()?;
        config.validate()?;
        config.require_application_binding(store, target_id)?;
        let bytes = serde_json::to_vec(&config)?;
        if bytes.len() > 65536 {
            bail!("service config exceeds budget");
        }
        let path = create_parent(store.root(), "runtime-services/APPLICATION.json")?;
        crate::durability::atomic_write_owner(&path, &bytes)?;
        Ok(config)
    }

    /// Pin an explicitly supplied v2 host configuration and initialize its
    /// admission ledger on a store that has never started this service.
    ///
    /// The startup gate excludes direct owner publication. The launch gate is
    /// reacquired after the application writer is released and held through
    /// ledger initialization so no launcher can publish a launch record in
    /// between. A ledger failure leaves the exact application configuration
    /// pinned for a safe retry.
    pub fn initialize_host_application(
        store: &SessionStore,
        candidate: &Self,
        application_state_root: &Path,
    ) -> Result<Self> {
        candidate.validate()?;
        if candidate.schema_version != RUNTIME_SERVICE_CONFIG_SCHEMA_V2
            || candidate.host_execution.is_none()
        {
            bail!("host application initialization requires a v2 host execution binding");
        }
        candidate.require_application_binding(store, &candidate.target_id)?;

        let _startup_guard = RuntimeServiceStartupGuard::try_acquire(store.root())?
            .context("runtime service startup gate is busy")?;
        store
            .assert_development_admission_open()
            .context("host initialization refused while development admission is closed")?;
        Self::require_no_existing_owner_records(store)?;

        let persisted =
            Self::for_application(store, &candidate.target_id, || Ok(candidate.clone()))?;
        if &persisted != candidate {
            bail!(
                "persisted application configuration differs from the requested host configuration"
            );
        }

        // for_application has dropped its store writer before we acquire the
        // host ledger writer. Recheck while holding the launch gate because a
        // launcher may have completed after for_application released it.
        let _launch_guard = Self::acquire_host_application_ledger_guard(store)?;
        let host_execution = persisted
            .host_execution
            .as_ref()
            .context("persisted host application has no host execution binding")?;
        crate::host_resource_ledger::HostResourceLedger::initialize_for_application(
            application_state_root,
            &host_execution.ledger_root,
            host_execution.policy.clone(),
        )?;
        Ok(persisted)
    }

    /// Read a diagnostic terminal-evidence digest without changing the run,
    /// owner, leases, or admission. The host writer precedes the store writer.
    pub fn inspect_terminal_run_evidence(
        &self,
        store: &SessionStore,
        run_id: &str,
    ) -> Result<String> {
        self.validate()?;
        self.require_application_binding(store, &self.target_id)?;
        let host = self.host_execution.as_ref()
            .context("terminal evidence requires a host execution binding")?;
        let ledger = crate::host_resource_ledger::HostResourceLedger::open(
            &host.ledger_root, host.policy.clone(),
        )?;
        ledger.with_terminal_run_evidence_fence(store, run_id, |_, digest| Ok(digest.to_owned()))
    }

    /// Read v4 held-manual evidence without releasing the run or changing its
    /// completed preparation. The diagnostic digest is not a v4 request pin;
    /// the canonical subset validator is rechecked under the same writer fence.
    pub fn inspect_held_manual_run_evidence(
        &self,
        store: &SessionStore,
        run_id: &str,
    ) -> Result<String> {
        self.validate()?;
        self.require_application_binding(store, &self.target_id)?;
        let host = self.host_execution.as_ref()
            .context("held manual evidence requires a host execution binding")?;
        let ledger = crate::host_resource_ledger::HostResourceLedger::open(
            &host.ledger_root, host.policy.clone(),
        )?;
        ledger.with_held_manual_run_evidence_fence(store, run_id, |_, digest| {
            let intent = read_stable_regular_path(
                &require_existing_regular_path(store.root(), &format!("runs/{run_id}/run_intent.json"))?,
                crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize,
                "held-manual inspection run intent",
            )?;
            let catalog = read_stable_regular_path(
                &require_existing_regular_path(store.root(), &format!("runs/{run_id}/run_catalog.json"))?,
                crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize,
                "held-manual inspection run catalog",
            )?;
            let pin = retained_held_manual_runs::RetainedHeldManualRunPin {
                run_id: run_id.into(),
                run_intent_sha256: crate::cas::hex_sha256(&intent),
                run_catalog_sha256: crate::cas::hex_sha256(&catalog),
                start_release: retained_held_manual_runs::TypedExpectedAbsent::Absent,
            };
            retained_held_manual_runs::validate_held_manual_runs_subset_with_budget(
                store,
                &[pin],
                &mut retained_cancelled_runs::ReadBudget::for_manual_held_v4(),
            )?;
            Ok(digest.to_owned())
        })
    }

    /// Recover exactly one pinned `Unknown` owner after proving that the
    /// session and host stores are empty and quiescent.  This operation is
    /// explicit and operator-authorized; `ensure` never calls it implicitly.
    ///
    /// `request_sha256` is the SHA-256 of the exact request file bytes.  It is
    /// used as the durable idempotency key, so a changed request with the same
    /// request id cannot replay an earlier recovery.
    pub fn recover_unknown_empty(
        store: &SessionStore,
        candidate: &Self,
        configuration_bytes: &[u8],
        request: &RuntimeServiceRecoveryRequest,
        request_sha256: &str,
        recovery_build_commit: &str,
        recovery_build_snapshot: &str,
    ) -> Result<RuntimeServiceRecoveryReceipt> {
        candidate.validate()?;
        request.validate()?;
        if configuration_bytes.len() > MAX_RECOVERY_REQUEST_BYTES {
            bail!("runtime service recovery configuration exceeds its byte budget");
        }
        if crate::hex_sha256(configuration_bytes) != request.config_sha256 {
            bail!("runtime service recovery configuration bytes differ from the request pin");
        }
        let raw_candidate: Self = serde_json::from_slice(configuration_bytes)
            .context("parse raw runtime service recovery configuration")?;
        raw_candidate.validate()?;
        if raw_candidate != *candidate {
            bail!("raw runtime service recovery configuration differs from its typed value");
        }
        validate_lower_hex(request_sha256, "runtime service recovery request SHA-256", 64)?;
        validate_lower_hex(
            recovery_build_commit,
            "runtime service recovery build commit",
            40,
        )?;
        validate_lower_hex(
            recovery_build_snapshot,
            "runtime service recovery build snapshot",
            64,
        )?;
        candidate.require_application_binding(store, &request.expected_owner.target_id)?;
        if request.expected_owner.target_id != candidate.target_id {
            bail!("runtime service recovery target differs from application configuration");
        }
        // The CLI verifies the SHA-256 of the exact configuration bytes before
        // entering this locked core.  The native core must carry that raw
        // digest through the recovery receipt; canonicalizing the parsed JSON
        // here would silently accept a different on-disk configuration
        // representation than the operator authorized.
        let config_sha256 = request.config_sha256.clone();
        let host_execution = candidate
            .host_execution
            .as_ref()
            .context("runtime service recovery requires a host execution binding")?;

        let recovery_relative = format!(
            "runtime-services/recovery/{request_sha256}/receipt.json"
        );
        let recovery_path = checked_path(store.root(), &recovery_relative)?;
        if let Some(receipt_bytes) = read_optional_stable_regular_path(
            &recovery_path,
            MAX_RECOVERY_RECEIPT_BYTES,
            "runtime service recovery receipt",
        )? {
            let receipt: RuntimeServiceRecoveryReceipt = serde_json::from_slice(&receipt_bytes)
                .context("parse runtime service recovery receipt")?;
            receipt.validate()?;
            validate_receipt_for_request(
                &receipt,
                request,
                request_sha256,
                &config_sha256,
            )?;
            // A completed receipt is not sufficient by itself for replay:
            // the current owner, launch record, and empty-store proof are
            // rechecked under the same native guards below.  This prevents a
            // stale request from being reported as successful after a later
            // owner generation replaced the recovered one.
        }

        // Recovery is only valid for a store that already has the stable
        // guard inodes and old launch/owner evidence.  In particular, this
        // operation never creates a missing lock as a substitute for proof.
        for relative in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.lock",
            "runtime-services/LAUNCH.json",
            "runtime-services/STARTUP-GATE.lock",
        ] {
            require_existing_regular_path(store.root(), relative)?;
        }

        let _startup_guard = RuntimeServiceStartupGuard::try_acquire(store.root())?
            .context("runtime service startup gate is busy during controlled recovery")?;
        let _launch_guard = RuntimeServiceLaunchGuard::try_acquire(store.root())?
            .context("runtime service launch gate is busy during controlled recovery")?;
        let owner_lock_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_LOCK_PATH)?;
        let owner_lock = open_existing_owner_lock(&owner_lock_path)?;

        let ledger = crate::host_resource_ledger::HostResourceLedger::open(
            &host_execution.ledger_root,
            host_execution.policy.clone(),
        )?;

        let result = ledger.with_runtime_recovery_quiescence(|_| {
            let _store_writer = store.write_transaction()?;
            recover_unknown_empty_locked(
                store,
                candidate,
                configuration_bytes,
                request,
                request_sha256,
                &config_sha256,
                recovery_build_commit,
                recovery_build_snapshot,
                &recovery_relative,
                &owner_lock,
            )
        })?;
        drop(owner_lock);
        Ok(result)
    }

    /// Recover a stopped Docker runtime namespace whose previous owner was
    /// Ready or Unknown, without touching a healthy foreign inventory owner.
    ///
    /// The caller must provide the exact bytes and digest of the operator
    /// request plus an authoritative Docker namespace teardown attestation.
    /// This method never synthesizes a drained event and never releases a
    /// host reservation; the host ledger guard only admits an already empty
    /// reservation set.
    pub fn recover_container_empty(
        store: &SessionStore,
        candidate: &Self,
        configuration_bytes: &[u8],
        request: &RuntimeServiceContainerRecoveryRequest,
        request_sha256: &str,
        attestation: &DockerNamespaceTeardownAttestation,
        recovery_build_commit: &str,
        recovery_build_snapshot: &str,
    ) -> Result<RuntimeServiceContainerRecoveryReceipt> {
        let proof = container_recovery_proof::RuntimeServiceContainerRecoveryProof::Exited(
            attestation.clone(),
        );
        Self::recover_container_with_proof(
            store,
            candidate,
            configuration_bytes,
            request,
            request_sha256,
            &proof,
            recovery_build_commit,
            recovery_build_snapshot,
        )
    }

    /// Recover a stopped Docker runtime namespace using either the existing
    /// exited-container proof or the recovery-only exact-ID absence proof.
    /// Absence is accepted only for explicit retained-run request versions;
    /// it never fabricates container exit or native drain.
    pub fn recover_container_with_proof(
        store: &SessionStore,
        candidate: &Self,
        configuration_bytes: &[u8],
        request: &RuntimeServiceContainerRecoveryRequest,
        request_sha256: &str,
        proof: &container_recovery_proof::RuntimeServiceContainerRecoveryProof,
        recovery_build_commit: &str,
        recovery_build_snapshot: &str,
    ) -> Result<RuntimeServiceContainerRecoveryReceipt> {
        Self::container_recovery_with_proof_mode(store, candidate, configuration_bytes, request, request_sha256, proof, recovery_build_commit, recovery_build_snapshot, false)
    }

    pub fn preview_container_with_proof(
        store: &SessionStore,
        candidate: &Self,
        configuration_bytes: &[u8],
        request: &RuntimeServiceContainerRecoveryRequest,
        request_sha256: &str,
        proof: &container_recovery_proof::RuntimeServiceContainerRecoveryProof,
        recovery_build_commit: &str,
        recovery_build_snapshot: &str,
    ) -> Result<serde_json::Value> {
        let receipt = Self::container_recovery_with_proof_mode(store, candidate, configuration_bytes, request, request_sha256, proof, recovery_build_commit, recovery_build_snapshot, true)?;
        Ok(serde_json::json!({
            "schema_version": "runtime_service_container_recovery_preview.v1",
            "status": "validated",
            "request_sha256": request_sha256,
            "config_sha256": request.config_sha256,
            "owner_sha256": request.owner_sha256,
            "launch_sha256": request.launch_sha256,
            "attestation_sha256": proof.sha256()?,
            "ledger_snapshot_sha256": request.ledger_snapshot_sha256,
            "executor_build_commit": recovery_build_commit,
            "executor_build_snapshot": recovery_build_snapshot,
            "expected_outcome": receipt.outcome,
        }))
    }

    fn container_recovery_with_proof_mode(
        store: &SessionStore,
        candidate: &Self,
        configuration_bytes: &[u8],
        request: &RuntimeServiceContainerRecoveryRequest,
        request_sha256: &str,
        proof: &container_recovery_proof::RuntimeServiceContainerRecoveryProof,
        recovery_build_commit: &str,
        recovery_build_snapshot: &str,
        preview_only: bool,
    ) -> Result<RuntimeServiceContainerRecoveryReceipt> {
        candidate.validate()?;
        request.validate()?;
        proof.validate_for_request(request, request_sha256)?;
        if configuration_bytes.len() > MAX_RECOVERY_REQUEST_BYTES {
            bail!("runtime service container recovery configuration exceeds its byte budget");
        }
        if crate::hex_sha256(configuration_bytes) != request.config_sha256 {
            bail!("runtime service container recovery configuration bytes differ from the request pin");
        }
        let raw_candidate: Self = serde_json::from_slice(configuration_bytes)
            .context("parse raw runtime service container recovery configuration")?;
        raw_candidate.validate()?;
        if raw_candidate != *candidate {
            bail!("raw runtime service container recovery configuration differs from its typed value");
        }
        validate_lower_hex(
            request_sha256,
            "runtime service container recovery request SHA-256",
            64,
        )?;
        validate_lower_hex(
            recovery_build_commit,
            "runtime service container recovery build commit",
            40,
        )?;
        validate_lower_hex(
            recovery_build_snapshot,
            "runtime service container recovery build snapshot",
            64,
        )?;
        if request.expected_owner.target_id != candidate.target_id {
            bail!("runtime service container recovery target differs from application configuration");
        }
        candidate.require_application_binding(store, &request.expected_owner.target_id)?;

        let store_root_sha256 = absolute_path_sha256(store.root())?;
        if request.store_root_sha256 != store_root_sha256 {
            bail!("runtime service container recovery store root differs from the request pin");
        }
        let host_execution = candidate
            .host_execution
            .as_ref()
            .context("runtime service container recovery requires a host execution binding")?;
        let canonical_ledger_root = fs::canonicalize(&host_execution.ledger_root)
            .context("canonicalize runtime service container recovery ledger root")?;
        let ledger_root_sha256 = absolute_path_sha256(&canonical_ledger_root)?;
        if request.ledger_root_sha256 != ledger_root_sha256 {
            bail!("runtime service container recovery ledger root differs from the request pin");
        }

        let recovery_relative = format!(
            "runtime-services/container-recovery/{request_sha256}/receipt.json"
        );
        let recovery_path = checked_path(store.root(), &recovery_relative)?;
        if let Some(receipt_bytes) = read_optional_stable_regular_path(
            &recovery_path,
            MAX_RECOVERY_RECEIPT_BYTES,
            "runtime service container recovery receipt",
        )? {
            let receipt: RuntimeServiceContainerRecoveryReceipt =
                serde_json::from_slice(&receipt_bytes)
                    .context("parse runtime service container recovery receipt")?;
            receipt.validate()?;
            validate_container_receipt_for_request(
                &receipt,
                request,
                request_sha256,
                &store_root_sha256,
                &ledger_root_sha256,
                &proof.sha256()?,
                recovery_build_commit,
                recovery_build_snapshot,
            )?;
        }

        for relative in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.lock",
            "runtime-services/LAUNCH.json",
            "runtime-services/STARTUP-GATE.lock",
        ] {
            require_existing_regular_path(store.root(), relative)?;
        }

        let _startup_guard = (if preview_only { RuntimeServiceStartupGuard::try_acquire_existing(store.root()) }
            else { RuntimeServiceStartupGuard::try_acquire(store.root()) })?
            .context("runtime service startup gate is busy during container recovery")?;
        let _launch_guard = (if preview_only { RuntimeServiceLaunchGuard::try_acquire_existing(store.root()) }
            else { RuntimeServiceLaunchGuard::try_acquire(store.root()) })?
            .context("runtime service launch gate is busy during container recovery")?;
        let owner_lock_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_LOCK_PATH)?;
        let owner_lock = open_existing_owner_lock(&owner_lock_path)?;
        let ledger = if preview_only {
            crate::host_resource_ledger::HostResourceLedger::open_read_only(&host_execution.ledger_root, host_execution.policy.clone())?
        } else {
            crate::host_resource_ledger::HostResourceLedger::open(&host_execution.ledger_root, host_execution.policy.clone())?
        };
        let validate = |ledger_snapshot: &HostResourceLedgerSnapshot| {
            let _store_reader = if preview_only { Some(store.read_transaction()?) } else { None };
            let _store_writer = if preview_only { None } else { Some(store.write_transaction()?) };
            if preview_only { crate::writer::validate_existing_writer_admission(store.root())?; }
            if matches!(request.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7) {
                for pin in request.retained_pending_inboxes.as_deref().context("v6 pending pins disappeared")? {
                    if pin.kind == "cancelled_before_spawn" { ledger.validate_retained_no_spawn_locked(store, pin)?; }
                }
            }
            if request.schema_version == RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 {
                for pin in request.retained_absent_inboxes.as_deref().context("v7 absent pins disappeared")? {
                    ledger.validate_retained_absent_no_spawn_locked(store, pin)?;
                }
            }
            recover_container_proof_locked(
                store,
                candidate,
                configuration_bytes,
                request,
                request_sha256,
                recovery_build_commit,
                recovery_build_snapshot,
                proof,
                ledger_snapshot,
                &recovery_relative,
                &owner_lock,
                preview_only,
            )
        };
        let result = if preview_only { ledger.with_container_runtime_recovery_read_quiescence(validate)? }
            else { ledger.with_container_runtime_recovery_quiescence(validate)? };
        drop(owner_lock);
        Ok(result)
    }

    fn acquire_host_application_ledger_guard(
        store: &SessionStore,
    ) -> Result<RuntimeServiceLaunchGuard> {
        let launch_guard = RuntimeServiceLaunchGuard::try_acquire(store.root())?.context(
            "application runtime launch guard is busy before host ledger initialization",
        )?;
        Self::require_no_existing_owner_records(store)?;
        Ok(launch_guard)
    }

    fn require_no_existing_owner_records(store: &SessionStore) -> Result<()> {
        for record in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.json",
        ] {
            let path = checked_path(store.root(), record)?;
            match std::fs::symlink_metadata(path) {
                Ok(_) => bail!("runtime service already has an owner or launch record; conservative recovery is required"),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("observe runtime service owner record"),
            }
        }
        Ok(())
    }

    fn require_application_binding(&self, store: &SessionStore, target_id: &str) -> Result<()> {
        if self.store_root != store.root() || self.target_id != target_id {
            bail!("application service configuration belongs to another store or target");
        }
        Ok(())
    }

    /// Read a bounded configuration through the same path guard as the store.
    pub fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            bail!("runtime service config path must be absolute without parent traversal");
        }
        let parent = path.parent().context("config parent missing")?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .context("config name is not UTF-8")?;
        let bytes = crate::repository_path::read_bounded_regular_file(parent, name, 65536)?;
        let config: Self = serde_json::from_slice(&bytes)?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        match self.schema_version.as_str() {
            RUNTIME_SERVICE_CONFIG_SCHEMA_V1 if self.host_execution.is_none() => {}
            RUNTIME_SERVICE_CONFIG_SCHEMA_V1 => {
                bail!("runtime service configuration v1 cannot bind host execution")
            }
            RUNTIME_SERVICE_CONFIG_SCHEMA_V2 => {
                if self.host_execution.is_none() {
                    bail!("runtime service configuration v2 requires a host execution binding");
                }
            }
            _ => bail!("unsupported runtime service configuration"),
        }
        if !self.store_root.is_absolute()
            || self
                .store_root
                .components()
                .any(|p| matches!(p, std::path::Component::ParentDir))
        {
            bail!("runtime service store root must be absolute without parent traversal");
        }
        for id in [
            &self.target_id,
            &self.compute_pool_id,
            &self.preparation_pool_id,
        ] {
            validate_store_id(id)?;
        }
        if self.compute_pool_id == self.preparation_pool_id {
            bail!("compute and preparation pools must have distinct identities");
        }
        if self.compute_resources.is_empty() || self.preparation_resources.is_empty() {
            bail!("service requires nonempty compute and preparation resource offers");
        }
        FmsSchedulerResourcePool {
            schema_version: FMS_SCHEDULER_RESOURCE_POOL_SCHEMA.into(),
            pool_id: self.compute_pool_id.clone(),
            generation: 1,
            resources: self.compute_resources.clone(),
        }
        .validate()?;
        FmsPreparationResourcePool {
            schema_version: FMS_PREPARATION_RESOURCE_POOL_SCHEMA.into(),
            pool_id: self.preparation_pool_id.clone(),
            generation: 1,
            resources: self.preparation_resources.clone(),
        }
        .validate()?;
        if self.compute_resources.iter().any(|r| {
            !matches!(
                r.kind,
                crate::FmsResourceKind::Cpu | crate::FmsResourceKind::Gpu
            )
        }) {
            bail!("service compute offers support only CPU/GPU");
        }
        if self.host_execution.is_none() {
            for offer in self
                .compute_resources
                .iter()
                .filter(|r| r.kind == crate::FmsResourceKind::Gpu)
            {
                let Some((_, uuid)) = offer.resource_id.rsplit_once(".gpu.") else {
                    bail!(
                        "runtime service v1 GPU compute offer `{}` must use a `.gpu.<nvidia-uuid>` resource_id binding",
                        offer.resource_id
                    );
                };
                if uuid.is_empty()
                    || !uuid
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
                {
                    bail!(
                        "runtime service v1 GPU compute offer `{}` contains an invalid NVIDIA UUID binding",
                        offer.resource_id
                    );
                }
            }
        }
        let compute_ids = self
            .compute_resources
            .iter()
            .map(|r| &r.resource_id)
            .collect::<std::collections::BTreeSet<_>>();
        if self
            .preparation_resources
            .iter()
            .any(|r| compute_ids.contains(&r.resource_id))
        {
            bail!("compute and preparation resource IDs must be disjoint");
        }
        if let Some(host_execution) = &self.host_execution {
            host_execution.validate(&self.compute_resources, &self.preparation_resources)?;
        }
        if [
            self.worker_timeout_seconds,
            self.preparation_timeout_seconds,
            self.heartbeat_interval_milliseconds,
            self.startup_timeout_seconds,
            self.drain_timeout_seconds,
        ]
        .contains(&0)
            || self.startup_timeout_seconds > 300
            || [
                self.worker_timeout_seconds,
                self.preparation_timeout_seconds,
                self.drain_timeout_seconds,
            ]
            .iter()
            .any(|v| *v > 31_536_000)
            || self.heartbeat_interval_milliseconds > 3_600_000
        {
            bail!("service timeouts must be positive; startup timeout must not exceed 300 seconds");
        }
        Ok(())
    }

    /// Resolve a scheduler concurrency cap from the explicitly versioned
    /// configuration. Legacy v1 configurations retain their one-worker cap.
    pub fn scheduler_concurrency(&self, role: &str) -> Result<usize> {
        let compute_role = match role {
            RUNTIME_SERVICE_COMPUTE_ROLE => true,
            RUNTIME_SERVICE_PREPARATION_ROLE => false,
            _ => bail!("unknown runtime service scheduler role `{role}`"),
        };
        self.validate()?;
        match self.schema_version.as_str() {
            RUNTIME_SERVICE_CONFIG_SCHEMA_V1 => Ok(1),
            RUNTIME_SERVICE_CONFIG_SCHEMA_V2 => {
                let host_execution = self
                    .host_execution
                    .as_ref()
                    .context("runtime service v2 host execution binding is missing")?;
                Ok(if compute_role {
                    host_execution.compute_max_concurrency
                } else {
                    host_execution.preparation_max_concurrency
                })
            }
            _ => bail!("unsupported runtime service configuration"),
        }
    }
}

fn require_existing_regular_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let path = checked_path(root, relative)?;
    let metadata = fs::symlink_metadata(&path)
        .with_context(|| format!("required runtime recovery evidence is missing: {relative}"))?;
    reject_link(&path)?;
    if !metadata.is_file() {
        bail!("runtime recovery evidence is not a regular file: {relative}");
    }
    Ok(path)
}

fn read_stable_regular_path(path: &Path, maximum: usize, context: &str) -> Result<Vec<u8>> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("{context} is missing: {}", path.display()))?;
    reject_link(path)?;
    if !metadata.is_file() {
        bail!("{context} is not a regular file: {}", path.display());
    }
    let parent = path.parent().context("bounded file has no parent")?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .context("bounded file name is not UTF-8")?;
    let first = crate::repository_path::read_bounded_regular_file(parent, name, maximum)
        .with_context(|| format!("read {context}"))?;
    let second = crate::repository_path::read_bounded_regular_file(parent, name, maximum)
        .with_context(|| format!("re-read {context}"))?;
    if first != second {
        bail!("{context} changed during recovery admission");
    }
    Ok(first)
}

fn read_optional_stable_regular_path(
    path: &Path,
    maximum: usize,
    context: &str,
) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            reject_link(path)?;
            if !metadata.is_file() {
                bail!("{context} is not a regular file: {}", path.display());
            }
            Ok(Some(read_stable_regular_path(path, maximum, context)?))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("observe {context}")),
    }
}

fn require_empty_store_namespace(store: &SessionStore, relative: &str) -> Result<()> {
    let path = checked_path(store.root(), relative)?;
    let metadata = fs::symlink_metadata(&path)
        .with_context(|| format!("runtime recovery namespace is missing: {relative}"))?;
    reject_link(&path)?;
    if !metadata.is_dir() {
        bail!("runtime recovery namespace is not a directory: {relative}");
    }
    let mut entries = fs::read_dir(&path)?;
    if let Some(entry) = entries.next() {
        let entry = entry?;
        bail!(
            "runtime recovery requires an empty namespace; found {} in {relative}",
            entry.file_name().to_string_lossy()
        );
    }
    Ok(())
}

fn require_empty_batch_namespace(store: &SessionStore) -> Result<()> {
    let path = checked_path(store.root(), "batches")?;
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("observe batch namespace during recovery"),
        Ok(metadata) => {
            reject_link(&path)?;
            if !metadata.is_dir() {
                bail!("runtime recovery batch namespace is not a directory");
            }
        }
    }
    if !store.list_batch_intents()?.is_empty() {
        bail!("runtime recovery requires no durable batch intents");
    }
    Ok(())
}

fn require_empty_runtime_store(store: &SessionStore, config: &RuntimeServiceConfig) -> Result<()> {
    for relative in [
        "runs",
        "manifests",
        "live_command_journals",
        "recovery",
        "temp",
        "objects/pins",
    ] {
        require_empty_store_namespace(store, relative)?;
    }
    if !store.list_run_intents()?.is_empty() {
        bail!("runtime recovery requires no durable run intents");
    }
    require_empty_batch_namespace(store)?;

    require_runtime_recovery_scheduler_state(store, config, None)
}

fn require_retained_cancelled_runtime_store(
    store: &SessionStore,
    config: &RuntimeServiceConfig,
    pins: &[retained_cancelled_runs::RetainedCancelledRunPin],
) -> Result<()> {
    let retained_run_ids = pins
        .iter()
        .map(|pin| pin.run_id.clone())
        .collect::<BTreeSet<_>>();
    require_retained_runtime_store_for_run_ids(store, config, &retained_run_ids)
}

fn require_retained_terminal_runtime_store(
    store: &SessionStore,
    config: &RuntimeServiceConfig,
    pins: &[retained_terminal_runs::RetainedTerminalRunPin],
) -> Result<()> {
    let retained_run_ids = pins
        .iter()
        .map(|pin| pin.run_id.clone())
        .collect::<BTreeSet<_>>();
    require_retained_runtime_store_for_run_ids(store, config, &retained_run_ids)
}

fn require_retained_runtime_store_for_run_ids(
    store: &SessionStore,
    config: &RuntimeServiceConfig,
    retained_run_ids: &BTreeSet<String>,
) -> Result<()> {
    for relative in ["manifests", "live_command_journals", "recovery", "temp"] {
        require_empty_store_namespace(store, relative)?;
    }
    require_empty_batch_namespace(store)?;
    require_runtime_recovery_scheduler_state(store, config, Some(retained_run_ids))
}

fn require_runtime_recovery_scheduler_state(
    store: &SessionStore,
    config: &RuntimeServiceConfig,
    retained_run_ids: Option<&BTreeSet<String>>,
) -> Result<()> {
    let scheduler_root = checked_path(store.root(), "scheduler_pools")?;
    reject_link(&scheduler_root)?;
    let expected_names = [
        format!("{}.resources.json", config.compute_pool_id),
        format!("{}.preparation-resources.json", config.preparation_pool_id),
        format!("{}.json", config.compute_pool_id),
        format!("{}.preparation.json", config.preparation_pool_id),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    for entry in fs::read_dir(&scheduler_root)? {
        let entry = entry?;
        reject_link(&entry.path())?;
        if !entry.file_type()?.is_file() {
            bail!("scheduler pool namespace contains a non-file entry");
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("scheduler pool entry is not UTF-8"))?;
        if !expected_names.contains(&name) {
            bail!("scheduler pool namespace contains an unexpected entry {name}");
        }
    }

    let compute = store
        .read_scheduler_resource_pool(&config.compute_pool_id)?
        .context("runtime recovery compute resource pool is missing")?;
    let preparation = store
        .read_preparation_resource_pool(&config.preparation_pool_id)?
        .context("runtime recovery preparation resource pool is missing")?;
    if compute.resources != config.compute_resources
        || preparation.resources != config.preparation_resources
    {
        bail!("scheduler resource pools differ from the pinned application configuration");
    }
    if let Some(checkpoint) = store.read_scheduler_pool_checkpoint(&config.compute_pool_id)? {
        require_runtime_recovery_checkpoint_references(
            &checkpoint.run_ids,
            checkpoint.next_run_id.as_deref(),
            retained_run_ids,
            "compute",
        )?;
    }
    if let Some(checkpoint) =
        store.read_preparation_scheduler_pool_checkpoint(&config.preparation_pool_id)?
    {
        require_runtime_recovery_checkpoint_references(
            &checkpoint.run_ids,
            checkpoint.next_run_id.as_deref(),
            retained_run_ids,
            "preparation",
        )?;
    }
    Ok(())
}

fn require_runtime_recovery_checkpoint_references(
    run_ids: &[String],
    next_run_id: Option<&str>,
    retained_run_ids: Option<&BTreeSet<String>>,
    role: &str,
) -> Result<()> {
    match retained_run_ids {
        Some(allowed) => {
            if run_ids.iter().any(|run_id| !allowed.contains(run_id))
                || next_run_id.is_some_and(|run_id| !allowed.contains(run_id))
            {
                bail!(
                    "{role} scheduler checkpoint references a run outside the pinned retained-run inventory"
                );
            }
        }
        None if !run_ids.is_empty() || next_run_id.is_some() => {
            bail!("{role} scheduler checkpoint still references work");
        }
        None => {}
    }
    Ok(())
}

fn expected_child<'a>(
    owner: &'a RuntimeServiceOwnerDescriptor,
    role: &str,
) -> Result<&'a RuntimeServiceChild> {
    let children = owner
        .children
        .iter()
        .filter(|child| child.role == role)
        .collect::<Vec<_>>();
    if children.len() != 1 {
        bail!("runtime recovery requires exactly one child role {role}");
    }
    let child = children[0];
    if child.status != "exited_success" {
        bail!("runtime recovery requires the child role {role} to have exited successfully");
    }
    Ok(child)
}

fn require_scheduler_drained_event(
    bytes: &[u8],
    role: &str,
    child: &RuntimeServiceChild,
    owner: &RuntimeServiceOwnerDescriptor,
    pool_id: &str,
    generation: u64,
) -> Result<()> {
    let expected_commit = owner
        .build_commit
        .as_deref()
        .context("unknown runtime owner is missing its historical build commit")?;
    let expected_snapshot = owner
        .build_snapshot
        .as_deref()
        .context("unknown runtime owner is missing its historical build snapshot")?;
    let mut found = false;
    for line in bytes.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value["schema_version"] != "scheduler_owner_event.v1"
            || value["event"] != "drained"
        {
            continue;
        }
        let pool_identity_matches = match (
            value["pool_id"].as_str(),
            value["generation"].as_u64(),
        ) {
            // The current scheduler owner-control producer emits null pool
            // fields for its terminal drain event.  The durable owner
            // descriptor and resource-pool records above still pin both
            // scheduler identities; accept the producer's versioned shape
            // while validating optional future pool fields when present.
            (None, None) => true,
            (Some(event_pool), Some(event_generation)) => {
                event_pool == pool_id && event_generation == generation
            }
            _ => false,
        };
        if value["role"] != role
            || value["pid"].as_u64() != Some(u64::from(child.pid))
            || value["protocol"] != RUNTIME_SERVICE_OWNER_PROTOCOL
            || value["owner_token"] != owner.owner_token
            || value["git_commit"] != expected_commit
            || value["source_snapshot_sha256"] != expected_snapshot
            || !pool_identity_matches
        {
            bail!("runtime recovery scheduler role {role} drained evidence identity mismatch");
        }
        found = true;
    }
    if !found {
        bail!("runtime recovery scheduler role {role} has no drained evidence");
    }
    Ok(())
}

fn recovery_log_sources(owner: &RuntimeServiceOwnerDescriptor) -> BTreeSet<String> {
    let log_relative = format!("runtime-services/{}", owner.owner_token);
    [
        "compute.stdout.jsonl",
        "compute.stderr.log",
        "preparation.stdout.jsonl",
        "preparation.stderr.log",
        "compute-publisher.stdout.jsonl",
        "compute-publisher.stderr.log",
        "preparation-publisher.stdout.jsonl",
        "preparation-publisher.stderr.log",
    ]
    .into_iter()
    .map(|name| format!("{log_relative}/{name}"))
    .collect()
}

fn recovery_mandatory_log_sources(owner: &RuntimeServiceOwnerDescriptor) -> BTreeSet<String> {
    let log_relative = format!("runtime-services/{}", owner.owner_token);
    [
        "compute.stdout.jsonl",
        "preparation.stdout.jsonl",
    ]
    .into_iter()
    .map(|name| format!("{log_relative}/{name}"))
    .collect()
}

fn observe_recovery_log_sources(
    store: &SessionStore,
    owner: &RuntimeServiceOwnerDescriptor,
) -> Result<BTreeSet<String>> {
    let log_relative = format!("runtime-services/{}", owner.owner_token);
    let log_root = checked_path(store.root(), &log_relative)?;
    let metadata = fs::symlink_metadata(&log_root)
        .context("runtime recovery scheduler log directory is missing")?;
    reject_link(&log_root)?;
    if !metadata.is_dir() {
        bail!("runtime recovery scheduler log namespace is not a directory");
    }
    let allowed_logs = recovery_log_sources(owner);
    let mandatory_logs = recovery_mandatory_log_sources(owner);
    let mut observed_logs = BTreeSet::new();
    for entry in fs::read_dir(&log_root)? {
        let entry = entry?;
        reject_link(&entry.path())?;
        if !entry.file_type()?.is_file() {
            bail!("runtime scheduler evidence contains a non-file entry");
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| anyhow::anyhow!("runtime scheduler evidence file is not UTF-8"))?;
        let source = format!("{log_relative}/{name}");
        if !allowed_logs.contains(&source) || !observed_logs.insert(source.clone()) {
            bail!("runtime scheduler evidence contains an unexpected entry {name}");
        }
    }
    if !observed_logs.is_superset(&mandatory_logs) {
        bail!("runtime scheduler evidence is missing a mandatory journal");
    }
    Ok(observed_logs)
}

fn recovery_mandatory_sources(owner: &RuntimeServiceOwnerDescriptor) -> Result<BTreeSet<String>> {
    let compute_pool_id = owner
        .compute_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its compute pool id")?;
    let preparation_pool_id = owner
        .preparation_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its preparation pool id")?;
    let mut sources = BTreeSet::new();
    for source in [
        RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH.to_owned(),
        RUNTIME_SERVICE_OWNER_LOCK_PATH.to_owned(),
        "runtime-services/LAUNCH.json".to_owned(),
        "runtime-services/LAUNCH.lock".to_owned(),
        "runtime-services/STARTUP-GATE.lock".to_owned(),
        format!(
            "runtime-services/{}/compute.stdout.jsonl",
            owner.owner_token
        ),
        format!(
            "runtime-services/{}/preparation.stdout.jsonl",
            owner.owner_token
        ),
        format!("scheduler_pools/{compute_pool_id}.resources.json"),
        format!("scheduler_pools/{preparation_pool_id}.preparation-resources.json"),
        RECOVERY_ARCHIVED_CONFIGURATION_KEY.to_owned(),
    ] {
        if !sources.insert(source.clone()) {
            bail!("runtime recovery mandatory archive source is duplicated: {source}");
        }
    }
    sources.extend(recovery_checkpoint_sources(owner)?);
    Ok(sources)
}

fn validate_recovery_absent_source_path(source: &str) -> Result<()> {
    validate_relative_path(source)?;
    let name = source
        .strip_prefix("scheduler_pools/")
        .context("runtime recovery absent source is not a scheduler checkpoint")?;
    if name.is_empty()
        || name.ends_with(".resources.json")
        || name.ends_with(".preparation-resources.json")
    {
        bail!("runtime recovery absent source is not a checkpoint path: {source}");
    }
    let pool_id = name
        .strip_suffix(".preparation.json")
        .or_else(|| name.strip_suffix(".json"))
        .filter(|value| !value.is_empty())
        .context("runtime recovery absent source is not a checkpoint path")?;
    validate_store_id(pool_id)
}

fn validate_recovery_archived_source_path(source: &str) -> Result<()> {
    validate_relative_path(source)?;
    if source == RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH
        || source == RUNTIME_SERVICE_OWNER_LOCK_PATH
        || source == "runtime-services/LAUNCH.json"
        || source == "runtime-services/LAUNCH.lock"
        || source == "runtime-services/STARTUP-GATE.lock"
        || source == RECOVERY_ARCHIVED_CONFIGURATION_KEY
    {
        return Ok(());
    }
    if let Some(rest) = source.strip_prefix("runtime-services/") {
        let mut components = rest.split('/');
        let owner_token = components
            .next()
            .context("runtime recovery archived log is missing its owner token")?;
        let name = components
            .next()
            .context("runtime recovery archived log is missing its file name")?;
        if components.next().is_some() {
            bail!("runtime recovery archived log has unexpected path components: {source}");
        }
        validate_store_id(owner_token)?;
        if matches!(
            name,
            "compute.stdout.jsonl"
                | "compute.stderr.log"
                | "preparation.stdout.jsonl"
                | "preparation.stderr.log"
                | "compute-publisher.stdout.jsonl"
                | "compute-publisher.stderr.log"
                | "preparation-publisher.stdout.jsonl"
                | "preparation-publisher.stderr.log"
        ) {
            return Ok(());
        }
        bail!("runtime recovery archived log is not on the producer allowlist: {source}");
    }
    if let Some(name) = source.strip_prefix("scheduler_pools/") {
        let pool_id = name
            .strip_suffix(".preparation-resources.json")
            .or_else(|| name.strip_suffix(".resources.json"))
            .or_else(|| name.strip_suffix(".preparation.json"))
            .or_else(|| name.strip_suffix(".json"))
            .filter(|value| !value.is_empty())
            .context("runtime recovery scheduler source is not a recognized file")?;
        validate_store_id(pool_id)?;
        return Ok(());
    }
    bail!("runtime recovery archived source is not on the allowlist: {source}");
}

fn recovery_checkpoint_sources(owner: &RuntimeServiceOwnerDescriptor) -> Result<BTreeSet<String>> {
    let compute_pool_id = owner
        .compute_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its compute pool id")?;
    let preparation_pool_id = owner
        .preparation_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its preparation pool id")?;
    let sources = [
        format!("scheduler_pools/{compute_pool_id}.json"),
        format!("scheduler_pools/{preparation_pool_id}.preparation.json"),
    ]
    .into_iter()
    .collect::<BTreeSet<_>>();
    for source in &sources {
        validate_recovery_absent_source_path(source)?;
    }
    Ok(sources)
}

fn scheduler_checkpoint_sequence(bytes: &[u8], role: &str, pool_id: &str) -> Result<u64> {
    let mut sequence = None;
    for line in bytes.split(|byte| *byte == b'\n') {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if value.get("pool_checkpoint_sequence").is_none()
            || value.get("pool_id").and_then(serde_json::Value::as_str) != Some(pool_id)
        {
            continue;
        }
        if value.get("status").and_then(serde_json::Value::as_str) != Some("drained")
            || value
                .get("shutdown_requested")
                .and_then(serde_json::Value::as_bool)
                != Some(true)
        {
            bail!("runtime recovery scheduler {role} summary is not a terminal drain");
        }
        let current = value
            .get("pool_checkpoint_sequence")
            .and_then(serde_json::Value::as_u64)
            .context("runtime recovery scheduler summary has no checkpoint sequence")?;
        if current == 0
            && (value
                .get("scheduled_count")
                .and_then(serde_json::Value::as_u64)
                != Some(0)
                || value
                    .get("executed")
                    .and_then(serde_json::Value::as_array)
                    .map_or(true, |executed| !executed.is_empty()))
        {
            bail!(
                "runtime recovery scheduler {role} zero-checkpoint summary reports completed work"
            );
        }
        if sequence.replace(current).is_some() {
            bail!("runtime recovery scheduler {role} emitted duplicate summaries");
        }
    }
    sequence.with_context(|| {
        format!(
            "runtime recovery scheduler {role} emitted no terminal checkpoint summary"
        )
    })
}

fn observe_recovery_checkpoint_absences(
    store: &SessionStore,
    owner: &RuntimeServiceOwnerDescriptor,
) -> Result<BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>> {
    let compute_pool_id = owner
        .compute_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its compute pool id")?;
    let preparation_pool_id = owner
        .preparation_pool_id
        .as_deref()
        .context("runtime recovery owner is missing its preparation pool id")?;
    let observations = [
        (
            RUNTIME_SERVICE_COMPUTE_ROLE,
            compute_pool_id,
            format!("scheduler_pools/{compute_pool_id}.json"),
        ),
        (
            RUNTIME_SERVICE_PREPARATION_ROLE,
            preparation_pool_id,
            format!("scheduler_pools/{preparation_pool_id}.preparation.json"),
        ),
    ];
    let mut absent = BTreeMap::new();
    for (role, pool_id, checkpoint_relative) in observations {
        let log_relative = format!(
            "runtime-services/{}/{}.stdout.jsonl",
            owner.owner_token, role
        );
        let log = read_stable_regular_path(
            &checked_path(store.root(), &log_relative)?,
            MAX_RECOVERY_LOG_BYTES,
            "runtime recovery scheduler summary",
        )?;
        let sequence = scheduler_checkpoint_sequence(&log, role, pool_id)?;
        let checkpoint = checked_path(store.root(), &checkpoint_relative)?;
        match fs::symlink_metadata(&checkpoint) {
            Ok(metadata) => {
                reject_link(&checkpoint)?;
                if !metadata.is_file() {
                    bail!("runtime recovery scheduler checkpoint is not a regular file");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if sequence != 0 {
                    bail!(
                        "runtime recovery scheduler {role} omitted checkpoint sequence {sequence}"
                    );
                }
                absent.insert(
                    checkpoint_relative,
                    RuntimeServiceRecoveryAbsentSourceReason::SchedulerCheckpointNotPublished,
                );
            }
            Err(error) => return Err(error).context("observe runtime recovery checkpoint"),
        }
    }
    Ok(absent)
}

fn archive_exact_file(
    root: &Path,
    archive_relative: &str,
    source_relative: &str,
    maximum: usize,
    archived: &mut BTreeMap<String, String>,
) -> Result<Vec<u8>> {
    archive_exact_file_mode(root, archive_relative, source_relative, maximum, archived, false)
}

fn archive_exact_file_mode(
    root: &Path,
    archive_relative: &str,
    source_relative: &str,
    maximum: usize,
    archived: &mut BTreeMap<String, String>,
    preview_only: bool,
) -> Result<Vec<u8>> {
    validate_relative_path(source_relative)?;
    let source = checked_path(root, source_relative)?;
    let bytes = read_stable_regular_path(&source, maximum, source_relative)?;
    let digest = crate::hex_sha256(&bytes);
    let name = source
        .file_name()
        .and_then(|value| value.to_str())
        .context("runtime recovery source file name is not UTF-8")?;
    validate_store_id(name)?;
    let destination_relative = format!("{archive_relative}/{name}");
    let destination_path = checked_path(root, &destination_relative)?;
    let destination = if preview_only || destination_path.exists() {
        destination_path
    } else {
        create_parent(root, &destination_relative)?
    };
    if destination.exists() {
        let existing = read_stable_regular_path(
            &destination,
            maximum,
            "runtime recovery archive evidence",
        )?;
        if existing != bytes {
            bail!("runtime recovery archive evidence changed for {source_relative}");
        }
    } else if !preview_only {
        crate::durability::atomic_write_owner(&destination, &bytes)?;
    }
    if archived
        .insert(source_relative.to_owned(), digest.clone())
        .is_some()
    {
        bail!("runtime recovery archive source was duplicated");
    }
    Ok(bytes)
}

fn archive_exact_bytes(
    root: &Path,
    archive_relative: &str,
    archive_name: &str,
    source_key: &str,
    bytes: &[u8],
    maximum: usize,
    archived: &mut BTreeMap<String, String>,
) -> Result<()> {
    archive_exact_bytes_mode(root, archive_relative, archive_name, source_key, bytes, maximum, archived, false)
}

fn archive_exact_bytes_mode(
    root: &Path,
    archive_relative: &str,
    archive_name: &str,
    source_key: &str,
    bytes: &[u8],
    maximum: usize,
    archived: &mut BTreeMap<String, String>,
    preview_only: bool,
) -> Result<()> {
    validate_relative_path(source_key)?;
    validate_store_id(archive_name)?;
    if bytes.len() > maximum {
        bail!("runtime recovery archive source exceeds its byte budget");
    }
    let digest = crate::hex_sha256(bytes);
    let destination_relative = format!("{archive_relative}/{archive_name}");
    let destination_path = checked_path(root, &destination_relative)?;
    let destination = if preview_only || destination_path.exists() {
        destination_path
    } else {
        create_parent(root, &destination_relative)?
    };
    if destination.exists() {
        let existing = read_stable_regular_path(
            &destination,
            maximum,
            "runtime recovery archive evidence",
        )?;
        if existing != bytes {
            bail!("runtime recovery archive evidence changed for {source_key}");
        }
    } else if !preview_only {
        crate::durability::atomic_write_owner(&destination, bytes)?;
    }
    if archived.insert(source_key.to_owned(), digest).is_some() {
        bail!("runtime recovery archive source was duplicated");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RecoveryApplicationBinding {
    ExternalOnly { raw_sha256: String },
    Persisted { raw_sha256: String },
}

fn validate_recovery_application_configuration(
    store: &SessionStore,
    candidate: &RuntimeServiceConfig,
    external_config_sha256: &str,
) -> Result<RecoveryApplicationBinding> {
    let application_path = checked_path(store.root(), "runtime-services/APPLICATION.json")?;
    match fs::symlink_metadata(&application_path) {
        Ok(_) => {
            let application_bytes = read_stable_regular_path(
                &application_path,
                MAX_RECOVERY_REQUEST_BYTES,
                "persisted runtime service application configuration",
            )?;
            let persisted: RuntimeServiceConfig = serde_json::from_slice(&application_bytes)
                .context("parse persisted runtime service application configuration")?;
            persisted.validate()?;
            persisted.require_application_binding(store, &candidate.target_id)?;
            if persisted != *candidate {
                bail!("persisted application configuration differs from recovery request");
            }
            Ok(RecoveryApplicationBinding::Persisted {
                raw_sha256: crate::hex_sha256(&application_bytes),
            })
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(RecoveryApplicationBinding::ExternalOnly {
                raw_sha256: external_config_sha256.into(),
            })
        }
        Err(error) => Err(error)
            .context("observe persisted runtime service application configuration"),
    }
}

fn application_binding_manifest_value(
    binding: &RecoveryApplicationBinding,
) -> serde_json::Value {
    match binding {
        RecoveryApplicationBinding::ExternalOnly { raw_sha256 } => serde_json::json!({
            "mode": "external_only",
            "raw_sha256": raw_sha256,
        }),
        RecoveryApplicationBinding::Persisted { raw_sha256 } => serde_json::json!({
            "mode": "persisted",
            "raw_sha256": raw_sha256,
        }),
    }
}

fn archive_runtime_evidence(
    store: &SessionStore,
    owner: &RuntimeServiceOwnerDescriptor,
    request_sha256: &str,
    config_sha256: &str,
    configuration_bytes: &[u8],
    application_binding: &RecoveryApplicationBinding,
) -> Result<(
    String,
    String,
    BTreeMap<String, String>,
    BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>,
)> {
    let archive_relative = format!("runtime-services/recovery/{request_sha256}/archive");
    let mandatory_sources = recovery_mandatory_sources(owner)?;
    if crate::hex_sha256(configuration_bytes) != config_sha256 {
        bail!("runtime recovery raw configuration bytes differ from the request pin");
    }
    let observed_logs = observe_recovery_log_sources(store, owner)?;
    let absent_sources = observe_recovery_checkpoint_absences(store, owner)?;
    let mut archive_sources = mandatory_sources.clone();
    for source in absent_sources.keys() {
        if !archive_sources.remove(source) {
            bail!("runtime recovery absent source is not mandatory: {source}");
        }
    }
    archive_sources.extend(observed_logs);
    let mut archived = BTreeMap::new();
    for source in &archive_sources {
        if source == RECOVERY_ARCHIVED_CONFIGURATION_KEY {
            continue;
        }
        archive_exact_file(
            store.root(),
            &archive_relative,
            source,
            if source.ends_with(".jsonl") || source.ends_with(".log") {
                MAX_RECOVERY_LOG_BYTES
            } else {
                MAX_RECOVERY_REQUEST_BYTES
            },
            &mut archived,
        )?;
    }
    archive_exact_bytes(
        store.root(),
        &archive_relative,
        RECOVERY_ARCHIVED_CONFIGURATION_KEY,
        RECOVERY_ARCHIVED_CONFIGURATION_KEY,
        configuration_bytes,
        MAX_RECOVERY_REQUEST_BYTES,
        &mut archived,
    )?;
    if archived.len() != archive_sources.len()
        || archived.len() + absent_sources.len() < mandatory_sources.len()
        || archived.len() + absent_sources.len() > MAX_RECOVERY_ARCHIVED_FILES
    {
        bail!("runtime recovery evidence has an incomplete inventory");
    }
    let manifest_relative = format!("{archive_relative}/manifest.json");
    let manifest_path = create_parent(store.root(), &manifest_relative)?;
    let manifest_value = serde_json::json!({
        "schema_version": "runtime_service_recovery_archive.v1",
        "request_sha256": request_sha256,
        "config_sha256": config_sha256,
        "application_binding": application_binding_manifest_value(application_binding),
        "files": archived.clone(),
        "absent_sources": absent_sources.clone(),
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest_value)?;
    if manifest_bytes.len() > MAX_RECOVERY_RECEIPT_BYTES {
        bail!("runtime recovery archive manifest exceeds its byte budget");
    }
    let published_manifest = match read_optional_stable_regular_path(
        &manifest_path,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime recovery archive manifest",
    )? {
        Some(existing) if existing != manifest_bytes => {
            bail!("runtime recovery archive manifest changed during recovery")
        }
        Some(existing) => existing,
        None => {
            crate::durability::atomic_write_owner(&manifest_path, &manifest_bytes)?;
            manifest_bytes
        }
    };
    let archive_path = manifest_path
        .to_str()
        .context("runtime recovery archive path is not UTF-8")?
        .to_owned();
    Ok((
        archive_path,
        crate::hex_sha256(&published_manifest),
        archived,
        absent_sources,
    ))
}

fn validate_receipt_for_request(
    receipt: &RuntimeServiceRecoveryReceipt,
    request: &RuntimeServiceRecoveryRequest,
    request_sha256: &str,
    config_sha256: &str,
) -> Result<()> {
    if receipt.request_id != request.request_id
        || receipt.request_sha256 != request_sha256
        || receipt.config_sha256 != config_sha256
        || receipt.target_id != request.expected_owner.target_id
    {
        bail!("runtime recovery receipt does not match the pinned request");
    }
    if receipt.historical_build_commit
        != request
            .expected_owner
            .build_commit
            .as_deref()
            .context("recovery request is missing historical build commit")?
        || receipt.historical_build_snapshot
            != request
                .expected_owner
                .build_snapshot
                .as_deref()
                .context("recovery request is missing historical build snapshot")?
    {
        bail!("runtime recovery receipt historical build identity mismatch");
    }
    Ok(())
}

fn verify_archived_application_binding(
    store: &SessionStore,
    receipt: &RuntimeServiceRecoveryReceipt,
    manifest: &serde_json::Value,
) -> Result<()> {
    let application_path = checked_path(store.root(), "runtime-services/APPLICATION.json")?;
    let Some(binding) = manifest.get("application_binding") else {
        // Archives written before the binding metadata existed retain the old
        // strict rule: an application configuration must already be present.
        require_existing_regular_path(store.root(), "runtime-services/APPLICATION.json")?;
        return Ok(());
    };
    let object = binding
        .as_object()
        .context("runtime recovery application binding is not an object")?;
    if object.len() != 2 {
        bail!("runtime recovery application binding contains unknown fields");
    }
    let mode = object
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .context("runtime recovery application binding mode is missing")?;
    let raw_sha256 = object
        .get("raw_sha256")
        .and_then(serde_json::Value::as_str)
        .context("runtime recovery application binding raw SHA-256 is missing")?;
    validate_lower_hex(
        raw_sha256,
        "runtime recovery application binding raw SHA-256",
        64,
    )?;
    match mode {
        "external_only" => {
            if raw_sha256 != receipt.config_sha256.as_str() {
                bail!("external-only application binding is not pinned to the recovery configuration");
            }
            match fs::symlink_metadata(&application_path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Ok(_) => bail!(
                    "external-only recovery requires APPLICATION.json to remain absent"
                ),
                Err(error) => Err(error)
                    .context("observe external-only application configuration"),
            }
        }
        "persisted" => {
            let application_bytes = read_stable_regular_path(
                &application_path,
                MAX_RECOVERY_REQUEST_BYTES,
                "persisted runtime service application configuration",
            )?;
            if crate::hex_sha256(&application_bytes) != raw_sha256 {
                bail!("persisted application configuration digest differs from the archive binding");
            }
            Ok(())
        }
        _ => bail!("unsupported runtime recovery application binding mode"),
    }
}

fn verify_archived_evidence(
    store: &SessionStore,
    receipt: &RuntimeServiceRecoveryReceipt,
) -> Result<()> {
    let manifest_path = recovery_archive_manifest_path(store, receipt)?;
    let manifest_bytes = read_stable_regular_path(
        &manifest_path,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime recovery archive manifest",
    )?;
    if crate::hex_sha256(&manifest_bytes) != receipt.archived_evidence_sha256 {
        bail!("runtime recovery archive manifest digest differs from the receipt");
    }
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .context("parse runtime recovery archive manifest")?;
    let manifest_absent_sources = manifest
        .get("absent_sources")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    if manifest["schema_version"] != "runtime_service_recovery_archive.v1"
        || manifest["request_sha256"] != receipt.request_sha256
        || manifest["config_sha256"] != receipt.config_sha256
        || manifest["files"]
            != serde_json::to_value(&receipt.archived_files)
                .context("serialize runtime recovery archive inventory")?
        || manifest_absent_sources
            != serde_json::to_value(&receipt.archived_absent_sources)
                .context("serialize runtime recovery absent-source inventory")?
    {
        bail!("runtime recovery archive manifest does not match the receipt");
    }
    verify_archived_application_binding(store, receipt, &manifest)?;
    let owner_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
    let current_owner_bytes = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime recovery owner descriptor",
    )?;
    let current_owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&current_owner_bytes)
        .context("parse runtime recovery owner descriptor for archive inventory")?;
    validate_descriptor(&current_owner)?;
    let mandatory_sources = recovery_mandatory_sources(&current_owner)?;
    let mut allowed_sources = mandatory_sources.clone();
    allowed_sources.extend(recovery_log_sources(&current_owner));
    let archived_sources = receipt
        .archived_files
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let absent_sources = receipt
        .archived_absent_sources
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let checkpoint_sources = recovery_checkpoint_sources(&current_owner)?;
    let coverage = archived_sources
        .union(&absent_sources)
        .cloned()
        .collect::<BTreeSet<_>>();
    if !absent_sources.is_subset(&checkpoint_sources)
        || !archived_sources.is_disjoint(&absent_sources)
        || !archived_sources.is_subset(&allowed_sources)
        || !coverage.is_superset(&mandatory_sources)
        || !coverage.is_subset(&allowed_sources)
    {
        bail!("runtime recovery archive inventory is missing or contains unexpected evidence");
    }
    let observed_logs = observe_recovery_log_sources(store, &current_owner)?;
    let observed_absent_sources = observe_recovery_checkpoint_absences(store, &current_owner)?
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    if observed_absent_sources != absent_sources {
        bail!("runtime recovery absent checkpoint inventory differs from the live namespace");
    }
    let expected_sources = mandatory_sources
        .union(&observed_logs)
        .cloned()
        .collect::<BTreeSet<_>>();
    if coverage != expected_sources {
        bail!("runtime recovery archive inventory is incomplete or contains unexpected evidence");
    }
    let log_prefix = format!("runtime-services/{}/", current_owner.owner_token);
    let archived_logs = archived_sources
        .iter()
        .filter(|source| source.starts_with(&log_prefix))
        .cloned()
        .collect::<BTreeSet<_>>();
    if observed_logs != archived_logs {
        bail!("runtime recovery archive scheduler evidence inventory differs from the live namespace");
    }
    if receipt.archived_files.get(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)
        .map(String::as_str)
        != Some(receipt.owner_sha256_before.as_str())
    {
        bail!("runtime recovery archive does not pin the pre-recovery owner descriptor");
    }
    let archive_root = manifest_path
        .parent()
        .context("runtime recovery archive manifest has no parent")?;
    for (source_relative, expected_digest) in &receipt.archived_files {
        if source_relative == RECOVERY_ARCHIVED_CONFIGURATION_KEY {
            if expected_digest != &receipt.config_sha256 {
                bail!("runtime recovery raw configuration archive digest is not pinned");
            }
            let archive = checked_path(archive_root, RECOVERY_ARCHIVED_CONFIGURATION_KEY)?;
            let archive_bytes = read_stable_regular_path(
                &archive,
                MAX_RECOVERY_REQUEST_BYTES,
                "runtime recovery raw configuration archive",
            )?;
            if crate::hex_sha256(&archive_bytes) != *expected_digest {
                bail!("runtime recovery raw configuration archive digest changed");
            }
            continue;
        }
        let source = checked_path(store.root(), source_relative)?;
        let maximum =
            if source_relative.ends_with(".jsonl") || source_relative.ends_with(".log") {
                MAX_RECOVERY_LOG_BYTES
            } else {
                MAX_RECOVERY_REQUEST_BYTES
            };
        let name = source
            .file_name()
            .and_then(|value| value.to_str())
            .context("runtime recovery evidence file name is not UTF-8")?;
        let archive = checked_path(archive_root, name)?;
        let archive_bytes =
            read_stable_regular_path(&archive, maximum, "runtime recovery archive")?;
        if crate::hex_sha256(&archive_bytes) != *expected_digest {
            bail!("runtime recovery archive digest changed for {source_relative}");
        }
        let source_bytes = read_stable_regular_path(&source, maximum, source_relative)?;
        if source_relative == RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH {
            let current_digest = crate::hex_sha256(&source_bytes);
            if current_digest != receipt.owner_sha256_before
                && current_digest != receipt.owner_sha256_after
            {
                bail!("runtime recovery owner descriptor changed outside the pinned transition");
            }
        } else if archive_bytes != source_bytes {
            bail!("runtime recovery archive evidence does not match {source_relative}");
        }
    }
    Ok(())
}

fn recovery_archive_manifest_path(
    store: &SessionStore,
    receipt: &RuntimeServiceRecoveryReceipt,
) -> Result<PathBuf> {
    let path = Path::new(&receipt.archived_evidence_path);
    let root = fs::canonicalize(store.root())?;
    let relative = path
        .strip_prefix(&root)
        .context("runtime recovery archive is outside the session store")?;
    let relative = relative
        .to_str()
        .context("runtime recovery archive path is not UTF-8")?;
    let checked = checked_path(store.root(), relative)?;
    if checked != path {
        bail!("runtime recovery archive path is not canonical");
    }
    Ok(checked)
}

fn container_recovery_archive_manifest_path(
    store: &SessionStore,
    receipt: &RuntimeServiceContainerRecoveryReceipt,
) -> Result<PathBuf> {
    let path = Path::new(&receipt.archived_evidence_path);
    let root = fs::canonicalize(store.root())?;
    let relative = path
        .strip_prefix(&root)
        .context("runtime service container recovery archive is outside the session store")?;
    let relative = relative
        .to_str()
        .context("runtime service container recovery archive path is not UTF-8")?;
    let checked = checked_path(store.root(), relative)?;
    if checked != path {
        bail!("runtime service container recovery archive path is not canonical");
    }
    Ok(checked)
}

fn observe_container_recovery_checkpoint_absences(
    store: &SessionStore,
    owner: &RuntimeServiceOwnerDescriptor,
) -> Result<BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>> {
    let mut absent = BTreeMap::new();
    for source in recovery_checkpoint_sources(owner)? {
        let path = checked_path(store.root(), &source)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) => {
                reject_link(&path)?;
                if !metadata.is_file() {
                    bail!("runtime service container recovery checkpoint is not a regular file");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                absent.insert(
                    source,
                    RuntimeServiceRecoveryAbsentSourceReason::SchedulerCheckpointNotPublished,
                );
            }
            Err(error) => {
                return Err(error).context("observe runtime service container recovery checkpoint")
            }
        }
    }
    Ok(absent)
}

fn archive_container_runtime_evidence(
    store: &SessionStore,
    owner: &RuntimeServiceOwnerDescriptor,
    request_sha256: &str,
    config_sha256: &str,
    configuration_bytes: &[u8],
    application: &RuntimeServiceApplicationPin,
    attestation_sha256: &str,
    ledger_snapshot_sha256: &str,
    prior_ready_owner_proof_sha256: &str,
    preview_only: bool,
) -> Result<(
    String,
    String,
    BTreeMap<String, String>,
    BTreeMap<String, RuntimeServiceRecoveryAbsentSourceReason>,
)> {
    let archive_relative = format!(
        "runtime-services/container-recovery/{request_sha256}/archive"
    );
    if crate::hex_sha256(configuration_bytes) != config_sha256 {
        bail!("runtime service container recovery configuration bytes differ from the request pin");
    }
    let mandatory_sources = recovery_mandatory_sources(owner)?;
    let observed_logs = observe_recovery_log_sources(store, owner)?;
    let absent_sources = observe_container_recovery_checkpoint_absences(store, owner)?;
    let mut archive_sources = mandatory_sources.clone();
    for source in absent_sources.keys() {
        if !archive_sources.remove(source) {
            bail!("runtime service container recovery absent source is not mandatory: {source}");
        }
    }
    archive_sources.extend(observed_logs);
    let mut archived = BTreeMap::new();
    for source in &archive_sources {
        if source == CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY {
            continue;
        }
        archive_exact_file_mode(
            store.root(),
            &archive_relative,
            source,
            if source.ends_with(".jsonl") || source.ends_with(".log") {
                MAX_RECOVERY_LOG_BYTES
            } else {
                MAX_RECOVERY_REQUEST_BYTES
            },
            &mut archived,
            preview_only,
        )?;
    }
    archive_exact_bytes_mode(
        store.root(),
        &archive_relative,
        CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY,
        CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY,
        configuration_bytes,
        MAX_RECOVERY_REQUEST_BYTES,
        &mut archived,
        preview_only,
    )?;
    if archived.len() + absent_sources.len() < mandatory_sources.len()
        || archived.len() + absent_sources.len() > MAX_RECOVERY_ARCHIVED_FILES
    {
        bail!("runtime service container recovery evidence has an incomplete inventory");
    }
    let manifest_value = serde_json::json!({
        "schema_version": "runtime_service_container_recovery_archive.v1",
        "request_sha256": request_sha256,
        "config_sha256": config_sha256,
        "application": application,
        "attestation_sha256": attestation_sha256,
        "ledger_snapshot_sha256": ledger_snapshot_sha256,
        "prior_ready_owner_proof_sha256": prior_ready_owner_proof_sha256,
        "files": archived.clone(),
        "absent_sources": absent_sources.clone(),
    });
    let manifest_bytes = serde_json::to_vec_pretty(&manifest_value)?;
    if manifest_bytes.len() > MAX_RECOVERY_RECEIPT_BYTES {
        bail!("runtime service container recovery archive manifest exceeds its byte budget");
    }
    let manifest_relative = format!("{archive_relative}/manifest.json");
    let manifest_path = if preview_only { checked_path(store.root(), &manifest_relative)? }
        else { create_parent(store.root(), &manifest_relative)? };
    let published_manifest = match read_optional_stable_regular_path(
        &manifest_path,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime service container recovery archive manifest",
    )? {
        Some(existing) if existing != manifest_bytes => {
            bail!("runtime service container recovery archive manifest changed")
        }
        Some(existing) => existing,
        None => {
            if !preview_only { crate::durability::atomic_write_owner(&manifest_path, &manifest_bytes)?; }
            manifest_bytes
        }
    };
    let archive_path = manifest_path
        .to_str()
        .context("runtime service container recovery archive path is not UTF-8")?
        .to_owned();
    Ok((
        archive_path,
        crate::hex_sha256(&published_manifest),
        archived,
        absent_sources,
    ))
}

fn validate_container_receipt_for_request(
    receipt: &RuntimeServiceContainerRecoveryReceipt,
    request: &RuntimeServiceContainerRecoveryRequest,
    request_sha256: &str,
    store_root_sha256: &str,
    ledger_root_sha256: &str,
    attestation_sha256: &str,
    recovery_build_commit: &str,
    recovery_build_snapshot: &str,
) -> Result<()> {
    let expected_outcome = match request.schema_version.as_str() {
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA => "empty_namespace_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2 => "retained_cancelled_runs_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3 => "retained_terminal_runs_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4 => "retained_manual_held_runs_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 => "retained_attempt_history_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 => "retained_pending_inboxes_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 => "retained_absent_inboxes_recovered",
        _ => bail!("unsupported runtime service container recovery request schema"),
    };
    if receipt.request_id != request.request_id
        || receipt.request_sha256 != request_sha256
        || receipt.outcome != expected_outcome
        || receipt.config_sha256 != request.config_sha256
        || receipt.target_id != request.expected_owner.target_id
        || receipt.store_root_sha256 != store_root_sha256
        || receipt.application != request.application
        || receipt.ledger_root_sha256 != ledger_root_sha256
        || receipt.ledger_snapshot_sha256 != request.ledger_snapshot_sha256
        || receipt.attestation_sha256 != attestation_sha256
        || receipt.docker_manifest_sha256 != request.docker_manifest_sha256
        || receipt.prior_ready_owner_proof_sha256 != request.prior_ready_owner_proof_sha256
        || receipt.device_release_mapping_sha256 != request.device_release_mapping_sha256
        || receipt.historical_build_commit
            != request
                .expected_owner
                .build_commit
                .as_deref()
                .context("container recovery request is missing historical build commit")?
        || receipt.historical_build_snapshot
            != request
                .expected_owner
                .build_snapshot
                .as_deref()
                .context("container recovery request is missing historical build snapshot")?
        || receipt.executor_build_commit != recovery_build_commit
        || receipt.executor_build_snapshot != recovery_build_snapshot
    {
        bail!("runtime service container recovery receipt does not match the pinned request");
    }
    if receipt.owner_sha256_before != request.owner_sha256 {
        bail!("runtime service container recovery receipt owner pin differs from request");
    }
    if receipt.owner_state_before != state_name(request.expected_owner.state) {
        bail!("runtime service container recovery receipt owner state differs from request");
    }
    Ok(())
}

fn verify_container_recovery_archive(
    store: &SessionStore,
    candidate: &RuntimeServiceConfig,
    request: &RuntimeServiceContainerRecoveryRequest,
    receipt: &RuntimeServiceContainerRecoveryReceipt,
) -> Result<()> {
    let manifest_path = container_recovery_archive_manifest_path(store, receipt)?;
    let expected_manifest_path = checked_path(
        store.root(),
        &format!(
            "runtime-services/container-recovery/{}/archive/manifest.json",
            receipt.request_sha256
        ),
    )?;
    if manifest_path != expected_manifest_path {
        bail!("runtime service container recovery archive path is not request-scoped");
    }
    let manifest_bytes = read_stable_regular_path(
        &manifest_path,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime service container recovery archive manifest",
    )?;
    if crate::hex_sha256(&manifest_bytes) != receipt.archived_evidence_sha256 {
        bail!("runtime service container recovery archive manifest digest changed");
    }
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)
        .context("parse runtime service container recovery archive manifest")?;
    if manifest["schema_version"] != "runtime_service_container_recovery_archive.v1"
        || manifest["request_sha256"] != receipt.request_sha256
        || manifest["config_sha256"] != request.config_sha256
        || manifest["attestation_sha256"] != receipt.attestation_sha256
        || manifest["ledger_snapshot_sha256"] != request.ledger_snapshot_sha256
        || manifest["prior_ready_owner_proof_sha256"]
            != request.prior_ready_owner_proof_sha256
        || manifest["files"] != serde_json::to_value(&receipt.archived_files)?
        || manifest["absent_sources"]
            != serde_json::to_value(&receipt.archived_absent_sources)?
        || manifest["application"] != serde_json::to_value(&receipt.application)?
    {
        bail!("runtime service container recovery archive manifest does not match receipt");
    }
    let owner_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
    let owner_bytes = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service container recovery owner descriptor",
    )?;
    let owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&owner_bytes)
        .context("parse runtime service container recovery owner descriptor")?;
    validate_descriptor(&owner)?;
    let mandatory_sources = recovery_mandatory_sources(&owner)?;
    let mut allowed_sources = mandatory_sources.clone();
    allowed_sources.extend(recovery_log_sources(&owner));
    let archived_sources = receipt
        .archived_files
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let absent_sources = receipt
        .archived_absent_sources
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    let coverage = archived_sources
        .union(&absent_sources)
        .cloned()
        .collect::<BTreeSet<_>>();
    if !absent_sources.is_subset(&recovery_checkpoint_sources(&owner)?)
        || !archived_sources.is_disjoint(&absent_sources)
        || !archived_sources.is_subset(&allowed_sources)
        || !coverage.is_superset(&mandatory_sources)
    {
        bail!("runtime service container recovery archive inventory is incomplete");
    }
    if receipt
        .archived_files
        .get(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)
        .map(String::as_str)
        != Some(request.owner_sha256.as_str())
    {
        bail!("runtime service container recovery archive does not pin the original owner");
    }
    let observed_logs = observe_recovery_log_sources(store, &owner)?;
    let observed_absent = observe_container_recovery_checkpoint_absences(store, &owner)?
        .keys()
        .cloned()
        .collect::<BTreeSet<_>>();
    if observed_absent != absent_sources {
        bail!("runtime service container recovery checkpoint inventory changed");
    }
    let expected_sources = mandatory_sources
        .union(&observed_logs)
        .cloned()
        .collect::<BTreeSet<_>>();
    if coverage != expected_sources {
        bail!("runtime service container recovery archive inventory changed");
    }
    let archive_root = manifest_path
        .parent()
        .context("runtime service container recovery archive has no parent")?;
    for (source_relative, expected_digest) in &receipt.archived_files {
        let name = if source_relative == CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY {
            CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY
        } else {
            Path::new(source_relative)
                .file_name()
                .and_then(|value| value.to_str())
                .context("runtime service container recovery source name is not UTF-8")?
        };
        let archive = checked_path(archive_root, name)?;
        let maximum = if source_relative.ends_with(".jsonl") || source_relative.ends_with(".log") {
            MAX_RECOVERY_LOG_BYTES
        } else {
            MAX_RECOVERY_REQUEST_BYTES
        };
        let archive_bytes = read_stable_regular_path(
            &archive,
            maximum,
            "runtime service container recovery archive source",
        )?;
        if crate::hex_sha256(&archive_bytes) != *expected_digest {
            bail!("runtime service container recovery archive source digest changed");
        }
        if source_relative == RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH {
            let current_digest = crate::hex_sha256(&owner_bytes);
            if current_digest != request.owner_sha256 && current_digest != receipt.owner_sha256_after {
                bail!("runtime service container recovery owner changed outside the pinned transition");
            }
        } else if source_relative == CONTAINER_RECOVERY_ARCHIVED_CONFIGURATION_KEY {
            if *expected_digest != request.config_sha256 {
                bail!("runtime service container recovery configuration archive is not pinned");
            }
        } else {
            let source = checked_path(store.root(), source_relative)?;
            let source_bytes = read_stable_regular_path(&source, maximum, source_relative)?;
            if source_bytes != archive_bytes {
                bail!("runtime service container recovery archive source changed: {source_relative}");
            }
        }
    }
    let application_binding = validate_recovery_application_configuration(
        store,
        candidate,
        &request.config_sha256,
    )?;
    if application_pin_from_binding(&application_binding) != receipt.application {
        bail!("runtime service container recovery application binding changed");
    }
    Ok(())
}

fn canonical_container_recovery_failed_owner(
    expected_owner: &RuntimeServiceOwnerDescriptor,
    heartbeat_at: DateTime<Utc>,
) -> Result<RuntimeServiceOwnerDescriptor> {
    let mut descriptor = expected_owner.clone();
    descriptor.state = RuntimeServiceState::Failed;
    descriptor.heartbeat_at = heartbeat_at;
    descriptor.control_address = None;
    // Empty children records that the container teardown did not provide
    // native child-exit evidence. It must never be presented as a drain.
    descriptor.children.clear();
    validate_descriptor(&descriptor)?;
    Ok(descriptor)
}

fn recover_container_proof_locked(
    store: &SessionStore,
    candidate: &RuntimeServiceConfig,
    configuration_bytes: &[u8],
    request: &RuntimeServiceContainerRecoveryRequest,
    request_sha256: &str,
    recovery_build_commit: &str,
    recovery_build_snapshot: &str,
    proof: &container_recovery_proof::RuntimeServiceContainerRecoveryProof,
    ledger_snapshot: &HostResourceLedgerSnapshot,
    recovery_relative: &str,
    owner_lock: &File,
    preview_only: bool,
) -> Result<RuntimeServiceContainerRecoveryReceipt> {
    owner_lock
        .metadata()
        .context("runtime service owner lock disappeared during container recovery")?;
    match request.schema_version.as_str() {
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA => {
            require_empty_runtime_store(store, candidate)?;
        }
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2 => {
            let pins = request
                .retained_cancelled_runs
                .as_deref()
                .context("v2 recovery request lost its retained-run pins after validation")?;
            retained_cancelled_runs::validate_retained_cancelled_runs(store, pins)?;
            require_retained_cancelled_runtime_store(store, candidate, pins)?;
        }
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3 => {
            let pins = request
                .retained_terminal_runs
                .as_deref()
                .context("v3 recovery request lost its retained-run pins after validation")?;
            retained_terminal_runs::validate_retained_terminal_runs(store, pins)?;
            require_retained_terminal_runtime_store(store, candidate, pins)?;
        }
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4 => {
            let terminal = request.retained_terminal_runs.as_deref().context("v4 lost its terminal subset")?;
            let held = request.retained_held_manual_runs.as_deref().context("v4 lost its held-manual subset")?;
            let retained_ids = validate_manual_held_union(store, terminal, held)?;
            for relative in ["manifests", "live_command_journals", "recovery", "temp"] { require_empty_store_namespace(store, relative)?; }
            require_empty_batch_namespace(store)?;
            require_runtime_recovery_scheduler_state(store, candidate, Some(&retained_ids))?;
        }
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 => {
            let terminal = request.retained_terminal_runs.as_deref().context("v5 lost its terminal subset")?;
            let held = request.retained_held_manual_runs.as_deref().context("v5 lost its held-manual subset")?;
            let histories = request.retained_attempt_histories.as_deref().context("v5 lost its attempt-history pins")?;
            let retained_ids = if matches!(request.schema_version.as_str(), RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 | RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7) {
                validate_retained_union(store, terminal, held, Some(histories), request.retained_pending_inboxes.as_deref().context("v6 pending pins disappeared")?, request.retained_absent_inboxes.as_deref().unwrap_or(&[]))?
            } else { validate_attempt_history_union(store, terminal, held, histories)? };
            for relative in ["manifests", "live_command_journals", "recovery", "temp"] { require_empty_store_namespace(store, relative)?; }
            require_empty_batch_namespace(store)?;
            require_runtime_recovery_scheduler_state(store, candidate, Some(&retained_ids))?;
        }
        _ => bail!("unsupported runtime service container recovery request schema"),
    }
    if ledger_snapshot.stable_sha256()? != request.ledger_snapshot_sha256 {
        bail!("runtime service container recovery ledger snapshot changed");
    }
    proof.validate_for_request(request, request_sha256)?;
    let attestation_sha256 = proof.sha256()?;
    let owner_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
    let owner_bytes = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service container recovery owner descriptor",
    )?;
    let current_owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&owner_bytes)
        .context("parse runtime service container recovery owner descriptor")?;
    validate_descriptor(&current_owner)?;
    let current_owner_sha256 = crate::hex_sha256(&owner_bytes);
    let launch_path = checked_path(store.root(), "runtime-services/LAUNCH.json")?;
    let launch_bytes = read_stable_regular_path(
        &launch_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service container recovery launch record",
    )?;
    if crate::hex_sha256(&launch_bytes) != request.launch_sha256 {
        bail!("runtime service container recovery launch record differs from request");
    }
    let launch: RuntimeServiceLaunchRecord = serde_json::from_slice(&launch_bytes)
        .context("parse runtime service container recovery launch record")?;
    if launch.schema_version != "runtime_service_launch.v1"
        || !matches!(launch.state.as_str(), "spawned" | "ready")
        || launch.pid != Some(request.expected_owner.pid)
    {
        bail!("runtime service container recovery launch state is not an exact stopped-owner pin");
    }
    let application_binding = validate_recovery_application_configuration(
        store,
        candidate,
        &request.config_sha256,
    )?;
    if application_pin_from_binding(&application_binding) != request.application {
        bail!("runtime service container recovery application binding differs from request");
    }
    if current_owner_sha256 != request.owner_sha256
        && current_owner.state != RuntimeServiceState::Failed
    {
        bail!("runtime service container recovery owner differs from request");
    }
    if current_owner.state == RuntimeServiceState::Failed {
        let receipt_bytes = read_stable_regular_path(
            &checked_path(store.root(), recovery_relative)?,
            MAX_RECOVERY_RECEIPT_BYTES,
            "runtime service container recovery receipt",
        )?;
        let receipt: RuntimeServiceContainerRecoveryReceipt = serde_json::from_slice(&receipt_bytes)
            .context("parse existing runtime service container recovery receipt")?;
        receipt.validate()?;
        validate_container_receipt_for_request(
            &receipt,
            request,
            request_sha256,
            &request.store_root_sha256,
            &request.ledger_root_sha256,
            &attestation_sha256,
            recovery_build_commit,
            recovery_build_snapshot,
        )?;
        let canonical_failed = canonical_container_recovery_failed_owner(
            &request.expected_owner,
            receipt.created_at.clone(),
        )?;
        let canonical_failed_bytes = serde_json::to_vec_pretty(&canonical_failed)?;
        let canonical_failed_sha256 = crate::hex_sha256(&canonical_failed_bytes);
        if owner_bytes != canonical_failed_bytes
            || current_owner != canonical_failed
            || current_owner_sha256 != canonical_failed_sha256
            || receipt.owner_sha256_after != canonical_failed_sha256
        {
            bail!(
                "runtime service container recovery failed owner is not the canonical pinned transition"
            );
        }
        verify_container_recovery_archive(store, candidate, request, &receipt)?;
        if preview_only || receipt.status == "recovered" {
            return Ok(receipt);
        }
        let mut completed = receipt;
        completed.status = "recovered".into();
        completed.completed_at = Some(Utc::now());
        completed.validate()?;
        let bytes = serde_json::to_vec_pretty(&completed)?;
        crate::durability::atomic_write_owner(
            &checked_path(store.root(), recovery_relative)?,
            &bytes,
        )?;
        return Ok(completed);
    }
    if current_owner != request.expected_owner {
        bail!("runtime service container recovery owner changed before publication");
    }
    if !matches!(current_owner.state, RuntimeServiceState::Ready | RuntimeServiceState::Unknown) {
        bail!("runtime service container recovery owner is not Ready or Unknown");
    }
    let receipt_path = checked_path(store.root(), recovery_relative)?;
    let prepared = read_optional_stable_regular_path(
        &receipt_path,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime service container recovery receipt",
    )?
    .map(|bytes| {
        serde_json::from_slice::<RuntimeServiceContainerRecoveryReceipt>(&bytes)
            .context("parse prepared runtime service container recovery receipt")
    })
    .transpose()?;
    if let Some(receipt) = &prepared {
        receipt.validate()?;
        validate_container_receipt_for_request(
            receipt,
            request,
            request_sha256,
            &request.store_root_sha256,
            &request.ledger_root_sha256,
            &attestation_sha256,
            recovery_build_commit,
            recovery_build_snapshot,
        )?;
        verify_container_recovery_archive(store, candidate, request, receipt)?;
    }
    let created_at = prepared
        .as_ref()
        .map(|receipt| receipt.created_at.clone())
        .unwrap_or_else(Utc::now);
    let failed = canonical_container_recovery_failed_owner(
        &request.expected_owner,
        created_at.clone(),
    )?;
    let failed_bytes = serde_json::to_vec_pretty(&failed)?;
    let owner_sha256_after = crate::hex_sha256(&failed_bytes);
    let (archived_evidence_path, archived_evidence_sha256, archived_files, archived_absent_sources) =
        match prepared.as_ref() {
            Some(receipt) => (
                receipt.archived_evidence_path.clone(),
                receipt.archived_evidence_sha256.clone(),
                receipt.archived_files.clone(),
                receipt.archived_absent_sources.clone(),
            ),
            None => archive_container_runtime_evidence(
                store,
                &request.expected_owner,
                request_sha256,
                &request.config_sha256,
                configuration_bytes,
                &request.application,
                &attestation_sha256,
                &request.ledger_snapshot_sha256,
                &request.prior_ready_owner_proof_sha256,
                preview_only,
            )?,
        };
    let historical_build_commit = request
        .expected_owner
        .build_commit
        .clone()
        .context("runtime service container recovery owner has no build commit")?;
    let historical_build_snapshot = request
        .expected_owner
        .build_snapshot
        .clone()
        .context("runtime service container recovery owner has no build snapshot")?;
    let was_prepared = prepared.is_some();
    let mut receipt = prepared.unwrap_or(RuntimeServiceContainerRecoveryReceipt {
        schema_version: RUNTIME_SERVICE_CONTAINER_RECOVERY_SCHEMA.into(),
        request_id: request.request_id.clone(),
        request_sha256: request_sha256.into(),
        status: "prepared".into(),
        outcome: (match request.schema_version.as_str() {
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA => "empty_namespace_recovered",
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2 => {
                "retained_cancelled_runs_recovered"
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3 => {
                "retained_terminal_runs_recovered"
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4 => {
                "retained_manual_held_runs_recovered"
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5 => {
                "retained_attempt_history_recovered"
            }
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6 => "retained_pending_inboxes_recovered",
        RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V7 => "retained_absent_inboxes_recovered",
            _ => bail!("unsupported runtime service container recovery request schema"),
        })
        .into(),
        target_id: request.expected_owner.target_id.clone(),
        config_sha256: request.config_sha256.clone(),
        owner_state_before: state_name(request.expected_owner.state).into(),
        owner_sha256_before: request.owner_sha256.clone(),
        owner_state_after: "failed".into(),
        owner_sha256_after: owner_sha256_after.clone(),
        store_root_sha256: request.store_root_sha256.clone(),
        application: request.application.clone(),
        ledger_root_sha256: request.ledger_root_sha256.clone(),
        ledger_snapshot_sha256: request.ledger_snapshot_sha256.clone(),
        attestation_sha256: attestation_sha256.clone(),
        docker_manifest_sha256: request.docker_manifest_sha256.clone(),
        prior_ready_owner_proof_sha256: request.prior_ready_owner_proof_sha256.clone(),
        device_release_mapping_sha256: request.device_release_mapping_sha256.clone(),
        archived_evidence_path,
        archived_evidence_sha256,
        archived_files,
        archived_absent_sources,
        historical_build_commit,
        historical_build_snapshot,
        executor_build_commit: recovery_build_commit.into(),
        executor_build_snapshot: recovery_build_snapshot.into(),
        created_at,
        completed_at: None,
    });
    receipt.validate()?;
    if receipt.owner_sha256_after != owner_sha256_after {
        bail!("prepared runtime service container recovery transition differs from request");
    }
    if !preview_only || was_prepared {
        verify_container_recovery_archive(store, candidate, request, &receipt)?;
    }
    let receipt_bytes = serde_json::to_vec_pretty(&receipt)?;
    if receipt_bytes.len() > MAX_RECOVERY_RECEIPT_BYTES {
        bail!("runtime service container recovery receipt exceeds its byte budget");
    }
    if preview_only {
        let owner_before = read_stable_regular_path(&owner_path, MAX_RECOVERY_REQUEST_BYTES, "preview owner recheck")?;
        if owner_before != owner_bytes { bail!("runtime recovery owner changed during preview"); }
        return Ok(receipt);
    }
    if !was_prepared {
        create_parent(store.root(), recovery_relative)?;
        crate::durability::atomic_write_owner(&receipt_path, &receipt_bytes)?;
    }
    let owner_before_publish = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service container recovery owner before publication",
    )?;
    if crate::hex_sha256(&owner_before_publish) != request.owner_sha256
        || owner_before_publish != owner_bytes
    {
        bail!("runtime service container recovery owner changed before publication");
    }
    persist_descriptor(&owner_path, &failed)?;
    let published = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service container recovery failed owner",
    )?;
    if crate::hex_sha256(&published) != owner_sha256_after || published != failed_bytes {
        bail!("runtime service container recovery owner publication could not be verified");
    }
    receipt.status = "recovered".into();
    receipt.completed_at = Some(Utc::now());
    receipt.validate()?;
    let completed_bytes = serde_json::to_vec_pretty(&receipt)?;
    crate::durability::atomic_write_owner(&receipt_path, &completed_bytes)?;
    Ok(receipt)
}

fn recover_unknown_empty_locked(
    store: &SessionStore,
    candidate: &RuntimeServiceConfig,
    configuration_bytes: &[u8],
    request: &RuntimeServiceRecoveryRequest,
    request_sha256: &str,
    config_sha256: &str,
    recovery_build_commit: &str,
    recovery_build_snapshot: &str,
    recovery_relative: &str,
    owner_lock: &File,
) -> Result<RuntimeServiceRecoveryReceipt> {
    owner_lock
        .metadata()
        .context("runtime service owner lock disappeared during recovery")?;
    require_empty_runtime_store(store, candidate)?;

    let owner_path = checked_path(store.root(), RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)?;
    let launch_path = checked_path(store.root(), "runtime-services/LAUNCH.json")?;
    let owner_bytes = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service owner descriptor",
    )?;
    let owner_sha256 = crate::hex_sha256(&owner_bytes);
    let current_owner: RuntimeServiceOwnerDescriptor = serde_json::from_slice(&owner_bytes)
        .context("parse runtime service owner descriptor during recovery")?;
    validate_descriptor(&current_owner)?;
    let launch_bytes = read_stable_regular_path(
        &launch_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service launch record",
    )?;
    if crate::hex_sha256(&launch_bytes) != request.launch_sha256 {
        bail!("runtime service launch record differs from the pinned launch SHA-256");
    }
    let launch: RuntimeServiceLaunchRecord =
        serde_json::from_slice(&launch_bytes).context("parse runtime service launch record")?;
    validate_canonical_uuid(&launch.launch_id, "runtime service launch id")?;
    if launch.schema_version != "runtime_service_launch.v1"
        || !matches!(launch.state.as_str(), "spawned" | "ready")
        || launch.pid != Some(request.expected_owner.pid)
    {
        bail!("runtime service launch record is new or uncertain; recovery refused");
    }

    let expected = &request.expected_owner;
    validate_canonical_uuid(&expected.owner_token, "runtime service owner token")?;
    validate_canonical_uuid(
        &expected.process_start_token,
        "runtime service process-start token",
    )?;
    if expected.build_commit.is_none()
        || expected.build_snapshot.is_none()
        || expected.compute_pool_id.is_none()
        || expected.preparation_pool_id.is_none()
        || expected.compute_pool_generation.is_none()
        || expected.preparation_pool_generation.is_none()
    {
        bail!("unknown runtime owner lacks historical build or scheduler identity");
    }
    if current_owner != *expected && current_owner.state != RuntimeServiceState::Failed {
        bail!("runtime service owner differs from the pinned unknown owner");
    }
    if owner_sha256 != request.owner_sha256 && current_owner.state != RuntimeServiceState::Failed {
        bail!("runtime service owner descriptor differs from the pinned owner SHA-256");
    }
    let compute_child = expected_child(expected, RUNTIME_SERVICE_COMPUTE_ROLE)?;
    let preparation_child = expected_child(expected, RUNTIME_SERVICE_PREPARATION_ROLE)?;
    if expected.children.len() != 2 {
        bail!("runtime recovery requires exactly compute and preparation children");
    }
    let compute_pool_id = expected
        .compute_pool_id
        .as_deref()
        .context("missing historical compute pool id")?;
    let preparation_pool_id = expected
        .preparation_pool_id
        .as_deref()
        .context("missing historical preparation pool id")?;
    let compute_generation = expected
        .compute_pool_generation
        .context("missing historical compute pool generation")?;
    let preparation_generation = expected
        .preparation_pool_generation
        .context("missing historical preparation pool generation")?;
    if compute_pool_id != candidate.compute_pool_id
        || preparation_pool_id != candidate.preparation_pool_id
    {
        bail!("runtime owner scheduler pools differ from the application configuration");
    }
    let compute_pool = store
        .read_scheduler_resource_pool(compute_pool_id)?
        .context("runtime recovery compute resource pool disappeared")?;
    let preparation_pool = store
        .read_preparation_resource_pool(preparation_pool_id)?
        .context("runtime recovery preparation resource pool disappeared")?;
    if compute_pool.generation != compute_generation
        || preparation_pool.generation != preparation_generation
    {
        bail!("runtime owner scheduler generations differ from the durable pools");
    }

    let compute_log_relative = format!(
        "runtime-services/{}/compute.stdout.jsonl",
        expected.owner_token
    );
    let preparation_log_relative = format!(
        "runtime-services/{}/preparation.stdout.jsonl",
        expected.owner_token
    );
    let compute_log = read_stable_regular_path(
        &checked_path(store.root(), &compute_log_relative)?,
        MAX_RECOVERY_LOG_BYTES,
        "compute scheduler drained log",
    )?;
    let preparation_log = read_stable_regular_path(
        &checked_path(store.root(), &preparation_log_relative)?,
        MAX_RECOVERY_LOG_BYTES,
        "preparation scheduler drained log",
    )?;
    require_scheduler_drained_event(
        &compute_log,
        RUNTIME_SERVICE_COMPUTE_ROLE,
        compute_child,
        expected,
        compute_pool_id,
        compute_generation,
    )?;
    require_scheduler_drained_event(
        &preparation_log,
        RUNTIME_SERVICE_PREPARATION_ROLE,
        preparation_child,
        expected,
        preparation_pool_id,
        preparation_generation,
    )?;

    let recovery_bytes = read_optional_stable_regular_path(
        &checked_path(store.root(), recovery_relative)?,
        MAX_RECOVERY_RECEIPT_BYTES,
        "runtime service recovery receipt",
    )?;
    let prepared = recovery_bytes
        .as_deref()
        .map(serde_json::from_slice::<RuntimeServiceRecoveryReceipt>)
        .transpose()
        .context("parse prepared runtime service recovery receipt")?;
    // This observation is performed under all recovery guards and the store
    // writer, before any new archive or prepared intent mutation.
    let application_binding =
        validate_recovery_application_configuration(store, candidate, config_sha256)?;
    if let Some(receipt) = &prepared {
        receipt.validate()?;
        validate_receipt_for_request(receipt, request, request_sha256, config_sha256)?;
        verify_archived_evidence(store, receipt)?;
        if receipt.owner_sha256_before != request.owner_sha256 {
            bail!("prepared runtime recovery receipt has a different owner pin");
        }
    }
    if current_owner.state == RuntimeServiceState::Failed && prepared.is_none() {
        bail!("failed runtime owner has no prepared recovery receipt");
    }

    let (
        archived_evidence_path,
        archived_evidence_sha256,
        archived_files,
        archived_absent_sources,
    ) = match prepared.as_ref() {
        Some(receipt) => (
            receipt.archived_evidence_path.clone(),
            receipt.archived_evidence_sha256.clone(),
            receipt.archived_files.clone(),
            receipt.archived_absent_sources.clone(),
        ),
        None => archive_runtime_evidence(
            store,
            expected,
            request_sha256,
            config_sha256,
            configuration_bytes,
            &application_binding,
        )?,
    };
    let historical_build_commit = expected
        .build_commit
        .clone()
        .context("missing historical runtime service build commit")?;
    let historical_build_snapshot = expected
        .build_snapshot
        .clone()
        .context("missing historical runtime service build snapshot")?;
    let recovery_created_at = prepared
        .as_ref()
        .map(|receipt| receipt.created_at.clone())
        .unwrap_or_else(Utc::now);
    let mut failed = expected.clone();
    failed.state = RuntimeServiceState::Failed;
    failed.heartbeat_at = recovery_created_at;
    failed.control_address = None;
    validate_descriptor(&failed)?;
    let failed_bytes = serde_json::to_vec_pretty(&failed)?;
    let after_owner_sha256 = crate::hex_sha256(&failed_bytes);
    let was_prepared = prepared.is_some();
    let mut receipt = prepared.unwrap_or(RuntimeServiceRecoveryReceipt {
        schema_version: RUNTIME_SERVICE_RECOVERY_SCHEMA.into(),
        request_id: request.request_id.clone(),
        request_sha256: request_sha256.into(),
        status: "prepared".into(),
        outcome: "failed".into(),
        target_id: expected.target_id.clone(),
        config_sha256: config_sha256.into(),
        owner_sha256_before: request.owner_sha256.clone(),
        owner_state_after: "failed".into(),
        owner_sha256_after: after_owner_sha256.clone(),
        archived_evidence_path,
        archived_evidence_sha256,
        archived_files,
        archived_absent_sources,
        historical_build_commit,
        historical_build_snapshot,
        executor_build_commit: recovery_build_commit.into(),
        executor_build_snapshot: recovery_build_snapshot.into(),
        created_at: recovery_created_at,
        completed_at: None,
    });
    receipt.validate()?;
    if receipt.owner_sha256_after != after_owner_sha256 {
        bail!("prepared runtime recovery result differs from the pinned transition");
    }
    if receipt.executor_build_commit != recovery_build_commit
        || receipt.executor_build_snapshot != recovery_build_snapshot
    {
        bail!("prepared runtime recovery executor identity differs from this binary");
    }
    verify_archived_evidence(store, &receipt)?;
    let receipt_path = checked_path(store.root(), recovery_relative)?;
    let receipt_bytes = serde_json::to_vec_pretty(&receipt)?;
    if receipt_bytes.len() > MAX_RECOVERY_RECEIPT_BYTES {
        bail!("runtime recovery receipt exceeds its byte budget");
    }
    if !was_prepared {
        create_parent(store.root(), recovery_relative)?;
        crate::durability::atomic_write_owner(&receipt_path, &receipt_bytes)?;
    }

    if current_owner.state == RuntimeServiceState::Failed {
        if !was_prepared || owner_sha256 != receipt.owner_sha256_after {
            bail!("failed runtime owner exists without a matching prepared recovery receipt");
        }
        if receipt.status == "recovered" {
            return Ok(receipt);
        }
        receipt.status = "recovered".into();
        receipt.completed_at = Some(Utc::now());
        receipt.validate()?;
        let completed_bytes = serde_json::to_vec_pretty(&receipt)?;
        crate::durability::atomic_write_owner(&receipt_path, &completed_bytes)?;
        return Ok(receipt);
    }

    let owner_before_publish = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service owner descriptor before recovery publication",
    )?;
    if crate::hex_sha256(&owner_before_publish) != request.owner_sha256
        || owner_before_publish != owner_bytes
    {
        bail!("runtime service owner changed before recovery publication");
    }
    let launch_before_publish = read_stable_regular_path(
        &launch_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service launch record before recovery publication",
    )?;
    if crate::hex_sha256(&launch_before_publish) != request.launch_sha256
        || launch_before_publish != launch_bytes
    {
        bail!("runtime service launch record changed before recovery publication");
    }
    if current_owner.state != RuntimeServiceState::Unknown {
        bail!("runtime recovery owner is no longer unknown before publication");
    }
    persist_descriptor(&owner_path, &failed)?;
    let published = read_stable_regular_path(
        &owner_path,
        MAX_RECOVERY_REQUEST_BYTES,
        "runtime service failed owner descriptor",
    )?;
    if crate::hex_sha256(&published) != after_owner_sha256 || published != failed_bytes {
        bail!("runtime service failed owner publication could not be verified");
    }
    receipt.status = "recovered".into();
    receipt.completed_at = Some(Utc::now());
    receipt.validate()?;
    let completed_bytes = serde_json::to_vec_pretty(&receipt)?;
    if completed_bytes.len() > MAX_RECOVERY_RECEIPT_BYTES {
        bail!("completed runtime recovery receipt exceeds its byte budget");
    }
    crate::durability::atomic_write_owner(&receipt_path, &completed_bytes)?;
    Ok(receipt)
}

#[cfg(test)]
mod recovery_contract_tests {
    use super::*;

    fn request() -> RuntimeServiceRecoveryRequest {
        RuntimeServiceRecoveryRequest {
            schema_version: RUNTIME_SERVICE_RECOVERY_REQUEST_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000001".into(),
            config_sha256: "a".repeat(64),
            owner_sha256: "b".repeat(64),
            launch_sha256: "c".repeat(64),
            expected_owner: RuntimeServiceOwnerDescriptor {
                schema_version: RUNTIME_SERVICE_OWNER_SCHEMA.into(),
                owner_token: "00000000-0000-4000-8000-000000000002".into(),
                process_start_token: "00000000-0000-4000-8000-000000000003".into(),
                pid: 1,
                host: "host".into(),
                target_id: "target".into(),
                protocol: RUNTIME_SERVICE_OWNER_PROTOCOL.into(),
                state: RuntimeServiceState::Unknown,
                acquired_at: Utc::now(),
                heartbeat_at: Utc::now(),
                compute_pool_generation: None,
                preparation_pool_generation: None,
                control_address: None,
                build_commit: None,
                build_snapshot: None,
                compute_pool_id: None,
                preparation_pool_id: None,
                children: Vec::new(),
            },
        }
    }

    #[test]
    fn recovery_request_requires_canonical_lowercase_pins() {
        let mut request_with_bad_pin = request();
        assert!(request_with_bad_pin.validate().is_ok());
        request_with_bad_pin.config_sha256 = "A".repeat(64);
        assert!(request_with_bad_pin.validate().is_err());
        let mut uppercase_request = request();
        uppercase_request.request_id = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_uppercase();
        assert!(uppercase_request.validate().is_err());
    }

    #[test]
    fn recovery_rejects_nonempty_batch_namespace() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let batch_directory = store.root().join("batches").join("batch-001");
        std::fs::create_dir_all(&batch_directory).unwrap();
        std::fs::write(batch_directory.join("batch_intent.json"), b"{}\n").unwrap();

        assert!(require_empty_batch_namespace(&store).is_err());
    }

    #[test]
    fn recovery_log_allowlist_covers_all_runtime_service_producers() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let owner = request().expected_owner;
        let log_root = store
            .root()
            .join("runtime-services")
            .join(&owner.owner_token);
        std::fs::create_dir_all(&log_root).unwrap();
        for name in [
            "compute.stdout.jsonl",
            "compute.stderr.log",
            "preparation.stdout.jsonl",
            "preparation.stderr.log",
            "compute-publisher.stdout.jsonl",
            "compute-publisher.stderr.log",
            "preparation-publisher.stdout.jsonl",
            "preparation-publisher.stderr.log",
        ] {
            std::fs::write(log_root.join(name), b"evidence\n").unwrap();
        }
        let observed = observe_recovery_log_sources(&store, &owner).unwrap();
        assert_eq!(observed, recovery_log_sources(&owner));
        std::fs::write(log_root.join("publisher-other.log"), b"unexpected\n").unwrap();
        assert!(observe_recovery_log_sources(&store, &owner).is_err());
    }

    #[test]
    fn recovery_checkpoint_absence_requires_terminal_zero_summary() {
        let drained_without_checkpoint = br#"{"status":"drained","shutdown_requested":true,"pool_id":"compute","pool_checkpoint_sequence":0,"scheduled_count":0,"executed":[]}"#;
        assert_eq!(
            scheduler_checkpoint_sequence(drained_without_checkpoint, "compute", "compute")
                .unwrap(),
            0
        );
        let drained_after_work = br#"{"status":"drained","shutdown_requested":true,"pool_id":"compute","pool_checkpoint_sequence":1,"scheduled_count":1,"executed":[{}]}"#;
        assert_eq!(
            scheduler_checkpoint_sequence(drained_after_work, "compute", "compute").unwrap(),
            1
        );
        let idle = br#"{"status":"idle","shutdown_requested":false,"pool_id":"compute","pool_checkpoint_sequence":0,"scheduled_count":0,"executed":[]}"#;
        assert!(scheduler_checkpoint_sequence(idle, "compute", "compute").is_err());
    }

    #[test]
    fn recovery_archive_allows_only_the_pinned_owner_transition() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let request_sha256 = "d".repeat(64);
        let mut owner = request().expected_owner;
        owner.build_commit = Some("a".repeat(40));
        owner.build_snapshot = Some("b".repeat(64));
        owner.compute_pool_generation = Some(1);
        owner.preparation_pool_generation = Some(1);
        owner.compute_pool_id = Some("compute".into());
        owner.preparation_pool_id = Some("preparation".into());
        owner.children = vec![
            RuntimeServiceChild {
                role: "compute".into(),
                pid: 11,
                status: "exited_success".into(),
            },
            RuntimeServiceChild {
                role: "preparation".into(),
                pid: 12,
                status: "exited_success".into(),
            },
        ];
        validate_descriptor(&owner).unwrap();
        let owner_before = serde_json::to_vec_pretty(&owner).unwrap();
        let mut failed = owner.clone();
        failed.state = RuntimeServiceState::Failed;
        failed.heartbeat_at = Utc::now();
        let owner_after = serde_json::to_vec_pretty(&failed).unwrap();
        validate_descriptor(&failed).unwrap();
        let owner_relative = RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH;
        let owner_path = store.root().join(owner_relative);
        std::fs::create_dir_all(owner_path.parent().unwrap()).unwrap();
        std::fs::write(&owner_path, &owner_before).unwrap();

        let archive_root = store
            .root()
            .join("runtime-services")
            .join("recovery")
            .join(&request_sha256)
            .join("archive");
        std::fs::create_dir_all(&archive_root).unwrap();
        let mut archived_files = BTreeMap::new();
        archived_files.insert(owner_relative.to_owned(), crate::hex_sha256(&owner_before));
        std::fs::write(archive_root.join("OWNER.json"), &owner_before).unwrap();
        let mut evidence_sources = recovery_mandatory_sources(&owner).unwrap();
        let optional_sources = recovery_log_sources(&owner)
            .difference(&evidence_sources)
            .cloned()
            .collect::<Vec<_>>();
        evidence_sources.extend(optional_sources);
        for source in evidence_sources {
            if source == owner_relative || source == RECOVERY_ARCHIVED_CONFIGURATION_KEY {
                continue;
            }
            let source_path = store.root().join(&source);
            std::fs::create_dir_all(source_path.parent().unwrap()).unwrap();
            let bytes = if source == "runtime-services/00000000-0000-4000-8000-000000000002/compute.stdout.jsonl" {
                br#"{"status":"drained","shutdown_requested":true,"pool_id":"compute","pool_checkpoint_sequence":0,"scheduled_count":0,"executed":[]}"#.to_vec()
            } else if source == "runtime-services/00000000-0000-4000-8000-000000000002/preparation.stdout.jsonl" {
                br#"{"status":"drained","shutdown_requested":true,"pool_id":"preparation","pool_checkpoint_sequence":0,"scheduled_count":0,"executed":[]}"#.to_vec()
            } else {
                source.as_bytes().to_vec()
            };
            std::fs::write(&source_path, &bytes).unwrap();
            let archive_name = Path::new(&source).file_name().unwrap();
            std::fs::write(archive_root.join(archive_name), &bytes).unwrap();
            let source_digest = crate::hex_sha256(&bytes);
            archived_files.insert(source, source_digest);
        }
        let configuration_bytes = br#"{"schema_version":"runtime_service_config.v2"}"#;
        std::fs::write(
            archive_root.join(RECOVERY_ARCHIVED_CONFIGURATION_KEY),
            configuration_bytes,
        )
        .unwrap();
        archived_files.insert(
            RECOVERY_ARCHIVED_CONFIGURATION_KEY.into(),
            crate::hex_sha256(configuration_bytes),
        );
        let manifest_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": "runtime_service_recovery_archive.v1",
            "request_sha256": request_sha256.clone(),
            "config_sha256": crate::hex_sha256(configuration_bytes),
            "application_binding": {
                "mode": "external_only",
                "raw_sha256": crate::hex_sha256(configuration_bytes),
            },
            "files": archived_files.clone(),
        }))
        .unwrap();
        let manifest_path = archive_root.join("manifest.json");
        std::fs::write(&manifest_path, &manifest_bytes).unwrap();
        let receipt = RuntimeServiceRecoveryReceipt {
            schema_version: RUNTIME_SERVICE_RECOVERY_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000010".into(),
            request_sha256: "d".repeat(64),
            status: "recovered".into(),
            outcome: "failed".into(),
            target_id: "target".into(),
            config_sha256: crate::hex_sha256(configuration_bytes),
            owner_sha256_before: crate::hex_sha256(&owner_before),
            owner_state_after: "failed".into(),
            owner_sha256_after: crate::hex_sha256(&owner_after),
            archived_evidence_path: manifest_path.to_str().unwrap().into(),
            archived_evidence_sha256: crate::hex_sha256(&manifest_bytes),
            archived_files: archived_files.clone(),
            archived_absent_sources: BTreeMap::new(),
            historical_build_commit: "a".repeat(40),
            historical_build_snapshot: "b".repeat(64),
            executor_build_commit: "c".repeat(40),
            executor_build_snapshot: "f".repeat(64),
            created_at: Utc::now(),
            completed_at: Some(Utc::now()),
        };
        receipt.validate().unwrap();
        verify_archived_evidence(&store, &receipt).unwrap();

        let application_path =
            create_parent(store.root(), "runtime-services/APPLICATION.json").unwrap();
        std::fs::write(&application_path, b"foreign application").unwrap();
        assert!(verify_archived_evidence(&store, &receipt).is_err());
        std::fs::remove_file(&application_path).unwrap();

        let legacy_manifest_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": "runtime_service_recovery_archive.v1",
            "request_sha256": request_sha256.clone(),
            "config_sha256": crate::hex_sha256(configuration_bytes),
            "files": archived_files.clone(),
        }))
        .unwrap();
        std::fs::write(&manifest_path, &legacy_manifest_bytes).unwrap();
        let mut legacy_receipt = receipt.clone();
        legacy_receipt.archived_evidence_sha256 = crate::hex_sha256(&legacy_manifest_bytes);
        assert!(verify_archived_evidence(&store, &legacy_receipt).is_err());
        std::fs::write(&manifest_path, &manifest_bytes).unwrap();

        std::fs::write(&owner_path, &owner_after).unwrap();
        verify_archived_evidence(&store, &receipt).unwrap();

        let mut missing = receipt.clone();
        missing
            .archived_files
            .remove(RECOVERY_ARCHIVED_CONFIGURATION_KEY);
        assert!(missing.validate().is_err());
        let mut extra = receipt.clone();
        extra.archived_files.insert("extra.json".into(), "1".repeat(64));
        assert!(extra.validate().is_err());

        std::fs::write(&owner_path, b"unrelated-owner").unwrap();
        assert!(verify_archived_evidence(&store, &receipt).is_err());
    }
}

#[cfg(test)]
mod application_configuration_tests {
    use super::*;
    use crate::host_resource_ledger::{HostResourceLedger, HostResourceLedgerPolicy};
    use crate::runtime_service_host::{
        RuntimeServiceHostExecution, RuntimeServiceHostPlacement,
        RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1,
    };
    use crate::{FmsResourceBudget, FmsResourceKind};
    use std::collections::BTreeSet;

    const GPU_A: &str = "GPU-00000000-0000-4000-8000-000000000001";

    fn config(store: &SessionStore) -> RuntimeServiceConfig {
        let budget = FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            gpu_memory_bytes: 0,
            storage_bytes: 1024,
        };
        RuntimeServiceConfig {
            schema_version: "runtime_service_config.v1".into(),
            store_root: store.root().to_path_buf(),
            target_id: "desktop".into(),
            compute_pool_id: "compute".into(),
            preparation_pool_id: "preparation".into(),
            compute_resources: vec![FmsSchedulerResourceOffer {
                resource_id: "compute.cpu".into(),
                kind: FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![FmsPreparationResourceOffer {
                resource_id: "preparation.cpu".into(),
                budget,
            }],
            worker_timeout_seconds: 10,
            preparation_timeout_seconds: 10,
            heartbeat_interval_milliseconds: 100,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 10,
            host_execution: None,
        }
    }

    fn host_execution(config: &RuntimeServiceConfig) -> RuntimeServiceHostExecution {
        RuntimeServiceHostExecution {
            schema_version: RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1.into(),
            ledger_root: config.store_root.join("shared-host-ledger"),
            policy: HostResourceLedgerPolicy {
                schema_version: crate::host_resource_ledger::HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1
                    .into(),
                host_id: "host:test-local".into(),
                topology_sha256: "a".repeat(64),
                revision: 4,
                owner_epoch: 9,
                total_budget: FmsResourceBudget {
                    cpu_millis: 4000,
                    memory_bytes: 8192,
                    gpu_memory_bytes: 0,
                    storage_bytes: 8192,
                },
                gpu_vram_bytes_by_uuid: [(GPU_A.into(), 4096)].into_iter().collect(),
                allowed_cpu_ids: [0, 1, 2, 3].into_iter().collect(),
            },
            runtime_generation_sha256: None,
            compute_max_concurrency: 2,
            preparation_max_concurrency: 1,
            compute_placements: config
                .compute_resources
                .iter()
                .map(|offer| {
                    (
                        offer.resource_id.clone(),
                        RuntimeServiceHostPlacement {
                            cpu_ids: [0].into_iter().collect(),
                            gpu_uuid: None,
                        },
                    )
                })
                .collect(),
            preparation_cpu_ids: config
                .preparation_resources
                .iter()
                .map(|offer| (offer.resource_id.clone(), [1].into_iter().collect()))
                .collect(),
        }
    }

    fn v2_config(store: &SessionStore) -> RuntimeServiceConfig {
        let mut config = config(store);
        config.schema_version = RUNTIME_SERVICE_CONFIG_SCHEMA_V2.into();
        config.host_execution = Some(host_execution(&config));
        config
    }

    fn application_state_root(store: &SessionStore) -> PathBuf {
        let root = store.root().join("test-application-state");
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn initialize_host_application(
        store: &SessionStore,
        candidate: &RuntimeServiceConfig,
    ) -> Result<RuntimeServiceConfig> {
        RuntimeServiceConfig::initialize_host_application(
            store,
            candidate,
            &application_state_root(store),
        )
    }

    fn gpu_v2_config(store: &SessionStore) -> RuntimeServiceConfig {
        let mut config = config(store);
        config.compute_resources[0].kind = FmsResourceKind::Gpu;
        config.compute_resources[0].budget.gpu_memory_bytes = 2048;
        config.schema_version = RUNTIME_SERVICE_CONFIG_SCHEMA_V2.into();
        let mut host_execution = host_execution(&config);
        host_execution
            .compute_placements
            .get_mut("compute.cpu")
            .unwrap()
            .gpu_uuid = Some(GPU_A.into());
        config.host_execution = Some(host_execution);
        config
    }

    #[test]
    fn v1_serialization_remains_byte_identical_and_keeps_one_worker_caps() {
        #[derive(serde::Serialize)]
        struct LegacyRuntimeServiceConfig<'a> {
            schema_version: &'a str,
            store_root: &'a PathBuf,
            target_id: &'a str,
            compute_pool_id: &'a str,
            preparation_pool_id: &'a str,
            compute_resources: &'a Vec<FmsSchedulerResourceOffer>,
            preparation_resources: &'a Vec<FmsPreparationResourceOffer>,
            worker_timeout_seconds: u64,
            preparation_timeout_seconds: u64,
            heartbeat_interval_milliseconds: u64,
            startup_timeout_seconds: u64,
            drain_timeout_seconds: u64,
        }

        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let config = config(&store);
        let legacy = LegacyRuntimeServiceConfig {
            schema_version: &config.schema_version,
            store_root: &config.store_root,
            target_id: &config.target_id,
            compute_pool_id: &config.compute_pool_id,
            preparation_pool_id: &config.preparation_pool_id,
            compute_resources: &config.compute_resources,
            preparation_resources: &config.preparation_resources,
            worker_timeout_seconds: config.worker_timeout_seconds,
            preparation_timeout_seconds: config.preparation_timeout_seconds,
            heartbeat_interval_milliseconds: config.heartbeat_interval_milliseconds,
            startup_timeout_seconds: config.startup_timeout_seconds,
            drain_timeout_seconds: config.drain_timeout_seconds,
        };
        assert_eq!(
            serde_json::to_vec(&config).unwrap(),
            serde_json::to_vec(&legacy).unwrap()
        );
        assert!(config.validate().is_ok());
        assert_eq!(config.scheduler_concurrency("compute").unwrap(), 1);
        assert_eq!(config.scheduler_concurrency("preparation").unwrap(), 1);
        assert!(config.scheduler_concurrency("unknown").is_err());
    }

    #[test]
    fn v1_gpu_offers_require_valid_nvidia_uuid_resource_id_at_startup() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();

        let mut missing_uuid = config(&store);
        missing_uuid.compute_resources[0].kind = FmsResourceKind::Gpu;
        missing_uuid.compute_resources[0].resource_id = "docker-all.compute.gpu".into();
        missing_uuid.compute_resources[0].budget.gpu_memory_bytes = 2048;
        let err = missing_uuid
            .validate()
            .expect_err("v1 GPU offer without .gpu.<uuid> must fail validation at startup");
        assert!(
            err.to_string().contains(".gpu.<nvidia-uuid>"),
            "unexpected error: {err:#}"
        );

        let mut valid_uuid = missing_uuid;
        valid_uuid.compute_resources[0].resource_id =
            format!("docker-all.compute.gpu.{GPU_A}");
        valid_uuid
            .validate()
            .expect("v1 GPU offer with valid .gpu.<uuid> must pass startup validation");
    }

    #[test]
    fn v1_rejects_host_binding_and_unknown_config_schemas() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let mut legacy = config(&store);
        legacy.host_execution = Some(host_execution(&legacy));
        assert!(legacy.validate().is_err());

        legacy.schema_version = "runtime_service_config.v3".into();
        legacy.host_execution = None;
        assert!(legacy.validate().is_err());
    }

    #[test]
    fn v2_requires_explicit_host_binding_and_uses_pinned_concurrency_caps() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let mut missing = config(&store);
        missing.schema_version = RUNTIME_SERVICE_CONFIG_SCHEMA_V2.into();
        assert!(missing.validate().is_err());

        let config = v2_config(&store);
        assert!(config.validate().is_ok());
        assert_eq!(config.scheduler_concurrency("compute").unwrap(), 2);
        assert_eq!(config.scheduler_concurrency("preparation").unwrap(), 1);
        assert!(config.scheduler_concurrency("meshing").is_err());
    }

    #[test]
    fn v2_requires_exact_bounded_placements_and_valid_policy_fences() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let valid = v2_config(&store);
        assert!(valid.validate().is_ok());
        let encoded = serde_json::to_vec(&valid).unwrap();
        let decoded: RuntimeServiceConfig = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(decoded, valid);
        let mut changed_policy_revision = valid.clone();
        changed_policy_revision
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .revision += 1;
        assert_ne!(
            encoded,
            serde_json::to_vec(&changed_policy_revision).unwrap()
        );

        let mut missing_placement = valid.clone();
        missing_placement
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .clear();
        assert!(missing_placement.validate().is_err());

        let mut extra_placement = valid.clone();
        extra_placement
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .insert(
                "not-an-offer".into(),
                RuntimeServiceHostPlacement {
                    cpu_ids: BTreeSet::new(),
                    gpu_uuid: None,
                },
            );
        assert!(extra_placement.validate().is_err());

        let mut missing_preparation = valid.clone();
        missing_preparation
            .host_execution
            .as_mut()
            .unwrap()
            .preparation_cpu_ids
            .clear();
        assert!(missing_preparation.validate().is_err());

        let mut invalid_revision = valid.clone();
        invalid_revision
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .revision = 0;
        assert!(invalid_revision.validate().is_err());

        let mut invalid_owner_epoch = valid.clone();
        invalid_owner_epoch
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .owner_epoch = 0;
        assert!(invalid_owner_epoch.validate().is_err());

        let mut unknown_host_schema = valid.clone();
        unknown_host_schema
            .host_execution
            .as_mut()
            .unwrap()
            .schema_version = "runtime_service_host_execution.v2".into();
        assert!(unknown_host_schema.validate().is_err());

        let mut unknown_host_field = serde_json::to_value(&valid).unwrap();
        unknown_host_field["host_execution"]["unrecognized"] = true.into();
        assert!(serde_json::from_value::<RuntimeServiceConfig>(unknown_host_field).is_err());

        let mut over_limit = valid.clone();
        over_limit
            .host_execution
            .as_mut()
            .unwrap()
            .compute_max_concurrency = 33;
        assert!(over_limit.validate().is_err());
        let mut zero_concurrency = valid.clone();
        zero_concurrency
            .host_execution
            .as_mut()
            .unwrap()
            .preparation_max_concurrency = 0;
        assert!(zero_concurrency.validate().is_err());

        let mut oversized_map = valid.clone();
        let placements = &mut oversized_map
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements;
        placements.clear();
        for index in 0..=4096 {
            placements.insert(
                format!("extra-{index}"),
                RuntimeServiceHostPlacement {
                    cpu_ids: BTreeSet::new(),
                    gpu_uuid: None,
                },
            );
        }
        assert!(oversized_map.validate().is_err());

        let mut parent_traversal = valid;
        parent_traversal
            .host_execution
            .as_mut()
            .unwrap()
            .ledger_root = PathBuf::from("/tmp/../outside");
        assert!(parent_traversal.validate().is_err());
    }

    #[test]
    fn v2_cpu_gpu_and_preparation_placements_enforce_resource_kind_and_capacity() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let mut cpu_gpu_claim = v2_config(&store);
        cpu_gpu_claim
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .get_mut("compute.cpu")
            .unwrap()
            .gpu_uuid = Some(GPU_A.into());
        assert!(cpu_gpu_claim.validate().is_err());

        let mut pinned_overclaim = v2_config(&store);
        pinned_overclaim.compute_resources[0].budget.cpu_millis = 1001;
        assert!(pinned_overclaim.validate().is_err());
        let mut unknown_cpu = v2_config(&store);
        unknown_cpu
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .get_mut("compute.cpu")
            .unwrap()
            .cpu_ids = [9].into_iter().collect();
        assert!(unknown_cpu.validate().is_err());

        let mut gpu_without_uuid = gpu_v2_config(&store);
        gpu_without_uuid
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .get_mut("compute.cpu")
            .unwrap()
            .gpu_uuid = None;
        assert!(gpu_without_uuid.validate().is_err());

        let mut unknown_gpu_uuid = gpu_v2_config(&store);
        unknown_gpu_uuid
            .host_execution
            .as_mut()
            .unwrap()
            .compute_placements
            .get_mut("compute.cpu")
            .unwrap()
            .gpu_uuid = Some("GPU-00000000-0000-4000-8000-000000000002".into());
        assert!(unknown_gpu_uuid.validate().is_err());

        let mut gpu_overclaim = gpu_v2_config(&store);
        gpu_overclaim.compute_resources[0].budget.gpu_memory_bytes = 4097;
        assert!(gpu_overclaim.validate().is_err());

        let mut pinned_preparation_overclaim = v2_config(&store);
        pinned_preparation_overclaim.preparation_resources[0]
            .budget
            .cpu_millis = 1001;
        assert!(pinned_preparation_overclaim.validate().is_err());

        let mut prep_gpu_claim = v2_config(&store);
        prep_gpu_claim.preparation_resources[0]
            .budget
            .gpu_memory_bytes = 1;
        assert!(prep_gpu_claim.validate().is_err());

        let mut aggregate_overclaim = v2_config(&store);
        aggregate_overclaim
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .total_budget
            .memory_bytes = 1000;
        assert!(aggregate_overclaim.validate().is_err());
    }

    #[test]
    fn concurrent_launch_gate_refuses_configuration_without_calling_factory() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let _launch = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        assert!(
            RuntimeServiceConfig::for_application(&store, "desktop", || {
                panic!("another launch must finish before configuration initialization")
            })
            .is_err()
        );
        assert!(!store
            .root()
            .join("runtime-services/APPLICATION.json")
            .exists());
    }

    #[test]
    fn application_reuses_saved_budgets_without_observing_capacity_again() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let first = RuntimeServiceConfig::for_application(&store, "desktop", || Ok(config(&store)))
            .unwrap();
        let saved_path = store.root().join("runtime-services/APPLICATION.json");
        let saved_bytes = std::fs::read(&saved_path).unwrap();
        let next = RuntimeServiceConfig::for_application(&store, "desktop", || {
            panic!("saved configuration must not resample volatile capacity")
        })
        .unwrap();
        assert_eq!(first, next);
        assert_eq!(std::fs::read(saved_path).unwrap(), saved_bytes);
        assert!(RuntimeServiceConfig::for_application(&store, "other", || {
            panic!("wrong target must not initialize another configuration")
        })
        .is_err());
    }

    #[test]
    fn host_application_initializes_a_missing_ledger_and_repeats_exactly() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let ledger_root = candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .clone();
        assert!(!ledger_root.exists());

        let first = initialize_host_application(&store, &candidate).unwrap();
        let application_path = store.root().join("runtime-services/APPLICATION.json");
        let application_bytes = std::fs::read(&application_path).unwrap();
        let marker_path = ledger_root.join("HOST_RESOURCE_LEDGER.init.json");
        let document_path = ledger_root.join("HOST_RESOURCE_LEDGER.json");
        let marker_bytes = std::fs::read(&marker_path).unwrap();
        let document_bytes = std::fs::read(&document_path).unwrap();
        assert_eq!(first, candidate);
        assert!(HostResourceLedger::open_for_application(
            &application_state_root(&store),
            &ledger_root,
            candidate.host_execution.as_ref().unwrap().policy.clone(),
        )
        .is_ok());

        let repeated = initialize_host_application(&store, &candidate).unwrap();
        assert_eq!(repeated, candidate);
        assert_eq!(std::fs::read(application_path).unwrap(), application_bytes);
        assert_eq!(std::fs::read(marker_path).unwrap(), marker_bytes);
        assert_eq!(std::fs::read(document_path).unwrap(), document_bytes);
    }

    #[test]
    fn changed_host_candidate_is_rejected_before_ledger_creation_or_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        RuntimeServiceConfig::for_application(&store, &candidate.target_id, || {
            Ok(candidate.clone())
        })
        .unwrap();
        let ledger_root = candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .clone();
        let application_path = store.root().join("runtime-services/APPLICATION.json");
        let application_bytes = std::fs::read(&application_path).unwrap();

        let mut changed = candidate.clone();
        changed.host_execution.as_mut().unwrap().policy.revision += 1;
        assert!(initialize_host_application(&store, &changed).is_err());
        assert!(!ledger_root.exists());
        assert_eq!(std::fs::read(&application_path).unwrap(), application_bytes);

        initialize_host_application(&store, &candidate).unwrap();
        let marker_path = ledger_root.join("HOST_RESOURCE_LEDGER.init.json");
        let document_path = ledger_root.join("HOST_RESOURCE_LEDGER.json");
        let marker_bytes = std::fs::read(&marker_path).unwrap();
        let document_bytes = std::fs::read(&document_path).unwrap();
        assert!(initialize_host_application(&store, &changed).is_err());
        assert_eq!(std::fs::read(marker_path).unwrap(), marker_bytes);
        assert_eq!(std::fs::read(document_path).unwrap(), document_bytes);
    }

    #[test]
    fn host_application_rejects_v1_candidates_and_existing_v1_configurations() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let legacy = config(&store);
        assert!(initialize_host_application(&store, &legacy).is_err());
        assert!(!store
            .root()
            .join("runtime-services/APPLICATION.json")
            .exists());

        RuntimeServiceConfig::for_application(&store, &legacy.target_id, || Ok(legacy.clone()))
            .unwrap();
        let application_path = store.root().join("runtime-services/APPLICATION.json");
        let application_bytes = std::fs::read(&application_path).unwrap();
        let candidate = v2_config(&store);
        assert!(initialize_host_application(&store, &candidate).is_err());
        assert_eq!(std::fs::read(application_path).unwrap(), application_bytes);
        assert!(!candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .exists());
    }

    #[test]
    fn partial_host_ledger_stays_pinned_and_is_never_rebuilt() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let ledger_root = candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .clone();
        std::fs::create_dir_all(&ledger_root).unwrap();
        let marker_path = ledger_root.join("HOST_RESOURCE_LEDGER.init.json");
        std::fs::write(&marker_path, b"existing partial marker").unwrap();

        assert!(initialize_host_application(&store, &candidate).is_err());
        let application_path = store.root().join("runtime-services/APPLICATION.json");
        assert_eq!(
            RuntimeServiceConfig::read(&application_path).unwrap(),
            candidate
        );
        assert_eq!(
            std::fs::read(&marker_path).unwrap(),
            b"existing partial marker"
        );
        assert!(!ledger_root.join("HOST_RESOURCE_LEDGER.json").exists());
        assert!(initialize_host_application(&store, &candidate).is_err());
        assert_eq!(
            std::fs::read(&marker_path).unwrap(),
            b"existing partial marker"
        );
        assert!(!ledger_root.join("HOST_RESOURCE_LEDGER.json").exists());
    }

    #[test]
    fn host_application_refuses_existing_owner_and_launch_records() {
        for record in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.json",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let store = SessionStore::open(directory.path()).unwrap();
            let candidate = v2_config(&store);
            let record_path = create_parent(store.root(), record).unwrap();
            std::fs::write(&record_path, b"preserve owner evidence").unwrap();

            assert!(initialize_host_application(&store, &candidate).is_err());
            assert_eq!(
                std::fs::read(record_path).unwrap(),
                b"preserve owner evidence"
            );
            assert!(!store
                .root()
                .join("runtime-services/APPLICATION.json")
                .exists());
            assert!(!candidate
                .host_execution
                .as_ref()
                .unwrap()
                .ledger_root
                .exists());
        }
    }

    #[test]
    fn host_application_refuses_a_development_idle_fence() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let fence = store
            .acquire_development_idle_fence("owner-init", "nonce-init")
            .unwrap();
        assert!(initialize_host_application(&store, &candidate).is_err());
        assert_eq!(store.read_development_idle_fence().unwrap(), Some(fence));
        assert!(!store
            .root()
            .join("runtime-services/APPLICATION.json")
            .exists());
        assert!(!candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .exists());
    }

    #[test]
    fn launch_record_created_after_application_pin_blocks_ledger_initialization() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        RuntimeServiceConfig::for_application(&store, &candidate.target_id, || {
            Ok(candidate.clone())
        })
        .unwrap();
        let launch_id = Uuid::new_v4().to_string();
        {
            let launch = RuntimeServiceLaunchGuard::try_acquire(store.root())
                .unwrap()
                .unwrap();
            launch.publish(&launch_id, "starting", None).unwrap();
        }

        assert!(RuntimeServiceConfig::acquire_host_application_ledger_guard(&store).is_err());
        assert!(!candidate
            .host_execution
            .as_ref()
            .unwrap()
            .ledger_root
            .exists());
    }

    #[test]
    fn corrupt_configuration_is_preserved_and_never_regenerated() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let path = create_parent(store.root(), "runtime-services/APPLICATION.json").unwrap();
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(
            RuntimeServiceConfig::for_application(&store, "desktop", || {
                panic!("corrupt configuration must not authorize reinitialization")
            })
            .is_err()
        );
        assert_eq!(std::fs::read(path).unwrap(), b"corrupt");
    }

    #[test]
    fn orphaned_service_records_do_not_authorize_default_configuration() {
        for name in [
            RUNTIME_SERVICE_OWNER_LOCK_PATH,
            RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH,
            "runtime-services/LAUNCH.json",
        ] {
            let directory = tempfile::tempdir().unwrap();
            let store = SessionStore::open(directory.path()).unwrap();
            std::fs::write(create_parent(store.root(), name).unwrap(), b"unknown").unwrap();
            assert!(
                RuntimeServiceConfig::for_application(&store, "desktop", || {
                    panic!("existing service records require explicit configuration or recovery")
                })
                .is_err()
            );
            assert!(!store
                .root()
                .join("runtime-services/APPLICATION.json")
                .exists());
        }
    }

    #[test]
    fn recovery_rejects_mismatched_or_corrupt_persisted_application() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let application_path =
            create_parent(store.root(), "runtime-services/APPLICATION.json").unwrap();

        let mut mismatch = candidate.clone();
        mismatch
            .host_execution
            .as_mut()
            .unwrap()
            .policy
            .revision += 1;
        std::fs::write(&application_path, serde_json::to_vec(&mismatch).unwrap()).unwrap();
        assert!(validate_recovery_application_configuration(
            &store,
            &candidate,
            &"a".repeat(64),
        )
        .is_err());

        std::fs::write(&application_path, b"not-json").unwrap();
        assert!(validate_recovery_application_configuration(
            &store,
            &candidate,
            &"a".repeat(64),
        )
        .is_err());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn recovery_rejects_persisted_application_symlink() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let target = directory.path().join("foreign-application.json");
        std::fs::write(&target, serde_json::to_vec(&candidate).unwrap()).unwrap();
        let application_path =
            create_parent(store.root(), "runtime-services/APPLICATION.json").unwrap();

        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &application_path).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&target, &application_path).unwrap();

        assert!(validate_recovery_application_configuration(
            &store,
            &candidate,
            &"a".repeat(64),
        )
        .is_err());
    }

    #[test]
    fn recovery_application_binding_distinguishes_external_and_persisted_sources() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let candidate = v2_config(&store);
        let external_sha256 = "a".repeat(64);
        let external = validate_recovery_application_configuration(
            &store,
            &candidate,
            &external_sha256,
        )
        .unwrap();
        assert_eq!(
            external,
            RecoveryApplicationBinding::ExternalOnly {
                raw_sha256: external_sha256.clone()
            }
        );
        assert_eq!(
            application_binding_manifest_value(&external)["mode"],
            "external_only"
        );
        assert_eq!(
            application_binding_manifest_value(&external)["raw_sha256"],
            external_sha256
        );

        let application_path =
            create_parent(store.root(), "runtime-services/APPLICATION.json").unwrap();
        let application_bytes = serde_json::to_vec(&candidate).unwrap();
        std::fs::write(&application_path, &application_bytes).unwrap();
        let persisted =
            validate_recovery_application_configuration(&store, &candidate, &external_sha256)
                .unwrap();
        assert_eq!(
            persisted,
            RecoveryApplicationBinding::Persisted {
                raw_sha256: crate::hex_sha256(&application_bytes)
            }
        );
        assert_eq!(
            application_binding_manifest_value(&persisted)["mode"],
            "persisted"
        );
        assert_eq!(
            application_binding_manifest_value(&persisted)["raw_sha256"],
            crate::hex_sha256(&application_bytes)
        );
    }

    #[test]
    fn wrong_store_candidate_is_rejected_before_publication() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let mut candidate = config(&store);
        candidate.store_root = store.root().join("another-store");
        assert!(
            RuntimeServiceConfig::for_application(&store, "desktop", || Ok(candidate)).is_err()
        );
        assert!(!store
            .root()
            .join("runtime-services/APPLICATION.json")
            .exists());
    }
}

#[cfg(test)]
mod container_recovery_contract_tests {
    use super::*;
    use crate::host_resource_ledger::{
        DockerContainerAfterObservation, DockerContainerBeforeObservation,
        DockerContainerTeardownObservation, DockerDeviceReleaseObservation,
        DockerNamespaceTeardownResult, HostResourceLedger, HostResourceLedgerPolicy,
        DOCKER_NAMESPACE_TEARDOWN_ATTESTATION_SCHEMA,
        HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1,
    };
    use crate::runtime_service_host::{
        RuntimeServiceHostExecution, RuntimeServiceHostPlacement,
        RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1,
    };
    use crate::{
        FmsPreparationResourcePool, FmsResourceBudget, FmsResourceKind,
        FmsSchedulerPoolCheckpoint, FmsSchedulerResourcePool, FmsSchedulerRunSource,
        FMS_PREPARATION_RESOURCE_POOL_SCHEMA, FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA,
        FMS_SCHEDULER_RESOURCE_POOL_SCHEMA,
    };
    use tempfile::TempDir;

    fn ready_owner() -> RuntimeServiceOwnerDescriptor {
        let now = Utc::now();
        RuntimeServiceOwnerDescriptor {
            schema_version: RUNTIME_SERVICE_OWNER_SCHEMA.into(),
            owner_token: "00000000-0000-4000-8000-000000000001".into(),
            process_start_token: "00000000-0000-4000-8000-000000000002".into(),
            pid: 123,
            host: "fullmag-test".into(),
            target_id: "desktop".into(),
            protocol: RUNTIME_SERVICE_OWNER_PROTOCOL.into(),
            state: RuntimeServiceState::Ready,
            acquired_at: now,
            heartbeat_at: now,
            compute_pool_generation: Some(1),
            preparation_pool_generation: Some(1),
            control_address: Some("127.0.0.1:8081".into()),
            build_commit: Some("a".repeat(40)),
            build_snapshot: Some("b".repeat(64)),
            compute_pool_id: Some("compute".into()),
            preparation_pool_id: Some("preparation".into()),
            children: vec![
                RuntimeServiceChild {
                    role: RUNTIME_SERVICE_COMPUTE_ROLE.into(),
                    pid: 124,
                    status: "running".into(),
                },
                RuntimeServiceChild {
                    role: RUNTIME_SERVICE_PREPARATION_ROLE.into(),
                    pid: 125,
                    status: "running".into(),
                },
            ],
        }
    }

    fn request() -> RuntimeServiceContainerRecoveryRequest {
        RuntimeServiceContainerRecoveryRequest {
            schema_version: RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000010".into(),
            config_sha256: "c".repeat(64),
            owner_sha256: "d".repeat(64),
            launch_sha256: "e".repeat(64),
            expected_owner: ready_owner(),
            store_root_sha256: "f".repeat(64),
            application: RuntimeServiceApplicationPin::ExternalOnly {
                raw_sha256: "c".repeat(64),
            },
            ledger_root_sha256: "1".repeat(64),
            ledger_snapshot_sha256: "2".repeat(64),
            docker_engine_id_sha256: "3".repeat(64),
            docker_manifest_sha256: "4".repeat(64),
            prior_ready_owner_proof_sha256: "8".repeat(64),
            device_release_resource_id: "runtime-gpu".into(),
            device_release_mapping_sha256: "7".repeat(64),
            device_release_gpu_uuid: Some("GPU-00000000-0000-4000-8000-000000000003".into()),
            containers: vec![
                RuntimeServiceContainerPin {
                    container_id: "1".repeat(64),
                    image_id: format!("sha256:{}", "2".repeat(64)),
                    config_sha256: "5".repeat(64),
                    service: "backend".into(),
                    compose_project: "fullmag-worktree".into(),
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: "6".repeat(64),
                },
                RuntimeServiceContainerPin {
                    container_id: "3".repeat(64),
                    image_id: format!("sha256:{}", "4".repeat(64)),
                    config_sha256: "7".repeat(64),
                    service: "frontend".into(),
                    compose_project: "fullmag-worktree".into(),
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: "8".repeat(64),
                },
            ],
            retained_cancelled_runs: None,
            retained_terminal_runs: None,
            retained_held_manual_runs: None,
            retained_attempt_histories: None,
            retained_pending_inboxes: None,
            retained_absent_inboxes: None,
        }
    }

    fn executable_config(store: &SessionStore) -> RuntimeServiceConfig {
        let budget = FmsResourceBudget {
            cpu_millis: 1000,
            memory_bytes: 1024,
            gpu_memory_bytes: 0,
            storage_bytes: 1024,
        };
        let mut compute_placements = std::collections::BTreeMap::new();
        compute_placements.insert(
            "compute.cpu".into(),
            RuntimeServiceHostPlacement {
                cpu_ids: [0].into_iter().collect(),
                gpu_uuid: None,
            },
        );
        let mut preparation_cpu_ids = std::collections::BTreeMap::new();
        preparation_cpu_ids.insert("preparation.cpu".into(), [0].into_iter().collect());
        RuntimeServiceConfig {
            schema_version: RUNTIME_SERVICE_CONFIG_SCHEMA_V2.into(),
            store_root: store.root().to_path_buf(),
            target_id: "desktop".into(),
            compute_pool_id: "compute".into(),
            preparation_pool_id: "preparation".into(),
            compute_resources: vec![FmsSchedulerResourceOffer {
                resource_id: "compute.cpu".into(),
                kind: FmsResourceKind::Cpu,
                budget: budget.clone(),
            }],
            preparation_resources: vec![FmsPreparationResourceOffer {
                resource_id: "preparation.cpu".into(),
                budget,
            }],
            worker_timeout_seconds: 10,
            preparation_timeout_seconds: 10,
            heartbeat_interval_milliseconds: 100,
            startup_timeout_seconds: 10,
            drain_timeout_seconds: 10,
            host_execution: Some(RuntimeServiceHostExecution {
                schema_version: RUNTIME_SERVICE_HOST_EXECUTION_SCHEMA_V1.into(),
                ledger_root: store.root().join("host-ledger"),
                policy: HostResourceLedgerPolicy {
                    schema_version: HOST_RESOURCE_LEDGER_POLICY_SCHEMA_V1.into(),
                    host_id: "host:test-container-recovery".into(),
                    topology_sha256: "a".repeat(64),
                    revision: 1,
                    owner_epoch: 1,
                    total_budget: FmsResourceBudget {
                        cpu_millis: 4000,
                        memory_bytes: 8192,
                        gpu_memory_bytes: 0,
                        storage_bytes: 8192,
                    },
                    gpu_vram_bytes_by_uuid: std::collections::BTreeMap::new(),
                    allowed_cpu_ids: [0, 1, 2, 3].into_iter().collect(),
                },
                runtime_generation_sha256: None,
                compute_max_concurrency: 1,
                preparation_max_concurrency: 1,
                compute_placements,
                preparation_cpu_ids,
            }),
        }
    }

    struct ExecutableRecoveryFixture {
        _directory: TempDir,
        store: SessionStore,
        config: RuntimeServiceConfig,
        configuration_bytes: Vec<u8>,
        request: RuntimeServiceContainerRecoveryRequest,
        request_sha256: String,
        attestation: DockerNamespaceTeardownAttestation,
        recovery_build_commit: String,
        recovery_build_snapshot: String,
    }

    fn executable_fixture() -> ExecutableRecoveryFixture {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let config = executable_config(&store);
        let application_state_root = store.root().join("application-state");
        std::fs::create_dir_all(&application_state_root).unwrap();
        RuntimeServiceConfig::initialize_host_application(
            &store,
            &config,
            &application_state_root,
        )
        .unwrap();
        store
            .commit_scheduler_resource_pool(
                0,
                &FmsSchedulerResourcePool {
                    schema_version: FMS_SCHEDULER_RESOURCE_POOL_SCHEMA.into(),
                    pool_id: config.compute_pool_id.clone(),
                    generation: 1,
                    resources: config.compute_resources.clone(),
                },
            )
            .unwrap();
        store
            .commit_preparation_resource_pool(
                0,
                &FmsPreparationResourcePool {
                    schema_version: FMS_PREPARATION_RESOURCE_POOL_SCHEMA.into(),
                    pool_id: config.preparation_pool_id.clone(),
                    generation: 1,
                    resources: config.preparation_resources.clone(),
                },
            )
            .unwrap();

        let historical_commit = "a".repeat(40);
        let historical_snapshot = "b".repeat(64);
        let (expected_owner, owner_token, owner_pid) = {
            let mut owner = RuntimeServiceOwner::acquire(&store, &config.target_id).unwrap();
            owner
                .set_execution_identity(
                    &historical_commit,
                    &historical_snapshot,
                    &config.compute_pool_id,
                    &config.preparation_pool_id,
                )
                .unwrap();
            owner
                .publish_with_control_address(
                    RuntimeServiceState::Ready,
                    Some(1),
                    Some(1),
                    vec![
                        RuntimeServiceChild {
                            role: RUNTIME_SERVICE_COMPUTE_ROLE.into(),
                            pid: 1001,
                            status: "running".into(),
                        },
                        RuntimeServiceChild {
                            role: RUNTIME_SERVICE_PREPARATION_ROLE.into(),
                            pid: 1002,
                            status: "running".into(),
                        },
                    ],
                    Some("127.0.0.1:8081".into()),
                )
                .unwrap();
            (
                owner.descriptor().clone(),
                owner.owner_token().to_owned(),
                owner.descriptor().pid,
            )
        };
        let owner_path = store.root().join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH);
        let owner_bytes = std::fs::read(&owner_path).unwrap();
        assert_eq!(serde_json::from_slice::<RuntimeServiceOwnerDescriptor>(&owner_bytes).unwrap(), expected_owner);
        let owner_sha256 = crate::hex_sha256(&owner_bytes);

        let launch = RuntimeServiceLaunchGuard::try_acquire(store.root())
            .unwrap()
            .unwrap();
        let launch_id = Uuid::new_v4().to_string();
        launch.begin(&launch_id, true).unwrap();
        launch.publish(&launch_id, "ready", Some(owner_pid)).unwrap();
        drop(launch);
        let launch_bytes = std::fs::read(store.root().join("runtime-services/LAUNCH.json")).unwrap();
        let launch_sha256 = crate::hex_sha256(&launch_bytes);

        let log_root = store.root().join("runtime-services").join(&owner_token);
        std::fs::create_dir_all(&log_root).unwrap();
        for name in ["compute.stdout.jsonl", "preparation.stdout.jsonl"] {
            std::fs::write(log_root.join(name), b"{\"status\":\"stopped\"}\n").unwrap();
        }

        let configuration_bytes = std::fs::read(
            store
                .root()
                .join("runtime-services/APPLICATION.json"),
        )
        .unwrap();
        let config_sha256 = crate::hex_sha256(&configuration_bytes);
        let application = RuntimeServiceApplicationPin::Persisted {
            raw_sha256: config_sha256.clone(),
        };
        let host_execution = config.host_execution.as_ref().unwrap();
        let ledger = HostResourceLedger::open(
            &host_execution.ledger_root,
            host_execution.policy.clone(),
        )
        .unwrap();
        let ledger_snapshot = ledger.read().unwrap();
        let ledger_snapshot_sha256 = ledger_snapshot.stable_sha256().unwrap();
        let ledger_root_sha256 = absolute_path_sha256(
            &std::fs::canonicalize(&host_execution.ledger_root).unwrap(),
        )
        .unwrap();
        let store_root_sha256 = absolute_path_sha256(store.root()).unwrap();
        let device_mapping_sha256 = "8".repeat(64);
        let backend_config_sha256 = "5".repeat(64);
        let frontend_config_sha256 = "6".repeat(64);
        let device_requests_sha256 = "7".repeat(64);
        let request = RuntimeServiceContainerRecoveryRequest {
            schema_version: RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000012".into(),
            config_sha256,
            owner_sha256,
            launch_sha256,
            expected_owner,
            store_root_sha256,
            application,
            ledger_root_sha256,
            ledger_snapshot_sha256,
            docker_engine_id_sha256: "3".repeat(64),
            docker_manifest_sha256: "4".repeat(64),
            prior_ready_owner_proof_sha256: "9".repeat(64),
            device_release_resource_id: "runtime-device".into(),
            device_release_mapping_sha256: device_mapping_sha256.clone(),
            device_release_gpu_uuid: None,
            containers: vec![
                RuntimeServiceContainerPin {
                    container_id: "1".repeat(64),
                    image_id: format!("sha256:{}", "2".repeat(64)),
                    config_sha256: backend_config_sha256,
                    service: "backend".into(),
                    compose_project: "fullmag-test".into(),
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: device_requests_sha256.clone(),
                },
                RuntimeServiceContainerPin {
                    container_id: "3".repeat(64),
                    image_id: format!("sha256:{}", "4".repeat(64)),
                    config_sha256: frontend_config_sha256,
                    service: "frontend".into(),
                    compose_project: "fullmag-test".into(),
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: device_requests_sha256.clone(),
                },
            ],
            retained_cancelled_runs: None,
            retained_terminal_runs: None,
            retained_held_manual_runs: None,
            retained_attempt_histories: None,
            retained_pending_inboxes: None,
            retained_absent_inboxes: None,
        };
        let request_sha256 = request.canonical_sha256().unwrap();
        let observed_containers = request
            .containers
            .iter()
            .map(|container| DockerContainerTeardownObservation {
                container_id: container.container_id.clone(),
                image_id: container.image_id.clone(),
                config_sha256: container.config_sha256.clone(),
                before: DockerContainerBeforeObservation {
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: container.device_requests_sha256.clone(),
                },
                after: DockerContainerAfterObservation {
                    state: "exited".into(),
                    pid: 0,
                    finished_at: "2026-10-19T12:00:00Z".into(),
                    descendant_count: 0,
                    private_pid_namespace: true,
                    host_pid: false,
                    device_requests_sha256: container.device_requests_sha256.clone(),
                },
            })
            .collect();
        let attestation = DockerNamespaceTeardownAttestation {
            schema_version: DOCKER_NAMESPACE_TEARDOWN_ATTESTATION_SCHEMA.into(),
            request_sha256: request_sha256.clone(),
            docker_engine_id_sha256: request.docker_engine_id_sha256.clone(),
            containers: observed_containers,
            device_release: DockerDeviceReleaseObservation {
                resource_id: request.device_release_resource_id.clone(),
                gpu_uuid: None,
                mapping_sha256: device_mapping_sha256,
                mapping_detached: true,
            },
            manifest_sha256: request.docker_manifest_sha256.clone(),
            result: DockerNamespaceTeardownResult::AuthoritativeTeardown,
        };
        request.validate().unwrap();
        attestation.validate_without_request().unwrap();
        ExecutableRecoveryFixture {
            _directory: directory,
            store,
            config,
            configuration_bytes,
            request,
            request_sha256,
            attestation,
            recovery_build_commit: "c".repeat(40),
            recovery_build_snapshot: "d".repeat(64),
        }
    }

    fn held_pin(run_id: &str) -> retained_held_manual_runs::RetainedHeldManualRunPin {
        retained_held_manual_runs::RetainedHeldManualRunPin {
            run_id: run_id.into(),
            run_intent_sha256: "a".repeat(64),
            run_catalog_sha256: "b".repeat(64),
            start_release: retained_held_manual_runs::TypedExpectedAbsent::Absent,
        }
    }

    fn write_held_run(
        store: &SessionStore,
        run_id: &str,
    ) -> retained_held_manual_runs::RetainedHeldManualRunPin {
        use crate::types::{
            FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry, FmsTaskLifecycle, FmsTaskReadiness,
            FMS_RUN_CATALOG_SCHEMA,
        };
        let intent = FmsRunIntent::new(
            run_id,
            format!("intent-{run_id}"),
            serde_json::json!({
                "run_id":run_id, "parameters":{"fullmag.accepted_run_start":{"schema_version":"accepted_run_start_policy.v1","mode":"manual"}}
            }),
        );
        store.commit_run_intent(&intent).unwrap();
        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: Utc::now(),
                tasks: vec![FmsTaskCatalogEntry {
                    task_id: format!("task-{run_id}"),
                    input_fingerprint: "c".repeat(64),
                    lifecycle: FmsTaskLifecycle::Accepted,
                    readiness: FmsTaskReadiness::Blocked {
                        reason: "manual-held preview".into(),
                    },
                    observation: None,
                    attempt_id: None,
                    ownership_epoch: None,
                    resolved_input_fingerprint: None,
                    artifact_ids: Vec::new(),
                    resource_id: None,
                    coordinator_watermark: None,
                    coordinator_genesis: None,
                }],
            })
            .unwrap();
        let mut pin = held_pin(run_id);
        pin.run_intent_sha256 = crate::hex_sha256(
            &fs::read(store.root().join(format!("runs/{run_id}/run_intent.json"))).unwrap(),
        );
        pin.run_catalog_sha256 = crate::hex_sha256(
            &fs::read(store.root().join(format!("runs/{run_id}/run_catalog.json"))).unwrap(),
        );
        pin
    }

    #[test]
    fn v5_attempt_history_wire_contract_is_explicit_and_forbidden_in_older_schemas() {
        let mut history = request();
        history.schema_version = RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5.into();
        history.retained_terminal_runs = Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
            run_id: "terminal-history".into(), run_intent_sha256: "a".repeat(64), run_catalog_sha256: "b".repeat(64), artifact_catalog_sha256: None,
        }]);
        history.retained_held_manual_runs = Some(vec![held_pin("held-1")]);
        assert!(history.validate().is_err());
        history.retained_attempt_histories = Some(vec![retained_attempt_histories::RetainedAttemptHistoryPin {
            run_id: "terminal-history".into(), run_evidence_sha256: "c".repeat(64), attempts: vec![retained_attempt_histories::RetainedAttemptPin {
                task_id: "task-history".into(), attempt_id: "attempt-history".into(), ownership_epoch: 1, resource_id: "compute-cpu".into(),
            }],
        }]);
        history.validate().unwrap();
        let encoded = serde_json::to_value(&history).unwrap();
        let decoded: RuntimeServiceContainerRecoveryRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(history, decoded);
        let mut null_field = serde_json::to_value(request()).unwrap();
        null_field["retained_attempt_histories"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<RuntimeServiceContainerRecoveryRequest>(null_field).is_err());
        for schema in [RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4] {
            let mut legacy = history.clone(); legacy.schema_version = schema.into();
            assert!(format!("{:#}", legacy.validate().unwrap_err()).contains("attempt-history"));
        }
        let mut empty = history.clone(); empty.retained_attempt_histories = Some(Vec::new()); assert!(empty.validate().is_err());
        let mut foreign = history.clone(); foreign.retained_attempt_histories.as_mut().unwrap()[0].run_id = "held-1".into(); assert!(foreign.validate().is_err());
        let mut duplicate = history.clone(); let claim = duplicate.retained_attempt_histories.as_ref().unwrap()[0].attempts[0].clone();
        duplicate.retained_attempt_histories.as_mut().unwrap()[0].attempts.push(claim); assert!(duplicate.validate().is_err());
        let mut oversized = history; let template = oversized.retained_attempt_histories.as_ref().unwrap()[0].attempts[0].clone();
        oversized.retained_attempt_histories.as_mut().unwrap()[0].attempts = (1..=129).map(|epoch| {
            let mut claim = template.clone(); claim.attempt_id = format!("attempt-{epoch}"); claim.ownership_epoch = epoch; claim
        }).collect(); assert!(oversized.validate().is_err());
    }

    #[test]
    fn v7_absence_pins_are_explicit_bounded_disjoint_and_rejected_by_v1_to_v6() {
        let pin = retained_pending_inboxes::RetainedAbsentInboxPin {
            run_id: "absent-run".into(), task_id: "task".into(), attempt_id: "attempt".into(), resource_id: "cpu".into(),
            ownership_epoch: 1, inbox_absence: "directory_absent".into(), release_proof_sha256: "a".repeat(64),
        };
        let terminal = vec![retained_terminal_runs::RetainedTerminalRunPin { run_id: pin.run_id.clone(), run_intent_sha256: "b".repeat(64), run_catalog_sha256: "c".repeat(64), artifact_catalog_sha256: None }];
        retained_pending_inboxes::validate_absent_pins(std::slice::from_ref(&pin), &terminal, &[], &[]).unwrap();
        assert!(retained_pending_inboxes::validate_absent_pins(&[], &terminal, &[], &[]).is_err());
        assert!(retained_pending_inboxes::validate_absent_pins(&vec![pin.clone();129], &terminal, &[], &[]).is_err());
        let mut bad = pin.clone(); bad.inbox_absence = "empty".into(); assert!(retained_pending_inboxes::validate_absent_pins(&[bad], &terminal, &[], &[]).is_err());
        assert!(retained_pending_inboxes::validate_absent_pins(std::slice::from_ref(&pin), &[], &[], &[]).is_err());
        for schema in [RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V6] {
            let mut legacy = request(); legacy.schema_version = schema.into(); legacy.retained_absent_inboxes = Some(vec![pin.clone()]);
            assert!(legacy.validate().is_err());
            let mut raw = serde_json::to_value(request()).unwrap(); raw["schema_version"] = serde_json::json!(schema);
            raw["retained_absent_inboxes"] = serde_json::Value::Null;
            assert!(serde_json::from_value::<RuntimeServiceContainerRecoveryRequest>(raw).is_err());
        }
        let history = retained_attempt_histories::RetainedAttemptHistoryPin { run_id: pin.run_id.clone(), run_evidence_sha256: "d".repeat(64), attempts: Vec::new() };
        assert!(retained_pending_inboxes::validate_absent_pins(&[pin], &terminal, &[], &[history]).is_err());
    }

    #[test]
    fn v6_pending_inbox_field_is_explicit_and_cannot_widen_legacy_contracts() {
        let mut value = serde_json::to_value(request()).unwrap();
        value["retained_pending_inboxes"] = serde_json::Value::Null;
        assert!(serde_json::from_value::<RuntimeServiceContainerRecoveryRequest>(value).is_err());
        let pin = retained_pending_inboxes::RetainedPendingInboxPin {
            run_id: "terminal-history".into(), task_id: "task-history".into(), attempt_id: "attempt-history".into(),
            resource_id: "compute-cpu".into(), ownership_epoch: 1, inbox_sha256: "d".repeat(64),
            kind: "failed_final_heartbeat".into(), release_proof_sha256: None,
        };
        for schema in [RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3, RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V5] {
            let mut legacy = request(); legacy.schema_version = schema.into(); legacy.retained_pending_inboxes = Some(vec![pin.clone()]);
            assert!(legacy.validate().is_err());
        }
        let terminal = vec![retained_terminal_runs::RetainedTerminalRunPin { run_id: pin.run_id.clone(),
            run_intent_sha256: "a".repeat(64), run_catalog_sha256: "b".repeat(64), artifact_catalog_sha256: None }];
        retained_pending_inboxes::validate_pins(std::slice::from_ref(&pin), &terminal).unwrap();
        assert!(retained_pending_inboxes::validate_pins(&[], &terminal).is_err());
        assert!(retained_pending_inboxes::validate_pins(&vec![pin.clone(); 129], &terminal).is_err());
        let mut invalid = pin.clone(); invalid.release_proof_sha256 = Some("a".repeat(64));
        assert!(retained_pending_inboxes::validate_pins(&[invalid], &terminal).is_err());
        let mut no_spawn = pin; no_spawn.kind = "cancelled_before_spawn".into();
        assert!(retained_pending_inboxes::validate_pins(std::slice::from_ref(&no_spawn), &terminal).is_err());
        no_spawn.release_proof_sha256 = Some("e".repeat(64));
        retained_pending_inboxes::validate_pins(&[no_spawn], &terminal).unwrap();
    }

    #[test]
    fn v4_manual_held_pin_union_requires_explicit_disjoint_nonempty_held_subset() {
        let mut manual = request();
        manual.schema_version = RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4.into();
        assert!(manual.validate().is_err());
        manual.retained_terminal_runs = Some(Vec::new());
        manual.retained_held_manual_runs = Some(vec![held_pin("held-1")]);
        manual.validate().unwrap();
        let encoded = serde_json::to_value(&manual).unwrap();
        assert_eq!(
            encoded["retained_held_manual_runs"][0]["start_release"],
            "absent"
        );
        assert_eq!(encoded["retained_terminal_runs"], serde_json::json!([]));
        for schema in [
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2,
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3,
        ] {
            let mut older = manual.clone();
            older.schema_version = schema.into();
            assert!(older.validate().is_err());
        }
        let mut empty = manual.clone();
        empty.retained_held_manual_runs = Some(Vec::new());
        assert!(empty.validate().is_err());
        let mut duplicate = manual.clone();
        duplicate.retained_held_manual_runs = Some(vec![held_pin("held-1"), held_pin("held-1")]);
        assert!(duplicate.validate().is_err());
        let mut overlap = manual.clone();
        overlap.retained_terminal_runs =
            Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
                run_id: "held-1".into(),
                run_intent_sha256: "a".repeat(64),
                run_catalog_sha256: "b".repeat(64),
                artifact_catalog_sha256: None,
            }]);
        assert!(overlap.validate().is_err());
        let mut too_many = manual.clone();
        too_many.retained_held_manual_runs = Some(
            (0..129)
                .map(|index| held_pin(&format!("held-{index}")))
                .collect(),
        );
        assert!(too_many.validate().is_err());
        let mut cancelled = manual;
        cancelled.retained_cancelled_runs = Some(Vec::new());
        assert!(cancelled.validate().is_err());
    }

    #[test]
    fn v4_manual_held_union_checks_inventory_and_preserves_held_refs_in_scheduler_checkpoints() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path()).unwrap();
        let first = write_held_run(&store, "held-first");
        let second = write_held_run(&store, "held-second");
        let _writer = store.write_transaction().unwrap();
        assert!(validate_manual_held_union(&store, &[], std::slice::from_ref(&first)).is_err());
        let ids = validate_manual_held_union(&store, &[], &[first, second]).unwrap();
        assert_eq!(ids.len(), 2);
        let checkpoint = vec!["held-second".into()];
        require_runtime_recovery_checkpoint_references(
            &checkpoint,
            Some("held-second"),
            Some(&ids),
            "preparation",
        )
        .unwrap();
        assert!(require_runtime_recovery_checkpoint_references(
            &checkpoint,
            Some("unknown"),
            Some(&ids),
            "preparation"
        )
        .is_err());
        assert!(!store.accepted_run_start_permitted("held-first").unwrap());
        assert!(!store.accepted_run_start_permitted("held-second").unwrap());
    }

    #[test]
    fn retained_snapshot_validation_is_read_only_and_returns_sorted_run_ids() {
        let directory = tempfile::tempdir().unwrap();
        let store = SessionStore::open(directory.path().join("store")).unwrap();
        let config = executable_config(&store);
        let second = write_held_run(&store, "held-z");
        let first = write_held_run(&store, "held-a");
        store
            .commit_scheduler_resource_pool(
                0,
                &FmsSchedulerResourcePool {
                    schema_version: FMS_SCHEDULER_RESOURCE_POOL_SCHEMA.into(),
                    pool_id: config.compute_pool_id.clone(),
                    generation: 1,
                    resources: config.compute_resources.clone(),
                },
            )
            .unwrap();
        store
            .commit_preparation_resource_pool(
                0,
                &FmsPreparationResourcePool {
                    schema_version: FMS_PREPARATION_RESOURCE_POOL_SCHEMA.into(),
                    pool_id: config.preparation_pool_id.clone(),
                    generation: 1,
                    resources: config.preparation_resources.clone(),
                },
            )
            .unwrap();
        let held_runs = [second, first];
        let mut preparation_checkpoint = FmsSchedulerPoolCheckpoint {
            schema_version: FMS_SCHEDULER_POOL_CHECKPOINT_SCHEMA.into(),
            pool_id: config.preparation_pool_id.clone(),
            sequence: 1,
            run_source: FmsSchedulerRunSource::Store,
            run_ids: vec!["held-z".into()],
            next_run_id: Some("held-z".into()),
        };
        store
            .commit_preparation_scheduler_pool_checkpoint(0, &preparation_checkpoint)
            .unwrap();

        let run_ids = validate_retained_snapshot(&store, &config, &[], &held_runs).unwrap();

        assert_eq!(run_ids, vec!["held-a", "held-z"]);
        preparation_checkpoint.sequence = 2;
        preparation_checkpoint.run_ids = vec!["unknown-run".into()];
        preparation_checkpoint.next_run_id = Some("unknown-run".into());
        store
            .commit_preparation_scheduler_pool_checkpoint(1, &preparation_checkpoint)
            .unwrap();
        assert!(validate_retained_snapshot(&store, &config, &[], &held_runs).is_err());
        assert!(!store
            .root()
            .join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH)
            .exists());
        assert!(!store.root().join(RUNTIME_SERVICE_OWNER_LOCK_PATH).exists());
        assert!(!store.root().join("shared-host-ledger").exists());
        assert!(!store
            .root()
            .join("runs/held-a/start_release.json")
            .exists());
        assert!(!store
            .root()
            .join("runs/held-z/start_release.json")
            .exists());
    }

    #[test]
    fn v4_manual_held_native_recovery_and_replay_only_change_owner_not_manual_catalog_or_release() {
        let mut fixture = executable_fixture();
        let pin = write_held_run(&fixture.store, "held-preview");
        fixture.request.schema_version =
            RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4.into();
        fixture.request.retained_terminal_runs = Some(Vec::new());
        fixture.request.retained_held_manual_runs = Some(vec![pin]);
        fixture.request_sha256 = fixture.request.canonical_sha256().unwrap();
        fixture.attestation.request_sha256 = fixture.request_sha256.clone();
        let proof = container_recovery_proof::RuntimeServiceContainerRecoveryProof::Exited(
            fixture.attestation.clone(),
        );
        let catalog_path = fixture
            .store
            .root()
            .join("runs/held-preview/run_catalog.json");
        let intent_path = fixture
            .store
            .root()
            .join("runs/held-preview/run_intent.json");
        let before_catalog = fs::read(&catalog_path).unwrap();
        let before_intent = fs::read(&intent_path).unwrap();
        let first = RuntimeServiceConfig::recover_container_with_proof(
            &fixture.store,
            &fixture.config,
            &fixture.configuration_bytes,
            &fixture.request,
            &fixture.request_sha256,
            &proof,
            &fixture.recovery_build_commit,
            &fixture.recovery_build_snapshot,
        )
        .unwrap();
        assert_eq!(first.outcome, "retained_manual_held_runs_recovered");
        assert_eq!(first.owner_state_after, "failed");
        assert_eq!(fs::read(&catalog_path).unwrap(), before_catalog);
        assert_eq!(fs::read(&intent_path).unwrap(), before_intent);
        assert!(!fixture
            .store
            .root()
            .join("runs/held-preview/start_release.json")
            .exists());
        let owner_path = fixture
            .store
            .root()
            .join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH);
        let before_owner = fs::read(&owner_path).unwrap();
        let replay = RuntimeServiceConfig::recover_container_with_proof(
            &fixture.store,
            &fixture.config,
            &fixture.configuration_bytes,
            &fixture.request,
            &fixture.request_sha256,
            &proof,
            &fixture.recovery_build_commit,
            &fixture.recovery_build_snapshot,
        )
        .unwrap();
        assert_eq!(replay, first);
        assert_eq!(fs::read(owner_path).unwrap(), before_owner);
        assert_eq!(fs::read(catalog_path).unwrap(), before_catalog);
        assert_eq!(fs::read(intent_path).unwrap(), before_intent);
        assert!(!fixture
            .store
            .accepted_run_start_permitted("held-preview")
            .unwrap());
    }

    #[test]
    fn container_recovery_request_accepts_complete_ready_owner_pin() {
        let request = request();
        request.validate().unwrap();
        assert_eq!(request.canonical_sha256().unwrap().len(), 64);
    }

    #[test]
    fn container_recovery_request_v1_v2_v3_pin_shapes_are_versioned() {
        let legacy = request();
        legacy.validate().unwrap();
        let legacy_json = serde_json::to_value(&legacy).unwrap();
        assert!(legacy_json.get("retained_terminal_runs").is_none());

        let mut cancelled = request();
        cancelled.schema_version = RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V2.into();
        cancelled.retained_cancelled_runs = Some(vec![retained_cancelled_runs::RetainedCancelledRunPin {
            run_id: "run-cancelled".into(),
            run_intent_sha256: "a".repeat(64),
            run_catalog_sha256: "b".repeat(64),
        }]);
        cancelled.validate().unwrap();
        assert!(serde_json::to_value(&cancelled)
            .unwrap()
            .get("retained_terminal_runs")
            .is_none());
        cancelled.retained_terminal_runs = Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
            run_id: "run-terminal".into(),
            run_intent_sha256: "c".repeat(64),
            run_catalog_sha256: "d".repeat(64),
            artifact_catalog_sha256: None,
        }]);
        assert!(cancelled.validate().is_err());

        let mut terminal = request();
        terminal.schema_version = RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3.into();
        terminal.retained_terminal_runs = Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
            run_id: "run-terminal".into(),
            run_intent_sha256: "c".repeat(64),
            run_catalog_sha256: "d".repeat(64),
            artifact_catalog_sha256: Some("e".repeat(64)),
        }]);
        terminal.validate().unwrap();
        assert!(serde_json::to_value(&terminal)
            .unwrap()
            .get("retained_terminal_runs")
            .is_some());
        terminal.retained_terminal_runs = Some(Vec::new());
        assert!(terminal.validate().is_err());
        terminal.retained_terminal_runs = Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
            run_id: "run-terminal".into(),
            run_intent_sha256: "c".repeat(64),
            run_catalog_sha256: "d".repeat(64),
            artifact_catalog_sha256: None,
        }]);
        terminal.retained_cancelled_runs = Some(vec![retained_cancelled_runs::RetainedCancelledRunPin {
            run_id: "run-cancelled".into(),
            run_intent_sha256: "a".repeat(64),
            run_catalog_sha256: "b".repeat(64),
        }]);
        assert!(terminal.validate().is_err());
    }

    #[test]
    fn container_recovery_receipt_accepts_terminal_run_outcome() {
        let receipt = RuntimeServiceContainerRecoveryReceipt {
            schema_version: RUNTIME_SERVICE_CONTAINER_RECOVERY_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000021".into(),
            request_sha256: "a".repeat(64),
            status: "prepared".into(),
            outcome: "retained_terminal_runs_recovered".into(),
            target_id: "desktop".into(),
            config_sha256: "b".repeat(64),
            owner_state_before: "ready".into(),
            owner_sha256_before: "c".repeat(64),
            owner_state_after: "failed".into(),
            owner_sha256_after: "d".repeat(64),
            store_root_sha256: "e".repeat(64),
            application: RuntimeServiceApplicationPin::ExternalOnly {
                raw_sha256: "f".repeat(64),
            },
            ledger_root_sha256: "1".repeat(64),
            ledger_snapshot_sha256: "2".repeat(64),
            attestation_sha256: "3".repeat(64),
            docker_manifest_sha256: "4".repeat(64),
            prior_ready_owner_proof_sha256: "5".repeat(64),
            device_release_mapping_sha256: "6".repeat(64),
            archived_evidence_path: "/tmp/container-recovery-evidence".into(),
            archived_evidence_sha256: "7".repeat(64),
            archived_files: [("configuration.json".into(), "8".repeat(64))]
                .into_iter()
                .collect(),
            archived_absent_sources: BTreeMap::new(),
            historical_build_commit: "9".repeat(40),
            historical_build_snapshot: "a".repeat(64),
            executor_build_commit: "b".repeat(40),
            executor_build_snapshot: "c".repeat(64),
            created_at: Utc::now(),
            completed_at: None,
        };
        receipt.validate().unwrap();
    }

    #[test]
    fn namespace_absence_proof_accepts_v3_terminal_pins_but_not_v1() {
        let mut terminal = request();
        terminal.schema_version = RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V3.into();
        terminal.retained_terminal_runs = Some(vec![retained_terminal_runs::RetainedTerminalRunPin {
            run_id: "run-terminal".into(),
            run_intent_sha256: "a".repeat(64),
            run_catalog_sha256: "b".repeat(64),
            artifact_catalog_sha256: None,
        }]);
        let request_sha256 = terminal.canonical_sha256().unwrap();
        let attestation = container_recovery_proof::DockerNamespaceAbsenceAttestation {
            schema_version: container_recovery_proof::DOCKER_NAMESPACE_ABSENCE_ATTESTATION_SCHEMA
                .into(),
            request_sha256: request_sha256.clone(),
            docker_engine_id_sha256: terminal.docker_engine_id_sha256.clone(),
            containers: terminal
                .containers
                .iter()
                .map(|pin| {
                    container_recovery_proof::DockerContainerNamespaceAbsenceObservation {
                        container_id: pin.container_id.clone(),
                        image_id: pin.image_id.clone(),
                        config_sha256: pin.config_sha256.clone(),
                        service: pin.service.clone(),
                        absence: container_recovery_proof::DockerNamespaceAbsenceObservation {
                            inspect: container_recovery_proof::DockerNamespaceAbsenceInspectObservation {
                                outcome: container_recovery_proof::DockerNamespaceAbsenceInspectOutcome::NoSuchObject,
                                matched_container_id: pin.container_id.clone(),
                                output_sha256: "c".repeat(64),
                            },
                            ps_all: container_recovery_proof::DockerNamespaceAbsencePsAllObservation {
                                outcome: container_recovery_proof::DockerNamespaceAbsencePsAllOutcome::Empty,
                                output_sha256: "d".repeat(64),
                            },
                        },
                    }
                })
                .collect(),
            device_release: DockerDeviceReleaseObservation {
                resource_id: terminal.device_release_resource_id.clone(),
                gpu_uuid: terminal.device_release_gpu_uuid.clone(),
                mapping_sha256: terminal.device_release_mapping_sha256.clone(),
                mapping_detached: true,
            },
            manifest_sha256: terminal.docker_manifest_sha256.clone(),
            result: container_recovery_proof::DockerNamespaceAbsenceResult::AuthoritativeNamespaceAbsence,
        };
        attestation
            .validate_for_request(&terminal, &request_sha256)
            .unwrap();

        let mut manual=terminal.clone();
        manual.schema_version=RUNTIME_SERVICE_CONTAINER_RECOVERY_REQUEST_SCHEMA_V4.into();
        manual.retained_held_manual_runs=Some(vec![held_pin("run-held")]);
        let manual_sha=manual.canonical_sha256().unwrap();
        let mut manual_attestation=attestation.clone();manual_attestation.request_sha256=manual_sha.clone();
        manual_attestation.validate_for_request(&manual,&manual_sha).unwrap();
        let mut missing_held=manual.clone();missing_held.retained_held_manual_runs=None;
        assert!(manual_attestation.validate_for_request(&missing_held,&manual_sha).is_err());
        let legacy = request();
        assert!(attestation.validate_for_request(&legacy, &request_sha256).is_err());
    }

    #[test]
    fn container_recovery_request_rejects_host_pid_container() {
        let mut request = request();
        request.containers[0].host_pid = true;
        assert!(request.validate().is_err());
    }

    #[test]
    fn container_recovery_request_rejects_noncanonical_docker_identity() {
        let mut short_id = request();
        short_id.containers[0].container_id = "backend".into();
        assert!(short_id.validate().is_err());

        let mut non_digest_image = request();
        non_digest_image.containers[0].image_id = "backend-image".into();
        assert!(non_digest_image.validate().is_err());
    }

    #[test]
    fn container_recovery_request_requires_backend_and_frontend_services() {
        let mut missing_frontend = request();
        missing_frontend.containers[1].service = "backend".into();
        assert!(missing_frontend.validate().is_err());

        let mut missing_container = request();
        missing_container.containers.pop();
        assert!(missing_container.validate().is_err());
    }

    #[test]
    fn container_recovery_request_rejects_unknown_owner_with_terminal_child() {
        let mut request = request();
        request.expected_owner.state = RuntimeServiceState::Unknown;
        request.expected_owner.children[0].status = "exited_failure".into();
        assert!(request.validate().is_err());
    }

    #[test]
    fn legacy_unknown_recovery_request_rejects_ready_owner() {
        let owner = ready_owner();
        let request = RuntimeServiceRecoveryRequest {
            schema_version: RUNTIME_SERVICE_RECOVERY_REQUEST_SCHEMA.into(),
            request_id: "00000000-0000-4000-8000-000000000011".into(),
            config_sha256: "a".repeat(64),
            owner_sha256: "b".repeat(64),
            launch_sha256: "c".repeat(64),
            expected_owner: owner,
        };
        assert!(request.validate().is_err());
    }

    #[test]
    fn container_preview_is_read_only_before_apply_and_during_prepared_completion() {
        fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            fn walk(root: &Path, path: &Path, result: &mut BTreeMap<PathBuf, Vec<u8>>) {
                for entry in fs::read_dir(path).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() { walk(root, &path, result); }
                    else { result.insert(path.strip_prefix(root).unwrap().to_owned(), fs::read(path).unwrap()); }
                }
            }
            let mut result = BTreeMap::new(); walk(root, root, &mut result); result
        }
        let fixture = executable_fixture();
        let proof = container_recovery_proof::RuntimeServiceContainerRecoveryProof::Exited(fixture.attestation.clone());
        let preview = || RuntimeServiceConfig::preview_container_with_proof(&fixture.store, &fixture.config,
            &fixture.configuration_bytes, &fixture.request, &fixture.request_sha256, &proof,
            &fixture.recovery_build_commit, &fixture.recovery_build_snapshot);
        let before = snapshot(fixture.store.root());
        let report = preview().unwrap();
        assert_eq!(report["schema_version"], "runtime_service_container_recovery_preview.v1");
        assert_eq!(report["status"], "validated");
        assert_eq!(report["request_sha256"], fixture.request_sha256);
        assert_eq!(before, snapshot(fixture.store.root()));
        assert!(!fixture.store.root().join(format!("runtime-services/container-recovery/{}", fixture.request_sha256)).exists());
        let mut receipt = RuntimeServiceConfig::recover_container_with_proof(&fixture.store, &fixture.config,
            &fixture.configuration_bytes, &fixture.request, &fixture.request_sha256, &proof,
            &fixture.recovery_build_commit, &fixture.recovery_build_snapshot).unwrap();
        receipt.status = "prepared".into(); receipt.completed_at = None;
        let receipt_path = fixture.store.root().join(format!("runtime-services/container-recovery/{}/receipt.json", fixture.request_sha256));
        fs::write(&receipt_path, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
        let before_completion = snapshot(fixture.store.root());
        preview().unwrap();
        assert_eq!(before_completion, snapshot(fixture.store.root()));
    }

    #[test]
    fn archive_preview_rejects_conflicting_destination_without_writing() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("source.json"), b"source").unwrap();
        let mut archived = BTreeMap::new();
        archive_exact_file_mode(root.path(), "archive", "source.json", 64, &mut archived, true).unwrap();
        assert!(!root.path().join("archive").exists());
        fs::create_dir(root.path().join("archive")).unwrap();
        fs::write(root.path().join("archive/source.json"), b"conflict").unwrap();
        assert!(archive_exact_file_mode(root.path(), "archive", "source.json", 64, &mut BTreeMap::new(), true).is_err());
        assert_eq!(fs::read(root.path().join("archive/source.json")).unwrap(), b"conflict");
    }

    #[test]
    fn container_recovery_executes_ready_to_failed_and_replays_without_mutation() {
        let fixture = executable_fixture();
        let owner_path = fixture
            .store
            .root()
            .join(RUNTIME_SERVICE_OWNER_DESCRIPTOR_PATH);
        let receipt_path = fixture.store.root().join(format!(
            "runtime-services/container-recovery/{}/receipt.json",
            fixture.request_sha256
        ));
        let first = RuntimeServiceConfig::recover_container_empty(
            &fixture.store,
            &fixture.config,
            &fixture.configuration_bytes,
            &fixture.request,
            &fixture.request_sha256,
            &fixture.attestation,
            &fixture.recovery_build_commit,
            &fixture.recovery_build_snapshot,
        )
        .unwrap();
        assert_eq!(first.status, "recovered");
        assert_eq!(first.owner_state_before, "ready");
        assert_eq!(first.owner_state_after, "failed");
        let owner_after = std::fs::read(&owner_path).unwrap();
        let owner_after_descriptor: RuntimeServiceOwnerDescriptor =
            serde_json::from_slice(&owner_after).unwrap();
        assert_eq!(owner_after_descriptor.state, RuntimeServiceState::Failed);
        assert!(owner_after_descriptor.children.is_empty());
        assert_eq!(crate::hex_sha256(&owner_after), first.owner_sha256_after);
        let receipt_before_replay = std::fs::read(&receipt_path).unwrap();
        let owner_before_replay = owner_after.clone();

        let replay = RuntimeServiceConfig::recover_container_empty(
            &fixture.store,
            &fixture.config,
            &fixture.configuration_bytes,
            &fixture.request,
            &fixture.request_sha256,
            &fixture.attestation,
            &fixture.recovery_build_commit,
            &fixture.recovery_build_snapshot,
        )
        .unwrap();
        assert_eq!(replay, first);
        assert_eq!(std::fs::read(&owner_path).unwrap(), owner_before_replay);
        assert_eq!(std::fs::read(&receipt_path).unwrap(), receipt_before_replay);

        let mut changed_request = fixture.request.clone();
        changed_request.ledger_snapshot_sha256 = "9".repeat(64);
        let changed_request_sha256 = changed_request.canonical_sha256().unwrap();
        let mut changed_attestation = fixture.attestation.clone();
        changed_attestation.request_sha256 = changed_request_sha256.clone();
        let error = RuntimeServiceConfig::recover_container_empty(
            &fixture.store,
            &fixture.config,
            &fixture.configuration_bytes,
            &changed_request,
            &changed_request_sha256,
            &changed_attestation,
            &fixture.recovery_build_commit,
            &fixture.recovery_build_snapshot,
        )
        .unwrap_err();
        assert!(error.to_string().contains("ledger snapshot"));
        assert_eq!(std::fs::read(&owner_path).unwrap(), owner_before_replay);
        assert_eq!(std::fs::read(&receipt_path).unwrap(), receipt_before_replay);
    }
}
