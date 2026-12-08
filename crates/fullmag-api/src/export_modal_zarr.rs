//! On-demand streaming CLI exporter producing self-contained `<stem>.zarr`
//! directories directly from `SessionStore` CAS without a running backend.

use crate::modal_cas_source::{
    resolve_cas_modal_dataset_for_run, validate_relative_member_path, ResolvedCasModalDataset,
};
use anyhow::{bail, Context, Result};
use fullmag_application::ModalEigenManifestV2;
use fullmag_session::repository_path::validate_store_id;
use fullmag_session::SessionStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

const EXPORT_ZATTRS_SCHEMA_V1: &str = "fullmag.modal_zarr_export.v1";
const EXPORT_MANIFEST_SCHEMA_V1: &str = "fullmag.modal_zarr_export_manifest.v1";
const STREAM_BUFFER_BYTES: usize = 64 * 1024;

/// Request parameters for exporting one modal run's CAS generation to `<stem>.zarr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportModalZarrRequest {
    pub store_root: PathBuf,
    pub run_id: String,
    pub output_dir: PathBuf,
    pub overwrite: bool,
}

/// Summary returned after an atomic, SHA-256-verified `<stem>.zarr` export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportModalZarrSummary {
    pub run_id: String,
    pub generation_id: String,
    pub is_recovered: bool,
    pub exported_files: usize,
    pub exported_bytes: u64,
    pub output_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExportModalZarrManifestFile {
    relative_path: String,
    source_member_path: String,
    sha256: String,
    byte_length: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExportModalZarrManifest {
    schema_version: &'static str,
    run_id: String,
    generation_id: String,
    is_recovered: bool,
    exported_files: usize,
    exported_bytes: u64,
    files: Vec<ExportModalZarrManifestFile>,
}

#[derive(Debug, Deserialize)]
struct LegacyV1CommitMember {
    byte_length: u64,
    sha256: String,
}

#[derive(Debug, Deserialize)]
struct LegacyV1CommitBody {
    members: BTreeMap<String, LegacyV1CommitMember>,
}

#[derive(Debug, Deserialize)]
struct LegacyV1Commit {
    content: LegacyV1CommitBody,
}

struct StagingDirGuard {
    path: Option<PathBuf>,
}

impl StagingDirGuard {
    fn new_in(parent: &Path) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".fullmag-modal-zarr-stage-")
            .tempdir_in(parent)
            .with_context(|| format!("create modal zarr staging directory in `{}`", parent.display()))?;
        Ok(Self {
            path: Some(dir.keep()),
        })
    }

    fn path(&self) -> &Path {
        self.path.as_deref().expect("staging directory still armed")
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_dir_all(path);
        }
    }
}

struct PlannedExportEntry {
    source_member_path: String,
    target_relative_path: String,
}

struct ValidatedOutputPath {
    parent_dir: PathBuf,
    file_name: OsString,
    normalized_output: PathBuf,
}

fn validate_run_id(run_id: &str) -> Result<()> {
    if matches!(run_id, "current" | "run:current") || run_id.ends_with(":current") {
        bail!("modal zarr export requires a concrete immutable run_id, got `{run_id}`");
    }
    validate_store_id(run_id).with_context(|| format!("invalid modal zarr export run_id `{run_id}`"))?;
    Ok(())
}

fn validate_and_normalize_output_dir(output_dir: &Path) -> Result<ValidatedOutputPath> {
    if output_dir.as_os_str().is_empty() {
        bail!("modal zarr export --output path must not be empty");
    }
    let raw = output_dir.to_string_lossy();
    if raw.contains('\0') {
        bail!("modal zarr export --output path must not contain NUL bytes");
    }
    if raw == "."
        || raw == ".."
        || raw.ends_with("/.")
        || raw.ends_with("/..")
        || raw.ends_with("\\.")
        || raw.ends_with("\\..")
    {
        bail!(
            "modal zarr export --output path `{}` must end in a normal directory name",
            output_dir.display()
        );
    }
    let mut components = output_dir.components();
    let Some(Component::Normal(file_name)) = components.next_back() else {
        bail!(
            "modal zarr export --output path `{}` must have a normal final path component",
            output_dir.display()
        );
    };
    let parent_dir = match output_dir.parent() {
        Some(parent) if parent.as_os_str().is_empty() => PathBuf::from("."),
        Some(parent) => parent.to_path_buf(),
        None => bail!(
            "modal zarr export --output path `{}` has no parent directory",
            output_dir.display()
        ),
    };
    let normalized_output = parent_dir.join(file_name);
    Ok(ValidatedOutputPath {
        parent_dir,
        file_name: file_name.to_os_string(),
        normalized_output,
    })
}

fn ensure_destination_allowed(path: &Path, overwrite: bool) -> Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!(
                    "refusing modal zarr export onto symlink destination `{}`",
                    path.display()
                );
            }
            if !overwrite {
                bail!(
                    "modal zarr export destination `{}` already exists (pass --overwrite to replace)",
                    path.display()
                );
            }
            Ok(Some(meta))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| {
            format!(
                "inspecting modal zarr export destination `{}`",
                path.display()
            )
        }),
    }
}

fn validate_member_path(path: &str) -> Result<&str> {
    validate_relative_member_path(path).map_err(|error| anyhow::anyhow!("{}", error.message))
}

fn collect_json_member_refs(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, val) in map {
                if matches!(
                    key.as_str(),
                    "artifact_path"
                        | "compatibility_binary_payload_path"
                        | "payload_path"
                        | "vector_path"
                        | "mesh_path"
                        | "zarr_chunk_path"
                ) {
                    if let Some(rel) = val.as_str() {
                        if validate_member_path(rel).is_ok() {
                            out.insert(rel.to_string());
                        }
                    }
                }
                collect_json_member_refs(val, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_member_refs(item, out);
            }
        }
        _ => {}
    }
}

fn is_metadata_reference_source(path: &str) -> bool {
    if matches!(
        path,
        "metadata.json"
            | "frequency_domain/manifest.v1.json"
            | "eigen/spectrum.v2.json"
            | "eigen/spectrum.v3.json"
    ) {
        return true;
    }
    if let Some(rest) = path.strip_prefix("eigen/modes/") {
        if let Some((sample_seg, mode_seg)) = rest.split_once('/') {
            return !mode_seg.contains('/')
                && sample_seg.starts_with("sample_")
                && mode_seg.starts_with("mode_")
                && mode_seg.ends_with(".json");
        }
    }
    false
}

fn is_legacy_bloat_member(source_path: &str) -> bool {
    if let Some(rest) = source_path.strip_prefix("eigen/modes/") {
        if !rest.contains('/') && rest.starts_with("mode_") && rest.ends_with(".json") {
            return true;
        }
    }
    if source_path.starts_with("eigen/mode_fields/") && source_path.ends_with("/vector.bin") {
        return true;
    }
    false
}

fn map_generation_member_path(
    source_path: &str,
    referenced_paths: &BTreeSet<String>,
) -> Result<Option<String>> {
    validate_member_path(source_path)?;
    if referenced_paths.contains(source_path) {
        return Ok(Some(source_path.to_string()));
    }
    if is_legacy_bloat_member(source_path) {
        return Ok(None);
    }
    if source_path == "metadata.json"
        || source_path.starts_with("mesh/")
        || source_path.starts_with("material-fields/")
        || source_path.starts_with("frequency_domain/")
        || source_path.starts_with("eigen/")
    {
        return Ok(Some(source_path.to_string()));
    }
    Ok(None)
}

fn plan_export_entries<'a>(
    source_paths: impl IntoIterator<Item = &'a str>,
    referenced_paths: &BTreeSet<String>,
) -> Result<Vec<PlannedExportEntry>> {
    let mut planned = Vec::new();
    let mut seen_targets_exact = BTreeSet::new();
    let mut seen_targets_folded = BTreeSet::new();
    for source_path in source_paths {
        validate_member_path(source_path)?;
        let Some(target_relative_path) =
            map_generation_member_path(source_path, referenced_paths)?
        else {
            continue;
        };
        validate_member_path(&target_relative_path)?;
        if matches!(
            target_relative_path.as_str(),
            ".zgroup" | ".zattrs" | "export_manifest.v1.json"
        ) {
            bail!("exported member path `{target_relative_path}` collides with reserved export file");
        }
        if !seen_targets_exact.insert(target_relative_path.clone())
            || !seen_targets_folded.insert(target_relative_path.to_ascii_lowercase())
        {
            bail!("duplicate modal zarr export target path `{target_relative_path}`");
        }
        planned.push(PlannedExportEntry {
            source_member_path: source_path.to_string(),
            target_relative_path,
        });
    }
    planned.sort_by(|a, b| a.target_relative_path.cmp(&b.target_relative_path));
    Ok(planned)
}

fn write_staged_file_with<F>(staging_root: &Path, relative_path: &str, write_fn: F) -> Result<()>
where
    F: FnOnce(&mut BufWriter<fs::File>) -> Result<()>,
{
    validate_member_path(relative_path)?;
    let dest = staging_root.join(relative_path);
    let parent = dest
        .parent()
        .context("staged export file path missing parent")?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create staged export directory `{}`", parent.display()))?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .with_context(|| format!("create staged export file `{}`", dest.display()))?;
    let mut writer = BufWriter::with_capacity(STREAM_BUFFER_BYTES, file);
    write_fn(&mut writer)?;
    writer
        .flush()
        .with_context(|| format!("flush staged export file `{}`", dest.display()))?;
    Ok(())
}

fn write_staged_bytes_create_new(
    staging_root: &Path,
    relative_path: &str,
    bytes: &[u8],
) -> Result<()> {
    write_staged_file_with(staging_root, relative_path, |writer| {
        writer
            .write_all(bytes)
            .with_context(|| format!("write staged export file `{relative_path}`"))
    })
}

fn write_staged_bytes_if_absent(
    staging_root: &Path,
    relative_path: &str,
    bytes: &[u8],
) -> Result<()> {
    validate_member_path(relative_path)?;
    let dest = staging_root.join(relative_path);
    if fs::symlink_metadata(&dest).is_ok() {
        return Ok(());
    }
    write_staged_bytes_create_new(staging_root, relative_path, bytes)
}

fn ensure_zarr_group_hierarchy(
    staging_root: &Path,
    exported_targets: &BTreeSet<String>,
    store_prefix: &str,
) -> Result<()> {
    let zgroup_bytes = serde_json::to_vec_pretty(&serde_json::json!({ "zarr_format": 2 }))?;
    let prefix_slash = format!("{store_prefix}/");
    let store_zgroup = format!("{store_prefix}/.zgroup");
    if !exported_targets.contains(&store_zgroup) {
        write_staged_bytes_if_absent(staging_root, &store_zgroup, &zgroup_bytes)?;
    }

    for rel in exported_targets {
        if !rel.starts_with(&prefix_slash) || !rel.ends_with("/.zarray") {
            continue;
        }
        let Some(array_dir) = rel.strip_suffix("/.zarray") else {
            continue;
        };
        let mut cursor = Path::new(array_dir).parent();
        while let Some(dir) = cursor {
            let dir_str = dir.to_string_lossy();
            if dir_str == store_prefix || !dir_str.starts_with(&prefix_slash) {
                break;
            }
            let zgroup_rel = format!("{dir_str}/.zgroup");
            if !exported_targets.contains(&zgroup_rel) {
                write_staged_bytes_if_absent(staging_root, &zgroup_rel, &zgroup_bytes)?;
            }
            cursor = dir.parent();
        }
    }
    Ok(())
}

fn collect_cas_manifest_referenced_paths(
    store: &SessionStore,
    manifest: &ModalEigenManifestV2,
) -> BTreeSet<String> {
    let mut refs = BTreeSet::new();
    for (path, member) in &manifest.members {
        if !is_metadata_reference_source(path)
            || member.byte_length > crate::modal_cas_source::MAX_MODAL_MANIFEST_CONTROL_BYTES
        {
            continue;
        }
        let mut bytes = Vec::new();
        if store
            .cas()
            .copy_verified_to_writer(&member.object_ref, member.byte_length, &mut bytes)
            .is_ok()
        {
            if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                collect_json_member_refs(&value, &mut refs);
            }
        }
    }
    refs
}

fn export_cas_manifest_v2_members(
    staging_root: &Path,
    store: &SessionStore,
    manifest: &ModalEigenManifestV2,
) -> Result<(Vec<ExportModalZarrManifestFile>, u64)> {
    let referenced_paths = collect_cas_manifest_referenced_paths(store, manifest);
    let planned = plan_export_entries(
        manifest.members.keys().map(String::as_str),
        &referenced_paths,
    )?;
    let mut files = Vec::with_capacity(planned.len());
    let mut exported_bytes = 0_u64;

    for entry in planned {
        let member = manifest
            .members
            .get(&entry.source_member_path)
            .with_context(|| format!("missing manifest member `{}`", entry.source_member_path))?;
        write_staged_file_with(staging_root, &entry.target_relative_path, |writer| {
            store
                .cas()
                .copy_verified_to_writer(&member.object_ref, member.byte_length, writer)
                .with_context(|| {
                    format!(
                        "stream CAS object `{}` for `{}`",
                        member.object_ref, entry.source_member_path
                    )
                })
        })?;
        exported_bytes = exported_bytes
            .checked_add(member.byte_length)
            .context("exported_bytes overflow")?;
        files.push(ExportModalZarrManifestFile {
            relative_path: entry.target_relative_path,
            source_member_path: entry.source_member_path,
            sha256: member.object_ref.clone(),
            byte_length: member.byte_length,
        });
    }

    Ok((files, exported_bytes))
}

fn hex_encode_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn export_legacy_v1_bundle_members(
    staging_root: &Path,
    bundle: &fullmag_application::ModalEigenBundle,
) -> Result<(Vec<ExportModalZarrManifestFile>, u64)> {
    let commit: LegacyV1Commit = serde_json::from_slice(&bundle.commit_bytes)
        .context("parse legacy modal bundle commit JSON")?;
    let mut referenced_paths = BTreeSet::new();
    for (path, payload) in &bundle.payloads {
        if !is_metadata_reference_source(path)
            || (payload.len() as u64)
                > crate::modal_cas_source::MAX_MODAL_MANIFEST_CONTROL_BYTES
        {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(payload) {
            collect_json_member_refs(&value, &mut referenced_paths);
        }
    }
    let planned = plan_export_entries(
        bundle.payloads.keys().map(String::as_str),
        &referenced_paths,
    )?;
    let mut files = Vec::with_capacity(planned.len());
    let mut exported_bytes = 0_u64;

    for entry in planned {
        let payload = bundle
            .payloads
            .get(&entry.source_member_path)
            .with_context(|| format!("missing legacy v1 payload `{}`", entry.source_member_path))?;
        let expected = commit
            .content
            .members
            .get(&entry.source_member_path)
            .with_context(|| {
                format!(
                    "legacy v1 commit missing member `{}`",
                    entry.source_member_path
                )
            })?;
        let payload_len = u64::try_from(payload.len())?;
        if payload_len != expected.byte_length {
            bail!(
                "legacy v1 member `{}` length {payload_len} differs from commit length {}",
                entry.source_member_path,
                expected.byte_length
            );
        }
        let expected_hex = expected
            .sha256
            .strip_prefix("sha256:")
            .context("legacy v1 commit member sha256 missing `sha256:` prefix")?;

        let mut actual_hex = String::new();
        write_staged_file_with(staging_root, &entry.target_relative_path, |writer| {
            let mut hasher = Sha256::new();
            for chunk in payload.chunks(STREAM_BUFFER_BYTES) {
                hasher.update(chunk);
                writer.write_all(chunk)?;
            }
            actual_hex = hex_encode_lower(&hasher.finalize());
            Ok(())
        })?;
        if actual_hex != expected_hex {
            bail!(
                "legacy v1 member `{}` SHA-256 mismatch: expected {expected_hex}, got {actual_hex}",
                entry.source_member_path
            );
        }
        exported_bytes = exported_bytes
            .checked_add(payload_len)
            .context("exported_bytes overflow")?;
        files.push(ExportModalZarrManifestFile {
            relative_path: entry.target_relative_path,
            source_member_path: entry.source_member_path,
            sha256: actual_hex,
            byte_length: payload_len,
        });
    }

    Ok((files, exported_bytes))
}

fn commit_staged_export(
    staging: &mut StagingDirGuard,
    canonical_parent: &Path,
    file_name: &std::ffi::OsStr,
    overwrite: bool,
) -> Result<()> {
    commit_staged_export_with_renamer(staging, canonical_parent, file_name, overwrite, |from, to| {
        fs::rename(from, to)
    })
}

fn commit_staged_export_with_renamer<F>(
    staging: &mut StagingDirGuard,
    canonical_parent: &Path,
    file_name: &std::ffi::OsStr,
    overwrite: bool,
    mut rename_fn: F,
) -> Result<()>
where
    F: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    let canonical_target = canonical_parent.join(file_name);
    let existing_meta = ensure_destination_allowed(&canonical_target, overwrite)?;
    let staging_path = staging.path().to_path_buf();

    if existing_meta.is_some() {
        let backup_container = tempfile::Builder::new()
            .prefix(".fullmag-modal-zarr-backup-")
            .tempdir_in(canonical_parent)
            .with_context(|| {
                format!(
                    "create temporary sibling backup directory in `{}`",
                    canonical_parent.display()
                )
            })?;
        let backup_target = backup_container.path().join("previous");
        rename_fn(&canonical_target, &backup_target).with_context(|| {
            format!(
                "move existing modal zarr destination `{}` to backup `{}`",
                canonical_target.display(),
                backup_target.display()
            )
        })?;
        if let Err(err) = rename_fn(&staging_path, &canonical_target) {
            if let Err(restore_err) = rename_fn(&backup_target, &canonical_target) {
                let preserved_container = backup_container.keep();
                let preserved_backup = preserved_container.join("previous");
                return Err(err).with_context(|| {
                    format!(
                        "commit staged modal zarr export `{}` to `{}` failed AND restoring previous export failed ({restore_err}); previous export preserved at `{}`",
                        staging_path.display(),
                        canonical_target.display(),
                        preserved_backup.display()
                    )
                });
            }
            return Err(err).with_context(|| {
                format!(
                    "commit staged modal zarr export `{}` to `{}` (previous export restored)",
                    staging_path.display(),
                    canonical_target.display()
                )
            });
        }
        staging.disarm();
        backup_container.close().with_context(|| {
            format!(
                "remove replaced modal zarr backup for `{}`",
                canonical_target.display()
            )
        })?;
    } else {
        rename_fn(&staging_path, &canonical_target).with_context(|| {
            format!(
                "commit staged modal zarr export `{}` to `{}`",
                staging_path.display(),
                canonical_target.display()
            )
        })?;
        staging.disarm();
    }
    Ok(())
}

fn resolve_canonical_prefix_path(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .context("resolve current working directory for modal zarr export path")?
            .join(path)
    };
    let mut existing = absolute.as_path();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            break;
        };
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            break;
        };
        existing = parent;
    }
    let mut resolved = if existing.exists() {
        fs::canonicalize(existing).with_context(|| {
            format!(
                "canonicalize existing prefix `{}` of modal zarr destination `{}`",
                existing.display(),
                path.display()
            )
        })?
    } else {
        existing.to_path_buf()
    };
    for part in tail.into_iter().rev() {
        resolved.push(part);
    }
    Ok(resolved)
}

fn ensure_export_target_disjoint_from_store_root(
    target: &Path,
    canonical_store_root: &Path,
) -> Result<()> {
    let mut candidates = vec![resolve_canonical_prefix_path(target)?];
    if target.exists() {
        if let Ok(canonical_existing) = fs::canonicalize(target) {
            if !candidates.contains(&canonical_existing) {
                candidates.push(canonical_existing);
            }
        }
    }
    for candidate in candidates {
        if candidate == canonical_store_root {
            bail!(
                "refusing to export modal zarr onto session store root `{}`",
                canonical_store_root.display()
            );
        }
        if canonical_store_root.starts_with(&candidate) {
            bail!(
                "refusing to export modal zarr onto ancestor `{}` of session store root `{}`",
                candidate.display(),
                canonical_store_root.display()
            );
        }
        if candidate.starts_with(canonical_store_root) {
            bail!(
                "refusing to export modal zarr inside session store root `{}` (`{}`)",
                canonical_store_root.display(),
                candidate.display()
            );
        }
    }
    Ok(())
}

/// Stream a verified modal generation (`v2` accepted, `v1` legacy accepted, or
/// recovered `SolutionSet`) from CAS into a self-contained `<stem>.zarr` directory.
pub fn export_modal_zarr(request: &ExportModalZarrRequest) -> Result<ExportModalZarrSummary> {
    validate_run_id(&request.run_id)?;
    let validated_out = validate_and_normalize_output_dir(&request.output_dir)?;
    ensure_destination_allowed(&validated_out.normalized_output, request.overwrite)?;

    let store = Arc::new(
        SessionStore::open_existing(&request.store_root).with_context(|| {
            format!(
                "open session store `{}`",
                request.store_root.display()
            )
        })?,
    );
    let canonical_store_root = fs::canonicalize(store.root()).with_context(|| {
        format!(
            "canonicalize session store root `{}`",
            store.root().display()
        )
    })?;
    ensure_export_target_disjoint_from_store_root(
        &validated_out.normalized_output,
        &canonical_store_root,
    )?;
    let dataset = resolve_cas_modal_dataset_for_run(&store, &request.run_id)
        .map_err(|error| anyhow::anyhow!("{}", error.message))?
        .with_context(|| {
            format!(
                "no accepted or recovered modal generation found in CAS for run `{}`",
                request.run_id
            )
        })?;

    fs::create_dir_all(&validated_out.parent_dir).with_context(|| {
        format!(
            "create parent directory `{}` for modal zarr export",
            validated_out.parent_dir.display()
        )
    })?;
    let canonical_parent = fs::canonicalize(&validated_out.parent_dir).with_context(|| {
        format!(
            "canonicalize parent directory `{}`",
            validated_out.parent_dir.display()
        )
    })?;
    let canonical_target = canonical_parent.join(&validated_out.file_name);
    ensure_export_target_disjoint_from_store_root(&canonical_target, &canonical_store_root)?;
    ensure_destination_allowed(&canonical_target, request.overwrite)?;

    let mut staging = StagingDirGuard::new_in(&canonical_parent)?;
    let (generation_id, is_recovered, mut files, exported_bytes) = match dataset {
        ResolvedCasModalDataset::ManifestV2(resolved) => {
            let (files, exported_bytes) =
                export_cas_manifest_v2_members(staging.path(), &resolved.store, &resolved.manifest)?;
            (
                resolved.manifest.generation_id.clone(),
                resolved.is_recovered,
                files,
                exported_bytes,
            )
        }
        ResolvedCasModalDataset::LegacyV1Bundle(resolved) => {
            let (files, exported_bytes) =
                export_legacy_v1_bundle_members(staging.path(), &resolved.bundle)?;
            (resolved.bundle.generation_id, false, files, exported_bytes)
        }
    };

    files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    let exported_paths: BTreeSet<String> = files.iter().map(|f| f.relative_path.clone()).collect();
    let has_mode_fields = exported_paths
        .iter()
        .any(|path| path.starts_with("eigen/mode_fields.zarr/"));
    let has_coefficients = exported_paths
        .iter()
        .any(|path| path.starts_with("eigen/coefficients.zarr/"));
    let zgroup_bytes = serde_json::to_vec_pretty(&serde_json::json!({ "zarr_format": 2 }))?;
    if has_mode_fields || has_coefficients {
        write_staged_bytes_if_absent(staging.path(), "eigen/.zgroup", &zgroup_bytes)?;
    }
    if has_mode_fields {
        ensure_zarr_group_hierarchy(staging.path(), &exported_paths, "eigen/mode_fields.zarr")?;
    }
    if has_coefficients {
        ensure_zarr_group_hierarchy(staging.path(), &exported_paths, "eigen/coefficients.zarr")?;
    }

    write_staged_bytes_create_new(staging.path(), ".zgroup", &zgroup_bytes)?;

    let zattrs_bytes = serde_json::to_vec_pretty(&serde_json::json!({
        "schema_version": EXPORT_ZATTRS_SCHEMA_V1,
        "run_id": request.run_id,
        "generation_id": generation_id,
        "is_recovered": is_recovered,
        "mode_fields_store": has_mode_fields.then_some("eigen/mode_fields.zarr"),
        "coefficients_store": has_coefficients.then_some("eigen/coefficients.zarr"),
        "spectrum_path": exported_paths
            .contains("eigen/spectrum.v2.json")
            .then_some("eigen/spectrum.v2.json"),
        "fourier_spectrum_path": exported_paths
            .contains("eigen/fourier_spectrum.v1.json")
            .then_some("eigen/fourier_spectrum.v1.json"),
        "solver_diagnostics_path": exported_paths
            .contains("eigen/diagnostics/solver.v1.json")
            .then_some("eigen/diagnostics/solver.v1.json"),
        "frequency_domain_manifest_path": exported_paths
            .contains("frequency_domain/manifest.v1.json")
            .then_some("frequency_domain/manifest.v1.json"),
        "mesh_metadata_path": exported_paths
            .contains("metadata.json")
            .then_some("metadata.json"),
        "export_manifest_path": "export_manifest.v1.json",
    }))?;
    write_staged_bytes_create_new(staging.path(), ".zattrs", &zattrs_bytes)?;

    let exported_files = files.len();
    let export_manifest = ExportModalZarrManifest {
        schema_version: EXPORT_MANIFEST_SCHEMA_V1,
        run_id: request.run_id.clone(),
        generation_id: generation_id.clone(),
        is_recovered,
        exported_files,
        exported_bytes,
        files,
    };
    let export_manifest_bytes = serde_json::to_vec_pretty(&export_manifest)?;
    write_staged_bytes_create_new(
        staging.path(),
        "export_manifest.v1.json",
        &export_manifest_bytes,
    )?;

    commit_staged_export(
        &mut staging,
        &canonical_parent,
        &validated_out.file_name,
        request.overwrite,
    )?;

    Ok(ExportModalZarrSummary {
        run_id: request.run_id.clone(),
        generation_id,
        is_recovered,
        exported_files,
        exported_bytes,
        output_dir: validated_out.normalized_output,
    })
}

pub(crate) fn parse_cli_args<I>(args: I) -> Result<ExportModalZarrRequest>
where
    I: IntoIterator<Item = OsString>,
{
    let mut store_root: Option<PathBuf> = None;
    let mut run_id: Option<String> = None;
    let mut output_dir: Option<PathBuf> = None;
    let mut overwrite = false;
    let mut iter = args.into_iter();

    while let Some(arg) = iter.next() {
        let flag = arg
            .into_string()
            .map_err(|_| anyhow::anyhow!("modal zarr export CLI option must be valid UTF-8"))?;
        match flag.as_str() {
            "--overwrite" => {
                if overwrite {
                    bail!("duplicate modal zarr export CLI option: --overwrite");
                }
                overwrite = true;
            }
            "--store-root" => {
                if store_root.is_some() {
                    bail!("duplicate modal zarr export CLI option: --store-root");
                }
                let value = iter
                    .next()
                    .context("modal zarr export option `--store-root` requires a value")?;
                store_root = Some(PathBuf::from(value));
            }
            "--run-id" => {
                if run_id.is_some() {
                    bail!("duplicate modal zarr export CLI option: --run-id");
                }
                let value = iter
                    .next()
                    .context("modal zarr export option `--run-id` requires a value")?
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("modal zarr export --run-id must be valid UTF-8"))?;
                run_id = Some(value);
            }
            "--output" => {
                if output_dir.is_some() {
                    bail!("duplicate modal zarr export CLI option: --output");
                }
                let value = iter
                    .next()
                    .context("modal zarr export option `--output` requires a value")?;
                output_dir = Some(PathBuf::from(value));
            }
            _ => bail!("unknown modal zarr export CLI option: {flag}"),
        }
    }

    Ok(ExportModalZarrRequest {
        store_root: store_root.context("modal zarr export requires --store-root")?,
        run_id: run_id.context("modal zarr export requires --run-id")?,
        output_dir: output_dir.context("modal zarr export requires --output")?,
        overwrite,
    })
}

pub(crate) fn run_cli_from_args<I>(args: I) -> Result<()>
where
    I: IntoIterator<Item = OsString>,
{
    let request = parse_cli_args(args)?;
    let summary = export_modal_zarr(&request)?;
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accepted_study_worker::recovered_modal_publication::{
        recover_modal_publication, tests::setup_failed_modal_attempt,
        RecoverModalPublicationRequest,
    };
    use fullmag_application::{
        encode_modal_eigen_bundle, ModalEigenManifestMember, ModalEigenManifestOwner,
        ModalEigenManifestV2, MODAL_EIGEN_BUNDLE_CODEC_ID, MODAL_EIGEN_BUNDLE_CODEC_VERSION,
        MODAL_EIGEN_BUNDLE_MAX_BYTES, MODAL_EIGEN_MANIFEST_CODEC_ID,
        MODAL_EIGEN_MANIFEST_CODEC_VERSION, MODAL_EIGEN_MANIFEST_SCHEMA_V2,
        MODAL_EIGEN_OUTPUT_PORT,
    };
    use fullmag_runner::artifact_generation::{self, PublicationOwner};
    use fullmag_session::frequency_domain_artifact_generation::GENERATION_DIRECTORY;
    use fullmag_session::{
        hex_sha256, FmsArtifactCatalog, FmsArtifactCatalogEntry, FmsArtifactStatus,
        FmsStudyArtifactOutput, FmsStudyOutputManifest, FmsStudyOutputManifestEntry,
        FmsTaskLifecycle, SessionStore, FMS_ARTIFACT_CATALOG_SCHEMA,
        FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1,
    };
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::Path;

    fn zgroup_bytes() -> Vec<u8> {
        serde_json::to_vec(&json!({ "zarr_format": 2 })).unwrap()
    }

    fn f64_le_bytes(values: &[f64]) -> Vec<u8> {
        let mut out = Vec::with_capacity(values.len() * std::mem::size_of::<f64>());
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    fn zarray_bytes(shape: &[usize]) -> Vec<u8> {
        let chunks: Vec<usize> = shape.iter().map(|dim| (*dim).max(1)).collect();
        serde_json::to_vec(&json!({
            "zarr_format": 2,
            "shape": shape,
            "chunks": chunks,
            "dtype": "<f8",
            "compressor": Value::Null,
            "fill_value": 0.0,
            "order": "C",
            "filters": Value::Null,
            "dimension_separator": ".",
        }))
        .unwrap()
    }

    fn build_scientific_v2_generation_files(
        session_id: &str,
        run_id: &str,
        step_id: &str,
        runtime_id: &str,
        device: &str,
        mesh_topology_sha256: &str,
        relax_handoff_sha256: &str,
        with_coefficients: bool,
    ) -> (Vec<(String, Vec<u8>)>, Vec<u8>, Vec<u8>) {
        let field_chunk = f64_le_bytes(&[
            1.0, 0.1, 2.0, -0.2, 3.0, 0.3, // node 0 xyz complex
            4.0, -0.4, 5.0, 0.5, 6.0, -0.6, // node 1 xyz complex
        ]);
        let mass_chunk = f64_le_bytes(&[1.25e-24, 2.5e-24]);
        let q_chunk = f64_le_bytes(&[0.5, 0.25, -0.75, 0.125]);
        let phi_chunk = f64_le_bytes(&[0.1, -0.2]);

        let manifest_v1 = serde_json::to_vec(&json!({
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
            "resolved_execution": { "device": device },
        }))
        .unwrap();
        let solver_diag = serde_json::to_vec(&json!({
            "schema_version": "eigen_solver_diagnostics.v1",
            "converged": true,
            "accepted_mode_count": 1,
            "source_mesh_topology_sha256": mesh_topology_sha256,
            "relax_to_eigen_handoff_sha256": relax_handoff_sha256,
        }))
        .unwrap();
        let spectrum = serde_json::to_vec(&json!({
            "schema_version": "eigen_spectrum.v2",
            "samples": [{
                "sample_index": 0,
                "k_vector": [0.0, 0.0, 0.0],
                "modes": [{
                    "mode_index": 0,
                    "frequency_hz": 1.25e9,
                    "residual_relative_l2": 1.0e-11
                }]
            }]
        }))
        .unwrap();
        let fourier = serde_json::to_vec(&json!({
            "schema_version": "eigen_fourier_spectrum.v1",
            "samples": [],
            "bins": []
        }))
        .unwrap();
        let compact_mode_meta = serde_json::to_vec(&json!({
            "schema_version": "eigen_mode.v2",
            "sample_index": 0,
            "raw_mode_index": 0,
            "frequency_hz": 1.25e9,
            "zarr_chunk_path": "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0",
            "coefficients": if with_coefficients {
                json!({
                    "storage_format": "zarr",
                    "mass_weights_zarr_chunk_path": "eigen/coefficients.zarr/basis/mass_weights/0",
                    "q_complex_zarr_chunk_path": "eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0",
                    "phi_reduced_complex_zarr_chunk_path": "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0",
                })
            } else {
                Value::Null
            },
        }))
        .unwrap();
        let mesh_metadata = serde_json::to_vec(&json!({
            "schema_version": "fem_metadata.v1",
            "mesh_topology_sha256": mesh_topology_sha256,
            "node_count": 2,
        }))
        .unwrap();
        let physical_potential_v2 = serde_json::to_vec(&json!({
            "schema_version": "eigen_physical_potential.v2",
            "potential_full": {
                "storage": "open_k0_identity_map",
                "zarr_chunk_path": "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0",
            },
            "demag_field": {
                "storage": "on_demand_p1_gradient",
            },
        }))
        .unwrap();

        let mut files = vec![
            ("metadata.json".into(), mesh_metadata),
            ("frequency_domain/manifest.v1.json".into(), manifest_v1),
            ("eigen/diagnostics/solver.v1.json".into(), solver_diag),
            ("eigen/spectrum.v2.json".into(), spectrum),
            ("eigen/fourier_spectrum.v1.json".into(), fourier),
            (
                "eigen/modes/sample_0000/mode_0000.json".into(),
                compact_mode_meta,
            ),
            (
                "eigen/mode_fields/sample_0000/mode_0000/physical_potential.v2.json".into(),
                physical_potential_v2,
            ),
            ("eigen/mode_fields.zarr/.zgroup".into(), zgroup_bytes()),
            (
                "eigen/mode_fields.zarr/.zattrs".into(),
                serde_json::to_vec(&json!({ "schema_version": 1 })).unwrap(),
            ),
            (
                "eigen/mode_fields.zarr/sample_0000/.zgroup".into(),
                zgroup_bytes(),
            ),
            (
                "eigen/mode_fields.zarr/sample_0000/mode_0000/.zgroup".into(),
                zgroup_bytes(),
            ),
            (
                "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/.zarray".into(),
                zarray_bytes(&[2, 3, 2]),
            ),
            (
                "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/.zattrs".into(),
                serde_json::to_vec(&json!({ "quantity_id": "delta_m" })).unwrap(),
            ),
            (
                "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0".into(),
                field_chunk.clone(),
            ),
            // Legacy bloat that must NEVER be exported into <stem>.zarr:
            (
                "eigen/modes/mode_0000.json".into(),
                br#"{"legacy":"bloated"}"#.to_vec(),
            ),
            (
                "eigen/mode_fields/sample_0000/mode_0000/vector.bin".into(),
                field_chunk.clone(),
            ),
        ];

        if with_coefficients {
            files.extend([
                ("eigen/coefficients.zarr/.zgroup".into(), zgroup_bytes()),
                (
                    "eigen/coefficients.zarr/basis/.zgroup".into(),
                    zgroup_bytes(),
                ),
                (
                    "eigen/coefficients.zarr/basis/mass_weights/.zarray".into(),
                    zarray_bytes(&[2]),
                ),
                (
                    "eigen/coefficients.zarr/basis/mass_weights/0".into(),
                    mass_chunk,
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/.zgroup".into(),
                    zgroup_bytes(),
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/mode_0000/.zgroup".into(),
                    zgroup_bytes(),
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/.zarray".into(),
                    zarray_bytes(&[2, 2]),
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0".into(),
                    q_chunk.clone(),
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/.zarray"
                        .into(),
                    zarray_bytes(&[1, 2]),
                ),
                (
                    "eigen/coefficients.zarr/sample_0000/mode_0000/phi_reduced_complex/0.0".into(),
                    phi_chunk,
                ),
            ]);
        }

        (files, field_chunk, q_chunk)
    }

    fn publish_accepted_v2_run(
        store: &SessionStore,
        session_id: &str,
        run_id: &str,
        task_id: &str,
        step_id: &str,
        attempt_id: &str,
        ownership_epoch: u64,
        files: &[(String, Vec<u8>)],
    ) -> String {
        let runtime_id = format!("runtime:modal:{attempt_id}:epoch-{ownership_epoch}");
        let tmp_gen = tempfile::tempdir().unwrap();
        let commit = artifact_generation::publish_immutable(
            tmp_gen.path(),
            Some(PublicationOwner {
                run_id: run_id.into(),
                stage_id: step_id.into(),
                stage_kind: "eigenmodes".into(),
            }),
            files.to_vec(),
        )
        .unwrap();

        let mut members = BTreeMap::new();
        let mut unique = BTreeMap::new();
        let mut logical_bytes = 0_u64;
        for (rel, bytes) in files {
            let object_ref = store.cas().put(bytes).unwrap();
            let byte_length = bytes.len() as u64;
            logical_bytes += byte_length;
            unique.insert(object_ref.clone(), byte_length);
            members.insert(
                rel.clone(),
                ModalEigenManifestMember {
                    object_ref,
                    byte_length,
                },
            );
        }
        let unique_cas_bytes: u64 = unique.values().sum();
        let manifest = ModalEigenManifestV2 {
            schema_version: MODAL_EIGEN_MANIFEST_SCHEMA_V2.into(),
            generation_id: commit.generation_id.clone(),
            commit: serde_json::to_value(&commit).unwrap(),
            owner: ModalEigenManifestOwner {
                session_id: session_id.into(),
                run_id: run_id.into(),
                step_id: step_id.into(),
                stage_kind: "eigenmodes".into(),
                task_id: task_id.into(),
                attempt_id: attempt_id.into(),
                ownership_epoch,
                runtime_id,
            },
            logical_bytes,
            unique_cas_bytes,
            member_count: members.len(),
            members,
            recovery: None,
        };
        let manifest_bytes = fullmag_application::encode_modal_eigen_manifest_v2(&manifest).unwrap();
        let manifest_ref = store.cas().put(&manifest_bytes).unwrap();

        let output_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: run_id.into(),
            task_id: task_id.into(),
            step_id: step_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch,
            accepted_state_ref: None,
            observation_source: None,
            outputs: vec![FmsStudyOutputManifestEntry {
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
                data_kind: "artifact".into(),
                codec_id: MODAL_EIGEN_MANIFEST_CODEC_ID.into(),
                codec_version: MODAL_EIGEN_MANIFEST_CODEC_VERSION.into(),
                artifact_id: "modal-v2-artifact".into(),
                object_ref: manifest_ref.clone(),
                content_sha256: manifest_ref.clone(),
            }],
        };
        let out_manifest_bytes = serde_json::to_vec(&output_manifest).unwrap();
        let out_manifest_ref = store.cas().put(&out_manifest_bytes).unwrap();

        let mut run_cat = store.read_run_catalog(run_id).unwrap().unwrap();
        run_cat.revision += 1;
        run_cat.tasks[1].lifecycle = FmsTaskLifecycle::Succeeded;
        run_cat.tasks[1].artifact_ids = vec![
            "modal-v2-artifact".into(),
            "modal-v2-manifest".into(),
        ];
        store.commit_run_catalog(&run_cat).unwrap();

        let mut art_cat = store
            .read_artifact_catalog(run_id)
            .unwrap()
            .unwrap_or(FmsArtifactCatalog {
                schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
                run_id: run_id.into(),
                revision: 1,
                updated_at: chrono::Utc::now(),
                entries: vec![],
            });
        art_cat.revision += 1;
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v2-artifact".into(),
            task_id: task_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch,
            logical_path: "modal_v2.json".into(),
            artifact_type: "artifact".into(),
            content_sha256: manifest_ref.clone(),
            object_ref: Some(manifest_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: Some(FmsStudyArtifactOutput {
                step_id: step_id.into(),
                port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                case_id: "default".into(),
            }),
        });
        art_cat.entries.push(FmsArtifactCatalogEntry {
            artifact_id: "modal-v2-manifest".into(),
            task_id: task_id.into(),
            attempt_id: attempt_id.into(),
            ownership_epoch,
            logical_path: "study_outputs_v2.json".into(),
            artifact_type: "study_output_manifest".into(),
            content_sha256: out_manifest_ref.clone(),
            object_ref: Some(out_manifest_ref),
            status: FmsArtifactStatus::Published,
            required: true,
            study_output: None,
        });
        fs::write(
            store.root().join(format!("runs/{run_id}/artifact_catalog.json")),
            serde_json::to_vec(&art_cat).unwrap(),
        )
        .unwrap();

        commit.generation_id
    }

    fn count_temp_entries_in(dir: &Path) -> usize {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".fullmag-modal-zarr-")
            })
            .count()
    }

    #[test]
    fn exports_recovered_and_accepted_modal_v2_to_self_contained_zarr_dir_and_refuses_clobber() {
        // 1. Accepted v2 (Phase 1B scientific with mode_fields.zarr + coefficients.zarr),
        // with worker-attempts/ deleted before export.
        let fx_accepted = setup_failed_modal_attempt(false);
        let (sci_files, expected_field_chunk, expected_q_chunk) =
            build_scientific_v2_generation_files(
                &fx_accepted.session_id,
                &fx_accepted.run_id,
                &fx_accepted.step_id,
                &fx_accepted.runtime_id,
                fx_accepted.device,
                &fx_accepted.mesh_topology_sha256,
                &fx_accepted.relax_handoff_sha256,
                true,
            );
        let accepted_gen_id = publish_accepted_v2_run(
            &fx_accepted.store,
            &fx_accepted.session_id,
            &fx_accepted.run_id,
            &fx_accepted.task_id,
            &fx_accepted.step_id,
            &fx_accepted.attempt_id,
            fx_accepted.ownership_epoch,
            &sci_files,
        );
        let worker_attempts_dir = fx_accepted
            .store
            .root()
            .join("runs")
            .join(&fx_accepted.run_id)
            .join("worker-attempts");
        fs::remove_dir_all(&worker_attempts_dir).unwrap();
        assert!(!worker_attempts_dir.exists());

        let export_parent = tempfile::tempdir().unwrap();
        let accepted_out = export_parent.path().join("accepted_study.zarr");
        let summary = export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_accepted.store.root().to_path_buf(),
            run_id: fx_accepted.run_id.clone(),
            output_dir: accepted_out.clone(),
            overwrite: false,
        })
        .expect("export accepted v2 scientific run from CAS");

        assert_eq!(summary.run_id, fx_accepted.run_id);
        assert_eq!(summary.generation_id, accepted_gen_id);
        assert!(!summary.is_recovered);
        assert_eq!(summary.output_dir, accepted_out);
        assert_eq!(count_temp_entries_in(export_parent.path()), 0);

        let zgroup: Value =
            serde_json::from_slice(&fs::read(accepted_out.join(".zgroup")).unwrap()).unwrap();
        assert_eq!(zgroup, json!({ "zarr_format": 2 }));

        let zattrs: Value =
            serde_json::from_slice(&fs::read(accepted_out.join(".zattrs")).unwrap()).unwrap();
        assert_eq!(zattrs["schema_version"], "fullmag.modal_zarr_export.v1");
        assert_eq!(zattrs["run_id"], fx_accepted.run_id);
        assert_eq!(zattrs["generation_id"], accepted_gen_id);
        assert_eq!(zattrs["is_recovered"], false);
        assert_eq!(zattrs["mode_fields_store"], "eigen/mode_fields.zarr");
        assert_eq!(zattrs["coefficients_store"], "eigen/coefficients.zarr");
        assert_eq!(zattrs["spectrum_path"], "eigen/spectrum.v2.json");
        assert_eq!(zattrs["fourier_spectrum_path"], "eigen/fourier_spectrum.v1.json");
        assert_eq!(
            zattrs["solver_diagnostics_path"],
            "eigen/diagnostics/solver.v1.json"
        );
        assert_eq!(
            zattrs["frequency_domain_manifest_path"],
            "frequency_domain/manifest.v1.json"
        );
        assert_eq!(zattrs["mesh_metadata_path"], "metadata.json");
        assert_eq!(zattrs["export_manifest_path"], "export_manifest.v1.json");

        assert!(accepted_out.join("eigen/.zgroup").is_file());
        assert_eq!(
            fs::read(
                accepted_out
                    .join("eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0")
            )
            .unwrap(),
            expected_field_chunk
        );
        assert_eq!(
            fs::read(
                accepted_out.join("eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0")
            )
            .unwrap(),
            expected_q_chunk
        );
        assert!(accepted_out.join("metadata.json").is_file());
        assert!(accepted_out.join("eigen/spectrum.v2.json").is_file());
        assert!(accepted_out.join("eigen/fourier_spectrum.v1.json").is_file());
        assert!(accepted_out.join("eigen/diagnostics/solver.v1.json").is_file());
        assert!(accepted_out
            .join("eigen/mode_fields/sample_0000/mode_0000/physical_potential.v2.json")
            .is_file());
        let exported_mode_meta: Value = serde_json::from_slice(
            &fs::read(accepted_out.join("eigen/modes/sample_0000/mode_0000.json")).unwrap(),
        )
        .unwrap();
        // Every JSON path declared inside exported metadata resolves verbatim inside <stem>.zarr.
        assert!(accepted_out
            .join(exported_mode_meta["zarr_chunk_path"].as_str().unwrap())
            .is_file());
        assert!(accepted_out
            .join(
                exported_mode_meta["coefficients"]["q_complex_zarr_chunk_path"]
                    .as_str()
                    .unwrap()
            )
            .is_file());
        assert!(accepted_out
            .join(
                exported_mode_meta["coefficients"]["phi_reduced_complex_zarr_chunk_path"]
                    .as_str()
                    .unwrap()
            )
            .is_file());
        assert!(accepted_out
            .join("frequency_domain/manifest.v1.json")
            .is_file());
        // Legacy bloated files are excluded from clean Zarr export.
        assert!(!accepted_out.join("eigen/modes/mode_0000.json").exists());
        assert!(!accepted_out.join("vector.bin").exists());
        assert!(!accepted_out
            .join("eigen/mode_fields/sample_0000/mode_0000/vector.bin")
            .exists());

        let export_manifest: Value = serde_json::from_slice(
            &fs::read(accepted_out.join("export_manifest.v1.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            export_manifest["schema_version"],
            "fullmag.modal_zarr_export_manifest.v1"
        );
        assert_eq!(export_manifest["exported_files"], summary.exported_files);
        assert_eq!(export_manifest["exported_bytes"], summary.exported_bytes);
        let manifest_files = export_manifest["files"].as_array().unwrap();
        assert_eq!(manifest_files.len(), summary.exported_files);
        let mut last_rel = String::new();
        for entry in manifest_files {
            let rel = entry["relative_path"].as_str().unwrap();
            assert!(rel > last_rel.as_str(), "manifest files must be sorted");
            last_rel = rel.to_string();
            let disk_bytes = fs::read(accepted_out.join(rel)).unwrap();
            assert_eq!(disk_bytes.len() as u64, entry["byte_length"].as_u64().unwrap());
            assert_eq!(hex_sha256(&disk_bytes), entry["sha256"].as_str().unwrap());
        }

        // 2. No-clobber check: re-running without overwrite errors and preserves existing output.
        let sentinel_path = accepted_out.join("keep_me.marker");
        fs::write(&sentinel_path, b"do-not-clobber").unwrap();
        let no_clobber_err = export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_accepted.store.root().to_path_buf(),
            run_id: fx_accepted.run_id.clone(),
            output_dir: accepted_out.clone(),
            overwrite: false,
        })
        .unwrap_err();
        assert!(
            no_clobber_err.to_string().contains("already exists"),
            "unexpected no-clobber error: {no_clobber_err:#}"
        );
        assert_eq!(fs::read(&sentinel_path).unwrap(), b"do-not-clobber");
        assert_eq!(count_temp_entries_in(export_parent.path()), 0);

        // 3. With overwrite: true succeeds atomically and replaces the sentinel.
        let overwrite_summary = export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_accepted.store.root().to_path_buf(),
            run_id: fx_accepted.run_id.clone(),
            output_dir: accepted_out.clone(),
            overwrite: true,
        })
        .expect("overwrite existing export atomically");
        assert_eq!(overwrite_summary.exported_files, summary.exported_files);
        assert!(!sentinel_path.exists());
        assert_eq!(count_temp_entries_in(export_parent.path()), 0);

        // 4. Corruption detection: flip 1 byte in CAS chunk -> fails cleanly, no partial dir,
        // and preserves pre-existing output_dir when overwrite: true fails.
        let chunk_hash = hex_sha256(&expected_q_chunk);
        let cas_chunk_path = fx_accepted
            .store
            .root()
            .join("objects/sha256")
            .join(&chunk_hash);
        let mut tampered_chunk = fs::read(&cas_chunk_path).unwrap();
        tampered_chunk[0] ^= 0x01;
        fs::write(&cas_chunk_path, tampered_chunk).unwrap();

        let fresh_corrupt_out = export_parent.path().join("corrupt_fresh.zarr");
        assert!(export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_accepted.store.root().to_path_buf(),
            run_id: fx_accepted.run_id.clone(),
            output_dir: fresh_corrupt_out.clone(),
            overwrite: false,
        })
        .is_err());
        assert!(!fresh_corrupt_out.exists());
        assert_eq!(count_temp_entries_in(export_parent.path()), 0);

        assert!(export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_accepted.store.root().to_path_buf(),
            run_id: fx_accepted.run_id.clone(),
            output_dir: accepted_out.clone(),
            overwrite: true,
        })
        .is_err());
        assert!(
            accepted_out.is_dir(),
            "failed overwrite must preserve pre-existing output_dir"
        );
        assert_eq!(
            fs::read(
                accepted_out.join("eigen/coefficients.zarr/sample_0000/mode_0000/q_complex/0.0")
            )
            .unwrap(),
            expected_q_chunk
        );
        assert_eq!(count_temp_entries_in(export_parent.path()), 0);

        // 5. Recovered SolutionSet (Phase 1A style without coefficients.zarr),
        // with worker-attempts/ deleted before export.
        let fx_rec = setup_failed_modal_attempt(true);
        let (phase1a_files, expected_rec_field_chunk, _) = build_scientific_v2_generation_files(
            &fx_rec.session_id,
            &fx_rec.run_id,
            &fx_rec.step_id,
            &fx_rec.runtime_id,
            fx_rec.device,
            &fx_rec.mesh_topology_sha256,
            &fx_rec.relax_handoff_sha256,
            false,
        );
        let owner = PublicationOwner {
            run_id: fx_rec.run_id.clone(),
            stage_id: fx_rec.step_id.clone(),
            stage_kind: "eigenmodes".into(),
        };
        let rec_commit = artifact_generation::publish_immutable(
            &fx_rec.generation_root,
            Some(owner),
            phase1a_files,
        )
        .unwrap();
        recover_modal_publication(
            &fx_rec.store,
            &fx_rec.run_id,
            &RecoverModalPublicationRequest {
                task_id: fx_rec.task_id.clone(),
                attempt_id: fx_rec.attempt_id.clone(),
                ownership_epoch: fx_rec.ownership_epoch,
                reason: "recover Phase 1A modal generation for CLI export test".into(),
            },
        )
        .unwrap();
        let rec_worker_attempts = fx_rec
            .store
            .root()
            .join("runs")
            .join(&fx_rec.run_id)
            .join("worker-attempts");
        fs::remove_dir_all(&rec_worker_attempts).unwrap();
        assert!(!rec_worker_attempts.exists());

        let rec_out = export_parent.path().join("recovered_study.zarr");
        let rec_summary = export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx_rec.store.root().to_path_buf(),
            run_id: fx_rec.run_id.clone(),
            output_dir: rec_out.clone(),
            overwrite: false,
        })
        .expect("export recovered modal SolutionSet from CAS");

        assert!(rec_summary.is_recovered);
        assert_eq!(rec_summary.generation_id, rec_commit.generation_id);
        let rec_zattrs: Value =
            serde_json::from_slice(&fs::read(rec_out.join(".zattrs")).unwrap()).unwrap();
        assert_eq!(rec_zattrs["is_recovered"], true);
        assert_eq!(rec_zattrs["mode_fields_store"], "eigen/mode_fields.zarr");
        assert!(rec_zattrs["coefficients_store"].is_null());
        assert!(!rec_out.join("eigen/coefficients.zarr").exists());
        assert_eq!(
            fs::read(
                rec_out
                    .join("eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0")
            )
            .unwrap(),
            expected_rec_field_chunk
        );
        assert!(rec_out.join("metadata.json").is_file());
        assert!(rec_out.join("eigen/spectrum.v2.json").is_file());
        assert!(rec_out.join("eigen/fourier_spectrum.v1.json").is_file());
        assert!(rec_out.join("export_manifest.v1.json").is_file());
        let _ = GENERATION_DIRECTORY;
    }

    #[test]
    fn exports_accepted_legacy_v1_modal_bundle_from_cas_without_attempt_dir() {
        let fx = setup_failed_modal_attempt(false);
        let (files, expected_field_chunk, _) = build_scientific_v2_generation_files(
            &fx.session_id,
            &fx.run_id,
            &fx.step_id,
            &fx.runtime_id,
            fx.device,
            &fx.mesh_topology_sha256,
            &fx.relax_handoff_sha256,
            false,
        );
        let payloads: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
        let tmp_gen = tempfile::tempdir().unwrap();
        let commit = artifact_generation::publish_immutable(
            tmp_gen.path(),
            Some(PublicationOwner {
                run_id: fx.run_id.clone(),
                stage_id: fx.step_id.clone(),
                stage_kind: "eigenmodes".into(),
            }),
            payloads.clone(),
        )
        .unwrap();
        let commit_bytes = serde_json::to_vec_pretty(&commit).unwrap();
        let bundle_bytes =
            encode_modal_eigen_bundle(&commit_bytes, &payloads, MODAL_EIGEN_BUNDLE_MAX_BYTES)
                .unwrap();
        let bundle_ref = fx.store.cas().put(&bundle_bytes).unwrap();
        let v1_manifest = FmsStudyOutputManifest {
            schema_version: FMS_STUDY_OUTPUT_MANIFEST_SCHEMA_V1.into(),
            run_id: fx.run_id.clone(),
            task_id: fx.task_id.clone(),
            step_id: fx.step_id.clone(),
            attempt_id: fx.attempt_id.clone(),
            ownership_epoch: fx.ownership_epoch,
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
        let v1_manifest_ref = fx
            .store
            .cas()
            .put(&serde_json::to_vec(&v1_manifest).unwrap())
            .unwrap();
        let mut run_cat = fx.store.read_run_catalog(&fx.run_id).unwrap().unwrap();
        run_cat.revision += 1;
        run_cat.tasks[1].lifecycle = FmsTaskLifecycle::Succeeded;
        fx.store.commit_run_catalog(&run_cat).unwrap();
        let art_cat = FmsArtifactCatalog {
            schema_version: FMS_ARTIFACT_CATALOG_SCHEMA.into(),
            run_id: fx.run_id.clone(),
            revision: 1,
            updated_at: chrono::Utc::now(),
            entries: vec![
                FmsArtifactCatalogEntry {
                    artifact_id: "modal-v1-artifact".into(),
                    task_id: fx.task_id.clone(),
                    attempt_id: fx.attempt_id.clone(),
                    ownership_epoch: fx.ownership_epoch,
                    logical_path: "modal_v1.bin".into(),
                    artifact_type: "artifact".into(),
                    content_sha256: bundle_ref.clone(),
                    object_ref: Some(bundle_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: Some(FmsStudyArtifactOutput {
                        step_id: fx.step_id.clone(),
                        port_id: MODAL_EIGEN_OUTPUT_PORT.into(),
                        case_id: "legacy-v1".into(),
                    }),
                },
                FmsArtifactCatalogEntry {
                    artifact_id: "modal-v1-manifest".into(),
                    task_id: fx.task_id.clone(),
                    attempt_id: fx.attempt_id.clone(),
                    ownership_epoch: fx.ownership_epoch,
                    logical_path: "study_outputs_v1.json".into(),
                    artifact_type: "study_output_manifest".into(),
                    content_sha256: v1_manifest_ref.clone(),
                    object_ref: Some(v1_manifest_ref),
                    status: FmsArtifactStatus::Published,
                    required: true,
                    study_output: None,
                },
            ],
        };
        fs::write(
            fx.store
                .root()
                .join(format!("runs/{}/artifact_catalog.json", fx.run_id)),
            serde_json::to_vec(&art_cat).unwrap(),
        )
        .unwrap();
        fs::remove_dir_all(
            fx.store
                .root()
                .join("runs")
                .join(&fx.run_id)
                .join("worker-attempts"),
        )
        .unwrap();

        let export_parent = tempfile::tempdir().unwrap();
        let out_dir = export_parent.path().join("legacy_v1.zarr");
        let summary = export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx.store.root().to_path_buf(),
            run_id: fx.run_id.clone(),
            output_dir: out_dir.clone(),
            overwrite: false,
        })
        .expect("export legacy v1 bundle from CAS");

        assert!(!summary.is_recovered);
        assert_eq!(summary.generation_id, commit.generation_id);
        assert_eq!(
            fs::read(
                out_dir
                    .join("eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0")
            )
            .unwrap(),
            expected_field_chunk
        );
        assert!(out_dir.join("metadata.json").is_file());
        assert!(!out_dir.join("eigen/modes/mode_0000.json").exists());
        assert!(!out_dir
            .join("eigen/mode_fields/sample_0000/mode_0000/vector.bin")
            .exists());
    }

    #[test]
    fn parses_cli_args_and_rejects_invalid_output_paths_and_symlinks() {
        let parsed = parse_cli_args([
            OsString::from("--store-root"),
            OsString::from("/tmp/store"),
            OsString::from("--overwrite"),
            OsString::from("--run-id"),
            OsString::from("run-123"),
            OsString::from("--output"),
            OsString::from("/tmp/out.zarr"),
        ])
        .unwrap();
        assert_eq!(parsed.store_root, PathBuf::from("/tmp/store"));
        assert_eq!(parsed.run_id, "run-123");
        assert_eq!(parsed.output_dir, PathBuf::from("/tmp/out.zarr"));
        assert!(parsed.overwrite);

        let without_overwrite = parse_cli_args([
            OsString::from("--store-root"),
            OsString::from("/tmp/store"),
            OsString::from("--run-id"),
            OsString::from("run-123"),
            OsString::from("--output"),
            OsString::from("/tmp/out.zarr"),
        ])
        .unwrap();
        assert!(!without_overwrite.overwrite);

        assert!(parse_cli_args([OsString::from("--store-root"), OsString::from("/tmp/store")]).is_err());
        assert!(parse_cli_args([
            OsString::from("--store-root"),
            OsString::from("/tmp/store"),
            OsString::from("--overwrite"),
            OsString::from("--overwrite"),
            OsString::from("--run-id"),
            OsString::from("run-123"),
            OsString::from("--output"),
            OsString::from("/tmp/out.zarr"),
        ])
        .is_err());
        assert!(parse_cli_args([
            OsString::from("--store-root"),
            OsString::from("/tmp/store"),
            OsString::from("--unknown"),
            OsString::from("x"),
        ])
        .is_err());

        let tmp = tempfile::tempdir().unwrap();
        for bad_out in [
            PathBuf::from(""),
            PathBuf::from("/"),
            PathBuf::from("."),
            PathBuf::from(".."),
            tmp.path().join("."),
            tmp.path().join(".."),
        ] {
            assert!(
                export_modal_zarr(&ExportModalZarrRequest {
                    store_root: tmp.path().to_path_buf(),
                    run_id: "run-123".into(),
                    output_dir: bad_out.clone(),
                    overwrite: false,
                })
                .is_err(),
                "path `{}` must be rejected",
                bad_out.display()
            );
        }

        assert!(export_modal_zarr(&ExportModalZarrRequest {
            store_root: tmp.path().to_path_buf(),
            run_id: "current".into(),
            output_dir: tmp.path().join("stem.zarr"),
            overwrite: false,
        })
        .is_err());

        #[cfg(unix)]
        {
            let target_dir = tmp.path().join("real_target");
            fs::create_dir(&target_dir).unwrap();
            let symlink_out = tmp.path().join("link.zarr");
            std::os::unix::fs::symlink(&target_dir, &symlink_out).unwrap();
            assert!(export_modal_zarr(&ExportModalZarrRequest {
                store_root: tmp.path().to_path_buf(),
                run_id: "run-123".into(),
                output_dir: symlink_out,
                overwrite: true,
            })
            .is_err());
        }

        // Existing regular file at output_dir: refused without overwrite, replaced with overwrite.
        let fx = setup_failed_modal_attempt(false);
        let (mut files_without_zgroup, expected_field_chunk, _) =
            build_scientific_v2_generation_files(
                &fx.session_id,
                &fx.run_id,
                &fx.step_id,
                &fx.runtime_id,
                fx.device,
                &fx.mesh_topology_sha256,
                &fx.relax_handoff_sha256,
                false,
            );
        files_without_zgroup.retain(|(path, _)| !path.ends_with("/.zgroup"));
        publish_accepted_v2_run(
            &fx.store,
            &fx.session_id,
            &fx.run_id,
            &fx.task_id,
            &fx.step_id,
            &fx.attempt_id,
            fx.ownership_epoch,
            &files_without_zgroup,
        );
        let existing_file_out = tmp.path().join("existing_file.zarr");
        fs::write(&existing_file_out, b"not-a-dir").unwrap();
        assert!(export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx.store.root().to_path_buf(),
            run_id: fx.run_id.clone(),
            output_dir: existing_file_out.clone(),
            overwrite: false,
        })
        .is_err());
        assert_eq!(fs::read(&existing_file_out).unwrap(), b"not-a-dir");

        export_modal_zarr(&ExportModalZarrRequest {
            store_root: fx.store.root().to_path_buf(),
            run_id: fx.run_id.clone(),
            output_dir: existing_file_out.clone(),
            overwrite: true,
        })
        .expect("overwrite regular file with staged zarr directory");
        assert!(existing_file_out.is_dir());
        assert!(existing_file_out.join("eigen/.zgroup").is_file());
        assert!(existing_file_out
            .join("eigen/mode_fields.zarr/.zgroup")
            .is_file());
        assert!(existing_file_out
            .join("eigen/mode_fields.zarr/sample_0000/.zgroup")
            .is_file());
        assert!(existing_file_out
            .join("eigen/mode_fields.zarr/sample_0000/mode_0000/.zgroup")
            .is_file());
        assert_eq!(
            fs::read(
                existing_file_out
                    .join("eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0")
            )
            .unwrap(),
            expected_field_chunk
        );

        let cli_out = tmp.path().join("cli_roundtrip.zarr");
        run_cli_from_args([
            OsString::from("--store-root"),
            fx.store.root().as_os_str().to_os_string(),
            OsString::from("--run-id"),
            OsString::from(&fx.run_id),
            OsString::from("--output"),
            cli_out.as_os_str().to_os_string(),
        ])
        .expect("run_cli_from_args succeeds");
        assert!(cli_out.join("export_manifest.v1.json").is_file());
        assert!(run_cli_from_args([
            OsString::from("--store-root"),
            fx.store.root().as_os_str().to_os_string(),
            OsString::from("--run-id"),
            OsString::from(&fx.run_id),
            OsString::from("--output"),
            cli_out.as_os_str().to_os_string(),
        ])
        .is_err());
        run_cli_from_args([
            OsString::from("--store-root"),
            fx.store.root().as_os_str().to_os_string(),
            OsString::from("--run-id"),
            OsString::from(&fx.run_id),
            OsString::from("--output"),
            cli_out.as_os_str().to_os_string(),
            OsString::from("--overwrite"),
        ])
        .expect("run_cli_from_args --overwrite succeeds");
    }

    #[test]
    fn overwrite_preserves_backup_on_disk_and_reports_path_if_commit_and_rollback_both_fail() {
        let parent = tempfile::tempdir().unwrap();
        let target = parent.path().join("existing.zarr");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("precious.bin"), b"original-data").unwrap();

        let mut staging = StagingDirGuard::new_in(parent.path()).unwrap();
        fs::write(staging.path().join("new.bin"), b"replacement-data").unwrap();

        let mut call_index = 0usize;
        let err = commit_staged_export_with_renamer(
            &mut staging,
            parent.path(),
            std::ffi::OsStr::new("existing.zarr"),
            true,
            |from, to| {
                call_index += 1;
                match call_index {
                    1 => fs::rename(from, to),
                    2 => Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated commit rename failure",
                    )),
                    3 => Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "simulated rollback restore failure",
                    )),
                    _ => unreachable!(),
                }
            },
        )
        .expect_err("double rename failure must return error");

        let msg = format!("{err:#}");
        assert!(
            msg.contains("previous export preserved at"),
            "error must include preserved backup path, got: {msg}"
        );
        let preserved_parent = fs::read_dir(parent.path())
            .unwrap()
            .filter_map(Result::ok)
            .find(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".fullmag-modal-zarr-backup-")
            })
            .expect("backup container must remain on disk when rollback fails")
            .path();
        let preserved_previous = preserved_parent.join("previous");
        assert!(msg.contains(&preserved_previous.display().to_string()));
        assert_eq!(
            fs::read(preserved_previous.join("precious.bin")).unwrap(),
            b"original-data"
        );
    }

    #[test]
    fn export_rejects_output_overlapping_store_root_ancestor_or_interior_even_with_overwrite() {
        let outer = tempfile::tempdir().unwrap();
        let store_root = outer.path().join("session-store");
        let _store = SessionStore::open(&store_root).unwrap();
        let marker = store_root.join("objects").join("marker.txt");
        fs::create_dir_all(marker.parent().unwrap()).unwrap();
        fs::write(&marker, b"keep-me").unwrap();

        let canonical_store = fs::canonicalize(&store_root).unwrap();
        // 1. Exact store_root
        assert!(
            ensure_export_target_disjoint_from_store_root(&store_root, &canonical_store).is_err()
        );
        // 2. Ancestor of store_root
        assert!(
            ensure_export_target_disjoint_from_store_root(outer.path(), &canonical_store).is_err()
        );
        // 3. Inside store_root (existing & non-existing child)
        assert!(
            ensure_export_target_disjoint_from_store_root(
                &store_root.join("objects"),
                &canonical_store
            )
            .is_err()
        );
        assert!(
            ensure_export_target_disjoint_from_store_root(
                &store_root.join("new_dir").join("out.zarr"),
                &canonical_store
            )
            .is_err()
        );
        // 4. Sibling directory outside store_root is allowed
        ensure_export_target_disjoint_from_store_root(
            &outer.path().join("exports").join("out.zarr"),
            &canonical_store,
        )
        .expect("sibling export outside store_root must be allowed");
        assert_eq!(fs::read(&marker).unwrap(), b"keep-me");
    }

    #[test]
    fn plan_export_entries_includes_material_fields_and_referenced_qualification_vector_bin() {
        let mut refs = BTreeSet::new();
        let meta = serde_json::json!({
            "material_field_assets": [
                { "asset_id": "ms_field", "artifact_path": "material-fields/ms_field.json" }
            ]
        });
        let spectrum = serde_json::json!({
            "samples": [{
                "modes": [{
                    "compatibility_binary_payload_path": "eigen/mode_fields/sample_0000/mode_0000/vector.bin"
                }]
            }]
        });
        collect_json_member_refs(&meta, &mut refs);
        collect_json_member_refs(&spectrum, &mut refs);

        let entries = plan_export_entries(
            [
                "metadata.json",
                "material-fields/ms_field.json",
                "material-fields/extra.json",
                "eigen/spectrum.v2.json",
                "eigen/mode_fields/sample_0000/mode_0000/vector.bin",
                "eigen/mode_fields/sample_0000/mode_0001/vector.bin",
                "eigen/modes/mode_0000.json",
            ],
            &refs,
        )
        .unwrap();
        let targets: BTreeSet<&str> = entries
            .iter()
            .map(|e| e.target_relative_path.as_str())
            .collect();
        assert!(targets.contains("material-fields/ms_field.json"));
        assert!(targets.contains("material-fields/extra.json"));
        assert!(
            targets.contains("eigen/mode_fields/sample_0000/mode_0000/vector.bin"),
            "qualification vector.bin referenced by compatibility_binary_payload_path must be kept"
        );
        assert!(
            !targets.contains("eigen/mode_fields/sample_0000/mode_0001/vector.bin"),
            "unreferenced legacy vector.bin remains excluded"
        );
        assert!(!targets.contains("eigen/modes/mode_0000.json"));
    }
}
