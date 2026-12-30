//! Admitting a command (section 3.6): who is calling (step 1), what the
//! message names (steps 4 to 6), and the callers' credentials.
//!
//! The rest of the ten steps is in each command's own function, because what
//! they check depends on the command. Each calls [`Model::received`] after
//! its steps 2 and 3 and before its steps 7 to 10.

use std::collections::BTreeMap;

use super::{Caller, Effect, Model, OpState};
use crate::fault::Fault;

/// The longest command ID, in bytes (section 3.5, the code table; R3).
const MAX_ID: usize = 256;

/// What a command's message carries besides the command itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Where the command ID is unique: a session's label, or `None` for the
    /// installation.
    pub scope: Option<String>,
    /// The command ID, if the scenario gives one. A command without one has
    /// an ID no other command has.
    pub id: Option<String>,
    /// The canonical payload, with everything the message names.
    pub payload: String,
    /// The session the revision and the policy revision are about.
    pub session: Option<String>,
    /// The session revision the message names, if it names one.
    pub revision: Option<u64>,
    /// The policy revision a submit, a steer, or a change of mode or of the
    /// overrides names, if it names one.
    pub policy: Option<u64>,
    /// The session revision the sender knew, for a revocation and a change
    /// of mode or overrides, which do not name it. Only planted bugs look.
    pub knew: Option<u64>,
}

/// A client's connection.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Connection {
    /// It authenticated as this caller, with this credential.
    Open(Caller, String),
    /// Its credential was refused.
    Unauthenticated,
    /// It has gone, or the kernel closed it.
    Closed,
}

/// What a command on a connection comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    /// An authenticated caller.
    Caller(Caller),
    /// A connection that did not authenticate.
    Unauthenticated,
    /// A connection that is closed: the message does not arrive.
    Closed,
}

/// The configured credentials and the connections made with them.
#[derive(Debug, Clone, Default)]
pub(super) struct Access {
    /// Each credential, by the judge's label, and the one caller it proves.
    credentials: BTreeMap<String, Caller>,
    connections: BTreeMap<String, Connection>,
}

impl Access {
    /// One credential for each configured caller name, labelled with it.
    pub(super) fn new(names: &[String]) -> Self {
        let mut credentials = BTreeMap::from([("owner".to_owned(), Caller::Owner)]);
        for name in names {
            credentials.insert(format!("provider:{name}"), Caller::Provider(name.clone()));
            credentials.insert(format!("service:{name}"), Caller::Service(name.clone()));
        }
        Self {
            credentials,
            connections: BTreeMap::new(),
        }
    }

    /// The kernel has gone: so has every connection to it. The credentials
    /// are files of the owner's, and stay.
    pub(super) fn drop_connections(&mut self) {
        for connection in self.connections.values_mut() {
            *connection = Connection::Closed;
        }
    }
}

impl Model {
    // ----- steps 4 to 6 ---------------------------------------------------

    /// The message the next command arrives in; `None` once it is decided.
    pub fn set_envelope(&mut self, envelope: Option<Envelope>) {
        self.envelope = envelope;
    }

    /// Steps 4 to 6 for the command being decided: the original receipt of a
    /// duplicate, `mismatch`, or `stale` for the session revision and the
    /// policy revision. A turn or an instance a command names is checked by
    /// the command itself.
    pub(super) fn received(&mut self) -> Option<String> {
        let envelope = self.envelope.clone()?;
        let stale = self.names_an_old_revision(&envelope);
        if let Some((payload, reply)) = self.earlier_receipt(&envelope) {
            let same = payload == envelope.payload;
            if stale
                && ((same && self.has(Fault::StaleBeforeDuplicate))
                    || (!same && self.has(Fault::StaleBeforeMismatch)))
            {
                return Some("stale".to_owned());
            }
            if !same && !self.has(Fault::MismatchGetsReceipt) {
                return Some("mismatch".to_owned());
            }
            if !self.has(Fault::DuplicateAdmitted) {
                return Some(reply);
            }
        }
        stale.then(|| "stale".to_owned())
    }

    fn names_an_old_revision(&self, envelope: &Envelope) -> bool {
        let Some(session) = envelope.session.as_deref().and_then(|s| self.session(s)) else {
            return false;
        };
        let revision = envelope.revision.is_some_and(|r| r != session.revision)
            && !self.has(Fault::OldRevisionAccepted);
        let policy = envelope
            .policy
            .is_some_and(|r| r != session.policy_revision)
            && !self.has(Fault::OldPolicyAccepted)
            && !(envelope.knew.is_some() && self.has(Fault::PolicyChangeNamesNothing));
        // Revision 23: neither a revocation nor a policy change names the
        // session revision.
        let wrongly = envelope.knew.is_some_and(|r| r != session.revision)
            && self.has(match envelope.policy {
                None => Fault::RevocationNamesRevision,
                Some(_) => Fault::PolicyChangeNamesRevision,
            });
        revision || policy || wrongly
    }

    /// What the deduplication records hold for the command's ID in its
    /// scope: the payload it was admitted with, and its receipt.
    fn earlier_receipt(&self, envelope: &Envelope) -> Option<(String, String)> {
        let id = envelope.id.clone()?;
        self.admitted.get(&(self.scope(envelope), id)).cloned()
    }

    fn scope(&self, envelope: &Envelope) -> Option<String> {
        if self.has(Fault::OneScopeForEveryId) {
            None
        } else {
            envelope.scope.clone()
        }
    }

    /// Store `reply` as the receipt of the command being decided.
    pub(super) fn remember(&mut self, reply: &str) {
        let Some(envelope) = &self.envelope else {
            return;
        };
        let Some(id) = envelope.id.clone() else {
            return;
        };
        let key = (self.scope(envelope), id);
        let payload = envelope.payload.clone();
        self.admitted
            .entry(key)
            .or_insert_with(|| (payload, reply.to_owned()));
    }

    /// Only an admitted command has a receipt: planted bugs store an answer
    /// that wrote nothing.
    pub(super) fn remember_wrongly(&mut self, reply: &str) {
        let no_effect = reply == "no_effect";
        if (no_effect && self.has(Fault::NoEffectStoresReceipt))
            || (!no_effect && reply != "ok" && self.has(Fault::RefusalUsesUpId))
        {
            self.remember(reply);
        }
    }

    // ----- steps 1 to 3, where they do not depend on the command -----------

    /// Whether a command ID fits the schema.
    pub fn id_fits(&self, id: &str) -> bool {
        id.len() <= MAX_ID || self.has(Fault::LongIdAccepted)
    }

    /// Step 2: whether a change of mode or of the overrides fits the schema
    /// when it names no policy revision (step 6: "it must name one").
    pub fn policy_may_be_left_out(&self) -> bool {
        self.has(Fault::PolicyRevisionOptional)
    }

    /// Step 2: a message that does not fit the schema. Nothing else changes,
    /// the sender's connection included (section 3.7).
    pub fn invalid(&mut self, connection: Option<&str>) -> Effect {
        self.call(|m| {
            if m.has(Fault::InvalidClosesConnection)
                && let Some(name) = connection
            {
                m.access
                    .connections
                    .insert(name.to_owned(), Connection::Closed);
            }
            Some("invalid".to_owned())
        })
    }

    /// Whether the caller's role is checked before the schema: a planted
    /// bug.
    pub fn role_before_schema(&self) -> bool {
        self.has(Fault::RoleBeforeSchema)
    }

    /// The answer a planted bug gives a caller at step 3 instead of
    /// `forbidden`: the receipt of a command it may not send.
    pub fn receipt_before_role(&self) -> Option<Effect> {
        let envelope = self
            .envelope
            .as_ref()
            .filter(|_| self.has(Fault::DuplicateBeforeRole))?;
        self.earlier_receipt(envelope).map(|(_, reply)| Effect {
            reply: Some(reply),
            sent: Vec::new(),
        })
    }

    /// A message on a connection that did not authenticate. Whatever it
    /// says, the answer is the same.
    pub fn unauthenticated(&mut self) -> Effect {
        let known = self
            .envelope
            .as_ref()
            .is_some_and(|e| self.earlier_receipt(e).is_some());
        let told = known && self.has(Fault::UnauthenticatedLearnsId);
        self.call(|_| Some(if told { "duplicate" } else { "unauthenticated" }.to_owned()))
    }

    // ----- callers' credentials -------------------------------------------

    /// The owner adds a credential at the machine. A caller may have more
    /// than one, so that one can replace another.
    pub fn credential_add(&mut self, label: &str, caller: &Caller) -> Effect {
        self.call(|m| {
            m.access
                .credentials
                .insert(label.to_owned(), caller.clone());
            Some("ok".to_owned())
        })
    }

    /// Whether `credential` authenticates a connection as the provider
    /// `name`.
    pub(super) fn proves(&self, name: &str, credential: &str) -> bool {
        matches!(self.access.credentials.get(credential), Some(Caller::Provider(n)) if n == name)
    }

    /// Whether the credential is one the kernel accepts.
    pub fn knows_credential(&self, label: &str) -> bool {
        self.access.credentials.contains_key(label)
    }

    /// The owner removes a credential at the machine: it authenticates no
    /// later connection, and every connection made with it is closed.
    pub fn credential_remove(&mut self, label: &str) -> Effect {
        self.call(|m| {
            if !m.has(Fault::RemovedCredentialAccepted) {
                m.access.credentials.remove(label);
            }
            if m.has(Fault::RemovedCredentialKeepsConnections) {
                return Some("ok".to_owned());
            }
            let mut closed = Vec::new();
            for (name, connection) in &mut m.access.connections {
                if matches!(connection, Connection::Open(_, made_with) if made_with == label) {
                    *connection = Connection::Closed;
                    closed.push(name.clone());
                }
            }
            for name in closed {
                m.subscriptions_gone(&name);
            }
            if m.has(Fault::LoginEndDropsApprovals) {
                for op in 0..m.ops.len() {
                    if m.ops[op].state == OpState::Awaiting {
                        let call = m.ops[op].call.clone();
                        let pos = m.commit(vec![format!("op.denied {call} reason=approver")]);
                        m.set_state(op, OpState::Denied, pos);
                    }
                }
            }
            let providers: Vec<String> = m
                .providers
                .iter()
                .filter(|(_, p)| p.connected && p.credential == label)
                .map(|(name, _)| name.clone())
                .collect();
            for provider in providers {
                m.disconnect_inner(&provider);
            }
            Some("ok".to_owned())
        })
    }

    /// Step 1: a client connects and authenticates as exactly one caller.
    pub fn client_connect(&mut self, connection: &str, credential: &str) -> Effect {
        self.call(|m| {
            let caller = m.access.credentials.get(credential).cloned();
            let (state, reply) = match caller {
                Some(caller) => (Connection::Open(caller, credential.to_owned()), "ok"),
                None => (Connection::Unauthenticated, "unauthenticated"),
            };
            m.access.connections.insert(connection.to_owned(), state);
            Some(reply.to_owned())
        })
    }

    /// A client goes away. A grant is not a login (section 3.6): no session,
    /// turn or operation changes.
    pub fn client_disconnect(&mut self, connection: &str) -> Effect {
        self.call(|m| {
            m.access
                .connections
                .insert(connection.to_owned(), Connection::Closed);
            m.subscriptions_gone(connection);
            let alone = !m
                .access
                .connections
                .values()
                .any(|c| matches!(c, Connection::Open(_, _)));
            if alone && m.has(Fault::LastClientGoneCancelsTurn) {
                let live: Vec<String> = m.sessions.keys().cloned().collect();
                m.cancel_running(live);
            }
            if m.has(Fault::ClientGoneRevokes) {
                let live: Vec<String> = m.sessions.keys().cloned().collect();
                for s in live {
                    m.revoke_inner(&s, "owner");
                }
            }
            None
        })
    }

    /// Whom a command on this connection comes from; `None` if the scenario
    /// made no such connection.
    pub fn sender(&self, connection: &str) -> Option<Sender> {
        self.access.connections.get(connection).map(|c| match c {
            Connection::Open(caller, _) => Sender::Caller(caller.clone()),
            Connection::Unauthenticated => Sender::Unauthenticated,
            Connection::Closed => Sender::Closed,
        })
    }

    // ----- what the judge's client names ------------------------------------

    /// The session's policy revision.
    pub fn policy_revision(&self, s: &str) -> Option<u64> {
        self.session(s).map(|x| x.policy_revision)
    }

    /// The session's newest instance.
    pub fn newest_instance(&self, s: &str) -> Option<u32> {
        self.session(s).map(|x| x.instance)
    }

    /// The session an operation belongs to.
    pub fn op_session(&self, call: &str) -> Option<String> {
        self.find_op(call).map(|op| self.ops[op].session.clone())
    }
}
