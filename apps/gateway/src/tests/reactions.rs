//! The owner's reactions through the gateway: an agent's message takes one,
//! which every device of the owner's reads, changes and removes; a request
//! sent twice has one effect; and nothing of a reaction leaves the gateway's
//! store.

use std::path::{Path, PathBuf};

use mitzo_client_events::{Cursor, LoggedEvent, TurnId};

use super::backends::{ACCOUNT, MODEL, turn_of};
use super::state::{AbortOnDrop, follow_index as follow};
use super::*;
use crate::needs_you::IndexStore;

fn get(session: &str, cookie: Option<&str>) -> Request<Body> {
    let mut r = Request::get(format!("/api/reactions?session={session}"));
    if let Some(c) = cookie {
        r = r.header(header::COOKIE, c);
    }
    r.body(Body::empty()).unwrap()
}

/// A change to the reaction of the message `says` is.
fn change(id: &str, says: &LoggedEvent, level: Option<i16>) -> Value {
    let Event::TurnContent(c) = &says.event else {
        panic!("not a message: {says:?}")
    };
    json!({
        "id": id,
        "session": says.session,
        "turn": c.turn,
        "at": says.position,
        "level": level,
    })
}

/// The gateway's index, kept from the rig's kernel.
fn follow_index<R: TestRig>(rig: &R) -> AbortOnDrop {
    follow(
        rig,
        rig.app().needs_you.clone(),
        Arc::new(IndexStore::memory()),
    )
}

/// The routes, on either kernel.
trait ReactionsRig: TestRig {
    async fn react(&self, cookie: &str, change: &Value) -> (StatusCode, Value) {
        let (s, _, b) = self
            .call(post("/api/reactions", Some(cookie), change.clone()))
            .await;
        (s, b)
    }

    /// The level of each message's reaction in `session`.
    async fn levels(&self, cookie: &str, session: &str) -> Vec<(String, i64)> {
        let (s, _, b) = self.call(get(session, Some(cookie))).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["reactions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let at = r["at"].as_str().unwrap().to_owned();
                (at, r["level"].as_i64().unwrap())
            })
            .collect()
    }

    /// A chat whose agent has written one message.
    async fn message(&self) -> (String, TurnId, LoggedEvent) {
        let session = self.open_session().await;
        let turn = turn_of(&self.turn(&session, "What broke the build?").await);
        let says = self.says(&session, &turn, "A missing import.").await;
        (session, turn, says)
    }
}

impl<R: TestRig> ReactionsRig for R {}

both!(a_reaction_is_kept_changed_and_removed_on_every_device);
async fn a_reaction_is_kept_changed_and_removed_on_every_device<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _index = follow_index(&rig);
    let phone = rig.sign_in().await;
    let laptop = rig.sign_in().await;
    let (session, turn, says) = rig.message().await;
    let other = rig.says(&session, &turn, "Fixed.").await;
    let at = says.position.to_string();
    assert!(rig.levels(&phone, &session).await.is_empty());

    let (s, b) = rig.react(&phone, &change("r1", &says, Some(2))).await;
    let loved = json!({"turn": turn, "at": at, "level": 2, "tags": [], "why": null});
    assert_eq!((s, &b), (StatusCode::OK, &json!({ "reaction": loved })));
    let (s, _) = rig.react(&phone, &change("r2", &other, Some(1))).await;
    assert_eq!(s, StatusCode::OK);

    // The laptop reads both, and changes one: a message has one reaction.
    let fixed = (other.position.to_string(), 1);
    assert_eq!(
        rig.levels(&laptop, &session).await,
        vec![(at.clone(), 2), fixed.clone()]
    );
    let mut worse = change("r3", &says, Some(-1));
    worse["tags"] = json!(["wrong", "lazy"]);
    worse["why"] = json!("It is the lockfile");
    let (s, b) = rig.react(&laptop, &worse).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(b["reaction"]["level"], -1);
    assert_eq!(b["reaction"]["tags"], json!(["wrong", "lazy"]));
    assert_eq!(b["reaction"]["why"], "It is the lockfile");

    // The phone's first request again, late: it was made, and the answer is
    // the reaction the message has now.
    let (s, late) = rig.react(&phone, &change("r1", &says, Some(2))).await;
    assert_eq!((s, late), (StatusCode::OK, b));
    assert_eq!(
        rig.levels(&phone, &session).await,
        vec![fixed.clone(), (at.clone(), -1)]
    );

    let removal = change("r4", &says, None);
    for _ in 0..2 {
        let (s, b) = rig.react(&phone, &removal).await;
        assert_eq!((s, b), (StatusCode::OK, json!({"reaction": null})));
    }
    assert_eq!(rig.levels(&laptop, &session).await, vec![fixed]);

    // Every change is a row of its own, and a request sent twice is one.
    let rows = rig.app().reactions.rows();
    let ids: Vec<&str> = rows.iter().map(|r| r.change.id.as_str()).collect();
    assert_eq!(ids, ["r1", "r2", "r3", "r4"]);
    assert_eq!(rows[0].message.at, i64::try_from(says.at).unwrap());
    // An ID of another request is refused, and changes nothing.
    let (s, b) = rig.react(&phone, &change("r4", &other, None)).await;
    assert_eq!((s, gateway_code(&b)), (StatusCode::CONFLICT, "id_reused"));
    assert_eq!(rig.app().reactions.rows().len(), 4);
}

both!(only_an_agents_message_takes_a_reaction);
async fn only_an_agents_message_takes_a_reaction<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _index = follow_index(&rig);
    let cookie = rig.sign_in().await;
    let (session, _, says) = rig.message().await;
    let elsewhere = rig.open_session().await;
    let started = rig
        .log()
        .into_iter()
        .find(|e| matches!(e.event, Event::TurnStarted(_)))
        .unwrap();
    let with = |name: &str, value: Value| {
        let mut c = change("r1", &says, Some(1));
        c[name] = value;
        c
    };
    for other in [
        // The owner's own message, and places with none.
        with("at", json!(started.position)),
        with("at", json!("c1.0.4000000000")),
        with("at", json!("c1.999999.0")),
        with("turn", json!(TurnId::from_bits(99))),
        with("session", json!(elsewhere)),
        with("session", json!("999")),
    ] {
        let (s, b) = rig.react(&cookie, &other).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::NOT_FOUND, "unknown_message"),
            "{other}"
        );
    }
    for bad in [
        with("level", json!(0)),
        with("level", json!("good")),
        with("tags", json!(["nice"])),
        with("why", json!("It is good")),
        with("session", json!("07")),
        with("session", json!("18446744073709551615")),
        with("turn", json!("1")),
        with("at", json!("start")),
        with("extra", json!(1)),
    ] {
        let (s, b) = rig.react(&cookie, &bad).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request"),
            "{bad}"
        );
    }
    for path in ["", "7&x=1", "18446744073709551615"] {
        let (s, _, b) = rig.call(get(path, Some(&cookie))).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    assert!(rig.app().reactions.rows().is_empty());
    assert!(rig.levels(&cookie, &session).await.is_empty());
}

both!(a_reaction_needs_the_owners_signed_in_device);
async fn a_reaction_needs_the_owners_signed_in_device<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _index = follow_index(&rig);
    let (session, _, says) = rig.message().await;
    let good = change("r1", &says, Some(1));
    for cookie in [None, Some("mitzo_login=forged")] {
        for req in [
            get(&session, cookie),
            // Told nothing, not even that its query is wrong.
            get("", cookie),
            post("/api/reactions", cookie, good.clone()),
            post("/api/reactions", cookie, json!({})),
        ] {
            let (s, _, b) = rig.call(req).await;
            assert_eq!(
                (s, gateway_code(&b)),
                (StatusCode::UNAUTHORIZED, "not_signed_in")
            );
        }
    }
    let cookie = rig.sign_in().await;
    let mut foreign = post("/api/reactions", Some(&cookie), good);
    let h = foreign.headers_mut();
    h.insert(header::HOST, "gateway.example".parse().unwrap());
    h.insert(header::ORIGIN, "https://elsewhere.example".parse().unwrap());
    let (s, _, b) = rig.call(foreign).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::FORBIDDEN, "forbidden_origin")
    );
    assert!(rig.app().reactions.rows().is_empty());
}

both!(a_reaction_that_cannot_be_kept_says_so);
async fn a_reaction_that_cannot_be_kept_says_so<R: TestRig>() {
    let rig = R::start(Setup::default());
    let _index = follow_index(&rig);
    let cookie = rig.sign_in().await;
    let (session, _, says) = rig.message().await;
    rig.react(&cookie, &change("r1", &says, Some(1))).await;
    rig.app().reactions.set_unavailable(true);
    let mut angry = change("r2", &says, Some(-2));
    angry["why"] = json!("a private reason");
    let (s, b) = rig.react(&cookie, &angry).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
    let (s, _, _) = rig.call(get(&session, Some(&cookie))).await;
    assert_eq!(s, StatusCode::SERVICE_UNAVAILABLE);
    let told = rig.diags().lock().unwrap().clone();
    assert!(told.iter().any(|d| d.stage == "reactions"), "{told:?}");
    assert!(!format!("{told:?}").contains("private reason"));
    // The earlier one is still there, and the same request goes through.
    rig.app().reactions.set_unavailable(false);
    let at = says.position.to_string();
    assert_eq!(rig.levels(&cookie, &session).await, vec![(at.clone(), 1)]);
    assert_eq!(rig.react(&cookie, &angry).await.0, StatusCode::OK);
    assert_eq!(rig.levels(&cookie, &session).await, vec![(at, -2)]);
}

/// On the fake, which can rotate its log: a message's name outlasts the log
/// it was written in. One that had a reaction can still have it changed and
/// removed; one that had none can no longer be shown to be an agent's.
#[tokio::test(flavor = "multi_thread")]
async fn a_reaction_outlasts_a_rotation_of_the_log() {
    let rig = Rig::new();
    let _index = follow_index(&rig);
    let cookie = rig.sign_in().await;
    let (session, turn, says) = rig.message().await;
    let other = rig.says(&session, &turn, "Fixed.").await;
    rig.react(&cookie, &change("r1", &says, Some(1))).await;
    rig.source.rotate(digest(9));

    let at = says.position.to_string();
    assert_eq!(rig.levels(&cookie, &session).await, vec![(at.clone(), 1)]);
    let (s, _) = rig.react(&cookie, &change("r2", &says, Some(-1))).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(rig.levels(&cookie, &session).await, vec![(at, -1)]);
    let (s, _) = rig.react(&cookie, &change("r3", &says, None)).await;
    assert_eq!(s, StatusCode::OK);
    assert!(rig.levels(&cookie, &session).await.is_empty());
    let (s, b) = rig.react(&cookie, &change("r4", &other, Some(1))).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::NOT_FOUND, "unknown_message")
    );
}

/// On the real kernel, whose log says which account a launch had: a chat a
/// device opened is kept with its model, which the log does not say.
#[tokio::test(flavor = "multi_thread")]
async fn a_reaction_is_kept_with_the_account_and_the_model() {
    let rig = RealRig::start(Setup::default());
    let _index = follow_index(&rig);
    let cookie = rig.sign_in().await;
    let session = rig.open_from_device(&cookie).await;
    let turn = turn_of(&rig.turn(&session, "Go on").await);
    let says = rig.says(&session, &turn, "Done.").await;
    rig.react(&cookie, &change("r1", &says, Some(1))).await;
    // One that no device opened through the gateway: its model is not known.
    let (_, _, unknown) = rig.message().await;
    rig.react(&cookie, &change("r2", &unknown, Some(1))).await;

    let rows = rig.app().reactions.rows();
    assert_eq!(rows.len(), 2);
    for r in &rows {
        assert_eq!(r.message.account.as_deref(), Some(ACCOUNT));
    }
    assert_eq!(rows[0].message.model.as_deref(), Some(MODEL));
    assert_eq!(rows[1].message.model, None);
}

/// On the real kernel, whose log says which account a launch had: while the
/// index has not reached the message, its account is not known. A reaction
/// kept then would be without it for good, so it is refused, and the same
/// request goes through once the index is there.
#[tokio::test(flavor = "multi_thread")]
async fn a_reaction_waits_for_the_index_to_know_the_account() {
    let rig = RealRig::start(Setup {
        short_index_wait: true,
        ..Setup::default()
    });
    let cookie = rig.sign_in().await;
    let (_, _, says) = rig.message().await;
    let good = change("r1", &says, Some(1));
    let (s, b) = rig.react(&cookie, &good).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "index_behind")
    );
    assert!(rig.app().reactions.rows().is_empty());
    let told = rig.diags().lock().unwrap().clone();
    assert!(
        told.iter()
            .any(|d| d.stage == "reaction_message" && d.code == "index_behind"),
        "{told:?}"
    );

    let _index = follow_index(&rig);
    let view = rig
        .app()
        .needs_you
        .view_after(Cursor::At(says.position), WAIT)
        .await;
    assert!(view.kernel_cursor() >= Cursor::At(says.position));
    assert_eq!(rig.react(&cookie, &good).await.0, StatusCode::OK);
    let rows = rig.app().reactions.rows();
    assert_eq!(rows[0].message.account.as_deref(), Some(ACCOUNT));
}

both!(nothing_of_a_reaction_reaches_the_kernel_or_an_agent);
/// The guardrail. An agent that knew what the owner likes would write for
/// it: so no reaction, tag or why reaches the kernel, whose log is all that a
/// session, its agent and the services are ever told from.
async fn nothing_of_a_reaction_reaches_the_kernel_or_an_agent<R: TestRig>() {
    const WHY: &str = "flattery of the plainest kind";
    let rig = R::start(Setup::default());
    let _index = follow_index(&rig);
    let cookie = rig.sign_in().await;
    let (session, turn, says) = rig.message().await;
    let handed = rig.received().map(|r| r.len());
    let before = rig.log().len();
    let mut angry = change("request-of-a-reaction", &says, Some(-2));
    angry["tags"] = json!(["sycophantic", "decision_ready"]);
    angry["why"] = json!(WHY);
    assert_eq!(rig.react(&cookie, &angry).await.0, StatusCode::OK);
    rig.call(get(&session, Some(&cookie))).await;
    // The reaction itself is no command and writes nothing there.
    assert_eq!(rig.received().map(|r| r.len()), handed);
    assert_eq!(rig.log().len(), before);

    // Nor is it in what the chat goes on with.
    rig.says(&session, &turn, "More.").await;
    rig.turn(&session, "And then?").await;
    let log = serde_json::to_string(&rig.log()).unwrap();
    let commands = format!("{:?}", rig.received());
    for word in [
        WHY,
        "sycophantic",
        "decision_ready",
        "request-of-a-reaction",
        "reaction",
    ] {
        assert!(!log.contains(word), "{word} in the log");
        assert!(!commands.contains(word), "{word} in a command");
    }
}

/// Every Rust and SQL file under `dir`, but for build output.
fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if !["target", "node_modules"].contains(&name.as_str()) {
                sources(&path, out);
            }
        } else if name.ends_with(".rs") || name.ends_with(".sql") {
            out.push(path);
        }
    }
}

/// The guardrail's other half: no other code can read them. Only the routes
/// and what starts them name the store; the deliverer, the channel to
/// services, the notices and every other process do not.
#[test]
fn only_the_routes_use_the_reactions() {
    const OWNERS: [&str; 7] = [
        "apps/gateway/migrations/0011_message_reactions.sql",
        "apps/gateway/src/reactions.rs",
        "apps/gateway/src/http.rs",
        "apps/gateway/src/main.rs",
        "apps/gateway/src/pg.rs",
        // Asks every route while the database is down, and is refused.
        "apps/gateway/src/tests/outbox.rs",
        "apps/gateway/src/tests/reactions.rs",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap();
    let mut files = Vec::new();
    sources(&root.join("apps"), &mut files);
    sources(&root.join("crates"), &mut files);
    let mut named: Vec<String> = files
        .iter()
        .filter(|f| {
            let text = std::fs::read_to_string(f).unwrap();
            [
                "message_reactions",
                "chat_models",
                "api/reactions",
                "reactions::",
                ".reactions",
            ]
            .iter()
            .any(|name| text.contains(name))
        })
        .map(|f| f.strip_prefix(root).unwrap().to_string_lossy().into_owned())
        .collect();
    named.sort();
    let mut owners = OWNERS;
    owners.sort_unstable();
    assert_eq!(named, owners, "what names the owner's reactions");
}
