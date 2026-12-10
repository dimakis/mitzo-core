//! Property test: random operation sequences with random faults.
//!
//! For every case, recovery must return exactly a prefix of the appends (byte
//! for byte), include every append whose flush was acknowledged, never return
//! an invented or corrupted record, and claim an acknowledgement only where
//! the caller actually received one. Every receipt's stamp must be in the
//! device's own log. A corrupted record that a surviving later record proves
//! acknowledged must be refused, not dropped.
//!
//! Seeded and dependency-free. `MITZO_JOURNAL_SEED` runs one case;
//! `MITZO_JOURNAL_CASES` changes how many run (default 400). A failure prints
//! the seed and the operation trace.

use mitzo_journal::format::FILE_HEADER_LEN;
use mitzo_journal::sim::{FlushFault, PowerCut, SimDisk, WriteFault};
use mitzo_journal::{
    AckState, AppendError, CreateOptions, Envelope, FailStop, FlushError, FlushStamp, Funding,
    Journal, OpenError, RecoveryError, record_size,
};

/// SplitMix64: small, seedable, good enough to pick test operations.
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

struct Model {
    /// Every append that may be on the device, in order. Entries past `acked`
    /// are uncertain, including one whose write failed.
    log: Vec<Envelope>,
    /// The acknowledged count each record carries.
    ack_field: Vec<u64>,
    /// Offsets of each record.
    offsets: Vec<u64>,
    /// Appends known durable: the caller received a covering receipt.
    acked: u64,
    /// End offset after the last successful append.
    end: u64,
    capacity: u64,
    receipts: Vec<FlushStamp>,
    /// A byte of record `k` was corrupted since the last recovery.
    corrupted: Option<usize>,
}

/// How often each interesting outcome happened, so the test can show that its
/// faults actually fire.
#[derive(Debug, Default, Clone, Copy)]
struct Stats {
    capacity_refusals: u64,
    write_faults: u64,
    flush_faults: u64,
    torn_tails: u64,
    /// Records recovered although no receipt covered them.
    survived_unacknowledged: u64,
    /// Appended records that did not survive.
    lost_unacknowledged: u64,
    corrupt_refusals: u64,
    corrupt_truncations: u64,
    /// Valid records found after a gap and discarded.
    discarded_after_gap: u64,
}

impl Stats {
    fn add(&mut self, o: Stats) {
        self.discarded_after_gap += o.discarded_after_gap;
        self.capacity_refusals += o.capacity_refusals;
        self.write_faults += o.write_faults;
        self.flush_faults += o.flush_faults;
        self.torn_tails += o.torn_tails;
        self.survived_unacknowledged += o.survived_unacknowledged;
        self.lost_unacknowledged += o.lost_unacknowledged;
        self.corrupt_refusals += o.corrupt_refusals;
        self.corrupt_truncations += o.corrupt_truncations;
    }
}

struct Case {
    stats: Stats,
    rng: Rng,
    disk: SimDisk,
    trace: Vec<String>,
    model: Model,
    corruption: bool,
}

type CaseResult = Result<(), String>;

impl Case {
    fn fail(&self, why: impl std::fmt::Display) -> String {
        format!("{why}\ntrace:\n  {}", self.trace.join("\n  "))
    }

    fn log(&mut self, s: impl Into<String>) {
        self.trace.push(s.into());
    }

    fn run(&mut self, steps: usize) -> CaseResult {
        let capacity = 1024 + self.rng.below(6) * 1024;
        self.model.capacity = capacity;
        self.log(format!("create capacity={capacity}"));
        let opts = CreateOptions {
            generation: 1 + self.rng.below(5),
            first_seq: 0,
            capacity,
            salt: self.rng.next(),
            committed: 0,
        };
        let mut journal = Some(
            Journal::create(self.disk.clone(), FailStop::isolated(), opts)
                .map_err(|e| self.fail(format!("create: {e}")))?,
        );
        for _ in 0..steps {
            let Some(j) = journal.as_mut() else {
                match self.restart()? {
                    Restart::Open(j) => journal = Some(j),
                    Restart::Retry => {}
                    Restart::Refused => return Ok(()),
                }
                continue;
            };
            let roll = self.rng.below(100);
            let alive = if roll < 55 {
                self.append(j)?
            } else if roll < 85 {
                self.flush(j)?
            } else if roll < 95 {
                self.log("crash");
                false
            } else {
                self.extend(j)?
            };
            if !alive {
                journal = None;
            }
        }
        drop(journal);
        loop {
            match self.restart()? {
                Restart::Open(_) | Restart::Refused => return Ok(()),
                Restart::Retry => {}
            }
        }
    }

    fn append(&mut self, j: &mut Journal<SimDisk>) -> Result<bool, String> {
        let len = if self.rng.chance(10) {
            self.rng.below(900)
        } else {
            self.rng.below(120)
        };
        let payload: Vec<u8> = (0..len).map(|_| self.rng.next() as u8).collect();
        let env = Envelope::new(self.rng.next() as u16, payload);
        let funding = if self.rng.chance(50) {
            Funding::Admission {
                reserve_after: self.rng.below(1024),
            }
        } else {
            Funding::Reserve
        };
        let size = record_size(len);
        let reserve = match funding {
            Funding::Admission { reserve_after } => reserve_after,
            Funding::Reserve => 0,
        };
        let fits = self.model.end + size + reserve <= self.model.capacity;
        let fault = if fits && self.rng.chance(6) {
            Some(if self.rng.chance(40) {
                WriteFault::BeforeWrite
            } else {
                WriteFault::Partial(self.rng.below(size + 1) as usize)
            })
        } else {
            None
        };
        if let Some(f) = fault {
            self.disk.fail_next_write(f);
        }
        let writes = self.disk.writes_attempted();
        let seq = self.model.log.len() as u64;
        self.log(format!(
            "append seq={seq} len={len} {funding:?} fault={fault:?}"
        ));
        match (j.append(&env, funding), fits, fault) {
            (Err(AppendError::Capacity { needed, free, .. }), false, _) => {
                if needed != size + reserve || free != self.model.capacity - self.model.end {
                    return Err(self.fail("capacity numbers disagree with the formula"));
                }
                if self.disk.writes_attempted() != writes || j.latch().is_tripped() {
                    return Err(self.fail("a capacity refusal touched the device or latched"));
                }
                self.stats.capacity_refusals += 1;
                Ok(true)
            }
            (Ok(a), true, None) => {
                if a.seq != seq || a.offset != self.model.end || a.size != size {
                    return Err(self.fail(format!("append returned {a:?}")));
                }
                self.push(env, a.offset, j.durable_through());
                self.model.end += size;
                Ok(true)
            }
            (Err(AppendError::Write { seq: s, .. }), true, Some(f)) => {
                if s != seq {
                    return Err(self.fail("failed write named the wrong record"));
                }
                self.stats.write_faults += 1;
                if matches!(f, WriteFault::Partial(_)) {
                    // A failed write is not an absent record. If the bytes that
                    // landed are the whole record, or all but its zero padding
                    // (the preallocated space is already zero), it is valid and
                    // may be recovered like any other unconfirmed record.
                    self.push(env, self.model.end, j.durable_through());
                }
                self.check_latched(j)?;
                Ok(false)
            }
            (other, _, _) => Err(self.fail(format!(
                "append: unexpected {:?} (fits={fits})",
                other.map(|a| a.seq)
            ))),
        }
    }

    fn push(&mut self, env: Envelope, offset: u64, ack_field: u64) {
        self.model.log.push(env);
        self.model.offsets.push(offset);
        self.model.ack_field.push(ack_field);
    }

    fn check_latched(&mut self, j: &mut Journal<SimDisk>) -> CaseResult {
        let writes = self.disk.writes_attempted();
        let flushes = self.disk.flushes().len();
        let latched_append = matches!(
            j.append(&Envelope::new(0, Vec::new()), Funding::Reserve),
            Err(AppendError::Latched(_))
        );
        let latched_flush = matches!(j.flush(), Err(FlushError::Latched(_)));
        if !latched_append || !latched_flush {
            return Err(self.fail("journal accepted work after a device failure"));
        }
        if self.disk.writes_attempted() != writes || self.disk.flushes().len() != flushes {
            return Err(self.fail("latched journal touched the device"));
        }
        Ok(())
    }

    fn flush(&mut self, j: &mut Journal<SimDisk>) -> Result<bool, String> {
        let fault = if self.rng.chance(12) {
            Some(match self.rng.below(3) {
                0 => FlushFault::BeforePersist,
                1 => FlushFault::AfterPersist,
                _ => FlushFault::LoseAck,
            })
        } else {
            None
        };
        if let Some(f) = fault {
            self.disk.fail_next_flush(f);
        }
        self.log(format!("flush fault={fault:?}"));
        match (j.flush(), fault) {
            (Ok(r), None) => {
                // Without a failed write, the model's log is exactly the appends.
                if r.durable_through != self.model.log.len() as u64 {
                    return Err(self.fail(format!("receipt {r:?}")));
                }
                self.model.acked = r.durable_through;
                self.model.receipts.push(r.stamp);
                Ok(true)
            }
            (Err(FlushError::Device { pending, .. }), Some(_)) => {
                if pending != (self.model.acked..self.model.log.len() as u64) {
                    return Err(self.fail(format!("pending range {pending:?}")));
                }
                self.stats.flush_faults += 1;
                self.check_latched(j)?;
                Ok(false)
            }
            (other, _) => Err(self.fail(format!(
                "flush: unexpected {:?}",
                other.map(|r| r.durable_through)
            ))),
        }
    }

    fn extend(&mut self, j: &mut Journal<SimDisk>) -> Result<bool, String> {
        let by = self.rng.below(4) * 512;
        self.log(format!("extend by {by}"));
        let cap = j
            .extend(self.model.capacity + by)
            .map_err(|e| self.fail(format!("extend: {e}")))?;
        self.model.capacity += by;
        self.model.acked = self.model.log.len() as u64;
        if cap.capacity != self.model.capacity || cap.end != self.model.end {
            return Err(self.fail(format!("capacity after extend {cap:?}")));
        }
        if self.disk.durable_bytes().len() as u64 != self.model.capacity {
            return Err(self.fail("extension not preallocated"));
        }
        Ok(true)
    }

    fn restart(&mut self) -> Result<Restart, String> {
        if self.rng.chance(60) {
            let pending = self.disk.pending_writes() as u64;
            if self.rng.chance(25) {
                let keep: Vec<usize> = (0..pending as usize)
                    .filter(|_| self.rng.chance(50))
                    .collect();
                self.log(format!("reordered power cut keeping {keep:?} of {pending}"));
                self.disk.power_cut_reordered(&keep);
            } else {
                let cut = if self.rng.chance(30) {
                    PowerCut::DROP_ALL
                } else {
                    PowerCut {
                        keep_writes: self.rng.below(pending + 1) as usize,
                        tear_bytes: self.rng.below(80) as usize,
                    }
                };
                self.log(format!("power cut {cut:?} of {pending} pending"));
                self.disk.power_cut(cut);
            }
        }
        // Media corruption hits durable bytes. While writes are pending, the
        // page cache would still serve the correct bytes over them, so only
        // corrupt when nothing is pending.
        if self.corruption
            && self.model.corrupted.is_none()
            && self.disk.pending_writes() == 0
            && self.rng.chance(25)
        {
            let durable = self.disk.durable_bytes().len() as u64;
            if durable > FILE_HEADER_LEN {
                let at = FILE_HEADER_LEN + self.rng.below(durable - FILE_HEADER_LEN);
                let xor = 1 + self.rng.below(255) as u8;
                self.disk.corrupt(at, xor);
                let k = self
                    .model
                    .offsets
                    .iter()
                    .rposition(|&o| o <= at)
                    .filter(|&i| {
                        at < self.model.offsets[i]
                            + record_size(self.model.log[i].payload.len() as u64)
                    });
                self.model.corrupted = k;
                self.log(format!("corrupt byte {at} ^ {xor:#04x} (record {k:?})"));
            }
        }
        let open_fault = if self.rng.chance(5) {
            let f = if self.rng.chance(50) {
                FlushFault::BeforePersist
            } else {
                FlushFault::AfterPersist
            };
            self.disk.fail_next_flush(f);
            Some(f)
        } else {
            None
        };
        self.log(format!("open fault={open_fault:?}"));
        match Journal::open(self.disk.clone(), FailStop::isolated()) {
            Ok((j, rec)) => {
                if open_fault.is_some() {
                    return Err(self.fail("open succeeded through an injected flush failure"));
                }
                self.check_recovery(&rec)?;
                let n = rec.records.len();
                if let mitzo_journal::Tail::Torn {
                    discarded_valid_records,
                    ..
                } = rec.tail
                {
                    self.stats.torn_tails += 1;
                    self.stats.discarded_after_gap += discarded_valid_records;
                }
                if self.model.corrupted.is_some_and(|k| n <= k) {
                    self.stats.corrupt_truncations += 1;
                }
                self.stats.survived_unacknowledged += (n as u64).saturating_sub(self.model.acked);
                self.stats.lost_unacknowledged += (self.model.log.len() - n) as u64;
                self.model.log.truncate(n);
                self.model.offsets.truncate(n);
                self.model.ack_field.truncate(n);
                self.model.acked = n as u64;
                self.model.end = rec.end_offset;
                self.model.corrupted = None;
                self.log(format!("recovered {n} records, tail {:?}", rec.tail));
                Ok(Restart::Open(j))
            }
            Err(OpenError::Device { .. }) if open_fault.is_some() => Ok(Restart::Retry),
            Err(OpenError::Recovery(RecoveryError::CorruptAcknowledged {
                seq,
                witness_seq,
                ..
            })) => {
                let k = self
                    .model
                    .corrupted
                    .ok_or_else(|| self.fail("refused without corruption"))?;
                let proven = self
                    .model
                    .ack_field
                    .iter()
                    .skip(k + 1)
                    .any(|&a| a > k as u64);
                if seq != k as u64 || !proven || witness_seq <= seq {
                    return Err(self.fail(format!("refusal names record {seq} (corrupted {k})")));
                }
                self.log(format!(
                    "refused: record {seq} corrupt, proven by {witness_seq}"
                ));
                self.stats.corrupt_refusals += 1;
                Ok(Restart::Refused)
            }
            Err(e) => Err(self.fail(format!("open: {e}"))),
        }
    }

    fn check_recovery(&self, rec: &mitzo_journal::Recovery) -> CaseResult {
        let n = rec.records.len();
        if n > self.model.log.len() {
            return Err(self.fail(format!(
                "recovered {n} records, only {} appended",
                self.model.log.len()
            )));
        }
        for (i, r) in rec.records.iter().enumerate() {
            if r.seq != i as u64
                || r.envelope != self.model.log[i]
                || r.offset != self.model.offsets[i]
            {
                return Err(self.fail(format!("record {i} is not the append made there")));
            }
            if r.ack == AckState::Acknowledged && r.seq >= self.model.acked {
                return Err(self.fail(format!("record {i} claimed acknowledged without a receipt")));
            }
        }
        match self.model.corrupted {
            Some(k) => {
                if n > k {
                    return Err(self.fail(format!("returned corrupted record {k}")));
                }
                let floor = (self.model.acked as usize).min(k);
                if n < floor {
                    return Err(self.fail(format!("lost acknowledged records: {n} < {floor}")));
                }
                let required = self
                    .model
                    .ack_field
                    .iter()
                    .enumerate()
                    .any(|(m, &a)| m > k && (m as u64) < self.model.acked && a > k as u64);
                if required {
                    return Err(
                        self.fail(format!("corrupt acknowledged record {k} silently dropped"))
                    );
                }
            }
            None => {
                if (n as u64) < self.model.acked {
                    return Err(self.fail(format!(
                        "lost acknowledged records: {n} < {}",
                        self.model.acked
                    )));
                }
            }
        }
        let stamps = self.disk.stamps();
        if let Some(s) = self.model.receipts.iter().find(|s| !stamps.contains(s)) {
            return Err(self.fail(format!("receipt stamp {s:?} not in the device's log")));
        }
        Ok(())
    }
}

enum Restart {
    Open(Journal<SimDisk>),
    Retry,
    Refused,
}

fn run_case(seed: u64) -> Result<Stats, String> {
    let mut rng = Rng(seed);
    let corruption = rng.chance(30);
    let steps = 20 + rng.below(80) as usize;
    let mut case = Case {
        stats: Stats::default(),
        rng,
        disk: SimDisk::new(),
        trace: Vec::new(),
        model: Model {
            log: Vec::new(),
            ack_field: Vec::new(),
            offsets: Vec::new(),
            acked: 0,
            end: FILE_HEADER_LEN,
            capacity: 0,
            receipts: Vec::new(),
            corrupted: None,
        },
        corruption,
    };
    case.run(steps)?;
    Ok(case.stats)
}

#[test]
fn recovery_returns_exactly_a_prefix_with_every_acknowledged_append() {
    if let Some(seed) = std::env::var("MITZO_JOURNAL_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        match run_case(seed) {
            Ok(s) => eprintln!("seed {seed}: {s:?}"),
            Err(e) => panic!("seed {seed}: {e}"),
        }
        return;
    }
    let cases = std::env::var("MITZO_JOURNAL_CASES")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(400);
    let mut seeds = Rng(0x6D69_747A_6F6A_6E6C);
    let mut total = Stats::default();
    for _ in 0..cases {
        let seed = seeds.next();
        match run_case(seed) {
            Ok(s) => total.add(s),
            Err(e) => panic!("seed {seed} (rerun with MITZO_JOURNAL_SEED={seed}): {e}"),
        }
    }
    eprintln!("{cases} cases: {total:?}");
    if cases >= 400 {
        // The fixed seed sequence must exercise every fault and outcome.
        let Stats {
            capacity_refusals,
            write_faults,
            flush_faults,
            torn_tails,
            survived_unacknowledged,
            lost_unacknowledged,
            corrupt_refusals,
            corrupt_truncations,
            discarded_after_gap,
        } = total;
        for (name, n) in [
            ("capacity refusals", capacity_refusals),
            ("write faults", write_faults),
            ("flush faults", flush_faults),
            ("torn tails", torn_tails),
            ("unacknowledged survivors", survived_unacknowledged),
            ("unacknowledged losses", lost_unacknowledged),
            ("corruption refusals", corrupt_refusals),
            ("corruption truncations", corrupt_truncations),
            ("valid records discarded after a gap", discarded_after_gap),
        ] {
            assert!(
                n > 0,
                "no {name} in {cases} cases: the generator lost coverage"
            );
        }
    }
}
