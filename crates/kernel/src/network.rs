//! Section 4.7, the session's network grant: which repositories a session
//! may reach through its relay, with which permission, and the App and
//! installation its tokens are minted for.
//!
//! - [`NetworkConfig`] is what the installation's configuration allows, with
//!   each repository's [`CheckRecord`]. In version 1 an open names no
//!   repositories, so every session the owner opens under a manifest that
//!   names the GitHub profile is given the whole of it.
//! - [`NetworkConfig::grant`] makes the reduction of rule `GRANT-ruleset`
//!   (section 4.7.2): a repository whose check record does not count is
//!   given read permission only.
//! - [`NetworkGrant`] is the result. `session.opening` records it, every
//!   later check reads that record, and the custodian mints for it.
//!
//! A repository is always compared by its numeric ID. Its name can be given
//! to another repository; its ID cannot.

use std::collections::BTreeSet;
use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

use crate::record::Digest;

/// The kind of a GitHub App installation token's block (section 4.3).
pub const GITHUB_APP_TOKEN: &str = "github-app-token";

/// The ref a session may not push to unless the owner says otherwise
/// (`GRAM-protected-ref`).
pub const DEFAULT_PROTECTED_REF: &str = "refs/heads/main";

/// A network profile a launch manifest may name (section 4.6). A session
/// whose manifest names none has no network, whatever the configuration
/// holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkProfile {
    /// `git` and `gh`, to the granted repositories.
    Github,
}

macro_rules! github_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(pub u64);
    };
}

github_id!(
    /// A GitHub App's numeric ID.
    AppId
);
github_id!(
    /// The numeric ID of an App's installation.
    InstallationId
);
github_id!(
    /// A repository's numeric ID, which a renamed or replaced repository
    /// does not share.
    RepositoryId
);

/// What a grant lets a session do in one repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// Reads only.
    Read,
    /// Reads, and the writes the kernel's policy allows.
    Write,
}

/// One repository of a session's grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantedRepository {
    /// Its owner's name.
    pub owner: String,
    /// Its name.
    pub name: String,
    /// Its numeric ID.
    pub id: RepositoryId,
    /// The permission given, after the reduction of `GRANT-ruleset`.
    pub permission: Permission,
    /// The refs the relay refuses to change (`GRAM-protected-ref`).
    pub protected_refs: BTreeSet<String>,
}

/// A session's network grant: made at the open, recorded in
/// `session.opening`, and fixed for the session's life. It names no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkGrant {
    /// The label the App is enrolled under, which the custodian is asked
    /// with.
    pub label: String,
    /// The App.
    pub app: AppId,
    /// Its installation.
    pub installation: InstallationId,
    /// The repositories, in the configuration's order.
    pub repositories: Vec<GrantedRepository>,
}

impl NetworkGrant {
    /// The granted repository with this ID. None is outside the grant.
    pub fn repository(&self, id: RepositoryId) -> Option<&GrantedRepository> {
        self.repositories.iter().find(|r| r.id == id)
    }

    /// The permission given in the repository with this ID. None is outside
    /// the grant.
    pub fn permission(&self, id: RepositoryId) -> Option<Permission> {
        self.repository(id).map(|r| r.permission)
    }

    /// Whether the session may write to the repository with this ID.
    pub fn may_write(&self, id: RepositoryId) -> bool {
        self.permission(id) == Some(Permission::Write)
    }

    /// The SHA-256 of its encoding, which the log holds.
    pub fn digest(&self) -> Digest {
        Digest::of(&self.encode())
    }

    /// The length of its encoding, in bytes, as `session.opening` holds it.
    pub(crate) fn encoded_len(&self) -> u64 {
        self.encode().len() as u64
    }

    fn encode(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_else(|e| unreachable!("a grant encodes: {e}"))
    }
}

/// Section 4.7.2: what a check of a repository's rulesets against GitHub
/// found. It counts only for the repository, the App and the installation it
/// names, so a reused repository name or a replaced App does not inherit it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRecord {
    /// The repository that was checked.
    pub repository: RepositoryId,
    /// The App whose bypass rights were checked.
    pub app: AppId,
    /// The installation whose bypass rights were checked.
    pub installation: InstallationId,
    /// An active ruleset covers every branch, blocks updates that are not
    /// fast-forward and gives the App no bypass.
    pub passed: bool,
    /// When it was checked, in milliseconds since the Unix epoch. Kept for
    /// the owner; the check is made at setup and has no expiry.
    pub checked_at: u64,
}

/// One repository the configuration allows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredRepository {
    /// Its owner's name.
    pub owner: String,
    /// Its name.
    pub name: String,
    /// Its numeric ID.
    pub id: RepositoryId,
    /// The permission asked for. Write is given only on a check record that
    /// counts.
    pub permission: Permission,
    /// The refs the relay refuses to change. At least one.
    pub protected_refs: BTreeSet<String>,
    /// Its check record, if it was checked.
    pub check: Option<CheckRecord>,
}

/// Section 4.7.4 (`RENEW`): when the kernel renews a launch's GitHub tokens.
/// Every time is in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Renewal {
    /// How long before the tokens expire the kernel renews them.
    pub lead_ms: u64,
    /// How long after a renewal that failed it tries again, while the old
    /// tokens live.
    pub retry_ms: u64,
    /// The same, once they have expired.
    pub retry_expired_ms: u64,
    /// The number of re-enrolments in one launch (section 3.8).
    pub max_in_launch: u64,
}

impl Renewal {
    /// The tested bounds of `lead_ms`.
    pub const LEAD_BOUNDS_MS: RangeInclusive<u64> = 300_000..=1_800_000;
    /// Those of `retry_ms`. At the longest, the shortest lead still has room
    /// for one more try.
    pub const RETRY_BOUNDS_MS: RangeInclusive<u64> = 10_000..=300_000;
    /// Those of `retry_expired_ms`: a session is without its network for at
    /// most this long after the custodian answers again.
    pub const RETRY_EXPIRED_BOUNDS_MS: RangeInclusive<u64> = 60_000..=1_800_000;
    /// Those of `max_in_launch`. The most covers about a month of tokens
    /// that live for an hour.
    pub const MAX_IN_LAUNCH_BOUNDS: RangeInclusive<u64> = 1..=1_000;

    /// Section 3.8: every limit here has tested bounds.
    fn check(&self) -> Result<(), String> {
        for (what, value, bounds) in [
            ("lead, in ms,", self.lead_ms, Self::LEAD_BOUNDS_MS),
            (
                "wait after a failure, in ms,",
                self.retry_ms,
                Self::RETRY_BOUNDS_MS,
            ),
            (
                "wait after a failure once the tokens have expired, in ms,",
                self.retry_expired_ms,
                Self::RETRY_EXPIRED_BOUNDS_MS,
            ),
            (
                "number in a launch",
                self.max_in_launch,
                Self::MAX_IN_LAUNCH_BOUNDS,
            ),
        ] {
            if !bounds.contains(&value) {
                return Err(format!(
                    "the renewals' {what} is {value}, outside {} to {}",
                    bounds.start(),
                    bounds.end()
                ));
            }
        }
        Ok(())
    }
}

impl Default for Renewal {
    fn default() -> Self {
        Self {
            lead_ms: 900_000,
            retry_ms: 60_000,
            retry_expired_ms: 300_000,
            max_in_launch: 200,
        }
    }
}

/// The network the installation's configuration allows. Interim: the client
/// protocol's `session.open` has no field that names repositories, so the
/// grant is taken from here. The installed daemon's configuration file has no
/// key for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkConfig {
    /// The label the App is enrolled under.
    pub label: String,
    /// The App.
    pub app: AppId,
    /// Its installation.
    pub installation: InstallationId,
    /// The repositories.
    pub repositories: Vec<ConfiguredRepository>,
    /// When a launch's tokens are renewed.
    pub renewal: Renewal,
}

impl NetworkConfig {
    /// The grant a session is given, after the reduction of `GRANT-ruleset`.
    /// None when no repository is configured: such a session has no network.
    pub fn grant(&self) -> Option<NetworkGrant> {
        if self.repositories.is_empty() {
            return None;
        }
        Some(NetworkGrant {
            label: self.label.clone(),
            app: self.app,
            installation: self.installation,
            repositories: self
                .repositories
                .iter()
                .map(|r| GrantedRepository {
                    owner: r.owner.clone(),
                    name: r.name.clone(),
                    id: r.id,
                    permission: self.permission(r),
                    protected_refs: r.protected_refs.clone(),
                })
                .collect(),
        })
    }

    /// Rule `GRANT-ruleset`: write only if it was asked for, the check
    /// passed, and the check was made for this repository ID, this App and
    /// this installation.
    fn permission(&self, r: &ConfiguredRepository) -> Permission {
        let counts = r.check.as_ref().is_some_and(|c| {
            c.passed
                && c.repository == r.id
                && c.app == self.app
                && c.installation == self.installation
        });
        match r.permission {
            Permission::Write if counts => Permission::Write,
            _ => Permission::Read,
        }
    }

    /// Why this configuration cannot be used, if it cannot. `bound` is the
    /// largest encoded grant, in bytes, that `session.opening` has room for.
    pub(crate) fn check(&self, bound: u64) -> Result<(), String> {
        if self.label.is_empty() {
            return Err("the network configuration names no App label".into());
        }
        if self.app.0 == 0 || self.installation.0 == 0 {
            return Err("the network configuration's App and installation need their IDs".into());
        }
        self.renewal.check()?;
        let mut ids = BTreeSet::new();
        let mut names = BTreeSet::new();
        for r in &self.repositories {
            let shown = format!("{}/{}", r.owner, r.name);
            if !is_name(&r.owner) || !is_name(&r.name) {
                return Err(format!("{shown:?} is not a repository's owner and name"));
            }
            if r.id.0 == 0 {
                return Err(format!("{shown} has no repository ID"));
            }
            // GitHub's names do not differ by case.
            if !ids.insert(r.id) || !names.insert(shown.to_ascii_lowercase()) {
                return Err(format!("{shown} is configured twice, by ID or by name"));
            }
            if r.protected_refs.is_empty() || !r.protected_refs.iter().all(|p| is_branch(p)) {
                return Err(format!("{shown} needs protected refs under refs/heads/"));
            }
        }
        let size = self.grant().map_or(0, |g| g.encoded_len());
        if size > bound {
            return Err(format!(
                "the network grant takes {size} bytes of session.opening, and {bound} are allowed"
            ));
        }
        Ok(())
    }
}

/// An owner's or repository's name, as the relay's routes read one.
fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// The full name of a branch's ref.
fn is_branch(s: &str) -> bool {
    s.strip_prefix("refs/heads/")
        .is_some_and(|b| !b.is_empty() && b.bytes().all(|c| c.is_ascii_graphic()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Section 3.8: each of a renewal's limits takes both ends of its bounds
    /// and nothing past either.
    #[test]
    fn each_renewal_limit_is_held_to_its_bounds() {
        type Field = fn(&mut Renewal) -> &mut u64;
        let fields: [(&str, Field, RangeInclusive<u64>); 4] = [
            ("lead", |r| &mut r.lead_ms, Renewal::LEAD_BOUNDS_MS),
            ("retry", |r| &mut r.retry_ms, Renewal::RETRY_BOUNDS_MS),
            (
                "retry once expired",
                |r| &mut r.retry_expired_ms,
                Renewal::RETRY_EXPIRED_BOUNDS_MS,
            ),
            (
                "number",
                |r| &mut r.max_in_launch,
                Renewal::MAX_IN_LAUNCH_BOUNDS,
            ),
        ];
        let check = |field: Field, value: u64| {
            let mut c = config(Permission::Read, None);
            *field(&mut c.renewal) = value;
            c.check(1024)
        };
        for (what, field, bounds) in fields {
            let (low, high) = (*bounds.start(), *bounds.end());
            assert!(bounds.contains(field(&mut Renewal::default())), "{what}");
            assert_eq!(check(field, low), Ok(()), "{what}");
            assert_eq!(check(field, high), Ok(()), "{what}");
            for past in [0, low - 1, high + 1, u64::MAX] {
                assert!(check(field, past).is_err(), "{what}: {past}");
            }
        }
    }

    const APP: AppId = AppId(11);
    const INSTALLATION: InstallationId = InstallationId(22);
    const ID: RepositoryId = RepositoryId(33);

    fn passed() -> CheckRecord {
        CheckRecord {
            repository: ID,
            app: APP,
            installation: INSTALLATION,
            passed: true,
            checked_at: 1,
        }
    }

    fn config(permission: Permission, check: Option<CheckRecord>) -> NetworkConfig {
        NetworkConfig {
            label: "app".into(),
            app: APP,
            installation: INSTALLATION,
            repositories: vec![ConfiguredRepository {
                owner: "octo".into(),
                name: "app".into(),
                id: ID,
                permission,
                protected_refs: [DEFAULT_PROTECTED_REF.to_owned()].into(),
                check,
            }],
            renewal: Renewal::default(),
        }
    }

    fn given(c: &NetworkConfig) -> Option<Permission> {
        c.grant().expect("a grant").permission(ID)
    }

    #[test]
    fn grant_ruleset_write_is_given_only_on_a_check_that_counts() {
        use Permission::{Read, Write};
        let wrong = [
            ("no record", None),
            (
                "a failed check",
                Some(CheckRecord {
                    passed: false,
                    ..passed()
                }),
            ),
            (
                "another repository's check",
                Some(CheckRecord {
                    repository: RepositoryId(34),
                    ..passed()
                }),
            ),
            (
                "another App's check",
                Some(CheckRecord {
                    app: AppId(12),
                    ..passed()
                }),
            ),
            (
                "another installation's check",
                Some(CheckRecord {
                    installation: InstallationId(23),
                    ..passed()
                }),
            ),
        ];
        for (what, check) in wrong {
            assert_eq!(given(&config(Write, check)), Some(Read), "{what}");
        }
        assert_eq!(given(&config(Write, Some(passed()))), Some(Write));
        // A check that counts gives nothing that was not asked for.
        assert_eq!(given(&config(Read, Some(passed()))), Some(Read));
    }

    #[test]
    fn a_grant_answers_by_id_and_only_for_its_repositories() {
        let g = config(Permission::Write, Some(passed())).grant().unwrap();
        assert_eq!(g.repository(ID).map(|r| r.name.as_str()), Some("app"));
        assert!(g.may_write(ID));
        assert_eq!(g.permission(RepositoryId(34)), None);
        assert!(!g.may_write(RepositoryId(34)));
        let read = config(Permission::Read, None).grant().unwrap();
        assert!(!read.may_write(ID));
        let none = NetworkConfig {
            repositories: Vec::new(),
            ..config(Permission::Read, None)
        };
        assert_eq!(none.grant(), None);
    }

    /// The grant is part of the log, and operations carry its digest: its
    /// encoding is a contract.
    #[test]
    fn a_grants_encoding_is_pinned() {
        let g = config(Permission::Write, Some(passed())).grant().unwrap();
        let text = serde_json::to_string(&g).unwrap();
        assert_eq!(
            text,
            r#"{"label":"app","app":11,"installation":22,"repositories":[{"owner":"octo","name":"app","id":33,"permission":"write","protected_refs":["refs/heads/main"]}]}"#
        );
        assert_eq!(serde_json::from_str::<NetworkGrant>(&text).unwrap(), g);
        assert_eq!(g.digest(), Digest::of(text.as_bytes()));
    }

    #[test]
    fn a_configuration_that_cannot_be_used_is_refused() {
        type Break = fn(&mut NetworkConfig);
        let good = || config(Permission::Write, Some(passed()));
        assert_eq!(good().check(1024), Ok(()));
        let broken: [(&str, Break); 11] = [
            ("no label", |c| c.label.clear()),
            ("no App", |c| c.app = AppId(0)),
            ("no installation", |c| c.installation = InstallationId(0)),
            ("no repository ID", |c| {
                c.repositories[0].id = RepositoryId(0);
            }),
            ("an owner with a slash", |c| {
                c.repositories[0].owner = "octo/x".into();
            }),
            ("a name that is a path", |c| {
                c.repositories[0].name = "..".into();
            }),
            ("no protected ref", |c| {
                c.repositories[0].protected_refs.clear();
            }),
            ("a protected tag", |c| {
                c.repositories[0].protected_refs = ["refs/tags/v1".to_owned()].into();
            }),
            ("the same ID twice", |c| {
                let mut r = c.repositories[0].clone();
                r.name = "other".into();
                c.repositories.push(r);
            }),
            ("the same name twice", |c| {
                let mut r = c.repositories[0].clone();
                r.id = RepositoryId(34);
                r.name = "APP".into();
                c.repositories.push(r);
            }),
            ("a grant over its bound", |c| {
                c.label = "l".repeat(1024);
            }),
        ];
        for (what, f) in broken {
            let mut c = good();
            f(&mut c);
            assert!(c.check(1024).is_err(), "{what}");
        }
    }
}
