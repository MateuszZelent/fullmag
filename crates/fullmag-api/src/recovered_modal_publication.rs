//! Explicit GPU/CPU modal publication recovery; never executes `WorkerCommand::Start`
//! and never mutates `run_catalog`, `artifact_catalog`, leases, exit receipts, or journal.
use super::*;
use crate::accepted_fem_modal_worker as modal_adapter;
use fullmag_application::{
    decode_modal_eigen_manifest_v2, ModalEigenManifestRecovery, ResourceKind, RunId,
    RunSpecification, TaskLifecycle, WorkerCommand, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
};
use fullmag_authoring::{StudyPrimitiveStageKind, StudyStepKind};
use fullmag_runner::artifact_generation;
use fullmag_runner::eigen::FrequencyDomainArtifactIdentity;
use fullmag_session::{
    FmsResourceKind, FmsResourceLeaseState, FmsTaskLifecycle, FmsWorkerProcessExitReceipt,
};
use std::ffi::OsString;

pub const RECOVER_MODAL_PUBLICATION_RESPONSE_SCHEMA: &str =
    "fullmag.recover_modal_publication_response.v1";
const VERIFICATION_MODE: &str = "full_sha256_recovery_v1";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverModalPublicationRequest {
    pub task_id: String,
    pub attempt_id: String,
    pub ownership_epoch: u64,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoverModalPublicationResponse {
    pub schema_version: String,
    pub run_id: String,
    pub solution_set_id: String,
    pub generation_id: String,
    pub mode_count: usize,
    pub member_count: usize,
    pub logical_bytes: u64,
    pub unique_cas_bytes: u64,
    pub already_recovered: bool,
}

fn validate_request(run_id: &str, request: &RecoverModalPublicationRequest) -> Result<()> {
    if matches!(run_id, "current" | "run:current") || run_id.ends_with(":current") {
        bail!("modal publication recovery requires a concrete immutable run_id");
    }
    for (label, id) in [
        ("run_id", run_id),
        ("task_id", request.task_id.as_str()),
        ("attempt_id", request.attempt_id.as_str()),
    ] {
        fullmag_session::repository_path::validate_store_id(id)
            .with_context(|| format!("invalid modal recovery `{label}`"))?;
    }
    if request.ownership_epoch == 0 {
        bail!("modal publication recovery requires positive ownership_epoch");
    }
    if request.reason.trim().is_empty()
        || request.reason.trim() != request.reason
        || request.reason.len() > 1024
        || request.reason.chars().any(char::is_control)
    {
        bail!("invalid modal publication recovery reason");
    }
    Ok(())
}

/// Confirm persisted lease release within replayed heartbeat bounds; supports both CPU and GPU.
fn released_modal_publication_claim(
    genesis: &fullmag_application::TaskClaim,
    replayed: &fullmag_application::TaskClaim,
    lease: &fullmag_session::FmsResourceLease,
    exit_sequence: u64,
) -> Result<fullmag_application::TaskClaim> {
    let genesis_sequence = genesis.lease.heartbeat_sequence;
    let kind_ok = match (&replayed.lease.kind, lease.kind) {
        (ResourceKind::Cpu, FmsResourceKind::Cpu) => lease.budget.gpu_memory_bytes == 0,
        (ResourceKind::Gpu, FmsResourceKind::Gpu) => lease.budget.gpu_memory_bytes > 0,
        _ => false,
    };
    if !genesis.is_same_or_renewed_by(replayed)
        || lease.state != FmsResourceLeaseState::Released
        || lease.released_at.is_none()
        || lease.run_id != replayed.run_id.as_str()
        || lease.task_id != replayed.task_id.as_str()
        || lease.attempt_id != replayed.attempt_id.as_str()
        || lease.ownership_epoch != replayed.ownership_epoch.value()
        || lease.resource_id != replayed.lease.resource_id
        || lease.lease_token != replayed.lease.lease_token.as_str()
        || !kind_ok
        || lease.budget.cpu_millis != replayed.lease.budget.cpu_millis
        || lease.budget.memory_bytes != replayed.lease.budget.memory_bytes
        || lease.budget.gpu_memory_bytes != replayed.lease.budget.gpu_memory_bytes
        || lease.budget.storage_bytes != replayed.lease.budget.storage_bytes
        || lease.heartbeat_sequence < genesis_sequence
        || lease.heartbeat_sequence > replayed.lease.heartbeat_sequence
        || exit_sequence != lease.heartbeat_sequence
    {
        bail!("modal recovery requires an exactly matching released CPU or GPU lease within replayed heartbeat bounds");
    }
    let mut proof = replayed.clone();
    proof.lease.heartbeat_sequence = lease.heartbeat_sequence;
    Ok(proof)
}

fn find_single_failed_exit_receipt(
    store: &SessionStore,
    run_id: &str,
    request: &RecoverModalPublicationRequest,
    lease: &fullmag_session::FmsResourceLease,
) -> Result<FmsWorkerProcessExitReceipt> {
    let mut matches = store
        .list_worker_process_exit_receipts(run_id)?
        .into_iter()
        .filter(|receipt| {
            receipt.task_id == request.task_id
                && receipt.attempt_id == request.attempt_id
                && receipt.ownership_epoch == request.ownership_epoch
        });
    let exit = matches
        .next()
        .context("modal publication recovery requires a worker process exit receipt")?;
    if matches.next().is_some() {
        bail!("modal publication recovery found ambiguous process exit receipts for this attempt");
    }
    if exit.run_id != run_id
        || exit.resource_id != lease.resource_id
        || exit.lease_token != lease.lease_token
        || exit.status_success
        || exit.timed_out
        || exit.stop_requested
    {
        bail!("modal publication recovery exit receipt must record a non-timed-out, non-stopped failed worker exit on this lease");
    }
    Ok(exit)
}

fn resolve_generation_root_and_capture(
    store: &SessionStore,
    attempt_dir: &Path,
    claim: &fullmag_application::TaskClaim,
    step_id: &str,
    problem: &fullmag_ir::ProblemIR,
) -> Result<(PathBuf, artifact_generation::GenerationCapture)> {
    if let Some(capture) = artifact_generation::capture(attempt_dir)? {
        return Ok((attempt_dir.to_path_buf(), capture));
    }
    if let Some((settings, _source_dir, base)) =
        crate::accepted_project_storage::AcceptedProjectStorage::configuration(
            problem, store, step_id,
        )?
    {
        let run_dir_rel = claim.run_id.as_str();
        let leaf_rel = format!("{step_id}-attempt-{}", claim.ownership_epoch.value());
        let candidate_leaf = base.join(run_dir_rel).join(&leaf_rel);
        fullmag_runner::project_storage::ensure_no_reparse_ancestors(&candidate_leaf)
            .map_err(anyhow::Error::msg)?;
        if !candidate_leaf.exists() {
            bail!("modal publication recovery found no artifact generation for this failed attempt");
        }
        let run_dir = fullmag_session::repository_path::checked_path(&base, run_dir_rel)?;
        let leaf = fullmag_session::repository_path::checked_path(&run_dir, &leaf_rel)?;
        if leaf.join("output-storage.json").is_file() {
            let raw = fullmag_session::repository_path::read_bounded_regular_file(
                &leaf,
                "output-storage.json",
                256 * 1024,
            )?;
            let doc: serde_json::Value = serde_json::from_slice(&raw)?;
            let expected_owner_run_id =
                format!("{}-{}", claim.run_id.as_str(), claim.ownership_epoch.value());
            if doc.get("schema").and_then(serde_json::Value::as_str)
                != Some("fullmag.output_storage.resolved.v1")
                || doc
                    .pointer("/resolved/run_id")
                    .and_then(serde_json::Value::as_str)
                    != Some(expected_owner_run_id.as_str())
            {
                bail!("output_storage receipt belongs to another run or attempt epoch");
            }
            let resolved_output_dir = doc
                .pointer("/resolved/output_dir")
                .and_then(serde_json::Value::as_str)
                .context("output_storage receipt missing resolved output_dir")?;
            fullmag_session::repository_path::checked_path(&leaf, "output-storage.json")?;
            if std::fs::canonicalize(&leaf)? != Path::new(resolved_output_dir) {
                bail!("output_storage resolved output_dir does not match expected attempt leaf");
            }
            let configured_temp_parent = settings
                .temp_dir
                .as_deref()
                .context("output_storage configured temp_dir missing")?;
            fullmag_runner::project_storage::ensure_no_reparse_ancestors(Path::new(
                configured_temp_parent,
            ))
            .map_err(anyhow::Error::msg)?;
            let canonical_temp_parent = std::fs::canonicalize(configured_temp_parent)?;
            if let Some(temp_dir) = doc
                .pointer("/resolved/temp_dir")
                .and_then(serde_json::Value::as_str)
            {
                let temp_path = Path::new(temp_dir);
                fullmag_runner::project_storage::ensure_no_reparse_ancestors(temp_path)
                    .map_err(anyhow::Error::msg)?;
                if temp_path.exists() {
                    let canonical_temp = std::fs::canonicalize(temp_path)?;
                    if canonical_temp != temp_path
                        || canonical_temp.parent() != Some(canonical_temp_parent.as_path())
                    {
                        bail!("output_storage private scratch dir escapes configured temp_dir or identity changed");
                    }
                    let _ = fullmag_session::repository_path::checked_path(
                        &canonical_temp,
                        fullmag_runner::project_storage::OWNER_FILE,
                    )?;
                    if canonical_temp
                        .join(fullmag_runner::project_storage::OWNER_FILE)
                        .is_file()
                    {
                        let owner_raw =
                            fullmag_session::repository_path::read_bounded_regular_file(
                                &canonical_temp,
                                fullmag_runner::project_storage::OWNER_FILE,
                                64 * 1024,
                            )?;
                        let owner: serde_json::Value = serde_json::from_slice(&owner_raw)?;
                        if owner.get("schema").and_then(serde_json::Value::as_str)
                            != Some("fullmag.private_tmp.v1")
                            || owner.get("run_id").and_then(serde_json::Value::as_str)
                                != Some(expected_owner_run_id.as_str())
                            || owner.get("output_dir").and_then(serde_json::Value::as_str)
                                != Some(resolved_output_dir)
                        {
                            bail!("output_storage private scratch owner differs from failed attempt");
                        }
                        let candidate =
                            fullmag_session::repository_path::checked_path(&canonical_temp, "data")?;
                        fullmag_runner::project_storage::ensure_no_reparse_ancestors(&candidate)
                            .map_err(anyhow::Error::msg)?;
                        if let Some(capture) = artifact_generation::capture(&candidate)? {
                            return Ok((candidate, capture));
                        }
                    }
                }
            }
            if doc
                .get("temp_cleaned")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
                && doc.get("state").and_then(serde_json::Value::as_str) == Some("succeeded")
                && leaf.join("run.json").is_file()
            {
                let run_raw = fullmag_session::repository_path::read_bounded_regular_file(
                    &leaf,
                    "run.json",
                    256 * 1024,
                )?;
                let run_doc: serde_json::Value = serde_json::from_slice(&run_raw)?;
                let receipt_dir = run_doc
                    .get("attempt_receipt_directory")
                    .and_then(serde_json::Value::as_str)
                    .map(Path::new);
                let canonical_attempt = std::fs::canonicalize(attempt_dir)
                    .unwrap_or_else(|_| attempt_dir.to_path_buf());
                if run_doc.get("schema").and_then(serde_json::Value::as_str)
                    == Some("fullmag.accepted_project_output.v1")
                    && receipt_dir == Some(canonical_attempt.as_path())
                {
                    if let Some(capture) = artifact_generation::capture(&leaf)? {
                        return Ok((leaf, capture));
                    }
                }
            }
        }
    }
    bail!("modal publication recovery found no artifact generation for this failed attempt")
}

fn verify_solver_diagnostics_contract(
    capture: &artifact_generation::GenerationCapture,
    root: &Path,
    expected_mesh_topology: &str,
    relax_handoff: Option<&fullmag_runner::AcceptedFemRelaxStageHandoff>,
) -> Result<()> {
    let max_meta = u64::try_from(MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES)?;
    let manifest_bytes = capture.read_member_bounded_unchecked_current(
        root,
        "frequency_domain/manifest.v1.json",
        max_meta,
    )?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest_bytes)?;
    if let Some(manifest_topo) = manifest.get("source_mesh_topology_sha256") {
        if !manifest_topo.is_null() && manifest_topo.as_str() != Some(expected_mesh_topology) {
            bail!("modal generation manifest mesh topology fingerprint differs from accepted plan");
        }
    }
    let bytes = capture.read_member_bounded_unchecked_current(
        root,
        "eigen/diagnostics/solver.v1.json",
        max_meta,
    )?;
    let diag: serde_json::Value = serde_json::from_slice(&bytes)?;
    // Top-level source_mesh_topology_sha256 is optional on CPU-reference fallback runs,
    // but when present on solver diagnostics, manifest, or per-sample diagnostics it must match.
    if let Some(top_topo) = diag.get("source_mesh_topology_sha256") {
        if !top_topo.is_null() && top_topo.as_str() != Some(expected_mesh_topology) {
            bail!("modal generation solver diagnostics mesh topology fingerprint differs from accepted plan");
        }
    }
    if let Some(samples) = diag
        .get("sample_solver_diagnostics")
        .and_then(serde_json::Value::as_array)
    {
        for sample in samples {
            if let Some(sample_topo) = sample
                .get("diagnostics")
                .and_then(|d| d.get("source_mesh_topology_sha256"))
            {
                if !sample_topo.is_null() && sample_topo.as_str() != Some(expected_mesh_topology) {
                    bail!("modal generation per-sample solver diagnostics mesh topology fingerprint differs");
                }
            }
        }
    }
    if let Some(handoff) = relax_handoff {
        let expected_handoff = handoff.content_sha256();
        let mut saw_handoff = false;
        if let Some(found) = diag.get("relax_to_eigen_handoff_sha256") {
            if !found.is_null() {
                if found.as_str() != Some(expected_handoff) {
                    bail!("modal generation top-level Relax-to-Eigen handoff digest differs");
                }
                saw_handoff = true;
            }
        }
        if let Some(nested) = diag.get("relax_to_eigen_handoff") {
            if let Some(found) = nested.get("content_sha256") {
                if !found.is_null() {
                    if found.as_str() != Some(expected_handoff) {
                        bail!("modal generation nested Relax-to-Eigen handoff content_sha256 differs");
                    }
                    saw_handoff = true;
                }
            }
        }
        if let Some(samples) = diag
            .get("sample_solver_diagnostics")
            .and_then(serde_json::Value::as_array)
        {
            for sample in samples {
                if let Some(found) = sample
                    .get("diagnostics")
                    .and_then(|d| d.get("relax_to_eigen_handoff_sha256"))
                {
                    if !found.is_null() {
                        if found.as_str() != Some(expected_handoff) {
                            bail!("modal generation sample solver diagnostics Relax-to-Eigen handoff digest differs");
                        }
                        saw_handoff = true;
                    }
                }
            }
        }
        if !saw_handoff {
            bail!("modal generation solver diagnostics Relax-to-Eigen handoff digest is missing");
        }
    }
    Ok(())
}

fn count_modes_in_generation(
    capture: &artifact_generation::GenerationCapture,
    root: &Path,
) -> Result<usize> {
    let max_meta = u64::try_from(MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES)?;
    for rel in ["eigen/spectrum.v2.json", "eigen/path.json"] {
        if capture.commit.content.members.contains_key(rel) {
            let bytes = capture.read_member_bounded_unchecked_current(root, rel, max_meta)?;
            let doc: serde_json::Value = serde_json::from_slice(&bytes)?;
            let samples = doc["samples"]
                .as_array()
                .with_context(|| format!("modal `{rel}` is missing `samples` array"))?;
            let mut count = 0_usize;
            for sample in samples {
                let modes = sample["modes"]
                    .as_array()
                    .with_context(|| format!("modal `{rel}` sample is missing `modes` array"))?;
                count = count
                    .checked_add(modes.len())
                    .context("modal mode_count overflow")?;
            }
            return Ok(count);
        }
    }
    bail!("modal generation is missing both `eigen/spectrum.v2.json` and `eigen/path.json`")
}

fn preverify_all_generation_members_on_disk(
    capture: &artifact_generation::GenerationCapture,
    root: &Path,
) -> Result<()> {
    if capture.commit.content.members.is_empty()
        || capture.commit.content.members.len() > fullmag_application::MODAL_EIGEN_MANIFEST_MAX_MEMBERS
    {
        bail!("modal generation member count is empty or exceeds Stage 1 limit");
    }
    for (relative, member) in &capture.commit.content.members {
        let expected_hex = member
            .sha256
            .strip_prefix("sha256:")
            .filter(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
            .with_context(|| format!("invalid modal generation digest for `{relative}`"))?;
        let source_path = modal_adapter::checked_immutable_member_path(
            root,
            &capture.commit.generation_id,
            relative,
        )?;
        let measured = fullmag_session::frequency_domain_artifact_generation::hash_file_with_budget(
            &source_path,
            member.byte_length,
        )?;
        if measured.byte_length != member.byte_length
            || measured.sha256.strip_prefix("sha256:") != Some(expected_hex)
        {
            bail!(
                "modal generation member `{relative}` failed pre-write SHA-256 verification"
            );
        }
    }
    capture.ensure_current(root)?;
    Ok(())
}

fn check_existing_modal_recovery(
    store: &SessionStore,
    claim: &fullmag_application::TaskClaim,
    expected_solution_set_id: &str,
    generation_id: &str,
    mode_count: usize,
) -> Result<Option<RecoverModalPublicationResponse>> {
    let mut after = None;
    let mut reached_end = false;
    for _ in 0..64 {
        let page = store
            .solution_sets()
            .list_run_page(claim.run_id.as_str(), after.as_deref(), 50)?;
        for reference in page.items {
            if reference.solution_set_id == expected_solution_set_id {
                continue;
            }
            let solution = store
                .solution_sets()
                .read_revision(&reference.solution_set_id, reference.revision)?
                .context("modal publication recovery discovery revision absent")?;
            if solution.members.iter().any(|member| {
                member.task_id == claim.task_id.as_str()
                    && member.attempt_id == claim.attempt_id.as_str()
                    && member.ownership_epoch == claim.ownership_epoch.value()
                    && member.artifacts.iter().any(|artifact| {
                        artifact.schema_id == fullmag_runtime_control::MODAL_PUBLICATION_RECOVERY_SCHEMA
                    })
            }) {
                bail!("this modal attempt already has a publication recovery for a different generation_id");
            }
        }
        let Some(next) = page.next_after_directory else {
            reached_end = true;
            break;
        };
        after = Some(next);
    }
    if !reached_end {
        bail!("modal publication recovery discovery exceeds its bounded run catalog budget");
    }

    let Some(existing) = store.solution_sets().read(expected_solution_set_id)? else {
        return Ok(None);
    };
    let manifest_artifact = existing
        .members
        .first()
        .and_then(|member| {
            member
                .artifacts
                .iter()
                .find(|a| a.schema_id == "fullmag.study.modal_eigen_manifest@v2")
        })
        .context("existing recovered modal SolutionSet lacks modal_eigen_manifest@v2 artifact")?;
    let bytes = store
        .cas()
        .get_bounded(
            &manifest_artifact.object_ref,
            MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64,
        )?
        .context("existing recovered modal manifest CAS object absent")?;
    let manifest = decode_modal_eigen_manifest_v2(&bytes)?;
    if manifest.generation_id != generation_id {
        bail!("existing recovered modal manifest generation_id differs");
    }
    let mut verified_refs = BTreeMap::new();
    for (relative, member) in &manifest.members {
        if let Some(prev_len) = verified_refs.insert(member.object_ref.as_str(), member.byte_length)
        {
            if prev_len != member.byte_length {
                bail!(
                    "existing recovered modal member `{relative}` has conflicting byte_length for shared CAS `{}`",
                    member.object_ref
                );
            }
            continue;
        }
        let len = store
            .cas()
            .verified_length(&member.object_ref)?
            .with_context(|| {
                format!(
                    "existing recovered modal member `{relative}` CAS `{}` absent",
                    member.object_ref
                )
            })?;
        if len != member.byte_length {
            bail!("existing recovered modal member `{relative}` CAS length differs");
        }
    }
    Ok(Some(RecoverModalPublicationResponse {
        schema_version: RECOVER_MODAL_PUBLICATION_RESPONSE_SCHEMA.into(),
        run_id: claim.run_id.as_str().into(),
        solution_set_id: existing.solution_set_id,
        generation_id: manifest.generation_id,
        mode_count,
        member_count: manifest.member_count,
        logical_bytes: manifest.logical_bytes,
        unique_cas_bytes: manifest.unique_cas_bytes,
        already_recovered: true,
    }))
}

fn hash_json(value: &impl Serialize) -> Result<String> {
    Ok(fullmag_session::canonical_json_sha256(&serde_json::to_value(
        value,
    )?))
}

struct VerifiedModalAttempt {
    accepted: fullmag_runtime_control::AcceptedStudySnapshot,
    claim: fullmag_application::TaskClaim,
    step_id: String,
    plan: fullmag_ir::ExecutionPlanIR,
    preparation: fullmag_application::PreparationReceipt,
    durable_preparation: fullmag_session::FmsTaskPreparationReceipt,
    intent: fullmag_session::FmsRunIntent,
    task: fullmag_session::FmsTaskCatalogEntry,
    lease: fullmag_session::FmsResourceLease,
    exit: FmsWorkerProcessExitReceipt,
    started: WorkerExecutionStartedReceipt,
    generation_root: PathBuf,
    capture: artifact_generation::GenerationCapture,
    context: modal_adapter::ModalManifestPublishContext,
    mode_count: usize,
}

fn verify_under_writer(
    store: &SessionStore,
    run_id: &str,
    request: &RecoverModalPublicationRequest,
) -> Result<VerifiedModalAttempt> {
    let intent = store
        .read_run_intent(run_id)?
        .context("modal recovery run intent absent")?;
    let spec: RunSpecification = serde_json::from_value(intent.specification.clone())?;
    if spec.run_id.as_str() != run_id {
        bail!("modal recovery run_intent specification run_id mismatch");
    }
    let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
        store,
        &RunId::parse(run_id.to_owned()).map_err(|e| anyhow::anyhow!(e.to_string()))?,
        &spec.snapshot.project_id,
    )?;

    let catalog = store
        .read_run_catalog(run_id)?
        .context("modal recovery run catalog absent")?;
    let task = catalog
        .tasks
        .iter()
        .find(|t| t.task_id == request.task_id)
        .cloned()
        .context("modal recovery task absent")?;
    if task.lifecycle != FmsTaskLifecycle::Failed
        || task.attempt_id.as_deref() != Some(&request.attempt_id)
        || task.ownership_epoch != Some(request.ownership_epoch)
    {
        bail!("modal publication recovery requires the exact current Failed attempt");
    }
    if store
        .read_task_cancellation_intent(run_id, &request.task_id)?
        .is_some()
    {
        bail!("modal publication recovery refuses a durable cancellation");
    }
    if let Some(ac) = store.read_artifact_catalog(run_id)? {
        if ac.entries.iter().any(|entry| entry.task_id == request.task_id) {
            bail!("modal task already published artifacts in artifact_catalog");
        }
    }

    let step = accepted
        .study
        .steps
        .iter()
        .find(|s| {
            fullmag_session::task_id_for_study_step(run_id, &s.step_id)
                .is_ok_and(|tid| tid == request.task_id)
        })
        .context("modal recovery accepted step absent")?;
    if !step.enabled
        || !matches!(
            &step.kind,
            StudyStepKind::Primitive {
                stage_kind: StudyPrimitiveStageKind::Eigenmodes
            }
        )
    {
        bail!("modal publication recovery requires an enabled eigenmodes study step");
    }
    modal_adapter::validate_declared_outputs(&step.outputs)?;
    let lowered = accepted
        .lowered
        .steps
        .iter()
        .find(|s| s.step_id == step.step_id)
        .context("modal recovery lowered step absent")?;
    if task.input_fingerprint
        != fullmag_application::study_task_input_fingerprint(&accepted.run.specification, lowered)?
    {
        bail!("modal recovery task input differs from immutable acceptance");
    }
    let plan = lowered
        .execution_plan
        .clone()
        .context("modal recovery execution plan absent")?;
    let problem = accepted
        .catalog
        .entries()
        .iter()
        .find(|e| e.step_id() == step.step_id)
        .context("modal recovery accepted ProblemIR absent")?
        .problem()
        .clone();

    let genesis = task
        .coordinator_genesis
        .as_ref()
        .context("modal recovery task has no coordinator genesis")?;
    let checkpoint: fullmag_application::CoordinatorCheckpoint =
        serde_json::from_value(genesis.checkpoint.clone())?;
    let genesis_claim = checkpoint.claim;
    if genesis_claim.run_id.as_str() != run_id
        || genesis_claim.task_id.as_str() != request.task_id
        || genesis_claim.attempt_id.as_str() != request.attempt_id
        || genesis_claim.ownership_epoch.value() != request.ownership_epoch
    {
        bail!("modal recovery genesis identity differs");
    }
    let recovered = fullmag_runtime_control::recover_coordinator(store, &genesis_claim)?;
    if recovered.coordinator.task().lifecycle != TaskLifecycle::Failed
        || recovered
            .commands
            .iter()
            .any(|cmd| matches!(&cmd.command, WorkerCommand::Stop { .. }))
        || !recovered
            .events
            .iter()
            .any(|ev| matches!(&ev.event, fullmag_application::WorkerEvent::Failed { .. }))
        || recovered
            .events
            .iter()
            .any(|ev| matches!(&ev.event, fullmag_application::WorkerEvent::Completed { .. }))
    {
        bail!("modal recovery requires durable Failed coordinator history without Stop or Completed");
    }

    let replayed_claim = recovered.coordinator.claim().clone();
    let lease = store
        .read_resource_lease(
            run_id,
            &replayed_claim.lease.resource_id,
            replayed_claim.lease.lease_token.as_str(),
        )?
        .context("modal recovery resource lease absent")?;
    if spec.requested_execution.backend != "fem"
        || spec.requested_execution.precision != "double"
        || spec.requested_execution.mode != "strict"
        || plan.common.resolved_backend != fullmag_ir::BackendTarget::Fem
        || plan.common.execution_mode != fullmag_ir::ExecutionMode::Strict
    {
        bail!("modal publication recovery requires strict FP64 FEM execution");
    }
    let resolved_lease_device = resolve_requested_fem_device(
        &spec.requested_execution.device,
        lease.kind,
        lease.budget.gpu_memory_bytes,
    )?;
    if let Some(resolution) = &plan.provenance.fem_eigen_execution_resolution {
        let expected = match resolution.resolved_device {
            fullmag_ir::ExecutionDevice::Gpu => "gpu",
            fullmag_ir::ExecutionDevice::Cpu => "cpu",
            fullmag_ir::ExecutionDevice::Auto => {
                bail!("accepted FEM eigen plan resolved_device cannot be Auto")
            }
        };
        if resolved_lease_device != expected {
            bail!(
                "modal recovery lease device `{resolved_lease_device}` differs from planned device `{expected}`"
            );
        }
    }
    let exit = find_single_failed_exit_receipt(store, run_id, request, &lease)?;
    let proof_claim = released_modal_publication_claim(
        &genesis_claim,
        &replayed_claim,
        &lease,
        exit.lease_heartbeat_sequence,
    )?;

    let attempt_dir = existing_private_attempt_output_dir(store, &proof_claim)?;
    let started: WorkerExecutionStartedReceipt =
        read_attempt_receipt(&attempt_dir, WORKER_EXECUTION_STARTED_RECEIPT)?
            .context("modal recovery worker_execution_started.v1.json absent")?;
    let start_cmd = recovered
        .commands
        .iter()
        .find(|cmd| cmd.message_id == started.identity.start_message_id)
        .context("modal recovery Started command absent from journal")?;
    if !matches!(&start_cmd.command, WorkerCommand::Start) {
        bail!("modal recovery Started receipt does not point to a WorkerCommand::Start");
    }
    let expected_identity =
        worker_execution_identity_from_plan(start_cmd, &proof_claim, &plan, "default")?;
    if !started.identity.matches_same_attempt(&expected_identity) {
        bail!("modal recovery Started receipt plan or claim differs");
    }
    refuse_known_prelaunch_failure(&attempt_dir, &expected_identity)?;

    let preparation = accepted.read_task_preparation(store, &request.task_id)?;
    let fullmag_application::AcceptedPreparationReceipt::Solver(preparation) = preparation else {
        bail!("modal recovery preparation receipt is not a solver preparation");
    };
    let durable_preparation = store
        .read_task_preparation_receipt(run_id, &request.task_id)?
        .context("modal recovery durable preparation receipt absent")?;

    let eigen = fullmag_plan::accepted_fem_eigen_preparation_plan(
        fullmag_ir::BackendTarget::Fem,
        &plan,
    )?;
    if !eigen.operator.kind.is_fem_full_tangent() {
        bail!("modal publication recovery requires the full_2x2 passive FEM eigen operator");
    }
    let requires_handoff = step
        .inputs
        .iter()
        .any(|p| p.port_id == FEM_RELAX_STAGE_HANDOFF_PORT_ID)
        || matches!(
            eigen.equilibrium,
            fullmag_ir::EquilibriumSourceIR::RelaxedInitialState
        );
    let relax_handoff = if requires_handoff {
        let resolved_inputs = fullmag_runtime_control::resolve_accepted_study_inputs(
            store,
            run_id,
            &accepted,
            step,
            BTreeMap::new(),
            &catalog,
        )?;
        let resolved_task_input = recovered.coordinator.task().resolved_study_input(
            &proof_claim,
            &accepted.run.specification,
            lowered,
            &problem,
            &preparation,
            resolved_inputs,
        )?;
        let worker_step = fullmag_runtime_control::AcceptedWorkerStep {
            claim: proof_claim.clone(),
            step_id: step.step_id.clone(),
            study_inputs: step.inputs.clone(),
            initial_state_overlay: step.initial_state_overlay.clone(),
            problem: problem.clone(),
            execution_plan: plan.clone(),
            until_seconds: lowered.until_seconds,
            resolved_input: resolved_task_input,
        };
        let (_bound_plan, handoff) = crate::accepted_relax_equilibrium::prepare_modal_handoff(
            store,
            &accepted,
            &worker_step,
            &plan,
        )
        .context("verify Relax-to-Eigen handoff for modal publication recovery")?;
        Some(handoff)
    } else {
        None
    };

    let (generation_root, capture) = resolve_generation_root_and_capture(
        store,
        &attempt_dir,
        &proof_claim,
        &step.step_id,
        &problem,
    )?;
    if !capture.is_immutable() {
        bail!("modal publication recovery requires an immutable frequency_domain/generation.v2.json");
    }
    let producer = capture
        .commit
        .content
        .producer
        .as_ref()
        .context("immutable modal generation missing producer owner")?;
    if producer.run_id != run_id
        || producer.stage_id != step.step_id
        || !matches!(producer.stage_kind.as_str(), "eigenmodes" | "flat_eigenmodes")
    {
        bail!("modal generation producer owner differs from the exact failed task");
    }

    let expected_session_id = accepted
        .run
        .specification
        .parameters
        .pointer("/live_workspace/session_id")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(intent.idempotency_key.as_str());
    let runtime_id = format!(
        "runtime:modal:{}:epoch-{}",
        request.attempt_id, request.ownership_epoch
    );
    let identity = FrequencyDomainArtifactIdentity::try_new(
        expected_session_id,
        run_id,
        &step.step_id,
        &runtime_id,
    )?;
    let samples: Vec<[f64; 3]> = fullmag_runner::eigen::expand_k_sampling(eigen.k_sampling.as_ref())
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .map(|s| s.k_vector)
        .collect();
    let fem_bdmm_header = modal_adapter::fem_bdmm_header(eigen)?;
    let max_meta = u64::try_from(MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES)?;
    modal_adapter::validate_modal_control_json_members(
        &identity,
        &samples,
        Some(resolved_lease_device),
        fem_bdmm_header.as_ref(),
        |rel| capture.commit.content.members.contains_key(rel),
        |rel| {
            capture
                .read_member_bounded_unchecked_current(&generation_root, rel, max_meta)
                .map_err(Into::into)
        },
    )?;

    let expected_topology = eigen
        .mesh
        .mixed_topology_fingerprint_v3()
        .map_err(anyhow::Error::msg)?;
    verify_solver_diagnostics_contract(
        &capture,
        &generation_root,
        &expected_topology,
        relax_handoff.as_ref(),
    )?;
    let mode_count = count_modes_in_generation(&capture, &generation_root)?;
    preverify_all_generation_members_on_disk(&capture, &generation_root)?;

    let context = modal_adapter::ModalManifestPublishContext {
        bdmm_basis: None,
        fem_bdmm_header,
        identity,
        task_id: request.task_id.clone(),
        attempt_id: request.attempt_id.clone(),
        ownership_epoch: request.ownership_epoch,
        case_id: "default".into(),
        samples,
        resolved_device: Some(resolved_lease_device.to_owned()),
    };
    let step_id = step.step_id.clone();
    Ok(VerifiedModalAttempt {
        accepted,
        claim: proof_claim,
        step_id,
        plan,
        preparation,
        durable_preparation,
        intent,
        task,
        lease,
        exit,
        started,
        generation_root,
        capture,
        context,
        mode_count,
    })
}

/// Recover an immutable `generation.v2.json` modal generation from a failed GPU or
/// CPU attempt without `worker_execution_completed.v1.json`, publishing a closed
/// `SolutionSet` while keeping `run_catalog`, `artifact_catalog`, leases, exit
/// receipts, and coordinator journal immutable.
pub fn recover_modal_publication(
    store: &SessionStore,
    run_id: &str,
    request: &RecoverModalPublicationRequest,
) -> Result<RecoverModalPublicationResponse> {
    recover_modal_publication_with_post_manifest_hook(store, run_id, request, None)
}

fn recover_modal_publication_with_post_manifest_hook(
    store: &SessionStore,
    run_id: &str,
    request: &RecoverModalPublicationRequest,
    after_manifest_pin: Option<Box<dyn FnOnce(&SessionStore, &str) -> Result<()>>>,
) -> Result<RecoverModalPublicationResponse> {
    validate_request(run_id, request)?;
    let _writer = store.write_transaction()?;
    let verified = verify_under_writer(store, run_id, request)?;
    let expected_solution_set_id = format!(
        "recovered-modal-{}",
        fullmag_session::canonical_json_sha256(&serde_json::json!({
            "run_id": run_id,
            "task_id": request.task_id,
            "attempt_id": request.attempt_id,
            "ownership_epoch": request.ownership_epoch,
            "generation_id": verified.capture.commit.generation_id,
        }))
    );

    if let Some(existing) = check_existing_modal_recovery(
        store,
        &verified.claim,
        &expected_solution_set_id,
        &verified.capture.commit.generation_id,
        verified.mode_count,
    )? {
        return Ok(existing);
    }

    let recovered_at = chrono::Utc::now().to_rfc3339();
    let recovery = ModalEigenManifestRecovery {
        source_attempt_id: request.attempt_id.clone(),
        source_ownership_epoch: request.ownership_epoch,
        source_exit_receipt_id: verified.exit.receipt_id.clone(),
        recovered_at: recovered_at.clone(),
        verification_mode: VERIFICATION_MODE.into(),
    };
    let mut pin_scope = store.cas().pin_scope();
    let outcome = (|| -> Result<RecoverModalPublicationResponse> {
        let manifest_output = modal_adapter::publish_streaming_manifest_v2_in_scope(
            store,
            &verified.context,
            &verified.generation_root,
            Some(recovery),
            &mut pin_scope,
        )?;
        let manifest = decode_modal_eigen_manifest_v2(&manifest_output.bytes)?;
        let manifest_ref = pin_scope.put(&manifest_output.bytes)?;
        if let Some(hook) = after_manifest_pin {
            hook(store, &expected_solution_set_id)?;
        }

        let mut journal = store.read_coordinator_journal(run_id)?;
        journal.sort_by(|a, b| a.entry_id.cmp(&b.entry_id));
        let evidence = serde_json::json!({
            "schema_version": fullmag_runtime_control::MODAL_PUBLICATION_RECOVERY_SCHEMA,
            "original_task_status": "failed",
            "action": "recover_modal_publication_only",
            "scientific_assessment": "unassessed",
            "run_id": run_id,
            "task_id": request.task_id,
            "attempt_id": request.attempt_id,
            "ownership_epoch": request.ownership_epoch,
            "reason": request.reason,
            "resource_kind": if verified.claim.lease.kind == ResourceKind::Gpu { "gpu" } else { "cpu" },
            "resource_id": verified.claim.lease.resource_id,
            "gpu_memory_bytes": verified.claim.lease.budget.gpu_memory_bytes,
            "generation_id": manifest.generation_id,
            "manifest_object_ref": manifest_ref,
            "manifest_byte_length": manifest_output.bytes.len() as u64,
            "logical_bytes": manifest.logical_bytes,
            "unique_cas_bytes": manifest.unique_cas_bytes,
            "member_count": manifest.member_count,
            "mode_count": verified.mode_count,
            "exit_receipt_id": verified.exit.receipt_id,
            "recovered_at": recovered_at,
            "verification_mode": VERIFICATION_MODE,
            "verified_evidence": {
                "run_spec_sha256": verified.accepted.run.specification.fingerprint()?,
                "plan_sha256": hash_json(&verified.plan)?,
                "preparation_sha256": hash_json(&verified.preparation)?,
                "durable_preparation_sha256": hash_json(&verified.durable_preparation)?,
                "run_intent_sha256": hash_json(&verified.intent)?,
                "task_sha256": hash_json(&verified.task)?,
                "lease_sha256": hash_json(&verified.lease)?,
                "journal_sha256": hash_json(&journal)?,
                "started_sha256": hash_json(&verified.started)?,
                "exit_receipt_sha256": hash_json(&verified.exit)?,
                "generation_id": manifest.generation_id,
                "manifest_sha256": manifest_ref,
            },
        });
        let solution = fullmag_runtime_control::publish_recovered_modal_solution(
            store,
            &verified.accepted,
            &verified.claim,
            &verified.step_id,
            &manifest_output,
            &evidence,
        )?;
        Ok(RecoverModalPublicationResponse {
            schema_version: RECOVER_MODAL_PUBLICATION_RESPONSE_SCHEMA.into(),
            run_id: run_id.into(),
            solution_set_id: solution.solution_set_id,
            generation_id: manifest.generation_id,
            mode_count: verified.mode_count,
            member_count: manifest.member_count,
            logical_bytes: manifest.logical_bytes,
            unique_cas_bytes: manifest.unique_cas_bytes,
            already_recovered: false,
        })
    })();
    match outcome {
        Ok(response) => {
            if let Err(err) = pin_scope.release_pins() {
                tracing::warn!(
                    error = %err,
                    "deferring scoped modal recovery pin release after durable SolutionSet commit"
                );
            }
            Ok(response)
        }
        Err(err) => {
            let _ = pin_scope.release_pins();
            Err(err)
        }
    }
}

pub(crate) fn run_cli_from_args<I>(args: I) -> Result<()>
where
    I: IntoIterator<Item = OsString>,
{
    let mut options = BTreeMap::<String, OsString>::new();
    let mut iter = args.into_iter();
    while let Some(flag) = iter.next() {
        let flag = flag
            .into_string()
            .map_err(|_| anyhow::anyhow!("modal recovery CLI option must be valid UTF-8"))?;
        if ![
            "--store-root",
            "--run-id",
            "--task-id",
            "--attempt-id",
            "--epoch",
            "--reason",
        ]
        .contains(&flag.as_str())
        {
            bail!("unknown modal recovery CLI option: {flag}");
        }
        let value = iter
            .next()
            .with_context(|| format!("modal recovery option `{flag}` requires a value"))?;
        if options.insert(flag.clone(), value).is_some() {
            bail!("duplicate modal recovery CLI option: {flag}");
        }
    }
    let store_root = PathBuf::from(
        options
            .remove("--store-root")
            .context("modal recovery requires --store-root")?,
    );
    let take_utf8 = |map: &mut BTreeMap<String, OsString>, key: &str| -> Result<String> {
        map.remove(key)
            .with_context(|| format!("modal recovery requires {key}"))?
            .into_string()
            .map_err(|_| anyhow::anyhow!("modal recovery {key} must be valid UTF-8"))
    };
    let run_id = take_utf8(&mut options, "--run-id")?;
    let task_id = take_utf8(&mut options, "--task-id")?;
    let attempt_id = take_utf8(&mut options, "--attempt-id")?;
    let epoch: u64 = take_utf8(&mut options, "--epoch")?
        .parse()
        .context("modal recovery --epoch must be an unsigned integer")?;
    let reason = take_utf8(&mut options, "--reason")?;

    let store = SessionStore::open_existing(&store_root)?;
    let request = RecoverModalPublicationRequest {
        task_id,
        attempt_id,
        ownership_epoch: epoch,
        reason,
    };
    let response = recover_modal_publication(&store, &run_id, &request)?;
    println!("{}", serde_json::to_string(&response)?);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use fullmag_application::{
        encode_fem_relax_stage_handoff, AcceptedPreparationReceipt, DurableWorkerCoordinator,
        FemRelaxStageHandoff, FemRelaxStageHandoffProducer, ProjectId, ProjectSnapshot,
        RequestedExecution, RequestedResourceBudget, ResourceBudget, ResourceKind, ResourceLease,
        RunSpecification, ScientificAssessment, StudyId, StudyReference, TaskId, TaskRecord,
        WorkerCommand, WorkerCoordinator, WorkerEvent, WorkerEventEnvelope,
        FEM_RELAX_STAGE_HANDOFF_CODEC_ID, FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION,
        FEM_RELAX_STAGE_HANDOFF_MAX_BYTES, FEM_RELAX_STAGE_HANDOFF_PORT_ID,
        MODAL_EIGEN_OUTPUT_PORT, WORKER_PROTOCOL_SCHEMA,
    };
    use fullmag_authoring::{StudyPlan, STUDY_PLAN_SCHEMA_VERSION};
    use fullmag_ir::{BackendTarget, ProblemIR};
    use fullmag_plan::{
        lower_study_plan_with_catalog, StudyProblemCatalog, StudyProblemCatalogEntry,
    };
    use fullmag_runner::artifact_generation::{self, PublicationOwner};
    use fullmag_runner::{
        fem_mesh_topology_fingerprint, fem_relax_equilibrium_identity_signatures,
        recomputed_fem_equilibrium_content_sha256,
        recomputed_fem_linearization_certificate_sha256, AcceptedFemRelaxExactArtifacts,
        AcceptedFemRelaxStageHandoff, CertifiedFemEquilibriumFields, FemMeshPayload,
        FemRelaxationProducerBuildIdentity, FemRelaxationProducerPayloadRef,
        FemRelaxationProducerPayloads, FemRelaxationProducerPlanSnapshot,
        FemRelaxationProducerProvenance, RecomputedFemLinearizationCertificateV1,
        FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1, FEM_RELAXATION_PRODUCER_PROVENANCE_V1,
    };
    use fullmag_session::{
        FmsCoordinatorWatermark, FmsResourceBudget, FmsResourceKind, FmsResourceLease,
        FmsResourceLeaseState, FmsRunCatalog, FmsRunIntent, FmsTaskCatalogEntry,
        FmsTaskLifecycle, FmsTaskPreparationReceipt, FmsTaskReadiness, FmsWorkerProcessExitReceipt,
        FMS_RESOURCE_LEASE_SCHEMA, FMS_RUN_CATALOG_SCHEMA,
        FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA,
    };
    use serde_json::json;

    fn complete_test_airbox_boundaries(mesh: &mut fullmag_ir::MeshIR) {
        let mut topology: BTreeMap<[u32; 3], Vec<bool>> = BTreeMap::new();
        for (index, element) in mesh.require_tet4_elements().unwrap().iter().enumerate() {
            let is_air = mesh.element_markers.get(index).copied().unwrap_or(1) == 0;
            for mut face in [
                [element[0], element[1], element[2]],
                [element[0], element[1], element[3]],
                [element[0], element[2], element[3]],
                [element[1], element[2], element[3]],
            ] {
                face.sort_unstable();
                topology.entry(face).or_default().push(is_air);
            }
        }
        let existing = mesh
            .require_tri3_boundary_faces()
            .unwrap()
            .iter()
            .map(|face| {
                let mut key = *face;
                key.sort_unstable();
                key
            })
            .collect::<std::collections::BTreeSet<_>>();
        let mut next_marker = mesh.boundary_markers.iter().copied().max().unwrap_or(0) + 1;
        let outer_marker = next_marker;
        next_marker += 1;
        let magnetic_marker = next_marker;
        next_marker += 1;
        let interface_marker = next_marker;
        for (face, adjacent) in topology {
            if existing.contains(&face) {
                continue;
            }
            let marker = match adjacent.as_slice() {
                [is_air] if *is_air => outer_marker,
                [is_air] if !*is_air => magnetic_marker,
                [first, second] if first != second => interface_marker,
                _ => continue,
            };
            mesh.push_tri3_facet(face).unwrap();
            mesh.boundary_markers.push(marker);
        }
    }

    fn shared_domain_fem_base_problem() -> ProblemIR {
        let mut ir = ProblemIR::bootstrap_example();
        ir.backend_policy.requested_backend = BackendTarget::Fem;
        ir.backend_policy.execution_precision = fullmag_ir::ExecutionPrecision::Double;
        ir.validation_profile.execution_mode = fullmag_ir::ExecutionMode::Strict;
        ir.backend_policy.discretization_hints = Some(fullmag_ir::DiscretizationHintsIR {
            fdm: None,
            fem: Some(fullmag_ir::FemHintsIR {
                geometry_order: None,
                p2_formulation: None,
                gpu_bb_preconditioner: None,
                order: 1,
                hmax: 2e-9,
                mesh: Some("meshes/unit_tet.msh".to_string()),
                demag_solver_policy: None,
            }),
            hybrid: None,
        });
        let mut mesh = fullmag_ir::MeshIR {
            quadratic_geometry: None,
            mesh_name: "strip_air_open".to_string(),
            nodes: vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [-2.0, -2.0, -2.0],
                [2.0, -2.0, -2.0],
                [-2.0, 2.0, -2.0],
                [-2.0, -2.0, 2.0],
            ],
            cells: fullmag_ir::FemConnectivityIR::from_tet4(vec![[0, 1, 2, 3], [4, 5, 6, 7]]),
            element_markers: vec![1, 0],
            facets: fullmag_ir::FemFacetConnectivityIR::from_tri3(vec![]),
            boundary_markers: vec![],
            periodic_boundary_pairs: Vec::new(),
            periodic_node_pairs: Vec::new(),
            per_domain_quality: std::collections::HashMap::new(),
        };
        complete_test_airbox_boundaries(&mut mesh);
        ir.geometry_assets = Some(fullmag_ir::GeometryAssetsIR {
            fdm_grid_assets: vec![],
            fem_mesh_assets: vec![],
            fem_domain_mesh_asset: Some(fullmag_ir::FemDomainMeshAssetIR {
                mesh_source: Some("meshes/unit_tet.msh".to_string()),
                mesh: Some(mesh),
                region_markers: vec![fullmag_ir::FemDomainRegionMarkerIR {
                    geometry_name: "strip".to_string(),
                    marker: 1,
                }],
                object_region_markers: Vec::new(),
                build_report: None,
            }),
        });
        ir.energy_terms = vec![
            fullmag_ir::EnergyTermIR::Exchange,
            fullmag_ir::EnergyTermIR::Demag {
                realization: fullmag_ir::RequestedFemDemagIR::Auto,
            },
        ];
        ir
    }

    fn relax_problem_ir() -> ProblemIR {
        let mut ir = shared_domain_fem_base_problem();
        ir.study = fullmag_ir::StudyIR::Relaxation {
            algorithm: fullmag_ir::RelaxationAlgorithmIR::LlgOverdamped,
            dynamics: Some(ir.study.dynamics().clone()),
            stop: fullmag_ir::RelaxStopIR {
                torque_tolerance_apm: Some(1e-3),
                energy_tolerance_j: Some(1e-12),
                max_steps: Some(250),
                max_relaxation_time_s: None,
            },
            sampling: ir.study.sampling().clone(),
            mechanics: None,
        };
        ir
    }

    fn eigen_problem_ir(gpu: bool) -> ProblemIR {
        let mut ir = shared_domain_fem_base_problem();
        ir.problem_meta.runtime_metadata.insert(
            "runtime_selection".into(),
            json!({ "device": if gpu { "gpu" } else { "cpu" } }),
        );
        ir.study = fullmag_ir::StudyIR::Eigenmodes {
            dynamics: ir.study.dynamics().clone(),
            operator: fullmag_ir::EigenOperatorConfigIR {
                kind: fullmag_ir::EigenOperatorIR::Full2x2,
                include_demag: true,
            },
            count: 2,
            target: fullmag_ir::EigenTargetIR::FrequencyWindow {
                frequency_min_hz: 0.0,
                frequency_max_hz: 20.0e9,
            },
            equilibrium: fullmag_ir::EquilibriumSourceIR::RelaxedInitialState,
            k_sampling: Some(fullmag_ir::KSamplingIR::Single {
                k_vector: [0.0, 0.0, 0.0],
            }),
            bias_field_sweep: None,
            normalization: fullmag_ir::EigenNormalizationIR::UnitL2,
            damping_policy: fullmag_ir::EigenDampingPolicyIR::Ignore,
            spin_wave_bc: fullmag_ir::SpinWaveBoundaryConditionIR::default(),
            magnetostatic_bc: fullmag_ir::MagnetostaticBoundaryConditionIR::OpenAirboxK0,
            mode_tracking: None,
            include_mechanics: false,
            equilibrium_mechanics: None,
            mechanical_damping_policy: None,
            sampling: fullmag_ir::SamplingIR {
                table_autosave: None,
                stage_autosave: None,
                outputs: vec![
                    fullmag_ir::OutputIR::EigenSpectrum {
                        quantity: "eigenfrequency".to_string(),
                        scope: None,
                        fourier_projection: None,
                    },
                    fullmag_ir::OutputIR::EigenMode {
                        field: "mode".to_string(),
                        all_modes: true,
                        indices: vec![],
                        branches: vec![],
                        sample_selector: None,
                        profile: fullmag_ir::ModalStorageProfileIR::Scientific,
                        legacy_export: false,
                    },
                ],
            },
        };
        ir
    }

    fn native_fem_evidence_for_mesh(
        mesh: &fullmag_ir::MeshIR,
        fe_order: u32,
    ) -> fullmag_plan::NativeFemMeshSpaceEvidence {
        let fingerprint = |hex: char| format!("sha256:{}", hex.to_string().repeat(64));
        fullmag_plan::NativeFemMeshSpaceEvidence {
            abi_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_ABI_VERSION,
            producer_id: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_ID.into(),
            schema_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_SCHEMA_VERSION.into(),
            producer_version: fullmag_plan::preparation::NATIVE_FEM_MESH_SPACE_PRODUCER_VERSION
                .into(),
            mesh_matches_canonical_input: true,
            canonical_mesh_fingerprint: mesh.topology_fingerprint_v6(),
            topology_fingerprint: fingerprint('8'),
            marker_map_fingerprint: fingerprint('9'),
            quality_fingerprint: fingerprint('a'),
            space_fingerprint: fingerprint('b'),
            mesh_dimension: 3,
            fe_family: "H1".into(),
            fe_order,
            node_count: mesh.nodes.len() as u64,
            cell_count: mesh.cells.types.len() as u64,
            boundary_element_count: mesh.facets.len() as u64,
            local_dof_count: mesh.nodes.len() as u64,
            true_dof_count: mesh.nodes.len() as u64,
            quality_sample_count: 4,
            invalid_cell_count: 0,
            min_jacobian_determinant: 1.0e-27,
            max_jacobian_determinant: 2.0e-27,
        }
    }

    pub(crate) struct FailedModalAttemptFixture {
        pub(crate) _dir: tempfile::TempDir,
        pub(crate) store: SessionStore,
        pub(crate) run_id: String,
        pub(crate) task_id: String,
        pub(crate) attempt_id: String,
        pub(crate) ownership_epoch: u64,
        pub(crate) resource_id: String,
        pub(crate) lease_token: String,
        pub(crate) step_id: String,
        pub(crate) attempt_dir: PathBuf,
        pub(crate) generation_root: PathBuf,
        pub(crate) device: &'static str,
        pub(crate) mesh_topology_sha256: String,
        pub(crate) relax_handoff_sha256: String,
        pub(crate) session_id: String,
        pub(crate) runtime_id: String,
        pub(crate) generation_id: String,
    }

    fn modal_manifest_json(
        session_id: &str,
        run_id: &str,
        step_id: &str,
        runtime_id: &str,
        device: &str,
    ) -> serde_json::Value {
        json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": session_id,
            "run_id": run_id,
            "stage_id": step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": runtime_id,
            "requested_execution": {
                "backend": "fem",
                "device": device,
                "precision": "double",
                "operator": "full_2x2",
                "execution_mode": "strict",
            },
            "resolved_execution": {
                "device": device,
            },
        })
    }

    fn prefixed_sha256(bytes: &[u8]) -> String {
        format!("sha256:{}", fullmag_session::hex_sha256(bytes))
    }

    fn framed_sha256(namespace: &str, bytes: &[u8]) -> String {
        let mut preimage = Vec::new();
        preimage.extend_from_slice(namespace.as_bytes());
        preimage.push(0);
        preimage.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        preimage.extend_from_slice(bytes);
        prefixed_sha256(&preimage)
    }

    pub(crate) fn setup_failed_modal_attempt(gpu: bool) -> FailedModalAttemptFixture {
        setup_failed_modal_attempt_inner(gpu, false)
    }

    fn setup_failed_modal_attempt_with_output_storage(gpu: bool) -> FailedModalAttemptFixture {
        setup_failed_modal_attempt_inner(gpu, true)
    }

    fn setup_failed_modal_attempt_inner(
        gpu: bool,
        with_output_storage: bool,
    ) -> FailedModalAttemptFixture {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path().join("store")).unwrap();
        let relax_step_id = "relax".to_string();
        let step_id = "eigen".to_string();
        let session_id = "sim-modal-pub-recovery".to_string();
        let device = if gpu { "gpu" } else { "cpu" };
        let mut eigen_prob = eigen_problem_ir(gpu);
        if with_output_storage {
            let results_dir = dir.path().join("project-results");
            let scratch_dir = dir.path().join("project-scratch");
            std::fs::create_dir_all(&results_dir).unwrap();
            std::fs::create_dir_all(&scratch_dir).unwrap();
            let output_storage = fullmag_ir::OutputStorageIR {
                output_dir: Some(results_dir.to_string_lossy().into_owned()),
                temp_dir: Some(scratch_dir.to_string_lossy().into_owned()),
                ..Default::default()
            };
            eigen_prob.problem_meta.runtime_metadata.insert(
                "output_storage".into(),
                serde_json::to_value(output_storage).unwrap(),
            );
            eigen_prob.problem_meta.runtime_metadata.insert(
                "output_storage_source_dir".into(),
                json!(dir.path().to_string_lossy().into_owned()),
            );
        }
        let study: StudyPlan = serde_json::from_value(json!({
            "schema_version": STUDY_PLAN_SCHEMA_VERSION,
            "study_id": "modal-pub-recovery",
            "revision": 1,
            "steps": [
                {
                    "step_id": relax_step_id,
                    "label": relax_step_id,
                    "kind": {"kind": "primitive", "stage_kind": "relax"},
                    "model": {"model_id": "m", "version": "v1"},
                    "solver_config": {"preset_id": "s", "version": "v1"},
                    "discretization": {"recipe_id": "d", "version": "v1"},
                    "execution_profile": {"profile_id": "e", "version": "v1"},
                    "inputs": [],
                    "outputs": [{"port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID, "data_kind": "artifact"}],
                    "acceptance": {"kind": "any"},
                    "acquisition": "exclusive",
                    "completion_dependencies": []
                },
                {
                    "step_id": step_id,
                    "label": step_id,
                    "kind": {"kind": "primitive", "stage_kind": "eigenmodes"},
                    "model": {"model_id": "m", "version": "v1"},
                    "solver_config": {"preset_id": "s", "version": "v1"},
                    "discretization": {"recipe_id": "d", "version": "v1"},
                    "execution_profile": {"profile_id": "e", "version": "v1"},
                    "inputs": [{
                        "port_id": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                        "data_kind": "artifact",
                        "required": true,
                        "source": {
                            "kind": "step_output",
                            "step_id": relax_step_id,
                            "port": FEM_RELAX_STAGE_HANDOFF_PORT_ID,
                            "case_id": "default"
                        }
                    }],
                    "outputs": [{"port_id": MODAL_EIGEN_OUTPUT_PORT, "data_kind": "artifact"}],
                    "acceptance": {"kind": "any"},
                    "acquisition": "exclusive",
                    "completion_dependencies": []
                }
            ]
        }))
        .unwrap();
        let catalog = StudyProblemCatalog::from_entries(
            &study,
            vec![
                StudyProblemCatalogEntry::from_step(&study.steps[0], relax_problem_ir()),
                StudyProblemCatalogEntry::from_step(&study.steps[1], eigen_prob),
            ],
        )
        .unwrap();
        let _lowered = lower_study_plan_with_catalog(&study, &catalog).unwrap();
        let definition_ref = store.cas().put(b"{}").unwrap();
        let study_ref = store
            .cas()
            .put(&study.canonical_json_bytes().unwrap())
            .unwrap();
        let catalog_ref = store
            .cas()
            .put(&fullmag_session::canonical_json_bytes(
                &serde_json::to_value(&catalog).unwrap(),
            ))
            .unwrap();
        let gpu_mem = if gpu { 256 * 1024 * 1024 } else { 0 };
        let specification = RunSpecification::new(
            ProjectSnapshot {
                project_id: ProjectId::new(),
                definition_revision: 1,
                definition_sha256: definition_ref.clone(),
            },
            StudyReference {
                study_id: StudyId::parse("modal-pub-recovery").unwrap(),
                plan_version: STUDY_PLAN_SCHEMA_VERSION.into(),
                plan_sha256: study_ref.clone(),
            },
            catalog_ref.clone(),
            json!({"live_workspace": {"session_id": session_id}}),
            RequestedExecution {
                backend: "fem".into(),
                device: if gpu { "gpu" } else { "cpu" }.into(),
                precision: "double".into(),
                mode: "strict".into(),
                minimum_resources: Some(RequestedResourceBudget {
                    cpu_millis: 1000,
                    memory_bytes: 512 * 1024 * 1024,
                    gpu_memory_bytes: gpu_mem,
                    storage_bytes: 512 * 1024 * 1024,
                }),
            },
        );
        let run_id = specification.run_id.as_str().to_owned();
        let mut intent = FmsRunIntent::new(
            &run_id,
            &session_id,
            serde_json::to_value(&specification).unwrap(),
        );
        intent.definition_object_ref = Some(definition_ref);
        intent.study_object_ref = Some(study_ref);
        intent.study_catalog_object_ref = Some(catalog_ref);
        store.commit_run_intent(&intent).unwrap();

        let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
            &store,
            &specification.run_id,
            &specification.snapshot.project_id,
        )
        .unwrap();
        let now = chrono::Utc::now();

        // 1. Succeeded predecessor Relax task + Relax->Eigen handoff artifact.
        let mut relax_task = TaskRecord::new(
            specification.run_id.clone(),
            fullmag_application::study_task_input_fingerprint(
                &specification,
                &accepted.lowered.steps[0],
            )
            .unwrap(),
        )
        .unwrap();
        relax_task.task_id = TaskId::parse(
            fullmag_session::task_id_for_study_step(&run_id, &relax_step_id).unwrap(),
        )
        .unwrap();
        relax_task.queue().unwrap();
        let relax_claim = relax_task
            .claim(
                ResourceLease::new(
                    "cpu-relax-0",
                    ResourceKind::Cpu,
                    ResourceBudget {
                        cpu_millis: 1000,
                        memory_bytes: 512 * 1024 * 1024,
                        gpu_memory_bytes: 0,
                        storage_bytes: 512 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let mut task = TaskRecord::new(
            specification.run_id.clone(),
            fullmag_application::study_task_input_fingerprint(
                &specification,
                &accepted.lowered.steps[1],
            )
            .unwrap(),
        )
        .unwrap();
        task.task_id =
            TaskId::parse(fullmag_session::task_id_for_study_step(&run_id, &step_id).unwrap())
                .unwrap();
        task.queue().unwrap();
        let resource_id = if gpu { "gpu-0" } else { "cpu-0" }.to_string();
        let claim = task
            .claim(
                ResourceLease::new(
                    resource_id.clone(),
                    if gpu {
                        ResourceKind::Gpu
                    } else {
                        ResourceKind::Cpu
                    },
                    ResourceBudget {
                        cpu_millis: 1000,
                        memory_bytes: 512 * 1024 * 1024,
                        gpu_memory_bytes: gpu_mem,
                        storage_bytes: 512 * 1024 * 1024,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.clone(),
                revision: 1,
                updated_at: now,
                tasks: vec![
                    FmsTaskCatalogEntry {
                        task_id: relax_task.task_id.as_str().into(),
                        input_fingerprint: relax_task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Accepted,
                        readiness: FmsTaskReadiness::Blocked {
                            reason: fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON.into(),
                        },
                        observation: None,
                        attempt_id: None,
                        ownership_epoch: None,
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: None,
                        coordinator_watermark: None,
                        coordinator_genesis: None,
                    },
                    FmsTaskCatalogEntry {
                        task_id: task.task_id.as_str().into(),
                        input_fingerprint: task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Accepted,
                        readiness: FmsTaskReadiness::Blocked {
                            reason: fullmag_session::FMS_TASK_AWAITING_PREPARATION_REASON.into(),
                        },
                        observation: None,
                        attempt_id: None,
                        ownership_epoch: None,
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: None,
                        coordinator_watermark: None,
                        coordinator_genesis: None,
                    },
                ],
            })
            .unwrap();

        let relax_plan = accepted.lowered.steps[0].execution_plan.clone().unwrap();
        let fullmag_ir::BackendPlanIR::Fem(ref source_fem) = relax_plan.backend_plan else {
            unreachable!()
        };
        let relax_native = native_fem_evidence_for_mesh(&source_fem.mesh, source_fem.fe_order);
        let relax_prep = accepted
            .materialize_fem_preparation_receipt(
                format!("prep-{}", relax_claim.task_id.as_str()),
                &relax_step_id,
                &relax_native,
            )
            .unwrap();
        store
            .commit_task_preparation_receipt(
                &FmsTaskPreparationReceipt::new(
                    &run_id,
                    &relax_step_id,
                    relax_task.input_fingerprint.clone(),
                    relax_prep.preparation_id.clone(),
                    relax_prep.plan_fingerprint.clone(),
                    AcceptedPreparationReceipt::Solver(relax_prep.clone())
                        .payload()
                        .unwrap(),
                )
                .unwrap(),
            )
            .unwrap();

        let plan = accepted.lowered.steps[1].execution_plan.clone().unwrap();
        let fullmag_ir::BackendPlanIR::FemEigen(ref fem_eigen) = plan.backend_plan else {
            unreachable!()
        };
        let mesh_topology_sha256 = fem_eigen.mesh.mixed_topology_fingerprint_v3().unwrap();
        let native = native_fem_evidence_for_mesh(&fem_eigen.mesh, fem_eigen.fe_order);
        let preparation = accepted
            .materialize_fem_eigen_preparation_receipt(
                format!("prep-{}", claim.task_id.as_str()),
                &step_id,
                &native,
            )
            .unwrap();
        let prep_payload = AcceptedPreparationReceipt::Solver(preparation.clone())
            .payload()
            .unwrap();
        store
            .commit_task_preparation_receipt(
                &FmsTaskPreparationReceipt::new(
                    &run_id,
                    &step_id,
                    task.input_fingerprint.clone(),
                    preparation.preparation_id.clone(),
                    preparation.plan_fingerprint.clone(),
                    prep_payload,
                )
                .unwrap(),
            )
            .unwrap();

        store
            .commit_run_catalog(&FmsRunCatalog {
                schema_version: FMS_RUN_CATALOG_SCHEMA.into(),
                run_id: run_id.clone(),
                revision: 2,
                updated_at: now,
                tasks: vec![
                    FmsTaskCatalogEntry {
                        task_id: relax_task.task_id.as_str().into(),
                        input_fingerprint: relax_task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Preparing,
                        readiness: FmsTaskReadiness::Ready,
                        observation: None,
                        attempt_id: Some(relax_claim.attempt_id.as_str().into()),
                        ownership_epoch: Some(relax_claim.ownership_epoch.value()),
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: Some(relax_claim.lease.resource_id.clone()),
                        coordinator_watermark: Some(FmsCoordinatorWatermark::default()),
                        coordinator_genesis: None,
                    },
                    FmsTaskCatalogEntry {
                        task_id: task.task_id.as_str().into(),
                        input_fingerprint: task.input_fingerprint.clone(),
                        lifecycle: FmsTaskLifecycle::Queued,
                        readiness: FmsTaskReadiness::Blocked {
                            reason: "awaiting dependency resolution and runtime admission".into(),
                        },
                        observation: None,
                        attempt_id: None,
                        ownership_epoch: None,
                        resolved_input_fingerprint: None,
                        artifact_ids: vec![],
                        resource_id: None,
                        coordinator_watermark: None,
                        coordinator_genesis: None,
                    },
                ],
            })
            .unwrap();

        let relax_lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: relax_claim.lease.resource_id.clone(),
            kind: FmsResourceKind::Cpu,
            budget: FmsResourceBudget {
                cpu_millis: 1000,
                memory_bytes: 512 * 1024 * 1024,
                gpu_memory_bytes: 0,
                storage_bytes: 512 * 1024 * 1024,
            },
            run_id: run_id.clone(),
            task_id: relax_claim.task_id.as_str().into(),
            attempt_id: relax_claim.attempt_id.as_str().into(),
            ownership_epoch: relax_claim.ownership_epoch.value(),
            lease_token: relax_claim.lease.lease_token.as_str().into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: 0,
            released_at: None,
            host_launch_binding: None,
        };
        store.commit_resource_lease(&relax_lease).unwrap();
        let mut relax_coord = DurableWorkerCoordinator::new(
            WorkerCoordinator::new(relax_task, relax_claim.clone()).unwrap(),
        );
        fullmag_runtime_control::commit_coordinator_genesis(&store, &relax_coord.checkpoint())
            .unwrap();
        let relax_start = relax_coord
            .commit_command(WorkerCommand::Start, None, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        for (seq, ev) in [
            (1_u64, WorkerEvent::Started),
            (2_u64, WorkerEvent::Completing),
        ] {
            let env = WorkerEventEnvelope {
                schema_version: WORKER_PROTOCOL_SCHEMA.into(),
                message_id: format!("relax-ev-{seq}"),
                sequence: seq,
                claim: relax_coord.checkpoint().claim.identity(),
                event: ev,
            };
            relax_coord
                .commit_event(env, |transition| {
                    fullmag_runtime_control::commit_transition(&store, transition)
                        .map(|_| ())
                        .map_err(|e| {
                            fullmag_application::CoordinatorError::Invalid(format!("{e:#}"))
                        })
                })
                .unwrap();
        }
        let relax_attempt_dir = create_private_attempt_output_dir(&store, &relax_claim).unwrap();
        let relax_started_id = worker_execution_identity_from_plan(
            &relax_start,
            &relax_claim,
            &relax_plan,
            "default",
        )
        .unwrap();
        write_immutable_attempt_receipt(
            &relax_attempt_dir,
            WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt {
                identity: relax_started_id,
            },
        )
        .unwrap();

        let source_mesh = FemMeshPayload::from(source_fem);
        let node_count = source_mesh.nodes.len();
        let equilibrium_magnetization = vec![[1.0, 0.0, 0.0]; node_count];
        let zeros = vec![[0.0, 0.0, 0.0]; node_count];
        let accepted_fields = CertifiedFemEquilibriumFields::from_fields(
            zeros.clone(),
            zeros.clone(),
            zeros.clone(),
            zeros,
            vec![0.0; node_count],
        )
        .unwrap();
        let certified_fields = accepted_fields.clone();
        let sigs = fem_relax_equilibrium_identity_signatures(source_fem).unwrap();
        let mut cert = RecomputedFemLinearizationCertificateV1 {
            schema_version: "RecomputedFemLinearizationCertificate.v1".into(),
            status: "matched".into(),
            recompute_provider: "native_fem_final_state_refresh.v1".into(),
            node_count,
            equilibrium_content_sha256: recomputed_fem_equilibrium_content_sha256(
                &equilibrium_magnetization,
            ),
            mesh_topology_sha256: fem_mesh_topology_fingerprint(&source_mesh),
            equilibrium_material_signature: sigs[0].clone(),
            equilibrium_static_physics_signature: sigs[1].clone(),
            equilibrium_boundary_signature: sigs[2].clone(),
            accepted_fields_content_sha256: accepted_fields.content_sha256.clone(),
            recomputed_fields_content_sha256: certified_fields.content_sha256.clone(),
            max_h_ex_difference_a_per_m: 0.0,
            max_h_demag_difference_a_per_m: 0.0,
            max_h_ext_difference_a_per_m: 0.0,
            max_h_anisotropy_difference_a_per_m: None,
            max_h_mtj_difference_a_per_m: None,
            max_h_eff_difference_a_per_m: 0.0,
            max_phi_difference_a: 0.0,
            field_absolute_tolerance_a_per_m: 1.0e-6,
            field_relative_tolerance: 1.0e-8,
            phi_absolute_tolerance_a: 1.0e-12,
            content_sha256: String::new(),
        };
        cert.content_sha256 = recomputed_fem_linearization_certificate_sha256(&cert).unwrap();
        let accepted_fields_json = serde_json::to_vec(&accepted_fields).unwrap();
        let certified_fields_json = serde_json::to_vec_pretty(&certified_fields).unwrap();
        let cert_json = serde_json::to_vec_pretty(&cert).unwrap();
        let (certified_path, cert_path) =
            CertifiedFemEquilibriumFields::artifact_paths_for_material(&source_fem.material);
        let accepted_path =
            CertifiedFemEquilibriumFields::accepted_artifact_path_for_material(&source_fem.material);
        let source_plan_bytes = serde_json::to_vec(source_fem).unwrap();
        let provenance = FemRelaxationProducerProvenance {
            schema_version: FEM_RELAXATION_PRODUCER_PROVENANCE_V1.into(),
            source_run_id: run_id.clone(),
            source_stage_id: relax_step_id.clone(),
            source_stage_kind: "relaxation".into(),
            producer_build_identity: FemRelaxationProducerBuildIdentity {
                built_at_utc: "2026-12-07T00:00:00Z".into(),
                git_commit: "fixture-producer".into(),
                worktree_state: "clean".into(),
                source_snapshot_sha256: "a".repeat(64),
            },
            producer_plan_snapshot: FemRelaxationProducerPlanSnapshot {
                namespace: FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1.into(),
                encoding: "utf-8-json-bytes".into(),
                preimage_json: String::from_utf8(source_plan_bytes.clone()).unwrap(),
                raw_sha256: prefixed_sha256(&source_plan_bytes),
                framed_sha256: framed_sha256(
                    FEM_RELAXATION_PRODUCER_PLAN_NAMESPACE_V1,
                    &source_plan_bytes,
                ),
            },
            source_mesh_topology_sha256: cert.mesh_topology_sha256.clone(),
            equilibrium_content_sha256: cert.equilibrium_content_sha256.clone(),
            equilibrium_material_signature: sigs[0].clone(),
            equilibrium_static_physics_signature: sigs[1].clone(),
            equilibrium_boundary_signature: sigs[2].clone(),
            payloads: FemRelaxationProducerPayloads {
                accepted_fields: FemRelaxationProducerPayloadRef {
                    path: accepted_path.into(),
                    schema_version: accepted_fields.schema_version.clone(),
                    raw_bytes_sha256: prefixed_sha256(&accepted_fields_json),
                    content_sha256: accepted_fields.content_sha256.clone(),
                },
                certified_fields: FemRelaxationProducerPayloadRef {
                    path: certified_path.into(),
                    schema_version: certified_fields.schema_version.clone(),
                    raw_bytes_sha256: prefixed_sha256(&certified_fields_json),
                    content_sha256: certified_fields.content_sha256.clone(),
                },
                recomputed_certificate: FemRelaxationProducerPayloadRef {
                    path: cert_path.into(),
                    schema_version: cert.schema_version.clone(),
                    raw_bytes_sha256: prefixed_sha256(&cert_json),
                    content_sha256: cert.content_sha256.clone(),
                },
            },
            cross_build_policy: "same_source_snapshot_required".into(),
        };
        let relax_completion = fullmag_ir::StageCompletionIR {
            status: "completed".into(),
            converged: true,
            reason: Some(fullmag_ir::StageStopReason::Torque),
            metric: Some(fullmag_ir::StageMetricKind::MaxTorqueApm),
            metric_name: Some("max_torque_apm".into()),
            metric_value: Some(5.0e-5),
            threshold: Some(1.0e-4),
        };
        let provenance_json = serde_json::to_vec_pretty(&provenance).unwrap();
        let handoff_verified =
            AcceptedFemRelaxStageHandoff::from_completed_relax_verified_with_exact_artifacts_and_provenance(
                &run_id,
                &relax_step_id,
                "relaxation",
                true,
                source_fem,
                &source_mesh,
                &relax_completion,
                equilibrium_magnetization.clone(),
                accepted_fields,
                certified_fields,
                cert,
                AcceptedFemRelaxExactArtifacts {
                    accepted_fields_json: accepted_fields_json.clone(),
                    certified_fields_json: certified_fields_json.clone(),
                    recomputed_certificate_json: cert_json.clone(),
                },
                provenance,
                provenance_json.clone(),
            )
            .unwrap();
        let relax_handoff_sha256 = handoff_verified.content_sha256().to_owned();
        let handoff_bundle = FemRelaxStageHandoff {
            producer: FemRelaxStageHandoffProducer {
                run_id: run_id.clone(),
                step_id: relax_step_id.clone(),
                task_id: relax_claim.task_id.as_str().into(),
                attempt_id: relax_claim.attempt_id.as_str().into(),
                ownership_epoch: relax_claim.ownership_epoch.value(),
                resource_id: relax_claim.lease.resource_id.clone(),
                lease_token_sha256: prefixed_sha256(
                    relax_claim.lease.lease_token.as_str().as_bytes(),
                ),
            },
            source_run_id: run_id.clone(),
            source_stage_id: relax_step_id.clone(),
            source_stage_kind: "relaxation".into(),
            prepared_execution_plan_json: serde_json::to_vec(&relax_plan).unwrap(),
            relax_completion_json: serde_json::to_vec(&relax_completion).unwrap(),
            equilibrium_m0_json: serde_json::to_vec(&equilibrium_magnetization).unwrap(),
            lane_evidence_json: None,
            accepted_fields_json,
            certified_fields_json,
            linearization_certificate_json: cert_json,
            producer_provenance_json: provenance_json,
        };
        let relax_output = fullmag_runtime_control::StudyOutputPayload {
            port_id: FEM_RELAX_STAGE_HANDOFF_PORT_ID.into(),
            case_id: "default".into(),
            codec_id: FEM_RELAX_STAGE_HANDOFF_CODEC_ID.into(),
            codec_version: FEM_RELAX_STAGE_HANDOFF_CODEC_VERSION.into(),
            bytes: encode_fem_relax_stage_handoff(&handoff_bundle, FEM_RELAX_STAGE_HANDOFF_MAX_BYTES)
                .unwrap(),
        };
        let relax_active = relax_coord.checkpoint().claim.clone();
        fullmag_runtime_control::publish_study_outputs(
            &store,
            &accepted,
            &relax_active,
            &relax_step_id,
            &[relax_output],
            None,
            None,
        )
        .unwrap();
        let relax_done = WorkerEventEnvelope {
            schema_version: WORKER_PROTOCOL_SCHEMA.into(),
            message_id: "relax-ev-3".into(),
            sequence: 3,
            claim: relax_coord.checkpoint().claim.identity(),
            event: WorkerEvent::Completed {
                assessment: ScientificAssessment::Unassessed,
            },
        };
        relax_coord
            .commit_event(relax_done, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        store.release_resource_lease(&relax_lease).unwrap();

        // 2. Claim & fail the Eigen modal task on GPU/CPU without worker_execution_completed.
        let mut cat = store.read_run_catalog(&run_id).unwrap().unwrap();
        cat.revision += 1;
        cat.tasks[1].lifecycle = FmsTaskLifecycle::Preparing;
        cat.tasks[1].readiness = FmsTaskReadiness::Ready;
        cat.tasks[1].attempt_id = Some(claim.attempt_id.as_str().into());
        cat.tasks[1].ownership_epoch = Some(claim.ownership_epoch.value());
        cat.tasks[1].resource_id = Some(resource_id.clone());
        cat.tasks[1].coordinator_watermark = Some(FmsCoordinatorWatermark::default());
        store.commit_run_catalog(&cat).unwrap();
        let lease = FmsResourceLease {
            schema_version: FMS_RESOURCE_LEASE_SCHEMA.into(),
            resource_id: resource_id.clone(),
            kind: if gpu {
                FmsResourceKind::Gpu
            } else {
                FmsResourceKind::Cpu
            },
            budget: FmsResourceBudget {
                cpu_millis: 1000,
                memory_bytes: 512 * 1024 * 1024,
                gpu_memory_bytes: gpu_mem,
                storage_bytes: 512 * 1024 * 1024,
            },
            run_id: run_id.clone(),
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            lease_token: claim.lease.lease_token.as_str().into(),
            state: FmsResourceLeaseState::Active,
            acquired_at: now,
            heartbeat_at: now,
            heartbeat_sequence: 0,
            released_at: None,
            host_launch_binding: None,
        };
        store.commit_resource_lease(&lease).unwrap();

        let mut coordinator =
            DurableWorkerCoordinator::new(WorkerCoordinator::new(task, claim.clone()).unwrap());
        fullmag_runtime_control::commit_coordinator_genesis(&store, &coordinator.checkpoint())
            .unwrap();
        let start_cmd = coordinator
            .commit_command(WorkerCommand::Start, None, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        let started_envelope = WorkerEventEnvelope {
            schema_version: WORKER_PROTOCOL_SCHEMA.into(),
            message_id: "modal-ev-1".into(),
            sequence: 1,
            claim: coordinator.checkpoint().claim.identity(),
            event: WorkerEvent::Started,
        };
        coordinator
            .commit_event(started_envelope, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        // Create attempt directory & Started receipt while lease & task are active.
        let attempt_dir = store
            .root()
            .join("runs")
            .join(&run_id)
            .join("worker-attempts")
            .join(claim.task_id.as_str())
            .join(claim.attempt_id.as_str())
            .join(format!("epoch-{}", claim.ownership_epoch.value()));
        std::fs::create_dir_all(&attempt_dir).unwrap();
        let receipt_identity =
            worker_execution_identity_from_plan(&start_cmd, &claim, &plan, "default").unwrap();
        write_immutable_attempt_receipt(
            &attempt_dir,
            WORKER_EXECUTION_STARTED_RECEIPT,
            &WorkerExecutionStartedReceipt {
                identity: receipt_identity,
            },
        )
        .unwrap();
        let eigen_problem = accepted.catalog.entries()[1].problem().clone();
        let mut project_storage = if with_output_storage {
            let run_manifest = crate::accepted_project_storage::accepted_run_manifest(
                &specification.snapshot,
                &specification.requested_execution,
                &specification.fingerprint().unwrap(),
                &claim,
                plan.common.resolved_backend,
            );
            crate::accepted_project_storage::AcceptedProjectStorage::prepare(
                &eigen_problem,
                &store,
                &claim,
                &step_id,
                run_manifest,
            )
            .unwrap()
        } else {
            None
        };
        let generation_root = project_storage
            .as_ref()
            .map(|ps| ps.data_root().to_path_buf())
            .unwrap_or_else(|| attempt_dir.clone());
        let failed_envelope = WorkerEventEnvelope {
            schema_version: WORKER_PROTOCOL_SCHEMA.into(),
            message_id: "modal-ev-2".into(),
            sequence: 2,
            claim: coordinator.checkpoint().claim.identity(),
            event: WorkerEvent::Failed {
                retryable: false,
                reason: "session store writer is busy: modal completion failed".into(),
            },
        };
        coordinator
            .commit_event(failed_envelope, |transition| {
                fullmag_runtime_control::commit_transition(&store, transition)
                    .map(|_| ())
                    .map_err(|e| fullmag_application::CoordinatorError::Invalid(format!("{e:#}")))
            })
            .unwrap();
        // Record process exit receipt while lease is active, then release lease & mark task Failed.
        store
            .commit_worker_process_exit_receipt(&FmsWorkerProcessExitReceipt {
                schema_version: FMS_WORKER_PROCESS_EXIT_RECEIPT_SCHEMA.into(),
                receipt_id: "modal-exit-fail-1".into(),
                run_id: run_id.clone(),
                task_id: claim.task_id.as_str().into(),
                attempt_id: claim.attempt_id.as_str().into(),
                ownership_epoch: claim.ownership_epoch.value(),
                resource_id: resource_id.clone(),
                lease_token: claim.lease.lease_token.as_str().into(),
                lease_heartbeat_sequence: 0,
                process_id: 4242,
                process_start_token: None,
                termination_evidence: None,
                status_success: false,
                exit_code: Some(1),
                timed_out: false,
                stop_requested: false,
                failure_reason: Some("session store writer is busy: modal completion".into()),
                observed_at: now,
            })
            .unwrap();
        store.release_resource_lease(&lease).unwrap();
        let mut cat = store.read_run_catalog(&run_id).unwrap().unwrap();
        if cat.tasks[1].lifecycle != FmsTaskLifecycle::Failed {
            cat.revision += 1;
            cat.tasks[1].lifecycle = FmsTaskLifecycle::Failed;
            store.commit_run_catalog(&cat).unwrap();
        }

        let runtime_id = format!(
            "runtime:modal:{}:epoch-{}",
            claim.attempt_id.as_str(),
            claim.ownership_epoch.value()
        );
        let shared_field = vec![0x5a_u8; 4096];
        let manifest_v1 = serde_json::to_vec(&modal_manifest_json(
            &session_id,
            &run_id,
            &step_id,
            &runtime_id,
            device,
        ))
        .unwrap();
        let solver_diag = serde_json::to_vec(&json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "converged": true,
            "accepted_mode_count": 2,
            "source_mesh_topology_sha256": mesh_topology_sha256,
            "relax_to_eigen_handoff_sha256": relax_handoff_sha256,
        }))
        .unwrap();
        let spectrum = serde_json::to_vec(&json!({
            "schema_version": "eigen_spectrum.v2",
            "samples": [{
                "sample_index": 0,
                "k_vector": [0.0, 0.0, 0.0],
                "modes": [
                    {"mode_index": 0, "frequency_hz": 1.1e9, "residual_relative_l2": 1.0e-11},
                    {"mode_index": 1, "frequency_hz": 2.3e9, "residual_relative_l2": 2.0e-11}
                ]
            }]
        }))
        .unwrap();
        let owner = PublicationOwner {
            run_id: run_id.clone(),
            stage_id: step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let commit = artifact_generation::publish_immutable(
            &generation_root,
            Some(owner),
            vec![
                ("frequency_domain/manifest.v1.json".into(), manifest_v1),
                ("eigen/diagnostics/solver.v1.json".into(), solver_diag),
                ("eigen/spectrum.v2.json".into(), spectrum),
                (
                    "eigen/mode_fields/sample_0000/mode_0000/vector.bin".into(),
                    shared_field.clone(),
                ),
                (
                    "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0".into(),
                    shared_field,
                ),
            ],
        )
        .unwrap();
        if let Some(ref mut ps) = project_storage {
            ps.finish(false, &attempt_dir).unwrap();
        }

        FailedModalAttemptFixture {
            _dir: dir,
            store,
            run_id,
            task_id: claim.task_id.as_str().into(),
            attempt_id: claim.attempt_id.as_str().into(),
            ownership_epoch: claim.ownership_epoch.value(),
            resource_id,
            lease_token: claim.lease.lease_token.as_str().into(),
            step_id,
            attempt_dir,
            generation_root,
            device,
            mesh_topology_sha256,
            relax_handoff_sha256,
            session_id,
            runtime_id,
            generation_id: commit.generation_id,
        }
    }

    fn snapshot_directory_bytes(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut out = BTreeMap::new();
        if !root.exists() {
            return out;
        }
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.insert(path.strip_prefix(root).unwrap().to_path_buf(), std::fs::read(&path).unwrap());
                }
            }
        }
        out
    }

    #[test]
    fn recovers_failed_gpu_modal_attempt_without_completion_receipt_into_recovered_solution_set() {
        let fx = setup_failed_modal_attempt(true);
        let run_root = fx.store.root().join("runs").join(&fx.run_id);
        let run_catalog_before = std::fs::read(run_root.join("run_catalog.json")).unwrap();
        let artifact_catalog_before = std::fs::read(run_root.join("artifact_catalog.json")).unwrap();
        let receipts_before =
            snapshot_directory_bytes(&run_root.join("worker_process_exit_receipts"));
        let journal_before = snapshot_directory_bytes(&run_root.join("coordinator"));
        assert!(!fx
            .attempt_dir
            .join(WORKER_EXECUTION_COMPLETED_RECEIPT)
            .exists());

        let request = RecoverModalPublicationRequest {
            task_id: fx.task_id.clone(),
            attempt_id: fx.attempt_id.clone(),
            ownership_epoch: fx.ownership_epoch,
            reason: "recovering valid GPU modal generation after completion timeout".into(),
        };
        let first = recover_modal_publication(&fx.store, &fx.run_id, &request).unwrap();
        assert!(!first.already_recovered);
        assert_eq!(first.run_id, fx.run_id);
        assert_eq!(first.generation_id, fx.generation_id);
        assert_eq!(first.mode_count, 2);
        assert_eq!(first.member_count, 5);
        assert!(first.unique_cas_bytes < first.logical_bytes);
        assert!(first.solution_set_id.starts_with("recovered-modal-"));

        // Option B immutability: run_catalog, artifact_catalog, exit receipts, journal untouched.
        assert_eq!(
            std::fs::read(run_root.join("run_catalog.json")).unwrap(),
            run_catalog_before
        );
        assert_eq!(
            std::fs::read(run_root.join("artifact_catalog.json")).unwrap(),
            artifact_catalog_before
        );
        assert_eq!(
            snapshot_directory_bytes(&run_root.join("worker_process_exit_receipts")),
            receipts_before
        );
        assert_eq!(snapshot_directory_bytes(&run_root.join("coordinator")), journal_before);

        let solution = fx
            .store
            .solution_sets()
            .read(&first.solution_set_id)
            .unwrap()
            .expect("recovered SolutionSet published");
        assert_eq!(
            solution.execution_status,
            fullmag_quantities::SolutionExecutionStatus::Failed
        );

        // Idempotent retry returns identical solution_set_id with already_recovered == true.
        let second = recover_modal_publication(&fx.store, &fx.run_id, &request).unwrap();
        assert!(second.already_recovered);
        assert_eq!(second.solution_set_id, first.solution_set_id);
        assert_eq!(second.generation_id, first.generation_id);
        assert_eq!(second.mode_count, first.mode_count);

        // GC finds zero candidates (manifest + all member CAS objects remain reachable).
        let gc = fx.store.gc_preview().unwrap();
        assert!(
            gc.candidates.is_empty(),
            "GC candidates must be empty: {:?}",
            gc.candidates
        );
    }

    #[test]
    fn recovers_failed_cpu_modal_attempt_without_completion_receipt() {
        let fx = setup_failed_modal_attempt(false);
        let request = RecoverModalPublicationRequest {
            task_id: fx.task_id.clone(),
            attempt_id: fx.attempt_id.clone(),
            ownership_epoch: fx.ownership_epoch,
            reason: "recovering valid CPU modal generation".into(),
        };
        let response = recover_modal_publication(&fx.store, &fx.run_id, &request).unwrap();
        assert!(!response.already_recovered);
        assert_eq!(response.generation_id, fx.generation_id);
        assert!(fx.store.gc_preview().unwrap().candidates.is_empty());
    }

    #[test]
    fn rejects_recovery_on_tampered_member_or_mismatched_gpu_lease_or_conflicting_generation() {
        // 1. Flip 1 byte in a mode file -> Err, zero CAS objects or SolutionSet written.
        {
            let fx = setup_failed_modal_attempt(true);
            let gen_hex = fx.generation_id.strip_prefix("sha256:").unwrap();
            let member_path = fx
                .attempt_dir
                .join("frequency_domain/generations")
                .join(gen_hex)
                .join("eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0");
            let mut bytes = std::fs::read(&member_path).unwrap();
            bytes[0] ^= 0x01;
            std::fs::write(&member_path, bytes).unwrap();
            let req = RecoverModalPublicationRequest {
                task_id: fx.task_id.clone(),
                attempt_id: fx.attempt_id.clone(),
                ownership_epoch: fx.ownership_epoch,
                reason: "tampered member test".into(),
            };
            let cas_before = snapshot_directory_bytes(&fx.store.root().join("objects"));
            let solutions_before = fx
                .store
                .solution_sets()
                .list_run_page(&fx.run_id, None, 10)
                .unwrap()
                .items;
            assert!(recover_modal_publication(&fx.store, &fx.run_id, &req).is_err());
            assert_eq!(
                snapshot_directory_bytes(&fx.store.root().join("objects")),
                cas_before
            );
            let solutions_after = fx
                .store
                .solution_sets()
                .list_run_page(&fx.run_id, None, 10)
                .unwrap()
                .items;
            assert_eq!(solutions_after, solutions_before);
            assert!(!solutions_after
                .iter()
                .any(|item| item.solution_set_id.starts_with("recovered-modal-")));
        }

        // 2. Tamper lease gpu_memory_bytes -> Err.
        {
            let fx = setup_failed_modal_attempt(true);
            let mut lease = fx
                .store
                .read_resource_lease(&fx.run_id, &fx.resource_id, &fx.lease_token)
                .unwrap()
                .unwrap();
            lease.budget.gpu_memory_bytes = 0;
            let lease_path = fx
                .store
                .root()
                .join("runs")
                .join(&fx.run_id)
                .join("resource_leases")
                .join(&fx.resource_id)
                .join(format!("{}.json", fx.lease_token));
            std::fs::write(&lease_path, serde_json::to_vec_pretty(&lease).unwrap()).unwrap();
            let req = RecoverModalPublicationRequest {
                task_id: fx.task_id.clone(),
                attempt_id: fx.attempt_id.clone(),
                ownership_epoch: fx.ownership_epoch,
                reason: "mismatched gpu lease".into(),
            };
            assert!(recover_modal_publication(&fx.store, &fx.run_id, &req).is_err());
        }

        // 3. Conflicting generation_id after one is already recovered -> Err.
        {
            let fx = setup_failed_modal_attempt(true);
            let req = RecoverModalPublicationRequest {
                task_id: fx.task_id.clone(),
                attempt_id: fx.attempt_id.clone(),
                ownership_epoch: fx.ownership_epoch,
                reason: "first recovery".into(),
            };
            recover_modal_publication(&fx.store, &fx.run_id, &req).unwrap();

            // Replace generation on disk with a different immutable generation_id.
            let owner = PublicationOwner {
                run_id: fx.run_id.clone(),
                stage_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            };
            let manifest_v1 = serde_json::to_vec(&modal_manifest_json(
                &fx.session_id,
                &fx.run_id,
                &fx.step_id,
                &fx.runtime_id,
                fx.device,
            ))
            .unwrap();
            let solver_diag = serde_json::to_vec(&json!({
                "schema_version": "eigen_solver_diagnostics.v1",
                "converged": true,
                "accepted_mode_count": 2,
                "source_mesh_topology_sha256": fx.mesh_topology_sha256,
                "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
            }))
            .unwrap();
            let spectrum = serde_json::to_vec(&json!({
                "schema_version": "eigen_spectrum.v2",
                "samples": [{
                    "sample_index": 0,
                    "k_vector": [0.0, 0.0, 0.0],
                    "modes": [{"mode_index": 0, "frequency_hz": 1.2e9, "residual_relative_l2": 1.0e-11}]
                }]
            }))
            .unwrap();
            artifact_generation::publish_immutable(
                &fx.attempt_dir,
                Some(owner),
                vec![
                    ("frequency_domain/manifest.v1.json".into(), manifest_v1),
                    ("eigen/diagnostics/solver.v1.json".into(), solver_diag),
                    ("eigen/spectrum.v2.json".into(), spectrum),
                    (
                        "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0".into(),
                        vec![0x77_u8; 4096],
                    ),
                ],
            )
            .unwrap();
            let err = recover_modal_publication(&fx.store, &fx.run_id, &req)
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("different generation") || err.contains("already"),
                "expected conflicting generation error, got: {err}"
            );
        }

        // 4. Mismatched Relax->Eigen handoff digest -> Err.
        {
            let fx = setup_failed_modal_attempt(true);
            let owner = PublicationOwner {
                run_id: fx.run_id.clone(),
                stage_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            };
            let manifest_v1 = serde_json::to_vec(&modal_manifest_json(
                &fx.session_id,
                &fx.run_id,
                &fx.step_id,
                &fx.runtime_id,
                fx.device,
            ))
            .unwrap();
            let solver_diag = serde_json::to_vec(&json!({
                "schema_version": "eigen_solver_diagnostics.v1",
                "converged": true,
                "accepted_mode_count": 2,
                "source_mesh_topology_sha256": fx.mesh_topology_sha256,
                "relax_to_eigen_handoff_sha256": format!("sha256:{}", "0".repeat(64)),
            }))
            .unwrap();
            let spectrum = serde_json::to_vec(&json!({
                "schema_version": "eigen_spectrum.v2",
                "samples": [{
                    "sample_index": 0,
                    "k_vector": [0.0, 0.0, 0.0],
                    "modes": [{"mode_index": 0, "frequency_hz": 1.2e9, "residual_relative_l2": 1.0e-11}]
                }]
            }))
            .unwrap();
            artifact_generation::publish_immutable(
                &fx.attempt_dir,
                Some(owner),
                vec![
                    ("frequency_domain/manifest.v1.json".into(), manifest_v1),
                    ("eigen/diagnostics/solver.v1.json".into(), solver_diag),
                    ("eigen/spectrum.v2.json".into(), spectrum),
                ],
            )
            .unwrap();
            let req = RecoverModalPublicationRequest {
                task_id: fx.task_id,
                attempt_id: fx.attempt_id,
                ownership_epoch: fx.ownership_epoch,
                reason: "mismatched relax handoff".into(),
            };
            assert!(recover_modal_publication(&fx.store, &fx.run_id, &req).is_err());
        }
    }

    #[test]
    fn recovers_modal_publication_via_cli_arguments_and_rejects_bad_flags() {
        let fx = setup_failed_modal_attempt(true);
        let epoch_str = fx.ownership_epoch.to_string();
        let args = [
            "--store-root",
            fx.store.root().to_str().unwrap(),
            "--run-id",
            &fx.run_id,
            "--task-id",
            &fx.task_id,
            "--attempt-id",
            &fx.attempt_id,
            "--epoch",
            &epoch_str,
            "--reason",
            "CLI GPU modal recovery test",
        ]
        .into_iter()
        .map(OsString::from);
        run_cli_from_args(args).unwrap();
        let listed = fx
            .store
            .solution_sets()
            .list_run_page(&fx.run_id, None, 10)
            .unwrap();
        assert_eq!(
            listed
                .items
                .iter()
                .filter(|item| item.solution_set_id.starts_with("recovered-modal-"))
                .count(),
            1
        );

        // Unknown or missing flag rejected cleanly.
        assert!(run_cli_from_args([OsString::from("--unknown"), OsString::from("1")]).is_err());
        assert!(run_cli_from_args([OsString::from("--store-root")]).is_err());
    }

    #[test]
    fn recovers_failed_gpu_attempt_with_output_storage_and_validates_tmp_owner() {
        let fx = setup_failed_modal_attempt_with_output_storage(true);
        assert!(
            !fx.attempt_dir
                .join(artifact_generation::IMMUTABLE_COMMIT_PATH)
                .exists(),
            "output_storage failed attempt stores generation under scratch data/, not attempt_dir"
        );
        assert!(fx
            .generation_root
            .join(artifact_generation::IMMUTABLE_COMMIT_PATH)
            .is_file());
        let leaf = fx
            ._dir
            .path()
            .join("project-results")
            .join(&fx.run_id)
            .join(format!("{}-attempt-{}", fx.step_id, fx.ownership_epoch));
        assert!(leaf.join("output-storage.json").is_file());

        let req = RecoverModalPublicationRequest {
            task_id: fx.task_id.clone(),
            attempt_id: fx.attempt_id.clone(),
            ownership_epoch: fx.ownership_epoch,
            reason: "recover failed GPU attempt configured with output_storage".into(),
        };
        let recovered = recover_modal_publication(&fx.store, &fx.run_id, &req).unwrap();
        assert!(!recovered.already_recovered);
        assert_eq!(recovered.generation_id, fx.generation_id);
        assert_eq!(recovered.mode_count, 2);
        assert!(fx.store.gc_preview().unwrap().candidates.is_empty());

        // Mismatched .fullmag-tmp-owner.json run_id must fail closed cleanly.
        let fx_bad = setup_failed_modal_attempt_with_output_storage(true);
        let scratch_root = fx_bad.generation_root.parent().unwrap();
        let owner_path = scratch_root.join(fullmag_runner::project_storage::OWNER_FILE);
        let mut owner: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&owner_path).unwrap()).unwrap();
        owner["run_id"] = json!("wrong-run-id-1");
        std::fs::write(&owner_path, serde_json::to_vec(&owner).unwrap()).unwrap();
        let err = recover_modal_publication(
            &fx_bad.store,
            &fx_bad.run_id,
            &RecoverModalPublicationRequest {
                task_id: fx_bad.task_id,
                attempt_id: fx_bad.attempt_id,
                ownership_epoch: fx_bad.ownership_epoch,
                reason: "mismatched output_storage owner".into(),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("owner") || err.contains("differ") || err.contains("no artifact"),
            "expected output_storage owner rejection, got: {err}"
        );

        // resolved/temp_dir pointing outside configured settings.temp_dir must fail closed.
        {
            let fx_escape = setup_failed_modal_attempt_with_output_storage(true);
            let leaf_escape = fx_escape
                ._dir
                .path()
                .join("project-results")
                .join(&fx_escape.run_id)
                .join(format!("{}-attempt-{}", fx_escape.step_id, fx_escape.ownership_epoch));
            let receipt_path = leaf_escape.join("output-storage.json");
            let mut doc: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&receipt_path).unwrap()).unwrap();
            let orig_temp = PathBuf::from(doc["resolved"]["temp_dir"].as_str().unwrap());
            let outside_temp = fx_escape._dir.path().join("outside-scratch");
            std::fs::rename(&orig_temp, &outside_temp).unwrap();
            let canonical_outside = std::fs::canonicalize(&outside_temp).unwrap();
            doc["resolved"]["temp_dir"] =
                json!(canonical_outside.to_string_lossy().into_owned());
            std::fs::write(&receipt_path, serde_json::to_vec_pretty(&doc).unwrap()).unwrap();
            let err = recover_modal_publication(
                &fx_escape.store,
                &fx_escape.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx_escape.task_id,
                    attempt_id: fx_escape.attempt_id,
                    ownership_epoch: fx_escape.ownership_epoch,
                    reason: "temp_dir outside configured parent".into(),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("escapes configured temp_dir"),
                "expected temp_dir containment rejection, got: {err}"
            );
        }

        // Intermediate base/<run_id> symlink must fail closed even when target has valid output-storage.json.
        #[cfg(unix)]
        {
            let fx_link = setup_failed_modal_attempt_with_output_storage(true);
            let run_dir = fx_link
                ._dir
                .path()
                .join("project-results")
                .join(&fx_link.run_id);
            let external_target = fx_link._dir.path().join("symlinked-run-target");
            std::fs::rename(&run_dir, &external_target).unwrap();
            std::os::unix::fs::symlink(&external_target, &run_dir).unwrap();
            let err = recover_modal_publication(
                &fx_link.store,
                &fx_link.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx_link.task_id,
                    attempt_id: fx_link.attempt_id,
                    ownership_epoch: fx_link.ownership_epoch,
                    reason: "symlinked base/run_id rejection".into(),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("link") || err.contains("symlink"),
                "expected symlinked base/<run_id> rejection, got: {err}"
            );
        }
    }

    #[test]
    fn rolls_back_newly_created_cas_pins_on_post_manifest_failure_preserving_existing_pins() {
        let fx = setup_failed_modal_attempt(true);
        let unrelated_pin = fx.store.cas().put(b"unrelated-active-cas-blob").unwrap();
        let shared_blob_bytes = vec![0x5a_u8; 4096];
        let shared_existing_pin = fx.store.cas().put(&shared_blob_bytes).unwrap();
        let read_pin_hashes = || -> std::collections::BTreeSet<String> {
            std::fs::read_dir(fx.store.root().join("objects/pins"))
                .unwrap()
                .map(|entry| {
                    entry
                        .unwrap()
                        .file_name()
                        .into_string()
                        .unwrap()
                        .strip_suffix(".json")
                        .unwrap()
                        .to_owned()
                })
                .collect()
        };
        let pins_before = read_pin_hashes();

        let hook_run_id = fx.run_id.clone();
        let err = recover_modal_publication_with_post_manifest_hook(
            &fx.store,
            &fx.run_id,
            &RecoverModalPublicationRequest {
                task_id: fx.task_id.clone(),
                attempt_id: fx.attempt_id.clone(),
                ownership_epoch: fx.ownership_epoch,
                reason: "post-manifest failure rollback test".into(),
            },
            Some(Box::new(move |store, expected_solution_set_id| {
                // Simulate a conflicting SolutionSet appearing / failing inside publish_recovered_modal_solution
                // right after member CAS blobs AND manifest_ref were pinned.
                let placeholder = fullmag_quantities::SolutionSet {
                    schema_version: fullmag_quantities::SOLUTION_SET_SCHEMA_VERSION.into(),
                    solution_set_id: expected_solution_set_id.to_owned(),
                    revision: 1,
                    run_id: hook_run_id,
                    manifest_state: fullmag_quantities::SolutionSetManifestState::Closed,
                    execution_status: fullmag_quantities::SolutionExecutionStatus::Failed,
                    scientific_assessment: fullmag_quantities::ScientificAssessment {
                        status: fullmag_quantities::ScientificAssessmentStatus::Unassessed,
                        reason: Some("colliding placeholder".into()),
                        evidence_artifact_ids: vec![],
                    },
                    provenance: fullmag_quantities::SolutionSetProvenance {
                        run_spec_digest: format!("sha256:{}", "1".repeat(64)),
                        model_digest: format!("sha256:{}", "2".repeat(64)),
                        physics_digest: format!("sha256:{}", "3".repeat(64)),
                        discretization_digest: format!("sha256:{}", "4".repeat(64)),
                        resolved_plan_digest: format!("sha256:{}", "5".repeat(64)),
                        acquisition_digest: format!("sha256:{}", "6".repeat(64)),
                        seed_digest: None,
                    },
                    members: Vec::new(),
                    coverage: Vec::new(),
                };
                store.publish_solution_set(&placeholder)?;
                Ok(())
            })),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("collides"), "expected collision failure, got: {err}");

        let pins_after = read_pin_hashes();
        assert!(pins_after.contains(&unrelated_pin));
        assert!(pins_after.contains(&shared_existing_pin));
        assert_eq!(
            pins_after, pins_before,
            "post-manifest failure must roll back all newly created member, manifest, and evidence pins without stripping pre-existing pins"
        );
    }

    #[test]
    fn enforces_full_manifest_execution_contract_and_nested_sample_diagnostics_with_cpu_reference_fallback()
    {
        let publish_diag = |fx: &FailedModalAttemptFixture,
                            manifest: serde_json::Value,
                            diag: serde_json::Value| {
            let owner = PublicationOwner {
                run_id: fx.run_id.clone(),
                stage_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            };
            let spectrum = serde_json::to_vec(&json!({
                "schema_version": "eigen_spectrum.v2",
                "samples": [{
                    "sample_index": 0,
                    "k_vector": [0.0, 0.0, 0.0],
                    "modes": [{"mode_index": 0, "frequency_hz": 1.2e9, "residual_relative_l2": 1.0e-11}]
                }]
            }))
            .unwrap();
            artifact_generation::publish_immutable(
                &fx.generation_root,
                Some(owner),
                vec![
                    (
                        "frequency_domain/manifest.v1.json".into(),
                        serde_json::to_vec(&manifest).unwrap(),
                    ),
                    (
                        "eigen/diagnostics/solver.v1.json".into(),
                        serde_json::to_vec(&diag).unwrap(),
                    ),
                    ("eigen/spectrum.v2.json".into(), spectrum),
                ],
            )
            .unwrap()
        };

        // 1. CPU-reference fallback: top-level source_mesh_topology_sha256 omitted -> succeeds cleanly.
        {
            let fx = setup_failed_modal_attempt(false);
            let commit = publish_diag(
                &fx,
                modal_manifest_json(
                    &fx.session_id,
                    &fx.run_id,
                    &fx.step_id,
                    &fx.runtime_id,
                    fx.device,
                ),
                json!({
                    "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
                    "solver_model": "reference_modal",
                    "relax_to_eigen_handoff": {
                        "content_sha256": fx.relax_handoff_sha256,
                    },
                    "sample_solver_diagnostics": [{
                        "sample_index": 0,
                        "diagnostics": {
                            "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                        }
                    }]
                }),
            );
            let resp = recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "CPU reference fallback recovery".into(),
                },
            )
            .unwrap();
            assert_eq!(resp.generation_id, commit.generation_id);
        }

        // 1b. Explicit JSON null for optional top-level source_mesh_topology_sha256 behaves identically to omitted -> succeeds cleanly.
        {
            let fx = setup_failed_modal_attempt(false);
            let commit = publish_diag(
                &fx,
                modal_manifest_json(
                    &fx.session_id,
                    &fx.run_id,
                    &fx.step_id,
                    &fx.runtime_id,
                    fx.device,
                ),
                json!({
                    "schema_version": "frequency_domain_modal_solver_diagnostics.v1",
                    "solver_model": "reference_modal",
                    "source_mesh_topology_sha256": null,
                    "relax_to_eigen_handoff": {
                        "content_sha256": fx.relax_handoff_sha256,
                    },
                    "sample_solver_diagnostics": [{
                        "sample_index": 0,
                        "diagnostics": {
                            "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                        }
                    }]
                }),
            );
            let resp = recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "CPU reference fallback recovery with explicit null topology".into(),
                },
            )
            .unwrap();
            assert_eq!(resp.generation_id, commit.generation_id);
        }

        // 2. Nested relax_to_eigen_handoff.content_sha256 mismatch even when top-level matches -> rejected.
        {
            let fx = setup_failed_modal_attempt(true);
            publish_diag(
                &fx,
                modal_manifest_json(
                    &fx.session_id,
                    &fx.run_id,
                    &fx.step_id,
                    &fx.runtime_id,
                    fx.device,
                ),
                json!({
                    "schema_version": "eigen_solver_diagnostics.v1",
                    "source_mesh_topology_sha256": fx.mesh_topology_sha256,
                    "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                    "relax_to_eigen_handoff": {
                        "content_sha256": format!("sha256:{}", "f".repeat(64)),
                    }
                }),
            );
            assert!(recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "nested handoff mismatch".into(),
                },
            )
            .is_err());
        }

        // 3. Per-sample sample_solver_diagnostics mismatch on sample 1 even when top-level and sample 0 match -> rejected.
        {
            let fx = setup_failed_modal_attempt(true);
            publish_diag(
                &fx,
                modal_manifest_json(
                    &fx.session_id,
                    &fx.run_id,
                    &fx.step_id,
                    &fx.runtime_id,
                    fx.device,
                ),
                json!({
                    "schema_version": "eigen_solver_diagnostics.v1",
                    "source_mesh_topology_sha256": fx.mesh_topology_sha256,
                    "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                    "sample_solver_diagnostics": [
                        {"diagnostics": {"relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256}},
                        {"diagnostics": {"relax_to_eigen_handoff_sha256": format!("sha256:{}", "e".repeat(64))}},
                    ]
                }),
            );
            assert!(recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "sample handoff mismatch".into(),
                },
            )
            .is_err());
        }

        // 4. Per-sample source_mesh_topology_sha256 mismatch -> rejected.
        {
            let fx = setup_failed_modal_attempt(true);
            publish_diag(
                &fx,
                modal_manifest_json(
                    &fx.session_id,
                    &fx.run_id,
                    &fx.step_id,
                    &fx.runtime_id,
                    fx.device,
                ),
                json!({
                    "schema_version": "eigen_solver_diagnostics.v1",
                    "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                    "sample_solver_diagnostics": [
                        {"diagnostics": {"source_mesh_topology_sha256": format!("sha256:{}", "d".repeat(64))}},
                    ]
                }),
            );
            assert!(recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "sample topology mismatch".into(),
                },
            )
            .is_err());
        }

        // 5. Incomplete / wrong manifest.v1.json scope_id, operator, or resolved_execution.device -> rejected.
        for mutate in [
            Box::new(|m: &mut serde_json::Value| {
                m["scope_id"] = json!("scope:other");
            }) as Box<dyn FnOnce(&mut serde_json::Value)>,
            Box::new(|m: &mut serde_json::Value| {
                m["requested_execution"]["operator"] = json!("linearized_llg");
            }),
            Box::new(|m: &mut serde_json::Value| {
                m["resolved_execution"]["device"] = json!("cpu");
            }),
        ] {
            let fx = setup_failed_modal_attempt(true);
            let mut m = modal_manifest_json(
                &fx.session_id,
                &fx.run_id,
                &fx.step_id,
                &fx.runtime_id,
                fx.device,
            );
            mutate(&mut m);
            publish_diag(
                &fx,
                m,
                json!({
                    "schema_version": "eigen_solver_diagnostics.v1",
                    "source_mesh_topology_sha256": fx.mesh_topology_sha256,
                    "relax_to_eigen_handoff_sha256": fx.relax_handoff_sha256,
                }),
            );
            assert!(recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "manifest contract mismatch".into(),
                },
            )
            .is_err());
        }

        // 6. Spec requested_execution backend != "fem" (e.g. "auto") rejected cleanly.
        {
            let fx = setup_failed_modal_attempt(true);
            let mut intent = fx.store.read_run_intent(&fx.run_id).unwrap().unwrap();
            let mut spec: RunSpecification = serde_json::from_value(intent.specification).unwrap();
            spec.requested_execution.backend = "auto".into();
            intent.specification = serde_json::to_value(&spec).unwrap();
            intent.payload_sha256 =
                fullmag_session::canonical_json_sha256(&intent.specification);
            let run_id_parsed = RunId::parse(fx.run_id.clone()).unwrap();
            let accepted = fullmag_runtime_control::load_accepted_study_snapshot(
                &fx.store,
                &run_id_parsed,
                &spec.snapshot.project_id,
            )
            .unwrap();
            let new_fp = fullmag_application::study_task_input_fingerprint(
                &spec,
                &accepted.lowered.steps[1],
            )
            .unwrap();
            let intent_path = fx.store.root().join("runs").join(&fx.run_id).join("run_intent.json");
            std::fs::write(&intent_path, serde_json::to_vec_pretty(&intent).unwrap()).unwrap();
            let mut cat = fx.store.read_run_catalog(&fx.run_id).unwrap().unwrap();
            cat.revision += 1;
            cat.tasks[1].input_fingerprint = new_fp;
            fx.store.commit_run_catalog(&cat).unwrap();
            let err = recover_modal_publication(
                &fx.store,
                &fx.run_id,
                &RecoverModalPublicationRequest {
                    task_id: fx.task_id,
                    attempt_id: fx.attempt_id,
                    ownership_epoch: fx.ownership_epoch,
                    reason: "non-fem backend rejection".into(),
                },
            )
            .unwrap_err()
            .to_string();
            assert!(
                err.contains("strict FP64 FEM"),
                "expected strict FP64 FEM rejection, got: {err}"
            );
        }
    }
}
