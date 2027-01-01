//! Which addresses may be read: public pages over HTTPS, and nothing on this
//! machine or the owner's network.
//!
//! A URL is checked as it is written ([`check`]), and again once its host has
//! been looked up, because a public name can lead to a private address
//! ([`is_public`], [`is_near`]). Both are done for every redirect.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use url::{Host, Url};

/// The longest URL, in bytes. Every result names one.
pub(crate) const URL_MAX: usize = 2_000;

/// Endings of names that are not on the public internet. Looking one up could
/// already ask a device at home.
const NOT_PUBLIC: &[&str] = &[
    "corp",
    "home",
    "home.arpa",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "local",
    "localdomain",
    "localhost",
    "onion",
    "private",
    "test",
];

/// Every block of IANA's IPv4 special-purpose registry, those it calls
/// globally reachable too, and multicast. Registry as of 2026-09-17.
const SPECIAL_V4: &[(Ipv4Addr, u32)] = &[
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 31, 196, 0), 24),
    (Ipv4Addr::new(192, 52, 193, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(192, 175, 48, 0), 24),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

/// The one IPv6 block that global unicast addresses are given out from.
const GLOBAL_V6: (Ipv6Addr, u32) = (Ipv6Addr::new(0x2000, 0, 0, 0, 0, 0, 0, 0), 3);

/// Every block of IANA's IPv6 special-purpose registry inside [`GLOBAL_V6`].
/// 6to4 and Teredo are among them, which carry an IPv4 address. Registry as
/// of 2026-09-17.
const SPECIAL_V6: &[(Ipv6Addr, u32)] = &[
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23),
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x2002, 0, 0, 0, 0, 0, 0, 0), 16),
    (Ipv6Addr::new(0x2620, 0x4f, 0x8000, 0, 0, 0, 0, 0), 48),
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),
];

/// The part of an IPv6 address that one home has to itself, in bits.
const HOME_V6: u32 = 56;

fn in_v4(ip: Ipv4Addr, (block, bits): (Ipv4Addr, u32)) -> bool {
    (ip.to_bits() ^ block.to_bits()) >> (32 - bits) == 0
}

fn in_v6(ip: Ipv6Addr, (block, bits): (Ipv6Addr, u32)) -> bool {
    (ip.to_bits() ^ block.to_bits()) >> (128 - bits) == 0
}

/// Whether `ip` is an ordinary address on the public internet.
pub(crate) fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !SPECIAL_V4.iter().any(|block| in_v4(ip, *block)),
        IpAddr::V6(ip) => in_v6(ip, GLOBAL_V6) && !SPECIAL_V6.iter().any(|block| in_v6(ip, *block)),
    }
}

/// Whether `ip` is this machine or on its own network, where `ours` is the
/// address this machine would reach it from. Devices at home have public IPv6
/// addresses, so [`is_public`] does not see them.
pub(crate) fn is_near(ip: IpAddr, ours: IpAddr) -> bool {
    match (ip, ours) {
        (IpAddr::V6(ip), IpAddr::V6(ours)) => in_v6(ip, (ours, HOME_V6)),
        _ => ip == ours,
    }
}

/// Reads `text` as the URL of a public page, without its fragment. The error
/// is told to the agent.
pub(crate) fn page(text: &str) -> Result<Url, String> {
    let url = Url::parse(text.trim()).map_err(|e| {
        format!("That is no URL ({e}). Give a whole one, such as https://host/page.")
    })?;
    check(url)
}

/// Checks a URL before its host is looked up, and drops its fragment.
pub(crate) fn check(mut url: Url) -> Result<Url, String> {
    url.set_fragment(None);
    if url.as_str().len() > URL_MAX {
        return Err(format!("The URL is longer than {URL_MAX} bytes."));
    }
    if url.scheme() != "https" {
        return Err("Only https:// pages can be read.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("A URL with a user name or a password in it is not read.".into());
    }
    // The parser drops the port if it is 443.
    if url.port().is_some() {
        return Err("Only pages on the usual HTTPS port can be read.".into());
    }
    let Some(Host::Domain(host)) = url.host() else {
        return Err("Name the page's host. A numeric address is not read.".into());
    };
    if !is_public_name(host) {
        return Err(format!(
            "{host} is not a name on the public internet. Only public pages can be read."
        ));
    }
    Ok(url)
}

/// Whether `host`, in lower case, can be a name on the public internet.
fn is_public_name(host: &str) -> bool {
    // A dot at the end would get past every comparison with a name.
    host.contains('.') && !host.ends_with('.') && !NOT_PUBLIC.iter().any(|end| is_under(host, end))
}

/// Whether `host` is `site` or a name under it. Both are in lower case.
pub(crate) fn is_under(host: &str, site: &str) -> bool {
    host.strip_suffix(site)
        .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// `text` as the name of a site on the public internet, as [`is_under`] takes
/// it, or `None` if it is anything else.
pub(crate) fn site(text: &str) -> Option<String> {
    // Anything but a name would be read as more than the host, or dropped.
    let named = |c: char| c.is_alphanumeric() || matches!(c, '-' | '.');
    if !text.chars().all(named) {
        return None;
    }
    let url = check(Url::parse(&format!("https://{text}/")).ok()?).ok()?;
    url.host_str().map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_https_page_on_a_public_name_is_read() {
        let taken = |text: &str| page(text).expect(text).to_string();
        assert_eq!(
            taken("https://Docs.RS:443/a?b=c#d"),
            "https://docs.rs/a?b=c"
        );
        assert_eq!(taken(" https://a.example.com "), "https://a.example.com/");
        // A name in another script is looked up as it is registered.
        assert_eq!(
            taken("https://b\u{fc}cher.de/"),
            "https://xn--bcher-kva.de/"
        );
        // A name is not refused for a part of its ending.
        assert_eq!(taken("https://mylocal.net/"), "https://mylocal.net/");
        assert_eq!(taken("https://a.notlocal/"), "https://a.notlocal/");

        for (text, why) in [
            ("", "no URL"),
            ("docs.rs/tokio", "no URL"),
            ("http://docs.rs/", "Only https"),
            ("file:///etc/passwd", "Only https"),
            ("ftp://docs.rs/", "Only https"),
            ("https://docs.rs:8443/", "usual HTTPS port"),
            ("https://docs.rs:80/", "usual HTTPS port"),
            ("https://me:@docs.rs/", "user name"),
            ("https://:secret!@docs.rs/", "user name"),
            // Every way to write a number as a host.
            ("https://127.0.0.1/", "numeric"),
            ("https://127.1/", "numeric"),
            ("https://2130706433/", "numeric"),
            ("https://0x7f.0.0.1/", "numeric"),
            ("https://0177.0.0.1/", "numeric"),
            ("https://8.8.8.8/", "numeric"),
            ("https://[::1]/", "numeric"),
            ("https://[::ffff:10.0.0.1]/", "numeric"),
            ("https://localhost/", "public internet"),
            ("https://router/", "public internet"),
            ("https://printer.local/", "public internet"),
            ("https://PRINTER.LOCAL/", "public internet"),
            ("https://printer.local./", "public internet"),
            ("https://docs.rs./", "public internet"),
            ("https://nas.home.arpa/", "public internet"),
            ("https://metadata.google.internal/", "public internet"),
            ("https://a.b.lan/", "public internet"),
        ] {
            let told = page(text).expect_err(text);
            assert!(told.contains(why), "{text}: {told}");
        }
        let long = format!("https://docs.rs/{}", "x".repeat(URL_MAX));
        assert!(page(&long).expect_err("refused").contains("longer"));
    }

    #[test]
    fn only_addresses_on_the_public_internet_are_public() {
        let ip = |text: &str| text.parse::<IpAddr>().expect(text);
        for public in [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "223.255.255.255",
            "2606:4700::1111",
            "2a00:1450::1",
            "2001:200::1",
        ] {
            assert!(is_public(ip(public)), "{public}");
        }
        for not in [
            "0.0.0.0",
            "10.1.2.3",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.168.1.1",
            "198.18.0.1",
            "198.19.255.255",
            "203.0.113.9",
            "224.0.0.251",
            "239.1.1.1",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            // IPv4 addresses inside IPv6 ones.
            "::ffff:127.0.0.1",
            "::ffff:1.1.1.1",
            "64:ff9b::a00:1",
            "2002:a00:1::",
            "2001:0:1::1",
            "2001:db8::1",
            "3fff::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "ff02::1",
            "4000::1",
        ] {
            assert!(!is_public(ip(not)), "{not}");
        }
    }

    #[test]
    fn a_device_at_home_is_near_also_with_a_public_address() {
        let near = |a: &str, b: &str| is_near(a.parse().expect(a), b.parse().expect(b));
        let ours = "2a02:8084:1:ff00::5";
        assert!(near(ours, ours));
        assert!(near("2a02:8084:1:ff12:aa::1", ours));
        assert!(!near("2a02:8084:1:fe00::1", ours));
        assert!(near("81.2.69.1", "81.2.69.1"));
        assert!(!near("81.2.69.2", "81.2.69.1"));
        assert!(!near("81.2.69.1", "192.168.1.5"));
    }

    #[test]
    fn a_site_is_a_name_and_covers_the_names_under_it() {
        assert_eq!(site("Docs.rs").as_deref(), Some("docs.rs"));
        for bad in [
            "",
            "rs",
            "*.rs",
            "docs.rs/a",
            "docs.rs:8443",
            "docs.rs:443",
            "https://docs.rs",
            "me!@docs.rs",
            "10.0.0.1",
            "nas.local",
            "docs.rs.",
            " docs.rs",
            "docs.rs?a",
            "docs.rs#a",
        ] {
            assert_eq!(site(bad), None, "{bad:?}");
        }
        assert!(is_under("docs.rs", "docs.rs"));
        assert!(is_under("a.docs.rs", "docs.rs"));
        assert!(!is_under("mydocs.rs", "docs.rs"));
        assert!(!is_under("docs.rs.evil.com", "docs.rs"));
    }
}
