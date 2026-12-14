//! yosfreez -- Yoshi's Island (SMA3) freeze probe. The game draws the menu
//! border + Union Jack then stalls in a poll loop @0x08002c40 waiting for
//! IWRAM 0x030069bc bit0. This dumps IE/IF/IME, DMA0-3, timers 0-3 and the
//! flag, then watches whether the flag (or any IF bit) ever changes.
//!
//! usage: yosfreez <rom> [--cycles N] [--watch N]
use gba_core::machine::{Machine, SavOpts};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let rom = args.get(1).cloned().expect("usage: yosfreez <rom> [--cycles N] [--watch N]");
    let mut target: u64 = 70_000_000; // ~frame 250, past the freeze
    let mut watch: u64 = 40_000_000;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--cycles" => { target = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(target); i += 2; }
            "--watch" => { watch = args.get(i+1).and_then(|s| s.parse().ok()).unwrap_or(watch); i += 2; }
            _ => i += 1,
        }
    }

    let mut m = Machine::new();
    if !m.boot(&rom, &SavOpts { path: "/dev/null".into(), force_type: "".into(), force_size: 0 }) {
        eprintln!("yosfreez: boot() failed"); std::process::exit(1);
    }

    fn dump(m: &mut Machine, label: &str) {
        let dc = m.bus.read16(0x0400_0000, 0, false);
        let vc = m.bus.read16(0x0400_0006, 0, false);
        let ie = m.bus.read16(0x0400_0200, 0, false);
        let iflg = m.bus.read16(0x0400_0202, 0, false);
        let flag = m.bus.read16(0x0300_69bc, 0, false);
        let byte2 = m.bus.read8(0x0300_6b00, 0, false);
        println!("--- {} @ cycles={} ---", label, m.cpu.cycles);
        println!("DISPCNT={:04x} (LCD {})  VCOUNT={}  IE={:04x} IF={:04x}  IME={} cpsr={:08x}",
            dc, if dc & 0x80 != 0 {"ON"} else {"OFF"}, vc, ie, iflg, m.cpu.ime, m.cpu.cpsr);
        println!("IWRAM flag[0x030069bc]={:04x}  byte[0x03006b00]={:02x}", flag, byte2);
        for c in 0..4 {
            let base = 0x0400_00b0 + c as u32 * 12;
            let sad = m.bus.read32(base, 0, false);
            let dad = m.bus.read32(base + 4, 0, false);
            let cnt_l = m.bus.read16(base + 8, 0, false);
            let cnt_h = m.bus.read16(base + 10, 0, false);
            println!("DMA{}: sad={:08x} dad={:08x} cnt_l={:04x} cnt_h={:04x} {}",
                c, sad, dad, cnt_l, cnt_h,
                if cnt_h >> 15 & 1 != 0 {"EN"} else {"--"});
        }
        for t in 0..4 {
            let base = 0x0400_0100 + t as u32 * 12;
            let cnt = m.bus.read16(base, 0, false);
            let rl = m.bus.read16(base + 4, 0, false);
            let val = m.bus.read16(base + 8, 0, false);
            println!("T{}: ctrl={:04x} reload={:04x} val={:04x} {}",
                t, cnt, rl, val, if cnt & 0x80 != 0 {"EN"} else {"--"});
        }
    }

    // Run to the freeze point.
    let mut step: u64 = 0;
    while m.cpu.cycles < target && step < 400_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
    }
    println!("pc(fetch)={:08x} thumb={}", m.cpu.r[15].wrapping_sub(8), m.cpu.thumb);
    dump(&mut m, "AT FREEZE");

    // Watch: does the flag or any IF bit ever change?
    let mut last_flag = m.bus.read16(0x0300_69bc, 0, false);
    let mut last_if = m.bus.read16(0x0400_0202, 0, false);
    let watch_end = m.cpu.cycles + watch;
    let mut checks: u64 = 0;
    let mut flag_set_ever = false;
    while m.cpu.cycles < watch_end && step < 800_000_000 {
        let cost = m.cpu.step(&mut m.bus);
        if cost == 0 { break; }
        m.ppu.step(&mut m.bus, cost);
        m.bus.step_timers(cost);
        step += 1;
        if m.cpu.cycles % 1_000_000 < cost as u64 {
            checks += 1;
            let f = m.bus.read16(0x0300_69bc, 0, false);
            let ifl = m.bus.read16(0x0400_0202, 0, false);
            if f != last_flag { println!("  flag CHANGED {:04x}->{:04x} @ cyc={} (pc={:08x})", last_flag, f, m.cpu.cycles, m.cpu.r[15]); last_flag = f; if f & 1 != 0 { flag_set_ever = true; } }
            if ifl != last_if { println!("  IF CHANGED {:04x}->{:04x} @ cyc={}", last_if, ifl, m.cpu.cycles); last_if = ifl; }
        }
    }
    println!("--- watch done: {} checks, flag_set_ever={} ---", checks, flag_set_ever);
    dump(&mut m, "END");
}
