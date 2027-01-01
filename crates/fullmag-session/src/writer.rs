//! A native single-writer lease shared by document and CAS transactions.
//!
//! The lock inode is never renamed or unlinked. Kernel ownership, not PID or
//! an expired timestamp, authorizes writes. Nested operations on the owning
//! thread reuse the handle; another thread or store handle fails explicitly.
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::ThreadId;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::repository_path::{checked_path, reject_link};

const LOCK_DESCRIPTOR: &[u8] = b"fullmag.writer.lock.v1\n";
const LOCK_DESCRIPTOR_PATH: &str = "WRITER.lock";
const OWNER_RECORD_PATH: &str = "WRITER.owner.json";

/// A transient conflict with an active native writer, safe to retry later.
#[derive(Debug)]
pub struct StoreWriterBusy;

#[derive(Debug, Clone, Copy)]
enum WriterBusyConflict {
    NativeDescriptor,
    InProcessOtherThread,
    DepthZero,
}

impl std::fmt::Display for WriterBusyConflict {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::NativeDescriptor => "native descriptor",
            Self::InProcessOtherThread => "inprocess otherthread",
            Self::DepthZero => "depthzero",
        })
    }
}

fn writer_busy_error(root: &Path, conflict: WriterBusyConflict) -> anyhow::Error {
    // Advisory diagnostics only: native locking remains the authority. The
    // record can lag an acquisition/release, so never use it to steal a lease.
    let owner_observation = match read_owner_record(root) {
        Ok(Some(owner)) => format!(
            ", observed_owner_pid={}, observed_owner_acquired_at={}, observed_owner_released={}",
            owner.pid, owner.acquired_at, owner.released,
        ),
        _ => String::new(),
    };
    anyhow::Error::new(StoreWriterBusy).context(format!(
        "session store writer is busy: root=`{}`, conflict={conflict}{owner_observation}",
        root.display(),
    ))
}

impl std::fmt::Display for StoreWriterBusy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("session store writer is busy")
    }
}

impl std::error::Error for StoreWriterBusy {}

#[derive(Clone, Serialize, Deserialize)]
struct OwnerRecord {
    schema: String,
    token: String,
    process_start_token: String,
    host: String,
    pid: u32,
    acquired_at: chrono::DateTime<chrono::Utc>,
    heartbeat_at: chrono::DateTime<chrono::Utc>,
    released: bool,
}

// Owns only a successfully acquired native lock, including admission failures.
struct NativeLock {
    file: File,
    locked: bool,
}

impl NativeLock {
    fn unlock(&mut self) -> std::io::Result<()> {
        if self.locked {
            self.file.unlock()?;
            self.locked = false;
        }
        Ok(())
    }
}

impl Drop for NativeLock {
    fn drop(&mut self) {
        // dup/fork may keep the open file description alive after our close.
        if let Err(error) = self.unlock() {
            tracing::error!(%error, "could not release native writer lock");
        }
    }
}

struct Held {
    lock: NativeLock,
    thread: ThreadId,
    depth: usize,
    record: OwnerRecord,
}

pub(crate) struct Writer {
    root: PathBuf,
    held: Mutex<Option<Held>>,
}

/// Keeps the native writer lease alive across a complete publication.
pub struct WriteTransaction {
    writer: Arc<Writer>,
    token: Option<String>,
}

/// Holds an existing store's native shared fence without writing owner metadata.
pub struct ReadTransaction {
    root: PathBuf,
    _lock: NativeLock,
}

impl ReadTransaction {
    pub(crate) fn acquire(root: &Path) -> Result<Self> {
        require_local_filesystem(root)?;
        let path = checked_path(root, LOCK_DESCRIPTOR_PATH)?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() {
            bail!("session read lock descriptor must be a regular file");
        }
        let mut options = OpenOptions::new();
        options.read(true);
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
        let file = options.open(&path)?;
        let opened = file.metadata()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if opened.file_attributes() & 0x400 != 0 {
                bail!("session read lock descriptor must not be a reparse point");
            }
        }
        if !opened.is_file() {
            bail!("session read lock descriptor must be a regular file");
        }
        file.try_lock_shared()
            .context("session read transaction requires no active store writer")?;
        let lock = NativeLock { file, locked: true };
        let mut descriptor = Vec::new();
        lock.file
            .try_clone()?
            .take(LOCK_DESCRIPTOR.len() as u64 + 1)
            .read_to_end(&mut descriptor)?;
        if descriptor != LOCK_DESCRIPTOR {
            bail!("legacy or corrupt session read lock descriptor");
        }
        Ok(Self {
            root: root.to_path_buf(),
            _lock: lock,
        })
    }

    /// Observe an initialized store under the same admission checks as a writer.
    /// Only contention on the native descriptor is safe for the observer to retry.
    pub(crate) fn acquire_validated(root: &Path) -> Result<Self> {
        let guard = Self::acquire(root).map_err(|error| {
            if matches!(error.downcast_ref::<TryLockError>(), Some(TryLockError::WouldBlock)) {
                writer_busy_error(root, WriterBusyConflict::NativeDescriptor)
            } else {
                error
            }
        })?;
        guard.validate_writer_admission()?;
        Ok(guard)
    }

    /// Pin the final service snapshot without scheduling a writer release on Drop.
    /// A shared lock excludes mutations through terminal publication and reply.
    /// Even a same-host abandoned writer is insufficient proof of a clean drain.
    pub fn acquire_for_drain(root: &Path) -> Result<Self> {
        let guard = Self::acquire_validated(root)?;
        let owner = read_owner_record(root)?.context("missing session writer at terminal drain")?;
        if !owner.released {
            bail!("session writer release is unconfirmed at terminal drain");
        }
        Ok(guard)
    }

    /// Check the writer admission record without acquiring EX or publishing an owner.
    pub fn validate_writer_admission(&self) -> Result<()> {
        validate_existing_writer_admission(&self.root)
    }

    pub(crate) fn require_root(&self, root: &Path) -> Result<()> {
        if self.root != root {
            bail!("session read transaction belongs to another store");
        }
        Ok(())
    }
}

/// Read-only mirror of writer admission metadata checks. Caller holds a
/// read transaction so a concurrent writer cannot change the record.
pub(crate) fn validate_existing_writer_admission(root: &Path) -> Result<()> {
    if checked_path(root, "LOCK")?.exists() { bail!("legacy session LOCK requires controlled owner recovery before writing"); }
    if let Some(previous) = read_owner_record(root)? {
        if previous.schema != "fullmag.writer.v1" { bail!("unsupported writer owner schema; controlled recovery required"); }
        if !previous.released && previous.host != hostname()? {
            bail!("foreign-host writer record requires controlled recovery; refusing PID/age based takeover");
        }
    }
    Ok(())
}

impl Writer {
    pub(crate) fn new(root: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            root,
            held: Mutex::new(None),
        })
    }

    /// Observe an initialized store without publishing a writer heartbeat.
    /// A caller already inside its own write transaction must not open another
    /// descriptor against its exclusive lock. Pin that exact lease instead.
    pub(crate) fn with_read_fence<T>(
        self: &Arc<Self>,
        observe: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        self.with_read_transaction(|_| observe())
    }

    pub(crate) fn with_read_transaction<T>(
        self: &Arc<Self>,
        observe: impl FnOnce(Option<&ReadTransaction>) -> Result<T>,
    ) -> Result<T> {
        let parent = {
            let mut held = self.held.lock().map_err(|_| anyhow::anyhow!("writer mutex poisoned"))?;
            if let Some(active) = held.as_mut() {
                if active.depth == 0 {
                    return Err(writer_busy_error(&self.root, WriterBusyConflict::DepthZero));
                }
                if active.thread != std::thread::current().id() {
                    return Err(writer_busy_error(&self.root, WriterBusyConflict::InProcessOtherThread));
                }
                active.depth += 1;
                Some(WriteTransaction {
                    writer: self.clone(),
                    token: Some(active.record.token.clone()),
                })
            } else {
                None
            }
        };
        // Release the process mutex before any observation or guard drop.
        if let Some(_parent) = parent {
            return observe(None);
        }
        let read = ReadTransaction::acquire_validated(&self.root)?;
        observe(Some(&read))
    }

    pub(crate) fn acquire(self: &Arc<Self>) -> Result<WriteTransaction> {
        let mut held = self
            .held
            .lock()
            .map_err(|_| anyhow::anyhow!("writer mutex poisoned"))?;
        if let Some(active) = held.as_mut() {
            if active.depth == 0 {
                // A failed explicit unlock leaves a depth-zero sentinel and
                // keeps the native descriptor open until this Writer drops.
                return Err(writer_busy_error(&self.root, WriterBusyConflict::DepthZero));
            }
            if active.thread != std::thread::current().id() {
                return Err(writer_busy_error(
                    &self.root,
                    WriterBusyConflict::InProcessOtherThread,
                ));
            }
            // The same thread is pinning the already published owner and native
            // lock. Only the first acquire and final release change ownership.
            // Data publications and resource lease heartbeats keep their own barriers.
            active.depth += 1;
            return Ok(WriteTransaction {
                writer: self.clone(),
                token: Some(active.record.token.clone()),
            });
        }
        require_local_filesystem(&self.root)?;
        if checked_path(&self.root, "LOCK")?.exists() {
            bail!("legacy session LOCK requires controlled owner recovery before writing");
        }
        let lock = open_lock_descriptor(&self.root)?;
        let host = hostname()?;
        if let Some(previous) = read_owner_record(&self.root)? {
            if previous.schema != "fullmag.writer.v1" {
                bail!("unsupported writer owner schema; controlled recovery required");
            }
            if !previous.released && previous.host != host {
                bail!(
                    "foreign-host writer record requires controlled recovery; refusing PID/age based takeover"
                );
            }
        }
        static PROCESS_TOKEN: OnceLock<String> = OnceLock::new();
        let now = chrono::Utc::now();
        let record = OwnerRecord {
            schema: "fullmag.writer.v1".into(),
            token: uuid::Uuid::new_v4().to_string(),
            process_start_token: PROCESS_TOKEN
                .get_or_init(|| uuid::Uuid::new_v4().to_string())
                .clone(),
            host,
            pid: std::process::id(),
            acquired_at: now,
            heartbeat_at: now,
            released: false,
        };
        // The atomic owner publication already fences its parent directory.
        write_owner_record(&self.root, &record)?;
        let token = record.token.clone();
        *held = Some(Held {
            lock,
            thread: std::thread::current().id(),
            depth: 1,
            record,
        });
        Ok(WriteTransaction {
            writer: self.clone(),
            token: Some(token),
        })
    }
}

impl WriteTransaction {
    /// Release this guard once. True confirms final durable publication and native unlock.
    pub(crate) fn finish(&mut self) -> Result<bool> {
        let Some(token) = self.token.take() else {
            return Ok(false);
        };
        let mut held = self.writer.held.lock()
            .map_err(|_| anyhow::anyhow!("writer mutex poisoned"))?;
        let active = held.as_mut().context("writer lease disappeared before release")?;
        if active.record.token != token {
            bail!("refusing release of a different writer owner token");
        }
        if active.depth == 0 {
            bail!("refusing release after writer lease depth already reached zero");
        }
        active.depth -= 1;
        if active.depth != 0 {
            return Ok(false);
        }
        active.record.released = true;
        active.record.heartbeat_at = chrono::Utc::now();
        let publication = write_owner_record(&self.writer.root, &active.record);
        // Unlock the open file description even if publication failed. Retain the
        // depth-zero sentinel if the kernel did not confirm the unlock.
        active.lock.unlock().context("could not unlock native writer descriptor")?;
        *held = None;
        publication.context("could not persist writer release before native unlock")?;
        Ok(true)
    }
}

impl Drop for WriteTransaction {
    fn drop(&mut self) {
        if let Err(error) = self.finish() {
            tracing::error!(%error, "could not finish native writer transaction");
        }
    }
}

fn open_lock_descriptor(root: &Path) -> Result<NativeLock> {
    let path = checked_path(root, LOCK_DESCRIPTOR_PATH)?;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            OpenOptions::new().read(true).write(true).open(&path)?
        }
        Err(error) => return Err(error).with_context(|| format!("opening {}", path.display())),
    };

    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(writer_busy_error(
                root,
                WriterBusyConflict::NativeDescriptor,
            ))
        }
        Err(TryLockError::Error(error)) => {
            return Err(error).context("acquiring native session writer lock");
        }
    }

    let mut lock = NativeLock { file, locked: true };
    let mut descriptor = Vec::new();
    lock.file.read_to_end(&mut descriptor)?;
    if descriptor.is_empty() {
        lock.file.write_all(LOCK_DESCRIPTOR)?;
        lock.file.sync_all()?;
        crate::durability::sync_directory(root)?;
    } else if descriptor != LOCK_DESCRIPTOR {
        bail!(
            "legacy or corrupt {} descriptor requires controlled recovery",
            LOCK_DESCRIPTOR_PATH
        );
    }

    Ok(lock)
}

fn read_owner_record(root: &Path) -> Result<Option<OwnerRecord>> {
    let path = checked_path(root, OWNER_RECORD_PATH)?;
    if !path.exists() {
        return Ok(None);
    }
    let bytes = fs::read(&path)
        .with_context(|| format!("reading writer owner record {}", path.display()))?;
    if bytes.is_empty() {
        bail!("empty writer owner record requires controlled recovery");
    }
    let record: OwnerRecord = serde_json::from_slice(&bytes)
        .context("corrupt writer owner record; controlled recovery required")?;
    Ok(Some(record))
}

fn write_owner_record(root: &Path, record: &OwnerRecord) -> Result<()> {
    let data = serde_json::to_vec(record)?;
    let path = checked_path(root, OWNER_RECORD_PATH)?;
    crate::durability::atomic_write_owner(&path, &data)
}

fn hostname() -> Result<String> {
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
            let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
            return Ok(String::from_utf8(buffer[..end].to_vec())?);
        }
    }
    bail!("cannot establish writer host identity")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalFilesystemKind {
    LinuxExtFamily,
    LinuxXfs,
    LinuxBtrfs,
    LinuxTmpfs,
    LinuxOverlay,
    DockerDesktopWindowsFolder,
    #[cfg(windows)]
    WindowsLocal,
}

fn nearest_existing_ancestor(root: &Path) -> Result<PathBuf> {
    let mut candidate = if root.is_absolute() {
        root.to_path_buf()
    } else {
        std::env::current_dir()?.join(root)
    };
    loop {
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {
                reject_link(&candidate)?;
                return fs::canonicalize(&candidate)
                    .with_context(|| format!("canonicalizing {}", candidate.display()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if !candidate.pop() {
                    bail!(
                        "filesystem preflight cannot find an existing ancestor of {}",
                        root.display()
                    );
                }
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("checking filesystem ancestor {}", candidate.display())
                });
            }
        }
    }
}

pub fn classify_local_filesystem(root: &Path) -> Result<LocalFilesystemKind> {
    let existing = nearest_existing_ancestor(root)?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(existing.as_os_str().as_bytes())?;
        let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
        if unsafe { libc::statfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error()).context("checking repository filesystem");
        }
        let kind = unsafe { stat.assume_init() }.f_type as u64;
        return match kind {
            // ext2/ext3/ext4 share the Linux superblock magic.
            0xef53 => Ok(LocalFilesystemKind::LinuxExtFamily),
            0x5846_5342 => Ok(LocalFilesystemKind::LinuxXfs),
            0x9123_683e => Ok(LocalFilesystemKind::LinuxBtrfs),
            0x0102_1994 => Ok(LocalFilesystemKind::LinuxTmpfs),
            0x794c_7630 => Ok(LocalFilesystemKind::LinuxOverlay),
            // Docker Desktop exposes an explicitly attested Windows folder as
            // 9p.  Never admit 9p by filesystem name; the scoped adapter
            // requires the profile, host evidence, and current mount grant.
            0x0102_1997 => {
                crate::docker_desktop_storage::admit(root)?;
                Ok(LocalFilesystemKind::DockerDesktopWindowsFolder)
            }
            _ => bail!(
                "filesystem type 0x{kind:x} is not in the supported local filesystem set; power-loss durability is unverified"
            ),
        };
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetVolumePathNameW(path: *const u16, volume: *mut u16, size: u32) -> i32;
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        let path: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut volume = vec![0u16; 32768];
        if unsafe { GetVolumePathNameW(path.as_ptr(), volume.as_mut_ptr(), volume.len() as u32) }
            == 0
        {
            return Err(std::io::Error::last_os_error()).context("checking repository volume");
        }
        if !matches!(unsafe { GetDriveTypeW(volume.as_ptr()) }, 2 | 3 | 6) {
            bail!("non-local or unknown volume is not qualified for session writes");
        }
        crate::docker_desktop_storage::reject_docker_owned_windows_root(&existing)?;
        return Ok(LocalFilesystemKind::WindowsLocal);
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = existing;
        bail!("session writer filesystem capability is not established on this platform");
    }
}

/// Network filesystems and unknown Linux filesystems need their own qualified
/// lock/durability route. The check is safe before the target root exists: it
/// probes the nearest existing ancestor instead of creating the target first.
pub(crate) fn require_local_filesystem(root: &Path) -> Result<()> {
    let _ = classify_local_filesystem(root)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_observation_requires_released_writer_without_rewriting_owner() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let writer = Writer::new(root.to_owned());
        let mut active = writer.acquire().unwrap();
        let blocked = ReadTransaction::acquire_for_drain(root).err().unwrap();
        assert!(blocked.is::<StoreWriterBusy>());
        let mut previous = read_owner_record(root).unwrap().unwrap();
        assert!(active.finish().unwrap());
        let path = root.join(OWNER_RECORD_PATH);
        let before = fs::read(&path).unwrap();
        let fence = ReadTransaction::acquire_for_drain(root).unwrap();
        let observer = ReadTransaction::acquire(root).unwrap();
        assert!(writer.acquire().err().unwrap().is::<StoreWriterBusy>());
        assert_eq!(fs::read(&path).unwrap(), before);
        drop(observer);
        drop(fence);
        assert_eq!(fs::read(&path).unwrap(), before);
        for host in [previous.host.clone(), "foreign-drain-host".to_string()] {
            previous.host = host;
            write_owner_record(root, &previous).unwrap();
            let raw = fs::read(&path).unwrap();
            let error = ReadTransaction::acquire_for_drain(root).err().unwrap();
            assert!(!error.is::<StoreWriterBusy>());
            assert_eq!(fs::read(&path).unwrap(), raw);
        }
        fs::remove_file(&path).unwrap();
        assert!(ReadTransaction::acquire_for_drain(root).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn publication_barriers_for_writer_acquisition_and_release() {
        use crate::durability::{fail_directory_barrier_for, DIRECTORY_BARRIER_CALLS};

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let writer = Writer::new(root.to_owned());
        let before = DIRECTORY_BARRIER_CALLS.get();
        let mut first = writer.acquire().unwrap();
        // The new descriptor and its separate owner each need a barrier.
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 2);
        assert!(!read_owner_record(root).unwrap().unwrap().released);
        assert!(first.finish().unwrap());
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 3);
        assert!(read_owner_record(root).unwrap().unwrap().released);

        let mut second = writer.acquire().unwrap();
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 4);
        assert!(second.finish().unwrap());
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 5);

        let owner = root.join(OWNER_RECORD_PATH);
        fail_directory_barrier_for(&owner);
        let error = writer.acquire().err().expect("unconfirmed owner was admitted");
        let uncertain = error.downcast_ref::<crate::PublicationUncertain>().unwrap();
        assert_eq!(uncertain.destination(), owner.as_path());
        let lock = File::open(root.join(LOCK_DESCRIPTOR_PATH)).unwrap();
        lock.try_lock_shared().expect("owner failure leaked the writer lock");
    }

    #[test]
    fn nested_writers_pin_one_owner_and_preserve_data_and_release_barriers() {
        use crate::durability::{atomic_write, DIRECTORY_BARRIER_CALLS};

        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let writer = Writer::new(root.to_owned());
        let peer = Writer::new(root.to_owned());
        let mut outer = writer.acquire().unwrap();
        let owner = fs::read(root.join(OWNER_RECORD_PATH)).unwrap();
        let before = DIRECTORY_BARRIER_CALLS.get();

        let mut inner = writer.acquire().unwrap();
        let leaf = writer.acquire().unwrap();
        assert_eq!(DIRECTORY_BARRIER_CALLS.get(), before);
        assert_eq!(fs::read(root.join(OWNER_RECORD_PATH)).unwrap(), owner);
        atomic_write(&root.join("payload"), b"durable").unwrap();
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 1);

        drop(leaf);
        assert!(!outer.finish().unwrap());
        assert_eq!(fs::read(root.join(OWNER_RECORD_PATH)).unwrap(), owner);
        assert!(peer.acquire().err().unwrap().is::<StoreWriterBusy>());
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 1);
        assert!(inner.finish().unwrap());
        assert_eq!(DIRECTORY_BARRIER_CALLS.get() - before, 2);
        assert!(read_owner_record(root).unwrap().unwrap().released);
        drop(peer.acquire().unwrap());
    }

    #[test]
    fn explicit_writer_finish_reports_failed_durable_publication() {
        let directory = tempfile::tempdir().unwrap();
        let writer = Writer::new(directory.path().to_owned());
        let mut transaction = writer.acquire().unwrap();
        let owner = directory.path().join(OWNER_RECORD_PATH);
        let original = directory.path().join("before-release.json");
        // Refuse the atomic replacement of this test store's owner record.
        std::fs::rename(&owner, &original).unwrap();
        std::fs::create_dir(&owner).unwrap();
        let error = transaction.finish().unwrap_err();
        assert!(format!("{error:#}").contains("persist writer release"));
        let previous: OwnerRecord = serde_json::from_slice(&std::fs::read(original).unwrap()).unwrap();
        assert!(!previous.released);
        let lock = File::open(directory.path().join(LOCK_DESCRIPTOR_PATH)).unwrap();
        lock.try_lock_shared().expect("publication failure leaked a native writer lock");
    }

    #[test]
    fn lock_descriptor_is_stable_and_owner_is_separate() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("store");
        std::fs::create_dir_all(&root).unwrap();
        let writer = Writer::new(root.clone());

        let lease = writer.acquire().unwrap();
        drop(lease);
        assert_eq!(
            std::fs::read(root.join(LOCK_DESCRIPTOR_PATH)).unwrap(),
            LOCK_DESCRIPTOR
        );
        let owner: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join(OWNER_RECORD_PATH)).unwrap()).unwrap();
        assert_eq!(owner["schema"], "fullmag.writer.v1");

        let lease = writer.acquire().unwrap();
        drop(lease);
        assert_eq!(
            std::fs::read(root.join(LOCK_DESCRIPTOR_PATH)).unwrap(),
            LOCK_DESCRIPTOR
        );
    }

    #[test]
    fn nested_leases_publish_the_owner_only_at_the_outer_boundary() {
        let directory = tempfile::tempdir().unwrap();
        let writer = Writer::new(directory.path().to_owned());
        let owner_path = directory.path().join(OWNER_RECORD_PATH);
        let outer = writer.acquire().unwrap();
        let published = std::fs::read(&owner_path).unwrap();
        let record: OwnerRecord = serde_json::from_slice(&published).unwrap();
        assert!(!record.released);
        let mut inner = writer.acquire().unwrap();
        assert_eq!(std::fs::read(&owner_path).unwrap(), published);
        assert!(!inner.finish().unwrap(), "a nested release must not end the lease");
        assert_eq!(std::fs::read(&owner_path).unwrap(), published);
        drop(outer);
        let released: OwnerRecord =
            serde_json::from_slice(&std::fs::read(&owner_path).unwrap()).unwrap();
        assert!(released.released);
        assert_eq!(released.token, record.token);
        assert!(released.heartbeat_at >= record.heartbeat_at);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn final_lease_unlocks_while_a_duplicated_descriptor_stays_open() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("store");
        std::fs::create_dir_all(&root).unwrap();
        let writer = Writer::new(root.clone());
        let outer = writer.acquire().unwrap();
        let inner = writer.acquire().unwrap();
        // dup and fork share the same Linux flock open file description.
        let duplicate = writer
            .held
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .lock
            .file
            .try_clone()
            .unwrap();
        let competitor = Writer::new(root.clone());
        assert!(competitor
            .acquire()
            .err()
            .expect("active owner must exclude another handle")
            .is::<StoreWriterBusy>());
        drop(outer);
        assert!(competitor
            .acquire()
            .err()
            .expect("nested owner must keep the native lock")
            .is::<StoreWriterBusy>());
        drop(inner);
        // Old close-only release fails here until duplicate is also closed.
        let successor = competitor.acquire().unwrap();
        drop(duplicate);
        let third_writer = Writer::new(root);
        assert!(third_writer
            .acquire()
            .err()
            .expect("dropping the old duplicate must not unlock the successor")
            .is::<StoreWriterBusy>());
        drop(successor);
        let third = third_writer.acquire().unwrap();
        drop(third);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn admission_error_unlocks_while_a_duplicated_descriptor_stays_open() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let mut duplicate = None;
        let refused: Result<()> = (|| {
            let lock = open_lock_descriptor(root)?;
            duplicate = Some(lock.file.try_clone()?);
            // Admission errors must drop the local guard before publishing Held.
            bail!("simulated admission refusal");
        })();
        assert!(refused.is_err());
        let duplicate = duplicate.unwrap();
        let next = open_lock_descriptor(root).unwrap();
        drop(duplicate);
        assert!(open_lock_descriptor(root)
            .err()
            .expect("old duplicate must not release the new owner's lock")
            .is::<StoreWriterBusy>());
        drop(next);
        drop(open_lock_descriptor(root).unwrap());
    }

    #[test]
    fn read_transaction_rejects_missing_and_invalid_descriptors_without_writes() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        assert!(ReadTransaction::acquire(root).is_err());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
        let path = root.join(LOCK_DESCRIPTOR_PATH);
        for bytes in [b"".as_slice(), b"invalid", b"fullmag.writer.lock.v1\nextra"] {
            std::fs::write(&path, bytes).unwrap();
            assert!(ReadTransaction::acquire(root).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
            assert!(!root.join(OWNER_RECORD_PATH).exists());
            let file = OpenOptions::new().read(true).write(true).open(&path).unwrap();
            file.try_lock().unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_transaction_rejects_linked_descriptor_without_touching_target() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("store");
        std::fs::create_dir(&root).unwrap();
        let target = directory.path().join("descriptor");
        std::fs::write(&target, LOCK_DESCRIPTOR).unwrap();
        std::os::unix::fs::symlink(&target, root.join(LOCK_DESCRIPTOR_PATH)).unwrap();
        assert!(ReadTransaction::acquire(&root).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), LOCK_DESCRIPTOR);
        assert!(!root.join(OWNER_RECORD_PATH).exists());
    }

    #[test]
    fn nonexistent_root_uses_existing_ancestor_for_preflight() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("missing").join("store");
        require_local_filesystem(&root).unwrap();
    }
}
