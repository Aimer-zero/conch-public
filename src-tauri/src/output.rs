//! Bounded command capture: retain the first 50 KiB and the latest 150 KiB while draining.
use std::collections::VecDeque;

const HEAD: usize = 50 * 1024;
const TAIL: usize = 150 * 1024;

#[derive(Default)]
pub(crate) struct OutputBuffer {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total: u64,
}

impl OutputBuffer {
    pub(crate) fn push(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len() as u64);
        let n = bytes.len().min(HEAD - self.head.len());
        self.head.extend_from_slice(&bytes[..n]);
        let bytes = &bytes[n..];
        if bytes.len() >= TAIL {
            self.tail.clear();
            self.tail.extend(&bytes[bytes.len() - TAIL..]);
        } else {
            let excess = (self.tail.len() + bytes.len()).saturating_sub(TAIL);
            self.tail.drain(..excess);
            self.tail.extend(bytes);
        }
    }

    pub(crate) fn finish(self) -> (String, bool) {
        let mut head = self.head;
        let tail: Vec<u8> = self.tail.into();
        if self.total <= (HEAD + TAIL) as u64 {
            head.extend(tail);
            return (String::from_utf8_lossy(&head).into_owned(), false);
        }
        // Trim only incomplete UTF-8 at the two cut points; chunks can split characters.
        if let Err(e) = std::str::from_utf8(&head) {
            if e.error_len().is_none() { head.truncate(e.valid_up_to()); }
        }
        let start = tail.iter().take_while(|b| **b & 0xc0 == 0x80).count();
        let skipped = self.total - head.len() as u64 - (tail.len() - start) as u64;
        (format!("{}\n…[已截断 {} KB]…\n{}",
            String::from_utf8_lossy(&head), skipped / 1024,
            String::from_utf8_lossy(&tail[start..])), true)
    }
}
