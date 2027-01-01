// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

//! Photoshop-style frameless startup splash controller and async sidecar boot orchestration.
//!
//! The `"splash"` window loads bundled local assets (`WebviewUrl::App("splash.html")`)
//! immediately on startup while `fullmag-api` boots asynchronously off the UI thread.
//! Once the hidden `"main"` window has mounted Control Room (or a safety timeout elapses),
//! `"main"` is maximized, shown, and focused before `"splash"` fades out and closes.

use crate::api_sidecar::{ApiSidecar, SidecarBootEvent, SidecarHost};
use crate::commands::{
    AppConfig, AppConfigState, LocalComputeOperatorCapability, LocalWindowBridgeRegistry,
};
use crate::{desktop_acl, desktop_updates, desktop_window};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tauri::webview::Color;
use tauri::{
    AppHandle, Emitter, Manager, Runtime, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

pub(crate) const SPLASH_WINDOW_LABEL: &str = "splash";
pub(crate) const SPLASH_WINDOW_TITLE: &str = "Fullmag Startup";
pub(crate) const STARTUP_STATE_EVENT: &str = "desktop-startup:state";

pub(crate) const TRANSPARENT_SIZE: (f64, f64) = (700.0, 460.0);
pub(crate) const OPAQUE_SIZE: (f64, f64) = (592.0, 362.0);
const SPLASH_SHOW_FALLBACK_MS: u64 = 250;
const SPLASH_CLOSE_FALLBACK_MS: u64 = 450;
const DEFAULT_REVEAL_TIMEOUT_MS: u64 = 8_000;
const DEFAULT_PREVIEW_DURATION_MS: u64 = 3_200;
const MAX_STAGE_LABEL_CHARS: usize = 160;

pub(crate) const SPLASH_OPAQUE_INIT_SCRIPT: &str = r#"window.__FULLMAG_SPLASH_OPAQUE__ = true;
(function(){
  var mark = function(){
    if (document.documentElement) {
      document.documentElement.dataset.opaqueWindow = "";
    }
  };
  mark();
  if (!document.documentElement) {
    document.addEventListener("DOMContentLoaded", mark, { once: true });
  }
})();"#;

pub(crate) const MAIN_DESKTOP_SPLASH_INIT_SCRIPT: &str = r#"window.__FULLMAG_DESKTOP_SPLASH__ = true;
(function(){
  var mark = function(){
    if (document.documentElement) {
      document.documentElement.dataset.fullmagDesktopSplash = "";
    }
  };
  mark();
  if (!document.documentElement) {
    document.addEventListener("DOMContentLoaded", mark, { once: true });
  }
})();"#;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SplashVisualConfig {
    pub transparent: bool,
    pub opaque: bool,
    pub width: f64,
    pub height: f64,
    pub background: Color,
}

impl SplashVisualConfig {
    pub(crate) fn transparent_floating() -> Self {
        Self {
            transparent: true,
            opaque: false,
            width: TRANSPARENT_SIZE.0,
            height: TRANSPARENT_SIZE.1,
            background: Color(0, 0, 0, 0),
        }
    }

    pub(crate) fn opaque_card() -> Self {
        Self {
            transparent: false,
            opaque: true,
            width: OPAQUE_SIZE.0,
            height: OPAQUE_SIZE.1,
            background: desktop_window::APP_DARK_BG,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostPlatform {
    Windows,
    Linux,
    Other,
}

pub(crate) fn parse_transparent_override(raw: Option<&str>) -> Option<bool> {
    let trimmed = raw?.trim();
    if trimmed.eq_ignore_ascii_case("1") || trimmed.eq_ignore_ascii_case("true") {
        Some(true)
    } else if trimmed.eq_ignore_ascii_case("0") || trimmed.eq_ignore_ascii_case("false") {
        Some(false)
    } else {
        None
    }
}

pub(crate) fn resolve_visual_config(
    platform: HostPlatform,
    transparent_override: Option<bool>,
    linux_composited: bool,
    is_wslg: bool,
    linux_wayland: bool,
) -> SplashVisualConfig {
    let use_transparent = match transparent_override {
        Some(forced) => forced,
        None => match platform {
            HostPlatform::Windows => true,
            // Native Wayland on WSLg submits 32-bit ARGB8888 surfaces directly to
            // Weston without XWayland's 32px XWM frame/shadow wrapper, whereas
            // non-composited headless CI (Xvfb + Fluxbox) and WSLg X11 fall back
            // to the opaque card unless explicitly overridden.
            HostPlatform::Linux => linux_composited && (!is_wslg || linux_wayland),
            HostPlatform::Other => false,
        },
    };
    if use_transparent {
        SplashVisualConfig::transparent_floating()
    } else {
        SplashVisualConfig::opaque_card()
    }
}

#[cfg(target_os = "linux")]
fn is_linux_screen_composited() -> bool {
    extern "C" {
        fn gdk_screen_get_default() -> *mut std::ffi::c_void;
        fn gdk_screen_is_composited(screen: *mut std::ffi::c_void) -> i32;
    }
    // SAFETY: Tauri's GTK backend initializes GDK before `.setup()` runs.
    // `gdk_screen_get_default()` returns NULL if no display is available.
    unsafe {
        let screen = gdk_screen_get_default();
        !screen.is_null() && gdk_screen_is_composited(screen) != 0
    }
}

#[cfg(not(target_os = "linux"))]
fn is_linux_screen_composited() -> bool {
    false
}

#[cfg(target_os = "linux")]
fn is_linux_wayland_display() -> bool {
    extern "C" {
        fn gdk_display_get_default() -> *mut std::ffi::c_void;
        fn g_type_name_from_instance(instance: *mut std::ffi::c_void) -> *const std::ffi::c_char;
    }
    // SAFETY: Tauri's GTK backend initializes GDK before `.setup()` runs.
    // `gdk_display_get_default()` returns NULL if no display is available, and
    // `g_type_name_from_instance` returns a static NUL-terminated type name for
    // any valid GTypeInstance (such as `GdkWaylandDisplay` or `GdkX11Display`).
    unsafe {
        let display = gdk_display_get_default();
        if display.is_null() {
            return false;
        }
        let name = g_type_name_from_instance(display);
        if name.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(name).to_str() == Ok("GdkWaylandDisplay")
    }
}

#[cfg(not(target_os = "linux"))]
fn is_linux_wayland_display() -> bool {
    false
}

fn detect_is_wslg() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some() || Path::new("/mnt/wslg").exists()
}

pub(crate) fn detect_visual_config() -> SplashVisualConfig {
    let platform = if cfg!(target_os = "windows") {
        HostPlatform::Windows
    } else if cfg!(target_os = "linux") {
        HostPlatform::Linux
    } else {
        HostPlatform::Other
    };
    let env_override = std::env::var("FULLMAG_SPLASH_TRANSPARENT").ok();
    let forced = parse_transparent_override(env_override.as_deref());
    let (linux_composited, is_wslg, linux_wayland) =
        if platform == HostPlatform::Linux && forced.is_none() {
            (
                is_linux_screen_composited(),
                detect_is_wslg(),
                is_linux_wayland_display(),
            )
        } else {
            (false, false, false)
        };
    resolve_visual_config(platform, forced, linux_composited, is_wslg, linux_wayland)
}

pub(crate) fn preview_mode_enabled() -> bool {
    std::env::var("FULLMAG_DESKTOP_SPLASH_PREVIEW")
        .ok()
        .as_deref()
        .and_then(|value| parse_transparent_override(Some(value)))
        .unwrap_or(false)
}

pub(crate) fn preview_duration_ms() -> u64 {
    parse_bounded_ms(
        std::env::var("FULLMAG_SPLASH_PREVIEW_MS").ok().as_deref(),
        DEFAULT_PREVIEW_DURATION_MS,
        300,
        30_000,
    )
}

pub(crate) fn reveal_timeout_ms() -> u64 {
    parse_bounded_ms(
        std::env::var("FULLMAG_SPLASH_REVEAL_TIMEOUT_MS")
            .ok()
            .as_deref(),
        DEFAULT_REVEAL_TIMEOUT_MS,
        1_000,
        30_000,
    )
}

fn parse_bounded_ms(raw: Option<&str>, default_ms: u64, min_ms: u64, max_ms: u64) -> u64 {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map(|ms| ms.clamp(min_ms, max_ms))
        .unwrap_or(default_ms)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartupState {
    pub stage: String,
    pub progress: Option<u8>,
    pub label: String,
    pub detail: Option<String>,
    pub version: String,
    pub opaque: bool,
    pub log_path: Option<String>,
}

impl StartupState {
    fn initial(version: String, opaque: bool) -> Self {
        Self {
            stage: "starting-api".to_string(),
            progress: None,
            label: "Starting local engine…".to_string(),
            detail: None,
            version,
            opaque,
            log_path: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SplashMode {
    Standalone,
    Preview,
}

#[derive(Debug)]
struct SplashInner {
    mode: SplashMode,
    launch_intent: String,
    state: StartupState,
    tracked_log_path: Option<PathBuf>,
    painted: bool,
    boot_in_progress: bool,
    boot_generation: u64,
    main_created: bool,
    reveal_pending: bool,
    revealed: bool,
    splash_closed: bool,
}

impl SplashInner {
    fn new(mode: SplashMode, launch_intent: String, version: String, opaque: bool) -> Self {
        Self {
            mode,
            launch_intent,
            state: StartupState::initial(version, opaque),
            tracked_log_path: None,
            painted: false,
            boot_in_progress: mode == SplashMode::Standalone,
            boot_generation: 1,
            main_created: false,
            reveal_pending: false,
            revealed: false,
            splash_closed: false,
        }
    }

    fn set_stage(&mut self, stage: &str, progress: Option<u8>, label: impl Into<String>) -> bool {
        if self.revealed && stage != "completing" {
            return false;
        }
        self.state.stage = stage.to_string();
        self.state.progress = progress.map(|value| value.min(100));
        self.state.label = label.into();
        if stage != "failed" {
            self.state.detail = None;
        }
        true
    }

    fn set_log_path(&mut self, path: PathBuf) {
        self.state.log_path = Some(path.display().to_string());
        self.tracked_log_path = Some(path);
    }

    fn mark_failed(&mut self, detail: String) -> StartupState {
        self.boot_in_progress = false;
        self.state.stage = "failed".to_string();
        self.state.progress = None;
        self.state.label = "Could not start local Fullmag engine".to_string();
        self.state.detail = Some(detail);
        self.state.clone()
    }

    fn try_begin_retry(&mut self) -> Option<(u64, String, StartupState)> {
        if self.mode != SplashMode::Standalone
            || self.state.stage != "failed"
            || self.boot_in_progress
            || self.revealed
            || self.main_created
        {
            return None;
        }
        self.boot_in_progress = true;
        self.boot_generation = self.boot_generation.saturating_add(1);
        self.state.stage = "starting-api".to_string();
        self.state.progress = None;
        self.state.label = "Starting local engine…".to_string();
        self.state.detail = None;
        Some((
            self.boot_generation,
            self.launch_intent.clone(),
            self.state.clone(),
        ))
    }

    fn apply_frontend_stage(
        &mut self,
        stage: Option<&str>,
        progress: Option<u8>,
        label: Option<&str>,
    ) -> Option<StartupState> {
        if self.revealed || self.reveal_pending || self.state.stage == "failed" {
            return None;
        }
        let next_stage = match stage.map(str::trim) {
            Some("loading-ui") => "loading-ui",
            Some("mounting-ui") | None | Some("") => "mounting-ui",
            Some(_) => return None,
        };
        let next_progress = progress.map(|value| value.min(99)).or(self.state.progress);
        let next_label = label
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| {
                value
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(MAX_STAGE_LABEL_CHARS)
                    .collect::<String>()
            })
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                if next_stage == "loading-ui" {
                    "Loading Control Room…".to_string()
                } else {
                    "Mounting Control Room…".to_string()
                }
            });
        self.set_stage(next_stage, next_progress, next_label);
        Some(self.state.clone())
    }

    fn begin_reveal(&mut self, retry: bool) -> Option<bool> {
        if !self.main_created
            || self.revealed
            || self.reveal_pending
            || (self.state.stage == "failed") != retry
        {
            return None;
        }
        self.reveal_pending = true;
        self.set_stage("mounting-ui", Some(99), "Opening Control Room…");
        Some(self.mode == SplashMode::Standalone)
    }

    fn finish_reveal(&mut self, result: Result<(), String>) -> StartupState {
        self.reveal_pending = false;
        match result {
            Ok(()) => {
                self.revealed = true;
                self.set_stage("completing", Some(100), "Opening Control Room…");
            }
            Err(error) => {
                self.set_stage("failed", None, "Could not open Control Room");
                self.state.detail = Some(error);
            }
        }
        self.state.clone()
    }

    fn mark_painted(&mut self) -> (bool, StartupState) {
        let should_show = !self.painted && !self.revealed && !self.splash_closed;
        self.painted = true;
        (should_show, self.state.clone())
    }

    fn should_show_on_fallback(&self) -> bool {
        !self.painted && !self.revealed && !self.splash_closed
    }

    fn mark_splash_closed(&mut self) -> bool {
        if !self.revealed || self.splash_closed {
            return false;
        }
        self.splash_closed = true;
        true
    }
}

#[derive(Clone)]
pub(crate) struct SplashController {
    inner: Arc<Mutex<SplashInner>>,
}

impl SplashController {
    pub(crate) fn new(mode: SplashMode, launch_intent: String, opaque: bool) -> Self {
        Self::with_version(
            mode,
            launch_intent,
            desktop_updates::version().to_string(),
            opaque,
        )
    }

    fn with_version(
        mode: SplashMode,
        launch_intent: String,
        version: String,
        opaque: bool,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(SplashInner::new(
                mode,
                launch_intent,
                version,
                opaque,
            ))),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SplashInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn snapshot(&self) -> StartupState {
        self.lock().state.clone()
    }

    pub(crate) fn is_revealed(&self) -> bool {
        self.lock().revealed
    }

    pub(crate) fn tracked_log_path(&self) -> Option<PathBuf> {
        self.lock().tracked_log_path.clone()
    }

    fn emit_state<R: Runtime>(&self, app: &AppHandle<R>, state: &StartupState) {
        let _ = app.emit_to(SPLASH_WINDOW_LABEL, STARTUP_STATE_EVENT, state);
    }

    pub(crate) fn update_stage<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        stage: &str,
        progress: Option<u8>,
        label: impl Into<String>,
    ) {
        let state = {
            let mut inner = self.lock();
            if !inner.set_stage(stage, progress, label) {
                return;
            }
            inner.state.clone()
        };
        self.emit_state(app, &state);
    }

    pub(crate) fn record_log_path(&self, path: PathBuf) {
        self.lock().set_log_path(path);
    }

    pub(crate) fn report_frontend_stage<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        stage: Option<&str>,
        progress: Option<u8>,
        label: Option<&str>,
    ) {
        let next = self.lock().apply_frontend_stage(stage, progress, label);
        if let Some(state) = next {
            self.emit_state(app, &state);
        }
    }

    pub(crate) fn mark_main_created(&self) {
        let mut inner = self.lock();
        inner.main_created = true;
        inner.boot_in_progress = false;
    }

    pub(crate) fn fail_boot<R: Runtime>(&self, app: &AppHandle<R>, detail: String) {
        let state = self.lock().mark_failed(detail);
        self.emit_state(app, &state);
        show_splash_window(app);
    }

    pub(crate) fn reveal_main<R: Runtime>(&self, app: &AppHandle<R>) {
        self.request_reveal(app, false);
    }

    fn request_reveal<R: Runtime>(&self, app: &AppHandle<R>, retry: bool) {
        let Some(maximize_owned) = self.lock().begin_reveal(retry) else {
            return;
        };
        let app_for_main = app.clone();
        let controller = self.clone();
        let dispatched = app.run_on_main_thread(move || {
            let result = if maximize_owned {
                desktop_window::reveal_owned_window(&app_for_main, "main")
            } else if let Some(window) = app_for_main.get_webview_window("main") {
                window.show().map_err(|error| error.to_string()).map(|()| {
                    let _ = window.set_focus();
                })
            } else {
                Err("Control Room window is unavailable".to_string())
            };
            let shown = result.is_ok();
            let state = controller.lock().finish_reveal(result);
            controller.emit_state(&app_for_main, &state);
            if shown {
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(SPLASH_CLOSE_FALLBACK_MS)).await;
                    controller.close_splash(&app_for_main);
                });
            } else {
                show_splash_window(&app_for_main);
            }
        });
        if let Err(error) = dispatched {
            let state = self.lock().finish_reveal(Err(error.to_string()));
            self.emit_state(app, &state);
        }
    }

    pub(crate) fn close_splash<R: Runtime>(&self, app: &AppHandle<R>) {
        let app_handle = app.clone();
        let controller = self.clone();
        let _ = app.run_on_main_thread(move || {
            if !controller.lock().mark_splash_closed() {
                return;
            }
            if let Some(splash) = app_handle.get_webview_window(SPLASH_WINDOW_LABEL) {
                if splash.close().is_err() {
                    // Let the fallback timer retry a failed close request.
                    controller.lock().splash_closed = false;
                    return;
                }
            }
            if let Some(main_win) = app_handle.get_webview_window("main") {
                let _ = main_win.set_focus();
            }
        });
    }
}

fn show_splash_window<R: Runtime>(app: &AppHandle<R>) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(splash) = app_handle.get_webview_window(SPLASH_WINDOW_LABEL) {
            let _ = splash.show();
        }
    });
}

pub(crate) fn create_splash_window<R: Runtime>(
    app: &AppHandle<R>,
    controller: &SplashController,
    visual: SplashVisualConfig,
) -> tauri::Result<WebviewWindow<R>> {
    let mut builder = WebviewWindowBuilder::new(
        app,
        SPLASH_WINDOW_LABEL,
        WebviewUrl::App("splash.html".into()),
    )
    .title(SPLASH_WINDOW_TITLE)
    .inner_size(visual.width, visual.height)
    .decorations(false)
    .resizable(false)
    .center()
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(false)
    .transparent(visual.transparent)
    .background_color(visual.background)
    .visible(false)
    .on_navigation(desktop_acl::is_splash_origin);

    if visual.opaque {
        builder = builder.initialization_script(SPLASH_OPAQUE_INIT_SCRIPT);
    }

    let window = builder.build()?;

    let owner = app.clone();
    let ctrl = controller.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::Destroyed = event {
            // If the user closes the splash before the main window is revealed,
            // terminate any in-flight/live sidecar immediately and exit cleanly
            // rather than leaving a hidden process or orphaned API behind.
            if !ctrl.is_revealed() {
                owner.state::<SidecarHost>().shutdown();
                owner.exit(0);
            }
        }
    });

    // Guarantee the splash becomes visible quickly even if JS paint IPC is delayed.
    let fallback_app = app.clone();
    let fallback_ctrl = controller.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(SPLASH_SHOW_FALLBACK_MS)).await;
        if fallback_ctrl.lock().should_show_on_fallback() {
            show_splash_window(&fallback_app);
        }
    });

    Ok(window)
}

fn rollback_failed_boot<R: Runtime>(app: &AppHandle<R>) {
    app.state::<SidecarHost>().clear_failed_boot();
    app.state::<AppConfigState>().clear();
    app.state::<LocalComputeOperatorCapability>().clear();
    app.state::<LocalWindowBridgeRegistry>().remove("main");
}

pub(crate) fn spawn_standalone_boot(
    app: AppHandle,
    controller: SplashController,
    launch_intent: String,
) {
    let app_for_task = app.clone();
    let ctrl_for_task = controller.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let sidecar_host = app_for_task.state::<SidecarHost>().inner().clone();
        let result = ApiSidecar::start_with_host(&sidecar_host, |event| match event {
            SidecarBootEvent::StartingApi => {
                ctrl_for_task.update_stage(
                    &app_for_task,
                    "starting-api",
                    None,
                    "Starting local engine…",
                );
            }
            SidecarBootEvent::LogReady(path) => {
                ctrl_for_task.record_log_path(path);
            }
            SidecarBootEvent::HealthCheck => {
                ctrl_for_task.update_stage(
                    &app_for_task,
                    "health-check",
                    Some(25),
                    "Waiting for local API…",
                );
            }
            SidecarBootEvent::WindowBridge => {
                ctrl_for_task.update_stage(
                    &app_for_task,
                    "window-bridge",
                    Some(50),
                    "Securing local workspace bridge…",
                );
            }
        });

        if sidecar_host.is_shutting_down() {
            if let Ok(sidecar) = result {
                drop(sidecar);
            }
            return;
        }

        match result {
            Ok(mut sidecar) => {
                ctrl_for_task.update_stage(
                    &app_for_task,
                    "loading-ui",
                    Some(70),
                    "Loading Control Room…",
                );
                let base = sidecar.base_url();
                let ui_url = sidecar.ui_url();
                let operator_capability = sidecar.local_compute_operator_capability();
                let window_bridge_bootstrap = sidecar.window_bridge_bootstrap();

                let parsed_url: url::Url = match ui_url.parse() {
                    Ok(url) => url,
                    Err(error) => {
                        drop(sidecar);
                        rollback_failed_boot(&app_for_task);
                        ctrl_for_task
                            .fail_boot(&app_for_task, format!("Invalid local UI URL: {error}"));
                        return;
                    }
                };

                let initial_url: url::Url = if let Some(ref bootstrap) = window_bridge_bootstrap {
                    if let Err(error) = bootstrap.validate_for_url(parsed_url.as_str()) {
                        drop(sidecar);
                        rollback_failed_boot(&app_for_task);
                        ctrl_for_task.fail_boot(
                            &app_for_task,
                            format!("Local window bridge validation failed: {error}"),
                        );
                        return;
                    }
                    match "about:blank".parse() {
                        Ok(blank) => blank,
                        Err(error) => {
                            drop(sidecar);
                            rollback_failed_boot(&app_for_task);
                            ctrl_for_task.fail_boot(
                                &app_for_task,
                                format!("Failed to prepare blank bootstrap URL: {error}"),
                            );
                            return;
                        }
                    }
                } else {
                    parsed_url.clone()
                };

                if let Err(error) = app_for_task
                    .add_capability(desktop_acl::workspace_capability(&parsed_url))
                    .and_then(|_| {
                        app_for_task.add_capability(desktop_window::capability("main", &parsed_url))
                    })
                {
                    drop(sidecar);
                    rollback_failed_boot(&app_for_task);
                    ctrl_for_task.fail_boot(
                        &app_for_task,
                        format!("Failed to register desktop capabilities: {error}"),
                    );
                    return;
                }

                // Update interior-mutable host state and install live sidecar BEFORE
                // creating/navigating "main" so early IPC calls succeed immediately
                // and retries replace any previous attempt's values cleanly.
                app_for_task.state::<AppConfigState>().set(AppConfig {
                    api_base: base,
                    ui_url,
                    launch_intent,
                });
                app_for_task
                    .state::<LocalComputeOperatorCapability>()
                    .set(Some(operator_capability));
                if let Some(ref bootstrap) = window_bridge_bootstrap {
                    app_for_task
                        .state::<LocalWindowBridgeRegistry>()
                        .register("main", bootstrap.clone());
                } else {
                    app_for_task
                        .state::<LocalWindowBridgeRegistry>()
                        .remove("main");
                }

                sidecar.start_runtime_attach();
                if sidecar_host.install_live(sidecar).is_err() {
                    // Shutdown raced with boot completion; `install_live` already dropped sidecar.
                    return;
                }

                let app_for_ui = app_for_task.clone();
                let ctrl_for_ui = ctrl_for_task.clone();
                let dispatch = app_for_task.run_on_main_thread(move || {
                    if app_for_ui.state::<SidecarHost>().is_shutting_down() {
                        return;
                    }
                    let owned_ui = parsed_url.clone();
                    let allow_blank = window_bridge_bootstrap.is_some();
                    let navigation = move |target: &url::Url| {
                        (allow_blank && target.as_str() == "about:blank")
                            || desktop_acl::is_workspace_navigation(&owned_ui, target)
                    };
                    let builder = WebviewWindowBuilder::new(
                        &app_for_ui,
                        "main",
                        WebviewUrl::External(initial_url),
                    )
                    .on_navigation(navigation)
                    .initialization_script(MAIN_DESKTOP_SPLASH_INIT_SCRIPT)
                    .title("Fullmag");

                    let window =
                        match desktop_window::build_hidden(builder, &app_for_ui, Some("main")) {
                            Ok(window) => window,
                            Err(error) => {
                                rollback_failed_boot(&app_for_ui);
                                ctrl_for_ui.fail_boot(
                                    &app_for_ui,
                                    format!("Failed to create main window: {error}"),
                                );
                                return;
                            }
                        };

                    if let Some(bootstrap) = window_bridge_bootstrap {
                        let setup_res = bootstrap
                            .to_static_set_cookie_string()
                            .map_err(|error| error.to_string())
                            .and_then(|cookie_str| {
                                tauri::webview::Cookie::parse(cookie_str).map_err(|error| {
                                    format!("failed to parse window bridge static cookie: {error}")
                                })
                            })
                            .and_then(|cookie| window.set_cookie(cookie).map_err(|e| e.to_string()))
                            .and_then(|()| window.navigate(parsed_url).map_err(|e| e.to_string()));
                        if let Err(error) = setup_res {
                            let _ = window.destroy();
                            rollback_failed_boot(&app_for_ui);
                            ctrl_for_ui.fail_boot(
                                &app_for_ui,
                                format!(
                                    "Failed to initialize bridged Control Room session: {error}"
                                ),
                            );
                            return;
                        }
                    }

                    ctrl_for_ui.mark_main_created();

                    // Safety timeout so "main" is never trapped hidden if Control Room
                    // fails to emit `reveal` (and stays inside smoke_release_gui.py's budget).
                    let timeout_ms = reveal_timeout_ms();
                    let timeout_app = app_for_ui.clone();
                    let timeout_ctrl = ctrl_for_ui.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(timeout_ms)).await;
                        timeout_ctrl.reveal_main(&timeout_app);
                    });
                });

                if let Err(error) = dispatch {
                    rollback_failed_boot(&app_for_task);
                    ctrl_for_task.fail_boot(
                        &app_for_task,
                        format!("Failed to dispatch main window creation: {error}"),
                    );
                }
            }
            Err(error) => {
                rollback_failed_boot(&app_for_task);
                ctrl_for_task.fail_boot(&app_for_task, error);
            }
        }
    });
}

pub(crate) fn spawn_preview_timeline(app: AppHandle, controller: SplashController) {
    let total_ms = preview_duration_ms();
    tauri::async_runtime::spawn(async move {
        let step1 = (total_ms * 30) / 100;
        let step2 = (total_ms * 65) / 100;
        let rem = total_ms.saturating_sub(step2);

        tokio::time::sleep(Duration::from_millis(step1)).await;
        controller.update_stage(&app, "loading-ui", Some(55), "Loading Control Room…");

        tokio::time::sleep(Duration::from_millis(step2.saturating_sub(step1))).await;
        controller.update_stage(&app, "mounting-ui", Some(85), "Mounting Control Room…");

        tokio::time::sleep(Duration::from_millis(rem)).await;
        controller.reveal_main(&app);
    });
}

// ── Tauri splash IPC commands (local-only `"splash"` webview) ───────────

#[tauri::command]
pub(crate) fn desktop_splash_ready(
    window: WebviewWindow,
    controller: State<'_, SplashController>,
) -> Result<StartupState, String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_ready is restricted to the splash window".to_string());
    }
    let (should_show, snapshot) = controller.lock().mark_painted();
    if should_show {
        let _ = window.show();
    }
    Ok(snapshot)
}

#[tauri::command]
pub(crate) fn desktop_splash_retry(
    app: AppHandle,
    window: WebviewWindow,
    controller: State<'_, SplashController>,
) -> Result<StartupState, String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_retry is restricted to the splash window".to_string());
    }
    let retry = controller.lock().try_begin_retry();
    if let Some((_gen, launch_intent, state)) = retry {
        controller.emit_state(&app, &state);
        spawn_standalone_boot(app, controller.inner().clone(), launch_intent);
        return Ok(state);
    }
    // A window that failed to show still owns its already-running engine.
    controller.request_reveal(&app, true);
    Ok(controller.snapshot())
}

#[tauri::command]
pub(crate) fn desktop_splash_quit(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_quit is restricted to the splash window".to_string());
    }
    app.state::<SidecarHost>().shutdown();
    app.exit(0);
    Ok(())
}

#[tauri::command]
pub(crate) fn desktop_splash_open_log(
    window: WebviewWindow,
    controller: State<'_, SplashController>,
) -> Result<(), String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_open_log is restricted to the splash window".to_string());
    }
    let Some(path) = controller.tracked_log_path() else {
        return Err("No API log file has been created yet".to_string());
    };
    if !path.is_file() {
        return Err(format!(
            "API log file is not available at {}",
            path.display()
        ));
    }
    open::that_detached(&path)
        .map_err(|error| format!("Could not open API log {}: {error}", path.display()))
}

#[tauri::command]
pub(crate) fn desktop_splash_start_dragging(window: WebviewWindow) -> Result<(), String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_start_dragging is restricted to the splash window".to_string());
    }
    window.start_dragging().map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn desktop_splash_close_complete(
    app: AppHandle,
    window: WebviewWindow,
    controller: State<'_, SplashController>,
) -> Result<(), String> {
    if window.label() != SPLASH_WINDOW_LABEL {
        return Err("desktop_splash_close_complete is restricted to the splash window".to_string());
    }
    controller.close_splash(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_override_parses_boolean_values_and_ignores_unknown() {
        assert_eq!(parse_transparent_override(Some("1")), Some(true));
        assert_eq!(parse_transparent_override(Some("true")), Some(true));
        assert_eq!(parse_transparent_override(Some("TRUE")), Some(true));
        assert_eq!(parse_transparent_override(Some("0")), Some(false));
        assert_eq!(parse_transparent_override(Some("false")), Some(false));
        assert_eq!(parse_transparent_override(Some("")), None);
        assert_eq!(parse_transparent_override(Some("auto")), None);
        assert_eq!(parse_transparent_override(None), None);
    }

    #[test]
    fn visual_config_respects_platform_compositor_wslg_and_override() {
        // Windows defaults to transparent floating splash.
        let win = resolve_visual_config(HostPlatform::Windows, None, false, false, false);
        assert!(win.transparent && !win.opaque);
        assert_eq!((win.width, win.height), TRANSPARENT_SIZE);
        assert_eq!(win.background, Color(0, 0, 0, 0));

        // Native Linux with compositor uses transparent floating splash (X11 or Wayland).
        let linux_x11_ok = resolve_visual_config(HostPlatform::Linux, None, true, false, false);
        assert!(linux_x11_ok.transparent && !linux_x11_ok.opaque);
        assert_eq!((linux_x11_ok.width, linux_x11_ok.height), TRANSPARENT_SIZE);
        let linux_wl_ok = resolve_visual_config(HostPlatform::Linux, None, true, false, true);
        assert!(linux_wl_ok.transparent && !linux_wl_ok.opaque);
        assert_eq!((linux_wl_ok.width, linux_wl_ok.height), TRANSPARENT_SIZE);

        // Linux without compositor (e.g. Xvfb + Fluxbox headless CI) falls back to opaque card.
        let linux_xvfb = resolve_visual_config(HostPlatform::Linux, None, false, false, false);
        assert!(!linux_xvfb.transparent && linux_xvfb.opaque);
        assert_eq!((linux_xvfb.width, linux_xvfb.height), OPAQUE_SIZE);
        assert_eq!(linux_xvfb.background, desktop_window::APP_DARK_BG);

        // Linux under WSLg Wayland uses genuine per-pixel transparent floating splash.
        let linux_wslg_wl = resolve_visual_config(HostPlatform::Linux, None, true, true, true);
        assert!(linux_wslg_wl.transparent && !linux_wslg_wl.opaque);
        assert_eq!((linux_wslg_wl.width, linux_wslg_wl.height), TRANSPARENT_SIZE);
        assert_eq!(linux_wslg_wl.background, Color(0, 0, 0, 0));

        // Linux under WSLg Wayland still requires a composited screen.
        let linux_wslg_wl_uncomposited =
            resolve_visual_config(HostPlatform::Linux, None, false, true, true);
        assert!(!linux_wslg_wl_uncomposited.transparent && linux_wslg_wl_uncomposited.opaque);

        // Linux under WSLg X11 falls back to opaque card to avoid XWayland XWM frame artifacts.
        let linux_wslg_x11 = resolve_visual_config(HostPlatform::Linux, None, true, true, false);
        assert!(!linux_wslg_x11.transparent && linux_wslg_x11.opaque);
        assert_eq!((linux_wslg_x11.width, linux_wslg_x11.height), OPAQUE_SIZE);

        // Explicit FULLMAG_SPLASH_TRANSPARENT override wins over heuristics.
        let forced_on = resolve_visual_config(HostPlatform::Linux, Some(true), false, true, false);
        assert!(forced_on.transparent && !forced_on.opaque);
        let forced_off =
            resolve_visual_config(HostPlatform::Windows, Some(false), true, false, true);
        assert!(!forced_off.transparent && forced_off.opaque);

        // Other OS falls back to safe opaque card by default.
        let other = resolve_visual_config(HostPlatform::Other, None, true, false, true);
        assert!(!other.transparent && other.opaque);
    }

    #[test]
    fn startup_state_serializes_exact_camel_case_wire_contract() {
        let mut inner = SplashInner::new(
            SplashMode::Standalone,
            "hub".to_string(),
            "0.1.0".to_string(),
            true,
        );
        inner.set_log_path(PathBuf::from("/tmp/fullmag-api.log"));
        let value = serde_json::to_value(&inner.state).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "stage": "starting-api",
                "progress": null,
                "label": "Starting local engine…",
                "detail": null,
                "version": "0.1.0",
                "opaque": true,
                "logPath": "/tmp/fullmag-api.log",
            })
        );
    }

    #[test]
    fn state_transitions_guard_retry_frontend_stages_and_idempotent_reveal() {
        let mut inner = SplashInner::new(
            SplashMode::Standalone,
            "hub".to_string(),
            "0.1.0".to_string(),
            false,
        );

        // Cannot retry while initial boot is still in progress.
        assert!(inner.try_begin_retry().is_none());

        // Track log path and transition to failed.
        inner.set_log_path(PathBuf::from("/var/log/fullmag-api.log"));
        let failed = inner.mark_failed("bind failed".to_string());
        assert_eq!(failed.stage, "failed");
        assert_eq!(failed.detail.as_deref(), Some("bind failed"));
        assert_eq!(failed.log_path.as_deref(), Some("/var/log/fullmag-api.log"));

        // Frontend stages are ignored while failed.
        assert!(inner
            .apply_frontend_stage(Some("mounting-ui"), Some(80), Some("Mounting…"))
            .is_none());

        // First retry succeeds and increments generation; second concurrent retry is rejected.
        let (gen, intent, retried) = inner.try_begin_retry().expect("retry should start");
        assert_eq!(gen, 2);
        assert_eq!(intent, "hub");
        assert_eq!(retried.stage, "starting-api");
        assert!(retried.detail.is_none());
        assert!(inner.try_begin_retry().is_none());

        // Frontend mounting-ui stage clamps progress to <= 99 and strips control chars.
        let mounted = inner
            .apply_frontend_stage(Some("mounting-ui"), Some(100), Some("Mounting\nUI"))
            .expect("mounting stage should apply");
        assert_eq!(mounted.stage, "mounting-ui");
        assert_eq!(mounted.progress, Some(99));
        assert_eq!(mounted.label, "MountingUI");

        // Invalid frontend stage name is rejected.
        assert!(inner
            .apply_frontend_stage(Some("failed"), Some(50), Some("Bad"))
            .is_none());

        // Reveal is strictly one-shot and idempotent.
        inner.main_created = true;
        inner.boot_in_progress = false;
        let maximize = inner.begin_reveal(false).expect("first reveal wins");
        let completing = inner.finish_reveal(Ok(()));
        assert!(maximize);
        assert_eq!(completing.stage, "completing");
        assert_eq!(completing.progress, Some(100));
        assert!(inner.begin_reveal(false).is_none());

        // After reveal, frontend stages and retries are ignored.
        assert!(inner
            .apply_frontend_stage(Some("mounting-ui"), Some(80), None)
            .is_none());
        assert!(inner.try_begin_retry().is_none());
    }

    #[test]
    fn splash_show_fallback_and_close_idempotency_work_cleanly() {
        let mut inner = SplashInner::new(
            SplashMode::Preview,
            "hub".to_string(),
            "0.1.0".to_string(),
            true,
        );
        assert!(inner.should_show_on_fallback());

        let (should_show, _) = inner.mark_painted();
        assert!(should_show);
        assert!(!inner.mark_painted().0, "polling must not remap the window");
        assert!(!inner.should_show_on_fallback());

        inner.main_created = true;
        let maximize = inner.begin_reveal(false).unwrap();
        inner.finish_reveal(Ok(()));
        assert!(!maximize, "preview mode must not force owned maximize");

        // Late paint signal after reveal (even before close) must NEVER re-show the always-on-top splash.
        let (should_show_after_reveal, _) = inner.mark_painted();
        assert!(!should_show_after_reveal);

        assert!(inner.mark_splash_closed());
        assert!(!inner.mark_splash_closed());

        // Late paint signal after close must not re-show the splash window.
        let (should_show_after_close, _) = inner.mark_painted();
        assert!(!should_show_after_close);
    }

    #[test]
    fn a_failed_show_keeps_the_splash_and_retries_only_the_existing_window() {
        let mut inner = SplashInner::new(
            SplashMode::Standalone,
            "hub".to_string(),
            "0.1.0".to_string(),
            false,
        );
        assert!(inner.begin_reveal(false).is_none());
        assert!(!inner.mark_splash_closed());
        inner.main_created = true;
        inner.boot_in_progress = false;
        assert_eq!(inner.begin_reveal(false), Some(true));
        assert!(inner.begin_reveal(false).is_none());
        assert!(!inner.revealed);
        assert!(!inner.mark_splash_closed());

        let failed = inner.finish_reveal(Err("show failed".into()));
        assert_eq!(failed.stage, "failed");
        assert_eq!(failed.detail.as_deref(), Some("show failed"));
        assert!(!inner.revealed);
        assert!(!inner.mark_splash_closed());
        assert!(inner.mark_painted().0);
        assert!(inner.try_begin_retry().is_none());
        assert!(inner.begin_reveal(false).is_none(), "late timeout");
        assert_eq!(inner.begin_reveal(true), Some(true));
        assert!(inner.begin_reveal(true).is_none(), "double click");
        assert_eq!(inner.finish_reveal(Ok(())).stage, "completing");
        assert!(inner.revealed);
        assert!(inner.mark_splash_closed());
        assert_eq!(inner.boot_generation, 1);
    }

    #[test]
    fn mark_painted_still_shows_splash_when_boot_already_failed() {
        let mut inner = SplashInner::new(
            SplashMode::Standalone,
            "hub".to_string(),
            "0.1.0".to_string(),
            false,
        );
        let failed = inner.mark_failed("fullmag-api missing".to_string());
        assert_eq!(failed.stage, "failed");

        let (should_show, snapshot) = inner.mark_painted();
        assert!(
            should_show,
            "failed splash must still be shown when paint settles"
        );
        assert_eq!(snapshot.stage, "failed");
        assert_eq!(snapshot.detail.as_deref(), Some("fullmag-api missing"));
    }

    #[test]
    fn splash_capability_file_is_strictly_local_and_least_privilege() {
        let cap: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/splash.json")).unwrap();
        assert_eq!(cap["identifier"], "splash-capability");
        assert_eq!(cap["local"], true);
        assert_eq!(cap["windows"], serde_json::json!(["splash"]));
        assert!(
            cap.get("remote").is_none(),
            "splash must never allow remote URLs"
        );
        assert_eq!(
            cap["permissions"],
            serde_json::json!([
                "core:event:allow-listen",
                "core:event:allow-unlisten",
                "allow-splash-window"
            ])
        );
    }

    #[test]
    fn bounded_timeout_parsing_uses_defaults_and_clamps_extremes() {
        assert_eq!(parse_bounded_ms(None, 8_000, 1_000, 30_000), 8_000);
        assert_eq!(
            parse_bounded_ms(Some("invalid"), 8_000, 1_000, 30_000),
            8_000
        );
        assert_eq!(parse_bounded_ms(Some("50"), 8_000, 1_000, 30_000), 1_000);
        assert_eq!(
            parse_bounded_ms(Some("999999"), 8_000, 1_000, 30_000),
            30_000
        );
        assert_eq!(parse_bounded_ms(Some("3200"), 8_000, 1_000, 30_000), 3_200);
    }
}
