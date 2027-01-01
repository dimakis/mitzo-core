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
        let open = cmd(&format!("open-{n}"), k.generation(), open);
        let (s, b) = gw.command(Some(&cookie), &open).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        let recorded = last_of(&k.log(), "session.opening")["data"]["instructions_digest"].clone();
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
