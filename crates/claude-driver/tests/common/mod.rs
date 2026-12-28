//! What the driver tests share: a recording kernel and the harness's
//! captured standard input.

#![allow(dead_code)]

use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use mitzo_claude_driver::{Diagnostic, KernelGone, KernelSink};
use mitzo_kernel::ids::{InstanceNo, SessionId};
use mitzo_kernel::ports::HarnessEvent;
use serde_json::Value;

pub const WAIT: Duration = Duration::from_secs(10);
pub const S: SessionId = SessionId(7);
pub const I: InstanceNo = InstanceNo(1);

#[derive(Default)]
pub struct Recorded {
    pub events: Vec<(SessionId, InstanceNo, HarnessEvent)>,
    pub ready: Vec<SessionId>,
    pub diagnostics: Vec<Diagnostic>,
    /// Everything the kernel was told, in order: `event`, `ready` or
    /// `diag:<code>`.
    pub order: Vec<String>,
}

/// A kernel that records what it is told.
#[derive(Default)]
pub struct Kernel {
    pub rec: Mutex<Recorded>,
    pub changed: Condvar,
    pub gone: std::sync::atomic::AtomicBool,
}

impl KernelSink for Kernel {
    fn harness(
        &self,
        session: SessionId,
        instance: InstanceNo,
        event: HarnessEvent,
    ) -> Result<(), KernelGone> {
        if self.gone.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(KernelGone);
        }
        let mut rec = self.rec.lock().unwrap();
        rec.events.push((session, instance, event));
        rec.order.push("event".into());
        self.changed.notify_all();
        Ok(())
    }

    fn transport_ready(&self, session: SessionId) -> Result<(), KernelGone> {
        let mut rec = self.rec.lock().unwrap();
        rec.ready.push(session);
        rec.order.push("ready".into());
        self.changed.notify_all();
        Ok(())
    }

    fn diagnostic(&self, d: Diagnostic) {
        let mut rec = self.rec.lock().unwrap();
        rec.order.push(format!("diag:{}", d.code));
        rec.diagnostics.push(d);
        self.changed.notify_all();
    }
}

impl Kernel {
    /// Wait until `f` holds of what was recorded.
    pub fn until<R>(&self, what: &str, f: impl Fn(&Recorded) -> Option<R>) -> R {
        let end = Instant::now() + WAIT;
        let mut rec = self.rec.lock().unwrap();
        loop {
            if let Some(r) = f(&rec) {
                return r;
            }
            let left = end.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {what}; events {:?}, diagnostics {:?}",
                rec.events,
                rec.diagnostics
            );
            rec = self.changed.wait_timeout(rec, left).unwrap().0;
        }
    }

    pub fn events(&self) -> Vec<HarnessEvent> {
        let rec = self.rec.lock().unwrap();
        rec.events.iter().map(|(_, _, e)| e.clone()).collect()
    }

    /// Wait for the `n`th event (from 1).
    pub fn event(&self, n: usize) -> HarnessEvent {
        self.until(&format!("event {n}"), |r| {
            r.events.get(n - 1).map(|(s, i, e)| {
                assert_eq!((*s, *i), (S, I));
                e.clone()
            })
        })
    }
}

/// What the driver wrote to the harness's standard input.
#[derive(Clone, Default)]
pub struct Written(pub Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Written {
    pub fn lines(&self) -> Vec<Value> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    pub fn wrote(&self, f: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + WAIT;
        loop {
            if let Some(l) = self.lines().into_iter().find(|l| f(l)) {
                return l;
            }
            assert!(
                Instant::now() < end,
                "not written; wrote {:?}",
                self.lines()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
