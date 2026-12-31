//! The steps about the owner's model accounts: the calls a device makes, the
//! Mac's own commands, the scripted custodian, and what the judge sees of
//! them.

use mitzo_judge_runner::{AdapterError, Observation, Step};
use toml::{Table, Value};

use super::{ModelAdapter, bad, effect, flag, list, number, one, opt_number, strings, text};
use crate::model::{
    API_KEYS, AccountChange, Act, BadWrite, Caller, Effect, NewCredential, SUBSCRIPTIONS, Sender,
    Way,
};

/// Whether the action comes on a client's connection and is about the
/// accounts. None of these is a command.
pub(super) fn on_the_wire(action: &str) -> bool {
    matches!(
        action,
        "account.add_key" | "account.replace_key" | "account.remove_key" | "accounts.list"
    )
}

/// Whether the action is one of this file's.
pub(super) fn is_account_step(action: &str) -> bool {
    on_the_wire(action)
        || matches!(
            action,
            "account.enrol"
                | "account.replace"
                | "account.remove"
                | "custodian.status"
                | "custodian.fail_write"
        )
}

/// Refuses an input the action does not have: a misspelt one would make a
/// scenario test something else than it says.
fn only(step: &Step, inputs: &[&str]) -> Result<(), AdapterError> {
    match step.input.keys().find(|k| !inputs.contains(&k.as_str())) {
        Some(other) => Err(bad(step, &format!("it has no input '{other}'"))),
        None => Ok(()),
    }
}

/// A credential kind, of those the action may name.
fn kind(step: &Step, key: &str, allowed: &[&[&str]]) -> Result<Option<String>, AdapterError> {
    if !step.input.contains_key(key) {
        return Ok(None);
    }
    let name = text(step, key, None)?;
    if !allowed.iter().any(|kinds| kinds.contains(&name)) {
        return Err(bad(step, &format!("'{name}' is not a kind for '{key}'")));
    }
    Ok(Some(name.to_owned()))
}

impl ModelAdapter {
    /// One step about the accounts.
    pub(super) fn account_step(
        &mut self,
        step: &Step,
        sender: &Sender,
    ) -> Result<Observation, AdapterError> {
        match step.action.as_str() {
            "accounts.list" => return self.accounts_list(step, sender),
            "custodian.status" => {
                only(step, &["answers"])?;
                let answers = flag(step, "answers", true)?;
                return Ok(effect(self.model().custodian_status(answers)));
            }
            "custodian.fail_write" => {
                only(step, &["wrote", "says"])?;
                let how = match (text(step, "says", None)?, flag(step, "wrote", false)?) {
                    ("failed", false) => BadWrite::Failed,
                    ("nothing", wrote) => BadWrite::Unknown { wrote },
                    ("failed", true) => {
                        return Err(bad(step, "it says 'failed' only if it wrote nothing"));
                    }
                    _ => return Err(bad(step, "'says' is failed or nothing")),
                };
                return Ok(effect(self.model().custodian_fail_write(how)));
            }
            _ => {}
        }
        // The scenario's own mistakes come first, whatever the answer.
        let change = self.account_change(step)?;
        let at_issue = flag(step, "at_issue", false)?;
        let malformed = flag(step, "malformed", false)?;
        let who = match sender {
            Sender::Caller(who) => who.clone(),
            _ if at_issue => return Err(bad(step, "'at_issue' has no answer to refuse with")),
            _ => {
                let told = self.not_authenticated(sender);
                return Ok(effect(told.unwrap_or_default()));
            }
        };
        if at_issue {
            if malformed || who != Caller::Owner {
                return Err(bad(step, "'at_issue' has no answer to refuse with"));
            }
            self.claim_credential(step, &change)?;
            return Ok(effect(self.model().account_at_issue(change)));
        }
        self.claim_credential(step, &change)?;
        let told: Effect = match change.way {
            Way::Mac => self.model().account_command(&change),
            Way::Client if malformed => self.model().invalid(None),
            Way::Client => self.model().account_call(&who, &change),
        };
        Ok(effect(told))
    }

    /// The judge's label for the credential a step makes is that step's: only
    /// the same step sent again has it too. A malformed step takes none.
    fn claim_credential(
        &mut self,
        step: &Step,
        change: &AccountChange,
    ) -> Result<(), AdapterError> {
        let Some(new) = &change.new else {
            return Ok(());
        };
        let sent = format!("{} {:?}", step.action, step.input);
        let first = self.made.entry(new.makes.clone()).or_insert(sent.clone());
        if *first == sent {
            return Ok(());
        }
        Err(bad(
            step,
            &format!("credential label '{}' is already in use", new.makes),
        ))
    }

    /// The change a call or a command asks for.
    fn account_change(&mut self, step: &Step) -> Result<AccountChange, AdapterError> {
        const WIRE: &[&str] = &["caller", "connection", "malformed"];
        const NEW: &[&str] = &["makes", "value", "looks_like", "models"];
        let (act, way) = match step.action.as_str() {
            "account.add_key" => (Act::Add, Way::Client),
            "account.replace_key" => (Act::Replace, Way::Client),
            "account.remove_key" => (Act::Remove, Way::Client),
            "account.enrol" => (Act::Add, Way::Mac),
            "account.replace" => (Act::Replace, Way::Mac),
            _ => (Act::Remove, Way::Mac),
        };
        let own: &[&str] = match (act, way) {
            (Act::Add, Way::Mac) => &["label", "kind", "expires", "without_id"],
            (Act::Add, Way::Client) => &["label", "kind"],
            (Act::Replace, Way::Mac) => &["label", "credential", "at_issue", "expires"],
            _ => &["label", "credential", "at_issue"],
        };
        let mut inputs = own.to_vec();
        if way == Way::Client {
            inputs.extend(WIRE);
        }
        if act != Act::Remove {
            inputs.extend(NEW);
        }
        only(step, &inputs)?;
        let label = text(step, "label", Some("main"))?.to_owned();
        let names = match act {
            Act::Add => None,
            _ => match text(step, "credential", None)? {
                "none" => None,
                name if self.model().knows_account_credential(name) => Some(name.to_owned()),
                name => {
                    return Err(bad(step, &format!("no credential was made as '{name}'")));
                }
            },
        };
        let new = match act {
            Act::Remove => None,
            _ => Some(self.new_credential(step)?),
        };
        let kinds: &[&[&str]] = match way {
            Way::Mac => &[API_KEYS, SUBSCRIPTIONS],
            Way::Client => &[API_KEYS],
        };
        let kind = kind(step, "kind", kinds)?.unwrap_or_else(|| API_KEYS[0].to_owned());
        // A device can't name an expiry, and is refused a subscription.
        let made = match (act, way) {
            (Act::Add, _) => Some(kind.clone()),
            (Act::Replace, Way::Mac) => self.model().named_kind(&label, names.as_deref()),
            _ => None,
        };
        if let Some(made) = made {
            let expires = new.as_ref().is_some_and(|new| new.expires.is_some());
            if SUBSCRIPTIONS.contains(&made.as_str()) != expires {
                return Err(bad(step, "a subscription has an expiry, and a key none"));
            }
        }
        Ok(AccountChange {
            act,
            label,
            kind,
            names,
            new,
            way,
        })
    }

    /// The credential the step puts in the store.
    fn new_credential(&self, step: &Step) -> Result<NewCredential, AdapterError> {
        let makes = text(step, "makes", None)?.to_owned();
        if makes == "none" {
            return Err(bad(step, "'none' names a credential without an ID"));
        }
        Ok(NewCredential {
            value: text(step, "value", Some(&makes))?.to_owned(),
            looks_like: kind(step, "looks_like", &[API_KEYS, SUBSCRIPTIONS])?,
            models: list(step, "models")?,
            expires: match step.input.get("expires") {
                None => None,
                Some(_) => Some(number(step, "expires")?),
            },
            without_id: flag(step, "without_id", false)?,
            makes,
        })
    }

    /// `accounts.list`: the accounts read of section 3.12.
    fn accounts_list(&mut self, step: &Step, sender: &Sender) -> Result<Observation, AdapterError> {
        only(step, &["caller", "connection"])?;
        let Sender::Caller(who) = sender else {
            let told = self.not_authenticated(sender);
            return Ok(effect(told.unwrap_or_default()));
        };
        Ok(match self.model().accounts_read(who) {
            Err(code) => one("reply", Value::String(code)),
            Ok((accounts, refreshed)) => {
                let mut table = Table::new();
                table.insert("accounts".to_owned(), strings(accounts));
                table.insert("refreshed".to_owned(), Value::Boolean(refreshed));
                Value::Table(table)
            }
        })
    }

    /// `observe.relay`: the value the relay of one launch was given.
    pub(super) fn relay_value(
        &mut self,
        step: &Step,
        s: &str,
    ) -> Result<Observation, AdapterError> {
        only(step, &["session", "instance"])?;
        let instance = opt_number(step, "instance")?;
        let value = self
            .model()
            .relay_value(s, instance)
            .unwrap_or_else(|| "none".to_owned());
        Ok(one("value", Value::String(value)))
    }
}
