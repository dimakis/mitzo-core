//! TLS to servers on the internet, verified against the public roots.

use std::sync::Arc;

use tokio_rustls::TlsConnector;

/// Makes a connector. It shows no client certificate, and takes only a
/// server whose certificate the public roots vouch for.
pub(crate) fn connector() -> Result<TlsConnector, String> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        mitzo_crypto_provider::tls_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| format!("tls: {e}"))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}
