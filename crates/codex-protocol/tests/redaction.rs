//! `Debug` output hides credentials at every level a host can print: the
//! answer types, the messages that carry them, the method unions, and the
//! decode and line errors that keep a raw line. The wire encoding keeps
//! them, as it must.

use mitzo_codex_protocol::client::ClientRequest;
use mitzo_codex_protocol::server::{AttestationGenerateResponse, ChatgptAuthTokensRefreshResponse};
use mitzo_codex_protocol::{
    ClientMessage, Extra, LineError, Message, Notification, Request, RequestId, Response,
    ServerMessage, WireMessage, decode_client, decode_server,
};
use serde_json::json;

/// A value that must never appear in debug output. Built at run time, so
/// the repository's secret scan has nothing to match.
fn secret(n: u32) -> String {
    format!("mitzo-secret-{n}-{}", "x".repeat(8))
}

fn hidden(debug: &str, s: &str) {
    assert!(!debug.contains(s), "secret printed: {debug}");
    assert!(debug.contains("<redacted>"), "nothing redacted: {debug}");
}

#[test]
fn answers_carrying_tokens_print_redacted_at_every_level() {
    let token = secret(1);
    let refresh = ChatgptAuthTokensRefreshResponse {
        access_token: token.clone(),
        chatgpt_account_id: "acct".into(),
        extra: Extra::new(),
    };
    hidden(&format!("{refresh:?}"), &token);
    let response = Response::new(RequestId::Integer(4), &refresh);
    hidden(&format!("{response:?}"), &token);
    let message: ClientMessage = response.clone().into();
    hidden(&format!("{message:?}"), &token);
    // The line written keeps it.
    assert!(message.checked_line().unwrap().contains(&token));

    let att = secret(2);
    let response = Response::new(
        RequestId::Integer(5),
        &AttestationGenerateResponse {
            token: att.clone(),
            extra: Extra::new(),
        },
    );
    hidden(&format!("{response:?}"), &att);
}

#[test]
fn sign_in_requests_print_redacted() {
    for (kind, member) in [("apiKey", "apiKey"), ("chatgptAuthTokens", "accessToken")] {
        let s = secret(3);
        let body = ClientRequest::Named {
            method: "account/login/start".into(),
            params: Some(json!({"type": kind, member: s})),
        };
        hidden(&format!("{body:?}"), &s);
        let m: ClientMessage = Request::new(1, body).into();
        hidden(&format!("{m:?}"), &s);
        assert!(m.encode().contains(&s));
    }
}

#[test]
fn credential_members_anywhere_in_a_message_print_redacted() {
    let s = secret(4);
    // In a typed request's extra members, and in the envelope's.
    let line = json!({"id": 1, "method": "initialize", "x": {"authorization": s},
        "params": {"clientInfo": {"name": "n", "version": "1"}, "apiKey": s}})
    .to_string();
    let m = decode_client(&line).unwrap();
    hidden(&format!("{m:?}"), &s);
    // A notification Codex sends.
    let line = json!({"method": "account/updated", "params": {"refreshToken": s}}).to_string();
    let m: ServerMessage = decode_server(&line).unwrap();
    assert!(matches!(m, Message::Notification(Notification { .. })));
    hidden(&format!("{m:?}"), &s);
}

#[test]
fn errors_keeping_a_raw_line_print_it_redacted() {
    let s = secret(5);
    // A typed message missing a required member: the line is kept whole.
    let line = json!({"id": 1, "method": "turn/start", "params": {"accessToken": s}}).to_string();
    let e = decode_client(&line).unwrap_err();
    assert!(e.line.contains(&s), "the error keeps the line");
    hidden(&format!("{e:?}"), &s);
    assert!(!e.to_string().contains(&s));
    let le = LineError::Undecodable(e);
    hidden(&format!("{le:?}"), &s);
    // A broken line that names a credential is withheld from debug output.
    let broken = format!("{{\"accessToken\":\"{s}\"");
    let e = decode_server(&broken).unwrap_err();
    let d = format!("{e:?}");
    assert!(!d.contains(&s) && d.contains("withheld"), "{d}");
}
