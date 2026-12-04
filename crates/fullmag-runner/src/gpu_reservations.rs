//! Cross-process durable GPU reservation registry (ADR 0090).
//!
//! Coordinates exclusive GPU leases across Control Room instances (ADR 0069),
//! standalone Python scripts, CLI invocations, and compute workers using an
//! atomic, file-locked JSON ledger under the resolved project storage root.
//! Expired leases and leases owned by dead local processes in the same boot and
//! PID namespace are pruned automatically under the lock.

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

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
    pub ttl_ms: Option<u64>,
    /// When true, atomically releases any prior reservation held by the exact
    /// same `(owner_kind, owner_id)` before binding the newly requested GPU.
    pub replace_owner_reservations: bool,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
struct GpuReservationLedgerDoc {
    schema_version: String,
    updated_at_unix_ms: u64,
    #[serde(default)]
    reservations: Vec<GpuReservationRecord>,
}

impl Default for GpuReservationLedgerDoc {
    fn default() -> Self {
        Self {
            schema_version: GPU_RESERVATIONS_SCHEMA_V1.to_string(),
            updated_at_unix_ms: now_unix_ms(),
            reservations: Vec::new(),
        }
    }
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
    fail_next_releases: Arc<AtomicUsize>,
}

impl GpuReservationRegistry {
    /// Open a file-backed registry at the given explicit JSON file path.
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self {
            backing: RegistryBacking::File(path.into()),
            fail_next_releases: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Create an isolated in-memory registry (primarily for unit tests).
    pub fn in_memory() -> Self {
        Self {
            backing: RegistryBacking::Memory(Arc::new(Mutex::new(
                GpuReservationLedgerDoc::default(),
            ))),
            fail_next_releases: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Fault-injection hook for tests: causes the next `release` or
    /// `release_by_owner` call to fail with `GpuReservationError::Storage`.
    #[doc(hidden)]
    pub fn fail_next_release_for_test(&self) {
        self.fail_next_releases.fetch_add(1, Ordering::AcqRel);
    }

    fn consume_injected_release_failure(&self) -> Result<(), GpuReservationError> {
        let injected = self
            .fail_next_releases
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_sub(1)
            })
            .is_ok();
        if injected {
            return Err(GpuReservationError::Storage(
                "injected GPU reservation release failure".into(),
            ));
        }
        Ok(())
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
        let now = now_unix_ms();

        self.with_locked_doc(true, |doc| {
            prune_stale_records(doc, now);

            let is_replaced_owner = |r: &GpuReservationRecord| {
                replaced_owner.is_some_and(|(kind, id)| r.owner_kind == kind && r.owner_id == id)
            };

            // Check for conflict with any OTHER owner (excluding the atomically replaced owner)
            // BEFORE modifying `doc.reservations` so failed handoffs leave the old record intact.
            if let Some(existing) = doc.reservations.iter().find(|r| {
                r.gpu_uuid == gpu_uuid && r.owner_id != request.owner_id && !is_replaced_owner(r)
            }) {
                return Err(GpuReservationError::Conflict {
                    gpu_uuid: gpu_uuid.clone(),
                    held_by: Box::new(existing.clone()),
                });
            }

            // If this exact owner already holds this exact GPU with the same kind, renew in place.
            if let Some(idx) = doc.reservations.iter().position(|r| {
                r.gpu_uuid == gpu_uuid
                    && r.owner_id == request.owner_id
                    && r.owner_kind == request.owner_kind
            }) {
                let renewed = {
                    let existing = &mut doc.reservations[idx];
                    existing.gpu_name = request.gpu_name.clone();
                    existing.gpu_ordinal_hint = request.gpu_ordinal_hint;
                    existing.owner_label = request.owner_label.clone();
                    existing.api_instance_id = request.api_instance_id.clone();
                    existing.heartbeat_at_unix_ms = now;
                    existing.expires_at_unix_ms = now.saturating_add(ttl_ms);
                    existing.host_pid = Some(std::process::id());
                    existing.boot_id = current_boot_id();
                    existing.pid_namespace_id = current_pid_namespace_id();
                    existing.clone()
                };
                if let Some((old_kind, old_id)) = replaced_owner {
                    if !(old_kind == request.owner_kind && old_id == request.owner_id) {
                        doc.reservations
                            .retain(|r| !(r.owner_kind == old_kind && r.owner_id == old_id));
                    }
                }
                doc.updated_at_unix_ms = now;
                return Ok((renewed, true));
            }

            if let Some((old_kind, old_id)) = replaced_owner {
                doc.reservations
                    .retain(|r| !(r.owner_kind == old_kind && r.owner_id == old_id));
            }
            if request.replace_owner_reservations {
                doc.reservations.retain(|r| {
                    !(r.owner_kind == request.owner_kind && r.owner_id == request.owner_id)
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
                host_pid: Some(std::process::id()),
                boot_id: current_boot_id(),
                pid_namespace_id: current_pid_namespace_id(),
                created_at_unix_ms: now,
                heartbeat_at_unix_ms: now,
                expires_at_unix_ms: now.saturating_add(ttl_ms),
            };
            doc.reservations.push(record.clone());
            doc.updated_at_unix_ms = now;
            Ok((record, true))
        })
    }

    /// Atomically restore an exact prior reservation record (for transactional rollback
    /// when a follow-up scene commit fails), optionally removing `replaced_owner`'s records.
    ///
    /// Returns [`GpuReservationError::Conflict`] without mutating the ledger if another
    /// owner (other than `replaced_owner`) already holds `record.gpu_uuid`.
    pub fn restore_record(
        &self,
        record: GpuReservationRecord,
        replaced_owner: Option<(GpuReservationOwnerKind, &str)>,
    ) -> Result<(), GpuReservationError> {
        let now = now_unix_ms();
        self.with_locked_doc(true, |doc| {
            prune_stale_records(doc, now);
            let is_replaced_owner = |r: &GpuReservationRecord| {
                replaced_owner.is_some_and(|(kind, id)| r.owner_kind == kind && r.owner_id == id)
            };
            if let Some(existing) = doc.reservations.iter().find(|r| {
                r.gpu_uuid == record.gpu_uuid
                    && r.owner_id != record.owner_id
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
            doc.reservations.retain(|r| {
                !(r.owner_kind == record.owner_kind && r.owner_id == record.owner_id)
            });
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
        let now = now_unix_ms();
        self.with_locked_doc(true, |doc| {
            prune_stale_records(doc, now);
            let Some(record) = doc
                .reservations
                .iter_mut()
                .find(|r| r.reservation_id == reservation_id && r.owner_id == owner_id)
            else {
                return Err(GpuReservationError::NotFound {
                    reservation_id: reservation_id.to_string(),
                });
            };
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
        self.with_locked_doc(true, |doc| {
            let mut changed = prune_stale_records(doc, now);
            let pos = doc.reservations.iter().position(|r| {
                r.reservation_id == reservation_id
                    && expected_owner_id.map_or(true, |owner| r.owner_id == owner)
            });
            let removed = pos.map(|idx| {
                changed = true;
                doc.updated_at_unix_ms = now;
                doc.reservations.remove(idx)
            });
            Ok((removed, changed))
        })
    }

    /// Release all reservations owned by `(owner_kind, owner_id)`.
    pub fn release_by_owner(
        &self,
        owner_kind: GpuReservationOwnerKind,
        owner_id: &str,
    ) -> Result<usize, GpuReservationError> {
        self.consume_injected_release_failure()?;
        let now = now_unix_ms();
        self.with_locked_doc(true, |doc| {
            let mut changed = prune_stale_records(doc, now);
            let before = doc.reservations.len();
            doc.reservations
                .retain(|r| !(r.owner_kind == owner_kind && r.owner_id == owner_id));
            let removed = before.saturating_sub(doc.reservations.len());
            if removed > 0 {
                changed = true;
                doc.updated_at_unix_ms = now;
            }
            Ok((removed, changed))
        })
    }

    /// Release all session reservations belonging to one API instance (e.g. on clean shutdown).
    pub fn release_by_api_instance(
        &self,
        api_instance_id: &str,
    ) -> Result<usize, GpuReservationError> {
        let now = now_unix_ms();
        self.with_locked_doc(true, |doc| {
            let mut changed = prune_stale_records(doc, now);
            let before = doc.reservations.len();
            doc.reservations
                .retain(|r| r.api_instance_id.as_deref() != Some(api_instance_id));
            let removed = before.saturating_sub(doc.reservations.len());
            if removed > 0 {
                changed = true;
                doc.updated_at_unix_ms = now;
            }
            Ok((removed, changed))
        })
    }

    fn with_locked_doc<T, F>(
        &self,
        create_parent: bool,
        f: F,
    ) -> Result<T, GpuReservationError>
    where
        F: FnOnce(&mut GpuReservationLedgerDoc) -> Result<(T, bool), GpuReservationError>,
    {
        match &self.backing {
            RegistryBacking::Memory(mutex) => {
                let mut guard = mutex
                    .lock()
                    .map_err(|_| GpuReservationError::Storage("memory lock poisoned".into()))?;
                let (result, _changed) = f(&mut guard)?;
                Ok(result)
            }
            RegistryBacking::File(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.exists() {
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
                            return Ok(result);
                        }
                    }
                }
                let lock_path = PathBuf::from(format!("{}.lock", path.display()));
                let lock_file = OpenOptions::new()
                    .create(true)
                    .read(true)
                    .write(true)
                    .open(&lock_path)
                    .map_err(|e| {
                        GpuReservationError::Storage(format!(
                            "failed to open lock file '{}': {e}",
                            lock_path.display()
                        ))
                    })?;
                let _guard = acquire_exclusive_file_lock(&lock_file)?;

                let mut doc = read_doc_or_default(path)?;
                let (result, changed) = f(&mut doc)?;
                if changed {
                    write_doc_atomic(path, &doc)?;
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

fn read_doc_or_default(path: &Path) -> Result<GpuReservationLedgerDoc, GpuReservationError> {
    if !path.exists() {
        return Ok(GpuReservationLedgerDoc::default());
    }
    let mut contents = String::new();
    let mut file = File::open(path).map_err(|e| {
        GpuReservationError::Storage(format!("failed to read '{}': {e}", path.display()))
    })?;
    file.read_to_string(&mut contents).map_err(|e| {
        GpuReservationError::Storage(format!("failed to read '{}': {e}", path.display()))
    })?;
    if contents.trim().is_empty() {
        return Ok(GpuReservationLedgerDoc::default());
    }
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

struct FileLockGuard<'a> {
    #[cfg(unix)]
    file: &'a File,
    #[cfg(not(unix))]
    _phantom: std::marker::PhantomData<&'a File>,
}

#[cfg(unix)]
fn acquire_exclusive_file_lock(file: &File) -> Result<FileLockGuard<'_>, GpuReservationError> {
    use std::os::unix::io::AsRawFd;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) };
    if rc != 0 {
        return Err(GpuReservationError::Storage(format!(
            "flock LOCK_EX failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(FileLockGuard { file })
}

#[cfg(unix)]
impl Drop for FileLockGuard<'_> {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            let _ = libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

#[cfg(not(unix))]
fn acquire_exclusive_file_lock(_file: &File) -> Result<FileLockGuard<'_>, GpuReservationError> {
    Ok(FileLockGuard {
        _phantom: std::marker::PhantomData,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GPU_A: &str = "GPU-612c7813-b39f-703a-ec5d-547d79d3fe9f";
    const GPU_B: &str = "GPU-29800bbf-865d-2464-c143-8caef386f74a";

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
}
