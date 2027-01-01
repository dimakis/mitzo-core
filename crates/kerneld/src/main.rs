//! `mitzo-kerneld`: the Mitzo kernel as a service.
//!
//! ```text
//! mitzo-kerneld serve --data-dir DIR
//! mitzo-kerneld credential add CALLER --data-dir DIR
//! mitzo-kerneld credential list --data-dir DIR
//! mitzo-kerneld credential remove ID --data-dir DIR
//! mitzo-kerneld store rotate --data-dir DIR
//! ```
//!
//! `serve` reads `DIR/kerneld.json` (`{"owner": "...", "capacity": BYTES}`,
//! and optionally `"services": ["name", ...]`, the configured service names
//! the owner may grant in a session, and `"providers": ["name", ...]`, the
//! providers that may connect), starts the kernel on `DIR/journal`, and
//! listens on `DIR/kernel.sock`.
//! launchd restarts it; a restart is a kernel restart (section 3.3).
//!
//! `credential` is the owner's local command for callers' credentials
//! (section 3.6): `add` prints a new credential's number and secret once,
//! `remove` takes effect for the next connection and closes the connections
//! that used it. A caller is `owner`, `service:<name>` or `provider:<name>`.
//!
//! `account` is the owner's local enrolment interface for model credentials
//! (section 4.3): `enrol` and `replace` read the value from standard input,
//! refuse one the relay would refuse at launch (a shape that contradicts its
//! kind, a bad length, an expiry already passed), and store it under
//! `DIR/accounts`, readable by the owner alone; a running daemon refreshes
//! its view of that label (R6). Kinds are the relay's spellings:
//! `anthropic-api-key`, `anthropic-oauth`, `openai-api-key`. `enrol` never
//! replaces anything. `replace` and `remove` name the credential they change,
//! which `list` shows; if the account holds another by then, nothing is
//! changed. `replace` keeps the account's kind, and its models unless new
//! ones are given. A running daemon also adds, replaces and removes an API
//! key for the owner on a client connection (`account.add_key`,
//! `account.replace_key`, `account.remove_key`). No command ever writes a
//! core dump.
//!
//! With a `launcher` section in `kerneld.json` (macOS), `serve` runs real
//! sessions: see `mitzo_kerneld::session`.
//!
//! `store rotate` rotates the log to a new generation (section 3.10). It runs
//! with the daemon stopped, needs every session closed or abandoned, and is
//! never on the client wire.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use mitzo_client_events::{HubConfig, Name};
use mitzo_client_transport::ServerConfig;
use mitzo_client_transport::account::KeyValue;
use mitzo_journal::FailStop;
use mitzo_kernel::Config;
use mitzo_kernel::ids::{CredentialRef, OwnerId, ProviderName, SessionId, ToolName};
use mitzo_kernel::ports::{AccountState, AddedBy};
use mitzo_kernel::reserve::ReserveConfig;
use mitzo_kerneld::admin::{Rotated, rotate};
use mitzo_kerneld::credentials::Store;
use mitzo_kerneld::custodian::{
    AccountError, AccountStore, ChangeError, Enrolment, MODEL_KINDS, Replacement,
};
use mitzo_kerneld::daemon::{
    Daemon, Diagnostic, DiagnosticSink, EffectsFactory, Options, system_clock,
};
use mitzo_kerneld::nolauncher;
use mitzo_kerneld::session::{self, LauncherSection};
use serde::Deserialize;
use zeroize::Zeroizing;

const USAGE: &str = "usage:
  mitzo-kerneld serve --data-dir DIR
  mitzo-kerneld credential add CALLER --data-dir DIR
  mitzo-kerneld credential list --data-dir DIR
  mitzo-kerneld credential remove ID --data-dir DIR
  mitzo-kerneld store rotate --data-dir DIR
  mitzo-kerneld account enrol LABEL --kind KIND [--models M1,M2] [--expiry MS] --data-dir DIR  (value on stdin)
  mitzo-kerneld account list --data-dir DIR  (label, kind, state, credential)
  mitzo-kerneld account replace LABEL --credential ID [--models M1,M2] [--expiry MS] --data-dir DIR  (value on stdin)
  mitzo-kerneld account remove LABEL --credential ID --data-dir DIR";

/// `DIR/kerneld.json`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    /// The installation's one owner.
    owner: String,
    /// The log's bound, in bytes.
    capacity: u64,
    /// Section 4.3: a budget count is written every this many requests. After
    /// each start of the kernel, every open session's count resumes this
    /// many higher than last written, so a session loses up to this much of
    /// its budget to each restart.
    #[serde(default = "default_budget_interval")]
    budget_interval: u64,
    /// Section 4.3: the installation's time zone, minutes east of UTC.
    #[serde(default)]
    utc_offset_minutes: i32,
    /// Section 3.5 (revision 21): the configured service names. A name here
    /// may be granted `deliver` and `restart` in a session by the owner's
    /// `serves` on `session.open` or by `session.serve`; a name not here is
    /// refused `invalid`. Configuration names no sessions: the grants are
    /// the owner's, recorded in the log.
    #[serde(default)]
    services: Vec<String>,
    /// Section 3.2: the configured provider names. Only a name here may
    /// authenticate as `provider:<name>` and carry the operations of the
    /// Mitzo tools that name it. A credential for any other is refused.
    #[serde(default)]
    providers: Vec<String>,
    /// Section 3.8, row 9: how long an approval lasts, in milliseconds,
    /// unless its tool has a value below. The kernel caps it, for each
    /// session, at the hold its manifest's admission showed to work
    /// (section 4.6): for `claude-code`, `session::admitted_hold_ms`.
    #[serde(default = "default_approval_expiry_ms")]
    approval_expiry_ms: u64,
    /// Section 3.8: an expiry for named tools, by their name in the
    /// manifest's tool table (`Bash`, `Edit`, `work_update`, …), capped at the
    /// same hold. A name the manifest does not have stops the start.
    #[serde(default)]
    approval_expiry_by_tool: BTreeMap<String, u64>,
    /// Real sessions (macOS): the launcher, the harness and the relay.
    /// Absent: this daemon launches nothing and its self-test does not pass.
    #[serde(default)]
    launcher: Option<LauncherSection>,
}

fn default_budget_interval() -> u64 {
    10
}

/// One hour: the owner's default (note section 14.22). Until a longer hold
/// is admitted, the manifest's hold caps it.
fn default_approval_expiry_ms() -> u64 {
    3_600_000
}

/// The names listed under `field`, each checked as the client wire names it
/// (`service:<name>`, `provider:<name>`) and listed once.
fn configured_names(field: &str, names: &[String]) -> Result<BTreeSet<ProviderName>, String> {
    let mut out = BTreeSet::new();
    for n in names {
        Name::new(n).map_err(|e| format!("kerneld.json {field}: {n:?}: {e}"))?;
        if !out.insert(ProviderName::new(n.clone())) {
            return Err(format!("kerneld.json {field}: {n:?} is named twice"));
        }
    }
    Ok(out)
}

/// The configured service names. Each maps to no sessions: revision 21's
/// configuration grants nothing itself (section 3.5).
fn service_names(names: &[String]) -> Result<BTreeMap<ProviderName, BTreeSet<SessionId>>, String> {
    Ok(configured_names("services", names)?
        .into_iter()
        .map(|n| (n, BTreeSet::new()))
        .collect())
}

fn kernel_config(
    f: &FileConfig,
    accounts: BTreeSet<String>,
    services: BTreeMap<ProviderName, BTreeSet<SessionId>>,
    providers: BTreeSet<ProviderName>,
) -> Config {
    Config {
        owner: OwnerId::new(f.owner.clone()),
        capacity: f.capacity,
        // Section 3.10: room for each provider's violation record. One at
        // least, so that a store with no providers is charged as it was.
        reserve: ReserveConfig {
            providers: (providers.len() as u64).max(1),
            ..ReserveConfig::default()
        },
        // Admitted with the launcher, in `serve` (step I4).
        manifests: Default::default(),
        // Section 4.7: off. This file has no key for it, and the installed
        // manifest names no network profile.
        network: None,
        // R6: the start refreshes the kernel's view of every enrolled label.
        accounts,
        services,
        max_id_draws: 8,
        max_served_names: 16,
        // Section 3.8 (revision 21): the longest an all-sessions grant may
        // last. One day; a longer expiry is refused `limit`.
        max_grant_all_ms: 86_400_000,
        launch_deadline_ms: 60_000,
        providers,
        provider_deadline_ms: 60_000,
        native_deadline_ms: 600_000,
        cancel_deadline_ms: 30_000,
        // Row 9: the policy values. The kernel caps each, for each session,
        // at the hold its manifest's admission showed to work (sections 3.8
        // and 4.6): for `claude-code`, `session::admitted_hold_ms`.
        approval_expiry_ms: f.approval_expiry_ms,
        approval_expiry_by_tool: f
            .approval_expiry_by_tool
            .iter()
            .map(|(t, ms)| (ToolName::new(t.clone()), *ms))
            .collect(),
        max_in_flight: 16,
        max_pending_approvals: 8,
        max_steers_per_turn: 4,
        steer_deadline_ms: 10_000,
        budget_interval: f.budget_interval.max(1),
        utc_offset_minutes: f.utc_offset_minutes,
    }
}

/// One diagnostic per line on standard error, as JSON.
fn report(d: Diagnostic) {
    let line = serde_json::json!({
        "stage": d.stage,
        "code": d.code,
        "session": d.session,
        "step": d.step,
        "detail": d.detail,
    });
    eprintln!("{line}");
}

fn data_dir(args: &[String]) -> Result<PathBuf, String> {
    let at = args
        .iter()
        .position(|a| a == "--data-dir")
        .ok_or("--data-dir is required")?;
    args.get(at + 1)
        .map(PathBuf::from)
        .ok_or_else(|| "--data-dir needs a directory".into())
}

fn load_config(dir: &Path) -> Result<(Config, Option<LauncherSection>), String> {
    let path = dir.join("kerneld.json");
    let text = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let file: FileConfig =
        serde_json::from_slice(&text).map_err(|e| format!("kerneld.json: {e}"))?;
    let accounts = AccountStore::new(dir).labels().map_err(|e| e.to_string())?;
    let services = service_names(&file.services)?;
    let providers = configured_names("providers", &file.providers)?;
    let kernel = kernel_config(&file, accounts, services, providers);
    Ok((kernel, file.launcher))
}

/// The effects of a daemon that launches nothing: `serve` without a
/// launcher section, and `store rotate` always.
fn no_effects() -> EffectsFactory {
    Box::new(|_kernel| nolauncher::effects())
}

/// The effects for `serve`: with a launcher section, the `claude-code`
/// manifest is admitted and sessions run contained.
fn serve_effects(
    dir: &Path,
    kernel: &mut Config,
    launcher: Option<LauncherSection>,
    diag: DiagnosticSink,
) -> Result<EffectsFactory, String> {
    let Some(section) = launcher else {
        return Ok(no_effects());
    };
    if let Some(n) = section.relay.budget {
        diag(Diagnostic {
            stage: "config",
            code: "relay_budget_ignored",
            session: None,
            step: None,
            detail: format!(
                "kerneld.json launcher.relay.budget ({n}) is no longer used: the session's budget and the daily cap apply; remove it"
            ),
        });
    }
    let prepared = session::prepare(
        &section,
        dir,
        &kernel.providers,
        kernel.provider_deadline_ms,
    )?;
    eprintln!(
        "mitzo-kerneld: {}",
        session::manifest_line(&prepared.manifest)
    );
    kernel
        .manifests
        .insert(session::HARNESS.to_owned(), prepared.manifest.clone());
    launcher_effects(&section, prepared, &kernel.reserve, dir, diag)
}

#[cfg(target_os = "macos")]
fn launcher_effects(
    section: &LauncherSection,
    prepared: session::Prepared,
    reserve: &ReserveConfig,
    dir: &Path,
    diag: DiagnosticSink,
) -> Result<EffectsFactory, String> {
    session::effects(section, prepared, reserve, dir, diag)
}

#[cfg(not(target_os = "macos"))]
fn launcher_effects(
    _section: &LauncherSection,
    _prepared: session::Prepared,
    _reserve: &ReserveConfig,
    _dir: &Path,
    _diag: DiagnosticSink,
) -> Result<EffectsFactory, String> {
    Err("the launcher section needs macOS containment, which this platform does not have".into())
}

fn serve(dir: PathBuf) -> Result<(), String> {
    let (mut kernel, launcher) = load_config(&dir)?;
    let diagnostics: DiagnosticSink = Arc::new(report);
    let effects = serve_effects(&dir, &mut kernel, launcher, Arc::clone(&diagnostics))?;
    let opts = Options {
        kernel,
        data_dir: dir,
        hub: HubConfig::default(),
        server: ServerConfig::default(),
        tick: Duration::from_millis(250),
        credential_poll: Duration::from_secs(2),
        latch: FailStop::process(),
        clock: system_clock(),
        diagnostics,
    };
    let daemon = Daemon::start(opts, effects).map_err(|e| e.to_string())?;
    eprintln!(
        "mitzo-kerneld: epoch {} on {}",
        daemon.report().epoch,
        daemon.socket().display()
    );
    // Runs until the kernel latches fail-stop or its thread ends any other
    // way (a panic); launchd stops it otherwise, and restarts it after
    // either exit.
    loop {
        if daemon.failing() {
            return Err("the kernel latched fail-stop on a failed durable write".into());
        }
        if daemon.kernel_ended() {
            return Err("the kernel's thread ended; exiting so the daemon is restarted".into());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn credential(args: &[String], dir: PathBuf) -> Result<(), String> {
    let store = Store::new(&dir);
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    match args.first().map(String::as_str) {
        Some("add") => {
            let caller = args.get(1).ok_or("credential add CALLER")?;
            let (id, secret) = store.add(caller).map_err(|e| e.to_string())?;
            println!("credential {id} for {caller}");
            println!("{secret}");
            eprintln!("Shown once. Give it to the caller's process; it is not kept.");
            Ok(())
        }
        Some("list") => {
            for e in store.list().map_err(|e| e.to_string())? {
                println!("{}\t{}", e.id, e.caller);
            }
            Ok(())
        }
        Some("remove") => {
            let id: u64 = args
                .get(1)
                .ok_or("credential remove ID")?
                .parse()
                .map_err(|_| "ID is a number")?;
            let e = store.remove(id).map_err(|e| e.to_string())?;
            println!("removed credential {} for {}", e.id, e.caller);
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

/// The longest credential value an `account` command reads, with its line
/// end.
const VALUE_MAX: u64 = 8192;

/// The value of `--NAME`, if given.
fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|a| a == name)?;
    args.get(at + 1).map(String::as_str)
}

/// Checks a model credential as each session's relay will check it at every
/// launch (section 4.3): its kind, its shape against that kind, its length
/// and its expiry. A value that cannot serve is refused here, at the Mac,
/// rather than enrolled and found out at the first launch. It is the
/// launch's own check ([`session::model_value`]). An unknown kind is
/// reported as the store reports it, with the kinds it takes; a refused
/// value names the relay's code, never the value.
fn check_model_value(kind: &str, value: &str, expiry_ms: Option<u64>) -> Result<(), String> {
    if !MODEL_KINDS.contains(&kind) {
        return Err(AccountError::Kind(kind.to_owned()).to_string());
    }
    session::model_value(kind, value, expiry_ms, std::time::SystemTime::now())
        .map(drop)
        .map_err(|e| format!("the value is refused ({}); nothing was saved", e.code()))
}

/// The value, from standard input only, never the command line, where other
/// processes could read it. One byte past the bound is read, so a longer
/// value is refused rather than cut short and saved.
fn read_value() -> Result<KeyValue, String> {
    let mut value = Zeroizing::new(String::new());
    std::io::stdin()
        .take(VALUE_MAX + 1)
        .read_to_string(&mut value)
        .map_err(|e| format!("reading the value from standard input: {e}"))?;
    if value.len() as u64 > VALUE_MAX {
        return Err(format!(
            "the value on standard input is longer than {VALUE_MAX} bytes; nothing was saved"
        ));
    }
    let line = value.strip_suffix('\n').unwrap_or(&value);
    Ok(KeyValue::new(line.strip_suffix('\r').unwrap_or(line)))
}

/// `--models M1,M2`, if given.
fn models(args: &[String]) -> Option<BTreeSet<String>> {
    let named = flag(args, "--models")?.split(',');
    Some(named.filter(|s| !s.is_empty()).map(str::to_owned).collect())
}

/// `--expiry MS`, if given.
fn expiry(args: &[String]) -> Result<Option<u64>, String> {
    flag(args, "--expiry")
        .map(|e| {
            e.parse::<u64>()
                .map_err(|_| "--expiry is milliseconds".to_owned())
        })
        .transpose()
}

/// The LABEL and the credential that `replace` and `remove` name, and the
/// flags. The LABEL comes first whatever it looks like: a client can add a
/// key under a name that starts with `--`.
fn named(args: &[String]) -> Result<(&str, CredentialRef, &[String]), String> {
    let [_, label, flags @ ..] = args else {
        return Err("name the account's LABEL".into());
    };
    let credential = flag(flags, "--credential").ok_or_else(|| {
        format!("--credential says which credential of {label} is meant; `account list` shows it")
    })?;
    Ok((label, credential.parse()?, flags))
}

/// An error of the store, for the person at the Mac. Nothing here writes
/// over or removes a file that cannot be used, because its key may be good
/// (after a rollback, say), so it says where to read what to do.
fn store_error(e: &AccountError) -> String {
    match e {
        AccountError::Corrupt(_) | AccountError::Io("read", _) => format!(
            "{e}. Nothing was changed. What to do is in docs/install.md, under \"An account file \
             that cannot be used\""
        ),
        _ => e.to_string(),
    }
}

/// A change that was not made, for the person at the Mac.
fn not_changed(label: &str, e: &ChangeError) -> String {
    match e {
        ChangeError::NotChanged(e) => format!("{label}: {}", store_error(e)),
        ChangeError::Stale(now) => format!(
            "{label} is unchanged: it now holds credential {now}, not the one named. \
             Someone changed it since. Look at `account list` before you try again"
        ),
        ChangeError::Unknown(_) => format!("{label} was changed, but {e}"),
        _ => format!("{label}: {e}"),
    }
}

fn account(args: &[String], dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let store = AccountStore::new(dir);
    match args.first().map(String::as_str) {
        Some("enrol") => {
            let label = args
                .get(1)
                .filter(|a| !a.starts_with("--"))
                .ok_or("account enrol LABEL --kind KIND")?;
            let kind = flag(args, "--kind").ok_or("account enrol needs --kind")?;
            let models = models(args).unwrap_or_default();
            let expiry_ms = expiry(args)?;
            let value = read_value()?;
            check_model_value(kind, value.expose(), expiry_ms)?;
            let enrolment = Enrolment {
                kind: kind.to_owned(),
                models,
                expiry_ms,
                value,
            };
            store
                .enrol(label, &enrolment, (system_clock())())
                .map_err(|e| match &e {
                    AccountError::InUse(_, credential) => format!(
                        "{e}; nothing was enrolled. To put a new value in its place: account \
                         replace {label} --credential {credential}. To remove it: account remove \
                         {label} --credential {credential}"
                    ),
                    _ => store_error(&e),
                })?;
            println!("enrolled {label} ({kind})");
            Ok(())
        }
        Some("replace") => {
            let (label, credential, flags) = named(args)?;
            let expiry_ms = expiry(flags)?;
            let value = read_value()?;
            // Told apart here from an account that is not there; the store
            // looks again, under its lock.
            let now = (system_clock())();
            let there = store.status(label, now).map_err(|e| store_error(&e))?;
            if there.state != AccountState::NotEnrolled {
                check_model_value(&there.kind, value.expose(), expiry_ms)?;
            }
            let new = Replacement {
                models: models(flags),
                expiry_ms,
                value,
            };
            let made = store
                .replace(label, credential, new, now, AddedBy::Mac)
                .map_err(|e| not_changed(label, &e))?;
            println!("replaced {label} ({}), now credential {made}", there.kind);
            Ok(())
        }
        Some("list") => {
            let now = (system_clock())();
            for label in store.labels().map_err(|e| e.to_string())? {
                match store.status(&label, now) {
                    Ok(a) => println!("{label}\t{}\t{:?}\t{}", a.kind, a.state, a.credential),
                    Err(e) => println!("{label}\tunreadable: {e}"),
                }
            }
            Ok(())
        }
        Some("remove") => {
            let (label, credential, _) = named(args)?;
            store
                .remove(label, credential, AddedBy::Mac)
                .map_err(|e| not_changed(label, &e))?;
            println!("removed {label}");
            Ok(())
        }
        _ => Err(USAGE.into()),
    }
}

fn store(args: &[String], dir: &Path) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("rotate") => {
            let (cfg, _launcher) = load_config(dir)?;
            let now = (system_clock())();
            match rotate(dir, cfg, no_effects(), FailStop::process(), now) {
                Ok(Rotated::To(g)) => {
                    println!("rotated: the log is now generation {g}");
                    Ok(())
                }
                Ok(Rotated::NoEffect) => {
                    println!("nothing to rotate");
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            }
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-kerneld: {e}");
        return ExitCode::FAILURE;
    }
    // Every command here can hold a credential in memory.
    if let Err(e) = mitzo_kerneld::process::no_core_dumps() {
        eprintln!("mitzo-kerneld: turning off core dumps: {e}");
        return ExitCode::FAILURE;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => data_dir(&args).and_then(serve),
        Some("credential") => data_dir(&args).and_then(|d| credential(&args[1..], d)),
        Some("store") => data_dir(&args).and_then(|d| store(&args[1..], &d)),
        Some("account") => {
            // These two take any LABEL (see `named`), `--data-dir` included,
            // so the flag is looked for after it.
            let flags = match args.get(1).map(String::as_str) {
                Some("replace" | "remove") => args.get(3..).unwrap_or_default(),
                _ => &args[1..],
            };
            data_dir(flags).and_then(|d| account(&args[1..], &d))
        }
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("mitzo-kerneld: {why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Result<BTreeMap<ProviderName, BTreeSet<SessionId>>, String> {
        service_names(&n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn configured_service_names_grant_no_session() {
        let got = names(&["maintenance", "mitzo"]).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.values().all(BTreeSet::is_empty));
        assert!(got.contains_key(&ProviderName::new("maintenance")));
        assert!(names(&[]).unwrap().is_empty());
    }

    #[test]
    fn a_bad_or_repeated_service_name_is_refused() {
        assert!(names(&["maintenance", "maintenance"]).is_err());
        assert!(names(&[""]).is_err());
        assert!(names(&["service:maintenance"]).is_err());
    }

    #[test]
    fn services_is_optional_and_a_list() {
        let f: FileConfig = serde_json::from_str(r#"{"owner": "o", "capacity": 1}"#).unwrap();
        assert!(f.services.is_empty());
        let f: FileConfig =
            serde_json::from_str(r#"{"owner": "o", "capacity": 1, "services": ["maintenance"]}"#)
                .unwrap();
        assert_eq!(f.services, ["maintenance"]);
        assert!(
            serde_json::from_str::<FileConfig>(
                r#"{"owner": "o", "capacity": 1, "services": "maintenance"}"#
            )
            .is_err()
        );
    }

    /// Nothing in this file may turn the network on (section 4.7).
    #[test]
    fn a_network_in_the_file_stops_the_start_and_the_kernel_is_given_none() {
        for value in ["true", "null", "{}"] {
            let json = format!(r#"{{"owner":"o","capacity":1,"network":{value}}}"#);
            assert!(serde_json::from_str::<FileConfig>(&json).is_err(), "{json}");
        }
        let f = file(r#"{"owner":"o","capacity":1}"#);
        let c = kernel_config(&f, BTreeSet::new(), BTreeMap::new(), BTreeSet::new());
        assert_eq!(c.network, None);
    }

    #[test]
    fn providers_is_an_optional_list_of_names_checked_as_services_is() {
        let read = |json: &str| {
            let f = file(json);
            configured_names("providers", &f.providers)
        };
        assert!(
            read(r#"{"owner":"o","capacity":1}"#).unwrap().is_empty(),
            "none may connect unless it is named"
        );
        // One name may be both a service and a provider.
        let got = read(
            r#"{"owner":"o","capacity":1,"services":["mitzo"],"providers":["mitzo","notes"]}"#,
        )
        .unwrap();
        assert_eq!(
            got,
            BTreeSet::from([ProviderName::new("mitzo"), ProviderName::new("notes")])
        );
        // Section 3.10: the reserve holds a violation record for each.
        let config = |providers| {
            let f = file(r#"{"owner":"o","capacity":1}"#);
            kernel_config(&f, BTreeSet::new(), BTreeMap::new(), providers)
        };
        assert_eq!(config(got.clone()).reserve.providers, 2);
        assert_eq!(config(got.clone()).providers, got);
        assert_eq!(
            config(BTreeSet::new()).reserve,
            ReserveConfig::default(),
            "unchanged where none is configured"
        );
        for bad in [r#"["mitzo","mitzo"]"#, r#"[""]"#, r#"["provider:mitzo"]"#] {
            let why = read(&format!(
                r#"{{"owner":"o","capacity":1,"providers":{bad}}}"#
            ))
            .unwrap_err();
            assert!(why.starts_with("kerneld.json providers: "), "{why}");
        }
    }

    fn file(json: &str) -> FileConfig {
        serde_json::from_str(json).unwrap()
    }

    /// Section 3.8: without the keys, the default is one hour and no tool
    /// has its own value; the kernel caps both at the admitted hold.
    #[test]
    fn approval_expiry_defaults_to_an_hour_with_no_tool_values() {
        let c = kernel_config(
            &file(r#"{"owner":"o","capacity":1}"#),
            BTreeSet::new(),
            BTreeMap::new(),
            BTreeSet::new(),
        );
        assert_eq!(c.approval_expiry_ms, 3_600_000);
        assert!(c.approval_expiry_by_tool.is_empty());
    }

    /// `kerneld.json` carries the default and the per-tool values by name.
    #[test]
    fn approval_expiry_and_per_tool_values_are_read_from_kerneld_json() {
        let c = kernel_config(
            &file(
                r#"{"owner":"o","capacity":1,"approval_expiry_ms":120000,"approval_expiry_by_tool":{"Bash":30000}}"#,
            ),
            BTreeSet::new(),
            BTreeMap::new(),
            BTreeSet::new(),
        );
        assert_eq!(c.approval_expiry_ms, 120_000);
        assert_eq!(
            c.approval_expiry_by_tool,
            BTreeMap::from([(ToolName::new("Bash"), 30_000)])
        );
    }
}
