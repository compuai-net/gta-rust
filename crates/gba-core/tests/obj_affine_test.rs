//! Sprite geometry edge cases (mGBA-verified):
//! - attr1 X is a 9-bit signed value: x=492 means -20, not +492, so a
//!   sprite flying in from the left edge is drawn.
//! - Y wraps at 256: a sprite at y=250 with height 8 appears on lines
//!   250..255 and 0..1.
//! - Rotation/scaling (attr0 bit 8) uses the OAM affine matrix table
//!   instead of being skipped (Crash's flying Vicarious-Visions
//!   letters are such sprites).
//!
//! Pre-fix, `render_objs` treated x as unsigned and skipped every
//! transformed sprite entirely.

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const OAM: u32 = 0x0700_0000;
const PAL: u32 = 0x0500_0000;
const RED: u16 = 0x001F; // RGB555 red
const GREEN: u16 = 0x03E0; // RGB555 green

/// Run a test body on a big-stack thread (same reason as the other PPU
/// tests: `Bus` alone is ~427 KiB, the harness stack is 1 MiB).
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

/// One solid-red 8x8 tile (tile 0, all pixels index 1) in the OBJ area
/// (mode 0 -> tile_base 0x10000).
fn solid_red_tile(b: &mut Bus) {
    for byte in 0..32 {
        b.write8(VRAM + 0x10000 + byte, 0x11, 0);
    }
    b.write16(PAL + 0x200 + 2, RED, 0);
}

fn set_sprite(b: &mut Bus, a0: u16, a1: u16, a2: u16) {
    // Zeroed OAM entries are not disabled (bit 9 clear) and would draw
    // a sprite at (0, 0); disable every entry except the one under test.
    for n in 1..128 {
        b.write16(OAM + n * 8, 0x0200, 0);
    }
    b.write16(OAM, a0, 0);
    b.write16(OAM + 2, a1, 0);
    b.write16(OAM + 4, a2, 0);
}

#[test]
fn negative_x_is_drawn() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0); // OBJ enable + 1D mapping
        solid_red_tile(&mut b);
        // 8x8 sprite at x=-4 (9-bit: 508), y=0, tile 0.
        set_sprite(&mut b, 0, 508, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        // Pixels x=0..3 belong to the sprite (its left 4 px are off-screen).
        assert_eq!(px(&ppu, 0, 0), RED as u32, "negative x: first visible px");
        assert_eq!(px(&ppu, 0, 3), RED as u32, "negative x: last visible px");
        assert_eq!(px(&ppu, 0, 4), 0, "negative x: beyond sprite");
    });
}

#[test]
fn y_wraps_at_256() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        solid_red_tile(&mut b);
        // 8x8 sprite at x=10, y=252: the visible half is lines 0..3
        // (the 252..255 half is VBlank and never rendered).
        set_sprite(&mut b, 252, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "wrapped to line 0");
        assert_ne!(px(&ppu, 0, 0), RED as u32, "only the sprite is drawn");
        ppu.render_line_now(&b, 3);
        assert_eq!(px(&ppu, 3, 10), RED as u32, "wrapped to line 3");
        ppu.render_line_now(&b, 4);
        assert_eq!(px(&ppu, 4, 10), 0, "line 4 is past the sprite");
    });
}

#[test]
fn affine_sprite_identity_matrix() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        solid_red_tile(&mut b);
        // OAM matrix 0: identity (pa=256, pb=0, pc=0, pd=256).
        b.write16(OAM + 6, 256, 0); // pa
        b.write16(OAM + 14, 0, 0); // pb
        b.write16(OAM + 22, 0, 0); // pc
        b.write16(OAM + 30, 256, 0); // pd
        // Transformed sprite (attr0 bit 8), matrix index 0 (attr1
        // bits 9-13), at x=10, y=0, tile 0, 8x8.
        set_sprite(&mut b, 0x0100, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "identity matrix: left px");
        assert_eq!(px(&ppu, 0, 17), RED as u32, "identity matrix: right px");
        assert_ne!(px(&ppu, 0, 18), RED as u32, "identity matrix: past sprite");
        ppu.render_line_now(&b, 7);
        assert_eq!(px(&ppu, 7, 10), RED as u32, "identity matrix: bottom row");
    });
}

#[test]
fn affine_sprite_negative_x() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        solid_red_tile(&mut b);
        b.write16(OAM + 6, 256, 0);
        b.write16(OAM + 30, 256, 0);
        // Transformed, identity, at x=-4 (508), y=0.
        set_sprite(&mut b, 0x0100, 508, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 0), RED as u32, "affine negative x: first visible px");
        assert_eq!(px(&ppu, 0, 3), RED as u32, "affine negative x: last visible px");
        assert_eq!(px(&ppu, 0, 4), 0, "affine negative x: beyond sprite");
    });
}

#[test]
fn affine_sprite_flip_matrix() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        // Tile 0: left half (lx 0..3) green (idx 2), right half
        // (lx 4..7) red (idx 1). 4bpp: byte 0/1 -> lx 0..3, byte 2/3
        // -> lx 4..7.
        for row in 0..8 {
            for col in 0..4 {
                let v = if col < 2 { 0x22 } else { 0x11 };
                b.write8(VRAM + 0x10000 + row * 4 + col, v, 0);
            }
        }
        b.write16(PAL + 0x200 + 2, RED, 0);
        b.write16(PAL + 0x200 + 4, GREEN, 0);
        // Matrix 0: horizontal mirror (pa=-256, pd=256). Write pb/pc
        // explicitly too, so the matrix is fully defined.
        b.write16(OAM + 6, (-256i16) as u16, 0);
        b.write16(OAM + 14, 0, 0);
        b.write16(OAM + 22, 0, 0);
        b.write16(OAM + 30, 256, 0);
        // Transformed sprite at x=10, y=0, tile 0.
        set_sprite(&mut b, 0x0100, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        // Mirrored: screen left shows the tile's right half (red),
        // screen right shows the tile's left half (green).
        // The first screen pixel (x=10) maps outside the sprite under
        // pa=-256, so the visible range is x=11..17 (clip-off).
        assert_eq!(px(&ppu, 0, 11), RED as u32, "mirrored: left = tile right half");
        assert_eq!(px(&ppu, 0, 17), GREEN as u32, "mirrored: right = tile left half");
    });
}

/// Matrix 1 (not just matrix 0) must be read interleaved at base
/// 1*32: pa/+6, pb/+14, pc/+22, pd/+30. Before the fix the renderer
/// read OAM+0x400+mat_idx*8, i.e. unmapped/zero memory.
#[test]
fn affine_matrix_index_1_interleaved() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        solid_red_tile(&mut b);
        // Identity in matrix 1 (base byte 32).
        b.write16(OAM + 32 + 6, 256, 0); // pa
        b.write16(OAM + 32 + 14, 0, 0); // pb
        b.write16(OAM + 32 + 22, 0, 0); // pc
        b.write16(OAM + 32 + 30, 256, 0); // pd
        // Transformed sprite, matrix index 1 (attr1 bits 9-13), x=10, y=0.
        set_sprite(&mut b, 0x0100, 10 | (1 << 9), 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "matrix 1 identity: left px");
        assert_eq!(px(&ppu, 0, 17), RED as u32, "matrix 1 identity: right px");
        assert_ne!(px(&ppu, 0, 18), RED as u32, "matrix 1 identity: past sprite");
    });
}

/// The Y gate applies to transformed sprites too (mGBA CleanOAM /
/// PreprocessSpriteLayer): a sprite at y=20 must not draw on lines
/// 0..19 or 28+. Before the fix the gate was skipped for transformed
/// sprites, painting the sprite on every line.
#[test]
fn affine_y_gate_applies_to_transformed() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0);
        solid_red_tile(&mut b);
        // Identity in matrix 0 (interleaved).
        b.write16(OAM + 6, 256, 0); // pa
        b.write16(OAM + 14, 0, 0); // pb
        b.write16(OAM + 22, 0, 0); // pc
        b.write16(OAM + 30, 256, 0); // pd
        // Transformed, identity, x=10, y=20, 8x8.
        set_sprite(&mut b, 0x0100 | 20, 10, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_ne!(px(&ppu, 0, 10), RED as u32, "transformed: line 0 above sprite");
        ppu.render_line_now(&b, 19);
        assert_ne!(px(&ppu, 19, 10), RED as u32, "transformed: line 19 above sprite");
        ppu.render_line_now(&b, 20);
        assert_eq!(px(&ppu, 20, 10), RED as u32, "transformed: first row");
        ppu.render_line_now(&b, 27);
        assert_eq!(px(&ppu, 27, 10), RED as u32, "transformed: last row");
        ppu.render_line_now(&b, 28);
        assert_ne!(px(&ppu, 28, 10), RED as u32, "transformed: line 28 past sprite");
    });
}
