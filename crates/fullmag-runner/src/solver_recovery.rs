//! Crash-consistent accepted-step checkpoints. Only an admitted worker can
//! write its private attempt. An operator decision pins the digest in that
//! exact predecessor, never a mutable "latest" pointer.
use crate::types::RunError;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const SLOTS: [&str; 2] = ["solver-step-a.v1.bin", "solver-step-b.v1.bin"];
const DOMAIN: &[u8] = b"fullmag.solver-step.v1\0";
const HEADER_LIMIT: usize = 4096;
const DIGEST_SIZE: u64 = 32;
/// Shortest wall-clock distance between two crash-recovery generations. A
/// checkpoint holds the whole solver state and is fsynced, so writing one per
/// accepted step made the disk the busiest part of a run that saves nothing.
/// A crash repeats at most this much computation.
const MIN_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(60);

fn error(reason: impl std::fmt::Display) -> RunError {
    RunError {
        message: format!("solver step checkpoint: {reason}"),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CheckpointOwner {
    pub run_id: String,
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub plan_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    owner: CheckpointOwner,
    execution_sha256: String,
    build_sha256: String,
    step: u64,
    time_s: f64,
    binary_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    script_slot: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_restart_steps: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct SavedStep {
    pub step: u64,
    pub time_s: f64,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct CheckpointSource {
    pub directory: PathBuf,
    pub owner: CheckpointOwner,
    pub sha256: String,
}

/// Workers publish one attempt. A script includes earlier samples, with
/// native transfer counters that restart after each saved boundary.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ResumeProvenance {
    previous_attempt_id: String,
    previous_ownership_epoch: u64,
    checkpoint_sha256: String,
    pub(crate) step: u64,
    time_s: f64,
    earlier_samples_included: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    earlier_restart_steps: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct StepRecovery {
    directory: PathBuf,
    owner: CheckpointOwner,
    execution_sha256: String,
    max_bytes: u64,
    source: Option<CheckpointSource>,
    restored: Arc<OnceLock<ResumeProvenance>>,
    cadence: Arc<CheckpointCadence>,
    next_script_slot: Option<Arc<Mutex<usize>>>,
}

#[derive(Debug)]
struct CheckpointCadence {
    interval: Duration,
    last: Mutex<Instant>,
}

impl CheckpointCadence {
    fn new(interval: Duration) -> Arc<Self> {
        Arc::new(Self { interval, last: Mutex::new(Instant::now()) })
    }

    fn due(&self) -> bool {
        self.last.lock().unwrap_or_else(PoisonError::into_inner).elapsed() >= self.interval
    }

    fn restart(&self) {
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }
}

fn build_hash() -> String {
    fullmag_session::hex_sha256(fullmag_build_info::stamp().as_bytes())
}

fn validate_clock(step: u64, time_s: f64) -> Result<(), RunError> {
    if step == 0 || !time_s.is_finite() || time_s < 0.0 {
        return Err(error("invalid accepted step or time"));
    }
    Ok(())
}

// A single file contains its bounded header, typed solver metadata, optional
// native bytes and a SHA-256 trailer covering everything before the trailer.
// Only fully synced temporary files are renamed into a slot.
struct Sink<'a> {
    file: &'a mut File,
    remaining: u64,
    hash: Sha256,
}

impl Write for Sink<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::other(
                "checkpoint exceeds the attempt storage budget",
            ));
        }
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        self.remaining -= bytes.len() as u64;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn checked_slot(dir: &Path, name: &str) -> Result<PathBuf, RunError> {
    let path = fullmag_session::repository_path::checked_path(dir, name).map_err(error)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => check_regular(&meta)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(error(e)),
    }
    Ok(path)
}

fn check_regular(meta: &fs::Metadata) -> Result<(), RunError> {
    if !meta.is_file() {
        return Err(error("expected a regular checkpoint file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(error("checkpoint has a hard link"));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(error("checkpoint is a reparse point"));
        }
    }
    Ok(())
}

// Verify the bytes actually consumed by the decoder too. An open file
// descriptor protects against replacement but not concurrent in-place edits.
struct HashedReader<'a> {
    file: &'a mut File,
    hash: Sha256,
}

impl Read for HashedReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(bytes)?;
        self.hash.update(&bytes[..count]);
        Ok(count)
    }
}

struct Verified {
    header: Header,
    header_hash: Sha256,
    sha256: String,
    file: File,
    payload_offset: u64,
    json_bytes: u64,
}

fn verified_slot(
    dir: &Path,
    owner: &CheckpointOwner,
    slot: usize,
    maximum: u64,
) -> Result<Verified, RunError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let mut file = options
        .open(checked_slot(dir, SLOTS[slot])?)
        .map_err(error)?;
    let stat = file.metadata().map_err(error)?;
    check_regular(&stat)?;
    let len = stat.len();
    if len > maximum || len < DIGEST_SIZE + 4 {
        return Err(error("checkpoint length outside the admitted budget"));
    }
    let mut size = [0; 4];
    file.read_exact(&mut size).map_err(error)?;
    let count = u32::from_le_bytes(size) as usize;
    if count > HEADER_LIMIT {
        return Err(error("invalid checkpoint header size"));
    }
    let mut bytes = vec![0; count];
    file.read_exact(&mut bytes).map_err(error)?;
    let header: Header = serde_json::from_slice(&bytes).map_err(error)?;
    validate_clock(header.step, header.time_s)?;
    if header.owner != *owner
        || header.script_slot.unwrap_or((header.step % 2) as usize) != slot
        || header.build_sha256 != build_hash()
        || header
            .earlier_restart_steps
            .iter()
            .any(|&s| s == 0 || s >= header.step)
        || header
            .earlier_restart_steps
            .windows(2)
            .any(|w| w[0] >= w[1])
    {
        return Err(error("checkpoint identity, generation or build changed"));
    }
    let payload_offset = 4 + count as u64;
    let unsigned = len - DIGEST_SIZE;
    let json_bytes = unsigned
        .checked_sub(payload_offset)
        .and_then(|n| n.checked_sub(header.binary_bytes))
        .filter(|n| *n > 0)
        .ok_or_else(|| error("invalid checkpoint boundaries"))?;
    let mut hash = Sha256::new();
    hash.update(DOMAIN);
    hash.update(size);
    hash.update(&bytes);
    let header_hash = hash.clone();
    let mut left = unsigned - payload_offset;
    let mut chunk = [0_u8; 65536];
    while left > 0 {
        let n = left.min(chunk.len() as u64) as usize;
        file.read_exact(&mut chunk[..n]).map_err(error)?;
        hash.update(&chunk[..n]);
        left -= n as u64;
    }
    let mut digest = [0_u8; 32];
    file.read_exact(&mut digest).map_err(error)?;
    let computed = hash.finalize();
    if computed[..] != digest || file.metadata().map_err(error)?.len() != len {
        return Err(error("checkpoint digest or length mismatch"));
    }
    Ok(Verified {
        header,
        header_hash,
        sha256: format!("{computed:x}"),
        file,
        payload_offset,
        json_bytes,
    })
}

fn latest_verified(dir: &Path, owner: &CheckpointOwner, storage_bytes: u64) -> Option<Verified> {
    (0..SLOTS.len())
        .filter_map(|slot| verified_slot(dir, owner, slot, storage_bytes / 3).ok())
        .max_by_key(|record| record.header.step)
}

impl Verified {
    fn saved_step(self) -> SavedStep {
        SavedStep {
            step: self.header.step,
            time_s: self.header.time_s,
            sha256: self.sha256,
        }
    }

    #[cfg(feature = "fem-native")]
    fn verify_script_outputs(&mut self, dir: &Path) -> Result<(), RunError> {
        self.file
            .seek(SeekFrom::Start(self.payload_offset))
            .map_err(error)?;
        let json = BufReader::new((&mut self.file).take(self.json_bytes));
        crate::fem::relax::llg_overdamped::verify_script_outputs(
            dir,
            json,
            self.header.binary_bytes,
        )
    }
}

/// Verify both generations independently. A torn newer write cannot hide
/// the last complete, correctly scoped generation.
pub fn latest_with_budget(
    dir: &Path,
    owner: &CheckpointOwner,
    storage_bytes: u64,
) -> Result<Option<SavedStep>, RunError> {
    Ok(latest_verified(dir, owner, storage_bytes).map(Verified::saved_step))
}

/// Only a script stopped before its first published checkpoint may start over.
pub fn latest_script_step(
    dir: &Path,
    owner: &CheckpointOwner,
) -> Result<Option<SavedStep>, RunError> {
    if let Some(record) = latest_verified(dir, owner, u64::MAX) {
        #[cfg(feature = "fem-native")]
        let record = {
            let mut record = record;
            record.verify_script_outputs(dir)?;
            record
        };
        return Ok(Some(record.saved_step()));
    }
    if !dir.is_dir() {
        return Err(error(format!(
            "missing checkpoint directory {}",
            dir.display()
        )));
    }
    for name in SLOTS {
        match fs::symlink_metadata(dir.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(error(e)),
            Ok(_) => return Err(error(format!(
                "damaged checkpoint in {}. Keep the prior result and select a new output directory.",
                dir.display()
            ))),
        }
    }
    Ok(None)
}

#[cfg(test)]
fn latest(dir: &Path, owner: &CheckpointOwner) -> Result<Option<SavedStep>, RunError> {
    latest_with_budget(dir, owner, u64::MAX)
}

impl StepRecovery {
    pub fn new(
        directory: PathBuf,
        owner: CheckpointOwner,
        execution_sha256: String,
        storage_bytes: u64,
        source: Option<CheckpointSource>,
    ) -> Result<Self, RunError> {
        if let Some(from) = &source {
            if from.owner.run_id != owner.run_id
                || from.owner.task_id != owner.task_id
                || from.owner.plan_sha256 != owner.plan_sha256
                || from.owner.ownership_epoch.checked_add(1) != Some(owner.ownership_epoch)
                || from.owner.attempt_id == owner.attempt_id
                || from.directory == directory
            {
                return Err(error(
                    "resume requires the immediately preceding attempt of this plan",
                ));
            }
        }
        // Two published generations plus the in-flight replacement.
        Ok(Self {
            directory,
            owner,
            execution_sha256,
            max_bytes: storage_bytes / 3,
            source,
            restored: Arc::default(),
            next_script_slot: None,
            cadence: CheckpointCadence::new(MIN_CHECKPOINT_INTERVAL),
        })
    }

    /// Replace the default checkpoint interval; zero saves every accepted step.
    pub fn with_checkpoint_interval(mut self, interval: Duration) -> Self {
        self.cadence = CheckpointCadence::new(interval);
        self
    }

    /// Only a standalone script owns a replayable output prefix. Worker
    /// attempts keep their own output and recovery policies.
    pub fn with_script_outputs(mut self) -> Self {
        self.next_script_slot = Some(Arc::new(Mutex::new(1)));
        self
    }

    pub(crate) fn script_outputs(&self) -> bool {
        self.next_script_slot.is_some()
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn script_directory(&self) -> &Path {
        &self.directory
    }

    #[cfg(feature = "fem-native")]
    pub(crate) fn script_source_directory(&self) -> Result<&Path, RunError> {
        self.source
            .as_ref()
            .map(|source| source.directory.as_path())
            .ok_or_else(|| error("no prior script attempt"))
    }

    pub(crate) fn for_lane(
        &self,
        lane: &str,
        gpu_uuid: Option<&str>,
        mesh: Option<&str>,
    ) -> Result<Self, RunError> {
        let mut bound = self.clone();
        let identity =
            serde_json::to_vec(&(&self.execution_sha256, lane, gpu_uuid, mesh)).map_err(error)?;
        bound.execution_sha256 = fullmag_session::hex_sha256(&identity);
        Ok(bound)
    }

    /// Whether the solver should capture its state after this accepted step.
    /// Ask before reading device state: capturing it costs more than the write.
    pub(crate) fn due(&self) -> bool {
        self.cadence.due()
    }

    pub(crate) fn is_resuming(&self) -> bool {
        self.source.is_some()
    }

    pub(crate) fn resume_provenance(&self) -> Result<Option<ResumeProvenance>, RunError> {
        if self.is_resuming() && self.restored.get().is_none() {
            return Err(error(
                "the selected checkpoint was never restored by the solver",
            ));
        }
        Ok(self.restored.get().cloned())
    }

    pub(crate) fn save<T: Serialize>(
        &self,
        step: u64,
        time_s: f64,
        data: &T,
    ) -> Result<(), RunError> {
        self.save_binary(step, time_s, data, &[])
    }

    pub(crate) fn save_binary<T: Serialize>(
        &self,
        step: u64,
        time_s: f64,
        data: &T,
        binary: &[u8],
    ) -> Result<(), RunError> {
        validate_clock(step, time_s)?;
        // Two minute-spaced saves can have the same step parity. Alternate
        // script generations only after publication. Keep the worker format.
        let next = self
            .next_script_slot
            .as_ref()
            .map(|slot| slot.lock().unwrap_or_else(PoisonError::into_inner));
        let script_slot = next.as_deref().copied();
        let destination = checked_slot(
            &self.directory,
            SLOTS[script_slot.unwrap_or((step % 2) as usize)],
        )?;
        let mut earlier_restart_steps = Vec::new();
        if let Some(origin) = self.restored.get().filter(|r| r.earlier_samples_included) {
            earlier_restart_steps.clone_from(&origin.earlier_restart_steps);
            if origin.step < step {
                earlier_restart_steps.push(origin.step);
            }
        }
        let header = serde_json::to_vec(&Header {
            owner: self.owner.clone(),
            execution_sha256: self.execution_sha256.clone(),
            build_sha256: build_hash(),
            step,
            time_s,
            binary_bytes: binary.len() as u64,
            script_slot,
            earlier_restart_steps,
        })
        .map_err(error)?;
        if header.len() > HEADER_LIMIT {
            return Err(error("checkpoint header too large"));
        }
        let mut tmp = tempfile::NamedTempFile::new_in(&self.directory).map_err(error)?;
        let mut hash = Sha256::new();
        hash.update(DOMAIN);
        let mut sink = Sink {
            file: tmp.as_file_mut(),
            remaining: self.max_bytes.saturating_sub(DIGEST_SIZE),
            hash,
        };
        // Batch small serializer writes before hashing them.
        let mut writer = BufWriter::with_capacity(128 * 1024, &mut sink);
        writer
            .write_all(&(header.len() as u32).to_le_bytes())
            .map_err(error)?;
        writer.write_all(&header).map_err(error)?;
        serde_json::to_writer(&mut writer, data).map_err(error)?;
        writer.write_all(binary).map_err(error)?;
        writer.flush().map_err(error)?;
        drop(writer);
        let digest = sink.hash.finalize();
        tmp.write_all(&digest).map_err(error)?;
        tmp.as_file().sync_all().map_err(error)?;
        tmp.persist(&destination).map_err(error)?;
        #[cfg(unix)]
        File::open(&self.directory)
            .and_then(|f| f.sync_all())
            .map_err(error)?;
        if let Some(mut slot) = next {
            *slot ^= 1;
        }
        self.cadence.restart();
        Ok(())
    }

    fn pinned(&self) -> Result<Option<Verified>, RunError> {
        let Some(from) = &self.source else {
            return Ok(None);
        };
        for slot in 0..SLOTS.len() {
            let Ok(record) = verified_slot(&from.directory, &from.owner, slot, self.max_bytes)
            else {
                continue;
            };
            if record.sha256 == from.sha256 {
                if record.header.execution_sha256 == self.execution_sha256 {
                    return Ok(Some(record));
                }
                if self.script_outputs() {
                    return Err(error("the plan, mesh, solver lane or device changed. Use the same execution settings and GPU UUID."));
                }
            }
        }
        Err(error(
            "selected step is missing, damaged or incompatible with this execution",
        ))
    }

    pub(crate) fn restore<T: DeserializeOwned>(&self) -> Result<Option<(u64, f64, T)>, RunError> {
        let Some((step, time, state, binary)) = self.restore_binary()? else {
            return Ok(None);
        };
        if !binary.is_empty() {
            return Err(error("unexpected binary state"));
        }
        Ok(Some((step, time, state)))
    }

    pub(crate) fn restore_binary<T: DeserializeOwned>(
        &self,
    ) -> Result<Option<(u64, f64, T, Vec<u8>)>, RunError> {
        let Some(mut record) = self.pinned()? else {
            return Ok(None);
        };
        record
            .file
            .seek(SeekFrom::Start(record.payload_offset))
            .map_err(error)?;
        let mut reader = HashedReader {
            file: &mut record.file,
            hash: record.header_hash,
        };
        let json = BufReader::new((&mut reader).take(record.json_bytes));
        let data: T = serde_json::from_reader(json).map_err(error)?;
        let mut bytes = Vec::new();
        let count = usize::try_from(record.header.binary_bytes).map_err(error)?;
        bytes.try_reserve_exact(count).map_err(error)?;
        bytes.resize(count, 0);
        reader.read_exact(&mut bytes).map_err(error)?;
        if format!("{:x}", reader.hash.finalize()) != record.sha256 {
            return Err(error("checkpoint bytes changed while restoring"));
        }
        self.restored.get_or_init(|| ResumeProvenance {
            previous_attempt_id: record.header.owner.attempt_id.clone(),
            previous_ownership_epoch: record.header.owner.ownership_epoch,
            checkpoint_sha256: record.sha256.clone(),
            step: record.header.step,
            time_s: record.header.time_s,
            earlier_samples_included: self.script_outputs(),
            earlier_restart_steps: record.header.earlier_restart_steps.clone(),
        });
        Ok(Some((
            record.header.step,
            record.header.time_s,
            data,
            bytes,
        )))
    }

    #[cfg(test)]
    pub(crate) fn for_test(dir: &Path) -> Self {
        Self {
            directory: dir.to_owned(),
            owner: CheckpointOwner {
                run_id: "run".into(),
                task_id: "task".into(),
                attempt_id: "attempt".into(),
                ownership_epoch: 1,
                plan_sha256: "a".repeat(64),
            },
            execution_sha256: "b".repeat(64),
            max_bytes: 256 * 1024 * 1024,
            source: None,
            restored: Arc::default(),
            next_script_slot: None,
            cadence: CheckpointCadence::new(Duration::ZERO),
        }
    }
    #[cfg(test)]
    pub(crate) fn resume_for_test(&self) -> Self {
        let mut next = self.clone();
        next.restored = Arc::default();
        next.source = Some(CheckpointSource {
            directory: self.directory.clone(),
            owner: self.owner.clone(),
            sha256: latest(&self.directory, &self.owner)
                .unwrap()
                .unwrap()
                .sha256,
        });
        next
    }
}
