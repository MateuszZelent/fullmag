//! Unsaved scene edits of a live session, kept as one row in `workspace.db`.
//!
//! The row exists only while the scene differs from its last saved form. It is
//! overwritten in place and removed when the scene is saved or the edits are
//! undone. One task watches scene revisions, so every edit path is covered
//! without a hook of its own, and an idle session writes nothing.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fullmag_authoring::SceneDocument;
use fullmag_workspace::{Workspace, WorkspaceError};
use serde_json::json;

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
    let (Ok(saved), Ok(live)) = (scene_digest(saved), scene_digest(&live)) else {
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
        document: draft_document(&tracker.draft_id, snapshot, scene),
        scene: scene.clone(),
        saved_as_script,
        observation,
    })
}

fn draft_document(
    draft_id: &str,
    snapshot: &SessionStateResponse,
    scene: &SceneDocument,
) -> serde_json::Value {
    // A script generated from the scene can be generated again.
    let applied_source = snapshot
        .applied_script
        .as_ref()
        .filter(|script| !script.generated_canonical)
        .map(|script| script.source.as_str());
    json!({
        "schema": DRAFT_SCHEMA,
        "draft_id": draft_id,
        "session_id": snapshot.session.session_id,
        "name": scene.scene.name,
        "script_path": snapshot.session.script_path,
        "scene_revision": scene.revision,
        "updated_at": fullmag_workspace::now_rfc3339(),
        "scene_document": scene,
        "applied_source": applied_source,
    })
}

/// Content digest: the revision counter and mesh build markers are not edits.
fn scene_digest(scene: &SceneDocument) -> Result<String, serde_json::Error> {
    let mut scene = scene.clone();
    scene.revision = 0;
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

    #[test]
    fn revision_and_mesh_markers_are_not_edits() {
        let scene = SceneDocument::default();
        let mut touched = scene.clone();
        touched.revision = 9;
        assert_eq!(scene_digest(&scene).unwrap(), scene_digest(&touched).unwrap());
        touched.scene.name = "other".into();
        assert_ne!(scene_digest(&scene).unwrap(), scene_digest(&touched).unwrap());
    }
}
