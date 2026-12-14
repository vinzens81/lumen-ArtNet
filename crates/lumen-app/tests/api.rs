//! The wired server in-process: Art-Net and sACN off, a fresh database in a temporary folder.

use std::collections::BTreeMap;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use lumen_app::{Lumen, Settings};
use serde_json::{json, Value};
use tower::ServiceExt;

fn lumen(name: &str) -> (Lumen, PathBuf) {
    let dir = std::env::temp_dir().join(format!("lumen-api-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let values: BTreeMap<String, String> = [
        ("lumen.artnet.enabled", "false".to_string()),
        ("lumen.sacn.enabled", "false".to_string()),
        ("lumen.database-file", dir.join("lumen.db").display().to_string()),
        ("lumen.backup.dir", dir.join("backups").display().to_string()),
        ("lumen.fixture-library-dir", root.join("fixture-types").display().to_string()),
        ("lumen.web-dir", String::new()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    (Lumen::start(Settings::from_values(&values).unwrap()).unwrap(), dir)
}

async fn call(app: &axum::Router, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    let request = Request::builder().method(method).uri(path).header("content-type", "application/json");
    let request = request.body(body.map_or(Body::empty(), |b| Body::from(b.to_string()))).unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_show_from_project_to_go() {
    let (lumen, dir) = lumen("show");
    let app = lumen.router(8080);

    let (status, health) = call(&app, "GET", "/actuator/health", None).await;
    assert_eq!((status, health), (StatusCode::OK, json!({ "status": "UP" })));

    let (status, project) = call(&app, "POST", "/api/projects", Some(json!({ "name": "Hamlet" }))).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(project["active"], true);
    let id = project["id"].as_i64().unwrap();

    let (status, _) = call(&app, "POST", &format!("/api/projects/{id}/universes"), Some(json!({ "number": 1 }))).await;
    assert_eq!(status, StatusCode::CREATED);
    let fixture = json!({ "name": "Dimmer", "fixtureTypeId": "diy-esp8266-artnet-dimmer", "mode": "1ch", "universeId": 1, "address": 1 });
    let (status, _) = call(&app, "POST", &format!("/api/projects/{id}/fixtures"), Some(fixture)).await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, values) = call(&app, "PATCH", "/api/programmer/fixtures/1", Some(json!({ "dimmer": 0.5 }))).await;
    assert_eq!((status, values), (StatusCode::OK, json!({ "dimmer": 0.5 })));
    let (status, dmx) = call(&app, "GET", "/api/output/universes/1/dmx", None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dmx["values"][0], 128);

    let (status, problem) = call(&app, "POST", &format!("/api/projects/{id}/fixtures"), Some(json!({ "name": "x" }))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(problem["errors"].as_array().unwrap().len() >= 3, "{problem}");

    let (status, export) = call(&app, "GET", &format!("/api/projects/{id}/export"), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(export["format"], "lumen-project");
    let (status, imported) = call(&app, "POST", "/api/projects/import", Some(export)).await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(imported["name"], "Hamlet (imported)");

    let (status, mode) = call(&app, "PUT", "/api/mode", Some(json!({ "mode": "show" }))).await;
    assert_eq!((status, mode), (StatusCode::OK, json!({ "mode": "show" })));
    let (status, _) = call(&app, "PATCH", "/api/programmer/fixtures/1", Some(json!({ "dimmer": 1 }))).await;
    assert!(status.is_client_error(), "programmer must be locked in show mode, was {status}");

    lumen.stop();
    let _ = std::fs::remove_dir_all(dir);
}
