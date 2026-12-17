// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

use serde::{Deserialize, Serialize};
use tauri::ipc::CapabilityBuilder;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow, WebviewWindowBuilder};
use url::Url;

pub(crate) fn capability(label: &str, ui: &Url) -> CapabilityBuilder {
    CapabilityBuilder::new(format!("window-controls-{label}"))
        .local(false)
        .webview(label)
        .remote(ui.origin().ascii_serialization())
        .permission("allow-own-window")
}

fn restored_size(width: f64, height: f64) -> (f64, f64) {
    (
        (width * 0.88).clamp(800.0, 1400.0).min(width),
        (height * 0.88).clamp(600.0, 900.0).min(height),
    )
}

/// A maximized window respects the OS work area, including the taskbar.
/// Keep native decorations until a compatible renderer attaches its controls.
pub(crate) fn configure<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    app: &AppHandle<R>,
    owned: bool,
) -> WebviewWindowBuilder<'a, R, M> {
    let (width, height) = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| {
            let size = monitor
                .work_area()
                .size
                .to_logical::<f64>(monitor.scale_factor());
            restored_size(size.width, size.height)
        })
        .unwrap_or((1200.0, 760.0));
    builder
        .inner_size(width, height)
        .min_inner_size(width.min(800.0), height.min(600.0))
        .center()
        .maximized(owned)
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Action {
    Attach,
    Status,
    StartDragging,
    ToggleMaximize,
    Minimize,
    Close,
}

#[derive(Serialize)]
pub(crate) struct WindowState {
    maximized: bool,
}

// Tauri supplies the calling webview. No action accepts a target window label.
#[tauri::command]
pub(crate) async fn desktop_window(
    window: WebviewWindow,
    action: Action,
) -> Result<Option<WindowState>, String> {
    apply(&window, action).map_err(|error| error.to_string())
}

fn apply(window: &WebviewWindow, action: Action) -> tauri::Result<Option<WindowState>> {
    match action {
        Action::Attach => {
            let maximized = window.is_maximized()?;
            if window.is_decorated()? {
                window.set_decorations(false)?;
            }
            return Ok(Some(WindowState { maximized }));
        }
        Action::Status => {
            return Ok(Some(WindowState {
                maximized: window.is_maximized()?,
            }));
        }
        Action::ToggleMaximize => {
            let maximized = !window.is_maximized()?;
            if maximized {
                window.maximize()?;
            } else {
                window.unmaximize()?;
            }
            // The window manager may deliver the actual resize asynchronously.
            return Ok(Some(WindowState { maximized }));
        }
        Action::StartDragging => window.start_dragging()?,
        Action::Minimize => window.minimize()?,
        // The script supervisor can veto CloseRequested until the user confirms.
        Action::Close => window.close()?,
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::RuntimeCapability;
    use tauri::utils::acl::capability::CapabilityFile;

    #[test]
    fn permission_is_for_one_webview_and_one_loopback_origin() {
        let ui = Url::parse("http://127.0.0.1:8137/workspace/?fullmag_api_instance=abc").unwrap();
        for label in ["main", "script-run-512"] {
            let CapabilityFile::Capability(acl) = capability(label, &ui).build() else {
                panic!("expected a single window capability");
            };
            assert!(acl.windows.is_empty());
            assert!(!acl.local);
            assert_eq!(acl.webviews, [label]);
            assert_eq!(acl.remote.unwrap().urls, ["http://127.0.0.1:8137"]);
            assert_eq!(
                serde_json::to_value(acl.permissions).unwrap(),
                serde_json::json!(["allow-own-window"])
            );
        }
    }

    #[test]
    fn only_a_fixed_window_action_can_cross_the_bridge() {
        for name in [
            "attach",
            "status",
            "start-dragging",
            "toggle-maximize",
            "minimize",
            "close",
        ] {
            assert!(serde_json::from_value::<Action>(serde_json::json!(name)).is_ok());
        }
        for other in ["destroy", "eval", "set-url", "fullscreen", "open", "exit"] {
            assert!(serde_json::from_value::<Action>(serde_json::json!(other)).is_err());
        }
        assert!(serde_json::from_value::<Action>(serde_json::json!({
            "close": { "label": "main" }
        }))
        .is_err());
    }

    #[test]
    fn restore_keeps_a_margin_on_small_or_scaled_displays() {
        assert_eq!(restored_size(2560.0, 1440.0), (1400.0, 900.0));
        let (width, height) = restored_size(1366.0, 728.0);
        assert!((800.0..1366.0).contains(&width));
        assert!((600.0..728.0).contains(&height));
        assert_eq!(restored_size(780.0, 560.0), (780.0, 560.0));
    }
}
