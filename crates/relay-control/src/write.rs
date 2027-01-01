//! What a relay tells its host about a write it holds (kernel note, section
//! 4.7): the write's class, its wire binding, and the host's answer.
//!
//! The types only. No frame of [`wire`](crate::wire) carries them yet, so no
//! relay can hold a write until its release can be sent too.
//!
//! **The wire binding** is what the relay can see and recompute of a request
//! (section 4.7.3). It crosses the channel as the text the relay computed, in
//! the JSON Canonicalization Scheme (RFC 8785), and its host stores that text
//! as it came and digests it. [`WireBinding::parse`] reads it, and takes no
//! other encoding of the same values: one binding has one digest.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The class of a write (section 4.7.2). A closed list: a request the
/// grammars refuse has no class and never reaches the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum WriteClass {
    /// A push that creates or updates branches only.
    #[serde(rename = "R-push")]
    Push,
    /// A push that deletes a branch.
    #[serde(rename = "R-push-delete")]
    PushDelete,
    /// A push with any command on a tag.
    #[serde(rename = "R-push-tag")]
    PushTag,
    /// Opening a pull request.
    #[serde(rename = "R-pr-open")]
    PrOpen,
    /// A write to the conversation or metadata of a pull request the agent
    /// principal opened.
    #[serde(rename = "R-pr-write")]
    PrWrite,
    /// A review that is no approval, of a pull request the agent principal
    /// opened.
    #[serde(rename = "R-pr-review")]
    PrReview,
    /// Either of the last two on a pull request that someone else opened.
    #[serde(rename = "R-pr-other")]
    PrOther,
}

impl WriteClass {
    /// Every class.
    pub const ALL: [Self; 7] = [
        Self::Push,
        Self::PushDelete,
        Self::PushTag,
        Self::PrOpen,
        Self::PrWrite,
        Self::PrReview,
        Self::PrOther,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Push => "R-push",
            Self::PushDelete => "R-push-delete",
            Self::PushTag => "R-push-tag",
            Self::PrOpen => "R-pr-open",
            Self::PrWrite => "R-pr-write",
            Self::PrReview => "R-pr-review",
            Self::PrOther => "R-pr-other",
        }
    }

    /// Whether it is a push, and not a write through the API.
    pub fn is_push(self) -> bool {
        matches!(self, Self::Push | Self::PushDelete | Self::PushTag)
    }
}

/// The body of a held request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundBody {
    /// Its length in bytes.
    pub length: u64,
    /// The SHA-256 of exactly the bytes to be sent, in lower-case hex.
    pub sha256: String,
}

/// The object ID that stands for none: a creation's old one, a deletion's
/// new one.
pub const NO_OBJECT: &str = "0000000000000000000000000000000000000000";

/// One command of a push.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundCommand {
    /// The object ID the ref is to have; all zeros deletes it.
    pub new: String,
    /// The object ID it has; all zeros creates it.
    pub old: String,
    #[serde(rename = "ref")]
    pub name: String,
}

impl BoundCommand {
    fn is_tag(&self) -> bool {
        self.is_under("refs/tags/")
    }

    fn is_branch(&self) -> bool {
        self.is_under("refs/heads/")
    }

    fn is_under(&self, prefix: &str) -> bool {
        self.name
            .strip_prefix(prefix)
            .is_some_and(|name| !name.is_empty())
    }

    fn deletes(&self) -> bool {
        is_no_object(&self.new)
    }

    /// Whether it is one a push that the relay may hold can have: on a branch
    /// or a tag, and from one object ID to another, of which one may be all
    /// zeros.
    fn is_consistent(&self) -> bool {
        (self.is_branch() || self.is_tag())
            && is_object_id(&self.old)
            && is_object_id(&self.new)
            && !(is_no_object(&self.old) && is_no_object(&self.new))
    }
}

/// A target of an API write, as the relay resolved it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoundTarget {
    /// Who opened it, for a pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// What it is, for example `pull_request`.
    pub kind: String,
    /// Its number in its repository.
    pub number: u64,
    /// Its repository's numeric ID.
    pub repository: u64,
}

/// The wire binding of one held request (section 4.7.3, "The wire binding's
/// fields and encoding").
///
/// The fields are declared in the order of their names, which is the order
/// RFC 8785 gives them, so that serialising the value is its canonical form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireBinding {
    pub body: BoundBody,
    /// For a push, its commands in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<BoundCommand>>,
    /// For GraphQL, the SHA-256 of the document, in lower-case hex.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    /// The forwarded headers, as they will be sent.
    pub headers: BTreeMap<String, String>,
    pub host: String,
    /// The App installation whose token sends it.
    pub installation: u64,
    /// The relay's launch: the session's instance number.
    pub launch: u64,
    pub method: String,
    /// For an API write, the operation's name (section 4.7.2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// With no query string.
    pub path: String,
    /// The target repository's numeric ID.
    pub repository: u64,
    /// The relay's ID for the request.
    pub request: u64,
    /// For an API write, what it was resolved to act on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets: Option<Vec<BoundTarget>>,
}

/// Why a text is not a wire binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InvalidBinding {
    /// It is not JSON with these fields.
    Malformed,
    /// It is not in the canonical encoding.
    NotCanonical,
    /// Its fields contradict each other, or one is out of its range.
    Inconsistent,
}

impl InvalidBinding {
    pub fn code(self) -> &'static str {
        match self {
            Self::Malformed => "binding_malformed",
            Self::NotCanonical => "binding_not_canonical",
            Self::Inconsistent => "binding_inconsistent",
        }
    }
}

/// The largest integer RFC 8785 can carry exactly.
const LARGEST_INTEGER: u64 = (1 << 53) - 1;

impl WireBinding {
    /// Its canonical text.
    pub fn canonical(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|e| unreachable!("a binding encodes: {e}"))
    }

    /// Read a binding from its canonical text.
    pub fn parse(text: &str) -> Result<Self, InvalidBinding> {
        let binding: Self = serde_json::from_str(text).map_err(|_| InvalidBinding::Malformed)?;
        if binding.canonical() != text {
            return Err(InvalidBinding::NotCanonical);
        }
        if !binding.is_consistent() {
            return Err(InvalidBinding::Inconsistent);
        }
        Ok(binding)
    }

    /// The number of commands, for a push.
    pub fn command_count(&self) -> usize {
        self.commands.as_ref().map_or(0, Vec::len)
    }

    /// The class of a push, by rule `GRAM-push-class` (section 4.7.2) over
    /// its whole command list: a tag decides before a deletion. None for an
    /// API write.
    pub fn push_class(&self) -> Option<WriteClass> {
        let commands = self.commands.as_ref()?;
        Some(if commands.iter().any(BoundCommand::is_tag) {
            WriteClass::PushTag
        } else if commands.iter().any(BoundCommand::deletes) {
            WriteClass::PushDelete
        } else {
            WriteClass::Push
        })
    }

    /// Whether the relay may give this request `class`. A push has one class.
    /// Of an API write's, only that it is no push's can be told here: the
    /// rest follows from the write grammar and from who the agent principal
    /// is, and a binding names neither.
    pub fn allows(&self, class: WriteClass) -> bool {
        match self.push_class() {
            Some(own) => own == class,
            None => !class.is_push(),
        }
    }

    fn is_consistent(&self) -> bool {
        let push = self
            .commands
            .as_ref()
            .is_some_and(|c| !c.is_empty() && c.iter().all(BoundCommand::is_consistent));
        let api = self.operation.as_ref().is_some_and(|o| !o.is_empty());
        let either = match (&self.commands, &self.operation) {
            (Some(_), None) => push && self.document.is_none() && self.targets.is_none(),
            (None, Some(_)) => api,
            _ => false,
        };
        let numbers = [
            self.body.length,
            self.installation,
            self.launch,
            self.repository,
            self.request,
        ];
        let mut targets = self.targets.iter().flatten();
        either
            // One write reaches one repository, the one that is bound: its
            // token is limited to it (`BIND-repo-fence`).
            && targets.clone().all(|t| t.repository == self.repository)
            && self.request > 0
            && is_sha256(&self.body.sha256)
            && self.document.as_deref().is_none_or(is_sha256)
            // Names outside ASCII would sort in another order in UTF-16,
            // which RFC 8785 sorts by, than here.
            && self.headers.keys().all(|name| name.is_ascii())
            && numbers.into_iter().all(|n| n <= LARGEST_INTEGER)
            // What the owner is shown of it is never blank.
            && targets.all(|t| {
                t.number <= LARGEST_INTEGER
                    && !t.kind.is_empty()
                    && t.author.as_deref() != Some("")
            })
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && is_hex(text)
}

/// A Git object ID. The push grammar allows `object-format=sha1` only.
fn is_object_id(text: &str) -> bool {
    text.len() == 40 && is_hex(text)
}

fn is_no_object(text: &str) -> bool {
    text == NO_OBJECT
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The text of an API write, for the owner to read in full before answering.
/// A push has none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShownText {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The relay holds a write: it has received the request in full, frozen its
/// body, and its client is still connected (row W1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hold {
    /// The relay's ID for the request, unique within one relay launch.
    pub id: u64,
    pub class: WriteClass,
    /// The wire binding's canonical text.
    pub binding: String,
    #[serde(default)]
    pub shown: ShownText,
}

/// Why the host does not take a held write (row W1a). A closed list, in the
/// order the reasons are looked for: the first that applies is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldRefusal {
    /// The session's send gate is not open, or the relay is not that of its
    /// current launch.
    GateClosed,
    /// The body, the commands, or all the session holds, is over its cap.
    TooLarge,
    /// The session has too many operations in flight, or made too many
    /// writes in the last hour.
    Limit,
    /// The host cannot pay for the record, or the installation holds too
    /// much.
    Capacity,
    /// The relay's GitHub credential has expired.
    CredentialExpired,
    /// The grant does not let the session write to the repository.
    OutOfScope,
}

impl HoldRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::GateClosed => "gate_closed",
            Self::TooLarge => "too_large",
            Self::Limit => "limit",
            Self::Capacity => "capacity",
            Self::CredentialExpired => "credential_expired",
            Self::OutOfScope => "out_of_scope",
        }
    }
}

/// The host's answer to a [`Hold`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HoldAnswer {
    /// It is an operation now. The relay keeps the body and waits.
    Held,
    /// It is not. The relay deletes the body and tells its client.
    Refused(HoldRefusal),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push() -> WireBinding {
        WireBinding {
            body: BoundBody {
                length: 7,
                sha256: "0a".repeat(32),
            },
            commands: Some(vec![BoundCommand {
                new: "1".repeat(40),
                old: "0".repeat(40),
                name: "refs/heads/topic".into(),
            }]),
            document: None,
            headers: BTreeMap::from([
                ("Git-Protocol".into(), "version=2".into()),
                ("Accept".into(), "*/*".into()),
            ]),
            host: "github.com".into(),
            installation: 3,
            launch: 1,
            method: "POST".into(),
            operation: None,
            path: "/example/app.git/git-receive-pack".into(),
            repository: 11,
            request: 5,
            targets: None,
        }
    }

    fn comment() -> WireBinding {
        WireBinding {
            commands: None,
            document: Some("0b".repeat(32)),
            operation: Some("comment".into()),
            targets: Some(vec![BoundTarget {
                author: Some("agent".into()),
                kind: "pull_request".into(),
                number: 9,
                repository: 11,
            }]),
            ..push()
        }
    }

    #[test]
    fn the_canonical_text_is_pinned() {
        // The relay, the kernel and the judge each compute these bytes.
        let want = format!(
            concat!(
                r#"{{"body":{{"length":7,"sha256":"{sha}"}},"#,
                r#""commands":[{{"new":"{new}","old":"{old}","ref":"refs/heads/topic"}}],"#,
                r#""headers":{{"Accept":"*/*","Git-Protocol":"version=2"}},"#,
                r#""host":"github.com","installation":3,"launch":1,"method":"POST","#,
                r#""path":"/example/app.git/git-receive-pack","repository":11,"request":5}}"#,
            ),
            sha = "0a".repeat(32),
            new = "1".repeat(40),
            old = "0".repeat(40),
        );
        assert_eq!(push().canonical(), want);
    }

    /// RFC 8785 orders the members of every object by name. A field declared
    /// out of order would break that without failing anything else.
    #[test]
    fn every_member_is_in_the_order_of_its_name() {
        for binding in [push(), comment()] {
            let text = binding.canonical();
            let sorted: serde_json::Value = serde_json::from_str(&text).unwrap();
            assert_eq!(sorted.to_string(), text);
        }
    }

    #[test]
    fn a_binding_is_read_back_from_its_canonical_text_only() {
        for binding in [push(), comment()] {
            let text = binding.canonical();
            assert_eq!(WireBinding::parse(&text), Ok(binding));
            let spaced = text.replacen(':', ": ", 1);
            assert_eq!(
                WireBinding::parse(&spaced),
                Err(InvalidBinding::NotCanonical)
            );
        }
        let extra = push().canonical().replacen('{', r#"{"added":1,"#, 1);
        for text in ["", "{}", extra.as_str()] {
            assert_eq!(WireBinding::parse(text), Err(InvalidBinding::Malformed));
        }
    }

    #[test]
    fn a_binding_that_contradicts_itself_is_refused() {
        type Change = fn(&mut WireBinding);
        let command = |change: fn(&mut BoundCommand)| {
            let mut binding = push();
            change(&mut binding.commands.as_mut().unwrap()[0]);
            binding
        };
        let target = |change: fn(&mut BoundTarget)| {
            let mut binding = comment();
            change(&mut binding.targets.as_mut().unwrap()[0]);
            binding
        };
        for (n, binding) in [
            // Another kind of ref is refused, and so never held.
            command(|c| c.name = "refs/notes/x".into()),
            command(|c| c.name = "refs/heads/".into()),
            command(|c| c.name = "refs/tags/".into()),
            // Neither creates, updates nor deletes.
            command(|c| c.new = c.old.clone()),
            command(|c| c.new = "1".repeat(39)),
            command(|c| c.new = String::new()),
            // Its target is in another repository than the one it is bound to.
            target(|t| t.repository += 1),
            target(|t| t.kind = String::new()),
            target(|t| t.author = Some(String::new())),
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                WireBinding::parse(&binding.canonical()),
                Err(InvalidBinding::Inconsistent),
                "binding {n}"
            );
        }
        let broken: [Change; 8] = [
            |b| b.operation = Some("comment".into()),
            |b| b.commands = None,
            |b| b.commands = Some(Vec::new()),
            |b| b.targets = Some(Vec::new()),
            |b| b.request = 0,
            |b| b.repository = LARGEST_INTEGER + 1,
            |b| b.body.sha256 = "0A".repeat(32),
            |b| {
                b.headers.insert("é".into(), "x".into());
            },
        ];
        for (n, change) in broken.iter().enumerate() {
            let mut binding = push();
            change(&mut binding);
            assert_eq!(
                WireBinding::parse(&binding.canonical()),
                Err(InvalidBinding::Inconsistent),
                "change {n}"
            );
        }
    }

    /// The judge's `pol-r-push*` scenarios, as far as they class a push.
    #[test]
    fn a_push_is_classed_by_its_whole_command_list() {
        let (none, one, two) = ("0".repeat(40), "1".repeat(40), "2".repeat(40));
        let command = |name: &str, old: &str, new: &str| BoundCommand {
            new: new.into(),
            old: old.into(),
            name: name.into(),
        };
        let create = command("refs/heads/a", &none, &one);
        let update = command("refs/heads/b", &one, &two);
        let delete = command("refs/heads/c", &one, &none);
        let tag = command("refs/tags/v1", &none, &one);
        let tag_deleted = command("refs/tags/v0", &one, &none);
        for (commands, class) in [
            (vec![&create, &update], WriteClass::Push),
            (vec![&update, &delete], WriteClass::PushDelete),
            (vec![&update, &tag], WriteClass::PushTag),
            (vec![&delete, &tag], WriteClass::PushTag),
            (vec![&tag_deleted], WriteClass::PushTag),
        ] {
            let mut binding = push();
            binding.commands = Some(commands.into_iter().cloned().collect());
            assert_eq!(
                WireBinding::parse(&binding.canonical()),
                Ok(binding.clone())
            );
            assert_eq!(binding.push_class(), Some(class));
            for other in WriteClass::ALL {
                assert_eq!(binding.allows(other), other == class, "{other:?}");
            }
        }
        assert_eq!(comment().push_class(), None);
        for class in WriteClass::ALL {
            assert_eq!(comment().allows(class), !class.is_push());
        }
    }

    #[test]
    fn a_class_is_written_as_its_code() {
        for class in WriteClass::ALL {
            let text = serde_json::to_string(&class).unwrap();
            assert_eq!(text, format!("\"{}\"", class.code()));
            assert_eq!(class.is_push(), class.code().starts_with("R-push"));
        }
    }
}
