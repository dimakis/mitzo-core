//! The gateway's listener: HTTP on `listen`, over TLS when the
//! configuration has a certificate.
//!
//! It sets no limit on how long a device's connection may stay idle, so an
//! event stream and a kept-alive connection last until the device, the
//! handler or a shutdown ends them. A TLS handshake has ten seconds.

use std::io;
use std::net::SocketAddr;

use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use mitzo_gateway::config::TlsFiles;

/// Stops the listener, from another task.
pub type Handle = axum_server::Handle<SocketAddr>;

/// The certificate and key in `files`, under the process's default TLS
/// provider: TLS 1.2 and 1.3, offering HTTP/2 and HTTP/1.1.
pub async fn load_tls(files: &TlsFiles) -> io::Result<RustlsConfig> {
    RustlsConfig::from_pem_file(&files.cert, &files.key).await
}

/// Serves `app` on `listen` until `handle` is shut down, which closes every
/// open connection.
pub async fn serve(
    listen: SocketAddr,
    tls: Option<RustlsConfig>,
    handle: Handle,
    app: Router,
) -> io::Result<()> {
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        Some(tls) => {
            axum_server::bind_rustls(listen, tls)
                .handle(handle)
                .serve(service)
                .await
        }
        None => {
            axum_server::bind(listen)
                .handle(handle)
                .serve(service)
                .await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use axum::body::{Body, Bytes};
    use axum::extract::ConnectInfo;
    use axum::routing::get;
    use mitzo_crypto_provider::rcgen;
    use rustls::pki_types::{CertificateDer, ServerName};
    use rustls::version::{TLS12, TLS13};
    use rustls::{NamedGroup, SupportedProtocolVersion};
    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
    use tokio::net::TcpStream;
    use tokio::sync::mpsc;
    use tokio::task::JoinHandle;
    use tokio_rustls::TlsConnector;
    use tokio_rustls::client::TlsStream;
    use tokio_stream::StreamExt;
    use tokio_stream::wrappers::ReceiverStream;

    use super::*;

    /// Longer than any step here takes; it only ends a test that hangs.
    const HANG: Duration = Duration::from_secs(20);

    struct Running {
        addr: SocketAddr,
        handle: Handle,
        served: JoinHandle<io::Result<()>>,
        /// What the `/stream` response sends next.
        stream: mpsc::Sender<&'static str>,
        ca: CertificateDer<'static>,
    }

    /// The listener on a free loopback port. `/` answers with the address the
    /// request came from; `/stream` is one response without an end.
    async fn start(tls: bool) -> Running {
        static PROVIDER: OnceLock<()> = OnceLock::new();
        PROVIDER.get_or_init(|| mitzo_crypto_provider::install_default().unwrap());

        let ca_key = rcgen::KeyPair::generate().unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let issuer = rcgen::Issuer::from_params(&ca_params, &ca_key);
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        let config = if tls {
            let dir = tempfile::tempdir().unwrap();
            let files = TlsFiles {
                cert: dir.path().join("cert.pem"),
                key: dir.path().join("key.pem"),
            };
            std::fs::write(&files.cert, cert.pem()).unwrap();
            std::fs::write(&files.key, key.serialize_pem()).unwrap();
            Some(load_tls(&files).await.unwrap())
        } else {
            None
        };

        let (stream, rx) = mpsc::channel(4);
        let rx = Arc::new(std::sync::Mutex::new(Some(rx)));
        let app = Router::new()
            .route(
                "/",
                get(|ConnectInfo(from): ConnectInfo<SocketAddr>| async move { from.to_string() }),
            )
            .route(
                "/stream",
                get(move || {
                    let rx = rx.lock().unwrap().take().expect("one stream per test");
                    async move {
                        Body::from_stream(ReceiverStream::new(rx).map(Ok::<&str, Infallible>))
                    }
                }),
            );
        let handle = Handle::new();
        let served = tokio::spawn(serve(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            config,
            handle.clone(),
            app,
        ));
        let addr = handle.listening().await.expect("the listener is bound");
        Running {
            addr,
            handle,
            served,
            stream,
            ca: ca.der().clone(),
        }
    }

    async fn tls_connect(
        to: &Running,
        version: &'static SupportedProtocolVersion,
        alpn: &[&[u8]],
    ) -> TlsStream<TcpStream> {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(to.ca.clone()).unwrap();
        let provider = Arc::new(mitzo_crypto_provider::tls_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[version])
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
        let tcp = TcpStream::connect(to.addr).await.unwrap();
        TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap()
    }

    async fn send(io: &mut (impl AsyncWrite + Unpin), path: &str) {
        let request = format!("GET {path} HTTP/1.1\r\nhost: localhost\r\n\r\n");
        io.write_all(request.as_bytes()).await.unwrap();
        io.flush().await.unwrap();
    }

    /// Reads until `end` has arrived, and returns everything read.
    async fn read_until(io: &mut (impl AsyncRead + Unpin), end: &str) -> String {
        let mut got = Vec::new();
        tokio::time::timeout(HANG, async {
            while !String::from_utf8_lossy(&got).contains(end) {
                assert_ne!(
                    io.read_buf(&mut got).await.unwrap(),
                    0,
                    "closed before {end:?}"
                );
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no {end:?}"));
        String::from_utf8(got).unwrap()
    }

    /// Waits for the listener to hold `n` connections.
    async fn connections(handle: &Handle, n: usize) {
        tokio::time::timeout(HANG, async {
            while handle.connection_count() != n {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{} connections, not {n}", handle.connection_count()));
    }

    /// Moves the clock on by `by`, for the timers of open connections.
    async fn pass(by: Duration) {
        tokio::time::pause();
        tokio::time::advance(by).await;
        tokio::time::resume();
        // Lets connections whose timer fired close.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    #[tokio::test]
    async fn serves_http_1_and_2_over_tls_1_2_and_1_3() {
        let server = start(true).await;
        for version in [&TLS12, &TLS13] {
            let mut io = tls_connect(&server, version, &[b"http/1.1"]).await;
            let from = io.get_ref().0.local_addr().unwrap().to_string();
            assert_eq!(io.get_ref().1.protocol_version(), Some(version.version));
            assert_eq!(io.get_ref().1.alpn_protocol(), Some(b"http/1.1".as_slice()));
            send(&mut io, "/").await;
            let answer = read_until(&mut io, &from).await;
            assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");

            let io = tls_connect(&server, version, &[b"h2", b"http/1.1"]).await;
            let from = io.get_ref().0.local_addr().unwrap().to_string();
            assert_eq!(io.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
            if *version == TLS13 {
                // The process's default provider, hybrid group first.
                assert_eq!(
                    io.get_ref()
                        .1
                        .negotiated_key_exchange_group()
                        .map(|g| g.name()),
                    Some(NamedGroup::X25519MLKEM768)
                );
            }
            let (mut client, connection) = h2::client::handshake(io).await.unwrap();
            let connection = tokio::spawn(connection);
            let request = http::Request::get("https://localhost/").body(()).unwrap();
            let (answer, _) = client.send_request(request, true).unwrap();
            let mut answer = answer.await.unwrap();
            assert_eq!(answer.status(), 200);
            let body: Bytes = answer.body_mut().data().await.unwrap().unwrap();
            assert_eq!(body, from);
            connection.abort();
        }
    }

    #[tokio::test]
    async fn a_tls_listener_answers_no_plain_request() {
        let server = start(true).await;
        let mut io = TcpStream::connect(server.addr).await.unwrap();
        send(&mut io, "/").await;
        let mut got = Vec::new();
        // A reset is as good as an end; what matters is what arrived.
        let _ = tokio::time::timeout(HANG, io.read_to_end(&mut got))
            .await
            .expect("the connection is closed");
        assert!(!got.starts_with(b"HTTP/"), "{got:?}");
    }

    #[tokio::test]
    async fn a_handshake_has_ten_seconds() {
        let server = start(true).await;
        let _stalled = TcpStream::connect(server.addr).await.unwrap();
        connections(&server.handle, 1).await;
        pass(Duration::from_secs(8)).await;
        assert_eq!(server.handle.connection_count(), 1);
        pass(Duration::from_secs(3)).await;
        connections(&server.handle, 0).await;
    }

    #[tokio::test]
    async fn a_quiet_connection_is_kept() {
        let server = start(false).await;
        let mut idle = TcpStream::connect(server.addr).await.unwrap();
        let from = idle.local_addr().unwrap().to_string();
        send(&mut idle, "/").await;
        read_until(&mut idle, &from).await;
        let mut events = TcpStream::connect(server.addr).await.unwrap();
        send(&mut events, "/stream").await;
        server.stream.send("first").await.unwrap();
        read_until(&mut events, "first").await;

        pass(Duration::from_secs(3600)).await;

        server.stream.send("second").await.unwrap();
        read_until(&mut events, "second").await;
        send(&mut idle, "/").await;
        read_until(&mut idle, &from).await;
    }

    #[tokio::test]
    async fn a_shutdown_ends_open_streams_and_handshakes() {
        let server = start(true).await;
        let mut events = tls_connect(&server, &TLS13, &[b"http/1.1"]).await;
        send(&mut events, "/stream").await;
        server.stream.send("first").await.unwrap();
        read_until(&mut events, "first").await;
        let mut stalled = TcpStream::connect(server.addr).await.unwrap();
        connections(&server.handle, 2).await;

        server.handle.shutdown();

        // Well inside the ten seconds the stalled handshake would have.
        let soon = Duration::from_secs(5);
        tokio::time::timeout(soon, server.served)
            .await
            .expect("the listener stops")
            .unwrap()
            .unwrap();
        tokio::time::timeout(soon, async {
            let mut rest = Vec::new();
            // Cut off, so an unclean end of the TLS stream is expected.
            let _ = events.read_to_end(&mut rest).await;
            let _ = stalled.read_to_end(&mut rest).await;
        })
        .await
        .expect("both connections are closed");
        assert!(TcpStream::connect(server.addr).await.is_err());
    }
}
