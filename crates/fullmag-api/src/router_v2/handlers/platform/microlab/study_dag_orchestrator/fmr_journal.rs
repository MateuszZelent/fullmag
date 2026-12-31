//! Durable request admission and terminal snapshots for field-map sweeps.
use super::*;
use flate2::{read::ZlibDecoder, write::ZlibEncoder, Compression};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::{
    io::{Read, Write},
    time::Duration,
};

const MAX_RECORD_BYTES: usize = 512 * 1024 * 1024;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS fmr_runs (
    owner INTEGER NOT NULL,
    request_id TEXT NOT NULL,
    pool_id TEXT NOT NULL UNIQUE,
    submission BLOB NOT NULL,
    detail BLOB,
    snapshot BLOB,
    PRIMARY KEY (owner, request_id),
    CHECK ((detail IS NULL AND snapshot IS NULL) OR
           (detail IS NOT NULL AND snapshot IS NOT NULL))
);";

fn unavailable(error: impl std::fmt::Display) -> ApiError {
    tracing::warn!(%error, "FMR journal unavailable");
    sweep_registry_unavailable()
}

fn check_path(path: &Path) -> Result<(), ApiError> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(unavailable(
            "journal path must be absolute and contain no parent traversal",
        ));
    }
    let check = |candidate: &Path| -> Result<(), ApiError> {
        for ancestor in candidate.ancestors() {
            match fs::symlink_metadata(ancestor) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(unavailable("symlink in journal path"))
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(unavailable(error)),
            }
        }
        Ok(())
    };
    check(path)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        let mut sidecar = path.as_os_str().to_os_string();
        sidecar.push(suffix);
        check(Path::new(&sidecar))?;
    }
    Ok(())
}

fn connect(path: &Path, write: bool) -> Result<Connection, ApiError> {
    check_path(path)?;
    if write {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(unavailable)?;
        }
        check_path(path)?;
    }
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(path, flags).map_err(unavailable)?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(unavailable)?;
    if write {
        conn.execute_batch(SCHEMA).map_err(unavailable)?;
    }
    Ok(conn)
}

fn compress(bytes: &[u8]) -> Result<Vec<u8>, ApiError> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err(sweep_invalid("FMR journal record exceeds its size limit."));
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).map_err(unavailable)?;
    encoder.finish().map_err(unavailable)
}

fn decompress(bytes: &[u8]) -> Result<Vec<u8>, ApiError> {
    let mut result = Vec::new();
    ZlibDecoder::new(bytes)
        .take(MAX_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut result)
        .map_err(unavailable)?;
    if result.len() > MAX_RECORD_BYTES {
        return Err(unavailable("FMR journal record exceeds its size limit"));
    }
    Ok(result)
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, ApiError> {
    compress(&serde_json::to_vec(value).map_err(unavailable)?)
}

fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(&decompress(bytes)?).map_err(unavailable)
}

pub(super) struct Registration {
    path: PathBuf,
    request_id: Uuid,
    submission: Vec<u8>,
}

pub(super) fn registration(
    path: &Path,
    req: &SubmitStudySweepDagRequest,
    plan: &StudySweepDagPlanPreview,
    pool: &CreatePoolRequest,
) -> Result<Registration, ApiError> {
    check_path(path)?;
    Ok(Registration {
        path: path.to_owned(),
        request_id: req.request_id,
        submission: encode(&(req, plan, pool))?,
    })
}

// Owns the SQLite transaction until the pool registry accepts the entry.
// Closing or dropping an uncommitted admission rolls the insert back.
pub(crate) struct Admission {
    conn: Connection,
}

impl Admission {
    pub(crate) fn commit(self) -> Result<(), ApiError> {
        self.conn.execute_batch("COMMIT").map_err(unavailable)
    }
}

impl Drop for Admission {
    fn drop(&mut self) {
        if !self.conn.is_autocommit() {
            if let Err(error) = self.conn.execute_batch("ROLLBACK") {
                tracing::warn!(%error, "FMR admission rollback failed");
            }
        }
    }
}

impl Registration {
    pub(super) fn begin_admission(&self, owner: i64, pool_id: &str) -> Result<Admission, ApiError> {
        let conn = connect(&self.path, true)?;
        conn.execute_batch("BEGIN IMMEDIATE").map_err(unavailable)?;
        let admission = Admission { conn };
        let changed = admission.conn.execute(
            "INSERT OR IGNORE INTO fmr_runs(owner,request_id,pool_id,submission) VALUES (?1,?2,?3,?4)",
            params![owner, self.request_id.to_string(), pool_id, &self.submission],
        ).map_err(unavailable)?;
        if changed == 1 {
            return Ok(admission);
        }
        let existing: Option<String> = admission.conn
            .query_row(
                "SELECT pool_id FROM fmr_runs WHERE owner=?1 AND request_id=?2",
                params![owner, self.request_id.to_string()],
                |row| row.get(0),
            )
            .optional()
            .map_err(unavailable)?;
        Err(ApiError::conflict_with_code(
            "microlab_fmr_request_already_admitted",
            match existing {
                Some(id) => format!("FMR request is already admitted as pool {id}."),
                None => "FMR pool identity is already in use.".into(),
            },
        ))
    }

    // A live pool may confirm a previously unconfirmed release after its
    // terminal snapshot was saved. Update only matching worker receipts.
    pub(super) fn sync_confirmed_releases(&self, live: &MicroLabPoolDetail) -> Result<(), ApiError> {
        let mut conn = connect(&self.path, true)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(unavailable)?;
        let bytes: Vec<u8> = tx.query_row(
            "SELECT detail FROM fmr_runs WHERE pool_id=?1 AND request_id=?2 AND detail IS NOT NULL",
            params![&live.pool_id, self.request_id.to_string()],
            |row| row.get(0),
        ).map_err(unavailable)?;
        let mut saved: MicroLabPoolDetail = decode(&bytes)?;
        if !saved.status.is_terminal() || saved.pool_id != live.pool_id {
            return Err(unavailable("FMR release receipt identity mismatch"));
        }
        let mut changed = false;
        for worker in &mut saved.workers {
            if worker.status != "release_unconfirmed" { continue; }
            if let Some(current) = live.workers.iter().find(|current|
                current.slot == worker.slot && current.task_id == worker.task_id
                    && current.task_id.is_some()
                    && matches!(current.status.as_str(), "released" | "cancelled"))
            {
                worker.status = current.status.clone();
                worker.last_error = current.last_error.clone();
                changed = true;
            }
        }
        if changed {
            tx.execute(
                "UPDATE fmr_runs SET detail=?1 WHERE pool_id=?2 AND request_id=?3",
                params![encode(&saved)?, &live.pool_id, self.request_id.to_string()],
            ).map_err(unavailable)?;
        }
        tx.commit().map_err(unavailable)
    }

    pub(super) fn finish(
        &self,
        detail: &MicroLabPoolDetail,
        snapshot: &[u8],
    ) -> Result<(), ApiError> {
        if !detail.status.is_terminal() {
            return Err(ApiError::conflict(
                "FMR journal accepts only terminal pool details.",
            ));
        }
        let detail_bytes = encode(detail)?;
        let snapshot_bytes = compress(snapshot)?;
        let conn = connect(&self.path, true)?;
        let changed = conn.execute(
            "UPDATE fmr_runs SET detail=?1,snapshot=?2 WHERE pool_id=?3 AND request_id=?4 AND detail IS NULL",
            params![detail_bytes, snapshot_bytes, &detail.pool_id, self.request_id.to_string()],
        ).map_err(unavailable)?;
        if changed != 1 {
            return Err(ApiError::conflict(
                "FMR journal entry is missing or already finalized.",
            ));
        }
        Ok(())
    }
}

pub(super) fn is_local(path: &Path, pool_id: &str) -> bool {
    let Ok(conn) = connect(path, false) else {
        return false;
    };
    conn.query_row(
        "SELECT owner FROM fmr_runs WHERE pool_id=?1",
        [pool_id],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
        == Some(-1)
}

pub(super) fn load(
    path: &Path,
    owner_id: i64,
    pool_id: &str,
) -> Result<
    (
        SubmitStudySweepDagRequest,
        StudySweepDagPlanPreview,
        CreatePoolRequest,
        MicroLabPoolDetail,
        Vec<u8>,
    ),
    ApiError,
> {
    check_path(path)?;
    if !path.exists() {
        return Err(sweep_run_not_found());
    }
    let conn = connect(path, false)?;
    let row: Option<(Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>)> = conn
        .query_row(
            "SELECT submission,detail,snapshot FROM fmr_runs WHERE owner=?1 AND pool_id=?2",
            params![owner_id, pool_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(unavailable)?;
    let (submission, detail, snapshot) = row.ok_or_else(sweep_run_not_found)?;
    let (Some(detail), Some(snapshot)) = (detail, snapshot) else {
        return Err(ApiError::conflict_with_code(
            "microlab_fmr_reconciliation_required",
            format!("FMR pool {pool_id} has no terminal receipt and requires reconciliation."),
        ));
    };
    let (req, plan, pool) = decode(&submission)?;
    let detail: MicroLabPoolDetail = decode(&detail)?;
    if detail.pool_id != pool_id || !detail.status.is_terminal() {
        return Err(unavailable("FMR journal terminal identity mismatch"));
    }
    Ok((req, plan, pool, detail, decompress(&snapshot)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (
        SubmitStudySweepDagRequest,
        StudySweepDagPlanPreview,
        CreatePoolRequest,
        MicroLabPoolDetail,
    ) {
        let req: SubmitStudySweepDagRequest = serde_json::from_value(json!({
            "session_id":"session-1","scene_revision":7,"request_id":Uuid::new_v4(),
            "project_id":44,"partition":"proxima-cpu","requested_device":"cpu",
            "max_workers":1,"num_cpus":10,"memory_gb":24,"time_limit":"01:00:00"
        }))
        .unwrap();
        let plan: StudySweepDagPlanPreview = serde_json::from_value(json!({
            "sweep_node_id":"sweep","total_cases":1,"effective_max_workers":1,
            "requested_max_workers":1,"shared_mesh_pinned":true,
            "invalidation_scope":"equilibrium_fixed_mesh","state_policy":"pipelined_continuation",
            "stages_per_case":2,"total_dag_shards":2,"pilot_only":false,
            "requested_device":"cpu","partition":"proxima-cpu"
        }))
        .unwrap();
        let pool: CreatePoolRequest = serde_json::from_value(json!({
            "name":"test","project_id":44,"partition":"proxima-cpu","max_workers":1,
            "num_cpus":10,"memory_gb":24,"time_limit":"01:00:00",
            "requested_device":"cpu","tasks":[]
        }))
        .unwrap();
        let detail: MicroLabPoolDetail = serde_json::from_value(json!({
            "pool_id":"pool-1","name":"test","status":"completed","project_id":44,
            "partition":"proxima-cpu","requested_device":"cpu","failure_policy":"continue_independent",
            "max_workers":1,"num_cpus":10,"memory_gb":24,"time_limit":"01:00:00",
            "total_tasks":0,"completed_tasks":0,"running_tasks":0,"failed_tasks":0,
            "queued_tasks":0,"output_directory":"/results","workers":[],"shards":[],
            "created_at_ms":1,"updated_at_ms":2,"ended_at_ms":2
        })).unwrap();
        (req, plan, pool, detail)
    }

    #[test]
    fn admission_is_unique_and_only_terminal_owned_snapshots_load() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("fmr.sqlite");
        let (req, plan, pool, detail) = fixture();
        let reg = registration(&path, &req, &plan, &pool).unwrap();
        let pending = reg.begin_admission(-1, "abandoned").unwrap();
        assert!(!is_local(&path, "abandoned"));
        drop(pending);
        assert!(!is_local(&path, "abandoned"));
        reg.begin_admission(-1, "pool-1").unwrap().commit().unwrap();
        assert!(is_local(&path, "pool-1"));
        assert_eq!(
            reg.begin_admission(-1, "pool-2").err().unwrap().status,
            StatusCode::CONFLICT
        );
        assert_eq!(
            load(&path, -1, "pool-1").unwrap_err().status,
            StatusCode::CONFLICT
        );
        assert_eq!(
            load(&path, 42, "pool-1").unwrap_err().status,
            StatusCode::NOT_FOUND
        );
        let mut running = detail.clone();
        running.status = PoolStatus::Running;
        assert!(reg.finish(&running, b"snapshot").is_err());
        reg.finish(&detail, b"snapshot").unwrap();
        assert!(reg.finish(&detail, b"other").is_err());
        let (loaded, _, _, terminal, bytes) = load(&path, -1, "pool-1").unwrap();
        assert_eq!(loaded.request_id, req.request_id);
        assert_eq!(terminal.pool_id, "pool-1");
        assert_eq!(bytes, b"snapshot");
    }

    #[cfg(unix)]
    #[test]
    fn journal_rejects_symlink_paths() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        fs::create_dir(&target).unwrap();
        let link = temp.path().join("link");
        symlink(&target, &link).unwrap();
        let (req, plan, pool, _) = fixture();
        assert!(registration(&link.join("fmr.sqlite"), &req, &plan, &pool).is_err());
    }
}
