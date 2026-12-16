// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api_sidecar;
mod commands;
mod compute_probe;
mod desktop_acl;
mod provenance;
mod recent_index;
mod script_run;
mod script_run_core;
mod script_run_process;
mod script_save;
mod workspace_commands;

use api_sidecar::ApiSidecar;
use commands::AppConfig;
use fullmag_runtime_control::window_bridge::{
    WindowBridgeSessionBootstrap, WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV,
};
use std::sync::Mutex;
use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};
use workspace_commands::WorkspaceHost;

fn read_external_window_bridge_bootstrap(
    ui_url: &str,
) -> Result<Option<WindowBridgeSessionBootstrap>, String> {
    let Some(flag) = std::env::var(WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV).ok() else {
        return Ok(None);
    };
    let trimmed = flag.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed != "1" {
        return Err(format!(
            "unsupported {WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV} value '{trimmed}'"
        ));
    }
    let bootstrap = WindowBridgeSessionBootstrap::parse_from_reader(std::io::stdin().lock())
        .map_err(|error| format!("window bridge stdin bootstrap failed: {error:#}"))?;
    bootstrap
        .validate_for_url(ui_url)
        .map_err(|error| format!("window bridge stdin bootstrap mismatch: {error:#}"))?;
    Ok(Some(bootstrap))
}

fn main() {
    let launch_intent =
        std::env::var("FULLMAG_LAUNCH_INTENT").unwrap_or_else(|_| "hub".to_string());

    // If FULLMAG_UI_URL is set, use it directly (managed by fullmag CLI).
    // Otherwise, start fullmag-api as a sidecar and serve the web UI from it.
    let external_url = std::env::var("FULLMAG_UI_URL").ok();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(move |app| {
            let workspace = WorkspaceHost::default();
            app.manage(workspace.clone());
            app.manage(script_run::ScriptRunHost::default());
            // Runs an earlier session left without a database event are recorded now.
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || script_run::reconcile_at_startup(&handle, &workspace));
            }
            let (url, sidecar, operator_capability, window_bridge_bootstrap) =
                if let Some(ref url) = external_url {
                    let bootstrap = read_external_window_bridge_bootstrap(url)
                        .map_err(|e| Box::<dyn std::error::Error>::from(e))?;
                    let api_base = std::env::var("FULLMAG_API_BASE")
                        .unwrap_or_else(|_| "http://localhost:8083".into());
                    app.manage(AppConfig {
                        api_base,
                        ui_url: url.clone(),
                        launch_intent: launch_intent.clone(),
                    });
                    (url.clone(), None, None, bootstrap)
                } else {
                    let sidecar =
                        ApiSidecar::start().map_err(|e| Box::<dyn std::error::Error>::from(e))?;
                    let base = sidecar.base_url();
                    let ui_url = sidecar.ui_url();
                    let operator_capability = sidecar.local_compute_operator_capability();
                    let bootstrap = sidecar.window_bridge_bootstrap();
                    app.manage(AppConfig {
                        api_base: base.clone(),
                        ui_url: ui_url.clone(),
                        launch_intent: launch_intent.clone(),
                    });
                    (ui_url, Some(sidecar), Some(operator_capability), bootstrap)
                };
            app.manage(commands::LocalComputeOperatorCapability(
                operator_capability,
            ));
            let bridge_registry = commands::LocalWindowBridgeRegistry::default();
            if let Some(ref bootstrap) = window_bridge_bootstrap {
                bridge_registry.register("main", bootstrap.clone());
            }
            app.manage(bridge_registry);

            let parsed_url: url::Url = url.parse().map_err(|error| {
                Box::<dyn std::error::Error>::from(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("invalid UI URL: {error}"),
                ))
            })?;

            // FULLMAG_UI_URL can point to an arbitrary host. It must never
            // opt in to local commands simply by using a loopback address.
            let owned_ui = sidecar.as_ref().map(|_| parsed_url.clone());
            if let Some(ui) = &owned_ui {
                app.add_capability(desktop_acl::workspace_capability(ui))?;
            }
            let allow_blank = window_bridge_bootstrap.is_some();
            let navigation = move |target: &url::Url| {
                owned_ui.as_ref().is_none_or(|ui| {
                    (allow_blank && target.as_str() == "about:blank")
                        || desktop_acl::is_workspace_navigation(ui, target)
                })
            };

            if let Some(bootstrap) = window_bridge_bootstrap {
                bootstrap
                    .validate_for_url(parsed_url.as_str())
                    .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
                let blank_url: url::Url = "about:blank".parse().map_err(|error| {
                    Box::<dyn std::error::Error>::from(format!("invalid about:blank URL: {error}"))
                })?;
                let window =
                    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(blank_url))
                        .on_navigation(navigation)
                        .title("Fullmag")
                        .inner_size(1400.0, 900.0)
                        .min_inner_size(800.0, 600.0)
                        .center()
                        .build()?;
                let cookie_str = bootstrap
                    .to_static_set_cookie_string()
                    .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
                let cookie = tauri::webview::Cookie::parse(cookie_str).map_err(|error| {
                    Box::<dyn std::error::Error>::from(format!(
                        "failed to parse window bridge static cookie: {error}"
                    ))
                })?;
                window.set_cookie(cookie)?;
                window.navigate(parsed_url)?;
            } else {
                WebviewWindowBuilder::new(app, "main", WebviewUrl::External(parsed_url))
                    .on_navigation(navigation)
                    .title("Fullmag")
                    .inner_size(1400.0, 900.0)
                    .min_inner_size(800.0, 600.0)
                    .center()
                    .build()?;
            }

            if let Some(mut sidecar) = sidecar {
                sidecar.start_runtime_attach();
                app.manage(Mutex::new(Some(sidecar)));
            }

            Ok(())
        })
        .invoke_handler(desktop_acl::with_live_sidecar(tauri::generate_handler![
            commands::open_file_dialog,
            commands::open_project_dialog,
            commands::open_project_archive_dialog,
            commands::pick_output_directory,
            commands::open_project_path,
            commands::open_project_archive_path,
            commands::app_build_info,
            commands::author_identity,
            commands::compute_probe,
            commands::project_provenance_read,
            commands::project_record_outcome,
            commands::recent_index_read,
            commands::recent_index_rebuild,
            commands::recent_index_pin,
            commands::recent_index_forget,
            commands::save_project_archive,
            commands::reveal_in_file_manager,
            commands::get_app_config,
            commands::local_compute_operator_capability,
            commands::local_window_bridge_capability,
            workspace_commands::workspace_list,
            workspace_commands::workspace_pin,
            workspace_commands::workspace_forget,
            workspace_commands::workspace_history,
            workspace_commands::workspace_open_script_dialog,
            workspace_commands::workspace_open_script,
            workspace_commands::workspace_reveal,
            workspace_commands::workspace_read_script_text,
            script_run::script_pick,
            script_run::script_open_recent,
            script_run::script_preflight,
            script_run::script_run,
            script_run::script_run_status,
            script_run::script_run_stop,
            script_run::script_trust_forget,
            script_run::python_interpreter_status,
            script_run::python_interpreter_set,
            script_save::script_save_new,
            script_save::script_save_and_bind,
        ]))
        .build(tauri::generate_context!())
        .expect("error while building fullmag-ui")
        .run(|app, event| {
            // Tauri may exit the process without dropping managed state. A close
            // request can still be cancelled, so release our API only on Exit.
            if let RunEvent::Exit = event {
                if let Some(state) = app.try_state::<Mutex<Option<ApiSidecar>>>() {
                    let sidecar = state.lock().unwrap_or_else(|e| e.into_inner()).take();
                    drop(sidecar);
                }
            }
        });
}
