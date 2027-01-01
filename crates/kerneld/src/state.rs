//! The current-state reads on the client wire (kernel note revision 21,
//! section 3.12): the kernel's answer to each read, made into the wire's
//! view.
//!
//! [`answer`] runs on the kernel's thread, through
//! [`KernelHandle::drive`](crate::daemon::KernelHandle::drive), so the
//! answer is the state at one step. It returns that step's sequence number.
//! The daemon names as the read's cursor the newest event at or before that
//! step ([`EventStore::cursor_at`](crate::source::EventStore::cursor_at)),
//! once the publisher has passed it.

use mitzo_client_events::{CredentialId, CredentialRef, Name};
use mitzo_client_transport::account::AccountCredential;
use mitzo_client_transport::ids::{SessionId as WSession, TurnId as WTurn};
use mitzo_client_transport::state::{
    AccountFileReason, AccountReason, AccountStateName, AccountView, AddedBy, CapabilitiesView,
    GrantAllView, InstallationView, ManifestView, PendingStart, PendingView, PowerSource,
    PowerView, SessionStateName, SessionView, StateAnswer, StateRequest, TurnStateName, TurnView,
};
use mitzo_client_transport::wire::{CallerName, Mode, ReadRefusal, ReadRefusalCode, StartKind};
use mitzo_journal::Storage;
use mitzo_kernel::Kernel;
use mitzo_kernel::admission::Caller;
use mitzo_kernel::ids::{CredentialRef as KernelCredential, ProviderName, SessionId};
use mitzo_kernel::op::TurnState;
use mitzo_kernel::ports::{self as kports, AccountState};
use mitzo_kernel::read::{self as kread, AsOf, SessionFilter};
use mitzo_kernel::record::{self as krec, Setter};
use mitzo_kernel::serve::Source;
use mitzo_kernel::state::SessionState;

use crate::events::{unavailable_reason, upstream_reason};

/// Answers `request` for `caller` from the kernel's current state: the
/// step's sequence number and the answer, or the read's refusal.
pub fn answer<S: Storage>(
    k: &mut Kernel<S>,
    caller: &Caller,
    request: StateRequest,
) -> Result<(u64, StateAnswer), ReadRefusal> {
    match request {
        StateRequest::Session(s) => {
            let r = k.read_session(caller, SessionId(s.0)).map_err(refusal)?;
            at(r, |v| session(v).map(StateAnswer::Session))
        }
        StateRequest::Sessions { live_only } => {
            let r = k
                .read_sessions(caller, SessionFilter { live_only })
                .map_err(refusal)?;
            at(r, |v| {
                v.into_iter()
                    .map(session)
                    .collect::<Result<_, _>>()
                    .map(StateAnswer::Sessions)
            })
        }
        StateRequest::Installation => {
            let r = k.read_installation(caller).map_err(refusal)?;
            at(r, |v| installation(v).map(StateAnswer::Installation))
        }
        StateRequest::Accounts => {
            let r = k.read_accounts(caller).map_err(refusal)?;
            at(r, |v| {
                Ok(StateAnswer::Accounts {
                    accounts: v.accounts.into_iter().map(account).collect(),
                    refreshed: v.refreshed,
                })
            })
        }
        StateRequest::Manifests => {
            let r = k.read_manifests(caller).map_err(refusal)?;
            at(r, |v| {
                Ok(StateAnswer::Manifests(
                    v.into_iter().map(manifest).collect(),
                ))
            })
        }
    }
}

fn at<T>(
    r: AsOf<T>,
    f: impl FnOnce(T) -> Result<StateAnswer, ReadRefusal>,
) -> Result<(u64, StateAnswer), ReadRefusal> {
    Ok((r.cursor.0, f(r.value)?))
}

/// The kernel's read refusal on the wire.
pub fn refusal(r: kread::ReadRefusal) -> ReadRefusal {
    use kread::ReadRefusal as K;
    match r {
        K::Invalid => ReadRefusal::invalid("the read does not fit its schema"),
        K::Forbidden => ReadRefusal::bare(ReadRefusalCode::Forbidden),
        K::UnknownSession => ReadRefusal::bare(ReadRefusalCode::UnknownSession),
        K::ReadFailed => ReadRefusal::bare(ReadRefusalCode::ReadFailed),
    }
}

/// A value the kernel holds that the wire cannot carry (an instance number
/// past `u32`, a name the wire's form refuses). It is never expected; the
/// read is refused `read_failed` rather than shown wrongly.
fn unshowable() -> ReadRefusal {
    ReadRefusal::bare(ReadRefusalCode::ReadFailed)
}

fn name(n: &ProviderName) -> Result<Name, ReadRefusal> {
    Name::new(n.0.clone()).map_err(|_| unshowable())
}

fn setter(s: &Setter) -> Result<CallerName, ReadRefusal> {
    Ok(match s {
        Setter::Owner => CallerName::Owner,
        Setter::Service { name: n } => CallerName::Service(name(n)?),
    })
}

fn mode(m: krec::Mode) -> Mode {
    match m {
        krec::Mode::Ask => Mode::Ask,
        krec::Mode::Agent => Mode::Agent,
        krec::Mode::Auto => Mode::Auto,
    }
}

fn start_kind(k: krec::StartKind) -> StartKind {
    match k {
        krec::StartKind::Resume => StartKind::Resume,
        krec::StartKind::Fresh => StartKind::Fresh,
    }
}

fn source(s: Source) -> PowerSource {
    match s {
        Source::Opened => PowerSource::Opened,
        Source::Owner => PowerSource::Owner,
        Source::GrantAll => PowerSource::GrantAll,
    }
}

fn session(v: kread::SessionView) -> Result<SessionView, ReadRefusal> {
    let (state, unavailable) = match &v.state {
        SessionState::Opening => (SessionStateName::Opening, None),
        SessionState::Open => (SessionStateName::Open, None),
        SessionState::Stopping => (SessionStateName::Stopping, None),
        SessionState::Quiesced => (SessionStateName::Quiesced, None),
        SessionState::Unavailable(r) => {
            (SessionStateName::Unavailable, Some(unavailable_reason(r)))
        }
        SessionState::Closed => (SessionStateName::Closed, None),
        SessionState::Abandoned => (SessionStateName::Abandoned, None),
    };
    let turn = v.turn.map(|t| TurnView {
        turn: WTurn(t.turn.0),
        state: match t.state {
            TurnState::Waiting => TurnStateName::Waiting,
            TurnState::Running => TurnStateName::Running,
            TurnState::Cancelling { .. } => TurnStateName::Cancelling,
            TurnState::Ended { .. } => TurnStateName::Ended,
        },
    });
    let powers = v
        .powers
        .iter()
        .map(|p| {
            Ok(PowerView {
                name: name(&p.name)?,
                deliver: p.deliver.map(source),
                restart: p.restart.map(source),
            })
        })
        .collect::<Result<_, ReadRefusal>>()?;
    let start = match &v.pending.start {
        Some((kind, by)) => Some(PendingStart {
            kind: start_kind(*kind),
            set_by: setter(by)?,
        }),
        None => None,
    };
    let seed_set_by = v.pending.seed_set_by.as_ref().map(setter).transpose()?;
    Ok(SessionView {
        session: WSession(v.session.0),
        state,
        unavailable_reason: unavailable,
        session_revision: v.revision.0,
        instance: u32::try_from(v.instance.0).map_err(|_| unshowable())?,
        turn,
        steer_pending: v.steer_pending,
        policy_revision: v.policy.0,
        mode: mode(v.mode),
        budget: v.budget,
        spent: v.spent,
        powers,
        pending: PendingView {
            start,
            seed_set_by,
            seed: v.pending.seed_text,
            account: v.pending.account,
        },
        outcome_unknown: v.outcome_unknown,
        awaiting_approval: v.awaiting_approval,
    })
}

fn installation(v: kread::InstallationView) -> Result<InstallationView, ReadRefusal> {
    Ok(InstallationView {
        generation: v.generation.0,
        epoch: v.epoch.0,
        self_test_passed: v.self_test_passed,
        daily_cap: v.daily_cap,
        day_count: v.day_count,
        reserve_free: v.reserve_free,
        grants_all: v
            .grants_all
            .iter()
            .map(|g| {
                Ok(GrantAllView {
                    name: name(&g.name)?,
                    deliver: g.deliver,
                    restart: g.restart,
                    expires_at: g.expires_at,
                })
            })
            .collect::<Result<_, ReadRefusal>>()?,
    })
}

fn file_reason(r: kports::FileReason) -> AccountFileReason {
    match r {
        kports::FileReason::ReadFailed => AccountFileReason::ReadFailed,
        kports::FileReason::Exposed => AccountFileReason::Exposed,
        kports::FileReason::Newer => AccountFileReason::Newer,
        kports::FileReason::Damaged => AccountFileReason::Damaged,
    }
}

fn account(v: kread::AccountView) -> AccountView {
    let unusable = match v.state {
        AccountState::Unusable(why) => Some(file_reason(why)),
        _ => None,
    };
    AccountView {
        label: v.label,
        kind: v.kind,
        state: match v.state {
            AccountState::Usable => AccountStateName::Usable,
            AccountState::Expired => AccountStateName::Expired,
            AccountState::Refused => AccountStateName::Refused,
            AccountState::NotEnrolled => AccountStateName::NotEnrolled,
            AccountState::Unusable(why) => file_reason(why).state(),
        },
        reason: unusable.map(AccountReason::File).or(v
            .reason
            .map(|r| AccountReason::Upstream(upstream_reason(r)))),
        expiry: v.expiry,
        renews: v.renews,
        added_at: v.added.map(|a| a.at),
        added_by: v.added.map(|a| match a.by {
            kports::AddedBy::Mac => AddedBy::Mac,
            kports::AddedBy::Client => AddedBy::Client,
        }),
        // What a removal names (`ENROL-unreadable`): the word for a file that
        // can be removed from a device, and nothing for one that cannot.
        credential: match unusable.map(AccountFileReason::state) {
            None => Some(credential_ref(v.credential).into()),
            Some(AccountStateName::Unreadable) => Some(AccountCredential::Unreadable),
            Some(_) => None,
        },
    }
}

/// The kernel's name for a credential, as the wire has it.
pub(crate) fn credential_ref(c: KernelCredential) -> CredentialRef {
    match c {
        KernelCredential::None => CredentialRef::None,
        KernelCredential::Id(bits) => CredentialRef::Id(CredentialId::from_bits(bits)),
    }
}

/// And back, for a change that names one.
pub(crate) fn kernel_credential(c: CredentialRef) -> KernelCredential {
    match c {
        CredentialRef::None => KernelCredential::None,
        CredentialRef::Id(id) => KernelCredential::Id(id.bits()),
    }
}

fn manifest(v: kread::ManifestView) -> ManifestView {
    ManifestView {
        harness: v.harness,
        capabilities: CapabilitiesView {
            interrupt_stops_tools: v.capabilities.interrupt_stops_tools,
            steering: v.capabilities.steering,
            resume_across_accounts: v.capabilities.resume_across_accounts,
        },
        accounts: v.accounts,
    }
}
