//! A Study owns at most one MicroLab allocation. The Python bridge owns its
//! request and release receipts. Rust pins the directory to the frozen Study.
use super::*;
use std::io::Write;

const BINDING: &str = "study-binding.json";

fn path(entry: &HybridRunEntry) -> PathBuf {
    entry.output_directory.join("mpi-lease")
}

fn binding(entry: &HybridRunEntry, id: Uuid) -> Result<Value, String> {
    let count = entry.resolved_stages.len();
    if !(2..=128).contains(&count) {
        return Err("Invalid multi-stage MPI Study.".into());
    }
    let mut stages = Vec::with_capacity(count);
    for (index, stage) in entry.resolved_stages.iter().enumerate() {
        let scene = stage.mpi_scene.as_ref().ok_or("Mixed MPI Study stages.")?;
        if stage.stage_index != index || !valid_stage_id(&stage.stage_id) {
            return Err("Invalid MPI Study stage identity.".into());
        }
        stages.push(json!({"index":index, "id":stage.stage_id, "scene":scene.sha256()}));
    }
    let digest = sha256_hex(
        serde_json::to_string(&json!({"policy":entry.policy, "stages":stages}))
            .map_err(|e| e.to_string())?
            .as_bytes(),
    );
    Ok(json!({"schema":"fullmag.microlab.study_lease.v1", "run_id":id, "stages_sha256":digest}))
}

fn read_record(path: &Path) -> Result<Value, String> {
    let file = execution::regular_file(path)?;
    if file.metadata().map_err(|e| e.to_string())?.len() > 65536 {
        return Err("MPI Study lease record exceeds its limit.".into());
    }
    serde_json::from_reader(file).map_err(|e| e.to_string())
}

fn check_binding(dir: &Path, expected: &Value) -> Result<(), String> {
    no_symlink_ancestors(dir)?;
    if !dir.is_dir() {
        return Err("Missing original MPI Study lease directory.".into());
    }
    // Existing directories must be private and owned by this process.
    private_dir(dir)?;
    if &read_record(&dir.join(BINDING))? != expected {
        return Err("MPI Study lease belongs to a different run or frozen study.".into());
    }
    Ok(())
}

pub(super) fn ensure(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    id: Uuid,
    resume: bool,
) -> Result<Value, String> {
    if entry.resolved_stages.len() <= 1 {
        return Ok(Value::Null);
    }
    let expected = binding(entry, id)?;
    let dir = path(entry);
    if stage.stage_index == 0 && !resume {
        // Never adopt an existing directory for a fresh Study.
        no_symlink_ancestors(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .map_err(|e| format!("Cannot create unique MPI Study lease directory: {e}"))?;
        }
        #[cfg(not(unix))]
        return Err("CPU MPI requires a Linux Fullmag backend.".into());
        private_dir(&dir)?;
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(dir.join(BINDING)).map_err(|e| e.to_string())?;
        file.write_all(&serde_json::to_vec(&expected).map_err(|e| e.to_string())?)
            .and_then(|_| file.sync_all())
            .map_err(|e| e.to_string())?;
    } else {
        check_binding(&dir, &expected)?;
    }
    Ok(json!({"directory":dir, "stage_index":stage.stage_index,
              "stage_count":entry.resolved_stages.len()}))
}

// Missing, unreadable or mismatched release receipts leave an existing request
// pending. A request is durably written before the first reservation is sent.
pub(super) fn check_receipt(entry: &HybridRunEntry, receipt: &Value) -> Result<(), String> {
    let dir = path(entry).join("lease");
    let request = read_record(&dir.join("request.json"))?;
    let placed = read_record(&dir.join("placement.json"))?;
    let tasks = placed["reservations"]
        .as_array()
        .ok_or("Missing MPI placement.")?;
    if tasks.len() != 1
        || request["request_id"]
            .as_str()
            .and_then(|s| Uuid::parse_str(s).ok())
            .is_none()
        || request["request_id"] != placed["request_id"]
        || receipt["request_id"] != request["request_id"]
        || receipt["task_id"] != tasks[0]["task_id"]
        || receipt["expected_attempt_id"] != tasks[0]["attempt_id"]
        || receipt["expected_slurm_job_id"] != tasks[0]["slurm_job_id"]
        || tasks[0]["task_id"].as_u64().is_none()
        || tasks[0]["attempt_id"].as_str().is_none()
        || tasks[0]["slurm_job_id"].as_str().is_none()
    {
        return Err("MPI stage does not belong to the Study allocation.".into());
    }
    Ok(())
}

fn pending_at(dir: &Path) -> bool {
    let lease = dir.join("lease");
    if no_symlink_ancestors(&lease).is_err() {
        return true;
    }
    let request = lease.join("request.json");
    match fs::symlink_metadata(&request) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return fs::symlink_metadata(lease.join("released.json")).is_ok();
        }
        Err(_) => return true,
        Ok(_) => (),
    }
    let released = lease.join("released.json");
    let (Ok(request), Ok(released)) = (read_record(&request), read_record(&released)) else {
        return true;
    };
    let id = request["request_id"].as_str();
    if id.and_then(|s| Uuid::parse_str(s).ok()).is_none()
        || released["request_id"] != request["request_id"]
        || !matches!(
            released["operation"].as_str(),
            Some("release_cpu_mpi" | "status_cpu_mpi")
        )
    {
        return true;
    }
    let tasks = released["reservations"].as_array();
    let placed = read_record(&lease.join("placement.json")).ok();
    let original = placed.as_ref().and_then(|v| v["reservations"].as_array());
    match (tasks, original) {
        (Some(t), Some(p)) if t.len() == 1 && p.len() == 1 => {
            let t = &t[0];
            let p = &p[0];
            t["task_id"].as_u64().is_none()
                || t["task_id"] != p["task_id"]
                || t["attempt_id"].as_str().is_none()
                || t["attempt_id"] != p["attempt_id"]
                || t["slurm_job_id"] != p["slurm_job_id"]
                || !(t["slurm_job_id"].as_str().is_some_and(|id| !id.is_empty())
                    || (t.get("slurm_job_id") == Some(&Value::Null)
                        && p.get("slurm_job_id") == Some(&Value::Null)
                        && t["status"] == "CANCELLED"
                        && matches!(
                            p["status"].as_str(),
                            Some(
                                "PENDING"
                                    | "QUEUED"
                                    | "DISPATCHING"
                                    | "SUBMITTED"
                                    | "CONFIGURING"
                                    | "CANCELLED"
                            )
                        )))
                || !matches!(
                    t["status"].as_str(),
                    Some("CANCELLED" | "TIMEOUT" | "COMPLETED")
                )
        }
        _ => true,
    }
}

pub(super) fn pending(entry: &HybridRunEntry) -> bool {
    if entry.resolved_stages.len() <= 1 {
        return false;
    }
    let dir = path(entry);
    match fs::symlink_metadata(&dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => entry
            .resolved_stages
            .iter()
            .any(|s| directory(entry, s).join("bridge-state.json").exists()),
        Err(_) => true,
        Ok(meta) if !meta.is_dir() || meta.file_type().is_symlink() => true,
        Ok(_) => {
            if no_symlink_ancestors(&dir).is_err() {
                return true;
            }
            // A completed stage must have a durable reservation request.
            let first_completed = entry
                .resolved_stages
                .first()
                .is_some_and(|s| state(&directory(entry, s)).as_deref() == Some("completed"));
            if first_completed && fs::symlink_metadata(dir.join("lease/request.json")).is_err() {
                return true;
            }
            pending_at(&dir)
        }
    }
}

pub(super) async fn release(entry: &HybridRunEntry, handle: &str) -> Result<(), String> {
    if !pending(entry) {
        return Ok(());
    }
    if bridge_pending(entry) {
        return Err("Reconcile the original MPI Solve before releasing the Study lease.".into());
    }
    let id: Uuid = entry
        .inner
        .lock()
        .map_err(|_| "Engine state unavailable.")?
        .run_id
        .parse()
        .map_err(|_| "Invalid run identity.")?;
    let dir = path(entry);
    check_binding(&dir, &binding(entry, id)?)?;
    let stage = entry
        .resolved_stages
        .first()
        .ok_or("Missing MPI Study stage.")?;
    let scene = stage.mpi_scene.as_ref().ok_or("Missing MPI Study scene.")?;
    let digest = sha256_hex(scene.value.to_string().as_bytes());
    let saved = read_record(&directory(entry, stage).join("bridge-state.json"))?;
    check_reply(&saved, id, &digest)?;
    let envelope = json!({
        "schema":SCHEMA, "run_id":id, "scene_sha256":digest, "policy":entry.policy,
        "local_api_url":format!("http://127.0.0.1:{}", std::env::var("FULLMAG_API_PORT")
            .ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(8081)),
        "session_handle":handle, "workspace_project_id":entry.study_identity.as_ref().map(|(id, _)| id),
        "study_lease":{"directory":dir, "stage_index":0, "stage_count":entry.resolved_stages.len()},
        "client_context": {"client_instance_id":entry.client_instance_id,
            "run_id":id,"session_id":entry.study_identity.as_ref().map(|(id, _)| id)},
        "release_only":true,
    });
    let reply = invoke_release(&envelope).await?;
    check_reply(&reply, id, &digest)?;
    if reply["state"] != "cancelled" || pending(entry) {
        return Err("The MPI Study lease release remains unconfirmed.".into());
    }
    Ok(())
}

async fn invoke_release(envelope: &Value) -> Result<Value, String> {
    use tokio::io::AsyncWriteExt;
    let cmd = bridge_command()?;
    let mut child = tokio::process::Command::from(cmd)
        .spawn()
        .map_err(|e| format!("Cannot start MPI lease release: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("MPI bridge input unavailable.")?;
    let mut input = serde_json::to_vec(envelope).map_err(|e| e.to_string())?;
    input.push(b'\n');
    stdin.write_all(&input).await.map_err(|e| e.to_string())?;
    drop(stdin);
    let output = child.wait_with_output().await.map_err(|e| e.to_string())?;
    if !output.status.success() || output.stdout.len() > 2 * 1024 * 1024 {
        return Err("MPI lease release did not return a verified response.".into());
    }
    serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lease_release_requires_matching_terminal_attempt() {
        let temp = tempfile::tempdir().unwrap();
        let lease = temp.path().join("lease");
        fs::create_dir(&lease).unwrap();
        assert!(!pending_at(temp.path()));
        let id = Uuid::new_v4().to_string();
        let task = json!({"task_id":7,"attempt_id":"a","slurm_job_id":"123","status":"RUNNING"});
        fs::write(
            lease.join("request.json"),
            serde_json::to_vec(&json!({"request_id":id})).unwrap(),
        )
        .unwrap();
        fs::write(
            lease.join("placement.json"),
            serde_json::to_vec(&json!({"reservations":[task]})).unwrap(),
        )
        .unwrap();
        assert!(pending_at(temp.path()));
        let mut receipt =
            json!({"operation":"release_cpu_mpi","request_id":id,"reservations":[task]});
        fs::write(
            lease.join("released.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert!(pending_at(temp.path()));
        receipt["reservations"][0]["status"] = json!("CANCELLED");
        fs::write(
            lease.join("released.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert!(!pending_at(temp.path()));
        receipt["reservations"][0]["slurm_job_id"] = Value::Null;
        fs::write(
            lease.join("released.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert!(pending_at(temp.path()));
        let mut queued = task.clone();
        queued["status"] = json!("QUEUED");
        queued["slurm_job_id"] = Value::Null;
        fs::write(
            lease.join("placement.json"),
            serde_json::to_vec(&json!({"reservations":[queued]})).unwrap(),
        )
        .unwrap();
        assert!(!pending_at(temp.path()));
        receipt["reservations"][0]["attempt_id"] = json!("other");
        fs::write(
            lease.join("released.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        assert!(pending_at(temp.path()));
    }
    #[test]
    fn lease_records_reject_symlinks_and_corruption() {
        let temp = tempfile::tempdir().unwrap();
        let lease = temp.path().join("lease");
        fs::create_dir(&lease).unwrap();
        fs::write(lease.join("request.json"), b"{").unwrap();
        assert!(pending_at(temp.path()));
        #[cfg(unix)]
        {
            fs::remove_file(lease.join("request.json")).unwrap();
            std::os::unix::fs::symlink(temp.path().join("missing"), lease.join("request.json"))
                .unwrap();
            assert!(pending_at(temp.path()));
        }
    }
}
