//! Named cases: each failure mode, the latch, capacity and the file device.

use mitzo_journal::sim::{FlushFault, FlushOutcome, PowerCut, SimDisk, WriteFault};
use mitzo_journal::{
    AckState, AppendError, CreateOptions, Envelope, FailStop, FlushError, Funding, Journal,
    OpenError, RecoveryError, Stage, StorageDevice, Tail, record_size, recover,
};

const CAP: u64 = 4096;

fn opts() -> CreateOptions {
    CreateOptions {
        generation: 1,
        first_seq: 0,
        capacity: CAP,
        salt: 0x0123_4567_89AB_CDEF,
        committed: 0,
    }
}

fn env(i: u8) -> Envelope {
    Envelope::new(1, vec![i; usize::from(i) + 1])
}

fn new_journal() -> (SimDisk, Journal<SimDisk>) {
    let disk = SimDisk::new();
    let j = Journal::create(disk.clone(), FailStop::isolated(), opts()).expect("create");
    (disk, j)
}

fn reopen(disk: &SimDisk) -> (Journal<SimDisk>, mitzo_journal::Recovery) {
    Journal::open(disk.clone(), FailStop::isolated()).expect("open")
}

fn payloads(rec: &mitzo_journal::Recovery) -> Vec<Envelope> {
    rec.records.iter().map(|r| r.envelope.clone()).collect()
}

#[test]
fn appends_survive_a_flush_and_a_power_cut() {
    let (disk, mut j) = new_journal();
    for i in 0..3 {
        j.append(&env(i), Funding::Reserve).expect("append");
    }
    let receipt = j.flush().expect("flush");
    assert_eq!(receipt.durable_through, 3);
    assert!(disk.stamps().contains(&receipt.stamp));
    j.append(&env(9), Funding::Reserve).expect("append");
    drop(j);
    disk.power_cut(PowerCut::DROP_ALL);
    let (_, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0), env(1), env(2)]);
    assert_eq!(rec.tail, Tail::Clean);
    // A crashed writer's last batch is unproven: nothing after it survived.
    assert!(rec.records.iter().all(|r| r.ack == AckState::Unconfirmed));
}

#[test]
fn a_later_record_proves_earlier_ones_acknowledged() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    j.append(&env(1), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    drop(j);
    let (_, rec) = reopen(&disk);
    assert_eq!(rec.acknowledged_through, 1);
    assert_eq!(rec.records[0].ack, AckState::Acknowledged);
    assert_eq!(rec.records[1].ack, AckState::Unconfirmed);
}

#[test]
fn failed_before_write_leaves_nothing_and_latches() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    disk.fail_next_write(WriteFault::BeforeWrite);
    let err = j.append(&env(1), Funding::Reserve).expect_err("injected");
    assert!(matches!(err, AppendError::Write { seq: 1, .. }));
    assert!(j.latch().is_tripped());
    let writes = disk.writes_attempted();
    assert!(matches!(
        j.append(&env(2), Funding::Reserve),
        Err(AppendError::Latched(_))
    ));
    assert!(matches!(j.flush(), Err(FlushError::Latched(_))));
    assert_eq!(
        disk.writes_attempted(),
        writes,
        "latched journal touched the device"
    );
    drop(j);
    disk.power_cut(PowerCut::DROP_ALL);
    let (_, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0)]);
    assert_eq!(rec.tail, Tail::Clean);
}

#[test]
fn a_torn_tail_is_discarded_and_scrubbed() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    j.append(&env(1), Funding::Reserve).expect("append");
    j.append(&env(2), Funding::Reserve).expect("append");
    drop(j);
    // Keep record 1 whole and 20 bytes of record 2.
    disk.power_cut(PowerCut {
        keep_writes: 1,
        tear_bytes: 20,
    });
    let (mut j, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0), env(1)]);
    let Tail::Torn {
        offset,
        debris_end,
        discarded_valid_records,
        ..
    } = rec.tail
    else {
        panic!("expected a torn tail, got {:?}", rec.tail);
    };
    assert_eq!(offset, rec.end_offset);
    // One past the last nonzero byte of the 20 that survived.
    assert!(debris_end > offset && debris_end <= offset + 20);
    assert_eq!(discarded_valid_records, 0);
    // The scrub made the tail clean; a new, shorter record cannot be followed
    // by debris.
    j.append(&Envelope::new(1, Vec::new()), Funding::Reserve)
        .expect("append");
    j.flush().expect("flush");
    drop(j);
    let (_, rec) = reopen(&disk);
    assert_eq!(rec.records.len(), 3);
    assert_eq!(rec.tail, Tail::Clean);
}

#[test]
fn a_partial_write_is_a_torn_tail() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    disk.fail_next_write(WriteFault::Partial(13));
    assert!(matches!(
        j.append(&env(1), Funding::Reserve),
        Err(AppendError::Write { .. })
    ));
    drop(j);
    // Process crash, no power cut: the page cache keeps both writes.
    let (_, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0)]);
    assert!(matches!(rec.tail, Tail::Torn { .. }));
}

#[test]
fn persisted_but_flush_reported_an_error() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    disk.fail_next_flush(FlushFault::AfterPersist);
    let err = j.flush().expect_err("injected");
    let FlushError::Device { pending, .. } = err else {
        panic!("expected a device error");
    };
    assert_eq!(pending, 0..1);
    assert_eq!(j.latch().cause().map(|c| c.stage), Some(Stage::Flush));
    assert_eq!(
        disk.flushes().last(),
        Some(&FlushOutcome::FailedAfterPersist)
    );
    drop(j);
    disk.power_cut(PowerCut::DROP_ALL);
    let (_, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0)]);
    assert_eq!(rec.records[0].ack, AckState::Unconfirmed);
}

#[test]
fn persisted_with_the_acknowledgement_lost() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    disk.fail_next_flush(FlushFault::LoseAck);
    assert!(j.flush().is_err());
    let Some(FlushOutcome::AckLost(stamp)) = disk.flushes().last().copied() else {
        panic!("expected a lost acknowledgement");
    };
    assert!(disk.stamps().contains(&stamp));
    drop(j);
    disk.power_cut(PowerCut::DROP_ALL);
    let (_, rec) = reopen(&disk);
    assert_eq!(payloads(&rec), vec![env(0)]);
    assert_eq!(rec.records[0].ack, AckState::Unconfirmed);
}

#[test]
fn flush_failed_before_persist_may_lose_the_records() {
    let (disk, mut j) = new_journal();
    j.append(&env(0), Funding::Reserve).expect("append");
    disk.fail_next_flush(FlushFault::BeforePersist);
    assert!(j.flush().is_err());
    drop(j);
    disk.power_cut(PowerCut::DROP_ALL);
    let (_, rec) = reopen(&disk);
    assert!(rec.records.is_empty());
}

#[test]
fn the_latch_is_shared_and_refuses_open() {
    let latch = FailStop::isolated();
    let disk_a = SimDisk::new();
    let disk_b = SimDisk::new();
    let mut a = Journal::create(disk_a.clone(), latch.clone(), opts()).expect("a");
    let mut b = Journal::create(disk_b.clone(), latch.clone(), opts()).expect("b");
    disk_a.fail_next_flush(FlushFault::BeforePersist);
    a.append(&env(0), Funding::Reserve).expect("append");
    assert!(a.flush().is_err());
    assert!(matches!(
        b.append(&env(0), Funding::Reserve),
        Err(AppendError::Latched(_))
    ));
    assert!(matches!(
        Journal::open(disk_b.clone(), latch.clone()),
        Err(OpenError::Latched(_))
    ));
    // Read-only recovery still works.
    let mut dev = disk_b;
    assert!(recover(&mut dev).is_ok());
}

#[test]
fn corruption_of_an_acknowledged_record_is_refused() {
    let (disk, mut j) = new_journal();
    let first = j.append(&env(5), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    j.append(&env(6), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    drop(j);
    disk.corrupt(first.offset + 34, 0x10);
    let mut dev = disk.clone();
    match recover(&mut dev) {
        Err(RecoveryError::CorruptAcknowledged {
            seq: 0,
            witness_seq: 1,
            ..
        }) => {}
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(matches!(
        Journal::open(disk, FailStop::isolated()),
        Err(OpenError::Recovery(_))
    ));
}

#[test]
fn corruption_of_the_last_record_reads_as_a_torn_tail() {
    let (disk, mut j) = new_journal();
    j.append(&env(1), Funding::Reserve).expect("append");
    let last = j.append(&env(2), Funding::Reserve).expect("append");
    j.flush().expect("flush");
    drop(j);
    disk.corrupt(last.offset + 33, 0xFF);
    let mut dev = disk;
    let rec = recover(&mut dev).expect("recover");
    assert_eq!(payloads(&rec), vec![env(1)]);
    assert!(matches!(rec.tail, Tail::Torn { .. }));
}

#[test]
fn blank_and_damaged_headers_are_refused() {
    let disk = SimDisk::new();
    let mut dev = disk.clone();
    dev.write(0, &[0u8; 128]).expect("write");
    assert!(matches!(
        recover(&mut dev),
        Err(RecoveryError::Header(
            mitzo_journal::format::HeaderError::Blank
        ))
    ));
    let (disk, j) = new_journal();
    drop(j);
    disk.corrupt(17, 1);
    let mut dev = disk;
    assert!(matches!(
        recover(&mut dev),
        Err(RecoveryError::Header(
            mitzo_journal::format::HeaderError::Checksum
        ))
    ));
}

#[test]
fn capacity_refuses_admissions_before_the_reserve() {
    let (disk, mut j) = new_journal();
    let cap = j.capacity();
    assert_eq!(cap.capacity, CAP);
    assert_eq!(cap.end, 64);
    assert_eq!(disk.durable_bytes().len() as u64, CAP, "not preallocated");
    let reserve = 1024;
    let payload = Envelope::new(1, vec![7u8; 100]);
    let size = record_size(100);
    let mut admitted = 0u64;
    loop {
        let before = j.capacity();
        match j.append(
            &payload,
            Funding::Admission {
                reserve_after: reserve,
            },
        ) {
            Ok(a) => {
                assert!(before.end + size + reserve <= before.capacity);
                assert_eq!(a.size, size);
                admitted += 1;
            }
            Err(AppendError::Capacity { needed, free, .. }) => {
                assert_eq!(needed, size + reserve);
                assert_eq!(free, before.free);
                assert!(before.end + size + reserve > before.capacity);
                break;
            }
            Err(e) => panic!("unexpected {e}"),
        }
    }
    assert_eq!(admitted, (CAP - 64 - reserve) / size);
    assert!(
        !j.latch().is_tripped(),
        "a capacity refusal is not a failure"
    );
    // The reserve still takes stop records until the device is full.
    let mut stopped = 0;
    while j.append(&payload, Funding::Reserve).is_ok() {
        stopped += 1;
    }
    assert!(stopped >= reserve / size);
    assert!(j.capacity().free < size);
    // Raising the bound preallocates more.
    let cap = j.extend(CAP * 2).expect("extend");
    assert_eq!(cap.capacity, CAP * 2);
    assert_eq!(disk.durable_bytes().len() as u64, CAP * 2);
    j.append(
        &payload,
        Funding::Admission {
            reserve_after: reserve,
        },
    )
    .expect("room again");
}

#[test]
fn every_flush_is_stamped_before_it_is_acknowledged() {
    let (disk, mut j) = new_journal();
    let a = j.append(&env(3), Funding::Reserve).expect("append");
    let r = j.flush().expect("flush");
    assert_eq!(r.stamp.dirty, Some((a.offset, a.offset + a.size)));
    let durable = disk.durable_bytes();
    let (s, e) = r.stamp.dirty.expect("dirty");
    assert_eq!(
        mitzo_journal::crc::crc32c(&durable[s as usize..e as usize]),
        r.stamp.digest
    );
    assert_eq!(disk.stamps().last(), Some(&r.stamp));
}

#[test]
fn create_refuses_a_non_empty_device_and_a_tiny_capacity() {
    let (disk, j) = new_journal();
    drop(j);
    assert!(matches!(
        Journal::create(disk, FailStop::isolated(), opts()),
        Err(OpenError::Invalid(_))
    ));
    let mut tiny = opts();
    tiny.capacity = 80;
    assert!(matches!(
        Journal::create(SimDisk::new(), FailStop::isolated(), tiny),
        Err(OpenError::Invalid(_))
    ));
}

#[cfg(unix)]
mod file {
    use super::*;
    use mitzo_journal::{FileDevice, FlushStamp, FlushWitness};
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            p.push(format!(
                "mitzo-journal-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).expect("temp dir");
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            if let Err(e) = std::fs::remove_dir_all(&self.0) {
                eprintln!("cleanup of {} failed: {e}", self.0.display());
            }
        }
    }

    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<FlushStamp>>>);

    impl FlushWitness for Log {
        fn witness(&mut self, stamp: &FlushStamp) -> std::io::Result<()> {
            self.0.lock().expect("log").push(*stamp);
            Ok(())
        }
    }

    struct Refuse;

    impl FlushWitness for Refuse {
        fn witness(&mut self, _: &FlushStamp) -> std::io::Result<()> {
            Err(std::io::Error::other("witness unavailable"))
        }
    }

    #[test]
    fn file_device_round_trip_preallocates_and_stamps() {
        let dir = TempDir::new("rt");
        let path = dir.0.join("gen-1.log");
        let log = Log::default();
        let dev = FileDevice::create_new(&path)
            .expect("create")
            .with_witness(Box::new(log.clone()));
        let mut j = Journal::create(dev, FailStop::isolated(), opts()).expect("journal");
        let meta = std::fs::metadata(&path).expect("meta");
        assert_eq!(meta.len(), CAP);
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                meta.permissions().mode() & 0o777,
                0o600,
                "the log and its salt must be owner-only"
            );
        }
        j.append(&env(4), Funding::Reserve).expect("append");
        let r = j.flush().expect("flush");
        assert_eq!(log.0.lock().expect("log").last(), Some(&r.stamp));
        drop(j);
        assert!(
            FileDevice::create_new(&path).is_err(),
            "create_new overwrote"
        );
        let (_, rec) = Journal::open(FileDevice::open(&path).expect("open"), FailStop::isolated())
            .expect("reopen");
        assert_eq!(payloads(&rec), vec![env(4)]);
        let mut ro = FileDevice::open_read_only(&path).expect("ro");
        assert_eq!(recover(&mut ro).expect("recover").records.len(), 1);
        assert!(ro.write(0, b"x").is_err());
    }

    #[test]
    fn a_read_only_device_is_refused_without_latching() {
        let dir = TempDir::new("ro");
        let path = dir.0.join("gen-1.log");
        let dev = FileDevice::create_new(&path).expect("create");
        drop(Journal::create(dev, FailStop::isolated(), opts()).expect("journal"));
        let latch = FailStop::isolated();
        let mut ro = FileDevice::open_read_only(&path).expect("ro");
        assert!(ro.is_read_only());
        assert!(ro.flush().is_err(), "a read-only flush must fail");
        assert!(matches!(
            Journal::open(ro, latch.clone()),
            Err(OpenError::Invalid(_))
        ));
        assert!(!latch.is_tripped());
        let ro = FileDevice::open_read_only(&dir.0.join("gen-2.log"));
        assert!(ro.is_err(), "read-only open never creates");
    }

    #[test]
    fn random_salts_differ() {
        let a = mitzo_journal::random_salt().expect("salt");
        let b = mitzo_journal::random_salt().expect("salt");
        assert_ne!(a, b);
    }

    #[test]
    fn a_failing_witness_fails_the_flush_and_latches() {
        let dir = TempDir::new("wit");
        let path = dir.0.join("gen-1.log");
        let dev = FileDevice::create_new(&path)
            .expect("create")
            .with_witness(Box::new(Refuse));
        let latch = FailStop::isolated();
        assert!(matches!(
            Journal::create(dev, latch.clone(), opts()),
            Err(OpenError::Device {
                stage: Stage::Flush,
                ..
            })
        ));
        assert!(latch.is_tripped());
    }
}
