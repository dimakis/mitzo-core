//! Answering a waiting approval from the phone's notification
//! (`docs/app.md` section 4.3, "Answering from a notification").
//!
//! The push carries no content. The phone fetches the request here with one
//! secret, and answers it here with another ([`PhoneUse`]): neither is a
//! login, and each does one thing. Both are sent as `Authorization: Bearer`
//! and nothing else of the gateway's takes them.
//!
//! **`POST /api/phone/request`** `{item, from?}`: the waiting approval whose
//! Needs-you item is `item`, the push's `key`. `{"waiting": false}` once it
//! waits no longer, or:
//!
//! ```text
//! {"waiting": true, "title", "chat", "expires_at",
//!  "text", "next", "length", "digest", "request"?, "cannot_show"?}
//! ```
//!
//! `text` is the whole request by fixed rules (the `text` module), at
//! most [`PART_MAX`] bytes of it from `from` on. `next` is where the next
//! part starts, and `null` on the last. Nothing is shortened: a longer
//! request has more parts. `length` is the whole text's bytes and `digest`
//! its SHA-256, so that a phone can tell that its parts are of one text and
//! that it has all of it.
//!
//! **Only the last part carries `request`**, what an answer sends back
//! unchanged, so a phone that did not fetch everything has nothing to answer
//! with. `cannot_show` says why there is none to fetch: `content_missing`
//! (the log no longer has the request) or `earlier_missing` (nor an earlier
//! operation that approving it would also release). There is then no text
//! and no `request`.
//!
//! **`POST /api/phone/answer`** `{request, answer}`, with `answer` `approve`
//! (once) or `reject`: `{"outcome"}`, one of [`Outcome`]'s names. An answer
//! is refused (`changed`) if the approval is another one, or if what the
//! phone showed is not what the gateway would show now: the digest covers
//! the operation, every earlier operation the approval releases, and the
//! state of each. The gateway makes the kernel's command, and its ID from
//! the approval and the answer, so the same answer sent again has one effect
//! and the first one's outcome. It keeps nothing, and never sends an answer
//! later.

mod text;

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri, header};
use axum::response::Response;
use mitzo_client_events::event::{DenyReason, OpProposed};
use mitzo_client_events::{
    After, ApprovalId, Cursor, Digest, Event, Filter, Group, LoggedEvent, OperationId, Position,
    SessionId,
};
use mitzo_client_transport::ids::GeneralId;
use mitzo_client_transport::wire::{
    Command, CommandParams, CommandRefusalCode, CommandResult, ReadParams, ReadRefusalCode,
};
use mitzo_crypto_provider::digest::sha256;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::deliver::{PHONE_PREFIX, Port};
use crate::http::{App, json_body, json_response, refusal, same_origin};
use crate::kernel::{CommandError, GatewayCode, Kernel, ReadError, code_str};
use crate::logins::{Check, PhoneUse};
use crate::needs_you::{Asked, Health, ItemKind, KERNEL};
use crate::{Diagnostic, DiagnosticSink};

/// The most bytes of text one answer carries. A tool call's arguments are
/// at most 256 KiB at the kernel, so nearly every request is one part; an
/// approval that releases earlier operations can be several.
pub const PART_MAX: usize = 256 * 1024;

/// How many pages of a session's operations a late answer reads to say what
/// became of its approval.
const LOOK_PAGES: usize = 20;

/// The most events one such page asks for.
const LOOK_PAGE: u64 = 500;

/// The most events of one step read to see what an approval did.
const STEP_EVENTS: u64 = 64;

/// What became of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Approved, once.
    Approved,
    /// Rejected.
    Rejected,
    /// Too late: the approval had expired. Nothing was decided.
    Expired,
    /// It was answered already, from here or from another device.
    Answered,
    /// It is not the request that was shown. Nothing was decided.
    Changed,
    /// It waits no longer, for another reason: for example, its turn was
    /// cancelled. Nothing was decided.
    NotWaiting,
    /// The kernel took the approval and refused to run the operation, or
    /// refused the answer: nothing ran.
    Refused,
    /// It did not reach the kernel: nothing was decided.
    NotSent,
    /// It was sent and its reply was lost, or what it did could not be
    /// read: it may have been decided.
    Unknown,
}

/// One operation that an answer is about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shown {
    op: OperationId,
    /// Its `op.proposed`.
    at: Position,
    /// The kernel's digest of its arguments.
    arguments: Digest,
}

/// What a phone showed whole, and sends back with its answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    session: SessionId,
    approval: ApprovalId,
    /// The operation that waits.
    asked: Shown,
    /// The earlier ones that approving it also releases.
    earlier: Vec<Shown>,
    /// The digest of the text.
    text: Digest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestBody {
    item: String,
    #[serde(default)]
    from: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Approve,
    Reject,
}

impl Answer {
    fn as_str(self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::Reject => "reject",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    request: Request,
    answer: Answer,
}

/// Whether the request carries a live secret for `may`.
async fn allowed(app: &App, uri: &Uri, headers: &HeaderMap, may: PhoneUse) -> Result<(), Response> {
    same_origin(headers, uri)?;
    let secret = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let Some(secret) = secret else {
        return Err(refusal(GatewayCode::NotSignedIn));
    };
    match app.logins.check_phone(secret, may).await {
        Ok(Check::Live(_)) => Ok(()),
        Ok(Check::Expired) => Err(refusal(GatewayCode::LoginExpired)),
        Ok(Check::Unknown) => Err(refusal(GatewayCode::NotSignedIn)),
        Err(e) => {
            app.report("phone_check", "store_unavailable", e.to_string());
            Err(refusal(GatewayCode::StoreUnavailable))
        }
    }
}

/// The waiting approval of item `id`, if the list has it: its session and
/// what it asks.
fn waiting(app: &App, id: &str) -> Option<(SessionId, Asked)> {
    let view = app.needs_you.view();
    let item = view
        .items
        .iter()
        .find(|i| i.kind == ItemKind::ApprovalWaiting && i.id == id)?;
    Some((item.session.clone()?, item.asked.clone()?))
}

/// `POST /api/phone/request`.
pub(crate) async fn request(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = allowed(&app, &uri, &headers, PhoneUse::Read).await {
        return r;
    }
    let Some(req) = json_body::<RequestBody>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let Some((session, asked)) = waiting(&app, &req.item) else {
        // Only a list that is up to date can say that nothing waits.
        let current = app
            .needs_you
            .view()
            .source(KERNEL)
            .is_some_and(|s| s.health == Health::Ok);
        return if current {
            json_response(StatusCode::OK, json!({"waiting": false}))
        } else {
            refusal(GatewayCode::IndexBehind)
        };
    };
    let chat = text::one_line(&app.needs_you.chats().name(&session).0);
    let expires_at = asked.expires_at;
    let (kernel, diag) = (app.kernel.clone(), app.diag.clone());
    let described = tokio::task::spawn_blocking(move || {
        let reader = Reader {
            kernel: &kernel,
            diag: &diag,
        };
        reader.describe(&session, &asked)
    })
    .await;
    let described = match described {
        Ok(d) => d,
        Err(e) => {
            app.report("phone_request", "task_failed", e.to_string());
            return refusal(GatewayCode::KernelUnreachable);
        }
    };
    match described {
        Ok(d) => {
            let Some(part) = part(&d.text, req.from) else {
                return refusal(GatewayCode::BadRequest);
            };
            let next = req.from + part.len();
            let last = next == d.text.len();
            let mut out = json!({
                "waiting": true,
                "title": d.title,
                "chat": chat,
                "expires_at": expires_at,
                "text": part,
                "next": (!last).then_some(next),
                "length": d.text.len(),
                "digest": d.request.text,
            });
            if last {
                out["request"] = json!(d.request);
            }
            json_response(StatusCode::OK, out)
        }
        Err(Unshown::Missing(why)) => {
            app.report(
                "phone_request",
                why,
                "the request cannot be shown from the log, so it cannot be answered there".into(),
            );
            json_response(
                StatusCode::OK,
                json!({
                    "waiting": true,
                    "title": "Approval waiting",
                    "chat": chat,
                    "expires_at": expires_at,
                    "text": "",
                    "next": null,
                    "length": 0,
                    "cannot_show": why,
                }),
            )
        }
        Err(Unshown::Gateway(code)) => refusal(code),
    }
}

/// `text` from byte `from`, at most [`PART_MAX`] bytes, cut between
/// characters. `None` if no part starts there.
fn part(text: &str, from: usize) -> Option<&str> {
    if from != 0 && from >= text.len() {
        return None;
    }
    let rest = text.get(from..)?;
    Some(&rest[..rest.floor_char_boundary(PART_MAX)])
}

/// `POST /api/phone/answer`.
pub(crate) async fn answer(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = allowed(&app, &uri, &headers, PhoneUse::Answer).await {
        return r;
    }
    let Some(AnswerBody { request, answer }) = json_body::<AnswerBody>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let Some(command) = command(&request, answer) else {
        return refusal(GatewayCode::BadRequest);
    };
    let item = format!(
        "{}:{}:{}",
        ItemKind::ApprovalWaiting.as_str(),
        request.session.as_str(),
        request.asked.op.as_str()
    );
    let listed = waiting(&app, &item).map(|(_, asked)| asked);
    let (kernel, diag) = (app.kernel.clone(), app.diag.clone());
    let outcome = tokio::task::spawn_blocking(move || {
        let reader = Reader {
            kernel: &kernel,
            diag: &diag,
        };
        reader.decide(&request, listed.as_ref(), answer, command)
    })
    .await;
    let outcome = outcome.unwrap_or_else(|e| {
        app.report("phone_answer", "outcome_unknown", e.to_string());
        Outcome::Unknown
    });
    json_response(StatusCode::OK, json!({ "outcome": outcome }))
}

/// The kernel's command for an answer, and its ID.
fn command(r: &Request, answer: Answer) -> Option<(String, Command)> {
    let (session, op, approval) = (
        r.session.as_str().parse().ok()?,
        r.asked.op.as_str().parse().ok()?,
        r.approval.as_str().parse().ok()?,
    );
    let command = match answer {
        Answer::Approve => Command::Approve {
            session,
            op,
            approval,
        },
        Answer::Reject => Command::Reject {
            session,
            op,
            approval,
        },
    };
    let id = format!(
        "{PHONE_PREFIX}{}.{}.{}.{}",
        r.session.as_str(),
        r.asked.op.as_str(),
        r.approval.as_str(),
        answer.as_str()
    );
    Some((id, command))
}

/// Why a request could not be shown.
#[derive(Debug)]
enum Unshown {
    /// The log does not have what it needs: the code.
    Missing(&'static str),
    /// It could not be read now.
    Gateway(GatewayCode),
}

/// A request as the phone shows it.
struct Described {
    title: String,
    text: String,
    request: Request,
}

/// The kernel's log, as an answer reads it. Every call blocks.
struct Reader<'a> {
    kernel: &'a Kernel,
    diag: &'a DiagnosticSink,
}

impl Reader<'_> {
    fn report(&self, code: &'static str, detail: String) {
        (self.diag)(Diagnostic {
            stage: "phone_answer",
            code,
            detail,
        });
    }

    fn page(
        &self,
        after: After,
        filter: Option<Filter>,
        limit: u64,
    ) -> Result<(Vec<LoggedEvent>, bool, Cursor), ReadError> {
        let r = self.kernel.read(&ReadParams {
            after,
            filter,
            limit: Some(limit),
        })?;
        Ok((r.events, r.next == r.head, r.next))
    }

    /// The `op.proposed` at `at`, if the log has it there for `op`.
    fn proposal(
        &self,
        session: &SessionId,
        op: &OperationId,
        at: Position,
    ) -> Result<Option<OpProposed>, GatewayCode> {
        let events = match self.page(just_before(at), None, 1) {
            Ok((events, _, _)) => events,
            Err(ReadError::Gateway(code)) => return Err(code),
            Err(ReadError::Refused(r)) => {
                return match r.code {
                    // The log no longer goes back that far, or is another.
                    ReadRefusalCode::HistoryRotated | ReadRefusalCode::CursorAhead => Ok(None),
                    _ => {
                        self.report("read_refused", format!("{}: {:?}", r.code.code(), r.detail));
                        Err(GatewayCode::KernelProtocol)
                    }
                };
            }
        };
        Ok(events.into_iter().find_map(|e| match e.event {
            Event::OpProposed(p)
                if e.position == at && e.session.as_ref() == Some(session) && p.op == *op =>
            {
                Some(p)
            }
            _ => None,
        }))
    }

    /// The whole request of a waiting approval.
    fn describe(&self, session: &SessionId, asked: &Asked) -> Result<Described, Unshown> {
        let read = |op: &OperationId,
                    at: Option<Position>,
                    missing: &'static str|
         -> Result<(String, String, Shown), Unshown> {
            let at = at.ok_or(Unshown::Missing(missing))?;
            let p = self
                .proposal(session, op, at)
                .map_err(Unshown::Gateway)?
                .ok_or(Unshown::Missing(missing))?;
            let Some(content) = p.content else {
                return Err(Unshown::Missing(missing));
            };
            Ok((
                text::call(p.kind, &content.arguments),
                text::one_line(&p.tool),
                Shown {
                    op: op.clone(),
                    at,
                    arguments: p.arguments_digest,
                },
            ))
        };
        let (mut out, tool, own) = read(&asked.op, Some(asked.proposed), "content_missing")?;
        let mut earlier = Vec::with_capacity(asked.earlier.len());
        let n = asked.earlier.len();
        if n > 0 {
            out.push_str(
                "\n\nApproving this also clears the warning on the earlier calls below. \
                 Each may have run only in part.",
            );
        }
        for (i, e) in asked.earlier.iter().enumerate() {
            let (body, tool, shown) = read(&e.op, e.proposed, "earlier_missing")?;
            out.push_str(&format!(
                "\n\nEarlier call {} of {n}: {tool}, {}\n{body}",
                i + 1,
                e.state
            ));
            earlier.push(shown);
        }
        let request = Request {
            session: session.clone(),
            approval: asked.approval.clone(),
            asked: own,
            earlier,
            text: digest(&out),
        };
        Ok(Described {
            title: format!("Approve {tool}?"),
            text: out,
            request,
        })
    }

    /// Whether the log holds what `r` names: each operation where it says,
    /// with the arguments it says.
    fn in_log(&self, r: &Request) -> Result<bool, GatewayCode> {
        for s in std::iter::once(&r.asked).chain(&r.earlier) {
            let held = self
                .proposal(&r.session, &s.op, s.at)?
                .is_some_and(|p| p.arguments_digest == s.arguments);
            if !held {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Checks an answer against what would be shown now, sends it, and says
    /// what became of it.
    fn decide(
        &self,
        r: &Request,
        listed: Option<&Asked>,
        answer: Answer,
        (id, command): (String, Command),
    ) -> Outcome {
        // Waiting, as far as the list knows: the same approval, and the same
        // text. Otherwise the kernel knows better, and refuses an answer to
        // what does not wait; but it must be about what the log holds.
        let same = match listed {
            Some(asked) => match self.describe(&r.session, asked) {
                Ok(now) => now.request == *r,
                Err(Unshown::Missing(_)) => false,
                Err(Unshown::Gateway(code)) => return self.not_sent(code),
            },
            None => match self.in_log(r) {
                Ok(held) => held,
                Err(code) => return self.not_sent(code),
            },
        };
        if !same {
            return Outcome::Changed;
        }
        let Some((owner, generation)) = self.kernel.envelope() else {
            return self.not_sent(GatewayCode::KernelUnreachable);
        };
        let Ok(id) = id.parse::<GeneralId>() else {
            return self.not_sent(GatewayCode::BadRequest);
        };
        let params = CommandParams {
            id,
            owner,
            generation,
            command,
        };
        let receipt = match self.send(&params) {
            Ok(CommandResult::Admitted { receipt } | CommandResult::Duplicate { receipt }) => {
                receipt
            }
            Ok(CommandResult::NoEffect) => return self.what_became(r),
            Err(Lost::Refused(CommandRefusalCode::Stale)) => return self.what_became(r),
            Err(Lost::Refused(code)) => {
                self.report("answer_refused", code.code().into());
                return Outcome::Refused;
            }
            Err(Lost::NotSent(code)) => return self.not_sent(code),
            Err(Lost::Unknown) => return Outcome::Unknown,
        };
        match answer {
            Answer::Reject => Outcome::Rejected,
            Answer::Approve => self.approved(r, receipt.step),
        }
    }

    fn not_sent(&self, code: GatewayCode) -> Outcome {
        self.report("not_sent", code_str(code).into());
        Outcome::NotSent
    }

    /// Sends the command. A lost reply is asked for once more, with the same
    /// command, which the kernel answers with the first receipt.
    fn send(&self, params: &CommandParams) -> Result<CommandResult, Lost> {
        let mut sent = false;
        for _ in 0..2 {
            match self.kernel.command(params) {
                Ok(r) => return Ok(r),
                Err(CommandError::Refused(r)) => return Err(Lost::Refused(r.code)),
                Err(CommandError::Gateway(GatewayCode::OutcomeUnknown)) => sent = true,
                Err(CommandError::Gateway(_)) if sent => break,
                Err(CommandError::Gateway(code)) => return Err(Lost::NotSent(code)),
            }
        }
        Err(Lost::Unknown)
    }

    /// An approval was admitted in step `step`. The same step says if the
    /// kernel then refused to run it: its turn had ended, or its provider
    /// was gone (the kernel note, row 7).
    fn approved(&self, r: &Request, step: u64) -> Outcome {
        let after = just_before(Position::new(step, 0));
        let (events, _, _) = match self.page(after, self.operations(&r.session), STEP_EVENTS) {
            Ok(page) => page,
            Err(e) => {
                self.report("step_unreadable", format!("{e:?}"));
                return Outcome::Unknown;
            }
        };
        let denied = events.iter().any(|e| {
            e.position.seq == step && matches!(&e.event, Event::OpDenied(d) if d.op == r.asked.op)
        });
        if denied {
            Outcome::Refused
        } else {
            Outcome::Approved
        }
    }

    fn operations(&self, session: &SessionId) -> Option<Filter> {
        Some(Filter {
            session: Some(session.clone()),
            groups: Some([Group::Operation].into()),
        })
    }

    /// The approval waits no longer: what became of it, from the log.
    fn what_became(&self, r: &Request) -> Outcome {
        let mut after = After::Cursor(r.asked.at);
        let mut raised = false;
        for _ in 0..LOOK_PAGES {
            let (events, at_head, next) =
                match self.page(after, self.operations(&r.session), LOOK_PAGE) {
                    Ok(page) => page,
                    Err(e) => {
                        self.report("log_unreadable", format!("{e:?}"));
                        return Outcome::NotWaiting;
                    }
                };
            for e in &events {
                match &e.event {
                    Event::OpAwaitingApproval(a) if a.op == r.asked.op => {
                        if a.approval != r.approval {
                            return Outcome::Changed;
                        }
                        raised = true;
                    }
                    Event::OpDenied(d) if d.op == r.asked.op => {
                        return match d.reason {
                            DenyReason::Expired => Outcome::Expired,
                            // The last two: an approval the kernel then did
                            // not run.
                            DenyReason::Approver
                            | DenyReason::StaleAuthority
                            | DenyReason::ProviderUnavailable => Outcome::Answered,
                            DenyReason::Policy | DenyReason::KernelRestart => Outcome::NotWaiting,
                        };
                    }
                    Event::OpDispatching(d) if d.op == r.asked.op => return Outcome::Answered,
                    Event::OpCancelled(c) if c.op == r.asked.op => return Outcome::NotWaiting,
                    _ => {}
                }
            }
            if at_head {
                // No such approval was ever raised for it.
                return if raised {
                    Outcome::NotWaiting
                } else {
                    Outcome::Changed
                };
            }
            after = next.into();
        }
        Outcome::NotWaiting
    }
}

/// Why a command was not admitted.
enum Lost {
    Refused(CommandRefusalCode),
    NotSent(GatewayCode),
    Unknown,
}

/// The place whose next event is the one at `p`, if there is one there.
fn just_before(p: Position) -> After {
    match (p.seq, p.index) {
        (0, 0) => After::Start,
        (seq, 0) => After::Cursor(Position::new(seq - 1, u32::MAX)),
        (seq, index) => After::Cursor(Position::new(seq, index - 1)),
    }
}

fn digest(text: &str) -> Digest {
    let hex: String = sha256(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Digest::new(format!("sha256:{hex}")).expect("64 hexadecimal digits")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_comes_in_parts_cut_between_characters() {
        let text = "é".repeat(PART_MAX) + "end";
        let mut whole = String::new();
        let mut parts = 0;
        while whole.len() < text.len() {
            let p = part(&text, whole.len()).expect("a part starts there");
            assert!(!p.is_empty() && p.len() <= PART_MAX);
            whole.push_str(p);
            parts += 1;
        }
        assert_eq!((whole == text, parts), (true, 3));
        assert_eq!(part(&text, 1), None, "inside a character");
        assert_eq!(part(&text, text.len()), None);
        assert_eq!(part(&text, usize::MAX), None);
        assert_eq!(part("", 0), Some(""));
    }

    #[test]
    fn the_place_before_an_event_is_the_one_just_before_it() {
        let cursor = |s, i| After::Cursor(Position::new(s, i));
        assert_eq!(just_before(Position::new(0, 0)), After::Start);
        assert_eq!(just_before(Position::new(4, 0)), cursor(3, u32::MAX));
        assert_eq!(just_before(Position::new(4, 2)), cursor(4, 1));
    }
}
