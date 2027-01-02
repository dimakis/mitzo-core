//! Generations and rotation: named cases and a seeded property test with
//! faults at every step of a rotation.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use mitzo_journal::sim::{FlushFault, NameFault, PowerCut, SimDisk, SimStorage, WriteFault};
use mitzo_journal::{
    AckState, Envelope, FailStop, FlushStamp, Funding, RotationView, Storage, StorageDevice, Store,
    StoreError, generation_name,
};

const CAP: u64 = 4096;

fn env(i: u8) -> Envelope {
    Envelope::new(2, vec![i; usize::from(i % 50) + 1])
}

fn carry(envs: Vec<Envelope>) -> impl FnMut(&RotationView) -> Result<Vec<Envelope>, String> {
    move |_| Ok(envs.clone())
}

fn payloads(rec: &mitzo_journal::Recovery) -> Vec<Envelope> {
    rec.records.iter().map(|r| r.envelope.clone()).collect()
}

fn new_store() -> (SimStorage, Store<SimStorage>) {
    let dir = SimStorage::new();
    let store = Store::create(dir.clone(), FailStop::isolated(), CAP).expect("create");
    (dir, store)
}

fn reopen(dir: &SimStorage) -> (Store<SimStorage>, mitzo_journal::StoreRecovery) {
    Store::open(dir.clone(), FailStop::isolated()).expect("open")
}

/// What was read of a store's devices: each read's offset and length.
type Reads = Rc<RefCell<Vec<(u64, usize)>>>;

/// A store's directory, or a device of it, that notes every read.
struct Watched<T>(T, Reads);

impl Storage for Watched<SimStorage> {
    type Device = Watched<SimDisk>;

    fn list(&mut self) -> io::Result<Vec<String>> {
        self.0.list()
    }
    fn create(&mut self, name: &str) -> io::Result<Self::Device> {
        Ok(Watched(self.0.create(name)?, self.1.clone()))
    }
    fn open(&mut self, name: &str) -> io::Result<Self::Device> {
        Ok(Watched(self.0.open(name)?, self.1.clone()))
    }
    fn open_read_only(&mut self, name: &str) -> io::Result<Self::Device> {
        Ok(Watched(self.0.open_read_only(name)?, self.1.clone()))
    }
    fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        self.0.rename(from, to)
    }
    fn remove(&mut self, name: &str) -> io::Result<()> {
        self.0.remove(name)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.0.sync()
    }
}

impl StorageDevice for Watched<SimDisk> {
    fn write(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.0.write(offset, bytes)
    }
    fn flush(&mut self) -> io::Result<FlushStamp> {
        self.0.flush()
    }
    fn read(&mut self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        self.1.borrow_mut().push((offset, buf.len()));
        self.0.read(offset, buf)
    }
    fn length(&mut self) -> io::Result<u64> {
        self.0.length()
    }
    fn is_read_only(&self) -> bool {
        self.0.is_read_only()
    }
}

/// An open reads every byte of the current generation, in order and once,
/// and never much of it at a time: what it costs in time and memory must not
/// be a multiple of the capacity.
#[test]
fn an_open_reads_the_current_generation_once_a_piece_at_a_time() {
    const CAPACITY: u64 = 5 << 20;
    let dir = SimStorage::new();
    let mut store = Store::create(dir.clone(), FailStop::isolated(), CAPACITY).expect("create");
    // Past the first piece, with a record across its edge.
    for i in 0..30 {
        let env = Envelope::new(2, vec![i + 1; 50_001]);
        store
            .journal()
            .append(&env, Funding::Reserve)
            .expect("append");
    }
    store.journal().flush().expect("flush");
    drop(store);

    let reads = Reads::default();
    let (_, rec) = Store::open(Watched(dir, reads.clone()), FailStop::isolated()).expect("open");
    assert_eq!(rec.current.records.len(), 30);
    let mut next = 0;
    for &(offset, len) in reads.borrow().iter() {
        assert_eq!(offset, next, "read twice, or passed over");
        assert!(len <= 1 << 20, "{len} bytes at once");
        next += len as u64;
    }
    assert_eq!(next, CAPACITY);
}

#[test]
fn rotation_carries_records_and_keeps_the_previous_generation_read_only() {
    let (dir, mut store) = new_store();
    let j = store.journal();
    j.append(&env(1), Funding::Reserve).expect("append");
    j.append(&env(2), Funding::Reserve).expect("append");
    let mut seen = None;
    let rotated = store
        .rotate(
            &mut |v: &RotationView| {
                seen = Some(*v);
                Ok(vec![env(9)])
            },
            CAP,
        )
        .expect("rotate");
    let view = seen.expect("policy called");
    assert_eq!((view.generation, view.next_seq), (1, 2));
    assert_eq!(
        (rotated.generation, rotated.first_seq, rotated.carried),
        (2, 2, 1)
    );
    store
        .journal()
        .append(&env(3), Funding::Reserve)
        .expect("append");
    store.journal().flush().expect("flush");
    drop(store);
    dir.power_cut(0, PowerCut::DROP_ALL);
    let (store, rec) = reopen(&dir);
    assert_eq!(store.generation(), 2);
    assert_eq!(store.previous_generation(), Some(1));
    let prev = rec.previous.expect("previous");
    assert_eq!(payloads(&prev), vec![env(1), env(2)]);
    assert!(prev.records.iter().all(|r| r.ack == AckState::Acknowledged));
    assert_eq!(payloads(&rec.current), vec![env(9), env(3)]);
    assert_eq!(rec.current.first_seq, 2);
    assert_eq!(rec.current.records[0].ack, AckState::Acknowledged);
    // The previous generation is never opened for writing.
    let mut ro = SimStorage::open_read_only(&mut dir.clone(), &generation_name(1)).expect("ro");
    assert!(ro.write(0, b"x").is_err());
}

#[test]
fn a_refusing_policy_changes_nothing() {
    let (dir, mut store) = new_store();
    store
        .journal()
        .append(&env(1), Funding::Reserve)
        .expect("append");
    let names = dir.names();
    let err = store
        .rotate(
            &mut |_: &RotationView| Err("operations still dispatching".into()),
            CAP,
        )
        .expect_err("refused");
    assert!(matches!(err, StoreError::Refused(ref r) if r.contains("dispatching")));
    assert_eq!(dir.names(), names);
    assert_eq!(store.generation(), 1);
    assert!(!store.journal().latch().is_tripped());
    store
        .journal()
        .append(&env(2), Funding::Reserve)
        .expect("still writable");
}

#[test]
fn carried_records_must_fit() {
    let (_dir, mut store) = new_store();
    let big = Envelope::new(1, vec![0u8; 200]);
    let err = store
        .rotate(&mut carry(vec![big]), 128)
        .expect_err("too large");
    assert!(matches!(err, StoreError::CarryTooLarge { .. }));
    assert_eq!(store.generation(), 1);
}

#[test]
fn a_failure_before_the_rename_leaves_the_old_generation_current() {
    for fault in ["create", "write", "flush", "rename"] {
        let (dir, mut store) = new_store();
        store
            .journal()
            .append(&env(1), Funding::Reserve)
            .expect("append");
        store.journal().flush().expect("flush");
        match fault {
            "create" => dir.fail_next(NameFault::Create),
            "rename" => dir.fail_next(NameFault::Rename),
            "write" => dir.arm_next_disk(Some(WriteFault::Partial(10)), None),
            _ => dir.arm_next_disk(None, Some(FlushFault::BeforePersist)),
        }
        assert!(
            store.rotate(&mut carry(vec![env(5)]), CAP).is_err(),
            "{fault}"
        );
        // A failed create changed nothing; everything after it is uncertain.
        assert_eq!(
            store.journal().latch().is_tripped(),
            fault != "create",
            "{fault}"
        );
        drop(store);
        dir.power_cut(0, PowerCut::DROP_ALL);
        let (store, rec) = reopen(&dir);
        assert_eq!(store.generation(), 1, "{fault}");
        assert_eq!(payloads(&rec.current), vec![env(1)], "{fault}");
        assert!(
            dir.names().iter().all(|n| n.ends_with(".log")),
            "{fault}: uncommitted generation left behind: {:?}",
            dir.names()
        );
    }
}

#[test]
fn the_rename_is_the_commit_point() {
    // keep_ops counts unsynced namespace changes: create tmp, then rename.
    for (keep_ops, committed) in [(0, false), (1, false), (2, true)] {
        let (dir, mut store) = new_store();
        store
            .journal()
            .append(&env(1), Funding::Reserve)
            .expect("append");
        dir.fail_next(NameFault::SyncBeforePersist);
        assert!(store.rotate(&mut carry(vec![env(7)]), CAP).is_err());
        assert!(store.journal().latch().is_tripped());
        drop(store);
        dir.power_cut(keep_ops, PowerCut::DROP_ALL);
        let (store, rec) = reopen(&dir);
        if committed {
            assert_eq!(store.generation(), 2);
            assert_eq!(payloads(&rec.current), vec![env(7)]);
            assert_eq!(payloads(&rec.previous.expect("prev")), vec![env(1)]);
        } else {
            assert_eq!(store.generation(), 1);
            assert_eq!(payloads(&rec.current), vec![env(1)]);
            assert_eq!(
                rec.removed_uncommitted,
                if keep_ops == 1 { vec![2] } else { vec![] }
            );
        }
    }
}

#[test]
fn a_sync_that_persisted_but_failed_still_commits() {
    let (dir, mut store) = new_store();
    dir.fail_next(NameFault::SyncAfterPersist);
    assert!(store.rotate(&mut carry(vec![]), CAP).is_err());
    assert!(store.journal().latch().is_tripped());
    drop(store);
    dir.power_cut(0, PowerCut::DROP_ALL);
    let (store, _) = reopen(&dir);
    assert_eq!(store.generation(), 2);
}

#[test]
fn open_makes_an_unsynced_commit_durable_or_latches() {
    let (dir, mut store) = new_store();
    store
        .journal()
        .append(&env(1), Funding::Reserve)
        .expect("append");
    dir.fail_next(NameFault::SyncBeforePersist);
    assert!(store.rotate(&mut carry(vec![env(2)]), CAP).is_err());
    drop(store);
    // Crash without a power cut: the rename is visible but not durable.
    let latch = FailStop::isolated();
    dir.fail_next(NameFault::SyncBeforePersist);
    assert!(matches!(
        Store::open(dir.clone(), latch.clone()),
        Err(StoreError::Storage { .. })
    ));
    assert!(latch.is_tripped());
    let (store, _) = reopen(&dir);
    assert_eq!(store.generation(), 2);
    drop(store);
    // That open synced the directory: a power cut can no longer undo it.
    dir.power_cut(0, PowerCut::DROP_ALL);
    let (store, rec) = reopen(&dir);
    assert_eq!(store.generation(), 2);
    assert_eq!(payloads(&rec.current), vec![env(2)]);
}

#[test]
fn read_previous_marks_every_record_acknowledged_and_checks_the_join() {
    let (dir, mut store) = new_store();
    store
        .journal()
        .append(&env(1), Funding::Reserve)
        .expect("a");
    let last = store
        .journal()
        .append(&env(2), Funding::Reserve)
        .expect("b");
    // Not flushed by the caller: rotation's own flush covers them.
    store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    let prev = store.read_previous().expect("read").expect("previous");
    assert_eq!(payloads(&prev), vec![env(1), env(2)]);
    assert!(prev.records.iter().all(|r| r.ack == AckState::Acknowledged));
    assert_eq!(prev.acknowledged_through, prev.next_seq);
    // A damaged last record of the previous generation is caught here too.
    dir.disk(&generation_name(1))
        .expect("gen 1")
        .corrupt(last.offset + 33, 0x40);
    assert!(matches!(
        store.read_previous(),
        Err(StoreError::SequenceGap {
            previous_next: 1,
            current_first: 2
        })
    ));
}

#[test]
fn carried_records_survive_a_restart_acknowledged_and_a_lost_one_is_refused() {
    let (dir, mut store) = new_store();
    store
        .journal()
        .append(&env(1), Funding::Reserve)
        .expect("a");
    store
        .rotate(&mut carry(vec![env(7), env(8)]), CAP)
        .expect("rotate");
    // Nothing appended after the rotation: only the header says the carry
    // was flushed before publication.
    drop(store);
    dir.power_cut(0, PowerCut::DROP_ALL);
    let (store, rec) = reopen(&dir);
    assert_eq!(store.generation(), 2);
    assert_eq!(payloads(&rec.current), vec![env(7), env(8)]);
    assert!(
        rec.current
            .records
            .iter()
            .all(|r| r.ack == AckState::Acknowledged)
    );
    assert_eq!(rec.current.header.committed, 2);
    drop(store);
    // Damage the last carried record: a lost committed record, not a torn
    // tail.
    let first = rec.current.records[1].offset;
    dir.disk(&generation_name(2))
        .expect("gen 2")
        .corrupt(first + 33, 0x08);
    assert!(matches!(
        Store::open(dir, FailStop::isolated()),
        Err(StoreError::Recovery {
            generation: 2,
            source: mitzo_journal::RecoveryError::CommittedMissing {
                seq: 2,
                committed_end: 3,
                ..
            }
        })
    ));
}

#[test]
fn invalid_rotations_are_refused_before_any_file_exists() {
    let (dir, mut store) = new_store();
    let names = dir.names();
    let huge = Envelope::new(1, vec![0u8; mitzo_journal::MAX_PAYLOAD as usize + 1]);
    assert!(matches!(
        store.rotate(&mut carry(vec![huge]), u64::MAX / 2),
        Err(StoreError::CarryRecordTooLarge { .. })
    ));
    assert!(matches!(
        store.rotate(&mut carry(vec![]), 64),
        Err(StoreError::CapacityTooSmall {
            capacity: 64,
            minimum: 96
        })
    ));
    assert_eq!(dir.names(), names, "a refused rotation left a file");
    assert_eq!(dir.pending_ops(), 0);
    assert!(!store.journal().latch().is_tripped());
    store
        .rotate(&mut carry(vec![]), CAP)
        .expect("still rotates");
}

#[test]
fn a_missing_previous_generation_is_refused() {
    let (dir, mut store) = new_store();
    store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    drop(store);
    let mut d = dir.clone();
    d.remove(&generation_name(1)).expect("remove");
    d.sync().expect("sync");
    assert!(matches!(
        Store::open(dir, FailStop::isolated()),
        Err(StoreError::MissingGeneration(1))
    ));
}

#[test]
fn corruption_of_the_previous_generations_last_record_is_caught() {
    let (dir, mut store) = new_store();
    let a = store
        .journal()
        .append(&env(1), Funding::Reserve)
        .expect("a");
    let _ = a;
    let last = store
        .journal()
        .append(&env(2), Funding::Reserve)
        .expect("b");
    store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    drop(store);
    let disk = dir.disk(&generation_name(1)).expect("gen 1");
    disk.corrupt(last.offset + 33, 0x40);
    assert!(matches!(
        Store::open(dir, FailStop::isolated()),
        Err(StoreError::SequenceGap {
            previous_next: 1,
            current_first: 2
        })
    ));
}

#[test]
fn a_file_holding_another_generation_is_refused() {
    let (dir, mut store) = new_store();
    store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    drop(store);
    // Swap the files of generations 2 and 3.
    let mut d = dir.clone();
    d.rename(&generation_name(2), "swap").expect("rename");
    d.rename(&generation_name(3), &generation_name(2))
        .expect("rename");
    d.rename("swap", &generation_name(3)).expect("rename");
    d.sync().expect("sync");
    let before = dir
        .disk(&generation_name(3))
        .expect("gen 3")
        .writes_attempted();
    // The current generation is checked first, read-only.
    assert!(matches!(
        Store::open(dir.clone(), FailStop::isolated()),
        Err(StoreError::WrongGeneration {
            expected: 3,
            found: 2
        })
    ));
    assert_eq!(
        dir.disk(&generation_name(3))
            .expect("gen 3")
            .writes_attempted(),
        before,
        "open wrote to a generation it then refused"
    );
}

#[test]
fn older_generations_are_listed_not_opened_and_create_refuses_a_used_store() {
    let (dir, mut store) = new_store();
    for i in 0..3 {
        store
            .journal()
            .append(&env(i), Funding::Reserve)
            .expect("append");
        store.rotate(&mut carry(vec![]), CAP).expect("rotate");
    }
    drop(store);
    let (store, rec) = reopen(&dir);
    assert_eq!(store.generation(), 4);
    assert_eq!(rec.older, vec![1, 2]);
    assert_eq!(payloads(&rec.previous.expect("prev")), vec![env(2)]);
    drop(store);
    assert!(matches!(
        Store::create(dir, FailStop::isolated(), CAP),
        Err(StoreError::NotEmpty)
    ));
}

#[test]
fn an_empty_directory_has_no_store_and_the_latch_refuses_everything() {
    assert!(matches!(
        Store::open(SimStorage::new(), FailStop::isolated()),
        Err(StoreError::Empty)
    ));
    let latch = FailStop::isolated();
    let (dir, mut store) = {
        let dir = SimStorage::new();
        let s = Store::create(dir.clone(), latch.clone(), CAP).expect("create");
        (dir, s)
    };
    dir.disk(&generation_name(1))
        .expect("disk")
        .fail_next_flush(FlushFault::BeforePersist);
    assert!(matches!(
        store.rotate(&mut carry(vec![]), CAP),
        Err(StoreError::Flush(_))
    ));
    assert!(matches!(
        store.rotate(&mut carry(vec![]), CAP),
        Err(StoreError::Latched(_))
    ));
    assert!(matches!(
        Store::open(dir, latch),
        Err(StoreError::Latched(_))
    ));
}

#[cfg(unix)]
#[test]
fn file_storage_round_trip() {
    use mitzo_journal::FileStorage;
    let mut p = std::env::temp_dir();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    p.push(format!(
        "mitzo-journal-store-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&p).expect("dir");
    std::fs::write(p.join("notes.txt"), b"not a generation").expect("foreign");
    let result = std::panic::catch_unwind(|| {
        let mut store =
            Store::create(FileStorage::new(&p), FailStop::isolated(), CAP).expect("create");
        store
            .journal()
            .append(&env(1), Funding::Reserve)
            .expect("append");
        store.rotate(&mut carry(vec![env(2)]), CAP).expect("rotate");
        store.journal().flush().expect("flush");
        drop(store);
        // A leftover uncommitted generation is removed on open.
        std::fs::write(p.join("gen-00000000000000000009.tmp"), b"junk").expect("tmp");
        let (store, rec) = Store::open(FileStorage::new(&p), FailStop::isolated()).expect("open");
        assert_eq!(store.generation(), 2);
        assert_eq!(rec.removed_uncommitted, vec![9]);
        assert!(rec.cleanup_failures.is_empty());
        assert_eq!(payloads(&rec.current), vec![env(2)]);
        assert_eq!(payloads(&rec.previous.expect("prev")), vec![env(1)]);
        assert!(p.join("notes.txt").exists(), "foreign file touched");
        // Rename refuses an existing target and leaves both names alone.
        let mut fs = FileStorage::new(&p);
        let err = fs
            .rename("notes.txt", &generation_name(2))
            .expect_err("must not replace");
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(p.join("notes.txt").exists());
        assert_eq!(
            std::fs::read(p.join("notes.txt")).expect("notes"),
            b"not a generation"
        );
        fs.rename("notes.txt", "notes-moved.txt").expect("rename");
        assert!(!p.join("notes.txt").exists() && p.join("notes-moved.txt").exists());
        assert_eq!(
            std::fs::metadata(p.join(generation_name(2)))
                .expect("meta")
                .len(),
            CAP
        );
    });
    if let Err(e) = std::fs::remove_dir_all(&p) {
        eprintln!("cleanup of {} failed: {e}", p.display());
    }
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}

/// SplitMix64, as in the journal property test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct RotationStats {
    rotations: u64,
    failed_rotations: u64,
    uncertain_committed: u64,
    uncertain_rolled_back: u64,
}

/// For random appends, flushes, rotations (with a fault at any step) and
/// power cuts that keep any prefix of the unsynced directory changes:
/// every reopen finds a generation chain whose records are exactly the
/// appends at their sequence numbers, with every acknowledged one present,
/// and an uncertain rotation either fully committed or fully absent.
fn rotation_case(seed: u64) -> Result<RotationStats, String> {
    let mut rng = Rng(seed);
    let mut stats = RotationStats::default();
    let mut trace: Vec<String> = Vec::new();
    let fail = |trace: &[String], why: String| format!("{why}\ntrace:\n  {}", trace.join("\n  "));
    let dir = SimStorage::new();
    let cap = 1 << 14;
    let mut store =
        Some(Store::create(dir.clone(), FailStop::isolated(), cap).map_err(|e| e.to_string())?);
    let mut log: Vec<Envelope> = Vec::new();
    let mut acked = 0usize;
    let mut generation = 1u64;
    let mut uncertain: Option<(u64, usize, Vec<Envelope>)> = None;
    let steps = 20 + rng.below(60);
    for step in 0..=steps {
        let last = step == steps;
        let Some(s) = store.as_mut().filter(|_| !last) else {
            // Restart.
            drop(store.take());
            let keep_ops = rng.below(dir.pending_ops() as u64 + 1) as usize;
            let cut = if rng.chance(50) {
                PowerCut::DROP_ALL
            } else {
                PowerCut {
                    keep_writes: rng.below(4) as usize,
                    tear_bytes: rng.below(40) as usize,
                }
            };
            if rng.chance(70) {
                trace.push(format!("power cut keep_ops={keep_ops} {cut:?}"));
                dir.power_cut(keep_ops, cut);
            } else {
                trace.push("crash".into());
            }
            let (s, rec) = Store::open(dir.clone(), FailStop::isolated())
                .map_err(|e| fail(&trace, format!("open: {e}")))?;
            let g = s.generation();
            if let Some((ug, first, carry)) = uncertain.take() {
                if g == ug {
                    if log.len() != first {
                        return Err(fail(&trace, "log moved during a failed rotation".into()));
                    }
                    log.extend(carry);
                    stats.uncertain_committed += 1;
                } else if g == generation {
                    stats.uncertain_rolled_back += 1;
                } else {
                    return Err(fail(
                        &trace,
                        format!("generation {g}, expected {generation} or {ug}"),
                    ));
                }
            } else if g != generation {
                return Err(fail(
                    &trace,
                    format!("generation {g}, expected {generation}"),
                ));
            }
            let chain: Vec<_> = rec
                .previous
                .iter()
                .flat_map(|p| p.records.iter())
                .chain(rec.current.records.iter())
                .collect();
            let start = chain
                .first()
                .map(|r| r.seq as usize)
                .unwrap_or(rec.current.first_seq as usize);
            for (i, r) in chain.iter().enumerate() {
                let seq = start + i;
                if r.seq as usize != seq || log.get(seq) != Some(&r.envelope) {
                    return Err(fail(
                        &trace,
                        format!("record {seq} is not the append made there"),
                    ));
                }
            }
            let end = rec.current.next_seq as usize;
            if end < acked.max(start) {
                return Err(fail(
                    &trace,
                    format!("lost acknowledged records: end {end} < {acked}"),
                ));
            }
            log.truncate(end);
            acked = end;
            generation = g;
            trace.push(format!("reopened generation {g}, {end} records"));
            if last {
                return Ok(stats);
            }
            store = Some(s);
            continue;
        };
        let roll = rng.below(100);
        if roll < 50 {
            let e = Envelope::new(1, vec![rng.next() as u8; rng.below(60) as usize]);
            let fault = rng.chance(4);
            if fault {
                dir.disk(&generation_name(generation))
                    .expect("current")
                    .fail_next_write(WriteFault::Partial(rng.below(20) as usize));
            }
            trace.push(format!("append {} fault={fault}", log.len()));
            match s.journal().append(&e, Funding::Reserve) {
                Ok(_) if !fault => log.push(e),
                Err(_) if fault => {
                    log.push(e); // may survive whole
                    store = None;
                }
                other => return Err(fail(&trace, format!("append: {:?}", other.map(|a| a.seq)))),
            }
        } else if roll < 70 {
            let fault = rng.chance(8);
            if fault {
                dir.disk(&generation_name(generation))
                    .expect("current")
                    .fail_next_flush(FlushFault::AfterPersist);
            }
            trace.push(format!("flush fault={fault}"));
            match s.journal().flush() {
                Ok(_) if !fault => acked = log.len(),
                Err(_) if fault => store = None,
                _ => return Err(fail(&trace, "flush outcome".into())),
            }
        } else if roll < 90 {
            let carry: Vec<Envelope> = (0..rng.below(3))
                .map(|i| Envelope::new(9, vec![i as u8; 3]))
                .collect();
            let fault = if rng.chance(35) { rng.below(7) } else { 99 };
            match fault {
                0 => dir.fail_next(NameFault::Create),
                1 => dir.fail_next(NameFault::Rename),
                2 => dir.fail_next(NameFault::SyncBeforePersist),
                3 => dir.fail_next(NameFault::SyncAfterPersist),
                4 => dir.arm_next_disk(Some(WriteFault::Partial(rng.below(70) as usize)), None),
                5 => dir.arm_next_disk(None, Some(FlushFault::AfterPersist)),
                6 => dir
                    .disk(&generation_name(generation))
                    .expect("current")
                    .fail_next_flush(FlushFault::BeforePersist),
                _ => {}
            }
            trace.push(format!("rotate carry={} fault={fault}", carry.len()));
            match s.rotate(&mut carry_policy(carry.clone()), cap) {
                Ok(r) => {
                    if fault != 99 || r.first_seq as usize != log.len() {
                        return Err(fail(&trace, format!("rotation {r:?} with fault {fault}")));
                    }
                    log.extend(carry);
                    acked = log.len();
                    generation = r.generation;
                    stats.rotations += 1;
                }
                Err(e) => {
                    stats.failed_rotations += 1;
                    match fault {
                        // The pre-rotation flush failed: like any failed flush.
                        6 => store = None,
                        // A failed create changes nothing and does not latch.
                        0 => acked = log.len(),
                        99 => return Err(fail(&trace, format!("rotation failed: {e}"))),
                        _ => {
                            acked = log.len();
                            uncertain = Some((generation + 1, log.len(), carry));
                            store = None;
                        }
                    }
                }
            }
        } else {
            trace.push("crash".into());
            store = None;
        }
    }
    unreachable!("the last step always restarts")
}

fn carry_policy(envs: Vec<Envelope>) -> impl FnMut(&RotationView) -> Result<Vec<Envelope>, String> {
    move |_| Ok(envs.clone())
}

#[test]
fn rotation_under_faults_keeps_an_exact_acknowledged_chain() {
    let cases = std::env::var("MITZO_JOURNAL_CASES")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(300);
    let mut seeds = Rng(0x726F_7461_7465_2121);
    let mut total = RotationStats::default();
    for _ in 0..cases {
        let seed = seeds.next();
        match rotation_case(seed) {
            Ok(s) => {
                total.rotations += s.rotations;
                total.failed_rotations += s.failed_rotations;
                total.uncertain_committed += s.uncertain_committed;
                total.uncertain_rolled_back += s.uncertain_rolled_back;
            }
            Err(e) => panic!("seed {seed}: {e}"),
        }
    }
    eprintln!("{cases} cases: {total:?}");
    if cases >= 300 {
        assert!(total.rotations > 0 && total.failed_rotations > 0);
        assert!(
            total.uncertain_committed > 0 && total.uncertain_rolled_back > 0,
            "both outcomes of an uncertain rotation must occur: {total:?}"
        );
    }
}
