//! An explicit session DELETE can commit its scene while another process takes
//! the ledger lock. Carry only the exact pre-commit identities across that gap.
//! The journal never changes ownership: replay uses the ordinary locked ledger.
use super::*;
use crate::autosave_zarr::sync_directory;

fn journal_dir(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".session-releases-v1");
    PathBuf::from(name)
}

fn storage(err: impl std::fmt::Display) -> GpuReservationError {
    GpuReservationError::Storage(format!("session GPU release journal: {err}"))
}

fn check_dir(dir: &Path) -> Result<bool, GpuReservationError> {
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(storage(format!("expected a directory at '{}'", dir.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(storage(e)),
    }
}

fn sync_parent(path: &Path) -> Result<(), GpuReservationError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    sync_directory(parent).map_err(storage)
}

/// Prepared under the registry lock. Dropping this value never releases a GPU.
pub struct SessionReleaseIntent {
    dir: PathBuf,
    records: Vec<GpuReservationRecord>,
}

impl GpuReservationRegistry {
    /// Reuse retirement's locked snapshot, retaining full records to fence
    /// same-ID renewals while a DELETE commits its scene without a ledger lock.
    pub fn capture_session_release(
        &self,
        owner_id: &str,
        scope: OwnerReleaseScope<'_>,
        adopted: Option<PendingReservationTarget>,
    ) -> Result<Option<SessionReleaseIntent>, GpuReservationError> {
        let Some(path) = self.path() else {
            return Ok(None);
        };
        if !scope.is_scoped() || owner_id.trim().is_empty() {
            return Err(GpuReservationError::Invalid(
                "missing session release scope".into(),
            ));
        }
        let records = self.capture_owner_records(
            GpuReservationOwnerKind::Session,
            owner_id,
            scope,
            adopted.as_slice(),
        )?;
        Ok((!records.is_empty()).then(|| SessionReleaseIntent {
            dir: journal_dir(path),
            records,
        }))
    }
}

impl SessionReleaseIntent {
    /// Publish only after scene commit and failed release. Do not retry the
    /// contested ledger lock or allow a reader to see a partially written file.
    pub fn persist(self) -> Result<(), GpuReservationError> {
        match fs::create_dir(&self.dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && check_dir(&self.dir)? => {}
            Err(e) => return Err(storage(e)),
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir).map_err(storage)?;
        serde_json::to_writer(&mut temp, &self.records).map_err(storage)?;
        temp.as_file().sync_all().map_err(storage)?;
        let dest = self.dir.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
        temp.persist_noclobber(dest).map_err(storage)?;
        sync_directory(&self.dir).map_err(storage)?;
        sync_parent(&self.dir)
    }
}

/// Import into this transaction's private document only. On a read, failed
/// transaction, or failed ledger publication every journal file stays intact.
pub(super) fn import(
    registry: &GpuReservationRegistry,
    path: &Path,
    doc: &mut GpuReservationLedgerDoc,
) -> Result<Vec<PathBuf>, GpuReservationError> {
    let dir = journal_dir(path);
    if !check_dir(&dir)? {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for child in fs::read_dir(&dir).map_err(storage)? {
        let child = child.map_err(storage)?;
        let file = child.path();
        if file.extension().and_then(|v| v.to_str()) != Some("json") {
            continue;
        }
        if !child.file_type().map_err(storage)?.is_file() {
            return Err(storage(format!("unexpected file '{}'", file.display())));
        }
        let records: Vec<GpuReservationRecord> =
            serde_json::from_reader(open_registry_file(&file, false).map_err(storage)?).map_err(storage)?;
        let owner = records.first().ok_or_else(|| storage("empty release"))?;
        let id = file.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
        if id.len() != 32
            || !id.bytes().all(|b| b.is_ascii_hexdigit())
            || owner.owner_id.trim().is_empty()
            || records.iter().any(|r| {
                r.owner_kind != GpuReservationOwnerKind::Session
                    || r.owner_id != owner.owner_id
                    || r.reservation_id.trim().is_empty()
            })
        {
            return Err(storage(format!("invalid exact release '{}'", file.display())));
        }
        // A same-GPU PUT can renew the existing ID in place. Require the
        // complete observed record, including its creation time and heartbeat.
        let targets: Vec<_> = records
            .iter()
            .filter_map(|prior| {
                let key = PendingReservationTarget::from_record(prior);
                let current = doc.reservations.iter().find(|r| {
                    r.owner_kind == prior.owner_kind
                        && r.owner_id == prior.owner_id
                        && key.matches_record(r)
                });
                let unchanged = match current {
                    Some(record) => record == prior,
                    None => registry
                        .any_pending_handoff(doc, |rb| rb.restore_records.contains(prior)),
                };
                unchanged.then_some(key)
            })
            .collect();
        if !targets.is_empty() {
            doc.pending_owner_releases.push(PendingOwnerRelease {
                request_id: format!("session-release-{id}"),
                owner_kind: GpuReservationOwnerKind::Session,
                owner_id: owner.owner_id.clone(),
                reservation_ids: targets.iter().map(|t| t.reservation_id.clone()).collect(),
                targets,
                keep_reservation_id: None,
                requested_at_unix_ms: now_unix_ms(),
            });
        }
        files.push(file);
    }
    Ok(files)
}

pub(super) fn retain_unapplied(doc: &mut GpuReservationLedgerDoc, files: &mut Vec<PathBuf>) {
    files.retain(|file| {
        let id = file.file_stem().and_then(|v| v.to_str()).unwrap_or_default();
        let request = format!("session-release-{id}");
        let before = doc.pending_owner_releases.len();
        doc.pending_owner_releases
            .retain(|p| p.request_id != request);
        doc.pending_owner_releases.len() == before
    });
}

pub(super) fn acknowledge(path: &Path, files: Vec<PathBuf>) -> Result<(), GpuReservationError> {
    if !files.is_empty() {
        sync_parent(path)?;
        for file in files {
            fs::remove_file(file).map_err(storage)?;
        }
    }
    Ok(())
}
