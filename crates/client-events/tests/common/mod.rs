//! Event builders shared by the integration tests.

#![allow(dead_code)]

use std::hash::{DefaultHasher, Hash, Hasher};

use mitzo_client_events::event::*;
use mitzo_client_events::{Digest, Name, OperationId, Origin, Principal, SessionId, TurnId};
use serde_json::json;

pub fn sid(s: &str) -> SessionId {
    SessionId::new(s).unwrap()
}

/// The turn a test names `label`. A turn ID is 32 hex digits; the test's
/// label is hashed into one at run time, the same label giving the same ID
/// within a run.
pub fn tid(label: &str) -> TurnId {
    let half = |salt: u8| {
        let mut h = DefaultHasher::new();
        (salt, label).hash(&mut h);
        u128::from(h.finish())
    };
    TurnId::from_bits((half(1) << 64) | half(2))
}

pub fn oid(s: &str) -> OperationId {
    OperationId::new(s).unwrap()
}

pub fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

pub fn digest(byte: u8) -> Digest {
    Digest::new(format!("sha256:{}", format!("{byte:02x}").repeat(32))).unwrap()
}

pub fn opening(opened_by: Principal) -> Event {
    Event::SessionOpening(SessionOpening {
        instance: 1,
        backend: "macos-local".into(),
        manifest_digest: digest(1),
        launch_digest: digest(2),
        instructions_digest: None,
        mode: Mode::Agent,
        overrides: vec![],
        opened_by,
        opened_for: None,
        start_kind: StartKind::Resume,
    })
}

pub fn open() -> Event {
    Event::SessionOpen(SessionOpen { instance: 1 })
}

pub fn started(turn: &str, prompt: &str) -> Event {
    Event::TurnStarted(TurnStarted {
        turn: tid(turn),
        origin: Origin::Owner,
        from_steer: None,
        input_digest: digest(3),
        content: Some(InputContent {
            prompt: prompt.into(),
            seed: None,
        }),
    })
}

pub fn output(turn: &str, text: &str) -> Event {
    Event::TurnContent(TurnContent {
        turn: tid(turn),
        kind: ContentKind::Assistant,
        op: None,
        content: Some(DisplayContent {
            body: json!({"text": text}),
        }),
    })
}

pub fn proposed(op: &str, turn: &str, command: &str) -> Event {
    Event::OpProposed(OpProposed {
        op: oid(op),
        turn: Some(tid(turn)),
        instance: 1,
        tool_call_id: Some(format!("toolu_{op}")),
        tool: "Bash".into(),
        kind: OpKind::Native,
        class: EffectClass::Effectful,
        policy_revision: 1,
        arguments_digest: digest(4),
        binding_digest: None,
        content: Some(ArgumentsContent {
            arguments: json!({"command": command}),
            write: None,
        }),
    })
}

pub fn ended(turn: &str) -> Event {
    Event::TurnEnded(TurnEnded {
        turn: tid(turn),
        reason: TurnEndReason::Completed,
    })
}

pub fn kernel_started(epoch: u64) -> Event {
    Event::KernelStarted(KernelStarted { epoch })
}

/// A session-scoped step entry.
pub fn s(session: &str, e: Event) -> (Option<SessionId>, Event) {
    (Some(sid(session)), e)
}

/// An installation step entry.
pub fn i(e: Event) -> (Option<SessionId>, Event) {
    (None, e)
}
