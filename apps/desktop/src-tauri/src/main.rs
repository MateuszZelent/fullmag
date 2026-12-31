// FullMag (GPL-3.0-or-later). See NOTICE for the section 7(b) and (c) attribution terms.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api_sidecar;
mod commands;
mod compute_probe;
mod desktop_acl;
mod desktop_updates;
mod desktop_window;
mod provenance;
mod recent_index;
mod script_run;
mod script_run_core;
mod script_run_process;
mod script_save;
mod splash;
mod workspace_commands;

use api_sidecar::SidecarHost;
use commands::{AppConfig, AppConfigState, LocalComputeOperatorCapability};
use fullmag_runtime_control::window_bridge::{
    WindowBridgeSessionBootstrap, WINDOW_BRIDGE_BOOTSTRAP_STDIN_ENV,
};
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
            app.manage(desktop_updates::Updates::default());
            app.manage(desktop_window::Frames::default());
            app.manage(SidecarHost::default());
            app.manage(AppConfigState::default());
            app.manage(LocalComputeOperatorCapability::default());
            let bridge_registry = commands::LocalWindowBridgeRegistry::default();
            app.manage(bridge_registry);
            // Runs an earlier session left without a database event are recorded now.
            {
                let handle = app.handle().clone();
                std::thread::spawn(move || script_run::reconcile_at_startup(&handle, &workspace));
            }
            if let Some(ref url) = external_url {
                let window_bridge_bootstrap = read_external_window_bridge_bootstrap(url)
                    .map_err(|e| Box::<dyn std::error::Error>::from(e))?;
                let api_base = std::env::var("FULLMAG_API_BASE")
                    .unwrap_or_else(|_| "http://localhost:8083".into());
                app.state::<AppConfigState>().set(AppConfig {
                    api_base,
                    ui_url: url.clone(),
                    launch_intent: launch_intent.clone(),
                });
                app.state::<LocalComputeOperatorCapability>().clear();
                if let Some(ref bootstrap) = window_bridge_bootstrap {
                    app.state::<commands::LocalWindowBridgeRegistry>()
                        .register("main", bootstrap.clone());
                }

                let parsed_url: url::Url = url.parse().map_err(|error| {
                    Box::<dyn std::error::Error>::from(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("invalid UI URL: {error}"),
                    ))
                })?;

                let initial_url = if let Some(ref bootstrap) = window_bridge_bootstrap {
                    bootstrap
                        .validate_for_url(parsed_url.as_str())
                        .map_err(|error| Box::<dyn std::error::Error>::from(error.to_string()))?;
                    "about:blank".parse()?
                } else {
                    parsed_url.clone()
                };

                // FULLMAG_UI_URL can point to an arbitrary host. It must never
                // opt in to local commands simply by using a loopback address.
                let preview_splash = splash::preview_mode_enabled();
                let preview_controller = if preview_splash {
                    let visual = splash::detect_visual_config();
                    let controller = splash::SplashController::new(
                        splash::SplashMode::Preview,
                        launch_intent.clone(),
                        visual.opaque,
                    );
                    app.manage(controller.clone());
                    splash::create_splash_window(app.handle(), &controller, visual)?;
                    Some(controller)
                } else {
                    None
                };

                let mut main_builder =
                    WebviewWindowBuilder::new(app, "main", WebviewUrl::External(initial_url))
                        .background_color(desktop_window::APP_DARK_BG)
                        .title("Fullmag");
                if preview_splash {
                    main_builder =
                        main_builder.initialization_script(splash::MAIN_DESKTOP_SPLASH_INIT_SCRIPT);
                }
                let window = if preview_splash {
                    desktop_window::build_hidden(main_builder, app.handle(), None)?
                } else {
                    desktop_window::build(main_builder, app.handle(), None)?
                };
                if let Some(bootstrap) = window_bridge_bootstrap {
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
                }
                if let Some(controller) = preview_controller {
                    controller.mark_main_created();
                    splash::spawn_preview_timeline(app.handle().clone(), controller);
                }
            } else {
                // Standalone desktop mode: paint the frameless splash immediately
                // and boot `fullmag-api` asynchronously off the UI thread.
                let visual = splash::detect_visual_config();
                let controller = splash::SplashController::new(
                    splash::SplashMode::Standalone,
                    launch_intent.clone(),
                    visual.opaque,
                );
                app.manage(controller.clone());
                splash::create_splash_window(app.handle(), &controller, visual)?;
                splash::spawn_standalone_boot(
                    app.handle().clone(),
                    controller,
                    launch_intent.clone(),
                );
            }

            Ok(())
        })
        .invoke_handler(desktop_acl::with_live_sidecar(tauri::generate_handler![
            desktop_window::desktop_window,
            desktop_updates::desktop_updates,
            splash::desktop_splash_ready,
            splash::desktop_splash_retry,
            splash::desktop_splash_quit,
            splash::desktop_splash_open_log,
            splash::desktop_splash_start_dragging,
            splash::desktop_splash_close_complete,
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
                if let Some(host) = app.try_state::<SidecarHost>() {
                    host.shutdown();
                }
            }
        });
}
