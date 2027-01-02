//! What a chat is told when it opens (slice 17): the text the gateway gives a
//! device, where the kernel's daemon finds it, and the digest in the kernel's
//! log. The knowledge here is made up.

use std::path::Path;

use mitzo_client_transport::ids::Digest as WireDigest;
use mitzo_client_transport::wire::{Mode as WireMode, SessionConfig};
use mitzo_kernel::record::Digest as KernelDigest;
use mitzo_kerneld::daemon::system_clock;
use mitzo_kerneld::instructions::Texts as DaemonTexts;

use super::backends::{ACCOUNT, Gateway, HARNESS, Kerneld, MODEL};
use super::profiles::{a_save, definition};
use super::real_kernel::{cmd, last_of};
use super::*;
use crate::instructions::{Knowledge, MAX_BYTES, Texts, WORKING_COPY};

fn lamp(revision: &str) -> Knowledge {
    Knowledge {
        revision: revision.into(),
        text: format!("From revision {revision}.\n\nLight the lamp at dusk."),
    }
}

/// The app with its texts in `dir`, which services have said nothing for yet.
fn with_texts(app: &mut Arc<App>, dir: Option<&Path>) {
    Arc::get_mut(app)
        .expect("the rig holds the only reference")
        .instructions = Texts::memory(dir.map(Path::to_owned));
}

async fn prepare<F: Front>(
    gw: &F,
    cookie: &str,
    working_copy: bool,
    knowledge: &str,
) -> (StatusCode, Value) {
    let ask = json!({"working_copy": working_copy, "knowledge": knowledge});
    let (s, _, b) = gw.call(post("/api/instructions", Some(cookie), ask)).await;
    (s, b)
}

/// The same for a chat on no repository, opened with this revision of this
/// profile.
async fn prepare_with<F: Front>(
    gw: &F,
    cookie: &str,
    knowledge: &str,
    profile: Value,
) -> (StatusCode, Value) {
    let ask = json!({"working_copy": false, "knowledge": knowledge, "profile": profile});
    let (s, _, b) = gw.call(post("/api/instructions", Some(cookie), ask)).await;
    (s, b)
}

/// The answer to a request that succeeds.
async fn posts<F: Front>(gw: &F, cookie: &str, path: &str, body: Value) -> Value {
    let (s, _, b) = gw.call(post(path, Some(cookie), body)).await;
    assert_eq!(s, StatusCode::OK, "{path}: {b}");
    b
}

/// Opens a chat with the digest in `made`: the one the kernel recorded.
async fn opens_with(k: &Kerneld, gw: &Gateway, cookie: &str, id: &str, made: &Value) -> Value {
    let open = Command::SessionOpen {
        config: SessionConfig {
            harness: HARNESS.into(),
            account: ACCOUNT.into(),
            model: MODEL.into(),
            instructions: made["digest"].as_str().unwrap().parse().unwrap(),
            mode: WireMode::Agent,
            overrides: None,
            budget: 100,
            grant_expiry: None,
            write_roots: Some(vec!["/workspace".into()]),
        },
        opened_for: None,
        serves: Vec::new(),
    };
    let (s, b) = gw
        .command(Some(cookie), &cmd(id, k.generation(), open))
        .await;
    assert_eq!(s, StatusCode::OK, "{b}");
    last_of(&k.log(), "session.opening")["data"]["instructions_digest"].clone()
}

async fn get<F: Front>(gw: &F, cookie: &str, path: &str) -> (StatusCode, Value) {
    let req = Request::get(path).header(header::COOKIE, cookie);
    let (s, _, b) = gw.call(req.body(Body::empty()).unwrap()).await;
    (s, b)
}

/// The text the daemon finds for the digest in `made`.
fn found(dir: Option<&Path>, made: &Value) -> Result<String, String> {
    let digest: WireDigest = made["digest"].as_str().unwrap().parse().unwrap();
    let texts = DaemonTexts::new(dir).unwrap();
    texts.find(&KernelDigest(digest.0))
}

/// Row 17's first test: the digest in the launch record is the digest of the
/// text, and the daemon finds that text by it. A new publication reaches the
/// next chat, and the record of the one before stays.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_opens_with_the_knowledge_and_the_log_has_its_digest() {
    let dir = tempfile::tempdir().unwrap();
    let k = Kerneld::start(HubConfig::default(), system_clock());
    let mut gw = Gateway::start(&k, false, Arc::new(|_| {}));
    with_texts(&mut gw.app, Some(dir.path()));
    let cookie = gw.sign_in().await;

    let mut told = Vec::new();
    for (n, revision) in ["r1", "r2"].into_iter().enumerate() {
        gw.app.instructions.set_knowledge(Ok(lamp(revision)));
        let (s, now) = get(&gw, &cookie, "/api/knowledge").await;
        assert_eq!((s, now), (StatusCode::OK, json!({"revision": revision})));
        let (s, made) = prepare(&gw, &cookie, true, "latest").await;
        assert_eq!(s, StatusCode::OK, "{made}");
        let text = format!("{}\n\n{WORKING_COPY}", lamp(revision).text);
        assert_eq!(made["text"], text);
        assert_eq!(
            made["parts"],
            json!([{"kind": "knowledge", "revision": revision}, {"kind": "working_copy"}])
        );

        let recorded = opens_with(&k, &gw, &cookie, &format!("open-{n}"), &made).await;
        let digest = KernelDigest::of(text.as_bytes());
        assert_eq!(recorded, WireDigest(digest.0).to_string());
        assert_eq!(recorded, made["digest"]);
        told.push(made);
    }
    assert_ne!(told[0]["digest"], told[1]["digest"]);
    for made in &told {
        assert_eq!(
            found(Some(dir.path()), made).as_deref(),
            Ok(made["text"].as_str().unwrap())
        );
        let path = format!("/api/instructions/{}", made["digest"].as_str().unwrap());
        assert_eq!(
            get(&gw, &cookie, &path).await,
            (StatusCode::OK, made.clone())
        );
    }
}

/// Row 49: the digest in the launch record leads to the profile and the
/// revision a chat was opened with. An edit and a retirement change neither.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_keeps_the_profile_revision_it_was_opened_with() {
    let dir = tempfile::tempdir().unwrap();
    let k = Kerneld::start(HubConfig::default(), system_clock());
    let mut gw = Gateway::start(&k, false, Arc::new(|_| {}));
    with_texts(&mut gw.app, Some(dir.path()));
    gw.app.instructions.set_knowledge(Ok(lamp("r1")));
    let cookie = gw.sign_in().await;

    let first = definition(json!({"budget": 300}));
    let save = a_save("planner", 0, "s-1", &first);
    posts(&gw, &cookie, "/api/profiles/save", save).await;
    let one = json!({"id": "planner", "revision": 1});
    let ask = json!({"working_copy": true, "knowledge": "latest", "profile": one});
    let made = posts(&gw, &cookie, "/api/instructions", ask).await;
    let told = "From revision 1 of the owner's agent profile planner.\n\n\
                # Agent profile: Planner · Turns an idea into steps\n\n\
                Give one plan.\n\n\
                Expected output: A short plan.\n\n\
                Acceptance criteria:\n- The first step fits in one day";
    let whole = format!("{}\n\n{told}\n\n{WORKING_COPY}", lamp("r1").text);
    assert_eq!(made["text"], whole);
    let parts = json!([
        {"kind": "knowledge", "revision": "r1"},
        {"kind": "profile", "id": "planner", "revision": 1},
        {"kind": "working_copy"},
    ]);
    assert_eq!(made["parts"], parts);
    let recorded = opens_with(&k, &gw, &cookie, "open-1", &made).await;
    assert_eq!(recorded, made["digest"]);

    // What the chat was told, from what the kernel's log has of it.
    let path = format!("/api/instructions/{}", recorded.as_str().unwrap());
    let unchanged = async || {
        let read = get(&gw, &cookie, &path).await;
        assert_eq!(read, (StatusCode::OK, made.clone()));
        let file = found(Some(dir.path()), &made);
        assert_eq!(file.as_deref(), Ok(whole.as_str()));
    };
    unchanged().await;

    let mut second = first.clone();
    second["instructions"] = json!("Give two plans.");
    let save = a_save("planner", 1, "s-2", &second);
    posts(&gw, &cookie, "/api/profiles/save", save).await;
    unchanged().await;
    // A new chat is told the revision its device names, and no other.
    let (_, old) = prepare_with(&gw, &cookie, "none", one.clone()).await;
    assert_eq!(old["text"], told);
    let two = json!({"id": "planner", "revision": 2});
    let (_, new) = prepare_with(&gw, &cookie, "none", two.clone()).await;
    let text = told
        .replace("revision 1", "revision 2")
        .replace("one plan", "two plans");
    assert_eq!(new["text"], text);

    // Retired: no new chat is opened with any revision of it. Brought back,
    // it gives the same text as before.
    let retire = json!({"id": "planner", "retired": true});
    posts(&gw, &cookie, "/api/profiles/retire", retire).await;
    for pin in [&one, &two] {
        let (s, b) = prepare_with(&gw, &cookie, "none", pin.clone()).await;
        let refused = (StatusCode::CONFLICT, "profile_retired");
        assert_eq!((s, gateway_code(&b)), refused);
    }
    unchanged().await;
    let back = json!({"id": "planner", "retired": false});
    posts(&gw, &cookie, "/api/profiles/retire", back).await;
    let again = prepare_with(&gw, &cookie, "none", one).await;
    assert_eq!(again, (StatusCode::OK, old));
}

/// A profile that cannot be told stops the open, and is never left out.
#[tokio::test]
async fn a_profile_is_told_whole_or_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    with_texts(&mut rig.app, Some(dir.path()));
    let cookie = rig.sign_in().await;
    let files = || std::fs::read_dir(dir.path()).unwrap().count();
    for (id, request) in [("one", "s-1"), ("two", "s-2")] {
        let save = a_save(id, 0, request, &definition(json!({})));
        posts(&rig, &cookie, "/api/profiles/save", save).await;
    }

    for (profile, status, code) in [
        (json!({"id": "no", "revision": 1}), 404, "unknown_profile"),
        (json!({"id": "one", "revision": 2}), 404, "unknown_profile"),
        (json!({"id": "one", "revision": 0}), 404, "unknown_profile"),
        // Not the newest revision, whichever that is.
        (json!({"id": "one"}), 400, "bad_request"),
        (json!("one"), 400, "bad_request"),
        (
            json!({"id": "one", "revision": 1, "name": "Planner"}),
            400,
            "bad_request",
        ),
    ] {
        let (s, b) = prepare_with(&rig, &cookie, "none", profile.clone()).await;
        let refused = (s.as_u16(), gateway_code(&b));
        assert_eq!(refused, (status, code), "{profile}");
    }
    assert_eq!(files(), 0);

    // Asked again after a lost answer: the same text, kept once. The same
    // words from another profile are another text.
    let one = json!({"id": "one", "revision": 1});
    let (s, made) = prepare_with(&rig, &cookie, "none", one.clone()).await;
    assert_eq!(s, StatusCode::OK, "{made}");
    let again = prepare_with(&rig, &cookie, "none", one.clone()).await;
    assert_eq!(again, (StatusCode::OK, made.clone()));
    assert_eq!(files(), 1);
    let two = json!({"id": "two", "revision": 1});
    let (_, other) = prepare_with(&rig, &cookie, "none", two).await;
    assert_ne!(other["digest"], made["digest"]);
    assert_eq!(files(), 2);

    // The limit is on the whole text, the profile's part with it.
    let room = MAX_BYTES - made["text"].as_str().unwrap().len() - "\n\n".len();
    for (bytes, status) in [(room, StatusCode::OK), (room + 1, StatusCode::CONFLICT)] {
        rig.app.instructions.set_knowledge(Ok(Knowledge {
            revision: "long".into(),
            text: "x".repeat(bytes),
        }));
        let (s, b) = prepare_with(&rig, &cookie, "latest", one.clone()).await;
        assert_eq!(s, status);
        if s != StatusCode::OK {
            assert_eq!(gateway_code(&b), "instructions_too_long");
        }
    }

    // The profiles cannot be read: it says so, and the operator is told.
    rig.app.profiles.set_unavailable(true);
    let (s, b) = prepare_with(&rig, &cookie, "none", one).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable")
    );
    let diags = rig.diags.lock().unwrap();
    assert_eq!(diags.last().map(|d| d.stage), Some("instructions"));
}

/// Row 17's third test: with no verified publication the device is told so,
/// and why, and can open a chat only by asking for it without.
#[tokio::test]
async fn without_a_verified_publication_it_says_so_and_why() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    with_texts(&mut rig.app, Some(dir.path()));
    let cookie = rig.sign_in().await;
    for (found, why) in [
        (None, "knowledge_not_checked"),
        (Some("publication_broken"), "publication_broken"),
    ] {
        if let Some(code) = found {
            rig.app.instructions.set_knowledge(Err(code.into()));
        }
        let refused = json!({"gateway": {"code": "knowledge_unavailable", "why": why}});
        let refused = (StatusCode::CONFLICT, refused);
        assert_eq!(prepare(&rig, &cookie, true, "latest").await, refused);
        assert_eq!(get(&rig, &cookie, "/api/knowledge").await, refused);
    }

    // Without it, the daemon has both texts already, and no file is needed.
    for (working_copy, text, parts) in [
        (false, "", json!([])),
        (true, WORKING_COPY, json!([{"kind": "working_copy"}])),
    ] {
        let (s, made) = prepare(&rig, &cookie, working_copy, "none").await;
        assert_eq!(s, StatusCode::OK, "{made}");
        assert_eq!((&made["text"], &made["parts"]), (&json!(text), &parts));
        let path = format!("/api/instructions/{}", made["digest"].as_str().unwrap());
        assert_eq!(get(&rig, &cookie, &path).await, (s, made));
    }
    let (_, line) = prepare(&rig, &cookie, true, "none").await;
    assert_eq!(found(None, &line).as_deref(), Ok(WORKING_COPY));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

    // Leaving it out is never what happens by default.
    let (s, _, b) = rig
        .call(post(
            "/api/instructions",
            Some(&cookie),
            json!({"working_copy": true}),
        ))
        .await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::BAD_REQUEST, "bad_request")
    );
}

/// No digest is given out for a text the daemon could not find or would not
/// take.
#[tokio::test]
async fn a_text_that_cannot_be_used_gets_no_digest() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    with_texts(&mut rig.app, Some(dir.path()));
    let cookie = rig.sign_in().await;

    // The limit is on the whole text, and nothing is cut.
    let room = MAX_BYTES - WORKING_COPY.len() - "\n\n".len();
    let long = |bytes: usize| Knowledge {
        revision: "long".into(),
        text: "x".repeat(bytes),
    };
    rig.app.instructions.set_knowledge(Ok(long(room)));
    let (s, made) = prepare(&rig, &cookie, true, "latest").await;
    assert_eq!(s, StatusCode::OK);
    assert!(found(Some(dir.path()), &made).is_ok());
    rig.app.instructions.set_knowledge(Ok(long(room + 1)));
    let (s, b) = prepare(&rig, &cookie, true, "latest").await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::CONFLICT, "instructions_too_long")
    );

    // A file that has gone is there again before the next answer.
    rig.app.instructions.set_knowledge(Ok(lamp("r1")));
    for _ in 0..2 {
        let (_, made) = prepare(&rig, &cookie, false, "latest").await;
        assert!(found(Some(dir.path()), &made).is_ok());
        for file in std::fs::read_dir(dir.path()).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
    }

    // Nowhere to put one: no directory, or one that has gone.
    let gone = dir.path().join("gone");
    for nowhere in [None, Some(gone.as_path())] {
        with_texts(&mut rig.app, nowhere);
        rig.app.instructions.set_knowledge(Ok(lamp("r1")));
        let (s, b) = prepare(&rig, &cookie, true, "latest").await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::SERVICE_UNAVAILABLE, "instructions_failed")
        );
        let diags = std::mem::take(&mut *rig.diags.lock().unwrap());
        assert_eq!(diags.last().map(|d| d.code), Some("instructions_failed"));
    }
}

#[tokio::test]
async fn what_a_chat_was_told_is_for_signed_in_devices_only() {
    let rig = Rig::new();
    let ask = json!({"working_copy": true, "knowledge": "none"});
    let (s, _, _) = rig.call(post("/api/instructions", None, ask)).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let unknown = format!("/api/instructions/{}", digest(1).as_str());
    for path in ["/api/knowledge", &unknown] {
        let (s, _) = get(&rig, "none=1", path).await;
        assert_eq!(s, StatusCode::UNAUTHORIZED, "{path}");
    }

    let cookie = rig.sign_in().await;
    let (s, b) = get(&rig, &cookie, &unknown).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::NOT_FOUND, "unknown_instructions")
    );
    let (s, _) = get(&rig, &cookie, "/api/instructions/sha256:12").await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
}
