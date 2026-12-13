//! ppu.rs -- display processor (Rust rewrite of gba-emulator/src/core/
//! ppu.{hpp,cpp}).
//!
//! PHASE 4: the full port (modes 0-5, OBJ tiles, window/fade, framebuffer
//! blit) lands in Phase 4. This stub provides only what the Machine loop
//! and the trace-contract tests need: the frame-cycle constant (the golden
//! runs are frame-counted) and a cycle-consuming no-op step, so the
//! Machine loop keeps the exact C++ call shape.

/// Cycles per scanline (308 dots * 4 master clocks).
pub const K_LINE_CYCLES: u32 = 1232;
/// Scanlines per frame (160 visible + 68 vblank).
pub const K_LINES: u32 = 228;
/// Cycles per frame -- the golden runs are counted in these (280,896).
pub const K_FRAME_CYCLES: u64 = K_LINE_CYCLES as u64 * K_LINES as u64;

/// Framebuffer geometry (C++ `Machine::kFbW/kFbH`).
pub const FB_W: usize = 240;
pub const FB_H: usize = 160;

/// Display processor stub (Phase 4 replaces this with the real port).
#[derive(Debug)]
pub struct Ppu {
    /// 240x160 RGB555 words (C++ `Ppu::fb`).
    fb: [u32; FB_W * FB_H],
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            fb: [0; FB_W * FB_H],
        }
    }

    /// C++ `Ppu::step(cycles)`: advance the display generator by `cycles`
    /// master clocks. Phase 4 seam -- the stub consumes the cycles and does
    /// nothing else (no IRQs, no HALT latch, no VRAM writes).
    pub fn step(&mut self, _cycles: u32) {}

    pub fn fb(&self) -> &[u32; FB_W * FB_H] {
        &self.fb
    }

    pub fn fb_mut(&mut self) -> &mut [u32; FB_W * FB_H] {
        &mut self.fb
    }
}
