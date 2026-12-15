//! Step R0: a start replays every durable step to the observer, in order,
//! once all of them have passed its checks, and delivers nothing from a log
//! it does not trust.

mod common;

use common::*;
use mitzo_journal::FailStop;
use mitzo_kernel::fake::{FakeBackend, FakeRandom, FakeTransport, Recorder};
use mitzo_kernel::ids::OwnerId;
use mitzo_kernel::log::DataDirLock;
use mitzo_kernel::{Kernel, Ports, StartError};

#[test]
fn a_start_replays_every_earlier_step_in_order() {
    let mut rig = Rig::new();
    rig.open();
    let before = rig.events.steps();
    assert!(before.len() >= 3, "the start's steps and the open");
    assert!(
        rig.events.replayed().is_empty(),
        "a first start replays nothing"
    );

    let rig = rig.restart().expect("restarts");
    assert_eq!(rig.events.replayed(), before);
    // The new start's own steps come after, as durable steps.
    let after = rig.events.steps();
    assert!(after.first().unwrap().0 > before.last().unwrap().0);
}

#[test]
fn an_untrusted_start_delivers_nothing() {
    let rig = Rig::new();
    let storage = rig.storage.clone();
    drop(rig);
    let observer = Recorder::default();
    let (backend, handle) = FakeBackend::new();
    let (transport, _) = FakeTransport::new();
    let mut cfg = config(ROOMY);
    // Every step of the log names another owner.
    cfg.owner = OwnerId::new("someone-else");
    let started = Kernel::start(
        storage,
        DataDirLock::simulated(),
        FailStop::isolated(),
        cfg,
        Ports {
            backend: Box::new(backend),
            observer: Box::new(observer.clone()),
            transport: Box::new(transport),
            random: Box::new(FakeRandom::default()),
            custodian: Box::new(handle.custodian()),
        },
        1_000,
    );
    assert!(matches!(started, Err(StartError::Untrusted(_))));
    assert!(observer.replayed().is_empty());
    assert!(observer.steps().is_empty());
}
