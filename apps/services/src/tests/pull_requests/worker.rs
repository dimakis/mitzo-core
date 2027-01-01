//! The watch as a named service, and the working copies as the gateway says
//! them: a test speaks the gateway's side of the channel. What the gateway says
//! is tested in `apps/gateway/src/tests/services.rs`.

use mitzo_client_transport::state::SessionStateName;

use super::watch::{CREDENTIAL, Hub, with_checks};
use super::*;
use crate::pull_requests::{Copies, Gateway, NoPushes, NotYet, Parts, service_name};
use crate::tests::channel::Rig as Channel;

/// The sessions whose copies there are, each with its repository.
async fn open(copies: &Gateway) -> Result<Vec<(u64, String)>, String> {
    let open = copies.open().await?.into_iter();
    Ok(open
        .map(|c| (c.session.0, c.repository.to_string()))
        .collect())
}

/// They are known only while the gateway is connected and has said them, and
/// are always all that it said, less those of sessions that are closed.
#[tokio::test]
async fn the_copies_are_those_of_sessions_that_are_not_closed() {
    use SessionStateName::{Abandoned, Closed, Open, Stopping, Unavailable};
    let rig = Channel::new();
    let copies = Gateway::new(rig.channel.clone(), rig.store.clone());
    open(&copies).await.expect_err("no gateway");
    let mut gateway = rig.gateway().await;
    open(&copies).await.expect_err("it has not said");

    // A session that is not known has just been opened.
    let of = |session: u64| (session, "example/project");
    let said: Vec<_> = (1..=6).map(of).collect();
    gateway.copies(1, &said).await;
    let states = [
        (1, Open),
        (2, Closed),
        (3, Stopping),
        (4, Abandoned),
        (5, Unavailable),
    ];
    gateway.states(1, &states).await;
    let named = |sessions: &[u64]| -> Vec<(u64, String)> {
        let named = sessions.iter().map(|s| of(*s));
        named.map(|(s, on)| (s, on.to_owned())).collect()
    };
    assert_eq!(open(&copies).await, Ok(named(&[1, 3, 5, 6])));

    // A later set takes the place of an earlier one.
    gateway.copies(2, &[of(5), (7, "Example/Other")]).await;
    let mut now = named(&[5]);
    now.push((7, "example/other".to_owned()));
    assert_eq!(open(&copies).await, Ok(now));

    // What the next connection says may be something else.
    drop(gateway);
    rig.until(|s| !s.connected).await;
    open(&copies).await.expect_err("the gateway has gone");
    let _gateway = rig.gateway().await;
    open(&copies).await.expect_err("it has not said");
}

/// The named service watches what the gateway says, and reports that it does
/// not know while the gateway is not there. It starts and stops as the others
/// do.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_runs_as_a_named_service() {
    let rig = Channel::new();
    let dir = tempfile::tempdir().expect("tempdir");
    let hub = Arc::new(Hub::default());
    hub.put(&repository(), 1, with_checks(&commit('a'), &[]));
    let credential = secret_file(dir.path(), "github", CREDENTIAL);
    let parts = Parts {
        github: Github::new(hub, Credential::at(credential)),
        copies: Arc::new(Gateway::new(rig.channel.clone(), rig.store.clone())),
        pushes: Arc::new(NoPushes),
        wakes: Arc::new(NotYet),
    };
    let registry = Registry::new(
        &test_config(std::path::Path::new("/nowhere"), &[]),
        Timing::test(),
        rig.store.clone(),
        tokio::runtime::Handle::current(),
        Arc::new(|_| {}),
    )
    .with_pull_requests(parts, Timing::test());
    let name = service_name();
    let status = || registry.status(&name).expect("it is there");
    let stop = || {
        tokio::task::block_in_place(|| registry.stop(&name)).expect("stops");
        assert!(!status().running);
    };
    // Runs it for one round, until `seen`.
    let run = async |seen: &dyn Fn(&crate::feed::Status, usize) -> bool| {
        registry.start(&name).expect("starts");
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let watched = rig.store.pull_requests().await.expect("the store answers");
            let pulls = watched.iter().map(|w| w.pulls.len()).sum();
            if seen(&status(), pulls) {
                break;
            }
            assert!(Instant::now() < deadline, "{:?} {watched:?}", status());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        stop();
    };
    assert!(!status().running);
    run(&|status, _| {
        let error = status.last_error.as_deref().unwrap_or_default();
        error.starts_with("working_copies_unknown")
    })
    .await;
    let mut gateway = rig.gateway().await;
    gateway.copies(1, &[(7, "example/project")]).await;
    run(&|_, pulls| pulls == 1).await;
    gateway.states(1, &[(7, SessionStateName::Closed)]).await;
    run(&|_, pulls| pulls == 0).await;
}

/// The configuration names the credential's file, which is not read at the
/// start.
#[test]
fn the_watch_is_configured_with_a_credential_of_its_own() {
    let dir = tempfile::tempdir().expect("tempdir");
    let secret = secret_file(dir.path(), "gateway", "the-gateways-secret");
    let load = |services: &[(&str, PathBuf)], gateway: bool, file: &str| {
        let text = config_json(std::path::Path::new("/tmp/feed.sock"), services);
        let mut config: Value = serde_json::from_str(&text).expect("JSON");
        if gateway {
            config["gateway"] = json!({"socket": "/tmp/c.sock", "credential_file": secret});
        }
        config["pull_requests"] = json!({"credential_file": file});
        load_config(dir.path(), &config.to_string())
    };
    let there = "/nowhere/github";
    let cfg = load(&[], true, there).expect("loads");
    assert!(cfg.pull_requests.is_some());
    for (services, gateway, file, why) in [
        (&[][..], true, "github", "absolute"),
        (&[], false, there, "gateway"),
        (&[("pr-watch", secret.clone())], true, there, "name"),
    ] {
        let err = load(services, gateway, file).expect_err(why);
        assert!(err.contains(why), "{err}");
    }
}
