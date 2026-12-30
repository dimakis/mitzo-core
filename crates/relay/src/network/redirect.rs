//! Following GitHub's redirects to its download hosts (kernel note §4.7).
//!
//! GitHub answers a request for a log with a redirect to a signed address
//! on another host. The relay follows it itself, so the session never
//! connects there: only to a listed host, over verified TLS, as a `GET`
//! that carries neither the credential nor any header the client sent, and
//! for at most [`MAX_HOPS`] hops. Anything else is refused.

use crate::server::Limits;
use crate::upstream::{self, Forwarded, Opened, Upstream};
use std::io::Write;
use std::time::Instant;
use zeroize::Zeroizing;

/// The most redirects followed for one request.
pub const MAX_HOPS: usize = 3;

/// Longest redirect address accepted.
const MAX_LOCATION: usize = 8 * 1024;

/// GitHub's object, archive and Actions-log hosts, except the numbered ones
/// of [`LOG_STORES`].
const HOSTS: &[&str] = &[
    "codeload.github.com",
    "objects.githubusercontent.com",
    "results-receiver.actions.githubusercontent.com",
];

/// The numbers of the storage accounts that hold Actions logs,
/// `productionresultssa{n}.blob.core.windows.net`, as GitHub publishes them
/// (`GET /meta`, `domains.actions`, read on 2026-12-30). Listed and not
/// matched by pattern: anyone can register another account in that domain.
const LOG_STORES: &[std::ops::RangeInclusive<u16>] = &[0..=19, 30..=49, 100..=199];

/// Every host a redirect may lead to.
pub fn redirect_hosts() -> impl Iterator<Item = String> {
    let stores = LOG_STORES.iter().cloned().flatten();
    HOSTS
        .iter()
        .map(|h| h.to_string())
        .chain(stores.map(|n| format!("productionresultssa{n}.blob.core.windows.net")))
}

/// The host and origin-form target of an absolute `https` address on port
/// 443, or `None` for any other.
fn parse_location(location: &str) -> Option<(String, String)> {
    if location.len() > MAX_LOCATION || !location.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
        return None;
    }
    let (scheme, rest) = location.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let rest = rest.split('#').next()?;
    let (authority, target) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
    let host = authority.strip_suffix(":443").unwrap_or(authority);
    let target = if target.starts_with('/') {
        target.to_string()
    } else {
        format!("/{target}")
    };
    Some((host.to_ascii_lowercase(), target))
}

/// Stream `opened` to the agent, first following any redirect it is to one
/// of `hosts`.
pub(crate) fn follow(
    agent: &mut dyn Write,
    mut opened: Opened,
    hosts: &[Upstream],
    limits: &Limits,
    deadline: Instant,
) -> Forwarded {
    let mut hops = 0;
    while let Some(refused) = opened.redirect_refused() {
        let locations = opened.header("location");
        let next = match (opened.status, locations.as_slice()) {
            (301 | 302 | 303 | 307 | 308, [l]) if hops < MAX_HOPS => parse_location(l),
            _ => None,
        };
        let Some((host, target)) = next else {
            return refused;
        };
        let Some(to) = hosts.iter().find(|u| u.host() == host) else {
            return refused;
        };
        // The address is signed, so it is zeroed like a head that carries a
        // credential, and it never reaches the log.
        let head = Zeroizing::new(
            format!(
                "GET {target} HTTP/1.1\r\nhost: {host}\r\nuser-agent: {}\r\naccept: */*\r\naccept-encoding: identity\r\nconnection: close\r\n\r\n",
                super::USER_AGENT
            )
            .into_bytes(),
        );
        opened = match upstream::open_response(head, &[], to, limits, deadline) {
            Ok(o) => o,
            Err(f) => return f,
        };
        hops += 1;
    }
    upstream::stream_response(agent, opened, limits, deadline)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_addresses_on_the_default_port_are_read() {
        let ok = |l: &str, host: &str, target: &str| {
            assert_eq!(
                parse_location(l),
                Some((host.to_string(), target.to_string())),
                "{l}"
            );
        };
        ok("https://a.example/x?y=1", "a.example", "/x?y=1");
        ok("HTTPS://A.example:443/x#frag", "a.example", "/x");
        ok("https://a.example", "a.example", "/");
        ok("https://a.example?y=1", "a.example", "/?y=1");
        for bad in [
            "http://a.example/x",
            "/x",
            "//a.example/x",
            "https://a.example/x y",
            "https://a.example/x\r\nh: 1",
            "",
        ] {
            assert_eq!(parse_location(bad), None, "{bad:?}");
        }
        // These parse to a host no list holds.
        for (l, host) in [
            ("https://a.example:8443/x", "a.example:8443"),
            ("https://a.example@b/x", "a.example@b"),
            ("https://a.example\\@b/x", "a.example\\@b"),
        ] {
            assert_eq!(parse_location(l).unwrap().0, host);
            assert!(!redirect_hosts().any(|h| h == host));
        }
        let long = format!("https://a.example/{}", "x".repeat(MAX_LOCATION));
        assert_eq!(parse_location(&long), None);
    }

    #[test]
    fn the_log_stores_are_the_published_ones() {
        let hosts: Vec<String> = redirect_hosts().collect();
        assert_eq!(hosts.len(), HOSTS.len() + 140);
        let store = |n: &str| format!("productionresultssa{n}.blob.core.windows.net");
        for n in ["0", "19", "30", "49", "100", "199"] {
            assert!(hosts.contains(&store(n)), "{n}");
        }
        for n in ["", "20", "29", "50", "99", "200", "00"] {
            assert!(!hosts.contains(&store(n)), "{n}");
        }
        // The API is not a redirect host: a renamed repository's redirect
        // would lead to a repository the grant may not name.
        assert!(
            !hosts
                .iter()
                .any(|h| h == "api.github.com" || h == "github.com")
        );
    }
}
