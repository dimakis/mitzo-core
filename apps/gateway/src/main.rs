//! `mitzo-gateway`: the Mitzo application's gateway.
//!
//! ```text
//! mitzo-gateway serve --config FILE
//! mitzo-gateway passphrase
//! ```
//!
//! `serve` reads `FILE` (see the `config` module), applies the gateway's
//! migrations, starts the deliverer of the owner's waiting messages, connects to the kernel daemon's socket as the owner, and
//! serves devices. Stopping it (SIGTERM, which launchd sends, or SIGINT, a
//! terminal's Ctrl-C), or a device's going away, changes nothing at the
//! kernel.
//!
//! `passphrase` reads the owner's passphrase from standard input and prints
//! the hash to put in `passphrase_hash`.
//!
//! `push-test` sends one test notification through the configured `push` to
//! every device with push, and says what APNs answered. It reads no content
//! and needs no kernel.

mod listener;

use std::io::BufRead;
use std::pin::Pin;
use std::process::ExitCode;
use std::sync::Arc;

use mitzo_gateway::add_key::AddKeys;
use mitzo_gateway::apns::{ApnsConfig, ApnsPush, Deliverer, Http2, Job};
use mitzo_gateway::client_files::ClientFiles;
use mitzo_gateway::config::{self, Config};
use mitzo_gateway::deliver;
use mitzo_gateway::http::{App, router};
use mitzo_gateway::instructions::Texts;
use mitzo_gateway::kernel::Kernel;
use mitzo_gateway::key_tries::KeyTries;
use mitzo_gateway::logins::{Logins, PgLogins};
use mitzo_gateway::needs_you::{self, DismissStore, IndexStore, NeedsYou, PgIndex};
use mitzo_gateway::outbox::{HoldFile, Outbox, PgOutbox};
use mitzo_gateway::passphrase::PassphraseHash;
use mitzo_gateway::profiles::Profiles;
use mitzo_gateway::push::{NoPush, Notice, Push};
use mitzo_gateway::reactions::Reactions;
use mitzo_gateway::service_feed;
use mitzo_gateway::services::{self, Services, changes::ServiceChanges};
use mitzo_gateway::{Diagnostic, DiagnosticSink, stderr_diagnostics};
use tokio::signal::unix::{SignalKind, signal};

const USAGE: &str = "usage:
  mitzo-gateway serve --config FILE
  mitzo-gateway push-test --config FILE
  mitzo-gateway passphrase";

fn config_path(args: &[String]) -> Result<std::path::PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--config")
        .ok_or("--config is required")?;
    args.get(at + 1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "--config needs a file".into())
}

/// Sets the terminal on standard input to echo typed characters or not.
fn terminal_echo(on: bool) -> Result<(), String> {
    let status = std::process::Command::new("stty")
        .arg(if on { "echo" } else { "-echo" })
        .stdin(std::process::Stdio::inherit())
        .status()
        .map_err(|e| format!("stty: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("stty: {status}"))
    }
}

fn passphrase() -> Result<(), String> {
    use std::io::IsTerminal;
    let tty = std::io::stdin().is_terminal();
    eprintln!("Type the owner's passphrase and press return:");
    // On a terminal the passphrase is not echoed, so it stays out of the
    // screen and its scrollback. Piped input is read as it is.
    if tty {
        terminal_echo(false)?;
    }
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    let restored = if tty {
        eprintln!();
        terminal_echo(true)
    } else {
        Ok(())
    };
    // A read failure is the primary error; a failure to restore echo is
    // still reported beside it.
    if let Err(e) = read {
        if let Err(r) = restored {
            eprintln!("mitzo-gateway: {r}; run `stty echo` to restore the terminal");
        }
        return Err(e.to_string());
    }
    restored?;
    let line = line.trim_end_matches(['\r', '\n']);
    let hash = PassphraseHash::hash(line).map_err(|e| e.to_string())?;
    println!("{hash}");
    Ok(())
}

/// The APNs deliverer for `c`, over its own connection to the database.
fn deliverer(c: ApnsConfig, database: &str, diag: DiagnosticSink) -> Result<Deliverer, String> {
    let transport = Arc::new(Http2::new(c.environment, &c.topic, diag.clone())?);
    let devices = Arc::new(Logins::Postgres(PgLogins::new(
        database.to_owned(),
        diag.clone(),
    )));
    Ok(Deliverer::new(c.key, transport, devices, diag))
}

async fn push_test(cfg: Config) -> Result<(), String> {
    let diag = stderr_diagnostics();
    let c = cfg.push.ok_or(
        "gateway.json has no push section (see the config module and apps/gateway/README.md)",
    )?;
    eprintln!(
        "mitzo-gateway: push to {} for {}",
        c.environment.host(),
        c.topic
    );
    PgLogins::new(cfg.database.clone(), diag.clone())
        .migrate()
        .await
        .map_err(|e| e.to_string())?;
    let mut d = deliverer(c, &cfg.database, diag)?;
    let done = d
        .deliver(&Job::Notify(Notice {
            key: "push-test".into(),
            kind: "push_test".into(),
            chat: "Mitzo".into(),
            path: "/".into(),
            badge: None,
        }))
        .await;
    if done.store_unavailable {
        return Err(
            "the device registrations could not be read: see the store_unavailable diagnostic above"
                .into(),
        );
    }
    println!(
        "devices {}: accepted {}, unregistered {}, failed {}",
        done.devices, done.accepted, done.unregistered, done.failed
    );
    if done.failed > 0 {
        return Err("some requests failed: see the apns diagnostics above".into());
    }
    if done.devices == 0 {
        return Err("no device has push: open the shell on the phone and sign in".into());
    }
    Ok(())
}

/// Completes when this process is told to stop: launchd sends SIGTERM, and a
/// terminal SIGINT. It listens from this call on, so a signal that arrives
/// before it is awaited is not lost.
fn stop_signal() -> Result<Pin<Box<impl Future<Output = ()> + Send>>, String> {
    let listen = |kind: SignalKind| {
        signal(kind).map_err(|e| format!("listen for signal {}: {e}", kind.as_raw_value()))
    };
    let mut terminate = listen(SignalKind::terminate())?;
    let mut interrupt = listen(SignalKind::interrupt())?;
    Ok(Box::pin(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    }))
}

async fn serve(cfg: Config) -> Result<(), String> {
    let service_name = cfg.service_name();
    let diag = stderr_diagnostics();
    let mut stop = stop_signal()?;
    let store = PgLogins::new(cfg.database.clone(), diag.clone());
    // Nothing has started yet, so a stop does not wait for it: a migration
    // that has not committed is rolled back.
    tokio::select! {
        migrated = store.migrate() => migrated.map_err(|e| e.to_string())?,
        () = &mut stop => return Ok(()),
    }
    // Handed to the Needs-you index, which notifies (slice 14).
    let push: Arc<dyn Push> = match cfg.push {
        Some(c) => {
            eprintln!(
                "mitzo-gateway: push to {} for {}",
                c.environment.host(),
                c.topic
            );
            Arc::new(ApnsPush::start(deliverer(c, &cfg.database, diag.clone())?))
        }
        None => Arc::new(NoPush),
    };
    let socket = cfg.kernel_socket.clone();
    let kernel = Kernel::new(
        Arc::new(move || std::os::unix::net::UnixStream::connect(&socket)),
        cfg.kernel_credential,
        diag.clone(),
    );
    // Subscribed before the pump starts, so the feed misses no live event,
    // and only when there is a feed: an unread receiver would hold the last
    // live batches, content included, for as long as the gateway runs.
    let live = cfg.service_feed.is_some().then(|| kernel.live());
    // The Needs-you index subscribes when it starts, before the pump runs,
    // and reads the log from its stored cursor in any case.
    let needs_you = Arc::new(NeedsYou::new());
    tokio::spawn(needs_you::follow(
        needs_you.clone(),
        kernel.clone(),
        Arc::new(IndexStore::Postgres(PgIndex::new(store.connection()))),
        push.clone(),
        diag.clone(),
    ));
    let dismissals = Arc::new(DismissStore::Postgres(store.connection()));
    tokio::spawn(needs_you::load_dismissals(
        needs_you.clone(),
        dismissals.clone(),
        diag.clone(),
    ));
    let tries = Arc::new(KeyTries::Postgres(store.connection()));
    let add_keys = AddKeys::new(tries, push.clone());
    let reactions = Reactions::Postgres(store.connection());
    // The channel to services: one end tells them of the holds, the other is
    // the deliverer's, which places them.
    let (hold_link, channel) = match cfg.services {
        Some(s) => {
            let (link, holds) = services::hold_link(s.confirm);
            (Some(link), Some((s, holds)))
        }
        None => (None, None),
    };
    // The owner's waiting messages and stops' holds, subscribed to the live
    // feed before the pump starts.
    let messages = deliver::spawn(
        Outbox::Postgres(PgOutbox::new(cfg.database.clone(), diag.clone())),
        kernel.clone(),
        HoldFile::new(cfg.state_dir.as_deref()),
        hold_link,
        diag.clone(),
        std::time::Duration::from_secs(2),
    )?;
    if let Some((s, holds)) = channel {
        eprintln!(
            "mitzo-gateway: services on {}, a stop waits {:?} for them",
            s.socket.display(),
            s.confirm
        );
        let socket = s.socket;
        let services = Services {
            connect: Arc::new(move || std::os::unix::net::UnixStream::connect(&socket)),
            credential: s.credential,
            kernel: kernel.clone(),
            holds,
            changes: Arc::new(ServiceChanges::postgres(store.connection())),
            diag: diag.clone(),
            timing: services::Timing::default(),
        };
        tokio::spawn(services.run());
    }
    let pump = kernel
        .start_subscription()
        .map_err(|e| format!("start the subscription: {e}"))?;
    let feed = match (&cfg.service_feed, live) {
        (Some(feed_cfg), Some(live)) => {
            let feed = service_feed::start(feed_cfg, kernel.clone(), diag.clone())?;
            tokio::spawn(service_feed::bridge(feed.hub.clone(), live));
            eprintln!(
                "mitzo-gateway: service feed on {}",
                feed_cfg.socket.display()
            );
            Some(feed)
        }
        _ => None,
    };
    // Before any chat opens again: what it was told is where the daemon
    // looks. Without it that chat's launch fails and says so, and no other.
    let texts = Texts::postgres(store.connection(), cfg.instructions_dir);
    let restored = texts.restore().await;
    if restored.written > 0 {
        let n = restored.written;
        eprintln!("mitzo-gateway: wrote {n} file(s) of instructions again");
    }
    if let Some(first) = restored.failed.first() {
        let n = restored.failed.len();
        diag(Diagnostic {
            stage: "instructions_restore",
            code: "instructions_failed",
            detail: format!("{n} failure(s), the first: {first}"),
        });
    }
    let profiles = Profiles::Postgres(store.connection());
    let mut app = App::new(
        kernel,
        Logins::Postgres(store),
        cfg.passphrase,
        cfg.login_hours,
        diag,
    );
    app.needs_you = needs_you;
    app.dismissals = dismissals;
    app.add_keys = add_keys;
    app.reactions = reactions;
    app.profiles = profiles;
    if let Some(dir) = &cfg.client_dir {
        app.client = Some(ClientFiles::load(dir)?);
    }
    app.work_items = cfg.work_items;
    app.service_name = service_name;
    app.deliverer = Some(messages);
    if let Some(copies) = &cfg.working_copies {
        // Before any request: what a stopped gateway's clone left behind.
        let removed = copies.sweep_stale_staging()?;
        if removed > 0 {
            eprintln!("mitzo-gateway: removed {removed} unfinished working-copy clone(s)");
        }
    }
    app.working_copies = cfg.working_copies;
    app.instructions = texts;
    let app = Arc::new(app);
    let handle = listener::Handle::new();
    let shutdown = handle.clone();
    tokio::spawn(async move {
        stop.await;
        shutdown.shutdown();
    });
    eprintln!("mitzo-gateway: listening on {}", cfg.listen);
    let tls = match &cfg.tls {
        Some(files) => Some(
            listener::load_tls(files)
                .await
                .map_err(|e| format!("tls: {e}"))?,
        ),
        None => None,
    };
    let served = listener::serve(cfg.listen, tls, handle, router(app)).await;
    if let Some(feed) = feed {
        // Blocking: it waits out the grace and joins the feed's threads.
        tokio::task::spawn_blocking(move || {
            feed.hub.shutdown();
            feed.server.shutdown(std::time::Duration::from_secs(1));
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    tokio::task::spawn_blocking(move || pump.stop())
        .await
        .map_err(|e| e.to_string())?;
    drop(push);
    served.map_err(|e| format!("serve: {e}"))
}

/// Runs `f` on a new multi-threaded runtime, with the workspace provider
/// (hybrid post-quantum key exchange first) as the process default TLS
/// provider.
fn run<F: std::future::Future<Output = Result<(), String>>>(f: F) -> Result<(), String> {
    mitzo_crypto_provider::install_default().map_err(|e| e.to_string())?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(f)
}

/// Makes sure that this process, and every one it starts, never writes a
/// core dump. Without root's rights, neither can raise the limit again.
fn no_core_dumps() -> std::io::Result<()> {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    setrlimit(Resource::Core, none)?;
    if getrlimit(Resource::Core) == none {
        Ok(())
    } else {
        Err(std::io::Error::other(
            "the limit on core dumps did not hold",
        ))
    }
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-gateway: {e}");
        return ExitCode::FAILURE;
    }
    // Its memory can hold the passphrase, or an API key being added.
    if let Err(e) = no_core_dumps() {
        eprintln!("mitzo-gateway: turning off core dumps: {e}");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => config_path(&args)
            .and_then(|p| config::load(&p))
            .and_then(|cfg| run(serve(cfg))),
        Some("push-test") => config_path(&args)
            .and_then(|p| config::load(&p))
            .and_then(|cfg| run(push_test(cfg))),
        Some("passphrase") => passphrase(),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-gateway: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn both_core_dump_limits_are_zero_and_setting_them_again_is_no_error() {
        use rustix::process::{Resource, getrlimit};
        for _ in 0..2 {
            super::no_core_dumps().unwrap();
            let limit = getrlimit(Resource::Core);
            assert_eq!((limit.current, limit.maximum), (Some(0), Some(0)));
        }
    }
}
