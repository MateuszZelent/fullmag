//! Unsaved scene edits of a live session, kept as one row in `workspace.db`.
//!
//! The row exists only while the scene differs from its last saved form. It is
//! overwritten in place and removed when the scene is saved or the edits are
//! undone. One task watches scene revisions, so every edit path is covered
//! without a hook of its own, and an idle session writes nothing.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fullmag_authoring::SceneDocument;
use fullmag_workspace::{Workspace, WorkspaceError};
use serde_json::json;

use crate::error::ApiError;
use crate::types::{AppState, SessionStateResponse, SyncedCanonicalScript};

pub(crate) const DRAFT_KEY_PREFIX: &str = "scene.draft.v1.";
const DRAFT_SCHEMA: &str = "fullmag.scene_draft.v1";
const WATCH_INTERVAL: Duration = Duration::from_secs(2);
/// A scene holds authoring data, never meshes or fields.
const MAX_DRAFT_BYTES: usize = 16 * 1024 * 1024;
const MESH_DIRTY_TAG: &str = "mesh:dirty";

/// What changes when the scene, its applied script or its saved script changes.
type Observation = (u64, u64, Option<SyncedCanonicalScript>);

#[derive(Debug, Default)]
pub(crate) struct DraftTracker {
    session_id: String,
    draft_id: String,
    /// Digest of the scene as last saved, or as first seen in this session.
    saved_digest: String,
    observed: Option<Observation>,
    /// This tracker wrote the row. A row left by an earlier session is never
    /// touched here: only the user may discard it.
    stored: bool,
    failed: bool,
    /// A stored draft is being loaded into this session.
    restoring: bool,
    /// User script text of a restored draft; kept until the scene is saved.
    applied_source: Option<String>,
}

/// Serializes restore and discard, so one draft cannot be opened twice.
static CHANGES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The stored row, as written by [`draft_document`].
#[derive(Debug, serde::Deserialize)]
pub(crate) struct StoredDraft {
    pub draft_id: String,
    pub name: String,
    pub script_path: String,
    pub updated_at: String,
    pub scene_document: SceneDocument,
    pub applied_source: Option<String>,
}

impl DraftTracker {
    fn new(session_id: &str) -> Self {
        Self {
            session_id: session_id.to_string(),
            draft_id: crate::uuid_v4_hex(),
            ..Self::default()
        }
    }
}

struct Captured {
    observation: Observation,
    scene: SceneDocument,
    /// The user's own script file holds exactly this scene.
    saved_as_script: bool,
    document: serde_json::Value,
}

enum Outcome {
    Clean,
    Dirty,
}

/// Watch every live session. The first pass records the starting scenes.
pub(crate) fn spawn_watcher(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(WATCH_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            flush_all(&state).await;
        }
    });
}

pub(crate) async fn flush_all(state: &Arc<AppState>) {
    let sessions = state.all_live_sessions();
    if sessions.is_empty() {
        flush(state).await;
    }
    for (_, session) in sessions {
        flush(&state.with_live_session(session)).await;
    }
}

/// Last write before a session is closed or replaced; the next session of this
/// context starts with a clean tracker.
pub(crate) async fn close(state: &AppState) {
    flush(state).await;
    *state.scene_draft.lock().await = DraftTracker::default();
}

/// Bring the stored draft in line with the live scene. Best effort: a failure
/// is logged once and retried on the next pass.
pub(crate) async fn flush(state: &AppState) {
    let Some(database) = database(state) else {
        return;
    };
    let mut tracker = state.scene_draft.lock().await;
    if tracker.restoring {
        return;
    }
    let Some(captured) = capture(state, &mut tracker).await else {
        return;
    };
    let Captured {
        observation,
        scene,
        saved_as_script,
        document,
    } = captured;
    let key = draft_key(&tracker.draft_id);
    let saved_digest = tracker.saved_digest.clone();
    let stored = tracker.stored;
    let result = tokio::task::spawn_blocking(move || -> Result<(String, Outcome), WorkspaceError> {
        let digest = scene_digest(&scene)?;
        if saved_as_script || digest == saved_digest {
            if stored {
                open(&database)?.remove_kv(&key)?;
            }
            return Ok((digest, Outcome::Clean));
        }
        let bytes = serde_json::to_vec(&document)?.len();
        if bytes > MAX_DRAFT_BYTES {
            return Err(WorkspaceError::Invalid(format!(
                "the unsaved scene has {bytes} bytes; the limit is {MAX_DRAFT_BYTES}"
            )));
        }
        open(&database)?.set_kv(&key, &document)?;
        Ok((digest, Outcome::Dirty))
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result.map_err(|error| error.to_string()));
    match result {
        Ok((digest, outcome)) => {
            tracker.stored = matches!(outcome, Outcome::Dirty);
            if matches!(outcome, Outcome::Clean) {
                tracker.saved_digest = digest;
                tracker.applied_source = None;
            }
            tracker.observed = Some(observation);
            tracker.failed = false;
        }
        Err(error) => {
            if !tracker.failed {
                tracing::warn!(
                    session_id = %tracker.session_id,
                    %error,
                    "unsaved scene edits could not be stored; retrying"
                );
            }
            tracker.failed = true;
        }
    }
}

/// A project file with this scene was written. The request names no session, so
/// every open session that holds exactly this scene is saved.
pub(crate) async fn mark_saved_in_sessions(state: &AppState, saved: &SceneDocument) {
    let sessions = state.all_live_sessions();
    if sessions.is_empty() {
        mark_saved(state, saved).await;
    }
    for (_, session) in sessions {
        mark_saved(&state.with_live_session(session), saved).await;
    }
}

/// `saved` is stored outside the session: a project was written or loaded. It
/// counts only while the live scene is still that scene; later edits stay a
/// draft.
pub(crate) async fn mark_saved(state: &AppState, saved: &SceneDocument) {
    let mut tracker = state.scene_draft.lock().await;
    let (session_id, live) = {
        let current = state.current_live_state.read().await;
        let Some(snapshot) = current.as_ref() else {
            return;
        };
        let Some(scene) = snapshot.scene_document.clone() else {
            return;
        };
        (snapshot.session.session_id.clone(), scene)
    };
    let saved = with_live_stl_sources(saved, &live);
    let (Ok(saved), Ok(live)) = (scene_digest(&saved), scene_digest(&live)) else {
        return;
    };
    if saved != live {
        return;
    }
    if tracker.session_id != session_id {
        *tracker = DraftTracker::new(&session_id);
    }
    tracker.saved_digest = saved;
    tracker.observed = None;
}

/// Drafts no open session is using, newest first.
pub(crate) async fn list(state: &AppState) -> Result<Vec<StoredDraft>, ApiError> {
    let open_ids = open_draft_ids(state).await;
    let mut drafts = blocking(state, |database| {
        let mut drafts = Vec::new();
        for (key, value) in open(&database)?.kv_with_prefix(DRAFT_KEY_PREFIX)? {
            match serde_json::from_value::<StoredDraft>(value) {
                Ok(draft) => drafts.push(draft),
                Err(error) => tracing::warn!(%key, %error, "stored scene draft is unreadable"),
            }
        }
        Ok(drafts)
    })
    .await?;
    drafts.retain(|draft| !open_ids.contains(&draft.draft_id));
    drafts.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    Ok(drafts)
}

/// Remove a draft at the user's request.
pub(crate) async fn discard(state: &AppState, draft_id: &str) -> Result<(), ApiError> {
    let _changes = CHANGES.lock().await;
    find(state, draft_id).await?;
    let key = draft_key(draft_id);
    blocking(state, move |database| open(&database)?.remove_kv(&key)).await
}

/// Load a draft into a new session. The session takes over the stored row, so
/// the edits stay a draft until they are saved. A failure keeps the row.
pub(crate) async fn restore(
    state: &Arc<AppState>,
    draft_id: &str,
) -> Result<(String, String), ApiError> {
    use crate::router_v2::handlers::sessions::create;

    let _changes = CHANGES.lock().await;
    let draft = find(state, draft_id).await?;
    let name = match draft.name.trim() {
        "" => "Restored draft".to_string(),
        name => name.to_string(),
    };
    // An empty session only holds the scene; the study keeps its own intent.
    let backend = match draft.scene_document.study.requested_backend.as_str() {
        "fem" => "fem",
        _ => "fdm",
    };
    let request = serde_json::from_value(json!({
        "name": name,
        "backend": backend,
        "device": "cpu",
        "precision": "double",
        "create_new_slot": true,
    }))
    .map_err(|error| ApiError::internal(format!("cannot prepare a session: {error}")))?;
    let (_, axum::Json(created)) =
        create::create(axum::extract::State(state.clone()), axum::Json(request)).await?;
    let session_id = created.session_id;
    let loaded = match state.get_live_session(&session_id) {
        Some(session) => {
            Box::pin(load(&state.with_live_session(session), &session_id, draft)).await
        }
        None => Err(ApiError::internal("the new session is not registered")),
    };
    if let Err(error) = loaded {
        let query = crate::schemas::session_files::DeleteSessionQuery { purge_files: None };
        if let Err(cleanup) = create::delete_session(
            axum::extract::State(state.clone()),
            axum::extract::Path(session_id.clone()),
            axum::extract::Query(query),
        )
        .await
        {
            tracing::warn!(%session_id, error = %cleanup.message, "empty session was not closed");
        }
        return Err(error);
    }
    Ok((session_id, name))
}

/// Replace the empty scene. The watcher skips the session meanwhile, so it can
/// neither overwrite the row with the empty scene nor store a second one.
async fn load(
    state: &Arc<AppState>,
    session_id: &str,
    draft: StoredDraft,
) -> Result<(), ApiError> {
    *state.scene_draft.lock().await = DraftTracker {
        restoring: true,
        ..DraftTracker::new(session_id)
    };
    let context = crate::capture_current_live_request_context(state).await?;
    let mut scene = draft.scene_document;
    // The draft counts revisions of its closed session, the commit those of
    // this one.
    scene.revision = state
        .current_live_state
        .read()
        .await
        .as_ref()
        .and_then(|snapshot| snapshot.scene_document.as_ref())
        .map_or(0, |empty| empty.revision);
    crate::commit_current_live_replaced_scene_document_for_context(state, &context, scene)
        .await?;
    // No saved digest: the scene stays unsaved until a save says otherwise.
    *state.scene_draft.lock().await = DraftTracker {
        draft_id: draft.draft_id,
        stored: true,
        applied_source: draft.applied_source,
        ..DraftTracker::new(session_id)
    };
    Ok(())
}

async fn find(state: &AppState, draft_id: &str) -> Result<StoredDraft, ApiError> {
    if open_draft_ids(state).await.contains(draft_id) {
        return Err(ApiError::conflict_with_code(
            "draft_in_use",
            "This draft belongs to an open simulation.",
        ));
    }
    let key = draft_key(draft_id);
    let value = blocking(state, move |database| open(&database)?.get_kv(&key))
        .await?
        .ok_or_else(|| {
            ApiError::not_found_with_code("draft_not_found", "This draft no longer exists.")
        })?;
    serde_json::from_value(value).map_err(|error| {
        ApiError::conflict_with_code(
            "draft_unreadable",
            format!("This draft cannot be read by this Fullmag version: {error}"),
        )
    })
}

async fn open_draft_ids(state: &AppState) -> HashSet<String> {
    let mut ids = HashSet::new();
    let sessions = state.all_live_sessions().into_iter().map(|(_, session)| session);
    for session in sessions.chain([state.bound_session.clone()]) {
        let id = session.scene_draft.lock().await.draft_id.clone();
        if !id.is_empty() {
            ids.insert(id);
        }
    }
    ids
}

async fn blocking<T: Send + 'static>(
    state: &AppState,
    action: impl FnOnce(PathBuf) -> Result<T, WorkspaceError> + Send + 'static,
) -> Result<T, ApiError> {
    let database = database(state)
        .ok_or_else(|| ApiError::internal("the workspace database is unavailable"))?;
    tokio::task::spawn_blocking(move || action(database))
        .await
        .map_err(|error| ApiError::internal(format!("draft task failed: {error}")))?
        .map_err(crate::router_v2::handlers::workspace_items::map_error)
}

/// `None` when nothing changed since the last pass.
async fn capture(state: &AppState, tracker: &mut DraftTracker) -> Option<Captured> {
    let current = state.current_live_state.read().await;
    let snapshot = current.as_ref()?;
    let scene = snapshot.scene_document.as_ref()?;
    if tracker.session_id != snapshot.session.session_id {
        // Edits made before the first pass are in the history.
        let first = snapshot.scene_history.front().unwrap_or(scene);
        let saved_digest = scene_digest(first).ok()?;
        *tracker = DraftTracker::new(&snapshot.session.session_id);
        tracker.saved_digest = saved_digest;
    }
    let synced = state.last_synced_canonical_script.read().await.clone();
    let observation = (scene.revision, snapshot.script_revision, synced);
    if tracker.observed.as_ref() == Some(&observation) {
        return None;
    }
    let saved_as_script = observation.2.as_ref().is_some_and(|script| {
        !script.path.starts_with(&state.current_workspace_root)
            && crate::script::canonical_scene_document_sha256(scene)
                .is_ok_and(|digest| digest == script.scene_sha256)
    });
    Some(Captured {
        document: draft_document(tracker, snapshot, scene, &state.current_workspace_root),
        scene: scene.clone(),
        saved_as_script,
        observation,
    })
}

fn draft_document(
    tracker: &DraftTracker,
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
    workspace_root: &Path,
) -> serde_json::Value {
    // A script in the session workspace is Fullmag's own copy, not a user file.
    let script_path = Some(snapshot.session.script_path.as_str())
        .filter(|path| !Path::new(path).starts_with(workspace_root))
        .unwrap_or_default();
    // A script generated from the scene can be generated again.
    let applied_source = snapshot
        .applied_script
        .as_ref()
        .filter(|script| !script.generated_canonical)
        .map(|script| script.source.as_str())
        .or(tracker.applied_source.as_deref());
    json!({
        "schema": DRAFT_SCHEMA,
        "draft_id": tracker.draft_id,
        "session_id": snapshot.session.session_id,
        "name": scene.scene.name,
        "script_path": script_path,
        "scene_revision": scene.revision,
        "updated_at": fullmag_workspace::now_rfc3339(),
        "scene_document": scene,
        "applied_source": applied_source,
    })
}

/// A project keeps its own copy of an imported STL and points the scene to it.
fn with_live_stl_sources(saved: &SceneDocument, live: &SceneDocument) -> SceneDocument {
    let mut saved = saved.clone();
    for (object, live) in saved.objects.iter_mut().zip(&live.objects) {
        if object.geometry.source_asset.is_none() {
            continue;
        }
        object.geometry.source_asset = live.geometry.source_asset.clone();
        if let (Some(source), Some(live)) = (
            object.geometry.geometry_params.get_mut("source"),
            live.geometry.geometry_params.get("source"),
        ) {
            *source = live.clone();
        }
    }
    saved
}

/// Content digest: the revision counter, mesh build markers and the panel
/// layout, which only a saved project carries, are not edits.
fn scene_digest(scene: &SceneDocument) -> Result<String, serde_json::Error> {
    let mut scene = scene.clone();
    scene.revision = 0;
    scene.editor.workspace_ui = None;
    for object in &mut scene.objects {
        object.tags.retain(|tag| tag != MESH_DIRTY_TAG);
    }
    Ok(fullmag_session::hex_sha256(&serde_json::to_vec(&scene)?))
}

fn draft_key(draft_id: &str) -> String {
    format!("{DRAFT_KEY_PREFIX}{draft_id}")
}

fn open(database: &Path) -> Result<Workspace, WorkspaceError> {
    Workspace::open(database).map(|(workspace, _)| workspace)
}

/// Tests opt in through the override and never touch a real user database.
fn database(state: &AppState) -> Option<PathBuf> {
    if cfg!(test) {
        return state.workspace_db_path_override.clone();
    }
    crate::router_v2::handlers::workspace_limits::workspace_db_path(state).ok()
}

#[cfg(test)]
mod scene_draft_tests {
    use super::*;
    use crate::router_v2::tests::test_app_state;

    async fn session(database: &Path) -> Arc<AppState> {
        let mut state = test_app_state();
        Arc::get_mut(&mut state).unwrap().workspace_db_path_override =
            Some(database.to_path_buf());
        let request: crate::types::CurrentLiveSnapshotRequest =
            serde_json::from_value(json!({ "session_id": "draft-session" })).unwrap();
        let mut snapshot = crate::default_current_live_state(&request);
        snapshot.scene_document = Some(SceneDocument::default());
        *state.current_live_state.write().await = Some(snapshot);
        state
    }

    /// Rename the scene the way an edit does: new content, new revision.
    async fn edit(state: &AppState, name: &str) {
        let mut current = state.current_live_state.write().await;
        let scene = current.as_mut().unwrap().scene_document.as_mut().unwrap();
        scene.scene.name = name.into();
        scene.revision += 1;
    }

    async fn stored(state: &AppState, database: &Path) -> Option<serde_json::Value> {
        let key = draft_key(&state.scene_draft.lock().await.draft_id);
        open(database).unwrap().get_kv(&key).unwrap()
    }

    #[tokio::test]
    async fn one_row_follows_the_edits_and_leaves_when_they_are_undone() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let state = session(&database).await;
        let original = SceneDocument::default().scene.name;

        flush(&state).await;
        assert!(!database.exists(), "an unedited session writes nothing");

        edit(&state, "first").await;
        flush(&state).await;
        let first = stored(&state, &database).await.unwrap();
        assert_eq!(first["scene_document"]["scene"]["name"], "first");
        assert_eq!(first["session_id"], "draft-session");

        flush(&state).await;
        assert_eq!(stored(&state, &database).await.unwrap(), first, "no second write");

        edit(&state, "second").await;
        flush(&state).await;
        let second = stored(&state, &database).await.unwrap();
        assert_eq!(second["draft_id"], first["draft_id"]);
        assert_eq!(second["name"], "second");

        edit(&state, &original).await;
        flush(&state).await;
        assert!(stored(&state, &database).await.is_none());
    }

    #[tokio::test]
    async fn only_a_user_script_is_named_in_the_draft() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let mut state = session(&database).await;
        Arc::get_mut(&mut state).unwrap().current_workspace_root = dir.path().join("current");
        flush(&state).await;

        for (script, expected) in [
            (dir.path().join("current/scene_document.py"), None),
            (dir.path().join("model.py"), Some(dir.path().join("model.py"))),
        ] {
            state.current_live_state.write().await.as_mut().unwrap().session.script_path =
                script.display().to_string();
            edit(&state, &script.display().to_string()).await;
            flush(&state).await;
            assert_eq!(
                stored(&state, &database).await.unwrap()["script_path"],
                expected.map_or(String::new(), |path| path.display().to_string()),
            );
        }
    }

    #[tokio::test]
    async fn a_saved_project_clears_the_draft_but_not_later_edits() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let state = session(&database).await;
        flush(&state).await;
        edit(&state, "saved").await;
        flush(&state).await;
        let saved = state
            .current_live_state
            .read()
            .await
            .as_ref()
            .and_then(|snapshot| snapshot.scene_document.clone())
            .unwrap();

        edit(&state, "newer").await;
        mark_saved(&state, &saved).await;
        flush(&state).await;
        assert_eq!(stored(&state, &database).await.unwrap()["name"], "newer");

        edit(&state, "saved").await;
        mark_saved(&state, &saved).await;
        flush(&state).await;
        assert!(stored(&state, &database).await.is_none());
    }

    #[tokio::test]
    async fn a_project_loaded_into_an_empty_session_is_not_an_edit() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        // Before and after the watcher first saw the empty scene.
        for seen_empty in [false, true] {
            let state = session(&database).await;
            if seen_empty {
                flush(&state).await;
            }
            edit(&state, "loaded project").await;
            let loaded = state
                .current_live_state
                .read()
                .await
                .as_ref()
                .and_then(|snapshot| snapshot.scene_document.clone())
                .unwrap();
            mark_saved(&state, &loaded).await;
            flush(&state).await;
            assert!(!database.exists(), "opening a project writes no draft");
        }
    }

    #[tokio::test]
    async fn closing_keeps_the_last_edit() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let state = session(&database).await;
        flush(&state).await;
        edit(&state, "unsaved").await;
        let draft_id = state.scene_draft.lock().await.draft_id.clone();
        crate::clear_current_live_session_non_gpu_resources(&state).await;
        let draft = open(&database).unwrap().get_kv(&draft_key(&draft_id)).unwrap();
        assert_eq!(draft.unwrap()["name"], "unsaved");
        assert!(state.scene_draft.lock().await.draft_id.is_empty());
    }

    #[tokio::test]
    async fn a_closed_session_draft_is_restored_once_and_keeps_its_row() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let state = session(&database).await;
        flush(&state).await;
        edit(&state, "unsaved").await;
        flush(&state).await;
        let draft_id = state.scene_draft.lock().await.draft_id.clone();
        assert!(list(&state).await.unwrap().is_empty(), "its session is open");
        assert_eq!(
            discard(&state, &draft_id).await.unwrap_err().code.as_deref(),
            Some("draft_in_use")
        );

        crate::clear_current_live_session_non_gpu_resources(&state).await;
        *state.current_live_state.write().await = None;
        let listed = list(&state).await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].draft_id, draft_id);

        let (session_id, name) = restore(&state, &draft_id).await.unwrap();
        assert_eq!(name, "unsaved");
        assert!(list(&state).await.unwrap().is_empty());
        assert!(restore(&state, &draft_id).await.is_err());

        let restored = state.with_live_session(state.get_live_session(&session_id).unwrap());
        let scene = restored
            .current_live_state
            .read()
            .await
            .as_ref()
            .and_then(|snapshot| snapshot.scene_document.clone())
            .unwrap();
        assert_eq!(scene.scene.name, "unsaved");
        flush(&restored).await;
        let rows = open(&database)
            .unwrap()
            .kv_with_prefix(DRAFT_KEY_PREFIX)
            .unwrap();
        assert_eq!(rows.len(), 1, "the same row, not a second one");
        assert_eq!(rows[0].1["draft_id"], draft_id.as_str());
        assert_eq!(rows[0].1["session_id"], session_id.as_str());

        // The project request reaches the server without this session's scope.
        let mut saved = scene;
        saved.editor.workspace_ui = Some(Default::default());
        mark_saved_in_sessions(&state, &saved).await;
        flush(&restored).await;
        assert!(stored(&restored, &database).await.is_none());
    }

    #[tokio::test]
    async fn a_discarded_draft_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let state = session(&database).await;
        flush(&state).await;
        edit(&state, "unsaved").await;
        let draft_id = state.scene_draft.lock().await.draft_id.clone();
        crate::clear_current_live_session_non_gpu_resources(&state).await;
        *state.current_live_state.write().await = None;

        discard(&state, &draft_id).await.unwrap();
        assert!(list(&state).await.unwrap().is_empty());
        assert_eq!(
            discard(&state, &draft_id).await.unwrap_err().code.as_deref(),
            Some("draft_not_found")
        );
    }

    #[test]
    fn revision_and_mesh_markers_are_not_edits() {
        let scene = SceneDocument::default();
        let mut touched = scene.clone();
        touched.revision = 9;
        touched.editor.workspace_ui = Some(Default::default());
        assert_eq!(scene_digest(&scene).unwrap(), scene_digest(&touched).unwrap());
        touched.scene.name = "other".into();
        assert_ne!(scene_digest(&scene).unwrap(), scene_digest(&touched).unwrap());
    }
}
