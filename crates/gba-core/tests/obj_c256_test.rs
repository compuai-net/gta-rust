//! 256-color OBJ addressing (mGBA SPRITE_*_256 macros).
//!
//! A 256-color 8x8 tile is 64 bytes (8 rows x 8 bytes) and the tile
//! number counts 32-byte units, so tile `n` starts at byte `n * 0x20`:
//! the left half of a 16x8 sprite at tile 0 uses tile 0 (bytes
//! 0..64), the right half uses tile 1 (bytes 64..128, i.e. +0x40).
//! The renderer builds the address from charBase/maskLo/maskHi/stride
//! (mGBA SPRITE_YBASE_256 / SPRITE_XBASE_256). The tests below lay the
//! tiles out at their true 64-byte offsets and check *every* row, so
//! a half-tile offset or a wrong stride fails instead of passing on
//! row 0 only (an earlier version laid "tile 1" at +0x20, into the
//! second half of tile 0, and only checked row 0 -- falsely green).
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
fn c256_1d_tiles_are_64_bytes() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Mode 0 + OBJ enable + 1D mapping (DISPCNT bit 6).
        b.write16(DISPCNT, 0x1040, 0);
        b.write16(PAL + 0x200 + 2, RED, 0); // idx 1
        b.write16(PAL + 0x200 + 4, GREEN, 0); // idx 2
        // Real layout: tile 0 at +0x00 (64 bytes), tile 1 at +0x40
        // (64 bytes). A 16x8 256-color sprite at tile 0 uses tile 0
        // (left) and tile 1 (right); stride 16 steps one tile per
        // 8-pixel column.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0); // tile 0: red
            b.write8(VRAM + 0x10040 + byte, 2, 0); // tile 1: green
        }
        // 16x8 (shape 0, size 1), 256-color (bit 13), tile 0.
        set_sprite(&mut b, 1 << 14 | 1 << 13, 10 | 1 << 14, 0);
        let mut ppu = Ppu::new();
        for line in 0..8 {
            ppu.render_line_now(&b, line);
            assert_eq!(px(&ppu, line, 10), RED as u32, "left half = tile 0, row {line}");
            assert_eq!(px(&ppu, line, 17), RED as u32, "left half, last px, row {line}");
            assert_eq!(px(&ppu, line, 18), GREEN as u32, "right half = tile 1, row {line}");
            assert_eq!(px(&ppu, line, 25), GREEN as u32, "right half, last px, row {line}");
        }
    });
}

#[test]
fn c256_1d_second_row_uses_stride_w() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        b.write16(PAL + 0x200 + 2, RED, 0);
        b.write16(PAL + 0x200 + 4, GREEN, 0);
        // 8x16 sprite at tile 0: top row tile 0 (red, +0x00),
        // bottom row tile 1 (green, +0x40) -- 1D stride is w = 8.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0);
            b.write8(VRAM + 0x10040 + byte, 2, 0);
        }
        // shape 2 (vertical), size 0: 8x16, 256-color.
        set_sprite(&mut b, 2 << 14 | 1 << 13, 10, 0);
        let mut ppu = Ppu::new();
        for line in 0..8 {
            ppu.render_line_now(&b, line);
            assert_eq!(px(&ppu, line, 10), RED as u32, "top = tile 0, row {line}");
        }
        for line in 8..16 {
            ppu.render_line_now(&b, line);
            assert_eq!(px(&ppu, line, 10), GREEN as u32, "bottom = tile 1, row {line}");
        }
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
        // 16x8 sprite, tile 0: left tile at +0x00 (red, 64 bytes),
        // right tile at +0x40 (green, 64 bytes) -- 2D layout steps
        // 32 rows of 32-byte units (0x400 bytes), and a 16x8 sprite
        // only uses row 0, so the right tile is tile 1 = +0x40.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0);
            b.write8(VRAM + 0x10040 + byte, 2, 0);
        }
        set_sprite(&mut b, 1 << 14 | 1 << 13, 10 | 1 << 14, 0);
        let mut ppu = Ppu::new();
        for line in 0..8 {
            ppu.render_line_now(&b, line);
            assert_eq!(px(&ppu, line, 10), RED as u32, "2D left = tile 0, row {line}");
            assert_eq!(px(&ppu, line, 18), GREEN as u32, "2D right = tile 1, row {line}");
        }
    });
}

#[test]
fn c256_1d_odd_tile_start_advances_by_one_tile() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        b.write16(PAL + 0x200 + 2, RED, 0); // idx 1
        b.write16(PAL + 0x200 + 4, GREEN, 0); // idx 2
        // Tile 3 at +0x60 (64 bytes), tile 4 at +0xA0 (64 bytes).
        // A 16x8 sprite starting at tile 3 uses tile 3 (left) and
        // tile 4 (right). A char_base of tile*0x40 (doubled) would
        // read tile 3 at +0xC0 and tile 4 at +0x100 -- wrong.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + 0x60 + byte, 1, 0); // tile 3: red
            b.write8(VRAM + 0x10000 + 0xA0 + byte, 2, 0); // tile 4: green
        }
        // 16x8, 256-color, tile 3.
        set_sprite(&mut b, 1 << 14 | 1 << 13, 10 | 1 << 14, 3);
        let mut ppu = Ppu::new();
        for line in 0..8 {
            ppu.render_line_now(&b, line);
            assert_eq!(px(&ppu, line, 10), RED as u32, "left = tile 3, row {line}");
            assert_eq!(px(&ppu, line, 18), GREEN as u32, "right = tile 4, row {line}");
        }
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
