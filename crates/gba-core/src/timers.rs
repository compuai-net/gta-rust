//! timers.rs -- timer block TM0..TM3 (Rust rewrite of gba-emulator/src/core/
//! timers.{hpp,cpp}, Step 06/08).
//!
//! Modeled (GBATEK "Timer 0-3"), 1:1 with the C++ reference:
//!   - TMxL: reload value on write; READS return the live counter.
//!   - TMxH: bits 0-1 prescaler (0=F/1, 1=F/64, 2=F/256, 3=F/1024);
//!     bit 2 count-up timing/cascade (TM1..TM3 tick once per overflow of the
//!     previous timer; prescaler ignored then); bits 3-5 unused; bit 6 timer
//!     IRQ enable; bit 7 start/stop.
//!   - Counter increments per tick; 0xFFFF -> reload is an overflow and raises
//!     IF bit 3+i when bit 6 is set (GBATEK IF: bit 2 = V-Counter match,
//!     bits 3..6 = Timer 0..3 overflow).
//!   - While disabled the counter mirrors the reload value (read-back sane).
//!   - A TMxL write takes effect IMMEDIATELY -- the counter reloads at once
//!     even while the timer runs (Step 08, GBATEK).
//!
//! The tick loop (which raises IRQs and clocks the APU sound FIFOs) lives in
//! `Bus::timers_step` because it needs the bus (raise_irq + apu hook) -- the
//! C++ `Timers` holds a `Bus*` backref for the same reason. This struct is
//! the pure state + register decode, mirroring `struct Timers::Timer` +
//! `Timers::onRead/onWrite/reset`.
//!
//! NOT modeled (C++ Step 08 deviations, kept): event-input clocking,
//! low-power flag (bit 0), reserved prescaler codes beyond the &3 mask.

/// One hardware timer (C++ `Timers::Timer`).
#[derive(Debug, Clone, Copy)]
pub struct Timer {
    /// TMxL written value.
    pub reload: u16,
    /// TMxH control.
    pub ctrl: u16,
    /// Live counter (mirrors reload while disabled).
    pub counter: u16,
    /// Fractional-cycle accumulator.
    pub acc: u64,
    /// Overflows emitted in the current step() (cascade feed for TM1..TM3).
    pub overflows: u64,
}

impl Timer {
    /// C++ in-class initializers (all zero).
    pub const EMPTY: Timer = Timer {
        reload: 0,
        ctrl: 0,
        counter: 0,
        acc: 0,
        overflows: 0,
    };
}

/// The timer block (C++ `class Timers` data half).
#[derive(Debug, Clone)]
pub struct Timers {
    /// TM0..TM3 (C++ `Timer t_[4]`).
    pub t: [Timer; 4],
    /// Diagnostic: cumulative overflow counts per timer (C++ `ovfTotal[4]`).
    pub ovf_total: [u64; 4],
}

impl Default for Timers {
    fn default() -> Self {
        Self::new()
    }
}

impl Timers {
    pub fn new() -> Self {
        Timers {
            t: [Timer::EMPTY; 4],
            ovf_total: [0; 4],
        }
    }

    /// C++ `Timers::reset`.
    pub fn reset(&mut self) {
        for t in self.t.iter_mut() {
            *t = Timer::EMPTY;
        }
        self.ovf_total = [0; 4];
    }

    /// GBATEK TMxH bits 0-1: prescaler selection (0=F/1, 1=F/64, 2=F/256,
    /// 3=F/1024); bits 3-5 are unused. C++ `divider()`.
    pub fn divider(ctrl: u16) -> u32 {
        const K_DIV: [u32; 4] = [1, 64, 256, 1024];
        K_DIV[(ctrl & 3) as usize]
    }

    /// C++ `Timers::onRead` (addr inside 0x04000100..0x0400010F; the MMIO
    /// registry is bypassed for this window -- Timers owns the state).
    pub fn on_read(&self, addr: u32, size: u8) -> u32 {
        let i = ((addr - 0x0400_0100) >> 2) as usize;
        let off = (addr - 0x0400_0100) & 3;
        let t = &self.t[i];
        if size == 4 {
            return u32::from(t.counter) | ((t.ctrl as u32) << 16);
        }
        if off < 2 {
            u32::from(t.counter) // TMxL reads = counter
        } else {
            t.ctrl as u32 // TMxH reads = control
        }
    }

    /// C++ `Timers::onWrite` -- one 16-bit half at a time; size 4 writes both
    /// halves (lo = reload, hi = ctrl). The `setHalf` lambda is inlined:
    ///   - lo half: reload = counter = v, acc = 0 (write-while-running
    ///     reloads at once, Step 08).
    ///   - hi half: a start/stop edge (bit 7 toggle) reloads the counter and
    ///     clears acc.
    pub fn on_write(&mut self, addr: u32, val: u32, size: u8) {
        let i = ((addr - 0x0400_0100) >> 2) as usize;
        let off = (addr - 0x0400_0100) & 3;
        let set_half = |t: &mut Timer, hi: bool, v: u16| {
            if !hi {
                t.reload = v;
                t.counter = v;
                t.acc = 0;
            } else {
                let was_on = (t.ctrl & 0x80) != 0;
                t.ctrl = v;
                let is_on = (v & 0x80) != 0;
                if was_on != is_on {
                    t.counter = t.reload;
                    t.acc = 0;
                }
            }
        };
        let t = &mut self.t[i];
        if size == 4 {
            set_half(t, false, (val & 0xFFFF) as u16);
            set_half(t, true, (val >> 16) as u16);
        } else if size == 2 {
            set_half(t, off >= 2, val as u16);
        } else {
            // size 1: merge the byte into the half, keeping the C++ u16-cast
            // truncation semantics exactly.
            let bit = if (off & 1) != 0 { 8 } else { 0 };
            if off >= 2 {
                let cur = ((t.ctrl as u32 & !(0xFFu32 << bit)) | (val << bit)) as u16;
                let was_on = (t.ctrl & 0x80) != 0;
                t.ctrl = cur;
                if was_on != ((cur & 0x80) != 0) {
                    t.counter = t.reload;
                    t.acc = 0;
                }
            } else {
                let cur = ((t.reload as u32 & !(0xFFu32 << bit)) | (val << bit)) as u16;
                t.reload = cur;
                t.counter = cur; // Step 08: write-while-running reloads at once
                t.acc = 0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Timers::saveState`/`loadState` member implementations.
// ---------------------------------------------------------------------------
impl Timers {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        for &v in self.ovf_total.iter() {
            w.u64(v);
        }
        for t in self.t.iter() {
            w.u16(t.reload);
            w.u16(t.ctrl);
            w.u16(t.counter);
            w.u64(t.acc);
            w.u64(t.overflows);
        }
    }
    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        for slot in self.ovf_total.iter_mut() {
            *slot = r.u64();
        }
        for t in self.t.iter_mut() {
            t.reload = r.u16();
            t.ctrl = r.u16();
            t.counter = r.u16();
            t.acc = r.u64();
            t.overflows = r.u64();
        }
        r.ok()
    }
}
