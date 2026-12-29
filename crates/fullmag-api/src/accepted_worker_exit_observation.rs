//! Linux-owned wait/reap evidence, independent of the scientific store writer.
use anyhow::{bail, Context, Result};
use fullmag_application::TaskClaim;
use fullmag_session::{FmsResourceLease, FmsWorkerProcessExitReceipt, SessionStore};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};

use super::{ObservedWorkerProcess, SupervisorSlotOwner, SLOT_OWNER_FILE};

pub(super) const SLOT_SCHEMA: &str = "fullmag.accepted_worker_supervisor_slot.v4";
pub(super) const OBSERVATION_FILE: &str = "worker-exit-observation.v1.json";
const CLEANUP_FILE: &str = "worker-tree-cleanup.v1.json";
const WAIT_EMPTY_FILE: &str = "wait-cgroup-empty.v1.json";
const WORKER_IDENTITY_FILE: &str = "worker-process-identity.v1.json";
const SUPERVISOR_LOSS_EMPTY_FILE: &str = "supervisor-loss-empty-observed.v1.json";
const SUPERVISOR_LOSS_FILE: &str = "supervisor-loss-tree-drained.v1.json";
const SCHEMA: &str = "fullmag.accepted_worker_exit_observation.v1";
const WORKER_IDENTITY_SCHEMA: &str = "fullmag.accepted_worker_process_identity.v1";
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawObservation {
    schema_version: String,
    owner_sha256: String,
    supervisor_process_id: u32,
    supervisor_start_token: String,
    boot_id: String,
    pid_namespace: String,
    cgroup_namespace: String,
    mount_namespace: String,
    worker_cgroup_path: Option<String>,
    worker_cgroup_identity: Option<(u64, u64)>,
    worker_cgroup_root_path: Option<String>,
    worker_cgroup_root_identity: Option<(u64, u64)>,
    slot_device: u64,
    slot_inode: u64,
    pub(super) claim: TaskClaim,
    pub(super) lease: FmsResourceLease,
    process_id: u32,
    process_start_token: String,
    unix_wait_status: i32,
    timed_out: bool,
    stop_requested: bool,
    control_failure_reason: Option<String>,
    observed_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WorkerProcessIdentity {
    schema_version: String,
    owner_sha256: String,
    supervisor_process_id: u32,
    supervisor_start_token: String,
    boot_id: String,
    pid_namespace: String,
    cgroup_namespace: String,
    mount_namespace: String,
    slot_device: u64,
    slot_inode: u64,
    pub(super) claim: TaskClaim,
    pub(super) lease: FmsResourceLease,
    pub(super) process_id: u32,
    pub(super) process_start_token: String,
    pub(super) worker_cgroup_path: Option<String>,
    pub(super) worker_cgroup_identity: Option<(u64, u64)>,
    pub(super) worker_cgroup_root_path: Option<String>,
    pub(super) worker_cgroup_root_identity: Option<(u64, u64)>,
    pub(super) observed_at: chrono::DateTime<chrono::Utc>,
}

impl RawObservation {
    pub(super) fn outcome(&self) -> ObservedWorkerProcess {
        use std::os::unix::process::ExitStatusExt;
        ObservedWorkerProcess {
            output: Output { status: ExitStatus::from_raw(self.unix_wait_status), stdout: Vec::new(), stderr: Vec::new() },
            timed_out: self.timed_out,
            stop_requested: self.stop_requested,
            process_id: self.process_id,
            process_start_token: Some(self.process_start_token.clone()),
            control_failure_reason: self.control_failure_reason.clone(),
        }
    }

    pub(super) fn validate_receipt(&self, receipt: &FmsWorkerProcessExitReceipt) -> Result<()> {
        let expected = super::worker_process_exit_receipt(&self.claim, &self.lease, &self.outcome())?;
        if receipt.run_id != expected.run_id || receipt.task_id != expected.task_id
            || receipt.attempt_id != expected.attempt_id || receipt.ownership_epoch != expected.ownership_epoch
            || receipt.resource_id != expected.resource_id || receipt.lease_token != expected.lease_token
            || receipt.lease_heartbeat_sequence < expected.lease_heartbeat_sequence
            || receipt.process_id != expected.process_id || receipt.process_start_token != expected.process_start_token
            || receipt.status_success != expected.status_success || receipt.exit_code != expected.exit_code
            || receipt.timed_out != expected.timed_out || receipt.stop_requested != expected.stop_requested
            || receipt.termination_evidence.as_ref().is_some_and(|evidence|
                *evidence != fullmag_session::FmsWorkerProcessTerminationEvidence::WaitStatus)
        { bail!("canonical worker exit differs from actual owned wait observation"); }
        Ok(())
    }
}

/// The descriptors and preimage are acquired before a child is launched. A
/// failed publication keeps its only reaped-child outcome in this stack frame.
pub(super) struct ObservationPublisher {
    slot_path: PathBuf,
    directory: File,
    owner_file: File,
    owner_bytes: Vec<u8>,
    owner: SupervisorSlotOwner,
    template: RawObservation,
    child_identity: std::cell::RefCell<Option<super::owned_worker_process::LinuxPreReapIdentity>>,
    published: std::cell::RefCell<Option<(RawObservation, Vec<u8>)>>,
}

fn metadata_identity(metadata: &fs::Metadata) -> (u64, u64, u32) {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino(), metadata.uid())
}

fn require_single_file(file: &File) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 || metadata.uid() != unsafe { libc::geteuid() } {
        bail!("wait observation requires a single-link owned regular file");
    }
    Ok(())
}

fn open_relative(directory: &File, name: &str, create: bool) -> Result<File> {
    let flags = if create { libc::O_RDWR | libc::O_CREAT | libc::O_EXCL } else { libc::O_RDONLY };
    open_relative_with_flags(directory, name, flags)
}

fn open_relative_with_flags(directory: &File, name: &str, flags: i32) -> Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let name = std::ffi::CString::new(name)?;
    let fd = unsafe { libc::openat(directory.as_raw_fd(), name.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK, 0o600) };
    if fd < 0 { return Err(std::io::Error::last_os_error().into()); }
    let file = unsafe { File::from_raw_fd(fd) };
    require_single_file(&file)?;
    Ok(file)
}

fn read_file(file: &mut File, limit: usize) -> Result<Vec<u8>> {
    require_single_file(file)?;
    if file.metadata()?.len() > limit as u64 { bail!("wait observation exceeds byte budget"); }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit { bail!("wait observation exceeds byte budget"); }
    Ok(bytes)
}

fn open_slot(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let before = fs::symlink_metadata(path)?;
    if !before.is_dir() || before.file_type().is_symlink() { bail!("wait observation slot is not a real directory"); }
    let file = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?;
    if metadata_identity(&before) != metadata_identity(&file.metadata()?) { bail!("wait observation slot changed while opening"); }
    if metadata_identity(&before).2 != unsafe { libc::geteuid() } { bail!("wait observation slot has another filesystem owner"); }
    Ok(file)
}

fn namespace() -> Result<(String, String)> {
    Ok((fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim().to_owned(),
        fs::read_link("/proc/self/ns/pid")?.to_string_lossy().into_owned()))
}

fn validate_worker_identity(
    identity: &WorkerProcessIdentity,
    owner: &SupervisorSlotOwner,
    owner_bytes: &[u8],
    directory: &File,
    require_live_process: bool,
) -> Result<()> {
    validate_worker_identity_with_root(
        identity,
        owner,
        owner_bytes,
        directory,
        require_live_process,
        None,
    )
}

fn validate_worker_identity_with_root(
    identity: &WorkerProcessIdentity,
    owner: &SupervisorSlotOwner,
    owner_bytes: &[u8],
    directory: &File,
    require_live_process: bool,
    delegation_root_override: Option<&Path>,
) -> Result<()> {
    validate_worker_owner(identity, owner, owner_bytes)?;
    let (boot, pid_namespace) = namespace()?;
    let (slot_device, slot_inode, _) = metadata_identity(&directory.metadata()?);
    if identity.boot_id != boot || identity.pid_namespace != pid_namespace
        || identity.cgroup_namespace != fs::read_link("/proc/self/ns/cgroup")?.to_string_lossy().into_owned()
        || identity.mount_namespace != fs::read_link("/proc/self/ns/mnt")?.to_string_lossy().into_owned()
        || identity.slot_device != slot_device || identity.slot_inode != slot_inode
    {
        bail!("worker pre-wait identity differs from the current namespace or supervisor slot");
    }
    validate_worker_delegation(identity, require_live_process, delegation_root_override)
}

fn validate_worker_owner(identity: &WorkerProcessIdentity, owner: &SupervisorSlotOwner, owner_bytes: &[u8]) -> Result<()> {
    if owner.schema_version != SLOT_SCHEMA || identity.schema_version != WORKER_IDENTITY_SCHEMA
        || identity.owner_sha256 != fullmag_session::hex_sha256(owner_bytes)
        || identity.supervisor_process_id != owner.process_id
        || identity.supervisor_start_token != owner.process_start_token
        || identity.claim.run_id.as_str() != owner.run_id
        || identity.claim.task_id.as_str() != owner.task_id
        || identity.claim.lease.resource_id != owner.resource_id.as_deref().unwrap_or_default()
        || identity.lease.run_id != identity.claim.run_id.as_str()
        || identity.lease.task_id != identity.claim.task_id.as_str()
        || identity.lease.attempt_id != identity.claim.attempt_id.as_str()
        || identity.lease.ownership_epoch != identity.claim.ownership_epoch.value()
        || identity.lease.resource_id != identity.claim.lease.resource_id
        || identity.lease.lease_token != identity.claim.lease.lease_token.as_str()
        || identity.lease.heartbeat_sequence != identity.claim.lease.heartbeat_sequence
        || identity.process_id == 0
        || identity.process_start_token.trim().is_empty()
    {
        bail!("worker pre-wait identity differs from its exact owner, claim or lease");
    }
    Ok(())
}

fn validate_worker_delegation(identity: &WorkerProcessIdentity, require_live_process: bool, delegation_root_override: Option<&Path>) -> Result<()> {
    match (
        identity.worker_cgroup_path.as_deref(),
        identity.worker_cgroup_identity,
        identity.worker_cgroup_root_path.as_deref(),
        identity.worker_cgroup_root_identity,
    ) {
        (Some(cgroup_path), Some((device, inode)), Some(root_path), Some((root_device, root_inode))) => {
            let path = Path::new(cgroup_path);
            let root = Path::new(root_path);
            let env_root = match delegation_root_override {
                Some(path) => path.to_path_buf(),
                None => std::env::var_os("FULLMAG_WORKER_CGROUP_ROOT")
                    .context("worker cgroup delegation root is not configured")?
                    .into(),
            };
            if !path.is_absolute()
                || !root.is_absolute()
                || path.parent() != Some(root)
                || fs::canonicalize(&env_root)? != root
                || path.file_name().and_then(|value| value.to_str())
                    .and_then(|name| name.strip_prefix("fullmag-worker-"))
                    .is_none_or(|id| uuid::Uuid::parse_str(id).is_err())
            {
                bail!("worker pre-wait cgroup path is outside its exact delegation root");
            }
            let root_metadata = fs::symlink_metadata(root)?;
            let cgroup_metadata = match fs::symlink_metadata(path) {
                Ok(metadata) => Some(metadata),
                Err(error) if !require_live_process && error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            if !root_metadata.is_dir()
                || root_metadata.file_type().is_symlink()
                || metadata_identity(&root_metadata).0 != root_device
                || metadata_identity(&root_metadata).1 != root_inode
                || cgroup_metadata.as_ref().is_some_and(|metadata|
                    !metadata.is_dir()
                        || metadata.file_type().is_symlink()
                        || metadata_identity(metadata).0 != device
                        || metadata_identity(metadata).1 != inode)
                || (require_live_process && cgroup_metadata.is_none())
            {
                bail!("worker pre-wait cgroup root or child inode changed");
            }
            if require_live_process {
                if super::process_start_token(identity.process_id)?.as_deref()
                    != Some(identity.process_start_token.as_str())
                {
                    bail!("worker process identity changed before durable pre-wait publication");
                }
                let membership = fs::read_to_string(format!("/proc/{}/cgroup", identity.process_id))?;
                let cgroup_leaf = path.file_name().and_then(|value| value.to_str())
                    .context("worker cgroup leaf is invalid")?;
                if membership.lines().find_map(|line| line.strip_prefix("0::"))
                    .and_then(|value| Path::new(value).file_name())
                    .and_then(|value| value.to_str()) != Some(cgroup_leaf)
                {
                    bail!("worker PID no longer belongs to its exact cgroup");
                }
            }
        }
        (None, None, None, None) if identity.lease.host_launch_binding.is_none() => {}
        (None, None, None, None) => {
            let binding = identity.lease.host_launch_binding.as_ref().context("missing worker binding")?;
            binding.require_runtime_generation_sha256()?;
            if !fullmag_session::slurm_allocation::matches_host(
                &binding.policy, require_live_process.then_some(identity.process_id),
            )? {
                bail!("host-bound worker pre-wait identity lacks exact cgroup ancestry");
            }
            if require_live_process && (super::process_start_token(identity.process_id)?.as_deref()
                != Some(identity.process_start_token.as_str())
                || unsafe { libc::getpgid(identity.process_id as i32) } != identity.process_id as i32)
            {
                bail!("Slurm worker process identity or group changed before publication");
            }
        }
        _ => bail!("host-bound worker pre-wait identity lacks exact cgroup ancestry"),
    }
    Ok(())
}

impl ObservationPublisher {
    pub(super) fn new(slot_path: &Path, claim: &TaskClaim, lease: &FmsResourceLease) -> Result<Self> {
        let directory = open_slot(slot_path)?;
        let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
        let owner_bytes = read_file(&mut owner_file, 16 * 1024)?;
        let owner: SupervisorSlotOwner = serde_json::from_slice(&owner_bytes)?;
        if owner.schema_version != SLOT_SCHEMA || owner.process_id != std::process::id()
            || super::process_start_token(owner.process_id)?.as_deref() != Some(owner.process_start_token.as_str())
            || owner.run_id != claim.run_id.as_str() || owner.task_id != claim.task_id.as_str()
            || owner.resource_id.as_deref() != Some(claim.lease.resource_id.as_str())
        { bail!("wait observation publisher does not own this exact slot and task"); }
        // Reuse the canonical identity validator before any worker can start.
        let placeholder = ObservedWorkerProcess {
            output: Output { status: { use std::os::unix::process::ExitStatusExt; ExitStatus::from_raw(0) }, stdout: Vec::new(), stderr: Vec::new() },
            timed_out: false, stop_requested: false, process_id: 1,
            process_start_token: None, control_failure_reason: None,
        };
        super::worker_process_exit_receipt(claim, lease, &placeholder)?;
        let (boot_id, pid_namespace) = namespace()?;
        let (slot_device, slot_inode, _) = metadata_identity(&directory.metadata()?);
        let template = RawObservation {
            schema_version: SCHEMA.into(), owner_sha256: fullmag_session::hex_sha256(&owner_bytes),
            supervisor_process_id: owner.process_id, supervisor_start_token: owner.process_start_token.clone(),
            boot_id, pid_namespace,
            cgroup_namespace: fs::read_link("/proc/self/ns/cgroup")?.to_string_lossy().into_owned(),
            mount_namespace: fs::read_link("/proc/self/ns/mnt")?.to_string_lossy().into_owned(),
            worker_cgroup_path: None, worker_cgroup_identity: None,
            worker_cgroup_root_path: None, worker_cgroup_root_identity: None,
            slot_device, slot_inode, claim: claim.clone(), lease: lease.clone(),
            process_id: 0, process_start_token: String::new(), unix_wait_status: 0,
            timed_out: false, stop_requested: false, control_failure_reason: None, observed_at: chrono::Utc::now(),
        };
        if serde_json::to_vec(&template)?.len() > MAX_BYTES - 8192 { bail!("wait observation identity exceeds byte budget before launch"); }
        Ok(Self { slot_path: slot_path.to_path_buf(), directory, owner_file, owner_bytes, owner, template, child_identity: std::cell::RefCell::new(None), published: std::cell::RefCell::new(None) })
    }

    pub(super) fn bind_child(&self, identity: &super::owned_worker_process::LinuxPreReapIdentity) -> Result<()> {
        let worker = WorkerProcessIdentity {
            schema_version: WORKER_IDENTITY_SCHEMA.into(),
            owner_sha256: fullmag_session::hex_sha256(&self.owner_bytes),
            supervisor_process_id: self.owner.process_id,
            supervisor_start_token: self.owner.process_start_token.clone(),
            boot_id: self.template.boot_id.clone(),
            pid_namespace: self.template.pid_namespace.clone(),
            cgroup_namespace: self.template.cgroup_namespace.clone(),
            mount_namespace: self.template.mount_namespace.clone(),
            slot_device: self.template.slot_device,
            slot_inode: self.template.slot_inode,
            claim: self.template.claim.clone(),
            lease: self.template.lease.clone(),
            process_id: identity.process_id,
            process_start_token: identity.start_token.clone(),
            worker_cgroup_path: identity.cgroup_path.as_ref().map(|path| path.to_string_lossy().into_owned()),
            worker_cgroup_identity: identity.cgroup_identity,
            worker_cgroup_root_path: identity.cgroup_root_path.as_ref().map(|path| path.to_string_lossy().into_owned()),
            worker_cgroup_root_identity: identity.cgroup_root_identity,
            observed_at: chrono::Utc::now(),
        };
        validate_worker_identity(&worker, &self.owner, &self.owner_bytes, &self.directory, true)?;
        let bytes = serde_json::to_vec(&worker)?;
        self.publish_pending(WORKER_IDENTITY_FILE, &bytes, || {
            validate_worker_identity(&worker, &self.owner, &self.owner_bytes, &self.directory, true)
        });
        *self.child_identity.borrow_mut() = Some(identity.clone());
        Ok(())
    }

    fn validate_owner(&self) -> Result<()> {
        if metadata_identity(&fs::symlink_metadata(&self.slot_path)?) != metadata_identity(&self.directory.metadata()?) {
            bail!("wait observation slot inode changed");
        }
        let mut current = open_relative(&self.directory, SLOT_OWNER_FILE, false)?;
        if metadata_identity(&current.metadata()?) != metadata_identity(&self.owner_file.metadata()?)
            || read_file(&mut current, 16 * 1024)? != self.owner_bytes
            || self.owner.process_id != std::process::id()
            || super::process_start_token(self.owner.process_id)?.as_deref() != Some(self.owner.process_start_token.as_str())
        { bail!("wait observation immutable supervisor owner changed"); }
        Ok(())
    }

    /// The failed-launch cleanup callback already owns a real wait status.
    /// Carry its pre-reap identity into the raw observation without trying
    /// to re-open the dead PID or publishing a synthetic live identity.
    pub(super) fn publish_failed_spawn(
        &self,
        status: ExitStatus,
        identity: &super::owned_worker_process::LinuxPreReapIdentity,
        reason: &str,
    ) {
        *self.child_identity.borrow_mut() = Some(identity.clone());
        self.publish_reaped(
            status, identity.process_id, Some(&identity.start_token), false, false, Some(reason),
        );
    }

    pub(super) fn publish_reaped(
        &self, status: ExitStatus, process_id: u32, process_start_token: Option<&str>,
        timed_out: bool, stop_requested: bool, control_failure_reason: Option<&str>,
    ) {
        use std::os::unix::process::ExitStatusExt;
        let mut observation = self.template.clone();
        observation.process_id = process_id;
        observation.process_start_token = process_start_token.unwrap_or("").into();
        observation.unix_wait_status = status.into_raw();
        observation.timed_out = timed_out;
        observation.stop_requested = stop_requested;
        observation.control_failure_reason = control_failure_reason.map(|reason| super::bounded_head(reason, 4096).to_owned());
        observation.observed_at = chrono::Utc::now();
        if let Some(identity) = self.child_identity.borrow().as_ref() {
            if identity.process_id == process_id && Some(identity.start_token.as_str()) == process_start_token {
                observation.worker_cgroup_path = identity.cgroup_path.as_ref().map(|path| path.to_string_lossy().into_owned());
                observation.worker_cgroup_identity = identity.cgroup_identity;
                observation.worker_cgroup_root_path = identity.cgroup_root_path.as_ref().map(|path| path.to_string_lossy().into_owned());
                observation.worker_cgroup_root_identity = identity.cgroup_root_identity;
            }
        }
        if let Some((existing, _)) = self.published.borrow().as_ref() {
            assert_eq!(existing.unix_wait_status, observation.unix_wait_status, "one child cannot have two actual wait outcomes");
            return;
        }
        let bytes = serde_json::to_vec(&observation).expect("integer/string wait observation serialization");
        self.publish_pending(OBSERVATION_FILE, &bytes, || {
            if process_start_token.is_none_or(str::is_empty) || process_id == 0 {
                bail!("reaped child has no bounded pre-reap process identity");
            }
            validate_tree_identity(&observation, false)
        });
        *self.published.borrow_mut() = Some((observation, bytes));
    }

    /// Called only after OwnedWorkerProcess has confirmed populated=0 and
    /// removed its exact private cgroup. A raw wait alone never releases capacity.
    pub(super) fn confirm_cleanup(&self) {
        let published = self.published.borrow();
        let (raw, bytes) = published.as_ref().expect("cleanup follows the durable actual wait observation");
        let cleanup = CleanupObservation {
            schema_version: "fullmag.accepted_worker_tree_cleanup.v1".into(),
            raw_sha256: fullmag_session::hex_sha256(bytes), owner_sha256: raw.owner_sha256.clone(),
            slot_device: raw.slot_device, slot_inode: raw.slot_inode,
            confirmed_at: chrono::Utc::now(),
        };
        let bytes = serde_json::to_vec(&cleanup).expect("integer/string cleanup observation serialization");
        self.publish_pending(CLEANUP_FILE, &bytes, || validate_tree_identity(raw, true));
    }

    fn publish_pending(&self, name: &str, bytes: &[u8], validate: impl Fn() -> Result<()>) {
        // The bounded pending outcome and any partially written inode remain in
        // this frame until file+directory barriers succeed. No store writer,
        // resource release, new command or child spawn occurs in this loop.
        let mut pending_file: Option<File> = None;
        let mut retries = 0u64;
        loop {
            let result = (|| -> Result<()> {
                if bytes.len() > MAX_BYTES { bail!("pending wait evidence exceeds byte budget"); }
                self.validate_owner()?;
                validate()?;
                if pending_file.is_none() { pending_file = Some(open_relative(&self.directory, name, true)?); }
                let file = pending_file.as_mut().context("pending observation inode missing")?;
                let current = open_relative(&self.directory, name, false)?;
                if metadata_identity(&current.metadata()?) != metadata_identity(&file.metadata()?) {
                    bail!("pending wait evidence inode changed");
                }
                file.seek(SeekFrom::Start(0))?;
                file.write_all(bytes)?;
                file.sync_all()?;
                if file.metadata()?.len() != bytes.len() as u64 { bail!("pending wait evidence length changed"); }
                self.validate_owner()?;
                self.directory.sync_all()?;
                Ok(())
            })();
            match result {
                Ok(()) => return,
                Err(error) => {
                    if retries % 20 == 0 { tracing::error!(error = %format!("{error:#}"), "pending terminal wait evidence retained; retrying only its durable publication"); }
                    retries = retries.saturating_add(1);
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CleanupObservation {
    schema_version: String,
    raw_sha256: String,
    owner_sha256: String,
    slot_device: u64,
    slot_inode: u64,
    confirmed_at: chrono::DateTime<chrono::Utc>,
}

fn validate_tree_identity(raw: &RawObservation, require_removed: bool) -> Result<()> {
    if fs::read_link("/proc/self/ns/cgroup")?.to_string_lossy() != raw.cgroup_namespace
        || fs::read_link("/proc/self/ns/mnt")?.to_string_lossy() != raw.mount_namespace {
        bail!("wait observation cgroup/mount namespace changed");
    }
    match (&raw.worker_cgroup_path, raw.worker_cgroup_identity) {
        (Some(path), Some((device, inode))) => {
            let path = Path::new(path);
            let name = path.file_name().and_then(|name| name.to_str()).context("observed cgroup leaf missing")?;
            let id = name.strip_prefix("fullmag-worker-").context("observed cgroup is not an owned child")?;
            uuid::Uuid::parse_str(id)?;
            let parent = path.parent().context("observed cgroup parent missing")?;
            let expected_root = std::env::var_os("FULLMAG_WORKER_CGROUP_ROOT").context("current cgroup delegation root missing")?;
            if !path.is_absolute() {
                bail!("observed cgroup is outside the current exact delegation");
            }
            match (&raw.worker_cgroup_root_path, raw.worker_cgroup_root_identity) {
                (Some(root), Some((root_device, root_inode))) => {
                    let root = Path::new(root);
                    let metadata = fs::symlink_metadata(root)?;
                    if parent != root
                        || fs::canonicalize(&expected_root)? != root
                        || !metadata.is_dir()
                        || metadata.file_type().is_symlink()
                        || metadata_identity(&metadata).0 != root_device
                        || metadata_identity(&metadata).1 != root_inode
                    {
                        bail!("observed cgroup delegation root ancestry or inode changed");
                    }
                }
                (None, None) if parent == Path::new(&expected_root) => {}
                _ => bail!("observed cgroup has incomplete exact delegation ancestry"),
            }
            let checked = fullmag_session::repository_path::checked_path(parent, name)?;
            match fs::symlink_metadata(&checked) {
                Ok(metadata) => {
                    if require_removed || !metadata.is_dir() || metadata.file_type().is_symlink()
                        || metadata_identity(&metadata).0 != device || metadata_identity(&metadata).1 != inode {
                        bail!("observed worker cgroup still exists or was recreated");
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        (None, None) if raw.worker_cgroup_root_path.is_none()
            && raw.worker_cgroup_root_identity.is_none() => {
            if let Some(binding) = &raw.lease.host_launch_binding {
                binding.require_runtime_generation_sha256()?;
                if !fullmag_session::slurm_allocation::matches_host(&binding.policy, None)? {
                    bail!("host-bound wait observation has no confirmed owned process-tree cleanup");
                }
                if require_removed {
                    super::owned_worker_process::verify_process_group_empty(raw.process_id)?;
                }
            }
        }
        _ => bail!("host-bound wait observation has no confirmed owned process-tree cleanup"),
    }
    Ok(())
}

fn read_slot_observation(path: &Path) -> Result<RawObservation> {
    read_slot_observation_for_scope(path, true)
}

fn read_slot_wait(path: &Path, current_scope: bool) -> Result<(File, RawObservation, Vec<u8>)> {
    let directory = open_slot(path)?;
    let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
    let owner_bytes = read_file(&mut owner_file, 16 * 1024)?;
    let owner: SupervisorSlotOwner = serde_json::from_slice(&owner_bytes)?;
    let mut raw_file = open_relative(&directory, OBSERVATION_FILE, false)?;
    let bytes = read_file(&mut raw_file, MAX_BYTES)?;
    let raw: RawObservation = serde_json::from_slice(&bytes)?;
    let (boot, pid) = namespace()?;
    let (device, inode, _) = metadata_identity(&directory.metadata()?);
    if owner.schema_version != SLOT_SCHEMA || raw.schema_version != SCHEMA
        || raw.owner_sha256 != fullmag_session::hex_sha256(&owner_bytes)
        || raw.supervisor_process_id != owner.process_id || raw.supervisor_start_token != owner.process_start_token
        || raw.claim.run_id.as_str() != owner.run_id || raw.claim.task_id.as_str() != owner.task_id
        || Some(raw.claim.lease.resource_id.as_str()) != owner.resource_id.as_deref()
        || (current_scope && (raw.boot_id != boot || raw.pid_namespace != pid
            || raw.slot_device != device || raw.slot_inode != inode))
        || raw.process_id == 0 || raw.process_start_token.is_empty()
        || raw.control_failure_reason.as_ref().is_some_and(|reason| reason.len() > 4096)
    { bail!("raw wait observation differs from exact slot/claim/namespace identity"); }
    match open_relative(&directory, WORKER_IDENTITY_FILE, false) {
        Ok(mut identity_file) => {
            let identity: WorkerProcessIdentity = serde_json::from_slice(&read_file(&mut identity_file, MAX_BYTES)?)?;
            if identity.schema_version != WORKER_IDENTITY_SCHEMA
                || identity.owner_sha256 != raw.owner_sha256
                || identity.supervisor_process_id != owner.process_id
                || identity.supervisor_start_token != owner.process_start_token
                || identity.claim != raw.claim
                || identity.lease.run_id != raw.lease.run_id
                || identity.lease.task_id != raw.lease.task_id
                || identity.lease.attempt_id != raw.lease.attempt_id
                || identity.lease.ownership_epoch != raw.lease.ownership_epoch
                || identity.lease.resource_id != raw.lease.resource_id
                || identity.lease.lease_token != raw.lease.lease_token
                || identity.lease.heartbeat_sequence > raw.lease.heartbeat_sequence
                || identity.process_id != raw.process_id
                || identity.process_start_token != raw.process_start_token
                || identity.worker_cgroup_path != raw.worker_cgroup_path
                || identity.worker_cgroup_identity != raw.worker_cgroup_identity
                || identity.worker_cgroup_root_path != raw.worker_cgroup_root_path
                || identity.worker_cgroup_root_identity != raw.worker_cgroup_root_identity
                || identity.boot_id != raw.boot_id
                || identity.pid_namespace != raw.pid_namespace
                || identity.cgroup_namespace != raw.cgroup_namespace
                || identity.mount_namespace != raw.mount_namespace
                || identity.slot_device != raw.slot_device
                || identity.slot_inode != raw.slot_inode
            {
                bail!("pre-wait worker identity differs from actual wait observation");
            }
        }
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|io|
            io.kind() == std::io::ErrorKind::NotFound) => {}
        Err(error) => return Err(error).context("read durable pre-wait worker identity"),
    }
    super::worker_process_exit_receipt(&raw.claim, &raw.lease, &raw.outcome())?;
    if metadata_identity(&fs::symlink_metadata(path)?) != metadata_identity(&directory.metadata()?) {
        bail!("wait observation slot changed while reading");
    }
    raw_file.sync_all()?;
    directory.sync_all()?;
    Ok((directory, raw, bytes))
}

fn read_slot_observation_for_scope(path: &Path, current_scope: bool) -> Result<RawObservation> {
    let (directory, raw, bytes) = read_slot_wait(path, current_scope)?;
    // A raw reaped-root observation is not a process-tree termination proof.
    // Missing/partial cleanup evidence must hold the reservation, never infer
    // descendants are gone from root PID absence or a Completed event.
    let mut cleanup_file = open_relative(&directory, CLEANUP_FILE, false)?;
    let cleanup: CleanupObservation = serde_json::from_slice(&read_file(&mut cleanup_file, MAX_BYTES)?)?;
    if cleanup.schema_version != "fullmag.accepted_worker_tree_cleanup.v1"
        || cleanup.raw_sha256 != fullmag_session::hex_sha256(&bytes)
        || cleanup.owner_sha256 != raw.owner_sha256
        || cleanup.slot_device != raw.slot_device || cleanup.slot_inode != raw.slot_inode
        || cleanup.confirmed_at < raw.observed_at {
        bail!("worker tree cleanup receipt differs from the actual wait observation");
    }
    if current_scope { validate_tree_identity(&raw, true)?; }
    if let Some(empty_bytes) = optional_slot_bytes(&directory, WAIT_EMPTY_FILE)? {
        let empty: CleanupObservation = serde_json::from_slice(&empty_bytes)?;
        validate_wait_empty(&empty, &raw, &bytes)?;
        if cleanup.confirmed_at < empty.confirmed_at { bail!("worker cleanup predates its recovered empty observation"); }
    }
    if metadata_identity(&fs::symlink_metadata(path)?) != metadata_identity(&directory.metadata()?) {
        bail!("wait observation slot changed while confirming cleanup");
    }
    cleanup_file.sync_all()?;
    directory.sync_all()?;
    Ok(raw)
}

fn exact_worker_process_is_live(pid: u32, start_token: &str) -> Result<bool> {
    let path = PathBuf::from(format!("/proc/{pid}/stat"));
    let stat = match fs::read_to_string(&path) {
        Ok(stat) => stat,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("read worker identity `{}`", path.display())),
    };
    let end = stat.rfind(')').context("worker stat command terminator missing")?;
    let fields = stat[end + 1..].split_whitespace().collect::<Vec<_>>();
    let state = fields.first().context("worker stat state missing")?;
    let start = fields.get(19).context("worker stat start-time missing")?;
    Ok(format!("linux-starttime-{start}") == start_token && !matches!(*state, "Z" | "X"))
}

fn cgroup_identity(identity: &WorkerProcessIdentity) -> Result<fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity> {
    let (Some(path), Some((device, inode)), Some(root_path), Some((root_device, root_inode))) = (
        identity.worker_cgroup_path.as_deref(),
        identity.worker_cgroup_identity,
        identity.worker_cgroup_root_path.as_deref(),
        identity.worker_cgroup_root_identity,
    ) else {
        bail!("supervisor-loss recovery requires an exact Linux worker cgroup identity");
    };
    Ok(fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity {
        root_path: PathBuf::from(root_path),
        root_device,
        root_inode,
        path: PathBuf::from(path),
        device,
        inode,
    })
}

fn optional_slot_bytes(directory: &File, name: &str) -> Result<Option<Vec<u8>>> {
    match open_relative(directory, name, false) {
        Ok(mut file) => Ok(Some(read_file(&mut file, MAX_BYTES)?)),
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|io|
            io.kind() == std::io::ErrorKind::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

fn persist_slot_record(directory: &File, name: &str, bytes: &[u8]) -> Result<()> {
    persist_slot_record_with(directory, name, bytes, |file, data| Ok(file.write_all(data)?))
}

struct EvidencePublicationLock(File);

impl EvidencePublicationLock {
    fn acquire(directory: &File) -> Result<Self> {
        use std::os::fd::{AsRawFd, FromRawFd};

        // Reopening the directory gives each publisher its own file description.
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                c".".as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(std::io::Error::last_os_error()).context("lock supervisor evidence publication");
        }
        Ok(Self(file))
    }
}

impl Drop for EvidencePublicationLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;

        // A concurrent fork can still hold a copy before close-on-exec runs.
        if unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) } != 0 {
            let error = std::io::Error::last_os_error();
            tracing::warn!(%error, "could not unlock supervisor evidence publication");
        }
    }
}

fn persist_slot_record_with(directory: &File, name: &str, bytes: &[u8], write: impl FnOnce(&mut File, &[u8]) -> Result<()>) -> Result<()> {
    use std::os::fd::AsRawFd;
    if bytes.len() > MAX_BYTES { bail!("supervisor recovery evidence exceeds its byte bound"); }
    let _publication_lock = EvidencePublicationLock::acquire(directory)?;
    match open_relative(directory, name, false) {
        Ok(mut existing) => {
            if read_file(&mut existing, MAX_BYTES)? != bytes {
                bail!("immutable supervisor recovery evidence `{name}` conflicts with its existing bytes");
            }
            existing.sync_all()?;
            directory.sync_all()?;
            return Ok(());
        }
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|io|
            io.kind() == std::io::ErrorKind::NotFound) => {}
        Err(error) => return Err(error),
    }
    // Only the unpublished, reserved sibling can be rewritten after a crash. Its
    // final name appears in one create-only rename after the complete file barrier.
    let stage_name = format!(".{name}.publishing");
    let mut stage = open_relative_with_flags(directory, &stage_name, libc::O_CREAT | libc::O_RDWR)?;
    if stage.metadata()?.len() > MAX_BYTES as u64 { bail!("unpublished supervisor evidence exceeds its byte bound"); }
    stage.set_len(0)?;
    write(&mut stage, bytes)?;
    stage.sync_all()?;
    if read_file(&mut stage, MAX_BYTES)? != bytes
        || metadata_identity(&open_relative(directory, &stage_name, false)?.metadata()?) != metadata_identity(&stage.metadata()?) {
        bail!("staged supervisor recovery evidence `{name}` changed");
    }
    let from = std::ffi::CString::new(stage_name)?;
    let to = std::ffi::CString::new(name)?;
    if unsafe { libc::renameat2(directory.as_raw_fd(), from.as_ptr(), directory.as_raw_fd(), to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 {
        return Err(std::io::Error::last_os_error()).context("publish complete supervisor evidence without replacement");
    }
    if metadata_identity(&open_relative(directory, name, false)?.metadata()?) != metadata_identity(&stage.metadata()?) {
        bail!("published supervisor recovery evidence `{name}` changed before its directory barrier");
    }
    directory.sync_all()?;
    Ok(())
}

fn validate_wait_empty(proof: &CleanupObservation, raw: &RawObservation, bytes: &[u8]) -> Result<()> {
    if proof.schema_version != "fullmag.accepted_worker_raw_wait_empty.v1"
        || proof.raw_sha256 != fullmag_session::hex_sha256(bytes) || proof.owner_sha256 != raw.owner_sha256
        || proof.slot_device != raw.slot_device || proof.slot_inode != raw.slot_inode
        || proof.confirmed_at < raw.observed_at {
        bail!("recovered empty cgroup does not belong to this exact raw wait");
    }
    Ok(())
}

fn complete_interrupted_wait_cleanup(
    directory: &File, raw: &RawObservation, raw_bytes: &[u8],
    mut confirm_empty: impl FnMut() -> Result<bool>,
    mut remove_empty: impl FnMut() -> Result<()>,
    mut confirm_removed: impl FnMut() -> Result<bool>,
) -> Result<bool> {
    let empty = match optional_slot_bytes(directory, WAIT_EMPTY_FILE)? {
        Some(bytes) => serde_json::from_slice::<CleanupObservation>(&bytes)?,
        None => {
            if !confirm_empty()? { return Ok(false); }
            CleanupObservation {
                schema_version: "fullmag.accepted_worker_raw_wait_empty.v1".into(),
                raw_sha256: fullmag_session::hex_sha256(raw_bytes), owner_sha256: raw.owner_sha256.clone(),
                slot_device: raw.slot_device, slot_inode: raw.slot_inode, confirmed_at: chrono::Utc::now(),
            }
        }
    };
    validate_wait_empty(&empty, raw, raw_bytes)?;
    persist_slot_record(directory, WAIT_EMPTY_FILE, &serde_json::to_vec(&empty)?)?;
    if confirm_empty()? { remove_empty()?; }
    if !confirm_removed()? { return Ok(false); }
    let mut cleanup = empty;
    cleanup.schema_version = "fullmag.accepted_worker_tree_cleanup.v1".into();
    cleanup.confirmed_at = chrono::Utc::now();
    persist_slot_record(directory, CLEANUP_FILE, &serde_json::to_vec(&cleanup)?)?;
    Ok(true)
}

/// A previous recovery process may have published the removal proof and
/// exited before committing the receipt. Reuse only that exact proof.
fn finish_tree_drain_proof(
    directory: &File,
    mut empty: fullmag_session::FmsWorkerTreeDrainProof,
) -> Result<fullmag_session::FmsWorkerTreeDrainProof> {
    empty.validate()?;
    if empty.cgroup_removed_at.is_some() {
        bail!("expected the empty observation before removal");
    }
    match open_relative(directory, SUPERVISOR_LOSS_FILE, false) {
        Ok(mut file) => {
            let saved: fullmag_session::FmsWorkerTreeDrainProof =
                serde_json::from_slice(&read_file(&mut file, MAX_BYTES)?)?;
            saved.validate()?;
            empty.cgroup_removed_at = saved.cgroup_removed_at;
            if empty.cgroup_removed_at.is_none() || empty != saved {
                bail!("persisted removal proof differs from the observed empty worker tree");
            }
        }
        Err(error) if error.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) => {
            empty.cgroup_removed_at = Some(chrono::Utc::now());
        }
        Err(error) => return Err(error).context("read the final worker tree-drain proof"),
    }
    empty.validate()?;
    persist_slot_record(directory, SUPERVISOR_LOSS_FILE, &serde_json::to_vec(&empty)?)?;
    Ok(empty)
}

fn tree_proof_matches_identity(
    proof: &fullmag_session::FmsWorkerTreeDrainProof,
    identity: &WorkerProcessIdentity,
    store_id: &str,
    owner_sha256: &str,
    identity_sha256: &str,
    lease_heartbeat_sequence: u64,
    stop_requested: bool,
) -> Result<()> {
    let cgroup = cgroup_identity(identity)?;
    if proof.schema_version != fullmag_session::FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA
        || proof.store_id != store_id
        || proof.run_id != identity.claim.run_id.as_str()
        || proof.task_id != identity.claim.task_id.as_str()
        || proof.attempt_id != identity.claim.attempt_id.as_str()
        || proof.ownership_epoch != identity.claim.ownership_epoch.value()
        || proof.resource_id != identity.lease.resource_id
        || proof.lease_token != identity.lease.lease_token
        || proof.lease_heartbeat_sequence != lease_heartbeat_sequence
        || proof.lease_heartbeat_sequence < identity.lease.heartbeat_sequence
        || proof.owner_sha256 != owner_sha256
        || proof.worker_identity_sha256 != identity_sha256
        || proof.supervisor_process_id != identity.supervisor_process_id
        || proof.supervisor_start_token != identity.supervisor_start_token
        || proof.worker_process_id != identity.process_id
        || proof.worker_process_start_token != identity.process_start_token
        || proof.boot_id != identity.boot_id
        || proof.pid_namespace != identity.pid_namespace
        || proof.cgroup_namespace != identity.cgroup_namespace
        || proof.mount_namespace != identity.mount_namespace
        || proof.slot_device != identity.slot_device
        || proof.slot_inode != identity.slot_inode
        || proof.cgroup_root_path != cgroup.root_path.to_string_lossy().into_owned()
        || proof.cgroup_root_device != cgroup.root_device
        || proof.cgroup_root_inode != cgroup.root_inode
        || proof.cgroup_path != cgroup.path.to_string_lossy().into_owned()
        || proof.cgroup_device != cgroup.device
        || proof.cgroup_inode != cgroup.inode
        || proof.stop_requested != stop_requested
    {
        bail!("supervisor-loss tree proof differs from its pre-wait worker identity");
    }
    proof.validate()?;
    Ok(())
}

fn worker_loss_receipt(
    identity: &WorkerProcessIdentity,
    lease: &FmsResourceLease,
    stop_requested: bool,
    proof_sha256: String,
) -> Result<FmsWorkerProcessExitReceipt> {
    let key = format!(
        "{}:{}:{}:{}:{}",
        identity.claim.task_id.as_str(),
        identity.claim.attempt_id.as_str(),
        identity.claim.ownership_epoch.value(),
        lease.resource_id,
        lease.lease_token,
    );
    let receipt = FmsWorkerProcessExitReceipt {
        schema_version: fullmag_session::FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA.into(),
        receipt_id: format!("worker-process-exit-{}", fullmag_session::hex_sha256(key.as_bytes())),
        run_id: identity.claim.run_id.as_str().into(),
        task_id: identity.claim.task_id.as_str().into(),
        attempt_id: identity.claim.attempt_id.as_str().into(),
        ownership_epoch: identity.claim.ownership_epoch.value(),
        resource_id: lease.resource_id.clone(),
        lease_token: lease.lease_token.clone(),
        lease_heartbeat_sequence: lease.heartbeat_sequence,
        process_id: identity.process_id,
        process_start_token: Some(identity.process_start_token.clone()),
        termination_evidence: Some(fullmag_session::FmsWorkerProcessTerminationEvidence::SupervisorLostTreeDrained { proof_sha256: proof_sha256.clone() }),
        status_success: false,
        exit_code: None,
        timed_out: false,
        stop_requested,
        failure_reason: Some(format!(
            "accepted worker supervisor exited; exact worker cgroup was confirmed empty and removed; wait status unavailable; tree_drain_proof_sha256={proof_sha256}"
        )),
        observed_at: chrono::Utc::now(),
    };
    receipt.validate_for_lease(lease)?;
    Ok(receipt)
}

fn command_has_solver_effect(command: &fullmag_application::WorkerCommand) -> bool {
    !matches!(command, fullmag_application::WorkerCommand::Heartbeat { .. })
}

/// Recover only when the exact supervisor is dead, its recorded worker process
/// is no longer live, and its exact owned cgroup was observed empty. This path
/// never signals or kills a live worker.
pub(super) fn recover_lost_supervisor_tree(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    resource_id: &str,
) -> Result<Option<FmsWorkerProcessExitReceipt>> {
    let relative = format!("supervisor-slots/resource-{}", fullmag_session::hex_sha256(resource_id.as_bytes()));
    let slot_path = fullmag_session::repository_path::checked_path(store.root(), &relative)?;
    if !slot_path.try_exists()? {
        return Ok(None);
    }
    let directory = open_slot(&slot_path)?;
    let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
    use std::os::fd::AsRawFd;
    if unsafe { libc::flock(owner_file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error().is_some_and(|code| {
            code == libc::EWOULDBLOCK || code == libc::EAGAIN
        }) {
            return Ok(None);
        }
        return Err(error).context("lock stale supervisor owner for exact tree recovery");
    }
    let owner_bytes = read_file(&mut owner_file, 16 * 1024)?;
    let owner: SupervisorSlotOwner = serde_json::from_slice(&owner_bytes)?;
    if owner.schema_version != SLOT_SCHEMA || owner.run_id != run_id || owner.task_id != task_id
        || owner.resource_id.as_deref() != Some(resource_id)
    {
        bail!("stale supervisor slot differs from exact current worker task");
    }
    if super::process_start_token(owner.process_id)?.as_deref() == Some(owner.process_start_token.as_str()) {
        return Ok(None);
    }
    let has_wait = optional_slot_bytes(&directory, OBSERVATION_FILE)?.is_some();
    if has_wait && optional_slot_bytes(&directory, CLEANUP_FILE)?.is_some() {
        super::promote_owned_wait_observation(store, run_id, task_id, resource_id)?;
        return super::worker_process_exit_receipt_for_current_task(store, run_id, task_id);
    }
    let mut identity_file = open_relative(&directory, WORKER_IDENTITY_FILE, false)
        .context("supervisor-loss recovery requires durable pre-wait worker identity")?;
    let identity_bytes = read_file(&mut identity_file, MAX_BYTES)?;
    let identity: WorkerProcessIdentity = serde_json::from_slice(&identity_bytes)?;
    validate_worker_identity(&identity, &owner, &owner_bytes, &directory, false)?;
    if identity.claim.run_id.as_str() != run_id || identity.claim.task_id.as_str() != task_id
        || identity.lease.resource_id != resource_id
    {
        bail!("pre-wait worker identity differs from requested task/resource");
    }
    if exact_worker_process_is_live(identity.process_id, &identity.process_start_token)? {
        tracing::warn!(run_id, task_id, resource_id, "supervisor died but the exact worker process is still live; retaining its lease without signalling it");
        return Ok(None);
    }

    let catalog = store.read_run_catalog(run_id)?.context("supervisor-loss recovery requires the run catalog")?;
    let task = catalog.tasks.iter().find(|task| task.task_id == task_id)
        .context("supervisor-loss recovery task is missing from its run catalog")?;
    if !matches!(task.lifecycle, fullmag_session::FmsTaskLifecycle::Running | fullmag_session::FmsTaskLifecycle::Stopping)
        || task.attempt_id.as_deref() != Some(identity.claim.attempt_id.as_str())
        || task.ownership_epoch != Some(identity.claim.ownership_epoch.value())
        || task.resource_id.as_deref() != Some(resource_id)
    {
        tracing::warn!(run_id, task_id, "supervisor-loss recovery found a task settlement/identity conflict; retaining the lease");
        return Ok(None);
    }
    let mut stop_requested = false;
    if !has_wait {
        if store.read_task_cancellation_intent(run_id, task_id)?.is_some() {
            return Ok(None);
        }
        let recovered = fullmag_runtime_control::recover_coordinator(store, &identity.claim)?;
        if !matches!(recovered.coordinator.phase(), fullmag_application::CoordinatorPhase::Running | fullmag_application::CoordinatorPhase::Stopping)
            || !recovered.events.iter().any(|event| matches!(&event.event, fullmag_application::WorkerEvent::Started))
        {
            return Ok(None);
        }
        let starts = recovered.commands.iter().filter(|command| matches!(command.command, fullmag_application::WorkerCommand::Start)).collect::<Vec<_>>();
        if starts.len() != 1 { return Ok(None); }
        let inbox = fullmag_runtime_control::recover_worker_inbox(store, &identity.claim)?.checkpoint();
        // The failed-exit reconciler allows the last lease heartbeat to be unacknowledged.
        let pending_effect = inbox.pending.as_ref().is_some_and(|pending| command_has_solver_effect(&pending.command));
        if pending_effect || !inbox.applied.iter().any(|command| command == starts[0]) {
            tracing::warn!(run_id, task_id, "supervisor-loss recovery found ambiguous Start/Stop inbox evidence; retaining the lease");
            return Ok(None);
        }
        stop_requested = inbox.applied.iter().any(|command|
            matches!(&command.command, fullmag_application::WorkerCommand::Stop { .. }));

        let attempt_relative = format!(
            "runs/{}/worker-attempts/{}/{}/epoch-{}",
            run_id, task_id, identity.claim.attempt_id.as_str(), identity.claim.ownership_epoch.value()
        );
        let attempt = fullmag_session::repository_path::checked_path(store.root(), &attempt_relative)?;
        if attempt.try_exists()? {
            let complete = attempt.join("worker_execution_completed.v1.json");
            match fs::symlink_metadata(&complete) {
                Ok(_) => return Ok(None),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        if store.read_artifact_catalog(run_id)?.is_some_and(|artifacts| artifacts.entries.iter().any(|entry|
            entry.task_id == task_id && entry.attempt_id == identity.claim.attempt_id.as_str()
                && entry.ownership_epoch == identity.claim.ownership_epoch.value())) {
            return Ok(None);
        }
    }
    let lease = store.read_resource_lease(run_id, resource_id, &identity.lease.lease_token)?
        .context("supervisor-loss recovery exact resource lease is missing")?;
    if lease.state != fullmag_session::FmsResourceLeaseState::Active
        || lease.run_id != run_id || lease.task_id != task_id
        || lease.attempt_id != identity.claim.attempt_id.as_str()
        || lease.ownership_epoch != identity.claim.ownership_epoch.value()
        || lease.resource_id != resource_id
        || lease.lease_token != identity.lease.lease_token
        || lease.heartbeat_sequence < identity.lease.heartbeat_sequence
    {
        bail!("supervisor-loss recovery lease differs from its exact pre-wait claim");
    }
    let mut claim = identity.claim.clone();
    claim.lease.heartbeat_sequence = lease.heartbeat_sequence;
    let cgroup = cgroup_identity(&identity)?;
    if has_wait {
        let (wait_directory, raw, bytes) = read_slot_wait(&slot_path, true)?;
        if metadata_identity(&wait_directory.metadata()?) != metadata_identity(&directory.metadata()?)
            || optional_slot_bytes(&directory, WORKER_IDENTITY_FILE)?.as_deref() != Some(identity_bytes.as_slice()) {
            bail!("supervisor slot or pre-wait identity was replaced during raw wait cleanup");
        }
        use fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup;
        if !complete_interrupted_wait_cleanup(&directory, &raw, &bytes,
            || Ok(LinuxWorkerCgroup::confirm_empty_exact(&cgroup)?),
            || Ok(LinuxWorkerCgroup::remove_empty_exact(&cgroup)?),
            || Ok(LinuxWorkerCgroup::confirm_removed_exact(&cgroup)?),
        )? { return Ok(None); }
        super::promote_owned_wait_observation(store, run_id, task_id, resource_id)?;
        return super::worker_process_exit_receipt_for_current_task(store, run_id, task_id);
    }
    let store_id = fullmag_session::host_resource_ledger::HostResourceLedger::store_id(store.root())?;
    let owner_sha256 = fullmag_session::hex_sha256(&owner_bytes);
    let worker_identity_sha256 = fullmag_session::hex_sha256(&identity_bytes);
    let proof_base = |populated_zero_observed_at| fullmag_session::FmsWorkerTreeDrainProof {
        schema_version: fullmag_session::FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA.into(),
        store_id: store_id.clone(), run_id: run_id.into(), task_id: task_id.into(),
        attempt_id: claim.attempt_id.as_str().into(), ownership_epoch: claim.ownership_epoch.value(),
        resource_id: lease.resource_id.clone(), lease_token: lease.lease_token.clone(),
        lease_heartbeat_sequence: lease.heartbeat_sequence,
        owner_sha256: owner_sha256.clone(), worker_identity_sha256: worker_identity_sha256.clone(),
        supervisor_process_id: owner.process_id, supervisor_start_token: owner.process_start_token.clone(),
        worker_process_id: identity.process_id, worker_process_start_token: identity.process_start_token.clone(),
        boot_id: identity.boot_id.clone(), pid_namespace: identity.pid_namespace.clone(),
        cgroup_namespace: identity.cgroup_namespace.clone(), mount_namespace: identity.mount_namespace.clone(),
        slot_device: identity.slot_device, slot_inode: identity.slot_inode,
        cgroup_root_path: cgroup.root_path.to_string_lossy().into_owned(),
        cgroup_root_device: cgroup.root_device, cgroup_root_inode: cgroup.root_inode,
        cgroup_path: cgroup.path.to_string_lossy().into_owned(), cgroup_device: cgroup.device,
        cgroup_inode: cgroup.inode, stop_requested, populated_zero_observed_at,
        cgroup_removed_at: None,
    };
    let empty_proof = match open_relative(&directory, SUPERVISOR_LOSS_EMPTY_FILE, false) {
        Ok(mut file) => {
            let proof: fullmag_session::FmsWorkerTreeDrainProof = serde_json::from_slice(&read_file(&mut file, MAX_BYTES)?)?;
            tree_proof_matches_identity(&proof, &identity, &store_id, &owner_sha256, &worker_identity_sha256, lease.heartbeat_sequence, stop_requested)?;
            if proof.cgroup_removed_at.is_some() { bail!("empty observation unexpectedly claims completed cgroup removal"); }
            proof
        }
        Err(error) if error.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::NotFound) => {
            if !fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_empty_exact(&cgroup)? {
                tracing::warn!(run_id, task_id, "supervisor-loss recovery cgroup is missing or populated; retaining the lease");
                return Ok(None);
            }
            let proof = proof_base(chrono::Utc::now());
            proof.validate()?;
            proof
        }
        Err(error) => return Err(error).context("read staged worker tree-empty proof"),
    };
    // Re-establish the file and directory barriers if the last publisher died after rename.
    persist_slot_record(&directory, SUPERVISOR_LOSS_EMPTY_FILE, &serde_json::to_vec(&empty_proof)?)?;
    if fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_empty_exact(&cgroup)? {
        fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::remove_empty_exact(&cgroup)?;
    } else if !fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_removed_exact(&cgroup)? {
        tracing::warn!(run_id, task_id, "exact worker cgroup is no longer provably empty; retaining the lease");
        return Ok(None);
    }
    if !fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_removed_exact(&cgroup)? {
        bail!("exact worker cgroup remained after empty-only removal");
    }
    let proof = finish_tree_drain_proof(&directory, empty_proof)?;
    tree_proof_matches_identity(&proof, &identity, &store_id, &owner_sha256, &worker_identity_sha256, lease.heartbeat_sequence, stop_requested)?;
    let proof_sha256 = fullmag_session::canonical_json_sha256(&serde_json::to_value(&proof)?);
    let receipt = worker_loss_receipt(&identity, &lease, stop_requested, proof_sha256)?;
    if let Some(existing) = store.read_worker_process_exit_receipt(run_id, &receipt.receipt_id)? {
        if existing != receipt { bail!("existing supervisor-loss worker exit receipt differs from exact tree proof"); }
    } else {
        store.commit_worker_process_exit_receipt(&receipt)?;
    }
    archive_tree_drain_slot(store, &slot_path, &receipt)?;
    confirm_tree_drain_archive(store, &receipt)?;
    Ok(Some(receipt))
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum DrainEvidenceScope { Live, Archived }

fn verify_tree_drain_slot_with(
    scope: DrainEvidenceScope,
    store: &SessionStore,
    path: &Path,
    receipt: &FmsWorkerProcessExitReceipt,
    delegation_root_override: Option<&Path>,
    confirm_removed: &mut dyn FnMut(
        &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity,
    ) -> Result<bool>,
) -> Result<()> {
    let fullmag_session::FmsWorkerProcessTerminationEvidence::SupervisorLostTreeDrained { proof_sha256 } =
        receipt.termination_evidence.as_ref().context("worker receipt has no tree-drain evidence")? else {
        bail!("worker receipt does not carry supervisor-loss tree-drain evidence");
    };
    let entries = fs::read_dir(path)?.take(5).collect::<std::io::Result<Vec<_>>>()?;
    if entries.len() != 4 || entries.iter().any(|entry| {
        let name = entry.file_name();
        name != SLOT_OWNER_FILE && name != WORKER_IDENTITY_FILE
            && name != SUPERVISOR_LOSS_EMPTY_FILE && name != SUPERVISOR_LOSS_FILE
    }) {
        bail!("supervisor-loss slot contains unexpected or incomplete recovery evidence");
    }
    let directory = open_slot(path)?;
    let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
    let owner_bytes = read_file(&mut owner_file, 16 * 1024)?;
    let owner: SupervisorSlotOwner = serde_json::from_slice(&owner_bytes)?;
    let mut identity_file = open_relative(&directory, WORKER_IDENTITY_FILE, false)?;
    let identity_bytes = read_file(&mut identity_file, MAX_BYTES)?;
    let identity: WorkerProcessIdentity = serde_json::from_slice(&identity_bytes)?;
    if scope == DrainEvidenceScope::Live {
        validate_worker_identity_with_root(&identity, &owner, &owner_bytes, &directory, false, delegation_root_override)?;
        if super::process_start_token(owner.process_id)?.as_deref() == Some(owner.process_start_token.as_str())
            || exact_worker_process_is_live(identity.process_id, &identity.process_start_token)? {
            bail!("tree-drain archive conflicts with a live exact owner or worker process");
        }
    } else {
        validate_worker_owner(&identity, &owner, &owner_bytes)?;
    }
    let mut proof_file = open_relative(&directory, SUPERVISOR_LOSS_FILE, false)?;
    let proof: fullmag_session::FmsWorkerTreeDrainProof = serde_json::from_slice(&read_file(&mut proof_file, MAX_BYTES)?)?;
    if proof.cgroup_removed_at.is_none() {
        bail!("tree-drain archive proof does not confirm child cgroup removal");
    }
    let mut empty_file = open_relative(&directory, SUPERVISOR_LOSS_EMPTY_FILE, false)?;
    let empty: fullmag_session::FmsWorkerTreeDrainProof = serde_json::from_slice(&read_file(&mut empty_file, MAX_BYTES)?)?;
    let mut expected_empty = proof.clone();
    expected_empty.cgroup_removed_at = None;
    if empty != expected_empty {
        bail!("tree-drain final proof differs from its durable populated=0 pre-removal evidence");
    }
    let store_id = fullmag_session::host_resource_ledger::HostResourceLedger::store_id(store.root())?;
    let owner_sha256 = fullmag_session::hex_sha256(&owner_bytes);
    let identity_sha256 = fullmag_session::hex_sha256(&identity_bytes);
    tree_proof_matches_identity(
        &proof, &identity, &store_id, &owner_sha256, &identity_sha256,
        receipt.lease_heartbeat_sequence, receipt.stop_requested,
    )?;
    let proof_digest = fullmag_session::canonical_json_sha256(&serde_json::to_value(&proof)?);
    if proof_digest != *proof_sha256
        || proof.run_id != receipt.run_id
        || proof.task_id != receipt.task_id
        || proof.attempt_id != receipt.attempt_id
        || proof.ownership_epoch != receipt.ownership_epoch
        || proof.resource_id != receipt.resource_id
        || proof.lease_token != receipt.lease_token
        || proof.lease_heartbeat_sequence != receipt.lease_heartbeat_sequence
        || proof.worker_process_id != receipt.process_id
        || Some(proof.worker_process_start_token.as_str()) != receipt.process_start_token.as_deref()
    {
        bail!("tree-drain proof hash or process-exit receipt identity differs");
    }
    let cgroup = cgroup_identity(&identity)?;
    if scope == DrainEvidenceScope::Live && !confirm_removed(&cgroup)? {
        bail!("tree-drain proof cgroup child path is present again");
    }
    if metadata_identity(&fs::symlink_metadata(path)?) != metadata_identity(&directory.metadata()?) {
        bail!("tree-drain supervisor slot inode changed while verifying evidence");
    }
    Ok(())
}

fn archive_tree_drain_slot(
    store: &SessionStore,
    slot_path: &Path,
    receipt: &FmsWorkerProcessExitReceipt,
) -> Result<()> {
    let mut confirm_removed = |identity: &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity| {
        fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_removed_exact(identity)
            .context("verify removal of the exact worker cgroup before archiving")
    };
    archive_tree_drain_slot_with(store, slot_path, receipt, None, &mut confirm_removed)
}

fn archive_tree_drain_slot_with(
    store: &SessionStore,
    slot_path: &Path,
    receipt: &FmsWorkerProcessExitReceipt,
    delegation_root_override: Option<&Path>,
    confirm_removed: &mut dyn FnMut(
        &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity,
    ) -> Result<bool>,
) -> Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    verify_tree_drain_slot_with(
        DrainEvidenceScope::Live,
        store,
        slot_path,
        receipt,
        delegation_root_override,
        confirm_removed,
    )?;
    let root = super::ensure_real_directory(store.root(), "worker-exit-observations")?;
    let archive = root.join(&receipt.receipt_id);
    if archive.try_exists()? {
        verify_tree_drain_slot_with(
            DrainEvidenceScope::Live,
            store,
            &archive,
            receipt,
            delegation_root_override,
            confirm_removed,
        )?;
        return Ok(());
    }
    let source_parent = super::archive_existing_parent(slot_path.parent().context("slot source parent missing")?)?;
    let target_parent = super::archive_existing_parent(&root)?;
    let directory = open_slot(slot_path)?;
    super::require_same_archive_mount(&source_parent, &target_parent)?;
    let from = std::ffi::CString::new(slot_path.file_name().context("slot source name missing")?.as_bytes())?;
    let to = std::ffi::CString::new(receipt.receipt_id.as_bytes())?;
    if unsafe { libc::renameat2(source_parent.as_raw_fd(), from.as_ptr(), target_parent.as_raw_fd(), to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 {
        return Err(std::io::Error::last_os_error()).context("archive exact supervisor-loss tree proof without overwrite");
    }
    if metadata_identity(&fs::symlink_metadata(&archive)?) != metadata_identity(&directory.metadata()?) {
        bail!("archived supervisor-loss slot inode differs from the exact source");
    }
    source_parent.sync_all()?;
    target_parent.sync_all()?;
    File::open(store.root())?.sync_all()?;
    verify_tree_drain_slot_with(
        DrainEvidenceScope::Live,
        store,
        &archive,
        receipt,
        delegation_root_override,
        confirm_removed,
    )
}

pub(super) fn confirm_tree_drain_archive(
    store: &SessionStore,
    receipt: &FmsWorkerProcessExitReceipt,
) -> Result<()> {
    let mut confirm_removed = |identity: &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity| {
        fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroup::confirm_removed_exact(identity)
            .context("verify removal of the archived worker cgroup")
    };
    confirm_tree_drain_archive_with(store, receipt, None, &mut confirm_removed)
}

fn confirm_tree_drain_archive_with(
    store: &SessionStore,
    receipt: &FmsWorkerProcessExitReceipt,
    delegation_root_override: Option<&Path>,
    confirm_removed: &mut dyn FnMut(
        &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity,
    ) -> Result<bool>,
) -> Result<()> {
    if !matches!(receipt.termination_evidence.as_ref(),
        Some(fullmag_session::FmsWorkerProcessTerminationEvidence::SupervisorLostTreeDrained { .. }))
    {
        return Ok(());
    }
    let archived = fullmag_session::repository_path::checked_path(
        store.root(), &format!("worker-exit-observations/{}", receipt.receipt_id),
    )?;
    if archived.try_exists()? {
        if store.read_worker_process_exit_receipt(&receipt.run_id, &receipt.receipt_id)?.as_ref() != Some(receipt) {
            bail!("archived tree proof does not match the canonical process exit receipt");
        }
        verify_tree_drain_slot_with(
            DrainEvidenceScope::Archived,
            store,
            &archived,
            receipt,
            delegation_root_override,
            confirm_removed,
        )?;
        confirm_archive_barriers(store, &archived)
    } else {
        let active = fullmag_session::repository_path::checked_path(
            store.root(), &format!("supervisor-slots/resource-{}", fullmag_session::hex_sha256(receipt.resource_id.as_bytes())),
        )?;
        archive_tree_drain_slot_with(
            store,
            &active,
            receipt,
            delegation_root_override,
            confirm_removed,
        )
    }
}

fn confirm_archive_barriers(store: &SessionStore, archive: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let source = store.root().join("supervisor-slots");
    let target = archive.parent().context("archived evidence parent missing")?;
    for path in [archive, target, source.as_path(), store.root()] {
        OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(path)?.sync_all()?;
    }
    Ok(())
}

/// Hold both original evidence locks across the canonical publication and rename.
/// No missing file can select the separate lost-supervisor recovery protocol.
pub(super) struct PinnedWait {
    pub(super) raw: RawObservation,
    pub(super) owner: SupervisorSlotOwner,
    _owner_lock: File,
    _publisher_lock: EvidencePublicationLock,
}

fn require_failed_wait(raw: &RawObservation) -> Result<()> {
    if !(0x100..=0xff00).contains(&raw.unix_wait_status)
        || raw.unix_wait_status & 0xff != 0
        || raw.stop_requested || raw.timed_out || raw.control_failure_reason.is_some()
    {
        bail!("settlement requires an ordinary nonzero worker exit");
    }
    Ok(())
}

pub(super) fn pin_wait(path: &Path, hashes: [&str; 4]) -> Result<PinnedWait> {
    use std::os::fd::AsRawFd;
    let directory = open_slot(path)?;
    let publisher_lock = EvidencePublicationLock::acquire(&directory)?;
    let mut owner_lock = open_relative(&directory, SLOT_OWNER_FILE, false)?;
    if unsafe { libc::flock(owner_lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error()).context("lock observed slot owner");
    }
    let entries = fs::read_dir(path)?.take(5).collect::<std::io::Result<Vec<_>>>()?;
    let names = [SLOT_OWNER_FILE, WORKER_IDENTITY_FILE, OBSERVATION_FILE, CLEANUP_FILE];
    if entries.len() != names.len() {
        bail!("observed slot must contain exactly four pinned records");
    }
    let owner_bytes = read_file(&mut owner_lock, 16 * 1024)?;
    let owner: SupervisorSlotOwner = serde_json::from_slice(&owner_bytes)?;
    let raw = read_slot_observation(path)?;
    require_failed_wait(&raw)?;
    for (name, expected) in names.into_iter().zip(hashes) {
        let bytes = read_file(&mut open_relative(&directory, name, false)?, MAX_BYTES)?;
        if fullmag_session::hex_sha256(&bytes) != expected {
            bail!("settlement evidence pin changed for {name}");
        }
        if name == WORKER_IDENTITY_FILE {
            let identity: WorkerProcessIdentity = serde_json::from_slice(&bytes)?;
            validate_worker_identity(&identity, &owner, &owner_bytes, &directory, false)?;
            if identity.lease != raw.lease || identity.observed_at > raw.observed_at {
                bail!("pre-wait lease or observation time differs");
            }
        }
    }
    if raw.owner_sha256 != hashes[0] || fullmag_session::hex_sha256(&owner_bytes) != hashes[0]
        || metadata_identity(&fs::symlink_metadata(path)?) != metadata_identity(&directory.metadata()?)
    {
        bail!("observed slot or owner changed during validation");
    }
    Ok(PinnedWait { raw, owner, _owner_lock: owner_lock, _publisher_lock: publisher_lock })
}

pub(super) fn read_pending(
    store: &SessionStore, run_id: &str, task_id: &str, resource_id: &str,
) -> Result<Option<RawObservation>> {
    let relative = format!("supervisor-slots/resource-{}", fullmag_session::hex_sha256(resource_id.as_bytes()));
    let path = fullmag_session::repository_path::checked_path(store.root(), &relative)?;
    if !path.try_exists()? { return Ok(None); }
    let directory = open_slot(&path)?;
    let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
    let owner: SupervisorSlotOwner = serde_json::from_slice(&read_file(&mut owner_file, 16 * 1024)?)?;
    if owner.schema_version != SLOT_SCHEMA { return Ok(None); }
    if owner.run_id != run_id || owner.task_id != task_id || owner.resource_id.as_deref() != Some(resource_id) {
        bail!("pending wait observation slot belongs to another task");
    }
    if super::process_start_token(owner.process_id)?.as_deref() == Some(owner.process_start_token.as_str()) {
        bail!("pending wait observation still has a live supervisor owner");
    }
    if !path.join(OBSERVATION_FILE).try_exists()? { return Ok(None); }
    let raw = read_slot_observation(&path)?;
    if super::process_start_token(raw.process_id)?.as_deref() == Some(raw.process_start_token.as_str()) {
        bail!("reaped child observation conflicts with a live exact process identity");
    }
    Ok(Some(raw))
}

/// Archive the complete slot only after the ordinary canonical receipt exists.
pub(super) fn archive_published(store: &SessionStore, slot_path: &Path) -> Result<()> {
    archive_canonical_slot(store, slot_path, true)
}

fn archive_canonical_slot(store: &SessionStore, slot_path: &Path, current_scope: bool) -> Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    let raw = read_slot_observation_for_scope(slot_path, current_scope)?;
    let (boot, pid_namespace) = namespace()?;
    if raw.boot_id == boot && raw.pid_namespace == pid_namespace
        && super::process_start_token(raw.supervisor_process_id)?.as_deref() == Some(raw.supervisor_start_token.as_str())
        && raw.supervisor_process_id != std::process::id() {
        bail!("raw observation archive is owned by another live supervisor");
    }
    let expected = super::worker_process_exit_receipt(&raw.claim, &raw.lease, &raw.outcome())?;
    let receipt = store.read_worker_process_exit_receipt(raw.claim.run_id.as_str(), &expected.receipt_id)?
        .context("raw wait observation cannot be archived before canonical receipt publication")?;
    raw.validate_receipt(&receipt)?;
    let entries = fs::read_dir(slot_path)?.take(6).collect::<std::io::Result<Vec<_>>>()?;
    if !matches!(entries.len(), 3..=5) || entries.iter().any(|entry| {
        let name = entry.file_name();
        name != SLOT_OWNER_FILE && name != OBSERVATION_FILE && name != CLEANUP_FILE
            && name != WORKER_IDENTITY_FILE && name != WAIT_EMPTY_FILE
    }) {
        bail!("raw wait observation slot has unexpected evidence");
    }
    let root = super::ensure_real_directory(store.root(), "worker-exit-observations")?;
    let archive = root.join(&receipt.receipt_id);
    let source_parent = super::archive_existing_parent(slot_path.parent().context("slot parent missing")?)?;
    let target_parent = super::archive_existing_parent(&root)?;
    let directory = open_slot(slot_path)?;
    super::require_same_archive_mount(&source_parent, &target_parent)?;
    let from = std::ffi::CString::new(slot_path.file_name().context("slot name missing")?.as_bytes())?;
    let to = std::ffi::CString::new(receipt.receipt_id.as_bytes())?;
    if unsafe { libc::renameat2(source_parent.as_raw_fd(), from.as_ptr(), target_parent.as_raw_fd(), to.as_ptr(), libc::RENAME_NOREPLACE) } != 0 {
        return Err(std::io::Error::last_os_error()).context("archive published raw wait observation without overwrite");
    }
    if metadata_identity(&fs::symlink_metadata(&archive)?) != metadata_identity(&directory.metadata()?) {
        bail!("archived wait observation inode changed");
    }
    source_parent.sync_all()?;
    target_parent.sync_all()?;
    File::open(store.root())?.sync_all()?;
    Ok(())
}

/// An automatic retry may clear the current catalog attempt/resource before
/// normal slot release. Archive only already-canonical evidence for this task;
/// unpromoted raw evidence still requires the current exact attempt below.
pub(super) fn archive_canonical_task_slots(store: &SessionStore, run_id: &str, task_id: &str) -> Result<()> {
    let root = fullmag_session::repository_path::checked_path(store.root(), "supervisor-slots")?;
    if !root.try_exists()? { return Ok(()); }
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("resource-") { continue; }
        let path = fullmag_session::repository_path::checked_path(&root, &entry.file_name().to_string_lossy())?;
        let directory = open_slot(&path)?;
        let mut owner_file = open_relative(&directory, SLOT_OWNER_FILE, false)?;
        let owner: SupervisorSlotOwner = serde_json::from_slice(&read_file(&mut owner_file, 16 * 1024)?)?;
        if owner.schema_version != SLOT_SCHEMA || owner.run_id != run_id || owner.task_id != task_id { continue; }
        let resource_id = owner.resource_id.as_deref().context("v4 slot resource identity missing")?;
        if entry.file_name() != format!("resource-{}", fullmag_session::hex_sha256(resource_id.as_bytes())).as_str() {
            bail!("canonical wait archive slot is outside its exact resource path");
        }
        if !path.join(OBSERVATION_FILE).try_exists()? { continue; }
        // A canonical receipt may predate the replacement namespace even if
        // the old process crashed before renaming this slot into history.
        let raw = read_slot_observation_for_scope(&path, false)?;
        let expected = super::worker_process_exit_receipt(&raw.claim, &raw.lease, &raw.outcome())?;
        if let Some(receipt) = store.read_worker_process_exit_receipt(run_id, &expected.receipt_id)? {
            raw.validate_receipt(&receipt)?;
            archive_canonical_slot(store, &path, false)?;
        }
    }
    Ok(())
}

/// Complete durability barriers after a crash between rename and directory fsync.
/// Legacy receipts have no raw archive; they retain their existing contract.
pub(super) fn confirm_archived(store: &SessionStore, receipt: &FmsWorkerProcessExitReceipt) -> Result<()> {
    if matches!(receipt.termination_evidence.as_ref(),
        Some(fullmag_session::FmsWorkerProcessTerminationEvidence::SupervisorLostTreeDrained { .. }))
    {
        return confirm_tree_drain_archive(store, receipt);
    }
    let relative = format!("worker-exit-observations/{}", receipt.receipt_id);
    let archive = fullmag_session::repository_path::checked_path(store.root(), &relative)?;
    if !archive.try_exists()? { return Ok(()); }
    // This is authentication/durability of already canonical history, not
    // permission to promote an unknown process exit in a replacement runtime.
    let raw = read_slot_observation_for_scope(&archive, false)?;
    raw.validate_receipt(receipt)?;
    File::open(&archive)?.sync_all()?;
    File::open(archive.parent().context("raw archive parent missing")?)?.sync_all()?;
    File::open(store.root().join("supervisor-slots"))?.sync_all()?;
    File::open(store.root())?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_application::{AttemptId, LeaseToken, OwnershipEpoch, ResourceBudget, ResourceKind, ResourceLease, RunId, TaskId};
    use std::collections::BTreeSet;
    use std::process::{Command, Stdio};

    #[test]
    fn settlement_requires_four_exact_files_and_a_plain_nonzero_wait() {
        let (root, _store, mut slot, raw) = actual_wait_fixture();
        let hashes = [SLOT_OWNER_FILE, WORKER_IDENTITY_FILE, OBSERVATION_FILE, CLEANUP_FILE]
            .map(|name| fullmag_session::hex_sha256(&fs::read(slot.path.join(name)).unwrap()));
        let pins = hashes.each_ref().map(String::as_str);
        let evidence = pin_wait(&slot.path, pins).unwrap();
        assert_eq!(evidence.raw.outcome().output.status.code(), Some(7));
        assert!(pin_wait(&slot.path, pins).is_err(), "publisher lock must be exclusive");
        drop(evidence);
        for index in 0..4 {
            let mut bad = pins;
            bad[index] = "changed";
            assert!(pin_wait(&slot.path, bad).is_err());
        }
        for status in [0, 9, 0x10000, 0x10100] {
            let mut invalid = raw.clone();
            invalid.unix_wait_status = status;
            assert!(require_failed_wait(&invalid).is_err());
        }
        for (timeout, stop, control) in [(true, false, None), (false, true, None),
            (false, false, Some("uncertain".to_owned()))] {
            let mut invalid = raw.clone();
            invalid.timed_out = timeout;
            invalid.stop_requested = stop;
            invalid.control_failure_reason = control;
            assert!(require_failed_wait(&invalid).is_err());
        }
        fs::remove_file(slot.path.join(WORKER_IDENTITY_FILE)).unwrap();
        assert!(pin_wait(&slot.path, pins).is_err(), "no legacy fallback for a missing identity");
        slot.released = true;
        fs::remove_dir_all(root).unwrap();
    }

    fn actual_wait_fixture() -> (PathBuf, SessionStore, super::super::SupervisorSlot, RawObservation) {
        wait_fixture_at_heartbeat(1)
    }

    fn wait_fixture_at_heartbeat(heartbeat_sequence: u64) -> (PathBuf, SessionStore, super::super::SupervisorSlot, RawObservation) {
        let root = std::env::temp_dir().join(format!("fullmag-raw-wait-{}", uuid::Uuid::new_v4()));
        let store = SessionStore::open(&root).unwrap();
        let claim = TaskClaim {
            run_id: RunId::parse("run-observed").unwrap(),
            task_id: TaskId::parse("task-observed").unwrap(),
            attempt_id: AttemptId::parse("attempt-observed").unwrap(),
            ownership_epoch: OwnershipEpoch::new(1).unwrap(),
            lease: ResourceLease {
                resource_id: "cpu-observed".into(), kind: ResourceKind::Cpu,
                budget: ResourceBudget { cpu_millis: 1000, memory_bytes: 1048576, gpu_memory_bytes: 0, storage_bytes: 1048576 },
                lease_token: LeaseToken::parse("lease-observed").unwrap(), heartbeat_sequence,
            },
        };
        let now = chrono::Utc::now();
        let lease = FmsResourceLease {
            schema_version: fullmag_session::FMS_RESOURCE_LEASE_SCHEMA.into(), resource_id: claim.lease.resource_id.clone(),
            kind: fullmag_session::FmsResourceKind::Cpu,
            budget: fullmag_session::FmsResourceBudget { cpu_millis: 1000, memory_bytes: 1048576, gpu_memory_bytes: 0, storage_bytes: 1048576 },
            run_id: claim.run_id.as_str().into(), task_id: claim.task_id.as_str().into(), attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: 1, lease_token: claim.lease.lease_token.as_str().into(),
            state: fullmag_session::FmsResourceLeaseState::Active, acquired_at: now, heartbeat_at: now,
            heartbeat_sequence, released_at: None, host_launch_binding: None,
        };
        let slot = super::super::SupervisorSlot::acquire(&store, claim.run_id.as_str(), claim.task_id.as_str(), &lease.resource_id, 1, false).unwrap();
        let publisher = ObservationPublisher::new(&slot.path, &claim, &lease).unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "exit 7"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = super::super::owned_worker_process::OwnedWorkerProcess::spawn(&mut command, &BTreeSet::new(), None, None).unwrap();
        let identity = child.pre_reap_identity().clone();
        publisher.bind_child(&identity).unwrap();
        let status = child.wait_with_reap_observer(|status| {
            publisher.publish_reaped(status, identity.process_id, Some(&identity.start_token), false, false, None);
        }).unwrap();
        assert_eq!(status.code(), Some(7));
        let before_cleanup: RawObservation = serde_json::from_slice(&fs::read(slot.path.join(OBSERVATION_FILE)).unwrap()).unwrap();
        assert_eq!(before_cleanup.outcome().output.status.code(), Some(7));
        assert!(!slot.path.join(CLEANUP_FILE).exists());
        assert!(read_slot_observation(&slot.path).is_err(), "raw root exit alone cannot authorize replay/release");
        publisher.confirm_cleanup();
        let raw = read_slot_observation(&slot.path).unwrap();
        assert_eq!(raw.outcome().output.status.code(), Some(7));
        assert_eq!(raw.process_start_token, identity.start_token);
        (root, store, slot, raw)
    }

    #[test]
    fn evidence_publication_lock_releases_while_a_descriptor_copy_is_alive() {
        let root = tempfile::tempdir().unwrap();
        let directory = open_slot(root.path()).unwrap();
        let lock = EvidencePublicationLock::acquire(&directory).unwrap();
        let inherited = lock.0.try_clone().unwrap();
        assert!(EvidencePublicationLock::acquire(&directory).is_err());

        drop(lock);
        let _next_publisher = EvidencePublicationLock::acquire(&directory).unwrap();
        assert!(inherited.metadata().unwrap().is_dir());
    }

    #[test]
    fn interrupted_recovery_record_is_never_visible_and_canonical_bytes_are_immutable() {
        let root = tempfile::tempdir().unwrap();
        let directory = open_slot(root.path()).unwrap();
        let name = SUPERVISOR_LOSS_EMPTY_FILE;
        let expected = br#"{"test":"complete"}"#;
        let failed = persist_slot_record_with(&directory, name, expected, |file, bytes| {
            file.write_all(&bytes[..5])?;
            bail!("interrupted evidence publication")
        });
        assert!(failed.is_err());
        assert!(optional_slot_bytes(&directory, name).unwrap().is_none());
        persist_slot_record(&directory, name, expected).unwrap();
        persist_slot_record(&directory, name, expected).unwrap();
        assert!(persist_slot_record(&directory, name, b"other bytes").is_err());
        assert_eq!(fs::read(root.path().join(name)).unwrap().as_slice(), expected);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn recovered_raw_wait_preserves_its_exit_status_across_interrupted_empty_cleanup() {
        let (root, _store, slot, _) = actual_wait_fixture();
        fs::remove_file(slot.path.join(CLEANUP_FILE)).unwrap();
        let (directory, raw, bytes) = read_slot_wait(&slot.path, true).unwrap();
        assert_eq!(raw.outcome().output.status.code(), Some(7));
        assert!(!complete_interrupted_wait_cleanup(&directory, &raw, &bytes,
            || Ok(false), || panic!("a missing cgroup cannot be removed"), || Ok(true)).unwrap());
        assert!(!slot.path.join(WAIT_EMPTY_FILE).exists());
        assert!(complete_interrupted_wait_cleanup(&directory, &raw, &bytes,
            || Ok(true), || bail!("interruption following empty-only removal"), || Ok(true)).is_err());
        assert!(slot.path.join(WAIT_EMPTY_FILE).is_file());
        assert!(!slot.path.join(CLEANUP_FILE).exists());
        // A repopulated or replaced child still forbids confirming the original cleanup.
        assert!(!complete_interrupted_wait_cleanup(&directory, &raw, &bytes,
            || Ok(false), || panic!("must never signal a worker"), || Ok(false)).unwrap());
        assert!(complete_interrupted_wait_cleanup(&directory, &raw, &bytes,
            || Ok(false), || panic!("already absent"), || Ok(true)).unwrap());
        let confirmed = read_slot_observation(&slot.path).unwrap();
        assert_eq!(confirmed.outcome().output.status.code(), Some(7));
        assert_eq!(fs::read(slot.path.join(OBSERVATION_FILE)).unwrap(), bytes);
        let mut changed = raw.clone();
        changed.slot_inode += 1;
        assert!(complete_interrupted_wait_cleanup(&directory, &changed, &bytes,
            || Ok(true), || panic!("foreign intent"), || Ok(true)).is_err());
        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_heartbeat_has_no_solver_effect_and_start_stop_remain_fenced() {
        use fullmag_application::WorkerCommand;
        assert!(!command_has_solver_effect(&WorkerCommand::Heartbeat { lease_heartbeat_sequence: 2 }));
        assert!(command_has_solver_effect(&WorkerCommand::Start));
        assert!(command_has_solver_effect(&WorkerCommand::Stop { reason: "operator".into() }));
    }

    #[test]
    fn supervisor_loss_proof_requires_the_exact_persisted_cgroup_identity() {
        let (root, store, slot, raw) = actual_wait_fixture();
        let cgroup_root = root.join("delegated-cgroups");
        let cgroup_name = format!("fullmag-worker-{}", uuid::Uuid::new_v4());
        let cgroup_path = cgroup_root.join(cgroup_name);
        fs::create_dir(&cgroup_root).unwrap();
        fs::create_dir(&cgroup_path).unwrap();
        let root_identity = metadata_identity(&fs::symlink_metadata(&cgroup_root).unwrap());
        let child_identity = metadata_identity(&fs::symlink_metadata(&cgroup_path).unwrap());
        let owner_bytes = fs::read(&slot.owner_path).unwrap();
        let owner: super::super::SupervisorSlotOwner = serde_json::from_slice(&owner_bytes).unwrap();
        let (boot_id, pid_namespace) = namespace().unwrap();
        let (slot_device, slot_inode, _) = metadata_identity(&fs::symlink_metadata(&slot.path).unwrap());
        let identity = WorkerProcessIdentity {
            schema_version: WORKER_IDENTITY_SCHEMA.into(),
            owner_sha256: fullmag_session::hex_sha256(&owner_bytes),
            supervisor_process_id: owner.process_id,
            supervisor_start_token: owner.process_start_token,
            boot_id,
            pid_namespace,
            cgroup_namespace: fs::read_link("/proc/self/ns/cgroup").unwrap().to_string_lossy().into_owned(),
            mount_namespace: fs::read_link("/proc/self/ns/mnt").unwrap().to_string_lossy().into_owned(),
            slot_device,
            slot_inode,
            claim: raw.claim.clone(),
            lease: raw.lease.clone(),
            process_id: raw.process_id,
            process_start_token: raw.process_start_token.clone(),
            worker_cgroup_path: Some(cgroup_path.to_string_lossy().into_owned()),
            worker_cgroup_identity: Some((child_identity.0, child_identity.1)),
            worker_cgroup_root_path: Some(cgroup_root.to_string_lossy().into_owned()),
            worker_cgroup_root_identity: Some((root_identity.0, root_identity.1)),
            observed_at: chrono::Utc::now(),
        };
        let owner_sha256 = fullmag_session::hex_sha256(&owner_bytes);
        let identity_sha256 = fullmag_session::hex_sha256(&serde_json::to_vec(&identity).unwrap());
        let cgroup = cgroup_identity(&identity).unwrap();
        let store_id = fullmag_session::host_resource_ledger::HostResourceLedger::store_id(store.root()).unwrap();
        let mut proof = fullmag_session::FmsWorkerTreeDrainProof {
            schema_version: fullmag_session::FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA.into(),
            store_id: store_id.clone(),
            run_id: raw.claim.run_id.as_str().into(),
            task_id: raw.claim.task_id.as_str().into(),
            attempt_id: raw.claim.attempt_id.as_str().into(),
            ownership_epoch: raw.claim.ownership_epoch.value(),
            resource_id: raw.lease.resource_id.clone(),
            lease_token: raw.lease.lease_token.clone(),
            lease_heartbeat_sequence: raw.lease.heartbeat_sequence,
            owner_sha256: owner_sha256.clone(),
            worker_identity_sha256: identity_sha256.clone(),
            supervisor_process_id: identity.supervisor_process_id,
            supervisor_start_token: identity.supervisor_start_token.clone(),
            worker_process_id: identity.process_id,
            worker_process_start_token: identity.process_start_token.clone(),
            boot_id: identity.boot_id.clone(),
            pid_namespace: identity.pid_namespace.clone(),
            cgroup_namespace: identity.cgroup_namespace.clone(),
            mount_namespace: identity.mount_namespace.clone(),
            slot_device,
            slot_inode,
            cgroup_root_path: cgroup.root_path.to_string_lossy().into_owned(),
            cgroup_root_device: cgroup.root_device,
            cgroup_root_inode: cgroup.root_inode,
            cgroup_path: cgroup.path.to_string_lossy().into_owned(),
            cgroup_device: cgroup.device,
            cgroup_inode: cgroup.inode,
            stop_requested: false,
            populated_zero_observed_at: chrono::Utc::now(),
            cgroup_removed_at: None,
        };

        tree_proof_matches_identity(
            &proof,
            &identity,
            &store_id,
            &owner_sha256,
            &identity_sha256,
            raw.lease.heartbeat_sequence,
            false,
        )
        .unwrap();
        for invalid in [
            "different-store".to_owned(),
            "sha256:too-short".to_owned(),
            "a".repeat(64),
            format!("sha256:{}", "A".repeat(64)),
            format!("sha256:{}", "a".repeat(63)),
        ] {
            let mut malformed = proof.clone();
            malformed.store_id = invalid;
            assert!(malformed.validate().is_err());
        }
        let mut stale = proof.clone();
        stale.lease_heartbeat_sequence = 0;
        assert!(tree_proof_matches_identity(
            &stale, &identity, &store_id, &owner_sha256, &identity_sha256, 0, false,
        ).is_err());
        proof.cgroup_inode = proof.cgroup_inode.saturating_add(1);
        assert!(
            tree_proof_matches_identity(
                &proof,
                &identity,
                &store_id,
                &owner_sha256,
                &identity_sha256,
                raw.lease.heartbeat_sequence,
                false,
            )
            .is_err(),
            "a proof for a replaced cgroup inode must not authenticate this worker"
        );
        let mut missing_cgroup = identity;
        missing_cgroup.worker_cgroup_identity = None;
        assert!(cgroup_identity(&missing_cgroup).is_err());

        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn committed_supervisor_loss_receipt_archives_active_proof_after_restart() {
        // The supervisor can disappear before sending its first heartbeat.
        let (root, store, slot, raw) = wait_fixture_at_heartbeat(0);
        let cgroup_root = root.join("delegated-cgroups");
        let cgroup_path = cgroup_root.join(format!("fullmag-worker-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&cgroup_root).unwrap();
        fs::create_dir(&cgroup_path).unwrap();
        let root_identity = metadata_identity(&fs::symlink_metadata(&cgroup_root).unwrap());
        let child_identity = metadata_identity(&fs::symlink_metadata(&cgroup_path).unwrap());

        let mut owner: super::super::SupervisorSlotOwner =
            serde_json::from_slice(&fs::read(&slot.owner_path).unwrap()).unwrap();
        owner.process_id = u32::MAX;
        owner.process_start_token = "linux-starttime-1".into();
        let owner_bytes = serde_json::to_vec(&owner).unwrap();
        fs::write(&slot.owner_path, &owner_bytes).unwrap();
        let (boot_id, pid_namespace) = namespace().unwrap();
        let (slot_device, slot_inode, _) = metadata_identity(&fs::symlink_metadata(&slot.path).unwrap());
        let identity = WorkerProcessIdentity {
            schema_version: WORKER_IDENTITY_SCHEMA.into(),
            owner_sha256: fullmag_session::hex_sha256(&owner_bytes),
            supervisor_process_id: owner.process_id,
            supervisor_start_token: owner.process_start_token.clone(),
            boot_id,
            pid_namespace,
            cgroup_namespace: fs::read_link("/proc/self/ns/cgroup").unwrap().to_string_lossy().into_owned(),
            mount_namespace: fs::read_link("/proc/self/ns/mnt").unwrap().to_string_lossy().into_owned(),
            slot_device,
            slot_inode,
            claim: raw.claim.clone(),
            lease: raw.lease.clone(),
            process_id: u32::MAX - 1,
            process_start_token: "linux-starttime-2".into(),
            worker_cgroup_path: Some(cgroup_path.to_string_lossy().into_owned()),
            worker_cgroup_identity: Some((child_identity.0, child_identity.1)),
            worker_cgroup_root_path: Some(cgroup_root.to_string_lossy().into_owned()),
            worker_cgroup_root_identity: Some((root_identity.0, root_identity.1)),
            observed_at: chrono::Utc::now(),
        };
        let identity_bytes = serde_json::to_vec(&identity).unwrap();
        fs::write(slot.path.join(WORKER_IDENTITY_FILE), &identity_bytes).unwrap();
        for name in [OBSERVATION_FILE, CLEANUP_FILE] {
            fs::remove_file(slot.path.join(name)).unwrap();
        }

        let cgroup = cgroup_identity(&identity).unwrap();
        let store_id = fullmag_session::host_resource_ledger::HostResourceLedger::store_id(store.root()).unwrap();
        let owner_sha256 = fullmag_session::hex_sha256(&owner_bytes);
        let worker_identity_sha256 = fullmag_session::hex_sha256(&identity_bytes);
        let observed_empty_at = chrono::Utc::now();
        let empty_proof = fullmag_session::FmsWorkerTreeDrainProof {
            schema_version: fullmag_session::FMS_WORKER_TREE_DRAIN_PROOF_SCHEMA.into(),
            store_id: store_id.clone(),
            run_id: raw.claim.run_id.as_str().into(),
            task_id: raw.claim.task_id.as_str().into(),
            attempt_id: raw.claim.attempt_id.as_str().into(),
            ownership_epoch: raw.claim.ownership_epoch.value(),
            resource_id: raw.lease.resource_id.clone(),
            lease_token: raw.lease.lease_token.clone(),
            lease_heartbeat_sequence: raw.lease.heartbeat_sequence,
            owner_sha256: owner_sha256.clone(),
            worker_identity_sha256: worker_identity_sha256.clone(),
            supervisor_process_id: identity.supervisor_process_id,
            supervisor_start_token: identity.supervisor_start_token.clone(),
            worker_process_id: identity.process_id,
            worker_process_start_token: identity.process_start_token.clone(),
            boot_id: identity.boot_id.clone(),
            pid_namespace: identity.pid_namespace.clone(),
            cgroup_namespace: identity.cgroup_namespace.clone(),
            mount_namespace: identity.mount_namespace.clone(),
            slot_device,
            slot_inode,
            cgroup_root_path: cgroup.root_path.to_string_lossy().into_owned(),
            cgroup_root_device: cgroup.root_device,
            cgroup_root_inode: cgroup.root_inode,
            cgroup_path: cgroup.path.to_string_lossy().into_owned(),
            cgroup_device: cgroup.device,
            cgroup_inode: cgroup.inode,
            stop_requested: false,
            populated_zero_observed_at: observed_empty_at,
            cgroup_removed_at: None,
        };
        empty_proof.validate().unwrap();
        fs::write(
            slot.path.join(SUPERVISOR_LOSS_EMPTY_FILE),
            serde_json::to_vec(&empty_proof).unwrap(),
        )
        .unwrap();
        // A crash between the final proof and the receipt must preserve the
        // original removal timestamp and digest when the scheduler restarts.
        fs::remove_dir(&cgroup_path).unwrap();
        let directory = open_slot(&slot.path).unwrap();
        let final_proof = finish_tree_drain_proof(&directory, empty_proof.clone()).unwrap();
        assert_eq!(finish_tree_drain_proof(&directory, empty_proof.clone()).unwrap(), final_proof);
        let mut foreign = empty_proof;
        foreign.cgroup_inode += 1;
        assert!(finish_tree_drain_proof(&directory, foreign).is_err());
        let proof_sha256 = fullmag_session::canonical_json_sha256(&serde_json::to_value(&final_proof).unwrap());
        let receipt = worker_loss_receipt(&identity, &identity.lease, false, proof_sha256).unwrap();
        let receipt_path = fullmag_session::repository_path::checked_path(store.root(), &receipt.relative_path().unwrap()).unwrap();
        fs::create_dir_all(receipt_path.parent().unwrap()).unwrap();
        fs::write(&receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
        let committed = store
            .read_worker_process_exit_receipt(&receipt.run_id, &receipt.receipt_id)
            .unwrap()
            .unwrap();

        // Simulate process death after the canonical receipt commit, before rename.
        let fake_delegation_root = cgroup_root.clone();
        let mut exact_empty_tree = |observed: &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity| {
            Ok(observed == &cgroup && !observed.path.exists())
        };
        let other_delegation = root.join("replacement-delegation");
        fs::create_dir(&other_delegation).unwrap();
        assert!(confirm_tree_drain_archive_with(&store, &committed, Some(&other_delegation),
            &mut exact_empty_tree).is_err(), "the active slot still needs its exact live delegation");
        assert!(slot.path.exists());
        confirm_tree_drain_archive_with(
            &store,
            &committed,
            Some(&fake_delegation_root),
            &mut exact_empty_tree,
        )
        .unwrap();
        assert!(!slot.path.exists());
        let archived = store.root().join("worker-exit-observations").join(&receipt.receipt_id);
        assert!(archived.is_dir());
        let mut no_live_probe = |_: &fullmag_runtime_control::worker_cgroup::LinuxWorkerCgroupIdentity| -> Result<bool> {
            panic!("canonical published history must not probe a replacement runtime")
        };
        let slots = store.root().join("supervisor-slots");
        let saved_slots = store.root().join("moved-test-slots");
        fs::rename(&slots, &saved_slots).unwrap();
        assert!(confirm_tree_drain_archive_with(&store, &committed, Some(&other_delegation),
            &mut no_live_probe).is_err(), "the source parent barrier is required even after rename");
        fs::rename(saved_slots, slots).unwrap();
        confirm_tree_drain_archive_with(&store, &committed, Some(&other_delegation), &mut no_live_probe).unwrap();
        let mut foreign_receipt = committed.clone();
        foreign_receipt.observed_at += chrono::Duration::seconds(1);
        assert!(confirm_tree_drain_archive_with(&store, &foreign_receipt, Some(&other_delegation),
            &mut no_live_probe).is_err());

        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn raw_wait_is_durable_without_any_canonical_store_exit_or_new_command() {
        let (root, store, slot, raw) = actual_wait_fixture();
        assert!(store.list_worker_process_exit_receipts(raw.claim.run_id.as_str()).unwrap().is_empty());
        assert!(read_pending(&store, raw.claim.run_id.as_str(), raw.claim.task_id.as_str(), &raw.lease.resource_id).is_err(), "a live supervisor cannot be borrowed by replay");
        drop(slot); // Drop must preserve evidence, not remove its immutable owner.
        assert!(root.join(format!("supervisor-slots/resource-{}", fullmag_session::hex_sha256(raw.lease.resource_id.as_bytes()))).join(OBSERVATION_FILE).is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn raw_wait_rejects_owner_change_partial_record_hardlink_and_changed_status() {
        let (root, _store, slot, raw) = actual_wait_fixture();
        let mut receipt = super::super::worker_process_exit_receipt(&raw.claim, &raw.lease, &raw.outcome()).unwrap();
        raw.validate_receipt(&receipt).unwrap();
        receipt.exit_code = Some(0);
        assert!(raw.validate_receipt(&receipt).is_err());
        let path = slot.path.join(OBSERVATION_FILE);
        let bytes = fs::read(&path).unwrap();
        fs::hard_link(&path, slot.path.join("extra-link")).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        fs::remove_file(slot.path.join("extra-link")).unwrap();
        fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        fs::write(&path, bytes).unwrap();
        let mut owner: SupervisorSlotOwner = serde_json::from_slice(&fs::read(&slot.owner_path).unwrap()).unwrap();
        owner.task_id = "task-another".into();
        fs::write(&slot.owner_path, serde_json::to_vec(&owner).unwrap()).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canonical_history_authentication_does_not_reinterpret_old_pid_namespace() {
        let (root, _store, slot, mut raw) = actual_wait_fixture();
        let receipt = super::super::worker_process_exit_receipt(&raw.claim, &raw.lease, &raw.outcome()).unwrap();
        raw.boot_id = uuid::Uuid::new_v4().to_string();
        raw.pid_namespace = "pid:[old-retired-namespace]".into();
        raw.cgroup_namespace = "cgroup:[old-retired-namespace]".into();
        raw.mount_namespace = "mnt:[old-retired-namespace]".into();
        let bytes = serde_json::to_vec(&raw).unwrap();
        fs::write(slot.path.join(OBSERVATION_FILE), &bytes).unwrap();
        let cleanup_path = slot.path.join(CLEANUP_FILE);
        let mut cleanup: CleanupObservation = serde_json::from_slice(&fs::read(&cleanup_path).unwrap()).unwrap();
        cleanup.raw_sha256 = fullmag_session::hex_sha256(&bytes);
        fs::write(&cleanup_path, serde_json::to_vec(&cleanup).unwrap()).unwrap();
        assert!(
            read_slot_observation_for_scope(&slot.path, false).is_err(),
            "historical proof still requires agreement with the pre-wait identity"
        );

        let identity_path = slot.path.join(WORKER_IDENTITY_FILE);
        let mut identity: WorkerProcessIdentity =
            serde_json::from_slice(&fs::read(&identity_path).unwrap()).unwrap();
        identity.boot_id.clone_from(&raw.boot_id);
        identity.pid_namespace.clone_from(&raw.pid_namespace);
        identity.cgroup_namespace.clone_from(&raw.cgroup_namespace);
        identity.mount_namespace.clone_from(&raw.mount_namespace);
        fs::write(&identity_path, serde_json::to_vec(&identity).unwrap()).unwrap();

        assert!(read_slot_observation(&slot.path).is_err(), "unknown pending exit cannot cross namespaces");
        let archived = read_slot_observation_for_scope(&slot.path, false).unwrap();
        archived.validate_receipt(&receipt).unwrap();
        let mut changed_receipt = receipt;
        changed_receipt.exit_code = Some(0);
        assert!(archived.validate_receipt(&changed_receipt).is_err());
        fs::hard_link(&cleanup_path, slot.path.join("cleanup-extra-link")).unwrap();
        assert!(read_slot_observation_for_scope(&slot.path, false).is_err());
        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }


    #[test]
    fn raw_wait_rejects_symlink_oversize_changed_claim_and_replaced_slot_inode() {
        use std::os::unix::fs::symlink;
        let (root, _store, slot, raw) = actual_wait_fixture();
        let path = slot.path.join(OBSERVATION_FILE);
        let bytes = fs::read(&path).unwrap();
        let backup = root.join("raw-backup.json");
        fs::write(&backup, &bytes).unwrap();
        fs::remove_file(&path).unwrap();
        symlink(&backup, &path).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(&path, vec![b'x'; MAX_BYTES + 1]).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        let mut changed = raw;
        changed.claim.task_id = TaskId::parse("task-another").unwrap();
        fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert!(read_slot_observation(&slot.path).is_err());
        fs::write(&path, &bytes).unwrap();
        let original = root.join("original-slot");
        fs::rename(&slot.path, &original).unwrap();
        fs::create_dir(&slot.path).unwrap();
        for name in [SLOT_OWNER_FILE, OBSERVATION_FILE, CLEANUP_FILE] {
            fs::copy(original.join(name), slot.path.join(name)).unwrap();
        }
        assert!(read_slot_observation(&slot.path).is_err(), "copied evidence cannot authorize a replaced slot inode");
        drop(slot);
        fs::remove_dir_all(root).unwrap();
    }

}
