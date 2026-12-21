//! Probe walkthrough of test_rom.gba: raw-byte state dumps interleaved with
//! key taps, to settle what the ROM actually sees when it renders a detail.
use gba_core::machine::{Machine, SavOpts, K_FB_H, K_FB_W};
use std::io::Write;

const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955;
const FRAME: u64 = 280_896;
const KEY_A: u16 = 0x0001;
const KEY_B: u16 = 0x0002;
const KEY_DOWN: u16 = 0x0080;
const TESTS_BASE: u32 = 0x0200_A004;
const CASES_BASE: u32 = 0x0200_0000;

fn rgb555(v: u32) -> [u8; 3] {
    let (r5, g5, b5) = (v & 0x1F, (v >> 5) & 0x1F, (v >> 10) & 0x1F);
    [((r5 << 3) | (r5 >> 2)) as u8, ((g5 << 3) | (g5 >> 2)) as u8, ((b5 << 3) | (b5 >> 2)) as u8]
}

struct W<'a> { m: &'a mut Machine, cyc: u64, outdir: String }
impl<'a> W<'a> {
    fn frames(&mut self, n: u64) { self.cyc += n * FRAME; self.m.run_to_cycle(self.cyc, 0); }
    fn tap(&mut self, k: u16) { self.m.bus.set_key(k, true); self.frames(5); self.m.bus.set_key(k, false); self.frames(5); }
    fn hex(&mut self, addr: u32, len: usize) -> String {
        let mut s = String::new();
        for i in 0..len {
            let b = self.m.bus.read8(addr + i as u32, 0x0800_0000, false);
            s += &format!("{:02X} ", b);
        }
        s
    }
    /// Raw dump: tests[0..12] (16B each), cases[25], cases[45], cases[483..485] (20B each).
    fn raw(&mut self, tag: &str) {
        println!("== {tag} ==");
        for i in 0..12 {
            println!("  tests[{i:2}] @ {:08X}: {}", TESTS_BASE + i * 16, self.hex(TESTS_BASE + i * 16, 16));
        }
        for c in [25u32, 45, 483, 484] {
            println!("  cases[{c:3}] @ {:08X}: {}", CASES_BASE + c * 20, self.hex(CASES_BASE + c * 20, 20));
        }
        let sp = self.m.bus.read32(SUMMARY + 4, 0x0800_0000, false);
        let st = self.m.bus.read32(SUMMARY + 8, 0x0800_0000, false);
        println!("  summary={sp}/{st}");
    }
    fn shot(&mut self, name: &str) {
        let fb = self.m.fb();
        let mut rgb = vec![0u8; fb.len() * 3];
        for (i, &v) in fb.iter().enumerate() { let [r, g, b] = rgb555(v); rgb[i*3] = r; rgb[i*3+1] = g; rgb[i*3+2] = b; }
        let path = format!("{}/{}.ppm", self.outdir, name);
        if let Ok(mut f) = std::fs::File::create(&path) {
            let _ = write!(f, "P6\n{} {}\n255\n", K_FB_W, K_FB_H);
            let _ = f.write_all(&rgb);
            println!("  shot -> {path}");
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut rom = String::new();
    let mut outdir = String::from(".");
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--outdir" if i + 1 < a.len() => { outdir = a[i + 1].clone(); i += 2; }
            _ => { if rom.is_empty() { rom = a[i].clone(); } i += 1; }
        }
    }
    let mut m = Machine::new();
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&rom, &sav), "boot failed");
    let mut w = W { m: &mut m, cyc: 0, outdir };
    let mut magic = 0u32;
    for _ in 0..3000 {
        magic = w.m.bus.read32(SUMMARY, 0x0800_0000, false);
        if magic == UI_MAGIC { break; }
        w.frames(1);
    }
    assert_eq!(magic, UI_MAGIC, "runAll never finished");
    w.frames(30);
    w.raw("P0 menu-ready+30f");
    let mut scan0 = [0u32; 64];
    for i in 0..64 {
        scan0[i] = w.m.bus.read32(0x0200_AA00 + i as u32 * 4, 0x0800_0000, false);
    }
    w.tap(KEY_A);
    w.shot("p02_detail");
    // hold A: press, shot WHILE held (catches EXPECTED column), then release
    w.m.bus.set_key(KEY_A, true);
    w.frames(8);
    w.shot("p03_expected_held");
    w.m.bus.set_key(KEY_A, false);
    w.frames(2);
    w.tap(KEY_B);
    w.shot("p04_home");
    for _ in 0..9 { w.tap(KEY_DOWN); }
    w.raw("P3 after 9xDOWN (pre-A2)");
    w.tap(KEY_A);
    println!("== region scan State+0xAA00 (u32 x64) ==");
    let mut scan4 = [0u32; 64];
    for i in 0..64 {
        scan4[i] = w.m.bus.read32(0x0200_AA00 + i as u32 * 4, 0x0800_0000, false);
    }
    for i in 0..64 {
        if scan0[i] != scan4[i] {
            println!("  diff @ {:08X}: P0={:08X} P4={:08X}", 0x0200_AA00 + i * 4, scan0[i], scan4[i]);
        }
    }
    w.raw("P4 immediately post-A2");
    w.shot("p05_detail2");
    // Stale-rows test: hold A -> drawValHeader+drawRows re-render the rows.
    // If they flip from ArcTan cases to EW>EW, the A-open path only redrew
    // the title (stale VRAM), and row rendering itself is correct.
    w.m.bus.set_key(KEY_A, true);
    w.frames(8);
    w.shot("p06_expected_after_A2");
    w.m.bus.set_key(KEY_A, false);
    w.frames(2);
    // DOWN x2 in detail: marker/rows must move if row rendering is live.
    w.tap(KEY_DOWN);
    w.tap(KEY_DOWN);
    w.shot("p07_down2_in_detail");
    // Live-write probe: mutate cases[25].meas (row 0 of what the screen shows)
    // and cases[25].name.ptr -> point at the "EW>EW" string (cases[483].name).
    // Re-render via a DOWN tap. Screen changes => live wrong-index read;
    // unchanged => stale snapshot buffer.
    let c25 = CASES_BASE + 25 * 20;
    let ew_ptr = w.m.bus.read32(CASES_BASE + 483 * 20, 0x0800_0000, false);
    w.m.bus.write32(c25 + 12, 0xDEAD_BEEF, 0x0200_0000); // meas
    w.m.bus.write32(c25 + 0, ew_ptr, 0x0200_0000);        // name.ptr -> "EW>EW"
    w.tap(KEY_DOWN);
    w.shot("p08_after_livewrite");
    // Liveness + guaranteed re-render: A-hold toggles the value column.
    w.m.bus.set_key(KEY_A, true);
    w.frames(8);
    w.shot("p09_liveness_a_hold");
    w.m.bus.set_key(KEY_A, false);
    w.frames(2);
    // Offset-probe: rewrite tests[9].rec+8 (u16) = 300 and rec+10 (u16) = 100.
    // Re-render via A-hold. Row 0 name tells which offset the reader uses for
    // `first`: cases[300] => offset 8 (layout A); cases[100] => offset 10
    // (layout B reader => ROM-internal writer/reader mismatch).
    let rec9 = TESTS_BASE + 9 * 16;
    w.m.bus.write16(rec9 + 8, 300, 0x0200_0000);
    w.m.bus.write16(rec9 + 10, 100, 0x0200_0000);
    let name_of = |w: &mut W, idx: u32| -> String {
        let cb = CASES_BASE + idx * 20;
        let np = w.m.bus.read32(cb, 0x0800_0000, false);
        let nl = w.m.bus.read32(cb + 4, 0x0800_0000, false);
        let mut out = String::new();
        for k in 0..nl.min(24) {
            let c = w.m.bus.read8(np + k, 0x0800_0000, false);
            if c == 0 { break; }
            out.push(c as char);
        }
        out
    };
    println!("  case names: [300]={:?} [100]={:?} [25]={:?} [483]={:?}",
        name_of(&mut w, 300), name_of(&mut w, 100), name_of(&mut w, 25), name_of(&mut w, 483));
    w.m.bus.set_key(KEY_A, true);
    w.frames(8);
    w.shot("p10_offset_probe");
    w.m.bus.set_key(KEY_A, false);
    w.frames(2);
    w.raw("P5 post-A2+30f");
}
