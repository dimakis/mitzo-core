//! The GitHub profile's git grammar: git's smart HTTP on `github.com`.
//!
//! Default deny. Version 1 builds reads only (kernel note §4.7; r20 gap
//! N1): a fetch's reference advertisement and its `git-upload-pack`
//! exchange, for a repository the session's grant names. A push is
//! recognised and refused with `writes_not_enabled` until the relay's rows
//! for held effects are specified. Every other path is refused.

/// What a git request on `github.com` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GitRoute {
    /// `GET /{owner}/{repo}[.git]/info/refs?service=git-upload-pack`
    FetchAdvertisement,
    /// `POST /{owner}/{repo}[.git]/git-upload-pack`
    FetchPack,
    /// `GET …/info/refs?service=git-receive-pack` or
    /// `POST …/git-receive-pack`: a push, refused in version 1.
    Push,
}

impl GitRoute {
    pub(crate) fn label(self) -> &'static str {
        match self {
            GitRoute::FetchAdvertisement => "git:info/refs",
            GitRoute::FetchPack => "git:upload-pack",
            GitRoute::Push => "git:receive-pack",
        }
    }
}

/// A classified git request and the repository it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GitRequest {
    pub route: GitRoute,
    pub owner: String,
    pub repo: String,
}

/// Longest owner or repository name accepted.
const MAX_NAME: usize = 100;

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_NAME
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// Classify an origin-form git request, or `None` if it is not one the
/// grammar knows.
pub(crate) fn classify(method: &str, target: &str) -> Option<GitRequest> {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (target, None),
    };
    let mut parts = path.strip_prefix('/')?.splitn(3, '/');
    let (owner, repo, rest) = (parts.next()?, parts.next()?, parts.next()?);
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    if !name_ok(owner) || !name_ok(repo) {
        return None;
    }
    let route = match (method, rest, query) {
        ("GET", "info/refs", Some("service=git-upload-pack")) => GitRoute::FetchAdvertisement,
        ("POST", "git-upload-pack", None) => GitRoute::FetchPack,
        ("GET", "info/refs", Some("service=git-receive-pack")) => GitRoute::Push,
        ("POST", "git-receive-pack", None) => GitRoute::Push,
        _ => return None,
    };
    Some(GitRequest {
        route,
        owner: owner.to_string(),
        repo: repo.to_string(),
    })
}

/// Request headers git sends that are forwarded on a fetch. The relay
/// consumes the framing, authentication, cookie, forwarding and hop-by-hop
/// headers ([`crate::policy::CONSUMED_HEADERS`]); anything else is refused.
pub const GIT_HEADERS: &[&str] = &[
    "accept",
    "accept-language",
    "content-encoding",
    "content-type",
    "git-protocol",
    "pragma",
    "user-agent",
];

/// One pkt-line (git's framing): four hex digits of length, then data.
pub(crate) fn pkt_line(data: &str) -> String {
    format!("{:04x}{}", data.len() + 4, data)
}

/// The body that tells git a push is refused, as a reference
/// advertisement git turns into "remote error: …".
pub(crate) fn push_refusal_advertisement() -> String {
    format!(
        "{}0000{}",
        pkt_line("# service=git-receive-pack\n"),
        pkt_line(
            "ERR mitzo-relay: pushes are not enabled in this version of the relay (writes_not_enabled)\n"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(route: GitRoute, owner: &str, repo: &str) -> Option<GitRequest> {
        Some(GitRequest {
            route,
            owner: owner.into(),
            repo: repo.into(),
        })
    }

    #[test]
    fn fetch_requests_are_recognised_with_their_repository() {
        assert_eq!(
            classify("GET", "/acme/widgets.git/info/refs?service=git-upload-pack"),
            req(GitRoute::FetchAdvertisement, "acme", "widgets")
        );
        assert_eq!(
            classify("GET", "/acme/widgets/info/refs?service=git-upload-pack"),
            req(GitRoute::FetchAdvertisement, "acme", "widgets")
        );
        assert_eq!(
            classify("POST", "/acme/widgets.git/git-upload-pack"),
            req(GitRoute::FetchPack, "acme", "widgets")
        );
        assert_eq!(
            classify(
                "GET",
                "/acme/widgets.git/info/refs?service=git-receive-pack"
            ),
            req(GitRoute::Push, "acme", "widgets")
        );
        assert_eq!(
            classify("POST", "/acme/widgets.git/git-receive-pack"),
            req(GitRoute::Push, "acme", "widgets")
        );
    }

    #[test]
    fn everything_else_is_refused() {
        for (m, t) in [
            ("GET", "/acme/widgets.git/info/refs"),
            (
                "GET",
                "/acme/widgets.git/info/refs?service=git-upload-pack&x=1",
            ),
            ("GET", "/acme/widgets.git/info/refs?service=other"),
            ("POST", "/acme/widgets.git/git-upload-pack?x=1"),
            ("GET", "/acme/widgets.git/git-upload-pack"),
            ("PUT", "/acme/widgets.git/git-receive-pack"),
            ("GET", "/acme/widgets.git/HEAD"),
            ("GET", "/acme/widgets.git/objects/info/packs"),
            ("GET", "/acme/widgets"),
            ("GET", "/acme"),
            ("GET", "/"),
            ("GET", "/../widgets/info/refs?service=git-upload-pack"),
            ("GET", "/acme/../info/refs?service=git-upload-pack"),
            ("GET", "/acme/wid%67ets/info/refs?service=git-upload-pack"),
            ("GET", "/acme/widgets/info/refs/x?service=git-upload-pack"),
            ("POST", "/login/oauth/access_token"),
            ("GET", "/acme/widgets/archive/main.tar.gz"),
        ] {
            assert_eq!(classify(m, t), None, "{m} {t}");
        }
        let long = format!("/{}/r/git-upload-pack", "a".repeat(MAX_NAME + 1));
        assert_eq!(classify("POST", &long), None);
    }

    #[test]
    fn pkt_lines_carry_their_length() {
        assert_eq!(pkt_line("a\n"), "0006a\n");
        let body = push_refusal_advertisement();
        assert!(body.starts_with("001f# service=git-receive-pack\n0000"));
        assert!(body.contains("ERR mitzo-relay"));
    }
}
