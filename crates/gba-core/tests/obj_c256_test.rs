//! 256-color OBJ addressing (mGBA SPRITE_*_256 macros).
//!
//! The tile number counts 32-byte units; the byte address is built from
//! charBase/maskLo/maskHi/stride. The pre-fix renderer used
//! `tn * 64` with the tile number already doubled (step_h=2), reading
//! every tile 2x too far -- 256-color sprites (Crash level-select
//! crystals) showed neighbouring tiles as flat garbled blocks. The old
//! `c256_tiles_use_64_byte_stride` test enshrined that bug by laying
//! out "tile 2" at +0x80; the layout below uses the real +0x40.
//!
//! Also covers the affine y/h gate: a transformed sprite is positioned
//! by its matrix accumulators, so it must render past `y + h` (the
//! gate was applied to the affine path too, clipping double-size and
//! scaled sprites).

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const OAM: u32 = 0x0700_0000;
const PAL: u32 = 0x0500_0000;
const RED: u16 = 0x001F; // RGB555 red
const GREEN: u16 = 0x03E0; // RGB555 green

fn run_big_stack(f: impl FnOnce() + Send + 'static) {
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("spawn big-stack test thread");
    if child.join().is_err() {
        panic!("big-stack test thread panicked");
    }
}

fn px(ppu: &Ppu, line: i32, x: i32) -> u32 {
    ppu.fb()[(line as usize) * 240 + x as usize]
}

fn set_sprite(b: &mut Bus, a0: u16, a1: u16, a2: u16) {
    for n in 1..128 {
        b.write16(OAM + n * 8, 0x0200, 0); // disable all others
    }
    b.write16(OAM, a0, 0);
    b.write16(OAM + 2, a1, 0);
    b.write16(OAM + 4, a2, 0);
}

#[test]
fn c256_1d_tile_stride_is_32_byte_units() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Mode 0 + OBJ enable + 1D mapping (DISPCNT bit 6).
        b.write16(DISPCNT, 0x1040, 0);
        b.write16(PAL + 0x200 + 2, RED, 0); // idx 1
        b.write16(PAL + 0x200 + 4, GREEN, 0); // idx 2
        // Real layout: tile 0 at +0x00, tile 1 at +0x20, tile 2 at +0x40
        // (32-byte units). A 16x8 256-color sprite at tile 0 uses tiles
        // 0 (left) and 1 (right).
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0); // tile 0: red
            b.write8(VRAM + 0x10020 + byte, 2, 0); // tile 1: green
        }
        // 16x8 (shape 0, size 1), 256-color (bit 13), tile 0.
        set_sprite(&mut b, 1 << 14 | 1 << 13, 10 | 1 << 14, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "left half = tile 0");
        assert_eq!(px(&ppu, 0, 17), RED as u32, "left half, last px");
        assert_eq!(px(&ppu, 0, 18), GREEN as u32, "right half = tile 1");
        assert_eq!(px(&ppu, 0, 25), GREEN as u32, "right half, last px");
    });
}

#[test]
fn c256_1d_second_row_uses_stride_w() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        b.write16(PAL + 0x200 + 2, RED, 0);
        b.write16(PAL + 0x200 + 4, GREEN, 0);
        // 8x16 sprite at tile 0: top row tile 0 (red), bottom row
        // tile 1 (green) -- 1D stride is w = 8 bytes.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0);
            b.write8(VRAM + 0x10020 + byte, 2, 0);
        }
        // shape 2 (vertical), size 0: 8x16, 256-color.
        set_sprite(&mut b, 2 << 14 | 1 << 13, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "top = tile 0");
        ppu.render_line_now(&b, 8);
        assert_eq!(px(&ppu, 8, 10), GREEN as u32, "bottom = tile 1");
    });
}

#[test]
fn c256_2d_tile_stride_is_32_byte_rows() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Mode 0 + OBJ enable, 2D mapping (DISPCNT bit 6 clear).
        b.write16(DISPCNT, 0x1000, 0);
        b.write16(PAL + 0x200 + 2, RED, 0);
        b.write16(PAL + 0x200 + 4, GREEN, 0);
        // 16x8 sprite, tile 0: left tile at +0x00 (red), right tile
        // at +0x20 (green) -- 2D layout steps 32 rows of tiles.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0);
            b.write8(VRAM + 0x10020 + byte, 2, 0);
        }
        set_sprite(&mut b, 1 << 14 | 1 << 13, 10 | 1 << 14, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "2D left = tile 0");
        assert_eq!(px(&ppu, 0, 18), GREEN as u32, "2D right = tile 1");
    });
}

#[test]
fn affine_double_size_renders_past_y_plus_h() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        // One solid-red 8x8 tile at tile 0 (4bpp).
        for byte in 0..32 {
            b.write8(VRAM + 0x10000 + byte, 0x11, 0);
        }
        b.write16(PAL + 0x200 + 2, RED, 0);
        // Matrix 0: identity.
        b.write16(OAM + 0x400 + 0, 256, 0); // pa
        b.write16(OAM + 0x400 + 6, 256, 0); // pd
        // Transformed (bit 8) + double size (bit 9), identity matrix.
        // mGBA centers affine sprites on the BASE sprite's center, so
        // the doubled sprite renders on lines 4..11 at x=14.., not
        // 0..7 at x=10. The pre-fix y/h gate skipped lines >= y+h=8,
        // clipping the bottom half of the sprite.
        set_sprite(&mut b, 0x0100 | 0x0200, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_ne!(px(&ppu, 0, 10), RED as u32, "double-size: line 0 above sprite");
        ppu.render_line_now(&b, 8);
        assert_eq!(px(&ppu, 8, 14), RED as u32, "double-size: line 8 (past y+h)");
        assert_ne!(px(&ppu, 8, 10), RED as u32, "double-size: line 8, left of sprite");
        ppu.render_line_now(&b, 11);
        assert_eq!(px(&ppu, 11, 14), RED as u32, "double-size: line 11 last row");
        ppu.render_line_now(&b, 12);
        assert_ne!(px(&ppu, 12, 14), RED as u32, "double-size: line 12 past end");
    });
}
