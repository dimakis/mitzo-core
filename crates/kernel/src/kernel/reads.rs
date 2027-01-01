//! Section 3.12 (revision 21): the current-state reads, as the kernel
//! answers them. The views and the closed refusal list are in
//! [`read`](crate::read). Nothing here writes. Nothing changes the state a
//! later step reads, but for the accounts read, which first refreshes the
//! kernel's view of the custodian.

use std::collections::{BTreeMap, BTreeSet};

use mitzo_journal::Storage;

use super::Kernel;
use crate::admission::Caller;
use crate::ids::{Position, ProviderName, SessionId};
use crate::op::OpState;
use crate::ports::{Account, AccountState, FileReason};
use crate::read::{
    AccountView, AccountsView, AsOf, GrantAllView, InstallationView, ManifestView, NamePowers,
    PendingView, ReadRefusal, SessionFilter, SessionView, TurnView,
};
use crate::record::{Opener, UpstreamReason};
use crate::serve::Power;
use crate::state::Session;

/// Who is reading, as the read rules see it.
enum Reader<'a> {
    Owner,
    Service(&'a ProviderName),
}

impl<S: Storage> Kernel<S> {
    /// The read rules (section 3.12, "Who may read"): the owner reads
    /// everything; a service reads as `service:<name>`; a provider, and a
    /// caller that has not authenticated, read nothing.
    fn reader<'a>(&self, caller: &'a Caller) -> Result<Reader<'a>, ReadRefusal> {
        if self.failed.is_some() {
            return Err(ReadRefusal::ReadFailed);
        }
        match caller {
            Caller::Owner => Ok(Reader::Owner),
            Caller::Service(name) => Ok(Reader::Service(name)),
            Caller::Provider(_) | Caller::Unauthenticated => Err(ReadRefusal::Forbidden),
        }
    }

    /// The owner's reads (installation, accounts, manifests).
    fn owner_reads(&self, caller: &Caller) -> Result<(), ReadRefusal> {
        match self.reader(caller)? {
            Reader::Owner => Ok(()),
            Reader::Service(_) => Err(ReadRefusal::Forbidden),
        }
    }

    /// Section 3.5, "What a name may do in a session" (revision 21): a name
    /// reads a session only if its provider side opened it. The owner's
    /// grants of `deliver` and `restart` give no read.
    fn service_reads(name: &ProviderName, s: &Session) -> bool {
        matches!(&s.opener, Opener::Provider { name: by, .. } if by == name)
    }

    /// The cursor every answer names: the newest durable step.
    fn cursor(&self) -> Position {
        self.state.head.unwrap_or(Position(0))
    }

    /// `session.state {session}`.
    pub fn read_session(
        &self,
        caller: &Caller,
        session: SessionId,
    ) -> Result<AsOf<SessionView>, ReadRefusal> {
        let reader = self.reader(caller)?;
        let s = self.state.sessions.get(&session);
        let s = match (reader, s) {
            (Reader::Owner, Some(s)) => s,
            (Reader::Owner, None) => return Err(ReadRefusal::UnknownSession),
            // A service learns nothing about a session it does not read,
            // not even whether it exists.
            (Reader::Service(name), Some(s)) if Self::service_reads(name, s) => s,
            (Reader::Service(_), _) => return Err(ReadRefusal::Forbidden),
        };
        let owner = matches!(caller, Caller::Owner);
        Ok(AsOf {
            cursor: self.cursor(),
            value: self.session_view(s, owner),
        })
    }

    /// `sessions.list {filter}`: every session the caller reads, in
    /// session order.
    pub fn read_sessions(
        &self,
        caller: &Caller,
        filter: SessionFilter,
    ) -> Result<AsOf<Vec<SessionView>>, ReadRefusal> {
        let reader = self.reader(caller)?;
        let owner = matches!(reader, Reader::Owner);
        let value = self
            .state
            .sessions
            .values()
            .filter(|s| match reader {
                Reader::Owner => true,
                Reader::Service(name) => Self::service_reads(name, s),
            })
            .filter(|s| !(filter.live_only && s.state.is_final()))
            .map(|s| self.session_view(s, owner))
            .collect();
        Ok(AsOf {
            cursor: self.cursor(),
            value,
        })
    }

    /// The installation read. Owner only.
    pub fn read_installation(
        &mut self,
        caller: &Caller,
    ) -> Result<AsOf<InstallationView>, ReadRefusal> {
        self.owner_reads(caller)?;
        let free = self.free();
        let held = self.held();
        Ok(AsOf {
            cursor: self.cursor(),
            value: InstallationView {
                generation: self.generation(),
                epoch: self.epoch,
                self_test_passed: self.state.self_test == Some((self.epoch, true)),
                daily_cap: self.state.daily_cap,
                day_count: self.day_count(),
                reserve_free: free.saturating_sub(held),
                grants_all: self.grants_all(),
            },
        })
    }

    /// The accounts read, from the kernel's view of the custodian (section
    /// 4.3). It asks the custodian first, and says when it could not
    /// (revision 24). Owner only. Never the secret. An account the custodian
    /// could not answer for is shown as that, and not as it was known before
    /// (revision 27, `ENROL-unreadable`).
    pub fn read_accounts(&mut self, caller: &Caller) -> Result<AsOf<AccountsView>, ReadRefusal> {
        self.owner_reads(caller)?;
        let refreshed = self.refresh_accounts();
        let unread = Account::unusable(FileReason::ReadFailed, None);
        let mut shown: BTreeMap<&String, &Account> = self.accounts.iter().collect();
        shown.extend(self.unread.iter().map(|label| (label, &unread)));
        let accounts = shown
            .into_iter()
            .map(|(label, a)| AccountView {
                label: label.clone(),
                kind: match a.state {
                    AccountState::Unusable(_) if a.kind.is_empty() => None,
                    _ => Some(a.kind.clone()),
                },
                state: a.state,
                reason: match a.state {
                    AccountState::Expired => Some(UpstreamReason::CredentialExpired),
                    AccountState::Refused => Some(UpstreamReason::CredentialRefused),
                    AccountState::Usable
                    | AccountState::NotEnrolled
                    | AccountState::Unusable(_) => None,
                },
                expiry: a.expiry,
                renews: false,
                added: a.added,
                credential: a.credential,
            })
            .collect();
        Ok(AsOf {
            cursor: self.cursor(),
            value: AccountsView {
                accounts,
                refreshed,
            },
        })
    }

    /// The admitted manifests read. Owner only.
    pub fn read_manifests(&self, caller: &Caller) -> Result<AsOf<Vec<ManifestView>>, ReadRefusal> {
        self.owner_reads(caller)?;
        let value = self
            .cfg
            .manifests
            .iter()
            .map(|(harness, m)| ManifestView {
                harness: harness.clone(),
                capabilities: m.capabilities(),
                accounts: m.accounts().clone(),
                approval_expiry_ms: self.manifest_approval_expiry_ms(m, None),
                approval_expiry_by_tool: self
                    .cfg
                    .approval_expiry_by_tool
                    .keys()
                    .filter(|t| m.tools().contains_key(*t))
                    .map(|t| (t.clone(), self.manifest_approval_expiry_ms(m, Some(t))))
                    .collect(),
                prototype: m.is_prototype(),
            })
            .collect();
        Ok(AsOf {
            cursor: self.cursor(),
            value,
        })
    }

    /// One session's view. `owner` decides whether content (the pending
    /// seed's text) is shown.
    fn session_view(&self, s: &Session, owner: bool) -> SessionView {
        let turn = s.turn.and_then(|t| {
            self.state.turns.get(&t).map(|tu| TurnView {
                turn: t,
                state: tu.state,
            })
        });
        let steer_pending = s.turn.is_some_and(|t| {
            self.state
                .steers
                .values()
                .any(|st| st.turn == t && st.state.pending())
        });
        let ops = self.state.ops.values().filter(|o| o.session == s.id);
        let (mut outcome_unknown, mut awaiting_approval) = (false, false);
        for o in ops {
            match o.state {
                OpState::OutcomeUnknown { .. } => outcome_unknown = true,
                OpState::AwaitingApproval => awaiting_approval = true,
                _ => {}
            }
        }
        let seed = s.pending.seed.as_ref();
        SessionView {
            session: s.id,
            state: s.state.clone(),
            revision: s.revision,
            instance: s.instance,
            turn,
            steer_pending,
            policy: s.policy,
            mode: s.mode,
            budget: s.budget,
            spent: self.budget.session(s.id),
            powers: self.powers(s),
            pending: PendingView {
                start: s.pending.start.clone(),
                seed_set_by: seed.map(|p| p.supplier.clone()),
                seed_text: seed
                    .filter(|_| owner)
                    .and_then(|p| s.seeds.get(&p.digest).cloned()),
                account: s.pending.account.clone(),
            },
            outcome_unknown,
            awaiting_approval,
        }
    }

    /// Which names hold `deliver` and `restart` in `s`, and from where: the
    /// same rule the kernel admits by (`State::power`), so the read and
    /// admission cannot disagree. A name can hold a power only if it opened
    /// the session, has an owner grant recorded there, or has a live
    /// all-sessions grant; names holding neither power are left out.
    fn powers(&self, s: &Session) -> Vec<NamePowers> {
        let mut names: BTreeSet<&ProviderName> = s.served.keys().collect();
        names.extend(self.state.grant_all.keys());
        if let Opener::Provider { name, .. } = &s.opener {
            names.insert(name);
        }
        names
            .into_iter()
            .map(|name| NamePowers {
                name: name.clone(),
                deliver: self.state.power(s.id, name, Power::Deliver),
                restart: self.state.power(s.id, name, Power::Restart),
            })
            .filter(|p| p.deliver.is_some() || p.restart.is_some())
            .collect()
    }

    /// The live all-sessions grants, in name order.
    fn grants_all(&self) -> Vec<GrantAllView> {
        self.state
            .grant_all
            .iter()
            .map(|(name, g)| GrantAllView {
                name: name.clone(),
                deliver: g.deliver,
                restart: g.restart,
                expires_at: g.expires_at,
            })
            .collect()
    }
}
