//! Immutable file capture around raw Python DSL export; no profile binding or Submit.
use crate::script_stage_contract::ScriptExecutionConfig;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

pub const SOURCE_LIMIT: u64 = 8 * 1024 * 1024;
const RUNTIME_LIMIT: u64 = 128 * 1024 * 1024;
const FILE_LIMIT: u64 = 32 * 1024 * 1024;
pub const METADATA_LIMIT: usize = 12 * 1024 * 1024;
const MATERIAL_CATALOG_LIMIT: usize = 8 * 1024 * 1024;
// A run configuration can carry dense FDM masks in addition to the source inventory.
const RUN_CONFIG_RESPONSE_LIMIT: usize = 16 * 1024 * 1024;
pub const MATERIAL_CATALOG_UNAVAILABLE: &[u8] = br#"{"unavailable":true}"#;

pub(crate) const UNPACKED_CAPTURE_SCHEMA: &str = "fullmag.script-source-capture.v1";
pub(crate) const PACKED_CAPTURE_SCHEMA: &str = "fullmag.script-source-capture.v2";
pub(crate) const SOURCE_ONLY_CAPTURE_SCHEMA: &str = "fullmag.script-source-capture.v3";
#[cfg(test)]
const RUNTIME_BUNDLE_TARGET_BYTES: u64 = 8 * 1024 * 1024;
pub(crate) const RUNTIME_BUNDLE_PREFIX: &str = "runtime-bundles/";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ScriptRuntimeBundle {
    pub relative_path: String,
    pub asset_id: String,
    pub sha256: String,
    pub byte_count: u64,
    pub files: Vec<String>,
}

/// Keep authored sources only. Python and its packages are an installation
/// requirement: a run records their versions and digests, never their bytes.
pub fn retain_authored_sources(
    capture: &mut Value,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    if capture["schema_version"] != UNPACKED_CAPTURE_SCHEMA {
        bail!("source retention requires an unpacked source capture");
    }
    let records = capture["records"].as_array_mut().context("missing captured files")?;
    records.retain(|record| record["role"] == "source");
    let sources = records
        .iter()
        .map(|record| record["relative_path"].as_str().map(str::to_owned))
        .collect::<Option<BTreeSet<_>>>()
        .context("missing source path")?;
    capture["observed_reads"]
        .as_array_mut()
        .context("missing observed reads")?
        .retain(|path| path.as_str().is_some_and(|path| sources.contains(path)));
    files.retain(|path, _| sources.contains(path));
    if files.len() != sources.len() {
        bail!("captured source bytes missing");
    }
    capture["schema_version"] = SOURCE_ONLY_CAPTURE_SCHEMA.into();
    Ok(())
}

/// Writer of the retired v2 format; kept to test that old runs stay readable.
#[cfg(test)]
pub(crate) fn pack_runtime_files(
    capture: &mut Value,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    if capture["schema_version"] != UNPACKED_CAPTURE_SCHEMA {
        bail!("runtime packaging requires an unpacked source capture");
    }
    let mut runtime = BTreeMap::new();
    for file in capture["records"].as_array().context("missing captured files")? {
        if file["role"] == "runtime" {
            let path = file["relative_path"].as_str().context("missing runtime path")?;
            let (namespace, _) = path.split_once('/').context("missing runtime namespace")?;
            let length = file["byte_count"].as_u64().context("missing runtime size")?;
            if !portable_relative(path) || length > FILE_LIMIT {
                bail!("invalid runtime path or size");
            }
            if runtime.insert(path.to_owned(), (namespace.to_owned(), length)).is_some() {
                bail!("duplicate captured runtime path");
            }
        }
    }

    let mut bundles = Vec::new();
    let mut namespace = String::new();
    let mut part = 0;
    let mut size = 0;
    let mut pending = Vec::new();
    for (path, (next_namespace, length)) in runtime {
        if !pending.is_empty()
            && (namespace != next_namespace || size + length > RUNTIME_BUNDLE_TARGET_BYTES)
        {
            bundles.push(write_runtime_bundle(&namespace, part, size, &mut pending, files)?);
            part += 1;
            size = 0;
        }
        if namespace != next_namespace {
            namespace = next_namespace;
            part = 0;
        }
        pending.push(path);
        size += length;
    }
    if !pending.is_empty() {
        bundles.push(write_runtime_bundle(&namespace, part, size, &mut pending, files)?);
    }
    capture["schema_version"] = PACKED_CAPTURE_SCHEMA.into();
    capture["runtime_bundles"] = serde_json::to_value(bundles)?;
    Ok(())
}

#[cfg(test)]
fn write_runtime_bundle(
    namespace: &str,
    part: usize,
    size: u64,
    paths: &mut Vec<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<ScriptRuntimeBundle> {
    let relative_path = format!("{RUNTIME_BUNDLE_PREFIX}{namespace}/{part:04}.bin");
    let maximum = usize::try_from(size)?;
    let bytes = if let [path] = paths.as_slice() {
        files.remove(path).context("missing captured runtime bytes")?
    } else {
        let mut bytes = Vec::with_capacity(maximum);
        for path in paths.iter() {
            let file = files.remove(path).context("missing captured runtime bytes")?;
            if file.len() > maximum.saturating_sub(bytes.len()) {
                bail!("captured runtime exceeds bundle length");
            }
            bytes.extend(file);
        }
        bytes
    };
    if bytes.len() != maximum {
        bail!("captured runtime has unexpected bundle length");
    }
    let sha256 = crate::study_artifact_content_sha256(&bytes);
    let asset_id = format!("script-file-{}", crate::study_artifact_content_sha256(relative_path.as_bytes()));
    if files.insert(relative_path.clone(), bytes).is_some() {
        bail!("runtime bundle path collides with captured file");
    }
    Ok(ScriptRuntimeBundle {
        relative_path,
        asset_id,
        sha256,
        byte_count: size,
        files: std::mem::take(paths),
    })
}

pub struct CapturedScriptSource {
    pub config: Option<ScriptExecutionConfig>,
    pub scene: Option<Value>,
    records: Vec<FileRecord>,
    pub manifest: Value,
    pub files: BTreeMap<String, Vec<u8>>,
}

impl CapturedScriptSource {
    /// Recheck the complete retained source/runtime inventory after preparation.
    /// The application must not accept a partial closure or changed preimages.
    pub fn verify_unchanged(&self) -> Result<()> {
        for record in &self.records {
            read_pinned_to(record, std::io::sink())?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRecord {
    relative_path: String,
    asset_id: String,
    sha256: String,
    byte_count: u64,
    role: String,
    absolute_path: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Capture {
    schema_version: String,
    entry_relative_path: String,
    records: Vec<FileRecord>,
    runtime: Value,
    inventory_sha256: String,
    #[serde(default)]
    observed_reads: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureEnvelope {
    #[serde(default)]
    config: Option<ScriptExecutionConfig>,
    #[serde(default)]
    scene: Option<Value>,
    // Capture-only references to the base IR's material assets.
    #[serde(default)]
    shared_material_field_asset_stages: Option<Vec<usize>>,
    capture: Capture,
}

fn portable_relative(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path.is_ascii()
        && !path.contains('\\')
        && path.split('/').all(|p| {
            !p.is_empty()
                && p != "."
                && p != ".."
                && !p.contains(':')
                && !p.chars().any(char::is_control)
        })
}

fn same_path_spelling(left: &Path, right: &Path) -> Result<bool> {
    // Reuse the launcher convention for Windows canonical verbatim prefixes.
    // Invalid Unicode is not representable in the JSON capture wire.
    left.to_str().context("capture path must be Unicode")?;
    right.to_str().context("capture path must be Unicode")?;
    let left = display_path(left);
    let right = display_path(right);
    Ok(if cfg!(windows) {
        left.eq_ignore_ascii_case(&right)
    } else {
        left == right
    })
}

fn regular_file(path: &Path) -> Result<()> {
    if !path.is_absolute() {
        bail!("source capture requires absolute paths");
    }
    for parent in path.ancestors() {
        let metadata = std::fs::symlink_metadata(parent)?;
        if metadata.file_type().is_symlink() {
            bail!("source capture refuses aliases and symlinks");
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            // FILE_ATTRIBUTE_REPARSE_POINT also covers junctions, not only symlinks.
            if metadata.file_attributes() & 0x400 != 0 {
                bail!("source capture refuses reparse points and junctions");
            }
        }
    }
    if path.components().any(|component| {
        matches!(
            component,
            std::path::Component::CurDir | std::path::Component::ParentDir
        )
    }) || !same_path_spelling(&std::fs::canonicalize(path)?, path)?
        || !std::fs::metadata(path)?.is_file()
    {
        bail!("source capture requires an unaliased regular file");
    }
    Ok(())
}

fn copy_exact_payload(
    reader: &mut impl Read,
    length: u64,
    mut output: impl Write,
) -> Result<String> {
    let mut buffer = [0; 64 * 1024];
    let mut remaining = length;
    let mut digest = Sha256::new();
    while remaining > 0 {
        let chunk = remaining.min(buffer.len() as u64) as usize;
        reader.read_exact(&mut buffer[..chunk])?;
        digest.update(&buffer[..chunk]);
        output.write_all(&buffer[..chunk])?;
        remaining -= chunk as u64;
    }
    if reader.read(&mut buffer[..1])? != 0 {
        bail!("source capture file grew during read");
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn read_pinned_to(record: &FileRecord, output: impl Write) -> Result<()> {
    regular_file(&record.absolute_path)?;
    if record.byte_count > FILE_LIMIT {
        bail!("source capture file budget");
    }
    let mut file = File::open(&record.absolute_path)?;
    let before = file.metadata()?;
    if before.len() != record.byte_count {
        bail!("source capture preimage size changed");
    }
    let digest = copy_exact_payload(&mut file, record.byte_count, output)?;
    let after = file.metadata()?;
    let end = std::fs::metadata(&record.absolute_path)?;
    if after.len() != before.len()
        || end.len() != before.len()
        || before.modified()? != after.modified()?
        || after.modified()? != end.modified()?
        || digest != record.sha256
    {
        bail!("source capture file changed or digest mismatch");
    }
    Ok(())
}

fn read_pinned(record: &FileRecord) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(usize::try_from(record.byte_count.min(FILE_LIMIT))?);
    read_pinned_to(record, &mut bytes)?;
    Ok(bytes)
}

fn validate_capture(capture: &Capture, script: &Path, fullmag: &Path) -> Result<()> {
    if capture.schema_version != "fullmag.script-source-capture.v1"
        || capture.records.is_empty()
        || capture.records.len() > 8192
        || !portable_relative(&capture.entry_relative_path)
        || capture.inventory_sha256.len() != 64
    {
        bail!("invalid source capture envelope");
    }
    let mut keys = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut source_bytes = 0u64;
    let mut runtime_bytes = 0u64;
    let mut entry_found = false;
    for record in &capture.records {
        if !portable_relative(&record.relative_path)
            || !keys.insert(record.relative_path.to_ascii_lowercase())
            || !paths.insert(record.absolute_path.clone())
            || record.sha256.len() != 64
            || !record
                .sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || record.asset_id
                != format!(
                    "script-file-{:x}",
                    Sha256::digest(record.relative_path.as_bytes())
                )
        {
            bail!("invalid or colliding source capture file identity");
        }
        if record.role == "source" {
            let relative = record
                .relative_path
                .strip_prefix("source/")
                .context("source path namespace")?;
            if record.absolute_path != script.parent().context("script parent")?.join(relative) {
                bail!("source capture escapes owned script root");
            }
            source_bytes = source_bytes
                .checked_add(record.byte_count)
                .context("source size overflow")?;
        } else if record.role == "runtime" {
            if record.relative_path.starts_with("fullmag/")
                && !record.absolute_path.starts_with(fullmag)
            {
                bail!("source capture fullmag root mismatch");
            }
            runtime_bytes = runtime_bytes
                .checked_add(record.byte_count)
                .context("runtime size overflow")?;
        } else {
            bail!("unsupported source capture role");
        }
        if record.relative_path == capture.entry_relative_path {
            entry_found = record.absolute_path == script && record.role == "source";
        }
    }
    if !entry_found || source_bytes > SOURCE_LIMIT || runtime_bytes > RUNTIME_LIMIT {
        bail!("source capture entry identity or aggregate budget");
    }
    Ok(())
}

#[derive(Default)]
pub struct CaptureOptions<'a> {
    pub backend: Option<&'a str>,
    pub mode: Option<&'a str>,
    pub precision: Option<&'a str>,
    pub scene_only: bool,
    pub include_run_config: bool,
    pub material_catalog: Option<&'a [u8]>,
}
fn display_path(path: &Path) -> String {
    let text = path.display().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") { format!(r"\\{rest}") }
    else { text.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(text) }
}
fn helper_arguments(script: &Path, fullmag: &Path, phase: &str, options: &CaptureOptions<'_>, expected: Option<&str>) -> Vec<String> {
    let mut args = vec!["-B".into(), "-S".into(), "-c".into(),
        "import sys; sys.path[:] = [p for p in sys.path if p]; import runpy; path=sys.argv.pop(1); runpy.run_path(path,run_name='__main__')".into(),
        fullmag.join("runtime/accepted_source_capture.py").display().to_string(), "--phase".into(), phase.into(),
        "--script".into(), script.display().to_string(), "--fullmag-root".into(), fullmag.display().to_string()];
    if let Some(value) = expected { args.extend(["--expected-inventory".into(), value.into()]); }
    for (key,value) in [("--backend",options.backend),("--mode",options.mode),("--precision",options.precision)] {
        if let Some(value)=value { args.extend([key.into(),value.into()]); }
    }
    if options.scene_only { args.push("--scene-only".into()); }
    if options.include_run_config { args.push("--include-run-config".into()); }
    if phase == "export" && options.material_catalog.is_some() {
        args.push("--material-catalog-stdin".into());
    }
    args
}
/// Internal helper operations that execute handwritten Python.
pub fn runtime_helper_loads_authored_script(args: &[String]) -> bool {
    matches!(args, [flag, module, operation, ..]
        if flag == "-m" && module == "fullmag.runtime.helper" && matches!(
            operation.as_str(),
            "export-ir" | "export-run-config" | "rewrite-script" | "export-builder-draft"
                | "export-scene-document" | "rewrite-scene-document"
        ))
}

/// Pass a bounded catalog view to a child without a named file or writable pipe.
pub fn material_catalog_input(snapshot: &[u8]) -> Result<File> {
    if snapshot.len() > MATERIAL_CATALOG_LIMIT {
        bail!("material catalog snapshot exceeds the 8 MiB capture limit");
    }
    let mut input = tempfile::tempfile().context("create material catalog input")?;
    input.write_all(snapshot).context("write material catalog input")?;
    input.rewind().context("rewind material catalog input")?;
    Ok(input)
}

fn material_catalog_lookup_error(stderr: &[u8]) -> Option<(&str, bool)> {
    let line = std::str::from_utf8(stderr).ok()?.lines().last()?;
    let (code, key) = line.split_once(": ")?;
    let unavailable = match code {
        "source_capture_missing_material_version" => false,
        "source_capture_material_catalog_unavailable" => true,
        _ => return None,
    };
    let (family, version) = key.split_once('.')?;
    let valid = |part: &str| {
        part.len() <= 48
            && part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
            && part.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
    };
    (valid(family) && valid(version)).then_some((key, unavailable))
}

fn export_output_limit(options: &CaptureOptions<'_>) -> usize {
    if !options.scene_only || options.include_run_config {
        RUN_CONFIG_RESPONSE_LIMIT
    } else {
        METADATA_LIMIT
    }
}

// Bound the serialized size added by restoring capture-only references. The
// public submit transport is bounded at 96 MiB as well, and still validates
// the complete request independently.
const MAX_SHARED_MATERIAL_FIELD_ASSET_EXPANSION_BYTES: usize = 96 * 1024 * 1024;

struct CaptureSizeCounter {
    bytes: usize,
    limit: usize,
}

impl Write for CaptureSizeCounter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.bytes = self.bytes.checked_add(data.len())
            .filter(|size| *size <= self.limit)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "capture expansion limit"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn restore_shared_material_field_assets(
    config: Option<&mut ScriptExecutionConfig>,
    indices: Option<Vec<usize>>,
    maximum_expansion_bytes: usize,
) -> Result<()> {
    let Some(indices) = indices else { return Ok(()) };
    let config = config.context("shared material assets require a capture config")?;
    if indices.is_empty() || config.ir.material_field_assets.is_empty() {
        bail!("shared material asset references require nonempty indices and base assets");
    }
    let mut previous = None;
    for &index in &indices {
        if previous.is_some_and(|last| index <= last) {
            bail!("shared material asset stage indices must be strictly increasing");
        }
        let stage = config.stages.get(index).context("shared material asset stage index out of range")?;
        if !stage.ir.material_field_assets.is_empty() {
            bail!("shared material asset reference conflicts with explicit stage assets");
        }
        previous = Some(index);
    }
    // Count before cloning, stopping as soon as the aggregate bound is exceeded.
    let mut counter = CaptureSizeCounter { bytes: 0, limit: maximum_expansion_bytes / indices.len() };
    serde_json::to_writer(&mut counter, &config.ir.material_field_assets)
        .context("shared material asset expansion exceeds capture limit")?;
    let assets = &config.ir.material_field_assets;
    for index in indices {
        config.stages[index].ir.material_field_assets = assets.clone();
    }
    Ok(())
}

fn response(
    args: &[String],
    input: Option<File>,
    maximum: usize,
    run: &mut impl FnMut(&[String], usize, Option<File>) -> Result<std::process::Output>,
) -> Result<CaptureEnvelope> {
    let output = run(args, maximum, input)?;
    if output.stdout.len().saturating_add(output.stderr.len()) > maximum {
        bail!("accepted source capture output exceeds the {maximum} byte limit");
    }
    if !output.status.success() {
        if output.status.code() == Some(27) {
            if let Some((key, unavailable)) = material_catalog_lookup_error(&output.stderr) {
                if unavailable {
                    bail!("the shared material catalog is unavailable for {key}");
                }
                bail!("material version {key} was not found in the shared catalog");
            }
        }
        // Surface only known protocol errors. The child's traceback can
        // contain authored source text and host paths.
        match String::from_utf8_lossy(&output.stderr).lines().last().map(str::trim) {
            Some("RuntimeError: source_capture_aggregate_budget:source") => {
                bail!("authored source directory exceeds the {SOURCE_LIMIT} byte capture limit");
            }
            Some("RuntimeError: source_capture_aggregate_budget:runtime") => {
                bail!("Python runtime inventory exceeds the {RUNTIME_LIMIT} byte capture limit");
            }
            _ => bail!("accepted source capture helper refused export"),
        }
    }
    let stdout=String::from_utf8(output.stdout)?;
    let value=stdout.lines().rev().find(|line| {let value=line.trim();value.starts_with('{') && value.ends_with('}')})
        .context("could not find valid JSON object in python helper stdout")?;
    let mut envelope: CaptureEnvelope =
        serde_json::from_str(value).context("invalid accepted source capture response")?;
    let shared = envelope.shared_material_field_asset_stages.take();
    restore_shared_material_field_assets(
        envelope.config.as_mut(), shared, MAX_SHARED_MATERIAL_FIELD_ASSET_EXPANSION_BYTES,
    )?;
    Ok(envelope)
}
pub fn capture_authored_script(script: &Path, fullmag: &Path, options: &CaptureOptions<'_>,
    mut run: impl FnMut(&[String], usize, Option<File>) -> Result<std::process::Output>) -> Result<CapturedScriptSource> {
    let absolute = if script.is_absolute() {
        script.to_path_buf()
    } else {
        std::env::current_dir()?.join(script)
    };
    let script = absolute.as_path();
    regular_file(script)?;
    let first = response(
        &helper_arguments(script, fullmag, "inventory", options, None),
        None,
        METADATA_LIMIT,
        &mut run,
    )?;
    if first.config.is_some() || first.scene.is_some() {
        bail!("inventory must not execute authored script");
    }
    validate_capture(&first.capture, script, &fullmag)?;
    for record in &first.capture.records {
        read_pinned_to(record, std::io::sink())?;
    }
    let second = response(
        &helper_arguments(
            script,
            fullmag,
            "export",
            options,
            Some(&first.capture.inventory_sha256),
        ),
        options.material_catalog.map(material_catalog_input).transpose()?,
        export_output_limit(options),
        &mut run,
    )?;
    validate_capture(&second.capture, script, fullmag)?;
    let expects_config = !options.scene_only || options.include_run_config;
    if second.config.is_some() != expects_config
        || (options.scene_only && !second.scene.as_ref().is_some_and(Value::is_object))
        || (!options.scene_only && second.scene.is_some())
    {
        bail!("source capture returned an unexpected authoring shape");
    }
    if second.capture.inventory_sha256 != first.capture.inventory_sha256
        || serde_json::to_value(&second.capture.runtime)?
            != serde_json::to_value(&first.capture.runtime)?
        || serde_json::to_value(
            second
                .capture
                .records
                .iter()
                .map(record_identity)
                .collect::<Vec<_>>(),
        )? != serde_json::to_value(
            first
                .capture
                .records
                .iter()
                .map(record_identity)
                .collect::<Vec<_>>(),
        )?
    {
        bail!("source inventory changed during raw export");
    }
    for (before, record) in first.capture.records.iter().zip(&second.capture.records) {
        if before.absolute_path != record.absolute_path {
            bail!("capture file location changed");
        }
    }
    // Retain runtime closure and actual source reads; do not archive unrelated siblings.
    let observed: BTreeSet<&str> = second
        .capture
        .observed_reads
        .iter()
        .map(String::as_str)
        .collect();
    if observed.iter().any(|key| {
        !second
            .capture
            .records
            .iter()
            .any(|record| record.relative_path == *key)
    }) {
        bail!("capture observed an unknown file identity");
    }
    let retained: Vec<Value> = second
        .capture
        .records
        .iter()
        .filter(|record| {
            record.role == "runtime"
                || record.relative_path == second.capture.entry_relative_path
                || observed.contains(record.relative_path.as_str())
        })
        .map(record_identity)
        .collect();
    let retained_keys: BTreeSet<String> = retained
        .iter()
        .filter_map(|record| record["relative_path"].as_str().map(str::to_owned))
        .collect();
    let mut files = BTreeMap::new();
    for record in &second.capture.records {
        if retained_keys.contains(&record.relative_path) {
            files.insert(record.relative_path.clone(), read_pinned(record)?);
        } else {
            read_pinned_to(record, std::io::sink())?;
        }
    }
    let manifest = json!({"schema_version": second.capture.schema_version, "entry_relative_path": second.capture.entry_relative_path,
        "records": retained, "runtime": second.capture.runtime,
        "observed_reads": second.capture.observed_reads, "inventory_sha256": second.capture.inventory_sha256});
    Ok(CapturedScriptSource {
        config: second.config,
        scene: second.scene,
        records: second.capture.records,
        manifest,
        files,
    })
}

fn record_identity(record: &FileRecord) -> Value {
    json!({"relative_path": record.relative_path, "asset_id": record.asset_id, "sha256": record.sha256,
        "byte_count": record.byte_count, "role": record.role})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared_asset_config() -> ScriptExecutionConfig {
        let mut ir = fullmag_ir::ProblemIR::bootstrap_example();
        ir.material_field_assets = serde_json::from_value(json!([{
            "asset_id":"ku", "parameter":"ku1", "owner_object_id":"track",
            "location":"cell", "component_count":1, "unit":"J/m^3", "values":[0.0, 1.0]
        }])).unwrap();
        let mut empty = ir.clone();
        empty.material_field_assets.clear();
        serde_json::from_value(json!({
            "ir": ir,
            "stages": [
                {"ir": empty, "entrypoint_kind":"run"},
                {"ir": empty, "entrypoint_kind":"run"}
            ]
        })).unwrap()
    }

    #[test]
    fn capture_restores_only_explicitly_shared_material_assets() {
        let mut config = shared_asset_config();
        restore_shared_material_field_assets(Some(&mut config), Some(vec![0]), 4096).unwrap();
        assert_eq!(config.stages[0].ir.material_field_assets, config.ir.material_field_assets);
        assert!(config.stages[1].ir.material_field_assets.is_empty());
        restore_shared_material_field_assets(Some(&mut config), None, 0).unwrap();
    }

    #[test]
    fn capture_rejects_bad_shared_material_asset_references_before_expanding() {
        for indices in [vec![], vec![0, 0], vec![1, 0], vec![0, 2]] {
            let mut config = shared_asset_config();
            assert!(restore_shared_material_field_assets(Some(&mut config), Some(indices), 4096).is_err());
            assert!(config.stages[0].ir.material_field_assets.is_empty());
        }
        let mut config = shared_asset_config();
        config.stages[1].ir.material_field_assets = config.ir.material_field_assets.clone();
        assert!(restore_shared_material_field_assets(Some(&mut config), Some(vec![0, 1]), 4096).is_err());
        assert!(config.stages[0].ir.material_field_assets.is_empty());
        let mut config = shared_asset_config();
        assert!(restore_shared_material_field_assets(Some(&mut config), Some(vec![0, 1]), 1).is_err());
        assert!(config.stages[0].ir.material_field_assets.is_empty());
        config.ir.material_field_assets.clear();
        assert!(restore_shared_material_field_assets(Some(&mut config), Some(vec![0]), 4096).is_err());
        assert!(restore_shared_material_field_assets(None, Some(vec![0]), 4096).is_err());
    }
    #[test]
    fn only_exports_with_run_config_accept_large_responses() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;

        let mut stdout = vec![b' '; 12 * 1024 * 1024];
        stdout.extend_from_slice(br#"{"capture":{"schema_version":"test","entry_relative_path":"source/study.py","records":[],"runtime":{},"inventory_sha256":"test"}}"#);
        let run_config = CaptureOptions {
            scene_only: true,
            include_run_config: true,
            ..Default::default()
        };
        let scene_only = CaptureOptions {
            include_run_config: false,
            ..run_config
        };
        for (options, accepted) in [
            (scene_only, false),
            (run_config, true),
            (CaptureOptions::default(), true),
        ] {
            let limit = export_output_limit(&options);
            let received = response(&[], None, limit, &mut |_, maximum, _| {
                assert_eq!(maximum, limit);
                Ok(std::process::Output {
                    status: std::process::ExitStatus::from_raw(0),
                    stdout: stdout.clone(),
                    stderr: Vec::new(),
                })
            });
            assert_eq!(received.is_ok(), accepted);
        }

        let oversized = response(&[], None, RUN_CONFIG_RESPONSE_LIMIT, &mut |_, _, _| {
            Ok(std::process::Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: vec![b' '; RUN_CONFIG_RESPONSE_LIMIT],
                stderr: vec![b'!'],
            })
        });
        assert_eq!(
            oversized.err().unwrap().to_string(),
            format!("accepted source capture output exceeds the {RUN_CONFIG_RESPONSE_LIMIT} byte limit"),
        );
    }

    #[test]
    fn passes_a_rewound_snapshot_only_to_the_export_phase() {
        let payload = br#"[{"source":{"version":{"family":"yig","version":"sample"}}}]"#;
        let mut input = material_catalog_input(payload).unwrap();
        let mut read = Vec::new();
        input.read_to_end(&mut read).unwrap();
        assert_eq!(read, payload);
        assert!(material_catalog_input(&vec![0; MATERIAL_CATALOG_LIMIT + 1]).is_err());

        let options = CaptureOptions {
            material_catalog: Some(payload),
            ..Default::default()
        };
        for (phase, expected) in [("inventory", false), ("export", true)] {
            let args = helper_arguments(Path::new("study.py"), Path::new("fullmag"), phase, &options, None);
            assert_eq!(args.iter().any(|arg| arg == "--material-catalog-stdin"), expected);
        }
    }

    #[test]
    fn forwards_only_the_bounded_material_alias_from_a_lookup_failure() {
        for bad in ["yig", "yig.a.b", "YIG.test", "yig._hidden", "yig.sample extra"] {
            let message = format!("source_capture_missing_material_version: {bad}\n");
            assert_eq!(material_catalog_lookup_error(message.as_bytes()), None);
        }
        assert_eq!(
            material_catalog_lookup_error(b"source_capture_missing_material_version: yig.sample_1\n"),
            Some(("yig.sample_1", false))
        );
        assert_eq!(
            material_catalog_lookup_error(b"source_capture_material_catalog_unavailable: yig.sample_1\n"),
            Some(("yig.sample_1", true))
        );
    }

    #[test]
    fn normal_and_verbatim_windows_spellings_share_identity() {
        assert!(
            same_path_spelling(Path::new(r"\\?\D:\script.py"), Path::new(r"D:\script.py")).unwrap()
        );
        assert!(same_path_spelling(
            Path::new(r"\\?\UNC\server\share\script.py"),
            Path::new(r"\\server\share\script.py")
        )
        .unwrap());
        assert!(
            !same_path_spelling(Path::new(r"\\?\D:\script.py"), Path::new(r"D:\other.py")).unwrap()
        );
    }

    #[test]
    fn revalidation_rejects_changed_inventory_even_when_not_in_retained_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("runtime.bin");
        std::fs::write(&path, b"before").unwrap();
        let capture = CapturedScriptSource {
            config: None, scene: None, manifest: json!({}), files: BTreeMap::new(),
            records: vec![FileRecord {
                relative_path: "runtime/runtime.bin".into(), asset_id: "unused".into(),
                sha256: format!("{:x}", Sha256::digest(b"before")), byte_count: 6,
                role: "runtime".into(), absolute_path: path.clone(),
            }],
        };
        capture.verify_unchanged().unwrap();
        std::fs::write(path, b"after!").unwrap();
        assert!(capture.verify_unchanged().is_err());
    }

    #[test]
    fn fixed_payload_reader_rejects_long_and_short_inputs() {
        let mut longer = std::io::Cursor::new([1u8, 2, 3, 4]);
        assert!(copy_exact_payload(&mut longer, 3, std::io::sink()).is_err());
        let mut shorter = std::io::Cursor::new([1u8, 2]);
        assert!(copy_exact_payload(&mut shorter, 3, std::io::sink()).is_err());
        let mut exact = std::io::Cursor::new([1u8, 2, 3]);
        let mut bytes = Vec::new();
        let digest = copy_exact_payload(&mut exact, 3, &mut bytes).unwrap();
        assert_eq!(bytes, vec![1, 2, 3]);
        assert_eq!(digest, crate::study_artifact_content_sha256(&bytes));
    }

    #[test]
    fn captured_paths_reject_escape_alias_and_control_characters() {
        for value in [
            "../a", "/a", "a/../b", "a\\b", "C:/a", "a//b", "a/./b", "a\nb",
        ] {
            assert!(!portable_relative(value), "{value}");
        }
        assert!(portable_relative("source/assets/input.json"));
    }
}
