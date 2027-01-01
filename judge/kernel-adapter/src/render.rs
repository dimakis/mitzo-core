//! A durable record, written as the scenarios write it.

use serde_json::Value;

use crate::world::{World, word};

/// Records the scenarios do not show. Each is the kernel's own bookkeeping,
/// and the reference model leaves it out of `observe.log` or has no such
/// record.
const NOT_SHOWN: &[&str] = &[
    // The start-up self-test's result.
    "kernel.self_test",
    // A command's receipt (`observe.receipts` shows those).
    "command.admitted",
    // The text of an input, beside the record that admits it.
    "content.input",
    // The credential every launch is given.
    "relay.credential_issued",
    // The day's count, beside the budget's own records.
    "budget.day_count",
];

/// The record, or `None` if scenarios do not show it. A record this crate
/// cannot write yet says so, and so never equals what a scenario expects.
pub fn record(world: &World, record: &Value) -> Option<String> {
    let kind = record["kind"].as_str().unwrap_or("?");
    if NOT_SHOWN.contains(&kind) {
        return None;
    }
    Some(shown(world, kind, record).unwrap_or_else(|| format!("{kind} unrendered")))
}

fn shown(world: &World, kind: &str, r: &Value) -> Option<String> {
    let op = || world.op_label(&r["op"]);
    let session = || world.session_label(&r["session"]);
    let turn = || world.input_label(&r["turn"]);
    let reason = || word(&r["reason"]);
    let cause = || word(&r["cause"]);
    let set = |key: &str| r[key] == true;
    Some(match kind {
        "kernel.started" => format!("{kind} epoch={}", r["epoch"]),
        "op.proposed" => format!("{kind} {} tool={}", op(), word(&r["tool"])),
        "op.awaiting_approval" => {
            let at_risk: Vec<String> = r["shown"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|id| world.op_label(id))
                .collect();
            let mut text = format!("{kind} {}", op());
            if !at_risk.is_empty() {
                text.push_str(&format!(" shown={}", at_risk.join(",")));
            }
            if let Some(more) = r["more"].as_u64() {
                text.push_str(&format!(" more={more}"));
            }
            text
        }
        "op.dispatching" | "op.interrupted" | "op.unknown_acknowledged" => {
            format!("{kind} {}", op())
        }
        "op.denied" => format!("{kind} {} reason={}", op(), reason()),
        "op.cancelled" if set("not_sent") => {
            format!("{kind} {} reason=not_sent cause={}", op(), reason())
        }
        "op.cancelled" => format!("{kind} {} reason={}", op(), reason()),
        "op.completed" | "op.failed" => {
            let mut text = format!("{kind} {}", op());
            if set("not_applied") {
                text.push_str(" not_applied=true");
            }
            if r["result"]["truncated"] == true {
                text.push_str(&format!(" truncated=true length={}", r["result"]["len"]));
            }
            text
        }
        "op.outcome_unknown" => {
            let scope = if set("local") { "local" } else { "external" };
            format!("{kind} {} reason={} scope={scope}", op(), reason())
        }
        "op.reconciled" => {
            let outcome = if set("ok") { "completed" } else { "failed" };
            let tag = if set("not_applied") {
                " not_applied=true"
            } else {
                ""
            };
            format!("{kind} {} outcome={outcome}{tag}", op())
        }
        "op.query_answer" => format!("{kind} {} answer={}", op(), word(&r["answer"])),
        "session.recovery_released" => format!("{kind} {} through={}", session(), op()),
        "adapter.protocol_violation" | "session.open" => {
            format!("{kind} {} instance={}", session(), r["instance"])
        }
        "provider.protocol_violation" => format!("{kind} {}", word(&r["provider"])),
        // The first launch of an owner's open, with nothing else set. The
        // rest (a later launch, a session opened for another, the names it
        // serves) is not written yet.
        "session.opening" => {
            let plain = r["opener"]["by"] == "owner" && r.get("serves").is_none();
            let mode = r["config"]["mode"].as_str().filter(|_| plain)?;
            format!(
                "{kind} {} instance={} mode={mode}",
                session(),
                r["instance"]
            )
        }
        "session.stopping" => format!("{kind} {} cause={}", session(), cause()),
        "session.quiesced" | "session.closed" | "session.close_requested" => {
            format!("{kind} {}", session())
        }
        "session.overrides_changed" => {
            let tools = r["tools"].as_array()?.iter().map(word);
            let tools: Vec<String> = tools.collect();
            format!("{kind} {} tools={}", session(), tools.join(","))
        }
        "session.cleanup" => format!("session.cleaned_up {}", session()),
        "session.unavailable" => format!("{kind} {} reason={}", session(), reason()),
        "grant.revoked" => {
            let cause = if set("expired") { "expired" } else { "owner" };
            format!("{kind} {} cause={cause}", session())
        }
        "turn.started" | "turn.waiting" => {
            let origin = &r["origin"];
            let origin = match origin["from"].as_str()? {
                "owner" => "owner".to_owned(),
                "agent" => format!("agent:{}", world.session_label(&origin["session"])),
                from => format!("{from}:{}", word(&origin["name"])),
            };
            format!("{kind} {} origin={origin}", turn())
        }
        "turn.cancelling" => format!("{kind} {} cause={}", turn(), cause()),
        "turn.ended" => format!("{kind} {} reason={}", turn(), reason()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_record_nobody_can_write_yet_is_never_left_out() {
        let world = World::default();
        let shown = record(&world, &json!({ "kind": "no.such_kind" }));
        assert_eq!(shown.as_deref(), Some("no.such_kind unrendered"));
        assert_eq!(record(&world, &json!({ "kind": "command.admitted" })), None);
    }

    #[test]
    fn a_label_nobody_gave_is_shown_as_the_kernels_own() {
        let op = json!({ "generation": 1, "n": 2 });
        let shown = record(
            &World::default(),
            &json!({ "kind": "op.dispatching", "op": op }),
        );
        assert_eq!(shown, Some(format!("op.dispatching ?{op}")));
    }
}
