//! Unified generation-scoped artifact reader supporting both local directories
//! (`LocalDirectory`) and CAS-backed modal manifests (`CasManifest`).

use crate::error::ApiError;
use crate::router_v2::handlers::analysis::{results, sessionless_data};
use crate::session::current_artifact_dir;
use crate::types::{AppState, CurrentLiveRequestContext};
use fullmag_application::{
    decode_modal_eigen_manifest_v2, ModalEigenManifestV2, MODAL_EIGEN_BUNDLE_CODEC_ID,
    MODAL_EIGEN_BUNDLE_CODEC_VERSION, MODAL_EIGEN_MANIFEST_CODEC_ID,
    MODAL_EIGEN_MANIFEST_CODEC_VERSION, MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES,
    MODAL_EIGEN_OUTPUT_PORT,
};
use fullmag_quantities::{SolutionArtifactKind, SolutionExecutionStatus, SolutionSetManifestState};
use fullmag_runner::artifact_generation::{self, GenerationCapture};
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
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Bounds for control/metadata reads from CAS or local generation captures (16 MiB).
pub(crate) const MAX_MODAL_MANIFEST_CONTROL_BYTES: u64 =
    MODAL_EIGEN_MANIFEST_MAX_METADATA_BYTES as u64;

/// Maximum allowed byte length for a CAS-backed modal field payload read (256 MiB).
pub(crate) const MAX_CAS_FIELD_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;

const MODAL_FREQUENCY_DOMAIN_MANIFEST_REL_PATH: &str = "frequency_domain/manifest.v1.json";

/// A resolved modal/frequency-domain generation source.
#[derive(Clone)]
pub(crate) enum ModalArtifactSource {
    /// Traditional unpacked directory on local disk (`analysis/` or saved run folder).
    LocalDirectory {
        root: PathBuf,
        generation: Option<GenerationCapture>,
    },
    /// Content-addressed modal generation manifest stored in `SessionStore` CAS.
    CasManifest {
        store: Arc<SessionStore>,
        manifest: Arc<ModalEigenManifestV2>,
        local_fast_root: Option<PathBuf>,
        is_recovered: bool,
    },
}

impl std::fmt::Debug for ModalArtifactSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LocalDirectory { root, generation } => f
                .debug_struct("LocalDirectory")
                .field("root", root)
                .field(
                    "generation_id",
                    &generation.as_ref().map(|g| &g.commit.generation_id),
                )
                .finish(),
            Self::CasManifest {
                store,
                manifest,
                local_fast_root,
                is_recovered,
            } => f
                .debug_struct("CasManifest")
                .field("store_root", &store.root())
                .field("generation_id", &manifest.generation_id)
                .field("local_fast_root", local_fast_root)
                .field("is_recovered", is_recovered)
                .finish(),
        }
    }
}

/// Resolution result for a run's durable modal artifact source in CAS.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedRunModalSource {
    pub(crate) source: ModalArtifactSource,
    pub(crate) step_id: Option<String>,
    pub(crate) recovery_solution_set_id: Option<String>,
}

/// Validate and normalize a generation-relative member path without allowing
/// traversal, absolute prefixes, backslashes, or empty/`.`/`..` segments.
pub(crate) fn validate_relative_member_path(relative_path: &str) -> Result<&str, ApiError> {
    if relative_path.is_empty()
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
    Ok(relative_path)
}

impl ModalArtifactSource {
    pub(crate) fn local_directory(
        root: PathBuf,
        generation: Option<GenerationCapture>,
    ) -> Self {
        Self::LocalDirectory { root, generation }
    }

    pub(crate) fn from_local_root(root: PathBuf) -> Result<Self, ApiError> {
        let generation = artifact_generation::capture(&root).map_err(|error| {
            ApiError::conflict(format!(
                "failed to verify result generation `{}`: {error}",
                root.display()
            ))
        })?;
        Ok(Self::LocalDirectory { root, generation })
    }

    pub(crate) fn contains_member(&self, relative_path: &str) -> bool {
        let Ok(rel) = validate_relative_member_path(relative_path) else {
            return false;
        };
        match self {
            Self::LocalDirectory { root, generation } => match generation {
                Some(gen) => gen.commit.content.members.contains_key(rel),
                None => checked_path(root, rel)
                    .map(|path| path.is_file())
                    .unwrap_or(false),
            },
            Self::CasManifest { manifest, .. } => manifest.members.contains_key(rel),
        }
    }

    pub(crate) fn member_byte_length(&self, relative_path: &str) -> Option<u64> {
        let rel = validate_relative_member_path(relative_path).ok()?;
        match self {
            Self::LocalDirectory { root, generation } => match generation {
                Some(gen) => gen
                    .commit
                    .content
                    .members
                    .get(rel)
                    .map(|member| member.byte_length),
                None => checked_path(root, rel)
                    .ok()
                    .and_then(|path| fs::symlink_metadata(path).ok())
                    .filter(|meta| meta.is_file())
                    .map(|meta| meta.len()),
            },
            Self::CasManifest { manifest, .. } => {
                manifest.members.get(rel).map(|member| member.byte_length)
            }
        }
    }

    pub(crate) fn generation_id(&self) -> Option<&str> {
        match self {
            Self::LocalDirectory { generation, .. } => {
                generation.as_ref().map(|g| g.commit.generation_id.as_str())
            }
            Self::CasManifest { manifest, .. } => Some(manifest.generation_id.as_str()),
        }
    }

    pub(crate) fn is_recovered(&self) -> bool {
        match self {
            Self::LocalDirectory { .. } => false,
            Self::CasManifest { is_recovered, .. } => *is_recovered,
        }
    }

    pub(crate) fn local_root(&self) -> Option<&Path> {
        match self {
            Self::LocalDirectory { root, .. } => Some(root.as_path()),
            Self::CasManifest {
                local_fast_root, ..
            } => local_fast_root.as_deref(),
        }
    }

    pub(crate) fn local_generation(&self) -> Option<&GenerationCapture> {
        match self {
            Self::LocalDirectory { generation, .. } => generation.as_ref(),
            Self::CasManifest { .. } => None,
        }
    }

    pub(crate) fn cas_manifest(&self) -> Option<&ModalEigenManifestV2> {
        match self {
            Self::LocalDirectory { .. } => None,
            Self::CasManifest { manifest, .. } => Some(manifest.as_ref()),
        }
    }

    pub(crate) fn list_member_paths_under(&self, prefix: &str) -> Vec<String> {
        let normalized_prefix = prefix.trim_start_matches('/');
        match self {
            Self::CasManifest { manifest, .. } => manifest
                .members
                .keys()
                .filter(|path| path.starts_with(normalized_prefix))
                .cloned()
                .collect(),
            Self::LocalDirectory { root, generation } => match generation {
                Some(gen) => gen
                    .commit
                    .content
                    .members
                    .keys()
                    .filter(|path| path.starts_with(normalized_prefix))
                    .cloned()
                    .collect(),
                None => collect_local_dir_relative_paths(root, normalized_prefix),
            },
        }
    }

    pub(crate) fn read_member_bytes(
        &self,
        relative_path: &str,
        max_bytes: u64,
    ) -> Result<Option<(Vec<u8>, String)>, ApiError> {
        let rel = validate_relative_member_path(relative_path)?;
        match self {
            Self::LocalDirectory { root, generation } => {
                results::read_result_artifact_bytes_snapshot_in_generation(
                    root,
                    rel,
                    generation.as_ref(),
                    max_bytes,
                )
            }
            Self::CasManifest {
                store,
                manifest,
                local_fast_root,
                ..
            } => read_cas_manifest_member_bytes(
                store,
                manifest,
                local_fast_root.as_deref(),
                rel,
                max_bytes,
            ),
        }
    }

    pub(crate) fn read_member_json(
        &self,
        relative_path: &str,
        max_bytes: u64,
    ) -> Result<Option<(Value, String)>, ApiError> {
        let Some((bytes, digest)) = self.read_member_bytes(relative_path, max_bytes)? else {
            return Ok(None);
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(|error| {
            ApiError::conflict(format!(
                "invalid JSON in modal artifact `{relative_path}`: {error}"
            ))
        })?;
        Ok(Some((value, digest)))
    }

    pub(crate) fn read_field_payload(
        &self,
        relative_path: &str,
        expected_byte_length: Option<u64>,
    ) -> Result<Option<(Vec<u8>, String)>, ApiError> {
        let rel = validate_relative_member_path(relative_path)?;
        match self {
            Self::LocalDirectory { root, generation } => {
                let Some((bytes, member)) =
                    results::read_frequency_domain_field_payload_in_generation(
                        root,
                        rel,
                        generation.as_ref(),
                    )?
                else {
                    return Ok(None);
                };
                if let Some(expected) = expected_byte_length {
                    if bytes.len() as u64 != expected {
                        return Err(ApiError::conflict(format!(
                            "frequency-domain field `{rel}` byte length {} differs from expected {expected}",
                            bytes.len()
                        )));
                    }
                }
                let digest = member
                    .map(|entry| format!("sha256:{}", entry.sha256))
                    .unwrap_or_else(|| format!("sha256:{}", hex_sha256(&bytes)));
                Ok(Some((bytes, digest)))
            }
            Self::CasManifest {
                store,
                manifest,
                local_fast_root,
                ..
            } => {
                let Some(member) = manifest.members.get(rel) else {
                    return Ok(None);
                };
                if let Some(expected) = expected_byte_length {
                    if expected > MAX_CAS_FIELD_PAYLOAD_BYTES {
                        return Err(ApiError::conflict(format!(
                            "frequency-domain field `{rel}` expected byte length {expected} exceeds maximum allowed {MAX_CAS_FIELD_PAYLOAD_BYTES}"
                        )));
                    }
                    if member.byte_length != expected {
                        return Err(ApiError::conflict(format!(
                            "frequency-domain field `{rel}` byte length {} differs from expected {expected}",
                            member.byte_length
                        )));
                    }
                }
                let max_bytes = expected_byte_length.unwrap_or(MAX_CAS_FIELD_PAYLOAD_BYTES);
                if member.byte_length > max_bytes {
                    return Err(ApiError::conflict(format!(
                        "frequency-domain field `{rel}` byte length {} exceeds maximum allowed {max_bytes}",
                        member.byte_length
                    )));
                }
                read_cas_manifest_member_bytes(
                    store,
                    manifest,
                    local_fast_root.as_deref(),
                    rel,
                    max_bytes,
                )
            }
        }
    }

    pub(crate) fn ensure_current(
        &self,
        expected_generation_id: Option<&str>,
    ) -> Result<(), ApiError> {
        if let Some(expected) = expected_generation_id {
            if self.generation_id() != Some(expected) {
                return Err(ApiError::conflict(
                    "frequency-domain artifact generation changed; reload active dataset",
                ));
            }
        }
        if let Self::LocalDirectory { root, generation } = self {
            results::ensure_generation_capture_current(root, generation.as_ref())?;
        }
        Ok(())
    }
}

fn read_cas_manifest_member_bytes(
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
    member: &fullmag_application::ModalEigenManifestMember,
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

fn collect_local_dir_relative_paths(root: &Path, normalized_prefix: &str) -> Vec<String> {
    let mut results = BTreeSet::new();
    let start_rel = normalized_prefix.trim_end_matches('/');
    let start_path = if start_rel.is_empty() {
        root.to_path_buf()
    } else {
        match checked_path(root, start_rel) {
            Ok(path) => path,
            Err(_) => return Vec::new(),
        }
    };
    if !start_path.is_dir() {
        return Vec::new();
    }
    let mut stack = vec![start_path];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let path = entry.path();
            if ft.is_dir() {
                stack.push(path);
            } else if ft.is_file() {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel_str = rel.to_string_lossy().replace('\\', "/");
                    if rel_str.starts_with(normalized_prefix) {
                        results.insert(rel_str);
                    }
                }
            }
        }
    }
    results.into_iter().collect()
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

fn verify_cas_frequency_domain_manifest(
    source: &ModalArtifactSource,
    expected_run_id: &str,
    expected_step_id: &str,
    expected_session_id: &str,
    expected_runtime_id: &str,
) -> Result<(), ApiError> {
    let Some((manifest_v1, _)) = source.read_member_json(
        MODAL_FREQUENCY_DOMAIN_MANIFEST_REL_PATH,
        MAX_MODAL_MANIFEST_CONTROL_BYTES,
    )?
    else {
        return Err(ApiError::conflict(
            "modal CAS manifest is missing `frequency_domain/manifest.v1.json`",
        ));
    };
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

/// Precedence Tier 1: Accepted `fullmag.study.modal_eigen_manifest@v2` in `artifact_catalog`.
pub(crate) fn resolve_accepted_v2_modal_source(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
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
            let source = ModalArtifactSource::CasManifest {
                store: Arc::clone(store),
                manifest: Arc::new(modal_manifest),
                local_fast_root,
                is_recovered: false,
            };
            verify_cas_frequency_domain_manifest(
                &source,
                &run_catalog.run_id,
                &step_id,
                source.cas_manifest().unwrap().owner.session_id.as_str(),
                source.cas_manifest().unwrap().owner.runtime_id.as_str(),
            )?;
            resolved_matches.push((
                entry.ownership_epoch,
                step_id.clone(),
                ResolvedRunModalSource {
                    source,
                    step_id: Some(step_id),
                    recovery_solution_set_id: None,
                },
            ));
        }
    }
    resolved_matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    Ok(resolved_matches.pop().map(|(_, _, item)| item))
}

/// Precedence Tier 2 detection: does `artifact_catalog` have a legacy accepted
/// `fullmag.study.modal_eigen_bundle@v1` output from a succeeded task attempt?
pub(crate) fn has_accepted_legacy_v1_modal_output(
    store: &SessionStore,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
) -> Result<bool, ApiError> {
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
            .map_err(|error| ApiError::conflict(format!("failed reading study output manifest: {error:#}")))?
        else {
            continue;
        };
        let Ok(output_manifest) = read_study_output_manifest_projection(&manifest_bytes) else {
            continue;
        };
        if entry
            .study_output
            .as_ref()
            .is_some_and(|study_output| output_manifest.step_id != study_output.step_id)
        {
            continue;
        }
        if output_manifest.outputs.iter().any(|output| {
            output.port_id == MODAL_EIGEN_OUTPUT_PORT
                && output.codec_id == MODAL_EIGEN_BUNDLE_CODEC_ID
                && output.codec_version == MODAL_EIGEN_BUNDLE_CODEC_VERSION
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Precedence Tier 3: Recovered modal `SolutionSet` (`execution_status == Failed`,
/// `manifest_state == Closed`, `modal_eigen_manifest@v2` + `fullmag.modal_publication_recovery.v1`).
pub(crate) fn resolve_recovered_modal_source(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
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
                let source = ModalArtifactSource::CasManifest {
                    store: Arc::clone(store),
                    manifest: Arc::new(modal_manifest),
                    local_fast_root,
                    is_recovered: true,
                };
                verify_cas_frequency_domain_manifest(
                    &source,
                    &run_catalog.run_id,
                    &step_id,
                    source.cas_manifest().unwrap().owner.session_id.as_str(),
                    source.cas_manifest().unwrap().owner.runtime_id.as_str(),
                )?;
                candidates.push((
                    member.ownership_epoch,
                    solution_set.revision,
                    solution_set.solution_set_id.clone(),
                    ResolvedRunModalSource {
                        source,
                        step_id: Some(step_id),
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

    candidates.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    Ok(candidates.pop().map(|(_, _, _, item)| item))
}

/// Resolve the active session's modal/frequency-domain `ModalArtifactSource`,
/// preferring CAS-backed `v2` or recovered `SolutionSet` manifests in
/// `submit_store_root` before falling back to `current_artifact_dir`.
pub(crate) async fn resolve_current_modal_artifact_source(
    state: &Arc<AppState>,
) -> Result<(ModalArtifactSource, CurrentLiveRequestContext), ApiError> {
    let request_context = crate::capture_current_live_request_context(state).await?;
    let (run_id, artifact_dir, store_root) = {
        let guard = state.current_live_state.read().await;
        let snapshot = guard
            .as_ref()
            .ok_or_else(|| ApiError::not_found("no active local live workspace"))?;
        crate::ensure_current_live_request_context(
            snapshot,
            &request_context,
            state
                .current_live_session_epoch
                .load(std::sync::atomic::Ordering::Acquire),
        )?;
        let run_id = snapshot
            .run
            .as_ref()
            .map(|run| run.run_id.trim())
            .filter(|id| !id.is_empty())
            .or_else(|| {
                let id = snapshot.session.run_id.trim();
                (!id.is_empty()).then_some(id)
            })
            .map(ToOwned::to_owned);
        (
            run_id,
            current_artifact_dir(snapshot),
            state.submit_store_root.clone(),
        )
    };

    if let (Some(store_root), Some(run_id)) = (store_root, run_id) {
        if let Some(source) = tokio::task::spawn_blocking(move || -> Result<Option<ModalArtifactSource>, ApiError> {
            let Ok(store) = SessionStore::open_existing(&store_root) else {
                return Ok(None);
            };
            let store = Arc::new(store);
            Ok(resolve_cas_modal_source_for_run(&store, &run_id)?.map(|resolved| resolved.source))
        })
        .await
        .map_err(|error| ApiError::internal(format!("resolve current modal source task failed: {error}")))??
        {
            return Ok((source, request_context));
        }
    }

    let artifact_dir = artifact_dir
        .ok_or_else(|| ApiError::not_found("no artifact directory for the active workspace"))?;
    let source = tokio::task::spawn_blocking(move || ModalArtifactSource::from_local_root(artifact_dir))
        .await
        .map_err(|error| ApiError::internal(format!("capture local modal source task failed: {error}")))??;
    Ok((source, request_context))
}

/// Resolve a run-scoped or `?folder_path=` modal/frequency-domain `ModalArtifactSource`,
/// honoring `CasManifest` (`v2` or recovered `SolutionSet`) even when `worker-attempts/`
/// has been removed from disk.
pub(crate) async fn resolve_run_or_folder_modal_source(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<ModalArtifactSource, ApiError> {
    if let Some(folder) = folder_path {
        let dir = sessionless_data::resolve_run_or_folder_artifact_dir(
            state,
            run_id,
            Some(folder),
            project_id,
        )
        .await?;
        return tokio::task::spawn_blocking(move || ModalArtifactSource::from_local_root(dir))
            .await
            .map_err(|error| {
                ApiError::internal(format!("capture local folder modal source failed: {error}"))
            })?;
    }

    if let Some(store_root) = state.submit_store_root.clone() {
        let run_id_owned = run_id.to_owned();
        if let Some(source) = tokio::task::spawn_blocking(
            move || -> Result<Option<ModalArtifactSource>, ApiError> {
                let Ok(store) = SessionStore::open_existing(&store_root) else {
                    return Ok(None);
                };
                let store = Arc::new(store);
                Ok(resolve_cas_modal_source_for_run(&store, &run_id_owned)?
                    .map(|resolved| resolved.source))
            },
        )
        .await
        .map_err(|error| {
            ApiError::internal(format!("resolve run modal source task failed: {error}"))
        })?? {
            return Ok(source);
        }
    }

    let dir = sessionless_data::resolve_run_or_folder_artifact_dir(
        state,
        run_id,
        None,
        project_id,
    )
    .await?;
    tokio::task::spawn_blocking(move || ModalArtifactSource::from_local_root(dir))
        .await
        .map_err(|error| {
            ApiError::internal(format!("capture run local modal source failed: {error}"))
        })?
}

/// Fast metadata-only lookup of the active recovered modal `SolutionSet` ID for `run_id`.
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

/// Resolve a CAS-backed `ModalArtifactSource` for `run_id` honoring precedence:
/// (1) accepted `v2` manifest -> (2) leave to legacy `v1` `LocalDirectory` -> (3) recovered `SolutionSet`.
pub(crate) fn resolve_cas_modal_source_for_run(
    store: &Arc<SessionStore>,
    run_id: &str,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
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
            resolve_accepted_v2_modal_source(store, &run_catalog, artifacts, None, None)?
        {
            return Ok(Some(v2));
        }
        if has_accepted_legacy_v1_modal_output(store, &run_catalog, artifacts)? {
            return Ok(None);
        }
    }
    resolve_recovered_modal_source(store, &run_catalog, None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepted_study_worker::recovered_modal_publication::{
        recover_modal_publication, tests::setup_failed_modal_attempt, RecoverModalPublicationRequest,
    };

    #[test]
    fn cas_manifest_source_serves_spectrum_fourier_and_zarr_chunk_when_attempt_dir_is_deleted() {
        let fixture = setup_failed_modal_attempt(false);
        let zarr_rel = "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0";
        let gen_hex = fixture
            .generation_id
            .strip_prefix("sha256:")
            .expect("prefixed generation id");
        let gen_dir = fixture
            .generation_root
            .join(GENERATION_DIRECTORY)
            .join(gen_hex);
        let expected_zarr_bytes =
            std::fs::read(gen_dir.join(zarr_rel)).expect("read original zarr chunk");

        let fourier_json = serde_json::to_vec(&serde_json::json!({
            "schema_version": "eigen_fourier_spectrum.v1",
            "samples": [],
            "bins": []
        }))
        .unwrap();
        let owner = fullmag_runner::artifact_generation::PublicationOwner {
            run_id: fixture.run_id.clone(),
            stage_id: fixture.step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let augmented_commit = fullmag_runner::artifact_generation::publish_immutable(
            &fixture.generation_root,
            Some(owner),
            vec![
                (
                    "frequency_domain/manifest.v1.json".into(),
                    std::fs::read(gen_dir.join("frequency_domain/manifest.v1.json")).unwrap(),
                ),
                (
                    "eigen/diagnostics/solver.v1.json".into(),
                    std::fs::read(gen_dir.join("eigen/diagnostics/solver.v1.json")).unwrap(),
                ),
                (
                    "eigen/spectrum.v2.json".into(),
                    std::fs::read(gen_dir.join("eigen/spectrum.v2.json")).unwrap(),
                ),
                ("eigen/fourier-spectrum.v1.json".into(), fourier_json),
                (zarr_rel.into(), expected_zarr_bytes.clone()),
            ],
        )
        .expect("republish augmented immutable modal generation");

        let recovery = recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify CAS source after attempt dir deletion".into(),
            },
        )
        .expect("recover modal publication into CAS");

        // Completely remove the worker attempt directory from disk.
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt directory");
        assert!(!fixture.attempt_dir.exists());

        let store = Arc::new(
            SessionStore::open_existing(fixture.store.root())
                .expect("reopen SessionStore from disk"),
        );
        let resolved = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .expect("resolve CAS modal source")
            .expect("recovered CAS modal source must exist");
        let source = resolved.source;

        assert!(source.is_recovered());
        assert_eq!(
            source.generation_id(),
            Some(augmented_commit.generation_id.as_str())
        );
        assert_eq!(
            resolved.recovery_solution_set_id.as_deref(),
            Some(recovery.solution_set_id.as_str())
        );

        let (spectrum, _) = source
            .read_member_json("eigen/spectrum.v2.json", 16 * 1024 * 1024)
            .expect("read spectrum")
            .expect("spectrum must exist in CAS");
        assert_eq!(spectrum["schema_version"], "eigen_spectrum.v2");

        let (fourier, _) = source
            .read_member_json("eigen/fourier-spectrum.v1.json", 16 * 1024 * 1024)
            .expect("read fourier spectrum")
            .expect("fourier spectrum must exist in CAS");
        assert_eq!(fourier["schema_version"], "eigen_fourier_spectrum.v1");

        let (chunk_bytes, _) = source
            .read_member_bytes(zarr_rel, 16 * 1024 * 1024)
            .expect("read zarr chunk")
            .expect("zarr chunk must exist in CAS");
        assert_eq!(chunk_bytes, expected_zarr_bytes);
    }

    #[test]
    fn cas_manifest_source_enforces_strict_generation_closure_and_max_bytes() {
        let fixture = setup_failed_modal_attempt(false);
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify strict closure and bounds".into(),
            },
        )
        .expect("recover modal publication into CAS");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt directory");

        let store = Arc::new(
            SessionStore::open_existing(fixture.store.root())
                .expect("reopen SessionStore from disk"),
        );
        let source = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .expect("resolve CAS modal source")
            .expect("recovered CAS modal source must exist")
            .source;

        // Unknown relative path -> Ok(None), strict closure.
        assert!(!source.contains_member("eigen/does-not-exist.json"));
        assert!(source
            .read_member_bytes("eigen/does-not-exist.json", 1024 * 1024)
            .expect("absent member must return Ok(None)")
            .is_none());

        // Path traversal / invalid path -> rejected.
        for bad in [
            "../secret",
            "/etc/passwd",
            "eigen\\spectrum.v2.json",
            "eigen//spectrum.v2.json",
        ] {
            assert!(!source.contains_member(bad), "path `{bad}` must not validate");
            assert!(
                source.read_member_bytes(bad, 1024 * 1024).is_err(),
                "invalid path `{bad}` must be rejected"
            );
        }

        // max_bytes is never bypassed.
        let err = source
            .read_member_bytes("eigen/spectrum.v2.json", 4)
            .expect_err("reading larger member with tiny max_bytes must fail");
        assert!(!err.to_string().is_empty());
    }

    #[test]
    fn cas_manifest_source_verifies_local_fast_root_and_falls_back_on_tamper() {
        let fixture = setup_failed_modal_attempt(false);
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify local fast root tamper defense".into(),
            },
        )
        .expect("recover modal publication into CAS");

        let gen_hex = fixture
            .generation_id
            .strip_prefix("sha256:")
            .expect("prefixed generation id");
        let spec_rel = "eigen/spectrum.v2.json";
        let spec_physical = fixture
            .generation_root
            .join(GENERATION_DIRECTORY)
            .join(gen_hex)
            .join(spec_rel);
        let expected_bytes = std::fs::read(&spec_physical).expect("read original spectrum");

        // Tamper the local copy in place (same length, different byte) to prove
        // local_fast_root never returns unverified bytes.
        let mut tampered = expected_bytes.clone();
        tampered[0] = if tampered[0] == b'{' { b' ' } else { b'{' };
        std::fs::write(&spec_physical, &tampered).expect("tamper local fast file");

        let store = Arc::new(
            SessionStore::open_existing(fixture.store.root())
                .expect("reopen SessionStore from disk"),
        );
        let resolved = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .expect("resolve CAS modal source")
            .expect("recovered CAS modal source must exist");
        let cas_source = match resolved.source {
            ModalArtifactSource::CasManifest {
                store,
                manifest,
                is_recovered,
                ..
            } => ModalArtifactSource::CasManifest {
                store,
                manifest,
                local_fast_root: Some(fixture.generation_root.clone()),
                is_recovered,
            },
            ModalArtifactSource::LocalDirectory { .. } => panic!("expected CasManifest"),
        };

        let (bytes, _) = cas_source
            .read_member_bytes(spec_rel, 16 * 1024 * 1024)
            .expect("CAS fallback after tampered local file must succeed")
            .expect("spectrum member exists");
        assert_eq!(bytes, expected_bytes);
    }

    #[test]
    fn cas_manifest_source_precedence_prefers_accepted_v2_over_v1_and_recovered() {
        use fullmag_application::{
            encode_modal_eigen_bundle, ModalEigenManifestMember, ModalEigenManifestOwner,
            ModalEigenManifestV2, MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION,
            MODAL_EIGEN_MANIFEST_CODEC_ID, MODAL_EIGEN_MANIFEST_CODEC_VERSION,
            MODAL_EIGEN_MANIFEST_SCHEMA_V2, MODAL_EIGEN_OUTPUT_PORT,
        };
        use fullmag_session::{
            FmsArtifactCatalog, FmsArtifactCatalogEntry, FmsArtifactStatus,
            FmsStudyArtifactOutput, FmsStudyOutputManifest, FmsStudyOutputManifestEntry,
            FmsTaskLifecycle, FMS_ARTIFACT_CATALOG_SCHEMA, FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1,
        };

        let fixture = setup_failed_modal_attempt(false);
        let existing_capture =
            fullmag_runner::artifact_generation::capture(&fixture.generation_root)
                .unwrap()
                .unwrap();
        let commit_bytes = serde_json::to_vec_pretty(&existing_capture.commit).unwrap();
        let mut payloads = std::collections::BTreeMap::new();
        let gen_hex = fixture.generation_id.strip_prefix("sha256:").unwrap();
        let gen_dir = fixture
            .generation_root
            .join(GENERATION_DIRECTORY)
            .join(gen_hex);
        for rel in existing_capture.commit.content.members.keys() {
            payloads.insert(rel.clone(), std::fs::read(gen_dir.join(rel)).unwrap());
        }

        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "seed tier 3 recovered SolutionSet".into(),
            },
        )
        .expect("recover modal publication into CAS");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        let store = Arc::new(SessionStore::open_existing(fixture.store.root()).unwrap());

        // Tier 3 recovered wins when no succeeded eigenmodes task exists yet.
        let tier3 = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .unwrap()
            .expect("tier 3 must resolve");
        assert!(tier3.source.is_recovered());

        // Add a succeeded legacy v1 bundle on the eigen task (Precedence 2 beats Precedence 3).
        let mut run_cat = store.read_run_catalog(&fixture.run_id).unwrap().unwrap();
        run_cat.revision += 1;
        run_cat.tasks[1].lifecycle = FmsTaskLifecycle::Succeeded;
        let bundle_bytes = encode_modal_eigen_bundle(
            &commit_bytes,
            &payloads,
            fullmag_application::MODAL_EIGEN_BUNDLE_MAX_BYTES,
        )
        .unwrap();
        let bundle_ref = store.cas().put(&bundle_bytes).unwrap();
        let v1_output_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: fixture.run_id.clone(),
            task_id: fixture.task_id.clone(),
            step_id: fixture.step_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "legacy-v1".into(),
                data_kind: "artifact".into(),
                codec_id: MODAL_EIGEN_BUNDLE_CODEC_ID.into(),
                codec_version: MODAL_EIGEN_BUNDLE_CODEC_VERSION.into(),
                artifact_id: "modal-v1-artifact".into(),
                object_ref: bundle_ref.clone(),
                content_sha256: bundle_ref.clone(),
            }],
        };
        let v1_manifest_bytes = serde_json::to_vec(&v1_output_manifest).unwrap();
        let v1_manifest_ref = store.cas().put(&v1_manifest_bytes).unwrap();
        let mut art_cat = store
            .read_artifact_catalog(&fixture.run_id)
            .unwrap()
            .unwrap_or(FmsArtifactCatalog {
                schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
                run_id: fixture.run_id.clone(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                entries: vec![],
            });
        art_cat.revision += 1;
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v1-artifact".into(),
            task_id: fixture.task_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            logical_path: "modal_v1.bin".into(),
            artifact_type: "artifact".into(),
            content_sha256: bundle_ref.clone(),
            object_ref: Some(bundle_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: Some(FmsStudyArtifactOutput {
                step_id: fixture.step_id.clone(),
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "legacy-v1".into(),
            }),
        });
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v1-manifest".into(),
            task_id: fixture.task_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            logical_path: "study_outputs_v1.json".into(),
            artifact_type: "study_output_manifest".into(),
            content_sha256: v1_manifest_ref.clone(),
            object_ref: Some(v1_manifest_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: None,
        });
        store.commit_run_catalog(&run_cat).unwrap();
        std::fs::write(
            store
                .root()
                .join(format!("runs/{}/artifact_catalog.json", fixture.run_id)),
            serde_json::to_vec(&art_cat).unwrap(),
        )
        .unwrap();

        // Precedence 2: legacy v1 accepted output suppresses recovered fallback in CAS resolver.
        assert!(resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .unwrap()
            .is_none());

        // Now add Precedence 1 accepted v2 manifest — beats both v1 and recovered!
        let v2_runtime_id = format!(
            "runtime:modal:{}:epoch-{}-v2",
            fixture.attempt_id, fixture.ownership_epoch
        );
        let v2_fd_manifest = serde_json::to_vec(&serde_json::json!({
            "schema_version": "frequency_domain_manifest.v1",
            "study_product": "modal_eigen",
            "scope_id": "scope:modal-eigen",
            "session_id": fixture.session_id,
            "run_id": fixture.run_id,
            "stage_id": fixture.step_id,
            "stage_kind": "eigenmodes",
            "runtime_id": v2_runtime_id,
        }))
        .unwrap();
        let v2_solver_diag = payloads
            .get("eigen/diagnostics/solver.v1.json")
            .expect("solver diagnostic payload")
            .clone();
        let v2_spectrum = payloads
            .get("eigen/spectrum.v2.json")
            .expect("spectrum payload")
            .clone();
        let v2_files: Vec<(String, Vec<u8>)> = vec![
            ("eigen/diagnostics/solver.v1.json".into(), v2_solver_diag),
            ("eigen/spectrum.v2.json".into(), v2_spectrum),
            ("frequency_domain/manifest.v1.json".into(), v2_fd_manifest),
        ];
        let v2_tmp = tempfile::tempdir().unwrap();
        let v2_commit = fullmag_runner::artifact_generation::publish_immutable(
            v2_tmp.path(),
            Some(fullmag_runner::artifact_generation::PublicationOwner {
                run_id: fixture.run_id.clone(),
                stage_id: fixture.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            }),
            v2_files.clone(),
        )
        .unwrap();
        let v2_gen_id = v2_commit.generation_id.clone();
        let mut v2_members = std::collections::BTreeMap::new();
        let mut v2_unique = std::collections::BTreeMap::new();
        let mut v2_logical_bytes = 0u64;
        for (rel, bytes) in &v2_files {
            let obj_ref = store.cas().put(bytes).unwrap();
            let len = bytes.len() as u64;
            v2_logical_bytes += len;
            v2_unique.insert(obj_ref.clone(), len);
            v2_members.insert(
                rel.clone(),
                ModalEigenManifestMember {
                    object_ref: obj_ref,
                    byte_length: len,
                },
            );
        }
        let v2_unique_bytes: u64 = v2_unique.values().sum();
        let v2_manifest = ModalEigenManifestV2 {
            schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
            generation_id: v2_gen_id.clone(),
            commit: serde_json::to_value(&v2_commit).unwrap(),
            owner: ModalEigenManifestOwner {
                session_id: fixture.session_id.clone(),
                run_id: fixture.run_id.clone(),
                step_id: fixture.step_id.clone(),
                stage_kind: "eigenmodes".into(),
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                runtime_id: v2_runtime_id,
            },
            logical_bytes: v2_logical_bytes,
            unique_cas_bytes: v2_unique_bytes,
            member_count: v2_members.len(),
            members: v2_members,
            recovery: None,
        };
        let v2_bytes = fullmag_application::encode_modal_eigen_manifest_v2(&v2_manifest).unwrap();
        let v2_ref = store.cas().put(&v2_bytes).unwrap();
        let v2_output_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: fixture.run_id.clone(),
            task_id: fixture.task_id.clone(),
            step_id: fixture.step_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
                codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
                artifact_id: "modal-v2-artifact".into(),
                object_ref: v2_ref.clone(),
                content_sha256: v2_ref.clone(),
            }],
        };
        let v2_out_manifest_bytes = serde_json::to_vec(&v2_output_manifest).unwrap();
        let v2_out_manifest_ref = store.cas().put(&v2_out_manifest_bytes).unwrap();
        art_cat.revision += 1;
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v2-artifact".into(),
            task_id: fixture.task_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            logical_path: "modal_v2.json".into(),
            artifact_type: "artifact".into(),
            content_sha256: v2_ref.clone(),
            object_ref: Some(v2_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: Some(FmsStudyArtifactOutput {
                step_id: fixture.step_id.clone(),
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
            }),
        });
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v2-manifest".into(),
            task_id: fixture.task_id.clone(),
            attempt_id: fixture.attempt_id.clone(),
            ownership_epoch: fixture.ownership_epoch,
            logical_path: "study_outputs_v2.json".into(),
            artifact_type: "study_output_manifest".into(),
            content_sha256: v2_out_manifest_ref.clone(),
            object_ref: Some(v2_out_manifest_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: None,
        });
        std::fs::write(
            store
                .root()
                .join(format!("runs/{}/artifact_catalog.json", fixture.run_id)),
            serde_json::to_vec(&art_cat).unwrap(),
        )
        .unwrap();

        let tier1 = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .unwrap()
            .expect("accepted v2 must supersede v1 and recovered");
        assert!(!tier1.source.is_recovered());
        assert_eq!(tier1.source.generation_id(), Some(v2_gen_id.as_str()));
    }

    #[test]
    fn cas_manifest_source_read_field_payload_rejects_oversized_member_byte_length_and_expected_bytes() {
        let fixture = setup_failed_modal_attempt(false);
        let zarr_rel = "eigen/mode_fields/sample_0000/mode_0000.zarr/0.0.0";
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify bounded field payload ceiling".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        let store = Arc::new(SessionStore::open_existing(fixture.store.root()).unwrap());
        let resolved = resolve_cas_modal_source_for_run(&store, &fixture.run_id)
            .unwrap()
            .expect("recovered CAS source");
        let ModalArtifactSource::CasManifest {
            manifest,
            local_fast_root,
            is_recovered,
            ..
        } = resolved.source
        else {
            panic!("expected CasManifest source");
        };

        // Mutate the in-memory manifest's declared byte_length above MAX_CAS_FIELD_PAYLOAD_BYTES
        // to prove read_field_payload enforces the ceiling rather than trusting member.byte_length.
        let mut oversized_manifest = (*manifest).clone();
        oversized_manifest
            .members
            .get_mut(zarr_rel)
            .expect("zarr chunk member exists")
            .byte_length = MAX_CAS_FIELD_PAYLOAD_BYTES + 1;
        let forged_source = ModalArtifactSource::CasManifest {
            store,
            manifest: Arc::new(oversized_manifest),
            local_fast_root,
            is_recovered,
        };

        let err_unbounded = forged_source
            .read_field_payload(zarr_rel, None)
            .expect_err("oversized declared member.byte_length must be rejected");
        assert_eq!(err_unbounded.status, axum::http::StatusCode::CONFLICT);
        assert!(
            err_unbounded.message.contains("exceeds"),
            "unexpected error for oversized member.byte_length: {}",
            err_unbounded.message
        );

        let err_expected = forged_source
            .read_field_payload(zarr_rel, Some(MAX_CAS_FIELD_PAYLOAD_BYTES + 1))
            .expect_err("oversized expected_byte_length must be rejected");
        assert_eq!(err_expected.status, axum::http::StatusCode::CONFLICT);
        assert!(
            err_expected.message.contains("exceeds"),
            "unexpected error for oversized expected_byte_length: {}",
            err_expected.message
        );
    }
}
