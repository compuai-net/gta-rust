//! gba-core: Game Boy Advance emulator core (Rust rewrite of gba-emulator/src/core).
//!
//! Module layout mirrors the C++ reference (Parallel-Orakel):
//!   cpu      -> ARM7TDMI/THUMB, registers, IRQ dispatch      (src/core/cpu.{hpp,cpp})
//!   mmio     -> table-driven MMIO registry (97 GBATEK regs)  (src/core/mmio.{hpp,cpp})
//!   bus      -> IO register registry + live routing          (src/core/bus.cpp)
//!   ppu      -> display modes 0-5, OBJ tiles, window/fade    (src/core/ppu.cpp)
//!   apu      -> 4-channel PSG + mixer (48 kHz)               (src/core/apu.cpp)   [PILOT MODULE]
//!   dma      -> DMA channels, busy-bit semantics             (src/core/dma.hpp)
//!   timers   -> timer 0-3, cascading, IRQs                   (src/core/timers)
//!   cart     -> SRAM / Flash(CFI) / EEPROM                   (src/core/eeprom.hpp etc.)
//!   savestate-> GBASTATE format v1                           (src/core/savestate.cpp)
//!
//! Golden contract: every ported module must reproduce the C++ goldens byte-exactly
//! (tests/golden in the C++ repo: 11 PNGs, WAVs, trace logs).

pub mod apu;
pub mod audio;
pub mod bus;
pub mod cart;
pub mod cart_save;
pub mod cpu;
pub mod dma;
pub mod driver;
pub mod machine;
pub mod mmio;
pub mod ppu;
pub mod savestate;
pub mod swi;
pub mod debuglog;
pub mod disasm;
pub mod timers;
pub mod trace;
pub mod texwatch;
