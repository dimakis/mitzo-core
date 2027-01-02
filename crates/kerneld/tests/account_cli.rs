//! The account commands at the Mac, through the binary (section 4.3,
//! `ENROL-change`): a value goes on standard input, an account in use is
//! never enrolled over, and a change names the credential that `list` shows.

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::Arc;

use mitzo_client_transport::account::KeyValue;
use mitzo_kerneld::custodian::{AccountStore, Enrolment};
use mitzo_session_harness::{StubResponse, StubUpstream};

const VALUE: &str = "sk-ant-api03-mitzo-account-cli-test-0001";
const NEW_VALUE: &str = "sk-ant-api03-mitzo-account-cli-test-0002";
const TOKEN: &str = "sk-ant-oat01-mitzo-account-cli-test-0003";

/// Runs `account ARGS` with `value` on standard input.
fn account(dir: &Path, args: &[&str], value: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_mitzo-kerneld"))
        .arg("account")
        .args(args)
        .arg("--data-dir")
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that refuses before it reads has closed its end.
    let _unread = child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{value}\n").as_bytes());
    child.wait_with_output().unwrap()
}

/// What a command that succeeded printed.
fn done(o: &Output) -> String {
    assert!(o.status.success(), "{o:?}");
    String::from_utf8(o.stdout.clone()).unwrap()
}

/// What a command that was refused said, which is never the value.
fn refused(o: &Output) -> String {
    assert!(!o.status.success(), "{o:?}");
    let said = String::from_utf8(o.stderr.clone()).unwrap();
    for v in [VALUE, NEW_VALUE, TOKEN] {
        assert!(!said.contains(v), "{said}");
    }
    said
}

/// The columns `list` shows for `label`.
fn listed(dir: &Path, label: &str) -> Option<Vec<String>> {
    done(&account(dir, &["list"], ""))
        .lines()
        .map(|l| l.split('\t').map(str::to_owned).collect::<Vec<_>>())
        .find(|c| c[0] == label)
}

#[test]
fn an_account_is_replaced_and_removed_by_the_credential_the_list_shows() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let enrol = ["enrol", "work", "--kind", "anthropic-api-key"];
    done(&account(dir, &enrol, VALUE));
    let first = listed(dir, "work").unwrap();
    assert_eq!(first[1..3], ["anthropic-api-key", "Usable"]);
    let first = first[3].clone();

    // In use: refused, and told how to replace it.
    let said = refused(&account(dir, &enrol, NEW_VALUE));
    let how = format!("account replace work --credential {first}");
    assert!(said.contains(&how), "{said}");
    assert_eq!(listed(dir, "work").unwrap()[3], first);

    // Without the credential, or with a value of another kind: refused.
    let said = refused(&account(dir, &["replace", "work"], NEW_VALUE));
    assert!(said.contains("--credential"), "{said}");
    let replace = ["replace", "work", "--credential", &first];
    refused(&account(dir, &replace, TOKEN));
    assert_eq!(listed(dir, "work").unwrap()[3], first);

    done(&account(dir, &replace, NEW_VALUE));
    let second = listed(dir, "work").unwrap();
    assert_eq!(second[1..3], ["anthropic-api-key", "Usable"]);
    let second = second[3].clone();
    assert_ne!(second, first);

    // The earlier credential is not there any more.
    for args in [
        ["replace", "work", "--credential", &first],
        ["remove", "work", "--credential", &first],
    ] {
        let said = refused(&account(dir, &args, VALUE));
        assert!(said.contains("is unchanged"), "{said}");
    }
    assert_eq!(listed(dir, "work").unwrap()[3], second);

    done(&account(
        dir,
        &["remove", "work", "--credential", &second],
        "",
    ));
    assert_eq!(listed(dir, "work"), None);
}

/// A device can add a key under any name the contract allows, one that looks
/// like a flag included, and the Mac can change each of them.
#[test]
fn an_account_a_device_added_is_changed_under_any_name() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    for label in [
        "Work.Key_2",
        "1.0",
        "-x",
        "--models",
        "--credential",
        "--data-dir",
    ] {
        let key = Enrolment {
            kind: "anthropic-api-key".into(),
            models: BTreeSet::from(["m".to_owned()]),
            expiry_ms: None,
            value: KeyValue::new(VALUE),
        };
        let store = AccountStore::new(dir);
        let first = store.add(label, &key, 1).unwrap().to_string();
        let replace = ["replace", label, "--credential", &first];
        done(&account(dir, &replace, NEW_VALUE));
        assert_eq!(store.status(label, 2).unwrap().models, key.models);
        let second = listed(dir, label).unwrap()[3].clone();
        assert_ne!(second, first);
        let remove = ["remove", label, "--credential", &second];
        done(&account(dir, &remove, ""));
        assert_eq!(listed(dir, label), None);
    }
}

/// A file that cannot be used is not written over or removed, and each
/// command says where to read what to do. Once the file is gone the label is
/// free again.
#[test]
fn a_file_that_cannot_be_used_is_left_and_the_way_out_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let enrol = ["enrol", "work", "--kind", "anthropic-api-key"];
    done(&account(dir, &enrol, VALUE));
    let id = listed(dir, "work").unwrap()[3].clone();
    let file = dir.join("accounts").join("work.json");
    let whole = std::fs::read(&file).unwrap();
    let guide = include_str!("../../../docs/install.md");
    let heading = "An account file that cannot be used";
    assert!(guide.contains(&format!("### {heading}\n")));

    for (bytes, mode) in [(&whole[..], 0o644), (&whole[..whole.len() / 2], 0o600)] {
        std::fs::write(&file, bytes).unwrap();
        std::fs::set_permissions(&file, Permissions::from_mode(mode)).unwrap();
        for args in [
            &enrol[..],
            &["replace", "work", "--credential", &id],
            &["remove", "work", "--credential", &id],
        ] {
            let said = refused(&account(dir, args, NEW_VALUE));
            assert!(
                said.contains("work.json") && said.contains(heading),
                "{said}"
            );
        }
        assert_eq!(std::fs::read(&file).unwrap(), bytes);
        assert!(listed(dir, "work").unwrap()[1].starts_with("unreadable: "));
    }

    std::fs::remove_file(&file).unwrap();
    done(&account(dir, &enrol, NEW_VALUE));
    assert_eq!(listed(dir, "work").unwrap()[2], "Usable");
}

/// A subscription is renewed at the Mac, which no device can do.
#[test]
fn a_subscription_is_replaced_at_the_mac() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let enrol = ["enrol", "personal", "--kind", "anthropic-oauth"];
    done(&account(dir, &enrol, TOKEN));
    let first = listed(dir, "personal").unwrap()[3].clone();
    let replace = ["replace", "personal", "--credential", &first];
    refused(&account(dir, &replace, VALUE));
    done(&account(dir, &replace, TOKEN));
    let now = listed(dir, "personal").unwrap();
    assert_eq!(now[1], "anthropic-oauth");
    assert_ne!(now[3], first);
}

/// Writes a `kerneld.json` whose Claude Code sends its requests to `url`.
fn configure(dir: &Path, url: &str, ca: &Path) {
    let config = serde_json::json!({
        "owner": "owner",
        "capacity": 16_777_216,
        "launcher": {
            "root": dir.join("launcher"),
            "gate": dir.join("gate"),
            "harness": {
                "program": dir.join("claude"),
                "digest": format!("sha256:{}", "0".repeat(64)),
                "model": "claude-haiku-5-5",
            },
            "relay": {"base_url": url, "ca_pem": ca},
        },
    });
    std::fs::write(dir.join("kerneld.json"), config.to_string()).unwrap();
}

/// `check` sends a credential as its kind is sent for an agent, and says in
/// words what the provider made of it. The provider here is a stub, and its
/// answers quote the credential, as a real one's might.
#[test]
fn a_sign_in_is_checked_with_the_provider_before_it_is_needed() {
    for (status, says) in [
        (200, None),
        (401, Some("refused the sign-in")),
        (403, Some("does not allow it")),
        (500, Some("did not say")),
    ] {
        let stub = StubUpstream::start(Arc::new(move |_| {
            StubResponse::json(status, format!("{{\"said\":\"{VALUE} {TOKEN}\"}}"))
        }))
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let ca = dir.join("ca.pem");
        std::fs::write(&ca, stub.ca_pem()).unwrap();
        let url = format!("https://localhost:{}", stub.addr().port());
        configure(dir, &url, &ca);
        for (label, kind, value) in [
            ("key", "anthropic-api-key", VALUE),
            ("subscription", "anthropic-oauth", TOKEN),
        ] {
            done(&account(dir, &["enrol", label, "--kind", kind], value));
            let o = account(dir, &["check", label], "");
            match says {
                None => assert!(!done(&o).contains(value)),
                Some(words) => {
                    let said = refused(&o);
                    assert!(said.contains(words) && said.contains(label), "{said}");
                }
            }
        }

        let got = stub.requests();
        assert_eq!(got.len(), 2);
        for r in &got {
            assert_eq!(r.method, "POST");
            assert_eq!(r.target, "/v1/messages/count_tokens");
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!(body["model"], "claude-haiku-5-5");
        }
        let none: Vec<&str> = Vec::new();
        assert_eq!(got[0].header("x-api-key"), [VALUE]);
        assert_eq!(got[0].header("authorization"), none);
        assert_eq!(got[0].header("anthropic-beta"), none);
        assert_eq!(got[1].header("authorization"), [format!("Bearer {TOKEN}")]);
        assert_eq!(got[1].header("x-api-key"), none);
        assert_eq!(got[1].header("anthropic-beta"), ["oauth-2025-04-20"]);
    }
}

/// What cannot be asked is an error too, and never counts as accepted.
#[test]
fn a_sign_in_that_cannot_be_checked_is_not_taken_for_a_good_one() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    done(&account(
        dir,
        &["enrol", "key", "--kind", "anthropic-api-key"],
        VALUE,
    ));
    // No configuration, so no provider's address.
    refused(&account(dir, &["check", "key"], ""));

    let stub = StubUpstream::start(Arc::new(|_| StubResponse::json(200, "{}"))).unwrap();
    let ca = dir.join("ca.pem");
    std::fs::write(&ca, stub.ca_pem()).unwrap();
    // Nothing listens on port 9.
    configure(dir, "https://localhost:9", &ca);
    let said = refused(&account(dir, &["check", "key"], ""));
    assert!(said.contains("could not be checked"), "{said}");

    let url = format!("https://localhost:{}", stub.addr().port());
    configure(dir, &url, &ca);
    let said = refused(&account(dir, &["check", "nobody"], ""));
    assert!(said.contains("nothing is enrolled"), "{said}");
    // A key of a provider that Claude Code's requests do not go to.
    let openai = "sk-proj-mitzo-account-cli-test-0004";
    done(&account(
        dir,
        &["enrol", "openai", "--kind", "openai-api-key"],
        openai,
    ));
    let said = refused(&account(dir, &["check", "openai"], ""));
    assert!(!said.contains(openai), "{said}");
    assert!(said.contains("credential_kind_not_checked"), "{said}");
    assert!(stub.requests().is_empty());
}
