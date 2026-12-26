//! Cross-process durable GPU reservation registry (ADR 0090).
//!
//! Coordinates exclusive GPU leases across Control Room instances (ADR 0069),
//! standalone Python scripts, CLI invocations, and compute workers using an
//! atomic, file-locked JSON ledger under the resolved project storage root.
//! Expired leases and leases owned by dead local processes in the same boot and
//! PID namespace are pruned automatically under the lock.

mod session_release;
pub use session_release::SessionReleaseIntent;

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const GPU_RESERVATIONS_SCHEMA_V1: &str = "fullmag.gpu_reservations.v1";
pub const DEFAULT_SESSION_RESERVATION_TTL_MS: u64 = 15 * 60 * 1000;
pub const DEFAULT_COMPUTE_RESERVATION_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_GPU_RESERVATION_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuReservationOwnerKind {
    Session,
    ComputeRun,
    PythonScript,
}

impl GpuReservationOwnerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::ComputeRun => "compute_run",
            Self::PythonScript => "python_script",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuReservationRecord {
    pub reservation_id: String,
    pub gpu_uuid: String,
    pub gpu_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_ordinal_hint: Option<u32>,
    pub owner_kind: GpuReservationOwnerKind,
    pub owner_id: String,
    pub owner_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_pid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_namespace_id: Option<String>,
    pub created_at_unix_ms: u64,
    pub heartbeat_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
}

#[derive(Debug, Clone)]
pub struct GpuReservationRequest {
    pub gpu_uuid: String,
    pub gpu_name: String,
    pub gpu_ordinal_hint: Option<u32>,
    pub owner_kind: GpuReservationOwnerKind,
    pub owner_id: String,
    pub owner_label: String,
    pub api_instance_id: Option<String>,
    /// Optional monotonic owner generation (e.g. `<api_instance_id>:<epoch>`)
    /// so re-creating or re-importing a session with the same `owner_id` on
    /// the same or another API instance always mints a distinct `reservation_id`.
    pub owner_generation: Option<String>,
    pub ttl_ms: Option<u64>,
    /// When true, atomically releases any prior reservation held by the exact
    /// same `(owner_kind, owner_id)` before binding the newly requested GPU.
    pub replace_owner_reservations: bool,
}

/// Exact identity of a GPU reservation targeted for deferred release.
/// Capturing `(reservation_id, owner_generation, api_instance_id)` in the
/// FIRST failed release transaction guarantees a subsequent mark or retry
/// never deletes a replacement lease issued for the same `owner_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingReservationTarget {
    pub reservation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_instance_id: Option<String>,
}

impl PendingReservationTarget {
    pub fn from_record(record: &GpuReservationRecord) -> Self {
        Self {
            reservation_id: record.reservation_id.clone(),
            owner_generation: record.owner_generation.clone(),
            api_instance_id: record.api_instance_id.clone(),
        }
    }

    pub fn matches_record(&self, record: &GpuReservationRecord) -> bool {
        record.reservation_id == self.reservation_id
            && record.owner_generation == self.owner_generation
            && record.api_instance_id == self.api_instance_id
    }
}

/// Optional generation / instance scoping when releasing leases for an owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OwnerReleaseScope<'a> {
    pub owner_generation: Option<&'a str>,
    pub api_instance_id: Option<&'a str>,
}

impl<'a> OwnerReleaseScope<'a> {
    /// Parse a `<api_instance_id>:<session_epoch>` scope token into a strict
    /// `OwnerReleaseScope` matching both `owner_generation` and `api_instance_id`.
    pub fn from_scope_epoch(scope_epoch: &'a str) -> Self {
        let trimmed = scope_epoch.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        let api_instance_id = trimmed
            .rsplit_once(':')
            .map(|(inst, _)| inst.trim())
            .filter(|inst| !inst.is_empty());
        Self {
            owner_generation: Some(trimmed),
            api_instance_id,
        }
    }

    pub fn is_scoped(&self) -> bool {
        self.owner_generation
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
            || self
                .api_instance_id
                .map(str::trim)
                .is_some_and(|s| !s.is_empty())
    }
}

/// Failure details from `release_by_owner_capturing_targets`, including the
/// exact lease targets observed in the FIRST locked transaction before failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseByOwnerAttemptError {
    pub error: GpuReservationError,
    pub captured_targets: Vec<PendingReservationTarget>,
    pub targets_captured: bool,
}

/// Result of an atomic GPU reservation acquisition with optional owner handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuReservationHandoffOutcome {
    pub record: GpuReservationRecord,
    pub replaced_records: Vec<GpuReservationRecord>,
}

/// A session PUT can abandon this value on scene failure. No lock is held
/// and the existing lease, including its original deadline, remains intact.
#[derive(Debug)]
pub struct DeferredSessionRenewal {
    observed: GpuReservationRecord,
    request: GpuReservationRequest,
    ttl_ms: u64,
}

fn renew_in_place(
    existing: &mut GpuReservationRecord,
    request: &GpuReservationRequest,
    now: u64,
    ttl_ms: u64,
) {
    existing.gpu_name = request.gpu_name.clone();
    existing.gpu_ordinal_hint = request.gpu_ordinal_hint;
    existing.owner_label = request.owner_label.clone();
    existing.api_instance_id = request.api_instance_id.clone();
    existing.owner_generation = request.owner_generation.clone();
    existing.heartbeat_at_unix_ms = now;
    existing.expires_at_unix_ms = now.saturating_add(ttl_ms);
    existing.host_pid = Some(std::process::id());
    existing.boot_id = current_boot_id();
    existing.pid_namespace_id = current_pid_namespace_id();
}

fn effective_owner_generation<'a>(
    owner_generation: Option<&'a str>,
    api_instance_id: Option<&'a str>,
) -> Option<&'a str> {
    owner_generation
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| api_instance_id.map(str::trim).filter(|s| !s.is_empty()))
}

pub fn record_matches_owner_scope(
    record: &GpuReservationRecord,
    scope: OwnerReleaseScope<'_>,
) -> bool {
    let expected_gen = scope.owner_generation.map(str::trim).filter(|s| !s.is_empty());
    let expected_inst = scope.api_instance_id.map(str::trim).filter(|s| !s.is_empty());
    let record_gen = record
        .owner_generation
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let record_inst = record
        .api_instance_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(expected_gen) = expected_gen {
        if let Some(rec_gen) = record_gen {
            return rec_gen == expected_gen;
        }
        // Record predates `owner_generation`: match ONLY if it carries the exact
        // same `api_instance_id` (never match a different instance or an
        // unrelated `None` lease when explicitly scoped!).
        return expected_inst.is_some() && record_inst == expected_inst;
    }
    if let Some(exp_inst) = expected_inst {
        return record_inst == Some(exp_inst);
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuReservationError {
    Conflict {
        gpu_uuid: String,
        held_by: Box<GpuReservationRecord>,
    },
    NotFound {
        reservation_id: String,
    },
    Invalid(String),
    Storage(String),
}

impl std::fmt::Display for GpuReservationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict { gpu_uuid, held_by } => write!(
                f,
                "GPU {gpu_uuid} is already reserved by {} '{}' ({})",
                held_by.owner_kind.as_str(),
                held_by.owner_label,
                held_by.owner_id
            ),
            Self::NotFound { reservation_id } => {
                write!(f, "GPU reservation '{reservation_id}' was not found")
            }
            Self::Invalid(msg) => write!(f, "invalid GPU reservation request: {msg}"),
            Self::Storage(msg) => write!(f, "GPU reservation storage error: {msg}"),
        }
    }
}

impl std::error::Error for GpuReservationError {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingOwnerRelease {
    #[serde(default)]
    pub request_id: String,
    pub owner_kind: GpuReservationOwnerKind,
    pub owner_id: String,
    /// Exact reservation IDs targeted for release so a stale pending entry can
    /// never delete a freshly acquired lease issued later for the same owner.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reservation_ids: Vec<String>,
    /// Exact `(reservation_id, owner_generation, api_instance_id)` targets
    /// captured in the FIRST failed release transaction so a later mark/retry
    /// never re-scans `owner_id` and can never delete a replacement lease.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<PendingReservationTarget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_reservation_id: Option<String>,
    pub requested_at_unix_ms: u64,
}

/// Durable recovery record for a failed post-handoff rollback covering BOTH
/// ends of the handoff: removing the newly acquired lease (`remove_target`)
/// AND restoring any non-conflicting predecessor leases (`restore_records`)
/// without overwriting or duplicating a newer live owner on any prior GPU.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingHandoffRollback {
    #[serde(default)]
    pub recovery_id: String,
    pub owner_kind: GpuReservationOwnerKind,
    pub new_owner_id: String,
    pub remove_target: PendingReservationTarget,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restore_records: Vec<GpuReservationRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict_detail: Option<String>,
    pub recorded_at_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GpuReservationLedgerDoc {
    schema_version: String,
    updated_at_unix_ms: u64,
    #[serde(default)]
    reservations: Vec<GpuReservationRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_owner_releases: Vec<PendingOwnerRelease>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending_handoff_rollbacks: Vec<PendingHandoffRollback>,
}

impl Default for GpuReservationLedgerDoc {
    fn default() -> Self {
        Self {
            schema_version: GPU_RESERVATIONS_SCHEMA_V1.to_string(),
            updated_at_unix_ms: now_unix_ms(),
            reservations: Vec::new(),
            pending_owner_releases: Vec::new(),
            pending_handoff_rollbacks: Vec::new(),
        }
    }
}

fn upsert_pending_handoff_rollback(
    list: &mut Vec<PendingHandoffRollback>,
    entry: PendingHandoffRollback,
) {
    if let Some(existing) = list.iter_mut().find(|e| {
        e.owner_kind == entry.owner_kind
            && e.new_owner_id == entry.new_owner_id
            && e.remove_target == entry.remove_target
    }) {
        *existing = entry;
    } else {
        list.push(entry);
    }
}

fn apply_pending_handoff_rollbacks(doc: &mut GpuReservationLedgerDoc, now: u64) -> (usize, bool) {
    if doc.pending_handoff_rollbacks.is_empty() {
        return (0, false);
    }
    let pending_list = std::mem::take(&mut doc.pending_handoff_rollbacks);
    let mut removed_total = 0usize;
    let local_boot = current_boot_id();
    for entry in pending_list {
        let before = doc.reservations.len();
        doc.reservations.retain(|r| {
            !(r.owner_kind == entry.owner_kind
                && r.owner_id == entry.new_owner_id
                && entry.remove_target.matches_record(r))
        });
        removed_total = removed_total.saturating_add(before.saturating_sub(doc.reservations.len()));
        for prev in entry.restore_records {
            if prev.expires_at_unix_ms <= now {
                continue;
            }
            if let (Some(curr_boot), Some(rec_boot)) =
                (local_boot.as_deref(), prev.boot_id.as_deref())
            {
                if curr_boot != rec_boot {
                    continue;
                }
            }
            if is_local_pid_definitely_dead(
                prev.host_pid,
                prev.boot_id.as_deref(),
                prev.pid_namespace_id.as_deref(),
            ) {
                continue;
            }
            let prev_target = PendingReservationTarget::from_record(&prev);
            let occupied_by_other_identity = doc
                .reservations
                .iter()
                .any(|r| r.gpu_uuid == prev.gpu_uuid && !prev_target.matches_record(r));
            if occupied_by_other_identity {
                continue;
            }
            if !doc
                .reservations
                .iter()
                .any(|r| prev_target.matches_record(r))
            {
                doc.reservations.push(prev);
            }
        }
    }
    doc.updated_at_unix_ms = now;
    (removed_total, true)
}

fn upsert_pending_release(list: &mut Vec<PendingOwnerRelease>, mut entry: PendingOwnerRelease) {
    for target in &entry.targets {
        if !entry.reservation_ids.contains(&target.reservation_id) {
            entry.reservation_ids.push(target.reservation_id.clone());
        }
    }
    if let Some(existing) = list
        .iter_mut()
        .find(|e| {
            e.owner_kind == entry.owner_kind
                && e.owner_id == entry.owner_id
                && !e.request_id.starts_with("session-release-")
        })
    {
        let mut merged_targets = existing.targets.clone();
        for target in entry.targets {
            if !merged_targets.contains(&target) {
                merged_targets.push(target);
            }
        }
        let mut merged_ids = existing.reservation_ids.clone();
        for id in entry.reservation_ids {
            if !merged_ids.contains(&id) {
                merged_ids.push(id);
            }
        }
        if let Some(ref keep_id) = entry.keep_reservation_id {
            merged_targets.retain(|t| t.reservation_id != *keep_id);
            merged_ids.retain(|id| id != keep_id);
        }
        existing.request_id = entry.request_id;
        existing.targets = merged_targets;
        existing.reservation_ids = merged_ids;
        existing.keep_reservation_id = entry.keep_reservation_id;
        existing.requested_at_unix_ms = entry.requested_at_unix_ms;
    } else {
        list.push(entry);
    }
}

fn reservation_matches_pending(r: &GpuReservationRecord, pending: &PendingOwnerRelease) -> bool {
    if r.owner_kind != pending.owner_kind || r.owner_id != pending.owner_id {
        return false;
    }
    if pending.keep_reservation_id.as_deref() == Some(r.reservation_id.as_str()) {
        return false;
    }
    if pending.targets.iter().any(|target| target.matches_record(r)) {
        return true;
    }
    if !pending.reservation_ids.is_empty() {
        // Check legacy/untargeted `reservation_ids` ONLY when `r.reservation_id`
        // is NOT already governed by a stricter entry in `pending.targets`. This
        // preserves legacy `reservation_ids` merged with newer targeted entries
        // without ever weakening `(reservation_id, owner_generation, api_instance_id)`
        // matching for targeted leases.
        return !pending
            .targets
            .iter()
            .any(|target| target.reservation_id == r.reservation_id)
            && pending
                .reservation_ids
                .iter()
                .any(|id| id == &r.reservation_id);
    }
    if !pending.targets.is_empty() {
        return false;
    }
    // Legacy on-disk fallback for entries written before exact `reservation_ids`
    // scoping: never delete a lease created strictly after the pending mark.
    r.created_at_unix_ms <= pending.requested_at_unix_ms
}

fn apply_pending_owner_releases(doc: &mut GpuReservationLedgerDoc, now: u64) -> (usize, bool) {
    if doc.pending_owner_releases.is_empty() {
        return (0, false);
    }
    let before = doc.reservations.len();
    let pending_list = std::mem::take(&mut doc.pending_owner_releases);
    doc.reservations.retain(|r| {
        !pending_list
            .iter()
            .any(|pending| reservation_matches_pending(r, pending))
    });
    let removed = before.saturating_sub(doc.reservations.len());
    doc.updated_at_unix_ms = now;
    (removed, true)
}

fn flush_and_prune_rollbacks_on_release<F>(
    doc: &mut GpuReservationLedgerDoc,
    mem_rb_snapshot: Vec<PendingHandoffRollback>,
    mut matches_released: F,
) -> (bool, Vec<String>)
where
    F: FnMut(&GpuReservationRecord) -> bool,
{
    let flushed_ids: Vec<String> = mem_rb_snapshot
        .iter()
        .map(|rb| rb.recovery_id.clone())
        .collect();
    let mut changed = !flushed_ids.is_empty();
    for rb in mem_rb_snapshot {
        upsert_pending_handoff_rollback(&mut doc.pending_handoff_rollbacks, rb);
    }
    let mut remove_targets: Vec<(GpuReservationOwnerKind, String, PendingReservationTarget)> =
        Vec::new();
    for entry in &mut doc.pending_handoff_rollbacks {
        let before = entry.restore_records.len();
        entry.restore_records.retain(|rec| !matches_released(rec));
        if entry.restore_records.len() != before {
            changed = true;
            remove_targets.push((
                entry.owner_kind,
                entry.new_owner_id.clone(),
                entry.remove_target.clone(),
            ));
        }
    }
    if !remove_targets.is_empty() {
        let before_res = doc.reservations.len();
        doc.reservations.retain(|r| {
            !remove_targets.iter().any(|(kind, owner_id, target)| {
                r.owner_kind == *kind
                    && r.owner_id == *owner_id
                    && target.matches_record(r)
            })
        });
        if doc.reservations.len() != before_res {
            changed = true;
        }
    }
    let before_rb = doc.pending_handoff_rollbacks.len();
    doc.pending_handoff_rollbacks.retain(|entry| {
        let remove_still_active = doc.reservations.iter().any(|r| {
            r.owner_kind == entry.owner_kind
                && r.owner_id == entry.new_owner_id
                && entry.remove_target.matches_record(r)
        });
        !entry.restore_records.is_empty() || remove_still_active
    });
    if doc.pending_handoff_rollbacks.len() != before_rb {
        changed = true;
    }
    (changed, flushed_ids)
}

fn prune_pending_handoff_rollbacks_matching<F>(
    list: &mut Vec<PendingHandoffRollback>,
    active_reservations: &[GpuReservationRecord],
    mut matches_released: F,
) -> bool
where
    F: FnMut(&GpuReservationRecord) -> bool,
{
    let mut changed = false;
    list.retain_mut(|entry| {
        let before = entry.restore_records.len();
        entry.restore_records.retain(|rec| !matches_released(rec));
        if entry.restore_records.len() != before {
            changed = true;
        }
        let remove_still_active = active_reservations.iter().any(|r| {
            r.owner_kind == entry.owner_kind
                && r.owner_id == entry.new_owner_id
                && entry.remove_target.matches_record(r)
        });
        let keep = !entry.restore_records.is_empty() || remove_still_active;
        if !keep {
            changed = true;
        }
        keep
    });
    changed
}

fn doc_has_record_matching_pending(
    doc: &GpuReservationLedgerDoc,
    mem_rollbacks: &[PendingHandoffRollback],
    pending: &PendingOwnerRelease,
) -> bool {
    doc.reservations
        .iter()
        .any(|r| reservation_matches_pending(r, pending))
        || doc
            .pending_handoff_rollbacks
            .iter()
            .chain(mem_rollbacks.iter())
            .any(|rb| {
                rb.restore_records
                    .iter()
                    .any(|r| reservation_matches_pending(r, pending))
            })
}

fn prune_satisfied_pending_releases(
    doc: &mut GpuReservationLedgerDoc,
    mem_rollbacks: &[PendingHandoffRollback],
) -> bool {
    let before = doc.pending_owner_releases.len();
    let keep_flags: Vec<bool> = doc
        .pending_owner_releases
        .iter()
        .map(|pending| doc_has_record_matching_pending(doc, mem_rollbacks, pending))
        .collect();
    let mut idx = 0usize;
    doc.pending_owner_releases.retain(|_| {
        let keep = keep_flags[idx];
        idx += 1;
        keep
    });
    doc.pending_owner_releases.len() != before
}

#[derive(Clone, Debug)]
enum RegistryBacking {
    File(PathBuf),
    Memory(Arc<Mutex<GpuReservationLedgerDoc>>),
}

/// Durable, cross-process GPU reservation store.
#[derive(Clone, Debug)]
pub struct GpuReservationRegistry {
    backing: RegistryBacking,
    file_lock_timeout: Option<Duration>,
    fail_next_releases: Arc<AtomicUsize>,
    fail_next_pending_writes: Arc<AtomicUsize>,
    fail_next_rollbacks: Arc<AtomicUsize>,
    /// Best-effort in-process fallback queue used ONLY when persisting a pending
    /// release to the shared ledger file fails. Once durably written to disk,
    /// the shared ledger file is the single source of truth across all handles.
    pending_releases_mem: Arc<Mutex<Vec<PendingOwnerRelease>>>,
    /// Best-effort in-process fallback queue used ONLY when persisting a durable
    /// `PendingHandoffRollback` recovery record to the shared ledger file fails.
    pending_handoff_rollbacks_mem: Arc<Mutex<Vec<PendingHandoffRollback>>>,
}

impl GpuReservationRegistry {
    /// Open a file-backed registry at the given explicit JSON file path.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self {
            backing: RegistryBacking::File(path.into()),
            file_lock_timeout: None,
            fail_next_releases: Arc::new(AtomicUsize::new(0)),
            fail_next_pending_writes: Arc::new(AtomicUsize::new(0)),
            fail_next_rollbacks: Arc::new(AtomicUsize::new(0)),
            pending_releases_mem: Arc::new(Mutex::new(Vec::new())),
            pending_handoff_rollbacks_mem: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Create an isolated in-memory registry (primarily for unit tests).
    pub fn in_memory() -> Self {
        Self {
            backing: RegistryBacking::Memory(Arc::new(Mutex::new(
                GpuReservationLedgerDoc::default(),
            ))),
            file_lock_timeout: None,
            fail_next_releases: Arc::new(AtomicUsize::new(0)),
            fail_next_pending_writes: Arc::new(AtomicUsize::new(0)),
            fail_next_rollbacks: Arc::new(AtomicUsize::new(0)),
            pending_releases_mem: Arc::new(Mutex::new(Vec::new())),
            pending_handoff_rollbacks_mem: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Bound only this handle's wait for the OS lock. Clones still share all
    /// in-memory recovery queues. A zero budget makes one nonblocking attempt.
    pub fn with_file_lock_timeout(mut self, timeout: Duration) -> Self {
        self.file_lock_timeout = Some(timeout);
        self
    }

    /// Fault-injection hook for tests: causes the next `release`,
    /// `release_by_owner`, or non-empty `reconcile_pending_releases` call to
    /// fail with `GpuReservationError::Storage`.
    #[doc(hidden)]
    pub fn fail_next_release_for_test(&self) {
        self.fail_next_releases.fetch_add(1, Ordering::AcqRel);
    }

    /// Fault-injection hook for tests: causes the next `mark_owner_release_pending`,
    /// `mark_reservations_release_pending`, `mark_targets_release_pending`, or
    /// `record_handoff_rollback_recovery` ledger persistence to fail with
    /// `GpuReservationError::Storage`.
    #[doc(hidden)]
    pub fn fail_next_pending_write_for_test(&self) {
        self.fail_next_pending_writes.fetch_add(1, Ordering::AcqRel);
    }

    /// Fault-injection hook for tests: causes the next `rollback_owner_handoff` /
    /// `rollback_owner_handoff_target` / `restore_record` call to fail with
    /// `GpuReservationError::Storage`.
    #[doc(hidden)]
    pub fn fail_next_rollback_for_test(&self) {
        self.fail_next_rollbacks.fetch_add(1, Ordering::AcqRel);
    }

    fn consume_injected_counter(
        counter: &AtomicUsize,
        message: &str,
    ) -> Result<(), GpuReservationError> {
        let mut current = counter.load(Ordering::Acquire);
        loop {
            if current == 0 {
                return Ok(());
            }
            match counter.compare_exchange_weak(
                current,
                current - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {
                    return Err(GpuReservationError::Storage(message.into()));
                }
                Err(observed) => current = observed,
            }
        }
    }

    fn consume_injected_release_failure(&self) -> Result<(), GpuReservationError> {
        Self::consume_injected_counter(
            &self.fail_next_releases,
            "injected GPU reservation release failure",
        )
    }

    fn consume_injected_pending_write_failure(&self) -> Result<(), GpuReservationError> {
        Self::consume_injected_counter(
            &self.fail_next_pending_writes,
            "injected GPU pending-release ledger write failure",
        )
    }

    fn consume_injected_rollback_failure(&self) -> Result<(), GpuReservationError> {
        Self::consume_injected_counter(
            &self.fail_next_rollbacks,
            "injected GPU handoff rollback storage failure",
        )
    }

    /// Durably record a `PendingHandoffRollback` recovery operation covering BOTH
    /// ends of a failed handoff rollback (`remove_target` AND `restore_records`).
    ///
    /// On disk write failure, retains the entry in `pending_handoff_rollbacks_mem`
    /// as best-effort in-process fallback and returns `Err(...)` so the caller can
    /// explicitly surface recovery status.
    pub fn record_handoff_rollback_recovery(
        &self,
        mut entry: PendingHandoffRollback,
    ) -> Result<bool, GpuReservationError> {
        if entry.recovery_id.trim().is_empty() {
            entry.recovery_id = uuid::Uuid::new_v4().simple().to_string();
        }
        let now = now_unix_ms();
        if entry.recorded_at_unix_ms == 0 {
            entry.recorded_at_unix_ms = now;
        }
        let entry_for_fallback = entry.clone();
        let write_result = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mem_snapshot: Vec<PendingHandoffRollback> = {
                    let mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.clone()
                };
                let merged_ids: Vec<String> = mem_snapshot
                    .iter()
                    .map(|e| e.recovery_id.clone())
                    .collect();
                self.consume_injected_pending_write_failure()?;
                for mem_entry in mem_snapshot {
                    upsert_pending_handoff_rollback(
                        &mut doc.pending_handoff_rollbacks,
                        mem_entry,
                    );
                }
                upsert_pending_handoff_rollback(&mut doc.pending_handoff_rollbacks, entry);
                doc.updated_at_unix_ms = now;
                Ok(((true, merged_ids), true))
            },
            |(persisted, merged_ids)| {
                if *persisted && !merged_ids.is_empty() {
                    let mut mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !merged_ids.iter().any(|id| id == &existing.recovery_id)
                    });
                }
            },
        );
        match write_result {
            Ok((persisted, _)) => Ok(persisted),
            Err(err) => {
                let mut mem = self
                    .pending_handoff_rollbacks_mem
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                upsert_pending_handoff_rollback(&mut mem, entry_for_fallback);
                Err(err)
            }
        }
    }

    /// Return all unreconciled `PendingHandoffRollback` recovery records from
    /// process-wide memory and the durable ledger.
    pub fn pending_handoff_rollbacks(&self) -> Vec<PendingHandoffRollback> {
        let mut out: Vec<PendingHandoffRollback> = {
            let mem = self
                .pending_handoff_rollbacks_mem
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            mem.clone()
        };
        if let Ok(disk_entries) =
            self.with_locked_doc(false, |doc| Ok((doc.pending_handoff_rollbacks.clone(), false)))
        {
            for entry in disk_entries {
                upsert_pending_handoff_rollback(&mut out, entry);
            }
        }
        out
    }

    /// Durably record a pending GPU release for all currently active leases
    /// held by `(owner_kind, owner_id)` (except `keep_reservation_id`), scoped
    /// strictly to their exact `reservation_id`s.
    ///
    /// Returns `Ok(true)` when the marker was durably written to the shared
    /// ledger, `Ok(false)` when the owner holds no matching active leases, or
    /// `Err(...)` when durable persistence failed (keeping exact targeted
    /// `reservation_id`s in `pending_releases_mem` as best-effort in-process
    /// fallback).
    pub fn mark_owner_release_pending(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        keep_reservation_id: Option<String>,
    ) -> Result<bool, GpuReservationError> {
        self.mark_owner_release_pending_inner(owner_kind, owner_id, Vec::new(), keep_reservation_id)
    }

    /// Durably record a pending GPU release for an explicit set of
    /// `reservation_ids` owned by `(owner_kind, owner_id)`.
    pub fn mark_reservations_release_pending(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        reservation_ids: Vec<String>,
        keep_reservation_id: Option<String>,
    ) -> Result<bool, GpuReservationError> {
        self.mark_owner_release_pending_inner(
            owner_kind,
            owner_id,
            reservation_ids,
            keep_reservation_id,
        )
    }

    /// Durably record a pending GPU release for an explicit set of
    /// `PendingReservationTarget`s captured during the FIRST failed release
    /// transaction. NEVER re-scans `doc.reservations` to add unseen leases.
    pub fn mark_targets_release_pending(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        targets: Vec<PendingReservationTarget>,
        keep_reservation_id: Option<String>,
    ) -> Result<bool, GpuReservationError> {
        let mut filtered_targets: Vec<PendingReservationTarget> = Vec::new();
        for target in targets {
            if target.reservation_id.trim().is_empty() {
                continue;
            }
            if keep_reservation_id.as_deref() == Some(target.reservation_id.as_str()) {
                continue;
            }
            if !filtered_targets.contains(&target) {
                filtered_targets.push(target);
            }
        }
        if filtered_targets.is_empty() {
            return Ok(false);
        }
        let now = now_unix_ms();
        let captured_entry: Mutex<Option<PendingOwnerRelease>> = Mutex::new(None);
        let write_result = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut matched_targets: Vec<PendingReservationTarget> = Vec::new();
                let mut active_matched_targets: Vec<PendingReservationTarget> = Vec::new();
                let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.clone()
                };
                for target in &filtered_targets {
                    let matches_active = doc.reservations.iter().any(|r| {
                        r.owner_kind == owner_kind
                            && r.owner_id == owner_id
                            && target.matches_record(r)
                    });
                    let matches_pending_rollback = doc
                        .pending_handoff_rollbacks
                        .iter()
                        .chain(mem_rb_snapshot.iter())
                        .any(|rb| {
                            rb.restore_records.iter().any(|r| {
                                r.owner_kind == owner_kind
                                    && r.owner_id == owner_id
                                    && target.matches_record(r)
                            })
                        });
                    if matches_active {
                        active_matched_targets.push(target.clone());
                    }
                    if matches_active || matches_pending_rollback {
                        matched_targets.push(target.clone());
                    }
                }
                if matched_targets.is_empty() {
                    return Ok(((false, Vec::new(), Vec::new()), false));
                }
                // Snapshot any prior unpersisted in-memory fallback entries for this
                // owner INSIDE the lock so they are durably merged alongside the new
                // targets instead of being silently dropped on commit.
                let mem_owner_entries: Vec<PendingOwnerRelease> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|e| e.owner_kind == owner_kind && e.owner_id == owner_id)
                        .cloned()
                        .collect()
                };
                let merged_mem_ids: Vec<String> = mem_owner_entries
                    .iter()
                    .map(|e| e.request_id.clone())
                    .collect();
                let persisted_mem_rb_ids: Vec<String> = mem_rb_snapshot
                    .iter()
                    .map(|e| e.recovery_id.clone())
                    .collect();
                let reservation_ids = matched_targets
                    .iter()
                    .map(|t| t.reservation_id.clone())
                    .collect();
                let entry = PendingOwnerRelease {
                    request_id: uuid::Uuid::new_v4().simple().to_string(),
                    owner_kind,
                    owner_id: owner_id.to_string(),
                    reservation_ids,
                    targets: matched_targets.clone(),
                    keep_reservation_id: keep_reservation_id.clone(),
                    requested_at_unix_ms: now,
                };
                *captured_entry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(entry.clone());
                self.consume_injected_pending_write_failure()?;
                // Durably flush any RAM-only pending handoff rollbacks onto disk AND
                // atomically prune the released owner's `restore_records` inside THIS
                // SAME commit so a second handle running `prune_satisfied_pending_releases`
                // can never discard a pending release while a RAM-only rollback survives!
                let mut changed = !persisted_mem_rb_ids.is_empty();
                for rb in mem_rb_snapshot {
                    upsert_pending_handoff_rollback(&mut doc.pending_handoff_rollbacks, rb);
                }
                let pruned_rollbacks = prune_pending_handoff_rollbacks_matching(
                    &mut doc.pending_handoff_rollbacks,
                    &doc.reservations,
                    |r| {
                        r.owner_kind == owner_kind
                            && r.owner_id == owner_id
                            && matched_targets.iter().any(|t| t.matches_record(r))
                    },
                );
                if pruned_rollbacks {
                    changed = true;
                }
                for mem_entry in mem_owner_entries {
                    if doc_has_record_matching_pending(doc, &[], &mem_entry) {
                        upsert_pending_release(&mut doc.pending_owner_releases, mem_entry);
                        changed = true;
                    }
                }
                let persisted_pending_release = if !active_matched_targets.is_empty() {
                    let active_ids = active_matched_targets
                        .iter()
                        .map(|t| t.reservation_id.clone())
                        .collect();
                    let active_entry = PendingOwnerRelease {
                        request_id: entry.request_id,
                        owner_kind,
                        owner_id: owner_id.to_string(),
                        reservation_ids: active_ids,
                        targets: active_matched_targets,
                        keep_reservation_id: keep_reservation_id.clone(),
                        requested_at_unix_ms: now,
                    };
                    upsert_pending_release(&mut doc.pending_owner_releases, active_entry);
                    changed = true;
                    true
                } else {
                    false
                };
                if changed {
                    doc.updated_at_unix_ms = now;
                }
                Ok((
                    (persisted_pending_release, merged_mem_ids, persisted_mem_rb_ids),
                    changed,
                ))
            },
            |(persisted, merged_mem_ids, persisted_mem_rb_ids)| {
                if !persisted_mem_rb_ids.is_empty() {
                    let mut mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.retain(|existing| {
                        !persisted_mem_rb_ids
                            .iter()
                            .any(|id| id == &existing.recovery_id)
                    });
                }
                if *persisted && !merged_mem_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !merged_mem_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
            },
        );
        match write_result {
            Ok((persisted, _, _)) => Ok(persisted),
            Err(err) => {
                let fallback_entry = captured_entry
                    .into_inner()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .unwrap_or_else(|| {
                        let reservation_ids = filtered_targets
                            .iter()
                            .map(|t| t.reservation_id.clone())
                            .collect();
                        PendingOwnerRelease {
                            request_id: uuid::Uuid::new_v4().simple().to_string(),
                            owner_kind,
                            owner_id: owner_id.to_string(),
                            reservation_ids,
                            targets: filtered_targets,
                            keep_reservation_id,
                            requested_at_unix_ms: now,
                        }
                    });
                let mut mem = self
                    .pending_releases_mem
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                upsert_pending_release(&mut mem, fallback_entry);
                Err(err)
            }
        }
    }

    fn mark_owner_release_pending_inner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        explicit_reservation_ids: Vec<String>,
        keep_reservation_id: Option<String>,
    ) -> Result<bool, GpuReservationError> {
        let mut fallback_ids = Vec::new();
        for id in explicit_reservation_ids {
            if keep_reservation_id.as_deref() == Some(id.as_str()) {
                continue;
            }
            if !id.trim().is_empty() && !fallback_ids.contains(&id) {
                fallback_ids.push(id);
            }
        }
        let now = now_unix_ms();
        let captured_entry: Mutex<Option<PendingOwnerRelease>> = Mutex::new(None);
        let write_result = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut matched_targets: Vec<PendingReservationTarget> = Vec::new();
                if !fallback_ids.is_empty() {
                    for id in &fallback_ids {
                        if let Some(rec) = doc.reservations.iter().find(|r| {
                            r.owner_kind == owner_kind
                                && r.owner_id == owner_id
                                && r.reservation_id == *id
                        }) {
                            let target = PendingReservationTarget::from_record(rec);
                            if !matched_targets.contains(&target) {
                                matched_targets.push(target);
                            }
                        }
                    }
                } else {
                    for r in &doc.reservations {
                        if r.owner_kind == owner_kind
                            && r.owner_id == owner_id
                            && keep_reservation_id.as_deref() != Some(r.reservation_id.as_str())
                        {
                            let target = PendingReservationTarget::from_record(r);
                            if !matched_targets.contains(&target) {
                                matched_targets.push(target);
                            }
                        }
                    }
                }
                if matched_targets.is_empty() {
                    return Ok(((false, Vec::new()), false));
                }
                let mem_owner_entries: Vec<PendingOwnerRelease> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|e| e.owner_kind == owner_kind && e.owner_id == owner_id)
                        .cloned()
                        .collect()
                };
                let merged_mem_ids: Vec<String> = mem_owner_entries
                    .iter()
                    .map(|e| e.request_id.clone())
                    .collect();
                let target_ids = matched_targets
                    .iter()
                    .map(|t| t.reservation_id.clone())
                    .collect();
                let entry = PendingOwnerRelease {
                    request_id: uuid::Uuid::new_v4().simple().to_string(),
                    owner_kind,
                    owner_id: owner_id.to_string(),
                    reservation_ids: target_ids,
                    targets: matched_targets,
                    keep_reservation_id: keep_reservation_id.clone(),
                    requested_at_unix_ms: now,
                };
                *captured_entry
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(entry.clone());
                self.consume_injected_pending_write_failure()?;
                for mem_entry in mem_owner_entries {
                    if doc
                        .reservations
                        .iter()
                        .any(|r| reservation_matches_pending(r, &mem_entry))
                    {
                        upsert_pending_release(&mut doc.pending_owner_releases, mem_entry);
                    }
                }
                upsert_pending_release(&mut doc.pending_owner_releases, entry);
                doc.updated_at_unix_ms = now;
                Ok(((true, merged_mem_ids), true))
            },
            |(persisted, merged_mem_ids)| {
                if *persisted && !merged_mem_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !merged_mem_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
            },
        );
        match write_result {
            Ok((persisted, _)) => Ok(persisted),
            Err(err) => {
                // Durable write failed: retain exact `reservation_ids` in
                // process-wide memory as best-effort fallback and surface Err
                // so callers preserve session state for retry.
                let fallback_entry = captured_entry
                    .into_inner()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .or_else(|| {
                        (!fallback_ids.is_empty()).then(|| PendingOwnerRelease {
                            request_id: uuid::Uuid::new_v4().simple().to_string(),
                            owner_kind,
                            owner_id: owner_id.to_string(),
                            reservation_ids: fallback_ids,
                            targets: Vec::new(),
                            keep_reservation_id,
                            requested_at_unix_ms: now,
                        })
                    });
                if let Some(entry) = fallback_entry {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    upsert_pending_release(&mut mem, entry);
                }
                Err(err)
            }
        }
    }

    /// Return any unreconciled pending owner release for `(owner_kind, owner_id)`
    /// from process-wide memory or the durable ledger.
    pub fn pending_owner_release(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Option<PendingOwnerRelease> {
        self.try_pending_owner_release(owner_kind, owner_id)
            .ok()
            .flatten()
    }

    /// A failed observation cannot authorize a session renewal.
    pub fn try_pending_owner_release(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<Option<PendingOwnerRelease>, GpuReservationError> {
        {
            let mem = self
                .pending_releases_mem
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(found) = mem
                .iter()
                .find(|e| e.owner_kind == owner_kind && e.owner_id == owner_id)
            {
                return Ok(Some(found.clone()));
            }
        }
        self.with_locked_doc(false, |doc| {
            let found = doc
                .pending_owner_releases
                .iter()
                .find(|e| e.owner_kind == owner_kind && e.owner_id == owner_id)
                .cloned();
            Ok((found, false))
        })
    }

    /// The session may be either end of a failed handoff. Inspect both queues
    /// and the durable document together, propagating any read/lock failure.
    pub fn try_has_pending_owner_recovery(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
    ) -> Result<bool, GpuReservationError> {
        let eligible = |generation: Option<&str>, instance: Option<&str>| {
            generation.is_none_or(|value| scope.owner_generation == Some(value))
                && instance.is_none_or(|value| scope.api_instance_id == Some(value))
        };
        self.with_locked_doc(false, |doc| {
            let release = {
                let pending = self
                    .pending_releases_mem
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                doc.pending_owner_releases
                    .iter()
                    .chain(pending.iter())
                    .any(|p| p.owner_kind == owner_kind && p.owner_id == owner_id)
            };
            let rollback = self.any_pending_handoff(doc, |rb| {
                if rb.owner_kind == owner_kind && rb.new_owner_id == owner_id {
                    // A legacy predecessor must not let an old request trigger
                    // rollback of a different generation of the same session.
                    return eligible(
                        rb.remove_target.owner_generation.as_deref(),
                        rb.remove_target.api_instance_id.as_deref(),
                    );
                }
                rb.restore_records.iter().any(|r| {
                    r.owner_kind == owner_kind
                        && r.owner_id == owner_id
                        && eligible(r.owner_generation.as_deref(), r.api_instance_id.as_deref())
                })
            });
            Ok((release || rollback, false))
        })
    }

    /// Check whether `(owner_kind, owner_id)` currently has an unreconciled
    /// pending owner release in memory or in the durable ledger.
    pub fn has_pending_owner_release(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> bool {
        self.pending_owner_release(owner_kind, owner_id).is_some()
    }

    /// Execute and clear all pending owner releases and pending handoff rollback
    /// recovery operations recorded in memory or on disk. No-op (without writing
    /// or consuming fault injection) when no pending operations exist.
    pub fn reconcile_pending_releases(&self) -> Result<usize, GpuReservationError> {
        self.reconcile_pending_inner(None)
    }

    /// A session GET may have its own cleanup to apply in the same journal
    /// as a different generation's handoff. Do not trigger that rollback and
    /// then mistakenly adopt its restored legacy lease in this request.
    pub fn reconcile_session_releases(
        &self,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
    ) -> Result<usize, GpuReservationError> {
        if owner_id.is_empty() || !scope.is_scoped() {
            return Err(GpuReservationError::Invalid("missing session recovery scope".into()));
        }
        self.reconcile_pending_inner(Some((owner_id, scope)))
    }

    fn reconcile_pending_inner(
        &self,
        session: Option<(&str, OwnerReleaseScope<'_>)>,
    ) -> Result<usize, GpuReservationError> {
        let mem_has_entries = {
            let mem = self
                .pending_releases_mem
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            !mem.is_empty()
        };
        let mem_has_rollbacks = {
            let mem = self
                .pending_handoff_rollbacks_mem
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            !mem.is_empty()
        };
        if !mem_has_entries && !mem_has_rollbacks {
            let has_persisted = self.with_locked_doc_inner(false, true, |doc| {
                Ok((
                    !doc.pending_owner_releases.is_empty()
                        || !doc.pending_handoff_rollbacks.is_empty(),
                    false,
                ))
            }, |_| {})?;
            if !has_persisted {
                return Ok(0);
            }
        }

        let now = now_unix_ms();
        let (removed, _applied_ids, _applied_rollback_ids) = self.with_locked_doc_with_commit(
            true,
            |doc| {
                // Snapshot in-memory fallback queues strictly INSIDE the exclusive
                // backing lock so concurrent reconcile + reserve calls can never
                // replay a stale pending entry over a newly committed lease.
                let mem_snapshot: Vec<PendingOwnerRelease> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.clone()
                };
                let mem_rollback_snapshot: Vec<PendingHandoffRollback> = {
                    let mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.clone()
                };
                if let Some((owner_id, scope)) = session {
                    let foreign = |generation: Option<&str>, instance: Option<&str>| {
                        generation.is_some_and(|g| scope.owner_generation != Some(g))
                            || instance.is_some_and(|i| scope.api_instance_id != Some(i))
                    };
                    let conflict = doc.pending_handoff_rollbacks.iter()
                        .chain(mem_rollback_snapshot.iter()).any(|rb| {
                            if rb.owner_kind == GpuReservationOwnerKind::Session
                                && rb.new_owner_id == owner_id
                            {
                                return foreign(rb.remove_target.owner_generation.as_deref(),
                                    rb.remove_target.api_instance_id.as_deref());
                            }
                            rb.restore_records.iter().any(|r| {
                                r.owner_kind == GpuReservationOwnerKind::Session
                                    && r.owner_id == owner_id
                                    && foreign(r.owner_generation.as_deref(), r.api_instance_id.as_deref())
                            })
                        });
                    if conflict {
                        return Err(GpuReservationError::Storage(
                            "GPU handoff recovery belongs to another session generation".into(),
                        ));
                    }
                }
                let had_persisted_pending = !doc.pending_owner_releases.is_empty();
                let had_persisted_rollbacks = !doc.pending_handoff_rollbacks.is_empty();
                if mem_snapshot.is_empty()
                    && !had_persisted_pending
                    && mem_rollback_snapshot.is_empty()
                    && !had_persisted_rollbacks
                {
                    return Ok(((0, Vec::new(), Vec::new()), false));
                }
                self.consume_injected_release_failure()?;
                let mut changed = prune_stale_records(doc, now);
                let applied_ids: Vec<String> = mem_snapshot
                    .iter()
                    .map(|entry| entry.request_id.clone())
                    .collect();
                for entry in mem_snapshot {
                    upsert_pending_release(&mut doc.pending_owner_releases, entry);
                }
                let applied_rollback_ids: Vec<String> = mem_rollback_snapshot
                    .iter()
                    .map(|entry| entry.recovery_id.clone())
                    .collect();
                for entry in mem_rollback_snapshot {
                    upsert_pending_handoff_rollback(&mut doc.pending_handoff_rollbacks, entry);
                }
                // Apply handoff rollbacks FIRST, then explicit owner releases SECOND so
                // an explicit `PendingOwnerRelease` for `R_old` ALWAYS wins over an
                // earlier `PendingHandoffRollback` and never resurrects a released lease.
                let (removed_rollbacks, applied_rollback) = apply_pending_handoff_rollbacks(doc, now);
                let (removed_releases, _applied_rel) = apply_pending_owner_releases(doc, now);
                let removed = removed_releases.saturating_add(removed_rollbacks);
                // A RAM-only rollback can restore a predecessor after another
                // process has already removed the aborted lease (removed == 0).
                changed |= applied_rollback || removed > 0 || had_persisted_pending;
                Ok(((removed, applied_ids, applied_rollback_ids), changed))
            },
            |(_removed, applied_ids, applied_rollback_ids)| {
                if !applied_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !applied_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !applied_rollback_ids.is_empty() {
                    let mut mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !applied_rollback_ids
                            .iter()
                            .any(|id| id == &existing.recovery_id)
                    });
                }
            },
        )?;
        Ok(removed)
    }

    /// Resolve the default registry path from Fullmag's environment hierarchy:
    /// 1. `FULLMAG_GPU_RESERVATIONS_PATH`
    /// 2. `FULLMAG_STATE_ROOT/runtime/gpu-reservations.v1.json` (Docker DEV shared state)
    /// 3. `FULLMAG_PROJECT_STORAGE_ROOT/runtime/gpu-reservations.v1.json`
    /// 4. `FULLMAG_RUNTIME_ROOT/gpu-reservations.v1.json`
    /// 5. Fallback temp path `<temp_dir>/fullmag-gpu-reservations.v1.json`
    pub fn open_default() -> Self {
        if let Some(explicit) = std::env::var_os("FULLMAG_GPU_RESERVATIONS_PATH") {
            if !explicit.is_empty() {
                return Self::open(PathBuf::from(explicit));
            }
        }
        for env_key in ["FULLMAG_STATE_ROOT", "FULLMAG_PROJECT_STORAGE_ROOT"] {
            if let Some(root) = std::env::var_os(env_key) {
                if !root.is_empty() {
                    return Self::open(
                        PathBuf::from(root)
                            .join("runtime")
                            .join("gpu-reservations.v1.json"),
                    );
                }
            }
        }
        if let Some(runtime_root) = std::env::var_os("FULLMAG_RUNTIME_ROOT") {
            if !runtime_root.is_empty() {
                return Self::open(PathBuf::from(runtime_root).join("gpu-reservations.v1.json"));
            }
        }
        Self::open(std::env::temp_dir().join("fullmag-gpu-reservations.v1.json"))
    }

    pub fn path(&self) -> Option<&Path> {
        match &self.backing {
            RegistryBacking::File(path) => Some(path.as_path()),
            RegistryBacking::Memory(_) => None,
        }
    }

    /// Observe the owner's active leases and pending releases in one snapshot.
    /// Filter stale leases in the local copy only. Status polling must not write
    /// the ledger, complete pending releases, or refresh heartbeats.
    pub fn observe_active_for_owner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
        self.with_locked_doc(false, |doc| {
            prune_stale_records(doc, now_unix_ms());
            let active = doc
                .reservations
                .iter()
                .filter(|r| r.owner_kind == owner_kind && r.owner_id == owner_id)
                .filter(|r| !self.handoff_pending_for_record(doc, r))
                .filter(|r| !self.release_pending_for_record(doc, r))
                .cloned()
                .collect();
            Ok((active, false))
        })
    }

    fn release_pending_for_record(
        &self,
        doc: &GpuReservationLedgerDoc,
        record: &GpuReservationRecord,
    ) -> bool {
        let pending = self
            .pending_releases_mem
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        doc.pending_owner_releases
            .iter()
            .chain(pending.iter())
            .any(|release| reservation_matches_pending(record, release))
    }

    fn any_pending_handoff(
        &self,
        doc: &GpuReservationLedgerDoc,
        matches: impl FnMut(&PendingHandoffRollback) -> bool,
    ) -> bool {
        let rollbacks = self
            .pending_handoff_rollbacks_mem
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        doc.pending_handoff_rollbacks
            .iter()
            .chain(rollbacks.iter())
            .any(matches)
    }

    fn handoff_pending_for_record(
        &self,
        doc: &GpuReservationLedgerDoc,
        record: &GpuReservationRecord,
    ) -> bool {
        self.any_pending_handoff(doc, |rb| {
            (rb.owner_kind == record.owner_kind
                && rb.new_owner_id == record.owner_id
                && rb.remove_target.matches_record(record))
                || rb.restore_records.iter().any(|prior| {
                    prior.owner_kind == record.owner_kind && prior.owner_id == record.owner_id
                        && PendingReservationTarget::from_record(prior).matches_record(record)
                })
        })
    }

    /// List all currently active (non-expired, live-owner) reservations.
    pub fn list_active(&self) -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
        let now = now_unix_ms();
        self.with_locked_doc(false, |doc| {
            let changed = prune_stale_records(doc, now);
            Ok((doc.reservations.clone(), changed))
        })
    }

    /// List all active reservations owned by `(owner_kind, owner_id)`.
    pub fn list_active_for_owner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
        let active = self.list_active()?;
        Ok(active
            .into_iter()
            .filter(|r| r.owner_kind == owner_kind && r.owner_id == owner_id)
            .collect())
    }

    /// List all active reservations owned by `(owner_kind, owner_id)` matching `scope`.
    pub fn list_active_for_owner_in_scope(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
    ) -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
        let active = self.list_active()?;
        Ok(active
            .into_iter()
            .filter(|r| {
                r.owner_kind == owner_kind
                    && r.owner_id == owner_id
                    && record_matches_owner_scope(r, scope)
            })
            .collect())
    }

    /// Find the active reservation owned by `(owner_kind, owner_id)`.
    pub fn find_for_owner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<Option<GpuReservationRecord>, GpuReservationError> {
        Ok(self
            .list_active_for_owner(owner_kind, owner_id)?
            .into_iter()
            .next())
    }

    /// Acquire or renew an exclusive GPU reservation.
    pub fn reserve(
        &self,
        request: GpuReservationRequest,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.reserve_with_owner_handoff(request, None)
    }

    /// Acquire or renew an exclusive GPU reservation, explicitly authorizing
    /// cross-generation / cross-instance replacement of `expected_prior_reservation`
    /// when its exact `(reservation_id, owner_generation, api_instance_id)` matches.
    pub fn reserve_replacing_prior(
        &self,
        request: GpuReservationRequest,
        expected_prior_reservation: Option<&PendingReservationTarget>,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.reserve_with_scoped_owner_handoff_detailed(request, None, expected_prior_reservation)
            .map(|outcome| outcome.record)
    }

    /// Atomically acquire or renew an exclusive GPU reservation while optionally
    /// handing off any reservation held by `replaced_owner` in one locked transaction.
    ///
    /// If validation or conflict checks fail, `replaced_owner`'s existing reservation
    /// is left completely untouched (preserving its exact `reservation_id` and timestamps).
    pub fn reserve_with_owner_handoff(
        &self,
        request: GpuReservationRequest,
        replaced_owner: Option<(GpuReservationOwnerKind, &str)>,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.reserve_with_owner_handoff_detailed(request, replaced_owner)
            .map(|outcome| outcome.record)
    }

    /// Detailed variant of [`Self::reserve_with_owner_handoff`] that also returns
    /// the exact `replaced_records` removed from `replaced_owner` so callers can
    /// perform atomic rollback via [`Self::rollback_owner_handoff`] if a
    /// subsequent step fails.
    pub fn reserve_with_owner_handoff_detailed(
        &self,
        request: GpuReservationRequest,
        replaced_owner: Option<(GpuReservationOwnerKind, &str)>,
    ) -> Result<GpuReservationHandoffOutcome, GpuReservationError> {
        self.reserve_with_scoped_owner_handoff_detailed(
            request,
            replaced_owner.map(|(kind, id)| (kind, id, OwnerReleaseScope::default())),
            None,
        )
    }

    /// Scoped atomic acquisition / handoff verifying full lease identity under
    /// the ledger lock:
    /// - `replaced_owner` only matches records whose `(owner_kind, owner_id)` AND
    ///   `OwnerReleaseScope` (`owner_generation` / `api_instance_id`) match.
    /// - A cross-generation / cross-instance takeover of an existing lease for the
    ///   same `(owner_kind, owner_id)` on `gpu_uuid` is ONLY permitted when
    ///   `expected_prior_reservation` matches the exact existing record; otherwise
    ///   [`GpuReservationError::Conflict`] is returned without mutating the ledger.
    /// - When `request.replace_owner_reservations` is true, only leases belonging
    ///   to `request`'s own generation/instance (or `expected_prior_reservation`)
    ///   are replaced; leases of any other generation are untouched.
    pub fn reserve_with_scoped_owner_handoff_detailed(
        &self,
        request: GpuReservationRequest,
        replaced_owner: Option<(GpuReservationOwnerKind, &str, OwnerReleaseScope<'_>)>,
        expected_prior_reservation: Option<&PendingReservationTarget>,
    ) -> Result<GpuReservationHandoffOutcome, GpuReservationError> {
        self.reserve_with_scoped_owner_handoff_detailed_with_extra(
            request,
            replaced_owner,
            None,
            expected_prior_reservation,
        )
    }

    /// Variant of [`Self::reserve_with_scoped_owner_handoff_detailed`] that also
    /// hands off one exact adopted legacy `replaced_extra_target` belonging to
    /// `replaced_owner` inside the same locked transaction (without widening the
    /// scope to any other generation or API instance).
    pub fn reserve_with_scoped_owner_handoff_detailed_with_extra(
        &self,
        request: GpuReservationRequest,
        replaced_owner: Option<(GpuReservationOwnerKind, &str, OwnerReleaseScope<'_>)>,
        replaced_extra_target: Option<&PendingReservationTarget>,
        expected_prior_reservation: Option<&PendingReservationTarget>,
    ) -> Result<GpuReservationHandoffOutcome, GpuReservationError> {
        self.reserve_inner(
            request,
            replaced_owner,
            replaced_extra_target,
            expected_prior_reservation,
            false,
        )
        .map(|(outcome, _)| outcome)
    }

    /// Acquire a new lease normally, but defer an in-place session renewal
    /// until scene validation and publication succeed. Only the locked
    /// transaction can tell which path applies to this request.
    pub fn reserve_for_session_scene(
        &self,
        request: GpuReservationRequest,
        expected_prior_reservation: Option<&PendingReservationTarget>,
    ) -> Result<(GpuReservationHandoffOutcome, Option<DeferredSessionRenewal>), GpuReservationError> {
        if request.owner_kind != GpuReservationOwnerKind::Session
            || request.replace_owner_reservations
        {
            return Err(GpuReservationError::Invalid(
                "scene acquisition must preserve prior session leases".into(),
            ));
        }
        self.reserve_inner(request, None, None, expected_prior_reservation, true)
    }

    /// Change the exact still-active record observed before scene publication.
    /// A concurrent heartbeat can change the deadline without changing the ID.
    pub fn commit_session_renewal(
        &self,
        renewal: DeferredSessionRenewal,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.with_locked_doc(true, |doc| {
            let now = now_unix_ms();
            prune_stale_records(doc, now);
            let prior = &renewal.observed;
            if self.handoff_pending_for_record(doc, prior)
                || self.release_pending_for_record(doc, prior)
            {
                // The observer omits a pending lease from the active set.
                // This is a changed reservation, not an I/O failure.
                return Err(GpuReservationError::NotFound {
                    reservation_id: prior.reservation_id.clone(),
                });
            }
            let mut matching = doc
                .reservations
                .iter_mut()
                .filter(|r| r.gpu_uuid == prior.gpu_uuid);
            let Some(current) = matching.next() else {
                return Err(GpuReservationError::NotFound {
                    reservation_id: prior.reservation_id.clone(),
                });
            };
            if &*current != prior || matching.next().is_some() {
                return Err(GpuReservationError::Conflict {
                    gpu_uuid: prior.gpu_uuid.clone(),
                    held_by: Box::new(current.clone()),
                });
            }
            renew_in_place(current, &renewal.request, now, renewal.ttl_ms);
            doc.updated_at_unix_ms = now;
            Ok((current.clone(), true))
        })
    }

    fn reserve_inner(
        &self,
        request: GpuReservationRequest,
        replaced_owner: Option<(GpuReservationOwnerKind, &str, OwnerReleaseScope<'_>)>,
        replaced_extra_target: Option<&PendingReservationTarget>,
        expected_prior_reservation: Option<&PendingReservationTarget>,
        defer_session_renewal: bool,
    ) -> Result<(GpuReservationHandoffOutcome, Option<DeferredSessionRenewal>), GpuReservationError> {
        let gpu_uuid = normalize_gpu_uuid(&request.gpu_uuid)
            .ok_or_else(|| GpuReservationError::Invalid(format!("invalid GPU UUID '{}'", request.gpu_uuid)))?;
        if request.owner_id.trim().is_empty() {
            return Err(GpuReservationError::Invalid(
                "owner_id must not be empty".into(),
            ));
        }
        let default_ttl = match request.owner_kind {
            GpuReservationOwnerKind::Session => DEFAULT_SESSION_RESERVATION_TTL_MS,
            GpuReservationOwnerKind::ComputeRun | GpuReservationOwnerKind::PythonScript => {
                DEFAULT_COMPUTE_RESERVATION_TTL_MS
            }
        };
        let ttl_ms = request
            .ttl_ms
            .unwrap_or(default_ttl)
            .clamp(5_000, MAX_GPU_RESERVATION_TTL_MS);
        let mut deferred = None;

        // Reconcile any durable pending releases / rollbacks and acquire/renew the
        // new lease inside ONE atomic locked transaction so a concurrent reconciler
        // can never race against or wipe a freshly committed lease.
        let (outcome, _applied_ids, _applied_rollback_ids) = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let now = now_unix_ms();
                let mem_snapshot: Vec<PendingOwnerRelease> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.clone()
                };
                let mem_rollback_snapshot: Vec<PendingHandoffRollback> = {
                    let mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.clone()
                };
                let has_pending = !mem_snapshot.is_empty()
                    || !doc.pending_owner_releases.is_empty()
                    || !mem_rollback_snapshot.is_empty()
                    || !doc.pending_handoff_rollbacks.is_empty();
                let (applied_ids, applied_rollback_ids) = if has_pending {
                    self.consume_injected_release_failure()?;
                    let ids: Vec<String> = mem_snapshot
                        .iter()
                        .map(|entry| entry.request_id.clone())
                        .collect();
                    for entry in mem_snapshot {
                        upsert_pending_release(&mut doc.pending_owner_releases, entry);
                    }
                    let rb_ids: Vec<String> = mem_rollback_snapshot
                        .iter()
                        .map(|entry| entry.recovery_id.clone())
                        .collect();
                    for entry in mem_rollback_snapshot {
                        upsert_pending_handoff_rollback(
                            &mut doc.pending_handoff_rollbacks,
                            entry,
                        );
                    }
                    let _ = apply_pending_handoff_rollbacks(doc, now);
                    let _ = apply_pending_owner_releases(doc, now);
                    (ids, rb_ids)
                } else {
                    (Vec::new(), Vec::new())
                };
                let pruned = prune_stale_records(doc, now);

                let req_gen = effective_owner_generation(
                    request.owner_generation.as_deref(),
                    request.api_instance_id.as_deref(),
                );
                let is_same_caller_generation = |r: &GpuReservationRecord| {
                    r.owner_kind == request.owner_kind
                        && r.owner_id == request.owner_id
                        && r.api_instance_id == request.api_instance_id
                        && effective_owner_generation(
                            r.owner_generation.as_deref(),
                            r.api_instance_id.as_deref(),
                        ) == req_gen
                };
                let is_replaced_owner = |r: &GpuReservationRecord| {
                    replaced_owner.is_some_and(|(kind, id, scope)| {
                        r.owner_kind == kind
                            && r.owner_id == id
                            && (record_matches_owner_scope(r, scope)
                                || replaced_extra_target
                                    .is_some_and(|target| target.matches_record(r)))
                    })
                };
                let is_expected_prior = |r: &GpuReservationRecord| {
                    expected_prior_reservation.is_some_and(|expected| {
                        r.owner_kind == request.owner_kind
                            && r.owner_id == request.owner_id
                            && expected.matches_record(r)
                    })
                };

                // Check for conflict with ANY lease on `gpu_uuid` that does NOT belong
                // to the caller's own generation, the verified scoped `replaced_owner`,
                // or the explicitly expected prior reservation record.
                if let Some(existing) = doc.reservations.iter().find(|r| {
                    r.gpu_uuid == gpu_uuid
                        && !is_same_caller_generation(r)
                        && !is_replaced_owner(r)
                        && !is_expected_prior(r)
                }) {
                    return Err(GpuReservationError::Conflict {
                        gpu_uuid: gpu_uuid.clone(),
                        held_by: Box::new(existing.clone()),
                    });
                }

                // Renew in place ONLY when the existing reservation belongs to the
                // SAME `(gpu_uuid, owner_kind, owner_id)` AND the SAME
                // `api_instance_id` AND the SAME effective `owner_generation`.
                if let Some(idx) = doc
                    .reservations
                    .iter()
                    .position(|r| r.gpu_uuid == gpu_uuid && is_same_caller_generation(r))
                {
                    if defer_session_renewal {
                        let record = doc.reservations[idx].clone();
                        deferred = Some(DeferredSessionRenewal {
                            observed: record.clone(),
                            request: request.clone(),
                            ttl_ms,
                        });
                        return Ok((
                            (
                                GpuReservationHandoffOutcome {
                                    record,
                                    replaced_records: Vec::new(),
                                },
                                applied_ids,
                                applied_rollback_ids,
                            ),
                            has_pending || pruned,
                        ));
                    }
                    let renewed = {
                        let existing = &mut doc.reservations[idx];
                        renew_in_place(existing, &request, now, ttl_ms);
                        existing.clone()
                    };
                    let mut replaced_records = Vec::new();
                    if replaced_owner.is_some() {
                        doc.reservations.retain(|r| {
                            if r.reservation_id != renewed.reservation_id && is_replaced_owner(r) {
                                replaced_records.push(r.clone());
                                false
                            } else {
                                true
                            }
                        });
                    }
                    prune_satisfied_pending_releases(doc, &[]);
                    doc.updated_at_unix_ms = now;
                    return Ok((
                        (
                            GpuReservationHandoffOutcome {
                                record: renewed,
                                replaced_records,
                            },
                            applied_ids,
                            applied_rollback_ids,
                        ),
                        true,
                    ));
                }

                let mut replaced_records = Vec::new();
                if replaced_owner.is_some() {
                    doc.reservations.retain(|r| {
                        if is_replaced_owner(r) {
                            replaced_records.push(r.clone());
                            false
                        } else {
                            true
                        }
                    });
                }
                if request.replace_owner_reservations {
                    doc.reservations.retain(|r| {
                        if is_same_caller_generation(r) || is_expected_prior(r) {
                            if !replaced_records
                                .iter()
                                .any(|existing| existing.reservation_id == r.reservation_id)
                            {
                                replaced_records.push(r.clone());
                            }
                            false
                        } else {
                            true
                        }
                    });
                } else {
                    // Cross-generation replacement of an explicitly expected prior
                    // lease on the SAME GPU: remove ONLY the exact expected record
                    // and record it in `replaced_records` for transactional rollback.
                    doc.reservations.retain(|r| {
                        if r.gpu_uuid == gpu_uuid && is_expected_prior(r) {
                            if !replaced_records
                                .iter()
                                .any(|existing| existing.reservation_id == r.reservation_id)
                            {
                                replaced_records.push(r.clone());
                            }
                            false
                        } else {
                            true
                        }
                    });
                }

                let record = GpuReservationRecord {
                    reservation_id: format!("gpu-res-{}", uuid::Uuid::new_v4().simple()),
                    gpu_uuid: gpu_uuid.clone(),
                    gpu_name: request.gpu_name.clone(),
                    gpu_ordinal_hint: request.gpu_ordinal_hint,
                    owner_kind: request.owner_kind,
                    owner_id: request.owner_id.clone(),
                    owner_label: if request.owner_label.trim().is_empty() {
                        request.owner_id.clone()
                    } else {
                        request.owner_label.clone()
                    },
                    api_instance_id: request.api_instance_id.clone(),
                    owner_generation: request.owner_generation.clone(),
                    host_pid: Some(std::process::id()),
                    boot_id: current_boot_id(),
                    pid_namespace_id: current_pid_namespace_id(),
                    created_at_unix_ms: now,
                    heartbeat_at_unix_ms: now,
                    expires_at_unix_ms: now.saturating_add(ttl_ms),
                };
                doc.reservations.push(record.clone());
                prune_satisfied_pending_releases(doc, &[]);
                doc.updated_at_unix_ms = now;
                Ok((
                    (
                        GpuReservationHandoffOutcome {
                            record,
                            replaced_records,
                        },
                        applied_ids,
                        applied_rollback_ids,
                    ),
                    true,
                ))
            },
            |(_outcome, applied_ids, applied_rollback_ids)| {
                if !applied_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !applied_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !applied_rollback_ids.is_empty() {
                    let mut mem = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !applied_rollback_ids
                            .iter()
                            .any(|id| id == &existing.recovery_id)
                    });
                }
            },
        )?;
        Ok((outcome, deferred))
    }

    /// Atomically roll back a completed owner handoff in ONE locked transaction:
    /// ALWAYS removes `new_reservation_id` (owned by `new_owner_id`) and restores
    /// every non-conflicting record from `previous_records` verbatim with its
    /// original `reservation_id` and timestamps.
    ///
    /// Full-identity conflict check: if ANY other lease already holds `prev.gpu_uuid`
    /// — including the SAME `owner_id` in a different generation or instance —
    /// `new_reservation_id` is STILL removed and committed so the aborted new
    /// session never leaks its GPU, the newer GPU owner is preserved without
    /// duplicate or overwrite, and [`GpuReservationError::Conflict`] is returned.
    pub fn rollback_owner_handoff(
        &self,
        new_reservation_id: &str,
        new_owner_id: &str,
        previous_records: Vec<GpuReservationRecord>,
    ) -> Result<(), GpuReservationError> {
        self.rollback_owner_handoff_inner(
            None,
            new_reservation_id,
            None,
            new_owner_id,
            previous_records,
        )
    }

    /// Full-identity variant of [`Self::rollback_owner_handoff`] that matches
    /// the newly acquired lease by exact `(reservation_id, owner_generation,
    /// api_instance_id)` in addition to `(owner_kind, owner_id)`.
    pub fn rollback_owner_handoff_target(
        &self,
        new_target: &PendingReservationTarget,
        new_owner_kind: GpuReservationOwnerKind,
        new_owner_id: &str,
        previous_records: Vec<GpuReservationRecord>,
    ) -> Result<(), GpuReservationError> {
        self.rollback_owner_handoff_inner(
            Some(new_target),
            &new_target.reservation_id,
            Some(new_owner_kind),
            new_owner_id,
            previous_records,
        )
    }

    fn rollback_owner_handoff_inner(
        &self,
        new_target: Option<&PendingReservationTarget>,
        new_reservation_id: &str,
        new_owner_kind: Option<GpuReservationOwnerKind>,
        new_owner_id: &str,
        previous_records: Vec<GpuReservationRecord>,
    ) -> Result<(), GpuReservationError> {
        let now = now_unix_ms();
        let conflict = self.with_locked_doc(true, |doc| {
            self.consume_injected_rollback_failure()?;
            prune_stale_records(doc, now);
            doc.reservations.retain(|r| {
                let kind_ok = new_owner_kind.map_or(true, |k| r.owner_kind == k);
                let identity_ok = match new_target {
                    Some(target) => target.matches_record(r),
                    None => r.reservation_id == new_reservation_id,
                };
                !(kind_ok && r.owner_id == new_owner_id && identity_ok)
            });
            let mut first_conflict: Option<GpuReservationError> = None;
            for prev in previous_records {
                let prev_target = PendingReservationTarget::from_record(&prev);
                if let Some(existing) = doc
                    .reservations
                    .iter()
                    .find(|r| r.gpu_uuid == prev.gpu_uuid && !prev_target.matches_record(r))
                {
                    if first_conflict.is_none() {
                        first_conflict = Some(GpuReservationError::Conflict {
                            gpu_uuid: prev.gpu_uuid.clone(),
                            held_by: Box::new(existing.clone()),
                        });
                    }
                    continue;
                }
                doc.reservations
                    .retain(|r| !prev_target.matches_record(r));
                doc.reservations.push(prev);
            }
            let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                let mem_rb = self
                    .pending_handoff_rollbacks_mem
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                mem_rb.clone()
            };
            prune_satisfied_pending_releases(doc, &mem_rb_snapshot);
            doc.updated_at_unix_ms = now;
            Ok((first_conflict, true))
        })?;
        match conflict {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Atomically restore an exact prior reservation record (for transactional rollback
    /// when a follow-up scene commit fails), optionally replacing ONLY `replaced_target`.
    ///
    /// Full-identity CAS: returns [`GpuReservationError::Conflict`] without mutating
    /// the ledger if ANY other lease (including the SAME `owner_id` in another
    /// generation/instance) holds `record.gpu_uuid`. Never removes unrelated leases
    /// belonging to other GPUs or other generations of the same `owner_id`.
    pub fn restore_record_replacing_exact(
        &self,
        record: GpuReservationRecord,
        replaced_target: Option<&PendingReservationTarget>,
    ) -> Result<(), GpuReservationError> {
        let now = now_unix_ms();
        let record_target = PendingReservationTarget::from_record(&record);
        self.with_locked_doc(true, |doc| {
            self.consume_injected_rollback_failure()?;
            prune_stale_records(doc, now);
            let is_replaced = |r: &GpuReservationRecord| {
                replaced_target.is_some_and(|target| target.matches_record(r))
            };
            if let Some(existing) = doc.reservations.iter().find(|r| {
                r.gpu_uuid == record.gpu_uuid
                    && !record_target.matches_record(r)
                    && !is_replaced(r)
            }) {
                return Err(GpuReservationError::Conflict {
                    gpu_uuid: record.gpu_uuid.clone(),
                    held_by: Box::new(existing.clone()),
                });
            }
            doc.reservations
                .retain(|r| !record_target.matches_record(r) && !is_replaced(r));
            doc.reservations.push(record);
            doc.updated_at_unix_ms = now;
            Ok(((), true))
        })
    }

    /// Atomically restore an exact prior reservation record (for transactional rollback
    /// when a follow-up scene commit fails), optionally removing `replaced_owner`'s records.
    ///
    /// Full-identity CAS: returns [`GpuReservationError::Conflict`] without mutating
    /// the ledger if ANY lease other than `record`'s exact full identity (or
    /// `replaced_owner`) already holds `record.gpu_uuid`. Never removes unrelated
    /// leases belonging to other GPUs or other generations of `record.owner_id`.
    pub fn restore_record(
        &self,
        record: GpuReservationRecord,
        replaced_owner: Option<(GpuReservationOwnerKind, &str)>,
    ) -> Result<(), GpuReservationError> {
        let now = now_unix_ms();
        let record_target = PendingReservationTarget::from_record(&record);
        self.with_locked_doc(true, |doc| {
            self.consume_injected_rollback_failure()?;
            prune_stale_records(doc, now);
            let is_replaced_owner = |r: &GpuReservationRecord| {
                replaced_owner.is_some_and(|(kind, id)| r.owner_kind == kind && r.owner_id == id)
            };
            if let Some(existing) = doc.reservations.iter().find(|r| {
                r.gpu_uuid == record.gpu_uuid
                    && !record_target.matches_record(r)
                    && !is_replaced_owner(r)
            }) {
                return Err(GpuReservationError::Conflict {
                    gpu_uuid: record.gpu_uuid.clone(),
                    held_by: Box::new(existing.clone()),
                });
            }
            if let Some((kind, id)) = replaced_owner {
                doc.reservations
                    .retain(|r| !(r.owner_kind == kind && r.owner_id == id));
            }
            doc.reservations.retain(|r| !record_target.matches_record(r));
            doc.reservations.push(record);
            doc.updated_at_unix_ms = now;
            Ok(((), true))
        })
    }

    /// Renew heartbeat/expiration for an existing reservation owned by `owner_id`.
    pub fn renew(
        &self,
        reservation_id: &str,
        owner_id: &str,
        ttl_ms: Option<u64>,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.renew_inner(reservation_id, owner_id, ttl_ms, None)
    }

    /// Renew only the lease observed by the session GET, never its successor.
    pub fn renew_observed(
        &self,
        observed: &GpuReservationRecord,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.renew_inner(
            &observed.reservation_id,
            &observed.owner_id,
            None,
            Some(observed),
        )
    }

    fn renew_inner(
        &self,
        reservation_id: &str,
        owner_id: &str,
        ttl_ms: Option<u64>,
        observed: Option<&GpuReservationRecord>,
    ) -> Result<GpuReservationRecord, GpuReservationError> {
        self.with_locked_doc(true, |doc| {
            // Time spent waiting for the lock counts against the prior lease.
            let now = now_unix_ms();
            prune_stale_records(doc, now);
            // A rollback can have arrived after the GET's initial read.
            // Report indeterminate ownership, not a successfully released GPU.
            if observed.is_some_and(|prior| self.handoff_pending_for_record(doc, prior)) {
                return Err(GpuReservationError::Storage(
                    "GPU reservation handoff rollback is pending".into(),
                ));
            }
            let Some(index) = doc.reservations.iter().position(|r| {
                r.reservation_id == reservation_id
                    && r.owner_id == owner_id
                    && observed.is_none_or(|prior| {
                        r.owner_kind == prior.owner_kind
                            && r.owner_generation == prior.owner_generation
                            && r.api_instance_id == prior.api_instance_id
                            && r.gpu_uuid == prior.gpu_uuid
                            && r.created_at_unix_ms == prior.created_at_unix_ms
                            && !self.release_pending_for_record(doc, r)
                    })
            }) else {
                return Err(GpuReservationError::NotFound {
                    reservation_id: reservation_id.to_string(),
                });
            };
            let record = &mut doc.reservations[index];
            let default_ttl = match record.owner_kind {
                GpuReservationOwnerKind::Session => DEFAULT_SESSION_RESERVATION_TTL_MS,
                GpuReservationOwnerKind::ComputeRun | GpuReservationOwnerKind::PythonScript => {
                    DEFAULT_COMPUTE_RESERVATION_TTL_MS
                }
            };
            let ttl = ttl_ms
                .unwrap_or(default_ttl)
                .clamp(5_000, MAX_GPU_RESERVATION_TTL_MS);
            record.heartbeat_at_unix_ms = now;
            record.expires_at_unix_ms = now.saturating_add(ttl);
            doc.updated_at_unix_ms = now;
            Ok((record.clone(), true))
        })
    }

    /// Release one reservation by ID (optionally verifying owner).
    pub fn release(
        &self,
        reservation_id: &str,
        expected_owner_id: Option<&str>,
    ) -> Result<Option<GpuReservationRecord>, GpuReservationError> {
        self.consume_injected_release_failure()?;
        let now = now_unix_ms();
        let matches_record = |r: &GpuReservationRecord| {
            r.reservation_id == reservation_id
                && expected_owner_id.map_or(true, |owner| r.owner_id == owner)
        };
        let (removed, _satisfied_ids, _flushed_rb_ids) = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut changed = prune_stale_records(doc, now);
                let pos = doc.reservations.iter().position(matches_record);
                let removed = pos.map(|idx| {
                    changed = true;
                    doc.updated_at_unix_ms = now;
                    doc.reservations.remove(idx)
                });
                let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.clone()
                };
                let (pruned_rollbacks, flushed_rb_ids) = flush_and_prune_rollbacks_on_release(
                    doc,
                    mem_rb_snapshot,
                    matches_record,
                );
                let cleared_pending = prune_satisfied_pending_releases(doc, &[]);
                if pruned_rollbacks || cleared_pending {
                    changed = true;
                    doc.updated_at_unix_ms = now;
                }
                let satisfied_ids: Vec<String> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|pending| {
                            !doc_has_record_matching_pending(doc, &[], pending)
                        })
                        .map(|pending| pending.request_id.clone())
                        .collect()
                };
                Ok(((removed, satisfied_ids, flushed_rb_ids), changed))
            },
            |(_removed, satisfied_ids, flushed_rb_ids)| {
                if !satisfied_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !satisfied_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !flushed_rb_ids.is_empty() {
                    let mut mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.retain(|existing| {
                        !flushed_rb_ids.iter().any(|id| id == &existing.recovery_id)
                    });
                }
            },
        )?;
        Ok(removed)
    }

    /// Release all reservations owned by `(owner_kind, owner_id)`.
    pub fn release_by_owner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<usize, GpuReservationError> {
        self.release_by_owner_capturing_targets_with_extra(
            owner_kind,
            owner_id,
            None,
            OwnerReleaseScope::default(),
            &[],
        )
        .map_err(|err| err.error)
    }

    /// Release all reservations owned by `(owner_kind, owner_id)` matching
    /// `scope` (excluding `keep_reservation_id`), while capturing the EXACT
    /// `PendingReservationTarget`s inside the FIRST locked transaction BEFORE
    /// any release failure or write error can occur.
    ///
    /// Callers can pass `err.captured_targets` straight into
    /// [`Self::mark_targets_release_pending`] without ever re-scanning `owner_id`.
    pub fn release_by_owner_capturing_targets(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        keep_reservation_id: Option<&str>,
        scope: OwnerReleaseScope<'_>,
    ) -> Result<usize, ReleaseByOwnerAttemptError> {
        self.release_by_owner_capturing_targets_with_extra(
            owner_kind,
            owner_id,
            keep_reservation_id,
            scope,
            &[],
        )
    }

    /// Atomically release all reservations owned by `(owner_kind, owner_id)`
    /// matching EITHER `scope` OR any exact target in `extra_targets` (excluding
    /// `keep_reservation_id`), and prune any matching `PendingHandoffRollback`
    /// `restore_records` (in both the durable ledger and in-memory fallback)
    /// inside ONE locked transaction.
    ///
    /// Captures all matched targets (from both active reservations and pending
    /// rollback restore records) BEFORE any release failure or write error can
    /// occur so callers never falsely treat a failed rollback-prune as clean.
    pub fn release_by_owner_capturing_targets_with_extra(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        keep_reservation_id: Option<&str>,
        scope: OwnerReleaseScope<'_>,
        extra_targets: &[PendingReservationTarget],
    ) -> Result<usize, ReleaseByOwnerAttemptError> {
        let now = now_unix_ms();
        let captured_targets: Mutex<Vec<PendingReservationTarget>> = Mutex::new(Vec::new());
        let targets_captured = std::sync::atomic::AtomicBool::new(false);
        let matches_release = |r: &GpuReservationRecord| {
            r.owner_kind == owner_kind
                && r.owner_id == owner_id
                && keep_reservation_id != Some(r.reservation_id.as_str())
                && (record_matches_owner_scope(r, scope)
                    || extra_targets.iter().any(|t| t.matches_record(r)))
        };
        let result = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut changed = prune_stale_records(doc, now);
                let mut targets: Vec<PendingReservationTarget> = doc
                    .reservations
                    .iter()
                    .filter(|r| matches_release(r))
                    .map(PendingReservationTarget::from_record)
                    .collect();
                for entry in &doc.pending_handoff_rollbacks {
                    for rec in &entry.restore_records {
                        if matches_release(rec) {
                            let t = PendingReservationTarget::from_record(rec);
                            if !targets.contains(&t) {
                                targets.push(t);
                            }
                        }
                    }
                }
                {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    for entry in mem_rb.iter() {
                        for rec in &entry.restore_records {
                            if matches_release(rec) {
                                let t = PendingReservationTarget::from_record(rec);
                                if !targets.contains(&t) {
                                    targets.push(t);
                                }
                            }
                        }
                    }
                }
                *captured_targets
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = targets.clone();
                targets_captured.store(true, Ordering::Release);

                self.consume_injected_release_failure()?;

                let before = doc.reservations.len();
                doc.reservations.retain(|r| {
                    !(r.owner_kind == owner_kind
                        && r.owner_id == owner_id
                        && targets.iter().any(|t| t.matches_record(r)))
                });
                let removed = before.saturating_sub(doc.reservations.len());
                let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.clone()
                };
                let (pruned_rollbacks, flushed_rb_ids) = flush_and_prune_rollbacks_on_release(
                    doc,
                    mem_rb_snapshot,
                    matches_release,
                );
                let cleared_pending = prune_satisfied_pending_releases(doc, &[]);
                if removed > 0 || pruned_rollbacks || cleared_pending {
                    changed = true;
                    doc.updated_at_unix_ms = now;
                }
                let cleared_ids: Vec<String> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|pending| {
                            !doc_has_record_matching_pending(doc, &[], pending)
                        })
                        .map(|p| p.request_id.clone())
                        .collect()
                };
                Ok(((removed, cleared_ids, flushed_rb_ids), changed))
            },
            |(_removed, cleared_ids, flushed_rb_ids)| {
                if !cleared_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !cleared_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !flushed_rb_ids.is_empty() {
                    let mut mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.retain(|existing| {
                        !flushed_rb_ids.iter().any(|id| id == &existing.recovery_id)
                    });
                }
            },
        );
        match result {
            Ok((removed, _cleared_ids, _flushed_rb_ids)) => Ok(removed),
            Err(error) => Err(ReleaseByOwnerAttemptError {
                error,
                captured_targets: captured_targets
                    .into_inner()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
                targets_captured: targets_captured.load(Ordering::Acquire),
            }),
        }
    }

    /// Release ONLY the exact `targets` belonging to `(owner_kind, owner_id)`.
    /// Never touches a replacement lease issued for the same `owner_id` with a
    /// different `reservation_id`, `owner_generation`, or `api_instance_id`.
    /// Also prunes matching `PendingHandoffRollback.restore_records` inside the
    /// same locked transaction.
    pub fn release_targets(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        targets: &[PendingReservationTarget],
    ) -> Result<usize, GpuReservationError> {
        if targets.is_empty() {
            return Ok(0);
        }
        let now = now_unix_ms();
        let matches_target = |r: &GpuReservationRecord| {
            r.owner_kind == owner_kind
                && r.owner_id == owner_id
                && targets.iter().any(|t| t.matches_record(r))
        };
        let (removed, _cleared_ids, _flushed_rb_ids) = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut changed = prune_stale_records(doc, now);
                self.consume_injected_release_failure()?;
                let before = doc.reservations.len();
                doc.reservations.retain(|r| !matches_target(r));
                let removed = before.saturating_sub(doc.reservations.len());
                let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.clone()
                };
                let (pruned_rollbacks, flushed_rb_ids) = flush_and_prune_rollbacks_on_release(
                    doc,
                    mem_rb_snapshot,
                    matches_target,
                );
                let cleared_pending = prune_satisfied_pending_releases(doc, &[]);
                if removed > 0 || pruned_rollbacks || cleared_pending {
                    changed = true;
                    doc.updated_at_unix_ms = now;
                }
                let cleared_ids: Vec<String> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|pending| {
                            !doc_has_record_matching_pending(doc, &[], pending)
                        })
                        .map(|p| p.request_id.clone())
                        .collect()
                };
                Ok(((removed, cleared_ids, flushed_rb_ids), changed))
            },
            |(_removed, cleared_ids, flushed_rb_ids)| {
                if !cleared_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !cleared_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !flushed_rb_ids.is_empty() {
                    let mut mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.retain(|existing| {
                        !flushed_rb_ids.iter().any(|id| id == &existing.recovery_id)
                    });
                }
            },
        )?;
        Ok(removed)
    }

    /// Atomically capture ALL exact `PendingReservationTarget`s for
    /// `(owner_kind, owner_id)` matching EITHER `scope` OR any exact target in
    /// `extra_targets`, scanning BOTH active `doc.reservations` AND queued
    /// `PendingHandoffRollback.restore_records` (both on-disk and in-process
    /// fallback) under ONE exclusive ledger lock.
    ///
    /// An empty return value guarantees zero matching leases exist in either
    /// active reservations or pending handoff rollbacks at the lock point.
    pub fn capture_owner_targets_for_retirement(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
        extra_targets: &[PendingReservationTarget],
    ) -> Result<Vec<PendingReservationTarget>, GpuReservationError> {
        let records = self.capture_owner_records(owner_kind, owner_id, scope, extra_targets)?;
        let mut targets = Vec::new();
        for record in &records {
            let target = PendingReservationTarget::from_record(record);
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        Ok(targets)
    }

    fn capture_owner_records(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
        extra_targets: &[PendingReservationTarget],
    ) -> Result<Vec<GpuReservationRecord>, GpuReservationError> {
        let now = now_unix_ms();
        let matches_owner = |r: &GpuReservationRecord| {
            r.owner_kind == owner_kind
                && r.owner_id == owner_id
                && (record_matches_owner_scope(r, scope)
                    || extra_targets.iter().any(|t| t.matches_record(r)))
        };
        self.with_locked_doc(false, |doc| {
            let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                let mem_rb = self
                    .pending_handoff_rollbacks_mem
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                mem_rb.clone()
            };
            let mut targets: Vec<GpuReservationRecord> = doc
                .reservations
                .iter()
                .filter(|r| r.expires_at_unix_ms > now && matches_owner(r))
                .cloned()
                .collect();
            for entry in doc
                .pending_handoff_rollbacks
                .iter()
                .chain(mem_rb_snapshot.iter())
            {
                for rec in &entry.restore_records {
                    if rec.expires_at_unix_ms > now && matches_owner(rec) {
                        if !targets.contains(rec) {
                            targets.push(rec.clone());
                        }
                    }
                }
            }
            Ok((targets, false))
        })
    }

    /// Release all session reservations belonging to one API instance (e.g. on clean shutdown),
    /// and prune matching `PendingHandoffRollback.restore_records` inside the same transaction.
    pub fn release_by_api_instance(
        &self,
        api_instance_id: &str,
    ) -> Result<usize, GpuReservationError> {
        let now = now_unix_ms();
        let matches_instance = |r: &GpuReservationRecord| {
            r.api_instance_id.as_deref() == Some(api_instance_id)
        };
        let (removed, _cleared_ids, _flushed_rb_ids) = self.with_locked_doc_with_commit(
            true,
            |doc| {
                let mut changed = prune_stale_records(doc, now);
                let before = doc.reservations.len();
                doc.reservations.retain(|r| !matches_instance(r));
                let removed = before.saturating_sub(doc.reservations.len());
                let mem_rb_snapshot: Vec<PendingHandoffRollback> = {
                    let mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.clone()
                };
                let (pruned_rollbacks, flushed_rb_ids) = flush_and_prune_rollbacks_on_release(
                    doc,
                    mem_rb_snapshot,
                    matches_instance,
                );
                let cleared_pending = prune_satisfied_pending_releases(doc, &[]);
                if removed > 0 || pruned_rollbacks || cleared_pending {
                    changed = true;
                    doc.updated_at_unix_ms = now;
                }
                let cleared_ids: Vec<String> = {
                    let mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.iter()
                        .filter(|pending| {
                            !doc_has_record_matching_pending(doc, &[], pending)
                        })
                        .map(|p| p.request_id.clone())
                        .collect()
                };
                Ok(((removed, cleared_ids, flushed_rb_ids), changed))
            },
            |(_removed, cleared_ids, flushed_rb_ids)| {
                if !cleared_ids.is_empty() {
                    let mut mem = self
                        .pending_releases_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem.retain(|existing| {
                        !cleared_ids.iter().any(|id| id == &existing.request_id)
                    });
                }
                if !flushed_rb_ids.is_empty() {
                    let mut mem_rb = self
                        .pending_handoff_rollbacks_mem
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    mem_rb.retain(|existing| {
                        !flushed_rb_ids.iter().any(|id| id == &existing.recovery_id)
                    });
                }
            },
        )?;
        Ok(removed)
    }

    fn with_locked_doc<T, F>(
        &self,
        create_parent: bool,
        f: F,
    ) -> Result<T, GpuReservationError>
    where
        F: FnOnce(&mut GpuReservationLedgerDoc) -> Result<(T, bool), GpuReservationError>,
    {
        self.with_locked_doc_with_commit(create_parent, f, |_| {})
    }

    /// Execute `f` while holding the exclusive backing lock (file `flock` or
    /// in-memory `Mutex`). If `f` returns `Ok((result, changed))` and any
    /// required disk write succeeds, `on_commit(&result)` runs BEFORE the
    /// backing lock is released. On error (from `f` or from disk I/O), neither
    /// backing state nor `on_commit` is applied.
    fn with_locked_doc_with_commit<T, F, C>(
        &self,
        create_parent: bool,
        f: F,
        on_commit: C,
    ) -> Result<T, GpuReservationError>
    where
        F: FnOnce(&mut GpuReservationLedgerDoc) -> Result<(T, bool), GpuReservationError>,
        C: FnOnce(&T),
    {
        self.with_locked_doc_inner(create_parent, false, f, on_commit)
    }

    fn with_locked_doc_inner<T, F, C>(
        &self,
        create_parent: bool,
        retire_obsolete_releases: bool,
        f: F,
        on_commit: C,
    ) -> Result<T, GpuReservationError>
    where
        F: FnOnce(&mut GpuReservationLedgerDoc) -> Result<(T, bool), GpuReservationError>,
        C: FnOnce(&T),
    {
        match &self.backing {
            RegistryBacking::Memory(mutex) => {
                let mut guard = mutex
                    .lock()
                    .map_err(|_| GpuReservationError::Storage("memory lock poisoned".into()))?;
                let mut working = guard.clone();
                let (result, changed) = f(&mut working)?;
                if changed {
                    *guard = working;
                }
                on_commit(&result);
                Ok(result)
            }
            RegistryBacking::File(path) => {
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    if !parent.try_exists().map_err(|error| {
                        GpuReservationError::Storage(format!(
                            "cannot inspect GPU reservation directory '{}': {error}", parent.display()
                        ))
                    })? {
                        if create_parent {
                            fs::create_dir_all(parent).map_err(|e| {
                                GpuReservationError::Storage(format!(
                                    "failed to create reservation directory '{}': {e}",
                                    parent.display()
                                ))
                            })?;
                        } else {
                            let mut empty = GpuReservationLedgerDoc::default();
                            let (result, _changed) = f(&mut empty)?;
                            on_commit(&result);
                            return Ok(result);
                        }
                    }
                }
                let lock_path = PathBuf::from(format!("{}.lock", path.display()));
                let lock_file = open_registry_file(&lock_path, true)
                    .map_err(|e| {
                        GpuReservationError::Storage(format!(
                            "failed to open lock file '{}': {e}",
                            lock_path.display()
                        ))
                    })?;
                // Hold the lock through the callback and atomic rename.
                let _lock_guard = acquire_exclusive_file_lock(&lock_file, self.file_lock_timeout)?;

                let mut doc = read_doc_or_default(path)?;
                let mut journal = session_release::import(self, path, &mut doc)?;
                let (result, changed) = f(&mut doc)?;
                if changed {
                    // A concurrent heartbeat may update the same ID. Keep
                    // unconsumed observations outside the v1 JSON, so every
                    // replay checks their complete identity again.
                    session_release::retain_unapplied(&mut doc, &mut journal);
                    write_doc_atomic(path, &doc)?;
                }
                on_commit(&result);
                // Explicit reconciliation can also retire a marker whose
                // exact target has disappeared or been renewed. Ordinary
                // reads never consume journal files.
                let obsolete = retire_obsolete_releases && doc.pending_owner_releases.is_empty()
                    && doc.pending_handoff_rollbacks.is_empty();
                if changed || obsolete {
                    // A cleanup error cannot turn a committed acquisition into
                    // a failed one. Exact replay is safe on the next access.
                    if let Err(error) = session_release::acknowledge(path, journal) {
                        eprintln!("GPU release journal cleanup deferred: {error}");
                    }
                }
                Ok(result)
            }
        }
    }
}

/// RAII lease guard that automatically releases a compute/script GPU reservation on drop.
pub struct ScopedGpuReservation {
    registry: GpuReservationRegistry,
    record: GpuReservationRecord,
    released: bool,
}

impl ScopedGpuReservation {
    pub fn acquire(
        registry: GpuReservationRegistry,
        request: GpuReservationRequest,
    ) -> Result<Self, GpuReservationError> {
        let record = registry.reserve(request)?;
        Ok(Self {
            registry,
            record,
            released: false,
        })
    }

    pub fn record(&self) -> &GpuReservationRecord {
        &self.record
    }

    pub fn release_now(&mut self) -> Result<(), GpuReservationError> {
        if !self.released {
            self.released = true;
            let _ = self
                .registry
                .release(&self.record.reservation_id, Some(&self.record.owner_id))?;
        }
        Ok(())
    }
}

impl Drop for ScopedGpuReservation {
    fn drop(&mut self) {
        if !self.released {
            self.released = true;
            let _ = self
                .registry
                .release(&self.record.reservation_id, Some(&self.record.owner_id));
        }
    }
}

pub fn normalize_gpu_uuid(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("GPU-")
        .or_else(|| trimmed.strip_prefix("gpu-"))
    {
        if rest.is_empty() {
            return None;
        }
        return Some(format!("GPU-{}", rest.to_ascii_lowercase()));
    }
    Some(trimmed.to_string())
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn current_boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn current_pid_namespace_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        fs::read_link("/proc/self/ns/pid")
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

fn is_local_pid_definitely_dead(
    pid: Option<u32>,
    record_boot_id: Option<&str>,
    record_pid_ns: Option<&str>,
) -> bool {
    let Some(pid) = pid else {
        return false;
    };
    let local_boot = current_boot_id();
    let local_ns = current_pid_namespace_id();
    if local_boot.as_deref() != record_boot_id || local_ns.as_deref() != record_pid_ns {
        // Different boot or different container PID namespace: rely on TTL, never mis-prune.
        return false;
    }
    if local_boot.is_none() || local_ns.is_none() {
        return false;
    }
    #[cfg(unix)]
    {
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return false;
        }
        std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

fn prune_stale_records(doc: &mut GpuReservationLedgerDoc, now_ms: u64) -> bool {
    let before = doc.reservations.len();
    let local_boot = current_boot_id();
    doc.reservations.retain(|record| {
        if record.expires_at_unix_ms <= now_ms {
            return false;
        }
        // If both have a boot_id and the machine rebooted, old reservations are stale.
        if let (Some(curr_boot), Some(rec_boot)) =
            (local_boot.as_deref(), record.boot_id.as_deref())
        {
            if curr_boot != rec_boot {
                return false;
            }
        }
        if is_local_pid_definitely_dead(
            record.host_pid,
            record.boot_id.as_deref(),
            record.pid_namespace_id.as_deref(),
        ) {
            return false;
        }
        true
    });
    doc.reservations.len() != before
}

fn open_registry_file(path: &Path, lock: bool) -> std::io::Result<File> {
    // A dangling link indicates a bad ledger. A FIFO must never wait for a peer while holding the lock.
    let invalid = || std::io::Error::new(
        std::io::ErrorKind::InvalidData, "expected a regular GPU registry file",
    );
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err(invalid()),
        Ok(_) => {}
        Err(error) if lock && error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut options = OpenOptions::new();
    options.read(true).write(lock).create(lock);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid());
    }
    Ok(file)
}

fn read_doc_or_default(path: &Path) -> Result<GpuReservationLedgerDoc, GpuReservationError> {
    let mut file = match open_registry_file(path, false) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(GpuReservationLedgerDoc::default());
        }
        Err(error) => {
            return Err(GpuReservationError::Storage(format!(
                "failed to read '{}': {error}",
                path.display()
            )));
        }
    };
    let mut contents = String::new();
    file.read_to_string(&mut contents).map_err(|e| {
        GpuReservationError::Storage(format!("failed to read '{}': {e}", path.display()))
    })?;
    // Only absence initializes the ledger. An existing empty file may be
    // truncated and must never authorize a new reservation.
    serde_json::from_str(&contents).map_err(|e| {
        GpuReservationError::Storage(format!(
            "corrupt GPU reservations ledger '{}': {e}",
            path.display()
        ))
    })
}

fn write_doc_atomic(
    path: &Path,
    doc: &GpuReservationLedgerDoc,
) -> Result<(), GpuReservationError> {
    let serialized = serde_json::to_vec_pretty(doc)
        .map_err(|e| GpuReservationError::Storage(format!("serialize ledger: {e}")))?;
    let tmp_path = PathBuf::from(format!(
        "{}.tmp.{}",
        path.display(),
        uuid::Uuid::new_v4().simple()
    ));
    {
        let mut tmp = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&tmp_path)
            .map_err(|e| {
                GpuReservationError::Storage(format!(
                    "failed to open temp ledger '{}': {e}",
                    tmp_path.display()
                ))
            })?;
        tmp.write_all(&serialized)
            .and_then(|_| tmp.sync_all())
            .map_err(|e| {
                let _ = fs::remove_file(&tmp_path);
                GpuReservationError::Storage(format!(
                    "failed to write temp ledger '{}': {e}",
                    tmp_path.display()
                ))
            })?;
    }
    fs::rename(&tmp_path, path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        GpuReservationError::Storage(format!(
            "failed to publish ledger '{}': {e}",
            path.display()
        ))
    })
}

struct FileLockGuard<'a>(&'a File);

impl Drop for FileLockGuard<'_> {
    fn drop(&mut self) {
        // A forked child can keep the file description alive until exec.
        if let Err(error) = self.0.unlock() {
            eprintln!("GPU reservation registry unlock failed: {error}");
        }
    }
}

fn acquire_exclusive_file_lock(
    file: &File,
    timeout: Option<Duration>,
) -> Result<FileLockGuard<'_>, GpuReservationError> {
    let failed = |error: std::io::Error| {
        GpuReservationError::Storage(format!("GPU reservation lock failed: {error}"))
    };
    let Some(timeout) = timeout else {
        file.lock().map_err(failed)?;
        return Ok(FileLockGuard(file));
    };
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(FileLockGuard(file)),
            Err(std::fs::TryLockError::Error(error)) => return Err(failed(error)),
            Err(std::fs::TryLockError::WouldBlock) => {
                let remaining = timeout.saturating_sub(started.elapsed());
                if remaining.is_zero() {
                    return Err(GpuReservationError::Storage(
                        "GPU reservation registry busy (file lock timeout)".into(),
                    ));
                }
                std::thread::sleep(remaining.min(Duration::from_millis(5)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
    const GPU_B: &str = "GPU-29800bbf-865d-2464-c143-8caef386f74a";

    #[cfg(unix)]
    #[test]
    fn finished_registry_lock_releases_while_a_duplicate_descriptor_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json.lock");
        let inherited_descriptor = {
            let file = open_registry_file(&path, true).unwrap();
            let _guard = acquire_exclusive_file_lock(&file, Some(Duration::ZERO)).unwrap();
            // dup and fork both preserve the same open file description.
            file.try_clone().unwrap()
        };
        let contender = open_registry_file(&path, true).unwrap();
        let _guard = acquire_exclusive_file_lock(&contender, Some(Duration::ZERO)).unwrap();
        drop(inherited_descriptor);
    }

    fn scene_session_request(ttl_ms: u64) -> GpuReservationRequest {
        GpuReservationRequest {
            gpu_uuid: GPU_A.into(),
            gpu_name: "test".into(),
            gpu_ordinal_hint: Some(0),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "session".into(),
            owner_label: "study".into(),
            api_instance_id: Some("instance".into()),
            owner_generation: Some("instance:4".into()),
            ttl_ms: Some(ttl_ms),
            replace_owner_reservations: false,
        }
    }

    #[test]
    fn session_scene_renewal_preserves_old_lease_on_abort_or_busy_and_commits_shorter_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let registry = GpuReservationRegistry::open(&path)
            .with_file_lock_timeout(Duration::from_millis(250));
        let (first, deferred) = registry
            .reserve_for_session_scene(scene_session_request(900_000), None)
            .unwrap();
        assert!(deferred.is_none());
        let before = fs::read(&path).unwrap();
        let stage = || {
            let mut request = scene_session_request(5_000);
            request.owner_label = "edited".into();
            let (outcome, deferred) = registry.reserve_for_session_scene(request, None).unwrap();
            assert_eq!(outcome.record, first.record);
            assert!(outcome.replaced_records.is_empty());
            assert_eq!(fs::read(&path).unwrap(), before);
            deferred.unwrap()
        };
        let aborted = stage();
        let blocked = stage();
        let lock = open_registry_file(&dir.path().join("gpu.json.lock"), true).unwrap();
        lock.try_lock().unwrap();
        drop(aborted); // Failed scene commit: no rollback I/O is required.
        assert!(matches!(
            registry.commit_session_renewal(blocked),
            Err(GpuReservationError::Storage(message)) if message.contains("file lock timeout")
        ));
        drop(lock);
        assert_eq!(fs::read(&path).unwrap(), before);
        let renewed = registry.commit_session_renewal(stage()).unwrap();
        assert_eq!(renewed.reservation_id, first.record.reservation_id);
        assert_eq!(renewed.created_at_unix_ms, first.record.created_at_unix_ms);
        assert_eq!(renewed.owner_label, "edited");
        assert_eq!(renewed.expires_at_unix_ms - renewed.heartbeat_at_unix_ms, 5_000);
        assert_eq!(GpuReservationRegistry::open(path).list_active().unwrap(), vec![renewed]);
    }

    #[test]
    fn session_scene_renewal_rejects_changed_same_id_or_replaced_generation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let registry = GpuReservationRegistry::open(&path);
        let other = GpuReservationRegistry::open(&path);
        let first = registry.reserve(scene_session_request(900_000)).unwrap();
        let stage = || {
            let (_, deferred) = registry
                .reserve_for_session_scene(scene_session_request(5_000), None)
                .unwrap();
            deferred.unwrap()
        };
        let stale = stage();
        let changed = other.reserve(scene_session_request(600_000)).unwrap();
        assert_eq!(changed.reservation_id, first.reservation_id);
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            registry.commit_session_renewal(stale),
            Err(GpuReservationError::Conflict { .. })
        ));
        assert_eq!(fs::read(&path).unwrap(), before);

        let missing = stage();
        let replaced = stage();
        other
            .release(&first.reservation_id, Some("session"))
            .unwrap()
            .unwrap();
        assert!(matches!(
            registry.commit_session_renewal(missing),
            Err(GpuReservationError::NotFound { .. })
        ));
        assert!(other.list_active().unwrap().is_empty());
        let mut next = scene_session_request(600_000);
        next.owner_generation = Some("instance:5".into());
        let new_owner = other.reserve(next).unwrap();
        assert!(matches!(
            registry.commit_session_renewal(replaced),
            Err(GpuReservationError::Conflict { .. })
        ));
        assert_eq!(other.list_active().unwrap(), vec![new_owner]);
    }

    #[test]
    fn session_scene_renewal_does_not_revive_expired_or_pending_releases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu.json");
        let registry = GpuReservationRegistry::open(&path);
        registry.reserve(scene_session_request(900_000)).unwrap();
        let stage = || {
            let (_, deferred) = registry
                .reserve_for_session_scene(scene_session_request(5_000), None)
                .unwrap();
            deferred.unwrap()
        };
        let expired = stage();
        let mut doc = read_doc_or_default(&path).unwrap();
        doc.reservations[0].expires_at_unix_ms = 0;
        write_doc_atomic(&path, &doc).unwrap();
        assert!(matches!(
            registry.commit_session_renewal(expired),
            Err(GpuReservationError::NotFound { .. })
        ));
        assert!(registry.list_active().unwrap().is_empty());

        let current = registry.reserve(scene_session_request(900_000)).unwrap();
        let pending = stage();
        registry
            .mark_targets_release_pending(
                GpuReservationOwnerKind::Session,
                "session",
                vec![PendingReservationTarget::from_record(&current)],
                None,
            )
            .unwrap();
        let before = fs::read(&path).unwrap();
        assert!(matches!(
            registry.commit_session_renewal(pending),
            Err(GpuReservationError::NotFound { reservation_id }) if reservation_id == current.reservation_id
        ));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(registry.has_pending_owner_release(GpuReservationOwnerKind::Session, "session"));
    }

    #[cfg(unix)]
    #[test]
    fn registry_rejects_non_regular_files_without_blocking_its_lock() {
        use std::os::unix::{ffi::OsStrExt, fs::symlink};
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link.json");
        symlink(dir.path().join("missing"), &link).unwrap();
        assert!(GpuReservationRegistry::open(link).list_active().is_err());
        let fifo = dir.path().join("pipe.json");
        let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: name is NUL-terminated and lives through mkfifo.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let reader = GpuReservationRegistry::open(&fifo);
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if wait.recv_timeout(Duration::from_secs(3)).is_err() {
                // Unblock a broken blocking reader so the suite can fail.
                let _ = OpenOptions::new().read(true).write(true).open(fifo);
                return false;
            }
            true
        });
        assert!(reader.list_active().is_err());
        done.send(()).unwrap();
        assert!(watchdog.join().unwrap());
        std::fs::File::open(dir.path().join("pipe.json.lock")).unwrap().try_lock_shared().unwrap();
    }

    #[test]
    fn relative_gpu_ledger_observes_the_local_file() {
        // Isolate cwd in a subprocess so parallel tests keep their own roots.
        const PROBE: &str = "FULLMAG_TEST_RELATIVE_LEDGER_DIR";
        if let Some(expected) = std::env::var_os(PROBE) {
            assert_eq!(std::env::current_dir().unwrap().canonicalize().unwrap(), PathBuf::from(expected));
            let registry = GpuReservationRegistry::open("gpu.json");
            assert!(matches!(registry.list_active(), Err(GpuReservationError::Storage(_))));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("gpu.json"), b"truncated").unwrap();
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(dir.path())
            .env(PROBE, dir.path().canonicalize().unwrap())
            .args(["--exact", "gpu_reservations::tests::relative_gpu_ledger_observes_the_local_file"])
            .output().unwrap();
        assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        assert!(dir.path().join("gpu.json.lock").is_file(), "child probe did not open the ledger");
    }

    #[test]
    fn bounded_registry_read_is_non_mutating_and_excludes_expired_and_pending_leases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gpu-reservations.v1.json");
        let registry = GpuReservationRegistry::open(&path);
        let owner = GpuReservationOwnerKind::Session;
        let reserve = |uuid: &str| {
            registry
                .reserve(GpuReservationRequest {
                    gpu_uuid: uuid.into(),
                    gpu_name: "test".into(),
                    gpu_ordinal_hint: None,
                    owner_kind: owner,
                    owner_id: "test".into(),
                    owner_label: "test".into(),
                    api_instance_id: Some("instance".into()),
                    owner_generation: Some("instance:4".into()),
                    ttl_ms: None,
                    replace_owner_reservations: false,
                })
                .unwrap()
        };
        let expired = reserve(GPU_A);
        let pending = reserve(GPU_B);
        let observer = registry.clone().with_file_lock_timeout(Duration::ZERO);
        assert_eq!(observer.observe_active_for_owner(owner, "test").unwrap().len(), 2);
        registry
            .mark_targets_release_pending(
                owner,
                "test",
                vec![PendingReservationTarget::from_record(&pending)],
                None,
            )
            .unwrap();
        let mut doc = read_doc_or_default(&path).unwrap();
        doc.reservations
            .iter_mut()
            .find(|r| r.reservation_id == expired.reservation_id)
            .unwrap()
            .expires_at_unix_ms = 0;
        write_doc_atomic(&path, &doc).unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(observer.observe_active_for_owner(owner, "test").unwrap().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(registry.has_pending_owner_release(owner, "test"));
    }

    #[test]
    fn exclusive_reservation_blocks_other_owners_and_allows_owner_renewal_and_swap() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        assert_eq!(res_a.gpu_uuid, GPU_A);

        // Other owner must hit conflict on GPU_A.
        let conflict = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-2".into(),
                owner_label: "Study B".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap_err();
        assert!(matches!(conflict, GpuReservationError::Conflict { .. }));

        // Same owner renewing GPU_A keeps the same reservation ID.
        let renewed = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study A renamed".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(120_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        assert_eq!(renewed.reservation_id, res_a.reservation_id);

        // Same owner switching to GPU_B atomically releases GPU_A.
        let swapped = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        assert_eq!(swapped.gpu_uuid, GPU_B);
        assert_eq!(registry.list_active().unwrap().len(), 1);

        // Now session-2 can claim GPU_A cleanly.
        let res_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-2".into(),
                owner_label: "Study B".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        assert_eq!(res_b.gpu_uuid, GPU_A);
        assert_eq!(registry.list_active().unwrap().len(), 2);
    }

    #[test]
    fn expired_reservations_are_pruned_automatically() {
        let registry = GpuReservationRegistry::in_memory();
        let now = now_unix_ms();
        {
            if let RegistryBacking::Memory(m) = &registry.backing {
                let mut guard = m.lock().unwrap();
                guard.reservations.push(GpuReservationRecord {
                    reservation_id: "expired-1".into(),
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "stale-session".into(),
                    owner_label: "Stale".into(),
                    api_instance_id: None,
                    owner_generation: None,
                    host_pid: None,
                    boot_id: None,
                    pid_namespace_id: None,
                    created_at_unix_ms: now.saturating_sub(120_000),
                    heartbeat_at_unix_ms: now.saturating_sub(120_000),
                    expires_at_unix_ms: now.saturating_sub(1_000),
                });
            }
        }
        assert!(registry.list_active().unwrap().is_empty());
    }

    #[test]
    fn scoped_gpu_reservation_releases_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));
        {
            let _guard = ScopedGpuReservation::acquire(
                registry.clone(),
                GpuReservationRequest {
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::ComputeRun,
                    owner_id: "run-42".into(),
                    owner_label: "Relax Run".into(),
                    api_instance_id: None,
                    owner_generation: None,
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
            )
            .unwrap();
            assert_eq!(registry.list_active().unwrap().len(), 1);
        }
        assert!(registry.list_active().unwrap().is_empty());
    }

    #[test]
    fn reserve_with_owner_handoff_preserves_exact_old_record_on_conflict_and_swaps_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-a".into(),
                owner_label: "Study A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let res_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-b".into(),
                owner_label: "Study B".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // Attempting to replace session-b while claiming GPU_A (held by session-a) MUST fail
        // and leave session-b's exact record (reservation_id, timestamps, gpu_uuid) untouched.
        let err = registry
            .reserve_with_owner_handoff(
                GpuReservationRequest {
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-b2".into(),
                    owner_label: "Study B2".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: None,
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((GpuReservationOwnerKind::Session, "session-b")),
            )
            .unwrap_err();
        assert!(matches!(err, GpuReservationError::Conflict { .. }));

        let preserved_b = registry
            .find_for_owner(GpuReservationOwnerKind::Session, "session-b")
            .unwrap()
            .expect("session-b record must remain intact after conflict");
        assert_eq!(preserved_b, res_b);
        assert_eq!(
            registry
                .find_for_owner(GpuReservationOwnerKind::Session, "session-a")
                .unwrap(),
            Some(res_a.clone())
        );
        assert!(registry
            .find_for_owner(GpuReservationOwnerKind::Session, "session-b2")
            .unwrap()
            .is_none());

        // Atomic handoff of GPU_B from session-b to session-b2 succeeds in one transaction.
        let handed_off = registry
            .reserve_with_owner_handoff(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-b2".into(),
                    owner_label: "Study B2".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: None,
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((GpuReservationOwnerKind::Session, "session-b")),
            )
            .unwrap();
        assert_eq!(handed_off.gpu_uuid, GPU_B);
        assert_eq!(handed_off.owner_id, "session-b2");
        assert!(registry
            .find_for_owner(GpuReservationOwnerKind::Session, "session-b")
            .unwrap()
            .is_none());
        assert_eq!(
            registry
                .find_for_owner(GpuReservationOwnerKind::Session, "session-a")
                .unwrap(),
            Some(res_a)
        );
    }

    #[test]
    fn restore_record_returns_conflict_when_another_owner_holds_gpu_and_preserves_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-a".into(),
                owner_label: "Study A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let _ = registry
            .release(&res_a.reservation_id, Some("session-a"))
            .unwrap();
        let res_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-b".into(),
                owner_label: "Study B".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        let err = registry
            .restore_record(res_a.clone(), None)
            .expect_err("restore_record must fail with Conflict when another owner holds the GPU");
        match err {
            GpuReservationError::Conflict { gpu_uuid, held_by } => {
                assert_eq!(gpu_uuid, GPU_A);
                assert_eq!(held_by.owner_id, "session-b");
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(
            registry
                .find_for_owner(GpuReservationOwnerKind::Session, "session-b")
                .unwrap(),
            Some(res_b)
        );
        assert!(registry
            .find_for_owner(GpuReservationOwnerKind::Session, "session-a")
            .unwrap()
            .is_none());
    }

    #[test]
    fn non_replacing_reserve_holds_both_gpus_for_same_owner_while_blocking_other_owners() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study 1".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();

        // Acquire GPU_B without replacing GPU_A so session-1 holds BOTH during scene commit.
        let res_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study 1".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_ne!(res_a.reservation_id, res_b.reservation_id);
        assert_eq!(registry.list_active().unwrap().len(), 2);

        // Another owner is blocked from BOTH GPU_A and GPU_B while both leases are held.
        for contested in [GPU_A, GPU_B] {
            let err = registry
                .reserve(GpuReservationRequest {
                    gpu_uuid: contested.into(),
                    gpu_name: "Contested".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-2".into(),
                    owner_label: "Study 2".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: None,
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: false,
                })
                .unwrap_err();
            assert!(matches!(err, GpuReservationError::Conflict { .. }));
        }

        // Rolling back GPU_B leaves exact GPU_A intact.
        let _ = registry
            .release(&res_b.reservation_id, Some("session-1"))
            .unwrap();
        assert_eq!(
            registry
                .find_for_owner(GpuReservationOwnerKind::Session, "session-1")
                .unwrap(),
            Some(res_a)
        );
        assert_eq!(registry.list_active().unwrap().len(), 1);
    }

    #[test]
    fn list_active_for_owner_returns_all_owner_leases_and_fault_injector_fails_release_once() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study 1".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        let res_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-1".into(),
                owner_label: "Study 1".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();

        let owned = registry
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-1")
            .unwrap();
        assert_eq!(owned.len(), 2);
        assert!(owned.iter().any(|r| r.reservation_id == res_a.reservation_id));
        assert!(owned.iter().any(|r| r.reservation_id == res_b.reservation_id));

        registry.fail_next_release_for_test();
        let err = registry
            .release(&res_a.reservation_id, Some("session-1"))
            .unwrap_err();
        assert!(matches!(err, GpuReservationError::Storage(_)));
        assert_eq!(
            registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-1")
                .unwrap()
                .len(),
            2
        );

        let removed = registry
            .release(&res_a.reservation_id, Some("session-1"))
            .unwrap();
        assert_eq!(removed, Some(res_a));
        assert_eq!(
            registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-1")
                .unwrap(),
            vec![res_b]
        );

        registry.fail_next_release_for_test();
        let err = registry
            .release_by_owner(GpuReservationOwnerKind::Session, "session-1")
            .unwrap_err();
        assert!(matches!(err, GpuReservationError::Storage(_)));
        assert_eq!(
            registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-1")
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            registry
                .release_by_owner(GpuReservationOwnerKind::Session, "session-1")
                .unwrap(),
            1
        );
        assert!(registry
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-1")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn durable_pending_owner_release_persists_across_reopen_and_unblocks_next_owner_reserve() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let registry = GpuReservationRegistry::open(&ledger_path);

        let res_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-deleted".into(),
                owner_label: "Deleted Study".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(res_a.gpu_uuid, GPU_A);

        // Simulate a failed release on session deletion that persists a durable pending release.
        registry.fail_next_release_for_test();
        assert!(registry
            .release_by_owner(GpuReservationOwnerKind::Session, "session-deleted")
            .is_err());
        assert_eq!(
            registry
                .mark_owner_release_pending(
                    GpuReservationOwnerKind::Session,
                    "session-deleted",
                    None,
                )
                .unwrap(),
            true
        );
        let pending_entry = registry
            .pending_owner_release(GpuReservationOwnerKind::Session, "session-deleted")
            .expect("durable pending entry must be recorded");
        assert_eq!(pending_entry.reservation_ids, vec![res_a.reservation_id.clone()]);
        assert!(registry.has_pending_owner_release(
            GpuReservationOwnerKind::Session,
            "session-deleted"
        ));

        // Simulate full process restart: reopen a brand-new registry handle on the same ledger file!
        let reopened = GpuReservationRegistry::open(&ledger_path);
        assert!(reopened.has_pending_owner_release(
            GpuReservationOwnerKind::Session,
            "session-deleted"
        ));
        assert_eq!(
            reopened
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-deleted")
                .unwrap()
                .len(),
            1
        );

        // Another session reserving GPU_A automatically reconciles the durable pending release
        // and immediately acquires GPU_A without conflict!
        let res_s2 = reopened
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-2".into(),
                owner_label: "Study 2".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .expect("reserve must reconcile durable pending owner release and claim GPU_A");
        assert_eq!(res_s2.owner_id, "session-2");
        assert!(!reopened.has_pending_owner_release(
            GpuReservationOwnerKind::Session,
            "session-deleted"
        ));
        assert!(reopened
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-deleted")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn concurrent_reconcile_and_reserve_never_wipes_fresh_lease_and_request_id_prevents_same_ms_drop(
    ) {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let registry = GpuReservationRegistry::open(&ledger_path);

        // 1. Repeatedly race `reconcile_pending_releases` against `reserve` for the
        //    SAME owner_id right after `mark_owner_release_pending`: the newly reserved
        //    lease MUST ALWAYS survive and never be wiped by a stale snapshot replay!
        for iter in 0..40 {
            let old = registry
                .reserve(GpuReservationRequest {
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-race".into(),
                    owner_label: format!("Iter {iter} old"),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: None,
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: false,
                })
                .unwrap();
            assert_eq!(
                registry
                    .mark_owner_release_pending(
                        GpuReservationOwnerKind::Session,
                        "session-race",
                        None,
                    )
                    .unwrap(),
                true
            );

            let barrier = Arc::new(Barrier::new(2));
            let reg_reconcile = registry.clone();
            let bar_reconcile = barrier.clone();
            let t_reconcile = std::thread::spawn(move || {
                bar_reconcile.wait();
                reg_reconcile.reconcile_pending_releases().unwrap()
            });

            let reg_reserve = registry.clone();
            let bar_reserve = barrier.clone();
            let t_reserve = std::thread::spawn(move || {
                bar_reserve.wait();
                reg_reserve
                    .reserve(GpuReservationRequest {
                        gpu_uuid: GPU_B.into(),
                        gpu_name: "RTX 2080 Ti".into(),
                        gpu_ordinal_hint: Some(1),
                        owner_kind: GpuReservationOwnerKind::Session,
                        owner_id: "session-race".into(),
                        owner_label: format!("Iter {iter} new"),
                        api_instance_id: Some("inst-1".into()),
                        owner_generation: None,
                        ttl_ms: Some(60_000),
                        replace_owner_reservations: false,
                    })
                    .unwrap()
            });

            let _ = t_reconcile.join().unwrap();
            let fresh = t_reserve.join().unwrap();
            assert_ne!(fresh.reservation_id, old.reservation_id);

            let active = registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-race")
                .unwrap();
            assert_eq!(
                active.len(),
                1,
                "iter {iter}: concurrent reconcile+reserve must leave exactly the fresh lease, got {active:?}"
            );
            assert_eq!(
                active[0].reservation_id, fresh.reservation_id,
                "iter {iter}: stale reconcile snapshot must NEVER delete freshly committed lease"
            );
            assert!(!registry.has_pending_owner_release(
                GpuReservationOwnerKind::Session,
                "session-race"
            ));
            let _ = registry
                .release_by_owner(GpuReservationOwnerKind::Session, "session-race")
                .unwrap();
        }

        // 2. Verify two back-to-back pending marks in the same millisecond get distinct
        //    `request_id` values and exact `reservation_ids` scoping.
        let same_ms_res = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "same-ms".into(),
                owner_label: "Same MS".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(
            registry
                .mark_owner_release_pending(GpuReservationOwnerKind::Session, "same-ms", None)
                .unwrap(),
            true
        );
        let first = registry
            .pending_owner_release(GpuReservationOwnerKind::Session, "same-ms")
            .unwrap();
        assert_eq!(first.reservation_ids, vec![same_ms_res.reservation_id.clone()]);
        assert_eq!(
            registry
                .mark_owner_release_pending(GpuReservationOwnerKind::Session, "same-ms", None)
                .unwrap(),
            true
        );
        let second = registry
            .pending_owner_release(GpuReservationOwnerKind::Session, "same-ms")
            .unwrap();
        assert!(!first.request_id.is_empty());
        assert_ne!(
            first.request_id, second.request_id,
            "consecutive pending marks must carry unique request_ids even in the same millisecond"
        );
        assert_eq!(second.reservation_ids, vec![same_ms_res.reservation_id]);
        let _ = registry.reconcile_pending_releases().unwrap();
        assert!(!registry.has_pending_owner_release(GpuReservationOwnerKind::Session, "same-ms"));
    }

    #[test]
    fn two_independent_open_handles_never_delete_fresh_lease_for_same_session_id() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");

        // Strictly TWO independent `open(&path)` handles (NOT `.clone()`), simulating
        // two separate processes or subsystems sharing one on-disk reservation ledger.
        let handle_a = GpuReservationRegistry::open(&ledger_path);
        let handle_b = GpuReservationRegistry::open(&ledger_path);

        // ── Case 1: Durable disk mark on Handle A -> Handle B reconciles & reserves res_new
        //    under the EXACT SAME session ID -> Handle A reconciles/reserves: res_new MUST survive!
        let res_old = handle_a
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-reused".into(),
                owner_label: "Gen 1".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(
            handle_a
                .mark_owner_release_pending(
                    GpuReservationOwnerKind::Session,
                    "session-reused",
                    None,
                )
                .unwrap(),
            true
        );
        // Once durably persisted to disk, Handle A MUST NOT retain a duplicate RAM entry.
        assert!(
            handle_a.pending_releases_mem.lock().unwrap().is_empty(),
            "durable disk write must not duplicate pending release into Handle A RAM queue"
        );

        // Handle B reconciles disk and immediately issues a fresh lease `res_new` for the SAME session ID.
        let removed_by_b = handle_b.reconcile_pending_releases().unwrap();
        assert_eq!(removed_by_b, 1);
        let res_new = handle_b
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-reused".into(),
                owner_label: "Gen 2".into(),
                api_instance_id: Some("inst-b".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_ne!(res_new.reservation_id, res_old.reservation_id);

        // Now Handle A runs reconcile, inventory discovery, AND another reservation on GPU_B.
        assert_eq!(handle_a.reconcile_pending_releases().unwrap(), 0);
        let inv = crate::gpu_inventory::discover_host_gpus(
            &handle_a,
            &crate::gpu_inventory::GpuInventoryOptions::default(),
        );
        assert!(
            inv.active_reservations
                .iter()
                .any(|r| r.reservation_id == res_new.reservation_id),
            "Handle A inventory must preserve res_new: {:?}",
            inv.active_reservations
        );
        let other = handle_a
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-other".into(),
                owner_label: "Other".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_eq!(other.gpu_uuid, GPU_B);

        let active_reused = handle_b
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-reused")
            .unwrap();
        assert_eq!(active_reused.len(), 1);
        assert_eq!(
            active_reused[0].reservation_id, res_new.reservation_id,
            "Handle A must NEVER delete Handle B's fresh res_new for the same session ID"
        );

        // ── Case 2: Even when Handle A's durable write FAILS (placing exact `reservation_ids`
        //    into Handle A's RAM fallback), Handle B's subsequent `res_gen3` MUST STILL survive!
        handle_a.fail_next_pending_write_for_test();
        let err = handle_a
            .mark_owner_release_pending(GpuReservationOwnerKind::Session, "session-reused", None)
            .expect_err("injected pending write failure must return Err");
        assert!(matches!(err, GpuReservationError::Storage(_)));
        {
            let mem = handle_a.pending_releases_mem.lock().unwrap();
            assert_eq!(mem.len(), 1);
            assert_eq!(mem[0].reservation_ids, vec![res_new.reservation_id.clone()]);
        }

        // Handle B releases res_new and acquires res_gen3 for the exact same session ID.
        assert_eq!(
            handle_b
                .release_by_owner(GpuReservationOwnerKind::Session, "session-reused")
                .unwrap(),
            1
        );
        let res_gen3 = handle_b
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-reused".into(),
                owner_label: "Gen 3".into(),
                api_instance_id: Some("inst-b".into()),
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        assert_ne!(res_gen3.reservation_id, res_new.reservation_id);

        // Handle A reconciles its RAM fallback -> must NOT touch res_gen3 because fallback
        // is strictly scoped to `[res_new.reservation_id]`!
        assert_eq!(handle_a.reconcile_pending_releases().unwrap(), 0);
        assert!(handle_a.pending_releases_mem.lock().unwrap().is_empty());
        let active_gen3 = handle_b
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-reused")
            .unwrap();
        assert_eq!(active_gen3.len(), 1);
        assert_eq!(
            active_gen3[0].reservation_id, res_gen3.reservation_id,
            "Handle A RAM fallback scoped to res_new must NEVER delete res_gen3"
        );
    }

    #[test]
    fn two_handles_failed_release_then_other_instance_renews_same_gpu_and_session_id_never_deletes_new_lease(
    ) {
        use std::sync::Barrier;

        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let handle_a = GpuReservationRegistry::open(&ledger_path);
        let handle_b = GpuReservationRegistry::open(&ledger_path);

        // ── Part 1: Different API instance (`inst-b`) renews/reserves the EXACT SAME
        //    `(session_id, gpu_uuid)` between Handle A's failed release and Handle A's
        //    `mark_targets_release_pending` call!
        let res_old = handle_a
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-shared".into(),
                owner_label: "Instance A".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();

        let b1 = Arc::new(Barrier::new(2));
        let b2 = Arc::new(Barrier::new(2));
        let h_a = handle_a.clone();
        let b1_a = b1.clone();
        let b2_a = b2.clone();
        let res_old_id = res_old.reservation_id.clone();

        let thread_a = std::thread::spawn(move || {
            h_a.fail_next_release_for_test();
            let err = h_a
                .release_by_owner_capturing_targets(
                    GpuReservationOwnerKind::Session,
                    "session-shared",
                    None,
                    OwnerReleaseScope::default(),
                )
                .expect_err("injected release failure must fail");
            assert!(err.targets_captured);
            assert_eq!(err.captured_targets.len(), 1);
            assert_eq!(err.captured_targets[0].reservation_id, res_old_id);
            assert_eq!(
                err.captured_targets[0].owner_generation.as_deref(),
                Some("inst-a:1")
            );
            assert_eq!(
                err.captured_targets[0].api_instance_id.as_deref(),
                Some("inst-a")
            );

            // Pause between failed release and mark_targets_release_pending while Handle B acts.
            b1_a.wait();
            b2_a.wait();

            let marked = h_a
                .mark_targets_release_pending(
                    GpuReservationOwnerKind::Session,
                    "session-shared",
                    err.captured_targets,
                    None,
                )
                .unwrap();
            assert!(
                !marked,
                "stale captured target for res_old must not match inst-b's freshly minted lease"
            );
        });

        b1.wait();
        let req_inst_b = GpuReservationRequest {
            gpu_uuid: GPU_A.into(),
            gpu_name: "RTX 3080".into(),
            gpu_ordinal_hint: Some(0),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "session-shared".into(),
            owner_label: "Instance B".into(),
            api_instance_id: Some("inst-b".into()),
            owner_generation: Some("inst-b:1".into()),
            ttl_ms: Some(60_000),
            replace_owner_reservations: false,
        };
        // Cross-generation takeover WITHOUT specifying expected prior record MUST conflict!
        assert!(
            matches!(
                handle_b.reserve(req_inst_b.clone()),
                Err(GpuReservationError::Conflict { .. })
            ),
            "cross-instance renewal without expected_prior_reservation must Conflict"
        );
        let res_new = handle_b
            .reserve_replacing_prior(
                req_inst_b,
                Some(&PendingReservationTarget::from_record(&res_old)),
            )
            .unwrap();
        assert_ne!(
            res_new.reservation_id, res_old.reservation_id,
            "reserving the same (owner_id, gpu_uuid) from another api_instance_id MUST mint a fresh reservation_id"
        );
        b2.wait();
        thread_a.join().unwrap();

        assert_eq!(handle_a.reconcile_pending_releases().unwrap(), 0);
        assert_eq!(handle_b.reconcile_pending_releases().unwrap(), 0);
        let active = handle_b
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-shared")
            .unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].reservation_id, res_new.reservation_id);
        assert_eq!(active[0].api_instance_id.as_deref(), Some("inst-b"));
        assert_eq!(active[0].owner_generation.as_deref(), Some("inst-b:1"));

        // ── Part 2: Same API instance (`inst-b`), DIFFERENT `owner_generation` (`inst-b:2`),
        //    AND durable pending-write failure (RAM fallback): still mints fresh ID and NEVER
        //    deletes `inst-b:2`'s lease!
        handle_a.fail_next_release_for_test();
        let err_2 = handle_a
            .release_by_owner_capturing_targets(
                GpuReservationOwnerKind::Session,
                "session-shared",
                None,
                OwnerReleaseScope::default(),
            )
            .expect_err("injected release failure must fail");
        assert_eq!(err_2.captured_targets.len(), 1);
        assert_eq!(err_2.captured_targets[0].reservation_id, res_new.reservation_id);

        // Even while `res_new` is still present, fail the pending-write so Handle A stores
        // `[target(res_new, inst-b:1, inst-b)]` into its RAM fallback queue!
        handle_a.fail_next_pending_write_for_test();
        assert!(handle_a
            .mark_targets_release_pending(
                GpuReservationOwnerKind::Session,
                "session-shared",
                err_2.captured_targets,
                None,
            )
            .is_err());

        // Handle B advances generation on the SAME api_instance_id (`inst-b:2`) and SAME GPU!
        let res_gen2 = handle_b
            .reserve_replacing_prior(
                GpuReservationRequest {
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-shared".into(),
                    owner_label: "Instance B Gen 2".into(),
                    api_instance_id: Some("inst-b".into()),
                    owner_generation: Some("inst-b:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: false,
                },
                Some(&PendingReservationTarget::from_record(&res_new)),
            )
            .unwrap();
        assert_ne!(
            res_gen2.reservation_id, res_new.reservation_id,
            "same api_instance_id with new owner_generation MUST mint a fresh reservation_id"
        );

        // Handle A reconciles its RAM fallback: MUST NOT touch `res_gen2`!
        assert_eq!(handle_a.reconcile_pending_releases().unwrap(), 0);
        let active_gen2 = handle_b
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-shared")
            .unwrap();
        assert_eq!(active_gen2.len(), 1);
        assert_eq!(active_gen2[0].reservation_id, res_gen2.reservation_id);
        assert_eq!(active_gen2[0].owner_generation.as_deref(), Some("inst-b:2"));
    }

    #[test]
    fn reserve_with_owner_handoff_detailed_and_rollback_owner_handoff_restores_exact_prior_records()
    {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        let res_old = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-old".into(),
                owner_label: "Old".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: Some("inst-1:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        let outcome = registry
            .reserve_with_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_A.into(),
                    gpu_name: "RTX 3080".into(),
                    gpu_ordinal_hint: Some(0),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new".into(),
                    owner_label: "New".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: Some("inst-1:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((GpuReservationOwnerKind::Session, "session-old")),
            )
            .unwrap();
        assert_eq!(outcome.replaced_records, vec![res_old.clone()]);
        assert_eq!(outcome.record.owner_id, "session-new");
        assert!(registry
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-old")
            .unwrap()
            .is_empty());

        registry
            .rollback_owner_handoff(
                &outcome.record.reservation_id,
                "session-new",
                outcome.replaced_records,
            )
            .unwrap();

        let restored = registry.list_active().unwrap();
        assert_eq!(restored, vec![res_old]);
        assert!(registry
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-new")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn cross_gpu_rollback_owner_handoff_conflict_still_removes_new_lease() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        // 1. session-old holds GPU_A.
        let res_old = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-old".into(),
                owner_label: "Old".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: Some("inst-1:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // 2. Cross-GPU replace: session-new claims GPU_B while atomically releasing session-old's GPU_A.
        let outcome = registry
            .reserve_with_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new".into(),
                    owner_label: "New".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: Some("inst-1:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((GpuReservationOwnerKind::Session, "session-old")),
            )
            .unwrap();
        assert_eq!(outcome.replaced_records, vec![res_old]);

        // 3. Before rollback runs, session-c legitimately reserves the newly freed GPU_A.
        let res_c = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-c".into(),
                owner_label: "Third Party".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: Some("inst-2:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // 4. Rollback returns Conflict for GPU_A, BUT MUST commit removal of session-new's GPU_B!
        let err = registry
            .rollback_owner_handoff(
                &outcome.record.reservation_id,
                "session-new",
                outcome.replaced_records,
            )
            .expect_err("restoring GPU_A held by session-c must report Conflict");
        match err {
            GpuReservationError::Conflict { gpu_uuid, held_by } => {
                assert_eq!(gpu_uuid, GPU_A);
                assert_eq!(held_by.owner_id, "session-c");
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert!(
            registry
                .list_active_for_owner(GpuReservationOwnerKind::Session, "session-new")
                .unwrap()
                .is_empty(),
            "aborted replacement session-new MUST NOT leak GPU_B when prior GPU_A conflicted"
        );
        assert_eq!(
            registry.list_active().unwrap(),
            vec![res_c],
            "only session-c's GPU_A lease may remain active"
        );
    }

    #[test]
    fn mark_targets_preserves_prior_ram_fallback_and_legacy_reservation_ids_on_merge() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let registry = GpuReservationRegistry::open(&ledger_path);

        // Owner holds BOTH GPU_A (T1) and GPU_B (T2).
        let res_1 = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-multi".into(),
                owner_label: "Multi".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        let res_2 = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-multi".into(),
                owner_label: "Multi".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();

        // Fail durable write for T1 -> T1 is retained in RAM fallback.
        registry.fail_next_pending_write_for_test();
        assert!(registry
            .mark_targets_release_pending(
                GpuReservationOwnerKind::Session,
                "session-multi",
                vec![PendingReservationTarget::from_record(&res_1)],
                None,
            )
            .is_err());
        assert_eq!(registry.pending_releases_mem.lock().unwrap().len(), 1);

        // Now durably mark ONLY T2: prior unpersisted RAM fallback T1 MUST be merged
        // into the durable ledger (NOT wiped!), so a fresh reopened handle reconciles BOTH!
        assert_eq!(
            registry
                .mark_targets_release_pending(
                    GpuReservationOwnerKind::Session,
                    "session-multi",
                    vec![PendingReservationTarget::from_record(&res_2)],
                    None,
                )
                .unwrap(),
            true
        );
        assert!(registry.pending_releases_mem.lock().unwrap().is_empty());

        let reopened = GpuReservationRegistry::open(&ledger_path);
        assert_eq!(reopened.reconcile_pending_releases().unwrap(), 2);
        assert!(reopened.list_active().unwrap().is_empty());

        // Legacy `reservation_ids`-only entry merged with a newer targeted entry MUST
        // STILL match the legacy reservation_id while keeping strict target matching!
        let mut list = vec![PendingOwnerRelease {
            request_id: "legacy-req".into(),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "session-legacy".into(),
            reservation_ids: vec!["legacy-res-id".into()],
            targets: Vec::new(),
            keep_reservation_id: None,
            requested_at_unix_ms: 100,
        }];
        let targeted_record = GpuReservationRecord {
            reservation_id: "targeted-res-id".into(),
            gpu_uuid: GPU_B.into(),
            gpu_name: "RTX B".into(),
            gpu_ordinal_hint: Some(1),
            owner_kind: GpuReservationOwnerKind::Session,
            owner_id: "session-legacy".into(),
            owner_label: "Targeted".into(),
            api_instance_id: Some("inst-a".into()),
            owner_generation: Some("inst-a:1".into()),
            host_pid: None,
            boot_id: None,
            pid_namespace_id: None,
            created_at_unix_ms: 100,
            heartbeat_at_unix_ms: 100,
            expires_at_unix_ms: 999_999,
        };
        upsert_pending_release(
            &mut list,
            PendingOwnerRelease {
                request_id: "new-req".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-legacy".into(),
                reservation_ids: vec!["targeted-res-id".into()],
                targets: vec![PendingReservationTarget::from_record(&targeted_record)],
                keep_reservation_id: None,
                requested_at_unix_ms: 200,
            },
        );
        let merged = &list[0];
        let mut legacy_rec = targeted_record.clone();
        legacy_rec.reservation_id = "legacy-res-id".into();
        assert!(
            reservation_matches_pending(&legacy_rec, merged),
            "merged entry must continue matching legacy untargeted reservation_id"
        );
        assert!(
            reservation_matches_pending(&targeted_record, merged),
            "merged entry must match exact target"
        );
        let mut different_inst_same_id = targeted_record.clone();
        different_inst_same_id.api_instance_id = Some("inst-b".into());
        assert!(
            !reservation_matches_pending(&different_inst_same_id, merged),
            "strict targeted reservation_id must NOT fall back to bare ID match for a different api_instance_id"
        );
    }

    #[test]
    fn rollback_owner_handoff_same_owner_id_newer_generation_preserves_newer_owner_and_removes_aborted_lease(
    ) {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let handle_a = GpuReservationRegistry::open(&ledger_path);
        let handle_b = GpuReservationRegistry::open(&ledger_path);

        // 1. Old Gen A (`session-shared`, `inst-a:1`) holds GPU_A.
        let res_old = handle_a
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-shared".into(),
                owner_label: "Old Gen A".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // 2. Scoped cross-GPU handoff: `session-new` acquires GPU_B while replacing
        //    `session-shared` ONLY in scope `inst-a:1`.
        let outcome = handle_a
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new".into(),
                    owner_label: "Replacement".into(),
                    api_instance_id: Some("inst-a".into()),
                    owner_generation: Some("inst-a:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-shared",
                    OwnerReleaseScope::from_scope_epoch("inst-a:1"),
                )),
                None,
            )
            .unwrap();
        assert_eq!(outcome.replaced_records, vec![res_old]);

        // 3. Before rollback runs, New Gen B with the EXACT SAME `owner_id`
        //    (`session-shared`, `inst-b:9`) legitimately reserves the freed GPU_A!
        let res_newer_same_id = handle_b
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-shared".into(),
                owner_label: "New Gen B".into(),
                api_instance_id: Some("inst-b".into()),
                owner_generation: Some("inst-b:9".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // 4. Rollback MUST remove aborted `session-new` on GPU_B, MUST NOT duplicate
        //    or overwrite New Gen B on GPU_A, and MUST return Conflict naming New Gen B!
        let new_target = PendingReservationTarget::from_record(&outcome.record);
        let err = handle_a
            .rollback_owner_handoff_target(
                &new_target,
                GpuReservationOwnerKind::Session,
                "session-new",
                outcome.replaced_records,
            )
            .expect_err("same owner_id in a newer generation on GPU_A MUST conflict during rollback");
        match err {
            GpuReservationError::Conflict { gpu_uuid, held_by } => {
                assert_eq!(gpu_uuid, GPU_A);
                assert_eq!(held_by.reservation_id, res_newer_same_id.reservation_id);
                assert_eq!(held_by.owner_generation.as_deref(), Some("inst-b:9"));
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(
            handle_b.list_active().unwrap(),
            vec![res_newer_same_id],
            "rollback must commit removal of aborted GPU_B and preserve ONLY New Gen B on GPU_A without duplicates"
        );
    }

    #[test]
    fn restore_record_and_replacing_exact_spare_same_owner_id_other_generation_and_other_gpu() {
        let dir = tempfile::tempdir().unwrap();
        let registry = GpuReservationRegistry::open(dir.path().join("gpu-reservations.v1.json"));

        // New Gen B (`session-shared`, `inst-b:2`) holds BOTH GPU_A and GPU_B.
        let gen_b_a = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-shared".into(),
                owner_label: "New Gen B".into(),
                api_instance_id: Some("inst-b".into()),
                owner_generation: Some("inst-b:2".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        let gen_b_b = registry
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-shared".into(),
                owner_label: "New Gen B".into(),
                api_instance_id: Some("inst-b".into()),
                owner_generation: Some("inst-b:2".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();

        // Stale Old Gen A (`session-shared`, `inst-a:1`) tries to restore its prior GPU_A record!
        let mut stale_old = gen_b_a.clone();
        stale_old.reservation_id = "gpu-res-old-gen-a".into();
        stale_old.api_instance_id = Some("inst-a".into());
        stale_old.owner_generation = Some("inst-a:1".into());

        assert!(
            matches!(
                registry.restore_record(stale_old.clone(), None),
                Err(GpuReservationError::Conflict { .. })
            ),
            "restore_record must reject restoring Old Gen A over New Gen B of the same owner_id"
        );
        assert!(
            matches!(
                registry.restore_record_replacing_exact(stale_old.clone(), None),
                Err(GpuReservationError::Conflict { .. })
            ),
            "restore_record_replacing_exact must reject restoring Old Gen A over New Gen B"
        );

        // Even when restoring a matching record in place on GPU_A, GPU_B MUST NOT be wiped!
        let mut updated_b_a = gen_b_a.clone();
        updated_b_a.owner_label = "Restored B A".into();
        registry
            .restore_record_replacing_exact(
                updated_b_a.clone(),
                Some(&PendingReservationTarget::from_record(&gen_b_a)),
            )
            .unwrap();
        let active = registry
            .list_active_for_owner(GpuReservationOwnerKind::Session, "session-shared")
            .unwrap();
        assert_eq!(active.len(), 2);
        assert!(active.contains(&updated_b_a));
        assert!(active.contains(&gen_b_b));
    }

    #[test]
    fn pending_handoff_rollback_recovery_persists_both_ends_and_reconciles_with_and_without_conflict()
    {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let handle_a = GpuReservationRegistry::open(&ledger_path);

        // 1. Old session holds GPU_A -> cross-GPU handoff to session-new on GPU_B.
        let res_old = handle_a
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-old".into(),
                owner_label: "Old".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let outcome = handle_a
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new".into(),
                    owner_label: "New".into(),
                    api_instance_id: Some("inst-a".into()),
                    owner_generation: Some("inst-a:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-old",
                    OwnerReleaseScope::from_scope_epoch("inst-a:1"),
                )),
                None,
            )
            .unwrap();

        // 2. Inject rollback failure -> persist durable PendingHandoffRollback covering BOTH ends!
        handle_a.fail_next_rollback_for_test();
        let new_target = PendingReservationTarget::from_record(&outcome.record);
        assert!(matches!(
            handle_a.rollback_owner_handoff_target(
                &new_target,
                GpuReservationOwnerKind::Session,
                "session-new",
                outcome.replaced_records.clone(),
            ),
            Err(GpuReservationError::Storage(_))
        ));
        assert!(handle_a
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rec-1".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-new".into(),
                remove_target: new_target.clone(),
                restore_records: outcome.replaced_records.clone(),
                conflict_detail: Some("storage failure".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .unwrap());

        // 3. Reopen handle -> durable recovery exists and reconciles BOTH ends cleanly!
        let handle_b = GpuReservationRegistry::open(&ledger_path);
        assert_eq!(handle_b.pending_handoff_rollbacks().len(), 1);
        assert_eq!(handle_b.reconcile_pending_releases().unwrap(), 1);
        assert!(handle_b.pending_handoff_rollbacks().is_empty());
        assert_eq!(handle_b.list_active().unwrap(), vec![res_old.clone()]);

        // 4. Case B: If another generation claims GPU_A before deferred rollback reconciles,
        //    reconcile removes aborted GPU_B and preserves the newer GPU_A owner without duplicate!
        let outcome2 = handle_b
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new-2".into(),
                    owner_label: "New 2".into(),
                    api_instance_id: Some("inst-b".into()),
                    owner_generation: Some("inst-b:3".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-old",
                    OwnerReleaseScope::from_scope_epoch("inst-a:1"),
                )),
                None,
            )
            .unwrap();
        let newer_same_id = handle_b
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-old".into(),
                owner_label: "Newer Same ID".into(),
                api_instance_id: Some("inst-c".into()),
                owner_generation: Some("inst-c:9".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        assert!(handle_b
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rec-2".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-new-2".into(),
                remove_target: PendingReservationTarget::from_record(&outcome2.record),
                restore_records: outcome2.replaced_records,
                conflict_detail: Some("storage failure 2".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .unwrap());
        assert_eq!(handle_b.reconcile_pending_releases().unwrap(), 1);
        assert_eq!(
            handle_b.list_active().unwrap(),
            vec![newer_same_id],
            "deferred rollback reconcile must remove aborted GPU_B and preserve newer GPU_A owner without duplicate"
        );

        // 5. Case C: If BOTH a `PendingHandoffRollback` (to restore R_old) AND a subsequent
        //    explicit `PendingOwnerRelease` (to release R_old) are queued before reconciliation,
        //    `apply_pending_handoff_rollbacks` MUST run BEFORE `apply_pending_owner_releases`
        //    so the explicitly released R_old is NEVER resurrected!
        let _ = handle_b.release_by_owner(GpuReservationOwnerKind::Session, "session-old");
        let r_old = handle_b
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3080".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-rel-order".into(),
                owner_label: "Old".into(),
                api_instance_id: Some("inst-a".into()),
                owner_generation: Some("inst-a:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let outcome3 = handle_b
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-new-3".into(),
                    owner_label: "New 3".into(),
                    api_instance_id: Some("inst-a".into()),
                    owner_generation: Some("inst-a:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-rel-order",
                    OwnerReleaseScope::from_scope_epoch("inst-a:1"),
                )),
                None,
            )
            .unwrap();
        // Queue a rollback wanting to restore `r_old` AND an explicit owner release for `r_old`.
        assert!(handle_b
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rec-3".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-new-3".into(),
                remove_target: PendingReservationTarget::from_record(&outcome3.record),
                restore_records: vec![r_old.clone()],
                conflict_detail: Some("storage failure 3".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .unwrap());
        {
            // Insert explicit `PendingOwnerRelease` targeting `r_old` directly in the ledger
            // (as occurs if a later DELETE queued release of `r_old` before reconciliation ran).
            let r_old_target = PendingReservationTarget::from_record(&r_old);
            handle_b
                .with_locked_doc(true, |doc| {
                    upsert_pending_release(
                        &mut doc.pending_owner_releases,
                        PendingOwnerRelease {
                            request_id: "explicit-rel-r-old".into(),
                            owner_kind: GpuReservationOwnerKind::Session,
                            owner_id: "session-rel-order".into(),
                            reservation_ids: vec![r_old_target.reservation_id.clone()],
                            targets: vec![r_old_target],
                            keep_reservation_id: None,
                            requested_at_unix_ms: now_unix_ms(),
                        },
                    );
                    Ok(((), true))
                })
                .unwrap();
        }
        let _ = handle_b.reconcile_pending_releases().unwrap();
        assert!(
            handle_b.list_active().unwrap().is_empty(),
            "explicit PendingOwnerRelease for r_old MUST win over earlier PendingHandoffRollback and never resurrect r_old"
        );
    }

    #[test]
    fn release_prunes_pending_handoff_rollback_restore_records_and_unified_extra_target() {
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let reg = GpuReservationRegistry::open(&ledger_path);

        // 1. Seed session A on GPU_A, hand off to session B on GPU_B, then persist
        //    a PendingHandoffRollback restoring A on GPU_A and removing aborted GPU_B.
        let lease_a = reg
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3090".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-a".into(),
                owner_label: "Session A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: Some("inst-1:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let handoff_b = reg
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-b".into(),
                    owner_label: "Session B".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: Some("inst-1:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-a",
                    OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                )),
                None,
            )
            .unwrap();
        assert!(reg
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rb-prune-1".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-b".into(),
                remove_target: PendingReservationTarget::from_record(&handoff_b.record),
                restore_records: vec![lease_a.clone()],
                conflict_detail: Some("post-handoff failure".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .unwrap());

        // 2. Directly release session-a WITHOUT inserting any PendingOwnerRelease.
        //    This MUST prune session-a from `pending_handoff_rollbacks[*].restore_records`
        //    on disk while keeping `remove_target` for aborted GPU_B intact!
        let _ = reg
            .release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                "session-a",
                None,
                OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                &[],
            )
            .unwrap();

        // 3. Reopen ledger fresh from disk: BOTH GPU_A and abandoned GPU_B are
        //    already freed atomically inside the direct release transaction, and
        //    reconcile keeps both free (session-a NEVER resurrects)!
        let reopened = GpuReservationRegistry::open(&ledger_path);
        assert!(
            reopened.list_active().unwrap().is_empty(),
            "direct release must execute remove_target for abandoned GPU_B and prune session-a"
        );
        assert!(
            reopened.pending_handoff_rollbacks().is_empty(),
            "fully executed handoff rollback must be cleared from disk"
        );
        let _ = reopened.reconcile_pending_releases().unwrap();
        assert!(
            reopened.list_active().unwrap().is_empty(),
            "both GPU_A and GPU_B must remain free after reconcile; session-a must NEVER resurrect"
        );
        assert!(reopened.pending_handoff_rollbacks().is_empty());

        // 4. Unified single-transaction release: release own-generation + exact adopted
        //    legacy target in ONE call while strictly sparing a newer generation of the same owner.
        let legacy = reopened
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3090".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-c".into(),
                owner_label: "Legacy C".into(),
                api_instance_id: None,
                owner_generation: None,
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        let newer = reopened
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_B.into(),
                gpu_name: "RTX 2080 Ti".into(),
                gpu_ordinal_hint: Some(1),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-c".into(),
                owner_label: "Newer C".into(),
                api_instance_id: Some("inst-other".into()),
                owner_generation: Some("inst-other:9".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: false,
            })
            .unwrap();
        let legacy_target = PendingReservationTarget::from_record(&legacy);
        let removed = reopened
            .release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                "session-c",
                None,
                OwnerReleaseScope::from_scope_epoch("inst-1:5"),
                std::slice::from_ref(&legacy_target),
            )
            .unwrap();
        assert_eq!(removed, 1);
        let remaining = reopened.list_active().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].reservation_id, newer.reservation_id);
    }

    #[test]
    fn two_handle_ram_rollback_and_failed_direct_release_never_resurrect_deleted_session_after_other_release() {
        const GPU_C: &str = "GPU-cccccccc-cccc-cccc-cccc-cccccccccccc";
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let handle_1 = GpuReservationRegistry::open(&ledger_path);
        let handle_2 = GpuReservationRegistry::open(&ledger_path);

        // 1. handle_1 reserves GPU_A for session-a, hands off to session-b on GPU_B.
        let lease_a = handle_1
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 3090".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-a".into(),
                owner_label: "Session A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: Some("inst-1:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let handoff_b = handle_1
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 2080 Ti".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-b".into(),
                    owner_label: "Session B".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: Some("inst-1:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-a",
                    OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                )),
                None,
            )
            .unwrap();

        // 2. Rollback persistence FAILS on disk -> PendingHandoffRollback(restore=[A], remove=B)
        //    sits ONLY in handle_1's RAM fallback (`pending_handoff_rollbacks_mem`).
        handle_1.fail_next_pending_write_for_test();
        assert!(handle_1
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rb-ram-only".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-b".into(),
                remove_target: PendingReservationTarget::from_record(&handoff_b.record),
                restore_records: vec![lease_a.clone()],
                conflict_detail: Some("storage outage during rollback write".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .is_err());

        // Verify capture_owner_targets_for_retirement sees RAM rollback too (P1 #7)!
        let retirement_targets = handle_1
            .capture_owner_targets_for_retirement(
                GpuReservationOwnerKind::Session,
                "session-a",
                OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                &[],
            )
            .unwrap();
        assert_eq!(retirement_targets.len(), 1);
        assert_eq!(retirement_targets[0].reservation_id, lease_a.reservation_id);

        // 3. DELETE on handle_1 fails direct release, captures [A] from RAM rollback,
        //    and calls `mark_targets_release_pending`.
        handle_1.fail_next_release_for_test();
        let attempt_err = handle_1
            .release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                "session-a",
                None,
                OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                &[],
            )
            .expect_err("direct release must fail under fault injection");
        assert!(attempt_err.targets_captured);
        assert_eq!(attempt_err.captured_targets.len(), 1);
        let _ = handle_1
            .mark_targets_release_pending(
                GpuReservationOwnerKind::Session,
                "session-a",
                attempt_err.captured_targets,
                None,
            )
            .unwrap();

        // 4. handle_2 reserves and releases unrelated session-c on GPU_C, triggering global
        //    `prune_satisfied_pending_releases` on the shared ledger file.
        let lease_c = handle_2
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_C.into(),
                gpu_name: "RTX 4090".into(),
                gpu_ordinal_hint: Some(2),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-c".into(),
                owner_label: "Session C".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: Some("inst-2:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let _ = handle_2
            .release(&lease_c.reservation_id, Some("session-c"))
            .unwrap();

        // 5. Reconcile on BOTH handles: session-a MUST NEVER resurrect and aborted GPU_B is freed!
        let _ = handle_1.reconcile_pending_releases().unwrap();
        let _ = handle_2.reconcile_pending_releases().unwrap();
        assert!(
            handle_2.list_active().unwrap().is_empty(),
            "session-a MUST NEVER be resurrected and aborted GPU_B must be freed"
        );
        assert!(handle_2.pending_handoff_rollbacks().is_empty());
    }

    #[test]
    fn succeeding_direct_release_executes_ram_handoff_rollback_remove_target_without_touching_other_owner()
    {
        const GPU_C: &str = "GPU-33333333-3333-3333-3333-333333333333";
        let dir = tempfile::tempdir().unwrap();
        let ledger_path = dir.path().join("gpu-reservations.v1.json");
        let handle_1 = GpuReservationRegistry::open(&ledger_path);

        // 1. Session A holds GPU_A, and unrelated Session C holds GPU_C.
        let lease_a = handle_1
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_A.into(),
                gpu_name: "RTX 4090".into(),
                gpu_ordinal_hint: Some(0),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-a".into(),
                owner_label: "Session A".into(),
                api_instance_id: Some("inst-1".into()),
                owner_generation: Some("inst-1:1".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();
        let lease_c = handle_1
            .reserve(GpuReservationRequest {
                gpu_uuid: GPU_C.into(),
                gpu_name: "RTX 4090".into(),
                gpu_ordinal_hint: Some(2),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: "session-c".into(),
                owner_label: "Session C".into(),
                api_instance_id: Some("inst-2".into()),
                owner_generation: Some("inst-2:9".into()),
                ttl_ms: Some(60_000),
                replace_owner_reservations: true,
            })
            .unwrap();

        // 2. Handoff A -> B reserves GPU_B and drops A from disk, then rollback write fails so
        //    `remove_target: B@GPU_B` + `restore_records: [A@GPU_A]` sit ONLY in handle_1's RAM.
        let handoff_b = handle_1
            .reserve_with_scoped_owner_handoff_detailed(
                GpuReservationRequest {
                    gpu_uuid: GPU_B.into(),
                    gpu_name: "RTX 4090".into(),
                    gpu_ordinal_hint: Some(1),
                    owner_kind: GpuReservationOwnerKind::Session,
                    owner_id: "session-b".into(),
                    owner_label: "Session B".into(),
                    api_instance_id: Some("inst-1".into()),
                    owner_generation: Some("inst-1:2".into()),
                    ttl_ms: Some(60_000),
                    replace_owner_reservations: true,
                },
                Some((
                    GpuReservationOwnerKind::Session,
                    "session-a",
                    OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                )),
                None,
            )
            .unwrap();
        handle_1.fail_next_pending_write_for_test();
        assert!(handle_1
            .record_handoff_rollback_recovery(PendingHandoffRollback {
                recovery_id: "rb-ram-remove-target".into(),
                owner_kind: GpuReservationOwnerKind::Session,
                new_owner_id: "session-b".into(),
                remove_target: PendingReservationTarget::from_record(&handoff_b.record),
                restore_records: vec![lease_a.clone()],
                conflict_detail: Some("storage outage during rollback write".into()),
                recorded_at_unix_ms: now_unix_ms(),
            })
            .is_err());

        // 3. Public DELETE of session-a SUCCEEDS directly (no release failure!).
        let _ = handle_1
            .release_by_owner_capturing_targets_with_extra(
                GpuReservationOwnerKind::Session,
                "session-a",
                None,
                OwnerReleaseScope::from_scope_epoch("inst-1:1"),
                &[],
            )
            .expect("direct release of session-a must succeed");

        // 4. Reopen ledger independently from disk WITHOUT calling reconcile:
        //    BOTH old GPU_A and abandoned new GPU_B must be free, while Session C on GPU_C is untouched!
        let fresh = GpuReservationRegistry::open(&ledger_path);
        let active = fresh.list_active().unwrap();
        assert_eq!(
            active.len(),
            1,
            "only unrelated Session C should remain active, got {active:?}"
        );
        assert_eq!(active[0].reservation_id, lease_c.reservation_id);
        assert_eq!(active[0].owner_id, "session-c");
        assert_eq!(active[0].gpu_uuid, GPU_C);
        assert!(
            fresh.pending_handoff_rollbacks().is_empty(),
            "abandoned rollback must be completely executed and cleared"
        );
        assert!(
            handle_1.pending_handoff_rollbacks().is_empty(),
            "handle_1 RAM rollback queue must be cleared on commit"
        );
    }
}
