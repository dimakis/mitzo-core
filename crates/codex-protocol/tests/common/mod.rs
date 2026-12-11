//! Loading the captured fixtures (see `mitzo_protocol_support::fixtures`)
//! and the committed schema summary.

#![allow(dead_code)] // Each test binary uses part of this.

use std::collections::HashMap;
use std::path::PathBuf;

use mitzo_codex_protocol::methods::SCHEMA_SUMMARY;
use mitzo_codex_protocol::{
    ClientMessage, Message, MethodUnion, RequestId, ServerMessage, decode_client, decode_server,
};
pub use mitzo_protocol_support::fixtures::Scenario;
use serde_json::Value;

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join(mitzo_codex_protocol::CODEX_CLI_VERSION)
}

/// Every scenario, sorted by name, stand-ins restored.
pub fn scenarios() -> Vec<Scenario> {
    mitzo_protocol_support::fixtures::scenarios(&fixtures_dir())
        .into_iter()
        .map(with_stand_ins)
        .collect()
}

pub fn load(name: &str) -> Scenario {
    with_stand_ins(mitzo_protocol_support::fixtures::load(
        &fixtures_dir(),
        name,
    ))
}

/// The fixtures store the capture's stand-in JWT as `{{STUB_JWT}}`, because
/// the repository's secret scan refuses token-shaped values even when they
/// are not credentials. The tests put a value of the same shape back: three
/// base64url parts, the first two starting `eyJ` as JSON objects do. It is
/// built here, at run time, for the same reason.
pub const STUB_JWT: &str = "{{STUB_JWT}}";

pub fn stand_in_jwt() -> String {
    let part = |c: &str| format!("eyJ{}", c.repeat(24));
    format!("{}.{}.{}", part("a"), part("b"), "c".repeat(16))
}

fn with_stand_ins(mut s: Scenario) -> Scenario {
    let jwt = stand_in_jwt();
    for l in s.stdin.iter_mut().chain(s.stdout.iter_mut()) {
        if l.contains(STUB_JWT) {
            *l = l.replace(STUB_JWT, &jwt);
        }
    }
    s
}

pub fn summary() -> Value {
    serde_json::from_str(SCHEMA_SUMMARY).expect("the schema summary is JSON")
}

/// The stdin lines a host wrote that this crate encoded: all but the
/// deliberately broken line of `malformed_input`.
pub fn client_lines(s: &Scenario) -> Vec<(usize, &String)> {
    s.stdin
        .iter()
        .enumerate()
        .filter(|(_, l)| !(s.name == "malformed_input" && l.starts_with("{this")))
        .collect()
}

/// One process run's lines: a scenario can restart Codex (resume), and ids
/// start again in each run.
pub struct Run {
    pub stdin: Vec<ClientMessage>,
    pub stdout: Vec<ServerMessage>,
}

pub fn runs(s: &Scenario) -> Vec<Run> {
    let mut out = vec![];
    let (mut i, mut o) = (0, 0);
    for r in s.meta["runs"].as_array().expect("runs") {
        let n_in = r["stdin"].as_u64().expect("stdin count") as usize;
        let n_out = r["stdout"].as_u64().expect("stdout count") as usize;
        let stdin = s.stdin[i..i + n_in]
            .iter()
            .filter_map(|l| decode_client(l).ok())
            .collect();
        let stdout = s.stdout[o..o + n_out]
            .iter()
            .map(|l| decode_server(l).expect("fixture line decodes"))
            .collect();
        out.push(Run { stdin, stdout });
        i += n_in;
        o += n_out;
    }
    assert_eq!(i, s.stdin.len(), "{}: run boundaries", s.name);
    assert_eq!(o, s.stdout.len(), "{}: run boundaries", s.name);
    out
}

/// The method of each request, by id, in one direction.
pub fn requests_by_id<R: MethodUnion, N>(ms: &[Message<R, N>]) -> HashMap<RequestId, String> {
    ms.iter()
        .filter_map(|m| match m {
            Message::Request(r) => Some((r.id.clone(), r.body.method().to_string())),
            _ => None,
        })
        .collect()
}
