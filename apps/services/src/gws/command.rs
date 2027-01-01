//! Which `gws` commands an agent may run. What is not on a list here is
//! refused, so a new version of `gws` adds nothing by itself.
//!
//! The lists are of `gws` 0.18.1. They keep out its own sign-in (`auth`), and
//! every flag and helper that reads or writes a file on this machine or runs
//! without end.

/// The parts of Google Workspace.
const SERVICES: &[&str] = &["calendar", "docs", "drive", "gmail", "sheets", "slides"];

/// The command that describes a method or a type. It asks nothing of the
/// owner's.
const SCHEMA: &str = "schema";

/// The helpers of `gws`, each of one service, and whether it may change
/// something.
const HELPERS: &[(&str, &str, bool)] = &[
    ("calendar", "+agenda", false),
    ("calendar", "+insert", true),
    ("docs", "+write", true),
    ("gmail", "+forward", true),
    ("gmail", "+read", false),
    ("gmail", "+reply", true),
    ("gmail", "+reply-all", true),
    ("gmail", "+send", true),
    ("gmail", "+triage", false),
    ("sheets", "+append", true),
    ("sheets", "+read", false),
];

/// The flags, without their dashes.
const FLAGS: &[&str] = &[
    "attendee",
    "bcc",
    "body",
    "calendar",
    "cc",
    "days",
    "description",
    "document",
    "dry-run",
    "end",
    "format",
    "from",
    "headers",
    "help",
    "html",
    "json",
    "json-values",
    "labels",
    "location",
    "max",
    "meet",
    "message-id",
    "page-all",
    "page-delay",
    "page-limit",
    "params",
    "query",
    "range",
    "remove",
    "spreadsheet",
    "start",
    "subject",
    "summary",
    "text",
    "timezone",
    "to",
    "today",
    "tomorrow",
    "values",
    "week",
];

/// The flags that name a file on this machine, for a reason the agent can use.
const FILE_FLAGS: &[&str] = &[
    "-a",
    "-o",
    "--attach",
    "--dir",
    "--file",
    "--output",
    "--output-dir",
    "--upload",
    "--upload-content-type",
];

/// The methods that only read. Any other is taken to change something: a
/// mistake on that side says "not known" of a read, and not "nothing was done"
/// of a change.
const READS: &[&str] = &[
    "batchGet",
    "batchGetByDataFilter",
    "download",
    "export",
    "generateIds",
    "get",
    "getByDataFilter",
    "getProfile",
    "getStartPageToken",
    "getThumbnail",
    "instances",
    "list",
    "listLabels",
    "query",
];

/// A command line that may be run, without the program's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    args: Vec<String>,
    /// How many of `args` come before the first flag.
    words: usize,
}

impl Command {
    /// Takes `args` if they may be run. The error says what to change.
    pub(super) fn new(mut args: Vec<String>) -> Result<Self, String> {
        if args.iter().any(|arg| arg.contains('\0')) {
            return Err("An argument has a NUL character. Take it out.".into());
        }
        // It is no mistake worth an approval more.
        if args.first().is_some_and(|arg| arg == "gws") {
            args.remove(0);
        }
        let Some((first, rest)) = args.split_first() else {
            return Err("args is empty. Begin with a service, such as calendar.".into());
        };
        if first == "auth" {
            return Err("The Google sign-in is the owner's. gws auth cannot be run here.".into());
        }
        if first == SCHEMA {
            check_schema(rest)?;
        } else if SERVICES.contains(&first.as_str()) {
            check_service(first, rest)?;
        } else {
            return Err(format!(
                "args has to begin with one of {} or {SCHEMA}.",
                SERVICES.join(", ")
            ));
        }
        let words = args.iter().take_while(|arg| !arg.starts_with('-')).count();
        Ok(Command { args, words })
    }

    pub(super) fn args(&self) -> &[String] {
        &self.args
    }

    /// The command without its flags and their values, as it is named in a
    /// result: `gws drive files list`.
    pub(super) fn name(&self) -> String {
        let name = format!("gws {}", self.args[..self.words].join(" "));
        super::one_line(&name, 100)
    }

    /// Whether it may change something of the owner's.
    pub(super) fn changes(&self) -> bool {
        let (words, flags) = self.args.split_at(self.words);
        let has = |flag: &str| flags.iter().any(|arg| arg == flag);
        let (first, last) = (words.first(), words.last());
        if first.is_some_and(|word| word == SCHEMA)
            || words.iter().skip(1).any(|word| word == "help")
            || has("--help")
            || has("-h")
        {
            return false;
        }
        let Some(last) = last else {
            return true;
        };
        if let Some((.., changes)) = HELPERS.iter().find(|(_, name, _)| *name == last.as_str()) {
            // Not every helper minds `--dry-run`.
            return *changes;
        }
        !has("--dry-run") && !READS.contains(&last.as_str())
    }
}

fn check_schema(rest: &[String]) -> Result<(), String> {
    let of_a_service = |path: &str| {
        path.split_once('.')
            .is_some_and(|(service, _)| SERVICES.contains(&service))
    };
    match rest {
        [path] if of_a_service(path) => Ok(()),
        [path, flag] if of_a_service(path) && flag == "--resolve-refs" => Ok(()),
        _ => Err(format!(
            "{SCHEMA} takes the name of a method or a type, such as drive.files.list, and \
             --resolve-refs or nothing after it."
        )),
    }
}

fn check_service(service: &str, rest: &[String]) -> Result<(), String> {
    // With a flag in front, what follows could be a command that was not
    // checked.
    match rest.first().map(String::as_str) {
        Some("--help" | "-h") if rest.len() == 1 => return Ok(()),
        Some(word) if !word.starts_with('-') => {}
        _ => {
            return Err(format!(
                "After {service} comes the command, and then its flags. {service} --help lists \
                 the commands."
            ));
        }
    }
    let helper = rest.first().filter(|word| word.starts_with('+'));
    if let Some(helper) = helper {
        let helpers = HELPERS.iter().map(|(of, name, _)| format!("{of} {name}"));
        let known: Vec<_> = helpers.collect();
        let this = format!("{service} {helper}");
        if !known.contains(&this) {
            return Err(format!(
                "{} cannot be run here. The helpers that can are {}.",
                super::one_line(&this, 60),
                known.join(", ")
            ));
        }
    }
    // Every one that begins with a dash, also where a value is expected: gws
    // itself takes none of those for a value.
    for arg in rest.iter().filter(|arg| arg.starts_with('-')) {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        if FILE_FLAGS.contains(&name) {
            return Err(format!(
                "{name} is for files on the owner's Mac, which cannot be used here."
            ));
        }
        let known = name
            .strip_prefix("--")
            .is_some_and(|name| FLAGS.contains(&name));
        if !known && name != "-h" {
            return Err(format!(
                "{} cannot be used here. If it is a value, write it with its flag, as in \
                 --body=-1.",
                super::one_line(name, 60)
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(line: &[&str]) -> Result<Command, String> {
        Command::new(line.iter().map(|arg| (*arg).to_owned()).collect())
    }

    #[test]
    fn a_read_is_told_from_a_change() {
        for (line, changes) in [
            (&["drive", "files", "list"][..], false),
            (&["drive", "files", "get", "--params", "{}"], false),
            (&["drive", "files", "delete", "--params", "{}"], true),
            (&["drive", "files", "delete", "--dry-run"], false),
            (&["drive", "files", "delete", "--help"], false),
            (&["drive", "files", "help", "delete"], false),
            (&["drive", "--help"], false),
            (&["gmail", "users", "messages", "send"], true),
            (&["gmail", "+send", "--to", "a@example.com"], true),
            // The value of a flag is no flag of its own.
            (&["gmail", "+send", "--body=--dry-run"], true),
            (&["gmail", "+send", "--dry-run"], true),
            (&["gmail", "+read", "--message-id", "m1"], false),
            (&["sheets", "+read"], false),
            (&["sheets", "+append"], true),
            (&["calendar", "freebusy", "query"], false),
            // One that nobody here knows.
            (&["docs", "documents", "listen"], true),
            (&["schema", "drive.files.delete"], false),
            (&["schema", "drive.File", "--resolve-refs"], false),
        ] {
            let command = command(line).expect("may be run");
            assert_eq!(command.args(), line, "{line:?}");
            assert_eq!(command.changes(), changes, "{line:?}");
        }
    }

    #[test]
    fn a_command_is_named_without_what_it_is_about() {
        let line = ["gws", "gmail", "+send", "--to", "a@example.com"];
        let command = command(&line).expect("may be run");
        assert_eq!(command.name(), "gws gmail +send");
        assert_eq!(command.args(), &line[1..]);
    }

    #[test]
    fn what_is_on_no_list_is_refused() {
        for (line, why) in [
            (&[][..], "args is empty"),
            (&["gws"], "args is empty"),
            (&["auth", "export", "--unmasked"], "the owner's"),
            (&["gws", "auth", "logout"], "the owner's"),
            (&["generate-skills"], "begin with one of"),
            (
                &["--api-version", "v2", "auth", "export"],
                "begin with one of",
            ),
            (&["drive:v2", "files", "list"], "begin with one of"),
            (&["script", "+push"], "begin with one of"),
            (&["Drive", "files", "list"], "begin with one of"),
            (&["schema"], "takes the name"),
            (&["schema", "auth.export"], "takes the name"),
            (&["schema", "drive.File", "--output", "x"], "takes the name"),
            (&["drive"], "comes the command"),
            (
                &["drive", "--format", "json", "+upload"],
                "comes the command",
            ),
            (&["drive", "+upload", "notes.txt"], "cannot be run here"),
            (&["gmail", "+watch"], "cannot be run here"),
            // A helper of another service.
            (&["drive", "+send"], "cannot be run here"),
            (
                &["drive", "files", "create", "--upload", "x"],
                "owner's Mac",
            ),
            (&["drive", "files", "create", "--upload=x"], "owner's Mac"),
            (&["drive", "files", "get", "-o", "x"], "owner's Mac"),
            (&["drive", "files", "get", "-ox"], "-ox cannot be used"),
            (&["gmail", "+send", "--attach", "x"], "owner's Mac"),
            // Also where a value is expected.
            (&["gmail", "+send", "--body", "--attach=x"], "owner's Mac"),
            (
                &["gmail", "+send", "--body", "- one"],
                "write it with its flag",
            ),
            (
                &["drive", "files", "list", "--sanitize", "x"],
                "cannot be used",
            ),
            (
                &["drive", "files", "list", "--api-version", "v2"],
                "cannot be used",
            ),
            (&["drive", "files", "list", "--", "x"], "cannot be used"),
            (&["drive", "files", "li\0st"], "NUL"),
        ] {
            let said = command(line).expect_err("refused");
            assert!(said.contains(why), "{line:?}: {said}");
        }
    }
}
