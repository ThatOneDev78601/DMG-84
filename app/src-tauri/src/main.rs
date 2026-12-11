// Hide the console window on Windows release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

use tauri::{Emitter, Manager, RunEvent, State, WindowEvent};
use tauri_plugin_opener::OpenerExt;
use tiboy_link_core::engine::{Engine, Settings, Snapshot};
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
fn host(engine: State<Engine>) {
    engine.host();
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
async fn backup(engine: State<'_, Engine>, port: String) -> Reply<usize> {
    engine.backup(&port).await.map_err(text)
}

#[tauri::command]
async fn refresh(engine: State<'_, Engine>, port: String) -> Reply<()> {
    engine.refresh(&port).await.map_err(text)
}

#[tauri::command]
async fn restore(engine: State<'_, Engine>, port: String, id: String) -> Reply<()> {
    engine.restore(&port, &id).await.map_err(text)
}

#[tauri::command]
async fn import_sav(engine: State<'_, Engine>, port: String, path: PathBuf, target: String) -> Reply<()> {
    engine.import_sav(&port, &path, &target).await.map_err(text)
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
fn set_settings(engine: State<Engine>, settings: Settings) -> Reply<()> {
    engine.set_settings(settings).map_err(text)
}

/// Show the save library, one backup, or the link log in Finder / Explorer.
#[tauri::command]
fn reveal(app: tauri::AppHandle, engine: State<Engine>, what: String) -> Reply<()> {
    // Only paths the app itself chose, never one sent by the page.
    let path = match what.as_str() {
        "saves" => engine.library_dir().to_path_buf(),
        "log" => app.path().app_data_dir().map_err(text)?.join("link-log.txt"),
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
            let data = app.path().app_data_dir()?;
            let demo = matches!(source(), Source::Usb).then_some("").unwrap_or(" (demo)");
            let library = match demo {
                "" => app.path().document_dir()?.join("TI-Boy Link").join("Saves"),
                _ => data.join("Demo Saves"),
            };
            let engine = tauri::async_runtime::block_on(async {
                Engine::start(source(), &library, &data)
            })?;
            if !demo.is_empty() {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.set_title(&format!("TI-Boy Link{demo}"));
                }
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
            snapshot, host, join, leave, backup, refresh, restore, import_sav, export,
            send_files, install, receive, set_settings, reveal, quit, selftest_report
        ])
        .build(tauri::generate_context!())
        .expect("TI-Boy Link could not start")
        .run(|_, event| {
            if let RunEvent::ExitRequested { .. } = event {
                // Calculators are released when the process ends.
            }
        });
}
