//! Restarting in the same process, as the desktop app does for "Switch to Network Only": the first server stops, a
//! second one opens the same database and listens on the same port again – now with network access.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::path::{Path, PathBuf};

use lumen_app::{Lumen, Settings};
use tokio::sync::oneshot;

fn settings(dir: &Path, port: u16, network_access: bool) -> Settings {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let values: BTreeMap<String, String> = [
        ("lumen.artnet.enabled", "false".to_string()),
        ("lumen.sacn.enabled", "false".to_string()),
        ("lumen.database-file", dir.join("lumen.sqlite").display().to_string()),
        ("lumen.backup.dir", dir.join("backups").display().to_string()),
        ("lumen.fixture-library-dir", root.join("fixture-types").display().to_string()),
        ("lumen.web-dir", String::new()),
        ("lumen.network-access", network_access.to_string()),
        ("server.port", port.to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    Settings::from_values(&values).unwrap()
}

/// A server in a thread with its own runtime, like the desktop app's; reports the chosen IP and the port.
fn run(settings: Settings, ready: std::sync::mpsc::Sender<(Ipv4Addr, u16)>, stop: oneshot::Receiver<()>) {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let lumen = Lumen::start(settings).unwrap();
        // the address Lumen chooses, but bound on this computer only: a test should not open a port to the network
        let chosen = lumen.address();
        let ip = match chosen.ip() {
            std::net::IpAddr::V4(ip) => ip,
            other => panic!("unexpected address {other}"),
        };
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, chosen.port())).await.unwrap();
        ready.send((ip, listener.local_addr().unwrap().port())).unwrap();
        lumen.serve(listener, async { let _ = stop.await; }).await.unwrap();
    });
}

fn get(port: u16, path: &str) -> String {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

#[test]
fn restarts_with_network_access_on_the_same_port_and_database() {
    let dir = std::env::temp_dir().join(format!("lumen-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);

    // first run: only on this computer, any free port
    let (ready, started) = std::sync::mpsc::channel();
    let (stop, stopped) = oneshot::channel();
    let settings_first = settings(&dir, 0, false);
    let first = std::thread::spawn(move || run(settings_first, ready, stopped));
    let (ip, port) = started.recv().unwrap();
    assert_eq!(ip, Ipv4Addr::LOCALHOST);
    let created = {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        let body = r#"{"name":"Before the restart"}"#;
        write!(
            stream,
            "POST /api/projects HTTP/1.1\r\nHost: 127.0.0.1\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    assert!(created.starts_with("HTTP/1.1 201") || created.starts_with("HTTP/1.1 200"), "{created}");
    stop.send(()).unwrap();
    first.join().unwrap();

    // second run: the same port and database, now for the whole network
    let (ready, started) = std::sync::mpsc::channel();
    let (stop, stopped) = oneshot::channel();
    let settings_second = settings(&dir, port, true);
    let second = std::thread::spawn(move || run(settings_second, ready, stopped));
    let (ip, again) = started.recv().unwrap();
    assert_eq!((ip, again), (Ipv4Addr::UNSPECIFIED, port));
    let projects = get(port, "/api/projects");
    assert!(projects.contains("Before the restart"), "{projects}");
    stop.send(()).unwrap();
    second.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
