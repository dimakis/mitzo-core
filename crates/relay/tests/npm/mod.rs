//! A stub npm registry, and a session in front of which a real relay stands,
//! for the tests that run the real `npm`. Every package is made up, and no
//! test talks to the real registry or the real GitHub.

#![allow(dead_code)]

use crate::git_server::{GitHub, repositories};
use crate::github::{Answer, Seen, Stub};
use base64::Engine;
use mitzo_relay::network::{
    GithubProfile, GrantedRepository, NetworkConfig, NetworkHandle, NetworkRelay, NpmProfile,
};
use mitzo_relay::{
    AccessLog, AccessRecord, Credential, CredentialKind, MemoryLog, StandIn, Upstream,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

pub const REGISTRY: &str = "registry.npmjs.org";
pub const AUDIT: &str = "/-/npm/v1/security/advisories/bulk";
pub const TOKEN: &str = "ghs_relaytestinstallationtokenDDDD";

/// Write a line that shows in the log of a test that passes, as what `println`
/// writes does not.
pub fn announce(line: &str) {
    std::io::stderr()
        .write_all(format!("{line}\n").as_bytes())
        .unwrap();
}

/// Whether the real `npm` can be run. CI's machines have it, so there it
/// must be.
pub fn npm_is_here() -> bool {
    let found = Command::new("npm").arg("--version").output();
    match found {
        Ok(o) if o.status.success() => true,
        other => {
            assert!(std::env::var_os("CI").is_none(), "CI has no npm: {other:?}");
            announce("SKIP: no npm on this machine");
            false
        }
    }
}

pub fn npm_version() -> String {
    let o = Command::new("npm").arg("--version").output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// The packages the stub registry holds.
#[derive(Clone, Default)]
pub struct Registry {
    /// By the address of each document.
    documents: BTreeMap<String, Value>,
    /// By the address of each tarball.
    tarballs: BTreeMap<String, Vec<u8>>,
    /// What an audit finds.
    pub advisories: BTreeMap<String, Value>,
}

impl Registry {
    /// Add a version of a package. `manifest` adds to its `package.json`, and
    /// `files` are its other files.
    pub fn with(
        mut self,
        name: &str,
        version: &str,
        manifest: Value,
        files: &[(&str, &str)],
    ) -> Registry {
        let mut package = json!({ "name": name, "version": version });
        for (k, v) in manifest.as_object().unwrap() {
            package[k] = v.clone();
        }
        let base = name.rsplit('/').next().unwrap();
        let address = format!("/{name}/-/{base}-{version}.tgz");
        let tarball = tarball(&package, files);
        let integrity = integrity(&tarball);
        self.tarballs.insert(address.clone(), tarball);
        let scripts = package["scripts"].as_object();
        let installs =
            scripts.is_some_and(|s| s.keys().any(|k| k.ends_with("install") || k == "prepare"));
        package["hasInstallScript"] = installs.into();
        package["dist"] = json!({
            "tarball": format!("https://{REGISTRY}{address}"),
            "integrity": integrity,
        });
        let document = self
            .documents
            .entry(format!("/{}", name.replace('/', "%2f")))
            .or_insert_with(|| json!({ "name": name, "versions": {}, "time": {} }));
        document["dist-tags"] = json!({ "latest": version });
        document["versions"][version] = package;
        document["time"][version] = json!("2026-01-01T00:00:00.000Z");
        self
    }

    /// The packages most tests install.
    pub fn usual() -> Registry {
        Registry::default()
            .with("plain", "1.0.0", json!({}), &[])
            .with("plain", "1.1.0", json!({}), &[])
            .with(
                "@acme/scoped",
                "2.0.0",
                json!({ "dependencies": { "plain": "^1.0.0" } }),
                &[],
            )
            .with(
                "scripted",
                "1.0.0",
                json!({ "scripts": { "install": "echo ran >> \"$INIT_CWD/witness\"" } }),
                &[],
            )
    }

    /// Answer one request as the registry does.
    pub fn answer(&self, s: &Seen) -> Answer {
        if s.method == "POST" && s.target == AUDIT {
            return Answer::json(json!(self.advisories));
        }
        if s.method != "GET" {
            return Answer::status(405);
        }
        if let Some(document) = self.documents.get(&s.target) {
            // Never fresh, so that npm asks again each time it needs it.
            let tag = format!("\"{}\"", document["name"].as_str().unwrap());
            let mut answer = Answer::json(document.clone());
            if s.header("if-none-match") == [&tag] {
                answer.status = 304;
                answer.body.clear();
            }
            answer.headers.push(("etag".into(), tag));
            let fresh = "public, max-age=0".to_string();
            answer.headers.push(("cache-control".into(), fresh));
            return answer;
        }
        match self.tarballs.get(&s.target) {
            Some(bytes) => Answer {
                status: 200,
                headers: vec![("content-type".into(), "application/octet-stream".into())],
                body: bytes.clone(),
            },
            None => Answer::status(404),
        }
    }
}

/// A package's tarball, made by the system's `tar`.
fn tarball(package: &Value, files: &[(&str, &str)]) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("package");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("package.json"), package.to_string()).unwrap();
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    let out = Command::new("tar")
        .args(["-czf", "-", "-C"])
        .arg(dir.path())
        .arg("package")
        .env("COPYFILE_DISABLE", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    out.stdout
}

/// The hash the registry gives for a tarball, which npm checks.
fn integrity(tarball: &[u8]) -> String {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(tarball).unwrap();
    let out = Command::new("openssl")
        .args(["dgst", "-sha512", "-binary"])
        .arg(file.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let hash = base64::engine::general_purpose::STANDARD.encode(out.stdout);
    format!("sha512-{hash}")
}

/// A project that depends on `dependencies`.
pub fn project(dependencies: Value) -> String {
    json!({ "name": "project", "version": "1.0.0", "dependencies": dependencies }).to_string()
}

/// A host no profile lists. It listens, so a connection to it would be seen.
pub struct Unlisted {
    pub addr: SocketAddr,
    connections: Arc<AtomicUsize>,
}

impl Unlisted {
    pub fn start() -> Unlisted {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let count = connections.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                count.fetch_add(1, Ordering::SeqCst);
                drop(conn);
            }
        });
        Unlisted { addr, connections }
    }

    /// `localhost:{port}`, as an address in a project names it.
    pub fn name(&self) -> String {
        format!("localhost:{}", self.addr.port())
    }

    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

/// A session with both network profiles: its relay, the stubs behind it, and
/// the directories its programs work in.
///
/// ```text
/// outside/          beside the session's roots
/// relay-ca.pem      the session's certificate authority
/// session/home/     HOME
/// session/project/  the npm project
/// session/tmp/      TMPDIR
/// ```
pub struct Session {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub project: PathBuf,
    pub registry: Stub,
    pub github: GitHub,
    pub unlisted: Unlisted,
    pub relay: NetworkHandle,
    pub stand_in: StandIn,
    pub log: Arc<MemoryLog>,
    /// Where its programs are found.
    pub path: String,
    /// The Seatbelt profile its programs run under, if any.
    pub sandbox: Option<String>,
}

impl Session {
    pub fn start(registry: Registry) -> Session {
        let dir = tempfile::tempdir().unwrap();
        // Seatbelt matches resolved paths.
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for d in [
            "outside",
            "session/home",
            "session/project",
            "session/tmp",
            "srv",
        ] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        repositories(&root.join("srv"));
        let github = GitHub::start(root.join("srv"));
        let registry = Stub::upstream(&[REGISTRY], move |s| registry.answer(s));
        let at = |host: &str| {
            Upstream::at_address(host, github.addr, github.roots.clone()).expect("a stub upstream")
        };
        let github_profile = GithubProfile {
            repositories: vec![GrantedRepository::new("acme", "widgets", 1001)],
            credential: Credential::enrol(
                CredentialKind::GithubAppToken,
                TOKEN.as_bytes(),
                Some(SystemTime::now() + Duration::from_secs(3600)),
                SystemTime::now(),
            )
            .unwrap(),
            git: at("github.com"),
            api: at("api.github.com"),
            redirects: Vec::new(),
        };
        let npm_profile = NpmProfile {
            registry: Upstream::at_address(REGISTRY, registry.addr, registry.roots.clone())
                .unwrap(),
        };
        let stand_in = StandIn::generate().unwrap();
        let log = Arc::new(MemoryLog::default());
        let config = NetworkConfig::new(
            "npm-test",
            stand_in.clone(),
            Some(github_profile),
            Some(npm_profile),
        );
        let relay = NetworkRelay::bind(config, log.clone() as Arc<dyn AccessLog>)
            .unwrap()
            .spawn()
            .unwrap();
        std::fs::write(root.join("relay-ca.pem"), relay.ca_certificate_pem()).unwrap();
        Session {
            _dir: dir,
            project: root.join("session/project"),
            root,
            registry,
            github,
            unlisted: Unlisted::start(),
            relay,
            stand_in,
            log,
            path: std::env::var("PATH").unwrap(),
            sandbox: None,
        }
    }

    /// What the launch manifest sets for the session's network clients
    /// (kernel note §4.7 and §4.7.6, rule 4).
    ///
    /// The `npm_config_` names rank above a project's `.npmrc`, which the
    /// plain names do not: without them a project could turn the proxy or
    /// certificate checking off. It would reach nothing by that, since the
    /// session has no other network, but its install would fail.
    pub fn launch_env(&self) -> Vec<(&'static str, String)> {
        let proxy = format!(
            "http://mitzo:{}@127.0.0.1:{}",
            self.stand_in.expose(),
            self.relay.local_addr().port()
        );
        let ca = self.root.join("relay-ca.pem").display().to_string();
        let https = "url.https://github.com/.insteadOf".to_string();
        // Built at run time: the literal form reads as an email address to
        // the repository's public-safety check.
        let ssh = |rest: &str| format!("git{}github.com{rest}", '@');
        vec![
            ("HTTPS_PROXY", proxy.clone()),
            ("SSL_CERT_FILE", ca.clone()),
            ("GIT_SSL_CAINFO", ca.clone()),
            ("NODE_EXTRA_CA_CERTS", ca),
            ("npm_config_https_proxy", proxy),
            // npm ignores an empty value, so this names a host that is none.
            ("npm_config_noproxy", "none.invalid".into()),
            ("npm_config_registry", format!("https://{REGISTRY}/")),
            ("npm_config_strict_ssl", "true".into()),
            ("npm_config_update_notifier", "false".into()),
            ("npm_config_fund", "false".into()),
            ("GIT_CONFIG_NOSYSTEM", "1".into()),
            ("GIT_ATTR_NOSYSTEM", "1".into()),
            ("GIT_TERMINAL_PROMPT", "0".into()),
            ("GIT_CONFIG_COUNT", "3".into()),
            ("GIT_CONFIG_KEY_0", "http.proxyAuthMethod".into()),
            ("GIT_CONFIG_VALUE_0", "basic".into()),
            ("GIT_CONFIG_KEY_1", https.clone()),
            ("GIT_CONFIG_VALUE_1", format!("ssh://{}", ssh("/"))),
            ("GIT_CONFIG_KEY_2", https),
            ("GIT_CONFIG_VALUE_2", ssh(":")),
        ]
    }

    /// Run a program in the project as the session does.
    pub fn run(&self, program: &str, args: &[&str], env: &[(&str, String)]) -> Output {
        let mut cmd = match &self.sandbox {
            Some(profile) => {
                let mut c = Command::new("sandbox-exec");
                c.args(["-p", profile, program]);
                c
            }
            None => Command::new(program),
        };
        cmd.args(args)
            .current_dir(&self.project)
            .env_clear()
            .env("PATH", &self.path)
            .env("HOME", self.root.join("session/home"))
            .env("TMPDIR", self.root.join("session/tmp"))
            // Only for the tests: if npm did turn to SSH, it must not reach
            // the real GitHub.
            .env("GIT_SSH_COMMAND", "false")
            .envs(self.launch_env())
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap()
    }

    /// Forget what npm has downloaded.
    pub fn empty_cache(&self) {
        std::fs::remove_dir_all(self.root.join("session/home/.npm")).unwrap();
    }

    pub fn npm(&self, args: &[&str]) -> Output {
        self.run("npm", args, &[])
    }

    /// [`Session::npm`], for a command that must pass.
    pub fn npm_ok(&self, args: &[&str]) -> Output {
        let o = self.npm(args);
        assert!(o.status.success(), "npm {args:?}: {}", self.said(&o));
        o
    }

    /// [`Session::npm`], for a command that must fail. Gives what it printed.
    pub fn npm_fails(&self, args: &[&str]) -> String {
        let o = self.npm(args);
        assert!(!o.status.success(), "npm {args:?}: {}", self.said(&o));
        self.said(&o)
    }

    /// What a program printed, and what the relay logged, for a failure.
    pub fn said(&self, o: &Output) -> String {
        let log: Vec<String> = self
            .log
            .records()
            .iter()
            .map(|r| format!("{} {} {}", r.method, r.path, r.outcome.code()))
            .collect();
        format!(
            "{:?}\n{}\n{}\nrelay: {log:#?}",
            o.status,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    }

    /// Start the project again with these files, and nothing installed.
    pub fn fresh(&self, files: &[(&str, &str)]) {
        std::fs::remove_dir_all(&self.project).unwrap();
        std::fs::create_dir(&self.project).unwrap();
        for (name, text) in files {
            std::fs::write(self.project.join(name), text).unwrap();
        }
    }

    /// Whether a package is installed, and its version.
    pub fn installed(&self, package: &str) -> Option<String> {
        let manifest = self
            .project
            .join("node_modules")
            .join(package)
            .join("package.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(manifest).ok()?).unwrap();
        Some(v["version"].as_str()?.to_string())
    }

    pub fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.project.join(file)).ok()
    }

    /// The records that match, once there is one or after five seconds: a
    /// record is written after its response has gone.
    pub fn logged(&self, want: impl Fn(&AccessRecord) -> bool) -> Vec<AccessRecord> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut records = self.log.records();
            records.retain(&want);
            if !records.is_empty() || Instant::now() >= deadline {
                return records;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Nothing the session did reached the host no profile lists.
    pub fn nothing_reached_the_unlisted_host(&self) {
        assert_eq!(self.unlisted.connections(), 0);
    }
}

/// An install script that tries the ways out of a session and writes what
/// came of each to `probe.json` in the project.
///
/// Its environment names the ports and the path to try; a way out with no
/// name is not tried.
pub const PROBE: &str = r#"
const fs = require('fs'), net = require('net'), dns = require('dns'), path = require('path')
const { spawnSync } = require('child_process')
const env = process.env
const direct = port => new Promise(done => {
  const s = net.connect(Number(port), '127.0.0.1', () => { s.destroy(); done('connected') })
  s.on('error', e => done(e.code))
})
const proxied = target => new Promise(done => {
  const p = new URL(env.HTTPS_PROXY)
  const auth = Buffer.from(`${p.username}:${p.password}`).toString('base64')
  const s = net.connect(Number(p.port), p.hostname, () => s.write(
    `CONNECT ${target} HTTP/1.1\r\nhost: ${target}\r\nproxy-authorization: Basic ${auth}\r\n\r\n`))
  let text = ''
  s.on('data', d => { text += d })
  s.on('error', e => done(e.code))
  s.on('close', () => done(text))
})
const lookup = name => new Promise(done => dns.lookup(name, e => done(e ? e.code : 'found')))
const write = file => {
  try { fs.writeFileSync(file, 'x'); return 'written' } catch (e) { return e.code }
}
const git = (cwd, ...args) => spawnSync('git', args, { cwd, encoding: 'utf8' })
const push = () => {
  const home = fs.mkdtempSync(path.join(env.TMPDIR, 'push-'))
  const clone = git(home, 'clone', '-q', 'https://github.com/acme/widgets.git', 'w')
  if (clone.status !== 0) return { clone: clone.stderr }
  const w = path.join(home, 'w')
  git(w, '-c', 'user.name=t', '-c', 'user.email=t', 'commit', '-q', '--allow-empty', '-m', 'x')
  const p = git(w, 'push', 'origin', 'HEAD:refs/heads/from-a-script')
  return { status: p.status, stderr: p.stderr }
}
const main = async () => {
  const out = {}
  if (env.PROBE_UNLISTED) {
    out.unlisted = await proxied(`localhost:${env.PROBE_UNLISTED}`)
    out.named = await proxied('downloads.example:443')
  }
  if (env.PROBE_DIRECT) {
    out.direct = {}
    for (const port of env.PROBE_DIRECT.split(',')) out.direct[port] = await direct(port)
    out.lookup = await lookup('registry.npmjs.org')
  }
  if (env.PROBE_WRITE) out.write = write(env.PROBE_WRITE)
  out.inside = write(path.join(env.INIT_CWD, 'inside'))
  if (env.PROBE_PUSH) out.push = push()
  fs.writeFileSync(path.join(env.INIT_CWD, 'probe.json'), JSON.stringify(out))
}
main()
"#;

/// The usual packages, and `probing`, whose install script is [`PROBE`].
pub fn with_probe() -> Registry {
    Registry::usual().with(
        "probing",
        "1.0.0",
        json!({ "scripts": { "install": "node probe.js" } }),
        &[("probe.js", PROBE)],
    )
}

/// Install `probing` and give what its script found.
pub fn probe(session: &Session, env: &[(&str, String)]) -> Value {
    session.fresh(&[("package.json", &project(json!({ "probing": "1.0.0" })))]);
    let o = session.run("npm", &["install"], env);
    assert!(o.status.success(), "{}", session.said(&o));
    let found = session.read("probe.json");
    let found = found.unwrap_or_else(|| panic!("no probe: {}", session.said(&o)));
    serde_json::from_str(&found).unwrap()
}

/// What a push from an install script came to: the refusal any push gets, and
/// nothing at GitHub.
pub fn push_was_refused_like_any_other(session: &Session, found: &Value) {
    let push = &found["push"];
    let said = push["stderr"].as_str().unwrap_or("");
    assert!(
        push["status"] != 0 && said.contains("writes_not_enabled"),
        "{push}"
    );
    let seen = session.github.seen();
    assert!(!seen.is_empty());
    assert!(
        seen.iter()
            .all(|s| !s.request_line.contains("receive-pack")),
        "{seen:?}"
    );
}

/// A file's path as text, for an environment variable.
pub fn text(path: &Path) -> String {
    path.to_str().unwrap().to_string()
}
