//! Between the client wire's commands and the kernel's.
//!
//! The wire's identifiers have the forms `common.schema.json` states; the
//! kernel's are numbers and structs. The conversion is one to one, so a
//! retry of the same wire command is the same kernel command, and the
//! kernel's once-only rule (section 3.6, steps 4 and 5) holds across it.

use std::collections::BTreeSet;

use mitzo_client_transport::ids as w;
use mitzo_client_transport::wire::{
    self, Admitted, CallerName, CommandParams, CommandRefusal, CommandRefusalCode, CommandResult,
    Receipt,
};
use mitzo_kernel::admission::{Answer, Caller, Command as K, CommandEnvelope, Refusal};
use mitzo_kernel::ids::{
    CommandId, Generation, InstanceNo, OwnerId, ProviderName, SessionId, SessionRevision, ToolName,
    TurnId,
};
use mitzo_kernel::op::{ApprovalId, OpId};
use mitzo_kernel::record::{self as krec, Digest, SessionConfig};
use mitzo_kernel::serve::ServeEntry;

/// The kernel's caller for an authenticated wire caller.
pub fn caller(c: &CallerName) -> Caller {
    match c {
        CallerName::Owner => Caller::Owner,
        CallerName::Service(n) => Caller::Service(ProviderName::new(n.as_str())),
        CallerName::Provider(n) => Caller::Provider(ProviderName::new(n.as_str())),
    }
}

fn session(s: w::SessionId) -> SessionId {
    SessionId(s.0)
}

fn op(o: w::OpId) -> OpId {
    OpId {
        generation: o.generation,
        n: o.n,
    }
}

fn mode(m: wire::Mode) -> krec::Mode {
    match m {
        wire::Mode::Ask => krec::Mode::Ask,
        wire::Mode::Agent => krec::Mode::Agent,
        wire::Mode::Auto => krec::Mode::Auto,
    }
}

fn start(s: wire::StartKind) -> krec::StartKind {
    match s {
        wire::StartKind::Resume => krec::StartKind::Resume,
        wire::StartKind::Fresh => krec::StartKind::Fresh,
    }
}

fn tools(t: Vec<String>) -> BTreeSet<ToolName> {
    t.into_iter().map(ToolName::new).collect()
}

/// The kernel's command for a wire command.
pub fn command(c: wire::Command) -> K {
    use wire::Command as C;
    let rev = SessionRevision;
    match c {
        // Revision 21 (section 3.5): the owner's grants on the open, passed
        // as given; the kernel checks the role, the names and the limit.
        C::SessionOpen {
            config,
            opened_for,
            serves,
        } => K::SessionOpen {
            serves: serves
                .into_iter()
                .map(|e| ServeEntry {
                    name: ProviderName::new(e.name.as_str()),
                    deliver: e.deliver,
                    restart: e.restart,
                })
                .collect(),
            config: SessionConfig {
                harness: config.harness,
                account: config.account,
                model: config.model,
                instructions: Digest(config.instructions.0),
                mode: mode(config.mode),
                overrides: tools(config.overrides.unwrap_or_default()),
                budget: config.budget,
                grant_expiry: config.grant_expiry,
                write_roots: config.write_roots.unwrap_or_default().into_iter().collect(),
            },
            opened_for: opened_for.map(op),
        },
        C::Serve {
            session: s,
            name,
            deliver,
            restart,
        } => K::Serve {
            session: session(s),
            name: ProviderName::new(name.as_str()),
            deliver,
            restart,
        },
        C::SetMode {
            session: s,
            expect,
            mode: m,
        } => K::SetMode {
            session: session(s),
            expect: rev(expect),
            mode: mode(m),
        },
        C::SetOverrides {
            session: s,
            expect,
            tools: t,
        } => K::SetOverrides {
            session: session(s),
            expect: rev(expect),
            tools: tools(t),
        },
        C::Close { session: s, expect } => K::Close {
            session: session(s),
            expect: rev(expect),
        },
        C::Revoke { session: s, expect } => K::Revoke {
            session: session(s),
            expect: rev(expect),
        },
        C::Restart {
            session: s,
            expect,
            instance,
            start: st,
            seed,
            account,
        } => K::Restart {
            session: session(s),
            expect: expect.map(rev),
            instance: instance.map(|i| InstanceNo(u64::from(i))),
            start: st.map(start),
            seed,
            account,
        },
        C::RetryContainment { session: s, expect } => K::RetryContainment {
            session: session(s),
            expect: rev(expect),
        },
        C::Abandon { session: s, expect } => K::Abandon {
            session: session(s),
            expect: rev(expect),
        },
        C::SetDailyCap { value } => K::SetDailyCap { value },
        C::SetSessionBudget {
            session: s,
            expect,
            value,
        } => K::SetSessionBudget {
            session: session(s),
            expect: rev(expect),
            value,
        },
        C::SubmitTurn {
            session: s,
            expect,
            prompt,
            start: st,
            seed,
            operation,
        } => K::SubmitTurn {
            session: session(s),
            expect: rev(expect),
            prompt,
            start: st.map(start),
            seed,
            operation: operation.map(op),
            // Revision 21 (section 3.6, step 6): the optional policy
            // revision. The client wire does not carry it yet (a change
            // to `schemas/`, the client-wire builder's), so a command from
            // the wire names none.
            expect_policy: None,
        },
        C::SteerTurn {
            session: s,
            turn,
            instance,
            text,
            operation,
        } => K::SteerTurn {
            session: session(s),
            turn: TurnId(turn.0),
            instance: InstanceNo(u64::from(instance)),
            text,
            operation: operation.map(op),
            // As for a submit: the wire does not carry it yet.
            expect_policy: None,
        },
        C::CancelTurn { session: s, turn } => K::CancelTurn {
            session: session(s),
            turn: TurnId(turn.0),
        },
        C::Approve {
            session: s,
            op: o,
            approval,
        } => K::Approve {
            session: session(s),
            op: op(o),
            approval: ApprovalId(approval.0),
        },
        C::Reject {
            session: s,
            op: o,
            approval,
        } => K::Reject {
            session: session(s),
            op: op(o),
            approval: ApprovalId(approval.0),
        },
        C::Acknowledge { session: s, op: o } => K::Acknowledge {
            session: session(s),
            op: op(o),
        },
    }
}

/// The bytes `Kernel::command` reads, for a wire command.
pub fn envelope(p: CommandParams) -> Vec<u8> {
    let env = CommandEnvelope {
        id: CommandId::new(p.id.as_str()),
        owner: OwnerId::new(p.owner.as_str()),
        generation: Generation(p.generation),
        command: command(p.command),
    };
    serde_json::to_vec(&env).unwrap_or_else(|e| unreachable!("a command envelope encodes: {e}"))
}

fn receipt(r: krec::Receipt) -> Result<Receipt, CommandRefusal> {
    let command = r.command.0.parse().map_err(|_| CommandRefusal {
        code: CommandRefusalCode::Invalid,
        detail: Some("the receipt's command ID is not a wire identifier".into()),
    })?;
    Ok(Receipt {
        command,
        step: r.at.0,
        admitted: match r.admitted {
            krec::Admitted::Opened { session: s } => Admitted::Opened {
                session: w::SessionId(s.0),
            },
            krec::Admitted::Applied => Admitted::Applied,
        },
    })
}

/// The wire's answer for the kernel's.
pub fn answer(a: Result<Answer, Refusal>) -> Result<CommandResult, CommandRefusal> {
    match a {
        Ok(Answer::Admitted(r)) => Ok(CommandResult::Admitted {
            receipt: receipt(r)?,
        }),
        Ok(Answer::Duplicate(r)) => Ok(CommandResult::Duplicate {
            receipt: receipt(r)?,
        }),
        Ok(Answer::NoEffect) => Ok(CommandResult::NoEffect),
        Err(r) => Err(refusal(r)),
    }
}

/// The wire's refusal for the kernel's. The code is the kernel's own
/// encoding; `unauthenticated` cannot reach here, because the transport
/// passes only authenticated callers, and is reported as `forbidden`.
pub fn refusal(r: Refusal) -> CommandRefusal {
    if r == Refusal::Unauthenticated {
        return CommandRefusal {
            code: CommandRefusalCode::Forbidden,
            detail: Some("the kernel saw no authenticated caller".into()),
        };
    }
    let code = serde_json::to_value(r)
        .and_then(serde_json::from_value::<CommandRefusalCode>)
        .unwrap_or_else(|e| unreachable!("every kernel refusal is a wire code: {e}"));
    CommandRefusal::new(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kernel_refusal_has_its_wire_code() {
        use Refusal::*;
        for r in [
            Invalid,
            Forbidden,
            Mismatch,
            Stale,
            Busy,
            Unavailable,
            Closed,
            NoRunningTurn,
            SteerPending,
            NotUnavailable,
            OutcomeUnknown,
            Unsupported,
            SelfTest,
            HarnessNotAdmitted,
            AccountMissing,
            AccountExpired,
            AccountKindNotAllowed,
            ModelNotAllowed,
            Markers,
            NotApproved,
            Revoked,
            Limit,
            Budget,
            Reservation,
            Capacity,
            IdentifierUnavailable,
            StorageFailed,
        ] {
            let wire = refusal(r);
            assert_eq!(
                serde_json::to_value(wire.code).unwrap(),
                serde_json::to_value(r).unwrap()
            );
        }
        assert_eq!(refusal(Unauthenticated).code, CommandRefusalCode::Forbidden);
    }

    #[test]
    fn identifiers_convert_one_to_one() {
        let c = wire::Command::Approve {
            session: w::SessionId(7),
            op: w::OpId {
                generation: 1,
                n: 42,
            },
            approval: w::ApprovalId(3),
        };
        let k = serde_json::to_value(command(c)).unwrap();
        assert_eq!(k["session"], 7);
        assert_eq!(k["approval"], 3);
        let back: OpId = serde_json::from_value(k["op"].clone()).unwrap();
        assert_eq!(back.to_string(), "g1.42");
    }
}
