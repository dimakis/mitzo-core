//! The account commands at the Mac, through the binary (section 4.3,
//! `ENROL-change`): a value goes on standard input, an account in use is
//! never enrolled over, and a change names the credential that `list` shows.

use std::collections::BTreeSet;
use std::fs::Permissions;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use mitzo_client_transport::account::KeyValue;
use mitzo_kerneld::custodian::{AccountStore, Enrolment};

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

/// `ENROL-unreadable` at the Mac: a file that cannot be used is never
/// written over, `list` shows why, each command says where to read what to
/// do, and `remove` takes the state that `list` shows and no other.
#[test]
fn a_file_that_cannot_be_used_is_left_until_its_state_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let heading = "An account file that cannot be used";
    let guide = include_str!("../../../docs/install.md");
    assert!(guide.contains(&format!("### {heading}\n")));
    let may_be_good = "may be good";

    for (kind, value, new) in [
        ("anthropic-api-key", VALUE, NEW_VALUE),
        ("anthropic-oauth", TOKEN, TOKEN),
    ] {
        let enrol = ["enrol", "work", "--kind", kind];
        done(&account(dir, &enrol, value));
        let id = listed(dir, "work").unwrap()[3].clone();
        let file = dir.join("accounts").join("work.json");
        let whole = std::fs::read(&file).unwrap();
        let newer = [b"{\"later\": 1,", &whole[1..]].concat();
        let put = |bytes: &[u8], mode| {
            if file.exists() {
                std::fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
            }
            std::fs::write(&file, bytes).unwrap();
            std::fs::set_permissions(&file, Permissions::from_mode(mode)).unwrap();
        };
        for (bytes, mode, shown, reason) in [
            (&whole[..], 0o644, kind, "unreadable: exposed"),
            (&whole[..whole.len() / 2], 0o600, "-", "unreadable: damaged"),
            (&newer, 0o600, kind, "unknown: newer"),
            (&whole, 0o000, "-", "unknown: read_failed"),
        ] {
            put(bytes, mode);
            let (word, other) = if reason.starts_with("unreadable") {
                ("unreadable", "unknown")
            } else {
                ("unknown", "unreadable")
            };
            assert_eq!(listed(dir, "work").unwrap()[1..], [shown, reason, word]);
            for args in [
                &enrol[..],
                &["replace", "work", "--credential", &id],
                &["remove", "work", "--credential", &id],
                &["remove", "work", "--credential", "none"],
                &["remove", "work", "--credential", other],
            ] {
                let said = refused(&account(dir, args, new));
                assert!(
                    said.contains(heading) && said.contains(&format!("--credential {word}")),
                    "{args:?}: {said}"
                );
            }
            for state in [word, other] {
                let args = ["replace", "work", "--credential", state];
                refused(&account(dir, &args, new));
            }
            if mode != 0 {
                assert_eq!(std::fs::read(&file).unwrap(), bytes);
            }

            let o = account(dir, &["remove", "work", "--credential", word], "");
            done(&o);
            let noted = String::from_utf8(o.stderr).unwrap();
            assert_eq!(noted.contains(may_be_good), reason != "unreadable: damaged");
            assert_eq!(listed(dir, "work"), None);
        }

        // The label is free again. An account that works has no state to
        // name, for either word.
        done(&account(dir, &enrol, value));
        for state in ["unreadable", "unknown"] {
            let said = refused(&account(
                dir,
                &["remove", "work", "--credential", state],
                "",
            ));
            assert!(!said.contains(may_be_good), "{said}");
        }
        let row = listed(dir, "work").unwrap();
        assert_eq!(row[2], "Usable");
        done(&account(
            dir,
            &["remove", "work", "--credential", &row[3]],
            "",
        ));
    }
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
