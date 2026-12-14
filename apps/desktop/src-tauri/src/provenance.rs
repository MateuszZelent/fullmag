//! Project provenance, desktop host adapter: delegates reading and writing
//! (`record_save`, `record_run`, `record_preview`, `validate_preview`,
//! `set_document`, `carry_thumbnail`, `stamp_envelope`) to the shared
//! `fullmag_workspace_inspect::provenance` module and keeps only desktop-host
//! identity discovery (`author_identity`).

use serde_json::{json, Value};
use std::process::Command;

pub use fullmag_workspace_inspect::provenance::{
    carry_thumbnail, normalise_run, parse_provenance, read_from_archive, record_preview,
    record_run, record_save, set_document, stamp_envelope, unrecorded, validate_preview,
    MAX_INLINE_THUMBNAIL_BYTES, PNG_SIGNATURE, PREVIEW_COLOURINGS, PROVENANCE_PATH, RUN_STATUSES,
    THUMBNAIL_PATH,
};

fn git_config(key: &str) -> Option<String> {
    let output = Command::new("git").args(["config", "--get", key]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Who the current user is, for the greeting and for crediting new work: git
/// config first (the name a physicist already commits under), then the OS
/// user. Either may be absent; the greeting then stays generic.
pub fn author_identity() -> Value {
    let name = git_config("user.name")
        .or_else(|| std::env::var("USERNAME").ok().filter(|s| !s.is_empty()))
        .or_else(|| std::env::var("USER").ok().filter(|s| !s.is_empty()));
    let source = if git_config("user.name").is_some() {
        "git"
    } else if name.is_some() {
        "os"
    } else {
        "none"
    };
    json!({
        "name": name,
        "email": git_config("user.email"),
        "source": source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalises_a_full_document_and_drops_bad_entries_individually() {
        let doc = json!({
            "authors": [
                {"name": "A. Author", "role": "creator", "orcid": "0000-0001"},
                {"role": "creator"},
                {"name": "B", "role": "wizard"}
            ],
            "citation": {"doi": "10.1/x", "unknown": "ignored"},
            "history": [
                {"revision": 2, "at": "2026-10-01T00:00:00Z", "kind": "edit",
                 "summary": "cell z 10 -> 5 nm", "changes": ["z", 5]},
                {"revision": 3, "at": "t", "kind": "teleport", "summary": "bad kind"},
                {"at": "t", "kind": "edit", "summary": "no revision"}
            ],
            "runs": [
                {"run_id": "r-1", "started_at": "t", "status": "ready", "frames": 12},
                {"run_id": "r-2", "started_at": "t", "status": "melted"}
            ]
        });
        let parsed = parse_provenance(doc.to_string().as_bytes()).unwrap();
        assert_eq!(parsed["recorded"], true);
        assert_eq!(parsed["authors"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["authors"][1]["role"], "contributor");
        assert_eq!(parsed["citation"], json!({"doi": "10.1/x"}));
        assert_eq!(parsed["history"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["history"][0]["changes"], json!(["z"]));
        assert_eq!(parsed["runs"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["runs"][0]["frames"], 12);
    }

    #[test]
    fn the_first_save_creates_the_record_with_a_creator() {
        let identity = json!({"name": "Anna", "email": "a@x.org"});
        let bytes = record_save(None, &identity, "2026-10-04T10:00:00Z", 3).unwrap();
        let parsed = parse_provenance(&bytes).unwrap();
        assert_eq!(parsed["authors"][0]["name"], "Anna");
        assert_eq!(parsed["authors"][0]["role"], "creator");
        assert_eq!(parsed["authors"][0]["email"], "a@x.org");
        assert_eq!(parsed["history"][0]["revision"], 3);
        assert_eq!(parsed["history"][0]["by"], "Anna");
        assert_eq!(parsed["history"][0]["summary"], "Saved revision 3");
    }

    #[test]
    fn later_saves_append_and_add_new_people_as_contributors() {
        let first = record_save(None, &json!({"name": "Anna"}), "t1", 1).unwrap();
        let second = record_save(Some(&first), &json!({"name": "Jan"}), "t2", 2).unwrap();
        let third = record_save(Some(&second), &json!({"name": "Jan"}), "t3", 3).unwrap();
        let parsed = parse_provenance(&third).unwrap();
        assert_eq!(parsed["authors"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["authors"][1]["role"], "contributor");
        assert_eq!(parsed["history"].as_array().unwrap().len(), 3);
        assert_eq!(parsed["history"][0]["revision"], 1);
    }

    #[test]
    fn unknown_fields_and_runs_survive_a_save() {
        let before = json!({"citation": {"doi": "10.1/x"}, "runs": [
            {"run_id": "r-1", "started_at": "t", "status": "ready"}
        ], "note": "kept"});
        let bytes = record_save(Some(before.to_string().as_bytes()), &json!({}), "t", 2).unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["note"], "kept");
        assert_eq!(raw["citation"]["doi"], "10.1/x");
        assert_eq!(raw["runs"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn an_unknown_user_adds_a_history_entry_but_no_author() {
        let bytes = record_save(None, &json!({"name": null}), "t", 1).unwrap();
        let parsed = parse_provenance(&bytes).unwrap();
        assert_eq!(parsed["authors"], json!([]));
        assert!(parsed["history"][0].get("by").is_none());
    }

    #[test]
    fn a_damaged_previous_record_is_an_error_so_it_can_be_left_alone() {
        assert!(record_save(Some(b"{ nope"), &json!({}), "t", 1).is_err());
        assert!(record_save(Some(b"[1,2]"), &json!({}), "t", 1).is_err());
        assert!(record_save(Some(br#"{"history": 5}"#), &json!({}), "t", 1).is_err());
    }

    #[test]
    fn invalid_json_is_an_error_not_an_empty_record() {
        assert!(parse_provenance(b"{ not json").is_err());
    }

    #[test]
    fn an_empty_object_is_recorded_but_empty() {
        let parsed = parse_provenance(b"{}").unwrap();
        assert_eq!(parsed["recorded"], true);
        assert_eq!(parsed["history"], json!([]));
    }

    #[test]
    fn a_project_without_the_document_reports_unrecorded() {
        let value = unrecorded();
        assert_eq!(value["recorded"], false);
        assert_eq!(value["runs"], json!([]));
    }

    fn run(id: &str, status: &str) -> Value {
        json!({"run_id": id, "started_at": "t0", "status": status, "frames": 3})
    }

    #[test]
    fn a_run_is_appended_with_a_history_entry_and_replaced_by_id() {
        let first = record_run(None, &run("r-1", "running"), &json!({"name": "Anna"}), "t1", 1).unwrap();
        let second = record_run(Some(&first), &run("r-2", "ready"), &json!({}), "t2", 2).unwrap();
        let third = record_run(Some(&second), &run("r-1", "failed"), &json!({}), "t3", 3).unwrap();
        let parsed = parse_provenance(&third).unwrap();
        let runs = parsed["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0]["run_id"], "r-1");
        assert_eq!(runs[0]["status"], "failed");
        assert_eq!(runs[1]["status"], "ready");
        let history = parsed["history"].as_array().unwrap();
        assert_eq!(history.len(), 3);
        assert_eq!(history[0]["kind"], "run");
        assert_eq!(history[0]["run_id"], "r-1");
        assert_eq!(history[0]["revision"], 1);
        assert_eq!(history[0]["by"], "Anna");
        assert_eq!(history[0]["summary"], "Run r-1 finished: running");
        assert!(history[1].get("by").is_none());
    }

    #[test]
    fn recording_a_run_preserves_unknown_fields_and_other_content() {
        let before = json!({
            "citation": {"doi": "10.1/x"},
            "note": "kept",
            "history": [{"revision": 1, "at": "t", "kind": "edit", "summary": "s", "extra": 1}],
            "runs": [{"run_id": "r-0", "started_at": "t", "status": "ready"}]
        });
        let bytes = record_run(Some(before.to_string().as_bytes()), &run("r-1", "ready"), &json!({}), "t", 2).unwrap();
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["note"], "kept");
        assert_eq!(raw["citation"]["doi"], "10.1/x");
        assert_eq!(raw["history"][0]["extra"], 1);
        assert_eq!(raw["runs"].as_array().unwrap().len(), 2);
        assert_eq!(raw["runs"][0]["run_id"], "r-0");
    }

    #[test]
    fn a_damaged_previous_record_or_an_invalid_run_is_an_error() {
        let ok = run("r-1", "ready");
        assert!(record_run(Some(b"{ nope"), &ok, &json!({}), "t", 1).is_err());
        assert!(record_run(Some(b"[1]"), &ok, &json!({}), "t", 1).is_err());
        assert!(record_run(Some(br#"{"runs": 5}"#), &ok, &json!({}), "t", 1).is_err());
        assert!(record_run(Some(br#"{"history": 5}"#), &ok, &json!({}), "t", 1).is_err());
        assert!(record_run(None, &run("r-1", "melted"), &json!({}), "t", 1).is_err());
        assert!(record_run(None, &json!({"run_id": "r", "status": "ready"}), &json!({}), "t", 1).is_err());
        assert!(record_run(None, &run("", "ready"), &json!({}), "t", 1).is_err());
        assert!(record_run(None, &json!("run"), &json!({}), "t", 1).is_err());
    }

    #[test]
    fn a_preview_is_recorded_and_exposed_with_unknown_fields_kept() {
        let doc = record_run(Some(br#"{"note": "kept"}"#), &run("r-1", "ready"), &json!({}), "t", 1).unwrap();
        let bytes = record_preview(&doc, "mz-diverging", "r-1", "t9").unwrap();
        let parsed = parse_provenance(&bytes).unwrap();
        assert_eq!(parsed["preview"], json!({"colouring": "mz-diverging", "run_id": "r-1", "at": "t9"}));
        let raw: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw["note"], "kept");
        assert!(parse_provenance(b"{}").unwrap().get("preview").is_none());
    }

    #[test]
    fn previews_must_be_small_pngs_under_a_known_colouring() {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(b"data");
        assert!(validate_preview(&png, "hsl-sphere").is_ok());
        assert!(validate_preview(&png, "none").is_ok());
        assert!(validate_preview(b"GIF89a....", "hsl-sphere").is_err());
        assert!(validate_preview(&[], "hsl-sphere").is_err());
        assert!(validate_preview(&png, "rainbow").is_err());
        assert!(validate_preview(&png, "").is_err());
        let mut huge = PNG_SIGNATURE.to_vec();
        huge.resize(MAX_INLINE_THUMBNAIL_BYTES + 1, 0);
        assert!(validate_preview(&huge, "hsl-sphere").is_err());
        huge.truncate(MAX_INLINE_THUMBNAIL_BYTES);
        assert!(validate_preview(&huge, "hsl-sphere").is_ok());
    }
}
