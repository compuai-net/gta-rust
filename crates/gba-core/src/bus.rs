//! bus.rs -- Bus trait (Rust rewrite of gba-emulator/src/core/bus.hpp).
//!
//! The C++ `Bus` class routes reads/writes across EWRAM/IWRAM/IO/palette/VRAM/
//! OAM/ROM and owns the MMIO registry, DMA, timers, cart and HALT latch. The
//! full implementation lands in Phase 3.2; this trait fixes the *interface*
//! the CPU interpreter (cpu.rs) codes against, with the exact C++ signatures:
//!
//!   read32(addr, pc, trace = true)  -- `trace` gates the memory-trace callback
//!   read16 / read8 likewise
//!   write32 / write16 / write8(addr, val, pc)
//!   raise_irq(mask)  -- device hook: OR into IF (a plain write is W1C-cleared)
//!   consume_halt()   -- HALTCNT latch: true once, then re-armed
//!
//! Little-endian byte order everywhere, matching the GBA memory model and the
//! C++ reference (byte-at-a-time routing inside the MMIO window).

/// Memory bus interface used by the CPU interpreter.
///
/// `pc` is the address of the instruction performing the access (used for
/// trace attribution); `trace` disables tracing for fetch-path accesses that
/// must not pollute the memory log (the C++ `trace` parameter, default true).
pub trait Bus {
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
