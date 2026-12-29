//! Typed reachability traversal for session storage and portable archives.
//!
//! A checkpoint descriptor is only a root.  The descriptor, its common state,
//! and every tensor chunk are part of the same object graph.  Keeping this
//! traversal here gives garbage collection, export, and restore the same
//! interpretation of that graph.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fullmag_quantities::SolutionSet;

use crate::accepted_provenance::AcceptedProvenanceManifest;
use crate::archive_document::{ArchiveDocuments, ArchiveFileSnapshot};
use crate::typed_documents::LiveSnapshotArtifactReferences;
use crate::types::{
    ArtifactIndex, BackendStatePayload, CommonSolverState, FieldRole,
    FmsAcceptedStagePreparationReceipt, FmsArtifactCatalog, FmsBatchExpansionProgress,
    FmsBatchIntent, FmsCheckpoint, FmsCoordinatorJournalDirection, FmsExportProfile,
    FmsPreparationProcessExitReceipt, FmsPreparationProcessLaunch, FmsPreparationReceipt,
    FmsPreparationResourceLease, FmsPreparationResourcePool, FmsPreparationRetryDecision,
    FmsResourceLease, FmsRetryDecision, FmsRunCatalog, FmsRunIntent, FmsRunManifest,
    FmsSchedulerPoolCheckpoint, FmsSchedulerResourcePool, FmsSchedulerRunSource,
    FmsSessionManifest, FmsTaskAdmissionRecord, FmsTaskPreparationReceipt,
    FmsTaskPreparedObservation,
    FmsWorkerProcessExitReceipt, FmsWorkspaceManifest, TensorDescriptor,
};

/// The same claim-scoped continuity rules apply to stores and portable archives.
pub(crate) fn validate_journal_streams(
    entries: &[crate::types::FmsCoordinatorJournalEntry],
) -> Result<()> {
    let mut streams = HashMap::new();
    for entry in entries {
        entry.validate()?;
        streams
            .entry((
                &entry.run_id,
                &entry.task_id,
                &entry.attempt_id,
                entry.ownership_epoch,
                entry.direction.as_str(),
            ))
            .or_insert_with(Vec::new)
            .push(entry);
    }
    for entries in streams.values_mut() {
        entries.sort_unstable_by_key(|entry| entry.sequence);
        let token = &entries[0].lease_token;
        let mut terminal = false;
        for (index, entry) in entries.iter().enumerate() {
            if entry.sequence != index as u64 + 1 {
                bail!("coordinator journal sequence is not contiguous within task attempt");
            }
            if &entry.lease_token != token {
                bail!("coordinator journal lease token changed within task attempt");
            }
            if terminal {
                bail!("coordinator journal contains entries after terminal event");
            }
            terminal = entry.terminal;
        }
    }
    Ok(())
}

/// The consumer of a reachability report.
///
/// The modes intentionally share the same graph walk.  They only differ in
/// what a missing referenced payload means: GC must fail closed, while an
/// archive inspection may report a downgradeable incomplete payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReachabilityMode {
    Gc,
    Export,
    Restore,
}

/// Result of traversing the persisted session graph.
#[derive(Debug, Clone, Default)]
pub struct ReachabilityReport {
    /// Validated SHA-256 object identifiers required by the graph.
    pub object_refs: HashSet<String>,
    /// Normalized store/archive-relative documents required by the graph.
    pub file_refs: HashSet<String>,
    /// Non-fatal missing payload diagnostics.  `complete == false` means the
    /// graph cannot be advertised as solved or resumable.
    pub warnings: Vec<String>,
    pub complete: bool,
    /// True when incompleteness comes only from the two known project
    /// documents whose object references are intentionally opaque today.
    pub opaque_project_documents_only: bool,
    /// Monotonic safety bit for missing payloads and unknown references.
    /// Once set, the report cannot become visualization-safe again.
    pub has_blocking_incompleteness: bool,
    /// Number of checkpoints and material primary/restart payloads proved by
    /// the walk.  These counters let archive inspection downgrade honestly
    /// instead of treating a descriptor-only checkpoint as resumable.
    pub checkpoint_count: usize,
    pub primary_payload_count: usize,
    pub restart_payload_count: usize,
    /// Per-checkpoint payload proof keyed by its normalized checkpoint path.
    pub checkpoint_status: HashMap<String, CheckpointPayloadStatus>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CheckpointPayloadStatus {
    pub primary: bool,
    pub restart: bool,
}

impl ReachabilityReport {
    fn new() -> Self {
        Self {
            complete: true,
            ..Self::default()
        }
    }

    fn missing(&mut self, message: impl Into<String>) -> Result<()> {
        let message = message.into();
        self.complete = false;
        self.has_blocking_incompleteness = true;
        self.opaque_project_documents_only = false;
        self.warnings.push(message.clone());
        Ok(())
    }

    fn mark_blocking_incomplete(&mut self, message: impl Into<String>) {
        self.complete = false;
        self.has_blocking_incompleteness = true;
        self.opaque_project_documents_only = false;
        self.warnings.push(message.into());
    }

    fn mark_opaque_project_document(&mut self, message: impl Into<String>) {
        self.complete = false;
        if !self.has_blocking_incompleteness {
            self.opaque_project_documents_only = true;
        }
        self.warnings.push(message.into());
    }

    fn conservative(&mut self, message: impl Into<String>) {
        self.mark_blocking_incomplete(message);
    }

    /// Refuse to publish a graph which is missing a required payload.
    pub fn require_complete(&self) -> Result<()> {
        if self.complete {
            return Ok(());
        }
        bail!(
            "incomplete session object graph: {}",
            self.warnings.join("; ")
        )
    }

    /// Allow only the known opaque project documents during a read-only
    /// visualization import. Missing files, checkpoint payloads, and unknown
    /// references remain fail-closed.
    pub fn require_visualization_safe(&self) -> Result<()> {
        if self.complete
            || (self.opaque_project_documents_only && !self.has_blocking_incompleteness)
        {
            return Ok(());
        }
        bail!(
            "incomplete session object graph: {}",
            self.warnings.join("; ")
        )
    }
}

/// Validate and normalize a CAS object identifier.
pub fn validate_object_ref(value: &str) -> Result<()> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        bail!("invalid CAS object reference `{value}`")
    }
    Ok(())
}

/// Validate a repository/archive-relative document reference.
pub fn validate_file_ref(value: &str) -> Result<()> {
    crate::repository_path::validate_relative_path(value)
        .with_context(|| format!("unsafe session document reference `{value}`"))
}

fn register_materialized_dataset_revision(
    revisions: &mut BTreeSet<(String, u64)>,
    manifest: &crate::materialized_dataset::MaterializedDatasetManifest,
) -> Result<()> {
    let key = (
        manifest.dataset.dataset_id.clone(),
        manifest.dataset.revision,
    );
    if !revisions.insert(key) {
        bail!("materialized dataset revision is duplicated in the containing SolutionSet");
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunPathKind {
    KnownRecord,
    OpaqueArtifact,
    Unknown,
}

const KNOWN_RUN_RECORDS: &[&str] = &[
    "run_manifest.json",
    "run_intent.json",
    "start_release.json",
    "run_catalog.json",
    "artifact_catalog.json",
    "preparation_receipt.json",
];

const KNOWN_CHECKPOINT_RECORDS: &[&str] = &[
    "checkpoint.json",
    "common_state.json",
    "backend_state.json",
    "integrator_state.json",
    "rng_state.json",
];

fn is_json_record_name(value: &str) -> bool {
    value
        .strip_suffix(".json")
        .filter(|stem| !stem.is_empty())
        .is_some_and(|stem| validate_component(stem).is_ok())
}

/// Classify a file below `runs/` before any typed parser sees it.  This is
/// intentionally shared by the directory and archive walkers: adding a new
/// producer record requires an explicit namespace entry here before GC/export
/// may claim a complete graph.
fn classify_run_path(relative: &str) -> Result<RunPathKind> {
    let Some(rest) = relative.strip_prefix("runs/") else {
        bail!("run namespace path does not start with `runs/`: `{relative}`")
    };
    let Some((run_id, tail)) = rest.split_once('/') else {
        validate_component(rest)
            .with_context(|| format!("invalid run namespace identity in `{relative}`"))?;
        bail!("reserved run namespace container must be a directory: `{relative}`")
    };
    validate_component(run_id)
        .with_context(|| format!("invalid run namespace identity in `{relative}`"))?;

    let parts = tail.split('/').collect::<Vec<_>>();
    if is_reserved_run_container(&parts) {
        bail!("reserved run namespace container must be a directory: `{relative}`")
    }
    if tail == "artifacts" || tail.starts_with("artifacts/") {
        return Ok(RunPathKind::OpaqueArtifact);
    }

    let kind = if parts.len() == 1 && KNOWN_RUN_RECORDS.contains(&parts[0]) {
        RunPathKind::KnownRecord
    } else if parts.len() == 3
        && parts[0] == "checkpoints"
        && !parts[1].is_empty()
        && validate_component(parts[1]).is_ok()
        && KNOWN_CHECKPOINT_RECORDS.contains(&parts[2])
    {
        RunPathKind::KnownRecord
    } else if parts.len() == 2
        && matches!(
            parts[0],
            "task_preparation_receipts"
                | "task_prepared_observations"
                | "accepted_stage_preparation_receipts"
                | "worker_inbox"
                | "retry_decisions"
                | "preparation_retry_decisions"
                | "worker_process_exit_receipts"
                | "preparation_process_exit_receipts"
                | "preparation_process_launches"
                | "task_cancellation_intents"
        )
        && is_json_record_name(parts[1])
    {
        RunPathKind::KnownRecord
    } else if parts.len() == 3
        && matches!(parts[0], "resource_leases" | "preparation_resource_leases")
        && !parts[1].is_empty()
        && validate_component(parts[1]).is_ok()
        && is_json_record_name(parts[2])
    {
        RunPathKind::KnownRecord
    } else if parts.len() == 3
        && parts[0] == "task_admissions"
        && !parts[1].is_empty()
        && validate_component(parts[1]).is_ok()
        && is_json_record_name(parts[2])
    {
        RunPathKind::KnownRecord
    } else if parts.len() == 3
        && parts[0] == "coordinator_journal"
        && matches!(parts[1], "command" | "event")
        && is_json_record_name(parts[2])
    {
        RunPathKind::KnownRecord
    } else {
        RunPathKind::Unknown
    };
    Ok(kind)
}

fn is_reserved_run_container(parts: &[&str]) -> bool {
    match parts {
        [name]
            if matches!(
                *name,
                "artifacts"
                    | "checkpoints"
                    | "worker_inbox"
                    | "task_preparation_receipts"
                    | "task_prepared_observations"
                    | "accepted_stage_preparation_receipts"
                    | "retry_decisions"
                    | "preparation_retry_decisions"
                    | "worker_process_exit_receipts"
                    | "preparation_process_exit_receipts"
                    | "preparation_process_launches"
                    | "resource_leases"
                    | "preparation_resource_leases"
                    | "task_admissions"
                    | "task_cancellation_intents"
                    | "coordinator_journal"
            ) =>
        {
            true
        }
        [container, _]
            if matches!(
                *container,
                "checkpoints"
                    | "resource_leases"
                    | "preparation_resource_leases"
                    | "task_admissions"
                    | "coordinator_journal"
            ) =>
        {
            true
        }
        _ => false,
    }
}

/// Walk a directory-backed session store.
///
/// The walker is deliberately conservative.  A malformed recognized root is
/// an error; a missing payload is represented as an incomplete report for
/// archive inspection and export, but GC receives an error and therefore
/// cannot sweep on an uncertain mark set.
pub fn walk_store_root(root: &Path, mode: ReachabilityMode) -> Result<ReachabilityReport> {
    let root = fs::canonicalize(root)
        .with_context(|| format!("canonicalizing session store {}", root.display()))?;
    let mut walker = StoreWalker {
        root,
        mode,
        report: ReachabilityReport::new(),
        seen_files: HashSet::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_store()
}

/// Walk the documents already read from a portable `.fms` archive.
///
/// This function is also used by `preflight_fms`, before any destination store
/// is opened or mutated.  It accepts the archive's exact bytes so export and
/// restore do not develop a second, descriptor-only interpretation.
pub fn walk_archive_documents(
    documents: &HashMap<String, Vec<u8>>,
    mode: ReachabilityMode,
) -> Result<ReachabilityReport> {
    let mut walker = ArchiveWalker {
        documents: ArchiveDocuments::Memory(documents),
        cas_root: None,
        mode,
        report: ReachabilityReport::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_archive()
}

/// Traverse a metadata-only export inventory with lazy typed document reads.
pub(crate) fn walk_export_file_documents(
    documents: &HashMap<String, ArchiveFileSnapshot>,
    root: &Path,
) -> Result<ReachabilityReport> {
    if documents.keys().any(|name| name.starts_with("objects/")) {
        bail!("file-backed export documents cannot shadow CAS objects");
    }
    let root = fs::canonicalize(root)?;
    let mut walker = ArchiveWalker {
        documents: ArchiveDocuments::Files {
            snapshots: documents,
            root: &root,
        },
        cas_root: Some(&root),
        mode: ReachabilityMode::Export,
        report: ReachabilityReport::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_archive()
}

/// Export planning reads project documents separately from the run-file
/// inventory. Overlay the already-read project documents so live snapshot
/// artifact refs receive the same graph validation without materializing run
/// payloads in memory.
pub(crate) fn walk_export_file_documents_with_project(
    documents: &HashMap<String, ArchiveFileSnapshot>,
    root: &Path,
    inline_project_documents: &HashMap<String, &[u8]>,
) -> Result<ReachabilityReport> {
    for name in inline_project_documents.keys() {
        validate_file_ref(name)
            .with_context(|| format!("invalid inline project document `{name}`"))?;
        if !name.starts_with("project/") || name.starts_with("objects/") {
            bail!("inline export overlay accepts only project documents: `{name}`");
        }
        if documents.contains_key(name) {
            bail!("inline project document shadows file inventory entry `{name}`");
        }
    }
    let root = fs::canonicalize(root)?;
    let mut walker = ArchiveWalker {
        documents: ArchiveDocuments::FilesWithInline {
            snapshots: documents,
            root: &root,
            inline: inline_project_documents,
        },
        cas_root: Some(&root),
        mode: ReachabilityMode::Export,
        report: ReachabilityReport::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_archive()
}
/// Traverse a decoded import inventory using the same typed restore graph.
pub(crate) fn walk_import_file_documents(
    documents: &HashMap<String, ArchiveFileSnapshot>,
    root: &Path,
) -> Result<ReachabilityReport> {
    let root = fs::canonicalize(root)?;
    let mut walker = ArchiveWalker {
        documents: ArchiveDocuments::Files {
            snapshots: documents,
            root: &root,
        },
        cas_root: Some(&root),
        mode: ReachabilityMode::Restore,
        report: ReachabilityReport::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_archive()
}

/// Validate one checkpoint graph before its checkpoint commit marker is
/// published.  The checkpoint JSON itself may not exist yet; all referenced
/// common state and CAS payloads must already be present and intact.
pub fn walk_checkpoint(root: &Path, checkpoint: &FmsCheckpoint) -> Result<ReachabilityReport> {
    let root = fs::canonicalize(root)
        .with_context(|| format!("canonicalizing session store {}", root.display()))?;
    validate_component(&checkpoint.run_id)?;
    validate_component(&checkpoint.checkpoint_id)?;
    let relative = format!(
        "runs/{}/checkpoints/{}/checkpoint.json",
        checkpoint.run_id, checkpoint.checkpoint_id
    );
    let mut walker = StoreWalker {
        root,
        mode: ReachabilityMode::Restore,
        report: ReachabilityReport::new(),
        seen_files: HashSet::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_checkpoint_value(checkpoint, &relative)?;
    walker.report.require_complete()?;
    Ok(walker.report)
}

/// Validate one committed artifact catalog and return all reachable CAS
/// object references (including transitive `modal_eigen_manifest@v2` members).
pub(crate) fn walk_store_artifact_catalog(root: &Path, run_id: &str) -> Result<ReachabilityReport> {
    let root = fs::canonicalize(root)
        .with_context(|| format!("canonicalizing session store {}", root.display()))?;
    validate_component(run_id)?;
    let catalog_path = root.join("runs").join(run_id).join("artifact_catalog.json");
    let mut walker = StoreWalker {
        root,
        mode: ReachabilityMode::Restore,
        report: ReachabilityReport::new(),
        seen_files: HashSet::new(),
        seen_checkpoints: HashSet::new(),
        tensor_descriptor_cache: None,
        namespace_files: HashSet::new(),
        unclassified_paths: HashSet::new(),
    };
    walker.walk_artifact_catalog_file(&catalog_path, run_id)?;
    walker.report.require_complete()?;
    Ok(walker.report)
}

struct StoreWalker {
    root: PathBuf,
    mode: ReachabilityMode,
    report: ReachabilityReport,
    seen_files: HashSet<String>,
    seen_checkpoints: HashSet<String>,
    tensor_descriptor_cache: Option<(String, TensorDescriptor)>,
    namespace_files: HashSet<String>,
    unclassified_paths: HashSet<String>,
}

impl StoreWalker {
    fn missing(&mut self, message: impl Into<String>) -> Result<()> {
        self.report.missing(message)
    }

    fn walk_store(&mut self) -> Result<ReachabilityReport> {
        self.validate_top_level()?;
        self.walk_current_pointer()?;
        self.walk_sessions_dir()?;
        self.walk_recovery_dir()?;
        self.walk_scheduler_pools_dir()?;
        self.walk_live_command_journals_dir()?;
        self.walk_batches_dir()?;
        self.walk_runs_dir()?;
        self.walk_store_equilibrium_inventory_refs()?;
        self.walk_solutions_dir()?;
        self.walk_objects_dir()?;
        self.finalize_run_namespace_coverage();

        if matches!(self.mode, ReachabilityMode::Gc) && !self.report.complete {
            self.report.require_complete()?;
        }
        Ok(std::mem::take(&mut self.report))
    }

    fn validate_top_level(&mut self) -> Result<()> {
        if !self.root.is_dir() {
            bail!(
                "session store root is not a directory: {}",
                self.root.display()
            )
        }
        for entry in read_directory(&self.root)? {
            if entry.file_type()?.is_symlink() {
                bail!("symlink at session store root: {}", entry.path().display())
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            match name.as_str() {
                "CURRENT" | "LOCK" | "WRITER.lock" | "WRITER.owner.json" => {
                    if !entry.file_type()?.is_file() {
                        bail!("session control entry `{name}` is not a file")
                    }
                }
                "manifests"
                | "batches"
                | "runs"
                | "scheduler_pools"
                | "live_command_journals"
                | "recovery"
                | "solutions"
                | "objects" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session root `{name}` is not a directory")
                    }
                }
                "manifest" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session manifest root is not a directory")
                    }
                    self.walk_manifest_namespace(&entry.path())?;
                }
                // Native service ownership and logs contain no scientific CAS refs.
                // They are neither archive roots nor GC sweep candidates.
                "runtime-services"
                | "compute"
                | "supervisor-slots"
                | "worker-exit-observations" => {
                    reject_link_chain(&self.root, &name)?;
                    if !entry.file_type()?.is_dir() {
                        bail!("runtime service operational root `{name}` is not a directory");
                    }
                }
                // These are writer-owned transient namespaces.  They are not
                // roots and are never swept by this graph walk.
                "temp" | "staging" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session transient root `{name}` is not a directory")
                    }
                }
                // Project/import documents are retained as files.  Their
                // future typed refs must be added to this walker before they
                // can be used as CAS roots; GC therefore marks the graph
                // incomplete when they exist.
                "project" | "imports" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session document root `{name}` is not a directory")
                    }
                    if name == "project" {
                        self.walk_project_namespace(&entry.path())?;
                    } else {
                        self.walk_arbitrary_files(&entry.path(), &name)?;
                        self.report.mark_blocking_incomplete(format!(
                            "untyped session document root `{name}` requires conservative GC"
                        ));
                    }
                }
                _ => bail!("unknown session store root `{name}`"),
            }
        }
        Ok(())
    }

    fn walk_store_equilibrium_inventory_refs(&mut self) -> Result<()> {
        let snapshot = self.root.join("project/current_live_snapshot.json");
        if !snapshot.exists() { return Ok(()); }
        let data = self.read_file(&snapshot, "project/current_live_snapshot.json")?;
        if crate::typed_documents::inspect_live_snapshot(&data).object_refs.is_err() { return Ok(()); }
        let references = crate::typed_documents::equilibrium_artifact_inventory_refs(&data).map_err(anyhow::Error::msg)?;
        for reference in references {
            let fullmag_ir::EquilibriumReferenceIR::Artifact { asset_id, .. } = &reference else { continue; };
            let tail = format!("/artifacts/antenna/accepted_equilibria/{asset_id}/manifest.v1.json");
            let matches = self.namespace_files.iter().filter(|path| path.ends_with(&tail)).cloned().collect::<Vec<_>>();
            if matches.len() != 1 { bail!("equilibrium ArtifactRef requires exactly one owned manifest in canonical inventory"); }
            let relative = &matches[0];
            let path = crate::repository_path::checked_path(&self.root, relative)?;
            let manifest = self.read_file(&path, relative)?;
            let inputs = crate::typed_documents::equilibrium_owned_inputs(&manifest, &reference, relative).map_err(anyhow::Error::msg)?;
            let parent = relative.strip_suffix("manifest.v1.json").context("equilibrium manifest path")?;
            for (name, digest, count) in inputs {
                let relative = format!("{parent}{name}");
                let path = crate::repository_path::checked_path(&self.root, &relative)?;
                let (actual_digest, actual_count) = crate::cas::file_content_identity(&path)?;
                if actual_digest != digest || actual_count != count { bail!("equilibrium owned payload inventory mismatch"); }
                self.report.file_refs.insert(relative);
            }
            self.report.file_refs.insert(matches[0].clone());
        }
        for (reference, port) in crate::typed_documents::antenna_source_inventory_refs(&data).map_err(anyhow::Error::msg)? {
            let revision_tail = format!("/artifacts/antenna/field_solutions/{}/{}/manifest.v1.json", reference.output_id, reference.asset_id);
            let legacy_tail = format!("/artifacts/antenna/field_solutions/{}/manifest.v1.json", reference.output_id);
            let candidates = self.namespace_files.iter().filter(|path| path.ends_with(&revision_tail) || path.ends_with(&legacy_tail)).cloned().collect::<Vec<_>>();
            let mut matches = Vec::new();
            for relative in candidates {
                let path = crate::repository_path::checked_path(&self.root, &relative)?;
                if fs::metadata(&path)?.len() > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES { bail!("antenna basis manifest exceeds metadata budget"); }
                let manifest = self.read_file(&path, &relative)?;
                if crate::typed_documents::antenna_source_matches_reference(&manifest, &reference).map_err(anyhow::Error::msg)? {
                    matches.push((relative, manifest));
                }
            }
            if matches.len() != 1 { bail!("antenna solution ArtifactRef requires exactly one owned basis manifest"); }
            let (relative, manifest) = &matches[0];
            let inputs = crate::typed_documents::antenna_source_owned_inputs(&manifest, &reference, port.as_deref()).map_err(anyhow::Error::msg)?;
            let parent = relative.strip_suffix("manifest.v1.json").context("antenna basis manifest path")?;
            for (name, digest, count) in inputs {
                let relative = format!("{parent}{name}");
                let path = crate::repository_path::checked_path(&self.root, &relative)?;
                let (actual_digest, actual_count) = crate::cas::file_content_identity(&path)?;
                if actual_digest != digest || actual_count != count { bail!("antenna source owned payload inventory mismatch"); }
                self.report.file_refs.insert(relative);
            }
            self.report.file_refs.insert(relative.clone());
        }
        Ok(())
    }

    fn walk_manifest_namespace(&mut self, directory: &Path) -> Result<()> {
        for entry in read_directory(directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!(
                    "unsupported session manifest entry `{}`",
                    entry.path().display()
                )
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("manifest/{name}");
            let data = self.read_file(&entry.path(), &relative)?;
            match name.as_str() {
                "session.json" => {
                    let session: FmsSessionManifest = parse_json(&data, &relative)?;
                    validate_session(&session, &relative)?;
                    self.walk_session_roots(&session)?;
                }
                "workspace.json" => {
                    let _: FmsWorkspaceManifest = parse_json(&data, &relative)?;
                }
                "export_profile.json" => {
                    let _: FmsExportProfile = parse_json(&data, &relative)?;
                }
                _ => bail!("unknown session manifest document `{relative}`"),
            }
        }
        Ok(())
    }

    fn walk_project_namespace(&mut self, directory: &Path) -> Result<()> {
        const KNOWN_LEAFS: &[&str] = &[
            "main.py",
            "problem_ir.json",
            "scene_document.json",
            "script_builder.json",
            "model_builder_graph.json",
            "ui_state.json",
            "current_live_snapshot.json",
            "asset_index.json",
        ];
        for entry in read_directory(directory)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("project/{name}");
            if name == "assets" && entry.file_type()?.is_dir() {
                self.walk_store_stl_inputs(&entry.path())?;
                continue;
            }
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!("unsupported project entry `{}`", entry.path().display())
            }
            let data = self.read_file(&entry.path(), &relative)?;
            if name == "current_live_snapshot.json" {
                let inspection = crate::typed_documents::inspect_live_snapshot(&data);
                match inspection.object_refs {
                    Ok(object_refs) => {
                        for object_ref in object_refs {
                            self.follow_store_object_ref(&object_ref, &relative, "live snapshot")?;
                        }
                    }
                    Err(reason) => self.report.mark_opaque_project_document(format!(
                        "project document `{relative}` has untyped object references ({reason}); conservative GC required"
                    )),
                }
                match inspection.artifact_refs {
                    Ok(artifact_refs) => {
                        self.follow_store_live_snapshot_artifacts(&artifact_refs, &relative)?;
                    }
                    Err(reason) => self.report.mark_blocking_incomplete(format!(
                        "project document `{relative}` has invalid live artifact references ({reason}); conservative GC required"
                    )),
                }
            } else if !KNOWN_LEAFS.contains(&name.as_str()) {
                self.report.mark_blocking_incomplete(format!(
                    "unknown project document `{relative}` requires conservative GC"
                ));
            } else if name == "asset_index.json" {
                self.report.mark_opaque_project_document(format!(
                    "project document `{relative}` has untyped object references; conservative GC required"
                ));
            }
        }
        Ok(())
    }

    fn walk_store_stl_inputs(&mut self, directory: &Path) -> Result<()> {
        let scene: serde_json::Value = serde_json::from_slice(
            &self.read_json("project/scene_document.json")?,
        )?;
        let references = crate::typed_documents::inspect_portable_stl_refs(&scene)
            .map_err(anyhow::Error::msg)?;
        self.walk_arbitrary_files(directory, "project/assets")?;
        for (relative, input) in &references {
            let source = crate::repository_path::checked_path(&self.root, relative)?;
            crate::cas::verified_file_length(&source, &input.content_sha256)
                .with_context(|| format!("validating portable STL source `{relative}`"))?;
        }
        if self.report.file_refs.iter().any(|path| {
            path.starts_with("project/assets/") && !references.contains_key(path)
        }) {
            self.report.mark_blocking_incomplete(
                "unreferenced project assets require conservative retention".to_string(),
            );
        }
        Ok(())
    }

    fn follow_store_live_snapshot_artifacts(
        &mut self,
        references: &LiveSnapshotArtifactReferences,
        source: &str,
    ) -> Result<()> {
        for artifact in &references.artifacts {
            let relative = live_snapshot_artifact_path(&references.run_id, &artifact.path)
                .with_context(|| format!("invalid live artifact reference in `{source}`"))?;
            self.follow_store_live_artifact(&relative, &artifact.kind, source)?;
        }
        Ok(())
    }

    fn follow_store_live_artifact(
        &mut self,
        relative: &str,
        kind: &str,
        source: &str,
    ) -> Result<()> {
        reject_link_chain(&self.root, relative)?;
        let path = self.root.join(relative);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return self.missing(format!(
                    "live snapshot `{source}` references missing run artifact `{relative}`"
                ));
            }
            Err(error) => {
                return Err(error).with_context(|| format!("checking live artifact `{relative}`"));
            }
        };
        if metadata.is_file() {
            self.report.file_refs.insert(relative.to_string());
            return Ok(());
        }
        // Persisted `ArtifactEntry.kind == "zarr"` is emitted for Zarr
        // directory roots (and may also identify a single Zarr file). No path
        // suffix heuristic is used to decide whether a subtree is legal.
        if !metadata.is_dir() || kind != "zarr" {
            bail!("live snapshot artifact `{relative}` is not a file or supported Zarr directory");
        }

        let mut pending = vec![(path, relative.to_string())];
        let mut file_count = 0usize;
        while let Some((directory, directory_relative)) = pending.pop() {
            reject_link_chain(&self.root, &directory_relative)?;
            for entry in read_directory(&directory)? {
                let name = entry.file_name();
                let name = name
                    .to_str()
                    .context("live Zarr artifact contains a non-portable path component")?;
                let child_relative = format!("{directory_relative}/{name}");
                validate_file_ref(&child_relative)?;
                reject_link_chain(&self.root, &child_relative)?;
                let child_metadata = fs::symlink_metadata(entry.path())?;
                if child_metadata.is_dir() {
                    pending.push((entry.path(), child_relative));
                } else if child_metadata.is_file() {
                    file_count = file_count.saturating_add(1);
                    self.report.file_refs.insert(child_relative);
                } else {
                    bail!("unsupported live Zarr artifact entry `{child_relative}`");
                }
            }
        }
        if file_count == 0 {
            self.missing(format!(
                "live snapshot `{source}` references an empty Zarr artifact subtree `{relative}`"
            ))?;
        }
        Ok(())
    }
    fn walk_objects_dir(&mut self) -> Result<()> {
        let objects = self.root.join("objects");
        if !objects.exists() {
            return Ok(());
        }
        if !objects.is_dir() {
            bail!(
                "session objects path is not a directory: {}",
                objects.display()
            )
        }
        for entry in read_directory(&objects)? {
            if entry.file_type()?.is_symlink() {
                bail!("symlink under session objects: {}", entry.path().display())
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            match name.as_str() {
                // Pins are owned by the GC/transaction coordinator.  The
                // walker intentionally does not clear or reinterpret them.
                "pins" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session object pins path is not a directory")
                    }
                }
                "sha256" => {
                    if !entry.file_type()?.is_dir() {
                        bail!("session CAS path is not a directory")
                    }
                    for object in read_directory(&entry.path())? {
                        if object.file_type()?.is_symlink() || !object.file_type()?.is_file() {
                            bail!(
                                "unsupported session CAS entry `{}`",
                                object.path().display()
                            )
                        }
                        let object_id = object.file_name().to_string_lossy().into_owned();
                        validate_object_ref(&object_id)
                            .with_context(|| format!("invalid CAS entry `{object_id}`"))?;
                    }
                }
                _ => bail!("unknown session objects entry `{name}`"),
            }
        }
        Ok(())
    }

    fn walk_solutions_dir(&mut self) -> Result<()> {
        let directory = self.root.join("solutions");
        if !directory.exists() {
            return Ok(());
        }
        for entry in read_directory(&directory)? {
            let directory_name = entry.file_name().to_string_lossy().into_owned();
            validate_object_ref(&directory_name)
                .with_context(|| format!("invalid solution-set directory `{directory_name}`"))?;
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_dir() {
                bail!("solution-set entry `{directory_name}` is not a directory")
            }
            reject_link_chain(&self.root, &format!("solutions/{directory_name}"))?;
            self.walk_solution_directory(&entry.path(), &directory_name)?;
        }
        Ok(())
    }

    fn walk_solution_directory(&mut self, directory: &Path, directory_name: &str) -> Result<()> {
        let mut current: Option<SolutionSet> = None;
        let mut revisions = BTreeMap::new();
        for entry in read_directory(directory)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            match name.as_str() {
                "manifest.json" => {
                    if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                        bail!("solution-set current manifest is not a file")
                    }
                    let relative = format!("solutions/{directory_name}/manifest.json");
                    let data = self.read_file(&entry.path(), &relative)?;
                    let solution: SolutionSet = parse_json(&data, &relative)?;
                    self.validate_solution_identity(&solution, directory_name, None, &relative)?;
                    self.walk_solution_objects(&solution, &relative)?;
                    current = Some(solution);
                }
                "revisions" => {
                    if entry.file_type()?.is_symlink() || !entry.file_type()?.is_dir() {
                        bail!("solution-set revisions entry is not a directory")
                    }
                    reject_link_chain(
                        &self.root,
                        &format!("solutions/{directory_name}/revisions"),
                    )?;
                    for revision_entry in read_directory(&entry.path())? {
                        let file_name = revision_entry.file_name().to_string_lossy().into_owned();
                        if revision_entry.file_type()?.is_symlink()
                            || !revision_entry.file_type()?.is_file()
                        {
                            bail!("solution-set revision `{file_name}` is not a file")
                        }
                        let revision_text = file_name
                            .strip_suffix(".json")
                            .filter(|value| {
                                value.len() == 20 && value.bytes().all(|byte| byte.is_ascii_digit())
                            })
                            .with_context(|| {
                                format!("invalid solution-set revision filename `{file_name}`")
                            })?;
                        let revision = revision_text.parse::<u64>()?;
                        if revision == 0 {
                            bail!("solution-set revision must be positive")
                        }
                        let relative = format!("solutions/{directory_name}/revisions/{file_name}");
                        let data = self.read_file(&revision_entry.path(), &relative)?;
                        let solution: SolutionSet = parse_json(&data, &relative)?;
                        self.validate_solution_identity(
                            &solution,
                            directory_name,
                            Some(revision),
                            &relative,
                        )?;
                        self.walk_solution_objects(&solution, &relative)?;
                        if revisions.insert(revision, solution).is_some() {
                            bail!("duplicate solution-set revision `{revision}`")
                        }
                    }
                }
                _ => bail!("unknown solution-set entry `{name}`"),
            }
        }

        let mut previous: Option<&SolutionSet> = None;
        for (index, (revision, solution)) in revisions.iter().enumerate() {
            let expected = u64::try_from(index + 1).context("solution-set revision overflow")?;
            if *revision != expected {
                bail!("solution-set revision history has a gap")
            }
            if let Some(previous) = previous {
                crate::solution_set_catalog::validate_successor(previous, solution)?;
            }
            previous = Some(solution);
        }
        if let Some(current) = current {
            let persisted = revisions
                .get(&current.revision)
                .context("solution-set current revision is missing from immutable history")?;
            if persisted != &current {
                bail!("solution-set current manifest conflicts with immutable history")
            }
        }
        Ok(())
    }

    fn validate_solution_identity(
        &self,
        solution: &SolutionSet,
        directory_name: &str,
        expected_revision: Option<u64>,
        source: &str,
    ) -> Result<()> {
        solution
            .validate()
            .with_context(|| format!("validating solution set `{source}`"))?;
        if crate::cas::hex_sha256(solution.solution_set_id.as_bytes()) != directory_name {
            bail!("solution-set directory does not match logical identity")
        }
        if expected_revision.is_some_and(|revision| solution.revision != revision) {
            bail!("solution-set revision path identity mismatch")
        }
        Ok(())
    }

    fn walk_solution_objects(&mut self, solution: &SolutionSet, source: &str) -> Result<()> {
        let mut dataset_revisions = BTreeSet::new();
        let mut geometry_sources = BTreeSet::new();
        let has_typed_tensor_root = solution
            .members
            .iter()
            .flat_map(|member| &member.artifacts)
            .any(|artifact| {
                artifact.schema_id == crate::solution_tensor_source::SOLUTION_TENSOR_SCHEMA
                    || artifact.schema_id
                        == crate::materialized_dataset::MATERIALIZED_DATASET_SCHEMA
                    || artifact.schema_id
                        == crate::solution_field_geometry::SOLUTION_FIELD_GEOMETRY_SCHEMA
            });
        if has_typed_tensor_root {
            crate::solution_tensor_source::verify_solution_tensor_run_owner(&self.root, solution)?;
        }
        for member in &solution.members {
            for artifact in &member.artifacts {
                self.follow_solution_object_ref(
                    &artifact.object_ref,
                    artifact.byte_length,
                    source,
                )?;
                if crate::modal_eigen_manifest_refs::is_modal_eigen_manifest_solution_schema(
                    &artifact.schema_id,
                )? {
                    self.follow_modal_eigen_manifest_artifact(artifact, solution, member, source)?;
                    continue;
                }
                match artifact.schema_id.as_str() {
                    crate::solution_tensor_source::SOLUTION_TENSOR_SCHEMA => {
                        let _ = self.follow_solution_tensor_artifact(artifact, source)?;
                    }
                    crate::materialized_dataset::MATERIALIZED_DATASET_SCHEMA => {
                        self.follow_materialized_dataset_artifact(
                            artifact,
                            solution,
                            &member.member_id,
                            &mut dataset_revisions,
                            source,
                        )?;
                    }
                    crate::solution_field_geometry::SOLUTION_FIELD_GEOMETRY_SCHEMA => {
                        self.follow_field_geometry_artifact(
                            artifact,
                            solution,
                            &member.member_id,
                            &mut geometry_sources,
                            source,
                        )?;
                    }
                    _ => {}
                }
            }
        }
        for coverage in &solution.coverage {
            for segment in &coverage.segments {
                self.follow_solution_object_ref(&segment.object_ref, segment.byte_length, source)?;
            }
        }
        Ok(())
    }

    fn follow_solution_tensor_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        source: &str,
    ) -> Result<Option<TensorDescriptor>> {
        crate::solution_tensor_source::validate_metadata_length(artifact)?;
        if let Some((object_ref, descriptor)) = self.tensor_descriptor_cache.as_ref() {
            if object_ref == &artifact.object_ref {
                return Ok(Some(descriptor.clone()));
            }
        }
        let object_path = self.root.join("objects/sha256").join(&artifact.object_ref);
        if !object_path.exists() {
            return Ok(None);
        }

        use std::io::Read;
        reject_link_chain(
            &self.root,
            &format!("objects/sha256/{}", artifact.object_ref),
        )?;
        let mut data = Vec::new();
        fs::File::open(&object_path)?
            .take(crate::solution_tensor_source::MAX_SOLUTION_TENSOR_METADATA_BYTES + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > crate::solution_tensor_source::MAX_SOLUTION_TENSOR_METADATA_BYTES {
            bail!(
                "solution tensor descriptor `{}` exceeds metadata budget",
                artifact.object_ref
            )
        }
        let descriptor =
            crate::solution_tensor_source::parse_solution_tensor_artifact(&data, artifact)?;
        for chunk in &descriptor.chunks {
            self.follow_solution_object_ref(&chunk.object_ref, chunk.length as u64, source)?;
        }
        self.tensor_descriptor_cache = Some((artifact.object_ref.clone(), descriptor.clone()));
        Ok(Some(descriptor))
    }

    fn follow_modal_eigen_manifest_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        member: &fullmag_quantities::SolutionMember,
        source: &str,
    ) -> Result<()> {
        if artifact.byte_length == 0
            || artifact.byte_length
                > crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64
        {
            bail!(
                "modal eigen manifest `{}` exceeds metadata budget",
                artifact.object_ref
            );
        }
        let relative = format!("objects/sha256/{}", artifact.object_ref);
        if !self.root.join(&relative).exists() {
            return Ok(());
        }
        let bytes = crate::repository_path::read_bounded_regular_file(
            &self.root,
            &relative,
            crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
        )?;
        if bytes.len() as u64 != artifact.byte_length
            || crate::cas::hex_sha256(&bytes) != artifact.object_ref
        {
            bail!(
                "modal eigen manifest `{}` CAS identity/length mismatch",
                artifact.object_ref
            );
        }
        let member_refs =
            crate::modal_eigen_manifest_refs::extract_verified_member_refs_for_solution_member(
                &bytes, solution, member,
            )?;
        for (member_ref, member_len) in member_refs {
            self.follow_solution_object_ref(&member_ref, member_len, source)?;
        }
        Ok(())
    }

    fn follow_materialized_dataset_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        current_member_id: &str,
        dataset_revisions: &mut BTreeSet<(String, u64)>,
        source: &str,
    ) -> Result<()> {
        let object_path = self.root.join("objects/sha256").join(&artifact.object_ref);
        if !object_path.exists() {
            return Ok(());
        }
        if artifact.byte_length
            > crate::materialized_dataset::MAX_MATERIALIZED_DATASET_METADATA_BYTES
        {
            bail!(
                "materialized dataset manifest `{}` exceeds metadata budget",
                artifact.object_ref
            )
        }
        use std::io::Read;
        reject_link_chain(
            &self.root,
            &format!("objects/sha256/{}", artifact.object_ref),
        )?;
        let mut data = Vec::new();
        fs::File::open(&object_path)?
            .take(crate::materialized_dataset::MAX_MATERIALIZED_DATASET_METADATA_BYTES + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > crate::materialized_dataset::MAX_MATERIALIZED_DATASET_METADATA_BYTES
        {
            bail!(
                "materialized dataset manifest `{}` exceeds metadata budget",
                artifact.object_ref
            )
        }
        let manifest =
            crate::materialized_dataset::parse_materialized_dataset_artifact(&data, artifact)?;
        register_materialized_dataset_revision(dataset_revisions, &manifest)?;
        if artifact.accepted_state != manifest.field.accepted_state {
            bail!("materialized dataset artifact accepted state differs from its field");
        }
        let owner = &manifest.field.source;
        if owner.run_id != solution.run_id
            || owner.solution_set_id != solution.solution_set_id
            || owner.solution_revision > solution.revision
            || owner.run_spec_digest != solution.provenance.run_spec_digest
        {
            bail!("materialized dataset owner is outside the containing SolutionSet");
        }
        if owner.member_id != current_member_id {
            bail!("materialized dataset owner member differs from its containing member");
        }
        self.validate_current_materialized_tensor_record(
            solution,
            current_member_id,
            &manifest.field.tensor_artifact,
        )?;
        if owner.solution_revision == solution.revision {
            crate::materialized_dataset::validate_materialized_dataset_owner(&manifest, solution)?;
        } else {
            let historical = self
                .read_solution_revision(owner.solution_set_id.as_str(), owner.solution_revision)?;
            crate::materialized_dataset::validate_materialized_dataset_owner(
                &manifest,
                &historical,
            )?;
        }
        self.follow_solution_object_ref(
            &manifest.field.tensor_artifact.object_ref,
            manifest.field.tensor_artifact.byte_length,
            source,
        )?;
        let Some(descriptor) =
            self.follow_solution_tensor_artifact(&manifest.field.tensor_artifact, source)?
        else {
            return Ok(());
        };
        crate::materialized_dataset::validate_materialized_dataset_tensor(&manifest, &descriptor)
    }

    fn follow_field_geometry_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        member_id: &str,
        geometry_sources: &mut BTreeSet<(String, String)>,
        source: &str,
    ) -> Result<()> {
        use crate::solution_field_geometry as geometry;
        use std::io::Read;
        if artifact.byte_length == 0
            || artifact.byte_length > geometry::MAX_FIELD_GEOMETRY_MANIFEST_BYTES
        {
            bail!("saved field geometry binding exceeds its metadata budget");
        }
        let relative = format!("objects/sha256/{}", artifact.object_ref);
        let path = self.root.join(&relative);
        if !path.exists() {
            return Ok(());
        }
        reject_link_chain(&self.root, &relative)?;
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(geometry::MAX_FIELD_GEOMETRY_MANIFEST_BYTES + 1)
            .read_to_end(&mut bytes)?;
        let manifest = geometry::parse_solution_field_geometry_manifest(&bytes, artifact)?;
        drop(bytes);
        if !geometry_sources.insert((
            manifest.source.member_id.clone(),
            manifest.source.artifact_id.clone(),
        )) {
            bail!("saved field geometry is duplicated for the same tensor");
        }
        geometry::validate_field_geometry_owner(&manifest, solution, member_id, false)?;
        if manifest.source.solution_revision != solution.revision {
            let historical = self.read_solution_revision(
                &manifest.source.solution_set_id,
                manifest.source.solution_revision,
            )?;
            geometry::validate_field_geometry_owner(&manifest, &historical, member_id, true)?;
        }
        self.follow_solution_object_ref(
            &manifest.geometry.object_ref,
            manifest.geometry.byte_length,
            source,
        )?;
        let relative = format!("objects/sha256/{}", manifest.geometry.object_ref);
        let path = self.root.join(&relative);
        if !path.exists() {
            return Ok(());
        }
        reject_link_chain(&self.root, &relative)?;
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(geometry::MAX_FEM_P1_GEOMETRY_BYTES + 1)
            .read_to_end(&mut bytes)?;
        let saved = geometry::parse_saved_fem_p1_geometry(&bytes, &manifest.geometry)?;
        drop(bytes);
        self.follow_solution_object_ref(
            &manifest.tensor_artifact.object_ref,
            manifest.tensor_artifact.byte_length,
            source,
        )?;
        if let Some(tensor) =
            self.follow_solution_tensor_artifact(&manifest.tensor_artifact, source)?
        {
            geometry::validate_saved_geometry_tensor(&saved, &tensor)?;
        }
        Ok(())
    }

    fn validate_current_materialized_tensor_record(
        &self,
        solution: &SolutionSet,
        member_id: &str,
        tensor_artifact: &fullmag_quantities::SolutionArtifactRef,
    ) -> Result<()> {
        let member = solution
            .members
            .iter()
            .find(|member| member.member_id == member_id)
            .context("materialized dataset current owner member is missing")?;
        let current = member
            .artifacts
            .iter()
            .find(|artifact| artifact.artifact_id == tensor_artifact.artifact_id)
            .context("materialized dataset current owner tensor artifact is missing")?;
        if current != tensor_artifact {
            bail!("materialized dataset tensor artifact changed in the containing SolutionSet");
        }
        Ok(())
    }

    fn read_solution_revision(
        &mut self,
        solution_set_id: &str,
        revision: u64,
    ) -> Result<SolutionSet> {
        let directory = crate::cas::hex_sha256(solution_set_id.as_bytes());
        let relative = format!("solutions/{directory}/revisions/{revision:020}.json");
        let path = self.root.join(&relative);
        let data = self.read_file(&path, &relative)?;
        let historical: SolutionSet = parse_json(&data, &relative)?;
        self.validate_solution_identity(&historical, &directory, Some(revision), &relative)?;
        Ok(historical)
    }

    fn follow_solution_object_ref(
        &mut self,
        object_ref: &str,
        expected_length: u64,
        source: &str,
    ) -> Result<()> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid solution object reference in `{source}`"))?;
        self.add_object(object_ref);
        let object_path = self.root.join("objects/sha256").join(object_ref);
        reject_link_chain(&self.root, &format!("objects/sha256/{object_ref}"))?;
        if !object_path.exists() {
            return self.missing(format!(
                "solution set `{source}` references missing object `{object_ref}`"
            ));
        }
        let actual_length = crate::cas::verified_file_length(&object_path, object_ref)?;
        if actual_length != expected_length {
            bail!(
                "solution set `{source}` object `{object_ref}` length mismatch: expected {expected_length}, found {actual_length}"
            )
        }
        Ok(())
    }

    fn walk_current_pointer(&mut self) -> Result<()> {
        let path = self.root.join("CURRENT");
        if !path.exists() {
            return Ok(());
        }
        let relative = "CURRENT".to_string();
        let data = self.read_file(&path, &relative)?;
        let id = std::str::from_utf8(&data)
            .context("CURRENT is not UTF-8")?
            .trim()
            .to_string();
        validate_component(&id).context("invalid CURRENT session id")?;
        let manifest_ref = format!("manifests/{id}.json");
        let manifest_path = self.root.join(&manifest_ref);
        if !manifest_path.exists() {
            bail!("CURRENT points to missing session manifest `{manifest_ref}`")
        }
        self.walk_session_file(&manifest_ref)
    }

    fn walk_sessions_dir(&mut self) -> Result<()> {
        let directory = self.root.join("manifests");
        if !directory.exists() {
            return Ok(());
        }
        for entry in read_directory(&directory)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == "." || name == ".." || entry.file_type()?.is_symlink() {
                bail!("unsafe session manifest entry `{name}`")
            }
            if !name.ends_with(".json") {
                bail!("unknown session manifest entry `{name}`")
            }
            let relative = format!("manifests/{name}");
            self.walk_session_file(&relative)?;
        }
        Ok(())
    }

    fn walk_recovery_dir(&mut self) -> Result<()> {
        let directory = self.root.join("recovery");
        if !directory.exists() {
            return Ok(());
        }
        for entry in read_directory(&directory)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_symlink() || !name.ends_with(".json") {
                bail!("unknown recovery entry `{name}`")
            }
            let relative = format!("recovery/{name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let session: FmsSessionManifest = parse_json(&data, &relative)?;
            validate_session(&session, &relative)?;
            self.walk_session_roots(&session)?;
        }
        Ok(())
    }

    fn walk_batches_dir(&mut self) -> Result<()> {
        let directory = self.root.join("batches");
        if !directory.exists() {
            return Ok(());
        }
        for batch_entry in read_directory(&directory)? {
            if batch_entry.file_type()?.is_symlink() || !batch_entry.file_type()?.is_dir() {
                bail!("unsafe batch root `{}`", batch_entry.path().display())
            }
            let batch_id = batch_entry.file_name().to_string_lossy().into_owned();
            validate_component(&batch_id)
                .with_context(|| format!("invalid batch directory `{batch_id}`"))?;
            let batch_directory = batch_entry.path();
            let mut intent_path = None;
            let mut progress_path = None;
            for entry in read_directory(&batch_directory)? {
                let entry_name = entry.file_name().to_string_lossy().into_owned();
                if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                    bail!("unknown batch namespace entry `{}`", entry.path().display())
                }
                match entry_name.as_str() {
                    "batch_intent.json" => intent_path = Some(entry.path()),
                    "expansion_progress.json" => progress_path = Some(entry.path()),
                    _ => bail!("unknown batch namespace entry `{}`", entry.path().display()),
                }
            }
            let intent_path = intent_path.with_context(|| {
                format!("batch directory `{batch_id}` is missing batch_intent.json")
            })?;
            self.walk_batch_intent_file(&intent_path, &batch_id)?;
            if let Some(progress_path) = progress_path {
                self.walk_batch_expansion_progress_file(&progress_path, &batch_id)?;
            }
        }
        Ok(())
    }

    fn walk_batch_intent_file(&mut self, path: &Path, expected_batch_id: &str) -> Result<()> {
        let relative = format!("batches/{expected_batch_id}/batch_intent.json");
        let data = self.read_file(path, &relative)?;
        let intent: FmsBatchIntent = parse_json(&data, &relative)?;
        intent.validate()?;
        if intent.batch_id != expected_batch_id {
            bail!(
                "batch intent `{relative}` contains mismatched batch_id `{}`",
                intent.batch_id
            )
        }
        self.follow_store_object_ref(
            &intent.manifest_object_ref,
            &relative,
            "batch expansion manifest",
        )?;
        let manifest_path = self
            .root
            .join("objects/sha256")
            .join(&intent.manifest_object_ref);
        if manifest_path.exists() {
            let manifest_bytes = fs::read(&manifest_path)?;
            intent.validate_manifest_bytes(&manifest_bytes)?;
        }
        self.follow_store_object_ref(
            &intent.definition_object_ref,
            &relative,
            "batch project definition",
        )?;
        self.follow_store_object_ref(&intent.study_object_ref, &relative, "batch study")?;
        self.follow_store_object_ref(
            &intent.study_catalog_object_ref,
            &relative,
            "batch source study catalog",
        )?;
        for object_ref in intent.asset_object_refs.values() {
            self.follow_store_object_ref(object_ref, &relative, "batch asset")?;
        }
        Ok(())
    }

    fn walk_batch_expansion_progress_file(&mut self, path: &Path, batch_id: &str) -> Result<()> {
        let relative = format!("batches/{batch_id}/expansion_progress.json");
        let data = self.read_file(path, &relative)?;
        let progress: FmsBatchExpansionProgress = parse_json(&data, &relative)?;
        progress.validate()?;
        let intent_relative = format!("batches/{batch_id}/batch_intent.json");
        let intent_path = self.root.join(&intent_relative);
        let intent_data = self.read_file(&intent_path, &intent_relative)?;
        let intent: FmsBatchIntent = parse_json(&intent_data, &intent_relative)?;
        intent.validate()?;
        if intent.batch_id != batch_id {
            bail!("batch intent identity does not match expansion progress path");
        }
        self.follow_store_object_ref(
            &intent.manifest_object_ref,
            &relative,
            "batch expansion manifest",
        )?;
        let manifest_path = self
            .root
            .join("objects/sha256")
            .join(&intent.manifest_object_ref);
        if manifest_path.exists() {
            let manifest_bytes = fs::read(&manifest_path)?;
            progress.validate_for_manifest(&intent, &manifest_bytes)?;
        }
        Ok(())
    }

    fn walk_runs_dir(&mut self) -> Result<()> {
        let directory = self.root.join("runs");
        if !directory.exists() {
            return Ok(());
        }
        for run_entry in read_directory(&directory)? {
            if run_entry.file_type()?.is_symlink() || !run_entry.file_type()?.is_dir() {
                bail!("unsafe run root `{}`", run_entry.path().display())
            }
            let run_id = run_entry.file_name().to_string_lossy().into_owned();
            validate_component(&run_id)
                .with_context(|| format!("invalid run directory `{run_id}`"))?;
            self.walk_run_namespace_coverage(&run_entry.path(), &format!("runs/{run_id}"))?;
            let run_ref = format!("runs/{run_id}/run_manifest.json");
            let run_path = run_entry.path().join("run_manifest.json");
            if run_path.exists() {
                self.walk_run_file(&run_ref, &run_id)?;
            }
            let intent_path = run_entry.path().join("run_intent.json");
            if intent_path.exists() {
                self.walk_run_intent_file(&intent_path, &run_id)?;
            }
            let start_release_path = run_entry.path().join("start_release.json");
            if start_release_path.exists() {
                let relative = format!("runs/{run_id}/start_release.json");
                let data = self.read_json(&relative)?;
                let release: crate::AcceptedRunStartRelease = parse_json(&data, &relative)?;
                let intent_relative = format!("runs/{run_id}/run_intent.json");
                let intent_data = self.read_json(&intent_relative)?;
                let intent: FmsRunIntent = parse_json(&intent_data, &intent_relative)?;
                if intent.run_id != run_id {
                    bail!("start release owner intent differs from the run path");
                }
                release.validate_for(&intent)?;
            }
            let catalog_path = run_entry.path().join("run_catalog.json");
            if catalog_path.exists() {
                self.walk_run_catalog_file(&catalog_path, &run_id)?;
            }
            let artifact_catalog_path = run_entry.path().join("artifact_catalog.json");
            if artifact_catalog_path.exists() {
                self.walk_artifact_catalog_file(&artifact_catalog_path, &run_id)?;
            }
            let preparation_receipt_path = run_entry.path().join("preparation_receipt.json");
            if preparation_receipt_path.exists() {
                self.walk_preparation_receipt_file(&preparation_receipt_path, &run_id)?;
            }
            self.walk_task_preparation_receipts(&run_entry.path(), &run_id)?;
            self.walk_task_prepared_observations(&run_entry.path(), &run_id)?;
            self.walk_accepted_stage_preparation_receipts(&run_entry.path(), &run_id)?;
            self.walk_run_task_admissions(&run_entry.path(), &run_id)?;
            self.walk_run_task_cancellations(&run_entry.path(), &run_id)?;
            self.walk_run_retry_decisions(&run_entry.path(), &run_id)?;
            self.walk_run_preparation_retry_decisions(&run_entry.path(), &run_id)?;
            self.walk_run_worker_process_exit_receipts(&run_entry.path(), &run_id)?;
            self.walk_run_preparation_process_launches(&run_entry.path(), &run_id)?;
            self.walk_run_preparation_process_exit_receipts(&run_entry.path(), &run_id)?;
            let checkpoint_dir = run_entry.path().join("checkpoints");
            if checkpoint_dir.exists() {
                if !checkpoint_dir.is_dir() {
                    bail!(
                        "run checkpoints path is not a directory: {}",
                        checkpoint_dir.display()
                    )
                }
                for checkpoint_entry in read_directory(&checkpoint_dir)? {
                    if checkpoint_entry.file_type()?.is_symlink()
                        || !checkpoint_entry.file_type()?.is_dir()
                    {
                        bail!(
                            "unsafe checkpoint root `{}`",
                            checkpoint_entry.path().display()
                        )
                    }
                    let checkpoint_id = checkpoint_entry.file_name().to_string_lossy().into_owned();
                    validate_component(&checkpoint_id).with_context(|| {
                        format!("invalid checkpoint directory `{checkpoint_id}`")
                    })?;
                    let checkpoint_ref =
                        format!("runs/{run_id}/checkpoints/{checkpoint_id}/checkpoint.json");
                    let checkpoint_path = checkpoint_entry.path().join("checkpoint.json");
                    if checkpoint_path.exists() {
                        self.walk_checkpoint_file(&checkpoint_ref, &run_id, &checkpoint_id)?;
                    }
                }
            }
            self.walk_run_artifacts(&run_entry.path(), &run_id)?;
            self.walk_run_resource_leases(&run_entry.path(), &run_id)?;
            self.walk_run_preparation_resource_leases(&run_entry.path(), &run_id)?;
            self.walk_run_coordinator_journal(&run_entry.path(), &run_id)?;
            let inbox_root = crate::repository_path::checked_path(
                &self.root,
                &format!("runs/{run_id}/worker_inbox"),
            )?;
            if inbox_root.exists() {
                for entry in read_directory(&inbox_root)? {
                    if !entry.file_type()?.is_file() {
                        bail!("unsafe worker inbox entry");
                    }
                    let relative = format!(
                        "runs/{run_id}/worker_inbox/{}",
                        entry.file_name().to_string_lossy()
                    );
                    let data = self.read_file(&entry.path(), &relative)?;
                    let record: crate::FmsWorkerInboxRecord = parse_json(&data, &relative)?;
                    if record.relative_path()? != relative {
                        bail!("worker inbox path identity mismatch");
                    }
                }
            }
        }
        Ok(())
    }

    fn walk_run_namespace_coverage(&mut self, directory: &Path, prefix: &str) -> Result<()> {
        // Artifact nesting is untrusted input; directory depth must not grow
        // the call stack while computing namespace coverage.
        let mut pending = vec![(directory.to_path_buf(), prefix.to_string())];
        while let Some((directory, prefix)) = pending.pop() {
            reject_link_chain(&self.root, &prefix)?;
            for entry in read_directory(&directory)? {
                let file_type = entry.file_type()?;
                if file_type.is_symlink() {
                    bail!(
                        "symlink under session run namespace: {}",
                        entry.path().display()
                    );
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                let relative = format!("{prefix}/{name}");
                let is_direct_run_entry =
                    prefix.strip_prefix("runs/").is_some_and(|run| !run.contains('/'));
                if is_direct_run_entry && name == "worker-attempts" {
                    if !file_type.is_dir() {
                        bail!("unsupported session run entry `{relative}`");
                    }
                    reject_link_chain(&self.root, &relative)?;
                    continue;
                }
                if is_direct_run_entry && name == "live_demand.v1.json" {
                    if !file_type.is_file() {
                        bail!("unsupported session run entry `{relative}`");
                    }
                    reject_link_chain(&self.root, &relative)?;
                    continue;
                }
                if file_type.is_dir() {
                    pending.push((entry.path(), relative));
                    continue;
                }
                if !file_type.is_file() {
                    bail!("unsupported session run entry `{relative}`");
                }
                validate_file_ref(&relative)?;
                reject_link_chain(&self.root, &relative)?;
                match classify_run_path(&relative)? {
                    RunPathKind::OpaqueArtifact => {
                        self.report.file_refs.insert(relative);
                    }
                    RunPathKind::KnownRecord => {
                        self.namespace_files.insert(relative);
                    }
                    RunPathKind::Unknown => {
                        self.namespace_files.insert(relative.clone());
                        self.unclassified_paths.insert(relative);
                    }
                }
            }
        }
        Ok(())
    }

    fn finalize_run_namespace_coverage(&mut self) {
        let mut paths = self.namespace_files.iter().collect::<Vec<_>>();
        paths.sort();
        for relative in paths {
            if !self.seen_files.contains(relative) {
                let kind = if self.unclassified_paths.contains(relative) {
                    "unknown session run document"
                } else {
                    "unconsumed session run document"
                };
                self.report
                    .conservative(format!("{kind} `{relative}` requires conservative GC"));
            }
        }
    }

    fn walk_run_resource_leases(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let directory = run_dir.join("resource_leases");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run resource_leases path is not a directory: {}",
                directory.display()
            )
        }
        for resource_entry in read_directory(&directory)? {
            if resource_entry.file_type()?.is_symlink() || !resource_entry.file_type()?.is_dir() {
                bail!(
                    "unsafe resource lease root `{}`",
                    resource_entry.path().display()
                )
            }
            let resource_id = resource_entry.file_name().to_string_lossy().into_owned();
            validate_component(&resource_id)
                .with_context(|| format!("invalid resource lease resource `{resource_id}`"))?;
            for lease_entry in read_directory(&resource_entry.path())? {
                if lease_entry.file_type()?.is_symlink() || !lease_entry.file_type()?.is_file() {
                    bail!(
                        "unsafe resource lease entry `{}`",
                        lease_entry.path().display()
                    )
                }
                let file_name = lease_entry.file_name().to_string_lossy().into_owned();
                let Some(lease_token) = file_name.strip_suffix(".json") else {
                    bail!("resource lease entry must be JSON: `{file_name}`")
                };
                validate_component(lease_token)?;
                let relative = format!("runs/{run_id}/resource_leases/{resource_id}/{file_name}");
                let data = self.read_file(&lease_entry.path(), &relative)?;
                let lease: FmsResourceLease = parse_json(&data, &relative)?;
                lease.validate()?;
                if lease.run_id != run_id
                    || lease.resource_id != resource_id
                    || lease.lease_token != lease_token
                {
                    bail!("resource lease `{relative}` contains mismatched path identity")
                }
            }
        }
        Ok(())
    }

    fn walk_run_retry_decisions(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let directory = run_dir.join("retry_decisions");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run retry_decisions path is not a directory: {}",
                directory.display()
            )
        }
        for entry in read_directory(&directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!("unsafe retry decision entry `{}`", entry.path().display())
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(decision_id) = file_name.strip_suffix(".json") else {
                bail!("retry decision entry must be JSON: `{file_name}`")
            };
            validate_component(decision_id)?;
            let relative = format!("runs/{run_id}/retry_decisions/{file_name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let decision: FmsRetryDecision = parse_json(&data, &relative)?;
            decision.validate()?;
            if decision.run_id != run_id || decision.decision_id != decision_id {
                bail!("retry decision `{relative}` contains mismatched path identity")
            }
        }
        Ok(())
    }

    fn walk_run_preparation_retry_decisions(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let directory = run_dir.join("preparation_retry_decisions");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run preparation_retry_decisions path is not a directory: {}",
                directory.display()
            )
        }
        for entry in read_directory(&directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!(
                    "unsafe preparation retry decision entry `{}`",
                    entry.path().display()
                )
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(decision_id) = file_name.strip_suffix(".json") else {
                bail!("preparation retry decision entry must be JSON: `{file_name}`")
            };
            validate_component(decision_id)?;
            let relative = format!("runs/{run_id}/preparation_retry_decisions/{file_name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let decision: FmsPreparationRetryDecision = parse_json(&data, &relative)?;
            if decision.relative_path()? != relative {
                bail!("preparation retry decision `{relative}` contains mismatched path identity")
            }
        }
        Ok(())
    }

    fn walk_run_preparation_resource_leases(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let directory = run_dir.join("preparation_resource_leases");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run preparation_resource_leases path is not a directory: {}",
                directory.display()
            )
        }
        for resource_entry in read_directory(&directory)? {
            if resource_entry.file_type()?.is_symlink() || !resource_entry.file_type()?.is_dir() {
                bail!(
                    "unsafe preparation resource lease root `{}`",
                    resource_entry.path().display()
                )
            }
            let resource_id = resource_entry.file_name().to_string_lossy().into_owned();
            validate_component(&resource_id).with_context(|| {
                format!("invalid preparation resource lease resource `{resource_id}`")
            })?;
            for lease_entry in read_directory(&resource_entry.path())? {
                if lease_entry.file_type()?.is_symlink() || !lease_entry.file_type()?.is_file() {
                    bail!(
                        "unsafe preparation resource lease entry `{}`",
                        lease_entry.path().display()
                    )
                }
                let file_name = lease_entry.file_name().to_string_lossy().into_owned();
                let Some(lease_token) = file_name.strip_suffix(".json") else {
                    bail!("preparation resource lease entry must be JSON: `{file_name}`")
                };
                validate_component(lease_token)?;
                let relative =
                    format!("runs/{run_id}/preparation_resource_leases/{resource_id}/{file_name}");
                let data = self.read_file(&lease_entry.path(), &relative)?;
                let lease: FmsPreparationResourceLease = parse_json(&data, &relative)?;
                lease.validate()?;
                if lease.run_id != run_id
                    || lease.resource_id != resource_id
                    || lease.lease_token != lease_token
                    || lease.relative_path()? != relative
                {
                    bail!(
                        "preparation resource lease `{relative}` contains mismatched path identity"
                    )
                }
            }
        }
        Ok(())
    }

    fn walk_scheduler_pools_dir(&mut self) -> Result<()> {
        let directory = self.root.join("scheduler_pools");
        if !directory.exists() {
            return Ok(());
        }
        for entry in read_directory(&directory)? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!("unknown scheduler pool checkpoint entry `{name}`");
            }
            let relative = format!("scheduler_pools/{name}");
            let data = self.read_file(&entry.path(), &relative)?;
            if let Some(pool_id) = name.strip_suffix(".preparation-resources.json") {
                validate_component(pool_id)?;
                let pool: FmsPreparationResourcePool = parse_json(&data, &relative)?;
                pool.validate()?;
                if pool.pool_id != pool_id {
                    bail!("preparation resource pool `{relative}` has mismatched path identity");
                }
            } else if let Some(pool_id) = name.strip_suffix(".preparation.json") {
                validate_component(pool_id)?;
                let checkpoint: FmsSchedulerPoolCheckpoint = parse_json(&data, &relative)?;
                checkpoint.validate()?;
                if checkpoint.pool_id != pool_id
                    || checkpoint.run_source != FmsSchedulerRunSource::Store
                {
                    bail!(
                        "preparation scheduler pool checkpoint `{relative}` has mismatched path identity"
                    );
                }
            } else if let Some(pool_id) = name.strip_suffix(".resources.json") {
                validate_component(pool_id)?;
                let pool: FmsSchedulerResourcePool = parse_json(&data, &relative)?;
                pool.validate()?;
                if pool.pool_id != pool_id {
                    bail!("scheduler resource pool `{relative}` has mismatched path identity");
                }
            } else if let Some(pool_id) = name.strip_suffix(".json") {
                validate_component(pool_id)?;
                let checkpoint: FmsSchedulerPoolCheckpoint = parse_json(&data, &relative)?;
                checkpoint.validate()?;
                if checkpoint.pool_id != pool_id {
                    bail!("scheduler pool checkpoint `{relative}` has mismatched path identity");
                }
            } else {
                bail!("unknown scheduler pool checkpoint entry `{name}`");
            }
        }
        Ok(())
    }

    fn walk_live_command_journals_dir(&mut self) -> Result<()> {
        let directory = self.root.join("live_command_journals");
        if !directory.exists() {
            return Ok(());
        }
        reject_link_chain(&self.root, "live_command_journals")?;
        for session_entry in read_directory(&directory)? {
            let session_id = session_entry.file_name().to_string_lossy().into_owned();
            validate_component(&session_id)?;
            reject_link_chain(&self.root, &format!("live_command_journals/{session_id}"))?;
            if session_entry.file_type()?.is_symlink() || !session_entry.file_type()?.is_dir() {
                bail!("live command journal session entry must be a directory: `{session_id}`");
            }

            let session_directory = session_entry.path();
            let generations_directory = session_directory.join("generations");
            let current_path = session_directory.join("CURRENT");
            let mut published_generation = None;
            for entry in read_directory(&session_directory)? {
                let name = entry.file_name().to_string_lossy().into_owned();
                match name.as_str() {
                    "CURRENT" => {
                        if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                            bail!("live command journal CURRENT must be a regular file");
                        }
                        let relative = format!("live_command_journals/{session_id}/CURRENT");
                        let generation =
                            String::from_utf8(self.read_file(&current_path, &relative)?)
                                .context("live command journal CURRENT must contain UTF-8")?
                                .trim()
                                .to_string();
                        validate_component(&generation)?;
                        if !generation.starts_with("generation-") {
                            bail!("live command journal CURRENT has an invalid generation");
                        }
                        published_generation = Some(generation);
                    }
                    "generations" => {
                        reject_link_chain(
                            &self.root,
                            &format!("live_command_journals/{session_id}/generations"),
                        )?;
                        if entry.file_type()?.is_symlink() || !entry.file_type()?.is_dir() {
                            bail!("live command journal generations must be a directory");
                        }
                    }
                    _ => bail!("unknown live command journal session entry `{name}`"),
                }
            }

            if generations_directory.exists() {
                for generation_entry in read_directory(&generations_directory)? {
                    let file_name = generation_entry.file_name().to_string_lossy().into_owned();
                    if generation_entry.file_type()?.is_symlink()
                        || !generation_entry.file_type()?.is_file()
                    {
                        bail!("live command journal generation must be a regular file");
                    }
                    let Some(generation) = file_name.strip_suffix(".json") else {
                        bail!("live command journal generation must use the .json extension");
                    };
                    validate_component(generation)?;
                    if !generation.starts_with("generation-") {
                        bail!("live command journal has an invalid generation `{file_name}`");
                    }
                    let relative =
                        format!("live_command_journals/{session_id}/generations/{file_name}");
                    self.read_file(&generation_entry.path(), &relative)?;
                }
            }

            if let Some(generation) = published_generation {
                let published_path = generations_directory.join(format!("{generation}.json"));
                if !published_path.is_file() {
                    bail!("live command journal CURRENT points to a missing generation");
                }
            }
        }
        Ok(())
    }

    fn walk_run_worker_process_exit_receipts(
        &mut self,
        run_dir: &Path,
        run_id: &str,
    ) -> Result<()> {
        let directory = run_dir.join("worker_process_exit_receipts");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run worker_process_exit_receipts path is not a directory: {}",
                directory.display()
            )
        }
        for entry in read_directory(&directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!(
                    "unsafe worker process exit receipt entry `{}`",
                    entry.path().display()
                )
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(receipt_id) = file_name.strip_suffix(".json") else {
                bail!("worker process exit receipt entry must be JSON: `{file_name}`")
            };
            validate_component(receipt_id)?;
            let relative = format!("runs/{run_id}/worker_process_exit_receipts/{file_name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let receipt: FmsWorkerProcessExitReceipt = parse_json(&data, &relative)?;
            if receipt.relative_path()? != relative {
                bail!("worker process exit receipt `{relative}` contains mismatched path identity")
            }
        }
        Ok(())
    }

    fn walk_run_preparation_process_exit_receipts(
        &mut self,
        run_dir: &Path,
        run_id: &str,
    ) -> Result<()> {
        let directory = run_dir.join("preparation_process_exit_receipts");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run preparation_process_exit_receipts path is not a directory: {}",
                directory.display()
            )
        }
        for entry in read_directory(&directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!(
                    "unsafe preparation process exit receipt entry `{}`",
                    entry.path().display()
                )
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(receipt_id) = file_name.strip_suffix(".json") else {
                bail!("preparation process exit receipt entry must be JSON: `{file_name}`")
            };
            validate_component(receipt_id)?;
            let relative = format!("runs/{run_id}/preparation_process_exit_receipts/{file_name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let receipt: FmsPreparationProcessExitReceipt = parse_json(&data, &relative)?;
            if receipt.relative_path()? != relative {
                bail!(
                    "preparation process exit receipt `{relative}` contains mismatched path identity"
                )
            }
        }
        Ok(())
    }

    fn walk_run_preparation_process_launches(
        &mut self,
        run_dir: &Path,
        run_id: &str,
    ) -> Result<()> {
        let directory = run_dir.join("preparation_process_launches");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run preparation_process_launches path is not a directory: {}",
                directory.display()
            )
        }
        for entry in read_directory(&directory)? {
            if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                bail!(
                    "unsafe preparation process launch entry `{}`",
                    entry.path().display()
                )
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let Some(launch_id) = file_name.strip_suffix(".json") else {
                bail!("preparation process launch entry must be JSON: `{file_name}`")
            };
            validate_component(launch_id)?;
            let relative = format!("runs/{run_id}/preparation_process_launches/{file_name}");
            let data = self.read_file(&entry.path(), &relative)?;
            let launch: FmsPreparationProcessLaunch = parse_json(&data, &relative)?;
            if launch.relative_path()? != relative {
                bail!("preparation process launch `{relative}` contains mismatched path identity")
            }
        }
        Ok(())
    }

    fn walk_run_coordinator_journal(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let root = run_dir.join("coordinator_journal");
        if !root.exists() {
            return Ok(());
        }
        if !root.is_dir() {
            bail!(
                "run coordinator_journal path is not a directory: {}",
                root.display()
            )
        }
        for direction in [
            FmsCoordinatorJournalDirection::Command,
            FmsCoordinatorJournalDirection::Event,
        ] {
            let directory = root.join(direction.as_str());
            if !directory.exists() {
                continue;
            }
            if !directory.is_dir() {
                bail!("coordinator journal stream is not a directory")
            }
            let mut sequences = Vec::new();
            for entry in read_directory(&directory)? {
                if entry.file_type()?.is_symlink() || !entry.file_type()?.is_file() {
                    bail!(
                        "unsafe coordinator journal entry `{}`",
                        entry.path().display()
                    )
                }
                let file_name = entry.file_name().to_string_lossy().into_owned();
                let Some(entry_id) = file_name.strip_suffix(".json") else {
                    bail!("coordinator journal entry must be JSON: `{file_name}`")
                };
                validate_component(entry_id)?;
                let relative = format!(
                    "runs/{run_id}/coordinator_journal/{}/{file_name}",
                    direction.as_str()
                );
                let data = self.read_file(&entry.path(), &relative)?;
                let journal: crate::types::FmsCoordinatorJournalEntry =
                    parse_json(&data, &relative)?;
                journal.validate()?;
                if journal.run_id != run_id
                    || journal.direction != direction
                    || journal.entry_id != entry_id
                {
                    bail!("coordinator journal `{relative}` contains mismatched path identity")
                }
                sequences.push(journal);
            }
            validate_journal_streams(&sequences)?;
        }
        Ok(())
    }

    fn walk_run_artifacts(&mut self, run_dir: &Path, run_id: &str) -> Result<()> {
        let directory = run_dir.join("artifacts");
        if !directory.exists() {
            return Ok(());
        }
        if !directory.is_dir() {
            bail!(
                "run artifacts path is not a directory: {}",
                directory.display()
            )
        }
        self.walk_arbitrary_files(&directory, &format!("runs/{run_id}/artifacts"))
    }

    fn walk_arbitrary_files(&mut self, directory: &Path, prefix: &str) -> Result<()> {
        for entry in read_directory(directory)? {
            if entry.file_type()?.is_symlink() {
                bail!(
                    "symlink under session artifacts: {}",
                    entry.path().display()
                )
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("{prefix}/{name}");
            if entry.file_type()?.is_dir() {
                self.walk_arbitrary_files(&entry.path(), &relative)?;
            } else if entry.file_type()?.is_file() {
                self.read_file(&entry.path(), &relative)?;
            } else {
                bail!("unsupported session artifact entry `{relative}`")
            }
        }
        Ok(())
    }

    fn walk_session_file(&mut self, relative: &str) -> Result<()> {
        let path = self.root.join(relative);
        let data = self.read_file(&path, relative)?;
        let session: FmsSessionManifest = parse_json(&data, relative)?;
        validate_session(&session, relative)?;
        self.walk_session_roots(&session)
    }

    fn walk_session_roots(&mut self, session: &FmsSessionManifest) -> Result<()> {
        for run_ref in &session.run_refs {
            validate_file_ref(run_ref)
                .with_context(|| format!("invalid session run ref `{run_ref}`"))?;
            let Some(run_id) = run_ref
                .strip_prefix("runs/")
                .and_then(|value| value.strip_suffix("/run_manifest.json"))
            else {
                bail!("session run ref is not a run manifest: `{run_ref}`")
            };
            validate_component(run_id)?;
            let run_path = self.root.join(run_ref);
            if !run_path.exists() {
                self.missing(format!(
                    "session references missing run manifest `{run_ref}`"
                ))?;
                continue;
            }
            self.walk_run_file(run_ref, run_id)?;
        }
        for batch_ref in &session.batch_refs {
            let batch_id = batch_ref
                .strip_prefix("batches/")
                .and_then(|value| value.strip_suffix("/batch_intent.json"))
                .context("validated session batch ref lost its identity")?;
            let path = self.root.join(batch_ref);
            if !path.exists() {
                self.missing(format!(
                    "session references missing batch intent `{batch_ref}`"
                ))?;
                continue;
            }
            self.walk_batch_intent_file(&path, batch_id)?;
        }
        Ok(())
    }

    fn walk_run_file(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        if !self.seen_files.insert(relative.to_string()) {
            return Ok(());
        }
        let path = self.root.join(relative);
        let data = self.read_file(&path, relative)?;
        let run: FmsRunManifest = parse_json(&data, relative)?;
        if run.run_id != expected_run_id {
            bail!(
                "run manifest `{relative}` contains mismatched run_id `{}`",
                run.run_id
            )
        }
        validate_component(&run.run_id)?;
        self.follow_run_reference(run.plan_ref.as_deref(), relative)?;
        self.follow_run_reference(run.live_state_ref.as_deref(), relative)?;
        if let Some(reference) = run.latest_checkpoint_ref.as_deref() {
            self.follow_checkpoint_reference(reference, relative)?;
        }
        if let Some(reference) = run.artifact_index_ref.as_deref() {
            self.follow_reference(reference, relative, ReferenceKind::ArtifactIndex)?;
        }
        Ok(())
    }

    fn walk_run_intent_file(&mut self, path: &Path, expected_run_id: &str) -> Result<()> {
        let relative = format!("runs/{expected_run_id}/run_intent.json");
        let data = self.read_file(path, &relative)?;
        let intent: FmsRunIntent = parse_json(&data, &relative)?;
        intent.validate()?;
        if intent.run_id != expected_run_id {
            bail!(
                "run intent `{relative}` contains mismatched run_id `{}`",
                intent.run_id
            )
        }
        if let Some(object_ref) = intent.definition_object_ref.as_deref() {
            self.follow_store_object_ref(object_ref, &relative, "run definition")?;
        }
        if let Some(object_ref) = intent.study_object_ref.as_deref() {
            self.follow_store_object_ref(object_ref, &relative, "run study")?;
        }
        if let Some(object_ref) = intent.study_catalog_object_ref.as_deref() {
            self.follow_store_object_ref(object_ref, &relative, "run study catalog")?;
        }
        for object_ref in intent.asset_object_refs.values() {
            self.follow_store_object_ref(object_ref, &relative, "run asset")?;
        }
        Ok(())
    }

    fn walk_run_catalog_file(&mut self, path: &Path, expected_run_id: &str) -> Result<()> {
        let relative = format!("runs/{expected_run_id}/run_catalog.json");
        let data = self.read_file(path, &relative)?;
        let catalog: FmsRunCatalog = parse_json(&data, &relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!(
                "run catalog `{relative}` contains mismatched run_id `{}`",
                catalog.run_id
            )
        }
        Ok(())
    }

    fn walk_artifact_catalog_file(&mut self, path: &Path, expected_run_id: &str) -> Result<()> {
        let relative = format!("runs/{expected_run_id}/artifact_catalog.json");
        let data = self.read_file(path, &relative)?;
        let catalog: FmsArtifactCatalog = parse_json(&data, &relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!(
                "artifact catalog `{relative}` contains mismatched run_id `{}`",
                catalog.run_id
            )
        }
        let mut terminal_bindings = std::collections::BTreeSet::new();
        let mut frozen_bindings = std::collections::BTreeSet::new();
        for entry in catalog.entries.iter().filter(|entry| entry.artifact_type == "study_output_manifest"
            && entry.status == crate::types::FmsArtifactStatus::Published)
        {
            let reference = entry.object_ref.as_deref().context("published study manifest has no object")?;
            let bytes = crate::repository_path::read_bounded_regular_file(&self.root,
                &format!("objects/sha256/{reference}"), crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize)?;
            if crate::cas::hex_sha256(&bytes) != reference || entry.content_sha256 != reference {
                bail!("published study manifest CAS hash differs");
            }
            terminal_bindings.extend(crate::typed_documents::inspect_terminal_publication(&bytes, entry, &catalog,
                |reference, budget| crate::repository_path::read_bounded_regular_file(&self.root,
                    &format!("objects/sha256/{reference}"), usize::try_from(budget)?))?);
            frozen_bindings.extend(crate::typed_documents::inspect_published_frozen_outputs(&bytes, entry, &catalog, |reference, budget| {
                let bytes = crate::repository_path::read_bounded_regular_file(&self.root,
                    &format!("objects/sha256/{reference}"), usize::try_from(budget)?)?;
                Ok(bytes)
            })?);
            let study_manifest = crate::typed_documents::read_study_manifest_projection(&bytes)?;
            for output in &study_manifest.outputs {
                if !crate::modal_eigen_manifest_refs::is_modal_eigen_manifest_codec(
                    &output.codec_id,
                    &output.codec_version,
                )? {
                    continue;
                }
                self.follow_store_object_ref(&output.object_ref, &relative, "modal eigen manifest")?;
                let modal_rel = format!("objects/sha256/{}", output.object_ref);
                if !self.root.join(&modal_rel).exists() {
                    continue;
                }
                let modal_bytes = crate::repository_path::read_bounded_regular_file(
                    &self.root,
                    &modal_rel,
                    crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
                )?;
                if crate::cas::hex_sha256(&modal_bytes) != output.object_ref {
                    bail!(
                        "CAS SHA-256 mismatch for modal eigen manifest `{}`",
                        output.object_ref
                    );
                }
                let member_refs =
                    crate::modal_eigen_manifest_refs::extract_verified_member_refs_for_study_output(
                        &modal_bytes,
                        &study_manifest,
                        output,
                    )?;
                for (member_ref, member_len) in member_refs {
                    self.follow_store_object_ref_with_length(
                        &member_ref,
                        Some(member_len),
                        &relative,
                        "modal eigen manifest member",
                    )?;
                }
            }
        }
        for entry in &catalog.entries {
            let new_family = matches!(entry.artifact_type.as_str(), "accepted_primary_carrier"
                | "output_history_index" | "output_history_page" | "output_history_sample");
            if new_family && !terminal_bindings.contains(&entry.artifact_id) {
                bail!("new terminal artifact has no complete published V4 owner");
            }
            if let Some(reference) = entry.object_ref.as_deref() {
                if frozen_bindings.contains(&entry.artifact_id) || (terminal_bindings.contains(&entry.artifact_id)
                    && (new_family || matches!(entry.artifact_type.as_str(), "study_output_manifest" | "observation_state_snapshot" | "observation_terminal_state"))) {
                    self.add_object(reference);
                } else { self.follow_store_object_ref(reference, &relative, "artifact catalog")?; }
            }
        }
        Ok(())
    }

    fn walk_preparation_receipt_file(&mut self, path: &Path, expected_run_id: &str) -> Result<()> {
        let relative = format!("runs/{expected_run_id}/preparation_receipt.json");
        let data = self.read_file(path, &relative)?;
        let receipt: FmsPreparationReceipt = parse_json(&data, &relative)?;
        receipt.validate()?;
        if receipt.run_id != expected_run_id {
            bail!(
                "preparation receipt `{relative}` contains mismatched run_id `{}`",
                receipt.run_id
            )
        }
        Ok(())
    }

    fn walk_task_preparation_receipts(
        &mut self,
        run_path: &Path,
        expected_run_id: &str,
    ) -> Result<()> {
        let directory = run_path.join("task_preparation_receipts");
        crate::repository_path::reject_link(&directory)?;
        if !directory.exists() {
            return Ok(());
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!(
                "unsafe task preparation receipt directory `{}`",
                directory.display()
            );
        }
        let entries = read_directory(&directory)?;
        if entries.is_empty() {
            return Ok(());
        }
        let catalog_relative = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_data = self.read_json(&catalog_relative)?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("task preparation receipt catalog identity does not match run path");
        }
        let intent_relative = format!("runs/{expected_run_id}/run_intent.json");
        let intent_data = self.read_json(&intent_relative)?;
        let intent: FmsRunIntent = parse_json(&intent_data, &intent_relative)?;
        intent.validate()?;
        for entry in entries {
            crate::repository_path::reject_link(&entry.path())?;
            if !entry.file_type()?.is_file() {
                bail!("task preparation receipt entry must be a file");
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("runs/{expected_run_id}/task_preparation_receipts/{file_name}");
            let data = self.read_json(&relative)?;
            let receipt: FmsTaskPreparationReceipt = parse_json(&data, &relative)?;
            if receipt.relative_path()? != relative {
                bail!("task preparation receipt path identity mismatch");
            }
            receipt.validate_for_catalog(&catalog)?;
            receipt.validate_for_run_intent(&intent)?;
        }
        Ok(())
    }

    /// Prepared-state observation records root their CAS field payloads.
    fn walk_task_prepared_observations(
        &mut self,
        run_path: &Path,
        expected_run_id: &str,
    ) -> Result<()> {
        let directory = run_path.join("task_prepared_observations");
        crate::repository_path::reject_link(&directory)?;
        if !directory.exists() {
            return Ok(());
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!(
                "unsafe task prepared observation directory `{}`",
                directory.display()
            );
        }
        for entry in read_directory(&directory)? {
            crate::repository_path::reject_link(&entry.path())?;
            if !entry.file_type()?.is_file() {
                bail!("task prepared observation entry must be a file");
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let relative = format!("runs/{expected_run_id}/task_prepared_observations/{file_name}");
            let data = self.read_json(&relative)?;
            let record: FmsTaskPreparedObservation = parse_json(&data, &relative)?;
            if record.relative_path()? != relative {
                bail!("task prepared observation path identity mismatch");
            }
            for object_ref in record.object_refs() {
                self.add_object(object_ref);
            }
        }
        Ok(())
    }

    fn walk_accepted_stage_preparation_receipts(
        &mut self,
        run_path: &Path,
        expected_run_id: &str,
    ) -> Result<()> {
        let directory = run_path.join("accepted_stage_preparation_receipts");
        crate::repository_path::reject_link(&directory)?;
        if !directory.exists() {
            return Ok(());
        }
        let metadata = fs::symlink_metadata(&directory)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!(
                "unsafe accepted stage preparation receipt directory `{}`",
                directory.display()
            );
        }
        let entries = read_directory(&directory)?;
        if entries.is_empty() {
            return Ok(());
        }
        let catalog_relative = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_data = self.read_json(&catalog_relative)?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("accepted stage receipt catalog identity does not match run path");
        }
        let intent_relative = format!("runs/{expected_run_id}/run_intent.json");
        let intent_data = self.read_json(&intent_relative)?;
        let intent: FmsRunIntent = parse_json(&intent_data, &intent_relative)?;
        intent.validate()?;
        for entry in entries {
            crate::repository_path::reject_link(&entry.path())?;
            if !entry.file_type()?.is_file() {
                bail!("accepted stage preparation receipt entry must be a file");
            }
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let relative =
                format!("runs/{expected_run_id}/accepted_stage_preparation_receipts/{file_name}");
            let data = self.read_json(&relative)?;
            let stage: FmsAcceptedStagePreparationReceipt = parse_json(&data, &relative)?;
            if stage.relative_path()? != relative {
                bail!("accepted stage preparation receipt path identity mismatch");
            }
            let task_relative = format!(
                "runs/{expected_run_id}/task_preparation_receipts/{}.json",
                stage.task_id
            );
            let task_data = self.read_json(&task_relative)?;
            let task: FmsTaskPreparationReceipt = parse_json(&task_data, &task_relative)?;
            if task.relative_path()? != task_relative || !stage.matches_task_receipt(&task) {
                bail!("accepted stage preparation receipt does not match its task receipt");
            }
            task.validate_for_catalog(&catalog)?;
            task.validate_for_run_intent(&intent)?;
        }
        Ok(())
    }

    fn walk_run_task_cancellations(&mut self, run_path: &Path, run_id: &str) -> Result<()> {
        let root = run_path.join("task_cancellation_intents");
        match fs::symlink_metadata(&root) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("reading cancellation intent directory"),
            Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
                bail!("unsafe cancellation intent directory")
            }
            Ok(_) => {}
        }
        let catalog_ref = format!("runs/{run_id}/run_catalog.json");
        let catalog: FmsRunCatalog = parse_json(
            &self.read_file(&run_path.join("run_catalog.json"), &catalog_ref)?,
            &catalog_ref,
        )?;
        catalog.validate()?;
        if catalog.run_id != run_id {
            bail!("cancellation intent catalog belongs to another run");
        }
        for entry in read_directory(&root)? {
            crate::repository_path::reject_link(&entry.path())?;
            if !entry.file_type()?.is_file() {
                bail!("cancellation intent must be a regular file");
            }
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF8 cancellation intent filename"))?;
            let task_id = name
                .strip_suffix(".json")
                .context("cancellation intent must be JSON")?;
            validate_component(task_id)?;
            let relative = format!("runs/{run_id}/task_cancellation_intents/{name}");
            let data = crate::repository_path::read_bounded_regular_file(
                &self.root,
                &relative,
                256 * 1024,
            )?;
            let record: crate::FmsTaskCancellationIntent = parse_json(&data, &relative)?;
            record.validate()?;
            validate_cancellation_catalog_identity(&record, &catalog, run_id, task_id)?;
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_run_task_admissions(&mut self, run_path: &Path, expected_run_id: &str) -> Result<()> {
        let root = run_path.join("task_admissions");
        crate::repository_path::reject_link(&root)?;
        if !root.exists() {
            return Ok(());
        }
        let metadata = fs::symlink_metadata(&root)?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            bail!("unsafe task admission directory `{}`", root.display());
        }
        let task_dirs = read_directory(&root)?;
        if task_dirs.is_empty() {
            return Ok(());
        }
        let catalog_relative = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_path = run_path.join("run_catalog.json");
        let catalog_data = self.read_file(&catalog_path, &catalog_relative)?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("task admission catalog identity does not match run path");
        }
        for task_dir in task_dirs {
            crate::repository_path::reject_link(&task_dir.path())?;
            if !task_dir.file_type()?.is_dir() {
                bail!("task admission task entry must be a directory");
            }
            let task_id = task_dir.file_name().to_string_lossy().into_owned();
            validate_component(&task_id)?;
            for entry in read_directory(&task_dir.path())? {
                crate::repository_path::reject_link(&entry.path())?;
                if !entry.file_type()?.is_file() {
                    bail!("task admission record must be a regular file");
                }
                let file_name = entry.file_name().to_string_lossy().into_owned();
                let Some(attempt_id) = file_name.strip_suffix(".json") else {
                    bail!("task admission record must be JSON: `{file_name}`");
                };
                validate_component(attempt_id)?;
                let relative =
                    format!("runs/{expected_run_id}/task_admissions/{task_id}/{file_name}");
                let data = self.read_file(&entry.path(), &relative)?;
                let record: FmsTaskAdmissionRecord = parse_json(&data, &relative)?;
                record.validate()?;
                if record.lease.run_id != expected_run_id
                    || record.task.task_id != task_id
                    || record.lease.attempt_id != attempt_id
                {
                    bail!("task admission identity does not match its path");
                }
                if let Some(snapshot) = &record.resolved_inputs_snapshot {
                    let context_ref = if let Some(binding) = &snapshot.frozen_stage_context {
                        let reference = binding.get("context_object_ref").and_then(serde_json::Value::as_str)
                            .context("admitted frozen context has no object")?;
                        let bytes = crate::repository_path::read_bounded_regular_file(&self.root,
                            &format!("objects/sha256/{reference}"), crate::typed_documents::MAX_FROZEN_OUTPUT_BYTES as usize)?;
                        crate::typed_documents::inspect_admitted_frozen_context(binding, &bytes)?;
                        self.add_object(reference); Some(reference)
                    } else { None };
                    for object_ref in snapshot.object_refs()? {
                        if Some(object_ref.as_str()) == context_ref { continue; }
                        self.follow_store_object_ref(
                            &object_ref,
                            &relative,
                            "task admission resolved input",
                        )?;
                    }
                }
                let current = catalog
                    .tasks
                    .iter()
                    .find(|task| task.task_id == task_id)
                    .context("task admission target is missing from the run catalog")?;
                if current.input_fingerprint != record.task.input_fingerprint {
                    bail!("task admission input fingerprint differs from the run catalog");
                }
            }
        }
        Ok(())
    }

    fn follow_run_reference(&mut self, reference: Option<&str>, source: &str) -> Result<()> {
        let Some(reference) = reference else {
            return Ok(());
        };
        self.follow_reference(reference, source, ReferenceKind::Unknown)
    }

    fn follow_checkpoint_reference(&mut self, reference: &str, source: &str) -> Result<()> {
        validate_file_ref(reference)
            .with_context(|| format!("invalid checkpoint reference `{reference}` in `{source}`"))?;
        let Some(rest) = reference.strip_prefix("runs/") else {
            return self.follow_reference(reference, source, ReferenceKind::Unknown);
        };
        let Some((run_id, checkpoint_id)) = rest
            .strip_suffix("/checkpoint.json")
            .and_then(|value| value.split_once("/checkpoints/"))
        else {
            return self.follow_reference(reference, source, ReferenceKind::Unknown);
        };
        self.walk_checkpoint_file(reference, run_id, checkpoint_id)
    }

    fn walk_checkpoint_file(
        &mut self,
        relative: &str,
        expected_run_id: &str,
        expected_checkpoint_id: &str,
    ) -> Result<()> {
        if !self.seen_checkpoints.insert(relative.to_string()) {
            return Ok(());
        }
        let path = self.root.join(relative);
        let data = self.read_file(&path, relative)?;
        let checkpoint: FmsCheckpoint = parse_json(&data, relative)?;
        validate_checkpoint(
            &checkpoint,
            expected_run_id,
            expected_checkpoint_id,
            relative,
        )?;
        self.walk_checkpoint_value(&checkpoint, relative)
    }

    fn walk_checkpoint_value(&mut self, checkpoint: &FmsCheckpoint, relative: &str) -> Result<()> {
        self.report.checkpoint_count = self.report.checkpoint_count.saturating_add(1);
        let warning_count_before_checkpoint = self.report.warnings.len();
        self.follow_reference(
            &checkpoint.common_state_ref,
            relative,
            ReferenceKind::CommonState,
        )?;
        self.validate_checkpoint_common_state(checkpoint, relative)?;
        let warning_count_after_common_state = self.report.warnings.len();
        let warning_count_before_restart = self.report.warnings.len();
        for (reference, kind) in [
            (
                checkpoint.integrator_ref.as_deref(),
                ReferenceKind::IntegratorPayload,
            ),
            (checkpoint.rng_ref.as_deref(), ReferenceKind::RngPayload),
            (
                checkpoint.backend_state_ref.as_deref(),
                ReferenceKind::BackendState,
            ),
        ] {
            if let Some(reference) = reference {
                validate_checkpoint_payload_ref(&checkpoint, reference, relative)?;
                self.follow_reference(reference, relative, kind)?;
            }
        }
        self.follow_composite_checkpoint_outputs(checkpoint, relative)?;
        let restart_complete = if warning_count_after_common_state
            == warning_count_before_checkpoint
            && self.report.warnings.len() == warning_count_before_restart
            && (checkpoint.integrator_ref.is_some()
                || checkpoint.rng_ref.is_some()
                || checkpoint.backend_state_ref.is_some())
        {
            self.report.restart_payload_count = self.report.restart_payload_count.saturating_add(1);
            true
        } else {
            false
        };
        let mut primary_complete = false;
        for field in &checkpoint.field_refs {
            validate_object_ref(&field.tensor_descriptor_ref)
                .with_context(|| format!("invalid tensor descriptor ref in `{relative}`"))?;
            self.add_object(&field.tensor_descriptor_ref);
            let descriptor_ref = &field.tensor_descriptor_ref;
            reject_link_chain(&self.root, &format!("objects/sha256/{descriptor_ref}"))?;
            let descriptor_path = self.root.join("objects/sha256").join(descriptor_ref);
            if !descriptor_path.exists() {
                self.missing(format!(
                    "checkpoint `{relative}` references missing tensor descriptor `{descriptor_ref}`"
                ))?;
                continue;
            }
            // Store and archive callers validate the descriptor bytes through
            // their respective readers; this hook only records its transitives.
            let warning_count_before_field = self.report.warnings.len();
            let payload_complete = self.follow_descriptor_reference(descriptor_ref, relative)?;
            if field.role == FieldRole::Primary && payload_complete {
                primary_complete |= warning_count_before_field == self.report.warnings.len();
                self.report.primary_payload_count =
                    self.report.primary_payload_count.saturating_add(1);
            }
        }
        self.report.checkpoint_status.insert(
            relative.to_string(),
            CheckpointPayloadStatus {
                primary: primary_complete
                    && warning_count_after_common_state == warning_count_before_checkpoint,
                restart: restart_complete,
            },
        );
        Ok(())
    }

    fn follow_composite_checkpoint_outputs(&mut self, checkpoint: &FmsCheckpoint, source: &str) -> Result<()> {
        let Some(reference) = checkpoint.backend_state_ref.as_deref() else { return Ok(()); };
        let relative = if is_object_ref(reference) { format!("objects/sha256/{reference}") } else { reference.to_string() };
        reject_link_chain(&self.root, &relative)?;
        let path = self.root.join(&relative);
        if !path.exists() { return Ok(()); } // The existing reference walker records missing state.
        let payload: BackendStatePayload = parse_json(&fs::read(path)?, &relative)?;
        let Some(projection) = crate::typed_documents::composite_checkpoint_storage_projection(&payload)
            .map_err(anyhow::Error::msg)? else { return Ok(()); };
        let Some(binding) = projection.manifest.as_ref() else { return Ok(()); };
        let catalog_ref = format!("runs/{}/artifact_catalog.json", checkpoint.run_id);
        let catalog_bytes = crate::repository_path::read_bounded_regular_file(
            &self.root, &catalog_ref, crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize)?;
        self.report.file_refs.insert(catalog_ref.clone());
        let catalog: FmsArtifactCatalog = parse_json(&catalog_bytes, &catalog_ref)?;
        let manifest_ref = format!("objects/sha256/{}", binding.object_ref);
        let bytes = crate::repository_path::read_bounded_regular_file(
            &self.root, &manifest_ref, crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize)?;
        if crate::cas::hex_sha256(&bytes) != binding.object_ref { bail!("composite output manifest CAS SHA-256 mismatch"); }
        let manifest = parse_json(&bytes, &manifest_ref)?;
        for object_ref in crate::typed_documents::composite_manifest_object_refs(&projection, checkpoint, &catalog, &manifest)? {
            self.add_object(&object_ref);
            let relative = format!("objects/sha256/{object_ref}");
            reject_link_chain(&self.root, &relative)?;
            let path = self.root.join(&relative);
            if !path.exists() {
                self.missing(format!("composite output `{source}` references missing object `{object_ref}`"))?;
            } else {
                // Output tensors stay streamed; only the bounded manifest is decoded.
                crate::cas::verified_file_length(&path, &object_ref)?;
            }
        }
        Ok(())
    }

    fn follow_descriptor_reference(&mut self, descriptor_ref: &str, source: &str) -> Result<bool> {
        let path = self
            .root
            .join("objects")
            .join("sha256")
            .join(descriptor_ref);
        reject_link_chain(&self.root, &format!("objects/sha256/{descriptor_ref}"))?;
        let data = fs::read(&path)
            .with_context(|| format!("reading tensor descriptor `{descriptor_ref}`"))?;
        if crate::cas::hex_sha256(&data) != descriptor_ref {
            bail!("CAS SHA-256 mismatch for tensor descriptor `{descriptor_ref}`")
        }
        let descriptor: TensorDescriptor =
            parse_json(&data, &format!("objects/sha256/{descriptor_ref}"))?;
        validate_descriptor(&descriptor, descriptor_ref, source)?;
        for chunk in descriptor.chunks {
            if !self.add_chunk(&chunk.object_ref, chunk.length, source)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn add_chunk(
        &mut self,
        object_ref: &str,
        expected_length: usize,
        source: &str,
    ) -> Result<bool> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid tensor chunk ref in `{source}`"))?;
        self.add_object(object_ref);
        let path = self.root.join("objects/sha256").join(object_ref);
        reject_link_chain(&self.root, &format!("objects/sha256/{object_ref}"))?;
        if !path.exists() {
            self.missing(format!(
                "checkpoint `{source}` references missing tensor chunk `{object_ref}`"
            ))?;
            return Ok(false);
        } else {
            let data =
                fs::read(&path).with_context(|| format!("reading tensor chunk `{object_ref}`"))?;
            if crate::cas::hex_sha256(&data) != object_ref {
                bail!("CAS SHA-256 mismatch for tensor chunk `{object_ref}`")
            }
            if data.len() != expected_length {
                bail!("tensor chunk `{object_ref}` length does not match its descriptor range")
            }
        }
        Ok(true)
    }

    fn follow_reference(
        &mut self,
        reference: &str,
        source: &str,
        kind: ReferenceKind,
    ) -> Result<()> {
        if is_object_ref(reference) {
            self.add_object(reference);
            let object_path = self.root.join("objects/sha256").join(reference);
            reject_link_chain(&self.root, &format!("objects/sha256/{reference}"))?;
            if !object_path.exists() {
                self.missing(format!(
                    "`{source}` references missing object `{reference}`"
                ))?;
            } else {
                let data = fs::read(&object_path)?;
                if crate::cas::hex_sha256(&data) != reference {
                    bail!("CAS SHA-256 mismatch for object `{reference}`")
                }
                self.follow_store_payload(&data, source, kind)?;
            }
            return Ok(());
        }
        validate_file_ref(reference)
            .with_context(|| format!("invalid reference `{reference}` in `{source}`"))?;
        self.report.file_refs.insert(reference.to_string());
        let path = self.root.join(reference);
        if !path.exists() {
            self.missing(format!("`{source}` references missing file `{reference}`"))?;
            return Ok(());
        }
        let data = self.read_file(&path, reference)?;
        self.follow_store_payload(&data, reference, kind)
    }

    fn follow_store_payload(
        &mut self,
        data: &[u8],
        source: &str,
        kind: ReferenceKind,
    ) -> Result<()> {
        match kind {
            ReferenceKind::CommonState => {
                let state: CommonSolverState = parse_json(data, source)?;
                if let Some(object_ref) = state.magnetization_ref {
                    self.follow_store_object_ref(&object_ref, source, "common state")?;
                }
            }
            ReferenceKind::ArtifactIndex => {
                let index: ArtifactIndex = parse_json(data, source)?;
                for entry in index.entries {
                    if let Some(object_ref) = entry.object_ref {
                        self.follow_store_object_ref(&object_ref, source, "artifact index")?;
                    }
                }
            }
            ReferenceKind::BackendState => {
                if validate_restart_payload(data, kind, source)? {
                    self.report.conservative(format!(
                        "opaque backend restart state `{source}` in backend_state payload requires conservative retention"
                    ));
                }
            }
            ReferenceKind::IntegratorPayload | ReferenceKind::RngPayload => {
                if validate_restart_payload(data, kind, source)? {
                    self.report.conservative(format!(
                        "opaque integrator restart payload `{source}` requires conservative retention"
                    ));
                }
            }
            ReferenceKind::Unknown => {
                // Opaque plan/live documents may carry CAS references that
                // this walker cannot interpret.  Retaining the file itself is
                // insufficient for a safe mark set, so GC/export stays
                // incomplete until the document schema gets a typed walker.
                self.report.mark_blocking_incomplete(format!(
                    "untyped session reference `{source}` requires conservative retention"
                ));
            }
        }
        Ok(())
    }

    fn validate_checkpoint_common_state(
        &mut self,
        checkpoint: &FmsCheckpoint,
        source: &str,
    ) -> Result<()> {
        let path = self.root.join(&checkpoint.common_state_ref);
        if !path.exists() {
            return Ok(());
        }
        let data = self.read_file(&path, &checkpoint.common_state_ref)?;
        let state: CommonSolverState = parse_json(&data, &checkpoint.common_state_ref)?;
        validate_common_state_identity(checkpoint, &state, source)
    }

    fn follow_store_object_ref(
        &mut self,
        object_ref: &str,
        source: &str,
        kind: &str,
    ) -> Result<()> {
        self.follow_store_object_ref_with_length(object_ref, None, source, kind)
    }

    fn follow_store_object_ref_with_length(
        &mut self,
        object_ref: &str,
        expected_length: Option<u64>,
        source: &str,
        kind: &str,
    ) -> Result<()> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid {kind} object reference in `{source}`"))?;
        self.add_object(object_ref);
        let object_path = self.root.join("objects/sha256").join(object_ref);
        reject_link_chain(&self.root, &format!("objects/sha256/{object_ref}"))?;
        if !object_path.exists() {
            self.missing(format!(
                "{kind} `{source}` references missing object `{object_ref}`"
            ))?;
        } else {
            let actual_length = crate::cas::verified_file_length(&object_path, object_ref)?;
            if let Some(expected) = expected_length {
                if actual_length != expected {
                    bail!(
                        "{kind} `{source}` object `{object_ref}` length mismatch: expected {expected}, found {actual_length}"
                    );
                }
            }
        }
        Ok(())
    }

    fn add_object(&mut self, object_ref: &str) {
        self.report.object_refs.insert(object_ref.to_string());
    }

    fn read_json(&mut self, relative: &str) -> Result<Vec<u8>> {
        validate_file_ref(relative)?;
        reject_link_chain(&self.root, relative)?;
        self.report.file_refs.insert(relative.to_string());
        self.seen_files.insert(relative.to_string());
        crate::repository_path::read_bounded_regular_file(
            &self.root,
            relative,
            crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize,
        )
        .with_context(|| format!("reading session JSON `{relative}`"))
    }

    fn read_file(&mut self, path: &Path, relative: &str) -> Result<Vec<u8>> {
        validate_file_ref(relative)?;
        reject_link_chain(&self.root, relative)?;
        self.report.file_refs.insert(relative.to_string());
        if !self.seen_files.insert(relative.to_string()) {
            return fs::read(path).with_context(|| format!("reading session file `{relative}`"));
        }
        fs::read(path).with_context(|| format!("reading session file `{relative}`"))
    }
}

#[derive(Debug, Clone, Copy)]
enum ReferenceKind {
    Unknown,
    CommonState,
    ArtifactIndex,
    BackendState,
    IntegratorPayload,
    RngPayload,
}

struct ArchiveWalker<'a> {
    documents: ArchiveDocuments<'a>,
    cas_root: Option<&'a Path>,
    mode: ReachabilityMode,
    report: ReachabilityReport,
    seen_checkpoints: HashSet<String>,
    tensor_descriptor_cache: Option<(String, TensorDescriptor)>,
    namespace_files: HashSet<String>,
    unclassified_paths: HashSet<String>,
}

impl<'a> ArchiveWalker<'a> {
    fn object_length(&self, object_ref: &str) -> Result<Option<u64>> {
        validate_object_ref(object_ref)?;
        let relative = format!("objects/sha256/{object_ref}");
        if let Some(root) = self.cas_root {
            reject_link_chain(root, &relative)?;
            let path = root.join(&relative);
            match fs::symlink_metadata(&path) {
                Ok(_) => {
                    return crate::cas::verified_file_length(&path, object_ref)
                        .with_context(|| {
                            format!("CAS SHA-256 verification failed for `{relative}`")
                        })
                        .map(Some);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            }
        }
        let Some(data) = self.documents.read(&relative)? else {
            return Ok(None);
        };
        if crate::cas::hex_sha256(&data) != object_ref {
            bail!("CAS SHA-256 mismatch for `{relative}`");
        }
        Ok(Some(u64::try_from(data.len())?))
    }

    /// Use the existing root-first archive reader policy with a bounded frame budget.
    fn study_object_document(&self, reference: &str, budget: u64) -> Result<Vec<u8>> {
        validate_object_ref(reference)?;
        let relative = format!("objects/sha256/{reference}");
        let bytes = if let Some(root) = self.cas_root {
            crate::repository_path::read_bounded_regular_file(root, &relative, usize::try_from(budget)?)?
        } else {
            let identity = self.documents.identity(&relative).context("study output archive object is absent")?;
            if identity.byte_count > budget { bail!("study output archive object exceeds decode budget"); }
            self.documents.read(&relative)?.context("study output archive object disappeared")?.into_owned()
        };
        if bytes.len() as u64 > budget || crate::cas::hex_sha256(&bytes) != reference {
            bail!("study output archive object exceeds budget or differs from its CAS hash");
        }
        Ok(bytes)
    }

    fn object_document(&self, object_ref: &str) -> Result<Vec<u8>> {
        let relative = format!("objects/sha256/{object_ref}");
        if let Some(root) = self.cas_root {
            use std::io::Read;
            const MAX_EXPORT_OBJECT_DOCUMENT_BYTES: u64 = 16 * 1024 * 1024;
            reject_link_chain(root, &relative)?;
            let mut data = Vec::new();
            fs::File::open(root.join(&relative))?
                .take(MAX_EXPORT_OBJECT_DOCUMENT_BYTES + 1)
                .read_to_end(&mut data)?;
            if data.len() as u64 > MAX_EXPORT_OBJECT_DOCUMENT_BYTES {
                bail!("structural CAS document `{object_ref}` exceeds export metadata budget");
            }
            if crate::cas::hex_sha256(&data) != object_ref {
                bail!("CAS SHA-256 mismatch for `{relative}`");
            }
            return Ok(data);
        }
        self.documents
            .read(&relative)?
            .map(|data| data.into_owned())
            .context("validated archive object disappeared")
    }

    fn walk_archive(&mut self) -> Result<ReachabilityReport> {
        self.validate_archive_namespace()?;
        self.walk_archive_live_snapshot()?;
        self.walk_archive_solutions()?;
        // A manual-start grant is control provenance, including before a run
        // manifest exists. It cannot be imported as an opaque JSON document.
        let release_names = self
            .documents
            .keys()
            .filter(|name| name.ends_with("/start_release.json"))
            .cloned()
            .collect::<Vec<_>>();
        for relative in release_names {
            let run_id = relative
                .strip_prefix("runs/")
                .and_then(|name| name.strip_suffix("/start_release.json"))
                .context("start release path is outside a run namespace")?;
            validate_component(run_id)?;
            let bytes = self
                .documents
                .read(&relative)?
                .context("start release disappeared")?;
            let release: crate::AcceptedRunStartRelease = parse_json(&bytes, &relative)?;
            let intent_relative = format!("runs/{run_id}/run_intent.json");
            let intent_bytes = self
                .documents
                .read(&intent_relative)?
                .context("start release requires its immutable owner run intent")?;
            let intent: FmsRunIntent = parse_json(&intent_bytes, &intent_relative)?;
            if intent.run_id != run_id {
                bail!("start release owner intent differs from the archive path");
            }
            release.validate_for(&intent)?;
            self.report.file_refs.insert(relative.clone());
            self.walk_run_intent(&intent_relative, run_id)?;
        }
        let has_accepted_provenance = self.documents.keys().any(|name| {
            name == crate::types::FMS_ACCEPTED_PROVENANCE_MANIFEST_REF
                || name.starts_with("accepted_provenance/")
        });
        if let Some(data) = self.documents.read("manifest/session.json")? {
            let session: FmsSessionManifest = parse_json(&data, "manifest/session.json")?;
            validate_session(&session, "manifest/session.json")?;
            self.walk_accepted_provenance(&session)?;
            for run_ref in &session.run_refs {
                validate_file_ref(run_ref)?;
                if let Some(run_id) = run_ref
                    .strip_prefix("runs/")
                    .and_then(|value| value.strip_suffix("/run_manifest.json"))
                {
                    self.walk_run(run_ref, run_id)?;
                } else {
                    bail!("session run ref is not a run manifest: `{run_ref}`")
                }
            }
            for batch_ref in &session.batch_refs {
                let batch_id = batch_ref
                    .strip_prefix("batches/")
                    .and_then(|value| value.strip_suffix("/batch_intent.json"))
                    .context("validated session batch ref lost its identity")?;
                self.walk_batch_intent(batch_ref, batch_id)?;
            }
        } else if has_accepted_provenance {
            bail!("accepted provenance evidence requires a session manifest with a v2 reference");
        }

        // A portable archive may contain a run that was not selected by the
        // session manifest.  It is still a root during preflight; dropping it
        // would make import/export silently lose data.
        let names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in names {
            if name.starts_with("runs/") && name.ends_with("/run_manifest.json") {
                let Some(run_id) = name
                    .strip_prefix("runs/")
                    .and_then(|value| value.strip_suffix("/run_manifest.json"))
                else {
                    continue;
                };
                validate_component(run_id)?;
                self.walk_run(&name, run_id)?;
            }
        }

        // Durable batch parents may exist before any child run has been
        // published, so they are roots in their own right during preflight.
        let names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in names {
            let Some(batch_id) = name
                .strip_prefix("batches/")
                .and_then(|value| value.strip_suffix("/batch_intent.json"))
            else {
                continue;
            };
            validate_component(batch_id)?;
            self.walk_batch_intent(&name, batch_id)?;
        }
        let progress_names = self
            .documents
            .keys()
            .filter(|name| {
                name.starts_with("batches/") && name.ends_with("/expansion_progress.json")
            })
            .cloned()
            .collect::<Vec<_>>();
        for progress_ref in progress_names {
            let batch_id = progress_ref
                .strip_prefix("batches/")
                .and_then(|value| value.strip_suffix("/expansion_progress.json"))
                .context("validated batch progress ref lost its identity")?;
            validate_component(batch_id)?;
            let intent_ref = format!("batches/{batch_id}/batch_intent.json");
            if !self.documents.contains_key(&intent_ref) {
                bail!("batch expansion progress `{progress_ref}` has no parent intent");
            }
        }

        // Accepted runs may have a durable intent/catalog before a solver run
        // manifest exists. Validate task receipts in that state as well so an
        // unrooted archive document is never imported as an opaque control file.
        let receipt_prefix = "runs/";
        let receipt_marker = "/task_preparation_receipts/";
        let receipt_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix(receipt_prefix)?;
                let (run_id, _) = rest.split_once(receipt_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in receipt_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if !self.documents.contains_key(&run_manifest_ref) {
                self.walk_task_preparation_receipts(&run_id)?;
                self.walk_task_prepared_observations(&run_id)?;
            }
        }

        let stage_receipt_marker = "/accepted_stage_preparation_receipts/";
        let stage_receipt_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix(receipt_prefix)?;
                let (run_id, _) = rest.split_once(stage_receipt_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in stage_receipt_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if !self.documents.contains_key(&run_manifest_ref) {
                self.walk_accepted_stage_preparation_receipts(&run_id)?;
            }
        }

        // Preparation may acquire capacity before a solver run manifest
        // exists. Treat those leases as roots so accepted-run archives cannot
        // smuggle an unvalidated control document through import preflight.
        let preparation_lease_marker = "/preparation_resource_leases/";
        let preparation_lease_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix("runs/")?;
                let (run_id, _) = rest.split_once(preparation_lease_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in preparation_lease_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if self.documents.contains_key(&run_manifest_ref) {
                continue;
            }
            let lease_prefix = format!("runs/{run_id}/preparation_resource_leases/");
            let lease_names = self.documents.keys().cloned().collect::<Vec<_>>();
            for name in lease_names {
                if name.starts_with(&lease_prefix) && name.ends_with(".json") {
                    self.walk_preparation_resource_lease(&name, &run_id)?;
                }
            }
        }

        let preparation_launch_marker = "/preparation_process_launches/";
        let preparation_launch_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix("runs/")?;
                let (run_id, _) = rest.split_once(preparation_launch_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in preparation_launch_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if self.documents.contains_key(&run_manifest_ref) {
                continue;
            }
            let prefix = format!("runs/{run_id}/preparation_process_launches/");
            let names = self.documents.keys().cloned().collect::<Vec<_>>();
            for name in names {
                if name.starts_with(&prefix) && name.ends_with(".json") {
                    self.walk_preparation_process_launch(&name, &run_id)?;
                }
            }
        }

        let preparation_exit_marker = "/preparation_process_exit_receipts/";
        let preparation_exit_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix("runs/")?;
                let (run_id, _) = rest.split_once(preparation_exit_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in preparation_exit_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if self.documents.contains_key(&run_manifest_ref) {
                continue;
            }
            let prefix = format!("runs/{run_id}/preparation_process_exit_receipts/");
            let names = self.documents.keys().cloned().collect::<Vec<_>>();
            for name in names {
                if name.starts_with(&prefix) && name.ends_with(".json") {
                    self.walk_preparation_process_exit_receipt(&name, &run_id)?;
                }
            }
        }

        let preparation_retry_marker = "/preparation_retry_decisions/";
        let preparation_retry_runs = self
            .documents
            .keys()
            .filter_map(|name| {
                let rest = name.strip_prefix("runs/")?;
                let (run_id, _) = rest.split_once(preparation_retry_marker)?;
                Some(run_id.to_string())
            })
            .collect::<HashSet<_>>();
        for run_id in preparation_retry_runs {
            validate_component(&run_id)?;
            let run_manifest_ref = format!("runs/{run_id}/run_manifest.json");
            if self.documents.contains_key(&run_manifest_ref) {
                continue;
            }
            let prefix = format!("runs/{run_id}/preparation_retry_decisions/");
            let names = self.documents.keys().cloned().collect::<Vec<_>>();
            for name in names {
                if name.starts_with(&prefix) && name.ends_with(".json") {
                    self.walk_preparation_retry_decision(&name, &run_id)?;
                }
            }
        }

        // Export planning may intentionally pass only the selected run
        // entries (without the top-level session manifest).  Checkpoints are
        // still roots in that view and must receive the same traversal.
        let names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in names {
            if !name.starts_with("runs/") || !name.ends_with("/checkpoint.json") {
                continue;
            }
            let Some(rest) = name.strip_prefix("runs/") else {
                continue;
            };
            let Some((run_id, checkpoint_id)) =
                rest.split_once("/checkpoints/").and_then(|(run_id, tail)| {
                    tail.strip_suffix("/checkpoint.json").map(|id| (run_id, id))
                })
            else {
                bail!("invalid checkpoint path `{name}`")
            };
            if run_id.is_empty()
                || checkpoint_id.is_empty()
                || run_id.contains('/')
                || checkpoint_id.contains('/')
            {
                bail!("invalid checkpoint path `{name}`")
            }
            validate_component(run_id)?;
            validate_component(checkpoint_id)?;
            self.walk_checkpoint(&name, run_id, checkpoint_id)?;
        }

        self.finalize_namespace_coverage();

        if matches!(self.mode, ReachabilityMode::Gc) && !self.report.complete {
            self.report.require_complete()?;
        }
        Ok(std::mem::take(&mut self.report))
    }

    fn walk_accepted_provenance(&mut self, session: &FmsSessionManifest) -> Result<()> {
        let Some(reference) = session.accepted_provenance_ref.as_ref() else {
            if self.documents.keys().any(|name| {
                name == crate::types::FMS_ACCEPTED_PROVENANCE_MANIFEST_REF
                    || name.starts_with("accepted_provenance/")
            }) {
                bail!("accepted provenance evidence requires a v2 session reference");
            }
            return Ok(());
        };

        let manifest_bytes = self
            .documents
            .read(&reference.manifest_ref)?
            .context("accepted provenance manifest is missing from the archive")?;
        let manifest: AcceptedProvenanceManifest =
            parse_json(&manifest_bytes, &reference.manifest_ref)?;
        manifest.validate()?;
        if manifest.accepted_run_id != reference.accepted_run_id
            || manifest.closure_sha256 != reference.closure_sha256
        {
            bail!("accepted provenance session reference does not match its closure");
        }

        let mut detached = BTreeMap::new();
        let mut expected_records = HashSet::new();
        for record in &manifest.records {
            if !expected_records.insert(record.archive_path.clone()) {
                bail!("accepted provenance archive record path is duplicated");
            }
            let bytes = self
                .documents
                .read(&record.archive_path)?
                .with_context(|| {
                    format!(
                        "accepted provenance record is missing: {}",
                        record.archive_path
                    )
                })?;
            if bytes.len() as u64 != record.byte_count
                || crate::cas::hex_sha256(&bytes) != record.content_sha256
            {
                bail!("accepted provenance record digest mismatch");
            }
            self.report.file_refs.insert(record.archive_path.clone());
            detached.insert(record.archive_path.clone(), bytes.into_owned());
        }
        manifest.validate_detached_records_with_cas_and_ranges(
            &detached,
            |object_ref| self.bounded_archive_object(
                object_ref, crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES,
            ),
            |object_ref, offset, length| self.bounded_archive_object_range(object_ref, offset, length),
        )?;

        for object in &manifest.cas_objects {
            self.report.object_refs.insert(object.object_ref.clone());
            let Some(length) = self.object_length(&object.object_ref)? else {
                self.report.missing(format!(
                    "accepted provenance references missing CAS object `{}`",
                    object.object_ref
                ))?;
                continue;
            };
            if length != object.byte_count {
                bail!(
                    "accepted provenance CAS object `{}` length does not match its manifest",
                    object.object_ref
                );
            }
        }

        for name in self.documents.keys() {
            if name.starts_with("accepted_provenance/") && !expected_records.contains(name) {
                bail!("unreferenced accepted provenance document `{name}`");
            }
        }
        self.report.file_refs.insert(reference.manifest_ref.clone());
        Ok(())
    }

    fn finalize_namespace_coverage(&mut self) {
        let mut paths = self.namespace_files.iter().collect::<Vec<_>>();
        paths.sort();
        for relative in paths {
            if self.report.file_refs.contains(relative) {
                continue;
            }
            let kind = if self.unclassified_paths.contains(relative) {
                "unknown archive run document"
            } else {
                "unconsumed archive run document"
            };
            self.report.conservative(format!(
                "{kind} `{relative}` requires conservative retention"
            ));
        }
    }

    fn walk_archive_live_snapshot(&mut self) -> Result<()> {
        const NAME: &str = "project/current_live_snapshot.json";
        let Some(data) = self.documents.read(NAME)? else {
            return self.walk_archive_stl_inputs(&BTreeMap::new());
        };
        self.report.file_refs.insert(NAME.to_string());
        let arrays = crate::fem_snapshot::verify(&data, |hash, limit| {
            self.bounded_archive_object(hash, limit)
        })?;
        let inspection = crate::typed_documents::inspect_live_snapshot(&data);
        self.walk_archive_stl_inputs(&inspection.portable_stl_refs.map_err(anyhow::Error::msg)?)?;
        match inspection.object_refs {
            Ok(object_refs) => {
                for object_ref in object_refs {
                    if arrays.contains(&object_ref) {
                        self.report.object_refs.insert(object_ref);
                    } else {
                        self.add_archive_payload(&object_ref, NAME, None)?;
                    }
                }
                let references = crate::typed_documents::equilibrium_artifact_inventory_refs(&data).map_err(anyhow::Error::msg)?;
                for reference in references {
                    let fullmag_ir::EquilibriumReferenceIR::Artifact { asset_id, .. } = &reference else { continue; };
                    let tail = format!("/artifacts/antenna/accepted_equilibria/{asset_id}/manifest.v1.json");
                    let matches = self.documents.keys().filter(|path| path.ends_with(&tail)).cloned().collect::<Vec<_>>();
                    if matches.len() != 1 { bail!("archive equilibrium ArtifactRef requires exactly one owned manifest"); }
                    let relative = &matches[0];
                    let manifest = self.documents.read(relative)?.context("equilibrium manifest missing")?;
                    let inputs = crate::typed_documents::equilibrium_owned_inputs(&manifest, &reference, relative).map_err(anyhow::Error::msg)?;
                    let parent = relative.strip_suffix("manifest.v1.json").context("equilibrium manifest path")?;
                    for (name, digest, count) in inputs {
                        let relative = format!("{parent}{name}");
                        let identity = self.documents.identity(&relative).context("equilibrium owned payload missing")?;
                        if identity.content_sha256 != digest || identity.byte_count != count { bail!("equilibrium owned payload archive inventory mismatch"); }
                        self.report.file_refs.insert(relative);
                    }
                    self.report.file_refs.insert(matches[0].clone());
                }
                for (reference, port) in crate::typed_documents::antenna_source_inventory_refs(&data).map_err(anyhow::Error::msg)? {
                    let revision_tail = format!("/artifacts/antenna/field_solutions/{}/{}/manifest.v1.json", reference.output_id, reference.asset_id);
                    let legacy_tail = format!("/artifacts/antenna/field_solutions/{}/manifest.v1.json", reference.output_id);
                    let candidates = self.documents.keys().filter(|path| path.ends_with(&revision_tail) || path.ends_with(&legacy_tail)).cloned().collect::<Vec<_>>();
                    let mut matches = Vec::new();
                    for relative in candidates {
                        let identity = self.documents.identity(&relative).context("antenna basis manifest missing")?;
                        if identity.byte_count > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES { bail!("antenna basis manifest exceeds metadata budget"); }
                        let manifest = self.documents.read(&relative)?.context("antenna basis manifest missing")?.into_owned();
                        if crate::typed_documents::antenna_source_matches_reference(&manifest, &reference).map_err(anyhow::Error::msg)? {
                            matches.push((relative, manifest));
                        }
                    }
                    if matches.len() != 1 { bail!("archive antenna solution ArtifactRef requires exactly one owned basis manifest"); }
                    let (relative, manifest) = &matches[0];
                    let inputs = crate::typed_documents::antenna_source_owned_inputs(&manifest, &reference, port.as_deref()).map_err(anyhow::Error::msg)?;
                    let parent = relative.strip_suffix("manifest.v1.json").context("antenna basis manifest path")?;
                    for (name, digest, count) in inputs {
                        let relative = format!("{parent}{name}");
                        let identity = self.documents.identity(&relative).context("antenna source owned payload missing")?;
                        if identity.content_sha256 != digest || identity.byte_count != count { bail!("antenna source owned payload archive inventory mismatch"); }
                        self.report.file_refs.insert(relative);
                    }
                    self.report.file_refs.insert(relative.clone());
                }
            }
            Err(reason) => self.report.mark_opaque_project_document(format!(
                "archive project document `{NAME}` has untyped object references ({reason}); conservative retention required"
            )),
        }
        match inspection.artifact_refs {
            Ok(artifact_refs) => {
                self.follow_archive_live_snapshot_artifacts(&artifact_refs, NAME)?;
            }
            Err(reason) => self.report.mark_blocking_incomplete(format!(
                "archive project document `{NAME}` has invalid live artifact references ({reason}); conservative retention required"
            )),
        }
        Ok(())
    }

    fn walk_archive_stl_inputs(
        &mut self,
        references: &BTreeMap<String, crate::typed_documents::PortableStlInput>,
    ) -> Result<()> {
        if !references.is_empty() {
            let project_scene = self.documents.read("project/scene_document.json")?
                .context("portable STL inputs require the project scene document")?;
            let declared = crate::typed_documents::inspect_portable_stl_refs(
                &serde_json::from_slice(&project_scene)?,
            ).map_err(anyhow::Error::msg)?;
            if declared != *references {
                bail!("portable STL references differ between the project scene and live snapshot");
            }
        }
        for (relative, input) in references {
            validate_file_ref(relative)?;
            let payload = self.documents.identity(relative)
                .with_context(|| format!("portable STL source `{relative}` is missing"))?;
            if payload.content_sha256 != input.content_sha256 {
                bail!("portable STL source `{relative}` does not match its pinned SHA-256");
            }
            let data = self.documents.read_with_limit(
                relative,
                Some(fullmag_authoring::MAX_STL_FILE_BYTES as u64),
            )?.context("portable STL source disappeared during validation")?;
            fullmag_authoring::parse_stl_surface(&data)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("invalid portable STL source `{relative}`"))?;
            self.report.file_refs.insert(relative.clone());
        }
        for name in self.documents.keys().filter(|name| name.starts_with("project/assets/")) {
            if !references.contains_key(name) {
                self.report.mark_blocking_incomplete(format!(
                    "unreferenced archive project asset `{name}` requires conservative retention"
                ));
            }
        }
        Ok(())
    }

    fn follow_archive_live_snapshot_artifacts(
        &mut self,
        references: &LiveSnapshotArtifactReferences,
        source: &str,
    ) -> Result<()> {
        for artifact in &references.artifacts {
            let relative = live_snapshot_artifact_path(&references.run_id, &artifact.path)
                .with_context(|| format!("invalid live artifact reference in `{source}`"))?;
            let exact_member = self.documents.contains_key(&relative);
            let prefix = format!("{relative}/");
            let descendants = self
                .documents
                .keys()
                .filter(|name| name.starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>();
            if exact_member && !descendants.is_empty() {
                bail!("archive live artifact `{relative}` is both a file and a subtree");
            }
            if exact_member {
                if !self.archive_live_artifact_member_present(&relative)? {
                    self.report.missing(format!(
                        "live snapshot `{source}` references missing archived artifact `{relative}`"
                    ))?;
                }
            } else if artifact.kind == "zarr" && !descendants.is_empty() {
                for member in descendants {
                    if !self.archive_live_artifact_member_present(&member)? {
                        self.report.missing(format!(
                            "live snapshot `{source}` references missing archived Zarr member `{member}`"
                        ))?;
                    }
                }
            } else {
                self.report.missing(format!(
                    "live snapshot `{source}` references missing archived artifact `{relative}`"
                ))?;
            }
        }
        Ok(())
    }

    fn archive_live_artifact_member_present(&self, relative: &str) -> Result<bool> {
        if !self.documents.contains_key(relative) {
            return Ok(false);
        }
        let Some(root) = self.cas_root else {
            return Ok(true);
        };
        reject_link_chain(root, relative)?;
        match fs::symlink_metadata(root.join(relative)) {
            Ok(metadata) if metadata.is_file() => Ok(true),
            Ok(_) => bail!("archived live artifact member `{relative}` is not a regular file"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => {
                Err(error).with_context(|| format!("checking archived artifact `{relative}`"))
            }
        }
    }

    fn validate_archive_namespace(&mut self) -> Result<()> {
        const KNOWN_PROJECT_LEAFS: &[&str] = &[
            "main.py",
            "problem_ir.json",
            "scene_document.json",
            "script_builder.json",
            "model_builder_graph.json",
            "ui_state.json",
            "current_live_snapshot.json",
            "asset_index.json",
        ];
        for name in self.documents.keys() {
            validate_file_ref(name)?;
            let Some((namespace, remainder)) = name.split_once('/') else {
                bail!("archive document is outside a known namespace `{name}`")
            };
            match namespace {
                "manifest" => {
                    if name != "manifest/session.json"
                        && name != "manifest/workspace.json"
                        && name != "manifest/export_profile.json"
                        && name != crate::types::FMS_ACCEPTED_PROVENANCE_MANIFEST_REF
                    {
                        bail!("unknown archive manifest document `{name}`")
                    }
                }
                "accepted_provenance" => {
                    if remainder.is_empty() {
                        bail!("accepted provenance namespace root must be a directory `{name}`")
                    }
                    self.namespace_files.insert(name.clone());
                }
                "project" => {
                    if remainder.starts_with("assets/") {
                        // Portable imported geometry is verified against the scene.
                        continue;
                    }
                    if !KNOWN_PROJECT_LEAFS.contains(&remainder) {
                        self.report.mark_blocking_incomplete(format!(
                            "unknown archive project document `{name}` requires conservative retention"
                        ));
                    } else if remainder == "asset_index.json" {
                        self.report.mark_opaque_project_document(format!(
                            "archive project document `{name}` has untyped object references; conservative retention required"
                        ));
                    }
                }
                "runs" => match classify_run_path(name)? {
                    RunPathKind::KnownRecord => {
                        self.namespace_files.insert(name.clone());
                    }
                    RunPathKind::OpaqueArtifact => {
                        // Artifacts are intentionally opaque binary leaves, but
                        // they still belong to the imported/exported graph.
                        self.report.file_refs.insert(name.clone());
                    }
                    RunPathKind::Unknown => {
                        self.namespace_files.insert(name.clone());
                        self.unclassified_paths.insert(name.clone());
                    }
                },
                "batches" => {
                    let Some((batch_id, record)) = remainder.split_once('/') else {
                        bail!("batch namespace root must be a directory `{name}`")
                    };
                    validate_component(batch_id)?;
                    if !matches!(record, "batch_intent.json" | "expansion_progress.json") {
                        bail!("unknown batch archive document `{name}`")
                    }
                    self.namespace_files.insert(name.clone());
                }
                "solutions" => validate_solution_archive_path(name)?,
                "objects" => {
                    let Some(object_ref) = name.strip_prefix("objects/sha256/") else {
                        bail!("unknown archive objects document `{name}`")
                    };
                    validate_object_ref(object_ref)?;
                }
                _ => bail!("unknown archive document namespace `{namespace}`"),
            }
        }
        Ok(())
    }

    fn walk_archive_solutions(&mut self) -> Result<()> {
        let directories = self
            .documents
            .keys()
            .filter_map(|name| {
                let remainder = name.strip_prefix("solutions/")?;
                let (directory, _) = remainder.split_once('/')?;
                Some(directory.to_string())
            })
            .collect::<HashSet<_>>();
        for directory in directories {
            validate_object_ref(&directory)?;
            let current_path = format!("solutions/{directory}/manifest.json");
            let current = self
                .documents
                .read(&current_path)?
                .map(|data| -> Result<SolutionSet> {
                    let solution = parse_json(&data, &current_path)?;
                    self.validate_archive_solution_identity(
                        &solution,
                        &directory,
                        None,
                        &current_path,
                    )?;
                    self.walk_archive_solution_objects(&solution, &current_path)?;
                    self.report.file_refs.insert(current_path.clone());
                    Ok(solution)
                })
                .transpose()?;

            let revision_prefix = format!("solutions/{directory}/revisions/");
            // Keep only revision paths, then validate one adjacent pair at a time.
            let mut revisions = BTreeMap::new();
            for name in self.documents.keys() {
                let Some(file_name) = name.strip_prefix(&revision_prefix) else {
                    continue;
                };
                let revision = parse_solution_revision_filename(file_name)?;
                if revisions.insert(revision, name.clone()).is_some() {
                    bail!("duplicate solution-set revision `{revision}`")
                }
            }

            let mut previous: Option<SolutionSet> = None;
            let mut current_matched = current.is_none();
            for (index, (revision, name)) in revisions.iter().enumerate() {
                let expected =
                    u64::try_from(index + 1).context("solution-set revision overflow")?;
                if *revision != expected {
                    bail!("solution-set revision history has a gap")
                }
                let solution: SolutionSet = {
                    let data = self
                        .documents
                        .read(name)?
                        .context("solution-set revision disappeared during archive walk")?;
                    parse_json(&data, name)?
                };
                self.validate_archive_solution_identity(
                    &solution,
                    &directory,
                    Some(*revision),
                    name,
                )?;
                self.walk_archive_solution_objects(&solution, name)?;
                self.report.file_refs.insert(name.clone());
                if let Some(previous) = &previous {
                    crate::solution_set_catalog::validate_successor(previous, &solution)?;
                }
                if let Some(current) = &current {
                    if current.revision == *revision {
                        if current != &solution {
                            bail!("solution-set current manifest conflicts with immutable history")
                        }
                        current_matched = true;
                    }
                }
                previous = Some(solution);
            }
            if !current_matched {
                bail!("solution-set current revision is missing from immutable history")
            }
        }
        Ok(())
    }

    fn validate_archive_solution_identity(
        &self,
        solution: &SolutionSet,
        directory: &str,
        expected_revision: Option<u64>,
        source: &str,
    ) -> Result<()> {
        solution
            .validate()
            .with_context(|| format!("validating solution set `{source}`"))?;
        if crate::cas::hex_sha256(solution.solution_set_id.as_bytes()) != directory {
            bail!("solution-set directory does not match logical identity")
        }
        if expected_revision.is_some_and(|revision| solution.revision != revision) {
            bail!("solution-set revision path identity mismatch")
        }
        Ok(())
    }

    fn walk_archive_solution_objects(
        &mut self,
        solution: &SolutionSet,
        source: &str,
    ) -> Result<()> {
        let mut dataset_revisions = BTreeSet::new();
        let mut geometry_sources = BTreeSet::new();
        let has_typed_tensor_root = solution
            .members
            .iter()
            .flat_map(|member| &member.artifacts)
            .any(|artifact| {
                artifact.schema_id == crate::solution_tensor_source::SOLUTION_TENSOR_SCHEMA
                    || artifact.schema_id
                        == crate::materialized_dataset::MATERIALIZED_DATASET_SCHEMA
                    || artifact.schema_id
                        == crate::solution_field_geometry::SOLUTION_FIELD_GEOMETRY_SCHEMA
            });
        if has_typed_tensor_root {
            self.follow_solution_run_owner(solution)?;
        }
        for member in &solution.members {
            for artifact in &member.artifacts {
                if crate::modal_eigen_manifest_refs::is_modal_eigen_manifest_solution_schema(
                    &artifact.schema_id,
                )? {
                    self.add_archive_modal_eigen_manifest_artifact(
                        artifact, solution, member, source,
                    )?;
                    continue;
                }
                match artifact.schema_id.as_str() {
                    crate::solution_tensor_source::SOLUTION_TENSOR_SCHEMA => {
                        let _ = self.add_archive_solution_tensor_artifact(artifact, source)?;
                    }
                    crate::materialized_dataset::MATERIALIZED_DATASET_SCHEMA => {
                        self.add_archive_materialized_dataset_artifact(
                            artifact,
                            solution,
                            &member.member_id,
                            &mut dataset_revisions,
                            source,
                        )?;
                    }
                    crate::solution_field_geometry::SOLUTION_FIELD_GEOMETRY_SCHEMA => {
                        self.add_archive_field_geometry_artifact(
                            artifact,
                            solution,
                            &member.member_id,
                            &mut geometry_sources,
                            source,
                        )?;
                    }
                    _ => {
                        self.add_archive_solution_object(
                            &artifact.object_ref,
                            artifact.byte_length,
                            source,
                        )?;
                    }
                }
            }
        }
        for coverage in &solution.coverage {
            for segment in &coverage.segments {
                self.add_archive_solution_object(&segment.object_ref, segment.byte_length, source)?;
            }
        }
        Ok(())
    }

    fn follow_solution_run_owner(&mut self, solution: &SolutionSet) -> Result<()> {
        crate::repository_path::validate_store_id(&solution.run_id)?;
        let relative = format!("runs/{}/run_intent.json", solution.run_id);
        let bytes = self
            .documents
            .read(&relative)?
            .context("typed solution tensor requires its archived run intent owner")?;
        if bytes.len() as u64 > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES {
            bail!("solution tensor run intent exceeds metadata budget");
        }
        let intent: FmsRunIntent = parse_json(&bytes, &relative)?;
        intent.validate()?;
        if intent.run_id != solution.run_id
            || format!("sha256:{}", intent.payload_sha256) != solution.provenance.run_spec_digest
        {
            bail!("archived solution tensor RunSpec owner mismatch");
        }
        drop(bytes);
        self.walk_run_intent(&relative, &solution.run_id)
    }

    fn add_archive_solution_tensor_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        source: &str,
    ) -> Result<Option<TensorDescriptor>> {
        crate::solution_tensor_source::validate_metadata_length(artifact)?;
        if let Some((object_ref, descriptor)) = self.tensor_descriptor_cache.as_ref() {
            if object_ref == &artifact.object_ref {
                let descriptor = descriptor.clone();
                self.add_archive_solution_object(
                    &artifact.object_ref,
                    artifact.byte_length,
                    source,
                )?;
                return Ok(Some(descriptor));
            }
        }
        self.report.object_refs.insert(artifact.object_ref.clone());
        let Some(bytes) = self.bounded_archive_object(
            &artifact.object_ref,
            crate::solution_tensor_source::MAX_SOLUTION_TENSOR_METADATA_BYTES,
        )?
        else {
            self.report.missing(format!(
                "solution set `{source}` references missing object `{}`",
                artifact.object_ref
            ))?;
            return Ok(None);
        };
        let descriptor =
            crate::solution_tensor_source::parse_solution_tensor_artifact(&bytes, artifact)?;
        for chunk in &descriptor.chunks {
            self.add_archive_solution_object(&chunk.object_ref, chunk.length as u64, source)?;
        }
        self.tensor_descriptor_cache = Some((artifact.object_ref.clone(), descriptor.clone()));
        Ok(Some(descriptor))
    }

    fn add_archive_modal_eigen_manifest_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        member: &fullmag_quantities::SolutionMember,
        source: &str,
    ) -> Result<()> {
        if artifact.byte_length == 0
            || artifact.byte_length
                > crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64
        {
            bail!(
                "modal eigen manifest `{}` exceeds metadata budget",
                artifact.object_ref
            );
        }
        self.add_archive_solution_object(&artifact.object_ref, artifact.byte_length, source)?;
        let Some(bytes) = self.bounded_archive_object(
            &artifact.object_ref,
            crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64,
        )?
        else {
            return Ok(());
        };
        if bytes.len() as u64 != artifact.byte_length {
            bail!(
                "modal eigen manifest `{}` length mismatch",
                artifact.object_ref
            );
        }
        let member_refs =
            crate::modal_eigen_manifest_refs::extract_verified_member_refs_for_solution_member(
                &bytes, solution, member,
            )?;
        for (member_ref, member_len) in member_refs {
            self.add_archive_solution_object(&member_ref, member_len, source)?;
        }
        Ok(())
    }

    fn add_archive_materialized_dataset_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        current_member_id: &str,
        dataset_revisions: &mut BTreeSet<(String, u64)>,
        source: &str,
    ) -> Result<()> {
        self.add_archive_solution_object(&artifact.object_ref, artifact.byte_length, source)?;
        let Some(bytes) = self.bounded_archive_object(
            &artifact.object_ref,
            crate::materialized_dataset::MAX_MATERIALIZED_DATASET_METADATA_BYTES,
        )?
        else {
            return Ok(());
        };
        let manifest =
            crate::materialized_dataset::parse_materialized_dataset_artifact(&bytes, artifact)?;
        register_materialized_dataset_revision(dataset_revisions, &manifest)?;
        if artifact.accepted_state != manifest.field.accepted_state {
            bail!("materialized dataset artifact accepted state differs from its field");
        }
        let owner = &manifest.field.source;
        if owner.run_id != solution.run_id
            || owner.solution_set_id != solution.solution_set_id
            || owner.solution_revision > solution.revision
            || owner.run_spec_digest != solution.provenance.run_spec_digest
        {
            bail!("materialized dataset owner is outside the containing SolutionSet");
        }
        if owner.member_id != current_member_id {
            bail!("materialized dataset owner member differs from its containing member");
        }
        self.validate_archive_current_materialized_tensor_record(
            solution,
            current_member_id,
            &manifest.field.tensor_artifact,
        )?;
        if owner.solution_revision == solution.revision {
            crate::materialized_dataset::validate_materialized_dataset_owner(&manifest, solution)?;
        } else {
            let historical = self
                .read_archive_solution_revision(&owner.solution_set_id, owner.solution_revision)?;
            crate::materialized_dataset::validate_materialized_dataset_owner(
                &manifest,
                &historical,
            )?;
        }
        let Some(descriptor) =
            self.add_archive_solution_tensor_artifact(&manifest.field.tensor_artifact, source)?
        else {
            return Ok(());
        };
        crate::materialized_dataset::validate_materialized_dataset_tensor(&manifest, &descriptor)
    }

    fn add_archive_field_geometry_artifact(
        &mut self,
        artifact: &fullmag_quantities::SolutionArtifactRef,
        solution: &SolutionSet,
        member_id: &str,
        geometry_sources: &mut BTreeSet<(String, String)>,
        source: &str,
    ) -> Result<()> {
        use crate::solution_field_geometry as geometry;
        if artifact.byte_length == 0
            || artifact.byte_length > geometry::MAX_FIELD_GEOMETRY_MANIFEST_BYTES
        {
            bail!("saved field geometry binding exceeds its metadata budget");
        }
        self.add_archive_solution_object(&artifact.object_ref, artifact.byte_length, source)?;
        let Some(bytes) = self.bounded_archive_object(
            &artifact.object_ref,
            geometry::MAX_FIELD_GEOMETRY_MANIFEST_BYTES,
        )?
        else {
            return Ok(());
        };
        let manifest = geometry::parse_solution_field_geometry_manifest(&bytes, artifact)?;
        drop(bytes);
        if !geometry_sources.insert((
            manifest.source.member_id.clone(),
            manifest.source.artifact_id.clone(),
        )) {
            bail!("saved field geometry is duplicated for the same tensor");
        }
        geometry::validate_field_geometry_owner(&manifest, solution, member_id, false)?;
        if manifest.source.solution_revision != solution.revision {
            let historical = self.read_archive_solution_revision(
                &manifest.source.solution_set_id,
                manifest.source.solution_revision,
            )?;
            geometry::validate_field_geometry_owner(&manifest, &historical, member_id, true)?;
        }
        self.add_archive_solution_object(
            &manifest.geometry.object_ref,
            manifest.geometry.byte_length,
            source,
        )?;
        let Some(bytes) = self.bounded_archive_object(
            &manifest.geometry.object_ref,
            geometry::MAX_FEM_P1_GEOMETRY_BYTES,
        )?
        else {
            return Ok(());
        };
        let saved = geometry::parse_saved_fem_p1_geometry(&bytes, &manifest.geometry)?;
        drop(bytes);
        if let Some(tensor) =
            self.add_archive_solution_tensor_artifact(&manifest.tensor_artifact, source)?
        {
            geometry::validate_saved_geometry_tensor(&saved, &tensor)?;
        }
        Ok(())
    }

    fn validate_archive_current_materialized_tensor_record(
        &self,
        solution: &SolutionSet,
        member_id: &str,
        tensor_artifact: &fullmag_quantities::SolutionArtifactRef,
    ) -> Result<()> {
        let member = solution
            .members
            .iter()
            .find(|member| member.member_id == member_id)
            .context("materialized dataset current owner member is missing")?;
        let current = member
            .artifacts
            .iter()
            .find(|artifact| artifact.artifact_id == tensor_artifact.artifact_id)
            .context("materialized dataset current owner tensor artifact is missing")?;
        if current != tensor_artifact {
            bail!("materialized dataset tensor artifact changed in the containing SolutionSet");
        }
        Ok(())
    }

    fn read_archive_solution_revision(
        &mut self,
        solution_set_id: &str,
        revision: u64,
    ) -> Result<SolutionSet> {
        let directory = crate::cas::hex_sha256(solution_set_id.as_bytes());
        let relative = format!("solutions/{directory}/revisions/{revision:020}.json");
        let data = self
            .documents
            .read(&relative)?
            .context("historical materialized dataset owner revision is missing")?;
        self.report.file_refs.insert(relative.clone());
        let historical: SolutionSet = parse_json(&data, &relative)?;
        self.validate_archive_solution_identity(
            &historical,
            &directory,
            Some(revision),
            &relative,
        )?;
        Ok(historical)
    }

    /// Stream the same file through canonical CAS verification while retaining only a bounded slice.
    fn bounded_archive_object_range(
        &self, object_ref: &str, offset: u64, length: u64,
    ) -> Result<Option<crate::cas::VerifiedCasRange>> {
        validate_object_ref(object_ref)?;
        let maximum = crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES;
        if length == 0 || length > maximum {
            bail!("archive CAS range exceeds its positive metadata budget");
        }
        let end = offset.checked_add(length).context("archive CAS range overflow")?;
        let relative = format!("objects/sha256/{object_ref}");
        let file_root = self.cas_root.or_else(|| match &self.documents {
            ArchiveDocuments::Files { root, .. }
            | ArchiveDocuments::FilesWithInline { root, .. } => Some(*root),
            ArchiveDocuments::Memory(_) => None,
        });
        if let Some(root) = file_root {
            let path = crate::repository_path::checked_path(root, &relative)?;
            if !path.exists() { return Ok(None); }
            reject_link_chain(root, &relative)?;
            return crate::cas::verified_file_range(&path, object_ref, offset, length, maximum).map(Some);
        }
        let Some(data) = self.documents.read(&relative)? else { return Ok(None); };
        let object_length = u64::try_from(data.len())?;
        if end > object_length || crate::cas::hex_sha256(&data) != object_ref {
            bail!("archive CAS range is missing or differs from the complete object hash");
        }
        let begin = usize::try_from(offset)?;
        let end = usize::try_from(end)?;
        Ok(Some(crate::cas::VerifiedCasRange {
            bytes: data[begin..end].to_vec(), object_length,
        }))
    }

    fn bounded_archive_object(&self, object_ref: &str, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        validate_object_ref(object_ref)?;
        let relative = format!("objects/sha256/{object_ref}");
        let file_root = self.cas_root.or_else(|| match &self.documents {
            ArchiveDocuments::Files { root, .. }
            | ArchiveDocuments::FilesWithInline { root, .. } => Some(*root),
            ArchiveDocuments::Memory(_) => None,
        });
        if let Some(root) = file_root {
            use std::io::Read;
            let path = crate::repository_path::checked_path(root, &relative)?;
            if !path.exists() {
                return Ok(None);
            }
            reject_link_chain(root, &relative)?;
            let mut data = Vec::new();
            fs::File::open(path)?
                .take(max_bytes + 1)
                .read_to_end(&mut data)?;
            if data.len() as u64 > max_bytes {
                bail!("CAS object `{object_ref}` exceeds bounded metadata budget");
            }
            if crate::cas::hex_sha256(&data) != object_ref {
                bail!("CAS SHA-256 mismatch for `{relative}`");
            }
            return Ok(Some(data));
        }
        let Some(data) = self.documents.read(&relative)? else {
            return Ok(None);
        };
        if data.len() as u64 > max_bytes {
            bail!("CAS object `{object_ref}` exceeds bounded metadata budget");
        }
        if crate::cas::hex_sha256(&data) != object_ref {
            bail!("CAS SHA-256 mismatch for `{relative}`");
        }
        Ok(Some(data.into_owned()))
    }

    fn add_archive_solution_object(
        &mut self,
        object_ref: &str,
        expected_length: u64,
        source: &str,
    ) -> Result<()> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid solution object reference in `{source}`"))?;
        self.report.object_refs.insert(object_ref.to_string());
        let Some(length) = self.object_length(object_ref)? else {
            return self.report.missing(format!(
                "solution set `{source}` references missing object `{object_ref}`"
            ));
        };
        if length != expected_length {
            bail!(
                "solution set `{source}` object `{object_ref}` length does not match its manifest"
            )
        }
        Ok(())
    }

    fn walk_run(&mut self, run_ref: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(run_ref)? else {
            return self.report.missing(format!(
                "archive references missing run manifest `{run_ref}`"
            ));
        };
        self.report.file_refs.insert(run_ref.to_string());
        let run: FmsRunManifest = parse_json(&data, run_ref)?;
        if run.run_id != expected_run_id {
            bail!(
                "run manifest `{run_ref}` contains mismatched run_id `{}`",
                run.run_id
            )
        }
        for reference in [run.plan_ref.as_deref(), run.live_state_ref.as_deref()] {
            if let Some(reference) = reference {
                self.follow_reference(reference, run_ref, ReferenceKind::Unknown)?;
            }
        }
        if let Some(reference) = run.latest_checkpoint_ref.as_deref() {
            self.follow_checkpoint_reference(reference, run_ref)?;
        }
        if let Some(reference) = run.artifact_index_ref.as_deref() {
            self.follow_reference(reference, run_ref, ReferenceKind::ArtifactIndex)?;
        }
        let intent_ref = format!("runs/{expected_run_id}/run_intent.json");
        if self.documents.contains_key(&intent_ref) {
            self.walk_run_intent(&intent_ref, expected_run_id)?;
        }
        let catalog_ref = format!("runs/{expected_run_id}/run_catalog.json");
        if self.documents.contains_key(&catalog_ref) {
            self.walk_run_catalog(&catalog_ref, expected_run_id)?;
        }
        let artifact_catalog_ref = format!("runs/{expected_run_id}/artifact_catalog.json");
        if self.documents.contains_key(&artifact_catalog_ref) {
            self.walk_artifact_catalog(&artifact_catalog_ref, expected_run_id)?;
        }
        let preparation_receipt_ref = format!("runs/{expected_run_id}/preparation_receipt.json");
        if self.documents.contains_key(&preparation_receipt_ref) {
            self.walk_preparation_receipt(&preparation_receipt_ref, expected_run_id)?;
        }
        self.walk_task_preparation_receipts(expected_run_id)?;
        self.walk_task_prepared_observations(expected_run_id)?;
        self.walk_accepted_stage_preparation_receipts(expected_run_id)?;
        self.walk_task_admissions(expected_run_id)?;
        self.walk_task_cancellations(expected_run_id)?;
        let lease_prefix = format!("runs/{expected_run_id}/resource_leases/");
        let lease_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in lease_names {
            if name.starts_with(&lease_prefix) && name.ends_with(".json") {
                self.walk_resource_lease(&name, expected_run_id)?;
            }
        }
        let preparation_lease_prefix =
            format!("runs/{expected_run_id}/preparation_resource_leases/");
        let preparation_lease_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in preparation_lease_names {
            if name.starts_with(&preparation_lease_prefix) && name.ends_with(".json") {
                self.walk_preparation_resource_lease(&name, expected_run_id)?;
            }
        }
        let retry_prefix = format!("runs/{expected_run_id}/retry_decisions/");
        let retry_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in retry_names {
            if name.starts_with(&retry_prefix) && name.ends_with(".json") {
                self.walk_retry_decision(&name, expected_run_id)?;
            }
        }
        let preparation_retry_prefix =
            format!("runs/{expected_run_id}/preparation_retry_decisions/");
        let preparation_retry_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in preparation_retry_names {
            if name.starts_with(&preparation_retry_prefix) && name.ends_with(".json") {
                self.walk_preparation_retry_decision(&name, expected_run_id)?;
            }
        }
        let process_exit_prefix = format!("runs/{expected_run_id}/worker_process_exit_receipts/");
        let process_exit_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in process_exit_names {
            if name.starts_with(&process_exit_prefix) && name.ends_with(".json") {
                self.walk_worker_process_exit_receipt(&name, expected_run_id)?;
            }
        }
        let preparation_exit_prefix =
            format!("runs/{expected_run_id}/preparation_process_exit_receipts/");
        let preparation_exit_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in preparation_exit_names {
            if name.starts_with(&preparation_exit_prefix) && name.ends_with(".json") {
                self.walk_preparation_process_exit_receipt(&name, expected_run_id)?;
            }
        }
        let preparation_launch_prefix =
            format!("runs/{expected_run_id}/preparation_process_launches/");
        let preparation_launch_names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in preparation_launch_names {
            if name.starts_with(&preparation_launch_prefix) && name.ends_with(".json") {
                self.walk_preparation_process_launch(&name, expected_run_id)?;
            }
        }
        let journal_prefix = format!("runs/{expected_run_id}/coordinator_journal/");
        let journal_names = self.documents.keys().cloned().collect::<Vec<_>>();
        let mut journal_entries = Vec::new();
        for name in journal_names {
            if name.starts_with(&journal_prefix) && name.ends_with(".json") {
                journal_entries.push(self.walk_coordinator_journal(&name, expected_run_id)?);
            }
        }
        validate_journal_streams(&journal_entries)?;
        let inbox_prefix = format!("runs/{expected_run_id}/worker_inbox/");
        for name in self
            .documents
            .keys()
            .filter(|name| name.starts_with(&inbox_prefix))
        {
            let data = self
                .documents
                .read(name)?
                .context("worker inbox disappeared during archive walk")?;
            let record: crate::FmsWorkerInboxRecord = parse_json(&data, name)?;
            if record.relative_path()? != *name {
                bail!("worker inbox path identity mismatch");
            }
            self.report.file_refs.insert(name.clone());
        }
        let prefix = format!("runs/{expected_run_id}/checkpoints/");
        let names = self.documents.keys().cloned().collect::<Vec<_>>();
        for name in names {
            if name.starts_with(&prefix) && name.ends_with("/checkpoint.json") {
                let rest = &name[prefix.len()..name.len() - "/checkpoint.json".len()];
                if rest.is_empty() || rest.contains('/') {
                    bail!("invalid checkpoint path `{name}`")
                }
                self.walk_checkpoint(&name, expected_run_id, rest)?;
            }
        }
        Ok(())
    }

    fn walk_run_intent(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing run intent `{relative}`"
            ));
        };
        let intent: FmsRunIntent = parse_json(&data, relative)?;
        intent.validate()?;
        if intent.run_id != expected_run_id {
            bail!(
                "run intent `{relative}` contains mismatched run_id `{}`",
                intent.run_id
            )
        }
        if let Some(object_ref) = intent.definition_object_ref.as_deref() {
            self.add_archive_payload(object_ref, relative, None)?;
        }
        if let Some(object_ref) = intent.study_object_ref.as_deref() {
            self.add_archive_payload(object_ref, relative, None)?;
        }
        if let Some(object_ref) = intent.study_catalog_object_ref.as_deref() {
            self.add_archive_payload(object_ref, relative, None)?;
        }
        for object_ref in intent.asset_object_refs.values() {
            self.add_archive_payload(object_ref, relative, None)?;
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_batch_intent(&mut self, relative: &str, expected_batch_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing batch intent `{relative}`"
            ));
        };
        let intent: FmsBatchIntent = parse_json(&data, relative)?;
        intent.validate()?;
        if intent.batch_id != expected_batch_id {
            bail!(
                "batch intent `{relative}` contains mismatched batch_id `{}`",
                intent.batch_id
            )
        }
        let manifest_ref = intent.manifest_object_ref.as_str();
        let manifest_bytes = if self.add_archive_payload(manifest_ref, relative, None)? {
            Some(self.object_document(manifest_ref)?)
        } else {
            None
        };
        if let Some(manifest_bytes) = &manifest_bytes {
            intent.validate_manifest_bytes(manifest_bytes)?;
        }
        for object_ref in [
            intent.definition_object_ref.as_str(),
            intent.study_object_ref.as_str(),
            intent.study_catalog_object_ref.as_str(),
        ]
        .into_iter()
        .chain(intent.asset_object_refs.values().map(String::as_str))
        {
            self.add_archive_payload(object_ref, relative, None)?;
        }
        self.report.file_refs.insert(relative.to_string());
        let progress_ref = format!("batches/{expected_batch_id}/expansion_progress.json");
        if self.documents.contains_key(&progress_ref) {
            self.walk_batch_expansion_progress(&progress_ref, &intent, manifest_bytes.as_deref())?;
        }
        Ok(())
    }

    fn walk_batch_expansion_progress(
        &mut self,
        relative: &str,
        intent: &FmsBatchIntent,
        manifest_bytes: Option<&[u8]>,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing batch expansion progress `{relative}`"
            ));
        };
        let progress: FmsBatchExpansionProgress = parse_json(&data, relative)?;
        progress.validate()?;
        let manifest_sha256 = intent
            .specification
            .get("manifest_sha256")
            .and_then(serde_json::Value::as_str)
            .context("batch intent has no manifest digest")?;
        if progress.batch_id != intent.batch_id
            || progress.manifest_object_ref != intent.manifest_object_ref
            || progress.manifest_sha256 != manifest_sha256
        {
            bail!("batch expansion progress `{relative}` differs from its parent intent");
        }
        if let Some(manifest_bytes) = manifest_bytes {
            progress.validate_for_manifest(intent, manifest_bytes)?;
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_run_catalog(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing run catalog `{relative}`"
            ));
        };
        let catalog: FmsRunCatalog = parse_json(&data, relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!(
                "run catalog `{relative}` contains mismatched run_id `{}`",
                catalog.run_id
            )
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_artifact_catalog(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing artifact catalog `{relative}`"
            ));
        };
        let catalog: FmsArtifactCatalog = parse_json(&data, relative)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!(
                "artifact catalog `{relative}` contains mismatched run_id `{}`",
                catalog.run_id
            )
        }
        let mut terminal_bindings = std::collections::BTreeSet::new();
        for entry in catalog.entries.iter().filter(|entry| entry.artifact_type == "study_output_manifest"
            && entry.status == crate::types::FmsArtifactStatus::Published)
        {
            let reference = entry.object_ref.as_deref().context("published study manifest has no object")?;
            let bytes = self.study_object_document(reference, crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as u64)?;
            if crate::cas::hex_sha256(&bytes) != reference || entry.content_sha256 != reference {
                bail!("published study manifest CAS hash differs");
            }
            terminal_bindings.extend(crate::typed_documents::inspect_terminal_publication(&bytes, entry, &catalog,
                |reference, budget| self.study_object_document(reference, budget))?);
            crate::typed_documents::inspect_published_frozen_outputs(&bytes, entry, &catalog,
                |reference, budget| self.study_object_document(reference, budget))?;
            let study_manifest = crate::typed_documents::read_study_manifest_projection(&bytes)?;
            for output in &study_manifest.outputs {
                if !crate::modal_eigen_manifest_refs::is_modal_eigen_manifest_codec(
                    &output.codec_id,
                    &output.codec_version,
                )? {
                    continue;
                }
                if !self.add_archive_payload(&output.object_ref, relative, None)? {
                    continue;
                }
                let Some(modal_bytes) = self.bounded_archive_object(
                    &output.object_ref,
                    crate::modal_eigen_manifest_refs::MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64,
                )?
                else {
                    continue;
                };
                let member_refs =
                    crate::modal_eigen_manifest_refs::extract_verified_member_refs_for_study_output(
                        &modal_bytes,
                        &study_manifest,
                        output,
                    )?;
                for (member_ref, member_len) in member_refs {
                    self.add_archive_solution_object(&member_ref, member_len, relative)?;
                }
            }
        }
        for entry in &catalog.entries {
            if matches!(entry.artifact_type.as_str(), "accepted_primary_carrier" | "output_history_index"
                | "output_history_page" | "output_history_sample") && !terminal_bindings.contains(&entry.artifact_id) {
                bail!("new terminal artifact has no complete published V4 owner");
            }
            if let Some(reference) = entry.object_ref.as_deref() { self.add_archive_payload(reference, relative, None)?; }
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_preparation_receipt(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing preparation receipt `{relative}`"
            ));
        };
        let receipt: FmsPreparationReceipt = parse_json(&data, relative)?;
        receipt.validate()?;
        if receipt.run_id != expected_run_id {
            bail!(
                "preparation receipt `{relative}` contains mismatched run_id `{}`",
                receipt.run_id
            )
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_task_prepared_observations(&mut self, expected_run_id: &str) -> Result<()> {
        let prefix = format!("runs/{expected_run_id}/task_prepared_observations/");
        let mut names = self
            .documents
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        names.sort();
        for relative in names {
            let rest = relative
                .strip_prefix(&prefix)
                .context("invalid task prepared observation archive path")?;
            if rest.is_empty() || rest.contains('/') || !rest.ends_with(".json") {
                bail!("invalid task prepared observation archive path `{relative}`");
            }
            let data = self
                .documents
                .read(&relative)?
                .context("archive task prepared observation disappeared")?;
            let record: FmsTaskPreparedObservation = parse_json(&data, &relative)?;
            if record.relative_path()? != relative {
                bail!("task prepared observation path identity mismatch");
            }
            for object_ref in record.object_refs() {
                if !self.add_archive_payload(object_ref, &relative, None)? {
                    break;
                }
            }
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_task_preparation_receipts(&mut self, expected_run_id: &str) -> Result<()> {
        let prefix = format!("runs/{expected_run_id}/task_preparation_receipts/");
        let mut names = self
            .documents
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Ok(());
        }
        names.sort();
        let catalog_ref = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_data = self.documents.read(&catalog_ref)?.with_context(|| {
            format!("archive task preparation receipts require run catalog `{catalog_ref}`")
        })?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_ref)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("archive task preparation receipt catalog identity does not match run path");
        }
        let intent_ref = format!("runs/{expected_run_id}/run_intent.json");
        let intent_data = self.documents.read(&intent_ref)?.with_context(|| {
            format!("archive task preparation receipts require run intent `{intent_ref}`")
        })?;
        let intent: FmsRunIntent = parse_json(&intent_data, &intent_ref)?;
        intent.validate()?;
        for relative in names {
            let rest = relative
                .strip_prefix(&prefix)
                .context("invalid task preparation receipt archive path")?;
            if rest.is_empty() || rest.contains('/') || !rest.ends_with(".json") {
                bail!("invalid task preparation receipt archive path `{relative}`");
            }
            let data = self
                .documents
                .read(&relative)?
                .context("archive task preparation receipt disappeared")?;
            let receipt: FmsTaskPreparationReceipt = parse_json(&data, &relative)?;
            if receipt.relative_path()? != relative {
                bail!("task preparation receipt path identity mismatch");
            }
            receipt.validate_for_catalog(&catalog)?;
            receipt.validate_for_run_intent(&intent)?;
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_accepted_stage_preparation_receipts(&mut self, expected_run_id: &str) -> Result<()> {
        let prefix = format!("runs/{expected_run_id}/accepted_stage_preparation_receipts/");
        let mut names = self
            .documents
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Ok(());
        }
        names.sort();
        let catalog_ref = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_data = self.documents.read(&catalog_ref)?.with_context(|| {
            format!("archive accepted stage receipts require run catalog `{catalog_ref}`")
        })?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_ref)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("archive accepted stage receipt catalog identity does not match run path");
        }
        let intent_ref = format!("runs/{expected_run_id}/run_intent.json");
        let intent_data = self.documents.read(&intent_ref)?.with_context(|| {
            format!("archive accepted stage receipts require run intent `{intent_ref}`")
        })?;
        let intent: FmsRunIntent = parse_json(&intent_data, &intent_ref)?;
        intent.validate()?;
        for relative in names {
            let rest = relative
                .strip_prefix(&prefix)
                .context("invalid accepted stage receipt archive path")?;
            if rest.is_empty() || rest.contains('/') || !rest.ends_with(".json") {
                bail!("invalid accepted stage receipt archive path `{relative}`");
            }
            let data = self
                .documents
                .read(&relative)?
                .context("archive accepted stage receipt disappeared")?;
            let stage: FmsAcceptedStagePreparationReceipt = parse_json(&data, &relative)?;
            if stage.relative_path()? != relative {
                bail!("accepted stage receipt path identity mismatch");
            }
            let task_relative = format!(
                "runs/{expected_run_id}/task_preparation_receipts/{}.json",
                stage.task_id
            );
            let task_data = self.documents.read(&task_relative)?.with_context(|| {
                format!("archive accepted stage receipt requires task receipt `{task_relative}`")
            })?;
            let task: FmsTaskPreparationReceipt = parse_json(&task_data, &task_relative)?;
            if task.relative_path()? != task_relative || !stage.matches_task_receipt(&task) {
                bail!("accepted stage receipt does not match its task receipt");
            }
            task.validate_for_catalog(&catalog)?;
            task.validate_for_run_intent(&intent)?;
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_task_cancellations(&mut self, run_id: &str) -> Result<()> {
        let prefix = format!("runs/{run_id}/task_cancellation_intents/");
        let mut names = self
            .documents
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Ok(());
        }
        names.sort();
        let catalog_ref = format!("runs/{run_id}/run_catalog.json");
        let bytes = self
            .documents
            .read(&catalog_ref)?
            .context("archive cancellation intent requires its run catalog")?;
        let catalog: FmsRunCatalog = parse_json(&bytes, &catalog_ref)?;
        catalog.validate()?;
        for relative in names {
            let rest = relative
                .strip_prefix(&prefix)
                .context("invalid cancellation archive path")?;
            let task_id = rest
                .strip_suffix(".json")
                .context("cancellation archive record must be JSON")?;
            validate_component(task_id)?;
            let bytes = self
                .documents
                .read(&relative)?
                .context("archive cancellation intent disappeared")?;
            if bytes.len() > 256 * 1024 {
                bail!("archive cancellation intent exceeds metadata limit");
            }
            let record: crate::FmsTaskCancellationIntent = parse_json(&bytes, &relative)?;
            record.validate()?;
            validate_cancellation_catalog_identity(&record, &catalog, run_id, task_id)?;
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_task_admissions(&mut self, expected_run_id: &str) -> Result<()> {
        let prefix = format!("runs/{expected_run_id}/task_admissions/");
        let mut names = self
            .documents
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .cloned()
            .collect::<Vec<_>>();
        if names.is_empty() {
            return Ok(());
        }
        names.sort();
        let catalog_ref = format!("runs/{expected_run_id}/run_catalog.json");
        let catalog_data = self.documents.read(&catalog_ref)?.with_context(|| {
            format!("archive task admissions require run catalog `{catalog_ref}`")
        })?;
        let catalog: FmsRunCatalog = parse_json(&catalog_data, &catalog_ref)?;
        catalog.validate()?;
        if catalog.run_id != expected_run_id {
            bail!("archive task admission catalog identity does not match run path");
        }
        for relative in names {
            let rest = relative
                .strip_prefix(&prefix)
                .context("invalid task admission archive path")?;
            let Some((task_id, file_name)) = rest.split_once('/') else {
                bail!("invalid task admission archive path `{relative}`");
            };
            let Some(attempt_id) = file_name.strip_suffix(".json") else {
                bail!("task admission archive path must end in .json: `{relative}`");
            };
            if task_id.is_empty()
                || task_id.contains('/')
                || attempt_id.is_empty()
                || attempt_id.contains('/')
            {
                bail!("invalid task admission archive path `{relative}`");
            }
            validate_component(task_id)?;
            validate_component(attempt_id)?;
            let data = self
                .documents
                .read(&relative)?
                .context("archive task admission disappeared")?;
            let record: FmsTaskAdmissionRecord = parse_json(&data, &relative)?;
            record.validate()?;
            if record.lease.run_id != expected_run_id
                || record.task.task_id != task_id
                || record.lease.attempt_id != attempt_id
            {
                bail!("task admission identity does not match archive path");
            }
            if let Some(snapshot) = &record.resolved_inputs_snapshot {
                if let Some(binding) = &snapshot.frozen_stage_context {
                    let reference = binding.get("context_object_ref").and_then(serde_json::Value::as_str)
                        .context("admitted frozen context has no object")?;
                    let bytes = self.study_object_document(reference, crate::typed_documents::MAX_FROZEN_OUTPUT_BYTES)?;
                    crate::typed_documents::inspect_admitted_frozen_context(binding, &bytes)?;
                }
                for object_ref in snapshot.object_refs()? {
                    self.add_archive_payload(&object_ref, &relative, None)?;
                }
            }
            let current = catalog
                .tasks
                .iter()
                .find(|task| task.task_id == task_id)
                .context("archive task admission target is missing from the run catalog")?;
            if current.input_fingerprint != record.task.input_fingerprint {
                bail!("archive task admission input differs from the run catalog");
            }
            self.report.file_refs.insert(relative);
        }
        Ok(())
    }

    fn walk_resource_lease(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing resource lease `{relative}`"
            ));
        };
        let rest = relative
            .strip_prefix(&format!("runs/{expected_run_id}/resource_leases/"))
            .ok_or_else(|| anyhow::anyhow!("invalid resource lease path `{relative}`"))?;
        let Some((resource_id, token_file)) = rest.split_once('/') else {
            bail!("invalid resource lease path `{relative}`")
        };
        let Some(lease_token) = token_file.strip_suffix(".json") else {
            bail!("invalid resource lease path `{relative}`")
        };
        if resource_id.is_empty()
            || resource_id.contains('/')
            || lease_token.is_empty()
            || lease_token.contains('/')
        {
            bail!("invalid resource lease path `{relative}`")
        }
        validate_component(resource_id)?;
        validate_component(lease_token)?;
        let lease: FmsResourceLease = parse_json(&data, relative)?;
        lease.validate()?;
        if lease.run_id != expected_run_id
            || lease.resource_id != resource_id
            || lease.lease_token != lease_token
        {
            bail!("resource lease `{relative}` contains mismatched path identity")
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_retry_decision(&mut self, relative: &str, expected_run_id: &str) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing retry decision `{relative}`"
            ));
        };
        let prefix = format!("runs/{expected_run_id}/retry_decisions/");
        let Some(file_name) = relative.strip_prefix(&prefix) else {
            bail!("invalid retry decision path `{relative}`")
        };
        let Some(decision_id) = file_name.strip_suffix(".json") else {
            bail!("retry decision path must end in .json: `{relative}`")
        };
        if decision_id.is_empty() || decision_id.contains('/') {
            bail!("invalid retry decision path `{relative}`")
        }
        validate_component(decision_id)?;
        let decision: FmsRetryDecision = parse_json(&data, relative)?;
        decision.validate()?;
        if decision.run_id != expected_run_id || decision.decision_id != decision_id {
            bail!("retry decision `{relative}` contains mismatched path identity")
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_preparation_retry_decision(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing preparation retry decision `{relative}`"
            ));
        };
        let prefix = format!("runs/{expected_run_id}/preparation_retry_decisions/");
        let Some(file_name) = relative.strip_prefix(&prefix) else {
            bail!("invalid preparation retry decision path `{relative}`")
        };
        let Some(decision_id) = file_name.strip_suffix(".json") else {
            bail!("preparation retry decision path must end in .json: `{relative}`")
        };
        if decision_id.is_empty() || decision_id.contains('/') {
            bail!("invalid preparation retry decision path `{relative}`")
        }
        validate_component(decision_id)?;
        let decision: FmsPreparationRetryDecision = parse_json(&data, relative)?;
        if decision.run_id != expected_run_id
            || decision.decision_id != decision_id
            || decision.relative_path()? != relative
        {
            bail!("preparation retry decision `{relative}` contains mismatched path identity")
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_preparation_resource_lease(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing preparation resource lease `{relative}`"
            ));
        };
        let rest = relative
            .strip_prefix(&format!(
                "runs/{expected_run_id}/preparation_resource_leases/"
            ))
            .ok_or_else(|| {
                anyhow::anyhow!("invalid preparation resource lease path `{relative}`")
            })?;
        let Some((resource_id, token_file)) = rest.split_once('/') else {
            bail!("invalid preparation resource lease path `{relative}`")
        };
        let Some(lease_token) = token_file.strip_suffix(".json") else {
            bail!("invalid preparation resource lease path `{relative}`")
        };
        if resource_id.is_empty()
            || resource_id.contains('/')
            || lease_token.is_empty()
            || lease_token.contains('/')
        {
            bail!("invalid preparation resource lease path `{relative}`")
        }
        validate_component(resource_id)?;
        validate_component(lease_token)?;
        let lease: FmsPreparationResourceLease = parse_json(&data, relative)?;
        lease.validate()?;
        if lease.run_id != expected_run_id
            || lease.resource_id != resource_id
            || lease.lease_token != lease_token
            || lease.relative_path()? != relative
        {
            bail!("preparation resource lease `{relative}` contains mismatched path identity")
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_worker_process_exit_receipt(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing worker process exit receipt `{relative}`"
            ));
        };
        let prefix = format!("runs/{expected_run_id}/worker_process_exit_receipts/");
        let Some(file_name) = relative.strip_prefix(&prefix) else {
            bail!("invalid worker process exit receipt path `{relative}`")
        };
        let Some(receipt_id) = file_name.strip_suffix(".json") else {
            bail!("worker process exit receipt path must end in .json: `{relative}`")
        };
        if receipt_id.is_empty() || receipt_id.contains('/') {
            bail!("invalid worker process exit receipt path `{relative}`")
        }
        validate_component(receipt_id)?;
        let receipt: FmsWorkerProcessExitReceipt = parse_json(&data, relative)?;
        if receipt.run_id != expected_run_id || receipt.receipt_id != receipt_id {
            bail!("worker process exit receipt `{relative}` contains mismatched path identity")
        }
        receipt.validate()?;
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_preparation_process_exit_receipt(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing preparation process exit receipt `{relative}`"
            ));
        };
        let prefix = format!("runs/{expected_run_id}/preparation_process_exit_receipts/");
        let Some(file_name) = relative.strip_prefix(&prefix) else {
            bail!("invalid preparation process exit receipt path `{relative}`")
        };
        let Some(receipt_id) = file_name.strip_suffix(".json") else {
            bail!("preparation process exit receipt path must end in .json: `{relative}`")
        };
        if receipt_id.is_empty() || receipt_id.contains('/') {
            bail!("invalid preparation process exit receipt path `{relative}`")
        }
        validate_component(receipt_id)?;
        let receipt: FmsPreparationProcessExitReceipt = parse_json(&data, relative)?;
        if receipt.run_id != expected_run_id || receipt.receipt_id != receipt_id {
            bail!("preparation process exit receipt `{relative}` contains mismatched path identity")
        }
        receipt.validate()?;
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_preparation_process_launch(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing preparation process launch `{relative}`"
            ));
        };
        let prefix = format!("runs/{expected_run_id}/preparation_process_launches/");
        let Some(file_name) = relative.strip_prefix(&prefix) else {
            bail!("invalid preparation process launch path `{relative}`")
        };
        let Some(launch_id) = file_name.strip_suffix(".json") else {
            bail!("preparation process launch path must end in .json: `{relative}`")
        };
        if launch_id.is_empty() || launch_id.contains('/') {
            bail!("invalid preparation process launch path `{relative}`")
        }
        validate_component(launch_id)?;
        let launch: FmsPreparationProcessLaunch = parse_json(&data, relative)?;
        if launch.run_id != expected_run_id || launch.launch_id != launch_id {
            bail!("preparation process launch `{relative}` contains mismatched path identity")
        }
        launch.validate()?;
        self.report.file_refs.insert(relative.to_string());
        Ok(())
    }

    fn walk_coordinator_journal(
        &mut self,
        relative: &str,
        expected_run_id: &str,
    ) -> Result<crate::types::FmsCoordinatorJournalEntry> {
        let Some(data) = self.documents.read(relative)? else {
            bail!("archive references missing coordinator journal entry `{relative}`");
        };
        let prefix = format!("runs/{expected_run_id}/coordinator_journal/");
        let Some(rest) = relative.strip_prefix(&prefix) else {
            bail!("invalid coordinator journal path `{relative}`")
        };
        let Some((direction, file_name)) = rest.split_once('/') else {
            bail!("invalid coordinator journal path `{relative}`")
        };
        let direction = match direction {
            "command" => FmsCoordinatorJournalDirection::Command,
            "event" => FmsCoordinatorJournalDirection::Event,
            _ => bail!("unknown coordinator journal direction `{direction}`"),
        };
        let Some(entry_id) = file_name.strip_suffix(".json") else {
            bail!("coordinator journal path must end in .json: `{relative}`")
        };
        validate_component(entry_id)?;
        let journal: crate::types::FmsCoordinatorJournalEntry = parse_json(&data, relative)?;
        journal.validate()?;
        if journal.run_id != expected_run_id
            || journal.direction != direction
            || journal.entry_id != entry_id
        {
            bail!("coordinator journal `{relative}` contains mismatched path identity")
        }
        self.report.file_refs.insert(relative.to_string());
        Ok(journal)
    }

    fn walk_checkpoint(
        &mut self,
        relative: &str,
        expected_run_id: &str,
        expected_checkpoint_id: &str,
    ) -> Result<()> {
        if !self.seen_checkpoints.insert(relative.to_string()) {
            return Ok(());
        }
        let Some(data) = self.documents.read(relative)? else {
            return self.report.missing(format!(
                "archive references missing checkpoint `{relative}`"
            ));
        };
        self.report.file_refs.insert(relative.to_string());
        let checkpoint: FmsCheckpoint = parse_json(&data, relative)?;
        validate_checkpoint(
            &checkpoint,
            expected_run_id,
            expected_checkpoint_id,
            relative,
        )?;
        self.report.checkpoint_count = self.report.checkpoint_count.saturating_add(1);
        let warning_count_before_checkpoint = self.report.warnings.len();
        self.follow_reference(
            &checkpoint.common_state_ref,
            relative,
            ReferenceKind::CommonState,
        )?;
        self.validate_checkpoint_common_state(&checkpoint, relative)?;
        let warning_count_after_common_state = self.report.warnings.len();
        let warning_count_before_restart = self.report.warnings.len();
        for (reference, kind) in [
            (
                checkpoint.integrator_ref.as_deref(),
                ReferenceKind::IntegratorPayload,
            ),
            (checkpoint.rng_ref.as_deref(), ReferenceKind::RngPayload),
            (
                checkpoint.backend_state_ref.as_deref(),
                ReferenceKind::BackendState,
            ),
        ] {
            if let Some(reference) = reference {
                validate_checkpoint_payload_ref(&checkpoint, reference, relative)?;
                self.follow_reference(reference, relative, kind)?;
            }
        }
        self.follow_composite_checkpoint_outputs(&checkpoint, relative)?;
        let restart_complete = if warning_count_after_common_state
            == warning_count_before_checkpoint
            && self.report.warnings.len() == warning_count_before_restart
            && (checkpoint.integrator_ref.is_some()
                || checkpoint.rng_ref.is_some()
                || checkpoint.backend_state_ref.is_some())
        {
            self.report.restart_payload_count = self.report.restart_payload_count.saturating_add(1);
            true
        } else {
            false
        };
        let mut primary_complete = false;
        for field in checkpoint.field_refs {
            validate_object_ref(&field.tensor_descriptor_ref)
                .with_context(|| format!("invalid tensor descriptor ref in `{relative}`"))?;
            let warning_count_before_field = self.report.warnings.len();
            let payload_complete =
                self.add_archive_descriptor(&field.tensor_descriptor_ref, relative)?;
            if field.role == FieldRole::Primary && payload_complete {
                primary_complete |= warning_count_before_field == self.report.warnings.len();
                self.report.primary_payload_count =
                    self.report.primary_payload_count.saturating_add(1);
            }
        }
        self.report.checkpoint_status.insert(
            relative.to_string(),
            CheckpointPayloadStatus {
                primary: primary_complete
                    && warning_count_after_common_state == warning_count_before_checkpoint,
                restart: restart_complete,
            },
        );
        Ok(())
    }

    fn follow_reference(
        &mut self,
        reference: &str,
        source: &str,
        kind: ReferenceKind,
    ) -> Result<()> {
        if is_object_ref(reference) {
            if self.add_archive_payload(reference, source, None)? {
                if matches!(kind, ReferenceKind::Unknown) {
                    return self.follow_archive_payload(&[], source, kind);
                }
                let data = self.object_document(reference)?;
                self.follow_archive_payload(&data, source, kind)?;
            }
            return Ok(());
        }
        validate_file_ref(reference)
            .with_context(|| format!("invalid reference `{reference}` in `{source}`"))?;
        if matches!(kind, ReferenceKind::Unknown) && self.documents.contains_key(reference) {
            self.report.file_refs.insert(reference.to_string());
            return self.follow_archive_payload(&[], reference, kind);
        }
        let Some(data) = self.documents.read(reference)? else {
            return self.report.missing(format!(
                "`{source}` references missing archive file `{reference}`"
            ));
        };
        self.report.file_refs.insert(reference.to_string());
        self.follow_archive_payload(&data, reference, kind)
    }

    fn follow_composite_checkpoint_outputs(&mut self, checkpoint: &FmsCheckpoint, source: &str) -> Result<()> {
        let Some(reference) = checkpoint.backend_state_ref.as_deref() else { return Ok(()); };
        let data = if is_object_ref(reference) {
            if self.object_length(reference)?.is_none() { return Ok(()); }
            self.object_document(reference)?
        } else {
            let Some(bytes) = self.documents.read(reference)? else { return Ok(()); };
            bytes.into_owned()
        };
        let payload: BackendStatePayload = parse_json(&data, reference)?;
        let Some(projection) = crate::typed_documents::composite_checkpoint_storage_projection(&payload)
            .map_err(anyhow::Error::msg)? else { return Ok(()); };
        let Some(binding) = projection.manifest.as_ref() else { return Ok(()); };
        let catalog_ref = format!("runs/{}/artifact_catalog.json", checkpoint.run_id);
        let catalog_bytes = self.documents.read(&catalog_ref)?.context("composite output catalog is missing from archive")?;
        if catalog_bytes.len() as u64 > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES { bail!("composite artifact catalog exceeds metadata budget"); }
        let catalog: FmsArtifactCatalog = parse_json(&catalog_bytes, &catalog_ref)?;
        self.report.file_refs.insert(catalog_ref);
        let manifest_ref = format!("objects/sha256/{}", binding.object_ref);
        if self.cas_root.is_none() {
            let identity = self.documents.identity(&manifest_ref)
                .context("composite output manifest CAS object is missing from archive")?;
            if identity.byte_count > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES {
                bail!("composite output manifest exceeds metadata budget");
            }
        }
        // The existing reader uses cas_root first; without it ArchiveDocuments preserves inline priority.
        let bytes = self.object_document(&binding.object_ref)?;
        if bytes.len() as u64 > crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES
            || crate::cas::hex_sha256(&bytes) != binding.object_ref {
            bail!("composite output manifest exceeds its budget or CAS identity");
        }
        let manifest = parse_json(&bytes, &binding.object_ref)?;
        for object_ref in crate::typed_documents::composite_manifest_object_refs(&projection, checkpoint, &catalog, &manifest)? {
            self.add_archive_payload(&object_ref, source, None)?;
        }
        Ok(())
    }

    fn follow_archive_payload(
        &mut self,
        data: &[u8],
        source: &str,
        kind: ReferenceKind,
    ) -> Result<()> {
        match kind {
            ReferenceKind::CommonState => {
                let state: CommonSolverState = parse_json(&data, source)?;
                if let Some(object_ref) = state.magnetization_ref {
                    self.add_archive_payload(&object_ref, source, None)?;
                }
            }
            ReferenceKind::ArtifactIndex => {
                let index: ArtifactIndex = parse_json(&data, source)?;
                for entry in index.entries {
                    if let Some(object_ref) = entry.object_ref {
                        self.add_archive_payload(&object_ref, source, None)?;
                    }
                }
            }
            ReferenceKind::BackendState => {
                if validate_restart_payload(data, kind, source)? {
                    self.report.conservative(format!(
                        "opaque backend restart state `{source}` in backend_state payload requires conservative retention"
                    ));
                }
            }
            ReferenceKind::IntegratorPayload | ReferenceKind::RngPayload => {
                if validate_restart_payload(data, kind, source)? {
                    self.report.conservative(format!(
                        "opaque integrator restart payload `{source}` requires conservative retention"
                    ));
                }
            }
            ReferenceKind::Unknown => {
                self.report.mark_blocking_incomplete(format!(
                    "untyped archive reference `{source}` requires conservative retention"
                ));
            }
        }
        Ok(())
    }

    fn validate_checkpoint_common_state(
        &self,
        checkpoint: &FmsCheckpoint,
        source: &str,
    ) -> Result<()> {
        let Some(data) = self.documents.read(&checkpoint.common_state_ref)? else {
            return Ok(());
        };
        let state: CommonSolverState = parse_json(&data, &checkpoint.common_state_ref)?;
        validate_common_state_identity(checkpoint, &state, source)
    }

    fn follow_checkpoint_reference(&mut self, reference: &str, source: &str) -> Result<()> {
        validate_file_ref(reference)
            .with_context(|| format!("invalid checkpoint reference `{reference}` in `{source}`"))?;
        let Some(rest) = reference.strip_prefix("runs/") else {
            return self.follow_reference(reference, source, ReferenceKind::Unknown);
        };
        let Some((run_id, checkpoint_id)) = rest
            .strip_suffix("/checkpoint.json")
            .and_then(|value| value.split_once("/checkpoints/"))
        else {
            return self.follow_reference(reference, source, ReferenceKind::Unknown);
        };
        self.walk_checkpoint(reference, run_id, checkpoint_id)
    }

    fn add_archive_descriptor(&mut self, object_ref: &str, source: &str) -> Result<bool> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid object ref in `{source}`"))?;
        self.report.object_refs.insert(object_ref.to_string());
        let archive_path = format!("objects/sha256/{object_ref}");
        let Some(_) = self.object_length(object_ref)? else {
            self.report.missing(format!(
                "`{source}` references missing object `{object_ref}`"
            ))?;
            return Ok(false);
        };
        let data = self.object_document(object_ref)?;
        let descriptor: TensorDescriptor = parse_json(&data, &archive_path)?;
        validate_descriptor(&descriptor, object_ref, source)?;
        for chunk in descriptor.chunks {
            if !self.add_archive_payload(&chunk.object_ref, source, Some(chunk.length))? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn add_archive_payload(
        &mut self,
        object_ref: &str,
        source: &str,
        expected_length: Option<usize>,
    ) -> Result<bool> {
        validate_object_ref(object_ref)
            .with_context(|| format!("invalid object ref in `{source}`"))?;
        self.report.object_refs.insert(object_ref.to_string());
        let Some(length) = self.object_length(object_ref)? else {
            self.report.missing(format!(
                "`{source}` references missing object `{object_ref}`"
            ))?;
            return Ok(false);
        };
        if expected_length.is_some_and(|expected| u64::try_from(expected).ok() != Some(length)) {
            bail!("tensor chunk `{object_ref}` length does not match its descriptor range")
        }
        Ok(true)
    }
}

fn validate_cancellation_catalog_identity(
    record: &crate::FmsTaskCancellationIntent,
    catalog: &FmsRunCatalog,
    run_id: &str,
    task_id: &str,
) -> Result<()> {
    if catalog.run_id != run_id || record.run_id != run_id || record.task.task_id != task_id {
        bail!("cancellation intent identity differs from run path");
    }
    if catalog.revision < record.expected_catalog_revision {
        bail!("cancellation intent expected revision is ahead of its run catalog");
    }
    let current = catalog
        .tasks
        .iter()
        .find(|task| task.task_id == task_id)
        .context("cancellation intent target is missing from run catalog")?;
    if current.input_fingerprint != record.task.input_fingerprint {
        bail!("cancellation intent input fingerprint differs from run catalog");
    }
    if catalog.revision == record.expected_catalog_revision && current != &record.task {
        bail!("cancellation intent pre-bump task snapshot differs from run catalog");
    }
    Ok(())
}

fn validate_session(session: &FmsSessionManifest, source: &str) -> Result<()> {
    match session.format.as_str() {
        crate::types::FMS_SESSION_FORMAT_V1 => {
            if session.accepted_provenance_ref.is_some() {
                bail!("fullmag.session.v1 cannot carry accepted provenance");
            }
        }
        crate::types::FMS_SESSION_FORMAT_V2 => {
            session
                .accepted_provenance_ref
                .as_ref()
                .context("fullmag.session.v2 requires accepted provenance reference")?
                .validate()?;
        }
        _ => bail!("unknown session schema `{}` in `{source}`", session.format),
    }
    validate_component(&session.session_id)
        .with_context(|| format!("invalid session_id in `{source}`"))?;
    if session.workspace_ref != "manifest/workspace.json"
        || session.export_profile_ref != "manifest/export_profile.json"
    {
        bail!("unsupported workspace or export profile reference in `{source}`")
    }
    let mut batch_ids = HashSet::new();
    for batch_ref in &session.batch_refs {
        validate_file_ref(batch_ref)
            .with_context(|| format!("invalid session batch ref `{batch_ref}`"))?;
        let Some(batch_id) = batch_ref
            .strip_prefix("batches/")
            .and_then(|value| value.strip_suffix("/batch_intent.json"))
        else {
            bail!("session batch ref is not a batch intent: `{batch_ref}`")
        };
        validate_component(batch_id)?;
        if !batch_ids.insert(batch_id) {
            bail!("session contains duplicate batch reference `{batch_ref}`")
        }
    }
    Ok(())
}

fn validate_checkpoint(
    checkpoint: &FmsCheckpoint,
    expected_run_id: &str,
    expected_checkpoint_id: &str,
    source: &str,
) -> Result<()> {
    if checkpoint.run_id != expected_run_id {
        bail!(
            "checkpoint `{source}` contains mismatched run_id `{}`",
            checkpoint.run_id
        )
    }
    if checkpoint.checkpoint_id != expected_checkpoint_id {
        bail!(
            "checkpoint `{source}` contains mismatched checkpoint_id `{}`",
            checkpoint.checkpoint_id
        )
    }
    validate_component(&checkpoint.run_id)?;
    validate_component(&checkpoint.checkpoint_id)?;
    let expected_common_state = format!(
        "runs/{}/checkpoints/{}/common_state.json",
        checkpoint.run_id, checkpoint.checkpoint_id
    );
    if checkpoint.common_state_ref != expected_common_state {
        bail!("checkpoint `{source}` has an unowned common state reference")
    }
    Ok(())
}

fn validate_common_state_identity(
    checkpoint: &FmsCheckpoint,
    state: &CommonSolverState,
    source: &str,
) -> Result<()> {
    if checkpoint.step != state.step
        || checkpoint.time_s != state.time_s
        || checkpoint.dt != state.dt
    {
        bail!("checkpoint `{source}` and common state have mismatched identity")
    }
    Ok(())
}

fn validate_checkpoint_payload_ref(
    checkpoint: &FmsCheckpoint,
    reference: &str,
    source: &str,
) -> Result<()> {
    if is_object_ref(reference) {
        return Ok(());
    }
    validate_file_ref(reference)
        .with_context(|| format!("invalid checkpoint payload reference `{reference}`"))?;
    let prefix = format!(
        "runs/{}/checkpoints/{}/",
        checkpoint.run_id, checkpoint.checkpoint_id
    );
    if !reference.starts_with(&prefix) || reference[prefix.len()..].is_empty() {
        bail!("checkpoint `{source}` has an unowned restart payload reference `{reference}`")
    }
    Ok(())
}

fn validate_restart_payload(data: &[u8], kind: ReferenceKind, source: &str) -> Result<bool> {
    match kind {
        ReferenceKind::BackendState => {
            let payload: BackendStatePayload = parse_json(data, source)?;
            if payload.format != "fullmag.backend_state.v1"
                || payload.backend_family.trim().is_empty()
            {
                bail!("backend restart payload `{source}` has no usable identity")
            }
            let extra_is_empty = payload.extra.as_object().is_some_and(|map| map.is_empty());
            if payload.integrator_state.is_none()
                && payload.rng_state.is_none()
                && (payload.extra.is_null() || extra_is_empty)
            {
                bail!("backend restart payload `{source}` has no material state")
            }
            let carries_state = payload
                .integrator_state
                .as_ref()
                .is_some_and(is_nonempty_json)
                || is_nonempty_json(&payload.extra);
            // Known schemas declare their storage edges; composite manifest
            // ownership/transitives are checked by the checkpoint walker before
            // graph completeness is recorded. This is not ExactResume admission.
            Ok(carries_state
                && !matches!(
                    crate::typed_documents::inspect_backend_state(&payload),
                    crate::typed_documents::TypedInspection::Typed { .. }
                ))
        }
        ReferenceKind::IntegratorPayload => {
            let value: serde_json::Value = parse_json(data, source)?;
            if value.as_object().map_or(true, |map| map.is_empty()) {
                bail!("restart payload `{source}` has no material state")
            }
            Ok(true)
        }
        ReferenceKind::RngPayload => {
            let state: crate::types::RngState = parse_json(data, source)?;
            if state.stream_family.trim().is_empty() {
                bail!("RNG restart payload `{source}` has no usable stream identity")
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn is_nonempty_json(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Array(values) => !values.is_empty(),
        serde_json::Value::Object(values) => !values.is_empty(),
        serde_json::Value::String(value) => !value.is_empty(),
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => true,
    }
}

fn validate_descriptor(
    descriptor: &TensorDescriptor,
    object_ref: &str,
    source: &str,
) -> Result<()> {
    if descriptor.format != "fullmag.tensor.v1" {
        bail!("unknown tensor descriptor schema in `{source}`")
    }
    let total_elements = descriptor
        .shape
        .iter()
        .try_fold(1usize, |total, dimension| total.checked_mul(*dimension))
        .context("tensor descriptor element count overflow")?;
    let total_bytes = total_elements
        .checked_mul(descriptor.dtype.byte_size())
        .context("tensor descriptor byte size overflow")?;
    if total_bytes == 0 {
        bail!("tensor descriptor `{object_ref}` has no material byte payload")
    }
    if total_bytes > 0 && descriptor.chunks.is_empty() {
        bail!("tensor descriptor `{object_ref}` has no material payload chunks")
    }
    let mut ranges = descriptor.chunks.iter().collect::<Vec<_>>();
    ranges.sort_by_key(|chunk| chunk.offset);
    let mut cursor = 0usize;
    for chunk in ranges {
        validate_object_ref(&chunk.object_ref)
            .with_context(|| format!("invalid tensor chunk in descriptor `{object_ref}`"))?;
        let end = chunk
            .offset
            .checked_add(chunk.length)
            .context("tensor chunk range overflow")?;
        if chunk.offset != cursor {
            bail!(
                "tensor descriptor `{object_ref}` has a gap or overlap before offset {}",
                chunk.offset
            )
        }
        if end > total_bytes {
            bail!("tensor chunk range exceeds descriptor `{object_ref}`")
        }
        if let Some(hash) = &chunk.sha256 {
            validate_object_ref(hash)?;
            if hash != &chunk.object_ref {
                bail!("tensor chunk digest does not match object ref in `{object_ref}`")
            }
        }
        cursor = end;
    }
    if cursor != total_bytes {
        bail!("tensor descriptor `{object_ref}` does not cover its complete byte payload")
    }
    if let Some(binding) = &descriptor.field_binding {
        binding.validate_for_tensor(descriptor)?;
    }
    Ok(())
}

fn parse_json<T: serde::de::DeserializeOwned>(data: &[u8], source: &str) -> Result<T> {
    serde_json::from_slice(data).with_context(|| format!("parsing JSON root `{source}`"))
}

fn validate_solution_archive_path(name: &str) -> Result<()> {
    let components = name.split('/').collect::<Vec<_>>();
    if components.len() < 3 || components[0] != "solutions" {
        bail!("invalid solution-set archive path `{name}`")
    }
    validate_object_ref(components[1])?;
    match components.as_slice() {
        ["solutions", _, "manifest.json"] => Ok(()),
        ["solutions", _, "revisions", file_name] => {
            parse_solution_revision_filename(file_name).map(|_| ())
        }
        _ => bail!("invalid solution-set archive path `{name}`"),
    }
}

fn parse_solution_revision_filename(file_name: &str) -> Result<u64> {
    let revision_text = file_name
        .strip_suffix(".json")
        .filter(|value| value.len() == 20 && value.bytes().all(|byte| byte.is_ascii_digit()))
        .with_context(|| format!("invalid solution-set revision filename `{file_name}`"))?;
    let revision = revision_text.parse::<u64>()?;
    if revision == 0 {
        bail!("solution-set revision must be positive")
    }
    Ok(revision)
}

fn is_object_ref(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn live_snapshot_artifact_path(run_id: &str, artifact_path: &str) -> Result<String> {
    validate_component(run_id).context("invalid live snapshot session.run_id")?;
    validate_file_ref(artifact_path).context("unsafe live snapshot artifact path")?;
    let relative = format!("runs/{run_id}/artifacts/{artifact_path}");
    validate_file_ref(&relative).context("unsafe session run artifact path")?;
    Ok(relative)
}
fn validate_component(component: &str) -> Result<()> {
    crate::repository_path::validate_store_id(component)
}

fn read_directory(path: &Path) -> Result<Vec<fs::DirEntry>> {
    fs::read_dir(path)
        .with_context(|| format!("reading session directory {}", path.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .with_context(|| format!("enumerating session directory {}", path.display()))
}

fn reject_link_chain(root: &Path, relative: &str) -> Result<()> {
    crate::repository_path::checked_path(root, relative)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::materialized_dataset::{MATERIALIZED_DATASET_SCHEMA, MaterializedDatasetManifest};
    use crate::solution_tensor_field::{TENSOR_FIELD_BINDING_SCHEMA, TensorFieldBinding};
    use crate::solution_tensor_source::SOLUTION_TENSOR_SCHEMA;
    use crate::{FmsRunIntent, TensorChunk, TensorDescriptor, TensorDtype};
    use fullmag_quantities::{
        ActiveSupportDescriptor, DatasetFieldDescriptor, DatasetSlicePlane, DatasetSource,
        FieldAxisDescriptor, FieldFrameDescriptor, FieldFrameKind, FieldNormalization,
        FieldResolution, FieldSampleLocation, FieldValueRepresentation, FunctionSpaceDescriptor,
        FunctionSpaceOrdering, MaterializedDatasetRef, QuantityId, SOLUTION_SET_SCHEMA_VERSION,
        ScientificAssessment, ScientificAssessmentStatus, SolutionArtifactKind,
        SolutionArtifactRef, SolutionExecutionStatus, SolutionMember, SolutionSet,
        SolutionSetManifestState, SolutionSetProvenance,
    };
    use serde_json::json;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;

    #[test]
    fn conservative_after_opaque_project_document_blocks_visualization() {
        let mut report = ReachabilityReport::new();
        report.mark_opaque_project_document("opaque project document");
        report.conservative("unknown run document");

        assert!(report.has_blocking_incompleteness);
        assert!(!report.opaque_project_documents_only);
        assert!(report.require_visualization_safe().is_err());
    }

    #[test]
    fn opaque_project_document_after_conservative_blocks_visualization() {
        let mut report = ReachabilityReport::new();
        report.conservative("unknown run document");
        report.mark_opaque_project_document("opaque project document");

        assert!(report.has_blocking_incompleteness);
        assert!(!report.opaque_project_documents_only);
        assert!(report.require_visualization_safe().is_err());
    }

    fn live_snapshot_bytes(
        run_id: &str,
        artifacts: &[(&str, &str)],
        opaque_inline_field: bool,
    ) -> Vec<u8> {
        let artifacts = artifacts
            .iter()
            .map(|(path, kind)| json!({"path": path, "kind": kind}))
            .collect::<Vec<_>>();
        let mut snapshot = json!({
            "session_protocol_version": "v2",
            "capability_profile_version": "v1",
            "session": {"session_id": "session-1", "run_id": run_id},
            "runtime_status": {},
            "artifacts": artifacts,
            "display_selection": {},
            "preview_config": {},
            "mesh_revision": 1,
            "mesh_build_revision": 1,
        });
        if opaque_inline_field {
            snapshot["metadata"] = json!({"legacy_payload_ref": "not-a-cas-object"});
        }
        serde_json::to_vec(&snapshot).unwrap()
    }

    #[test]
    fn live_snapshot_artifacts_retain_spectrum_and_zarr_in_store_archive_and_export_inventory() {
        let directory = tempfile::tempdir().unwrap();
        let run_id = "run-live";
        let spectrum_relative = "eigen/spectrum.v2.json";
        let zarr_relative = "fields/m.zarr";
        let zarr_file_relative = "single.zarr";
        let snapshot = live_snapshot_bytes(
            run_id,
            &[
                (spectrum_relative, "json"),
                (zarr_relative, "zarr"),
                (zarr_file_relative, "zarr"),
            ],
            false,
        );

        let store_root = directory.path().join("store");
        let store_snapshot = store_root.join("project/current_live_snapshot.json");
        fs::create_dir_all(store_snapshot.parent().unwrap()).unwrap();
        fs::write(&store_snapshot, &snapshot).unwrap();
        let store_artifacts = store_root.join("runs/run-live/artifacts");
        fs::create_dir_all(store_artifacts.join("eigen")).unwrap();
        fs::write(store_artifacts.join(spectrum_relative), b"spectrum").unwrap();
        fs::write(
            store_artifacts.join(zarr_file_relative),
            b"single-zarr-file",
        )
        .unwrap();
        let zarr_root = store_artifacts.join(zarr_relative);
        fs::create_dir_all(&zarr_root).unwrap();
        fs::write(zarr_root.join(".zgroup"), b"{}").unwrap();

        let store_report = walk_store_root(&store_root, ReachabilityMode::Restore).unwrap();
        assert!(store_report.complete, "{:?}", store_report.warnings);
        assert!(
            store_report
                .file_refs
                .contains("runs/run-live/artifacts/eigen/spectrum.v2.json")
        );
        assert!(
            store_report
                .file_refs
                .contains("runs/run-live/artifacts/fields/m.zarr/.zgroup")
        );
        assert!(
            store_report
                .file_refs
                .contains("runs/run-live/artifacts/single.zarr")
        );

        let spectrum_path = "runs/run-live/artifacts/eigen/spectrum.v2.json";
        let zarr_member_path = "runs/run-live/artifacts/fields/m.zarr/.zgroup";
        let zarr_file_path = "runs/run-live/artifacts/single.zarr";
        let archive = HashMap::from([
            (
                "project/current_live_snapshot.json".to_string(),
                snapshot.clone(),
            ),
            (spectrum_path.to_string(), b"spectrum".to_vec()),
            (zarr_member_path.to_string(), b"{}".to_vec()),
            (zarr_file_path.to_string(), b"single-zarr-file".to_vec()),
        ]);
        let archive_report = walk_archive_documents(&archive, ReachabilityMode::Export).unwrap();
        assert!(archive_report.complete, "{:?}", archive_report.warnings);
        assert!(archive_report.file_refs.contains(spectrum_path));
        assert!(archive_report.file_refs.contains(zarr_member_path));
        assert!(archive_report.file_refs.contains(zarr_file_path));

        let inventory_root = directory.path().join("inventory");
        let inventory_spectrum = inventory_root.join(spectrum_path);
        let inventory_zarr_member = inventory_root.join(zarr_member_path);
        let inventory_zarr_file = inventory_root.join(zarr_file_path);
        fs::create_dir_all(inventory_spectrum.parent().unwrap()).unwrap();
        fs::create_dir_all(inventory_zarr_member.parent().unwrap()).unwrap();
        fs::create_dir_all(inventory_zarr_file.parent().unwrap()).unwrap();
        fs::write(&inventory_spectrum, b"spectrum").unwrap();
        fs::write(&inventory_zarr_member, b"{}").unwrap();
        fs::write(&inventory_zarr_file, b"single-zarr-file").unwrap();
        let snapshots = HashMap::from([
            (
                spectrum_path.to_string(),
                ArchiveFileSnapshot::capture(&inventory_spectrum).unwrap(),
            ),
            (
                zarr_member_path.to_string(),
                ArchiveFileSnapshot::capture(&inventory_zarr_member).unwrap(),
            ),
            (
                zarr_file_path.to_string(),
                ArchiveFileSnapshot::capture(&inventory_zarr_file).unwrap(),
            ),
        ]);
        let inline_project =
            HashMap::from([("project/current_live_snapshot.json".to_string(), snapshot.as_slice())]);
        let export_report =
            walk_export_file_documents_with_project(&snapshots, &inventory_root, &inline_project)
                .unwrap();
        assert!(export_report.complete, "{:?}", export_report.warnings);
        assert!(export_report.file_refs.contains(spectrum_path));
        assert!(export_report.file_refs.contains(zarr_member_path));
        assert!(export_report.file_refs.contains(zarr_file_path));
    }

    #[test]
    fn missing_live_artifacts_block_store_gc_and_archive_even_when_snapshot_is_opaque() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = live_snapshot_bytes(
            "run-missing",
            &[
                ("eigen/spectrum.v2.json", "json"),
                ("fields/m.zarr", "zarr"),
            ],
            true,
        );
        let store_root = directory.path().join("store");
        let snapshot_path = store_root.join("project/current_live_snapshot.json");
        fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
        fs::write(&snapshot_path, &snapshot).unwrap();

        let store_report = walk_store_root(&store_root, ReachabilityMode::Restore).unwrap();
        assert!(!store_report.complete);
        assert!(store_report.has_blocking_incompleteness);
        assert!(!store_report.opaque_project_documents_only);
        assert!(store_report.require_visualization_safe().is_err());
        assert!(walk_store_root(&store_root, ReachabilityMode::Gc).is_err());

        let archive = HashMap::from([(
            "project/current_live_snapshot.json".to_string(),
            snapshot.clone(),
        )]);
        let archive_report = walk_archive_documents(&archive, ReachabilityMode::Export).unwrap();
        assert!(!archive_report.complete);
        assert!(archive_report.has_blocking_incompleteness);
        assert!(!archive_report.opaque_project_documents_only);
        assert!(archive_report.require_visualization_safe().is_err());

        let inventory_root = directory.path().join("empty-inventory");
        fs::create_dir_all(&inventory_root).unwrap();
        let inline_project =
            HashMap::from([("project/current_live_snapshot.json".to_string(), snapshot.as_slice())]);
        let export_report = walk_export_file_documents_with_project(
            &HashMap::new(),
            &inventory_root,
            &inline_project,
        )
        .unwrap();
        assert!(!export_report.complete);
        assert!(export_report.has_blocking_incompleteness);
        assert!(!export_report.opaque_project_documents_only);
        assert!(export_report.require_visualization_safe().is_err());
    }

    #[test]
    fn unsafe_live_artifact_paths_and_run_ids_fail_closed_in_store_and_archive() {
        let directory = tempfile::tempdir().unwrap();
        for path in [
            "../outside.json",
            "C:/outside.json",
            "fields\\m.zarr",
            "/absolute.json",
            "fields//spectrum.json",
        ] {
            let snapshot = live_snapshot_bytes("run-safe", &[(path, "json")], false);
            let store_root = directory.path().join(format!("store-{}", path.len()));
            let snapshot_path = store_root.join("project/current_live_snapshot.json");
            fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
            fs::write(&snapshot_path, &snapshot).unwrap();
            assert!(
                walk_store_root(&store_root, ReachabilityMode::Restore).is_err(),
                "store accepted artifact path {path:?}"
            );
            let archive =
                HashMap::from([("project/current_live_snapshot.json".to_string(), snapshot)]);
            assert!(
                walk_archive_documents(&archive, ReachabilityMode::Export).is_err(),
                "archive accepted artifact path {path:?}"
            );
        }
        for run_id in ["../outside", "C:drive", "nested/run", "bad\\run"] {
            let snapshot = live_snapshot_bytes(run_id, &[("spectrum.json", "json")], false);
            let store_root = directory.path().join(format!("run-{}", run_id.len()));
            let snapshot_path = store_root.join("project/current_live_snapshot.json");
            fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
            fs::write(&snapshot_path, &snapshot).unwrap();
            assert!(
                walk_store_root(&store_root, ReachabilityMode::Restore).is_err(),
                "store accepted run id {run_id:?}"
            );
            let archive =
                HashMap::from([("project/current_live_snapshot.json".to_string(), snapshot)]);
            assert!(
                walk_archive_documents(&archive, ReachabilityMode::Export).is_err(),
                "archive accepted run id {run_id:?}"
            );
        }
    }

    #[test]
    fn store_and_file_export_reject_live_artifact_symlinks_or_reparse_points() {
        let directory = tempfile::tempdir().unwrap();
        let external = directory.path().join("outside.bin");
        fs::write(&external, b"outside").unwrap();
        let external_directory = directory.path().join("outside-directory");
        fs::create_dir_all(&external_directory).unwrap();
        fs::write(external_directory.join("payload.bin"), b"outside directory").unwrap();

        let store_root = directory.path().join("store-link");
        let snapshot_path = store_root.join("project/current_live_snapshot.json");
        fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
        fs::write(
            &snapshot_path,
            live_snapshot_bytes("run-link", &[("fields/m.zarr", "zarr")], false),
        )
        .unwrap();
        let zarr_root = store_root.join("runs/run-link/artifacts/fields/m.zarr");
        fs::create_dir_all(&zarr_root).unwrap();
        let zarr_link = zarr_root.join("linked-directory");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external_directory, &zarr_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&external_directory, &zarr_link).unwrap();
        assert!(walk_store_root(&store_root, ReachabilityMode::Restore).is_err());

        let inventory_root = directory.path().join("inventory-link");
        let relative = "runs/run-link/artifacts/spectrum.json";
        let inventory_path = inventory_root.join(relative);
        fs::create_dir_all(inventory_path.parent().unwrap()).unwrap();
        let inventory_link = inventory_path;
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, &inventory_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&external, &inventory_link).unwrap();
        let snapshots = HashMap::from([(
            relative.to_string(),
            ArchiveFileSnapshot::from_bytes(b"outside"),
        )]);
        let snapshot_bytes = live_snapshot_bytes("run-link", &[("spectrum.json", "json")], false);
        let inline_project = HashMap::from([(
            "project/current_live_snapshot.json".to_string(),
            snapshot_bytes.as_slice(),
        )]);
        assert!(
            walk_export_file_documents_with_project(&snapshots, &inventory_root, &inline_project,)
                .is_err()
        );
    }

    #[test]
    fn file_export_project_overlay_rejects_nonproject_and_shadow_keys() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot_path = "project/current_live_snapshot.json";
        let snapshots = HashMap::from([(
            snapshot_path.to_string(),
            ArchiveFileSnapshot::from_bytes(b"inventory"),
        )]);
        let shadow = HashMap::from([(snapshot_path.to_string(), b"inline".as_slice())]);
        assert!(
            walk_export_file_documents_with_project(&snapshots, directory.path(), &shadow).is_err()
        );

        let nonproject = HashMap::from([(
            "objects/sha256/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_string(),
            b"inline".as_slice(),
        )]);
        assert!(
            walk_export_file_documents_with_project(&HashMap::new(), directory.path(), &nonproject)
                .is_err()
        );
    }

    #[test]
    fn archive_rejects_live_artifact_file_and_subtree_collision() {
        let snapshot = live_snapshot_bytes("run-conflict", &[("fields/m.zarr", "zarr")], false);
        let archive = HashMap::from([
            ("project/current_live_snapshot.json".to_string(), snapshot),
            (
                "runs/run-conflict/artifacts/fields/m.zarr".to_string(),
                b"file payload".to_vec(),
            ),
            (
                "runs/run-conflict/artifacts/fields/m.zarr/.zgroup".to_string(),
                b"{}".to_vec(),
            ),
        ]);
        assert!(walk_archive_documents(&archive, ReachabilityMode::Export).is_err());
    }
    fn antenna_inventory_fixture(
        run_id: &str, stage_id: &str,
    ) -> (fullmag_ir::AntennaFieldSolutionRefIR, HashMap<String, Vec<u8>>) {
        let parent = format!("runs/{run_id}/artifacts/antenna/field_solutions/basis/");
        let mut documents = HashMap::new();
        let mut binary = |name: &str| {
            let bytes = vec![0_u8; 8];
            let digest = crate::cas::hex_sha256(&bytes);
            documents.insert(format!("{parent}{name}"), bytes);
            json!({"path":format!("antenna/field_solutions/basis/{name}"),
                "sha256":digest, "scalar_type":"float64_le", "layout":"flat", "unit":"1", "value_count":1})
        };
        let mut manifest = json!({"schema_version":"antenna_field_solution.v1", "status":"ready",
            "asset_id":"shared-asset", "solution_id":"basis", "stage_id":stage_id,
            "conductor_positions":binary("conductor.bin"), "sample_positions":binary("sample.bin"),
            "bases":[{"port_mode_id":"port", "electric_potential_per_ampere":binary("potential.bin"),
                "current_density_per_ampere":binary("current.bin"), "magnetic_field_per_ampere":binary("field.bin")}]});
        let digest = format!("sha256:{}", crate::cas::hex_sha256(&serde_json::to_vec(&manifest).unwrap()));
        manifest["content_digest"] = json!(digest);
        let reference = fullmag_ir::AntennaFieldSolutionRefIR {
            stage_id: stage_id.into(), output_id: "basis".into(), asset_id: "shared-asset".into(), content_digest: digest,
        };
        documents.insert(format!("{parent}manifest.v1.json"), serde_json::to_vec(&manifest).unwrap());
        (reference, documents)
    }

    fn antenna_inventory_snapshot(reference: &fullmag_ir::AntennaFieldSolutionRefIR) -> Vec<u8> {
        let mut snapshot: serde_json::Value = serde_json::from_slice(&live_snapshot_bytes("run-spectrum", &[], false)).unwrap();
        snapshot["scene_document"] = json!({"version":"scene.v2", "antenna_spectrum_requests":[{
            "id":"spectrum", "solution_ref":reference, "port_mode_id":"port", "target":{"kind":"global"},
            "transform":"spatial_fft", "sampling_plane":{"origin_m":[0.0,0.0,0.0], "axis_u":[1.0,0.0,0.0],
                "axis_v":[0.0,1.0,0.0], "extent_u_m":1.0, "extent_v_m":1.0, "sample_count_u":2, "sample_count_v":2,
                "interpolation":"linear", "outside_policy":"error"},
            "window":"rectangular", "normalization":"integral_si", "component":"x", "output_id":"spectrum"
        }]});
        let bytes = serde_json::to_vec(&snapshot).unwrap();
        assert!(crate::typed_documents::inspect_live_snapshot(&bytes).object_refs.is_ok());
        bytes
    }

    fn walk_antenna_inventory_fixture(
        documents: &HashMap<String, Vec<u8>>, archive: bool,
    ) -> Result<ReachabilityReport> {
        if archive {
            let mut walker = ArchiveWalker {
                documents: ArchiveDocuments::Memory(documents), cas_root: None, mode: ReachabilityMode::Export,
                report: ReachabilityReport::new(), seen_checkpoints: HashSet::new(), tensor_descriptor_cache: None,
                namespace_files: HashSet::new(), unclassified_paths: HashSet::new(),
            };
            walker.walk_archive_live_snapshot()?;
            return Ok(walker.report);
        }
        let root = tempfile::tempdir()?;
        for (relative, bytes) in documents {
            let path = root.path().join(relative);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, bytes)?;
        }
        let mut walker = StoreWalker {
            root: root.path().to_path_buf(), mode: ReachabilityMode::Restore, report: ReachabilityReport::new(),
            seen_files: HashSet::new(), seen_checkpoints: HashSet::new(), tensor_descriptor_cache: None,
            namespace_files: documents.keys().cloned().collect(), unclassified_paths: HashSet::new(),
        };
        walker.walk_store_equilibrium_inventory_refs()?;
        Ok(walker.report)
    }

    #[test]
    fn antenna_inventory_resolves_complete_identity_across_runs_with_shared_output() {
        let (first, mut documents) = antenna_inventory_fixture("run-first", "stage-first");
        let (second, second_documents) = antenna_inventory_fixture("run-second", "stage-second");
        documents.extend(second_documents);
        for (reference, selected_run, other_run) in [(&first, "run-first", "run-second"), (&second, "run-second", "run-first")] {
            documents.insert("project/current_live_snapshot.json".into(), antenna_inventory_snapshot(reference));
            for archive in [false, true] {
                let report = walk_antenna_inventory_fixture(&documents, archive).unwrap();
                assert!(report.file_refs.contains(&format!("runs/{selected_run}/artifacts/antenna/field_solutions/basis/manifest.v1.json")));
                // Store metadata reads retain candidate manifests; only the selected owner's payloads are followed.
                for name in ["conductor.bin", "sample.bin", "potential.bin", "current.bin", "field.bin"] {
                    assert!(report.file_refs.contains(&format!("runs/{selected_run}/artifacts/antenna/field_solutions/basis/{name}")));
                    assert!(!report.file_refs.contains(&format!("runs/{other_run}/artifacts/antenna/field_solutions/basis/{name}")));
                }
            }
        }
    }

    #[test]
    fn antenna_inventory_rejects_duplicate_complete_owner_and_corrupt_selected_manifest() {
        let (reference, mut documents) = antenna_inventory_fixture("run-first", "stage-first");
        let (_, other) = antenna_inventory_fixture("run-second", "stage-second");
        documents.extend(other);
        documents.insert("project/current_live_snapshot.json".into(), antenna_inventory_snapshot(&reference));
        let selected = "runs/run-first/artifacts/antenna/field_solutions/basis/manifest.v1.json";
        let mut duplicate = documents.clone();
        duplicate.insert("runs/run-duplicate/artifacts/antenna/field_solutions/basis/manifest.v1.json".into(), documents[selected].clone());
        for archive in [false, true] {
            let error = walk_antenna_inventory_fixture(&duplicate, archive).unwrap_err().to_string();
            assert!(error.contains("exactly one owned basis manifest"), "{error}");
        }
        let mut manifest: serde_json::Value = serde_json::from_slice(&documents[selected]).unwrap();
        manifest["status"] = json!("failed");
        documents.insert(selected.into(), serde_json::to_vec(&manifest).unwrap());
        for archive in [false, true] {
            let error = walk_antenna_inventory_fixture(&documents, archive).unwrap_err().to_string();
            assert!(error.contains("immutable owner mismatch"), "{error}");
        }
        // A valid owner digest must not hide malformed owned-input metadata either.
        manifest["status"] = json!("ready");
        manifest["bases"] = json!("invalid");
        manifest.as_object_mut().unwrap().remove("content_digest");
        let digest = format!("sha256:{}", crate::cas::hex_sha256(&serde_json::to_vec(&manifest).unwrap()));
        manifest["content_digest"] = json!(digest);
        let mut corrupt_reference = reference;
        corrupt_reference.content_digest = digest;
        documents.insert(selected.into(), serde_json::to_vec(&manifest).unwrap());
        documents.insert("project/current_live_snapshot.json".into(), antenna_inventory_snapshot(&corrupt_reference));
        for archive in [false, true] {
            let error = walk_antenna_inventory_fixture(&documents, archive).unwrap_err().to_string();
            assert!(error.contains("antenna basis list"), "{error}");
        }
    }

    fn digest(letter: char) -> String {
        format!("sha256:{}", letter.to_string().repeat(64))
    }

    fn field_descriptor() -> DatasetFieldDescriptor {
        let descriptor = DatasetFieldDescriptor {
            quantity_id: QuantityId::M,
            unit: "1".to_string(),
            tensor_rank: 1,
            frame: FieldFrameDescriptor {
                kind: FieldFrameKind::Laboratory,
                frame_id: "frame:lab".to_string(),
            },
            sample_location: FieldSampleLocation::Node,
            active_support: ActiveSupportDescriptor {
                support_fingerprint: digest('c'),
                selection: None,
            },
            function_space: Some(FunctionSpaceDescriptor {
                space_id: "space:fem-h1-p1".to_string(),
                family: "H1".to_string(),
                order: 1,
                vector_dimension: 3,
                ordering: FunctionSpaceOrdering::ByNode,
                basis_id: "basis:fem-h1-p1".to_string(),
                constraints_fingerprint: None,
                partition_fingerprint: None,
                orientation_mapping_ref: None,
            }),
            topology_id: "topology".to_string(),
            carrier_id: "carrier".to_string(),
            layout_digest: digest('d'),
            axes: vec![
                FieldAxisDescriptor {
                    axis_id: "node".to_string(),
                    unit: "1".to_string(),
                    length: 2,
                },
                FieldAxisDescriptor {
                    axis_id: "component".to_string(),
                    unit: "1".to_string(),
                    length: 3,
                },
            ],
            component_axis: Some("component".to_string()),
            complex_encoding: fullmag_quantities::ComplexEncoding::Real,
            harmonic_convention: None,
            normalization: FieldNormalization::None,
            value_representation: FieldValueRepresentation::PhysicalField,
            modal_semantics: None,
            resolution: FieldResolution::Quantitative,
        };
        descriptor
            .validate()
            .expect("reachability field fixture is valid");
        descriptor
    }

    struct TensorFixture {
        artifact: SolutionArtifactRef,
        descriptor: TensorDescriptor,
        objects: HashMap<String, Vec<u8>>,
    }

    fn tensor_fixture(label: &str, value: u8) -> TensorFixture {
        let chunk_bytes = vec![value; 48];
        let chunk_ref = crate::hex_sha256(&chunk_bytes);
        let descriptor = TensorDescriptor {
            format: SOLUTION_TENSOR_SCHEMA.to_string(),
            name: format!("magnetization-{label}"),
            dtype: TensorDtype::F64,
            shape: vec![2, 3],
            logical_axes: vec!["node".to_string(), "component".to_string()],
            endian: "little".to_string(),
            field_binding: Some(TensorFieldBinding {
                format: TENSOR_FIELD_BINDING_SCHEMA.to_string(),
                dataset: MaterializedDatasetRef {
                    dataset_id: "dataset:reachability".to_string(),
                    revision: 1,
                },
                sample_id: "sample".to_string(),
                item_id: "item".to_string(),
                field_id: "field:m".to_string(),
                group_id: "group:reachability".to_string(),
                producer_id: "producer:reachability".to_string(),
                producer_version: "1".to_string(),
                plane: DatasetSlicePlane::Values,
                descriptor: field_descriptor(),
            }),
            chunks: vec![TensorChunk {
                object_ref: chunk_ref.clone(),
                offset: 0,
                length: chunk_bytes.len(),
                sha256: Some(chunk_ref.clone()),
            }],
        };
        let descriptor_bytes = serde_json::to_vec(&descriptor).expect("serialize tensor fixture");
        let descriptor_ref = crate::hex_sha256(&descriptor_bytes);
        let artifact = SolutionArtifactRef {
            artifact_id: format!("tensor-{label}"),
            kind: SolutionArtifactKind::State,
            schema_id: SOLUTION_TENSOR_SCHEMA.to_string(),
            object_ref: descriptor_ref.clone(),
            byte_length: descriptor_bytes.len() as u64,
            accepted_state: None,
        };
        let objects = HashMap::from([(chunk_ref, chunk_bytes), (descriptor_ref, descriptor_bytes)]);
        TensorFixture {
            artifact,
            descriptor,
            objects,
        }
    }

    fn reachability_solution(
        revision: u64,
        artifacts: Vec<SolutionArtifactRef>,
        run_spec_digest: String,
    ) -> SolutionSet {
        let assessment = ScientificAssessment {
            status: ScientificAssessmentStatus::Unassessed,
            reason: Some("reachability fixture".to_string()),
            evidence_artifact_ids: Vec::new(),
        };
        SolutionSet {
            schema_version: SOLUTION_SET_SCHEMA_VERSION.to_string(),
            solution_set_id: "reachability-solution".to_string(),
            revision,
            run_id: "reachability-run".to_string(),
            manifest_state: SolutionSetManifestState::Closed,
            execution_status: SolutionExecutionStatus::Succeeded,
            scientific_assessment: assessment.clone(),
            provenance: SolutionSetProvenance {
                run_spec_digest,
                model_digest: digest('b'),
                physics_digest: digest('c'),
                discretization_digest: digest('d'),
                resolved_plan_digest: digest('e'),
                acquisition_digest: digest('f'),
                seed_digest: None,
            },
            members: vec![SolutionMember {
                member_id: "member".to_string(),
                task_id: "task".to_string(),
                attempt_id: "attempt".to_string(),
                ownership_epoch: 1,
                case_id: Some("case".to_string()),
                stage_id: "stage".to_string(),
                execution_status: SolutionExecutionStatus::Succeeded,
                scientific_assessment: assessment,
                artifacts,
            }],
            coverage: Vec::new(),
        }
    }

    fn materialized_artifact(
        manifest: &MaterializedDatasetManifest,
    ) -> (SolutionArtifactRef, Vec<u8>) {
        let bytes = serde_json::to_vec(manifest).expect("serialize dataset fixture");
        let object_ref = crate::hex_sha256(&bytes);
        let artifact = SolutionArtifactRef {
            artifact_id: format!("materialized-dataset-{object_ref}"),
            kind: SolutionArtifactKind::Other,
            schema_id: MATERIALIZED_DATASET_SCHEMA.to_string(),
            object_ref,
            byte_length: bytes.len() as u64,
            accepted_state: None,
        };
        (artifact, bytes)
    }

    fn write_store_fixture(
        root: &Path,
        solution: &SolutionSet,
        intent: &FmsRunIntent,
        objects: &HashMap<String, Vec<u8>>,
    ) {
        let objects_root = root.join("objects/sha256");
        let run_root = root.join("runs").join(&solution.run_id);
        let solution_root = root
            .join("solutions")
            .join(crate::hex_sha256(solution.solution_set_id.as_bytes()));
        fs::create_dir_all(&objects_root).expect("create fixture CAS");
        fs::create_dir_all(&run_root).expect("create fixture run");
        fs::create_dir_all(solution_root.join("revisions")).expect("create fixture revisions");
        for (object_ref, bytes) in objects {
            fs::write(objects_root.join(object_ref), bytes).expect("write fixture CAS object");
        }
        fs::write(
            run_root.join("run_intent.json"),
            serde_json::to_vec(intent).expect("serialize fixture intent"),
        )
        .expect("write fixture intent");
        let solution_bytes = serde_json::to_vec(solution).expect("serialize fixture solution");
        fs::write(solution_root.join("manifest.json"), &solution_bytes)
            .expect("write fixture current solution");
        fs::write(
            solution_root
                .join("revisions")
                .join(format!("{:020}.json", solution.revision)),
            solution_bytes,
        )
        .expect("write fixture solution revision");
    }

    fn archive_fixture(
        solution: &SolutionSet,
        intent: &FmsRunIntent,
        objects: &HashMap<String, Vec<u8>>,
    ) -> HashMap<String, Vec<u8>> {
        let directory = crate::hex_sha256(solution.solution_set_id.as_bytes());
        let solution_bytes = serde_json::to_vec(solution).expect("serialize archive solution");
        let mut documents = HashMap::from([
            (
                format!("solutions/{directory}/manifest.json"),
                solution_bytes.clone(),
            ),
            (
                format!(
                    "solutions/{directory}/revisions/{:020}.json",
                    solution.revision
                ),
                solution_bytes,
            ),
            (
                format!("runs/{}/run_intent.json", solution.run_id),
                serde_json::to_vec(intent).expect("serialize archive intent"),
            ),
        ]);
        documents.extend(
            objects
                .iter()
                .map(|(object_ref, bytes)| (format!("objects/sha256/{object_ref}"), bytes.clone())),
        );
        documents
    }

    fn fixture_objects(fixtures: &[&TensorFixture]) -> HashMap<String, Vec<u8>> {
        let mut objects = HashMap::new();
        for fixture in fixtures {
            objects.extend(fixture.objects.clone());
        }
        objects
    }

    #[test]
    fn store_and_archive_walkers_reject_duplicate_dataset_revision_with_distinct_roots() {
        let intent = FmsRunIntent::new(
            "reachability-run",
            "reachability-intent",
            json!({"run_id": "reachability-run", "kind": "reachability-fixture"}),
        );
        let first = tensor_fixture("a", 1);
        let second = tensor_fixture("b", 2);
        let mut solution = reachability_solution(
            1,
            vec![first.artifact.clone(), second.artifact.clone()],
            format!("sha256:{}", intent.payload_sha256),
        );
        let first_manifest = MaterializedDatasetManifest::from_recorded_tensor(
            &solution,
            "member",
            &first.artifact,
            &first.descriptor,
        )
        .expect("build first dataset fixture");
        let second_manifest = MaterializedDatasetManifest::from_recorded_tensor(
            &solution,
            "member",
            &second.artifact,
            &second.descriptor,
        )
        .expect("build second dataset fixture");
        let (first_artifact, first_bytes) = materialized_artifact(&first_manifest);
        let (second_artifact, second_bytes) = materialized_artifact(&second_manifest);
        solution.members[0]
            .artifacts
            .extend([first_artifact.clone(), second_artifact.clone()]);
        solution
            .validate()
            .expect("duplicate fixture solution is structural");

        let mut objects = fixture_objects(&[&first, &second]);
        objects.insert(first_artifact.object_ref.clone(), first_bytes);
        objects.insert(second_artifact.object_ref.clone(), second_bytes);
        let directory = tempfile::tempdir().expect("temporary duplicate fixture");
        let store_root = directory.path().join("store");
        write_store_fixture(&store_root, &solution, &intent, &objects);
        let store_error = walk_store_root(&store_root, ReachabilityMode::Restore)
            .expect_err("store walker accepted duplicate dataset identity");
        assert!(store_error.to_string().contains("duplicated"));

        let archive_error = walk_archive_documents(
            &archive_fixture(&solution, &intent, &objects),
            ReachabilityMode::Restore,
        )
        .expect_err("archive walker accepted duplicate dataset identity");
        assert!(archive_error.to_string().contains("duplicated"));
    }

    #[test]
    fn store_and_archive_walkers_reject_missing_historical_dataset_owner() {
        let intent = FmsRunIntent::new(
            "reachability-run",
            "reachability-intent-history",
            json!({"run_id": "reachability-run", "kind": "reachability-history-fixture"}),
        );
        let tensor = tensor_fixture("history", 3);
        let mut solution = reachability_solution(
            2,
            vec![tensor.artifact.clone()],
            format!("sha256:{}", intent.payload_sha256),
        );
        let mut manifest = MaterializedDatasetManifest::from_recorded_tensor(
            &solution,
            "member",
            &tensor.artifact,
            &tensor.descriptor,
        )
        .expect("build historical dataset fixture");
        let historical_source = DatasetSource::PinnedSolution {
            solution_id: solution.solution_set_id.clone(),
            solution_revision: 1,
        };
        manifest.field.source.solution_revision = 1;
        manifest.dataset.source = historical_source.clone();
        manifest.definition.source = historical_source;
        manifest
            .validate()
            .expect("historical dataset fixture is structural");
        let (manifest_artifact, manifest_bytes) = materialized_artifact(&manifest);
        solution.members[0]
            .artifacts
            .push(manifest_artifact.clone());
        solution
            .validate()
            .expect("historical fixture solution is structural");

        let mut objects = fixture_objects(&[&tensor]);
        objects.insert(manifest_artifact.object_ref.clone(), manifest_bytes);
        let directory = tempfile::tempdir().expect("temporary historical fixture");
        let store_root = directory.path().join("store");
        write_store_fixture(&store_root, &solution, &intent, &objects);
        let store_error = walk_store_root(&store_root, ReachabilityMode::Restore)
            .expect_err("store walker accepted missing historical owner");
        assert!(
            store_error
                .to_string()
                .contains("revisions/00000000000000000001")
        );

        let archive_error = walk_archive_documents(
            &archive_fixture(&solution, &intent, &objects),
            ReachabilityMode::Restore,
        )
        .expect_err("archive walker accepted missing historical owner");
        assert!(archive_error.to_string().contains("historical"));
    }
}


#[cfg(test)]
mod retained_evidence_range_tests {
    use super::*;

    fn walker<'a>(documents: &'a HashMap<String, Vec<u8>>, root: Option<&'a Path>) -> ArchiveWalker<'a> {
        ArchiveWalker {
            documents: ArchiveDocuments::Memory(documents), cas_root: root,
            mode: ReachabilityMode::Export, report: ReachabilityReport::new(),
            seen_checkpoints: HashSet::new(), tensor_descriptor_cache: None,
            namespace_files: HashSet::new(), unclassified_paths: HashSet::new(),
        }
    }

    #[test]
    fn retained_range_verifies_complete_large_object_without_returning_the_payload() {
        let bytes = vec![37u8; crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES as usize + 32];
        let hash = crate::cas::hex_sha256(&bytes);
        let relative = format!("objects/sha256/{hash}");
        let mut documents = HashMap::from([(relative.clone(), bytes.clone())]);
        let memory = walker(&documents, None);
        assert!(memory.bounded_archive_object(&hash, crate::archive_document::MAX_CONTROL_DOCUMENT_BYTES).is_err());
        let range = memory.bounded_archive_object_range(&hash, 0, 16).unwrap().unwrap();
        assert_eq!(range.bytes, bytes[..16]);
        assert_eq!(range.object_length, bytes.len() as u64);
        assert!(memory.bounded_archive_object_range(&hash, bytes.len() as u64, 1).is_err());
        assert!(memory.bounded_archive_object_range(&hash, 0, 0).is_err());
        let root = tempfile::tempdir().unwrap();
        let object = root.path().join(&relative);
        fs::create_dir_all(object.parent().unwrap()).unwrap();
        fs::write(&object, &bytes).unwrap();
        let files = walker(&documents, Some(root.path()));
        let disk = files.bounded_archive_object_range(&hash, 0, 16).unwrap().unwrap();
        assert_eq!(disk.bytes, range.bytes);
        assert_eq!(disk.object_length, range.object_length);
        let mut damaged = bytes;
        *damaged.last_mut().unwrap() ^= 1;
        fs::write(&object, &damaged).unwrap();
        // Corruption outside the requested slice must still fail whole-object CAS verification.
        assert!(files.bounded_archive_object_range(&hash, 0, 16).is_err());
        drop(files);
        drop(memory);
        documents.insert(relative, damaged);
        assert!(walker(&documents, None).bounded_archive_object_range(&hash, 0, 16).is_err());
    }
}

#[cfg(test)]
mod modal_eigen_manifest_v2_tests {
    use super::*;
    use crate::frequency_domain_artifact_generation::{
        GenerationBody, GenerationCommit, GenerationMember, PublicationOwner, IMMUTABLE_SCHEMA,
        generation_id,
    };
    use crate::types::{
        FMS_ARTIFACT_CATALOG_SCHEMA, FMS_STUDY_OUTPUT_MANIFEST_SCHEMA, FmsArtifactCatalog,
        FmsArtifactCatalogEntry, FmsArtifactStatus, FmsStudyArtifactOutput,
        FmsStudyOutputManifest, FmsStudyOutputManifestEntry,
    };
    use fullmag_quantities::{
        SOLUTION_SET_SCHEMA_VERSION, ScientificAssessment, ScientificAssessmentStatus,
        SolutionArtifactKind, SolutionArtifactRef, SolutionExecutionStatus, SolutionMember,
        SolutionSet, SolutionSetManifestState, SolutionSetProvenance,
    };
    use serde_json::json;
    use std::collections::{BTreeMap, HashMap};

    fn make_modal_v2_manifest(
        run_id: &str,
        step_id: &str,
        task_id: &str,
        attempt_id: &str,
        members_spec: &[(&str, &str, u64)],
    ) -> Vec<u8> {
        let body = GenerationBody {
            schema_version: IMMUTABLE_SCHEMA.to_string(),
            producer: Some(PublicationOwner {
                run_id: run_id.to_string(),
                stage_id: step_id.to_string(),
                stage_kind: "eigenmodes".to_string(),
            }),
            members: members_spec
                .iter()
                .map(|(p, h, l)| ((*p).to_string(), GenerationMember { byte_length: *l, sha256: format!("sha256:{h}") }))
                .collect(),
        };
        let gen_id = generation_id(&body).unwrap();
        let commit = GenerationCommit { generation_id: gen_id.clone(), content: body };
        let logical_bytes: u64 = members_spec.iter().map(|(_, _, l)| *l).sum();
        let mut unique = BTreeMap::new();
        let mut unique_cas_bytes = 0u64;
        let mut members = BTreeMap::new();
        for (p, h, l) in members_spec {
            if unique.insert(*h, *l).is_none() {
                unique_cas_bytes += *l;
            }
            members.insert((*p).to_string(), json!({"object_ref": *h, "byte_length": *l}));
        }
        serde_json::to_vec(&json!({
            "schema_version": "fullmag.study.modal_eigen_manifest.v2",
            "generation_id": gen_id,
            "commit": commit,
            "owner": {
                "session_id": "session-reach",
                "run_id": run_id,
                "step_id": step_id,
                "stage_kind": "eigenmodes",
                "task_id": task_id,
                "attempt_id": attempt_id,
                "ownership_epoch": 1,
                "runtime_id": "runtime:modal:attempt-1:epoch-1"
            },
            "logical_bytes": logical_bytes,
            "unique_cas_bytes": unique_cas_bytes,
            "member_count": members_spec.len(),
            "members": members,
            "recovery": null
        }))
        .unwrap()
    }

    #[test]
    fn modal_eigen_manifest_v2_reachability_covers_store_and_archive_walkers() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::SessionStore::open(dir.path().join("store")).unwrap();
        let run_id = "run-modal-reach";
        let step_id = "eigen";
        let task_id = crate::task_id_for_study_step(run_id, step_id).unwrap();
        let attempt_id = "attempt-1";

        let m_bytes = br#"{"schema_version":"frequency_domain_manifest.v1"}"#;
        let s_bytes = br#"{"schema_version":"eigen_solver_diagnostics.v1"}"#;
        let sp_bytes = br#"{"schema_version":"eigen_spectrum.v2","modes":[]}"#;
        let blob_bytes = vec![9u8; 2048];
        let m_ref = store.cas().put(m_bytes).unwrap();
        let s_ref = store.cas().put(s_bytes).unwrap();
        let sp_ref = store.cas().put(sp_bytes).unwrap();
        let blob_ref = store.cas().put(&blob_bytes).unwrap();

        let modal_bytes = make_modal_v2_manifest(
            run_id,
            step_id,
            &task_id,
            attempt_id,
            &[
                ("frequency_domain/manifest.v1.json", &m_ref, m_bytes.len() as u64),
                ("eigen/diagnostics/solver.v1.json", &s_ref, s_bytes.len() as u64),
                ("eigen/spectrum.v2.json", &sp_ref, sp_bytes.len() as u64),
                ("eigen/mode_fields/sample_0000/mode_0000/vector.bin", &blob_ref, blob_bytes.len() as u64),
                ("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0", &blob_ref, blob_bytes.len() as u64),
            ],
        );
        let modal_ref = store.cas().put(&modal_bytes).unwrap();
        let study_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA.into(),
            run_id: run_id.into(),
            task_id: task_id.clone(),
            step_id: step_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch: 1,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: "modal_artifacts".into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: "fullmag.study.modal_eigen_manifest".into(),
                codec_version: "v2".into(),
                artifact_id: "artifact-modal-output".into(),
                object_ref: modal_ref.clone(),
                content_sha256: modal_ref.clone(),
            }],
        };
        let study_manifest_bytes = serde_json::to_vec(&study_manifest).unwrap();
        let study_manifest_ref = store.cas().put(&study_manifest_bytes).unwrap();
        let catalog = FmsArtifactCatalog {
            schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: run_id.into(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![
                FmsArtifactCatalogEntry {
                    artifact_id: "artifact-modal-output".into(),
                    task_id: task_id.clone(),
                    attempt_id: attempt_id.into(),
                    ownership_epoch: 1,
                    logical_path: format!("outputs/{task_id}/{attempt_id}/modal_artifacts/default.json"),
                    artifact_type: "artifact".into(),
                    content_sha256: modal_ref.clone(),
                    object_ref: Some(modal_ref.clone()),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: Some(FmsStudyArtifactOutput {
                        step_id: step_id.into(),
                        port_id: "modal_artifacts".into(),
                        case_id: "default".into(),
                    }),
                },
                FmsArtifactCatalogEntry {
                    artifact_id: "artifact-study-manifest".into(),
                    task_id: task_id.clone(),
                    attempt_id: attempt_id.into(),
                    ownership_epoch: 1,
                    logical_path: format!("outputs/{task_id}/{attempt_id}/study-output-manifest.v3.json"),
                    artifact_type: "study_output_manifest".into(),
                    content_sha256: study_manifest_ref.clone(),
                    object_ref: Some(study_manifest_ref.clone()),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: None,
                },
            ],
        };
        let catalog_bytes = serde_json::to_vec_pretty(&catalog).unwrap();
        let catalog_rel = format!("runs/{run_id}/artifact_catalog.json");
        fs::create_dir_all(store.root().join(format!("runs/{run_id}"))).unwrap();
        fs::write(store.root().join(&catalog_rel), &catalog_bytes).unwrap();

        let sol_run_id = "run-modal-sol-reach";
        let sol_task_id = crate::task_id_for_study_step(sol_run_id, step_id).unwrap();
        let sol_modal_bytes = make_modal_v2_manifest(
            sol_run_id,
            step_id,
            &sol_task_id,
            "attempt-2",
            &[
                ("frequency_domain/manifest.v1.json", &m_ref, m_bytes.len() as u64),
                ("eigen/diagnostics/solver.v1.json", &s_ref, s_bytes.len() as u64),
                ("eigen/spectrum.v2.json", &sp_ref, sp_bytes.len() as u64),
                ("eigen/mode_fields/sample_0000/mode_0000/vector.bin", &blob_ref, blob_bytes.len() as u64),
            ],
        );
        let sol_modal_ref = store.cas().put(&sol_modal_bytes).unwrap();
        let assessment = ScientificAssessment {
            status: ScientificAssessmentStatus::Unassessed,
            reason: Some("recovered".into()),
            evidence_artifact_ids: Vec::new(),
        };
        let solution = SolutionSet {
            schema_version: SOLUTION_SET_SCHEMA_VERSION.into(),
            solution_set_id: "recovered-modal-reach".into(),
            revision: 1,
            run_id: sol_run_id.into(),
            manifest_state: SolutionSetManifestState::Closed,
            execution_status: SolutionExecutionStatus::Failed,
            scientific_assessment: assessment.clone(),
            provenance: SolutionSetProvenance {
                run_spec_digest: format!("sha256:{}", "a".repeat(64)),
                model_digest: format!("sha256:{}", "b".repeat(64)),
                physics_digest: format!("sha256:{}", "c".repeat(64)),
                discretization_digest: format!("sha256:{}", "d".repeat(64)),
                resolved_plan_digest: format!("sha256:{}", "e".repeat(64)),
                acquisition_digest: format!("sha256:{}", "f".repeat(64)),
                seed_digest: None,
            },
            members: vec![SolutionMember {
                member_id: "member-1".into(),
                task_id: sol_task_id,
                attempt_id: "attempt-2".into(),
                ownership_epoch: 1,
                case_id: Some("default".into()),
                stage_id: step_id.into(),
                execution_status: SolutionExecutionStatus::Failed,
                scientific_assessment: assessment,
                artifacts: vec![SolutionArtifactRef {
                    artifact_id: "recovered-modal".into(),
                    kind: SolutionArtifactKind::Other,
                    schema_id: "fullmag.study.modal_eigen_manifest@v2".into(),
                    object_ref: sol_modal_ref.clone(),
                    byte_length: sol_modal_bytes.len() as u64,
                    accepted_state: None,
                }],
            }],
            coverage: Vec::new(),
        };
        store.publish_solution_set(&solution).unwrap();

        let store_report = walk_store_root(store.root(), ReachabilityMode::Gc).unwrap();
        assert!(store_report.complete);
        for expected in [&m_ref, &s_ref, &sp_ref, &blob_ref, &modal_ref, &sol_modal_ref, &study_manifest_ref] {
            assert!(store_report.object_refs.contains(expected), "missing {expected} from store walk");
        }

        let sol_dir = crate::cas::hex_sha256(solution.solution_set_id.as_bytes());
        let sol_bytes = serde_json::to_vec(&solution).unwrap();
        let now = chrono::Utc::now();
        let run_manifest_bytes = serde_json::to_vec(&crate::types::FmsRunManifest {
            run_id: run_id.into(),
            status: crate::types::RunStatus::Completed,
            study_kind: "modal_eigen".into(),
            backend: "fem".into(),
            precision: "f64".into(),
            started_at: now,
            finished_at: Some(now),
            total_steps: 1,
            total_time_s: 1.0,
            plan_ref: None,
            live_state_ref: None,
            latest_checkpoint_ref: None,
            artifact_index_ref: None,
        })
        .unwrap();
        let mut archive_docs = HashMap::from([
            (format!("runs/{run_id}/run_manifest.json"), run_manifest_bytes),
            (catalog_rel, catalog_bytes),
            (format!("solutions/{sol_dir}/manifest.json"), sol_bytes.clone()),
            (format!("solutions/{sol_dir}/revisions/{:020}.json", 1), sol_bytes),
            (format!("objects/sha256/{study_manifest_ref}"), study_manifest_bytes),
            (format!("objects/sha256/{modal_ref}"), modal_bytes),
            (format!("objects/sha256/{sol_modal_ref}"), sol_modal_bytes),
            (format!("objects/sha256/{m_ref}"), m_bytes.to_vec()),
            (format!("objects/sha256/{s_ref}"), s_bytes.to_vec()),
            (format!("objects/sha256/{sp_ref}"), sp_bytes.to_vec()),
            (format!("objects/sha256/{blob_ref}"), blob_bytes.clone()),
        ]);
        let archive_report = walk_archive_documents(&archive_docs, ReachabilityMode::Restore).unwrap();
        assert!(archive_report.complete);
        for expected in [&m_ref, &s_ref, &sp_ref, &blob_ref, &modal_ref, &sol_modal_ref, &study_manifest_ref] {
            assert!(archive_report.object_refs.contains(expected), "missing {expected} from archive walk");
        }

        // Removing a member blob marks archive restore incomplete
        archive_docs.remove(&format!("objects/sha256/{blob_ref}"));
        let missing_report = walk_archive_documents(&archive_docs, ReachabilityMode::Restore).unwrap();
        assert!(!missing_report.complete);
    }

    #[test]
    fn worker_attempts_directory_allows_store_gc_and_rejects_symlinks_while_archive_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::SessionStore::open(dir.path().join("store")).unwrap();
        let run_id = "run-worker-attempts-gc";
        let now = chrono::Utc::now();
        let run_dir = store.root().join("runs").join(run_id);
        std::fs::create_dir_all(&run_dir).unwrap();
        let run_manifest_bytes = serde_json::to_vec(&crate::types::FmsRunManifest {
            run_id: run_id.into(),
            status: crate::types::RunStatus::Completed,
            study_kind: "modal_eigen".into(),
            backend: "fem".into(),
            precision: "f64".into(),
            started_at: now,
            finished_at: Some(now),
            total_steps: 1,
            total_time_s: 1.0,
            plan_ref: None,
            live_state_ref: None,
            latest_checkpoint_ref: None,
            artifact_index_ref: None,
        })
        .unwrap();
        std::fs::write(run_dir.join("run_manifest.json"), &run_manifest_bytes).unwrap();

        let attempt_dir = run_dir
            .join("worker-attempts")
            .join("task-1")
            .join("attempt-1")
            .join("epoch-1");
        std::fs::create_dir_all(attempt_dir.join("frequency_domain")).unwrap();
        std::fs::write(attempt_dir.join("worker_execution_started.v1.json"), b"{}").unwrap();
        std::fs::write(attempt_dir.join("worker_execution_completed.v1.json"), b"{}").unwrap();
        std::fs::write(attempt_dir.join("frequency_domain/generation.v2.json"), b"{}").unwrap();

        let report = walk_store_root(store.root(), ReachabilityMode::Gc).unwrap();
        assert!(report.complete);
        store.release_published_pins().unwrap();
        assert!(store.gc_preview().unwrap().candidates.is_empty());

        // ArchiveWalker must continue rejecting `worker-attempts/` inside untrusted `.fms` archives.
        let archive_docs = HashMap::from([
            (
                format!("runs/{run_id}/run_manifest.json"),
                run_manifest_bytes,
            ),
            (
                format!("runs/{run_id}/worker-attempts/task-1/attempt-1/epoch-1/worker_execution_started.v1.json"),
                b"{}".to_vec(),
            ),
        ]);
        let restore_report = walk_archive_documents(&archive_docs, ReachabilityMode::Restore).unwrap();
        assert!(!restore_report.complete);
        assert!(
            restore_report
                .warnings
                .iter()
                .any(|w| w.contains("unknown archive run document")),
            "{:?}",
            restore_report.warnings
        );
        assert!(walk_archive_documents(&archive_docs, ReachabilityMode::Gc).is_err());

        // Symlink at `runs/<run_id>/worker-attempts` must still be rejected.
        #[cfg(unix)]
        {
            let sym_dir = tempfile::tempdir().unwrap();
            let sym_store = crate::SessionStore::open(sym_dir.path().join("store")).unwrap();
            let sym_run_dir = sym_store.root().join("runs/run-sym");
            let outside_dir = sym_dir.path().join("outside");
            std::fs::create_dir_all(&sym_run_dir).unwrap();
            std::fs::create_dir_all(&outside_dir).unwrap();
            std::os::unix::fs::symlink(&outside_dir, sym_run_dir.join("worker-attempts")).unwrap();
            let err = walk_store_root(sym_store.root(), ReachabilityMode::Gc).unwrap_err();
            assert!(
                err.to_string().contains("symlink"),
                "expected symlink rejection error, got: {err:#}"
            );
        }
    }

    #[test]
    fn live_docker_operational_roots_and_live_demand_allow_store_gc_and_reject_symlinks_while_archive_rejects() {
        let dir = tempfile::tempdir().unwrap();
        let store = crate::SessionStore::open(dir.path().join("store")).unwrap();
        let run_id = "run-live-docker-gc";
        let now = chrono::Utc::now();
        let run_dir = store.root().join("runs").join(run_id);
        std::fs::create_dir_all(&run_dir).unwrap();
        let run_manifest_bytes = serde_json::to_vec(&crate::types::FmsRunManifest {
            run_id: run_id.into(),
            status: crate::types::RunStatus::Completed,
            study_kind: "modal_eigen".into(),
            backend: "fem".into(),
            precision: "f64".into(),
            started_at: now,
            finished_at: Some(now),
            total_steps: 1,
            total_time_s: 1.0,
            plan_ref: None,
            live_state_ref: None,
            latest_checkpoint_ref: None,
            artifact_index_ref: None,
        })
        .unwrap();
        std::fs::write(run_dir.join("run_manifest.json"), &run_manifest_bytes).unwrap();
        std::fs::write(run_dir.join("live_demand.v1.json"), b"{}").unwrap();

        std::fs::create_dir_all(store.root().join("compute")).unwrap();
        std::fs::write(store.root().join("compute/EXECUTION_PROFILES.json"), b"{}").unwrap();
        std::fs::create_dir_all(store.root().join("supervisor-slots")).unwrap();
        std::fs::create_dir_all(store.root().join("worker-exit-observations/worker-1")).unwrap();
        std::fs::write(
            store.root().join("worker-exit-observations/worker-1/exit.json"),
            b"{}",
        )
        .unwrap();

        let report = walk_store_root(store.root(), ReachabilityMode::Gc).unwrap();
        assert!(report.complete);
        store.release_published_pins().unwrap();
        assert!(store.gc_preview().unwrap().candidates.is_empty());

        // ArchiveWalker must continue rejecting operational roots inside untrusted `.fms` archives.
        for bad_archive_path in [
            "compute/EXECUTION_PROFILES.json".to_string(),
            "supervisor-slots/slot-1.json".to_string(),
            "worker-exit-observations/worker-1/exit.json".to_string(),
        ] {
            let archive_docs = HashMap::from([
                (
                    format!("runs/{run_id}/run_manifest.json"),
                    run_manifest_bytes.clone(),
                ),
                (bad_archive_path.clone(), b"{}".to_vec()),
            ]);
            assert!(
                walk_archive_documents(&archive_docs, ReachabilityMode::Restore).is_err(),
                "expected ArchiveWalker restore rejection for {bad_archive_path}"
            );
            assert!(
                walk_archive_documents(&archive_docs, ReachabilityMode::Gc).is_err(),
                "expected ArchiveWalker gc rejection for {bad_archive_path}"
            );
        }

        // ArchiveWalker must continue rejecting `runs/<run_id>/live_demand.v1.json`.
        let live_demand_archive = HashMap::from([
            (
                format!("runs/{run_id}/run_manifest.json"),
                run_manifest_bytes,
            ),
            (
                format!("runs/{run_id}/live_demand.v1.json"),
                b"{}".to_vec(),
            ),
        ]);
        let restore_report =
            walk_archive_documents(&live_demand_archive, ReachabilityMode::Restore).unwrap();
        assert!(!restore_report.complete);
        assert!(
            restore_report
                .warnings
                .iter()
                .any(|w| w.contains("unknown archive run document")),
            "{:?}",
            restore_report.warnings
        );
        assert!(walk_archive_documents(&live_demand_archive, ReachabilityMode::Gc).is_err());

        // Symlinks on any operational root or `runs/<run_id>/live_demand.v1.json` must be rejected.
        #[cfg(unix)]
        {
            for root_name in ["compute", "supervisor-slots", "worker-exit-observations"] {
                let sym_dir = tempfile::tempdir().unwrap();
                let sym_store = crate::SessionStore::open(sym_dir.path().join("store")).unwrap();
                let outside_dir = sym_dir.path().join("outside");
                std::fs::create_dir_all(&outside_dir).unwrap();
                std::os::unix::fs::symlink(&outside_dir, sym_store.root().join(root_name))
                    .unwrap();
                let err = walk_store_root(sym_store.root(), ReachabilityMode::Gc).unwrap_err();
                assert!(
                    err.to_string().contains("symlink"),
                    "expected symlink rejection error for {root_name}, got: {err:#}"
                );
            }

            let sym_dir = tempfile::tempdir().unwrap();
            let sym_store = crate::SessionStore::open(sym_dir.path().join("store")).unwrap();
            let sym_run_dir = sym_store.root().join("runs/run-sym");
            let outside_file = sym_dir.path().join("outside.json");
            std::fs::create_dir_all(&sym_run_dir).unwrap();
            std::fs::write(&outside_file, b"{}").unwrap();
            std::os::unix::fs::symlink(&outside_file, sym_run_dir.join("live_demand.v1.json"))
                .unwrap();
            let err = walk_store_root(sym_store.root(), ReachabilityMode::Gc).unwrap_err();
            assert!(
                err.to_string().contains("symlink"),
                "expected symlink rejection error for live_demand.v1.json, got: {err:#}"
            );
        }
    }
}
