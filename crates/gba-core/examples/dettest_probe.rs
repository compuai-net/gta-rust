// Write det_test=7 (0x0200A818) while on the BitUnPack detail; re-render via
// A-hold; observe whether title AND rows follow det_test or stay on tests[0].
use gba_core::machine::{Machine, SavOpts, K_FB_H, K_FB_W};
use std::io::Write;
const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955;
const FRAME: u64 = 280_896;
const KEY_A: u16 = 0x0001;
const KEY_DOWN: u16 = 0x0080;
const TESTS_BASE: u32 = 0x0200_A004;
const CASES_BASE: u32 = 0x0200_0000;
const DET_TEST: u32 = 0x0200_A818;
fn rgb555(v: u32) -> [u8; 3] {
    let (r5, g5, b5) = (v & 0x1F, (v >> 5) & 0x1F, (v >> 10) & 0x1F);
    [((r5 << 3) | (r5 >> 2)) as u8, ((g5 << 3) | (g5 >> 2)) as u8, ((b5 << 3) | (b5 >> 2)) as u8]
}
fn main() {
    let mut m = Machine::new();
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot("/workspace/uploads/ecac6cb4adcc-test_rom.gba", &sav), "boot");
    let mut cyc = 0u64;
    let mut magic = 0u32;
    for _ in 0..3000 {
        magic = m.bus.read32(SUMMARY, 0x0800_0000, false);
        if magic == UI_MAGIC { break; }
        cyc += FRAME; m.run_to_cycle(cyc, 0);
    }
    assert_eq!(magic, UI_MAGIC);
    cyc += 30 * FRAME; m.run_to_cycle(cyc, 0);
    // navigate + open BitUnPack
    for _ in 0..9 {
        m.bus.set_key(KEY_DOWN, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
        m.bus.set_key(KEY_DOWN, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    }
    m.bus.set_key(KEY_A, true); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    m.bus.set_key(KEY_A, false); cyc += 5 * FRAME; m.run_to_cycle(cyc, 0);
    let name_of = |m: &mut Machine, idx: u32| -> (String, u16) {
        let tb = TESTS_BASE + idx * 16;
        let np = m.bus.read32(tb, 0x0800_0000, false);
        let nl = m.bus.read32(tb + 4, 0x0800_0000, false);
        let mut out = String::new();
        for k in 0..nl.min(24) {
            let c = m.bus.read8(np + k, 0x0800_0000, false);
            if c == 0 { break; }
            out.push(c as char);
        }
        let first = m.bus.read16(tb + 8, 0x0800_0000, false);
        (out, first)
    };
    let (n9, f9) = name_of(&mut m, 9);
    let (n0, f0) = name_of(&mut m, 0);
    let (n7, f7) = name_of(&mut m, 7);
    println!("tests[9]={n9:?} first={f9} | tests[0]={n0:?} first={f0} | tests[7]={n7:?} first={f7}");
    let shot = |m: &Machine, name: &str| {
        let fb = m.fb();
        let mut rgb = vec![0u8; fb.len() * 3];
        for (i, &v) in fb.iter().enumerate() { let [r, g, b] = rgb555(v); rgb[i*3]=r; rgb[i*3+1]=g; rgb[i*3+2]=b; }
        let path = format!("/workspace/.tmp/suitekey/{name}.ppm");
        if let Ok(mut f) = std::fs::File::create(&path) {
            let _ = write!(f, "P6\n{} {}\n255\n", K_FB_W, K_FB_H);
            let _ = f.write_all(&rgb);
            println!("shot -> {path}");
        }
    };
    shot(&m, "q1_baseline_bitunpack");
    // write det_test=7, re-render via A-hold
    m.bus.write32(DET_TEST, 7, 0x0200_0000);
    m.bus.set_key(KEY_A, true); cyc += 8 * FRAME; m.run_to_cycle(cyc, 0);
    shot(&m, "q2_det_test_7_held");
    m.bus.set_key(KEY_A, false); cyc += 2 * FRAME; m.run_to_cycle(cyc, 0);
    let dt = m.bus.read32(DET_TEST, 0x0800_0000, false);
    println!("det_test after write+hold = {dt}");
}
