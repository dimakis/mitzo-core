//! The storage reserve (section 3.10): what each admitted thing may still
//! write, and whether the store has room to admit another.
//!
//! "Every record the kernel can ever write belongs to exactly one of these,
//! and each is paid for when the thing it belongs to is admitted." An
//! [`Allowance`] is that table's row for one thing: named slots, each a
//! number of records of one size class. A record written takes its slot. A
//! record with no slot left is one nothing paid for, which the correct model
//! never writes: [`Ledger::unpaid`] lists them, and the scenario run fails on
//! any.

use std::collections::BTreeMap;

use crate::config::Config;

/// The reasons of `budget.refused` (section 3.12): session budget, daily
/// cap, gate closed, capacity.
const BUDGET_REFUSALS: u64 = 4;
/// The reasons of `relay.upstream_refused` (section 3.12): credential
/// refused, permission refused, credential expired, limit reached.
const UPSTREAM_REFUSALS: u64 = 4;
/// The containment journal's records for one launch.
const JOURNAL: u64 = 5;
/// The records of one containment retry.
const RETRY: u64 = 3;

/// The maximum size something is charged at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// Any record but the ones below.
    Record,
    /// A command's receipt.
    Receipt,
    /// A terminal result, at the result bound.
    Result,
    /// One unit of a turn's content.
    Content,
    /// One byte of a tool call's canonical operation.
    Byte,
}

/// The maximum sizes, in the judge's units. A unit of content or of a result
/// is one unit; a record's and a receipt's are the constants the reserve's
/// formula multiplies. No scenario may depend on them:
/// `tests/scenarios.rs` runs every scenario under several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizes {
    /// A record's maximum size.
    pub record: u64,
    /// A receipt's maximum size.
    pub receipt: u64,
}

impl Default for Sizes {
    fn default() -> Self {
        Self {
            record: 10,
            receipt: 7,
        }
    }
}

/// An amount of space, as a scenario states it: so many records, receipts
/// and results at their maximum size, turns' contents at the limit, and
/// bytes of tool calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Space {
    /// Records.
    pub records: u64,
    /// Receipts.
    pub receipts: u64,
    /// Results at the result bound.
    pub results: u64,
    /// Whole turns' contents at the content limit.
    pub contents: u64,
    /// Bytes of tool calls.
    pub bytes: u64,
}

impl Space {
    /// The space in units.
    pub fn units(&self, cfg: &Config) -> u64 {
        self.records * cfg.sizes.record
            + self.receipts * cfg.sizes.receipt
            + self.results * cfg.result_bound
            + self.contents * cfg.content_limit
            + self.bytes
    }
}

/// What something may still write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowance(BTreeMap<&'static str, (Size, u64)>);

impl Allowance {
    fn slot(mut self, name: &'static str, size: Size, count: u64) -> Self {
        self.0.insert(name, (size, count));
        self
    }

    fn record(self, name: &'static str) -> Self {
        self.slot(name, Size::Record, 1)
    }

    fn records(self, names: &[&'static str]) -> Self {
        names.iter().fold(self, |a, name| a.record(name))
    }

    fn receipt(self, name: &'static str) -> Self {
        self.slot(name, Size::Receipt, 1)
    }

    /// The allowance without its receipts: a planted bug's formula.
    #[must_use]
    pub fn without_receipts(mut self) -> Self {
        self.0.retain(|_, (size, _)| *size != Size::Receipt);
        self
    }

    /// The allowance without one slot: a planted bug's formula.
    #[must_use]
    pub fn without(mut self, name: &str) -> Self {
        self.0.remove(name);
        self
    }

    /// Keep only the slot `name`.
    pub fn retain_only(&mut self, name: &str) {
        self.0.retain(|slot, _| *slot == name);
    }

    /// The space it still holds, in units.
    pub fn units(&self, cfg: &Config) -> u64 {
        self.0
            .values()
            .map(|&(size, count)| count * unit(size, cfg))
            .sum()
    }

    fn take(&mut self, name: &str, count: u64) -> bool {
        match self.0.get_mut(name) {
            Some((_, left)) if *left >= count => {
                *left -= count;
                true
            }
            _ => false,
        }
    }

    /// An operation (row 1), without its proposal, which is paid from free
    /// space (revision 24).
    pub fn operation(cfg: &Config) -> Self {
        Self::default()
            .records(&[
                "decision",
                "approval answer",
                "dispatch",
                "cancellation",
                "unknown outcome",
                "reconciliation",
                "acknowledgement",
                "hold release",
            ])
            .slot("query answers", Size::Record, cfg.query_answers as u64)
            .slot("result", Size::Result, 1)
            .receipt("approval receipt")
            .receipt("acknowledgement receipt")
    }

    /// With the proposal, which row 1 writes at once and at its real size:
    /// the bytes of the call it holds, and the rest of the record, which is
    /// at most one control record.
    #[must_use]
    pub fn with_proposal(self, bytes: u64) -> Self {
        self.record("proposal").slot("arguments", Size::Byte, bytes)
    }

    /// With room for a call at the call limit, which nothing sets aside
    /// (`STO-call`): a planted bug's formula.
    #[must_use]
    pub fn with_a_call(self, limit: u64) -> Self {
        self.slot("a call at the limit", Size::Byte, limit)
    }

    /// A turn (row T1), which `waits` for a launch or does not.
    pub fn turn(cfg: &Config, waits: bool) -> Self {
        Self::steer_turn(cfg)
            .slot("waiting", Size::Record, u64::from(waits))
            .receipt("submit receipt")
    }

    /// A turn a steer becomes, paid in full at row T10 (section 14.2, R45).
    /// The steer's receipt was the command's; a later cancel's is here.
    pub fn steer_turn(cfg: &Config) -> Self {
        Self::default()
            .records(&["start", "cancelling", "end"])
            .slot("content", Size::Content, cfg.content_limit)
            .slot("budget refusals", Size::Record, BUDGET_REFUSALS)
            .slot("upstream refusals", Size::Record, UPSTREAM_REFUSALS)
            .receipt("cancel receipt")
    }

    /// A steer (row T9): its own three records (R45) and its receipt.
    pub fn steer() -> Self {
        Self::default()
            .records(&["accepted", "delivery", "outcome"])
            .receipt("steer receipt")
    }

    /// A launch (rows S1 and S8).
    pub fn launch(cfg: &Config) -> Self {
        Self::default()
            .records(&[
                "opening",
                "open",
                "stopping",
                "outcome",
                "marker removal",
                "violation",
            ])
            .slot("journal", Size::Record, JOURNAL)
            .slot("credentials", Size::Record, cfg.relay_profiles)
            .slot("budget refusals", Size::Record, BUDGET_REFUSALS)
            .slot("upstream refusals", Size::Record, UPSTREAM_REFUSALS)
    }

    /// A session (row S1). Its end is a close or an abandonment; a close
    /// requested and not carried out before an abandonment is one more
    /// record than the table's "or" counts (README, readings).
    pub fn session(cfg: &Config) -> Self {
        let retries = cfg.containment_retries;
        Self::default()
            .records(&[
                "close request",
                "close or abandonment",
                "abandoned markers",
                "revocation",
            ])
            .slot("retries", Size::Record, RETRY * retries)
            .receipt("open receipt")
            .receipt("close receipt")
            .receipt("revocation receipt")
            .receipt("abandonment receipt")
            .slot("retry receipts", Size::Receipt, retries)
    }

    /// A command paid for from free space when it is admitted: a policy
    /// change, a restart, or a change to the daily cap or a session's budget.
    pub fn command() -> Self {
        Self::default().record("command").receipt("command receipt")
    }

    /// A budget count that is due, and the record of a new accounting day
    /// (section 4.3), each paid for when it is written.
    pub fn count(due: bool, new_day: bool) -> Self {
        Self::default()
            .slot("count", Size::Record, u64::from(due))
            .slot("day", Size::Record, u64::from(new_day))
    }

    /// One kernel start with `live` sessions neither closed nor abandoned:
    /// its epoch, its self-test's result, the day's budget count, one
    /// violation for each provider, and each session's budget count and
    /// recovery pass (step R1's outcome and marker removal; everything else
    /// recovery writes belongs to an operation, a turn, a steer or the
    /// session).
    pub fn start(cfg: &Config, live: u64) -> Self {
        Self::default()
            .records(&["epoch", "self-test", "day count"])
            .slot(
                "provider violations",
                Size::Record,
                cfg.providers.len() as u64,
            )
            .slot("session counts", Size::Record, live)
            .slot("pass outcomes", Size::Record, live)
            .slot("pass removals", Size::Record, live)
    }
}

fn unit(size: Size, cfg: &Config) -> u64 {
    match size {
        Size::Record => cfg.sizes.record,
        Size::Receipt => cfg.sizes.receipt,
        Size::Result => cfg.result_bound,
        Size::Content | Size::Byte => 1,
    }
}

/// What a reservation belongs to.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Owner {
    /// An operation, by its index.
    Op(usize),
    /// A turn.
    Turn(String),
    /// A steer.
    Steer(String),
    /// A session's launch, by its instance.
    Launch(String, u32),
    /// A session.
    Session(String),
    /// A command paid for when it is admitted.
    Command,
    /// A budget count that is due.
    Count,
    /// This kernel start.
    Start,
}

/// The store's space: what is written, and what is set aside.
#[derive(Debug, Clone, Default)]
pub struct Ledger {
    /// The store's bound in units; `None` until a scenario fills the store.
    pub bound: Option<u64>,
    /// How many further starts are paid for.
    pub paid_starts: u64,
    /// Space written, in units, each record at its maximum size.
    used: u64,
    accounts: BTreeMap<Owner, Allowance>,
    /// Records written that nothing had paid for.
    unpaid: Vec<String>,
}

impl Ledger {
    /// Set `allowance` aside for `owner`.
    pub fn pay(&mut self, owner: Owner, allowance: Allowance) {
        self.accounts.insert(owner, allowance);
    }

    /// Charge one record of `size` (or `count` units of content, or bytes of
    /// a call) to the first of `payers` whose slot is not used up.
    pub fn charge(
        &mut self,
        what: &str,
        payers: &[(Owner, &'static str)],
        size: Size,
        count: u64,
        cfg: &Config,
    ) {
        self.used += count * unit(size, cfg);
        let paid = payers.iter().any(|(owner, slot)| {
            self.accounts
                .get_mut(owner)
                .is_some_and(|a| a.take(slot, count))
        });
        if !paid {
            self.unpaid.push(what.to_owned());
        }
    }

    /// Give back what the owners for which `finished` holds have left.
    pub fn release(&mut self, finished: impl Fn(&Owner) -> bool) {
        self.accounts.retain(|owner, _| !finished(owner));
    }

    /// What `owner` has left, to reduce it.
    pub fn account(&mut self, owner: &Owner) -> Option<&mut Allowance> {
        self.accounts.get_mut(owner)
    }

    /// Space written or set aside, leaving out owners for which `finished`
    /// holds, plus `standing` (the further starts' share).
    pub fn taken(&self, finished: impl Fn(&Owner) -> bool, standing: u64, cfg: &Config) -> u64 {
        let reserved: u64 = self
            .accounts
            .iter()
            .filter(|(owner, _)| !finished(owner))
            .map(|(_, a)| a.units(cfg))
            .sum();
        self.used + reserved + standing
    }

    /// The store is over its bound: something was admitted without room.
    pub fn over_bound(&mut self) {
        self.unpaid.push("the store is over its bound".to_owned());
    }

    /// Records written that nothing had paid for.
    pub fn unpaid(&self) -> &[String] {
        &self.unpaid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check every scenario runs under: a record whose slot is used up,
    /// or whose owner gave its reservation back, is one nothing paid for.
    #[test]
    fn a_record_nothing_paid_for_is_listed() {
        let cfg = Config::default();
        let mut ledger = Ledger::default();
        let op = Owner::Op(0);
        ledger.pay(op.clone(), Allowance::operation(&cfg));
        let dispatch = [(op.clone(), "dispatch")];
        ledger.charge("first", &dispatch, Size::Record, 1, &cfg);
        assert!(ledger.unpaid().is_empty());
        ledger.charge("second", &dispatch, Size::Record, 1, &cfg);
        assert_eq!(ledger.unpaid(), ["second"]);
        ledger.release(|owner| *owner == op);
        ledger.charge("late", &[(op, "result")], Size::Result, 1, &cfg);
        assert_eq!(ledger.unpaid(), ["second", "late"]);
    }

    /// Writing a paid-for record moves its space from set aside to written,
    /// and a release gives back only what was not written.
    #[test]
    fn a_release_gives_back_what_was_not_written() {
        let cfg = Config::default();
        let mut ledger = Ledger::default();
        let turn = Owner::Turn("t1".to_owned());
        ledger.pay(turn.clone(), Allowance::turn(&cfg, false));
        let taken = |ledger: &Ledger| ledger.taken(|_| false, 0, &cfg);
        let full = taken(&ledger);
        ledger.charge(
            "turn.started t1",
            &[(turn.clone(), "start")],
            Size::Record,
            1,
            &cfg,
        );
        assert_eq!(taken(&ledger), full);
        ledger.release(|owner| *owner == turn);
        assert_eq!(taken(&ledger), cfg.sizes.record);
    }
}
