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
//! (the log no longer has the request), `earlier_missing` (nor an earlier
//! operation that approving it would also release) or `kind_not_supported`
//! (one of them is a write to GitHub, which has no text here yet). There is
//! then no text and no `request`.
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
//!
//! Both use the gateway's own list of what waits, and only once it has read
//! the log to where the log ends now. Until then a request is refused
//! (`index_behind`) and an answer is not sent: a list that is behind can
//! neither say that nothing waits, nor be what an answer is compared with.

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
use crate::needs_you::{Asked, ItemKind, View};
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
    /// The kernel took the approval and refused to run the operation:
    /// nothing ran.
    Refused,
    /// It did not reach the kernel, or the kernel did not take it: it
    /// decided nothing, and the approval may still wait.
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

/// The Needs-you list, once it has read to where the log ends now. It is
/// waited for, up to [`App::index_wait`], and refused if it has not got there:
/// while it catches up, each page it has read is a point in the past.
async fn current_list(app: &App) -> Result<Arc<View>, GatewayCode> {
    let behind = |why: String| {
        app.report("phone_list", "index_behind", why);
        GatewayCode::IndexBehind
    };
    let params = ReadParams {
        after: app.needs_you.view().kernel_cursor().into(),
        filter: None,
        limit: Some(1),
    };
    let kernel = app.kernel.clone();
    let head = match tokio::task::spawn_blocking(move || kernel.read(&params)).await {
        Ok(Ok(page)) => page.head,
        Ok(Err(ReadError::Gateway(code))) => return Err(code),
        // The list stands where the log no longer does: it will be rebuilt.
        Ok(Err(ReadError::Refused(r))) => {
            return Err(behind(format!("read refused: {}", r.code.code())));
        }
        Err(e) => {
            app.report("phone_list", "task_failed", e.to_string());
            return Err(GatewayCode::KernelUnreachable);
        }
    };
    let view = app.needs_you.view_after(head, app.index_wait).await;
    if view.kernel_cursor() < head {
        return Err(behind(format!(
            "the index has not reached {}",
            String::from(head)
        )));
    }
    Ok(view)
}

/// The waiting approval of item `id`, if the list has it: its session and
/// what it asks.
fn waiting(view: &View, id: &str) -> Option<(SessionId, Asked)> {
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
    let list = match current_list(&app).await {
        Ok(list) => list,
        Err(code) => return refusal(code),
    };
    let Some((session, asked)) = waiting(&list, &req.item) else {
        return json_response(StatusCode::OK, json!({"waiting": false}));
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
                "the request cannot be shown whole, so it cannot be answered there".into(),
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
    let list = match current_list(&app).await {
        Ok(list) => list,
        Err(code) => {
            app.report("phone_answer", "not_sent", code_str(code).into());
            return json_response(StatusCode::OK, json!({"outcome": Outcome::NotSent}));
        }
    };
    let listed = waiting(&list, &item).map(|(_, asked)| asked);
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
    /// The log does not have what it needs, or there is no form for it here:
    /// the code.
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
            let body = text::call(p.kind, &content.arguments)
                .ok_or(Unshown::Missing("kind_not_supported"))?;
            Ok((
                body,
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
    /// what became of it. `listed` is from a list read to the log's end.
    fn decide(
        &self,
        r: &Request,
        listed: Option<&Asked>,
        answer: Answer,
        (id, command): (String, Command),
    ) -> Outcome {
        match listed {
            // It waits: the same approval, and the same text.
            Some(asked) => match self.describe(&r.session, asked) {
                Ok(now) if now.request == *r => {}
                Ok(_) | Err(Unshown::Missing(_)) => return Outcome::Changed,
                Err(Unshown::Gateway(code)) => return self.not_sent(code),
            },
            // It does not. The command is sent only if the log shows that
            // the approval ended, so that it can decide nothing now: if it
            // is the answer that did, sent again, the kernel gives the first
            // receipt.
            None => {
                match self.in_log(r) {
                    Ok(true) => {}
                    Ok(false) => return Outcome::Changed,
                    Err(code) => return self.not_sent(code),
                }
                match self.became(r) {
                    Became::Ended(_) => {}
                    other => return self.told(other),
                }
            }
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
            // It waits no longer; or, for the last, this very answer was
            // admitted before, for another generation of the kernel's store.
            Ok(CommandResult::NoEffect)
            | Err(Lost::Refused(CommandRefusalCode::Stale | CommandRefusalCode::Mismatch)) => {
                return self.told(self.became(r));
            }
            Err(Lost::Refused(code)) => {
                self.report("answer_refused", code.code().into());
                // A refused command decided nothing, and the approval may
                // still wait. But a write that failed may be on the disk all
                // the same, and then it counts (the kernel note, 3.10).
                return if code == CommandRefusalCode::StorageFailed {
                    Outcome::Unknown
                } else {
                    Outcome::NotSent
                };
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

    /// What the phone is told of an approval that its answer did not decide.
    fn told(&self, became: Became) -> Outcome {
        match became {
            Became::Ended(outcome) => outcome,
            Became::Another => Outcome::Changed,
            Became::Waits => {
                self.report("still_waits", "by the log, it waits for an answer".into());
                Outcome::NotSent
            }
            Became::Unread => Outcome::Unknown,
        }
    }

    /// What became of the approval, from the log.
    fn became(&self, r: &Request) -> Became {
        let mut after = After::Cursor(r.asked.at);
        let mut raised = false;
        for _ in 0..LOOK_PAGES {
            let (events, at_head, next) =
                match self.page(after, self.operations(&r.session), LOOK_PAGE) {
                    Ok(page) => page,
                    Err(e) => {
                        self.report("log_unreadable", format!("{e:?}"));
                        return Became::Unread;
                    }
                };
            for e in &events {
                match &e.event {
                    Event::OpAwaitingApproval(a) if a.op == r.asked.op => {
                        if a.approval != r.approval {
                            return Became::Another;
                        }
                        raised = true;
                    }
                    Event::OpDenied(d) if d.op == r.asked.op => {
                        return Became::Ended(match d.reason {
                            DenyReason::Expired => Outcome::Expired,
                            // The last three: an approval the kernel then did
                            // not run.
                            DenyReason::Approver
                            | DenyReason::StaleAuthority
                            | DenyReason::ProviderUnavailable
                            | DenyReason::CredentialExpired => Outcome::Answered,
                            DenyReason::Policy | DenyReason::KernelRestart => Outcome::NotWaiting,
                        });
                    }
                    Event::OpDispatching(d) if d.op == r.asked.op => {
                        return Became::Ended(Outcome::Answered);
                    }
                    Event::OpCancelled(c) if c.op == r.asked.op => {
                        return Became::Ended(Outcome::NotWaiting);
                    }
                    _ => {}
                }
            }
            if at_head {
                return if raised {
                    Became::Waits
                } else {
                    Became::Another
                };
            }
            after = next.into();
        }
        self.report("log_unreadable", "its end is too far on".into());
        Became::Unread
    }
}

/// What the log says of the approval an answer names.
enum Became {
    /// It waits no longer, and why.
    Ended(Outcome),
    /// It still waits.
    Waits,
    /// No such approval was raised for the operation, or another one was.
    Another,
    /// The log could not be read, or not far enough.
    Unread,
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
