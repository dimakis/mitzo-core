//! The built program, stopped as launchd and a terminal stop it.

use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};
use std::time::{Duration, Instant};

use mitzo_gateway::passphrase::PassphraseHash;

/// Starts the gateway on `port` over `database`. No kernel answers it, which
/// does not keep it from serving.
fn start(dir: &Path, port: u16, database: &str) -> Child {
    let private = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).expect("write");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        path
    };
    let hash = PassphraseHash::hash("a passphrase for this test").expect("hashes");
    let config = serde_json::json!({
        "listen": format!("127.0.0.1:{port}"),
        "kernel_socket": dir.join("kernel.sock"),
        "kernel_credential_file": private("credential", "credential"),
        "database": database,
        "passphrase_hash": hash.to_string(),
        "login_hours": 24,
    });
    Command::new(env!("CARGO_BIN_EXE_mitzo-gateway"))
        .args(["serve", "--config"])
        .arg(private("gateway.json", &config.to_string()))
        .spawn()
        .expect("starts")
}

/// Sends `child` the signal and waits for it to end. One that the signal
/// kills has no exit code, so it is not a success.
fn stopped_by(child: &mut Child, signal: &str) -> ExitStatus {
    let sent = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status()
        .expect("kill runs");
    assert!(sent.success());
    // Less than a connection attempt to the database may take.
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(status) = child.try_wait().expect("wait") {
            return status;
        }
        if Instant::now() >= deadline {
            child.kill().expect("kill");
            child.wait().expect("reap");
            panic!("still running after {signal}");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The database accepts the connection and never answers.
#[test]
fn a_signal_stops_a_gateway_that_waits_for_its_database() {
    for signal in ["-TERM", "-INT"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let silent = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = silent.local_addr().expect("address").port();
        let database = format!("host=127.0.0.1 port={port} user=x dbname=x");
        let mut child = start(dir.path(), 0, &database);
        let _connection = silent.accept().expect("connects");
        let status = stopped_by(&mut child, signal);
        assert!(status.success(), "{signal}: {status}");
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL: MITZO_GATEWAY_TEST_DATABASE"]
async fn a_signal_stops_a_serving_gateway_by_its_own_shutdown() {
    let database = std::env::var("MITZO_GATEWAY_TEST_DATABASE")
        .expect("MITZO_GATEWAY_TEST_DATABASE names the test database");
    let (c, connection) = tokio_postgres::connect(&database, tokio_postgres::NoTls)
        .await
        .expect("connects");
    tokio::spawn(connection);
    c.batch_execute("DROP SCHEMA IF EXISTS gateway CASCADE; CREATE SCHEMA gateway;")
        .await
        .expect("resets the schema");
    for signal in ["-TERM", "-INT"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let free = TcpListener::bind("127.0.0.1:0").expect("listen");
        let address = free.local_addr().expect("address");
        drop(free);
        let mut child = start(dir.path(), address.port(), &database);
        let deadline = Instant::now() + Duration::from_secs(20);
        // Held while it stops: a device's open connection does not keep it.
        let _device = loop {
            if let Ok(device) = TcpStream::connect(address) {
                break device;
            }
            if let Some(status) = child.try_wait().expect("wait") {
                panic!("ended while starting: {status}");
            }
            assert!(Instant::now() < deadline, "does not serve");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let status = stopped_by(&mut child, signal);
        assert!(status.success(), "{signal}: {status}");
    }
}
