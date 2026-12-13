//! testbus.rs -- minimal Bus implementation for the CPU parity harnesses.
//!
//! Mirrors exactly the C++ test environment (cpu_arm_test.cpp /
//! cpu_thumb_test.cpp): a real `Bus` whose EWRAM (0x02000000, 256K) holds the
//! test program, plus the three MMIO registers the CPU boundary logic touches:
//!
//!   IE  0x04000200  plain register
//!   IF  0x04000202  write-1-to-clear (GBATEK); devices raise via raise_irq
//!   IME 0x04000208  plain register (Step 06: IME is a pure MMIO register)
//!
//! The full Bus (MMIO registry, DMA, timers, cart, PPU/APU routing) lands in
//! Phase 3.2; until then this stub answers exactly what the C++ harnesses
//! exercise and nothing more (unknown reads -> 0, unknown writes dropped).

use gba_core::bus::MemBus;

pub const EWRAM_BASE: u32 = 0x0200_0000;
const IE_ADDR: u32 = 0x0400_0200;
const IF_ADDR: u32 = 0x0400_0202;
const IME_ADDR: u32 = 0x0400_0208;

pub struct TestBus {
    pub ewram: [u8; 0x40000],
    ie: u16,
    iflag: u16,
    ime: u16,
    halt_req: bool,
}

impl TestBus {
    pub fn new() -> Self {
        TestBus {
            ewram: [0; 0x40000],
            ie: 0,
            iflag: 0,
            ime: 0,
            halt_req: false,
        }
    }

    pub fn in_ewram(addr: u32) -> bool {
        (EWRAM_BASE..EWRAM_BASE + 0x40000).contains(&addr)
    }

    fn ewram_offset(addr: u32) -> usize {
        (addr - EWRAM_BASE) as usize
    }
}

impl Default for TestBus {
    fn default() -> Self {
        Self::new()
    }
}

impl MemBus for TestBus {
    fn read32(&mut self, addr: u32, _pc: u32, _trace: bool) -> u32 {
        if Self::in_ewram(addr) {
            let o = Self::ewram_offset(addr);
            u32::from_le_bytes([
                self.ewram[o],
                self.ewram[o + 1],
                self.ewram[o + 2],
                self.ewram[o + 3],
            ])
        } else {
            match addr {
                IE_ADDR => self.ie as u32,
                IF_ADDR => self.iflag as u32,
                IME_ADDR => self.ime as u32,
                _ => 0,
            }
        }
    }

    fn read16(&mut self, addr: u32, _pc: u32, _trace: bool) -> u16 {
        if Self::in_ewram(addr) {
            let o = Self::ewram_offset(addr);
            u16::from_le_bytes([self.ewram[o], self.ewram[o + 1]])
        } else {
            match addr {
                IE_ADDR => self.ie,
                IF_ADDR => self.iflag,
                IME_ADDR => self.ime,
                _ => 0,
            }
        }
    }

    fn read8(&mut self, addr: u32, _pc: u32, _trace: bool) -> u8 {
        if Self::in_ewram(addr) {
            self.ewram[Self::ewram_offset(addr)]
        } else {
            match addr {
                IE_ADDR => (self.ie & 0xFF) as u8,
                IF_ADDR => (self.iflag & 0xFF) as u8,
                IME_ADDR => (self.ime & 0xFF) as u8,
                _ => 0,
            }
        }
    }

    fn write32(&mut self, addr: u32, val: u32, _pc: u32) {
        if Self::in_ewram(addr) {
            let o = Self::ewram_offset(addr);
            let b = val.to_le_bytes();
            self.ewram[o..o + 4].copy_from_slice(&b);
        } else {
            self.write_mmio(addr, val as u16);
        }
    }

    fn write16(&mut self, addr: u32, val: u16, _pc: u32) {
        if Self::in_ewram(addr) {
            let o = Self::ewram_offset(addr);
            let b = val.to_le_bytes();
            self.ewram[o..o + 2].copy_from_slice(&b);
        } else {
            self.write_mmio(addr, val);
        }
    }

    fn write8(&mut self, addr: u32, val: u8, _pc: u32) {
        if Self::in_ewram(addr) {
            self.ewram[Self::ewram_offset(addr)] = val;
        } else {
            self.write_mmio(addr, val as u16);
        }
    }

    fn raise_irq(&mut self, mask: u16) {
        // Device hook: OR into IF (a plain write is W1C-cleared, so devices
        // cannot raise an IRQ by writing the register -- GBATEK).
        self.iflag |= mask;
    }

    fn consume_halt(&mut self) -> bool {
        std::mem::replace(&mut self.halt_req, false)
    }
}

impl TestBus {
    fn write_mmio(&mut self, addr: u32, val: u16) {
        match addr {
            IE_ADDR => self.ie = val,
            // IF: write-1-to-clear (Mmio::writeByte semantics, byte-wise ==
            // word-wise for this register).
            IF_ADDR => self.iflag &= !val,
            IME_ADDR => self.ime = val,
            _ => {} // unknown IO: drop write (Mmio covered_ semantics)
        }
    }
}
