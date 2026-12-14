//! `lumen [--config=<file>] [--name=value …]` – starts the Lumen server. See [`lumen_app::config`] for the settings.

use lumen_app::{Lumen, Settings};

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).format_target(false).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("Usage: lumen [--config=<file>] [--name=value …]\n\nSettings, e.g. --server.port=8099, --lumen.artnet.enabled=false, --lumen.database-file=data/test.db.\nWithout --config, {} is read if it exists.", lumen_app::config::DEFAULT_FILE);
        return;
    }
    let settings = match Settings::from_args(&args) {
        Ok(settings) => settings,
        Err(e) => {
            eprintln!("Invalid settings: {e}");
            std::process::exit(2);
        }
    };
    let runtime = tokio::runtime::Runtime::new().expect("no async runtime");
    let result = runtime.block_on(async {
        let lumen = Lumen::start(settings).map_err(|e| e.message())?;
        let address = lumen.address();
        let listener = tokio::net::TcpListener::bind(address).await.map_err(|e| format!("Port {} is not free: {e}", address.port()))?;
        let shutdown = async {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                let mut terminate = signal(SignalKind::terminate()).expect("no signal handling");
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
        };
        lumen.serve(listener, shutdown).await.map_err(|e| e.to_string())
    });
    if let Err(e) = result {
        log::error!("{e}");
        std::process::exit(1);
    }
}
