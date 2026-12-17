//! Lumen as a desktop app: the server runs in this process, its web UI in a native window. Other devices (tablets,
//! phones) still connect over HTTP when network access is enabled.
//!
//! The start window asks how Lumen should run: with the whole interface in this window, or only in the network – no
//! interface here, network access on, the window just shows the addresses for tablets and phones. The answer can be
//! remembered (see [`start_mode`]).
//!
//! Closing the window quits Lumen like Lumen → Quit: both ask first, because the light output stops.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod setup;
mod start_mode;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use lumen_app::{Lumen, Settings};
use serde::Serialize;
use setup::DesktopSetup;
use start_mode::StartMode;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, LogicalSize, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;

const WINDOW: &str = "main";

/// The server running in the background – started once the start window knows how Lumen should run.
struct Server {
    setup: DesktopSetup,
    mode: Mutex<Option<StartMode>>,
    url: Mutex<Option<String>>,
    error: Mutex<Option<String>>,
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
    stopped: Mutex<Option<oneshot::Receiver<()>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    quit_confirmed: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Server {
    fn started(&self) -> bool {
        lock(&self.mode).is_some()
    }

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
                if let Some(url) = lock(&app.state::<Server>().url).clone() {
                    open(&url);
                }
            }
            "open-data" => open(&app.state::<Server>().setup.data_dir.display().to_string()),
            "ask-at-start" => ask_at_next_start(app),
            "network-only" => switch_to_network(app),
            "show-log" => open(&app.state::<Server>().setup.log_file().display().to_string()),
            "reload" => {
                if let Some(window) = app.get_webview_window(WINDOW) {
                    let _ = window.eval("location.reload()");
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![status, start, open_window, open_browser, quit_lumen])
        .setup(|app| {
            let setup = desktop_setup(app.handle());
            start_logging(&setup);
            let remembered = start_mode::remembered(&setup.data_dir);
            let (width, height) = match remembered {
                Some(StartMode::Window) => FULL,
                _ => START,
            };
            let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("index.html".into()))
                .title("Lumen")
                .inner_size(width, height)
                .min_inner_size(START.0, START.1)
                .center()
                .build()?;
            let (shutdown, stopped) = oneshot::channel();
            app.manage(Server {
                setup,
                mode: Mutex::new(None),
                url: Mutex::new(None),
                error: Mutex::new(None),
                shutdown: Mutex::new(Some(shutdown)),
                stopped: Mutex::new(Some(stopped)),
                thread: Mutex::new(None),
                quit_confirmed: AtomicBool::new(false),
            });
            if let Some(mode) = remembered {
                log::info!("Starting {} as remembered", describe(mode));
                start_server(app.handle(), mode).map_err(std::io::Error::other)?;
            }
            window.set_focus()?;
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the desktop app could not be built")
        .run(|app, event| match event {
            // before the choice, closing the start window quits: nothing runs yet
            RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { .. }, .. }
                if label == WINDOW && !app.state::<Server>().started() =>
            {
                quit(app)
            }
            RunEvent::WindowEvent { label, event: WindowEvent::CloseRequested { api, .. }, .. } if label == WINDOW => {
                // closing the window quits Lumen – after asking, because the light output stops
                api.prevent_close();
                ask_to_quit(app);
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
            &MenuItem::with_id(app, "network-only", "Switch to Network Only…", true, None::<&str>)?,
            &MenuItem::with_id(app, "ask-at-start", "Ask at Next Start", true, None::<&str>)?,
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

/// Size of the start window, and of the window with the whole interface.
const START: (f64, f64) = (640.0, 520.0);
const FULL: (f64, f64) = (1440.0, 900.0);

fn describe(mode: StartMode) -> &'static str {
    match mode {
        StartMode::Window => "Lumen with its window",
        StartMode::Network => "Lumen in the network only",
    }
}

/// Starts the server once; a second call (a double click in the start window) changes nothing.
fn start_server(app: &AppHandle, mode: StartMode) -> Result<(), String> {
    let server = app.state::<Server>();
    {
        let mut current = lock(&server.mode);
        if current.is_some() {
            return Ok(());
        }
        *current = Some(mode);
    }
    spawn_server(app, mode)
}

/// Runs the server in a thread of its own, with the shutdown signal prepared for it.
fn spawn_server(app: &AppHandle, mode: StartMode) -> Result<(), String> {
    let server = app.state::<Server>();
    let stopped = lock(&server.stopped).take().ok_or("Lumen was already started")?;
    let handle = app.clone();
    let setup = server.setup.clone();
    let thread = std::thread::Builder::new()
        .name("lumen-server".into())
        .spawn(move || run_server(handle, setup, mode, stopped))
        .map_err(|e| e.to_string())?;
    *lock(&server.thread) = Some(thread);
    Ok(())
}

/// Makes the window large and loads the interface from the running server.
fn show_interface(app: &AppHandle) {
    let Some(url) = lock(&app.state::<Server>().url).clone() else { return };
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.set_size(LogicalSize::new(FULL.0, FULL.1));
        let _ = window.set_min_size(Some(LogicalSize::new(960.0, 640.0)));
        let _ = window.center();
        if let Ok(parsed) = url.parse() {
            let _ = window.navigate(parsed);
        }
    }
    show_window(app);
}

/// The start window's page, shipped with the app (`ui/index.html`).
fn start_page() -> &'static str {
    if cfg!(target_os = "windows") { "http://tauri.localhost/index.html" } else { "tauri://localhost/index.html" }
}

/// Makes the window small again and shows the start page – in network mode the addresses for the other devices.
fn show_start_page(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.set_min_size(Some(LogicalSize::new(START.0, START.1)));
        let _ = window.set_size(LogicalSize::new(START.0, START.1));
        let _ = window.center();
        if let Ok(page) = start_page().parse() {
            let _ = window.navigate(page);
        }
    }
    show_window(app);
}

/// Lumen → Switch to Network Only: the server listens only on this computer in window mode, so it starts again with
/// network access – after asking, because the light on stage goes dark until the show is resumed.
fn switch_to_network(app: &AppHandle) {
    let server = app.state::<Server>();
    let mode = *lock(&server.mode);
    if mode == Some(StartMode::Network) {
        return show_start_page(app);
    }
    if mode.is_none() {
        return; // the start window still asks
    }
    show_window(app);
    let handle = app.clone();
    app.dialog()
        .message(
            "Lumen restarts so that tablets, phones and other computers can connect. The stage goes dark for a \
             moment: scene, keys and programmer start fresh – the show offers to resume at the last scene.",
        )
        .title("Switch to network only?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Restart in the Network".into(), "Cancel".into()))
        .show(move |restart| {
            if restart {
                restart_server(&handle, StartMode::Network);
            }
        });
}

/// Stops the running server and starts it again in the given mode; the start page shows the progress.
fn restart_server(app: &AppHandle, mode: StartMode) {
    log::info!("Restarting as {}", describe(mode));
    {
        let server = app.state::<Server>();
        *lock(&server.url) = None;
        *lock(&server.error) = None;
    }
    show_start_page(app);
    let handle = app.clone();
    // stopping waits for the server thread (up to a few seconds): not on the main thread
    let spawned = std::thread::Builder::new().name("lumen-restart".into()).spawn(move || {
        let server = handle.state::<Server>();
        server.stop();
        let (shutdown, stopped) = oneshot::channel();
        *lock(&server.shutdown) = Some(shutdown);
        *lock(&server.stopped) = Some(stopped);
        // set directly, never empty in between: the start page would ask again
        *lock(&server.mode) = Some(mode);
        if let Err(e) = spawn_server(&handle, mode) {
            *lock(&server.error) = Some(e);
        }
    });
    if let Err(e) = spawned {
        *lock(&app.state::<Server>().error) = Some(format!("Cannot restart Lumen: {e}"));
    }
}

fn ask_at_next_start(app: &AppHandle) {
    let data_dir = app.state::<Server>().setup.data_dir.clone();
    let (title, message) = match start_mode::forget(&data_dir) {
        Ok(()) => (
            "Lumen asks at the next start",
            "The next start shows the start window again: with the window or in the network only.",
        ),
        Err(e) => {
            log::warn!("Cannot forget the start choice: {e}");
            ("Cannot change the start", "The remembered choice could not be removed – see the log.")
        }
    };
    app.dialog().message(message).title(title).kind(MessageDialogKind::Info).show(|_| {});
}

/// What the start window shows.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    /// choose, starting, running or failed
    phase: &'static str,
    /// window or network, once chosen
    mode: Option<&'static str>,
    /// this computer's address of the running server
    url: Option<String>,
    /// addresses other devices can use (network only)
    urls: Vec<String>,
    error: Option<String>,
    log: String,
}

#[tauri::command]
fn status(server: State<'_, Server>) -> Status {
    let mode = *lock(&server.mode);
    let url = lock(&server.url).clone();
    let error = lock(&server.error).clone();
    let phase = match (mode, &url, &error) {
        (_, _, Some(_)) => "failed",
        (None, _, _) => "choose",
        (Some(_), None, _) => "starting",
        (Some(_), Some(_), _) => "running",
    };
    let port = url.as_deref().and_then(|u| u.trim_end_matches('/').rsplit(':').next()).and_then(|p| p.parse().ok());
    let urls = match (mode, port) {
        (Some(StartMode::Network), Some(port)) => lumen_app::network_urls(port),
        _ => vec![],
    };
    Status { phase, mode: mode.map(StartMode::as_str), url, urls, error, log: server.setup.log_file().display().to_string() }
}

#[tauri::command]
fn start(app: AppHandle, mode: String, remember: bool) -> Result<(), String> {
    let mode = StartMode::parse(&mode).ok_or_else(|| format!("Unknown start mode '{mode}'"))?;
    if remember {
        let data_dir = &app.state::<Server>().setup.data_dir;
        if let Err(e) = start_mode::remember(data_dir, mode) {
            log::warn!("Cannot remember the start choice: {e}");
        }
    }
    log::info!("Starting {}", describe(mode));
    start_server(&app, mode)
}

/// In network mode: the whole interface in this window after all.
#[tauri::command]
fn open_window(app: AppHandle) {
    show_interface(&app);
}

#[tauri::command]
fn open_browser(server: State<'_, Server>) {
    if let Some(url) = lock(&server.url).clone() {
        open(&url);
    }
}

#[tauri::command]
fn quit_lumen(app: AppHandle) {
    ask_to_quit(&app);
}

fn ask_to_quit(app: &AppHandle) {
    let running = lock(&app.state::<Server>().url).is_some();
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

/// Data and log folders in the user's home folder, the same as in the Java version.
fn desktop_setup(app: &AppHandle) -> DesktopSetup {
    match app.path().home_dir() {
        Ok(home) => DesktopSetup::for_user(&home, std::env::consts::OS),
        Err(_) => DesktopSetup { data_dir: PathBuf::from("data"), log_dir: PathBuf::from("logs") },
    }
}

/// Folder with the web UI and the shipped fixture profiles: `Contents/Resources` in the Mac app, next to the program
/// on Windows and in the portable Linux archive, `/usr/lib/Lumen` from the deb; the project folder when started with
/// `cargo run`.
fn resources() -> PathBuf {
    let program = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
    program
        .into_iter()
        .flat_map(|dir| ["../Resources", ".", "../lib/Lumen"].map(|place| dir.join(place)))
        .find(|dir| dir.join("fixture-types").is_dir() && dir.join("web/index.html").is_file())
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."))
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

fn run_server(app: AppHandle, setup: DesktopSetup, mode: StartMode, stopped: oneshot::Receiver<()>) {
    let resources = resources();
    // the start window shows the message (it is still showing: the interface replaces it only once the server runs)
    let failed = |message: String| {
        log::error!("Lumen could not start: {message}");
        *lock(&app.state::<Server>().error) = Some(message);
        show_window(&app);
    };
    let profiles = match setup.prepare(&resources.join("fixture-types")) {
        Ok(profiles) => profiles,
        Err(e) => return failed(format!("{} could not be prepared: {e}", setup.data_dir.display())),
    };
    keep_awake();
    let mut defaults = setup.settings();
    defaults.insert("lumen.web-dir".into(), web_dir(&resources).display().to_string());
    let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a.starts_with("--")).collect();
    if mode == StartMode::Network {
        // after the arguments, so it holds: without network access, nobody could operate Lumen
        args.push("--lumen.network-access=true".into());
    }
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
        *lock(&app.state::<Server>().url) = Some(url);
        if mode == StartMode::Window {
            show_interface(&app);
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
