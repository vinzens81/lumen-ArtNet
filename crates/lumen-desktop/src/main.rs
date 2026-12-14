//! Lumen as a desktop app: the server runs in this process, its web UI in a native window. Other devices (tablets,
//! phones) still connect over HTTP when network access is enabled.
//!
//! Closing the window keeps Lumen running – the light must not go out because a window was closed; the Dock icon
//! brings the window back. Quitting asks first, because the light output stops.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod setup;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use lumen_app::{Lumen, Settings};
use setup::DesktopSetup;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Manager, RunEvent, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;

const WINDOW: &str = "main";

/// The server running in the background.
struct Server {
    setup: DesktopSetup,
    url: Mutex<Option<String>>,
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    quit_confirmed: AtomicBool,
}

impl Server {
    /// Stops the server and waits (at most a few seconds) until output and discovery are closed.
    fn stop(&self) {
        if let Some(shutdown) = self.shutdown.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .menu(menu)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quit" => ask_to_quit(app),
            "open-browser" => {
                if let Some(url) = app.state::<Server>().url.lock().unwrap_or_else(|e| e.into_inner()).clone() {
                    open(&url);
                }
            }
            "open-data" => open(&app.state::<Server>().setup.data_dir.display().to_string()),
            "show-log" => open(&app.state::<Server>().setup.log_file().display().to_string()),
            "reload" => {
                if let Some(window) = app.get_webview_window(WINDOW) {
                    let _ = window.eval("location.reload()");
                }
            }
            _ => {}
        })
        .setup(|app| {
            let setup = desktop_setup(app.handle());
            start_logging(&setup);
            let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("index.html".into()))
                .title("Lumen")
                .inner_size(1440.0, 900.0)
                .min_inner_size(960.0, 640.0)
                .build()?;
            let (shutdown, stopped) = oneshot::channel();
            app.manage(Server {
                setup: setup.clone(),
                url: Mutex::new(None),
                shutdown: Mutex::new(Some(shutdown)),
                thread: Mutex::new(None),
                quit_confirmed: AtomicBool::new(false),
            });
            let handle = app.handle().clone();
            let thread = std::thread::Builder::new()
                .name("lumen-server".into())
                .spawn(move || run_server(handle, setup, stopped))?;
            *app.state::<Server>().thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(thread);
            window.set_focus()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the desktop app could not be built")
        .run(|app, event| match event {
            RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { api, .. }, .. } if label == WINDOW => {
                api.prevent_close();
                if let Some(window) = app.get_webview_window(WINDOW) {
                    let _ = window.hide();
                }
            }
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => show_window(app),
            RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none() && !app.state::<Server>().quit_confirmed.load(Ordering::SeqCst) {
                    api.prevent_exit();
                    ask_to_quit(app);
                }
            }
            RunEvent::Exit => app.state::<Server>().stop(),
            _ => {}
        });
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let app_menu = Submenu::with_items(
        app,
        "Lumen",
        true,
        &[
            &PredefinedMenuItem::about(app, Some("About Lumen"), None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "quit", "Quit Lumen", true, Some("CmdOrCtrl+Q"))?,
        ],
    )?;
    // the edit menu gives copy and paste their shortcuts in the web view
    let edit = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let view = Submenu::with_items(
        app,
        "View",
        true,
        &[
            &MenuItem::with_id(app, "reload", "Reload", true, Some("CmdOrCtrl+R"))?,
            &PredefinedMenuItem::fullscreen(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(app, "open-browser", "Open in Browser", true, None::<&str>)?,
            &MenuItem::with_id(app, "open-data", "Open Data Folder", true, None::<&str>)?,
            &MenuItem::with_id(app, "show-log", "Show Log", true, None::<&str>)?,
        ],
    )?;
    let window = Submenu::with_items(
        app,
        "Window",
        true,
        &[&PredefinedMenuItem::minimize(app, None)?, &PredefinedMenuItem::close_window(app, None)?],
    )?;
    Menu::with_items(app, &[&app_menu, &edit, &view, &window])
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn ask_to_quit(app: &AppHandle) {
    let running = app.state::<Server>().url.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    if !running {
        quit(app);
        return;
    }
    show_window(app);
    let handle = app.clone();
    app.dialog()
        .message("The light output stops – devices keep or lose the last look, depending on the device.")
        .title("Quit Lumen?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Quit".into(), "Cancel".into()))
        .show(move |quit_now| {
            if quit_now {
                quit(&handle);
            }
        });
}

fn quit(app: &AppHandle) {
    let server = app.state::<Server>();
    server.quit_confirmed.store(true, Ordering::SeqCst);
    server.stop();
    app.exit(0);
}

/// Data and log folders: those of the Java version on macOS, the platform's app folders elsewhere.
fn desktop_setup(app: &AppHandle) -> DesktopSetup {
    if cfg!(target_os = "macos")
        && let Some(home) = std::env::var_os("HOME")
    {
        return DesktopSetup::for_user(Path::new(&home));
    }
    let paths = app.path();
    DesktopSetup {
        data_dir: paths.app_data_dir().unwrap_or_else(|_| PathBuf::from("data")),
        log_dir: paths.app_log_dir().unwrap_or_else(|_| PathBuf::from("logs")),
    }
}

/// Folder with the web UI and the shipped fixture profiles: `Contents/Resources` in the Mac app, the project
/// folder when started with `cargo run`.
fn resources() -> PathBuf {
    let bundled = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("../Resources")));
    match bundled {
        Some(dir) if dir.join("fixture-types").is_dir() => dir,
        _ => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."),
    }
}

/// Writes the log to the log file and, when started from a terminal, to it as well.
fn start_logging(setup: &DesktopSetup) {
    struct Both(Option<std::fs::File>);
    impl Write for Both {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if let Some(file) = &mut self.0 {
                let _ = file.write_all(buf);
            }
            let _ = std::io::stderr().write_all(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            if let Some(file) = &mut self.0 {
                let _ = file.flush();
            }
            Ok(())
        }
    }
    let _ = std::fs::create_dir_all(&setup.log_dir);
    let file = std::fs::OpenOptions::new().create(true).append(true).open(setup.log_file()).ok();
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_target(false)
        .target(env_logger::Target::Pipe(Box::new(Both(file))))
        .try_init();
}

fn run_server(app: AppHandle, setup: DesktopSetup, stopped: oneshot::Receiver<()>) {
    let resources = resources();
    let failed = |message: String| {
        log::error!("Lumen could not start: {message}");
        let log_file = setup.log_file().display().to_string();
        if let Some(window) = app.get_webview_window(WINDOW) {
            let script = format!(
                "window.lumenFailed({}, {})",
                serde_json_string(&message),
                serde_json_string(&log_file)
            );
            let _ = window.eval(&script);
        }
        show_window(&app);
    };
    let profiles = match setup.prepare(&resources.join("fixture-types")) {
        Ok(profiles) => profiles,
        Err(e) => return failed(format!("{} could not be prepared: {e}", setup.data_dir.display())),
    };
    keep_awake();
    let mut defaults = setup.settings();
    defaults.insert("lumen.web-dir".into(), web_dir(&resources).display().to_string());
    let args: Vec<String> = std::env::args().skip(1).filter(|a| a.starts_with("--")).collect();
    let settings = match Settings::from_args_with(defaults, &args) {
        Ok(settings) => settings,
        Err(e) => return failed(format!("Invalid settings: {e}")),
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => return failed(e.to_string()),
    };
    runtime.block_on(async {
        let lumen = match Lumen::start(settings) {
            Ok(lumen) => lumen,
            Err(e) => return failed(e.message()),
        };
        if !profiles.copied.is_empty() {
            log::info!("Copied {} fixture profiles to {}", profiles.copied.len(), setup.fixture_library().display());
        }
        if !profiles.updated.is_empty() {
            log::info!("Updated shipped fixture profiles {:?}", profiles.updated);
        }
        if !profiles.kept.is_empty() {
            log::info!(
                "Kept your changed fixture profiles {:?} – the new shipped versions lie next to them as *{}",
                profiles.kept,
                setup::SHIPPED_SUFFIX
            );
        }
        let address = lumen.address();
        let listener = match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => listener,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                lumen.stop();
                return failed(format!(
                    "Port {} is already in use – is Lumen already running (e.g. via run.sh)?",
                    address.port()
                ));
            }
            Err(e) => {
                lumen.stop();
                return failed(e.to_string());
            }
        };
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(address.port());
        let url = format!("http://127.0.0.1:{port}/");
        *app.state::<Server>().url.lock().unwrap_or_else(|e| e.into_inner()) = Some(url.clone());
        if let (Some(window), Ok(parsed)) = (app.get_webview_window(WINDOW), url.parse()) {
            let _ = window.navigate(parsed);
        }
        if let Err(e) = lumen.serve(listener, async { let _ = stopped.await; }).await {
            log::error!("Server stopped: {e}");
        }
    });
}

fn web_dir(resources: &Path) -> PathBuf {
    let bundled = resources.join("web");
    if bundled.join("index.html").is_file() { bundled } else { resources.join("lumen-frontend/dist") }
}

/// A JavaScript string literal.
fn serde_json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Keeps the Mac from sleeping while Lumen runs (the display may still sleep).
fn keep_awake() {
    if cfg!(target_os = "macos")
        && let Err(e) = std::process::Command::new("caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn()
    {
        log::warn!("Cannot keep the Mac awake: {e}");
    }
}

/// Opens a URL, file or folder with the system's default program.
fn open(target: &str) {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(target).spawn() {
        log::warn!("Cannot open {target}: {e}");
    }
}
