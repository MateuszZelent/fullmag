//! `/v2/workspace/...`: the per-user workspace database over HTTP.
//!
//! Operations are tested through the `*_at(db_path)` functions, which need no
//! process environment; a few router-level tests set `FULLMAG_STATE_DIR` under
//! a lock to prove the wiring (paths, methods, status codes, headers).

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use fullmag_application::{
    FileProjectRepository, OpaqueDocument, ProjectEnvelope, ProjectId, ProjectRepository,
};
use fullmag_ir::MeshIR;
use fullmag_quantities::fem_state_field::FemP1MagnetizationFieldSemantics;
use fullmag_session::solution_field_geometry::{
    SavedFemP1FieldGeometry, SavedFieldRepresentationEvidence, FEM_P1_GEOMETRY_SCHEMA,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tower::ServiceExt;

use super::{body_bytes, body_json, build_v2_router, test_app_state};
use crate::router_v2::handlers::workspace_items::{
    add_item_at, forget_item_at, frames_at, get_item_at, get_setting_at, history_at, list_items_at,
    pin_item_at, put_roots_at, put_setting_at, roots_at, scan_at, thumbnail_at, validate_roots,
};
use crate::schemas::workspace_items::{
    ItemDetail, WorkspaceAddRequest, WorkspaceFramesQuery, WorkspaceHistoryQuery, WorkspaceItemKind, WorkspaceItemStatus,
    WorkspaceItemsQuery, WorkspaceOpenState, WorkspaceRoot, WorkspaceRootsSource,
    WorkspaceThumbnailOrigin,
};
use fullmag_workspace_inspect::manifest::{write_run_manifest, RunManifest, RunSource};
use fullmag_workspace_inspect::scanner::ScanOptions;

static ENV_LOCK: Mutex<()> = Mutex::new(());

const PNG: [u8; 12] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];

struct Fixture {
    dir: tempfile::TempDir,
    db: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("state").join("workspace.db");
        Self { dir, db }
    }

    fn work(&self) -> PathBuf {
        let work = self.dir.path().join("work");
        fs::create_dir_all(&work).unwrap();
        work
    }
}

fn query(kind: &str) -> WorkspaceItemsQuery {
    WorkspaceItemsQuery {
        kind: Some(kind.to_string()),
        ..WorkspaceItemsQuery::default()
    }
}

fn write_script(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn write_project(path: &Path, id: &str, thumbnail: bool) {
    let mut envelope = ProjectEnvelope::blank(ProjectId::parse(id).unwrap(), "Wall").unwrap();
    if thumbnail {
        envelope
            .opaque_documents
            .push(OpaqueDocument::new("project/preview/thumb.png", PNG.to_vec()).unwrap());
    }
    let bytes = FileProjectRepository::new().encode_archive(&envelope).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn write_results(dir: &Path, script: Option<&Path>) {
    fs::create_dir_all(dir.join("artifacts")).unwrap();
    fs::write(dir.join(".zgroup"), r#"{"zarr_format":2}"#).unwrap();
    fs::write(
        dir.join(".zattrs"),
        json!({"fullmag_schema": "fullmag.script_results.v1"}).to_string(),
    )
    .unwrap();
    fs::write(
        dir.join("artifacts/scalars.csv"),
        "step,time,mx\n1,1e-13,0.1\n2,2e-13,0.2\n",
    )
    .unwrap();
    fs::write(
        dir.join("artifacts/metadata.json"),
        r#"{"status":"completed","scalar_rows":2,"field_snapshots":0}"#,
    )
    .unwrap();
    if let Some(script) = script {
        let manifest = RunManifest::new(
            "run-1",
            RunSource {
                kind: "script".into(),
                path: script.display().to_string(),
                sha256: None,
                project_id: None,
                revision: None,
            },
            "0.1.0",
            "2026-10-05T10:00:00.000Z",
        );
        write_run_manifest(dir, &manifest).unwrap();
    }
}

fn add(fixture: &Fixture, path: &Path) -> crate::schemas::workspace_items::WorkspaceItem {
    add_item_at(
        &fixture.db,
        &WorkspaceAddRequest {
            path: path.display().to_string(),
            kind: None,
        },
    )
    .unwrap_or_else(|error| panic!("add {}: {}", path.display(), error.message))
}

// ── list ───────────────────────────────────────────────────────────────────

#[test]
fn an_empty_workspace_lists_nothing_and_says_it_was_created() {
    let fixture = Fixture::new();
    let list = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert!(list.items.is_empty());
    assert_eq!(list.outcome.state, WorkspaceOpenState::Created);
    let again = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(again.outcome.state, WorkspaceOpenState::Ready);
}

#[test]
fn added_items_list_by_kind_with_typed_fields_and_filters() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let script = work.join("wall.py");
    write_script(&script, "\"\"\"Domain wall.\"\"\"\nimport fullmag\n");
    let project = work.join("wall.fms");
    write_project(&project, "pid-wall", true);
    let results = work.join("wall.zarr");
    write_results(&results, Some(&script));

    let script_item = add(&fixture, &script);
    let project_item = add(&fixture, &project);
    let result_item = add(&fixture, &results);
    assert_eq!(script_item.kind, WorkspaceItemKind::Script);
    assert_eq!(project_item.kind, WorkspaceItemKind::Project);
    assert_eq!(result_item.kind, WorkspaceItemKind::Result);
    assert_eq!(script_item.use_count, 1, "an explicit add counts as a use");
    assert!(script_item.id.chars().all(|c| c.is_ascii_digit()));
    assert!(project_item.has_thumbnail && !script_item.has_thumbnail);
    assert_eq!(script_item.meta["summary"], "Domain wall.");
    assert!(result_item.size_bytes.unwrap_or(0) > 0, "a result's size is its folder total");
    assert!(!script_item.path.starts_with(r"\\?\"));

    let all = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(all.items.len(), 3);
    for (kind, expected) in [("project", 1), ("script", 1), ("result", 1)] {
        let list = list_items_at(&fixture.db, &query(kind)).unwrap();
        assert_eq!(list.items.len(), expected, "{kind}");
    }
    assert!(list_items_at(&fixture.db, &query("folder")).unwrap_err().status == StatusCode::BAD_REQUEST);
    let bad_sort = WorkspaceItemsQuery {
        sort: Some("shiny".into()),
        ..WorkspaceItemsQuery::default()
    };
    assert_eq!(list_items_at(&fixture.db, &bad_sort).unwrap_err().status, StatusCode::BAD_REQUEST);

    let search = WorkspaceItemsQuery {
        search: Some("WALL".into()),
        limit: Some(2),
        ..WorkspaceItemsQuery::default()
    };
    assert_eq!(list_items_at(&fixture.db, &search).unwrap().items.len(), 2);

    // A file that vanished reads as missing and can be hidden, without a write.
    fs::remove_file(&script).unwrap();
    let list = list_items_at(&fixture.db, &query("script")).unwrap();
    assert_eq!(list.items[0].status, WorkspaceItemStatus::Missing);
    let hidden = WorkspaceItemsQuery {
        kind: Some("script".into()),
        include_missing: Some(false),
        ..WorkspaceItemsQuery::default()
    };
    assert!(list_items_at(&fixture.db, &hidden).unwrap().items.is_empty());
}

#[test]
fn the_json_shape_of_an_item_is_the_documented_one() {
    let fixture = Fixture::new();
    let script = fixture.work().join("a.py");
    write_script(&script, "import fullmag\n");
    let item = add(&fixture, &script);
    let value = serde_json::to_value(&item).unwrap();
    let keys: std::collections::BTreeSet<&str> =
        value.as_object().unwrap().keys().map(String::as_str).collect();
    for key in [
        "id", "kind", "path", "name", "first_seen_at", "last_used_at", "use_count", "pinned",
        "status", "meta", "has_thumbnail", "size_bytes", "modified_at",
    ] {
        assert!(keys.contains(key), "missing {key}");
    }
    assert_eq!(value["id"], item.id);
    assert_eq!(value["kind"], "script");
    assert_eq!(value["status"], "ready");
    assert!(value["use_count"].is_number());
}

// ── detail ─────────────────────────────────────────────────────────────────

#[test]
fn a_script_detail_carries_static_facts_events_and_linked_results() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let script = work.join("wall.py");
    write_script(&script, "import os\nimport fullmag\nx = os.environ['HOME_DIR']\n");
    let results = work.join("wall.zarr");
    write_results(&results, Some(&script));
    let script_item = add(&fixture, &script);
    let result_item = add(&fixture, &results);

    let detail = get_item_at(&fixture.db, &script_item.id).unwrap();
    let ItemDetail::Script(script_detail) = &detail.detail else {
        panic!("expected a script detail");
    };
    assert_eq!(script_detail.read_error, None);
    assert_eq!(script_detail.uses_fullmag, Some(true));
    assert_eq!(script_detail.env_reads.as_deref(), Some(&["HOME_DIR".to_string()][..]));
    // Python's parser answers when an interpreter resolves; otherwise the
    // static scan stays and says why. Either way the two flags agree.
    if script_detail.syntax_checked {
        assert!(!script_detail.degraded && script_detail.degraded_reason.is_none());
        assert_eq!(script_detail.syntax.as_ref().map(|syntax| syntax.ok), Some(true));
        assert_eq!(script_detail.unresolved_imports, Some(Vec::new()));
    } else {
        assert!(script_detail.degraded && script_detail.degraded_reason.is_some());
        assert!(script_detail.syntax.is_none());
    }
    assert_eq!(detail.linked_results.len(), 1);
    assert_eq!(detail.linked_results[0].id, result_item.id);
    assert!(detail.linked_source.is_none());
    assert!(detail.read_at.ends_with('Z'));
    assert_eq!(detail.events[0].kind, "import");

    // Viewing a script after it changed records one `edit`.
    write_script(&script, "import fullmag\nx = 2\n");
    let detail = get_item_at(&fixture.db, &script_item.id).unwrap();
    assert_eq!(detail.events[0].kind, "edit");
    assert_eq!(detail.events[0].actor, "web");
    assert_eq!(detail.events[0].detail["lines_after"], 2);
    let again = get_item_at(&fixture.db, &script_item.id).unwrap();
    assert_eq!(again.events.len(), detail.events.len(), "no second edit for one change");

    // The result points back at its script.
    let detail = get_item_at(&fixture.db, &result_item.id).unwrap();
    assert_eq!(detail.linked_source.as_ref().unwrap().id, script_item.id);
    let ItemDetail::Result(result) = &detail.detail else {
        panic!("expected a result detail");
    };
    assert_eq!(result.run_id.as_deref(), Some("run-1"));
    assert_eq!(result.stages.last().unwrap().steps, Some(2));
    assert_eq!(result.format.as_deref(), Some("zarr"));
}

#[test]
fn a_project_detail_reports_the_archive_and_a_damaged_one_a_read_error_not_an_http_error() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let project = work.join("wall.fms");
    write_project(&project, "pid-wall", false);
    let item = add(&fixture, &project);
    let detail = get_item_at(&fixture.db, &item.id).unwrap();
    let ItemDetail::Project(project_detail) = &detail.detail else {
        panic!("expected a project detail");
    };
    assert_eq!(project_detail.read_error, None);
    assert_eq!(project_detail.project_id.as_deref(), Some("pid-wall"));
    assert_eq!(project_detail.mode.as_deref(), Some("read_write"));
    assert!(project_detail.summary.is_some());

    fs::write(&project, b"not a zip any more").unwrap();
    let detail = get_item_at(&fixture.db, &item.id).unwrap();
    let ItemDetail::Project(project_detail) = &detail.detail else {
        panic!("expected a project detail");
    };
    assert!(project_detail.read_error.as_deref().is_some_and(|text| !text.is_empty()));
    assert_eq!(detail.item.id, item.id);

    // A vanished script: still a 200 with the reason inside.
    let script = work.join("gone.py");
    write_script(&script, "import fullmag\n");
    let gone = add(&fixture, &script);
    fs::remove_file(&script).unwrap();
    let detail = get_item_at(&fixture.db, &gone.id).unwrap();
    assert_eq!(detail.item.status, WorkspaceItemStatus::Missing);
    assert!(detail.detail.read_error().is_some());
}

#[test]
fn bad_and_unknown_ids_are_400_and_404() {
    let fixture = Fixture::new();
    assert_eq!(get_item_at(&fixture.db, "abc").unwrap_err().status, StatusCode::BAD_REQUEST);
    assert_eq!(get_item_at(&fixture.db, "").unwrap_err().status, StatusCode::BAD_REQUEST);
    assert_eq!(get_item_at(&fixture.db, "-1").unwrap_err().status, StatusCode::BAD_REQUEST);
    assert_eq!(get_item_at(&fixture.db, "12345").unwrap_err().status, StatusCode::NOT_FOUND);
    assert_eq!(thumbnail_at(&fixture.db, "12345").unwrap_err().status, StatusCode::NOT_FOUND);
    assert_eq!(pin_item_at(&fixture.db, "12345", true).unwrap_err().status, StatusCode::NOT_FOUND);
    assert_eq!(forget_item_at(&fixture.db, "12345").unwrap_err().status, StatusCode::NOT_FOUND);
    assert_eq!(
        history_at(&fixture.db, "12345", &WorkspaceHistoryQuery::default()).unwrap_err().status,
        StatusCode::NOT_FOUND
    );
}

// ── thumbnail, pin, forget, history ────────────────────────────────────────

#[test]
fn thumbnails_pins_forget_and_history() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let project = work.join("wall.fms");
    write_project(&project, "pid-wall", true);
    let script = work.join("a.py");
    write_script(&script, "import fullmag\n");
    let project_item = add(&fixture, &project);
    let script_item = add(&fixture, &script);

    let thumbnail = thumbnail_at(&fixture.db, &project_item.id).unwrap();
    assert_eq!(thumbnail.png, PNG.to_vec());
    assert_eq!(thumbnail.sha256.len(), 64);
    assert_eq!(thumbnail_at(&fixture.db, &script_item.id).unwrap_err().status, StatusCode::NOT_FOUND);

    let pinned = pin_item_at(&fixture.db, &script_item.id, true).unwrap();
    assert!(pinned.pinned);
    let list = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(list.items[0].id, script_item.id, "pinned items come first");
    assert!(!pin_item_at(&fixture.db, &script_item.id, false).unwrap().pinned);

    let history = history_at(&fixture.db, &script_item.id, &WorkspaceHistoryQuery::default()).unwrap();
    let kinds: Vec<&str> = history.events.iter().map(|event| event.kind.as_str()).collect();
    assert_eq!(kinds, vec!["unpin", "pin", "import"]);
    assert!(history.events.iter().all(|event| event.actor == "web"));
    let limited = history_at(&fixture.db, &script_item.id, &WorkspaceHistoryQuery { limit: Some(1) }).unwrap();
    assert_eq!(limited.events.len(), 1);

    let forgotten = forget_item_at(&fixture.db, &script_item.id).unwrap();
    assert!(forgotten.forgotten);
    assert_eq!(get_item_at(&fixture.db, &script_item.id).unwrap_err().status, StatusCode::NOT_FOUND);
    let list = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(list.items.len(), 1);
    assert!(script.exists(), "forgetting never touches the file");
    // Adding it again brings it back.
    let back = add(&fixture, &script);
    assert_eq!(back.id, script_item.id);
    assert_eq!(list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap().items.len(), 2);
}

// ── roots, scan, add ───────────────────────────────────────────────────────

fn root(path: &Path) -> WorkspaceRoot {
    WorkspaceRoot {
        path: path.display().to_string(),
        kinds: Vec::new(),
        recursive: true,
        enabled: true,
    }
}

#[test]
fn concurrent_root_replacements_accept_only_one_writer() {
    use crate::router_v2::handlers::workspace_items::put_roots_at_with_policy;
    let fixture = Fixture::new();
    let work = fixture.work();
    let revision = roots_at(&fixture.db).unwrap().revision;
    let barrier = std::sync::Barrier::new(2);
    let mut statuses = std::thread::scope(|scope| {
        let save = |recursive| {
            let mut item = root(&work);
            item.recursive = recursive;
            barrier.wait();
            put_roots_at_with_policy(&fixture.db, None, &[item], &revision)
                .map_or_else(|e| e.status, |_| StatusCode::OK)
        };
        let first = scope.spawn(move || save(true));
        [save(false), first.join().unwrap()]
    });
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
}

#[test]
fn roots_are_validated_stored_and_scanned() {
    let fixture = Fixture::new();
    let work = fixture.work();
    write_script(&work.join("a.py"), "import fullmag\n");
    write_script(&work.join("sub/b.py"), "import fullmag\n");
    write_script(&work.join("plain.py"), "print(1)\n");
    write_project(&work.join("p.fms"), "pid-p", false);
    write_results(&work.join("r.zarr"), None);

    assert_eq!(roots_at(&fixture.db).unwrap().source, WorkspaceRootsSource::None);
    for bad in [
        WorkspaceRoot { path: "relative/dir".into(), ..root(&work) },
        WorkspaceRoot { path: fixture.dir.path().join("nope").display().to_string(), ..root(&work) },
        WorkspaceRoot { path: format!("{}/../work", work.display()), ..root(&work) },
        WorkspaceRoot { path: work.join("a.py").display().to_string(), ..root(&work) },
    ] {
        assert_eq!(
            put_roots_at(&fixture.db, &[bad]).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }
    assert!(validate_roots(&vec![root(&work); 65]).is_err());

    // Duplicates collapse; the stored path is the normalised spelling.
    let saved = put_roots_at(&fixture.db, &[root(&work), root(&work)]).unwrap();
    assert_eq!(saved.roots.len(), 1);
    assert_eq!(saved.source, WorkspaceRootsSource::Configured);
    assert!(!saved.roots[0].path.starts_with(r"\\?\"));
    assert_eq!(roots_at(&fixture.db).unwrap().roots.len(), 1);

    let report = scan_at(&fixture.db, None, &ScanOptions::default()).unwrap();
    assert_eq!(report.added, 4, "{report:?}");
    assert!(report.warnings.is_empty());
    let all = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(all.items.len(), 4);
    assert!(all.items.iter().all(|item| item.use_count == 0));

    let second = scan_at(&fixture.db, None, &ScanOptions::default()).unwrap();
    assert_eq!((second.added, second.updated), (0, 4));

    // An explicit root list is scanned once and not saved.
    let other = Fixture::new();
    let one_off = scan_at(&other.db, Some(&[root(&work)]), &ScanOptions::default()).unwrap();
    assert_eq!(one_off.added, 4);
    assert_eq!(roots_at(&other.db).unwrap().source, WorkspaceRootsSource::None);

    // Clearing the roots is allowed.
    let cleared = put_roots_at(&fixture.db, &[]).unwrap();
    assert_eq!(cleared.source, WorkspaceRootsSource::None);
}

#[test]
fn project_roots_the_desktop_host_scanned_are_offered_until_roots_are_saved() {
    let fixture = Fixture::new();
    let work = fixture.work();
    write_project(&work.join("p.fms"), "pid-p", false);
    {
        let (workspace, _) = fullmag_workspace::Workspace::open(&fixture.db).unwrap();
        workspace
            .set_kv(
                "recent_scanned_locations",
                &json!([{"path": work.display().to_string(), "recursive": true}]),
            )
            .unwrap();
    }
    let roots = roots_at(&fixture.db).unwrap();
    assert_eq!(roots.source, WorkspaceRootsSource::Legacy);
    assert_eq!(roots.roots[0].kinds, vec![WorkspaceItemKind::Project]);
    let report = scan_at(&fixture.db, None, &ScanOptions::default()).unwrap();
    assert_eq!(report.added, 1);
}

#[test]
fn adding_a_path_validates_kind_and_shape() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let script = work.join("a.py");
    write_script(&script, "x = 1\n");
    write_script(&work.join("notes.txt"), "x");
    let request = |path: String, kind: Option<WorkspaceItemKind>| WorkspaceAddRequest { path, kind };
    for (path, kind) in [
        ("relative.py".to_string(), None),
        (work.join("notes.txt").display().to_string(), None),
        (work.join("missing.py").display().to_string(), None),
        (work.display().to_string(), None),
        (script.display().to_string(), Some(WorkspaceItemKind::Project)),
        (format!("{}/../work/a.py", work.display()), None),
    ] {
        let error = add_item_at(&fixture.db, &request(path.clone(), kind)).unwrap_err();
        assert_eq!(error.status, StatusCode::BAD_REQUEST, "{path}: {}", error.message);
    }
    // A script that does not import fullmag can still be added explicitly.
    let item = add_item_at(&fixture.db, &request(script.display().to_string(), Some(WorkspaceItemKind::Script))).unwrap();
    assert_eq!(item.kind, WorkspaceItemKind::Script);
    assert_eq!(item.use_count, 1);
    let again = add_item_at(&fixture.db, &request(script.display().to_string(), None)).unwrap();
    assert_eq!((again.id.as_str(), again.use_count), (item.id.as_str(), 2));
}

#[test]
fn a_database_from_a_newer_schema_lists_but_refuses_writes() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let script = work.join("a.py");
    write_script(&script, "import fullmag\n");
    let item = add(&fixture, &script);
    {
        let conn = rusqlite::Connection::open(&fixture.db).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }
    let list = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert_eq!(list.items.len(), 1);
    assert_eq!(list.outcome.state, WorkspaceOpenState::ReadOnlyNewerSchema);
    assert!(list.outcome.detail.as_deref().unwrap().contains("99"));
    assert!(get_item_at(&fixture.db, &item.id).is_ok(), "reading a detail still works");
    for error in [
        pin_item_at(&fixture.db, &item.id, true).unwrap_err(),
        forget_item_at(&fixture.db, &item.id).unwrap_err(),
        put_roots_at(&fixture.db, &[]).unwrap_err(),
        scan_at(&fixture.db, None, &ScanOptions::default()).unwrap_err(),
        add_item_at(&fixture.db, &WorkspaceAddRequest { path: script.display().to_string(), kind: None }).unwrap_err(),
    ] {
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(error.code.as_deref(), Some("workspace_read_only"));
    }
}

#[test]
fn a_damaged_database_is_quarantined_and_reported() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.db.parent().unwrap()).unwrap();
    fs::write(&fixture.db, b"this is not sqlite").unwrap();
    let list = list_items_at(&fixture.db, &WorkspaceItemsQuery::default()).unwrap();
    assert!(list.items.is_empty());
    assert_eq!(list.outcome.state, WorkspaceOpenState::Quarantined);
}

// ── router level ───────────────────────────────────────────────────────────

async fn call(
    app: &axum::Router,
    method: Method,
    uri: &str,
    body: Option<Value>,
    extra: &[(&str, &str)],
) -> axum::response::Response {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let request = match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    app.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn the_routes_serve_the_workspace_over_http_with_the_documented_status_codes() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let project = work.join("wall.fms");
    write_project(&project, "pid-wall", true);
    let script = work.join("wall.py");
    write_script(&script, "import fullmag\n");
    let app = build_v2_router().with_state(test_app_state());

    let empty = call(&app, Method::GET, "/v2/workspace/items", None, &[]).await;
    assert_eq!(empty.status(), StatusCode::OK);
    let body = body_json(empty).await;
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["outcome"]["state"], "created");

    // Two clients share a baseline. Only the first replacement can commit.
    let baseline = body_json(call(&app, Method::GET, "/v2/workspace/roots", None, &[]).await).await;
    let roots = call(
        &app,
        Method::PUT,
        "/v2/workspace/roots",
        Some(json!({"expected_revision": baseline["revision"], "roots": [{"path": work.display().to_string(), "kinds": ["project", "script"]}]})),
        &[],
    )
    .await;
    assert_eq!(roots.status(), StatusCode::OK);
    let stale = call(
        &app, Method::PUT, "/v2/workspace/roots",
        Some(json!({"expected_revision": baseline["revision"], "roots": []})), &[],
    ).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let scan = call(&app, Method::POST, "/v2/workspace/scan", None, &[]).await;
    assert_eq!(scan.status(), StatusCode::OK);
    let report = body_json(scan).await;
    assert_eq!(report["added"], 2);
    assert_eq!(report["warnings"], json!([]));
    let bad_scan = call(&app, Method::POST, "/v2/workspace/scan", Some(json!({"roots": "x"})), &[]).await;
    assert_eq!(bad_scan.status(), StatusCode::BAD_REQUEST);

    let list = body_json(call(&app, Method::GET, "/v2/workspace/items?kind=project", None, &[]).await).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    let project_id = list["items"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(list["items"][0]["has_thumbnail"], true);

    let detail = call(&app, Method::GET, &format!("/v2/workspace/items/{project_id}"), None, &[]).await;
    assert_eq!(detail.status(), StatusCode::OK);
    let detail = body_json(detail).await;
    assert_eq!(detail["detail"]["kind"], "project");
    assert_eq!(detail["detail"]["project_id"], "pid-wall");
    assert!(detail["events"].is_array() && detail["linked_results"].is_array());

    // Thumbnail: PNG bytes, ETag, 304 on a repeat.
    let uri = format!("/v2/workspace/items/{project_id}/thumbnail");
    let png = call(&app, Method::GET, &uri, None, &[]).await;
    assert_eq!(png.status(), StatusCode::OK);
    assert_eq!(png.headers()[header::CONTENT_TYPE], "image/png");
    let etag = png.headers()[header::ETAG].to_str().unwrap().to_string();
    assert_eq!(body_bytes(png).await, PNG.to_vec());
    let cached = call(&app, Method::GET, &uri, None, &[("if-none-match", etag.as_str())]).await;
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(cached.headers()[header::ETAG].to_str().unwrap(), etag);
    let stale = call(&app, Method::GET, &uri, None, &[("if-none-match", "\"other\"")]).await;
    assert_eq!(stale.status(), StatusCode::OK);

    // Pin, history, forget.
    let pinned = call(&app, Method::POST, &format!("/v2/workspace/items/{project_id}/pin"), Some(json!({"pinned": true})), &[]).await;
    assert_eq!(pinned.status(), StatusCode::OK);
    assert_eq!(body_json(pinned).await["pinned"], true);
    let history = body_json(call(&app, Method::GET, &format!("/v2/workspace/items/{project_id}/history?limit=1"), None, &[]).await).await;
    assert_eq!(history["events"][0]["kind"], "pin");
    let forgotten = call(&app, Method::POST, &format!("/v2/workspace/items/{project_id}/forget"), None, &[]).await;
    assert_eq!(forgotten.status(), StatusCode::OK);
    let gone = call(&app, Method::GET, &format!("/v2/workspace/items/{project_id}"), None, &[]).await;
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
    let bad = call(&app, Method::GET, "/v2/workspace/items/not-a-number", None, &[]).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // Add one path; a bad one is a 400.
    let added = call(&app, Method::POST, "/v2/workspace/items", Some(json!({"path": project.display().to_string(), "kind": "project"})), &[]).await;
    assert_eq!(added.status(), StatusCode::OK);
    let bad_add = call(&app, Method::POST, "/v2/workspace/items", Some(json!({"path": "relative.fms"})), &[]).await;
    assert_eq!(bad_add.status(), StatusCode::BAD_REQUEST);

    std::env::remove_var("FULLMAG_STATE_DIR");
}

#[test]
fn the_openapi_document_describes_every_workspace_route_and_its_detail_union() {
    let document = crate::openapi_v2::openapi_json();
    let paths = document["paths"].as_object().unwrap();
    for (path, methods) in [
        ("/v2/workspace/items", vec!["get", "post"]),
        ("/v2/workspace/items/{id}", vec!["get"]),
        ("/v2/workspace/items/{id}/thumbnail", vec!["get"]),
        ("/v2/workspace/items/{id}/archive", vec!["get"]),
        ("/v2/workspace/items/{id}/pin", vec!["post"]),
        ("/v2/workspace/items/{id}/forget", vec!["post"]),
        ("/v2/workspace/items/{id}/history", vec!["get"]),
        ("/v2/workspace/items/{id}/frames", vec!["get"]),
        ("/v2/workspace/settings/{key}", vec!["get", "put"]),
        ("/v2/workspace/roots", vec!["get", "put"]),
        ("/v2/workspace/scan", vec!["post"]),
        ("/v2/workspace/items/{id}/playback", vec!["get"]),
        ("/v2/workspace/items/{id}/playback/frames/{frame_index}", vec!["get"]),
        ("/v2/workspace/items/{id}/playback/geometry", vec!["get"]),
    ] {
        for method in methods {
            assert!(paths[path][method].is_object(), "{method} {path}");
        }
    }
    let schemas = &document["components"]["schemas"];
    for name in ["WorkspaceItem", "WorkspaceItemList", "WorkspaceItemDetail", "ItemDetail", "ProjectDetail", "ScriptDetail", "ResultDetail", "WorkspaceScanReport", "SavedPlaybackResource", "SavedPlaybackFemMesh", "WorkspacePlaybackGeometryQuery"] {
        assert!(schemas[name].is_object(), "{name}");
    }
    // The detail is a union tagged by `kind`.
    let detail = &schemas["ItemDetail"];
    assert!(detail["oneOf"].is_array(), "{detail}");
    assert_eq!(detail["oneOf"].as_array().unwrap().len(), 3);
    // Binary thumbnail response.
    assert!(paths["/v2/workspace/items/{id}/thumbnail"]["get"]["responses"]["200"]["content"]["image/png"].is_object());
}

// ── result thumbnails ──────────────────────────────────────────────────────

fn write_project_manifest(dir: &Path, project_id: &str) {
    let mut manifest = RunManifest::new(
        "run-api-1",
        RunSource {
            kind: "project".into(),
            path: String::new(),
            sha256: None,
            project_id: Some(project_id.into()),
            revision: Some(2),
        },
        "0.1.0",
        "2026-10-05T10:00:00.000Z",
    );
    manifest.launched_by = Some("api".into());
    write_run_manifest(dir, &manifest).unwrap();
}

#[test]
fn a_result_shows_only_the_stored_preview_of_its_source_project() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let project = work.join("wall.fms");
    write_project(&project, "pid-wall", true);
    let blank = work.join("blank.fms");
    write_project(&blank, "pid-blank", false);
    let script = work.join("a.py");
    write_script(&script, "import fullmag\n");

    let from_project = work.join("from-project.zarr");
    write_results(&from_project, None);
    write_project_manifest(&from_project, "pid-wall");
    let from_blank = work.join("from-blank.zarr");
    write_results(&from_blank, None);
    write_project_manifest(&from_blank, "pid-blank");
    let from_script = work.join("from-script.zarr");
    write_results(&from_script, Some(&script));
    let bare = work.join("bare.zarr");
    write_results(&bare, None);

    let project_item = add(&fixture, &project);
    add(&fixture, &blank);
    let linked = add(&fixture, &from_project);
    let blank_result = add(&fixture, &from_blank);
    let script_result = add(&fixture, &from_script);
    let bare_result = add(&fixture, &bare);

    assert!(project_item.has_thumbnail);
    assert_eq!(project_item.thumbnail_origin, Some(WorkspaceThumbnailOrigin::Item));
    assert!(linked.has_thumbnail);
    assert_eq!(linked.thumbnail_origin, Some(WorkspaceThumbnailOrigin::SourceProject));
    for result in [&blank_result, &script_result, &bare_result] {
        assert!(!result.has_thumbnail && result.thumbnail_origin.is_none(), "{}", result.name);
        assert_eq!(thumbnail_at(&fixture.db, &result.id).unwrap_err().status, StatusCode::NOT_FOUND);
    }
    assert_eq!(thumbnail_at(&fixture.db, &linked.id).unwrap().png, PNG.to_vec());

    let list = list_items_at(&fixture.db, &query("result")).unwrap();
    let flagged: Vec<(&str, bool)> = list
        .items
        .iter()
        .map(|item| (item.name.as_str(), item.has_thumbnail))
        .collect();
    assert!(flagged.contains(&("from-project", true)));
    assert!(flagged.contains(&("from-script", false)));
}

// ── syntax check and archive ───────────────────────────────────────────────

#[test]
fn a_script_detail_reports_syntax_and_unresolved_imports_from_the_parser() {
    if fullmag_runtime_control::python_runtime::resolve_interpreter(&crate::script::repo_root()).is_err() {
        eprintln!("no Python interpreter; skipped");
        return;
    }
    let fixture = Fixture::new();
    let work = fixture.work();
    let good = work.join("good.py");
    write_script(&good, "import fullmag
import no_such_module_for_the_check
");
    let bad = work.join("bad.py");
    write_script(&bad, "import fullmag
x = (
");
    let good_item = add(&fixture, &good);
    let bad_item = add(&fixture, &bad);

    let ItemDetail::Script(good_detail) = get_item_at(&fixture.db, &good_item.id).unwrap().detail else {
        panic!("expected a script detail");
    };
    assert!(good_detail.syntax_checked && !good_detail.degraded);
    assert_eq!(good_detail.unresolved_imports, Some(vec!["no_such_module_for_the_check".to_string()]));

    let ItemDetail::Script(bad_detail) = get_item_at(&fixture.db, &bad_item.id).unwrap().detail else {
        panic!("expected a script detail");
    };
    let syntax = bad_detail.syntax.expect("syntax result");
    assert!(!syntax.ok && syntax.line.is_some());
    assert!(bad_detail.syntax_checked && bad_detail.degraded);
}

#[tokio::test]
async fn a_result_folder_downloads_as_a_zip_and_other_items_do_not() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let results = work.join("wall.zarr");
    write_results(&results, None);
    let script = work.join("a.py");
    write_script(&script, "import fullmag
");
    let result_item = add(&fixture, &results);
    let script_item = add(&fixture, &script);
    let app = build_v2_router().with_state(test_app_state());

    let ok = call(&app, Method::GET, &format!("/v2/workspace/items/{}/archive", result_item.id), None, &[]).await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.headers()[header::CONTENT_TYPE], "application/zip");
    assert_eq!(
        ok.headers()[header::CONTENT_DISPOSITION],
        "attachment; filename=\"wall.zip\""
    );
    let bytes = body_bytes(ok).await;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut names: Vec<String> = (0..archive.len())
        .map(|index| archive.by_index(index).unwrap().name().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![".zattrs", ".zgroup", "artifacts/metadata.json", "artifacts/scalars.csv"]
    );

    let not_result = call(&app, Method::GET, &format!("/v2/workspace/items/{}/archive", script_item.id), None, &[]).await;
    assert_eq!(not_result.status(), StatusCode::BAD_REQUEST);
    let unknown = call(&app, Method::GET, "/v2/workspace/items/987654/archive", None, &[]).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    fs::remove_dir_all(&results).unwrap();
    let missing = call(&app, Method::GET, &format!("/v2/workspace/items/{}/archive", result_item.id), None, &[]).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
    std::env::remove_var("FULLMAG_STATE_DIR");
}

// ── frame index and settings ───────────────────────────────────────────────

fn write_frames_index(leaf: &Path, count: u64) {
    let frames: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "index": index, "step": index * 10, "time_s": index as f64 * 1e-12,
                "stage_id": "run", "quantity_ids": ["m"],
                "path": format!("fields/m/step_{:06}.json", index * 10)
            })
        })
        .collect();
    fs::write(
        leaf.join("frames.json"),
        json!({"schema": "fullmag.frames_index.v1", "truncated": false, "frames": frames}).to_string(),
    )
    .unwrap();
}

#[test]
fn frames_are_paged_from_the_index_and_missing_indexes_are_reported_as_such() {
    let fixture = Fixture::new();
    let work = fixture.work();
    let results = work.join("run.zarr");
    write_results(&results, None);
    let item = add(&fixture, &results);

    let none = frames_at(&fixture.db, &item.id, &WorkspaceFramesQuery::default()).unwrap();
    assert!(!none.indexed && none.total == 0 && none.frames.is_empty());

    write_frames_index(&results.join("artifacts"), 7);
    let page = frames_at(
        &fixture.db,
        &item.id,
        &WorkspaceFramesQuery { from: Some(2), limit: Some(3) },
    )
    .unwrap();
    assert!(page.indexed);
    assert_eq!((page.total, page.from), (7, 2));
    assert_eq!(page.frames.iter().map(|f| f.step).collect::<Vec<_>>(), vec![20, 30, 40]);
    assert_eq!(page.frames[0].path, "artifacts/fields/m/step_000020.json");
    let default_page = frames_at(&fixture.db, &item.id, &WorkspaceFramesQuery::default()).unwrap();
    assert_eq!(default_page.frames.len(), 7);

    // The detail carries the summary, not the frames.
    let detail = get_item_at(&fixture.db, &item.id).unwrap();
    let ItemDetail::Result(result) = detail.detail else { panic!("result detail") };
    let summary = result.frames_index.unwrap();
    assert_eq!((summary.count, summary.last_step), (7, Some(60)));

    // Only results have frames; unknown ids are 404, bad ids 400.
    let script = work.join("a.py");
    write_script(&script, "import fullmag
");
    let script_item = add(&fixture, &script);
    assert_eq!(
        frames_at(&fixture.db, &script_item.id, &WorkspaceFramesQuery::default()).unwrap_err().status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        frames_at(&fixture.db, "999999", &WorkspaceFramesQuery::default()).unwrap_err().status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        frames_at(&fixture.db, "x", &WorkspaceFramesQuery::default()).unwrap_err().status,
        StatusCode::BAD_REQUEST
    );
}

#[test]
fn settings_are_allow_listed_typed_and_default_to_off() {
    let fixture = Fixture::new();
    let telemetry = get_setting_at(&fixture.db, "telemetry.enabled").unwrap();
    assert_eq!(telemetry.value, json!(false));
    assert!(telemetry.is_default && telemetry.writable);

    let on = put_setting_at(&fixture.db, "telemetry.enabled", json!(true)).unwrap();
    assert_eq!(on.value, json!(true));
    let read = get_setting_at(&fixture.db, "telemetry.enabled").unwrap();
    assert_eq!(read.value, json!(true));
    assert!(!read.is_default);

    assert_eq!(
        put_setting_at(&fixture.db, "telemetry.enabled", json!("yes")).unwrap_err().status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        put_setting_at(&fixture.db, "update.available", json!({"version": "9"})).unwrap_err().status,
        StatusCode::BAD_REQUEST,
        "the renderer never writes the update notice"
    );
    assert_eq!(get_setting_at(&fixture.db, "other.key").unwrap_err().status, StatusCode::NOT_FOUND);
    assert_eq!(
        put_setting_at(&fixture.db, "other.key", json!(true)).unwrap_err().status,
        StatusCode::NOT_FOUND
    );

    // `update.available` is hidden (null) until an updater stores it in the kv.
    let none = get_setting_at(&fixture.db, "update.available").unwrap();
    assert_eq!(none.value, Value::Null);
    assert!(none.is_default && !none.writable);
    let (workspace, _) = fullmag_workspace::Workspace::open(&fixture.db).unwrap();
    workspace
        .set_kv("update.available", &json!({"version": "0.9.0"}))
        .unwrap();
    let stored = get_setting_at(&fixture.db, "update.available").unwrap();
    assert_eq!(stored.value["version"], "0.9.0");
    assert!(!stored.is_default);
}

#[tokio::test]
async fn the_frame_and_settings_routes_are_wired() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let app = build_v2_router().with_state(test_app_state());

    let put = call(&app, Method::PUT, "/v2/workspace/settings/telemetry.enabled", Some(json!({"value": true})), &[]).await;
    assert_eq!(put.status(), StatusCode::OK);
    let get = call(&app, Method::GET, "/v2/workspace/settings/telemetry.enabled", None, &[]).await;
    assert_eq!(body_json(get).await["value"], json!(true));
    let bad = call(&app, Method::PUT, "/v2/workspace/settings/telemetry.enabled", Some(json!({"value": 3})), &[]).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let unknown = call(&app, Method::GET, "/v2/workspace/settings/nope", None, &[]).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

    let results = work.join("run.zarr");
    write_results(&results, None);
    write_frames_index(&results.join("artifacts"), 3);
    let added = call(&app, Method::POST, "/v2/workspace/items", Some(json!({"path": results.display().to_string()})), &[]).await;
    let id = body_json(added).await["id"].as_str().unwrap().to_string();
    let frames = call(&app, Method::GET, &format!("/v2/workspace/items/{id}/frames?from=1&limit=1"), None, &[]).await;
    assert_eq!(frames.status(), StatusCode::OK);
    let body = body_json(frames).await;
    assert_eq!((body["total"].as_u64(), body["frames"].as_array().map(Vec::len)), (Some(3), Some(1)));
    assert_eq!(body["frames"][0]["index"], 1);

    std::env::remove_var("FULLMAG_STATE_DIR");
}

fn write_playback_descriptor(dir: &Path) -> Vec<u8> {
    let array = dir.join("stages/relax/fields/m");
    fs::create_dir_all(&array).unwrap();
    fs::write(
        &array.join(".zarray"),
        json!({
            "zarr_format": 2,
            "shape": [1, 3],
            "chunks": [1, 3],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": null,
            "order": "C",
            "filters": [],
        })
        .to_string(),
    )
    .unwrap();
    let values = [0.25_f64, -0.5, 1.0];
    let mut bytes = Vec::with_capacity(values.len() * 8);
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fs::write(array.join("0.0"), &bytes).unwrap();
    fs::write(
        dir.join("stages/relax/manifest.json"),
        r#"{"complete":true}"#,
    )
    .unwrap();
    fs::write(
        dir.join("playback.json"),
        json!({
            "schema": "fullmag.saved_playback.v1",
            "complete": true,
            "name": "saved result",
            "source_note": "Recovered publication context.",
            "grid_cells_xyz": [1, 1, 1],
            "cell_size_m": [1e-9, 1e-9, 1e-9],
            "origin_m": [0.0, 0.0, 0.0],
            "stages": [{
                "stage_id": "relax",
                "array_path": "stages/relax/fields/m",
                "times_s": [1e-12],
                "quantity_ids": ["m"],
            }],
        })
        .to_string(),
    )
    .unwrap();
    bytes
}

fn saved_fem_geometry_bytes() -> Vec<u8> {
    let mesh = MeshIR::from_legacy_tet4(
        "saved-playback-tet".into(),
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        vec![[0, 1, 2, 3]],
        vec![7],
        vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]],
        vec![1; 4],
        vec![],
        vec![],
        HashMap::new(),
    );
    let semantics = FemP1MagnetizationFieldSemantics::new(
        &mesh.topology_fingerprint_v6(),
        mesh.nodes.len(),
        vec![true, true, true, false],
    )
    .unwrap();
    let geometry = SavedFemP1FieldGeometry {
        schema_version: FEM_P1_GEOMETRY_SCHEMA.into(),
        coordinate_unit: "m".into(),
        representation_evidence: SavedFieldRepresentationEvidence::NotVerified,
        mesh,
        field_semantics: semantics,
    };
    serde_json::to_vec(&geometry).unwrap()
}

fn write_fem_playback_descriptor(dir: &Path) -> (Vec<u8>, Vec<Vec<f64>>) {
    let geometry_bytes = saved_fem_geometry_bytes();
    let geometry_sha256 = format!("{:x}", Sha256::digest(&geometry_bytes));
    let array = dir.join("fields/m.zarr");
    fs::create_dir_all(&array).unwrap();
    fs::write(
        array.join(".zarray"),
        json!({
            "zarr_format": 2,
            "shape": [2, 3, 4],
            "chunks": [1, 3, 4],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": null,
            "order": "C",
            "filters": null,
            "dimension_separator": ".",
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        array.join(".zattrs"),
        json!({
            "observable": "m",
            "axes": ["sample", "component", "cell"],
            "component_count": 3,
            "component_order": ["x", "y", "z"],
            "storage_layout": "soa_component_major",
            "location": "node",
            "scope": "full",
        })
        .to_string(),
    )
    .unwrap();
    let frames: Vec<Vec<f64>> = vec![
        vec![0.1, 0.2, 0.3, 0.4, 1.1, 1.2, 1.3, 1.4, 2.1, 2.2, 2.3, 2.4],
        vec![10.1, 10.2, 10.3, 10.4, 11.1, 11.2, 11.3, 11.4, 12.1, 12.2, 12.3, 12.4],
    ];
    for (index, values) in frames.iter().enumerate() {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        fs::write(array.join(format!("{index}.0.0")), &bytes).unwrap();
    }
    fs::create_dir_all(dir.join("geometry")).unwrap();
    fs::write(dir.join("geometry/fem.json"), &geometry_bytes).unwrap();
    // Native FEM Zarr publishes a root-level result manifest next to
    // `fields/m.zarr`; it is provenance, not the stage `complete` marker.
    fs::write(dir.join("manifest.json"), r#"{"status":"completed"}"#).unwrap();
    fs::write(
        dir.join("playback.json"),
        json!({
            "schema": "fullmag.saved_playback.v1",
            "complete": true,
            "name": "saved FEM result",
            "fem_mesh": {
                "geometry_path": "geometry/fem.json",
                "geometry_sha256": geometry_sha256,
            },
            "stages": [{
                "stage_id": "relax",
                "array_path": "fields/m.zarr",
                "times_s": [1e-12, 2e-12],
                "quantity_ids": ["m"],
                "field_layout": "soa_component_major",
            }],
        })
        .to_string(),
    )
    .unwrap();
    (geometry_bytes, frames)
}

#[tokio::test]
async fn saved_playback_routes_return_metadata_and_revision_checked_binary_frames() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let app = build_v2_router().with_state(test_app_state());

    let results = work.join("run.zarr");
    write_results(&results, None);
    let expected_frame = write_playback_descriptor(&results);
    let added = call(
        &app,
        Method::POST,
        "/v2/workspace/items",
        Some(json!({"path": results.display().to_string()})),
        &[],
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK);
    let id = body_json(added).await["id"].as_str().unwrap().to_string();

    let playback = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(playback.status(), StatusCode::OK);
    let resource = body_json(playback).await;
    assert_eq!(resource["schema"], "fullmag.saved_playback.v1");
    assert_eq!(resource["source_note"], "Recovered publication context.");
    assert_eq!(resource["stages"][0]["frame_count"], 1);
    assert!(resource["stages"][0].get("array_path").is_none());
    let revision = resource["revision"].as_str().unwrap();

    let path = format!(
        "/v2/workspace/items/{id}/playback/frames/0?stage_id=relax&revision={revision}"
    );
    let frame = call(&app, Method::GET, &path, None, &[]).await;
    assert_eq!(frame.status(), StatusCode::OK);
    assert_eq!(frame.headers()[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(body_bytes(frame).await, expected_frame);

    let stale = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback/frames/0?stage_id=relax&revision=stale"),
        None,
        &[],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let missing_revision = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback/frames/0?stage_id=relax"),
        None,
        &[],
    )
    .await;
    assert_eq!(missing_revision.status(), StatusCode::BAD_REQUEST);

    std::env::remove_var("FULLMAG_STATE_DIR");
}

#[tokio::test]
async fn saved_playback_fem_routes_return_canonical_metadata_geometry_and_soa_frames() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let app = build_v2_router().with_state(test_app_state());

    let results = work.join("fem-run.zarr");
    write_results(&results, None);
    let (geometry_bytes, frames) = write_fem_playback_descriptor(&results);
    let added = call(
        &app,
        Method::POST,
        "/v2/workspace/items",
        Some(json!({"path": results.display().to_string()})),
        &[],
    )
    .await;
    assert_eq!(added.status(), StatusCode::OK);
    let id = body_json(added).await["id"].as_str().unwrap().to_string();

    let playback = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(playback.status(), StatusCode::OK);
    let resource = body_json(playback).await;
    assert!(resource.get("grid_cells_xyz").is_none());
    assert_eq!(resource["fem_mesh"]["node_count"], 4);
    assert_eq!(resource["fem_mesh"]["cell_count"], 1);
    assert_eq!(resource["fem_mesh"]["facet_count"], 4);
    assert_eq!(resource["fem_mesh"]["support_byte_length"], 25);
    assert!(resource["fem_mesh"]["support_sha256"].as_str().unwrap().len() == 64);
    assert!(resource["fem_mesh"]["topology_byte_length"].as_u64().unwrap() > 64);
    let revision = resource["revision"].as_str().unwrap();

    let frame = call(
        &app,
        Method::GET,
        &format!(
            "/v2/workspace/items/{id}/playback/frames/1?stage_id=relax&revision={revision}"
        ),
        None,
        &[],
    )
    .await;
    assert_eq!(frame.status(), StatusCode::OK);
    let frame_bytes = body_bytes(frame).await;
    let mut expected = Vec::new();
    for node in 0..4 {
        for component in 0..3 {
            let value = frames[1][component * 4 + node];
            expected.extend_from_slice(&value.to_le_bytes());
        }
    }
    assert_eq!(frame_bytes, expected);

    let topology = call(
        &app,
        Method::GET,
        &format!(
            "/v2/workspace/items/{id}/playback/geometry?revision={revision}&part=topology"
        ),
        None,
        &[],
    )
    .await;
    assert_eq!(topology.status(), StatusCode::OK);
    let topology_bytes = body_bytes(topology).await;
    assert_eq!(&topology_bytes[..4], b"FMMT");
    assert_eq!(topology_bytes[4], 2);
    assert_eq!(topology_bytes.len(), resource["fem_mesh"]["topology_byte_length"].as_u64().unwrap() as usize);

    let support = call(
        &app,
        Method::GET,
        &format!(
            "/v2/workspace/items/{id}/playback/geometry?revision={revision}&part=support"
        ),
        None,
        &[],
    )
    .await;
    assert_eq!(support.status(), StatusCode::OK);
    let support_bytes = body_bytes(support).await;
    assert_eq!(&support_bytes[..4], b"FMSP");
    assert_eq!(support_bytes.len(), resource["fem_mesh"]["support_byte_length"].as_u64().unwrap() as usize);
    assert_eq!(support_bytes[24] & 0b0000_1000, 0);
    assert_eq!(geometry_bytes.len(), fs::metadata(results.join("geometry/fem.json")).unwrap().len() as usize);

    // Native stage-autosave may flatten SoA into [sample, 3*N] and carry only
    // its legacy dimension_order attrs; the explicit sidecar layout remains
    // the authority and the HTTP frame stays canonical AoS.
    let array = results.join("stages/relax/fields/m");
    fs::create_dir_all(&array).unwrap();
    fs::write(
        results.join("stages/relax/manifest.json"),
        r#"{"complete":true}"#,
    )
    .unwrap();
    let playback_path = results.join("playback.json");
    let mut flat_descriptor: Value =
        serde_json::from_slice(&fs::read(&playback_path).unwrap()).unwrap();
    flat_descriptor["stages"][0]["array_path"] = json!("stages/relax/fields/m");
    fs::write(&playback_path, flat_descriptor.to_string()).unwrap();
    fs::write(
        array.join(".zarray"),
        json!({
            "zarr_format": 2,
            "shape": [2, 12],
            "chunks": [1, 12],
            "dtype": "<f8",
            "compressor": null,
            "fill_value": 0.0,
            "order": "C",
            "filters": null,
            "dimension_separator": ".",
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        array.join(".zattrs"),
        json!({"quantity": "m", "dimension_order": ["sample", "value"]}).to_string(),
    )
    .unwrap();
    for (index, values) in frames.iter().enumerate() {
        let mut bytes = Vec::with_capacity(values.len() * 8);
        for value in values {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        fs::write(array.join(format!("{index}.0")), bytes).unwrap();
    }
    let flat_playback = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(flat_playback.status(), StatusCode::OK);
    let flat_resource = body_json(flat_playback).await;
    let flat_revision = flat_resource["revision"].as_str().unwrap();
    let flat_frame = call(
        &app,
        Method::GET,
        &format!(
            "/v2/workspace/items/{id}/playback/frames/0?stage_id=relax&revision={flat_revision}"
        ),
        None,
        &[],
    )
    .await;
    assert_eq!(flat_frame.status(), StatusCode::OK);
    let flat_bytes = body_bytes(flat_frame).await;
    let mut expected_flat = Vec::new();
    for node in 0..4 {
        for component in 0..3 {
            expected_flat.extend_from_slice(&frames[0][component * 4 + node].to_le_bytes());
        }
    }
    assert_eq!(flat_bytes, expected_flat);

    let stale = call(
        &app,
        Method::GET,
        &format!(
            "/v2/workspace/items/{id}/playback/geometry?revision=stale&part=support"
        ),
        None,
        &[],
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);

    std::env::remove_var("FULLMAG_STATE_DIR");
}

#[tokio::test]
async fn saved_playback_fem_rejects_changed_geometry_digest_and_layout_attributes() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|poison| poison.into_inner());
    let fixture = Fixture::new();
    let work = fixture.work();
    std::env::set_var("FULLMAG_STATE_DIR", fixture.dir.path().join("state"));
    let app = build_v2_router().with_state(test_app_state());
    let results = work.join("fem-invalid.zarr");
    write_results(&results, None);
    write_fem_playback_descriptor(&results);
    let added = call(
        &app,
        Method::POST,
        "/v2/workspace/items",
        Some(json!({"path": results.display().to_string()})),
        &[],
    )
    .await;
    let id = body_json(added).await["id"].as_str().unwrap().to_string();

    let mut ambiguous: Value = serde_json::from_slice(&fs::read(results.join("playback.json")).unwrap()).unwrap();
    ambiguous["stages"][0]["field_layout"] = json!("ambiguous");
    fs::write(results.join("playback.json"), ambiguous.to_string()).unwrap();
    let layout = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(layout.status(), StatusCode::UNPROCESSABLE_ENTITY);
    write_fem_playback_descriptor(&results);

    fs::write(
        results.join("fields/m.zarr/.zattrs"),
        json!({"storage_layout": "aos_node_major", "location": "node"}).to_string(),
    )
    .unwrap();
    let attrs = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(attrs.status(), StatusCode::UNPROCESSABLE_ENTITY);

    for (field, value) in [
        ("scope", json!("surface")),
        ("observable", json!("H_demag")),
        ("component_order", json!(["z", "y", "x"])),
        ("component_count", json!(2)),
        ("axes", json!(["sample", "node"])),
    ] {
        write_fem_playback_descriptor(&results);
        let attrs_path = results.join("fields/m.zarr/.zattrs");
        let mut attrs: Value = serde_json::from_slice(&fs::read(&attrs_path).unwrap()).unwrap();
        attrs[field] = value;
        fs::write(&attrs_path, attrs.to_string()).unwrap();
        let invalid = call(
            &app,
            Method::GET,
            &format!("/v2/workspace/items/{id}/playback"),
            None,
            &[],
        )
        .await;
        assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY, "{field}");
    }

    write_fem_playback_descriptor(&results);
    fs::write(results.join("fields/m.zarr/.zattrs"), "{}").unwrap();
    fs::write(results.join("geometry/fem.json"), b"changed").unwrap();
    let digest = call(
        &app,
        Method::GET,
        &format!("/v2/workspace/items/{id}/playback"),
        None,
        &[],
    )
    .await;
    assert_eq!(digest.status(), StatusCode::UNPROCESSABLE_ENTITY);

    std::env::remove_var("FULLMAG_STATE_DIR");
}
