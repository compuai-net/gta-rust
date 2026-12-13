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
//! | anything else            | open bus -> 0 (OPEN_BUS = 0)    |
//!
//! # Device seams (Phase 5)
//!
//! The timer window (0x04000100..0x110), the DMA window (0x040000B0..0xE0,
//! busy bit!), the PPU DISPSTAT/VCOUNT hooks and the cart-media engine are
//! NOT live yet. Those addresses answer from the MMIO registry (stale by
//! design -- see the Step 10c lesson: do NOT poll DMA busy bits against a
//! build without the DMA module). With those devices detached the C++ Bus
//! behaves identically (its `ppu_` hook is nullable the same way).
//!
//! The sound window (0x04000060..0x040000AF) IS routed to the ported APU
//! when one is attached ([`Bus::attach_apu`]), exactly like the C++ `apu_`
//! hook; CARTCNT (0x040000F8) is a faithful 8-bit register stub (C++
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
use crate::dma::Dma;
use crate::mmio::Mmio;
use gta_log::gtrace;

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
    (0x0700_0000..0x0700_0400).contains(&a)
}
fn is_rom(a: u32) -> bool {
    (0x0800_0000..0x0A00_0000).contains(&a)
}
fn is_cart_sram(a: u32) -> bool {
    (0x0E00_0000..0x0E01_0000).contains(&a)
}
fn is_cart_eep(a: u32) -> bool {
    (0x0DFF_FF00..0x0E00_0000).contains(&a)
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
    t[64] = 0xE92D500F;
    t[65] = 0xE59F0014;
    t[66] = 0xE28FE000;
    t[67] = 0xE590F000;
    t[68] = 0xE8BD500F;
    t[69] = 0xE25EF004;
    t[72] = 0x03007FFC;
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
    /// C++ `Bus` owns `Dma dma_`; Rust owns the Phase 5 stub so the
    /// Machine loop's `bus.dma().triggerSpecial()` call shape stays identical.
    dma: Dma,
    /// CARTCNT (Step 11): C++ `CartSave::cartCnt_` defaults to 1 = unlocked
    /// (no HW protect exists). Media protection lands in Phase 5.
    cart_cnt: u8,
    halt_req: bool,
    keys: u16,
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
            cart_cnt: 1,
            halt_req: false,
            keys: 0,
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
        self.cart_cnt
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

    /// Phase 5 seam: C++ `Bus::stepTimers(c)` runs timers 0-3 on the master
    /// clock (timer IRQs, the APU FIFO/overflow clocking). Timers land in
    /// Phase 5; the seam keeps the Machine loop byte-shape identical.
    pub fn step_timers(&mut self, _cycles: u32) {}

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

    /// IO-window read dispatch (C++ read32/16/8 IO branches, unified).
    fn io_read(&self, a: u32, size: u8) -> u32 {
        // CARTCNT (Step 11): faithful register stub.
        if a == 0x0400_00F8 {
            return u32::from(self.cart_cnt);
        }
        // Sound window (Step 10): routed to the attached APU (C++ apu_ hook).
        if let Some(apu) = &self.apu {
            if (0x0400_0060..0x0400_00B0).contains(&a) {
                return apu.on_read(a, size);
            }
        }
        // PPU DISPSTAT/VCOUNT (Step 06), timer live counters (Step 06) and
        // the DMA busy bit (Step 10c) are Phase 5 seams: with those devices
        // detached the C++ Bus answers from the registry too. The registry
        // window is 1K; 0x400..0x640 reads 0 like the C++ OPEN_BUS
        // fall-through (Mmio::read returns false -> v stays OPEN_BUS = 0).
        self.mmio.read(a, size).unwrap_or(0)
    }

    /// IO-window write dispatch (C++ write32/16/8 IO branches, unified).
    fn io_write(&mut self, a: u32, val: u32, size: u8) {
        // HALTCNT latch (Step 06): bit0=0 requests halt. C++ checks this
        // for every IO write width, after the device/registry write; the
        // latch is independent state, so checking first is observable-
        // equivalent.
        if a == 0x0400_0301 && (val & 1) == 0 {
            self.request_halt();
        }
        // Timer window (Step 06): C++ routes to the live Timers block and
        // does NOT store in the registry. Phase 5 seam: drop + trace.
        if (0x0400_0100..0x0400_0110).contains(&a) {
            gtrace!("io seam: timer window write addr={:#010x} (Phase 5)", a);
            return;
        }
        if a == 0x0400_00F8 {
            self.cart_cnt = val as u8;
            return;
        }
        if let Some(apu) = self.apu.as_mut() {
            if (0x0400_0060..0x0400_00B0).contains(&a) {
                apu.on_write(a, val, size);
                return;
            }
        }
        // DMA window (Step 10c): C++ stores via the registry AND fires
        // dma_.onWrite. Phase 5 seam: registry store only -- the busy bit is
        // stale by design until the DMA module lands (Step 10c lesson).
        if (0x0400_00B0..0x0400_00E0).contains(&a) {
            gtrace!("io seam: DMA window write addr={:#010x} (Phase 5)", a);
        }
        self.mmio.write(a, size, val);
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

    pub fn read32(&mut self, a: u32, pc: u32, trace: bool) -> u32 {
        // C++ runs `dma_.drain(a)` first; the DMA module lands in Phase 5
        // (seam: no-op until then).
        let v = if is_bios(a) {
            bios_word(a)
        } else if is_ewram(a) {
            le_word(&self.ewram, (a & 0x3FFFF) as usize)
        } else if is_iwram(a) {
            le_word(&self.iwram, (a & 0x7FFF) as usize)
        } else if is_iwram_mirror(a) {
            le_word(&self.iwram, (0x7F00 + (a & 0xFF)) as usize)
        } else if is_io(a) {
            self.io_read(a, 4)
        } else if is_palette(a) {
            self.palette[((a & 0x3FE) >> 1) as usize] as u32
        } else if is_vram(a) {
            le_word(&self.vram, (a - 0x0600_0000) as usize)
        } else if is_oam(a) {
            le_word(&self.oam, (a & 0x3FF) as usize)
        } else if is_rom(a) {
            self.rom_word(a)
        } else if is_cart_sram(a) {
            // CartSave media None -> read8 0x00 ("open-bus style").
            0
        } else if is_cart_eep(a) {
            self.eeprom_idle_pop() | (self.eeprom_idle_pop() << 16)
        } else {
            0 // open-bus regions: 0 (OPEN_BUS = 0 in the C++ reference)
        };
        if trace {
            self.trace_emit(a, v, 4, pc, false);
        }
        v
    }

    pub fn read16(&mut self, a: u32, pc: u32, trace: bool) -> u16 {
        let v: u16 = if is_bios(a) {
            let w = bios_word(a);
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
            self.io_read(a, 2) as u16
        } else if is_palette(a) {
            self.palette[((a & 0x3FE) >> 1) as usize]
        } else if is_vram(a) {
            le_word(&self.vram, (a - 0x0600_0000) as usize) as u16
        } else if is_oam(a) {
            le_word(&self.oam, (a & 0x3FF) as usize) as u16
        } else if is_rom(a) {
            self.rom_word(a) as u16
        } else if is_cart_sram(a) {
            0
        } else if is_cart_eep(a) {
            self.eeprom_idle_pop() as u16
        } else {
            0
        };
        if trace {
            self.trace_emit(a, u32::from(v), 2, pc, false);
        }
        v
    }

    pub fn read8(&mut self, a: u32, pc: u32, trace: bool) -> u8 {
        let v: u8 = if is_bios(a) {
            (bios_word(a) >> ((a & 3) * 8)) as u8
        } else if is_ewram(a) {
            self.ewram[(a & 0x3FFFF) as usize]
        } else if is_iwram(a) {
            self.iwram[(a & 0x7FFF) as usize]
        } else if is_iwram_mirror(a) {
            self.iwram[(0x7F00 + (a & 0xFF)) as usize]
        } else if is_io(a) {
            self.io_read(a, 1) as u8
        } else if is_palette(a) {
            (self.palette[((a & 0x3FE) >> 1) as usize] & 0xFF) as u8
        } else if is_vram(a) {
            self.vram[(a - 0x0600_0000) as usize]
        } else if is_oam(a) {
            self.oam[(a & 0x3FF) as usize]
        } else if is_rom(a) {
            self.rom_byte(a)
        } else if is_cart_sram(a) {
            0 // CartSave media None: open-bus style 0x00 (Phase 5 media)
        } else if is_cart_eep(a) {
            self.eeprom_idle_pop() as u8 // idle poll: bit0 = 1 (GBATEK)
        } else {
            0
        };
        if trace {
            self.trace_emit(a, u32::from(v), 1, pc, false);
        }
        v
    }

    /// EEPROM DMA3 idle pop: C++ `eepromDmaRead()` returns 1 when no EEPROM
    /// media is attached ("ready / idle (GBATEK poll: bit0 = 1)"). The
    /// bitstream engine lands in Phase 5.
    fn eeprom_idle_pop(&self) -> u32 {
        1
    }

    pub fn write32(&mut self, a: u32, v: u32, pc: u32) {
        // C++ runs `dma_.drain(a)` first; Phase 5 seam (no-op until then).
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
            self.palette[((a & 0x3FE) >> 1) as usize] = v as u16;
        } else if is_vram(a) {
            put_word(&mut self.vram, (a - 0x0600_0000) as usize, v);
        } else if is_oam(a) {
            put_word(&mut self.oam, (a & 0x3FF) as usize, v);
        } else if is_cart_sram(a) {
            // C++: sniff(a) + write32 -- media logic lands in Phase 5.
            gtrace!(
                "cart seam: SRAM window write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                v
            );
        } else if is_cart_eep(a) {
            // C++: sniff + eepromDmaWrite(low) + eepromDmaWrite(high) --
            // no-ops without EEPROM media; Phase 5 lands the bitstream.
            gtrace!(
                "cart seam: EEPROM DMA write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                v
            );
        }
        // ROM writes: ignored.
        self.trace_emit(a, v, 4, pc, true);
    }

    pub fn write16(&mut self, a: u32, v: u16, pc: u32) {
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
            put_half(&mut self.vram, (a - 0x0600_0000) as usize, v);
        } else if is_oam(a) {
            put_half(&mut self.oam, (a & 0x3FF) as usize, v);
        } else if is_cart_sram(a) {
            gtrace!(
                "cart seam: SRAM window write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                u32::from(v)
            );
        } else if is_cart_eep(a) {
            gtrace!(
                "cart seam: EEPROM DMA write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                u32::from(v)
            );
        }
        // ROM writes: ignored.
        self.trace_emit(a, u32::from(v), 2, pc, true);
    }

    pub fn write8(&mut self, a: u32, v: u8, pc: u32) {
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
            gtrace!(
                "cart seam: SRAM window write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                u32::from(v)
            );
        } else if is_cart_eep(a) {
            gtrace!(
                "cart seam: EEPROM DMA write addr={:#010x} val={:#010x} (Phase 5)",
                a,
                u32::from(v)
            );
        }
        // ROM writes: ignored.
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
}
