//! Headless execution and receipt-based transfers for temporary engine jobs.
//! Interactive sessions and ordinary batch jobs never use this protocol.
use super::super::pools::{output_path_parts, persist_download_parts};
use super::*;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use tokio::process::Command;

fn io_error(error: std::io::Error) -> String {
    format!("Engine artifact I/O failed: {error}")
}

pub(super) fn regular_file(path: &Path) -> Result<fs::File, String> {
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        if fs::symlink_metadata(ancestor)
            .map_err(io_error)?
            .file_type()
            .is_symlink()
        {
            return Err("Refusing to follow an engine output symlink.".into());
        }
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(io_error)?;
    if !file.metadata().map_err(io_error)?.is_file() {
        return Err("Expected a regular engine output file.".into());
    }
    Ok(file)
}

fn file_hash(path: &Path) -> Result<(u64, String), String> {
    let mut reader = regular_file(path)?;
    let mut sha = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    let mut size = 0;
    loop {
        let n = reader.read(&mut buffer).map_err(io_error)?;
        if n == 0 {
            break;
        }
        sha.update(&buffer[..n]);
        size += n as u64;
    }
    Ok((size, format!("{:x}", sha.finalize())))
}

pub(super) async fn checked_hash(path: PathBuf) -> Result<(u64, String), String> {
    tokio::task::spawn_blocking(move || file_hash(&path))
        .await
        .map_err(|_| "File verification interrupted.".to_string())?
}

fn verified_manifest(root: &Path, script_sha: &str, device: &str) -> Result<Value, String> {
    let input = regular_file(&root.join("results.zarr/fullmag-run.json"))?;
    if input.metadata().map_err(io_error)?.len() > 16 * 1024 * 1024 {
        return Err("Run manifest exceeds the supported size.".into());
    }
    let report: Value = serde_json::from_reader(std::io::BufReader::new(input))
        .map_err(|_| "Invalid Fullmag run manifest.".to_string())?;
    let actual = report["resolved"]["device"].as_str().unwrap_or("");
    if report["schema"] != "fullmag.run_manifest.v1"
        || report["status"] != "completed"
        || report["run_id"].as_str().is_none_or(str::is_empty)
        || report["source"]["sha256"] != script_sha
        || !matches!(actual, "cpu" | "gpu")
        || (device != "auto" && actual != device)
    {
        return Err(format!("Unverified solver completion, source or execution device (requested {device}, resolved {actual})."));
    }
    Ok(json!({
        "requested_device":device, "effective_execution":report["resolved"],
        "run_id":report["run_id"], "fullmag_version":report["fullmag_version"],
    }))
}

pub(super) fn local_outputs(root: &Path) -> Result<Vec<PoolOutputFile>, String> {
    let mut pending = vec![root.join("results.zarr")];
    let mut files = Vec::new();
    while let Some(dir) = pending.pop() {
        if fs::symlink_metadata(&dir)
            .map_err(io_error)?
            .file_type()
            .is_symlink()
        {
            return Err("Unexpected link in local results.".into());
        }
        for item in fs::read_dir(dir).map_err(io_error)? {
            let item = item.map_err(io_error)?;
            let path = item.path();
            let relative = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .ok_or("Invalid result path.")?
                .replace(std::path::MAIN_SEPARATOR, "/");
            output_path_parts(&relative).map_err(format_shard_err)?;
            if item.file_type().map_err(io_error)?.is_dir() {
                pending.push(path);
            } else {
                let (size, sha) = file_hash(&path)?;
                files.push(PoolOutputFile {
                    path: relative,
                    size,
                    sha256: Some(sha),
                });
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

pub(super) fn stage_directory(entry: &HybridRunEntry, stage: &ResolvedHybridStage) -> PathBuf {
    entry.output_directory.join(format!(
        "stage_{:02}_{}",
        stage.stage_index,
        sanitize_worker_label(&stage.stage_id)
    ))
}

pub(super) fn final_magnetization(files: &[PoolOutputFile]) -> Result<&PoolOutputFile, String> {
    // In a multi-stage run, stages/* is only the *intermediate* state.
    files
        .iter()
        .find(|f| f.path == "results.zarr/artifacts/m_final.json")
        .filter(|f| f.size > 0 && f.sha256.is_some())
        .ok_or_else(|| {
            "The solver did not publish final magnetization. Cannot continue the study.".into()
        })
}

#[derive(Deserialize, PartialEq, Eq)]
pub(super) struct StateIdentity {
    schema_version: String,
    pub(super) backend: String,
    pub(super) layout_sha256: String,
    pub(super) sample_count: u64,
}

pub(super) fn state_identity(file: &Path) -> Result<StateIdentity, String> {
    // Skip vector values while decoding. A state may be many GiB on disk.
    #[derive(Deserialize)]
    struct Artifact {
        state_identity: StateIdentity,
    }
    let input = std::io::BufReader::new(regular_file(file)?);
    let id = serde_json::from_reader::<_, Artifact>(input)
        .map_err(|_| "Cannot verify magnetization layout. Run the study on one engine.")?
        .state_identity;
    if id.schema_version != "magnetization_state.v1"
        || !matches!(id.backend.as_str(), "fdm" | "fem")
        || id.sample_count == 0
        || id.layout_sha256.len() != 64
        || !id.layout_sha256.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err("Invalid magnetization identity. Run the study on one engine.".into());
    }
    Ok(id)
}

async fn require_handoff(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    directory: &Path,
    files: &[PoolOutputFile],
) -> Result<(), String> {
    if !entry.canonical_study || entry.resolved_stages.len() == 1 {
        return Ok(());
    }
    let previous = handoff(entry, stage).await?;
    let initial = if previous.is_some() {
        let file = files
            .iter()
            .find(|f| f.path == "results.zarr/artifacts/m_initial.json")
            .filter(|f| f.size > 0 && f.sha256.is_some())
            .ok_or("Missing initial magnetization. Cannot verify study continuation.")?;
        Some(directory.join(&file.path))
    } else {
        None
    };
    let next = if stage.stage_index + 1 < entry.resolved_stages.len() {
        Some(directory.join(&final_magnetization(files)?.path))
    } else {
        None
    };
    tokio::task::spawn_blocking(move || {
        if let (Some((previous, _)), Some(initial)) = (previous, initial) {
            if state_identity(&previous)? != state_identity(&initial)? {
                return Err("The magnetization layout changed between engines. Run the study on one engine.".into());
            }
        }
        if let Some(next) = next {
            state_identity(&next)?;
        }
        Ok(())
    }).await.map_err(|_| "Magnetization verification interrupted.".to_string())?
}

#[cfg(test)]
#[test]
fn state_identity_requires_the_same_layout_even_when_the_vector_count_matches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.json");
    let write = |sha: &str| {
        let artifact = json!({"values":[[0.0,1.0,0.0]], "state_identity":{
            "schema_version":"magnetization_state.v1","backend":"fem","sample_count":1,"layout_sha256":sha,
        }});
        fs::write(&path, serde_json::to_vec(&artifact).unwrap()).unwrap();
        state_identity(&path)
    };
    assert!(write("").is_err());
    let original = write(&"a".repeat(64)).unwrap();
    assert!(original == write(&"a".repeat(64)).unwrap());
    assert!(original != write(&"b".repeat(64)).unwrap());
}

pub(super) async fn handoff(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
) -> Result<Option<(PathBuf, String)>, String> {
    if !entry.canonical_study || stage.stage_index == 0 {
        return Ok(None);
    }
    let prev = &entry.resolved_stages[stage.stage_index - 1];
    let (path, expected) = {
        let inner = entry
            .inner
            .lock()
            .map_err(|_| "Engine state unavailable.")?;
        let completed = &inner.stages[prev.stage_index];
        let final_state = final_magnetization(&completed.output_files)?;
        (
            Path::new(
                completed
                    .checkpoint_path
                    .as_deref()
                    .ok_or("Missing verified checkpoint.")?,
            )
            .parent()
            .ok_or("Invalid checkpoint directory.")?
            .join(&final_state.path),
            final_state
                .sha256
                .clone()
                .ok_or("Missing magnetization digest.")?,
        )
    };
    if checked_hash(path.clone()).await?.1 != expected {
        return Err("Previous magnetization changed after verification.".into());
    }
    Ok(Some((path, expected)))
}

pub(super) async fn local(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    directory: &Path,
) -> Result<StageExecOutcome, String> {
    if !entry.canonical_study || stage.script_source.is_empty() {
        return Err("Reopen the original study to start a new local segment. No script is restored from a runner checkpoint.".into());
    }
    let previous = handoff(entry, stage).await?;
    let attempt = directory.join(Uuid::new_v4().simple().to_string());
    write_result_atomic(&attempt, "stage.py", stage.script_source.as_bytes())
        .map_err(io_error)?;
    let cli = std::env::current_exe()
        .map_err(io_error)?
        .with_file_name(format!("fullmag-bin{}", std::env::consts::EXE_SUFFIX));
    #[cfg(test)]
    let cli = std::env::var_os("FULLMAG_TEST_ENGINE_CLI")
        .map(PathBuf::from)
        .unwrap_or(cli);
    let lane = entry.policy.local_lane;
    let device = match lane {
        LocalExecutionLane::FdmCpu | LocalExecutionLane::FemCpu => "cpu",
        LocalExecutionLane::FdmGpu | LocalExecutionLane::FemGpu => "gpu",
        LocalExecutionLane::Auto => "auto",
    };
    let mut cmd = Command::new(cli);
    crate::compute_operator_env::remove_local_compute_operator_token(cmd.as_std_mut());
    cmd.current_dir(&attempt)
        .arg(attempt.join("stage.py"))
        .arg("--headless")
        .arg("--output-dir")
        .arg(attempt.join("results.zarr"))
        .arg("--temp-dir")
        .arg(attempt.join(".fullmag-tmp"))
        .arg("--workspace-root")
        .arg(attempt.join(".history"))
        .arg("--device")
        .arg(device)
        // Do not publish a child run into its parent's interactive session.
        .env("FULLMAG_API_PORT", "0")
        .env_remove("FULLMAG_API_URL")
        .env_remove("FULLMAG_API_BASE")
        .env_remove("FULLMAG_API_AUTH_TOKEN")
        .env_remove("FULLMAG_MICROLAB_SESSION")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some((backend, _)) = lane.as_str().split_once('_') {
        cmd.arg("--backend").arg(backend);
    }
    if let Some((path, _)) = previous {
        cmd.arg("--initial-magnetization-state").arg(path);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Cannot start packaged local Fullmag: {e}"))?;
    let status = loop {
        if is_run_cancelled(entry) {
            child.kill().await.map_err(io_error)?;
            return Err("Local stage cancelled.".into());
        }
        tokio::select! {
            result = child.wait() => break result.map_err(io_error)?,
            _ = entry.notify.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
        }
    };
    if !status.success() {
        return Err(format!("Local headless solver failed ({status})."));
    }
    let resolved_execution = verified_manifest(&attempt, &stage.script_sha256, device)?;
    let dir = attempt.clone();
    let output_files = tokio::task::spawn_blocking(move || local_outputs(&dir))
        .await
        .map_err(|_| "Local output verification interrupted.".to_string())??;
    require_handoff(entry, stage, &attempt, &output_files).await?;
    let checkpoint_path =
        write_stage_checkpoint(&attempt, stage, &resolved_execution, &output_files)?;
    Ok(StageExecOutcome {
        worker_task_ids: vec![],
        cache_hits: 0,
        uploaded_bytes: 0,
        downloaded_bytes: 0,
        resolved_execution,
        output_files,
        checkpoint_path: Some(checkpoint_path),
    })
}

#[derive(Clone, Debug)]
pub(super) struct Attempt {
    pub task_id: u64,
    pub id: String,
    pub queued: bool,
    pub finished: bool,
    pub acknowledged: bool,
    pub release_only: Option<String>,
    pub receipt: Option<(String, StageExecOutcome)>,
}

impl Attempt {
    pub fn new(task_id: u64) -> Self {
        Self {
            task_id,
            id: Uuid::new_v4().simple().to_string(),
            queued: false,
            finished: false,
            acknowledged: false,
            release_only: None,
            receipt: None,
        }
    }
}

// Match the MicroLab engine protocol, below both proxy body limits.
const ENGINE_PART_BYTES: u64 = 16 * 1024 * 1024;

struct Worker {
    client: reqwest::Client,
    token: String,
    base: String,
}

impl Worker {
    fn request(&self, method: reqwest::Method, operation: &str) -> reqwest::RequestBuilder {
        self.client
            .request(method, format!("{}/{operation}", self.base))
            .bearer_auth(&self.token)
    }

    async fn json(req: reqwest::RequestBuilder) -> Result<Value, String> {
        let response = req
            .send()
            .await
            .map_err(|e| format!("Engine transport: {}", e.without_url()))?;
        if response.status() != StatusCode::OK {
            return Err(format!(
                "Engine request returned HTTP {}.",
                response.status()
            ));
        }
        response
            .json()
            .await
            .map_err(|_| "Invalid temporary engine response.".into())
    }

    async fn upload(
        &self,
        entry: &HybridRunEntry,
        name: &str,
        sha: &str,
        size: u64,
        mut input: impl tokio::io::AsyncRead + Unpin,
    ) -> Result<(), String> {
        use tokio::io::AsyncReadExt;
        let key = URL_SAFE_NO_PAD.encode(name);
        let mut offset = 0;
        loop {
            if is_run_cancelled(entry) {
                return Err("Input transfer cancelled.".into());
            }
            let mut op = format!("input/{sha}/{key}");
            if size > ENGINE_PART_BYTES {
                op.push_str(&format!("/{offset}/{size}"));
            }
            let length = (size - offset).min(ENGINE_PART_BYTES);
            let mut bytes = vec![0; length as usize];
            input.read_exact(&mut bytes).await.map_err(io_error)?;
            let upload = self
                .request(reqwest::Method::PUT, &op)
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .timeout(Duration::from_secs(3600))
                .body(bytes);
            let response = Self::json(upload).await?;
            offset += length;
            if offset == size {
                if response["sha256"] != sha || response["size"] != size {
                    return Err(format!("Worker could not verify input {name}."));
                }
                return Ok(());
            }
            if response["received"] != offset {
                return Err(format!("Missing input part for {name}."));
            }
        }
    }

    async fn manifest(&self, offset: usize) -> Result<Value, String> {
        Self::json(self.request(reqwest::Method::GET, &format!("manifest/{offset}"))).await
    }
}

fn digest_files(files: &[PoolOutputFile]) -> Result<String, String> {
    Ok(sha256_hex(
        &serde_json::to_vec(files).map_err(|e| e.to_string())?,
    ))
}

async fn download(
    worker: &Worker,
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    attempt: &Attempt,
    destination: &Path,
) -> Result<(Vec<PoolOutputFile>, String, u64), String> {
    set_stage_status(
        entry,
        stage.stage_index,
        HybridStageStatus::Syncing,
        None,
        None,
    );
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut total = 0;
    let mut receipt: Option<(usize, String)> = None;
    loop {
        if is_run_cancelled(entry) {
            return Err("Result transfer cancelled.".into());
        }
        let page = worker.manifest(files.len()).await?;
        let count = page["count"]
            .as_u64()
            .filter(|n| (1..=1_000_000).contains(n))
            .ok_or("Worker did not provide a complete output count.")? as usize;
        let digest = page["digest"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
            .ok_or("Missing output manifest digest.")?
            .to_owned();
        if page["id"] != attempt.id
            || page["state"] != "completed"
            || receipt
                .as_ref()
                .is_some_and(|(len, sha)| *len != count || sha != &digest)
        {
            return Err("Engine result identity changed during transfer.".into());
        }
        receipt = Some((count, digest.clone()));
        let batch: Vec<PoolOutputFile> = serde_json::from_value(page["files"].clone())
            .map_err(|_| "Invalid engine output manifest.".to_string())?;
        if batch.is_empty() || batch.len() > 512 || files.len() + batch.len() > count {
            return Err("Incomplete engine result page.".into());
        }
        for item in batch {
            if is_run_cancelled(entry) {
                return Err("Result transfer cancelled.".into());
            }
            let (parent, name) = output_path_parts(&item.path).map_err(format_shard_err)?;
            let checksum = item.sha256.as_deref().ok_or("Missing artifact SHA-256.")?;
            if !seen.insert(item.path.clone())
                || checksum.len() != 64
                || !checksum.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("Duplicate file or invalid SHA-256 in output manifest.".into());
            }
            // On resume reuse only files verified against this immutable manifest.
            let destination_file = destination.join(&item.path);
            let reuse = destination_file.exists()
                && checked_hash(destination_file)
                    .await
                    .is_ok_and(|(size, sha)| size == item.size && sha == checksum);
            if !reuse {
                let index = files.len();
                let size = item.size;
                persist_download_parts(
                    &destination.join(parent),
                    name,
                    size,
                    Some(checksum),
                    ENGINE_PART_BYTES,
                    |offset| async move {
                        if is_run_cancelled(entry) {
                            return Err(ShardExecError::Transient(
                                "Result transfer cancelled.".into(),
                            ));
                        }
                        let operation = if size > ENGINE_PART_BYTES {
                            format!("file/{index}/{offset}")
                        } else {
                            format!("file/{index}")
                        };
                        worker
                            .request(reqwest::Method::GET, &operation)
                            .timeout(Duration::from_secs(3600))
                            .send()
                            .await
                            .map_err(|e| {
                                ShardExecError::Transient(format!(
                                    "Result transfer interrupted: {}",
                                    e.without_url()
                                ))
                            })
                    },
                )
                .await
                .map_err(format_shard_err)?;
                total += item.size;
            }
            files.push(item);
        }
        if files.len() == count {
            if digest_files(&files)? != digest || !seen.contains("results.zarr/fullmag-run.json") {
                return Err("Result manifest is incomplete or inconsistent.".into());
            }
            return Ok((files, digest, total));
        }
    }
}

impl HybridEngineCoordinator {
    pub(super) async fn execute_remote(
        &self,
        entry: &HybridRunEntry,
        stage: &ResolvedHybridStage,
        attempt: &mut Attempt,
        grant: &WorkerGrant,
        output: &Path,
    ) -> Result<StageExecOutcome, String> {
        if !grant.ready
            || !self
                .driver
                .validate_worker_url(&grant.base_url, &entry.username, attempt.task_id)
        {
            return Err("Worker does not match the selected allocation.".into());
        }
        self.probe_worker(grant, entry.policy.pcss_defaults.requested_device)
            .await?;
        let handle = entry.credentials.lock().ok().map(|c| c.0.clone());
        if let Some(handle) = &handle {
            super::super::queue::client_context::emit(
                &self.sessions, handle, attempt.task_id, "attached", entry.client_context(stage),
            ).await;
        }
        let mut worker = Worker {
            client: self.driver.worker_http_client()?.clone(),
            token: grant.token.clone(),
            base: format!(
                "{}/v2/engine/{}",
                grant.base_url.trim_end_matches('/'),
                attempt.id
            ),
        };
        let device = entry.policy.pcss_defaults.requested_device.as_str();
        let destination = output.join(&attempt.id);
        let mut uploaded = 0;
        if !attempt.queued {
            set_stage_status(
                entry,
                stage.stage_index,
                HybridStageStatus::Syncing,
                None,
                None,
            );
            let previous = handoff(entry, stage).await?;
            for file in entry.shared_files.iter().chain(&stage.input_files) {
                if is_run_cancelled(entry) {
                    return Err("Input transfer cancelled.".into());
                }
                let size = file.bytes.len() as u64;
                worker
                    .upload(
                        entry,
                        &file.remote_rel_path,
                        &file.sha256,
                        size,
                        file.bytes.as_slice(),
                    )
                    .await?;
                uploaded += size;
            }
            let size = stage.script_source.len() as u64;
            worker
                .upload(
                    entry,
                    "stage.py",
                    &stage.script_sha256,
                    size,
                    stage.script_source.as_bytes(),
                )
                .await?;
            uploaded += size;
            let mut initial = "-".to_owned();
            if let Some((file, sha)) = previous {
                let input = regular_file(&file)?;
                let size = input.metadata().map_err(io_error)?.len();
                worker
                    .upload(
                        entry,
                        "previous.json",
                        &sha,
                        size,
                        tokio::fs::File::from_std(input),
                    )
                    .await?;
                uploaded += size;
                initial = sha;
            }
            if is_run_cancelled(entry) {
                return Err("Compute cancelled before submission.".into());
            }
            let op = format!("solve/{}/{device}/{initial}", stage.script_sha256);
            // After a lost reply, reconcile the same attempt, never submit a new job.
            if let Some(handle) = &handle {
                super::super::queue::client_context::emit(
                    &self.sessions, handle, attempt.task_id, "run_requested", entry.client_context(stage),
                ).await;
            }
            attempt.queued = true;
            let reply = Worker::json(worker.request(reqwest::Method::POST, &op)).await?;
            if reply["id"] != attempt.id {
                return Err("Unexpected compute identity.".into());
            }
        }
        if !attempt.finished {
            set_stage_status(
                entry,
                stage.stage_index,
                HybridStageStatus::Running,
                None,
                None,
            );
            let mut delay = self.timings.command_initial_poll;
            let mut renew = std::time::Instant::now();
            let mut refresh = renew;
            for _ in 0..self.timings.max_command_polls {
                if is_run_cancelled(entry) {
                    return Err("Stopping remote compute.".into());
                }
                // A long Slurm allocation can span several JWTs and tunnel grants.
                if refresh.elapsed() >= Duration::from_secs(60) {
                    let (handle, token) = entry
                        .credentials
                        .lock()
                        .map_err(|_| "Engine credentials unavailable.")?
                        .clone();
                    let fresh = self
                        .sessions
                        .ensure_fresh_access_token(&handle, &token)
                        .await
                        .map_err(|_| {
                            "Sign in to the original MicroLab account to continue.".to_string()
                        })?;
                    if renew.elapsed() >= Duration::from_secs(8 * 3600) {
                        let renewed = self
                            .driver
                            .connect_worker(&fresh, &entry.username, attempt.task_id)
                            .await?;
                        if !renewed.ready || renewed.base_url != grant.base_url {
                            return Err(
                                "The PCSS connection changed. Reconnect to the original task."
                                    .into(),
                            );
                        }
                        worker.token = renewed.token;
                        renew = std::time::Instant::now();
                    }
                    refresh = std::time::Instant::now();
                }
                let state = worker.manifest(0).await?;
                if state["id"] != attempt.id {
                    return Err("Engine attempt identity changed.".into());
                }
                match state["state"].as_str() {
                    Some("completed") => {
                        attempt.finished = true;
                        break;
                    }
                    Some("running" | "verifying") => {}
                    Some("failed") => {
                        attempt.queued = false;
                        return Err(state["error"]
                            .as_str()
                            .unwrap_or("Remote solver failed.")
                            .to_owned());
                    }
                    Some("staging") => {
                        attempt.queued = false;
                        return Err("Solver submission was not accepted.".into());
                    }
                    _ => return Err("Unknown engine execution state.".into()),
                }
                tokio::select! {
                    _ = tokio::time::sleep(delay) => {},
                    _ = entry.notify.notified() => {},
                }
                delay = (delay * 2).min(self.timings.command_max_poll);
            }
            if !attempt.finished {
                return Err(
                    "Engine is still running. Resume to reconnect to this allocation.".into(),
                );
            }
        }

        if attempt.receipt.is_none() {
            let (files, digest, downloaded) =
                download(&worker, entry, stage, attempt, &destination).await?;
            let execution = verified_manifest(&destination, &stage.script_sha256, device)?;
            require_handoff(entry, stage, &destination, &files).await?;
            let checkpoint = write_stage_checkpoint(&destination, stage, &execution, &files)?;
            attempt.receipt = Some((
                digest,
                StageExecOutcome {
                    worker_task_ids: vec![attempt.task_id],
                    cache_hits: 0,
                    uploaded_bytes: uploaded,
                    downloaded_bytes: downloaded,
                    resolved_execution: execution,
                    output_files: files,
                    checkpoint_path: Some(checkpoint),
                },
            ));
        }
        let (digest, result) = attempt.receipt.as_ref().ok_or("No verified local copy.")?;
        if !attempt.acknowledged {
            // Verify local bytes again on receipt replay, in case the user moved
            // the copy while the connection was interrupted.
            for file in &result.output_files {
                if is_run_cancelled(entry) {
                    return Err("Cancelled before confirming local results.".into());
                }
                let (size, sha) = checked_hash(destination.join(&file.path)).await?;
                if size != file.size || file.sha256.as_ref() != Some(&sha) {
                    return Err(
                        "Local copy changed before acknowledgement. Remote copy retained.".into(),
                    );
                }
            }
            let ack = Worker::json(worker.request(reqwest::Method::POST, &format!("ack/{digest}")))
                .await?;
            if ack["removed"] != true || ack["digest"] != *digest {
                return Err(
                    "Worker cleanup was not confirmed. Resume to reconcile this copy.".into(),
                );
            }
            attempt.acknowledged = true;
        }
        Ok(result.clone())
    }
}

impl HybridEngineCoordinator {
    async fn wait_for_engine(
        &self,
        entry: &HybridRunEntry,
        task: u64,
        token: &str,
    ) -> Result<WorkerGrant, String> {
        let handle = entry
            .credentials
            .lock()
            .map_err(|_| "Engine credentials unavailable.")?
            .0
            .clone();
        let mut current = token.to_owned();
        let mut failures = 0;
        for _ in 0..self.timings.max_connect_polls {
            if is_run_cancelled(entry) {
                return Err("Compute cancelled while waiting for PCSS.".into());
            }
            current = self
                .sessions
                .ensure_fresh_access_token(&handle, &current)
                .await
                .map_err(|_| "Your MicroLab session expired. Sign in to resume.".to_string())?;
            match self
                .driver
                .connect_worker(&current, &entry.username, task)
                .await
            {
                Ok(grant) if grant.ready => return Ok(grant),
                Ok(_) => failures = 0,
                Err(reason) => {
                    failures += 1;
                    if failures >= 3 {
                        return Err(format!("PCSS task #{task}: {reason}"));
                    }
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(self.timings.connect_poll_interval) => {},
                _ = entry.notify.notified() => {},
            }
        }
        Err(format!("Timed out waiting for PCSS task #{task}."))
    }

    async fn stop_reserved_attempt(
        &self,
        token: &str,
        entry: &HybridRunEntry,
        attempt: &Attempt,
    ) -> Result<(), String> {
        if attempt.finished || !attempt.queued {
            return Ok(());
        }
        let grant = self
            .driver
            .connect_worker(token, &entry.username, attempt.task_id)
            .await?;
        if !grant.ready
            || !self
                .driver
                .validate_worker_url(&grant.base_url, &entry.username, attempt.task_id)
        {
            return Err("Reserved worker unavailable.".into());
        }
        let worker = Worker {
            client: self.driver.worker_http_client()?.clone(),
            token: grant.token,
            base: format!(
                "{}/v2/engine/{}",
                grant.base_url.trim_end_matches('/'),
                attempt.id
            ),
        };
        let mut sent = false;
        for _ in 0..20 {
            let state = worker.manifest(0).await?;
            if state["id"] != attempt.id {
                return Err("Worker attempt changed.".into());
            }
            match state["state"].as_str() {
                Some("staging" | "failed" | "completed") => return Ok(()),
                Some("running") if !sent => {
                    let reply = worker
                        .request(reqwest::Method::POST, "stop")
                        .send()
                        .await
                        .map_err(|_| "Could not request a worker stop.")?;
                    sent = reply.status() == StatusCode::ACCEPTED;
                }
                Some("running" | "verifying") => {}
                _ => return Err("Unknown reserved engine state.".into()),
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err("Reserved solver has not stopped.".into())
    }

    pub(super) async fn reconcile_stops(&self, entry: &HybridRunEntry) -> Result<(), String> {
        let unknown = entry
            .submissions
            .lock()
            .map_err(|_| "Engine state unavailable.")?
            .iter()
            .filter_map(|(key, submission)| {
                Some((*key, submission.id, submission.unresolved.clone()?))
            })
            .collect::<Vec<_>>();
        let mut pending = entry
            .attempts
            .lock()
            .map_err(|_| "Engine state unavailable.")?
            .clone();
        let token = entry
            .credentials
            .lock()
            .map_err(|_| "Engine credentials unavailable.")?
            .1
            .clone();
        let mut errors = Vec::new();
        // Stopping after a lost reply must never repeat an enqueue. Resolve
        // the signed original request and cancel only its own queue identity.
        for (key, request_id, body) in unknown {
            match self.driver.resolve_worker(&token, &body).await {
                Ok(found) => {
                    entry
                        .submissions
                        .lock()
                        .map_err(|_| "Engine state unavailable.")?
                        .remove(&key);
                    if let Some(task) = found {
                        let attempt = Attempt::new(task);
                        pending.insert(key, attempt.clone());
                        entry
                            .attempts
                            .lock()
                            .map_err(|_| "Engine state unavailable.")?
                            .insert(key, attempt);
                        if let Ok(mut inner) = entry.inner.lock() {
                            let ids = &mut inner.stages[key.0].worker_task_ids;
                            if !ids.contains(&task) {
                                ids.push(task);
                            }
                        }
                    }
                }
                Err(reason) => errors.push(format!("submission {request_id}: {reason}")),
            }
        }
        for (key, attempt) in pending {
            let stopped =
                if entry.resolved_stages[key.0].resolved_target == EngineTarget::PcssReserved {
                    self.stop_reserved_attempt(&token, entry, &attempt).await
                } else {
                    self.driver
                        .cancel_worker(&token, entry.owner_id, attempt.task_id)
                        .await
                };
            match stopped {
                Ok(()) => {
                    entry
                        .attempts
                        .lock()
                        .map_err(|_| "Engine state unavailable.")?
                        .remove(&key);
                }
                Err(error) => errors.push(format!("#{}: {error}", attempt.task_id)),
            }
        }
        self.sessions.invalidate_history_cache(entry.owner_id);
        if errors.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "Stop unconfirmed. Retry cancellation for {}.",
                errors.join(", ")
            ))
        }
    }

    async fn admit_worker(
        &self,
        entry: &HybridRunEntry,
        stage: &ResolvedHybridStage,
        key: (usize, usize),
        access_token: &str,
    ) -> Result<u64, String> {
        let submission = entry
            .submissions
            .lock()
            .map_err(|_| "Engine state unavailable.")?
            .entry(key)
            .or_insert_with(|| EngineSubmission {
                id: Uuid::new_v4(),
                unresolved: None,
            })
            .clone();
        if let Some(body) = &submission.unresolved {
            if let Some(task) = self.driver.resolve_worker(access_token, body).await? {
                entry
                    .submissions
                    .lock()
                    .map_err(|_| "Engine state unavailable.")?
                    .remove(&key);
                return Ok(task);
            }
        }
        if is_run_cancelled(entry) {
            return Err("Compute cancelled before allocation.".into());
        }
        let opts = &entry.policy.pcss_defaults;
        let name = format!(
            "pc-{}-{}-{}",
            sanitize_worker_label(&stage.stage_kind),
            sanitize_worker_label(&stage.stage_id),
            key.1
        );
        let result = self
            .driver
            .enqueue_worker(
                access_token,
                entry.project_id,
                &name,
                opts.partition,
                opts.num_cpus,
                opts.memory_gb,
                &opts.per_compute_time_limit,
                submission.id,
            )
            .await;
        let mut submissions = entry
            .submissions
            .lock()
            .map_err(|_| "Engine state unavailable.")?;
        match result {
            Ok(task) => {
                submissions.remove(&key);
                Ok(task)
            }
            Err(error) => {
                if error.unresolved.is_some() {
                    submissions.insert(
                        key,
                        EngineSubmission {
                            id: submission.id,
                            unresolved: error.unresolved,
                        },
                    );
                }
                Err(error.message)
            }
        }
    }

    async fn execute_one(
        &self,
        entry: &HybridRunEntry,
        stage: &ResolvedHybridStage,
        index: usize,
        directory: &Path,
        access_token: &str,
        reserved_task: Option<u64>,
    ) -> Result<StageExecOutcome, String> {
        let key = (stage.stage_index, index);
        let lock_error = |_| "Engine state unavailable.".to_string();
        let existing = entry
            .attempts
            .lock()
            .map_err(lock_error)?
            .get(&key)
            .cloned();
        let ephemeral = reserved_task.is_none();
        let mut attempt = match existing {
            Some(attempt) => attempt,
            None => {
                let task = if let Some(task) = reserved_task {
                    task
                } else {
                    if is_run_cancelled(entry) {
                        return Err("Compute cancelled before allocation.".into());
                    }
                    set_stage_status(
                        entry,
                        stage.stage_index,
                        HybridStageStatus::Provisioning,
                        None,
                        None,
                    );
                    self.admit_worker(entry, stage, key, access_token).await?
                };
                if let Ok(mut inner) = entry.inner.lock() {
                    let ids = &mut inner.stages[stage.stage_index].worker_task_ids;
                    if !ids.contains(&task) {
                        ids.push(task);
                    }
                }
                self.sessions.invalidate_history_cache(entry.owner_id);
                Attempt::new(task)
            }
        };
        let task = attempt.task_id;
        if reserved_task.is_some_and(|id| id != task) {
            return Err(
                "The reserved task changed. Refusing to copy results from another allocation."
                    .into(),
            );
        }
        let result = if attempt.acknowledged {
            attempt
                .receipt
                .as_ref()
                .map(|(_, result)| result.clone())
                .ok_or("Missing saved receipt.".to_owned())
        } else if let Some(error) = &attempt.release_only {
            Err(error.clone())
        } else {
            match self.wait_for_engine(entry, task, access_token).await {
                Ok(grant) => {
                    self.execute_remote(entry, stage, &mut attempt, &grant, directory)
                        .await
                }
                Err(error) => Err(error),
            }
        };
        let retry_transfer = result.is_err()
            && attempt.release_only.is_none()
            && attempt.queued
            && !is_run_cancelled(entry);
        if !ephemeral && is_run_cancelled(entry) && attempt.queued && !attempt.finished {
            entry
                .attempts
                .lock()
                .map_err(lock_error)?
                .insert(key, attempt);
            return Err("Confirming stop on the reserved worker.".into());
        }
        if retry_transfer {
            entry
                .attempts
                .lock()
                .map_err(lock_error)?
                .insert(key, attempt);
            return Err(format!(
                "{} Resume task #{task} to reconcile it without submitting a new job.",
                result.unwrap_err()
            ));
        }
        if ephemeral {
            let handle = entry
                .credentials
                .lock()
                .map_err(|_| "Engine credentials unavailable.")?
                .0
                .clone();
            let fresh = self
                .sessions
                .ensure_fresh_access_token(&handle, access_token)
                .await
                .unwrap_or_else(|_| access_token.to_owned());
            let cancelled = self
                .driver
                .cancel_worker(&fresh, entry.owner_id, task)
                .await;
            self.sessions.invalidate_history_cache(entry.owner_id);
            if cancelled.is_ok() {
                super::super::queue::client_context::emit(
                    &self.sessions, &handle, task, "detached", entry.client_context(stage),
                ).await;
            }
            if let Err(error) = cancelled {
                let reason = result
                    .err()
                    .unwrap_or_else(|| "Results verified locally.".into());
                attempt.release_only = Some(reason.clone());
                entry
                    .attempts
                    .lock()
                    .map_err(lock_error)?
                    .insert(key, attempt);
                return Err(format!(
                    "{reason} Task #{task} release unconfirmed: {error}"
                ));
            }
        }
        entry.attempts.lock().map_err(lock_error)?.remove(&key);
        result
    }

    pub(super) async fn execute_pc_stage(
        self: &Arc<Self>,
        entry: &Arc<HybridRunEntry>,
        stage: &ResolvedHybridStage,
        directory: &Path,
        access_token: &str,
    ) -> Result<StageExecOutcome, String> {
        // A recovered run can predate today's admission checks. Never send
        // its distributed work to a single-host engine, even when resuming.
        entry.policy.require_legacy_worker(stage.resolved_target)
            .map_err(|_| "The selected engine cannot execute this stage with CPU MPI.".to_owned())?;
        if stage.resolved_target == EngineTarget::PcssReserved {
            let id = entry
                .reservation_id
                .as_ref()
                .ok_or("No matching reservation.")?;
            let task = {
                let mut guard = self
                    .inner
                    .lock()
                    .map_err(|_| "Engine registry unavailable.")?;
                let lease = guard
                    .reservations
                    .get_mut(id)
                    .ok_or("Unknown reservation.")?;
                if !matches!(
                    lease.status,
                    ReservationStatus::Ready | ReservationStatus::Detached
                ) || lease.owner_id != entry.owner_id
                    || lease.project_id != entry.project_id
                    || lease.partition != entry.policy.pcss_defaults.partition
                    || lease.requested_device != entry.policy.pcss_defaults.requested_device
                {
                    return Err("Reserved engine unavailable or busy.".into());
                }
                let task = lease.task_id.ok_or("Reservation has no PCSS task.")?;
                lease.status = ReservationStatus::Busy;
                lease.updated_at_ms = unix_time_ms();
                self.persist_locked(&guard);
                task
            };
            let result = self
                .execute_one(entry, stage, 0, directory, access_token, Some(task))
                .await;
            if let Ok(mut guard) = self.inner.lock() {
                if let Some(lease) = guard.reservations.get_mut(id) {
                    if lease.status == ReservationStatus::Busy {
                        lease.status = if lease.attached_workspace_project_id.is_some() {
                            ReservationStatus::Ready
                        } else {
                            ReservationStatus::Detached
                        };
                    }
                    lease.last_activity_ms = Some(unix_time_ms());
                    lease.updated_at_ms = unix_time_ms();
                }
                self.persist_locked(&guard);
            }
            return result;
        }
        if stage.shards.is_empty() {
            return self
                .execute_one(entry, stage, 0, directory, access_token, None)
                .await;
        }
        let mut pending = stage.shards.iter().enumerate();
        let mut tasks = tokio::task::JoinSet::new();
        let mut errors = Vec::new();
        loop {
            while tasks.len() < stage.planned_workers
                && (errors.is_empty()
                    || entry.policy.pcss_defaults.failure_policy
                        == FailurePolicy::ContinueIndependent)
                && !is_run_cancelled(entry)
            {
                let Some((index, shard)) = pending.next() else {
                    break;
                };
                let key = (stage.stage_index, index);
                if entry
                    .completed_shards
                    .lock()
                    .map_err(|_| "Engine registry unavailable.")?
                    .contains_key(&key)
                {
                    continue;
                }
                let dir = directory.join(format!(
                    "shard_{index:04}_{}",
                    sanitize_worker_label(&shard.shard_id)
                ));
                let mut inputs = stage.input_files.clone();
                inputs.extend_from_slice(&shard.input_files);
                let one = ResolvedHybridStage {
                    scene: None,
                    mpi_scene: None,
                    stage_index: stage.stage_index,
                    stage_id: shard.shard_id.clone(),
                    label: shard.label.clone(),
                    stage_kind: stage.stage_kind.clone(),
                    resolved_target: stage.resolved_target,
                    planned_workers: 1,
                    script_source: shard.script_source.clone(),
                    script_sha256: shard.script_sha256.clone(),
                    input_files: inputs,
                    shards: vec![],
                };
                let coordinator = Arc::clone(self);
                let run = Arc::clone(entry);
                let token = access_token.to_owned();
                tasks.spawn(async move {
                    let result = coordinator
                        .execute_one(&run, &one, index, &dir, &token, None)
                        .await?;
                    run.completed_shards
                        .lock()
                        .map_err(|_| "Engine registry unavailable.")?
                        .insert(key, result);
                    Ok::<_, String>(())
                });
            }
            match tasks.join_next().await {
                None => break,
                Some(Ok(Ok(()))) => {}
                Some(Ok(Err(e))) => errors.push(e),
                Some(Err(_)) => errors.push("Engine task was interrupted.".into()),
            }
        }
        if let Some(error) = errors.into_iter().next() {
            return Err(error);
        }
        let done = entry
            .completed_shards
            .lock()
            .map_err(|_| "Engine registry unavailable.")?;
        let mut outcome = StageExecOutcome {
            worker_task_ids: vec![],
            cache_hits: 0,
            uploaded_bytes: 0,
            downloaded_bytes: 0,
            resolved_execution: json!([]),
            output_files: vec![],
            checkpoint_path: None,
        };
        for index in 0..stage.shards.len() {
            let result = done
                .get(&(stage.stage_index, index))
                .ok_or("Incomplete sweep.")?;
            outcome.worker_task_ids.extend(&result.worker_task_ids);
            outcome.uploaded_bytes += result.uploaded_bytes;
            outcome.downloaded_bytes += result.downloaded_bytes;
            outcome
                .resolved_execution
                .as_array_mut()
                .unwrap()
                .push(result.resolved_execution.clone());
            let checkpoint = Path::new(
                result
                    .checkpoint_path
                    .as_deref()
                    .ok_or("Missing shard checkpoint.")?,
            );
            let dir = checkpoint
                .parent()
                .and_then(|d| d.strip_prefix(directory).ok())
                .ok_or("Invalid shard directory.")?;
            for item in &result.output_files {
                let mut item = item.clone();
                item.path = dir
                    .join(item.path)
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");
                outcome.output_files.push(item);
            }
        }
        outcome.checkpoint_path = Some(write_stage_checkpoint(
            directory,
            stage,
            &outcome.resolved_execution,
            &outcome.output_files,
        )?);
        Ok(outcome)
    }
}
