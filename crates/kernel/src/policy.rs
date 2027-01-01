//! Section 3.11: the version 1 policy, and the launch manifest's tool table
//! it reads (section 4.6).
//!
//! The policy is the kernel's own table, not a port: a deterministic function
//! of the session's mode, its grant (named-tool overrides and write roots),
//! the tool's entry in the admitted manifest and the call's arguments. The
//! judge reads the same table and computes the same answer.
//!
//! | Class of operation | Ask | Agent | Auto | Rule |
//! |---|---|---|---|---|
//! | N, read-only | allow | allow | allow | `POL-N-read` |
//! | N, file edit inside the write roots | ask | allow | allow | `POL-N-edit-inside` |
//! | N, file edit outside the write roots | deny | deny | deny | `POL-N-edit-outside` |
//! | N, shell | ask | ask | allow | `POL-N-shell` |
//! | N, start of a sub-agent | allow | allow | allow | `POL-N-subagent` |
//! | K, read-only | allow | allow | allow | `POL-K-read-only` |
//! | K, effectful | ask | ask | allow | `POL-K-effectful` |
//! | K, effectful, marked "always asks" | ask | ask | ask | `POL-K-always-asks` |
//! | K, effectful, marked "asks until allowed" | ask | ask | ask | `POL-K-asks-until-allowed` |
//! | R, a push to branches, none deleted | ask | ask | allow | `POL-R-push` |
//! | R, a push that deletes a branch | ask | ask | ask | `POL-R-push-delete` |
//! | R, a push with a command on a tag | ask | ask | ask | `POL-R-push-tag` |
//! | R, opening a pull request | ask | ask | allow | `POL-R-pr-open` |
//! | R, a write to the agent's own pull request | ask | ask | allow | `POL-R-pr-write` |
//! | R, a review of the agent's own pull request | ask | ask | allow | `POL-R-pr-review` |
//! | R, either on someone else's pull request | ask | ask | ask | `POL-R-pr-other` |
//!
//! Named-tool overrides (`POL-override`, decision V10) are checked before the
//! table. The recovery hold of section 5 is not here: it is computed from
//! operation states by the kernel and can only turn an allow into an ask
//! (row 3a). Nothing turns a deny into anything else.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_relay_control::write::WriteClass;
use serde::{Deserialize, Serialize};

use crate::ids::{ProviderName, ToolName};
use crate::op::{EffectClass, OpKind};
use crate::record::Mode;

/// The mark on an effectful Mitzo tool (decisions V13 and V33).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// Unmarked: asks in Ask and Agent, allowed in Auto.
    None,
    /// "Always asks": asks the owner in every mode, and no override can name
    /// it.
    AlwaysAsks,
    /// "Asks until allowed": asks the owner in every mode, like one that
    /// always asks, but an override can name it, and then it is allowed in
    /// that session.
    AsksUntilAllowed,
    /// "Opens a session" (section 3.5, rules 1 to 5). A tool that opens a
    /// session is always marked "always asks", so this mark implies it.
    OpensSession,
}

/// One tool in the launch manifest's table: its class and marks (sections
/// 3.11 and 4.6). The classes are closed, so a table cannot say what the note
/// forbids: shell is always effectful, a native tool carries no mark, and a
/// tool that opens a session always asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "class", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolSpec {
    /// N, read-only.
    NativeRead,
    /// N, a file edit. `path` names the argument that holds the file's path;
    /// the edit is inside the session's write roots or outside them by that
    /// path alone.
    NativeEdit {
        /// The argument holding the path.
        path: String,
    },
    /// N, shell. Always effectful: the kernel does not parse commands.
    NativeShell,
    /// N, the start of a sub-agent. It has no native deadline (row 23), and
    /// it is not effectful for the recovery hold (section 5).
    NativeSubagentStart,
    /// K, read-only.
    MitzoReadOnly {
        /// The provider that executes it.
        provider: ProviderName,
    },
    /// K, effectful.
    MitzoEffectful {
        /// The provider that executes it.
        provider: ProviderName,
        /// Its mark.
        mark: Mark,
    },
}

impl ToolSpec {
    /// K or N.
    pub fn kind(&self) -> OpKind {
        match self {
            Self::NativeRead | Self::NativeEdit { .. } | Self::NativeShell => OpKind::N,
            Self::NativeSubagentStart => OpKind::N,
            Self::MitzoReadOnly { .. } | Self::MitzoEffectful { .. } => OpKind::K,
        }
    }

    /// Section 2, "Effect class". A sub-agent start is effectful here; for
    /// the recovery hold see [`held`](Self::held).
    pub fn effect(&self) -> EffectClass {
        match self {
            Self::NativeRead | Self::MitzoReadOnly { .. } => EffectClass::ReadOnly,
            _ => EffectClass::Effectful,
        }
    }

    /// Section 5: whether the recovery hold counts it, both as an operation
    /// that can be at risk and as a proposal the hold asks. A sub-agent start
    /// is not effectful for the hold: a cancel makes it `interrupted` every
    /// time (row 16), and its own tool calls are counted themselves.
    pub fn held(&self) -> bool {
        !matches!(self, Self::NativeSubagentStart) && self.effect() == EffectClass::Effectful
    }

    /// K: the provider that executes it.
    pub fn provider(&self) -> Option<&ProviderName> {
        match self {
            Self::MitzoReadOnly { provider } | Self::MitzoEffectful { provider, .. } => {
                Some(provider)
            }
            _ => None,
        }
    }

    /// Row 23: the start of a sub-agent has no native deadline.
    pub fn subagent_start(&self) -> bool {
        matches!(self, Self::NativeSubagentStart)
    }

    /// Decision V13: asks the owner in every mode, and no override changes
    /// that.
    pub fn always_asks(&self) -> bool {
        matches!(
            self,
            Self::MitzoEffectful {
                mark: Mark::AlwaysAsks | Mark::OpensSession,
                ..
            }
        )
    }

    /// Section 3.5, rule 3: a tool whose provider may open a session for it.
    pub fn opens_session(&self) -> bool {
        matches!(
            self,
            Self::MitzoEffectful {
                mark: Mark::OpensSession,
                ..
            }
        )
    }

    /// Section 3.11 (`POL-override`): an override may name this tool. Named
    /// Mitzo tools only, never shell or another native tool, and never a
    /// tool marked "always asks".
    pub fn may_be_overridden(&self) -> bool {
        self.kind() == OpKind::K && !self.always_asks()
    }
}

/// The manifest's tool table, by the exact name a call carries.
pub type ToolTable = BTreeMap<ToolName, ToolSpec>;

/// Section 3.11: whether every override names a tool the table lets an
/// override name. An override list that does not is not a valid grant.
pub fn overrides_valid(table: &ToolTable, overrides: &BTreeSet<ToolName>) -> bool {
    overrides
        .iter()
        .all(|t| table.get(t).is_some_and(ToolSpec::may_be_overridden))
}

/// Section 4.6: whether a write root is a path the policy can compare with:
/// absolute, with no empty, `.` or `..` component and no trailing separator,
/// and not the root itself, which would contain every shared temporary
/// directory. See r21 question: the note leaves the root's syntax to the
/// manifest builder; the kernel refuses what it cannot compare safely.
pub fn write_root_valid(root: &str) -> bool {
    root.len() > 1 && root.starts_with('/') && !root.ends_with('/') && normal(&root[1..])
}

fn normal(rest: &str) -> bool {
    rest.split('/')
        .all(|c| !c.is_empty() && c != "." && c != "..")
}

/// Whether `path` is inside one of `roots`, by its text alone. A path that is
/// not absolute, or has an empty, `.` or `..` component, is outside: the
/// kernel never resolves a session's paths (it reads no session files), and
/// the sandbox profile is what enforces the roots. See r21 question.
pub fn inside(roots: &BTreeSet<String>, path: &str) -> bool {
    if !path.starts_with('/') || path.ends_with('/') || !normal(&path[1..]) {
        return false;
    }
    roots.iter().any(|r| {
        path == r
            || path
                .strip_prefix(r.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// What policy sees of an operation.
#[derive(Debug, Clone, Copy)]
pub struct PolicyView<'a> {
    /// The session's mode.
    pub mode: Mode,
    /// The grant's named-tool overrides.
    pub overrides: &'a BTreeSet<ToolName>,
    /// The grant's write roots.
    pub write_roots: &'a BTreeSet<String>,
    /// The tool.
    pub tool: &'a ToolName,
    /// Its entry in the manifest's table.
    pub spec: &'a ToolSpec,
    /// The canonical arguments.
    pub args: &'a serde_json::Value,
}

/// What policy says (rows 2 to 5), with the identifier of the rule that
/// decided (section 3.13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Row 4.
    Allow {
        /// The rule.
        rule: &'static str,
    },
    /// Row 3.
    Ask {
        /// The rule.
        rule: &'static str,
    },
    /// Row 2.
    Deny {
        /// The rule.
        rule: &'static str,
    },
}

impl Decision {
    /// Whether it is a deny.
    pub fn is_deny(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    /// Whether it is an ask.
    pub fn is_ask(&self) -> bool {
        matches!(self, Self::Ask { .. })
    }
}

/// Section 3.11: decide.
pub fn decide(view: &PolicyView<'_>) -> Decision {
    use Mode::{Agent, Ask, Auto};
    let allow = |rule| Decision::Allow { rule };
    let ask = |rule| Decision::Ask { rule };
    // `POL-override`: checked before the table, allow-only. An override that
    // names a tool it may not name is never in force (the grant was refused
    // at admission); this check keeps the table's own limit in one place.
    if view.overrides.contains(view.tool) && view.spec.may_be_overridden() {
        return allow("POL-override");
    }
    match (view.spec, view.mode) {
        (ToolSpec::NativeRead, _) => allow("POL-N-read"),
        (ToolSpec::NativeEdit { path }, mode) => {
            let edit_inside = view
                .args
                .get(path)
                .and_then(serde_json::Value::as_str)
                .is_some_and(|p| inside(view.write_roots, p));
            match (edit_inside, mode) {
                (false, _) => Decision::Deny {
                    rule: "POL-N-edit-outside",
                },
                (true, Ask) => ask("POL-N-edit-inside"),
                (true, Agent | Auto) => allow("POL-N-edit-inside"),
            }
        }
        (ToolSpec::NativeShell, Ask | Agent) => ask("POL-N-shell"),
        (ToolSpec::NativeShell, Auto) => allow("POL-N-shell"),
        (ToolSpec::NativeSubagentStart, _) => allow("POL-N-subagent"),
        (ToolSpec::MitzoReadOnly { .. }, _) => allow("POL-K-read-only"),
        (
            ToolSpec::MitzoEffectful {
                mark: Mark::AlwaysAsks | Mark::OpensSession,
                ..
            },
            _,
        ) => ask("POL-K-always-asks"),
        (
            ToolSpec::MitzoEffectful {
                mark: Mark::AsksUntilAllowed,
                ..
            },
            _,
        ) => ask("POL-K-asks-until-allowed"),
        (
            ToolSpec::MitzoEffectful {
                mark: Mark::None, ..
            },
            Ask | Agent,
        ) => ask("POL-K-effectful"),
        (
            ToolSpec::MitzoEffectful {
                mark: Mark::None, ..
            },
            Auto,
        ) => allow("POL-K-effectful"),
    }
}

/// Section 3.11, the lines of kind R: decide on a write by its class. It
/// takes no override, because none can name a class of write.
pub fn decide_write(class: WriteClass, mode: Mode) -> Decision {
    let (rule, always_asks) = match class {
        WriteClass::Push => ("POL-R-push", false),
        WriteClass::PushDelete => ("POL-R-push-delete", true),
        WriteClass::PushTag => ("POL-R-push-tag", true),
        WriteClass::PrOpen => ("POL-R-pr-open", false),
        WriteClass::PrWrite => ("POL-R-pr-write", false),
        WriteClass::PrReview => ("POL-R-pr-review", false),
        WriteClass::PrOther => ("POL-R-pr-other", true),
    };
    match mode {
        Mode::Auto if !always_asks => Decision::Allow { rule },
        Mode::Ask | Mode::Agent | Mode::Auto => Decision::Ask { rule },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The judge's `pol-r-*` scenarios, as far as they read the table.
    #[test]
    fn a_write_is_decided_by_its_class_and_the_mode() {
        for class in WriteClass::ALL {
            let follows_mode = matches!(
                class,
                WriteClass::Push | WriteClass::PrOpen | WriteClass::PrWrite | WriteClass::PrReview
            );
            for mode in [Mode::Ask, Mode::Agent, Mode::Auto] {
                let decision = decide_write(class, mode);
                let allowed = follows_mode && mode == Mode::Auto;
                assert_eq!(decision.is_ask(), !allowed, "{class:?} {mode:?}");
                assert!(!decision.is_deny());
                let (Decision::Allow { rule } | Decision::Ask { rule } | Decision::Deny { rule }) =
                    decision;
                assert_eq!(rule, format!("POL-{}", class.code()));
            }
        }
    }

    #[test]
    fn a_path_is_inside_a_root_by_whole_components() {
        let roots = BTreeSet::from(["/w/s1".to_owned()]);
        assert!(inside(&roots, "/w/s1"));
        assert!(inside(&roots, "/w/s1/a/b.rs"));
        assert!(!inside(&roots, "/w/s10/a"));
        assert!(!inside(&roots, "/w/s1/../s2/a"));
        assert!(!inside(&roots, "/w/s1/./a"));
        assert!(!inside(&roots, "/w/s1//a"));
        assert!(!inside(&roots, "w/s1/a"));
        assert!(!inside(&BTreeSet::new(), "/w/s1/a"));
    }

    #[test]
    fn only_absolute_normal_roots_are_valid() {
        assert!(write_root_valid("/w/s1"));
        for bad in ["/", "", "w", "/w/", "/w/../x", "/w/./x", "/w//x"] {
            assert!(!write_root_valid(bad), "{bad}");
        }
    }
}
