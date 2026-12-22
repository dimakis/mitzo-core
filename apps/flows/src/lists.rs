//! The closed lists of `schemas/flows/v1/common.schema.json`. Each enum's
//! `ALL` is checked against the schema's list by `tests/schema_lists.rs`.

macro_rules! closed_list {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum $name {
            $(#[doc = concat!("`", $text, "`")] $variant),+
        }

        impl $name {
            /// Every member, in the schema's order.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The member's name in the schema.
            pub fn as_str(self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }

            /// The member named `text`, if there is one.
            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some($name::$variant),)+
                    _ => None,
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

closed_list! {
    /// The kinds of step (section 4.2).
    StepKindName {
        RoleTurn = "role_turn",
        Gate = "gate",
        OwnerChoice = "owner_choice",
        HandOff = "hand_off",
    }
}

closed_list! {
    /// The kinds of role (section 4.1).
    RoleKind {
        Session = "session",
        Consultant = "consultant",
        External = "external",
    }
}

closed_list! {
    /// The kernel's modes.
    Mode {
        Ask = "ask",
        Agent = "agent",
        Auto = "auto",
    }
}

closed_list! {
    /// The events that advance a run (section 4.5).
    Event {
        RoleReported = "role_reported",
        TurnEnded = "turn_ended",
        PullRequestOpen = "pull_request_open",
        PullRequestHeadChanged = "pull_request_head_changed",
        CiResult = "ci_result",
        CentaurReport = "centaur_report",
        ThreadsChanged = "threads_changed",
        GateChanged = "gate_changed",
        OwnerAnswered = "owner_answered",
        OwnerStopped = "owner_stopped",
        Deadline = "deadline",
    }
}

closed_list! {
    /// The skip predicates and their combinators (section 4.2).
    SkipPredicate {
        TaskClass = "task_class",
        DiffLinesAtMost = "diff_lines_at_most",
        PathsOnly = "paths_only",
        LastVerdict = "last_verdict",
        All = "all",
        Any = "any",
    }
}

closed_list! {
    /// The gates (section 4.4).
    Gate {
        CiGreen = "ci_green",
        CentaurClean = "centaur_clean",
        RepositoryGate = "repository_gate",
        OwnerPick = "owner_pick",
        ReviewApproved = "review_approved",
    }
}

closed_list! {
    /// The rules that stop a run (section 4.6).
    StopRule {
        ReviewRounds = "review_rounds",
        ReviewDeclined = "review_declined",
        GateReturns = "gate_returns",
        RoleBudget = "role_budget",
        Deadline = "deadline",
        OwnerStop = "owner_stop",
    }
}

closed_list! {
    /// A work item's declared class (section 4.7).
    TaskClass {
        Server = "server",
        Client = "client",
        Docs = "docs",
        Spec = "spec",
        Fix = "fix",
        Landing = "landing",
        Other = "other",
    }
}

closed_list! {
    /// A review verdict.
    Verdict {
        Approve = "approve",
        Changes = "changes",
    }
}

closed_list! {
    /// The report schemas of section 6.3.
    ReportKind {
        Plan = "plan",
        ReviewVerdict = "review_verdict",
        Done = "done",
    }
}

closed_list! {
    /// The context recipe sources (section 4.3).
    SourceKind {
        Brief = "brief",
        Plan = "plan",
        Diff = "diff",
        Excerpts = "excerpts",
        Files = "files",
        Findings = "findings",
        GateReport = "gate_report",
        Handover = "handover",
    }
}

closed_list! {
    /// Why a definition is refused. `DefinitionInvalid` is a schema refusal;
    /// every other code is one of the validator's rules (the schemas'
    /// README, "The validator's rules").
    RefusalCode {
        DefinitionInvalid = "definition_invalid",
        DuplicateName = "duplicate_name",
        UnknownRole = "unknown_role",
        UnknownStep = "unknown_step",
        UnknownLoop = "unknown_loop",
        UnknownRecipe = "unknown_recipe",
        HandOffNotExternal = "hand_off_not_external",
        RoleTurnExternal = "role_turn_external",
        LoopStepsNotContiguous = "loop_steps_not_contiguous",
        StepInTwoLoops = "step_in_two_loops",
        OnFailNotInLoop = "on_fail_not_in_loop",
        ExitWhenInvalid = "exit_when_invalid",
        LastVerdictOutsideReviewLoop = "last_verdict_outside_review_loop",
        LandWithoutRepositoryGate = "land_without_repository_gate",
        ContinueToGateWithoutCentaur = "continue_to_gate_without_centaur",
        ImagesOnTextOnlyRoute = "images_on_text_only_route",
        GrantNamesOpeningTool = "grant_names_opening_tool",
        StepKindMismatch = "step_kind_mismatch",
    }
}

closed_list! {
    /// The working copy a role's grant reaches.
    WorkingCopy {
        Read = "read",
        Write = "write",
    }
}

closed_list! {
    /// The network a role's grant reaches.
    Network {
        None = "none",
        Repository = "repository",
    }
}

closed_list! {
    /// What a loop does when its rounds are spent without an exit.
    OnExhausted {
        Stop = "stop",
        ContinueToGate = "continue_to_gate",
    }
}
