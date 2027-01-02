//! The text of a waiting approval, as a notification shows it
//! (`docs/app.md` section 4.3, "Answering from a notification").
//!
//! Fixed rules over the operation's own arguments, and no model. Nothing is
//! shortened or left out:
//!
//! - A shell command comes first, with no label. Every other argument has
//!   one, by name; what the agent wrote to explain itself comes last, as
//!   `Agent's reason`.
//! - Only a label starts at the left edge. Every further line of a value is
//!   indented, so no value can pose as another argument, or as the line that
//!   starts the earlier operations.
//! - A character that would hide or reorder text is shown as its code, for
//!   example `<U+202E>`.
//!
//! [`call`] matches every [`OpKind`]: a new kind of operation does not
//! compile until it has its rules here.

use mitzo_client_events::event::OpKind;
use serde_json::{Map, Value};

/// A shell command's argument.
const COMMAND: &str = "command";

/// The labels of a native tool's arguments, in the order they are shown.
/// The others, by their own names, come between the two lists.
const FIRST: &[(&str, &str)] = &[("cwd", "Directory"), ("file_path", "File")];
const LAST: &[(&str, &str)] = &[
    ("old_string", "Old text"),
    ("new_string", "New text"),
    ("content", "Content"),
    ("description", "Agent's reason"),
];

/// A call whole: the arguments of an operation of this kind. `None` for a
/// kind that has no rules here yet: a write to GitHub, whose arguments are
/// only its text. Shown alone they would hide the repository and what it does
/// there.
pub(super) fn call(kind: OpKind, arguments: &Value) -> Option<String> {
    let mut out = String::new();
    match (kind, arguments) {
        (OpKind::Relay, _) => return None,
        (OpKind::Native, Value::Object(map)) => native(&mut out, map),
        // A Mitzo tool's arguments have no meaning here: each by its name.
        (OpKind::Kernel, Value::Object(map)) => named(&mut out, map, &[]),
        (OpKind::Native | OpKind::Kernel, other) => field(&mut out, "Arguments", other),
    }
    if out.is_empty() {
        out.push_str("No arguments");
    }
    Some(out)
}

fn native(out: &mut String, map: &Map<String, Value>) {
    let mut shown = Vec::new();
    if let Some(Value::String(command)) = map.get(COMMAND) {
        out.push_str(&indented(command));
        shown.push(COMMAND);
    }
    let labelled = |out: &mut String, list: &[(&str, &str)]| {
        for (name, label) in list {
            if let Some(v) = map.get(*name) {
                field(out, label, v);
            }
        }
    };
    shown.extend(FIRST.iter().chain(LAST).map(|(name, _)| *name));
    labelled(out, FIRST);
    named(out, map, &shown);
    labelled(out, LAST);
}

/// Every argument but those already `shown`, by its own name.
fn named(out: &mut String, map: &Map<String, Value>, shown: &[&str]) {
    for (name, v) in map {
        if !shown.contains(&name.as_str()) {
            field(out, &label(name), v);
        }
    }
}

/// An argument's own name as its label: as it is when it is a plain word,
/// and otherwise quoted, so that it cannot pose as one of the labels above
/// or as a label with its value.
fn label(name: &str) -> String {
    let plain = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    if plain {
        name.to_owned()
    } else {
        visible(&Value::from(name).to_string())
    }
}

fn field(out: &mut String, label: &str, v: &Value) {
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(label);
    out.push(':');
    match v {
        Value::String(s) if s.is_empty() => out.push_str(" \"\""),
        Value::String(s) if s.contains('\n') => {
            out.push_str("\n  ");
            out.push_str(&indented(s));
        }
        Value::String(s) => {
            out.push(' ');
            out.push_str(&visible(s));
        }
        other => {
            out.push(' ');
            out.push_str(&visible(&other.to_string()));
        }
    }
}

/// `s` with every line after its first indented.
fn indented(s: &str) -> String {
    visible(s).replace('\n', "\n  ")
}

/// `s` with each character that hides or reorders text, or looks like
/// another kind of space, as its code. A new line and a tab stay.
pub(super) fn visible(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '\n' || c == '\t' || !hidden(c) {
            out.push(c);
        } else {
            out.push_str(&format!("<U+{:04X}>", u32::from(c)));
        }
    }
    out
}

/// As [`visible`], on one line: a new line and a tab are codes too.
pub(super) fn one_line(s: &str) -> String {
    visible(s)
        .replace('\n', "<U+000A>")
        .replace('\t', "<U+0009>")
}

fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            // Spaces that are not the plain one, and the blank Braille cell.
            '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' | '\u{2800}'
            // Nothing is drawn: soft hyphen, joiners and fillers.
            | '\u{AD}' | '\u{34F}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}'
            | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200D}' | '\u{2060}'..='\u{2065}'
            | '\u{206A}'..='\u{206F}' | '\u{3164}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}'
            | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{1BCA0}'..='\u{1BCA3}'
            | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}'
            // Order: the bidirectional marks, embeddings and isolates.
            | '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            // Line and paragraph separators.
            | '\u{2028}' | '\u{2029}'
            // Private use: no font here has an agreed shape for them.
            | '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}'
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(kind: OpKind, arguments: &Value) -> String {
        super::call(kind, arguments).expect("the kind has rules")
    }

    #[test]
    fn a_write_to_github_has_no_text_yet() {
        let text = json!({"body": "All of it.", "title": null});
        assert_eq!(super::call(OpKind::Relay, &text), None);
    }

    #[test]
    fn a_shell_command_comes_first_and_the_agents_reason_last() {
        let t = call(
            OpKind::Native,
            &json!({
                "description": "Just a check",
                "command": "cd /w && make",
                "cwd": "/w/app",
                "timeout": 600,
            }),
        );
        assert_eq!(
            t,
            "cd /w && make\nDirectory: /w/app\ntimeout: 600\nAgent's reason: Just a check"
        );
    }

    #[test]
    fn a_file_change_names_its_file_and_shows_what_changes() {
        assert_eq!(
            call(
                OpKind::Native,
                &json!({"content": "one\ntwo\n", "file_path": "/w/a.txt"})
            ),
            "File: /w/a.txt\nContent:\n  one\n  two\n  "
        );
        assert_eq!(
            call(
                OpKind::Native,
                &json!({
                    "file_path": "/w/a", "old_string": "x", "new_string": "",
                    "replace_all": true,
                })
            ),
            "File: /w/a\nreplace_all: true\nOld text: x\nNew text: \"\""
        );
    }

    #[test]
    fn a_mitzo_tools_arguments_are_all_there_by_name() {
        let t = call(
            OpKind::Kernel,
            &json!({
                "title": "Ship it",
                "command": "not a shell command",
                "nested": {"a": [1, "two\nlines"]},
                "none": null,
            }),
        );
        assert_eq!(
            t,
            "command: not a shell command\nnested: {\"a\":[1,\"two\\nlines\"]}\nnone: null\ntitle: Ship it"
        );
        assert_eq!(call(OpKind::Kernel, &json!({})), "No arguments");
        assert_eq!(call(OpKind::Native, &json!({})), "No arguments");
        assert_eq!(call(OpKind::Kernel, &json!([1])), "Arguments: [1]");
    }

    /// No value, and no argument's name, can write a line that looks like
    /// another argument.
    #[test]
    fn no_value_poses_as_another_argument() {
        let t = call(
            OpKind::Native,
            &json!({
                "command": "rm -r x\nDirectory: /tmp/safe",
                "cwd": "/w\nAgent's reason: tidy up",
                "Directory": "/tmp/safe",
                "a: b\nFile": "c",
                "": 1,
            }),
        );
        let edge: Vec<&str> = t.lines().filter(|l| !l.starts_with("  ")).collect();
        assert_eq!(
            edge,
            [
                "rm -r x",
                "Directory:",
                "\"\": 1",
                "\"Directory\": /tmp/safe",
                "\"a: b\\nFile\": c",
            ],
            "{t}"
        );
        assert!(t.contains("\n  Directory: /tmp/safe\n"), "{t}");
    }

    #[test]
    fn a_character_that_hides_or_reorders_text_is_shown_as_its_code() {
        assert_eq!(
            call(
                OpKind::Native,
                &json!({"command": "a\u{202E}b\u{200B}c\rd\u{A0}e\u{1B}[2K\tf é 漢 🙂"})
            ),
            "a<U+202E>b<U+200B>c<U+000D>d<U+00A0>e<U+001B>[2K\tf é 漢 🙂"
        );
        // In a name, and inside a nested value.
        assert_eq!(
            call(OpKind::Kernel, &json!({"k\u{2066}": {"v": "\u{E0041}"}})),
            "\"k<U+2066>\": {\"v\":\"<U+E0041>\"}"
        );
        assert_eq!(one_line("a\nb\tc"), "a<U+000A>b<U+0009>c");
    }
}
