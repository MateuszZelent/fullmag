// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

// Tauri treats the loopback UI as remote. Grant the desktop host only to
// the main webview of the API whose process and instance we have verified.
use crate::api_sidecar::ApiSidecar;
use crate::script_run::ScriptRunHost;
use std::sync::Mutex;
use tauri::ipc::{CapabilityBuilder, Invoke};
use tauri::Manager;
use url::Url;

pub(crate) fn workspace_capability(ui: &Url) -> CapabilityBuilder {
    CapabilityBuilder::new("owned-workspace")
        .local(false)
        .webview("main")
        .remote(ui.origin().ascii_serialization())
        .permission("allow-owned-workspace")
}

// Mirror the shell routes in apps/control-room/src/kernel/layout/tabRoutes.ts.
fn is_workspace_path(ui: &Url, target: &Url) -> bool {
    if target.path() == ui.path() {
        return true;
    }
    let path = target.path().trim_end_matches('/');
    let parts: Vec<_> = path.split('/').skip(1).collect();
    if parts.iter().any(|part| part.is_empty()) {
        return false;
    }
    match parts.as_slice() {
        ["home"] | ["home", _] | ["home", "settings" | "about", _] => true,
        ["session", _] => true,
        ["session", _, "3dview" | "2dview" | "script" | "live-charts" | "analyze", rest @ ..] => {
            matches!(rest, [] | ["nodes", _] | ["objects", _, ..] | ["airbox", ..])
        }
        ["instance", port] => port.parse::<u16>().is_ok_and(|value| value > 0),
        ["analyze", id] => id.strip_prefix("analyze-").is_some_and(|suffix| {
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }),
        ["model-preview", id] => id.strip_prefix("preview-").is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        }),
        _ => false,
    }
}

pub(crate) fn is_workspace_navigation(ui: &Url, target: &Url) -> bool {
    if target.origin() != ui.origin()
        || !is_workspace_path(ui, target)
        || !target.username().is_empty()
        || target.password().is_some()
    {
        return false;
    }
    let mut pins = target
        .query_pairs()
        .filter(|(name, _)| name == "fullmag_api_instance");
    let Some((_, pin)) = pins.next() else {
        return false;
    };
    pins.next().is_none()
        && ui
            .query_pairs()
            .any(|(name, value)| name == "fullmag_api_instance" && value == pin)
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
        // A script has its own verified API and can only handle its own frame.
        // Its ACL never grants access to main's workspace or bridge commands.
        if script_window_command(invoke.message.command(), view.label(), |id| {
            view.try_state::<ScriptRunHost>()
                .is_some_and(|host| host.has_active_run(id))
        }) {
            return handler(invoke);
        }
        let live = view.label() == "main"
            && view
                .try_state::<Mutex<Option<ApiSidecar>>>()
                .is_some_and(|state| {
                    state
                        .lock()
                        .is_ok_and(|mut api| api.as_mut().is_some_and(ApiSidecar::is_running))
                });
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

    #[test]
    fn only_the_pinned_webview_has_access() {
        let ui = Url::parse("http://127.0.0.1:8083/workspace/?fullmag_api_instance=abc").unwrap();
        let CapabilityFile::Capability(acl) = workspace_capability(&ui).build() else {
            panic!("expected a single desktop capability");
        };
        assert!(!acl.local);
        assert!(acl.windows.is_empty());
        assert_eq!(acl.webviews, ["main"]);
        assert_eq!(acl.remote.unwrap().urls, ["http://127.0.0.1:8083"]);
        assert!(is_workspace_navigation(&ui, &ui));
        let tab = ui
            .join("?tab=settings&fullmag_api_instance=abc#settings")
            .unwrap();
        assert!(is_workspace_navigation(&ui, &tab));
        for address in [
            "/home?fullmag_api_instance=abc",
            "/home/docs?page=guide.html&fullmag_api_instance=abc",
            "/session/rings?fullmag_api_instance=abc",
            "/session/rings?port=8090&fullmag_api_instance=abc",
            "/analyze/analyze-1?fullmag_api_instance=abc",
            "/model-preview/preview-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa?fullmag_api_instance=abc",
            "/session/123~rings/3dview/objects/disk/material?tab=x&fullmag_api_instance=abc",
            "/home/settings/resources?fullmag_api_instance=abc",
            "/instance/8090?fullmag_api_instance=abc",
        ] {
            assert!(
                is_workspace_navigation(&ui, &ui.join(address).unwrap()),
                "{address}"
            );
        }
        for other in [
            "http://127.0.0.1:8084/workspace/?fullmag_api_instance=abc",
            "http://localhost:8083/workspace/?fullmag_api_instance=abc",
            "http://user@127.0.0.1:8083/workspace/?fullmag_api_instance=abc",
            "/file.html?fullmag_api_instance=abc",
            "/workspace/",
            "http://127.0.0.1:8084/session/rings?fullmag_api_instance=abc",
            "http://localhost:8083/session/rings?fullmag_api_instance=abc",
            "http://user@127.0.0.1:8083/session/rings?fullmag_api_instance=abc",
            "/session/rings",
            "/session/rings?fullmag_api_instance=other",
            "/session/rings?fullmag_api_instance=abc&fullmag_api_instance=abc",
            "/sessions/rings?fullmag_api_instance=abc",
            "/session/rings/missing?fullmag_api_instance=abc",
            "/instance/0?fullmag_api_instance=abc",
            "/model-preview/../api?fullmag_api_instance=abc",
            "/model-preview/preview-1?fullmag_api_instance=abc",
            "/home/settings/resources/extra?fullmag_api_instance=abc",
            "/session/../v2/sessions?fullmag_api_instance=abc",
            "/v2/session/rings?fullmag_api_instance=abc",
            "?fullmag_api_instance=other",
            "?fullmag_api_instance=abc&fullmag_api_instance=abc",
        ] {
            assert!(
                !is_workspace_navigation(&ui, &ui.join(other).unwrap()),
                "{other}"
            );
        }
    }
}
