//! The owner's agent profiles (application spec, slice 49): what an agent is
//! told, and what a new chat with it starts with.
//!
//! - **Only a signed-in device of the owner's saves or retires one.** The
//!   services process, which handles what agents send, has no right on the
//!   gateway's schema and no route here.
//! - **Every save is a new revision, and no revision ever changes.** A save
//!   names the revision it was edited from. If another device saved meanwhile
//!   it is refused, and nothing is written. The same request again gives the
//!   same revision.
//! - **A profile is never removed.** Retiring hides it from a new chat's
//!   choices, and it can be brought back. The chats that used it can still
//!   read what they were opened with.
//! - **Each chat setting is optional.** One that is left out is the default.
//!   A setting only fills in a new chat's settings, where the owner sees it
//!   and can change it. The kernel decides whether a chat may open with it.
//! - **An account or a model that cannot be used is refused, never replaced.**
//!   That is checked when a save sets or changes them, and not when it leaves
//!   them as they were: an account that has gone must not keep the owner from
//!   editing a text. A level and the allowed tools are checked in form only,
//!   because the kernel's reads do not list them.
//! - **An imported profile brings no permission.** A save marked `imported`
//!   is refused if it sets a permission mode or an allowed tool.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Response;
use mitzo_client_transport::state::{
    AccountStateName, AccountsListResult, ManifestsListResult, NoParams, method,
};
use mitzo_client_transport::wire::{LABEL_MAX, Mode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_postgres::error::SqlState;

use crate::http::{
    App, json_body, json_response, refusal, same_origin, signed_in, state_answer, status_for,
};
use crate::kernel::{GatewayCode, code_str};
use crate::pg::Lazy;
use crate::working_copies::valid_request;

/// The longest profile ID, in characters. Today's app allows the same, so a
/// profile brought across keeps its ID.
const ID_MAX: usize = 128;
/// The longest name, and the longest descriptor, in characters.
const NAME_MAX: usize = 80;
/// The longest description, in characters.
const DESCRIPTION_MAX: usize = 500;
/// The longest role, in characters.
const ROLE_MAX: usize = 64;
/// The most characters all of a profile's texts may have together.
const TEXTS_MAX: usize = 20_000;
/// The largest budget: the largest whole number a browser reads exactly.
const BUDGET_MAX: u64 = (1 << 53) - 1;

/// What a new chat with the profile starts with. Each one left out is the
/// default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// The model account, by its label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The agent software. Only with an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    /// The model. Only with an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The thinking level. Only with a model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// The permission mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
    /// The budget, in model requests.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<u64>,
    /// A configured repository's name, or empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// The Mitzo tools it may use without asking.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed: Option<Vec<String>>,
}

/// What a profile says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    /// Its name.
    pub name: String,
    /// What tells it from others of that name.
    pub descriptor: String,
    /// What it is for. May be empty.
    pub description: String,
    /// One lower-case word, such as `reviewer`.
    pub role: String,
    /// What the agent is told to do.
    pub instructions: String,
    /// The output it is asked for.
    pub expected_output: String,
    /// What the output must meet.
    pub success_criteria: Vec<String>,
    /// What a new chat with it starts with.
    pub settings: Settings,
}

/// Whether `s` has 1 to `max` characters and no blank ends.
fn is_text(s: &str, max: usize) -> bool {
    !s.is_empty() && s.trim() == s && s.chars().count() <= max
}

/// Whether `s` can be a label of the kernel's: an account, a model, a tool.
fn is_label(s: &str) -> bool {
    is_text(s, LABEL_MAX) && !s.chars().any(char::is_control)
}

fn is_role(s: &str) -> bool {
    s.len() <= ROLE_MAX
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

impl Settings {
    /// The first field that cannot be as it is.
    fn wrong(&self) -> Option<&'static str> {
        let label = |s: &Option<String>| s.as_deref().is_none_or(is_label);
        // Set only if `needs` is.
        let with = |s: &Option<String>, needs: &Option<String>| s.is_none() || needs.is_some();
        let harness = label(&self.harness) && with(&self.harness, &self.account);
        let model = label(&self.model) && with(&self.model, &self.account);
        let level = label(&self.level) && with(&self.level, &self.model);
        let budget = self.budget.is_none_or(|b| (1..=BUDGET_MAX).contains(&b));
        let repository = self.repository.as_deref();
        let repository = repository.is_none_or(|r| r.is_empty() || is_label(r));
        let tools = self.allowed.as_deref().unwrap_or_default();
        let twice = |(at, tool): (usize, &String)| tools[..at].contains(tool);
        let allowed = tools.iter().all(|t| is_label(t)) && !tools.iter().enumerate().any(twice);
        [
            ("account", label(&self.account)),
            ("harness", harness),
            ("model", model),
            ("level", level),
            ("budget", budget),
            ("repository", repository),
            ("allowed", allowed),
        ]
        .into_iter()
        .find_map(|(field, right)| (!right).then_some(field))
    }
}

impl Definition {
    /// The first field that cannot be as it is.
    fn wrong(&self) -> Option<&'static str> {
        let length = |s: &String| s.chars().count();
        let criteria = &self.success_criteria;
        let all: usize = [
            &self.name,
            &self.descriptor,
            &self.description,
            &self.role,
            &self.instructions,
            &self.expected_output,
        ]
        .into_iter()
        .chain(criteria)
        .map(length)
        .sum();
        let criteria = !criteria.is_empty() && criteria.iter().all(|c| is_text(c, TEXTS_MAX));
        [
            ("name", is_text(&self.name, NAME_MAX)),
            ("descriptor", is_text(&self.descriptor, NAME_MAX)),
            ("description", length(&self.description) <= DESCRIPTION_MAX),
            ("role", is_role(&self.role)),
            ("instructions", is_text(&self.instructions, TEXTS_MAX)),
            ("expected_output", is_text(&self.expected_output, TEXTS_MAX)),
            ("success_criteria", criteria),
            ("texts", all <= TEXTS_MAX),
        ]
        .into_iter()
        .find_map(|(field, right)| (!right).then_some(field))
        .or_else(|| self.settings.wrong())
    }
}

/// One save of a profile, as a device reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Revision {
    /// Its number, from 1.
    pub revision: i64,
    /// When, in milliseconds since the Unix epoch.
    pub saved_at: i64,
    /// The device it was saved on, by the owner's name for it.
    pub device: String,
    /// What it says ([`Definition`]), as JSON: a row may have a setting that
    /// this build does not know.
    pub definition: Value,
    /// Whether it came from an exported text.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub imported: bool,
    /// The request that saved it.
    #[serde(skip)]
    request: String,
}

/// One profile, as a device reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Profile {
    /// Its ID, which never changes.
    pub id: String,
    /// Whether it is left out of a new chat's choices.
    pub retired: bool,
    /// Every revision, the newest first. Never empty.
    pub revisions: Vec<Revision>,
}

/// What a device asks to save.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Save {
    /// The profile. The device makes a new one's ID.
    pub id: String,
    /// The revision it was edited from; 0 for a new profile.
    pub from: i64,
    /// The device's ID for this save: the same again after a lost answer
    /// makes no second revision.
    pub request: String,
    /// What the profile is to say.
    pub definition: Definition,
    /// Whether it comes from an exported text. Only a new profile does.
    #[serde(default)]
    pub imported: bool,
}

impl Save {
    /// The first field that cannot be as it is.
    fn wrong(&self) -> Option<&'static str> {
        let settings = &self.definition.settings;
        if !is_text(&self.id, ID_MAX) || self.id.chars().any(char::is_control) {
            Some("id")
        } else if !valid_request(&self.request) {
            Some("request")
        } else if !(0..i64::MAX).contains(&self.from) || (self.imported && self.from != 0) {
            Some("from")
        } else if self.imported && settings.mode.is_some() {
            Some("mode")
        } else if self.imported && settings.allowed.is_some() {
            Some("allowed")
        } else {
            self.definition.wrong()
        }
    }
}

/// How a save stands against the profile as it is now.
enum Standing<'a> {
    /// It was made before: this is its answer again.
    Made,
    /// It can be made, from this definition if the profile is not new.
    Open(Option<&'a Value>),
    /// It cannot.
    Refused(GatewayCode),
}

fn standing<'a>(now: Option<&'a Profile>, save: &Save) -> Standing<'a> {
    let revisions = now.map(|p| p.revisions.as_slice()).unwrap_or_default();
    if let Some(made) = revisions.iter().find(|r| r.request == save.request) {
        let same = made.revision == save.from + 1
            && made.imported == save.imported
            && made.definition == json!(save.definition);
        return if same {
            Standing::Made
        } else {
            Standing::Refused(GatewayCode::IdReused)
        };
    }
    match (revisions.first(), save.from) {
        (None, 0) => Standing::Open(None),
        (None, _) => Standing::Refused(GatewayCode::UnknownProfile),
        (Some(_), 0) => Standing::Refused(GatewayCode::ProfileExists),
        (Some(newest), from) if newest.revision == from => Standing::Open(Some(&newest.definition)),
        (Some(_), _) => Standing::Refused(GatewayCode::ProfileChanged),
    }
}

/// Where the profiles are kept. An error is for the operator.
#[derive(Debug)]
pub enum Profiles {
    /// `gateway.agent_profiles` and `gateway.agent_profile_revisions`.
    Postgres(Arc<Lazy>),
    /// In memory, for tests; every call fails while the flag is set.
    Memory(Mutex<Vec<Profile>>, AtomicBool),
}

impl Profiles {
    /// An in-memory store, empty.
    pub fn memory() -> Self {
        Self::Memory(Mutex::default(), AtomicBool::new(false))
    }

    /// An in-memory store's calls fail from now on, or work again. For
    /// tests; a PostgreSQL store is unchanged.
    pub fn set_unavailable(&self, unavailable: bool) {
        if let Self::Memory(_, flag) = self {
            flag.store(unavailable, Ordering::SeqCst);
        }
    }

    fn kept<'a>(
        kept: &'a Mutex<Vec<Profile>>,
        unavailable: &AtomicBool,
    ) -> Result<MutexGuard<'a, Vec<Profile>>, String> {
        if unavailable.load(Ordering::SeqCst) {
            return Err("profiles: unavailable (test)".into());
        }
        Ok(kept.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Every profile, the oldest first, or only the one with `id`.
    async fn read(&self, id: Option<&str>) -> Result<Vec<Profile>, String> {
        let connection = match self {
            Self::Postgres(c) => c,
            Self::Memory(kept, unavailable) => {
                let kept = Self::kept(kept, unavailable)?;
                let wanted = |p: &&Profile| id.is_none_or(|id| p.id == id);
                return Ok(kept.iter().filter(wanted).cloned().collect());
            }
        };
        let rows = connection
            .client()
            .await?
            .query(
                "SELECT p.id, p.retired_at IS NOT NULL, r.revision, \
                        (extract(epoch FROM r.saved_at) * 1000)::bigint, \
                        r.device, r.definition, r.imported, r.request \
                 FROM gateway.agent_profiles p \
                 JOIN gateway.agent_profile_revisions r ON r.profile = p.id \
                 WHERE $1::text IS NULL OR p.id = $1 \
                 ORDER BY p.created_at, p.id, r.revision DESC",
                &[&id],
            )
            .await
            .map_err(|e| format!("read the profiles: {e}"))?;
        let mut all: Vec<Profile> = Vec::new();
        for row in rows {
            let id: String = row.get(0);
            let revision = Revision {
                revision: row.get(2),
                saved_at: row.get(3),
                device: row.get(4),
                definition: serde_json::from_str(row.get(5))
                    .map_err(|e| format!("read profile {id:?}: {e}"))?,
                imported: row.get(6),
                request: row.get(7),
            };
            match all.last_mut() {
                Some(p) if p.id == id => p.revisions.push(revision),
                _ => all.push(Profile {
                    id,
                    retired: row.get(1),
                    revisions: vec![revision],
                }),
            }
        }
        Ok(all)
    }

    /// The profile with `id`.
    async fn one(&self, id: &str) -> Result<Option<Profile>, String> {
        Ok(self.read(Some(id)).await?.pop())
    }

    /// Adds the revision `save` makes, in one statement. False, with nothing
    /// written, if the newest revision is not the one it was edited from or
    /// its request has saved something already.
    async fn add(&self, save: &Save, device: &str) -> Result<bool, String> {
        let connection = match self {
            Self::Postgres(c) => c,
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                let used = |r: &Revision| r.request == save.request;
                if kept.iter().any(|p| p.revisions.iter().any(used)) {
                    return Ok(false);
                }
                let at = kept.iter().position(|p| p.id == save.id);
                if at.map_or(0, |at| kept[at].revisions[0].revision) != save.from {
                    return Ok(false);
                }
                let revision = Revision {
                    revision: save.from + 1,
                    saved_at: now_ms(),
                    device: device.to_owned(),
                    definition: json!(save.definition),
                    imported: save.imported,
                    request: save.request.clone(),
                };
                match at {
                    Some(at) => kept[at].revisions.insert(0, revision),
                    None => kept.push(Profile {
                        id: save.id.clone(),
                        retired: false,
                        revisions: vec![revision],
                    }),
                }
                return Ok(true);
            }
        };
        // Of two saves from one revision, the primary key lets one in.
        let sql = if save.from == 0 {
            "WITH made AS (INSERT INTO gateway.agent_profiles (id) VALUES ($1) \
                           ON CONFLICT DO NOTHING RETURNING id) \
             INSERT INTO gateway.agent_profile_revisions \
             (profile, revision, definition, imported, request, device) \
             SELECT id, $2::bigint + 1, $3::text, $4::boolean, $5::text, $6::text FROM made"
        } else {
            "INSERT INTO gateway.agent_profile_revisions \
             (profile, revision, definition, imported, request, device) \
             SELECT $1::text, $2::bigint + 1, $3::text, $4::boolean, $5::text, $6::text \
             WHERE $2 = (SELECT max(revision) FROM gateway.agent_profile_revisions \
                         WHERE profile = $1)"
        };
        let definition = json!(save.definition).to_string();
        let added = connection
            .client()
            .await?
            .execute(
                sql,
                &[
                    &save.id,
                    &save.from,
                    &definition,
                    &save.imported,
                    &save.request,
                    &device,
                ],
            )
            .await;
        match added {
            Ok(n) => Ok(n == 1),
            Err(e) if e.code() == Some(&SqlState::UNIQUE_VIOLATION) => Ok(false),
            Err(e) => Err(format!("save a profile: {e}")),
        }
    }

    /// Retires the profile, or brings it back. Asking again changes nothing,
    /// and so does an ID that no profile has.
    async fn retire(&self, id: &str, retired: bool) -> Result<(), String> {
        match self {
            Self::Postgres(connection) => {
                connection
                    .client()
                    .await?
                    .execute(
                        "UPDATE gateway.agent_profiles SET retired_at = \
                         CASE WHEN $2 THEN coalesce(retired_at, now()) END WHERE id = $1",
                        &[&id, &retired],
                    )
                    .await
                    .map_err(|e| format!("retire a profile: {e}"))?;
            }
            Self::Memory(kept, unavailable) => {
                let mut kept = Self::kept(kept, unavailable)?;
                if let Some(p) = kept.iter_mut().find(|p| p.id == id) {
                    p.retired = retired;
                }
            }
        }
        Ok(())
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn store_failed(app: &App, stage: &'static str, e: String) -> Response {
    app.report(stage, "store_unavailable", e);
    refusal(GatewayCode::StoreUnavailable)
}

/// `invalid_profile`, with the field that cannot be as it is; `texts` stands
/// for all of them together.
fn invalid(field: &str) -> Response {
    let code = GatewayCode::InvalidProfile;
    let body = json!({"gateway": {"code": code_str(code), "why": field}});
    json_response(status_for(code), body)
}

/// Whether a chat could be opened with what `settings` names. Only what
/// differs from `base`, the definition it was edited from, is checked.
async fn usable(app: &Arc<App>, settings: &Settings, base: Option<&Value>) -> Result<(), Response> {
    let same = |field: &str, now: &Option<String>| {
        base.and_then(|d| d["settings"][field].as_str()) == now.as_deref()
    };

    if let Some(name) = settings.repository.as_deref().filter(|r| !r.is_empty())
        && !same("repository", &settings.repository)
    {
        let copies = app.working_copies.as_ref();
        if !copies.is_some_and(|c| c.names().any(|n| n == name)) {
            return Err(refusal(GatewayCode::UnknownRepository));
        }
    }

    let Some(label) = &settings.account else {
        return Ok(());
    };
    if same("account", &settings.account)
        && same("harness", &settings.harness)
        && same("model", &settings.model)
    {
        return Ok(());
    }
    let known: AccountsListResult = state_answer(app, method::ACCOUNTS_LIST, NoParams {}).await?;
    let account = known
        .accounts
        .iter()
        .find(|a| a.label == *label && a.state != AccountStateName::NotEnrolled);
    let Some(account) = account else {
        return Err(refusal(GatewayCode::UnknownAccount));
    };
    if settings.harness.is_none() && settings.model.is_none() {
        return Ok(());
    }
    let known: ManifestsListResult = state_answer(app, method::MANIFESTS_LIST, NoParams {}).await?;
    let offered = known.manifests.iter().any(|m| {
        let harness = settings.harness.as_ref().is_none_or(|h| m.harness == *h);
        let models = m.accounts.get(&account.kind);
        harness
            && models.is_some_and(|all| settings.model.as_ref().is_none_or(|one| all.contains(one)))
    });
    if offered {
        Ok(())
    } else {
        Err(refusal(GatewayCode::UnknownModel))
    }
}

/// `GET /api/profiles`: every profile with its revisions.
pub(crate) async fn list(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    match app.profiles.read(None).await {
        Ok(all) => json_response(StatusCode::OK, json!({ "profiles": all })),
        Err(e) => store_failed(&app, "profiles_list", e),
    }
}

/// `POST /api/profiles/save`: a new profile, or the next revision of one.
pub(crate) async fn save(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    let login = match signed_in(&app, &headers).await {
        Ok(l) => l,
        Err(r) => return r,
    };
    let Some(save) = json_body::<Save>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    if let Some(field) = save.wrong() {
        return invalid(field);
    }
    let failed = |e| store_failed(&app, "profile_save", e);
    let now = match app.profiles.one(&save.id).await {
        Ok(p) => p,
        Err(e) => return failed(e),
    };
    match standing(now.as_ref(), &save) {
        Standing::Made => return json_response(StatusCode::OK, json!({ "profile": now })),
        Standing::Refused(code) => return refusal(code),
        Standing::Open(base) => {
            if let Err(r) = usable(&app, &save.definition.settings, base).await {
                return r;
            }
        }
    }
    let added = match app.profiles.add(&save, &login.device).await {
        Ok(added) => added,
        Err(e) => return failed(e),
    };
    let now = match app.profiles.one(&save.id).await {
        Ok(p) => p,
        Err(e) => return failed(e),
    };
    match standing(now.as_ref(), &save) {
        // Added now, or by the same request on its way twice.
        Standing::Made => json_response(StatusCode::OK, json!({ "profile": now })),
        // Another device was first.
        Standing::Refused(code) => refusal(code),
        // Its request has saved another profile.
        Standing::Open(_) if !added => refusal(GatewayCode::IdReused),
        Standing::Open(_) => failed(format!("{:?} was saved and is not there", save.id)),
    }
}

/// What a device asks of `POST /api/profiles/retire`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retire {
    id: String,
    retired: bool,
}

/// `POST /api/profiles/retire`: retires a profile, or brings it back.
pub(crate) async fn retire(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(r) = same_origin(&headers, &uri) {
        return r;
    }
    if let Err(r) = signed_in(&app, &headers).await {
        return r;
    }
    let Some(ask) = json_body::<Retire>(&headers, &body) else {
        return refusal(GatewayCode::BadRequest);
    };
    let now = match app.profiles.retire(&ask.id, ask.retired).await {
        Ok(()) => app.profiles.one(&ask.id).await,
        Err(e) => Err(e),
    };
    match now {
        Ok(Some(p)) => json_response(StatusCode::OK, json!({ "profile": p })),
        Ok(None) => refusal(GatewayCode::UnknownProfile),
        Err(e) => store_failed(&app, "profile_retire", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_save(id: &str, from: i64, request: &str, name: &str) -> Save {
        let save = json!({
            "id": id,
            "from": from,
            "request": request,
            "definition": {
                "name": name,
                "descriptor": "Turns an idea into steps",
                "description": "",
                "role": "planner",
                "instructions": "Give one plan.",
                "expected_output": "A short plan.",
                "success_criteria": ["The first step fits in one day"],
                "settings": {"budget": 300},
            },
        });
        serde_json::from_value(save).unwrap()
    }

    /// Shared by the memory store's test and the PostgreSQL one.
    async fn a_revision_is_added_once_and_stays(store: Profiles) {
        let first = a_save("planner", 0, "r-1", "Planner");
        assert!(store.add(&first, "phone").await.unwrap());
        // Neither the same request, nor another for the same new profile,
        // nor the first one's request for another profile adds anything.
        for again in [
            first.clone(),
            a_save("planner", 0, "r-2", "Planner"),
            a_save("other", 0, "r-1", "Other"),
        ] {
            assert!(!store.add(&again, "laptop").await.unwrap(), "{again:?}");
        }
        let all = store.read(None).await.unwrap();
        assert_eq!(all.len(), 1, "{all:?}");
        let r1 = all[0].revisions[0].clone();
        assert!((now_ms() - r1.saved_at).abs() < 60_000);
        let expected = Profile {
            id: "planner".into(),
            retired: false,
            revisions: vec![Revision {
                revision: 1,
                saved_at: r1.saved_at,
                device: "phone".into(),
                definition: json!(first.definition),
                imported: false,
                request: "r-1".into(),
            }],
        };
        assert_eq!(all[0], expected);
        // The refused one left no profile behind without a revision.
        let other = a_save("other", 0, "r-7", "Other");
        assert!(store.add(&other, "phone").await.unwrap());

        // Two devices save from revision 1: one of them wins.
        let a = a_save("planner", 1, "r-3", "From the phone");
        let b = a_save("planner", 1, "r-4", "From the laptop");
        let (a, b) = tokio::join!(store.add(&a, "phone"), store.add(&b, "laptop"));
        assert_ne!(a.unwrap(), b.unwrap());
        // Nor from a revision there is not, nor of a profile there is not.
        for (id, from) in [("planner", 1), ("planner", 7), ("nobody", 1)] {
            let save = a_save(id, from, "r-5", "Late");
            assert!(!store.add(&save, "phone").await.unwrap(), "{id} {from}");
        }
        let now = store.one("planner").await.unwrap().unwrap();
        let numbers: Vec<i64> = now.revisions.iter().map(|r| r.revision).collect();
        assert_eq!(numbers, [2, 1], "the newest first");
        assert_eq!(now.revisions[1], r1, "the first is as it was");

        // Retired, and back, and each of them twice.
        for retired in [true, true, false, false] {
            store.retire("planner", retired).await.unwrap();
            let p = store.one("planner").await.unwrap().unwrap();
            assert_eq!((p.retired, &p.revisions), (retired, &now.revisions));
        }
        store.retire("nobody", true).await.unwrap();
        assert!(store.one("nobody").await.unwrap().is_none());

        // The oldest profile first, each with its own revisions.
        let all = store.read(None).await.unwrap();
        let ids: Vec<(&str, usize)> = all
            .iter()
            .map(|p| (p.id.as_str(), p.revisions.len()))
            .collect();
        assert_eq!(ids, [("planner", 2), ("other", 1)]);
    }

    #[tokio::test]
    async fn a_revision_is_added_once_in_memory() {
        a_revision_is_added_once_and_stays(Profiles::memory()).await;
    }

    /// The form of every field, by the name a refusal gives it.
    #[test]
    fn a_field_that_cannot_be_as_it_is_is_named() {
        type Change = fn(&mut Definition);
        let wrong = |change: Change| {
            let mut save = a_save("planner", 0, "r-1", "Planner");
            change(&mut save.definition);
            save.wrong()
        };

        let fine: [Change; 5] = [
            |_| {},
            // Characters are counted, not bytes.
            |d| d.instructions = "é".repeat(19_000),
            |d| d.settings.repository = Some(String::new()),
            |d| d.settings.mode = Some(Mode::Auto),
            |d| {
                d.settings.account = Some("work".into());
                d.settings.model = Some("large".into());
                d.settings.level = Some("high".into());
                d.settings.allowed = Some(vec!["search".into(), "read".into()]);
            },
        ];
        for (n, change) in fine.into_iter().enumerate() {
            assert_eq!(wrong(change), None, "number {n}");
        }
        let not: [(&str, Change); 18] = [
            ("name", |d| d.name = "  ".into()),
            ("name", |d| d.name = "n".repeat(81)),
            ("descriptor", |d| d.descriptor = String::new()),
            ("description", |d| d.description = "d".repeat(501)),
            ("role", |d| d.role = "Code reviewer".into()),
            ("instructions", |d| d.instructions = String::new()),
            ("expected_output", |d| d.expected_output = String::new()),
            ("success_criteria", |d| d.success_criteria = vec![]),
            ("success_criteria", |d| d.success_criteria = vec!["".into()]),
            ("texts", |d| d.instructions = "x".repeat(20_000)),
            ("account", |d| d.settings.account = Some(String::new())),
            ("harness", |d| d.settings.harness = Some("one".into())),
            ("model", |d| d.settings.model = Some("large".into())),
            ("level", |d| d.settings.level = Some("high".into())),
            ("budget", |d| d.settings.budget = Some(0)),
            ("budget", |d| d.settings.budget = Some(1 << 53)),
            ("repository", |d| d.settings.repository = Some(" ".into())),
            ("allowed", |d| {
                d.settings.allowed = Some(vec!["read".into(), "read".into()]);
            }),
        ];
        for (field, change) in not {
            assert_eq!(wrong(change), Some(field));
        }

        for (id, from, request, field) in [
            ("", 0, "r-1", "id"),
            (" planner", 0, "r-1", "id"),
            ("a\nb", 0, "r-1", "id"),
            ("planner", 0, "R 1", "request"),
            ("planner", -1, "r-1", "from"),
            ("planner", i64::MAX, "r-1", "from"),
        ] {
            let save = a_save(id, from, request, "Planner");
            assert_eq!(save.wrong(), Some(field), "{save:?}");
        }
    }

    mod pg {
        use super::super::*;
        use crate::logins::pg_tests::{SERIAL, store};

        #[tokio::test]
        #[ignore = "needs PostgreSQL: set MITZO_GATEWAY_TEST_DATABASE"]
        async fn a_revision_is_added_once_in_postgresql_and_cannot_be_changed() {
            let _one = SERIAL.lock().await;
            let connection = store().await.connection();
            let profiles = Profiles::Postgres(connection.clone());
            super::a_revision_is_added_once_and_stays(profiles).await;

            let c = connection.client().await.unwrap();
            for change in [
                "UPDATE gateway.agent_profile_revisions SET definition = '{}'",
                "DELETE FROM gateway.agent_profile_revisions",
                "TRUNCATE gateway.agent_profile_revisions",
            ] {
                let refused = c.batch_execute(change).await.expect_err(change);
                let why = refused.as_db_error().expect("the database's").message();
                assert!(why.contains("only added to"), "{change}: {why}");
            }
            // Nor can a profile go while it has revisions.
            let gone = c.batch_execute("DELETE FROM gateway.agent_profiles").await;
            let why = gone.expect_err("its revisions name it");
            assert_eq!(why.code(), Some(&SqlState::FOREIGN_KEY_VIOLATION));
        }
    }
}
