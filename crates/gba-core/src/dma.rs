//! dma.rs -- DMA channels (Rust rewrite of gba-emulator/src/core/dma.hpp).
//!
//! WHY THIS FILE IS DATA-ONLY: the C++ `Dma` holds a `Bus*` backref and calls
//! `bus_->read32/write32/raiseIrq` inside `runChannel`. In Rust the bus would
//! contain the DMA (borrow cycle), so the execution logic lives in the Bus
//! methods (`dma_on_write`, `dma_run_channel`, `dma_on_read`, `dma_drain`,
//! `dma_signal_vblank`, `dma_signal_hblank`, `dma_trigger_special` in bus.rs),
//! which mirror the C++ code 1:1. This struct keeps the pure channel state +
//! the C++ `DmaChannel` predicate helpers (they take `&self` only).
//!
//! Modeled (GBATEK "DMA Transfer Channels"), 1:1 with the C++ reference:
//!   - 4 channels: SAD/DAD word regs, CNT_L word count (transfers = CNT_L; 0 = max),
//!     CNT_H control: dest ctrl (5-6), src ctrl (7-8), repeat (9), 32-bit
//!     (10), start timing (12-13: immediate/VBlank/HBlank/special), IRQ-on-end
//!     (14), enable (15).
//!   - Immediate transfers run synchronously on the 0->1 enable edge.
//!   - VBlank/HBlank transfers are queued and pumped by the PPU (signals).
//!   - Special timing (3) = sound FIFO: pumped by the machine's fifoLow path.
//!   - Repeat: re-armed for the next timing event; enable stays set.
//!     The source/dest pointers are LATCHED on the 0->1 enable edge
//!     (`cur_sad`/`cur_dad`) and keep advancing across repeats -- hardware
//!     does not re-read SAD/DAD for a queued channel. Re-reading them
//!     replayed the same bytes forever (Crash Bandicoot FIFO DMA).
//!   - Special timing (3) = sound FIFO: a refill always moves exactly 4
//!     words (16 bytes) regardless of CNT_L (GBATEK).
//!   - IRQ on end: IF bit 8+ch (GBATEK IE/IF table).
//!   - drain(): a CPU access inside a queued transfer's destination runs it
//!     first (the observable GBA drain behaviour).
//!   - Busy bit: runChannel clears CNT_H bit 15 in the LIVE channel struct;
//!     onRead serves the live state (the MMIO registry copy is stale by
//!     design -- Step 10c lesson: poll loops need the onRead routing in ALL
//!     read paths).
//!
//! NOT modeled (C++ Step 09/10 deviations, kept): Game Pak DRQ (bit 11),
//! video-capture mode, per-transfer cycle-cost accounting (transfers are
//! free -- documented deviation).

/// One DMA channel (C++ `struct DmaChannel`).
#[derive(Debug, Clone, Copy)]
pub struct DmaChannel {
    /// Source address (word reg).
    pub sad: u32,
    /// Dest address (word reg).
    pub dad: u32,
    /// Word count register. Hardware semantics: number of transfers =
    /// CNT_L (0 = max). See `transfers`.
    pub cnt_l: u16,
    /// Control.
    pub cnt_h: u16,
    /// Waiting for a VBlank/HBlank/special event.
    pub queued: bool,
    /// Latched source pointer (hardware latches SAD on the enable edge and
    /// keeps advancing it across repeats). NOT serialized: the savestate
    /// blob stays byte-identical to the C++ golden, so load_state resets
    /// this to the programmed `sad`.
    pub cur_sad: u32,
    /// Latched dest pointer (same rule as `cur_sad`). NOT serialized.
    pub cur_dad: u32,
}

impl DmaChannel {
    /// C++ in-class initializers (all zero / false).
    pub const EMPTY: DmaChannel = DmaChannel {
        sad: 0,
        dad: 0,
        cnt_l: 0,
        cnt_h: 0,
        queued: false,
        cur_sad: 0,
        cur_dad: 0,
    };

    /// C++ `DmaChannel::enabled` (CNT_H bit 15).
    pub fn enabled(&self) -> bool {
        (self.cnt_h >> 15) & 1 != 0
    }
    /// C++ `irqOnEnd` (bit 14).
    pub fn irq_on_end(&self) -> bool {
        (self.cnt_h >> 14) & 1 != 0
    }
    /// C++ `timing` (bits 12-13: 0 imm, 1 VBl, 2 HBl, 3 spec).
    pub fn timing(&self) -> u32 {
        ((self.cnt_h >> 12) & 3) as u32
    }
    /// C++ `repeat` (bit 9).
    pub fn repeat(&self) -> bool {
        (self.cnt_h >> 9) & 1 != 0
    }
    /// C++ `word32` (bit 10).
    pub fn word32(&self) -> bool {
        (self.cnt_h >> 10) & 1 != 0
    }
    /// C++ `destCtrl` (bits 5-6: 0 inc, 1 dec, 2 fixed, 3 inc+reload).
    pub fn dest_ctrl(&self) -> u32 {
        ((self.cnt_h >> 5) & 3) as u32
    }
    /// C++ `srcCtrl` (bits 7-8: 0 inc, 1 dec, 2 fixed, 3 prohibited).
    pub fn src_ctrl(&self) -> u32 {
        ((self.cnt_h >> 7) & 3) as u32
    }
    /// Special timing (3): sound-FIFO DMA. A FIFO refill always moves
    /// exactly 4 words (16 bytes) regardless of CNT_L (GBATEK).
    pub fn is_fifo(&self) -> bool {
        self.timing() == 3
    }
    /// Effective transfer count for one run: 4 for FIFO DMAs, else the
    /// hardware CNT_L semantics in `transfers`.
    pub fn run_transfers(&self, channel: usize) -> u32 {
        if self.is_fifo() {
            4
        } else {
            self.transfers(channel)
        }
    }
    /// (Re)latch the live pointers from the programmed registers.
    /// Called on the 0->1 enable edge (and on savestate load).
    pub fn latch_from_programmed(&mut self) {
        self.cur_sad = self.sad;
        self.cur_dad = self.dad;
    }

    /// C++ `unitSize` (word32 ? 4 : 2).
    pub fn unit_size(&self) -> u32 {
        if self.word32() {
            4
        } else {
            2
        }
    }
    /// Hardware-accurate transfer count.
    ///
    /// GBATEK (Nocash) + mGBA `dma.c`: the word-count register specifies the
    /// NUMBER of data units to transfer (not number-minus-one); a count of
    /// zero means "maximum length":
    ///   - channels 0-2: `CNT_L & 0x3FFF`, and 0 -> 0x4000 (16384)
    ///   - channel 3:    full 16-bit `CNT_L`, and 0 -> 0x10000 (65536)
    ///
    /// The previous `(cntL + 1)` was a hardware off-by-one that wrote one
    /// extra unit per DMA, corrupting e.g. Crash Bandicoot XS' palette and
    /// EWRAM source window (verified vs GBATEK + mGBA source, 2026-12-14).
    /// NOTE: this intentionally deviates from the C++ reference (which still
    /// uses `cntL + 1`) until the reference is corrected too.
    pub fn transfers(&self, channel: usize) -> u32 {
        let raw = u32::from(self.cnt_l);
        if channel == 3 {
            if raw == 0 {
                0x10000
            } else {
                raw
            }
        } else {
            let c = raw & 0x3FFF;
            if c == 0 {
                0x4000
            } else {
                c
            }
        }
    }
}

/// The DMA controller state (C++ `class Dma` data half; execution logic is in
/// the Bus -- see module docs).
#[derive(Debug, Clone)]
pub struct Dma {
    /// Channels 0-3 (C++ `DmaChannel ch_[4]`).
    pub ch: [DmaChannel; 4],
}

impl Default for Dma {
    fn default() -> Self {
        Self::new()
    }
}

impl Dma {
    pub fn new() -> Self {
        Dma {
            ch: [DmaChannel::EMPTY; 4],
        }
    }

    /// C++ `Dma::channel(int)` accessor.
    pub fn channel(&self, c: usize) -> &DmaChannel {
        &self.ch[c]
    }
}

/// Channel register layout (C++ `kDmaBase`/`kDmaSpan`): 12-byte blocks at
/// 0x40000B0 + 12*ch (GBATEK): +0 SAD (word) +4 DAD (word) +8 CNT_L (half)
/// +10 CNT_H (half); ch0: B0..BB ch1: BC..C7 ch2: C8..D3 ch3: D4..DF.
pub const DMA_BASE: u32 = 0x0400_00B0;
/// 4 channels * 12 bytes (C++ `kDmaSpan`).
pub const DMA_SPAN: u32 = 48;

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Dma::saveState`/`loadState` member implementations.
// ---------------------------------------------------------------------------
impl Dma {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        for c in self.ch.iter() {
            w.u32(c.sad);
            w.u32(c.dad);
            w.u16(c.cnt_l);
            w.u16(c.cnt_h);
            w.u8(c.queued as u8);
        }
    }
    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        for c in self.ch.iter_mut() {
            c.sad = r.u32();
            c.dad = r.u32();
            c.cnt_l = r.u16();
            c.cnt_h = r.u16();
            c.queued = r.u8() & 1 != 0;
            // Latch is non-serialized (blob stays byte-identical to the C++
            // golden): resume from the programmed addresses.
            c.latch_from_programmed();
        }
        r.ok()
    }
}
