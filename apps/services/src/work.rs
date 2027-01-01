//! The tools for work items (application spec, `docs/app.md` sections 3.6
//! and 3.11, and section 9, slice 16): what each asks of the work-item
//! service, and what the agent is told of the answer. The service is reached
//! through its interface only ([`crate::work_service`]).
//!
//! | Tool | The task it is for | Asks |
//! |---|---|---|
//! | `work_search` | find an item, or see what is under one | `items/list` |
//! | `work_read` | know an item's goal, state and history | `items/get` |
//! | `work_update` | record progress, or correct the brief | `items/update`, `items/edit` |
//! | `document_read` | find and read what was saved with an item | `artifacts/find`, `artifacts/read` |
//!
//! **A change names the revision it expects.** One made by anybody else in
//! between is never overwritten: the service refuses, and the agent is told
//! `conflict` and to read the item again.
//!
//! **A refusal starts with its code** ([`Code`]), then says in words what to
//! do. It always means that nothing was changed.
//!
//! **Reading on names a revision too.** The second part of an item, or of a
//! document, is a part of the text the first was from, or is refused.
//!
//! **A change's request ID** is made of the session, the operation and the
//! call's deadline. So a call asked again is the same change to the service,
//! and the item's history shows which session made it. The deadline keeps it
//! apart from a change made under a kernel log that was since replaced, whose
//! sessions and operations had the same numbers.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use mitzo_client_transport::provider::Invoke;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::tools::{
    Action, Asks, Class, Load, Needs, PROVIDER, RESULT_LIMIT_MAX, Reply, Tool, arguments,
};

/// The items one search shows.
const PAGE: usize = 20;

/// The documents one listing shows: the most the service gives.
const DOCUMENTS: usize = 100;

/// The bytes asked of a document at a time: more than one result may have,
/// so that a part that is not the last is always cut. The four are a
/// character that the range may end inside.
const RANGE: usize = RESULT_LIMIT_MAX + 4;

/// The states a change may set.
const SETTABLE: &[&str] = &["active", "acknowledged", "completed"];

/// `work_search`.
pub const SEARCH: Tool = Tool {
    name: "work_search",
    provider: PROVIDER,
    needs: Needs::WorkItems,
    class: Class::ReadOnly,
    load: Load::OnDemand,
    description: "Lists work items, or finds those whose text has some words. Use it to get an \
                  item's ID or to see what is under an item.",
    input_schema: || {
        json!({
            "type": "object",
            "properties": {
                "words": {"type": "string", "description": "As they stand in the item's text."},
                "status": {
                    "type": "string",
                    "enum": ["active", "acknowledged", "snoozed", "completed"],
                },
                "parent": {"type": "string", "description": "Only items directly under this ID."},
                "after": {"type": "string", "description": "From the last page, for the next."},
            },
            "additionalProperties": false,
        })
    },
    result_limit: RESULT_LIMIT_MAX,
    more: |_| "[Cut here. Search for something narrower to see the rest.]".to_owned(),
    action: |args| {
        let a: SearchArgs = arguments(args)?;
        let mut body = Map::from_iter([("limit".to_owned(), json!(PAGE))]);
        if let Some(words) = a.words {
            no_longer_than("words", &words, 256)?;
            body.insert("query".into(), words.into());
        }
        if let Some(status) = a.status {
            body.insert("status".into(), status.into());
        }
        if let Some(parent) = a.parent {
            body.insert("parentId".into(), id("parent", parent)?.into());
        }
        if let Some(after) = a.after {
            body.insert("cursor".into(), id("after", after)?.into());
        }
        Ok(Action::Work(Ask::new(Operation::List, body)))
    },
};

/// `work_read`.
pub const READ: Tool = Tool {
    name: "work_read",
    provider: PROVIDER,
    needs: Needs::WorkItems,
    class: Class::ReadOnly,
    load: Load::OnDemand,
    description: "Reads a work item: its goal, criteria, status, the items under it and its latest \
                  updates. Use it before you start on an item, and before you change one.",
    input_schema: || {
        json!({
            "type": "object",
            "properties": {
                "item": {"type": "string", "description": "The item's ID."},
                "from": {"type": "integer", "minimum": 0, "description": "To read on after a cut."},
                "revision": {"type": "string", "description": "With from: the revision read so far."},
            },
            "required": ["item"],
            "additionalProperties": false,
        })
    },
    result_limit: RESULT_LIMIT_MAX,
    more: |at| {
        format!("[Cut here. To read on, call work_read with from={at} and the revision above.]")
    },
    action: |args| {
        let a: ReadArgs = arguments(args)?;
        if a.from > 0 && a.revision.is_none() {
            return Err(NEEDS_REVISION.into());
        }
        let body = Map::from_iter([("itemId".to_owned(), id("item", a.item)?.into())]);
        Ok(Action::Work(Ask {
            from: a.from,
            revision: a.revision,
            ..Ask::new(Operation::Get, body)
        }))
    },
};

/// `work_update`.
pub const UPDATE: Tool = Tool {
    name: "work_update",
    provider: PROVIDER,
    needs: Needs::WorkItems,
    class: Class::Effectful(Asks::ByMode),
    load: Load::OnDemand,
    description: "Changes a work item: adds a progress note, and sets its status or rewrites parts \
                  of its brief. Use it when a step is done, blocked or changed. It needs the \
                  revision that work_read shows.",
    input_schema: || {
        json!({
            "type": "object",
            "properties": {
                "item": {"type": "string", "description": "The item's ID."},
                "revision": {"type": "string", "description": "The one you read."},
                "note": {"type": "string", "description": "What changed, and the evidence."},
                "status": {"type": "string", "enum": SETTABLE},
                "title": {"type": "string"},
                "goal": {"type": "string"},
                "reason": {"type": "string"},
                "criteria": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "All of them: they replace the old ones.",
                },
            },
            "required": ["item", "revision", "note"],
            "additionalProperties": false,
        })
    },
    result_limit: 1_000,
    more: |_| "[Cut here. Read the item with work_read.]".to_owned(),
    action: |args| update(arguments(args)?).map(Action::Work),
};

/// `document_read`.
pub const DOCUMENT: Tool = Tool {
    name: "document_read",
    provider: PROVIDER,
    needs: Needs::WorkItems,
    class: Class::ReadOnly,
    load: Load::OnDemand,
    description: "Reads a document saved with a work item, such as a plan or a handover. Give the \
                  item to list its documents, or the document to read it.",
    input_schema: || {
        json!({
            "type": "object",
            "properties": {
                "item": {"type": "string", "description": "An item's ID."},
                "document": {"type": "string", "description": "A document's ID."},
                "revision": {"type": "integer", "minimum": 1, "description": "The latest if absent."},
                "from": {"type": "integer", "minimum": 0, "description": "To read on after a cut."},
            },
            "additionalProperties": false,
        })
    },
    result_limit: RESULT_LIMIT_MAX,
    more: |at| {
        format!(
            "[Cut here. To read on, call document_read with from={at}, and the revision if one is \
             named above.]"
        )
    },
    action: |args| document(arguments(args)?).map(Action::Work),
};

const NEEDS_REVISION: &str =
    "from needs a revision: the one named above the part you have. Or leave both out.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    words: Option<String>,
    status: Option<String>,
    parent: Option<String>,
    after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    item: String,
    #[serde(default)]
    from: usize,
    revision: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    item: String,
    revision: String,
    note: String,
    status: Option<String>,
    title: Option<String>,
    goal: Option<String>,
    reason: Option<String>,
    criteria: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentArgs {
    item: Option<String>,
    document: Option<String>,
    revision: Option<u64>,
    #[serde(default)]
    from: usize,
}

/// `value` if it can be an ID at the service.
fn id(name: &str, value: String) -> Result<String, String> {
    if value.is_empty() || value.len() > 200 || value.contains(char::is_whitespace) {
        return Err(format!(
            "{name} is not an ID. work_search and document_read show the IDs."
        ));
    }
    Ok(value)
}

/// Refuses a text the service would: it counts as JavaScript does.
fn no_longer_than(name: &str, text: &str, most: usize) -> Result<(), String> {
    let length = text.encode_utf16().count();
    if length > most {
        return Err(format!(
            "{name} has {length} characters and the most is {most}. Shorten it."
        ));
    }
    Ok(())
}

/// The same, and refuses one that says nothing.
fn said(name: &str, text: &str, most: usize) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(format!("{name} is empty."));
    }
    no_longer_than(name, text, most)
}

fn update(a: UpdateArgs) -> Result<Ask, String> {
    let revision = a.revision;
    // The service takes small letters only.
    let digit = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    if revision.len() != 64 || !revision.bytes().all(digit) {
        return Err("revision is not one. Take it whole from what work_read shows.".into());
    }
    said("note", &a.note, 4_000)?;
    let mut body = Map::from_iter([
        ("itemId".to_owned(), id("item", a.item)?.into()),
        ("expectedRevision".to_owned(), revision.into()),
        ("note".to_owned(), a.note.into()),
    ]);
    let mut brief = Map::new();
    for (name, field, text, most) in [
        ("title", "summary", a.title, 240),
        ("goal", "intent", a.goal, 8_000),
        ("reason", "rationale", a.reason, 8_000),
    ] {
        if let Some(text) = text {
            said(name, &text, most)?;
            brief.insert(field.into(), text.into());
        }
    }
    if let Some(criteria) = a.criteria {
        if criteria.is_empty() || criteria.len() > 30 {
            return Err("criteria has to have 1 to 30 of them.".into());
        }
        for c in &criteria {
            said("one of criteria", c, 2_000)?;
        }
        brief.insert("acceptanceCriteria".into(), criteria.into());
    }
    let Some(status) = a.status else {
        let operation = if brief.is_empty() {
            Operation::Update
        } else {
            Operation::Edit
        };
        body.append(&mut brief);
        return Ok(Ask::new(operation, body));
    };
    if !SETTABLE.contains(&status.as_str()) {
        return Err(format!("status can be set to {}.", SETTABLE.join(", ")));
    }
    // Two requests at the service, so one could be made and the other not.
    if !brief.is_empty() {
        return Err(
            "Set the status in one call and change the brief in another. The second needs the \
             revision that the first gives."
                .into(),
        );
    }
    body.insert("status".into(), status.into());
    Ok(Ask::new(Operation::Update, body))
}

fn document(a: DocumentArgs) -> Result<Ask, String> {
    match (a.item, a.document) {
        (Some(_), None) if a.revision.is_some() => {
            Err("revision is a document's. Give document with it.".into())
        }
        (Some(item), None) => {
            let body = Map::from_iter([
                ("itemId".to_owned(), id("item", item)?.into()),
                ("limit".to_owned(), json!(DOCUMENTS)),
            ]);
            Ok(Ask {
                from: a.from,
                ..Ask::new(Operation::Find, body)
            })
        }
        (None, Some(_)) if a.from > 0 && a.revision.is_none() => Err(NEEDS_REVISION.into()),
        (None, Some(document)) => {
            let mut body = Map::from_iter([
                ("id".to_owned(), id("document", document)?.into()),
                ("offset".to_owned(), json!(a.from)),
                ("limit".to_owned(), json!(RANGE)),
            ]);
            if let Some(revision) = a.revision {
                body.insert("revision".into(), json!(revision));
            }
            Ok(Ask {
                from: a.from,
                ..Ask::new(Operation::Read, body)
            })
        }
        _ => Err("Give either item or document.".into()),
    }
}

/// An operation of the work-item service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    /// List and search.
    List,
    /// Read an item.
    Get,
    /// Change an item's brief.
    Edit,
    /// Add an update, and set the status.
    Update,
    /// List an item's documents.
    Find,
    /// Read a range of a document.
    Read,
}

impl Operation {
    /// Its path at the service.
    pub fn path(self) -> &'static str {
        match self {
            Operation::List => "items/list",
            Operation::Get => "items/get",
            Operation::Edit => "items/edit",
            Operation::Update => "items/update",
            Operation::Find => "artifacts/find",
            Operation::Read => "artifacts/read",
        }
    }

    /// The tool that asks for it.
    pub fn tool(self) -> Tool {
        match self {
            Operation::List => SEARCH,
            Operation::Get => READ,
            Operation::Edit | Operation::Update => UPDATE,
            Operation::Find | Operation::Read => DOCUMENT,
        }
    }
}

/// What a call asks of the service. It is recorded before it is sent, and is
/// sent again exactly as recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ask {
    /// The operation.
    pub operation: Operation,
    /// Its input.
    pub body: Map<String, Value>,
    /// The byte of the text to start at.
    from: usize,
    /// The revision of the item that `from` is a byte of.
    revision: Option<String>,
}

impl Ask {
    fn new(operation: Operation, body: Map<String, Value>) -> Self {
        Ask {
            operation,
            body,
            from: 0,
            revision: None,
        }
    }

    /// Whether it changes something.
    pub fn changes(&self) -> bool {
        matches!(self.operation, Operation::Edit | Operation::Update)
    }

    /// The same, as the call `invoke` asks it: a change gets its request ID.
    pub fn of_call(mut self, invoke: &Invoke) -> Self {
        if self.changes() {
            let id = format!("s{}-{}-{}", invoke.session, invoke.op, invoke.deadline);
            self.body.insert("requestId".into(), id.into());
        }
        self
    }

    /// What the answer `status` with `body` says.
    pub fn read(&self, status: u16, body: &[u8]) -> Heard {
        let body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        match status {
            200..300 if body["ok"] == json!(true) => match self.done(body) {
                Ok(heard) => heard,
                Err(name) => {
                    Heard::Unclear(format!("HTTP {status}, {name} not in the agreed form"))
                }
            },
            400..500 => Heard::Refused(Refused::new(
                status,
                body["error"].as_str().unwrap_or_default(),
            )),
            // A failure of the service may have come after the change.
            _ => Heard::Unclear(format!("HTTP {status}")),
        }
    }

    /// Reads the answer of a request that was done. An error is the name of
    /// the field that is not in the agreed form.
    fn done(&self, mut body: Value) -> Result<Heard, &'static str> {
        Ok(match self.operation {
            Operation::List => {
                let rows: Vec<Listed> = field(&mut body, "items")?;
                let next: Option<String> = field(&mut body, "nextCursor")?;
                Heard::Done(listed(&rows, next.as_deref()))
            }
            Operation::Get => self.item(&field(&mut body, "item")?),
            Operation::Edit | Operation::Update => {
                // It was made. An item that cannot be read does not undo it.
                let saved = field::<Item>(&mut body, "item");
                Heard::Done(Reply::whole(match saved {
                    Ok(i) => format!(
                        "Saved. Item {} is {}, at revision {}.",
                        i.id, i.status, i.revision
                    ),
                    Err(_) => "Saved. work_read shows the item's new revision.".to_owned(),
                }))
            }
            Operation::Find => {
                let found: Vec<Document> = field(&mut body, "artifacts")?;
                self.documents(&found)
            }
            Operation::Read => self.range(&field(&mut body, "artifact")?),
        })
    }

    fn item(&self, item: &Item) -> Heard {
        if self.revision.as_ref().is_some_and(|r| *r != item.revision) {
            return Heard::Refused(Refused {
                code: Code::Conflict,
                says: "The item has changed since the part you have. Read it again from the start."
                    .into(),
                settles: true,
            });
        }
        let head = format!("Work item {}, revision {}", item.id, item.revision);
        self.part(head, &item.text())
    }

    fn documents(&self, documents: &[Document]) -> Heard {
        let head = match documents.len() {
            0 => return Heard::Done(Reply::whole("This item has no documents.".into())),
            1 => "1 document".into(),
            DOCUMENTS => format!("The first {DOCUMENTS} documents; there may be more"),
            n => format!("{n} documents"),
        };
        let row = |d: &Document| {
            format!(
                "- {}, revision {}, {} ({} bytes): {}",
                d.id, d.revision, d.filename, d.size, d.title
            )
        };
        let rows: Vec<_> = documents.iter().map(row).collect();
        self.part(head, &rows.join("\n"))
    }

    /// The part of `whole` that was asked for.
    fn part(&self, head: String, whole: &str) -> Heard {
        // PostgreSQL keeps no NUL, and replacing one later would move what
        // follows it.
        let whole = whole.replace('\0', "\u{fffd}");
        if self.from > 0 && self.from >= whole.len() {
            return past_the_end(whole.len());
        }
        let from = whole.floor_char_boundary(self.from);
        Heard::Done(Reply {
            head,
            text: whole[from..].to_owned(),
            from,
        })
    }

    fn range(&self, r: &Range) -> Heard {
        let d = &r.document;
        if self.from > 0 && self.from >= d.size {
            return past_the_end(d.size);
        }
        let bytes = match &*r.encoding {
            "utf8" => Some(r.content.clone().into_bytes()),
            "base64" => BASE64.decode(&r.content).ok(),
            _ => None,
        };
        let Some(bytes) = bytes else {
            return Heard::Unclear("a range in no known encoding".into());
        };
        let last = r.next_offset.is_none();
        if r.offset != self.from || (!last && bytes.len() < RANGE) {
            return Heard::Unclear("not the range that was asked for".into());
        }
        let name = short(&d.filename);
        let Some((skipped, text)) = text_of(&bytes, self.from, last) else {
            return invalid(format!(
                "{name} is not text, so it cannot be read here ({} bytes).",
                d.size
            ));
        };
        Heard::Done(Reply {
            head: format!(
                "Document {}, revision {}, {name}, {} bytes",
                d.id, d.revision, d.size
            ),
            text: text.to_owned(),
            from: self.from + skipped,
        })
    }
}

/// The field `name` of an answer, or its name if it is in another form. What
/// serde says of that can quote an item, and it goes to the operator's log.
fn field<T: DeserializeOwned>(body: &mut Value, name: &'static str) -> Result<T, &'static str> {
    serde_json::from_value(body[name].take()).map_err(|_| name)
}

fn invalid(says: String) -> Heard {
    Heard::Refused(Refused {
        code: Code::Invalid,
        says,
        settles: true,
    })
}

fn past_the_end(size: usize) -> Heard {
    invalid(format!("from is past the end, which is byte {size}."))
}

/// The text in the range of a document's bytes that starts at `from`, and how
/// many bytes come before it: the rest of a character that began earlier.
/// `None` if it is no text.
fn text_of(bytes: &[u8], from: usize, last: bool) -> Option<(usize, &str)> {
    let inside = |b: &&u8| **b & 0xc0 == 0x80;
    let most = if from == 0 { 0 } else { 3 };
    let skipped = bytes.iter().take(most).take_while(inside).count();
    let bytes = &bytes[skipped..];
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        // The range ends inside a character.
        Err(e) if !last && e.error_len().is_none() => {
            std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    (!text.contains('\0')).then_some((skipped, text))
}

/// A document's name, no longer than a line that is always shown allows.
fn short(name: &str) -> String {
    name.chars().take(100).collect()
}

/// What a request came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// It was done.
    Done(Reply),
    /// It was not done.
    Refused(Refused),
    /// The answer does not say. Why, for the operator.
    Unclear(String),
}

/// The first word of a refusal, which does not change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// The item has changed since the revision named.
    Conflict,
    /// An item under this one is not completed.
    Unfinished,
    /// There is no such item or document.
    NotFound,
    /// What was asked for cannot be.
    Invalid,
    /// The service cannot be used now.
    Unavailable,
    /// The service does not allow it, for a reason it gives.
    Refused,
}

impl Code {
    /// The word.
    pub fn as_str(self) -> &'static str {
        match self {
            Code::Conflict => "conflict",
            Code::Unfinished => "unfinished_children",
            Code::NotFound => "not_found",
            Code::Invalid => "invalid",
            Code::Unavailable => "unavailable",
            Code::Refused => "refused",
        }
    }
}

/// Why a request was not done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    /// Its kind.
    pub code: Code,
    /// What the agent is told.
    pub says: String,
    /// Whether the service had looked for an earlier receipt of the same
    /// request. Only then does it say what became of one sent before.
    pub settles: bool,
}

impl Refused {
    /// A refusal of the service's, with its `error`.
    fn new(status: u16, error: &str) -> Self {
        // The service names its refusals by their first words.
        let (code, says, settles) = match status {
            404 => (
                Code::NotFound,
                "There is no such item or document.".into(),
                // And not a path that the service does not have.
                error.ends_with("item not found"),
            ),
            409 if error.contains(" item changed;") => (
                Code::Conflict,
                "The item has changed since the revision you named. Read it again with \
                 work_read, and make your change again if it still fits."
                    .into(),
                true,
            ),
            409 if error.starts_with("Unfinished ") => (
                Code::Unfinished,
                "An item under this one is not completed. Complete those first.".into(),
                true,
            ),
            409 => (Code::Refused, in_its_words(error), true),
            401 | 403 => (
                Code::Unavailable,
                "The work-item service does not accept this application. The owner has to look \
                 at its credential."
                    .into(),
                false,
            ),
            _ => (Code::Invalid, in_its_words(error), false),
        };
        Refused {
            code,
            says,
            settles,
        }
    }

    /// The service cannot be used now.
    pub fn unavailable() -> Self {
        Refused {
            code: Code::Unavailable,
            says: "The work-item service cannot be used now. Try again later.".into(),
            settles: false,
        }
    }

    /// What the agent is told of `ask`.
    pub fn told(&self, ask: &Ask) -> String {
        let nothing = if ask.changes() {
            " Nothing was changed."
        } else {
            ""
        };
        format!("{}:{nothing} {}", self.code.as_str(), self.says)
    }
}

/// An error of the service's, for a refusal that has no words here.
fn in_its_words(error: &str) -> String {
    let error: String = error.chars().take(200).collect();
    format!("The work-item service says: {error:?}.")
}

/// A row of `items/list`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    id: String,
    summary: String,
    status: String,
    work_level: Option<String>,
    child_count: Option<u64>,
}

fn listed(rows: &[Listed], next: Option<&str>) -> Reply {
    if rows.is_empty() {
        return Reply::whole("No item was found.".into());
    }
    let row = |r: &Listed| {
        let level = r.work_level.as_deref().unwrap_or("item");
        let under = match r.child_count {
            None | Some(0) => String::new(),
            Some(n) => format!(", {n} under it"),
        };
        let mut title: String = r.summary.chars().take(160).collect();
        if title.len() < r.summary.len() {
            title.push('\u{2026}');
        }
        format!("- {} ({level}, {}{under}): {title}", r.id, r.status)
    };
    let rows: Vec<_> = rows.iter().map(row).collect();
    Reply {
        // First, so that a cut does not take it away.
        head: next.map_or_else(String::new, |next| {
            format!("There are more. For the next page, search again with after={next}")
        }),
        text: rows.join("\n"),
        from: 0,
    }
}

/// An item, as `items/get` and a change's receipt give it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Item {
    id: String,
    work_level: Option<String>,
    summary: String,
    status: String,
    parent_id: Option<String>,
    intent: String,
    rationale: String,
    acceptance_criteria: Vec<String>,
    revision: String,
    children: Vec<Child>,
    updates: Vec<Update>,
}

#[derive(Deserialize)]
struct Child {
    id: String,
    summary: String,
    status: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    note: String,
    old_status: String,
    status: String,
    created_at: String,
}

impl Item {
    /// Everything in it, under the names that `work_update` takes.
    fn text(&self) -> String {
        let mut lines = vec![format!("Title: {}", self.summary)];
        if let Some(level) = &self.work_level {
            lines.push(format!("Level: {level}"));
        }
        lines.push(format!("Status: {}", self.status));
        if let Some(parent) = &self.parent_id {
            lines.push(format!("Parent: {parent}"));
        }
        for (name, text) in [("Goal", &self.intent), ("Reason", &self.rationale)] {
            if !text.is_empty() {
                lines.push(format!("{name}: {text}"));
            }
        }
        let mut list = |name: &str, rows: Vec<String>| {
            if !rows.is_empty() {
                lines.push(format!("{name}:"));
                lines.extend(rows.into_iter().map(|r| format!("- {r}")));
            }
        };
        list("Criteria", self.acceptance_criteria.clone());
        let child = |c: &Child| format!("{} ({}): {}", c.id, c.status, c.summary);
        list("Items under it", self.children.iter().map(child).collect());
        let update = |u: &Update| {
            let became = if u.old_status == u.status {
                String::new()
            } else {
                format!(", {} to {}", u.old_status, u.status)
            };
            format!("{}{became}: {}", u.created_at, u.note)
        };
        list(
            "Updates, newest first",
            self.updates.iter().map(update).collect(),
        );
        lines.join("\n")
    }
}

/// A document, as `artifacts/find` lists it.
#[derive(Deserialize)]
struct Document {
    id: String,
    filename: String,
    title: String,
    revision: u64,
    size: usize,
}

/// A range of a document's bytes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Range {
    #[serde(flatten)]
    document: Document,
    encoding: String,
    content: String,
    offset: usize,
    next_offset: Option<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(tool: Tool, args: Value) -> Result<Ask, String> {
        match (tool.action)(&args)? {
            Action::Work(ask) => Ok(ask),
            other => panic!("{other:?}"),
        }
    }

    fn change() -> Ask {
        let args = json!({"item": "a1", "revision": "a".repeat(64), "note": "done"});
        ask(UPDATE, args).expect("fits")
    }

    fn answer(ask: &Ask, status: u16, body: Value) -> Heard {
        ask.read(status, body.to_string().as_bytes())
    }

    #[test]
    fn a_change_is_one_request_at_the_service() {
        let args = |more: Value| {
            let mut args = json!({"item": "a1", "revision": "a".repeat(64), "note": "n"});
            for (k, v) in more.as_object().expect("an object") {
                args[k] = v.clone();
            }
            ask(UPDATE, args)
        };
        let note = args(json!({})).expect("fits");
        assert_eq!(note.operation, Operation::Update);
        let status = args(json!({"status": "completed"})).expect("fits");
        assert_eq!(status.operation, Operation::Update);
        assert_eq!(status.body["status"], "completed");
        let brief = json!({"title": "t", "goal": "g", "reason": "r", "criteria": ["c"]});
        let brief = args(brief).expect("fits");
        assert_eq!(brief.operation, Operation::Edit);
        assert_eq!(
            Value::Object(brief.body),
            json!({
                "itemId": "a1", "expectedRevision": "a".repeat(64), "note": "n",
                "summary": "t", "intent": "g", "rationale": "r", "acceptanceCriteria": ["c"],
            })
        );

        for (more, why) in [
            (json!({"status": "completed", "title": "t"}), "in another"),
            (json!({"status": "snoozed"}), "status can be set to active"),
            (json!({"revision": "a1"}), "revision is not one"),
            (json!({"revision": "A".repeat(64)}), "revision is not one"),
            (json!({"item": "a b"}), "item is not an ID"),
            (json!({"note": " "}), "note is empty"),
            (json!({"note": "x".repeat(4_001)}), "4001 characters"),
            (json!({"title": "x".repeat(241)}), "the most is 240"),
            (json!({"criteria": []}), "1 to 30"),
            (json!({"criteria": ["c", ""]}), "one of criteria is empty"),
            (json!({"summary": "t"}), "unknown field `summary`"),
        ] {
            let refused = args(more.clone()).expect_err("refused");
            assert!(refused.contains(why), "{more}: {refused}");
        }
    }

    #[test]
    fn reading_on_needs_a_revision() {
        for (tool, args) in [
            (READ, json!({"item": "a1", "from": 9})),
            (DOCUMENT, json!({"document": "d1", "from": 9})),
        ] {
            assert_eq!(ask(tool, args), Err(NEEDS_REVISION.to_owned()));
        }
        for args in [
            json!({}),
            json!({"item": "a1", "document": "d1"}),
            json!({"item": "a1", "revision": 1}),
        ] {
            ask(DOCUMENT, args).expect_err("refused");
        }
    }

    /// Only a refusal that the service gives after it has looked for an
    /// earlier receipt says what became of the request sent before.
    #[test]
    fn a_refusal_has_a_code_and_says_whether_it_settles_an_earlier_request() {
        for (status, error, code, settles) in [
            (409, "Work item changed; read it again", "conflict", true),
            (409, "Unfinished milestones; x", "unfinished_children", true),
            (409, "The item is archived", "refused", true),
            (404, "Work item not found", "not_found", true),
            (404, "Not found", "not_found", false),
            (400, "Invalid work item input", "invalid", false),
            (401, "Internal token required", "unavailable", false),
        ] {
            let body = json!({"ok": false, "error": error});
            let Heard::Refused(r) = answer(&change(), status, body) else {
                panic!("{status} {error}");
            };
            assert_eq!((r.code.as_str(), r.settles), (code, settles), "{error}");
            let told = r.told(&change());
            let starts = format!("{code}: Nothing was changed. ");
            assert!(told.starts_with(&starts), "{told}");
            assert!(told.len() < UPDATE.result_limit, "{told}");
        }
    }

    /// A failure of the service may have come after the change, and an answer
    /// that is not the service's says nothing of it.
    #[test]
    fn a_failure_and_an_answer_in_another_form_are_unclear() {
        for (status, body) in [
            (200, "<html>"),
            (200, "{}"),
            (200, r#"{"ok":false,"error":"x"}"#),
            (302, ""),
            (500, "<html>"),
            (
                503,
                r#"{"ok":false,"error":"Work item service unavailable"}"#,
            ),
        ] {
            let heard = change().read(status, body.as_bytes());
            assert!(matches!(heard, Heard::Unclear(_)), "{status} {body}");
        }
        // The operator is told which field it is, and nothing of an item.
        let read = ask(READ, json!({"item": "a1"})).expect("fits");
        let heard = answer(&read, 200, json!({"ok": true, "item": "A private title"}));
        let why = "HTTP 200, item not in the agreed form".to_owned();
        assert_eq!(heard, Heard::Unclear(why));
        // The change was made, whatever the rest says.
        let Heard::Done(reply) = answer(&change(), 200, json!({"ok": true})) else {
            panic!("it was made");
        };
        assert!(reply.text.starts_with("Saved."));
    }

    #[test]
    fn a_range_that_cuts_a_character_loses_nothing() {
        let two = "\u{20ac}\u{20ac}".as_bytes();
        // What is cut off is in the next range.
        assert_eq!(text_of(&two[..5], 0, false), Some((0, "\u{20ac}")));
        assert_eq!(text_of(&two[1..], 1, true), Some((2, "\u{20ac}")));
        // The document itself ends so.
        assert_eq!(text_of(&two[..5], 0, true), None);
        assert_eq!(text_of(b"a\xffb", 0, false), None);
        assert_eq!(text_of(b"a\0b", 0, false), None);
        // No character began before the document.
        assert_eq!(text_of(b"\x80a", 0, true), None);
    }

    /// The next page is named also where the page itself is cut.
    #[test]
    fn a_page_of_long_titles_is_cut_and_still_names_the_next() {
        let row = |n: usize| {
            json!({
                "id": format!("{n:016}"), "summary": "\u{20ac}".repeat(240), "status": "active",
                "workLevel": "feature", "childCount": 3,
            })
        };
        let rows: Vec<_> = (0..PAGE).map(row).collect();
        let found = ask(SEARCH, json!({"words": "x"})).expect("fits");
        let body = json!({"ok": true, "items": rows, "nextCursor": "0019"});
        let Heard::Done(reply) = answer(&found, 200, body) else {
            panic!("found");
        };
        let result = SEARCH.result(reply);
        assert!(result.len() <= SEARCH.result_limit);
        let first = result.lines().next().expect("a line");
        assert!(first.ends_with("after=0019"), "{first}");
        assert!(result.ends_with("to see the rest.]"), "{result}");
    }
}
