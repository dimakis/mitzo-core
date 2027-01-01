//! The table of Mitzo's own tools: what an agent is told of each, and the
//! rules each follows (application spec, `docs/app.md` section 3.11).
//!
//! [`TABLE`] is the one place a tool is defined. `kerneld.json` names the
//! same tools, because the kernel decides on each call before the provider
//! hears of it; [`configured`] writes that list from the table, so nobody
//! copies it by hand, and [`set_up`] writes the part of it that one
//! installation offers.
//!
//! **Adding a tool.** Say in the pull request which task it is for and why no
//! tool here covers it. Its name is `<area>_<action>`, each on its list below;
//! its description says what it does and when to use it, and repeats nothing
//! the kernel enforces. The tests at the end of this file check the rules that
//! need no judgement, over the whole table.
//!
//! **Why these.** An agent loses its context when it is compacted or started
//! afresh. `handover_write` keeps what it needs to go on, and `handover_read`
//! gives it back (application spec, section 4.6). `knowledge_read` is the one
//! way a session reads what the owner has published, beyond what its
//! instructions say ([`crate::knowledge`]; section 3.7). The tools for work
//! items are in [`crate::work`], those for the web in [`crate::web`], and those
//! for the owner's Google Workspace in [`crate::gws`].
//!
//! **Loading on demand is not on.** Every tool is loaded up front until the
//! launch plan offers a search (section 3.11). Each entry already says which
//! it is to be, and nothing passes that mark on to the harness yet.

use mitzo_client_events::Name;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::config::Config;
use crate::gws;
use crate::knowledge;
use crate::web;
use crate::work;

/// The provider that runs every tool in [`TABLE`] but the web's and Google's,
/// as `kerneld.json` names it.
pub const PROVIDER: &str = "mitzo";

/// [`PROVIDER`], as a name on the kernel's wire.
pub fn provider_name() -> Name {
    Name::new(PROVIDER).unwrap_or_else(|e| unreachable!("the provider's name is one: {e}"))
}

/// The areas a tool's name may start with.
pub const AREAS: &[&str] = &["document", "gws", "handover", "knowledge", "web", "work"];

/// The actions a tool's name may end with.
pub const ACTIONS: &[&str] = &["read", "run", "search", "update", "write"];

/// The most characters a description may have.
pub const DESCRIPTION_MAX: usize = 300;

/// The most tools that may be loaded up front.
pub const UP_FRONT_MAX: usize = 5;

/// The highest result limit a tool may have, in bytes.
pub const RESULT_LIMIT_MAX: usize = 8_000;

/// The longest handover, in bytes.
pub const HANDOVER_MAX: usize = 32_000;

/// What a tool may do, as the kernel's table has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// It changes nothing.
    ReadOnly,
    /// It changes something.
    Effectful(Asks),
}

/// When an effectful tool asks the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asks {
    /// As the session's mode says.
    ByMode,
    /// In every mode.
    Always,
    /// In every mode, and its provider may open a session for it.
    ToOpenASession,
}

/// When a tool's definition is given to the agent, once tools are loaded on
/// demand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    /// With every request.
    UpFront,
    /// When the agent's search finds it.
    OnDemand,
}

/// What a tool cannot do its work without, beside a `provider` in
/// `services.json`. An installation that does not set it up does not offer
/// the tool ([`set_up`]). A tool that needs something new, such as another
/// provider or an outside service, gets a line here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Needs {
    /// Nothing else.
    Nothing,
    /// `knowledge`: the owner's publications.
    Knowledge,
    /// `provider.web`: the web provider.
    Web,
    /// `provider.web.search`: the web provider, with a file for the key of at
    /// least one search source.
    WebSearch,
    /// `provider.gws`: the Google provider.
    Gws,
    /// `provider.work_items`: the work-item service.
    WorkItems,
}

impl Needs {
    /// Whether `config` sets it up.
    fn met(self, config: &Config) -> bool {
        let Some(provider) = &config.provider else {
            return false;
        };
        match self {
            Needs::Nothing => true,
            Needs::Knowledge => config.knowledge.is_some(),
            Needs::Web => provider.web.is_some(),
            Needs::WebSearch => provider.web.as_ref().is_some_and(|w| w.search.any()),
            Needs::Gws => provider.gws.is_some(),
            Needs::WorkItems => provider.work_items.is_some(),
        }
    }
}

/// One tool.
///
/// An entry that does not say when it is loaded, or has no result limit, does
/// not compile. This one is whole:
///
/// ```
/// use mitzo_services::tools::{Action, Class, Load, Needs, Tool};
/// let _ = Tool {
///     name: "handover_read",
///     provider: "mitzo",
///     needs: Needs::Nothing,
///     class: Class::ReadOnly,
///     load: Load::OnDemand,
///     description: "Reads it.",
///     input_schema: || serde_json::json!({"type": "object"}),
///     result_limit: 100,
///     more: |at| format!("Read on from {at}."),
///     action: |_| Ok(Action::ReadHandover { from: 0 }),
/// };
/// ```
///
/// Without `load`:
///
/// ```compile_fail,E0063
/// use mitzo_services::tools::{Action, Class, Load, Needs, Tool};
/// let _ = Tool {
///     name: "handover_read",
///     provider: "mitzo",
///     needs: Needs::Nothing,
///     class: Class::ReadOnly,
///     description: "Reads it.",
///     input_schema: || serde_json::json!({"type": "object"}),
///     result_limit: 100,
///     more: |at| format!("Read on from {at}."),
///     action: |_| Ok(Action::ReadHandover { from: 0 }),
/// };
/// ```
///
/// Without `result_limit`:
///
/// ```compile_fail,E0063
/// use mitzo_services::tools::{Action, Class, Load, Needs, Tool};
/// let _ = Tool {
///     name: "handover_read",
///     provider: "mitzo",
///     needs: Needs::Nothing,
///     class: Class::ReadOnly,
///     load: Load::OnDemand,
///     description: "Reads it.",
///     input_schema: || serde_json::json!({"type": "object"}),
///     more: |at| format!("Read on from {at}."),
///     action: |_| Ok(Action::ReadHandover { from: 0 }),
/// };
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Tool {
    /// `<area>_<action>`, from [`AREAS`] and [`ACTIONS`].
    pub name: &'static str,
    /// The provider that runs it: [`PROVIDER`], [`web::PROVIDER`] or
    /// [`gws::PROVIDER`].
    pub provider: &'static str,
    /// What it cannot do its work without.
    pub needs: Needs,
    /// What it may do.
    pub class: Class,
    /// When it is loaded.
    pub load: Load,
    /// What it does and when to use it, in a sentence or two.
    pub description: &'static str,
    /// The JSON Schema of its arguments.
    pub input_schema: fn() -> Value,
    /// The most bytes a result may have, with the line of `more` counted in.
    pub result_limit: usize,
    /// The line that ends a cut result. It says how to read the rest, which
    /// starts at the byte given.
    pub more: fn(usize) -> String,
    /// Reads a call's arguments. The error is told to the agent, so it says
    /// what to change.
    pub action: fn(&Value) -> Result<Action, String>,
}

/// What a call asks for, with its arguments checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Keep `text` as the calling session's handover, in place of the last.
    WriteHandover {
        /// The handover.
        text: String,
    },
    /// Give the calling session its handover.
    ReadHandover {
        /// The byte to start at.
        from: usize,
    },
    /// Read the owner's published knowledge.
    ReadKnowledge(knowledge::Ask),
    /// Read a page of the public web.
    ReadWeb(web::Ask),
    /// Search the public web.
    SearchWeb(web::search::Ask),
    /// Run a command on the owner's Google Workspace.
    RunGws(gws::Command),
    /// Read on in what such a command gave.
    ReadGws(gws::More),
    /// Ask the work-item service, which is outside the services' own store.
    Work(work::Ask),
}

/// What a tool has to say, before it is cut to the tool's limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// A line shown before the text, in every part of it: which revision it
    /// is of, say. Empty for none. It is short, and no byte of `from` counts
    /// it.
    pub head: String,
    /// All of it, however long.
    pub text: String,
    /// Where `text` starts in what it was read from, in bytes.
    pub from: usize,
}

impl Reply {
    /// One that is `text` from its start, with no line before it.
    pub fn whole(text: String) -> Self {
        Reply {
            head: String::new(),
            text,
            from: 0,
        }
    }

    /// `whole` from byte `from` on, under the line `head`. `what` names it
    /// when it ends before `from`.
    pub fn part(head: String, what: &str, whole: &str, from: usize) -> Self {
        if from > 0 && from >= whole.len() {
            let text = format!("The {what} ends at byte {}.", whole.len());
            return Reply {
                head,
                text,
                from: 0,
            };
        }
        // A start inside a character moves back to where it begins.
        let from = whole.floor_char_boundary(from);
        Reply {
            head,
            text: whole[from..].to_owned(),
            from,
        }
    }
}

/// Every tool.
pub const TABLE: &[Tool] = &[
    Tool {
        name: "handover_read",
        provider: PROVIDER,
        needs: Needs::Nothing,
        class: Class::ReadOnly,
        load: Load::OnDemand,
        description: "Reads the handover this session last saved. Use it when you start with \
                      little or no memory of earlier work, before you do anything else.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "from": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "The byte to start at, as a cut result names it.",
                    },
                },
                "additionalProperties": false,
            })
        },
        result_limit: RESULT_LIMIT_MAX,
        more: |at| format!("[Cut here. To read on, call handover_read with from={at}.]"),
        action: |args| {
            let ReadArgs { from } = arguments(args)?;
            Ok(Action::ReadHandover { from })
        },
    },
    Tool {
        name: "handover_write",
        provider: PROVIDER,
        needs: Needs::Nothing,
        class: Class::Effectful(Asks::ByMode),
        load: Load::OnDemand,
        description: "Saves this session's handover: the goal, what is done, what is next and \
                      what to watch for. Use it before your context runs out, or when you stop \
                      with work left. It replaces the last one, so write it whole.",
        input_schema: || {
            json!({
                "type": "object",
                "properties": {
                    "text": {"type": "string", "description": "The whole handover."},
                },
                "required": ["text"],
                "additionalProperties": false,
            })
        },
        result_limit: 500,
        more: |_| "[Cut here. Read what was saved with handover_read.]".to_owned(),
        action: |args| {
            let WriteArgs { text } = arguments(args)?;
            if text.trim().is_empty() {
                return Err("text is empty. Write the whole handover in it.".into());
            }
            if text.len() > HANDOVER_MAX {
                return Err(format!(
                    "text has {} bytes and the most is {HANDOVER_MAX}. Shorten it.",
                    text.len()
                ));
            }
            // PostgreSQL keeps no such character in a text.
            if text.contains('\0') {
                return Err("text has a NUL character. Take it out.".into());
            }
            Ok(Action::WriteHandover { text })
        },
    },
    gws::READ,
    gws::RUN,
    knowledge::READ,
    web::READ,
    web::search::SEARCH,
    work::SEARCH,
    work::READ,
    work::UPDATE,
    work::DOCUMENT,
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    #[serde(default)]
    from: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    text: String,
}

/// The most characters of an argument error the agent is told. The error may
/// quote the call, which may be long.
const WHY_MAX: usize = 200;

/// A call's arguments as `T`, or what is wrong with them.
pub(crate) fn arguments<T: DeserializeOwned>(args: &Value) -> Result<T, String> {
    T::deserialize(args).map_err(|e| {
        let why: String = e.to_string().chars().take(WHY_MAX).collect();
        format!("The arguments do not fit: {why}.")
    })
}

/// The tool named `name`. One that is not in the table cannot be called.
pub fn find(name: &str) -> Option<&'static Tool> {
    TABLE.iter().find(|t| t.name == name)
}

impl Tool {
    /// The text the agent gets: `reply` whole if it is within the limit, or
    /// its start and the line that says how to read the rest. Its head comes
    /// first either way.
    pub fn result(&self, reply: Reply) -> String {
        let Reply {
            mut head,
            text,
            from,
        } = reply;
        if !head.is_empty() {
            head.push('\n');
        }
        if head.len() + text.len() <= self.result_limit {
            return head + &text;
        }
        // The line is longest for the last byte, which has the most digits.
        let line = (self.more)(from + text.len()).len();
        let mut shown = self.result_limit.saturating_sub(head.len() + line + 1);
        while !text.is_char_boundary(shown) {
            shown -= 1;
        }
        format!("{head}{}\n{}", &text[..shown], (self.more)(from + shown))
    }

    /// Its entry of `mitzo_tools` in `kerneld.json`.
    fn configured(&self) -> Value {
        let (class, always_asks, opens_session) = match self.class {
            Class::ReadOnly => ("read_only", false, false),
            Class::Effectful(Asks::ByMode) => ("effectful", false, false),
            Class::Effectful(Asks::Always) => ("effectful", true, false),
            Class::Effectful(Asks::ToOpenASession) => ("effectful", true, true),
        };
        json!({
            "name": self.name,
            "provider": self.provider,
            "class": class,
            "always_asks": always_asks,
            "opens_session": opens_session,
            "description": self.description,
            "input_schema": (self.input_schema)(),
        })
    }
}

/// The table as `kerneld.json` takes it, in `mitzo_tools` of a
/// `launcher.harnesses` entry.
pub fn configured() -> Value {
    TABLE.iter().map(Tool::configured).collect()
}

/// The tools that `config` sets up, in the table's order.
pub(crate) fn offered(config: &Config) -> impl Iterator<Item = &'static Tool> {
    TABLE.iter().filter(|t| t.needs.met(config))
}

/// [`configured`], with only the tools that `config` sets up. So an agent is
/// not told of a tool that could only answer that it is not set up, and the
/// kernel is not given one whose provider never connects.
pub fn set_up(config: &Config) -> Value {
    offered(config).map(Tool::configured).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Write as _;

    use mitzo_kernel::ids::ProviderName;
    use mitzo_kernel::reserve::ReserveConfig;
    use mitzo_kerneld::session::{MitzoTool, ToolClass, check_mitzo_tools};

    use super::*;

    /// The table's size in bytes, as the agent is told of it: what is loaded
    /// up front, and all of it. Pinned, so that a change to it shows in the
    /// diff.
    const SIZE: (usize, usize) = (0, 5909);

    /// The bytes of the line before the text that the rules are checked with.
    const HEAD: usize = 100;

    /// Whether `name` is an area and an action, each on its list.
    fn well_named(name: &str) -> bool {
        AREAS.iter().any(|area| {
            name.strip_prefix(area)
                .and_then(|rest| rest.strip_prefix('_'))
                .is_some_and(|action| ACTIONS.contains(&action))
        })
    }

    /// Every way `table` breaks section 3.11's rules, as `<tool>: <rule>`.
    fn faults(table: &[Tool], kernels_bound: usize) -> Vec<String> {
        let mut found = Vec::new();
        let mut names = BTreeSet::new();
        for t in table {
            let mut fault = |why: &str| found.push(format!("{}: {why}", t.name));
            let letters = t.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
            if !letters || !well_named(t.name) {
                fault("name");
            }
            if !names.insert(t.name) {
                fault("listed twice");
            }
            let length = t.description.chars().count();
            if t.description.trim().is_empty() || length > DESCRIPTION_MAX {
                fault("description");
            }
            if !(1..=RESULT_LIMIT_MAX.min(kernels_bound)).contains(&t.result_limit) {
                fault("result limit");
            }
            // More than it may return, of characters that a cut could split.
            let head = "h".repeat(HEAD);
            let result = t.result(Reply {
                head: head.clone(),
                text: "\u{20ac}".repeat(RESULT_LIMIT_MAX),
                from: 1_000,
            });
            if result.len() > t.result_limit {
                fault("result over its limit");
            }
            let text = result.strip_prefix(&format!("{head}\n")).unwrap_or("");
            let (shown, line) = text.rsplit_once('\n').unwrap_or((text, ""));
            if line.trim().is_empty() || line != (t.more)(1_000 + shown.len()) {
                fault("no line for the rest");
            }
        }
        let up_front = table.iter().filter(|t| t.load == Load::UpFront).count();
        if up_front > UP_FRONT_MAX {
            found.push(format!("{up_front} loaded up front"));
        }
        found
    }

    /// The bytes of `tools`' definitions, as the harness gets them.
    fn size<'a>(tools: impl Iterator<Item = &'a Tool>) -> usize {
        tools
            .map(|t| {
                let told = json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": (t.input_schema)(),
                });
                told.to_string().len()
            })
            .sum()
    }

    fn kernels_bound() -> usize {
        usize::try_from(ReserveConfig::default().result_bound).expect("fits")
    }

    /// Section 3.11's test over the whole table.
    #[test]
    fn the_table_follows_its_rules() {
        assert_eq!(faults(TABLE, kernels_bound()), Vec::<String>::new());
        let up_front = size(TABLE.iter().filter(|t| t.load == Load::UpFront));
        let all = size(TABLE.iter());
        // Not `println`, which the test runner keeps to itself.
        writeln!(
            std::io::stderr(),
            "\ntool table: {} tools, {all} bytes in full, {up_front} loaded up front",
            TABLE.len()
        )
        .expect("written");
        assert_eq!((up_front, all), SIZE, "update SIZE");
    }

    const LONG: [u8; DESCRIPTION_MAX + 1] = [b'x'; DESCRIPTION_MAX + 1];

    /// Each rule, broken by one planted entry. That an entry says when it is
    /// loaded and has a limit is checked by the compiler, in [`Tool`]'s
    /// documentation.
    #[test]
    fn a_planted_entry_breaks_each_rule() {
        let good = TABLE[0];
        let plant = |t: Tool| faults(&[t], kernels_bound());
        assert_eq!(plant(good), Vec::<String>::new());

        for name in [
            "handover",
            "read_handover",
            "handover_burn",
            "notes_read",
            "handover_Read",
            "handover_read_7",
            "handoverread",
        ] {
            let got = plant(Tool { name, ..good });
            assert_eq!(got, [format!("{name}: name")]);
        }
        let twice = faults(&[good, good], kernels_bound());
        assert_eq!(twice, ["handover_read: listed twice"]);

        let long = std::str::from_utf8(&LONG).expect("ASCII");
        for description in ["", "  ", long] {
            let got = plant(Tool {
                description,
                ..good
            });
            assert_eq!(got, ["handover_read: description"]);
        }

        let up_front = Tool {
            load: Load::UpFront,
            ..good
        };
        let six = faults(&[up_front; UP_FRONT_MAX + 1], kernels_bound());
        assert_eq!(six.last().map(String::as_str), Some("6 loaded up front"));

        let limit = |result_limit| Tool {
            result_limit,
            ..good
        };
        let over = plant(limit(RESULT_LIMIT_MAX + 1));
        assert_eq!(over, ["handover_read: result limit"]);
        // The kernel would cut what the tool did not.
        let kernels = faults(&[limit(RESULT_LIMIT_MAX)], RESULT_LIMIT_MAX - 1);
        assert_eq!(kernels, ["handover_read: result limit"]);
        let none = plant(limit(0));
        assert_eq!(none[0], "handover_read: result limit");

        let too_small_for_its_line = plant(limit(20));
        assert_eq!(
            too_small_for_its_line,
            ["handover_read: result over its limit"]
        );
        let silent = plant(Tool {
            more: |_| String::new(),
            ..good
        });
        assert_eq!(silent, ["handover_read: no line for the rest"]);
    }

    /// What is printed for `kerneld.json` is what the daemon takes.
    #[test]
    fn the_daemon_takes_the_table() {
        let tools: Vec<MitzoTool> = serde_json::from_value(configured()).expect("its form");
        let providers = [PROVIDER, web::PROVIDER, gws::PROVIDER].map(ProviderName::new);
        check_mitzo_tools(&tools, &BTreeSet::from(providers)).expect("taken");
        let names: Vec<_> = tools.iter().map(|t| t.name.as_str()).collect();
        let table: Vec<_> = TABLE.iter().map(|t| t.name).collect();
        assert_eq!(names, table);
        assert_eq!(tools[0].class, ToolClass::ReadOnly);
        assert_eq!(tools[1].class, ToolClass::Effectful);
        assert_eq!(tools[2].class, ToolClass::ReadOnly);

        // The marks no tool has yet.
        let marks = |asks| {
            let t = Tool {
                class: Class::Effectful(asks),
                ..TABLE[1]
            };
            let t: MitzoTool = serde_json::from_value(t.configured()).expect("its form");
            (t.always_asks, t.opens_session)
        };
        assert_eq!(marks(Asks::ByMode), (false, false));
        assert_eq!(marks(Asks::Always), (true, false));
        assert_eq!(marks(Asks::ToOpenASession), (true, true));
    }

    #[test]
    fn arguments_that_do_not_fit_are_refused_with_what_to_change() {
        let read = |args: Value| (find("handover_read").expect("there").action)(&args);
        assert_eq!(read(json!({})), Ok(Action::ReadHandover { from: 0 }));
        assert_eq!(
            read(json!({"from": 7})),
            Ok(Action::ReadHandover { from: 7 })
        );
        for args in [json!({"from": -1}), json!({"to": 1}), json!(null)] {
            let why = read(args).expect_err("refused");
            assert!(why.starts_with("The arguments do not fit: "), "{why}");
        }

        let why = read(json!({"x".repeat(5_000): 1})).expect_err("refused");
        assert!(why.len() < 2 * WHY_MAX, "{why}");

        let write = |text: &str| {
            let tool = find("handover_write").expect("there");
            (tool.action)(&json!({"text": text}))
        };
        let text = "x".repeat(HANDOVER_MAX);
        assert_eq!(
            write(&text),
            Ok(Action::WriteHandover { text: text.clone() })
        );
        assert!(write(&format!("{text}x")).is_err_and(|e| e.contains("Shorten it")));
        assert!(write(" \n").is_err_and(|e| e.contains("empty")));
        assert!(write("a\0b").is_err_and(|e| e.contains("NUL")));
        assert!(find("handover_burn").is_none());
    }

    /// The line before the text is in every part, and moves no byte.
    #[test]
    fn a_line_before_the_text_counts_to_the_limit_and_not_to_the_bytes() {
        let tool = Tool {
            result_limit: 80,
            more: |at| format!("[Cut at {at}.]"),
            ..TABLE[0]
        };
        let reply = |text: String| Reply {
            head: "Revision 7".into(),
            text,
            from: 5,
        };
        let fits = tool.result(reply("x".repeat(69)));
        assert_eq!(fits, format!("Revision 7\n{}", "x".repeat(69)));
        let cut = tool.result(reply("x".repeat(70)));
        let shown = 80 - "Revision 7\n".len() - "\n[Cut at 75.]".len();
        assert_eq!(
            cut,
            format!("Revision 7\n{}\n[Cut at {}.]", "x".repeat(shown), 5 + shown)
        );
    }

    /// Reading on from where each cut result says gives the whole text.
    #[test]
    fn a_cut_result_is_read_on_to_its_end() {
        let tool = find("handover_read").expect("there");
        let whole = "\u{20ac}uro ".repeat(4_000);
        let (mut read, mut from) = (String::new(), 0);
        loop {
            let result = tool.result(Reply {
                head: String::new(),
                text: whole[from..].to_owned(),
                from,
            });
            assert!(result.len() <= tool.result_limit);
            if from + result.len() == whole.len() {
                read += &result;
                break;
            }
            let (shown, line) = result.rsplit_once('\n').expect("a line for the rest");
            read += shown;
            from += shown.len();
            assert_eq!(line, (tool.more)(from));
        }
        assert_eq!(read, whole);
    }
}
