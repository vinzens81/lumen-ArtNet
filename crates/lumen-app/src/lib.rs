//! Lumen server: wires the use cases with SQLite, the fixture library, Art-Net, sACN and the web adapter, and runs
//! the HTTP server. Used by the `lumen` binary and by the desktop app.

pub mod config;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Weak};

use lumen_adapter_artnet::{ArtNetDiscovery, ArtNetOutput, ArtNetSettings, SystemNetworks};
use lumen_adapter_library_yaml::{LibraryDirectoryWatcher, YamlFixtureTypeFiles, YamlFixtureTypeSource};
use lumen_adapter_sacn::{SacnOutputPort, SacnSettings};
use lumen_adapter_sqlite::{SqliteBackups, SqliteStore};
use lumen_adapter_web::{router, Services, WebSettings};
use lumen_application::access::AccessService;
use lumen_application::backup::BackupService;
use lumen_application::composition::CompositionService;
use lumen_application::error::{AppError, AppResult};
use lumen_application::events::{PatchListeners, StateEvents, StateTopic};
use lumen_application::health::{LocalNetworks, NoNetwork, NodeDirectory, NodeService, NodeWatchService, OutputHealthService};
use lumen_application::library::{FixtureImport, FixtureLibrary, LibraryReloader};
use lumen_application::look::LookService;
use lumen_application::movement::{FigureService, MoveService};
use lumen_application::output::{keep_operating_mode, CombinedOutput, DmxOutput, OutputEngine, RenderLoop};
use lumen_application::party::{ModeSource, PartyMatrixService, PartyService};
use lumen_application::playback::{BackgroundWriter, FaderService, PlaybackService};
use lumen_application::preset::PresetService;
use lumen_application::preview::PreviewService;
use lumen_application::project::{PatchService, ProjectService, Projects, StageService};
use lumen_application::quicksetup::QuickSetupService;
use lumen_application::scene::SceneService;
use lumen_application::store::{Db, Store};
use lumen_application::transfer::TransferService;
use lumen_domain::output::OperatingMode;
use lumen_domain::time::{Clock, SystemClock};
use lumen_domain::IssueSeverity;

pub use config::Settings;
/// Addresses other devices in the network can use to reach a server on the given port.
pub use lumen_adapter_web::system::network_urls;

/// A wired Lumen: the services and what has to be stopped at the end.
pub struct Lumen {
    pub settings: Settings,
    pub services: Arc<Services>,
    render_loop: Arc<RenderLoop>,
    discovery: Option<Arc<ArtNetDiscovery>>,
    sacn: Option<Arc<SacnOutputPort>>,
    _watcher: LibraryDirectoryWatcher,
}

fn internal(what: &str, error: impl std::fmt::Display) -> AppError {
    AppError::Internal(format!("{what}: {error}"))
}

impl Lumen {
    /// Opens the database, loads the fixture library, starts output, discovery and the render loop.
    pub fn start(settings: Settings) -> AppResult<Self> {
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let events = Arc::new(StateEvents::new());

        // persistence
        if let Some(dir) = settings.database_file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| internal("Data folder not created", e))?;
        }
        let sqlite = Arc::new(SqliteStore::open(&settings.database_file)?);
        log::info!("Project database: {}", absolute(&settings.database_file));
        let store: Arc<dyn Store> = sqlite.clone();
        let db = Db::new(store);
        let projects = Projects::new(db.clone());

        // fixture library
        let library = Arc::new(FixtureLibrary::new(Box::new(YamlFixtureTypeSource::new(&settings.fixture_library_dir))));
        library.reload();
        log::info!(
            "Fixture library loaded from '{}': {} fixture types",
            absolute(&settings.fixture_library_dir),
            library.fixture_types().len()
        );
        for issue in library.issues() {
            let type_id = issue.fixture_type_id.as_ref().map(|id| format!(" [{id}]")).unwrap_or_default();
            match issue.severity {
                IssueSeverity::Error => log::error!("{}{type_id}: {}", issue.source, issue.message),
                _ => log::warn!("{}{type_id}: {}", issue.source, issue.message),
            }
        }

        // network: Art-Net discovery and output, sACN output
        let networks: Arc<dyn LocalNetworks> = Arc::new(SystemNetworks::new());
        let artnet = ArtNetSettings {
            bind_address: settings.artnet.bind_address,
            port: settings.artnet.port,
            broadcast_address: settings.artnet.broadcast_address,
            listen_port: settings.artnet.listen_port,
            poll_interval: settings.artnet.poll_interval,
        };
        let (discovery, directory): (Option<Arc<ArtNetDiscovery>>, Arc<dyn NodeDirectory>) = if settings.artnet.enabled {
            let weak_events = Arc::downgrade(&events);
            let discovery = ArtNetDiscovery::new(
                artnet.clone(),
                networks.clone(),
                clock.clone(),
                Box::new(move || {
                    if let Some(events) = weak_events.upgrade() {
                        events.publish(StateTopic::Nodes);
                    }
                }),
            );
            discovery.start();
            log::info!(
                "Art-Net discovery: ArtPoll every {:?} to {} and the local networks, listening on port {}",
                artnet.poll_interval,
                artnet.broadcast_address,
                artnet.listen_port
            );
            (Some(discovery.clone()), discovery)
        } else {
            (None, Arc::new(NoNetwork))
        };
        let mut outputs: Vec<Arc<dyn DmxOutput>> = vec![];
        if settings.artnet.enabled {
            log::info!(
                "Art-Net output from {} to port {}, broadcast address {}",
                artnet.bind_address,
                artnet.port,
                artnet.broadcast_address
            );
            let output = ArtNetOutput::new(artnet.clone(), directory.clone(), networks.clone(), clock.clone())
                .map_err(|e| internal("Art-Net output could not be opened", e))?;
            outputs.push(Arc::new(output));
        } else {
            log::info!("Art-Net output is disabled");
        }
        let sacn = if settings.sacn.enabled {
            let sacn_settings = SacnSettings {
                bind_address: settings.sacn.bind_address,
                port: settings.sacn.port,
                source_name: settings.sacn.source_name.clone(),
                cid: settings.sacn_cid(),
                discovery_interval: std::time::Duration::from_secs(10),
            };
            log::info!(
                "sACN output from {} to port {} as \"{}\"",
                sacn_settings.bind_address,
                sacn_settings.port,
                sacn_settings.source_name
            );
            let port = Arc::new(
                SacnOutputPort::new(sacn_settings, networks.clone(), clock.clone())
                    .map_err(|e| internal("sACN output could not be opened", e))?,
            );
            outputs.push(port.clone());
            Some(port)
        } else {
            log::info!("sACN output is disabled");
            None
        };
        let dmx: Arc<dyn DmxOutput> = Arc::new(CombinedOutput(outputs));

        // output engine and the layers on top of it
        let output = Arc::new(OutputEngine::new(projects.clone(), library.clone(), dmx.clone(), events.clone(), clock.clone()));
        let patch = Arc::new(PatchListeners::default());
        {
            let engine = Arc::downgrade(&output);
            patch.add(move || {
                if let Some(engine) = engine.upgrade() {
                    engine.patch_changed();
                }
            });
        }
        output.patch_changed();
        keep_operating_mode(&output, &db, &events);
        log::info!("Operating mode: {}", output.mode().id());
        let mode: ModeSource = {
            let engine: Weak<OutputEngine> = Arc::downgrade(&output);
            Arc::new(move || engine.upgrade().map_or(OperatingMode::Setup, |e| e.mode()))
        };

        let playback_writer = Arc::new(BackgroundWriter::new("lumen-playback-state"));
        let playback = PlaybackService::new(projects.clone(), clock.clone(), events.clone(), playback_writer);
        output.add_layer_source(playback.clone());
        if let Some(scene_id) = playback.status().resume_scene_id {
            if output.mode() == OperatingMode::Show {
                match playback.resume() {
                    Ok(_) => log::info!("Show resumed at scene id {scene_id} after the restart"),
                    Err(e) => log::warn!("Show not resumed: {e}"),
                }
            } else {
                log::info!("Show can be resumed at scene id {scene_id}");
            }
        }
        let preview = PreviewService::new(projects.clone(), mode.clone(), clock.clone(), events.clone());
        output.add_layer_source(preview.clone());
        let party = PartyService::new(projects.clone(), mode.clone(), clock.clone(), events.clone());
        output.add_layer_source(party.clone());

        let render_loop = {
            let engine = output.clone();
            Arc::new(RenderLoop::new(Arc::new(move || engine.tick()), settings.output_rate_hz)?)
        };
        render_loop.start();
        log::info!("Render loop running at {} Hz", settings.output_rate_hz);

        let node_watch = NodeWatchService::new(projects.clone(), directory.clone(), clock.clone(), &events);
        let health = {
            let engine = Arc::downgrade(&output);
            let watch = Arc::downgrade(&node_watch);
            OutputHealthService::new(
                render_loop.clone(),
                dmx,
                Box::new(move || engine.upgrade().map_or(0, |e| e.universe_count())),
                Box::new(move || watch.upgrade().map(|w| w.check()).unwrap_or_default()),
                events.clone(),
            )
        };
        health.start();

        // library reloads
        let reloader = Arc::new(LibraryReloader::new(library.clone(), patch.clone(), events.clone()));
        let fixture_import = Arc::new(FixtureImport::new(
            Box::new(YamlFixtureTypeFiles::new(&settings.fixture_library_dir)),
            library.clone(),
            reloader.clone(),
            Box::new(|| chrono::Local::now().format("%Y-%m-%d").to_string()),
        ));
        let watcher = {
            let reloader = Arc::downgrade(&reloader);
            LibraryDirectoryWatcher::start(
                settings.fixture_library_dir.clone(),
                settings.fixture_library_watch_interval,
                move || {
                    if let Some(reloader) = reloader.upgrade() {
                        reloader.reload();
                    }
                },
            )
        };

        // backups and access
        let backups = Arc::new(SqliteBackups::new(sqlite, settings.backup_dir.clone(), settings.backup_keep));
        log::info!("Database backups: {} (keeping {})", absolute(&settings.backup_dir), settings.backup_keep);
        let backup = BackupService::new(
            backups,
            projects.clone(),
            mode.clone(),
            Arc::new(BackgroundWriter::new("lumen-backup")),
            &events,
        );
        backup.backup_in_background("startup");
        let access = AccessService::new(db.clone(), mode.clone(), clock.clone(), events.clone(), settings.network_access);
        log::info!("Configuration PIN: {}", if access.pin_set() { "set" } else { "not set" });

        let looks = Arc::new(LookService::new(projects.clone(), output.clone(), events.clone(), clock.clone()));
        let compositions = Arc::new(CompositionService::new(projects.clone(), library.clone(), output.clone(), events.clone()));
        let moves = Arc::new(MoveService::new(projects.clone(), library.clone(), output.clone(), events.clone()));
        let party_matrix = Arc::new(PartyMatrixService::new(projects.clone(), events.clone()));
        let services = Arc::new(Services {
            clock: clock.clone(),
            events: events.clone(),
            projects: Arc::new(ProjectService::new(projects.clone(), clock.clone(), patch.clone())),
            patch: Arc::new(PatchService::new(projects.clone(), library.clone(), patch.clone())),
            stage: Arc::new(StageService::new(projects.clone(), patch.clone(), events.clone())),
            transfer: Arc::new(TransferService::new(projects.clone(), clock.clone(), patch.clone())),
            library: library.clone(),
            library_reloader: reloader,
            fixture_import,
            output: output.clone(),
            presets: Arc::new(PresetService::new(projects.clone(), output.clone(), events.clone())),
            scenes: Arc::new(SceneService::new(projects.clone(), looks.clone(), output.clone(), events.clone())),
            looks,
            quick_setup: Arc::new(QuickSetupService::new(
                projects.clone(),
                library,
                compositions.clone(),
                moves.clone(),
                party_matrix.clone(),
                events.clone(),
            )),
            compositions,
            figures: Arc::new(FigureService::new(projects.clone(), events.clone())),
            moves,
            playback,
            faders: Arc::new(FaderService::new(projects.clone(), events.clone())),
            party,
            party_matrix,
            preview,
            access,
            backups: backup,
            nodes: Arc::new(NodeService::new(directory, networks, clock)),
            node_watch,
            health,
        });
        Ok(Self { settings, services, render_loop, discovery, sacn, _watcher: watcher })
    }

    /// The address to listen on: everywhere when network access is enabled, otherwise the configured one.
    pub fn address(&self) -> SocketAddr {
        let access = &self.services.access;
        let ip = if access.network_access_active() {
            log::warn!("Network access is enabled: other devices can connect to Lumen");
            Ipv4Addr::UNSPECIFIED
        } else {
            self.settings.address
        };
        SocketAddr::from((ip, self.settings.port))
    }

    /// The HTTP API, the live socket and the web UI.
    pub fn router(&self, port: u16) -> axum::Router {
        let web_dir = self.settings.web_dir.clone().filter(|dir| {
            let found = dir.join("index.html").is_file();
            if !found {
                log::warn!("No web UI in '{}' – build the frontend first; the API works without it", absolute(dir));
            }
            found
        });
        router(self.services.clone(), WebSettings { static_dir: web_dir, port })
    }

    /// Serves until `shutdown` completes, then stops output and discovery.
    pub async fn serve(self, listener: tokio::net::TcpListener, shutdown: impl Future<Output = ()> + Send + 'static) -> std::io::Result<()> {
        let port = listener.local_addr()?.port();
        log::info!("Lumen is running on http://{}", listener.local_addr()?);
        let app = self.router(port);
        let result = axum::serve(listener, app).with_graceful_shutdown(shutdown).await;
        self.stop();
        result
    }

    /// Stops the render loop (the last frame stays on the nodes), discovery and the output measurement.
    pub fn stop(&self) {
        self.services.health.stop();
        self.render_loop.stop();
        if let Some(discovery) = &self.discovery {
            discovery.stop();
        }
        if let Some(sacn) = &self.sacn {
            sacn.close();
        }
        log::info!("Lumen stopped");
    }
}

fn absolute(path: &std::path::Path) -> String {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()).display().to_string()
}
