// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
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

// A slow or incompatible renderer must not leave the user with no way to
// close the window. Only one of the first attach and the timeout can win.
#[derive(Default)]
pub(crate) struct Frames(Mutex<HashMap<String, bool>>);

impl Frames {
    fn start(&self, label: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(label.to_owned(), false);
    }

    fn attach(&self, label: &str) -> bool {
        let mut frames = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(ready) = frames.get_mut(label) else {
            return false;
        };
        *ready = true;
        true
    }

    fn timed_out(&self, label: &str) -> bool {
        let mut frames = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if frames.get(label) == Some(&false) {
            frames.remove(label);
            return true;
        }
        false
    }

    fn forget(&self, label: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(label);
    }
}

pub(crate) fn build<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    app: &AppHandle<R>,
    owned_label: Option<&str>,
) -> tauri::Result<WebviewWindow<R>> {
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
    let builder = builder
        .inner_size(width, height)
        .min_inner_size(width.min(800.0), height.min(600.0))
        .center();
    let Some(label) = owned_label else {
        return builder.build();
    };
    let frames = app.state::<Frames>();
    frames.start(label);
    // Tao on GTK maps visible windows before setting their decorations.
    // Delay the first map until the frame is configured so X11 doesn't
    // reserve space for a title bar when maximizing.
    #[cfg(target_os = "linux")]
    let builder = builder.visible(false);
    #[cfg(not(target_os = "linux"))]
    let builder = builder.maximized(true);
    let window = builder
        .decorations(false)
        .build()
        .inspect_err(|_| frames.forget(label))?;
    let owner = app.clone();
    let key = label.to_owned();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            owner.state::<Frames>().forget(&key);
        }
    });
    #[cfg(target_os = "linux")]
    if let Err(error) = window.maximize().and_then(|_| window.show()) {
        frames.forget(label);
        let _ = window.destroy();
        return Err(error);
    }
    let owner = app.clone();
    let key = label.to_owned();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(15)).await;
        if owner.state::<Frames>().timed_out(&key) {
            if let Some(window) = owner.get_webview_window(&key) {
                let _ = window.set_decorations(true);
            }
        }
    });
    Ok(window)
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
            let attached = window.state::<Frames>().attach(window.label());
            return Ok(attached.then_some(WindowState { maximized }));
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
    fn current_renderers_keep_controls_across_remounts_and_slow_ones_keep_the_system_frame() {
        let frames = Frames::default();
        frames.start("main");
        frames.start("script-run-512");
        assert!(!frames.attach("external"));
        assert!(frames.attach("main"));
        assert!(!frames.timed_out("main"));
        assert!(frames.attach("main"));
        assert!(frames.timed_out("script-run-512"));
        assert!(!frames.attach("script-run-512"));
        assert!(!frames.timed_out("script-run-512"));
        frames.forget("main");
        assert!(!frames.attach("main"));
        frames.start("closed-while-loading");
        frames.forget("closed-while-loading");
        assert!(!frames.timed_out("closed-while-loading"));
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
