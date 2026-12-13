//! dma.rs -- DMA channels (Rust rewrite of gba-emulator/src/core/dma.hpp).
//!
//! PHASE 5: the full port (4 channels, busy-bit semantics, DRAMATISE, the
//! 0x0DFFFF00 EEPROM window and sound-FIFO special-timing triggers) lands
//! in Phase 5. The stub keeps the Machine loop's `bus.dma().triggerSpecial()`
//! call shape; with no channels armed the C++ trigger is a no-op anyway, so
//! the stub is observationally faithful until Phase 5.

/// DMA controller stub (Phase 5 replaces this with the real port).
#[derive(Debug, Default)]
pub struct Dma;

impl Dma {
    pub fn new() -> Self {
        Dma
    }

    /// C++ `Dma::triggerSpecial`: run queued special-timing (sound) DMA
    /// channels when the APU FIFO drops below the refill threshold. With no
    /// channels ever armed (Phase 5 has not landed), this is a no-op -- the
    /// same as the C++ path with an idle DMA controller.
    pub fn trigger_special(&mut self) {}
}
