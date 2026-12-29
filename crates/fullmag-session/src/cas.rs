//! Content-Addressed Store (CAS) for the internal `SessionStore`.
//!
//! Objects are stored under `objects/sha256/<hex>`, where `<hex>` is the
//! SHA-256 digest of the raw bytes.  Callers write blobs, get back a hash,
//! and reference that hash from manifests and checkpoints.

use std::fs;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::repository_path::{checked_path, create_parent, reject_link};
use crate::writer::Writer;
use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

const CAS_PIN_SCHEMA_V1: &str = "fullmag.cas-pin.v1";
const CAS_PIN_SCHEMA_V2: &str = "fullmag.cas-pin.v2";
static NEXT_PIN_SCOPE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Content-addressed object store backed by a directory tree.
pub struct CasStore {
    root: PathBuf,
    writer: Arc<Writer>,
}

/// Tracks per-publication CAS pins under an independent scope ID so concurrent
/// publications writing the same blob never share a single pin file. Rolling
/// back or releasing this scope deletes only its own scoped pin files while
/// leaving other scopes' pins and legacy v1 pins intact for GC.
pub struct CasPinScope<'a> {
    cas: &'a CasStore,
    scope_id: String,
    pinned: std::collections::HashSet<String>,
    disarmed: bool,
}

impl<'a> CasPinScope<'a> {
    /// Return the unique identifier for this publication pin scope.
    pub fn scope_id(&self) -> &str {
        &self.scope_id
    }

    /// Store raw bytes in CAS and create an independent pin owned by this scope.
    pub fn put(&mut self, data: &[u8]) -> Result<String> {
        self.cas
            .put_scoped(data, &self.scope_id, &mut self.pinned)
    }

    /// Stream a verified file into CAS and create an independent pin owned by this scope.
    pub fn put_file(
        &mut self,
        source: &Path,
        expected_hash: &str,
        expected_length: u64,
    ) -> Result<String> {
        self.cas.put_file_scoped(
            source,
            expected_hash,
            expected_length,
            &self.scope_id,
            &mut self.pinned,
        )
    }

    /// Release all scoped pins owned by this scope and disarm it.
    pub fn release_pins(&mut self) -> Result<()> {
        if self.pinned.is_empty() {
            self.disarmed = true;
            return Ok(());
        }
        let pins = std::mem::take(&mut self.pinned);
        self.disarmed = true;
        self.cas.release_pin_scope_refs(&self.scope_id, &pins)?;
        Ok(())
    }

    /// Alias for [`Self::release_pins`] kept for rollback callers.
    pub fn release_new_pins(&mut self) -> Result<()> {
        self.release_pins()
    }

    /// Disarm drop-time rollback once a caller hands off cleanup of this scope's
    /// pins to a post-commit retirement call (`CasStore::release_pin_scope`).
    pub fn disarm(&mut self) {
        self.pinned.clear();
        self.disarmed = true;
    }
}

impl Drop for CasPinScope<'_> {
    fn drop(&mut self) {
        if !self.disarmed && !self.pinned.is_empty() {
            let _ = self.release_pins();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedCasRange {
    pub bytes: Vec<u8>,
    pub object_length: u64,
}

impl CasStore {
    /// Open (or create) a CAS rooted at the given directory.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        reject_link(&root)?;
        crate::writer::require_local_filesystem(&root)?;
        fs::create_dir_all(&root)?;
        let root = fs::canonicalize(root)?;
        let owner = root
            .parent()
            .filter(|_| root.file_name().is_some_and(|n| n == "objects"))
            .unwrap_or(&root)
            .to_path_buf();
        Self::with_writer(root, Writer::new(owner))
    }

    pub(crate) fn with_writer(root: PathBuf, writer: Arc<Writer>) -> Result<Self> {
        reject_link(&root)?;
        fs::create_dir_all(&root)?;
        if !checked_path(&root, "sha256")?.is_dir() || !checked_path(&root, "pins")?.is_dir() {
            let _lease = writer.acquire()?;
            for name in ["sha256", "pins"] {
                fs::create_dir_all(checked_path(&root, name)?)?;
            }
            crate::durability::sync_directory(&root)?;
        }
        Ok(Self { root, writer })
    }

    pub(crate) fn existing(root: PathBuf, writer: Arc<Writer>) -> Result<Self> {
        reject_link(&root)?;
        if !checked_path(&root, "sha256")?.is_dir() {
            anyhow::bail!("CAS is not initialized");
        }
        Ok(Self { root, writer })
    }

    /// Store raw bytes, returning their SHA-256 hex digest.
    pub fn put(&self, data: &[u8]) -> Result<String> {
        self.put_inner(data, None)
    }

    fn put_scoped(
        &self,
        data: &[u8],
        scope_id: &str,
        scoped_pins: &mut std::collections::HashSet<String>,
    ) -> Result<String> {
        self.put_inner(data, Some((scope_id, scoped_pins)))
    }

    fn put_inner(
        &self,
        data: &[u8],
        mut scope: Option<(&str, &mut std::collections::HashSet<String>)>,
    ) -> Result<String> {
        let _lease = self.writer.acquire()?;
        let hash = hex_sha256(data);
        let dest = self.object_path(&hash)?;
        let expected_length = u64::try_from(data.len())?;
        if let Some(existing_length) = self.verified_length(&hash)? {
            if existing_length != expected_length {
                anyhow::bail!("CAS object {hash} length differs from the supplied bytes");
            }
            self.pin_for_scope(&hash, scope)?;
            return Ok(hash);
        }
        // Durable pin precedes publication: a later, separate checkpoint write
        // must not lose this blob to a concurrent GC between the two calls.
        let (pin_path, was_pinned) = self.pin_for_scope(
            &hash,
            scope.as_mut().map(|(id, set)| (*id, &mut **set)),
        )?;
        if let Err(err) = crate::durability::atomic_write(&dest, data) {
            self.rollback_failed_pin_write(&pin_path, &hash, was_pinned, scope);
            return Err(err);
        }
        Ok(hash)
    }

    /// Store several byte strings under one writer lease, returning their
    /// digests in input order. Equivalent to calling `put` for each item, with
    /// the same pin-before-publication rule: every pin is durable (one pins
    /// directory barrier) before any new object is renamed into place, and new
    /// objects share one final directory barrier. On a slow store each `put`
    /// paid a lease handoff and two directory barriers per item.
    pub fn put_batch(&self, items: &[&[u8]]) -> Result<Vec<String>> {
        self.put_batch_inner(items, true)
    }

    /// The caller holds a continuous store writer until publishing the
    /// RunIntent's references. GC cannot observe the in-flight batch.
    pub(crate) fn put_batch_for_run_intent(&self, items: &[&[u8]]) -> Result<Vec<String>> {
        self.put_batch_inner(items, false)
    }

    fn put_batch_inner(&self, items: &[&[u8]], pin: bool) -> Result<Vec<String>> {
        let _lease = self.writer.acquire()?;
        let mut hashes = Vec::with_capacity(items.len());
        let mut new_objects: Vec<(String, &[u8])> = Vec::new();
        for data in items {
            let hash = hex_sha256(data);
            if let Some(existing_length) = self.verified_length(&hash)? {
                if existing_length != u64::try_from(data.len())? {
                    anyhow::bail!("CAS object {hash} length differs from the supplied bytes");
                }
            } else if !new_objects.iter().any(|(pending, _)| *pending == hash) {
                new_objects.push((hash.clone(), data));
            }
            hashes.push(hash);
        }
        if pin {
            let mut pinned = std::collections::HashSet::new();
            for hash in &hashes {
                if pinned.insert(hash.as_str()) {
                    let path = create_parent(&self.root, &format!("pins/{hash}.json"))?;
                    crate::durability::atomic_write_deferring_directory_barrier(
                        &path,
                        &serde_json::to_vec(&serde_json::json!({
                            "schema": "fullmag.cas-pin.v1", "object_ref": hash
                        }))?,
                    )?;
                }
            }
            crate::durability::sync_directory(&self.root.join("pins"))?;
        }
        let publication = new_objects.iter().try_for_each(|(hash, data)| {
            crate::durability::atomic_write_deferring_directory_barrier(&self.object_path(hash)?, data)
        });
        // Even a later staging failure may leave an earlier prefix visible.
        // Confirm that prefix before an unrelated writer can reuse its names.
        // Warm retries also confirm the directory if a prior barrier failed.
        if !hashes.is_empty() {
            let objects = self.root.join("sha256");
            crate::durability::sync_directory(&objects).map_err(|error| {
                anyhow::Error::new(crate::durability::PublicationUncertain::new(objects, error))
            })?;
        }
        publication?;
        Ok(hashes)
    }

    /// Store a verified file without materializing its contents in memory.
    ///
    /// The source is fingerprinted before pinning and verified again while it
    /// is copied into the atomic publication staging file.  This closes the
    /// source-identity race without weakening the existing pin-before-
    /// publication rule.
    pub fn put_file(
        &self,
        source: &Path,
        expected_hash: &str,
        expected_length: u64,
    ) -> Result<String> {
        self.put_file_inner(source, expected_hash, expected_length, None)
    }

    fn put_file_scoped(
        &self,
        source: &Path,
        expected_hash: &str,
        expected_length: u64,
        scope_id: &str,
        scoped_pins: &mut std::collections::HashSet<String>,
    ) -> Result<String> {
        self.put_file_inner(
            source,
            expected_hash,
            expected_length,
            Some((scope_id, scoped_pins)),
        )
    }

    fn put_file_inner(
        &self,
        source: &Path,
        expected_hash: &str,
        expected_length: u64,
        mut scope: Option<(&str, &mut std::collections::HashSet<String>)>,
    ) -> Result<String> {
        validate_hash(expected_hash)?;
        reject_link(source)?;
        let _lease = self.writer.acquire()?;

        let (actual_hash, actual_length) = file_content_identity(source)?;
        if actual_hash != expected_hash {
            anyhow::bail!(
                "CAS source digest mismatch: expected {expected_hash}, got {actual_hash}"
            );
        }
        if actual_length != expected_length {
            anyhow::bail!(
                "CAS source length mismatch: expected {expected_length}, got {actual_length}"
            );
        }

        let dest = self.object_path(expected_hash)?;
        if let Some(existing_length) = self.verified_length(expected_hash)? {
            if existing_length != expected_length {
                anyhow::bail!(
                    "CAS object {expected_hash} length mismatch: expected {expected_length}, found {existing_length}"
                );
            }
            self.pin_for_scope(expected_hash, scope)?;
            return Ok(expected_hash.to_owned());
        }

        // Durable pin precedes publication: a later, separate checkpoint write
        // must not lose this blob to a concurrent GC between the two calls.
        let (pin_path, was_pinned) = self.pin_for_scope(
            expected_hash,
            scope.as_mut().map(|(id, set)| (*id, &mut **set)),
        )?;
        if let Err(err) = crate::durability::atomic_write_verified_file(
            &dest,
            source,
            expected_hash,
            expected_length,
        ) {
            self.rollback_failed_pin_write(&pin_path, expected_hash, was_pinned, scope);
            return Err(err);
        }
        Ok(expected_hash.to_owned())
    }

    fn pin_for_scope(
        &self,
        hash: &str,
        scope: Option<(&str, &mut std::collections::HashSet<String>)>,
    ) -> Result<(PathBuf, bool)> {
        if let Some((scope_id, pinned)) = scope {
            validate_pin_scope_id(scope_id)?;
            let pin_path = checked_path(&self.root, &format!("pins/{hash}.{scope_id}.json"))?;
            let was_pinned = pin_path.exists();
            self.pin_in_scope(hash, scope_id)?;
            pinned.insert(hash.to_owned());
            return Ok((pin_path, was_pinned));
        }
        let pin_path = checked_path(&self.root, &format!("pins/{hash}.json"))?;
        let was_pinned = pin_path.exists();
        self.pin(hash)?;
        Ok((pin_path, was_pinned))
    }

    fn rollback_failed_pin_write(
        &self,
        pin_path: &Path,
        hash: &str,
        was_pinned: bool,
        scope: Option<(&str, &mut std::collections::HashSet<String>)>,
    ) {
        if !was_pinned && pin_path.exists() {
            let _ = fs::remove_file(pin_path);
            let _ = crate::durability::sync_directory(&self.root.join("pins"));
            if let Some((_, set)) = scope {
                set.remove(hash);
            }
        }
    }

    /// Create an isolated per-publication pin scope with a fresh unique scope ID.
    pub fn pin_scope(&self) -> CasPinScope<'_> {
        CasPinScope {
            cas: self,
            scope_id: generate_pin_scope_id(),
            pinned: std::collections::HashSet::new(),
            disarmed: false,
        }
    }

    /// Create an isolated per-publication pin scope bound to a validated caller-chosen scope ID
    /// (for deterministic retirement across process restarts).
    pub fn pin_scope_with_id(&self, scope_id: impl Into<String>) -> Result<CasPinScope<'_>> {
        let scope_id = scope_id.into();
        validate_pin_scope_id(&scope_id)?;
        Ok(CasPinScope {
            cas: self,
            scope_id,
            pinned: std::collections::HashSet::new(),
            disarmed: false,
        })
    }

    fn pin(&self, hash: &str) -> Result<()> {
        let path = create_parent(&self.root, &format!("pins/{hash}.json"))?;
        crate::durability::atomic_write(
            &path,
            &serde_json::to_vec(&serde_json::json!({
                "schema": CAS_PIN_SCHEMA_V1, "object_ref": hash
            }))?,
        )
    }

    fn pin_in_scope(&self, hash: &str, scope_id: &str) -> Result<()> {
        validate_hash(hash)?;
        validate_pin_scope_id(scope_id)?;
        let path = create_parent(&self.root, &format!("pins/{hash}.{scope_id}.json"))?;
        crate::durability::atomic_write(
            &path,
            &serde_json::to_vec(&serde_json::json!({
                "schema": CAS_PIN_SCHEMA_V2,
                "object_ref": hash,
                "scope_id": scope_id,
            }))?,
        )
    }

    pub(crate) fn pinned_refs(&self) -> Result<std::collections::HashSet<String>> {
        let mut refs = std::collections::HashSet::new();
        let directory = checked_path(&self.root, "pins")?;
        if !directory.exists() {
            return Ok(refs);
        }
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("non-UTF8 CAS pin"))?;
            let path = checked_path(&self.root, &format!("pins/{name}"))?;
            let value: serde_json::Value = serde_json::from_slice(&fs::read(path)?)?;
            let hash = value
                .get("object_ref")
                .and_then(|v| v.as_str())
                .context("invalid CAS pin")?;
            validate_hash(hash)?;
            match value.get("schema").and_then(|v| v.as_str()) {
                Some(CAS_PIN_SCHEMA_V1) => {
                    if name != format!("{hash}.json") {
                        anyhow::bail!("unknown or inconsistent CAS pin schema");
                    }
                }
                Some(CAS_PIN_SCHEMA_V2) => {
                    let scope_id = value
                        .get("scope_id")
                        .and_then(|v| v.as_str())
                        .context("invalid scoped CAS pin")?;
                    validate_pin_scope_id(scope_id)?;
                    if name != format!("{hash}.{scope_id}.json") {
                        anyhow::bail!("unknown or inconsistent CAS pin schema");
                    }
                }
                _ => anyhow::bail!("unknown or inconsistent CAS pin schema"),
            }
            refs.insert(hash.to_owned());
        }
        Ok(refs)
    }

    /// Release only legacy v1 pins already made durable through a verified root graph.
    pub(crate) fn release_referenced_pins(
        &self,
        refs: &std::collections::HashSet<String>,
    ) -> Result<()> {
        let _lease = self.writer.acquire()?;
        for hash in refs {
            validate_hash(hash)?;
            let path = checked_path(&self.root, &format!("pins/{hash}.json"))?;
            if path.exists() {
                fs::remove_file(path)?;
            }
        }
        crate::durability::sync_directory(&self.root.join("pins"))
    }

    /// Release only scoped v2 pins belonging to `scope_id` for the specified hashes.
    pub fn release_pin_scope_refs(
        &self,
        scope_id: &str,
        refs: &std::collections::HashSet<String>,
    ) -> Result<usize> {
        validate_pin_scope_id(scope_id)?;
        let _lease = self.writer.acquire()?;
        let mut removed = 0usize;
        for hash in refs {
            validate_hash(hash)?;
            let path = checked_path(&self.root, &format!("pins/{hash}.{scope_id}.json"))?;
            if path.exists() {
                fs::remove_file(path)?;
                removed += 1;
            }
        }
        if removed > 0 {
            crate::durability::sync_directory(&self.root.join("pins"))?;
        }
        Ok(removed)
    }

    /// Release all scoped v2 pins belonging exclusively to `scope_id` without
    /// scanning unrelated runs or touching pins held by any other publication.
    pub fn release_pin_scope(&self, scope_id: &str) -> Result<usize> {
        validate_pin_scope_id(scope_id)?;
        let _lease = self.writer.acquire()?;
        let directory = checked_path(&self.root, "pins")?;
        if !directory.exists() {
            return Ok(0);
        }
        let suffix = format!(".{scope_id}.json");
        let mut removed = 0usize;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Some(hash) = name.strip_suffix(&suffix) else {
                continue;
            };
            if validate_hash(hash).is_err() {
                continue;
            }
            let path = checked_path(&self.root, &format!("pins/{name}"))?;
            if path.is_file() {
                fs::remove_file(path)?;
                removed += 1;
            }
        }
        if removed > 0 {
            crate::durability::sync_directory(&self.root.join("pins"))?;
        }
        Ok(removed)
    }

    /// Remove all temporary scoped pins whose `scope_id` starts with `scope_prefix`.
    /// Used when deleting a terminal run (under exclusive writer lease with zero
    /// active leases) so orphaned pins from crashed/stopped attempts never leak GC.
    pub fn release_pin_scope_prefix(&self, scope_prefix: &str) -> Result<usize> {
        validate_pin_scope_id(scope_prefix)?;
        let _lease = self.writer.acquire()?;
        let directory = checked_path(&self.root, "pins")?;
        if !directory.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            let Some((hash, scope_id)) = stem.split_once('.') else {
                continue;
            };
            if validate_hash(hash).is_err() || !scope_id.starts_with(scope_prefix) {
                continue;
            }
            let path = checked_path(&self.root, &format!("pins/{name}"))?;
            if path.is_file() {
                fs::remove_file(path)?;
                removed += 1;
            }
        }
        if removed > 0 {
            crate::durability::sync_directory(&self.root.join("pins"))?;
        }
        Ok(removed)
    }

    /// Store a JSON-serializable value, returning its SHA-256 hex digest.
    pub fn put_json<T: serde::Serialize>(&self, value: &T) -> Result<String> {
        let bytes = serde_json::to_vec_pretty(value)?;
        self.put(&bytes)
    }

    /// Retrieve raw bytes by hash.  Returns `None` if not present.
    pub fn get(&self, hash: &str) -> Result<Option<Vec<u8>>> {
        let path = self.object_path(hash)?;
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read(&path).with_context(|| format!("reading CAS object {hash}"))?;
        // Verify integrity.
        let actual = hex_sha256(&data);
        if actual != hash {
            anyhow::bail!("CAS integrity error: expected {hash}, got {actual}");
        }
        Ok(Some(data))
    }

    /// Read a complete immutable object with a caller budget enforced before allocation and during IO.
    pub fn get_bounded(&self, hash: &str, max_bytes: u64) -> Result<Option<Vec<u8>>> {
        if max_bytes == 0 { anyhow::bail!("CAS read budget must be positive"); }
        let read_limit = max_bytes.checked_add(1).context("CAS read budget overflow")?;
        usize::try_from(read_limit).context("CAS read budget exceeds address space")?;
        let path = self.object_path(hash)?;
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error).with_context(|| format!("opening bounded CAS object {hash}")),
        };
        let metadata = file.metadata().context("read bounded CAS handle metadata")?;
        if !metadata.is_file() || metadata.len() > max_bytes {
            anyhow::bail!("CAS object {hash} exceeds its caller byte budget or is not a regular file");
        }
        let mut data = vec![0_u8; usize::try_from(metadata.len())?];
        // A fixed buffer plus one stack byte avoids Vec growth even if this opened file grows.
        let mut reader = file.take(read_limit);
        reader.read_exact(&mut data).context("read bounded CAS object of pinned length")?;
        let mut extra = [0_u8; 1];
        if reader.read(&mut extra).context("check bounded CAS EOF")? != 0 {
            anyhow::bail!("CAS object {hash} exceeded its byte budget or changed length while reading");
        }
        let actual = hex_sha256(&data);
        if actual != hash { anyhow::bail!("CAS integrity error: expected {hash}, got {actual}"); }
        Ok(Some(data))
    }

    /// Verify one complete CAS object with bounded memory and return its
    /// stable byte length. No payload buffer is materialized.
    pub fn verified_length(&self, hash: &str) -> Result<Option<u64>> {
        let path = self.object_path(hash)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(verified_file_length(&path, hash)?))
    }

    /// Read one bounded byte range while streaming and hashing the complete
    /// object. This preserves CAS integrity without allocating the full object.
    pub fn get_verified_range(
        &self,
        hash: &str,
        offset: u64,
        length: u64,
        max_range_bytes: u64,
    ) -> Result<Option<VerifiedCasRange>> {
        validate_range_request(offset, length, max_range_bytes)?;
        let path = self.object_path(hash)?;
        if !path.exists() { return Ok(None); }
        verified_file_range(&path, hash, offset, length, max_range_bytes).map(Some)
    }

    /// Stream one complete, verified CAS object directly into `writer` using a
    /// bounded 64 KiB buffer without allocating the full payload in memory.
    /// Callers must discard `writer`'s destination on error (including a final
    /// SHA-256 or length mismatch).
    pub fn copy_verified_to_writer(
        &self,
        hash: &str,
        expected_length: u64,
        writer: &mut impl Write,
    ) -> Result<()> {
        let path = self.object_path(hash)?;
        copy_verified_file(&path, hash, expected_length, writer)
    }

    /// Inspect the file length for availability summaries without reading or hashing its payload.
    pub fn stored_file_length(&self, hash: &str) -> Option<u64> {
        let metadata = fs::symlink_metadata(self.object_path(hash).ok()?).ok()?;
        metadata.is_file().then(|| metadata.len())
    }

    /// Check whether an object exists without reading it.
    pub fn contains(&self, hash: &str) -> bool {
        self.object_path(hash)
            .map(|path| path.is_file())
            .unwrap_or(false)
    }

    /// List all object hashes currently stored.
    pub fn list(&self) -> Result<Vec<String>> {
        let dir = checked_path(&self.root, "sha256")?;
        let mut hashes = Vec::new();
        if dir.exists() {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                if let Some(name) = entry.file_name().to_str() {
                    validate_hash(name)?;
                    let path = self.object_path(name)?;
                    if !path.is_file() {
                        anyhow::bail!("non-file CAS object {name}");
                    }
                    hashes.push(name.to_string());
                } else {
                    anyhow::bail!("non-UTF8 CAS object name");
                }
            }
        }
        Ok(hashes)
    }

    /// Preview only. A caller-supplied set cannot authorize physical deletion.
    pub fn gc(&self, live_refs: &std::collections::HashSet<String>) -> Result<usize> {
        let pins = self.pinned_refs()?;
        Ok(self
            .list()?
            .iter()
            .filter(|hash| !live_refs.contains(*hash) && !pins.contains(*hash))
            .count())
    }

    pub(crate) fn remove_verified(&self, hash: &str) -> Result<()> {
        let _lease = self.writer.acquire()?;
        if self.pinned_refs()?.contains(hash) {
            anyhow::bail!("refusing removal of pinned CAS object");
        }
        fs::remove_file(self.object_path(hash)?)?;
        crate::durability::sync_directory(&self.root.join("sha256"))
    }

    fn object_path(&self, hash: &str) -> Result<PathBuf> {
        validate_hash(hash)?;
        checked_path(&self.root, &format!("sha256/{hash}"))
    }
}

pub(crate) fn verified_file_length(path: &Path, hash: &str) -> Result<u64> {
    stream_file_identity(path, Some(hash), None, &mut std::io::sink())
        .map(|(_, length)| length)
}

/// Fingerprint a non-CAS export source with the same bounded streaming reader.
pub(crate) fn file_content_identity(path: &Path) -> Result<(String, u64)> {
    stream_file_identity(path, None, None, &mut std::io::sink())
}

/// Copy the planned immutable object without allocating its full contents.
/// A caller must discard the destination on error, including a final hash error.
pub(crate) fn copy_verified_file(
    path: &Path,
    hash: &str,
    expected_length: u64,
    writer: &mut impl Write,
) -> Result<()> {
    stream_file_identity(path, Some(hash), Some(expected_length), writer)?;
    Ok(())
}

fn stream_file_identity(
    path: &Path,
    expected_hash: Option<&str>,
    expected_length: Option<u64>,
    writer: &mut impl Write,
) -> Result<(String, u64)> {
    reject_link(path)?;
    if let Some(hash) = expected_hash {
        validate_hash(hash)?;
    }
    let hash = expected_hash.unwrap_or("export source");
    let file = fs::File::open(path).with_context(|| format!("opening CAS object {hash}"))?;
    let metadata = file
        .metadata()
        .with_context(|| format!("reading metadata for CAS object {hash}"))?;
    if !metadata.is_file() {
        anyhow::bail!("CAS object {hash} is not a regular file");
    }
    if expected_length.is_some_and(|expected| metadata.len() != expected) {
        anyhow::bail!("CAS object {hash} length differs from its export plan");
    }
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    let mut object_length = 0_u64;
    loop {
        let count = reader
            .read(&mut buffer)
            .with_context(|| format!("streaming CAS object {hash}"))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        object_length = object_length
            .checked_add(count as u64)
            .context("CAS object length overflow")?;
        if expected_length.is_some_and(|expected| object_length > expected) {
            anyhow::bail!("CAS object {hash} grew beyond its export plan");
        }
        writer.write_all(&buffer[..count])?;
    }
    let actual = hex_encode(&hasher.finalize());
    if expected_hash.is_some_and(|expected| actual != expected) {
        anyhow::bail!("CAS integrity error: expected {hash}, got {actual}");
    }
    if object_length != metadata.len() {
        anyhow::bail!("CAS object {hash} changed length while reading");
    }
    Ok((actual, object_length))
}

pub(crate) fn validate_hash(hash: &str) -> Result<()> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        anyhow::bail!("invalid CAS SHA-256 `{hash}`");
    }
    Ok(())
}

pub(crate) fn validate_pin_scope_id(scope_id: &str) -> Result<()> {
    if scope_id.is_empty()
        || scope_id.len() > 64
        || !scope_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        anyhow::bail!("invalid CAS pin scope_id `{scope_id}`");
    }
    Ok(())
}

/// Deterministic run-scoped CAS pin prefix (`r<16hex>-`) shared by modal
/// publication pin scopes and terminal run deletion cleanup.
pub fn run_pin_scope_prefix(run_id: &str) -> String {
    let digest = hex_sha256(run_id.as_bytes());
    format!("r{}-", &digest[..16])
}

fn generate_pin_scope_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT_PIN_SCOPE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("s{:x}-{:x}-{:x}", std::process::id(), nanos, seq)
}

/// Compute the SHA-256 hex digest of the given bytes.
pub fn hex_sha256(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex_encode(&digest)
}

/// Stream a regular file in bounded 64 KiB chunks to compute its SHA-256 hex
/// digest without materializing multi-gigabyte CAS objects into RAM.
pub fn hex_sha256_file(path: &Path) -> Result<String> {
    reject_link(path)?;
    let file = fs::File::open(path)
        .with_context(|| format!("opening file `{}` for streaming SHA-256", path.display()))?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        anyhow::bail!("expected regular file for SHA-256 at `{}`", path.display());
    }
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_encode(&hasher.finalize()))
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// Hash and select from the same opened file; archive views reuse the CAS streaming implementation.
/// Callers supply a checked, non-link path within their existing storage boundary.
pub(crate) fn verified_file_range(
    path: &Path, hash: &str, offset: u64, length: u64, max_range_bytes: u64,
) -> Result<VerifiedCasRange> {
    validate_hash(hash)?;
    let range_end = validate_range_request(offset, length, max_range_bytes)?;
        let file = fs::File::open(&path).with_context(|| format!("opening CAS object {hash}"))?;
        let metadata = file
            .metadata()
            .with_context(|| format!("reading metadata for CAS object {hash}"))?;
        if !metadata.is_file() {
            anyhow::bail!("CAS object {hash} is not a regular file");
        }
        let object_length = metadata.len();
        if range_end > object_length {
            anyhow::bail!(
                "CAS range {offset}..{range_end} exceeds object {hash} length {object_length}"
            );
        }
        let range_capacity = usize::try_from(length).context("CAS range length exceeds usize")?;
        let mut bytes = Vec::with_capacity(range_capacity);
        let mut reader = BufReader::new(file);
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        let mut position = 0_u64;
        loop {
            let count = reader
                .read(&mut buffer)
                .with_context(|| format!("streaming CAS object {hash}"))?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            let buffer_end = position
                .checked_add(count as u64)
                .context("CAS object length overflow")?;
            let overlap_start = position.max(offset);
            let overlap_end = buffer_end.min(range_end);
            if overlap_start < overlap_end {
                let start = usize::try_from(overlap_start - position)
                    .context("CAS range start exceeds usize")?;
                let end = usize::try_from(overlap_end - position)
                    .context("CAS range end exceeds usize")?;
                bytes.extend_from_slice(&buffer[start..end]);
            }
            position = buffer_end;
        }
        let actual = hex_encode(&hasher.finalize());
        if actual != hash {
            anyhow::bail!("CAS integrity error: expected {hash}, got {actual}");
        }
        if position != object_length || bytes.len() != range_capacity {
            anyhow::bail!(
                "CAS object {hash} changed length while reading or did not cover the requested range"
            );
        }
        Ok(VerifiedCasRange {
            bytes,
            object_length,
        })
}

fn validate_range_request(offset: u64, length: u64, maximum: u64) -> Result<u64> {
    if length == 0 || maximum == 0 || length > maximum {
        anyhow::bail!("CAS range length {length} is outside the positive {maximum}-byte budget");
    }
    offset.checked_add(length).context("CAS range offset and length overflow")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_copy_streams_complete_bytes_in_bounded_writes() {
        struct DigestSink {
            digest: Sha256,
            bytes: usize,
            largest_write: usize,
        }
        impl Write for DigestSink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.digest.update(bytes);
                self.bytes += bytes.len();
                self.largest_write = self.largest_write.max(bytes.len());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("object");
        let data = vec![42_u8; 2 * 1024 * 1024 + 13];
        let hash = hex_sha256(&data);
        fs::write(&source, &data).unwrap();
        let mut sink = DigestSink {
            digest: Sha256::new(),
            bytes: 0,
            largest_write: 0,
        };
        copy_verified_file(&source, &hash, data.len() as u64, &mut sink).unwrap();
        assert_eq!(sink.bytes, data.len());
        assert_eq!(hex_encode(&sink.digest.finalize()), hash);
        assert!(sink.largest_write <= 64 * 1024);
    }

    #[test]
    fn verified_copy_rejects_wrong_planned_length_before_output_and_wrong_hash() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("object");
        fs::write(&source, b"original").unwrap();
        let mut output = Vec::new();
        assert!(copy_verified_file(&source, &hex_sha256(b"original"), 7, &mut output).is_err());
        assert!(output.is_empty());
        assert!(copy_verified_file(&source, &"0".repeat(64), 8, &mut output).is_err());
    }

    #[test]
    fn put_and_get_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let data = b"hello, fullmag sessions";
        let hash = cas.put(data).unwrap();
        assert_eq!(hash.len(), 64); // SHA-256 hex = 64 chars
        let got = cas.get(&hash).unwrap().unwrap();
        assert_eq!(&got, data);
    }

    #[test]
    fn put_batch_matches_individual_puts_and_pins_every_object() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let existing = cas.put(b"already stored").unwrap();
        let items: [&[u8]; 4] = [b"chunk-a", b"already stored", b"chunk-b", b"chunk-a"];

        let hashes = cas.put_batch(&items).unwrap();

        assert_eq!(hashes[1], existing);
        assert_eq!(hashes[0], hashes[3]);
        for (hash, data) in hashes.iter().zip(items) {
            assert_eq!(*hash, hex_sha256(data));
            assert_eq!(cas.get(hash).unwrap().unwrap(), data);
        }
        let pins = cas.pinned_refs().unwrap();
        assert!(hashes.iter().all(|hash| pins.contains(hash)));
        assert!(!fs::read_dir(dir.path().join("objects/sha256"))
            .unwrap()
            .any(|entry| entry.unwrap().file_name().to_string_lossy().ends_with(".part")));
    }

    #[test]
    fn dedup_identical_content() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let h1 = cas.put(b"same").unwrap();
        let h2 = cas.put(b"same").unwrap();
        assert_eq!(h1, h2);
    }

    #[test]
    fn put_file_streams_verified_source_and_rejects_changed_identity() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let source = dir.path().join("staged-object");
        let data = vec![17_u8; 2 * 1024 * 1024 + 19];
        let hash = hex_sha256(&data);
        fs::write(&source, &data).unwrap();

        assert_eq!(cas.put_file(&source, &hash, data.len() as u64).unwrap(), hash);
        assert_eq!(cas.verified_length(&hash).unwrap(), Some(data.len() as u64));

        fs::write(&source, b"changed source").unwrap();
        assert!(cas
            .put_file(&source, &hash, data.len() as u64)
            .is_err());
        assert_eq!(cas.verified_length(&hash).unwrap(), Some(data.len() as u64));
    }

    #[test]
    fn missing_object_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        assert!(cas.get(&"0".repeat(64)).unwrap().is_none());
        assert!(cas.get("../outside").is_err());
    }

    #[test]
    fn verified_length_rejects_corruption_even_when_length_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let hash = cas.put(b"original").unwrap();
        assert_eq!(cas.verified_length(&hash).unwrap(), Some(8));

        fs::write(cas.object_path(&hash).unwrap(), b"modified").unwrap();
        let error = cas.verified_length(&hash).unwrap_err();
        assert!(error.to_string().contains("CAS integrity error"));
    }

    #[test]
    fn verified_length_distinguishes_empty_missing_and_invalid_objects() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let hash = cas.put(b"").unwrap();
        assert_eq!(cas.verified_length(&hash).unwrap(), Some(0));
        assert_eq!(cas.verified_length(&"0".repeat(64)).unwrap(), None);
        assert!(cas.verified_length("../outside").is_err());
    }

    #[test]
    fn verified_range_hashes_full_object_and_returns_only_requested_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let data = (0_u8..32).collect::<Vec<_>>();
        let hash = cas.put(&data).unwrap();

        let range = cas
            .get_verified_range(&hash, 7, 5, 5)
            .unwrap()
            .expect("stored object");
        assert_eq!(range.bytes, data[7..12]);
        assert_eq!(range.object_length, data.len() as u64);
        assert!(cas.get_verified_range(&hash, 7, 5, 4).is_err());
    }

    #[test]
    fn legacy_gc_never_removes_even_unreferenced_objects() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let h1 = cas.put(b"keep").unwrap();
        let h2 = cas.put(b"remove").unwrap();
        let mut live = std::collections::HashSet::new();
        live.insert(h1.clone());
        let removed = cas.gc(&live).unwrap();
        assert_eq!(removed, 0); // unpublished blobs remain pinned
        assert!(cas.contains(&h1));
        assert!(cas.contains(&h2));
    }
    #[test]
    fn bounded_get_enforces_limit_and_full_digest() {
        let dir=tempfile::tempdir().unwrap();let cas=CasStore::open(dir.path().join("objects")).unwrap();
        let hash=cas.put(b"bounded").unwrap();
        assert!(cas.get_bounded(&hash,6).is_err());
        assert_eq!(cas.get_bounded(&hash,7).unwrap().unwrap(),b"bounded");
        fs::write(cas.object_path(&hash).unwrap(),b"tamper!").unwrap();
        assert!(cas.get_bounded(&hash,7).is_err());
    }
    #[test]
    fn bounded_get_handles_empty_missing_and_invalid_budget() {
        let dir=tempfile::tempdir().unwrap();let cas=CasStore::open(dir.path().join("objects")).unwrap();
        let hash=cas.put(b"").unwrap();
        assert_eq!(cas.get_bounded(&hash,1).unwrap().unwrap(),Vec::<u8>::new());
        assert!(cas.get_bounded(&hash,0).is_err());
        assert!(cas.get_bounded(&"0".repeat(64),1).unwrap().is_none());
        assert!(cas.get_bounded("../escape",1).is_err());
    }

    #[test]
    fn pin_scope_rolls_back_only_newly_created_pins_and_preserves_existing_pins() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let existing_shared = cas.put(b"already-pinned-shared").unwrap();
        let existing_other = cas.put(b"already-pinned-other").unwrap();

        let temp_file = dir.path().join("streamed.bin");
        let streamed_bytes = b"newly-streamed-member".to_vec();
        let streamed_hash = hex_sha256(&streamed_bytes);
        fs::write(&temp_file, &streamed_bytes).unwrap();

        let new_blob_hash;
        {
            let mut scope = cas.pin_scope();
            assert_eq!(scope.put(b"already-pinned-shared").unwrap(), existing_shared);
            new_blob_hash = scope.put(b"newly-pinned-manifest").unwrap();
            assert_eq!(
                scope
                    .put_file(&temp_file, &streamed_hash, streamed_bytes.len() as u64)
                    .unwrap(),
                streamed_hash
            );
            let active_pins = cas.pinned_refs().unwrap();
            assert!(active_pins.contains(&existing_shared));
            assert!(active_pins.contains(&existing_other));
            assert!(active_pins.contains(&new_blob_hash));
            assert!(active_pins.contains(&streamed_hash));
            // Drop without disarming simulates failure rollback.
        }

        let after_rollback = cas.pinned_refs().unwrap();
        assert!(after_rollback.contains(&existing_shared));
        assert!(after_rollback.contains(&existing_other));
        assert!(!after_rollback.contains(&new_blob_hash));
        assert!(!after_rollback.contains(&streamed_hash));
    }

    #[test]
    fn concurrent_pin_scopes_isolate_rollback_and_keep_surviving_scope_gc_protected() {
        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();

        let shared_file = dir.path().join("shared_member.bin");
        let shared_file_bytes = b"shared-modal-member-across-two-attempts".to_vec();
        let shared_file_hash = hex_sha256(&shared_file_bytes);
        fs::write(&shared_file, &shared_file_bytes).unwrap();
        let shared_inline_bytes = b"shared-inline-payload";

        let mut scope_a = cas.pin_scope_with_id("attempt-a").unwrap();
        let mut scope_b = cas.pin_scope_with_id("attempt-b").unwrap();

        // Attempt A pins first, then Attempt B concurrently pins the same objects.
        let inline_hash = scope_a.put(shared_inline_bytes).unwrap();
        assert_eq!(
            scope_a
                .put_file(&shared_file, &shared_file_hash, shared_file_bytes.len() as u64)
                .unwrap(),
            shared_file_hash
        );
        assert_eq!(scope_b.put(shared_inline_bytes).unwrap(), inline_hash);
        assert_eq!(
            scope_b
                .put_file(&shared_file, &shared_file_hash, shared_file_bytes.len() as u64)
                .unwrap(),
            shared_file_hash
        );

        // Attempt A fails and rolls back its own scoped pins.
        scope_a.release_pins().unwrap();

        // Attempt B's pins MUST still protect both blobs from GC and removal.
        let pinned_after_a_rollback = cas.pinned_refs().unwrap();
        assert!(pinned_after_a_rollback.contains(&inline_hash));
        assert!(pinned_after_a_rollback.contains(&shared_file_hash));
        assert_eq!(cas.gc(&std::collections::HashSet::new()).unwrap(), 0);
        assert!(cas.remove_verified(&shared_file_hash).is_err());

        // Hand off Attempt B and retire exclusively by scope_id.
        let scope_b_id = scope_b.scope_id().to_owned();
        scope_b.disarm();
        drop(scope_b);
        assert!(cas.pinned_refs().unwrap().contains(&shared_file_hash));
        assert_eq!(cas.release_pin_scope(&scope_b_id).unwrap(), 2);
        assert!(cas.pinned_refs().unwrap().is_empty());
        assert_eq!(cas.gc(&std::collections::HashSet::new()).unwrap(), 2);
    }

    #[test]
    fn hex_sha256_file_streams_multichunk_files_and_matches_in_memory_digest() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("multichunk.bin");
        let payload: Vec<u8> = (0..(300 * 1024))
            .map(|i| ((i * 31 + 7) & 0xff) as u8)
            .collect();
        fs::write(&file_path, &payload).unwrap();
        assert_eq!(hex_sha256_file(&file_path).unwrap(), hex_sha256(&payload));

        #[cfg(unix)]
        {
            let link_path = dir.path().join("link.bin");
            std::os::unix::fs::symlink(&file_path, &link_path).unwrap();
            assert!(hex_sha256_file(&link_path).is_err());
        }
    }

    #[test]
    fn copy_verified_to_writer_streams_in_64kib_chunks_and_rejects_corruption_or_length_mismatch() {
        struct DigestSink {
            digest: Sha256,
            bytes: usize,
            largest_write: usize,
        }
        impl Write for DigestSink {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.digest.update(bytes);
                self.bytes += bytes.len();
                self.largest_write = self.largest_write.max(bytes.len());
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let cas = CasStore::open(dir.path().join("objects")).unwrap();
        let data = vec![73_u8; 2 * 1024 * 1024 + 13];
        let hash = cas.put(&data).unwrap();

        let mut sink = DigestSink {
            digest: Sha256::new(),
            bytes: 0,
            largest_write: 0,
        };
        cas.copy_verified_to_writer(&hash, data.len() as u64, &mut sink)
            .unwrap();
        assert_eq!(sink.bytes, data.len());
        assert_eq!(hex_encode(&sink.digest.finalize()), hash);
        assert!(sink.largest_write <= 64 * 1024);

        let mut mismatch_out = Vec::new();
        assert!(cas
            .copy_verified_to_writer(&hash, (data.len() - 1) as u64, &mut mismatch_out)
            .is_err());
        assert!(mismatch_out.is_empty());

        assert!(cas
            .copy_verified_to_writer(&"0".repeat(64), 8, &mut mismatch_out)
            .is_err());
        assert!(cas
            .copy_verified_to_writer("../escape", 8, &mut mismatch_out)
            .is_err());

        let object_path = cas.object_path(&hash).unwrap();
        let mut tampered = fs::read(&object_path).unwrap();
        tampered[1024] ^= 0x01;
        fs::write(&object_path, &tampered).unwrap();
        let err = cas
            .copy_verified_to_writer(&hash, data.len() as u64, &mut Vec::new())
            .unwrap_err();
        assert!(err.to_string().contains("CAS integrity error"));
    }

}
