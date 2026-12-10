//! Unified generation-scoped artifact reader supporting both local directories
//! (`LocalDirectory`) and CAS-backed modal manifests (`CasManifest`).

use crate::error::ApiError;
use crate::modal_cas_source::{
    self, read_cas_manifest_member_bytes, ResolvedCasModalManifest,
};
pub(crate) use crate::modal_cas_source::{
    has_accepted_legacy_v1_modal_output, latest_recovered_modal_solution_set_id,
    validate_relative_member_path, MAX_MODAL_MANIFEST_CONTROL_BYTES,
};
use crate::router_v2::handlers::analysis::{results, sessionless_data};
use crate::session::current_artifact_dir;
use crate::types::{AppState, CurrentLiveRequestContext};
use fullmag_application::ModalEigenManifestV2;
use fullmag_runner::artifact_generation::{self, GenerationCapture};
use fullmag_session::frequency_domain_artifact_generation::checked_path;
use fullmag_session::repository_path::validate_store_id;
use fullmag_session::{
    hex_sha256, FmsArtifactCatalog, FmsRunCatalog, SessionStore,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Maximum allowed byte length for a CAS-backed modal field payload read (256 MiB).
pub(crate) const MAX_CAS_FIELD_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;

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

impl From<ResolvedCasModalManifest> for ResolvedRunModalSource {
    fn from(resolved: ResolvedCasModalManifest) -> Self {
        Self {
            source: ModalArtifactSource::CasManifest {
                store: resolved.store,
                manifest: resolved.manifest,
                local_fast_root: resolved.local_fast_root,
                is_recovered: resolved.is_recovered,
            },
            step_id: Some(resolved.step_id),
            recovery_solution_set_id: resolved.recovery_solution_set_id,
        }
    }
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

    /// Check the selected vector member's physical length without fetching its heavy data.
    pub(crate) fn stored_member_length(&self, path: &str) -> Option<u64> {
        let rel = validate_relative_member_path(path).ok()?;
        match self {
            Self::LocalDirectory { root, generation: Some(gen) } => gen.stored_member_length(root, rel),
            Self::LocalDirectory { generation: None, .. } => self.member_byte_length(rel),
            Self::CasManifest { store, manifest, local_fast_root, .. } => {
                let member = manifest.members.get(rel)?;
                if store.cas().stored_file_length(&member.object_ref) == Some(member.byte_length) {
                    return Some(member.byte_length);
                }
                let hex = manifest.generation_id.strip_prefix("sha256:")?;
                let directory = fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;
                let physical = checked_path(local_fast_root.as_ref()?, &format!("{directory}/{hex}/{rel}")).ok()?;
                let metadata = fs::symlink_metadata(physical).ok()?;
                (metadata.is_file() && metadata.len() == member.byte_length).then_some(member.byte_length)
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
            ApiError::internal(format!(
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

fn collect_local_dir_relative_paths(root: &Path, normalized_prefix: &str) -> Vec<String> {
    let mut results = BTreeSet::new();
    let Ok(canonical_root) = fs::canonicalize(root) else {
        return Vec::new();
    };
    let start_rel = normalized_prefix.trim_end_matches('/');
    let start_path = if start_rel.is_empty() {
        canonical_root.clone()
    } else {
        if start_rel.contains('\\') || start_rel.contains(':') || start_rel.contains('\0') {
            return Vec::new();
        }
        let mut candidate = canonical_root.clone();
        for part in start_rel.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return Vec::new();
            }
            candidate.push(part);
            let Ok(meta) = fs::symlink_metadata(&candidate) else {
                return Vec::new();
            };
            if meta.file_type().is_symlink() {
                return Vec::new();
            }
        }
        let Ok(canonical_start) = fs::canonicalize(&candidate) else {
            return Vec::new();
        };
        if !canonical_start.starts_with(&canonical_root) {
            return Vec::new();
        }
        canonical_start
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
                if let Ok(rel) = path.strip_prefix(&canonical_root) {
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

/// Precedence Tier 1: Accepted `fullmag.study.modal_eigen_manifest@v2` in `artifact_catalog`.
pub(crate) fn resolve_accepted_v2_modal_source(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
    resolve_accepted_v2_modal_source_for_stage(
        store,
        run_catalog,
        artifact_catalog,
        expected_session_id,
        expected_runtime_id,
        None,
    )
}

pub(crate) fn resolve_accepted_v2_modal_source_for_stage(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    artifact_catalog: &FmsArtifactCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
    requested_stage_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
    Ok(modal_cas_source::resolve_accepted_v2_modal_manifest_for_stage(
        store,
        run_catalog,
        artifact_catalog,
        expected_session_id,
        expected_runtime_id,
        requested_stage_id,
    )?
    .map(Into::into))
}

/// Precedence Tier 3: Recovered modal `SolutionSet` (`execution_status == Failed`,
/// `manifest_state == Closed`, `modal_eigen_manifest@v2` + `fullmag.modal_publication_recovery.v1`).
pub(crate) fn resolve_recovered_modal_source(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
    resolve_recovered_modal_source_for_stage(
        store,
        run_catalog,
        expected_session_id,
        expected_runtime_id,
        None,
    )
}

pub(crate) fn resolve_recovered_modal_source_for_stage(
    store: &Arc<SessionStore>,
    run_catalog: &FmsRunCatalog,
    expected_session_id: Option<&str>,
    expected_runtime_id: Option<&str>,
    requested_stage_id: Option<&str>,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
    Ok(modal_cas_source::resolve_recovered_modal_manifest_for_stage(
        store,
        run_catalog,
        expected_session_id,
        expected_runtime_id,
        requested_stage_id,
    )?
    .map(Into::into))
}

/// Resolve the active session's modal/frequency-domain `ModalArtifactSource`,
/// preferring CAS-backed `v2` or recovered `SolutionSet` manifests in
/// `submit_store_root` before falling back to `current_artifact_dir`.
pub(crate) async fn resolve_current_modal_artifact_source(
    state: &Arc<AppState>,
) -> Result<(ModalArtifactSource, CurrentLiveRequestContext), ApiError> {
    resolve_current_modal_artifact_source_for_stage(state, None).await
}

/// Stage-aware active session modal source resolver (used by mode composition
/// validation and stage-pinned modal inspection).
pub(crate) async fn resolve_current_modal_artifact_source_for_stage(
    state: &Arc<AppState>,
    requested_stage_id: Option<&str>,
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
        let stage_id_owned = requested_stage_id.map(ToOwned::to_owned);
        if let Some(source) = tokio::task::spawn_blocking(move || -> Result<Option<ModalArtifactSource>, ApiError> {
            let Ok(store) = SessionStore::open_existing(&store_root) else {
                return Ok(None);
            };
            let store = Arc::new(store);
            Ok(
                resolve_cas_modal_source_for_run_stage(&store, &run_id, stage_id_owned.as_deref())?
                    .map(|resolved| resolved.source),
            )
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

/// Resolve `"current"` / `"run:current"` aliases to the pinned active session's concrete `run_id`.
pub(crate) async fn resolve_run_id_alias(state: &Arc<AppState>, run_id: &str) -> String {
    if run_id != "current" && run_id != "run:current" {
        return run_id.to_owned();
    }
    let guard = state.current_live_state.read().await;
    guard
        .as_ref()
        .and_then(|snapshot| {
            snapshot
                .run
                .as_ref()
                .map(|run| run.run_id.trim())
                .filter(|id| !id.is_empty())
                .or_else(|| {
                    let id = snapshot.session.run_id.trim();
                    (!id.is_empty()).then_some(id)
                })
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| run_id.to_owned())
}

/// Resolve the active session's local frequency-domain directory directly
/// without preferring modal CAS manifests (used by driven-response endpoints
/// so a modal v2 stage in the same run never shadows `response/...` artifacts).
pub(crate) async fn resolve_current_local_frequency_domain_source(
    state: &Arc<AppState>,
) -> Result<(ModalArtifactSource, CurrentLiveRequestContext), ApiError> {
    let request_context = crate::capture_current_live_request_context(state).await?;
    let artifact_dir = {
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
        current_artifact_dir(snapshot)
    }
    .ok_or_else(|| ApiError::not_found("no artifact directory for the active workspace"))?;
    let source =
        tokio::task::spawn_blocking(move || ModalArtifactSource::from_local_root(artifact_dir))
            .await
            .map_err(|error| {
                ApiError::internal(format!(
                    "capture local frequency-domain source task failed: {error}"
                ))
            })??;
    Ok((source, request_context))
}

/// Verify whether a durable run in `store` belongs to `expected_project_id`.
pub(crate) fn cas_run_matches_project_id(
    store: &SessionStore,
    run_id: &str,
    expected_project_id: &str,
) -> bool {
    let Ok(Some(intent)) = store.read_run_intent(run_id) else {
        return false;
    };
    intent
        .specification
        .get("snapshot")
        .and_then(|s| s.get("project_id"))
        .and_then(serde_json::Value::as_str)
        == Some(expected_project_id)
}

/// Resolve a run-scoped or `?folder_path=` modal/frequency-domain `ModalArtifactSource`,
/// honoring `CasManifest` (`v2` or recovered `SolutionSet`) even when `worker-attempts/`
/// has been removed from disk, including `"current"` / `"run:current"` active-run aliases.
pub(crate) async fn resolve_run_or_folder_modal_source(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
) -> Result<ModalArtifactSource, ApiError> {
    resolve_run_or_folder_modal_source_for_stage(state, run_id, folder_path, project_id, None).await
}

/// Stage- and project-aware run-scoped modal source resolver:
/// 1. Explicit `?folder_path=` resolves the host folder.
/// 2. Explicit `?project_id=` checks that project's own saved run storage first
///    so a global SessionStore CAS entry never shadows a project-local run, and
///    only falls back to global CAS if the store's `RunIntent` owns `project_id`.
/// 3. Optional `requested_stage_id` pins multi-stage modal runs to that exact stage.
pub(crate) async fn resolve_run_or_folder_modal_source_for_stage(
    state: &Arc<AppState>,
    run_id: &str,
    folder_path: Option<&str>,
    project_id: Option<&str>,
    requested_stage_id: Option<&str>,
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

    let resolved_run_id = resolve_run_id_alias(state, run_id).await;
    let normalized_project_id = project_id.map(str::trim).filter(|p| !p.is_empty());
    if let Some(pid) = normalized_project_id {
        if let Some(project_dir) =
            crate::router_v2::handlers::analysis::results::resolve_explicit_project_saved_run_dir(
                state,
                &resolved_run_id,
                pid,
            )
        {
            return tokio::task::spawn_blocking(move || {
                ModalArtifactSource::from_local_root(project_dir)
            })
            .await
            .map_err(|error| {
                ApiError::internal(format!("capture project run modal source failed: {error}"))
            })?;
        }
    }

    if let Some(store_root) = state.submit_store_root.clone() {
        let run_id_owned = resolved_run_id.clone();
        let project_id_owned = normalized_project_id.map(ToOwned::to_owned);
        let stage_id_owned = requested_stage_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(source) = tokio::task::spawn_blocking(
            move || -> Result<Option<ModalArtifactSource>, ApiError> {
                let Ok(store) = SessionStore::open_existing(&store_root) else {
                    return Ok(None);
                };
                if let Some(expected_project_id) = project_id_owned.as_deref() {
                    if !cas_run_matches_project_id(&store, &run_id_owned, expected_project_id) {
                        return Ok(None);
                    }
                }
                let store = Arc::new(store);
                Ok(resolve_cas_modal_source_for_run_stage(
                    &store,
                    &run_id_owned,
                    stage_id_owned.as_deref(),
                )?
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

/// Resolve a CAS-backed `ModalArtifactSource` for `run_id` honoring precedence:
/// (1) accepted `v2` manifest -> (2) leave to legacy `v1` `LocalDirectory` -> (3) recovered `SolutionSet`.
pub(crate) fn resolve_cas_modal_source_for_run(
    store: &Arc<SessionStore>,
    run_id: &str,
) -> Result<Option<ResolvedRunModalSource>, ApiError> {
    resolve_cas_modal_source_for_run_stage(store, run_id, None)
}

pub(crate) fn resolve_cas_modal_source_for_run_stage(
    store: &Arc<SessionStore>,
    run_id: &str,
    requested_stage_id: Option<&str>,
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
        if let Some(v2) = resolve_accepted_v2_modal_source_for_stage(
            store,
            &run_catalog,
            artifacts,
            None,
            None,
            requested_stage_id,
        )? {
            return Ok(Some(v2));
        }
        if requested_stage_id.is_none()
            && has_accepted_legacy_v1_modal_output(store, &run_catalog, artifacts)?
        {
            return Ok(None);
        }
    }
    resolve_recovered_modal_source_for_stage(store, &run_catalog, None, None, requested_stage_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepted_study_worker::recovered_modal_publication::{
        recover_modal_publication, tests::setup_failed_modal_attempt, RecoverModalPublicationRequest,
    };
    use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;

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

    #[test]
    fn resolve_accepted_v2_modal_source_honors_task_order_and_requested_stage_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(SessionStore::open(dir.path().join("store")).unwrap());
        let run_id = "run-two-modal-stages";
        let session_id = "sess-two-modal-stages";

        let publish_stage = |task_id: &str,
                             step_id: &str,
                             attempt_id: &str,
                             epoch: u64,
                             mode_freq_hz: f64|
         -> (
            fullmag_session::FmsTaskCatalogEntry,
            fullmag_session::FmsArtifactCatalogEntry,
            String,
        ) {
            #[derive(serde::Serialize)]
            struct CanonicalProducer<'a> {
                run_id: &'a str,
                stage_id: &'a str,
                stage_kind: &'a str,
            }
            #[derive(serde::Serialize)]
            struct CanonicalMember {
                byte_length: u64,
                sha256: String,
            }
            #[derive(serde::Serialize)]
            struct CanonicalBody<'a> {
                schema_version: &'a str,
                producer: CanonicalProducer<'a>,
                members: std::collections::BTreeMap<String, CanonicalMember>,
            }

            let runtime_id = format!("rt-{step_id}-{epoch}");
            let fd_manifest = serde_json::to_vec(&serde_json::json!({
                "schema_version": "frequency_domain_manifest.v1",
                "study_product": "modal_eigen",
                "scope_id": "scope:modal-eigen",
                "session_id": session_id,
                "run_id": run_id,
                "stage_id": step_id,
                "stage_kind": "eigenmodes",
                "runtime_id": runtime_id,
            }))
            .unwrap();
            let solver_diag = serde_json::to_vec(&serde_json::json!({
                "schema_version": "eigen_solver_diagnostics.v1",
                "window_complete": true,
                "accepted_mode_count": 1,
            }))
            .unwrap();
            let spectrum = serde_json::to_vec(&serde_json::json!({
                "schema_version": "eigen_spectrum.v2",
                "samples": [{
                    "sample_id": "sample_0000",
                    "modes": [{ "mode_id": "mode_0000", "frequency_hz": mode_freq_hz }]
                }]
            }))
            .unwrap();

            let member_payloads: [(&str, Vec<u8>); 3] = [
                ("frequency_domain/manifest.v1.json", fd_manifest),
                ("eigen/diagnostics/solver.v1.json", solver_diag),
                ("eigen/spectrum.v2.json", spectrum),
            ];
            let mut members = std::collections::BTreeMap::new();
            let mut commit_members = std::collections::BTreeMap::new();
            let mut total_bytes = 0u64;
            for (rel, bytes) in member_payloads {
                let obj_ref = store.cas().put(&bytes).unwrap();
                let len = bytes.len() as u64;
                total_bytes += len;
                commit_members.insert(
                    rel.to_string(),
                    CanonicalMember {
                        byte_length: len,
                        sha256: format!("sha256:{obj_ref}"),
                    },
                );
                members.insert(
                    rel.to_string(),
                    fullmag_application::ModalEigenManifestMember {
                        object_ref: obj_ref,
                        byte_length: len,
                    },
                );
            }
            let body = CanonicalBody {
                schema_version: "frequency_domain_artifact_generation.v2",
                producer: CanonicalProducer {
                    run_id,
                    stage_id: step_id,
                    stage_kind: "eigenmodes",
                },
                members: commit_members,
            };
            let gen_id = format!(
                "sha256:{}",
                fullmag_session::hex_sha256(&serde_json::to_vec(&body).unwrap())
            );
            let commit_val = serde_json::json!({
                "generation_id": gen_id,
                "content": body,
            });
            let modal_manifest = fullmag_application::ModalEigenManifestV2 {
                schema_version: fullmag_application::MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
                generation_id: gen_id.clone(),
                commit: commit_val,
                owner: fullmag_application::ModalEigenManifestOwner {
                    session_id: session_id.into(),
                    run_id: run_id.into(),
                    step_id: step_id.into(),
                    stage_kind: "eigenmodes".into(),
                    task_id: task_id.into(),
                    attempt_id: attempt_id.into(),
                    ownership_epoch: epoch,
                    runtime_id,
                },
                logical_bytes: total_bytes,
                unique_cas_bytes: total_bytes,
                member_count: members.len(),
                members,
                recovery: None,
            };
            let modal_bytes =
                fullmag_application::encode_modal_eigen_manifest_v2(&modal_manifest).unwrap();
            let modal_ref = store.cas().put(&modal_bytes).unwrap();
            let study_output = fullmag_session::FmsStudyOutputManifest {
                schema_version: fullmag_session::FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
                run_id: run_id.into(),
                task_id: task_id.into(),
                step_id: step_id.into(),
                attempt_id: attempt_id.into(),
                ownership_epoch: epoch,
                accepted_state_ref: None,
                observation_source: None,
                outputs: vec![fullmag_session::FmsStudyOutputManifestEntry {
                    port_id: fullmag_application::MODAL_EIGEN_OUTPUT_PORT.into(),
                    case_id: "default".into(),
                    data_kind: "artifact".into(),
                    codec_id: fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
                    codec_version: fullmag_application::MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
                    artifact_id: format!("art-{step_id}"),
                    object_ref: modal_ref.clone(),
                    content_sha256: modal_ref,
                }],
            };
            let out_bytes = serde_json::to_vec(&study_output).unwrap();
            let out_ref = store.cas().put(&out_bytes).unwrap();
            let task = fullmag_session::FmsTaskCatalogEntry {
                task_id: task_id.into(),
                input_fingerprint: "0".repeat(64),
                lifecycle: fullmag_session::FmsTaskLifecycle::Succeeded,
                readiness: fullmag_session::FmsTaskReadiness::Ready,
                observation: None,
                attempt_id: Some(attempt_id.into()),
                ownership_epoch: Some(epoch),
                resolved_input_fingerprint: None,
                artifact_ids: vec![format!("manifest-{step_id}")],
                resource_id: Some("cpu-0".into()),
                coordinator_watermark: None,
                coordinator_genesis: None,
            };
            let entry = fullmag_session::FmsArtifactCatalogEntry {
                artifact_id: format!("manifest-{step_id}"),
                task_id: task_id.into(),
                attempt_id: attempt_id.into(),
                ownership_epoch: epoch,
                logical_path: format!("outputs/{step_id}.json"),
                artifact_type: "study_output_manifest".into(),
                content_sha256: out_ref.clone(),
                object_ref: Some(out_ref),
                status: fullmag_session::FmsArtifactStatus::Published,
                required: true,
                study_output: None,
            };
            (task, entry, gen_id)
        };

        // Earlier step `stage_z` has HIGHER ownership_epoch (5) AND lexicographically greater step_id ("stage_z" > "stage_a"),
        // while later step `stage_a` appears SECOND in run_catalog.tasks order with epoch 1.
        let task_id_z = fullmag_session::task_id_for_study_step(run_id, "stage_z").unwrap();
        let task_id_a = fullmag_session::task_id_for_study_step(run_id, "stage_a").unwrap();
        let (task_z, entry_z, gen_z) = publish_stage(&task_id_z, "stage_z", "att-z", 5, 1.5e9);
        let (task_a, entry_a, gen_a) = publish_stage(&task_id_a, "stage_a", "att-a", 1, 2.5e9);

        let run_catalog = FmsRunCatalog {
            schema_version: fullmag_session::FMS_RUN_CATALOG_SCHEMA.into(),
            run_id: run_id.into(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            tasks: vec![task_z, task_a],
        };
        let artifact_catalog = FmsArtifactCatalog {
            schema_version: fullmag_session::FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: run_id.into(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![entry_z, entry_a],
        };

        let default_resolved =
            resolve_accepted_v2_modal_source(&store, &run_catalog, &artifact_catalog, None, None)
                .unwrap()
                .expect("default resolved stage");
        assert_eq!(default_resolved.step_id.as_deref(), Some("stage_a"));
        assert_eq!(default_resolved.source.generation_id(), Some(gen_a.as_str()));

        let pinned_z = resolve_accepted_v2_modal_source_for_stage(
            &store,
            &run_catalog,
            &artifact_catalog,
            None,
            None,
            Some("stage_z"),
        )
        .unwrap()
        .expect("explicitly requested stage_z");
        assert_eq!(pinned_z.step_id.as_deref(), Some("stage_z"));
        assert_eq!(pinned_z.source.generation_id(), Some(gen_z.as_str()));

        // Passing mismatched stage_id or artifact_generation_id to the vector builder
        // MUST reject with 409 Conflict instead of silently serving a different stage's vector.
        let mismatched_stage_query = crate::schemas::analysis_sessionless::RunScopedFieldQuery {
            stage_id: Some("stage_a".into()),
            artifact_generation_id: Some(gen_z.clone()),
            ..Default::default()
        };
        let stage_err = crate::router_v2::handlers::data::fields::build_run_scoped_field_vector_response_with_fallback_mesh_and_source(
            &pinned_z.source,
            run_id,
            "analysis:eigen:sample-0000:mode-0000",
            &mismatched_stage_query,
            &axum::http::HeaderMap::new(),
            None,
        )
        .expect_err("mismatched stage_id must fail closed");
        assert_eq!(stage_err.status, axum::http::StatusCode::CONFLICT);
        assert!(stage_err.message.contains("stale_stage_id"));

        let mismatched_gen_query = crate::schemas::analysis_sessionless::RunScopedFieldQuery {
            stage_id: Some("stage_z".into()),
            artifact_generation_id: Some(gen_a.clone()),
            ..Default::default()
        };
        let gen_err = crate::router_v2::handlers::data::fields::build_run_scoped_field_vector_response_with_fallback_mesh_and_source(
            &pinned_z.source,
            run_id,
            "analysis:eigen:sample-0000:mode-0000",
            &mismatched_gen_query,
            &axum::http::HeaderMap::new(),
            None,
        )
        .expect_err("mismatched artifact_generation_id must fail closed");
        assert_eq!(gen_err.status, axum::http::StatusCode::CONFLICT);
        assert!(gen_err.message.contains("stale_artifact_generation_id"));
    }

    #[tokio::test]
    async fn resolve_run_or_folder_modal_source_respects_project_id_scope_over_global_cas() {
        use crate::accepted_study_worker::recovered_modal_publication::{
            recover_modal_publication, tests::setup_failed_modal_attempt,
            RecoverModalPublicationRequest,
        };

        let fixture = setup_failed_modal_attempt(false);
        recover_modal_publication(
            &fixture.store,
            &fixture.run_id,
            &RecoverModalPublicationRequest {
                task_id: fixture.task_id.clone(),
                attempt_id: fixture.attempt_id.clone(),
                ownership_epoch: fixture.ownership_epoch,
                reason: "verify project_id isolation".into(),
            },
        )
        .expect("recover modal publication");
        std::fs::remove_dir_all(&fixture.attempt_dir).expect("delete attempt dir");

        let intent = fixture.store.read_run_intent(&fixture.run_id).unwrap().unwrap();
        let owner_project_id = intent
            .specification
            .get("snapshot")
            .and_then(|s| s.get("project_id"))
            .and_then(serde_json::Value::as_str)
            .expect("fixture run_intent has project_id")
            .to_string();

        // Create a distinct project-local saved run with the exact same run_id.
        let other_project_id = "project-local-override";
        let project_run_dir = fixture
            .store
            .root()
            .join("projects")
            .join(other_project_id)
            .join("runs")
            .join(&fixture.run_id);
        std::fs::create_dir_all(project_run_dir.join("eigen")).unwrap();
        std::fs::write(
            project_run_dir.join("eigen/spectrum.v2.json"),
            br#"{"schema_version":"eigen_spectrum.v2","samples":[]}"#,
        )
        .unwrap();

        let base_state = crate::router_v2::tests::test_app_state_with_live_session().await;
        let state = {
            let mut s = (*base_state).clone();
            s.submit_store_root = Some(fixture.store.root().to_path_buf());
            Arc::new(s)
        };

        // 1. Explicit project_id with its own saved run wins over global CAS.
        let project_source = resolve_run_or_folder_modal_source(
            &state,
            &fixture.run_id,
            None,
            Some(other_project_id),
        )
        .await
        .expect("project-local saved run must resolve");
        assert!(
            matches!(project_source, ModalArtifactSource::LocalDirectory { .. }),
            "project-local run must not be shadowed by global SessionStore CAS"
        );

        // 2. Unrelated project_id without a local run must NOT leak global CAS from another project.
        let leak_err = resolve_run_or_folder_modal_source(
            &state,
            &fixture.run_id,
            None,
            Some("project-unrelated-no-run"),
        )
        .await
        .expect_err("unrelated project_id must not read another project's CAS run");
        assert_eq!(leak_err.status, axum::http::StatusCode::NOT_FOUND);

        // 3. Matching owner project_id resolves global CAS cleanly.
        let owner_source = resolve_run_or_folder_modal_source(
            &state,
            &fixture.run_id,
            None,
            Some(&owner_project_id),
        )
        .await
        .expect("matching owner project_id must resolve global CAS");
        assert!(matches!(owner_source, ModalArtifactSource::CasManifest { .. }));
    }
}
