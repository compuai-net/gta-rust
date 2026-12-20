//! audio.rs -- audio ring buffer (Rust rewrite of gba-emulator/src/core/
//! audio.hpp). 48 kHz mono s16.
//!
//! The C++ ring is a fixed-capacity circular buffer with a monotonic write
//! counter: `pending()` is min(total, capacity), so an uncapped target above
//! the capacity is unreachable (the Step 10 frame-120 stall fix). `drain()`
//! is the non-consuming whole-buffer read the CLI WAV output uses (goldens
//! depend on it); `read_some()` is the CONSUMING streaming read for
//! front-ends (the GUI audio callback), dropping data older than the
//! capacity like hardware.

/// Audio ring buffer (48 kHz mono s16).
#[derive(Debug, Clone)]
pub struct AudioRing {
    buf: Vec<i16>,
    r: u32,
    w: u32,
    total: u64,
}

impl Default for AudioRing {
    fn default() -> Self {
        Self::new(Self::SAMPLE_RATE * 2)
    }
}

impl AudioRing {
    pub const SAMPLE_RATE: u32 = 48_000;

    pub fn new(capacity_samples: u32) -> Self {
        AudioRing {
            buf: vec![0i16; capacity_samples as usize],
            r: 0,
            w: 0,
            total: 0,
        }
    }

    pub fn push(&mut self, s: i16) {
        let n = self.buf.len();
        self.buf[self.w as usize] = s;
        self.w = (self.w + 1) % n as u32;
        self.total += 1;
    }

    pub fn capacity(&self) -> u32 {
        self.buf.len() as u32
    }

    pub fn pending(&self) -> u64 {
        let c = self.capacity() as u64;
        // Producer-side backlog: samples written but not yet consumed by
        // read_some(). The read cursor `r` must be subtracted, otherwise
        // pending() saturates at the capacity and the Machine audio pump
        // stops ticking the APU after 2 s of un-consumed output (the
        // headless / --audio off case; the GUI callback only un-blocks it
        // incidentally by draining).
        let unread = self.total.saturating_sub(self.r as u64);
        if unread < c {
            unread
        } else {
            c
        }
    }

    /// Absolute number of samples ever pushed (monotonic, consumer-agnostic).
    /// The Machine pump compares this against `cycles / 350` to keep the
    /// APU tick rate correct regardless of how much a consumer has drained.
    pub fn produced(&self) -> u64 {
        self.total
    }

    /// Buffer-level pending (ignores the read cursor): what drain() returns.
    /// Used only by the non-consuming WAV export.
    fn buffered(&self) -> u64 {
        let c = self.capacity() as u64;
        if self.total < c {
            self.total
        } else {
            c
        }
    }

    /// Consuming streaming read: copy up to `out.len()` samples oldest-first,
    /// advance the read cursor, drop data older than the capacity (C++
    /// `readSome`). Returns the number of samples copied.
    pub fn read_some(&mut self, out: &mut [i16]) -> u32 {
        let c = self.capacity();
        let mut avail: u64 = self.total.saturating_sub(self.r as u64);
        if avail > c as u64 {
            // overrun: drop oldest
            self.r = self.total as u32 - c;
            avail = c as u64;
        }
        let max = out.len() as u64;
        let n = if avail < max { avail } else { max } as u32;
        for i in 0..n {
            out[i as usize] = self.buf[((self.r + i) % c) as usize];
        }
        self.r += n;
        n
    }

    /// Consuming drain that APPENDS to `out` (does not clear it): copies
    /// every sample produced so far, oldest first, advancing the read
    /// cursor. Used by the --wav-full capture, which drains once per frame
    /// and accumulates the whole run in res.audio (the fixed 2 s ring
    /// alone would only hold the last 2 s).
    pub fn drain_into(&mut self, out: &mut Vec<i16>) {
        let mut scratch = [0i16; 4096];
        loop {
            let n = self.read_some(&mut scratch);
            if n == 0 {
                break;
            }
            out.extend_from_slice(&scratch[..n as usize]);
        }
    }

    /// Drain everything currently buffered, oldest first (non-consuming;
    /// the CLI WAV path). C++ `drain`.
    pub fn drain(&self, out: &mut Vec<i16>) {
        out.clear();
        let n = self.buffered();
        let c = self.capacity() as u64;
        // Oldest buffered sample sits at w_ when the ring is full, else at 0.
        let start = if self.total >= c { self.w } else { 0 };
        out.reserve(n as usize);
        for i in 0..n {
            // C++ promotes start/w_ (u32) through the u64 loop arithmetic.
            let idx = ((start as u64 + i) % c) as usize;
            out.push(self.buf[idx]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drain_into_consumes_in_order_and_appends() {
        let mut r = AudioRing::new(8);
        for i in 0..5 {
            r.push(i * 10);
        }
        let mut out = vec![-1];
        r.drain_into(&mut out);
        assert_eq!(out, vec![-1, 0, 10, 20, 30, 40]); // appends, does not clear
        assert_eq!(r.pending(), 0);
        r.push(999);
        let mut out2 = Vec::new();
        r.drain_into(&mut out2);
        assert_eq!(out2, vec![999]);
    }

    #[test]
    fn drain_into_drops_overrun_like_read_some() {
        let mut r = AudioRing::new(4);
        for i in 0..6 {
            r.push(i * 10);
        }
        let mut out = Vec::new();
        r.drain_into(&mut out);
        assert_eq!(out, vec![20, 30, 40, 50]); // last 4 (capacity), oldest dropped
    }
}
