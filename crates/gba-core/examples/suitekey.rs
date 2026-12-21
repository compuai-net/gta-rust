//! Key-input walkthrough of the SWITESTS menu ROM (test_rom.gba).
//!
//! Boots the ROM natively (or with --bios), waits until runAll() has latched
//! the summary magic (menu ready), then drives the on-screen menu through
//! real KEYINPUT taps: bus.set_key -> 0x04000130 (GBATEK, active-low), the
//! exact register the ROM polls in its VBlank loop (rom/main.zig:582).
//! Every step writes a PPM screenshot; the failure list itself comes from
//! the deterministic State parse (`swisuite --allcases`), this example is
//! the user-visible / key-input proof.
//!
//! Usage: suitekey <rom.gba> [--bios <bios.bin>] [--outdir DIR]
use gba_core::machine::{Machine, SavOpts, K_FB_H, K_FB_W};
use std::io::Write;

const SUMMARY: u32 = 0x0202_6800;
const UI_MAGIC: u32 = 0x4B4F_4955; // "UIOK" LE
const FRAME: u64 = 280_896;
// KEYINPUT masks (driver.rs; pressed = bit low at 0x04000130)
const KEY_A: u16 = 0x0001;
const KEY_B: u16 = 0x0002;
const KEY_DOWN: u16 = 0x0080;
// State (rom/layout.zig + rom/main.zig), informational reads only
const STATE_BASE: u32 = 0x0200_0000;
const N_CASES: u32 = STATE_BASE + 0xA000;
const SCREEN_OFF: u32 = 0xAA30; // st.screen: 0 = home, 1 = detail
const SEL_OFF: u32 = 0xAA34; // st.sel: home list row index

fn rgb555_to_rgb888(v: u32) -> [u8; 3] {
    let r5 = v & 0x1F;
    let g5 = (v >> 5) & 0x1F;
    let b5 = (v >> 10) & 0x1F;
    [
        ((r5 << 3) | (r5 >> 2)) as u8,
        ((g5 << 3) | (g5 >> 2)) as u8,
        ((b5 << 3) | (b5 >> 2)) as u8,
    ]
}

struct Walk<'a> {
    m: &'a mut Machine,
    cyc: u64,
    outdir: String,
}

impl<'a> Walk<'a> {
    fn frames(&mut self, n: u64) {
        self.cyc += n * FRAME;
        self.m.run_to_cycle(self.cyc, 0);
    }
    /// Press `key` for 5 frames, release for 5 frames -> one clean edge.
    fn tap(&mut self, key: u16) {
        self.m.bus.set_key(key, true);
        self.frames(5);
        self.m.bus.set_key(key, false);
        self.frames(5);
    }
    fn hold(&mut self, key: u16, n: u64) {
        self.m.bus.set_key(key, true);
        self.frames(n);
        self.m.bus.set_key(key, false);
        self.frames(2);
    }
    fn state_info(&mut self, tag: &str) {
        let nc = self.m.bus.read32(N_CASES, 0x0800_0000, false);
        let screen = self.m.bus.read8(STATE_BASE + SCREEN_OFF, 0x0800_0000, false);
        let sel = self.m.bus.read32(STATE_BASE + SEL_OFF, 0x0800_0000, false);
        println!("[{tag}] n_cases={nc} screen={screen} sel={sel}");
    }
    /// Dump tests[idx] (verified layout: ptr@0 len@4 first@8 n@10 pass@12
    /// typ@14 @ TESTS_BASE) plus the case records at first..first+3 and at
    /// the three candidate firsts (25/45/483) as raw name strings.
    fn dump_suite(&mut self, idx: u32) {
        let tb = 0x0200_A004 + idx * 16;
        let np = self.m.bus.read32(tb, 0x0800_0000, false);
        let nl = self.m.bus.read32(tb + 4, 0x0800_0000, false);
        let first = self.m.bus.read16(tb + 8, 0x0800_0000, false);
        let n = self.m.bus.read16(tb + 10, 0x0800_0000, false);
        let pass = self.m.bus.read16(tb + 12, 0x0800_0000, false);
        let typ = self.m.bus.read8(tb + 14, 0x0800_0000, false);
        let mut name = String::new();
        for k in 0..nl.min(32) {
            let c = self.m.bus.read8(np + k, 0x0800_0000, false);
            if c == 0 { break; }
            name.push(c as char);
        }
        println!("tests[{idx}] name={name:?} first={first} n={n} pass={pass} typ={typ}");
        for cb in [first as u32, 25, 45, 483] {
            let cp = self.m.bus.read32(0x0200_0000 + cb * 20, 0x0800_0000, false);
            let cl = self.m.bus.read32(0x0200_0000 + cb * 20 + 4, 0x0800_0000, false);
            let mut cn = String::new();
            for k in 0..cl.min(24) {
                let c = self.m.bus.read8(cp + k, 0x0800_0000, false);
                if c == 0 { break; }
                cn.push(c as char);
            }
            println!("  cases[{cb}] name={cn:?}");
        }
    }
    fn shot(&mut self, name: &str) {
        let fb = self.m.fb();
        let mut rgb = vec![0u8; fb.len() * 3];
        for (i, &v) in fb.iter().enumerate() {
            let [r, g, b] = rgb555_to_rgb888(v);
            rgb[i * 3] = r;
            rgb[i * 3 + 1] = g;
            rgb[i * 3 + 2] = b;
        }
        let path = format!("{}/{}.ppm", self.outdir, name);
        let mut f = match std::fs::File::create(&path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("suitekey: cannot write {path}: {e}");
                return;
            }
        };
        let _ = write!(f, "P6\n{} {}\n255\n", K_FB_W, K_FB_H);
        let _ = f.write_all(&rgb);
        println!("shot -> {path}");
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut rom = String::new();
    let mut bios: Option<String> = None;
    let mut outdir = String::from(".");
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--bios" if i + 1 < a.len() => {
                bios = Some(a[i + 1].clone());
                i += 2;
            }
            "--outdir" if i + 1 < a.len() => {
                outdir = a[i + 1].clone();
                i += 2;
            }
            _ => {
                if rom.is_empty() {
                    rom = a[i].clone();
                }
                i += 1;
            }
        }
    }
    assert!(!rom.is_empty(), "usage: suitekey <rom.gba> [--bios <bios.bin>] [--outdir DIR]");

    let mut m = Machine::new();
    if let Some(b) = &bios {
        assert!(m.load_bios(b), "load_bios failed: {b}");
    }
    let sav = SavOpts {
        path: "/dev/null".into(),
        ..Default::default()
    };
    assert!(m.boot(&rom, &sav), "boot failed: {rom}");

    let mut w = Walk {
        m: &mut m,
        cyc: 0,
        outdir: outdir.clone(),
    };

    // Wait until runAll() latched the summary magic (menu ready).
    let mut magic = 0u32;
    for _ in 0..3000 {
        magic = w.m.bus.read32(SUMMARY, 0x0800_0000, false);
        if magic == UI_MAGIC {
            break;
        }
        w.frames(1);
    }
    assert_eq!(magic, UI_MAGIC, "runAll never finished (timeout)");
    w.frames(3);
    w.state_info("menu-ready");
    w.shot("01_home");

    // A on the home list -> detail screen of the selected suite.
    w.tap(KEY_A);
    w.state_info("after-A");
    w.shot("02_detail_first");

    // On the detail screen: the tap released A (arming), now hold A to
    // toggle the expected-value column (rom/main.zig want_exp).
    w.hold(KEY_A, 20);
    w.shot("03_detail_expected");

    // B -> back to the home list.
    w.tap(KEY_B);
    w.state_info("after-B");
    w.shot("04_home_again");

    // Navigate down the suite list, open another suite's detail.
    for _ in 0..9 {
        w.tap(KEY_DOWN);
    }
    w.state_info("after-9x-down");
    w.tap(KEY_A);
    w.state_info("after-A2");
    w.shot("05_detail_row10");
    w.dump_suite(9);

    let sp = w.m.bus.read32(SUMMARY + 4, 0x0800_0000, false);
    let st = w.m.bus.read32(SUMMARY + 8, 0x0800_0000, false);
    println!("summary={sp}/{st} (native={})", bios.is_none());
}

// ---- probe additions (appended): interleaved state probes around A2 ----
