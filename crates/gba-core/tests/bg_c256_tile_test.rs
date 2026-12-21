//! 256-color TEXT BG screen entries use a 10-bit tile number (GBATEK
//! "Screen Entry"): bits 0-9 = tile, bit 10 = HFlip, bit 11 = VFlip,
//! bits 12-15 = palette (ignored for 256 colors).
//!
//! Pre-fix, render_text_bg masked the tile with `entry & 0xFF` for 256-color
//! layers, so every entry pointing at tile > 255 was fetched from the wrong
//! tile (Crash Bandicoot gameplay: BG0 tree trunks / foliage rendered as
//! random-color blocks). Only affine BGs use 8-bit map entries.

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const PAL: u32 = 0x0500_0000;
const RED: u16 = 0x001F; // RGB555 red
const GREEN: u16 = 0x03E0; // RGB555 green

/// Run a test body on a big-stack thread. `Bus` alone is ~427 KiB
/// (EWRAM + IWRAM + VRAM + BIOS) and `render_line` adds per-line arrays,
/// so holding a `Bus` on the test harness's default 1 MiB thread stack
/// overflows it (STATUS_STACK_OVERFLOW on Windows) -- the same reason
/// gba-cli's `main` runs on a 256 MiB thread. Panics propagate via join.
fn run_big_stack(f: impl FnOnce() + Send + 'static) {
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("spawn big-stack test thread");
    if child.join().is_err() {
        panic!("big-stack test thread panicked");
    }
}

#[test]
fn c256_text_bg_tile_number_is_10_bits() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Mode 0, BG0 master enable only (DISPCNT bit 8).
        b.write16(DISPCNT, 0x0100, 0);
        // BG0CNT: prio 0, charbase 0, 256 colors (bit 7), screen base 28
        // (map at VRAM 0xE000), 256x256.
        b.write16(DISPCNT + 8, 0x1C80, 0);
        // BG palette (256-color): idx 1 -> red, idx 2 -> green.
        b.write16(PAL + 2, RED, 0);
        b.write16(PAL + 4, GREEN, 0);
        // Tile 300 (0x12C, > 255) = all idx 1 (red);
        // tile 44 (300 & 0xFF) = all idx 2 (green) -- the tile the old
        // 8-bit mask fetched instead.
        for byte in 0..64 {
            b.write8(VRAM + 300 * 64 + byte, 1, 0);
            b.write8(VRAM + 44 * 64 + byte, 2, 0);
        }
        // Screen entry (0, 0) = tile 300, no flips.
        b.write16(VRAM + 0xE000, 300, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], RED as u32, "tile 300 must be fetched, not tile 44");
        assert_eq!(ppu.fb()[7], RED as u32, "whole 8x8 tile 300 is red");
    });
}
