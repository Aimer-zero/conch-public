//! Bounded read-only SQLite WAL connection pool for concurrent UI & IPC reads.
//!
//! Because Conch enables `PRAGMA journal_mode = WAL`, opening separate read-only
//! connections with `PRAGMA query_only = ON` lets hot read commands (`host_list`,
//! `settings_get`, `agent_sessions_list`, `agent_messages_list`, etc.) run in parallel
//! without contending on the single writer `Mutex<Store>`.

use super::Store;
use crate::error::{AppError, AppResult};
use rusqlite::{Connection, OpenFlags};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

pub struct StoreReader {
    slots: Vec<Mutex<Store>>,
    cursor: AtomicUsize,
}

impl StoreReader {
    /// Opens a bounded pool of read-only WAL connections to a disk SQLite database.
    ///
    /// Returns an `InvalidInput` error if `path` is `:memory:`, since SQLite unnamed
    /// in-memory databases cannot be shared across separate connections.
    pub fn open(path: &Path, pool_size: usize) -> AppResult<Self> {
        if path == Path::new(":memory:") {
            return Err(AppError::invalid_input(
                "in-memory SQLite database does not support separate WAL reader connections",
            ));
        }
        let count = pool_size.clamp(1, 8);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut slots = Vec::with_capacity(count);
        for _ in 0..count {
            let conn = Connection::open_with_flags(path, flags)?;
            conn.execute_batch(
                "PRAGMA query_only = ON;
                 PRAGMA busy_timeout = 5000;
                 PRAGMA cache_size = -4000;
                 PRAGMA temp_store = MEMORY;
                 PRAGMA mmap_size = 67108864;",
            )?;
            slots.push(Mutex::new(Store { conn }));
        }
        Ok(Self {
            slots,
            cursor: AtomicUsize::new(0),
        })
    }

    pub fn pool_size(&self) -> usize {
        self.slots.len()
    }

    /// Runs a read-only closure against an idle reader slot, preferring a non-blocking
    /// `try_lock` pass before falling back to a round-robin blocking lock.
    pub fn read<T>(&self, f: impl FnOnce(&Store) -> Result<T, String>) -> Result<T, String> {
        let len = self.slots.len();
        let start = self.cursor.fetch_add(1, Ordering::Relaxed) % len;
        for offset in 0..len {
            let idx = (start + offset) % len;
            if let Ok(guard) = self.slots[idx].try_lock() {
                return f(&guard);
            }
        }
        let guard = self.slots[start].lock().map_err(|e| e.to_string())?;
        f(&guard)
    }
}
