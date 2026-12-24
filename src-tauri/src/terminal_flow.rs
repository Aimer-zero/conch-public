//! Bound bytes waiting for the renderer without dropping terminal control sequences.
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Condvar, Mutex,
};
use tokio::sync::Notify;
static NEXT: AtomicU64 = AtomicU64::new(1);
pub const WINDOW: u64 = 256 * 1024;
#[derive(Default)]
struct Counters {
    sent: u64,
    acknowledged: u64,
    closed: bool,
}
pub struct Flow {
    pub epoch: u64,
    counters: Mutex<Counters>,
    wake: Condvar,
    notify: Notify,
}
impl Default for Flow {
    fn default() -> Self {
        Self {
            epoch: NEXT.fetch_add(1, Ordering::Relaxed),
            counters: Mutex::new(Counters::default()),
            wake: Condvar::new(),
            notify: Notify::new(),
        }
    }
}
impl Flow {
    pub fn reserve_blocking(&self, bytes: usize) -> Option<u64> {
        let mut c = self.counters.lock().ok()?;
        while !c.closed && c.sent - c.acknowledged >= WINDOW {
            c = self.wake.wait(c).ok()?;
        }
        if c.closed {
            return None;
        }
        c.sent += bytes as u64;
        Some(c.sent)
    }
    pub async fn reserve(&self, bytes: usize) -> Option<u64> {
        loop {
            // notify_one keeps a permit if acknowledgement arrives between check and await.
            let ready = self.notify.notified();
            {
                let mut c = self.counters.lock().ok()?;
                if c.closed {
                    return None;
                }
                if c.sent - c.acknowledged < WINDOW {
                    c.sent += bytes as u64;
                    return Some(c.sent);
                }
            }
            ready.await;
        }
    }
    pub fn acknowledge(&self, epoch: u64, end: u64) {
        if epoch != self.epoch {
            return;
        }
        if let Ok(mut c) = self.counters.lock() {
            if end <= c.sent && end > c.acknowledged {
                c.acknowledged = end;
                self.wake.notify_one();
                self.notify.notify_one();
            }
        }
    }
    pub fn close(&self) {
        if let Ok(mut c) = self.counters.lock() {
            c.closed = true;
            self.wake.notify_all();
            self.notify.notify_one();
        }
    }
}
