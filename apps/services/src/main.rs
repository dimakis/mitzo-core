//! `mitzo-services`: the Mitzo application's services process (application
//! spec, `docs/app.md` sections 3.1 and 3.4; MVP 2 slice P1).
//!
//! ```text
//! mitzo-services serve --config FILE
//! ```
//!
//! `serve` reads `FILE` (see the `config` module), applies the services
//! schema's migrations — refusing to start against a store whose recorded
//! versions it does not know — starts every named service the file names,
//! and listens on the loopback control surface (see the `http` module).
//!
//! Stopping it stops no turn: each named service is stopped cleanly (its
//! feed session ends, its cursor stays), and nothing here has ever sent a
//! command to the kernel, in any name.

use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};

use mitzo_services::config::{self, Config};
use mitzo_services::http;
use mitzo_services::service::Registry;
use mitzo_services::stderr_diagnostics;
use mitzo_services::store::Store;

const USAGE: &str = "usage: mitzo-services serve --config FILE";

fn config_path(args: &[String]) -> Result<std::path::PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--config")
        .ok_or("--config is required")?;
    args.get(at + 1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "--config needs a file".into())
}

async fn serve(cfg: Config) -> Result<(), String> {
    let diag = stderr_diagnostics();
    let store = Store::postgres(cfg.database.clone(), diag.clone());
    // Refuses a store whose recorded versions this build does not know.
    store.migrate().await?;
    let mut registry = Registry::new(
        &cfg,
        cfg.timing(),
        store.clone(),
        tokio::runtime::Handle::current(),
        diag.clone(),
    );
    registry.start_all();
    for (name, _) in registry.statuses() {
        eprintln!("mitzo-services: {name} started");
    }
    let registry = Arc::new(Mutex::new(registry));
    let app = http::router(Arc::clone(&registry), store).into_make_service();
    let listener = tokio::net::TcpListener::bind(cfg.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.listen))?;
    eprintln!("mitzo-services: listening on {}", cfg.listen);
    let shutting_down = registry.clone();
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await;
    // Every named service is stopped cleanly and its thread joined, so a
    // stopped process leaves only stored cursors behind.
    tokio::task::spawn_blocking(move || {
        shutting_down
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .stop_all();
    })
    .await
    .map_err(|e| format!("stop the named services: {e}"))?;
    served.map_err(|e| format!("serve: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => config_path(&args)
            .and_then(|p| config::load(&p))
            .and_then(|cfg| {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("start the runtime: {e}"))?
                    .block_on(serve(cfg))
            }),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-services: {why}");
            ExitCode::FAILURE
        }
    }
}
