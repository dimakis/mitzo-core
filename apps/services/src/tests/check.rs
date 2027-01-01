//! What a configuration sets up: the tools an installation offers, and what
//! the operator is told before a start.

use std::collections::BTreeSet;

use mitzo_kernel::ids::ProviderName;
use mitzo_kerneld::session::{MitzoTool, check_mitzo_tools};
use serde_json::{Value, json};

use super::knowledge::{DOCUMENTS, Publisher, revision};
use super::*;
use crate::{check, tools};

/// `whole_config` after `change`, loaded.
fn changed(dir: &Path, publisher: &Publisher, change: impl FnOnce(&mut Value)) -> Config {
    let mut file = whole_config(dir, &publisher.source());
    change(&mut file);
    load_config(dir, &file.to_string()).expect("a configuration")
}

fn without(at: &str, name: &str) -> impl FnOnce(&mut Value) {
    move |file| {
        let section = file.pointer_mut(at).and_then(Value::as_object_mut);
        assert!(section.expect("there").remove(name).is_some(), "{name}");
    }
}

/// The names of the tools that `config` sets up. The daemon takes the list
/// with no provider named but those in it.
fn offered(config: &Config) -> Vec<String> {
    let listed: Vec<MitzoTool> = serde_json::from_value(tools::set_up(config)).expect("its form");
    let providers: BTreeSet<ProviderName> = listed
        .iter()
        .map(|t| ProviderName::new(t.provider.clone()))
        .collect();
    check_mitzo_tools(&listed, &providers).expect("taken");
    listed.into_iter().map(|t| t.name).collect()
}

/// Each group of tools is offered only if what it needs is set up, and
/// leaving one out leaves the others.
#[test]
fn a_tool_is_offered_only_if_what_it_needs_is_set_up() {
    let dir = tempfile::tempdir().expect("tempdir");
    let publisher = Publisher::new();
    let of = |change: fn(&mut Value)| offered(&changed(dir.path(), &publisher, change));
    let all: Vec<&str> = tools::TABLE.iter().map(|t| t.name).collect();
    assert_eq!(of(|_| {}), all);

    let but = |left_out: &[&str]| -> Vec<&str> {
        let kept = all.iter().filter(|n| !left_out.contains(n));
        kept.copied().collect()
    };
    let work = ["work_search", "work_read", "work_update", "document_read"];
    assert_eq!(
        of(|f| without("", "knowledge")(f)),
        but(&["knowledge_read"])
    );
    assert_eq!(of(|f| without("/provider", "web")(f)), but(&["web_read"]));
    assert_eq!(
        of(|f| without("/provider", "gws")(f)),
        but(&["gws_read", "gws_run"])
    );
    assert_eq!(of(|f| without("/provider", "work_items")(f)), but(&work));
    assert_eq!(
        of(|f| {
            without("", "knowledge")(f);
            without("/provider", "web")(f);
            without("/provider", "gws")(f);
            without("/provider", "work_items")(f);
        }),
        ["handover_read", "handover_write"]
    );
    // Nothing runs a tool without the provider, whatever else is set up.
    assert_eq!(of(|f| without("", "provider")(f)), Vec::<String>::new());
}

#[test]
fn the_operator_is_told_what_is_set_up_and_what_cannot_be_used() {
    let dir = tempfile::tempdir().expect("tempdir");
    let publisher = Publisher::new();
    let whole = || changed(dir.path(), &publisher, |_| {});

    // No publication yet.
    let why = check::report(&whole()).expect_err("refused");
    assert!(
        why.starts_with("knowledge: no publication can be read: "),
        "{why}"
    );
    publisher.publish('a', DOCUMENTS);
    let said = check::report(&whole()).expect("usable");
    let knowledge = format!("knowledge: 3 documents, revision {}", revision('a'));
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 4, "{said}");
    assert!(
        lines[0]
            .starts_with("tools: handover_read handover_write gws_read gws_run knowledge_read "),
        "{said}"
    );
    assert_eq!(lines[1], knowledge);
    assert_eq!(lines[2], "web: the owner's setting can be read");
    assert!(lines[3].starts_with("gws: the program is there"), "{said}");

    // No file says how free the web is, so there is none to have been read.
    let free = changed(
        dir.path(),
        &publisher,
        without("/provider/web", "setting_file"),
    );
    let said = check::report(&free).expect("usable");
    let web = "web: no setting file, so every public page may be read";
    assert_eq!(said.lines().nth(2), Some(web), "{said}");

    // One that others can write, which the process would not serve.
    let open = std::fs::Permissions::from_mode(0o775);
    std::fs::set_permissions(publisher.source().publications, open).expect("mode");
    let why = check::report(&whole()).expect_err("refused");
    assert!(why.contains("can be written by others"), "{why}");
    let closed = std::fs::Permissions::from_mode(0o755);
    std::fs::set_permissions(publisher.source().publications, closed).expect("mode");

    // A web setting that allows nothing, because it does not fit.
    let config = whole();
    std::fs::write(dir.path().join("web.json"), r#"{"pages": "some"}"#).expect("write");
    let why = check::report(&config).expect_err("refused");
    assert!(why.starts_with("web: "), "{why}");

    // No `gws` there, or one that cannot be run.
    let missing = changed(dir.path(), &publisher, |f| {
        f["provider"]["gws"]["program"] = json!(dir.path().join("none"));
    });
    let why = check::report(&missing).expect_err("refused");
    assert!(why.starts_with("gws: "), "{why}");
    let file = changed(dir.path(), &publisher, |f| {
        f["provider"]["gws"]["program"] = json!(dir.path().join("web.json"));
    });
    let why = check::report(&file).expect_err("refused");
    assert!(why.ends_with("is not a program"), "{why}");

    // What is left out is not looked at.
    let little = changed(dir.path(), &publisher, |f| {
        without("", "knowledge")(f);
        f["provider"]["web"] = json!(null);
        f["provider"]["gws"] = json!(null);
    });
    let said = check::report(&little).expect("usable");
    assert_eq!(said.lines().count(), 1, "{said}");

    // Nor is the knowledge, when nothing runs that would read it.
    let none = changed(dir.path(), &publisher, |f| {
        without("", "provider")(f);
        f["knowledge"]["publications"] = json!(dir.path().join("none"));
    });
    assert_eq!(check::report(&none).expect("usable"), "tools: none");
}
