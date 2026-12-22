//! `mitzo-relay`: run one session's relay as a child of the kernel.
//!
//! ```text
//! mitzo-relay --name NAME [--provider anthropic-messages|openai-chat|openai-responses]
//!     [--base-url URL] --model ID [--model ID ...] [--profile NAME]
//!     [--answer-timeout SECONDS] [--access-log PATH]
//! ```
//!
//! The provider (default `anthropic-messages`) fixes the routes, body rules and
//! credential form. The base URL (default the provider's public address) is
//! `https://host[:port][/prefix]`, with no user information, query or
//! fragment; the kernel passes it from the account's custodian, never from
//! the session. An `openai-chat` or `openai-responses` relay takes exactly
//! one `--model`. A profile names the provider it was recorded from
//! (`claude-code-2.1.322` for `anthropic-messages`, `codex-0.171.0` for
//! `openai-responses`); any other pairing is refused.
//!
//! The relay keeps no budget: it asks its host before every forward, over
//! its standard input and output (`mitzo_relay::control::wire`).
//!
//! The request policy ([`mitzo_relay::RequestPolicy`]) is default deny: the
//! relay accepts only the listed models, user-defined tools, inline content,
//! the default headers and no betas. It is widened only by one named, versioned
//! profile compiled into the relay ([`mitzo_relay::policy::PROFILES`]), never
//! by individual betas, fields, types or headers on the command line: those
//! would let a launch widen the policy outside any reviewed profile.
//!
//! The arguments carry no secret. The enrolment arrives on standard input,
//! which must be a pipe or socket:
//!
//! ```text
//! mitzo-relay-enrolment 1
//! kind anthropic-api-key|anthropic-oauth|openai-api-key
//! expires-at UNIX-SECONDS|none
//! stand-in 64-LOWER-HEX
//! credential VALUE
//! end
//! ```
//!
//! After `end`, standard input carries the host's answers, one JSON line
//! each. Standard output carries the relay's frames: first
//! `{"type":"ready","port":P,"v":2}`, then asks, reports and, when it stops,
//! one final report. The relay waits at most `--answer-timeout` seconds
//! (1 to 600, default 30) for each answer. It stops when standard input
//! reaches end of file, so it does not outlive the kernel.
//!
//! Exit codes: 0 stopped by end of input; 2 refused (usage, enrolment or a
//! non-pipe input); 3 could not start; 4 the host broke the control
//! protocol. Diagnostics on standard error are fixed messages with stable
//! codes; they never contain an enrolled value.

use mitzo_relay::{
    BaseUrl, Credential, CredentialKind, DEFAULT_ANSWER_TIMEOUT, EnrolError, HostLink,
    JsonLinesLog, PipeHost, Provider, Relay, RelayConfig, RequestPolicy, StandIn, SystemClock,
    Upstream,
};
use std::io::{self, BufRead, Read};
use std::os::fd::AsFd;
use std::os::unix::fs::FileTypeExt;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zeroize::Zeroizing;

/// Largest enrolment accepted on standard input.
const MAX_ENROLMENT: u64 = 16 * 1024;
/// Longest `--answer-timeout`, in seconds.
const MAX_ANSWER_TIMEOUT: u64 = 600;

struct Args {
    name: String,
    answer_timeout: Duration,
    base_url: BaseUrl,
    policy: RequestPolicy,
    access_log: Option<String>,
}

const USAGE: &str = "mitzo-relay --name NAME [--provider anthropic-messages|openai-chat|openai-responses] [--base-url URL] \
--model ID [--model ID ...] [--profile NAME] [--answer-timeout SECONDS] [--access-log PATH]";

fn usage(code: &str) -> ExitCode {
    eprintln!("mitzo-relay: refused ({code}). Usage: {USAGE}");
    ExitCode::from(2)
}

fn parse_args() -> Result<Args, &'static str> {
    let mut it = std::env::args().skip(1);
    let (mut name, mut answer_timeout, mut access_log) = (None, None, None);
    let (mut provider, mut base_url) = (None, None);
    let mut policy = RequestPolicy::new(&[]);
    let mut profile = None;
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or("usage_value_missing");
        match a.as_str() {
            "--name" => name = Some(value()?),
            "--answer-timeout" => {
                if answer_timeout.is_some() {
                    return Err("usage_answer_timeout_repeated");
                }
                let secs = value()?
                    .parse::<u64>()
                    .ok()
                    .filter(|s| (1..=MAX_ANSWER_TIMEOUT).contains(s))
                    .ok_or("usage_answer_timeout_invalid")?;
                answer_timeout = Some(Duration::from_secs(secs));
            }
            "--model" => policy.models.push(value()?),
            "--profile" => {
                // One profile per session: a session runs one harness version.
                if profile.is_some() {
                    return Err("usage_profile_repeated");
                }
                profile =
                    Some(mitzo_relay::policy::profile(&value()?).ok_or("usage_profile_unknown")?);
            }
            "--provider" => {
                if provider.is_some() {
                    return Err("usage_provider_repeated");
                }
                provider = Some(Provider::parse(&value()?).ok_or("usage_provider_unknown")?);
            }
            "--base-url" => {
                if base_url.is_some() {
                    return Err("usage_base_url_repeated");
                }
                base_url = Some(BaseUrl::parse(&value()?).map_err(|e| e.code())?);
            }
            "--access-log" => access_log = Some(value()?),
            // Unknown flags are refused: any attempt to pass a credential, the
            // former free-form widening flags (--beta, --tool-type, --field,
            // --block-type, --source-type, --anthropic-header), and the former
            // --budget, which the host now keeps.
            _ => return Err("usage_unknown_argument"),
        }
    }
    let provider = provider.unwrap_or(Provider::AnthropicMessages);
    policy.provider = provider;
    if policy.models.is_empty() {
        return Err("usage_model_missing");
    }
    if let Some(p) = profile {
        // A profile records what one harness sends to one provider.
        if p.provider != provider {
            return Err("usage_profile_provider_mismatch");
        }
        policy = policy.apply(p);
    }
    if provider.one_model() && policy.models.len() != 1 {
        return Err("usage_model_not_one");
    }
    Ok(Args {
        name: name.ok_or("usage_name_missing")?,
        answer_timeout: answer_timeout.unwrap_or(DEFAULT_ANSWER_TIMEOUT),
        base_url: base_url.unwrap_or_else(|| provider.public_base_url()),
        policy,
        access_log,
    })
}

/// Standard input must be a pipe or a socket: never a terminal or a file,
/// which could leave the credential on disk or in a shell's history.
fn stdin_is_pipe() -> bool {
    let Ok(fd) = io::stdin().as_fd().try_clone_to_owned() else {
        return false;
    };
    match std::fs::File::from(fd).metadata() {
        Ok(m) => m.file_type().is_fifo() || m.file_type().is_socket(),
        Err(_) => false,
    }
}

#[derive(Debug)]
enum FrameError {
    Syntax,
    Enrol(EnrolError),
    StandIn,
}

impl FrameError {
    fn code(&self) -> &'static str {
        match self {
            FrameError::Syntax => "enrolment_syntax",
            FrameError::Enrol(e) => e.code(),
            FrameError::StandIn => "stand_in_invalid",
        }
    }
}

/// Read one field line `key value`, zeroed on drop.
fn field(r: &mut impl BufRead, key: &str) -> Result<Zeroizing<String>, FrameError> {
    let mut line = Zeroizing::new(String::new());
    r.read_line(&mut line).map_err(|_| FrameError::Syntax)?;
    let value = line.strip_suffix('\n').ok_or(FrameError::Syntax)?;
    let value = value
        .strip_prefix(key)
        .and_then(|v| v.strip_prefix(' '))
        .ok_or(FrameError::Syntax)?;
    Ok(Zeroizing::new(value.to_string()))
}

fn read_enrolment(r: &mut impl BufRead) -> Result<(StandIn, Credential), FrameError> {
    let mut header = String::new();
    r.read_line(&mut header).map_err(|_| FrameError::Syntax)?;
    if header != "mitzo-relay-enrolment 1\n" {
        return Err(FrameError::Syntax);
    }
    let kind = CredentialKind::parse(&field(r, "kind")?).map_err(FrameError::Enrol)?;
    let expires = field(r, "expires-at")?;
    let expires_at = match expires.as_str() {
        "none" => None,
        s if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            let secs: u64 = s.parse().map_err(|_| FrameError::Syntax)?;
            Some(
                UNIX_EPOCH
                    .checked_add(Duration::from_secs(secs))
                    .ok_or(FrameError::Syntax)?,
            )
        }
        _ => return Err(FrameError::Syntax),
    };
    let stand_in = StandIn::parse(&field(r, "stand-in")?).map_err(|_| FrameError::StandIn)?;
    let value = field(r, "credential")?;
    let credential = Credential::enrol(kind, value.as_bytes(), expires_at, SystemTime::now())
        .map_err(FrameError::Enrol)?;
    let mut end = String::new();
    r.read_line(&mut end).map_err(|_| FrameError::Syntax)?;
    if end != "end\n" {
        return Err(FrameError::Syntax);
    }
    Ok((stand_in, credential))
}

fn main() -> ExitCode {
    if let Err(e) = mitzo_crypto_provider::check() {
        eprintln!("mitzo-relay: refused: {e}");
        return ExitCode::from(2);
    }
    let args = match parse_args() {
        Ok(a) => a,
        Err(code) => return usage(code),
    };
    if !stdin_is_pipe() {
        eprintln!("mitzo-relay: refused: the enrolment must arrive on a pipe (stdin_not_pipe)");
        return ExitCode::from(2);
    }
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let (stand_in, credential) = {
        let mut limited = (&mut input).take(MAX_ENROLMENT);
        match read_enrolment(&mut limited) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("mitzo-relay: refused: invalid enrolment ({})", e.code());
                return ExitCode::from(2);
            }
        }
    };

    let log: Arc<dyn mitzo_relay::AccessLog> = match &args.access_log {
        Some(p) => match JsonLinesLog::open(std::path::Path::new(p)) {
            Ok(l) => Arc::new(l),
            Err(_) => {
                eprintln!("mitzo-relay: could not open the access log (access_log_open_failed)");
                return ExitCode::from(3);
            }
        },
        None => Arc::new(StderrLog),
    };
    let upstream = match Upstream::public(&args.base_url) {
        Ok(u) => u,
        Err(_) => {
            eprintln!("mitzo-relay: could not start (upstream_invalid)");
            return ExitCode::from(3);
        }
    };
    let pipe = PipeHost::new(Box::new(io::stdout()), args.answer_timeout);
    let mut config = RelayConfig::with_host(
        &args.name,
        stand_in,
        credential,
        upstream,
        HostLink::pipe(pipe.clone()),
        args.policy,
    );
    config.clock = Arc::new(SystemClock);
    let relay = match Relay::bind(config, log) {
        Ok(r) => r,
        Err(e) => {
            // Bind errors carry only fixed codes or OS error kinds.
            eprintln!("mitzo-relay: could not start ({:?}: {})", e.kind(), e);
            return ExitCode::from(3);
        }
    };
    let handle = match relay.spawn() {
        Ok(h) => h,
        Err(e) => {
            eprintln!("mitzo-relay: could not start ({:?})", e.kind());
            return ExitCode::from(3);
        }
    };
    if pipe.ready(handle.local_addr().port()).is_err() {
        eprintln!("mitzo-relay: could not report readiness (ready_write_failed)");
        return ExitCode::from(3);
    }
    // Take the host's answers until it closes our input. The same buffered
    // reader read the enrolment, so no answer it buffered is lost.
    let read = pipe.read_answers(&mut input);
    handle.shutdown();
    match read {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // Wire errors carry fixed codes and no frame text.
            eprintln!("mitzo-relay: the host broke the control protocol ({e})");
            ExitCode::from(4)
        }
    }
}

/// Access records as JSON lines on standard error.
#[derive(Debug)]
struct StderrLog;

impl mitzo_relay::AccessLog for StderrLog {
    fn record(&self, relay: &str, r: &mitzo_relay::AccessRecord) {
        eprintln!("{}", r.to_json(relay));
    }
}
