//! The session's certificate authority: the only authority the session's
//! clients trust for the network profiles' hosts (kernel note §4.7, E2).
//!
//! - Made for one relay launch. Its key never leaves the relay's memory;
//!   only its certificate is written into the session, for `SSL_CERT_FILE`,
//!   `GIT_SSL_CAINFO` and `NODE_EXTRA_CA_CERTS`.
//! - Name-constrained to the profiles' domains and limited to path length
//!   0, so even if the certificate were trusted elsewhere it could vouch for
//!   nothing else. gh, git and npm all enforce the constraint (E2).
//! - One leaf for each host the relay ends TLS for, made on first use.

use mitzo_crypto_provider::rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, KeyPair, KeyUsagePurpose, NameConstraints,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Why the authority or a leaf could not be made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaError {
    /// Key generation or signing failed.
    Generate,
    /// A host outside the authority's name constraint.
    HostNotPermitted,
    /// The TLS configuration for a leaf could not be built.
    Tls,
}

impl CaError {
    pub fn code(self) -> &'static str {
        match self {
            CaError::Generate => "ca_generate_failed",
            CaError::HostNotPermitted => "ca_host_not_permitted",
            CaError::Tls => "ca_tls_config_failed",
        }
    }
}

impl std::fmt::Display for CaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for CaError {}

/// A per-session, name-constrained certificate authority.
pub struct SessionCa {
    cert: mitzo_crypto_provider::rcgen::Certificate,
    key: KeyPair,
    pem: String,
    permitted: Vec<String>,
    lifetime: Duration,
    leaves: Mutex<HashMap<String, Arc<rustls::ServerConfig>>>,
}

impl std::fmt::Debug for SessionCa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCa")
            .field("permitted", &self.permitted)
            .field("lifetime", &self.lifetime)
            .finish_non_exhaustive()
    }
}

/// Whether `host` is `domain` or a subdomain of it, as a DNS name
/// constraint is read (RFC 5280 §4.2.1.10).
fn within(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

impl SessionCa {
    /// Make an authority valid for `lifetime` from now, permitted to
    /// vouch only for `domains` and their subdomains.
    pub fn generate(domains: &[&str], lifetime: Duration) -> Result<SessionCa, CaError> {
        let key = KeyPair::generate().map_err(|_| CaError::Generate)?;
        let mut params =
            CertificateParams::new(Vec::<String>::new()).map_err(|_| CaError::Generate)?;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, "mitzo-relay session authority");
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.name_constraints = Some(NameConstraints {
            permitted_subtrees: domains
                .iter()
                .map(|d| GeneralSubtree::DnsName((*d).to_string()))
                .collect(),
            excluded_subtrees: Vec::new(),
        });
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + lifetime;
        let cert = params.self_signed(&key).map_err(|_| CaError::Generate)?;
        let pem = cert.pem();
        Ok(SessionCa {
            cert,
            key,
            pem,
            permitted: domains.iter().map(|d| d.to_string()).collect(),
            lifetime,
            leaves: Mutex::new(HashMap::new()),
        })
    }

    /// The authority's certificate, for the session to trust. Not secret.
    pub fn certificate_pem(&self) -> &str {
        &self.pem
    }

    /// The authority's certificate in DER.
    pub fn certificate_der(&self) -> rustls::pki_types::CertificateDer<'static> {
        self.cert.der().clone()
    }

    /// The TLS configuration that presents a leaf for `host`, made on first
    /// use. Only HTTP/1.1 is offered.
    pub(crate) fn server_config(&self, host: &str) -> Result<Arc<rustls::ServerConfig>, CaError> {
        if !self.permitted.iter().any(|d| within(host, d)) {
            return Err(CaError::HostNotPermitted);
        }
        let mut leaves = self.leaves.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(c) = leaves.get(host) {
            return Ok(c.clone());
        }
        let leaf_key = KeyPair::generate().map_err(|_| CaError::Generate)?;
        let mut params =
            CertificateParams::new(vec![host.to_string()]).map_err(|_| CaError::Generate)?;
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let now = time::OffsetDateTime::now_utc();
        params.not_before = now - time::Duration::minutes(5);
        params.not_after = now + self.lifetime;
        let leaf = params
            .signed_by(&leaf_key, &self.cert, &self.key)
            .map_err(|_| CaError::Generate)?;
        let key_der = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
        );
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            mitzo_crypto_provider::tls_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| CaError::Tls)?
        .with_no_client_auth()
        .with_single_cert(vec![leaf.der().clone(), self.cert.der().clone()], key_der)
        .map_err(|_| CaError::Tls)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let config = Arc::new(config);
        leaves.insert(host.to_string(), config.clone());
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_only_for_permitted_names() {
        let ca = SessionCa::generate(&["github.com"], Duration::from_secs(3600)).unwrap();
        assert!(
            ca.certificate_pem()
                .starts_with("-----BEGIN CERTIFICATE-----")
        );
        assert!(ca.server_config("github.com").is_ok());
        assert!(ca.server_config("api.github.com").is_ok());
        for host in [
            "evil.example.com",
            "notgithub.com",
            "github.com.evil.example",
        ] {
            assert_eq!(
                ca.server_config(host).err(),
                Some(CaError::HostNotPermitted),
                "{host}"
            );
        }
        // A leaf is made once per host.
        let a = ca.server_config("github.com").unwrap();
        let b = ca.server_config("github.com").unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    #[test]
    fn each_launch_has_its_own_authority() {
        let a = SessionCa::generate(&["github.com"], Duration::from_secs(60)).unwrap();
        let b = SessionCa::generate(&["github.com"], Duration::from_secs(60)).unwrap();
        assert_ne!(a.certificate_pem(), b.certificate_pem());
    }
}
