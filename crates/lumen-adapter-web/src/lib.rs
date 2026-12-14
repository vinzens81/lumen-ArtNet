//! Lumen's HTTP API (`/api/**`), the live WebSocket (`/ws`) and the web UI. Answers are DTOs of this crate; domain
//! objects are never serialized directly.

pub mod composition;
pub mod error;
pub mod json;
pub mod live;
pub mod movement;
pub mod output;
pub mod party;
pub mod playback;
pub mod project;
pub mod scene;
pub mod session;
pub mod system;
pub mod transfer;

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;

use lumen_application::access::AccessService;
use lumen_application::backup::BackupService;
use lumen_application::composition::CompositionService;
use lumen_application::events::StateEvents;
use lumen_application::health::{NodeService, NodeWatchService, OutputHealthService};
use lumen_application::library::{FixtureImport, FixtureLibrary, LibraryReloader};
use lumen_application::look::LookService;
use lumen_application::movement::{FigureService, MoveService};
use lumen_application::output::OutputEngine;
use lumen_application::party::{PartyMatrixService, PartyService};
use lumen_application::playback::{FaderService, PlaybackService};
use lumen_application::preset::PresetService;
use lumen_application::preview::PreviewService;
use lumen_application::project::{PatchService, ProjectService, StageService};
use lumen_application::quicksetup::QuickSetupService;
use lumen_application::scene::SceneService;
use lumen_application::transfer::TransferService;
use lumen_domain::time::Clock;

/// The use cases the web adapter calls, wired by the application.
pub struct Services {
    pub clock: Arc<dyn Clock>,
    pub events: Arc<StateEvents>,
    pub projects: Arc<ProjectService>,
    pub patch: Arc<PatchService>,
    pub stage: Arc<StageService>,
    pub transfer: Arc<TransferService>,
    pub library: Arc<FixtureLibrary>,
    pub library_reloader: Arc<LibraryReloader>,
    pub fixture_import: Arc<FixtureImport>,
    pub output: Arc<OutputEngine>,
    pub looks: Arc<LookService>,
    pub presets: Arc<PresetService>,
    pub compositions: Arc<CompositionService>,
    pub figures: Arc<FigureService>,
    pub moves: Arc<MoveService>,
    pub scenes: Arc<SceneService>,
    pub playback: Arc<PlaybackService>,
    pub faders: Arc<FaderService>,
    pub party: Arc<PartyService>,
    pub party_matrix: Arc<PartyMatrixService>,
    pub preview: Arc<PreviewService>,
    pub quick_setup: Arc<QuickSetupService>,
    pub access: Arc<AccessService>,
    pub backups: Arc<BackupService>,
    pub nodes: Arc<NodeService>,
    pub node_watch: Arc<NodeWatchService>,
    pub health: Arc<OutputHealthService>,
}

/// Settings of the web adapter.
#[derive(Debug, Clone)]
pub struct WebSettings {
    /// the built web UI (`index.html` and `assets/`); none = API only
    pub static_dir: Option<PathBuf>,
    /// port the server listens on, for the addresses shown to other devices
    pub port: u16,
}

#[derive(Clone)]
pub struct AppState {
    pub services: Arc<Services>,
    pub sessions: session::SharedSessions,
    pub settings: Arc<WebSettings>,
    pub live: Arc<live::Live>,
}

/// All routes of Lumen.
pub fn router(services: Arc<Services>, settings: WebSettings) -> Router {
    let live = live::Live::new(&services);
    let state = AppState { services, sessions: Arc::default(), settings: Arc::new(settings.clone()), live };
    let api = Router::new().merge(project::routes()).merge(system::routes()).merge(output::routes()).merge(composition::routes()).merge(scene::routes()).merge(playback::routes()).merge(party::routes()).merge(movement::routes()).merge(transfer::routes()).merge(live::routes())
        .route("/actuator/health", axum::routing::get(|| async { axum::Json(serde_json::json!({ "status": "UP" })) }));
    let mut app = api
        .layer(axum::middleware::from_fn_with_state(state.clone(), session::config_lock))
        .layer(axum::middleware::from_fn(session::sessions))
        .with_state(state);
    if let Some(dir) = settings.static_dir {
        app = app.fallback_service(static_files(dir));
    }
    app
}

/// The web UI. File names under `/assets/` carry a content hash, so those are cached forever; everything else is
/// revalidated on every load, otherwise browsers keep showing the old UI after an update.
fn static_files(dir: PathBuf) -> Router {
    use axum::http::{header, HeaderValue};
    use tower_http::services::{ServeDir, ServeFile};
    use tower_http::set_header::SetResponseHeaderLayer;
    let assets = Router::new().nest_service("/assets", ServeDir::new(dir.join("assets"))).layer(
        SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        ),
    );
    let rest = Router::new()
        .fallback_service(ServeDir::new(&dir).not_found_service(ServeFile::new(dir.join("index.html"))))
        .layer(SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, HeaderValue::from_static("no-cache")));
    assets.merge(rest)
}
