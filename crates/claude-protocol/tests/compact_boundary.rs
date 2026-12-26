//! `system/compact_boundary` is typed, re-encodes without loss, and decodes
//! when its optional members are missing or null.
//!
//! No captured fixture compacts yet, so these lines follow the Agent SDK's
//! `SDKCompactBoundaryMessage`.

use mitzo_claude_protocol::output::{CompactBoundary, SystemMessage};
use mitzo_claude_protocol::{OutputMessage, decode_output};
use serde_json::{Value, json};

fn boundary(line: &Value) -> CompactBoundary {
    match decode_output(&line.to_string()).unwrap() {
        OutputMessage::System(SystemMessage::CompactBoundary(b)) => b,
        other => panic!("expected compact_boundary, got {other:?}"),
    }
}

#[test]
fn a_compact_boundary_is_typed_and_reencodes_as_written() {
    let line = json!({
        "type": "system", "subtype": "compact_boundary",
        "session_id": "s-1", "uuid": "u-1",
        "compact_metadata": {"trigger": "auto", "pre_tokens": 167_000, "later": true},
        "parent_uuid": null
    });
    let b = boundary(&line);
    assert_eq!(b.session_id, "s-1");
    assert_eq!(b.uuid, "u-1");
    let meta = b.compact_metadata.clone().unwrap();
    assert_eq!(meta.trigger.as_deref(), Some("auto"));
    assert_eq!(meta.pre_tokens, Some(167_000));
    assert_eq!(meta.extra.get("later"), Some(&json!(true)));
    let m = OutputMessage::System(SystemMessage::CompactBoundary(b));
    assert_eq!(m.to_value(), line);
}

#[test]
fn missing_or_null_metadata_still_decodes() {
    let bare = json!({"type": "system", "subtype": "compact_boundary",
        "session_id": "s", "uuid": "u"});
    assert_eq!(boundary(&bare).compact_metadata, None);
    let null = json!({"type": "system", "subtype": "compact_boundary",
        "session_id": "s", "uuid": "u", "compact_metadata": null});
    assert_eq!(boundary(&null).compact_metadata, None);
    let partial = json!({"type": "system", "subtype": "compact_boundary",
        "session_id": "s", "uuid": "u",
        "compact_metadata": {"trigger": "manual", "pre_tokens": null}});
    let meta = boundary(&partial).compact_metadata.unwrap();
    assert_eq!(meta.trigger.as_deref(), Some("manual"));
    assert_eq!(meta.pre_tokens, None);
}
