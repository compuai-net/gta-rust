//! Alpha blending (BLDCNT mode 1): a target-1 layer over a target-2
//! layer is mixed with BLDA/BLDB weights, per channel, /16.
//!
//! Zelda Minish Cap intro: BG1 (narrative text) is target-1 and BG2
//! (opaque stained-glass window) is target-2 with BLDCNT=0x0C24,
//! BLDALPHA=0x0F06 (blda=6, bldb=15). Without blending the opaque BG2
//! hides the text completely; with blending the text shows through.
//!
//! Pre-fix, `render_line` had no mode-1 path at all (the module header
//! listed alpha blending under "NOT implemented"), so the upper layer
//! always won outright.

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const PAL: u32 = 0x0500_0000;
const RED: u16 = 0x001F; // RGB555 red
const GREEN: u16 = 0x03E0; // RGB555 green
const WHITE: u16 = 0x7FFF;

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

/// Two 256-color text layers, both fully opaque:
/// BG1 (lower priority 1) = RED, BG2 (higher priority 0) = GREEN.
/// BLDCNT mode 1: BG2 target-1, BG1 target-2; BLDALPHA blda=16, bldb=0
/// => the result must be pure GREEN (upper layer fully weighted).
/// Then blda=8, bldb=8 => every channel is the average of red and
/// green: r=(31*8+0*8)/16=15, g=(0*8+31*8)/16=15, b=0 => 0x03FF.
fn two_layer_setup(b: &mut Bus) {
    b.write16(DISPCNT, 0x0600, 0); // mode 0, BG1 (bit 9) + BG2 (bit 10) master enable
    // BG1CNT: prio 1, charbase 0, 256c, screen base 28 (map 0xE000)
    b.write16(DISPCNT + 10, 0x1C81, 0);
    // BG2CNT: prio 0, charbase 1 (tiles at 0x4000), 256c, screen base 29
    b.write16(DISPCNT + 12, 0x1D84, 0); // screen base 29 (map 0xE800)
    // Palette: idx 1 -> red (BG1), idx 1 -> green would clash, so use
    // idx 1 for BG1 and idx 2 for BG2; screen entries pick the tile.
    b.write16(PAL + 2, RED, 0);
    b.write16(PAL + 4, GREEN, 0);
    // BG1 tile 0 (charbase 0) = all idx 1 (red)
    for byte in 0..64 {
        b.write8(VRAM + byte, 1, 0);
    }
    // BG2 tile 0 (charbase 1) = all idx 2 (green)
    for byte in 0..64 {
        b.write8(VRAM + 0x4000 + byte, 2, 0);
    }
    b.write16(VRAM + 0xE000, 0, 0); // BG1 map (0,0) -> tile 0
    b.write16(VRAM + 0xE800, 0, 0); // BG2 map (0,0) -> tile 0
}

#[test]
fn alpha_blend_mixes_target1_over_target2() {
    run_big_stack(|| {
        let mut b = Bus::new();
        two_layer_setup(&mut b);
        // BLDCNT: BG2 target-1 (bit 2), BG1 target-2 (bit 9), mode 1.
        b.write16(DISPCNT + 0x50, 0x0244, 0); // bits 2 (BG2 t1), 6-7 (mode 1), 9 (BG1 t2)
        // BLDALPHA: blda=16, bldb=0 -> upper layer wins completely.
        b.write16(DISPCNT + 0x52, 0x0010, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], GREEN as u32, "blda=16,bldb=0 -> pure upper layer");
        assert_eq!(ppu.fb()[7], GREEN as u32, "whole tile blended the same way");

        // blda=8, bldb=8 -> average of red and green:
        // r=(31*8+0*8)/16=15, g=(0*8+31*8)/16=15, b=0.
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], 0x01EF, "8/8 mix of red (31,0,0) and green (0,31,0): r=g=(31*8)/16=15");

        // blda=0, bldb=16 -> lower layer (red) wins completely.
        b.write16(DISPCNT + 0x52, 0x1000, 0);
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], RED as u32, "blda=0,bldb=16 -> pure lower layer");
    });
}

#[test]
fn no_blend_when_targets_do_not_pair() {
    run_big_stack(|| {
        let mut b = Bus::new();
        two_layer_setup(&mut b);
        // Mode 1 but BG2 is target-1 AND BG1 is target-1 too (no target-2
        // beneath it): the upper layer must win outright.
        b.write16(DISPCNT + 0x50, 0x0046, 0); // bits 1+2 target-1, mode 1
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], GREEN as u32, "no target-2 beneath -> no blending");

        // Mode 0 (no blend) with the same weights: still pure green.
        b.write16(DISPCNT + 0x50, 0x0000, 0);
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], GREEN as u32, "mode 0 -> no blending");
    });
}

#[test]
fn alpha_blend_over_backdrop() {
    run_big_stack(|| {
        let mut b = Bus::new();
        // Only BG0: 256c, prio 0, charbase 0, screen base 28.
        b.write16(DISPCNT, 0x0100, 0);
        b.write16(DISPCNT + 8, 0x1C80, 0);
        // Backdrop = palette 0 color 0 = white; tile 0 = all idx 1 (red).
        b.write16(PAL, WHITE, 0);
        b.write16(PAL + 2, RED, 0);
        for byte in 0..64 {
            b.write8(VRAM + byte, 1, 0);
        }
        b.write16(VRAM + 0xE000, 0, 0);
        // BLDCNT: BG0 target-1 (bit 0), backdrop target-2 (bit 13), mode 1.
        b.write16(DISPCNT + 0x50, 0x2041, 0);
        // blda=8, bldb=8 -> average of red and white.
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        // r: (31*8 + 31*8)/16 = 31; g: (0*8 + 31*8)/16 = 15; b: (0*8 + 31*8)/16 = 15
        assert_eq!(ppu.fb()[0], 0x3DFF, "BG0 over backdrop, 8/8 mix of red and white");
    });
}
