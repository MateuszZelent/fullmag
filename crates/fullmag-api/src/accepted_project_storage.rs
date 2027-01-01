//! User output publication kept separate from immutable worker receipts/CAS.

use anyhow::{bail, Context, Result};
use fullmag_application::TaskClaim;
use fullmag_ir::{OutputStorageIR, ProblemIR};
use fullmag_runner::project_storage::ProjectStorageLease;
use fullmag_session::SessionStore;
use fullmag_workspace_inspect::manifest::{
    collect_outputs, write_run_manifest, RunManifest, RunSource,
};
use fullmag_workspace::{Actor, ItemKind, Workspace};
use fullmag_workspace_inspect::read_layout;
use fullmag_workspace_inspect::scanner::{describe, store_observed};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

#[path = "microlab_output.rs"]
pub(crate) mod microlab;

pub(crate) struct AcceptedProjectStorage {
    lease: ProjectStorageLease,
    data_root: PathBuf,
    finalized: bool,
    manifest: RunManifest,
    outcome: Option<(&'static str, Option<String>)>,
    /// The user's `workspace.db`, where the finished folder is registered.
    workspace_db: Option<PathBuf>,
}

/// Unit tests never touch the database of the user who runs them.
fn user_workspace_db() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    fullmag_workspace::default_database_path()
        .map_err(|error| tracing::warn!("cannot resolve the user workspace database: {error}"))
        .ok()
}

/// Add the results folder to the user's history, exactly as a scan would.
fn register_result(database: &Path, dir: &Path) -> Result<()> {
    let (workspace, _) = Workspace::open(database)?;
    if workspace.read_only_reason().is_some() {
        bail!("the workspace database belongs to a newer Fullmag and is read-only");
    }
    store_observed(&workspace, &describe(dir, ItemKind::Result), Actor::Web, false)?;
    Ok(())
}

/// `fullmag-run.json` of an accepted project run, as known when its results
/// leaf is reserved. `source.path` stays empty: the accepted run knows the
/// project id and definition revision, not the `.fms` file it was opened from.
/// `requested` is the accepted request; `resolved` is the backend of the
/// accepted plan and the device of the claimed resource lease.
pub(crate) fn accepted_run_manifest(
    snapshot: &fullmag_application::ProjectSnapshot,
    requested: &fullmag_application::RequestedExecution,
    specification_fingerprint: &str,
    claim: &TaskClaim,
    resolved_backend: fullmag_ir::BackendTarget,
) -> RunManifest {
    let mut manifest = RunManifest::new(
        format!("{}-{}", claim.run_id.as_str(), claim.ownership_epoch.value()),
        RunSource {
            kind: "project".into(),
            path: String::new(),
            sha256: Some(snapshot.definition_sha256.clone()),
            project_id: Some(snapshot.project_id.as_str().to_string()),
            revision: Some(snapshot.definition_revision),
        },
        fullmag_build_info::version(),
        fullmag_workspace::now_rfc3339(),
    );
    manifest.requested = serde_json::to_value(requested).unwrap_or(serde_json::Value::Null);
    manifest.resolved = serde_json::json!({
        "backend": resolved_backend,
        "device": claim.lease.kind,
        "precision": requested.precision,
        "mode": requested.mode,
    });
    manifest.launched_by = Some("api".into());
    manifest.run_spec_sha256 = Some(specification_fingerprint.to_string());
    manifest
}

impl AcceptedProjectStorage {
    pub(crate) fn configuration(
        problem: &ProblemIR,
        store: &SessionStore,
        step_id: &str,
    ) -> Result<Option<(OutputStorageIR, PathBuf, PathBuf)>> {
        // Recheck the task boundary in the worker, including rematerialized
        // FEM inputs and legacy scripts which did not specify storage.
        let remote = microlab::configured()?;
        let mut settings: OutputStorageIR = if let Some(root) = &remote {
            root.settings(problem)?
        } else if let Some(value) = problem.problem_meta.runtime_metadata.get("output_storage") {
            serde_json::from_value(value.clone()).context("read accepted project output policy")?
        } else {
            return Ok(None);
        };
        settings
            .validate()
            .map_err(|errors| anyhow::anyhow!(errors.join("; ")))?;
        if settings.existing_output == fullmag_ir::ExistingOutputIR::Continue {
            bail!("existing_output='continue' requires a headless FEM script. Use worker recovery for an accepted run.");
        }
        let expected = match settings.data_format {
            fullmag_ir::OutputDataFormatIR::Zarr => fullmag_ir::AutosaveFormatIR::Zarr,
            fullmag_ir::OutputDataFormatIR::Hdf5 => fullmag_ir::AutosaveFormatIR::Hdf5,
        };
        if problem
            .study
            .sampling()
            .stage_autosave
            .as_ref()
            .is_some_and(|policy| policy.format != expected)
        {
            bail!("accepted stage format conflicts with project output_storage; no solver was launched");
        }
        fullmag_session::repository_path::validate_store_id(step_id)?;
        let source_dir = remote.map(|root| root.output)
            .or_else(|| problem.problem_meta.runtime_metadata
                .get("output_storage_source_dir")
                .and_then(serde_json::Value::as_str)
                .map(PathBuf::from))
            .unwrap_or_else(|| store.root().to_path_buf());
        let requested_base = settings
            .output_dir
            .as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| store.root().join("project-results"));
        let base = if requested_base.is_absolute() {
            requested_base
        } else {
            source_dir.join(requested_base)
        };
        let (base, temp_parent) = fullmag_runner::project_storage::preflight_project_storage(
            &settings,
            &base,
            &source_dir,
        )
        .map_err(anyhow::Error::msg)?;
        settings.temp_dir = Some(temp_parent.to_string_lossy().into_owned());
        Ok(Some((settings, source_dir, base)))
    }

    /// Validate paths/capabilities before reserving the durable worker attempt.
    pub(crate) fn preflight(
        problem: &ProblemIR,
        store: &SessionStore,
        claim: &TaskClaim,
        step_id: &str,
    ) -> Result<()> {
        let Some((mut settings, source_dir, base)) = Self::configuration(problem, store, step_id)?
        else {
            return Ok(());
        };
        let leaf = base.join(claim.run_id.as_str()).join(format!(
            "{step_id}-attempt-{}",
            claim.ownership_epoch.value()
        ));
        settings.output_dir = Some(leaf.to_string_lossy().into_owned());
        fullmag_runner::project_storage::preflight_project_storage(&settings, &leaf, &source_dir)
            .map_err(anyhow::Error::msg)?;
        if settings.existing_output == fullmag_ir::ExistingOutputIR::Error && leaf.exists() {
            bail!(
                "accepted project result location already exists: {}",
                leaf.display()
            );
        }
        Ok(())
    }

    pub(crate) fn preflight_capacity(
        problem: &ProblemIR,
        store: &SessionStore,
        step_id: &str,
        required: u64,
    ) -> Result<()> {
        let (settings, _, output) = Self::configuration(problem, store, step_id)?
            .context("driven response requires canonical project output storage")?;
        let scratch = settings.temp_dir.as_deref().context("project scratch parent missing")?;
        for path in [store.root(), output.as_path(), Path::new(scratch)] {
            let existing = path.ancestors().find(|ancestor| ancestor.is_dir())
                .with_context(|| format!("no existing storage ancestor for {}", path.display()))?;
            let available = fullmag_runtime_control::local_resources::available_storage_bytes(existing)
                .with_context(|| format!("measure storage at {}", existing.display()))?;
            if available < required {
                bail!("driven response needs {required} bytes of storage, but {} has {available} bytes available", existing.display());
            }
        }
        Ok(())
    }

    /// Preflight peak per-filesystem storage for a modal stage with project output
    /// storage: scratch (`temp_dir`), CAS (`store.root()`), and the published
    /// output directory (`ProjectStorageLease::publish_directory`) all coexist
    /// simultaneously before scratch cleanup. The caller evaluates the additional reserve.
    pub(crate) fn modal_storage_demands(
        problem: &ProblemIR,
        store: &SessionStore,
        step_id: &str,
        estimated_generation_bytes: u64,
        estimated_unique_cas_bytes: u64,
    ) -> Result<Vec<(PathBuf, u64)>> {
        let (settings, _, output) = Self::configuration(problem, store, step_id)?
            .context("modal stage requires canonical project output storage")?;
        let scratch = settings
            .temp_dir
            .as_deref()
            .context("project scratch parent missing")?;
        crate::accepted_fem_modal_worker::aggregate_storage_demands_per_fs(
            &[
                (store.root(), estimated_unique_cas_bytes),
                (Path::new(scratch), estimated_generation_bytes),
                (output.as_path(), estimated_generation_bytes),
            ],
            0,
        )
    }

    pub(crate) fn prepare(
        problem: &ProblemIR,
        store: &SessionStore,
        claim: &TaskClaim,
        step_id: &str,
        manifest: RunManifest,
    ) -> Result<Option<Self>> {
        let Some((mut settings, source_dir, base)) = Self::configuration(problem, store, step_id)?
        else {
            return Ok(None);
        };
        // Each accepted run/step owns a new leaf. Reconciliation remains based
        // on the private attempt receipt, never on these user-facing copies.
        fullmag_runner::project_storage::initialize_result_container(&base, settings.data_format)
            .map_err(anyhow::Error::msg)?;
        let run_root = base.join(claim.run_id.as_str());
        fullmag_runner::project_storage::initialize_result_container(
            &run_root,
            settings.data_format,
        )
        .map_err(anyhow::Error::msg)?;
        let leaf = run_root.join(format!(
            "{step_id}-attempt-{}",
            claim.ownership_epoch.value()
        ));
        settings.output_dir = Some(leaf.to_string_lossy().into_owned());
        let run_id = format!(
            "{}-{}",
            claim.run_id.as_str(),
            claim.ownership_epoch.value()
        );
        let lease = ProjectStorageLease::prepare(&settings, &leaf, &source_dir, &run_id)
            .map_err(anyhow::Error::msg)
            .context("reserve accepted project output and scratch")?;
        let data_root = lease.resolved().temp_dir.join("data");
        fs::create_dir(&data_root).context("create owned staging directory for numerical data")?;
        let storage = Self {            lease,
            data_root,
            finalized: false,
            manifest,
            outcome: None,
            workspace_db: user_workspace_db(),
        };
        storage.write_manifest();
        Ok(Some(storage))
    }

    /// Record how the run ended when it is not plain success or failure.
    pub(crate) fn note_outcome(&mut self, status: &'static str, error: Option<String>) {
        self.outcome = Some((status, error));
    }

    /// Best effort, like the script manifest: a failed write is reported and
    /// never changes the outcome. Only the reserved results leaf is written.
    fn write_manifest(&self) {
        let dir = &self.lease.resolved().output_dir;
        if let Err(error) = write_run_manifest(dir, &self.manifest) {
            tracing::warn!("could not write the run manifest in {}: {error}", dir.display());
        }
    }

    fn write_final_manifest(&mut self, status: &str, error: Option<String>) {
        let dir = self.lease.resolved().output_dir.clone();
        self.manifest.status = status.to_string();
        self.manifest.error = error;
        self.manifest.finished_at = Some(fullmag_workspace::now_rfc3339());
        self.manifest.stages = read_layout(&dir).stages;
        self.manifest.outputs = collect_outputs(&dir);
        self.write_manifest();
        // The history entry follows the manifest it is read from. It is best
        // effort: the results are already saved and the outcome is decided.
        if let Some(database) = &self.workspace_db {
            if let Err(error) = register_result(database, &dir) {
                tracing::warn!("could not add {} to the run history: {error}", dir.display());
            }
        }
    }

    pub(crate) fn data_root(&self) -> &Path {
        &self.data_root
    }

    pub(crate) fn resolved(&self) -> &fullmag_runner::project_storage::ResolvedOutputStorage {
        self.lease.resolved()
    }

    /// The runner has joined its artifact writer before returning. Publish
    /// finalized data and retain immutable attempt receipts in their store.
    pub(crate) fn finish(&mut self, success: bool, attempt_dir: &Path) -> Result<()> {
        if self.finalized {
            return Ok(());
        }
        let publication = if success {
            (|| {
                let descriptor = serde_json::json!({
                    "schema": "fullmag.accepted_project_output.v1",
                    "resolved_output_storage": self.resolved(),
                    "attempt_receipt_directory": attempt_dir,
                });
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(self.data_root.join("run.json"))?;
                file.write_all(&serde_json::to_vec_pretty(&descriptor)?)?;
                file.sync_all()?;
                // Current workers keep the state at the attempt root. Also
                // accept nested receipts, publishing just one field to solver/.
                let name = crate::accepted_study_worker::RUNNER_FINAL_STATE_FILE;
                let nested = Path::new("solver").join(name);
                for source in [Path::new(name), nested.as_path()] {
                    match fs::symlink_metadata(attempt_dir.join(source)) {
                        Ok(meta) if meta.is_file() => {}
                        Ok(_) => bail!("expected a regular final magnetization file"),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(err) => return Err(err.into()),
                    }
                    let solver = self.data_root.join("solver");
                    fs::create_dir(&solver)?;
                    fullmag_runner::project_storage::copy_owned_artifact(
                        attempt_dir,
                        source,
                        &solver.join(name),
                    )
                    .map_err(anyhow::Error::msg)?;
                    break;
                }
                self.lease
                    .publish_directory(&self.data_root)
                    .map_err(anyhow::Error::msg)
            })()
        } else {
            Ok(())
        };
        let finished = self
            .lease
            .finish(success && publication.is_ok())
            .map_err(anyhow::Error::msg)
            .context("finalize accepted project temporary storage");
        self.finalized = true;
        let (status, error) = match (&self.outcome, &publication) {
            (Some((status, error)), _) => (*status, error.clone()),
            (None, Err(error)) => ("failed", Some(error.to_string())),
            (None, Ok(())) if success => ("completed", None),
            (None, Ok(())) => ("failed", None),
        };
        self.write_final_manifest(status, error);
        finished?;
        publication.context("publish accepted project numerical data")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fullmag_application::{
        AttemptId, LeaseToken, OwnershipEpoch, ProjectId, ProjectSnapshot, RequestedExecution,
        ResourceBudget, ResourceKind, ResourceLease, RunId, TaskId,
    };
    use fullmag_workspace_inspect::manifest::read_run_manifest;

    fn claim(kind: ResourceKind) -> TaskClaim {
        TaskClaim {
            run_id: RunId::parse("run-test").unwrap(),
            task_id: TaskId::parse("task-test").unwrap(),
            attempt_id: AttemptId::parse("attempt-test").unwrap(),
            ownership_epoch: OwnershipEpoch::new(2).unwrap(),
            lease: ResourceLease {
                resource_id: "res-test".into(),
                kind,
                budget: ResourceBudget {
                    cpu_millis: 1000,
                    memory_bytes: 1 << 20,
                    gpu_memory_bytes: 0,
                    storage_bytes: 1 << 20,
                },
                lease_token: LeaseToken::parse("lease-test").unwrap(),
                heartbeat_sequence: 1,
            },
        }
    }

    fn manifest() -> RunManifest {
        let snapshot = ProjectSnapshot {
            project_id: ProjectId::parse("project-0123456789abcdef").unwrap(),
            definition_revision: 7,
            definition_sha256: "ab".repeat(32),
        };
        let requested = RequestedExecution {
            backend: "auto".into(),
            device: "auto".into(),
            precision: "double".into(),
            mode: "strict".into(),
            minimum_resources: None,
        };
        accepted_run_manifest(
            &snapshot,
            &requested,
            &"cd".repeat(32),
            &claim(ResourceKind::Cpu),
            fullmag_ir::BackendTarget::Fdm,
        )
    }

    fn reserve(root: &Path) -> (AcceptedProjectStorage, PathBuf) {
        let settings = OutputStorageIR::default();
        let (mut settings, temp_parent) = {
            let (_, temp_parent) = fullmag_runner::project_storage::preflight_project_storage(
                &settings,
                &root.join("results"),
                root,
            )
            .unwrap();
            (settings, temp_parent)
        };
        settings.temp_dir = Some(temp_parent.to_string_lossy().into_owned());
        let base = root.join("results");
        fullmag_runner::project_storage::initialize_result_container(&base, settings.data_format)
            .unwrap();
        let leaf = base.join("run-test").join("step-attempt-2");
        fullmag_runner::project_storage::initialize_result_container(
            leaf.parent().unwrap(),
            settings.data_format,
        )
        .unwrap();
        settings.output_dir = Some(leaf.to_string_lossy().into_owned());
        let lease = ProjectStorageLease::prepare(&settings, &leaf, root, "run-test-2").unwrap();
        let data_root = lease.resolved().temp_dir.join("data");
        fs::create_dir(&data_root).unwrap();
        let storage = AcceptedProjectStorage {
            lease,
            data_root,
            finalized: false,
            manifest: manifest(),
            outcome: None,
            workspace_db: Some(root.join("user/workspace.db")),
        };
        storage.write_manifest();
        (storage, leaf)
    }

    #[test]
    fn microlab_applied_script_publishes_to_the_attempt_and_keeps_private_state() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let data = base.join("project");
        let output = data.join("tasks/12/123");
        let attempt = base.join("state/attempt");
        fs::create_dir_all(&output).unwrap();
        fs::create_dir_all(attempt.join("solver")).unwrap();
        fs::write(attempt.join("solver/m_final.json"), b"{}").unwrap();
        let store = SessionStore::open(base.join("state/session-store")).unwrap();
        let mut problem = ProblemIR::bootstrap_example();
        let root = microlab::OutputRoot::new("remote-controlled", data, output.clone()).unwrap();
        root.bind(&mut problem).unwrap();
        let mut storage = AcceptedProjectStorage::prepare(
            &problem, &store, &claim(ResourceKind::Cpu), "step", manifest()
        ).unwrap().unwrap();
        let leaf = output.join("results.zarr/run-test/step-attempt-2");
        assert_eq!(read_run_manifest(&leaf).unwrap().unwrap().status, "running");
        storage.finish(true, &attempt).unwrap();
        let complete = read_run_manifest(&leaf).unwrap().unwrap();
        assert_eq!(complete.status, "completed");
        assert_eq!(complete.run_id, "run-test-2");
        assert!(leaf.join("run.json").is_file());
        assert_eq!(fs::read(leaf.join("solver/m_final.json")).unwrap(), b"{}");
        assert!(attempt.join("solver/m_final.json").is_file());
    }

    #[test]
    fn publishes_the_runner_final_state_without_copying_private_receipts() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, leaf) = reserve(dir.path());
        let attempt = dir.path().join("attempt");
        fs::create_dir_all(attempt.join("solver")).unwrap();
        let source = attempt.join(crate::accepted_study_worker::RUNNER_FINAL_STATE_FILE);
        fs::write(&source, b"actual state").unwrap();
        fs::write(attempt.join("solver/private.json"), b"private").unwrap();
        storage.finish(true, &attempt).unwrap();
        assert_eq!(fs::read(leaf.join("solver/m_final.json")).unwrap(), b"actual state");
        assert_eq!(fs::read(source).unwrap(), b"actual state");
        assert!(!leaf.join("solver/private.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn final_state_link_cannot_publish_an_unrelated_file() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, leaf) = reserve(dir.path());
        let attempt = dir.path().join("attempt");
        fs::create_dir(&attempt).unwrap();
        let outside = dir.path().join("private.json");
        fs::write(&outside, b"private").unwrap();
        std::os::unix::fs::symlink(outside, attempt.join("m_final.json")).unwrap();
        assert!(storage.finish(true, &attempt).is_err());
        assert!(!leaf.join("solver/m_final.json").exists());
        assert_eq!(read_run_manifest(&leaf).unwrap().unwrap().status, "failed");
    }

    #[test]
    fn the_manifest_links_a_project_run_by_id_and_revision() {
        let manifest = manifest();
        assert_eq!(manifest.schema, "fullmag.run_manifest.v1");
        assert_eq!(manifest.run_id, "run-test-2");
        assert_eq!(manifest.source.kind, "project");
        assert_eq!(manifest.source.path, "");
        assert_eq!(
            manifest.source.project_id.as_deref(),
            Some("project-0123456789abcdef")
        );
        assert_eq!(manifest.source.revision, Some(7));
        assert_eq!(manifest.source.sha256, Some("ab".repeat(32)));
        assert_eq!(manifest.run_spec_sha256, Some("cd".repeat(32)));
        // Requested stays what was asked; resolved is what the plan and lease say.
        assert_eq!(manifest.requested["device"], "auto");
        assert_eq!(manifest.resolved["device"], "cpu");
        assert_eq!(manifest.resolved["backend"], "fdm");
        assert_eq!(manifest.launched_by.as_deref(), Some("api"));
        assert_eq!(manifest.status, "running");
    }

    #[test]
    fn the_leaf_gets_running_then_completed_and_nothing_outside_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, leaf) = reserve(dir.path());
        let running = read_run_manifest(&leaf).unwrap().unwrap();
        assert_eq!(running.status, "running");
        assert_eq!(running.finished_at, None);

        let attempt = dir.path().join("attempt");
        fs::create_dir(&attempt).unwrap();
        storage.finish(true, &attempt).unwrap();
        let done = read_run_manifest(&leaf).unwrap().unwrap();
        assert_eq!(done.status, "completed");
        assert!(done.finished_at.is_some());
        assert!(done.outputs.iter().any(|o| o.path == "output-storage.json"));
        assert_eq!(done.source.revision, Some(7));
        // The manifest and published data live in the leaf only.
        assert!(!dir.path().join("results").join(RUN_MANIFEST_NAME).exists());
        assert!(!dir
            .path()
            .join("results")
            .join("run-test")
            .join(RUN_MANIFEST_NAME)
            .exists());
    }

    fn registered(root: &Path) -> Vec<fullmag_workspace::Item> {
        let (workspace, _) = Workspace::open(root.join("user/workspace.db")).unwrap();
        workspace
            .list(&fullmag_workspace::Query {
                kind: Some(ItemKind::Result),
                ..Default::default()
            })
            .unwrap()
    }

    #[test]
    fn a_finished_run_is_registered_once_in_the_user_workspace() {
        for (success, status) in [(true, "completed"), (false, "failed")] {
            let dir = tempfile::tempdir().unwrap();
            let (mut storage, leaf) = reserve(dir.path());
            let attempt = dir.path().join("attempt");
            fs::create_dir(&attempt).unwrap();
            storage.finish(success, &attempt).unwrap();
            storage.finish(success, &attempt).unwrap();
            let items = registered(dir.path());
            assert_eq!(items.len(), 1);
            assert_eq!(
                fs::canonicalize(&items[0].path).unwrap(),
                fs::canonicalize(&leaf).unwrap()
            );
            assert_eq!(items[0].meta["status"], status);
            assert_eq!(items[0].meta["run_id"], "run-test-2");
            assert_eq!(items[0].meta["source"]["project_id"], "project-0123456789abcdef");
        }
    }

    #[test]
    fn an_unusable_history_never_changes_the_run_outcome() {
        let dir = tempfile::tempdir().unwrap();
        let (mut storage, leaf) = reserve(dir.path());
        let attempt = dir.path().join("attempt");
        fs::create_dir(&attempt).unwrap();
        // A file where the database folder should be.
        fs::write(dir.path().join("user"), b"").unwrap();
        storage.finish(true, &attempt).unwrap();
        assert_eq!(read_run_manifest(&leaf).unwrap().unwrap().status, "completed");
    }

    const RUN_MANIFEST_NAME: &str = fullmag_workspace_inspect::manifest::RUN_MANIFEST_FILE;

    #[test]
    fn a_failed_or_cancelled_run_is_never_left_running() {
        for (outcome, expected) in [
            (None, "failed"),
            (Some(("cancelled", None)), "cancelled"),
            (Some(("failed", Some("solver stopped".to_string()))), "failed"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut storage, leaf) = reserve(dir.path());
            if let Some((status, error)) = outcome.clone() {
                storage.note_outcome(status, error);
            }
            storage.finish(false, dir.path()).unwrap();
            let done = read_run_manifest(&leaf).unwrap().unwrap();
            assert_eq!(done.status, expected);
            if let Some((_, Some(error))) = outcome {
                assert_eq!(done.error.as_deref(), Some(error.as_str()));
            }
        }
    }
}
