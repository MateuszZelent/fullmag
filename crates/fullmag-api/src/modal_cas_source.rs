//! Pure CAS-backed modal generation resolution shared between `modal_artifact_source`
//! and CLI tools (`export_modal_zarr`), independent of live HTTP `AppState`.

use crate::error::ApiError;
use fullmag_application::{
    decode_modal_eigen_bundle, decode_modal_eigen_manifest_v2, ModalEigenBundle,
    ModalEigenManifestMember, ModalEigenManifestV2, MODAL_EIGEN_BUNDLE_CODEC_ID,
    MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_BUNDLE_MAX_BYTES,
    MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES, MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_quantities::{SolutionArtifactKind, SolutionExecutionStatus, SolutionSetManifestState};
use fullmag_runner::artifact_generation;
use fullmag_runtime_control::{read_study_output_manifest_projection, MODAL_PUBLICATION_RECOVERY_SCHEMA};
use fullmag_session::frequency_domain_artifact_generation::{
    checked_path, GENERATION_DIRECTORY,
};
use fullmag_session::repository_path::validate_store_id;
use fullmag_session::{
    hex_sha256, FmsArtifactCatalog, FmsArtifactStatus, FmsRunCatalog, FmsTaskLifecycle,
    SessionStore, MAX_TERMINAL_CATALOG_METADATA_BYTES,
};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Bounds for control/metadata reads from CAS or local generation captures (16 MiB).
pub(crate) const MAX_MODAL_MANIFEST_CONTROL_BYTES: u64 =
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64;

const MODAL_FREQUENCY_DOMAIN_MANIFEST_REL_PATH: &str = "frequency_domain/manifest.v1.json";

/// Resolved `modal_eigen_manifest@v2` (accepted or recovered) backed by `SessionStore` CAS.
#[derive(Clone)]
pub(crate) struct ResolvedCasModalManifest {
    pub(crate) store: Arc<SessionStore>,
    pub(crate) manifest: Arc<ModalEigenManifestV2>,
    #[allow(dead_code)] // Consumed by `modal_artifact_source` in `fullmag-api`.
    pub(crate) local_fast_root: Option<PathBuf>,
    pub(crate) is_recovered: bool,
    #[allow(dead_code)] // Consumed by `modal_artifact_source` in `fullmag-api`.
    pub(crate) step_id: String,
    #[allow(dead_code)] // Consumed by `modal_artifact_source` in `fullmag-api`.
    pub(crate) recovery_solution_set_id: Option<String>,
}

/// Resolved legacy `fullmag.study.modal_eigen_bundle@v1` (`FMMODB01`) decoded from CAS.
#[derive(Clone)]
pub(crate) struct ResolvedLegacyV1ModalBundle {
    pub(crate) bundle: ModalEigenBundle,
}

/// Resolved CAS-backed modal dataset across `v2` accepted, `v1` legacy accepted, or recovered `SolutionSet`.
pub(crate) enum ResolvedCasModalDataset {
    ManifestV2(ResolvedCasModalManifest),
    LegacyV1Bundle(ResolvedLegacyV1ModalBundle),
}

/// Validate and normalize a generation-relative member path without allowing
/// traversal, absolute prefixes, backslashes, NUL/control bytes, or empty/`.`/`..` segments.
pub(crate) fn validate_relative_member_path(relative_path: &str) -> Result<&str, ApiError> {
    if relative_path.is_empty()
        || relative_path.len() > 1024
        || relative_path.contains('\0')
        || relative_path.chars().any(char::is_control)
        || relative_path.starts_with('/')
        || relative_path.ends_with('/')
        || relative_path.contains('\\')
        || relative_path.contains(':')
    {
        return Err(ApiError::bad_request(format!(
            "invalid relative modal artifact path `{relative_path}`"
        )));
    }
    for segment in relative_path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ApiError::bad_request(format!(
                "invalid relative modal artifact path `{relative_path}`"
            )));
        }
    }
    if !Path::new(relative_path)
        .components()
        .all(|component| matches!(component, std::path::Component::Normal(_)))
    {
        return Err(ApiError::bad_request(format!(
            "invalid relative modal artifact path `{relative_path}`"
        )));
    }
    Ok(relative_path)
}

pub(crate) fn read_cas_manifest_member_bytes(
    store: &SessionStore,
    manifest: &ModalEigenManifestV2,
    local_fast_root: Option<&Path>,
    relative_path: &str,
    max_bytes: u64,
) -> Result<Option<(Vec<u8>, String)>, ApiError> {
    let Some(member) = manifest.members.get(relative_path) else {
        return Ok(None);
    };
    if member.byte_length > max_bytes {
        return Err(ApiError::conflict(format!(
            "CAS modal artifact `{relative_path}` exceeds byte limit ({} > {max_bytes})",
            member.byte_length
        )));
    }
    if let Some(fast_root) = local_fast_root {
        if let Some(bytes) =
            try_read_verified_local_fast_bytes(fast_root, manifest, relative_path, member, max_bytes)
        {
            return Ok(Some((bytes, format!("sha256:{}", member.object_ref))));
        }
    }
    let Some(bytes) = store
        .cas()
        .get_bounded(&member.object_ref, max_bytes)
        .map_err(|error| {
            ApiError::conflict(format!(
                "failed to read CAS modal artifact `{relative_path}`: {error:#}"
            ))
        })?
    else {
        return Err(ApiError::conflict(format!(
            "missing CAS object `{}` for verified modal artifact `{relative_path}`",
            member.object_ref
        )));
    };
    if bytes.len() as u64 != member.byte_length {
        return Err(ApiError::conflict(format!(
            "CAS object length {} differs from manifest byte_length {} for `{relative_path}`",
            bytes.len(),
            member.byte_length
        )));
    }
    Ok(Some((bytes, format!("sha256:{}", member.object_ref))))
}

fn try_read_verified_local_fast_bytes(
    fast_root: &Path,
    manifest: &ModalEigenManifestV2,
    relative_path: &str,
    member: &ModalEigenManifestMember,
    max_bytes: u64,
) -> Option<Vec<u8>> {
    let gen_hex = manifest.generation_id.strip_prefix("sha256:")?;
    let physical = format!("{GENERATION_DIRECTORY}/{gen_hex}/{relative_path}");
    let path = checked_path(fast_root, &physical).ok()?;
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() != member.byte_length || meta.len() > max_bytes {
        return None;
    }
    let file = fs::File::open(&path).ok()?;
    let mut bytes = Vec::new();
    let limit = member.byte_length.saturating_add(1);
    file.take(limit).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 != member.byte_length {
        return None;
    }
    if hex_sha256(&bytes) != member.object_ref {
        return None;
    }
    Some(bytes)
}

fn resolve_optional_local_fast_root(
    store: &SessionStore,
    run_id: &str,
    task_id: &str,
    attempt_id: &str,
    ownership_epoch: u64,
    expected_generation_id: &str,
) -> Option<PathBuf> {
    if validate_store_id(run_id).is_err()
        || validate_store_id(task_id).is_err()
        || validate_store_id(attempt_id).is_err()
    {
        return None;
    }
    let attempt_dir = store
        .root()
        .join("runs")
        .join(run_id)
        .join("worker-attempts")
        .join(task_id)
        .join(attempt_id)
        .join(format!("epoch-{ownership_epoch}"));
    for candidate in [attempt_dir.join("analysis"), attempt_dir] {
        let Ok(Some(capture)) = artifact_generation::capture(&candidate) else {
            continue;
        };
        if capture.is_immutable()
            && capture.commit.generation_id == expected_generation_id
        {
            if let Ok(canonical) = fs::canonicalize(&candidate) {
                return Some(canonical);
            }
        }
    }
    None
}

fn verify_cas_frequency_domain_manifest_bytes(
    bytes: &[u8],
    expected_run_id: &str,
    expected_step_id: &str,
    expected_session_id: &str,
    expected_runtime_id: &str,
) -> Result<(), ApiError> {
    let manifest_v1: Value = serde_json::from_slice(bytes).map_err(|error| {
        ApiError::internal(format!(
            "invalid JSON in modal artifact `{MODAL_FREQUENCY_DOMAIN_MANIFEST_REL_PATH}`: {error}"
        ))
    })?;
    let schema = manifest_v1.get("schema_version").and_then(Value::as_str);
    let run_id = manifest_v1.get("run_id").and_then(Value::as_str);
    let stage_id = manifest_v1.get("stage_id").and_then(Value::as_str);
    let session_id = manifest_v1.get("session_id").and_then(Value::as_str);
    let runtime_id = manifest_v1.get("runtime_id").and_then(Value::as_str);
    let stage_kind = manifest_v1.get("stage_kind").and_then(Value::as_str);
    if schema != Some("frequency_domain_manifest.v1")
        || run_id != Some(expected_run_id)
        || stage_id != Some(expected_step_id)
        || session_id != Some(expected_session_id)
        || runtime_id != Some(expected_runtime_id)
        || stage_kind != Some("eigenmodes")
    {
        return Err(ApiError::conflict(
            "CAS modal `frequency_domain/manifest.v1.json` owner metadata differs from manifest owner",
        ));
    }
    Ok(())
}

fn verify_cas_frequency_domain_manifest(
    store: &SessionStore,
    manifest: &ModalEigenManifestV2,
    local_fast_root: Option<&Path>,
    expected_run_id: &str,
    expected_step_id: &str,
    expected_session_id: &str,
    expected_runtime_id: &str,
) -> Result<(), ApiError> {
    let Some((bytes, _)) = read_cas_manifest_member_bytes(
        store,
        manifest,
        local_fast_root,
        MODAL_FREQUENCY_DOMAIN_MANIFEST_REL_PATH,
        MAX_MODAL_MANIFEST_CONTROL_BYTES,
    )?
    else {
        return Err(ApiError::conflict(
            "modal CAS manifest is missing `frequency_domain/manifest.v1.json`",
        ));
    };
    verify_cas_frequency_domain_manifest_bytes(
        &bytes,
        expected_run_id,
        expected_step_id,
        expected_session_id,
        expected_runtime_id,
    )
}

fn accepted_study_step_order(store: &SessionStore, run_id: &str) -> HashMap<String, usize> {
    let Ok(Some(intent)) = store.read_run_intent(run_id) else {
        return HashMap::new();
    };
    if intent.study_object_ref.is_none() {
        return HashMap::new();
    }
    let Ok(specification) =
        serde_json::from_value::<fullmag_application::RunSpecification>(intent.specification)
    else {
        return HashMap::new();
    };
    fullmag_runtime_control::load_accepted_study_snapshot(
        store,
        &specification.run_id,
        &specification.snapshot.project_id,
    )
    .ok()
    .map(|accepted| {
        accepted
            .lowered
            .steps
            .iter()
            .enumerate()
            .map(|(index, step)| (step.step_id.clone(), index))
            .collect()
    })
    .unwrap_or_default()
}

fn run_catalog_task_order(run_catalog: &FmsRunCatalog) -> HashMap<String, usize> {
    run_catalog
        .tasks
        .iter()
        .enumerate()
        .map(|(index, task)| (task.task_id.clone(), index))
        .collect()
}

/// Precedence Tier 1: Accepted `fullmag.study.modal_eigen_manifest@v2` in `artifact_catalog`.
pub(crate) fn resolve_accepted_v2_modal_manifest(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedCasModalManifest>, ApiError> {
    resolve_accepted_v2_modal_manifest_for_stage(
        store,
        run_catalog,
        artifact_catalog,
        expected_session_id,
        expected_runtime_id,
        None,
    )
}

/// Precedence Tier 1 (stage-aware): selects `requested_stage_id` when given,
/// otherwise follows accepted study step order (`accepted.lowered.steps`) before
/// falling back to run catalog task order and attempt epoch.
pub(crate) fn resolve_accepted_v2_modal_manifest_for_stage(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
    requested_stage_id: Option<&str>,
) -> Result<Option<ResolvedCasModalManifest>, ApiError> {
    let step_order = accepted_study_step_order(store, &run_catalog.run_id);
    let task_order = run_catalog_task_order(run_catalog);
    let mut resolved_matches = Vec::new();
    for entry in &artifact_catalog.entries {
        if entry.status != FmsArtifactStatus::Published
            || entry.artifact_type != "study_output_manifest"
        {
            continue;
        }
        let Some(task) = run_catalog.tasks.iter().find(|task| {
            task.task_id == entry.task_id
                && task.lifecycle == FmsTaskLifecycle::Succeeded
                && task.attempt_id.as_deref() == Some(entry.attempt_id.as_str())
                && task.ownership_epoch == Some(entry.ownership_epoch)
        }) else {
            continue;
        };
        let _ = task;
        let manifest_ref = entry.object_ref.as_deref().unwrap_or(&entry.content_sha256);
        let Some(manifest_bytes) = store
            .cas()
            .get_bounded(manifest_ref, MAX_TERMINAL_CATALOG_METADATA_BYTES)
            .map_err(|error| {
                ApiError::conflict(format!(
                    "failed reading study output manifest for `{}`: {error:#}",
                    run_catalog.run_id
                ))
            })?
        else {
            continue;
        };
        let output_manifest = read_study_output_manifest_projection(&manifest_bytes).map_err(|error| {
            ApiError::conflict(format!(
                "invalid study output manifest for `{}`: {error:#}",
                run_catalog.run_id
            ))
        })?;
        if output_manifest.run_id != run_catalog.run_id
            || output_manifest.task_id != entry.task_id
            || output_manifest.attempt_id != entry.attempt_id
            || output_manifest.ownership_epoch != entry.ownership_epoch
            || entry
                .study_output
                .as_ref()
                .is_some_and(|study_output| output_manifest.step_id != study_output.step_id)
        {
            return Err(ApiError::conflict(
                "study output manifest owner identity differs from artifact catalog entry",
            ));
        }
        for output in &output_manifest.outputs {
            if output.port_id != MODAL_EIGEN_OUTPUT_PORT
                || output.codec_id != MODAL_EIGEN_MANIFEST_CODEC_ID
                || output.codec_version != MODAL_EIGEN_MANIFEST_CODEC_VERSION
            {
                continue;
            }
            let raw_bytes = store
                .cas()
                .get_bounded(&output.object_ref, MAX_MODAL_MANIFEST_CONTROL_BYTES)
                .map_err(|error| {
                    ApiError::conflict(format!(
                        "failed reading CAS modal manifest `{}`: {error:#}",
                        output.object_ref
                    ))
                })?
                .ok_or_else(|| {
                    ApiError::conflict(format!(
                        "missing CAS modal manifest `{}` for run `{}`",
                        output.object_ref, run_catalog.run_id
                    ))
                })?;
            let modal_manifest = decode_modal_eigen_manifest_v2(&raw_bytes).map_err(|error| {
                ApiError::conflict(format!(
                    "invalid modal eigen manifest v2 for run `{}`: {error:#}",
                    run_catalog.run_id
                ))
            })?;
            if modal_manifest.owner.run_id != run_catalog.run_id
                || modal_manifest.owner.step_id != output_manifest.step_id
                || modal_manifest.owner.task_id != entry.task_id
                || modal_manifest.owner.attempt_id != entry.attempt_id
                || modal_manifest.owner.ownership_epoch != entry.ownership_epoch
                || expected_session_id
                    .is_some_and(|session_id| modal_manifest.owner.session_id != session_id)
                || expected_runtime_id
                    .is_some_and(|runtime_id| modal_manifest.owner.runtime_id != runtime_id)
            {
                return Err(ApiError::conflict(
                    "modal_eigen_manifest@v2 owner metadata differs from producing task attempt",
                ));
            }
            let local_fast_root = resolve_optional_local_fast_root(
                store,
                &run_catalog.run_id,
                &entry.task_id,
                &entry.attempt_id,
                entry.ownership_epoch,
                &modal_manifest.generation_id,
            );
            let step_id = modal_manifest.owner.step_id.clone();
            if requested_stage_id.is_some_and(|wanted| wanted != step_id) {
                continue;
            }
            verify_cas_frequency_domain_manifest(
                store,
                &modal_manifest,
                local_fast_root.as_deref(),
                &run_catalog.run_id,
                &step_id,
                modal_manifest.owner.session_id.as_str(),
                modal_manifest.owner.runtime_id.as_str(),
            )?;
            let sort_key = (
                step_order.get(&step_id).copied(),
                task_order.get(&entry.task_id).copied(),
                entry.ownership_epoch,
                step_id.clone(),
            );
            resolved_matches.push((
                sort_key,
                ResolvedCasModalManifest {
                    store: Arc::clone(store),
                    manifest: Arc::new(modal_manifest),
                    local_fast_root,
                    is_recovered: false,
                    step_id,
                    recovery_solution_set_id: None,
                },
            ));
        }
    }
    resolved_matches.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(resolved_matches.pop().map(|(_, item)| item))
}

struct AcceptedLegacyV1Entry {
    ownership_epoch: u64,
    step_id: String,
    output_ref: String,
}

fn find_accepted_legacy_v1_entries(
    store: &SessionStore,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    strict_owner: bool,
) -> Result<Vec<AcceptedLegacyV1Entry>, ApiError> {
    let mut matches = Vec::new();
    for entry in &artifact_catalog.entries {
        if entry.status != FmsArtifactStatus::Published
            || entry.artifact_type != "study_output_manifest"
        {
            continue;
        }
        let task_ok = run_catalog.tasks.iter().any(|task| {
            task.task_id == entry.task_id
                && task.lifecycle == FmsTaskLifecycle::Succeeded
                && task.attempt_id.as_deref() == Some(entry.attempt_id.as_str())
                && task.ownership_epoch == Some(entry.ownership_epoch)
        });
        if !task_ok {
            continue;
        }
        let manifest_ref = entry.object_ref.as_deref().unwrap_or(&entry.content_sha256);
        let Some(manifest_bytes) = store
            .cas()
            .get_bounded(manifest_ref, MAX_TERMINAL_CATALOG_METADATA_BYTES)
            .map_err(|error| {
                ApiError::conflict(format!("failed reading study output manifest: {error:#}"))
            })?
        else {
            continue;
        };
        let output_manifest = match read_study_output_manifest_projection(&manifest_bytes) {
            Ok(parsed) => parsed,
            Err(error) if strict_owner => {
                return Err(ApiError::conflict(format!(
                    "invalid study output manifest for `{}`: {error:#}",
                    run_catalog.run_id
                )));
            }
            Err(_) => continue,
        };
        if entry
            .study_output
            .as_ref()
            .is_some_and(|study_output| output_manifest.step_id != study_output.step_id)
        {
            if strict_owner {
                return Err(ApiError::conflict(
                    "study output manifest owner identity differs from artifact catalog entry",
                ));
            }
            continue;
        }
        if strict_owner
            && (output_manifest.run_id != run_catalog.run_id
                || output_manifest.task_id != entry.task_id
                || output_manifest.attempt_id != entry.attempt_id
                || output_manifest.ownership_epoch != entry.ownership_epoch)
        {
            return Err(ApiError::conflict(
                "study output manifest owner identity differs from artifact catalog entry",
            ));
        }
        for output in &output_manifest.outputs {
            if output.port_id != MODAL_EIGEN_OUTPUT_PORT
                || output.codec_id != MODAL_EIGEN_BUNDLE_CODEC_ID
                || output.codec_version != MODAL_EIGEN_BUNDLE_CODEC_VERSION
            {
                continue;
            }
            if strict_owner && output.object_ref != output.content_sha256 {
                return Err(ApiError::conflict(
                    "legacy modal bundle object_ref does not match content_sha256",
                ));
            }
            matches.push(AcceptedLegacyV1Entry {
                ownership_epoch: entry.ownership_epoch,
                step_id: output_manifest.step_id.clone(),
                output_ref: output.object_ref.clone(),
            });
        }
    }
    matches.sort_by(|a, b| a.ownership_epoch.cmp(&b.ownership_epoch).then_with(|| a.step_id.cmp(&b.step_id)));
    Ok(matches)
}

/// Precedence Tier 2 detection: does `artifact_catalog` have a legacy accepted
/// `fullmag.study.modal_eigen_bundle@v1` output from a succeeded task attempt?
#[allow(dead_code)] // Consumed by `modal_artifact_source` in `fullmag-api`.
pub(crate) fn has_accepted_legacy_v1_modal_output(
    store: &SessionStore,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
) -> Result<bool, ApiError> {
    Ok(!find_accepted_legacy_v1_entries(store, run_catalog, artifact_catalog, false)?.is_empty())
}

/// Resolve and decode an accepted legacy `fullmag.study.modal_eigen_bundle@v1` (`FMMODB01`)
/// directly from `SessionStore` CAS without requiring `worker-attempts/`.
pub(crate) fn resolve_accepted_v1_modal_bundle(
    store: &SessionStore,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
) -> Result<Option<ResolvedLegacyV1ModalBundle>, ApiError> {
    let Some(entry) =
        find_accepted_legacy_v1_entries(store, run_catalog, artifact_catalog, true)?.pop()
    else {
        return Ok(None);
    };
    let bundle_bytes = store
        .cas()
        .get_bounded(&entry.output_ref, MODAL_EIGEN_BUNDLE_MAX_BYTES as u64)
        .map_err(|error| {
            ApiError::conflict(format!(
                "failed reading legacy CAS modal bundle `{}`: {error:#}",
                entry.output_ref
            ))
        })?
        .ok_or_else(|| {
            ApiError::conflict(format!(
                "missing legacy CAS modal bundle `{}` for run `{}`",
                entry.output_ref, run_catalog.run_id
            ))
        })?;
    let bundle =
        decode_modal_eigen_bundle(&bundle_bytes, MODAL_EIGEN_BUNDLE_MAX_BYTES).map_err(|error| {
            ApiError::conflict(format!(
                "invalid legacy modal eigen bundle v1 for run `{}`: {error:#}",
                run_catalog.run_id
            ))
        })?;
    if bundle.run_id != run_catalog.run_id || bundle.stage_id != entry.step_id {
        return Err(ApiError::conflict(
            "legacy modal_eigen_bundle@v1 owner metadata differs from producing task attempt",
        ));
    }
    Ok(Some(ResolvedLegacyV1ModalBundle { bundle }))
}

/// Precedence Tier 3: Recovered modal `SolutionSet` (`execution_status == Failed`,
/// `manifest_state == Closed`, `modal_eigen_manifest@v2` + `fullmag.modal_publication_recovery.v1`).
pub(crate) fn resolve_recovered_modal_manifest(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedCasModalManifest>, ApiError> {
    resolve_recovered_modal_manifest_for_stage(
        store,
        run_catalog,
        expected_session_id,
        expected_runtime_id,
        None,
    )
}

/// Precedence Tier 3 (stage-aware): honors `requested_stage_id` when given and
/// otherwise orders recovered modal steps by accepted study order (`accepted.lowered.steps`).
pub(crate) fn resolve_recovered_modal_manifest_for_stage(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
    requested_stage_id: Option<&str>,
) -> Result<Option<ResolvedCasModalManifest>, ApiError> {
    let step_order = accepted_study_step_order(store, &run_catalog.run_id);
    let task_order = run_catalog_task_order(run_catalog);
    let modal_schema_id =
        format!("{MODAL_EIGEN_MANIFEST_CODEC_ID}@{MODAL_EIGEN_MANIFEST_CODEC_VERSION}");
    let solution_catalog = store.solution_sets();
    let mut after: Option<String> = None;
    let mut candidates = Vec::new();

    loop {
        let page = solution_catalog
            .list_run_page(&run_catalog.run_id, after.as_deref(), 50)
            .map_err(|error| {
                ApiError::conflict(format!(
                    "failed listing SolutionSets for run `{}`: {error:#}",
                    run_catalog.run_id
                ))
            })?;
        for item in &page.items {
            let Some(solution_set) = solution_catalog
                .read_revision(&item.solution_set_id, item.revision)
                .map_err(|error| {
                    ApiError::conflict(format!(
                        "failed reading SolutionSet `{}`: {error:#}",
                        item.solution_set_id
                    ))
                })?
            else {
                continue;
            };
            if solution_set.run_id != run_catalog.run_id
                || solution_set.manifest_state != SolutionSetManifestState::Closed
                || solution_set.execution_status != SolutionExecutionStatus::Failed
            {
                continue;
            }
            for member in &solution_set.members {
                if member.execution_status != SolutionExecutionStatus::Failed {
                    continue;
                }
                let Some(modal_ref) = member.artifacts.iter().find(|artifact| {
                    matches!(
                        artifact.kind,
                        SolutionArtifactKind::Other | SolutionArtifactKind::Modal
                    ) && artifact.schema_id == modal_schema_id
                }) else {
                    continue;
                };
                let Some(diag_ref) = member.artifacts.iter().find(|artifact| {
                    artifact.kind == SolutionArtifactKind::Diagnostic
                        && artifact.schema_id == MODAL_PUBLICATION_RECOVERY_SCHEMA
                }) else {
                    continue;
                };
                let task_matches = run_catalog.tasks.iter().any(|task| {
                    task.task_id == member.task_id
                        && task.lifecycle == FmsTaskLifecycle::Failed
                        && task.attempt_id.as_deref() == Some(member.attempt_id.as_str())
                        && task.ownership_epoch == Some(member.ownership_epoch)
                });
                if !task_matches {
                    continue;
                }
                let diag_bytes = store
                    .cas()
                    .get_bounded(&diag_ref.object_ref, MAX_MODAL_MANIFEST_CONTROL_BYTES)
                    .map_err(|error| {
                        ApiError::conflict(format!(
                            "failed reading recovery diagnostic `{}`: {error:#}",
                            diag_ref.object_ref
                        ))
                    })?
                    .ok_or_else(|| {
                        ApiError::conflict(format!(
                            "missing recovery diagnostic CAS object `{}`",
                            diag_ref.object_ref
                        ))
                    })?;
                if diag_bytes.len() as u64 != diag_ref.byte_length {
                    return Err(ApiError::conflict(
                        "recovery diagnostic CAS byte length differs from SolutionSet reference",
                    ));
                }
                let diag_json: Value = serde_json::from_slice(&diag_bytes).map_err(|error| {
                    ApiError::conflict(format!("invalid recovery diagnostic JSON: {error}"))
                })?;
                if diag_json.get("schema_version").and_then(Value::as_str)
                    != Some(MODAL_PUBLICATION_RECOVERY_SCHEMA)
                    || diag_json.get("run_id").and_then(Value::as_str)
                        != Some(run_catalog.run_id.as_str())
                    || diag_json.get("task_id").and_then(Value::as_str)
                        != Some(member.task_id.as_str())
                    || diag_json.get("attempt_id").and_then(Value::as_str)
                        != Some(member.attempt_id.as_str())
                    || diag_json.get("ownership_epoch").and_then(Value::as_u64)
                        != Some(member.ownership_epoch)
                {
                    return Err(ApiError::conflict(
                        "modal recovery diagnostic owner metadata differs from SolutionSet member",
                    ));
                }
                let manifest_bytes = store
                    .cas()
                    .get_bounded(&modal_ref.object_ref, MAX_MODAL_MANIFEST_CONTROL_BYTES)
                    .map_err(|error| {
                        ApiError::conflict(format!(
                            "failed reading recovered CAS modal manifest `{}`: {error:#}",
                            modal_ref.object_ref
                        ))
                    })?
                    .ok_or_else(|| {
                        ApiError::conflict(format!(
                            "missing recovered CAS modal manifest `{}`",
                            modal_ref.object_ref
                        ))
                    })?;
                if manifest_bytes.len() as u64 != modal_ref.byte_length {
                    return Err(ApiError::conflict(
                        "recovered CAS modal manifest length differs from SolutionSet reference",
                    ));
                }
                let modal_manifest =
                    decode_modal_eigen_manifest_v2(&manifest_bytes).map_err(|error| {
                        ApiError::conflict(format!(
                            "invalid recovered modal_eigen_manifest@v2: {error:#}"
                        ))
                    })?;
                let recovery_meta = modal_manifest.recovery.as_ref().ok_or_else(|| {
                    ApiError::conflict("recovered modal manifest is missing recovery provenance")
                })?;
                if diag_json.get("generation_id").and_then(Value::as_str)
                    != Some(modal_manifest.generation_id.as_str())
                    || modal_manifest.owner.run_id != run_catalog.run_id
                    || modal_manifest.owner.step_id != member.stage_id
                    || modal_manifest.owner.task_id != member.task_id
                    || modal_manifest.owner.attempt_id != member.attempt_id
                    || modal_manifest.owner.ownership_epoch != member.ownership_epoch
                    || recovery_meta.source_attempt_id != member.attempt_id
                    || recovery_meta.source_ownership_epoch != member.ownership_epoch
                    || expected_session_id
                        .is_some_and(|session_id| modal_manifest.owner.session_id != session_id)
                    || expected_runtime_id
                        .is_some_and(|runtime_id| modal_manifest.owner.runtime_id != runtime_id)
                {
                    return Err(ApiError::conflict(
                        "recovered modal_eigen_manifest@v2 owner differs from SolutionSet member",
                    ));
                }

                let local_fast_root = resolve_optional_local_fast_root(
                    store,
                    &run_catalog.run_id,
                    &member.task_id,
                    &member.attempt_id,
                    member.ownership_epoch,
                    &modal_manifest.generation_id,
                );
                let step_id = modal_manifest.owner.step_id.clone();
                if requested_stage_id.is_some_and(|wanted| wanted != step_id) {
                    continue;
                }
                verify_cas_frequency_domain_manifest(
                    store,
                    &modal_manifest,
                    local_fast_root.as_deref(),
                    &run_catalog.run_id,
                    &step_id,
                    modal_manifest.owner.session_id.as_str(),
                    modal_manifest.owner.runtime_id.as_str(),
                )?;
                let sort_key = (
                    step_order.get(&step_id).copied(),
                    task_order.get(&member.task_id).copied(),
                    member.ownership_epoch,
                    solution_set.revision,
                    solution_set.solution_set_id.clone(),
                );
                candidates.push((
                    sort_key,
                    ResolvedCasModalManifest {
                        store: Arc::clone(store),
                        manifest: Arc::new(modal_manifest),
                        local_fast_root,
                        is_recovered: true,
                        step_id,
                        recovery_solution_set_id: Some(solution_set.solution_set_id.clone()),
                    },
                ));
            }
        }
        if let Some(next) = page.next_after_directory {
            after = Some(next);
        } else {
            break;
        }
    }

    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(candidates.pop().map(|(_, item)| item))
}

/// Fast metadata-only lookup of the active recovered modal `SolutionSet` ID for `run_id`.
#[allow(dead_code)] // Consumed by `modal_artifact_source` in `fullmag-api`.
pub(crate) fn latest_recovered_modal_solution_set_id(
    store: &SessionStore,
    run_id: &str,
) -> Result<Option<String>, ApiError> {
    if validate_store_id(run_id).is_err() {
        return Ok(None);
    }
    let modal_schema_id =
        format!("{MODAL_EIGEN_MANIFEST_CODEC_ID}@{MODAL_EIGEN_MANIFEST_CODEC_VERSION}");
    let solution_catalog = store.solution_sets();
    let mut after: Option<String> = None;
    let mut best: Option<(u64, u64, String)> = None;
    loop {
        let page = solution_catalog
            .list_run_page(run_id, after.as_deref(), 50)
            .map_err(|error| {
                ApiError::conflict(format!(
                    "failed listing SolutionSets for run `{run_id}`: {error:#}"
                ))
            })?;
        for item in &page.items {
            let Some(solution_set) = solution_catalog
                .read_revision(&item.solution_set_id, item.revision)
                .map_err(|error| {
                    ApiError::conflict(format!(
                        "failed reading SolutionSet `{}`: {error:#}",
                        item.solution_set_id
                    ))
                })?
            else {
                continue;
            };
            if solution_set.run_id != run_id
                || solution_set.manifest_state != SolutionSetManifestState::Closed
                || solution_set.execution_status != SolutionExecutionStatus::Failed
            {
                continue;
            }
            for member in &solution_set.members {
                let has_modal = member.artifacts.iter().any(|artifact| {
                    matches!(
                        artifact.kind,
                        SolutionArtifactKind::Other | SolutionArtifactKind::Modal
                    ) && artifact.schema_id == modal_schema_id
                });
                let has_diag = member.artifacts.iter().any(|artifact| {
                    artifact.kind == SolutionArtifactKind::Diagnostic
                        && artifact.schema_id == MODAL_PUBLICATION_RECOVERY_SCHEMA
                });
                if has_modal && has_diag {
                    let key = (
                        member.ownership_epoch,
                        solution_set.revision,
                        solution_set.solution_set_id.clone(),
                    );
                    if best.as_ref().is_none_or(|cur| key > *cur) {
                        best = Some(key);
                    }
                }
            }
        }
        if let Some(next) = page.next_after_directory {
            after = Some(next);
        } else {
            break;
        }
    }
    Ok(best.map(|(_, _, id)| id))
}

/// Resolve a CAS-backed modal dataset (`v2`, legacy `v1`, or recovered `SolutionSet`) for `run_id`.
pub(crate) fn resolve_cas_modal_dataset_for_run(
    store: &Arc<SessionStore>,
    run_id: &str,
) -> Result<Option<ResolvedCasModalDataset>, ApiError> {
    if validate_store_id(run_id).is_err() {
        return Ok(None);
    }
    let Some(run_catalog) = store.read_run_catalog(run_id).map_err(|error| {
        ApiError::conflict(format!(
            "failed reading run catalog for `{run_id}`: {error:#}"
        ))
    })?
    else {
        return Ok(None);
    };
    let artifact_catalog = store.read_artifact_catalog(run_id).map_err(|error| {
        ApiError::conflict(format!(
            "failed reading artifact catalog for `{run_id}`: {error:#}"
        ))
    })?;
    if let Some(ref artifacts) = artifact_catalog {
        if let Some(v2) =
            resolve_accepted_v2_modal_manifest(store, &run_catalog, artifacts, None, None)?
        {
            return Ok(Some(ResolvedCasModalDataset::ManifestV2(v2)));
        }
        if let Some(v1) = resolve_accepted_v1_modal_bundle(store, &run_catalog, artifacts)? {
            return Ok(Some(ResolvedCasModalDataset::LegacyV1Bundle(v1)));
        }
    }
    Ok(
        resolve_recovered_modal_manifest(store, &run_catalog, None, None)?
            .map(ResolvedCasModalDataset::ManifestV2),
    )
}
