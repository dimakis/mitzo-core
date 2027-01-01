//! The owner's model accounts (section 4.3): the custodian's store, the
//! calls that change it from a device and the Mac's own commands, the
//! kernel's view of it, and the credential each launch is issued.
//!
//! The store is the custodian's. It is no part of the log, so nothing here
//! writes a record but the issue itself, and a kernel restart finds the store
//! as the last change left it.

use std::collections::{BTreeMap, BTreeSet};

use super::{Caller, Effect, Model, StartKind};
use crate::fault::Fault;

/// The credential kinds a device may add, replace and remove.
pub const API_KEYS: &[&str] = &["anthropic-api-key", "openai-api-key"];

/// The kinds that only the Mac may change. Each has an expiry.
pub const SUBSCRIPTIONS: &[&str] = &["anthropic-oauth", "chatgpt-oauth"];

/// The way a credential came into the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    /// The owner's command at the Mac.
    Mac,
    /// A call on the owner's client connection.
    Client,
}

/// What a change does to the account under its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// Put a credential under a label that has none.
    Add,
    /// Put another credential in the place of the one named.
    Replace,
    /// Remove the account, if it has the credential named.
    Remove,
}

impl Act {
    /// The answer to a change that was made.
    fn done(self) -> &'static str {
        match self {
            Self::Add => "added",
            Self::Replace => "replaced",
            Self::Remove => "removed",
        }
    }
}

/// The credential a change makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCredential {
    /// The judge's label for the credential, and so for its ID.
    pub makes: String,
    /// The judge's label for the value.
    pub value: String,
    /// The kind the value's prefix shows, if it shows one.
    pub looks_like: Option<String>,
    /// The models the owner names for it.
    pub models: Vec<String>,
    /// How long it is good for, from now.
    pub expires: Option<u64>,
    /// It was saved before credentials had IDs.
    pub without_id: bool,
}

/// One change to the store, as a device or the Mac's command asks for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountChange {
    /// What it does.
    pub act: Act,
    /// The account.
    pub label: String,
    /// The kind of the account it adds.
    pub kind: String,
    /// The credential it names, by the judge's label; `None` is `none`.
    pub names: Option<String>,
    /// The credential it puts there. A removal has none.
    pub new: Option<NewCredential>,
    /// Where it comes from.
    pub way: Way,
}

/// How the custodian's next write goes wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadWrite {
    /// Nothing was written, and the custodian says so.
    Failed,
    /// The custodian does not say what became of the write.
    Unknown {
        /// Whether the change is in the store.
        wrote: bool,
    },
}

/// A credential in the custodian's store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Credential {
    kind: String,
    /// Its ID; `None` for one saved before credentials had them.
    id: Option<String>,
    /// How many credentials the account has had, this one included.
    serial: u64,
    value: String,
    models: BTreeSet<String>,
    expires: Option<u64>,
    /// When it was put there, and by which way.
    added: Option<(u64, Way)>,
}

impl Credential {
    fn expired(&self, now: u64) -> bool {
        self.expires.is_some_and(|at| at <= now)
    }
}

/// The custodian's store, the kernel's view of it, and the judge's seams.
#[derive(Debug, Clone, Default)]
pub(super) struct Accounts {
    store: BTreeMap<String, Credential>,
    /// What the kernel last heard from `account.status`.
    view: BTreeMap<String, Credential>,
    /// The ID that each credential a scenario names was given.
    ids: BTreeMap<String, String>,
    /// The kind of each credential a scenario names.
    kinds: BTreeMap<String, String>,
    drawn: u64,
    /// The custodian does not answer `account.status`.
    silent: bool,
    bad_write: Option<BadWrite>,
    /// Changes that reach the custodian just before its next issue.
    at_issue: Vec<AccountChange>,
    /// The value the relay of each launch was given: the judge's witness.
    relays: BTreeMap<(String, u32), String>,
    /// A planted bug's removal that has not reached the disk.
    unflushed: Option<(String, Credential)>,
}

impl Accounts {
    /// The kernel starts: its view has gone, and the store is what is on the
    /// disk.
    pub(super) fn restarted(mut self) -> Self {
        if let Some((label, credential)) = self.unflushed.take() {
            self.store.entry(label).or_insert(credential);
        }
        self.view.clear();
        self.refresh_all();
        self
    }

    /// Ask the custodian about one account. False if it does not answer:
    /// then the view stays as it was.
    fn refresh(&mut self, label: &str) -> bool {
        if self.silent {
            return false;
        }
        match self.store.get(label) {
            Some(credential) => self.view.insert(label.to_owned(), credential.clone()),
            None => self.view.remove(label),
        };
        true
    }

    fn refresh_all(&mut self) -> bool {
        if !self.silent {
            self.view = self.store.clone();
        }
        !self.silent
    }

    /// The judge's label for a credential's ID; `none` if it has no ID.
    fn shown(&self, credential: &Credential) -> &str {
        let Some(id) = &credential.id else {
            return "none";
        };
        self.ids
            .iter()
            .find(|(_, known)| *known == id)
            .map_or("unknown", |(label, _)| label)
    }
}

impl Model {
    // ----- changing an account (ENROL-key, ENROL-change) --------------------

    /// A change from a client's connection. It is no command: it has no ID,
    /// no receipt, no record and no event, and it needs no space in the log's
    /// store.
    pub fn account_call(&mut self, caller: &Caller, change: &AccountChange) -> Effect {
        self.call(|m| {
            if *caller != Caller::Owner && !m.has(Fault::KeyChangeFromAnyCaller) {
                return Some("forbidden".to_owned());
            }
            if m.has(Fault::KeyChangeNeedsSpace) && !m.fits(1) {
                return Some("capacity".to_owned());
            }
            Some(m.change_account(change))
        })
    }

    /// A change by the Mac's own command, which works while the kernel does
    /// not run, too.
    pub fn account_command(&mut self, change: &AccountChange) -> Effect {
        if self.down().is_none() {
            return self.call(|m| Some(m.change_account(change)));
        }
        let reply = match self.change_store(change) {
            Ok(()) => change.act.done(),
            Err(code) => code,
        };
        Effect {
            reply: Some(reply.to_owned()),
            sent: Vec::new(),
        }
    }

    /// The change reaches the custodian while the next launch asks for its
    /// credential, and goes first.
    pub fn account_at_issue(&mut self, change: AccountChange) -> Effect {
        self.accounts.at_issue.push(change);
        Effect::default()
    }

    /// The store's write decides the answer. Then the kernel refreshes its
    /// view, and nothing about that makes a refusal.
    fn change_account(&mut self, change: &AccountChange) -> String {
        if let Err(code) = self.change_store(change) {
            return code.to_owned();
        }
        let refreshed = self.accounts.refresh(&change.label);
        if !refreshed && self.has(Fault::ViewFailureRefusesChange) {
            return "store_failed".to_owned();
        }
        if self.has(Fault::KeyChangeIsRecorded) {
            self.commit(vec![format!("account.changed {}", change.label)]);
        }
        self.disturb_running(change);
        if change.act == Act::Add && !refreshed && !self.has(Fault::UnusableKeySaidReady) {
            return "added not_ready".to_owned();
        }
        change.act.done().to_owned()
    }

    /// Planted bugs: a change that reaches the chats that are running. In
    /// the correct model it touches none of them.
    fn disturb_running(&mut self, change: &AccountChange) {
        let stops = match change.act {
            Act::Add => false,
            Act::Replace => self.has(Fault::ReplacementStopsSessions),
            Act::Remove => self.has(Fault::RemovalStopsSessions),
        };
        let running: Vec<(String, u32)> = self
            .sessions
            .iter()
            .filter(|(_, x)| x.gate_open && x.account.as_ref() == Some(&change.label))
            .map(|(s, x)| (s.clone(), x.instance))
            .collect();
        for (s, instance) in running {
            if stops {
                self.step_with(&s, |m, step| {
                    m.stop(&s, "credential_unavailable", "session_stopped", step);
                });
            }
            if let Some(new) = &change.new
                && self.has(Fault::ReplacementReachesRunningRelay)
            {
                let relay = (s, instance);
                self.accounts.relays.insert(relay, new.value.clone());
            }
        }
    }

    /// The custodian: compare and write, as one step under its lock. An
    /// `Err` is the refusal.
    fn change_store(&mut self, change: &AccountChange) -> Result<(), &'static str> {
        let there = self.accounts.store.get(&change.label).cloned();
        let kind = self.accepts(change, there.as_ref())?;
        let bad = self.accounts.bad_write.take();
        if matches!(bad, None | Some(BadWrite::Unknown { wrote: true })) {
            self.write_store(change, kind, there);
        } else if change.act == Act::Replace && self.has(Fault::ReplacementRemovesFirst) {
            self.accounts.store.remove(&change.label);
        }
        match bad {
            None => Ok(()),
            Some(BadWrite::Failed) => Err("store_failed"),
            Some(BadWrite::Unknown { .. }) if self.has(Fault::UnknownWriteSaidFailed) => {
                Err("store_failed")
            }
            Some(BadWrite::Unknown { .. }) => Err("store_unknown"),
        }
    }

    /// What the custodian checks before it writes: the kind of the account
    /// the change leaves, or the refusal.
    fn accepts(
        &self,
        change: &AccountChange,
        there: Option<&Credential>,
    ) -> Result<String, &'static str> {
        let mac = change.way == Way::Mac;
        match (change.act, there) {
            (Act::Add, Some(_)) => {
                let replaces = if mac {
                    Fault::MacEnrolReplaces
                } else {
                    Fault::AddReplaces
                };
                if !self.has(replaces) {
                    return Err("label_in_use");
                }
            }
            (Act::Add, None) => {}
            (Act::Replace, None) if self.has(Fault::ReplacementAddsMissing) => {}
            (_, None) => return Err("account_missing"),
            (act, Some(there)) => {
                if !mac
                    && !API_KEYS.contains(&there.kind.as_str())
                    && !self.has(Fault::DeviceChangesAnyKind)
                {
                    return Err("kind_not_changeable");
                }
                let any = match (change.way, act) {
                    (Way::Mac, _) => Fault::MacChangeNamesNothing,
                    (Way::Client, Act::Remove) => Fault::StaleRemovalAccepted,
                    (Way::Client, _) => Fault::StaleReplacementAccepted,
                };
                if !self.names_it(change, there) && !self.has(any) {
                    return Err("stale");
                }
            }
        }
        let kind = there.map_or(&change.kind, |c| &c.kind);
        let contradicts = change
            .new
            .as_ref()
            .and_then(|new| new.looks_like.as_ref())
            .is_some_and(|shown| shown != kind);
        if contradicts && !self.has(Fault::ContradictingPrefixAccepted) {
            return Err("invalid");
        }
        Ok(kind.clone())
    }

    /// Whether the credential the change names is the one that is there.
    fn names_it(&self, change: &AccountChange, there: &Credential) -> bool {
        match &change.names {
            None => there.id.is_none() || self.has(Fault::NoneNamesAny),
            Some(label) => there.id.is_some() && self.accounts.ids.get(label) == there.id.as_ref(),
        }
    }

    fn write_store(&mut self, change: &AccountChange, kind: String, there: Option<Credential>) {
        let Some(new) = &change.new else {
            self.accounts.store.remove(&change.label);
            if self.has(Fault::RemovalNotFlushed) {
                self.accounts.unflushed = there.map(|c| (change.label.clone(), c));
            }
            return;
        };
        self.accounts.drawn += 1;
        let serial = there.as_ref().map_or(1, |c| c.serial + 1);
        let id = if self.has(Fault::CredentialIdFromValue) {
            format!("value {}", new.value)
        } else if self.has(Fault::CredentialIdCountsForAccount) {
            format!("{} {serial}", change.label)
        } else {
            format!("drawn {}", self.accounts.drawn)
        };
        let id = (!new.without_id).then_some(id);
        if let Some(id) = &id {
            self.accounts.ids.insert(new.makes.clone(), id.clone());
            self.accounts.kinds.insert(new.makes.clone(), kind.clone());
        }
        let keeps = new.models.is_empty() && !self.has(Fault::ReplacementDropsModels);
        let models = match &there {
            Some(there) if keeps => there.models.clone(),
            _ => new.models.iter().cloned().collect(),
        };
        let added = match &there {
            Some(there) if self.has(Fault::ReplacementKeepsOldTrace) => there.added,
            _ => (!new.without_id).then_some((self.now, change.way)),
        };
        self.accounts.store.insert(
            change.label.clone(),
            Credential {
                kind,
                id,
                serial,
                value: new.value.clone(),
                models,
                expires: new.expires.map(|ms| self.now + ms),
                added,
            },
        );
    }

    // ----- the judge's seams ------------------------------------------------

    /// Whether the scenario's label names a credential the custodian made.
    pub fn knows_account_credential(&self, label: &str) -> bool {
        self.accounts.ids.contains_key(label)
    }

    /// The kind of the credential a change to `account` names, also once it is
    /// no longer there. One without an ID is known only by its account; `None`
    /// if there is no such account.
    pub fn named_kind(&self, account: &str, names: Option<&str>) -> Option<String> {
        match names {
            Some(label) => self.accounts.kinds.get(label).cloned(),
            None => self.accounts.store.get(account).map(|c| c.kind.clone()),
        }
    }

    /// The custodian stops answering `account.status`, or answers again. It
    /// still writes changes and issues credentials.
    pub fn custodian_status(&mut self, answers: bool) -> Effect {
        self.accounts.silent = !answers;
        Effect::default()
    }

    /// The custodian's next write goes wrong.
    pub fn custodian_fail_write(&mut self, how: BadWrite) -> Effect {
        self.accounts.bad_write = Some(how);
        Effect::default()
    }

    /// The value the relay of one launch was given, by the judge's label.
    pub fn relay_value(&self, s: &str, instance: Option<u32>) -> Option<String> {
        let instance = instance.or_else(|| self.newest_instance(s))?;
        self.accounts.relays.get(&(s.to_owned(), instance)).cloned()
    }

    // ----- the accounts read ------------------------------------------------

    /// The accounts read (section 3.12): the kernel asks the custodian first,
    /// and says whether it answered. `Err` is a refusal.
    pub fn accounts_read(&mut self, caller: &Caller) -> Result<(Vec<String>, bool), String> {
        if let Some(down) = self.down() {
            return Err(down.reply.unwrap_or_default());
        }
        if *caller != Caller::Owner && !self.has(Fault::AccountsReadByAnyCaller) {
            return Err("forbidden".to_owned());
        }
        let refreshed = self.has(Fault::AccountsReadAsksNobody) || self.accounts.refresh_all();
        let accounts = self
            .accounts
            .view
            .iter()
            .map(|(label, c)| self.render_account(label, c))
            .collect();
        Ok((accounts, refreshed))
    }

    fn render_account(&self, label: &str, c: &Credential) -> String {
        let state = if c.expired(self.now) {
            "expired"
        } else {
            "usable"
        };
        let mut out = format!(
            "{label} kind={} state={state} credential={}",
            c.kind,
            self.accounts.shown(c)
        );
        if let Some((at, way)) = c.added {
            let way = match way {
                Way::Mac => "mac",
                Way::Client => "client",
            };
            out.push_str(&format!(" at={at} by={way}"));
        }
        if !c.models.is_empty() {
            let models: Vec<&str> = c.models.iter().map(String::as_str).collect();
            out.push_str(&format!(" models={}", models.join(",")));
        }
        out
    }

    // ----- the account of a session (ENROL, ENROL-in-use) -------------------

    /// Step 7 for an open or a restart that names an account: the refusal,
    /// from the kernel's view.
    pub(super) fn account_refused(&self, label: &str) -> Option<&'static str> {
        if self.has(Fault::MissingAccountAdmitted) {
            return None;
        }
        match self.accounts.view.get(label) {
            None => Some("account_missing"),
            Some(c) if c.expired(self.now) => Some("account_expired"),
            Some(_) => None,
        }
    }

    /// The kind of the account, as the kernel's view has it.
    pub(super) fn account_kind(&self, label: &str) -> String {
        self.accounts
            .view
            .get(label)
            .map(|c| c.kind.clone())
            .unwrap_or_default()
    }

    /// Whether the pending launch configuration names another account than the
    /// last launch's.
    pub(super) fn changes_account(&self, s: &str, pending: Option<&String>) -> bool {
        pending.is_some() && pending != self.sessions[s].account.as_ref()
    }

    /// Row S8 launches under `account`, if a restart named one. Another
    /// account than the last launch's starts `fresh`; a replaced credential
    /// does not, for to the kernel it is the same account. Returns the start
    /// kind.
    pub(super) fn launch_account(
        &mut self,
        s: &str,
        account: Option<&String>,
        start: Option<StartKind>,
    ) -> Option<StartKind> {
        let changed = self.changes_account(s, account);
        let sess = &self.sessions[s];
        let stored = sess
            .account
            .as_ref()
            .and_then(|a| self.accounts.store.get(a));
        let replaced = stored.is_some() && stored != sess.held.as_ref();
        if let Some(account) = account.filter(|_| changed) {
            let kind = self.account_kind(account);
            let sess = self.sess(s);
            sess.account = Some(account.clone());
            sess.account_kind = kind;
            sess.held = None;
        }
        let fresh = (changed && !self.has(Fault::AccountChangeResumes))
            || (replaced && self.has(Fault::ReplacementStartsFresh));
        start.or(fresh.then_some(StartKind::Fresh))
    }

    /// Rows S1 and S8, once `session.opening` is durable: the custodian
    /// issues the launch its credential, the kernel records which one, and
    /// only then does the relay get it. With none to issue the launch fails
    /// (row S3), and nothing reaches the relay.
    pub(super) fn issue_credential(&mut self, s: &str) {
        let Some(label) = self.session(s).and_then(|x| x.account.clone()) else {
            return;
        };
        // The opening is durable, whatever becomes of the next write.
        self.settle();
        if self.storage.latched {
            return;
        }
        let at_opening = self.accounts.store.get(&label).cloned();
        let first = std::mem::take(&mut self.accounts.at_issue);
        for change in &first {
            // No step of the scenario hears this answer: it reads the
            // accounts instead.
            let _unheard = self.change_store(change);
        }
        let issued = self.issued(s, &label, at_opening);
        for change in &first {
            self.accounts.refresh(&change.label);
        }
        let Some(credential) = issued else {
            if self.has(Fault::LaunchGoesOnWithoutCredential) {
                return;
            }
            let cause = if self.has(Fault::NoCredentialIsLaunchFailed) {
                "launch_failed"
            } else {
                "credential_unavailable"
            };
            self.step_with(s, |m, step| m.stop(s, cause, "session_stopped", step));
            return;
        };
        let relay = (s.to_owned(), self.sessions[s].instance);
        let value = credential.value.clone();
        if self.has(Fault::BlockPassedBeforeRecord) {
            self.accounts.relays.insert(relay.clone(), value.clone());
        }
        let named = match self.accounts.view.get(&label) {
            Some(seen) if self.has(Fault::IssueRecordsTheView) => seen,
            _ => &credential,
        };
        let mut record = format!(
            "relay.credential_issued {s} label={label} kind={} profile=model credential={}",
            credential.kind,
            self.accounts.shown(named)
        );
        if let Some(at) = credential.expires {
            record.push_str(&format!(" expiry={at}"));
        }
        self.sess(s).held = Some(credential);
        self.commit(vec![record]);
        if !self.storage.latched {
            self.accounts.relays.insert(relay, value);
        }
    }

    /// What the custodian issues for a launch on `label`: what its store has
    /// at that moment, if the session may use it. The planted bugs take it
    /// from somewhere else.
    fn issued(&self, s: &str, label: &str, at_opening: Option<Credential>) -> Option<Credential> {
        let sess = &self.sessions[s];
        let stored = self.accounts.store.get(label).cloned();
        let credential = if self.has(Fault::LaunchUsesTheView) {
            self.accounts.view.get(label).cloned()
        } else if self.has(Fault::LaunchUsesCredentialAtOpening) {
            at_opening
        } else if self.has(Fault::SessionKeepsFirstCredential) {
            sess.held.clone().or(stored)
        } else if self.has(Fault::RemovedCredentialStillIssued) {
            stored.or(sess.held.clone())
        } else {
            stored
        }?;
        let expired = credential.expired(self.now) && !self.has(Fault::ExpiredCredentialIssued);
        (!expired && credential.kind == sess.account_kind).then_some(credential)
    }
}
