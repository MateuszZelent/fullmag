//! Run a frozen ordinary Study through the authenticated MicroLab MPI gateway.
//! The private checkpoint is retained across failures so an uncertain submission
//! can only be reconciled, never submitted a second time.
mod handoff;
mod lease;

use super::*;
use serde_json::{json, Value};
use std::io::Read;

const SCHEMA: &str = "fullmag.microlab.study_bridge.v1";

#[derive(Clone)]
pub(super) struct Scene {
    pub(super) value: Value,
    pub(super) inputs: Vec<(String, Arc<Vec<u8>>)>,
}

impl Scene {
    pub(super) fn sha256(&self) -> String {
        let hashes: BTreeMap<_, _> = self
            .inputs
            .iter()
            .map(|(name, bytes)| (name, sha256_hex(bytes)))
            .collect();
        sha256_hex(json!([self.value, hashes]).to_string().as_bytes())
    }
}

// The Zarr writer uses the authored stage ID in a directory name.
pub(super) fn valid_stage_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(super) fn available() -> bool {
    if !cfg!(unix) {
        return false;
    }
    let root = crate::script::repo_root();
    let root = crate::script::python_workspace_root(&root);
    root.join("packages/fullmag-py/src/fullmag/live/microlab_study_bridge.py")
        .is_file()
        && crate::script::python_command(&root).is_ok()
}

fn directory(entry: &HybridRunEntry, stage: &ResolvedHybridStage) -> PathBuf {
    execution::stage_directory(entry, stage).join("mpi-attempt")
}

fn state(root: &Path) -> Option<String> {
    let path = root.join("bridge-state.json");
    if !path.exists() {
        return None;
    }
    let file = execution::regular_file(&path).ok()?;
    let data: Value = serde_json::from_reader(file).ok()?;
    data["state"].as_str().map(str::to_owned)
}

fn bridge_pending(entry: &HybridRunEntry) -> bool {
    entry
        .resolved_stages
        .iter()
        .filter(|s| s.mpi_scene.is_some())
        .any(|s| {
            let root = directory(entry, s);
            root.join("bridge-state.json").exists()
                && !matches!(
                    state(&root).as_deref(),
                    Some("completed" | "cancelled" | "released_failed" | "rejected")
                )
        })
}

pub(super) fn pending(entry: &HybridRunEntry) -> bool {
    bridge_pending(entry) || lease::pending(entry)
}

fn save_state(root: &Path, run_id: Uuid, digest: &str, state: &str) -> Result<(), String> {
    let bytes = serde_json::to_vec(&json!({
        "schema": SCHEMA, "run_id": run_id, "scene_sha256": digest, "state": state,
    }))
    .map_err(|e| e.to_string())?;
    write_confined_output_atomic(root, "bridge-state.json", &bytes).map_err(|e| e.to_string())
}

fn no_symlink_ancestors(path: &Path) -> Result<(), String> {
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        match fs::symlink_metadata(ancestor) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err("MPI directories cannot contain symlinks.".into())
            }
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(())
}

#[cfg(unix)]
fn private_dir(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    no_symlink_ancestors(path)?;
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(format!("Cannot create private MPI directory: {e}")),
    }
    no_symlink_ancestors(path)?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("MPI directory must be private and owned by this process.".into());
    }
    Ok(())
}

#[cfg(not(unix))]
fn private_dir(_: &Path) -> Result<(), String> {
    Err("CPU MPI Study execution requires a Linux Fullmag backend.".into())
}

fn pin_files(
    input: &Path,
    files: &[(String, Arc<Vec<u8>>)],
) -> Result<BTreeMap<String, String>, String> {
    private_dir(input)?;
    let mut hashes = BTreeMap::new();
    for (name, bytes) in files {
        if name.is_empty()
            || Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name.as_str())
            || name.contains(['/', '\\', ':'])
            || name == "."
            || name == ".."
        {
            return Err("Invalid frozen MPI input name.".into());
        }
        let digest = sha256_hex(bytes);
        let path = input.join(name);
        if path.exists() {
            let file = execution::regular_file(&path)?;
            let mut existing = Vec::new();
            file.take(bytes.len() as u64 + 1)
                .read_to_end(&mut existing)
                .map_err(|e| e.to_string())?;
            if existing.len() != bytes.len() || sha256_hex(&existing) != digest {
                return Err("Frozen MPI input changed.".into());
            }
        } else {
            use std::io::Write;
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&path).map_err(|e| e.to_string())?;
            file.write_all(bytes)
                .and_then(|_| file.sync_all())
                .map_err(|e| e.to_string())?;
        }
        if hashes.insert(name.clone(), digest).is_some() {
            return Err("Duplicate frozen MPI input.".into());
        }
    }
    Ok(hashes)
}

fn expected_spec(policy: &RemoteEnginePolicy) -> Result<Value, String> {
    let mpi = policy
        .pcss_defaults
        .cpu_mpi
        .as_ref()
        .ok_or("Missing CPU MPI policy.")?;
    let allocation = policy
        .pcss_defaults
        .cpu_mpi_allocation()
        .map_err(|e| e.message)?
        .ok_or("Missing CPU MPI allocation.")?;
    let mode = mpi.mode.unwrap_or(mpi_policy::CpuMpiMode::PcssPerCompute);
    Ok(json!({
        "mode":mode.as_str(), "project_id":policy.pcss_defaults.project_id,
        "partition":policy.pcss_defaults.partition, "num_gpus":0,
        "allocation":allocation, "max_workers":1,
    }))
}

fn check_reply(reply: &Value, id: Uuid, digest: &str) -> Result<(), String> {
    if reply["schema"] != SCHEMA
        || reply["run_id"] != id.to_string()
        || reply["scene_sha256"] != digest
        || !matches!(
            reply["state"].as_str(),
            Some("completed" | "cancelled" | "released_failed" | "rejected" | "unconfirmed")
        )
    {
        return Err("Invalid MPI bridge identity or state.".into());
    }
    Ok(())
}

fn check_receipt(
    receipt: &Value,
    id: Uuid,
    digest: &str,
    scene: &Scene,
    engine: &str,
    policy: &RemoteEnginePolicy,
    handoff: &Value,
) -> Result<(), String> {
    if receipt["schema"] != SCHEMA
        || receipt["run_id"] != id.to_string()
        || receipt["scene_sha256"] != digest
        || receipt["engine"] != engine
        || receipt["scene_revision"] != scene.value["revision"]
        || receipt["spec"] != expected_spec(policy)?
        || &receipt["handoff"] != handoff
    {
        return Err("MPI result does not match the frozen study and allocation.".into());
    }
    Ok(())
}

fn bridge_command() -> Result<std::process::Command, String> {
    use std::process::Stdio;
    let repo = crate::script::repo_root();
    let python_root = crate::script::python_workspace_root(&repo);
    let mut cmd = crate::script::python_command(&python_root).map_err(|e| e.message)?;
    let mut paths = Vec::new();
    for path in [
        python_root.join("packages/fullmag-py/src"),
        python_root.join("python/site-packages"),
        python_root.join(".fullmag/local"),
    ] {
        if path.is_dir() {
            paths.push(path);
        }
    }
    let pythonpath = std::env::join_paths(paths).map_err(|_| "Invalid managed Python path.")?;
    if !python_root
        .join("packages/fullmag-py/src/fullmag/live/microlab_study_bridge.py")
        .is_file()
    {
        return Err("The managed Python MPI bridge is unavailable.".into());
    }
    // Python 3.10 does not support -P. The workspace is the trusted source
    // root, and newer interpreters additionally omit the current directory.
    cmd.arg("-B")
        .arg("-m")
        .arg("fullmag.live.microlab_study_bridge")
        .current_dir(&python_root)
        .env_remove("PYTHONPATH")
        .env("PYTHONPATH", pythonpath)
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONUSERBASE")
        .env_remove("PYTHONINSPECT")
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONSAFEPATH", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(cmd)
}

async fn bridge(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    handle: &str,
    force_stop: bool,
) -> Result<(PathBuf, Value, Uuid, String), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    if !valid_stage_id(&stage.stage_id) {
        return Err(
            "The CPU MPI stage ID must contain only letters, digits, dots, underscores or hyphens."
                .into(),
        );
    }
    let scene = stage
        .mpi_scene
        .as_ref()
        .ok_or("Missing frozen MPI study.")?;
    entry
        .policy
        .require_study_mpi(stage.resolved_target)
        .map_err(|e| e.message)?;
    let engine = scene.value["study"]["requested_backend"]
        .as_str()
        .filter(|s| matches!(*s, "fem" | "fdm"))
        .ok_or("Select FEM or FDM for CPU MPI.")?;
    let id: Uuid = entry
        .inner
        .lock()
        .map_err(|_| "Engine state unavailable.")?
        .run_id
        .parse()
        .map_err(|_| "Invalid run identity.")?;
    let scene_json = scene.value.to_string();
    let digest = sha256_hex(scene_json.as_bytes());
    let root = directory(entry, stage);
    let parent = root.parent().ok_or("Invalid MPI directory.")?;
    no_symlink_ancestors(parent)?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let existed = root.exists();
    private_dir(&root)?;
    let study_lease = lease::ensure(entry, stage, id, existed)?;
    let hashes = pin_files(&root.join("inputs"), &scene.inputs)?;
    let handoff = handoff::freeze(entry, stage, &root, existed).await?;
    private_dir(&root.join("mpi"))?;
    if force_stop || is_run_cancelled(entry) {
        let cancel = root.join("mpi/cancel");
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(cancel)
        {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.to_string()),
        }
    }
    if existed {
        let saved = state(&root)
            .ok_or("Existing MPI attempt has no valid state. Inspect its checkpoint.")?;
        let file = execution::regular_file(&root.join("bridge-state.json"))?;
        let identity: Value = serde_json::from_reader(file).map_err(|e| e.to_string())?;
        check_reply(&identity, id, &digest)?;
        if saved == "completed" {
            let receipt = serde_json::from_reader(execution::regular_file(
                &root.join("bridge-receipt.json"),
            )?)
            .map_err(|e| e.to_string())?;
            check_receipt(
                &receipt,
                id,
                &digest,
                scene,
                engine,
                &entry.policy,
                &handoff,
            )?;
            if !study_lease.is_null() {
                lease::check_receipt(entry, &receipt)?;
            }
            return Ok((root, receipt, id, digest));
        }
        if matches!(saved.as_str(), "cancelled" | "released_failed" | "rejected") {
            return Err("Previous MPI attempt has ended. Start a new Compute.".into());
        }
    } else {
        if force_stop || is_run_cancelled(entry) {
            save_state(&root, id, &digest, "cancelled")?;
            return Err("CPU MPI cancelled before submission.".into());
        }
    }
    let port = std::env::var("FULLMAG_API_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(8081);
    if port == 0 {
        return Err("CPU MPI requires a listening Fullmag API.".into());
    }
    let mut envelope = json!({
        "schema":SCHEMA, "run_id":id, "scene_json":scene_json, "scene_sha256":digest,
        "engine":engine, "policy":entry.policy, "local_api_url":format!("http://127.0.0.1:{port}"),
        "session_handle":handle, "workspace_project_id":entry.study_identity.as_ref().map(|(id, _)| id),
        "input_directory":root.join("inputs"), "input_sha256":hashes,
        "output_directory":root, "resume":existed, "handoff":handoff,
    });
    envelope["client_context"] = entry.client_context(stage);
    if !study_lease.is_null() {
        envelope["study_lease"] = study_lease;
    }
    let mut encoded = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
    encoded.push(b'\n');
    let cmd = bridge_command()?;
    let mut child = tokio::process::Command::from(cmd)
        .spawn()
        .map_err(|e| format!("Cannot start managed MPI bridge: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("MPI bridge input unavailable.")?;
    let stdout = child
        .stdout
        .take()
        .ok_or("MPI bridge output unavailable.")?;
    let stderr = child
        .stderr
        .take()
        .ok_or("MPI bridge diagnostics unavailable.")?;
    let out = tokio::spawn(async move {
        let mut stdout = stdout;
        let mut bytes = Vec::new();
        let mut overflow = false;
        let mut chunk = [0u8; 8192];
        loop {
            let n = stdout.read(&mut chunk).await?;
            if n == 0 {
                break;
            }
            let keep = n.min((2 * 1024 * 1024usize).saturating_sub(bytes.len()));
            bytes.extend_from_slice(&chunk[..keep]);
            overflow |= keep != n;
        }
        Ok::<_, std::io::Error>((bytes, overflow))
    });
    let err = tokio::spawn(async move {
        // Drain diagnostics without retaining potentially sensitive output.
        let mut stderr = stderr;
        tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await
    });
    if !existed {
        // The child cannot submit before receiving its newline-terminated input.
        // Record intent immediately before that boundary.
        save_state(&root, id, &digest, "unconfirmed")?;
    }
    stdin
        .write_all(&encoded)
        .await
        .map_err(|e| format!("MPI bridge input failed: {e}"))?;
    drop(stdin);
    let mut cancelled = false;
    let status = loop {
        if !cancelled && (force_stop || is_run_cancelled(entry)) {
            cancelled = true;
            let path = root.join("mpi/cancel");
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(_) => (),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e.to_string()),
            }
        }
        tokio::select! {
            result = child.wait() => break result.map_err(|e| e.to_string())?,
            _ = entry.notify.notified() => {},
            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
        }
    };
    let (bytes, overflow) = out
        .await
        .map_err(|_| "MPI bridge output interrupted.")?
        .map_err(|e| e.to_string())?;
    let _ = err.await;
    if !status.success() || overflow {
        return Err(
            "MPI bridge stopped without a verified response. Reconcile this attempt.".into(),
        );
    }
    let reply: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "MPI bridge returned an invalid response. Reconcile this attempt.")?;
    check_reply(&reply, id, &digest)?;
    let reply_state = reply["state"].as_str().unwrap_or("unconfirmed");
    if reply_state == "unconfirmed" {
        return Err(
            "MicroLab has not confirmed the MPI attempt. Resume to reconcile the original request."
                .into(),
        );
    }
    if reply_state == "rejected" {
        let reason = match reply["reason"].as_str() {
            Some("model_preflight_failed") => "This study is not supported by the CPU MPI solver.",
            Some("policy_preflight_failed") => {
                "The authenticated MicroLab policy changed or is unavailable."
            }
            Some("environment_preflight_failed") => {
                "CPU MPI preflight failed. Check the managed runtime and inputs."
            }
            _ => return Err("Invalid MPI bridge rejection. Reconcile this attempt.".into()),
        };
        save_state(&root, id, &digest, "rejected")?;
        return Err(reason.into());
    }
    if reply_state != "completed" {
        save_state(&root, id, &digest, reply_state)?;
        return Err(if reply_state == "cancelled" {
            "CPU MPI cancelled and released."
        } else {
            "CPU MPI failed and the allocation was released."
        }
        .into());
    }
    let receipt = reply["receipt"].clone();
    check_receipt(
        &receipt,
        id,
        &digest,
        scene,
        engine,
        &entry.policy,
        &handoff,
    )?;
    if !envelope["study_lease"].is_null() {
        lease::check_receipt(entry, &receipt)?;
    }
    let receipt_bytes = serde_json::to_vec(&receipt).map_err(|e| e.to_string())?;
    write_confined_output_atomic(&root, "bridge-receipt.json", &receipt_bytes)
        .map_err(|e| e.to_string())?;
    save_state(&root, id, &digest, "completed")?;
    Ok((root, receipt, id, digest))
}

async fn execute_stage(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    stage_dir: &Path,
    handle: &str,
) -> Result<StageExecOutcome, String> {
    let (root, receipt, id, digest) = bridge(entry, stage, handle, false).await?;
    if is_run_cancelled(entry) {
        return Err("CPU MPI cancelled after release.".into());
    }
    let revision = stage.mpi_scene.as_ref().ok_or("Missing MPI study.")?.value["revision"]
        .as_u64()
        .ok_or("Missing scene revision.")?;
    if root.parent() != Some(stage_dir) {
        return Err("MPI checkpoint and stage directory disagree.".into());
    }
    let publish_root = stage_dir.to_owned();
    let stage_id = stage.stage_id.clone();
    let authored_device = stage.mpi_scene.as_ref().ok_or("Missing MPI study.")?.value["study"]
        ["requested_device"]
        .as_str()
        .ok_or("Missing MPI device intent.")?
        .to_owned();
    let resolved_execution = tokio::task::spawn_blocking(move || {
        mpi_study_artifacts::publish(
            &publish_root,
            &receipt,
            revision,
            id,
            &digest,
            &stage_id,
            &authored_device,
        )
        .map(|resolved| (resolved, receipt))
    })
    .await
    .map_err(|_| "MPI result publication interrupted.")??;
    let (resolved_execution, receipt) = resolved_execution;
    let files_root = stage_dir.to_owned();
    let output_files = tokio::task::spawn_blocking(move || execution::local_outputs(&files_root))
        .await
        .map_err(|_| "MPI output verification interrupted.")??;
    let checkpoint_path =
        write_stage_checkpoint(stage_dir, stage, &resolved_execution, &output_files)?;
    let task = receipt["task_id"]
        .as_u64()
        .ok_or("Invalid MPI task identity.")?;
    Ok(StageExecOutcome {
        worker_task_ids: vec![task],
        cache_hits: 0,
        uploaded_bytes: 0,
        downloaded_bytes: 0,
        resolved_execution,
        output_files,
        checkpoint_path: Some(checkpoint_path),
    })
}

pub(super) async fn execute(
    entry: &HybridRunEntry,
    stage: &ResolvedHybridStage,
    stage_dir: &Path,
    handle: &str,
) -> Result<StageExecOutcome, String> {
    let result = execute_stage(entry, stage, stage_dir, handle).await;
    // Publication, preflight or cancellation can fail after an earlier stage
    // retained the allocation. Reconcile any uncertain solve first.
    if entry.resolved_stages.len() > 1
        && (result.is_err() || stage.stage_index + 1 == entry.resolved_stages.len())
        && !bridge_pending(entry)
    {
        if let Err(error) = lease::release(entry, handle).await {
            return Err(format!(
                "MPI Study lease release remains unconfirmed: {error}"
            ));
        }
    }
    result
}

pub(super) async fn stop(entry: &HybridRunEntry) -> Result<(), String> {
    if !pending(entry) {
        return Ok(());
    }
    let handle = entry
        .credentials
        .lock()
        .map_err(|_| "Engine credentials unavailable.")?
        .0
        .clone();
    for stage in entry
        .resolved_stages
        .iter()
        .filter(|s| s.mpi_scene.is_some())
    {
        let root = directory(entry, stage);
        if !root.join("bridge-state.json").exists()
            || matches!(
                state(&root).as_deref(),
                Some("completed" | "cancelled" | "released_failed" | "rejected")
            )
        {
            continue;
        }
        let result = bridge(entry, stage, &handle, true).await;
        if state(&root).as_deref() == Some("unconfirmed") {
            return Err(result
                .err()
                .unwrap_or_else(|| "MPI release remains unconfirmed.".into()));
        }
    }
    if bridge_pending(entry) {
        return Err("MPI solve reconciliation remains unconfirmed.".into());
    }
    lease::release(entry, &handle).await?;
    if pending(entry) {
        Err("MPI release remains unconfirmed.".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stage_ids_cannot_escape_the_zarr_store() {
        for id in ["run", "run-01", "stage_1.2"] {
            assert!(valid_stage_id(id));
        }
        for id in ["", ".", "..", "../run", "a/b", "a\\b", "a:b", "a\nb"] {
            assert!(!valid_stage_id(id));
        }
        assert!(!valid_stage_id(&"x".repeat(129)));
    }
    #[test]
    fn response_identity_is_bound_to_run_and_frozen_scene() {
        let id = Uuid::new_v4();
        let reply = json!({"schema":SCHEMA,"run_id":id,"scene_sha256":"abc","state":"completed"});
        assert!(check_reply(&reply, id, "abc").is_ok());
        assert!(check_reply(&reply, Uuid::new_v4(), "abc").is_err());
        assert!(check_reply(&reply, id, "def").is_err());
        let rejected = json!({"schema":SCHEMA,"run_id":id,"scene_sha256":"abc","state":"rejected","reason":"model_preflight_failed"});
        assert!(check_reply(&rejected, id, "abc").is_ok());
        let mut bad = reply;
        bad["state"] = json!("ready");
        assert!(check_reply(&bad, id, "abc").is_err());
    }
}
