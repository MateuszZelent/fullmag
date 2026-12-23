//! Preview image of a finished run in the user's `workspace.db`.
//!
//! The worker registers the results folder; only the API holds the session
//! picture, so the API attaches it. Everything here is best effort: a missing
//! preview never affects a run, a projection or an upload.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fullmag_workspace::{ItemKind, Query, Workspace, WorkspaceError};

use crate::router_v2::handlers::sessions::thumbnail::{
    current_thumbnail, SessionThumbnailOrigin, StoredSessionThumbnail,
};
use crate::router_v2::handlers::workspace_limits::workspace_db_path;
use crate::types::AppState;

/// More recent result folders than any run can add between two lookups.
const RECENT_RESULTS: usize = 1_000;

#[derive(Debug, Clone)]
pub(crate) struct FinishedRun {
    run_id: String,
    geometry_revision: Option<String>,
}

/// Store the current session preview for the results of `run_id`.
pub(crate) fn spawn(state: &Arc<AppState>, run_id: String) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let Ok(thumbnail) = current_thumbnail(&state).await else {
            return; // Nothing to draw, or the session is already closed.
        };
        if current_run_id(&state).await.as_deref() != Some(run_id.as_str()) {
            return;
        }
        *state.finished_run_preview.write().await = Some(FinishedRun {
            run_id: run_id.clone(),
            geometry_revision: thumbnail.geometry_revision.clone(),
        });
        store(&state, run_id, thumbnail).await;
    });
}

/// The browser captures its viewport when the user leaves it, usually after
/// the run. Use that picture while it still shows the geometry of the run.
pub(crate) async fn update_from_viewport(state: &AppState, thumbnail: &StoredSessionThumbnail) {
    let Some(finished) = state.finished_run_preview.read().await.clone() else {
        return;
    };
    if finished.geometry_revision == thumbnail.geometry_revision
        && current_run_id(state).await.as_deref() == Some(finished.run_id.as_str())
    {
        store(state, finished.run_id, thumbnail.clone()).await;
    }
}

async fn current_run_id(state: &AppState) -> Option<String> {
    let current = state.current_live_state.read().await;
    Some(current.as_ref()?.run.as_ref()?.run_id.clone())
}

async fn store(state: &AppState, run_id: String, thumbnail: StoredSessionThumbnail) {
    // Tests opt in through the override and never touch a real user database.
    if cfg!(test) && state.workspace_db_path_override.is_none() {
        return;
    }
    let database: PathBuf = match workspace_db_path(state) {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(%error, "cannot resolve the user workspace database");
            return;
        }
    };
    let outcome = tokio::task::spawn_blocking(move || {
        attach(&database, &run_id, &thumbnail).map_err(|error| error.to_string())
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()));
    if let Err(error) = outcome {
        tracing::warn!(%error, "could not store the preview of the finished run");
    }
}

/// Set the preview of every results folder of `run_id`. A server render only
/// fills a gap, so it never replaces an earlier viewport capture.
fn attach(
    database: &Path,
    run_id: &str,
    thumbnail: &StoredSessionThumbnail,
) -> Result<usize, WorkspaceError> {
    if !database.is_file() {
        return Ok(0);
    }
    let (workspace, _) = Workspace::open(database)?;
    if workspace.read_only_reason().is_some() {
        return Ok(0);
    }
    let results = workspace.list(&Query {
        kind: Some(ItemKind::Result),
        limit: RECENT_RESULTS,
        include_missing: false,
        ..Query::default()
    })?;
    let mut updated = 0;
    for item in results {
        // `<name>.zarr/<run id>/<step>-attempt-<n>`
        let run_folder = Path::new(&item.path).parent().and_then(Path::file_name);
        if run_folder != Some(OsStr::new(run_id)) {
            continue;
        }
        if thumbnail.origin == SessionThumbnailOrigin::ServerGeometry
            && workspace.get_thumbnail(item.id)?.is_some()
        {
            continue;
        }
        workspace.set_thumbnail(item.id, &thumbnail.sha256, &thumbnail.png)?;
        updated += 1;
    }
    Ok(updated)
}

#[cfg(test)]
mod run_result_preview_tests {
    use super::*;
    use fullmag_workspace::{Actor, SeenItem};

    fn picture(origin: SessionThumbnailOrigin, tag: u8) -> StoredSessionThumbnail {
        let mut png = vec![0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
        png.push(tag);
        StoredSessionThumbnail {
            sha256: fullmag_session::hex_sha256(&png),
            png,
            colouring: "none".into(),
            origin,
            geometry_revision: None,
        }
    }

    #[test]
    fn a_preview_reaches_only_the_results_of_its_run_and_a_capture_wins() {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("workspace.db");
        let server = picture(SessionThumbnailOrigin::ServerGeometry, 1);
        assert_eq!(attach(&database, "run-a", &server).unwrap(), 0);
        assert!(!database.exists(), "a lookup never creates the database");

        let (workspace, _) = Workspace::open(&database).unwrap();
        let add = |leaf: &str| {
            let path = dir.path().join("disk.zarr").join(leaf);
            std::fs::create_dir_all(&path).unwrap();
            let mut seen = SeenItem::new(ItemKind::Result, &path);
            seen.actor = Actor::Web;
            workspace.observe(&seen).unwrap().item_id
        };
        let first = add("run-a/step-1-attempt-1");
        let second = add("run-a/step-2-attempt-1");
        let other = add("run-b/step-1-attempt-1");
        let stored = |id: i64| workspace.get_thumbnail(id).unwrap().map(|image| image.png);

        assert_eq!(attach(&database, "run-a", &server).unwrap(), 2);
        assert_eq!(stored(first), Some(server.png.clone()));
        assert_eq!(stored(second), Some(server.png.clone()));
        assert_eq!(stored(other), None);

        let capture = picture(SessionThumbnailOrigin::ClientViewport, 2);
        assert_eq!(attach(&database, "run-a", &capture).unwrap(), 2);
        assert_eq!(attach(&database, "run-a", &server).unwrap(), 0);
        assert_eq!(stored(first), Some(capture.png));
    }
}
