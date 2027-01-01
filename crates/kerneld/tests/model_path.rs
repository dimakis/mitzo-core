//! The real-model path through `mitzo-kerneld`'s own wiring, on every
//! platform and with no model call (MVP 1, lines 2.8 and 2.9).
//!
//! A session reaches a model only through its own relay, which holds the
//! credential the owner enrolled; the harness holds a stand-in. The relay
//! crate tests each credential kind on its own, and the macOS walking
//! skeleton (`tests/session.rs`) runs a contained session with an API key.
//! Neither runs the owner's personal Claude account, an `anthropic-oauth`
//! credential, through the daemon's custodian into the relay. This does, with
//! the pieces the daemon uses at each launch:
//!
//! 1. `mitzo-kerneld account enrol --kind anthropic-oauth`, the value on
//!    standard input, as the owner runs it at the Mac;
//! 2. [`FileCustodian::issue`], the block the kernel asks for at launch;
//! 3. [`session::relay_setup`], the daemon's own closure, building the
//!    session's relay from that block;
//! 4. the relay, forwarding to a TLS stub upstream verified against its own
//!    certificate authority, as the daemon's `ca_pem` does.
//!
//! What it shows: a request carrying the stand-in the way Claude Code sends
//! it (`x-api-key`) reaches the upstream as `authorization: Bearer` with the
//! enrolled value and the OAuth beta flag, with no `x-api-key` and no
//! stand-in; a request with any other key is refused and nothing is
//! forwarded; and the enrolled value is in no access record.
//!
//! A second test has two accounts of one kind, one at the harness's address
//! and one at its own, each relay running beside the other: each upstream
//! gets its own account's key and never the other's.
//!
//! Whether Anthropic's API accepts the owner's credential through the relay
//! is not shown here. That is a live check, run by hand on Haiku and named
//! in the pull request, never in CI.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use mitzo_client_transport::account::KeyValue;
use mitzo_crypto_provider::digest::sha256 as digest;
use mitzo_harness::HarnessKind;
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::{CredentialProfile, Custodian, IssueRequest};
use mitzo_kerneld::custodian::{AccountStore, Enrolment, FileCustodian};
use mitzo_kerneld::session::{
    AccountAddress, HarnessSection, RelaySection, account_upstreams, relay_setup,
};
use mitzo_relay::control::LocalBudget;
use mitzo_relay::{HostLink, MemoryLog, Relay, StandIn};
use mitzo_session_harness::{StubResponse, StubUpstream, messages_responder};

const BIN: &str = env!("CARGO_BIN_EXE_mitzo-kerneld");
const LABEL: &str = "personal";
const MODEL: &str = "claude-haiku-5-5";
/// Shaped like a Claude account's long-lived token (`claude setup-token`),
/// so the relay's kind check sees what it would at the Mac.
const OAUTH: &str = "sk-ant-oat01-mitzo-kerneld-model-path-test-credential-0123456789";
const OAUTH_BETA: &str = "oauth-2025-04-20";

fn sha256(bytes: &[u8]) -> String {
    let hex: String = digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

/// `mitzo-kerneld account enrol` with `extra` flags, the value on standard
/// input.
fn enrol_with(dir: &Path, kind: &str, extra: &[&str], value: &str) -> Output {
    let mut child = Command::new(BIN)
        .args(["account", "enrol", LABEL, "--kind", kind])
        .args(extra)
        .arg("--data-dir")
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(format!("{value}\n").as_bytes())
        .expect("the value is written");
    let out = child.wait_with_output().expect("the binary exits");
    let shown = [&out.stdout[..], &out.stderr[..]].concat();
    assert!(
        !String::from_utf8_lossy(&shown).contains(value),
        "account enrol printed the value"
    );
    out
}

/// `mitzo-kerneld account enrol`, which must succeed.
fn enrol(dir: &Path, kind: &str, value: &str) {
    let out = enrol_with(dir, kind, &[], value);
    assert!(
        out.status.success(),
        "account enrol: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// One request to the relay, as Claude Code makes it with a key: the
/// stand-in in `x-api-key`. Returns the status code.
fn messages(relay: SocketAddr, key: &str) -> u16 {
    let body = format!(
        r#"{{"model":"{MODEL}","max_tokens":8,"messages":[{{"role":"user","content":"hi"}}]}}"#
    );
    let req = format!(
        "POST /v1/messages HTTP/1.1\r\nhost: 127.0.0.1\r\nx-api-key: {key}\r\nanthropic-version: 2023-06-01\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut s = TcpStream::connect(relay).expect("the relay accepts");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    s.write_all(req.as_bytes()).expect("the request is written");
    let mut out = Vec::new();
    s.read_to_end(&mut out).expect("the relay answers");
    let text = String::from_utf8_lossy(&out);
    text.split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or_else(|| panic!("no status line in {text:?}"))
}

struct Rig {
    _dirs: (tempfile::TempDir, tempfile::TempDir),
    data: PathBuf,
    harness: HarnessSection,
    stub: StubUpstream,
}

fn rig() -> Rig {
    let data = tempfile::tempdir().unwrap();
    let files = tempfile::tempdir().unwrap();
    let program = files.path().join("claude");
    std::fs::write(&program, b"not really claude").unwrap();
    let stub = StubUpstream::start(messages_responder("stub-reply")).unwrap();
    let ca = files.path().join("stub-ca.pem");
    std::fs::write(&ca, stub.ca_pem()).unwrap();
    let harness = HarnessSection {
        kind: HarnessKind::ClaudeCode,
        program,
        digest: sha256(b"not really claude"),
        model: MODEL.into(),
        exec_roots: Vec::new(),
        read_roots: Vec::new(),
        tools: Vec::new(),
        mitzo_tools: Vec::new(),
        instructions: None,
        instructions_dir: None,
        relay: RelaySection {
            base_url: format!("https://localhost:{}", stub.addr().port()),
            ca_pem: Some(ca),
            budget: None,
        },
    };
    Rig {
        data: data.path().to_owned(),
        _dirs: (data, files),
        harness,
        stub,
    }
}

fn request() -> IssueRequest {
    IssueRequest {
        label: LABEL.into(),
        profile: CredentialProfile::Model,
        session: SessionId(1),
        instance: InstanceNo(1),
        scope: None,
    }
}

#[test]
fn an_enrolled_claude_account_reaches_the_upstream_only_through_the_sessions_relay() {
    let r = rig();
    enrol(&r.data, "anthropic-oauth", OAUTH);

    // Launch: the custodian issues the block, and the daemon's relay setup
    // builds the session's relay from it with a fresh stand-in.
    let block = FileCustodian::system(&r.data)
        .issue(&request())
        .expect("the custodian issues the enrolled credential");
    assert_eq!(block.kind, "anthropic-oauth");
    assert!(
        !format!("{block:?}").contains(OAUTH),
        "the block shows its value"
    );
    let stand_in = StandIn::generate().unwrap();
    let presented = stand_in.expose().to_owned();
    let setup = relay_setup(&r.harness, &BTreeMap::new()).expect("the relay setup is built");
    let host = HostLink::embedded(Arc::new(LocalBudget::new(8)));
    let config = setup("model-path", stand_in, &[block], host).expect("the relay is configured");
    let log = Arc::new(MemoryLog::default());
    let relay = Relay::bind(config, log.clone())
        .expect("the relay binds")
        .spawn()
        .expect("the relay runs");
    let at = relay.local_addr();

    // The harness's request, with the stand-in it was given.
    assert_eq!(messages(at, &presented), 200);
    let seen = r.stub.requests();
    assert_eq!(seen.len(), 1, "one request reached the upstream");
    let up = &seen[0];
    assert_eq!(up.path(), "/v1/messages");
    assert_eq!(up.header("authorization"), [format!("Bearer {OAUTH}")]);
    assert!(
        up.header("x-api-key").is_empty(),
        "an x-api-key went upstream"
    );
    assert!(
        up.header("anthropic-beta")
            .iter()
            .any(|b| b.split(',').any(|f| f.trim() == OAUTH_BETA)),
        "no OAuth beta flag: {:?}",
        up.header("anthropic-beta")
    );
    let upstream_text = format!("{:?}{}", up.headers, String::from_utf8_lossy(&up.body));
    assert!(
        !upstream_text.contains(&presented),
        "the stand-in went upstream"
    );

    // Any other key is refused, and nothing more is forwarded.
    assert_eq!(messages(at, "sk-ant-api03-not-the-stand-in-value"), 401);
    assert_eq!(messages(at, OAUTH), 401, "the real value is not a key here");
    assert_eq!(r.stub.requests().len(), 1);

    relay.shutdown();
    let records = format!("{:?}", log.records());
    assert!(!records.contains(OAUTH), "the value is in an access record");
    assert!(
        !records.contains(&presented),
        "the stand-in is in an access record"
    );
}

/// Two accounts of one kind: the owner's at the harness's address, and a
/// work key at a gateway with a path and a certificate authority of its own.
/// Both relays run at once, and each upstream gets its own account's key.
#[test]
fn each_account_goes_to_its_own_address_and_never_to_the_others() {
    const PERSONAL: &str = "sk-ant-api03-mitzo-model-path-test-personal-key";
    const WORK: &str = "mitzo-model-path-test-gateway-key";
    let r = rig();
    let gateway = StubUpstream::start(Arc::new(|_| StubResponse::json(200, "{}".into()))).unwrap();
    let ca = r.data.join("gateway-ca.pem");
    std::fs::write(&ca, gateway.ca_pem()).unwrap();
    let own = AccountAddress {
        base_url: format!("https://localhost:{}/anthropic", gateway.addr().port()),
        ca_pem: Some(ca),
    };
    let accounts = account_upstreams(&BTreeMap::from([("work".to_owned(), own)])).unwrap();
    let setup = relay_setup(&r.harness, &accounts).unwrap();

    let store = AccountStore::new(&r.data);
    let relays = [(LABEL, PERSONAL), ("work", WORK)].map(|(label, value)| {
        let enrolment = Enrolment {
            kind: "anthropic-api-key".into(),
            models: BTreeSet::new(),
            expiry_ms: None,
            value: KeyValue::new(value),
        };
        store.enrol(label, &enrolment, 1).unwrap();
        let block = FileCustodian::system(&r.data)
            .issue(&IssueRequest {
                label: label.into(),
                ..request()
            })
            .unwrap();
        let stand_in = StandIn::generate().unwrap();
        let presented = stand_in.expose().to_owned();
        let host = HostLink::embedded(Arc::new(LocalBudget::new(8)));
        let config = setup(label, stand_in, &[block], host).unwrap();
        let relay = Relay::bind(config, Arc::new(MemoryLog::default()))
            .unwrap()
            .spawn()
            .unwrap();
        (relay, presented)
    });
    for (relay, presented) in &relays {
        assert_eq!(messages(relay.local_addr(), presented), 200);
    }
    for (stub, path, key) in [
        (&r.stub, "/v1/messages", PERSONAL),
        (&gateway, "/anthropic/v1/messages", WORK),
    ] {
        let seen = stub.requests();
        assert_eq!(seen.len(), 1, "{path}");
        assert_eq!(seen[0].path(), path);
        assert_eq!(seen[0].header("x-api-key"), [key]);
        assert!(seen[0].header("authorization").is_empty(), "{path}");
    }
    for (relay, _) in relays {
        relay.shutdown();
    }
}

/// `account enrol` refuses, at the Mac, a value the relay would refuse at
/// every launch, and stores nothing; the refusal names the relay's code and
/// never the value. Without this, the owner learned of a wrong value only
/// when his first chat failed to launch.
#[test]
fn enrolment_refuses_what_the_relay_would_refuse_at_launch() {
    let r = rig();
    let now_ms = u64::try_from(
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let api_key = "sk-ant-api03-an-api-key-declared-as-oauth";
    let past = (now_ms - 1_000).to_string();
    let cases: [(&str, &[&str], &str); 3] = [
        (api_key, &[], "credential_kind_mismatch"),
        (OAUTH, &["--expiry", &past], "expired"),
        ("sk-ant-oat01-short", &[], "too_short"),
    ];
    for (value, extra, code) in cases {
        let out = enrol_with(&r.data, "anthropic-oauth", extra, value);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "{value:?} was enrolled");
        assert!(err.contains(code), "{value:?}: {err}");
        assert!(!err.contains(value), "the refusal shows the value: {err}");
        assert!(
            FileCustodian::system(&r.data).issue(&request()).is_err(),
            "{value:?} was stored"
        );
    }
    assert!(r.stub.requests().is_empty());
}

/// An unknown kind is the kind's error, listing the kinds enrolment takes,
/// not a refusal of the value.
#[test]
fn an_unknown_kind_is_refused_with_the_kinds_it_takes() {
    let r = rig();
    let out = enrol_with(&r.data, "anthropic", &[], OAUTH);
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success());
    assert!(
        err.contains("is not one of anthropic-api-key, anthropic-oauth, openai-api-key"),
        "{err}"
    );
    assert!(!err.contains("the value is refused"), "{err}");
    assert!(FileCustodian::system(&r.data).issue(&request()).is_err());
}

/// The same value under the kind it is enrolled as reaches the relay; with
/// a future expiry, it is issued and configured.
#[test]
fn an_unexpired_enrolment_with_an_expiry_is_issued_with_it() {
    let r = rig();
    let later = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis()
        + 86_400_000;
    let out = enrol_with(
        &r.data,
        "anthropic-oauth",
        &["--expiry", &later.to_string()],
        OAUTH,
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let block = FileCustodian::system(&r.data).issue(&request()).unwrap();
    assert_eq!(block.expiry, Some(u64::try_from(later).unwrap()));
    let setup = relay_setup(&r.harness, &BTreeMap::new()).unwrap();
    let host = HostLink::embedded(Arc::new(LocalBudget::new(0)));
    assert!(setup("model-path", StandIn::generate().unwrap(), &[block], host).is_ok());
}
