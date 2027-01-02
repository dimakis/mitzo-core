//! The owner's agent profiles through the routes (slice 49): a profile is
//! made, read, edited, retired and brought across by a signed-in device only.
//! An edit of an old revision is refused, and so are an account and a model
//! that cannot be used. The fake kernel has one account, `work`, and one
//! model for it, `opus` of `claude-code` (`state.rs`).

use super::*;
use crate::working_copies::{FileWorkingCopies, WorkingCopies};

pub(super) fn definition(settings: Value) -> Value {
    json!({
        "name": "Planner",
        "descriptor": "Turns an idea into steps",
        "description": "",
        "role": "planner",
        "instructions": "Give one plan.",
        "expected_output": "A short plan.",
        "success_criteria": ["The first step fits in one day"],
        "settings": settings,
    })
}

pub(super) fn a_save(id: &str, from: i64, request: &str, definition: &Value) -> Value {
    json!({"id": id, "from": from, "request": request, "definition": definition})
}

impl Rig {
    async fn posts(&self, cookie: &str, path: &str, body: &Value) -> (StatusCode, Value) {
        let (s, _, b) = self.call(post(path, Some(cookie), body.clone())).await;
        (s, b)
    }

    /// A save that succeeds: the profile.
    async fn saves(&self, cookie: &str, body: &Value) -> Value {
        let (s, b) = self.posts(cookie, "/api/profiles/save", body).await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["profile"].clone()
    }

    /// A save that is refused: its status, its code and, if there is one,
    /// the field it names.
    async fn refuses(&self, cookie: &str, body: &Value) -> (u16, String, Option<String>) {
        let (s, b) = self.posts(cookie, "/api/profiles/save", body).await;
        let why = b["gateway"]["why"].as_str().map(str::to_owned);
        (s.as_u16(), gateway_code(&b).to_owned(), why)
    }

    async fn gets(&self, cookie: &str, path: &str) -> (StatusCode, Value) {
        let request = Request::get(path).header(header::COOKIE, cookie);
        let (s, _, b) = self.call(request.body(Body::empty()).unwrap()).await;
        (s, b)
    }

    async fn profiles(&self, cookie: &str) -> Value {
        let (s, b) = self.gets(cookie, "/api/profiles").await;
        assert_eq!(s, StatusCode::OK, "{b}");
        b["profiles"].clone()
    }
}

fn code(status: u16, code: &str) -> (u16, String, Option<String>) {
    (status, code.to_owned(), None)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_is_made_read_edited_and_retired() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    assert_eq!(rig.profiles(&cookie).await, json!([]));

    let first = definition(json!({"budget": 300, "mode": "auto"}));
    let made = a_save("planner", 0, "r-1", &first);
    let profile = rig.saves(&cookie, &made).await;
    let r1 = profile["latest"].clone();
    assert!(r1["saved_at"].is_i64());
    assert_eq!(
        profile,
        json!({"id": "planner", "retired": false, "latest": {
            "revision": 1,
            "saved_at": r1["saved_at"],
            "device": "phone",
            "definition": first,
        }})
    );

    let mut second = first.clone();
    second["instructions"] = json!("Give two plans.");
    let edit = a_save("planner", 1, "r-2", &second);
    let profile = rig.saves(&cookie, &edit).await;
    let r2 = &profile["latest"];
    assert_eq!((&r2["revision"], &r2["definition"]), (&json!(2), &second));
    for (query, page) in [
        ("", json!([r2, r1])),
        ("?before=2", json!([r1])),
        ("?before=1", json!([])),
    ] {
        let path = format!("/api/profiles/planner/revisions{query}");
        let answer = (StatusCode::OK, json!({ "revisions": page }));
        assert_eq!(rig.gets(&cookie, &path).await, answer, "{query}");
    }
    for (path, status, why) in [
        ("nobody/revisions", StatusCode::NOT_FOUND, "unknown_profile"),
        (
            "planner/revisions?after=1",
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
    ] {
        let (s, b) = rig.gets(&cookie, &format!("/api/profiles/{path}")).await;
        assert_eq!((s, gateway_code(&b)), (status, why));
    }
    // Its answer was lost: the same again makes no third revision.
    assert_eq!(rig.saves(&cookie, &edit).await, profile);

    // Another device still has revision 1 on its screen.
    let late = a_save("planner", 1, "r-3", &first);
    let refused = rig.refuses(&cookie, &late).await;
    assert_eq!(refused, code(409, "profile_changed"));
    for (save, why) in [
        (
            a_save("planner", 0, "r-4", &first),
            code(409, "profile_exists"),
        ),
        (
            a_save("nobody", 1, "r-4", &first),
            code(404, "unknown_profile"),
        ),
        // A request's ID is for one save: not for another text, nor for
        // another profile.
        (a_save("planner", 1, "r-2", &first), code(409, "id_reused")),
        (a_save("other", 0, "r-2", &first), code(409, "id_reused")),
    ] {
        assert_eq!(rig.refuses(&cookie, &save).await, why, "{save}");
    }
    assert_eq!(rig.profiles(&cookie).await, json!([profile]));

    // Retired: still there, with all that it said.
    for retired in [true, true, false] {
        let ask = json!({"id": "planner", "retired": retired});
        let (s, b) = rig.posts(&cookie, "/api/profiles/retire", &ask).await;
        assert_eq!(
            (s, &b["profile"]["retired"]),
            (StatusCode::OK, &json!(retired))
        );
        assert_eq!(b["profile"]["latest"], profile["latest"]);
        assert_eq!(rig.profiles(&cookie).await, json!([b["profile"]]));
    }
    let ask = json!({"id": "nobody", "retired": true});
    let (s, b) = rig.posts(&cookie, "/api/profiles/retire", &ask).await;
    assert_eq!(
        (s, gateway_code(&b)),
        (StatusCode::NOT_FOUND, "unknown_profile")
    );
}

/// What a device reads of a profile can be imported elsewhere, all but what
/// it may do without asking.
#[tokio::test(flavor = "multi_thread")]
async fn an_exported_profile_is_imported_without_its_permission() {
    let (here, there) = (Rig::new(), Rig::new());
    let cookie = here.sign_in().await;
    let whole = definition(json!({
        "account": "work", "harness": "claude-code", "model": "opus", "level": "high",
        "mode": "auto", "budget": 300, "allowed": ["search"],
    }));
    here.saves(&cookie, &a_save("planner", 0, "r-1", &whole))
        .await;
    let mut exported = here.profiles(&cookie).await[0]["latest"]["definition"].clone();
    assert_eq!(exported, whole);

    let cookie = there.sign_in().await;
    let import = |definition: &Value| {
        let mut save = a_save("planner", 0, "r-1", definition);
        save["imported"] = json!(true);
        save
    };
    for field in ["mode", "allowed"] {
        let refused = there.refuses(&cookie, &import(&exported)).await;
        let why = Some(field.to_owned());
        assert_eq!(refused, (400, "invalid_profile".to_owned(), why));
        exported["settings"].as_object_mut().unwrap().remove(field);
    }
    let profile = there.saves(&cookie, &import(&exported)).await;
    assert_eq!(profile["latest"]["imported"], true);
    assert_eq!(profile["latest"]["definition"], exported);

    // Once. What the owner then sets here himself is not from the text.
    let mut again = import(&exported);
    again["request"] = json!("r-2");
    let refused = there.refuses(&cookie, &again).await;
    assert_eq!(refused, code(409, "profile_exists"));
    let edit = a_save("planner", 1, "r-3", &whole);
    let profile = there.saves(&cookie, &edit).await;
    assert_eq!(profile["latest"]["definition"], whole);
    assert!(profile["latest"].get("imported").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_used_is_refused_and_named() {
    let dir = tempfile::tempdir().unwrap();
    let (root, source) = (dir.path().join("copies"), dir.path().join("source"));
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&source).unwrap();
    let mut rig = Rig::new();
    Arc::get_mut(&mut rig.app).unwrap().working_copies = Some(
        WorkingCopies::load(FileWorkingCopies {
            root,
            repositories: [("project".to_owned(), source)].into(),
            git: None,
            clone_timeout_s: None,
        })
        .unwrap(),
    );
    let cookie = rig.sign_in().await;
    for (settings, why) in [
        (json!({"account": "home"}), "unknown_account"),
        (
            json!({"account": "home", "model": "opus"}),
            "unknown_account",
        ),
        (
            json!({"account": "work", "model": "other"}),
            "unknown_model",
        ),
        (
            json!({"account": "work", "harness": "other"}),
            "unknown_model",
        ),
        (
            json!({"account": "work", "harness": "other", "model": "opus"}),
            "unknown_model",
        ),
        (json!({"repository": "other"}), "unknown_repository"),
    ] {
        let save = a_save("planner", 0, "r-1", &definition(settings));
        assert_eq!(rig.refuses(&cookie, &save).await, code(404, why), "{save}");
    }
    assert_eq!(rig.profiles(&cookie).await, json!([]), "nothing was saved");

    for (n, settings) in [
        json!({}),
        json!({"account": "work"}),
        json!({"account": "work", "model": "opus"}),
        json!({"account": "work", "harness": "claude-code"}),
        json!({"repository": "project"}),
        json!({"repository": ""}),
    ]
    .into_iter()
    .enumerate()
    {
        let (id, request) = (format!("p{n}"), format!("s-{n}"));
        rig.saves(&cookie, &a_save(&id, 0, &request, &definition(settings)))
            .await;
    }

    // With the kernel away, an account cannot be checked and is not taken
    // on trust. A text can still be edited beside the one it has.
    rig.server.shutdown(Duration::from_millis(200));
    let named = definition(json!({"account": "work"}));
    let refused = rig.refuses(&cookie, &a_save("p0", 1, "t-1", &named)).await;
    assert_eq!(refused, code(503, "kernel_unreachable"));
    let mut edited = named;
    edited["instructions"] = json!("Give two plans.");
    rig.saves(&cookie, &a_save("p1", 1, "t-1", &edited)).await;
}

/// The editor shows what an agent would be told before anything is saved, and
/// the chat is then told the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_shown_before_its_profile_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new();
    Arc::get_mut(&mut rig.app).unwrap().instructions =
        crate::instructions::Texts::memory(Some(dir.path().to_owned()));
    let cookie = rig.sign_in().await;
    let path = "/api/profiles/preview";

    let whole = definition(json!({"budget": 300, "mode": "auto"}));
    let ask = json!({ "definition": whole });
    let (s, shown) = rig.posts(&cookie, path, &ask).await;
    assert_eq!(s, StatusCode::OK, "{shown}");
    assert_eq!(rig.profiles(&cookie).await, json!([]), "nothing was saved");

    rig.saves(&cookie, &a_save("planner", 0, "r-1", &whole))
        .await;
    let ask = json!({
        "working_copy": false,
        "knowledge": "none",
        "profile": {"id": "planner", "revision": 1},
    });
    let (s, told) = rig.posts(&cookie, "/api/instructions", &ask).await;
    assert_eq!(s, StatusCode::OK, "{told}");
    let (from, rest) = told["text"].as_str().unwrap().split_once("\n\n").unwrap();
    assert_eq!(
        from,
        "From revision 1 of the owner's agent profile planner."
    );
    assert_eq!(shown, json!({ "text": rest }));

    // One that could not be saved is refused, with the field.
    let mut wrong = whole;
    wrong["expected_output"] = json!("");
    let ask = json!({ "definition": wrong });
    let (s, b) = rig.posts(&cookie, path, &ask).await;
    let why = json!({"gateway": {"code": "invalid_profile", "why": "expected_output"}});
    assert_eq!((s, b), (StatusCode::BAD_REQUEST, why));
}

/// Only the owner's signed-in device reads or changes a profile, from the
/// gateway's own page.
#[tokio::test(flavor = "multi_thread")]
async fn a_profile_needs_a_login_and_the_same_origin() {
    let rig = Rig::new();
    let cookie = rig.sign_in().await;
    let save = a_save("planner", 0, "r-1", &definition(json!({})));
    let retire = json!({"id": "planner", "retired": true});
    let preview = json!({"definition": definition(json!({}))});
    let asks = [
        ("/api/profiles/save", save),
        ("/api/profiles/retire", retire),
        ("/api/profiles/preview", preview),
    ];
    let writes = &asks[..2];

    for path in ["/api/profiles", "/api/profiles/planner/revisions"] {
        let read = Request::get(path).body(Body::empty()).unwrap();
        let (s, _, b) = rig.call(read).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::UNAUTHORIZED, "not_signed_in")
        );
    }
    for (path, body) in &asks {
        let (s, _, b) = rig.call(post(path, None, body.clone())).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::UNAUTHORIZED, "not_signed_in")
        );
        let mut elsewhere = post(path, Some(&cookie), body.clone());
        let headers = elsewhere.headers_mut();
        headers.insert(header::HOST, "mitzo.example".parse().unwrap());
        headers.insert(header::ORIGIN, "https://other.example".parse().unwrap());
        let (s, _, b) = rig.call(elsewhere).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::FORBIDDEN, "forbidden_origin")
        );
        // A field that the gateway does not know is never dropped unsaid.
        let mut more = body.clone();
        more["tools"] = json!([]);
        let (s, b) = rig.posts(&cookie, path, &more).await;
        assert_eq!(
            (s, gateway_code(&b)),
            (StatusCode::BAD_REQUEST, "bad_request")
        );
    }
    assert_eq!(rig.profiles(&cookie).await, json!([]));

    // The store is down: it says so, and the operator is told.
    rig.app.profiles.set_unavailable(true);
    for (path, body) in writes {
        let (s, b) = rig.posts(&cookie, path, body).await;
        let unavailable = (StatusCode::SERVICE_UNAVAILABLE, "store_unavailable");
        assert_eq!((s, gateway_code(&b)), unavailable);
    }
    let diags = rig.diags.lock().unwrap();
    for stage in ["profile_save", "profile_retire"] {
        assert!(diags.iter().any(|d| d.stage == stage), "{diags:?}");
    }
}
