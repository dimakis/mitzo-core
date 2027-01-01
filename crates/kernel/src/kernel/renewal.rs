//! Section 4.7.4 (`RENEW`): the kernel renews a launch's GitHub tokens
//! before they expire.
//!
//! The kernel is the only one that renews: the relay never asks for a token.
//! The time is a deadline on the kernel's clock (`CLOCK-first`). Each
//! renewal asks the custodian for the same label, session, launch and grant,
//! records `relay.credential_issued {reenrolment: true}`, and only then
//! hands the block to the backend for the running relay.
//!
//! A renewal that fails writes nothing and stops nothing: the relay keeps
//! the old tokens until they expire and then refuses, and the kernel tries
//! again while the session is open. It is reported as a diagnostic.
//!
//! The custodian is asked on the kernel's own thread, as at a launch, so a
//! slow answer holds every session up. It is never asked inside a relay's
//! own call, which has a deadline: a renewal that falls due there waits for
//! the next tick ([`Kernel::clock_for_relay`]).

use std::collections::BTreeMap;

use mitzo_journal::Storage;

use super::{Diagnostic, Kernel, issue_failure};
use crate::admission::Refusal;
use crate::ids::{InstanceNo, SessionId};
use crate::network::Renewal;
use crate::ports::{CredentialProfile, IssueRequest};
use crate::record::Record;
use crate::state::{Session, SessionState};

/// When each session's next renewal is due, for the instance it was set for.
/// In memory only: a restart ends every launch.
pub(super) type Next = BTreeMap<SessionId, (InstanceNo, u64)>;

impl<S: Storage> Kernel<S> {
    fn renewal(&self) -> Renewal {
        self.cfg
            .network
            .as_ref()
            .map(|n| n.renewal)
            .unwrap_or_default()
    }

    /// When `s`'s tokens are to be renewed next: the lead before they
    /// expire, or the time a try has set since. None for a session that is
    /// not open or whose launch was issued none.
    pub(super) fn renewal_at(&self, s: &Session) -> Option<u64> {
        let expiry = s.github_expiry?;
        if s.state != SessionState::Open {
            return None;
        }
        Some(match self.renewals.get(&s.id) {
            Some((instance, at)) if *instance == s.instance => *at,
            _ => expiry.saturating_sub(self.renewal().lead_ms),
        })
    }

    /// Renew `sid`'s tokens once.
    pub(super) fn renew(&mut self, sid: SessionId, now: u64) -> Result<(), Refusal> {
        let sessions = &self.state.sessions;
        self.renewals.retain(|sid, (instance, _)| {
            sessions
                .get(sid)
                .is_some_and(|s| s.instance == *instance && s.state == SessionState::Open)
        });
        let Some(s) = sessions.get(&sid) else {
            return Ok(());
        };
        let (Some(expiry), Some(grant)) = (s.github_expiry, s.network.clone()) else {
            return Ok(());
        };
        let (instance, renewed) = (s.instance, s.reenrolments);
        let renewal = self.renewal();
        // Set before the try, so that however it ends the next is later.
        let wait = if now < expiry {
            renewal.retry_ms
        } else {
            renewal.retry_expired_ms
        };
        self.renewals
            .insert(sid, (instance, now.saturating_add(wait)));
        if renewed >= renewal.max_in_launch {
            self.renewal_failed(sid, "limit", format!("renewed {renewed} times"));
            return Ok(());
        }
        let request = IssueRequest {
            label: grant.label.clone(),
            profile: CredentialProfile::Github,
            session: sid,
            instance,
            scope: Some(grant),
        };
        let issued = self.custodian.issue(&request);
        if let Some((code, detail)) = issue_failure(&issued, request.profile, now) {
            self.renewal_failed(sid, code, detail);
            return Ok(());
        }
        let Ok(block) = issued else {
            return Ok(());
        };
        let record = Record::CredentialIssued {
            session: sid,
            instance,
            label: request.label,
            credential_kind: block.kind.clone(),
            profile: block.profile,
            expiry: block.expiry,
            reenrolment: true,
            credential: block.credential,
        };
        // Durable before the block is passed. Paid from free space (section
        // 3.10), so a full store ends here, with the old tokens in use.
        match self.commit(vec![record], now) {
            Ok(_) => {}
            Err(Refusal::StorageFailed) => return Err(Refusal::StorageFailed),
            Err(other) => {
                self.renewal_failed(sid, "not_recorded", format!("{other:?}"));
                return Ok(());
            }
        }
        // Never sooner than a retry: tokens that live for less than the lead
        // would otherwise be renewed without end.
        let next = block
            .expiry
            .unwrap_or(0)
            .saturating_sub(renewal.lead_ms)
            .max(now.saturating_add(renewal.retry_ms));
        self.renewals.insert(sid, (instance, next));
        self.backend.reenrol(sid, instance, &block);
        Ok(())
    }

    fn renewal_failed(&mut self, session: SessionId, code: &'static str, detail: String) {
        self.diagnose(Diagnostic {
            stage: "credential_renewal",
            code,
            session: Some(session),
            detail,
        });
    }
}
