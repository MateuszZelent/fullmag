//! Safe atomic script saving (UTF-8 without BOM, CRLF/LF preservation,
//! timestamped `script-backups/` snapshots) and lightweight 1.5s stat-poll
//! external-editor `disk_changed` watcher (ADR 0090 / Review Focus #3 & #4).

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::error::ApiError;
use crate::schemas::realtime::{RealtimeResourceChange, RealtimeResourceName};
use crate::types::AppState;

/// Polling cadence for the lightweight active-script `stat` watcher.
pub(crate) const ACTIVE_SCRIPT_STAT_POLL_INTERVAL: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineEndingStyle {
    Lf,
    Crlf,
}

impl LineEndingStyle {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "lf",
            Self::Crlf => "crlf",
        }
    }
}

/// Detect dominant line ending in raw file bytes (`\r\n` -> `Crlf`, otherwise `Lf`).
pub(crate) fn detect_line_ending_bytes(bytes: &[u8]) -> LineEndingStyle {
    if bytes.windows(2).any(|pair| pair == b"\r\n") {
        LineEndingStyle::Crlf
    } else {
        LineEndingStyle::Lf
    }
}

/// Encode `source` as UTF-8 **without** BOM, normalizing line endings to `target_style`
/// so CRLF files stay CRLF and LF files stay LF (Review Focus #3).
pub(crate) fn encode_utf8_no_bom_preserving_line_ending(
    source: &str,
    target_style: LineEndingStyle,
) -> Vec<u8> {
    let without_bom = source.strip_prefix('\u{feff}').unwrap_or(source);
    let normalized = match target_style {
        LineEndingStyle::Lf => without_bom.replace("\r\n", "\n"),
        LineEndingStyle::Crlf => {
            let lf_only = without_bom.replace("\r\n", "\n");
            lf_only.replace('\n', "\r\n")
        }
    };
    normalized.into_bytes()
}

/// Write a timestamped backup copy of `existing_bytes` under
/// `<workspace_root>/script-backups/<stem>.<unix_ms>.<sha8>.py.bak` before overwriting.
pub(crate) fn create_timestamped_script_backup(
    workspace_root: &Path,
    target_path: &Path,
    existing_bytes: &[u8],
) -> Result<PathBuf, ApiError> {
    let backups_dir = workspace_root.join("script-backups");
    fs::create_dir_all(&backups_dir).map_err(|error| {
        ApiError::internal(format!(
            "failed to create script-backups directory '{}': {error}",
            backups_dir.display()
        ))
    })?;
    let stem = target_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("script");
    let sanitized_stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let sha = crate::script::sha256_hex(existing_bytes);
    let backup_name = format!("{sanitized_stem}.{now_ms}.{}.py.bak", &sha[..8]);
    let backup_path = backups_dir.join(backup_name);
    write_file_atomically(&backup_path, existing_bytes)?;
    Ok(backup_path)
}

struct TempFileCleanup(Option<PathBuf>);

impl Drop for TempFileCleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Write `bytes` atomically by creating a sibling temp file in `target_path.parent()`,
/// flushing with `sync_all()`, and renaming over `target_path`.
pub(crate) fn write_file_atomically(target_path: &Path, bytes: &[u8]) -> Result<(), ApiError> {
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            ApiError::bad_request(format!(
                "script target has no parent directory: {}",
                target_path.display()
            ))
        })?;
    fs::create_dir_all(parent).map_err(|error| {
        ApiError::internal(format!(
            "failed to prepare script target directory '{}': {error}",
            parent.display()
        ))
    })?;
    let file_name = target_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("script.py");
    let tmp_path = parent.join(format!(
        ".{file_name}.fullmag-save-{}-{}.tmp",
        std::process::id(),
        crate::uuid_v4_hex()
    ));
    let mut cleanup = TempFileCleanup(Some(tmp_path.clone()));
    {
        let mut file = File::create(&tmp_path).map_err(|error| {
            ApiError::internal(format!(
                "failed to create atomic temp file '{}': {error}",
                tmp_path.display()
            ))
        })?;
        file.write_all(bytes).map_err(|error| {
            ApiError::internal(format!(
                "failed to write script temp file '{}': {error}",
                tmp_path.display()
            ))
        })?;
        file.sync_all().map_err(|error| {
            ApiError::internal(format!(
                "failed to flush script temp file '{}': {error}",
                tmp_path.display()
            ))
        })?;
    }
    fs::rename(&tmp_path, target_path).map_err(|error| {
        ApiError::internal(format!(
            "failed to atomically replace '{}': {error}",
            target_path.display()
        ))
    })?;
    cleanup.0 = None;
    Ok(())
}

/// Tracks hashes written by our own `/model/script/save` calls keyed by
/// `(session_id, canonical_path)` so pre-`/apply` saves never self-trigger a
/// false `disk_changed` WS event on the next stat-poll tick.
fn self_saved_hashes() -> &'static Mutex<HashMap<(String, PathBuf), String>> {
    static MAP: OnceLock<Mutex<HashMap<(String, PathBuf), String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn record_self_saved_script_sha256(session_id: &str, script_path: &Path, sha256: &str) {
    if session_id.is_empty() || script_path.as_os_str().is_empty() {
        return;
    }
    let key = (
        session_id.to_string(),
        crate::script::comparable_path(script_path),
    );
    if let Ok(mut guard) = self_saved_hashes().lock() {
        if guard.len() >= 128 && !guard.contains_key(&key) {
            guard.clear();
        }
        guard.insert(key, sha256.to_string());
    }
}

fn consume_matching_self_saved_sha256(session_id: &str, script_path: &Path, new_sha: &str) -> bool {
    let key = (
        session_id.to_string(),
        crate::script::comparable_path(script_path),
    );
    let Ok(mut guard) = self_saved_hashes().lock() else {
        return false;
    };
    if guard.get(&key).map(String::as_str) == Some(new_sha) {
        guard.remove(&key);
        true
    } else {
        false
    }
}

/// Per-watcher cached `stat` fingerprint for the single active session script.
#[derive(Debug, Default, Clone)]
pub(crate) struct ActiveScriptDiskTracker {
    pub session_id: String,
    pub path: PathBuf,
    pub last_len: Option<u64>,
    pub last_modified: Option<SystemTime>,
    pub last_sha256: Option<String>,
}

/// Run a single lightweight stat-first check of the active session's bound `script_path`.
/// Only reads & hashes the file when `(len, modified)` changes; emits a thin WS
/// `RealtimeResourceName::Script` (`resource_id = Some("disk_changed")`) invalidation
/// when external edits alter the file's SHA-256 on disk. Returns `true` if a
/// `disk_changed` invalidation was emitted.
pub(crate) async fn poll_active_script_disk_change_once(
    state: &AppState,
    tracker: &mut ActiveScriptDiskTracker,
) -> bool {
    let observed = {
        let guard = state.current_live_state.read().await;
        let Some(snapshot) = guard.as_ref() else {
            *tracker = ActiveScriptDiskTracker::default();
            return false;
        };
        let path_str = snapshot.session.script_path.trim();
        if path_str.is_empty() {
            *tracker = ActiveScriptDiskTracker::default();
            return false;
        }
        (
            snapshot.session.session_id.clone(),
            snapshot.run.as_ref().map(|r| r.run_id.clone()),
            PathBuf::from(path_str),
            snapshot
                .applied_script
                .as_ref()
                .and_then(|applied| applied.disk_sha256_at_apply.clone()),
        )
    };
    let (session_id, run_id, script_path, applied_disk_sha) = observed;

    // Reset baseline when session or bound file changes.
    let reset_needed = tracker.session_id != session_id || tracker.path != script_path;
    let stat_path = script_path.clone();
    let stat_result = tokio::task::spawn_blocking(move || {
        let meta = fs::metadata(&stat_path).ok()?;
        if !meta.is_file() {
            return None;
        }
        Some((meta.len(), meta.modified().ok()))
    })
    .await
    .ok()
    .flatten();

    let Some((len, modified)) = stat_result else {
        // File vanished after previously existing -> notify once.
        let previously_tracked = !reset_needed && tracker.last_sha256.is_some();
        tracker.session_id = session_id.clone();
        tracker.path = script_path;
        tracker.last_len = None;
        tracker.last_modified = None;
        tracker.last_sha256 = None;
        if previously_tracked {
            return emit_disk_changed_invalidation(state, session_id, run_id).await;
        }
        return false;
    };

    if !reset_needed && tracker.last_len == Some(len) && tracker.last_modified == modified {
        return false;
    }

    let hash_path = script_path.clone();
    let new_sha = tokio::task::spawn_blocking(move || {
        fs::read(&hash_path)
            .ok()
            .map(|bytes| crate::script::sha256_hex(&bytes))
    })
    .await
    .ok()
    .flatten();

    let Some(new_sha) = new_sha else {
        return false;
    };

    let prev_sha = if reset_needed {
        None
    } else {
        tracker.last_sha256.clone()
    };

    tracker.session_id = session_id.clone();
    tracker.path = script_path;
    tracker.last_len = Some(len);
    tracker.last_modified = modified;
    tracker.last_sha256 = Some(new_sha.clone());

    if reset_needed {
        // First observation establishes baseline; only trigger immediately if
        // `applied_script.disk_sha256_at_apply` already disagrees with disk.
        if let Some(expected) = applied_disk_sha {
            if expected != new_sha {
                return emit_disk_changed_invalidation(state, session_id, run_id).await;
            }
        }
        return false;
    }

    if prev_sha.as_deref() == Some(new_sha.as_str()) {
        return false;
    }
    if applied_disk_sha.as_deref() == Some(new_sha.as_str())
        || consume_matching_self_saved_sha256(&session_id, &tracker.path, &new_sha)
    {
        // Change was written by our own `/save` or `/apply`; not external drift.
        return false;
    }

    emit_disk_changed_invalidation(state, session_id, run_id).await
}

async fn emit_disk_changed_invalidation(
    state: &AppState,
    session_id: String,
    run_id: Option<String>,
) -> bool {
    let next_revision = {
        let mut guard = state.current_live_state.write().await;
        let Some(snapshot) = guard.as_mut() else {
            return false;
        };
        if snapshot.session.session_id != session_id {
            return false;
        }
        snapshot.script_revision = snapshot.script_revision.saturating_add(1).max(1);
        snapshot.state_version = snapshot.state_version.wrapping_add(1);
        snapshot.script_revision
    };
    crate::publish_current_live_realtime_resource_changes(
        state,
        session_id,
        run_id,
        vec![RealtimeResourceChange {
            resource: RealtimeResourceName::Script,
            revision: next_revision,
            resource_id: Some("disk_changed".to_string()),
            quantity_ids: Vec::new(),
            broad: false,
            domain_generation_id: None,
            recommended_fetch: Some("/v2/sessions/current/model/script".to_string()),
        }],
        false,
        0,
    )
    .await
    .is_ok()
}

/// Spawn the background 1.5s stat-poll watcher for the active session's bound script.
pub(crate) fn spawn_active_script_disk_watcher(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(ACTIVE_SCRIPT_STAT_POLL_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tracker = ActiveScriptDiskTracker::default();
        loop {
            interval.tick().await;
            let _ = poll_active_script_disk_change_once(state.as_ref(), &mut tracker).await;
        }
    });
}
