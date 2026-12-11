//! Driving one instance through a check: every event recorded with its
//! arrival time, and small helpers for the gate's side of the protocol.

use std::time::{Duration, Instant};

use mitzo_harness::{Command, Event, GateRoute, InputId, SendError};

use crate::fixture::{Ended, Instance};

/// One part from the owner: how the suites' prompts and steers are sent.
pub fn owner(text: impl Into<String>) -> Vec<mitzo_harness::InputPart> {
    vec![mitzo_harness::InputPart {
        origin: mitzo_harness::Origin::Owner,
        text: text.into(),
    }]
}

/// The stub model's requests, for evidence: scene, step, the model and the
/// start of the conversation's first user text.
pub fn requests_summary(log: &mitzo_session_harness::ScriptLog) -> String {
    log.model_requests()
        .iter()
        .map(|r| {
            let messages = r.body["messages"].as_array().cloned().unwrap_or_default();
            let last = messages
                .iter()
                .rev()
                .find(|m| m["role"] == "user")
                .map(|m| m["content"].to_string())
                .unwrap_or_default();
            let tail: String = last
                .chars()
                .rev()
                .take(120)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            format!(
                "[{} step {} of {} messages, model {}, last user ...{tail:?}]",
                r.scene.as_deref().unwrap_or("-"),
                r.step,
                messages.len(),
                r.body["model"].as_str().unwrap_or("?"),
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One instance under a check, with what it reported so far.
pub struct Drive {
    pub inst: Instance,
    pub seen: Vec<(Instant, Event)>,
}

impl std::fmt::Debug for Drive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Drive")
            .field("inst", &self.inst)
            .field("events", &self.seen.len())
            .finish()
    }
}

impl Drive {
    pub fn new(inst: Instance) -> Self {
        Drive {
            inst,
            seen: Vec::new(),
        }
    }

    pub fn send(&mut self, c: Command) -> Result<(), SendError> {
        self.inst.adapter().send(c)
    }

    pub fn prompt(&mut self, input: &str, text: &str) -> Result<InputId, String> {
        let id = InputId::new(input)?;
        self.send(Command::Prompt {
            input: id.clone(),
            parts: owner(text),
        })
        .map_err(|e| format!("prompt not sent: {e}"))?;
        Ok(id)
    }

    /// The next event within `limit`, recorded.
    pub fn next(&mut self, limit: Duration) -> Option<Event> {
        let e = self.inst.adapter().next_event(limit)?;
        self.seen.push((Instant::now(), e.clone()));
        Some(e)
    }

    /// Read events until `stop` says so or `limit` passes, calling `on` for
    /// each. Returns whether `stop` was met.
    pub fn pump(
        &mut self,
        limit: Duration,
        mut on: impl FnMut(&mut Drive, &Event) -> bool,
    ) -> bool {
        let end = Instant::now() + limit;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            if let Some(e) = self.next(left.min(Duration::from_millis(250)))
                && on(self, &e)
            {
                return true;
            }
        }
    }

    /// Read and record events for `d`, answering nothing.
    pub fn idle(&mut self, d: Duration) {
        self.pump(d, |_, _| false);
    }

    /// Answer a gate report.
    pub fn answer(&mut self, tool_call: &str, route: GateRoute, allow: bool) -> Result<(), String> {
        self.send(Command::Answer {
            tool_call: tool_call.to_string(),
            route,
            allow,
            reason: (!allow).then(|| "denied by the admission suite".to_string()),
        })
        .map_err(|e| format!("answer not sent: {e}"))
    }

    pub fn exited(&self) -> bool {
        self.seen.iter().any(|(_, e)| matches!(e, Event::Exited))
    }

    pub fn end(self) -> Ended {
        self.inst.end()
    }

    /// Events of one kind, for evidence.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (_, e) in &self.seen {
            let s = match e {
                Event::Gate { route, tool, .. } => format!("gate:{route:?}:{tool}"),
                Event::InBand { tool, .. } => format!("in-band:{tool}"),
                Event::ToolResult {
                    is_error,
                    uncertain,
                    content,
                    ..
                } => format!(
                    "result(error={is_error},uncertain={uncertain},{:?})",
                    content.chars().take(120).collect::<String>()
                ),
                Event::Withdraw { .. } => "withdraw".into(),
                Event::InBandCancelled { .. } => "in-band-cancelled".into(),
                Event::Input { state, .. } => format!("input:{state:?}"),
                Event::Ready => "ready".into(),
                Event::TurnAnnounced => continue,
                Event::TurnResult { is_error, .. } => format!("turn-result(error={is_error})"),
                Event::InterruptLeftQueued { inputs } => format!("left-queued:{}", inputs.len()),
                Event::Content { .. } => continue,
                Event::Exited => "exited".into(),
                Event::Invalid { detail } => {
                    format!("invalid:{}", detail.chars().take(80).collect::<String>())
                }
            };
            parts.push(s);
        }
        parts.join(" ")
    }
}
