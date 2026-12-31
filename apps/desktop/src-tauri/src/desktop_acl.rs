// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

// Tauri treats the loopback UI as remote. Grant the desktop host only to
// the main webview of the API whose process and instance we have verified.
use crate::api_sidecar::SidecarHost;
use crate::script_run::ScriptRunHost;
use tauri::ipc::{CapabilityBuilder, Invoke};
use tauri::Manager;
use url::Url;
use uuid::Uuid;

pub(crate) fn workspace_capability(ui: &Url) -> CapabilityBuilder {
    CapabilityBuilder::new("owned-workspace")
        .local(false)
        .webview("main")
        .remote(ui.origin().ascii_serialization())
        .permission("allow-owned-workspace")
}

fn valid_port(port: &str) -> bool {
    (1..=5).contains(&port.len())
        && port.bytes().all(|byte| byte.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|value| value > 0)
}

// Mirror the shell routes in apps/control-room/src/kernel/layout/tabRoutes.ts.
fn is_workspace_path(target: &Url) -> bool {
    if target.path() == "/" {
        return true;
    }
    let path = target.path().strip_suffix('/').unwrap_or(target.path());
    let parts: Vec<_> = path.split('/').skip(1).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    let mut ports = target.query_pairs().filter(|(name, _)| name == "port");
    match parts.as_slice() {
        ["workspace"] | ["home"] | ["home", _] | ["home", "settings" | "about", _] => true,
        ["session", name] => ports.next().is_none_or(|(_, port)| {
            valid_port(&port)
                && ports.next().is_none()
                && !name.contains('~')
                && !name.contains("%7e")
                && !name.contains("%7E")
        }),
        ["session", _, "3dview" | "2dview" | "script" | "live-charts" | "analyze", rest @ ..] => {
            ports.next().is_none()
                && matches!(rest, [] | ["nodes", _] | ["objects", _, ..] | ["airbox", ..])
        }
        ["instance", port] => valid_port(port) && ports.next().is_none(),
        ["analyze", id] => id.strip_prefix("analyze-").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }),
        ["model-preview", id] => id.strip_prefix("preview-").is_some_and(|suffix| {
            suffix.len() == 32
                && suffix
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }),
        _ => false,
    }
}

// Use the same single, canonical, non-nil UUID as apiInstancePin.ts on both
// the original launch URL and the URL reported by the webview after F5.
fn instance_pin(url: &Url) -> Option<Uuid> {
    let mut pins = url
        .query_pairs()
        .filter(|(name, _)| name == "fullmag_api_instance");
    let (_, pin) = pins.next()?;
    let instance = Uuid::parse_str(&pin).ok()?;
    (pins.next().is_none() && !instance.is_nil() && pin == instance.to_string()).then_some(instance)
}

pub(crate) fn is_workspace_navigation(ui: &Url, target: &Url) -> bool {
    target.origin() == ui.origin()
        && target.username().is_empty()
        && target.password().is_none()
        && is_workspace_path(target)
        && instance_pin(ui).is_some_and(|expected| instance_pin(target) == Some(expected))
}

pub(crate) fn is_splash_origin(url: &Url) -> bool {
    if url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or_default();
    (scheme == "tauri" && host == "localhost")
        || ((scheme == "http" || scheme == "https") && host == "tauri.localhost")
}

pub(crate) fn is_splash_command(command: &str) -> bool {
    matches!(
        command,
        "desktop_splash_ready"
            | "desktop_splash_retry"
            | "desktop_splash_quit"
            | "desktop_splash_open_log"
            | "desktop_splash_start_dragging"
            | "desktop_splash_close_complete"
    )
}

fn splash_window_command(command: &str, label: &str, current_url: Option<&Url>) -> bool {
    label == crate::splash::SPLASH_WINDOW_LABEL
        && is_splash_command(command)
        && current_url.is_some_and(is_splash_origin)
}

fn script_window_command(command: &str, label: &str, active: impl FnOnce(&str) -> bool) -> bool {
    command == "desktop_window"
        && label
            .strip_prefix("script-run-")
            .is_some_and(|id| !id.is_empty() && active(id))
}

// A TCP port can be reused after a crash. Never let a replacement listener
// inherit the sidecar's desktop access, even if its URL matches the ACL.
pub(crate) fn with_live_sidecar(handler: impl Fn(Invoke) -> bool) -> impl Fn(Invoke) -> bool {
    move |invoke| {
        let view = invoke.message.webview_ref();
        // The local startup splash window must work BEFORE the sidecar is ready
        // and AFTER a boot failure, strictly limited to its own splash commands
        // and bundled Tauri local origin.
        if view.label() == crate::splash::SPLASH_WINDOW_LABEL
            && splash_window_command(
                invoke.message.command(),
                view.label(),
                view.url().ok().as_ref(),
            )
        {
            return handler(invoke);
        }
        // A script has its own verified API and can only handle its own frame.
        // Its ACL never grants access to main's workspace or bridge commands.
        if script_window_command(invoke.message.command(), view.label(), |id| {
            view.try_state::<ScriptRunHost>()
                .is_some_and(|host| host.has_active_run(id))
        }) {
            return handler(invoke);
        }
        let live = view.label() == "main"
            && !is_splash_command(invoke.message.command())
            && view
                .try_state::<SidecarHost>()
                .is_some_and(|host| host.is_running());
        if !live {
            // Recover a usable system close button if the sidecar exits unexpectedly.
            if view.label() == "main"
                && invoke.message.command() == "desktop_window"
                && view.window().set_decorations(true).is_ok()
            {
                invoke
                    .resolver
                    .reject(serde_json::json!({"code": "system-frame-restored"}));
                return true;
            }
            invoke
                .resolver
                .reject("The local Fullmag API is no longer available");
            return true;
        }
        handler(invoke)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::RuntimeCapability;
    use tauri::utils::acl::capability::CapabilityFile;

    #[test]
    fn splash_commands_are_strictly_scoped_to_local_splash_webview() {
        let linux_local = Url::parse("tauri://localhost/splash.html").unwrap();
        let windows_local = Url::parse("http://tauri.localhost/splash.html").unwrap();
        let windows_https = Url::parse("https://tauri.localhost/splash.html").unwrap();
        let loopback_remote = Url::parse("http://127.0.0.1:8081/workspace/").unwrap();
        let evil_remote = Url::parse("https://evil.example/splash.html").unwrap();

        for local in [&linux_local, &windows_local, &windows_https] {
            assert!(is_splash_origin(local), "{local}");
            for cmd in [
                "desktop_splash_ready",
                "desktop_splash_retry",
                "desktop_splash_quit",
                "desktop_splash_open_log",
                "desktop_splash_start_dragging",
                "desktop_splash_close_complete",
            ] {
                assert!(splash_window_command(cmd, "splash", Some(local)), "{cmd}");
                // Non-splash labels must never pass the splash command gate.
                assert!(!splash_window_command(cmd, "main", Some(local)), "{cmd}");
                assert!(
                    !splash_window_command(cmd, "script-run-1", Some(local)),
                    "{cmd}"
                );
            }
            // Splash window must never access workspace, updates, script, or main window commands.
            for forbidden in [
                "workspace_list",
                "desktop_window",
                "desktop_updates",
                "script_run",
                "local_window_bridge_capability",
                "local_compute_operator_capability",
                "reveal_in_file_manager",
            ] {
                assert!(
                    !splash_window_command(forbidden, "splash", Some(local)),
                    "{forbidden}"
                );
            }
        }

        // Loopback/remote/ported/userinfo/missing origins must never be granted splash commands.
        let ported_http = Url::parse("http://tauri.localhost:9999/splash.html").unwrap();
        let ported_https = Url::parse("https://tauri.localhost:8443/splash.html").unwrap();
        let ported_tauri = Url::parse("tauri://localhost:1234/splash.html").unwrap();
        let userinfo_http = Url::parse("http://evil@tauri.localhost/splash.html").unwrap();
        let userpass_http = Url::parse("http://user:pass@tauri.localhost/splash.html").unwrap();
        let userinfo_tauri = Url::parse("tauri://evil@localhost/splash.html").unwrap();
        for non_local in [
            &loopback_remote,
            &evil_remote,
            &ported_http,
            &ported_https,
            &ported_tauri,
            &userinfo_http,
            &userpass_http,
            &userinfo_tauri,
        ] {
            assert!(!is_splash_origin(non_local), "{non_local}");
            assert!(!splash_window_command(
                "desktop_splash_ready",
                "splash",
                Some(non_local)
            ));
        }
        assert!(!splash_window_command("desktop_splash_ready", "splash", None));
    }

    #[test]
    fn a_script_can_only_control_its_window_while_its_run_is_active() {
        assert!(script_window_command(
            "desktop_window",
            "script-run-abc",
            |id| id == "abc"
        ));
        assert!(!script_window_command(
            "desktop_window",
            "script-run-abc",
            |_| false
        ));
        for label in ["main", "script-run-", "other"] {
            assert!(!script_window_command("desktop_window", label, |_| true));
        }
        for command in [
            "local_window_bridge_capability",
            "workspace_list",
            "script_run",
            "desktop_window_extra",
            "desktop_updates",
        ] {
            assert!(!script_window_command(command, "script-run-abc", |_| true));
        }
    }

    const PIN: &str = "11111111-1111-4111-8111-111111111111";

    fn pinned_url(ui: &Url, address: &str) -> Url {
        let mut target = ui.join(address).unwrap();
        target
            .query_pairs_mut()
            .append_pair("fullmag_api_instance", PIN);
        target
    }

    #[test]
    fn only_the_pinned_webview_has_access() {
        let origin = Url::parse("http://127.0.0.1:8083").unwrap();
        let ui = pinned_url(&origin, "/workspace/");
        let CapabilityFile::Capability(acl) = workspace_capability(&ui).build() else {
            panic!("expected a single desktop capability");
        };
        assert!(!acl.local);
        assert!(acl.windows.is_empty());
        assert_eq!(acl.webviews, ["main"]);
        assert_eq!(acl.remote.unwrap().urls, ["http://127.0.0.1:8083"]);
        assert!(is_workspace_navigation(&ui, &ui));
        for address in ["/", "/workspace", "/workspace/?tab=settings#settings"] {
            assert!(is_workspace_navigation(&ui, &pinned_url(&ui, address)));
        }
        for other in [
            "http://127.0.0.1:8084/workspace/",
            "http://localhost:8083/workspace/",
            "http://user@127.0.0.1:8083/workspace/",
            "/file.html",
            "http://127.0.0.1:8084/session/rings",
            "http://localhost:8083/session/rings",
            "http://user@127.0.0.1:8083/session/rings",
            "/sessions/rings",
            "/session/rings/missing",
            "/instance/0",
            "/instance/+1",
            "/instance/000001",
            "/instance/65536",
            "/instance/3219?port=3201",
            "/session/rings?port=0",
            "/session/rings?port=3201&port=3202",
            "/session/Run_A~rings/3dview?port=3201",
            "/model-preview/../api",
            "/model-preview/preview-1",
            "/home/settings/resources/extra",
            "/session/../v2/sessions",
            "/v2/session/rings",
        ] {
            assert!(
                !is_workspace_navigation(&ui, &pinned_url(&ui, other)),
                "{other}"
            );
        }
        for invalid in [
            "/workspace/",
            "?fullmag_api_instance=bad",
            "?fullmag_api_instance=00000000-0000-0000-0000-000000000000",
            "?fullmag_api_instance=AAAAAAAA-AAAA-4AAA-8AAA-AAAAAAAAAAAA",
        ] {
            let malformed = ui.join(invalid).unwrap();
            assert!(!is_workspace_navigation(&malformed, &malformed));
        }
    }

    #[test]
    fn every_control_room_route_requires_one_matching_api_pin() {
        // The same cases exercise the browser formatter and the packaged HTTP fallback.
        let routes: Vec<String> = serde_json::from_str(include_str!(
            "../../../control-room/src/kernel/layout/tabRoutes.desktop.json"
        ))
        .unwrap();
        assert!(!routes.is_empty());
        let origin = Url::parse("http://127.0.0.1:8083").unwrap();
        let ui = pinned_url(&origin, "/workspace/");
        for path in routes {
            let url = pinned_url(&ui, &path);
            assert!(is_workspace_navigation(&ui, &url), "{path}");
            let mut stale = ui.join(&path).unwrap();
            assert!(!is_workspace_navigation(&ui, &stale), "{path}");
            stale.query_pairs_mut().append_pair(
                "fullmag_api_instance",
                "22222222-2222-4222-8222-222222222222",
            );
            assert!(!is_workspace_navigation(&ui, &stale), "{path}");
            let duplicate = pinned_url(&ui, url.as_str());
            assert!(!is_workspace_navigation(&ui, &duplicate), "{path}");
            assert!(!is_workspace_navigation(&duplicate, &url), "{path}");
        }
    }
}
