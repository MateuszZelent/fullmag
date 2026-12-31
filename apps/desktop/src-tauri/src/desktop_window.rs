// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tauri::ipc::CapabilityBuilder;
use tauri::webview::Color;
use tauri::{AppHandle, Manager, Runtime, WebviewWindow, WebviewWindowBuilder};
use url::Url;

pub(crate) const APP_DARK_BG: Color = Color(13, 13, 22, 255);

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

    fn is_attached(&self, label: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(label)
            == Some(&true)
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

// AppHandle::primary_monitor reads the GDK work area synchronously, including
// when invoked by the script supervisor on a worker thread. Keep that entire
// read on GTK's thread. Tauri also runs the task inline during main setup.
#[cfg(target_os = "linux")]
fn main_thread_size(
    dispatch: impl FnOnce(Box<dyn FnOnce() + Send>) -> tauri::Result<()>,
    measure: impl FnOnce() -> (f64, f64) + Send + 'static,
) -> tauri::Result<(f64, f64)> {
    let (send, receive) = std::sync::mpsc::channel();
    dispatch(Box::new(move || {
        let _ = send.send(measure());
    }))?;
    Ok(receive
        .recv_timeout(Duration::from_secs(5))
        .map_err(std::io::Error::other)?)
}

fn initial_size<R: Runtime>(app: &AppHandle<R>) -> (f64, f64) {
    app.primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| {
            let size = monitor
                .work_area()
                .size
                .to_logical::<f64>(monitor.scale_factor());
            restored_size(size.width, size.height)
        })
        .unwrap_or((1200.0, 760.0))
}

pub(crate) fn arm_watchdog<R: Runtime>(app: &AppHandle<R>, label: &str) {
    if app.state::<Frames>().is_attached(label) {
        return;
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
}

pub(crate) fn reveal_owned_window<R: Runtime>(
    app: &AppHandle<R>,
    label: &str,
) -> Result<(), String> {
    let window = app
        .get_webview_window(label)
        .ok_or_else(|| format!("Window {label} is unavailable"))?;
    // Keep the GTK decoration order invariant: the window was built `visible(false)`
    // with `decorations(false)`, so maximizing before `show()` prevents X11 from
    // reserving space for a title bar.
    let _ = window.maximize();
    window.show().map_err(|error| error.to_string())?;
    let _ = window.set_focus();
    arm_watchdog(app, label);
    Ok(())
}

pub(crate) fn build<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    app: &AppHandle<R>,
    owned_label: Option<&str>,
) -> tauri::Result<WebviewWindow<R>> {
    build_with_options(builder, app, owned_label, false)
}

pub(crate) fn build_hidden<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    app: &AppHandle<R>,
    owned_label: Option<&str>,
) -> tauri::Result<WebviewWindow<R>> {
    build_with_options(builder, app, owned_label, true)
}

fn build_with_options<'a, R: Runtime, M: Manager<R>>(
    builder: WebviewWindowBuilder<'a, R, M>,
    app: &AppHandle<R>,
    owned_label: Option<&str>,
    defer_show: bool,
) -> tauri::Result<WebviewWindow<R>> {
    #[cfg(target_os = "linux")]
    let (width, height) = {
        let owner = app.clone();
        main_thread_size(
            |task| app.run_on_main_thread(task),
            move || initial_size(&owner),
        )?
    };
    #[cfg(not(target_os = "linux"))]
    let (width, height) = initial_size(app);
    let builder = builder
        .inner_size(width, height)
        .min_inner_size(width.min(800.0), height.min(600.0))
        .background_color(APP_DARK_BG)
        .center();
    let Some(label) = owned_label else {
        let builder = if defer_show {
            builder.visible(false)
        } else {
            builder
        };
        return builder.build();
    };
    let frames = app.state::<Frames>();
    frames.start(label);
    let builder = if defer_show {
        builder.visible(false)
    } else {
        // Tao on GTK maps visible windows before setting their decorations.
        // Delay the first map until the frame is configured so X11 doesn't
        // reserve space for a title bar when maximizing.
        #[cfg(target_os = "linux")]
        {
            builder.visible(false)
        }
        #[cfg(not(target_os = "linux"))]
        {
            builder.maximized(true)
        }
    };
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
    if !defer_show {
        #[cfg(target_os = "linux")]
        if let Err(error) = window.maximize().and_then(|_| window.show()) {
            frames.forget(label);
            let _ = window.destroy();
            return Err(error);
        }
        arm_watchdog(app, label);
    }
    Ok(window)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Action {
    Attach,
    Status,
    StartDragging,
    ToggleMaximize,
    Minimize,
    Close,
    #[serde(rename = "startup_stage", alias = "startup-stage")]
    StartupStage,
    Reveal,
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
    stage: Option<String>,
    progress: Option<u8>,
    label: Option<String>,
) -> Result<Option<WindowState>, String> {
    apply(
        &window,
        action,
        stage.as_deref(),
        progress,
        label.as_deref(),
    )
    .map_err(|error| error.to_string())
}

fn apply(
    window: &WebviewWindow,
    action: Action,
    stage: Option<&str>,
    progress: Option<u8>,
    label: Option<&str>,
) -> tauri::Result<Option<WindowState>> {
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
        Action::StartupStage => {
            if window.label() == "main" {
                if let Some(controller) = window.try_state::<crate::splash::SplashController>() {
                    controller.report_frontend_stage(window.app_handle(), stage, progress, label);
                }
            }
        }
        Action::Reveal => {
            if window.label() == "main" {
                if let Some(controller) = window.try_state::<crate::splash::SplashController>() {
                    controller.reveal_main(window.app_handle());
                }
            }
        }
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
            "startup_stage",
            "startup-stage",
            "reveal",
        ] {
            assert!(
                serde_json::from_value::<Action>(serde_json::json!(name)).is_ok(),
                "expected action {name} to parse"
            );
        }
        assert_eq!(
            serde_json::from_value::<Action>(serde_json::json!("startup_stage")).unwrap(),
            Action::StartupStage
        );
        assert_eq!(
            serde_json::from_value::<Action>(serde_json::json!("startup-stage")).unwrap(),
            Action::StartupStage
        );
        assert_eq!(
            serde_json::from_value::<Action>(serde_json::json!("reveal")).unwrap(),
            Action::Reveal
        );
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
        assert!(!frames.is_attached("main"));
        assert!(!frames.attach("external"));
        assert!(frames.attach("main"));
        assert!(frames.is_attached("main"));
        assert!(!frames.timed_out("main"));
        assert!(frames.attach("main"));
        assert!(frames.timed_out("script-run-512"));
        assert!(!frames.attach("script-run-512"));
        assert!(!frames.timed_out("script-run-512"));
        frames.forget("main");
        assert!(!frames.is_attached("main"));
        assert!(!frames.attach("main"));
        frames.start("closed-while-loading");
        frames.forget("closed-while-loading");
        assert!(!frames.timed_out("closed-while-loading"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn script_window_reads_the_work_area_on_the_ui_thread() {
        let ui_thread = std::thread::current().id();
        let (queue, tasks) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            main_thread_size(
                |task| {
                    queue.send(task).unwrap();
                    Ok(())
                },
                move || {
                    assert_eq!(std::thread::current().id(), ui_thread);
                    (1234.0, 789.0)
                },
            )
            .unwrap()
        });
        let task = tasks.recv_timeout(Duration::from_secs(5)).unwrap();
        task();
        assert_eq!(worker.join().unwrap(), (1234.0, 789.0));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn startup_can_measure_inline_and_dropped_tasks_never_read_from_the_worker() {
        let size = main_thread_size(
            |task| {
                task();
                Ok(())
            },
            || (950.0, 700.0),
        )
        .unwrap();
        assert_eq!(size, (950.0, 700.0));

        let dropped = main_thread_size(|_| Ok(()), || panic!("task was not dispatched"));
        assert!(dropped.is_err());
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
