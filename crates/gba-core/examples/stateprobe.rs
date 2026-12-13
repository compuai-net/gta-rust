//! Per-frame EWRAM State-transition probe v2 (diagnostic, temporary).
//!
//! Adds: Shim @0x02027000 {record, suite.ptr, suite.len, fails}, st.cur,
//! n_tests, cases[0..3]. Goal: identify the writer of the cases[0] churn.
use gba_core::machine::{Machine, SavOpts};

const STATE_BASE: u32 = 0x0200_0000;
const N_CASES: u32 = STATE_BASE + 0xA000;
const TESTS_BASE: u32 = STATE_BASE + 0xA004;
const N_TESTS: u32 = STATE_BASE + 0xA804;
const CUR: u32 = STATE_BASE + 0xA808;
const SHIM: u32 = 0x0202_7000;
const FRAME: u64 = 280_896;

fn rd(m: &mut Machine, addr: u32) -> u32 {
    m.bus.read32(addr, 0x0800_0000, false)
}

struct Snap {
    w: [u32; 24], // 0-3: T0, 4-7: T1, 8-11: T6, 12-16: R0, 17-20: R1, 21: nc
    nc: u32,
    nt: u32,
    cur: u32,
    shim: [u32; 4],
}

fn snap(m: &mut Machine) -> Snap {
    let mut w = [0u32; 24];
    for i in 0..4u32 { w[i as usize] = rd(m, TESTS_BASE + i * 4); }
    for i in 0..4u32 { w[4 + i as usize] = rd(m, TESTS_BASE + 16 + i * 4); }
    for i in 0..4u32 { w[8 + i as usize] = rd(m, TESTS_BASE + 96 + i * 4); }
    for i in 0..5u32 { w[12 + i as usize] = rd(m, STATE_BASE + i * 4); }
    for i in 0..5u32 { w[17 + i as usize] = rd(m, STATE_BASE + 20 + i * 4); }
    let nc = rd(m, N_CASES);
    let nt = rd(m, N_TESTS);
    let cur = rd(m, CUR);
    let mut shim = [0u32; 4];
    for i in 0..4u32 { shim[i as usize] = rd(m, SHIM + i * 4); }
    Snap { w, nc, nt, cur, shim }
}

fn fmt(w: &[u32]) -> String {
    w.iter().map(|x| format!("{x:08x}")).collect::<Vec<_>>().join(" ")
}

fn line(f: u64, s: &Snap) -> String {
    format!("f{f}: T0=[{}] T1=[{}] T6=[{}] R0=[{}] R1=[{}] nc={} nt={} cur={} shim=[{}]",
        fmt(&s.w[0..4]), fmt(&s.w[4..8]), fmt(&s.w[8..12]), fmt(&s.w[12..17]), fmt(&s.w[17..21]),
        s.nc, s.nt, s.cur, fmt(&s.shim))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut rom = String::new();
    let mut bios: Option<String> = None;
    let mut frames_max: u64 = 120;
    let mut i = 1;
    while i < a.len() {
        let f = a[i].as_str();
        if f == "--bios" && i + 1 < a.len() { bios = Some(a[i + 1].clone()); i += 2; }
        else if f == "--frames" && i + 1 < a.len() { frames_max = a[i + 1].parse().unwrap(); i += 2; }
        else { rom = a[i].clone(); i += 1; }
    }
    assert!(!rom.is_empty(), "usage: stateprobe <rom.gba> [--bios b.bin] [--frames N]");
    let mut m = Machine::new();
    if let Some(b) = &bios { assert!(m.load_bios(b), "load_bios failed: {b}"); }
    let sav = SavOpts { path: "/dev/null".into(), ..Default::default() };
    assert!(m.boot(&rom, &sav), "boot failed: {rom}");

    let mut prev = snap(&mut m);
    println!("{}", line(0, &prev));
    for f in 1..=frames_max {
        m.run_to_cycle(f * FRAME, 0);
        let cur_s = snap(&mut m);
        if cur_s.nc != prev.nc || cur_s.w != prev.w || cur_s.shim != prev.shim || cur_s.cur != prev.cur || cur_s.nt != prev.nt {
            println!("{}", line(f, &cur_s));
            prev = cur_s;
        }
    }
    println!("done");
}
