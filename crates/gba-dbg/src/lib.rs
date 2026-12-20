//! gba-dbg -- live GBA step-debugger exposed as a local HTTP server.
//!
//! The emulator runs in a dedicated worker thread that owns the [`Machine`].
//! The HTTP thread only exchanges commands via a channel, so all gba-core
//! mutation stays single-threaded (Machine is !Send). A tiny hand-rolled
//! HTTP/1.1 + JSON layer keeps the crate dependency-free (gba-core has none).
//!
//! Run:  gba-dbg --rom <rom> [--bios <bios>] [--port 7777] [--save <sav>]
//!
//! REST surface (see api module):
//!   GET  /state            -> full CPU/PPU state + disasm at pc
//!   GET  /regs             -> r0..r15, cpsr, cycles, thumb, halted
//!   GET  /mem?addr=&len=   -> memory window (worker roundtrip, hex words + bytes)
//!   POST /step?n=1         -> step n instructions (from current pc)
//!   POST /run?cycles=N     -> run until cycle budget reached
//!   POST /resume           -> run continuously until paused again
//!   GET  /trace?last=N     -> last N instructions from the ring buffer
//!   POST /watch?addr=&mask=-> toggle a memory watchpoint
//!   POST /bp?addr=         -> toggle a code breakpoint (stop-before-pc)
//!   GET  /stack            -> best-effort call stack from SP
//!   POST /save             -> flush the cartridge save
//!   POST /quit             -> shut the server down

pub mod api;
pub mod http;
pub mod json;
pub mod dbgstate;