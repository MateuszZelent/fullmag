//! Read and write sides of project provenance: who made a project, what
//! changed and what was computed. Backs the start screen's Authors, History
//! and Runs tabs, the author list in the recent index, the browser inspector,
//! and both desktop and server-side Save / Record Outcome writers.
//!
//! The data lives in one opaque archive document, `project/provenance.json`.
//! Opaque documents under `project/` survive load and save unchanged, so no
//! archive-format change is needed and a project without the document is
//! simply one that predates provenance tracking, which is reported as such.

pub use crate::project::{MAX_INLINE_THUMBNAIL_BYTES, PNG_SIGNATURE, THUMBNAIL_PATH};
use fullmag_application::{
    FileProjectRepository, OpaqueDocument, ProjectEnvelope, ProjectRepository, ProjectSource,
};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const PROVENANCE_PATH: &str = "project/provenance.json";

const HISTORY_KINDS: [&str; 5] = ["edit", "run", "migrate", "import", "restore"];
pub const RUN_STATUSES: [&str; 5] = ["queued", "running", "ready", "failed", "cancelled"];
const ROLES: [&str; 3] = ["creator", "contributor", "maintainer"];

/// Colour mappings a stored preview may declare, so a thumbnail is never read
/// under the wrong convention.
pub const PREVIEW_COLOURINGS: [&str; 4] = ["hsl-sphere", "mz-diverging", "scalar-viridis", "none"];

fn string_field(map: &Map<String, Value>, key: &str) -> Option<Value> {
    map.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| Value::String(s.to_string()))
}

fn copy_strings(source: &Map<String, Value>, target: &mut Map<String, Value>, keys: &[&str]) {
    for key in keys {
        if let Some(value) = string_field(source, key) {
            target.insert((*key).into(), value);
        }
    }
}

fn normalise_author(value: &Value) -> Option<Value> {
    let map = value.as_object()?;
    let name = map.get("name")?.as_str().filter(|s| !s.is_empty())?;
    let role = map
        .get("role")
        .and_then(Value::as_str)
        .filter(|r| ROLES.contains(r))
        .unwrap_or("contributor");
    let mut author = Map::new();
    author.insert("name".into(), Value::String(name.to_string()));
    author.insert("role".into(), Value::String(role.to_string()));
    copy_strings(map, &mut author, &["email", "affiliation", "orcid"]);
    Some(Value::Object(author))
}

fn normalise_history(value: &Value) -> Option<Value> {
    let map = value.as_object()?;
    let revision = map.get("revision")?.as_u64()?;
    let at = map.get("at")?.as_str()?;
    let kind = map
        .get("kind")?
        .as_str()
        .filter(|k| HISTORY_KINDS.contains(k))?;
    let summary = map.get("summary")?.as_str()?;
    let mut entry = Map::new();
    entry.insert("revision".into(), json!(revision));
    entry.insert("at".into(), Value::String(at.to_string()));
    entry.insert("kind".into(), Value::String(kind.to_string()));
    entry.insert("summary".into(), Value::String(summary.to_string()));
    copy_strings(map, &mut entry, &["by", "run_id"]);
    if let Some(changes) = map.get("changes").and_then(Value::as_array) {
        let changes: Vec<Value> = changes
            .iter()
            .filter_map(|c| c.as_str().map(|s| Value::String(s.to_string())))
            .collect();
        if !changes.is_empty() {
            entry.insert("changes".into(), Value::Array(changes));
        }
    }
    if let Some(restorable) = map.get("restorable").and_then(Value::as_bool) {
        entry.insert("restorable".into(), Value::Bool(restorable));
    }
    Some(Value::Object(entry))
}

pub fn normalise_run(value: &Value) -> Option<Value> {
    let map = value.as_object()?;
    let run_id = map.get("run_id")?.as_str()?;
    let started_at = map.get("started_at")?.as_str()?;
    let status = map
        .get("status")?
        .as_str()
        .filter(|s| RUN_STATUSES.contains(s))?;
    let mut run = Map::new();
    run.insert("run_id".into(), Value::String(run_id.to_string()));
    run.insert("started_at".into(), Value::String(started_at.to_string()));
    run.insert("status".into(), Value::String(status.to_string()));
    copy_strings(map, &mut run, &["finished_at", "device", "backend", "error"]);
    for key in ["revision", "output_bytes", "frames"] {
        if let Some(number) = map.get(key).and_then(Value::as_u64) {
            run.insert(key.into(), json!(number));
        }
    }
    if let Some(seconds) = map.get("duration_seconds").and_then(Value::as_f64) {
        run.insert("duration_seconds".into(), json!(seconds));
    }
    for key in ["fields", "output_fields", "quantities"] {
        if let Some(items) = map.get(key).and_then(Value::as_array) {
            let fields: Vec<Value> = items
                .iter()
                .filter_map(|item| item.as_str().filter(|s| !s.is_empty()).map(|s| Value::String(s.to_string())))
                .collect();
            if !fields.is_empty() {
                run.insert("fields".into(), Value::Array(fields));
                break;
            }
        }
    }
    Some(Value::Object(run))
}

fn normalise_list(root: &Value, key: &str, one: fn(&Value) -> Option<Value>) -> Vec<Value> {
    root.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(one)
        .collect()
}

/// Normalise a provenance document. Entries that do not fit the schema are
/// dropped one by one, so a single bad record never hides the rest. Invalid
/// JSON is an error; the caller treats it as "unreadable", not as "empty".
pub fn parse_provenance(bytes: &[u8]) -> Result<Value, String> {
    let root: Value =
        serde_json::from_slice(bytes).map_err(|error| format!("provenance is not valid JSON ({error})"))?;
    let mut citation = Map::new();
    if let Some(map) = root.get("citation").and_then(Value::as_object) {
        copy_strings(map, &mut citation, &["doi", "url", "preferred_bibtex", "license"]);
    }
    let mut parsed = json!({
        "recorded": true,
        "authors": normalise_list(&root, "authors", normalise_author),
        "citation": Value::Object(citation),
        "history": normalise_list(&root, "history", normalise_history),
        "runs": normalise_list(&root, "runs", normalise_run),
    });
    if let Some(preview) = root.get("preview").and_then(normalise_preview) {
        parsed["preview"] = preview;
    }
    Ok(parsed)
}

fn normalise_preview(value: &Value) -> Option<Value> {
    let map = value.as_object()?;
    let colouring = map.get("colouring")?.as_str().filter(|c| !c.is_empty())?;
    let mut preview = Map::new();
    preview.insert("colouring".into(), Value::String(colouring.to_string()));
    copy_strings(map, &mut preview, &["run_id", "at"]);
    Some(Value::Object(preview))
}

/// What a project with no provenance document reports: empty, and flagged as
/// never recorded so the renderer can say it predates tracking.
pub fn unrecorded() -> Value {
    json!({
        "recorded": false,
        "authors": [],
        "citation": {},
        "history": [],
        "runs": [],
    })
}

/// Read the provenance of the archive at `path`.
pub fn read_from_archive(path: &Path) -> Result<Value, String> {
    let opened = FileProjectRepository::new()
        .open(ProjectSource::Path(path.to_path_buf()))
        .map_err(|error| error.to_string())?;
    match opened
        .envelope
        .opaque_documents
        .iter()
        .find(|document| document.path() == PROVENANCE_PATH)
    {
        Some(document) => parse_provenance(document.bytes()),
        None => Ok(unrecorded()),
    }
}

/// The stored document as a JSON object, or an empty one when there is none. A
/// document that cannot be extended is an error so callers leave it untouched.
fn parse_previous(previous: Option<&[u8]>) -> Result<Value, String> {
    match previous {
        Some(bytes) => {
            let parsed: Value = serde_json::from_slice(bytes)
                .map_err(|error| format!("existing provenance is not valid JSON ({error})"))?;
            if !parsed.is_object() {
                return Err("existing provenance is not a JSON object".into());
            }
            Ok(parsed)
        }
        None => Ok(json!({})),
    }
}

/// Append one save to a provenance document and return the new bytes.
///
/// `previous` is the document already stored in the target file, which is the
/// source of truth for history: the archive a client sends back can predate
/// earlier saves and must never overwrite them. History is append-only. The
/// person saving is added to `authors` if absent (the first author of a record
/// is the creator, later ones contributors) and credited on the entry. The
/// summary only says what is known, that a revision was saved. Unknown fields
/// of the existing document are preserved. A previous document that is not a
/// JSON object is an error, so the caller can leave it untouched.
pub fn record_save(
    previous: Option<&[u8]>,
    identity: &Value,
    at: &str,
    revision: u64,
) -> Result<Vec<u8>, String> {
    let mut root = parse_previous(previous)?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| "provenance root is not an object".to_string())?;

    let name = identity
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty());

    if let Some(name) = name {
        let authors = object
            .entry("authors")
            .or_insert_with(|| Value::Array(Vec::new()));
        let list = authors
            .as_array_mut()
            .ok_or_else(|| "existing provenance authors is not an array".to_string())?;
        let known = list
            .iter()
            .any(|a| a.get("name").and_then(Value::as_str) == Some(name));
        if !known {
            let role = if list.is_empty() {
                "creator"
            } else {
                "contributor"
            };
            let mut author = Map::new();
            author.insert("name".into(), Value::String(name.to_string()));
            author.insert("role".into(), Value::String(role.to_string()));
            if let Some(email) = identity
                .get("email")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
            {
                author.insert("email".into(), Value::String(email.to_string()));
            }
            list.push(Value::Object(author));
        }
    }

    let history = object
        .entry("history")
        .or_insert_with(|| Value::Array(Vec::new()));
    let list = history
        .as_array_mut()
        .ok_or_else(|| "existing provenance history is not an array".to_string())?;
    let mut entry = Map::new();
    entry.insert("revision".into(), json!(revision));
    entry.insert("at".into(), Value::String(at.to_string()));
    entry.insert("kind".into(), Value::String("edit".into()));
    entry.insert(
        "summary".into(),
        Value::String(format!("Saved revision {revision}")),
    );
    if let Some(name) = name {
        entry.insert("by".into(), Value::String(name.to_string()));
    }
    list.push(Value::Object(entry));

    serde_json::to_vec_pretty(&root).map_err(|error| error.to_string())
}

/// Upsert one run record and append the matching history entry; return the new
/// bytes. `run` is normalised through the run schema and rejected when it does
/// not fit. A run with the same `run_id` is replaced, any other is appended;
/// other runs and unknown fields of the existing document are preserved. A
/// damaged `previous` is an error, so the caller leaves it byte for byte.
pub fn record_run(
    previous: Option<&[u8]>,
    run: &Value,
    identity: &Value,
    at: &str,
    revision: u64,
) -> Result<Vec<u8>, String> {
    let run = normalise_run(run).ok_or_else(|| {
        format!(
            "run record is invalid: it needs run_id, started_at and a status of {}",
            RUN_STATUSES.join("|")
        )
    })?;
    let run_id = run["run_id"].as_str().unwrap_or_default().to_string();
    if run_id.is_empty() {
        return Err("run record is invalid: run_id must not be empty".into());
    }
    let status = run["status"].as_str().unwrap_or_default().to_string();
    let mut root = parse_previous(previous)?;
    let object = root
        .as_object_mut()
        .ok_or_else(|| "provenance root is not an object".to_string())?;

    let runs = object
        .entry("runs")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| "existing provenance runs is not an array".to_string())?;
    match runs
        .iter_mut()
        .find(|existing| existing.get("run_id").and_then(Value::as_str) == Some(run_id.as_str()))
    {
        Some(existing) => *existing = run,
        None => runs.push(run),
    }

    let history = object
        .entry("history")
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or_else(|| "existing provenance history is not an array".to_string())?;
    let mut entry = Map::new();
    entry.insert("revision".into(), json!(revision));
    entry.insert("at".into(), Value::String(at.to_string()));
    entry.insert("kind".into(), Value::String("run".into()));
    entry.insert(
        "summary".into(),
        Value::String(format!("Run {run_id} finished: {status}")),
    );
    if let Some(name) = identity
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
    {
        entry.insert("by".into(), Value::String(name.to_string()));
    }
    entry.insert("run_id".into(), Value::String(run_id));
    history.push(Value::Object(entry));

    serde_json::to_vec_pretty(&root).map_err(|error| error.to_string())
}

/// Record how the stored preview was coloured, and which run produced it.
/// Unknown fields of the document are preserved.
pub fn record_preview(
    previous: &[u8],
    colouring: &str,
    run_id: &str,
    at: &str,
) -> Result<Vec<u8>, String> {
    let mut root = parse_previous(Some(previous))?;
    root["preview"] = json!({"colouring": colouring, "run_id": run_id, "at": at});
    serde_json::to_vec_pretty(&root).map_err(|error| error.to_string())
}

/// Check a preview before it is stored: a PNG small enough for the index to
/// inline, under a known colour mapping.
pub fn validate_preview(png: &[u8], colouring: &str) -> Result<(), String> {
    if !PREVIEW_COLOURINGS.contains(&colouring) {
        return Err(format!(
            "unknown preview colouring `{colouring}`; expected one of {}",
            PREVIEW_COLOURINGS.join(", ")
        ));
    }
    if !png.starts_with(&PNG_SIGNATURE) {
        return Err("preview is not a PNG image".into());
    }
    if png.len() > MAX_INLINE_THUMBNAIL_BYTES {
        return Err(format!(
            "preview is {} bytes; the limit is {MAX_INLINE_THUMBNAIL_BYTES}",
            png.len()
        ));
    }
    Ok(())
}

/// Set an opaque document of a candidate, replacing any with the same path.
pub fn set_document(
    candidate: &mut ProjectEnvelope,
    path: &str,
    bytes: Vec<u8>,
) -> Result<(), String> {
    let document = OpaqueDocument::new(path, bytes).map_err(|error| error.to_string())?;
    candidate
        .opaque_documents
        .retain(|existing| existing.path() != path);
    candidate.opaque_documents.push(document);
    Ok(())
}

/// Keep the stored thumbnail when the candidate archive lacks one, so an
/// ordinary Save never deletes it. Only the host or server writes the thumbnail.
pub fn carry_thumbnail(candidate: &mut ProjectEnvelope, stored: Option<&OpaqueDocument>) {
    let Some(stored) = stored else { return };
    if candidate
        .opaque_documents
        .iter()
        .any(|existing| existing.path() == THUMBNAIL_PATH)
    {
        return;
    }
    candidate.opaque_documents.push(stored.clone());
}

/// Stamp a candidate envelope with the provenance of the save that is about to
/// publish it. When the stored document cannot be extended, it is carried over
/// byte for byte instead, so a damaged record is never destroyed by a save.
pub fn stamp_envelope(
    candidate: &mut ProjectEnvelope,
    stored: Option<&OpaqueDocument>,
    identity: &Value,
    at: &str,
    revision: u64,
) {
    let bytes = match record_save(stored.map(OpaqueDocument::bytes), identity, at, revision) {
        Ok(bytes) => bytes,
        Err(_) => match stored {
            Some(document) => document.bytes().to_vec(),
            None => return,
        },
    };
    let Ok(document) = OpaqueDocument::new(PROVENANCE_PATH, bytes) else {
        return;
    };
    candidate
        .opaque_documents
        .retain(|existing| existing.path() != PROVENANCE_PATH);
    candidate.opaque_documents.push(document);
}
