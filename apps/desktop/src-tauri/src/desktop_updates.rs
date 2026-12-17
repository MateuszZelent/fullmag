// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

// Portable editions are complete archives. A check can offer a download in
// the system browser, but never replaces files or restarts an active study.
use crate::api_sidecar::packaged_install_root;
use crate::workspace_commands::{self, WorkspaceHost};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tauri::{AppHandle, State};

const REPOSITORY: &str = "MateuszZelent/fullmag";
const CHECK_SETTING: &str = "desktop.updates.automatic";
const LAST_CHECK: &str = "desktop.updates.last_check";
const MAX_PAGES: usize = 4;
const MARKER: &str = "<!-- fullmag-desktop-v1 ";
const PLATFORM: &str = if cfg!(target_os = "windows") {
    "windows-x86_64"
} else {
    "linux-x86_64"
};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Profile {
    Reference,
    Native,
    NativeMpi,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Installed {
    tag: String,
    solver_profile: Profile,
    release_build: u64,
}

#[derive(Deserialize)]
struct Manifest {
    product: String,
    repository: String,
    platform: String,
    #[serde(flatten)]
    installed: Installed,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    solver_profile: Profile,
    release_build: u64,
}

// Custom tags have arbitrary build suffixes. Compare the numeric release
// series, then the release workflow number, never the spelling of a suffix.
fn series(tag: &str) -> Option<[u64; 3]> {
    if tag.len() > 128
        || tag.contains("..")
        || tag.ends_with('.')
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
    {
        return None;
    }
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let mut tail = parts.next()?.splitn(2, ['-', '.']);
    let patch = tail.next()?.parse().ok()?;
    if tail.next() == Some("") {
        return None;
    }
    Some([major, minor, patch])
}

fn parse_installation(bytes: &[u8]) -> Option<Installed> {
    let manifest: Manifest =
        serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)).ok()?;
    if manifest.product != "fullmag"
        || !manifest.repository.eq_ignore_ascii_case(REPOSITORY)
        || manifest.platform != PLATFORM
        || manifest.installed.release_build == 0
    {
        return None;
    }
    series(&manifest.installed.tag)?;
    Some(manifest.installed)
}

fn installed() -> Option<&'static Installed> {
    static INSTALLED: OnceLock<Option<Installed>> = OnceLock::new();
    INSTALLED
        .get_or_init(|| {
            if !cfg!(all(
                target_arch = "x86_64",
                any(target_os = "windows", target_os = "linux")
            )) {
                return None;
            }
            let root = packaged_install_root(&std::env::current_exe().ok()?)?;
            let file = std::fs::File::open(root.join("release-manifest.json")).ok()?;
            parse_installation(&read_limited(file, 8 * 1024 * 1024).ok()?)
        })
        .as_ref()
}

impl Installed {
    fn version(&self) -> &str {
        // About formats the version with a leading v. The update report
        // and asset names must retain the exact tag.
        self.tag.strip_prefix('v').unwrap_or(&self.tag)
    }
}

pub(crate) fn version() -> &'static str {
    installed().map_or(env!("CARGO_PKG_VERSION"), Installed::version)
}

fn archive_name(tag: &str) -> String {
    let extension = if cfg!(target_os = "windows") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("fullmag-{tag}-{PLATFORM}.{extension}")
}

fn download_url(tag: &str) -> String {
    format!(
        "https://github.com/{REPOSITORY}/releases/download/{tag}/{}",
        archive_name(tag)
    )
}

fn metadata(body: &str) -> Option<Marker> {
    let mut markers = body
        .lines()
        .filter_map(|line| line.trim().strip_prefix(MARKER));
    let payload = markers.next()?.strip_suffix(" -->")?;
    if markers.next().is_some() {
        return None;
    }
    serde_json::from_str(payload).ok()
}

fn newest_compatible(app: &Installed, releases: &[Value]) -> Option<String> {
    let current = series(&app.tag)?;
    releases
        .iter()
        .filter_map(|release| {
            if release["draft"] != false
                || release["prerelease"] != false
                || !release["published_at"].is_string()
            {
                return None;
            }
            let marker = metadata(release["body"].as_str()?)?;
            let tag = release["tag_name"].as_str()?;
            let version = series(tag)?;
            if marker.solver_profile != app.solver_profile
                || version < current
                || marker.release_build <= app.release_build
                || tag == app.tag
            {
                return None;
            }
            let assets = release["assets"].as_array()?;
            let uploaded = |name: &str| {
                assets.iter().find(|asset| {
                    asset["name"] == name
                        && asset["state"] == "uploaded"
                        && asset["size"].as_u64().is_some_and(|size| size > 0)
                })
            };
            uploaded("SHA256SUMS")?;
            let bundle = uploaded(&archive_name(tag))?;
            if bundle["browser_download_url"].as_str()? != download_url(tag) {
                return None;
            }
            Some(((version, marker.release_build), tag))
        })
        .max_by_key(|(key, _)| *key)
        .map(|(_, tag)| tag.to_owned())
}

fn read_limited(reader: impl Read, limit: u64) -> Result<Vec<u8>, ()> {
    let mut bytes = Vec::new();
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > limit {
        return Err(());
    }
    Ok(bytes)
}

fn release_pages(
    app: &Installed,
    mut fetch: impl FnMut(usize) -> Result<(Vec<Value>, bool), ()>,
) -> Result<Vec<Value>, ()> {
    let mut releases = Vec::new();
    for page in 1..=MAX_PAGES {
        let (items, more) = fetch(page)?;
        releases.extend(items);
        if !more {
            return Ok(releases);
        }
    }
    // A real matching offer is safe. A partial list cannot establish that
    // there is no newer compatible build.
    newest_compatible(app, &releases)
        .map(|_| releases)
        .ok_or(())
}

fn github_releases(app: &Installed) -> Result<Vec<Value>, ()> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let client = reqwest::blocking::Client::builder()
        .user_agent("Fullmag-Desktop")
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .build()
        .map_err(|_| ())?;
    release_pages(app, |page| {
        // Only use the Link header as an indication to continue. Keep the
        // origin, repository and page counter under the host's control.
        let response = client
            .get(format!(
                "https://api.github.com/repos/{REPOSITORY}/releases?per_page=50&page={page}"
            ))
            .header("Accept", "application/vnd.github+json")
            .timeout(deadline.checked_duration_since(Instant::now()).ok_or(())?)
            .send()
            .map_err(|_| ())?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(());
        }
        let more = response
            .headers()
            .get_all(reqwest::header::LINK)
            .iter()
            .any(|header| {
                header
                    .to_str()
                    .is_ok_and(|links| links.contains("rel=\"next\""))
            });
        let items =
            serde_json::from_slice(&read_limited(response, 2 * 1024 * 1024)?).map_err(|_| ())?;
        Ok((items, more))
    })
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(tag = "status", rename_all = "lowercase")]
enum Status {
    Idle,
    Current,
    Unavailable,
    Available { version: String },
}

// A writable workspace can suppress a duplicate check. It cannot grant an
// offer: only a live, validated GitHub response can authorize a download.
#[derive(Deserialize)]
struct RecentCheck {
    app: Installed,
    platform: String,
    time: SystemTime,
    current: bool,
}

#[derive(Default)]
struct Cache {
    last: Option<(SystemTime, Status)>,
}

impl Cache {
    fn check(
        &mut self,
        app: &Installed,
        enabled: bool,
        manual: bool,
        fetch: impl FnOnce() -> Result<Vec<Value>, ()>,
    ) -> Status {
        if !manual {
            if !enabled {
                return Status::Idle;
            }
            if let Some((at, status)) = &self.last {
                let interval = if *status == Status::Unavailable {
                    300
                } else {
                    6 * 3600
                };
                if at
                    .elapsed()
                    .is_ok_and(|age| age < Duration::from_secs(interval))
                {
                    return status.clone();
                }
            }
        }
        let status = match fetch() {
            Ok(releases) => newest_compatible(app, &releases)
                .map_or(Status::Current, |version| Status::Available { version }),
            Err(()) => Status::Unavailable,
        };
        self.last = Some((SystemTime::now(), status.clone()));
        status
    }

    fn check_workspace(
        &mut self,
        host: &WorkspaceHost,
        legacy: Option<&Path>,
        app: &Installed,
        enabled: bool,
        manual: bool,
        fetch: impl FnOnce() -> Result<Vec<Value>, ()>,
    ) -> Status {
        if enabled && !manual && self.last.is_none() {
            let recent = host
                .with(legacy, |db, _| {
                    db.get_kv(LAST_CHECK).map_err(|e| e.to_string())
                })
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<RecentCheck>(value).ok());
            if let Some(record) = recent.filter(|r| r.platform == PLATFORM && &r.app == app) {
                self.last = Some((
                    record.time,
                    if record.current {
                        Status::Current
                    } else {
                        Status::Unavailable
                    },
                ));
            }
        }
        let previous = self.last.as_ref().map(|(time, _)| *time);
        let status = self.check(app, enabled, manual, fetch);
        if let Some((time, _)) = &self.last {
            if Some(*time) != previous {
                // Persistence is best effort. A cache write must never hide an offer.
                let _ = host.with(legacy, |db, _| {
                    let write = match status {
                        Status::Current | Status::Unavailable => db.set_kv(
                            LAST_CHECK,
                            &serde_json::json!({
                                "app": app,
                                "platform": PLATFORM,
                                "time": time,
                                "current": status == Status::Current,
                            }),
                        ),
                        _ => db.remove_kv(LAST_CHECK),
                    };
                    write.map_err(|e| e.to_string())
                });
            }
        }
        status
    }

    fn offered_download(&self, requested: &str) -> Result<String, String> {
        match &self.last {
            Some((_, Status::Available { version })) if version == requested => {
                Ok(download_url(version))
            }
            _ => Err("This update is no longer available. Check again.".into()),
        }
    }
}

fn automatic(
    host: &WorkspaceHost,
    legacy: Option<&Path>,
    choice: Option<bool>,
) -> Result<bool, String> {
    host.with(legacy, |workspace, _| {
        if let Some(enabled) = choice {
            workspace
                .set_kv(CHECK_SETTING, &Value::Bool(enabled))
                .map_err(|error| error.to_string())?;
            return Ok(enabled);
        }
        match workspace
            .get_kv(CHECK_SETTING)
            .map_err(|error| error.to_string())?
        {
            None => Ok(true),
            Some(Value::Bool(value)) => Ok(value),
            Some(_) => Err("Invalid update preference".into()),
        }
    })
}

#[derive(Clone, Default)]
pub(crate) struct Updates(Arc<Mutex<Cache>>);

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum Request {
    Startup,
    Check,
    Configure { enabled: bool },
    Download { version: String },
}

#[derive(Serialize)]
pub(crate) struct Report {
    installed: &'static str,
    platform: &'static str,
    solver_profile: Profile,
    automatic: bool,
    #[serde(flatten)]
    status: Status,
}

#[tauri::command]
pub(crate) async fn desktop_updates(
    app: AppHandle,
    workspace: State<'_, WorkspaceHost>,
    updates: State<'_, Updates>,
    request: Request,
) -> Result<Option<Report>, String> {
    let workspace = workspace.inner().clone();
    let legacy = workspace_commands::legacy_index_path(&app);
    let updates = updates.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(app) = installed() else {
            return Ok(None);
        };
        // Serialize only this process's update checks. Never hold the workspace
        // database lock across a network request or while opening the browser.
        let mut cache = updates.0.lock().map_err(|_| "Update check interrupted")?;
        let choice = match request {
            Request::Configure { enabled } => Some(enabled),
            _ => None,
        };
        let enabled = automatic(&workspace, legacy.as_deref(), choice)?;
        let status = match request {
            Request::Download { version } => {
                let url = cache.offered_download(&version)?;
                open::that_detached(url).map_err(|_| "Could not open the system browser")?;
                Status::Available { version }
            }
            Request::Configure { enabled: false } => {
                cache.last = None;
                Status::Idle
            }
            _ => cache.check_workspace(
                &workspace,
                legacy.as_deref(),
                app,
                enabled,
                matches!(request, Request::Check),
                || github_releases(app),
            ),
        };
        Ok(Some(Report {
            installed: &app.tag,
            platform: PLATFORM,
            solver_profile: app.solver_profile,
            automatic: enabled,
            status,
        }))
    })
    .await
    .map_err(|_| "Update check interrupted".to_string())?
}

#[cfg(test)]
mod tests;
