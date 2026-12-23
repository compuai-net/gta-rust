//! OBJ HFlip/VFlip mirrors the whole sprite (GBATEK "Objects").
//!
//! The tile index must be mirrored across the sprite's tile grid, not just
//! the pixel offset inside the 8x8 tile. Pre-fix, only lx/ly were flipped,
//! so each tile was mirrored in place but tile order stayed L->R: a
//! flipped sprite rendered as two halves both facing the wrong way
//! (Crash Bandicoot walking backward).

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const OAM: u32 = 0x0700_0000;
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

fn setup() -> (Bus, Ppu) {
    let mut b = Bus::new();
    // Mode 0 + OBJ master enable (DISPCNT bit 12) + 1D tile mapping (bit 6): tile order is row-major, so a 16x16 sprite uses tiles 2,3 / 4,5.
    b.write16(DISPCNT, 0x1040, 0);
    // OBJ palette (4bpp): idx 1 -> red, idx 2 -> green.
    b.write16(PAL + 0x200 + 2, RED, 0);
    b.write16(PAL + 0x200 + 4, GREEN, 0);
    // Tiles 2,4 = red (value 1), tiles 3,5 = green (value 2).
    for byte in 0..32 {
        for (t, v) in [(2u32, 0x11u8), (4, 0x11), (3, 0x22), (5, 0x22)] {
            b.write8(VRAM + 0x10000 + t * 32 + byte, v, 0);
        }
    }
    (b, Ppu::new())
}

fn set_sprite(b: &mut Bus, x: i32, y: i32, w_shape: u16, h_shape: u16, attr1: u16, tile: u16) {
    // attr0: Y, shape (bits 14-15), 4bpp off (bit 13 = 0)
    let a0 = (y as u16 & 0xFF) | (w_shape << 14);
    // attr1: X (bits 0-8), HFlip bit 12 / VFlip bit 13 (attr1 param), size bits 14-15
    let a1 = ((x as u16) & 0x1FF) | (h_shape << 14) | attr1;
    // attr2: tile, priority 0, palette 0
    let a2 = tile;
    b.write16(OAM, a0, 0);
    b.write16(OAM + 2, a1, 0);
    b.write16(OAM + 4, a2, 0);
}

fn px(ppu: &Ppu, line: i32, x: i32) -> u32 {
    ppu.fb()[(line as usize) * 240 + x as usize]
}

#[test]
fn c256_tiles_use_32_byte_unit_stride() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Mode 0 + OBJ master enable + 1D tile mapping.
        b.write16(DISPCNT, 0x1040, 0);
        // 256-color OBJ palette: idx 1 -> red, idx 2 -> green.
        b.write16(PAL + 0x200 + 2, RED, 0);
        b.write16(PAL + 0x200 + 4, GREEN, 0);
        // 256-color tile numbers count 32-byte units (mGBA
        // SPRITE_*_256): tile 0 at VRAM 0x10000 = all idx 1 (red),
        // tile 1 at VRAM 0x10020 = all idx 2 (green). The pre-fix
        // renderer used tn*64 with the tile number already doubled,
        // reading the right half from +0x80 instead of +0x20.
        for byte in 0..64 {
            b.write8(VRAM + 0x10000 + byte, 1, 0);
            b.write8(VRAM + 0x10020 + byte, 2, 0);
        }
        // 16x8 sprite, 256-color (attr0 bit 13), tile 0 -> tiles 0 (left) + 1 (right).
        let a0 = 0u16 | (1 << 14) | (1 << 13);
        let a1 = 10u16 | (1 << 14);
        let a2 = 0u16;
        b.write16(OAM, a0, 0);
        b.write16(OAM + 2, a1, 0);
        b.write16(OAM + 4, a2, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "left half = tile 0");
        assert_eq!(px(&ppu, 0, 18), GREEN as u32, "right half = tile 1 (32-byte unit stride)");
        assert_eq!(px(&ppu, 0, 25), GREEN as u32, "right half, last px");
    });
}

#[test]
fn hflip_mirrors_tile_order_not_just_pixels() {
    run_big_stack(|| {
        let (mut b, mut ppu) = setup();
        // 16x8 sprite (shape 0, size 1): tiles 2 (left) + 3 (right).
        set_sprite(&mut b, 10, 0, 0, 1, 0, 2);
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "unflipped left half = tile 2");
        assert_eq!(px(&ppu, 0, 17), RED as u32, "unflipped left half, last px");
        assert_eq!(px(&ppu, 0, 18), GREEN as u32, "unflipped right half = tile 3");

        // HFlip: tile order must reverse -- left half shows tile 3 (green).
        set_sprite(&mut b, 10, 0, 0, 1, 0x1000, 2);
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), GREEN as u32, "hflipped left half = tile 3");
        assert_eq!(px(&ppu, 0, 17), GREEN as u32, "hflipped left half, last px");
        assert_eq!(px(&ppu, 0, 18), RED as u32, "hflipped right half = tile 2");
        assert_eq!(px(&ppu, 0, 25), RED as u32, "hflipped right half, last px");
    });
}

#[test]
fn vflip_mirrors_tile_rows() {
    run_big_stack(|| {
        let (mut b, mut ppu) = setup();
        // 8x16 sprite (shape 2 vertical, size 0): 1D tile grid is
        // row-major -> tile 2 on top, tile 3 below.
        set_sprite(&mut b, 10, 0, 2, 0, 0, 2);
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), RED as u32, "unflipped top = tile 2");
        ppu.render_line_now(&b, 8);
        assert_eq!(px(&ppu, 8, 10), GREEN as u32, "unflipped bottom = tile 3");

        // VFlip: top row becomes tile 3.
        set_sprite(&mut b, 10, 0, 2, 0, 0x2000, 2);
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), GREEN as u32, "vflipped top = tile 3");
        ppu.render_line_now(&b, 8);
        assert_eq!(px(&ppu, 8, 10), RED as u32, "vflipped bottom = tile 2");
    });
}

#[test]
fn hflip_vflip_combined() {
    run_big_stack(|| {
        let (mut b, mut ppu) = setup();
        // 16x16 sprite, both flips: top-left pixel must be tile 3 (bottom-right
        // tile of the unflipped sprite).
        set_sprite(&mut b, 10, 0, 0, 1, 0x3000, 2);
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 10), GREEN as u32, "both flips: top-left = tile 3");
        ppu.render_line_now(&b, 8);
        assert_eq!(px(&ppu, 8, 10), GREEN as u32, "both flips: bottom-left = tile 3");
    });
}
