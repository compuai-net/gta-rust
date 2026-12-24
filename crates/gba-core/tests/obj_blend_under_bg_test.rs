//! Alpha blending across the BG/OBJ boundary (GBATEK / mGBA
//! `_compositeBlendNoObjwin`).
//!
//! SpongeBob -- Creature from the Krusty Krab, falling scene: BG2
//! (priority 0) lies above SpongeBob's OBJ (priority 1), but BG2 is
//! target-1 and the OBJ is target-2 (`BLDCNT=0x3F44`,
//! `BLDALPHA=0x0907`: blda=7, bldb=9). The hardware mixes
//! `mix5bit(7, BG2, 9, OBJ)`, so SpongeBob shows through veiled.
//! Pre-fix, `render_objs` discarded every OBJ pixel whose priority
//! was worse than the top BG's, so the blend never saw the sprite
//! and BG2 was mixed over the next BG / backdrop instead.
//!
//! The OBJ-vs-OBJ merge and the BG-vs-BG merge must keep their
//! winner; the composite loop picks the top layer by priority
//! (OBJ wins ties) and the layer beneath it -- which may be an OBJ
//! under a BG or a BG runner-up under a BG.

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const OAM: u32 = 0x0700_0000;
const PAL: u32 = 0x0500_0000;
const RED: u16 = 0x001F; // RGB555 red
const GREEN: u16 = 0x03E0; // RGB555 green
const BLUE: u16 = 0x7C00; // RGB555 blue
const WHITE: u16 = 0x7FFF;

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

/// Disable every OAM entry except #0 (zeroed entries draw at 0,0).
fn disable_other_oam(b: &mut Bus) {
    for n in 1..128 {
        b.write16(OAM + n * 8, 0x0200, 0);
    }
}

/// One solid-red 8x8 4bpp tile (tile 0, all pixels index 1) in the
/// OBJ area, OBJ palette idx 1 -> red.
fn solid_red_obj_tile(b: &mut Bus) {
    for byte in 0..32 {
        b.write8(VRAM + 0x10000 + byte, 0x11, 0);
    }
    b.write16(PAL + 0x200 + 2, RED, 0);
}

/// BG2: prio 0, charbase 1, 256c, screen base 29; tile 0 (all idx 2
/// = green) in every map cell of the first row.
fn bg2_green_prio0(b: &mut Bus) {
    b.write16(DISPCNT + 12, 0x1D84, 0); // BG2CNT
    b.write16(PAL + 4, GREEN, 0);
    for byte in 0..64 {
        b.write8(VRAM + 0x4000 + byte, 2, 0);
    }
    b.write16(VRAM + 0xE800, 0, 0); // BG2 map (0,0) -> tile 0
}

/// 8x8 OBJ at (0,0), tile 0, given priority.
fn set_obj_prio1(b: &mut Bus, prio: u16) {
    disable_other_oam(b);
    b.write16(OAM, 0, 0); // attr0: y=0, 8x8, 4bpp
    b.write16(OAM + 2, 0, 0); // attr1: x=0, size 0
    b.write16(OAM + 4, prio << 10, 0); // attr2: tile 0, prio, pal 0
}

#[test]
fn bg_target1_blends_over_obj_target2_under_it() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1400, 0); // mode 0, BG2 (bit 10) + OBJ (bit 12)
        bg2_green_prio0(&mut b);
        solid_red_obj_tile(&mut b);
        set_obj_prio1(&mut b, 1);
        // SpongeBob case: BG2 target-1, everything target-2, mode 1.
        b.write16(DISPCNT + 0x50, 0x3F44, 0);
        b.write16(DISPCNT + 0x52, 0x0907, 0); // blda=7, bldb=9
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        // mix5bit(7, green, 9, red): r=(31*9)/16=17, g=(31*7)/16=13
        assert_eq!(px(&ppu, 0, 0), 0x01B1, "BG2 (7/16) blended over OBJ (9/16)");
        assert_eq!(px(&ppu, 0, 7), 0x01B1, "whole tile blended the same way");
        // Outside the sprite BG2 blends over the (target-2) backdrop:
        // mix5bit(7, green, 9, backdrop=black) -> g=(31*7)/16=13.
        assert_eq!(px(&ppu, 0, 8), 0x01A0, "outside the sprite: BG2 over backdrop");
    });
}

#[test]
fn bg_over_obj_without_target2_wins_outright() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1400, 0);
        bg2_green_prio0(&mut b);
        solid_red_obj_tile(&mut b);
        set_obj_prio1(&mut b, 1);
        // Mode 1, BG2 target-1, but no target-2 bits at all.
        b.write16(DISPCNT + 0x50, 0x0044, 0);
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 0), GREEN as u32, "no target-2 beneath -> BG wins outright");
    });
}

#[test]
fn second_layer_is_obj_when_it_outranks_bg_runner_up() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1500, 0); // mode 0, BG0 (bit 8) + BG2 (bit 10) + OBJ (bit 12)
        bg2_green_prio0(&mut b);
        solid_red_obj_tile(&mut b);
        set_obj_prio1(&mut b, 1);
        // BG0: prio 2, charbase 0, 256c, screen base 28; tile 0 = all idx 3 (blue).
        b.write16(DISPCNT + 8, 0x1C82, 0); // BG0CNT: prio 2
        b.write16(PAL + 6, BLUE, 0);
        for byte in 0..64 {
            b.write8(VRAM + byte, 3, 0);
        }
        b.write16(VRAM + 0xE000, 0, 0);
        // BG2 target-1, OBJ + BG0 target-2, mode 1, 8/8 weights.
        b.write16(DISPCNT + 0x50, 0x1144, 0); // bits 2 (BG2 t1), 6-7 (mode 1), 8 (BG0 t2), 12 (OBJ t2)
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        // Layer beneath BG2 is the OBJ (prio 1), not BG0 (prio 2):
        // 8/8 mix of green and red.
        assert_eq!(px(&ppu, 0, 0), 0x01EF, "blend over OBJ, not over BG0 runner-up");
    });
}

#[test]
fn obj_target1_still_blends_over_bg_target2() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1400, 0);
        // BG2 prio 1 (below the OBJ), green.
        b.write16(DISPCNT + 12, 0x1D85, 0);
        b.write16(PAL + 4, GREEN, 0);
        for byte in 0..64 {
            b.write8(VRAM + 0x4000 + byte, 2, 0);
        }
        b.write16(VRAM + 0xE800, 0, 0);
        solid_red_obj_tile(&mut b);
        set_obj_prio1(&mut b, 0); // OBJ prio 0, above BG2
        // OBJ target-1 (bit 4), BG2 target-2 (bit 10), mode 1, 8/8.
        b.write16(DISPCNT + 0x50, 0x0450, 0);
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(px(&ppu, 0, 0), 0x01EF, "OBJ (red) 8/8 over BG2 (green)");
    });
}

#[test]
fn backdrop_is_target2_under_bg_target1() {
    run_big_stack(|| {
        // Sanity: existing backdrop path is untouched by the OBJ fix.
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x0100, 0);
        b.write16(DISPCNT + 8, 0x1C80, 0); // BG0 prio 0, 256c, screen 28
        b.write16(PAL, WHITE, 0);
        b.write16(PAL + 2, RED, 0);
        for byte in 0..64 {
            b.write8(VRAM + byte, 1, 0);
        }
        b.write16(VRAM + 0xE000, 0, 0);
        b.write16(DISPCNT + 0x50, 0x2041, 0); // BG0 t1, backdrop t2, mode 1
        b.write16(DISPCNT + 0x52, 0x0808, 0);
        let mut ppu = Ppu::new();
        ppu.render_line_now(&b, 0);
        assert_eq!(ppu.fb()[0], 0x3DFF, "BG0 red 8/8 over white backdrop");
    });
}
