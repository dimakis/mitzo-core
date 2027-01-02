//! What an installation runs: `kerneld.json` as read, and the launch plan,
//! program and manifest built from it.
//!
//! This is the one place that turns `kerneld.json` into the launch manifest
//! whose digest `serve` logs at start and `session.opening` records
//! (kernel-v1 section 4.6). Anything else that has to name that manifest
//! builds it here, so that it names the same one:
//!
//! ```text
//! FileConfig::read(data_dir)?.installed()?   // empty: no launcher section
//! ```
//!
//! The functions [`installed`] puts together, and the types of the
//! `launcher` section, are in [`session`].

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use mitzo_client_events::Name;
use mitzo_harness::LaunchPlan;
use mitzo_kernel::ids::ProviderName;
use mitzo_kernel::ports::Manifest;
use mitzo_launcher::Program;
use serde::Deserialize;

use crate::session::{self, HarnessSection, LauncherSection};

/// How long a provider may take over one operation (section 3.2). The plan
/// has it too: the harness's timeout for a call to a Mitzo tool is set above
/// it ([`session::in_band_timeout`]), so it is part of the manifest.
pub const PROVIDER_DEADLINE_MS: u64 = 60_000;

/// `DIR/kerneld.json`. A key it does not know stops the start, so a setting
/// this build cannot honour is never ignored.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    /// The installation's one owner.
    pub owner: String,
    /// The log's bound, in bytes.
    pub capacity: u64,
    /// Section 4.3: a budget count is written every this many requests. After
    /// each start of the kernel, every open session's count resumes this
    /// many higher than last written, so a session loses up to this much of
    /// its budget to each restart.
    #[serde(default = "default_budget_interval")]
    pub budget_interval: u64,
    /// Section 4.3: the installation's time zone, minutes east of UTC.
    #[serde(default)]
    pub utc_offset_minutes: i32,
    /// Section 3.5 (revision 21): the configured service names. A name here
    /// may be granted `deliver` and `restart` in a session by the owner's
    /// `serves` on `session.open` or by `session.serve`; a name not here is
    /// refused `invalid`. Configuration names no sessions: the grants are
    /// the owner's, recorded in the log.
    #[serde(default)]
    pub services: Vec<String>,
    /// Section 3.2: the configured provider names. Only a name here may
    /// authenticate as `provider:<name>` and carry the operations of the
    /// Mitzo tools that name it. A credential for any other is refused.
    #[serde(default)]
    pub providers: Vec<String>,
    /// Section 3.8, row 9: how long an approval lasts, in milliseconds,
    /// unless its tool has a value below. The kernel caps it, for each
    /// session, at the hold its manifest's admission showed to work
    /// (section 4.6): for `claude-code`, [`session::admitted_hold_ms`].
    #[serde(default = "default_approval_expiry_ms")]
    pub approval_expiry_ms: u64,
    /// Section 3.8: an expiry for named tools, by their name in the
    /// manifest's tool table (`Bash`, `Edit`, `work_update`, …), capped at the
    /// same hold. A name the manifest does not have stops the start.
    #[serde(default)]
    pub approval_expiry_by_tool: BTreeMap<String, u64>,
    /// Real sessions (macOS): the launcher, the harness and the relay.
    /// Absent: this daemon launches nothing and its self-test does not pass.
    #[serde(default)]
    pub launcher: Option<LauncherSection>,
}

fn default_budget_interval() -> u64 {
    10
}

/// One hour: the owner's default (note section 14.22). Until a longer hold
/// is admitted, the manifest's hold caps it.
fn default_approval_expiry_ms() -> u64 {
    3_600_000
}

impl FileConfig {
    /// Reads `kerneld.json` in the data directory `dir`.
    pub fn read(dir: &Path) -> Result<Self, String> {
        let path = dir.join("kerneld.json");
        let text = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_slice(&text).map_err(|e| format!("kerneld.json: {e}"))
    }

    /// The configured service names, checked.
    pub fn service_names(&self) -> Result<BTreeSet<ProviderName>, String> {
        configured_names("services", &self.services)
    }

    /// The configured provider names, checked.
    pub fn provider_names(&self) -> Result<BTreeSet<ProviderName>, String> {
        configured_names("providers", &self.providers)
    }

    /// What this installation's sessions run, one for each harness in the
    /// file's order. None without a `launcher` section: nothing is launched
    /// then, and there is no manifest.
    pub fn installed(&self) -> Result<Vec<Installed>, String> {
        let Some(l) = &self.launcher else {
            return Ok(Vec::new());
        };
        let providers = self.provider_names()?;
        l.harnesses
            .iter()
            .map(|h| installed(h, &providers, PROVIDER_DEADLINE_MS))
            .collect()
    }
}

/// The names listed under `field`, each checked as the client wire names it
/// (`service:<name>`, `provider:<name>`) and listed once.
fn configured_names(field: &str, names: &[String]) -> Result<BTreeSet<ProviderName>, String> {
    let mut out = BTreeSet::new();
    for n in names {
        Name::new(n).map_err(|e| format!("kerneld.json {field}: {n:?}: {e}"))?;
        if !out.insert(ProviderName::new(n.clone())) {
            return Err(format!("kerneld.json {field}: {n:?} is named twice"));
        }
    }
    Ok(out)
}

/// What one configured harness runs.
#[derive(Debug, Clone)]
pub struct Installed {
    /// The plan the driver's seam runs under, with placeholders for what
    /// differs between launches.
    pub plan: LaunchPlan,
    /// What the launcher runs: the plan without those placeholders.
    pub program: Program,
    /// The launch manifest, with the digest that `session.opening` records.
    pub manifest: Manifest,
}

/// Builds what the harness section `h` runs, after checking its Mitzo tools
/// against the configured `providers` and its binary against the configured
/// digest.
pub fn installed(
    h: &HarnessSection,
    providers: &BTreeSet<ProviderName>,
    provider_deadline_ms: u64,
) -> Result<Installed, String> {
    build(h, providers, provider_deadline_ms).map_err(|e| h.fault(&e))
}

fn build(
    h: &HarnessSection,
    providers: &BTreeSet<ProviderName>,
    provider_deadline_ms: u64,
) -> Result<Installed, String> {
    session::check_mitzo_tools(&h.mitzo_tools, providers)?;
    if !h.program.is_absolute() {
        return Err("program must be absolute".into());
    }
    session::check_digest(&h.program, &h.digest)?;
    let plan = session::plan(h, provider_deadline_ms)?;
    Ok(Installed {
        program: session::program(&plan, h, provider_deadline_ms)?,
        manifest: session::manifest(&plan, h)?,
        plan,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{manifest_line, prepare};
    use mitzo_crypto_provider::digest::sha256;
    use serde_json::{Value, json};

    fn file(json: &str) -> FileConfig {
        serde_json::from_str(json).unwrap()
    }

    /// Turns the `launcher` section `l`, with one `harness` and `relay`, into
    /// the list that means the same.
    fn listed(l: &mut Value) {
        let mut entry = l["harness"].take();
        entry["kind"] = json!("claude-code");
        entry["relay"] = l["relay"].take();
        let l = l.as_object_mut().unwrap();
        l.remove("harness");
        l.remove("relay");
        l.insert("harnesses".into(), json!([entry]));
    }

    /// A data directory whose `kerneld.json` is the one the installer
    /// writes, after `change`. The harness is a file in the other directory.
    fn installation(change: impl FnOnce(&mut Value)) -> (tempfile::TempDir, tempfile::TempDir) {
        let data = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let program = other.path().join("claude");
        std::fs::write(&program, b"not really claude").unwrap();
        let hex: String = sha256(b"not really claude")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut config = json!({
            "owner": "owner",
            "capacity": 1_073_741_824,
            "launcher": {
                "root": "/mitzo-test-launcher",
                "gate": "/nonexistent/gate",
                "harness": {
                    "program": program,
                    "digest": format!("sha256:{hex}"),
                    "model": "claude-opus-5-5",
                    "exec_roots": ["/bin", "/usr/bin"],
                    "tools": ["read", "write", "edit", "shell"],
                },
                "relay": {"base_url": "https://api.anthropic.com"},
            },
        });
        change(&mut config);
        std::fs::write(data.path().join("kerneld.json"), config.to_string()).unwrap();
        (data, other)
    }

    fn work_update() -> Value {
        json!({
            "name": "work_update",
            "provider": "services",
            "class": "effectful",
            "description": "Updates a work item.",
            "input_schema": {"type": "object"},
        })
    }

    /// Whoever builds the manifest from `kerneld.json` has the daemon's own:
    /// `serve` logs and admits the one `prepare` gives it.
    #[test]
    fn the_manifest_built_from_the_file_is_the_daemons() {
        let mut lines = BTreeSet::new();
        for tools in [json!([]), json!([work_update()])] {
            let (data, _other) = installation(|c| {
                c["providers"] = json!(["services"]);
                c["launcher"]["harness"]["mitzo_tools"] = tools;
            });
            let config = FileConfig::read(data.path()).unwrap();
            let built = config.installed().unwrap().remove(0);
            let daemons = prepare(
                config.launcher.as_ref().unwrap(),
                data.path(),
                &config.provider_names().unwrap(),
                PROVIDER_DEADLINE_MS,
            )
            .unwrap();
            assert_eq!(built.manifest, daemons.manifest);
            assert_eq!(built.plan, daemons.plan);
            assert_eq!(built.program.argv, daemons.program.argv);
            assert_eq!(built.program.env, daemons.program.env);
            lines.insert(manifest_line(&built.manifest));
        }
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    /// An installation's digest changes only on purpose: suites that passed
    /// for the old one say nothing of the new one (section 4.6). A change
    /// that fails this test changes the digest of every installation.
    #[test]
    fn a_known_installations_digest_does_not_change() {
        let earlier = json!({
            "root": "/mitzo-test-launcher",
            "gate": "/nonexistent/gate",
            "harness": {
                "program": "/opt/mitzo/claude",
                "digest": format!("sha256:{}", "0".repeat(64)),
                "model": "claude-opus-5-5",
                "exec_roots": ["/bin", "/usr/bin"],
                "tools": ["read", "write", "edit", "shell"],
            },
            "relay": {"base_url": "https://api.anthropic.com"},
        });
        let mut list = earlier.clone();
        listed(&mut list);
        for section in [earlier, list] {
            let l: LauncherSection = serde_json::from_value(section).unwrap();
            let [h] = l.harnesses.as_slice() else {
                panic!("not one harness: {l:?}");
            };
            let plan = session::plan(h, PROVIDER_DEADLINE_MS).unwrap();
            assert_eq!(
                manifest_line(&session::manifest(&plan, h).unwrap()),
                "manifest claude-code sha256:e53c8fd08995e51ee9a49c598f6cd532249ab4f3ccdc009329f478db67b3a646"
            );
        }
    }

    /// A file with one `harness` and `relay` means what it did, as a list of
    /// one: every setting of either is kept.
    #[test]
    fn a_file_of_an_earlier_build_is_a_list_of_one() {
        let (earlier, _other) = installation(|c| {
            c["providers"] = json!(["services"]);
            let h = &mut c["launcher"]["harness"];
            h["read_roots"] = json!(["/opt/read"]);
            h["mitzo_tools"] = json!([work_update()]);
            h["instructions"] = json!("Be brief.");
            h["instructions_dir"] = json!("/opt/texts");
            c["launcher"]["relay"] = json!({
                "base_url": "https://example.com",
                "ca_pem": "/opt/ca.pem",
                "budget": 7,
            });
        });
        let text = std::fs::read(earlier.path().join("kerneld.json")).unwrap();
        let mut file: Value = serde_json::from_slice(&text).unwrap();
        listed(&mut file["launcher"]);
        let list: FileConfig = serde_json::from_value(file).unwrap();
        let earlier = FileConfig::read(earlier.path()).unwrap();
        assert_eq!(format!("{earlier:?}"), format!("{list:?}"));
        let (a, b) = (earlier.installed().unwrap(), list.installed().unwrap());
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_eq!(a[0].manifest, b[0].manifest);
        assert_eq!(a[0].plan, b[0].plan);
    }

    /// A list that is not one of each kind this build runs, and a file that
    /// is not one form or the other, stop the start.
    #[test]
    fn a_launcher_section_that_is_not_one_list_is_refused() {
        type Change = fn(&mut Value);
        fn entry(l: &mut Value) -> &mut serde_json::Map<String, Value> {
            l["harnesses"][0].as_object_mut().unwrap()
        }
        let changes: [(&str, Change); 10] = [
            ("is empty", |l| l["harnesses"] = json!([])),
            ("claude-code is listed twice", |l| {
                let one = l["harnesses"][0].clone();
                l["harnesses"] = json!([one, one]);
            }),
            ("does not run codex", |l| {
                entry(l).insert("kind".into(), json!("codex"));
            }),
            ("unknown variant `other`", |l| {
                entry(l).insert("kind".into(), json!("other"));
            }),
            ("missing field `kind`", |l| {
                entry(l).remove("kind");
            }),
            ("missing field `relay`", |l| {
                entry(l).remove("relay");
            }),
            ("both forms", |l| {
                l["relay"] = json!({"base_url": "https://api.anthropic.com"});
            }),
            ("both forms", |l| {
                let mut one = l["harnesses"][0].clone();
                one.as_object_mut()
                    .unwrap()
                    .retain(|k, _| k != "kind" && k != "relay");
                l["harness"] = one;
            }),
            ("harnesses is missing", |l| {
                l.as_object_mut().unwrap().remove("harnesses");
            }),
            // The earlier form has neither new field in its `harness`.
            ("unknown field", |l| {
                let one = l["harnesses"][0].take();
                l.as_object_mut().unwrap().remove("harnesses");
                l["harness"] = one;
            }),
        ];
        for (why, change) in changes {
            let (data, _other) = installation(|c| {
                listed(&mut c["launcher"]);
                change(&mut c["launcher"]);
            });
            let got = FileConfig::read(data.path()).unwrap_err();
            assert!(got.contains(why), "{got}, not {why}");
        }
        let (data, _other) = installation(|c| {
            c["launcher"].as_object_mut().unwrap().remove("relay");
        });
        let why = FileConfig::read(data.path()).unwrap_err();
        assert!(why.contains("launcher.relay is missing"), "{why}");
    }

    #[test]
    fn without_a_launcher_section_nothing_is_installed() {
        let config = file(r#"{"owner":"o","capacity":1}"#);
        assert!(config.installed().unwrap().is_empty());
    }

    #[test]
    fn a_harness_section_that_cannot_run_is_refused() {
        let refused = |change: fn(&mut Value)| {
            let (data, _other) = installation(change);
            let why = FileConfig::read(data.path())
                .unwrap()
                .installed()
                .unwrap_err();
            // The file can have more than one harness, so each says which.
            assert!(why.starts_with("launcher harness claude-code: "), "{why}");
            why
        };
        let why = refused(|c| c["launcher"]["harness"]["program"] = json!("claude"));
        assert!(why.contains("must be absolute"), "{why}");
        let why = refused(|c| {
            c["launcher"]["harness"]["digest"] = json!(format!("sha256:{}", "0".repeat(64)));
        });
        assert!(why.contains("not the configured"), "{why}");
        let why = refused(|c| c["launcher"]["harness"]["mitzo_tools"] = json!([work_update()]));
        assert!(why.contains("not one of `providers`"), "{why}");
    }

    /// A setting this build does not have is refused, never ignored: no
    /// session has network but the model relay (section 4.6), so a file
    /// that asks for more must not start.
    #[test]
    fn an_unknown_key_is_refused_in_every_section() {
        for (list, at) in [
            (false, ""),
            (false, "/launcher"),
            (false, "/launcher/harness"),
            (false, "/launcher/relay"),
            (true, "/launcher/harnesses/0"),
            (true, "/launcher/harnesses/0/relay"),
            (true, "/launcher/accounts/work"),
        ] {
            let (data, _other) = installation(|c| {
                c["launcher"]["accounts"] = json!({"work": {"base_url": "https://example.com"}});
                if list {
                    listed(&mut c["launcher"]);
                }
                c.pointer_mut(at).unwrap()["network"] = json!({});
            });
            let why = FileConfig::read(data.path()).unwrap_err();
            assert!(why.contains("unknown field `network`"), "{at}: {why}");
        }
    }

    #[test]
    fn a_missing_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let why = FileConfig::read(dir.path()).unwrap_err();
        assert!(why.contains("kerneld.json"), "{why}");
    }

    #[test]
    fn services_is_optional_and_a_list() {
        let f = file(r#"{"owner": "o", "capacity": 1}"#);
        assert!(f.services.is_empty());
        let f = file(r#"{"owner": "o", "capacity": 1, "services": ["maintenance"]}"#);
        assert_eq!(f.services, ["maintenance"]);
        assert!(
            serde_json::from_str::<FileConfig>(
                r#"{"owner": "o", "capacity": 1, "services": "maintenance"}"#
            )
            .is_err()
        );
    }

    #[test]
    fn providers_is_an_optional_list_of_names_checked_as_services_is() {
        let none = file(r#"{"owner":"o","capacity":1}"#);
        assert!(
            none.provider_names().unwrap().is_empty(),
            "none may connect unless it is named"
        );
        // One name may be both a service and a provider.
        let both = file(
            r#"{"owner":"o","capacity":1,"services":["mitzo"],"providers":["mitzo","notes"]}"#,
        );
        assert_eq!(
            both.provider_names().unwrap(),
            BTreeSet::from([ProviderName::new("mitzo"), ProviderName::new("notes")])
        );
        for bad in [r#"["mitzo","mitzo"]"#, r#"[""]"#, r#"["provider:mitzo"]"#] {
            let why = file(&format!(
                r#"{{"owner":"o","capacity":1,"providers":{bad}}}"#
            ))
            .provider_names()
            .unwrap_err();
            assert!(why.starts_with("kerneld.json providers: "), "{why}");
        }
    }
}
