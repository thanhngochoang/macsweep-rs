#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use macsweep::ai::Explanation;
use macsweep::config::{AiBackend, AppConfig, DeleteMode, ThemeMode};
use macsweep::controller::{AdhocResult, BlockedEntry, Controller, LensFolder, LensProgress};
use macsweep::deep_os::{open_full_disk_access_settings, OsMaintenanceTask};
use macsweep::updates::RELEASE_PAGE;
use macsweep::scanner::{BuiltinTargetMeta, BUILTIN_TARGETS};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, WebviewWindow};

type App<'a> = State<'a, Arc<Controller>>;

fn window_theme(config: &AppConfig) -> Option<tauri::Theme> {
    Some(match config.theme {
        ThemeMode::Dark => tauri::Theme::Dark,
        ThemeMode::Light => tauri::Theme::Light,
    })
}

#[tauri::command]
fn snapshot(app: App) -> Value {
    app.snapshot()
}

#[tauri::command]
fn builtin_targets() -> &'static [BuiltinTargetMeta] {
    BUILTIN_TARGETS
}

#[tauri::command]
fn set_config(app: App, window: WebviewWindow, config: AppConfig) -> Result<(), String> {
    let _ = window.set_theme(window_theme(&config));
    app.set_config(config)
}

#[tauri::command(async)]
fn set_launch_agent(app: App, enabled: bool) {
    app.set_launch_agent(enabled);
}

#[tauri::command]
async fn test_backend(app: App<'_>, backend: AiBackend) -> Result<String, String> {
    app.test_backend(backend).await
}

#[tauri::command]
fn start_scan(app: App) {
    app.start_scan();
}

#[tauri::command]
fn clean(app: App, ids: Vec<String>, delete_mode: DeleteMode) {
    app.clean(&ids, delete_mode);
}

#[tauri::command]
fn force_clean(app: App, id: String, kill_processes: bool) {
    app.force_clean(&id, kill_processes);
}

#[tauri::command]
fn uninstall(
    app: App,
    app_id: String,
    related: HashSet<PathBuf>,
    reset_permissions: bool,
    unload_launch_items: bool,
    delete_mode: DeleteMode,
) {
    app.uninstall(&app_id, &related, reset_permissions, unload_launch_items, delete_mode);
}

#[tauri::command]
fn cancel_task(app: App, id: u64) {
    app.cancel_task(id);
}

#[tauri::command]
fn stop_queue(app: App) {
    app.stop_queue();
}

#[tauri::command]
fn load_apps(app: App) {
    app.load_apps();
}

#[tauri::command]
fn reset_app_permissions(app: App, app_id: String) {
    app.reset_app_permissions(&app_id);
}

#[tauri::command]
fn analyze(app: App, ids: Vec<String>) {
    app.analyze_ids(&ids);
}

#[tauri::command]
async fn inspect_path(app: App<'_>, path: String) -> Result<AdhocResult, String> {
    app.inspect_path(&path).await
}

#[tauri::command]
fn teach(app: App, id: String, is_junk: bool) {
    app.teach(&id, is_junk);
}

#[tauri::command]
fn reset_feedback(app: App) {
    app.reset_feedback();
}

#[tauri::command]
fn refresh_os_status(app: App) {
    app.refresh_os_status();
}

#[tauri::command]
fn run_maintenance(app: App, task: OsMaintenanceTask) {
    app.run_maintenance(task);
}

#[tauri::command]
fn lens_scan(app: App, from_scratch: bool) {
    app.start_lens_scan(from_scratch);
}

#[tauri::command]
fn lens_cancel(app: App) {
    app.cancel_lens_scan();
}

#[tauri::command]
fn lens_progress(app: App) -> Option<LensProgress> {
    app.lens_progress()
}

#[tauri::command]
async fn lens_explain(app: App<'_>, names: Vec<String>) -> Result<Explanation, String> {
    app.explain_in_lens(&names).await
}

#[tauri::command(async)]
fn lens_open(app: App, names: Vec<String>) -> Option<LensFolder> {
    app.open_lens_folder(&names)
}

#[tauri::command(async)]
fn lens_check_delete(
    app: App,
    folder: Vec<String>,
    names: Vec<String>,
    delete_mode: DeleteMode,
) -> Vec<BlockedEntry> {
    app.check_lens_delete(&folder, &names, delete_mode)
}

#[tauri::command(async)]
fn lens_delete(app: App, folder: Vec<String>, names: Vec<String>, delete_mode: DeleteMode) {
    app.delete_in_lens(&folder, &names, delete_mode);
}

#[tauri::command]
fn reveal(path: PathBuf) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

#[tauri::command(async)]
fn copy_text(text: String) -> Result<(), String> {
    let copy = || -> std::io::Result<bool> {
        let mut child = Command::new("pbcopy")
            // Apps started from Finder have no locale, and pbcopy would garble accented names.
            .env("LC_ALL", "en_US.UTF-8")
            .stdin(Stdio::piped())
            .spawn()?;
        child.stdin.take().expect("stdin is piped").write_all(text.as_bytes())?;
        Ok(child.wait()?.success())
    };
    match copy() {
        Ok(true) => Ok(()),
        Ok(false) => Err("pbcopy failed".into()),
        Err(e) => Err(e.to_string()),
    }
}

#[tauri::command]
async fn check_update(app: App<'_>) -> Result<Option<String>, String> {
    app.check_update().await
}

#[tauri::command]
fn open_release_page() {
    let _ = Command::new("open").arg(RELEASE_PAGE).spawn();
}

#[tauri::command]
fn open_access_settings() {
    open_full_disk_access_settings();
}

#[tauri::command]
fn open_item_settings(app: App, id: String) {
    if let Some(url) = app.settings_url_of(&id) {
        let _ = Command::new("open").arg(url).spawn();
    }
}

/// Dialogs have to be created on the main thread, but must not block it.
#[tauri::command]
async fn pick_folder(handle: AppHandle) -> Option<PathBuf> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    handle
        .run_on_main_thread(move || {
            let _ = tx.send(rfd::AsyncFileDialog::new().pick_folder());
        })
        .ok()?;
    let folder = rx.await.ok()?.await?;
    Some(folder.path().to_path_buf())
}

fn main() {
    // Headless local recurring check (invoked by the macOS LaunchAgent)
    if std::env::args().any(|a| a == "--check-notify") {
        macsweep::scheduler::run_scheduled_check_and_notify();
        return;
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "warn,macsweep=info".into()),
        )
        .init();

    let rt = tokio::runtime::Runtime::new().expect("create tokio runtime");
    let rt_handle = rt.handle().clone();
    let mut rt = Some(rt);

    tauri::Builder::default()
        .setup(move |app| {
            let handle = app.handle().clone();
            let emit = Box::new(move |name: &str, value: Value| {
                let _ = handle.emit(name, value);
            });
            let controller = Controller::new(rt_handle, emit);
            app.manage(controller.clone());
            controller.start();
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_theme(window_theme(&AppConfig::load()));
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            snapshot,
            builtin_targets,
            set_config,
            set_launch_agent,
            test_backend,
            start_scan,
            clean,
            force_clean,
            uninstall,
            cancel_task,
            stop_queue,
            load_apps,
            reset_app_permissions,
            analyze,
            inspect_path,
            teach,
            reset_feedback,
            refresh_os_status,
            run_maintenance,
            lens_scan,
            lens_cancel,
            lens_progress,
            lens_open,
            lens_explain,
            lens_check_delete,
            lens_delete,
            reveal,
            copy_text,
            check_update,
            open_release_page,
            open_access_settings,
            open_item_settings,
            pick_folder,
        ])
        .build(tauri::generate_context!())
        .expect("start the app")
        .run(move |handle, event| {
            if let RunEvent::Exit = event {
                // Let the item being deleted finish; dropping the runtime waits for it.
                handle.state::<Arc<Controller>>().shutdown();
                drop(rt.take());
            }
        });
}
