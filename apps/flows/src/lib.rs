//! Flow definitions (`docs/flows.md`): parse and validate a definition
//! against `schemas/flows/v1`, write its canonical form and digest, and
//! show the change between two versions with widening changes marked.
//!
//! This is slices 2, 4a, 4b and 5 of that document's section 11. It also
//! holds the step machine ([`machine`]), which decides a run's next actions
//! as a pure function of its definition and recorded events; the run
//! ledger ([`ledger`]), a durable record of each run on the `journal`
//! crate; the runner's outside actions with their intents and recovery
//! ([`runner`]), against narrow interfaces to the inbox, the kernel and
//! pull-request watch; and recipe assembly ([`recipe`]), which builds a
//! role step's context at the step's exact head under the recipe's byte
//! cap.
//!
//! ```text
//! TOML ─► parse (schema layer) ─► validate (the validator's rules,
//!         given the admitted manifest's capabilities) ─► Definition
//!         ─► canonical / digest / diff
//! ```

mod canonical;
mod definition;
mod diff;
pub mod ledger;
pub mod lists;
pub mod machine;
mod parse;
pub mod recipe;
mod report;
mod rules;
pub mod runner;

pub use canonical::{canonical, digest, digest_of};
pub use definition::*;
pub use diff::{Change, Widening, diff};
pub use lists::RefusalCode;
pub use parse::parse;
pub use report::{Finding, Report, ReportError, is_commit, is_execution_id, parse_report};

/// Why a definition is refused, and the field it is about: a dotted path
/// with array indexes in brackets, such as `roles.reviewer.budget.requests`
/// or `steps[4].gate[3]`. The empty field is the whole document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: RefusalCode,
    pub field: String,
    pub message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let field = if self.field.is_empty() {
            "(document)"
        } else {
            &self.field
        };
        write!(f, "{}: {field}: {}", self.code, self.message)
    }
}

/// What the validator needs from the admitted manifest: which routes take
/// images and which Mitzo tools open a session (docs/flows.md section 4.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub routes: Vec<RouteCapability>,
    pub tools: Vec<ToolCapability>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteCapability {
    pub harness: String,
    pub account: String,
    pub model: String,
    pub images: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCapability {
    pub name: String,
    pub opens_session: bool,
}

impl Capabilities {
    /// Whether the manifest says the route's model takes images. A route
    /// the manifest does not list takes none.
    pub fn takes_images(&self, r: &Route) -> bool {
        self.routes.iter().any(|c| {
            c.harness == r.harness && c.account == r.account && c.model == r.model && c.images
        })
    }

    /// Whether the manifest marks the tool as opening a session.
    pub fn opens_session(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| t.name == tool && t.opens_session)
    }
}

/// Parses `text` and applies the validator's rules. Every refusal found is
/// returned; the schema layer's come alone, since the rules need a
/// definition that fits the schema. An accepted definition is returned
/// normalized ([`Definition::normalize`]).
pub fn validate(text: &str, caps: &Capabilities) -> Result<Definition, Vec<Refusal>> {
    let mut d = parse(text)?;
    let refusals = rules::check(&d, caps);
    if !refusals.is_empty() {
        return Err(refusals);
    }
    d.normalize();
    Ok(d)
}

pub(crate) fn field_key(parent: &str, key: &str) -> String {
    if parent.is_empty() {
        key.to_owned()
    } else {
        format!("{parent}.{key}")
    }
}

pub(crate) fn field_index(parent: &str, i: usize) -> String {
    format!("{parent}[{i}]")
}
