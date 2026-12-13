// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;
use tiboy_link_core::engine::{ArtificePlan, BuildOptions, BuildSummary, Engine, Settings, SetupPlan, Snapshot, SwitchPreview};
use tiboy_link_core::usb::Source;

type Reply<T> = Result<T, String>;

fn text<E: ToString>(e: E) -> String {
    e.to_string()
}

#[tauri::command]
fn snapshot(engine: State<Engine>) -> Snapshot {
    engine.snapshot()
}

#[tauri::command]
fn list_builds(engine: State<Engine>) -> Reply<Vec<BuildSummary>> {
    engine.list_builds().map_err(text)
}

#[tauri::command]
async fn capture_build(
    engine: State<'_, Engine>, port: String, device_id: String, name: String, targets: Vec<(usize, String)>,
) -> Reply<BuildSummary> {
    engine.capture_build(&port, &device_id, &name, targets).await.map_err(text)
}

#[tauri::command]
async fn preview_build(
    engine: State<'_, Engine>, port: String, device_id: String, id: String, options: BuildOptions,
) -> Reply<SwitchPreview> {
    engine.preview_build(&port, &device_id, &id, options).await.map_err(text)
}

#[tauri::command]
async fn apply_build(
    engine: State<'_, Engine>, port: String, device_id: String, id: String, options: BuildOptions, fingerprint: String,
) -> Reply<()> {
    engine.apply_build(&port, &device_id, &id, options, &fingerprint).await.map_err(text)
}

#[tauri::command]
fn host(engine: State<Engine>) {
    engine.host();
}

#[tauri::command]
fn host_code(engine: State<Engine>, code: String) -> Reply<()> {
    engine.host_code(&code).map_err(text)
}

#[tauri::command]
fn remove_recent_room(engine: State<Engine>, code: String, role: tiboy_link_core::online::Role) -> Reply<()> {
    engine.remove_recent_room(&code, role).map_err(text)
}

#[tauri::command]
fn send_online_message(engine: State<Engine>, kind: tiboy_link_core::online::LobbyKind, text: String) -> Reply<()> {
    engine.send_online_message(kind, &text).map_err(self::text)
}

#[tauri::command]
fn join(engine: State<Engine>, code: String) -> Reply<()> {
    engine.join(&code).map_err(text)
}

#[tauri::command]
fn leave(engine: State<Engine>) {
    engine.leave();
}

#[tauri::command]
async fn backup(engine: State<'_, Engine>, port: String) -> Reply<tiboy_link_core::engine::BackupSummary> {
    engine.backup(&port).await.map_err(text)
}

#[tauri::command]
async fn refresh(engine: State<'_, Engine>, port: String) -> Reply<()> {
    engine.refresh(&port).await.map_err(text)
}

#[tauri::command]
async fn restore(
    engine: State<'_, Engine>,
    port: String,
    id: String,
    sync_clock: Option<bool>,
    tz_offset_secs: Option<i32>,
) -> Reply<()> {
    engine.restore_with(&port, &id, sync_clock.unwrap_or(false), tz_offset_secs).await.map_err(text)
}

#[tauri::command]
async fn import_sav(
    engine: State<'_, Engine>,
    port: String,
    path: PathBuf,
    target: String,
    sync_clock: Option<bool>,
    tz_offset_secs: Option<i32>,
) -> Reply<()> {
    engine.import_sav_with(&port, &path, &target, sync_clock.unwrap_or(false), tz_offset_secs).await.map_err(text)
}

#[tauri::command]
fn export(engine: State<Engine>, id: String, path: PathBuf) -> Reply<()> {
    engine.export(&id, &path).map_err(text)
}

#[tauri::command]
async fn send_files(engine: State<'_, Engine>, port: String, paths: Vec<PathBuf>) -> Reply<usize> {
    engine.send_files(&port, &paths).await.map_err(text)
}

#[tauri::command]
async fn install(engine: State<'_, Engine>, port: String) -> Reply<usize> {
    engine.install(&port).await.map_err(text)
}

#[tauri::command]
async fn receive(engine: State<'_, Engine>, port: String, index: usize, path: PathBuf) -> Reply<()> {
    engine.receive(&port, index, &path).await.map_err(text)
}

#[tauri::command]
async fn delete_file(engine: State<'_, Engine>, port: String, index: usize, key: String) -> Reply<()> {
    engine.delete_file(&port, index, &key).await.map_err(text)
}

#[tauri::command]
async fn delete_files(engine: State<'_, Engine>, port: String, targets: Vec<(usize, String)>) -> Reply<usize> {
    engine.delete_files(&port, targets).await.map_err(text)
}

#[tauri::command]
async fn receive_files(
    engine: State<'_, Engine>, port: String, targets: Vec<(usize, Option<String>)>, dir: PathBuf,
) -> Reply<usize> {
    engine.receive_files(&port, targets, &dir).await.map_err(text)
}

#[tauri::command]
fn note_backup(engine: State<'_, Engine>, id: String, note: Option<String>) -> Reply<()> {
    engine.note_backup(&id, note).map_err(text)
}

#[tauri::command]
fn inspect_backup(engine: State<Engine>, id: String) -> Reply<tiboy_link_core::save::CrystalDetails> {
    engine.inspect_backup(&id).map_err(text)
}

#[tauri::command]
async fn inspect_active_save(
    engine: State<'_, Engine>,
    port: String,
    save_name: String,
) -> Reply<tiboy_link_core::save::CrystalDetails> {
    engine.inspect_active_save(&port, &save_name).await.map_err(text)
}

#[tauri::command]
fn diff_backups(engine: State<Engine>, a_id: String, b_id: String) -> Reply<tiboy_link_core::save::CrystalDiff> {
    engine.diff_backups(&a_id, &b_id).map_err(text)
}

#[tauri::command]
fn delete_backup(engine: State<'_, Engine>, id: String) -> Reply<()> {
    engine.delete_backup(&id).map_err(text)
}

#[tauri::command]
async fn preview_artifice(engine: State<'_, Engine>, port: String, device_id: String) -> Reply<ArtificePlan> {
    engine.preview_artifice(&port, &device_id).await.map_err(text)
}

#[tauri::command]
async fn install_artifice(
    engine: State<'_, Engine>,
    port: String,
    device_id: String,
    fingerprint: String,
) -> Reply<ArtificePlan> {
    engine.install_artifice(&port, &device_id, &fingerprint).await.map_err(text)
}

#[tauri::command]
async fn install_artifice_trigger(engine: State<'_, Engine>, port: String, device_id: String) -> Reply<()> {
    engine.install_artifice_trigger(&port, &device_id).await.map_err(text)
}

#[tauri::command]
async fn preview_setup(engine: State<'_, Engine>, port: String, device_id: String, path: PathBuf) -> Reply<SetupPlan> {
    engine.preview_setup(&port, &device_id, &path).await.map_err(text)
}

#[tauri::command]
async fn install_setup(engine: State<'_, Engine>, port: String, device_id: String, path: PathBuf, fingerprint: String) -> Reply<()> {
    engine.install_setup(&port, &device_id, &path, &fingerprint).await.map_err(text)
}

#[tauri::command]
fn dismiss_setup(engine: State<Engine>) -> Reply<()> {
    let mut settings = engine.snapshot().settings;
    settings.setup_seen = true;
    engine.set_settings(settings).map_err(text)
}

#[tauri::command]
fn set_settings(engine: State<Engine>, settings: Settings) -> Reply<()> {
    engine.set_settings(settings).map_err(text)
}

#[tauri::command]
async fn check_for_updates(engine: State<'_, Engine>) -> Reply<tiboy_link_core::update::UpdateView> {
    engine.check_for_updates(false).await.map_err(text)
}

#[tauri::command]
async fn download_update(app: tauri::AppHandle, engine: State<'_, Engine>) -> Reply<String> {
    let dir = app
        .path()
        .download_dir()
        .or_else(|_| app.path().app_data_dir().map(|d| d.join("Updates")))
        .map_err(text)?;
    let path = engine.download_update(&dir).await.map_err(text)?;
    Ok(path.to_string_lossy().into_owned())
}

#[tauri::command]
fn open_update_installer(app: tauri::AppHandle, engine: State<Engine>) -> Reply<()> {
    let path = engine
        .downloaded_update_path()
        .ok_or_else(|| "No downloaded update file was found.".to_string())?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(text)
}

#[tauri::command]
fn open_release_page(app: tauri::AppHandle, engine: State<Engine>) -> Reply<()> {
    let url = engine
        .snapshot()
        .update
        .available
        .map(|r| r.release_url)
        .unwrap_or_else(|| format!("https://github.com/{}/releases", tiboy_link_core::update::REPO));
    if !url.starts_with("https://github.com/") {
        return Err("Invalid release URL.".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(text)
}

#[tauri::command]
fn dismiss_update(engine: State<Engine>) -> Reply<()> {
    engine.dismiss_update().map_err(text)
}

/// Show the save library, one backup, or the link log in Finder / Explorer.
#[tauri::command]
fn reveal(app: tauri::AppHandle, engine: State<Engine>, what: String) -> Reply<()> {
    // Only paths the app itself chose, never one sent by the page.
    let path = match what.as_str() {
        "saves" => engine.library_dir().to_path_buf(),
        "builds" => {
            engine.list_builds().map_err(text)?;
            engine.builds_dir()
        }
        "log" => app.path().app_data_dir().map_err(text)?.join("link-log.txt"),
        "update" => engine.downloaded_update_path().ok_or_else(|| "No downloaded update file.".to_string())?,
        id => engine.backup_file(id).map_err(text)?,
    };
    if path.is_dir() {
        app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(text)
    } else {
        app.opener().reveal_item_in_dir(&path).map_err(text)
    }
}

#[tauri::command]
fn quit(app: tauri::AppHandle) {
    app.exit(0);
}

/// Debug builds only: the page reports what it shows, so the whole app can be checked
/// without a screen (`TIBOY_LINK_SELFTEST=1`).
#[tauri::command]
fn selftest_report(app: tauri::AppHandle, text: String) {
    if cfg!(debug_assertions) && std::env::var_os("TIBOY_LINK_SELFTEST").is_some() {
        println!("----- SELFTEST -----\n{text}\n----- END -----");
        app.exit(0);
    }
}

#[cfg(debug_assertions)]
fn start_selftest(app: &tauri::App) {
    if std::env::var_os("TIBOY_LINK_SELFTEST").is_none() {
        return;
    }
    let window = app.get_webview_window("main").expect("main window");
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        let script = r#"(async () => {
            const out = [];
            for (const t of ["link", "saves", "files", "log"]) {
                document.querySelector(`[data-tab="${t}"]`).click();
                await new Promise(r => setTimeout(r, 300));
                out.push(`== ${t.toUpperCase()} ==\n` + document.querySelector(`#page-${t}`).innerText);
            }
            const fonts = [...document.fonts].map(f => `${f.family}:${f.status}`).join(", ");
            out.push(`== FONTS == ${fonts}`);
            const T = window.__TAURI__;
            out.push(`== API == ${Object.keys(T).sort().join(",")} dialog.open:${typeof T.dialog?.open} dialog.save:${typeof T.dialog?.save} dragdrop:${typeof T.webview?.getCurrentWebview?.().onDragDropEvent}`);
            window.__TAURI__.core.invoke("selftest_report", { text: out.join("\n") });
        })()"#;
        let _ = window.eval(script);
    });
}

fn source() -> Source {
    #[cfg(feature = "demo")]
    if std::env::var_os("TIBOY_LINK_DEMO").is_some() {
        let world = tiboy_link_core::demo::World::new(2, &[("GOLD", 41), ("KRIS", 7)]);
        return Source::Demo(world);
    }
    Source::Usb
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            // A second copy would fight this one for the calculators, so show this one.
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            #[cfg(target_os = "windows")]
            if let Some(window) = app.get_webview_window("main") {
                window.set_decorations(false)?;
            }
            let data = app.path().app_data_dir()?;
            let demo = matches!(source(), Source::Usb).then_some("").unwrap_or(" (demo)");
            let library = match demo {
                "" => app.path().document_dir()?.join("TI-Boy Link").join("Saves"),
                _ => data.join("Demo Saves"),
            };
            let engine = tauri::async_runtime::block_on(async {
                Engine::start(source(), &library, &data)
            })?;
            if demo.is_empty() {
                let updater = engine.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let _ = updater.check_for_updates(true).await;
                });
            } else if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_title(&format!("DMG-84: Desktop Manager & Gateway for TI-84 Plus CE{demo}"));
            }
            let handle = app.handle().clone();
            let watcher = engine.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    watcher.changed().await;
                    let _ = handle.emit("snapshot", watcher.snapshot());
                }
            });
            app.manage(engine);
            #[cfg(debug_assertions)]
            start_selftest(app);
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let engine = window.state::<Engine>();
                if engine.busy() {
                    // Closing now would cut off a game or a transfer. Ask the page first.
                    api.prevent_close();
                    let _ = window.emit("confirm-close", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            snapshot, host, host_code, join, leave, remove_recent_room, send_online_message,
            list_builds, capture_build, preview_build, apply_build,
            backup, refresh, restore, import_sav, export,
            send_files, install, receive, delete_file, delete_files, receive_files,
            note_backup, delete_backup, inspect_backup, inspect_active_save, diff_backups,
            preview_artifice, install_artifice, install_artifice_trigger, preview_setup,
            install_setup, dismiss_setup, set_settings,
            check_for_updates, download_update, open_update_installer, open_release_page, dismiss_update,
            reveal, quit, selftest_report
        ])
        .build(tauri::generate_context!())
        .expect("DMG-84 could not start")
        .run(|_, event| {
            if let RunEvent::ExitRequested { .. } = event {
                // Calculators are released when the process ends.
            }
        });
}
