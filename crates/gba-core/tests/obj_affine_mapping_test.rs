//! Empirische Prüfung des affinen OBJ-Pfades gegen einen unabhängigen
//! mGBA-Simulator (affine_sim.py): eine 8x8-Kachel, deren Pixel den
//! Palette-Index (lx+1) trägt (Zeile 1 trägt (ly+1) = 2, also konstant),
//! sodass jede Bildschirmspalte verrät, welche localX der Renderer gewählt
//! hat. Die Erwartungswerte stammen aus dem Simulator, nicht aus dem Code.

use gba_core::bus::Bus;
use gba_core::ppu::Ppu;

const DISPCNT: u32 = 0x0400_0000;
const VRAM: u32 = 0x0600_0000;
const OAM: u32 = 0x0700_0000;
const PAL: u32 = 0x0500_0000;

fn run_big_stack(f: impl FnOnce() + Send + 'static) {
    let child = std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(f)
        .expect("spawn");
    if child.join().is_err() {
        panic!("big-stack test thread panicked");
    }
}

fn px(ppu: &Ppu, line: i32, x: i32) -> u32 {
    ppu.fb()[(line as usize) * 240 + x as usize]
}

/// Palette: idx i -> i*0x100 (unterscheidbar, idx 0 transparent).
fn palette(b: &mut Bus) {
    for i in 0..=15u32 {
        b.write16(PAL + 0x200 + i * 2, (i * 0x100) as u16, 0);
    }
}

/// Tile 0: Zeile r, Pixel lx -> Index lx+1 (Zeile 1 -> Index 2, damit
/// localY=1 von localY=0 unterscheidbar ist, ohne lx zu vermischen).
fn coded_tile(b: &mut Bus) {
    for row in 0..8u32 {
        for pair in 0..4u32 {
            let idx_lo: u32 = if row == 1 { 2 } else { pair * 2 + 1 };
            let idx_hi: u32 = if row == 1 { 2 } else { pair * 2 + 2 };
            b.write8(VRAM + 0x10000 + row * 4 + pair, (idx_lo | (idx_hi << 4)) as u8, 0);
        }
    }
}

fn set_sprite(b: &mut Bus, a0: u16, a1: u16, a2: u16) {
    for n in 1..128 {
        b.write16(OAM + n * 8, 0x0200, 0);
    }
    b.write16(OAM, a0, 0);
    b.write16(OAM + 2, a1, 0);
    b.write16(OAM + 4, a2, 0);
}

fn set_matrix(b: &mut Bus, pa: i16, pb: i16, pc: i16, pd: i16) {
    b.write16(OAM + 6, pa as u16, 0);
    b.write16(OAM + 14, pb as u16, 0);
    b.write16(OAM + 22, pc as u16, 0);
    b.write16(OAM + 30, pd as u16, 0);
}

/// Erwartung: (Bildschirm-x -> Palette-Index) aus affine_sim.py.
fn check(b: &mut Bus, line: i32, expect: &[(i32, u32)], label: &str) {
    let mut ppu = Ppu::new();
    ppu.render_line_now(b, line);
    for &(x, idx) in expect {
        assert_eq!(
            px(&ppu, line, x),
            idx * 0x100,
            "{label}: line {line} screen x={x} must be palette idx {idx}"
        );
    }
}

#[test]
fn affine_local_x_mapping_matches_mgba_sim() {
    run_big_stack(|| {
        let mut b = Bus::new();
        b.write16(DISPCNT, 0x1040, 0); // OBJ + 1D mapping, mode 0
        palette(&mut b);
        coded_tile(&mut b);

        // Identity: outX 10..17 -> localX 0..7 (Zeile 0).
        set_matrix(&mut b, 256, 0, 0, 256);
        set_sprite(&mut b, 0x0100, 10, 0);
        check(&mut b, 0, &[(10, 1), (11, 2), (12, 3), (13, 4), (14, 5), (15, 6), (16, 7), (17, 8)], "identity line 0");

        // Horizontal flip pa=-256: outX 11..17 -> localX 7..1.
        set_matrix(&mut b, -256, 0, 0, 256);
        set_sprite(&mut b, 0x0100, 10, 0);
        check(&mut b, 0, &[(11, 8), (12, 7), (13, 6), (14, 5), (15, 4), (16, 3), (17, 2)], "flip line 0");

        // 2x scale (pa=pd=512) with DoubleSize (attr0 bit 9), Zeile 8:
        // outX 16,17,18,19 -> localX 0,2,4,6, localY=4.
        set_matrix(&mut b, 512, 0, 0, 512);
        set_sprite(&mut b, 0x0300, 10, 0);
        check(&mut b, 8, &[(16, 1), (17, 3), (18, 5), (19, 7)], "scale 2x line 8");

        // Shear pb=256, Zeile 0: outX 14..17 -> localX 0..3.
        set_matrix(&mut b, 256, 256, 0, 256);
        set_sprite(&mut b, 0x0100, 10, 0);
        check(&mut b, 0, &[(14, 1), (15, 2), (16, 3), (17, 4)], "shear line 0");

        // 45-degree rotation pa=pb=181, pc=-181, pd=181, Zeile 0:
        // outX 13,14,15 -> (localX 0, localY 1), (1,1), (1,0).
        set_matrix(&mut b, 181, 181, -181, 181);
        set_sprite(&mut b, 0x0100, 10, 0);
        check(&mut b, 0, &[(13, 2), (14, 2), (15, 2)], "rot45 line 0");
        // Zeile 4: outX 10..17 -> local (1,6),(1,6),(2,5),(3,4),(4,4),(4,3),(5,2),(6,1).
        check(&mut b, 4, &[(10, 2), (11, 2), (12, 3), (13, 4), (14, 5), (15, 5), (16, 6), (17, 2)], "rot45 line 4");
    });
}
