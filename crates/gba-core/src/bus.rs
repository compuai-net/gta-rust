//! bus.rs -- memory bus + MMIO routing (Rust rewrite of
//! gba-emulator/src/core/bus.{hpp,cpp}).
//!
//! The C++ `Bus` routes reads/writes across BIOS-shim / EWRAM / IWRAM
//! (+mirror) / IO window / palette / VRAM / OAM / cartridge ROM and the cart
//! save windows, owns the MMIO registry ([`Mmio`]), the HALT latch and the
//! live key state.
//!
//! # Region map (1:1 with the C++ IS_* macros in bus.cpp)
//!
//! | Range                    | Region                          |
//! |--------------------------|---------------------------------|
//! | 0x00000000..0x00003FFF   | BIOS (fake shim vectors, RO)    |
//! | 0x02000000..0x027FFFFF   | EWRAM 256K (8M-mirrored by mask)|
//! | 0x03000000..0x03007FFF   | IWRAM 32K                       |
//! | 0x03FFFF00..0x03FFFFFF   | IWRAM mirror (GBATEK)           |
//! | 0x04000000..0x0400063F   | IO window (MMIO registry; the   |
//! |                          | upper bound is a vestigial      |
//! |                          | Step-10 extension, kept as-is)  |
//! | 0x05000000..0x050003FF   | Palette (512 entries)           |
//! | 0x06000000..0x06017FFF   | VRAM 96K (flat, no mirror)      |
//! | 0x07000000..0x070003FF   | OAM 1K                          |
//! | 0x08000000..0x0A000000   | cartridge ROM (mirrored by size)|
//! | 0x0DFFFF00..0x0DFFFFFF   | EEPROM DMA3 window (Step 11)    |
//! | 0x0E000000..0x0E010000   | cart SRAM/Flash window (Step 11)|
//! | anything else            | open bus -> last fetched opcode (GBATEK) |
//!
//! # Device routing (Phase 4: timers + DMA + PPU hooks LIVE)
//!
//! The timer window (0x04000100..0x110) is owned by the [`Timers`] block
//! (live counters; reads/writes bypass the registry, C++ parity). The DMA
//! window (0x040000B0..0xE0) serves the LIVE channel state on reads -- the
//! busy-bit poll loops depend on it (Step 10c lesson) -- and fires the
//! channel decode on writes (the registry ALSO stores the bytes, C++ parity).
//! Every access runs `dma_drain` first (C++ `dma_.drain(a)` at the top of all
//! six accessors). The PPU DISPSTAT/VCOUNT hooks read the end-of-step sync
//! snapshot (see [`Bus::set_ppu_sync`] + the ppu.rs module docs); the C++
//! reads the PPU live through the same pointer. The cart-media engine
//! ([`CartSave`], Phase 5) owns the 0x0E/0x0D cart windows and CARTCNT.
//!
//! The sound window (0x04000060..0x040000AF) IS routed to the ported APU
//! when one is attached ([`Bus::attach_apu`]), exactly like the C++ `apu_`
//! hook; CARTCNT (0x040000F8) lives inside [`CartSave`] (C++
//! `CartSave::cartCnt_` defaults to 1 = unlocked).
//!
//! # Documented deviations from the C++ reference
//!
//! * Word/halfword reads use byte-wise wrapping loads instead of the C++
//!   `memcpy`, which reads past a region end for unaligned or
//!   region-end-crossing accesses (UB there). Byte-identical for every
//!   in-bounds aligned access; deterministic elsewhere.
//! * An empty cartridge ROM reads 0 deterministically; the C++ reference
//!   dereferences a null/empty buffer (UB).

use crate::apu::Apu;
use crate::texwatch::{DmaEvent, Event, Region, TexWatch, fnv1a64};
use crate::cart_save::CartSave;
use crate::dma::{Dma, DMA_BASE, DMA_SPAN};
use crate::mmio::Mmio;
use crate::timers::Timers;

/// Memory bus interface used by the CPU interpreter (C++ `Bus` public API).
///
/// `pc` is the address of the instruction performing the access (used for
/// trace attribution); `trace` disables tracing for fetch-path accesses that
/// must not pollute the memory log (the C++ `trace` parameter, default true).
pub trait MemBus {
    fn read32(&mut self, addr: u32, pc: u32, trace: bool) -> u32;
    fn read16(&mut self, addr: u32, pc: u32, trace: bool) -> u16;
    fn read8(&mut self, addr: u32, pc: u32, trace: bool) -> u8;
    fn write32(&mut self, addr: u32, val: u32, pc: u32);
    fn write16(&mut self, addr: u32, val: u16, pc: u32);
    fn write8(&mut self, addr: u32, val: u8, pc: u32);

    /// Device hook (PPU/timers): raise IF bits by OR. A direct write to IF
    /// (0x04000202) is write-1-to-clear, so devices cannot raise an IRQ by
    /// writing the register (GBATEK).
    fn raise_irq(&mut self, mask: u16);

    /// Step 06 HALT mode: a HALTCNT write latched a halt request; the CPU
    /// consumes it at its next instruction boundary. Returns true once.
    fn consume_halt(&mut self) -> bool;

    /// True when a real BIOS image is loaded at 0x00000000. The CPU's SWI
    /// dispatch runs the BIOS-less native services ONLY when this is false:
    /// with a real BIOS the SWI vector at 0x08 transfers control to the
    /// BIOS handler, which performs the service itself (running the native
    /// service too would clobber r0-r3 before the handler reads them).
    /// Default false (test buses = BIOS-less native bridge).
    fn has_bios(&self) -> bool {
        false
    }
}

/// Memory-trace callback (C++ `Bus::setMemTrace` stores one of these).
pub type MemTraceFn = dyn FnMut(&MemTrace);

/// One traced memory access (C++ `MemTraceFn` arguments).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemTrace {
    /// Absolute address.
    pub addr: u32,
    /// Value observed (read result / written value).
    pub val: u32,
    /// Access width in bytes (1, 2 or 4).
    pub size: u8,
    /// PC of the accessing instruction (trace attribution).
    pub pc: u32,
    /// True for writes, false for reads.
    pub is_write: bool,
}

fn is_bios(a: u32) -> bool {
    a < 0x0000_4000
}
fn is_ewram(a: u32) -> bool {
    (0x0200_0000..0x0280_0000).contains(&a)
}
fn is_iwram(a: u32) -> bool {
    (0x0300_0000..0x0300_8000).contains(&a)
}
/// GBATEK: 03007F00..03007FFF is mirrored at 03FFFF00..03FFFFFF (256 bytes)
/// so the user IRQ handler can be fetched via [03FFFFFC].
fn is_iwram_mirror(a: u32) -> bool {
    (0x03FF_FF00..0x0400_0000).contains(&a)
}
fn is_io(a: u32) -> bool {
    (0x0400_0000..0x0400_0640).contains(&a)
}
fn is_palette(a: u32) -> bool {
    (0x0500_0000..0x0500_0400).contains(&a)
}
fn is_vram(a: u32) -> bool {
    (0x0600_0000..0x0601_8000).contains(&a)
}
fn is_oam(a: u32) -> bool {
    // OAM is a single 1 KiB array (GBATEK / mGBA `GBAOAM` union):
    // 128 attribute entries of 8 bytes. The 32 affine matrices are
    // interleaved INSIDE it (matrix k: pa/pb/pc/pd at k*32+6/+14/+22/+30),
    // not in a second half at 0x07000400 -- that address is unmapped.
    (0x0700_0000..0x0700_0400).contains(&a)
}
fn is_rom(a: u32) -> bool {
    (0x0800_0000..0x0A00_0000).contains(&a)
}
fn is_cart_sram(a: u32) -> bool {
    (0x0E00_0000..0x0E01_0000).contains(&a)
}
fn is_cart_eep(a: u32) -> bool {
    (0x0D00_0000..0x0E00_0000).contains(&a)
}

/// Fake GBA BIOS (Step 06 shim): vector table + GBATEK IRQ dispatch handler.
/// 1:1 port of `bios_shim.inc` (generated by scripts/gen-bios-shim.py).
const fn bios_shim() -> [u32; 128] {
    let mut t = [0u32; 128];
    t[0] = 0xE1B0F00E;
    t[1] = 0xEAFFFFFE;
    t[2] = 0xE1B0F00E;
    t[3] = 0xEAFFFFFE;
    t[4] = 0xEAFFFFFE;
    t[5] = 0xEAFFFFFE;
    t[6] = 0xEA000048;
    t[7] = 0xEA000047;
    // 0x140: IRQ handler (stmfd/ldr/add/ldr/ldmfd/subs); 0x160: the
    // 0x03007FFC literal-pool word. Indices verified against the generated
    // bios_shim.inc programmatically (an earlier port transcription sat the
    // block 16 words low at 0x100/0x120 -- the IRQ vector branched to 0x140
    // and executed zeros).
    t[80] = 0xE92D500F;
    t[81] = 0xE59F0014;
    t[82] = 0xE28FE000;
    t[83] = 0xE590F000;
    t[84] = 0xE8BD500F;
    t[85] = 0xE25EF004;
    t[88] = 0x03007FFC;
    t
}
const BIOS_SHIM: [u32; 128] = bios_shim();

fn bios_word(a: u32) -> u32 {
    if a < 0x200 {
        BIOS_SHIM[(a >> 2) as usize]
    } else {
        0
    }
}

/// Little-endian word load with byte-wise wrap inside the region (see the
/// module deviation note: the C++ `memcpy` form is UB past a region end).
fn le_word(buf: &[u8], idx: usize) -> u32 {
    let mut v = 0u32;
    for i in 0..4usize {
        v |= (buf[(idx + i) % buf.len()] as u32) << (8 * i);
    }
    v
}

fn put_word(buf: &mut [u8], idx: usize, v: u32) {
    for i in 0..4usize {
        buf[(idx + i) % buf.len()] = (v >> (8 * i)) as u8;
    }
}

fn put_half(buf: &mut [u8], idx: usize, v: u16) {
    buf[idx % buf.len()] = v as u8;
    buf[(idx + 1) % buf.len()] = (v >> 8) as u8;
}

/// The GBA memory bus (C++ `Bus`).
pub struct Bus {
    ewram: [u8; 0x40000],
    iwram: [u8; 0x8000],
    mmio: Mmio,
    /// Vestigial in the C++ reference (0x04000400..0x04003FFF reserved);
    /// kept so the Phase 5 savestate layout parity stays trivial.
    _reserved: [u8; 0x3C00],
    palette: [u16; 0x200],
    vram: [u8; 0x18000],
    oam: [u8; 0x400],
    rom: Vec<u8>,
    trace_fn: Option<Box<MemTraceFn>>,
    apu: Option<Apu>,
    /// DMA channels (C++ `Bus` owns `Dma dma_`; data-only in Rust -- the
    /// execution logic lives in the Bus methods, see dma.rs module docs).
    dma: Dma,
    /// Re-entrancy guard bitmask: bit `c` set while channel `c` is running.
    /// mGBA parity: mGBA serialises DMA through its timing scheduler (one
    /// unit per event, `performingDMA` flag in dma.c), so a running channel
    /// is NEVER re-entered by its own bus writes. Our drain-on-access design
    /// must enforce the same invariant (see `dma_run_channel`). Transient
    /// runtime state -- deliberately NOT part of savestates.
    dma_running: u8,
    /// Timer block (C++ `Bus` owns `Timers timers_` with a `Bus*` backref;
    /// the Rust tick loop lives in `Bus::step_timers` for the same reason).
    timers: Timers,
    /// PPU DISPSTAT-flag / VCOUNT snapshot (Rust-structure divergence --
    /// ppu.rs module docs; refreshed at the end of every `Ppu::step`).
    ppu_flags: u16,
    ppu_line: i32,
    /// Cartridge backup engine (Step 11 / Phase 5): C++ `Bus` owns
    /// `CartSave cartSave_` incl. the CARTCNT register (default 1 = unlocked,
    /// no HW protect exists).
    cart: CartSave,
    /// DMA3 EEPROM write-size context (mGBA `nextCount`): set by
    /// `dma_run_channel` to the remaining transfer count before each
    /// write to the EEPROM window; 0 = CPU context (write_size = 1).
    dma_eeprom_write_size: u32,
    halt_req: bool,
    keys: u16,
    /// Optional real GBA BIOS image (16 KB) served at 0x00000000. Unset ->
    /// the BIOS-less shim (default; parity-preserving). Loaded via --bios
    /// (emibios / a user-supplied gba_bios.bin). NOT part of savestates.
    bios: [u8; 0x4000],
    bios_loaded: bool,
    /// True when the CPU last EXECUTED from the BIOS region
    /// (0x00000000..0x00003FFF). Only a fetch updates it; data
    /// accesses, DMA and MMIO polling never do. Gates BIOS access:
    /// a data access to the BIOS region while this is false returns
    /// `bios_prefetch` instead of the BIOS image (mGBA LOAD_BIOS).
    /// A plain bool, not `addr >> 28`: BIOS and ROM both sit in the
    /// first 256 MB, so a region number cannot tell them apart.
    /// Non-serialized runtime state (rebuilt by the first fetch
    /// after a savestate load).
    exec_in_bios: bool,
    /// mGBA `biosPrefetch`: the second prefetch word captured when the
    /// CPU leaves the BIOS region (mGBA: cpu->prefetch[1] on region
    /// change). Returned for BIOS data accesses while `exec_in_bios`
    /// is false. Zero until the CPU has run BIOS code.
    bios_prefetch: u32,
    last_fetch: u32,

    /// Open-bus value (GBATEK "Reading from Unused Memory"): the most
    /// recent instruction word fetched by the CPU. Unmapped reads
    /// return this (rotated by address alignment), not 0. Thumb
    /// fetches are duplicated into both halves (LSW = MSW).
    /// Non-serialized runtime state, rebuilt by the first fetch
    /// after a savestate load.
    open_bus_word: u32,
    /// Diagnostic scratch for 0x0D000000..0x0D00FFFF (gated, default off).
    /// zeldadiag probe: tests whether the Minish-Cap boot loop (polls bit0 of
    /// [0x0D000000]) is satisfiable if that region were RAM-like.
    diag0d: Vec<u8>,
    pub diag0d_on: bool,
    /// texwatch: Texture-Load Debug-Rig (gated, default None = off).
    pub texwatch: Option<TexWatch>,
}

impl Default for Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Bus {
    pub fn new() -> Self {
        Self {
            ewram: [0u8; 0x40000],
            iwram: [0u8; 0x8000],
            mmio: Mmio::new(),
            _reserved: [0u8; 0x3C00],
            palette: [0u16; 0x200],
            vram: [0u8; 0x18000],
            oam: [0u8; 0x400],
            rom: Vec::new(),
            trace_fn: None,
            apu: None,
            dma: Dma::new(),
            dma_running: 0,
            timers: Timers::new(),
            ppu_flags: 0,
            ppu_line: 0,
            cart: CartSave::new(),
            dma_eeprom_write_size: 0,
            halt_req: false,
            keys: 0,
            bios: [0u8; 0x4000],
            bios_loaded: false,
            exec_in_bios: false,
            bios_prefetch: 0,
            last_fetch: 0,
            diag0d: Vec::new(),
            open_bus_word: 0,
            diag0d_on: false,
            texwatch: None,
        }
    }

    /// texwatch: enable the texture-load debug rig (gated; default off =
    /// zero-cost `is_some()` checks on the write paths).
    pub fn texwatch_enable(&mut self) {
        self.texwatch = Some(TexWatch::new());
    }

    /// texwatch: drain all events recorded since the last call.
    pub fn texwatch_take(&mut self) -> Vec<Event> {
        match self.texwatch.as_mut() {
            Some(tw) => tw.take(),
            None => Vec::new(),
        }
    }

    /// texwatch: events dropped because of the capacity cap.
    pub fn texwatch_dropped(&self) -> u64 {
        self.texwatch.as_ref().map(|t| t.dropped).unwrap_or(0)
    }

    /// texwatch: hash the destination range of a DMA transfer (VRAM /
    /// PALETTE / OAM only; 0 = range not in a watched region). Capped at
    /// 0x6000 bytes per region view.
    fn tw_hash_dst(&self, lo: u32, hi: u32) -> u64 {
        if hi <= lo {
            return 0;
        }
        // VRAM overlap?
        let vlo = lo.max(0x0600_0000);
        let vhi = hi.min(0x0601_8000);
        if vlo < vhi {
            let a = (vlo - 0x0600_0000) as usize;
            let b = ((vhi - 0x0600_0000) as usize).min(a + 0x6000).min(self.vram.len());
            return fnv1a64(&self.vram[a..b.max(a)]);
        }
        // Palette overlap? (palette ist u16[0x200]; Byte-Range -> Entry-Fenster,
        // aufgaerundet -- reicht fuer Change-Detection)
        let plo = lo.max(0x0500_0000);
        let phi = hi.min(0x0500_0400);
        if plo < phi {
            let a = (plo - 0x0500_0000) as usize / 2;
            let b = (((phi - 0x0500_0000) as usize) + 1) / 2;
            let b = b.min(self.palette.len());
            let mut v = Vec::with_capacity((b - a) * 2);
            for i in a..b {
                v.extend_from_slice(&self.palette[i].to_le_bytes());
            }
            return fnv1a64(&v);
        }
        // OAM overlap?
        let olo = lo.max(0x0700_0000);
        let ohi = hi.min(0x0700_0400);
        if olo < ohi {
            let a = (olo & 0x3FF) as usize;
            let b = ((ohi & 0x3FF) as usize).max(a);
            return fnv1a64(&self.oam[a..b.min(self.oam.len())]);
        }
        0
    }

    /// texwatch: sample-hash the source range of a DMA transfer (first 256
    /// bytes of any mapped region; 0 = unmapped). Proves the LZ source data.
    fn tw_hash_src(&self, lo: u32, hi: u32) -> u64 {
        const SAMPLE: usize = 256;
        if hi <= lo {
            return 0;
        }
        if lo >= 0x0800_0000 && lo < 0x0A00_0000 {
            // ROM (waitstate/mapped windows handled by cart; here raw rom)
            let a = (lo - 0x0800_0000) as usize;
            if a < self.rom.len() {
                let end = ((hi - 0x0800_0000) as usize).min(self.rom.len());
                let b = a + SAMPLE.min(end - a);
                return fnv1a64(&self.rom[a..b]);
            }
            return 0;
        }
        if lo >= 0x0200_0000 && lo < 0x0280_0000 {
            let a = (lo & 0x3F_FFFF) as usize;
            let end = ((hi & 0x3F_FFFF) as usize).min(0x40000);
            let b = a + SAMPLE.min(end.saturating_sub(a));
            return fnv1a64(&self.ewram[a..b.max(a)]);
        }
        if lo >= 0x0300_0000 && lo < 0x0300_8000 {
            let a = (lo & 0x7FFF) as usize;
            let end = ((hi & 0x7FFF) as usize).min(0x8000);
            let b = a + SAMPLE.min(end.saturating_sub(a));
            return fnv1a64(&self.iwram[a..b.max(a)]);
        }
        if lo >= 0x0600_0000 && lo < 0x0601_8000 {
            let a = (lo - 0x0600_0000) as usize;
            let end = ((hi - 0x0600_0000) as usize).min(0x18000);
            let b = a + SAMPLE.min(end.saturating_sub(a));
            return fnv1a64(&self.vram[a..b.max(a)]);
        }
        0
    }

    /// Enable the 0x0D000000 diagnostic scratch region (size bytes, zeroed).
    pub fn enable_diag0d(&mut self, size: usize) {
        self.diag0d = vec![0u8; size];
        self.diag0d_on = true;
    }

    /// Index into the diagnostic scratch for address `a`, or None when the
    /// region is disabled / out of range.
    fn diag0d_idx(&self, a: u32) -> Option<usize> {
        if self.diag0d_on && (0x0D00_0000..0x0D01_0000).contains(&a) {
            let i = (a - 0x0D00_0000) as usize;
            if i < self.diag0d.len() {
                Some(i)
            } else {
                None
            }
        } else {
            None
        }
    }

    /// Load a cartridge ROM from disk (C++ `Bus::loadRom`). An empty file
    /// or a missing file returns false, exactly like the C++ `size > 0`
    /// contract.
    pub fn load_rom(&mut self, path: &str) -> bool {
        match std::fs::read(path) {
            Ok(data) => {
                let non_empty = !data.is_empty();
                self.rom = data;
                non_empty
            }
            Err(_) => false,
        }
    }

    /// Load ROM bytes directly (test seam; the C++ path always goes through
    /// a file, but the observable bus behaviour is identical).
    pub fn load_rom_bytes(&mut self, data: Vec<u8>) {
        self.rom = data;
    }

    /// Load a real GBA BIOS image (16 KB) to serve at 0x00000000 instead of
    /// the BIOS-less shim. Returns false if the image is empty or oversized.
    /// Not serialized in savestates; re-load after Machine::new().
    pub fn load_bios(&mut self, data: &[u8]) -> bool {
        if data.is_empty() || data.len() > 0x4000 {
            return false;
        }
        self.bios.fill(0);
        self.bios[..data.len()].copy_from_slice(data);
        self.bios_loaded = true;
        // Cold-boot POST state. A real BIOS replacement (emibios) reads
        // POSTFLG (0x04000300) at its reset vector and branches to the
        // cold-boot path when POSTFLG != 1. The power-on value the BIOS
        // observes must therefore be 0. The BIOS-less default registry reset
        // stays 0x01 (GBATEK) so the C++ savestate-blob parity gate is
        // untouched; this write only happens on the --bios path.
        self.mmio.write(0x0400_0300, 1, 0);
        true
    }

    /// True when a real BIOS image has been loaded (boot enters at 0x0).
    pub fn has_bios(&self) -> bool {
        self.bios_loaded
    }

    /// Read a word from the BIOS region: the loaded image when present,
    /// otherwise the BIOS-less shim (byte-identical to the default path).
    fn bios_read_word(&self, a: u32) -> u32 {
        if self.bios_loaded && (a as usize) < self.bios.len() {
            le_word(&self.bios, (a as usize) & !3)
        } else {
            bios_word(a)
        }
    }

    /// BIOS data-access gate (mGBA LOAD_BIOS / LOAD_BIOS_16 / LOAD_BIOS_8):
    /// only code EXECUTING from the BIOS region may read the BIOS image.
    /// From anywhere else (ROM/IWRAM/...) the caller sees `bios_prefetch`,
    /// the word captured when the CPU last left the BIOS -- NOT the
    /// BIOS bytes at the requested address. Unloaded BIOS (shim path)
    /// addresses >= 0x4000, and the no-BIOS case are unchanged (the
    /// shim is data-accessible by design; the gating only applies when a
    /// real BIOS image is loaded).
    fn bios_data_word(&self, a: u32) -> u32 {
        if self.bios_loaded && a >= 0x4000 {
            return 0; // mGBA: GBALoadBad -> 0 in this core
        }
        if self.bios_loaded && !self.exec_in_bios {
            return self.bios_prefetch;
        }
        self.bios_read_word(a)
    }

    /// Track the region the CPU executed from (mGBA GBASetActiveRegion,
    /// called on every fetch). Called from the fetch paths only;
    /// `pc == fetch address` and `trace == false` are the fetch markers,
    /// and DMA passes pc=0 so it never updates this. On LEAVING the
    /// BIOS region, capture the prefetch word (mGBA: cpu->prefetch[1]),
    /// approximated here by the next word after the last BIOS fetch.
    fn note_fetch(&mut self, addr: u32) {
        let in_bios = addr < 0x4000;
        if in_bios != self.exec_in_bios {
            // Leaving the BIOS region: capture the prefetch word (the
            // word after the last BIOS fetch), as mGBA does on region
            // change. The address check is on the LAST fetch (addr
            // here is already outside the BIOS).
            if self.exec_in_bios && self.last_fetch < 0x4000 {
                self.bios_prefetch =
                    self.bios_read_word(self.last_fetch.wrapping_add(4));
            }
            self.exec_in_bios = in_bios;
        }
        self.last_fetch = addr;
    }

    pub fn rom(&self) -> &[u8] {
        &self.rom
    }
    pub fn rom_size(&self) -> usize {
        self.rom.len()
    }
    pub fn ewram_mut(&mut self) -> &mut [u8] {
        &mut self.ewram
    }
    pub fn iwram_mut(&mut self) -> &mut [u8] {
        &mut self.iwram
    }
    pub fn palette_mut(&mut self) -> &mut [u16] {
        &mut self.palette
    }
    pub fn vram_mut(&mut self) -> &mut [u8] {
        &mut self.vram
    }
    pub fn oam_mut(&mut self) -> &mut [u8] {
        &mut self.oam
    }
    /// MMIO registry storage (C++ `Bus::io()`).
    pub fn io_storage(&self) -> &[u8] {
        self.mmio.storage()
    }
    pub fn mmio(&self) -> &Mmio {
        &self.mmio
    }
    pub fn mmio_mut(&mut self) -> &mut Mmio {
        &mut self.mmio
    }

    /// Step 11: CARTCNT register value (default 1 = unlocked).
    pub fn cart_cnt(&self) -> u8 {
        self.cart.cart_cnt()
    }

    /// The cartridge backup engine (C++ `Bus::cartSave()`).
    pub fn cart_save(&self) -> &CartSave {
        &self.cart
    }
    pub fn cart_save_mut(&mut self) -> &mut CartSave {
        &mut self.cart
    }

    /// Device hook: set IF flag bits (OR) -- C++ `Bus::raiseIrq`.
    pub fn raise_irq(&mut self, mask: u16) {
        self.mmio.raise_irq(mask);
    }

    /// Step 06: HALT mode. A write to HALTCNT (0x04000301, bit0=0) latches a
    /// halt request; the CPU consumes it at its next instruction boundary
    /// (GBATEK "Low Power Mode").
    pub fn request_halt(&mut self) {
        self.halt_req = true;
    }
    pub fn consume_halt(&mut self) -> bool {
        std::mem::replace(&mut self.halt_req, false)
    }

    /// Step 14: live KEYINPUT (GBATEK 0x04000130, halfword R, 0=pressed).
    /// Transient input -- NOT part of savestates (held keys are not machine
    /// state). Idle (nothing pressed) reproduces the historical 0x03FF
    /// readback exactly.
    pub fn set_key(&mut self, key_mask: u16, pressed: bool) {
        if pressed {
            self.keys |= key_mask;
        } else {
            self.keys &= !key_mask;
        }
        self.mmio.set_keys_raw(self.keys);
    }
    pub fn keys(&self) -> u16 {
        self.keys
    }

    /// Step 10: attach the APU so the Bus routes the sound MMIO window
    /// (0x04000060..0x040000AF) to it (takes precedence over the generic
    /// registry). Null -> sound writes fall through to the registry, exactly
    /// like the C++ `apu_` hook.
    pub fn attach_apu(&mut self, apu: Apu) {
        self.apu = Some(apu);
    }
    pub fn apu(&self) -> Option<&Apu> {
        self.apu.as_ref()
    }

    /// Mutable access to the attached APU (the Machine audio pump drives it;
    /// C++ reaches the same single instance through the `apu_` pointer).
    pub fn apu_mut(&mut self) -> Option<&mut Apu> {
        self.apu.as_mut()
    }

    /// C++ `Bus::dma()` accessor.
    pub fn dma(&self) -> &Dma {
        &self.dma
    }
    pub fn dma_mut(&mut self) -> &mut Dma {
        &mut self.dma
    }

    /// MMIO registry bytes (C++ `Bus::io()` -- the PPU's raw io16 source).
    pub fn io_bytes(&self) -> &[u8] {
        self.mmio.storage()
    }
    /// Palette RAM words (C++ `Bus::palette()`).
    pub fn palette_words(&self) -> &[u16] {
        &self.palette
    }
    /// IWRAM bytes (raw, no drain side effects).
    pub fn iwram_bytes(&self) -> &[u8] {
        &self.iwram
    }
    /// EWRAM bytes (raw, no drain side effects).
    pub fn ewram_bytes(&self) -> &[u8] {
        &self.ewram
    }
    /// VRAM bytes (C++ `Bus::vram()`).
    pub fn vram_bytes(&self) -> &[u8] {
        &self.vram
    }
    /// OAM bytes (C++ `Bus::oam()`).
    pub fn oam_bytes(&self) -> &[u8] {
        &self.oam
    }

    /// Rust-structure divergence (ppu.rs module docs): the C++ Bus reads the
    /// PPU live (`dispstatFlags()`/`line()`); this snapshot is refreshed at
    /// the end of every `Ppu::step` and serves the DISPSTAT/VCOUNT read
    /// paths. Observationally identical for every CPU read (PPU state only
    /// changes inside `step`, which runs between CPU steps).
    pub fn set_ppu_sync(&mut self, flags: u16, line: i32) {
        self.ppu_flags = flags;
        self.ppu_line = line;
    }

    /// Timer block accessor (C++ `Bus::timers()`; diagnostics: `ovf_total`).
    pub fn timers(&self) -> &Timers {
        &self.timers
    }

    /// C++ `Bus::stepTimers(c)` -> `Timers::step(c)`: advance timers 0-3 by
    /// `cycles` master-clock cycles; raise IRQs and clock the APU sound
    /// FIFOs (the tick loop lives here because it needs the bus backref --
    /// the C++ `Timers` holds the same pointer).
    pub fn step_timers(&mut self, cycles: u32) {
        if cycles == 0 {
            return;
        }
        let cycles = u64::from(cycles);
        for i in 0..4usize {
            self.timers.t[i].overflows = 0;
            if self.timers.t[i].ctrl & 0x80 == 0 {
                self.timers.t[i].acc = 0;
                continue; // disabled
            }
            let ticks: u64;
            if i > 0 && (self.timers.t[i].ctrl & 0x04) != 0 {
                // GBATEK bit 2 = Count-up Timing: one tick per overflow of
                // the previous timer (already processed in this same step,
                // loop 0..3). NB: the mask is 0x04 (bit 2), NOT 0x02 -- bit
                // 1 is the prescaler LSB, and testing it made prescaler
                // codes 2/3 look "cascaded" (the C++ lesson comment).
                ticks = self.timers.t[i - 1].overflows;
                self.timers.t[i].acc = 0;
            } else {
                // C++'s `div == 0` guard is dead code (kDiv has no zero).
                let div = u64::from(Timers::divider(self.timers.t[i].ctrl));
                self.timers.t[i].acc += cycles;
                ticks = self.timers.t[i].acc / div;
                self.timers.t[i].acc -= ticks * div;
            }
            let mut n = ticks;
            while n > 0 {
                n -= 1; // C++ `while (ticks--)`
                self.timers.t[i].counter = self.timers.t[i].counter.wrapping_add(1);
                if self.timers.t[i].counter == 0 {
                    // 0xFFFF wrapped
                    self.timers.t[i].counter = self.timers.t[i].reload;
                    self.timers.t[i].overflows += 1;
                    self.timers.ovf_total[i] += 1;
                    // Step 10: the DMA-sound FIFOs replay one 8-bit sample
                    // per overflow of their selected timer (SOUNDCNT_H bit
                    // 10/14) -- regardless of the Timer IRQ-enable bit.
                    if let Some(apu) = self.apu.as_mut() {
                        apu.on_timer_overflow(i as i32);
                    }
                    // GBATEK TMxH bit 6 = Timer IRQ Enable. Bit 2 is the
                    // count-up/cascade flag -- testing bit 2 here (the old
                    // C++ code) missed "IRQ on without cascade" and fired
                    // spurious IRQs for "cascade without IRQ". IF flags per
                    // GBATEK: Timer0..3 are bits 3..6 (bit 2 is the
                    // V-Counter match flag).
                    if self.timers.t[i].ctrl & 0x40 != 0 {
                        self.raise_irq(1u16 << (3 + i));
                    }
                }
            }
        }
    }

    /// Install a memory-trace callback (C++ `Bus::setMemTrace`). The C++
    /// signature is (addr, val, size, pc, isWrite); reads trace only when
    /// the caller passes `trace = true`, writes always trace.
    pub fn set_mem_trace(&mut self, f: impl FnMut(&MemTrace) + 'static) {
        self.trace_fn = Some(Box::new(f));
    }

    fn trace_emit(&mut self, addr: u32, val: u32, size: u8, pc: u32, is_write: bool) {
        if let Some(f) = self.trace_fn.as_mut() {
            f(&MemTrace {
                addr,
                val,
                size,
                pc,
                is_write,
            });
        }
    }

    /// IO-window read dispatch, 32-bit (C++ Bus::read32 IS_IO branch).
    /// NOTE: unlike read16/read8 this path does NOT merge live PPU flags --
    /// the C++ word read answers DISPSTAT/VCOUNT from the registry (quirk
    /// kept 1:1). Branch order mirrors the C++ if-chain exactly.
    fn io_read32(&self, a: u32) -> u32 {
        // Timer window (Step 06): owned by the Timers block (live counters;
        // the MMIO registry is bypassed for this window).
        if (0x0400_0100..0x0400_0110).contains(&a) {
            return self.timers.on_read(a, 4);
        }
        // Sound window (Step 10): routed to the attached APU (C++ apu_ hook).
        if let Some(apu) = &self.apu {
            if (0x0400_0060..0x0400_00B0).contains(&a) {
                return apu.on_read(a, 4);
            }
        }
        // DMA window (Step 10c): LIVE DMA regs (busy bit) -- the registry
        // copy is stale by design; poll loops need this path.
        if (0x0400_00B0..0x0400_00E0).contains(&a) {
            return self.dma_on_read(a, 4);
        }
        // CARTCNT (Step 11): faithful register (lives in CartSave).
        if a == 0x0400_00F8 {
            return u32::from(self.cart.cart_cnt());
        }
        self.mmio.read(a, 4).unwrap_or(0)
    }

    /// IO-window read dispatch, 16-bit (C++ Bus::read16 IS_IO branch):
    /// live PPU state for DISPSTAT (flags) and VCOUNT (line) via the sync
    /// snapshot, then timers/apu/dma/cartcnt/registry.
    fn io_read16(&self, a: u32) -> u16 {
        if a == 0x0400_0004 {
            let t = self.mmio.read(a, 2).unwrap_or(0);
            return ((t & 0xFFF8) | u32::from(self.ppu_flags)) as u16;
        }
        if a == 0x0400_0006 {
            return self.ppu_line as u16;
        }
        if (0x0400_0100..0x0400_0110).contains(&a) {
            return self.timers.on_read(a, 2) as u16;
        }
        if let Some(apu) = &self.apu {
            if (0x0400_0060..0x0400_00B0).contains(&a) {
                return apu.on_read(a, 2) as u16;
            }
        }
        if (0x0400_00B0..0x0400_00E0).contains(&a) {
            return self.dma_on_read(a, 2) as u16;
        }
        if a == 0x0400_00F8 {
            return u32::from(self.cart.cart_cnt()) as u16;
        }
        self.mmio.read(a, 2).unwrap_or(0) as u16
    }

    /// IO-window read dispatch, 8-bit (C++ Bus::read8 IS_IO branch).
    fn io_read8(&self, a: u32) -> u8 {
        if a == 0x0400_0004 {
            let t = self.mmio.read(a, 1).unwrap_or(0);
            return ((t & 0xF8) | u32::from(self.ppu_flags)) as u8;
        }
        if a == 0x0400_0006 {
            return (self.ppu_line & 0xFF) as u8;
        }
        if (0x0400_0100..0x0400_0110).contains(&a) {
            return self.timers.on_read(a, 1) as u8;
        }
        if let Some(apu) = &self.apu {
            if (0x0400_0060..0x0400_00B0).contains(&a) {
                return apu.on_read(a, 1) as u8;
            }
        }
        if (0x0400_00B0..0x0400_00E0).contains(&a) {
            return self.dma_on_read(a, 1) as u8;
        }
        if a == 0x0400_00F8 {
            return self.cart.cart_cnt();
        }
        self.mmio.read(a, 1).unwrap_or(0) as u8
    }

    /// IO-window write dispatch (C++ write32/16/8 IS_IO branches):
    /// timer -> apu -> cartcnt -> registry chain, then the HALTCNT latch,
    /// then the DMA window (registry store happened in the chain; the live
    /// channel decode fires here). Branch order + size handling mirror the
    /// C++ if-chains exactly (including the write32/write8 quirk that
    /// stores DISPSTAT flag bits raw while write16 masks them off).
    fn io_write(&mut self, a: u32, val: u32, size: u8) {
        if std::env::var("GBA_WATCH_BGCNT").is_ok() && (0x0400_0008..0x0400_0010).contains(&a) {
            eprintln!("BGCNTW addr=0x{:x} size={} val=0x{:x} pc=0x{:x} reg_before=0x{:04x}",
                a, size, val, 0,
                u16::from(self.mmio.storage()[(a - 0x0400_0000) as usize])
                    | (u16::from(self.mmio.storage()[(a - 0x0400_0000) as usize + 1]) << 8));
        }
        // texwatch: DISPCNT (mode/BG enables) -- texture-relevant state change.
        if a == 0x0400_0000 {
            if let Some(tw) = self.texwatch.as_mut() {
                tw.push_dispcnt(val as u16);
            }
        }
        if (0x0400_0100..0x0400_0110).contains(&a) {
            // Step 06: live Timers block; NOT stored in the registry.
            self.timers.on_write(a, val, size);
        } else {
            // C++ if-chain uses early returns (timer -> apu -> cartcnt ->
            // registry). A plain Rust else-if chain would swallow the
            // registry fallback whenever an APU is attached but the address
            // lies OUTSIDE the sound window, so routing is tracked here.
            let mut routed = false;
            if let Some(apu) = self.apu.as_mut() {
                if (0x0400_0060..0x0400_00B0).contains(&a) {
                    apu.on_write(a, val, size);
                    routed = true;
                }
            }
            if !routed && a == 0x0400_00F8 {
                self.cart.set_cart_cnt(val as u8); // Step 11: CARTCNT
                routed = true;
            }
            if !routed {
                match size {
                    // DISPSTAT flag bits 0-2 are RO (PPU-owned); software may
                    // only write enables/LYC (bits 3-15). VCOUNT is RO.
                    // (write16 only -- the C++ write32/write8 paths store the
                    // raw value, quirk kept.)
                    2 if a == 0x0400_0004 => {
                        self.mmio.write(a, 2, val & 0xFFF8);
                    }
                    2 if a == 0x0400_0006 => {} // RO
                    _ => {
                        self.mmio.write(a, size, val);
                    }
                }
            }
        }
        // HALTCNT bit0=0 -> halt (checked for every IO write, after the
        // device/registry chain -- C++ parity).
        if a == 0x0400_0301 && (val & 1) == 0 {
            self.request_halt();
        }
        // DMA window (Step 10c): fire the live-channel decode (the registry
        // copy was already stored by the chain above, C++ parity).
        if (0x0400_00B0..0x0400_00E0).contains(&a) {
            self.dma_on_write(a, val, size);
        }
    }

    // ------------------------------------------------------- DMA (Phase 4)
    // The C++ `Dma` holds a `Bus*` backref and calls read32/write32/raiseIrq
    // inside runChannel; in Rust the execution logic lives here (dma.rs is
    // data-only -- see its module docs). All mirrors are 1:1 with dma.cpp.

    /// C++ `Dma::onWrite` -- route a Bus MMIO write inside the DMA window
    /// (the registry has already stored the bytes; this decodes the register
    /// and arms/runs the channel).
    fn dma_on_write(&mut self, a: u32, val: u32, size: u8) {
        if !(DMA_BASE..DMA_BASE + DMA_SPAN).contains(&a) {
            return;
        }
        let ch = ((a - DMA_BASE) / 12) as usize;
        let base = DMA_BASE + ch as u32 * 12;
        let old_h = self.dma.ch[ch].cnt_h;

        for i in 0..u32::from(size) {
            let off = (a + i) - base; // 0..15 (C++ computes it per byte)
            let byte = ((val >> (8 * i)) & 0xFF) as u8;
            if off < 4 {
                let d = &mut self.dma.ch[ch];
                d.sad = (d.sad & !(0xFF << (8 * off))) | ((byte as u32) << (8 * off));
            } else if off < 8 {
                let o = off - 4;
                let d = &mut self.dma.ch[ch];
                d.dad = (d.dad & !(0xFF << (8 * o))) | ((byte as u32) << (8 * o));
            } else if off < 10 {
                let o = off - 8;
                let d = &mut self.dma.ch[ch];
                d.cnt_l =
                    ((u32::from(d.cnt_l) & !(0xFF << (8 * o))) | ((byte as u32) << (8 * o))) as u16;
            } else {
                let o = off - 10;
                let sh = 8 * o;
                let d = &mut self.dma.ch[ch];
                // C++ shifts a u32 mask/value by `sh`; for o >= 4 (sh >= 32)
                // that is UB (shift >= width). Never exercised by the golden
                // ROMs (verified by the Phase 4 reference dumps); the Rust
                // port drops the byte deterministically instead of panicking.
                let merged = if sh >= 32 {
                    u32::from(d.cnt_h)
                } else {
                    (u32::from(d.cnt_h) & !(0xFF << sh)) | ((byte as u32) << sh)
                };
                d.cnt_h = merged as u16;
            }
        }

        let was_enabled = (old_h >> 15) & 1 != 0;
        let now_enabled = (self.dma.ch[ch].cnt_h >> 15) & 1 != 0;
        if now_enabled {
            if !was_enabled {
                // Hardware latches SAD/DAD on the enable edge; repeats
                // advance the latched pointers, they do not re-read the
                // programmed registers. (A write that keeps enable set
                // re-arms a queued channel without relatching.)
                self.dma.ch[ch].latch_from_programmed();
            }
            if self.dma.ch[ch].timing() == 0 {
                // Immediate: run on the 0->1 enable edge. (Immediate+repeat
                // is unusual; repeat is honored by the VBlank/HBlank
                // signals.)
                if !was_enabled {
                    self.dma_run_channel(ch);
                }
            } else {
                self.dma.ch[ch].queued = true; // VBlank(1)/HBlank(2)/special(3): wait for event
            }
        } else {
            self.dma.ch[ch].queued = false;
        }
    }

    /// C++ `Dma::runChannel` -- execute one channel's queued/immediate
    /// transfer. Reads go through the bus WITHOUT trace (the C++ fetch path),
    /// writes trace unconditionally (C++ write32/16 always traceMem) -- so
    /// DMA writes appear in the MEM trace exactly like CPU writes.
    fn dma_run_channel(&mut self, c: usize) {
        if !self.dma.ch[c].enabled() {
            return;
        }
        // mGBA-parity re-entrancy guard (2026-12-14): a running channel is
        // never re-entered. Without it, a sound-FIFO DMA with CNT_L=0
        // (hardware-max 0x4000 units, dst range 0x040000A0..0x040100A0 --
        // covering the whole DMA window) overflows its own destination,
        // corrupts SAD/DAD/CNT_H with transfer data and re-arms `queued`
        // via its own CNT_H writes; every subsequent write inside the range
        // then drains the channel again -> unbounded nesting -> stack
        // overflow (Zelda Minish Cap / Castlevania HoD GUI hang).
        let run_bit = 1u8 << c;
        if self.dma_running & run_bit != 0 {
            return;
        }
        self.dma_running |= run_bit;
        self.dma.ch[c].queued = false; // before the copy: re-entrancy guard for drain()

        let n = self.dma.ch[c].run_transfers(c);
        let w32 = self.dma.ch[c].word32();
        let step = if w32 { 4u32 } else { 2 };
        let sc = self.dma.ch[c].src_ctrl();
        let dc = self.dma.ch[c].dest_ctrl();
        // Start from the LATCHED pointers, not the programmed registers:
        // a repeating channel keeps advancing across runs.
        let mut src = self.dma.ch[c].cur_sad;
        let mut dst = self.dma.ch[c].cur_dad;
        let dad0 = self.dma.ch[c].dad;
        // Sound-FIFO DMAs (special timing) write to a FIXED port: the
        // hardware ignores the destination control bits and always moves
        // exactly 4 words to the FIFO port (GBATEK). Honoring destCtrl
        // increment here walks cur_dad out of the FIFO window (Zelda
        // Minish Cap: cnt_h=0xb600, destCtrl=inc, cur_dad advanced ~5 MB
        // per frame) so every refill misses the FIFOs while fifo_low()
        // stays true and the pump re-fires the channel endlessly.
        let is_fifo_dma = self.dma.ch[c].is_fifo();

        // ---- texwatch: range + pre-hash (gated) ----
        let watch = self.texwatch.is_some();
        let mut tw_meta: Option<(u32, u32, u32, u32, u64, u64, u32, u32)> = None;
        if watch {
            let n_bytes = (n as u64 * u64::from(step)) as u32;
            let (dst_lo, dst_hi) = match dc {
                0 => (dst, dst.wrapping_add(n_bytes)),
                1 => (dst.wrapping_sub(n_bytes), dst),
                2 => (dst, dst.wrapping_add(step)),
                _ => {
                    let lo = dst.min(dad0);
                    let hi = dst.max(dad0).wrapping_add(n_bytes);
                    (lo, hi)
                }
            };
            let (src_lo, src_hi) = match sc {
                0 => (src, src.wrapping_add(n_bytes)),
                1 => (src.wrapping_sub(n_bytes), src),
                _ => (src, src.wrapping_add(step)),
            };
            let h_dst_pre = self.tw_hash_dst(dst_lo, dst_hi);
            let h_src = self.tw_hash_src(src_lo, src_hi);
            let src0 = src;
            let dst0 = dst;
            tw_meta = Some((dst_lo, dst_hi, src_lo, src_hi, h_dst_pre, h_src, src0, dst0));
            if let Some(tw) = self.texwatch.as_mut() {
                tw.tw_in_dma = true;
            }
        }

        for i in 0..n {
            // mGBA dma.c:310 — pass remaining count as writeSize for EEPROM.
            if !w32 {
                self.dma_eeprom_write_size = n - i;
            }
            let unit = if w32 {
                self.read32(src, 0, false)
            } else {
                u32::from(self.read16(src, 0, false))
            };
            if w32 {
                // DMA writes into the IO window outside the APU FIFO ports
                // (0x040000A0/0x040000A4) are ignored by the hardware:
                // mGBA routes IO accesses through its IO handler, which
                // only acts on the FIFO ports (and the DMA regs themselves
                // are write-protected mid-transfer). A sound-FIFO DMA with
                // CNT_L=0 (hardware-max 0x4000 units, DAD=0x040000A0) would
                // otherwise overflow the whole IO block and zero IE/IF/IME/
                // WAITCNT -- Zelda Minish Cap's boot DMA does exactly this,
                // killing the VBlank IRQ it had just enabled (IE=0x2005) and
                // freezing the CPU in its VBlank-flag poll. Skip those
                // writes; source/dest advance and the run still completes
                // (and a DMA that targets IE directly never reaches it).
                if !is_io(dst) || dst == 0x0400_00A0 || dst == 0x0400_00A4 {
                    self.write32(dst, unit, 0);
                }
            } else if !is_io(dst) || dst == 0x0400_00A0 || dst == 0x0400_00A4 {
                self.write16(dst, unit as u16, 0);
            }
            self.dma_eeprom_write_size = 0;
            if sc == 0 {
                src = src.wrapping_add(step);
            } else if sc == 1 {
                src = src.wrapping_sub(step);
            }
            if is_fifo_dma {
                dst = dad0; // fixed FIFO port: never advance
            } else if dc == 0 {
                dst = dst.wrapping_add(step);
            } else if dc == 1 {
                dst = dst.wrapping_sub(step);
            } else if dc == 3 {
                dst = dad0; // increment + reload
            }
        }

        if watch {
            let h_dst_post = {
                let (dst_lo, dst_hi, _, _, _, _, _, _) = tw_meta.unwrap();
                self.tw_hash_dst(dst_lo, dst_hi)
            };
            if let Some(tw) = self.texwatch.as_mut() {
                tw.tw_in_dma = false;
                let (dst_lo, dst_hi, src_lo, src_hi, h_pre, h_src, src0, dst0) =
                    tw_meta.unwrap();
                tw.push(Event::Dma(DmaEvent {
                    ch: c as u8,
                    src: src0,
                    dst: dst0,
                    transfers: n,
                    unit: step as u8,
                    timing: self.dma.ch[c].timing() as u8,
                    repeat: self.dma.ch[c].repeat(),
                    dst_lo,
                    dst_hi,
                    dst_region: Region::of(dst0),
                    dst_hash_pre: h_pre,
                    dst_hash_post: h_dst_post,
                    src_hash: h_src,
                    src_lo,
                    src_hi,
                }));
            }
        }

        // Persist the advanced pointers: the next repeat continues here
        // (hardware behavior; the programmed sad/dad are left untouched).
        self.dma.ch[c].cur_sad = src;
        self.dma.ch[c].cur_dad = dst;

        if self.dma.ch[c].irq_on_end() {
            self.raise_irq((1u32 << (8 + c)) as u16);
        }
        if self.dma.ch[c].repeat() {
            self.dma.ch[c].queued = true; // re-arm for the next timing event (enable stays set)
        } else {
            self.dma.ch[c].cnt_h &= !0x8000u16; // enable auto-clears
        }
        // NOTE: the MMIO registry copy of CNT_H is not synced here
        // (deviation): immediate transfers complete synchronously so the
        // busy bit is never observable for them; deferred transfers keep
        // enable set until the event. The onRead routing above serves the
        // LIVE state (Step 10c lesson).
        self.dma_running &= !run_bit;
    }

    /// C++ `Dma::onRead` -- returns the LIVE register state (the busy bit;
    /// the registry copy is stale by design).
    fn dma_on_read(&self, a: u32, size: u8) -> u32 {
        if !(DMA_BASE..DMA_BASE + DMA_SPAN).contains(&a) {
            return 0;
        }
        let mut v = 0u32;
        for i in 0..u32::from(size) {
            let ai = a + i;
            if ai >= DMA_BASE + DMA_SPAN {
                break; // straddle past the window
            }
            let ch = ((ai - DMA_BASE) / 12) as usize;
            let off = (ai - DMA_BASE) - ch as u32 * 12;
            let d = &self.dma.ch[ch];
            let byte = if off < 4 {
                (d.sad >> (8 * off)) & 0xFF
            } else if off < 8 {
                (d.dad >> (8 * (off - 4))) & 0xFF
            } else if off < 10 {
                (u32::from(d.cnt_l) >> (8 * (off - 8))) & 0xFF
            } else {
                // Same UB-shift guard as dma_on_write (o >= 4 -> sh >= 32).
                let sh = 8 * (off - 10);
                if sh >= 32 {
                    0
                } else {
                    (u32::from(d.cnt_h) >> sh) & 0xFF
                }
            };
            v |= byte << (8 * i);
        }
        v
    }

    /// C++ `Dma::drain` -- flush queued transfers whose destination range
    /// covers `addr` (the observable GBA drain behaviour). Called at the top
    /// of ALL six bus accessors (C++ parity).
    fn dma_drain(&mut self, addr: u32) {
        for c in 0..4 {
            let (queued, enabled, timing, dad, transfers, unit) = {
                let d = &self.dma.ch[c];
                (
                    d.queued,
                    d.enabled(),
                    d.timing(),
                    d.cur_dad,
                    d.run_transfers(c),
                    d.unit_size(),
                )
            };
            // Special-timing (sound-FIFO) channels are pumped ONLY by the
            // FIFO half-empty condition (Machine::run_to_cycle ->
            // dma_trigger_special). Their destination is a FIFO port, not
            // memory, so an access to a neighbouring address must not run
            // them: DMA2's word writes to FIFO B (0x040000A4) fall inside
            // DMA1's drain range [FIFO A 0x040000A0, +16 bytes) and flooded
            // FIFO A with 5x pushes (most dropped in a full FIFO, source
            // advancing 5x too fast) -- SpongeBob's garbled sound. VBlank /
            // HBlank / immediate-repeat channels keep the drain behaviour.
            if queued && enabled && timing != 3 {
                let lo = dad;
                let hi = dad.wrapping_add(transfers.wrapping_mul(unit));
                if addr >= lo && addr < hi {
                    self.dma_run_channel(c);
                }
            }
        }
    }

    /// C++ `Dma::signalVBlank` -- VBlank-timed transfers (once per frame,
    /// pumped by the PPU at the line-160 entry).
    pub fn dma_signal_vblank(&mut self) {
        for c in 0..4 {
            let (queued, enabled, timing) = {
                let d = &self.dma.ch[c];
                (d.queued, d.enabled(), d.timing())
            };
            if queued && enabled && timing == 1 {
                self.dma_run_channel(c);
            }
        }
    }

    /// C++ `Dma::signalHBlank` -- HBlank-timed transfers (every line).
    pub fn dma_signal_hblank(&mut self) {
        for c in 0..4 {
            let (queued, enabled, timing) = {
                let d = &self.dma.ch[c];
                (d.queued, d.enabled(), d.timing())
            };
            if queued && enabled && timing == 2 {
                self.dma_run_channel(c);
            }
        }
    }

    /// C++ `Dma::triggerSpecial` -- run queued special-timing (sound) DMA
    /// channels when the APU FIFO drops below the refill threshold (the
    /// machine loop calls this on fifoLow; Step 10).
    pub fn dma_trigger_special(&mut self) {
        for c in 0..4 {
            let (queued, enabled, timing) = {
                let d = &self.dma.ch[c];
                (d.queued, d.enabled(), d.timing())
            };
            if queued && enabled && timing == 3 {
                self.dma_run_channel(c);
            }
        }
    }

    fn rom_word(&self, a: u32) -> u32 {
        let sz = self.rom.len();
        if sz == 0 {
            return 0; // C++ is UB on an empty ROM; Rust: deterministic 0.
        }
        let idx = ((a - 0x0800_0000) % sz as u32) as usize;
        le_word(&self.rom, idx)
    }

    fn rom_byte(&self, a: u32) -> u8 {
        let sz = self.rom.len();
        if sz == 0 {
            return 0;
        }
        self.rom[((a - 0x0800_0000) % sz as u32) as usize]
    }

    /// GBATEK "Reading from Unused Memory": accessing unused memory
    /// returns the recently pre-fetched opcode, rotated by the address
    /// alignment. (Approximation: the last fetched instruction, not
    /// the next one -- see `open_bus_word`.)
    fn open_bus(&self, a: u32) -> u32 {
        self.open_bus_word.rotate_right((a & 3) * 8)
    }

    pub fn read32(&mut self, a: u32, pc: u32, trace: bool) -> u32 {
        if !trace && pc == a {
            self.note_fetch(a);
        }
        // C++ runs `dma_.drain(a)` first; pending DMA whose destination
        // covers this address runs before the access (Step 06).
        self.dma_drain(a);
        if let Some(i) = self.diag0d_idx(a) {
            let v = le_word(&self.diag0d, i);
            if trace {
                self.trace_emit(a, v, 4, pc, false);
            }
            return v;
        }
        let v = if is_bios(a) {
            self.bios_data_word(a)
        } else if is_ewram(a) {
            le_word(&self.ewram, (a & 0x3FFFF) as usize)
        } else if is_iwram(a) {
            le_word(&self.iwram, (a & 0x7FFF) as usize)
        } else if is_iwram_mirror(a) {
            le_word(&self.iwram, (0x7F00 + (a & 0xFF)) as usize)
        } else if is_io(a) {
            self.io_read32(a)
        } else if is_palette(a) {
            // mGBA memory.c LOAD_PALETTE_RAM: a 32-bit access reads the full
            // word (two u16 entries); address masked with (SIZE - 4) = 0x3FC.
            let idx = ((a & 0x3FC) >> 1) as usize;
            (self.palette[idx] as u32) | ((self.palette[idx + 1] as u32) << 16)
        } else if is_vram(a) {
            le_word(&self.vram, (a - 0x0600_0000) as usize)
        } else if is_oam(a) {
            le_word(&self.oam, (a & 0x3FF) as usize)
        } else if is_rom(a) {
            self.rom_word(a)
        } else if is_cart_sram(a) {
            self.cart.read32(a) // Step 11 (Phase 5): media None -> 0
        } else if is_cart_eep(a) {
            // C++: eepromDmaRead() | (eepromDmaRead() << 16) -- two pops.
            let lo = self.cart.eeprom_dma_read();
            let hi = self.cart.eeprom_dma_read();
            u32::from(lo) | (u32::from(hi) << 16)
        } else {
            self.open_bus(a) // unmapped: last fetched opcode (GBATEK)
        };
        if trace {
            self.trace_emit(a, v, 4, pc, false);
        }
        if !trace && pc == a {
            // Fetch: the opcode just driven onto the data bus
            // becomes the open-bus value (see `open_bus_word`).
            self.open_bus_word = v;
        }
        v
    }

    pub fn read16(&mut self, a: u32, pc: u32, trace: bool) -> u16 {
        if !trace && pc == a {
            self.note_fetch(a);
        }
        self.dma_drain(a); // C++: dma_.drain(a) first (Step 06)
        if let Some(i) = self.diag0d_idx(a) {
            let v = le_word(&self.diag0d, i) as u16;
            if trace {
                self.trace_emit(a, u32::from(v), 2, pc, false);
            }
            return v;
        }
        let v: u16 = if is_bios(a) {
            let w = self.bios_data_word(a);
            if a & 2 != 0 {
                (w >> 16) as u16
            } else {
                w as u16
            }
        } else if is_ewram(a) {
            le_word(&self.ewram, (a & 0x3FFFF) as usize) as u16
        } else if is_iwram(a) {
            le_word(&self.iwram, (a & 0x7FFF) as usize) as u16
        } else if is_iwram_mirror(a) {
            le_word(&self.iwram, (0x7F00 + (a & 0xFF)) as usize) as u16
        } else if is_io(a) {
            self.io_read16(a)
        } else if is_palette(a) {
            self.palette[((a & 0x3FE) >> 1) as usize]
        } else if is_vram(a) {
            le_word(&self.vram, (a - 0x0600_0000) as usize) as u16
        } else if is_oam(a) {
            le_word(&self.oam, (a & 0x3FF) as usize) as u16
        } else if is_rom(a) {
            self.rom_word(a) as u16
        } else if is_cart_sram(a) {
            self.cart.read16(a)
        } else if is_cart_eep(a) {
            self.cart.eeprom_dma_read()
        } else {
            (self.open_bus(a) & 0xFFFF) as u16
        };
        if trace {
            self.trace_emit(a, u32::from(v), 2, pc, false);
        }
        if !trace && pc == a {
            // Thumb fetch: duplicate the 16-bit opcode into both
            // halves (GBATEK: LSW = MSW for THUMB).
            self.open_bus_word = (v as u32) | ((v as u32) << 16);
        }
        v
    }

    pub fn read8(&mut self, a: u32, pc: u32, trace: bool) -> u8 {
        if !trace && pc == a {
            self.note_fetch(a);
        }
        self.dma_drain(a); // C++: dma_.drain(a) first (Step 06)
        if let Some(i) = self.diag0d_idx(a) {
            let v = self.diag0d[i];
            if trace {
                self.trace_emit(a, u32::from(v), 1, pc, false);
            }
            return v;
        }
        let v: u8 = if is_bios(a) {
            (self.bios_data_word(a) >> ((a & 3) * 8)) as u8
        } else if is_ewram(a) {
            self.ewram[(a & 0x3FFFF) as usize]
        } else if is_iwram(a) {
            self.iwram[(a & 0x7FFF) as usize]
        } else if is_iwram_mirror(a) {
            self.iwram[(0x7F00 + (a & 0xFF)) as usize]
        } else if is_io(a) {
            self.io_read8(a)
        } else if is_palette(a) {
            {
                let w = self.palette[((a & 0x3FE) >> 1) as usize];
                if a & 1 != 0 { ((w >> 8) & 0xFF) as u8 } else { (w & 0xFF) as u8 }
            }
        } else if is_vram(a) {
            self.vram[(a - 0x0600_0000) as usize]
        } else if is_oam(a) {
            self.oam[(a & 0x3FF) as usize]
        } else if is_rom(a) {
            self.rom_byte(a)
        } else if is_cart_sram(a) {
            self.cart.read8(a) // media None: open-bus style 0x00
        } else if is_cart_eep(a) {
            self.cart.eeprom_dma_read() as u8 // idle poll: bit0 = 1 (GBATEK)
        } else {
            (self.open_bus(a) & 0xFF) as u8
        };
        if trace {
            self.trace_emit(a, u32::from(v), 1, pc, false);
        }
        v
    }

    pub fn write32(&mut self, a: u32, v: u32, pc: u32) {
        self.dma_drain(a); // C++: dma_.drain(a) first (Step 06)
        if let Some(i) = self.diag0d_idx(a) {
            put_word(&mut self.diag0d, i, v);
            self.trace_emit(a, v, 4, pc, true);
            return;
        }
        if is_bios(a) {
            // BIOS is read-only (shim); writes ignored.
        } else if is_ewram(a) {
            put_word(&mut self.ewram, (a & 0x3FFFF) as usize, v);
        } else if is_iwram(a) {
            put_word(&mut self.iwram, (a & 0x7FFF) as usize, v);
        } else if is_iwram_mirror(a) {
            put_word(&mut self.iwram, (0x7F00 + (a & 0xFF)) as usize, v);
        } else if is_io(a) {
            self.io_write(a, v, 4);
        } else if is_palette(a) {
            // mGBA memory.c STORE_PALETTE_RAM: a 32-bit access writes the full
            // word (two u16 entries); address masked with (SIZE - 4) = 0x3FC.
            let idx = ((a & 0x3FC) >> 1) as usize;
            self.palette[idx] = v as u16;
            self.palette[idx + 1] = (v >> 16) as u16;
        } else if is_vram(a) {
            if std::env::var("GBA_WATCH_VRAM").is_ok() {
                eprintln!("VRAM32W addr=0x{:x} val=0x{:x} pc=0x{:x} dma={}", a, v, pc, self.dma_running);
            }
            put_word(&mut self.vram, (a - 0x0600_0000) as usize, v);
        } else if is_oam(a) {
            put_word(&mut self.oam, (a & 0x3FF) as usize, v);
        } else if is_cart_sram(a) {
            self.cart.sniff(a); // Step 11: media sniff (writes only)
            self.cart.write32(a, v);
        } else if is_cart_eep(a) {
            self.cart.sniff(a);
            // 32-bit write to EEPROM window: two halfword writes, each
            // with write_size=1 (mGBA 32-bit DMA uses generic store32).
            let ws = if self.dma_eeprom_write_size > 0 { self.dma_eeprom_write_size } else { 1 };
            self.cart.eeprom_dma_write(v as u16, ws);
            self.cart.eeprom_dma_write((v >> 16) as u16, ws);
        }
        // ROM writes: ignored.
        // texwatch: CPU writes into texture regions (gated; DMA-internal
        // unit-writes are suppressed via tw_in_dma in TexWatch::push_cpu).
        if self.texwatch.is_some() && Region::is_texture(a) {
            if let Some(tw) = self.texwatch.as_mut() {
                tw.push_cpu(pc, a, 4, v);
            }
        }
        self.trace_emit(a, v, 4, pc, true);
    }

    pub fn write16(&mut self, a: u32, v: u16, pc: u32) {
        self.dma_drain(a); // C++: dma_.drain(a) first (Step 06)
        if let Some(i) = self.diag0d_idx(a) {
            put_half(&mut self.diag0d, i, v);
            self.trace_emit(a, u32::from(v), 2, pc, true);
            return;
        }
        if is_bios(a) {
            // BIOS is read-only (shim); writes ignored.
        } else if is_ewram(a) {
            put_half(&mut self.ewram, (a & 0x3FFFF) as usize, v);
        } else if is_iwram(a) {
            put_half(&mut self.iwram, (a & 0x7FFF) as usize, v);
        } else if is_iwram_mirror(a) {
            put_half(&mut self.iwram, (0x7F00 + (a & 0xFF)) as usize, v);
        } else if is_io(a) {
            self.io_write(a, u32::from(v), 2);
        } else if is_palette(a) {
            self.palette[((a & 0x3FE) >> 1) as usize] = v;
        } else if is_vram(a) {
            if std::env::var("GBA_WATCH_VRAM").is_ok() {
                eprintln!("VRAM16W addr=0x{:x} val=0x{:x} pc=0x{:x} dma={}", a, v, pc, self.dma_running);
            }
            put_half(&mut self.vram, (a - 0x0600_0000) as usize, v);
        } else if is_oam(a) {
            put_half(&mut self.oam, (a & 0x3FF) as usize, v);
        } else if is_cart_sram(a) {
            self.cart.sniff(a); // Step 11
            self.cart.write16(a, v);
        } else if is_cart_eep(a) {
            self.cart.sniff(a);
            let ws = if self.dma_eeprom_write_size > 0 { self.dma_eeprom_write_size } else { 1 };
            self.cart.eeprom_dma_write(v, ws);
        }
        // ROM writes: ignored.
        if self.texwatch.is_some() && Region::is_texture(a) {
            if let Some(tw) = self.texwatch.as_mut() {
                tw.push_cpu(pc, a, 2, u32::from(v));
            }
        }
        self.trace_emit(a, u32::from(v), 2, pc, true);
    }

    pub fn write8(&mut self, a: u32, v: u8, pc: u32) {
        self.dma_drain(a); // C++: dma_.drain(a) first (Step 06)
        if let Some(i) = self.diag0d_idx(a) {
            self.diag0d[i] = v;
            self.trace_emit(a, u32::from(v), 1, pc, true);
            return;
        }
        if is_bios(a) {
            // BIOS is read-only (shim); writes ignored.
        } else if is_ewram(a) {
            self.ewram[(a & 0x3FFFF) as usize] = v;
        } else if is_iwram(a) {
            self.iwram[(a & 0x7FFF) as usize] = v;
        } else if is_iwram_mirror(a) {
            self.iwram[(0x7F00 + (a & 0xFF)) as usize] = v;
        } else if is_io(a) {
            self.io_write(a, u32::from(v), 1);
        } else if is_palette(a) {
            let p = &mut self.palette[((a & 0x3FE) >> 1) as usize];
            if a & 1 != 0 {
                *p = (*p & 0xFF) | ((v as u16) << 8);
            } else {
                *p = (*p & 0xFF00) | (v as u16);
            }
        } else if is_vram(a) {
            self.vram[(a - 0x0600_0000) as usize] = v;
        } else if is_oam(a) {
            self.oam[(a & 0x3FF) as usize] = v;
        } else if is_cart_sram(a) {
            self.cart.sniff(a); // Step 11
            self.cart.write8(a, v);
        } else if is_cart_eep(a) {
            self.cart.sniff(a);
            let ws = if self.dma_eeprom_write_size > 0 { self.dma_eeprom_write_size } else { 1 };
            self.cart.eeprom_dma_write(u16::from(v), ws);
        }
        // ROM writes: ignored.
        if self.texwatch.is_some() && Region::is_texture(a) {
            if let Some(tw) = self.texwatch.as_mut() {
                tw.push_cpu(pc, a, 1, u32::from(v));
            }
        }
        self.trace_emit(a, u32::from(v), 1, pc, true);
    }
}

impl MemBus for Bus {
    fn read32(&mut self, addr: u32, pc: u32, trace: bool) -> u32 {
        Bus::read32(self, addr, pc, trace)
    }
    fn read16(&mut self, addr: u32, pc: u32, trace: bool) -> u16 {
        Bus::read16(self, addr, pc, trace)
    }
    fn read8(&mut self, addr: u32, pc: u32, trace: bool) -> u8 {
        Bus::read8(self, addr, pc, trace)
    }
    fn write32(&mut self, addr: u32, val: u32, pc: u32) {
        Bus::write32(self, addr, val, pc)
    }
    fn write16(&mut self, addr: u32, val: u16, pc: u32) {
        Bus::write16(self, addr, val, pc)
    }
    fn write8(&mut self, addr: u32, val: u8, pc: u32) {
        Bus::write8(self, addr, val, pc)
    }
    fn raise_irq(&mut self, mask: u16) {
        Bus::raise_irq(self, mask)
    }
    fn consume_halt(&mut self) -> bool {
        Bus::consume_halt(self)
    }

    fn has_bios(&self) -> bool {
        self.bios_loaded
    }
}

// ---------------------------------------------------------------------------
// Savestate (Step 12 / Phase 5): GBASTATE payload -- field order 1:1 the C++
// `Bus::saveState`/`loadState` member implementations. The cartridge ROM is
// intentionally NOT serialized (reloaded from the ROM path; immutable). The
// PPU sync snapshot (ppu_flags/ppu_line) is Rust-internal state rebuilt by
// Machine::load_state_blob (the C++ reads the PPU live). The APU travels in
// its OWN section (Rust: the Bus owns the single Apu instance) via
// apu_save_state/apu_load_state -- the blob layout stays the C++ v2 layout.
// ---------------------------------------------------------------------------
impl Bus {
    pub fn save_state(&self, w: &mut crate::savestate::Writer) {
        w.bytes(&self.ewram);
        w.bytes(&self.iwram);
        w.bytes(&self._reserved);
        for &p in self.palette.iter() {
            w.u16(p);
        }
        w.bytes(&self.vram);
        // The whole 1 KiB OAM is serialized -- the affine matrices
        // live interleaved inside it, so they round-trip with the
        // attributes and the blob stays byte-identical to the C++
        // golden.
        w.bytes(&self.oam);
        self.mmio.save_state(w);
        w.u8(self.halt_req as u8);
        self.dma.save_state(w);
        self.timers.save_state(w);
        self.cart.save_state(w);
    }

    pub fn load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        r.bytes(&mut self.ewram);
        r.bytes(&mut self.iwram);
        r.bytes(&mut self._reserved);
        for i in 0..self.palette.len() {
            self.palette[i] = r.u16();
        }
        r.bytes(&mut self.vram);
        r.bytes(&mut self.oam);
        if !self.mmio.load_state(r) {
            return false;
        }
        self.halt_req = r.u8() & 1 != 0;
        if !self.dma.load_state(r) {
            return false;
        }
        if !self.timers.load_state(r) {
            return false;
        }
        if !self.cart.load_state(r) {
            return false;
        }
        r.ok()
    }

    /// APU payload for its own GBASTATE section (C++ passes the standalone
    /// `Apu&` to savestate::save; Rust: the Bus owns the instance). A Bus
    /// without an attached APU serializes a DEFAULT Apu payload -- the blob
    /// stays well-formed and deterministic.
    pub fn apu_save_state(&self, w: &mut crate::savestate::Writer) {
        match &self.apu {
            Some(a) => a.save_state(w),
            None => Apu::default().save_state(w),
        }
    }

    pub fn apu_load_state(&mut self, r: &mut crate::savestate::Reader) -> bool {
        if self.apu.is_none() {
            self.apu = Some(Apu::new());
        }
        match self.apu.as_mut() {
            Some(a) => a.load_state(r),
            None => false,
        }
    }
}

#[cfg(test)]
mod palette_byte_tests {
    use super::Bus;

    /// Palette-RAM ist u16[0x200]; read8 muss korrektes Byte-Lane liefern
    /// (gerade Adresse = Low-Byte, ungerade = High-Byte). Vor dem Fix gab
    /// read8 fuer BEIDE Lanes das Low-Byte zurueck (CRash-Bandicoot-XS-Farbbug).
    #[test]
    fn palette_read8_byte_lanes() {
        let mut b = Bus::new();
        b.palette_mut()[0] = 0x03e0; // low=0xe0, high=0x03
        assert_eq!(b.read8(0x0500_0000, 0, false), 0xe0, "even addr -> low byte");
        assert_eq!(b.read8(0x0500_0001, 0, false), 0x03, "odd addr -> high byte");
        // entry 1 (addr 0x05000002/3)
        b.palette_mut()[1] = 0x1234;
        assert_eq!(b.read8(0x0500_0002, 0, false), 0x34);
        assert_eq!(b.read8(0x0500_0003, 0, false), 0x12);
    }

    /// write8 darf nur das adressierte Byte der 16-Bit-Eintrags aendern.
    #[test]
    fn palette_write8_byte_lanes() {
        let mut b = Bus::new();
        b.palette_mut()[0] = 0x0000;
        b.write8(0x0500_0000, 0xe0, 0); // low byte
        assert_eq!(b.palette_words()[0], 0x00e0);
        b.write8(0x0500_0001, 0x03, 0); // high byte
        assert_eq!(b.palette_words()[0], 0x03e0);
        // read8 spiegelt write8
        assert_eq!(b.read8(0x0500_0000, 0, false), 0xe0);
        assert_eq!(b.read8(0x0500_0001, 0, false), 0x03);
    }

    /// read16 liefert das volle u16 (unverandert).
    #[test]
    fn palette_read16_whole() {
        let mut b = Bus::new();
        b.palette_mut()[0] = 0x03e0;
        assert_eq!(b.read16(0x0500_0000, 0, false), 0x03e0);
    }
}

#[cfg(test)]
mod dma_reentrancy_tests {
    use super::Bus;

    /// Regression (Zelda Minish Cap / Castlevania HoD GUI-Hang, 2026-12-14):
    /// Ein Sound-FIFO-DMA mit CNT_L=0 (hardware-max 0x4000 Units), special
    /// Timing + Repeat und dst=0x040000A0 ueberstroemt bei jedem Lauf seinen
    /// eigenen Zielbereich (64 KB: 0x040000A0..0x040100A0) durch das DMA-
    /// Register-Fenster und corruptiert SAD/DAD/CNT_H mit Transferdaten.
    /// Vor dem Fix: die eigenen CNT_H-Writes re-armen `queued`, jeder weitere
    /// Write in der Range laesst den Kanal per dma_drain wieder NICHT
    /// abschliessen -> unendliche verschachtelte dma_run_channel-Aufrufe ->
    /// Stack-Overflow (SIGSEGV). mGBA serialisiert DMA ueber den Timing-
    /// Scheduler (performingDMA), ein laufender Kanal wird nie re-betreten.
    /// Der dma_running-Mask-Guard stellt dieselbe Invariante her.
    #[test]
    fn drain_does_not_reenter_running_channel() {
        let mut b = Bus::new();
        // Quelldaten in WRAM (bit15=0, damit corruptierte CNT_H-Writes keine
        // Enable-Flanken ausloesen -- isoliert den Re-Entrancy-Pfad).
        for i in 0..64u32 {
            b.write32(0x0200_0000 + i * 4, 0x5A5A_0000 | i, 0);
        }
        // Kanal 1 wie im Zelda-Hang-Log gearnmt:
        // SAD1=0x02000000, DAD1=0x040000A0 (APU-FIFO), CNT_L1=0 (max),
        // CNT_H1=0xB600 (enable | timing=3 special | repeat | 32-bit).
        b.write32(0x0400_00BC, 0x0200_0000, 0); // SAD1
        b.write32(0x0400_00C0, 0x0400_00A0, 0); // DAD1
        b.write16(0x0400_00C4, 0x0000, 0); // CNT_L1 = 0 -> max 0x4000
        b.write16(0x0400_00C6, 0xB600, 0); // CNT_H1 -> queued (timing=3)
        assert!(b.dma.ch[1].queued, "special-timing arm queues the channel");

        // Drain-Trigger: ein Write inside [0x040000A0, 0x040100A0).
        // PRE-FIX: verschachtelte Re-Entrancy -> Stack-Overflow (Test crasht).
        // POST-FIX: Kanal laeuft genau einmal, der Write kommt durch.
        b.write32(0x0400_00F0, 0x1234, 0);

        // Der Lauf hat stattgefunden, aber die IO-Region ist DMA-sicher
        // (IO-Guard in dma_run_channel): die 64KB-Ueberstroemung erreicht
        // DAD1/CNT_H nicht mehr und korrumpiert sie nicht. Der Kanal bleibt
        // enabled und gequeued (repeat) -- das ist das mGBA-treue Verhalten;
        // die alte Assertion "dad == 0x5A5A0008" pruefte die kaputte
        // Ueberstroemung, die IE/IF/IME loeschte (Zelda-Hang).
        assert_eq!(b.dma.ch[1].dad, 0x0400_00A0, "IO guard keeps DAD1 intact");
        assert_eq!(b.dma.ch[1].cnt_h, 0xB600, "IO guard keeps CNT_H intact");
        assert_eq!(b.dma_running, 0, "re-entrancy guard leaves no residue");
        assert!(b.dma.ch[1].enabled(), "channel survives the overflow");
        assert!(b.dma.ch[1].queued, "repeat re-arms after the run");
    }

    /// Ein zweiter Drain-Trigger nach dem ersten Lauf darf den toten Kanal
    /// nicht reanimieren (enabled=0 -> dma_run_channel early-return).
    #[test]
    fn dead_channel_not_re_drained() {
        let mut b = Bus::new();
        for i in 0..64u32 {
            b.write32(0x0200_0000 + i * 4, 0x5A5A_0000 | i, 0);
        }
        b.write32(0x0400_00BC, 0x0200_0000, 0);
        b.write32(0x0400_00C0, 0x0400_00A0, 0);
        b.write16(0x0400_00C4, 0x0000, 0);
        b.write16(0x0400_00C6, 0xB600, 0);
        b.write32(0x0400_00F0, 0x1234, 0); // erster Lauf (Ueberstromung)
        let dad_after_first = b.dma.ch[1].dad;
        b.write32(0x0400_00F0, 0x5678, 0); // zweiter Trigger
        assert_eq!(b.dma.ch[1].dad, dad_after_first, "dead channel stays dead");
        assert_eq!(b.dma_running, 0);
    }
}
