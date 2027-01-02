//! `mitzo-services`: the Mitzo application's services process (application
//! spec, `docs/app.md` sections 3.1 and 3.4; MVP 2 slice P1).
//!
//! ```text
//! mitzo-services serve --config FILE
//! mitzo-services check --config FILE
//! mitzo-services tools [--config FILE]
//! ```
//!
//! `serve` first runs itself again with a clean environment and no
//! inherited descriptor (see the `boundary` module). It then reads `FILE`
//! (see the `config` module), applies the services schema's migrations —
//! refusing to start against a store whose recorded versions it does not
//! know — starts every named service the file names, and listens on the
//! loopback control surface (see the `http` module).
//!
//! If `FILE` has `provider.inbox`, it also sends the session inbox's rows to
//! the kernel, as turns and steers (see the `inbox` module).
//!
//! Stopping it stops no turn. What sends the inbox's rows is stopped first, and
//! then each named service, cleanly: its connection ends and its cursor stays.
//! A command that had no answer by then is repeated exactly by the next start.
//!
//! `check` says what `FILE` sets up, and fails if the publication, the
//! documents new chats start with or the web setting it names cannot be used
//! (see the `check` module). It starts nothing.
//!
//! `tools` prints the table of Mitzo's own tools (see the `tools` module) as
//! `kerneld.json` takes it, in `mitzo_tools` of a `launcher.harnesses` entry:
//! those that `FILE` sets up, or all of them without one.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;

use mitzo_services::boundary;
use mitzo_services::channel::{self, Channel, Server};
use mitzo_services::check;
use mitzo_services::config::{self, Config};
use mitzo_services::http;
use mitzo_services::inbox::attempts::Checks;
use mitzo_services::inbox::deliver::Deliverer;
use mitzo_services::knowledge::part;
use mitzo_services::service::Registry;
use mitzo_services::stderr_diagnostics;
use mitzo_services::store::Store;
use mitzo_services::tools;
use tokio::signal::unix::{Signal, SignalKind, signal};

const USAGE: &str = "usage:
  mitzo-services serve --config FILE
  mitzo-services check --config FILE
  mitzo-services tools [--config FILE]";

fn config_path(args: &[String]) -> Result<std::path::PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--config")
        .ok_or("--config is required")?;
    args.get(at + 1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "--config needs a file".into())
}

/// The configuration that `args`, a command and nothing but `--config FILE`,
/// name.
fn configured(args: &[String]) -> Result<Config, String> {
    if args.len() != 3 {
        return Err(USAGE.into());
    }
    config::load(&config_path(args)?)
}

/// Writes `text` and a line's end. Not `println`, which panics when its
/// reader has gone.
fn print(text: &str) -> Result<(), String> {
    writeln!(std::io::stdout(), "{text}").map_err(|e| format!("print: {e}"))
}

async fn serve(mut cfg: Config) -> Result<(), String> {
    let diag = stderr_diagnostics();
    // Before anything starts, so a process that cannot be told to stop does
    // not run: launchd sends SIGTERM, and a terminal SIGINT.
    let mut terminate = stop_signal(SignalKind::terminate())?;
    let mut interrupt = stop_signal(SignalKind::interrupt())?;
    // The address is taken before the store is touched or a service starts,
    // so a second process started by mistake writes no cursor.
    let listener = tokio::net::TcpListener::bind(cfg.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", cfg.listen))?;
    let store = Store::postgres(cfg.database.clone(), diag.clone());
    // Refuses a store whose recorded versions this build does not know. A
    // stop does not wait for it: what it has not committed is rolled back.
    tokio::select! {
        migrated = store.migrate() => migrated?,
        _ = terminate.recv() => return Ok(()),
        _ = interrupt.recv() => return Ok(()),
    }
    let gateway = Channel::new();
    // What these had not committed when they are stopped is rolled back: the
    // gateway sends it again, the publication is looked at again, and the
    // inbox goes on from what is stored.
    let mut background = tokio::task::JoinSet::new();
    if let Some(g) = cfg.gateway.take() {
        let listener = channel::listen(&g.socket).map_err(|e| format!("the channel: {e}"))?;
        eprintln!(
            "mitzo-services: the gateway's channel on {}",
            g.socket.display()
        );
        let server = Server::new(gateway.clone(), &g.credential, store.clone(), diag.clone());
        background.spawn(async move { server.serve(listener).await });
    }
    let registry = Arc::new(Registry::new(
        &cfg,
        cfg.timing(),
        store.clone(),
        tokio::runtime::Handle::current(),
        Arc::clone(&diag),
    ));
    let knowledge = registry.knowledge();
    background.spawn(part::keep(
        knowledge,
        store.clone(),
        Arc::clone(&diag),
        part::EVERY,
    ));
    if cfg.provider.as_ref().is_some_and(|p| p.inbox.is_some()) {
        let deliverer = Deliverer::new(
            store.clone(),
            gateway.clone(),
            registry.connections(),
            Checks::default(),
            cfg.timing(),
            diag,
        );
        background.spawn(deliverer.run());
    }
    // One that does not start is reported as a diagnostic.
    registry.start_all();
    for (name, status) in registry.statuses() {
        if status.running {
            eprintln!("mitzo-services: {name} started");
        }
    }
    let app = http::router(Arc::clone(&registry), store, gateway).into_make_service();
    eprintln!("mitzo-services: listening on {}", cfg.listen);
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        })
        .await;
    // First what hands rows over, so that none leaves while the connections
    // to the kernel end.
    background.shutdown().await;
    // Every named service is stopped cleanly and its thread joined, so a
    // stopped process leaves only stored cursors behind.
    tokio::task::spawn_blocking(move || registry.stop_all())
        .await
        .map_err(|e| format!("stop the named services: {e}"))?;
    served.map_err(|e| format!("serve: {e}"))
}

/// Listens for one of the signals that stop this process.
fn stop_signal(kind: SignalKind) -> Result<Signal, String> {
    signal(kind).map_err(|e| format!("listen for signal {}: {e}", kind.as_raw_value()))
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-services: {e}");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => boundary::enter()
            .and_then(|()| config_path(&args))
            .and_then(|p| config::load(&p))
            .and_then(|cfg| {
                tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| format!("start the runtime: {e}"))?
                    .block_on(serve(cfg))
            }),
        Some("check") => configured(&args)
            .and_then(|cfg| check::report(&cfg))
            .and_then(|said| print(&said)),
        Some("tools") if args.len() == 1 => print(&format!("{:#}", tools::configured())),
        Some("tools") => {
            configured(&args).and_then(|cfg| print(&format!("{:#}", tools::set_up(&cfg))))
        }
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
