//! The one follower of the kernel's log (`src/follow.rs`), and what a
//! device's stream is told of the kernel while it waits. Its users' own
//! tests cover the rest.

use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc;

use mitzo_client_events::{After, Cursor};

use super::*;
use crate::follow::{Follow, Next};

/// A kernel reached through `rig`'s server, once `ready` lets it.
fn kernel_behind(
    rig: &Rig,
    ready: impl Fn() -> std::io::Result<()> + Send + Sync + 'static,
) -> Kernel {
    let server = rig.server.clone();
    Kernel::with_timing(
        Arc::new(move || {
            ready()?;
            let (ours, theirs) = UnixStream::pair()?;
            server.attach(theirs)?;
            Ok(ours)
        }),
        OWNER_SECRET.into(),
        Arc::new(|_| {}),
        TIMING,
    )
}

/// A wait dropped in the middle of a read loses nothing: the next one goes on
/// with the same read, and what follows comes once and in order.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_dropped_during_a_read_loses_nothing() {
    let rig = Rig::new();
    rig.open_session("1");
    // The read cannot answer until `held` is dropped.
    let (held, wait) = mpsc::channel::<()>();
    let (wait, reads) = (Mutex::new(wait), Arc::new(AtomicUsize::new(0)));
    let connects = reads.clone();
    let kernel = kernel_behind(&rig, move || {
        connects.fetch_add(1, Ordering::SeqCst);
        let _ = wait.lock().unwrap().recv();
        Ok(())
    });
    let mut log = Follow::new(&kernel, None, "test");
    let mut after = After::Start;
    for _ in 0..3 {
        let next = tokio::time::timeout(Duration::from_millis(20), log.next(after)).await;
        assert!(next.is_err(), "{next:?}");
        assert!(log.reading());
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1, "one read, not one a wait");
    drop(held);
    let Next::Page(page) = log.next(after).await else {
        panic!("no page");
    };
    let mut got: Vec<_> = page.events.iter().map(|e| e.position).collect();
    after = page.next.into();
    assert!(!log.reading(), "at the head");

    // And so it goes on, live and through the subscription's start, with
    // every wait dropped that is not over at once.
    let pump = kernel.start_subscription().unwrap();
    let until = std::time::Instant::now() + WAIT;
    for session in ["2", "3", "4"] {
        rig.open_session(session);
        while After::from(Cursor::At(rig.source.all().last().unwrap().position)) != after {
            assert!(std::time::Instant::now() < until, "stuck after {after:?}");
            let next = tokio::time::timeout(Duration::from_micros(50), log.next(after)).await;
            let events = match next {
                Ok(Next::Page(page)) => page.events,
                Ok(Next::Live(events)) => events.to_vec(),
                Ok(Next::Behind) | Err(_) => continue,
                Ok(other) => panic!("{other:?}"),
            };
            for e in events {
                if Cursor::At(e.position) > Cursor::At(*got.last().unwrap()) {
                    got.push(e.position);
                    after = After::Cursor(e.position);
                }
            }
        }
    }
    pump.stop();
    let all: Vec<_> = rig.source.all().iter().map(|e| e.position).collect();
    assert_eq!(got, all);
}

/// A device that was told the kernel cannot be reached is told when it can.
#[tokio::test(flavor = "multi_thread")]
async fn a_stream_opened_while_the_kernel_is_down_says_when_it_is_back() {
    let mut rig = Rig::new();
    let up = Arc::new(AtomicBool::new(false));
    let is_up = up.clone();
    let kernel = kernel_behind(&rig, move || {
        let up = is_up.load(Ordering::SeqCst);
        up.then_some(())
            .ok_or_else(|| std::io::Error::other("down"))
    });
    let own = rig.pump.replace(kernel.start_subscription().unwrap());
    own.expect("the rig's own subscription").stop();
    rig.app = Arc::new(App::new(
        kernel,
        memory_logins(),
        PassphraseHash::hash_with(PASSPHRASE, 1_000).unwrap(),
        24,
        Arc::new(|_| {}),
    ));
    let cookie = rig.sign_in().await;
    let mut stream = rig.events(Some(&cookie), "start", None).await;
    // The status as the stream opens, and again once its read has failed: now
    // it waits.
    for _ in 0..2 {
        let e = stream.next().await.expect("the stream is open");
        assert_eq!(e.event, "status", "{e:?}");
    }
    up.store(true, Ordering::SeqCst);
    loop {
        let e = stream.next().await.expect("the stream is open");
        assert_eq!(e.event, "status", "{e:?}");
        if e.data.contains("\"connected\"") {
            break;
        }
    }
}
