//! mmio.rs -- table-driven MMIO registry.
//!
//! Rust rewrite of `gba-emulator/src/core/mmio.{hpp,cpp}` plus the generated
//! `mmio_table.inc` (Step 03: 97 GBATEK entries generated from the GBATEK
//! "GBA I/O Map").
//!
//! Every GBA I/O register (0x04000000..0x040003FF) is declared exactly once
//! in [`KTABLE`] with (address, size, access type, name, reset value). The
//! Bus routes all IO accesses through this registry; unknown IO bytes read
//! as 0xFF and writes are dropped (never crash, never assert -- plan Step 03
//! notes).
//!
//! Access semantics (device behaviour arrives with the Phase 5 modules):
//!   `Rw` -- read/write storage (initialized with the reset value)
//!   `Ro` -- writes ignored (e.g. VCOUNT, KEYINPUT)
//!   `Wo` -- writes stored; reads return the stored value (stub: real
//!           hardware gives open-bus garbage; documented deviation)
//!
//! Special cases documented by GBATEK:
//!   KEYINPUT (0x04000130): live key state since Step 14 -- `Bus::set_key`
//!   feeds `set_keys_raw` (raw pressed bits, "0=Pressed, 1=Released"); idle
//!   reproduces the historical 0x03FF readback exactly.
//!   IF (0x04000202): write-1-to-clear. `raise_irq` lets devices (PPU,
//!   Step 06) set flag bits; the CPU/Bus clears them by writing 1.
//!
//! The C++ `raiseIrq` env-gated stderr debug print (GBA_IRQ_DEBUG) is
//! replaced by the `gta-log` trace below (same information, level-filtered).

use gta_log::gtrace;

/// IO register access type (GBATEK).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmioAccess {
    /// Read/write storage.
    Rw = 0,
    /// Read-only -- writes are ignored.
    Ro = 1,
    /// Write-only stub -- writes are stored, reads return them.
    Wo = 2,
}

/// One declared GBA I/O register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MmioReg {
    /// Absolute address (0x04000000 base).
    pub addr: u32,
    /// Declared width in bytes: 1, 2 or 4.
    pub size: u8,
    /// Access type.
    pub access: MmioAccess,
    /// GBATEK name; `""` for undocumented registers.
    pub name: &'static str,
    /// Reset value (GBATEK-documented where available).
    pub reset: u16,
}

const fn reg(addr: u32, size: u8, access: MmioAccess, name: &'static str, reset: u16) -> MmioReg {
    MmioReg {
        addr,
        size,
        access,
        name,
        reset,
    }
}

/// The 97-entry GBATEK I/O map -- a 1:1 port of `mmio_table.inc`.
///
/// Order matters: `find` returns the first covering entry (SIODATA32 and
/// SIOMULTI0 share 0x04000120 exactly like the C++ table), and the reset
/// pass applies entries in table order.
pub const KTABLE: [MmioReg; 97] = [
    reg(0x04000000, 2, MmioAccess::Rw, "DISPCNT", 0x0000),
    reg(0x04000002, 2, MmioAccess::Rw, "", 0x0000),
    reg(0x04000004, 2, MmioAccess::Rw, "DISPSTAT", 0x0000),
    reg(0x04000006, 2, MmioAccess::Ro, "VCOUNT", 0x0000),
    reg(0x04000008, 2, MmioAccess::Rw, "BG0CNT", 0x0000),
    reg(0x0400000A, 2, MmioAccess::Rw, "BG1CNT", 0x0000),
    reg(0x0400000C, 2, MmioAccess::Rw, "BG2CNT", 0x0000),
    reg(0x0400000E, 2, MmioAccess::Rw, "BG3CNT", 0x0000),
    reg(0x04000010, 2, MmioAccess::Wo, "BG0HOFS", 0x0000),
    reg(0x04000012, 2, MmioAccess::Wo, "BG0VOFS", 0x0000),
    reg(0x04000014, 2, MmioAccess::Wo, "BG1HOFS", 0x0000),
    reg(0x04000016, 2, MmioAccess::Wo, "BG1VOFS", 0x0000),
    reg(0x04000018, 2, MmioAccess::Wo, "BG2HOFS", 0x0000),
    reg(0x0400001A, 2, MmioAccess::Wo, "BG2VOFS", 0x0000),
    reg(0x0400001C, 2, MmioAccess::Wo, "BG3HOFS", 0x0000),
    reg(0x0400001E, 2, MmioAccess::Wo, "BG3VOFS", 0x0000),
    reg(0x04000020, 2, MmioAccess::Wo, "BG2PA", 0x0000),
    reg(0x04000022, 2, MmioAccess::Wo, "BG2PB", 0x0000),
    reg(0x04000024, 2, MmioAccess::Wo, "BG2PC", 0x0000),
    reg(0x04000026, 2, MmioAccess::Wo, "BG2PD", 0x0000),
    reg(0x04000028, 4, MmioAccess::Wo, "BG2X", 0x0000),
    reg(0x0400002C, 4, MmioAccess::Wo, "BG2Y", 0x0000),
    reg(0x04000030, 2, MmioAccess::Wo, "BG3PA", 0x0000),
    reg(0x04000032, 2, MmioAccess::Wo, "BG3PB", 0x0000),
    reg(0x04000034, 2, MmioAccess::Wo, "BG3PC", 0x0000),
    reg(0x04000036, 2, MmioAccess::Wo, "BG3PD", 0x0000),
    reg(0x04000038, 4, MmioAccess::Wo, "BG3X", 0x0000),
    reg(0x0400003C, 4, MmioAccess::Wo, "BG3Y", 0x0000),
    reg(0x04000040, 2, MmioAccess::Wo, "WIN0H", 0x0000),
    reg(0x04000042, 2, MmioAccess::Wo, "WIN1H", 0x0000),
    reg(0x04000044, 2, MmioAccess::Wo, "WIN0V", 0x0000),
    reg(0x04000046, 2, MmioAccess::Wo, "WIN1V", 0x0000),
    reg(0x04000048, 2, MmioAccess::Rw, "WININ", 0x0000),
    reg(0x0400004A, 2, MmioAccess::Rw, "WINOUT", 0x0000),
    reg(0x0400004C, 2, MmioAccess::Wo, "MOSAIC", 0x0000),
    reg(0x04000050, 2, MmioAccess::Rw, "BLDCNT", 0x0000),
    reg(0x04000052, 2, MmioAccess::Rw, "BLDALPHA", 0x0000),
    reg(0x04000054, 2, MmioAccess::Wo, "BLDY", 0x0000),
    reg(0x04000060, 2, MmioAccess::Rw, "SOUND1CNT_L", 0x0000),
    reg(0x04000062, 2, MmioAccess::Rw, "SOUND1CNT_H", 0x0000),
    reg(0x04000064, 2, MmioAccess::Rw, "SOUND1CNT_X", 0x0000),
    reg(0x04000068, 2, MmioAccess::Rw, "SOUND2CNT_L", 0x0000),
    reg(0x0400006C, 2, MmioAccess::Rw, "SOUND2CNT_H", 0x0000),
    reg(0x04000070, 2, MmioAccess::Rw, "SOUND3CNT_L", 0x0000),
    reg(0x04000072, 2, MmioAccess::Rw, "SOUND3CNT_H", 0x0000),
    reg(0x04000074, 2, MmioAccess::Rw, "SOUND3CNT_X", 0x0000),
    reg(0x04000078, 2, MmioAccess::Rw, "SOUND4CNT_L", 0x0000),
    reg(0x0400007C, 2, MmioAccess::Rw, "SOUND4CNT_H", 0x0000),
    reg(0x04000080, 2, MmioAccess::Rw, "SOUNDCNT_L", 0x0000),
    reg(0x04000082, 2, MmioAccess::Rw, "SOUNDCNT_H", 0x0000),
    reg(0x04000084, 2, MmioAccess::Rw, "SOUNDCNT_X", 0x0000),
    reg(0x040000A0, 4, MmioAccess::Wo, "FIFO_A", 0x0000),
    reg(0x040000A4, 4, MmioAccess::Wo, "FIFO_B", 0x0000),
    reg(0x040000B0, 4, MmioAccess::Wo, "DMA0SAD", 0x0000),
    reg(0x040000B4, 4, MmioAccess::Wo, "DMA0DAD", 0x0000),
    reg(0x040000B8, 2, MmioAccess::Wo, "DMA0CNT_L", 0x0000),
    reg(0x040000BA, 2, MmioAccess::Rw, "DMA0CNT_H", 0x0000),
    reg(0x040000BC, 4, MmioAccess::Wo, "DMA1SAD", 0x0000),
    reg(0x040000C0, 4, MmioAccess::Wo, "DMA1DAD", 0x0000),
    reg(0x040000C4, 2, MmioAccess::Wo, "DMA1CNT_L", 0x0000),
    reg(0x040000C6, 2, MmioAccess::Rw, "DMA1CNT_H", 0x0000),
    reg(0x040000C8, 4, MmioAccess::Wo, "DMA2SAD", 0x0000),
    reg(0x040000CC, 4, MmioAccess::Wo, "DMA2DAD", 0x0000),
    reg(0x040000D0, 2, MmioAccess::Wo, "DMA2CNT_L", 0x0000),
    reg(0x040000D2, 2, MmioAccess::Rw, "DMA2CNT_H", 0x0000),
    reg(0x040000D4, 4, MmioAccess::Wo, "DMA3SAD", 0x0000),
    reg(0x040000D8, 4, MmioAccess::Wo, "DMA3DAD", 0x0000),
    reg(0x040000DC, 2, MmioAccess::Wo, "DMA3CNT_L", 0x0000),
    reg(0x040000DE, 2, MmioAccess::Rw, "DMA3CNT_H", 0x0000),
    reg(0x04000100, 2, MmioAccess::Rw, "TM0CNT_L", 0x0000),
    reg(0x04000102, 2, MmioAccess::Rw, "TM0CNT_H", 0x0000),
    reg(0x04000104, 2, MmioAccess::Rw, "TM1CNT_L", 0x0000),
    reg(0x04000106, 2, MmioAccess::Rw, "TM1CNT_H", 0x0000),
    reg(0x04000108, 2, MmioAccess::Rw, "TM2CNT_L", 0x0000),
    reg(0x0400010A, 2, MmioAccess::Rw, "TM2CNT_H", 0x0000),
    reg(0x0400010C, 2, MmioAccess::Rw, "TM3CNT_L", 0x0000),
    reg(0x0400010E, 2, MmioAccess::Rw, "TM3CNT_H", 0x0000),
    reg(0x04000120, 4, MmioAccess::Rw, "SIODATA32", 0x0000),
    reg(0x04000120, 2, MmioAccess::Rw, "SIOMULTI0", 0x0000),
    reg(0x04000122, 2, MmioAccess::Rw, "SIOMULTI1", 0x0000),
    reg(0x04000124, 2, MmioAccess::Rw, "SIOMULTI2", 0x0000),
    reg(0x04000126, 2, MmioAccess::Rw, "SIOMULTI3", 0x0000),
    reg(0x04000128, 2, MmioAccess::Rw, "SIOCNT", 0x0000),
    reg(0x0400012A, 2, MmioAccess::Rw, "SIOMLT_SEND", 0x0000),
    reg(0x0400012A, 2, MmioAccess::Rw, "SIODATA8", 0x0000),
    reg(0x04000130, 2, MmioAccess::Ro, "KEYINPUT", 0x03FF),
    reg(0x04000132, 2, MmioAccess::Rw, "KEYCNT", 0x0000),
    reg(0x04000134, 2, MmioAccess::Rw, "RCNT", 0x0000),
    reg(0x04000140, 2, MmioAccess::Rw, "JOYCNT", 0x0000),
    reg(0x04000150, 4, MmioAccess::Rw, "JOY_RECV", 0x0000),
    reg(0x04000154, 4, MmioAccess::Rw, "JOY_TRANS", 0x0000),
    reg(0x04000200, 2, MmioAccess::Rw, "IE", 0x0000),
    reg(0x04000202, 2, MmioAccess::Rw, "IF", 0x0000),
    reg(0x04000204, 2, MmioAccess::Rw, "WAITCNT", 0x0000),
    reg(0x04000208, 2, MmioAccess::Rw, "IME", 0x0000),
    reg(0x04000300, 1, MmioAccess::Rw, "POSTFLG", 0x0001),
    reg(0x04000301, 1, MmioAccess::Wo, "HALTCNT", 0x0000),
];

/// IO window base (C++ `Mmio::kBase`).
pub const IO_BASE: u32 = 0x0400_0000;
/// IO window size in bytes (C++ `Mmio::kSize`; registry covers the first 1K).
pub const IO_SIZE: usize = 0x0000_0400;

/// Table-driven MMIO registry (C++ `Mmio`).
pub struct Mmio {
    regs: [u8; IO_SIZE],
    covered: [bool; IO_SIZE],
    keys_raw: u16,
}

impl Default for Mmio {
    fn default() -> Self {
        Self::new()
    }
}

impl Mmio {
    /// Zero storage, mark coverage, apply reset values (little-endian)
    /// -- exactly like the C++ constructor.
    pub fn new() -> Self {
        let mut regs = [0u8; IO_SIZE];
        let mut covered = [false; IO_SIZE];
        for r in KTABLE.iter() {
            let off = (r.addr - IO_BASE) as usize;
            for i in 0..r.size {
                covered[off + i as usize] = true;
                // C++ int-promotes the u16 reset; cast to u32 so 4-byte regs shift safely.
                regs[off + i as usize] = (u32::from(r.reset) >> (8 * i)) as u8;
            }
        }
        Self {
            regs,
            covered,
            keys_raw: 0,
        }
    }

    fn in_window(a: u32) -> bool {
        a >= IO_BASE && a < IO_BASE + IO_SIZE as u32
    }

    /// Entry covering `addr`, or `None` (first match wins -- C++ `find`).
    /// Returned by value (`MmioReg` is `Copy`); the C++ pointer form is an
    /// implementation detail the tests never observe.
    pub fn find(addr: u32) -> Option<MmioReg> {
        if !Self::in_window(addr) {
            return None;
        }
        KTABLE
            .iter()
            .find(|r| addr >= r.addr && addr < r.addr + u32::from(r.size))
            .copied()
    }

    /// Live KEYINPUT byte (Step 14): 0=Pressed, 1=Released, bits 10-15 unused.
    /// `keys_raw` = raw pressed bits fed by `Bus::set_key`; idle (0)
    /// reproduces byte0=0xFF, byte1=0x03 => 0x03FF exactly as before.
    fn key_input_byte(&self, off: usize) -> Option<u8> {
        match off {
            0x130 => Some((!self.keys_raw & 0xFF) as u8),
            0x131 => Some((!(self.keys_raw >> 8) & 0x03) as u8),
            _ => None,
        }
    }

    fn read_byte(&self, off: usize) -> u8 {
        if let Some(v) = self.key_input_byte(off) {
            return v;
        }
        // Undeclared IO byte: 0xFF-ish default, never crash (Step 03 notes).
        if !self.covered[off] {
            return 0xFF;
        }
        self.regs[off]
    }

    /// Read `size` bytes (1..4) at `addr`. `None` when the address is outside
    /// the IO window (caller must not call this for those -- the Bus checks
    /// the window first). Bytes past the window end read as 0xFF, matching
    /// the C++ byte loop.
    pub fn read(&self, addr: u32, size: u8) -> Option<u32> {
        if !Self::in_window(addr) {
            return None;
        }
        let mut v = 0u32;
        for i in 0..size {
            let a = addr + u32::from(i);
            let b = if Self::in_window(a) {
                self.read_byte((a - IO_BASE) as usize)
            } else {
                0xFF
            };
            v |= (b as u32) << (8 * i);
        }
        Some(v)
    }

    fn write_byte(&mut self, off: usize, v: u8) {
        // IF (0x04000202): write-1-to-clear (GBATEK).
        if (0x202..0x204).contains(&off) {
            self.regs[off] &= !v;
            return;
        }
        if let Some(r) = Self::find(IO_BASE + off as u32) {
            if r.access == MmioAccess::Ro {
                return; // RO: ignore writes
            }
        }
        self.regs[off] = v;
    }

    /// Write `size` bytes (1..4). Per-byte access enforcement + IF
    /// write-1-to-clear. Returns `false` only for addresses outside the IO
    /// window; unknown (uncovered) IO bytes drop the write.
    pub fn write(&mut self, addr: u32, size: u8, val: u32) -> bool {
        if !Self::in_window(addr) {
            return false;
        }
        for i in 0..size {
            let a = addr + u32::from(i);
            if !Self::in_window(a) {
                continue;
            }
            let off = (a - IO_BASE) as usize;
            if !self.covered[off] {
                continue; // unknown IO: drop write
            }
            self.write_byte(off, (val >> (8 * i)) as u8);
        }
        true
    }

    /// Device hook: set IF flag bits (OR). Used by the PPU from Step 06 on.
    pub fn raise_irq(&mut self, mask: u16) {
        let prev = u32::from(self.regs[0x202]) | (u32::from(self.regs[0x203]) << 8);
        self.regs[0x202] |= (mask & 0xFF) as u8;
        self.regs[0x203] |= (mask >> 8) as u8;
        gtrace!("raiseIrq mask={:#04x} prev_if={:#04x}", mask, prev);
    }

    /// Step 14: raw pressed KEYINPUT bits fed by `Bus::set_key`.
    pub fn set_keys_raw(&mut self, raw: u16) {
        self.keys_raw = raw;
    }

    /// Current raw pressed bits (0 = idle).
    pub fn keys_raw(&self) -> u16 {
        self.keys_raw
    }

    /// Registry storage (C++ `storage()`); the Bus exposes it as `io()`.
    pub fn storage(&self) -> &[u8] {
        &self.regs
    }

    /// Number of declared registers (97).
    pub fn reg_count() -> usize {
        KTABLE.len()
    }
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): the registry bytes only -- `covered` is
// rebuilt from KTABLE in the constructor (C++ comment kept 1:1).
// ---------------------------------------------------------------------------
impl Mmio {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        w.bytes(&self.regs);
    }
    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        r.bytes(&mut self.regs); // covered is rebuilt from the table in new()
        r.ok()
    }
}
